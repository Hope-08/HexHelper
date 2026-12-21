use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::data::tencent_hex::{augment_rarity_name, TencentHexAugmentPerf, TencentHexHeroRank};
use crate::data::KnowledgeBundle;
use crate::ranker::RankerError;

pub const BENCH_TOP_N: usize = 5;
pub const AUGMENT_PREVIEW_TOP_N: usize = 3;

/// 选人阶段单个英雄的评分（胜率差为相对当前英雄的差值，不含任何重随/骰子字段）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct HeroPickScore {
    #[serde(default)]
    pub champion_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub pick_rate: f64,
    /// aramhex 场次；腾讯源按胜率反推的近似场次。
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub wins: u64,
    /// 候选英雄相对当前英雄的胜率差（比例，当前英雄恒为 0）。
    #[serde(default)]
    pub win_rate_delta: f64,
    #[serde(default)]
    pub recommend_augment_id: Option<String>,
    #[serde(default)]
    pub is_current: bool,
}

/// 当前英雄高胜率海克斯预告条目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AugmentPreviewScore {
    #[serde(default)]
    pub augment_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub win_rate_delta: f64,
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub lift: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ChampSelectScore {
    #[serde(default)]
    pub current: HeroPickScore,
    #[serde(default)]
    pub bench: Vec<HeroPickScore>,
    #[serde(default)]
    pub augment_previews: Vec<AugmentPreviewScore>,
}

fn sort_and_truncate_bench(bench: &mut Vec<HeroPickScore>) {
    bench.sort_by(|left, right| {
        right
            .win_rate_delta
            .total_cmp(&left.win_rate_delta)
            .then_with(|| right.win_rate.total_cmp(&left.win_rate))
            .then_with(|| right.games.cmp(&left.games))
            .then_with(|| left.champion_id.cmp(&right.champion_id))
    });
    bench.truncate(BENCH_TOP_N);
}

fn sort_and_truncate_augments(previews: &mut Vec<AugmentPreviewScore>) {
    previews.sort_by(|left, right| {
        right
            .win_rate
            .total_cmp(&left.win_rate)
            .then_with(|| right.games.cmp(&left.games))
            .then_with(|| left.augment_id.cmp(&right.augment_id))
    });
    previews.truncate(AUGMENT_PREVIEW_TOP_N);
}

/// 基于 aramhex-data 知识库为当前英雄、备选席（Top 5）与当前英雄高胜率海克斯（Top 3）打分。
pub fn score_champ_select_from_bundle(
    bundle: &KnowledgeBundle,
    current_champion_id: &str,
    bench_champion_ids: &[String],
) -> Result<ChampSelectScore, RankerError> {
    let current_id = current_champion_id.trim();
    let current_hero = bundle
        .heroes
        .get(current_id)
        .ok_or_else(|| RankerError::HeroNotFound(current_id.to_string()))?;
    let baseline = current_hero.win_rate;
    let current = HeroPickScore {
        champion_id: current_id.to_string(),
        name: current_hero.name.clone(),
        win_rate: current_hero.win_rate,
        pick_rate: current_hero.pick_rate,
        games: current_hero.games,
        wins: current_hero.wins,
        win_rate_delta: 0.0,
        recommend_augment_id: None,
        is_current: true,
    };

    let mut bench = Vec::new();
    let mut seen = HashSet::new();
    for raw_id in bench_champion_ids {
        let id = raw_id.trim();
        if id.is_empty() || id == current_id || !seen.insert(id.to_string()) {
            continue;
        }
        let Some(hero) = bundle.heroes.get(id) else {
            continue;
        };
        bench.push(HeroPickScore {
            champion_id: id.to_string(),
            name: hero.name.clone(),
            win_rate: hero.win_rate,
            pick_rate: hero.pick_rate,
            games: hero.games,
            wins: hero.wins,
            win_rate_delta: hero.win_rate - baseline,
            recommend_augment_id: None,
            is_current: false,
        });
    }
    sort_and_truncate_bench(&mut bench);

    let stats = bundle
        .top_hero_augments
        .get(current_id)
        .filter(|map| !map.is_empty())
        .or_else(|| bundle.hero_augments.get(current_id));
    let mut augment_previews = Vec::new();
    if let Some(stats) = stats {
        for (augment_id, stat) in stats {
            if stat.games == 0 {
                continue;
            }
            let info = bundle.augments.get(augment_id);
            augment_previews.push(AugmentPreviewScore {
                augment_id: augment_id.clone(),
                name: info
                    .map(|augment| augment.name.clone())
                    .unwrap_or_else(|| augment_id.clone()),
                rarity: info.map(|augment| augment.rarity.clone()).unwrap_or_default(),
                win_rate: stat.win_rate,
                win_rate_delta: stat.win_rate - baseline,
                games: stat.games,
                tier: String::new(),
                lift: 0.0,
            });
        }
    }
    sort_and_truncate_augments(&mut augment_previews);

    Ok(ChampSelectScore {
        current,
        bench,
        augment_previews,
    })
}

fn hero_score_from_tencent_rank(
    rank: &TencentHexHeroRank,
    baseline: f64,
    is_current: bool,
) -> HeroPickScore {
    let champion_id = rank.champion_id.trim().to_string();
    let games = if rank.win_rate > 0.0 {
        (rank.wins as f64 / rank.win_rate).round() as u64
    } else {
        rank.wins
    };
    let recommend = rank.recommend_augment_id.trim();
    HeroPickScore {
        champion_id: champion_id.clone(),
        name: champion_id,
        win_rate: rank.win_rate,
        pick_rate: rank.pick_rate,
        games,
        wins: rank.wins,
        win_rate_delta: if is_current {
            0.0
        } else {
            rank.win_rate - baseline
        },
        recommend_augment_id: if recommend.is_empty() || recommend == "0" {
            None
        } else {
            Some(recommend.to_string())
        },
        is_current,
    }
}

/// 基于腾讯国服全英雄总榜与当前英雄海克斯表现打分（Top 5 备选 + Top 3 高胜率海克斯预告）。
pub fn score_champ_select_from_tencent(
    hero_ranks: &[TencentHexHeroRank],
    current_augment_perfs: &[TencentHexAugmentPerf],
    current_champion_id: &str,
    bench_champion_ids: &[String],
) -> Result<ChampSelectScore, RankerError> {
    let current_id = current_champion_id.trim();
    let current_rank = hero_ranks
        .iter()
        .find(|entry| entry.champion_id.trim() == current_id)
        .ok_or_else(|| RankerError::HeroNotFound(current_id.to_string()))?;
    let baseline = current_rank.win_rate;
    let current = hero_score_from_tencent_rank(current_rank, baseline, true);

    let mut bench = Vec::new();
    let mut seen = HashSet::new();
    for raw_id in bench_champion_ids {
        let id = raw_id.trim();
        if id.is_empty() || id == current_id || !seen.insert(id.to_string()) {
            continue;
        }
        let Some(rank) = hero_ranks
            .iter()
            .find(|entry| entry.champion_id.trim() == id)
        else {
            continue;
        };
        bench.push(hero_score_from_tencent_rank(rank, baseline, false));
    }
    sort_and_truncate_bench(&mut bench);

    let mut augment_previews = current_augment_perfs
        .iter()
        .filter(|perf| {
            let id = perf.augment_id.trim();
            !id.is_empty() && id != "0" && perf.sample > 0
        })
        .map(|perf| {
            let augment_id = perf.augment_id.trim().to_string();
            AugmentPreviewScore {
                name: augment_id.clone(),
                augment_id,
                rarity: augment_rarity_name(perf.rarity).to_string(),
                win_rate: perf.win_rate,
                win_rate_delta: perf.win_rate - baseline,
                games: perf.sample,
                tier: perf.tier.clone(),
                lift: perf.lift,
            }
        })
        .collect::<Vec<_>>();
    sort_and_truncate_augments(&mut augment_previews);

    Ok(ChampSelectScore {
        current,
        bench,
        augment_previews,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{AugmentInfo, AugmentStat, BundleMeta, HeroInfo};
    use std::collections::BTreeMap;

    fn approx(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    fn hero(id: &str, name: &str, win_rate: f64, pick_rate: f64) -> HeroInfo {
        HeroInfo {
            id: id.to_string(),
            name: name.to_string(),
            title: String::new(),
            games: 1000,
            wins: (win_rate * 1000.0).round() as u64,
            win_rate,
            pick_rate,
            rank: 1,
            low_sample: false,
            core_builds: Vec::new(),
        }
    }

    fn augment(id: &str, name: &str, rarity: &str) -> AugmentInfo {
        AugmentInfo {
            id: id.to_string(),
            name: name.to_string(),
            rarity: rarity.to_string(),
            description: String::new(),
            icon_path: String::new(),
        }
    }

    fn stat(games: u64, win_rate: f64) -> AugmentStat {
        AugmentStat {
            games,
            wins: (games as f64 * win_rate).round() as u64,
            win_rate,
            low_sample: false,
        }
    }

    fn sample_bundle() -> KnowledgeBundle {
        let mut heroes = BTreeMap::new();
        for (id, name, win_rate, pick_rate) in [
            ("157", "亚索", 0.55, 0.10),
            ("1", "安妮", 0.60, 0.05),
            ("2", "奥拉夫", 0.50, 0.04),
            ("3", "拉克丝", 0.58, 0.03),
            ("4", "盖伦", 0.57, 0.02),
            ("5", "艾希", 0.56, 0.01),
            ("6", "布隆", 0.65, 0.08),
        ] {
            heroes.insert(
                id.to_string(),
                hero(id, name, win_rate, pick_rate),
            );
        }

        let mut augments = BTreeMap::new();
        for (id, name, rarity) in [
            ("1001", "泰坦的坚决", "prismatic"),
            ("1002", "尖端发明家", "gold"),
            ("1003", "大力", "silver"),
            ("1004", "无限循环往复", "prismatic"),
            ("1005", "空样本", "silver"),
            ("9001", "全量样本", "gold"),
        ] {
            augments.insert(id.to_string(), augment(id, name, rarity));
        }

        let mut top_hero_augments = BTreeMap::new();
        let mut yasuo_top = BTreeMap::new();
        yasuo_top.insert("1001".to_string(), stat(1000, 0.62));
        yasuo_top.insert("1002".to_string(), stat(500, 0.58));
        yasuo_top.insert("1003".to_string(), stat(300, 0.60));
        yasuo_top.insert("1004".to_string(), stat(200, 0.61));
        yasuo_top.insert("1005".to_string(), stat(0, 0.0));
        top_hero_augments.insert("157".to_string(), yasuo_top);

        let mut hero_augments = BTreeMap::new();
        let mut annie_all = BTreeMap::new();
        annie_all.insert("9001".to_string(), stat(400, 0.66));
        annie_all.insert("1002".to_string(), stat(100, 0.52));
        hero_augments.insert("1".to_string(), annie_all);

        KnowledgeBundle {
            meta: BundleMeta {
                patch: "16.24.1".to_string(),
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
            top_hero_augments,
        }
    }

    #[test]
    fn bundle_scoring_sorts_bench_top5_and_previews_top3_with_delta() {
        let bundle = sample_bundle();
        let bench_ids: Vec<String> = [
            "1", "2", "3", "4", "5", "6", "157", "999", "3",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let score = score_champ_select_from_bundle(&bundle, "157", &bench_ids)
            .expect("score bundle select");

        assert_eq!(score.current.champion_id, "157");
        assert_eq!(score.current.name, "亚索");
        assert!(score.current.is_current);
        approx(score.current.win_rate, 0.55);
        approx(score.current.win_rate_delta, 0.0);

        let ids: Vec<&str> = score.bench.iter().map(|row| row.champion_id.as_str()).collect();
        assert_eq!(ids, vec!["6", "1", "3", "4", "5"]);
        assert!(score.bench.iter().all(|row| !row.is_current));
        approx(score.bench[0].win_rate_delta, 0.10);
        approx(score.bench[1].win_rate_delta, 0.05);
        approx(score.bench[2].win_rate_delta, 0.03);
        approx(score.bench[4].win_rate_delta, 0.01);
        assert!(!score.bench.iter().any(|row| row.champion_id == "2"));
        assert!(!score.bench.iter().any(|row| row.champion_id == "157"));
        assert!(!score.bench.iter().any(|row| row.champion_id == "999"));

        let preview_ids: Vec<&str> = score
            .augment_previews
            .iter()
            .map(|row| row.augment_id.as_str())
            .collect();
        assert_eq!(preview_ids, vec!["1001", "1004", "1003"]);
        assert_eq!(score.augment_previews[0].name, "泰坦的坚决");
        assert_eq!(score.augment_previews[0].rarity, "prismatic");
        approx(score.augment_previews[0].win_rate, 0.62);
        approx(score.augment_previews[0].win_rate_delta, 0.07);
        approx(score.augment_previews[1].win_rate_delta, 0.06);
        approx(score.augment_previews[2].win_rate_delta, 0.05);

        let json = serde_json::to_string(&score).unwrap();
        assert!(!json.contains("reroll"));
        assert!(!json.contains("dice"));
    }

    #[test]
    fn bundle_scoring_falls_back_to_hero_augments_and_rejects_unknown_hero() {
        let bundle = sample_bundle();
        let score = score_champ_select_from_bundle(&bundle, "1", &[])
            .expect("score fallback previews");
        let ids: Vec<&str> = score
            .augment_previews
            .iter()
            .map(|row| row.augment_id.as_str())
            .collect();
        assert_eq!(ids, vec!["9001", "1002"]);
        approx(score.augment_previews[0].win_rate_delta, 0.06);

        assert!(matches!(
            score_champ_select_from_bundle(&bundle, "404", &[]),
            Err(RankerError::HeroNotFound(_))
        ));
    }

    fn rank(champion_id: &str, win_rate: f64, recommend: &str) -> TencentHexHeroRank {
        TencentHexHeroRank {
            rank: 1,
            champion_id: champion_id.to_string(),
            tier: "S".to_string(),
            win_rate,
            wins: (win_rate * 1_000_000.0).round() as u64,
            pick_rate: 0.02,
            recommend_augment_id: recommend.to_string(),
        }
    }

    fn augment_perf(
        augment_id: &str,
        rarity: i32,
        sample: u64,
        win_rate: f64,
        tier: &str,
    ) -> TencentHexAugmentPerf {
        TencentHexAugmentPerf {
            rank: 1,
            augment_id: augment_id.to_string(),
            rarity,
            gain_filter: 1,
            sample,
            win_rate,
            lift: win_rate - 0.55,
            lower: 0.0,
            upper: 0.0,
            tier: tier.to_string(),
        }
    }

    #[test]
    fn tencent_scoring_sorts_bench_and_previews_without_placeholder_augment() {
        let ranks = vec![
            rank("157", 0.55, "0"),
            rank("1", 0.60, "3048"),
            rank("2", 0.50, ""),
            rank("3", 0.58, "0"),
            rank("4", 0.57, "0"),
            rank("5", 0.56, "0"),
            rank("6", 0.65, "0"),
        ];
        let perfs = vec![
            augment_perf("0", -1, 51266, 0.99, "S"),
            augment_perf("1001", 3, 1000, 0.62, "S"),
            augment_perf("1002", 2, 500, 0.58, "A"),
            augment_perf("1003", 1, 300, 0.60, "A"),
            augment_perf("1004", 3, 200, 0.61, "S"),
        ];
        let bench_ids: Vec<String> = ["1", "2", "3", "4", "5", "6", "157", "999"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let score = score_champ_select_from_tencent(&ranks, &perfs, "157", &bench_ids)
            .expect("score tencent select");

        assert_eq!(score.current.champion_id, "157");
        assert!(score.current.is_current);
        assert_eq!(score.current.recommend_augment_id, None);
        assert_eq!(score.current.games, 1_000_000);
        approx(score.current.win_rate_delta, 0.0);

        let ids: Vec<&str> = score.bench.iter().map(|row| row.champion_id.as_str()).collect();
        assert_eq!(ids, vec!["6", "1", "3", "4", "5"]);
        approx(score.bench[0].win_rate_delta, 0.10);
        approx(score.bench[1].win_rate_delta, 0.05);
        assert_eq!(score.bench[1].recommend_augment_id.as_deref(), Some("3048"));
        assert_eq!(score.bench[2].recommend_augment_id, None);
        assert_eq!(score.bench[2].name, "3");

        let preview_ids: Vec<&str> = score
            .augment_previews
            .iter()
            .map(|row| row.augment_id.as_str())
            .collect();
        assert_eq!(preview_ids, vec!["1001", "1004", "1003"]);
        assert_eq!(score.augment_previews[0].rarity, "prismatic");
        assert_eq!(score.augment_previews[2].rarity, "silver");
        assert_eq!(score.augment_previews[0].tier, "S");
        approx(score.augment_previews[0].win_rate_delta, 0.07);
        approx(score.augment_previews[0].lift, 0.07);
        approx(score.augment_previews[1].win_rate_delta, 0.06);
        approx(score.augment_previews[2].win_rate_delta, 0.05);

        let json = serde_json::to_string(&score).unwrap();
        assert!(!json.contains("reroll"));
        assert!(!json.contains("dice"));

        assert!(matches!(
            score_champ_select_from_tencent(&ranks, &perfs, "404", &[]),
            Err(RankerError::HeroNotFound(_))
        ));
    }
}
