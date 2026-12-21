use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::tencent::{current_fetched_at, parse_dtstat_date, TENCENT_REFERER, TENCENT_TIMEOUT};
use super::DataError;

pub const TENCENT_HEX_API_BASE: &str = "https://mlol.qt.qq.com/go/battle_info/odp_proxy";
pub const TENCENT_HEX_CACHE_FILE: &str = "tencent_hex_cache.json";
pub const TENCENT_HEX_CACHE_SCHEMA_VERSION: u32 = 1;

const HERO_RANK_PATH: &str = "hex_station_hero_rank";
const HERO_AUGMENT_PERFORMANCE_PATH: &str = "hex_hero_augment_performance";
const HERO_SHOES_CORE_PATH: &str = "hex_station_hero_shoes_core";
const HERO_EQUIP_PERF_PATH: &str = "hex_station_hero_equip_perf";

/// 将补丁版本归一化为 `major.minor`（例如 `16.24.1` / `v16.24` / `16.24` -> `16.24`）。
pub fn normalize_patch_version(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let parts: Vec<&str> = without_prefix
        .split('.')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .take(2)
        .collect();
    parts.join(".")
}

/// 将腾讯返回的 1/2/3 稀有度映射为 bundle 使用的字符串。
pub fn augment_rarity_name(raw: i32) -> &'static str {
    match raw {
        1 => "silver",
        2 => "gold",
        3 => "prismatic",
        _ => "",
    }
}

/// 全英雄总榜单条记录（胜率/选取率为 0..1 比例）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexHeroRank {
    #[serde(default)]
    pub rank: u32,
    #[serde(default)]
    pub champion_id: String,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub wins: u64,
    #[serde(default)]
    pub pick_rate: f64,
    #[serde(default)]
    pub recommend_augment_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexHeroRanks {
    #[serde(default)]
    pub data_date: String,
    #[serde(default)]
    pub heroes: Vec<TencentHexHeroRank>,
}

/// 单英雄 × 海克斯表现单条记录（胜率/lift/lower/upper 为 0..1 比例）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexAugmentPerf {
    #[serde(default)]
    pub rank: u32,
    #[serde(default)]
    pub augment_id: String,
    /// 1=silver, 2=gold, 3=prismatic。
    #[serde(default)]
    pub rarity: i32,
    #[serde(default)]
    pub gain_filter: i32,
    #[serde(default)]
    pub sample: u64,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub lift: f64,
    #[serde(default)]
    pub lower: f64,
    #[serde(default)]
    pub upper: f64,
    #[serde(default)]
    pub tier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexHeroAugmentPerf {
    #[serde(default)]
    pub champion_id: String,
    #[serde(default)]
    pub data_date: String,
    #[serde(default)]
    pub augments: Vec<TencentHexAugmentPerf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexCoreTriple {
    #[serde(default)]
    pub item_ids: Vec<String>,
    #[serde(default)]
    pub rank: u32,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub lift: f64,
    #[serde(default)]
    pub pick_rate: f64,
    #[serde(default)]
    pub sample: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexShoe {
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub rank: u32,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub lift: f64,
    #[serde(default)]
    pub pick_rate: f64,
    #[serde(default)]
    pub sample: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexHeroShoesCore {
    #[serde(default)]
    pub champion_id: String,
    #[serde(default)]
    pub data_date: String,
    #[serde(default)]
    pub triples: Vec<TencentHexCoreTriple>,
    #[serde(default)]
    pub shoes: Vec<TencentHexShoe>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexEquipPerf {
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub pick_rate: f64,
    #[serde(default)]
    pub sample: u64,
    #[serde(default)]
    pub wins: u64,
    #[serde(default)]
    pub sample_tag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexHeroEquipPerf {
    #[serde(default)]
    pub champion_id: String,
    #[serde(default)]
    pub item_type: u8,
    #[serde(default)]
    pub data_date: String,
    #[serde(default)]
    pub hero_base_win_rate: f64,
    #[serde(default)]
    pub entries: Vec<TencentHexEquipPerf>,
}

/// 统一腾讯国服海克斯站磁盘缓存（按补丁版本保存四类接口结果）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TencentHexCache {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub patch_version: String,
    #[serde(default)]
    pub fetched_at: String,
    #[serde(default)]
    pub hero_ranks: TencentHexHeroRanks,
    #[serde(default)]
    pub hero_augments: BTreeMap<String, TencentHexHeroAugmentPerf>,
    #[serde(default)]
    pub hero_shoes_core: BTreeMap<String, TencentHexHeroShoesCore>,
    /// key 为 [`equip_perf_cache_key`]（`{champion_id}:{item_type}`）。
    #[serde(default)]
    pub hero_equip_perf: BTreeMap<String, TencentHexHeroEquipPerf>,
}

pub fn equip_perf_cache_key(champion_id: &str, item_type: u8) -> String {
    format!("{champion_id}:{item_type}")
}

/// 当前 UTC ISO8601 时间戳，供调用方合并腾讯海克斯缓存时更新 fetched_at。
pub fn current_tencent_hex_fetched_at() -> String {
    super::tencent::current_fetched_at()
}

fn parse_field_values_inner(body: &str, context: &str) -> Result<Value, DataError> {
    let root: Value = serde_json::from_str(body).map_err(|source| DataError::Json {
        context: context.to_string(),
        source,
    })?;
    if let Some(code) = root.get("code").and_then(Value::as_i64) {
        if code != 0 {
            return Err(DataError::Invalid(format!("{context} 接口返回 code={code}")));
        }
    }
    let fields = root
        .pointer("/data/_fieldValues")
        .and_then(Value::as_object)
        .ok_or_else(|| DataError::Invalid(format!("{context} 缺少 data._fieldValues 对象")))?;
    let first = fields
        .values()
        .next()
        .ok_or_else(|| DataError::Invalid(format!("{context} 的 data._fieldValues 为空")))?;
    let inner = match first {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err(DataError::Invalid(format!(
                    "{context} 接口返回空数据（可能当前补丁版本尚未同步）"
                )));
            }
            serde_json::from_str::<Value>(trimmed).map_err(|source| DataError::Json {
                context: format!("{context} 内嵌 JSON"),
                source,
            })?
        }
        Value::Object(_) => first.clone(),
        _ => return Err(DataError::Invalid(format!("{context} 的内嵌字段类型无效"))),
    };
    if !inner.is_object() {
        return Err(DataError::Invalid(format!("{context} 的内嵌 JSON 不是对象")));
    }
    Ok(inner)
}

fn split_records(raw: &str) -> impl Iterator<Item = &str> + '_ {
    raw.split('#').map(str::trim).filter(|record| !record.is_empty())
}

fn parse_u32_field(raw: &str, context: &str, field: &str) -> Result<u32, DataError> {
    raw.trim().parse::<u32>().map_err(|_| {
        DataError::Invalid(format!("{context} 字段 {field} 非法: {raw:?}"))
    })
}

fn parse_u64_field(raw: &str, context: &str, field: &str) -> Result<u64, DataError> {
    raw.trim().parse::<u64>().map_err(|_| {
        DataError::Invalid(format!("{context} 字段 {field} 非法: {raw:?}"))
    })
}

fn parse_i32_field(raw: &str, context: &str, field: &str) -> Result<i32, DataError> {
    raw.trim().parse::<i32>().map_err(|_| {
        DataError::Invalid(format!("{context} 字段 {field} 非法: {raw:?}"))
    })
}

fn parse_f64_field(raw: &str, context: &str, field: &str) -> Result<f64, DataError> {
    let value = raw.trim().parse::<f64>().map_err(|_| {
        DataError::Invalid(format!("{context} 字段 {field} 非法: {raw:?}"))
    })?;
    if !value.is_finite() {
        return Err(DataError::Invalid(format!(
            "{context} 字段 {field} 非有限数值: {raw:?}"
        )));
    }
    Ok(value)
}

fn parse_number_or_string(
    value: Option<&Value>,
    context: &str,
    field: &str,
) -> Result<f64, DataError> {
    let value = value.ok_or_else(|| DataError::Invalid(format!("{context} 缺少 {field}")))?;
    let parsed = match value {
        Value::String(text) => parse_f64_field(text, context, field)?,
        Value::Number(number) => number.as_f64().ok_or_else(|| {
            DataError::Invalid(format!("{context} 字段 {field} 非法"))
        })?,
        _ => return Err(DataError::Invalid(format!("{context} 字段 {field} 类型无效"))),
    };
    if !parsed.is_finite() {
        return Err(DataError::Invalid(format!("{context} 字段 {field} 非有限数值")));
    }
    Ok(parsed)
}

fn percent_to_ratio(value: f64) -> f64 {
    value / 100.0
}

fn validate_champion_id(champion_id: &str) -> Result<String, DataError> {
    let trimmed = champion_id.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DataError::Invalid(format!("英雄 ID 非法: {champion_id:?}")));
    }
    Ok(trimmed.to_string())
}

fn validate_numeric_id(raw: &str, context: &str, field: &str) -> Result<String, DataError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DataError::Invalid(format!(
            "{context} 字段 {field} 非法: {raw:?}"
        )));
    }
    Ok(trimmed.to_string())
}

fn normalize_request_patch(raw: &str) -> Result<String, DataError> {
    let normalized = normalize_patch_version(raw);
    let mut parts = normalized.split('.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next().unwrap_or("");
    if major.is_empty()
        || minor.is_empty()
        || parts.next().is_some()
        || !major.bytes().all(|byte| byte.is_ascii_digit())
        || !minor.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(DataError::Invalid(format!("补丁版本号非法: {raw:?}")));
    }
    Ok(normalized)
}

fn validate_item_type(item_type: u8, context: &str) -> Result<u8, DataError> {
    if item_type == 1 || item_type == 2 {
        Ok(item_type)
    } else {
        Err(DataError::Invalid(format!(
            "{context} item_type 仅支持 1（鞋子）或 2（非鞋），实际为 {item_type}"
        )))
    }
}

pub fn parse_hex_station_hero_rank(body: &str) -> Result<TencentHexHeroRanks, DataError> {
    let context = "hex_station_hero_rank";
    let inner = parse_field_values_inner(body, context)?;
    let data_date = parse_dtstat_date(inner.get("dtstatdate"))?;
    let raw = inner
        .get("datadetails")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return Err(DataError::Invalid(format!("{context} datadetails 为空")));
    }
    let mut heroes = Vec::new();
    for record in split_records(raw) {
        let fields: Vec<&str> = record.split('_').map(str::trim).collect();
        if fields.len() != 7 {
            return Err(DataError::Invalid(format!(
                "{context} 记录字段数量应为 7，实际为 {}: {record:?}",
                fields.len()
            )));
        }
        let rank = parse_u32_field(fields[0], context, "rank")?;
        let champion_id = validate_numeric_id(fields[1], context, "champion_id")?;
        let tier = fields[2].to_string();
        let win_rate = percent_to_ratio(parse_f64_field(fields[3], context, "winrate")?);
        let wins = parse_u64_field(fields[4], context, "wins")?;
        let pick_rate = percent_to_ratio(parse_f64_field(fields[5], context, "pickrate")?);
        let recommend_augment_id = fields[6].to_string();
        heroes.push(TencentHexHeroRank {
            rank,
            champion_id,
            tier,
            win_rate,
            wins,
            pick_rate,
            recommend_augment_id,
        });
    }
    if heroes.is_empty() {
        return Err(DataError::Invalid(format!("{context} 无有效条目")));
    }
    heroes.sort_by(|left, right| {
        left.rank
            .cmp(&right.rank)
            .then_with(|| right.win_rate.total_cmp(&left.win_rate))
            .then_with(|| left.champion_id.cmp(&right.champion_id))
    });
    Ok(TencentHexHeroRanks { data_date, heroes })
}

pub fn parse_hex_station_hero_augment_performance(
    champion_id: &str,
    body: &str,
) -> Result<TencentHexHeroAugmentPerf, DataError> {
    let champion_id = validate_champion_id(champion_id)?;
    let context = "hex_hero_augment_performance";
    let inner = parse_field_values_inner(body, context)?;
    let data_date = parse_dtstat_date(inner.get("dtstatdate"))?;
    let raw = inner
        .get("data_details")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return Err(DataError::Invalid(format!("{context} data_details 为空")));
    }
    let mut augments = Vec::new();
    for record in split_records(raw) {
        let fields: Vec<&str> = record.splitn(10, '_').map(str::trim).collect();
        if fields.len() != 10 {
            return Err(DataError::Invalid(format!(
                "{context} 记录字段数量应为 10，实际为 {}: {record:?}",
                fields.len()
            )));
        }
        let rank = parse_u32_field(fields[0], context, "rank")?;
        let augment_id = validate_numeric_id(fields[1], context, "augment_id")?;
        if augment_id == "0" {
            continue;
        }
        let rarity = parse_i32_field(fields[2], context, "rarity")?;
        let gain_filter = parse_i32_field(fields[3], context, "gain_filter")?;
        let sample = parse_u64_field(fields[4], context, "sample")?;
        let win_rate = percent_to_ratio(parse_f64_field(fields[5], context, "winrate")?);
        let lift = percent_to_ratio(parse_f64_field(fields[6], context, "lift")?);
        let lower = percent_to_ratio(parse_f64_field(fields[7], context, "lower")?);
        let upper = percent_to_ratio(parse_f64_field(fields[8], context, "upper")?);
        let tier = fields[9].to_string();
        augments.push(TencentHexAugmentPerf {
            rank,
            augment_id,
            rarity,
            gain_filter,
            sample,
            win_rate,
            lift,
            lower,
            upper,
            tier,
        });
    }
    if augments.is_empty() {
        return Err(DataError::Invalid(format!("{context} 无有效条目")));
    }
    augments.sort_by(|left, right| {
        right
            .win_rate
            .total_cmp(&left.win_rate)
            .then_with(|| right.sample.cmp(&left.sample))
            .then_with(|| left.rank.cmp(&right.rank))
            .then_with(|| left.augment_id.cmp(&right.augment_id))
    });
    Ok(TencentHexHeroAugmentPerf {
        champion_id,
        data_date,
        augments,
    })
}

pub fn parse_hex_station_hero_shoes_core(
    champion_id: &str,
    body: &str,
) -> Result<TencentHexHeroShoesCore, DataError> {
    let champion_id = validate_champion_id(champion_id)?;
    let context = "hex_station_hero_shoes_core";
    let inner = parse_field_values_inner(body, context)?;
    let data_date = parse_dtstat_date(inner.get("dtstatdate"))?;
    let triple_raw = inner
        .get("triple_details")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let shoes_raw = inner
        .get("shoes_details")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    let mut triples = Vec::new();
    for record in split_records(triple_raw) {
        let fields: Vec<&str> = record.splitn(6, '_').map(str::trim).collect();
        if fields.len() != 6 {
            return Err(DataError::Invalid(format!(
                "{context} triple_details 记录字段数量应为 6，实际为 {}: {record:?}",
                fields.len()
            )));
        }
        let item_ids = fields[0]
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(|item| validate_numeric_id(item, context, "item_ids"))
            .collect::<Result<Vec<_>, _>>()?;
        if item_ids.is_empty() {
            return Err(DataError::Invalid(format!(
                "{context} triple_details 装备列表为空: {record:?}"
            )));
        }
        triples.push(TencentHexCoreTriple {
            item_ids,
            rank: parse_u32_field(fields[1], context, "rank")?,
            win_rate: percent_to_ratio(parse_f64_field(fields[2], context, "winrate")?),
            lift: percent_to_ratio(parse_f64_field(fields[3], context, "lift")?),
            pick_rate: percent_to_ratio(parse_f64_field(fields[4], context, "pickrate")?),
            sample: parse_u64_field(fields[5], context, "sample")?,
        });
    }

    let mut shoes = Vec::new();
    for record in split_records(shoes_raw) {
        let fields: Vec<&str> = record.splitn(6, '_').map(str::trim).collect();
        if fields.len() != 6 {
            return Err(DataError::Invalid(format!(
                "{context} shoes_details 记录字段数量应为 6，实际为 {}: {record:?}",
                fields.len()
            )));
        }
        shoes.push(TencentHexShoe {
            item_id: validate_numeric_id(fields[0], context, "item_id")?,
            rank: parse_u32_field(fields[1], context, "rank")?,
            win_rate: percent_to_ratio(parse_f64_field(fields[2], context, "winrate")?),
            lift: percent_to_ratio(parse_f64_field(fields[3], context, "lift")?),
            pick_rate: percent_to_ratio(parse_f64_field(fields[4], context, "pickrate")?),
            sample: parse_u64_field(fields[5], context, "sample")?,
        });
    }

    if triples.is_empty() && shoes.is_empty() {
        return Err(DataError::Invalid(format!(
            "{context} 无有效核心或鞋子条目"
        )));
    }
    triples.sort_by(|left, right| {
        right
            .win_rate
            .total_cmp(&left.win_rate)
            .then_with(|| right.sample.cmp(&left.sample))
            .then_with(|| left.rank.cmp(&right.rank))
            .then_with(|| left.item_ids.cmp(&right.item_ids))
    });
    shoes.sort_by(|left, right| {
        right
            .win_rate
            .total_cmp(&left.win_rate)
            .then_with(|| right.sample.cmp(&left.sample))
            .then_with(|| left.rank.cmp(&right.rank))
            .then_with(|| left.item_id.cmp(&right.item_id))
    });

    Ok(TencentHexHeroShoesCore {
        champion_id,
        data_date,
        triples,
        shoes,
    })
}

pub fn parse_hex_station_hero_equip_perf(
    champion_id: &str,
    item_type: u8,
    body: &str,
) -> Result<TencentHexHeroEquipPerf, DataError> {
    let champion_id = validate_champion_id(champion_id)?;
    let item_type = validate_item_type(item_type, "hex_station_hero_equip_perf")?;
    let context = "hex_station_hero_equip_perf";
    let inner = parse_field_values_inner(body, context)?;
    let data_date = parse_dtstat_date(inner.get("dtstatdate"))?;
    let hero_base_win_rate = percent_to_ratio(parse_number_or_string(
        inner.get("hero_base_winrate"),
        context,
        "hero_base_winrate",
    )?);
    let raw = inner
        .get("datadetails")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return Err(DataError::Invalid(format!("{context} datadetails 为空")));
    }
    let mut entries = Vec::new();
    for record in split_records(raw) {
        let fields: Vec<&str> = record.splitn(6, '_').map(str::trim).collect();
        if fields.len() != 6 {
            return Err(DataError::Invalid(format!(
                "{context} 记录字段数量应为 6，实际为 {}: {record:?}",
                fields.len()
            )));
        }
        entries.push(TencentHexEquipPerf {
            item_id: validate_numeric_id(fields[0], context, "item_id")?,
            win_rate: percent_to_ratio(parse_f64_field(fields[1], context, "winrate")?),
            pick_rate: percent_to_ratio(parse_f64_field(fields[2], context, "pickrate")?),
            sample: parse_u64_field(fields[3], context, "sample")?,
            wins: parse_u64_field(fields[4], context, "wins")?,
            sample_tag: fields[5].to_string(),
        });
    }
    if entries.is_empty() {
        return Err(DataError::Invalid(format!("{context} 无有效条目")));
    }
    entries.sort_by(|left, right| {
        right
            .win_rate
            .total_cmp(&left.win_rate)
            .then_with(|| right.sample.cmp(&left.sample))
            .then_with(|| left.item_id.cmp(&right.item_id))
    });
    Ok(TencentHexHeroEquipPerf {
        champion_id,
        item_type,
        data_date,
        hero_base_win_rate,
        entries,
    })
}

/// 按调用方提供的成装谓词过滤单件榜，剔除小件/消耗品等非成装条目。
pub fn filter_equip_entries_by_predicate<F>(
    entries: &[TencentHexEquipPerf],
    is_completed_item: F,
) -> Vec<TencentHexEquipPerf>
where
    F: Fn(&str) -> bool,
{
    entries
        .iter()
        .filter(|entry| is_completed_item(&entry.item_id))
        .cloned()
        .collect()
}

/// 按已知成装 ID 集合过滤单件榜（不写死小件黑名单）。
pub fn filter_equip_entries_by_completed_ids(
    entries: &[TencentHexEquipPerf],
    completed_item_ids: &BTreeSet<String>,
) -> Vec<TencentHexEquipPerf> {
    filter_equip_entries_by_predicate(entries, |item_id| completed_item_ids.contains(item_id))
}

fn build_tencent_hex_client() -> Result<reqwest::Client, DataError> {
    reqwest::Client::builder()
        .timeout(TENCENT_TIMEOUT)
        .user_agent("HexHelper/0.1")
        .build()
        .map_err(|source| DataError::Request {
            url: "client-build".to_string(),
            source,
        })
}

fn shared_tencent_hex_client() -> Result<&'static reqwest::Client, DataError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| build_tencent_hex_client().map_err(|error| error.to_string()))
        .as_ref()
        .map_err(|message| DataError::Invalid(message.clone()))
}

async fn fetch_hex_station_json(
    client: &reqwest::Client,
    base_url: &str,
    path: &str,
    query: &str,
) -> Result<String, DataError> {
    let url = format!(
        "{}/{path}?{query}",
        base_url.trim_end_matches('/')
    );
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
    response.text().await.map_err(|source| DataError::Request { url, source })
}

async fn fetch_hero_rank_with_client(
    client: &reqwest::Client,
    base_url: &str,
    patch_version: &str,
) -> Result<TencentHexHeroRanks, DataError> {
    let patch = normalize_request_patch(patch_version)?;
    let query = format!("sort_metric=1&sort_order=2&version_id={patch}");
    let body = fetch_hex_station_json(client, base_url, HERO_RANK_PATH, &query).await?;
    parse_hex_station_hero_rank(&body)
}

async fn fetch_hero_augment_performance_with_client(
    client: &reqwest::Client,
    base_url: &str,
    champion_id: &str,
    patch_version: &str,
) -> Result<TencentHexHeroAugmentPerf, DataError> {
    let champion_id = validate_champion_id(champion_id)?;
    let patch = normalize_request_patch(patch_version)?;
    let query = format!(
        "championid={champion_id}&city_id=255&stage=255&rarity=255&gain_filter=255&sort_metric=1&sort_order=2&version_id={patch}"
    );
    let body = fetch_hex_station_json(
        client,
        base_url,
        HERO_AUGMENT_PERFORMANCE_PATH,
        &query,
    )
    .await?;
    parse_hex_station_hero_augment_performance(&champion_id, &body)
}

async fn fetch_hero_shoes_core_with_client(
    client: &reqwest::Client,
    base_url: &str,
    champion_id: &str,
    patch_version: &str,
) -> Result<TencentHexHeroShoesCore, DataError> {
    let champion_id = validate_champion_id(champion_id)?;
    let patch = normalize_request_patch(patch_version)?;
    let query = format!("version_id={patch}&championid={champion_id}");
    let body = fetch_hex_station_json(client, base_url, HERO_SHOES_CORE_PATH, &query).await?;
    parse_hex_station_hero_shoes_core(&champion_id, &body)
}

async fn fetch_hero_equip_perf_with_client(
    client: &reqwest::Client,
    base_url: &str,
    champion_id: &str,
    item_type: u8,
    patch_version: &str,
) -> Result<TencentHexHeroEquipPerf, DataError> {
    let champion_id = validate_champion_id(champion_id)?;
    let item_type = validate_item_type(item_type, "hex_station_hero_equip_perf")?;
    let patch = normalize_request_patch(patch_version)?;
    let query = format!(
        "version_id={patch}&championid={champion_id}&augmentid=255&item_type={item_type}&hide_low_sample=1&sort_metric=1&sort_order=2"
    );
    let body = fetch_hex_station_json(client, base_url, HERO_EQUIP_PERF_PATH, &query).await?;
    parse_hex_station_hero_equip_perf(&champion_id, item_type, &body)
}

pub async fn fetch_hex_station_hero_rank(
    patch_version: &str,
) -> Result<TencentHexHeroRanks, DataError> {
    let client = shared_tencent_hex_client()?;
    fetch_hero_rank_with_client(client, TENCENT_HEX_API_BASE, patch_version).await
}

pub async fn fetch_hex_station_hero_augment_performance(
    champion_id: &str,
    patch_version: &str,
) -> Result<TencentHexHeroAugmentPerf, DataError> {
    let client = shared_tencent_hex_client()?;
    fetch_hero_augment_performance_with_client(
        client,
        TENCENT_HEX_API_BASE,
        champion_id,
        patch_version,
    )
    .await
}

pub async fn fetch_hex_station_hero_shoes_core(
    champion_id: &str,
    patch_version: &str,
) -> Result<TencentHexHeroShoesCore, DataError> {
    let client = shared_tencent_hex_client()?;
    fetch_hero_shoes_core_with_client(
        client,
        TENCENT_HEX_API_BASE,
        champion_id,
        patch_version,
    )
    .await
}

pub async fn fetch_hex_station_hero_equip_perf(
    champion_id: &str,
    item_type: u8,
    patch_version: &str,
) -> Result<TencentHexHeroEquipPerf, DataError> {
    let client = shared_tencent_hex_client()?;
    fetch_hero_equip_perf_with_client(
        client,
        TENCENT_HEX_API_BASE,
        champion_id,
        item_type,
        patch_version,
    )
    .await
}

pub fn load_tencent_hex_cache(path: &Path) -> Result<TencentHexCache, DataError> {
    let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
        path: path.display().to_string(),
        source,
    })?;
    super::parse_json(&text, &path.display().to_string())
}

pub fn save_tencent_hex_cache_atomic(
    path: &Path,
    cache: &TencentHexCache,
) -> Result<(), DataError> {
    super::write_json_atomic(cache, path, TENCENT_HEX_CACHE_FILE, TENCENT_HEX_CACHE_FILE)
}

fn load_cache_for_update(path: &Path) -> Result<TencentHexCache, DataError> {
    if !path.exists() {
        return Ok(TencentHexCache::default());
    }
    load_tencent_hex_cache(path)
}

fn prepare_cache_for_patch(cache: &mut TencentHexCache, patch_version: &str) {
    if cache.patch_version != patch_version {
        *cache = TencentHexCache::default();
    }
    cache.schema_version = TENCENT_HEX_CACHE_SCHEMA_VERSION;
    cache.patch_version = patch_version.to_string();
    cache.fetched_at = current_fetched_at();
}

async fn refresh_hero_ranks_cache_with_client(
    client: &reqwest::Client,
    base_url: &str,
    cache_path: &Path,
    patch_version: &str,
) -> Result<TencentHexCache, DataError> {
    let hero_ranks = fetch_hero_rank_with_client(client, base_url, patch_version).await?;
    let normalized_patch = normalize_patch_version(patch_version);
    let mut cache = load_cache_for_update(cache_path)?;
    prepare_cache_for_patch(&mut cache, &normalized_patch);
    cache.hero_ranks = hero_ranks;
    save_tencent_hex_cache_atomic(cache_path, &cache)?;
    Ok(cache)
}

/// 拉取全英雄总榜并原子更新缓存；拉取或解析失败时旧缓存保持不变。
pub async fn refresh_tencent_hex_hero_ranks_cache(
    cache_path: &Path,
    patch_version: &str,
) -> Result<TencentHexCache, DataError> {
    let client = build_tencent_hex_client()?;
    refresh_hero_ranks_cache_with_client(
        &client,
        TENCENT_HEX_API_BASE,
        cache_path,
        patch_version,
    )
    .await
}

async fn refresh_hero_cache_with_client(
    client: &reqwest::Client,
    base_url: &str,
    cache_path: &Path,
    champion_id: &str,
    patch_version: &str,
) -> Result<TencentHexCache, DataError> {
    let champion_id = validate_champion_id(champion_id)?;
    let (augments, shoes_core, equip_perf) = tokio::try_join!(
        fetch_hero_augment_performance_with_client(
            client,
            base_url,
            &champion_id,
            patch_version
        ),
        fetch_hero_shoes_core_with_client(client, base_url, &champion_id, patch_version),
        fetch_hero_equip_perf_with_client(client, base_url, &champion_id, 2, patch_version),
    )?;
    let normalized_patch = normalize_patch_version(patch_version);
    let mut cache = load_cache_for_update(cache_path)?;
    prepare_cache_for_patch(&mut cache, &normalized_patch);
    cache.hero_augments.insert(champion_id.clone(), augments);
    cache.hero_shoes_core.insert(champion_id.clone(), shoes_core);
    cache.hero_equip_perf.insert(
        equip_perf_cache_key(&champion_id, 2),
        equip_perf,
    );
    save_tencent_hex_cache_atomic(cache_path, &cache)?;
    Ok(cache)
}

/// 拉取单英雄海克斯表现/核心三件套与鞋子/非鞋单件榜并原子更新缓存；
/// 任一请求或解析失败时旧缓存保持不变。
pub async fn refresh_tencent_hex_hero_cache(
    cache_path: &Path,
    champion_id: &str,
    patch_version: &str,
) -> Result<TencentHexCache, DataError> {
    let client = build_tencent_hex_client()?;
    refresh_hero_cache_with_client(
        &client,
        TENCENT_HEX_API_BASE,
        cache_path,
        champion_id,
        patch_version,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{start_mock, MockResponse};
    use serde_json::json;

    fn envelope(inner: Value) -> String {
        json!({
            "code": 0,
            "data": {"_fieldValues": {"R90001": inner.to_string()}}
        })
        .to_string()
    }

    fn approx(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    fn sample_hero_rank_body() -> String {
        envelope(json!({
            "dtstatdate": "20261220",
            "datadetails": "2_99_A_52.10_12345_2.34_0#1_157_S_58.89_3702089_1.16_3048"
        }))
    }

    #[test]
    fn normalizes_patch_version_variants() {
        assert_eq!(normalize_patch_version("16.24.1"), "16.24");
        assert_eq!(normalize_patch_version("v16.24"), "16.24");
        assert_eq!(normalize_patch_version("V16.24.1"), "16.24");
        assert_eq!(normalize_patch_version("16.24"), "16.24");
        assert_eq!(normalize_patch_version("  v16.24.1  "), "16.24");
        assert_eq!(normalize_patch_version("16"), "16");
        assert_eq!(normalize_patch_version(""), "");
    }

    #[test]
    fn parses_hero_rank_and_normalizes_rates() {
        let parsed = parse_hex_station_hero_rank(&sample_hero_rank_body())
            .expect("parse hero rank");
        assert_eq!(parsed.data_date, "2026-12-20");
        assert_eq!(parsed.heroes.len(), 2);
        // 按 rank 升序排列
        let top = &parsed.heroes[0];
        assert_eq!(top.rank, 1);
        assert_eq!(top.champion_id, "157");
        assert_eq!(top.tier, "S");
        approx(top.win_rate, 0.5889);
        assert_eq!(top.wins, 3_702_089);
        approx(top.pick_rate, 0.0116);
        assert_eq!(top.recommend_augment_id, "3048");
        let second = &parsed.heroes[1];
        assert_eq!(second.champion_id, "99");
        approx(second.win_rate, 0.521);
        assert_eq!(second.recommend_augment_id, "0");
    }

    #[test]
    fn parses_augment_performance_and_skips_zero_placeholder() {
        let body = envelope(json!({
            "dtstatdate": "20261220",
            "data_details": "1_0_-1_1_51266_59.73_11.14_10.72_11.56_S#3_1389_3_1_18187_53.21_4.62_3.9_5.35_S#2_1001_1_1_9000_60.0_12.0_11.0_13.0_A"
        }));
        let parsed = parse_hex_station_hero_augment_performance("157", &body)
            .expect("parse augment perf");
        assert_eq!(parsed.champion_id, "157");
        assert_eq!(parsed.data_date, "2026-12-20");
        assert_eq!(parsed.augments.len(), 2);
        assert!(!parsed.augments.iter().any(|row| row.augment_id == "0"));
        // 按胜率降序：1001 60.0% 高于 1389 53.21%
        let first = &parsed.augments[0];
        assert_eq!(first.augment_id, "1001");
        assert_eq!(first.rarity, 1);
        assert_eq!(first.gain_filter, 1);
        assert_eq!(first.sample, 9000);
        approx(first.win_rate, 0.60);
        approx(first.lift, 0.12);
        approx(first.lower, 0.11);
        approx(first.upper, 0.13);
        assert_eq!(first.tier, "A");
        assert_eq!(augment_rarity_name(first.rarity), "silver");
        assert_eq!(augment_rarity_name(2), "gold");
        assert_eq!(augment_rarity_name(3), "prismatic");
        assert_eq!(augment_rarity_name(-1), "");

        let second = &parsed.augments[1];
        assert_eq!(second.augment_id, "1389");
        assert_eq!(second.rarity, 3);
        assert_eq!(second.sample, 18187);
        approx(second.win_rate, 0.5321);
        assert_eq!(second.tier, "S");
    }

    #[test]
    fn parses_shoes_core_triples_and_shoes() {
        let body = envelope(json!({
            "dtstatdate": "20261220",
            "triple_details": "3089,4645,6655_1_48.76_-0.48_14.1_469663#3118,3116,6653_2_47.20_1.10_9.5_100000",
            "shoes_details": "3020_1_48.02_-1.23_21.5_500000#3047_2_47.50_0.20_18.0_300000"
        }));
        let parsed = parse_hex_station_hero_shoes_core("157", &body).expect("parse shoes core");
        assert_eq!(parsed.champion_id, "157");
        assert_eq!(parsed.data_date, "2026-12-20");
        assert_eq!(parsed.triples.len(), 2);
        let top = &parsed.triples[0];
        assert_eq!(top.item_ids, vec!["3089", "4645", "6655"]);
        assert_eq!(top.rank, 1);
        approx(top.win_rate, 0.4876);
        approx(top.lift, -0.0048);
        approx(top.pick_rate, 0.141);
        assert_eq!(top.sample, 469663);
        assert_eq!(parsed.triples[1].item_ids, vec!["3118", "3116", "6653"]);

        assert_eq!(parsed.shoes.len(), 2);
        let shoe = &parsed.shoes[0];
        assert_eq!(shoe.item_id, "3020");
        assert_eq!(shoe.rank, 1);
        approx(shoe.win_rate, 0.4802);
        approx(shoe.lift, -0.0123);
        approx(shoe.pick_rate, 0.215);
        assert_eq!(shoe.sample, 500000);
        assert_eq!(parsed.shoes[1].item_id, "3047");
    }

    #[test]
    fn parses_equip_perf_and_filters_non_completed_items() {
        let body = envelope(json!({
            "dtstatdate": "20261220",
            "hero_base_winrate": "49.24",
            "datadetails": "1027_50.49_1.33_44343_22387_高样本#2031_52.10_0.80_3000_1563_低样本#3070_51.00_2.00_9000_4590_高样本#3089_53.50_4.20_120000_64200_高样本"
        }));
        let parsed = parse_hex_station_hero_equip_perf("157", 2, &body).expect("parse equip perf");
        assert_eq!(parsed.champion_id, "157");
        assert_eq!(parsed.item_type, 2);
        assert_eq!(parsed.data_date, "2026-12-20");
        approx(parsed.hero_base_win_rate, 0.4924);
        assert_eq!(parsed.entries.len(), 4);
        // 按胜率降序
        assert_eq!(parsed.entries[0].item_id, "3089");
        approx(parsed.entries[0].win_rate, 0.535);
        approx(parsed.entries[0].pick_rate, 0.042);
        assert_eq!(parsed.entries[0].sample, 120000);
        assert_eq!(parsed.entries[0].wins, 64200);
        assert_eq!(parsed.entries[0].sample_tag, "高样本");
        assert!(parsed
            .entries
            .iter()
            .any(|entry| entry.item_id == "1027" && entry.sample_tag == "高样本"));

        let completed: BTreeSet<String> = ["3089", "3020"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let filtered = filter_equip_entries_by_completed_ids(&parsed.entries, &completed);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].item_id, "3089");

        let by_predicate =
            filter_equip_entries_by_predicate(&parsed.entries, |item_id| item_id.starts_with("30"));
        let ids: Vec<&str> = by_predicate
            .iter()
            .map(|entry| entry.item_id.as_str())
            .collect();
        assert_eq!(ids, vec!["3089", "3070"]);
    }

    #[test]
    fn rejects_invalid_payloads_and_arguments() {
        assert!(parse_hex_station_hero_rank("").is_err());
        assert!(parse_hex_station_hero_rank("not json").is_err());
        let code_nonzero = json!({
            "code": 1,
            "data": {"_fieldValues": {"R1": "{}"}}
        })
        .to_string();
        assert!(parse_hex_station_hero_rank(&code_nonzero).is_err());
        let empty_fields = json!({"code": 0, "data": {"_fieldValues": {}}}).to_string();
        assert!(parse_hex_station_hero_rank(&empty_fields).is_err());
        let bad_date = envelope(json!({
            "dtstatdate": "2026-12-20",
            "datadetails": "1_157_S_58.89_3702089_1.16_3048"
        }));
        assert!(parse_hex_station_hero_rank(&bad_date).is_err());
        let bad_fields = envelope(json!({
            "dtstatdate": "20261220",
            "datadetails": "1_157_S_58.89"
        }));
        assert!(parse_hex_station_hero_rank(&bad_fields).is_err());
        let empty_details = envelope(json!({"dtstatdate": "20261220", "datadetails": ""}));
        assert!(parse_hex_station_hero_rank(&empty_details).is_err());

        let empty_augments = envelope(json!({
            "dtstatdate": "20261220",
            "data_details": "1_0_-1_1_51266_59.73_11.14_10.72_11.56_S"
        }));
        assert!(parse_hex_station_hero_augment_performance("157", &empty_augments).is_err());
        assert!(parse_hex_station_hero_augment_performance("abc", &empty_augments).is_err());

        let empty_shoes = envelope(json!({
            "dtstatdate": "20261220",
            "triple_details": "",
            "shoes_details": ""
        }));
        assert!(parse_hex_station_hero_shoes_core("157", &empty_shoes).is_err());

        let empty_equip = envelope(json!({
            "dtstatdate": "20261220",
            "hero_base_winrate": "49.24",
            "datadetails": ""
        }));
        assert!(parse_hex_station_hero_equip_perf("157", 2, &empty_equip).is_err());
        assert!(parse_hex_station_hero_equip_perf("157", 3, &empty_equip).is_err());
        // 接受数值型 hero_base_winrate
        let numeric_base = envelope(json!({
            "dtstatdate": "20261220",
            "hero_base_winrate": 49.5,
            "datadetails": "3089_50.0_1.0_100_50_高样本"
        }));
        let parsed = parse_hex_station_hero_equip_perf("157", 2, &numeric_base).unwrap();
        approx(parsed.hero_base_win_rate, 0.495);
    }

    fn sample_cache() -> TencentHexCache {
        let mut hero_augments = BTreeMap::new();
        hero_augments.insert(
            "157".to_string(),
            TencentHexHeroAugmentPerf {
                champion_id: "157".to_string(),
                data_date: "2026-12-20".to_string(),
                augments: vec![TencentHexAugmentPerf {
                    rank: 1,
                    augment_id: "1389".to_string(),
                    rarity: 3,
                    gain_filter: 1,
                    sample: 18187,
                    win_rate: 0.5321,
                    lift: 0.0462,
                    lower: 0.039,
                    upper: 0.0535,
                    tier: "S".to_string(),
                }],
            },
        );
        TencentHexCache {
            schema_version: TENCENT_HEX_CACHE_SCHEMA_VERSION,
            patch_version: "16.24".to_string(),
            fetched_at: "2026-12-20T00:00:00Z".to_string(),
            hero_ranks: TencentHexHeroRanks {
                data_date: "2026-12-20".to_string(),
                heroes: vec![TencentHexHeroRank {
                    rank: 1,
                    champion_id: "157".to_string(),
                    tier: "S".to_string(),
                    win_rate: 0.5889,
                    wins: 3702089,
                    pick_rate: 0.0116,
                    recommend_augment_id: "3048".to_string(),
                }],
            },
            hero_augments,
            hero_shoes_core: BTreeMap::new(),
            hero_equip_perf: BTreeMap::new(),
        }
    }

    #[test]
    fn cache_roundtrip_writes_atomically() {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper_tencent_hex_cache_test_{}_{}",
            std::process::id(),
            unique_nanos()
        ));
        let path = dir.join("data/cache/tencent_hex_cache.json");
        let cache = sample_cache();
        save_tencent_hex_cache_atomic(&path, &cache).expect("save cache");
        assert!(!path.with_file_name("tencent_hex_cache.json.tmp").exists());
        let loaded = load_tencent_hex_cache(&path).expect("load cache");
        assert_eq!(loaded, cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fetch_functions_hit_expected_endpoints_with_referer_and_patch() {
        let mock = start_mock(|request| {
            if request.path.starts_with("/hex_station_hero_rank?") {
                MockResponse::json(sample_hero_rank_body())
            } else if request.path.starts_with("/hex_hero_augment_performance?") {
                MockResponse::json(envelope(json!({
                    "dtstatdate": "20261220",
                    "data_details": "1_0_-1_1_51266_59.73_11.14_10.72_11.56_S#2_1389_3_1_18187_53.21_4.62_3.9_5.35_S"
                })))
            } else if request.path.starts_with("/hex_station_hero_shoes_core?") {
                MockResponse::json(envelope(json!({
                    "dtstatdate": "20261220",
                    "triple_details": "3089,4645,6655_1_48.76_-0.48_14.1_469663",
                    "shoes_details": "3020_1_48.02_-1.23_21.5_500000"
                })))
            } else if request.path.starts_with("/hex_station_hero_equip_perf?") {
                MockResponse::json(envelope(json!({
                    "dtstatdate": "20261220",
                    "hero_base_winrate": "49.24",
                    "datadetails": "1027_50.49_1.33_44343_22387_高样本#3089_53.50_4.20_120000_64200_高样本"
                })))
            } else {
                MockResponse::status(404, format!("unexpected {}", request.path))
            }
        })
        .await;
        let client = build_tencent_hex_client().expect("client");
        let base = mock.base_url.as_str();

        let ranks = fetch_hero_rank_with_client(&client, base, "16.24.1")
            .await
            .expect("fetch ranks");
        assert_eq!(ranks.heroes.len(), 2);
        let augments =
            fetch_hero_augment_performance_with_client(&client, base, "157", "v16.24")
                .await
                .expect("fetch augments");
        assert_eq!(augments.augments.len(), 1);
        let core = fetch_hero_shoes_core_with_client(&client, base, "157", "16.24")
            .await
            .expect("fetch shoes core");
        assert_eq!(core.triples.len(), 1);
        assert_eq!(core.shoes.len(), 1);
        let equip = fetch_hero_equip_perf_with_client(&client, base, "157", 2, "16.24.1")
            .await
            .expect("fetch equip perf");
        assert_eq!(equip.entries.len(), 2);

        let requests = mock.requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        for request in requests.iter() {
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.headers.get("referer").map(String::as_str),
                Some(TENCENT_REFERER)
            );
        }
        assert_eq!(
            requests[0].path,
            "/hex_station_hero_rank?sort_metric=1&sort_order=2&version_id=16.24"
        );
        assert_eq!(
            requests[1].path,
            "/hex_hero_augment_performance?championid=157&city_id=255&stage=255&rarity=255&gain_filter=255&sort_metric=1&sort_order=2&version_id=16.24"
        );
        assert_eq!(
            requests[2].path,
            "/hex_station_hero_shoes_core?version_id=16.24&championid=157"
        );
        assert_eq!(
            requests[3].path,
            "/hex_station_hero_equip_perf?version_id=16.24&championid=157&augmentid=255&item_type=2&hide_low_sample=1&sort_metric=1&sort_order=2"
        );
    }

    #[tokio::test]
    async fn failed_refresh_keeps_existing_cache_untouched() {
        let mock = start_mock(|_| MockResponse::status(500, "boom")).await;
        let dir = std::env::temp_dir().join(format!(
            "hexhelper_tencent_hex_keep_{}_{}",
            std::process::id(),
            unique_nanos()
        ));
        let path = dir.join("data/cache/tencent_hex_cache.json");
        let old_cache = sample_cache();
        save_tencent_hex_cache_atomic(&path, &old_cache).expect("seed cache");
        let before = std::fs::read_to_string(&path).expect("read old cache");

        let client = build_tencent_hex_client().expect("client");
        let error = refresh_hero_ranks_cache_with_client(
            &client,
            mock.base_url.as_str(),
            &path,
            "16.24",
        )
        .await
        .expect_err("fetch should fail");
        assert!(matches!(error, DataError::Status { status: 500, .. }));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(load_tencent_hex_cache(&path).unwrap(), old_cache);

        let error = refresh_hero_cache_with_client(
            &client,
            mock.base_url.as_str(),
            &path,
            "157",
            "16.24",
        )
        .await
        .expect_err("fetch should fail");
        assert!(matches!(error, DataError::Status { status: 500, .. }));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn unique_nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }
}
