export type Protocol =
  | "openai_chat"
  | "openai_responses"
  | "anthropic"
  | "gemini"
  | "ollama";

export type ReasoningEffort =
  | "none"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max";

export type TagKey = "high_elo_gem" | "low_sample" | "trap_warning";

export type ProjectTheme = "eclipse" | "pyre" | "frost";

export interface CandidateScore {
  query: string;
  augment_id: string;
  augment_name: string;
  rarity: string;
  description: string;
  icon_path: string;
  match_score: number;
  all_games: number;
  all_wins: number;
  all_win_rate: number;
  all_wilson: number;
  top_games: number;
  top_wins: number;
  top_win_rate: number;
  top_wilson: number;
  tags: TagKey[];
  official_tier?: string | null;
  lift?: number | null;
}

export interface FastHeroView {
  id: string;
  name: string;
  title: string;
  win_rate: number;
}

export interface OcrSlotView {
  slot: number;
  raw_text: string;
  ocr_confidence: number;
  matched_id: string | null;
  matched_name: string | null;
  match_score: number | null;
}

export interface LocalFallbackSummary {
  pick: string;
  should_reroll: boolean;
  headline: string;
  detail: string;
}

export interface FastLayerPayload {
  analysis_id: number;
  preview: boolean;
  hud_scale: number;
  elapsed_ms: number;
  hero: FastHeroView;
  ocr_slots: OcrSlotView[];
  ranked: CandidateScore[];
  enemies: string[];
  picked: string[];
  local_summary: LocalFallbackSummary | null;
  source_label?: string | null;
  band_label?: string | null;
  data_date?: string | null;
}

export interface AdviceResponse {
  pick: string;
  should_reroll: boolean;
  synergy: string;
  counter_note: string;
  confidence: string;
}

export interface SmartLayerPayload {
  analysis_id: number;
  status: "ok" | "fallback" | string;
  message: string;
  profile: string | null;
  protocol: string | null;
  elapsed_ms: number;
  advice: AdviceResponse | null;
}

export interface WatcherStatusPayload {
  state: "idle" | "active" | "sleep" | "paused" | "syncing" | string;
  label: string;
  auto_detect: boolean;
}

export interface HudThemePayload {
  theme: ProjectTheme | string;
}

export interface AppNoticePayload {
  message: string;
}

export type ItemDataSource = "aramhex" | "tencent";
export type ItemHudMode = "full" | "compact";

export interface ItemHudCoreRow {
  rank: number;
  items: string[];
  win_rate: number;
  games: number | null;
  pick_rate: number | null;
  low_sample: boolean;
  low_share: boolean;
}

export interface ItemHudTopItem {
  rank: number;
  item_id: string;
  name: string;
  win_rate: number;
  games: number | null;
  pick_rate: number | null;
  low_sample: boolean;
  low_share: boolean;
}

export interface ItemHudPayload {
  hero_name: string;
  source: ItemDataSource;
  source_label: string;
  band_label: string;
  data_date: string;
  mode: ItemHudMode;
  tag: string;
  syncing: boolean;
  unavailable: boolean;
  cores: ItemHudCoreRow[];
  top10: ItemHudTopItem[];
}

export interface ItemComparisonView {
  hero_name: string | null;
  aramhex: ItemHudPayload | null;
  tencent: ItemHudPayload | null;
}

export interface ChampSelectHeroView {
  champion_id: string;
  name: string;
  tier: string;
  rank: number;
  win_rate: number;
  games: number;
  win_rate_delta: number;
  is_current: boolean;
}

export interface ChampSelectAugmentView {
  augment_id: string;
  name: string;
  rarity: string;
  win_rate: number;
  win_rate_delta: number;
  games: number;
  tier: string;
  lift: number;
}

export interface ChampSelectHudPayload {
  source: ItemDataSource;
  source_label: string;
  band_label: string;
  data_date: string;
  syncing: boolean;
  unavailable: boolean;
  preview: boolean;
  current: ChampSelectHeroView | null;
  bench: ChampSelectHeroView[];
  augment_previews: ChampSelectAugmentView[];
}

export interface StatusView {
  bundle_ready: boolean;
  bundle_error: string | null;
  patch: string | null;
  seq: number | null;
  snapshot_at: string | null;
  hero_count: number;
  augment_count: number;
  ocr_ready: boolean;
  det_ready: boolean;
  tencent_ready: boolean;
  tencent_date: string | null;
  tencent_hero_count: number;
  tencent_error: string | null;
  portable_root: string;
  config_source: string;
  watcher: WatcherStatusPayload;
}

export interface Bootstrap {
  portable_root: string;
  auto_detect: boolean;
  hud_theme: string;
  status: StatusView;
}

export interface SyncCheckResult {
  updated: boolean;
  patch: string;
  seq: number;
  message: string;
  status: StatusView;
}

export interface ProfileView {
  name: string;
  protocol: Protocol;
  base_url: string;
  api_key_masked: string;
  has_api_key: boolean;
  model: string;
  max_tokens: number;
  reasoning_effort: ReasoningEffort | null;
  timeout_ms: number | null;
}

export interface ProfileTemplate {
  suggested_name: string;
  protocol: Protocol;
  base_url: string;
  model: string;
  max_tokens: number;
  reasoning_effort: ReasoningEffort | null;
}

export interface SettingsView {
  config_path: string | null;
  config_source: string;
  save_path: string;
  enabled: boolean;
  auto_detect: boolean;
  active_profile: string;
  timeout_ms: number;
  profiles: ProfileView[];
  templates: ProfileTemplate[];
  item_source: ItemDataSource;
  item_hud_mode: ItemHudMode;
  item_hud_enabled: boolean;
  item_hud_always_show: boolean;
  card_hud_enabled: boolean;
  card_source: ItemDataSource;
  champ_select_hud_enabled: boolean;
  champ_select_source: ItemDataSource;
}

export interface ProfileInput {
  name: string;
  protocol: Protocol;
  base_url: string;
  api_key: string | null;
  clear_api_key: boolean;
  model: string;
  max_tokens: number;
  reasoning_effort: ReasoningEffort | null;
  timeout_ms: number | null;
}

export interface SaveSettingsRequest {
  enabled: boolean;
  auto_detect: boolean;
  active_profile: string;
  timeout_ms: number;
  profiles: ProfileInput[];
}

export interface TestConnectionResult {
  ok: boolean;
  message: string;
  profile: string;
  protocol: string;
  elapsed_ms: number;
}

export interface ListModelsRequest {
  profile_name: string | null;
  protocol: Protocol;
  base_url: string;
  api_key: string | null;
}
