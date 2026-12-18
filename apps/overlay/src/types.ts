export type Protocol =
  | "openai_chat"
  | "openai_responses"
  | "anthropic"
  | "gemini"
  | "ollama";

export type ReasoningEffort = "none" | "low" | "medium" | "high";

export type TagKey = "high_elo_gem" | "low_sample" | "trap_warning";

export type HudMode = "dock" | "hud" | "drawer";

export type ProjectTheme = "eclipse" | "ember" | "frost";

export interface FastItemView {
  id: string;
  name: string;
  icon_path: string;
}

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
}

export interface FastHeroView {
  id: string;
  name: string;
  title: string;
  win_rate: number;
  icon_path: string;
  core_builds: string[][];
  core_build_items: FastItemView[];
}

export interface OcrSlotView {
  slot: number;
  raw_text: string;
  ocr_confidence: number;
  matched_id: string | null;
  matched_name: string | null;
  match_score: number | null;
}

export interface FastLayerPayload {
  analysis_id: number;
  origin: "live" | "replay" | string;
  source_label: string;
  elapsed_ms: number;
  image_width: number;
  image_height: number;
  hero: FastHeroView;
  ocr_slots: OcrSlotView[];
  ranked: CandidateScore[];
  enemies: string[];
  picked: string[];
  layout_source: string;
  notice: string | null;
}

export interface AdviceResponse {
  pick: string;
  should_reroll: boolean;
  synergy: string;
  counter_note: string;
  build_shift: string;
  confidence: string;
}

export interface SmartLayerPayload {
  analysis_id: number;
  status: "ok" | "skipped" | "error" | string;
  message: string;
  profile: string | null;
  protocol: string | null;
  elapsed_ms: number;
  advice: AdviceResponse | null;
  raw_json: string | null;
}

export interface AnalysisErrorPayload {
  analysis_id: number;
  message: string;
}

export interface OverlayStatePayload {
  click_through: boolean;
  visible: boolean;
  hud_mode: HudMode | string;
}

export interface AppNoticePayload {
  message: string;
}

export interface HotkeyConfig {
  trigger_analyze: string;
  toggle_click_through: string;
  toggle_visibility: string;
}

export interface StatusView {
  bundle_ready: boolean;
  bundle_error: string | null;
  bundle_path: string;
  patch: string | null;
  seq: number | null;
  snapshot_at: string | null;
  hero_count: number;
  augment_count: number;
  described_augment_count: number;
  ocr_ready: boolean;
  ocr_issues: string[];
  ocr_model_path: string;
  ocr_dict_path: string;
  ocr_model_bytes: number;
  ocr_dict_lines: number;
  portable_root: string;
  dev_fallback: boolean;
  config_path: string | null;
  config_source: string;
  config_save_path: string;
  fixtures_dir: string;
  fixtures_available: boolean;
}

export interface ModeView {
  mode: "live" | "replay" | string;
  replay_preset: string;
  replay_image: string;
  replay_match_json: string;
}

export interface Bootstrap {
  portable_root: string;
  dev_fallback: boolean;
  fixtures_available: boolean;
  fixtures_dir: string;
  mode: ModeView;
  click_through: boolean;
  hud_mode: HudMode | string;
  hotkeys: HotkeyConfig;
  status: StatusView;
}

export interface ModeRequest {
  mode: "live" | "replay";
  replay_preset?: string;
  replay_image?: string;
  replay_match_json?: string;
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
  active_profile: string;
  timeout_ms: number;
  profiles: ProfileView[];
  templates: ProfileTemplate[];
  hotkeys: HotkeyConfig;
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
  active_profile: string;
  timeout_ms: number;
  profiles: ProfileInput[];
  hotkeys: HotkeyConfig;
}

export interface TestConnectionResult {
  ok: boolean;
  message: string;
  profile: string;
  protocol: string;
  elapsed_ms: number;
}

export interface OcrEnsureResult {
  status: StatusView;
  downloaded: string[];
  skipped: string[];
  messages: string[];
}

export interface NormRect {
  dx: number;
  dy: number;
  w: number;
  h: number;
}

export interface LayoutConfig {
  slots: NormRect[];
}

export interface PixelBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface CalibrationFrameInfo {
  image_data_url: string;
  width: number;
  height: number;
  source: string;
}

export interface CalibrationView {
  frame: CalibrationFrameInfo | null;
  layout: LayoutConfig;
  default_layout: LayoutConfig;
  layout_path: string | null;
  layout_exists: boolean;
}

export interface LoadCalibrationRequest {
  preset?: string;
  image_path?: string;
}

export interface CalibrationOcrResult {
  elapsed_ms: number;
  layout: LayoutConfig;
  slots: OcrSlotView[];
}

export interface SaveLayoutResult {
  path: string;
  width: number;
  height: number;
  layout: LayoutConfig;
}
