import { listen } from "@tauri-apps/api/event";
import { api, eventNames } from "./api";
import {
  applyTheme,
  esc,
  formatNumber,
  loadSavedTheme,
  pct,
  requireElement,
} from "./dom";
import { secondaryMetric } from "./item_hud";
import type {
  AppNoticePayload,
  Bootstrap,
  ItemComparisonView,
  ItemDataSource,
  ItemHudCoreRow,
  ItemHudMode,
  ItemHudPayload,
  ItemHudTopItem,
  ProfileView,
  ProjectTheme,
  Protocol,
  ReasoningEffort,
  SaveSettingsRequest,
  SettingsView,
  StatusView,
  WatcherStatusPayload,
} from "./types";

interface DraftProfile {
  name: string;
  protocol: Protocol;
  base_url: string;
  api_key_input: string;
  clear_api_key: boolean;
  api_key_masked: string;
  has_api_key: boolean;
  model: string;
  max_tokens: number;
  reasoning_effort: ReasoningEffort | "";
  timeout_ms: number | null;
}

interface Draft {
  enabled: boolean;
  auto_detect: boolean;
  active_profile: string;
  timeout_ms: number;
  profiles: DraftProfile[];
}

interface HudSettingsState {
  item_source: ItemDataSource;
  item_hud_mode: ItemHudMode;
  item_hud_enabled: boolean;
  item_hud_always_show: boolean;
  card_hud_enabled: boolean;
  card_source: ItemDataSource;
  champ_select_hud_enabled: boolean;
  champ_select_source: ItemDataSource;
}

type Stage = "overview" | "champ" | "hex" | "build" | "data";
type Selected = "champ" | "hex" | "hex-side" | "build" | "data";
type AugTier = "prism" | "gold" | "silver";
type AugMotif = "loop" | "bulb" | "gauntlet" | "missile" | "flame" | "ice";

function hudStateFromView(view: SettingsView): HudSettingsState {
  return {
    item_source: view.item_source,
    item_hud_mode: view.item_hud_mode,
    item_hud_enabled: view.item_hud_enabled,
    item_hud_always_show: view.item_hud_always_show,
    card_hud_enabled: view.card_hud_enabled,
    card_source: view.card_source,
    champ_select_hud_enabled: view.champ_select_hud_enabled,
    champ_select_source: view.champ_select_source,
  };
}

const PROTO_URL: Record<Protocol, string> = {
  openai_chat: "https://api.openai.com/v1",
  openai_responses: "https://api.openai.com/v1",
  anthropic: "https://api.anthropic.com/v1",
  gemini: "https://generativelanguage.googleapis.com/v1beta",
  ollama: "http://127.0.0.1:11434",
};

const THEMES: Array<{
  id: ProjectTheme;
  label: string;
}> = [
  { id: "eclipse", label: "源计划：净化（薇恩）" },
  { id: "pyre", label: "源计划：林（易）" },
  { id: "frost", label: "源计划：联合（艾希）" },
];

const AI_TEST_IDLE = "关闭 AI 仍可编辑配置和测试连接；未配置时，底栏会自动显示本地胜率推荐。";

const AUG_SVGS: Record<AugMotif, string> = {
  loop: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2"><path d="M18.2 8a4 4 0 0 0-6.2 0L6 16a4 4 0 1 1 0-8l6 8a4 4 0 0 0 6.2 0"/></svg>`,
  bulb: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M9 18h6M10 22h4M12 2a7 7 0 0 0-4 12.7c.6.5 1 1.2 1 2v.3h6v-.3c0-.8.4-1.5 1-2A7 7 0 0 0 12 2z"/></svg>`,
  gauntlet: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 2l8 4v6c0 5-3.5 9-8 10-4.5-1-8-5-8-10V6l8-4z"/><circle cx="12" cy="11" r="2.2" fill="currentColor"/></svg>`,
  missile: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M5 19L19 5M14 5h5v5M5 14l5 5"/></svg>`,
  flame: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 2c2 4 6 6 6 11a6 6 0 1 1-12 0c0-3 2-5 3-7 0 2 2 3 2 3s1-4 1-7z"/></svg>`,
  ice: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 2v20M2 12h20M5 5l14 14M19 5L5 19"/></svg>`,
};

const ITEM_FALLBACK_SVG = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M12 3l7 5-7 13L5 8z"/><path d="M5 8h14"/></svg>`;

interface DemoHero {
  name: string;
  wr: string;
  delta: number;
}

const DEMO_HEROES: DemoHero[] = [
  { name: "拉克丝", wr: "51.8%", delta: 0 },
  { name: "艾希", wr: "+2.4%", delta: 2.4 },
  { name: "安妮", wr: "+1.6%", delta: 1.6 },
  { name: "布隆", wr: "+0.9%", delta: 0.9 },
  { name: "亚索", wr: "+0.4%", delta: 0.4 },
  { name: "盖伦", wr: "-0.2%", delta: -0.2 },
];

interface DemoCard {
  title: string;
  tier: AugTier;
  tag: string;
  wr: string;
  ico: AugMotif;
  hit: boolean;
}

const DEMO_CARDS: DemoCard[] = [
  { title: "无限循环往复", tier: "prism", tag: "S · 首推", wr: "51.0%", ico: "loop", hit: true },
  { title: "尤里卡", tier: "prism", tag: "A", wr: "50.1%", ico: "bulb", hit: false },
  { title: "珠光护手", tier: "gold", tag: "B", wr: "47.2%", ico: "gauntlet", hit: false },
];

interface DemoCombo {
  name: string;
  wr: string;
  hit: boolean;
  icos: Array<[AugTier, AugMotif]>;
  note: string;
}

const DEMO_COMBOS: DemoCombo[] = [
  {
    name: "无限火力流",
    wr: "54.8%",
    hit: true,
    icos: [
      ["prism", "loop"],
      ["prism", "bulb"],
      ["gold", "missile"],
    ],
    note: "自动命中：无限循环往复 + 尤里卡",
  },
  {
    name: "暴击爆发流",
    wr: "52.6%",
    hit: false,
    icos: [
      ["gold", "gauntlet"],
      ["gold", "flame"],
      ["silver", "missile"],
    ],
    note: "缺爆发时优先，大招秒后排",
  },
  {
    name: "风筝消耗流",
    wr: "51.9%",
    hit: false,
    icos: [
      ["prism", "bulb"],
      ["silver", "ice"],
      ["gold", "flame"],
    ],
    note: "短手多时压制力拉满",
  },
];

interface DemoRank {
  tier: AugTier;
  ico: AugMotif;
  name: string;
  wr: string;
  hit: boolean;
}

const DEMO_RANKS: DemoRank[] = [
  { tier: "prism", ico: "loop", name: "无限循环往复", wr: "51.0%", hit: true },
  { tier: "prism", ico: "bulb", name: "尤里卡", wr: "50.1%", hit: true },
  { tier: "gold", ico: "gauntlet", name: "珠光护手", wr: "47.2%", hit: true },
  { tier: "gold", ico: "missile", name: "魔法飞弹", wr: "49.4%", hit: false },
];

interface DemoBuild {
  items: string[];
  wr: string;
}

const DEMO_BUILDS: DemoBuild[] = [
  { items: ["卢登的回声", "影焰", "灭世者的死亡之帽"], wr: "56.2%" },
  { items: ["黯炎火炬", "莫雷洛秘典", "中娅沙漏"], wr: "54.1%" },
  { items: ["卢登的回声", "影焰", "虚空之杖"], wr: "53.4%" },
  { items: ["莫雷洛秘典", "灭世者的死亡之帽", "虚空之杖"], wr: "52.3%" },
  { items: ["黯炎火炬", "兰德里的折磨", "灭世者的死亡之帽"], wr: "51.8%" },
];

const DEMO_HERO_TOKENS = DEMO_HEROES.map((hero) => hero.name);
const DEMO_ITEM_TOKENS = Array.from(new Set(DEMO_BUILDS.flatMap((build) => build.items)));

function isLocalOllamaUrl(url: string): boolean {
  const lower = url.trim().toLowerCase();
  return (
    lower.startsWith("http://127.0.0.1") ||
    lower.startsWith("http://localhost") ||
    lower.startsWith("http://[::1]")
  );
}

function canFetchModelsFor(profile: DraftProfile): boolean {
  const url = profile.base_url.trim();
  if (!url) return false;
  if (profile.protocol === "ollama" && isLocalOllamaUrl(url)) return true;
  return (
    profile.api_key_input.trim() !== "" ||
    (profile.has_api_key && !profile.clear_api_key)
  );
}

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function nowShortDateTime(): string {
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}:${pad(
    now.getMinutes(),
  )}`;
}

function draftFromView(view: SettingsView): Draft {
  const profiles: DraftProfile[] = view.profiles.map((profile: ProfileView) => ({
    name: profile.name,
    protocol: profile.protocol,
    base_url: profile.base_url,
    api_key_input: "",
    clear_api_key: false,
    api_key_masked: profile.api_key_masked,
    has_api_key: profile.has_api_key,
    model: profile.model,
    max_tokens: profile.max_tokens,
    reasoning_effort: profile.reasoning_effort ?? "",
    timeout_ms: profile.timeout_ms,
  }));
  let active = view.active_profile;
  if (profiles.length > 0 && !profiles.some((p) => p.name === active)) {
    active = profiles[0].name;
  }
  return {
    enabled: view.enabled,
    auto_detect: view.auto_detect,
    active_profile: active,
    timeout_ms: view.timeout_ms,
    profiles,
  };
}

function requestFromDraft(draft: Draft): SaveSettingsRequest {
  return {
    enabled: draft.enabled,
    auto_detect: draft.auto_detect,
    active_profile: draft.active_profile,
    timeout_ms: draft.timeout_ms,
    profiles: draft.profiles.map((profile) => ({
      name: profile.name,
      protocol: profile.protocol,
      base_url: profile.base_url,
      api_key:
        profile.api_key_input.trim() === "" ? null : profile.api_key_input.trim(),
      clear_api_key: profile.clear_api_key,
      model: profile.model,
      max_tokens: profile.max_tokens,
      reasoning_effort: profile.reasoning_effort === "" ? null : profile.reasoning_effort,
      timeout_ms: profile.timeout_ms,
    })),
  };
}

function sourceLabel(source: ItemDataSource): string {
  return source === "aramhex" ? "aramhex-data" : "腾讯国服";
}

function augIcon(tier: AugTier, motif: AugMotif, extraClass = ""): string {
  return `<span class="aug-ico ${tier}${extraClass ? ` ${extraClass}` : ""}" aria-hidden="true">${AUG_SVGS[motif]}</span>`;
}

export async function mountControlWindow(root: HTMLElement): Promise<void> {
  document.body.dataset.windowRole = "control";
  let currentTheme = loadSavedTheme();
  applyTheme(currentTheme);

  let boot: Bootstrap;
  let settingsView: SettingsView;
  try {
    [boot, settingsView] = await Promise.all([api.bootstrap(), api.getSettings()]);
    await api.setHudTheme(currentTheme);
  } catch (error) {
    root.innerHTML = `<div class="fatal">启动失败：${esc(messageOf(error))}</div>`;
    return;
  }

  let status: StatusView = boot.status;
  let watcher: WatcherStatusPayload = boot.status.watcher;
  let draft: Draft = draftFromView(settingsView);
  let hudState: HudSettingsState = hudStateFromView(settingsView);
  let saveBusy = false;
  let testBusy = false;
  let syncBusy = false;
  let modelsBusy = false;
  let modelsDropdownOpen = false;
  let showApiKey = false;
  let lastCheckedAt = nowShortDateTime();
  let aiModalOpen = false;
  let compareLoading = false;
  let compareError: string | null = null;
  let compareView: ItemComparisonView | null = null;
  let compareFetched = false;
  let compareReqId = 0;
  let feedbackTimer: number | null = null;
  let lastFocus: HTMLElement | null = null;

  let stage: Stage = "overview";
  let selected: Selected = "hex";
  let sideVisible = true;
  const heroIconUrls = new Map<string, string>();
  const itemIconUrls = new Map<string, string>();
  const requestedHeroTokens = new Set<string>();
  const requestedItemNames = new Set<string>();

  const fetchedModels = new Map<string, string[]>();

  root.innerHTML = `
    <div class="control-stage-scaler" id="control-scaler">
      <div class="win-shell" id="win-shell" data-stage="overview">
        <div class="console-main" id="console-main">
          <header class="topbar" data-tauri-drag-region>
            <div class="tb-left" data-tauri-drag-region>
              <span class="brand" data-tauri-drag-region>HEXHELPER</span>
              <span class="badge num" id="patch-badge" title="当前知识库补丁版本"></span>
              <span class="live" id="watcher-pill" title="">
                <i id="watcher-dot"></i>
                <span id="watcher-text"></span>
              </span>
            </div>
            <nav class="stage-tabs" id="stage-tabs" role="tablist" aria-label="全息舞台切换">
              <button type="button" class="stage-tab active" data-stage="overview" role="tab" aria-selected="true">总览</button>
              <button type="button" class="stage-tab" data-stage="champ" role="tab" aria-selected="false">01 选英雄</button>
              <button type="button" class="stage-tab" data-stage="hex" role="tab" aria-selected="false">02 海克斯</button>
              <button type="button" class="stage-tab" data-stage="build" role="tab" aria-selected="false">03 出装</button>
              <button type="button" class="stage-tab" data-stage="data" role="tab" aria-selected="false">数据来源</button>
            </nav>
            <div class="tb-right">
              <span class="tb-source">当前：<strong class="num" id="tb-src"></strong></span>
              <button type="button" class="tb-btn" id="btn-open-ai">✦ AI 设置</button>
              <div class="sw-wrap" id="master-wrap" data-paused="false" title="开启后只在海克斯大乱斗中生效：识别海克斯选卡并显示海克斯 HUD，打开商店时显示装备 HUD">
                <span>总开关</span>
                <button type="button" role="switch" aria-checked="true" aria-label="启用总开关" class="sw gold" id="sw-auto-detect"></button>
              </div>
              <div class="win-btns">
                <button type="button" class="win-btn" id="btn-win-min" title="最小化" aria-label="最小化">─</button>
                <button type="button" class="win-btn" id="btn-win-max" title="最大化 / 还原" aria-label="最大化或还原">□</button>
                <button type="button" class="win-btn win-btn--close" id="btn-win-close" title="隐藏至系统托盘继续后台守望" aria-label="隐藏至系统托盘">×</button>
              </div>
            </div>
          </header>

          <main class="stage-wrap" aria-label="中央 16:9 全息对局舞台">
            <div class="hx-canvas" id="hx-canvas" data-stage="overview"></div>
          </main>

          <footer class="inspector" id="inspector" aria-label="底部动态属性栏"></footer>
        </div>

        <div class="feedback-slot" aria-live="polite">
          <span class="feedback-chip ellipsis" id="feedback-chip"></span>
        </div>

        <div class="modal-backdrop" id="ai-modal" role="dialog" aria-modal="true" aria-labelledby="ai-modal-title">
          <div class="modal-shell">
            <div class="modal modal-ai">
              <div class="modal-head">
                <div class="modal-title-wrap">
                  <span class="modal-title" id="ai-modal-title">AI 配置</span>
                </div>
                <button type="button" class="modal-close" id="btn-close-ai" aria-label="关闭弹窗" title="关闭 (Esc)">
                  <svg width="12" height="12" viewBox="0 0 12 12"><path d="M2 2L10 10M10 2L2 10" stroke="currentColor" stroke-width="1.35"/></svg>
                </button>
              </div>

              <div class="modal-body">
                <div class="always-row">
                  <span class="always-label">启用 AI 建议</span>
                  <button type="button" role="switch" aria-checked="true" aria-label="启用 AI 建议" class="toggle" id="sw-ai-modal-enabled"></button>
                </div>

                <div class="field">
                  <label for="ai-profile">配置档案 <span id="ai-profile-note">切换后保存即启用当前配置</span></label>
                  <select id="ai-profile" class="select mono"></select>
                </div>

                <div class="form-2col">
                  <div class="field">
                    <label for="ai-protocol">接口协议</label>
                    <select id="ai-protocol" class="select mono">
                      <option value="openai_chat">OpenAI Chat（兼容协议）</option>
                      <option value="openai_responses">OpenAI Responses</option>
                      <option value="anthropic">Anthropic Claude</option>
                      <option value="gemini">Google Gemini</option>
                      <option value="ollama">Ollama（本地 / 云端）</option>
                    </select>
                  </div>
                  <div class="field">
                    <label for="ai-effort">推理强度</label>
                    <select id="ai-effort" class="select mono">
                      <option value="">default</option>
                      <option value="none">none</option>
                      <option value="low">low</option>
                      <option value="medium">medium</option>
                      <option value="high">high</option>
                      <option value="xhigh">xhigh</option>
                      <option value="max">max</option>
                    </select>
                  </div>
                </div>

                <div class="field">
                  <label for="ai-url">接口地址</label>
                  <input id="ai-url" type="text" class="input mono" placeholder="https://api.openai.com/v1" spellcheck="false" />
                </div>

                <div class="field">
                  <label for="ai-key">API 密钥 <span>仅显示掩码，不展示已保存密钥</span></label>
                  <div class="input-row">
                    <input id="ai-key" type="password" class="input mono" value="" autocomplete="off" spellcheck="false" />
                    <button type="button" class="btn xs" id="btn-key-vis" title="仅显示/隐藏本次输入内容">显示</button>
                    <button type="button" class="btn xs" id="btn-key-clear" title="保存后清除已保存密钥">清除</button>
                  </div>
                </div>

                <div class="field">
                  <label for="ai-model">模型 <span>支持拉取后筛选或手动输入</span></label>
                  <div class="model-combo">
                    <div class="input-row">
                      <input id="ai-model" type="text" class="input mono" placeholder="输入或选择模型" autocomplete="off" spellcheck="false" />
                      <button type="button" class="btn xs" id="btn-fetch-models">拉取模型列表</button>
                    </div>
                    <div class="model-dd" id="model-dd" role="listbox" aria-label="模型列表"></div>
                  </div>
                  <div class="fetch-reason" id="fetch-reason"></div>
                </div>

                <div class="test-box" id="test-box" data-tone="idle">${AI_TEST_IDLE}</div>
              </div>

              <div class="modal-foot">
                <span class="panel-footnote">配置仅保存在本机用户目录</span>
                <div class="modal-actions">
                  <button type="button" class="btn" id="btn-test-ai">测试连接</button>
                  <button type="button" class="btn primary" id="btn-save-ai">保存</button>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  `;

  const controlScalerEl = requireElement<HTMLDivElement>("#control-scaler", root);
  const shellEl = requireElement<HTMLDivElement>("#win-shell", root);
  const mainEl = requireElement<HTMLDivElement>("#console-main", root);
  const winMinBtn = requireElement<HTMLButtonElement>("#btn-win-min", root);
  const winMaxBtn = requireElement<HTMLButtonElement>("#btn-win-max", root);
  const winCloseBtn = requireElement<HTMLButtonElement>("#btn-win-close", root);
  const patchBadgeEl = requireElement<HTMLSpanElement>("#patch-badge", root);
  const watcherPillEl = requireElement<HTMLSpanElement>("#watcher-pill", root);
  const watcherDotEl = requireElement<HTMLElement>("#watcher-dot", root);
  const watcherTextEl = requireElement<HTMLSpanElement>("#watcher-text", root);
  const tbSrcEl = requireElement<HTMLElement>("#tb-src", root);
  const masterWrapEl = requireElement<HTMLDivElement>("#master-wrap", root);
  const swAutoDetect = requireElement<HTMLButtonElement>("#sw-auto-detect", root);
  const stageTabsEl = requireElement<HTMLElement>("#stage-tabs", root);
  const canvasEl = requireElement<HTMLDivElement>("#hx-canvas", root);
  const inspectorEl = requireElement<HTMLElement>("#inspector", root);
  const feedbackChipEl = requireElement<HTMLSpanElement>("#feedback-chip", root);
  const openAiBtn = requireElement<HTMLButtonElement>("#btn-open-ai", root);
  const aiModalEl = requireElement<HTMLDivElement>("#ai-modal", root);
  const swAiModalEnabled = requireElement<HTMLButtonElement>("#sw-ai-modal-enabled", root);
  const closeAiBtn = requireElement<HTMLButtonElement>("#btn-close-ai", root);
  const aiProfileEl = requireElement<HTMLSelectElement>("#ai-profile", root);
  const aiProfileNoteEl = requireElement<HTMLSpanElement>("#ai-profile-note", root);
  const aiProtocolEl = requireElement<HTMLSelectElement>("#ai-protocol", root);
  const aiEffortEl = requireElement<HTMLSelectElement>("#ai-effort", root);
  const aiUrlEl = requireElement<HTMLInputElement>("#ai-url", root);
  const aiKeyEl = requireElement<HTMLInputElement>("#ai-key", root);
  const keyVisBtn = requireElement<HTMLButtonElement>("#btn-key-vis", root);
  const keyClearBtn = requireElement<HTMLButtonElement>("#btn-key-clear", root);
  const aiModelEl = requireElement<HTMLInputElement>("#ai-model", root);
  const fetchModelsBtn = requireElement<HTMLButtonElement>("#btn-fetch-models", root);
  const modelDdEl = requireElement<HTMLDivElement>("#model-dd", root);
  const fetchReasonEl = requireElement<HTMLDivElement>("#fetch-reason", root);
  const testBoxEl = requireElement<HTMLDivElement>("#test-box", root);
  const testAiBtn = requireElement<HTMLButtonElement>("#btn-test-ai", root);
  const saveAiBtn = requireElement<HTMLButtonElement>("#btn-save-ai", root);

  function fitControlScale(): void {
    const baseWidth = controlScalerEl.offsetWidth;
    const baseHeight = controlScalerEl.offsetHeight;
    if (baseWidth <= 0 || baseHeight <= 0) return;
    const scale = Math.min(window.innerWidth / baseWidth, window.innerHeight / baseHeight);
    controlScalerEl.style.transform = Math.abs(scale - 1) < 0.001 ? "none" : `scale(${scale})`;
  }
  fitControlScale();
  window.addEventListener("resize", fitControlScale);

  function activeProfileIndex(): number {
    if (draft.profiles.length === 0) return -1;
    const idx = draft.profiles.findIndex((p) => p.name === draft.active_profile);
    return idx >= 0 ? idx : 0;
  }

  function currentProfile(): DraftProfile | null {
    const idx = activeProfileIndex();
    return idx >= 0 ? draft.profiles[idx] : null;
  }

  function unifiedSource(): ItemDataSource | null {
    return hudState.item_source === hudState.card_source &&
      hudState.item_source === hudState.champ_select_source
      ? hudState.item_source
      : null;
  }

  function heroTokensOf(name: string): string[] {
    const trimmed = name.trim();
    if (!trimmed) return [];
    const parts = trimmed
      .split("·")
      .map((part) => part.trim())
      .filter(Boolean);
    return parts.length > 1 ? [trimmed, parts[parts.length - 1]] : [trimmed];
  }

  function heroIconUrl(name: string): string | undefined {
    const direct = heroIconUrls.get(name);
    if (direct) return direct;
    for (const token of heroTokensOf(name)) {
      const url = heroIconUrls.get(token);
      if (url) return url;
    }
    return undefined;
  }

  function heroAvatar(name: string, extraClass = ""): string {
    const url = heroIconUrl(name);
    const cls = `hero-ava${extraClass ? ` ${extraClass}` : ""}`;
    if (url) {
      return `<img class="${cls}" src="${esc(url)}" alt="" />`;
    }
    return `<span class="${cls} hero-ava--fallback" aria-hidden="true">${esc(name.slice(0, 1))}</span>`;
  }

  function itemIcon(name: string, extraClass = ""): string {
    const url = itemIconUrls.get(name);
    const cls = `item-ico${extraClass ? ` ${extraClass}` : ""}`;
    if (url) {
      return `<img class="${cls}" src="${esc(url)}" alt="" />`;
    }
    return `<span class="${cls} item-ico--fallback" title="${esc(name)}" aria-hidden="true">${ITEM_FALLBACK_SVG}</span>`;
  }

  async function ensureIcons(heroTokens: string[], itemTokens: string[]): Promise<void> {
    const freshHeroes = Array.from(new Set(heroTokens.map((t) => t.trim()).filter(Boolean))).filter(
      (token) => !requestedHeroTokens.has(token),
    );
    const freshItems = Array.from(new Set(itemTokens.map((t) => t.trim()).filter(Boolean))).filter(
      (name) => !requestedItemNames.has(name),
    );
    if (freshHeroes.length === 0 && freshItems.length === 0) return;
    freshHeroes.forEach((token) => requestedHeroTokens.add(token));
    freshItems.forEach((name) => requestedItemNames.add(name));
    const [heroes, items] = await Promise.all([
      freshHeroes.length > 0
        ? api.resolveHeroIcons(freshHeroes).catch(() => ({}) as Record<string, string>)
        : Promise.resolve({} as Record<string, string>),
      freshItems.length > 0
        ? api.resolveItemIcons(freshItems).catch(() => ({}) as Record<string, string>)
        : Promise.resolve({} as Record<string, string>),
    ]);
    let changed = false;
    for (const [token, url] of Object.entries(heroes)) {
      if (url && heroIconUrls.get(token) !== url) {
        heroIconUrls.set(token, url);
        changed = true;
      }
    }
    for (const [name, url] of Object.entries(items)) {
      if (url && itemIconUrls.get(name) !== url) {
        itemIconUrls.set(name, url);
        changed = true;
      }
    }
    if (changed) renderCanvas();
  }

  function showFeedback(
    text: string,
    tone: "info" | "ok" | "warn" | "err" = "info",
    title = text,
  ): void {
    feedbackChipEl.textContent = text;
    feedbackChipEl.title = title;
    feedbackChipEl.dataset.tone = tone;
    feedbackChipEl.classList.add("show");
    if (feedbackTimer !== null) window.clearTimeout(feedbackTimer);
    feedbackTimer = window.setTimeout(
      () => {
        feedbackChipEl.classList.remove("show");
        feedbackTimer = null;
      },
      tone === "warn" || tone === "err" ? 3600 : 2600,
    );
  }

  function setTestBox(text: string, tone: "idle" | "ok" | "err" = "idle"): void {
    testBoxEl.textContent = text;
    testBoxEl.dataset.tone = tone;
  }

  function notify(message: string, tone: "info" | "ok" | "warn" | "err" = "info"): void {
    if (aiModalOpen) {
      setTestBox(message, tone === "err" || tone === "warn" ? "err" : tone === "ok" ? "ok" : "idle");
      return;
    }
    showFeedback(message, tone);
  }

  function renderStageTabs(): void {
    stageTabsEl.querySelectorAll<HTMLButtonElement>("[data-stage]").forEach((btn) => {
      const active = btn.dataset.stage === stage;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-selected", String(active));
    });
    shellEl.dataset.stage = stage;
  }

  function renderMasterAndStatus(): void {
    patchBadgeEl.textContent = status.patch ? `v${status.patch}` : "同步中";

    swAutoDetect.setAttribute("aria-checked", String(draft.auto_detect));
    masterWrapEl.dataset.paused = String(!draft.auto_detect);
    shellEl.classList.toggle("is-paused", !draft.auto_detect);

    const paused = !draft.auto_detect || watcher.state === "paused";
    if (paused) {
      watcherPillEl.dataset.kind = "paused";
      watcherDotEl.className = "dim";
      watcherTextEl.textContent = "已暂停";
      watcherPillEl.title = "已暂停，可在右上角重新开启";
    } else {
      watcherPillEl.dataset.kind = watcher.state;
      watcherDotEl.className = "";
      watcherTextEl.textContent = "运行中 · 等待对局";
      watcherPillEl.title = watcher.label || "运行中 · 等待对局";
    }
  }

  function renderHudControls(): void {
    const unified = unifiedSource();
    tbSrcEl.textContent = unified ? sourceLabel(unified) : "混合";
    tbSrcEl.title = unified
      ? `三套 HUD 当前统一使用 ${sourceLabel(unified)}`
      : "三套 HUD 数据源不一致，可在「数据来源」Tab 统一";
  }

  function renderGhostCards(large = false): string {
    return DEMO_CARDS.map(
      (card) => `
        <div class="ghost-card${large ? "" : ""}${card.hit ? " lit" : ""}">
          ${augIcon(card.tier, card.ico, "lg")}
          <strong>${esc(card.title)}</strong>
          <small>${esc(card.tag)} · ${esc(card.wr)}</small>
        </div>`,
    ).join("");
  }

  function renderHeroBenchRows(): string {
    return DEMO_HEROES.slice(1)
      .map(
        (hero) => `
          <div class="mini-row">
            <span class="left">${heroAvatar(hero.name)}${esc(hero.name)}</span>
            <strong class="${hero.delta >= 0 ? "pos" : "neg"}">${esc(hero.wr)}</strong>
          </div>`,
      )
      .join("");
  }

  function renderItemStrip(items: string[], extraClass = ""): string {
    return items
      .map((name, index) =>
        index === 0
          ? itemIcon(name, extraClass)
          : `<span class="ico-arrow">›</span>${itemIcon(name, extraClass)}`,
      )
      .join("");
  }

  function renderOverviewCanvas(): string {
    const current = DEMO_HEROES[0];
    const core = DEMO_BUILDS[0];
    const sel = (key: Selected) => (selected === key ? " selected" : "");
    return `
      <div class="hud-node ov-champ${sel("champ")}" data-sel="champ" role="button" tabindex="0">
        <div class="hn-tag"><span>01 英雄推荐</span><em>穿透只读</em></div>
        <div class="mini-row hi">
          <span class="left">${heroAvatar(current.name, "lg")}<strong>${esc(current.name)}</strong></span>
          <strong>${esc(current.wr)}</strong>
        </div>
        <div class="mini-sep">备选池 Top 5</div>
        ${renderHeroBenchRows()}
      </div>

      <div class="hud-node ov-hex${sel("hex")}" data-sel="hex" role="button" tabindex="0">
        <div class="hn-tag">
          <span>02 海克斯推荐<span class="pen-badge">穿透只读</span></span>
          <em>自动识别</em>
        </div>
        <div class="hex-cols">
          ${DEMO_CARDS.map(
            (card, index) => `
              <div class="hex-col${index === 0 ? " best" : ""}">
                <span class="hex-col-l">${augIcon(card.tier, card.ico, "sm")}<span>${index === 0 ? "S" : index === 1 ? "A" : "B"}</span></span>
                <strong>${esc(card.wr)}</strong>
              </div>`,
          ).join("")}
        </div>
        <div class="hex-ai">AI 首推 · 无限循环往复（高频消耗拉扯最稳）</div>
      </div>

      <button type="button" class="ov-side-pill" data-jump="hex">✦ 选卡时左侧附带「套路 & 排行」图标侧栏（穿透只读）↗</button>

      <div class="ghost-cards">${renderGhostCards()}</div>

      <div class="hud-node ov-item${sel("build")}" data-sel="build" role="button" tabindex="0">
        <div class="hn-tag"><span>03 出装推荐</span><em>穿透只读</em></div>
        <div class="mini-sep">核心三件套</div>
        <div class="mini-row hi ov-core-row">
          <span class="ico-strip">${renderItemStrip(core.items, "sm")}</span>
          <strong>56%</strong>
        </div>
        <div class="mini-sep">备选方案（5 套）</div>
        ${DEMO_BUILDS.slice(1, 4)
          .map(
            (build) => `
              <div class="mini-row">
                <span class="ico-strip">${build.items.map((name) => itemIcon(name, "sm")).join("")}</span>
                <strong>${esc(build.wr)}</strong>
              </div>`,
          )
          .join("")}
      </div>

      <div class="canvas-hint">总览 · 局内悬浮窗均为穿透只读（不可点击）· 主控台点击任一节点可切换底部属性栏</div>`;
  }

  function renderChampCanvas(): string {
    const current = DEMO_HEROES[0];
    return `
      <div class="hud-node cs-panel${selected === "champ" ? " selected" : ""}" data-sel="champ" role="button" tabindex="0">
        <div class="hn-tag">
          <span>01 英雄推荐<span class="pen-badge">穿透只读</span></span>
          <em>自动展示</em>
        </div>
        <div class="mini-row hi cs-current-row">
          <span class="left">
            ${heroAvatar(current.name, "lg")}
            <span><strong>${esc(current.name)}</strong><br /><small>当前英雄 · #11</small></span>
          </span>
          <strong class="cs-current-wr">${esc(current.wr)}</strong>
        </div>
        <div class="mini-sep">Top 3 强化符文预告</div>
        ${DEMO_CARDS.map(
          (card) => `
            <div class="mini-row">
              <span class="left">${augIcon(card.tier, card.ico, "sm")}${esc(card.title)}</span>
              <strong>${esc(card.wr)}</strong>
            </div>`,
        ).join("")}
        <div class="mini-sep">备选池 Top 5（胜率差）</div>
        ${renderHeroBenchRows()}
      </div>

      <div class="cs-mock">
        <div class="mock-label">客户端备选池示意（英雄头像由本地缓存解析，无缓存时自动字形占位）</div>
        <div class="cs-bench">
          ${DEMO_HEROES.slice(0, 5)
            .map(
              (hero, index) => `
                <div class="cs-bench-item${index === 0 ? " hi" : ""}">
                  ${heroAvatar(hero.name, "lg")}
                  <span>${esc(hero.name)}</span>
                </div>`,
            )
            .join("")}
        </div>
        <div class="mock-label">队伍选人界面示意</div>
        <div class="cs-heroes">${Array.from({ length: 21 }, (_, index) => `<i${index === 3 ? ' class="lit"' : ""}></i>`).join("")}</div>
      </div>

      <div class="canvas-hint">01 选英雄 · 选人阶段贴靠客户端左侧 · 纯展示穿透只读</div>`;
  }

  function renderHexCanvas(): string {
    const side = sideVisible
      ? `
        <div class="hud-node hx-side${selected === "hex-side" ? " selected" : ""}" data-sel="hex-side" role="button" tabindex="0">
          <div class="hn-tag">
            <span>套路 & 排行<span class="pen-badge">穿透只读</span></span>
            <em>${selected === "hex-side" ? "● 已选中" : "自动高亮"}</em>
          </div>
          <div class="hx-side-caption">同屏侧栏 · 第一期示意预览（零点击联动）</div>
          <div class="side-sec-head"><span>英雄海克斯套路</span><em>自动匹配当前卡</em></div>
          ${DEMO_COMBOS.map(
            (combo) => `
              <div class="combo-card${combo.hit ? " hit" : ""}">
                <div class="cc-head">
                  <span>${esc(combo.name)}${combo.hit ? '<span class="hit-tag">命中2</span>' : ""}</span>
                  <strong>${esc(combo.wr)}</strong>
                </div>
                <div class="cc-icons">
                  <span class="cc-ico-row">${combo.icos.map(([tier, ico]) => augIcon(tier, ico, "sm")).join('<span class="ico-arrow">+</span>')}</span>
                </div>
                ${combo.hit ? `<div class="cc-note">${esc(combo.note)}</div>` : ""}
              </div>`,
          ).join("")}
          <div class="side-divider"></div>
          <div class="side-sec-head"><span>英雄海克斯排行</span><em>● 当前已出现</em></div>
          ${DEMO_RANKS.map(
            (rank) => `
              <div class="rank-row${rank.hit ? " hit" : ""}">
                ${augIcon(rank.tier, rank.ico, "sm")}
                <span class="rk-name">${rank.hit ? '<i class="rk-dot"></i>' : ""}${esc(rank.name)}</span>
                <span class="rk-wr">${esc(rank.wr)}</span>
              </div>`,
          ).join("")}
        </div>`
      : "";

    return `
      ${side}
      <div class="hud-node hx-top${selected === "hex" ? " selected" : ""}" data-sel="hex" role="button" tabindex="0">
        <div class="hn-tag">
          <span>02 海克斯推荐（顶栏评分）<span class="pen-badge">穿透只读</span></span>
          <em>自动识别</em>
        </div>
        <div class="hex-cols">
          ${DEMO_CARDS.map(
            (card, index) => `
              <div class="hex-col${index === 0 ? " best" : ""}">
                <span class="hex-col-l">${augIcon(card.tier, card.ico, "sm")}<span>${index === 0 ? "S · 首推" : index === 1 ? "A" : "B"}</span></span>
                <strong>${esc(card.wr)}</strong>
              </div>`,
          ).join("")}
        </div>
        <div class="hex-ai">AI 首推 · 无限循环往复 · 出装 ${itemIcon(DEMO_BUILDS[0].items[0], "xs")} 卢登 › ${itemIcon(DEMO_BUILDS[0].items[2], "xs")} 大帽 › ${itemIcon(DEMO_BUILDS[0].items[1], "xs")} 影焰</div>
      </div>

      <div class="hx-cards">${renderGhostCards(true)}</div>

      <div class="canvas-hint">02 海克斯 · 局内零点击，识别 3 张卡后自动高亮命中套路与当前出现排行</div>`;
  }

  function renderBuildCanvas(): string {
    const builds = hudState.item_hud_mode === "full" ? DEMO_BUILDS : DEMO_BUILDS.slice(0, 3);
    const core = builds[0];
    const alts = builds.slice(1);
    const modeLabel = hudState.item_hud_mode === "full" ? "完整 · 5 套" : "紧凑 · 3 套";
    return `
      <div class="bd-mock">
        <div class="mock-label">局内商店面板示意（打开商店时右侧自动浮现推荐）</div>
        <div class="bd-grid">${Array.from({ length: 24 }, () => "<i></i>").join("")}</div>
      </div>

      <div class="hud-node bd-panel${selected === "build" ? " selected" : ""}" data-sel="build" role="button" tabindex="0">
        <div class="hn-tag">
          <span>03 出装推荐<span class="pen-badge">穿透只读</span></span>
          <em>自动展示</em>
        </div>
        <div class="mini-sep">核心三件套（${esc(sourceLabel(hudState.item_source))}）</div>
        <div class="mini-row hi bd-core-row">
          <span class="ico-strip">${renderItemStrip(core.items, "lg")}</span>
          <strong class="bd-core-wr">${esc(core.wr)}</strong>
        </div>
        <div class="mini-sep">更多推荐方案（${modeLabel}）</div>
        ${alts
          .map(
            (build) => `
              <div class="mini-row bd-alt-row">
                <span class="left"><span class="ico-strip">${build.items.map((name) => itemIcon(name)).join("")}</span></span>
                <strong>${esc(build.wr)}</strong>
              </div>`,
          )
          .join("")}
      </div>

      <div class="canvas-hint">03 出装 · 装备图标由本地缓存解析，无缓存时自动占位 · 纯展示穿透只读</div>`;
  }

  function aramMetaText(): string {
    const error = status.bundle_error?.trim();
    if (status.bundle_ready) {
      return `版本 v${status.patch ?? "-"} · ${formatNumber(status.hero_count)} 英雄 / ${formatNumber(status.augment_count)} 符文 · 上次检查 ${lastCheckedAt}${error ? " · 最近更新失败" : ""}`;
    }
    if (error) return `同步失败：${error}`;
    return `同步中 · 上次检查 ${lastCheckedAt}`;
  }

  function tencentMetaText(): string {
    const error = status.tencent_error?.trim();
    if (status.tencent_ready) {
      return `数据日期 ${status.tencent_date ?? "-"} · ${formatNumber(status.tencent_hero_count)} 英雄全榜 · 日更${error ? " · 最近更新失败" : ""}`;
    }
    if (error) return `同步失败：${error}`;
    return `尚未同步 · 上次检查 ${lastCheckedAt}`;
  }

  function renderDataCanvas(): string {
    const unified = unifiedSource();
    const compareHero = compareView?.hero_name;
    return `
      <div class="ds-wrap">
        <div class="ds-head">
          <div class="ds-head-title">
            <strong>数据来源与更新</strong>
            <span>启动及每 6 小时静默检查更新 · 全部模块共享同一份缓存</span>
          </div>
          <div class="ds-head-actions">
            <button type="button" class="btn-sub" data-action="open-cache">打开缓存目录</button>
            <button type="button" class="btn-sub" data-action="check-sync"${syncBusy ? " disabled" : ""}>${syncBusy ? "↻ 更新中…" : "↻ 检查更新"}</button>
          </div>
        </div>

        <div class="ds-top-grid">
          <div class="ds-card${unified === "aramhex" ? " active" : ""}" data-src="aramhex" role="button" tabindex="0">
            <div class="ds-card-head"><strong class="num">aramhex-data</strong><span class="ds-pill">${unified === "aramhex" ? "● 当前使用" : "点击切换"}</span></div>
            <div class="ds-card-meta">${esc(aramMetaText())}</div>
            ${status.bundle_error?.trim() ? `<div class="ds-card-err">${esc(status.bundle_error.trim())}</div>` : ""}
          </div>
          <div class="ds-card${unified === "tencent" ? " active" : ""}" data-src="tencent" role="button" tabindex="0">
            <div class="ds-card-head"><strong>腾讯国服 hex_station</strong><span class="ds-pill">${unified === "tencent" ? "● 当前使用" : "点击切换"}</span></div>
            <div class="ds-card-meta">${esc(tencentMetaText())}</div>
            ${status.tencent_error?.trim() ? `<div class="ds-card-err">${esc(status.tencent_error.trim())}</div>` : ""}
          </div>
        </div>

        <div class="ds-compare">
          <div class="ds-compare-head">
            <span class="ds-compare-title" data-cmp-title>双源数据对比${compareHero ? ` · 最近一局：${esc(compareHero)}` : ""}</span>
            <span class="ds-compare-right">
              <span class="ds-compare-note">切换数据源同步 01 / 02 / 03</span>
              <button type="button" class="ds-mini-btn" data-action="cmp-refresh"${compareLoading ? " disabled" : ""}>${compareLoading ? "读取中…" : "↻ 读取最近对局"}</button>
            </span>
          </div>
          <div class="ds-cmp-body" id="data-compare-body"></div>
        </div>

        <div class="ds-foot">
          <span class="ds-foot-path ellipsis" title="缓存目录">缓存目录：${esc(status.portable_root || boot.portable_root)}</span>
          <span class="ds-theme-wrap"><span>外观主题</span><span class="theme-dots" id="theme-row" role="group" aria-label="切换外观主题"></span></span>
        </div>
      </div>`;
  }

  function renderCompareBody(): void {
    const body = canvasEl.querySelector<HTMLDivElement>("#data-compare-body");
    if (!body) return;
    if (compareLoading) {
      body.innerHTML = `
        <div class="ds-cmp-state">
          <span class="tag tag-accent">读取中…</span>
          <span class="ds-cmp-msg">正在读取最近对局英雄的双源装备数据</span>
        </div>`;
      return;
    }
    if (compareError) {
      body.innerHTML = `
        <div class="ds-cmp-state">
          <span class="tag tag-err">加载失败</span>
          <span class="ds-cmp-msg">${esc(compareError)}</span>
          <button type="button" class="btn-sub" data-action="cmp-refresh">重试</button>
        </div>`;
      return;
    }
    if (!compareView || !compareView.hero_name) {
      body.innerHTML = `
        <div class="ds-cmp-state">
          <span class="ds-cmp-empty-title">尚未读取到最近对局英雄</span>
          <span class="ds-cmp-msg">进入一局 ARAM 海克斯大乱斗并识别到英雄后，这里会自动展示该英雄的 aramhex-data 与腾讯国服装备对照。也可以点击「读取最近对局」重新查询。</span>
          <button type="button" class="btn-sub" data-action="cmp-refresh"${compareLoading ? " disabled" : ""}>读取最近对局</button>
        </div>`;
      return;
    }
    const activeSource = unifiedSource();
    const sources: Array<{ key: ItemDataSource; fallback: string; payload: ItemHudPayload | null }> = [
      { key: "aramhex", fallback: "aramhex-data", payload: compareView.aramhex },
      { key: "tencent", fallback: "腾讯国服", payload: compareView.tencent },
    ];
    const colClass = (key: ItemDataSource): string => (activeSource === key ? "hi" : "");
    const head = sources
      .map((source) => {
        const label = source.payload
          ? `${source.payload.source_label} · ${source.payload.band_label}`
          : source.fallback;
        return `<th class="${colClass(source.key)}">${esc(label)}</th>`;
      })
      .join("");
    const metaRow = sources
      .map((source) => {
        const payload = source.payload;
        const text = !payload
          ? "暂无数据"
          : payload.syncing
            ? "同步中…"
            : `${payload.data_date || "—"} · ${payload.source_label} · ${payload.band_label}`;
        return `<td class="${colClass(source.key)}">${esc(text)}</td>`;
      })
      .join("");
    const coreRow = sources
      .map((source) => `<td class="${colClass(source.key)}">${renderCompareCores(source.payload)}</td>`)
      .join("");
    const topRow = sources
      .map((source) => `<td class="${colClass(source.key)}">${renderCompareTop(source.payload)}</td>`)
      .join("");
    body.innerHTML = `
      <table class="ds-table num">
        <thead>
          <tr><th>维度</th>${head}</tr>
        </thead>
        <tbody>
          <tr><td>数据口径</td>${metaRow}</tr>
          <tr><td>核心路线</td>${coreRow}</tr>
          <tr><td>单件 Top 5</td>${topRow}</tr>
        </tbody>
      </table>`;
  }

  function compareFlags(item: { low_sample: boolean; low_share: boolean }): string {
    const flags: string[] = [];
    if (item.low_sample) flags.push('<span class="cmp-flag">低样本</span>');
    if (item.low_share) flags.push('<span class="cmp-flag">低占比</span>');
    return flags.length > 0 ? `<span class="cmp-flags">${flags.join("")}</span>` : "";
  }

  function renderCompareCores(payload: ItemHudPayload | null): string {
    if (!payload) return '<span class="ds-empty-tag">暂无数据</span>';
    if (payload.syncing) return '<span class="ds-empty-tag">同步中…</span>';
    if (payload.cores.length === 0) return '<span class="ds-empty-tag">暂无核心路线</span>';
    return payload.cores
      .slice(0, 3)
      .map((core: ItemHudCoreRow) => {
        const names = core.items.join(" › ");
        const meta = secondaryMetric(core);
        return `
          <div class="cmp-line">
            <span class="cmp-rank num">${core.rank}.</span>
            <span class="cmp-names" title="${esc(names)} · ${esc(meta)}">${core.items.slice(0, 3).map((name) => itemIcon(name, "xs")).join("")}<em>${esc(names)}</em></span>
            ${compareFlags(core)}
            <strong class="cmp-wr">${pct(core.win_rate, 1)}</strong>
          </div>`;
      })
      .join("");
  }

  function renderCompareTop(payload: ItemHudPayload | null): string {
    if (!payload) return '<span class="ds-empty-tag">暂无数据</span>';
    if (payload.syncing) return '<span class="ds-empty-tag">同步中…</span>';
    if (payload.top10.length === 0) return '<span class="ds-empty-tag">暂无单件数据</span>';
    return payload.top10
      .slice(0, 5)
      .map((item: ItemHudTopItem) => {
        const meta = secondaryMetric(item);
        return `
          <div class="cmp-line">
            <span class="cmp-rank num">${item.rank}.</span>
            <span class="cmp-names" title="${esc(item.name)} · ${esc(meta)}">${itemIcon(item.name, "xs")}<em>${esc(item.name)}</em></span>
            ${compareFlags(item)}
            <strong class="cmp-wr">${pct(item.win_rate, 1)}</strong>
          </div>`;
      })
      .join("");
  }

  function updateCompareChrome(): void {
    const titleEl = canvasEl.querySelector<HTMLElement>("[data-cmp-title]");
    if (titleEl) {
      titleEl.textContent = `双源数据对比${compareView?.hero_name ? ` · 最近一局：${compareView.hero_name}` : ""}`;
    }
    canvasEl
      .querySelectorAll<HTMLButtonElement>('.ds-mini-btn[data-action="cmp-refresh"]')
      .forEach((btn) => {
        btn.disabled = compareLoading;
        btn.textContent = compareLoading ? "读取中…" : "↻ 读取最近对局";
      });
  }

  function ensureCompareLoaded(): void {
    if (compareFetched || compareLoading || compareError) return;
    void loadCompare();
  }

  async function loadCompare(): Promise<void> {
    if (compareLoading) return;
    compareLoading = true;
    compareError = null;
    compareReqId += 1;
    const reqId = compareReqId;
    if (stage === "data") {
      renderCompareBody();
      updateCompareChrome();
    }
    try {
      const view = await api.getItemComparison();
      if (reqId !== compareReqId) return;
      compareView = view;
      compareFetched = true;
      if (view.hero_name) {
        const names: string[] = [];
        for (const payload of [view.aramhex, view.tencent]) {
          if (!payload) continue;
          for (const core of payload.cores) names.push(...core.items);
          for (const item of payload.top10) names.push(item.name);
        }
        void ensureIcons(heroTokensOf(view.hero_name), names);
      }
    } catch (error) {
      if (reqId !== compareReqId) return;
      compareError = messageOf(error);
    } finally {
      if (reqId === compareReqId) {
        compareLoading = false;
        if (stage === "data") {
          renderCompareBody();
          updateCompareChrome();
        }
      }
    }
  }

  function renderCanvas(): void {
    canvasEl.dataset.stage = stage;
    canvasEl.classList.toggle("no-side", stage === "hex" && !sideVisible);
    if (stage === "overview") {
      canvasEl.innerHTML = renderOverviewCanvas();
    } else if (stage === "champ") {
      canvasEl.innerHTML = renderChampCanvas();
    } else if (stage === "hex") {
      canvasEl.innerHTML = renderHexCanvas();
    } else if (stage === "build") {
      canvasEl.innerHTML = renderBuildCanvas();
    } else {
      canvasEl.innerHTML = renderDataCanvas();
      renderCompareBody();
      renderThemes();
    }
  }

  function renderThemes(): void {
    const row = canvasEl.querySelector<HTMLDivElement>("#theme-row");
    if (!row) return;
    row.innerHTML = THEMES.map((item) => {
      const active = currentTheme === item.id;
      return `
        <button
          type="button"
          class="theme-dot theme-dot--${item.id}"
          data-theme-id="${item.id}"
          title="${esc(item.label)}"
          aria-label="${esc(item.label)}"
          aria-pressed="${String(active)}"
        ></button>
      `;
    }).join("");
  }

  function aiState(): {
    enabled: boolean;
    label: string;
    title: string;
  } {
    const profile = currentProfile();
    const configured = Boolean(profile && profile.base_url.trim() && profile.model.trim());
    let title: string;
    if (!draft.enabled) {
      title = "AI 建议已关闭，海克斯 HUD 仍显示本地胜率推荐；点击开启";
    } else if (!profile) {
      title = "AI 建议已开启，但尚未配置任何档案";
    } else if (!configured) {
      title = "AI 建议已开启，但当前配置未填写完整，海克斯 HUD 会自动退回本地推荐";
    } else {
      title = `AI 建议已开启 · ${profile.protocol} · ${profile.model}`;
    }
    return {
      enabled: draft.enabled,
      label: draft.enabled ? "已开启" : "已关闭",
      title,
    };
  }

  function switchHtml(
    action: string,
    checked: boolean,
    title: string,
    gold: boolean,
    disabled: boolean,
  ): string {
    return `<button type="button" role="switch" aria-checked="${String(checked)}" aria-label="${esc(title)}" title="${esc(title)}" class="sw${gold ? " gold" : ""}" data-action="${action}"${disabled ? " disabled" : ""}></button>`;
  }

  function renderInspector(): void {
    const busy = saveBusy || testBusy;
    let id = "02";
    let title = "海克斯推荐";
    let desc = "选择界面卡片上方悬浮 · 纯展示穿透只读 · 超时自动回退本地胜率";
    let right = "";

    if (stage === "data") {
      id = "DATA";
      title = "数据来源与对比";
      desc = "启动及每 6 小时静默检查更新 · 三套 HUD 共享同一份缓存";
      right = `
        <button type="button" class="btn-sub" data-action="open-cache">打开缓存目录</button>
        <button type="button" class="btn-primary" data-action="check-sync"${syncBusy ? " disabled" : ""}>${syncBusy ? "↻ 更新中…" : "↻ 立即更新数据"}</button>`;
    } else if (stage === "hex" && selected === "hex-side") {
      id = "02-S";
      title = "套路 & 排行同屏侧栏（穿透只读 · 第一期示意预览）";
      desc = "不可点击 · 识别出当前符文后自动高亮命中套路与排行位置";
      right = `
        <div class="ins-opt"><span>模块开关</span>${switchHtml("toggle-card", hudState.card_hud_enabled, "显示或隐藏海克斯推荐面板", false, false)}</div>
        <div class="ins-opt"><span>侧栏开关</span>${switchHtml("toggle-side", sideVisible, "在舞台中显示或隐藏套路排行侧栏", true, false)}</div>
        <button type="button" class="btn-primary" data-action="preview-hex">预览此侧栏</button>`;
    } else if (selected === "champ") {
      id = "01";
      title = "英雄推荐";
      desc = "选英雄阶段贴靠客户端左侧 · 当前英雄 + Top 3 符文预告 + 备选 Top 5";
      right = `
        <div class="ins-opt"><span>模块开关</span>${switchHtml("toggle-champ", hudState.champ_select_hud_enabled, "显示或隐藏英雄推荐面板", false, false)}</div>
        <button type="button" class="btn-primary" data-action="preview-champ">预览此悬浮窗</button>`;
    } else if (selected === "build") {
      id = "03";
      title = "出装推荐";
      desc = "局内商店右侧悬浮 · 纯展示穿透只读 · 当前方案随商店自动浮现";
      right = `
        <div class="ins-opt"><span>模块开关</span>${switchHtml("toggle-item", hudState.item_hud_enabled, "显示或隐藏出装推荐面板", false, false)}</div>
        <div class="ins-opt"><span>常显</span>${switchHtml("toggle-always", hudState.item_hud_always_show, "始终显示出装 HUD", false, !hudState.item_hud_enabled)}</div>
        <button type="button" class="btn-sub" data-action="toggle-mode">${hudState.item_hud_mode === "full" ? "完整 · 5 套" : "紧凑 · 3 套"} ⇅</button>
        <button type="button" class="btn-primary" data-action="preview-item">预览此悬浮窗</button>`;
    } else {
      const ai = aiState();
      right = `
        <div class="ins-opt"><span>模块开关</span>${switchHtml("toggle-card", hudState.card_hud_enabled, "显示或隐藏海克斯推荐面板", false, false)}</div>
        <div class="ins-opt"><span>AI 分析</span>${switchHtml("toggle-ai", ai.enabled, ai.title, true, busy)}<span class="ins-ai-label${ai.enabled ? " on" : ""}">${ai.label}</span></div>
        <button type="button" class="btn-primary" data-action="preview-hex">预览此悬浮窗</button>`;
    }

    inspectorEl.innerHTML = `
      <div class="ins-left">
        <span class="ins-id">${esc(id)}</span>
        <div>
          <div class="ins-title">${esc(title)}</div>
          <div class="ins-desc">${esc(desc)}</div>
        </div>
      </div>
      <div class="ins-right">${right}</div>`;
  }

  function updateAiButtons(): void {
    saveAiBtn.disabled = saveBusy || testBusy;
    testAiBtn.disabled = saveBusy || testBusy;
    saveAiBtn.textContent = saveBusy ? "保存中…" : "保存";
    testAiBtn.textContent = testBusy ? "测试中…" : "测试连接";
    const insAiBtn = inspectorEl.querySelector<HTMLButtonElement>('[data-action="toggle-ai"]');
    if (insAiBtn) insAiBtn.disabled = saveBusy || testBusy;
  }

  function renderAiOverview(): void {
    swAiModalEnabled.setAttribute("aria-checked", String(draft.enabled));
    renderInspector();
    updateAiButtons();
  }

  function renderAll(): void {
    renderStageTabs();
    renderMasterAndStatus();
    renderHudControls();
    renderCanvas();
    renderInspector();
    updateAiButtons();
  }

  function switchStage(next: Stage): void {
    stage = next;
    if (next === "overview") {
      if (selected !== "champ" && selected !== "hex" && selected !== "build") {
        selected = "hex";
      }
    } else if (next === "hex") {
      selected = "hex-side";
    } else {
      selected = next;
    }
    renderStageTabs();
    renderCanvas();
    renderInspector();
    if (next === "data") ensureCompareLoaded();
  }

  function closeModelDropdown(): void {
    modelsDropdownOpen = false;
    modelDdEl.classList.remove("open");
    modelDdEl.innerHTML = "";
  }

  function renderModelDropdown(): void {
    const profile = currentProfile();
    if (!modelsDropdownOpen || !profile) {
      closeModelDropdown();
      return;
    }
    const allModels = fetchedModels.get(profile.name) ?? [];
    if (allModels.length === 0) {
      modelDdEl.innerHTML = `<div class="model-msg">${
        canFetchModelsFor(profile)
          ? "点右侧按钮从接口拉取模型列表，也可以直接输入"
          : "填好地址和密钥后可拉取模型"
      }</div>`;
      modelDdEl.classList.add("open");
      return;
    }
    const q = profile.model.trim().toLowerCase();
    const exactMatch = allModels.some((m) => m.toLowerCase() === q);
    const list = !q || exactMatch
      ? allModels
      : allModels.filter((m) => m.toLowerCase().includes(q));
    modelDdEl.innerHTML = list.length
      ? list
          .slice(0, 80)
          .map(
            (m) => `
              <button type="button" class="model-opt" data-pick-model="${esc(m)}">
                <span class="ellipsis">${esc(m)}</span>
                ${m === profile.model ? '<span class="tag tag-accent">当前</span>' : ""}
              </button>
            `,
          )
          .join("")
      : '<div class="model-msg">无匹配模型，可直接手动输入</div>';
    modelDdEl.classList.add("open");
  }

  function updateFetchGuard(): void {
    const profile = currentProfile();
    if (!profile) {
      fetchModelsBtn.disabled = true;
      fetchReasonEl.textContent = "";
      return;
    }
    const canFetch = canFetchModelsFor(profile);
    fetchModelsBtn.disabled = modelsBusy || !canFetch;
    fetchModelsBtn.textContent = modelsBusy ? "拉取中…" : "拉取模型列表";
    if (modelsBusy) {
      fetchReasonEl.textContent = "";
    } else if (!profile.base_url.trim()) {
      fetchReasonEl.textContent = "请先填写接口地址";
    } else if (!canFetch) {
      fetchReasonEl.textContent =
        profile.protocol === "ollama"
          ? "云端 Ollama 需先填写 API 密钥"
          : "当前协议需先填写 API 密钥";
    } else {
      fetchReasonEl.textContent = "";
    }
  }

  function syncAiForm(): void {
    renderAiOverview();
    aiProfileEl.innerHTML = draft.profiles
      .map((item) => `<option value="${esc(item.name)}">${esc(item.name)}</option>`)
      .join("");
    aiProfileEl.value = draft.active_profile;
    aiProfileNoteEl.textContent = `共 ${draft.profiles.length} 个配置 · 切换后保存即启用当前配置`;
    aiProfileEl.disabled = draft.profiles.length === 0;

    const profile = currentProfile();
    const inputs = [aiProtocolEl, aiEffortEl, aiUrlEl, aiKeyEl, aiModelEl];
    for (const el of inputs) el.disabled = !profile;
    if (!profile) {
      fetchModelsBtn.disabled = true;
      keyVisBtn.disabled = true;
      keyClearBtn.style.display = "none";
      fetchReasonEl.textContent = "";
      updateAiButtons();
      return;
    }
    aiProtocolEl.value = profile.protocol;
    aiEffortEl.value = profile.reasoning_effort;
    aiUrlEl.value = profile.base_url;
    aiUrlEl.placeholder = PROTO_URL[profile.protocol] ?? "";
    aiKeyEl.value = profile.api_key_input;
    aiKeyEl.type = showApiKey ? "text" : "password";
    aiKeyEl.placeholder = profile.clear_api_key
      ? "保存后将清除已保存密钥"
      : profile.has_api_key
        ? `已保存（${profile.api_key_masked}），留空不变`
        : "输入 API 密钥（本地 Ollama 可留空）";
    keyVisBtn.textContent = showApiKey ? "隐藏" : "显示";
    keyVisBtn.disabled = profile.api_key_input.length === 0;
    keyVisBtn.title = keyVisBtn.disabled
      ? "仅显示/隐藏本次输入内容，已保存密钥不会明文展示"
      : "显示/隐藏本次输入内容";
    keyClearBtn.style.display =
      profile.has_api_key && !profile.clear_api_key ? "" : "none";
    aiModelEl.value = profile.model;
    updateFetchGuard();
    updateAiButtons();
  }

  async function saveDraftSettings(): Promise<void> {
    const saved = await api.saveSettings(requestFromDraft(draft));
    settingsView = saved;
    draft = draftFromView(saved);
    hudState = hudStateFromView(saved);
    if (aiModalOpen) syncAiForm();
  }

  function openAiModal(): void {
    if (aiModalOpen) return;
    lastFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    draft = draftFromView(settingsView);
    showApiKey = false;
    closeModelDropdown();
    setTestBox(AI_TEST_IDLE, "idle");
    syncAiForm();
    aiModalOpen = true;
    aiModalEl.classList.add("open");
    mainEl.inert = true;
    aiProtocolEl.focus();
  }

  function closeAiModal(restoreDraft = true): void {
    if (!aiModalOpen) return;
    aiModalOpen = false;
    closeModelDropdown();
    aiModalEl.classList.remove("open");
    mainEl.inert = false;
    if (restoreDraft) {
      draft = draftFromView(settingsView);
      renderAiOverview();
    }
    if (lastFocus && document.contains(lastFocus)) lastFocus.focus();
    lastFocus = null;
  }

  async function toggleAiEnabled(): Promise<void> {
    if (saveBusy || testBusy) return;
    if (!draft.enabled) {
      const profile = currentProfile();
      if (!profile || !profile.model.trim()) {
        openAiModal();
        draft.enabled = true;
        renderAiOverview();
        updateAiButtons();
        setTestBox(
          profile
            ? `当前配置「${profile.name}」缺少 model，请补全或切换到已配置的档案后点击「保存」。`
            : "尚未配置 AI 档案，请填写后点击「保存」。",
          "err",
        );
        return;
      }
    }
    const prev = draft.enabled;
    draft.enabled = !prev;
    saveBusy = true;
    renderAiOverview();
    updateAiButtons();
    try {
      await saveDraftSettings();
      notify(`AI 建议已${draft.enabled ? "启用" : "关闭"}`, "ok");
    } catch (error) {
      draft.enabled = prev;
      renderAiOverview();
      notify(`切换失败：${messageOf(error)}`, "err");
    } finally {
      saveBusy = false;
      updateAiButtons();
      renderAiOverview();
    }
  }

  async function saveAiConfigFromModal(): Promise<void> {
    if (saveBusy || testBusy) return;
    saveBusy = true;
    updateAiButtons();
    setTestBox("正在保存配置…", "idle");
    try {
      await saveDraftSettings();
      closeAiModal(false);
      renderAll();
      showFeedback("AI 配置已保存", "ok");
    } catch (error) {
      setTestBox(`保存失败：${messageOf(error)}`, "err");
    } finally {
      saveBusy = false;
      updateAiButtons();
    }
  }

  async function testAiConnection(): Promise<void> {
    if (saveBusy || testBusy) return;
    saveBusy = true;
    updateAiButtons();
    setTestBox("正在保存当前配置…", "idle");
    try {
      await saveDraftSettings();
    } catch (error) {
      setTestBox(`保存失败：${messageOf(error)}`, "err");
      saveBusy = false;
      updateAiButtons();
      return;
    }
    saveBusy = false;
    testBusy = true;
    updateAiButtons();
    setTestBox("正在测试连接…", "idle");
    try {
      const res = await api.testLlmConnection();
      setTestBox(
        res.ok ? `${res.message} · ${res.elapsed_ms} ms` : res.message,
        res.ok ? "ok" : "err",
      );
    } catch (error) {
      setTestBox(`测试失败：${messageOf(error)}`, "err");
    } finally {
      testBusy = false;
      updateAiButtons();
    }
  }

  async function fetchModels(): Promise<void> {
    const profile = currentProfile();
    if (!profile || modelsBusy) return;
    if (!canFetchModelsFor(profile)) {
      updateFetchGuard();
      return;
    }
    modelsBusy = true;
    updateFetchGuard();
    try {
      const models = await api.listModels({
        profile_name: profile.name,
        protocol: profile.protocol,
        base_url: profile.base_url.trim(),
        api_key: profile.api_key_input.trim() === "" ? null : profile.api_key_input.trim(),
      });
      fetchedModels.set(profile.name, models);
      modelsDropdownOpen = true;
      renderModelDropdown();
      setTestBox(`已获取 ${models.length} 个模型，可在下拉列表选择或手动输入。`, "idle");
    } catch (error) {
      closeModelDropdown();
      setTestBox(`拉取模型失败：${messageOf(error)}`, "err");
    } finally {
      modelsBusy = false;
      updateFetchGuard();
      if (modelsDropdownOpen) renderModelDropdown();
    }
  }

  async function applyHudToggle(
    key:
      | "card_hud_enabled"
      | "item_hud_enabled"
      | "item_hud_always_show"
      | "champ_select_hud_enabled",
    run: (enabled: boolean) => Promise<void>,
    messages: [string, string],
  ): Promise<void> {
    const prev = hudState[key];
    const next = !prev;
    hudState[key] = next;
    renderAll();
    try {
      await run(next);
      showFeedback(next ? messages[0] : messages[1], next ? "ok" : "info");
    } catch (error) {
      hudState[key] = prev;
      renderAll();
      showFeedback(messageOf(error), "err");
    }
  }

  async function toggleItemMode(): Promise<void> {
    const next: ItemHudMode = hudState.item_hud_mode === "full" ? "compact" : "full";
    const prev = hudState.item_hud_mode;
    hudState.item_hud_mode = next;
    renderAll();
    try {
      await api.setItemHudMode(next);
      showFeedback(`已切换${next === "full" ? "完整 · 5 套" : "紧凑 · 3 套"}`, "ok");
    } catch (error) {
      hudState.item_hud_mode = prev;
      renderAll();
      showFeedback(messageOf(error), "err");
    }
  }

  async function applyGlobalSource(next: ItemDataSource): Promise<void> {
    if (
      hudState.item_source === next &&
      hudState.card_source === next &&
      hudState.champ_select_source === next
    ) {
      return;
    }
    const prev = {
      item_source: hudState.item_source,
      card_source: hudState.card_source,
      champ_select_source: hudState.champ_select_source,
    };
    hudState.item_source = next;
    hudState.card_source = next;
    hudState.champ_select_source = next;
    renderAll();
    try {
      await api.setItemSource(next);
      await api.setCardSource(next);
      await api.setChampSelectSource(next);
      showFeedback(`三套 HUD 已统一为 ${sourceLabel(next)}`, "ok");
    } catch (error) {
      try {
        settingsView = await api.getSettings();
        hudState = hudStateFromView(settingsView);
      } catch {
        hudState = { ...hudState, ...prev };
      }
      renderAll();
      showFeedback(messageOf(error), "err");
    }
  }

  async function chooseTheme(next: ProjectTheme): Promise<void> {
    if (next === currentTheme) return;
    currentTheme = next;
    applyTheme(next);
    renderThemes();
    try {
      await api.setHudTheme(next);
      const label = THEMES.find((item) => item.id === next)?.label ?? next;
      showFeedback(`已切换 ${label}`, "ok");
    } catch (error) {
      showFeedback(`主题已切换，但同步到 HUD 失败：${messageOf(error)}`, "warn");
    }
  }

  async function openCacheDir(): Promise<void> {
    const path = status.portable_root || boot.portable_root;
    if (!path) {
      showFeedback("未获取到缓存目录", "warn");
      return;
    }
    try {
      await navigator.clipboard.writeText(path);
      showFeedback(`已复制缓存目录：${path}`, "ok", "可粘贴到资源管理器地址栏打开");
    } catch {
      showFeedback(`缓存目录：${path}`, "info");
    }
  }

  async function runCheckSync(): Promise<void> {
    if (syncBusy) return;
    syncBusy = true;
    renderAll();
    showFeedback("正在检查更新…");
    try {
      const res = await api.checkSyncData(true);
      status = res.status;
      watcher = res.status.watcher;
      lastCheckedAt = nowShortDateTime();
      const err = res.status.tencent_error?.trim();
      if (err) {
        showFeedback("检查完成，腾讯更新失败，已保留缓存", "warn", res.message);
      } else {
        showFeedback(
          res.updated ? "数据已更新" : "数据已是最新",
          res.updated ? "ok" : "info",
          res.message,
        );
      }
    } catch (error) {
      showFeedback(messageOf(error), "err");
    } finally {
      syncBusy = false;
      renderAll();
    }
  }

  function previewChamp(): void {
    void api
      .previewChampSelectHud()
      .then(() => {
        showFeedback(
          `正在预览选人 HUD（${sourceLabel(hudState.champ_select_source)}）`,
        );
      })
      .catch((error) => {
        showFeedback(messageOf(error), "err");
      });
  }

  function previewHex(): void {
    void api
      .previewHud()
      .then(() => {
        showFeedback("正在预览海克斯 HUD");
      })
      .catch((error) => {
        showFeedback(messageOf(error), "err");
      });
  }

  function previewItem(): void {
    void api
      .previewItemHud()
      .then(() => {
        showFeedback(
          `正在预览装备 HUD（${hudState.item_source === "aramhex" ? "aramhex" : "腾讯"} · ${hudState.item_hud_mode === "full" ? "完整" : "紧凑"}）`,
        );
      })
      .catch((error) => {
        showFeedback(messageOf(error), "err");
      });
  }

  function handleSharedAction(action: string): void {
    switch (action) {
      case "open-cache":
        void openCacheDir();
        break;
      case "check-sync":
        void runCheckSync();
        break;
      case "cmp-refresh":
        void loadCompare();
        break;
      default:
        break;
    }
  }

  stageTabsEl.addEventListener("click", (event) => {
    const btn = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-stage]");
    const next = btn?.dataset.stage;
    if (
      next !== "overview" &&
      next !== "champ" &&
      next !== "hex" &&
      next !== "build" &&
      next !== "data"
    ) {
      return;
    }
    switchStage(next);
  });

  canvasEl.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const jump = target.closest<HTMLElement>("[data-jump]");
    if (jump?.dataset.jump === "hex") {
      switchStage("hex");
      return;
    }
    const sel = target.closest<HTMLElement>("[data-sel]");
    if (sel?.dataset.sel) {
      selected = sel.dataset.sel as Selected;
      renderCanvas();
      renderInspector();
      return;
    }
    const src = target.closest<HTMLElement>("[data-src]");
    if (src?.dataset.src === "aramhex" || src?.dataset.src === "tencent") {
      void applyGlobalSource(src.dataset.src);
      return;
    }
    const themeBtn = target.closest<HTMLButtonElement>("[data-theme-id]");
    const nextTheme = themeBtn?.dataset.themeId;
    if (nextTheme === "eclipse" || nextTheme === "pyre" || nextTheme === "frost") {
      void chooseTheme(nextTheme);
      return;
    }
    const actionEl = target.closest<HTMLButtonElement>("[data-action]");
    if (actionEl?.dataset.action) {
      handleSharedAction(actionEl.dataset.action);
    }
  });

  canvasEl.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    const target = event.target as HTMLElement;
    if (target.matches("[data-sel], [data-src]")) {
      event.preventDefault();
      target.click();
    }
  });

  inspectorEl.addEventListener("click", (event) => {
    const btn = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-action]");
    if (!btn?.dataset.action) return;
    switch (btn.dataset.action) {
      case "toggle-champ":
        void applyHudToggle("champ_select_hud_enabled", api.setChampSelectHudEnabled, [
          "选人 HUD 已启用",
          "选人 HUD 已关闭",
        ]);
        break;
      case "toggle-card":
        void applyHudToggle("card_hud_enabled", api.setCardHudEnabled, [
          "海克斯 HUD 已显示",
          "海克斯 HUD 已隐藏",
        ]);
        break;
      case "toggle-item":
        void applyHudToggle("item_hud_enabled", api.setItemHudEnabled, [
          "装备 HUD 已显示",
          "装备 HUD 已隐藏",
        ]);
        break;
      case "toggle-always":
        if (!hudState.item_hud_enabled) break;
        void applyHudToggle("item_hud_always_show", api.setItemHudAlwaysShow, [
          "已开启始终显示装备 HUD",
          "已恢复商店自动显示",
        ]);
        break;
      case "toggle-mode":
        void toggleItemMode();
        break;
      case "toggle-side":
        sideVisible = !sideVisible;
        renderCanvas();
        renderInspector();
        showFeedback(
          sideVisible ? "已显示套路 & 排行侧栏" : "已隐藏套路 & 排行侧栏",
          sideVisible ? "ok" : "info",
        );
        break;
      case "toggle-ai":
        void toggleAiEnabled();
        break;
      case "preview-champ":
        previewChamp();
        break;
      case "preview-hex":
        previewHex();
        break;
      case "preview-item":
        previewItem();
        break;
      case "open-cache":
        void openCacheDir();
        break;
      case "check-sync":
        void runCheckSync();
        break;
      default:
        break;
    }
  });

  winMinBtn.addEventListener("click", () => {
    void api.minimizeMainWindow().catch((error) => {
      showFeedback(messageOf(error), "err");
    });
  });

  winMaxBtn.addEventListener("click", () => {
    void api.toggleMaximizeMainWindow().catch((error) => {
      showFeedback(messageOf(error), "err");
    });
  });

  winCloseBtn.addEventListener("click", () => {
    void api.hideMainWindow();
  });

  swAutoDetect.addEventListener("click", async () => {
    const next = !draft.auto_detect;
    draft.auto_detect = next;
    renderMasterAndStatus();
    try {
      await api.setAutoDetect(next);
      showFeedback(next ? "已开启" : "已暂停", next ? "ok" : "warn");
    } catch (error) {
      draft.auto_detect = !next;
      renderMasterAndStatus();
      showFeedback(messageOf(error), "err");
    }
  });

  swAiModalEnabled.addEventListener("click", () => {
    if (saveBusy || testBusy) return;
    draft.enabled = !draft.enabled;
    renderAiOverview();
    updateAiButtons();
  });

  openAiBtn.addEventListener("click", openAiModal);
  closeAiBtn.addEventListener("click", () => {
    closeAiModal();
  });
  aiModalEl.addEventListener("click", (event) => {
    if (event.target === aiModalEl) closeAiModal();
  });

  aiProfileEl.addEventListener("change", () => {
    if (!draft.profiles.some((item) => item.name === aiProfileEl.value)) return;
    draft.active_profile = aiProfileEl.value;
    closeModelDropdown();
    showApiKey = false;
    setTestBox(AI_TEST_IDLE, "idle");
    syncAiForm();
  });

  aiProtocolEl.addEventListener("change", () => {
    const profile = currentProfile();
    if (!profile) return;
    profile.protocol = aiProtocolEl.value as Protocol;
    aiUrlEl.placeholder = PROTO_URL[profile.protocol] ?? "";
    fetchedModels.delete(profile.name);
    closeModelDropdown();
    updateFetchGuard();
  });

  aiEffortEl.addEventListener("change", () => {
    const profile = currentProfile();
    if (!profile) return;
    profile.reasoning_effort = aiEffortEl.value as ReasoningEffort | "";
  });

  aiUrlEl.addEventListener("input", () => {
    const profile = currentProfile();
    if (!profile) return;
    profile.base_url = aiUrlEl.value;
    fetchedModels.delete(profile.name);
    closeModelDropdown();
    updateFetchGuard();
  });

  aiKeyEl.addEventListener("input", () => {
    const profile = currentProfile();
    if (!profile) return;
    profile.api_key_input = aiKeyEl.value;
    if (aiKeyEl.value.trim() !== "") profile.clear_api_key = false;
    keyVisBtn.disabled = profile.api_key_input.length === 0;
    keyClearBtn.style.display =
      profile.has_api_key && !profile.clear_api_key ? "" : "none";
    updateFetchGuard();
  });

  aiModelEl.addEventListener("input", () => {
    const profile = currentProfile();
    if (!profile) return;
    profile.model = aiModelEl.value;
    if (modelsDropdownOpen) renderModelDropdown();
  });

  aiModelEl.addEventListener("focus", () => {
    const profile = currentProfile();
    if (!profile) return;
    if (canFetchModelsFor(profile) || fetchedModels.has(profile.name)) {
      modelsDropdownOpen = true;
      renderModelDropdown();
    }
  });

  modelDdEl.addEventListener("click", (event) => {
    const opt = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-pick-model]");
    if (!opt) return;
    const profile = currentProfile();
    const chosen = opt.dataset.pickModel;
    if (!profile || !chosen) return;
    profile.model = chosen;
    aiModelEl.value = chosen;
    closeModelDropdown();
  });

  keyVisBtn.addEventListener("click", () => {
    const profile = currentProfile();
    if (!profile || profile.api_key_input.length === 0) return;
    showApiKey = !showApiKey;
    aiKeyEl.type = showApiKey ? "text" : "password";
    keyVisBtn.textContent = showApiKey ? "隐藏" : "显示";
  });

  keyClearBtn.addEventListener("click", () => {
    const profile = currentProfile();
    if (!profile) return;
    profile.clear_api_key = true;
    profile.api_key_input = "";
    fetchedModels.delete(profile.name);
    closeModelDropdown();
    syncAiForm();
    setTestBox("已标记清除已保存密钥，点击保存后生效。", "idle");
  });

  fetchModelsBtn.addEventListener("click", () => {
    void fetchModels();
  });

  testAiBtn.addEventListener("click", () => {
    void testAiConnection();
  });

  saveAiBtn.addEventListener("click", () => {
    void saveAiConfigFromModal();
  });

  document.addEventListener("click", (event) => {
    if (!modelsDropdownOpen) return;
    const target = event.target as HTMLElement;
    if (!target.closest(".model-combo")) closeModelDropdown();
  });

  document.addEventListener("keydown", (event) => {
    if (!aiModalOpen) return;
    if (event.key === "Escape") {
      event.preventDefault();
      if (modelsDropdownOpen) {
        closeModelDropdown();
      } else {
        closeAiModal();
      }
      return;
    }
    if (event.key !== "Tab") return;
    const focusables = Array.from(
      aiModalEl.querySelectorAll<HTMLElement>(
        'button:not(:disabled), input:not(:disabled), select:not(:disabled), [href], [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.offsetParent !== null && !el.hidden);
    if (focusables.length === 0) return;
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  });

  await listen<WatcherStatusPayload>(eventNames.watcherStatus, (event) => {
    watcher = event.payload;
    draft.auto_detect = event.payload.auto_detect;
    renderMasterAndStatus();
  });

  await listen<StatusView>(eventNames.statusUpdated, (event) => {
    status = event.payload;
    watcher = event.payload.watcher;
    lastCheckedAt = nowShortDateTime();
    renderAll();
  });

  await listen<AppNoticePayload>(eventNames.notice, (event) => {
    notify(event.payload.message, "info");
  });

  renderAll();
  void ensureIcons(DEMO_HERO_TOKENS, DEMO_ITEM_TOKENS);
}
