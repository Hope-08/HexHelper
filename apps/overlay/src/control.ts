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
}

function hudStateFromView(view: SettingsView): HudSettingsState {
  return {
    item_source: view.item_source,
    item_hud_mode: view.item_hud_mode,
    item_hud_enabled: view.item_hud_enabled,
    item_hud_always_show: view.item_hud_always_show,
    card_hud_enabled: view.card_hud_enabled,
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
  swatch: string;
}> = [
  { id: "eclipse", label: "源计划：净化", swatch: "#a855f7" },
  { id: "pyre", label: "源计划：林", swatch: "#f05a37" },
  { id: "frost", label: "源计划：联合", swatch: "#22c7e5" },
];

const AI_TEST_IDLE = "关闭 AI 仍可编辑配置和测试连接；未配置时，底栏会自动显示本地胜率推荐。";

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
  let compareOpen = false;
  let compareLoading = false;
  let compareError: string | null = null;
  let compareView: ItemComparisonView | null = null;
  let compareReqId = 0;
  let feedbackTimer: number | null = null;
  let lastFocus: HTMLElement | null = null;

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

        <div class="console-main" id="console-main">
          <header class="titlebar">
            <div class="tb-drag" data-tauri-drag-region>
              <span class="tb-wordmark" data-tauri-drag-region>PROJECT :: HEX-OS</span>
              <span class="tb-hint" data-tauri-drag-region>建议无边框/窗口化 · 点 × 缩至托盘</span>
            </div>
            <div class="win-controls">
              <button type="button" class="win-btn" id="btn-win-min" title="最小化" aria-label="最小化">
                <svg width="10" height="10" viewBox="0 0 10 10"><path d="M1.5 5H8.5" stroke="currentColor" stroke-width="1.2"/></svg>
              </button>
              <button type="button" class="win-btn" id="btn-win-max" title="最大化 / 还原" aria-label="最大化或还原">
                <svg width="10" height="10" viewBox="0 0 10 10" fill="none"><rect x="1.5" y="1.5" width="7" height="7" stroke="currentColor" stroke-width="1.15"/></svg>
              </button>
              <button type="button" class="win-btn" id="btn-win-close" title="隐藏至系统托盘继续后台守望" aria-label="隐藏至系统托盘">
                <svg width="10" height="10" viewBox="0 0 10 10"><path d="M2 2L8 8M8 2L2 8" stroke="currentColor" stroke-width="1.2"/></svg>
              </button>
            </div>
          </header>

          <section class="cmd-header" aria-label="总控与守望状态">
            <div class="brand-cluster">
              <span class="brand-mark" aria-hidden="true">
                <svg width="16" height="16" viewBox="0 0 20 20" fill="none">
                  <path d="M10 2L18 10L10 18L2 10L10 2Z" stroke="currentColor" stroke-width="1.6"/>
                  <path d="M10 6.5L13.5 10L10 13.5L6.5 10L10 6.5Z" fill="currentColor"/>
                </svg>
              </span>
              <div class="brand-stack">
                <div class="brand-row">
                  <span class="app-name">HexHelper</span>
                  <span class="patch-badge" id="patch-badge" title="当前知识库补丁版本"></span>
                </div>
                <div class="watch-pill" id="watcher-pill" title="">
                  <span class="dot" id="watcher-dot"></span>
                  <span class="ellipsis" id="watcher-text"></span>
                </div>
              </div>
            </div>

            <div class="feedback-slot" aria-live="polite">
              <span class="feedback-chip ellipsis" id="feedback-chip"></span>
            </div>

            <div class="master-wrap" id="master-wrap" data-paused="false" title="开启后只在海克斯大乱斗中生效：识别海克斯选卡并显示海克斯 HUD，打开商店时显示装备 HUD">
              <div class="master-labels">
                <div class="master-title">启用</div>
              </div>
              <button type="button" role="switch" aria-checked="true" aria-label="启用总开关" class="toggle lg" id="sw-auto-detect"></button>
            </div>
          </section>

          <div class="main-stage">
            <div class="panel-frame" id="panel-augment">
              <section class="panel-inner" aria-label="海克斯 HUD">
                <div class="panel-head">
                  <div class="panel-title-group">
                    <span class="panel-title">海克斯 HUD</span>
                    <span class="tag num" id="aug-source-tag" title="海克斯 HUD 固定使用 aramhex-data 单源，不受装备源切换影响">aramhex-data</span>
                  </div>
                  <button type="button" role="switch" aria-checked="true" aria-label="显示或隐藏海克斯 HUD" class="toggle" id="sw-card-hud"></button>
                </div>

                <button type="button" class="btn btn-full" id="btn-preview-hud">预览海克斯 HUD</button>

                <div class="divider"></div>

                <div class="ai-subblock" aria-label="AI 建议">
                  <div class="ai-head">
                    <div class="ai-title-wrap">
                      <span>AI 建议</span>
                      <span class="tag">可选</span>
                    </div>
                    <button type="button" role="switch" aria-checked="true" aria-label="启用 AI 建议" class="toggle" id="sw-ai-enabled"></button>
                  </div>

                  <div class="ai-recess">
                    <div class="ai-recess-top">
                      <span class="ai-state-left">
                        <span class="dot" id="ai-dot"></span>
                        <span id="ai-state-label">已启用</span>
                      </span>
                      <span class="ai-proto" id="ai-proto-label"></span>
                    </div>
                    <div class="ai-model-line num ellipsis" id="ai-model-label"></div>
                    <div class="ai-purpose">开启后在 HUD 底栏补充阵容与联动提示</div>
                  </div>

                  <button type="button" class="btn btn-full" id="btn-open-ai">配置 AI 建议</button>
                </div>
              </section>
            </div>

            <div class="panel-frame" id="panel-build">
              <section class="panel-inner" aria-label="装备 HUD">
                <div class="panel-head">
                  <div class="panel-title-group">
                    <span class="panel-title">装备 HUD</span>
                  </div>
                  <button type="button" role="switch" aria-checked="true" aria-label="显示或隐藏装备 HUD" class="toggle" id="sw-item-hud"></button>
                </div>

                <div class="always-row" id="always-row" data-active="false" title="开启后不依赖商店检测，持续展示">
                  <span class="always-label">始终显示装备 HUD</span>
                  <button type="button" role="switch" aria-checked="false" aria-label="始终显示装备 HUD" class="toggle" id="sw-item-always"></button>
                </div>

                <div class="ctrl-group">
                  <span class="ctrl-label">数据源</span>
                  <div class="segmented" id="seg-item-source" role="group" aria-label="装备数据源">
                    <button type="button" class="seg-btn num" data-source="aramhex" aria-pressed="true">aramhex-data · 前5%</button>
                    <button type="button" class="seg-btn" data-source="tencent" aria-pressed="false">腾讯国服 · 全分段</button>
                  </div>
                  <div class="criteria-line num" id="source-note"></div>
                </div>

                <div class="ctrl-group">
                  <span class="ctrl-label">HUD 尺寸</span>
                  <div class="segmented" id="seg-item-mode" role="group" aria-label="装备 HUD 尺寸">
                    <button type="button" class="seg-btn" data-mode="full" aria-pressed="true">完整 · 5套</button>
                    <button type="button" class="seg-btn" data-mode="compact" aria-pressed="false">紧凑 · 3套</button>
                  </div>
                </div>

                <div class="btn-row">
                  <button type="button" class="btn btn-primary" id="btn-open-compare">双源对照</button>
                  <button type="button" class="btn" id="btn-preview-item-hud">预览装备 HUD</button>
                </div>
              </section>
            </div>
          </div>

          <section class="sync-bar" aria-label="大数据更新">
            <div class="sync-top">
              <div class="sync-title-wrap">
                <span class="sync-title">大数据更新</span>
                <button type="button" class="help-icon" aria-label="自动更新规则说明">?</button>
                <div class="rule-popover" role="tooltip">
                  <div>• 每 6 小时自动检查更新；同步失败时保留旧缓存。</div>
                  <div>• 本地腾讯缓存未满 1 小时且覆盖全部英雄时，自动检查会跳过重复全量抓取。</div>
                  <div>• 点击「检查更新」会强制刷新腾讯国服；aramhex-data 只做轻量检查。</div>
                </div>
              </div>

              <div class="sync-right">
                <span class="last-check num" id="sync-time"></span>
                <button type="button" class="btn btn-sm" id="btn-check-sync">检查更新</button>
              </div>
            </div>

            <div class="sync-cards">
              <div class="src-card" id="src-aram-card" data-has-err="false" tabindex="0">
                <div class="src-left">
                  <span class="dot" id="aram-dot"></span>
                  <span class="src-name num">aramhex-data</span>
                  <span class="src-meta num ellipsis" id="aram-meta"></span>
                </div>
                <span class="tag" id="aram-tag"></span>
                <div class="src-err-popover" id="aram-err-popover"></div>
              </div>

              <div class="src-card" id="src-qq-card" data-has-err="false" tabindex="0">
                <div class="src-left">
                  <span class="dot" id="qq-dot"></span>
                  <span class="src-name">腾讯国服</span>
                  <span class="src-meta num ellipsis" id="qq-meta"></span>
                </div>
                <span class="tag" id="qq-tag"></span>
                <div class="src-err-popover" id="qq-err-popover"></div>
              </div>
            </div>
          </section>

          <section class="theme-bar" aria-label="外观主题">
            <span class="theme-label" title="同步到主控台、海克斯 HUD 与装备 HUD">外观主题</span>
            <div class="theme-chips" id="theme-row" role="group" aria-label="切换外观主题"></div>
          </section>
        </div>

        <div class="modal-backdrop" id="ai-modal" role="dialog" aria-modal="true" aria-labelledby="ai-modal-title">
          <div class="modal-shell">
            <div class="modal modal-ai">
              <div class="modal-head">
                <div class="modal-title-wrap">
                  <span class="modal-title" id="ai-modal-title">配置 AI 建议</span>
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
                    <button type="button" class="btn" id="btn-key-vis" title="仅显示/隐藏本次输入内容">显示</button>
                    <button type="button" class="btn" id="btn-key-clear" title="保存后清除已保存密钥">清除</button>
                  </div>
                </div>

                <div class="field">
                  <label for="ai-model">模型 <span>支持拉取后筛选或手动输入</span></label>
                  <div class="model-combo">
                    <div class="input-row">
                      <input id="ai-model" type="text" class="input mono" placeholder="输入或选择模型" autocomplete="off" spellcheck="false" />
                      <button type="button" class="btn" id="btn-fetch-models">拉取模型列表</button>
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
                  <button type="button" class="btn btn-primary" id="btn-save-ai">保存</button>
                </div>
              </div>
            </div>
          </div>
        </div>

        <div class="modal-backdrop" id="dual-modal" role="dialog" aria-modal="true" aria-labelledby="dual-modal-title">
          <div class="modal-shell">
            <div class="modal modal-dual">
              <div class="modal-head">
                <div class="modal-title-wrap">
                  <span class="modal-title" id="dual-modal-title">双源对照</span>
                  <span class="tag tag-accent ellipsis" id="dual-hero-tag" style="max-width:320px;"></span>
                </div>
                <button type="button" class="modal-close" id="btn-close-dual" aria-label="关闭弹窗" title="关闭 (Esc)">
                  <svg width="12" height="12" viewBox="0 0 12 12"><path d="M2 2L10 10M10 2L2 10" stroke="currentColor" stroke-width="1.35"/></svg>
                </button>
              </div>

              <div class="dual-grid" id="dual-grid"></div>

              <div class="dual-foot">
                装备 HUD 一次只显示一个数据源；这里仅用于横向对比，指标不混用
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  `;

  const controlScalerEl = requireElement<HTMLDivElement>("#control-scaler", root);
  const mainEl = requireElement<HTMLDivElement>("#console-main", root);
  const winMinBtn = requireElement<HTMLButtonElement>("#btn-win-min", root);
  const winMaxBtn = requireElement<HTMLButtonElement>("#btn-win-max", root);
  const winCloseBtn = requireElement<HTMLButtonElement>("#btn-win-close", root);
  const patchBadgeEl = requireElement<HTMLSpanElement>("#patch-badge", root);
  const watcherPillEl = requireElement<HTMLDivElement>("#watcher-pill", root);
  const watcherDotEl = requireElement<HTMLSpanElement>("#watcher-dot", root);
  const watcherTextEl = requireElement<HTMLSpanElement>("#watcher-text", root);
  const feedbackChipEl = requireElement<HTMLSpanElement>("#feedback-chip", root);
  const masterWrapEl = requireElement<HTMLDivElement>("#master-wrap", root);
  const swAutoDetect = requireElement<HTMLButtonElement>("#sw-auto-detect", root);
  const augSourceTagEl = requireElement<HTMLSpanElement>("#aug-source-tag", root);
  const swCardHud = requireElement<HTMLButtonElement>("#sw-card-hud", root);
  const previewHudBtn = requireElement<HTMLButtonElement>("#btn-preview-hud", root);
  const swAiEnabled = requireElement<HTMLButtonElement>("#sw-ai-enabled", root);
  const aiDotEl = requireElement<HTMLSpanElement>("#ai-dot", root);
  const aiStateLabelEl = requireElement<HTMLSpanElement>("#ai-state-label", root);
  const aiProtoLabelEl = requireElement<HTMLSpanElement>("#ai-proto-label", root);
  const aiModelLabelEl = requireElement<HTMLDivElement>("#ai-model-label", root);
  const openAiBtn = requireElement<HTMLButtonElement>("#btn-open-ai", root);
  const swItemHud = requireElement<HTMLButtonElement>("#sw-item-hud", root);
  const swItemAlways = requireElement<HTMLButtonElement>("#sw-item-always", root);
  const alwaysRowEl = requireElement<HTMLDivElement>("#always-row", root);
  const segSourceEl = requireElement<HTMLDivElement>("#seg-item-source", root);
  const sourceNoteEl = requireElement<HTMLDivElement>("#source-note", root);
  const segModeEl = requireElement<HTMLDivElement>("#seg-item-mode", root);
  const openCompareBtn = requireElement<HTMLButtonElement>("#btn-open-compare", root);
  const previewItemHudBtn = requireElement<HTMLButtonElement>("#btn-preview-item-hud", root);
  const syncTimeEl = requireElement<HTMLSpanElement>("#sync-time", root);
  const checkSyncBtn = requireElement<HTMLButtonElement>("#btn-check-sync", root);
  const aramCardEl = requireElement<HTMLDivElement>("#src-aram-card", root);
  const aramDotEl = requireElement<HTMLSpanElement>("#aram-dot", root);
  const aramMetaEl = requireElement<HTMLSpanElement>("#aram-meta", root);
  const aramTagEl = requireElement<HTMLSpanElement>("#aram-tag", root);
  const aramPopEl = requireElement<HTMLDivElement>("#aram-err-popover", root);
  const qqCardEl = requireElement<HTMLDivElement>("#src-qq-card", root);
  const qqDotEl = requireElement<HTMLSpanElement>("#qq-dot", root);
  const qqMetaEl = requireElement<HTMLSpanElement>("#qq-meta", root);
  const qqTagEl = requireElement<HTMLSpanElement>("#qq-tag", root);
  const qqPopEl = requireElement<HTMLDivElement>("#qq-err-popover", root);
  const themeRowEl = requireElement<HTMLDivElement>("#theme-row", root);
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
  const dualModalEl = requireElement<HTMLDivElement>("#dual-modal", root);
  const dualHeroTagEl = requireElement<HTMLSpanElement>("#dual-hero-tag", root);
  const closeDualBtn = requireElement<HTMLButtonElement>("#btn-close-dual", root);
  const dualGridEl = requireElement<HTMLDivElement>("#dual-grid", root);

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

  function renderMasterAndStatus(): void {
    patchBadgeEl.textContent = status.patch ? `v${status.patch}` : "同步中";

    swAutoDetect.setAttribute("aria-checked", String(draft.auto_detect));
    masterWrapEl.dataset.paused = String(!draft.auto_detect);

    if (!draft.auto_detect) {
      watcherPillEl.dataset.kind = "paused";
      watcherDotEl.className = "dot dot-warn";
      watcherTextEl.textContent = "已暂停";
      watcherPillEl.title = "已暂停，可在右上角重新开启";
    } else {
      const state = watcher.state;
      const label = watcher.label || "等待进入海克斯大乱斗";
      watcherTextEl.textContent = label;
      watcherPillEl.title = label;
      if (state === "active") {
        watcherPillEl.dataset.kind = "ingame";
        watcherDotEl.className = "dot dot-ok";
      } else if (state === "paused") {
        watcherPillEl.dataset.kind = "paused";
        watcherDotEl.className = "dot dot-warn";
      } else if (state === "syncing") {
        watcherPillEl.dataset.kind = "syncing";
        watcherDotEl.className = "dot dot-accent";
      } else if (state === "sleep") {
        watcherPillEl.dataset.kind = "";
        watcherDotEl.className = "dot";
      } else {
        watcherPillEl.dataset.kind = "";
        watcherDotEl.className = "dot dot-ok";
      }
    }

    const augError = status.bundle_error?.trim() ?? "";
    if (status.bundle_ready && !augError) {
      augSourceTagEl.className = "tag num";
      augSourceTagEl.title = "海克斯 HUD 固定使用 aramhex-data 单源，不受装备源切换影响";
    } else if (status.bundle_ready) {
      augSourceTagEl.className = "tag tag-warn num";
      augSourceTagEl.title = `aramhex-data 最近更新失败：${augError}`;
    } else {
      augSourceTagEl.className = "tag tag-warn num";
      augSourceTagEl.title = augError
        ? `aramhex-data 同步失败：${augError}`
        : "aramhex-data 正在同步";
    }
  }

  function renderThemes(): void {
    themeRowEl.innerHTML = THEMES.map((item) => {
      const active = currentTheme === item.id;
      return `
        <button type="button" class="theme-chip" data-theme-id="${item.id}" style="--swatch:${item.swatch};" aria-pressed="${String(active)}">
          <span class="theme-swatch"></span>
          <span>${esc(item.label)}</span>
          ${active ? '<span class="theme-active-tag">使用中</span>' : ""}
        </button>
      `;
    }).join("");
  }

  function renderAiOverview(): void {
    for (const sw of [swAiEnabled, swAiModalEnabled]) {
      sw.setAttribute("aria-checked", String(draft.enabled));
    }
    const profile = currentProfile();
    if (!profile) {
      aiDotEl.className = "dot dot-warn";
      aiStateLabelEl.textContent = "未配置";
      aiProtoLabelEl.textContent = "";
      aiModelLabelEl.textContent = "未填写 AI 配置";
      aiModelLabelEl.title = "未填写 AI 配置";
      return;
    }
    aiProtoLabelEl.textContent = profile.protocol;
    if (!draft.enabled) {
      aiDotEl.className = "dot";
      aiStateLabelEl.textContent = "已关闭";
      aiModelLabelEl.textContent = "仍显示本地胜率推荐";
      aiModelLabelEl.title = "AI 已关闭，海克斯 HUD 底栏仍显示本地胜率推荐";
      return;
    }
    if (!profile.base_url.trim()) {
      aiDotEl.className = "dot dot-warn";
      aiStateLabelEl.textContent = "未配置";
      aiModelLabelEl.textContent = "未填写接口地址";
      aiModelLabelEl.title = "未填写接口地址";
      return;
    }
    if (!profile.model.trim()) {
      aiDotEl.className = "dot dot-warn";
      aiStateLabelEl.textContent = "未配置";
      aiModelLabelEl.textContent = "未填写模型";
      aiModelLabelEl.title = "未填写模型";
      return;
    }
    aiDotEl.className = "dot dot-ok";
    aiStateLabelEl.textContent = "已启用";
    aiModelLabelEl.textContent = profile.model;
    aiModelLabelEl.title = profile.model;
  }

  function renderHudControls(): void {
    swCardHud.setAttribute("aria-checked", String(hudState.card_hud_enabled));
    swItemHud.setAttribute("aria-checked", String(hudState.item_hud_enabled));
    swItemAlways.setAttribute("aria-checked", String(hudState.item_hud_always_show));
    swItemAlways.disabled = !hudState.item_hud_enabled;
    alwaysRowEl.dataset.active = String(
      hudState.item_hud_enabled && hudState.item_hud_always_show,
    );
    segSourceEl.querySelectorAll<HTMLButtonElement>("[data-source]").forEach((btn) => {
      const active = btn.dataset.source === hudState.item_source;
      btn.setAttribute("aria-pressed", String(active));
    });
    segModeEl.querySelectorAll<HTMLButtonElement>("[data-mode]").forEach((btn) => {
      const active = btn.dataset.mode === hudState.item_hud_mode;
      btn.setAttribute("aria-pressed", String(active));
    });
    sourceNoteEl.textContent =
      hudState.item_source === "aramhex"
        ? "前 5% 高分段 · 核心 ≤3 套 · 场次 < 3000 标「低样本」"
        : "全分段 · 核心 ≤5 套 · 占比 < 2% 标「低占比」";
  }

  function renderSources(): void {
    syncTimeEl.textContent = `上次检查 ${lastCheckedAt}`;
    checkSyncBtn.disabled = syncBusy;
    checkSyncBtn.textContent = syncBusy ? "检查中…" : "检查更新";

    const aramError = status.bundle_error?.trim() ?? "";
    const tencentError = status.tencent_error?.trim() ?? "";
    aramCardEl.dataset.hasErr = "false";
    qqCardEl.dataset.hasErr = "false";
    aramPopEl.textContent = "";
    qqPopEl.textContent = "";
    aramTagEl.title = "";
    qqTagEl.title = "";

    if (status.bundle_ready) {
      const meta = `v${status.patch ?? "-"} · ${formatNumber(
        status.hero_count,
      )}英雄 / ${formatNumber(status.augment_count)}海克斯`;
      aramMetaEl.textContent = meta;
      aramMetaEl.title = meta;
      if (aramError) {
        aramDotEl.className = "dot dot-warn";
        aramTagEl.className = "tag tag-warn";
        aramTagEl.textContent = "最近更新失败";
        aramTagEl.title = aramError;
        aramCardEl.dataset.hasErr = "true";
        aramPopEl.textContent = aramError;
      } else {
        aramDotEl.className = "dot dot-ok";
        aramTagEl.className = "tag tag-ok";
        aramTagEl.textContent = "已就绪";
      }
    } else if (aramError) {
      aramDotEl.className = "dot dot-err";
      aramTagEl.className = "tag tag-err";
      aramTagEl.textContent = "同步失败";
      aramTagEl.title = aramError;
      aramMetaEl.textContent = aramError;
      aramMetaEl.title = aramError;
      aramCardEl.dataset.hasErr = "true";
      aramPopEl.textContent = aramError;
    } else {
      aramDotEl.className = "dot dot-accent";
      aramTagEl.className = "tag tag-accent";
      aramTagEl.textContent = "同步中";
      aramMetaEl.textContent = "正在获取最新大数据…";
      aramMetaEl.title = "正在获取最新大数据…";
    }

    if (status.tencent_ready) {
      const meta = `${status.tencent_date ? `${status.tencent_date} · ` : ""}${formatNumber(
        status.tencent_hero_count,
      )}英雄`;
      qqMetaEl.textContent = meta;
      qqMetaEl.title = meta;
      if (tencentError) {
        qqDotEl.className = "dot dot-warn";
        qqTagEl.className = "tag tag-warn";
        qqTagEl.textContent = "最近更新失败";
        qqTagEl.title = tencentError;
        qqCardEl.dataset.hasErr = "true";
        qqPopEl.textContent = tencentError;
      } else {
        qqDotEl.className = "dot dot-ok";
        qqTagEl.className = "tag tag-ok";
        qqTagEl.textContent = "已就绪";
      }
    } else if (tencentError) {
      qqDotEl.className = "dot dot-err";
      qqTagEl.className = "tag tag-err";
      qqTagEl.textContent = "同步失败";
      qqTagEl.title = tencentError;
      qqMetaEl.textContent = tencentError;
      qqMetaEl.title = tencentError;
      qqCardEl.dataset.hasErr = "true";
      qqPopEl.textContent = tencentError;
    } else {
      qqDotEl.className = "dot";
      qqTagEl.className = "tag";
      qqTagEl.textContent = "尚未同步";
      qqMetaEl.textContent = "尚未同步";
      qqMetaEl.title = "尚未同步";
    }

    if (syncBusy) {
      for (const [dot, tag, card] of [
        [aramDotEl, aramTagEl, aramCardEl],
        [qqDotEl, qqTagEl, qqCardEl],
      ] as const) {
        dot.className = "dot dot-accent";
        tag.className = "tag tag-accent";
        tag.textContent = "同步中";
        tag.title = "";
        card.dataset.hasErr = "false";
      }
    }
  }

  function renderAll(): void {
    renderMasterAndStatus();
    renderThemes();
    renderHudControls();
    renderAiOverview();
    renderSources();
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

  function updateAiButtons(): void {
    saveAiBtn.disabled = saveBusy || testBusy;
    testAiBtn.disabled = saveBusy || testBusy;
    saveAiBtn.textContent = saveBusy ? "保存中…" : "保存";
    testAiBtn.textContent = testBusy ? "测试中…" : "测试连接";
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

  function renderCompareColumn(
    source: ItemDataSource,
    payload: ItemHudPayload | null,
  ): string {
    const isTencent = source === "tencent";
    const fallbackTitle = isTencent ? "腾讯国服 · 全分段" : "aramhex-data · 前5%";
    const criteria = isTencent ? "占比 < 2% 标低占比" : "场次 < 3000 标低样本";
    const title = payload ? `${payload.source_label} · ${payload.band_label}` : fallbackTitle;
    const meta = payload?.data_date
      ? `${payload.data_date} · ${criteria}`
      : criteria;
    const head = `
      <div class="dual-col-head">
        <div class="dual-col-title">${esc(title)}</div>
        <div class="dual-col-meta num">${esc(meta)}</div>
      </div>
    `;
    if (!payload) {
      return `<div class="dual-col">${head}<div class="dual-scroll dual-empty-state"><span class="tag">暂无数据</span></div></div>`;
    }
    if (payload.syncing) {
      return `<div class="dual-col">${head}<div class="dual-scroll dual-empty-state"><span class="tag tag-accent">同步中</span><div>正在补全该英雄数据…</div></div></div>`;
    }
    const flagsOf = (item: { low_sample: boolean; low_share: boolean }): string => {
      const flags: string[] = [];
      if (item.low_sample) flags.push('<span class="tag tag-warn">低样本</span>');
      if (item.low_share) flags.push('<span class="tag tag-warn">低占比</span>');
      return flags.join("");
    };
    const cores = payload.cores.length
      ? payload.cores
          .slice(0, 5)
          .map((core: ItemHudCoreRow) => {
            const names = core.items.join(" › ");
            return `
              <div class="route-item">
                <div class="route-names ellipsis" title="${esc(names)}"><span class="rank-num num">${core.rank}.</span>${esc(names)}</div>
                <div class="route-meta num">
                  <span>胜率 <strong class="wr">${pct(core.win_rate, 1)}</strong> · ${esc(secondaryMetric(core))}</span>
                  ${flagsOf(core)}
                </div>
              </div>
            `;
          })
          .join("")
      : '<div class="dual-empty-line">暂无核心路线</div>';
    const top10 = payload.top10.length
      ? payload.top10
          .slice(0, 10)
          .map((item: ItemHudTopItem) => `
            <div class="gear-row">
              <span class="gear-rank">${String(item.rank).padStart(2, "0")}</span>
              <span class="gear-name ellipsis" title="${esc(item.name)}">${esc(item.name)}</span>
              <span class="gear-stats num">
                <span class="wr">${pct(item.win_rate, 1)}</span>
                <span class="gear-sub">${esc(secondaryMetric(item))}</span>
                ${flagsOf(item)}
              </span>
            </div>
          `)
          .join("")
      : '<div class="dual-empty-line">暂无单件数据</div>';
    return `
      <div class="dual-col">
        ${head}
        <div class="dual-scroll">
          <div>
            <div class="dual-sec">核心路线</div>
            ${cores}
          </div>
          <div>
            <div class="dual-sec">单件 Top 10</div>
            ${top10}
          </div>
        </div>
      </div>
    `;
  }

  function renderCompare(): void {
    if (compareLoading) {
      dualHeroTagEl.textContent = "加载中…";
      dualHeroTagEl.title = "";
      const skel = `
        <div class="dual-col">
          <div class="dual-col-head">
            <div class="dual-col-title">加载中…</div>
            <div class="dual-col-meta">正在读取装备数据</div>
          </div>
          <div class="dual-scroll">
            <div class="skel" style="width:40%;"></div>
            <div class="skel" style="height:40px;"></div>
            <div class="skel" style="height:40px;"></div>
            <div class="skel" style="height:26px;"></div>
            <div class="skel" style="height:26px;"></div>
          </div>
        </div>
      `;
      dualGridEl.innerHTML = skel + skel;
      return;
    }
    if (compareError) {
      dualHeroTagEl.textContent = "加载失败";
      dualHeroTagEl.title = compareError;
      dualGridEl.innerHTML = `
        <div class="dual-center">
          <span class="tag tag-err">加载失败</span>
          <div class="dual-center-title">无法读取双源对照数据</div>
          <div class="dual-center-desc">${esc(compareError)}</div>
          <button type="button" class="btn btn-primary" data-dual-retry>重试</button>
        </div>
      `;
      dualGridEl
        .querySelector<HTMLButtonElement>("[data-dual-retry]")
        ?.addEventListener("click", () => {
          void loadCompare();
        });
      return;
    }
    if (!compareView || !compareView.hero_name) {
      dualHeroTagEl.textContent = "暂无最近对局英雄";
      dualHeroTagEl.title = "";
      dualGridEl.innerHTML = `
        <div class="dual-center">
          <div class="dual-center-title">暂无最近对局英雄</div>
          <div class="dual-center-desc">进入一局 ARAM 对局并识别到英雄后，这里将展示该英雄的双源装备对照。</div>
          <button type="button" class="btn btn-primary" data-dual-close>关闭</button>
        </div>
      `;
      dualGridEl
        .querySelector<HTMLButtonElement>("[data-dual-close]")
        ?.addEventListener("click", closeCompare);
      return;
    }
    dualHeroTagEl.textContent = `最近一局：${compareView.hero_name}`;
    dualHeroTagEl.title = dualHeroTagEl.textContent;
    dualGridEl.innerHTML =
      renderCompareColumn("aramhex", compareView.aramhex) +
      renderCompareColumn("tencent", compareView.tencent);
  }

  async function loadCompare(): Promise<void> {
    compareLoading = true;
    compareError = null;
    compareView = null;
    compareReqId += 1;
    const reqId = compareReqId;
    renderCompare();
    try {
      const view = await api.getItemComparison();
      if (reqId !== compareReqId || !compareOpen) return;
      compareView = view;
    } catch (error) {
      if (reqId !== compareReqId || !compareOpen) return;
      compareError = messageOf(error);
    } finally {
      if (reqId === compareReqId) {
        compareLoading = false;
        if (compareOpen) renderCompare();
      }
    }
  }

  function openCompare(): void {
    if (compareOpen) return;
    lastFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    compareOpen = true;
    dualModalEl.classList.add("open");
    mainEl.inert = true;
    closeDualBtn.focus();
    void loadCompare();
  }

  function closeCompare(): void {
    if (!compareOpen) return;
    compareOpen = false;
    compareReqId += 1;
    dualModalEl.classList.remove("open");
    mainEl.inert = false;
    if (lastFocus && document.contains(lastFocus)) lastFocus.focus();
    lastFocus = null;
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
    key: "card_hud_enabled" | "item_hud_enabled" | "item_hud_always_show",
    run: (enabled: boolean) => Promise<void>,
    messages: [string, string],
  ): Promise<void> {
    const prev = hudState[key];
    const next = !prev;
    hudState[key] = next;
    renderHudControls();
    try {
      await run(next);
      showFeedback(next ? messages[0] : messages[1], next ? "ok" : "info");
    } catch (error) {
      hudState[key] = prev;
      renderHudControls();
      showFeedback(messageOf(error), "err");
    }
  }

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

  swCardHud.addEventListener("click", () => {
    void applyHudToggle("card_hud_enabled", api.setCardHudEnabled, [
      "海克斯 HUD 已显示",
      "海克斯 HUD 已隐藏",
    ]);
  });

  previewHudBtn.addEventListener("click", async () => {
    try {
      await api.previewHud();
      showFeedback("正在预览海克斯 HUD");
    } catch (error) {
      showFeedback(messageOf(error), "err");
    }
  });

  swAiEnabled.addEventListener("click", () => {
    void toggleAiEnabled();
  });

  swAiModalEnabled.addEventListener("click", () => {
    void toggleAiEnabled();
  });

  openAiBtn.addEventListener("click", openAiModal);
  closeAiBtn.addEventListener("click", () => {
    closeAiModal();
  });
  aiModalEl.addEventListener("click", (event) => {
    if (event.target === aiModalEl) closeAiModal();
  });

  swItemHud.addEventListener("click", () => {
    void applyHudToggle("item_hud_enabled", api.setItemHudEnabled, [
      "装备 HUD 已显示",
      "装备 HUD 已隐藏",
    ]);
  });

  swItemAlways.addEventListener("click", () => {
    if (!hudState.item_hud_enabled) return;
    void applyHudToggle("item_hud_always_show", api.setItemHudAlwaysShow, [
      "已开启始终显示装备 HUD",
      "已恢复商店自动显示",
    ]);
  });

  segSourceEl.addEventListener("click", async (event) => {
    const btn = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-source]");
    const next = btn?.dataset.source;
    if (next !== "aramhex" && next !== "tencent") return;
    if (next === hudState.item_source) return;
    const prev = hudState.item_source;
    hudState.item_source = next;
    renderHudControls();
    try {
      await api.setItemSource(next);
      showFeedback(`已切换 ${next === "aramhex" ? "aramhex-data" : "腾讯国服"}`, "ok");
    } catch (error) {
      hudState.item_source = prev;
      renderHudControls();
      showFeedback(messageOf(error), "err");
    }
  });

  segModeEl.addEventListener("click", async (event) => {
    const btn = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-mode]");
    const next = btn?.dataset.mode;
    if (next !== "full" && next !== "compact") return;
    if (next === hudState.item_hud_mode) return;
    const prev = hudState.item_hud_mode;
    hudState.item_hud_mode = next;
    renderHudControls();
    try {
      await api.setItemHudMode(next);
      showFeedback(`已切换${next === "full" ? "完整 · 5套" : "紧凑 · 3套"}`, "ok");
    } catch (error) {
      hudState.item_hud_mode = prev;
      renderHudControls();
      showFeedback(messageOf(error), "err");
    }
  });

  openCompareBtn.addEventListener("click", openCompare);
  closeDualBtn.addEventListener("click", closeCompare);
  dualModalEl.addEventListener("click", (event) => {
    if (event.target === dualModalEl) closeCompare();
  });

  previewItemHudBtn.addEventListener("click", async () => {
    try {
      await api.previewItemHud();
      showFeedback(
        `正在预览装备 HUD（${
          hudState.item_source === "aramhex" ? "aramhex" : "腾讯"
        } · ${hudState.item_hud_mode === "full" ? "完整" : "紧凑"}）`,
      );
    } catch (error) {
      showFeedback(messageOf(error), "err");
    }
  });

  checkSyncBtn.addEventListener("click", async () => {
    if (syncBusy) return;
    syncBusy = true;
    renderSources();
    showFeedback("正在检查更新…");
    try {
      const res = await api.checkSyncData(true);
      status = res.status;
      watcher = res.status.watcher;
      lastCheckedAt = nowShortDateTime();
      renderMasterAndStatus();
      renderSources();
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
      renderSources();
    }
  });

  themeRowEl.addEventListener("click", async (event) => {
    const btn = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-theme-id]");
    const next = btn?.dataset.themeId;
    if (next !== "eclipse" && next !== "pyre" && next !== "frost") return;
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
    if (!aiModalOpen && !compareOpen) return;
    if (event.key === "Escape") {
      if (aiModalOpen && modelsDropdownOpen) {
        event.preventDefault();
        closeModelDropdown();
        return;
      }
      if (aiModalOpen) {
        event.preventDefault();
        closeAiModal();
      } else if (compareOpen) {
        event.preventDefault();
        closeCompare();
      }
      return;
    }
    if (event.key !== "Tab") return;
    const modal = aiModalOpen ? aiModalEl : dualModalEl;
    const focusables = Array.from(
      modal.querySelectorAll<HTMLElement>(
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
    renderMasterAndStatus();
    renderSources();
  });

  await listen<AppNoticePayload>(eventNames.notice, (event) => {
    notify(event.payload.message, "info");
  });

  renderAll();
}
