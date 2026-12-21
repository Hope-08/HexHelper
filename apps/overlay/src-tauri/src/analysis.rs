use std::sync::atomic::{AtomicU64, Ordering};

use hexhelper_core::{
    AdviceResponse, CandidateScore, ItemDataSource, ItemHudMode, LocalFallbackSummary, Protocol,
};
use serde::Serialize;

use crate::portable::LoadedConfig;

/// 分析代次门闸：新分析开始后，旧分析的异步聪明层结果不再推送。
#[derive(Debug, Default)]
pub struct AnalysisGate {
    current: AtomicU64,
}

impl AnalysisGate {
    pub fn begin(&self) -> u64 {
        self.current.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn is_current(&self, analysis_id: u64) -> bool {
        self.current.load(Ordering::SeqCst) == analysis_id
    }
}

/// 本局已选海克斯跟踪：合并对局上下文已选与自动光标推断，支持新局自动清空。
#[derive(Debug, Default)]
pub struct PickedTracker {
    picked: Vec<String>,
    match_key: Option<String>,
}

impl PickedTracker {
    /// 当检测到新对局（英雄变化或局内时间重置）时清空上一局记录，并同步官方接口已选。
    pub fn observe_match(&mut self, match_key: &str, game_time_secs: u64, context_picked: &[String]) -> bool {
        let is_new_match = self.match_key.as_deref() != Some(match_key)
            || (game_time_secs < 45 && !self.picked.is_empty() && context_picked.is_empty());
        if is_new_match {
            self.picked.clear();
            self.match_key = Some(match_key.to_string());
        }
        for name in context_picked {
            self.mark(name);
        }
        is_new_match
    }

    pub fn mark(&mut self, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        if self.picked.iter().any(|item| item == trimmed) {
            return false;
        }
        self.picked.push(trimmed.to_string());
        true
    }

    pub fn clear(&mut self) {
        self.picked.clear();
    }

    pub fn len(&self) -> usize {
        self.picked.len()
    }

    pub fn list(&self) -> Vec<String> {
        self.picked.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmartPlan {
    Skipped(String),
    Run {
        profile_name: String,
        protocol: Protocol,
        timeout_ms: u64,
    },
}

/// 两阶段管道中聪明层的纯决策逻辑：禁用 / 配置无效 / 缺少 Key 时静默降级本地摘要。
pub fn plan_smart_layer(loaded: &LoadedConfig) -> SmartPlan {
    if !loaded.config.llm.enabled {
        return SmartPlan::Skipped("未开启 AI 建议，当前显示本地胜率推荐。".to_string());
    }
    let resolved = match loaded.config.llm.resolve() {
        Ok(resolved) => resolved,
        Err(error) => return SmartPlan::Skipped(format!("配置无效：{error}")),
    };
    if resolved.profile.protocol != Protocol::Ollama
        && resolved.profile.api_key.trim().is_empty()
    {
        return SmartPlan::Skipped(format!(
            "未配置 API Key（profile={}），当前显示本地胜率推荐。",
            resolved.name
        ));
    }
    SmartPlan::Run {
        profile_name: resolved.name,
        protocol: resolved.profile.protocol,
        timeout_ms: resolved.timeout_ms,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FastHeroView {
    pub id: String,
    pub name: String,
    pub title: String,
    pub win_rate: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OcrSlotView {
    pub slot: usize,
    pub raw_text: String,
    pub ocr_confidence: f32,
    pub matched_id: Option<String>,
    pub matched_name: Option<String>,
    pub match_score: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FastLayerPayload {
    pub analysis_id: u64,
    pub preview: bool,
    pub hud_scale: f64,
    pub elapsed_ms: u64,
    pub hero: FastHeroView,
    pub ocr_slots: Vec<OcrSlotView>,
    pub ranked: Vec<CandidateScore>,
    pub enemies: Vec<String>,
    pub picked: Vec<String>,
    pub local_summary: Option<LocalFallbackSummary>,
    /// 海克斯 HUD 当前数据源标签（如 aramhex-data / 腾讯国服），用于底栏展示。
    pub source_label: Option<String>,
    pub band_label: Option<String>,
    pub data_date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SmartLayerPayload {
    pub analysis_id: u64,
    pub status: String,
    pub message: String,
    pub profile: Option<String>,
    pub protocol: Option<String>,
    pub elapsed_ms: u64,
    pub advice: Option<AdviceResponse>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ItemHudCoreRow {
    pub rank: usize,
    pub items: Vec<String>,
    pub win_rate: f64,
    pub games: Option<u64>,
    pub pick_rate: Option<f64>,
    pub low_sample: bool,
    pub low_share: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ItemHudTopItem {
    pub rank: usize,
    pub item_id: String,
    pub name: String,
    pub win_rate: f64,
    pub games: Option<u64>,
    pub pick_rate: Option<f64>,
    pub low_sample: bool,
    pub low_share: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ItemHudPayload {
    pub hero_name: String,
    pub source: ItemDataSource,
    pub source_label: String,
    pub band_label: String,
    pub data_date: String,
    pub mode: ItemHudMode,
    pub tag: String,
    pub syncing: bool,
    pub unavailable: bool,
    pub cores: Vec<ItemHudCoreRow>,
    pub top10: Vec<ItemHudTopItem>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ItemComparisonView {
    pub hero_name: Option<String>,
    pub aramhex: Option<ItemHudPayload>,
    pub tencent: Option<ItemHudPayload>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WatcherStatusPayload {
    pub state: String,
    pub label: String,
    pub auto_detect: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ChampSelectHeroView {
    pub champion_id: String,
    pub name: String,
    pub tier: String,
    pub rank: u32,
    pub win_rate: f64,
    pub games: u64,
    pub win_rate_delta: f64,
    pub is_current: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ChampSelectAugmentView {
    pub augment_id: String,
    pub name: String,
    pub rarity: String,
    pub win_rate: f64,
    pub win_rate_delta: f64,
    pub games: u64,
    pub tier: String,
    pub lift: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ChampSelectHudPayload {
    pub source: ItemDataSource,
    pub source_label: String,
    pub band_label: String,
    pub data_date: String,
    pub syncing: bool,
    pub unavailable: bool,
    pub preview: bool,
    pub current: Option<ChampSelectHeroView>,
    pub bench: Vec<ChampSelectHeroView>,
    pub augment_previews: Vec<ChampSelectAugmentView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HudThemePayload {
    pub theme: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppNoticePayload {
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use hexhelper_core::AppConfig;

    fn loaded_from(text: &str) -> LoadedConfig {
        LoadedConfig {
            config: AppConfig::from_str(text).unwrap(),
            path: None,
            source: "test".to_string(),
            save_path: std::path::PathBuf::from("config.json"),
        }
    }

    #[test]
    fn analysis_gate_rejects_stale_smart_layer_results() {
        let gate = AnalysisGate::default();
        let first = gate.begin();
        assert!(gate.is_current(first));
        let second = gate.begin();
        assert_ne!(first, second);
        assert!(!gate.is_current(first));
        assert!(gate.is_current(second));
    }

    #[test]
    fn picked_tracker_resets_on_new_match_and_dedups() {
        let mut tracker = PickedTracker::default();
        assert!(tracker.observe_match("lux|sion", 120, &["珠光护手".to_string()]));
        assert!(tracker.mark("尤里卡"));
        assert!(!tracker.mark("尤里卡"));
        assert_eq!(tracker.list(), vec!["珠光护手", "尤里卡"]);

        // 同一对局不清空
        assert!(!tracker.observe_match("lux|sion", 240, &[]));
        assert_eq!(tracker.list(), vec!["珠光护手", "尤里卡"]);

        // 换英雄开新局自动清空
        assert!(tracker.observe_match("garen|lux", 15, &[]));
        assert!(tracker.list().is_empty());
    }

    #[test]
    fn smart_plan_handles_disabled_missing_key_invalid_profile_and_ready() {
        let disabled = loaded_from(
            r#"{"llm":{"enabled":false,"active_profile":"p","profiles":{"p":{"protocol":"openai_chat","model":"m","api_key":""}}}}"#,
        );
        assert!(matches!(plan_smart_layer(&disabled), SmartPlan::Skipped(_)));

        let missing_key = loaded_from(
            r#"{"llm":{"enabled":true,"active_profile":"p","profiles":{"p":{"protocol":"openai_chat","model":"m","api_key":""}}}}"#,
        );
        match plan_smart_layer(&missing_key) {
            SmartPlan::Skipped(message) => assert!(message.contains("未配置 API Key")),
            other => panic!("unexpected plan: {other:?}"),
        }

        let invalid = loaded_from(
            r#"{"llm":{"enabled":true,"active_profile":"missing","profiles":{}}}"#,
        );
        match plan_smart_layer(&invalid) {
            SmartPlan::Skipped(message) => assert!(message.contains("配置无效")),
            other => panic!("unexpected plan: {other:?}"),
        }

        let ready = loaded_from(
            r#"{"llm":{"enabled":true,"active_profile":"p","timeout_ms":4000,"profiles":{"p":{"protocol":"openai_chat","model":"m","api_key":"key"}}}}"#,
        );
        assert_eq!(
            plan_smart_layer(&ready),
            SmartPlan::Run {
                profile_name: "p".to_string(),
                protocol: Protocol::OpenAiChat,
                timeout_ms: 4000,
            }
        );

        let ollama = loaded_from(
            r#"{"llm":{"enabled":true,"active_profile":"local","profiles":{"local":{"protocol":"ollama","model":"q","api_key":""}}}}"#,
        );
        assert!(matches!(plan_smart_layer(&ollama), SmartPlan::Run { .. }));
    }
}
