use crate::data::KnowledgeBundle;
use crate::llm::{
    localize_core_builds, AdviceCandidate, AdviceHero, AdvicePickedAugment, AdviceRequest,
};
use crate::ranker::{resolve_augment, resolve_hero, CandidateScore, ResolvedHero};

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
