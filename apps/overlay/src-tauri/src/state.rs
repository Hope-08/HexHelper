use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, RwLock};

use hexhelper_capture::{OnnxOcrDetEngine, OnnxOcrEngine};
use hexhelper_core::{load_bundle, AdviceResponse, HotkeyConfig, KnowledgeBundle};

use crate::analysis::{AnalysisGate, PickedTracker, WatcherStatusPayload};
use crate::portable::{
    detect_portable_root, load_config, migrate_legacy_config, migrate_legacy_layout, user_config_dir,
};

#[derive(Clone)]
pub struct AppState {
    pub root: PathBuf,
    pub config_dir: PathBuf,
    pub dev_fallback: bool,
    pub bundle_path: PathBuf,
    pub layout_dir: PathBuf,
    pub ocr_dir: PathBuf,
    pub bundle: Arc<RwLock<Option<Arc<KnowledgeBundle>>>>,
    pub bundle_error: Arc<Mutex<Option<String>>>,
    pub ocr_engine: Arc<Mutex<Option<Arc<OnnxOcrEngine>>>>,
    pub det_engine: Arc<Mutex<Option<Arc<OnnxOcrDetEngine>>>>,
    pub picked: Arc<Mutex<PickedTracker>>,
    pub ai_cache: Arc<Mutex<HashMap<String, AdviceResponse>>>,
    pub auto_detect: Arc<AtomicBool>,
    /// 用户通过 F10 手动隐藏 HUD 时置 true，自动定位/发布路径不得自动重新显示窗口。
    pub hud_manual_hidden: Arc<AtomicBool>,
    pub watcher_status: Arc<Mutex<WatcherStatusPayload>>,
    pub hud_theme: Arc<Mutex<String>>,
    pub preview_seq: Arc<AtomicU64>,
    pub gate: Arc<AnalysisGate>,
    pub hotkeys: Arc<Mutex<HotkeyConfig>>,
}

impl AppState {
    pub fn new() -> Self {
        let portable = detect_portable_root();
        let root = portable.root;
        let config_dir = user_config_dir();
        migrate_legacy_config(&root, &config_dir).expect("迁移旧配置到用户配置目录失败");
        let layout_dir = config_dir.join("layout");
        migrate_legacy_layout(&root, &layout_dir).expect("迁移旧布局到用户配置目录失败");
        let bundle_path = root.join("data").join("cache").join("knowledge_bundle.json");
        let ocr_dir = root.join("data").join("models").join("ocr");
        let loaded_cfg = load_config(&config_dir).ok().map(|item| item.config);
        let hotkeys = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.hotkeys.clone())
            .unwrap_or_default();
        let auto_detect = loaded_cfg.as_ref().map(|cfg| cfg.auto_detect).unwrap_or(true);
        let initial_status = WatcherStatusPayload {
            state: if auto_detect { "idle" } else { "paused" }.to_string(),
            label: if auto_detect {
                "后台待命，等待进入海克斯大乱斗"
            } else {
                "自动识别已暂停，可按快捷键手动识别"
            }
            .to_string(),
            auto_detect,
        };
        let state = Self {
            root,
            config_dir,
            dev_fallback: portable.dev_fallback,
            bundle_path,
            layout_dir,
            ocr_dir,
            bundle: Arc::new(RwLock::new(None)),
            bundle_error: Arc::new(Mutex::new(None)),
            ocr_engine: Arc::new(Mutex::new(None)),
            det_engine: Arc::new(Mutex::new(None)),
            picked: Arc::new(Mutex::new(PickedTracker::default())),
            ai_cache: Arc::new(Mutex::new(HashMap::new())),
            auto_detect: Arc::new(AtomicBool::new(auto_detect)),
            hud_manual_hidden: Arc::new(AtomicBool::new(false)),
            watcher_status: Arc::new(Mutex::new(initial_status)),
            hud_theme: Arc::new(Mutex::new("eclipse".to_string())),
            preview_seq: Arc::new(AtomicU64::new(0)),
            gate: Arc::new(AnalysisGate::default()),
            hotkeys: Arc::new(Mutex::new(hotkeys)),
        };
        state.reload_bundle_from_disk();
        state
    }

    pub fn reload_bundle_from_disk(&self) {
        match load_bundle(&self.bundle_path) {
            Ok(bundle) => {
                *self.bundle.write().unwrap() = Some(Arc::new(bundle));
                *self.bundle_error.lock().unwrap() = None;
            }
            Err(error) => {
                *self.bundle.write().unwrap() = None;
                *self.bundle_error.lock().unwrap() = Some(format!(
                    "大数据尚未就绪：{error}，正在自动联网更新。"
                ));
            }
        }
    }

    pub fn install_bundle(&self, bundle: KnowledgeBundle) {
        *self.bundle.write().unwrap() = Some(Arc::new(bundle));
        *self.bundle_error.lock().unwrap() = None;
    }

    pub fn set_bundle_error(&self, message: String) {
        *self.bundle_error.lock().unwrap() = Some(message);
    }

    pub fn current_bundle(&self) -> Option<Arc<KnowledgeBundle>> {
        self.bundle.read().unwrap().clone()
    }

    pub fn config_save_path(&self) -> PathBuf {
        crate::portable::config_save_path(&self.config_dir)
    }
}
