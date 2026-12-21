use std::collections::{HashMap, HashSet};

use hexhelper_core::{
    AppConfig, ItemDataSource, ItemHudMode, LlmConfig, LlmProfile, Protocol, ReasoningEffort,
};
use serde::{Deserialize, Serialize};

use crate::portable::{mask_api_key, LoadedConfig};

#[derive(Debug, Clone, Serialize)]
pub struct ProfileView {
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub api_key_masked: String,
    pub has_api_key: bool,
    pub model: String,
    pub max_tokens: u32,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileTemplate {
    pub suggested_name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub model: String,
    pub max_tokens: u32,
    pub reasoning_effort: Option<ReasoningEffort>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsView {
    pub config_path: Option<String>,
    pub config_source: String,
    pub save_path: String,
    pub enabled: bool,
    pub auto_detect: bool,
    pub active_profile: String,
    pub timeout_ms: u64,
    pub profiles: Vec<ProfileView>,
    pub templates: Vec<ProfileTemplate>,
    pub item_source: ItemDataSource,
    pub item_hud_mode: ItemHudMode,
    pub item_hud_enabled: bool,
    pub item_hud_always_show: bool,
    pub card_hud_enabled: bool,
    pub card_source: ItemDataSource,
    pub champ_select_hud_enabled: bool,
    pub champ_select_source: ItemDataSource,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileInput {
    pub name: String,
    pub protocol: Protocol,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: Option<bool>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveSettingsRequest {
    pub enabled: bool,
    #[serde(default)]
    pub auto_detect: Option<bool>,
    pub active_profile: String,
    pub timeout_ms: u64,
    pub profiles: Vec<ProfileInput>,
}

pub fn protocol_templates() -> Vec<ProfileTemplate> {
    let example = AppConfig::from_str(crate::portable::EMBEDDED_CONFIG_EXAMPLE)
        .expect("config.example.json 必须包含合法的 LLM 配置");
    let order = [
        Protocol::OpenAiChat,
        Protocol::OpenAiResponses,
        Protocol::Anthropic,
        Protocol::Gemini,
        Protocol::Ollama,
    ];
    order
        .iter()
        .filter_map(|protocol| {
            example
                .llm
                .profiles
                .iter()
                .find(|(_, profile)| profile.protocol == *protocol)
                .map(|(name, profile)| ProfileTemplate {
                    suggested_name: name.clone(),
                    protocol: profile.protocol,
                    base_url: profile.base_url.clone(),
                    model: profile.model.clone(),
                    max_tokens: profile.max_tokens,
                    reasoning_effort: profile.reasoning_effort,
                })
        })
        .collect()
}

pub fn build_settings_view(loaded: &LoadedConfig) -> SettingsView {
    let mut profiles: Vec<ProfileView> = loaded
        .config
        .llm
        .profiles
        .iter()
        .map(|(name, profile)| ProfileView {
            name: name.clone(),
            protocol: profile.protocol,
            base_url: profile.base_url.clone(),
            api_key_masked: mask_api_key(&profile.api_key),
            has_api_key: !profile.api_key.trim().is_empty(),
            model: profile.model.clone(),
            max_tokens: profile.max_tokens,
            reasoning_effort: profile.reasoning_effort,
            timeout_ms: profile.timeout_ms,
        })
        .collect();
    profiles.sort_by(|left, right| left.name.cmp(&right.name));

    SettingsView {
        config_path: loaded.path.as_ref().map(|path| path.display().to_string()),
        config_source: loaded.source.clone(),
        save_path: loaded.save_path.display().to_string(),
        enabled: loaded.config.llm.enabled,
        auto_detect: loaded.config.auto_detect,
        active_profile: loaded.config.llm.active_profile.clone(),
        timeout_ms: loaded.config.llm.timeout_ms,
        profiles,
        templates: protocol_templates(),
        item_source: loaded.config.item_source,
        item_hud_mode: loaded.config.item_hud_mode,
        item_hud_enabled: loaded.config.item_hud_enabled,
        item_hud_always_show: loaded.config.item_hud_always_show,
        card_hud_enabled: loaded.config.card_hud_enabled,
        card_source: loaded.config.card_source,
        champ_select_hud_enabled: loaded.config.champ_select_hud_enabled,
        champ_select_source: loaded.config.champ_select_source,
    }
}

pub fn apply_settings(
    loaded: &LoadedConfig,
    request: &SaveSettingsRequest,
) -> Result<AppConfig, String> {
    if request.timeout_ms == 0 {
        return Err("全局 timeout_ms 必须大于 0".to_string());
    }
    if request.profiles.is_empty() {
        return Err("至少需要保留一个 LLM 配置".to_string());
    }
    let active_profile = request.active_profile.trim().to_string();
    let existing = &loaded.config.llm.profiles;
    let mut profiles = HashMap::new();
    let mut seen = HashSet::new();

    for input in &request.profiles {
        let name = input.name.trim();
        if name.is_empty() {
            return Err("配置名称不能为空".to_string());
        }
        if !seen.insert(name.to_string()) {
            return Err(format!("配置名称重复: {name}"));
        }
        let model = input.model.trim();
        if request.enabled && name == active_profile && model.is_empty() {
            return Err(format!("配置 {name} 缺少 model"));
        }
        let max_tokens = input.max_tokens.unwrap_or(2048);
        if max_tokens == 0 {
            return Err(format!("配置 {name} 的 max_tokens 必须大于 0"));
        }
        if input.timeout_ms == Some(0) {
            return Err(format!("配置 {name} 的 timeout_ms 必须大于 0"));
        }
        let previous = existing.get(name);
        let api_key = if input.clear_api_key.unwrap_or(false) {
            String::new()
        } else if let Some(key) = input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
        {
            key.to_string()
        } else {
            previous.map(|profile| profile.api_key.clone()).unwrap_or_default()
        };
        profiles.insert(
            name.to_string(),
            LlmProfile {
                protocol: input.protocol,
                base_url: input.base_url.trim().to_string(),
                api_key,
                model: model.to_string(),
                max_tokens,
                reasoning_effort: input.reasoning_effort,
                extra_headers: previous
                    .map(|profile| profile.extra_headers.clone())
                    .unwrap_or_default(),
                timeout_ms: input.timeout_ms,
            },
        );
    }

    if !profiles.contains_key(&active_profile) {
        return Err(format!("active_profile '{active_profile}' 不在配置列表中"));
    }

    Ok(AppConfig {
        llm: LlmConfig {
            enabled: request.enabled,
            active_profile,
            timeout_ms: request.timeout_ms,
            profiles,
        },
        // 前端保存 AI 设置时不携带 HUD 字段，沿用磁盘配置中的当前值。
        item_source: loaded.config.item_source,
        item_hud_mode: loaded.config.item_hud_mode,
        item_hud_enabled: loaded.config.item_hud_enabled,
        item_hud_always_show: loaded.config.item_hud_always_show,
        card_hud_enabled: loaded.config.card_hud_enabled,
        card_source: loaded.config.card_source,
        champ_select_hud_enabled: loaded.config.champ_select_hud_enabled,
        champ_select_source: loaded.config.champ_select_source,
        auto_detect: request.auto_detect.unwrap_or(loaded.config.auto_detect),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable::EMBEDDED_CONFIG_EXAMPLE;

    fn loaded_from(text: &str) -> LoadedConfig {
        LoadedConfig {
            config: AppConfig::from_str(text).unwrap(),
            path: None,
            source: "test".to_string(),
            save_path: std::path::PathBuf::from("config.json"),
        }
    }

    #[test]
    fn exposes_all_five_protocol_templates_and_masks_keys_in_view() {
        let loaded = loaded_from(EMBEDDED_CONFIG_EXAMPLE);
        let view = build_settings_view(&loaded);
        assert_eq!(view.templates.len(), 5);
        for protocol in [
            Protocol::OpenAiChat,
            Protocol::OpenAiResponses,
            Protocol::Anthropic,
            Protocol::Gemini,
            Protocol::Ollama,
        ] {
            assert!(
                view.templates.iter().any(|template| template.protocol == protocol),
                "缺少协议模板 {:?}",
                protocol
            );
        }
        assert_eq!(view.profiles.len(), 5);
        assert!(view.profiles.iter().all(|profile| !profile.has_api_key));
        assert!(view
            .profiles
            .iter()
            .all(|profile| profile.api_key_masked == "未配置"));
        // 未配置 HUD 字段时使用核心层默认值。
        assert_eq!(view.item_source, ItemDataSource::Aramhex);
        assert_eq!(view.item_hud_mode, ItemHudMode::Full);
        assert!(view.item_hud_enabled);
        assert!(!view.item_hud_always_show);
        assert!(view.card_hud_enabled);
        assert_eq!(view.card_source, ItemDataSource::Aramhex);
        assert!(view.champ_select_hud_enabled);
        assert_eq!(view.champ_select_source, ItemDataSource::Aramhex);
    }

    #[test]
    fn apply_settings_preserves_masked_keys_updates_clear_and_keeps_extra_headers() {
        let text = r#"{
            "llm": {
                "enabled": true,
                "active_profile": "p1",
                "timeout_ms": 4000,
                "profiles": {
                    "p1": {
                        "protocol": "openai_chat",
                        "base_url": "http://127.0.0.1:1/v1",
                        "api_key": "old-secret-key",
                        "model": "m1",
                        "max_tokens": 2048,
                        "extra_headers": {"X-Test": "keep"}
                    },
                    "p2": {
                        "protocol": "ollama",
                        "base_url": "http://127.0.0.1:11434",
                        "api_key": "remove-me",
                        "model": "qwen"
                    }
                }
            },
            "item_source": "tencent",
            "item_hud_mode": "compact",
            "item_hud_enabled": false,
            "item_hud_always_show": true,
            "card_hud_enabled": false,
            "card_source": "tencent",
            "champ_select_hud_enabled": false,
            "champ_select_source": "tencent"
        }"#;
        let loaded = loaded_from(text);
        let request = SaveSettingsRequest {
            enabled: true,
            auto_detect: Some(true),
            active_profile: "p1".to_string(),
            timeout_ms: 6000,
            profiles: vec![
                ProfileInput {
                    name: "p1".to_string(),
                    protocol: Protocol::OpenAiChat,
                    base_url: " https://api.example.com/v1 ".to_string(),
                    api_key: None,
                    clear_api_key: None,
                    model: " m2 ".to_string(),
                    max_tokens: Some(4096),
                    reasoning_effort: Some(ReasoningEffort::Low),
                    timeout_ms: Some(3000),
                },
                ProfileInput {
                    name: "p2".to_string(),
                    protocol: Protocol::Ollama,
                    base_url: "http://127.0.0.1:11434".to_string(),
                    api_key: None,
                    clear_api_key: Some(true),
                    model: "qwen2.5".to_string(),
                    max_tokens: None,
                    reasoning_effort: None,
                    timeout_ms: None,
                },
            ],
        };
        let config = apply_settings(&loaded, &request).unwrap();
        let p1 = &config.llm.profiles["p1"];
        assert_eq!(p1.api_key, "old-secret-key");
        assert_eq!(p1.model, "m2");
        assert_eq!(p1.base_url, "https://api.example.com/v1");
        assert_eq!(p1.max_tokens, 4096);
        assert_eq!(p1.timeout_ms, Some(3000));
        assert_eq!(p1.extra_headers.get("X-Test").map(String::as_str), Some("keep"));
        assert_eq!(config.llm.timeout_ms, 6000);
        // 保存 AI 设置时保留磁盘上的 HUD 设置。
        assert_eq!(config.item_source, ItemDataSource::Tencent);
        assert_eq!(config.item_hud_mode, ItemHudMode::Compact);
        assert!(!config.item_hud_enabled);
        assert!(config.item_hud_always_show);
        assert!(!config.card_hud_enabled);
        assert_eq!(config.card_source, ItemDataSource::Tencent);
        assert!(!config.champ_select_hud_enabled);
        assert_eq!(config.champ_select_source, ItemDataSource::Tencent);
        let p2 = &config.llm.profiles["p2"];
        assert_eq!(p2.api_key, "");
        assert_eq!(p2.max_tokens, 2048);

        let view = build_settings_view(&LoadedConfig {
            config: config.clone(),
            path: None,
            source: "test".to_string(),
            save_path: std::path::PathBuf::from("config.json"),
        });
        assert_eq!(view.item_source, ItemDataSource::Tencent);
        assert_eq!(view.item_hud_mode, ItemHudMode::Compact);
        assert!(!view.item_hud_enabled);
        assert!(view.item_hud_always_show);
        assert!(!view.card_hud_enabled);
        assert_eq!(view.card_source, ItemDataSource::Tencent);
        assert!(!view.champ_select_hud_enabled);
        assert_eq!(view.champ_select_source, ItemDataSource::Tencent);

        let mut update_key = request.clone();
        update_key.profiles[0].api_key = Some(" new-secret ".to_string());
        let updated = apply_settings(&loaded, &update_key).unwrap();
        assert_eq!(updated.llm.profiles["p1"].api_key, "new-secret");

        let mut duplicate = request.clone();
        duplicate.profiles.push(request.profiles[0].clone());
        assert!(apply_settings(&loaded, &duplicate).is_err());

        let mut missing_active = request;
        missing_active.active_profile = "missing".to_string();
        assert!(apply_settings(&loaded, &missing_active).is_err());
    }
}
