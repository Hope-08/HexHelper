use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use hexhelper_capture::{load_image, OnnxOcrEngine};
use hexhelper_core::{load_bundle, HotkeyConfig, KnowledgeBundle};
use image::{DynamicImage, ImageFormat, RgbaImage};

use crate::analysis::{AnalysisGate, PickedTracker};
use crate::portable::{detect_portable_root, load_config};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppModeKind {
    Live,
    Replay,
}

#[derive(Debug, Clone)]
pub struct AppMode {
    pub kind: AppModeKind,
    pub replay_preset: String,
    pub replay_image: PathBuf,
    pub replay_match_json: PathBuf,
}

pub struct CachedFrame {
    pub width: u32,
    pub height: u32,
    pub label: String,
    pub image: RgbaImage,
    png: OnceLock<Vec<u8>>,
}

impl CachedFrame {
    pub fn from_image(image: RgbaImage, label: String) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            label,
            image,
            png: OnceLock::new(),
        }
    }

    pub fn png_bytes(&self) -> Result<&[u8], String> {
        if self.png.get().is_none() {
            let mut bytes = Vec::new();
            DynamicImage::ImageRgba8(self.image.clone())
                .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
                .map_err(|error| format!("编码校准预览图失败: {error}"))?;
            let _ = self.png.set(bytes);
        }
        Ok(self.png.get().expect("png bytes initialized above").as_slice())
    }
}

pub fn replay_paths_for_preset(root: &Path, preset: &str) -> Result<(PathBuf, PathBuf), String> {
    let match_json = root.join("fixtures").join("allgamedata_sample.json");
    match preset {
        "1080p" => Ok((root.join("fixtures").join("sample_1080p.png"), match_json)),
        "3440x1440" => Ok((root.join("fixtures").join("sample_3440x1440.png"), match_json)),
        other => Err(format!("未知的离线回放预设: {other}")),
    }
}

#[derive(Clone)]
pub struct AppState {
    pub root: PathBuf,
    pub dev_fallback: bool,
    pub bundle_path: PathBuf,
    pub assets_dir: PathBuf,
    pub layout_dir: PathBuf,
    pub ocr_dir: PathBuf,
    pub fixtures_dir: PathBuf,
    pub bundle: Arc<RwLock<Option<Arc<KnowledgeBundle>>>>,
    pub bundle_error: Arc<Mutex<Option<String>>>,
    pub ocr_engine: Arc<Mutex<Option<Arc<OnnxOcrEngine>>>>,
    pub picked: Arc<Mutex<PickedTracker>>,
    pub mode: Arc<Mutex<AppMode>>,
    pub last_frame: Arc<Mutex<Option<Arc<CachedFrame>>>>,
    pub calibration_frame: Arc<Mutex<Option<Arc<CachedFrame>>>>,
    pub click_through: Arc<AtomicBool>,
    pub hud_mode: Arc<Mutex<String>>,
    pub gate: Arc<AnalysisGate>,
    pub hotkeys: Arc<Mutex<HotkeyConfig>>,
}

impl AppState {
    pub fn new() -> Self {
        let portable = detect_portable_root();
        let root = portable.root;
        let bundle_path = root.join("data").join("cache").join("knowledge_bundle.json");
        let assets_dir = root.join("data").join("cache").join("assets");
        let layout_dir = root.join("data");
        let ocr_dir = root.join("data").join("models").join("ocr");
        let fixtures_dir = root.join("fixtures");
        let default_match = fixtures_dir.join("allgamedata_sample.json");
        let default_image = fixtures_dir.join("sample_1080p.png");
        let mode = AppMode {
            kind: AppModeKind::Live,
            replay_preset: "1080p".to_string(),
            replay_image: default_image,
            replay_match_json: default_match,
        };
        let hotkeys = load_config(&root)
            .map(|loaded| loaded.config.hotkeys)
            .unwrap_or_default();
        let state = Self {
            root,
            dev_fallback: portable.dev_fallback,
            bundle_path,
            assets_dir,
            layout_dir,
            ocr_dir,
            fixtures_dir,
            bundle: Arc::new(RwLock::new(None)),
            bundle_error: Arc::new(Mutex::new(None)),
            ocr_engine: Arc::new(Mutex::new(None)),
            picked: Arc::new(Mutex::new(PickedTracker::default())),
            mode: Arc::new(Mutex::new(mode)),
            last_frame: Arc::new(Mutex::new(None)),
            calibration_frame: Arc::new(Mutex::new(None)),
            click_through: Arc::new(AtomicBool::new(false)),
            hud_mode: Arc::new(Mutex::new("hud".to_string())),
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
                    "知识库未就绪（{}）: {error}。请在设置页点击「一键同步最新数据」。",
                    self.bundle_path.display()
                ));
            }
        }
    }

    pub fn install_bundle(&self, bundle: KnowledgeBundle) {
        *self.bundle.write().unwrap() = Some(Arc::new(bundle));
        *self.bundle_error.lock().unwrap() = None;
    }

    pub fn current_bundle(&self) -> Option<Arc<KnowledgeBundle>> {
        self.bundle.read().unwrap().clone()
    }

    pub fn config_save_path(&self) -> PathBuf {
        crate::portable::config_save_path(&self.root)
    }
}

pub fn load_calibration_image(path: &Path, label: String) -> Result<Arc<CachedFrame>, String> {
    let image = load_image(path).map_err(|error| error.to_string())?;
    Ok(Arc::new(CachedFrame::from_image(image, label)))
}

pub fn fixtures_available(root: &Path) -> bool {
    ["sample_1080p.png", "sample_3440x1440.png", "allgamedata_sample.json"]
        .iter()
        .all(|name| root.join("fixtures").join(name).is_file())
}
