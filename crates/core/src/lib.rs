pub mod advice;
pub mod data;
pub mod llm;
pub mod ranker;
pub mod shards;

#[cfg(test)]
mod test_support;

pub use data::{
    fetch_bundle, fetch_latest_meta, load_bundle, normalize_cdragon_asset_path, sync_and_save,
    AugmentInfo, AugmentStat, BundleMeta, CoreBuild, DataError, HeroInfo, KnowledgeBundle,
    RemotePatchMeta, SyncSource, DEFAULT_CACHE_PATH, DEFAULT_CDRAGON_BASE,
};
pub use advice::{
    build_advice_request, build_local_summary, resolve_hero_display, LocalFallbackSummary,
};
pub use llm::{
    build_prompt, localize_core_builds, parse_advice_json, AdviceCandidate, AdviceHero,
    AdvicePickedAugment, AdviceRequest, AdviceResponse, AppConfig, ConfigError, HotkeyConfig,
    LlmAdvisor, LlmClient, LlmConfig, LlmError, LlmProfile, Protocol, ReasoningEffort,
    ResolvedLlmProfile,
};
pub use ranker::{
    name_similarity, normalize_name, rank_candidates, resolve_augment, resolve_hero,
    wilson_95, wilson_lower_bound, CandidateScore, RankerError, ResolvedAugment, ResolvedHero,
    Tag,
};
pub use shards::{
    resolve_stat_shard, ResolvedStatShard, StatShardInfo, STAT_SHARDS, STAT_SHARD_RARITY,
};
