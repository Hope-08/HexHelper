use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hexhelper_capture::{
    ensure_ocr_assets, layout_path, match_slots_to_bundle, recognize_layout, LayoutConfig,
};
use hexhelper_core::{sync_and_save, HotkeyConfig, LlmClient, Protocol, SyncSource};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::analysis::OcrSlotView;
use crate::calibration::{boxes_to_layout, PixelBox};
use crate::hotkeys;
use crate::portable::{load_config, save_config};
use crate::service::{
    self, current_calibration_frame, ensure_ocr_engine, mode_view, status_view, StatusView,
};
use crate::settings::{apply_settings, build_settings_view, SaveSettingsRequest, SettingsView};
use crate::state::{
    fixtures_available, replay_paths_for_preset, AppModeKind, AppState, CachedFrame,
};

#[derive(Debug, Clone, Serialize)]
pub struct Bootstrap {
    pub portable_root: String,
    pub dev_fallback: bool,
    pub fixtures_available: bool,
    pub fixtures_dir: String,
    pub mode: service::ModeView,
    pub click_through: bool,
    pub hud_mode: String,
    pub hotkeys: HotkeyConfig,
    pub status: StatusView,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModeRequest {
    pub mode: String,
    #[serde(default)]
    pub replay_preset: Option<String>,
    #[serde(default)]
    pub replay_image: Option<String>,
    #[serde(default)]
    pub replay_match_json: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TestConnectionResult {
    pub ok: bool,
    pub message: String,
    pub profile: String,
    pub protocol: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OcrEnsureResult {
    pub status: StatusView,
    pub downloaded: Vec<String>,
    pub skipped: Vec<String>,
    pub messages: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LoadCalibrationRequest {
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub image_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalibrationFrameInfo {
    pub image_data_url: String,
    pub width: u32,
    pub height: u32,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalibrationView {
    pub frame: Option<CalibrationFrameInfo>,
    pub layout: LayoutConfig,
    pub default_layout: LayoutConfig,
    pub layout_path: Option<String>,
    pub layout_exists: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalibrationOcrResult {
    pub elapsed_ms: u64,
    pub layout: LayoutConfig,
    pub slots: Vec<OcrSlotView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveLayoutResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub layout: LayoutConfig,
}

#[tauri::command]
pub fn get_bootstrap(state: State<'_, AppState>) -> Bootstrap {
    let mode = state.mode.lock().unwrap().clone();
    let click_through = state.click_through.load(Ordering::SeqCst);
    let hud_mode = state.hud_mode.lock().unwrap().clone();
    let hotkeys = state.hotkeys.lock().unwrap().clone();
    Bootstrap {
        portable_root: state.root.display().to_string(),
        dev_fallback: state.dev_fallback,
        fixtures_available: fixtures_available(&state.root),
        fixtures_dir: state.fixtures_dir.display().to_string(),
        mode: mode_view(&mode),
        click_through,
        hud_mode,
        hotkeys,
        status: status_view(&state),
    }
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> StatusView {
    status_view(&state)
}

#[tauri::command]
pub fn set_mode(state: State<'_, AppState>, request: ModeRequest) -> Result<service::ModeView, String> {
    let kind = match request.mode.trim() {
        "live" => AppModeKind::Live,
        "replay" => AppModeKind::Replay,
        other => return Err(format!("未知模式: {other}")),
    };
    let mut mode = state.mode.lock().unwrap().clone();
    mode.kind = kind;
    if kind == AppModeKind::Replay {
        match request
            .replay_preset
            .as_deref()
            .map(str::trim)
            .filter(|preset| !preset.is_empty())
        {
            Some("1080p") | Some("3440x1440") => {
                let preset = request.replay_preset.as_deref().unwrap().trim();
                let (image, match_json) = replay_paths_for_preset(&state.root, preset)?;
                mode.replay_preset = preset.to_string();
                mode.replay_image = image;
                mode.replay_match_json = match_json;
            }
            Some("custom") => {
                let image = request
                    .replay_image
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| mode.replay_image.clone());
                let match_json = request
                    .replay_match_json
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| state.root.join("fixtures").join("allgamedata_sample.json"));
                mode.replay_preset = "custom".to_string();
                mode.replay_image = image;
                mode.replay_match_json = match_json;
            }
            Some(other) => return Err(format!("未知的离线回放预设: {other}")),
            None => {}
        }
        if !mode.replay_image.is_file() {
            return Err(format!(
                "离线回放截图不存在：{}。请确认便携目录包含 fixtures 或输入自定义路径。",
                mode.replay_image.display()
            ));
        }
        if !mode.replay_match_json.is_file() {
            return Err(format!(
                "离线回放对局样本不存在：{}",
                mode.replay_match_json.display()
            ));
        }
    }
    *state.mode.lock().unwrap() = mode.clone();
    Ok(mode_view(&mode))
}

#[tauri::command]
pub fn trigger_analysis(app: AppHandle) -> Result<(), String> {
    service::start_analysis(&app)
}

#[tauri::command]
pub fn mark_picked(state: State<'_, AppState>, name: String) -> Result<Vec<String>, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("已选海克斯名称不能为空".to_string());
    }
    let mut tracker = state.picked.lock().unwrap();
    tracker.mark(trimmed);
    Ok(tracker.list())
}

#[tauri::command]
pub fn clear_picked(state: State<'_, AppState>) -> Vec<String> {
    let mut tracker = state.picked.lock().unwrap();
    tracker.clear_for_new_match();
    tracker.list()
}

#[tauri::command]
pub fn toggle_click_through(app: AppHandle) -> Result<bool, String> {
    service::toggle_click_through(&app)
}

#[tauri::command]
pub fn set_click_through(app: AppHandle, enabled: bool) -> Result<bool, String> {
    service::set_click_through(&app, enabled)
}

#[tauri::command]
pub fn toggle_visibility(app: AppHandle) -> Result<bool, String> {
    service::toggle_visibility(&app)
}

#[tauri::command]
pub fn set_hud_mode(app: AppHandle, mode: String) -> Result<String, String> {
    service::set_hud_mode(&app, &mode)
}

#[tauri::command]
pub async fn resolve_game_assets(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<HashMap<String, String>, String> {
    let dir = state.assets_dir.clone();
    Ok(crate::assets::resolve_assets(&dir, paths).await)
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let loaded = load_config(&state.root)?;
    Ok(build_settings_view(&loaded))
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    request: SaveSettingsRequest,
) -> Result<SettingsView, String> {
    let existing = load_config(&state.root)?;
    let config = apply_settings(&existing, &request)?;
    hotkeys::validate_hotkeys(&config.hotkeys)?;
    save_config(&state.root, &config)?;
    *state.hotkeys.lock().unwrap() = config.hotkeys.clone();
    if let Err(error) = hotkeys::register_hotkeys(&app, &config.hotkeys) {
        return Err(format!("配置已保存，但全局热键注册失败：{error}"));
    }
    let loaded = load_config(&state.root)?;
    Ok(build_settings_view(&loaded))
}

#[tauri::command]
pub async fn test_llm_connection(
    state: State<'_, AppState>,
) -> Result<TestConnectionResult, String> {
    let loaded = load_config(&state.root)?;
    let resolved = match loaded.config.llm.resolve() {
        Ok(resolved) => resolved,
        Err(error) => {
            return Ok(TestConnectionResult {
                ok: false,
                message: format!("配置无效：{error}"),
                profile: loaded.config.llm.active_profile.clone(),
                protocol: String::new(),
                elapsed_ms: 0,
            });
        }
    };
    let profile = resolved.name.clone();
    let protocol = resolved.profile.protocol.as_str().to_string();
    if resolved.profile.protocol != Protocol::Ollama
        && resolved.profile.api_key.trim().is_empty()
    {
        return Ok(TestConnectionResult {
            ok: false,
            message: format!("缺少 API Key（profile={profile}）"),
            profile,
            protocol,
            elapsed_ms: 0,
        });
    }
    let client = LlmClient::from_config(&loaded.config).map_err(|error| error.to_string())?;
    let timeout_ms = resolved.timeout_ms;
    let started = Instant::now();
    let outcome = tokio::time::timeout(
        Duration::from_millis(timeout_ms.saturating_add(500)),
        client.complete("你是连接测试助手。", "请只回复 OK"),
    )
    .await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(match outcome {
        Ok(Ok(text)) => {
            let snippet: String = text.trim().chars().take(60).collect();
            TestConnectionResult {
                ok: true,
                message: format!("连接成功，模型返回：{snippet}"),
                profile,
                protocol,
                elapsed_ms,
            }
        }
        Ok(Err(error)) => TestConnectionResult {
            ok: false,
            message: format!("连接失败：{error}"),
            profile,
            protocol,
            elapsed_ms,
        },
        Err(_) => TestConnectionResult {
            ok: false,
            message: format!("连接超时（{timeout_ms}ms）"),
            profile,
            protocol,
            elapsed_ms,
        },
    })
}

#[tauri::command]
pub async fn sync_data(state: State<'_, AppState>) -> Result<StatusView, String> {
    let cache_path = state.bundle_path.clone();
    let bundle = sync_and_save(&SyncSource::default(), &cache_path)
        .await
        .map_err(|error| format!("数据同步失败（已有缓存不会被覆盖）：{error}"))?;
    state.install_bundle(bundle);
    Ok(status_view(&state))
}

#[tauri::command]
pub async fn ensure_ocr_models(state: State<'_, AppState>) -> Result<OcrEnsureResult, String> {
    let dir = state.ocr_dir.clone();
    let report = ensure_ocr_assets(&dir)
        .await
        .map_err(|error| format!("OCR 模型下载失败：{error}"))?;
    if !report.downloaded.is_empty() {
        *state.ocr_engine.lock().unwrap() = None;
    }
    Ok(OcrEnsureResult {
        status: status_view(&state),
        downloaded: report.downloaded,
        skipped: report.skipped,
        messages: report.messages,
    })
}

async fn build_calibration_view(state: AppState) -> Result<CalibrationView, String> {
    let default_layout = LayoutConfig::default();
    let Some(frame) = current_calibration_frame(&state) else {
        return Ok(CalibrationView {
            frame: None,
            layout: default_layout.clone(),
            default_layout,
            layout_path: None,
            layout_exists: false,
        });
    };
    let width = frame.width;
    let height = frame.height;
    let source = frame.label.clone();
    let layout_file = layout_path(&state.layout_dir, width, height);
    let layout = LayoutConfig::load_for_resolution(&state.layout_dir, width, height)
        .map_err(|error| format!("读取布局失败: {error}"))?;
    let frame_for_png: std::sync::Arc<CachedFrame> = frame.clone();
    let png = tokio::task::spawn_blocking(move || frame_for_png.png_bytes().map(|bytes| bytes.to_vec()))
        .await
        .map_err(|error| format!("编码校准预览图任务异常: {error}"))??;
    let image_data_url = format!("data:image/png;base64,{}", STANDARD.encode(png));
    Ok(CalibrationView {
        frame: Some(CalibrationFrameInfo {
            image_data_url,
            width,
            height,
            source,
        }),
        layout,
        default_layout,
        layout_path: Some(layout_file.display().to_string()),
        layout_exists: layout_file.is_file(),
    })
}

#[tauri::command]
pub async fn get_calibration_view(state: State<'_, AppState>) -> Result<CalibrationView, String> {
    build_calibration_view(state.inner().clone()).await
}

#[tauri::command]
pub async fn load_calibration_frame(
    state: State<'_, AppState>,
    request: LoadCalibrationRequest,
) -> Result<CalibrationView, String> {
    let path = if let Some(preset) = request
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|preset| !preset.is_empty())
    {
        match preset {
            "1080p" | "3440x1440" => replay_paths_for_preset(&state.root, preset)?.0,
            other => return Err(format!("未知的校准样本预设: {other}")),
        }
    } else if let Some(image_path) = request
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        PathBuf::from(image_path)
    } else {
        return Err("请选择内置校准样本或输入图片路径".to_string());
    };
    if !path.is_file() {
        return Err(format!("校准图片不存在：{}", path.display()));
    }
    let label = format!(
        "校准样本：{}",
        path.file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string())
    );
    let loaded = tokio::task::spawn_blocking(move || {
        crate::state::load_calibration_image(&path, label)
    })
    .await
    .map_err(|error| format!("读取校准图片任务异常: {error}"))??;
    *state.calibration_frame.lock().unwrap() = Some(loaded);
    build_calibration_view(state.inner().clone()).await
}

#[tauri::command]
pub async fn test_calibration_ocr(
    state: State<'_, AppState>,
    boxes: Vec<PixelBox>,
) -> Result<CalibrationOcrResult, String> {
    let frame = current_calibration_frame(&state)
        .ok_or_else(|| "尚无校准图像，请先运行识卡或载入校准样本".to_string())?;
    let bundle = state.current_bundle().ok_or_else(|| {
        state
            .bundle_error
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "知识库尚未同步".to_string())
    })?;
    let layout = boxes_to_layout(&boxes, frame.width, frame.height)?;
    let engine = ensure_ocr_engine(&state).await?;
    let started = Instant::now();
    let layout_for_task = layout.clone();
    let bundle_for_task = bundle.clone();
    let frame_for_task = frame.clone();
    let slots = tokio::task::spawn_blocking(move || -> Result<Vec<OcrSlotView>, String> {
        let recognized = recognize_layout(
            engine.as_ref(),
            &frame_for_task.image,
            &layout_for_task,
        )
        .map_err(|error| format!("OCR 识别失败: {error}"))?;
        let matched = match_slots_to_bundle(&bundle_for_task, &recognized);
        Ok(matched
            .iter()
            .map(|slot| OcrSlotView {
                slot: slot.slot,
                raw_text: slot.raw_text.clone(),
                ocr_confidence: slot.ocr_confidence,
                matched_id: slot.resolved.as_ref().map(|item| item.id.clone()),
                matched_name: slot.resolved.as_ref().map(|item| item.name.clone()),
                match_score: slot.resolved.as_ref().map(|item| item.match_score),
            })
            .collect())
    })
    .await
    .map_err(|error| format!("校准试跑 OCR 任务异常: {error}"))??;
    Ok(CalibrationOcrResult {
        elapsed_ms: started.elapsed().as_millis() as u64,
        layout,
        slots,
    })
}

#[tauri::command]
pub fn save_calibration_layout(
    state: State<'_, AppState>,
    boxes: Vec<PixelBox>,
) -> Result<SaveLayoutResult, String> {
    let frame = current_calibration_frame(&state)
        .ok_or_else(|| "尚无校准图像，请先载入校准样本".to_string())?;
    let layout = boxes_to_layout(&boxes, frame.width, frame.height)?;
    let path = layout
        .save_for_resolution(&state.layout_dir, frame.width, frame.height)
        .map_err(|error| format!("保存布局失败: {error}"))?;
    Ok(SaveLayoutResult {
        path: path.display().to_string(),
        width: frame.width,
        height: frame.height,
        layout,
    })
}
