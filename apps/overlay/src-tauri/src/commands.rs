use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hexhelper_core::{AppConfig, ItemDataSource, ItemHudMode, LlmClient, Protocol};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::analysis::{HudThemePayload, ItemComparisonView};
use crate::models_api::{fetch_remote_models, ListModelsRequest};
use crate::portable::{load_config, save_config};
use crate::service::{self, status_view, StatusView, SyncCheckResult};
use crate::settings::{apply_settings, build_settings_view, SaveSettingsRequest, SettingsView};
use crate::state::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct Bootstrap {
    pub portable_root: String,
    pub auto_detect: bool,
    pub hud_theme: String,
    pub status: StatusView,
}

#[derive(Debug, Clone, Serialize)]
pub struct TestConnectionResult {
    pub ok: bool,
    pub message: String,
    pub profile: String,
    pub protocol: String,
    pub elapsed_ms: u64,
}

fn update_config(
    state: &AppState,
    update: impl FnOnce(&mut AppConfig),
) -> Result<(), String> {
    let mut loaded = load_config(&state.config_dir)?;
    update(&mut loaded.config);
    save_config(&state.config_dir, &loaded.config)?;
    Ok(())
}

fn parse_data_source(raw: &str, label: &str) -> Result<ItemDataSource, String> {
    match raw.trim() {
        "aramhex" => Ok(ItemDataSource::Aramhex),
        "tencent" => Ok(ItemDataSource::Tencent),
        other => Err(format!("不支持的{label}数据源：{other}")),
    }
}

fn spawn_tencent_sync_if_needed(app: &AppHandle, state: &AppState, source: ItemDataSource) {
    if source != ItemDataSource::Tencent {
        return;
    }
    if state
        .current_tencent_cache()
        .is_some_and(|cache| !cache.hero_ranks.heroes.is_empty())
    {
        return;
    }
    let app_clone = app.clone();
    let state_clone = state.clone();
    tauri::async_runtime::spawn(async move {
        match service::check_and_sync_tencent(&app_clone, &state_clone, true).await {
            Ok(outcome) => tracing::info!("切换腾讯源后同步: {}", outcome.message),
            Err(error) => tracing::warn!("切换腾讯源后同步腾讯数据失败: {error}"),
        }
    });
}

#[tauri::command]
pub fn get_bootstrap(state: State<'_, AppState>) -> Bootstrap {
    Bootstrap {
        portable_root: state.root.display().to_string(),
        auto_detect: state.auto_detect.load(Ordering::SeqCst),
        hud_theme: state.hud_theme.lock().unwrap().clone(),
        status: status_view(&state),
    }
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> StatusView {
    status_view(&state)
}

#[tauri::command]
pub fn set_auto_detect(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    update_config(state.inner(), |config| config.auto_detect = enabled)?;
    state.auto_detect.store(enabled, Ordering::SeqCst);
    if !enabled {
        service::hide_hud(&app);
        service::hide_item_hud(&app);
        service::hide_champ_select_hud_immediate(&app);
        service::update_watcher_status(
            &app,
            &state,
            "paused",
            "已暂停",
        );
    } else {
        service::update_watcher_status(&app, &state, "idle", "等待进入海克斯大乱斗");
    }
    Ok(enabled)
}

#[tauri::command]
pub fn set_item_source(
    app: AppHandle,
    state: State<'_, AppState>,
    source: String,
) -> Result<(), String> {
    let parsed = parse_data_source(&source, "装备")?;
    update_config(state.inner(), |config| config.item_source = parsed)?;
    *state.item_source.lock().unwrap() = parsed;
    spawn_tencent_sync_if_needed(&app, state.inner(), parsed);
    Ok(())
}

#[tauri::command]
pub fn set_card_source(
    app: AppHandle,
    state: State<'_, AppState>,
    source: String,
) -> Result<(), String> {
    let parsed = parse_data_source(&source, "海克斯")?;
    update_config(state.inner(), |config| config.card_source = parsed)?;
    *state.card_source.lock().unwrap() = parsed;
    spawn_tencent_sync_if_needed(&app, state.inner(), parsed);
    Ok(())
}

#[tauri::command]
pub fn set_champ_select_source(
    app: AppHandle,
    state: State<'_, AppState>,
    source: String,
) -> Result<(), String> {
    let parsed = parse_data_source(&source, "选人")?;
    update_config(state.inner(), |config| config.champ_select_source = parsed)?;
    *state.champ_select_source.lock().unwrap() = parsed;
    spawn_tencent_sync_if_needed(&app, state.inner(), parsed);
    Ok(())
}

#[tauri::command]
pub fn set_champ_select_hud_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    update_config(state.inner(), |config| {
        config.champ_select_hud_enabled = enabled;
    })?;
    state
        .champ_select_hud_enabled
        .store(enabled, Ordering::SeqCst);
    if !enabled {
        service::hide_champ_select_hud_immediate(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn set_item_hud_mode(state: State<'_, AppState>, mode: String) -> Result<(), String> {
    let parsed = match mode.trim() {
        "full" => ItemHudMode::Full,
        "compact" => ItemHudMode::Compact,
        other => return Err(format!("不支持的装备 HUD 模式：{other}")),
    };
    update_config(state.inner(), |config| config.item_hud_mode = parsed)?;
    *state.item_hud_mode.lock().unwrap() = parsed;
    Ok(())
}

#[tauri::command]
pub fn set_item_hud_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    update_config(state.inner(), |config| config.item_hud_enabled = enabled)?;
    state.item_hud_enabled.store(enabled, Ordering::SeqCst);
    if !enabled {
        service::hide_item_hud(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn set_item_hud_always_show(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    update_config(state.inner(), |config| {
        config.item_hud_always_show = enabled;
    })?;
    state
        .item_hud_always_show
        .store(enabled, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub fn set_card_hud_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    update_config(state.inner(), |config| config.card_hud_enabled = enabled)?;
    state.card_hud_enabled.store(enabled, Ordering::SeqCst);
    if !enabled {
        service::hide_hud(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn get_item_comparison(state: State<'_, AppState>) -> ItemComparisonView {
    service::build_item_comparison(state.inner())
}

#[tauri::command]
pub fn set_hud_theme(
    app: AppHandle,
    state: State<'_, AppState>,
    theme: String,
) -> Result<String, String> {
    let normalized = match theme.trim() {
        "pyre" | "ember" => "pyre",
        "frost" => "frost",
        _ => "eclipse",
    };
    *state.hud_theme.lock().unwrap() = normalized.to_string();
    let _ = app.emit(
        "hud-theme",
        HudThemePayload {
            theme: normalized.to_string(),
        },
    );
    Ok(normalized.to_string())
}

#[tauri::command]
pub fn preview_hud(app: AppHandle) -> Result<(), String> {
    service::trigger_hud_preview(&app)
}

#[tauri::command]
pub fn preview_item_hud(app: AppHandle) -> Result<(), String> {
    service::trigger_item_hud_preview(&app)
}

#[tauri::command]
pub fn preview_champ_select_hud(app: AppHandle) -> Result<(), String> {
    service::trigger_champ_select_preview(&app)
}

#[tauri::command]
pub async fn resolve_item_icons(
    state: State<'_, AppState>,
    names: Vec<String>,
) -> Result<HashMap<String, String>, String> {
    let store = state.item_icons.clone();
    Ok(store.resolve(names).await)
}

#[tauri::command]
pub async fn resolve_hero_icons(
    state: State<'_, AppState>,
    names: Vec<String>,
) -> Result<HashMap<String, String>, String> {
    let store = state.hero_icons.clone();
    Ok(store.resolve(names).await)
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let loaded = load_config(&state.config_dir)?;
    Ok(build_settings_view(&loaded))
}

#[tauri::command]
pub async fn save_settings(
    state: State<'_, AppState>,
    request: SaveSettingsRequest,
) -> Result<SettingsView, String> {
    let existing = load_config(&state.config_dir)?;
    let config = apply_settings(&existing, &request)?;
    save_config(&state.config_dir, &config)?;
    state.sync_settings_from_config(&config);
    state.ai_cache.lock().unwrap().clear();
    let loaded = load_config(&state.config_dir)?;
    Ok(build_settings_view(&loaded))
}

#[tauri::command]
pub async fn test_llm_connection(
    state: State<'_, AppState>,
) -> Result<TestConnectionResult, String> {
    let loaded = load_config(&state.config_dir)?;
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
            message: format!("未填写 API 密钥（{profile}）"),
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
            let snippet: String = text.trim().chars().take(48).collect();
            TestConnectionResult {
                ok: true,
                message: format!("连接成功，返回：{snippet}"),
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
pub fn minimize_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = service::main_window(&app) {
        window
            .minimize()
            .map_err(|error| format!("最小化主窗失败：{error}"))?;
    }
    Ok(())
}

#[tauri::command]
pub fn toggle_maximize_main_window(app: AppHandle) -> Result<bool, String> {
    if let Some(window) = service::main_window(&app) {
        let maximized = window
            .is_maximized()
            .map_err(|error| format!("读取主窗状态失败：{error}"))?;
        if maximized {
            window
                .unmaximize()
                .map_err(|error| format!("还原主窗失败：{error}"))?;
        } else {
            window
                .maximize()
                .map_err(|error| format!("最大化主窗失败：{error}"))?;
        }
        return Ok(!maximized);
    }
    Ok(false)
}

#[tauri::command]
pub fn hide_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = service::main_window(&app) {
        window
            .hide()
            .map_err(|error| format!("隐藏主窗到托盘失败：{error}"))?;
    }
    Ok(())
}

#[tauri::command]
pub fn show_main_window(app: AppHandle) {
    service::show_main_window(&app);
}

#[tauri::command]
pub async fn list_models(
    state: State<'_, AppState>,
    request: ListModelsRequest,
) -> Result<Vec<String>, String> {
    let input_key = request
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let resolved_key = match input_key {
        Some(key) => key,
        None => load_config(&state.config_dir)
            .ok()
            .and_then(|loaded| {
                let target = request
                    .profile_name
                    .as_deref()
                    .unwrap_or(loaded.config.llm.active_profile.as_str());
                loaded
                    .config
                    .llm
                    .profiles
                    .get(target)
                    .map(|profile| profile.api_key.clone())
            })
            .unwrap_or_default(),
    };
    fetch_remote_models(request.protocol, &request.base_url, &resolved_key).await
}

#[tauri::command]
pub async fn check_sync_data(
    app: AppHandle,
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<SyncCheckResult, String> {
    service::check_and_sync_all(&app, state.inner(), force.unwrap_or(false)).await
}
