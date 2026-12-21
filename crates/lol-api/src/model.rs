use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 只读游戏状态来源（2999 局内接口 / LCU 只读 GET / 离线 Fixture）。
#[async_trait::async_trait]
pub trait GameStateSource: Send + Sync {
    async fn fetch_state(&self) -> Result<LiveMatchContext, LolApiError>;
}

/// 当前对局的最小上下文：当前英雄、敌方阵容、游戏模式与已选海克斯。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveMatchContext {
    pub source: String,
    pub phase: String,
    #[serde(default)]
    pub game_mode: String,
    #[serde(default)]
    pub game_time_secs: u64,
    /// 当前玩家等级（KIWI 模式 activePlayer 通常带有 level，用于海克斯选卡阶段加速触发）。
    #[serde(default)]
    pub level: u64,
    /// 当前玩家是否阵亡（阵亡后商店/选卡界面才可能弹出，用于额外选卡触发）。
    #[serde(default)]
    pub is_dead: bool,
    pub hero: Option<String>,
    pub enemies: Vec<String>,
    #[serde(default)]
    pub picked_augments: Vec<String>,
}

impl LiveMatchContext {
    /// 判断当前对局模式是否可能出现海克斯强化（排除常规峡谷排位/云顶/训练营等）。
    pub fn supports_augments(&self) -> bool {
        let mode = self.game_mode.trim().to_ascii_uppercase();
        if mode.is_empty() {
            return true;
        }
        if matches!(
            mode.as_str(),
            "CLASSIC"
                | "TFT"
                | "PRACTICETOOL"
                | "TUTORIAL"
                | "TUTORIAL_MODULE_1"
                | "TUTORIAL_MODULE_2"
                | "TUTORIAL_MODULE_3"
                | "SWIFTPLAY"
                | "URF"
                | "ARURF"
                | "ONEFORALL"
                | "ULTBOOK"
        ) {
            return false;
        }
        true
    }
}

/// LCU 选人阶段快照（仅只读阵容与备选席信息，不包含任何重随/骰子状态）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ChampSelectSnapshot {
    #[serde(default)]
    pub queue_id: i64,
    #[serde(default)]
    pub local_champion_id: Option<String>,
    #[serde(default)]
    pub my_team: Vec<String>,
    #[serde(default)]
    pub bench_champions: Vec<String>,
    #[serde(default)]
    pub their_team: Vec<String>,
}

/// 判断是否为海克斯大乱斗（ARAM Mayhem）：队列 2400 或游戏模式 KIWI。
pub fn is_aram_mayhem(queue_id: i64, game_mode: &str) -> bool {
    queue_id == 2400 || game_mode.trim().eq_ignore_ascii_case("KIWI")
}

/// 从 LCU gameflow session / champ select session JSON 中提取游戏模式（如 KIWI）。
pub fn extract_game_mode(value: &Value) -> String {
    for pointer in [
        "/gameMode",
        "/gameData/gameMode",
        "/gameData/queue/gameMode",
    ] {
        if let Some(mode) = value
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|mode| !mode.is_empty())
        {
            return mode.to_string();
        }
    }
    String::new()
}

#[derive(Debug, thiserror::Error)]
pub enum LolApiError {
    #[error("当前未检测到进行中的对局: {0}")]
    NotInGame(String),
    #[error("LCU 不可用: {0}")]
    LcuUnavailable(String),
    #[error("HTTP 请求失败 ({url}): {source}")]
    Http {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("接口返回错误状态 {status} ({url}): {body}")]
    Status {
        status: u16,
        url: String,
        body: String,
    },
    #[error("JSON 解析失败 ({context}): {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("数据无效: {0}")]
    Invalid(String),
    #[error("读取文件失败 ({path}): {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

pub fn parse_allgamedata(value: &Value, source: &str) -> Result<LiveMatchContext, LolApiError> {
    let active = value
        .get("activePlayer")
        .filter(|item| item.is_object())
        .ok_or_else(|| LolApiError::Invalid("allgamedata 缺少 activePlayer 对象".to_string()))?;
    let players = value
        .get("allPlayers")
        .and_then(Value::as_array)
        .ok_or_else(|| LolApiError::Invalid("allgamedata 缺少 allPlayers 数组".to_string()))?;

    let active_riot_id = active.get("riotId").and_then(Value::as_str);
    let active_summoner_name = active.get("summonerName").and_then(Value::as_str);
    let active_player = players.iter().find(|player| {
        active_riot_id.is_some_and(|riot_id| {
            player.get("riotId").and_then(Value::as_str) == Some(riot_id)
        }) || active_summoner_name.is_some_and(|summoner_name| {
            player.get("summonerName").and_then(Value::as_str) == Some(summoner_name)
        })
    });

    let hero = active
        .get("championName")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            active_player
                .and_then(|player| player.get("championName"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });

    let active_team = active_player
        .and_then(|player| player.get("team"))
        .and_then(Value::as_str);
    let enemies = match active_team {
        Some(team) => players
            .iter()
            .filter(|player| {
                player
                    .get("team")
                    .and_then(Value::as_str)
                    .is_some_and(|other| other != team)
            })
            .filter_map(|player| player.get("championName").and_then(Value::as_str))
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    };

    let picked_augments = active
        .get("augments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| match item {
                    Value::String(name) => Some(name.clone()),
                    Value::Object(_) => item
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    let level = active
        .get("level")
        .and_then(Value::as_u64)
        .or_else(|| {
            active_player
                .and_then(|player| player.get("level"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0);

    let is_dead = active_player
        .and_then(|player| player.get("isDead"))
        .and_then(Value::as_bool)
        .or_else(|| active.get("isDead").and_then(Value::as_bool))
        .unwrap_or(false);

    let game_data = value.get("gameData");
    let game_mode = game_data
        .and_then(|data| data.get("gameMode"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let game_time_secs = game_data
        .and_then(|data| data.get("gameTime"))
        .and_then(Value::as_f64)
        .filter(|secs| secs.is_finite() && *secs >= 0.0)
        .map(|secs| secs.floor() as u64)
        .unwrap_or(0);

    Ok(LiveMatchContext {
        source: source.to_string(),
        phase: "InProgress".to_string(),
        game_mode,
        game_time_secs,
        level,
        is_dead,
        hero,
        enemies,
        picked_augments,
    })
}
