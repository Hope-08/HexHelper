pub mod analysis;
pub mod commands;
pub mod hotkeys;
pub mod models_api;
pub mod portable;
pub mod service;
pub mod settings;
pub mod state;
pub mod watcher;
pub mod win32_ext;

use hexhelper_core::HotkeyConfig;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;

use crate::hotkeys::HotkeyAction;
use crate::state::AppState;

pub fn run() {
    let _single_instance = match win32_ext::acquire_single_instance() {
        Some(guard) => guard,
        None => return,
    };

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();

    let state = AppState::new();
    let mut initial_hotkeys = state.hotkeys.lock().unwrap().clone();
    if hotkeys::validate_hotkeys(&initial_hotkeys).is_err() {
        initial_hotkeys = HotkeyConfig::default();
        *state.hotkeys.lock().unwrap() = initial_hotkeys.clone();
    }

    let shortcut_plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_shortcuts([
            initial_hotkeys.trigger_analyze.as_str(),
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
                    if let Err(message) = service::trigger_manual_analysis(app) {
                        service::emit_notice(app, message);
                    }
                }
                HotkeyAction::ToggleVisibility => {
                    if let Err(message) = service::toggle_hud_visibility(app) {
                        service::emit_notice(app, message);
                    }
                }
            }
        })
        .build();

    tauri::Builder::default()
        .manage(state)
        .plugin(shortcut_plugin)
        .setup(move |app| {
            service::init_hud_window(app.handle());
            service::apply_main_window_scale(app.handle());

            // 点主控窗右上角关闭按钮默认缩进系统托盘；跨显示器移动时，等拖动停止后再按新屏幕重新适配。
            if let Some(main_win) = app.get_webview_window("main") {
                let win_clone = main_win.clone();
                let (move_tx, move_rx) = std::sync::mpsc::channel::<()>();
                let app_handle = app.handle().clone();
                let mut last_monitor = service::main_monitor_key(app.handle());
                std::thread::spawn(move || {
                    let mut pending = false;
                    loop {
                        match move_rx.recv_timeout(std::time::Duration::from_millis(180)) {
                            Ok(()) => pending = true,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                if !pending {
                                    continue;
                                }
                                pending = false;
                                let current = service::main_monitor_key(&app_handle);
                                if current.is_some() && current != last_monitor {
                                    last_monitor = service::refit_main_window_to_monitor(&app_handle)
                                        .or(current);
                                }
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                });
                main_win.on_window_event(move |event| match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        let _ = win_clone.hide();
                    }
                    WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                        let _ = move_tx.send(());
                    }
                    _ => {}
                });
            }

            // 构建系统托盘
            let show_item = MenuItem::with_id(app, "show", "打开 HexHelper", true, None::<&str>)?;
            let analyze_item =
                MenuItem::with_id(app, "analyze", "立即识卡", true, None::<&str>)?;
            let preview_item =
                MenuItem::with_id(app, "preview", "预览悬浮条样式", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "彻底退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &analyze_item, &preview_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::with_id("hexhelper-tray")
                .menu(&menu)
                .tooltip("HexHelper · 海克斯大乱斗助手")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => service::show_main_window(app),
                    "analyze" => {
                        let _ = service::trigger_manual_analysis(app);
                    }
                    "preview" => {
                        let _ = service::trigger_hud_preview(app);
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        service::show_main_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            tray_builder.build(app)?;

            watcher::spawn_background_tasks(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap,
            commands::get_status,
            commands::set_auto_detect,
            commands::set_hud_theme,
            commands::preview_hud,
            commands::trigger_manual_analyze,
            commands::get_settings,
            commands::save_settings,
            commands::save_hotkeys,
            commands::list_models,
            commands::test_llm_connection,
            commands::check_sync_data,
            commands::minimize_main_window,
            commands::toggle_maximize_main_window,
            commands::hide_main_window,
        ])
        .run(tauri::generate_context!())
        .expect("启动 HexHelper 失败");
}
