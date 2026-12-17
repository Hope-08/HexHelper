use std::path::{Path, PathBuf};

use crate::model::{parse_allgamedata, GameStateSource, LiveMatchContext, LolApiError};

/// 离线 Fixture 回放数据源：从本地 allgamedata 格式 JSON 读取对局上下文。
pub struct FixtureGameStateSource {
    path: PathBuf,
}

impl FixtureGameStateSource {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load_sync(&self) -> Result<LiveMatchContext, LolApiError> {
        let text = std::fs::read_to_string(&self.path).map_err(|source| LolApiError::Io {
            path: self.path.display().to_string(),
            source,
        })?;
        parse_allgamedata_json(&text)
    }
}

pub fn parse_allgamedata_json(raw: &str) -> Result<LiveMatchContext, LolApiError> {
    let value = serde_json::from_str(raw).map_err(|source| LolApiError::Json {
        context: "fixture allgamedata".to_string(),
        source,
    })?;
    parse_allgamedata(&value, "fixture")
}

#[async_trait::async_trait]
impl GameStateSource for FixtureGameStateSource {
    async fn fetch_state(&self) -> Result<LiveMatchContext, LolApiError> {
        self.load_sync()
    }
}
