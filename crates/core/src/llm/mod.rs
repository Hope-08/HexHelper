pub mod client;
pub mod config;
pub mod prompt;

pub use client::LlmClient;
pub use config::{
    AppConfig, ConfigError, HotkeyConfig, LlmConfig, LlmProfile, Protocol, ReasoningEffort,
    ResolvedLlmProfile,
};
pub use prompt::{
    build_prompt, localize_core_builds, parse_advice_json, AdviceCandidate, AdviceHero,
    AdvicePickedAugment, AdviceRequest, AdviceResponse, SYSTEM_PROMPT,
};

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("LLM 配置错误: {0}")]
    Config(String),
    #[error("缺少 API Key (profile={0})")]
    MissingApiKey(String),
    #[error("HTTP 客户端构建失败: {0}")]
    HttpClient(String),
    #[error("HTTP 请求失败 ({url}): {source}")]
    Http {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("LLM 服务返回错误状态 {status} ({url}): {body}")]
    Status {
        status: u16,
        url: String,
        body: String,
    },
    #[error("genai 调用失败: {0}")]
    Genai(String),
    #[error("LLM 响应解析失败: {0}")]
    Parse(String),
    #[error("不支持的协议: {0}")]
    UnsupportedProtocol(String),
}

/// 统一的多协议 LLM 建议接口。
#[async_trait::async_trait]
pub trait LlmAdvisor: Send + Sync {
    async fn advise(&self, request: &AdviceRequest) -> Result<AdviceResponse, LlmError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ranker::Tag;
    use crate::test_support::{start_mock, MockRequest, MockResponse};
    use std::collections::HashMap;

    const ADVICE_JSON: &str = r#"{"pick":"无限循环往复","should_reroll":false,"synergy":"无明显质变","counter_note":"敌方前排较多","build_shift":"正常出装","confidence":"高"}"#;
    const FENCED_ADVICE: &str = "```json\n{\"pick\":\"无限循环往复\",\"should_reroll\":false,\"synergy\":\"无明显质变\",\"counter_note\":\"敌方前排较多\",\"build_shift\":\"正常出装\",\"confidence\":\"高\"}\n```";

    fn sample_request() -> AdviceRequest {
        AdviceRequest {
            hero: AdviceHero {
                name: "拉克丝".to_string(),
                title: "光辉女郎".to_string(),
                win_rate: 0.489896,
                core_builds: vec![vec!["6655".to_string(), "3089".to_string()]],
            },
            picked: vec![AdvicePickedAugment {
                name: "珠光护手".to_string(),
                description: "你的技能可以造成暴击。".to_string(),
            }],
            candidates: vec![AdviceCandidate {
                name: "无限循环往复".to_string(),
                rarity: "prismatic".to_string(),
                description: "获得数值技能急速。".to_string(),
                all_win_rate: 0.514283,
                all_games: 63399,
                all_wilson: 0.51024,
                top_win_rate: 0.508391,
                top_games: 3039,
                top_wilson: 0.491,
                tags: vec![Tag::HighEloGem],
            }],
            enemies: vec!["赛恩".to_string(), "奥恩".to_string()],
        }
    }

    fn profile(protocol: Protocol, base_url: String) -> LlmProfile {
        let mut extra_headers = HashMap::new();
        extra_headers.insert("X-Hex-Test".to_string(), "hexhelper".to_string());
        LlmProfile {
            protocol,
            base_url,
            api_key: if protocol == Protocol::Ollama {
                String::new()
            } else {
                "test-key".to_string()
            },
            model: match protocol {
                Protocol::OpenAiChat => "deepseek-chat".to_string(),
                Protocol::OpenAiResponses => "gpt-4.1-mini".to_string(),
                Protocol::Anthropic => "claude-3-5-haiku-latest".to_string(),
                Protocol::Gemini => "gemini-2.5-flash".to_string(),
                Protocol::Ollama => "qwen2.5:7b".to_string(),
            },
            extra_headers,
            max_tokens: 2048,
            reasoning_effort: None,
            timeout_ms: None,
        }
    }

    async fn run_protocol_case(protocol: Protocol, base_url: String, check: impl Fn(&MockRequest) + Send + Sync + 'static) {
        let mock = start_mock(move |request| {
            check(request);
            let response_body = match request.path.as_str() {
                path if path.contains("chat/completions") => format!(
                    r#"{{"id":"chatcmpl-1","object":"chat.completion","model":"deepseek-chat","choices":[{{"index":0,"message":{{"role":"assistant","content":{} }},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":20,"total_tokens":30}}}}"#,
                    serde_json::to_string(ADVICE_JSON).unwrap()
                ),
                path if path.contains("/responses") => format!(
                    r#"{{"id":"resp_1","object":"response","model":"gpt-4.1-mini","output":[{{"type":"message","id":"msg_1","role":"assistant","status":"completed","content":[{{"type":"output_text","text":{}}}]}}]}}"#,
                    serde_json::to_string(ADVICE_JSON).unwrap()
                ),
                path if path.contains("/messages") => format!(
                    r#"{{"id":"msg_1","type":"message","role":"assistant","model":"claude-3-5-haiku-latest","content":[{{"type":"text","text":{}}}],"stop_reason":"end_turn","usage":{{"input_tokens":10,"output_tokens":20}}}}"#,
                    serde_json::to_string(ADVICE_JSON).unwrap()
                ),
                path if path.contains(":generateContent") => format!(
                    r#"{{"candidates":[{{"content":{{"role":"model","parts":[{{"text":{}}}]}},"finishReason":"STOP"}}],"usageMetadata":{{"promptTokenCount":10,"candidatesTokenCount":20,"totalTokenCount":30}}}}"#,
                    serde_json::to_string(ADVICE_JSON).unwrap()
                ),
                path if path.contains("/api/chat") => format!(
                    r#"{{"model":"qwen2.5:7b","created_at":"2026-12-17T00:00:00Z","message":{{"role":"assistant","content":{}}},"done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":20}}"#,
                    serde_json::to_string(ADVICE_JSON).unwrap()
                ),
                other => return MockResponse::status(404, format!("unexpected path {other}")),
            };
            MockResponse::json(response_body)
        })
        .await;

        let actual_base = base_url.replace("{BASE}", &mock.base_url);
        let client = LlmClient::new(
            "test".to_string(),
            profile(protocol, actual_base),
            5000,
        )
        .unwrap();

        let advisor: &dyn LlmAdvisor = &client;
        let response = advisor
            .advise(&sample_request())
            .await
            .expect("advise via mock server");
        assert_eq!(response.pick, "无限循环往复");
        assert!(!response.should_reroll);
        assert_eq!(response.synergy, "无明显质变");
        assert_eq!(response.confidence, "高");

        let requests = mock.requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "exactly one HTTP request expected");
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert!(request.body.contains("拉克丝"));
        assert!(request.body.contains("无限循环往复"));
        assert_eq!(request.headers.get("x-hex-test").map(String::as_str), Some("hexhelper"));
    }

    #[tokio::test]
    async fn openai_chat_protocol_routes_and_parses() {
        run_protocol_case(Protocol::OpenAiChat, "{BASE}/v1".to_string(), |request| {
            assert_eq!(request.path, "/v1/chat/completions");
            assert_eq!(
                request.headers.get("authorization").map(String::as_str),
                Some("Bearer test-key")
            );
            assert!(request.body.contains("\"model\":\"deepseek-chat\""));
        })
        .await;
    }

    #[tokio::test]
    async fn openai_responses_protocol_routes_and_parses() {
        run_protocol_case(Protocol::OpenAiResponses, "{BASE}/v1".to_string(), |request| {
            assert_eq!(request.path, "/v1/responses");
            assert_eq!(
                request.headers.get("authorization").map(String::as_str),
                Some("Bearer test-key")
            );
            assert!(request.body.contains("\"model\":\"gpt-4.1-mini\""));
            assert!(request.body.contains("\"instructions\""));
            assert!(request.body.contains("\"input\""));
            assert!(request.body.contains("\"max_output_tokens\":2048"));
            assert!(!request.body.contains("\"reasoning\""));
        })
        .await;
    }

    #[tokio::test]
    async fn openai_responses_passes_max_tokens_and_reasoning_effort() {
        let mock = start_mock(|request| {
            assert_eq!(request.path, "/v1/responses");
            assert!(request.body.contains("\"max_output_tokens\":4096"));
            assert!(request.body.contains("\"reasoning\":{\"effort\":\"medium\"}"));
            MockResponse::json(format!(
                r#"{{"output_text":{}}}"#,
                serde_json::to_string(ADVICE_JSON).unwrap()
            ))
        })
        .await;
        let mut profile = profile(Protocol::OpenAiResponses, format!("{}/v1", mock.base_url));
        profile.max_tokens = 4096;
        profile.reasoning_effort = Some(ReasoningEffort::Medium);
        let client = LlmClient::new("test".to_string(), profile, 5000).unwrap();
        let response = client.advise(&sample_request()).await.unwrap();
        assert_eq!(response.pick, "无限循环往复");
    }

    #[tokio::test]
    async fn openai_chat_passes_max_tokens_and_reasoning_effort() {
        let mock = start_mock(|request| {
            assert_eq!(request.path, "/v1/chat/completions");
            assert!(request.body.contains("\"max_tokens\":4096"));
            assert!(request.body.contains("\"reasoning_effort\":\"high\""));
            MockResponse::json(format!(
                r#"{{"id":"chatcmpl-1","object":"chat.completion","model":"deepseek-chat","choices":[{{"index":0,"message":{{"role":"assistant","content":{}}},"finish_reason":"stop"}}]}}"#,
                serde_json::to_string(ADVICE_JSON).unwrap()
            ))
        })
        .await;
        let mut profile = profile(Protocol::OpenAiChat, format!("{}/v1", mock.base_url));
        profile.max_tokens = 4096;
        profile.reasoning_effort = Some(ReasoningEffort::High);
        let client = LlmClient::new("test".to_string(), profile, 5000).unwrap();
        let response = client.advise(&sample_request()).await.unwrap();
        assert_eq!(response.pick, "无限循环往复");
    }

    #[tokio::test]
    async fn anthropic_protocol_routes_and_parses() {
        run_protocol_case(Protocol::Anthropic, "{BASE}".to_string(), |request| {
            assert_eq!(request.path, "/v1/messages");
            assert_eq!(
                request.headers.get("x-api-key").map(String::as_str),
                Some("test-key")
            );
            assert!(request.headers.contains_key("anthropic-version"));
            assert!(request.body.contains("\"model\":\"claude-3-5-haiku-latest\""));
        })
        .await;
    }

    #[tokio::test]
    async fn gemini_protocol_routes_and_parses() {
        run_protocol_case(Protocol::Gemini, "{BASE}/v1beta".to_string(), |request| {
            assert_eq!(
                request.path,
                "/v1beta/models/gemini-2.5-flash:generateContent"
            );
            assert_eq!(
                request.headers.get("x-goog-api-key").map(String::as_str),
                Some("test-key")
            );
            assert!(request.body.contains("拉克丝"));
        })
        .await;
    }

    #[tokio::test]
    async fn ollama_protocol_routes_and_parses_without_api_key() {
        run_protocol_case(Protocol::Ollama, "{BASE}".to_string(), |request| {
            assert_eq!(request.path, "/api/chat");
            assert!(!request.headers.contains_key("authorization"));
            assert!(request.body.contains("\"model\":\"qwen2.5:7b\""));
        })
        .await;
    }

    #[tokio::test]
    async fn responses_parser_accepts_output_text_fallback() {
        let mock = start_mock(|request| {
            assert_eq!(request.path, "/v1/responses");
            MockResponse::json(format!(
                r#"{{"output_text":{}}}"#,
                serde_json::to_string(FENCED_ADVICE).unwrap()
            ))
        })
        .await;
        let client = LlmClient::new(
            "test".to_string(),
            profile(Protocol::OpenAiResponses, format!("{}/v1", mock.base_url)),
            5000,
        )
        .unwrap();
        let response = client.advise(&sample_request()).await.unwrap();
        assert_eq!(response.pick, "无限循环往复");
    }

    #[tokio::test]
    async fn missing_api_key_is_rejected_before_network() {
        let mut profile = profile(Protocol::OpenAiChat, "http://127.0.0.1:9/v1".to_string());
        profile.api_key = String::new();
        let client = LlmClient::new("test".to_string(), profile, 500).unwrap();
        let error = client.advise(&sample_request()).await.expect_err("should fail");
        assert!(matches!(error, LlmError::MissingApiKey(_)));
    }

    #[tokio::test]
    async fn ollama_protocol_sends_bearer_auth_when_api_key_is_set() {
        let mock = start_mock(|request| {
            assert_eq!(request.path, "/api/chat");
            assert_eq!(
                request.headers.get("authorization").map(String::as_str),
                Some("Bearer ollama-cloud-key")
            );
            assert!(request.body.contains("\"model\":\"qwen2.5:7b\""));
            MockResponse::json(format!(
                r#"{{"model":"qwen2.5:7b","created_at":"2026-12-17T00:00:00Z","message":{{"role":"assistant","content":{}}},"done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":20}}"#,
                serde_json::to_string(ADVICE_JSON).unwrap()
            ))
        })
        .await;

        let mut profile = profile(Protocol::Ollama, mock.base_url.clone());
        profile.api_key = "  ollama-cloud-key  ".to_string();
        let client = LlmClient::new("test".to_string(), profile, 5000).unwrap();
        let response = client.advise(&sample_request()).await.unwrap();
        assert_eq!(response.pick, "无限循环往复");
    }

    #[tokio::test]
    async fn non_success_status_is_surfaced() {
        let mock = start_mock(|_| MockResponse::status(500, r#"{"error":"upstream failure"}"#)).await;
        let client = LlmClient::new(
            "test".to_string(),
            profile(Protocol::OpenAiResponses, format!("{}/v1", mock.base_url)),
            5000,
        )
        .unwrap();
        let error = client.advise(&sample_request()).await.expect_err("should fail");
        match error {
            LlmError::Status { status, body, .. } => {
                assert_eq!(status, 500);
                assert!(body.contains("upstream failure"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }
}
