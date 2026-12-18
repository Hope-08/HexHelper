use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hexhelper_capture::{
    band_fingerprint, capture_screen_rect, center_frame_signature, client_area_from_hwnd,
    cursor_screen_pos, enable_per_monitor_v2, find_lol_window, fingerprint_diff, is_blank_frame,
    is_lol_foreground, layout_path, recognize_auto, recognize_layout_band, recognized_from_auto,
    slot_gate, ClientArea, LayoutConfig, PixelRect, RecognizedSlot, XcapFrameCapturer,
    FINGERPRINT_REUSE_DIFF,
};
use hexhelper_core::resolve_stat_shard;
use hexhelper_lol_api::{GameStateSource, LiveClientApiSource, LiveMatchContext};
use image::RgbaImage;
use tauri::{AppHandle, Manager};

use crate::service::{
    check_and_sync_bundle, emit_status_updated, ensure_ocr_engines, hide_hud, hide_hud_immediate,
    position_hud_above_cards, prepare_frame_from_recognized, publish_cards_to_hud,
    update_watcher_status, PreparedCardFrame,
};
use crate::state::AppState;
use crate::win32_ext::lower_current_thread_priority;

const DATA_CHECK_INTERVAL_SECS: u64 = 6 * 3600;
const IDLE_POLL_MS: u64 = 1500;
const HEARTBEAT_POLL_MS: u64 = 500;
const ACTIVE_POLL_MS: u64 = 320;
const AI_DEBOUNCE_MS: u64 = 400;
const ACTIVITY_WINDOW_SECS: u64 = 10;
const NO_MATCH_BACKOFF_MS: u64 = 4000;
const OCR_RETRY_BACKOFF_MS: u64 = 1000;
const SIGNATURE_REUSE_MS: u64 = 10_000;
const CONFIRM_READS: u8 = 2;
const HIDE_MISSES: u8 = 3;
const HIDE_GRACE_MS: u64 = 1500;
const CONTEXT_POLL_MS: u64 = 1000;
const CONTEXT_STALE_MS: u64 = 2500;
const BAND_MARGIN: f64 = 0.06;
const AUGMENT_PICK_LEVELS: [u64; 4] = [3, 7, 11, 15];

struct DisplayedSelection {
    combo_key: String,
    slot_names: Vec<Option<String>>,
    slot_rects: Vec<PixelRect>,
    client_area: ClientArea,
    last_cursor: Option<(i32, i32)>,
}

struct BandMemo {
    fingerprint: [u8; 64],
    at: Instant,
    recognized: Vec<RecognizedSlot>,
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
}

struct WatchState {
    displayed: Option<DisplayedSelection>,
    miss_streak: u8,
    hud_hidden_by_focus: bool,
    focus_paused: bool,
    active_until: Option<Instant>,
    last_stage_reached: usize,
    backoff_until: Option<Instant>,
    memo: Option<BandMemo>,
    pending_combo: Option<(String, u8)>,
    last_good_at: Option<Instant>,
}

impl WatchState {
    fn new() -> Self {
        Self {
            displayed: None,
            miss_streak: 0,
            hud_hidden_by_focus: false,
            focus_paused: false,
            active_until: None,
            last_stage_reached: 0,
            backoff_until: None,
            memo: None,
            pending_combo: None,
            last_good_at: None,
        }
    }

    fn clear_transient(&mut self) {
        self.miss_streak = 0;
        self.active_until = None;
        self.backoff_until = None;
        self.memo = None;
        self.pending_combo = None;
        self.last_good_at = None;
    }

    fn reset_match(&mut self) {
        self.clear_transient();
        self.last_stage_reached = 0;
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

/// 等级 3/7/11/15 对应本局第 1~4 次海克斯三选一阶段。
fn pick_stage_count(level: u64) -> usize {
    AUGMENT_PICK_LEVELS
        .iter()
        .filter(|&&threshold| level >= threshold)
        .count()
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
            if let Err(error) = check_and_sync_bundle(&app_for_sync, &state, false).await {
                state.set_bundle_error(format!("大数据自动更新失败：{error}"));
                emit_status_updated(&app_for_sync, &state);
                tracing::debug!("后台检查胜率库跳过: {error}");
            }
            tokio::time::sleep(Duration::from_secs(DATA_CHECK_INTERVAL_SECS)).await;
        }
    });

    let app_for_watch = app.clone();
    tauri::async_runtime::spawn(async move {
        run_match_watcher(app_for_watch).await;
    });
}

fn xcap_probe() -> Result<ProbeFrame, String> {
    let capturer = XcapFrameCapturer::new().map_err(|error| error.to_string())?;
    let frame = capturer
        .capture_with_area()
        .map_err(|error| error.to_string())?;
    Ok(ProbeFrame {
        client_area: frame.client_area,
        image: frame.image,
        band: None,
    })
}

/// 已学习布局时只截 GDI 标题带；未学习布局时仅在允许整帧探测（选卡活跃期/已有 HUD）才回退整帧。
pub(crate) fn capture_probe(
    layout_dir: &Path,
    allow_full_frame: bool,
) -> Result<Option<ProbeFrame>, String> {
    enable_per_monitor_v2().map_err(|error| error.to_string())?;
    let hwnd = find_lol_window().map_err(|error| error.to_string())?;
    let area = client_area_from_hwnd(hwnd).map_err(|error| error.to_string())?;

    let layout_file = layout_path(layout_dir, area.width, area.height);
    if layout_file.is_file() {
        match LayoutConfig::load(&layout_file) {
            Ok(layout) => {
                if let Some(band) = layout.band_bounds(area.width, area.height, BAND_MARGIN) {
                    let screen_x = area.screen_x + band.x as i32;
                    let screen_y = area.screen_y + band.y as i32;
                    match capture_screen_rect(screen_x, screen_y, band.width, band.height) {
                        Ok(image) if !is_blank_frame(&image) => {
                            return Ok(Some(ProbeFrame {
                                client_area: area,
                                image,
                                band: Some(ProbeBand {
                                    layout,
                                    origin_x: band.x,
                                    origin_y: band.y,
                                }),
                            }));
                        }
                        Ok(_) => tracing::debug!("GDI 标题带截到空白帧，回退整窗截屏"),
                        Err(error) => {
                            tracing::debug!("GDI 标题带截屏失败，回退整窗截屏: {error}")
                        }
                    }
                }
            }
            Err(error) => tracing::debug!("布局文件读取失败，回退整帧自动识别: {error}"),
        }
    }

    if !allow_full_frame {
        return Ok(None);
    }
    match capture_screen_rect(area.screen_x, area.screen_y, area.width, area.height) {
        Ok(image) if !is_blank_frame(&image) => Ok(Some(ProbeFrame {
            client_area: area,
            image,
            band: None,
        })),
        Ok(_) => {
            tracing::debug!("GDI 整帧截到空白帧，回退 WGC 截屏");
            xcap_probe().map(Some)
        }
        Err(error) => {
            tracing::debug!("GDI 整帧截屏失败，回退 WGC 截屏: {error}");
            xcap_probe().map(Some)
        }
    }
}

async fn run_match_watcher(app: AppHandle) {
    let state = app.state::<AppState>().inner().clone();
    let live_source = LiveClientApiSource::new().ok();
    let _ = enable_per_monitor_v2();

    let mut watch = WatchState::new();
    let mut context_cache: Option<(LiveMatchContext, Instant)> = None;
    let mut next_context_at = Instant::now();

    loop {
        if !state.auto_detect.load(Ordering::SeqCst) {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
            }
            watch.reset_match();
            update_watcher_status(&app, &state, "paused", "自动识别已暂停，可按快捷键手动识别");
            tokio::time::sleep(Duration::from_millis(1200)).await;
            continue;
        }

        let Some(bundle) = state.current_bundle() else {
            update_watcher_status(&app, &state, "syncing", "正在加载大数据…");
            tokio::time::sleep(Duration::from_millis(2000)).await;
            continue;
        };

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
            watch.reset_match();
            update_watcher_status(&app, &state, "idle", "后台待命，等待进入海克斯大乱斗");
            tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
            continue;
        };

        if !context.supports_augments() {
            if watch.displayed.take().is_some() {
                hide_hud(&app);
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
            watch.reset_match();
        }

        let stage_count = pick_stage_count(context.level);
        let now = Instant::now();
        if stage_count > watch.last_stage_reached {
            watch.last_stage_reached = stage_count;
            watch.active_until = Some(now + Duration::from_secs(ACTIVITY_WINDOW_SECS));
            watch.memo = None;
            watch.pending_combo = None;
            watch.backoff_until = None;
            tracing::debug!(
                "检测到海克斯选卡阶段: level={} stage={stage_count}",
                context.level
            );
        }

        update_watcher_status(&app, &state, "active", format!("对局中 · {hero_display}"));

        // 前台门闸：切出游戏立即隐藏 HUD 并停止截屏，切回时再恢复。
        if !is_lol_foreground() {
            if watch.displayed.is_some() && !watch.hud_hidden_by_focus {
                hide_hud_immediate(&app);
                watch.hud_hidden_by_focus = true;
            }
            watch.focus_paused = true;
            watch.active_until = None;
            watch.memo = None;
            watch.pending_combo = None;
            watch.backoff_until = None;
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
            if watch.hud_hidden_by_focus {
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
        if watch.backoff_until.is_some_and(|until| now < until) {
            tokio::time::sleep(Duration::from_millis(HEARTBEAT_POLL_MS)).await;
            continue;
        }
        let active = watch.active_until.is_some_and(|until| now < until);
        let allow_full_frame = active || watch.displayed.is_some();

        let started = Instant::now();
        let layout_dir = state.layout_dir.clone();
        let probe = match tokio::task::spawn_blocking(move || {
            capture_probe(&layout_dir, allow_full_frame)
        })
        .await
        {
            Ok(Ok(Some(probe))) => probe,
            Ok(Ok(None)) => {
                tokio::time::sleep(Duration::from_millis(HEARTBEAT_POLL_MS)).await;
                continue;
            }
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

        let (fingerprint, gate_passed) = match probe.band.as_ref() {
            Some(band) => {
                let gate = slot_gate(
                    &probe.image,
                    &band.layout,
                    band.origin_x,
                    band.origin_y,
                    probe.client_area.width,
                    probe.client_area.height,
                );
                (band_fingerprint(&probe.image), gate.passed)
            }
            None => (center_frame_signature(&probe.image), true),
        };

        let now = Instant::now();
        // 待确认组合时不复用缓存，保证二次确认来自两次独立 OCR。
        let cached = if gate_passed && watch.pending_combo.is_none() {
            watch
                .memo
                .as_ref()
                .filter(|memo| {
                    now.duration_since(memo.at) < Duration::from_millis(SIGNATURE_REUSE_MS)
                        && fingerprint_diff(&memo.fingerprint, &fingerprint)
                            <= FINGERPRINT_REUSE_DIFF
                })
                .map(|memo| memo.recognized.clone())
        } else {
            None
        };

        let fallback_slots: Option<Vec<Option<String>>> = watch
            .displayed
            .as_ref()
            .map(|selection| selection.slot_names.clone());

        let attempt = if let Some(recognized) = cached {
            match prepare_frame_from_recognized(
                &bundle,
                &recognized,
                context,
                fallback_slots.as_deref(),
            ) {
                Ok(prepared) => Attempt::Ready {
                    recognized,
                    prepared,
                    from_cache: true,
                },
                Err(error) => Attempt::Failed(format!("组装推荐失败: {error}")),
            }
        } else if !gate_passed {
            Attempt::Skipped
        } else {
            let (rec_engine, det_engine) = match ensure_ocr_engines(&state).await {
                Ok(engines) => engines,
                Err(error) => {
                    update_watcher_status(
                        &app,
                        &state,
                        "paused",
                        format!("识图引擎未就绪：{error}"),
                    );
                    tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
                    continue;
                }
            };
            let layout_dir_task = state.layout_dir.clone();
            let bundle_task = bundle.clone();
            let context_task = (*context).clone();
            let fallback_task = fallback_slots.clone();
            let band_task = probe.band.clone();
            let image_task = probe.image.clone();
            let client_area = probe.client_area;
            let result = tokio::task::spawn_blocking(move || {
                lower_current_thread_priority();
                let recognized = match band_task {
                    Some(band) => recognize_layout_band(
                        rec_engine.as_ref(),
                        &image_task,
                        band.origin_x,
                        band.origin_y,
                        client_area.width,
                        client_area.height,
                        &band.layout,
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
                let prepared = prepare_frame_from_recognized(
                    &bundle_task,
                    &recognized,
                    &context_task,
                    fallback_task.as_deref(),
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
        let (matched_count, full_ready, prepared) = match attempt {
            Attempt::Skipped => (0usize, false, None),
            Attempt::Failed(error) => {
                ocr_fresh = true;
                watch.memo = None;
                tracing::debug!("识卡失败: elapsed={elapsed_ms}ms {error}");
                (0, false, None)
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
                if !from_cache {
                    ocr_fresh = true;
                    if matched >= 2 {
                        watch.memo = Some(BandMemo {
                            fingerprint,
                            at: now,
                            recognized: recognized.clone(),
                        });
                    } else {
                        watch.memo = None;
                    }
                }
                let full =
                    prepared.ocr_slots.len() == 3 && matched == 3 && prepared.ranked.len() >= 2;
                if !full {
                    tracing::debug!(
                        "识卡匹配不足: elapsed={elapsed_ms}ms matched={matched} slots={:?}",
                        prepared
                            .ocr_slots
                            .iter()
                            .map(|slot| (slot.slot, slot.raw_text.as_str(), slot.matched_name.as_deref()))
                            .collect::<Vec<_>>()
                    );
                    (matched, false, None)
                } else {
                    (matched, true, Some(prepared))
                }
            }
        };

        if let (true, Some(prepared)) = (full_ready, prepared) {
            watch.miss_streak = 0;
            watch.backoff_until = None;
            let same_combo = watch
                .displayed
                .as_ref()
                .is_some_and(|selection| selection.combo_key == prepared.combo_key);
            if same_combo {
                watch.pending_combo = None;
                watch.last_good_at = Some(Instant::now());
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
                        false
                    }
                };
                if confirmed {
                    let slot_names = prepared
                        .ocr_slots
                        .iter()
                        .map(|slot| slot.matched_name.clone())
                        .collect();
                    let combo_key = prepared.combo_key.clone();
                    let ranked_count = prepared.ranked.len();
                    let next_selection = DisplayedSelection {
                        combo_key: combo_key.clone(),
                        slot_names,
                        slot_rects: prepared.rects.clone(),
                        client_area: probe.client_area,
                        last_cursor: cursor_screen_pos(),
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
                    watch.last_good_at = Some(Instant::now());
                    watch.hud_hidden_by_focus = false;
                    tracing::debug!(
                        "发布 HUD: combo={combo_key} ranked={ranked_count} elapsed={elapsed_ms}ms"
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
                if let Some(previous) = watch.displayed.take() {
                    tracing::debug!("三选一消失：隐藏 HUD combo={}", previous.combo_key);
                    let cursor = cursor_screen_pos().or(previous.last_cursor);
                    if let Some(inferred) = infer_picked_from_cursor(&previous, cursor) {
                        if resolve_stat_shard(&inferred).is_none() {
                            state.picked.lock().unwrap().mark(&inferred);
                        }
                    }
                }
                hide_hud(&app);
                watch.clear_transient();
                watch.hud_hidden_by_focus = false;
                tokio::time::sleep(Duration::from_millis(NO_MATCH_BACKOFF_MS)).await;
                continue;
            }
            tokio::time::sleep(Duration::from_millis(ACTIVE_POLL_MS)).await;
            continue;
        }

        if ocr_fresh && matched_count <= 1 {
            watch.backoff_until =
                Some(Instant::now() + Duration::from_millis(OCR_RETRY_BACKOFF_MS));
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

/// 三选一消失瞬间，根据只读鼠标光标坐标推断玩家点击了左/中/右哪张海克斯卡片。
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

    // 卡片区域大致在标题框上下延伸范围（允许点到卡片下半部按钮）
    let min_title_y = sel.slot_rects.iter().map(|r| r.y as i32).min().unwrap_or(0);
    let max_title_y = sel
        .slot_rects
        .iter()
        .map(|r| (r.y + r.height) as i32)
        .max()
        .unwrap_or(area.height as i32);
    let band_top = min_title_y - (area.height as f64 * 0.20) as i32;
    let band_bottom = max_title_y + (area.height as f64 * 0.36) as i32;
    if rel_y < band_top || rel_y > band_bottom {
        return None;
    }

    let mut best_idx: Option<(usize, i32)> = None;
    let max_x_dist = (area.width as f64 * 0.18) as i32;
    for (idx, rect) in sel.slot_rects.iter().enumerate() {
        let cx = rect.x as i32 + (rect.width as i32) / 2;
        let dist = (rel_x - cx).abs();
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
    }

    #[test]
    fn picks_stage_count_from_level_thresholds() {
        assert_eq!(pick_stage_count(0), 0);
        assert_eq!(pick_stage_count(2), 0);
        assert_eq!(pick_stage_count(3), 1);
        assert_eq!(pick_stage_count(7), 2);
        assert_eq!(pick_stage_count(11), 3);
        assert_eq!(pick_stage_count(15), 4);
        assert_eq!(pick_stage_count(18), 4);
    }
}
