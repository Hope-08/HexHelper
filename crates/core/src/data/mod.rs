use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub mod tencent;
pub mod tencent_hex;

pub const DEFAULT_REPO_BASE: &str = "https://cdn.jsdelivr.net/gh/czgreat/aramhex-data@main";
pub const FALLBACK_REPO_BASE: &str = "https://raw.githubusercontent.com/czgreat/aramhex-data/main";
pub const DEFAULT_CDRAGON_BASE: &str = "https://raw.communitydragon.org/latest";
pub const DEFAULT_CACHE_PATH: &str = "data/cache/knowledge_bundle.json";

const CDRAGON_AUGMENTS_PATH: &str =
    "/plugins/rcp-be-lol-game-data/global/zh_cn/v1/cherry-augments.json";
const CDRAGON_STRINGTABLE_PATH: &str = "/game/zh_cn/data/menu/en_us/lol.stringtable.json";
const CDRAGON_ITEMS_PATH: &str =
    "/plugins/rcp-be-lol-game-data/global/zh_cn/v1/items.json";
const CDRAGON_KIWI_MODE_DATA_PATH: &str = "/game/maps/modespecificdata/kiwi.bin.json";
const CDRAGON_ARENA_DATA_PATH: &str = "/cdragon/arena/zh_cn.json";

#[derive(Debug, Clone)]
pub struct SyncSource {
    pub repo_base: String,
    pub cdragon_base: String,
    pub timeout: Duration,
}

impl Default for SyncSource {
    fn default() -> Self {
        Self {
            repo_base: DEFAULT_REPO_BASE.to_string(),
            cdragon_base: DEFAULT_CDRAGON_BASE.to_string(),
            timeout: Duration::from_secs(600),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DataError {
    #[error("HTTP 请求失败 ({url}): {source}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("HTTP 状态异常 {status} ({url})")]
    Status { status: u16, url: String },
    #[error("JSON 解析失败 ({context}): {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("数据无效: {0}")]
    Invalid(String),
    #[error("文件读写失败 ({path}): {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BundleMeta {
    pub patch: String,
    pub seq: u64,
    pub snapshot_at: Option<String>,
    pub source_path: String,
    pub hero_count: usize,
    pub augment_count: usize,
    pub described_augment_count: usize,
    #[serde(default)]
    pub item_ranking_version: u32,
}

pub const ITEM_RANKING_VERSION: u32 = 1;
pub const ITEM_LOW_SAMPLE_GAMES: u64 = 3000;
const ARAMHEX_CORE_TOP_N: usize = 3;
const HERO_TOP_ITEMS_N: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HeroItemStat {
    pub item_id: String,
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub wins: u64,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub low_sample: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoreBuild {
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default = "default_true")]
    pub ordered: bool,
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub wins: u64,
    #[serde(default)]
    pub win: f64,
    #[serde(default)]
    pub pick: f64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HeroInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub title: String,
    pub games: u64,
    pub wins: u64,
    pub win_rate: f64,
    #[serde(default)]
    pub pick_rate: f64,
    #[serde(default)]
    pub rank: u32,
    #[serde(default)]
    pub low_sample: bool,
    #[serde(default)]
    pub core_builds: Vec<CoreBuild>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AugmentStat {
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub wins: u64,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub low_sample: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AugmentInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KnowledgeBundle {
    pub meta: BundleMeta,
    pub heroes: BTreeMap<String, HeroInfo>,
    #[serde(default)]
    pub items: BTreeMap<String, String>,
    #[serde(default)]
    pub item_icons: BTreeMap<String, String>,
    #[serde(default)]
    pub hero_top_items: BTreeMap<String, Vec<HeroItemStat>>,
    pub augments: BTreeMap<String, AugmentInfo>,
    pub hero_augments: BTreeMap<String, BTreeMap<String, AugmentStat>>,
    pub top_hero_augments: BTreeMap<String, BTreeMap<String, AugmentStat>>,
}

#[derive(Deserialize)]
struct RawLatest {
    path: String,
    patch: String,
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    snapshot_at: Option<String>,
}

#[derive(Deserialize)]
struct RawHero {
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    games: u64,
    #[serde(default)]
    wins: u64,
    #[serde(default)]
    win_rate: f64,
    #[serde(default)]
    pick_rate: f64,
    #[serde(default)]
    rank: u32,
    #[serde(default)]
    low_sample: bool,
}

#[derive(Deserialize)]
struct RawItemStat {
    #[serde(default)]
    games: u64,
    #[serde(default)]
    wins: u64,
    #[serde(default)]
    win_rate: f64,
    #[serde(default)]
    low_sample: bool,
}

#[derive(Deserialize)]
struct RawAugment {
    name: String,
    #[serde(default)]
    rarity: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CdragonAugment {
    id: u32,
    augment_name_id: String,
    #[serde(rename = "nameTRA")]
    name_tra: String,
    #[serde(default)]
    augment_large_icon_path: String,
    #[serde(default)]
    augment_small_icon_path: String,
}

#[derive(Deserialize)]
struct StringTableFile {
    entries: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CdragonItem {
    id: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    icon_path: String,
}

/// 将 CommunityDragon 内部路径规整为可直接拼接 `global/default/` 的小写相对路径。
pub fn normalize_cdragon_asset_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = trimmed
        .strip_prefix("/lol-game-data/assets/")
        .or_else(|| trimmed.strip_prefix("lol-game-data/assets/"))
        .unwrap_or(trimmed)
        .trim_start_matches('/');
    stripped.to_ascii_lowercase()
}

#[derive(Debug, Default, Clone)]
struct AugmentValues {
    data_values: HashMap<String, f64>,
    calculations: HashMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct CdragonArenaFile {
    #[serde(default)]
    augments: Vec<CdragonArenaAugment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CdragonArenaAugment {
    api_name: String,
    #[serde(default)]
    data_values: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemotePatchMeta {
    pub path: String,
    pub patch: String,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub snapshot_at: Option<String>,
}

/// 仅拉取 ~200B 的 latest.json 探测是否有新补丁或新胜率快照，供启动与定时增量检查。
pub async fn fetch_latest_meta(source: &SyncSource) -> Result<RemotePatchMeta, DataError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("HexHelper/0.1")
        .build()
        .map_err(|source_err| DataError::Request {
            url: "client-build".to_string(),
            source: source_err,
        })?;
    let (repo_base, latest_text) = fetch_latest_text(&client, source).await?;
    let latest_url = format!("{repo_base}/latest.json");
    parse_json(&latest_text, &latest_url)
}

/// 按顺序尝试可用数据源（jsDelivr 镜像优先，失败时回退 GitHub Raw），返回选中的源及 latest.json 内容。
async fn fetch_latest_text(
    client: &reqwest::Client,
    source: &SyncSource,
) -> Result<(String, String), DataError> {
    let primary = source.repo_base.trim_end_matches('/').to_string();
    let bases: Vec<String> = if primary == DEFAULT_REPO_BASE {
        vec![primary, FALLBACK_REPO_BASE.to_string()]
    } else {
        vec![primary]
    };
    let mut last_error = None;
    for base in bases {
        let url = format!("{base}/latest.json");
        match fetch_text(client, &url).await {
            Ok(text) => return Ok((base, text)),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.expect("至少存在一个数据源"))
}

pub async fn sync_and_save(
    source: &SyncSource,
    output_path: &Path,
) -> Result<KnowledgeBundle, DataError> {
    let bundle = fetch_bundle(source).await?;
    write_bundle_atomic(&bundle, output_path)?;
    Ok(bundle)
}

pub async fn fetch_bundle(source: &SyncSource) -> Result<KnowledgeBundle, DataError> {
    let client = reqwest::Client::builder()
        .timeout(source.timeout)
        .user_agent("HexHelper/0.1")
        .build()
        .map_err(|source_err| DataError::Request {
            url: "client-build".to_string(),
            source: source_err,
        })?;

    let cdragon_base = source.cdragon_base.trim_end_matches('/');

    let (repo_base, latest_text) = fetch_latest_text(&client, source).await?;
    let latest_url = format!("{repo_base}/latest.json");
    let latest: RawLatest = parse_json(&latest_text, &latest_url)?;
    let data_path = latest.path.trim_matches('/');
    let data_base = format!("{repo_base}/{data_path}");

    let heroes_url = format!("{data_base}/heroes.json");
    let hero_augments_url = format!("{data_base}/hero_augments.json");
    let augments_url = format!("{data_base}/augments.json");
    let core_builds_url = format!("{data_base}/core_builds.json");
    let hero_items_url = format!("{data_base}/hero_items.json");

    let (heroes_text, hero_augments_text, augments_text, core_builds_text, hero_items_text) = tokio::try_join!(
        fetch_text(&client, &heroes_url),
        fetch_text(&client, &hero_augments_url),
        fetch_text(&client, &augments_url),
        fetch_text(&client, &core_builds_url),
        fetch_text(&client, &hero_items_url),
    )?;

    let top_url = format!("{data_base}/bands/top/hero_augments.json");
    let top_text = match fetch_text(&client, &top_url).await {
        Ok(text) => text,
        Err(DataError::Status { status: 404, .. }) => {
            let high_url = format!("{data_base}/bands/high/hero_augments.json");
            fetch_text(&client, &high_url).await?
        }
        Err(error) => return Err(error),
    };

    let cherry_url = format!("{cdragon_base}{CDRAGON_AUGMENTS_PATH}");
    let stringtable_url = format!("{cdragon_base}{CDRAGON_STRINGTABLE_PATH}");
    let items_url = format!("{cdragon_base}{CDRAGON_ITEMS_PATH}");
    let kiwi_data_url = format!("{cdragon_base}{CDRAGON_KIWI_MODE_DATA_PATH}");
    let arena_data_url = format!("{cdragon_base}{CDRAGON_ARENA_DATA_PATH}");
    let (
        cherry_text,
        stringtable_text,
        items_text,
        kiwi_data_text,
        arena_data_text,
    ) = tokio::try_join!(
        fetch_text(&client, &cherry_url),
        fetch_text(&client, &stringtable_url),
        fetch_text(&client, &items_url),
        fetch_text(&client, &kiwi_data_url),
        fetch_text(&client, &arena_data_url),
    )?;

    build_bundle(
        &latest,
        &heroes_text,
        &hero_augments_text,
        &augments_text,
        &core_builds_text,
        &hero_items_text,
        &top_text,
        &cherry_text,
        &stringtable_text,
        &items_text,
        &kiwi_data_text,
        &arena_data_text,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_bundle(
    latest: &RawLatest,
    heroes_text: &str,
    hero_augments_text: &str,
    augments_text: &str,
    core_builds_text: &str,
    hero_items_text: &str,
    top_text: &str,
    cherry_text: &str,
    stringtable_text: &str,
    items_text: &str,
    kiwi_data_text: &str,
    arena_data_text: &str,
) -> Result<KnowledgeBundle, DataError> {
    let raw_heroes: BTreeMap<String, RawHero> =
        parse_json(heroes_text, "heroes.json")?;
    let raw_augments: BTreeMap<String, RawAugment> =
        parse_json(augments_text, "augments.json")?;
    let hero_augments: BTreeMap<String, BTreeMap<String, AugmentStat>> =
        parse_json(hero_augments_text, "hero_augments.json")?;
    let top_hero_augments: BTreeMap<String, BTreeMap<String, AugmentStat>> =
        parse_json(top_text, "bands/top/hero_augments.json")?;
    let core_builds: BTreeMap<String, Vec<CoreBuild>> =
        parse_json(core_builds_text, "core_builds.json")?;
    let raw_hero_items: BTreeMap<String, BTreeMap<String, RawItemStat>> =
        parse_json(hero_items_text, "hero_items.json")?;
    let cherry: Vec<CdragonAugment> = parse_json(cherry_text, "cherry-augments.json")?;
    let stringtable: StringTableFile = parse_json(stringtable_text, "lol.stringtable.json")?;
    let raw_items: Vec<CdragonItem> = parse_json(items_text, "items.json")?;
    let augment_values = parse_kiwi_augment_values(kiwi_data_text)?;
    let arena_values = parse_arena_values(arena_data_text)?;

    if raw_heroes.is_empty() {
        return Err(DataError::Invalid("heroes.json 为空".to_string()));
    }
    if raw_augments.is_empty() {
        return Err(DataError::Invalid("augments.json 为空".to_string()));
    }
    if hero_augments.is_empty() {
        return Err(DataError::Invalid("hero_augments.json 为空".to_string()));
    }
    if top_hero_augments.is_empty() {
        return Err(DataError::Invalid(
            "bands/top|high/hero_augments.json 为空".to_string(),
        ));
    }

    let mut items = BTreeMap::new();
    let mut item_icons = BTreeMap::new();
    for item in raw_items {
        let id = item.id.to_string();
        if !item.name.trim().is_empty() {
            items.insert(id.clone(), item.name.trim().to_string());
        }
        let icon = normalize_cdragon_asset_path(&item.icon_path);
        if !icon.is_empty() {
            item_icons.insert(id, icon);
        }
    }

    let hero_top_items = build_hero_top_items(raw_hero_items, &items);

    let description_index = DescriptionIndex::new(
        &cherry,
        &stringtable.entries,
        &augment_values,
        &arena_values,
    );

    let heroes = raw_heroes
        .into_iter()
        .map(|(id, raw)| {
            let builds = core_builds
                .get(&id)
                .cloned()
                .map(rank_aramhex_core_builds)
                .unwrap_or_default();
            let hero = HeroInfo {
                id: id.clone(),
                name: raw.name,
                title: raw.title,
                games: raw.games,
                wins: raw.wins,
                win_rate: raw.win_rate,
                pick_rate: raw.pick_rate,
                rank: raw.rank,
                low_sample: raw.low_sample,
                core_builds: builds,
            };
            (id, hero)
        })
        .collect::<BTreeMap<_, _>>();

    let cdragon_by_id: HashMap<u32, &CdragonAugment> =
        cherry.iter().map(|item| (item.id, item)).collect();

    let mut described = 0usize;
    let augments = raw_augments
        .into_iter()
        .map(|(id, raw)| {
            let cdragon_entry = id
                .parse::<u32>()
                .ok()
                .and_then(|numeric_id| cdragon_by_id.get(&numeric_id))
                .copied();
            let description = cdragon_entry
                .and_then(|cdragon| description_index.lookup(cdragon))
                .unwrap_or_default();
            let icon_path = cdragon_entry
                .map(|cdragon| {
                    let raw_icon = if !cdragon.augment_large_icon_path.trim().is_empty() {
                        &cdragon.augment_large_icon_path
                    } else {
                        &cdragon.augment_small_icon_path
                    };
                    normalize_cdragon_asset_path(raw_icon)
                })
                .unwrap_or_default();
            if !description.is_empty() {
                described += 1;
            }
            (
                id.clone(),
                AugmentInfo {
                    id,
                    name: raw.name,
                    rarity: raw.rarity,
                    description,
                    icon_path,
                },
            )
        })
        .collect::<BTreeMap<_, _>>();

    let meta = BundleMeta {
        patch: latest.patch.clone(),
        seq: latest.seq,
        snapshot_at: latest.snapshot_at.clone(),
        source_path: latest.path.clone(),
        hero_count: heroes.len(),
        augment_count: augments.len(),
        described_augment_count: described,
        item_ranking_version: ITEM_RANKING_VERSION,
    };

    Ok(KnowledgeBundle {
        meta,
        heroes,
        items,
        item_icons,
        hero_top_items,
        augments,
        hero_augments,
        top_hero_augments,
    })
}

fn canonical_item_set_key(items: &[String]) -> String {
    let mut sorted: Vec<&str> = items
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted.join("&")
}

fn core_build_win_rate(build: &CoreBuild) -> f64 {
    if build.win > 0.0 {
        build.win
    } else if build.games > 0 {
        build.wins as f64 / build.games as f64
    } else {
        0.0
    }
}

/// aramhex 核心路线规范化：无序套装去重（保留胜率高者）→ 过滤空 items →
/// 按胜率降序、局数降序、套装 key 升序 → 截断至数据源上限 3 条。
pub fn rank_aramhex_core_builds(builds: Vec<CoreBuild>) -> Vec<CoreBuild> {
    let mut deduped: Vec<(String, CoreBuild, f64)> = Vec::new();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    for mut build in builds {
        build.items.retain(|item| !item.trim().is_empty());
        if build.items.is_empty() {
            continue;
        }
        let key = canonical_item_set_key(&build.items);
        let win_rate = core_build_win_rate(&build);
        if let Some(&index) = index_by_key.get(&key) {
            let existing = &mut deduped[index];
            let rate_cmp = win_rate.total_cmp(&existing.2);
            if rate_cmp.is_gt() || (rate_cmp.is_eq() && build.games > existing.1.games) {
                existing.1 = build;
                existing.2 = win_rate;
            }
        } else {
            index_by_key.insert(key.clone(), deduped.len());
            deduped.push((key, build, win_rate));
        }
    }
    deduped.sort_by(|(left_key, left, left_rate), (right_key, right, right_rate)| {
        right_rate
            .total_cmp(left_rate)
            .then_with(|| right.games.cmp(&left.games))
            .then_with(|| left_key.cmp(right_key))
    });
    deduped.truncate(ARAMHEX_CORE_TOP_N);
    deduped.into_iter().map(|(_, build, _)| build).collect()
}

fn build_hero_top_items(
    raw_hero_items: BTreeMap<String, BTreeMap<String, RawItemStat>>,
    items: &BTreeMap<String, String>,
) -> BTreeMap<String, Vec<HeroItemStat>> {
    raw_hero_items
        .into_iter()
        .filter_map(|(hero_id, stats)| {
            let mut main_pool = Vec::new();
            let mut low_pool = Vec::new();
            for (item_id, stat) in stats {
                if stat.games == 0 || !items.contains_key(&item_id) {
                    continue;
                }
                let low_sample = stat.low_sample || stat.games < ITEM_LOW_SAMPLE_GAMES;
                let row = HeroItemStat {
                    item_id,
                    games: stat.games,
                    wins: stat.wins,
                    win_rate: stat.win_rate,
                    low_sample,
                };
                if low_sample {
                    low_pool.push(row);
                } else {
                    main_pool.push(row);
                }
            }
            main_pool.sort_by(|left, right| {
                right
                    .win_rate
                    .total_cmp(&left.win_rate)
                    .then_with(|| right.games.cmp(&left.games))
                    .then_with(|| left.item_id.cmp(&right.item_id))
            });
            main_pool.truncate(HERO_TOP_ITEMS_N);
            if main_pool.len() < HERO_TOP_ITEMS_N {
                low_pool.sort_by(|left, right| {
                    let left_wilson = crate::ranker::wilson_95(left.wins, left.games);
                    let right_wilson = crate::ranker::wilson_95(right.wins, right.games);
                    right_wilson
                        .total_cmp(&left_wilson)
                        .then_with(|| right.games.cmp(&left.games))
                        .then_with(|| left.item_id.cmp(&right.item_id))
                });
                let remaining = HERO_TOP_ITEMS_N - main_pool.len();
                main_pool.extend(low_pool.into_iter().take(remaining));
            }
            (!main_pool.is_empty()).then_some((hero_id, main_pool))
        })
        .collect()
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Result<String, DataError> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|source| DataError::Request {
            url: url.to_string(),
            source,
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(DataError::Status {
            status: status.as_u16(),
            url: url.to_string(),
        });
    }
    response.text().await.map_err(|source| DataError::Request {
        url: url.to_string(),
        source,
    })
}

fn parse_json<T: serde::de::DeserializeOwned>(
    text: &str,
    context: &str,
) -> Result<T, DataError> {
    serde_json::from_str(text).map_err(|source| DataError::Json {
        context: context.to_string(),
        source,
    })
}

fn write_bundle_atomic(bundle: &KnowledgeBundle, output_path: &Path) -> Result<(), DataError> {
    write_json_atomic(bundle, output_path, "knowledge_bundle.json", "knowledge_bundle.json")
}

fn write_json_atomic<T: Serialize>(
    value: &T,
    output_path: &Path,
    default_file_name: &str,
    context: &str,
) -> Result<(), DataError> {
    let json = serde_json::to_vec_pretty(value).map_err(|source| DataError::Json {
        context: context.to_string(),
        source,
    })?;
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| DataError::Io {
            path: parent.display().to_string(),
            source,
        })?;
    }
    let tmp_name = format!(
        "{}.tmp",
        output_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(default_file_name)
    );
    let tmp_path = output_path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, &json).map_err(|source| DataError::Io {
        path: tmp_path.display().to_string(),
        source,
    })?;
    if output_path.exists() {
        std::fs::remove_file(output_path).map_err(|source| DataError::Io {
            path: output_path.display().to_string(),
            source,
        })?;
    }
    std::fs::rename(&tmp_path, output_path).map_err(|source| {
        let _ = std::fs::remove_file(&tmp_path);
        DataError::Io {
            path: output_path.display().to_string(),
            source,
        }
    })?;
    Ok(())
}

pub fn load_bundle(path: &Path) -> Result<KnowledgeBundle, DataError> {
    let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
        path: path.display().to_string(),
        source,
    })?;
    parse_json(&text, &path.display().to_string())
}

struct DescriptionIndex<'a> {
    entries: &'a HashMap<String, String>,
    name_to_stems: HashMap<String, Vec<String>>,
    augment_values: &'a HashMap<u32, AugmentValues>,
    arena_values: &'a HashMap<String, HashMap<String, f64>>,
}

impl<'a> DescriptionIndex<'a> {
    fn new(
        cherry: &[CdragonAugment],
        entries: &'a HashMap<String, String>,
        augment_values: &'a HashMap<u32, AugmentValues>,
        arena_values: &'a HashMap<String, HashMap<String, f64>>,
    ) -> Self {
        let mut name_to_stems: HashMap<String, Vec<String>> = HashMap::new();
        for (key, value) in entries {
            if let Some(stem) = key.strip_suffix("_name") {
                if !value.trim().is_empty() {
                    name_to_stems
                        .entry(value.clone())
                        .or_default()
                        .push(stem.to_string());
                }
            }
        }
        // 保留 cherry 列表的顺序信息（未直接使用，但便于调试/后续扩展）
        let _ = cherry;
        Self {
            entries,
            name_to_stems,
            augment_values,
            arena_values,
        }
    }

    fn lookup(&self, augment: &CdragonAugment) -> Option<String> {
        let lower = augment.augment_name_id.to_lowercase();
        let stem = lower.strip_prefix("aram_").unwrap_or(&lower);
        let resolver = PlaceholderResolver {
            primary: self.augment_values.get(&augment.id),
            fallback: self.arena_values.get(stem),
        };
        let clean = |value: &str| {
            let cleaned = clean_rich_text_with_resolver(value, Some(&resolver));
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        };

        let prefixes = ["cherry_", "kiwi_", "augment_", "kiwi_aram_", "kiwi_augment_"];
        let suffixes = [
            "_tooltipdescription",
            "_summary",
            "_tooltip",
            "_description",
            "_desc",
        ];
        for prefix in prefixes {
            for suffix in suffixes {
                let key = format!("{prefix}{stem}{suffix}");
                if let Some(value) = self.entries.get(&key) {
                    if let Some(cleaned) = clean(value) {
                        return Some(cleaned);
                    }
                }
            }
        }

        if augment.augment_name_id.starts_with("GoH_PentakillAug") {
            if let Some(value) = self.entries.get("kiwi_goh_pentakill_long_desc") {
                if let Some(cleaned) = clean(value) {
                    return Some(cleaned);
                }
            }
        }

        if let Some(stems) = self.name_to_stems.get(&augment.name_tra) {
            for name_stem in stems {
                for suffix in suffixes {
                    let key = format!("{name_stem}{suffix}");
                    if let Some(value) = self.entries.get(&key) {
                        if let Some(cleaned) = clean(value) {
                            return Some(cleaned);
                        }
                    }
                }
            }
        }

        None
    }
}

/// 将 CDragon/stringtable 中的富文本描述清洗为可读纯文本。
pub fn clean_rich_text(raw: &str) -> String {
    clean_rich_text_with_resolver(raw, None)
}

fn clean_rich_text_with_resolver(
    raw: &str,
    resolver: Option<&PlaceholderResolver<'_>>,
) -> String {
    let with_newlines = raw
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br\n>", "\n");

    let mut without_tags = String::with_capacity(with_newlines.len());
    let mut inside_tag = false;
    for ch in with_newlines.chars() {
        match ch {
            '<' => inside_tag = true,
            '>' => inside_tag = false,
            _ if !inside_tag => without_tags.push(ch),
            _ => {}
        }
    }

    let without_braces = remove_wrapped(&without_tags, "{{", "}}", "");
    let without_at = replace_at_placeholders(&without_braces, resolver);
    let without_icons = remove_percent_icons(&without_at);
    let decoded = decode_entities(&without_icons);

    decoded
        .split('\n')
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn remove_wrapped(input: &str, open: &str, close: &str, replacement: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find(open) {
        output.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        if let Some(end) = after_open.find(close) {
            output.push_str(replacement);
            rest = &after_open[end + close.len()..];
        } else {
            rest = after_open;
            break;
        }
    }
    output.push_str(rest);
    output
}

fn replace_at_placeholders(input: &str, resolver: Option<&PlaceholderResolver<'_>>) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('@') {
        output.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('@') else {
            output.push_str(&rest[start..]);
            return output;
        };
        let placeholder = &after[..end];
        if placeholder.is_empty() {
            output.push('@');
        } else {
            match resolver.and_then(|resolver| resolver.resolve(placeholder)) {
                Some(value) => output.push_str(&value),
                None => output.push_str("数值"),
            }
        }
        rest = &after[end + 1..];
    }
    output.push_str(rest);
    output
}

struct PlaceholderResolver<'a> {
    primary: Option<&'a AugmentValues>,
    fallback: Option<&'a HashMap<String, f64>>,
}

impl PlaceholderResolver<'_> {
    fn lookup(&self, key: &str) -> Option<f64> {
        if let Some(primary) = self.primary {
            if let Some(value) = primary.data_values.get(key) {
                return Some(*value);
            }
            if let Some(calculation) = primary.calculations.get(key) {
                if let Some(value) = eval_calculation(calculation, &primary.data_values) {
                    return Some(value);
                }
            }
        }
        self.fallback.and_then(|values| values.get(key).copied())
    }

    fn resolve(&self, expression: &str) -> Option<String> {
        let (value_expression, format) = split_expression_format(expression.trim());
        let (base, operator, operand) = parse_value_operation(value_expression)?;
        let mut value = self.lookup(&base)?;
        match operator {
            Some('*') => value *= operand?,
            Some('/') => {
                let operand = operand?;
                if operand == 0.0 {
                    return None;
                }
                value /= operand;
            }
            _ => {}
        }
        Some(format_value(value, format))
    }
}

fn split_expression_format(expression: &str) -> (&str, Option<&str>) {
    if let Some((prefix, suffix)) = expression.rsplit_once(':') {
        if is_percent_format(suffix) {
            return (prefix, Some(suffix));
        }
        return (suffix, None);
    }
    (expression, None)
}

fn is_percent_format(suffix: &str) -> bool {
    let mut chars = suffix.chars();
    matches!(chars.next(), Some('P') | Some('p'))
        && chars.clone().count() > 0
        && chars.all(|ch| ch.is_ascii_digit())
}

fn parse_value_operation(expression: &str) -> Option<(String, Option<char>, Option<f64>)> {
    let expression = expression.trim();
    if expression.is_empty() {
        return None;
    }
    let Some(index) = expression.find(['*', '/']) else {
        return Some((expression.to_string(), None, None));
    };
    if index == 0 {
        return None;
    }
    let base = expression[..index].trim();
    let operator = expression[index..].chars().next();
    let operand = expression[index + 1..].trim().parse::<f64>().ok()?;
    Some((base.to_string(), operator, Some(operand)))
}

fn format_value(value: f64, format: Option<&str>) -> String {
    if let Some(spec) = format {
        let precision = spec[1..].parse::<usize>().unwrap_or(0);
        return format!("{:.precision$}%", value * 100.0);
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    if rounded.fract() == 0.0 {
        format!("{}", rounded as i64)
    } else {
        let text = format!("{rounded:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn eval_calculation(
    calculation: &serde_json::Value,
    data_values: &HashMap<String, f64>,
) -> Option<f64> {
    let parts = calculation.get("mFormulaParts")?.as_array()?;
    if parts.is_empty() {
        return None;
    }
    let mut total = 0.0;
    for part in parts {
        total += eval_formula_part(part, data_values)?;
    }
    if calculation
        .get("mDisplayAsPercent")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        total *= 100.0;
    }
    Some(total)
}

fn eval_formula_part(
    part: &serde_json::Value,
    data_values: &HashMap<String, f64>,
) -> Option<f64> {
    match part.get("__type")?.as_str()? {
        "NumberCalculationPart" => part.get("mNumber")?.as_f64(),
        "NamedDataValueCalculationPart" => {
            let key = part.get("mDataValue")?.as_str()?;
            data_values.get(key).copied()
        }
        "SumOfSubPartsCalculationPart" => {
            let subparts = part.get("mSubparts")?.as_array()?;
            let mut total = 0.0;
            for subpart in subparts {
                total += eval_formula_part(subpart, data_values)?;
            }
            Some(total)
        }
        "ProductOfSubPartsCalculationPart" => {
            if let (Some(left), Some(right)) = (part.get("mPart1"), part.get("mPart2")) {
                return Some(
                    eval_formula_part(left, data_values)?
                        * eval_formula_part(right, data_values)?,
                );
            }
            let subparts = part.get("mSubparts")?.as_array()?;
            let mut product = 1.0;
            for subpart in subparts {
                product *= eval_formula_part(subpart, data_values)?;
            }
            Some(product)
        }
        _ => None,
    }
}

fn parse_kiwi_augment_values(text: &str) -> Result<HashMap<u32, AugmentValues>, DataError> {
    let root: serde_json::Value =
        parse_json(text, "game/maps/modespecificdata/kiwi.bin.json")?;
    let object = root.as_object().ok_or_else(|| {
        DataError::Invalid("kiwi.bin.json 顶层不是对象".to_string())
    })?;
    let mut roots = Vec::new();
    for (key, value) in object {
        if value.get("__type").and_then(|item| item.as_str()) == Some("AugmentData") {
            if let Some(id) = value.get("AugmentPlatformId").and_then(|item| item.as_u64()) {
                if let Ok(id) = u32::try_from(id) {
                    roots.push((id, key.clone()));
                }
            }
        }
    }
    let mut result = HashMap::new();
    for (id, key) in roots {
        let mut values = AugmentValues::default();
        if let Some(entry) = object.get(&key) {
            collect_augment_values(entry, &mut values);
        }
        let prefix = format!("{key}/");
        for (child_key, child_value) in object {
            if child_key.starts_with(&prefix) && !child_key.contains("/Particles/") {
                collect_augment_values(child_value, &mut values);
            }
        }
        result.insert(id, values);
    }
    Ok(result)
}

fn collect_augment_values(value: &serde_json::Value, out: &mut AugmentValues) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(items) = map.get("DataValues").and_then(|item| item.as_array()) {
                for item in items {
                    let Some(name) = item.get("name").and_then(|field| field.as_str()) else {
                        continue;
                    };
                    let Some(first) = item
                        .get("values")
                        .and_then(|field| field.as_array())
                        .and_then(|values| values.first())
                        .and_then(|field| field.as_f64())
                    else {
                        continue;
                    };
                    out.data_values.entry(name.to_string()).or_insert(first);
                }
            }
            if let Some(calculations) = map
                .get("mSpellCalculations")
                .and_then(|item| item.as_object())
            {
                for (name, calculation) in calculations {
                    out.calculations
                        .entry(name.clone())
                        .or_insert_with(|| calculation.clone());
                }
            }
            for child in map.values() {
                collect_augment_values(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                collect_augment_values(child, out);
            }
        }
        _ => {}
    }
}

fn parse_arena_values(
    text: &str,
) -> Result<HashMap<String, HashMap<String, f64>>, DataError> {
    let file: CdragonArenaFile = parse_json(text, "cdragon/arena/zh_cn.json")?;
    let mut result = HashMap::new();
    for augment in file.augments {
        let values = augment
            .data_values
            .into_iter()
            .filter_map(|(key, value)| {
                arena_first_value(&value).map(|first| (key, first))
            })
            .collect::<HashMap<_, _>>();
        if !values.is_empty() {
            result.insert(augment.api_name.to_lowercase(), values);
        }
    }
    Ok(result)
}

fn arena_first_value(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Array(items) => items.first().and_then(|item| item.as_f64()),
        serde_json::Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn remove_percent_icons(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut output = String::with_capacity(input.len());
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '%'
            && index + 2 < chars.len()
            && chars[index + 1] == 'i'
            && chars[index + 2] == ':'
        {
            if let Some(relative_end) = chars[index + 3..].iter().position(|ch| *ch == '%') {
                index = index + 3 + relative_end + 1;
                continue;
            }
        }
        output.push(chars[index]);
        index += 1;
    }
    output
}

fn decode_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{start_mock, MockResponse};

    #[test]
    fn clean_rich_text_strips_markup_and_placeholders() {
        let raw = "<spellName>欺诈魔术</spellName>：传送并变为<keywordStealth>隐形</keywordStealth>，持续@StealthDuration@秒。<br><br>获得{{ Item_Keyword_OnHit }}%i:scaleCooldown%额外效果 &amp; 冷却。";
        let cleaned = clean_rich_text(raw);
        assert!(!cleaned.contains('<'));
        assert!(!cleaned.contains('@'));
        assert!(!cleaned.contains('{'));
        assert!(!cleaned.contains("%i:"));
        assert!(cleaned.contains("欺诈魔术：传送并变为隐形，持续数值秒。"));
        assert!(cleaned.contains("额外效果 & 冷却。"));
    }

    #[test]
    fn clean_rich_text_keeps_percent_signs_before_broken_icons() {
        let raw = "你的技能可以造成<crit>暴击，造成@CritDamage*100@%总伤害</crit>。<br><br>获得<crit>%i:scaleCrit% @CritGranted@暴击几率</crit>";
        let cleaned = clean_rich_text(raw);
        assert!(!cleaned.contains("%i:"));
        assert!(!cleaned.contains('@'));
        assert!(cleaned.contains("造成数值%总伤害"));
        assert!(cleaned.contains("数值暴击几率"));
    }

    #[test]
    fn clean_rich_text_resolves_data_values_and_formats_numbers() {
        let mut values = AugmentValues::default();
        values.data_values.insert("StartingHaste".to_string(), 60.0);
        values
            .data_values
            .insert("CritDamage".to_string(), 1.4500000476837158);
        values.data_values.insert("MinionAmp".to_string(), 0.4);
        values.data_values.insert("BuffDuration".to_string(), 3.0);
        values.calculations.insert(
            "RangeIncrease".to_string(),
            serde_json::json!({
                "mFormulaParts": [{"__type": "NumberCalculationPart", "mNumber": 150.0}]
            }),
        );
        let resolver = PlaceholderResolver {
            primary: Some(&values),
            fallback: None,
        };
        let cleaned = clean_rich_text_with_resolver(
            "获得@StartingHaste@技能急速，造成@CritDamage*100@%伤害，体型@MinionAmp:P0@，距离@RangeIncrease@，持续@spell.Augment_ShadowRunner:BuffDuration@秒，未知@Missing@。",
            Some(&resolver),
        );
        assert_eq!(
            cleaned,
            "获得60技能急速，造成145%伤害，体型40%，距离150，持续3秒，未知数值。"
        );
    }

    #[test]
    fn description_index_matches_cherry_kiwi_and_name_fallback() {
        let mut entries = HashMap::new();
        entries.insert(
            "cherry_mysticpunch_summary".to_string(),
            "使你的技能冷却缩减@CooldownRefund@秒。".to_string(),
        );
        entries.insert(
            "kiwi_infiniterecursion_tooltip".to_string(),
            "获得@StartingHaste@技能急速。".to_string(),
        );
        entries.insert("kiwi_aram_multishot_name".to_string(), "多重射击".to_string());
        entries.insert(
            "kiwi_aram_multishot_special_note".to_string(),
            "无关".to_string(),
        );
        entries.insert(
            "augment_specializedrecursion_desc".to_string(),
            "任务：用技能命中。".to_string(),
        );
        entries.insert(
            "cherry_specializedrecursion_name".to_string(),
            "急速之追求".to_string(),
        );
        let cherry = vec![
            CdragonAugment {
                id: 1058,
                augment_name_id: "ARAM_MysticPunch".to_string(),
                name_tra: "秘术冲拳".to_string(),
                ..Default::default()
            },
            CdragonAugment {
                id: 1388,
                augment_name_id: "InfiniteRecursion".to_string(),
                name_tra: "无限循环往复".to_string(),
                ..Default::default()
            },
            CdragonAugment {
                id: 2100,
                augment_name_id: "ARAM_SpecializedRecursion".to_string(),
                name_tra: "急速之追求".to_string(),
                ..Default::default()
            },
        ];
        let augment_values = HashMap::new();
        let arena_values = HashMap::new();
        let index = DescriptionIndex::new(&cherry, &entries, &augment_values, &arena_values);
        assert_eq!(
            index.lookup(&cherry[0]).as_deref(),
            Some("使你的技能冷却缩减数值秒。")
        );
        assert_eq!(
            index.lookup(&cherry[1]).as_deref(),
            Some("获得数值技能急速。")
        );
        // name fallback: cherry_specializedrecursion_name 没有直接 desc 键，但 augment_specializedrecursion_desc 存在
        assert_eq!(
            index.lookup(&cherry[2]).as_deref(),
            Some("任务：用技能命中。")
        );
    }

    #[test]
    fn description_index_uses_augment_values_plus_arena_fallback() {
        let mut entries = HashMap::new();
        entries.insert(
            "kiwi_infiniterecursion_summary".to_string(),
            "获得@StartingHaste@技能急速与@ArenaOnly@点护盾。".to_string(),
        );
        let cherry = vec![CdragonAugment {
            id: 1388,
            augment_name_id: "ARAM_InfiniteRecursion".to_string(),
            name_tra: "无限循环往复".to_string(),
            ..Default::default()
        }];
        let mut augment_values = HashMap::new();
        let mut values = AugmentValues::default();
        values
            .data_values
            .insert("StartingHaste".to_string(), 60.0);
        augment_values.insert(1388, values);

        let mut arena_values = HashMap::new();
        let mut arena = HashMap::new();
        arena.insert("ArenaOnly".to_string(), 25.0);
        arena_values.insert("infiniterecursion".to_string(), arena);

        let index =
            DescriptionIndex::new(&cherry, &entries, &augment_values, &arena_values);
        assert_eq!(
            index.lookup(&cherry[0]).as_deref(),
            Some("获得60技能急速与25点护盾。")
        );
    }

    #[test]
    fn parse_arena_values_accepts_array_scalar_and_ignores_unused_fields() {
        let text = r#"{"augments":[{"apiName":"MysticPunch","name":"秘术冲拳","dataValues":{"CooldownRefund":[1.25,1.25],"LegacyScalar":0}}]}"#;
        let values = parse_arena_values(text).expect("arena values parse");
        assert_eq!(values["mysticpunch"]["CooldownRefund"], 1.25);
        assert_eq!(values["mysticpunch"]["LegacyScalar"], 0.0);
    }

    #[test]
    fn description_index_handles_pentakill_generic_tooltip() {
        let mut entries = HashMap::new();
        entries.insert(
            "kiwi_goh_pentakill_long_desc".to_string(),
            "强化你的技能！".to_string(),
        );
        let cherry = vec![CdragonAugment {
            id: 3170,
            augment_name_id: "GoH_PentakillAug_Q".to_string(),
            name_tra: "重型".to_string(),
            ..Default::default()
        }];
        let augment_values = HashMap::new();
        let arena_values = HashMap::new();
        let index = DescriptionIndex::new(&cherry, &entries, &augment_values, &arena_values);
        assert_eq!(index.lookup(&cherry[0]).as_deref(), Some("强化你的技能！"));
    }

    async fn mock_sync_server(fail_heroes: bool) -> crate::test_support::MockServer {
        start_mock(move |req| match req.path.as_str() {
            "/repo/latest.json" => MockResponse::json(
                r#"{"path":"patches/16.24/normal","patch":"16.24","seq":27,"snapshot_at":"2026-12-13T11:00:00+08:00"}"#,
            ),
            "/repo/patches/16.24/normal/heroes.json" => {
                if fail_heroes {
                    MockResponse::status(500, r#"{"error":"boom"}"#)
                } else {
                    MockResponse::json(
                        r#"{"99":{"name":"拉克丝","title":"光辉女郎","games":1000,"wins":490,"win_rate":0.49,"pick_rate":0.1,"rank":1,"low_sample":false}}"#,
                    )
                }
            }
            "/repo/patches/16.24/normal/augments.json" => MockResponse::json(
                r#"{"1388":{"name":"无限循环往复","rarity":"prismatic"}}"#,
            ),
            "/repo/patches/16.24/normal/hero_augments.json" => MockResponse::json(
                r#"{"99":{"1388":{"games":100,"wins":51,"win_rate":0.51,"low_sample":false}}}"#,
            ),
            "/repo/patches/16.24/normal/bands/top/hero_augments.json" => {
                MockResponse::status(404, "not found")
            }
            "/repo/patches/16.24/normal/bands/high/hero_augments.json" => MockResponse::json(
                r#"{"99":{"1388":{"games":40,"wins":24,"win_rate":0.6,"low_sample":false}}}"#,
            ),
            "/repo/patches/16.24/normal/core_builds.json" => MockResponse::json(
                r#"{"99":[
                    {"games":1000,"wins":550,"items":["6655","3089"],"ordered":true,"pick":0.5,"win":0.55},
                    {"games":800,"wins":480,"items":["3089","6655"],"ordered":true,"pick":0.4,"win":0.60},
                    {"games":1200,"wins":576,"items":["6655","3116"],"ordered":true,"pick":0.3,"win":0.48},
                    {"games":500,"wins":290,"items":["3089","3116"],"ordered":true,"pick":0.2,"win":0.58},
                    {"games":900,"wins":432,"items":[""],"ordered":true,"pick":0.1,"win":0.9}
                ]}"#,
            ),
            "/repo/patches/16.24/normal/hero_items.json" => MockResponse::json(
                r#"{"99":{
                    "6655":{"games":8000,"wins":4400,"win_rate":0.55,"low_sample":false},
                    "3089":{"games":5000,"wins":3100,"win_rate":0.62,"low_sample":false},
                    "3116":{"games":1000,"wins":900,"win_rate":0.60,"low_sample":false},
                    "9999":{"games":4000,"wins":2400,"win_rate":0.60,"low_sample":false},
                    "3031":{"games":0,"wins":0,"win_rate":0.0,"low_sample":false}
                }}"#,
            ),
            "/cdragon/plugins/rcp-be-lol-game-data/global/zh_cn/v1/cherry-augments.json" => {
                MockResponse::json(
                    r#"[{"id":1388,"augmentNameId":"InfiniteRecursion","nameTRA":"无限循环往复","summaryDescription":"","rarity":"kPrismatic"}]"#,
                )
            }
            "/cdragon/plugins/rcp-be-lol-game-data/global/zh_cn/v1/items.json" => {
                MockResponse::json(
                    r#"[{"id":6655,"name":"卢登的回声"},{"id":3089,"name":"灭世者的死亡之帽"},{"id":3116,"name":"虚空之杖"}]"#,
                )
            }
            "/cdragon/game/maps/modespecificdata/kiwi.bin.json" => MockResponse::json(
                r#"{
                    "Maps/ModeSpecificData/Augments/InfiniteRecursion":{"AugmentNameId":"InfiniteRecursion","AugmentPlatformId":1388,"RootSpell":"Maps/ModeSpecificData/Augments/InfiniteRecursion/Augment_InfiniteRecursion","__type":"AugmentData"},
                    "Maps/ModeSpecificData/Augments/InfiniteRecursion/Augment_InfiniteRecursion":{"mSpell":{"DataValues":[{"name":"StartingHaste","values":[60.0,60.0,60.0]},{"name":"HastePerStack","values":[3.0,3.0,3.0]}]}}
                }"#,
            ),
            "/cdragon/cdragon/arena/zh_cn.json" => MockResponse::json(r#"{"augments":[]}"#),
            "/cdragon/game/zh_cn/data/menu/en_us/lol.stringtable.json" => MockResponse::json(
                r#"{"entries":{"kiwi_infiniterecursion_summary":"获得@StartingHaste@技能急速，外加每次参与击杀@HastePerStack@技能急速。<br><br>每次参与击杀获得<scaleAbilityHaste>额外技能急速</scaleAbilityHaste>。","kiwi_infiniterecursion_name":"无限循环往复"},"version":1}"#,
            ),
            other => MockResponse::status(404, format!("unexpected {other}")),
        })
        .await
    }

    #[tokio::test]
    async fn sync_builds_and_saves_bundle_with_descriptions_and_fallback() {
        let server = mock_sync_server(false).await;
        let source = SyncSource {
            repo_base: format!("{}/repo", server.base_url),
            cdragon_base: format!("{}/cdragon", server.base_url),
            timeout: Duration::from_secs(10),
        };
        let dir = std::env::temp_dir().join(format!(
            "hexhelper_data_test_{}_{}",
            std::process::id(),
            unique_nanos()
        ));
        let output = dir.join("data/cache/knowledge_bundle.json");

        let bundle = sync_and_save(&source, &output).await.expect("sync ok");
        assert_eq!(bundle.meta.patch, "16.24");
        assert_eq!(bundle.meta.seq, 27);
        assert_eq!(bundle.meta.hero_count, 1);
        assert_eq!(bundle.meta.augment_count, 1);
        assert_eq!(bundle.meta.described_augment_count, 1);
        assert_eq!(bundle.meta.item_ranking_version, ITEM_RANKING_VERSION);

        let hero = bundle.heroes.get("99").expect("hero");
        assert_eq!(hero.name, "拉克丝");
        // 同套无序去重保留胜率高者及其购买顺序，按胜率降序取 3 条并过滤空 items
        assert_eq!(hero.core_builds.len(), 3);
        assert_eq!(hero.core_builds[0].items, vec!["3089", "6655"]);
        assert_eq!(hero.core_builds[1].items, vec!["3089", "3116"]);
        assert_eq!(hero.core_builds[2].items, vec!["6655", "3116"]);
        assert!((hero.core_builds[0].win - 0.60).abs() < 1e-9);
        assert!((hero.core_builds[1].win - 0.58).abs() < 1e-9);
        assert!((hero.core_builds[2].win - 0.48).abs() < 1e-9);

        assert_eq!(
            bundle.items.get("6655").map(String::as_str),
            Some("卢登的回声")
        );
        assert_eq!(
            bundle.items.get("3089").map(String::as_str),
            Some("灭世者的死亡之帽")
        );
        let top_items = bundle.hero_top_items.get("99").expect("hero top items");
        // 主池按胜率降序；低样本高胜率只用于补位且保留 low_sample=true
        assert_eq!(top_items.len(), 3);
        assert_eq!(top_items[0].item_id, "3089");
        assert_eq!(top_items[1].item_id, "6655");
        assert_eq!(top_items[2].item_id, "3116");
        assert!(!top_items[0].low_sample);
        assert!(!top_items[1].low_sample);
        assert!(top_items[2].low_sample);
        assert!(!top_items.iter().any(|stat| stat.item_id == "9999"));
        assert!(!bundle.hero_top_items.contains_key("missing-hero"));

        let augment = bundle.augments.get("1388").expect("augment");
        assert_eq!(augment.name, "无限循环往复");
        assert_eq!(
            augment.description,
            "获得60技能急速，外加每次参与击杀3技能急速。\n每次参与击杀获得额外技能急速。"
        );

        let all = bundle
            .hero_augments
            .get("99")
            .and_then(|map| map.get("1388"))
            .expect("stat");
        assert_eq!(all.games, 100);
        let top = bundle
            .top_hero_augments
            .get("99")
            .and_then(|map| map.get("1388"))
            .expect("top stat");
        assert_eq!(top.games, 40);

        let loaded = load_bundle(&output).expect("load bundle");
        assert_eq!(loaded, bundle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sync_failure_keeps_existing_cache_untouched() {
        let server = mock_sync_server(true).await;
        let source = SyncSource {
            repo_base: format!("{}/repo", server.base_url),
            cdragon_base: format!("{}/cdragon", server.base_url),
            timeout: Duration::from_secs(10),
        };
        let dir = std::env::temp_dir().join(format!(
            "hexhelper_data_test_keep_{}_{}",
            std::process::id(),
            unique_nanos()
        ));
        let output = dir.join("data/cache/knowledge_bundle.json");
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        std::fs::write(&output, "old-cache-content").unwrap();

        let err = sync_and_save(&source, &output).await.expect_err("should fail");
        assert!(matches!(err, DataError::Status { status: 500, .. }));

        let preserved = std::fs::read_to_string(&output).unwrap();
        assert_eq!(preserved, "old-cache-content");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn core_build(items: &[&str], games: u64, wins: u64, win: f64) -> CoreBuild {
        CoreBuild {
            items: items.iter().map(|item| item.to_string()).collect(),
            ordered: true,
            games,
            wins,
            win,
            pick: 0.0,
        }
    }

    #[test]
    fn legacy_bundle_meta_defaults_item_ranking_version_to_zero() {
        let meta: BundleMeta = serde_json::from_str(
            r#"{"patch":"16.24","seq":1,"snapshot_at":null,"source_path":"x","hero_count":1,"augment_count":1,"described_augment_count":0}"#,
        )
        .unwrap();
        assert_eq!(meta.item_ranking_version, 0);
    }

    #[test]
    fn rank_aramhex_core_builds_dedupes_sorts_and_limits() {
        assert_eq!(ITEM_LOW_SAMPLE_GAMES, 3000);
        let ranked = rank_aramhex_core_builds(vec![
            core_build(&["3084", "2502"], 1000, 500, 0.50),
            core_build(&["2502", "3084"], 1200, 660, 0.55),
            core_build(&["3065", ""], 900, 800, 0.0),
            core_build(&["3116"], 800, 360, 0.45),
            core_build(&["3089"], 700, 280, 0.40),
            core_build(&[], 1000, 999, 0.99),
        ]);
        assert_eq!(ranked.len(), ARAMHEX_CORE_TOP_N);
        // win=0 时回退 wins/games≈0.889，保留原 win 字段
        assert_eq!(ranked[0].items, vec!["3065"]);
        assert_eq!(ranked[0].win, 0.0);
        // 同套无序去重保留胜率高者的购买顺序
        assert_eq!(ranked[1].items, vec!["2502", "3084"]);
        assert!((ranked[1].win - 0.55).abs() < 1e-9);
        assert_eq!(ranked[2].items, vec!["3116"]);
        assert!(!ranked.iter().any(|build| build.items == vec!["3089"]));
    }

    #[test]
    fn rank_aramhex_core_builds_breaks_ties_by_games_then_set_key() {
        let ranked = rank_aramhex_core_builds(vec![
            core_build(&["3121"], 200, 100, 0.50),
            core_build(&["2530"], 200, 100, 0.50),
            core_build(&["3097"], 100, 50, 0.50),
        ]);
        let items: Vec<Vec<String>> = ranked.into_iter().map(|build| build.items).collect();
        assert_eq!(items, vec![vec!["2530"], vec!["3121"], vec!["3097"]]);
    }

    fn raw_item_stat(games: u64, wins: u64, win_rate: f64, low_sample: bool) -> RawItemStat {
        RawItemStat {
            games,
            wins,
            win_rate,
            low_sample,
        }
    }

    #[test]
    fn hero_top_items_uses_main_pool_then_wilson_low_sample_fill() {
        let items: BTreeMap<String, String> = ["1", "2", "3", "4", "5"]
            .into_iter()
            .map(|id| (id.to_string(), format!("item{id}")))
            .collect();
        let mut stats = BTreeMap::new();
        stats.insert("1".to_string(), raw_item_stat(5000, 3000, 0.60, false));
        stats.insert("2".to_string(), raw_item_stat(8000, 4400, 0.55, false));
        stats.insert("3".to_string(), raw_item_stat(1000, 900, 0.90, false));
        stats.insert("4".to_string(), raw_item_stat(6000, 3600, 0.60, true));
        stats.insert("5".to_string(), raw_item_stat(0, 0, 0.0, false));
        let mut raw = BTreeMap::new();
        raw.insert("99".to_string(), stats);

        let top = build_hero_top_items(raw, &items).remove("99").unwrap();
        let ids: Vec<&str> = top.iter().map(|row| row.item_id.as_str()).collect();
        assert_eq!(ids, vec!["1", "2", "3", "4"]);
        let flags: Vec<bool> = top.iter().map(|row| row.low_sample).collect();
        assert_eq!(flags, vec![false, false, true, true]);
    }

    #[test]
    fn hero_top_items_caps_main_pool_at_ten_and_skips_low_sample() {
        let mut items = BTreeMap::new();
        let mut stats = BTreeMap::new();
        for index in 0..12u64 {
            let id = format!("{:03}", index + 1);
            items.insert(id.clone(), format!("item{id}"));
            stats.insert(
                id,
                raw_item_stat(4000 + index, 2000, 0.40 + index as f64 * 0.01, false),
            );
        }
        items.insert("999".to_string(), "低样本".to_string());
        stats.insert(
            "999".to_string(),
            raw_item_stat(1000, 900, 0.90, false),
        );
        let mut raw = BTreeMap::new();
        raw.insert("99".to_string(), stats);

        let top = build_hero_top_items(raw, &items).remove("99").unwrap();
        assert_eq!(top.len(), HERO_TOP_ITEMS_N);
        assert_eq!(top[0].item_id, "012");
        assert_eq!(top[9].item_id, "003");
        assert!(top.iter().all(|row| !row.low_sample));
        assert!(!top.iter().any(|row| row.item_id == "999"));
    }

    fn unique_nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }
}
