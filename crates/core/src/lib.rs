pub mod advice;
pub mod champ_select;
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
pub use champ_select::{
    score_champ_select_from_bundle, score_champ_select_from_tencent, AugmentPreviewScore,
    ChampSelectScore, HeroPickScore, AUGMENT_PREVIEW_TOP_N, BENCH_TOP_N,
};
pub use data::{
    fetch_bundle, fetch_latest_meta, load_bundle, normalize_cdragon_asset_path,
    rank_aramhex_core_builds, sync_and_save, AugmentInfo, AugmentStat, BundleMeta, CoreBuild,
    DataError, HeroInfo, HeroItemStat, KnowledgeBundle, RemotePatchMeta, SyncSource,
    DEFAULT_CACHE_PATH, DEFAULT_CDRAGON_BASE, ITEM_LOW_SAMPLE_GAMES, ITEM_RANKING_VERSION,
};
pub use data::tencent_hex::{
    augment_rarity_name, current_tencent_hex_fetched_at, equip_perf_cache_key,
    fetch_hex_station_hero_augment_performance, fetch_hex_station_hero_equip_perf,
    fetch_hex_station_hero_rank, fetch_hex_station_hero_shoes_core,
    filter_equip_entries_by_completed_ids, filter_equip_entries_by_predicate,
    load_tencent_hex_cache, normalize_patch_version, parse_hex_station_hero_augment_performance,
    parse_hex_station_hero_equip_perf, parse_hex_station_hero_rank,
    parse_hex_station_hero_shoes_core, refresh_tencent_hex_hero_cache,
    refresh_tencent_hex_hero_ranks_cache, save_tencent_hex_cache_atomic, TencentHexAugmentPerf,
    TencentHexCache, TencentHexCoreTriple, TencentHexEquipPerf, TencentHexHeroAugmentPerf,
    TencentHexHeroEquipPerf, TencentHexHeroRank, TencentHexHeroRanks, TencentHexHeroShoesCore,
    TencentHexShoe, TENCENT_HEX_API_BASE, TENCENT_HEX_CACHE_FILE,
    TENCENT_HEX_CACHE_SCHEMA_VERSION,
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
