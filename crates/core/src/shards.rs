use crate::ranker::{name_similarity, normalize_name, MATCH_THRESHOLD};

pub const STAT_SHARD_RARITY: &str = "属性碎片";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatShardInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedStatShard {
    pub id: String,
    pub name: String,
    pub description: String,
    pub rarity: String,
    pub match_score: f64,
}

/// 海克斯大乱斗内属性碎片（属性锻造器）卡名与效果，来源：CommunityDragon 本地化文本。
pub const STAT_SHARDS: &[StatShardInfo] = &[
    StatShardInfo {
        id: "shard:ad",
        name: "攻击力碎片",
        description: "获得攻击力",
    },
    StatShardInfo {
        id: "shard:ap",
        name: "法术强度碎片",
        description: "获得法术强度",
    },
    StatShardInfo {
        id: "shard:as",
        name: "攻击速度碎片",
        description: "获得攻击速度",
    },
    StatShardInfo {
        id: "shard:ah",
        name: "技能急速碎片",
        description: "获得技能急速",
    },
    StatShardInfo {
        id: "shard:hp",
        name: "生命值碎片",
        description: "获得生命值",
    },
    StatShardInfo {
        id: "shard:prism_hp",
        name: "生命值与体型碎片",
        description: "获得生命值和体型提升",
    },
    StatShardInfo {
        id: "shard:ar",
        name: "护甲碎片",
        description: "获得护甲",
    },
    StatShardInfo {
        id: "shard:mr",
        name: "魔法抗性碎片",
        description: "获得魔法抗性",
    },
    StatShardInfo {
        id: "shard:ms",
        name: "移动速度碎片",
        description: "获得移动速度和体型提升",
    },
    StatShardInfo {
        id: "shard:omnivamp",
        name: "全能吸血碎片",
        description: "获得全能吸血",
    },
    StatShardInfo {
        id: "shard:tenacity",
        name: "韧性碎片",
        description: "获得韧性",
    },
    StatShardInfo {
        id: "shard:crit",
        name: "暴击碎片",
        description: "获得暴击几率",
    },
    StatShardInfo {
        id: "shard:crit_damage",
        name: "暴击伤害碎片",
        description: "获得暴击伤害",
    },
    StatShardInfo {
        id: "shard:mpen",
        name: "法术穿透碎片",
        description: "获得法术穿透",
    },
    StatShardInfo {
        id: "shard:lethality",
        name: "穿甲碎片",
        description: "获得穿甲",
    },
    StatShardInfo {
        id: "shard:hybrid_ad_ap",
        name: "力量碎片",
        description: "获得攻击力和法术强度",
    },
    StatShardInfo {
        id: "shard:hybrid_as_ah",
        name: "迅捷碎片",
        description: "获得攻击速度和技能急速",
    },
    StatShardInfo {
        id: "shard:hybrid_ar_mr",
        name: "坚不可摧碎片",
        description: "获得护甲和魔法抗性",
    },
    StatShardInfo {
        id: "shard:heal_shield",
        name: "治疗与护盾强度碎片",
        description: "获得治疗与护盾强度",
    },
    StatShardInfo {
        id: "shard:pristine",
        name: "碎片增幅碎片",
        description: "提升所有其他属性碎片的效能",
    },
    StatShardInfo {
        id: "shard:random",
        name: "两个随机碎片",
        description: "提供两个随机属性碎片",
    },
    StatShardInfo {
        id: "shard:gold",
        name: "好运碎片",
        description: "立刻以及每回合后获得额外金币",
    },
];

/// 属性碎片卡名匹配：要求 OCR 文本包含“碎片”后缀，避免把“力量”等海克斯误判为碎片。
pub fn resolve_stat_shard(query: &str) -> Option<ResolvedStatShard> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let query_norm = normalize_name(trimmed);
    if !query_norm.contains("碎片") {
        return None;
    }
    let mut best: Option<(&StatShardInfo, f64)> = None;
    for shard in STAT_SHARDS {
        let score = if normalize_name(shard.name) == query_norm {
            1.0
        } else {
            name_similarity(trimmed, shard.name)
        };
        if score < MATCH_THRESHOLD {
            continue;
        }
        if best.is_none_or(|(_, current)| score > current) {
            best = Some((shard, score));
        }
    }
    best.map(|(shard, match_score)| ResolvedStatShard {
        id: shard.id.to_string(),
        name: shard.name.to_string(),
        description: shard.description.to_string(),
        rarity: STAT_SHARD_RARITY.to_string(),
        match_score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_exact_and_fuzzy_stat_shards() {
        let exact = resolve_stat_shard(" 技能急速碎片 ").expect("exact shard");
        assert_eq!(exact.id, "shard:ah");
        assert_eq!(exact.name, "技能急速碎片");
        assert_eq!(exact.rarity, STAT_SHARD_RARITY);

        let fuzzy = resolve_stat_shard("生命值与体型碎片").expect("fuzzy shard");
        assert_eq!(fuzzy.id, "shard:prism_hp");

        let hybrid = resolve_stat_shard("力量碎片").expect("hybrid shard");
        assert_eq!(hybrid.id, "shard:hybrid_ad_ap");
    }

    #[test]
    fn ignores_non_shard_queries() {
        assert!(resolve_stat_shard("力量").is_none());
        assert!(resolve_stat_shard("无限循环往复").is_none());
        assert!(resolve_stat_shard("").is_none());
    }
}
