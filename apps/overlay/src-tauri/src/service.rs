use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hexhelper_capture::{
    ensure_ocr_assets, match_slots_to_bundle, ocr_assets_status, recognize_auto,
    recognize_offer_band, recognized_from_auto, ClientArea, MatchedSlot, OnnxOcrDetEngine,
    OnnxOcrEngine, PixelRect, RecognizedSlot, OCR_DET_MODEL_FILE, OCR_DICT_FILE, OCR_MODEL_FILE,
};
use hexhelper_core::{
    build_advice_request, build_local_summary, fetch_latest_meta, localize_core_builds,
    name_similarity, normalize_name, rank_candidates, resolve_augment, resolve_hero, sync_and_save,
    CandidateScore, KnowledgeBundle, LlmAdvisor, LlmClient, ResolvedHero, SyncSource,
};
use hexhelper_lol_api::{
    GameStateSource, LiveClientApiSource, LiveMatchContext, ReadOnlyLcuSource,
};
use image::RgbaImage;
use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow,
};

use crate::analysis::{
    plan_smart_layer, AppNoticePayload, FastHeroView, FastLayerPayload, OcrSlotView,
    SmartLayerPayload, SmartPlan, WatcherStatusPayload,
};
use crate::portable::{load_config, pick_config_read_path};
use crate::state::AppState;
use crate::win32_ext::{
    configure_hud_window_no_activate, hide_hud_window, is_hud_window_visible, show_hud_no_activate,
};

pub const HUD_BASE_WIDTH: f64 = 1080.0;
pub const HUD_BASE_HEIGHT: f64 = 114.0;
pub const HUD_BASE_TOP_Y: f64 = 70.0;
pub const MAIN_BASE_WIDTH: f64 = 780.0;
pub const MAIN_BASE_HEIGHT: f64 = 622.0;
pub const MAIN_MIN_SCALE: f64 = 1.0;
pub const MAIN_MAX_SCALE: f64 = 2.0;

#[derive(Debug, Clone, Serialize)]
pub struct StatusView {
    pub bundle_ready: bool,
    pub bundle_error: Option<String>,
    pub patch: Option<String>,
    pub seq: Option<u64>,
    pub snapshot_at: Option<String>,
    pub hero_count: usize,
    pub augment_count: usize,
    pub ocr_ready: bool,
    pub det_ready: bool,
    pub portable_root: String,
    pub config_source: String,
    pub watcher: WatcherStatusPayload,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncCheckResult {
    pub updated: bool,
    pub patch: String,
    pub seq: u64,
    pub message: String,
    pub status: StatusView,
}

pub fn status_view(state: &AppState) -> StatusView {
    let bundle = state.bundle.read().unwrap().clone();
    let bundle_error = state.bundle_error.lock().unwrap().clone();
    let (patch, seq, snapshot_at, hero_count, augment_count) = match bundle.as_ref() {
        Some(bundle) => (
            Some(bundle.meta.patch.clone()),
            Some(bundle.meta.seq),
            bundle.meta.snapshot_at.clone(),
            bundle.meta.hero_count,
            bundle.meta.augment_count,
        ),
        None => (None, None, None, 0, 0),
    };
    let ocr = ocr_assets_status(&state.ocr_dir);
    let config_source = pick_config_read_path(&state.config_dir)
        .and_then(|path| path.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "内置默认".to_string());
    let watcher = state.watcher_status.lock().unwrap().clone();
    StatusView {
        bundle_ready: bundle.is_some(),
        bundle_error,
        patch,
        seq,
        snapshot_at,
        hero_count,
        augment_count,
        ocr_ready: ocr.ready,
        det_ready: ocr.det_ready,
        portable_root: state.root.display().to_string(),
        config_source,
        watcher,
    }
}

pub fn emit_notice(app: &AppHandle, message: impl Into<String>) {
    let _ = app.emit(
        "app-notice",
        AppNoticePayload {
            message: message.into(),
        },
    );
}

pub fn emit_status_updated(app: &AppHandle, state: &AppState) {
    let _ = app.emit("status-updated", status_view(state));
}

pub fn update_watcher_status(
    app: &AppHandle,
    state: &AppState,
    kind: &str,
    label: impl Into<String>,
) {
    let payload = WatcherStatusPayload {
        state: kind.to_string(),
        label: label.into(),
        auto_detect: state.auto_detect.load(Ordering::SeqCst),
    };
    let changed = {
        let mut guard = state.watcher_status.lock().unwrap();
        if guard.state == payload.state
            && guard.label == payload.label
            && guard.auto_detect == payload.auto_detect
        {
            false
        } else {
            *guard = payload.clone();
            true
        }
    };
    if changed {
        let _ = app.emit("watcher-status", payload);
    }
}

pub fn hud_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("hud")
}

pub fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = main_window(app) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 按显示器逻辑高度相对 1080p 等比缩放主控台：1080p 及以下保持 1.0（780×622 原生尺寸），2K/4K 等比放大。
pub fn compute_main_scale(physical_height: u32, dpi_scale: f64) -> f64 {
    let safe_dpi = if dpi_scale.is_finite() && dpi_scale > 0.1 {
        dpi_scale
    } else {
        1.0
    };
    let logical_height = physical_height as f64 / safe_dpi;
    (logical_height / 1080.0).clamp(MAIN_MIN_SCALE, MAIN_MAX_SCALE)
}

pub type MainMonitorKey = (u32, u32, u32);

fn main_monitor(window: &WebviewWindow) -> Option<tauri::Monitor> {
    window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
}

fn monitor_key(monitor: &tauri::Monitor) -> MainMonitorKey {
    (
        monitor.size().width,
        monitor.size().height,
        (monitor.scale_factor() * 1000.0).round() as u32,
    )
}

fn outer_size_offsets(window: &WebviewWindow) -> (i32, i32) {
    match (window.outer_size(), window.inner_size()) {
        (Ok(outer), Ok(inner)) => (
            outer.width.saturating_sub(inner.width) as i32,
            outer.height.saturating_sub(inner.height) as i32,
        ),
        _ => (0, 0),
    }
}

/// 主控台当前所在显示器（宽度、高度、DPI×1000），用于判断跨屏移动是否需要重新适配。
pub fn main_monitor_key(app: &AppHandle) -> Option<MainMonitorKey> {
    let window = main_window(app)?;
    main_monitor(&window).map(|monitor| monitor_key(&monitor))
}

/// 按所在/主显示器分辨率设置主控台窗口尺寸并居中。
pub fn apply_main_window_scale(app: &AppHandle) {
    let Some(window) = main_window(app) else {
        return;
    };
    let Some(monitor) = main_monitor(&window) else {
        return;
    };
    let dpi = monitor.scale_factor();
    let scale = compute_main_scale(monitor.size().height, dpi);
    let (offset_w, offset_h) = outer_size_offsets(&window);
    let phys_w = (MAIN_BASE_WIDTH * scale * dpi).round() as i32;
    let phys_h = (MAIN_BASE_HEIGHT * scale * dpi).round() as i32;
    let outer_w = phys_w + offset_w;
    let outer_h = phys_h + offset_h;
    let _ = window.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));
    let x = monitor.position().x + ((monitor.size().width as i32 - outer_w) / 2);
    let y = monitor.position().y + ((monitor.size().height as i32 - outer_h) / 2);
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

/// 主控台跨显示器移动或 DPI 变化后，按新显示器重新等比缩放并把窗口夹在当前显示器范围内。
pub fn refit_main_window_to_monitor(app: &AppHandle) -> Option<MainMonitorKey> {
    let window = main_window(app)?;
    let monitor = main_monitor(&window)?;
    let dpi = monitor.scale_factor();
    let scale = compute_main_scale(monitor.size().height, dpi);
    let (offset_w, offset_h) = outer_size_offsets(&window);
    let phys_w = (MAIN_BASE_WIDTH * scale * dpi).round() as i32;
    let phys_h = (MAIN_BASE_HEIGHT * scale * dpi).round() as i32;
    let outer_w = phys_w + offset_w;
    let outer_h = phys_h + offset_h;
    let mon_x = monitor.position().x;
    let mon_y = monitor.position().y;
    let mon_w = monitor.size().width as i32;
    let mon_h = monitor.size().height as i32;
    let (mut x, mut y) = window
        .outer_position()
        .map(|position| (position.x, position.y))
        .unwrap_or((mon_x + (mon_w - outer_w) / 2, mon_y + (mon_h - outer_h) / 2));
    x = x.clamp(mon_x, (mon_x + mon_w - outer_w).max(mon_x));
    y = y.clamp(mon_y, (mon_y + mon_h - outer_h).max(mon_y));
    let _ = window.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));
    let _ = window.set_position(PhysicalPosition::new(x, y));
    Some(monitor_key(&monitor))
}

pub fn hide_hud(app: &AppHandle) {
    let _ = app.emit("hud-hide", ());
    let app_clone = app.clone();
    let seq = app
        .state::<AppState>()
        .preview_seq
        .load(Ordering::SeqCst);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(165)).await;
        if app_clone.state::<AppState>().preview_seq.load(Ordering::SeqCst) == seq {
            if let Some(window) = hud_window(&app_clone) {
                hide_hud_window(&window);
            }
        }
    });
}

/// 切出游戏时仅隐藏窗口、不派发 hud-hide：保留前端已渲染内容，切回游戏时可直接恢复显示。
pub fn hide_hud_immediate(app: &AppHandle) {
    if let Some(window) = hud_window(app) {
        hide_hud_window(&window);
    }
}

/// 根据窗口当前可见性更新手动隐藏标记，返回切换后是否应显示 HUD。
fn apply_hud_toggle_state(manual_hidden: &std::sync::atomic::AtomicBool, window_visible: bool) -> bool {
    if window_visible {
        manual_hidden.store(true, Ordering::SeqCst);
        false
    } else {
        manual_hidden.store(false, Ordering::SeqCst);
        true
    }
}

pub fn toggle_hud_visibility(app: &AppHandle) -> Result<bool, String> {
    let window = hud_window(app).ok_or_else(|| "未找到局内悬浮窗".to_string())?;
    let state = app.state::<AppState>();
    let visible = is_hud_window_visible(&window);
    let should_show = apply_hud_toggle_state(&state.hud_manual_hidden, visible);
    if !should_show {
        // F10 主动隐藏直接收起窗口，不派发 hud-hide，保留当前卡片内容供再次显示。
        hide_hud_immediate(app);
        Ok(false)
    } else {
        state.preview_seq.fetch_add(1, Ordering::SeqCst);
        show_hud_no_activate(&window);
        let _ = app.emit("hud-show", ());
        Ok(true)
    }
}

/// 严格按游戏客户区高度 H 为基准等比缩放定位（1080p 基准：1080×104 悬停于 Y=77）：
///   s = clientH / 1080
///   hudW = round(base_width * s)（水平居中；四选一时 base_width 按卡片节距加宽）
///   hudH = round(104 * s)
///   hudY = clientY + round(77 * s)（底边 181*s，距卡顶 195*s 稳留 14*s 净空）
/// 返回前端 base_width×104 一倍画板所需的 CSS transform scale 系数。
pub fn compute_hud_geometry(
    client_area: &ClientArea,
    dpi_scale: f64,
) -> (u32, u32, i32, i32, f64) {
    compute_hud_geometry_with_base_width(client_area, dpi_scale, HUD_BASE_WIDTH, None)
}

fn compute_hud_geometry_with_base_width(
    client_area: &ClientArea,
    dpi_scale: f64,
    base_width: f64,
    center_x: Option<f64>,
) -> (u32, u32, i32, i32, f64) {
    let s = (client_area.height as f64 / 1080.0).max(0.45);
    let raw_w = (base_width * s).round().max(480.0);
    // 极端窄屏窗口下按客户区宽度夹紧，同时等比维持高度与缩放系数
    let max_w = (client_area.width as f64 - 16.0).max(480.0);
    let effective_s = if raw_w > max_w {
        max_w / base_width
    } else {
        s
    };
    let phys_w = (base_width * effective_s).round() as u32;
    let phys_h = (HUD_BASE_HEIGHT * effective_s).round() as u32;
    let x = match center_x {
        Some(center) => {
            let min_x = client_area.screen_x;
            let max_x =
                client_area.screen_x + (client_area.width as i32 - phys_w as i32).max(0);
            (center.round() as i32 - phys_w as i32 / 2).clamp(min_x, max_x)
        }
        None => client_area.screen_x + ((client_area.width as i32 - phys_w as i32) / 2),
    };
    let y = client_area.screen_y + (HUD_BASE_TOP_Y * s).round() as i32;
    let safe_dpi = if dpi_scale.is_finite() && dpi_scale > 0.1 {
        dpi_scale
    } else {
        1.0
    };
    let css_scale = (phys_w as f64 / safe_dpi) / base_width;
    (phys_w, phys_h, x, y, css_scale)
}

/// 四选一时按检测到的卡片中心节距加宽 HUD，并返回卡片组中心屏幕 X 以对齐水平位置；
/// 三选一或非法输入返回 None，保持原有居中几何。
fn four_card_hud_layout(client_area: &ClientArea, rects: &[PixelRect]) -> Option<(f64, f64)> {
    if rects.len() != 4 || client_area.height == 0 {
        return None;
    }
    let mut centers: Vec<f64> = rects
        .iter()
        .map(|rect| rect.x as f64 + rect.width as f64 / 2.0)
        .collect();
    centers.sort_by(|a, b| a.total_cmp(b));
    let pitch = (centers[3] - centers[0]) / 3.0;
    if !pitch.is_finite() || pitch <= 0.0 {
        return None;
    }
    // 4 列网格：左右 padding 共 20px、3 个 12px 列间距，列中心距 = (base_width - 20 + 12) / 4。
    let spacing_base = pitch * HUD_BASE_WIDTH / client_area.height as f64;
    let width = spacing_base * 4.0 + 8.0;
    let max_width = ((client_area.width as f64 - 16.0).max(480.0) * HUD_BASE_WIDTH
        / client_area.height as f64)
        .max(HUD_BASE_WIDTH);
    let width = width.clamp(HUD_BASE_WIDTH, max_width);
    // 首尾槽中心中点作为卡片组中心（屏幕坐标）。
    let group_center = client_area.screen_x as f64 + (centers[0] + centers[3]) / 2.0;
    Some((width, group_center))
}

#[cfg(test)]
fn hud_base_width_for_cards(client_area: &ClientArea, rects: &[PixelRect]) -> f64 {
    four_card_hud_layout(client_area, rects)
        .map(|(width, _)| width)
        .unwrap_or(HUD_BASE_WIDTH)
}

fn compute_hud_geometry_above_cards(
    client_area: &ClientArea,
    dpi_scale: f64,
    rects: &[PixelRect],
) -> (u32, u32, i32, i32, f64) {
    let (base_width, center_x) = match four_card_hud_layout(client_area, rects) {
        Some((width, center)) => (width, Some(center)),
        None => (HUD_BASE_WIDTH, None),
    };
    compute_hud_geometry_with_base_width(client_area, dpi_scale, base_width, center_x)
}

/// 仅当尺寸/位置变化或窗口不可见时才调用原生 set/show；allow_show=false 时只更新几何不显示窗口。
fn should_show_hud(
    size_changed: bool,
    pos_changed: bool,
    window_visible: bool,
    allow_show: bool,
) -> bool {
    allow_show && (size_changed || pos_changed || !window_visible)
}

fn apply_hud_geometry(
    window: &WebviewWindow,
    phys_w: u32,
    phys_h: u32,
    x: i32,
    y: i32,
    allow_show: bool,
) {
    let size_changed = window
        .inner_size()
        .map(|size| size.width != phys_w || size.height != phys_h)
        .unwrap_or(true);
    let pos_changed = window
        .outer_position()
        .map(|position| position.x != x || position.y != y)
        .unwrap_or(true);
    if size_changed {
        let _ = window.set_size(PhysicalSize::new(phys_w, phys_h));
    }
    if pos_changed {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    if should_show_hud(
        size_changed,
        pos_changed,
        is_hud_window_visible(window),
        allow_show,
    ) {
        show_hud_no_activate(window);
    }
}

/// 将局内 HUD 精确等比定位在游戏海克斯选卡卡片正上方，返回前端 CSS 缩放系数。
/// 用户手动隐藏（F10）期间只更新尺寸/位置/数据，不自动显示窗口。
pub fn position_hud_above_cards(
    app: &AppHandle,
    client_area: &ClientArea,
    rects: &[PixelRect],
) -> f64 {
    let Some(window) = hud_window(app) else {
        return 1.0;
    };
    let state = app.state::<AppState>().inner().clone();
    let manual_hidden = state.hud_manual_hidden.load(Ordering::SeqCst);
    if !manual_hidden {
        state.preview_seq.fetch_add(1, Ordering::SeqCst);
    }
    let dpi = window.scale_factor().unwrap_or(1.0);
    let (phys_w, phys_h, x, y, css_scale) =
        compute_hud_geometry_above_cards(client_area, dpi, rects);
    apply_hud_geometry(&window, phys_w, phys_h, x, y, !manual_hidden);
    css_scale
}

/// 将 HUD 按主显示器高度等比居中定位（用于 3.8 秒样式预览），返回前端 CSS 缩放系数。
pub fn position_hud_center_top(app: &AppHandle) -> f64 {
    let Some(window) = hud_window(app) else {
        return 1.0;
    };
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        show_hud_no_activate(&window);
        return 1.0;
    };
    let area = ClientArea {
        screen_x: monitor.position().x,
        screen_y: monitor.position().y,
        width: monitor.size().width,
        height: monitor.size().height,
        window_x: monitor.position().x,
        window_y: monitor.position().y,
        window_width: monitor.size().width,
        window_height: monitor.size().height,
    };
    let dpi = monitor.scale_factor();
    let (phys_w, phys_h, x, y, css_scale) = compute_hud_geometry(&area, dpi);
    // 主动预览允许显示窗口，但不修改 hud_manual_hidden 标记。
    apply_hud_geometry(&window, phys_w, phys_h, x, y, true);
    css_scale
}

pub async fn ensure_ocr_engines(
    state: &AppState,
) -> Result<(Arc<OnnxOcrEngine>, Option<Arc<OnnxOcrDetEngine>>), String> {
    let existing_rec = state.ocr_engine.lock().unwrap().clone();
    let existing_det = state.det_engine.lock().unwrap().clone();
    if let Some(rec) = existing_rec {
        return Ok((rec, existing_det));
    }

    // 若本地缺少模型（例如开发目录或被误删），自动静默补齐。
    let status = ocr_assets_status(&state.ocr_dir);
    if !status.ready || !status.det_ready {
        let _ = ensure_ocr_assets(&state.ocr_dir).await;
    }

    let model_path = state.ocr_dir.join(OCR_MODEL_FILE);
    let det_path = state.ocr_dir.join(OCR_DET_MODEL_FILE);
    let dict_path = state.ocr_dir.join(OCR_DICT_FILE);

    let (rec_built, det_built) = tokio::task::spawn_blocking(move || {
        let rec = OnnxOcrEngine::from_paths(&model_path, &dict_path)
            .map_err(|error| format!("本地识图引擎未就绪：{error}"))?;
        let det = if det_path.is_file() {
            Some(Arc::new(
                OnnxOcrDetEngine::from_path(&det_path)
                    .map_err(|error| format!("加载文本检测模型失败：{error}"))?,
            ))
        } else {
            None
        };
        Ok::<_, String>((Arc::new(rec), det))
    })
    .await
    .map_err(|error| format!("加载识图引擎任务异常: {error}"))??;

    *state.ocr_engine.lock().unwrap() = Some(rec_built.clone());
    *state.det_engine.lock().unwrap() = det_built.clone();
    Ok((rec_built, det_built))
}

fn format_snapshot_time(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let (date, rest) = raw.split_once('T')?;
    let time = rest.get(..5)?;
    if date.len() != 10 || time.as_bytes().get(2) != Some(&b':') {
        return None;
    }
    Some(format!("{date} {time}"))
}

/// 仅拉 ~200B 的 latest.json 检查是否需要更新，需要时再拉取完整胜率库并热更新内存。
pub async fn check_and_sync_bundle(
    app: &AppHandle,
    state: &AppState,
    force: bool,
) -> Result<SyncCheckResult, String> {
    let source = SyncSource::default();
    let current_meta = state.current_bundle().map(|b| (b.meta.patch.clone(), b.meta.seq));

    if !force {
        if let Some((cur_patch, cur_seq)) = &current_meta {
            let remote = fetch_latest_meta(&source)
                .await
                .map_err(|error| format!("检查版本失败：{error}"))?;
            if remote.patch == *cur_patch && remote.seq == *cur_seq {
                let snapshot_note = state
                    .current_bundle()
                    .and_then(|bundle| bundle.meta.snapshot_at.clone())
                    .and_then(|raw| format_snapshot_time(&raw))
                    .map(|time| format!(" · {time}"))
                    .unwrap_or_default();
                return Ok(SyncCheckResult {
                    updated: false,
                    patch: remote.patch,
                    seq: remote.seq,
                    message: format!("已是最新{snapshot_note}（版本 {} · 快照 {}）", cur_patch, cur_seq),
                    status: status_view(state),
                });
            }
        }
    }

    let bundle = sync_and_save(&source, &state.bundle_path)
        .await
        .map_err(|error| format!("更新大数据失败（保留现有缓存）：{error}"))?;
    let patch = bundle.meta.patch.clone();
    let seq = bundle.meta.seq;
    let hero_count = bundle.meta.hero_count;
    let augment_count = bundle.meta.augment_count;
    state.install_bundle(bundle);
    emit_status_updated(app, state);
    Ok(SyncCheckResult {
        updated: true,
        patch: patch.clone(),
        seq,
        message: format!("已更新到 {patch}（{hero_count} 英雄 / {augment_count} 海克斯）"),
        status: status_view(state),
    })
}

pub struct PreparedCardFrame {
    pub hero: FastHeroView,
    pub ocr_slots: Vec<OcrSlotView>,
    pub rects: Vec<PixelRect>,
    pub ranked: Vec<CandidateScore>,
    pub resolved_hero: ResolvedHero,
    pub enemies: Vec<String>,
    pub combo_key: String,
}

fn resolve_hero_name(bundle: &KnowledgeBundle, query: &str) -> Option<String> {
    if let Some(resolved) = resolve_hero(bundle, query) {
        return Some(resolved.name);
    }
    bundle.heroes.get(query).map(|hero| hero.name.clone())
}

fn prepare_frame_from_matched(
    bundle: &KnowledgeBundle,
    matched: &[MatchedSlot],
    rects: Vec<PixelRect>,
    context: &LiveMatchContext,
    fallback_slots: Option<&[Option<String>]>,
) -> Result<PreparedCardFrame, String> {
    let slot_count = matched.len();
    let resolved_count = matched.iter().filter(|slot| slot.resolved.is_some()).count();
    // 局部缺槽回填要求所有已识别槽位在当前 fallback 同 index 名称逐一匹配，
    // 避免同名卡片换位或其它候选误重名时把错误卡片回填到缺失槽。
    let can_merge_partial = matches!(slot_count, 3 | 4)
        && resolved_count + 1 == slot_count
        && fallback_slots.is_some_and(|previous| {
            previous.len() == slot_count
                && matched.iter().enumerate().all(|(index, slot)| match &slot.resolved {
                    Some(resolved) => {
                        previous.get(index).and_then(Option::as_deref) == Some(resolved.name.as_str())
                    }
                    None => true,
                })
        });

    let mut ocr_slots: Vec<OcrSlotView> = Vec::with_capacity(matched.len());
    for (index, slot) in matched.iter().enumerate() {
        let mut matched_id = slot.resolved.as_ref().map(|item| item.id.clone());
        let mut matched_name = slot.resolved.as_ref().map(|item| item.name.clone());
        let mut match_score = slot.resolved.as_ref().map(|item| item.match_score);
        if can_merge_partial && slot.resolved.is_none() {
            if let Some(previous_name) = fallback_slots
                .and_then(|previous| previous.get(index))
                .and_then(|name| name.as_deref())
            {
                if let Some(resolved) = resolve_augment(bundle, previous_name) {
                    matched_id = Some(resolved.id);
                    matched_name = Some(resolved.name);
                    match_score = Some(resolved.match_score);
                }
            }
        }
        ocr_slots.push(OcrSlotView {
            slot: slot.slot,
            raw_text: slot.raw_text.clone(),
            ocr_confidence: slot.ocr_confidence,
            matched_id,
            matched_name,
            match_score,
        });
    }

    let hero_query = context
        .hero
        .as_deref()
        .ok_or_else(|| "当前对局缺少英雄信息".to_string())?;
    let hero_name = resolve_hero_name(bundle, hero_query)
        .ok_or_else(|| format!("无法识别英雄 '{hero_query}'"))?;
    let fallback_hero = bundle.heroes.get(&hero_name).map(|hero| ResolvedHero {
        id: hero.id.clone(),
        name: hero.name.clone(),
        title: hero.title.clone(),
        match_score: 1.0,
    });
    let resolved_hero = resolve_hero(bundle, &hero_name)
        .or(fallback_hero)
        .ok_or_else(|| format!("无法识别英雄 '{hero_query}'"))?;

    let mut unique_candidates: Vec<String> = Vec::new();
    for slot in &ocr_slots {
        if let Some(name) = &slot.matched_name {
            if !unique_candidates.contains(name) {
                unique_candidates.push(name.clone());
            }
        }
    }
    let (resolved_hero, ranked) = if unique_candidates.is_empty() {
        (resolved_hero, Vec::new())
    } else {
        rank_candidates(bundle, &resolved_hero.name, &unique_candidates)
            .map_err(|error| format!("胜率排序失败: {error}"))?
    };

    let hero_info = bundle.heroes.get(&resolved_hero.id);
    let win_rate = hero_info.map(|hero| hero.win_rate).unwrap_or(0.0);
    let raw_core_builds = hero_info
        .map(|hero| {
            hero.core_builds
                .iter()
                .take(3)
                .map(|build| build.items.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let core_builds = localize_core_builds(&raw_core_builds, &bundle.items);

    let mut key_parts: Vec<String> = ocr_slots
        .iter()
        .map(|slot| {
            slot.matched_id
                .clone()
                .unwrap_or_else(|| "-".to_string())
        })
        .collect();
    key_parts.push(resolved_hero.id.clone());
    let combo_key = key_parts.join("|");

    let hero = FastHeroView {
        id: resolved_hero.id.clone(),
        name: resolved_hero.name.clone(),
        title: resolved_hero.title.clone(),
        win_rate,
        core_builds,
    };
    let enemies = context
        .enemies
        .iter()
        .map(|enemy| resolve_hero_name(bundle, enemy).unwrap_or_else(|| enemy.clone()))
        .collect();

    Ok(PreparedCardFrame {
        hero,
        ocr_slots,
        rects,
        ranked,
        resolved_hero,
        enemies,
        combo_key,
    })
}

pub fn prepare_frame_from_recognized(
    bundle: &KnowledgeBundle,
    recognized: &[RecognizedSlot],
    context: &LiveMatchContext,
    fallback_slots: Option<&[Option<String>]>,
) -> Result<PreparedCardFrame, String> {
    let matched = match_slots_to_bundle(bundle, recognized);
    let rects = recognized.iter().map(|slot| slot.rect).collect();
    prepare_frame_from_matched(bundle, &matched, rects, context, fallback_slots)
}

pub fn prepare_frame_auto(
    bundle: &KnowledgeBundle,
    rec: &OnnxOcrEngine,
    det: Option<&OnnxOcrDetEngine>,
    frame: &RgbaImage,
    layout_dir: &Path,
    context: &LiveMatchContext,
    fallback_slots: Option<&[Option<String>]>,
) -> Result<PreparedCardFrame, String> {
    let auto = recognize_auto(rec, det, frame, layout_dir, bundle)
        .map_err(|error| format!("识卡失败: {error}"))?;
    prepare_frame_from_matched(bundle, &auto.slots, auto.rects, context, fallback_slots)
}

pub async fn fetch_live_context() -> Result<LiveMatchContext, String> {
    if let Ok(source) = LiveClientApiSource::new() {
        if let Ok(context) = source.fetch_state().await {
            return Ok(context);
        }
    }
    let lcu = ReadOnlyLcuSource::with_default_lockfile();
    lcu.fetch_state()
        .await
        .map_err(|_| "未检测到进行中的海克斯大乱斗对局".to_string())
}

/// 推送极速层（含无 AI 兜底本地摘要）到 HUD，并按需带 400ms 防抖与缓存异步请求 AI。
#[allow(clippy::too_many_arguments)]
pub fn publish_cards_to_hud(
    app: &AppHandle,
    state: &AppState,
    bundle: Arc<KnowledgeBundle>,
    prepared: PreparedCardFrame,
    client_area: &ClientArea,
    picked: Vec<String>,
    elapsed_ms: u64,
    ai_debounce_ms: u64,
) {
    let analysis_id = state.gate.begin();
    let local_summary = build_local_summary(
        &prepared.hero.name,
        prepared.hero.win_rate,
        &prepared.hero.core_builds,
        &prepared.ranked,
    );

    let hud_scale = position_hud_above_cards(app, client_area, &prepared.rects);

    let fast_payload = FastLayerPayload {
        analysis_id,
        preview: false,
        hud_scale,
        elapsed_ms,
        hero: prepared.hero,
        ocr_slots: prepared.ocr_slots,
        ranked: prepared.ranked.clone(),
        enemies: prepared.enemies.clone(),
        picked: picked.clone(),
        local_summary,
    };
    let _ = app.emit("hud-fast", fast_payload);

    if prepared.ranked.is_empty() {
        return;
    }

    let app_for_llm = app.clone();
    let state_for_llm = state.clone();
    let resolved_hero = prepared.resolved_hero;
    let ranked_for_llm = prepared.ranked;
    let enemies_for_llm = prepared.enemies;
    let cache_key = build_ai_cache_key(&resolved_hero.id, &ranked_for_llm, &picked, &enemies_for_llm);

    tokio::spawn(async move {
        // 检查本局缓存：同组卡 0ms 复用，零废请求。
        if let Some(cached) = state_for_llm.ai_cache.lock().unwrap().get(&cache_key).cloned() {
            if state_for_llm.gate.is_current(analysis_id) {
                let _ = app_for_llm.emit(
                    "hud-smart",
                    SmartLayerPayload {
                        analysis_id,
                        status: "ok".to_string(),
                        message: "已命中本局缓存".to_string(),
                        profile: None,
                        protocol: None,
                        elapsed_ms: 0,
                        advice: Some(cached),
                    },
                );
            }
            return;
        }

        // 秒刷防抖：等卡片在屏幕上稳定 400ms 再发起付费 AI 请求。
        if ai_debounce_ms > 0 {
            tokio::time::sleep(Duration::from_millis(ai_debounce_ms)).await;
            if !state_for_llm.gate.is_current(analysis_id) {
                return;
            }
        }

        let payload = run_smart_layer(
            &state_for_llm,
            &bundle,
            &resolved_hero,
            &ranked_for_llm,
            &picked,
            &enemies_for_llm,
            analysis_id,
        )
        .await;

        if payload.status == "ok" {
            if let Some(advice) = &payload.advice {
                state_for_llm
                    .ai_cache
                    .lock()
                    .unwrap()
                    .insert(cache_key, advice.clone());
            }
        }
        if state_for_llm.gate.is_current(analysis_id) {
            let _ = app_for_llm.emit("hud-smart", payload);
        }
    });
}

fn build_ai_cache_key(
    hero_id: &str,
    ranked: &[CandidateScore],
    picked: &[String],
    enemies: &[String],
) -> String {
    let mut cand_ids: Vec<&str> = ranked.iter().map(|c| c.augment_id.as_str()).collect();
    cand_ids.sort_unstable();
    let mut picked_sorted: Vec<&str> = picked.iter().map(String::as_str).collect();
    picked_sorted.sort_unstable();
    let mut enemy_sorted: Vec<&str> = enemies.iter().map(String::as_str).collect();
    enemy_sorted.sort_unstable();
    format!(
        "{hero_id}|{}|{}|{}",
        cand_ids.join(","),
        picked_sorted.join(","),
        enemy_sorted.join(",")
    )
}

/// 手动热键触发识卡（零防抖立即分析，兜底自动检测）。
pub fn trigger_manual_analysis(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>().inner().clone();
    let bundle = state
        .current_bundle()
        .ok_or_else(|| "大数据正在同步，请稍等几秒再试。".to_string())?;
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        let Ok(context) = fetch_live_context().await else {
            emit_notice(&app_handle, "当前未检测到进行中的海克斯大乱斗对局");
            return;
        };
        let layout_dir = state.layout_dir.clone();
        let captured = tokio::task::spawn_blocking(move || {
            crate::watcher::capture_probe(&layout_dir, true)
        })
        .await;
        let probe = match captured {
            Ok(Ok(Some(probe))) => probe,
            Ok(Ok(None)) => {
                emit_notice(&app_handle, "未能截取英雄联盟画面（请确认游戏为无边框或窗口化）");
                return;
            }
            Ok(Err(error)) => {
                tracing::debug!("手动识卡截屏失败: {error}");
                emit_notice(&app_handle, format!("未能截取英雄联盟画面：{error}"));
                return;
            }
            Err(error) => {
                tracing::debug!("手动识卡截屏任务异常: {error}");
                emit_notice(&app_handle, "手动识卡截屏任务异常，请重试");
                return;
            }
        };
        let (rec, det) = match ensure_ocr_engines(&state).await {
            Ok(engines) => engines,
            Err(error) => {
                emit_notice(&app_handle, format!("本地识图引擎未就绪：{error}"));
                return;
            }
        };
        let layout_dir_task = state.layout_dir.clone();
        let bundle_task = bundle.clone();
        let ctx_task = context.clone();
        let client_area = probe.client_area;
        let band = probe.band;
        let image = probe.image;
        let prepared = tokio::task::spawn_blocking(move || {
            crate::win32_ext::lower_current_thread_priority();
            let recognized = match band {
                Some(band) => recognize_offer_band(
                    rec.as_ref(),
                    &image,
                    band.origin_x,
                    band.origin_y,
                    client_area.width,
                    client_area.height,
                    &band.layout,
                    &bundle_task,
                    None,
                )
                .map_err(|error| format!("标题带识卡失败: {error}"))?,
                None => {
                    let auto = recognize_auto(
                        rec.as_ref(),
                        det.as_deref(),
                        &image,
                        &layout_dir_task,
                        &bundle_task,
                    )
                    .map_err(|error| format!("整帧识卡失败: {error}"))?;
                    recognized_from_auto(&auto)
                }
            };
            prepare_frame_from_recognized(&bundle_task, &recognized, &ctx_task, None)
        })
        .await;
        match prepared {
            Ok(Ok(prepared)) if !prepared.ranked.is_empty() => {
                let match_key = format!(
                    "{}|{}",
                    context.hero.as_deref().unwrap_or(""),
                    context.enemies.join(",")
                );
                let picked = {
                    let mut tracker = state.picked.lock().unwrap();
                    let reset = tracker.observe_match(
                        &match_key,
                        context.game_time_secs,
                        &context.picked_augments,
                    );
                    if reset {
                        state.ai_cache.lock().unwrap().clear();
                    }
                    tracker.list()
                };
                tracing::debug!(
                    "手动识卡成功: ranked={} elapsed={}ms",
                    prepared.ranked.len(),
                    started.elapsed().as_millis()
                );
                publish_cards_to_hud(
                    &app_handle,
                    &state,
                    bundle,
                    prepared,
                    &client_area,
                    picked,
                    started.elapsed().as_millis() as u64,
                    0,
                );
            }
            Ok(Ok(_)) => {
                tracing::debug!("手动识卡未匹配: elapsed={}ms", started.elapsed().as_millis());
                emit_notice(&app_handle, "画面中未发现海克斯选卡卡片");
            }
            Ok(Err(error)) => {
                tracing::warn!("手动识卡失败: {error}");
                emit_notice(&app_handle, format!("识卡失败：{error}"));
            }
            Err(error) => {
                tracing::warn!("手动识卡任务异常: {error}");
                emit_notice(&app_handle, "手动识卡任务异常，请重试");
            }
        }
    });
    Ok(())
}

/// 在桌面顶部弹出 3.5 秒静态示例全息顶条，用于预览当前源计划三色主题效果。
pub fn trigger_hud_preview(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>().inner().clone();
    let seq = state.preview_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let analysis_id = state.gate.begin();

    let candidates = vec![
        CandidateScore {
            query: "无限循环往复".to_string(),
            augment_id: "1388".to_string(),
            augment_name: "无限循环往复".to_string(),
            rarity: "prismatic".to_string(),
            description: "获得 60 技能急速，每次参与击杀再加 3 技能急速。".to_string(),
            icon_path: String::new(),
            match_score: 1.0,
            all_games: 63200,
            all_wins: 32480,
            all_win_rate: 0.514,
            all_wilson: 0.510,
            top_games: 3100,
            top_wins: 1570,
            top_win_rate: 0.506,
            top_wilson: 0.491,
            tags: vec![hexhelper_core::Tag::HighEloGem],
        },
        CandidateScore {
            query: "尤里卡".to_string(),
            augment_id: "1030".to_string(),
            augment_name: "尤里卡".to_string(),
            rarity: "gold".to_string(),
            description: "获得相当于 30% 法强的技能急速。".to_string(),
            icon_path: String::new(),
            match_score: 1.0,
            all_games: 143000,
            all_wins: 71930,
            all_win_rate: 0.503,
            all_wilson: 0.501,
            top_games: 7200,
            top_wins: 3560,
            top_win_rate: 0.494,
            top_wilson: 0.487,
            tags: vec![],
        },
        CandidateScore {
            query: "珠光护手".to_string(),
            augment_id: "1048".to_string(),
            augment_name: "珠光护手".to_string(),
            rarity: "prismatic".to_string(),
            description: "技能可以暴击，造成 145% 总伤害。".to_string(),
            icon_path: String::new(),
            match_score: 1.0,
            all_games: 100200,
            all_wins: 47600,
            all_win_rate: 0.475,
            all_wilson: 0.472,
            top_games: 4100,
            top_wins: 1850,
            top_win_rate: 0.451,
            top_wilson: 0.434,
            tags: vec![],
        },
    ];
    let core_builds = vec![vec![
        "卢登的回声".to_string(),
        "灭世者的死亡之帽".to_string(),
        "影焰".to_string(),
    ]];
    let local_summary = build_local_summary("拉克丝", 0.490, &core_builds, &candidates);
    let hud_scale = position_hud_center_top(app);
    let fast_payload = FastLayerPayload {
        analysis_id,
        preview: true,
        hud_scale,
        elapsed_ms: 180,
        hero: FastHeroView {
            id: "99".to_string(),
            name: "拉克丝".to_string(),
            title: "光辉女郎".to_string(),
            win_rate: 0.490,
            core_builds,
        },
        ocr_slots: candidates
            .iter()
            .enumerate()
            .map(|(idx, c)| OcrSlotView {
                slot: idx,
                raw_text: c.augment_name.clone(),
                ocr_confidence: 0.99,
                matched_id: Some(c.augment_id.clone()),
                matched_name: Some(c.augment_name.clone()),
                match_score: Some(1.0),
            })
            .collect(),
        ranked: candidates,
        enemies: vec![
            "赛恩".to_string(),
            "奥恩".to_string(),
            "蒙多医生".to_string(),
            "克格莫".to_string(),
            "璐璐".to_string(),
        ],
        picked: vec![],
        local_summary,
    };

    let _ = app.emit("hud-fast", fast_payload);
    let _ = app.emit(
        "hud-smart",
        SmartLayerPayload {
            analysis_id,
            status: "ok".to_string(),
            message: "样式预览".to_string(),
            profile: None,
            protocol: None,
            elapsed_ms: 0,
            advice: Some(hexhelper_core::AdviceResponse {
                pick: "无限循环往复".to_string(),
                should_reroll: false,
                synergy: "高技能急速滚雪球，中后期团战无缝放技能".to_string(),
                counter_note: "对面三坦克前排厚，高频 E 消耗拉扯最稳".to_string(),
                build_shift: "常规卢登 › 大帽 › 影焰，不必强堆暴击".to_string(),
                confidence: "高".to_string(),
            }),
        },
    );

    let app_clone = app.clone();
    let state_clone = state.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(3800)).await;
        if state_clone.preview_seq.load(Ordering::SeqCst) == seq {
            hide_hud(&app_clone);
        }
    });
    Ok(())
}

const ADVICE_PICK_SIMILARITY_MIN: f64 = 0.72;
const ADVICE_PICK_AMBIGUITY_GAP: f64 = 0.05;

/// 用当前候选集合校验 AI 返回的 pick：精确名称优先，其次候选内相似度与知识库解析；
/// 命中改写为候选规范全名，未命中或歧义回退到大数据首推，确保首推一致。
fn reconcile_advice_pick(
    advice: &mut hexhelper_core::AdviceResponse,
    ranked: &[CandidateScore],
    bundle: &KnowledgeBundle,
) {
    if ranked.is_empty() {
        return;
    }
    let raw = advice.pick.trim();
    let target = normalize_name(raw);
    if !target.is_empty() {
        let exact: Vec<usize> = ranked
            .iter()
            .enumerate()
            .filter(|(_, candidate)| normalize_name(&candidate.augment_name) == target)
            .map(|(index, _)| index)
            .collect();
        if exact.len() == 1 {
            advice.pick = ranked[exact[0]].augment_name.clone();
            return;
        }
        if exact.len() > 1 {
            let first_name = &ranked[exact[0]].augment_name;
            if exact
                .iter()
                .all(|&index| ranked[index].augment_name == *first_name)
            {
                advice.pick = first_name.clone();
                return;
            }
        }
    }
    let mut scores: Vec<(usize, f64)> = ranked
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            (
                index,
                name_similarity(raw, &candidate.augment_name),
            )
        })
        .collect();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    if let Some(&(best_index, best_score)) = scores.first() {
        if best_score >= ADVICE_PICK_SIMILARITY_MIN {
            let ambiguous = scores.get(1).is_some_and(|&(_, second_score)| {
                best_score - second_score < ADVICE_PICK_AMBIGUITY_GAP
            });
            if !ambiguous {
                advice.pick = ranked[best_index].augment_name.clone();
                return;
            }
            advice.pick = ranked[0].augment_name.clone();
            return;
        }
    }
    if let Some(resolved) = resolve_augment(bundle, raw) {
        let by_id: Vec<usize> = ranked
            .iter()
            .enumerate()
            .filter(|(_, candidate)| candidate.augment_id == resolved.id)
            .map(|(index, _)| index)
            .collect();
        if by_id.len() == 1 {
            advice.pick = ranked[by_id[0]].augment_name.clone();
            return;
        }
        let resolved_norm = normalize_name(&resolved.name);
        let by_name: Vec<usize> = ranked
            .iter()
            .enumerate()
            .filter(|(_, candidate)| normalize_name(&candidate.augment_name) == resolved_norm)
            .map(|(index, _)| index)
            .collect();
        if by_name.len() == 1 {
            advice.pick = ranked[by_name[0]].augment_name.clone();
            return;
        }
    }
    advice.pick = ranked[0].augment_name.clone();
}

#[allow(clippy::too_many_arguments)]
async fn run_smart_layer(
    state: &AppState,
    bundle: &KnowledgeBundle,
    resolved_hero: &ResolvedHero,
    ranked: &[CandidateScore],
    picked: &[String],
    enemies: &[String],
    analysis_id: u64,
) -> SmartLayerPayload {
    let started = Instant::now();
    let loaded = match load_config(&state.config_dir) {
        Ok(loaded) => loaded,
        Err(message) => {
            return SmartLayerPayload {
                analysis_id,
                status: "fallback".to_string(),
                message,
                profile: None,
                protocol: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
            };
        }
    };
    let (profile_name, protocol, timeout_ms) = match plan_smart_layer(&loaded) {
        SmartPlan::Skipped(message) => {
            return SmartLayerPayload {
                analysis_id,
                status: "fallback".to_string(),
                message,
                profile: None,
                protocol: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
            };
        }
        SmartPlan::Run {
            profile_name,
            protocol,
            timeout_ms,
        } => (profile_name, protocol, timeout_ms),
    };

    let request = build_advice_request(bundle, resolved_hero, ranked, picked, enemies);
    let client = match LlmClient::from_config(&loaded.config) {
        Ok(client) => client,
        Err(error) => {
            return SmartLayerPayload {
                analysis_id,
                status: "fallback".to_string(),
                message: error.to_string(),
                profile: Some(profile_name),
                protocol: Some(protocol.as_str().to_string()),
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
            };
        }
    };
    let guard = Duration::from_millis(timeout_ms.saturating_add(500));
    match tokio::time::timeout(guard, client.advise(&request)).await {
        Ok(Ok(mut advice)) => {
            reconcile_advice_pick(&mut advice, ranked, bundle);
            SmartLayerPayload {
                analysis_id,
                status: "ok".to_string(),
                message: "AI 建议已更新".to_string(),
                profile: Some(profile_name),
                protocol: Some(protocol.as_str().to_string()),
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: Some(advice),
            }
        }
        Ok(Err(error)) => {
            tracing::warn!("AI 选卡请求失败，静默降级本地摘要: {error}");
            SmartLayerPayload {
                analysis_id,
                status: "fallback".to_string(),
                message: error.to_string(),
                profile: Some(profile_name),
                protocol: Some(protocol.as_str().to_string()),
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
            }
        }
        Err(_) => SmartLayerPayload {
            analysis_id,
            status: "fallback".to_string(),
            message: format!("AI 响应超时（{timeout_ms}ms），已显示本地大数据推荐"),
            profile: Some(profile_name),
            protocol: Some(protocol.as_str().to_string()),
            elapsed_ms: started.elapsed().as_millis() as u64,
            advice: None,
        },
    }
}

pub fn init_hud_window(app: &AppHandle) {
    if let Some(window) = hud_window(app) {
        configure_hud_window_no_activate(&window);
        // 与 show/hide 保持一致走原生 ShowWindow，避免 Tauri 内部可见状态不同步导致空 HUD 残留显示。
        hide_hud_window(&window);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use hexhelper_capture::{load_image, OnnxOcrEngine};
    use hexhelper_core::{load_bundle, AugmentInfo, BundleMeta, HeroInfo};
    use hexhelper_lol_api::FixtureGameStateSource;

    use super::*;

    #[test]
    fn computes_exact_height_based_hud_geometry_for_all_resolutions() {
        let make = |w, h| ClientArea {
            screen_x: 0,
            screen_y: 0,
            width: w,
            height: h,
            window_x: 0,
            window_y: 0,
            window_width: w,
            window_height: h,
        };
        // 1080p 标准屏（Y=70..184，距游戏三卡顶边 195px 稳留 11px 净空）
        let (w, h, x, y, s) = compute_hud_geometry(&make(1920, 1080), 1.0);
        assert_eq!((w, h, x, y), (1080, 114, 420, 70));
        assert!((s - 1.0).abs() < 1e-6);
        // 2K 标准屏
        let (w, h, x, y, _) = compute_hud_geometry(&make(2560, 1440), 1.25);
        assert_eq!((w, h, x, y), (1440, 152, 560, 93));
        // 2K 21:9 带鱼屏
        let (w, h, x, y, _) = compute_hud_geometry(&make(3440, 1440), 1.0);
        assert_eq!((w, h, x, y), (1440, 152, 1000, 93));
        // 4K 标准屏
        let (w, h, x, y, s) = compute_hud_geometry(&make(3840, 2160), 1.5);
        assert_eq!((w, h, x, y), (2160, 228, 840, 140));
        assert!((s - (2160.0 / 1.5 / 1080.0)).abs() < 1e-6);
    }

    #[test]
    fn widens_hud_width_for_four_card_pitch() {
        let area = ClientArea {
            screen_x: 0,
            screen_y: 0,
            width: 1920,
            height: 1080,
            window_x: 0,
            window_y: 0,
            window_width: 1920,
            window_height: 1080,
        };
        let rects: Vec<PixelRect> = (0..4)
            .map(|index| PixelRect {
                x: 276 + index * 384,
                y: 400,
                width: 216,
                height: 54,
            })
            .collect();
        assert!((hud_base_width_for_cards(&area, &rects) - 1544.0).abs() < 1e-6);
        assert!((hud_base_width_for_cards(&area, &rects[..3]) - HUD_BASE_WIDTH).abs() < 1e-6);
        let (phys_w, phys_h, x, y, css_scale) =
            compute_hud_geometry_with_base_width(&area, 1.0, 1544.0, None);
        assert_eq!((phys_w, phys_h, x, y), (1544, 114, 188, 70));
        assert!((css_scale - 1.0).abs() < 1e-6);
        let centered = compute_hud_geometry_above_cards(&area, 1.0, &rects);
        assert_eq!((centered.0, centered.1, centered.2, centered.3), (1544, 114, 188, 70));

        // 卡片组整体右移 120px：HUD 中心跟随卡片组中心而不是客户区中心。
        let shifted: Vec<PixelRect> = (0..4)
            .map(|index| PixelRect {
                x: 396 + index * 384,
                y: 400,
                width: 216,
                height: 54,
            })
            .collect();
        let off_center = compute_hud_geometry_above_cards(&area, 1.0, &shifted);
        assert_eq!((off_center.0, off_center.1, off_center.2, off_center.3), (1544, 114, 308, 70));

        // 卡片组靠近右边界时 HUD 水平位置被 clamp 在客户区内。
        let right_shifted: Vec<PixelRect> = (0..4)
            .map(|index| PixelRect {
                x: 552 + index * 384,
                y: 400,
                width: 216,
                height: 54,
            })
            .collect();
        let clamped = compute_hud_geometry_above_cards(&area, 1.0, &right_shifted);
        assert_eq!((clamped.0, clamped.1, clamped.2, clamped.3), (1544, 114, 376, 70));
    }

    #[test]
    fn manual_hidden_blocks_auto_show_and_toggle_updates_state() {
        use std::sync::atomic::AtomicBool;

        let flag = AtomicBool::new(false);
        assert!(apply_hud_toggle_state(&flag, false));
        assert!(!flag.load(Ordering::SeqCst));
        assert!(!apply_hud_toggle_state(&flag, true));
        assert!(flag.load(Ordering::SeqCst));

        assert!(should_show_hud(false, false, false, true));
        assert!(should_show_hud(true, false, true, true));
        assert!(!should_show_hud(false, false, true, true));
        assert!(!should_show_hud(true, false, true, false));
        assert!(!should_show_hud(false, false, false, false));
    }

    #[test]
    fn scales_main_console_by_monitor_logical_height() {
        // 1080p 100% 为基准，低于 1080p 逻辑高度不再缩小
        assert!((compute_main_scale(1080, 1.0) - 1.0).abs() < 1e-6);
        assert!((compute_main_scale(1920, 2.0) - 1.0).abs() < 1e-6);
        assert!((compute_main_scale(768, 1.0) - MAIN_MIN_SCALE).abs() < 1e-6);
        // 2K 100% 与 2K 125% 都按逻辑高度计算
        assert!((compute_main_scale(1440, 1.0) - (1440.0 / 1080.0)).abs() < 1e-6);
        assert!((compute_main_scale(1440, 1.25) - (1152.0 / 1080.0)).abs() < 1e-6);
        // 4K 150% 的逻辑高度等同 2K
        assert!((compute_main_scale(2160, 1.5) - (1440.0 / 1080.0)).abs() < 1e-6);
        // 超高分屏夹到上限
        assert!((compute_main_scale(4320, 1.0) - MAIN_MAX_SCALE).abs() < 1e-6);
    }

    #[test]
    fn partial_match_merges_missing_slot_only_when_previous_cards_overlap() {
        let mut augments = BTreeMap::new();
        for (id, name) in [
            ("1388", "无限循环往复"),
            ("1030", "尤里卡"),
            ("1048", "珠光护手"),
            ("1069", "小丑学院"),
        ] {
            augments.insert(
                id.to_string(),
                AugmentInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    rarity: "prismatic".to_string(),
                    description: String::new(),
                    icon_path: String::new(),
                },
            );
        }
        let mut heroes = BTreeMap::new();
        heroes.insert(
            "99".to_string(),
            HeroInfo {
                id: "99".to_string(),
                name: "拉克丝".to_string(),
                title: String::new(),
                games: 100,
                wins: 50,
                win_rate: 0.5,
                pick_rate: 0.0,
                rank: 1,
                low_sample: false,
                core_builds: Vec::new(),
            },
        );
        let bundle = KnowledgeBundle {
            meta: BundleMeta {
                patch: "test".to_string(),
                seq: 1,
                snapshot_at: None,
                source_path: "test".to_string(),
                hero_count: 1,
                augment_count: augments.len(),
                described_augment_count: 0,
            },
            heroes,
            items: BTreeMap::new(),
            item_icons: BTreeMap::new(),
            augments,
            hero_augments: BTreeMap::new(),
            top_hero_augments: BTreeMap::new(),
        };
        let context = LiveMatchContext {
            source: "test".to_string(),
            phase: "InProgress".to_string(),
            game_mode: "KIWI".to_string(),
            game_time_secs: 0,
            level: 11,
            is_dead: false,
            hero: Some("拉克丝".to_string()),
            enemies: Vec::new(),
            picked_augments: Vec::new(),
        };
        let matched = vec![
            MatchedSlot {
                slot: 0,
                raw_text: "无限循环往复".to_string(),
                ocr_confidence: 0.99,
                resolved: resolve_augment(&bundle, "无限循环往复"),
            },
            MatchedSlot {
                slot: 1,
                raw_text: "口口口".to_string(),
                ocr_confidence: 0.2,
                resolved: None,
            },
            MatchedSlot {
                slot: 2,
                raw_text: "珠光护手".to_string(),
                ocr_confidence: 0.98,
                resolved: resolve_augment(&bundle, "珠光护手"),
            },
        ];
        let rects = vec![
            PixelRect { x: 0, y: 0, width: 10, height: 10 },
            PixelRect { x: 20, y: 0, width: 10, height: 10 },
            PixelRect { x: 40, y: 0, width: 10, height: 10 },
        ];
        let fallback = vec![
            Some("无限循环往复".to_string()),
            Some("尤里卡".to_string()),
            Some("珠光护手".to_string()),
        ];
        let merged =
            prepare_frame_from_matched(&bundle, &matched, rects.clone(), &context, Some(&fallback))
                .expect("merged frame");
        assert_eq!(merged.ocr_slots[1].matched_name.as_deref(), Some("尤里卡"));
        assert_eq!(merged.ranked.len(), 3);

        let not_merged = prepare_frame_from_matched(&bundle, &matched, rects.clone(), &context, None)
            .expect("partial frame");
        assert_eq!(not_merged.ocr_slots[1].matched_name, None);

        let unrelated = vec![
            Some("其它一".to_string()),
            Some("其它二".to_string()),
            Some("其它三".to_string()),
        ];
        let not_merged_unrelated =
            prepare_frame_from_matched(&bundle, &matched, rects.clone(), &context, Some(&unrelated))
                .expect("unrelated frame");
        assert_eq!(not_merged_unrelated.ocr_slots[1].matched_name, None);

        // 同名卡片但位置不一致：逐位置校验失败，不能回填中间缺失槽。
        let swapped = vec![
            Some("珠光护手".to_string()),
            Some("尤里卡".to_string()),
            Some("无限循环往复".to_string()),
        ];
        let not_merged_swapped =
            prepare_frame_from_matched(&bundle, &matched, rects.clone(), &context, Some(&swapped))
                .expect("swapped frame");
        assert_eq!(not_merged_swapped.ocr_slots[1].matched_name, None);

        let four_matched = vec![
            MatchedSlot {
                slot: 0,
                raw_text: "无限循环往复".to_string(),
                ocr_confidence: 0.99,
                resolved: resolve_augment(&bundle, "无限循环往复"),
            },
            MatchedSlot {
                slot: 1,
                raw_text: "珠光护手".to_string(),
                ocr_confidence: 0.98,
                resolved: resolve_augment(&bundle, "珠光护手"),
            },
            MatchedSlot {
                slot: 2,
                raw_text: "口口口".to_string(),
                ocr_confidence: 0.2,
                resolved: None,
            },
            MatchedSlot {
                slot: 3,
                raw_text: "小丑学院".to_string(),
                ocr_confidence: 0.97,
                resolved: resolve_augment(&bundle, "小丑学院"),
            },
        ];
        let four_rects = vec![
            PixelRect { x: 0, y: 0, width: 10, height: 10 },
            PixelRect { x: 20, y: 0, width: 10, height: 10 },
            PixelRect { x: 40, y: 0, width: 10, height: 10 },
            PixelRect { x: 60, y: 0, width: 10, height: 10 },
        ];
        let four_fallback = vec![
            Some("无限循环往复".to_string()),
            Some("珠光护手".to_string()),
            Some("尤里卡".to_string()),
            Some("小丑学院".to_string()),
        ];
        let four_merged = prepare_frame_from_matched(
            &bundle,
            &four_matched,
            four_rects,
            &context,
            Some(&four_fallback),
        )
        .expect("merged four-slot frame");
        assert_eq!(four_merged.ocr_slots[2].matched_name.as_deref(), Some("尤里卡"));
        assert_eq!(four_merged.ranked.len(), 4);

        let four_swapped_fallback = vec![
            Some("小丑学院".to_string()),
            Some("珠光护手".to_string()),
            Some("尤里卡".to_string()),
            Some("无限循环往复".to_string()),
        ];
        let four_swapped_rects = vec![
            PixelRect { x: 0, y: 0, width: 10, height: 10 },
            PixelRect { x: 20, y: 0, width: 10, height: 10 },
            PixelRect { x: 40, y: 0, width: 10, height: 10 },
            PixelRect { x: 60, y: 0, width: 10, height: 10 },
        ];
        let four_swapped = prepare_frame_from_matched(
            &bundle,
            &four_matched,
            four_swapped_rects,
            &context,
            Some(&four_swapped_fallback),
        )
        .expect("swapped four frame");
        assert_eq!(four_swapped.ocr_slots[2].matched_name, None);
    }

    fn candidate_score(id: &str, name: &str) -> CandidateScore {
        CandidateScore {
            query: name.to_string(),
            augment_id: id.to_string(),
            augment_name: name.to_string(),
            rarity: "prismatic".to_string(),
            description: String::new(),
            icon_path: String::new(),
            match_score: 1.0,
            all_games: 100,
            all_wins: 50,
            all_win_rate: 0.5,
            all_wilson: 0.49,
            top_games: 0,
            top_wins: 0,
            top_win_rate: 0.0,
            top_wilson: 0.0,
            tags: Vec::new(),
        }
    }

    fn advice_response(pick: &str) -> hexhelper_core::AdviceResponse {
        hexhelper_core::AdviceResponse {
            pick: pick.to_string(),
            should_reroll: false,
            synergy: "联动".to_string(),
            counter_note: "阵容".to_string(),
            build_shift: "出装".to_string(),
            confidence: "高".to_string(),
        }
    }

    fn bundle_with_augments(names: &[(&str, &str)]) -> KnowledgeBundle {
        let mut augments = BTreeMap::new();
        for &(id, name) in names {
            augments.insert(
                id.to_string(),
                AugmentInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    rarity: "prismatic".to_string(),
                    description: String::new(),
                    icon_path: String::new(),
                },
            );
        }
        KnowledgeBundle {
            meta: BundleMeta {
                patch: "test".to_string(),
                seq: 1,
                snapshot_at: None,
                source_path: "test".to_string(),
                hero_count: 0,
                augment_count: augments.len(),
                described_augment_count: 0,
            },
            heroes: BTreeMap::new(),
            items: BTreeMap::new(),
            item_icons: BTreeMap::new(),
            augments,
            hero_augments: BTreeMap::new(),
            top_hero_augments: BTreeMap::new(),
        }
    }

    #[test]
    fn reconciles_advice_pick_against_ranked_candidates() {
        let bundle = bundle_with_augments(&[
            ("1388", "无限循环往复"),
            ("1068", "循环往复"),
            ("1048", "珠光护手"),
            ("2001", "甲乙丙丁"),
            ("2002", "甲乙丙戊"),
        ]);
        let ranked = vec![
            candidate_score("1388", "无限循环往复"),
            candidate_score("1068", "循环往复"),
            candidate_score("1048", "珠光护手"),
        ];

        let mut exact = advice_response(" 循环往复！ ");
        reconcile_advice_pick(&mut exact, &ranked, &bundle);
        assert_eq!(exact.pick, "循环往复");
        assert_eq!(exact.synergy, "联动");
        assert_eq!(exact.counter_note, "阵容");
        assert_eq!(exact.build_shift, "出装");

        let mut resolved = advice_response("无限循坏往");
        reconcile_advice_pick(&mut resolved, &ranked, &bundle);
        assert_eq!(resolved.pick, "无限循环往复");

        let mut unknown = advice_response("完全不存在的卡");
        reconcile_advice_pick(&mut unknown, &ranked, &bundle);
        assert_eq!(unknown.pick, "无限循环往复");
        assert_eq!(unknown.confidence, "高");

        let ambiguous_ranked = vec![
            candidate_score("2001", "甲乙丙丁"),
            candidate_score("2002", "甲乙丙戊"),
        ];
        let mut ambiguous = advice_response("甲乙丙");
        reconcile_advice_pick(&mut ambiguous, &ambiguous_ranked, &bundle);
        assert_eq!(ambiguous.pick, "甲乙丙丁");
        assert_eq!(ambiguous.counter_note, "阵容");
    }

    #[test]
    fn offline_auto_pipeline_recognizes_both_fixtures_and_builds_local_summary() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cache_path = root.join("data/cache/knowledge_bundle.json");
        let model_path = root.join("data/models/ocr").join(OCR_MODEL_FILE);
        let dict_path = root.join("data/models/ocr").join(OCR_DICT_FILE);
        if !cache_path.is_file() || !model_path.is_file() || !dict_path.is_file() {
            return;
        }
        let bundle = load_bundle(&cache_path).expect("load cached bundle");
        let engine = OnnxOcrEngine::from_paths(&model_path, &dict_path).expect("load OCR engine");
        let fixture = FixtureGameStateSource::new(root.join("fixtures/allgamedata_sample.json"));
        let context = fixture.load_sync().expect("load fixture game state");
        // 首次快路径会落盘布局，测试使用临时目录避免污染仓库 data/。
        let layout_dir = std::env::temp_dir().join(format!(
            "hexhelper-overlay-auto-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&layout_dir);

        for file_name in ["sample_1080p.png", "sample_3440x1440.png"] {
            let image = load_image(&root.join("fixtures").join(file_name)).expect("load fixture image");
            let prepared =
                prepare_frame_auto(&bundle, &engine, None, &image, &layout_dir, &context, None)
                    .expect("prepare auto");
            assert_eq!(prepared.hero.name, "拉克丝");
            assert_eq!(prepared.ranked.len(), 3);
            let summary = build_local_summary(
                &prepared.hero.name,
                prepared.hero.win_rate,
                &prepared.hero.core_builds,
                &prepared.ranked,
            )
            .expect("local fallback summary");
            assert!(!summary.headline.is_empty());
            assert!(!summary.detail.is_empty());
        }
        let _ = std::fs::remove_dir_all(&layout_dir);
    }
}
