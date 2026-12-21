use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::data::{AugmentInfo, AugmentStat, HeroInfo, KnowledgeBundle};

pub const WILSON_Z_95: f64 = 1.96;
pub const MATCH_THRESHOLD: f64 = 0.65;
/// 两字卡名单字 OCR 误识别时，编辑距离得分仅 0.5，低于常规阈值。
/// 仅在同位置恰好命中 1 字且候选唯一时采用该兜底分。
const SHORT_NAME_OCR_FALLBACK_SCORE: f64 = 0.72;
/// OCR 常把长名称末尾截断；当候选名称以查询为前缀时略加权，避免被更短的包含项抢走。
const PREFIX_TRUNCATION_BONUS: f64 = 0.02;

pub const GEM_MIN_TOP_GAMES: u64 = 30;
pub const GEM_MIN_DELTA: f64 = 0.025;
pub const LOW_SAMPLE_GAMES: u64 = 30;
pub const TRAP_MIN_GAMES: u64 = 50;
pub const TRAP_MAX_DELTA: f64 = 0.04;

#[derive(Debug, thiserror::Error)]
pub enum RankerError {
    #[error("未找到匹配的英雄: {0}")]
    HeroNotFound(String),
    #[error("未找到匹配的海克斯: {0}")]
    AugmentNotFound(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tag {
    HighEloGem,
    LowSample,
    TrapWarning,
}

impl Tag {
    pub fn as_str(&self) -> &'static str {
        match self {
            Tag::HighEloGem => "high_elo_gem",
            Tag::LowSample => "low_sample",
            Tag::TrapWarning => "trap_warning",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CandidateScore {
    pub query: String,
    pub augment_id: String,
    pub augment_name: String,
    pub rarity: String,
    pub description: String,
    #[serde(default)]
    pub icon_path: String,
    pub match_score: f64,
    pub all_games: u64,
    pub all_wins: u64,
    pub all_win_rate: f64,
    pub all_wilson: f64,
    pub top_games: u64,
    pub top_wins: u64,
    pub top_win_rate: f64,
    pub top_wilson: f64,
    pub tags: Vec<Tag>,
    /// 腾讯国服官方评级（S/A/B/C...），仅腾讯源填充。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub official_tier: Option<String>,
    /// 腾讯国服 lift 提升幅度（比例），仅腾讯源填充。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lift: Option<f64>,
}

/// Wilson 95% 置信下界（z = 1.96）。样本为 0 时返回 0。
pub fn wilson_lower_bound(wins: u64, games: u64, z: f64) -> f64 {
    if games == 0 {
        return 0.0;
    }
    let n = games as f64;
    let p = wins as f64 / n;
    let z2 = z * z;
    let denominator = 1.0 + z2 / n;
    let center = p + z2 / (2.0 * n);
    let margin = z * ((p * (1.0 - p) + z2 / (4.0 * n)) / n).sqrt();
    ((center - margin) / denominator).clamp(0.0, 1.0)
}

pub fn wilson_95(wins: u64, games: u64) -> f64 {
    wilson_lower_bound(wins, games, WILSON_Z_95)
}

fn is_punctuation(ch: char) -> bool {
    ch.is_ascii_punctuation()
        || matches!(
            ch,
            '，' | '。'
                | '、'
                | '！'
                | '？'
                | '：'
                | '；'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '·'
                | '—'
                | '…'
                | '～'
                | '　'
        )
}

pub fn normalize_name(input: &str) -> String {
    input
        .chars()
        .flat_map(|ch| ch.to_lowercase())
        .filter(|ch| !ch.is_whitespace() && !is_punctuation(*ch))
        .collect()
}

/// 归一化名称相似度：完全匹配 1.0，包含关系 0.85~1.0，否则按编辑距离折算。
pub fn name_similarity(a: &str, b: &str) -> f64 {
    similarity_normalized(&normalize_name(a), &normalize_name(b))
}

fn similarity_normalized(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    if a.contains(b) || b.contains(a) {
        let long_len = a.chars().count().max(b.chars().count()) as f64;
        let short_len = a.chars().count().min(b.chars().count()) as f64;
        return 0.85 + 0.15 * (short_len / long_len);
    }
    let distance = levenshtein(a, b) as f64;
    let max_len = a.chars().count().max(b.chars().count()) as f64;
    (1.0 - distance / max_len).clamp(0.0, 1.0)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b_chars.len()).collect();
    let mut current = vec![0usize; b_chars.len() + 1];
    for (i, ca) in a_chars.iter().enumerate() {
        current[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b_chars.len()]
}

fn hero_aliases() -> HashMap<&'static str, &'static str> {
    let mut aliases = HashMap::new();
    for (alias, name) in [
        ("大嘴", "克格莫"),
        ("塞恩", "赛恩"),
        ("光辉", "拉克丝"),
        ("光辉女郎", "拉克丝"),
        ("蒙多", "蒙多医生"),
        ("石头人", "墨菲特"),
        ("瞎子", "李青"),
        ("剑圣", "易"),
        ("火男", "布兰德"),
        ("冰鸟", "艾尼维亚"),
        ("船长", "普朗克"),
        ("卡牌", "崔斯特"),
        ("小法", "维迦"),
        ("飞机", "库奇"),
        ("老鼠", "图奇"),
        ("龙龟", "拉莫斯"),
        ("泰坦", "诺提勒斯"),
        ("猪妹", "瑟庄妮"),
        ("扇子妈", "卡尔玛"),
        ("球女", "辛德拉"),
        ("妖姬", "乐芙兰"),
        ("大头", "黑默丁格"),
        ("机器人", "布里茨"),
        ("大树", "茂凯"),
        ("小炮", "崔丝塔娜"),
        ("掘墓", "约里克"),
        ("猴子", "孙悟空"),
        ("鳄鱼", "雷克顿"),
        ("狗头", "内瑟斯"),
        ("狮子狗", "雷恩加尔"),
        ("螳螂", "卡兹克"),
        ("男刀", "泰隆"),
        ("女刀", "艾瑞莉娅"),
        ("刀妹", "艾瑞莉娅"),
        ("蛇女", "卡西奥佩娅"),
        ("蜘蛛", "伊莉丝"),
        ("豹女", "奈德丽"),
        ("男枪", "格雷福斯"),
        ("女枪", "厄运小姐"),
        ("奥巴马", "卢锡安"),
    ] {
        aliases.insert(alias, name);
    }
    aliases
}

#[derive(Debug, Clone)]
pub struct ResolvedHero {
    pub id: String,
    pub name: String,
    pub title: String,
    pub match_score: f64,
}

pub fn resolve_hero(bundle: &KnowledgeBundle, query: &str) -> Option<ResolvedHero> {
    let query_norm = normalize_name(query);
    if query_norm.is_empty() {
        return None;
    }
    let aliases = hero_aliases();
    let alias_target = aliases.get(query_norm.as_str()).copied();
    let alias_norm = alias_target.map(normalize_name);

    let mut best: Option<ResolvedHero> = None;
    for (id, hero) in &bundle.heroes {
        let name_norm = normalize_name(&hero.name);
        let title_norm = normalize_name(&hero.title);
        let mut score = similarity_normalized(&query_norm, &name_norm)
            .max(similarity_normalized(&query_norm, &title_norm));
        if let Some(alias_norm) = alias_norm.as_deref() {
            score = score
                .max(similarity_normalized(alias_norm, &name_norm))
                .max(1.0_f64.min(similarity_normalized(alias_norm, &title_norm)));
        }
        if score < MATCH_THRESHOLD {
            continue;
        }
        let better = match &best {
            None => true,
            Some(current) => score > current.match_score,
        };
        if better {
            best = Some(ResolvedHero {
                id: id.clone(),
                name: hero.name.clone(),
                title: hero.title.clone(),
                match_score: score,
            });
        }
    }
    best
}

#[derive(Debug, Clone)]
pub struct ResolvedAugment {
    pub id: String,
    pub name: String,
    pub rarity: String,
    pub match_score: f64,
}

pub fn resolve_augment(bundle: &KnowledgeBundle, query: &str) -> Option<ResolvedAugment> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((id, augment)) = bundle.augments.get_key_value(trimmed) {
        return Some(ResolvedAugment {
            id: id.clone(),
            name: augment.name.clone(),
            rarity: augment.rarity.clone(),
            match_score: 1.0,
        });
    }
    // 先按原始名称精确匹配，区分归一化后相同的名称（如「罪恶快感」与「罪恶快感！」）。
    if let Some((id, augment)) = bundle
        .augments
        .iter()
        .find(|(_, augment)| augment.name.trim() == trimmed)
    {
        return Some(ResolvedAugment {
            id: id.clone(),
            name: augment.name.clone(),
            rarity: augment.rarity.clone(),
            match_score: 1.0,
        });
    }
    let query_norm = normalize_name(trimmed);
    let query_len = query_norm.chars().count();
    if query_len == 0 {
        return None;
    }
    // 「邦！」这类归一化后仅剩一个字的名称，只接受唯一精确归一化匹配，避免单字噪声误配。
    if query_len == 1 {
        let mut exact: Option<ResolvedAugment> = None;
        for (id, augment) in &bundle.augments {
            if normalize_name(&augment.name) != query_norm {
                continue;
            }
            if exact.is_some() {
                return None;
            }
            exact = Some(ResolvedAugment {
                id: id.clone(),
                name: augment.name.clone(),
                rarity: augment.rarity.clone(),
                match_score: 1.0,
            });
        }
        return exact;
    }
    let mut best: Option<ResolvedAugment> = None;
    for (id, augment) in &bundle.augments {
        let name_norm = normalize_name(&augment.name);
        let name_len = name_norm.chars().count();
        // 单字或过短的 OCR 噪声与长卡名做包含匹配会误命中，要求查询至少达到目标名长度的 60%。
        if query_len < 2 || query_len * 5 < name_len * 3 {
            continue;
        }
        let mut score = similarity_normalized(&query_norm, &name_norm);
        if score < MATCH_THRESHOLD {
            continue;
        }
        if name_len > query_len && name_norm.starts_with(&query_norm) {
            score = (score + PREFIX_TRUNCATION_BONUS).min(1.0);
        }
        let better = match &best {
            None => true,
            Some(current) => score > current.match_score,
        };
        if better {
            best = Some(ResolvedAugment {
                id: id.clone(),
                name: augment.name.clone(),
                rarity: augment.rarity.clone(),
                match_score: score,
            });
        }
    }
    if query_len == 2 {
        if let Some(fallback) = resolve_short_augment_fallback(bundle, &query_norm) {
            if best
                .as_ref()
                .is_none_or(|current| fallback.match_score > current.match_score)
            {
                best = Some(fallback);
            }
        }
    }
    best
}

/// 两字海克斯单字误识别兜底：同位置命中 1 字且全部两字候选中仅有一个满足时匹配，
/// 例如「注模」→「注魔」、「可血」→「渴血」；存在多个候选时放弃以避免误配。
fn resolve_short_augment_fallback(
    bundle: &KnowledgeBundle,
    query_norm: &str,
) -> Option<ResolvedAugment> {
    let query_chars: Vec<char> = query_norm.chars().collect();
    if query_chars.len() != 2 {
        return None;
    }
    let mut found: Option<ResolvedAugment> = None;
    for (id, augment) in &bundle.augments {
        let name_norm = normalize_name(&augment.name);
        let chars: Vec<char> = name_norm.chars().collect();
        if chars.len() != 2 {
            continue;
        }
        let same_position = (0..2)
            .filter(|&index| chars[index] == query_chars[index])
            .count();
        if same_position != 1 {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(ResolvedAugment {
            id: id.clone(),
            name: augment.name.clone(),
            rarity: augment.rarity.clone(),
            match_score: SHORT_NAME_OCR_FALLBACK_SCORE,
        });
    }
    found
}

pub fn rank_candidates(
    bundle: &KnowledgeBundle,
    hero_query: &str,
    candidate_queries: &[String],
) -> Result<(ResolvedHero, Vec<CandidateScore>), RankerError> {
    let hero_resolved = resolve_hero(bundle, hero_query)
        .ok_or_else(|| RankerError::HeroNotFound(hero_query.to_string()))?;
    let hero = bundle
        .heroes
        .get(&hero_resolved.id)
        .expect("resolved hero must exist in bundle");

    let all_stats = bundle.hero_augments.get(&hero_resolved.id);
    let top_stats = bundle.top_hero_augments.get(&hero_resolved.id);

    let mut scores = Vec::with_capacity(candidate_queries.len());
    for query in candidate_queries {
        let resolved = resolve_augment(bundle, query)
            .ok_or_else(|| RankerError::AugmentNotFound(query.clone()))?;
        let augment = bundle
            .augments
            .get(&resolved.id)
            .expect("resolved augment must exist in bundle");
        let all_stat = lookup_stat(all_stats, &resolved.id);
        let top_stat = lookup_stat(top_stats, &resolved.id);
        scores.push(score_candidate(hero, augment, &resolved, query, &all_stat, &top_stat));
    }

    scores.sort_by(|left, right| {
        right
            .all_wilson
            .partial_cmp(&left.all_wilson)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                right
                    .top_wilson
                    .partial_cmp(&left.top_wilson)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| right.all_games.cmp(&left.all_games))
            .then_with(|| left.augment_id.cmp(&right.augment_id))
    });

    Ok((hero_resolved, scores))
}

fn lookup_stat(
    stats: Option<&std::collections::BTreeMap<String, AugmentStat>>,
    augment_id: &str,
) -> AugmentStat {
    stats
        .and_then(|map| map.get(augment_id))
        .cloned()
        .unwrap_or_default()
}

fn score_candidate(
    hero: &HeroInfo,
    augment: &AugmentInfo,
    resolved: &ResolvedAugment,
    query: &str,
    all_stat: &AugmentStat,
    top_stat: &AugmentStat,
) -> CandidateScore {
    let all_wilson = wilson_95(all_stat.wins, all_stat.games);
    let top_wilson = wilson_95(top_stat.wins, top_stat.games);

    let mut tags = Vec::new();
    if top_stat.games >= GEM_MIN_TOP_GAMES && (top_wilson - all_wilson) >= GEM_MIN_DELTA {
        tags.push(Tag::HighEloGem);
    }
    if all_stat.games < LOW_SAMPLE_GAMES || all_stat.low_sample {
        tags.push(Tag::LowSample);
    }
    if all_stat.games >= TRAP_MIN_GAMES && all_wilson < hero.win_rate - TRAP_MAX_DELTA {
        tags.push(Tag::TrapWarning);
    }

    CandidateScore {
        query: query.to_string(),
        augment_id: resolved.id.clone(),
        augment_name: resolved.name.clone(),
        rarity: resolved.rarity.clone(),
        description: augment.description.clone(),
        icon_path: augment.icon_path.clone(),
        match_score: resolved.match_score,
        all_games: all_stat.games,
        all_wins: all_stat.wins,
        all_win_rate: all_stat.win_rate,
        all_wilson,
        top_games: top_stat.games,
        top_wins: top_stat.wins,
        top_win_rate: top_stat.win_rate,
        top_wilson,
        tags,
        official_tier: None,
        lift: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{BundleMeta, AugmentInfo, KnowledgeBundle};
    use std::collections::BTreeMap;

    fn approx(actual: f64, expected: f64, epsilon: f64) {
        assert!(
            (actual - expected).abs() < epsilon,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn wilson_matches_reference_values() {
        approx(wilson_95(50, 100), 0.40382982859014716, 1e-9);
        approx(wilson_95(60, 100), 0.5020007846184025, 1e-9);
        approx(wilson_95(100, 100), 0.963005192523998, 1e-9);
        approx(wilson_95(30, 50), 0.4618118910275937, 1e-9);
        assert_eq!(wilson_95(0, 0), 0.0);
        assert_eq!(wilson_95(5, 0), 0.0);
        assert!(wilson_95(60, 100) > wilson_95(50, 100));
        assert!(wilson_95(50, 100) > wilson_95(50, 1000));
    }

    #[test]
    fn normalize_and_fuzzy_match_names() {
        assert_eq!(normalize_name(" 秘术·冲拳！ "), "秘术冲拳");
        assert!(name_similarity("秘术重拳", "秘术冲拳") >= MATCH_THRESHOLD);
        assert!(name_similarity("无限循环", "无限循环往复") > name_similarity("无限循环", "循环往复"));
        assert!(name_similarity("完全无关", "秘术冲拳") < MATCH_THRESHOLD);
    }

    #[test]
    fn resolves_short_augment_names_with_single_ocr_character_error() {
        let mut bundle = sample_bundle();
        for (id, name, rarity) in [
            ("2016", "注魔", "silver"),
            ("1138", "渴血", "silver"),
            ("1007", "大力", "silver"),
            ("3018", "大腕", "prismatic"),
        ] {
            bundle.augments.insert(
                id.to_string(),
                AugmentInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    rarity: rarity.to_string(),
                    description: String::new(),
                    icon_path: String::new(),
                },
            );
        }
        let note = resolve_augment(&bundle, "注模").expect("注模应兜底匹配到注魔");
        assert_eq!(note.name, "注魔");
        assert_eq!(note.match_score, SHORT_NAME_OCR_FALLBACK_SCORE);
        let blood = resolve_augment(&bundle, "可血").expect("可血应兜底匹配到渴血");
        assert_eq!(blood.name, "渴血");
        // 同位置命中多个两字候选时放弃兜底，避免误配。
        assert!(resolve_augment(&bundle, "大打").is_none());
        assert_eq!(
            resolve_augment(&bundle, "注魔")
                .expect("exact match")
                .match_score,
            1.0
        );
    }

    #[test]
    fn resolves_special_names_and_truncated_prefixes() {
        let mut bundle = sample_bundle();
        for (id, name, rarity) in [
            ("1322", "罪恶快感", "gold"),
            ("3004", "罪恶快感！", "gold"),
            ("2111", "邦！", "gold"),
            ("1402", "属性叠属性叠属性！", "prismatic"),
            ("1403", "属性叠属性！", "gold"),
            ("1404", "属性！", "silver"),
        ] {
            bundle.augments.insert(
                id.to_string(),
                AugmentInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    rarity: rarity.to_string(),
                    description: String::new(),
                    icon_path: String::new(),
                },
            );
        }
        // 归一化后重复的名称按原始标点区分。
        assert_eq!(resolve_augment(&bundle, "罪恶快感").unwrap().id, "1322");
        assert_eq!(resolve_augment(&bundle, "罪恶快感！").unwrap().id, "3004");
        // 归一化后仅剩单字的名称允许精确匹配。
        assert_eq!(resolve_augment(&bundle, "邦").unwrap().id, "2111");
        assert_eq!(resolve_augment(&bundle, "邦！").unwrap().id, "2111");
        // 长名称被 OCR 截断为前缀时，优先匹配长名称而不是更短的包含项。
        assert_eq!(resolve_augment(&bundle, "属性叠属性叠").unwrap().id, "1402");
        assert_eq!(resolve_augment(&bundle, "属性叠属性！").unwrap().id, "1403");
    }

    fn sample_bundle() -> KnowledgeBundle {
        let mut heroes = BTreeMap::new();
        for (id, name, title, wr) in [
            ("99", "拉克丝", "光辉女郎", 0.49),
            ("14", "赛恩", "亡灵战神", 0.5),
            ("516", "奥恩", "山隐之焰", 0.48),
            ("36", "蒙多医生", "祖安狂人", 0.51),
            ("96", "克格莫", "深渊巨口", 0.48),
            ("117", "璐璐", "仙灵女巫", 0.49),
        ] {
            heroes.insert(
                id.to_string(),
                HeroInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    title: title.to_string(),
                    games: 1000,
                    wins: 500,
                    win_rate: wr,
                    pick_rate: 0.01,
                    rank: 1,
                    low_sample: false,
                    core_builds: vec![],
                },
            );
        }

        let mut augments = BTreeMap::new();
        for (id, name, rarity) in [
            ("100", "强势海克斯", "prismatic"),
            ("200", "陷阱海克斯", "gold"),
            ("300", "样本不足", "silver"),
            ("400", "标记低样本", "gold"),
            ("1388", "无限循环往复", "prismatic"),
            ("1068", "循环往复", "gold"),
            ("3055", "终极循环往复", "silver"),
            ("1058", "秘术冲拳", "prismatic"),
            ("1310", "小丑学院", "prismatic"),
        ] {
            augments.insert(
                id.to_string(),
                AugmentInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    rarity: rarity.to_string(),
                    description: String::new(),
                    icon_path: String::new(),
                },
            );
        }

        let stat = |games: u64, wins: u64, low_sample: bool| AugmentStat {
            games,
            wins,
            win_rate: if games == 0 { 0.0 } else { wins as f64 / games as f64 },
            low_sample,
        };

        let mut hero_augments = BTreeMap::new();
        let mut lux_all = BTreeMap::new();
        lux_all.insert("100".to_string(), stat(100, 60, false));
        lux_all.insert("200".to_string(), stat(100, 30, false));
        lux_all.insert("300".to_string(), stat(10, 5, false));
        lux_all.insert("400".to_string(), stat(100, 70, true));
        lux_all.insert("1388".to_string(), stat(100, 52, false));
        lux_all.insert("1058".to_string(), stat(80, 41, false));
        hero_augments.insert("99".to_string(), lux_all);

        let mut hero_top = BTreeMap::new();
        let mut lux_top = BTreeMap::new();
        lux_top.insert("100".to_string(), stat(100, 80, false));
        lux_top.insert("200".to_string(), stat(20, 12, false));
        lux_top.insert("1388".to_string(), stat(100, 62, false));
        hero_top.insert("99".to_string(), lux_top);

        KnowledgeBundle {
            meta: BundleMeta {
                patch: "test".to_string(),
                seq: 1,
                snapshot_at: None,
                source_path: "test".to_string(),
                hero_count: heroes.len(),
                augment_count: augments.len(),
                described_augment_count: 0,
                item_ranking_version: crate::ITEM_RANKING_VERSION,
            },
            heroes,
            items: BTreeMap::new(),
            item_icons: BTreeMap::new(),
            hero_top_items: BTreeMap::new(),
            augments,
            hero_augments,
            top_hero_augments: hero_top,
        }
    }

    #[test]
    fn hero_resolution_handles_aliases_titles_and_typos() {
        let bundle = sample_bundle();
        assert_eq!(resolve_hero(&bundle, "拉克丝").unwrap().id, "99");
        assert_eq!(resolve_hero(&bundle, "光辉女郎").unwrap().id, "99");
        assert_eq!(resolve_hero(&bundle, "大嘴").unwrap().name, "克格莫");
        assert_eq!(resolve_hero(&bundle, "蒙多").unwrap().name, "蒙多医生");
        assert_eq!(resolve_hero(&bundle, "塞恩").unwrap().name, "赛恩");
        assert!(resolve_hero(&bundle, "不存在的英雄").is_none());
    }

    #[test]
    fn augment_resolution_prefers_containment_and_tolerates_typo() {
        let bundle = sample_bundle();
        assert_eq!(resolve_augment(&bundle, "无限循环").unwrap().id, "1388");
        assert_eq!(resolve_augment(&bundle, "秘术重拳").unwrap().id, "1058");
        assert_eq!(resolve_augment(&bundle, "小丑学院").unwrap().id, "1310");
        assert!(resolve_augment(&bundle, "完全不存在").is_none());
        // 单字/极短 OCR 碎片不能靠包含关系误命中长卡名
        assert!(resolve_augment(&bundle, "技").is_none());
        assert!(resolve_augment(&bundle, "无限").is_none());
    }

    #[test]
    fn rank_candidates_sorts_by_wilson_and_labels_tags() {
        let bundle = sample_bundle();
        let queries = vec![
            "300".to_string(),
            "陷阱海克斯".to_string(),
            "强势海克斯".to_string(),
        ];
        let (hero, ranked) = rank_candidates(&bundle, "拉克丝", &queries).unwrap();
        assert_eq!(hero.id, "99");
        let names: Vec<&str> = ranked.iter().map(|c| c.augment_name.as_str()).collect();
        assert_eq!(names, vec!["强势海克斯", "样本不足", "陷阱海克斯"]);

        let gem = &ranked[0];
        approx(gem.all_wilson, wilson_95(60, 100), 1e-12);
        approx(gem.top_wilson, wilson_95(80, 100), 1e-12);
        assert!(gem.tags.contains(&Tag::HighEloGem));
        assert!(!gem.tags.contains(&Tag::LowSample));
        assert!(!gem.tags.contains(&Tag::TrapWarning));

        let low_sample = &ranked[1];
        assert!(low_sample.tags.contains(&Tag::LowSample));
        assert!(!low_sample.tags.contains(&Tag::TrapWarning));

        let trap = &ranked[2];
        assert!(trap.tags.contains(&Tag::TrapWarning));
        assert!(!trap.tags.contains(&Tag::LowSample));
        assert!(!trap.tags.contains(&Tag::HighEloGem));
    }

    #[test]
    fn rank_candidates_honors_source_low_sample_flag() {
        let bundle = sample_bundle();
        let (_, ranked) = rank_candidates(&bundle, "拉克丝", &["标记低样本".to_string()]).unwrap();
        assert_eq!(ranked[0].all_games, 100);
        assert!(ranked[0].tags.contains(&Tag::LowSample));
    }

    #[test]
    fn rank_candidates_reports_unknown_inputs() {
        let bundle = sample_bundle();
        assert!(matches!(
            rank_candidates(&bundle, "未知英雄", &["强势海克斯".to_string()]),
            Err(RankerError::HeroNotFound(_))
        ));
        assert!(matches!(
            rank_candidates(&bundle, "拉克丝", &["未知海克斯".to_string()]),
            Err(RankerError::AugmentNotFound(_))
        ));
    }
}
