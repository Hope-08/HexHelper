use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::DataError;

pub const TENCENT_HERO_RANK_URL: &str =
    "https://mlol.qt.qq.com/go/battle_info/odp_proxy/fuwen_hero_rank";
pub const TENCENT_REFERER: &str = "https://101.qq.com/";
pub const TENCENT_SHOWRATE_MIN_BP: u32 = 100;
pub const TENCENT_SHOWRATE_LOW_TAG_BP: u32 = 200;
pub const TENCENT_CORE_TOP_N: usize = 5;
pub const TENCENT_ITEM_TOP_N: usize = 10;
pub const TENCENT_TIMEOUT: Duration = Duration::from_secs(20);
pub const TENCENT_FETCH_CONCURRENCY: usize = 5;
pub const TENCENT_CACHE_FILE: &str = "tencent_items.json";
pub const TENCENT_CACHE_SCHEMA_VERSION: u32 = 1;

pub const TENCENT_ITEM_NAME_FALLBACKS: &[(&str, &str)] = &[
    ("2530", "歌之权冠"),
    ("3097", "岚切"),
    ("3121", "末日寒冬"),
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentItemCache {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub data_date: String,
    #[serde(default)]
    pub fetched_at: String,
    #[serde(default)]
    pub heroes: BTreeMap<String, TencentHeroItems>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHeroItems {
    #[serde(default)]
    pub hero_id: String,
    #[serde(default)]
    pub data_date: String,
    #[serde(default)]
    pub cores: Vec<TencentCoreRoute>,
    #[serde(default)]
    pub top_items: Vec<TencentItemStat>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentCoreRoute {
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub show_rate: f64,
    #[serde(default)]
    pub low_share: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentItemStat {
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub show_rate: f64,
    #[serde(default)]
    pub low_share: bool,
}

/// 优先使用 bundle 物品名，其次腾讯静态兜底表，均缺失时返回 `#<id>`。
pub fn resolve_tencent_item_name(item_id: &str, bundle_items: &BTreeMap<String, String>) -> String {
    if let Some(name) = bundle_items.get(item_id) {
        return name.clone();
    }
    for (fallback_id, name) in TENCENT_ITEM_NAME_FALLBACKS {
        if *fallback_id == item_id {
            return (*name).to_string();
        }
    }
    format!("#{item_id}")
}

struct RawCoreEntry {
    key: String,
    items: Vec<String>,
    winrate: i64,
    showrate: i64,
}

struct RawItemEntry {
    key: String,
    item_id: String,
    winrate: i64,
    showrate: i64,
}

fn canonical_item_set_key(items: &[String]) -> String {
    let mut sorted: Vec<&str> = items.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted.join("&")
}

fn compare_original_key(left: &str, right: &str) -> std::cmp::Ordering {
    match (left.parse::<u32>(), right.parse::<u32>()) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        _ => left.cmp(right),
    }
}

pub(super) fn parse_dtstat_date(value: Option<&Value>) -> Result<String, DataError> {
    let raw = match value {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(number)) => number.to_string(),
        _ => return Err(DataError::Invalid("dtstatdate 缺失".to_string())),
    };
    if raw.len() != 8 || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DataError::Invalid(format!("dtstatdate 非 8 位数字: {raw}")));
    }
    Ok(format!("{}-{}-{}", &raw[0..4], &raw[4..6], &raw[6..8]))
}

fn parse_embedded_object(
    inner: &Value,
    field: &str,
) -> Result<Map<String, Value>, DataError> {
    let value = inner
        .get(field)
        .ok_or_else(|| DataError::Invalid(format!("缺少 {field}")))?;
    let parsed = match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err(DataError::Invalid(format!("{field} 为空")));
            }
            serde_json::from_str::<Value>(trimmed).map_err(|source| DataError::Json {
                context: field.to_string(),
                source,
            })?
        }
        Value::Object(_) => value.clone(),
        _ => return Err(DataError::Invalid(format!("{field} 类型无效"))),
    };
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err(DataError::Invalid(format!("{field} 不是 JSON 对象"))),
    }
}

fn parse_raw_core(key: &str, value: &Value) -> Option<RawCoreEntry> {
    let object = value.as_object()?;
    let items: Vec<String> = object
        .get("itemcore")
        .and_then(Value::as_str)?
        .split('&')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(RawCoreEntry {
        key: key.to_string(),
        items,
        winrate: object.get("winrate").and_then(Value::as_i64).unwrap_or(0),
        showrate: object.get("showrate").and_then(Value::as_i64).unwrap_or(0),
    })
}

fn parse_raw_item(key: &str, value: &Value) -> Option<RawItemEntry> {
    let object = value.as_object()?;
    let item_id = match object.get("itemone")? {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    if item_id.is_empty() {
        return None;
    }
    Some(RawItemEntry {
        key: key.to_string(),
        item_id,
        winrate: object.get("winrate").and_then(Value::as_i64).unwrap_or(0),
        showrate: object.get("showrate").and_then(Value::as_i64).unwrap_or(0),
    })
}

fn normalize_tencent_cores(raw_cores: Vec<RawCoreEntry>) -> Vec<TencentCoreRoute> {
    let mut sorted = raw_cores;
    sorted.sort_by(|left, right| {
        right
            .showrate
            .cmp(&left.showrate)
            .then_with(|| right.winrate.cmp(&left.winrate))
            .then_with(|| compare_original_key(&left.key, &right.key))
    });
    let mut seen = HashSet::new();
    let mut deduped: Vec<(String, RawCoreEntry)> = Vec::new();
    for raw in sorted {
        let key = canonical_item_set_key(&raw.items);
        if !seen.insert(key.clone()) {
            continue;
        }
        deduped.push((key, raw));
    }
    deduped.retain(|(_, raw)| raw.showrate >= TENCENT_SHOWRATE_MIN_BP as i64);
    deduped.sort_by(|(left_key, left), (right_key, right)| {
        right
            .winrate
            .cmp(&left.winrate)
            .then_with(|| right.showrate.cmp(&left.showrate))
            .then_with(|| left_key.cmp(right_key))
    });
    deduped.truncate(TENCENT_CORE_TOP_N);
    deduped
        .into_iter()
        .map(|(_, raw)| TencentCoreRoute {
            items: raw.items,
            win_rate: raw.winrate as f64 / 10_000.0,
            show_rate: raw.showrate as f64 / 10_000.0,
            low_share: raw.showrate < TENCENT_SHOWRATE_LOW_TAG_BP as i64,
        })
        .collect()
}

fn normalize_tencent_items(raw_items: Vec<RawItemEntry>) -> Vec<TencentItemStat> {
    let mut sorted = raw_items;
    sorted.sort_by(|left, right| {
        right
            .showrate
            .cmp(&left.showrate)
            .then_with(|| right.winrate.cmp(&left.winrate))
            .then_with(|| compare_original_key(&left.key, &right.key))
    });
    let mut seen = HashSet::new();
    let mut deduped: Vec<RawItemEntry> = Vec::new();
    for raw in sorted {
        if !seen.insert(raw.item_id.clone()) {
            continue;
        }
        deduped.push(raw);
    }
    deduped.retain(|raw| raw.showrate >= TENCENT_SHOWRATE_MIN_BP as i64);
    deduped.sort_by(|left, right| {
        right
            .winrate
            .cmp(&left.winrate)
            .then_with(|| right.showrate.cmp(&left.showrate))
            .then_with(|| left.item_id.cmp(&right.item_id))
    });
    deduped.truncate(TENCENT_ITEM_TOP_N);
    deduped
        .into_iter()
        .map(|raw| TencentItemStat {
            item_id: raw.item_id,
            win_rate: raw.winrate as f64 / 10_000.0,
            show_rate: raw.showrate as f64 / 10_000.0,
            low_share: raw.showrate < TENCENT_SHOWRATE_LOW_TAG_BP as i64,
        })
        .collect()
}

/// 解析腾讯国服英雄装备排行响应并完成过滤/去重/排序/截断。
pub fn parse_tencent_hero_response(
    hero_id: &str,
    body: &str,
) -> Result<TencentHeroItems, DataError> {
    let root: Value = serde_json::from_str(body).map_err(|source| DataError::Json {
        context: format!("tencent response (hero={hero_id})"),
        source,
    })?;
    let code = root
        .get("code")
        .and_then(Value::as_i64)
        .ok_or_else(|| DataError::Invalid("腾讯接口响应缺少 code".to_string()))?;
    if code != 0 {
        return Err(DataError::Invalid(format!("腾讯接口返回 code={code}")));
    }
    let r15318 = root
        .pointer("/data/_fieldValues/R15318")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| {
            DataError::Invalid("腾讯接口响应缺少 data._fieldValues.R15318".to_string())
        })?;
    let inner: Value = serde_json::from_str(r15318).map_err(|source| DataError::Json {
        context: format!("R15318 (hero={hero_id})"),
        source,
    })?;
    if !inner.is_object() {
        return Err(DataError::Invalid("R15318 不是 JSON 对象".to_string()));
    }
    let data_date = parse_dtstat_date(inner.get("dtstatdate"))?;

    let core_map = parse_embedded_object(&inner, "itemcore_json")?;
    if core_map.is_empty() {
        return Err(DataError::Invalid("itemcore_json 为空".to_string()));
    }
    let raw_cores: Vec<RawCoreEntry> = core_map
        .iter()
        .filter_map(|(key, value)| parse_raw_core(key, value))
        .collect();
    if raw_cores.is_empty() {
        return Err(DataError::Invalid("itemcore_json 无有效条目".to_string()));
    }

    let item_map = parse_embedded_object(&inner, "itemone_json")?;
    let raw_items: Vec<RawItemEntry> = item_map
        .iter()
        .filter_map(|(key, value)| parse_raw_item(key, value))
        .collect();

    let cores = normalize_tencent_cores(raw_cores);
    let top_items = normalize_tencent_items(raw_items);
    if cores.is_empty() && top_items.is_empty() {
        return Err(DataError::Invalid("腾讯装备数据为空".to_string()));
    }

    Ok(TencentHeroItems {
        hero_id: hero_id.to_string(),
        data_date,
        cores,
        top_items,
    })
}

fn validate_hero_id(hero_id: &str) -> Result<&str, DataError> {
    let trimmed = hero_id.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DataError::Invalid(format!("英雄 ID 非法: {hero_id:?}")));
    }
    Ok(trimmed)
}

fn build_tencent_client() -> Result<reqwest::Client, DataError> {
    reqwest::Client::builder()
        .timeout(TENCENT_TIMEOUT)
        .user_agent("HexHelper/0.1")
        .build()
        .map_err(|source| DataError::Request {
            url: "client-build".to_string(),
            source,
        })
}

async fn fetch_tencent_hero_with_client(
    client: &reqwest::Client,
    hero_id: &str,
) -> Result<TencentHeroItems, DataError> {
    let hero_id = validate_hero_id(hero_id)?;
    let url = format!("{TENCENT_HERO_RANK_URL}?championid={hero_id}");
    let response = client
        .get(&url)
        .header(reqwest::header::REFERER, TENCENT_REFERER)
        .send()
        .await
        .map_err(|source| DataError::Request {
            url: url.clone(),
            source,
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(DataError::Status {
            status: status.as_u16(),
            url,
        });
    }
    let body = response
        .text()
        .await
        .map_err(|source| DataError::Request { url, source })?;
    parse_tencent_hero_response(hero_id, &body)
}

pub async fn fetch_tencent_hero(hero_id: &str) -> Result<TencentHeroItems, DataError> {
    let client = build_tencent_client()?;
    fetch_tencent_hero_with_client(&client, hero_id).await
}

/// 并发刷新多个英雄的腾讯装备数据；返回 (新缓存, 本轮失败的英雄 ID 列表)。
/// 失败英雄保留 existing 中的旧数据；若全部失败且没有可用缓存则返回 Err。
pub async fn fetch_tencent_cache(
    hero_ids: &[String],
    existing: Option<&TencentItemCache>,
) -> Result<(TencentItemCache, Vec<String>), DataError> {
    let client = build_tencent_client()?;
    let mut cache = existing.cloned().unwrap_or_default();
    cache.schema_version = TENCENT_CACHE_SCHEMA_VERSION;

    let mut seen = HashSet::new();
    let unique_ids: Vec<String> = hero_ids
        .iter()
        .filter(|hero_id| seen.insert((*hero_id).clone()))
        .cloned()
        .collect();

    let semaphore = Arc::new(Semaphore::new(TENCENT_FETCH_CONCURRENCY));
    let mut tasks = JoinSet::new();
    for hero_id in unique_ids.iter().cloned() {
        let client = client.clone();
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore
                .acquire_owned()
                .await
                .expect("腾讯抓取并发信号量未关闭");
            let result = fetch_tencent_hero_with_client(&client, &hero_id).await;
            (hero_id, result)
        });
    }

    let mut succeeded = HashSet::new();
    let mut success_dates = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        let (hero_id, result) =
            joined.map_err(|error| DataError::Invalid(format!("腾讯数据抓取任务异常: {error}")))?;
        if let Ok(items) = result {
            if !items.data_date.is_empty() {
                success_dates.push(items.data_date.clone());
            }
            succeeded.insert(hero_id);
            cache.heroes.insert(items.hero_id.clone(), items);
        }
    }

    let failed: Vec<String> = unique_ids
        .into_iter()
        .filter(|hero_id| !succeeded.contains(hero_id))
        .collect();
    if succeeded.is_empty() && cache.heroes.is_empty() {
        return Err(DataError::Invalid(
            "腾讯装备数据全部获取失败且无可用缓存".to_string(),
        ));
    }
    if let Some(latest_date) = success_dates.into_iter().max() {
        cache.data_date = latest_date;
        cache.fetched_at = current_fetched_at();
    }
    Ok((cache, failed))
}

pub fn load_tencent_cache(path: &Path) -> Result<TencentItemCache, DataError> {
    let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
        path: path.display().to_string(),
        source,
    })?;
    super::parse_json(&text, &path.display().to_string())
}

pub fn save_tencent_cache_atomic(
    path: &Path,
    cache: &TencentItemCache,
) -> Result<(), DataError> {
    super::write_json_atomic(
        cache,
        path,
        TENCENT_CACHE_FILE,
        TENCENT_CACHE_FILE,
    )
}

pub(super) fn current_fetched_at() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format_unix_utc(seconds)
}

fn format_unix_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let remaining = seconds % 86_400;
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = year + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        remaining / 3_600,
        (remaining % 3_600) / 60,
        remaining % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope_from_inner(inner: Value) -> String {
        serde_json::json!({
            "code": 0,
            "data": {"_fieldValues": {"R15318": inner.to_string()}}
        })
        .to_string()
    }

    fn sample_inner() -> Value {
        let itemcore = serde_json::json!({
            "1": {"itemcore": "3065&3084&2502", "winrate": 6000, "showrate": 700},
            "2": {"itemcore": "3084&2502&3065", "winrate": 6100, "showrate": 900},
            "3": {"itemcore": "3084&3065", "winrate": 9000, "showrate": 99},
            "4": {"itemcore": "2530", "winrate": 5500, "showrate": 200},
            "5": {"itemcore": "3097", "winrate": 5400, "showrate": 199},
            "6": {"itemcore": "3089", "winrate": 5700, "showrate": 300},
            "7": {"itemcore": "3116", "winrate": 5300, "showrate": 400},
            "8": {"itemcore": "3121", "winrate": 5800, "showrate": 150}
        });
        let itemone = serde_json::json!({
            "1": {"itemone": "3089", "winrate": 5100, "showrate": 500},
            "2": {"itemone": "3089", "winrate": 5200, "showrate": 300},
            "3": {"itemone": "9999", "winrate": 9000, "showrate": 99},
            "4": {"itemone": "3065", "winrate": 6000, "showrate": 800},
            "5": {"itemone": "3084", "winrate": 6000, "showrate": 700},
            "6": {"itemone": "2502", "winrate": 5500, "showrate": 600},
            "7": {"itemone": "2530", "winrate": 5400, "showrate": 200},
            "8": {"itemone": "3097", "winrate": 5300, "showrate": 199},
            "9": {"itemone": "3121", "winrate": 5100, "showrate": 400},
            "10": {"itemone": "1001", "winrate": 5000, "showrate": 100},
            "11": {"itemone": "1002", "winrate": 5200, "showrate": 150},
            "12": {"itemone": "1003", "winrate": 5000, "showrate": 250},
            "13": {"itemone": "1004", "winrate": 4000, "showrate": 300}
        });
        serde_json::json!({
            "dtstatdate": "20261219",
            "itemcore_json": itemcore.to_string(),
            "itemone_json": itemone.to_string()
        })
    }

    #[test]
    fn parses_real_envelope_and_normalizes_core_and_item_rules() {
        let parsed = parse_tencent_hero_response("887", &envelope_from_inner(sample_inner()))
            .expect("parse fixture");
        assert_eq!(parsed.hero_id, "887");
        assert_eq!(parsed.data_date, "2026-12-19");

        assert_eq!(parsed.cores.len(), TENCENT_CORE_TOP_N);
        // 同套无序去重保留 showrate 最高的 key2 购买顺序
        assert_eq!(parsed.cores[0].items, vec!["3084", "2502", "3065"]);
        assert!((parsed.cores[0].win_rate - 0.61).abs() < 1e-9);
        assert!((parsed.cores[0].show_rate - 0.09).abs() < 1e-9);
        assert!(!parsed.cores[0].low_share);
        // winrate 降序：6100, 5800, 5700, 5500, 5400
        assert!(parsed.cores.windows(2).all(|pair| pair[0].win_rate >= pair[1].win_rate));
        assert_eq!(parsed.cores[1].items, vec!["3121"]);
        assert!(parsed.cores[1].low_share); // 150bp < 2%
        assert_eq!(parsed.cores[2].items, vec!["3089"]);
        assert_eq!(parsed.cores[3].items, vec!["2530"]);
        assert!((parsed.cores[3].show_rate - 0.02).abs() < 1e-9);
        assert!(!parsed.cores[3].low_share); // 200bp 不标低占比
        assert_eq!(parsed.cores[4].items, vec!["3097"]);
        assert!((parsed.cores[4].show_rate - 199.0 / 10_000.0).abs() < 1e-9);
        assert!(parsed.cores[4].low_share); // 199bp 标低占比
        assert!(!parsed.cores.iter().any(|core| core.items == vec!["3116"]));

        assert_eq!(parsed.top_items.len(), TENCENT_ITEM_TOP_N);
        let ids: Vec<&str> = parsed
            .top_items
            .iter()
            .map(|item| item.item_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec![
                "3065", "3084", "2502", "2530", "3097", "1002", "3089", "3121", "1003", "1001"
            ]
        );
        assert!((parsed.top_items[0].win_rate - 0.60).abs() < 1e-9);
        assert!((parsed.top_items[0].show_rate - 0.08).abs() < 1e-9);
        assert!(!parsed.top_items[0].low_share);
        assert!((parsed.top_items[3].show_rate - 0.02).abs() < 1e-9);
        assert!(!parsed.top_items[3].low_share); // 200bp 边界
        assert!(parsed.top_items[4].low_share); // 199bp 边界
        // 同 item_id 保留 showrate 高者（5100/500bp），而非 winrate 更高者
        let item_3089 = parsed
            .top_items
            .iter()
            .find(|item| item.item_id == "3089")
            .expect("3089 present");
        assert!((item_3089.win_rate - 0.51).abs() < 1e-9);
        assert!((item_3089.show_rate - 0.05).abs() < 1e-9);
        assert!(parsed
            .top_items
            .iter()
            .any(|item| item.item_id == "1001" && item.low_share)); // 100bp 保留
        assert!(!parsed.top_items.iter().any(|item| item.item_id == "9999"));
        assert!(!parsed.top_items.iter().any(|item| item.item_id == "1004"));
    }

    #[test]
    fn core_sort_tiebreaks_by_showrate_then_set_key() {
        let parsed = parse_tencent_hero_response(
            "887",
            &envelope_from_inner(serde_json::json!({
                "dtstatdate": "20261219",
                "itemcore_json": {
                    "1": {"itemcore": "200", "winrate": 5000, "showrate": 300},
                    "2": {"itemcore": "100", "winrate": 5000, "showrate": 300},
                    "3": {"itemcore": "300", "winrate": 5000, "showrate": 400}
                },
                "itemone_json": {
                    "1": {"itemone": "100", "winrate": 5000, "showrate": 300}
                }
            })),
        )
        .expect("parse tie fixture");
        let cores: Vec<&str> = parsed
            .cores
            .iter()
            .map(|core| core.items[0].as_str())
            .collect();
        assert_eq!(cores, vec!["300", "100", "200"]);
    }

    #[test]
    fn parses_direct_object_itemcore_and_itemone_fields() {
        let parsed = parse_tencent_hero_response(
            "887",
            &envelope_from_inner(serde_json::json!({
                "dtstatdate": "20261219",
                "itemcore_json": {
                    "1": {"itemcore": "3084&2502", "winrate": 6000, "showrate": 300}
                },
                "itemone_json": {
                    "1": {"itemone": "3084", "winrate": 6000, "showrate": 300}
                }
            })),
        )
        .expect("parse object fixture");
        assert_eq!(parsed.data_date, "2026-12-19");
        assert_eq!(parsed.cores.len(), 1);
        assert_eq!(parsed.cores[0].items, vec!["3084", "2502"]);
        assert_eq!(parsed.top_items.len(), 1);
        assert_eq!(parsed.top_items[0].item_id, "3084");
    }

    #[test]
    fn rejects_empty_and_invalid_payloads() {
        assert!(parse_tencent_hero_response("887", "").is_err());

        let code_nonzero =
            serde_json::json!({"code": 1, "data": {"_fieldValues": {"R15318": "{}"}}})
                .to_string();
        assert!(matches!(
            parse_tencent_hero_response("887", &code_nonzero),
            Err(DataError::Invalid(_))
        ));

        let empty_r15318 =
            serde_json::json!({"code": 0, "data": {"_fieldValues": {"R15318": "   "}}})
                .to_string();
        assert!(parse_tencent_hero_response("887", &empty_r15318).is_err());

        let bad_inner =
            serde_json::json!({"code": 0, "data": {"_fieldValues": {"R15318": "{bad"}}})
                .to_string();
        assert!(parse_tencent_hero_response("887", &bad_inner).is_err());

        let no_itemcore = envelope_from_inner(serde_json::json!({
            "dtstatdate": "20261219",
            "itemone_json": {"1": {"itemone": "3084", "winrate": 6000, "showrate": 300}}
        }));
        assert!(matches!(
            parse_tencent_hero_response("887", &no_itemcore),
            Err(DataError::Invalid(_))
        ));

        let empty_itemcore = envelope_from_inner(serde_json::json!({
            "dtstatdate": "20261219",
            "itemcore_json": "",
            "itemone_json": "{}"
        }));
        assert!(parse_tencent_hero_response("887", &empty_itemcore).is_err());

        let bad_date = envelope_from_inner(serde_json::json!({
            "dtstatdate": "2026-12-19",
            "itemcore_json": {"1": {"itemcore": "3084", "winrate": 6000, "showrate": 300}},
            "itemone_json": {"1": {"itemone": "3084", "winrate": 6000, "showrate": 300}}
        }));
        assert!(parse_tencent_hero_response("887", &bad_date).is_err());

        let all_filtered = envelope_from_inner(serde_json::json!({
            "dtstatdate": "20261219",
            "itemcore_json": {"1": {"itemcore": "3084", "winrate": 6000, "showrate": 99}},
            "itemone_json": {"1": {"itemone": "3084", "winrate": 6000, "showrate": 99}}
        }));
        assert!(parse_tencent_hero_response("887", &all_filtered).is_err());

        assert!(matches!(
            validate_hero_id(""),
            Err(DataError::Invalid(_))
        ));
        assert!(matches!(
            validate_hero_id("abc"),
            Err(DataError::Invalid(_))
        ));
        assert_eq!(validate_hero_id(" 887 ").unwrap(), "887");
    }

    #[test]
    fn resolve_item_name_prefers_bundle_then_fallbacks() {
        let empty = BTreeMap::new();
        assert_eq!(resolve_tencent_item_name("2530", &empty), "歌之权冠");
        assert_eq!(resolve_tencent_item_name("3097", &empty), "岚切");
        assert_eq!(resolve_tencent_item_name("3121", &empty), "末日寒冬");
        assert_eq!(resolve_tencent_item_name("7777", &empty), "#7777");

        let mut bundle = BTreeMap::new();
        bundle.insert("3084".to_string(), "纳什之牙".to_string());
        bundle.insert("3097".to_string(), "自定义岚切".to_string());
        assert_eq!(resolve_tencent_item_name("3084", &bundle), "纳什之牙");
        assert_eq!(resolve_tencent_item_name("3097", &bundle), "自定义岚切");
    }

    #[test]
    fn cache_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper_tencent_cache_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("data/cache/tencent_items.json");
        let mut heroes = BTreeMap::new();
        heroes.insert(
            "887".to_string(),
            TencentHeroItems {
                hero_id: "887".to_string(),
                data_date: "2026-12-19".to_string(),
                cores: vec![TencentCoreRoute {
                    items: vec!["3084".to_string(), "2502".to_string()],
                    win_rate: 0.61,
                    show_rate: 0.09,
                    low_share: false,
                }],
                top_items: vec![TencentItemStat {
                    item_id: "3097".to_string(),
                    win_rate: 0.53,
                    show_rate: 0.0199,
                    low_share: true,
                }],
            },
        );
        let cache = TencentItemCache {
            schema_version: TENCENT_CACHE_SCHEMA_VERSION,
            data_date: "2026-12-19".to_string(),
            fetched_at: "2026-12-20T00:00:00Z".to_string(),
            heroes,
        };
        save_tencent_cache_atomic(&path, &cache).expect("save cache");
        let loaded = load_tencent_cache(&path).expect("load cache");
        assert_eq!(loaded, cache);
        assert!(!path.with_file_name("tencent_items.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_unix_timestamp_as_rfc3339_utc() {
        assert_eq!(format_unix_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_unix_utc(1_700_000_000), "2023-11-14T22:13:20Z");
    }
}
