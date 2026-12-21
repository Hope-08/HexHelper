use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hexhelper_capture::{
    band_fingerprint, capture_screen_rect, center_frame_signature, client_area_from_hwnd,
    cursor_screen_pos, enable_per_monitor_v2, find_lol_window, fingerprint_diff, is_blank_frame,
    is_lol_foreground, layout_path, offer_gate, probe_shop_open, recognize_auto,
    recognize_offer_band, recognized_from_auto, ClientArea, LayoutConfig, PixelRect,
    RecognizedSlot, ShopGate, XcapFrameCapturer, FINGERPRINT_REUSE_DIFF,
};
use hexhelper_core::{equip_perf_cache_key, resolve_hero, ItemDataSource, KnowledgeBundle};
use hexhelper_lol_api::{
    extract_game_mode, is_aram_mayhem, GameStateSource, LiveClientApiSource, LiveMatchContext,
    ReadOnlyLcuSource,
};
use image::RgbaImage;
use tauri::{AppHandle, Manager};

use crate::service::{
    build_item_hud_payload, bundle_item_icon_names, check_and_sync_all, clear_item_hud,
    emit_status_updated, ensure_ocr_engines, fetch_single_tencent_hero, hide_champ_select_hud,
    hide_hud, hide_hud_immediate, hide_item_hud, hide_item_hud_immediate, item_hud_icon_names,
    item_hud_mode_key, item_source_key, position_champ_select_hud, position_champ_select_preview,
    position_hud_above_cards, prepare_frame_from_recognized_with_source, publish_cards_to_hud,
    publish_champ_select_hud, publish_item_hud, update_watcher_status, PreparedCardFrame,
};
use crate::state::AppState;
use crate::win32_ext::{find_lcu_client_window_rect, lower_current_thread_priority};

const DATA_CHECK_INTERVAL_SECS: u64 = 6 * 3600;
const DATA_RETRY_INTERVAL_SECS: u64 = 5 * 60;
/// 腾讯全量同步失败后拉长重试间隔，避免反复抓取全部英雄持续触发接口 WAF。
const TENCENT_RETRY_INTERVAL_SECS: u64 = 3600;
/// 单个英雄按需补抓失败后的重试冷却，避免卡在永久「同步中」。
const TENCENT_HERO_RETRY_SECS: u64 = 60;
const IDLE_POLL_MS: u64 = 1500;
const HEARTBEAT_POLL_MS: u64 = 300;
const ACTIVE_POLL_MS: u64 = 220;
const AI_DEBOUNCE_MS: u64 = 400;
const ACTIVITY_WINDOW_SECS: u64 = 10;
const POST_PICK_FAST_MS: u64 = 4500;
const OCR_RETRY_BACKOFF_MS: u64 = 450;
const OCR_IDLE_BACKOFF_MS: u64 = 1200;
/// 门禁连续零匹配时的退避，避免误通过场景持续跑 OCR。
const OCR_ZERO_MATCH_ACTIVE_MS: u64 = 1500;
const OCR_ZERO_MATCH_IDLE_MS: u64 = 3000;
const FORCED_OCR_ACTIVE_MS: u64 = 2500;
const FORCED_OCR_IDLE_MS: u64 = 5000;
/// 无布局/整帧路径的独立 OCR 节流：活跃约 1.2s、空闲 5s。
const FULL_FRAME_OCR_ACTIVE_MS: u64 = 1200;
const FULL_FRAME_OCR_IDLE_MS: u64 = 5000;
const VISIBLE_RECHECK_MS: u64 = 400;
const SIGNATURE_REUSE_MS: u64 = 10_000;
const CONFIRM_READS: u8 = 2;
const HIDE_MISSES: u8 = 3;
const HIDE_GRACE_MS: u64 = 1500;
const SHOP_CONFIRM_READS: u8 = 3;
const SHOP_HIDE_MISSES: u8 = 2;
/// 商店探测的轻量轮询间隔；商店打开后和 OCR 退避期间都按该间隔探测，避免显隐延迟。
const SHOP_POLL_MS: u64 = 120;
const CONTEXT_POLL_MS: u64 = 500;
const CONTEXT_STALE_MS: u64 = 2500;
/// 选人阶段只读 LCU 轮询间隔。
const CHAMP_SELECT_POLL_MS: u64 = 1000;
const BAND_MARGIN: f64 = 0.06;
/// 新一组选卡替换上一组时，上一组至少稳定显示该时长才允许补记选择，避免重随误记。
const REPLACED_OFFER_MIN_STABLE_MS: u64 = 1400;
/// 消失点击推断：标题上方 / 下方允许范围（占客户区高度）与横向槽位范围系数。
const CURSOR_ABOVE_TITLE_FRACTION: f64 = 0.10;
const CURSOR_BELOW_TITLE_FRACTION: f64 = 0.22;
const CURSOR_SLOT_X_RATIO: f64 = 0.70;

#[derive(Clone)]
struct DisplayedSelection {
    combo_key: String,
    slot_names: Vec<Option<String>>,
    slot_rects: Vec<PixelRect>,
    client_area: ClientArea,
    last_cursor: Option<(i32, i32)>,
    shown_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FingerprintSource {
    Band,
    FullFrame,
}

struct BandMemo {
    fingerprint: [u8; 64],
    at: Instant,
    recognized: Vec<RecognizedSlot>,
    source: FingerprintSource,
    layout: Option<LayoutConfig>,
    slot_count: usize,
}

impl BandMemo {
    fn reusable(
        &self,
        fingerprint: &[u8; 64],
        source: FingerprintSource,
        layout: Option<&LayoutConfig>,
        expected_slot_count: Option<usize>,
        now: Instant,
    ) -> bool {
        now.duration_since(self.at) < Duration::from_millis(SIGNATURE_REUSE_MS)
            && self.source == source
            && self.layout.as_ref() == layout
            && expected_slot_count.is_none_or(|count| self.slot_count == count)
            && fingerprint_diff(&self.fingerprint, fingerprint) <= FINGERPRINT_REUSE_DIFF
    }
}

#[derive(Clone)]
pub(crate) struct ProbeBand {
    pub(crate) layout: LayoutConfig,
    pub(crate) origin_x: u32,
    pub(crate) origin_y: u32,
}

pub(crate) struct ProbeFrame {
    pub(crate) client_area: ClientArea,
    pub(crate) image: RgbaImage,
    pub(crate) band: Option<ProbeBand>,
    pub(crate) full_frame: bool,
}

pub(crate) struct CaptureProbe {
    pub(crate) frame: Option<ProbeFrame>,
    pub(crate) client_area: ClientArea,
    pub(crate) shop_gate: ShopGate,
}

struct WatchState {
    displayed: Option<DisplayedSelection>,
    miss_streak: u8,
    hud_hidden_by_focus: bool,
    focus_paused: bool,
    active_until: Option<Instant>,
    last_level: u64,
    was_dead: bool,
    preferred_slot_count: Option<usize>,
    last_forced_ocr_at: Option<Instant>,
    backoff_until: Option<Instant>,
    last_gate_active_slots: u8,
    ocr_zero_match_streak: u32,
    zero_match_until: Option<Instant>,
    suppress_disappear_inference: bool,
    memo: Option<BandMemo>,
    pending_combo: Option<(String, u8)>,
    last_good_at: Option<Instant>,
    shop_open: bool,
    shop_hits: u8,
    shop_misses: u8,
    shop_last_gate: Option<ShopGate>,
    item_payload_key: Option<String>,
    tencent_fetch_key: Option<String>,
    tencent_fetch_at: Option<Instant>,
    icon_hero: Option<String>,
    icons_warmed_patch: Option<String>,
    champ_select_key: Option<String>,
    champ_select_shown: bool,
    champ_select_fetch_key: Option<String>,
    champ_select_fetch_at: Option<Instant>,
}

impl WatchState {
    fn new() -> Self {
        Self {
            displayed: None,
            miss_streak: 0,
            hud_hidden_by_focus: false,
            focus_paused: false,
            active_until: None,
            last_level: 0,
            was_dead: false,
            preferred_slot_count: None,
            last_forced_ocr_at: None,
            backoff_until: None,
            last_gate_active_slots: 0,
            ocr_zero_match_streak: 0,
            zero_match_until: None,
            suppress_disappear_inference: false,
            memo: None,
            pending_combo: None,
            last_good_at: None,
            shop_open: false,
            shop_hits: 0,
            shop_misses: 0,
            shop_last_gate: None,
            item_payload_key: None,
            tencent_fetch_key: None,
            tencent_fetch_at: None,
            icon_hero: None,
            icons_warmed_patch: None,
            champ_select_key: None,
            champ_select_shown: false,
            champ_select_fetch_key: None,
            champ_select_fetch_at: None,
        }
    }

    fn reset_shop(&mut self) {
        self.shop_open = false;
        self.shop_hits = 0;
        self.shop_misses = 0;
        self.shop_last_gate = None;
        self.item_payload_key = None;
    }

    /// 连续命中/未命中去抖；连续命中还必须锁定同一处搜索框几何，
    /// 返回商店开关状态是否发生变化。
    fn update_shop_state(&mut self, gate: ShopGate) -> bool {
        if gate.passed {
            self.shop_misses = 0;
            let same_box = self
                .shop_last_gate
                .is_some_and(|previous| gate.matches_same_box(&previous));
            if same_box {
                self.shop_hits = self.shop_hits.saturating_add(1);
            } else {
                self.shop_hits = 1;
            }
            self.shop_last_gate = Some(gate);
            if !self.shop_open && self.shop_hits >= SHOP_CONFIRM_READS {
                self.shop_open = true;
                return true;
            }
        } else {
            self.shop_hits = 0;
            self.shop_last_gate = None;
            self.shop_misses = self.shop_misses.saturating_add(1);
            if self.shop_open && self.shop_misses >= SHOP_HIDE_MISSES {
                self.shop_open = false;
                return true;
            }
        }
        false
    }

    fn clear_transient(&mut self) {
        self.miss_streak = 0;
        self.active_until = None;
        self.backoff_until = None;
        self.last_gate_active_slots = 0;
        self.ocr_zero_match_streak = 0;
        self.zero_match_until = None;
        self.suppress_disappear_inference = false;
        self.memo = None;
        self.pending_combo = None;
        self.last_good_at = None;
        self.last_forced_ocr_at = None;
    }

    fn reset_zero_match_backoff(&mut self) {
        self.ocr_zero_match_streak = 0;
        self.zero_match_until = None;
    }

    fn reset_match(&mut self) {
        self.clear_transient();
        self.reset_shop();
        self.tencent_fetch_key = None;
        self.tencent_fetch_at = None;
        self.icon_hero = None;
        self.last_level = 0;
        self.was_dead = false;
        self.preferred_slot_count = None;
        self.hud_hidden_by_focus = false;
        self.focus_paused = false;
    }
}

enum Attempt {
    Skipped,
    Failed(String),
    Ready {
        recognized: Vec<RecognizedSlot>,
        prepared: PreparedCardFrame,
        from_cache: bool,
    },
}

fn item_hud_preview_active(state: &AppState) -> bool {
    state.item_hud_preview_active.load(Ordering::SeqCst)
}

fn item_hud_payload_key(base_key: &str, preview_seq: u64) -> String {
    format!("{base_key}|{preview_seq}")
}

fn clear_champ_select(app: &AppHandle, state: &AppState, watch: &mut WatchState) {
    if watch.champ_select_shown || watch.champ_select_key.is_some() {
        hide_champ_select_hud(app);
    }
    let _ = state;
    watch.champ_select_key = None;
    watch.champ_select_shown = false;
    watch.champ_select_fetch_key = None;
    watch.champ_select_fetch_at = None;
}

async fn poll_champ_select(
    app: &AppHandle,
    state: &AppState,
    bundle: &KnowledgeBundle,
    lcu: &ReadOnlyLcuSource,
    watch: &mut WatchState,
) {
    let phase = match lcu.get_gameflow_phase().await {
        Ok(phase) => phase,
        Err(_) => {
            clear_champ_select(app, state, watch);
            return;
        }
    };
    if phase != "ChampSelect" {
        clear_champ_select(app, state, watch);
        return;
    }
    let snapshot = match lcu.get_champ_select_snapshot().await {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::debug!("读取 LCU 选人快照失败: {error}");
            return;
        }
    };
    let game_mode = match lcu.get_gameflow_session().await {
        Ok(session) => extract_game_mode(&session),
        Err(_) => String::new(),
    };
    if !is_aram_mayhem(snapshot.queue_id, &game_mode) {
        clear_champ_select(app, state, watch);
        return;
    }
    let Some(current_id) = snapshot
        .local_champion_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        clear_champ_select(app, state, watch);
        return;
    };

    let source = *state.champ_select_source.lock().unwrap();
    let tencent_generation = state.tencent_generation.load(Ordering::SeqCst);
    if source == ItemDataSource::Tencent {
        let cache_missing = state.current_tencent_cache().is_none_or(|cache| {
            !cache.hero_augments.contains_key(current_id)
                || !cache.hero_shoes_core.contains_key(current_id)
                || !cache
                    .hero_equip_perf
                    .contains_key(&equip_perf_cache_key(current_id, 2))
        });
        if cache_missing && !state.tencent_syncing.load(Ordering::SeqCst) {
            let attempt_key = format!("{current_id}|{tencent_generation}");
            let retry_due = watch.champ_select_fetch_at.is_none_or(|at| {
                at.elapsed() >= Duration::from_secs(TENCENT_HERO_RETRY_SECS)
            });
            if watch.champ_select_fetch_key.as_deref() != Some(&attempt_key) || retry_due {
                watch.champ_select_fetch_key = Some(attempt_key);
                watch.champ_select_fetch_at = Some(Instant::now());
                let app_clone = app.clone();
                let state_clone = state.clone();
                let hero_id = current_id.to_string();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) =
                        fetch_single_tencent_hero(&app_clone, &state_clone, &hero_id).await
                    {
                        tracing::debug!("选人阶段按需抓取腾讯英雄数据失败: {error}");
                    }
                });
            }
        }
    }

    let key = if source == ItemDataSource::Tencent {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            snapshot.queue_id,
            current_id,
            snapshot.bench_champions.join(","),
            item_source_key(source),
            tencent_generation,
            bundle.meta.patch,
            game_mode,
            state.tencent_error.lock().unwrap().is_some()
        )
    } else {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            snapshot.queue_id,
            current_id,
            snapshot.bench_champions.join(","),
            item_source_key(source),
            tencent_generation,
            bundle.meta.patch,
            game_mode
        )
    };
    if watch.champ_select_key.as_deref() != Some(&key) {
        if publish_champ_select_hud(app, state, bundle, &snapshot) {
            watch.champ_select_key = Some(key);
            watch.champ_select_shown = true;
        } else {
            watch.champ_select_key = None;
            watch.champ_select_shown = false;
            hide_champ_select_hud(app);
        }
    } else if watch.champ_select_shown && !position_champ_select_hud(app) {
        position_champ_select_preview(app);
    }
    if watch.champ_select_shown {
        let hero_label = bundle
            .heroes
            .get(current_id)
            .map(|hero| hero.name.as_str())
            .unwrap_or(current_id);
        update_watcher_status(app, state, "active", format!("选人阶段 · {hero_label}"));
    }
}

/// 任意升级或新一次阵亡都开启短时高频监听窗口，覆盖 21 级/K/DA/Pentakill 等额外选卡与连续排队选卡。
fn pick_activity_reason(
    prev_level: u64,
    level: u64,
    was_dead: bool,
    is_dead: bool,
) -> Option<String> {
    let leveled_up = level > prev_level && level > 0;
    let died = is_dead && !was_dead;
    match (leveled_up, died) {
        (true, true) => Some(format!("升级 L{prev_level}→L{level}+阵亡")),
        (true, false) => Some(format!("升级 L{prev_level}→L{level}")),
        (false, true) => Some("阵亡".to_string()),
        (false, false) => None,
    }
}

/// 启动后台自动更新协程：启动时立即预热 OCR，3 秒后 + 每 6 小时轻量探测 latest.json 热更新。
pub fn spawn_background_tasks(app: AppHandle) {
    let app_for_sync = app.clone();
    let state = app.state::<AppState>().inner().clone();
    tauri::async_runtime::spawn(async move {
        // 先预热本地 OCR 模型，避免刚启动就进游戏时首帧识卡多等几百毫秒。
        let _ = ensure_ocr_engines(&state).await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        loop {
            let mut bundle_failed = false;
            if let Err(error) = check_and_sync_all(&app_for_sync, &state, false).await {
                state.set_bundle_error(format!("大数据自动更新失败：{error}"));
                emit_status_updated(&app_for_sync, &state);
                tracing::debug!("后台检查胜率库跳过: {error}");
                bundle_failed = true;
            }
            let tencent_failed = state.tencent_error.lock().unwrap().is_some();
            let interval = if bundle_failed {
                DATA_RETRY_INTERVAL_SECS
            } else if tencent_failed {
                TENCENT_RETRY_INTERVAL_SECS
            } else {
                DATA_CHECK_INTERVAL_SECS
            };
            tokio::time::sleep(Duration::from_secs(interval)).await;
        }
    });

    let app_for_watch = app.clone();
    tauri::async_runtime::spawn(async move {
        run_match_watcher(app_for_watch).await;
    });
}

fn xcap_probe(layout: Option<LayoutConfig>) -> Result<Option<ProbeFrame>, String> {
    let capturer = XcapFrameCapturer::new().map_err(|error| error.to_string())?;
    let frame = capturer
        .capture_with_area()
        .map_err(|error| error.to_string())?;
    if is_blank_frame(&frame.image) {
        tracing::debug!("WGC 截到空白帧，跳过本轮识别");
        return Ok(None);
    }
    Ok(Some(ProbeFrame {
        client_area: frame.client_area,
        image: frame.image,
        band: layout.map(|layout| ProbeBand {
            layout,
            origin_x: 0,
            origin_y: 0,
        }),
        full_frame: true,
    }))
}

/// 已学习布局时只截 GDI 标题带；未学习布局时仅在允许整帧探测（选卡活跃期/已有 HUD）才回退整帧。
/// 有布局但标题带截取失败时，整帧仍附带原布局（origin 0,0），保证门禁与标题带 OCR 继续工作。
pub(crate) fn capture_probe(
    layout_dir: &Path,
    allow_full_frame: bool,
) -> Result<CaptureProbe, String> {
    enable_per_monitor_v2().map_err(|error| error.to_string())?;
    let hwnd = find_lol_window().map_err(|error| error.to_string())?;
    let area = client_area_from_hwnd(hwnd).map_err(|error| error.to_string())?;

    let shop_gate = match probe_shop_open(&area) {
        Ok(gate) => gate,
        Err(error) => {
            tracing::debug!("商店视觉探测失败: {error}");
            ShopGate::rejected()
        }
    };

    let mut loaded_layout: Option<LayoutConfig> = None;
    let layout_file = layout_path(layout_dir, area.width, area.height);
    if layout_file.is_file() {
        match LayoutConfig::load(&layout_file) {
            Ok(layout) => {
                if let Some(band) = layout.offer_band_bounds(area.width, area.height, BAND_MARGIN) {
                    let screen_x = area.screen_x + band.x as i32;
                    let screen_y = area.screen_y + band.y as i32;
                    match capture_screen_rect(screen_x, screen_y, band.width, band.height) {
                        Ok(image) if !is_blank_frame(&image) => {
                            return Ok(CaptureProbe {
                                frame: Some(ProbeFrame {
                                    client_area: area,
                                    image,
                                    band: Some(ProbeBand {
                                        layout: layout.clone(),
                                        origin_x: band.x,
                                        origin_y: band.y,
                                    }),
                                    full_frame: false,
                                }),
                                client_area: area,
                                shop_gate,
                            });
                        }
                        Ok(_) => tracing::debug!("GDI 标题带截到空白帧，回退整窗截屏"),
                        Err(error) => {
                            tracing::debug!("GDI 标题带截屏失败，回退整窗截屏: {error}")
                        }
                    }
                }
                loaded_layout = Some(layout);
            }
            Err(error) => tracing::debug!("布局文件读取失败，回退整帧自动识别: {error}"),
        }
    }

    if !allow_full_frame {
        return Ok(CaptureProbe {
            frame: None,
            client_area: area,
            shop_gate,
        });
    }
    let frame = match capture_screen_rect(area.screen_x, area.screen_y, area.width, area.height) {
        Ok(image) if !is_blank_frame(&image) => Some(ProbeFrame {
            client_area: area,
            image,
            band: loaded_layout.map(|layout| ProbeBand {
                layout,
                origin_x: 0,
                origin_y: 0,
            }),
            full_frame: true,
        }),
        Ok(_) => {
            tracing::debug!("GDI 整帧截到空白帧，回退 WGC 截屏");
            xcap_probe(loaded_layout)?
        }
        Err(error) => {
            tracing::debug!("GDI 整帧截屏失败，回退 WGC 截屏: {error}");
            xcap_probe(loaded_layout)?
        }
    };
    let client_area = frame.as_ref().map(|frame| frame.client_area).unwrap_or(area);
    Ok(CaptureProbe {
        frame,
        client_area,
        shop_gate,
    })
}

fn probe_shop_only() -> Option<(ClientArea, ShopGate)> {
    enable_per_monitor_v2().ok()?;
    let hwnd = find_lol_window().ok()?;
    let area = client_area_from_hwnd(hwnd).ok()?;
    let shop_gate = match probe_shop_open(&area) {
        Ok(gate) => gate,
        Err(error) => {
            tracing::debug!("商店视觉探测失败: {error}");
            ShopGate::rejected()
        }
    };
    Some((area, shop_gate))
}

fn sync_item_hud(
    app: &AppHandle,
    state: &AppState,
    watch: &mut WatchState,
    bundle: &KnowledgeBundle,
    context: &LiveMatchContext,
    detected_shop_gate: ShopGate,
    client_area: &ClientArea,
) {
    let shop_changed = watch.update_shop_state(detected_shop_gate);
    if item_hud_preview_active(state) {
        return;
    }
    let item_enabled = state.item_hud_enabled.load(Ordering::SeqCst);
    let always_show = state.item_hud_always_show.load(Ordering::SeqCst);
    if !item_enabled {
        if watch.item_payload_key.is_some() {
            hide_item_hud(app);
        }
        watch.item_payload_key = None;
        return;
    }
    let should_show = watch.shop_open || always_show;
    if should_show {
        let item_source = *state.item_source.lock().unwrap();
        let item_mode = *state.item_hud_mode.lock().unwrap();
        let tencent_generation = state.tencent_generation.load(Ordering::SeqCst);
        let base_key = if item_source == ItemDataSource::Tencent {
            let tencent_error_flag = state.tencent_error.lock().unwrap().is_some();
            format!(
                "{}|{}|{}|{}|{}|{}|{}",
                bundle.meta.patch,
                bundle.meta.seq,
                context.hero.as_deref().unwrap_or(""),
                item_source_key(item_source),
                item_hud_mode_key(item_mode),
                tencent_generation,
                tencent_error_flag
            )
        } else {
            format!(
                "{}|{}|{}|{}|{}|{}",
                bundle.meta.patch,
                bundle.meta.seq,
                context.hero.as_deref().unwrap_or(""),
                item_source_key(item_source),
                item_hud_mode_key(item_mode),
                tencent_generation
            )
        };
        let payload_key = item_hud_payload_key(
            &base_key,
            state.item_hud_preview_seq.load(Ordering::SeqCst),
        );
        if shop_changed || watch.item_payload_key.as_deref() != Some(&payload_key) {
            if publish_item_hud(app, state, bundle, context, client_area) {
                // 发布时会取消预览并递增 seq，按发布后的最新 seq 记录 key，
                // 避免下一轮因 key 不匹配而无限重发。
                watch.item_payload_key = Some(item_hud_payload_key(
                    &base_key,
                    state.item_hud_preview_seq.load(Ordering::SeqCst),
                ));
            } else {
                watch.item_payload_key = None;
            }
        }
    } else if watch.item_payload_key.is_some() {
        hide_item_hud(app);
        watch.item_payload_key = None;
    }
}

async fn run_match_watcher(app: AppHandle) {
    let state = app.state::<AppState>().inner().clone();
    let live_source = LiveClientApiSource::new().ok();
    let lcu_source = ReadOnlyLcuSource::with_default_lockfile();
    let _ = enable_per_monitor_v2();

    let mut watch = WatchState::new();
    let mut context_cache: Option<(LiveMatchContext, Instant)> = None;
    let mut next_context_at = Instant::now();
    let mut next_champ_select_at = Instant::now();

    loop {
        if !state.auto_detect.load(Ordering::SeqCst) {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
            }
            if !item_hud_preview_active(&state)
                && (watch.item_payload_key.is_some() || watch.shop_open)
            {
                hide_item_hud(&app);
            }
            clear_champ_select(&app, &state, &mut watch);
            watch.reset_match();
            update_watcher_status(&app, &state, "paused", "已暂停");
            tokio::time::sleep(Duration::from_millis(1200)).await;
            continue;
        }

        let card_hud_enabled = state.card_hud_enabled.load(Ordering::SeqCst);
        let Some(bundle) = state.current_bundle() else {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
            }
            if !item_hud_preview_active(&state)
                && (watch.item_payload_key.is_some() || watch.shop_open)
            {
                hide_item_hud(&app);
            }
            clear_champ_select(&app, &state, &mut watch);
            watch.reset_match();
            update_watcher_status(&app, &state, "syncing", "正在加载大数据…");
            tokio::time::sleep(Duration::from_millis(2000)).await;
            continue;
        };

        // 知识库就绪后一次性后台预热全部核心/单件装备图标，避免首次开商店时等待联网下载。
        let icon_warm_key = format!("{}|{}", bundle.meta.patch, bundle.meta.seq);
        if watch.icons_warmed_patch.as_deref() != Some(&icon_warm_key) {
            watch.icons_warmed_patch = Some(icon_warm_key);
            let names = bundle_item_icon_names(&bundle);
            if !names.is_empty() {
                let store = state.item_icons.clone();
                tauri::async_runtime::spawn(async move {
                    for chunk in names.chunks(48) {
                        store.resolve(chunk.to_vec()).await;
                    }
                });
            }
        }

        let poll_now = Instant::now();
        if poll_now >= next_context_at {
            let fetched = match live_source.as_ref() {
                Some(source) => source.fetch_state().await.ok(),
                None => None,
            };
            context_cache = match fetched {
                Some(context) => Some((context, poll_now)),
                None => context_cache.filter(|(_, fetched_at)| {
                    fetched_at.elapsed() < Duration::from_millis(CONTEXT_STALE_MS)
                }),
            };
            next_context_at = poll_now + Duration::from_millis(CONTEXT_POLL_MS);
        }

        let Some((context, _)) = context_cache.as_ref() else {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
            }
            if !item_hud_preview_active(&state)
                && (watch.item_payload_key.is_some() || watch.shop_open)
            {
                hide_item_hud(&app);
            }
            watch.reset_match();

            let champ_enabled = state.champ_select_hud_enabled.load(Ordering::SeqCst);
            if champ_enabled {
                let poll_now = Instant::now();
                if poll_now >= next_champ_select_at
                    && find_lcu_client_window_rect().is_some()
                {
                    next_champ_select_at = poll_now + Duration::from_millis(CHAMP_SELECT_POLL_MS);
                    poll_champ_select(&app, &state, &bundle, &lcu_source, &mut watch).await;
                } else if find_lcu_client_window_rect().is_none() {
                    clear_champ_select(&app, &state, &mut watch);
                }
            } else {
                clear_champ_select(&app, &state, &mut watch);
            }
            if !watch.champ_select_shown {
                update_watcher_status(&app, &state, "idle", "等待进入海克斯大乱斗");
            }
            let sleep_ms = if champ_enabled {
                CHAMP_SELECT_POLL_MS.min(IDLE_POLL_MS)
            } else {
                IDLE_POLL_MS
            };
            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
            continue;
        };

        // 一旦检测到局内上下文（2999 接口恢复），立即隐藏选人 HUD。
        clear_champ_select(&app, &state, &mut watch);

        if !context.supports_augments() {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
            }
            if !item_hud_preview_active(&state)
                && (watch.item_payload_key.is_some() || watch.shop_open)
            {
                hide_item_hud(&app);
            }
            watch.reset_match();
            update_watcher_status(
                &app,
                &state,
                "sleep",
                format!(
                    "当前模式不支持海克斯强化（{}），已暂停识别",
                    context.game_mode
                ),
            );
            tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
            continue;
        }

        // 记录最近英雄供主控台双源对照；离开对局时保留不清空。
        if let Some(hero) = context
            .hero
            .as_deref()
            .map(str::trim)
            .filter(|hero| !hero.is_empty())
        {
            *state.last_hero.lock().unwrap() = Some(hero.to_string());
        }

        let hero_display = context.hero.as_deref().unwrap_or("对局中");
        let match_key = format!("{}|{}", hero_display, context.enemies.join(","));
        let reset = {
            let mut tracker = state.picked.lock().unwrap();
            let reset =
                tracker.observe_match(&match_key, context.game_time_secs, &context.picked_augments);
            if reset {
                state.ai_cache.lock().unwrap().clear();
            }
            reset
        };
        if reset {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
            }
            if !item_hud_preview_active(&state) {
                clear_item_hud(&app);
            }
            watch.reset_match();
        }

        // 英雄确认后即后台预热该英雄核心/单件装备图标，打开商店时直接从本地缓存秒开。
        let item_source = *state.item_source.lock().unwrap();
        let card_source = *state.card_source.lock().unwrap();
        let tencent_generation = state.tencent_generation.load(Ordering::SeqCst);
        let icon_hero_key = format!(
            "{}|{}|{}",
            context.hero.as_deref().unwrap_or(""),
            item_source_key(item_source),
            tencent_generation
        );
        if watch.icon_hero.as_deref() != Some(&icon_hero_key) {
            watch.icon_hero = Some(icon_hero_key);
            if let Some(payload) = build_item_hud_payload(&state, &bundle, context) {
                let names = item_hud_icon_names(&payload);
                if !names.is_empty() {
                    let store = state.item_icons.clone();
                    tauri::async_runtime::spawn(async move {
                        store.resolve(names).await;
                    });
                }
            }
        }

        // 装备或海克斯 HUD 选择腾讯国服且缓存缺该英雄时后台按需单抓，失败后按冷却重试。
        let wants_tencent = item_source == ItemDataSource::Tencent
            || card_source == ItemDataSource::Tencent;
        if wants_tencent {
            if let Some(hero_id) = context
                .hero
                .as_deref()
                .and_then(|hero| resolve_hero(&bundle, hero))
                .map(|resolved| resolved.id)
            {
                let cache_missing = state.current_tencent_cache().is_none_or(|cache| {
                    (item_source == ItemDataSource::Tencent
                        && (!cache.hero_shoes_core.contains_key(&hero_id)
                            || !cache
                                .hero_equip_perf
                                .contains_key(&equip_perf_cache_key(&hero_id, 2))))
                        || (card_source == ItemDataSource::Tencent
                            && !cache.hero_augments.contains_key(&hero_id))
                });
                if cache_missing && !state.tencent_syncing.load(Ordering::SeqCst) {
                    let attempt_key = format!("{hero_id}|{tencent_generation}");
                    let retry_due = watch.tencent_fetch_at.is_none_or(|at| {
                        at.elapsed() >= Duration::from_secs(TENCENT_HERO_RETRY_SECS)
                    });
                    if watch.tencent_fetch_key.as_deref() != Some(&attempt_key) || retry_due {
                        watch.tencent_fetch_key = Some(attempt_key);
                        watch.tencent_fetch_at = Some(Instant::now());
                        let app_clone = app.clone();
                        let state_clone = state.clone();
                        let hero_id_clone = hero_id.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(error) = fetch_single_tencent_hero(
                                &app_clone,
                                &state_clone,
                                &hero_id_clone,
                            )
                            .await
                            {
                                tracing::debug!("按需抓取腾讯英雄装备数据失败: {error}");
                            }
                        });
                    }
                }
            }
        }

        let activity_reason = pick_activity_reason(
            watch.last_level,
            context.level,
            watch.was_dead,
            context.is_dead,
        );
        if context.level > 0 {
            watch.last_level = context.level;
        }
        watch.was_dead = context.is_dead;
        let now = Instant::now();
        if let Some(reason) = activity_reason {
            watch.active_until = Some(now + Duration::from_secs(ACTIVITY_WINDOW_SECS));
            watch.memo = None;
            watch.pending_combo = None;
            watch.backoff_until = None;
            watch.reset_zero_match_backoff();
            tracing::debug!(
                "开启选卡监听窗口: reason={reason} level={} dead={}",
                context.level,
                context.is_dead
            );
        }

        update_watcher_status(&app, &state, "active", format!("对局中 · {hero_display}"));

        // 前台门闸：切出游戏立即隐藏 HUD 并停止截屏，切回时再恢复。
        if !is_lol_foreground() {
            if watch.displayed.is_some() && !watch.hud_hidden_by_focus {
                hide_hud_immediate(&app);
                watch.hud_hidden_by_focus = true;
            }
            if !item_hud_preview_active(&state) {
                hide_item_hud_immediate(&app);
            }
            watch.reset_shop();
            watch.focus_paused = true;
            watch.active_until = None;
            watch.memo = None;
            watch.pending_combo = None;
            watch.backoff_until = None;
            watch.reset_zero_match_backoff();
            watch.miss_streak = 0;
            tokio::time::sleep(Duration::from_millis(if watch.displayed.is_some() {
                ACTIVE_POLL_MS
            } else {
                HEARTBEAT_POLL_MS
            }))
            .await;
            continue;
        }

        if watch.focus_paused {
            watch.focus_paused = false;
            let now = Instant::now();
            watch.active_until = Some(now + Duration::from_secs(ACTIVITY_WINDOW_SECS));
            watch.memo = None;
            watch.pending_combo = None;
            watch.backoff_until = None;
            watch.reset_zero_match_backoff();
            if watch.hud_hidden_by_focus && card_hud_enabled {
                let restore = find_lol_window()
                    .ok()
                    .and_then(|hwnd| client_area_from_hwnd(hwnd).ok());
                if let (Some(selection), Some(area)) = (watch.displayed.as_mut(), restore) {
                    let rects = selection.slot_rects.clone();
                    let _ = position_hud_above_cards(&app, &area, &rects);
                    selection.client_area = area;
                    watch.hud_hidden_by_focus = false;
                    tracing::debug!("切回游戏：恢复 HUD 显示");
                }
            }
        }

        if let Some(selection) = watch.displayed.as_mut() {
            if let Some(pos) = cursor_screen_pos() {
                selection.last_cursor = Some(pos);
            }
        }

        let now = Instant::now();
        let ocr_backoff_active = watch
            .backoff_until
            .is_some_and(|until| now < until);
        if !ocr_backoff_active {
            watch.backoff_until = None;
        }
        let shop_fast_poll =
            watch.displayed.is_none() && (watch.shop_open || watch.shop_hits > 0);
        if ocr_backoff_active || shop_fast_poll {
            let probed = tokio::task::spawn_blocking(probe_shop_only).await;
            if let Ok(Some((area, shop_gate))) = probed {
                sync_item_hud(
                    &app,
                    &state,
                    &mut watch,
                    bundle.as_ref(),
                    context,
                    shop_gate,
                    &area,
                );
            }
            let wait = if ocr_backoff_active {
                watch
                    .backoff_until
                    .map(|until| until.saturating_duration_since(Instant::now()))
                    .unwrap_or_default()
                    .min(Duration::from_millis(SHOP_POLL_MS))
            } else {
                Duration::from_millis(SHOP_POLL_MS)
            };
            tokio::time::sleep(wait).await;
            continue;
        }
        let active = watch.active_until.is_some_and(|until| now < until);
        let allow_full_frame = card_hud_enabled && (active || watch.displayed.is_some());

        let started = Instant::now();
        let layout_dir = state.layout_dir.clone();
        let capture = match tokio::task::spawn_blocking(move || {
            capture_probe(&layout_dir, allow_full_frame)
        })
        .await
        {
            Ok(Ok(capture)) => capture,
            Ok(Err(error)) => {
                tracing::debug!("截屏失败: {error}");
                tokio::time::sleep(Duration::from_millis(ACTIVE_POLL_MS)).await;
                continue;
            }
            Err(error) => {
                tracing::debug!("截屏任务异常: {error}");
                tokio::time::sleep(Duration::from_millis(ACTIVE_POLL_MS)).await;
                continue;
            }
        };

        sync_item_hud(
            &app,
            &state,
            &mut watch,
            bundle.as_ref(),
            context,
            capture.shop_gate,
            &capture.client_area,
        );
        if watch.displayed.is_none() && (watch.shop_open || watch.shop_hits > 0) {
            tokio::time::sleep(Duration::from_millis(SHOP_POLL_MS)).await;
            continue;
        }

        if !card_hud_enabled {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
            }
            watch.clear_transient();
            watch.miss_streak = 0;
            watch.hud_hidden_by_focus = false;
            tokio::time::sleep(Duration::from_millis(HEARTBEAT_POLL_MS)).await;
            continue;
        }

        let Some(probe) = capture.frame else {
            tokio::time::sleep(Duration::from_millis(HEARTBEAT_POLL_MS)).await;
            continue;
        };
        let full_frame = probe.full_frame;
        let (fingerprint, gate, fingerprint_source, current_layout) = if full_frame {
            let gate = probe.band.as_ref().map(|band| {
                offer_gate(
                    &probe.image,
                    &band.layout,
                    band.origin_x,
                    band.origin_y,
                    probe.client_area.width,
                    probe.client_area.height,
                )
            });
            let layout = probe.band.as_ref().map(|band| band.layout.clone());
            (
                center_frame_signature(&probe.image),
                gate,
                FingerprintSource::FullFrame,
                layout,
            )
        } else if let Some(band) = probe.band.as_ref() {
            let gate = offer_gate(
                &probe.image,
                &band.layout,
                band.origin_x,
                band.origin_y,
                probe.client_area.width,
                probe.client_area.height,
            );
            (
                band_fingerprint(&probe.image),
                Some(gate),
                FingerprintSource::Band,
                Some(band.layout.clone()),
            )
        } else {
            (
                center_frame_signature(&probe.image),
                None,
                FingerprintSource::FullFrame,
                None,
            )
        };
        if let Some(gate) = gate {
            if gate.active_slots > watch.last_gate_active_slots {
                watch.reset_zero_match_backoff();
            }
            watch.last_gate_active_slots = gate.active_slots;
        } else {
            watch.last_gate_active_slots = 0;
        }
        // 无布局/无法门禁判断时 gate=None 不再视为通过，必须走带最小间隔的强制 OCR。
        let gate_passed = gate.is_some_and(|gate| gate.passed);
        let verifying_visible = watch.displayed.is_some() || watch.pending_combo.is_some();

        let now = Instant::now();
        let pending_confirmation = watch.pending_combo.is_some();
        let zero_backoff_active = !pending_confirmation
            && watch
                .zero_match_until
                .is_some_and(|until| now < until);
        let force_ocr = if gate_passed {
            false
        } else if pending_confirmation {
            // 二次确认必须来自连续两次独立 OCR。
            true
        } else if full_frame {
            let interval_ms = if active || watch.displayed.is_some() {
                FULL_FRAME_OCR_ACTIVE_MS
            } else {
                FULL_FRAME_OCR_IDLE_MS
            };
            match watch.last_forced_ocr_at {
                Some(at) => now.duration_since(at) >= Duration::from_millis(interval_ms),
                None => true,
            }
        } else if watch.displayed.is_some() {
            // 已显示 HUD 时门禁失败不能直接当成卡片消失（白色/银色卡可能门禁误判），
            // 用指纹缓存保活，仅在画面变化后限频复核。
            match watch.last_forced_ocr_at {
                Some(at) => now.duration_since(at) >= Duration::from_millis(VISIBLE_RECHECK_MS),
                None => true,
            }
        } else {
            let interval_ms = if active {
                FORCED_OCR_ACTIVE_MS
            } else {
                FORCED_OCR_IDLE_MS
            };
            match watch.last_forced_ocr_at {
                Some(at) => now.duration_since(at) >= Duration::from_millis(interval_ms),
                None => true,
            }
        };
        let allow_gate_fast_path = gate_passed && !zero_backoff_active;
        let expected_slot_count = gate
            .filter(|gate| gate.passed && matches!(gate.slot_count, 3 | 4))
            .map(|gate| gate.slot_count as usize);
        // 待确认组合时不复用缓存，保证二次确认来自两次独立 OCR。
        let cached = if (allow_gate_fast_path || verifying_visible) && !pending_confirmation {
            watch
                .memo
                .as_ref()
                .filter(|memo| {
                    memo.reusable(
                        &fingerprint,
                        fingerprint_source,
                        current_layout.as_ref(),
                        expected_slot_count,
                        now,
                    )
                })
                .map(|memo| memo.recognized.clone())
        } else {
            None
        };

        let fallback_slots: Option<Vec<Option<String>>> = watch
            .displayed
            .as_ref()
            .map(|selection| selection.slot_names.clone());
        let tencent_cache = state.current_tencent_cache();

        let attempt = if let Some(recognized) = cached {
            match prepare_frame_from_recognized_with_source(
                &bundle,
                &recognized,
                context,
                fallback_slots.as_deref(),
                card_source,
                tencent_cache.as_deref(),
                tencent_generation,
            ) {
                Ok(prepared) => Attempt::Ready {
                    recognized,
                    prepared,
                    from_cache: true,
                },
                Err(error) => Attempt::Failed(format!("组装推荐失败: {error}")),
            }
        } else if !allow_gate_fast_path && !force_ocr {
            Attempt::Skipped
        } else {
            if force_ocr {
                watch.last_forced_ocr_at = Some(now);
                tracing::debug!(
                    "门禁未通过，执行兜底 OCR: gate={:?} active={}",
                    gate,
                    active
                );
            }
            let (rec_engine, det_engine) = match ensure_ocr_engines(&state).await {
                Ok(engines) => engines,
                Err(error) => {
                    update_watcher_status(
                        &app,
                        &state,
                        "paused",
                        format!("识别引擎未就绪：{error}"),
                    );
                    tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
                    continue;
                }
            };
            let layout_dir_task = state.layout_dir.clone();
            let bundle_task = bundle.clone();
            let context_task = (*context).clone();
            let fallback_task = fallback_slots.clone();
            let tencent_cache_task = tencent_cache.clone();
            let band_task = probe.band.clone();
            // 门禁胜出的槽位数优先，另一布局仍由 recognize_offer_band 回退尝试。
            let preferred_slots = expected_slot_count.or(watch.preferred_slot_count);
            let image_task = probe.image.clone();
            let client_area = probe.client_area;
            let result = tokio::task::spawn_blocking(move || {
                lower_current_thread_priority();
                let recognized = match band_task {
                    Some(band) => recognize_offer_band(
                        rec_engine.as_ref(),
                        &image_task,
                        band.origin_x,
                        band.origin_y,
                        client_area.width,
                        client_area.height,
                        &band.layout,
                        &bundle_task,
                        preferred_slots,
                    )
                    .map_err(|error| format!("标题带识卡失败: {error}"))?,
                    None => {
                        let auto = recognize_auto(
                            rec_engine.as_ref(),
                            det_engine.as_deref(),
                            &image_task,
                            &layout_dir_task,
                            &bundle_task,
                        )
                        .map_err(|error| format!("整帧识卡失败: {error}"))?;
                        recognized_from_auto(&auto)
                    }
                };
                let prepared = prepare_frame_from_recognized_with_source(
                    &bundle_task,
                    &recognized,
                    &context_task,
                    fallback_task.as_deref(),
                    card_source,
                    tencent_cache_task.as_deref(),
                    tencent_generation,
                )?;
                Ok::<_, String>((recognized, prepared))
            })
            .await;
            match result {
                Ok(Ok((recognized, prepared))) => Attempt::Ready {
                    recognized,
                    prepared,
                    from_cache: false,
                },
                Ok(Err(error)) => Attempt::Failed(error),
                Err(error) => Attempt::Failed(format!("识卡任务异常: {error}")),
            }
        };

        let elapsed_ms = started.elapsed().as_millis() as u64;
        let mut ocr_fresh = false;
        let (full_ready, prepared) = match attempt {
            Attempt::Skipped => (false, None),
            Attempt::Failed(error) => {
                ocr_fresh = true;
                watch.memo = None;
                tracing::debug!("识卡失败: elapsed={elapsed_ms}ms {error}");
                (false, None)
            }
            Attempt::Ready {
                recognized,
                prepared,
                from_cache,
            } => {
                let matched = prepared
                    .ocr_slots
                    .iter()
                    .filter(|slot| slot.matched_name.is_some())
                    .count();
                let slot_count = prepared.ocr_slots.len();
                let required_matched = if slot_count == 4 { 3 } else { 2 };
                let full = matches!(slot_count, 3 | 4)
                    && matched >= required_matched
                    && prepared.ranked.len() >= 2;
                if !from_cache {
                    ocr_fresh = true;
                    if matched == 0 {
                        watch.ocr_zero_match_streak =
                            watch.ocr_zero_match_streak.saturating_add(1);
                        let backoff_ms = if active {
                            OCR_ZERO_MATCH_ACTIVE_MS
                        } else {
                            OCR_ZERO_MATCH_IDLE_MS
                        };
                        watch.zero_match_until = Some(now + Duration::from_millis(backoff_ms));
                        tracing::debug!(
                            "OCR 零匹配，提高退避: streak={} backoff={}ms",
                            watch.ocr_zero_match_streak,
                            backoff_ms
                        );
                    } else {
                        watch.reset_zero_match_backoff();
                    }
                }
                if full && !from_cache {
                    watch.memo = Some(BandMemo {
                        fingerprint,
                        at: now,
                        recognized: recognized.clone(),
                        source: fingerprint_source,
                        layout: current_layout.clone(),
                        slot_count,
                    });
                } else if !full {
                    watch.memo = None;
                }
                if !full {
                    tracing::debug!(
                        "识卡匹配不足: elapsed={elapsed_ms}ms matched={matched} slots={:?}",
                        prepared
                            .ocr_slots
                            .iter()
                            .map(|slot| (slot.slot, slot.raw_text.as_str(), slot.matched_name.as_deref()))
                            .collect::<Vec<_>>()
                    );
                    (false, None)
                } else {
                    (true, Some(prepared))
                }
            }
        };

        if let (true, Some(prepared)) = (full_ready, prepared) {
            watch.miss_streak = 0;
            watch.backoff_until = None;
            watch.reset_zero_match_backoff();
            let same_combo = watch
                .displayed
                .as_ref()
                .is_some_and(|selection| selection.combo_key == prepared.combo_key);
            if same_combo {
                watch.pending_combo = None;
                watch.suppress_disappear_inference = false;
                watch.last_good_at = Some(Instant::now());
                watch.preferred_slot_count = Some(prepared.ocr_slots.len());
                if let Some(selection) = watch.displayed.as_mut() {
                    selection.client_area = probe.client_area;
                    selection.slot_rects = prepared.rects.clone();
                }
                if watch.hud_hidden_by_focus {
                    let _ = position_hud_above_cards(&app, &probe.client_area, &prepared.rects);
                    watch.hud_hidden_by_focus = false;
                }
            } else {
                let confirmed = match watch.pending_combo.take() {
                    Some((key, count)) if key == prepared.combo_key => {
                        let next = count.saturating_add(1);
                        if next < CONFIRM_READS {
                            watch.pending_combo = Some((key, next));
                            false
                        } else {
                            true
                        }
                    }
                    _ => {
                        watch.pending_combo = Some((prepared.combo_key.clone(), 1));
                        watch.suppress_disappear_inference = true;
                        false
                    }
                };
                if confirmed {
                    watch.suppress_disappear_inference = false;
                    let slot_count = prepared.ocr_slots.len();
                    let slot_names: Vec<Option<String>> = prepared
                        .ocr_slots
                        .iter()
                        .map(|slot| slot.matched_name.clone())
                        .collect();
                    let cursor = cursor_screen_pos();
                    if let Some(previous) = watch.displayed.as_ref() {
                        if let Some(inferred) = infer_pick_when_offer_replaced(
                            previous,
                            &slot_names,
                            cursor.or(previous.last_cursor),
                        ) {
                            state.picked.lock().unwrap().mark(&inferred);
                            tracing::debug!("新一组选卡出现，记录上一组选择: {inferred}");
                        }
                    }
                    let combo_key = prepared.combo_key.clone();
                    let ranked_count = prepared.ranked.len();
                    let next_selection = DisplayedSelection {
                        combo_key: combo_key.clone(),
                        slot_names,
                        slot_rects: prepared.rects.clone(),
                        client_area: probe.client_area,
                        last_cursor: cursor,
                        shown_at: Instant::now(),
                    };
                    let picked_list = state.picked.lock().unwrap().list();
                    publish_cards_to_hud(
                        &app,
                        &state,
                        bundle.clone(),
                        prepared,
                        &probe.client_area,
                        picked_list,
                        elapsed_ms,
                        AI_DEBOUNCE_MS,
                    );
                    watch.displayed = Some(next_selection);
                    watch.pending_combo = None;
                    watch.preferred_slot_count = Some(slot_count);
                    watch.last_good_at = Some(Instant::now());
                    watch.hud_hidden_by_focus = false;
                    tracing::debug!(
                        "发布 HUD: combo={combo_key} ranked={ranked_count} slots={slot_count} elapsed={elapsed_ms}ms"
                    );
                } else if watch.displayed.is_some() {
                    watch.miss_streak = watch.miss_streak.saturating_add(1);
                }
            }
            tokio::time::sleep(Duration::from_millis(ACTIVE_POLL_MS)).await;
            continue;
        }

        watch.pending_combo = None;
        if watch.displayed.is_some() {
            watch.miss_streak = watch.miss_streak.saturating_add(1);
            let grace_elapsed = watch
                .last_good_at
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(HIDE_GRACE_MS));
            if watch.miss_streak >= HIDE_MISSES && grace_elapsed {
                let skip_inference = watch.suppress_disappear_inference;
                if let Some(previous) = watch.displayed.take() {
                    tracing::debug!("选卡界面消失：隐藏 HUD combo={}", previous.combo_key);
                    if skip_inference {
                        tracing::debug!(
                            "pending_combo 未确认，跳过选卡消失点击推断 combo={}",
                            previous.combo_key
                        );
                    } else {
                        let cursor = cursor_screen_pos().or(previous.last_cursor);
                        if let Some(inferred) = infer_picked_from_cursor(&previous, cursor) {
                            state.picked.lock().unwrap().mark(&inferred);
                            tracing::debug!("选卡消失推断已选海克斯: {inferred}");
                        }
                    }
                }
                hide_hud(&app);
                watch.clear_transient();
                watch.hud_hidden_by_focus = false;
                let now = Instant::now();
                // 选完后立即保留数秒快速窗口，捕获连续排队或额外奖励选卡。
                watch.active_until = Some(now + Duration::from_millis(POST_PICK_FAST_MS));
                watch.last_forced_ocr_at = Some(now);
                watch.reset_zero_match_backoff();
                tokio::time::sleep(Duration::from_millis(ACTIVE_POLL_MS)).await;
                continue;
            }
            tokio::time::sleep(Duration::from_millis(ACTIVE_POLL_MS)).await;
            continue;
        }

        if ocr_fresh {
            let backoff_ms = if watch.ocr_zero_match_streak > 0 {
                if active {
                    OCR_ZERO_MATCH_ACTIVE_MS
                } else {
                    OCR_ZERO_MATCH_IDLE_MS
                }
            } else if active {
                OCR_RETRY_BACKOFF_MS
            } else {
                OCR_IDLE_BACKOFF_MS
            };
            watch.backoff_until = Some(Instant::now() + Duration::from_millis(backoff_ms));
            watch.memo = None;
        }
        let still_active = watch
            .active_until
            .is_some_and(|until| Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(if still_active {
            ACTIVE_POLL_MS
        } else {
            HEARTBEAT_POLL_MS
        }))
        .await;
    }
}

/// 新一组候选与上一组完全不重叠且上一组已稳定显示、光标位于收紧后的卡片区域时，补记一次已选海克斯。
fn infer_pick_when_offer_replaced(
    previous: &DisplayedSelection,
    next_names: &[Option<String>],
    cursor: Option<(i32, i32)>,
) -> Option<String> {
    if previous.shown_at.elapsed() < Duration::from_millis(REPLACED_OFFER_MIN_STABLE_MS) {
        return None;
    }
    let overlaps = previous.slot_names.iter().flatten().any(|old_name| {
        next_names
            .iter()
            .flatten()
            .any(|new_name| new_name == old_name)
    });
    if overlaps {
        return None;
    }
    infer_picked_from_cursor(previous, cursor)
}

/// 选卡界面消失瞬间，根据只读鼠标光标坐标推断玩家点击了哪个海克斯卡片。
fn infer_picked_from_cursor(
    sel: &DisplayedSelection,
    cursor: Option<(i32, i32)>,
) -> Option<String> {
    let (mx, my) = cursor?;
    if sel.slot_rects.is_empty() || sel.slot_names.is_empty() {
        return None;
    }
    let area = sel.client_area;
    let rel_x = mx - area.screen_x;
    let rel_y = my - area.screen_y;
    if rel_x < 0
        || rel_y < 0
        || rel_x > area.width as i32
        || rel_y > area.height as i32
    {
        return None;
    }

    // 卡片区域收窄到标题上方 10%H、下方 22%H，排除卡片下方刷新按钮区。
    let min_title_y = sel.slot_rects.iter().map(|r| r.y as i32).min().unwrap_or(0);
    let max_title_y = sel
        .slot_rects
        .iter()
        .map(|r| (r.y + r.height) as i32)
        .max()
        .unwrap_or(area.height as i32);
    let band_top = min_title_y - (area.height as f64 * CURSOR_ABOVE_TITLE_FRACTION) as i32;
    let band_bottom = max_title_y + (area.height as f64 * CURSOR_BELOW_TITLE_FRACTION) as i32;
    if rel_y < band_top || rel_y > band_bottom {
        return None;
    }

    let mut centers: Vec<(usize, i32)> = sel
        .slot_rects
        .iter()
        .enumerate()
        .map(|(idx, rect)| {
            (
                idx,
                rect.x as i32 + (rect.width as i32) / 2,
            )
        })
        .collect();
    centers.sort_by_key(|&(_, cx)| cx);
    let min_center_gap = centers
        .windows(2)
        .map(|pair| (pair[1].1 - pair[0].1).max(0))
        .filter(|gap| *gap > 0)
        .min();

    let mut best_idx: Option<(usize, i32)> = None;
    for (idx, rect) in sel.slot_rects.iter().enumerate() {
        let cx = rect.x as i32 + (rect.width as i32) / 2;
        let dist = (rel_x - cx).abs();
        // 横向限制在槽位宽度附近，且不超过相邻槽半间距，避免点到刷新按钮中间时误判中间卡。
        let slot_limit = (rect.width as f64 * CURSOR_SLOT_X_RATIO).max(12.0);
        let max_x_dist = match min_center_gap {
            Some(gap) => slot_limit.min(gap as f64 / 2.0),
            None => slot_limit,
        } as i32;
        if dist <= max_x_dist && best_idx.is_none_or(|(_, prev)| dist < prev) {
            best_idx = Some((idx, dist));
        }
    }

    let (idx, _) = best_idx?;
    sel.slot_names.get(idx).and_then(|name| name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_picked_augment_from_cursor_position_near_card() {
        let sel = DisplayedSelection {
            combo_key: "test".to_string(),
            slot_names: vec![
                Some("无限循环往复".to_string()),
                Some("尤里卡".to_string()),
                Some("珠光护手".to_string()),
            ],
            slot_rects: vec![
                PixelRect { x: 520, y: 460, width: 240, height: 48 },
                PixelRect { x: 840, y: 460, width: 240, height: 48 },
                PixelRect { x: 1160, y: 460, width: 240, height: 48 },
            ],
            client_area: ClientArea {
                screen_x: 0,
                screen_y: 0,
                width: 1920,
                height: 1080,
                window_x: 0,
                window_y: 0,
                window_width: 1920,
                window_height: 1080,
            },
            last_cursor: None,
            shown_at: Instant::now(),
        };
        assert_eq!(
            infer_picked_from_cursor(&sel, Some((950, 560))).as_deref(),
            Some("尤里卡")
        );
        assert_eq!(
            infer_picked_from_cursor(&sel, Some((630, 510))).as_deref(),
            Some("无限循环往复")
        );
        // 鼠标在角落时不误猜
        assert_eq!(infer_picked_from_cursor(&sel, Some((40, 40))), None);
        // 卡片下方刷新按钮区域（标题下方 > 0.22H）不推断为中间卡
        assert_eq!(infer_picked_from_cursor(&sel, Some((960, 760))), None);
        // 横向超出槽位附近区域时不推断
        assert_eq!(infer_picked_from_cursor(&sel, Some((200, 540))), None);
    }

    #[test]
    fn activity_window_triggers_on_any_level_up_or_new_death() {
        assert_eq!(pick_activity_reason(0, 0, false, false), None);
        assert_eq!(
            pick_activity_reason(0, 3, false, false).as_deref(),
            Some("升级 L0→L3")
        );
        assert_eq!(pick_activity_reason(15, 15, false, false), None);
        assert_eq!(
            pick_activity_reason(15, 16, false, false).as_deref(),
            Some("升级 L15→L16")
        );
        assert_eq!(
            pick_activity_reason(21, 21, false, true).as_deref(),
            Some("阵亡")
        );
        assert_eq!(pick_activity_reason(21, 21, true, true), None);
        assert_eq!(
            pick_activity_reason(18, 21, false, true).as_deref(),
            Some("升级 L18→L21+阵亡")
        );
    }

    #[test]
    fn replacement_offer_infers_previous_pick_only_when_names_disjoint() {
        let sel = DisplayedSelection {
            combo_key: "test".to_string(),
            slot_names: vec![
                Some("无限循环往复".to_string()),
                Some("珠光护手".to_string()),
                Some("尤里卡".to_string()),
                Some("小丑学院".to_string()),
            ],
            slot_rects: vec![
                PixelRect { x: 240, y: 460, width: 320, height: 48 },
                PixelRect { x: 640, y: 460, width: 320, height: 48 },
                PixelRect { x: 1040, y: 460, width: 320, height: 48 },
                PixelRect { x: 1440, y: 460, width: 320, height: 48 },
            ],
            client_area: ClientArea {
                screen_x: 0,
                screen_y: 0,
                width: 1920,
                height: 1080,
                window_x: 0,
                window_y: 0,
                window_width: 1920,
                window_height: 1080,
            },
            last_cursor: None,
            shown_at: Instant::now()
                .checked_sub(Duration::from_millis(REPLACED_OFFER_MIN_STABLE_MS + 200))
                .expect("instant subtraction"),
        };
        assert_eq!(
            infer_picked_from_cursor(&sel, Some((1600, 560))).as_deref(),
            Some("小丑学院")
        );
        // 重随保留了部分旧卡：不能当成已选。
        let rerolled = vec![
            None,
            Some("珠光护手".to_string()),
            Some("其它甲".to_string()),
            Some("其它乙".to_string()),
        ];
        assert_eq!(
            infer_pick_when_offer_replaced(&sel, &rerolled, Some((1600, 560))),
            None
        );
        // 连续弹出全新一组：用光标位置补记上一组选择。
        let replaced = vec![
            Some("其它甲".to_string()),
            Some("其它乙".to_string()),
            Some("其它丙".to_string()),
            Some("其它丁".to_string()),
        ];
        assert_eq!(
            infer_pick_when_offer_replaced(&sel, &replaced, Some((1600, 560))).as_deref(),
            Some("小丑学院")
        );

        // 刚出现不足稳定时长的上一组即使全不重叠也不补记（防止快速重随误记）。
        let mut recent = sel.clone();
        recent.shown_at = Instant::now();
        assert_eq!(
            infer_pick_when_offer_replaced(&recent, &replaced, Some((1600, 560))),
            None
        );
        // 光标落在卡片下方刷新区域时也不补记。
        assert_eq!(
            infer_pick_when_offer_replaced(&sel, &replaced, Some((1600, 820))),
            None
        );
    }

    #[test]
    fn band_memo_reuses_only_same_source_layout_slots_and_similar_frame() {
        let layout = LayoutConfig::default();
        let four = layout.with_slot_count(4).expect("four slots");
        let now = Instant::now();
        let base = [80u8; 64];
        let memo = BandMemo {
            fingerprint: base,
            at: now,
            recognized: vec![RecognizedSlot {
                slot: 0,
                text: "珠光护手".to_string(),
                confidence: 0.9,
                rect: PixelRect { x: 0, y: 0, width: 10, height: 10 },
            }],
            source: FingerprintSource::Band,
            layout: Some(layout.clone()),
            slot_count: 3,
        };
        assert!(memo.reusable(
            &base,
            FingerprintSource::Band,
            Some(&layout),
            Some(3),
            now
        ));
        let mut slight = base;
        slight[0] = 82;
        assert!(memo.reusable(
            &slight,
            FingerprintSource::Band,
            Some(&layout),
            Some(3),
            now
        ));
        assert!(!memo.reusable(
            &base,
            FingerprintSource::FullFrame,
            Some(&layout),
            Some(3),
            now
        ));
        assert!(!memo.reusable(
            &base,
            FingerprintSource::Band,
            Some(&layout),
            Some(4),
            now
        ));
        assert!(!memo.reusable(
            &base,
            FingerprintSource::Band,
            Some(&four),
            Some(3),
            now
        ));
        let changed = [200u8; 64];
        assert!(!memo.reusable(
            &changed,
            FingerprintSource::Band,
            Some(&layout),
            Some(3),
            now
        ));
        let expired = now + Duration::from_millis(SIGNATURE_REUSE_MS + 1);
        assert!(!memo.reusable(
            &base,
            FingerprintSource::Band,
            Some(&layout),
            Some(3),
            expired
        ));
    }

    #[test]
    fn item_hud_payload_key_changes_across_preview_generation_without_republish_loop() {
        let base_key = "test|1|安妮|aramhex|full|0";
        // 发布后按 publish_item_hud 递增后的最新 seq 记录；下一轮 seq 不变时 key 相同，不重发。
        let after_publish = item_hud_payload_key(base_key, 2);
        assert_eq!(item_hud_payload_key(base_key, 2), after_publish);
        // 预览开始/取消会递增 seq，旧 key 与当前 key 不同，预览结束后可重新发布真实内容。
        assert_ne!(item_hud_payload_key(base_key, 3), after_publish);
    }

    #[test]
    fn shop_detection_debounces_open_and_close_transitions() {
        let mut state = WatchState::new();
        let gate = ShopGate {
            passed: true,
            score: 0.95,
            scale: 1.0,
            offset_x: 32,
            offset_y: 14,
        };
        let rejected = ShopGate::rejected();

        // 连续三次同一位置的命中确认打开。
        assert!(!state.update_shop_state(gate));
        assert!(!state.shop_open);
        assert!(!state.update_shop_state(gate));
        assert!(!state.shop_open);
        assert!(state.update_shop_state(gate));
        assert!(state.shop_open);
        assert!(!state.update_shop_state(gate));
        assert!(state.shop_open);

        // 单次误判不关闭，连续未命中才关闭。
        assert!(!state.update_shop_state(rejected));
        assert!(state.shop_open);
        assert!(state.update_shop_state(rejected));
        assert!(!state.shop_open);

        // 位置或尺度跳变的瞬时命中重新计数，不累计成连续命中。
        let moved = ShopGate {
            offset_x: 44,
            ..gate
        };
        assert!(!state.update_shop_state(gate));
        assert_eq!(state.shop_hits, 1);
        assert!(!state.update_shop_state(moved));
        assert_eq!(state.shop_hits, 1);
        let scaled = ShopGate {
            scale: 0.90,
            ..moved
        };
        assert!(!state.update_shop_state(scaled));
        assert_eq!(state.shop_hits, 1);
        assert!(!state.update_shop_state(scaled));
        assert!(state.update_shop_state(scaled));
        assert!(state.shop_open);

        // 闪烁后重新计数，避免单帧噪声反复开关。
        assert!(!state.update_shop_state(rejected));
        assert!(state.update_shop_state(rejected));
        assert!(!state.shop_open);
        assert!(!state.update_shop_state(gate));
        assert!(!state.update_shop_state(rejected));
        assert!(!state.update_shop_state(gate));
        assert!(!state.shop_open);
        assert!(!state.update_shop_state(gate));
        assert!(state.update_shop_state(gate));
        assert!(state.shop_open);

        state.item_payload_key = Some("patch|seq|hero".to_string());
        state.reset_shop();
        assert!(!state.shop_open);
        assert!(state.shop_last_gate.is_none());
        assert!(state.item_payload_key.is_none());
    }
}
