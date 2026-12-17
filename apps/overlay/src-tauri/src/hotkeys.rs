use std::str::FromStr;

use hexhelper_core::HotkeyConfig;
use tauri::{AppHandle, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    Analyze,
    ToggleClickThrough,
    ToggleVisibility,
}

pub fn parse_shortcut(raw: &str) -> Result<Shortcut, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("全局热键不能为空".to_string());
    }
    Shortcut::from_str(trimmed).map_err(|error| format!("热键 '{trimmed}' 无效: {error}"))
}

pub fn validate_hotkeys(hotkeys: &HotkeyConfig) -> Result<(), String> {
    let entries = [
        ("触发识卡", &hotkeys.trigger_analyze),
        ("切换鼠标穿透", &hotkeys.toggle_click_through),
        ("显隐浮窗", &hotkeys.toggle_visibility),
    ];
    let mut ids = Vec::new();
    for (label, raw) in entries {
        let shortcut = parse_shortcut(raw).map_err(|error| format!("{label}: {error}"))?;
        if ids.contains(&shortcut.id()) {
            return Err(format!("全局热键重复: {raw}"));
        }
        ids.push(shortcut.id());
    }
    Ok(())
}

pub fn matches_action(shortcut: &Shortcut, hotkeys: &HotkeyConfig) -> Option<HotkeyAction> {
    let candidates = [
        (HotkeyAction::Analyze, &hotkeys.trigger_analyze),
        (HotkeyAction::ToggleClickThrough, &hotkeys.toggle_click_through),
        (HotkeyAction::ToggleVisibility, &hotkeys.toggle_visibility),
    ];
    for (action, raw) in candidates {
        if let Ok(parsed) = parse_shortcut(raw) {
            if parsed.id() == shortcut.id() {
                return Some(action);
            }
        }
    }
    None
}

pub fn register_hotkeys<R: Runtime>(app: &AppHandle<R>, hotkeys: &HotkeyConfig) -> Result<(), String> {
    validate_hotkeys(hotkeys)?;
    let global = app.global_shortcut();
    global
        .unregister_all()
        .map_err(|error| format!("清理旧全局热键失败: {error}"))?;
    for raw in [
        &hotkeys.trigger_analyze,
        &hotkeys.toggle_click_through,
        &hotkeys.toggle_visibility,
    ] {
        let shortcut = parse_shortcut(raw)?;
        global
            .register(shortcut)
            .map_err(|error| format!("注册全局热键 '{raw}' 失败: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_default_and_custom_hotkeys() {
        let config = HotkeyConfig::default();
        assert_eq!(
            matches_action(&parse_shortcut("F8").unwrap(), &config),
            Some(HotkeyAction::Analyze)
        );
        assert_eq!(
            matches_action(&parse_shortcut("F9").unwrap(), &config),
            Some(HotkeyAction::ToggleClickThrough)
        );
        assert_eq!(
            matches_action(&parse_shortcut("F10").unwrap(), &config),
            Some(HotkeyAction::ToggleVisibility)
        );
        assert_eq!(matches_action(&parse_shortcut("F7").unwrap(), &config), None);

        let custom = HotkeyConfig {
            trigger_analyze: "Ctrl+Shift+A".to_string(),
            toggle_click_through: "F9".to_string(),
            toggle_visibility: "F10".to_string(),
        };
        validate_hotkeys(&custom).unwrap();
        assert_eq!(
            matches_action(&parse_shortcut("Ctrl+Shift+A").unwrap(), &custom),
            Some(HotkeyAction::Analyze)
        );
        assert_eq!(
            matches_action(&parse_shortcut("F9").unwrap(), &custom),
            Some(HotkeyAction::ToggleClickThrough)
        );
    }

    #[test]
    fn rejects_duplicate_and_empty_hotkeys() {
        let duplicate = HotkeyConfig {
            trigger_analyze: "F8".to_string(),
            toggle_click_through: "F8".to_string(),
            toggle_visibility: "F10".to_string(),
        };
        assert!(validate_hotkeys(&duplicate).is_err());

        let empty = HotkeyConfig {
            trigger_analyze: "".to_string(),
            toggle_click_through: "F9".to_string(),
            toggle_visibility: "F10".to_string(),
        };
        assert!(validate_hotkeys(&empty).is_err());
    }
}
