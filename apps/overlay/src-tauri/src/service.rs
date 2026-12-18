use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hexhelper_capture::{
    layout_path, load_image, match_slots_to_bundle, ocr_assets_status, recognize_layout,
    FrameCapturer, LayoutConfig, OnnxOcrEngine, XcapFrameCapturer, OCR_DICT_FILE, OCR_MODEL_FILE,
};
use hexhelper_core::{
    build_advice_request, localize_core_builds, rank_candidates, resolve_hero, CandidateScore,
    KnowledgeBundle, LlmAdvisor, LlmClient, ResolvedHero,
};
use hexhelper_lol_api::{
    FixtureGameStateSource, GameStateSource, LiveClientApiSource, LiveMatchContext,
    ReadOnlyLcuSource,
};
use image::RgbaImage;
use serde::Serialize;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow};

use crate::analysis::{
    plan_smart_layer, AnalysisErrorPayload, AppNoticePayload, FastHeroView, FastItemView,
    FastLayerPayload, OcrSlotView, OverlayStatePayload, SmartLayerPayload, SmartPlan,
};
use crate::portable::{load_config, pick_config_read_path};
use crate::state::{fixtures_available, AppMode, AppModeKind, AppState, CachedFrame};

#[derive(Debug, Clone, Serialize)]
pub struct StatusView {
    pub bundle_ready: bool,
    pub bundle_error: Option<String>,
    pub bundle_path: String,
    pub patch: Option<String>,
    pub seq: Option<u64>,
    pub snapshot_at: Option<String>,
    pub hero_count: usize,
    pub augment_count: usize,
    pub described_augment_count: usize,
    pub ocr_ready: bool,
    pub ocr_issues: Vec<String>,
    pub ocr_model_path: String,
    pub ocr_dict_path: String,
    pub ocr_model_bytes: u64,
    pub ocr_dict_lines: usize,
    pub portable_root: String,
    pub dev_fallback: bool,
    pub config_path: Option<String>,
    pub config_source: String,
    pub config_save_path: String,
    pub fixtures_dir: String,
    pub fixtures_available: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModeView {
    pub mode: String,
    pub replay_preset: String,
    pub replay_image: String,
    pub replay_match_json: String,
}

pub fn status_view(state: &AppState) -> StatusView {
    let bundle = state.bundle.read().unwrap().clone();
    let bundle_error = state.bundle_error.lock().unwrap().clone();
    let (patch, seq, snapshot_at, hero_count, augment_count, described_augment_count) =
        match bundle.as_ref() {
            Some(bundle) => (
                Some(bundle.meta.patch.clone()),
                Some(bundle.meta.seq),
                bundle.meta.snapshot_at.clone(),
                bundle.meta.hero_count,
                bundle.meta.augment_count,
                bundle.meta.described_augment_count,
            ),
            None => (None, None, None, 0, 0, 0),
        };
    let ocr = ocr_assets_status(&state.ocr_dir);
    let config_path = pick_config_read_path(&state.root);
    let config_source = config_path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "内置模板".to_string());
    StatusView {
        bundle_ready: bundle.is_some(),
        bundle_error,
        bundle_path: state.bundle_path.display().to_string(),
        patch,
        seq,
        snapshot_at,
        hero_count,
        augment_count,
        described_augment_count,
        ocr_ready: ocr.ready,
        ocr_issues: ocr.issues,
        ocr_model_path: ocr.model_path.display().to_string(),
        ocr_dict_path: ocr.dict_path.display().to_string(),
        ocr_model_bytes: ocr.model_bytes,
        ocr_dict_lines: ocr.dict_lines,
        portable_root: state.root.display().to_string(),
        dev_fallback: state.dev_fallback,
        config_path: config_path.map(|path| path.display().to_string()),
        config_source,
        config_save_path: state.config_save_path().display().to_string(),
        fixtures_dir: state.fixtures_dir.display().to_string(),
        fixtures_available: fixtures_available(&state.root),
    }
}

pub fn mode_view(mode: &AppMode) -> ModeView {
    ModeView {
        mode: match mode.kind {
            AppModeKind::Live => "live".to_string(),
            AppModeKind::Replay => "replay".to_string(),
        },
        replay_preset: mode.replay_preset.clone(),
        replay_image: mode.replay_image.display().to_string(),
        replay_match_json: mode.replay_match_json.display().to_string(),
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

pub fn emit_analysis_error(app: &AppHandle, analysis_id: u64, message: impl Into<String>) {
    let _ = app.emit(
        "analysis-error",
        AnalysisErrorPayload {
            analysis_id,
            message: message.into(),
        },
    );
}

fn main_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    app.get_webview_window("main")
        .ok_or_else(|| "未找到主悬浮窗（label=main）".to_string())
}

fn emit_overlay_state(app: &AppHandle, click_through: bool, visible: bool, hud_mode: String) {
    let _ = app.emit(
        "overlay-state",
        OverlayStatePayload {
            click_through,
            visible,
            hud_mode,
        },
    );
}

pub fn apply_window_hud_geometry(window: &WebviewWindow, mode: &str) {
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
        .or_else(|| {
            window
                .available_monitors()
                .ok()
                .and_then(|mut monitors| monitors.drain(..).next())
        });
    let Some(monitor) = monitor else {
        return;
    };
    let scale = monitor.scale_factor();
    let logical_w = monitor.size().width as f64 / scale;
    let logical_h = monitor.size().height as f64 / scale;
    let (width, height, top_y) = match mode {
        "dock" => (
            286.0_f64.min((logical_w - 24.0).max(220.0)),
            46.0,
            6.0,
        ),
        "drawer" => {
            let w = 940.0_f64.min((logical_w - 28.0).max(680.0));
            let h = 668.0_f64.min((logical_h - 44.0).max(460.0));
            let y = ((logical_h - h) * 0.30).clamp(18.0, 120.0);
            (w, h, y)
        }
        _ => {
            let w = 940.0_f64.min((logical_w - 28.0).max(680.0));
            let h = 326.0_f64.min((logical_h - 44.0).max(260.0));
            let y = (logical_h * 0.13).clamp(44.0, 168.0);
            (w, h, y)
        }
    };
    let _ = window.set_size(LogicalSize::new(width, height));
    let phys_w = width * scale;
    let x = monitor.position().x as f64 + (monitor.size().width as f64 - phys_w).max(0.0) / 2.0;
    let y = monitor.position().y as f64 + top_y * scale;
    let _ = window.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

pub fn set_hud_mode(app: &AppHandle, mode: &str) -> Result<String, String> {
    let normalized = match mode.trim() {
        "dock" => "dock",
        "drawer" => "drawer",
        "hud" => "hud",
        other => return Err(format!("未知窗口形态: {other}")),
    };
    let window = main_window(app)?;
    let _ = window.show();
    let _ = window.set_always_on_top(true);
    apply_window_hud_geometry(&window, normalized);
    let state = app.state::<AppState>();
    *state.hud_mode.lock().unwrap() = normalized.to_string();
    let click_through = state.click_through.load(Ordering::SeqCst);
    emit_overlay_state(app, click_through, true, normalized.to_string());
    Ok(normalized.to_string())
}

pub fn set_click_through(app: &AppHandle, enabled: bool) -> Result<bool, String> {
    let window = main_window(app)?;
    window
        .set_ignore_cursor_events(enabled)
        .map_err(|error| format!("切换鼠标穿透失败: {error}"))?;
    let state = app.state::<AppState>();
    state.click_through.store(enabled, Ordering::SeqCst);
    let visible = window.is_visible().unwrap_or(true);
    let hud_mode = state.hud_mode.lock().unwrap().clone();
    emit_overlay_state(app, enabled, visible, hud_mode);
    Ok(enabled)
}

pub fn toggle_click_through(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    let next = !state.click_through.load(Ordering::SeqCst);
    set_click_through(app, next)
}

/// F10 或点击收起图标：在「顶部光刃胶囊 (dock)」与「横向三列战卡 (hud)」之间切换。
pub fn toggle_visibility(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    let current = state.hud_mode.lock().unwrap().clone();
    let next = if current == "dock" { "hud" } else { "dock" };
    set_hud_mode(app, next)?;
    Ok(next != "dock")
}

pub fn current_calibration_frame(state: &AppState) -> Option<Arc<CachedFrame>> {
    let calibration = state.calibration_frame.lock().unwrap().clone();
    calibration.or_else(|| state.last_frame.lock().unwrap().clone())
}

pub async fn ensure_ocr_engine(state: &AppState) -> Result<Arc<OnnxOcrEngine>, String> {
    if let Some(engine) = state.ocr_engine.lock().unwrap().clone() {
        return Ok(engine);
    }
    let model_path = state.ocr_dir.join(OCR_MODEL_FILE);
    let dict_path = state.ocr_dir.join(OCR_DICT_FILE);
    let built = tokio::task::spawn_blocking(move || {
        OnnxOcrEngine::from_paths(&model_path, &dict_path)
    })
    .await
    .map_err(|error| format!("加载 OCR 模型任务异常: {error}"))?
    .map_err(|error| {
        format!("OCR 模型未就绪：{error}。请在设置页点击「检查/下载 OCR 模型」。")
    })?;
    let engine = Arc::new(built);
    *state.ocr_engine.lock().unwrap() = Some(engine.clone());
    Ok(engine)
}

pub fn start_analysis(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>().inner().clone();
    if state.hud_mode.lock().unwrap().as_str() == "dock" {
        let _ = set_hud_mode(app, "hud");
    }
    let bundle = state.current_bundle().ok_or_else(|| {
        state
            .bundle_error
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "知识库尚未同步，请先在设置页同步数据。".to_string())
    })?;
    let mode = state.mode.lock().unwrap().clone();
    let analysis_id = state.gate.begin();
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        run_analysis_task(app_handle, state, analysis_id, bundle, mode).await;
    });
    Ok(())
}

struct AcquiredInput {
    context: LiveMatchContext,
    image: RgbaImage,
    label: String,
}

struct PreparedFast {
    hero: FastHeroView,
    ocr_slots: Vec<OcrSlotView>,
    ranked: Vec<CandidateScore>,
    resolved_hero: ResolvedHero,
    enemies: Vec<String>,
    layout_source: String,
    notice: Option<String>,
}

async fn run_analysis_task(
    app: AppHandle,
    state: AppState,
    analysis_id: u64,
    bundle: Arc<KnowledgeBundle>,
    mode: AppMode,
) {
    let started = Instant::now();
    let outcome: Result<(), String> = async {
        let acquired = acquire_inputs(&mode).await?;
        let cached = Arc::new(CachedFrame::from_image(
            acquired.image.clone(),
            acquired.label.clone(),
        ));
        *state.last_frame.lock().unwrap() = Some(cached.clone());
        *state.calibration_frame.lock().unwrap() = Some(cached.clone());

        let engine = ensure_ocr_engine(&state).await?;
        let layout_dir: PathBuf = state.layout_dir.clone();
        let bundle_for_task = bundle.clone();
        let context_for_task = acquired.context.clone();
        let frame_for_task = cached.image.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            prepare_fast(
                &bundle_for_task,
                &engine,
                &frame_for_task,
                &layout_dir,
                &context_for_task,
            )
        })
        .await
        .map_err(|error| format!("极速层任务异常: {error}"))??;

        let fingerprint = context_fingerprint(&acquired.context);
        let picked = {
            let mut tracker = state.picked.lock().unwrap();
            tracker.observe_context(&fingerprint, &acquired.context.picked_augments);
            tracker.list()
        };
        let origin = match mode.kind {
            AppModeKind::Live => "live",
            AppModeKind::Replay => "replay",
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let fast_payload = FastLayerPayload {
            analysis_id,
            origin: origin.to_string(),
            source_label: acquired.context.source.clone(),
            elapsed_ms,
            image_width: cached.width,
            image_height: cached.height,
            hero: prepared.hero,
            ocr_slots: prepared.ocr_slots,
            ranked: prepared.ranked.clone(),
            enemies: prepared.enemies,
            picked: picked.clone(),
            layout_source: prepared.layout_source,
            notice: prepared.notice,
        };
        if !state.gate.is_current(analysis_id) {
            return Ok(());
        }
        let _ = app.emit("analysis-fast", fast_payload.clone());

        if fast_payload.ranked.is_empty() {
            let message = fast_payload
                .notice
                .clone()
                .unwrap_or_else(|| "未匹配到候选海克斯，跳过聪明层。".to_string());
            let _ = app.emit(
                "analysis-smart",
                SmartLayerPayload {
                    analysis_id,
                    status: "skipped".to_string(),
                    message,
                    profile: None,
                    protocol: None,
                    elapsed_ms: 0,
                    advice: None,
                    raw_json: None,
                },
            );
            return Ok(());
        }

        let app_for_llm = app.clone();
        let state_for_llm = state.clone();
        let bundle_for_llm = bundle.clone();
        let resolved_hero = prepared.resolved_hero;
        let ranked_for_llm = prepared.ranked;
        let picked_for_llm = picked;
        let enemy_queries = acquired.context.enemies.clone();
        tokio::spawn(async move {
            let payload = run_smart_layer(
                &state_for_llm,
                &bundle_for_llm,
                &resolved_hero,
                &ranked_for_llm,
                &picked_for_llm,
                &enemy_queries,
                analysis_id,
            )
            .await;
            if state_for_llm.gate.is_current(analysis_id) {
                let _ = app_for_llm.emit("analysis-smart", payload);
            }
        });
        Ok(())
    }
    .await;

    if let Err(message) = outcome {
        if state.gate.is_current(analysis_id) {
            tracing::warn!("识卡分析失败: {message}");
            emit_analysis_error(&app, analysis_id, message);
        }
    }
}

async fn acquire_inputs(mode: &AppMode) -> Result<AcquiredInput, String> {
    match mode.kind {
        AppModeKind::Live => {
            let context = fetch_live_context().await?;
            let frame = tokio::task::spawn_blocking(move || -> Result<RgbaImage, String> {
                let capturer = XcapFrameCapturer::new().map_err(|error| error.to_string())?;
                capturer.capture().map_err(|error| error.to_string())
            })
            .await
            .map_err(|error| format!("截屏任务异常: {error}"))??;
            Ok(AcquiredInput {
                context,
                image: frame,
                label: "实机截屏".to_string(),
            })
        }
        AppModeKind::Replay => {
            let image_path = mode.replay_image.clone();
            let match_path = mode.replay_match_json.clone();
            if !image_path.is_file() {
                return Err(format!("离线回放截图不存在：{}", image_path.display()));
            }
            if !match_path.is_file() {
                return Err(format!("离线回放对局样本不存在：{}", match_path.display()));
            }
            let label = format!(
                "离线回放：{}",
                image_path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| image_path.display().to_string())
            );
            let fixture = FixtureGameStateSource::new(match_path);
            let context = fixture
                .fetch_state()
                .await
                .map_err(|error| format!("读取离线对局样本失败：{error}"))?;
            let frame = tokio::task::spawn_blocking(move || load_image(&image_path))
                .await
                .map_err(|error| format!("读取回放截图任务异常: {error}"))?
                .map_err(|error| error.to_string())?;
            Ok(AcquiredInput {
                context,
                image: frame,
                label,
            })
        }
    }
}

async fn fetch_live_context() -> Result<LiveMatchContext, String> {
    let live_error = match LiveClientApiSource::new() {
        Ok(source) => match source.fetch_state().await {
            Ok(context) => return Ok(context),
            Err(error) => error.to_string(),
        },
        Err(error) => error.to_string(),
    };
    let lcu = ReadOnlyLcuSource::with_default_lockfile();
    let lcu_result = lcu.fetch_state().await;
    match lcu_result {
        Ok(context) => Ok(context),
        Err(lcu_error) => Err(format!(
            "未检测到进行中的对局（请先开局，或切换到离线回放模式）。\n局内接口：{live_error}\nLCU：{lcu_error}"
        )),
    }
}

fn context_fingerprint(context: &LiveMatchContext) -> String {
    format!(
        "{}|{}|{}|{}",
        context.source,
        context.hero.as_deref().unwrap_or(""),
        context.enemies.join(","),
        context.picked_augments.join(",")
    )
}

fn resolve_hero_name(bundle: &KnowledgeBundle, query: &str) -> Option<String> {
    if let Some(resolved) = resolve_hero(bundle, query) {
        return Some(resolved.name);
    }
    bundle.heroes.get(query).map(|hero| hero.name.clone())
}

fn prepare_fast(
    bundle: &KnowledgeBundle,
    engine: &OnnxOcrEngine,
    frame: &RgbaImage,
    layout_dir: &std::path::Path,
    context: &LiveMatchContext,
) -> Result<PreparedFast, String> {
    let layout_file = layout_path(layout_dir, frame.width(), frame.height());
    let layout = LayoutConfig::load_for_resolution(layout_dir, frame.width(), frame.height())
        .map_err(|error| format!("读取布局失败: {error}"))?;
    let layout_source = if layout_file.is_file() {
        layout_file.display().to_string()
    } else {
        format!("默认比例（未找到 {}）", layout_file.display())
    };

    let recognized =
        recognize_layout(engine, frame, &layout).map_err(|error| format!("OCR 识别失败: {error}"))?;
    let matched = match_slots_to_bundle(bundle, &recognized);
    let ocr_slots: Vec<OcrSlotView> = matched
        .iter()
        .map(|slot| OcrSlotView {
            slot: slot.slot,
            raw_text: slot.raw_text.clone(),
            ocr_confidence: slot.ocr_confidence,
            matched_id: slot.resolved.as_ref().map(|item| item.id.clone()),
            matched_name: slot.resolved.as_ref().map(|item| item.name.clone()),
            match_score: slot.resolved.as_ref().map(|item| item.match_score),
        })
        .collect();

    let hero_query = context
        .hero
        .as_deref()
        .ok_or_else(|| "对局样本缺少当前英雄，无法执行 Wilson 排序".to_string())?;
    let hero_name = resolve_hero_name(bundle, hero_query)
        .ok_or_else(|| format!("无法在知识库中解析当前英雄 '{hero_query}'"))?;
    let fallback_hero = bundle.heroes.get(&hero_name).map(|hero| ResolvedHero {
        id: hero.id.clone(),
        name: hero.name.clone(),
        title: hero.title.clone(),
        match_score: 1.0,
    });
    let resolved_hero = resolve_hero(bundle, &hero_name)
        .or(fallback_hero)
        .ok_or_else(|| format!("无法在知识库中解析当前英雄 '{hero_query}'"))?;

    let mut unique_candidates: Vec<String> = Vec::new();
    for slot in &matched {
        if let Some(resolved) = &slot.resolved {
            if !unique_candidates.contains(&resolved.name) {
                unique_candidates.push(resolved.name.clone());
            }
        }
    }

    let (resolved_hero, ranked, notice) = if unique_candidates.is_empty() {
        (
            resolved_hero,
            Vec::new(),
            Some("OCR 未匹配到任何海克斯，请检查红框校准或图片清晰度。".to_string()),
        )
    } else {
        let (hero, ranked) = rank_candidates(bundle, &resolved_hero.name, &unique_candidates)
            .map_err(|error| format!("极速层排序失败: {error}"))?;
        if ranked.is_empty() {
            (
                hero,
                ranked,
                Some("OCR 未匹配到任何海克斯，请检查红框校准或图片清晰度。".to_string()),
            )
        } else {
            (hero, ranked, None)
        }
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
    let core_build_items = raw_core_builds
        .first()
        .map(|items| {
            items
                .iter()
                .take(3)
                .map(|raw_id| FastItemView {
                    id: raw_id.clone(),
                    name: bundle
                        .items
                        .get(raw_id)
                        .cloned()
                        .unwrap_or_else(|| raw_id.clone()),
                    icon_path: bundle.item_icons.get(raw_id).cloned().unwrap_or_default(),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let hero = FastHeroView {
        id: resolved_hero.id.clone(),
        name: resolved_hero.name.clone(),
        title: resolved_hero.title.clone(),
        win_rate,
        icon_path: format!("v1/champion-icons/{}.png", resolved_hero.id),
        core_builds,
        core_build_items,
    };
    let enemies = context
        .enemies
        .iter()
        .map(|enemy| {
            let resolved = resolve_hero_name(bundle, enemy);
            resolved.unwrap_or_else(|| enemy.clone())
        })
        .collect();

    Ok(PreparedFast {
        hero,
        ocr_slots,
        ranked,
        resolved_hero,
        enemies,
        layout_source,
        notice,
    })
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
    let loaded = match load_config(&state.root) {
        Ok(loaded) => loaded,
        Err(message) => {
            return SmartLayerPayload {
                analysis_id,
                status: "error".to_string(),
                message: format!("读取配置失败：{message}；已保留极速层结果。"),
                profile: None,
                protocol: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
                raw_json: None,
            };
        }
    };
    let plan = plan_smart_layer(&loaded);
    let (profile_name, protocol, timeout_ms) = match plan {
        SmartPlan::Skipped(message) => {
            return SmartLayerPayload {
                analysis_id,
                status: "skipped".to_string(),
                message,
                profile: None,
                protocol: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
                raw_json: None,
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
                status: "error".to_string(),
                message: format!("聪明层初始化失败：{error}；已保留极速层结果。"),
                profile: Some(profile_name),
                protocol: Some(protocol.as_str().to_string()),
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
                raw_json: None,
            };
        }
    };
    let guard = Duration::from_millis(timeout_ms.saturating_add(500));
    match tokio::time::timeout(guard, client.advise(&request)).await {
        Ok(Ok(advice)) => {
            let raw_json = serde_json::to_string_pretty(&advice).ok();
            let elapsed_ms = started.elapsed().as_millis() as u64;
            SmartLayerPayload {
                analysis_id,
                status: "ok".to_string(),
                message: "聪明层已刷新".to_string(),
                profile: Some(profile_name),
                protocol: Some(protocol.as_str().to_string()),
                elapsed_ms,
                advice: Some(advice),
                raw_json,
            }
        }
        Ok(Err(error)) => {
            let text = error.to_string();
            let lower = text.to_lowercase();
            let message = if lower.contains("timeout") || lower.contains("timed out") {
                format!("聪明层超时（{timeout_ms}ms），已保留极速层结果。")
            } else {
                format!("聪明层暂不可用：{text}。已保留极速层结果。")
            };
            SmartLayerPayload {
                analysis_id,
                status: "error".to_string(),
                message,
                profile: Some(profile_name),
                protocol: Some(protocol.as_str().to_string()),
                elapsed_ms: started.elapsed().as_millis() as u64,
                advice: None,
                raw_json: None,
            }
        }
        Err(_) => SmartLayerPayload {
            analysis_id,
            status: "error".to_string(),
            message: format!("聪明层超时（{timeout_ms}ms），已保留极速层结果。"),
            profile: Some(profile_name),
            protocol: Some(protocol.as_str().to_string()),
            elapsed_ms: started.elapsed().as_millis() as u64,
            advice: None,
            raw_json: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use hexhelper_capture::{load_image, OnnxOcrEngine};
    use hexhelper_core::load_bundle;

    use super::*;

    #[test]
    fn offline_replay_prepare_fast_runs_ocr_ranker_and_request_for_both_fixtures() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cache_path = root.join("data/cache/knowledge_bundle.json");
        let model_path = root.join("data/models/ocr").join(OCR_MODEL_FILE);
        let dict_path = root.join("data/models/ocr").join(OCR_DICT_FILE);
        if !cache_path.is_file() || !model_path.is_file() || !dict_path.is_file() {
            eprintln!(
                "跳过悬浮窗离线回放端到端测试：需要先运行 hex-cli sync 与 hex-cli download-ocr"
            );
            return;
        }
        let bundle = load_bundle(&cache_path).expect("load cached bundle");
        let engine = OnnxOcrEngine::from_paths(&model_path, &dict_path).expect("load OCR engine");
        let fixture = FixtureGameStateSource::new(root.join("fixtures/allgamedata_sample.json"));
        let context = fixture.load_sync().expect("load fixture game state");
        assert_eq!(context.hero.as_deref(), Some("拉克丝"));
        assert_eq!(context.enemies.len(), 5);
        assert_eq!(context.picked_augments, vec!["珠光护手"]);
        let layout_dir = root.join("data");

        for (file_name, width, height) in [
            ("sample_1080p.png", 1920u32, 1080u32),
            ("sample_3440x1440.png", 3440u32, 1440u32),
        ] {
            let image = load_image(&root.join("fixtures").join(file_name)).expect("load fixture image");
            assert_eq!((image.width(), image.height()), (width, height));
            let prepared =
                prepare_fast(&bundle, &engine, &image, &layout_dir, &context).expect("prepare fast");
            assert_eq!(prepared.hero.name, "拉克丝");
            assert_eq!(prepared.ocr_slots.len(), 3);
            assert!(
                prepared.ocr_slots.iter().all(|slot| slot.matched_name.is_some()),
                "{file_name} OCR 槽位应全部匹配: {:?}",
                prepared.ocr_slots
            );
            let names: Vec<&str> = prepared
                .ranked
                .iter()
                .map(|candidate| candidate.augment_name.as_str())
                .collect();
            assert_eq!(names.len(), 3, "{file_name} 应有 3 张候选卡");
            assert!(names.contains(&"无限循环往复"));
            assert!(names.contains(&"珠光护手"));
            assert_eq!(prepared.enemies.len(), 5);
            assert!(prepared.enemies.iter().any(|enemy| enemy == "赛恩"));
            assert!(prepared.notice.is_none());

            let request = build_advice_request(
                &bundle,
                &prepared.resolved_hero,
                &prepared.ranked,
                &context.picked_augments,
                &context.enemies,
            );
            assert_eq!(request.hero.name, "拉克丝");
            assert_eq!(request.candidates.len(), 3);
            assert_eq!(request.picked.len(), 1);
            assert_eq!(request.picked[0].name, "珠光护手");
            assert!(!request.picked[0].description.is_empty());
            assert_eq!(request.enemies.len(), 5);
        }
    }
}
