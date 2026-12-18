use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hexhelper_capture::{
    center_frame_signature, cursor_screen_pos, is_lol_foreground, signature_diff, ClientArea,
    PixelRect, XcapFrameCapturer,
};
use hexhelper_lol_api::{GameStateSource, LiveClientApiSource};
use tauri::{AppHandle, Manager};

use crate::service::{
    check_and_sync_bundle, emit_status_updated, ensure_ocr_engines, hide_hud, prepare_frame_auto,
    publish_cards_to_hud, update_watcher_status,
};
use crate::state::AppState;

const DATA_CHECK_INTERVAL_SECS: u64 = 6 * 3600;
const IDLE_POLL_MS: u64 = 3000;
const WATCH_POLL_MS: u64 = 420;
const ACTIVE_POLL_MS: u64 = 320;
const AI_DEBOUNCE_MS: u64 = 400;
const FRAME_DIFF_THRESHOLD: u32 = 280;

struct DisplayedSelection {
    combo_key: String,
    slot_names: Vec<Option<String>>,
    slot_rects: Vec<PixelRect>,
    client_area: ClientArea,
    last_cursor: Option<(i32, i32)>,
}

/// 启动后台自动更新协程：启动 3 秒后 + 每 6 小时轻量探测 latest.json，版本变化时静默热更新。
pub fn spawn_background_tasks(app: AppHandle) {
    let app_for_sync = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let state = app_for_sync.state::<AppState>().inner().clone();
        // 后台预热/静默补全本地 OCR 模型（便携包自带时瞬间跳过）
        let _ = ensure_ocr_engines(&state).await;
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

async fn run_match_watcher(app: AppHandle) {
    let state = app.state::<AppState>().inner().clone();
    let live_source = LiveClientApiSource::new().ok();

    let mut displayed: Option<DisplayedSelection> = None;
    let mut miss_streak: u8 = 0;
    let mut last_sig: Option<[u8; 64]> = None;
    let mut retry_after_failure = false;
    let mut hud_hidden_by_focus = false;

    loop {
        if !state.auto_detect.load(Ordering::SeqCst) {
            if displayed.is_some() {
                displayed = None;
                hide_hud(&app);
            }
            retry_after_failure = false;
            hud_hidden_by_focus = false;
            update_watcher_status(&app, &state, "paused", "自动识别已暂停，可按快捷键手动识别");
            tokio::time::sleep(Duration::from_millis(1200)).await;
            continue;
        }

        let Some(bundle) = state.current_bundle() else {
            update_watcher_status(&app, &state, "syncing", "正在加载大数据…");
            tokio::time::sleep(Duration::from_millis(2000)).await;
            continue;
        };

        let context = match live_source.as_ref() {
            Some(source) => source.fetch_state().await.ok(),
            None => None,
        };

        let Some(context) = context else {
            if displayed.is_some() {
                displayed = None;
                hide_hud(&app);
            }
            last_sig = None;
            miss_streak = 0;
            retry_after_failure = false;
            hud_hidden_by_focus = false;
            update_watcher_status(&app, &state, "idle", "后台待命，等待进入海克斯大乱斗");
            tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
            continue;
        };

        // 1. 游戏模式过滤：打普通峡谷/云顶/训练营时 0 负载休眠。
        if !context.supports_augments() {
            if displayed.is_some() {
                displayed = None;
                hide_hud(&app);
            }
            retry_after_failure = false;
            hud_hidden_by_focus = false;
            update_watcher_status(
                &app,
                &state,
                "sleep",
                format!("当前模式不支持海克斯强化（{}），已暂停识别", context.game_mode),
            );
            tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
            continue;
        }

        let hero_display = context.hero.as_deref().unwrap_or("对局中");
        let match_key = format!("{}|{}", hero_display, context.enemies.join(","));
        let (picked_count, picked_list) = {
            let mut tracker = state.picked.lock().unwrap();
            let reset =
                tracker.observe_match(&match_key, context.game_time_secs, &context.picked_augments);
            if reset {
                state.ai_cache.lock().unwrap().clear();
                displayed = None;
                last_sig = None;
                retry_after_failure = false;
                hud_hidden_by_focus = false;
            }
            (tracker.len(), tracker.list())
        };

        // 2. 本局已拿满 4 个海克斯后自动低功耗休眠。
        if picked_count >= 4 && displayed.is_none() {
            update_watcher_status(
                &app,
                &state,
                "active",
                format!("对局中 · {hero_display}（本局强化已选满，休眠中）"),
            );
            tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
            continue;
        }

        update_watcher_status(
            &app,
            &state,
            "active",
            format!("对局中 · {hero_display}"),
        );

        // 3. 前台窗口门闸：切出游戏瞬间隐藏 HUD，不截屏不占 CPU。
        if !is_lol_foreground() {
            if displayed.is_some() && !hud_hidden_by_focus {
                crate::service::hide_hud_immediate(&app);
                hud_hidden_by_focus = true;
            }
            tokio::time::sleep(Duration::from_millis(WATCH_POLL_MS)).await;
            continue;
        }

        // 记录当前只读鼠标坐标，用于在选卡消失瞬间推断点了哪张卡。
        if let Some(sel) = displayed.as_mut() {
            if let Some(pos) = cursor_screen_pos() {
                sel.last_cursor = Some(pos);
            }
        }

        let started = Instant::now();
        let captured = tokio::task::spawn_blocking(|| {
            let capturer = XcapFrameCapturer::new().map_err(|e| e.to_string())?;
            capturer.capture_with_area().map_err(|e| e.to_string())
        })
        .await;
        let frame = match captured {
            Ok(Ok(frame)) => frame,
            Ok(Err(error)) => {
                tracing::debug!("截屏失败: {error}");
                tokio::time::sleep(Duration::from_millis(WATCH_POLL_MS)).await;
                continue;
            }
            Err(error) => {
                tracing::debug!("截屏任务异常: {error}");
                tokio::time::sleep(Duration::from_millis(WATCH_POLL_MS)).await;
                continue;
            }
        };

        // 4. 缩略图差分门闸：非展示态且画面静止时不重复跑 OCR。
        let sig = center_frame_signature(&frame.image);
        if displayed.is_none() {
            if let Some(prev) = last_sig {
                if signature_diff(&prev, &sig) < FRAME_DIFF_THRESHOLD {
                    tokio::time::sleep(Duration::from_millis(WATCH_POLL_MS)).await;
                    continue;
                }
            }
        }
        last_sig = Some(sig);

        let (rec, det) = match ensure_ocr_engines(&state).await {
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

        let layout_dir = state.layout_dir.clone();
        let bundle_task = bundle.clone();
        let ctx_task = context.clone();
        let img_task = frame.image.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            prepare_frame_auto(
                &bundle_task,
                rec.as_ref(),
                det.as_deref(),
                &img_task,
                &layout_dir,
                &ctx_task,
            )
        })
        .await;
        let ocr_elapsed = started.elapsed().as_millis();

        let matched_ok = match prepared {
            Ok(Ok(prepared)) if prepared.ranked.len() >= 2 => Some(prepared),
            Ok(Ok(prepared)) => {
                tracing::debug!(
                    "识卡匹配不足: elapsed={ocr_elapsed}ms ranked={} slots={:?}",
                    prepared.ranked.len(),
                    prepared
                        .ocr_slots
                        .iter()
                        .map(|slot| (slot.slot, slot.raw_text.as_str(), slot.matched_name.as_deref()))
                        .collect::<Vec<_>>()
                );
                None
            }
            Ok(Err(error)) => {
                tracing::debug!("识卡失败: elapsed={ocr_elapsed}ms {error}");
                None
            }
            Err(error) => {
                tracing::debug!("识卡任务异常: elapsed={ocr_elapsed}ms {error}");
                None
            }
        };

        if let Some(prepared) = matched_ok {
            miss_streak = 0;
            retry_after_failure = false;
            let same_combo = displayed
                .as_ref()
                .is_some_and(|sel| sel.combo_key == prepared.combo_key);
            if !same_combo {
                let slot_names: Vec<Option<String>> = prepared
                    .ocr_slots
                    .iter()
                    .map(|s| s.matched_name.clone())
                    .collect();
                let combo_key = prepared.combo_key.clone();
                let ranked_count = prepared.ranked.len();
                let next_sel = DisplayedSelection {
                    combo_key: prepared.combo_key.clone(),
                    slot_names,
                    slot_rects: prepared.rects.clone(),
                    client_area: frame.client_area,
                    last_cursor: cursor_screen_pos(),
                };
                publish_cards_to_hud(
                    &app,
                    &state,
                    bundle,
                    prepared,
                    &frame.client_area,
                    picked_list,
                    started.elapsed().as_millis() as u64,
                    AI_DEBOUNCE_MS,
                );
                displayed = Some(next_sel);
                hud_hidden_by_focus = false;
                tracing::debug!("发布 HUD: combo={combo_key} ranked={ranked_count} elapsed={ocr_elapsed}ms");
            } else if hud_hidden_by_focus {
                // 切回游戏前台时恢复已锁定的 HUD；稳定展示期间不重复 set_size/show，避免闪烁。
                let _ = crate::service::position_hud_above_cards(
                    &app,
                    &frame.client_area,
                    &prepared.rects,
                );
                hud_hidden_by_focus = false;
                tracing::debug!("切回游戏：恢复 HUD 显示");
            }
            tokio::time::sleep(Duration::from_millis(ACTIVE_POLL_MS)).await;
        } else {
            if displayed.is_some() {
                miss_streak = miss_streak.saturating_add(1);
                if miss_streak >= 3 {
                    if let Some(prev) = displayed.take() {
                        tracing::debug!("三选一消失：隐藏 HUD combo={}", prev.combo_key);
                        let cursor = cursor_screen_pos().or(prev.last_cursor);
                        if let Some(inferred) = infer_picked_from_cursor(&prev, cursor) {
                            state.picked.lock().unwrap().mark(&inferred);
                        }
                    }
                    hide_hud(&app);
                    miss_streak = 0;
                    retry_after_failure = false;
                    hud_hidden_by_focus = false;
                }
            } else if !retry_after_failure {
                // OCR 可能只是抓到了卡片入场/消失动画的瞬态帧：强制下一轮再试一次，避免差分门闸锁死在坏帧上。
                retry_after_failure = true;
                last_sig = None;
            } else {
                retry_after_failure = false;
            }
            tokio::time::sleep(Duration::from_millis(if displayed.is_some() {
                ACTIVE_POLL_MS
            } else {
                WATCH_POLL_MS
            }))
            .await;
        }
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
}
