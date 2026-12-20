use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hexhelper_capture::{
    client_area_from_hwnd, ensure_ocr_assets, find_lol_window, is_lol_foreground,
    match_slots_to_bundle, ocr_assets_status, recognize_auto, ClientArea, MatchedSlot,
    OnnxOcrDetEngine, OnnxOcrEngine, PixelRect, RecognizedSlot, OCR_DET_MODEL_FILE, OCR_DICT_FILE,
    OCR_MODEL_FILE,
};
use hexhelper_core::{
    build_advice_request, build_local_summary, fetch_latest_meta, fetch_tencent_cache,
    name_similarity, normalize_name, rank_candidates, resolve_augment, resolve_hero,
    resolve_tencent_item_name, save_tencent_cache_atomic, sync_and_save, CandidateScore,
    ItemDataSource, ItemHudMode, KnowledgeBundle, LlmAdvisor, LlmClient, ResolvedHero, SyncSource,
    TencentHeroItems, TencentItemCache, ITEM_LOW_SAMPLE_GAMES, ITEM_RANKING_VERSION,
    TENCENT_CACHE_SCHEMA_VERSION,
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
    plan_smart_layer, AppNoticePayload, FastHeroView, FastLayerPayload, ItemComparisonView,
    ItemHudCoreRow, ItemHudPayload, ItemHudTopItem, OcrSlotView, SmartLayerPayload, SmartPlan,
    WatcherStatusPayload,
};
use crate::portable::{load_config, pick_config_read_path};
use crate::state::AppState;
use crate::win32_ext::{
    configure_hud_window_no_activate, hide_hud_window, is_hud_window_visible, show_hud_no_activate,
};

pub const HUD_BASE_WIDTH: f64 = 1080.0;
/// 窗口最大高度：面板最小 114，AI 底栏 2–3 行时面板贴底向上扩展至最多 148。
pub const HUD_BASE_HEIGHT: f64 = 148.0;
/// 1080p 基准顶边 36，窗口底边保持 184，底栏换行时整块卡片向上移动而不遮挡卡牌。
pub const HUD_BASE_TOP_Y: f64 = 36.0;
pub const ITEM_HUD_FULL_BASE_WIDTH: f64 = 400.0;
pub const ITEM_HUD_FULL_BASE_HEIGHT: f64 = 560.0;
pub const ITEM_HUD_COMPACT_BASE_WIDTH: f64 = 380.0;
pub const ITEM_HUD_COMPACT_BASE_HEIGHT: f64 = 440.0;
const ITEM_HUD_TOP_MARGIN_RATIO: f64 = 0.18;
/// 本地腾讯缓存仍新鲜时跳过自动全量抓取，避免短时间内反复重启/重试触发腾讯接口 WAF。
const TENCENT_CACHE_FRESH_SECS: u64 = 3600;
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
    pub tencent_ready: bool,
    pub tencent_date: Option<String>,
    pub tencent_hero_count: usize,
    pub tencent_error: Option<String>,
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
    let tencent_cache = state.current_tencent_cache();
    let (tencent_ready, tencent_date, tencent_hero_count) = match tencent_cache.as_ref() {
        Some(cache) => (
            !cache.heroes.is_empty(),
            (!cache.data_date.trim().is_empty()).then(|| cache.data_date.clone()),
            cache.heroes.len(),
        ),
        None => (false, None, 0),
    };
    let tencent_error = state.tencent_error.lock().unwrap().clone();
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
        tencent_ready,
        tencent_date,
        tencent_hero_count,
        tencent_error,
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

/// 严格按游戏客户区高度 H 为基准等比缩放定位（1080p 基准：窗口 1080×148，顶边 36、底边 184）：
///   s = clientH / 1080
///   hudW = round(base_width * s)（水平居中；四选一时 base_width 按卡片节距加宽）
///   hudH = round(148 * s)
///   hudY = clientY + round(36 * s)（面板贴底渲染：单行底栏时面板高 114、顶边仍是 70；多行时向上扩展）
/// 返回前端 base_width×148 画板所需的 CSS transform scale 系数。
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
pub fn position_hud_above_cards(
    app: &AppHandle,
    client_area: &ClientArea,
    rects: &[PixelRect],
) -> f64 {
    let Some(window) = hud_window(app) else {
        return 1.0;
    };
    let state = app.state::<AppState>().inner().clone();
    state.preview_seq.fetch_add(1, Ordering::SeqCst);
    let dpi = window.scale_factor().unwrap_or(1.0);
    let (phys_w, phys_h, x, y, css_scale) =
        compute_hud_geometry_above_cards(client_area, dpi, rects);
    apply_hud_geometry(&window, phys_w, phys_h, x, y, true);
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
    apply_hud_geometry(&window, phys_w, phys_h, x, y, true);
    css_scale
}

pub fn item_hud_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("item-hud")
}

pub fn init_item_hud_window(app: &AppHandle) {
    if let Some(window) = item_hud_window(app) {
        configure_hud_window_no_activate(&window);
        hide_hud_window(&window);
    }
}

/// 装备 HUD 几何：完整版基准 400×560、紧凑版基准 380×440，按客户区高度缩放并贴右上方，避开左侧商店。
pub fn compute_item_hud_geometry(
    client_area: &ClientArea,
    dpi_scale: f64,
    mode: ItemHudMode,
) -> (u32, u32, i32, i32, f64) {
    let (base_width, base_height) = match mode {
        ItemHudMode::Full => (ITEM_HUD_FULL_BASE_WIDTH, ITEM_HUD_FULL_BASE_HEIGHT),
        ItemHudMode::Compact => (ITEM_HUD_COMPACT_BASE_WIDTH, ITEM_HUD_COMPACT_BASE_HEIGHT),
    };
    let s = (client_area.height as f64 / 1080.0).max(0.45);
    let raw_w = base_width * s;
    let max_w = (client_area.width as f64 - 16.0).max(base_width * 0.45);
    let effective_s = if raw_w > max_w {
        max_w / base_width
    } else {
        s
    };
    let phys_w = (base_width * effective_s).round() as u32;
    let phys_h = (base_height * effective_s).round() as u32;
    let top_margin = (client_area.height as f64 * ITEM_HUD_TOP_MARGIN_RATIO).round() as i32;
    let max_x = client_area.screen_x + (client_area.width as i32 - phys_w as i32).max(0);
    // 窗口直接贴齐客户区右边缘；画板自带 12px 透明安全边距，视觉上保留呼吸空间。
    let x = (client_area.screen_x + client_area.width as i32 - phys_w as i32)
        .clamp(client_area.screen_x, max_x);
    let max_y = client_area.screen_y + (client_area.height as i32 - phys_h as i32).max(0);
    let y = (client_area.screen_y + top_margin).clamp(client_area.screen_y, max_y);
    let safe_dpi = if dpi_scale.is_finite() && dpi_scale > 0.1 {
        dpi_scale
    } else {
        1.0
    };
    let css_scale = (phys_w as f64 / safe_dpi) / base_width;
    (phys_w, phys_h, x, y, css_scale)
}

fn apply_item_hud_geometry(
    app: &AppHandle,
    client_area: &ClientArea,
    allow_show: bool,
    mode: ItemHudMode,
) -> f64 {
    let Some(window) = item_hud_window(app) else {
        return 1.0;
    };
    let dpi = window.scale_factor().unwrap_or(1.0);
    let (phys_w, phys_h, x, y, css_scale) = compute_item_hud_geometry(client_area, dpi, mode);
    apply_hud_geometry(&window, phys_w, phys_h, x, y, allow_show);
    css_scale
}

pub fn position_item_hud(app: &AppHandle, client_area: &ClientArea) -> f64 {
    let state = app.state::<AppState>().inner().clone();
    let mode = *state.item_hud_mode.lock().unwrap();
    apply_item_hud_geometry(app, client_area, true, mode)
}

fn fallback_item_hud_area(window: &WebviewWindow) -> Option<ClientArea> {
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())?;
    Some(ClientArea {
        screen_x: monitor.position().x,
        screen_y: monitor.position().y,
        width: monitor.size().width,
        height: monitor.size().height,
        window_x: monitor.position().x,
        window_y: monitor.position().y,
        window_width: monitor.size().width,
        window_height: monitor.size().height,
    })
}

fn current_item_hud_area(app: &AppHandle) -> Option<ClientArea> {
    if is_lol_foreground() {
        if let Ok(area) = find_lol_window().and_then(|hwnd| client_area_from_hwnd(hwnd)) {
            return Some(area);
        }
    }
    item_hud_window(app).and_then(|window| fallback_item_hud_area(&window))
}

pub fn item_source_key(source: ItemDataSource) -> &'static str {
    match source {
        ItemDataSource::Aramhex => "aramhex",
        ItemDataSource::Tencent => "tencent",
    }
}

pub fn item_hud_mode_key(mode: ItemHudMode) -> &'static str {
    match mode {
        ItemHudMode::Full => "full",
        ItemHudMode::Compact => "compact",
    }
}

/// 从 snapshot_at（如 2026-12-18T01:00:00+08:00）提取 YYYY-MM-DD，无法识别返回空串。
fn snapshot_date(snapshot_at: Option<&str>) -> String {
    let raw = snapshot_at.unwrap_or("").trim();
    let date = raw.split(['T', ' ']).next().unwrap_or("");
    let bytes = date.as_bytes();
    if bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..].iter().all(u8::is_ascii_digit)
    {
        date.to_string()
    } else {
        String::new()
    }
}

pub fn build_item_hud_payload_for_source(
    bundle: &KnowledgeBundle,
    tencent_cache: Option<&TencentItemCache>,
    hero_query: &str,
    source: ItemDataSource,
    mode: ItemHudMode,
) -> Option<ItemHudPayload> {
    let hero_query = hero_query.trim();
    if hero_query.is_empty() {
        return None;
    }
    let resolved = resolve_hero(bundle, hero_query)?;
    let hero_info = bundle.heroes.get(&resolved.id);
    let hero_name = hero_info
        .map(|hero| {
            if hero.title.trim().is_empty() {
                hero.name.clone()
            } else {
                format!("{} · {}", hero.title.trim(), hero.name)
            }
        })
        .unwrap_or_else(|| resolved.name.clone());

    match source {
        ItemDataSource::Aramhex => {
            let source_label = "aramhex-data".to_string();
            let band_label = "前5%".to_string();
            let data_date = snapshot_date(bundle.meta.snapshot_at.as_deref());
            if bundle.hero_top_items.is_empty() {
                return Some(ItemHudPayload {
                    hero_name,
                    source,
                    source_label,
                    band_label,
                    data_date,
                    mode,
                    tag: "同步中".to_string(),
                    syncing: true,
                    cores: Vec::new(),
                    top10: Vec::new(),
                });
            }
            let cores = hero_info
                .map(|hero| {
                    hero.core_builds
                        .iter()
                        .filter_map(|build| {
                            let items: Vec<String> = build
                                .items
                                .iter()
                                .map(|id| {
                                    bundle
                                        .items
                                        .get(id)
                                        .cloned()
                                        .unwrap_or_else(|| id.clone())
                                })
                                .collect();
                            if items.is_empty() {
                                return None;
                            }
                            let win_rate = if build.win > 0.0 {
                                build.win
                            } else if build.games > 0 {
                                build.wins as f64 / build.games as f64
                            } else {
                                0.0
                            };
                            Some(ItemHudCoreRow {
                                rank: 0,
                                items,
                                win_rate,
                                games: Some(build.games),
                                pick_rate: (build.pick > 0.0).then_some(build.pick),
                                low_sample: build.games < ITEM_LOW_SAMPLE_GAMES,
                                low_share: false,
                            })
                        })
                        .take(3)
                        .enumerate()
                        .map(|(index, mut row)| {
                            row.rank = index + 1;
                            row
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let top10 = bundle
                .hero_top_items
                .get(&resolved.id)
                .into_iter()
                .flatten()
                .filter_map(|stat| {
                    let name = bundle.items.get(&stat.item_id)?.clone();
                    Some(ItemHudTopItem {
                        rank: 0,
                        item_id: stat.item_id.clone(),
                        name,
                        win_rate: stat.win_rate,
                        games: Some(stat.games),
                        pick_rate: None,
                        low_sample: stat.low_sample,
                        low_share: false,
                    })
                })
                .take(10)
                .enumerate()
                .map(|(index, mut item)| {
                    item.rank = index + 1;
                    item
                })
                .collect();
            Some(ItemHudPayload {
                hero_name,
                source,
                source_label,
                band_label,
                data_date,
                mode,
                tag: "核心推荐".to_string(),
                syncing: false,
                cores,
                top10,
            })
        }
        ItemDataSource::Tencent => {
            let source_label = "腾讯国服".to_string();
            let band_label = "全分段".to_string();
            let Some(hero_data) =
                tencent_cache.and_then(|cache| cache.heroes.get(&resolved.id))
            else {
                let data_date = tencent_cache
                    .map(|cache| cache.data_date.clone())
                    .unwrap_or_default();
                return Some(ItemHudPayload {
                    hero_name,
                    source,
                    source_label,
                    band_label,
                    data_date,
                    mode,
                    tag: "同步中".to_string(),
                    syncing: true,
                    cores: Vec::new(),
                    top10: Vec::new(),
                });
            };
            let data_date = if hero_data.data_date.trim().is_empty() {
                tencent_cache
                    .map(|cache| cache.data_date.clone())
                    .unwrap_or_default()
            } else {
                hero_data.data_date.clone()
            };
            let cores = hero_data
                .cores
                .iter()
                .take(5)
                .enumerate()
                .map(|(index, route)| ItemHudCoreRow {
                    rank: index + 1,
                    items: route
                        .items
                        .iter()
                        .map(|id| resolve_tencent_item_name(id, &bundle.items))
                        .collect(),
                    win_rate: route.win_rate,
                    games: None,
                    pick_rate: Some(route.show_rate),
                    low_sample: false,
                    low_share: route.low_share,
                })
                .collect();
            let top10 = hero_data
                .top_items
                .iter()
                .take(10)
                .enumerate()
                .map(|(index, stat)| ItemHudTopItem {
                    rank: index + 1,
                    item_id: stat.item_id.clone(),
                    name: resolve_tencent_item_name(&stat.item_id, &bundle.items),
                    win_rate: stat.win_rate,
                    games: None,
                    pick_rate: Some(stat.show_rate),
                    low_sample: false,
                    low_share: stat.low_share,
                })
                .collect();
            Some(ItemHudPayload {
                hero_name,
                source,
                source_label,
                band_label,
                data_date,
                mode,
                tag: "核心推荐".to_string(),
                syncing: false,
                cores,
                top10,
            })
        }
    }
}

pub fn build_item_hud_payload(
    state: &AppState,
    bundle: &KnowledgeBundle,
    context: &LiveMatchContext,
) -> Option<ItemHudPayload> {
    let hero_query = context.hero.as_deref()?.trim();
    if hero_query.is_empty() {
        return None;
    }
    let source = *state.item_source.lock().unwrap();
    let mode = *state.item_hud_mode.lock().unwrap();
    let cache = state.current_tencent_cache();
    build_item_hud_payload_for_source(bundle, cache.as_deref(), hero_query, source, mode)
}

pub fn build_item_comparison_view(
    bundle: Option<&KnowledgeBundle>,
    tencent_cache: Option<&TencentItemCache>,
    hero_query: Option<&str>,
) -> ItemComparisonView {
    let (Some(bundle), Some(hero_query)) = (
        bundle,
        hero_query.map(str::trim).filter(|query| !query.is_empty()),
    ) else {
        return ItemComparisonView {
            hero_name: None,
            aramhex: None,
            tencent: None,
        };
    };
    let aramhex = build_item_hud_payload_for_source(
        bundle,
        None,
        hero_query,
        ItemDataSource::Aramhex,
        ItemHudMode::Full,
    );
    let tencent = build_item_hud_payload_for_source(
        bundle,
        tencent_cache,
        hero_query,
        ItemDataSource::Tencent,
        ItemHudMode::Full,
    );
    let hero_name = aramhex
        .as_ref()
        .or(tencent.as_ref())
        .map(|payload| payload.hero_name.clone());
    ItemComparisonView {
        hero_name,
        aramhex,
        tencent,
    }
}

pub fn build_item_comparison(state: &AppState) -> ItemComparisonView {
    let bundle = state.current_bundle();
    let cache = state.current_tencent_cache();
    let hero = state.last_hero.lock().unwrap().clone();
    build_item_comparison_view(bundle.as_deref(), cache.as_deref(), hero.as_deref())
}

pub fn item_hud_icon_names(payload: &ItemHudPayload) -> Vec<String> {
    let mut names = Vec::new();
    for row in &payload.cores {
        for item in &row.items {
            if !names.contains(item) {
                names.push(item.clone());
            }
        }
    }
    for item in &payload.top10 {
        if !names.contains(&item.name) {
            names.push(item.name.clone());
        }
    }
    names
}

/// 收集知识库里所有英雄核心路线与单件 Top 装备名称，供启动后后台预热图标缓存。
pub fn bundle_item_icon_names(bundle: &KnowledgeBundle) -> Vec<String> {
    let mut names = Vec::new();
    let mut push = |name: &str| {
        if !name.trim().is_empty() && !names.iter().any(|existing| existing == name) {
            names.push(name.to_string());
        }
    };
    for hero in bundle.heroes.values() {
        for build in &hero.core_builds {
            for item_id in &build.items {
                if let Some(name) = bundle.items.get(item_id) {
                    push(name);
                }
            }
        }
    }
    for stats in bundle.hero_top_items.values() {
        for stat in stats {
            if let Some(name) = bundle.items.get(&stat.item_id) {
                push(name);
            }
        }
    }
    names
}

fn cancel_item_hud_preview(state: &AppState) {
    state.item_hud_preview_active.store(false, Ordering::SeqCst);
    state.item_hud_preview_seq.fetch_add(1, Ordering::SeqCst);
}

/// 发布真实装备数据；成功构建并显示返回 true，预览会被取消。
pub fn publish_item_hud(
    app: &AppHandle,
    state: &AppState,
    bundle: &KnowledgeBundle,
    context: &LiveMatchContext,
    client_area: &ClientArea,
) -> bool {
    let Some(payload) = build_item_hud_payload(state, bundle, context) else {
        return false;
    };
    cancel_item_hud_preview(state);
    let _ = app.emit("item-hud-data", payload);
    position_item_hud(app, client_area);
    true
}

pub fn hide_item_hud_immediate(app: &AppHandle) {
    if let Some(window) = item_hud_window(app) {
        hide_hud_window(&window);
    }
}

pub fn hide_item_hud(app: &AppHandle) {
    cancel_item_hud_preview(app.state::<AppState>().inner());
    let _ = app.emit("item-hud-hide", ());
    hide_item_hud_immediate(app);
}

pub fn clear_item_hud(app: &AppHandle) {
    cancel_item_hud_preview(app.state::<AppState>().inner());
    let _ = app.emit("item-hud-clear", ());
    hide_item_hud_immediate(app);
}

pub fn preview_item_hud_payload(source: ItemDataSource, mode: ItemHudMode) -> ItemHudPayload {
    let is_tencent = source == ItemDataSource::Tencent;
    let (source_label, band_label) = match source {
        ItemDataSource::Aramhex => ("aramhex-data", "前5%"),
        ItemDataSource::Tencent => ("腾讯国服", "全分段"),
    };
    let names = |items: &[&str]| items.iter().map(|name| (*name).to_string()).collect::<Vec<_>>();
    let cores = if is_tencent {
        vec![
            ItemHudCoreRow {
                rank: 1,
                items: names(&["卢登的回声", "灭世者的死亡之帽", "虚空之杖"]),
                win_rate: 0.552,
                games: None,
                pick_rate: Some(0.184),
                low_sample: false,
                low_share: false,
            },
            ItemHudCoreRow {
                rank: 2,
                items: names(&["莫雷洛秘典", "影焰", "中娅沙漏"]),
                win_rate: 0.541,
                games: None,
                pick_rate: Some(0.096),
                low_sample: false,
                low_share: false,
            },
            ItemHudCoreRow {
                rank: 3,
                items: names(&["黯炎火炬", "兰德里的折磨", "灭世者的死亡之帽"]),
                win_rate: 0.533,
                games: None,
                pick_rate: Some(0.021),
                low_sample: false,
                low_share: false,
            },
            ItemHudCoreRow {
                rank: 4,
                items: names(&["卢登的回声", "影焰", "虚空之杖"]),
                win_rate: 0.521,
                games: None,
                pick_rate: Some(0.008),
                low_sample: false,
                low_share: true,
            },
            ItemHudCoreRow {
                rank: 5,
                items: names(&["莫雷洛秘典", "灭世者的死亡之帽", "中娅沙漏"]),
                win_rate: 0.514,
                games: None,
                pick_rate: Some(0.005),
                low_sample: false,
                low_share: true,
            },
        ]
    } else {
        vec![
            ItemHudCoreRow {
                rank: 1,
                items: names(&["卢登的回声", "灭世者的死亡之帽", "虚空之杖"]),
                win_rate: 0.546,
                games: Some(2057),
                pick_rate: None,
                low_sample: false,
                low_share: false,
            },
            ItemHudCoreRow {
                rank: 2,
                items: names(&["莫雷洛秘典", "影焰", "中娅沙漏"]),
                win_rate: 0.539,
                games: Some(1420),
                pick_rate: None,
                low_sample: false,
                low_share: false,
            },
            ItemHudCoreRow {
                rank: 3,
                items: names(&["黯炎火炬", "兰德里的折磨", "灭世者的死亡之帽"]),
                win_rate: 0.528,
                games: Some(980),
                pick_rate: None,
                low_sample: true,
                low_share: false,
            },
        ]
    };
    let top10 = [
        ("3089", "灭世者的死亡之帽", 0.558, 1842, 0.214, false),
        ("3135", "虚空之杖", 0.549, 1530, 0.186, false),
        ("4645", "影焰", 0.543, 1234, 0.152, false),
        ("6655", "卢登的回声", 0.537, 2410, 0.168, false),
        ("3165", "莫雷洛秘典", 0.541, 890, 0.071, false),
        ("3157", "中娅沙漏", 0.532, 1180, 0.094, false),
        ("4646", "风暴狂涌", 0.536, 640, 0.052, false),
        ("6653", "兰德里的折磨", 0.525, 950, 0.048, false),
        ("4628", "视界专注", 0.529, 412, 0.012, true),
        ("3102", "女妖面纱", 0.518, 528, 0.008, true),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(index, (item_id, name, win_rate, games, show_rate, low_tag))| ItemHudTopItem {
            rank: index + 1,
            item_id: item_id.to_string(),
            name: name.to_string(),
            win_rate,
            games: (!is_tencent).then_some(games),
            pick_rate: is_tencent.then_some(show_rate),
            low_sample: !is_tencent && low_tag,
            low_share: is_tencent && low_tag,
        },
    )
    .collect();

    ItemHudPayload {
        hero_name: "黑暗之女 · 安妮".to_string(),
        source,
        source_label: source_label.to_string(),
        band_label: band_label.to_string(),
        data_date: "预览".to_string(),
        mode,
        tag: "核心推荐".to_string(),
        syncing: false,
        cores,
        top10,
    }
}

pub fn trigger_item_hud_preview(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>().inner().clone();
    let seq = state.item_hud_preview_seq.fetch_add(1, Ordering::SeqCst) + 1;
    state.item_hud_preview_active.store(true, Ordering::SeqCst);
    let source = *state.item_source.lock().unwrap();
    let mode = *state.item_hud_mode.lock().unwrap();
    let payload = preview_item_hud_payload(source, mode);
    let _ = app.emit("item-hud-data", payload);
    if let Some(area) = current_item_hud_area(app) {
        apply_item_hud_geometry(app, &area, true, mode);
    } else if let Some(window) = item_hud_window(app) {
        show_hud_no_activate(&window);
    }
    let _ = app.emit("item-hud-show", ());
    let app_clone = app.clone();
    let state_clone = state.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(3800)).await;
        if state_clone.item_hud_preview_seq.load(Ordering::SeqCst) == seq {
            // 定时结束走 hide_item_hud：幂等取消预览并递增 seq，旧定时器不会再次误伤后续内容。
            hide_item_hud(&app_clone);
        }
    });
    Ok(())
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
    let current_meta = state.current_bundle().map(|b| {
        (
            b.meta.patch.clone(),
            b.meta.seq,
            b.hero_top_items.is_empty(),
            b.meta.item_ranking_version < ITEM_RANKING_VERSION,
        )
    });

    if !force {
        if let Some((cur_patch, cur_seq, missing_top_items, outdated_ranking)) = &current_meta {
            let remote = fetch_latest_meta(&source)
                .await
                .map_err(|error| format!("检查版本失败：{error}"))?;
            if remote.patch == *cur_patch
                && remote.seq == *cur_seq
                && !*missing_top_items
                && !*outdated_ranking
            {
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

pub struct TencentSyncOutcome {
    pub updated: bool,
    pub message: String,
}

fn update_tencent_error(app: &AppHandle, state: &AppState, message: Option<String>) {
    *state.tencent_error.lock().unwrap() = message;
    emit_status_updated(app, state);
}

fn tencent_cache_within_fresh_window(age: Option<Duration>) -> bool {
    age.is_some_and(|age| age.as_secs() < TENCENT_CACHE_FRESH_SECS)
}

fn newer_tencent_data_date(current: &str, candidate: &str) -> String {
    let current = current.trim();
    let candidate = candidate.trim();
    if candidate.is_empty() || (!current.is_empty() && current >= candidate) {
        current.to_string()
    } else {
        candidate.to_string()
    }
}

fn merge_single_tencent_hero(
    mut cache: TencentItemCache,
    hero_id: &str,
    hero: TencentHeroItems,
    data_date: &str,
    fetched_at: &str,
) -> TencentItemCache {
    cache.schema_version = TENCENT_CACHE_SCHEMA_VERSION;
    cache.data_date = newer_tencent_data_date(&cache.data_date, data_date);
    cache.fetched_at = fetched_at.to_string();
    cache.heroes.insert(hero_id.to_string(), hero);
    cache
}

/// 全量同步腾讯国服装备数据：并发抓取全部英雄，失败英雄保留旧缓存。
/// 仅致命失败写入 tencent_error；部分英雄失败只告警并在返回消息中说明。
pub async fn check_and_sync_tencent(
    app: &AppHandle,
    state: &AppState,
    force: bool,
) -> Result<TencentSyncOutcome, String> {
    if state
        .tencent_syncing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(TencentSyncOutcome {
            updated: false,
            message: "腾讯数据正在同步中".to_string(),
        });
    }
    let result = check_and_sync_tencent_inner(app, state, force).await;
    state.tencent_syncing.store(false, Ordering::SeqCst);
    result
}

async fn check_and_sync_tencent_inner(
    app: &AppHandle,
    state: &AppState,
    force: bool,
) -> Result<TencentSyncOutcome, String> {
    let Some(bundle) = state.current_bundle() else {
        let message = "aramhex 大数据尚未就绪，暂不能同步腾讯装备数据".to_string();
        update_tencent_error(app, state, Some(message.clone()));
        return Err(message);
    };
    let hero_ids: Vec<String> = bundle.heroes.keys().cloned().collect();
    let existing = state.current_tencent_cache();
    if !force {
        if let Some(cache) = existing.as_ref().filter(|cache| {
            !cache.heroes.is_empty()
                && hero_ids.iter().all(|hero_id| cache.heroes.contains_key(hero_id))
        }) {
            let modified_age = std::fs::metadata(&state.tencent_cache_path)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok());
            if tencent_cache_within_fresh_window(modified_age) {
                let data_date = cache.data_date.clone();
                let hero_count = cache.heroes.len();
                update_tencent_error(app, state, None);
                tracing::info!(
                    "腾讯国服缓存仍在 {TENCENT_CACHE_FRESH_SECS}s 有效期内（{data_date}，{hero_count} 英雄），跳过自动刷新"
                );
                return Ok(TencentSyncOutcome {
                    updated: false,
                    message: format!("腾讯国服 {data_date}：{hero_count} 英雄缓存仍在有效期内"),
                });
            }
        }
    }
    let (cache, failed) = match fetch_tencent_cache(&hero_ids, existing.as_deref()).await {
        Ok(result) => result,
        Err(error) => {
            let message = format!("更新腾讯装备数据失败（保留现有缓存）：{error}");
            update_tencent_error(app, state, Some(message.clone()));
            return Err(message);
        }
    };
    if !hero_ids.is_empty() && failed.len() >= hero_ids.len() {
        // 全部英雄失败时即使本地有旧缓存也不能当作“已更新”，否则会静默沿用旧数据并推迟到 6 小时后才重试。
        let message = format!(
            "更新腾讯装备数据失败（保留现有缓存）：{} 个英雄全部抓取失败",
            hero_ids.len()
        );
        update_tencent_error(app, state, Some(message.clone()));
        return Err(message);
    }
    if !failed.is_empty() {
        tracing::warn!("腾讯装备全量同步部分失败：{} 个英雄", failed.len());
    }
    let data_date = cache.data_date.clone();
    let hero_count = cache.heroes.len();
    let save_result = {
        let _guard = state.tencent_cache_write_lock.lock().unwrap();
        let saved = save_tencent_cache_atomic(&state.tencent_cache_path, &cache);
        if saved.is_ok() {
            state.install_tencent_cache(cache);
        }
        saved
    };
    if let Err(error) = save_result {
        let message = format!("保存腾讯装备缓存失败：{error}");
        update_tencent_error(app, state, Some(message.clone()));
        return Err(message);
    }
    update_tencent_error(app, state, None);
    let mut message = format!("腾讯国服 {data_date}：{hero_count} 英雄已更新");
    if !failed.is_empty() {
        message.push_str(&format!("（部分英雄同步失败：{} 个）", failed.len()));
    }
    Ok(TencentSyncOutcome {
        updated: true,
        message,
    })
}

/// 单英雄按需补抓腾讯装备数据，供 watcher 发现缓存缺当前英雄时触发。
pub async fn fetch_single_tencent_hero(
    app: &AppHandle,
    state: &AppState,
    hero_id: &str,
) -> Result<(), String> {
    let hero_id = hero_id.trim();
    {
        let mut inflight = state.tencent_hero_inflight.lock().unwrap();
        if !inflight.insert(hero_id.to_string()) {
            return Ok(());
        }
    }
    let result = fetch_single_tencent_hero_inner(app, state, hero_id).await;
    state
        .tencent_hero_inflight
        .lock()
        .unwrap()
        .remove(hero_id);
    result
}

async fn fetch_single_tencent_hero_inner(
    app: &AppHandle,
    state: &AppState,
    hero_id: &str,
) -> Result<(), String> {
    if state.tencent_syncing.load(Ordering::SeqCst) {
        return Ok(());
    }
    let existing = state.current_tencent_cache();
    if existing
        .as_ref()
        .is_some_and(|cache| cache.heroes.contains_key(hero_id))
    {
        return Ok(());
    }
    let hero_ids = [hero_id.to_string()];
    // 不携带旧缓存抓取，成功后持写锁读取最新缓存合并，避免并发单抓互相覆盖。
    let (cache, failed) = match fetch_tencent_cache(&hero_ids, None).await {
        Ok(result) => result,
        Err(error) => {
            let message = format!("抓取腾讯英雄 {hero_id} 装备数据失败：{error}");
            tracing::debug!("{message}");
            return Err(message);
        }
    };
    if failed.iter().any(|failed_id| failed_id.as_str() == hero_id) {
        let message = format!("抓取腾讯英雄 {hero_id} 装备数据失败");
        tracing::debug!("{message}");
        return Err(message);
    }
    let Some(hero) = cache.heroes.get(hero_id).cloned() else {
        let message = format!("抓取腾讯英雄 {hero_id} 装备数据失败：响应缺少该英雄");
        tracing::debug!("{message}");
        return Err(message);
    };
    let data_date = cache.data_date.clone();
    let fetched_at = cache.fetched_at.clone();
    let save_result = {
        let _guard = state.tencent_cache_write_lock.lock().unwrap();
        let latest = state.current_tencent_cache();
        let merged = merge_single_tencent_hero(
            latest.map(|cache| (*cache).clone()).unwrap_or_default(),
            hero_id,
            hero,
            &data_date,
            &fetched_at,
        );
        let saved = save_tencent_cache_atomic(&state.tencent_cache_path, &merged);
        if saved.is_ok() {
            state.install_tencent_cache(merged);
        }
        saved
    };
    if let Err(error) = save_result {
        let message = format!("保存腾讯装备缓存失败：{error}");
        tracing::debug!("{message}");
        return Err(message);
    }
    update_tencent_error(app, state, None);
    Ok(())
}

/// 合并刷新双源数据：aramhex 失败直接返回错误；腾讯失败仅在消息与状态中体现。
pub async fn check_and_sync_all(
    app: &AppHandle,
    state: &AppState,
    force: bool,
) -> Result<SyncCheckResult, String> {
    // aramhex 始终走轻量 latest.json 检查；force 仅用于手动强制刷新腾讯全量缓存。
    let aramhex = check_and_sync_bundle(app, state, false).await?;
    let fallback_patch = aramhex.patch.clone();
    let fallback_seq = aramhex.seq;
    let mut updated = aramhex.updated;
    let mut message = aramhex.message;
    if state.current_bundle().is_some() {
        match check_and_sync_tencent(app, state, force).await {
            Ok(outcome) => {
                updated |= outcome.updated;
                message = format!("{message} · {}", outcome.message);
            }
            Err(error) => {
                message = format!("{message} · {error}");
            }
        }
    }
    let (patch, seq) = state
        .current_bundle()
        .map(|bundle| (bundle.meta.patch.clone(), bundle.meta.seq))
        .unwrap_or((fallback_patch, fallback_seq));
    Ok(SyncCheckResult {
        updated,
        patch,
        seq,
        message,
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
    let local_summary = build_local_summary("拉克丝", 0.490, &candidates);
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
            message: format!("AI 响应超时（{timeout_ms}ms），已显示本地胜率推荐"),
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
    use hexhelper_core::{
        load_bundle, AugmentInfo, BundleMeta, CoreBuild, HeroInfo, HeroItemStat, TencentCoreRoute,
        TencentHeroItems, TencentItemStat, TENCENT_CACHE_SCHEMA_VERSION,
    };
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
        // 1080p 标准屏（窗口 Y=36..184，面板贴底：单行底栏时面板 70..184，多行向上扩展）
        let (w, h, x, y, s) = compute_hud_geometry(&make(1920, 1080), 1.0);
        assert_eq!((w, h, x, y), (1080, 148, 420, 36));
        assert!((s - 1.0).abs() < 1e-6);
        // 2K 标准屏
        let (w, h, x, y, _) = compute_hud_geometry(&make(2560, 1440), 1.25);
        assert_eq!((w, h, x, y), (1440, 197, 560, 48));
        // 2K 21:9 带鱼屏
        let (w, h, x, y, _) = compute_hud_geometry(&make(3440, 1440), 1.0);
        assert_eq!((w, h, x, y), (1440, 197, 1000, 48));
        // 4K 标准屏
        let (w, h, x, y, s) = compute_hud_geometry(&make(3840, 2160), 1.5);
        assert_eq!((w, h, x, y), (2160, 296, 840, 72));
        assert!((s - (2160.0 / 1.5 / 1080.0)).abs() < 1e-6);
    }

    fn item_hud_area(width: u32, height: u32) -> ClientArea {
        ClientArea {
            screen_x: 0,
            screen_y: 0,
            width,
            height,
            window_x: 0,
            window_y: 0,
            window_width: width,
            window_height: height,
        }
    }

    #[test]
    fn computes_item_hud_geometry_for_both_modes_across_resolutions_and_narrow_screens() {
        let full = |w, h, dpi| compute_item_hud_geometry(&item_hud_area(w, h), dpi, ItemHudMode::Full);
        let compact =
            |w, h, dpi| compute_item_hud_geometry(&item_hud_area(w, h), dpi, ItemHudMode::Compact);

        let (w, h, x, y, s) = full(1920, 1080, 1.0);
        assert_eq!((w, h, x, y), (400, 560, 1520, 194));
        assert!((s - 1.0).abs() < 1e-6);

        let (w, h, x, y, s) = full(2560, 1440, 1.25);
        assert_eq!((w, h, x, y), (533, 747, 2027, 259));
        assert!((s - (533.0 / 1.25 / 400.0)).abs() < 1e-6);

        let (w, h, x, y, _) = full(3440, 1440, 1.0);
        assert_eq!((w, h, x, y), (533, 747, 2907, 259));

        let (w, h, x, y, s) = full(3840, 2160, 1.5);
        assert_eq!((w, h, x, y), (800, 1120, 3040, 389));
        assert!((s - (800.0 / 1.5 / 400.0)).abs() < 1e-6);

        let (w, h, x, y, _) = full(300, 1080, 1.0);
        assert_eq!((w, h), (284, 398));
        assert_eq!((x, y), (16, 194));
        assert!(x + w as i32 <= 300);

        let (w, h, x, y, s) = compact(1920, 1080, 1.0);
        assert_eq!((w, h, x, y), (380, 440, 1540, 194));
        assert!((s - 1.0).abs() < 1e-6);

        let (w, h, x, y, s) = compact(2560, 1440, 1.25);
        assert_eq!((w, h, x, y), (507, 587, 2053, 259));
        assert!((s - (507.0 / 1.25 / 380.0)).abs() < 1e-6);

        let (w, h, x, y, _) = compact(3440, 1440, 1.0);
        assert_eq!((w, h, x, y), (507, 587, 2933, 259));

        let (w, h, x, y, _) = compact(3840, 2160, 1.5);
        assert_eq!((w, h, x, y), (760, 880, 3080, 389));

        let (w, h, x, y, _) = compact(300, 1080, 1.0);
        assert_eq!((w, h), (284, 329));
        assert_eq!((x, y), (16, 194));
        assert!(x + w as i32 <= 300);
    }

    fn item_hud_test_bundle(with_top_items: bool) -> KnowledgeBundle {
        let mut items = BTreeMap::new();
        items.insert("6655".to_string(), "卢登的回声".to_string());
        items.insert("3089".to_string(), "灭世者的死亡之帽".to_string());
        items.insert("3116".to_string(), "虚空之杖".to_string());
        for index in 0..12 {
            items.insert(format!("item-{index}"), format!("测试装备{index}"));
        }

        let mut heroes = BTreeMap::new();
        heroes.insert(
            "1".to_string(),
            HeroInfo {
                id: "1".to_string(),
                name: "安妮".to_string(),
                title: "黑暗之女".to_string(),
                games: 1000,
                wins: 500,
                win_rate: 0.5,
                pick_rate: 0.0,
                rank: 1,
                low_sample: false,
                core_builds: vec![
                    CoreBuild {
                        items: vec![
                            "6655".to_string(),
                            "3089".to_string(),
                            "3116".to_string(),
                        ],
                        ordered: true,
                        games: 5000,
                        wins: 2730,
                        win: 0.546,
                        pick: 0.1,
                    },
                    CoreBuild {
                        items: vec![],
                        ordered: true,
                        games: 100,
                        wins: 50,
                        win: 0.5,
                        pick: 0.1,
                    },
                    CoreBuild {
                        items: vec!["6655".to_string(), "3089".to_string()],
                        ordered: true,
                        games: 30,
                        wins: 15,
                        win: 0.5,
                        pick: 0.1,
                    },
                    CoreBuild {
                        items: vec!["3116".to_string()],
                        ordered: true,
                        games: 500,
                        wins: 300,
                        win: 0.6,
                        pick: 0.1,
                    },
                    CoreBuild {
                        items: vec!["3089".to_string()],
                        ordered: true,
                        games: 500,
                        wins: 300,
                        win: 0.6,
                        pick: 0.1,
                    },
                ],
            },
        );

        let mut hero_top_items = BTreeMap::new();
        if with_top_items {
            let stats = (0..12)
                .map(|index| HeroItemStat {
                    item_id: format!("item-{index}"),
                    games: 200 - index as u64 * 10,
                    wins: 100 - index as u64 * 5,
                    win_rate: 0.5,
                    low_sample: index >= 8,
                })
                .collect();
            hero_top_items.insert("1".to_string(), stats);
        }

        KnowledgeBundle {
            meta: BundleMeta {
                patch: "test".to_string(),
                seq: 1,
                snapshot_at: Some("2026-12-18T01:00:00+08:00".to_string()),
                source_path: "test".to_string(),
                hero_count: heroes.len(),
                augment_count: 0,
                described_augment_count: 0,
                item_ranking_version: ITEM_RANKING_VERSION,
            },
            heroes,
            items,
            item_icons: BTreeMap::new(),
            hero_top_items,
            augments: BTreeMap::new(),
            hero_augments: BTreeMap::new(),
            top_hero_augments: BTreeMap::new(),
        }
    }

    fn tencent_test_cache() -> TencentItemCache {
        let route = |items: &[&str], win_rate: f64, show_rate: f64, low_share: bool| {
            TencentCoreRoute {
                items: items.iter().map(|id| (*id).to_string()).collect(),
                win_rate,
                show_rate,
                low_share,
            }
        };
        let stat = |item_id: &str, win_rate: f64, show_rate: f64, low_share: bool| {
            TencentItemStat {
                item_id: item_id.to_string(),
                win_rate,
                show_rate,
                low_share,
            }
        };
        let mut heroes = BTreeMap::new();
        heroes.insert(
            "1".to_string(),
            TencentHeroItems {
                hero_id: "1".to_string(),
                data_date: "2026-12-19".to_string(),
                cores: vec![
                    route(&["6655", "3097", "7777"], 0.61, 0.09, false),
                    route(&["3089"], 0.60, 0.05, false),
                    route(&["3116"], 0.58, 0.02, false),
                    route(&["item-0"], 0.57, 0.0199, true),
                    route(&["item-1"], 0.56, 0.01, true),
                    route(&["item-2"], 0.55, 0.02, false),
                ],
                top_items: vec![
                    stat("3089", 0.60, 0.08, false),
                    stat("3097", 0.59, 0.07, false),
                    stat("2530", 0.58, 0.02, false),
                    stat("7777", 0.57, 0.0199, true),
                    stat("6655", 0.56, 0.06, false),
                    stat("item-0", 0.55, 0.05, false),
                    stat("item-1", 0.54, 0.04, false),
                    stat("item-2", 0.53, 0.03, false),
                    stat("item-3", 0.52, 0.02, false),
                    stat("item-4", 0.51, 0.01, true),
                    stat("item-5", 0.50, 0.01, true),
                    stat("item-6", 0.49, 0.01, true),
                ],
            },
        );
        TencentItemCache {
            schema_version: TENCENT_CACHE_SCHEMA_VERSION,
            data_date: "2026-12-19".to_string(),
            fetched_at: "2026-12-20T00:00:00Z".to_string(),
            heroes,
        }
    }

    #[test]
    fn builds_aramhex_item_hud_payload_with_cores_top10_and_syncing_fallback() {
        let bundle = item_hud_test_bundle(true);
        let payload = build_item_hud_payload_for_source(
            &bundle,
            None,
            "安妮",
            ItemDataSource::Aramhex,
            ItemHudMode::Full,
        )
        .expect("payload");
        assert_eq!(payload.hero_name, "黑暗之女 · 安妮");
        assert_eq!(payload.source, ItemDataSource::Aramhex);
        assert_eq!(payload.source_label, "aramhex-data");
        assert_eq!(payload.band_label, "前5%");
        assert_eq!(payload.data_date, "2026-12-18");
        assert_eq!(payload.mode, ItemHudMode::Full);
        assert_eq!(payload.tag, "核心推荐");
        assert!(!payload.syncing);

        // 跳过空核心路线，最多保留 3 条，rank 连续。
        assert_eq!(payload.cores.len(), 3);
        assert_eq!(payload.cores[0].rank, 1);
        assert_eq!(
            payload.cores[0].items,
            vec!["卢登的回声", "灭世者的死亡之帽", "虚空之杖"]
        );
        assert_eq!(payload.cores[0].games, Some(5000));
        assert_eq!(payload.cores[0].pick_rate, Some(0.1));
        assert!((payload.cores[0].win_rate - 0.546).abs() < 1e-9);
        assert!(!payload.cores[0].low_sample);
        assert!(!payload.cores[0].low_share);
        assert_eq!(payload.cores[1].rank, 2);
        assert_eq!(
            payload.cores[1].items,
            vec!["卢登的回声", "灭世者的死亡之帽"]
        );
        assert!(payload.cores[1].low_sample);
        assert_eq!(payload.cores[2].rank, 3);
        assert_eq!(payload.cores[2].items, vec!["虚空之杖"]);
        assert_eq!(payload.cores[2].games, Some(500));
        assert!(payload.cores[2].low_sample);

        assert_eq!(payload.top10.len(), 10);
        assert_eq!(payload.top10[0].rank, 1);
        assert_eq!(payload.top10[0].name, "测试装备0");
        assert_eq!(payload.top10[0].games, Some(200));
        assert_eq!(payload.top10[0].pick_rate, None);
        assert!(!payload.top10[0].low_sample);
        assert!(!payload.top10[0].low_share);
        assert_eq!(payload.top10[9].rank, 10);
        assert!(payload.top10[9].low_sample);

        let compact = build_item_hud_payload_for_source(
            &bundle,
            None,
            "安妮",
            ItemDataSource::Aramhex,
            ItemHudMode::Compact,
        )
        .expect("compact payload");
        assert_eq!(compact.mode, ItemHudMode::Compact);

        assert!(build_item_hud_payload_for_source(
            &bundle,
            None,
            "",
            ItemDataSource::Aramhex,
            ItemHudMode::Full
        )
        .is_none());
        assert!(build_item_hud_payload_for_source(
            &bundle,
            None,
            " ",
            ItemDataSource::Aramhex,
            ItemHudMode::Full
        )
        .is_none());
        assert!(build_item_hud_payload_for_source(
            &bundle,
            None,
            "不存在的英雄",
            ItemDataSource::Aramhex,
            ItemHudMode::Full
        )
        .is_none());

        let syncing_bundle = item_hud_test_bundle(false);
        let syncing = build_item_hud_payload_for_source(
            &syncing_bundle,
            None,
            "安妮",
            ItemDataSource::Aramhex,
            ItemHudMode::Compact,
        )
        .expect("syncing payload");
        assert!(syncing.syncing);
        assert_eq!(syncing.tag, "同步中");
        assert_eq!(syncing.source, ItemDataSource::Aramhex);
        assert_eq!(syncing.source_label, "aramhex-data");
        assert_eq!(syncing.band_label, "前5%");
        assert_eq!(syncing.data_date, "2026-12-18");
        assert_eq!(syncing.mode, ItemHudMode::Compact);
        assert!(syncing.cores.is_empty());
        assert!(syncing.top10.is_empty());

        assert_eq!(snapshot_date(Some("2026-12-18T01:00:00+08:00")), "2026-12-18");
        assert_eq!(snapshot_date(Some("2026-12-18")), "2026-12-18");
        assert_eq!(snapshot_date(Some("bad")), "");
        assert_eq!(snapshot_date(None), "");
    }

    #[test]
    fn builds_tencent_item_hud_payload_with_cores_top10_low_share_and_fallbacks() {
        let bundle = item_hud_test_bundle(true);
        let cache = tencent_test_cache();
        let payload = build_item_hud_payload_for_source(
            &bundle,
            Some(&cache),
            "安妮",
            ItemDataSource::Tencent,
            ItemHudMode::Compact,
        )
        .expect("tencent payload");
        assert_eq!(payload.hero_name, "黑暗之女 · 安妮");
        assert_eq!(payload.source, ItemDataSource::Tencent);
        assert_eq!(payload.source_label, "腾讯国服");
        assert_eq!(payload.band_label, "全分段");
        assert_eq!(payload.data_date, "2026-12-19");
        assert_eq!(payload.mode, ItemHudMode::Compact);
        assert_eq!(payload.tag, "核心推荐");
        assert!(!payload.syncing);

        // 最多 5 套核心，名称优先取 bundle，其次静态兜底，未知回退 #id。
        assert_eq!(payload.cores.len(), 5);
        assert_eq!(payload.cores[0].rank, 1);
        assert_eq!(
            payload.cores[0].items,
            vec!["卢登的回声", "岚切", "#7777"]
        );
        assert_eq!(payload.cores[0].games, None);
        assert_eq!(payload.cores[0].pick_rate, Some(0.09));
        assert!((payload.cores[0].win_rate - 0.61).abs() < 1e-9);
        assert!(!payload.cores[0].low_sample);
        assert!(!payload.cores[0].low_share);
        assert_eq!(payload.cores[3].rank, 4);
        assert!(payload.cores[3].low_share);
        assert_eq!(payload.cores[4].rank, 5);
        assert!(payload.cores[4].low_share);

        // 最多 10 件单件，腾讯源 games 为空、pick_rate 取 show_rate。
        assert_eq!(payload.top10.len(), 10);
        assert_eq!(payload.top10[1].rank, 2);
        assert_eq!(payload.top10[1].name, "岚切");
        assert_eq!(payload.top10[1].games, None);
        assert_eq!(payload.top10[1].pick_rate, Some(0.07));
        assert_eq!(payload.top10[2].name, "歌之权冠");
        assert_eq!(payload.top10[3].name, "#7777");
        assert!(payload.top10[3].low_share);
        assert!(!payload.top10[3].low_sample);
        assert_eq!(payload.top10[4].name, "卢登的回声");
        assert!(payload.top10.iter().all(|item| item.games.is_none()));
        assert!(payload
            .top10
            .iter()
            .all(|item| item.pick_rate.is_some() && !item.low_sample));

        // 英雄自身日期为空时回退缓存全局日期。
        let mut fallback_date_cache = cache.clone();
        fallback_date_cache.data_date = "2026-12-20".to_string();
        fallback_date_cache
            .heroes
            .get_mut("1")
            .expect("hero cache")
            .data_date
            .clear();
        let fallback_date = build_item_hud_payload_for_source(
            &bundle,
            Some(&fallback_date_cache),
            "安妮",
            ItemDataSource::Tencent,
            ItemHudMode::Full,
        )
        .expect("fallback date payload");
        assert_eq!(fallback_date.data_date, "2026-12-20");
        assert_eq!(fallback_date.mode, ItemHudMode::Full);

        // 缓存缺失该英雄：返回 syncing payload，日期取全局缓存日期。
        let mut cache_without_hero = cache.clone();
        cache_without_hero.heroes.clear();
        cache_without_hero.data_date = "2026-12-21".to_string();
        let syncing = build_item_hud_payload_for_source(
            &bundle,
            Some(&cache_without_hero),
            "安妮",
            ItemDataSource::Tencent,
            ItemHudMode::Full,
        )
        .expect("syncing cache payload");
        assert!(syncing.syncing);
        assert_eq!(syncing.tag, "同步中");
        assert_eq!(syncing.source, ItemDataSource::Tencent);
        assert_eq!(syncing.source_label, "腾讯国服");
        assert_eq!(syncing.band_label, "全分段");
        assert_eq!(syncing.data_date, "2026-12-21");
        assert_eq!(syncing.mode, ItemHudMode::Full);
        assert!(syncing.cores.is_empty());
        assert!(syncing.top10.is_empty());

        // 完全无缓存：同样返回 syncing payload，日期为空串。
        let no_cache = build_item_hud_payload_for_source(
            &bundle,
            None,
            "安妮",
            ItemDataSource::Tencent,
            ItemHudMode::Compact,
        )
        .expect("syncing no-cache payload");
        assert!(no_cache.syncing);
        assert_eq!(no_cache.tag, "同步中");
        assert_eq!(no_cache.data_date, "");
        assert_eq!(no_cache.mode, ItemHudMode::Compact);
        assert!(no_cache.cores.is_empty());
        assert!(no_cache.top10.is_empty());
    }

    #[test]
    fn previews_item_hud_payload_for_both_sources_and_modes() {
        for source in [ItemDataSource::Aramhex, ItemDataSource::Tencent] {
            for mode in [ItemHudMode::Full, ItemHudMode::Compact] {
                let payload = preview_item_hud_payload(source, mode);
                assert_eq!(payload.source, source);
                assert_eq!(payload.mode, mode);
                assert_eq!(payload.hero_name, "黑暗之女 · 安妮");
                assert_eq!(payload.data_date, "预览");
                assert_eq!(payload.tag, "核心推荐");
                assert!(!payload.syncing);
                assert_eq!(payload.top10.len(), 10);
                assert!(payload
                    .cores
                    .iter()
                    .enumerate()
                    .all(|(index, core)| core.rank == index + 1));
                assert!(payload
                    .top10
                    .iter()
                    .enumerate()
                    .all(|(index, item)| item.rank == index + 1));
                match source {
                    ItemDataSource::Aramhex => {
                        assert_eq!(payload.source_label, "aramhex-data");
                        assert_eq!(payload.band_label, "前5%");
                        assert_eq!(payload.cores.len(), 3);
                        assert!(payload
                            .cores
                            .iter()
                            .all(|core| core.games.is_some() && core.pick_rate.is_none()));
                        assert!(payload.cores.iter().any(|core| core.low_sample));
                        assert!(payload.cores.iter().all(|core| !core.low_share));
                        assert!(payload
                            .top10
                            .iter()
                            .all(|item| item.games.is_some() && item.pick_rate.is_none()));
                        assert!(payload.top10.iter().any(|item| item.low_sample));
                        assert!(payload.top10.iter().all(|item| !item.low_share));
                    }
                    ItemDataSource::Tencent => {
                        assert_eq!(payload.source_label, "腾讯国服");
                        assert_eq!(payload.band_label, "全分段");
                        assert_eq!(payload.cores.len(), 5);
                        assert!(payload
                            .cores
                            .iter()
                            .all(|core| core.games.is_none() && core.pick_rate.is_some()));
                        assert!(payload.cores.iter().any(|core| core.low_share));
                        assert!(payload.cores.iter().all(|core| !core.low_sample));
                        assert!(payload
                            .top10
                            .iter()
                            .all(|item| item.games.is_none() && item.pick_rate.is_some()));
                        assert!(payload.top10.iter().any(|item| item.low_share));
                        assert!(payload.top10.iter().all(|item| !item.low_sample));
                    }
                }
            }
        }
    }

    #[test]
    fn merges_single_tencent_hero_into_latest_cache_with_newer_date() {
        let existing = tencent_test_cache();
        let older_hero = TencentHeroItems {
            hero_id: "2".to_string(),
            data_date: "2026-12-18".to_string(),
            cores: vec![TencentCoreRoute {
                items: vec!["3089".to_string()],
                win_rate: 0.55,
                show_rate: 0.05,
                low_share: false,
            }],
            top_items: Vec::new(),
        };
        let merged = merge_single_tencent_hero(
            existing.clone(),
            "2",
            older_hero.clone(),
            "2026-12-18",
            "2026-12-20T01:00:00Z",
        );
        assert_eq!(merged.schema_version, TENCENT_CACHE_SCHEMA_VERSION);
        assert_eq!(merged.data_date, "2026-12-19");
        assert_eq!(merged.fetched_at, "2026-12-20T01:00:00Z");
        assert!(merged.heroes.contains_key("1"));
        assert_eq!(merged.heroes.get("2"), Some(&older_hero));

        let newer = merge_single_tencent_hero(
            merged.clone(),
            "3",
            TencentHeroItems {
                hero_id: "3".to_string(),
                data_date: "2026-12-21".to_string(),
                ..Default::default()
            },
            "2026-12-21",
            "2026-12-21T02:00:00Z",
        );
        assert_eq!(newer.data_date, "2026-12-21");

        let kept = merge_single_tencent_hero(
            newer,
            "4",
            TencentHeroItems {
                hero_id: "4".to_string(),
                ..Default::default()
            },
            "",
            "2026-12-21T03:00:00Z",
        );
        assert_eq!(kept.data_date, "2026-12-21");
        assert_eq!(kept.fetched_at, "2026-12-21T03:00:00Z");
        for hero_id in ["1", "2", "3", "4"] {
            assert!(kept.heroes.contains_key(hero_id));
        }
    }

    #[test]
    fn tencent_cache_freshness_window_is_one_hour() {
        assert!(tencent_cache_within_fresh_window(Some(Duration::from_secs(0))));
        assert!(tencent_cache_within_fresh_window(Some(Duration::from_secs(3599))));
        assert!(!tencent_cache_within_fresh_window(Some(Duration::from_secs(3600))));
        assert!(!tencent_cache_within_fresh_window(None));
    }

    #[test]
    fn builds_item_comparison_view_for_both_sources_and_empty_states() {
        let bundle = item_hud_test_bundle(true);
        let cache = tencent_test_cache();

        let empty = build_item_comparison_view(None, None, Some("安妮"));
        assert_eq!(
            empty,
            ItemComparisonView {
                hero_name: None,
                aramhex: None,
                tencent: None,
            }
        );
        let no_hero = build_item_comparison_view(Some(&bundle), Some(&cache), None);
        assert_eq!(no_hero.hero_name, None);
        assert!(no_hero.aramhex.is_none());
        assert!(no_hero.tencent.is_none());
        let unknown = build_item_comparison_view(Some(&bundle), Some(&cache), Some("不存在的英雄"));
        assert_eq!(unknown.hero_name, None);
        assert!(unknown.aramhex.is_none());
        assert!(unknown.tencent.is_none());

        let view = build_item_comparison_view(Some(&bundle), Some(&cache), Some("安妮"));
        assert_eq!(view.hero_name.as_deref(), Some("黑暗之女 · 安妮"));
        let aramhex = view.aramhex.expect("aramhex payload");
        assert_eq!(aramhex.source, ItemDataSource::Aramhex);
        assert_eq!(aramhex.mode, ItemHudMode::Full);
        assert_eq!(aramhex.cores.len(), 3);
        let tencent = view.tencent.expect("tencent payload");
        assert_eq!(tencent.source, ItemDataSource::Tencent);
        assert_eq!(tencent.mode, ItemHudMode::Full);
        assert_eq!(tencent.cores.len(), 5);
        assert!(!tencent.syncing);

        let syncing_view = build_item_comparison_view(Some(&bundle), None, Some("安妮"));
        assert!(syncing_view.tencent.expect("tencent syncing").syncing);
        assert_eq!(
            syncing_view.aramhex.expect("aramhex payload").cores.len(),
            3
        );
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
        assert_eq!((phys_w, phys_h, x, y), (1544, 148, 188, 36));
        assert!((css_scale - 1.0).abs() < 1e-6);
        let centered = compute_hud_geometry_above_cards(&area, 1.0, &rects);
        assert_eq!((centered.0, centered.1, centered.2, centered.3), (1544, 148, 188, 36));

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
        assert_eq!((off_center.0, off_center.1, off_center.2, off_center.3), (1544, 148, 308, 36));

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
        assert_eq!((clamped.0, clamped.1, clamped.2, clamped.3), (1544, 148, 376, 36));
    }

    #[test]
    fn should_show_hud_only_when_allowed_and_changed_or_hidden() {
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
                item_ranking_version: ITEM_RANKING_VERSION,
            },
            heroes,
            items: BTreeMap::new(),
            item_icons: BTreeMap::new(),
            hero_top_items: BTreeMap::new(),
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
                item_ranking_version: ITEM_RANKING_VERSION,
            },
            heroes: BTreeMap::new(),
            items: BTreeMap::new(),
            item_icons: BTreeMap::new(),
            hero_top_items: BTreeMap::new(),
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
                &prepared.ranked,
            )
            .expect("local fallback summary");
            assert!(!summary.headline.is_empty());
            assert!(!summary.detail.is_empty());
        }
        let _ = std::fs::remove_dir_all(&layout_dir);
    }
}
