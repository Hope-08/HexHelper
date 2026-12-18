use std::collections::HashMap;
use std::time::Duration;

use genai::adapter::AdapterKind;
use genai::chat::{ChatMessage, ChatOptions, ChatRequest, ReasoningEffort as GenaiReasoningEffort};
use genai::resolver::{AuthData, Endpoint, ServiceTargetResolver};
use genai::{Headers, ModelIden, ServiceTarget};

use super::config::{AppConfig, LlmProfile, Protocol, ReasoningEffort};
use super::prompt::{build_prompt, parse_advice_json, AdviceRequest, AdviceResponse};
use super::{LlmAdvisor, LlmError};

const DEFAULT_OPENAI_BASE: &str = "https://api.openai.com/v1";
const DEFAULT_ANTHROPIC_BASE: &str = "https://api.anthropic.com/v1";
const DEFAULT_GEMINI_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
const DEFAULT_OLLAMA_BASE: &str = "http://127.0.0.1:11434";

pub struct LlmClient {
    profile_name: String,
    profile: LlmProfile,
    timeout: Duration,
    http: reqwest::Client,
}

impl LlmClient {
    pub fn new(profile_name: String, profile: LlmProfile, timeout_ms: u64) -> Result<Self, LlmError> {
        let timeout = Duration::from_millis(timeout_ms.max(1));
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|error| LlmError::HttpClient(error.to_string()))?;
        Ok(Self {
            profile_name,
            profile,
            timeout,
            http,
        })
    }

    pub fn from_config(config: &AppConfig) -> Result<Self, LlmError> {
        let resolved = config
            .llm
            .resolve()
            .map_err(|error| LlmError::Config(error.to_string()))?;
        Self::new(resolved.name, resolved.profile, resolved.timeout_ms)
    }

    pub fn profile_name(&self) -> &str {
        &self.profile_name
    }

    pub fn protocol(&self) -> Protocol {
        self.profile.protocol
    }

    pub async fn complete(&self, system: &str, user: &str) -> Result<String, LlmError> {
        if self.profile.protocol != Protocol::Ollama && self.profile.api_key.trim().is_empty() {
            return Err(LlmError::MissingApiKey(self.profile_name.clone()));
        }
        match self.profile.protocol {
            Protocol::OpenAiResponses => self.complete_openai_responses(system, user).await,
            Protocol::OpenAiChat | Protocol::Anthropic | Protocol::Gemini | Protocol::Ollama => {
                self.complete_via_genai(system, user).await
            }
        }
    }

    fn normalized_base_url(&self) -> String {
        let raw = self.profile.base_url.trim().trim_end_matches('/');
        match self.profile.protocol {
            Protocol::OpenAiChat => {
                let base = if raw.is_empty() { DEFAULT_OPENAI_BASE } else { raw };
                format!("{base}/")
            }
            Protocol::OpenAiResponses => {
                let base = if raw.is_empty() { DEFAULT_OPENAI_BASE } else { raw };
                if base.ends_with("/responses") {
                    base.to_string()
                } else {
                    format!("{base}/responses")
                }
            }
            Protocol::Anthropic => {
                let base = if raw.is_empty() {
                    DEFAULT_ANTHROPIC_BASE.to_string()
                } else if raw.ends_with("/v1") {
                    raw.to_string()
                } else {
                    format!("{raw}/v1")
                };
                format!("{base}/")
            }
            Protocol::Gemini => {
                let base = if raw.is_empty() { DEFAULT_GEMINI_BASE } else { raw };
                format!("{base}/")
            }
            Protocol::Ollama => {
                let base = if raw.is_empty() { DEFAULT_OLLAMA_BASE } else { raw };
                format!("{base}/")
            }
        }
    }

    fn genai_adapter_kind(&self) -> Result<AdapterKind, LlmError> {
        match self.profile.protocol {
            Protocol::OpenAiChat => Ok(AdapterKind::OpenAI),
            Protocol::Anthropic => Ok(AdapterKind::Anthropic),
            Protocol::Gemini => Ok(AdapterKind::Gemini),
            Protocol::Ollama => Ok(AdapterKind::Ollama),
            Protocol::OpenAiResponses => Err(LlmError::UnsupportedProtocol(
                "openai_responses 使用 reqwest 适配器".to_string(),
            )),
        }
    }

    async fn complete_via_genai(&self, system: &str, user: &str) -> Result<String, LlmError> {
        let adapter_kind = self.genai_adapter_kind()?;
        let endpoint = self.normalized_base_url();
        let model_name = self.profile.model.clone();
        let api_key = self.profile.api_key.trim();
        let auth = if api_key.is_empty() {
            AuthData::None
        } else {
            AuthData::from_single(api_key.to_string())
        };
        let mut extra_headers: Vec<(String, String)> = self
            .profile
            .extra_headers
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        // genai 0.7 的 Ollama 适配器会忽略 AuthData，需要显式附带 Bearer 头以兼容 Ollama Cloud。
        if self.profile.protocol == Protocol::Ollama && !api_key.is_empty() {
            extra_headers.push((
                "Authorization".to_string(),
                format!("Bearer {api_key}"),
            ));
        }

        let target_resolver = ServiceTargetResolver::from_resolver_fn(
            move |_service_target: ServiceTarget| -> Result<ServiceTarget, genai::resolver::Error> {
                Ok(ServiceTarget {
                    endpoint: Endpoint::from_owned(endpoint.clone()),
                    auth: auth.clone(),
                    model: ModelIden::new(adapter_kind, model_name.clone()),
                })
            },
        );

        let web_config = genai::WebConfig::default().with_timeout(self.timeout);
        let client = genai::Client::builder()
            .with_service_target_resolver(target_resolver)
            .with_web_config(web_config)
            .build()
            .map_err(|error| LlmError::Genai(error.to_string()))?;

        let chat_request = ChatRequest::from_system(system.to_string())
            .append_message(ChatMessage::user(user.to_string()));

        let mut options = ChatOptions::default()
            .with_temperature(0.2)
            .with_max_tokens(self.profile.max_tokens);
        if let Some(effort) = self.profile.reasoning_effort {
            options = options.with_reasoning_effort(to_genai_reasoning_effort(effort));
        }
        if !extra_headers.is_empty() {
            options = options.with_extra_headers(Headers::from(extra_headers));
        }

        let response = client
            .exec_chat(
                ModelIden::new(adapter_kind, self.profile.model.clone()),
                chat_request,
                Some(&options),
            )
            .await
            .map_err(|error| LlmError::Genai(error.to_string()))?;

        response
            .into_first_text()
            .ok_or_else(|| LlmError::Parse("LLM 响应中没有文本内容".to_string()))
    }

    async fn complete_openai_responses(
        &self,
        system: &str,
        user: &str,
    ) -> Result<String, LlmError> {
        let url = self.normalized_base_url();
        let mut body = serde_json::json!({
            "model": self.profile.model,
            "instructions": system,
            "input": user,
            "max_output_tokens": self.profile.max_tokens,
        });
        if let Some(effort) = self.profile.reasoning_effort {
            body["reasoning"] = serde_json::json!({ "effort": effort.as_str() });
        }

        let mut request = self
            .http
            .post(&url)
            .bearer_auth(&self.profile.api_key)
            .json(&body);
        for (key, value) in &self.profile.extra_headers {
            request = request.header(key.as_str(), value.as_str());
        }

        let response = request.send().await.map_err(|source| LlmError::Http {
            url: url.clone(),
            source,
        })?;
        let status = response.status();
        let text = response.text().await.map_err(|source| LlmError::Http {
            url: url.clone(),
            source,
        })?;
        if !status.is_success() {
            return Err(LlmError::Status {
                status: status.as_u16(),
                url,
                body: text,
            });
        }

        extract_openai_responses_text(&text)
    }
}

fn to_genai_reasoning_effort(effort: ReasoningEffort) -> GenaiReasoningEffort {
    match effort {
        ReasoningEffort::None => GenaiReasoningEffort::Zero,
        ReasoningEffort::Low => GenaiReasoningEffort::Low,
        ReasoningEffort::Medium => GenaiReasoningEffort::Medium,
        ReasoningEffort::High => GenaiReasoningEffort::High,
        ReasoningEffort::XHigh => GenaiReasoningEffort::XHigh,
        ReasoningEffort::Max => GenaiReasoningEffort::Max,
    }
}

fn extract_openai_responses_text(raw: &str) -> Result<String, LlmError> {
    let value: serde_json::Value = serde_json::from_str(raw)
        .map_err(|error| LlmError::Parse(format!("OpenAI Responses 响应不是合法 JSON ({error}): {raw}")))?;

    if let Some(text) = value.get("output_text").and_then(|item| item.as_str()) {
        if !text.trim().is_empty() {
            return Ok(text.to_string());
        }
    }

    if let Some(items) = value.get("output").and_then(|item| item.as_array()) {
        let mut texts = Vec::new();
        for item in items {
            let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("message");
            if item_type != "message" {
                continue;
            }
            if let Some(parts) = item.get("content").and_then(|v| v.as_array()) {
                for part in parts {
                    if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                        texts.push(text.to_string());
                    }
                }
            }
        }
        let joined = texts.join("");
        if !joined.trim().is_empty() {
            return Ok(joined);
        }
    }

    Err(LlmError::Parse(format!(
        "OpenAI Responses 响应缺少文本字段: {raw}"
    )))
}

#[async_trait::async_trait]
impl LlmAdvisor for LlmClient {
    async fn advise(&self, request: &AdviceRequest) -> Result<AdviceResponse, LlmError> {
        let (system, user) = build_prompt(request);
        let text = self.complete(&system, &user).await?;
        parse_advice_json(&text)
    }
}

#[allow(dead_code)]
fn _assert_headers_map_compatible(_headers: HashMap<String, String>) {}
