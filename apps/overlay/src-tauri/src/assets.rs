use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hexhelper_core::DEFAULT_CDRAGON_BASE;

const CDRAGON_ASSET_ROOT: &str = "plugins/rcp-be-lol-game-data/global/default";
const MAX_ASSET_BYTES: usize = 2 * 1024 * 1024;

/// 仅允许拉取来自 CommunityDragon 的安全图标相对路径（英雄头像 / 装备 / 海克斯）。
pub fn sanitize_asset_key(raw: &str) -> Option<String> {
    let key = raw.trim().trim_start_matches('/').to_ascii_lowercase();
    if key.is_empty() || key.contains("..") || key.contains('\\') {
        return None;
    }
    let allowed = key.starts_with("v1/champion-icons/") || key.starts_with("assets/");
    if !allowed {
        return None;
    }
    if !(key.ends_with(".png") || key.ends_with(".jpg") || key.ends_with(".jpeg")) {
        return None;
    }
    if !key
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '/' | '_' | '-' | '.'))
    {
        return None;
    }
    Some(key)
}

fn cache_file_path(cache_dir: &Path, key: &str) -> PathBuf {
    let mut path = cache_dir.to_path_buf();
    for segment in key.split('/') {
        path.push(segment);
    }
    path
}

fn mime_for_key(key: &str) -> &'static str {
    if key.ends_with(".jpg") || key.ends_with(".jpeg") {
        "image/jpeg"
    } else {
        "image/png"
    }
}

fn to_data_url(key: &str, bytes: &[u8]) -> String {
    format!("data:{};base64,{}", mime_for_key(key), STANDARD.encode(bytes))
}

/// 按需从本地缓存读取或并发从 CommunityDragon 下载游戏图标，落盘到 `data/cache/assets/`。
pub async fn resolve_assets(cache_dir: &Path, raw_keys: Vec<String>) -> HashMap<String, String> {
    let mut unique = Vec::new();
    let mut seen = HashSet::new();
    for raw in raw_keys {
        if let Some(key) = sanitize_asset_key(&raw) {
            if seen.insert(key.clone()) {
                unique.push(key);
            }
        }
    }
    if unique.is_empty() {
        return HashMap::new();
    }

    let mut resolved = HashMap::new();
    let mut missing = Vec::new();
    for key in unique {
        let local = cache_file_path(cache_dir, &key);
        if let Ok(bytes) = std::fs::read(&local) {
            if !bytes.is_empty() && bytes.len() <= MAX_ASSET_BYTES {
                resolved.insert(key.clone(), to_data_url(&key, &bytes));
                continue;
            }
        }
        missing.push(key);
    }

    if missing.is_empty() {
        return resolved;
    }

    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("HexHelper/0.1")
        .build()
    else {
        return resolved;
    };

    let base = format!(
        "{}/{}",
        DEFAULT_CDRAGON_BASE.trim_end_matches('/'),
        CDRAGON_ASSET_ROOT
    );
    let mut handles = Vec::with_capacity(missing.len());
    for key in missing {
        let client = client.clone();
        let cache_root = cache_dir.to_path_buf();
        let url = format!("{base}/{key}");
        handles.push(tokio::spawn(async move {
            let response = client.get(&url).send().await.ok()?;
            if !response.status().is_success() {
                return None;
            }
            let bytes = response.bytes().await.ok()?;
            if bytes.is_empty() || bytes.len() > MAX_ASSET_BYTES {
                return None;
            }
            let local = cache_file_path(&cache_root, &key);
            if let Some(parent) = local.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&local, &bytes);
            let data_url = to_data_url(&key, &bytes);
            Some((key, data_url))
        }));
    }

    for handle in handles {
        if let Ok(Some((key, data_url))) = handle.await {
            resolved.insert(key, data_url);
        }
    }

    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_allows_valid_cdragon_paths_and_rejects_traversal() {
        assert_eq!(
            sanitize_asset_key("v1/champion-icons/99.png").as_deref(),
            Some("v1/champion-icons/99.png")
        );
        assert_eq!(
            sanitize_asset_key("/ASSETS/Items/Icons2D/3089_Mage_T3_Deathcap.png").as_deref(),
            Some("assets/items/icons2d/3089_mage_t3_deathcap.png")
        );
        assert!(sanitize_asset_key("../secret.png").is_none());
        assert!(sanitize_asset_key("assets/foo.svg").is_none());
        assert!(sanitize_asset_key("http://evil.example/a.png").is_none());
    }
}
