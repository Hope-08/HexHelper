use std::time::Duration;

use serde_json::Value;

use crate::model::{parse_allgamedata, GameStateSource, LiveMatchContext, LolApiError};

pub const LIVE_CLIENT_BASE_URL: &str = "https://127.0.0.1:2999";

/// 仅当目标为回环地址时返回 true，用于限制自签名证书豁免的范围。
pub fn is_loopback_url(raw: &str) -> Result<bool, LolApiError> {
    let url = reqwest::Url::parse(raw)
        .map_err(|error| LolApiError::Invalid(format!("非法 URL '{raw}': {error}")))?;
    let host = url.host_str().unwrap_or("");
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Ok(host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false))
}

/// Riot 局内实时客户端只读数据源（GET /liveclientdata/allgamedata）。
pub struct LiveClientApiSource {
    base_url: String,
    client: reqwest::Client,
}

impl LiveClientApiSource {
    pub fn new() -> Result<Self, LolApiError> {
        Self::with_base_url(LIVE_CLIENT_BASE_URL)
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self, LolApiError> {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let loopback = is_loopback_url(&base_url)?;
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_millis(1500))
            .connect_timeout(Duration::from_millis(800));
        if loopback {
            // 仅回环 127.0.0.1:2999 跳过自签名证书校验，并绕过系统代理。
            builder = builder
                .danger_accept_invalid_certs(true)
                .no_proxy();
        }
        let client = builder
            .build()
            .map_err(|error| LolApiError::Invalid(format!("构建 HTTP 客户端失败: {error}")))?;
        Ok(Self { base_url, client })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn fetch_allgamedata(&self) -> Result<Value, LolApiError> {
        let url = format!("{}/liveclientdata/allgamedata", self.base_url);
        let response = self.client.get(&url).send().await.map_err(|source| {
            if source.is_connect() || source.is_timeout() {
                LolApiError::NotInGame(format!(
                    "无法连接 {url}（游戏可能未开局或仍在加载）: {source}"
                ))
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
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(LolApiError::NotInGame(format!(
                "{url} 返回 404，当前未处于进行中的对局"
            )));
        }
        if !status.is_success() {
            return Err(LolApiError::Status {
                status: status.as_u16(),
                url,
                body,
            });
        }
        serde_json::from_str(&body).map_err(|source| LolApiError::Json {
            context: "liveclientdata/allgamedata".to_string(),
            source,
        })
    }
}

#[async_trait::async_trait]
impl GameStateSource for LiveClientApiSource {
    async fn fetch_state(&self) -> Result<LiveMatchContext, LolApiError> {
        let value = self.fetch_allgamedata().await?;
        parse_allgamedata(&value, "live_client")
    }
}
