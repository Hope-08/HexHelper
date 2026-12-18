use std::sync::atomic::{AtomicU64, Ordering};

use hexhelper_core::{AdviceResponse, CandidateScore, Protocol};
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

/// 本局已选海克斯跟踪：合并对局上下文已选与手动标记，并支持“新对局清空已选”。
#[derive(Debug, Default)]
pub struct PickedTracker {
    picked: Vec<String>,
    context_fingerprint: Option<String>,
    dismissed_context: Option<String>,
}

impl PickedTracker {
    pub fn observe_context(&mut self, fingerprint: &str, context_picked: &[String]) {
        self.context_fingerprint = Some(fingerprint.to_string());
        if self.dismissed_context.as_deref() == Some(fingerprint) {
            return;
        }
        self.dismissed_context = None;
        for name in context_picked {
            self.mark(name);
        }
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

    pub fn clear_for_new_match(&mut self) {
        self.picked.clear();
        self.dismissed_context = self.context_fingerprint.clone();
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

/// 两阶段管道中聪明层的纯决策逻辑：禁用 / 配置无效 / 缺少 Key 时跳过并给出温和提示。
pub fn plan_smart_layer(loaded: &LoadedConfig) -> SmartPlan {
    if !loaded.config.llm.enabled {
        return SmartPlan::Skipped(
            "配置中已关闭聪明层（llm.enabled=false），仅显示极速层结果。".to_string(),
        );
    }
    let resolved = match loaded.config.llm.resolve() {
        Ok(resolved) => resolved,
        Err(error) => return SmartPlan::Skipped(format!("LLM 配置无效：{error}，仅显示极速层结果。")),
    };
    if resolved.profile.protocol != Protocol::Ollama
        && resolved.profile.api_key.trim().is_empty()
    {
        return SmartPlan::Skipped(format!(
            "未配置 API Key（profile={}），请在设置页填写后重新识卡；已保留极速层结果。",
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
pub struct FastItemView {
    pub id: String,
    pub name: String,
    pub icon_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FastHeroView {
    pub id: String,
    pub name: String,
    pub title: String,
    pub win_rate: f64,
    pub icon_path: String,
    pub core_builds: Vec<Vec<String>>,
    pub core_build_items: Vec<FastItemView>,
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
    pub origin: String,
    pub source_label: String,
    pub elapsed_ms: u64,
    pub image_width: u32,
    pub image_height: u32,
    pub hero: FastHeroView,
    pub ocr_slots: Vec<OcrSlotView>,
    pub ranked: Vec<CandidateScore>,
    pub enemies: Vec<String>,
    pub picked: Vec<String>,
    pub layout_source: String,
    pub notice: Option<String>,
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
    pub raw_json: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalysisErrorPayload {
    pub analysis_id: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppNoticePayload {
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OverlayStatePayload {
    pub click_through: bool,
    pub visible: bool,
    pub hud_mode: String,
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
    fn picked_tracker_merges_context_and_manual_marks_then_clears_same_match() {
        let mut tracker = PickedTracker::default();
        tracker.observe_context("fixture|lux", &["珠光护手".to_string()]);
        assert_eq!(tracker.list(), vec!["珠光护手"]);
        assert!(tracker.mark("尤里卡"));
        assert!(!tracker.mark("尤里卡"));
        assert_eq!(tracker.list(), vec!["珠光护手", "尤里卡"]);

        // 同一对局清空后再次分析不会重新灌入旧上下文。
        tracker.clear_for_new_match();
        tracker.observe_context("fixture|lux", &["珠光护手".to_string()]);
        assert!(tracker.list().is_empty());

        // 检测到新的对局上下文后恢复合并。
        tracker.observe_context("fixture|garen", &["秘术冲拳".to_string()]);
        assert_eq!(tracker.list(), vec!["秘术冲拳"]);
        tracker.mark("珠光护手");
        assert_eq!(tracker.list(), vec!["秘术冲拳", "珠光护手"]);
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
