pub mod analysis;
pub mod assets;
pub mod calibration;
pub mod commands;
pub mod hotkeys;
pub mod portable;
pub mod service;
pub mod settings;
pub mod state;

use hexhelper_core::HotkeyConfig;
use tauri::Manager;
use tauri_plugin_global_shortcut::ShortcutState;

use crate::hotkeys::HotkeyAction;
use crate::portable::{detect_portable_root, load_config};
use crate::state::AppState;

pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();

    let portable = detect_portable_root();
    let mut initial_hotkeys = load_config(&portable.root)
        .map(|loaded| loaded.config.hotkeys)
        .unwrap_or_default();
    if hotkeys::validate_hotkeys(&initial_hotkeys).is_err() {
        initial_hotkeys = HotkeyConfig::default();
    }

    let shortcut_plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_shortcuts([
            initial_hotkeys.trigger_analyze.as_str(),
            initial_hotkeys.toggle_click_through.as_str(),
            initial_hotkeys.toggle_visibility.as_str(),
        ])
        .expect("已校验的全局热键必须可解析")
        .with_handler(|app, shortcut, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            let state = app.state::<AppState>();
            let hotkeys = state.hotkeys.lock().unwrap().clone();
            let Some(action) = hotkeys::matches_action(shortcut, &hotkeys) else {
                return;
            };
            match action {
                HotkeyAction::Analyze => {
                    if let Err(message) = service::start_analysis(app) {
                        service::emit_analysis_error(app, 0, message);
                    }
                }
                HotkeyAction::ToggleClickThrough => {
                    if let Err(message) = service::toggle_click_through(app) {
                        service::emit_notice(app, message);
                    }
                }
                HotkeyAction::ToggleVisibility => {
                    if let Err(message) = service::toggle_visibility(app) {
                        service::emit_notice(app, message);
                    }
                }
            }
        })
        .build();

    tauri::Builder::default()
        .plugin(shortcut_plugin)
        .setup(move |app| {
            let state = AppState::new();
            *state.hotkeys.lock().unwrap() = initial_hotkeys;
            app.manage(state);
            if let Some(window) = app.get_webview_window("main") {
                service::apply_window_hud_geometry(&window, "hud");
                let _ = window.set_ignore_cursor_events(false);
                let _ = window.set_always_on_top(true);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap,
            commands::get_status,
            commands::set_mode,
            commands::trigger_analysis,
            commands::mark_picked,
            commands::clear_picked,
            commands::toggle_click_through,
            commands::set_click_through,
            commands::toggle_visibility,
            commands::set_hud_mode,
            commands::resolve_game_assets,
            commands::get_settings,
            commands::save_settings,
            commands::test_llm_connection,
            commands::sync_data,
            commands::ensure_ocr_models,
            commands::get_calibration_view,
            commands::load_calibration_frame,
            commands::test_calibration_ocr,
            commands::save_calibration_layout,
        ])
        .run(tauri::generate_context!())
        .expect("启动 HexHelper 悬浮窗失败");
}
