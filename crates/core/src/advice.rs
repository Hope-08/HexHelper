use serde::Serialize;

use crate::data::KnowledgeBundle;
use crate::llm::{
    localize_core_builds, AdviceCandidate, AdviceHero, AdvicePickedAugment, AdviceRequest,
};
use crate::ranker::{resolve_augment, resolve_hero, CandidateScore, ResolvedHero, Tag};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LocalFallbackSummary {
    pub pick: String,
    pub should_reroll: bool,
    pub headline: String,
    pub detail: String,
}

/// 无 AI 密钥或 AI 不可用时的纯本地大数据战术摘要（零延迟、零报错）。
pub fn build_local_summary(
    hero_name: &str,
    hero_win_rate: f64,
    core_builds: &[Vec<String>],
    ranked: &[CandidateScore],
) -> Option<LocalFallbackSummary> {
    let best = ranked.first()?;
    if ranked
        .iter()
        .all(|candidate| candidate.augment_id.starts_with("shard:"))
    {
        return Some(LocalFallbackSummary {
            pick: String::new(),
            should_reroll: false,
            headline: "属性碎片三选一 · 暂无胜率样本".to_string(),
            detail: "请结合英雄属性与卡面效果选择".to_string(),
        });
    }
    let with_samples: Vec<&CandidateScore> =
        ranked.iter().filter(|item| item.all_games > 0).collect();
    let all_traps = !with_samples.is_empty()
        && with_samples
            .iter()
            .all(|item| item.tags.contains(&Tag::TrapWarning));

    let base_wr = if hero_win_rate > 0.0 {
        hero_win_rate
    } else {
        0.5
    };
    let delta_pct = (best.all_wilson - base_wr) * 100.0;
    let delta_text = if delta_pct >= 0.05 {
        format!("高于{hero_name}均值 +{delta_pct:.1}%")
    } else if delta_pct <= -0.05 {
        format!("低于{hero_name}均值 {delta_pct:.1}%")
    } else {
        format!("持平{hero_name}平均胜率")
    };

    let build_text = core_builds
        .first()
        .filter(|items| !items.is_empty())
        .map(|items| format!("常用三件套：{}", items.iter().take(3).cloned().collect::<Vec<_>>().join(" › ")))
        .unwrap_or_default();

    let headline = if all_traps {
        format!("三张胜率均偏低，建议刷新换一批 · 相对最稳【{}】", best.augment_name)
    } else if best.tags.contains(&Tag::HighEloGem) {
        format!("推荐【{}】· 高分局表现亮眼，{delta_text}", best.augment_name)
    } else if best.all_games == 0 {
        format!("【{}】暂无足够场次，建议结合英雄特性选择", best.augment_name)
    } else {
        format!("推荐【{}】· {delta_text}", best.augment_name)
    };

    let detail = if !build_text.is_empty() {
        build_text
    } else if best.top_games > 0 {
        format!("高分局胜率 {:.1}%", best.top_win_rate * 100.0)
    } else {
        "已按大数据胜率自动排序".to_string()
    };

    Some(LocalFallbackSummary {
        pick: best.augment_name.clone(),
        should_reroll: all_traps,
        headline,
        detail,
    })
}

/// 将对局上下文与 Wilson 排序结果组装为聪明层请求，供 CLI / 悬浮窗复用。
pub fn build_advice_request(
    bundle: &KnowledgeBundle,
    resolved_hero: &ResolvedHero,
    ranked: &[CandidateScore],
    picked: &[String],
    enemies: &[String],
) -> AdviceRequest {
    let picked_augments = picked
        .iter()
        .map(|query| match resolve_augment(bundle, query) {
            Some(resolved) => AdvicePickedAugment {
                name: resolved.name.clone(),
                description: bundle
                    .augments
                    .get(&resolved.id)
                    .map(|item| item.description.clone())
                    .unwrap_or_default(),
            },
            None => AdvicePickedAugment {
                name: query.clone(),
                description: String::new(),
            },
        })
        .collect();

    let advice_candidates = ranked
        .iter()
        .map(|candidate| AdviceCandidate {
            name: candidate.augment_name.clone(),
            rarity: candidate.rarity.clone(),
            description: candidate.description.clone(),
            all_win_rate: candidate.all_win_rate,
            all_games: candidate.all_games,
            all_wilson: candidate.all_wilson,
            top_win_rate: candidate.top_win_rate,
            top_games: candidate.top_games,
            top_wilson: candidate.top_wilson,
            tags: candidate.tags.clone(),
        })
        .collect();

    let enemy_names = enemies
        .iter()
        .map(|enemy| resolve_hero_display(bundle, enemy))
        .collect();

    let hero = bundle.heroes.get(&resolved_hero.id);
    let raw_core_builds = hero
        .map(|item| {
            item.core_builds
                .iter()
                .take(3)
                .map(|build| build.items.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let core_builds = localize_core_builds(&raw_core_builds, &bundle.items);
    let hero_win_rate = hero.map(|item| item.win_rate).unwrap_or(0.0);

    AdviceRequest {
        hero: AdviceHero {
            name: resolved_hero.name.clone(),
            title: resolved_hero.title.clone(),
            win_rate: hero_win_rate,
            core_builds,
        },
        picked: picked_augments,
        candidates: advice_candidates,
        enemies: enemy_names,
    }
}

/// 将英雄名称、别名或英雄 ID 转为知识库中的显示名称。
pub fn resolve_hero_display(bundle: &KnowledgeBundle, query: &str) -> String {
    if let Some(resolved) = resolve_hero(bundle, query) {
        return resolved.name;
    }
    bundle
        .heroes
        .get(query)
        .map(|hero| hero.name.clone())
        .unwrap_or_else(|| query.to_string())
}
