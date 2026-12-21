use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

pub const DDRAGON_VERSIONS_URL: &str = "https://ddragon.leagueoflegends.com/api/versions.json";
pub const DDRAGON_CDN_BASE: &str = "https://ddragon.leagueoflegends.com/cdn";
const MANIFEST_FILE: &str = "manifest.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_ICON_NAMES_PER_REQUEST: usize = 64;

/// 业务数据里的简称/旧名与 Data Dragon 全称差异兜底。
const ITEM_ALIASES: &[(&str, &[&str])] = &[
    ("卢登的回声", &["卢登的伙伴", "卢登的激荡", "卢登的回声"]),
    ("卢登的伙伴", &["卢登的伙伴", "卢登的激荡", "卢登的回声"]),
    ("卢登的激荡", &["卢登的激荡", "卢登的伙伴", "卢登的回声"]),
    ("死亡之帽", &["灭世者的死亡之帽"]),
    ("灭世者的死亡之帽", &["灭世者的死亡之帽", "死亡之帽"]),
    ("兰德里", &["兰德里的折磨", "兰德里的苦楚"]),
    ("兰德里的折磨", &["兰德里的折磨", "兰德里的苦楚", "兰德里"]),
    ("兰德里的苦楚", &["兰德里的苦楚", "兰德里的折磨", "兰德里"]),
    ("黑火火炬", &["黯炎火炬", "黑炎火炬", "黑火火炬"]),
    ("黑炎火炬", &["黯炎火炬", "黑炎火炬", "黑火火炬"]),
    ("黯炎火炬", &["黯炎火炬", "黑炎火炬", "黑火火炬"]),
    ("界弓", &["界弓", "界源之弓"]),
    ("界源之弓", &["界源之弓", "界弓"]),
    ("鬼索的狂暴之刃", &["鬼索的狂暴之刃", "狂暴之刃"]),
    ("狂暴之刃", &["狂暴之刃", "鬼索的狂暴之刃"]),
    ("破败王者之刃", &["破败王者之刃", "破败王者"]),
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
struct IconManifest {
    version: String,
    #[serde(default)]
    files: BTreeMap<String, String>,
    /// 由 Data Dragon item.json 的 into / gold / tags 推导出的成装 ID 集合。
    #[serde(default)]
    completed_items: BTreeSet<String>,
}

#[derive(Debug, Deserialize)]
struct DdragonItemsResponse {
    #[serde(default)]
    data: BTreeMap<String, DdragonItem>,
}

#[derive(Debug, Deserialize)]
struct DdragonItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    image: Option<DdragonImage>,
    #[serde(default)]
    into: Option<Vec<String>>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    gold: Option<DdragonGold>,
}

#[derive(Debug, Deserialize)]
struct DdragonGold {
    #[serde(default)]
    total: u64,
    #[serde(default)]
    purchasable: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct DdragonImage {
    #[serde(default)]
    full: String,
}

struct IconStoreState {
    manifest: Option<IconManifest>,
    last_check: Option<Instant>,
    /// key = "{version}/{filename}", value = 内嵌 data URL。
    data_urls: HashMap<String, String>,
}

pub struct ItemIconStore {
    root: PathBuf,
    inner: Mutex<IconStoreState>,
    io_lock: tokio::sync::Mutex<()>,
    refresh_lock: tokio::sync::Mutex<()>,
    client: OnceLock<reqwest::Client>,
}

impl ItemIconStore {
    pub fn new(root: PathBuf) -> Self {
        let manifest = load_manifest(&root.join(MANIFEST_FILE));
        Self {
            root,
            inner: Mutex::new(IconStoreState {
                manifest,
                last_check: None,
                data_urls: HashMap::new(),
            }),
            io_lock: tokio::sync::Mutex::new(()),
            refresh_lock: tokio::sync::Mutex::new(()),
            client: OnceLock::new(),
        }
    }

    /// 启动后在后台检查 Data Dragon 版本并刷新映射表；不阻塞已有本地缓存的使用。
    pub async fn warm(&self) {
        let _ = self.refresh_manifest().await;
    }

    /// 返回当前 Data Dragon 映射推导出的成装 ID 集合；离线且无缓存时为空。
    pub fn completed_item_ids(&self) -> BTreeSet<String> {
        self.inner
            .lock()
            .unwrap()
            .manifest
            .as_ref()
            .map(|manifest| manifest.completed_items.clone())
            .unwrap_or_default()
    }

    /// 解析并缓存请求的装备名称，返回 名称 -> PNG/JPEG Data URL。
    /// 已有本地映射时不等待联网刷新；网络失败或无缓存时返回空映射，由前端回退为单字占位。
    pub async fn resolve(&self, names: Vec<String>) -> HashMap<String, String> {
        let manifest = {
            let cached = self.inner.lock().unwrap().manifest.clone();
            match cached {
                Some(manifest) => manifest,
                None => match self.refresh_manifest().await {
                    Some(manifest) => manifest,
                    None => return HashMap::new(),
                },
            }
        };
        let _guard = self.io_lock.lock().await;

        let mut requested: Vec<(String, String)> = Vec::new();
        let mut seen = HashSet::new();
        for raw in names.into_iter().take(MAX_ICON_NAMES_PER_REQUEST) {
            let name = raw.trim().to_string();
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            if let Some(file) = resolve_item_filename(&manifest.files, &name) {
                requested.push((name, file));
            }
        }
        if requested.is_empty() {
            return HashMap::new();
        }

        let mut unique_files: Vec<String> = requested.iter().map(|(_, file)| file.clone()).collect();
        unique_files.sort();
        unique_files.dedup();

        let version_dir = self.root.join(&manifest.version);
        let already_cached: Vec<(String, bool)> = {
            let state = self.inner.lock().unwrap();
            unique_files
                .iter()
                .map(|file| {
                    let key = format!("{}/{}", manifest.version, file);
                    (file.clone(), state.data_urls.contains_key(&key))
                })
                .collect()
        };
        let mut missing_files = Vec::new();
        for (file, cached) in already_cached {
            if cached {
                continue;
            }
            let from_disk = std::fs::read(version_dir.join(&file))
                .ok()
                .and_then(|bytes| encode_icon_bytes(&bytes));
            if let Some(data_url) = from_disk {
                let key = format!("{}/{}", manifest.version, file);
                self.inner
                    .lock()
                    .unwrap()
                    .data_urls
                    .insert(key, data_url);
                continue;
            }
            missing_files.push(file);
        }

        if !missing_files.is_empty() {
            let client = match self.client() {
                Ok(client) => client.clone(),
                Err(error) => {
                    tracing::debug!("初始化 Data Dragon 客户端失败: {error}");
                    return HashMap::new();
                }
            };
            let mut downloads = tokio::task::JoinSet::new();
            for file in missing_files {
                let client = client.clone();
                let url = format!(
                    "{DDRAGON_CDN_BASE}/{}/img/item/{file}",
                    manifest.version
                );
                let root = self.root.clone();
                let version = manifest.version.clone();
                downloads.spawn(async move {
                    let result = download_icon_bytes(&client, &url, &root, &version, &file).await;
                    (file, result)
                });
            }
            while let Some(joined) = downloads.join_next().await {
                match joined {
                    Ok((file, Ok(bytes))) => {
                        if let Some(data_url) = encode_icon_bytes(&bytes) {
                            let key = format!("{}/{}", manifest.version, file);
                            self.inner
                                .lock()
                                .unwrap()
                                .data_urls
                                .insert(key, data_url);
                        }
                    }
                    Ok((file, Err(error))) => {
                        tracing::debug!("下载装备图标 {file} 失败: {error}");
                    }
                    Err(error) => tracing::debug!("装备图标下载任务异常: {error}"),
                }
            }
        }

        let state = self.inner.lock().unwrap();
        let mut result = HashMap::new();
        for (name, file) in requested {
            let key = format!("{}/{}", manifest.version, file);
            if let Some(data_url) = state.data_urls.get(&key) {
                result.insert(name, data_url.clone());
            }
        }
        result
    }

    fn client(&self) -> Result<&reqwest::Client, String> {
        if let Some(client) = self.client.get() {
            return Ok(client);
        }
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent("HexHelper/0.1")
            .build()
            .map_err(|error| format!("构建 Data Dragon HTTP 客户端失败: {error}"))?;
        let _ = self.client.set(client);
        self.client
            .get()
            .ok_or_else(|| "Data Dragon HTTP 客户端未初始化".to_string())
    }

    async fn refresh_manifest(&self) -> Option<IconManifest> {
        let _guard = self.refresh_lock.lock().await;
        let existing_after_wait = {
            let state = self.inner.lock().unwrap();
            if let Some(manifest) = state.manifest.clone() {
                if state
                    .last_check
                    .is_some_and(|checked_at| checked_at.elapsed() < Duration::from_secs(5))
                {
                    return Some(manifest);
                }
            }
            state.manifest.clone()
        };

        let fetched = self.fetch_latest_manifest().await;
        let mut state = self.inner.lock().unwrap();
        state.last_check = Some(Instant::now());
        match fetched {
            Ok(manifest) => {
                if let Err(error) = save_manifest(&self.root.join(MANIFEST_FILE), &manifest) {
                    tracing::debug!("保存 Data Dragon 装备映射失败: {error}");
                }
                let version_changed = state
                    .manifest
                    .as_ref()
                    .map_or(true, |old| old.version != manifest.version);
                if version_changed {
                    state.data_urls.clear();
                }
                state.manifest = Some(manifest.clone());
                Some(manifest)
            }
            Err(error) => {
                tracing::debug!("刷新 Data Dragon 装备映射失败，使用本地缓存: {error}");
                existing_after_wait.or_else(|| state.manifest.clone())
            }
        }
    }

    async fn fetch_latest_manifest(&self) -> Result<IconManifest, String> {
        let client = self.client()?;
        let versions_text = fetch_text(client, DDRAGON_VERSIONS_URL).await?;
        let versions: Vec<String> =
            serde_json::from_str(&versions_text).map_err(|error| format!("解析版本列表失败: {error}"))?;
        let version = versions
            .into_iter()
            .map(|value| value.trim().to_string())
            .find(|value| !value.is_empty())
            .ok_or_else(|| "Data Dragon 版本列表为空".to_string())?;
        if !is_safe_version(&version) {
            return Err(format!("Data Dragon 版本号异常: {version}"));
        }

        if let Some(existing) = self.inner.lock().unwrap().manifest.clone() {
            if existing.version == version && !existing.files.is_empty() {
                return Ok(existing);
            }
        }

        let item_url = format!("{DDRAGON_CDN_BASE}/{version}/data/zh_CN/item.json");
        let items_text = fetch_text(client, &item_url).await?;
        let (files, completed_items) = parse_ddragon_item_manifest(&items_text)?;
        Ok(IconManifest {
            version,
            files,
            completed_items,
        })
    }
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("请求 {url} 失败: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("请求 {url} 返回 {}", response.status()));
    }
    response
        .text()
        .await
        .map_err(|error| format!("读取 {url} 响应失败: {error}"))
}

async fn download_icon_bytes(
    client: &reqwest::Client,
    url: &str,
    root: &Path,
    version: &str,
    file: &str,
) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("请求失败: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("读取响应失败: {error}"))?
        .to_vec();
    if encode_icon_bytes(&bytes).is_none() {
        return Err("响应内容不是有效图片".to_string());
    }

    let dir = root.join(version);
    std::fs::create_dir_all(&dir).map_err(|error| format!("创建图标目录失败: {error}"))?;
    let path = dir.join(file);
    let tmp = dir.join(format!("{file}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, &bytes).map_err(|error| format!("写入图标缓存失败: {error}"))?;
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    std::fs::rename(&tmp, &path).map_err(|error| format!("替换图标缓存失败: {error}"))?;
    Ok(bytes)
}

/// 依据 Data Dragon 的 into / gold / tags 推导成装：不可再合成、非消耗/饰品、售价达标的可购买装备。
fn is_completed_ddragon_item(id: &str, item: &DdragonItem) -> bool {
    let Ok(numeric_id) = id.parse::<u32>() else {
        return false;
    };
    // 跳过 22xxxx 等模式复制条目，只保留规范装备 ID。
    if numeric_id >= 100_000 {
        return false;
    }
    if item
        .into
        .as_ref()
        .is_some_and(|upgrades| !upgrades.is_empty())
    {
        return false;
    }
    if item.tags.iter().any(|tag| {
        matches!(
            tag.trim(),
            "Consumable" | "Trinket" | "Jungle" | "Lane"
        )
    }) {
        return false;
    }
    let Some(gold) = item.gold.as_ref() else {
        return false;
    };
    if gold.purchasable == Some(false) {
        return false;
    }
    gold.total >= 900
}

fn parse_ddragon_item_manifest(
    json: &str,
) -> Result<(BTreeMap<String, String>, BTreeSet<String>), String> {
    let response: DdragonItemsResponse =
        serde_json::from_str(json).map_err(|error| format!("解析 Data Dragon 装备表失败: {error}"))?;
    let mut best: BTreeMap<String, (u64, String)> = BTreeMap::new();
    let mut completed_items = BTreeSet::new();
    for (id, item) in response.data {
        if is_completed_ddragon_item(&id, &item) {
            completed_items.insert(id.clone());
        }
        let name = item.name.trim();
        if name.is_empty() {
            continue;
        }
        let Some(image) = item.image else {
            continue;
        };
        let Some(file) = safe_icon_filename(&image.full) else {
            continue;
        };
        // Data Dragon 同时包含模式复制条目（如 222503），同名时优先规范数字 ID 最小的图标。
        let numeric_id = id.parse::<u64>().unwrap_or(u64::MAX);
        let replace = best
            .get(name)
            .map_or(true, |(existing_id, _)| numeric_id < *existing_id);
        if replace {
            best.insert(name.to_string(), (numeric_id, file));
        }
    }
    if best.is_empty() {
        return Err("Data Dragon 装备表为空".to_string());
    }
    Ok((
        best.into_iter()
            .map(|(name, (_, file))| (name, file))
            .collect(),
        completed_items,
    ))
}

fn resolve_item_filename(files: &BTreeMap<String, String>, item_name: &str) -> Option<String> {
    let name = item_name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(file) = files.get(name) {
        return Some(file.clone());
    }
    if let Some((_, aliases)) = ITEM_ALIASES.iter().find(|(key, _)| *key == name) {
        for alias in *aliases {
            if let Some(file) = files.get(*alias) {
                return Some(file.clone());
            }
        }
    }
    if name.chars().count() >= 2 {
        for (key, file) in files {
            if key.contains(name) || name.contains(key) {
                return Some(file.clone());
            }
        }
    }
    None
}

fn is_safe_version(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

fn safe_icon_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('.') {
        return None;
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn load_manifest(path: &Path) -> Option<IconManifest> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut manifest: IconManifest = serde_json::from_str(&text).ok()?;
    manifest.version = manifest.version.trim().to_string();
    if !is_safe_version(&manifest.version) {
        return None;
    }
    manifest.files.retain(|name, file| {
        !name.trim().is_empty() && safe_icon_filename(file).as_deref() == Some(file.as_str())
    });
    manifest
        .completed_items
        .retain(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
    if manifest.files.is_empty() {
        return None;
    }
    Some(manifest)
}

fn save_manifest(path: &Path, manifest: &IconManifest) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建图标目录失败: {error}"))?;
    }
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|error| format!("序列化 Data Dragon 映射失败: {error}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, format!("{json}\n")).map_err(|error| format!("写入图标映射失败: {error}"))?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path).map_err(|error| format!("替换图标映射失败: {error}"))
}

fn encode_icon_bytes(bytes: &[u8]) -> Option<String> {
    let mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else {
        return None;
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ddragon_items_and_filters_unsafe_files() {
        let json = r#"{
            "type": "item",
            "data": {
                "3089": { "name": "灭世者的死亡之帽", "image": { "full": "3089.png" }, "gold": { "total": 3600, "purchasable": true }, "tags": ["SpellDamage", "Magic"] },
                "6655": { "name": "卢登的伙伴", "image": { "full": "6655.png" }, "gold": { "total": 2750, "purchasable": true }, "tags": ["SpellDamage", "Mana"] },
                "223135": { "name": "虚空之杖", "image": { "full": "223135.png" }, "gold": { "total": 3000, "purchasable": true }, "tags": ["SpellDamage"] },
                "3135": { "name": "虚空之杖", "image": { "full": "3135.png" }, "gold": { "total": 3000, "purchasable": true }, "tags": ["SpellDamage"] },
                "1027": { "name": "蓝水晶", "image": { "full": "1027.png" }, "into": ["3020", "3070"], "gold": { "total": 350, "purchasable": true }, "tags": ["Mana"] },
                "2003": { "name": "生命药水", "image": { "full": "2003.png" }, "gold": { "total": 50, "purchasable": true }, "tags": ["Consumable"] },
                "3006": { "name": "狂战士胫甲", "image": { "full": "3006.png" }, "gold": { "total": 1100, "purchasable": true }, "tags": ["Boots", "AttackSpeed"] },
                "bad": { "name": "坏路径", "image": { "full": "../evil.png" } },
                "missing": { "name": "缺图" }
            }
        }"#;
        let (files, completed) = parse_ddragon_item_manifest(json).expect("parse ok");
        assert_eq!(files.get("灭世者的死亡之帽").map(String::as_str), Some("3089.png"));
        assert_eq!(files.get("卢登的伙伴").map(String::as_str), Some("6655.png"));
        assert_eq!(files.get("虚空之杖").map(String::as_str), Some("3135.png"));
        assert!(!files.contains_key("坏路径"));
        assert!(!files.contains_key("缺图"));
        assert!(completed.contains("3089"));
        assert!(completed.contains("6655"));
        assert!(completed.contains("3135"));
        assert!(completed.contains("3006"));
        assert!(!completed.contains("1027"));
        assert!(!completed.contains("2003"));
        assert!(!completed.contains("223135"));
    }

    #[test]
    fn resolves_exact_alias_and_containment_names() {
        let mut files = BTreeMap::new();
        files.insert("灭世者的死亡之帽".to_string(), "3089.png".to_string());
        files.insert("卢登的伙伴".to_string(), "6655.png".to_string());
        files.insert("兰德里的折磨".to_string(), "6653.png".to_string());
        files.insert("黯炎火炬".to_string(), "2503.png".to_string());
        files.insert("界源之弓".to_string(), "3110.png".to_string());

        assert_eq!(
            resolve_item_filename(&files, "灭世者的死亡之帽").as_deref(),
            Some("3089.png")
        );
        assert_eq!(
            resolve_item_filename(&files, "死亡之帽").as_deref(),
            Some("3089.png")
        );
        assert_eq!(
            resolve_item_filename(&files, "卢登的回声").as_deref(),
            Some("6655.png")
        );
        assert_eq!(
            resolve_item_filename(&files, "兰德里").as_deref(),
            Some("6653.png")
        );
        assert_eq!(
            resolve_item_filename(&files, "黑火火炬").as_deref(),
            Some("2503.png")
        );
        assert_eq!(
            resolve_item_filename(&files, "界弓").as_deref(),
            Some("3110.png")
        );
        assert_eq!(resolve_item_filename(&files, "").as_deref(), None);
        assert_eq!(resolve_item_filename(&files, "完全不存在的装备").as_deref(), None);
    }

    #[test]
    fn encodes_png_jpeg_and_rejects_non_image() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
        let url = encode_icon_bytes(&png).expect("png");
        assert!(url.starts_with("data:image/png;base64,"));
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
        let url = encode_icon_bytes(&jpeg).expect("jpeg");
        assert!(url.starts_with("data:image/jpeg;base64,"));
        assert!(encode_icon_bytes(b"<html>error</html>").is_none());
        assert!(encode_icon_bytes(&[]).is_none());
    }

    #[test]
    fn manifest_roundtrip_drops_unsafe_entries() {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper-item-icons-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let manifest = IconManifest {
            version: "16.24.1".to_string(),
            files: BTreeMap::from([
                ("灭世者的死亡之帽".to_string(), "3089.png".to_string()),
                ("坏路径".to_string(), "../evil.png".to_string()),
            ]),
            completed_items: BTreeSet::from([
                "3089".to_string(),
                "bad-id".to_string(),
            ]),
        };
        let path = dir.join(MANIFEST_FILE);
        save_manifest(&path, &manifest).unwrap();
        let loaded = load_manifest(&path).expect("load");
        assert_eq!(loaded.version, "16.24.1");
        assert_eq!(loaded.files.len(), 1);
        assert_eq!(loaded.files["灭世者的死亡之帽"], "3089.png");
        assert_eq!(loaded.completed_items.len(), 1);
        assert!(loaded.completed_items.contains("3089"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn safe_icon_filename_rejects_traversal() {
        assert_eq!(safe_icon_filename("3089.png").as_deref(), Some("3089.png"));
        assert_eq!(safe_icon_filename("../3089.png"), None);
        assert_eq!(safe_icon_filename("a/b.png"), None);
        assert_eq!(safe_icon_filename(".hidden.png"), None);
        assert!(!is_safe_version("../16.24"));
        assert!(is_safe_version("16.24.1"));
    }
}
