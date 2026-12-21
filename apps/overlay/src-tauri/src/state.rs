use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use hexhelper_capture::{OnnxOcrDetEngine, OnnxOcrEngine};
use hexhelper_core::{
    load_bundle, load_tencent_hex_cache, AdviceResponse, AppConfig, DataError, ItemDataSource,
    ItemHudMode, KnowledgeBundle, TencentHexCache, TENCENT_HEX_CACHE_FILE,
};

use crate::analysis::{AnalysisGate, PickedTracker, WatcherStatusPayload};
use crate::hero_icons::HeroIconStore;
use crate::item_icons::ItemIconStore;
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
    pub tencent_cache_path: PathBuf,
    pub item_icons: Arc<ItemIconStore>,
    pub hero_icons: Arc<HeroIconStore>,
    pub bundle: Arc<RwLock<Option<Arc<KnowledgeBundle>>>>,
    pub bundle_error: Arc<Mutex<Option<String>>>,
    pub tencent_cache: Arc<RwLock<Option<Arc<TencentHexCache>>>>,
    pub tencent_error: Arc<Mutex<Option<String>>>,
    pub tencent_syncing: Arc<AtomicBool>,
    pub tencent_generation: Arc<AtomicU64>,
    pub tencent_hero_inflight: Arc<Mutex<HashSet<String>>>,
    /// 串行化腾讯缓存文件的保存与内存安装，避免全量/单英雄并发写覆盖。
    pub tencent_cache_write_lock: Arc<Mutex<()>>,
    /// 最近一次对局上下文中的英雄查询串，供双源对照使用。
    pub last_hero: Arc<Mutex<Option<String>>>,
    pub ocr_engine: Arc<Mutex<Option<Arc<OnnxOcrEngine>>>>,
    pub det_engine: Arc<Mutex<Option<Arc<OnnxOcrDetEngine>>>>,
    pub picked: Arc<Mutex<PickedTracker>>,
    pub ai_cache: Arc<Mutex<HashMap<String, AdviceResponse>>>,
    pub auto_detect: Arc<AtomicBool>,
    pub item_source: Arc<Mutex<ItemDataSource>>,
    pub item_hud_mode: Arc<Mutex<ItemHudMode>>,
    pub item_hud_enabled: Arc<AtomicBool>,
    pub item_hud_always_show: Arc<AtomicBool>,
    pub card_hud_enabled: Arc<AtomicBool>,
    pub card_source: Arc<Mutex<ItemDataSource>>,
    pub champ_select_hud_enabled: Arc<AtomicBool>,
    pub champ_select_source: Arc<Mutex<ItemDataSource>>,
    pub watcher_status: Arc<Mutex<WatcherStatusPayload>>,
    pub hud_theme: Arc<Mutex<String>>,
    pub preview_seq: Arc<AtomicU64>,
    pub item_hud_preview_seq: Arc<AtomicU64>,
    /// 装备 HUD 样式预览是否活跃；活跃期间 watcher 不覆盖或隐藏预览。
    pub item_hud_preview_active: Arc<AtomicBool>,
    pub champ_select_preview_seq: Arc<AtomicU64>,
    /// 选人 HUD 样式预览是否活跃；活跃期间 watcher 不覆盖或隐藏预览。
    pub champ_select_preview_active: Arc<AtomicBool>,
    pub gate: Arc<AnalysisGate>,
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
        let tencent_cache_path = bundle_path
            .parent()
            .expect("知识库缓存路径必有父目录")
            .join(TENCENT_HEX_CACHE_FILE);
        let ocr_dir = root.join("data").join("models").join("ocr");
        let item_icons = Arc::new(ItemIconStore::new(config_dir.join("item-icons")));
        let hero_icons = Arc::new(HeroIconStore::new(config_dir.join("hero-icons")));
        let loaded_cfg = load_config(&config_dir).ok().map(|item| item.config);
        let auto_detect = loaded_cfg.as_ref().map(|cfg| cfg.auto_detect).unwrap_or(true);
        let item_source = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.item_source)
            .unwrap_or_default();
        let item_hud_mode = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.item_hud_mode)
            .unwrap_or_default();
        let item_hud_enabled = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.item_hud_enabled)
            .unwrap_or(true);
        let item_hud_always_show = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.item_hud_always_show)
            .unwrap_or(false);
        let card_hud_enabled = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.card_hud_enabled)
            .unwrap_or(true);
        let card_source = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.card_source)
            .unwrap_or_default();
        let champ_select_hud_enabled = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.champ_select_hud_enabled)
            .unwrap_or(true);
        let champ_select_source = loaded_cfg
            .as_ref()
            .map(|cfg| cfg.champ_select_source)
            .unwrap_or_default();
        let initial_status = WatcherStatusPayload {
            state: if auto_detect { "idle" } else { "paused" }.to_string(),
            label: if auto_detect {
                "等待进入海克斯大乱斗"
            } else {
                "已暂停"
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
            tencent_cache_path,
            item_icons,
            hero_icons,
            bundle: Arc::new(RwLock::new(None)),
            bundle_error: Arc::new(Mutex::new(None)),
            tencent_cache: Arc::new(RwLock::new(None)),
            tencent_error: Arc::new(Mutex::new(None)),
            tencent_syncing: Arc::new(AtomicBool::new(false)),
            tencent_generation: Arc::new(AtomicU64::new(0)),
            tencent_hero_inflight: Arc::new(Mutex::new(HashSet::new())),
            tencent_cache_write_lock: Arc::new(Mutex::new(())),
            last_hero: Arc::new(Mutex::new(None)),
            ocr_engine: Arc::new(Mutex::new(None)),
            det_engine: Arc::new(Mutex::new(None)),
            picked: Arc::new(Mutex::new(PickedTracker::default())),
            ai_cache: Arc::new(Mutex::new(HashMap::new())),
            auto_detect: Arc::new(AtomicBool::new(auto_detect)),
            item_source: Arc::new(Mutex::new(item_source)),
            item_hud_mode: Arc::new(Mutex::new(item_hud_mode)),
            item_hud_enabled: Arc::new(AtomicBool::new(item_hud_enabled)),
            item_hud_always_show: Arc::new(AtomicBool::new(item_hud_always_show)),
            card_hud_enabled: Arc::new(AtomicBool::new(card_hud_enabled)),
            card_source: Arc::new(Mutex::new(card_source)),
            champ_select_hud_enabled: Arc::new(AtomicBool::new(champ_select_hud_enabled)),
            champ_select_source: Arc::new(Mutex::new(champ_select_source)),
            watcher_status: Arc::new(Mutex::new(initial_status)),
            hud_theme: Arc::new(Mutex::new("eclipse".to_string())),
            preview_seq: Arc::new(AtomicU64::new(0)),
            item_hud_preview_seq: Arc::new(AtomicU64::new(0)),
            item_hud_preview_active: Arc::new(AtomicBool::new(false)),
            champ_select_preview_seq: Arc::new(AtomicU64::new(0)),
            champ_select_preview_active: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(AnalysisGate::default()),
        };
        state.reload_bundle_from_disk();
        state.reload_tencent_cache_from_disk();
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

    pub fn reload_tencent_cache_from_disk(&self) {
        match load_tencent_hex_cache(&self.tencent_cache_path) {
            Ok(cache) => {
                self.install_tencent_cache(cache);
                *self.tencent_error.lock().unwrap() = None;
            }
            // 首次运行尚无缓存文件属于正常情况，不向用户报错。
            Err(DataError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!("读取腾讯海克斯站缓存失败: {error}");
                *self.tencent_error.lock().unwrap() =
                    Some(format!("读取腾讯海克斯站缓存失败：{error}"));
            }
        }
    }

    pub fn install_tencent_cache(&self, cache: TencentHexCache) {
        *self.tencent_cache.write().unwrap() = Some(Arc::new(cache));
        self.tencent_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn current_tencent_cache(&self) -> Option<Arc<TencentHexCache>> {
        self.tencent_cache.read().unwrap().clone()
    }

    pub fn sync_settings_from_config(&self, config: &AppConfig) {
        self.auto_detect.store(config.auto_detect, Ordering::SeqCst);
        *self.item_source.lock().unwrap() = config.item_source;
        *self.item_hud_mode.lock().unwrap() = config.item_hud_mode;
        self.item_hud_enabled
            .store(config.item_hud_enabled, Ordering::SeqCst);
        self.item_hud_always_show
            .store(config.item_hud_always_show, Ordering::SeqCst);
        self.card_hud_enabled
            .store(config.card_hud_enabled, Ordering::SeqCst);
        *self.card_source.lock().unwrap() = config.card_source;
        self.champ_select_hud_enabled
            .store(config.champ_select_hud_enabled, Ordering::SeqCst);
        *self.champ_select_source.lock().unwrap() = config.champ_select_source;
    }

    pub fn config_save_path(&self) -> PathBuf {
        crate::portable::config_save_path(&self.config_dir)
    }
}
