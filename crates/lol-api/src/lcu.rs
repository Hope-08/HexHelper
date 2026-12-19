use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::model::{GameStateSource, LiveMatchContext, LolApiError};

pub const DEFAULT_LOCKFILE_PATH: &str = "C:/Riot Games/League of Legends/lockfile";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LcuLockfile {
    pub process_name: String,
    pub pid: u32,
    pub port: u16,
    pub password: String,
    pub protocol: String,
}

impl LcuLockfile {
    pub fn parse(raw: &str) -> Result<Self, LolApiError> {
        let parts: Vec<&str> = raw.trim().split(':').collect();
        if parts.len() != 5 {
            return Err(LolApiError::Invalid(format!(
                "lockfile 字段数量应为 5，实际为 {}",
                parts.len()
            )));
        }
        let pid = parts[1]
            .parse::<u32>()
            .map_err(|error| LolApiError::Invalid(format!("lockfile PID 非法: {error}")))?;
        let port = parts[2]
            .parse::<u16>()
            .map_err(|error| LolApiError::Invalid(format!("lockfile 端口非法: {error}")))?;
        let protocol = parts[4].to_ascii_lowercase();
        if protocol != "https" && protocol != "http" {
            return Err(LolApiError::Invalid(format!(
                "lockfile 协议仅支持 http/https，实际为 {protocol}"
            )));
        }
        if parts[3].is_empty() {
            return Err(LolApiError::Invalid("lockfile 密码为空".to_string()));
        }
        Ok(Self {
            process_name: parts[0].to_string(),
            pid,
            port,
            password: parts[3].to_string(),
            protocol,
        })
    }

    pub fn base_url(&self) -> String {
        format!("{}://127.0.0.1:{}", self.protocol, self.port)
    }
}

/// 只读 LCU 数据源：只通过 GET 读取选人/加载阶段阵容，不提供任何写请求能力。
pub struct ReadOnlyLcuSource {
    lockfile_path: PathBuf,
    timeout: Duration,
}

impl ReadOnlyLcuSource {
    pub fn new(lockfile_path: impl Into<PathBuf>) -> Self {
        Self {
            lockfile_path: lockfile_path.into(),
            timeout: Duration::from_millis(2000),
        }
    }

    pub fn with_default_lockfile() -> Self {
        Self::new(DEFAULT_LOCKFILE_PATH)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn lockfile_path(&self) -> &PathBuf {
        &self.lockfile_path
    }

    fn read_lockfile(&self) -> Result<LcuLockfile, LolApiError> {
        let raw = std::fs::read_to_string(&self.lockfile_path).map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                LolApiError::LcuUnavailable(format!(
                    "未找到 LCU lockfile ({})，游戏客户端可能未启动",
                    self.lockfile_path.display()
                ))
            } else {
                LolApiError::Io {
                    path: self.lockfile_path.display().to_string(),
                    source,
                }
            }
        })?;
        LcuLockfile::parse(&raw)
    }

    async fn get_json(&self, path: &str) -> Result<Value, LolApiError> {
        if !path.starts_with('/') {
            return Err(LolApiError::Invalid(format!(
                "LCU 只读路径必须以 / 开头: {path}"
            )));
        }
        let lockfile = self.read_lockfile()?;
        let url = format!("{}{}", lockfile.base_url(), path);
        let client = reqwest::Client::builder()
            .timeout(self.timeout)
            .connect_timeout(Duration::from_millis(800))
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .build()
            .map_err(|error| LolApiError::Invalid(format!("构建 LCU HTTP 客户端失败: {error}")))?;
        let response = client
            .get(&url)
            .basic_auth("riot", Some(&lockfile.password))
            .send()
            .await
            .map_err(|source| {
                if source.is_connect() || source.is_timeout() {
                    LolApiError::LcuUnavailable(format!("LCU 接口未响应 ({url}): {source}"))
                } else {
                    LolApiError::Http {
                        url: url.clone(),
                        source,
                    }
                }
            })?;
        let status = response.status();
        let body = response.text().await.map_err(|source| LolApiError::Http {
            url: url.clone(),
            source,
        })?;
        if !status.is_success() {
            return Err(LolApiError::Status {
                status: status.as_u16(),
                url,
                body,
            });
        }
        serde_json::from_str(&body).map_err(|source| LolApiError::Json {
            context: format!("LCU {path}"),
            source,
        })
    }

    pub async fn get_gameflow_phase(&self) -> Result<String, LolApiError> {
        let value = self.get_json("/lol-gameflow/v1/gameflow-phase").await?;
        value
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| LolApiError::Invalid("gameflow-phase 响应不是字符串".to_string()))
    }

    pub async fn get_champ_select_session(&self) -> Result<Value, LolApiError> {
        self.get_json("/lol-champ-select/v1/session").await
    }

    pub async fn get_gameflow_session(&self) -> Result<Value, LolApiError> {
        self.get_json("/lol-gameflow/v1/session").await
    }
}

#[async_trait::async_trait]
impl GameStateSource for ReadOnlyLcuSource {
    async fn fetch_state(&self) -> Result<LiveMatchContext, LolApiError> {
        let phase = match self.get_gameflow_phase().await {
            Ok(phase) => phase,
            Err(LolApiError::Status { status: 404, .. }) => {
                return Err(LolApiError::NotInGame(
                    "LCU 尚未进入对局阶段（gameflow-phase 404）".to_string(),
                ));
            }
            Err(error) => return Err(error),
        };

        match phase.as_str() {
            "ChampSelect" => {
                let session = self.get_champ_select_session().await?;
                Ok(parse_champ_select_session(&session, &phase))
            }
            "GameStart" => {
                let session = self.get_gameflow_session().await?;
                let summoner = self.get_json("/lol-summoner/v1/current-summoner").await?;
                let summoner_id = value_id_string(summoner.get("summonerId").unwrap_or(&Value::Null));
                Ok(parse_gameflow_session(
                    &session,
                    summoner_id.as_deref(),
                    &phase,
                ))
            }
            other => Err(LolApiError::NotInGame(format!(
                "LCU 当前阶段为 {other}，未处于选人或加载阶段"
            ))),
        }
    }
}

fn champion_id_string(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let id = match value {
        Value::Number(number) => number.as_i64()?,
        Value::String(text) => text.trim().parse::<i64>().ok()?,
        _ => return None,
    };
    if id <= 0 {
        return None;
    }
    Some(id.to_string())
}

fn value_id_string(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
        _ => None,
    }
}

/// 解析 LCU 选人阶段 session：从 myTeam 定位本人英雄，从 theirTeam 读取敌方阵容。
pub fn parse_champ_select_session(session: &Value, phase: &str) -> LiveMatchContext {
    let local_cell = session.get("localPlayerCellId").and_then(Value::as_i64);
    let hero = session
        .get("myTeam")
        .and_then(Value::as_array)
        .and_then(|team| {
            team.iter()
                .find(|member| {
                    local_cell.is_some()
                        && member.get("cellId").and_then(Value::as_i64) == local_cell
                })
                .and_then(|member| champion_id_string(member.get("championId")))
        });
    let enemies = session
        .get("theirTeam")
        .and_then(Value::as_array)
        .map(|team| {
            team.iter()
                .filter_map(|member| champion_id_string(member.get("championId")))
                .collect()
        })
        .unwrap_or_default();
    LiveMatchContext {
        source: "lcu".to_string(),
        phase: phase.to_string(),
        game_mode: String::new(),
        game_time_secs: 0,
        level: 0,
        is_dead: false,
        hero,
        enemies,
        picked_augments: Vec::new(),
    }
}

/// 解析 LCU 加载阶段 gameflow session（teamOne/teamTwo + 当前召唤师 ID）。
pub fn parse_gameflow_session(
    session: &Value,
    current_summoner_id: Option<&str>,
    phase: &str,
) -> LiveMatchContext {
    let empty = Vec::new();
    let game_data = session.get("gameData");
    let team_one = game_data
        .and_then(|data| data.get("teamOne"))
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let team_two = game_data
        .and_then(|data| data.get("teamTwo"))
        .and_then(Value::as_array)
        .unwrap_or(&empty);

    let find_active = |team: &[Value]| -> Option<String> {
        let summoner_id = current_summoner_id?;
        team.iter()
            .find(|entry| {
                entry
                    .get("summonerId")
                    .and_then(value_id_string)
                    .is_some_and(|id| id == summoner_id)
            })
            .and_then(|entry| champion_id_string(entry.get("championId")))
    };

    let hero = find_active(team_one).or_else(|| find_active(team_two));
    let enemies = if hero.is_some() && find_active(team_one).is_some() {
        team_two
            .iter()
            .filter_map(|entry| champion_id_string(entry.get("championId")))
            .collect()
    } else if hero.is_some() {
        team_one
            .iter()
            .filter_map(|entry| champion_id_string(entry.get("championId")))
            .collect()
    } else {
        Vec::new()
    };

    LiveMatchContext {
        source: "lcu".to_string(),
        phase: phase.to_string(),
        game_mode: String::new(),
        game_time_secs: 0,
        level: 0,
        is_dead: false,
        hero,
        enemies,
        picked_augments: Vec::new(),
    }
}
