use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::model::{
    ChampSelectSnapshot, GameStateSource, LiveMatchContext, LolApiError,
};

pub const DEFAULT_LOCKFILE_PATH: &str = "C:/Riot Games/League of Legends/lockfile";
const CREDENTIAL_CACHE_TTL: Duration = Duration::from_secs(30);
const LCU_LOG_TAIL_BYTES: u64 = 256 * 1024;
const CREATION_FLAG_NO_WINDOW: u32 = 0x0800_0000;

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

/// 只读 LCU 连接凭证（来自进程命令行、客户端日志或 lockfile）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LcuCredentials {
    pub port: u16,
    pub password: String,
    pub protocol: String,
}

impl LcuCredentials {
    pub fn base_url(&self) -> String {
        format!("{}://127.0.0.1:{}", self.protocol, self.port)
    }
}

impl From<LcuLockfile> for LcuCredentials {
    fn from(lockfile: LcuLockfile) -> Self {
        Self {
            port: lockfile.port,
            password: lockfile.password,
            protocol: lockfile.protocol,
        }
    }
}

fn is_flag_boundary(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'')
}

/// 提取命令行或日志中某个 `--flag=` 的最后一个非空值（支持引号包裹）。
fn extract_flag_value(text: &str, flag: &str) -> Option<String> {
    let mut search_end = text.len();
    while search_end > 0 {
        let relative = text[..search_end].rfind(flag)?;
        let boundary_ok = relative == 0
            || text[..relative]
                .chars()
                .next_back()
                .is_some_and(is_flag_boundary);
        if boundary_ok {
            let rest = &text[relative + flag.len()..];
            let value = match rest.chars().next() {
                Some(quote @ ('"' | '\'')) => rest[quote.len_utf8()..]
                    .split(quote)
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                Some(_) => rest
                    .split(|ch: char| ch.is_whitespace() || ch == '"' || ch == '\'')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                None => String::new(),
            };
            if !value.is_empty() {
                return Some(value);
            }
        }
        search_end = relative;
    }
    None
}

fn credentials_from_parts(port_raw: &str, password: &str) -> Option<LcuCredentials> {
    let port = port_raw
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|port| *port > 0)?;
    let password = password.trim();
    if password.is_empty() {
        return None;
    }
    Some(LcuCredentials {
        port,
        password: password.to_string(),
        protocol: "https".to_string(),
    })
}

/// 纯函数：解析 LeagueClientUx 进程命令行中的 `--app-port=` 与 `--remoting-auth-token=`。
pub fn parse_lcu_command_line(command_line: &str) -> Option<LcuCredentials> {
    let port_raw = extract_flag_value(command_line, "--app-port=")?;
    let password = extract_flag_value(command_line, "--remoting-auth-token=")?;
    credentials_from_parts(&port_raw, &password)
}

/// 纯函数：从 LeagueClientUx 日志文本中解析最新一组端口与认证令牌。
pub fn parse_lcu_log(log_text: &str) -> Option<LcuCredentials> {
    for line in log_text.lines().rev() {
        if line.contains("--app-port=") && line.contains("--remoting-auth-token=") {
            if let Some(credentials) = parse_lcu_command_line(line) {
                return Some(credentials);
            }
        }
    }
    let port_raw = extract_flag_value(log_text, "--app-port=")?;
    let password = extract_flag_value(log_text, "--remoting-auth-token=")?;
    credentials_from_parts(&port_raw, &password)
}

/// 在日志目录中选择最近修改的 LeagueClientUx 日志文件。
pub fn latest_lcu_ux_log(log_dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(log_dir).ok()?;
    let mut best: Option<(SystemTime, String, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".log") || !lower.contains("leagueclientux") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(UNIX_EPOCH);
        let is_latest = match &best {
            None => true,
            Some((best_time, best_name, _)) => {
                modified > *best_time
                    || (modified == *best_time && name > best_name.as_str())
            }
        };
        if is_latest {
            best = Some((modified, name.to_string(), path));
        }
    }
    best.map(|(_, _, path)| path)
}

fn read_file_tail(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(max_bytes)))?;
    let mut buffer = Vec::new();
    file.read_to_end(&mut buffer)?;
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// 读取目录中最新 LeagueClientUx 日志尾部并解析凭证。
pub fn discover_lcu_credentials_from_log_dir(log_dir: &Path) -> Option<LcuCredentials> {
    let path = latest_lcu_ux_log(log_dir)?;
    let text = read_file_tail(&path, LCU_LOG_TAIL_BYTES).ok()?;
    parse_lcu_log(&text)
}

/// Windows 上通过只读查询 LeagueClientUx.exe 进程命令行获取端口与令牌。
#[cfg(windows)]
pub fn discover_lcu_credentials_from_process() -> Option<LcuCredentials> {
    use std::os::windows::process::CommandExt;
    let script = "Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'LeagueClientUx.exe' } | Select-Object -First 1 -ExpandProperty CommandLine";
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATION_FLAG_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .find_map(parse_lcu_command_line)
}

#[cfg(not(windows))]
pub fn discover_lcu_credentials_from_process() -> Option<LcuCredentials> {
    None
}

struct CachedCredentials {
    credentials: LcuCredentials,
    resolved_at: Instant,
}

/// 只读 LCU 数据源：只通过 GET 读取选人/加载阶段阵容，不提供任何写请求能力。
/// 凭证自动发现顺序：进程命令行 -> LeagueClientUx 日志 -> lockfile。
pub struct ReadOnlyLcuSource {
    lockfile_path: PathBuf,
    timeout: Duration,
    auto_discover: bool,
    cached_credentials: Mutex<Option<CachedCredentials>>,
}

impl ReadOnlyLcuSource {
    pub fn new(lockfile_path: impl Into<PathBuf>) -> Self {
        Self {
            lockfile_path: lockfile_path.into(),
            timeout: Duration::from_millis(2000),
            auto_discover: true,
            cached_credentials: Mutex::new(None),
        }
    }

    pub fn with_default_lockfile() -> Self {
        Self::new(DEFAULT_LOCKFILE_PATH)
    }

    /// 限定只读取指定 lockfile，不扫描进程或客户端日志（用于显式路径/离线测试）。
    pub fn with_lockfile_only(mut self) -> Self {
        self.auto_discover = false;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn lockfile_path(&self) -> &PathBuf {
        &self.lockfile_path
    }

    fn log_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(parent) = self.lockfile_path.parent() {
            dirs.push(parent.join("Logs").join("LeagueClient Logs"));
            dirs.push(parent.join("Logs"));
        }
        dirs
    }

    fn cached_credentials(&self) -> Option<LcuCredentials> {
        let guard = self
            .cached_credentials
            .lock()
            .expect("LCU 凭证缓存锁不应中毒");
        let cached = guard.as_ref()?;
        (cached.resolved_at.elapsed() < CREDENTIAL_CACHE_TTL)
            .then(|| cached.credentials.clone())
    }

    fn store_credentials(&self, credentials: &LcuCredentials) {
        let mut guard = self
            .cached_credentials
            .lock()
            .expect("LCU 凭证缓存锁不应中毒");
        *guard = Some(CachedCredentials {
            credentials: credentials.clone(),
            resolved_at: Instant::now(),
        });
    }

    fn invalidate_credentials(&self) {
        let mut guard = self
            .cached_credentials
            .lock()
            .expect("LCU 凭证缓存锁不应中毒");
        *guard = None;
    }

    fn resolve_credentials(&self) -> Result<LcuCredentials, LolApiError> {
        if let Some(credentials) = self.cached_credentials() {
            return Ok(credentials);
        }
        if self.auto_discover {
            if let Some(credentials) = discover_lcu_credentials_from_process() {
                self.store_credentials(&credentials);
                return Ok(credentials);
            }
            for log_dir in self.log_dirs() {
                if let Some(credentials) = discover_lcu_credentials_from_log_dir(&log_dir) {
                    self.store_credentials(&credentials);
                    return Ok(credentials);
                }
            }
        }
        let lockfile = self.read_lockfile()?;
        let credentials = LcuCredentials::from(lockfile);
        self.store_credentials(&credentials);
        Ok(credentials)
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
        let credentials = self.resolve_credentials()?;
        let url = format!("{}{}", credentials.base_url(), path);
        let client = reqwest::Client::builder()
            .timeout(self.timeout)
            .connect_timeout(Duration::from_millis(800))
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .build()
            .map_err(|error| LolApiError::Invalid(format!("构建 LCU HTTP 客户端失败: {error}")))?;
        let response = client
            .get(&url)
            .basic_auth("riot", Some(&credentials.password))
            .send()
            .await
            .map_err(|source| {
                if source.is_connect() || source.is_timeout() {
                    self.invalidate_credentials();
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
            if matches!(status.as_u16(), 401 | 403) {
                self.invalidate_credentials();
            }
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

    pub async fn get_champ_select_snapshot(&self) -> Result<ChampSelectSnapshot, LolApiError> {
        let session = self.get_champ_select_session().await?;
        Ok(parse_champ_select_snapshot(&session))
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

fn value_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn team_champion_ids(team: Option<&Value>) -> Vec<String> {
    team.and_then(Value::as_array)
        .map(|members| {
            members
                .iter()
                .filter_map(|member| champion_id_string(member.get("championId")))
                .collect()
        })
        .unwrap_or_default()
}

/// 解析 LCU 选人阶段快照：队列、当前英雄、双方阵容与备选席英雄（不含重随/骰子字段）。
pub fn parse_champ_select_snapshot(session: &Value) -> ChampSelectSnapshot {
    let queue_id = value_i64(session.get("queueId")).unwrap_or(0);
    let my_team_values = session.get("myTeam").and_then(Value::as_array);
    let local_champion_id = match (
        value_i64(session.get("localPlayerCellId")),
        my_team_values,
    ) {
        (Some(cell_id), Some(team)) => team
            .iter()
            .find(|member| value_i64(member.get("cellId")) == Some(cell_id))
            .and_then(|member| champion_id_string(member.get("championId"))),
        _ => None,
    };

    let mut bench_champions = Vec::new();
    if let Some(bench) = session.get("benchChampions").and_then(Value::as_array) {
        let mut seen = HashSet::new();
        for entry in bench {
            let raw = if entry.is_object() {
                entry.get("championId")
            } else {
                Some(entry)
            };
            let Some(id) = champion_id_string(raw) else {
                continue;
            };
            if seen.insert(id.clone()) {
                bench_champions.push(id);
            }
        }
    }

    ChampSelectSnapshot {
        queue_id,
        local_champion_id,
        my_team: team_champion_ids(session.get("myTeam")),
        bench_champions,
        their_team: team_champion_ids(session.get("theirTeam")),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_command_line_with_quotes_and_other_flags() {
        let command_line = r#""C:\Riot Games\League of Legends\LeagueClientUx.exe" "--riotclient-auth-token=other" --app-port=51234 --remoting-auth-token="abc-123_X" --app-pid=4242"#;
        let credentials = parse_lcu_command_line(command_line).expect("parse command line");
        assert_eq!(credentials.port, 51234);
        assert_eq!(credentials.password, "abc-123_X");
        assert_eq!(credentials.protocol, "https");
        assert_eq!(credentials.base_url(), "https://127.0.0.1:51234");

        assert!(parse_lcu_command_line("--app-port=0 --remoting-auth-token=x").is_none());
        assert!(parse_lcu_command_line("--app-port=51234").is_none());
        assert!(parse_lcu_command_line("--remoting-auth-token=x").is_none());
        assert!(parse_lcu_command_line("--app-port=bad --remoting-auth-token=x").is_none());
        assert!(parse_lcu_command_line("--app-port=51234 --remoting-auth-token=").is_none());
    }

    #[test]
    fn parses_log_latest_same_line_or_separate_flags() {
        let log = "(INFO) old session --app-port=11111 --remoting-auth-token=old-token\n\
                   (INFO) LeagueClientUx.exe --app-port=22222 --remoting-auth-token=new-token\n";
        let credentials = parse_lcu_log(log).expect("parse log");
        assert_eq!(credentials.port, 22222);
        assert_eq!(credentials.password, "new-token");

        let split_log = "(INFO) port --app-port=33333\n\
                         (INFO) token --remoting-auth-token='quoted-token'\n";
        let credentials = parse_lcu_log(split_log).expect("parse split log");
        assert_eq!(credentials.port, 33333);
        assert_eq!(credentials.password, "quoted-token");

        assert!(parse_lcu_log("no credentials here").is_none());
    }

    #[test]
    fn selects_latest_ux_log_and_parses_credentials_from_dir() {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper-lcu-log-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("2026-12-20T10-00-00_LeagueClientUx.log"),
            "(INFO) --app-port=11111 --remoting-auth-token=old-token",
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let latest_path = dir.join("2026-12-21T10-00-00_LeagueClientUx.log");
        std::fs::write(
            &latest_path,
            "(INFO) LeagueClientUx --app-port=44444 --remoting-auth-token=latest-token",
        )
        .unwrap();
        std::fs::write(dir.join("other.log"), "--app-port=55555 --remoting-auth-token=x")
            .unwrap();
        std::fs::write(dir.join("notes.txt"), "--app-port=66666 --remoting-auth-token=x")
            .unwrap();

        assert_eq!(latest_lcu_ux_log(&dir), Some(latest_path));
        let credentials = discover_lcu_credentials_from_log_dir(&dir).expect("discover from logs");
        assert_eq!(credentials.port, 44444);
        assert_eq!(credentials.password, "latest-token");

        let empty_dir = dir.join("empty");
        std::fs::create_dir_all(&empty_dir).unwrap();
        assert!(discover_lcu_credentials_from_log_dir(&empty_dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
