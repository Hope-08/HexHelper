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

pub fn config_read_candidates(root: &Path) -> [PathBuf; 3] {
    [
        root.join(CONFIG_LOCAL_FILE),
        root.join(CONFIG_FILE),
        root.join(CONFIG_EXAMPLE_FILE),
    ]
}

pub fn pick_config_read_path(root: &Path) -> Option<PathBuf> {
    config_read_candidates(root)
        .into_iter()
        .find(|path| path.is_file())
}

/// 界面保存默认写入便携目录的 config.local.json（若已存在）或 config.json，绝不改动 config.example.json。
pub fn config_save_path(root: &Path) -> PathBuf {
    let local = root.join(CONFIG_LOCAL_FILE);
    if local.is_file() {
        local
    } else {
        root.join(CONFIG_FILE)
    }
}

#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: AppConfig,
    pub path: Option<PathBuf>,
    pub source: String,
    pub save_path: PathBuf,
}

pub fn load_config(root: &Path) -> Result<LoadedConfig, String> {
    let save_path = config_save_path(root);
    if let Some(path) = pick_config_read_path(root) {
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

pub fn save_config(root: &Path, config: &AppConfig) -> Result<PathBuf, String> {
    let path = config_save_path(root);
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
    fn config_priority_local_over_json_over_example_and_never_touches_example() {
        let root = temp_root("config");
        let example_text = "{\"llm\":{\"active_profile\":\"example\",\"profiles\":{\"example\":{\"protocol\":\"openai_chat\",\"model\":\"m\",\"api_key\":\"\"}}}}\n";
        std::fs::write(root.join(CONFIG_EXAMPLE_FILE), example_text).unwrap();

        let loaded = load_config(&root).unwrap();
        assert_eq!(loaded.source, CONFIG_EXAMPLE_FILE);
        assert_eq!(loaded.save_path, root.join(CONFIG_FILE));
        assert_eq!(loaded.config.llm.active_profile, "example");

        let json_text = "{\"llm\":{\"active_profile\":\"json\",\"profiles\":{\"json\":{\"protocol\":\"ollama\",\"model\":\"m\",\"api_key\":\"\"}}}}\n";
        std::fs::write(root.join(CONFIG_FILE), json_text).unwrap();
        let loaded = load_config(&root).unwrap();
        assert_eq!(loaded.source, CONFIG_FILE);
        assert_eq!(loaded.save_path, root.join(CONFIG_FILE));
        assert_eq!(loaded.config.llm.active_profile, "json");

        let local_text = "{\"llm\":{\"active_profile\":\"local\",\"profiles\":{\"local\":{\"protocol\":\"anthropic\",\"model\":\"m\",\"api_key\":\"secret-key-123456\"}}}}\n";
        std::fs::write(root.join(CONFIG_LOCAL_FILE), local_text).unwrap();
        let loaded = load_config(&root).unwrap();
        assert_eq!(loaded.source, CONFIG_LOCAL_FILE);
        assert_eq!(loaded.save_path, root.join(CONFIG_LOCAL_FILE));
        assert_eq!(loaded.config.llm.active_profile, "local");

        let saved = save_config(&root, &loaded.config).unwrap();
        assert_eq!(saved, root.join(CONFIG_LOCAL_FILE));
        assert_eq!(std::fs::read_to_string(root.join(CONFIG_EXAMPLE_FILE)).unwrap(), example_text);
        let reloaded = load_config(&root).unwrap();
        assert_eq!(reloaded.config.llm.active_profile, "local");
        assert_eq!(reloaded.config.hotkeys.trigger_analyze, "F8");
        assert_eq!(reloaded.config.hotkeys.toggle_click_through, "F9");
        assert_eq!(reloaded.config.hotkeys.toggle_visibility, "F10");

        let _ = std::fs::remove_dir_all(&root);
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
