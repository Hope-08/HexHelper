use std::collections::BTreeSet;
use std::time::Duration;

use hexhelper_core::Protocol;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Deserialize)]
pub struct ListModelsRequest {
    pub profile_name: Option<String>,
    pub protocol: Protocol,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
}

fn default_base_for(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::OpenAiChat | Protocol::OpenAiResponses => "https://api.openai.com/v1",
        Protocol::Anthropic => "https://api.anthropic.com",
        Protocol::Gemini => "https://generativelanguage.googleapis.com",
        Protocol::Ollama => "http://127.0.0.1:11434",
    }
}

fn build_models_url(protocol: Protocol, raw_base: &str, api_key: &str) -> String {
    let trimmed = raw_base.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        default_base_for(protocol)
    } else {
        trimmed
    };
    match protocol {
        Protocol::OpenAiChat | Protocol::OpenAiResponses => {
            if base.ends_with("/models") {
                base.to_string()
            } else if base.ends_with("/v1")
                || base.ends_with("/v4")
                || base.ends_with("/compatible-mode/v1")
                || base.contains("/v1/")
            {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
        Protocol::Anthropic => {
            if base.ends_with("/models") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
        Protocol::Gemini => {
            let endpoint = if base.ends_with("/models") {
                base.to_string()
            } else if base.ends_with("/v1beta") || base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1beta/models")
            };
            if api_key.trim().is_empty() {
                endpoint
            } else {
                format!("{endpoint}?key={}", api_key.trim())
            }
        }
        Protocol::Ollama => {
            if base.ends_with("/api/tags") || base.ends_with("/models") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{base}/models")
            } else if base.ends_with("/api") {
                format!("{base}/tags")
            } else {
                format!("{base}/api/tags")
            }
        }
    }
}

/// 解析 5 大协议返回体中的模型 ID 列表（兼容 OpenAI data[]、Ollama models[]、Gemini models[]）。
pub fn parse_models_response(value: &Value) -> Vec<String> {
    let mut set = BTreeSet::new();
    let collect_from = |arr: &[Value], out: &mut BTreeSet<String>| {
        for item in arr {
            if let Some(s) = item.as_str() {
                let id = s.trim();
                if !id.is_empty() {
                    out.insert(id.to_string());
                }
                continue;
            }
            let raw = item
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| item.get("name").and_then(Value::as_str))
                .or_else(|| item.get("model").and_then(Value::as_str));
            if let Some(name) = raw {
                let cleaned = name.trim().strip_prefix("models/").unwrap_or(name.trim());
                if !cleaned.is_empty() {
                    out.insert(cleaned.to_string());
                }
            }
        }
    };

    if let Some(arr) = value.get("data").and_then(Value::as_array) {
        collect_from(arr, &mut set);
    }
    if let Some(arr) = value.get("models").and_then(Value::as_array) {
        collect_from(arr, &mut set);
    }
    if let Some(arr) = value.as_array() {
        collect_from(arr, &mut set);
    }
    set.into_iter().collect()
}

pub async fn fetch_remote_models(
    protocol: Protocol,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<String>, String> {
    let key = api_key.trim();
    if protocol != Protocol::Ollama && key.is_empty() {
        return Err("请先填写 API 密钥后再拉取模型列表".to_string());
    }
    let url = build_models_url(protocol, base_url, key);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .connect_timeout(Duration::from_secs(6))
        .user_agent("HexHelper/0.2")
        .build()
        .map_err(|error| format!("初始化网络客户端失败：{error}"))?;

    let mut req = client.get(&url);
    match protocol {
        Protocol::OpenAiChat | Protocol::OpenAiResponses => {
            if !key.is_empty() {
                req = req.bearer_auth(key);
            }
        }
        Protocol::Anthropic => {
            if !key.is_empty() {
                req = req
                    .header("x-api-key", key)
                    .header("anthropic-version", "2023-06-01");
            }
        }
        Protocol::Ollama => {
            if !key.is_empty() {
                req = req.bearer_auth(key);
            }
        }
        Protocol::Gemini => {}
    }

    let response = req
        .send()
        .await
        .map_err(|error| format!("请求模型列表失败：{error}"))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|error| format!("读取模型响应失败：{error}"))?;
    if !status.is_success() {
        let snippet: String = body.trim().chars().take(120).collect();
        return Err(format!("模型接口返回 {status}：{snippet}"));
    }
    let value: Value =
        serde_json::from_str(&body).map_err(|error| format!("解析模型列表 JSON 失败：{error}"))?;
    let models = parse_models_response(&value);
    if models.is_empty() {
        return Err("接口返回成功，但未发现可用模型".to_string());
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_models_urls_for_all_five_protocols() {
        assert_eq!(
            build_models_url(Protocol::OpenAiChat, "https://api.deepseek.com/v1", "k"),
            "https://api.deepseek.com/v1/models"
        );
        assert_eq!(
            build_models_url(Protocol::OpenAiResponses, "https://ollama.com", "k"),
            "https://ollama.com/v1/models"
        );
        assert_eq!(
            build_models_url(Protocol::Anthropic, "https://api.anthropic.com", "k"),
            "https://api.anthropic.com/v1/models"
        );
        assert_eq!(
            build_models_url(Protocol::Gemini, "", "abc"),
            "https://generativelanguage.googleapis.com/v1beta/models?key=abc"
        );
        assert_eq!(
            build_models_url(Protocol::Ollama, "http://127.0.0.1:11434", ""),
            "http://127.0.0.1:11434/api/tags"
        );
    }

    #[test]
    fn parses_openai_ollama_and_gemini_model_payloads() {
        let openai = serde_json::json!({"data": [{"id": "deepseek-chat"}, {"id": "deepseek-reasoner"}]});
        assert_eq!(
            parse_models_response(&openai),
            vec!["deepseek-chat", "deepseek-reasoner"]
        );

        let ollama = serde_json::json!({"models": [{"name": "glm-5.3-flash"}, {"name": "qwen2.5:7b"}]});
        assert_eq!(
            parse_models_response(&ollama),
            vec!["glm-5.3-flash", "qwen2.5:7b"]
        );

        let gemini = serde_json::json!({"models": [{"name": "models/gemini-2.5-flash"}]});
        assert_eq!(parse_models_response(&gemini), vec!["gemini-2.5-flash"]);
    }
}
