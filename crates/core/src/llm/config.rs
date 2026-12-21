use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_timeout_ms() -> u64 {
    15000
}

fn default_max_tokens() -> u32 {
    2048
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ItemDataSource {
    #[default]
    Aramhex,
    Tencent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ItemHudMode {
    #[default]
    Full,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    None,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl ReasoningEffort {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReasoningEffort::None => "none",
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
            ReasoningEffort::XHigh => "xhigh",
            ReasoningEffort::Max => "max",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "gemini")]
    Gemini,
    #[serde(rename = "ollama")]
    Ollama,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Protocol::OpenAiChat => "openai_chat",
            Protocol::OpenAiResponses => "openai_responses",
            Protocol::Anthropic => "anthropic",
            Protocol::Gemini => "gemini",
            Protocol::Ollama => "ollama",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AppConfig {
    pub llm: LlmConfig,
    #[serde(default)]
    pub item_source: ItemDataSource,
    #[serde(default)]
    pub item_hud_mode: ItemHudMode,
    #[serde(default = "default_true")]
    pub item_hud_enabled: bool,
    #[serde(default)]
    pub item_hud_always_show: bool,
    #[serde(default = "default_true")]
    pub card_hud_enabled: bool,
    /// 海克斯 HUD 数据源（aramhex / tencent），独立于装备与选人 HUD。
    #[serde(default)]
    pub card_source: ItemDataSource,
    /// 选人 HUD 开关，默认开启。
    #[serde(default = "default_true")]
    pub champ_select_hud_enabled: bool,
    /// 选人 HUD 数据源（aramhex / tencent），默认 aramhex。
    #[serde(default)]
    pub champ_select_source: ItemDataSource,
    #[serde(default = "default_true")]
    pub auto_detect: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LlmConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub active_profile: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub profiles: HashMap<String, LlmProfile>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LlmProfile {
    pub protocol: Protocol,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub model: String,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default)]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ResolvedLlmProfile {
    pub name: String,
    pub profile: LlmProfile,
    pub timeout_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("读取配置失败 ({path}): {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("配置 JSON 解析失败: {0}")]
    Json(#[from] serde_json::Error),
    #[error("active_profile '{0}' 不存在于 profiles 中")]
    ProfileNotFound(String),
}

impl AppConfig {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_str(&text)
    }

    pub fn from_str(text: &str) -> Result<Self, ConfigError> {
        Ok(serde_json::from_str(text)?)
    }
}

impl LlmConfig {
    pub fn resolve(&self) -> Result<ResolvedLlmProfile, ConfigError> {
        let profile = self
            .profiles
            .get(&self.active_profile)
            .cloned()
            .ok_or_else(|| ConfigError::ProfileNotFound(self.active_profile.clone()))?;
        let timeout_ms = profile.timeout_ms.unwrap_or(self.timeout_ms).max(1);
        Ok(ResolvedLlmProfile {
            name: self.active_profile.clone(),
            profile,
            timeout_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spec_example_config() {
        let config_text = include_str!("../../../../config.example.json");
        let config = AppConfig::from_str(config_text).expect("example config parses");
        assert!(config.llm.enabled);
        assert_eq!(config.llm.active_profile, "default");
        assert_eq!(config.llm.timeout_ms, 15000);
        assert_eq!(config.llm.profiles.len(), 5);
        assert_eq!(
            config.llm.profiles["default"].protocol,
            Protocol::OpenAiChat
        );
        assert_eq!(
            config.llm.profiles["openai_responses_example"].protocol,
            Protocol::OpenAiResponses
        );
        assert_eq!(
            config.llm.profiles["anthropic_example"].protocol,
            Protocol::Anthropic
        );
        assert_eq!(config.llm.profiles["gemini_example"].protocol, Protocol::Gemini);
        assert_eq!(config.llm.profiles["ollama_local"].protocol, Protocol::Ollama);
        for profile in config.llm.profiles.values() {
            assert_eq!(profile.max_tokens, 2048);
            assert!(profile.base_url.is_empty());
            assert!(profile.model.is_empty());
        }
        assert_eq!(
            config.llm.profiles["openai_responses_example"].reasoning_effort,
            Some(ReasoningEffort::Low)
        );
        assert_eq!(config.llm.profiles["default"].reasoning_effort, None);
    }

    #[test]
    fn max_tokens_defaults_to_2048_when_absent() {
        let text = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "default",
                "profiles": {
                    "default": {
                        "protocol": "openai_chat",
                        "base_url": "http://127.0.0.1:1/v1",
                        "api_key": "k",
                        "model": "m"
                    }
                }
            }
        }"#;
        let config = AppConfig::from_str(text).unwrap();
        let profile = &config.llm.profiles["default"];
        assert_eq!(profile.max_tokens, 2048);
        assert_eq!(profile.reasoning_effort, None);
        assert_eq!(config.llm.timeout_ms, 15000);
    }

    #[test]
    fn parses_max_tokens_and_reasoning_effort_values() {
        for (raw, expected) in [
            ("none", ReasoningEffort::None),
            ("low", ReasoningEffort::Low),
            ("medium", ReasoningEffort::Medium),
            ("high", ReasoningEffort::High),
            ("xhigh", ReasoningEffort::XHigh),
            ("max", ReasoningEffort::Max),
        ] {
            let text = format!(
                r#"{{
                    "llm": {{
                        "active_profile": "p",
                        "profiles": {{
                            "p": {{
                                "protocol": "openai_responses",
                                "model": "m",
                                "max_tokens": 4096,
                                "reasoning_effort": "{raw}"
                            }}
                        }}
                    }}
                }}"#
            );
            let config = AppConfig::from_str(&text).unwrap();
            let profile = &config.llm.profiles["p"];
            assert_eq!(profile.max_tokens, 4096);
            assert_eq!(profile.reasoning_effort, Some(expected));
            assert_eq!(expected.as_str(), raw);
        }

        let invalid = r#"{
            "llm": {
                "active_profile": "p",
                "profiles": {
                    "p": {
                        "protocol": "openai_responses",
                        "model": "m",
                        "reasoning_effort": "extreme"
                    }
                }
            }
        }"#;
        assert!(AppConfig::from_str(invalid).is_err());
    }

    #[test]
    fn profile_timeout_overrides_global_timeout() {
        let text = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "custom",
                "timeout_ms": 4000,
                "profiles": {
                    "custom": {
                        "protocol": "openai_responses",
                        "base_url": "http://127.0.0.1:1/v1",
                        "api_key": "k",
                        "model": "m",
                        "timeout_ms": 900
                    }
                }
            }
        }"#;
        let config = AppConfig::from_str(text).unwrap();
        let resolved = config.llm.resolve().unwrap();
        assert_eq!(resolved.timeout_ms, 900);
    }

    #[test]
    fn legacy_hotkeys_field_is_ignored() {
        let legacy = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "default",
                "profiles": {}
            },
            "hotkeys": {
                "trigger_analyze": "Ctrl+F5",
                "toggle_item_hud": "F9",
                "toggle_visibility": "F10"
            }
        }"#;
        let config = AppConfig::from_str(legacy).unwrap();
        assert_eq!(config.item_source, ItemDataSource::Aramhex);
        assert_eq!(config.item_hud_mode, ItemHudMode::Full);
        assert!(config.item_hud_enabled);
        assert!(!config.item_hud_always_show);
        assert!(config.card_hud_enabled);
        assert_eq!(config.card_source, ItemDataSource::Aramhex);
        assert!(config.champ_select_hud_enabled);
        assert_eq!(config.champ_select_source, ItemDataSource::Aramhex);
        assert!(config.auto_detect);
    }

    #[test]
    fn missing_settings_fields_use_defaults() {
        let text = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "default",
                "profiles": {}
            }
        }"#;
        let config = AppConfig::from_str(text).unwrap();
        assert_eq!(config.item_source, ItemDataSource::Aramhex);
        assert_eq!(config.item_hud_mode, ItemHudMode::Full);
        assert!(config.item_hud_enabled);
        assert!(!config.item_hud_always_show);
        assert!(config.card_hud_enabled);
        assert_eq!(config.card_source, ItemDataSource::Aramhex);
        assert!(config.champ_select_hud_enabled);
        assert_eq!(config.champ_select_source, ItemDataSource::Aramhex);
        assert!(config.auto_detect);
    }

    #[test]
    fn settings_fields_serialize_and_deserialize() {
        let text = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "default",
                "profiles": {}
            },
            "item_source": "tencent",
            "item_hud_mode": "compact",
            "item_hud_enabled": false,
            "item_hud_always_show": true,
            "card_hud_enabled": false,
            "card_source": "tencent",
            "champ_select_hud_enabled": false,
            "champ_select_source": "tencent",
            "auto_detect": false
        }"#;
        let config = AppConfig::from_str(text).unwrap();
        assert_eq!(config.item_source, ItemDataSource::Tencent);
        assert_eq!(config.item_hud_mode, ItemHudMode::Compact);
        assert!(!config.item_hud_enabled);
        assert!(config.item_hud_always_show);
        assert!(!config.card_hud_enabled);
        assert_eq!(config.card_source, ItemDataSource::Tencent);
        assert!(!config.champ_select_hud_enabled);
        assert_eq!(config.champ_select_source, ItemDataSource::Tencent);
        assert!(!config.auto_detect);

        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(value["item_source"].as_str(), Some("tencent"));
        assert_eq!(value["item_hud_mode"].as_str(), Some("compact"));
        assert_eq!(value["item_hud_enabled"].as_bool(), Some(false));
        assert_eq!(value["item_hud_always_show"].as_bool(), Some(true));
        assert_eq!(value["card_hud_enabled"].as_bool(), Some(false));
        assert_eq!(value["card_source"].as_str(), Some("tencent"));
        assert_eq!(value["champ_select_hud_enabled"].as_bool(), Some(false));
        assert_eq!(value["champ_select_source"].as_str(), Some("tencent"));
        assert_eq!(value["auto_detect"].as_bool(), Some(false));

        let reparsed: AppConfig = serde_json::from_value(value).unwrap();
        assert_eq!(reparsed.item_source, ItemDataSource::Tencent);
        assert_eq!(reparsed.item_hud_mode, ItemHudMode::Compact);
        assert_eq!(reparsed.card_source, ItemDataSource::Tencent);
        assert_eq!(reparsed.champ_select_source, ItemDataSource::Tencent);
        assert!(!reparsed.champ_select_hud_enabled);

        let default_text = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "default",
                "profiles": {}
            }
        }"#;
        let defaults = AppConfig::from_str(default_text).unwrap();
        let default_value = serde_json::to_value(&defaults).unwrap();
        assert_eq!(default_value["item_source"].as_str(), Some("aramhex"));
        assert_eq!(default_value["item_hud_mode"].as_str(), Some("full"));
        assert_eq!(default_value["card_source"].as_str(), Some("aramhex"));
        assert_eq!(default_value["champ_select_hud_enabled"].as_bool(), Some(true));
        assert_eq!(default_value["champ_select_source"].as_str(), Some("aramhex"));
        let default_reparsed: AppConfig = serde_json::from_value(default_value).unwrap();
        assert_eq!(default_reparsed.item_source, ItemDataSource::Aramhex);
        assert_eq!(default_reparsed.item_hud_mode, ItemHudMode::Full);
        assert!(default_reparsed.champ_select_hud_enabled);
    }

    #[test]
    fn missing_active_profile_is_reported() {
        let text = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "missing",
                "timeout_ms": 4000,
                "profiles": {}
            }
        }"#;
        let config = AppConfig::from_str(text).unwrap();
        assert!(matches!(
            config.llm.resolve(),
            Err(ConfigError::ProfileNotFound(_))
        ));
    }
}
