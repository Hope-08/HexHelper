import { listen } from "@tauri-apps/api/event";
import { api, eventNames } from "./api";
import {
  applyTheme,
  esc,
  formatNumber,
  loadSavedTheme,
  protocolLabel,
  recordShortcutFromEvent,
  requireElement,
  showToast,
} from "./dom";
import type {
  AppNoticePayload,
  Bootstrap,
  HotkeyConfig,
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
  hotkeys: HotkeyConfig;
}

const PROTOCOLS: Protocol[] = [
  "openai_chat",
  "openai_responses",
  "anthropic",
  "gemini",
  "ollama",
];

const EFFORTS: Array<{ value: ReasoningEffort | ""; label: string }> = [
  { value: "", label: "default" },
  { value: "none", label: "none" },
  { value: "low", label: "low" },
  { value: "medium", label: "medium" },
  { value: "high", label: "high" },
  { value: "xhigh", label: "xhigh" },
  { value: "max", label: "max" },
];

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

const THEMES: Array<{
  id: ProjectTheme;
  label: string;
  code: string;
  grad: string;
  glow: string;
}> = [
  {
    id: "eclipse",
    label: "源计划：净化",
    code: "VAYNE // 01",
    grad: "linear-gradient(90deg, rgba(192,38,211,0.18), #C026D3 45%, #F5E1FF 78%, #7C3AED)",
    glow: "rgba(192,38,211,0.85)",
  },
  {
    id: "pyre",
    label: "源计划：林",
    code: "YI // 02",
    grad: "linear-gradient(90deg, rgba(255,75,31,0.18), #FF4B1F 45%, #FFF1E6 78%, #FF8A1E)",
    glow: "rgba(255,75,31,0.85)",
  },
  {
    id: "frost",
    label: "源计划：联合",
    code: "ASHE // 03",
    grad: "linear-gradient(90deg, rgba(0,229,255,0.18), #00E5FF 45%, #ECFEFF 78%, #38F9D7)",
    glow: "rgba(0,229,255,0.85)",
  },
];

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function nowTimeHm(): string {
  const now = new Date();
  const hh = String(now.getHours()).padStart(2, "0");
  const mm = String(now.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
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
    hotkeys: { ...view.hotkeys },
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
    hotkeys: { ...draft.hotkeys },
  };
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
  let saveBusy = false;
  let testBusy = false;
  let syncBusy = false;
  let modelsBusy = false;
  let modelsDropdownOpen = false;
  let showApiKey = false;
  let lastCheckedAt = nowTimeHm();
  let recordingKey: "trigger_analyze" | "toggle_visibility" | null = null;
  let connMsg: { text: string; kind: "success" | "error" | "info" } | null = null;

  // 按配置名称缓存拉取回来的模型列表
  const fetchedModels = new Map<string, string[]>();

  root.innerHTML = `
    <div class="control-stage-scaler" id="control-scaler">
      <div class="win-shell">
      <div class="chassis-splash" aria-hidden="true">
        <div class="splash-layer splash-eclipse"></div>
        <div class="splash-layer splash-pyre"></div>
        <div class="splash-layer splash-frost"></div>
      </div>
      <div class="chassis-vignette" aria-hidden="true"></div>
      <div class="chassis-bg-grid" aria-hidden="true"></div>
      <div class="chassis-laser-rail" aria-hidden="true"></div>

      <div class="win-titlebar" data-tauri-drag-region>
        <div class="win-drag-area" data-tauri-drag-region>
          <span class="sys-telemetry" data-tauri-drag-region>
            <span class="sys-slash">///</span> PROJECT :: HEX-OS <span class="sys-sep">|</span> ARAM MAYHEM TACTICAL OVERLAY
          </span>
        </div>
        <div class="win-controls">
          <button type="button" id="btn-win-min" class="win-ctrl-btn" title="最小化">
            <svg aria-hidden="true" width="11" height="11" viewBox="0 0 12 12"><line x1="2" y1="6" x2="10" y2="6" stroke="currentColor" stroke-width="1.4"/></svg>
          </button>
          <button type="button" id="btn-win-close" class="win-ctrl-btn is-close" title="缩进系统托盘">
            <svg aria-hidden="true" width="11" height="11" viewBox="0 0 12 12"><line x1="2.5" y1="2.5" x2="9.5" y2="9.5" stroke="currentColor" stroke-width="1.4"/><line x1="9.5" y1="2.5" x2="2.5" y2="9.5" stroke="currentColor" stroke-width="1.4"/></svg>
          </button>
        </div>
      </div>

      <div class="win-body">
        <section class="top-block">
          <div class="top-row">
            <div class="brand-left">
              <div class="logo-box" aria-hidden="true">
                <svg width="22" height="22" viewBox="0 0 24 24" fill="none">
                  <polygon points="12,1.5 22.5,12 12,22.5 1.5,12" stroke="url(#projGrad)" stroke-width="1.7" fill="rgba(255,255,255,0.03)"/>
                  <polygon points="12,5.5 18.5,12 12,18.5 5.5,12" stroke="rgba(241,245,249,0.38)" stroke-width="1"/>
                  <polygon points="12,8 16,12 12,16 8,12" fill="url(#projGrad)"/>
                  <defs>
                    <linearGradient id="projGrad" x1="2" y1="2" x2="22" y2="22">
                      <stop offset="0%" stop-color="var(--accent-start)"/>
                      <stop offset="100%" stop-color="var(--accent-end)"/>
                    </linearGradient>
                  </defs>
                </svg>
              </div>
              <div class="brand-meta">
                <div class="brand-title-line">
                  <span class="brand-name">HexHelper</span>
                  <span id="patch-badge" class="patch-chip"></span>
                </div>
                <span id="watcher-pill" class="watcher-pill">
                  <span id="watcher-dot" class="status-dot"></span>
                  <span id="watcher-label"></span>
                </span>
              </div>
            </div>
            <div class="top-right-actions">
              <div class="switch-group">
                <span class="switch-label">自动识卡</span>
                <button type="button" id="sw-auto-detect" class="switch-track" role="switch" aria-checked="true">
                  <span class="switch-thumb"></span>
                </button>
              </div>
              <button type="button" id="btn-preview-hud" class="btn-ghost sm">
                <span class="btn-glyph" aria-hidden="true">◈</span> 预览悬浮条
              </button>
            </div>
          </div>
          <div class="tip-strip">
            <span class="tip-tag">SYS</span>
            <span>英雄联盟需设为 <strong>无边框</strong> 或 <strong>窗口化</strong> · 点右上角 × 会缩进系统托盘继续后台守望</span>
          </div>
        </section>

        <section id="theme-row" class="theme-grid"></section>

        <section class="b-card is-primary">
          <span class="hud-corner tl" aria-hidden="true"></span>
          <span class="hud-corner tr" aria-hidden="true"></span>
          <span class="hud-corner bl" aria-hidden="true"></span>
          <span class="hud-corner br" aria-hidden="true"></span>
          <div class="b-card-head">
            <div class="b-title-group">
              <span class="b-title-bar" aria-hidden="true"></span>
              <span class="b-title">AI 选卡顾问</span>
              <span class="b-code">TACTICAL CORE</span>
              <span class="optional-pill">选配 · 不填密钥也能用本地大数据</span>
            </div>
            <div class="switch-group">
              <span class="switch-label">开启 AI 建议</span>
              <button type="button" id="sw-ai-enabled" class="switch-track" role="switch" aria-checked="true">
                <span class="switch-thumb"></span>
              </button>
            </div>
          </div>

          <div id="prof-form"></div>

          <div class="b-card-foot">
            <button type="button" id="btn-save" class="btn-cta">保存设置</button>
            <button type="button" id="btn-test" class="btn-ghost">测试连接</button>
            <span id="conn-msg" class="conn-msg hidden"></span>
          </div>
        </section>

        <section class="bottom-grid">
          <div class="b-card">
            <span class="hud-corner tl" aria-hidden="true"></span>
            <span class="hud-corner br" aria-hidden="true"></span>
            <div class="b-mini-head">
              <span class="b-mini-title">兜底快捷键</span>
              <span class="b-code">HOTKEYS</span>
            </div>
            <div id="hk-list" class="hk-list"></div>
          </div>

          <div class="b-card sync-card">
            <span class="hud-corner tl" aria-hidden="true"></span>
            <span class="hud-corner br" aria-hidden="true"></span>
            <div class="sync-head">
              <span class="b-mini-title">胜率库自动更新</span>
              <span class="dim-note">每 6 小时静默检查</span>
            </div>
            <div id="sync-summary" class="sync-summary"></div>
            <div class="sync-foot">
              <span id="sync-time" class="sync-time"></span>
              <button type="button" id="btn-check-sync" class="btn-ghost xs">立即检查更新</button>
            </div>
          </div>
        </section>
      </div>
      </div>
    </div>
  `;

  const controlScalerEl = requireElement<HTMLDivElement>("#control-scaler", root);
  function fitControlScale(): void {
    const baseWidth = controlScalerEl.offsetWidth;
    const baseHeight = controlScalerEl.offsetHeight;
    if (baseWidth <= 0 || baseHeight <= 0) return;
    const scale = Math.min(window.innerWidth / baseWidth, window.innerHeight / baseHeight);
    controlScalerEl.style.transform = Math.abs(scale - 1) < 0.001 ? "none" : `scale(${scale})`;
  }
  fitControlScale();
  window.addEventListener("resize", fitControlScale);

  const winMinBtn = requireElement<HTMLButtonElement>("#btn-win-min", root);
  const winCloseBtn = requireElement<HTMLButtonElement>("#btn-win-close", root);
  const patchBadgeEl = requireElement<HTMLSpanElement>("#patch-badge", root);
  const watcherPillEl = requireElement<HTMLSpanElement>("#watcher-pill", root);
  const watcherDotEl = requireElement<HTMLSpanElement>("#watcher-dot", root);
  const watcherLabelEl = requireElement<HTMLSpanElement>("#watcher-label", root);
  const swAutoDetect = requireElement<HTMLButtonElement>("#sw-auto-detect", root);
  const previewBtn = requireElement<HTMLButtonElement>("#btn-preview-hud", root);
  const themeRowEl = requireElement<HTMLDivElement>("#theme-row", root);
  const swAiEnabled = requireElement<HTMLButtonElement>("#sw-ai-enabled", root);
  const profFormEl = requireElement<HTMLDivElement>("#prof-form", root);
  const saveBtn = requireElement<HTMLButtonElement>("#btn-save", root);
  const testBtn = requireElement<HTMLButtonElement>("#btn-test", root);
  const connMsgEl = requireElement<HTMLSpanElement>("#conn-msg", root);
  const hkListEl = requireElement<HTMLDivElement>("#hk-list", root);
  const syncSummaryEl = requireElement<HTMLDivElement>("#sync-summary", root);
  const syncTimeEl = requireElement<HTMLSpanElement>("#sync-time", root);
  const checkSyncBtn = requireElement<HTMLButtonElement>("#btn-check-sync", root);

  function activeProfileIndex(): number {
    if (draft.profiles.length === 0) return -1;
    const idx = draft.profiles.findIndex((p) => p.name === draft.active_profile);
    return idx >= 0 ? idx : 0;
  }

  function currentProfile(): DraftProfile | null {
    const idx = activeProfileIndex();
    return idx >= 0 ? draft.profiles[idx] : null;
  }

  function renderTopAndSync(): void {
    patchBadgeEl.textContent = status.patch ? status.patch : "同步中";
    watcherDotEl.dataset.state = watcher.state;
    watcherPillEl.dataset.state = watcher.state;
    watcherLabelEl.textContent = watcher.label;

    swAutoDetect.classList.toggle("on", draft.auto_detect);
    swAutoDetect.setAttribute("aria-checked", String(draft.auto_detect));

    if (status.bundle_ready) {
      syncSummaryEl.innerHTML = `版本 <strong>${esc(status.patch ?? "-")}</strong> · ${formatNumber(
        status.hero_count,
      )} 英雄 / ${formatNumber(status.augment_count)} 海克斯`;
      syncTimeEl.textContent = `已是最新 · ${lastCheckedAt}`;
      syncTimeEl.className = "sync-time ok";
    } else {
      syncSummaryEl.textContent = status.bundle_error ?? "正在联网拉取最新胜率库…";
      syncTimeEl.textContent = "等待同步";
      syncTimeEl.className = "sync-time";
    }

    checkSyncBtn.disabled = syncBusy;
    checkSyncBtn.textContent = syncBusy ? "检查中…" : "立即检查更新";
  }

  function renderThemes(): void {
    themeRowEl.innerHTML = THEMES.map((item) => {
      const active = currentTheme === item.id;
      return `
        <button type="button" class="theme-card${active ? " active" : ""}" data-theme-id="${item.id}">
          <span class="theme-visor-row">
            <span class="theme-visor-bar" style="background:${item.grad};box-shadow:0 0 12px ${item.glow}"></span>
            <span class="theme-code">${esc(item.code)}</span>
          </span>
          <span class="theme-bottom-row">
            <span class="theme-name">${esc(item.label)}</span>
            ${active ? `<span class="theme-use-tag">ACTIVE</span>` : `<span class="theme-idle-tag">STANDBY</span>`}
          </span>
        </button>
      `;
    }).join("");
  }

  function renderModelDropdownItems(): string {
    const profile = currentProfile();
    if (!profile) return "";
    const allModels = fetchedModels.get(profile.name) ?? [];
    if (modelsBusy) {
      return `<div class="model-dd-empty">正在请求 /models 接口…</div>`;
    }
    if (allModels.length === 0) {
      return `<div class="model-dd-empty">点击右侧刷新按钮从接口拉取可用模型，或直接手填</div>`;
    }
    const q = profile.model.trim().toLowerCase();
    const exactMatch = allModels.some((m) => m.toLowerCase() === q);
    // 当输入框正好等于某个已选模型时展示全量列表，方便用户切换别的模型；否则按输入实时过滤
    const list = !q || exactMatch
      ? allModels
      : allModels.filter((m) => m.toLowerCase().includes(q));
    if (list.length === 0) {
      return `<div class="model-dd-empty">无匹配模型，可直接保留手动输入</div>`;
    }
    return list
      .slice(0, 80)
      .map(
        (m) => `
          <button type="button" class="model-dd-item${m === profile.model ? " active" : ""}" data-pick-model="${esc(m)}">
            <span>${esc(m)}</span>
            ${m === profile.model ? `<span class="dd-check">✓</span>` : ""}
          </button>
        `,
      )
      .join("");
  }

  function refreshModelDropdownDom(): void {
    const dd = profFormEl.querySelector<HTMLDivElement>("#model-dropdown");
    const toggleBtn = profFormEl.querySelector<HTMLButtonElement>("#btn-toggle-models");
    if (toggleBtn) toggleBtn.classList.toggle("is-open", modelsDropdownOpen);
    if (!dd) return;
    dd.classList.toggle("hidden", !modelsDropdownOpen);
    if (modelsDropdownOpen) {
      dd.innerHTML = renderModelDropdownItems();
    }
  }

  function renderAiSection(): void {
    swAiEnabled.classList.toggle("on", draft.enabled);
    swAiEnabled.setAttribute("aria-checked", String(draft.enabled));

    const idx = activeProfileIndex();
    const profile = currentProfile();
    if (!profile || idx < 0) {
      profFormEl.innerHTML = "";
      return;
    }
    const keyPlaceholder =
      profile.has_api_key && !profile.clear_api_key
        ? `已保存（${profile.api_key_masked}），留空不变`
        : "留空则免密钥使用本地大数据推荐";

    const protocolOptions = PROTOCOLS.map(
      (p) =>
        `<option value="${p}" ${p === profile.protocol ? "selected" : ""}>${esc(
          protocolLabel(p),
        )}</option>`,
    ).join("");

    const effortOptions = EFFORTS.map(
      (e) =>
        `<option value="${e.value}" ${e.value === profile.reasoning_effort ? "selected" : ""}>${esc(
          e.label,
        )}</option>`,
    ).join("");

    const cachedCount = fetchedModels.get(profile.name)?.length ?? 0;
    const canFetch = canFetchModelsFor(profile);
    const fetchDisabledTip =
      profile.protocol === "ollama"
        ? "请先填写接口地址（云端 Ollama 还需填写 API 密钥）"
        : "请先填写接口地址和 API 密钥后再拉取模型";

    profFormEl.innerHTML = `
      <div class="ai-grid">
        <label class="field-item">
          <span class="b-label">接口协议</span>
          <select class="b-select mono" name="protocol" data-field="protocol" data-idx="${idx}">
            <button type="button"><selectedcontent></selectedcontent></button>
            ${protocolOptions}
          </select>
        </label>

        <label class="field-item">
          <span class="b-label">接口地址</span>
          <input class="b-input mono" name="base_url" data-field="base_url" data-idx="${idx}" type="text" value="${esc(
            profile.base_url,
          )}" placeholder="例如 https://api.openai.com/v1 或 https://ollama.com" spellcheck="false" />
        </label>

        <div class="field-item span-2">
          <span class="b-label">API 密钥</span>
          <div class="field-shell">
            <input id="inp-api-key" class="shell-input mono" name="api_key" data-field="api_key_input" data-idx="${idx}" type="${
              showApiKey ? "text" : "password"
            }" value="${esc(profile.api_key_input)}" placeholder="${esc(
              keyPlaceholder,
            )}" autocomplete="off" spellcheck="false" />
            <div class="shell-tools">
              <button type="button" id="btn-eye-key" class="shell-icon-btn" title="${
                showApiKey ? "隐藏密钥" : "显示密钥"
              }">
                <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg>
              </button>
              ${
                profile.has_api_key && !profile.clear_api_key
                  ? `<button type="button" class="shell-text-btn" data-clear-key="${idx}" title="清除已保存密钥">清除</button>`
                  : ""
              }
            </div>
          </div>
        </div>

        <div class="field-item model-combo">
          <div class="label-row">
            <span class="b-label">模型名称</span>
            ${cachedCount > 0 ? `<span class="dim-note">已拉取 ${cachedCount} 个</span>` : ""}
          </div>
          <div class="field-shell">
            <input id="inp-model" class="shell-input mono" name="model" data-field="model" data-idx="${idx}" type="text" value="${esc(
              profile.model,
            )}" placeholder="${canFetch ? "输入或点右侧拉取模型" : "填完地址和密钥后可下拉选择"}" autocomplete="off" spellcheck="false" />
            <div class="shell-tools">
              <button type="button" id="btn-fetch-models" class="shell-icon-btn${modelsBusy ? " spinning" : ""}" title="${
                canFetch ? "从 /models 接口拉取模型列表" : fetchDisabledTip
              }" ${modelsBusy || !canFetch ? "disabled" : ""}>
                <svg aria-hidden="true" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="23 4 23 10 17 10"/><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"/></svg>
              </button>
              <button type="button" id="btn-toggle-models" class="shell-icon-btn${modelsDropdownOpen ? " is-open" : ""}" title="${
                canFetch ? "展开模型列表" : fetchDisabledTip
              }" ${!canFetch ? "disabled" : ""}>
                <svg aria-hidden="true" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"/></svg>
              </button>
            </div>
          </div>
          <div id="model-dropdown" class="model-dropdown${modelsDropdownOpen ? "" : " hidden"}">
            ${modelsDropdownOpen ? renderModelDropdownItems() : ""}
          </div>
        </div>

        <label class="field-item">
          <span class="b-label mono">reasoning_effort</span>
          <select class="b-select mono" name="reasoning_effort" data-field="reasoning_effort" data-idx="${idx}" title="不确定的模型保持 default（不传该参数）即可">
            <button type="button"><selectedcontent></selectedcontent></button>
            ${effortOptions}
          </select>
        </label>
      </div>
    `;

    saveBtn.disabled = saveBusy || testBusy;
    testBtn.disabled = saveBusy || testBusy;
    saveBtn.textContent = saveBusy ? "保存中…" : "保存设置";
    testBtn.textContent = testBusy ? "测试中…" : "测试连接";
    if (connMsg) {
      connMsgEl.textContent = connMsg.text;
      connMsgEl.dataset.kind = connMsg.kind;
      connMsgEl.classList.remove("hidden");
    } else {
      connMsgEl.classList.add("hidden");
    }
  }

  function renderHotkeys(): void {
    const analyzeText =
      recordingKey === "trigger_analyze" ? "请按键…" : draft.hotkeys.trigger_analyze;
    const visText =
      recordingKey === "toggle_visibility" ? "请按键…" : draft.hotkeys.toggle_visibility;

    hkListEl.innerHTML = `
      <div class="hk-row">
        <span class="hk-label">手动强刷识卡</span>
        <button type="button" class="keycap-box${
          recordingKey === "trigger_analyze" ? " recording" : ""
        }" data-hk="trigger_analyze">${esc(analyzeText)}</button>
      </div>
      <div class="hk-row">
        <span class="hk-label">紧急隐藏 / 显示</span>
        <button type="button" class="keycap-box${
          recordingKey === "toggle_visibility" ? " recording" : ""
        }" data-hk="toggle_visibility">${esc(visText)}</button>
      </div>
    `;
  }

  function renderAll(): void {
    renderTopAndSync();
    renderThemes();
    renderAiSection();
    renderHotkeys();
  }

  function syncModelToolsState(): void {
    const profile = currentProfile();
    if (!profile) return;
    const canFetch = canFetchModelsFor(profile);
    const tip =
      profile.protocol === "ollama"
        ? "请先填写接口地址（云端 Ollama 还需填写 API 密钥）"
        : "请先填写接口地址和 API 密钥后再拉取模型";
    const fetchBtn = profFormEl.querySelector<HTMLButtonElement>("#btn-fetch-models");
    const toggleBtn = profFormEl.querySelector<HTMLButtonElement>("#btn-toggle-models");
    const modelInput = profFormEl.querySelector<HTMLInputElement>("#inp-model");
    if (fetchBtn) {
      fetchBtn.disabled = modelsBusy || !canFetch;
      fetchBtn.title = canFetch ? "从 /models 接口拉取模型列表" : tip;
    }
    if (toggleBtn) {
      toggleBtn.disabled = !canFetch;
      toggleBtn.title = canFetch ? "展开模型列表" : tip;
    }
    if (modelInput) {
      modelInput.placeholder = canFetch
        ? "输入或点右侧拉取模型"
        : "填完地址和密钥后可下拉选择";
    }
    if (!canFetch && modelsDropdownOpen) {
      modelsDropdownOpen = false;
      refreshModelDropdownDom();
    }
  }

  async function fetchModelsForCurrent(openAfter: boolean): Promise<void> {
    const profile = currentProfile();
    if (!profile || modelsBusy) return;
    if (!canFetchModelsFor(profile)) {
      showToast("请先填写接口地址和 API 密钥", "error");
      return;
    }
    modelsBusy = true;
    if (openAfter) modelsDropdownOpen = true;
    renderAiSection();
    try {
      const models = await api.listModels({
        profile_name: profile.name,
        protocol: profile.protocol,
        base_url: profile.base_url.trim(),
        api_key: profile.api_key_input.trim() === "" ? null : profile.api_key_input.trim(),
      });
      fetchedModels.set(profile.name, models);
      modelsDropdownOpen = true;
      showToast(`已拉取 ${models.length} 个可用模型`);
    } catch (error) {
      modelsDropdownOpen = false;
      showToast(messageOf(error), "error");
    } finally {
      modelsBusy = false;
      renderAiSection();
    }
  }

  async function saveInternal(showOk: boolean): Promise<boolean> {
    saveBusy = true;
    connMsg = null;
    renderAiSection();
    try {
      const saved = await api.saveSettings(requestFromDraft(draft));
      settingsView = saved;
      draft = draftFromView(saved);
      if (showOk) {
        showToast("设置已保存并实时生效");
      }
      return true;
    } catch (error) {
      connMsg = { text: `保存失败：${messageOf(error)}`, kind: "error" };
      return false;
    } finally {
      saveBusy = false;
      renderAll();
    }
  }

  winMinBtn.addEventListener("click", () => {
    void api.minimizeMainWindow();
  });

  winCloseBtn.addEventListener("click", () => {
    void api.hideMainWindow();
  });

  swAutoDetect.addEventListener("click", async () => {
    const next = !draft.auto_detect;
    draft.auto_detect = next;
    renderTopAndSync();
    try {
      await api.setAutoDetect(next);
      showToast(`自动识卡已${next ? "开启" : "关闭"}`);
    } catch (error) {
      showToast(messageOf(error), "error");
    }
  });

  swAiEnabled.addEventListener("click", async () => {
    draft.enabled = !draft.enabled;
    renderAiSection();
    await saveInternal(false);
    showToast(`AI 选卡建议已${draft.enabled ? "开启" : "关闭"}`);
  });

  previewBtn.addEventListener("click", async () => {
    try {
      await api.previewHud();
    } catch (error) {
      showToast(messageOf(error), "error");
    }
  });

  themeRowEl.addEventListener("click", async (event) => {
    const btn = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-theme-id]");
    const next = btn?.dataset.themeId;
    if (next === "eclipse" || next === "pyre" || next === "frost") {
      currentTheme = next;
      applyTheme(next);
      renderThemes();
      try {
        await api.setHudTheme(next);
      } catch {
        // 同步到 hud 失败不阻断本地主题切换
      }
    }
  });

  profFormEl.addEventListener("input", (event) => {
    const target = event.target as HTMLInputElement | HTMLSelectElement;
    const field = target.dataset.field;
    const idx = Number(target.dataset.idx);
    if (!field || !Number.isInteger(idx) || idx < 0 || idx >= draft.profiles.length) return;
    const profile = draft.profiles[idx];
    switch (field) {
      case "model":
        profile.model = target.value;
        if (modelsDropdownOpen) refreshModelDropdownDom();
        break;
      case "base_url":
        profile.base_url = target.value;
        fetchedModels.delete(profile.name);
        syncModelToolsState();
        break;
      case "api_key_input":
        profile.api_key_input = target.value;
        if (target.value.trim() !== "") profile.clear_api_key = false;
        syncModelToolsState();
        break;
      default:
        break;
    }
  });

  profFormEl.addEventListener("change", (event) => {
    const target = event.target as HTMLInputElement | HTMLSelectElement;
    const field = target.dataset.field;
    const idx = Number(target.dataset.idx);
    if (!field || !Number.isInteger(idx) || idx < 0 || idx >= draft.profiles.length) return;
    const profile = draft.profiles[idx];
    if (field === "protocol") {
      profile.protocol = target.value as Protocol;
      fetchedModels.delete(profile.name);
      modelsDropdownOpen = false;
      renderAiSection();
    } else if (field === "reasoning_effort") {
      profile.reasoning_effort = target.value as ReasoningEffort | "";
    }
  });

  profFormEl.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    if (target.closest("#btn-fetch-models")) {
      void fetchModelsForCurrent(true);
      return;
    }
    if (target.closest("#btn-toggle-models")) {
      const profile = currentProfile();
      if (!profile || !canFetchModelsFor(profile)) return;
      if (!modelsDropdownOpen && !fetchedModels.has(profile.name)) {
        void fetchModelsForCurrent(true);
      } else {
        modelsDropdownOpen = !modelsDropdownOpen;
        refreshModelDropdownDom();
      }
      return;
    }
    const pickItem = target.closest<HTMLButtonElement>("[data-pick-model]");
    if (pickItem) {
      const profile = currentProfile();
      const chosen = pickItem.dataset.pickModel;
      if (profile && chosen) {
        profile.model = chosen;
        modelsDropdownOpen = false;
        renderAiSection();
      }
      return;
    }
    if (target.closest("#btn-eye-key")) {
      showApiKey = !showApiKey;
      const inp = profFormEl.querySelector<HTMLInputElement>("#inp-api-key");
      if (inp) inp.type = showApiKey ? "text" : "password";
      return;
    }
    const clearBtn = target.closest<HTMLButtonElement>("[data-clear-key]");
    if (clearBtn) {
      const idx = Number(clearBtn.dataset.clearKey);
      const prof = draft.profiles[idx];
      if (prof) {
        prof.clear_api_key = true;
        prof.api_key_input = "";
        fetchedModels.delete(prof.name);
        modelsDropdownOpen = false;
        renderAiSection();
      }
    }
  });

  // 点击外部收起模型下拉菜单
  document.addEventListener("click", (event) => {
    if (!modelsDropdownOpen) return;
    const target = event.target as HTMLElement;
    if (!target.closest(".model-combo")) {
      modelsDropdownOpen = false;
      refreshModelDropdownDom();
    }
  });

  saveBtn.addEventListener("click", () => {
    void saveInternal(true);
  });

  testBtn.addEventListener("click", async () => {
    if (saveBusy || testBusy) return;
    const ok = await saveInternal(false);
    if (!ok) return;
    testBusy = true;
    connMsg = null;
    renderAiSection();
    try {
      const res = await api.testLlmConnection();
      connMsg = {
        text: res.ok
          ? `✓ 连接成功 · ${res.elapsed_ms} ms`
          : res.message,
        kind: res.ok ? "success" : "error",
      };
    } catch (error) {
      connMsg = { text: `测试失败：${messageOf(error)}`, kind: "error" };
    } finally {
      testBusy = false;
      renderAiSection();
    }
  });

  hkListEl.addEventListener("click", (event) => {
    const btn = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-hk]");
    if (!btn) return;
    const key = btn.dataset.hk as "trigger_analyze" | "toggle_visibility";
    recordingKey = recordingKey === key ? null : key;
    renderHotkeys();
  });

  // 机械键帽即录即存：按完键立即保存并注册生效
  window.addEventListener("keydown", async (event) => {
    if (!recordingKey) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") {
      recordingKey = null;
      renderHotkeys();
      return;
    }
    const recorded = recordShortcutFromEvent(event);
    if (!recorded) return;
    const targetKey = recordingKey;
    const prevValue = draft.hotkeys[targetKey];
    draft.hotkeys[targetKey] = recorded;
    recordingKey = null;
    renderHotkeys();
    try {
      const saved = await api.saveHotkeys(draft.hotkeys);
      draft.hotkeys = saved;
      showToast(`快捷键已更新为 ${recorded}`);
    } catch (error) {
      draft.hotkeys[targetKey] = prevValue;
      showToast(messageOf(error), "error");
    } finally {
      renderHotkeys();
    }
  });

  checkSyncBtn.addEventListener("click", async () => {
    if (syncBusy) return;
    syncBusy = true;
    renderTopAndSync();
    try {
      const res = await api.checkSyncData(false);
      status = res.status;
      lastCheckedAt = nowTimeHm();
      showToast(res.message);
    } catch (error) {
      showToast(messageOf(error), "error");
    } finally {
      syncBusy = false;
      renderTopAndSync();
    }
  });

  await listen<WatcherStatusPayload>(eventNames.watcherStatus, (event) => {
    watcher = event.payload;
    draft.auto_detect = event.payload.auto_detect;
    renderTopAndSync();
  });

  await listen<StatusView>(eventNames.statusUpdated, (event) => {
    status = event.payload;
    watcher = event.payload.watcher;
    lastCheckedAt = nowTimeHm();
    renderTopAndSync();
  });

  await listen<AppNoticePayload>(eventNames.notice, (event) => {
    showToast(event.payload.message, "info");
  });

  renderAll();
}
