pub mod advice;
pub mod data;
pub mod llm;
pub mod ranker;

#[cfg(test)]
mod test_support;

pub use data::tencent::{
    fetch_tencent_cache, fetch_tencent_hero, load_tencent_cache, parse_tencent_hero_response,
    resolve_tencent_item_name, save_tencent_cache_atomic, TencentCoreRoute, TencentHeroItems,
    TencentItemCache, TencentItemStat, TENCENT_CACHE_FILE, TENCENT_CACHE_SCHEMA_VERSION,
    TENCENT_CORE_TOP_N, TENCENT_FETCH_CONCURRENCY, TENCENT_HERO_RANK_URL,
    TENCENT_ITEM_NAME_FALLBACKS, TENCENT_ITEM_TOP_N, TENCENT_REFERER, TENCENT_SHOWRATE_LOW_TAG_BP,
    TENCENT_SHOWRATE_MIN_BP, TENCENT_TIMEOUT,
};
pub use data::{
    fetch_bundle, fetch_latest_meta, load_bundle, normalize_cdragon_asset_path,
    rank_aramhex_core_builds, sync_and_save, AugmentInfo, AugmentStat, BundleMeta, CoreBuild,
    DataError, HeroInfo, HeroItemStat, KnowledgeBundle, RemotePatchMeta, SyncSource,
    DEFAULT_CACHE_PATH, DEFAULT_CDRAGON_BASE, ITEM_LOW_SAMPLE_GAMES, ITEM_RANKING_VERSION,
};
pub use advice::{
    build_advice_request, build_local_summary, resolve_hero_display, LocalFallbackSummary,
};
pub use llm::{
    build_prompt, parse_advice_json, AdviceCandidate, AdviceHero, AdvicePickedAugment,
    AdviceRequest, AdviceResponse, AppConfig, ConfigError, ItemDataSource, ItemHudMode,
    LlmAdvisor, LlmClient, LlmConfig, LlmError, LlmProfile, Protocol, ReasoningEffort,
    ResolvedLlmProfile,
};
pub use ranker::{
    name_similarity, normalize_name, rank_candidates, resolve_augment, resolve_hero,
    wilson_95, wilson_lower_bound, CandidateScore, RankerError, ResolvedAugment, ResolvedHero,
    Tag,
};
