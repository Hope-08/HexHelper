import { api } from "./api";
import {
  compactDesc,
  computeTier,
  esc,
  fallbackAugmentSvg,
  formatCompactGames,
  pct,
  rarityLabel,
  tagMeta,
} from "./dom";
import type {
  AdviceResponse,
  AnalysisErrorPayload,
  CandidateScore,
  FastHeroView,
  FastLayerPayload,
  HotkeyConfig,
  ModeRequest,
  ModeView,
  OcrSlotView,
  SmartLayerPayload,
} from "./types";

export interface HeaderSnapshot {
  hero: FastHeroView | null;
  heroIconUrl: string | null;
  itemIcons: Array<{ name: string; url: string | null }>;
  enemies: string[];
  picked: string[];
  analyzing: boolean;
  mode: ModeView;
}

export interface RecognizeCallbacks {
  onHeaderChange(snapshot: HeaderSnapshot): void;
  onOpenCalibration(): void;
  onOpenSettings(): void;
}

export interface RecognizeController {
  element: HTMLElement;
  triggerAnalysis(): Promise<void>;
  switchMode(target: "live" | "replay"): Promise<void>;
  quickReplay(preset: string): Promise<void>;
  clearPicked(): Promise<void>;
  onFast(payload: FastLayerPayload): void;
  onSmart(payload: SmartLayerPayload): void;
  onError(payload: AnalysisErrorPayload): void;
  setHotkeys(hotkeys: HotkeyConfig): void;
}

interface SlotCardModel {
  slotIndex: number;
  ocrSlot: OcrSlotView | null;
  candidate: CandidateScore | null;
}

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function normalizeMatch(name: string): string {
  return name.replace(/\s+/g, "").toLowerCase();
}

function buildOneLineVerdict(advice: AdviceResponse): string {
  const parts = [advice.counter_note, advice.synergy, advice.build_shift]
    .map((text) => (text ?? "").trim())
    .filter(
      (text) =>
        text.length > 0 &&
        text !== "—" &&
        text !== "-" &&
        text !== "无" &&
        !text.startsWith("无明显"),
    );
  if (parts.length === 0) {
    return advice.should_reroll ? "三张收益都一般，建议刷新换一批" : "综合胜率与契合度最高，直接拿";
  }
  const primary = parts[0].replace(/[。；;!！]+$/, "");
  return primary.length > 26 ? `${primary.slice(0, 26)}…` : primary;
}

/** 严格按游戏三选一左/中/右槽位顺序对齐卡片，避免用户来回脑内映射位置。 */
function alignSlotsToCandidates(fast: FastLayerPayload): SlotCardModel[] {
  const byId = new Map<string, CandidateScore>();
  const byName = new Map<string, CandidateScore>();
  for (const item of fast.ranked) {
    byId.set(item.augment_id, item);
    byName.set(normalizeMatch(item.augment_name), item);
  }

  const usedIds = new Set<string>();
  const models: SlotCardModel[] = [];

  if (fast.ocr_slots.length > 0) {
    for (let i = 0; i < Math.min(3, fast.ocr_slots.length); i += 1) {
      const slot = fast.ocr_slots[i];
      let candidate: CandidateScore | null = null;
      if (slot.matched_id && byId.has(slot.matched_id)) {
        candidate = byId.get(slot.matched_id) ?? null;
      } else if (slot.matched_name) {
        candidate = byName.get(normalizeMatch(slot.matched_name)) ?? null;
      }
      if (candidate) {
        usedIds.add(candidate.augment_id);
      }
      models.push({ slotIndex: slot.slot, ocrSlot: slot, candidate });
    }
  }

  while (models.length < 3) {
    const nextUnused = fast.ranked.find((item) => !usedIds.has(item.augment_id)) ?? null;
    if (nextUnused) usedIds.add(nextUnused.augment_id);
    models.push({ slotIndex: models.length, ocrSlot: null, candidate: nextUnused });
  }

  return models;
}

export function createRecognizeView(
  initialMode: ModeView,
  hotkeys: HotkeyConfig,
  callbacks: RecognizeCallbacks,
): RecognizeController {
  let mode: ModeView = { ...initialMode };
  let currentHotkeys: HotkeyConfig = { ...hotkeys };
  let fast: FastLayerPayload | null = null;
  let smart: SmartLayerPayload | null = null;
  let analyzing = false;
  let smartPending = false;
  let errorMessage: string | null = null;
  let picked: string[] = [];
  let aiDetailOpen = false;

  const assetCache = new Map<string, string>();
  let assetRequestSeq = 0;

  const element = document.createElement("section");
  element.className = "hud-stage";
  element.id = "hud-stage";

  function notifyHeader(): void {
    const hero = fast?.hero ?? null;
    const heroIconUrl = hero?.icon_path ? (assetCache.get(hero.icon_path) ?? null) : null;
    const itemIcons = (hero?.core_build_items ?? []).slice(0, 3).map((item) => ({
      name: item.name,
      url: item.icon_path ? (assetCache.get(item.icon_path) ?? null) : null,
    }));
    callbacks.onHeaderChange({
      hero,
      heroIconUrl,
      itemIcons,
      enemies: fast?.enemies ?? [],
      picked: [...picked],
      analyzing,
      mode: { ...mode },
    });
  }

  async function hydrateAssets(payload: FastLayerPayload): Promise<void> {
    const needed: string[] = [];
    if (payload.hero.icon_path && !assetCache.has(payload.hero.icon_path)) {
      needed.push(payload.hero.icon_path);
    }
    for (const item of payload.hero.core_build_items) {
      if (item.icon_path && !assetCache.has(item.icon_path)) {
        needed.push(item.icon_path);
      }
    }
    for (const cand of payload.ranked) {
      if (cand.icon_path && !assetCache.has(cand.icon_path)) {
        needed.push(cand.icon_path);
      }
    }
    if (needed.length === 0) return;

    const seq = ++assetRequestSeq;
    try {
      const resolved = await api.resolveGameAssets(needed);
      let updated = false;
      for (const [key, dataUrl] of Object.entries(resolved)) {
        if (dataUrl) {
          assetCache.set(key, dataUrl);
          updated = true;
        }
      }
      if (updated && seq === assetRequestSeq) {
        notifyHeader();
        render();
      }
    } catch {
      // 图标拉取失败静默降级为源计划六边形矢量徽章，不阻断选卡。
    }
  }

  function findHeroCandidateId(): string | null {
    if (!fast || fast.ranked.length === 0) return null;
    if (smart?.status === "ok" && smart.advice?.pick) {
      const target = normalizeMatch(smart.advice.pick);
      const exact = fast.ranked.find(
        (item) =>
          normalizeMatch(item.augment_name) === target ||
          normalizeMatch(item.augment_name).includes(target) ||
          target.includes(normalizeMatch(item.augment_name)),
      );
      if (exact) return exact.augment_id;
    }
    return fast.ranked[0]?.augment_id ?? null;
  }

  function renderAiStrip(isReroll: boolean): string {
    if (smartPending) {
      return `
        <div class="ai-strip is-pending">
          <span class="ai-pulse"></span>
          <span class="ai-text">AI 正在结合阵容与已拿强化分析…</span>
        </div>
      `;
    }
    if (smart?.status === "ok" && smart.advice) {
      const verdict = buildOneLineVerdict(smart.advice);
      const fullTitle = [
        smart.advice.synergy ? `配已有强化：${smart.advice.synergy}` : "",
        smart.advice.counter_note ? `打对面阵容：${smart.advice.counter_note}` : "",
        smart.advice.build_shift ? `出装建议：${smart.advice.build_shift}` : "",
      ]
        .filter(Boolean)
        .join("\n");
      return `
        <button type="button" class="ai-strip is-ready${isReroll ? " is-reroll" : ""}" data-toggle-ai-detail title="${esc(fullTitle)}">
          <span class="ai-bar"></span>
          <span class="ai-text"><strong>AI 建议：</strong>${esc(verdict)}</span>
          <span class="ai-more" aria-hidden="true">${aiDetailOpen ? "▴" : "▾"}</span>
        </button>
      `;
    }
    if (smart && (smart.status === "skipped" || smart.status === "error")) {
      const hint =
        smart.status === "skipped"
          ? "未开启 AI 顾问，当前按大数据胜率排序"
          : "AI 响应超时，已按大数据胜率推荐";
      return `
        <div class="ai-strip is-muted" title="${esc(smart.message)}">
          <span class="ai-bar muted"></span>
          <span class="ai-text">${esc(hint)}</span>
        </div>
      `;
    }
    return "";
  }

  function renderAiDetailPopover(): string {
    if (!aiDetailOpen || smart?.status !== "ok" || !smart.advice) return "";
    const advice = smart.advice;
    const elapsed = smart.elapsed_ms ? `${(smart.elapsed_ms / 1000).toFixed(1)} 秒` : "";
    return `
      <div class="ai-popover" role="region" aria-label="AI 完整建议">
        <div class="ai-popover-head">
          <div class="ai-popover-title">
            <span class="ai-pill">${advice.should_reroll ? "建议刷新" : "推荐直接拿"}</span>
            <strong>${esc(advice.pick)}</strong>
          </div>
          <div class="ai-popover-meta">
            ${elapsed ? `<span>${esc(elapsed)}</span>` : ""}
            <button type="button" class="icon-close" data-close-ai-detail title="收起详情">×</button>
          </div>
        </div>
        <div class="ai-popover-grid">
          <div class="ai-point"><span>配已有强化</span><p>${esc(advice.synergy || "无特殊联动，单卡强度直接生效")}</p></div>
          <div class="ai-point"><span>打对面阵容</span><p>${esc(advice.counter_note || "常规团战表现稳定")}</p></div>
          <div class="ai-point"><span>出装思路</span><p>${esc(advice.build_shift || "按常规核心三件套即可")}</p></div>
        </div>
      </div>
    `;
  }

  function renderEmptyState(): string {
    if (analyzing) {
      return `
        <div class="stage-empty is-loading">
          <div class="scan-loader"></div>
          <div class="empty-copy">
            <strong>正在识别三张海克斯卡片…</strong>
            <p>约 0.2 秒先出大数据推荐，随后补齐 AI 阵容建议</p>
          </div>
        </div>
      `;
    }

    const errBanner = errorMessage
      ? `<div class="stage-error"><span>${esc(errorMessage)}</span><button type="button" class="inline-action" data-open-calibration>去框选对齐</button></div>`
      : "";

    return `
      ${errBanner}
      <div class="stage-empty">
        <div class="empty-left">
          <div class="empty-emblem" aria-hidden="true">
            <svg viewBox="0 0 40 40" width="36" height="36">
              <polygon points="20,3 35,11.5 35,28.5 20,37 5,28.5 5,11.5" fill="none" stroke="currentColor" stroke-width="1.6"/>
              <polygon points="20,10 29,15 29,25 20,30 11,25 11,15" fill="currentColor" opacity="0.22"/>
              <circle cx="20" cy="20" r="3" fill="currentColor"/>
            </svg>
          </div>
          <div class="empty-copy">
            <strong>等待海克斯三选一画面</strong>
            <p>进入无边框海克斯大乱斗，弹出三张卡后按 <kbd>${esc(currentHotkeys.trigger_analyze)}</kbd> 即可横向对照推荐</p>
          </div>
        </div>
        <div class="empty-actions">
          <button type="button" class="ghost-blade" data-quick-replay="1080p">模拟体验 1080p</button>
          <button type="button" class="ghost-blade" data-quick-replay="3440x1440">模拟体验 21:9</button>
        </div>
      </div>
    `;
  }

  function renderCards(): string {
    if (!fast) return renderEmptyState();

    const errBanner = errorMessage
      ? `<div class="stage-error"><span>${esc(errorMessage)}</span></div>`
      : fast.notice
        ? `<div class="stage-error warn"><span>${esc(fast.notice)}</span><button type="button" class="inline-action" data-open-calibration>框选对齐</button></div>`
        : "";

    const heroCandId = findHeroCandidateId();
    const slots = alignSlotsToCandidates(fast);
    const isReroll = Boolean(smart?.status === "ok" && smart.advice?.should_reroll);

    const cardsHtml = slots
      .map(({ slotIndex, ocrSlot, candidate }) => {
        if (!candidate) {
          return `
            <article class="aug-slot is-missing">
              <span class="slot-corner-tag">卡 ${slotIndex + 1}</span>
              <div class="missing-body">
                <strong>未认清这张卡</strong>
                <p>${ocrSlot?.raw_text ? `识别为「${esc(ocrSlot.raw_text)}」` : "请检查红框是否对准卡名"}</p>
                <button type="button" class="ghost-blade sm" data-open-calibration>框选对齐</button>
              </div>
            </article>
          `;
        }

        const isHero = candidate.augment_id === heroCandId && candidate.all_games > 0;
        const isPicked = picked.includes(candidate.augment_name);
        const tier = computeTier(candidate.all_wilson, fast!.hero.win_rate, candidate.all_games);
        const iconUrl = candidate.icon_path ? assetCache.get(candidate.icon_path) : undefined;
        const iconVisual = iconUrl
          ? `<img class="aug-icon-img" src="${iconUrl}" alt="${esc(candidate.augment_name)}" />`
          : fallbackAugmentSvg(candidate.rarity);

        const cornerLabel = isHero
          ? isReroll
            ? `${tier.label} · 建议刷新`
            : `${tier.label} · 首推`
          : tier.label;

        const subLine = isHero
          ? [
              candidate.top_games > 0 ? `高分 ${pct(candidate.top_wilson)}` : "",
              formatCompactGames(candidate.all_games),
            ]
              .filter(Boolean)
              .join(" · ")
          : compactDesc(candidate.description, 16);

        const extraTag =
          isHero && candidate.tags.length > 0
            ? `<span class="micro-tag ${tagMeta(candidate.tags[0]).cls}">${esc(
                tagMeta(candidate.tags[0]).label,
              )}</span>`
            : "";

        const fullTooltip = [
          `${candidate.augment_name}（${rarityLabel(candidate.rarity)}）`,
          candidate.all_games > 0
            ? `大盘胜率 ${pct(candidate.all_win_rate)} · 样本 ${formatCompactGames(candidate.all_games)}`
            : "暂无足够胜率样本",
          candidate.top_games > 0 ? `高分局胜率 ${pct(candidate.top_win_rate)}` : "",
          candidate.description || "",
        ]
          .filter(Boolean)
          .join("\n");

        return `
          <article class="aug-slot rarity-${esc(candidate.rarity)}${isHero ? " is-hero" : ""}${
            isPicked ? " is-picked" : ""
          }" title="${esc(fullTooltip)}">
            ${isHero ? `<div class="hero-top-beam" aria-hidden="true"></div>` : ""}
            <div class="slot-head">
              <span class="slot-corner-tag${isHero ? " is-hero-tag" : ""}">${esc(cornerLabel)}</span>
              ${extraTag}
            </div>
            <div class="slot-main">
              <div class="aug-hex-wrap rarity-${esc(candidate.rarity)}">
                ${iconVisual}
              </div>
              <div class="slot-info">
                <h3 class="aug-title">${esc(candidate.augment_name)}</h3>
                <div class="aug-wr">${candidate.all_games > 0 ? pct(candidate.all_wilson) : "--"}</div>
                <div class="aug-sub">${esc(subLine)}</div>
              </div>
            </div>
            ${
              isHero
                ? renderAiStrip(isReroll)
                : `<div class="slot-foot">
                     <span class="slot-games">${candidate.all_games > 0 ? formatCompactGames(candidate.all_games) : ""}</span>
                     <button type="button" class="picked-toggle${isPicked ? " done" : ""}" data-mark-picked="${esc(
                       candidate.augment_name,
                     )}" ${isPicked ? "disabled" : ""}>${isPicked ? "已拿" : "选这张"}</button>
                   </div>`
            }
            ${
              isHero
                ? `<button type="button" class="hero-pick-btn${isPicked ? " done" : ""}" data-mark-picked="${esc(
                    candidate.augment_name,
                  )}" ${isPicked ? "disabled" : ""}>${isPicked ? "已拿" : "+ 记已拿"}</button>`
                : ""
            }
          </article>
        `;
      })
      .join("");

    return `
      ${errBanner}
      <div class="cards-row">${cardsHtml}</div>
      ${renderAiDetailPopover()}
    `;
  }

  function render(): void {
    element.innerHTML = renderCards();
  }

  async function setModeRequest(request: ModeRequest): Promise<ModeView | null> {
    try {
      const next = await api.setMode(request);
      mode = next;
      errorMessage = null;
      notifyHeader();
      return next;
    } catch (error) {
      errorMessage = messageOf(error);
      render();
      return null;
    }
  }

  async function switchMode(target: "live" | "replay"): Promise<void> {
    if (target === "live") {
      await setModeRequest({ mode: "live" });
      return;
    }
    await setModeRequest({ mode: "replay", replay_preset: mode.replay_preset || "1080p" });
  }

  async function triggerAnalysis(): Promise<void> {
    if (analyzing) return;
    analyzing = true;
    smartPending = true;
    smart = null;
    aiDetailOpen = false;
    errorMessage = null;
    notifyHeader();
    render();
    try {
      await api.triggerAnalysis();
    } catch (error) {
      analyzing = false;
      smartPending = false;
      errorMessage = messageOf(error);
      notifyHeader();
      render();
    }
  }

  async function quickReplay(preset: string): Promise<void> {
    const next = await setModeRequest({ mode: "replay", replay_preset: preset });
    if (!next) return;
    await triggerAnalysis();
  }

  async function markPicked(name: string): Promise<void> {
    try {
      picked = await api.markPicked(name);
      notifyHeader();
      render();
    } catch (error) {
      errorMessage = messageOf(error);
      render();
    }
  }

  async function clearPicked(): Promise<void> {
    try {
      picked = await api.clearPicked();
      notifyHeader();
      render();
    } catch (error) {
      errorMessage = messageOf(error);
      render();
    }
  }

  element.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const replayBtn = target.closest<HTMLButtonElement>("[data-quick-replay]");
    if (replayBtn) {
      const preset = replayBtn.dataset.quickReplay;
      if (preset) void quickReplay(preset);
      return;
    }
    if (target.closest("[data-open-calibration]")) {
      callbacks.onOpenCalibration();
      return;
    }
    if (target.closest("[data-open-settings]")) {
      callbacks.onOpenSettings();
      return;
    }
    if (target.closest("[data-toggle-ai-detail]")) {
      aiDetailOpen = !aiDetailOpen;
      render();
      return;
    }
    if (target.closest("[data-close-ai-detail]")) {
      aiDetailOpen = false;
      render();
      return;
    }
    const pickBtn = target.closest<HTMLButtonElement>("[data-mark-picked]");
    if (pickBtn) {
      const name = pickBtn.dataset.markPicked;
      if (name) void markPicked(name);
    }
  });

  notifyHeader();
  render();

  return {
    element,
    triggerAnalysis,
    switchMode,
    quickReplay,
    clearPicked,
    onFast(payload: FastLayerPayload) {
      fast = payload;
      analyzing = false;
      errorMessage = null;
      picked = payload.picked;
      smartPending = true;
      aiDetailOpen = false;
      notifyHeader();
      render();
      void hydrateAssets(payload);
    },
    onSmart(payload: SmartLayerPayload) {
      smart = payload;
      smartPending = false;
      render();
    },
    onError(payload: AnalysisErrorPayload) {
      analyzing = false;
      smartPending = false;
      errorMessage = payload.message;
      notifyHeader();
      render();
    },
    setHotkeys(next: HotkeyConfig) {
      currentHotkeys = { ...next };
      if (!fast) render();
    },
  };
}
