use std::path::{Path, PathBuf};

use hexhelper_core::AppConfig;

pub const CONFIG_LOCAL_FILE: &str = "config.local.json";
pub const CONFIG_FILE: &str = "config.json";
pub const CONFIG_EXAMPLE_FILE: &str = "config.example.json";
pub const EMBEDDED_CONFIG_EXAMPLE: &str = include_str!("../../../../config.example.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortableRoot {
    pub root: PathBuf,
    pub dev_fallback: bool,
}

/// 绿色便携根目录解析：
/// - 正常使用 exe 同级目录（游戏机便携模式）；
/// - 开发模式下 exe 位于 target/ 且同级没有 data/ 目录时回退到仓库根目录。
pub fn resolve_portable_root(exe_dir: &Path, repo_root: &Path) -> PortableRoot {
    let under_target = exe_dir
        .components()
        .any(|component| component.as_os_str().to_string_lossy().eq_ignore_ascii_case("target"));
    let has_sibling_data = exe_dir.join("data").is_dir();
    if under_target && !has_sibling_data && repo_root.join("Cargo.toml").is_file() {
        PortableRoot {
            root: repo_root.to_path_buf(),
            dev_fallback: true,
        }
    } else {
        PortableRoot {
            root: exe_dir.to_path_buf(),
            dev_fallback: false,
        }
    }
}

/// 运行时探测便携根目录（基于当前可执行文件位置与编译期仓库根）。
pub fn detect_portable_root() -> PortableRoot {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let repo_root = repo_root.canonicalize().unwrap_or(repo_root);
    resolve_portable_root(&exe_dir, &repo_root)
}

pub fn config_read_candidates(config_dir: &Path) -> [PathBuf; 2] {
    [
        config_dir.join(CONFIG_LOCAL_FILE),
        config_dir.join(CONFIG_FILE),
    ]
}

pub fn pick_config_read_path(config_dir: &Path) -> Option<PathBuf> {
    config_read_candidates(config_dir)
        .into_iter()
        .find(|path| path.is_file())
}

/// 用户配置目录：%APPDATA%\HexHelper，与便携目录解耦，重新打包或升级不会丢失配置。
pub fn user_config_dir() -> PathBuf {
    let appdata = std::env::var_os("APPDATA")
        .expect("APPDATA 环境变量未设置，无法定位用户配置目录");
    PathBuf::from(appdata).join("HexHelper")
}

/// 首次切换到用户配置目录时，把便携目录里的旧配置复制过去（不覆盖已有用户配置）。
pub fn migrate_legacy_config(portable_root: &Path, config_dir: &Path) -> Result<(), String> {
    if pick_config_read_path(config_dir).is_some() {
        return Ok(());
    }
    for name in [CONFIG_LOCAL_FILE, CONFIG_FILE] {
        let legacy = portable_root.join(name);
        if legacy.is_file() {
            std::fs::create_dir_all(config_dir).map_err(|error| {
                format!("创建配置目录 {} 失败: {error}", config_dir.display())
            })?;
            std::fs::copy(&legacy, config_dir.join(name))
                .map_err(|error| format!("迁移旧配置 {} 失败: {error}", legacy.display()))?;
            return Ok(());
        }
    }
    Ok(())
}

/// 首次切换到用户配置目录时，把便携 data/ 下的旧布局校准文件复制过去（不覆盖已有布局）。
pub fn migrate_legacy_layout(portable_root: &Path, layout_dir: &Path) -> Result<(), String> {
    let legacy_dir = portable_root.join("data");
    if !legacy_dir.is_dir() {
        return Ok(());
    }
    let entries = std::fs::read_dir(&legacy_dir)
        .map_err(|error| format!("读取旧布局目录 {} 失败: {error}", legacy_dir.display()))?;
    for entry in entries {
        let entry = entry
            .map_err(|error| format!("读取旧布局目录项 {} 失败: {error}", legacy_dir.display()))?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if !(name_text.starts_with("layout_") && name_text.ends_with(".json")) {
            continue;
        }
        let source_path = entry.path();
        if !source_path.is_file() {
            continue;
        }
        let target_path = layout_dir.join(&name);
        if target_path.is_file() {
            continue;
        }
        std::fs::create_dir_all(layout_dir)
            .map_err(|error| format!("创建布局目录 {} 失败: {error}", layout_dir.display()))?;
        std::fs::copy(&source_path, &target_path).map_err(|error| {
            format!("迁移旧布局 {} 失败: {error}", source_path.display())
        })?;
    }
    Ok(())
}

/// 界面保存默认写入用户配置目录的 config.local.json（若已存在）或 config.json，绝不改动 config.example.json。
pub fn config_save_path(config_dir: &Path) -> PathBuf {
    let local = config_dir.join(CONFIG_LOCAL_FILE);
    if local.is_file() {
        local
    } else {
        config_dir.join(CONFIG_FILE)
    }
}

#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: AppConfig,
    pub path: Option<PathBuf>,
    pub source: String,
    pub save_path: PathBuf,
}

pub fn load_config(config_dir: &Path) -> Result<LoadedConfig, String> {
    let save_path = config_save_path(config_dir);
    if let Some(path) = pick_config_read_path(config_dir) {
        let config = AppConfig::load(&path)
            .map_err(|error| format!("读取配置 {} 失败: {error}", path.display()))?;
        let source = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        Ok(LoadedConfig {
            config,
            path: Some(path),
            source,
            save_path,
        })
    } else {
        let config = AppConfig::from_str(EMBEDDED_CONFIG_EXAMPLE)
            .map_err(|error| format!("内置配置模板解析失败: {error}"))?;
        Ok(LoadedConfig {
            config,
            path: None,
            source: "内置模板".to_string(),
            save_path,
        })
    }
}

pub fn save_config(config_dir: &Path, config: &AppConfig) -> Result<PathBuf, String> {
    let path = config_save_path(config_dir);
    if path.file_name().is_some_and(|name| name == CONFIG_EXAMPLE_FILE) {
        return Err("拒绝写入 config.example.json 配置模板".to_string());
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| {
                format!("创建配置目录 {} 失败: {error}", parent.display())
            })?;
        }
    }
    let json = serde_json::to_string_pretty(config)
        .map_err(|error| format!("序列化配置失败: {error}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, format!("{json}\n"))
        .map_err(|error| format!("写入临时配置 {} 失败: {error}", tmp.display()))?;
    if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|error| format!("替换旧配置 {} 失败: {error}", path.display()))?;
    }
    if let Err(error) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("保存配置 {} 失败: {error}", path.display()));
    }
    Ok(path)
}

pub fn mask_api_key(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return "未配置".to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return format!("已配置（{} 位）", chars.len());
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{head}••••{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "hexhelper-portable-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn portable_root_prefers_exe_dir_and_falls_back_from_target() {
        let repo = temp_root("repo");
        std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
        let portable_dir = temp_root("portable");
        let resolved = resolve_portable_root(&portable_dir, &repo);
        assert_eq!(resolved.root, portable_dir);
        assert!(!resolved.dev_fallback);

        let target_dir = repo.join("target").join("release");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dev = resolve_portable_root(&target_dir, &repo);
        assert_eq!(dev.root, repo);
        assert!(dev.dev_fallback);

        // target 目录旁若存在 data/（例如游戏机恰好放在同名目录），仍按便携模式使用 exe 目录。
        std::fs::create_dir_all(target_dir.join("data")).unwrap();
        let with_data = resolve_portable_root(&target_dir, &repo);
        assert_eq!(with_data.root, target_dir);
        assert!(!with_data.dev_fallback);

        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&portable_dir);
    }

    #[test]
    fn config_priority_local_over_json_over_embedded_default_and_never_touches_example() {
        let config_dir = temp_root("config");
        let example_text = "{\"llm\":{\"active_profile\":\"example\",\"profiles\":{\"example\":{\"protocol\":\"openai_chat\",\"model\":\"m\",\"api_key\":\"\"}}}}\n";
        std::fs::write(config_dir.join(CONFIG_EXAMPLE_FILE), example_text).unwrap();

        let loaded = load_config(&config_dir).unwrap();
        assert_eq!(loaded.source, "内置模板");
        assert_eq!(loaded.save_path, config_dir.join(CONFIG_FILE));
        assert_eq!(loaded.config.llm.active_profile, "default");

        let json_text = "{\"llm\":{\"active_profile\":\"json\",\"profiles\":{\"json\":{\"protocol\":\"ollama\",\"model\":\"m\",\"api_key\":\"\"}}}}\n";
        std::fs::write(config_dir.join(CONFIG_FILE), json_text).unwrap();
        let loaded = load_config(&config_dir).unwrap();
        assert_eq!(loaded.source, CONFIG_FILE);
        assert_eq!(loaded.save_path, config_dir.join(CONFIG_FILE));
        assert_eq!(loaded.config.llm.active_profile, "json");

        let local_text = "{\"llm\":{\"active_profile\":\"local\",\"profiles\":{\"local\":{\"protocol\":\"anthropic\",\"model\":\"m\",\"api_key\":\"secret-key-123456\"}}}}\n";
        std::fs::write(config_dir.join(CONFIG_LOCAL_FILE), local_text).unwrap();
        let loaded = load_config(&config_dir).unwrap();
        assert_eq!(loaded.source, CONFIG_LOCAL_FILE);
        assert_eq!(loaded.save_path, config_dir.join(CONFIG_LOCAL_FILE));
        assert_eq!(loaded.config.llm.active_profile, "local");

        let saved = save_config(&config_dir, &loaded.config).unwrap();
        assert_eq!(saved, config_dir.join(CONFIG_LOCAL_FILE));
        assert_eq!(std::fs::read_to_string(config_dir.join(CONFIG_EXAMPLE_FILE)).unwrap(), example_text);
        let reloaded = load_config(&config_dir).unwrap();
        assert_eq!(reloaded.config.llm.active_profile, "local");
        assert_eq!(reloaded.config.hotkeys.trigger_analyze, "Ctrl+F5");
        assert_eq!(reloaded.config.hotkeys.toggle_click_through, "F9");
        assert_eq!(reloaded.config.hotkeys.toggle_visibility, "F10");

        let _ = std::fs::remove_dir_all(&config_dir);
    }

    #[test]
    fn migrates_legacy_portable_config_once_without_overwriting_user_config() {
        let portable_dir = temp_root("legacy-portable");
        let config_dir = temp_root("legacy-user-config");
        let legacy_text = "{\"llm\":{\"active_profile\":\"legacy\",\"profiles\":{\"legacy\":{\"protocol\":\"anthropic\",\"model\":\"m\",\"api_key\":\"secret-key-123456\"}}}}\n";
        std::fs::write(portable_dir.join(CONFIG_FILE), legacy_text).unwrap();

        migrate_legacy_config(&portable_dir, &config_dir).unwrap();
        let migrated = load_config(&config_dir).unwrap();
        assert_eq!(migrated.source, CONFIG_FILE);
        assert_eq!(migrated.save_path, config_dir.join(CONFIG_FILE));
        assert_eq!(migrated.config.llm.active_profile, "legacy");
        assert_eq!(migrated.config.llm.profiles["legacy"].api_key, "secret-key-123456");

        let user_text = "{\"llm\":{\"active_profile\":\"user\",\"profiles\":{\"user\":{\"protocol\":\"ollama\",\"model\":\"m\",\"api_key\":\"\"}}}}\n";
        std::fs::write(config_dir.join(CONFIG_LOCAL_FILE), user_text).unwrap();
        migrate_legacy_config(&portable_dir, &config_dir).unwrap();
        assert_eq!(load_config(&config_dir).unwrap().source, CONFIG_LOCAL_FILE);
        assert_eq!(load_config(&config_dir).unwrap().config.llm.active_profile, "user");

        let _ = std::fs::remove_dir_all(&portable_dir);
        let _ = std::fs::remove_dir_all(&config_dir);
    }

    #[test]
    fn migrates_legacy_layout_files_once_without_overwriting_user_layout() {
        let portable_dir = temp_root("legacy-layout-portable");
        let layout_dir = temp_root("legacy-layout-user");
        std::fs::create_dir_all(portable_dir.join("data")).unwrap();
        let legacy_file = portable_dir.join("data").join("layout_2560x1440.json");
        std::fs::write(&legacy_file, "{\"slots\":[]}\n").unwrap();
        std::fs::write(portable_dir.join("data").join("layout_notes.txt"), "ignore").unwrap();

        migrate_legacy_layout(&portable_dir, &layout_dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(layout_dir.join("layout_2560x1440.json")).unwrap(),
            "{\"slots\":[]}\n"
        );
        assert!(!layout_dir.join("layout_notes.txt").exists());

        std::fs::write(layout_dir.join("layout_2560x1440.json"), "{\"slots\":[\"user\"]}\n").unwrap();
        migrate_legacy_layout(&portable_dir, &layout_dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(layout_dir.join("layout_2560x1440.json")).unwrap(),
            "{\"slots\":[\"user\"]}\n"
        );

        let _ = std::fs::remove_dir_all(&portable_dir);
        let _ = std::fs::remove_dir_all(&layout_dir);
    }

    #[test]
    fn masks_api_keys_without_leaking_secret() {
        assert_eq!(mask_api_key(""), "未配置");
        assert_eq!(mask_api_key("  "), "未配置");
        assert_eq!(mask_api_key("short"), "已配置（5 位）");
        let masked = mask_api_key("sk-1234567890abcdef");
        assert_eq!(masked, "sk-1••••cdef");
        assert!(!masked.contains("567890"));
    }
}
