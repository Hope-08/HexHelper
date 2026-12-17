use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 只读游戏状态来源（2999 局内接口 / LCU 只读 GET / 离线 Fixture）。
#[async_trait::async_trait]
pub trait GameStateSource: Send + Sync {
    async fn fetch_state(&self) -> Result<LiveMatchContext, LolApiError>;
}

/// 当前对局的最小上下文：当前英雄、敌方阵容与已选海克斯。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveMatchContext {
    pub source: String,
    pub phase: String,
    pub hero: Option<String>,
    pub enemies: Vec<String>,
    #[serde(default)]
    pub picked_augments: Vec<String>,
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

    Ok(LiveMatchContext {
        source: source.to_string(),
        phase: "InProgress".to_string(),
        hero,
        enemies,
        picked_augments,
    })
}
