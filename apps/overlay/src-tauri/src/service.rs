use std::collections::{BTreeSet, HashSet};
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
    build_advice_request, build_local_summary, current_tencent_hex_fetched_at,
    equip_perf_cache_key, fetch_hex_station_hero_augment_performance,
    fetch_hex_station_hero_equip_perf, fetch_hex_station_hero_rank,
    fetch_hex_station_hero_shoes_core, fetch_latest_meta,
    filter_equip_entries_by_completed_ids, name_similarity, normalize_name,
    normalize_patch_version, rank_candidates, resolve_augment, resolve_hero,
    resolve_tencent_item_name, save_tencent_hex_cache_atomic, score_champ_select_from_bundle,
    score_champ_select_from_tencent, sync_and_save, wilson_95, CandidateScore, ItemDataSource,
    ItemHudMode, KnowledgeBundle, LlmAdvisor, LlmClient, ResolvedHero, SyncSource, Tag,
    TencentHexCache, TencentHexHeroAugmentPerf, TencentHexHeroEquipPerf, TencentHexHeroRank,
    TencentHexHeroShoesCore, TENCENT_FETCH_CONCURRENCY, TENCENT_HEX_CACHE_SCHEMA_VERSION,
    ITEM_LOW_SAMPLE_GAMES, ITEM_RANKING_VERSION,
};
use hexhelper_lol_api::{
    ChampSelectSnapshot, GameStateSource, LiveClientApiSource, LiveMatchContext, ReadOnlyLcuSource,
};
use image::RgbaImage;
use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow,
};

use crate::analysis::{
    plan_smart_layer, AppNoticePayload, ChampSelectAugmentView, ChampSelectHeroView,
    ChampSelectHudPayload, FastHeroView, FastLayerPayload, ItemComparisonView, ItemHudCoreRow,
    ItemHudPayload, ItemHudTopItem, OcrSlotView, SmartLayerPayload, SmartPlan,
    WatcherStatusPayload,
};
use crate::portable::{load_config, pick_config_read_path};
use crate::state::AppState;
use crate::win32_ext::{
    configure_hud_window_no_activate, find_lcu_client_window_rect, hide_hud_window,
    is_hud_window_visible, show_hud_no_activate, WindowRect,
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
pub const CHAMP_SELECT_HUD_BASE_WIDTH: f64 = 340.0;
pub const CHAMP_SELECT_HUD_BASE_HEIGHT: f64 = 520.0;
const CHAMP_SELECT_PREVIEW_MS: u64 = 3800;
pub const MAIN_BASE_WIDTH: f64 = 980.0;
pub const MAIN_BASE_HEIGHT: f64 = 600.0;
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
        Some(cache) => {
            let date = cache.hero_ranks.data_date.trim();
            (
                !cache.hero_ranks.heroes.is_empty(),
                (!date.is_empty()).then(|| date.to_string()),
                cache.hero_ranks.heroes.len(),
            )
        }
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

/// 按显示器逻辑高度相对 1080p 等比缩放主控台：1080p 及以下保持 1.0（980×600 原生尺寸），2K/4K 等比放大。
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

fn completed_item_ids_from_bundle(bundle: &KnowledgeBundle) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for hero in bundle.heroes.values() {
        for build in &hero.core_builds {
            for item_id in &build.items {
                ids.insert(item_id.clone());
            }
        }
    }
    for stats in bundle.hero_top_items.values() {
        for stat in stats {
            ids.insert(stat.item_id.clone());
        }
    }
    ids
}

fn tencent_hero_item_data<'a>(
    cache: Option<&'a TencentHexCache>,
    hero_id: &str,
) -> (
    Option<&'a TencentHexHeroShoesCore>,
    Option<&'a TencentHexHeroEquipPerf>,
) {
    match cache {
        Some(cache) => (
            cache.hero_shoes_core.get(hero_id),
            cache.hero_equip_perf.get(&equip_perf_cache_key(hero_id, 2)),
        ),
        None => (None, None),
    }
}

fn tencent_item_data_date(
    cache: Option<&TencentHexCache>,
    shoes_core: Option<&TencentHexHeroShoesCore>,
    equip_perf: Option<&TencentHexHeroEquipPerf>,
) -> String {
    let candidates = [
        shoes_core.map(|core| core.data_date.as_str()).unwrap_or(""),
        equip_perf.map(|perf| perf.data_date.as_str()).unwrap_or(""),
        cache
            .map(|cache| cache.hero_ranks.data_date.as_str())
            .unwrap_or(""),
    ];
    candidates
        .into_iter()
        .map(str::trim)
        .find(|date| !date.is_empty())
        .unwrap_or("")
        .to_string()
}

pub fn build_item_hud_payload_for_source(
    bundle: &KnowledgeBundle,
    tencent_cache: Option<&TencentHexCache>,
    hero_query: &str,
    source: ItemDataSource,
    mode: ItemHudMode,
) -> Option<ItemHudPayload> {
    build_item_hud_payload_for_source_with_completed(
        bundle,
        tencent_cache,
        hero_query,
        source,
        mode,
        &BTreeSet::new(),
    )
}

pub fn build_item_hud_payload_for_source_with_completed(
    bundle: &KnowledgeBundle,
    tencent_cache: Option<&TencentHexCache>,
    hero_query: &str,
    source: ItemDataSource,
    mode: ItemHudMode,
    ddragon_completed: &BTreeSet<String>,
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
            let (shoes_core, equip_perf) = tencent_hero_item_data(tencent_cache, &resolved.id);
            if shoes_core.is_none() && equip_perf.is_none() {
                let data_date = tencent_item_data_date(tencent_cache, None, None);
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
            let data_date = tencent_item_data_date(tencent_cache, shoes_core, equip_perf);
            let cores = shoes_core
                .map(|core| {
                    core.triples
                        .iter()
                        .take(5)
                        .enumerate()
                        .map(|(index, triple)| ItemHudCoreRow {
                            rank: index + 1,
                            items: triple
                                .item_ids
                                .iter()
                                .map(|id| resolve_tencent_item_name(id, &bundle.items))
                                .collect(),
                            win_rate: triple.win_rate,
                            games: None,
                            pick_rate: Some(triple.pick_rate),
                            low_sample: false,
                            low_share: triple.pick_rate < 0.02,
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            let mut completed_ids = completed_item_ids_from_bundle(bundle);
            completed_ids.extend(ddragon_completed.iter().cloned());
            let mut single_items: Vec<(String, f64, f64, u64)> = Vec::new();
            if let Some(core) = shoes_core {
                for shoe in &core.shoes {
                    single_items.push((
                        shoe.item_id.clone(),
                        shoe.win_rate,
                        shoe.pick_rate,
                        shoe.sample,
                    ));
                }
            }
            if let Some(perf) = equip_perf {
                let filtered = if completed_ids.is_empty() {
                    perf.entries.clone()
                } else {
                    filter_equip_entries_by_completed_ids(&perf.entries, &completed_ids)
                };
                for entry in filtered {
                    single_items.push((
                        entry.item_id,
                        entry.win_rate,
                        entry.pick_rate,
                        entry.sample,
                    ));
                }
            }
            single_items.sort_by(|left, right| {
                right
                    .1
                    .total_cmp(&left.1)
                    .then_with(|| right.3.cmp(&left.3))
                    .then_with(|| left.0.cmp(&right.0))
            });
            let mut seen_items = BTreeSet::new();
            single_items.retain(|(item_id, ..)| seen_items.insert(item_id.clone()));
            let top10 = single_items
                .into_iter()
                .take(10)
                .enumerate()
                .map(|(index, (item_id, win_rate, pick_rate, _sample))| ItemHudTopItem {
                    rank: index + 1,
                    name: resolve_tencent_item_name(&item_id, &bundle.items),
                    item_id,
                    win_rate,
                    games: None,
                    pick_rate: Some(pick_rate),
                    low_sample: false,
                    low_share: pick_rate < 0.02,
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
    let completed = state.item_icons.completed_item_ids();
    build_item_hud_payload_for_source_with_completed(
        bundle,
        cache.as_deref(),
        hero_query,
        source,
        mode,
        &completed,
    )
}

pub fn build_item_comparison_view(
    bundle: Option<&KnowledgeBundle>,
    tencent_cache: Option<&TencentHexCache>,
    hero_query: Option<&str>,
) -> ItemComparisonView {
    build_item_comparison_view_with_completed(bundle, tencent_cache, hero_query, &BTreeSet::new())
}

pub fn build_item_comparison_view_with_completed(
    bundle: Option<&KnowledgeBundle>,
    tencent_cache: Option<&TencentHexCache>,
    hero_query: Option<&str>,
    ddragon_completed: &BTreeSet<String>,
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
    let aramhex = build_item_hud_payload_for_source_with_completed(
        bundle,
        None,
        hero_query,
        ItemDataSource::Aramhex,
        ItemHudMode::Full,
        ddragon_completed,
    );
    let tencent = build_item_hud_payload_for_source_with_completed(
        bundle,
        tencent_cache,
        hero_query,
        ItemDataSource::Tencent,
        ItemHudMode::Full,
        ddragon_completed,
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
    let completed = state.item_icons.completed_item_ids();
    build_item_comparison_view_with_completed(
        bundle.as_deref(),
        cache.as_deref(),
        hero.as_deref(),
        &completed,
    )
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

pub fn champ_select_hud_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("champ_select_hud")
}

pub fn init_champ_select_hud_window(app: &AppHandle) {
    if let Some(window) = champ_select_hud_window(app) {
        configure_hud_window_no_activate(&window);
        hide_hud_window(&window);
    }
}

/// 选人 HUD 几何纯函数：基准 340×520，按 LOL 客户端高度等比缩放并贴靠其左侧外缘；
/// 左侧屏幕空间不足时自动回退到客户端右侧外缘，纵向相对客户端居中并夹紧在显示器内。
pub fn compute_champ_select_hud_geometry(
    client: WindowRect,
    monitor: WindowRect,
    dpi_scale: f64,
) -> (u32, u32, i32, i32, f64) {
    let client_height = client.height.max(1) as f64;
    let mut scale = (client_height / 1080.0).max(0.45);
    let max_scale_h = monitor.height.max(1) as f64 / CHAMP_SELECT_HUD_BASE_HEIGHT;
    let max_scale_w = monitor.width.max(1) as f64 / CHAMP_SELECT_HUD_BASE_WIDTH;
    let max_scale = max_scale_h.min(max_scale_w);
    if scale > max_scale {
        scale = max_scale;
    }
    let phys_w = (CHAMP_SELECT_HUD_BASE_WIDTH * scale).round().max(1.0) as u32;
    let phys_h = (CHAMP_SELECT_HUD_BASE_HEIGHT * scale).round().max(1.0) as u32;
    let monitor_right = monitor.x + monitor.width as i32;
    let monitor_bottom = monitor.y + monitor.height as i32;

    let left_x = client.x - phys_w as i32;
    let x = if left_x >= monitor.x {
        left_x
    } else {
        let right_x = client.x + client.width as i32;
        right_x
            .min(monitor_right - phys_w as i32)
            .max(monitor.x)
    };
    let centered_y = client.y + (client.height as i32 - phys_h as i32) / 2;
    let max_y = (monitor_bottom - phys_h as i32).max(monitor.y);
    let y = centered_y.clamp(monitor.y, max_y);
    let safe_dpi = if dpi_scale.is_finite() && dpi_scale > 0.1 {
        dpi_scale
    } else {
        1.0
    };
    let css_scale = (phys_w as f64 / safe_dpi) / CHAMP_SELECT_HUD_BASE_WIDTH;
    (phys_w, phys_h, x, y, css_scale)
}

fn monitor_rect_for_client(app: &AppHandle, client: WindowRect) -> Option<WindowRect> {
    let window = champ_select_hud_window(app)?;
    let to_rect = |monitor: &tauri::Monitor| WindowRect {
        x: monitor.position().x,
        y: monitor.position().y,
        width: monitor.size().width,
        height: monitor.size().height,
    };
    let center_x = client.x + client.width as i32 / 2;
    let center_y = client.y + client.height as i32 / 2;
    if let Ok(monitors) = window.available_monitors() {
        if let Some(found) = monitors.iter().find(|monitor| {
            let rect = to_rect(monitor);
            center_x >= rect.x
                && center_x < rect.x + rect.width as i32
                && center_y >= rect.y
                && center_y < rect.y + rect.height as i32
        }) {
            return Some(to_rect(found));
        }
    }
    window
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| to_rect(&monitor))
}

fn current_champ_select_geometry(app: &AppHandle) -> Option<(u32, u32, i32, i32, f64)> {
    let window = champ_select_hud_window(app)?;
    let client = find_lcu_client_window_rect()?;
    let monitor = monitor_rect_for_client(app, client)?;
    let dpi = window.scale_factor().unwrap_or(1.0);
    Some(compute_champ_select_hud_geometry(client, monitor, dpi))
}

pub fn position_champ_select_hud(app: &AppHandle) -> bool {
    let Some(window) = champ_select_hud_window(app) else {
        return false;
    };
    let Some((phys_w, phys_h, x, y, _css_scale)) = current_champ_select_geometry(app) else {
        return false;
    };
    apply_hud_geometry(&window, phys_w, phys_h, x, y, true);
    true
}

pub fn position_champ_select_preview(app: &AppHandle) -> f64 {
    let Some(window) = champ_select_hud_window(app) else {
        return 1.0;
    };
    let dpi = window.scale_factor().unwrap_or(1.0);
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        show_hud_no_activate(&window);
        return 1.0;
    };
    let monitor_rect = WindowRect {
        x: monitor.position().x,
        y: monitor.position().y,
        width: monitor.size().width,
        height: monitor.size().height,
    };
    let client_width = ((monitor_rect.width as f64) * 0.66).round().max(640.0) as u32;
    let client_height = ((monitor_rect.height as f64) * 0.66).round().max(360.0) as u32;
    let client = WindowRect {
        x: monitor_rect.x + (monitor_rect.width as i32 - client_width as i32) / 2,
        y: monitor_rect.y + (monitor_rect.height as i32 - client_height as i32) / 2,
        width: client_width,
        height: client_height,
    };
    let (phys_w, phys_h, x, y, css_scale) =
        compute_champ_select_hud_geometry(client, monitor_rect, dpi);
    apply_hud_geometry(&window, phys_w, phys_h, x, y, true);
    css_scale
}

fn aramhex_hero_tier(rank: u32, total: usize) -> String {
    if rank == 0 || total == 0 {
        return "T3".to_string();
    }
    let ratio = rank as f64 / total as f64;
    if ratio <= 0.10 {
        "T1".to_string()
    } else if ratio <= 0.30 {
        "T2".to_string()
    } else {
        "T3".to_string()
    }
}

fn hero_display_name(bundle: &KnowledgeBundle, champion_id: &str) -> String {
    bundle
        .heroes
        .get(champion_id)
        .map(|hero| hero.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| champion_id.to_string())
}

fn tencent_rank_entry<'a>(
    ranks: &'a [TencentHexHeroRank],
    champion_id: &str,
) -> Option<&'a TencentHexHeroRank> {
    ranks
        .iter()
        .find(|entry| entry.champion_id.trim() == champion_id)
}

fn tencent_hero_view(
    bundle: &KnowledgeBundle,
    ranks: &[TencentHexHeroRank],
    row: &hexhelper_core::HeroPickScore,
) -> ChampSelectHeroView {
    let bundle_hero = bundle.heroes.get(&row.champion_id);
    let rank_entry = tencent_rank_entry(ranks, &row.champion_id);
    let name = if row.name.trim().is_empty() || row.name == row.champion_id {
        hero_display_name(bundle, &row.champion_id)
    } else {
        row.name.clone()
    };
    ChampSelectHeroView {
        champion_id: row.champion_id.clone(),
        name,
        tier: rank_entry
            .map(|entry| entry.tier.trim().to_string())
            .filter(|tier| !tier.is_empty())
            .unwrap_or_else(|| {
                aramhex_hero_tier(
                    bundle_hero.map(|hero| hero.rank).unwrap_or(0),
                    bundle.heroes.len(),
                )
            }),
        rank: rank_entry
            .map(|entry| entry.rank)
            .filter(|rank| *rank > 0)
            .unwrap_or_else(|| bundle_hero.map(|hero| hero.rank).unwrap_or(0)),
        win_rate: row.win_rate,
        games: row.games,
        win_rate_delta: row.win_rate_delta,
        is_current: row.is_current,
    }
}

/// 纯函数：按指定数据源构建选人 HUD 数据。
/// 腾讯源会用 KnowledgeBundle 补全英雄名称与海克斯名称，所有列表均不含重随/骰子信息。
pub fn build_champ_select_hud_payload_for_source(
    bundle: &KnowledgeBundle,
    tencent_cache: Option<&TencentHexCache>,
    snapshot: &ChampSelectSnapshot,
    source: ItemDataSource,
    preview: bool,
) -> Option<ChampSelectHudPayload> {
    let current_id = snapshot
        .local_champion_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    let bench_ids = &snapshot.bench_champions;
    let source_label = match source {
        ItemDataSource::Aramhex => "aramhex-data",
        ItemDataSource::Tencent => "腾讯国服",
    }
    .to_string();
    let band_label = match source {
        ItemDataSource::Aramhex => "前5%",
        ItemDataSource::Tencent => "全分段",
    }
    .to_string();

    match source {
        ItemDataSource::Aramhex => {
            let score = score_champ_select_from_bundle(bundle, current_id, bench_ids).ok()?;
            let total_heroes = bundle.heroes.len();
            let map_hero = |row: &hexhelper_core::HeroPickScore| {
                let rank = bundle.heroes.get(&row.champion_id).map(|h| h.rank).unwrap_or(0);
                ChampSelectHeroView {
                    champion_id: row.champion_id.clone(),
                    name: if row.name.trim().is_empty() {
                        hero_display_name(bundle, &row.champion_id)
                    } else {
                        row.name.clone()
                    },
                    tier: aramhex_hero_tier(rank, total_heroes),
                    rank,
                    win_rate: row.win_rate,
                    games: row.games,
                    win_rate_delta: row.win_rate_delta,
                    is_current: row.is_current,
                }
            };
            Some(ChampSelectHudPayload {
                source,
                source_label,
                band_label,
                data_date: snapshot_date(bundle.meta.snapshot_at.as_deref()),
                syncing: false,
                preview,
                current: Some(map_hero(&score.current)),
                bench: score.bench.iter().map(map_hero).collect(),
                augment_previews: score
                    .augment_previews
                    .iter()
                    .map(|row| ChampSelectAugmentView {
                        augment_id: row.augment_id.clone(),
                        name: if row.name.trim().is_empty() {
                            row.augment_id.clone()
                        } else {
                            row.name.clone()
                        },
                        rarity: row.rarity.clone(),
                        win_rate: row.win_rate,
                        win_rate_delta: row.win_rate_delta,
                        games: row.games,
                        tier: row.tier.clone(),
                        lift: row.lift,
                    })
                    .collect(),
            })
        }
        ItemDataSource::Tencent => {
            let Some(cache) = tencent_cache else {
                return Some(ChampSelectHudPayload {
                    source,
                    source_label,
                    band_label,
                    data_date: String::new(),
                    syncing: true,
                    preview,
                    current: Some(ChampSelectHeroView {
                        champion_id: current_id.to_string(),
                        name: hero_display_name(bundle, current_id),
                        tier: String::new(),
                        rank: 0,
                        win_rate: 0.0,
                        games: 0,
                        win_rate_delta: 0.0,
                        is_current: true,
                    }),
                    bench: Vec::new(),
                    augment_previews: Vec::new(),
                });
            };
            let ranks = cache.hero_ranks.heroes.as_slice();
            let data_date = {
                let rank_date = cache.hero_ranks.data_date.trim();
                let augment_date = cache
                    .hero_augments
                    .get(current_id)
                    .map(|entry| entry.data_date.trim())
                    .unwrap_or("");
                if !rank_date.is_empty() {
                    rank_date.to_string()
                } else {
                    augment_date.to_string()
                }
            };
            let syncing_payload = |syncing: bool, current_view: Option<ChampSelectHeroView>| {
                ChampSelectHudPayload {
                    source,
                    source_label: source_label.clone(),
                    band_label: band_label.clone(),
                    data_date: data_date.clone(),
                    syncing,
                    preview,
                    current: current_view,
                    bench: Vec::new(),
                    augment_previews: Vec::new(),
                }
            };
            if ranks.is_empty() {
                let current_view = ChampSelectHeroView {
                    champion_id: current_id.to_string(),
                    name: hero_display_name(bundle, current_id),
                    tier: String::new(),
                    rank: 0,
                    win_rate: 0.0,
                    games: 0,
                    win_rate_delta: 0.0,
                    is_current: true,
                };
                return Some(syncing_payload(true, Some(current_view)));
            }
            let mut ranks_for_score = ranks.to_vec();
            if tencent_rank_entry(&ranks_for_score, current_id).is_none() {
                if let Some(hero) = bundle.heroes.get(current_id) {
                    ranks_for_score.push(TencentHexHeroRank {
                        rank: hero.rank,
                        champion_id: current_id.to_string(),
                        tier: aramhex_hero_tier(hero.rank, bundle.heroes.len()),
                        win_rate: hero.win_rate,
                        wins: hero.wins,
                        pick_rate: hero.pick_rate,
                        recommend_augment_id: "0".to_string(),
                    });
                }
            }
            let perfs = cache
                .hero_augments
                .get(current_id)
                .map(|entry| entry.augments.as_slice())
                .unwrap_or(&[]);
            let score = match score_champ_select_from_tencent(
                &ranks_for_score,
                perfs,
                current_id,
                bench_ids,
            ) {
                Ok(score) => score,
                Err(_) => {
                    let current_view = ChampSelectHeroView {
                        champion_id: current_id.to_string(),
                        name: hero_display_name(bundle, current_id),
                        tier: String::new(),
                        rank: 0,
                        win_rate: 0.0,
                        games: 0,
                        win_rate_delta: 0.0,
                        is_current: true,
                    };
                    return Some(syncing_payload(true, Some(current_view)));
                }
            };
            Some(ChampSelectHudPayload {
                source,
                source_label,
                band_label,
                data_date,
                syncing: false,
                preview,
                current: Some(tencent_hero_view(bundle, ranks, &score.current)),
                bench: score
                    .bench
                    .iter()
                    .map(|row| tencent_hero_view(bundle, ranks, row))
                    .collect(),
                augment_previews: score
                    .augment_previews
                    .iter()
                    .map(|row| {
                        let info = bundle.augments.get(&row.augment_id);
                        let name = if row.name.trim().is_empty() || row.name == row.augment_id {
                            info.map(|augment| augment.name.clone())
                                .unwrap_or_else(|| row.augment_id.clone())
                        } else {
                            row.name.clone()
                        };
                        let rarity = if row.rarity.trim().is_empty() {
                            info.map(|augment| augment.rarity.clone())
                                .unwrap_or_default()
                        } else {
                            row.rarity.clone()
                        };
                        ChampSelectAugmentView {
                            augment_id: row.augment_id.clone(),
                            name,
                            rarity,
                            win_rate: row.win_rate,
                            win_rate_delta: row.win_rate_delta,
                            games: row.games,
                            tier: row.tier.clone(),
                            lift: row.lift,
                        }
                    })
                    .collect(),
            })
        }
    }
}

pub fn build_champ_select_hud_payload(
    state: &AppState,
    bundle: &KnowledgeBundle,
    snapshot: &ChampSelectSnapshot,
) -> Option<ChampSelectHudPayload> {
    let source = *state.champ_select_source.lock().unwrap();
    let cache = state.current_tencent_cache();
    build_champ_select_hud_payload_for_source(
        bundle,
        cache.as_deref(),
        snapshot,
        source,
        false,
    )
}

pub fn preview_champ_select_hud_payload(source: ItemDataSource) -> ChampSelectHudPayload {
    let (source_label, band_label, current_tier, current_wr, current_games, current_rank) =
        match source {
            ItemDataSource::Aramhex => ("aramhex-data", "前5%", "T1", 0.534, 128_000, 12),
            ItemDataSource::Tencent => ("腾讯国服", "全分段", "S", 0.541, 1_320_000, 9),
        };
    let current = ChampSelectHeroView {
        champion_id: "1".to_string(),
        name: "安妮".to_string(),
        tier: current_tier.to_string(),
        rank: current_rank,
        win_rate: current_wr,
        games: current_games,
        win_rate_delta: 0.0,
        is_current: true,
    };
    let bench_rows: [(&str, &str, &str, u32, f64, u64, f64); 5] = [
        ("157", "亚索", "S", 1, 0.558, 286_000, 0.024),
        ("99", "拉克丝", "A", 4, 0.548, 172_000, 0.014),
        ("86", "盖伦", "B", 18, 0.530, 96_000, -0.004),
        ("22", "艾希", "B", 24, 0.525, 154_000, -0.009),
        ("40", "布隆", "C", 41, 0.520, 88_000, -0.014),
    ];
    let bench = bench_rows
        .iter()
        .map(
            |(id, name, tier, rank, win_rate, games, delta)| ChampSelectHeroView {
                champion_id: (*id).to_string(),
                name: (*name).to_string(),
                tier: if source == ItemDataSource::Aramhex {
                    aramhex_hero_tier(*rank, 170)
                } else {
                    (*tier).to_string()
                },
                rank: *rank,
                win_rate: *win_rate,
                games: *games,
                win_rate_delta: *delta,
                is_current: false,
            },
        )
        .collect();
    let augment_rows: [(&str, &str, &str, f64, u64, f64, &str, f64); 3] = [
        (
            "1001",
            "泰坦的坚决",
            "prismatic",
            0.620,
            12_450,
            0.086,
            "S",
            0.092,
        ),
        (
            "1002",
            "尖端发明家",
            "gold",
            0.589,
            8_320,
            0.055,
            "A",
            0.061,
        ),
        (
            "1003",
            "大力",
            "silver",
            0.571,
            5_760,
            0.037,
            "B",
            0.041,
        ),
    ];
    let augment_previews = augment_rows
        .iter()
        .map(
            |(id, name, rarity, win_rate, games, delta, tier, lift)| ChampSelectAugmentView {
                augment_id: (*id).to_string(),
                name: (*name).to_string(),
                rarity: (*rarity).to_string(),
                win_rate: *win_rate,
                win_rate_delta: *delta,
                games: *games,
                tier: if source == ItemDataSource::Aramhex {
                    String::new()
                } else {
                    (*tier).to_string()
                },
                lift: if source == ItemDataSource::Aramhex {
                    0.0
                } else {
                    *lift
                },
            },
        )
        .collect();
    ChampSelectHudPayload {
        source,
        source_label: source_label.to_string(),
        band_label: band_label.to_string(),
        data_date: "预览".to_string(),
        syncing: false,
        preview: true,
        current: Some(current),
        bench,
        augment_previews,
    }
}

fn cancel_champ_select_preview(state: &AppState) {
    state
        .champ_select_preview_active
        .store(false, Ordering::SeqCst);
    state.champ_select_preview_seq.fetch_add(1, Ordering::SeqCst);
}

pub fn publish_champ_select_hud(
    app: &AppHandle,
    state: &AppState,
    bundle: &KnowledgeBundle,
    snapshot: &ChampSelectSnapshot,
) -> bool {
    let Some(payload) = build_champ_select_hud_payload(state, bundle, snapshot) else {
        hide_champ_select_hud_immediate(app);
        return false;
    };
    cancel_champ_select_preview(state);
    let _ = app.emit("champ-select-hud-data", payload);
    if !position_champ_select_hud(app) {
        position_champ_select_preview(app);
    }
    true
}

pub fn hide_champ_select_hud_immediate(app: &AppHandle) {
    if let Some(window) = champ_select_hud_window(app) {
        hide_hud_window(&window);
    }
}

pub fn hide_champ_select_hud(app: &AppHandle) {
    let state = app.state::<AppState>().inner().clone();
    if state.champ_select_preview_active.load(Ordering::SeqCst) {
        return;
    }
    let _ = app.emit("champ-select-hud-hide", ());
    hide_champ_select_hud_immediate(app);
}

pub fn trigger_champ_select_preview(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>().inner().clone();
    let seq = state
        .champ_select_preview_seq
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    state
        .champ_select_preview_active
        .store(true, Ordering::SeqCst);
    let source = *state.champ_select_source.lock().unwrap();
    let payload = preview_champ_select_hud_payload(source);
    let _ = app.emit("champ-select-hud-data", payload);
    position_champ_select_preview(app);
    let _ = app.emit("champ-select-hud-show", ());
    let app_clone = app.clone();
    let state_clone = state.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(CHAMP_SELECT_PREVIEW_MS)).await;
        if state_clone.champ_select_preview_seq.load(Ordering::SeqCst) == seq {
            cancel_champ_select_preview(&state_clone);
            let _ = app_clone.emit("champ-select-hud-hide", ());
            hide_champ_select_hud_immediate(&app_clone);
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

fn tencent_hero_cache_complete(cache: &TencentHexCache, hero_id: &str) -> bool {
    let hero_id = hero_id.trim();
    !hero_id.is_empty()
        && cache.hero_augments.contains_key(hero_id)
        && cache.hero_shoes_core.contains_key(hero_id)
        && cache.hero_equip_perf.contains_key(&equip_perf_cache_key(hero_id, 2))
}

fn prepare_tencent_cache_for_patch(
    mut cache: TencentHexCache,
    patch_version: &str,
    fetched_at: &str,
) -> TencentHexCache {
    if cache.patch_version != patch_version {
        cache = TencentHexCache::default();
    }
    cache.schema_version = TENCENT_HEX_CACHE_SCHEMA_VERSION;
    cache.patch_version = patch_version.to_string();
    cache.fetched_at = fetched_at.to_string();
    cache
}

fn merge_tencent_hero_detail(
    cache: TencentHexCache,
    patch_version: &str,
    hero_id: &str,
    augments: TencentHexHeroAugmentPerf,
    shoes_core: TencentHexHeroShoesCore,
    equip_perf: TencentHexHeroEquipPerf,
    fetched_at: &str,
) -> TencentHexCache {
    let mut cache = prepare_tencent_cache_for_patch(cache, patch_version, fetched_at);
    cache.hero_augments.insert(hero_id.to_string(), augments);
    cache.hero_shoes_core.insert(hero_id.to_string(), shoes_core);
    cache
        .hero_equip_perf
        .insert(equip_perf_cache_key(hero_id, 2), equip_perf);
    cache
}

type TencentHeroDetailFetch = (
    String,
    Result<
        (
            TencentHexHeroAugmentPerf,
            TencentHexHeroShoesCore,
            TencentHexHeroEquipPerf,
        ),
        hexhelper_core::DataError,
    >,
);

fn spawn_tencent_hero_detail_fetch(
    join_set: &mut tokio::task::JoinSet<TencentHeroDetailFetch>,
    hero_id: String,
    patch_version: String,
) {
    join_set.spawn(async move {
        let result = tokio::try_join!(
            fetch_hex_station_hero_augment_performance(&hero_id, &patch_version),
            fetch_hex_station_hero_shoes_core(&hero_id, &patch_version),
            fetch_hex_station_hero_equip_perf(&hero_id, 2, &patch_version),
        );
        (hero_id, result)
    });
}

/// 全量同步腾讯国服海克斯站数据：抓取全英雄总榜并并发补全英雄详情，失败英雄保留旧缓存。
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
        let message = "aramhex 大数据尚未就绪，暂不能同步腾讯海克斯站数据".to_string();
        update_tencent_error(app, state, Some(message.clone()));
        return Err(message);
    };
    let hero_ids: Vec<String> = bundle.heroes.keys().cloned().collect();
    let patch = bundle.meta.patch.clone();
    let normalized_patch = normalize_patch_version(&patch);
    let existing = state.current_tencent_cache();
    if !force {
        if let Some(cache) = existing.as_ref().filter(|cache| {
            !cache.hero_ranks.heroes.is_empty()
                && hero_ids
                    .iter()
                    .all(|hero_id| tencent_hero_cache_complete(cache, hero_id))
        }) {
            let modified_age = std::fs::metadata(&state.tencent_cache_path)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok());
            if tencent_cache_within_fresh_window(modified_age) {
                let data_date = cache.hero_ranks.data_date.clone();
                let hero_count = cache.hero_ranks.heroes.len();
                update_tencent_error(app, state, None);
                tracing::info!(
                    "腾讯海克斯站缓存仍在 {TENCENT_CACHE_FRESH_SECS}s 有效期内（{data_date}，{hero_count} 英雄），跳过自动刷新"
                );
                return Ok(TencentSyncOutcome {
                    updated: false,
                    message: format!("腾讯国服 {data_date}：{hero_count} 英雄缓存仍在有效期内"),
                });
            }
        }
    }

    let fetched_at = current_tencent_hex_fetched_at();
    let base_cache = prepare_tencent_cache_for_patch(
        existing.map(|cache| (*cache).clone()).unwrap_or_default(),
        &normalized_patch,
        &fetched_at,
    );
    let targets: Vec<String> = hero_ids
        .iter()
        .filter(|hero_id| force || !tencent_hero_cache_complete(&base_cache, hero_id))
        .cloned()
        .collect();

    let mut cache = base_cache;
    if targets.is_empty() {
        // 没有需要补全的详情时仍需刷新全英雄总榜。
        let ranks = match fetch_hex_station_hero_rank(&patch).await {
            Ok(ranks) => ranks,
            Err(error) => {
                let message = format!("更新腾讯海克斯站数据失败（保留现有缓存）：{error}");
                update_tencent_error(app, state, Some(message.clone()));
                return Err(message);
            }
        };
        let data_date = ranks.data_date.clone();
        let hero_count = ranks.heroes.len();
        cache.hero_ranks = ranks;
        let save_result = {
            let _guard = state.tencent_cache_write_lock.lock().unwrap();
            let saved = save_tencent_hex_cache_atomic(&state.tencent_cache_path, &cache);
            if saved.is_ok() {
                state.install_tencent_cache(cache);
            }
            saved
        };
        if let Err(error) = save_result {
            let message = format!("保存腾讯海克斯站缓存失败：{error}");
            update_tencent_error(app, state, Some(message.clone()));
            return Err(message);
        }
        update_tencent_error(app, state, None);
        emit_status_updated(app, state);
        return Ok(TencentSyncOutcome {
            updated: true,
            message: format!("腾讯国服 {data_date}：{hero_count} 英雄已更新"),
        });
    }

    let ranks = match fetch_hex_station_hero_rank(&patch).await {
        Ok(ranks) => ranks,
        Err(error) => {
            let message = format!("更新腾讯海克斯站数据失败（保留现有缓存）：{error}");
            update_tencent_error(app, state, Some(message.clone()));
            return Err(message);
        }
    };
    let data_date = ranks.data_date.clone();
    let hero_count = ranks.heroes.len();
    cache.hero_ranks = ranks;

    let mut pending = targets.into_iter();
    let mut join_set: tokio::task::JoinSet<TencentHeroDetailFetch> =
        tokio::task::JoinSet::new();
    let concurrency = TENCENT_FETCH_CONCURRENCY.max(1);
    for _ in 0..concurrency {
        let Some(hero_id) = pending.next() else {
            break;
        };
        spawn_tencent_hero_detail_fetch(&mut join_set, hero_id, patch.clone());
    }
    let mut success_count = 0usize;
    let mut failed_count = 0usize;
    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((hero_id, Ok((augments, shoes_core, equip_perf)))) => {
                success_count += 1;
                cache = merge_tencent_hero_detail(
                    cache,
                    &normalized_patch,
                    &hero_id,
                    augments,
                    shoes_core,
                    equip_perf,
                    &fetched_at,
                );
            }
            Ok((hero_id, Err(error))) => {
                failed_count += 1;
                tracing::debug!("腾讯海克斯站英雄 {hero_id} 详情抓取失败: {error}");
            }
            Err(error) => {
                failed_count += 1;
                tracing::debug!("腾讯海克斯站详情抓取任务异常: {error}");
            }
        }
        if let Some(hero_id) = pending.next() {
            spawn_tencent_hero_detail_fetch(&mut join_set, hero_id, patch.clone());
        }
    }
    if success_count == 0 && failed_count > 0 {
        let message = format!(
            "更新腾讯海克斯站数据失败（保留现有缓存）：{failed_count} 个英雄详情全部抓取失败"
        );
        update_tencent_error(app, state, Some(message.clone()));
        return Err(message);
    }
    if failed_count > 0 {
        tracing::warn!("腾讯海克斯站同步部分失败：{failed_count} 个英雄");
    }
    let save_result = {
        let _guard = state.tencent_cache_write_lock.lock().unwrap();
        let saved = save_tencent_hex_cache_atomic(&state.tencent_cache_path, &cache);
        if saved.is_ok() {
            state.install_tencent_cache(cache);
        }
        saved
    };
    if let Err(error) = save_result {
        let message = format!("保存腾讯海克斯站缓存失败：{error}");
        update_tencent_error(app, state, Some(message.clone()));
        return Err(message);
    }
    update_tencent_error(app, state, None);
    emit_status_updated(app, state);
    let mut message = format!("腾讯国服 {data_date}：{hero_count} 英雄已更新");
    if failed_count > 0 {
        message.push_str(&format!("（部分英雄同步失败：{failed_count} 个）"));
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
        .is_some_and(|cache| tencent_hero_cache_complete(cache, hero_id))
    {
        return Ok(());
    }
    let Some(bundle) = state.current_bundle() else {
        return Err("aramhex 大数据尚未就绪".to_string());
    };
    let patch = bundle.meta.patch.clone();
    let normalized_patch = normalize_patch_version(&patch);
    let (augments, shoes_core, equip_perf) = match tokio::try_join!(
        fetch_hex_station_hero_augment_performance(hero_id, &patch),
        fetch_hex_station_hero_shoes_core(hero_id, &patch),
        fetch_hex_station_hero_equip_perf(hero_id, 2, &patch),
    ) {
        Ok(result) => result,
        Err(error) => {
            let message = format!("抓取腾讯英雄 {hero_id} 海克斯站数据失败：{error}");
            tracing::debug!("{message}");
            return Err(message);
        }
    };
    let fetched_at = current_tencent_hex_fetched_at();
    let save_result = {
        let _guard = state.tencent_cache_write_lock.lock().unwrap();
        let latest = state.current_tencent_cache();
        let merged = merge_tencent_hero_detail(
            latest.map(|cache| (*cache).clone()).unwrap_or_default(),
            &normalized_patch,
            hero_id,
            augments,
            shoes_core,
            equip_perf,
            &fetched_at,
        );
        let saved = save_tencent_hex_cache_atomic(&state.tencent_cache_path, &merged);
        if saved.is_ok() {
            state.install_tencent_cache(merged);
        }
        saved
    };
    if let Err(error) = save_result {
        let message = format!("保存腾讯海克斯站缓存失败：{error}");
        tracing::debug!("{message}");
        return Err(message);
    }
    update_tencent_error(app, state, None);
    emit_status_updated(app, state);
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
    prepare_frame_from_matched_with_source(
        bundle,
        matched,
        rects,
        context,
        fallback_slots,
        ItemDataSource::Aramhex,
        None,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_frame_from_matched_with_source(
    bundle: &KnowledgeBundle,
    matched: &[MatchedSlot],
    rects: Vec<PixelRect>,
    context: &LiveMatchContext,
    fallback_slots: Option<&[Option<String>]>,
    card_source: ItemDataSource,
    tencent_cache: Option<&TencentHexCache>,
    tencent_generation: u64,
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

    let hero_info = bundle.heroes.get(&resolved_hero.id);
    let mut win_rate = hero_info.map(|hero| hero.win_rate).unwrap_or(0.0);
    let use_tencent = card_source == ItemDataSource::Tencent;
    let (resolved_hero, ranked) = if use_tencent {
        let cache = tencent_cache;
        if let Some(rank) = cache.and_then(|cache| {
            cache
                .hero_ranks
                .heroes
                .iter()
                .find(|entry| entry.champion_id.trim() == resolved_hero.id)
        }) {
            win_rate = rank.win_rate;
        }
        let perf_entries = cache
            .and_then(|cache| cache.hero_augments.get(&resolved_hero.id))
            .map(|entry| entry.augments.as_slice())
            .unwrap_or(&[]);
        let mut ranked = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        for slot in &ocr_slots {
            let Some(name) = slot.matched_name.as_deref() else {
                continue;
            };
            let augment_id = slot
                .matched_id
                .clone()
                .or_else(|| resolve_augment(bundle, name).map(|resolved| resolved.id));
            let Some(augment_id) = augment_id else {
                continue;
            };
            if !seen_ids.insert(augment_id.clone()) {
                continue;
            }
            let info = bundle.augments.get(&augment_id);
            let perf = perf_entries
                .iter()
                .find(|entry| entry.augment_id.trim() == augment_id);
            let (games, candidate_win_rate, official_tier, lift) = match perf {
                Some(perf) => (
                    perf.sample,
                    perf.win_rate,
                    (!perf.tier.trim().is_empty()).then(|| perf.tier.trim().to_string()),
                    Some(perf.lift),
                ),
                None => (0, 0.0, None, None),
            };
            let wins = (candidate_win_rate * games as f64).round() as u64;
            let wilson = wilson_95(wins, games);
            let mut tags = Vec::new();
            if games < 30 {
                tags.push(Tag::LowSample);
            }
            if games >= 50 && candidate_win_rate < win_rate - 0.04 {
                tags.push(Tag::TrapWarning);
            }
            ranked.push(CandidateScore {
                query: name.to_string(),
                augment_id: augment_id.clone(),
                augment_name: info
                    .map(|augment| augment.name.clone())
                    .unwrap_or_else(|| name.to_string()),
                rarity: info.map(|augment| augment.rarity.clone()).unwrap_or_default(),
                description: info
                    .map(|augment| augment.description.clone())
                    .unwrap_or_default(),
                icon_path: info
                    .map(|augment| augment.icon_path.clone())
                    .unwrap_or_default(),
                match_score: slot.match_score.unwrap_or(1.0),
                all_games: games,
                all_wins: wins,
                all_win_rate: candidate_win_rate,
                all_wilson: wilson,
                top_games: 0,
                top_wins: 0,
                top_win_rate: 0.0,
                top_wilson: 0.0,
                tags,
                official_tier,
                lift,
            });
        }
        ranked.sort_by(|left, right| {
            right
                .all_win_rate
                .total_cmp(&left.all_win_rate)
                .then_with(|| right.all_games.cmp(&left.all_games))
                .then_with(|| right.all_wilson.total_cmp(&left.all_wilson))
                .then_with(|| left.augment_id.cmp(&right.augment_id))
        });
        (resolved_hero, ranked)
    } else {
        let mut unique_candidates: Vec<String> = Vec::new();
        for slot in &ocr_slots {
            if let Some(name) = &slot.matched_name {
                if !unique_candidates.contains(name) {
                    unique_candidates.push(name.clone());
                }
            }
        }
        if unique_candidates.is_empty() {
            (resolved_hero, Vec::new())
        } else {
            rank_candidates(bundle, &resolved_hero.name, &unique_candidates)
                .map_err(|error| format!("胜率排序失败: {error}"))?
        }
    };

    let mut key_parts: Vec<String> = ocr_slots
        .iter()
        .map(|slot| {
            slot.matched_id
                .clone()
                .unwrap_or_else(|| "-".to_string())
        })
        .collect();
    key_parts.push(resolved_hero.id.clone());
    if use_tencent {
        key_parts.push(format!("tencent:{tencent_generation}"));
    }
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
    prepare_frame_from_recognized_with_source(
        bundle,
        recognized,
        context,
        fallback_slots,
        ItemDataSource::Aramhex,
        None,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_frame_from_recognized_with_source(
    bundle: &KnowledgeBundle,
    recognized: &[RecognizedSlot],
    context: &LiveMatchContext,
    fallback_slots: Option<&[Option<String>]>,
    card_source: ItemDataSource,
    tencent_cache: Option<&TencentHexCache>,
    tencent_generation: u64,
) -> Result<PreparedCardFrame, String> {
    let matched = match_slots_to_bundle(bundle, recognized);
    let rects = recognized.iter().map(|slot| slot.rect).collect();
    prepare_frame_from_matched_with_source(
        bundle,
        &matched,
        rects,
        context,
        fallback_slots,
        card_source,
        tencent_cache,
        tencent_generation,
    )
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
    let card_source = *state.card_source.lock().unwrap();
    let (source_label, band_label, data_date) = match card_source {
        ItemDataSource::Aramhex => (
            Some("aramhex-data".to_string()),
            Some("前5%".to_string()),
            Some(snapshot_date(bundle.meta.snapshot_at.as_deref()))
                .filter(|date| !date.is_empty()),
        ),
        ItemDataSource::Tencent => {
            let date = state
                .current_tencent_cache()
                .map(|cache| cache.hero_ranks.data_date.clone())
                .unwrap_or_default();
            (
                Some("腾讯国服".to_string()),
                Some("全分段".to_string()),
                (!date.trim().is_empty()).then_some(date),
            )
        }
    };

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
        source_label,
        band_label,
        data_date,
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
    let card_source = *state.card_source.lock().unwrap();
    let tencent_preview = (card_source == ItemDataSource::Tencent).then_some(("S", 0.052));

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
            official_tier: tencent_preview.map(|(tier, _)| tier.to_string()),
            lift: tencent_preview.map(|(_, lift)| lift),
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
            official_tier: tencent_preview.map(|(_, _)| "A".to_string()),
            lift: tencent_preview.map(|(_, lift)| (lift - 0.01).max(0.0)),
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
            official_tier: tencent_preview.map(|(_, _)| "B".to_string()),
            lift: tencent_preview.map(|(_, lift)| (lift - 0.02).max(0.0)),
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
        source_label: Some(
            match card_source {
                ItemDataSource::Aramhex => "aramhex-data",
                ItemDataSource::Tencent => "腾讯国服",
            }
            .to_string(),
        ),
        band_label: Some(
            match card_source {
                ItemDataSource::Aramhex => "前5%",
                ItemDataSource::Tencent => "全分段",
            }
            .to_string(),
        ),
        data_date: Some("预览".to_string()),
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
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    use hexhelper_capture::{load_image, OnnxOcrEngine};
    use hexhelper_core::{
        load_bundle, AugmentInfo, AugmentStat, BundleMeta, CoreBuild, HeroInfo, HeroItemStat,
        TencentHexAugmentPerf, TencentHexCoreTriple, TencentHexEquipPerf, TencentHexHeroRank,
        TencentHexHeroRanks, TencentHexShoe, TENCENT_HEX_CACHE_SCHEMA_VERSION,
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
        items.insert("3020".to_string(), "法师之靴".to_string());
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

    fn tencent_test_cache() -> TencentHexCache {
        let triple = |items: &[&str], rank: u32, win_rate: f64, pick_rate: f64| {
            TencentHexCoreTriple {
                item_ids: items.iter().map(|id| (*id).to_string()).collect(),
                rank,
                win_rate,
                lift: win_rate - 0.5,
                pick_rate,
                sample: 120_000,
            }
        };
        let equip = |item_id: &str, win_rate: f64, pick_rate: f64| TencentHexEquipPerf {
            item_id: item_id.to_string(),
            win_rate,
            pick_rate,
            sample: 80_000,
            wins: (win_rate * 80_000.0) as u64,
            sample_tag: "高样本".to_string(),
        };
        let mut hero_shoes_core = BTreeMap::new();
        hero_shoes_core.insert(
            "1".to_string(),
            TencentHexHeroShoesCore {
                champion_id: "1".to_string(),
                data_date: "2026-12-19".to_string(),
                triples: vec![
                    triple(&["6655", "3097", "7777"], 1, 0.61, 0.09),
                    triple(&["3089"], 2, 0.60, 0.05),
                    triple(&["3116"], 3, 0.58, 0.02),
                    triple(&["item-0"], 4, 0.57, 0.0199),
                    triple(&["item-1"], 5, 0.56, 0.01),
                    triple(&["item-2"], 6, 0.55, 0.02),
                ],
                shoes: vec![TencentHexShoe {
                    item_id: "3020".to_string(),
                    rank: 1,
                    win_rate: 0.605,
                    lift: 0.02,
                    pick_rate: 0.08,
                    sample: 500_000,
                }],
            },
        );
        let mut hero_equip_perf = BTreeMap::new();
        hero_equip_perf.insert(
            equip_perf_cache_key("1", 2),
            TencentHexHeroEquipPerf {
                champion_id: "1".to_string(),
                item_type: 2,
                data_date: "2026-12-19".to_string(),
                hero_base_win_rate: 0.50,
                entries: vec![
                    equip("3089", 0.60, 0.08),
                    equip("3097", 0.59, 0.07),
                    equip("2530", 0.58, 0.02),
                    equip("7777", 0.57, 0.0199),
                    equip("6655", 0.56, 0.06),
                    equip("item-0", 0.55, 0.05),
                    equip("item-1", 0.54, 0.04),
                    equip("item-2", 0.53, 0.03),
                    equip("item-3", 0.52, 0.02),
                    equip("item-4", 0.51, 0.01),
                    equip("item-5", 0.50, 0.01),
                    // 非成装小件：胜率虚高但必须被过滤。
                    equip("1027", 0.99, 0.50),
                    equip("2003", 0.99, 0.50),
                    equip("3070", 0.99, 0.50),
                ],
            },
        );
        let mut hero_augments = BTreeMap::new();
        hero_augments.insert(
            "1".to_string(),
            TencentHexHeroAugmentPerf {
                champion_id: "1".to_string(),
                data_date: "2026-12-19".to_string(),
                augments: vec![TencentHexAugmentPerf {
                    rank: 1,
                    augment_id: "1001".to_string(),
                    rarity: 3,
                    gain_filter: 1,
                    sample: 20_000,
                    win_rate: 0.58,
                    lift: 0.03,
                    lower: 0.02,
                    upper: 0.04,
                    tier: "S".to_string(),
                }],
            },
        );
        TencentHexCache {
            schema_version: TENCENT_HEX_CACHE_SCHEMA_VERSION,
            patch_version: "16.24".to_string(),
            fetched_at: "2026-12-20T00:00:00Z".to_string(),
            hero_ranks: TencentHexHeroRanks {
                data_date: "2026-12-19".to_string(),
                heroes: vec![TencentHexHeroRank {
                    rank: 1,
                    champion_id: "1".to_string(),
                    tier: "S".to_string(),
                    win_rate: 0.55,
                    wins: 1_000_000,
                    pick_rate: 0.05,
                    recommend_augment_id: "0".to_string(),
                }],
            },
            hero_augments,
            hero_shoes_core,
            hero_equip_perf,
        }
    }

    fn tencent_completed_ids() -> BTreeSet<String> {
        let mut ids: BTreeSet<String> = [
            "6655", "3089", "3116", "3097", "2530", "7777", "3020",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        for index in 0..12 {
            ids.insert(format!("item-{index}"));
        }
        ids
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
        let completed = tencent_completed_ids();
        let payload = build_item_hud_payload_for_source_with_completed(
            &bundle,
            Some(&cache),
            "安妮",
            ItemDataSource::Tencent,
            ItemHudMode::Compact,
            &completed,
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

        // 单件由鞋子榜 + 成装单件榜合并去重；非成装小件被过滤。
        assert_eq!(payload.top10.len(), 10);
        assert_eq!(payload.top10[0].rank, 1);
        assert_eq!(payload.top10[0].name, "法师之靴");
        assert_eq!(payload.top10[1].name, "灭世者的死亡之帽");
        assert_eq!(payload.top10[2].name, "岚切");
        assert_eq!(payload.top10[2].pick_rate, Some(0.07));
        assert_eq!(payload.top10[3].name, "歌之权冠");
        assert_eq!(payload.top10[4].name, "#7777");
        assert!(payload.top10[4].low_share);
        assert_eq!(payload.top10[5].name, "卢登的回声");
        assert!(payload.top10.iter().all(|item| item.games.is_none()));
        assert!(payload
            .top10
            .iter()
            .all(|item| item.pick_rate.is_some() && !item.low_sample));
        assert!(!payload.top10.iter().any(|item| {
            matches!(item.item_id.as_str(), "1027" | "2003" | "3070")
        }));

        // 详情日期为空时回退全英雄总榜日期。
        let mut fallback_date_cache = cache.clone();
        fallback_date_cache.hero_ranks.data_date = "2026-12-20".to_string();
        fallback_date_cache
            .hero_shoes_core
            .get_mut("1")
            .expect("hero shoes cache")
            .data_date
            .clear();
        fallback_date_cache
            .hero_equip_perf
            .get_mut(&equip_perf_cache_key("1", 2))
            .expect("hero equip cache")
            .data_date
            .clear();
        let fallback_date = build_item_hud_payload_for_source_with_completed(
            &bundle,
            Some(&fallback_date_cache),
            "安妮",
            ItemDataSource::Tencent,
            ItemHudMode::Full,
            &completed,
        )
        .expect("fallback date payload");
        assert_eq!(fallback_date.data_date, "2026-12-20");
        assert_eq!(fallback_date.mode, ItemHudMode::Full);

        // 缓存缺失该英雄详情：返回 syncing payload，日期取全英雄总榜日期。
        let mut cache_without_hero = cache.clone();
        cache_without_hero.hero_shoes_core.clear();
        cache_without_hero.hero_equip_perf.clear();
        cache_without_hero.hero_ranks.data_date = "2026-12-21".to_string();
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
    fn merges_tencent_hero_detail_and_resets_on_patch_change() {
        let existing = tencent_test_cache();
        assert!(tencent_hero_cache_complete(&existing, "1"));
        assert!(!tencent_hero_cache_complete(&existing, "2"));

        let augments = TencentHexHeroAugmentPerf {
            champion_id: "2".to_string(),
            data_date: "2026-12-18".to_string(),
            augments: vec![TencentHexAugmentPerf {
                rank: 1,
                augment_id: "1001".to_string(),
                rarity: 3,
                gain_filter: 1,
                sample: 1000,
                win_rate: 0.6,
                lift: 0.05,
                lower: 0.04,
                upper: 0.06,
                tier: "S".to_string(),
            }],
        };
        let shoes_core = TencentHexHeroShoesCore {
            champion_id: "2".to_string(),
            data_date: "2026-12-18".to_string(),
            triples: Vec::new(),
            shoes: Vec::new(),
        };
        let equip_perf = TencentHexHeroEquipPerf {
            champion_id: "2".to_string(),
            item_type: 2,
            data_date: "2026-12-18".to_string(),
            hero_base_win_rate: 0.5,
            entries: Vec::new(),
        };
        let merged = merge_tencent_hero_detail(
            existing,
            "16.24",
            "2",
            augments.clone(),
            shoes_core.clone(),
            equip_perf.clone(),
            "2026-12-20T01:00:00Z",
        );
        assert_eq!(merged.schema_version, TENCENT_HEX_CACHE_SCHEMA_VERSION);
        assert_eq!(merged.patch_version, "16.24");
        assert_eq!(merged.fetched_at, "2026-12-20T01:00:00Z");
        assert!(merged.hero_augments.contains_key("1"));
        assert!(merged.hero_augments.contains_key("2"));
        assert!(merged.hero_shoes_core.contains_key("2"));
        assert!(merged
            .hero_equip_perf
            .contains_key(&equip_perf_cache_key("2", 2)));
        assert!(tencent_hero_cache_complete(&merged, "2"));

        // 补丁切换时旧英雄缓存整体重置，避免跨版本脏数据。
        let reset = merge_tencent_hero_detail(
            merged,
            "16.25",
            "3",
            augments,
            shoes_core,
            equip_perf,
            "2026-12-21T02:00:00Z",
        );
        assert_eq!(reset.patch_version, "16.25");
        assert_eq!(reset.fetched_at, "2026-12-21T02:00:00Z");
        assert!(!reset.hero_augments.contains_key("1"));
        assert!(reset.hero_augments.contains_key("3"));
        assert!(reset.hero_ranks.heroes.is_empty());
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
        let completed = tencent_completed_ids();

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

        let view = build_item_comparison_view_with_completed(
            Some(&bundle),
            Some(&cache),
            Some("安妮"),
            &completed,
        );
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
            official_tier: None,
            lift: None,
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

    #[test]
    fn computes_champ_select_hud_geometry_left_edge_right_fallback_and_clamping() {
        let monitor = WindowRect { x: 0, y: 0, width: 1920, height: 1080 };
        let client = WindowRect { x: 400, y: 100, width: 1280, height: 720 };

        // 1080p 客户端高度 720：按高度等比缩放并贴靠左缘，纵向居中。
        let (w, h, x, y, scale) = compute_champ_select_hud_geometry(client, monitor, 1.0);
        assert_eq!((w, h, x, y), (227, 347, 173, 286));
        assert!((scale - 227.0 / 340.0).abs() < 1e-6);

        // 左侧空间不足时回退到客户端右侧外缘。
        let near_left = WindowRect { x: 100, y: 100, width: 1280, height: 720 };
        let (w, h, x, y, _) = compute_champ_select_hud_geometry(near_left, monitor, 1.0);
        assert_eq!((w, h, x, y), (227, 347, 1380, 286));

        // 高 DPI 下窗口物理尺寸不变，CSS 缩放按 DPI 换算。
        let (_, _, _, _, scale_125) =
            compute_champ_select_hud_geometry(client, monitor, 1.25);
        assert!((scale_125 - (227.0 / 1.25 / 340.0)).abs() < 1e-6);

        // 1080p 客户端：基准 340×520 原尺寸。
        let full_client = WindowRect { x: 600, y: 0, width: 1600, height: 1080 };
        let (w, h, x, y, scale) =
            compute_champ_select_hud_geometry(full_client, monitor, 1.0);
        assert_eq!((w, h, x, y), (340, 520, 260, 280));
        assert!((scale - 1.0).abs() < 1e-6);

        // 小客户端不低于 0.45 最小缩放。
        let tiny = WindowRect { x: 400, y: 0, width: 800, height: 480 };
        let (w, h, _, _, _) = compute_champ_select_hud_geometry(tiny, monitor, 1.0);
        assert_eq!((w, h), (153, 234));

        // 窄显示器上按显示器宽高夹紧缩放，且窗口始终留在显示器内。
        let narrow_monitor = WindowRect { x: 0, y: 0, width: 300, height: 1080 };
        let narrow_client = WindowRect { x: 0, y: 0, width: 300, height: 1080 };
        let (w, h, x, y, _) =
            compute_champ_select_hud_geometry(narrow_client, narrow_monitor, 1.0);
        assert_eq!((w, h, x, y), (300, 459, 0, 310));

        // 非正 DPI 回退 1.0。
        let (_, _, _, _, invalid_dpi) =
            compute_champ_select_hud_geometry(client, monitor, 0.0);
        assert!((invalid_dpi - 227.0 / 340.0).abs() < 1e-6);
    }

    fn champ_select_test_bundle() -> KnowledgeBundle {
        let hero = |id: &str, name: &str, rank: u32, win_rate: f64| HeroInfo {
            id: id.to_string(),
            name: name.to_string(),
            title: String::new(),
            games: 10_000,
            wins: (10_000.0 * win_rate).round() as u64,
            win_rate,
            pick_rate: 0.05,
            rank,
            low_sample: false,
            core_builds: Vec::new(),
        };
        let mut heroes = BTreeMap::new();
        for (id, name, rank, wr) in [
            ("1", "安妮", 1, 0.50),
            ("2", "亚索", 2, 0.56),
            ("3", "拉克丝", 3, 0.54),
            ("4", "盖伦", 4, 0.48),
            ("5", "艾希", 5, 0.47),
            ("6", "布隆", 6, 0.46),
            ("8", "英雄甲", 7, 0.45),
            ("9", "英雄乙", 8, 0.44),
            ("10", "英雄丙", 9, 0.43),
            ("11", "英雄丁", 10, 0.42),
        ] {
            heroes.insert(id.to_string(), hero(id, name, rank, wr));
        }

        let mut augments = BTreeMap::new();
        for (id, name, rarity) in [
            ("9001", "泰坦的坚决", "prismatic"),
            ("9002", "尖端发明家", "gold"),
            ("9003", "大力", "silver"),
            ("9004", "低胜率海克斯", "prismatic"),
        ] {
            augments.insert(
                id.to_string(),
                AugmentInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    rarity: rarity.to_string(),
                    description: String::new(),
                    icon_path: String::new(),
                },
            );
        }
        let mut top_stats = BTreeMap::new();
        for (id, wr, games) in [
            ("9001", 0.62, 5_000),
            ("9002", 0.59, 4_000),
            ("9003", 0.57, 3_000),
            ("9004", 0.52, 2_000),
        ] {
            top_stats.insert(
                id.to_string(),
                AugmentStat {
                    games,
                    wins: (games as f64 * wr).round() as u64,
                    win_rate: wr,
                    low_sample: false,
                },
            );
        }
        let mut top_hero_augments = BTreeMap::new();
        top_hero_augments.insert("1".to_string(), top_stats);

        KnowledgeBundle {
            meta: BundleMeta {
                patch: "16.24".to_string(),
                seq: 1,
                snapshot_at: Some("2026-12-18T01:00:00+08:00".to_string()),
                source_path: "test".to_string(),
                hero_count: heroes.len(),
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
            top_hero_augments,
        }
    }

    fn champ_select_test_cache() -> TencentHexCache {
        let rank = |id: &str, rank: u32, tier: &str, wr: f64, wins: u64| TencentHexHeroRank {
            rank,
            champion_id: id.to_string(),
            tier: tier.to_string(),
            win_rate: wr,
            wins,
            pick_rate: 0.08,
            recommend_augment_id: "0".to_string(),
        };
        let perf = |id: &str, wr: f64, lift: f64, sample: u64, tier: &str| {
            TencentHexAugmentPerf {
                rank: 1,
                augment_id: id.to_string(),
                rarity: 3,
                gain_filter: 0,
                sample,
                win_rate: wr,
                lift,
                lower: wr - 0.01,
                upper: wr + 0.01,
                tier: tier.to_string(),
            }
        };
        let mut hero_augments = BTreeMap::new();
        hero_augments.insert(
            "1".to_string(),
            TencentHexHeroAugmentPerf {
                champion_id: "1".to_string(),
                data_date: "2026-12-19".to_string(),
                augments: vec![
                    perf("9001", 0.61, 0.09, 12_000, "S"),
                    perf("9002", 0.58, 0.05, 8_000, "A"),
                    perf("9003", 0.56, 0.03, 6_000, "B"),
                    perf("9004", 0.50, -0.02, 5_000, "C"),
                ],
            },
        );
        TencentHexCache {
            schema_version: TENCENT_HEX_CACHE_SCHEMA_VERSION,
            patch_version: "16.24".to_string(),
            fetched_at: "2026-12-20T00:00:00Z".to_string(),
            hero_ranks: TencentHexHeroRanks {
                data_date: "2026-12-19".to_string(),
                heroes: vec![
                    rank("1", 5, "S", 0.55, 1_000_000),
                    rank("2", 1, "S", 0.58, 900_000),
                    rank("3", 8, "A", 0.56, 800_000),
                    rank("4", 20, "B", 0.53, 700_000),
                    rank("5", 30, "B", 0.52, 600_000),
                    rank("6", 40, "C", 0.50, 500_000),
                ],
            },
            hero_augments,
            hero_shoes_core: BTreeMap::new(),
            hero_equip_perf: BTreeMap::new(),
        }
    }

    fn champ_select_contains_reroll_text(payload: &ChampSelectHudPayload) -> bool {
        let text = serde_json::to_string(payload).expect("serialize champ select payload");
        ["reroll", "dice", "重随", "骰子"]
            .iter()
            .any(|keyword| text.contains(keyword))
    }

    #[test]
    fn builds_champ_select_payload_from_aramhex_bundle_with_top3_and_top5() {
        let bundle = champ_select_test_bundle();
        let snapshot = ChampSelectSnapshot {
            queue_id: 2400,
            local_champion_id: Some("1".to_string()),
            my_team: vec!["1".to_string()],
            bench_champions: vec![
                "2".to_string(),
                "3".to_string(),
                "4".to_string(),
                "5".to_string(),
                "6".to_string(),
                "7".to_string(),
            ],
            their_team: Vec::new(),
        };
        let payload = build_champ_select_hud_payload_for_source(
            &bundle,
            None,
            &snapshot,
            ItemDataSource::Aramhex,
            false,
        )
        .expect("aramhex champ select payload");
        assert_eq!(payload.source, ItemDataSource::Aramhex);
        assert_eq!(payload.source_label, "aramhex-data");
        assert_eq!(payload.band_label, "前5%");
        assert_eq!(payload.data_date, "2026-12-18");
        assert!(!payload.syncing);
        assert!(!payload.preview);

        let current = payload.current.as_ref().expect("current hero");
        assert_eq!(current.champion_id, "1");
        assert_eq!(current.name, "安妮");
        assert_eq!(current.tier, "T1");
        assert_eq!(current.rank, 1);
        assert!((current.win_rate - 0.50).abs() < 1e-9);
        assert!(current.is_current);

        assert_eq!(payload.bench.len(), 5);
        assert!(payload.bench.iter().all(|row| !row.is_current));
        let names: Vec<&str> = payload.bench.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["亚索", "拉克丝", "盖伦", "艾希", "布隆"]);
        assert!((payload.bench[0].win_rate_delta - 0.06).abs() < 1e-9);
        assert!((payload.bench[4].win_rate_delta + 0.04).abs() < 1e-9);

        assert_eq!(payload.augment_previews.len(), 3);
        assert_eq!(payload.augment_previews[0].augment_id, "9001");
        assert_eq!(payload.augment_previews[0].name, "泰坦的坚决");
        assert_eq!(payload.augment_previews[0].rarity, "prismatic");
        assert!((payload.augment_previews[0].win_rate_delta - 0.12).abs() < 1e-9);
        assert_eq!(payload.augment_previews[2].name, "大力");
        assert!(!champ_select_contains_reroll_text(&payload));

        // 缺少当前英雄时返回 None，由调用方隐藏 HUD。
        let empty_current = ChampSelectSnapshot {
            local_champion_id: None,
            ..snapshot
        };
        assert!(build_champ_select_hud_payload_for_source(
            &bundle,
            None,
            &empty_current,
            ItemDataSource::Aramhex,
            false,
        )
        .is_none());
    }

    #[test]
    fn builds_champ_select_payload_from_tencent_cache_with_name_completion() {
        let bundle = champ_select_test_bundle();
        let cache = champ_select_test_cache();
        let snapshot = ChampSelectSnapshot {
            queue_id: 2400,
            local_champion_id: Some("1".to_string()),
            my_team: Vec::new(),
            bench_champions: vec![
                "2".to_string(),
                "3".to_string(),
                "4".to_string(),
                "5".to_string(),
                "6".to_string(),
            ],
            their_team: Vec::new(),
        };
        let payload = build_champ_select_hud_payload_for_source(
            &bundle,
            Some(&cache),
            &snapshot,
            ItemDataSource::Tencent,
            false,
        )
        .expect("tencent champ select payload");
        assert_eq!(payload.source, ItemDataSource::Tencent);
        assert_eq!(payload.source_label, "腾讯国服");
        assert_eq!(payload.band_label, "全分段");
        assert_eq!(payload.data_date, "2026-12-19");
        assert!(!payload.syncing);
        assert!(!champ_select_contains_reroll_text(&payload));

        let current = payload.current.expect("current hero");
        // 腾讯评分返回的名称是 champion_id，需用 bundle 补全中文名与官方评级。
        assert_eq!(current.name, "安妮");
        assert_eq!(current.tier, "S");
        assert_eq!(current.rank, 5);
        assert!((current.win_rate - 0.55).abs() < 1e-9);
        assert!(current.games > 1_000_000);

        assert_eq!(payload.bench.len(), 5);
        let names: Vec<&str> = payload.bench.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["亚索", "拉克丝", "盖伦", "艾希", "布隆"]);
        assert!((payload.bench[0].win_rate_delta - 0.03).abs() < 1e-9);
        assert!(payload.bench.iter().all(|row| row.name != row.champion_id));

        assert_eq!(payload.augment_previews.len(), 3);
        assert_eq!(payload.augment_previews[0].augment_id, "9001");
        assert_eq!(payload.augment_previews[0].name, "泰坦的坚决");
        assert_eq!(payload.augment_previews[0].rarity, "prismatic");
        assert_eq!(payload.augment_previews[0].tier, "S");
        assert!((payload.augment_previews[0].lift - 0.09).abs() < 1e-9);
        assert_eq!(payload.augment_previews[2].name, "大力");

        // 缓存缺失或为空时返回同步中占位（仍用 bundle 补全英雄名）。
        let syncing = build_champ_select_hud_payload_for_source(
            &bundle,
            None,
            &snapshot,
            ItemDataSource::Tencent,
            false,
        )
        .expect("syncing payload");
        assert!(syncing.syncing);
        assert_eq!(syncing.current.expect("placeholder").name, "安妮");
        assert!(syncing.bench.is_empty());

        let mut empty_cache = cache.clone();
        empty_cache.hero_ranks.heroes.clear();
        let empty_payload = build_champ_select_hud_payload_for_source(
            &bundle,
            Some(&empty_cache),
            &snapshot,
            ItemDataSource::Tencent,
            false,
        )
        .expect("empty rank payload");
        assert!(empty_payload.syncing);

        // 总榜缺少当前英雄时用 bundle 兜底合成基准，仍能给出备选席。
        let mut missing_current = cache.clone();
        missing_current
            .hero_ranks
            .heroes
            .retain(|entry| entry.champion_id != "1");
        let fallback = build_champ_select_hud_payload_for_source(
            &bundle,
            Some(&missing_current),
            &snapshot,
            ItemDataSource::Tencent,
            false,
        )
        .expect("bundle fallback current");
        assert!(!fallback.syncing);
        let fallback_current = fallback.current.expect("fallback current");
        assert_eq!(fallback_current.name, "安妮");
        assert_eq!(fallback_current.tier, "T1");
    }

    #[test]
    fn prepares_tencent_card_frame_with_official_tier_and_lift() {
        let mut bundle = bundle_with_augments(&[
            ("1388", "无限循环往复"),
            ("1030", "尤里卡"),
            ("1048", "珠光护手"),
        ]);
        bundle.heroes.insert(
            "99".to_string(),
            HeroInfo {
                id: "99".to_string(),
                name: "拉克丝".to_string(),
                title: String::new(),
                games: 10_000,
                wins: 5_000,
                win_rate: 0.50,
                pick_rate: 0.0,
                rank: 1,
                low_sample: false,
                core_builds: Vec::new(),
            },
        );
        let mut cache = champ_select_test_cache();
        cache.hero_ranks.heroes.push(TencentHexHeroRank {
            rank: 3,
            champion_id: "99".to_string(),
            tier: "A".to_string(),
            win_rate: 0.55,
            wins: 550_000,
            pick_rate: 0.08,
            recommend_augment_id: "0".to_string(),
        });
        cache.hero_augments.insert(
            "99".to_string(),
            TencentHexHeroAugmentPerf {
                champion_id: "99".to_string(),
                data_date: "2026-12-19".to_string(),
                augments: vec![
                    TencentHexAugmentPerf {
                        rank: 1,
                        augment_id: "1388".to_string(),
                        rarity: 3,
                        gain_filter: 0,
                        sample: 1_200,
                        win_rate: 0.62,
                        lift: 0.09,
                        lower: 0.60,
                        upper: 0.64,
                        tier: "S".to_string(),
                    },
                    TencentHexAugmentPerf {
                        rank: 2,
                        augment_id: "1048".to_string(),
                        rarity: 3,
                        gain_filter: 0,
                        sample: 900,
                        win_rate: 0.58,
                        lift: 0.05,
                        lower: 0.56,
                        upper: 0.60,
                        tier: "A".to_string(),
                    },
                    TencentHexAugmentPerf {
                        rank: 3,
                        augment_id: "1030".to_string(),
                        rarity: 2,
                        gain_filter: 0,
                        sample: 20,
                        win_rate: 0.54,
                        lift: 0.01,
                        lower: 0.40,
                        upper: 0.60,
                        tier: "B".to_string(),
                    },
                ],
            },
        );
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
                raw_text: "尤里卡".to_string(),
                ocr_confidence: 0.98,
                resolved: resolve_augment(&bundle, "尤里卡"),
            },
            MatchedSlot {
                slot: 1,
                raw_text: "珠光护手".to_string(),
                ocr_confidence: 0.98,
                resolved: resolve_augment(&bundle, "珠光护手"),
            },
            MatchedSlot {
                slot: 2,
                raw_text: "无限循环往复".to_string(),
                ocr_confidence: 0.98,
                resolved: resolve_augment(&bundle, "无限循环往复"),
            },
        ];
        let rects = vec![
            PixelRect { x: 0, y: 0, width: 10, height: 10 },
            PixelRect { x: 20, y: 0, width: 10, height: 10 },
            PixelRect { x: 40, y: 0, width: 10, height: 10 },
        ];
        let frame = prepare_frame_from_matched_with_source(
            &bundle,
            &matched,
            rects,
            &context,
            None,
            ItemDataSource::Tencent,
            Some(&cache),
            7,
        )
        .expect("tencent card frame");
        assert!((frame.hero.win_rate - 0.55).abs() < 1e-9);
        assert!(frame.combo_key.ends_with("|tencent:7"));
        assert_eq!(frame.ranked.len(), 3);
        assert_eq!(frame.ranked[0].augment_id, "1388");
        assert_eq!(frame.ranked[0].augment_name, "无限循环往复");
        assert_eq!(frame.ranked[0].official_tier.as_deref(), Some("S"));
        assert!((frame.ranked[0].lift.expect("lift") - 0.09).abs() < 1e-9);
        assert_eq!(frame.ranked[0].top_games, 0);
        assert_eq!(frame.ranked[1].augment_id, "1048");
        assert_eq!(frame.ranked[1].official_tier.as_deref(), Some("A"));
        assert_eq!(frame.ranked[2].augment_id, "1030");
        assert!(frame.ranked[2].tags.contains(&Tag::LowSample));

        // 腾讯源缺少该英雄海克斯详情时仍保留卡牌，但无官方评级/提升字段。
        let mut missing = cache;
        missing.hero_augments.remove("99");
        let bare = prepare_frame_from_matched_with_source(
            &bundle,
            &matched,
            vec![
                PixelRect { x: 0, y: 0, width: 10, height: 10 },
                PixelRect { x: 20, y: 0, width: 10, height: 10 },
                PixelRect { x: 40, y: 0, width: 10, height: 10 },
            ],
            &context,
            None,
            ItemDataSource::Tencent,
            Some(&missing),
            8,
        )
        .expect("tencent frame without perf");
        assert_eq!(bare.ranked.len(), 3);
        assert!(bare.ranked.iter().all(|cand| cand.official_tier.is_none()));
        assert!(bare.ranked.iter().all(|cand| cand.lift.is_none()));
        assert!(bare.combo_key.ends_with("|tencent:8"));
    }

    #[test]
    fn preview_champ_select_payload_is_static_for_both_sources() {
        for source in [ItemDataSource::Aramhex, ItemDataSource::Tencent] {
            let payload = preview_champ_select_hud_payload(source);
            assert_eq!(payload.source, source);
            assert!(payload.preview);
            assert!(!payload.syncing);
            assert_eq!(payload.data_date, "预览");
            let current = payload.current.as_ref().expect("preview current");
            assert_eq!(current.name, "安妮");
            assert!(current.is_current);
            assert_eq!(payload.bench.len(), 5);
            assert_eq!(payload.augment_previews.len(), 3);
            assert!(!champ_select_contains_reroll_text(&payload));
            if source == ItemDataSource::Aramhex {
                assert_eq!(payload.source_label, "aramhex-data");
                assert_eq!(payload.band_label, "前5%");
                assert!(payload.augment_previews.iter().all(|row| row.tier.is_empty()));
                assert!(payload.augment_previews.iter().all(|row| row.lift == 0.0));
            } else {
                assert_eq!(payload.source_label, "腾讯国服");
                assert_eq!(payload.band_label, "全分段");
                assert!(payload.augment_previews.iter().all(|row| !row.tier.is_empty()));
                assert!(payload.augment_previews.iter().all(|row| row.lift > 0.0));
            }
        }
    }
}
