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

type Stage = "overview" | "data";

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

const AI_TEST_IDLE = "尚未测试连接";

const ITEM_FALLBACK_SVG = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M12 3l7 5-7 13L5 8z"/><path d="M5 8h14"/></svg>`;

const UI_ICONS = {
  mark: `<svg viewBox="0 0 20 20" fill="none"><path d="M10 2L18 10L10 18L2 10L10 2Z" stroke="currentColor" stroke-width="1.6"/><path d="M10 6.5L13.5 10L10 13.5L6.5 10L10 6.5Z" fill="currentColor"/></svg>`,
  back: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 5l-7 7 7 7"/></svg>`,
  champ: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8" r="3.2"/><path d="M5.5 19c.8-3.2 3.3-5 6.5-5s5.7 1.8 6.5 5"/></svg>`,
  hex: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"><path d="M12 3l7.5 4.5v9L12 21l-7.5-4.5v-9L12 3z"/><path d="M12 8l3.5 4-3.5 4-3.5-4 3.5-4z"/></svg>`,
  build: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 8h14l-1.5 11h-11L5 8z"/><path d="M9 8V6a3 3 0 0 1 6 0v2"/></svg>`,
  data: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><ellipse cx="12" cy="6" rx="6.5" ry="3"/><path d="M5.5 6v6c0 1.7 2.9 3 6.5 3s6.5-1.3 6.5-3V6"/><path d="M5.5 12v6c0 1.7 2.9 3 6.5 3s6.5-1.3 6.5-3v-6"/></svg>`,
  ai: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8L12 3z"/></svg>`,
  preview: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z"/><circle cx="12" cy="12" r="2.5"/></svg>`,
  folder: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M3.5 7.5h6l2 2h9v9.5h-17V7.5z"/></svg>`,
  refresh: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M20 12a8 8 0 1 1-2.3-5.6"/><path d="M20 4v5h-5"/></svg>`,
  side: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><rect x="3.5" y="4.5" width="17" height="15" rx="2"/><path d="M14.5 4.5v15"/></svg>`,
};

function uiIcon(name: keyof typeof UI_ICONS, className = ""): string {
  return `<span class="cx-icon${className ? ` ${className}` : ""}" aria-hidden="true">${UI_ICONS[name]}</span>`;
}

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

export async function mountControlWindow(root: HTMLElement): Promise<void> {
  document.body.dataset.windowRole = "control";
  let currentTheme = loadSavedTheme();
  applyTheme(currentTheme);

  let boot: Bootstrap;
  let settingsView: SettingsView;
  try {
    [boot, settingsView] = await Promise.all([api.bootstrap(), api.getSettings()]);
    await api.setHudTheme(currentTheme);
    if (settingsView.item_hud_mode !== "full") {
      await api.setItemHudMode("full");
      settingsView = { ...settingsView, item_hud_mode: "full" };
    }
    if (settingsView.item_hud_always_show) {
      await api.setItemHudAlwaysShow(false);
      settingsView = { ...settingsView, item_hud_always_show: false };
    }
  } catch (error) {
    root.innerHTML = `<div class="fatal">启动失败：${esc(messageOf(error))}</div>`;
    void api.showMainWindow();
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
  const heroIconUrls = new Map<string, string>();
  const itemIconUrls = new Map<string, string>();
  const requestedHeroTokens = new Set<string>();
  const requestedItemNames = new Set<string>();

  const fetchedModels = new Map<string, string[]>();

  root.innerHTML = `
    <div class="control-stage-scaler" id="control-scaler">
      <div class="win-shell cx-shell" id="win-shell" data-stage="overview">
        <div class="console-main" id="console-main">
          <header class="cx-titlebar" data-tauri-drag-region>
            <div class="cx-titlebar-left" data-tauri-drag-region>
              <span class="cx-titlebar-brand">HEXHELPER</span>
              <span class="cx-titlebar-hint">建议无边框模式 · 关闭后最小化到托盘</span>
            </div>
            <div class="cx-win-btns">
              <button type="button" class="cx-win-btn" id="btn-win-min" title="最小化" aria-label="最小化">
                <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M2.2 6h7.6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>
              </button>
              <button type="button" class="cx-win-btn" id="btn-win-max" title="最大化 / 还原" aria-label="最大化或还原">
                <svg viewBox="0 0 12 12" aria-hidden="true"><rect x="2.2" y="2.2" width="7.6" height="7.6" rx="1" fill="none" stroke="currentColor" stroke-width="1.2"/></svg>
              </button>
              <button type="button" class="cx-win-btn cx-win-btn--close" id="btn-win-close" title="隐藏到系统托盘继续后台守望" aria-label="隐藏到系统托盘">
                <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 2.5l7 7M9.5 2.5l-7 7" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
              </button>
            </div>
          </header>

          <main class="cx-body" aria-label="主控台内容">
            <div class="cx-page" id="hx-canvas" data-stage="overview"></div>
          </main>
        </div>

        <div class="cx-laser" aria-hidden="true"></div>

        <div class="cx-feedback-slot" aria-live="polite">
          <span class="cx-feedback ellipsis" id="feedback-chip"></span>
        </div>

        <div class="cx-modal-backdrop" id="ai-modal" role="dialog" aria-modal="true" aria-labelledby="ai-modal-title">
          <div class="cx-modal" role="document">
            <header class="cx-modal-head">
              <div class="cx-modal-heading">
                <h2 id="ai-modal-title">AI 设置</h2>
                <p>海克斯 HUD 的阵容与联动提示。</p>
              </div>
              <button type="button" class="cx-modal-close" id="btn-close-ai" aria-label="关闭弹窗" title="关闭 (Esc)">
                <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M2 2L10 10M10 2L2 10" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/></svg>
              </button>
            </header>

            <div class="cx-modal-body">
              <div class="cx-ai-switch">
                <strong>启用 AI 建议</strong>
                <button type="button" role="switch" aria-checked="true" aria-label="启用 AI 建议" class="cx-sw" id="sw-ai-modal-enabled"></button>
              </div>

              <div class="cx-form-grid">
                <div class="cx-field">
                  <label for="ai-protocol">协议</label>
                  <select id="ai-protocol" class="cx-select mono">
                    <option value="openai_chat">OpenAI Chat（兼容）</option>
                    <option value="openai_responses">OpenAI Responses</option>
                    <option value="anthropic">Anthropic Claude</option>
                    <option value="gemini">Google Gemini</option>
                    <option value="ollama">Ollama（本地 / 云端）</option>
                  </select>
                </div>
                <div class="cx-field">
                  <label for="ai-effort">推理强度</label>
                  <select id="ai-effort" class="cx-select mono">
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

              <div class="cx-field">
                <label for="ai-url">接口地址</label>
                <input id="ai-url" type="text" class="cx-input mono" placeholder="https://api.openai.com/v1" spellcheck="false" />
              </div>

              <div class="cx-field">
                <label for="ai-key">API 密钥</label>
                <div class="cx-input-row">
                  <input id="ai-key" type="password" class="cx-input mono" value="" autocomplete="off" spellcheck="false" />
                  <button type="button" class="cx-btn cx-btn--sm" id="btn-key-vis" title="显示或隐藏本次输入">显示</button>
                  <button type="button" class="cx-btn cx-btn--sm" id="btn-key-clear" title="保存后清除已保存密钥">清除</button>
                </div>
              </div>

              <div class="cx-field">
                <label for="ai-model">模型</label>
                <div class="cx-model-combo">
                  <div class="cx-input-row">
                    <input id="ai-model" type="text" class="cx-input mono" placeholder="输入或选择模型" autocomplete="off" spellcheck="false" />
                    <button type="button" class="cx-btn cx-btn--sm" id="btn-fetch-models">拉取模型</button>
                  </div>
                  <div class="cx-model-dd" id="model-dd" role="listbox" aria-label="模型列表"></div>
                </div>
                <div class="cx-fetch-reason" id="fetch-reason"></div>
              </div>

              <div class="cx-test-box" id="test-box" data-tone="idle">${AI_TEST_IDLE}</div>
            </div>

            <footer class="cx-modal-foot">
              <div class="cx-modal-actions">
                <button type="button" class="cx-btn" id="btn-test-ai">测试连接</button>
                <button type="button" class="cx-btn cx-btn--primary" id="btn-save-ai">保存</button>
              </div>
            </footer>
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
  const canvasEl = requireElement<HTMLDivElement>("#hx-canvas", root);
  const feedbackChipEl = requireElement<HTMLSpanElement>("#feedback-chip", root);
  const aiModalEl = requireElement<HTMLDivElement>("#ai-modal", root);
  const swAiModalEnabled = requireElement<HTMLButtonElement>("#sw-ai-modal-enabled", root);
  const closeAiBtn = requireElement<HTMLButtonElement>("#btn-close-ai", root);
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

  function watcherDisplay(): { kind: string; text: string; title: string } {
    const paused = !draft.auto_detect || watcher.state === "paused";
    if (paused) {
      return { kind: "paused", text: "已暂停", title: "已暂停，可在右上角重新启用" };
    }
    return {
      kind: watcher.state || "idle",
      text: watcher.label?.trim() || "运行中 · 等待进入对局",
      title: watcher.label || "运行中 · 等待进入对局",
    };
  }

  function masterControlHtml(): string {
    return `<div class="cx-master" id="master-wrap" data-paused="${String(!draft.auto_detect)}" title="关闭后暂停全部悬浮窗，配置仍可编辑">
      <span>启用</span>
      <button type="button" role="switch" aria-checked="${String(draft.auto_detect)}" aria-label="启用或暂停全部悬浮窗" class="cx-sw" id="sw-auto-detect" data-action="master-toggle"></button>
    </div>`;
  }

  function themeRingButtonsHtml(): string {
    return THEMES.map((item) => {
      const active = currentTheme === item.id;
      return `<button type="button" class="cx-ring-dot${active ? " is-active" : ""}" data-theme-id="${item.id}" title="${esc(item.label)}" aria-label="${esc(item.label)}" aria-pressed="${String(active)}"><i class="cx-ring-core cx-ring-core--${item.id}"></i></button>`;
    }).join("");
  }

  function subheadHtml(code: string, title: string, desc: string, actions: string): string {
    return `
      <div class="cx-subhead">
        <div class="cx-subhead-left">
          <button type="button" class="cx-back" data-jump="overview" title="返回总览" aria-label="返回总览">${uiIcon("back")}<span>总览</span></button>
          <div class="cx-subhead-titles">
            <div class="cx-subhead-line">
              <span class="cx-subhead-code">${esc(code)}</span>
              <h1>${esc(title)}</h1>
            </div>
            <p>${esc(desc)}</p>
          </div>
        </div>
        <div class="cx-head-actions">${actions}</div>
      </div>`;
  }

  function renderMasterAndStatus(): void {
    const patchEl = canvasEl.querySelector<HTMLElement>("#patch-badge");
    if (patchEl) patchEl.textContent = status.patch ?? "同步中";
    const sw = canvasEl.querySelector<HTMLButtonElement>("#sw-auto-detect");
    if (sw) sw.setAttribute("aria-checked", String(draft.auto_detect));
    const master = canvasEl.querySelector<HTMLElement>("#master-wrap");
    if (master) master.dataset.paused = String(!draft.auto_detect);
    shellEl.classList.toggle("is-paused", !draft.auto_detect);
    const pill = canvasEl.querySelector<HTMLElement>("#watcher-pill");
    if (!pill) return;
    const info = watcherDisplay();
    pill.dataset.kind = info.kind;
    pill.title = info.title;
    const dot = pill.querySelector<HTMLElement>("#watcher-dot");
    if (dot) dot.className = "";
    const text = pill.querySelector<HTMLElement>("#watcher-text");
    if (text) text.textContent = info.text;
  }

  function renderOverviewCanvas(): string {
    const unified = unifiedSource();
    const ai = aiState();
    const info = watcherDisplay();
    const busy = saveBusy || testBusy;
    const sourceTitle = unified
      ? `当前数据源：${sourceLabel(unified)}`
      : "切换数据源";
    return `
      <div class="cx-overview">
        <div class="cx-new-top">
          <div class="cx-brand-row">
            <div class="cx-emblem">${uiIcon("mark")}</div>
            <div>
              <div class="cx-brand-title">HEXHELPER</div>
              <div class="cx-brand-sub">
                <span class="cx-patch num" id="patch-badge">${esc(status.patch ?? "同步中")}</span>
                <span class="cx-live" id="watcher-pill" data-kind="${esc(info.kind)}" title="${esc(info.title)}">
                  <i id="watcher-dot"></i>
                  <span class="ellipsis" id="watcher-text">${esc(info.text)}</span>
                </span>
              </div>
            </div>
          </div>
          ${masterControlHtml()}
        </div>

        <div class="cx-portals">
          <section class="cx-portal${hudState.champ_select_hud_enabled ? " is-hot" : ""}">
            <div class="cx-portal-top">
              <div class="cx-portal-title">
                <span class="cx-portal-code">01 // CHAMP</span>
                <span class="cx-portal-name">英雄推荐</span>
              </div>
              ${switchHtml("toggle-champ", hudState.champ_select_hud_enabled, "显示或隐藏选人 HUD", false, "cx-sw--sm")}
            </div>
            <div class="cx-wire">
              <div class="cx-wire-screen cx-scene cx-scene--champ">
                <div class="cx-scene-client">
                  <span class="cx-scene-pick is-on"><i></i></span>
                  <span class="cx-scene-pick"><i></i></span>
                  <span class="cx-scene-pick"><i></i></span>
                  <span class="cx-scene-pick"><i></i></span>
                  <span class="cx-scene-pick"><i></i></span>
                </div>
                <div class="cx-scene-hud cx-scene-hud--champ">
                  <div class="cx-scene-hero">
                    <span class="cx-scene-ava"></span>
                    <span class="cx-scene-hero-lines"><i></i><i></i></span>
                  </div>
                  <div class="cx-scene-rows">
                    <span class="cx-scene-row"><i></i><span></span><b></b></span>
                    <span class="cx-scene-row"><i></i><span></span><b></b></span>
                    <span class="cx-scene-row"><i></i><span></span><b></b></span>
                    <span class="cx-scene-row"><i></i><span></span><b></b></span>
                  </div>
                </div>
              </div>
            </div>
            <div class="cx-portal-foot">
              <button type="button" class="cx-trigger" data-action="preview-champ">预览 <span aria-hidden="true">›</span></button>
            </div>
          </section>

          <section class="cx-portal${hudState.card_hud_enabled ? " is-hot" : ""}">
            <div class="cx-portal-top">
              <div class="cx-portal-title">
                <span class="cx-portal-code">02 // AUGMENT</span>
                <span class="cx-portal-name">海克斯推荐</span>
              </div>
              ${switchHtml("toggle-card", hudState.card_hud_enabled, "显示或隐藏海克斯 HUD", false, "cx-sw--sm")}
            </div>
            <div class="cx-wire">
              <div class="cx-wire-screen cx-scene cx-scene--aug">
                <div class="cx-scene-aug-hud">
                  <span class="cx-scene-aug-rank">S</span>
                  <span class="cx-scene-aug-meter"><i style="width:88%"></i></span>
                  <span class="cx-scene-aug-meter"><i style="width:66%"></i></span>
                  <span class="cx-scene-aug-meter"><i style="width:52%"></i></span>
                </div>
                <div class="cx-scene-aug-cards">
                  <div class="cx-scene-aug-card is-top">
                    <span class="cx-scene-gem cx-scene-gem--s">S</span>
                    <span class="cx-scene-aug-lines"><i></i><i></i></span>
                    <em>51%</em>
                  </div>
                  <div class="cx-scene-aug-card">
                    <span class="cx-scene-gem cx-scene-gem--a">A</span>
                    <span class="cx-scene-aug-lines"><i></i><i></i></span>
                    <em>50%</em>
                  </div>
                  <div class="cx-scene-aug-card">
                    <span class="cx-scene-gem cx-scene-gem--b">B</span>
                    <span class="cx-scene-aug-lines"><i></i><i></i></span>
                    <em>47%</em>
                  </div>
                </div>
              </div>
            </div>
            <div class="cx-portal-foot">
              <div class="cx-portal-meta cx-portal-meta--ai">
                <span>AI 建议</span>
                ${switchHtml("toggle-ai", ai.enabled, ai.title, busy, "cx-sw--sm")}
              </div>
              <button type="button" class="cx-trigger" data-action="preview-hex">预览 <span aria-hidden="true">›</span></button>
            </div>
          </section>

          <section class="cx-portal${hudState.item_hud_enabled ? " is-hot" : ""}">
            <div class="cx-portal-top">
              <div class="cx-portal-title">
                <span class="cx-portal-code">03 // BUILD</span>
                <span class="cx-portal-name">出装推荐</span>
              </div>
              ${switchHtml("toggle-item", hudState.item_hud_enabled, "显示或隐藏装备 HUD", false, "cx-sw--sm")}
            </div>
            <div class="cx-wire">
              <div class="cx-wire-screen cx-scene cx-scene--build">
                <div class="cx-scene-shop">
                  <span class="cx-scene-item"><i></i></span>
                  <span class="cx-scene-item"><i></i></span>
                  <span class="cx-scene-item"><i></i></span>
                  <span class="cx-scene-item"><i></i></span>
                  <span class="cx-scene-item"><i></i></span>
                  <span class="cx-scene-item"><i></i></span>
                  <span class="cx-scene-item"><i></i></span>
                  <span class="cx-scene-item"><i></i></span>
                </div>
                <div class="cx-scene-hud cx-scene-hud--build">
                  <div class="cx-scene-hero">
                    <span class="cx-scene-ava"></span>
                    <span class="cx-scene-hero-lines"><i></i><i></i></span>
                  </div>
                  <div class="cx-scene-chain">
                    <span class="cx-scene-gem cx-scene-gem--s"></span>
                    <b>›</b>
                    <span class="cx-scene-gem cx-scene-gem--a"></span>
                    <b>›</b>
                    <span class="cx-scene-gem cx-scene-gem--b"></span>
                  </div>
                  <div class="cx-scene-stat"><span><i style="width:78%"></i></span><em>56%</em></div>
                  <div class="cx-scene-stat"><span><i style="width:54%"></i></span><em>54%</em></div>
                </div>
              </div>
            </div>
            <div class="cx-portal-foot">
              <button type="button" class="cx-trigger" data-action="preview-item">预览 <span aria-hidden="true">›</span></button>
            </div>
          </section>
        </div>

        <div class="cx-dock">
          <div class="cx-dock-seg" role="group" aria-label="数据源" title="${esc(sourceTitle)}">
            <button type="button" class="cx-dock-seg-btn${unified === "aramhex" ? " is-active" : ""}" data-src="aramhex" aria-pressed="${String(unified === "aramhex")}">aramhex-data</button>
            <button type="button" class="cx-dock-seg-btn${unified === "tencent" ? " is-active" : ""}" data-src="tencent" aria-pressed="${String(unified === "tencent")}">腾讯国服</button>
          </div>
          <button type="button" class="cx-dock-btn" data-jump="data" title="查看双源对比">${uiIcon("data")}<span>数据对比</span></button>
          <button type="button" class="cx-dock-btn" data-action="check-sync"${syncBusy ? " disabled" : ""} title="检查两源数据更新">${uiIcon("refresh")}<span>${syncBusy ? "更新中…" : "更新数据"}</span></button>
          <span class="cx-dock-sep" aria-hidden="true"></span>
          <button type="button" class="cx-dock-btn" id="btn-open-ai" data-action="open-ai" title="配置 AI 建议">${uiIcon("ai")}<span>AI 设置</span></button>
          <span class="cx-dock-sep" aria-hidden="true"></span>
          <div class="cx-theme-rings" role="group" aria-label="外观主题">${themeRingButtonsHtml()}</div>
        </div>
      </div>`;
  }

  function aramMetaText(): string {
    const hasError = Boolean(status.bundle_error?.trim());
    if (status.bundle_ready) {
      return `版本 v${status.patch ?? "-"} · ${formatNumber(status.hero_count)} 英雄 / ${formatNumber(status.augment_count)} 符文 · 上次检查 ${lastCheckedAt}${hasError ? " · 最近更新失败" : ""}`;
    }
    if (hasError) return `最近更新失败 · 上次检查 ${lastCheckedAt}`;
    return `同步中 · 上次检查 ${lastCheckedAt}`;
  }

  function tencentMetaText(): string {
    const hasError = Boolean(status.tencent_error?.trim());
    if (status.tencent_ready) {
      return `数据日期 ${status.tencent_date ?? "-"} · ${formatNumber(status.tencent_hero_count)} 英雄全榜 · 日更${hasError ? " · 最近更新失败" : ""}`;
    }
    if (hasError) return `最近更新失败 · 上次检查 ${lastCheckedAt}`;
    return `尚未同步 · 上次检查 ${lastCheckedAt}`;
  }

  function renderDataCanvas(): string {
    const unified = unifiedSource();
    const compareHero = compareView?.hero_name;
    const path = status.portable_root || boot.portable_root;
    const aramhexError = status.bundle_error?.trim();
    const tencentError = status.tencent_error?.trim();
    const actions = `
      <button type="button" class="cx-btn" data-action="open-cache">${uiIcon("folder")}<span>打开缓存目录</span></button>
      <button type="button" class="cx-btn cx-btn--primary" data-action="check-sync"${syncBusy ? " disabled" : ""}>${uiIcon("refresh")}<span>${syncBusy ? "更新中…" : "检查更新"}</span></button>`;
    return `
      <div class="cx-page cx-page--sub cx-page--data">
        ${subheadHtml("DATA // SOURCES", "数据对比", "启动时和每 6 小时自动检查更新，共用本地缓存。", actions)}
        <div class="cx-subbody cx-subbody--data">
      <div class="cx-source-grid">
        <button type="button" class="cx-source-card${unified === "aramhex" ? " is-active" : ""}" data-src="aramhex">
          <span class="cx-source-mark">A</span>
          <span class="cx-source-main">
            <span class="cx-source-head">
              <strong class="num">aramhex-data</strong>
              ${unified === "aramhex" ? '<em class="cx-source-status">当前使用</em>' : '<em class="cx-source-switch">切换到此源</em>'}
            </span>
            <span class="cx-source-meta ellipsis" title="${esc(aramMetaText())}">${esc(aramMetaText())}</span>
            ${
              aramhexError
                ? `<span class="cx-source-desc is-err ellipsis" title="${esc(aramhexError)}">${esc(aramhexError)}</span>`
                : '<span class="cx-source-desc">前 5% 高分段数据，作为主数据源。</span>'
            }
          </span>
        </button>
        <button type="button" class="cx-source-card${unified === "tencent" ? " is-active" : ""}" data-src="tencent">
          <span class="cx-source-mark cx-source-mark--alt">腾</span>
          <span class="cx-source-main">
            <span class="cx-source-head">
              <strong>腾讯国服</strong>
              ${unified === "tencent" ? '<em class="cx-source-status">当前使用</em>' : '<em class="cx-source-switch">切换到此源</em>'}
            </span>
            <span class="cx-source-meta ellipsis" title="${esc(tencentMetaText())}">${esc(tencentMetaText())}</span>
            ${
              tencentError
                ? `<span class="cx-source-desc is-err ellipsis" title="${esc(tencentError)}">${esc(tencentError)}</span>`
                : '<span class="cx-source-desc">国服公开榜单，作为第二数据源。</span>'
            }
          </span>
        </button>
      </div>

      <section class="cx-panel cx-compare-panel">
        <div class="cx-compare-head">
          <div class="cx-compare-title">
            <h2>双源装备对比</h2>
            <span class="cx-hero-chip" data-cmp-hero${compareHero ? "" : " hidden"}>${compareHero ? `最近对局：${esc(compareHero)}` : ""}</span>
          </div>
          <div class="cx-compare-tools">
            <span class="cx-compare-note">点击上方卡片切换数据源</span>
            <button type="button" class="cx-btn cx-btn--sm cx-refresh-btn" data-action="cmp-refresh"${compareLoading ? " disabled" : ""}>
              ${uiIcon("refresh")}
              <span data-refresh-label>${compareLoading ? "读取中…" : compareHero ? "重新读取" : "读取最近对局"}</span>
            </button>
          </div>
        </div>
        <div class="cx-cmp-body" id="data-compare-body"></div>
      </section>

      <footer class="cx-data-foot">
        <span class="cx-data-path ellipsis" title="缓存目录"><em>缓存目录</em><span class="num ellipsis">${esc(path)}</span></span>
        <span class="cx-theme-picker">
          <em>外观主题</em>
          <span class="cx-theme-group cx-theme-rings" id="theme-row" role="group" aria-label="切换外观主题">${themeRingButtonsHtml()}</span>
        </span>
      </footer>
        </div>
      </div>`;
  }

  function renderCompareBody(): void {
    const body = canvasEl.querySelector<HTMLDivElement>("#data-compare-body");
    if (!body) return;
    if (compareLoading) {
      body.innerHTML = `
        <div class="cx-cmp-state">
          <span class="cx-state-tag">读取中…</span>
          <span class="cx-cmp-msg">正在读取最近对局英雄的双源装备数据。</span>
        </div>`;
      return;
    }
    if (compareError) {
      body.innerHTML = `
        <div class="cx-cmp-state">
          <span class="cx-state-tag is-err">加载失败</span>
          <span class="cx-cmp-msg">${esc(compareError)}</span>
          <span class="cx-cmp-hint">可以点击右上角「读取最近对局」重试。</span>
        </div>`;
      return;
    }
    if (!compareView || !compareView.hero_name) {
      body.innerHTML = `
        <div class="cx-cmp-state">
          <span class="cx-empty-icon">${uiIcon("data")}</span>
          <strong class="cx-cmp-empty-title">还没有最近对局数据</strong>
          <span class="cx-cmp-msg">进行一局海克斯大乱斗后，这里会并排显示两个数据源的出装差异。也可以点击右上角「读取最近对局」查询。</span>
        </div>`;
      return;
    }
    const activeSource = unifiedSource();
    const sources: Array<{ key: ItemDataSource; fallback: string; payload: ItemHudPayload | null }> = [
      { key: "aramhex", fallback: "aramhex-data", payload: compareView.aramhex },
      { key: "tencent", fallback: "腾讯国服", payload: compareView.tencent },
    ];
    const colClass = (key: ItemDataSource): string => (activeSource === key ? "is-active" : "");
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
            : [payload.data_date, payload.band_label].filter((part) => part.trim() !== "").join(" · ") || "—";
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
      <div class="cx-cmp-scroll">
        <table class="cx-cmp-table num">
          <colgroup><col class="cx-cmp-col-dim" /><col /><col /></colgroup>
          <thead>
            <tr><th>维度</th>${head}</tr>
          </thead>
          <tbody>
            <tr><th class="cx-cmp-rowhead">数据口径</th>${metaRow}</tr>
            <tr><th class="cx-cmp-rowhead">核心路线</th>${coreRow}</tr>
            <tr><th class="cx-cmp-rowhead">单件 Top 5</th>${topRow}</tr>
          </tbody>
        </table>
      </div>`;
  }

  function compareFlags(item: { low_sample: boolean; low_share: boolean }): string {
    const flags: string[] = [];
    if (item.low_sample) flags.push('<span class="cx-flag">低样本</span>');
    if (item.low_share) flags.push('<span class="cx-flag">低占比</span>');
    return flags.join("");
  }

  function renderCompareCores(payload: ItemHudPayload | null): string {
    if (!payload) return '<span class="cx-empty-tag">暂无数据</span>';
    if (payload.syncing) return '<span class="cx-empty-tag">同步中…</span>';
    if (payload.cores.length === 0) return '<span class="cx-empty-tag">暂无核心路线</span>';
    return payload.cores
      .slice(0, 3)
      .map((core: ItemHudCoreRow) => {
        const names = core.items.join(" › ");
        const meta = secondaryMetric(core);
        return `
          <div class="cx-cmp-item">
            <span class="cx-cmp-rank num">${core.rank}.</span>
            <span class="cx-cmp-icons">${core.items.slice(0, 3).map((name) => itemIcon(name, "xs")).join("")}</span>
            <span class="cx-cmp-names ellipsis" title="${esc(names)} · ${esc(meta)}">${esc(names)}</span>
            ${compareFlags(core)}
            <strong class="cx-cmp-wr num">${pct(core.win_rate, 1)}</strong>
          </div>`;
      })
      .join("");
  }

  function renderCompareTop(payload: ItemHudPayload | null): string {
    if (!payload) return '<span class="cx-empty-tag">暂无数据</span>';
    if (payload.syncing) return '<span class="cx-empty-tag">同步中…</span>';
    if (payload.top10.length === 0) return '<span class="cx-empty-tag">暂无单件数据</span>';
    return payload.top10
      .slice(0, 5)
      .map((item: ItemHudTopItem) => {
        const meta = secondaryMetric(item);
        return `
          <div class="cx-cmp-item">
            <span class="cx-cmp-rank num">${item.rank}.</span>
            <span class="cx-cmp-icons">${itemIcon(item.name, "xs")}</span>
            <span class="cx-cmp-names ellipsis" title="${esc(item.name)} · ${esc(meta)}">${esc(item.name)}</span>
            ${compareFlags(item)}
            <strong class="cx-cmp-wr num">${pct(item.win_rate, 1)}</strong>
          </div>`;
      })
      .join("");
  }

  function updateCompareChrome(): void {
    const heroEl = canvasEl.querySelector<HTMLElement>("[data-cmp-hero]");
    if (heroEl) {
      if (compareView?.hero_name) {
        heroEl.hidden = false;
        heroEl.textContent = `最近对局：${compareView.hero_name}`;
      } else {
        heroEl.hidden = true;
        heroEl.textContent = "";
      }
    }
    canvasEl
      .querySelectorAll<HTMLButtonElement>('.cx-refresh-btn[data-action="cmp-refresh"]')
      .forEach((btn) => {
        btn.disabled = compareLoading;
        const label = btn.querySelector<HTMLElement>("[data-refresh-label]");
        if (label) {
          label.textContent = compareLoading
            ? "读取中…"
            : compareView?.hero_name
              ? "重新读取"
              : "读取最近对局";
        }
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
    shellEl.dataset.stage = stage;
    if (stage === "overview") {
      canvasEl.innerHTML = renderOverviewCanvas();
    } else {
      canvasEl.innerHTML = renderDataCanvas();
      renderCompareBody();
      renderThemes();
    }
  }

  function renderThemes(): void {
    canvasEl.querySelectorAll<HTMLElement>("[data-theme-id]").forEach((btn) => {
      const active = btn.dataset.themeId === currentTheme;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });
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
      title = "AI 建议已开启，但尚未填写配置";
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
    disabled = false,
    extraClass = "",
  ): string {
    return `<button type="button" role="switch" aria-checked="${String(checked)}" aria-label="${esc(title)}" title="${esc(title)}" class="cx-sw${extraClass ? ` ${extraClass}` : ""}" data-action="${action}"${disabled ? " disabled" : ""}></button>`;
  }

  function updateAiButtons(): void {
    saveAiBtn.disabled = saveBusy || testBusy;
    testAiBtn.disabled = saveBusy || testBusy;
    saveAiBtn.textContent = saveBusy ? "保存中…" : "保存";
    testAiBtn.textContent = testBusy ? "测试中…" : "测试连接";
  }

  function renderAiOverview(): void {
    swAiModalEnabled.setAttribute("aria-checked", String(draft.enabled));
    updateAiButtons();
    if (aiModalOpen) return;
    if (stage === "overview") {
      renderCanvas();
    }
  }

  function renderAll(): void {
    renderCanvas();
    renderMasterAndStatus();
    updateAiButtons();
  }

  function switchStage(next: Stage): void {
    stage = next;
    shellEl.dataset.stage = stage;
    renderCanvas();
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
      modelDdEl.innerHTML = `<div class="cx-model-msg">${
        canFetchModelsFor(profile)
          ? "点「拉取模型」或直接输入"
          : "填好地址和密钥后可拉取"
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
              <button type="button" class="cx-model-opt" data-pick-model="${esc(m)}">
                <span class="ellipsis">${esc(m)}</span>
                ${m === profile.model ? '<span class="cx-tag">当前</span>' : ""}
              </button>
            `,
          )
          .join("")
      : '<div class="cx-model-msg">无匹配模型</div>';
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
    fetchModelsBtn.textContent = modelsBusy ? "拉取中…" : "拉取模型";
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
          profile ? "请先填写模型名称再启用。" : "请先填写 AI 配置。",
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
      setTestBox(`已获取 ${models.length} 个模型`, "idle");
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
      showFeedback(`已切换数据源：${sourceLabel(next)}`, "ok");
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
        showFeedback(`正在预览装备 HUD（${hudState.item_source === "aramhex" ? "aramhex" : "腾讯"}）`);
      })
      .catch((error) => {
        showFeedback(messageOf(error), "err");
      });
  }

  async function toggleMaster(): Promise<void> {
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
  }

  function handleCanvasAction(action: string): void {
    switch (action) {
      case "master-toggle":
        void toggleMaster();
        break;
      case "open-ai":
        openAiModal();
        break;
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
      case "cmp-refresh":
        void loadCompare();
        break;
      default:
        break;
    }
  }

  canvasEl.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const jump = target.closest<HTMLElement>("[data-jump]");
    const jumpStage = jump?.dataset.jump;
    if (jumpStage === "overview" || jumpStage === "data") {
      switchStage(jumpStage);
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
    const actionEl = target.closest<HTMLElement>("[data-action]");
    if (actionEl?.dataset.action) {
      handleCanvasAction(actionEl.dataset.action);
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

  swAiModalEnabled.addEventListener("click", () => {
    if (saveBusy || testBusy) return;
    draft.enabled = !draft.enabled;
    renderAiOverview();
    updateAiButtons();
  });

  closeAiBtn.addEventListener("click", () => {
    closeAiModal();
  });
  aiModalEl.addEventListener("click", (event) => {
    if (event.target === aiModalEl) closeAiModal();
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
    setTestBox("保存后会清除已保存的密钥。", "idle");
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
    if (!target.closest(".cx-model-combo")) closeModelDropdown();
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
  await api.showMainWindow();
}
