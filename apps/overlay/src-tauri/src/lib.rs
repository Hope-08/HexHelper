pub mod analysis;
pub mod commands;
pub mod hero_icons;
pub mod item_icons;
pub mod models_api;
pub mod portable;
pub mod service;
pub mod settings;
pub mod state;
pub mod watcher;
pub mod win32_ext;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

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

    tauri::Builder::default()
        .manage(state)
        .setup(move |app| {
            service::init_hud_window(app.handle());
            service::init_item_hud_window(app.handle());
            service::init_champ_select_hud_window(app.handle());
            service::apply_main_window_scale(app.handle());
            if let Some(main_win) = app.get_webview_window("main") {
                // 主窗由前端首帧渲染完成后主动显示；兜底防止前端异常时窗口一直隐藏。
                std::thread::spawn(move || {
                    for _ in 0..30 {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        if main_win.is_visible().unwrap_or(false) {
                            return;
                        }
                    }
                    let _ = main_win.show();
                    let _ = main_win.unminimize();
                });
            }
            let icon_state = app.state::<AppState>().inner().clone();
            let preview_source = *icon_state.item_source.lock().unwrap();
            let preview_mode = *icon_state.item_hud_mode.lock().unwrap();
            let preview_icons = crate::service::item_hud_icon_names(
                &crate::service::preview_item_hud_payload(preview_source, preview_mode),
            );
            tauri::async_runtime::spawn(async move {
                icon_state.item_icons.warm().await;
                if !preview_icons.is_empty() {
                    icon_state.item_icons.resolve(preview_icons).await;
                }
                icon_state.hero_icons.warm().await;
                let preview_heroes: Vec<String> = crate::service::preview_champ_select_hud_payload(
                    *icon_state.champ_select_source.lock().unwrap(),
                )
                .current
                .into_iter()
                .map(|hero| hero.name)
                .collect();
                if !preview_heroes.is_empty() {
                    icon_state.hero_icons.resolve(preview_heroes).await;
                }
            });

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

            // 构建系统托盘：仅保留打开主控台与彻底退出。
            let show_item = MenuItem::with_id(app, "show", "打开 HexHelper", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "彻底退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::with_id("hexhelper-tray")
                .menu(&menu)
                .tooltip("HexHelper · 海克斯大乱斗助手")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => service::show_main_window(app),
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
            commands::set_item_source,
            commands::set_card_source,
            commands::set_champ_select_source,
            commands::set_champ_select_hud_enabled,
            commands::set_item_hud_mode,
            commands::set_item_hud_enabled,
            commands::set_item_hud_always_show,
            commands::set_card_hud_enabled,
            commands::get_item_comparison,
            commands::preview_hud,
            commands::preview_item_hud,
            commands::preview_champ_select_hud,
            commands::resolve_item_icons,
            commands::resolve_hero_icons,
            commands::get_settings,
            commands::save_settings,
            commands::list_models,
            commands::test_llm_connection,
            commands::check_sync_data,
            commands::minimize_main_window,
            commands::toggle_maximize_main_window,
            commands::hide_main_window,
            commands::show_main_window,
        ])
        .run(tauri::generate_context!())
        .expect("启动 HexHelper 失败");
}
