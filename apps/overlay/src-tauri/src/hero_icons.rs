use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::item_icons::{DDRAGON_CDN_BASE, DDRAGON_VERSIONS_URL};

const MANIFEST_FILE: &str = "manifest.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_HERO_NAMES_PER_REQUEST: usize = 32;
const VERSION_CHECK_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
struct HeroIconManifest {
    version: String,
    /// key = 英雄中文名或数字 ID，value = Data Dragon 头像文件名（如 Ahri.png）。
    #[serde(default)]
    files: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct DdragonChampionsResponse {
    #[serde(default)]
    data: BTreeMap<String, DdragonChampion>,
}

#[derive(Debug, Deserialize)]
struct DdragonChampion {
    #[serde(default)]
    key: String,
    #[serde(default)]
    name: String,
    /// 中文 Data Dragon 中 name 是称号（如「黑暗之女」），title 才是常用中文名（如「安妮」）。
    #[serde(default)]
    title: String,
    #[serde(default)]
    image: Option<DdragonChampionImage>,
}

#[derive(Debug, Deserialize)]
struct DdragonChampionImage {
    #[serde(default)]
    full: String,
}

struct HeroIconState {
    manifest: Option<HeroIconManifest>,
    last_check: Option<Instant>,
    /// key = "{version}/{filename}", value = 内嵌 data URL。
    data_urls: HashMap<String, String>,
}

/// 英雄头像缓存：按 Data Dragon 最新版本缓存到 `%APPDATA%\HexHelper\hero-icons\{version}\`。
/// 离线或下载失败时返回空映射，由前端回退为英雄单字占位。
pub struct HeroIconStore {
    root: PathBuf,
    inner: Mutex<HeroIconState>,
    io_lock: tokio::sync::Mutex<()>,
    refresh_lock: tokio::sync::Mutex<()>,
    client: OnceLock<reqwest::Client>,
}

impl HeroIconStore {
    pub fn new(root: PathBuf) -> Self {
        let manifest = load_manifest(&root.join(MANIFEST_FILE));
        Self {
            root,
            inner: Mutex::new(HeroIconState {
                manifest,
                last_check: None,
                data_urls: HashMap::new(),
            }),
            io_lock: tokio::sync::Mutex::new(()),
            refresh_lock: tokio::sync::Mutex::new(()),
            client: OnceLock::new(),
        }
    }

    /// 启动后在后台检查 Data Dragon 版本并刷新英雄映射表；不阻塞已有本地缓存的使用。
    pub async fn warm(&self) {
        let _ = self.refresh_manifest().await;
    }

    /// 解析并缓存请求的英雄头像，返回 请求标识（名称或数字 ID）-> Data URL。
    pub async fn resolve(&self, tokens: Vec<String>) -> HashMap<String, String> {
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
        for raw in tokens.into_iter().take(MAX_HERO_NAMES_PER_REQUEST) {
            let token = raw.trim().to_string();
            if token.is_empty() || !seen.insert(token.clone()) {
                continue;
            }
            if let Some(file) = resolve_hero_filename(&manifest.files, &token) {
                requested.push((token, file));
            }
        }
        if requested.is_empty() {
            return HashMap::new();
        }

        let mut unique_files: Vec<String> = requested.iter().map(|(_, file)| file.clone()).collect();
        unique_files.sort();
        unique_files.dedup();

        let version_dir = self.root.join(&manifest.version);
        let mut missing_files = Vec::new();
        for file in unique_files {
            let key = format!("{}/{}", manifest.version, file);
            if self.inner.lock().unwrap().data_urls.contains_key(&key) {
                continue;
            }
            let from_disk = std::fs::read(version_dir.join(&file))
                .ok()
                .and_then(|bytes| encode_icon_bytes(&bytes));
            if let Some(data_url) = from_disk {
                self.inner.lock().unwrap().data_urls.insert(key, data_url);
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
                    "{DDRAGON_CDN_BASE}/{}/img/champion/{file}",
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
                        tracing::debug!("下载英雄头像 {file} 失败: {error}");
                    }
                    Err(error) => tracing::debug!("英雄头像下载任务异常: {error}"),
                }
            }
        }

        let state = self.inner.lock().unwrap();
        let mut result = HashMap::new();
        for (token, file) in requested {
            let key = format!("{}/{}", manifest.version, file);
            if let Some(data_url) = state.data_urls.get(&key) {
                result.insert(token, data_url.clone());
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

    async fn refresh_manifest(&self) -> Option<HeroIconManifest> {
        let _guard = self.refresh_lock.lock().await;
        let existing_after_wait = {
            let state = self.inner.lock().unwrap();
            if let Some(manifest) = state.manifest.clone() {
                if state
                    .last_check
                    .is_some_and(|checked_at| checked_at.elapsed() < VERSION_CHECK_TTL)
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
                    tracing::debug!("保存 Data Dragon 英雄映射失败: {error}");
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
                tracing::debug!("刷新 Data Dragon 英雄映射失败，使用本地缓存: {error}");
                existing_after_wait.or_else(|| state.manifest.clone())
            }
        }
    }

    async fn fetch_latest_manifest(&self) -> Result<HeroIconManifest, String> {
        let client = self.client()?;
        let versions_text = fetch_text(client, DDRAGON_VERSIONS_URL).await?;
        let versions: Vec<String> = serde_json::from_str(&versions_text)
            .map_err(|error| format!("解析版本列表失败: {error}"))?;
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

        let champion_url = format!("{DDRAGON_CDN_BASE}/{version}/data/zh_CN/champion.json");
        let champion_text = fetch_text(client, &champion_url).await?;
        let files = parse_ddragon_champion_names(&champion_text)?;
        Ok(HeroIconManifest { version, files })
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
    std::fs::create_dir_all(&dir).map_err(|error| format!("创建头像目录失败: {error}"))?;
    let path = dir.join(file);
    let tmp = dir.join(format!("{file}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, &bytes).map_err(|error| format!("写入头像缓存失败: {error}"))?;
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    std::fs::rename(&tmp, &path).map_err(|error| format!("替换头像缓存失败: {error}"))?;
    Ok(bytes)
}

fn parse_ddragon_champion_names(json: &str) -> Result<BTreeMap<String, String>, String> {
    let response: DdragonChampionsResponse = serde_json::from_str(json)
        .map_err(|error| format!("解析 Data Dragon 英雄表失败: {error}"))?;
    let mut files = BTreeMap::new();
    for (key, champion) in response.data {
        let Some(image) = champion.image else {
            continue;
        };
        let Some(file) = safe_icon_filename(&image.full) else {
            continue;
        };
        let name = champion.name.trim();
        if !name.is_empty() {
            files.insert(name.to_string(), file.clone());
        }
        let title = champion.title.trim();
        if !title.is_empty() {
            files.insert(title.to_string(), file.clone());
        }
        let champion_key = champion.key.trim();
        if !champion_key.is_empty() && champion_key.bytes().all(|byte| byte.is_ascii_digit()) {
            files.insert(champion_key.to_string(), file.clone());
        }
        let map_key = key.trim();
        if !map_key.is_empty() {
            files.insert(map_key.to_string(), file);
        }
    }
    if files.is_empty() {
        return Err("Data Dragon 英雄表为空".to_string());
    }
    Ok(files)
}

fn resolve_hero_filename(files: &BTreeMap<String, String>, token: &str) -> Option<String> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if let Some(file) = files.get(token) {
        return Some(file.clone());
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

fn load_manifest(path: &Path) -> Option<HeroIconManifest> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut manifest: HeroIconManifest = serde_json::from_str(&text).ok()?;
    manifest.version = manifest.version.trim().to_string();
    if !is_safe_version(&manifest.version) {
        return None;
    }
    manifest.files.retain(|token, file| {
        !token.trim().is_empty() && safe_icon_filename(file).as_deref() == Some(file.as_str())
    });
    if manifest.files.is_empty() {
        return None;
    }
    Some(manifest)
}

fn save_manifest(path: &Path, manifest: &HeroIconManifest) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建头像目录失败: {error}"))?;
    }
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|error| format!("序列化 Data Dragon 英雄映射失败: {error}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, format!("{json}\n"))
        .map_err(|error| format!("写入头像映射失败: {error}"))?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path).map_err(|error| format!("替换头像映射失败: {error}"))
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
    fn parses_champions_by_name_numeric_key_and_english_key() {
        let json = r#"{
            "type": "champion",
            "data": {
                "Ahri": { "key": "103", "name": "九尾妖狐", "title": "阿狸", "image": { "full": "Ahri.png" } },
                "Yasuo": { "key": "157", "name": "疾风剑豪", "title": "亚索", "image": { "full": "Yasuo.png" } },
                "Bad": { "key": "999", "name": "坏路径", "title": "", "image": { "full": "../evil.png" } },
                "Missing": { "key": "998", "name": "缺图", "title": "无图" }
            }
        }"#;
        let files = parse_ddragon_champion_names(json).expect("parse ok");
        assert_eq!(files.get("九尾妖狐").map(String::as_str), Some("Ahri.png"));
        assert_eq!(files.get("阿狸").map(String::as_str), Some("Ahri.png"));
        assert_eq!(files.get("103").map(String::as_str), Some("Ahri.png"));
        assert_eq!(files.get("Ahri").map(String::as_str), Some("Ahri.png"));
        assert_eq!(files.get("疾风剑豪").map(String::as_str), Some("Yasuo.png"));
        assert_eq!(files.get("亚索").map(String::as_str), Some("Yasuo.png"));
        assert_eq!(files.get("157").map(String::as_str), Some("Yasuo.png"));
        assert!(!files.contains_key("坏路径"));
        assert!(!files.contains_key("缺图"));
        assert!(!files.contains_key("无图"));
        assert_eq!(
            resolve_hero_filename(&files, "九尾妖狐").as_deref(),
            Some("Ahri.png")
        );
        assert_eq!(resolve_hero_filename(&files, "").as_deref(), None);
        assert_eq!(resolve_hero_filename(&files, "不存在").as_deref(), None);
    }

    #[test]
    fn encodes_images_and_rejects_non_image() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
        assert!(encode_icon_bytes(&png)
            .expect("png")
            .starts_with("data:image/png;base64,"));
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
        assert!(encode_icon_bytes(&jpeg)
            .expect("jpeg")
            .starts_with("data:image/jpeg;base64,"));
        assert!(encode_icon_bytes(b"webp-not-supported").is_none());
        assert!(encode_icon_bytes(&[]).is_none());
    }

    #[test]
    fn manifest_roundtrip_drops_unsafe_entries() {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper-hero-icons-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let manifest = HeroIconManifest {
            version: "16.24.1".to_string(),
            files: BTreeMap::from([
                ("九尾妖狐".to_string(), "Ahri.png".to_string()),
                ("坏路径".to_string(), "../evil.png".to_string()),
            ]),
        };
        let path = dir.join(MANIFEST_FILE);
        save_manifest(&path, &manifest).unwrap();
        let loaded = load_manifest(&path).expect("load");
        assert_eq!(loaded.version, "16.24.1");
        assert_eq!(loaded.files.len(), 1);
        assert_eq!(loaded.files["九尾妖狐"], "Ahri.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn safe_names_reject_traversal_and_bad_versions() {
        assert_eq!(safe_icon_filename("Ahri.png").as_deref(), Some("Ahri.png"));
        assert_eq!(safe_icon_filename("../Ahri.png"), None);
        assert_eq!(safe_icon_filename("a/b.png"), None);
        assert_eq!(safe_icon_filename(".hidden.png"), None);
        assert!(!is_safe_version("../16.24"));
        assert!(is_safe_version("16.24.1"));
    }
}
