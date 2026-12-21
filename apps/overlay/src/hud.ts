import { listen } from "@tauri-apps/api/event";
import { eventNames } from "./api";
import {
  applyTheme,
  computeTier,
  esc,
  formatCompactGames,
  loadSavedTheme,
  pct,
} from "./dom";
import type {
  CandidateScore,
  FastLayerPayload,
  HudThemePayload,
  ProjectTheme,
  SmartLayerPayload,
} from "./types";

function normalizeName(name: string): string {
  return name.replace(/\s+/g, "").toLowerCase();
}

function findRankedByName(
  fast: FastLayerPayload,
  name: string,
): CandidateScore | null {
  const target = normalizeName(name);
  if (!target) return null;
  // 先精确归一化匹配，避免“循环往复 / 无限循环往复”这类包含关系高亮错卡。
  const exact = fast.ranked.find(
    (item) => normalizeName(item.augment_name) === target,
  );
  if (exact) return exact;
  let best: { item: CandidateScore; distance: number } | null = null;
  for (const item of fast.ranked) {
    const candidate = normalizeName(item.augment_name);
    if (!candidate.includes(target) && !target.includes(candidate)) continue;
    const distance = Math.abs(candidate.length - target.length);
    if (!best || distance < best.distance) {
      best = { item, distance };
    }
  }
  return best?.item ?? null;
}

function alignSlots(fast: FastLayerPayload): Array<CandidateScore | null> {
  const slotCount = Math.min(4, Math.max(3, fast.ocr_slots.length));
  const byId = new Map<string, CandidateScore>();
  const byName = new Map<string, CandidateScore>();
  for (const item of fast.ranked) {
    byId.set(item.augment_id, item);
    byName.set(normalizeName(item.augment_name), item);
  }
  const used = new Set<string>();
  const slots: Array<CandidateScore | null> = [];
  for (let i = 0; i < Math.min(slotCount, fast.ocr_slots.length); i += 1) {
    const raw = fast.ocr_slots[i];
    const matched =
      (raw.matched_id ? byId.get(raw.matched_id) : undefined) ??
      (raw.matched_name ? byName.get(normalizeName(raw.matched_name)) : undefined) ??
      null;
    if (matched) used.add(matched.augment_id);
    slots.push(matched);
  }
  while (slots.length < slotCount) {
    const rest = fast.ranked.find((item) => !used.has(item.augment_id)) ?? null;
    if (rest) used.add(rest.augment_id);
    slots.push(rest);
  }
  return slots;
}

function resolveHeroCandidateId(
  fast: FastLayerPayload,
  smart: SmartLayerPayload | null,
): string | null {
  if (smart?.status === "ok" && smart.advice?.pick) {
    const hit = findRankedByName(fast, smart.advice.pick);
    if (hit) return hit.augment_id;
  }
  return fast.ranked[0]?.augment_id ?? null;
}

function signedPct(value: number, digits = 1): string {
  if (!Number.isFinite(value)) return "--";
  return `${value > 0 ? "+" : ""}${(value * 100).toFixed(digits)}%`;
}

function sourceMetaLabel(fast: FastLayerPayload): string {
  return [fast.source_label, fast.band_label, fast.data_date]
    .filter((part): part is string => typeof part === "string" && part.trim() !== "")
    .join(" · ");
}

function usableText(value: string | null | undefined): string {
  const trimmed = (value ?? "").trim();
  if (!trimmed || trimmed === "—" || trimmed === "-" || trimmed === "无") {
    return "";
  }
  return trimmed;
}

/** 将胜率映射到进度条宽度（40% 起、54% 封顶），只用于视觉对比，不改变胜率数值。 */
function meterWidth(wilson: number): number {
  if (!Number.isFinite(wilson)) return 0;
  return Math.max(0, Math.min(100, ((wilson - 0.4) / 0.14) * 100));
}

function buildBriefHtml(fast: FastLayerPayload, smart: SmartLayerPayload | null): string {
  const advice = smart?.status === "ok" ? smart.advice : null;
  const fallback = fast.local_summary;
  const fallbackHeadline = usableText(fallback?.headline);
  const fallbackDetail = usableText(fallback?.detail);

  let counterText = advice ? usableText(advice.counter_note) : "";
  if (!counterText) counterText = fallbackHeadline || "等待阵容分析";

  let synergyText = "";
  if (advice) {
    const rawSynergy = usableText(advice.synergy);
    if (rawSynergy && !rawSynergy.startsWith("无明显")) synergyText = rawSynergy;
  }
  if (!synergyText) {
    if (fallbackDetail) {
      synergyText = fallbackDetail;
    } else {
      synergyText = fallback?.should_reroll
        ? "候选胜率偏低，建议刷新换一批"
        : "按大数据胜率自动排序";
    }
  }

  return `
    <section class="hex-brief__section">
      <span class="hex-brief__label hex-brief__label--brass">阵容</span>
      <span class="hex-brief__text">${esc(counterText)}</span>
    </section>
    <section class="hex-brief__section">
      <span class="hex-brief__label hex-brief__label--hex">联动</span>
      <span class="hex-brief__text">${esc(synergyText)}</span>
    </section>
  `;
}

export async function mountHudWindow(root: HTMLElement): Promise<void> {
  document.body.dataset.windowRole = "hud";
  applyTheme(loadSavedTheme());

  let fast: FastLayerPayload | null = null;
  let smart: SmartLayerPayload | null = null;
  let smartPending = false;
  let prevSlotIds: Array<string | null> = [];
  let visible = false;

  root.innerHTML = `
    <div class="hud-stage-scaler" id="hud-scaler">
      <div class="hex-shell hex-frame" id="hex-shell">
        <div class="hex-panel">
          <svg class="hex-inner-frame" id="hex-inner-frame" preserveAspectRatio="none" aria-hidden="true"></svg>
          <div class="hex-slots" id="hex-slots"></div>
          <footer class="hex-brief" id="hud-summary"></footer>
        </div>
      </div>
    </div>
  `;

  const scalerEl = root.querySelector<HTMLDivElement>("#hud-scaler")!;
  const shellEl = root.querySelector<HTMLDivElement>("#hex-shell")!;
  const innerFrameEl = root.querySelector<SVGSVGElement>("#hex-inner-frame")!;
  const slotsEl = root.querySelector<HTMLDivElement>("#hex-slots")!;
  const summaryEl = root.querySelector<HTMLElement>("#hud-summary")!;

  const HUD_BASE_WIDTH = 1080;
  const HUD_BASE_HEIGHT = 148;
  const HUD_MIN_HEIGHT = 114;
  let frameWidth = HUD_BASE_WIDTH;
  let frameHeight = HUD_MIN_HEIGHT;

  function updateInnerFrame(width: number, height: number): void {
    const w = Math.max(1, width - 2);
    const h = Math.max(1, height - 2);
    const m = 3;
    const corner = 7;
    const arm = 24;
    innerFrameEl.setAttribute("viewBox", `0 0 ${w} ${h}`);
    innerFrameEl.innerHTML = `
      <path d="M ${m + arm} ${m} H ${m + corner} L ${m} ${m + corner} V ${m + arm}
               M ${w - m - arm} ${m} H ${w - m - corner} L ${w - m} ${m + corner} V ${m + arm}
               M ${m} ${h - m - arm} V ${h - m - corner} L ${m + corner} ${h - m} H ${m + arm}
               M ${w - m} ${h - m - arm} V ${h - m - corner} L ${w - m - corner} ${h - m} H ${w - m - arm}"
            fill="none" stroke="currentColor" stroke-width="1" vector-effect="non-scaling-stroke"/>
    `;
  }

  function syncFrameSize(): void {
    const height = Math.max(HUD_MIN_HEIGHT, Math.round(shellEl.offsetHeight));
    if (height !== frameHeight) {
      frameHeight = height;
      updateInnerFrame(frameWidth, frameHeight);
    }
  }

  function fitViewport(): void {
    const scale = Math.min(
      window.innerWidth / HUD_BASE_WIDTH,
      window.innerHeight / HUD_BASE_HEIGHT,
    );
    if (!Number.isFinite(scale) || scale <= 0) return;
    // 四选一时窗口按卡片节距横向加宽；保持高度缩放不变，画板宽度随窗口比例展开。
    const canvasWidth = Math.max(HUD_BASE_WIDTH, window.innerWidth / scale);
    scalerEl.style.width = `${canvasWidth}px`;
    shellEl.style.width = `${canvasWidth}px`;
    const roundedWidth = Math.round(canvasWidth);
    if (roundedWidth !== frameWidth) {
      frameWidth = roundedWidth;
      frameHeight = Math.max(HUD_MIN_HEIGHT, Math.round(shellEl.offsetHeight));
      updateInnerFrame(frameWidth, frameHeight);
    }
    scalerEl.style.transform = `scale(${scale})`;
  }
  updateInnerFrame(HUD_BASE_WIDTH, HUD_MIN_HEIGHT);
  fitViewport();
  syncFrameSize();
  window.addEventListener("resize", fitViewport);

  function renderSlots(changedMask: boolean[]): void {
    if (!fast) return;
    const heroId = resolveHeroCandidateId(fast, smart);
    const isReroll = Boolean(
      smart?.status === "ok"
        ? smart.advice?.should_reroll
        : fast.local_summary?.should_reroll,
    );
    const slots = alignSlots(fast);
    const slotCount = slots.length;
    shellEl.dataset.slots = String(slotCount);
    shellEl.style.setProperty("--slot-count", String(slotCount));

    const heroIndex = slots.findIndex(
      (cand) => cand !== null && cand.augment_id === heroId,
    );
    const primaryIndex =
      heroIndex >= 0 ? heroIndex : slots.findIndex((cand) => cand !== null);

    slotsEl.innerHTML = slots
      .map((cand, index) => {
        const flashCls = changedMask[index] ? " is-slot-flash" : "";
        if (!cand) {
          return `
            <article class="hex-slot hex-slot--hex hex-slot--empty${flashCls}">
              <div class="hex-slot__head">
                <span class="hex-tier hex-tier--hex">?</span>
                <span class="hex-name">卡 ${index + 1}</span>
              </div>
              <div class="hex-slot__sub"><span>等待识别</span></div>
              <div class="hex-meter" aria-hidden="true">
                <span class="hex-meter__fill hex-meter__fill--hex" style="width:0%"></span>
                <span class="hex-meter__ticks"></span>
              </div>
            </article>
          `;
        }

        const isPrimary = index === primaryIndex;
        const tier = computeTier(cand.all_wilson, fast!.hero.win_rate, cand.all_games);
        const hasSamples = cand.all_games > 0;
        const dimCls = !isPrimary && slotCount >= 3 && index === slotCount - 1 ? " is-dim" : "";
        const slotClass = `hex-slot ${
          isPrimary ? "hex-slot--top" : "hex-slot--hex"
        }${dimCls}${flashCls}`;
        const tierClass = `hex-tier ${isPrimary ? "hex-tier--top" : "hex-tier--hex"}`;
        const fillClass = `hex-meter__fill ${
          isPrimary ? "hex-meter__fill--top" : "hex-meter__fill--hex"
        }`;

        const badge = isPrimary
          ? isReroll
            ? `<span class="hex-pick-badge is-reroll">建议刷新</span>`
            : `<span class="hex-pick-badge">首推</span>`
          : "";
        const pending =
          isPrimary && smartPending
            ? `<span class="hex-pending"><span class="pulse-dot"></span>AI 分析中</span>`
            : "";

        const officialParts: string[] = [];
        if (cand.official_tier) officialParts.push(`评级 ${cand.official_tier}`);
        if (cand.lift != null && Number.isFinite(cand.lift)) {
          officialParts.push(`提升 ${signedPct(cand.lift)}`);
        }
        const officialMetric =
          officialParts.length > 0
            ? `<span class="hex-official">${esc(officialParts.join(" · "))}</span>`
            : "";
        const subParts = [
          officialMetric,
          !officialMetric && cand.top_games > 0
            ? `<span>高分 ${pct(cand.top_wilson)}</span>`
            : "",
          hasSamples
            ? `<span>${esc(formatCompactGames(cand.all_games))}</span>`
            : `<span>暂无样本</span>`,
        ].join("");

        const width = hasSamples ? meterWidth(cand.all_wilson) : 0;

        return `
          <article class="${slotClass}">
            <div class="hex-slot__head">
              <span class="${tierClass}">${esc(tier.label)}</span>
              <span class="hex-name">${esc(cand.augment_name)}</span>
              ${badge}
              <span class="hex-pct">${hasSamples ? pct(cand.all_wilson) : "--"}</span>
            </div>
            <div class="hex-slot__sub">${subParts}${pending}</div>
            <div class="hex-meter" aria-hidden="true">
              <span class="${fillClass}" style="width:${width.toFixed(1)}%"></span>
              <span class="hex-meter__ticks"></span>
            </div>
          </article>
        `;
      })
      .join("");
  }

  function renderSummary(): void {
    if (!fast) return;
    const meta = sourceMetaLabel(fast);
    summaryEl.innerHTML =
      buildBriefHtml(fast, smart) +
      (meta ? `<span class="hex-brief__source num" title="${esc(meta)}">${esc(meta)}</span>` : "");
    syncFrameSize();
  }

  await listen<FastLayerPayload>(eventNames.hudFast, (event) => {
    const payload = event.payload;
    fitViewport();

    const nextSlots = alignSlots(payload);
    const nextIds = nextSlots.map((item) => item?.augment_id ?? null);
    const wasVisible = visible && fast !== null;
    const changedMask = nextIds.map((id, idx) => wasVisible && id !== prevSlotIds[idx]);
    prevSlotIds = nextIds;

    fast = payload;
    smart = null;
    smartPending = !payload.preview;

    renderSlots(changedMask);
    renderSummary();

    shellEl.classList.remove("is-hiding");
    if (!visible) {
      shellEl.classList.remove("is-visible");
      void shellEl.offsetWidth;
      shellEl.classList.add("is-visible");
      visible = true;
    }
  });

  await listen<SmartLayerPayload>(eventNames.hudSmart, (event) => {
    if (fast && event.payload.analysis_id === fast.analysis_id) {
      smart = event.payload;
      smartPending = false;
      // AI 结果会改变首推卡标记与“分析中”提示，无论是否换卡都重绘一次卡片区。
      renderSlots([]);
      renderSummary();
    }
  });

  await listen<void>(eventNames.hudHide, () => {
    visible = false;
    // 自动隐藏代表本轮选卡结束，清空缓存内容，避免之后重新显示旧卡片。
    fast = null;
    smart = null;
    smartPending = false;
    prevSlotIds = [];
    shellEl.classList.remove("is-visible");
    shellEl.classList.add("is-hiding");
  });

  await listen<void>(eventNames.hudShow, () => {
    // 已有 fast 数据则直接恢复显示；尚未收到数据时保持等待下一次 hud-fast。
    if (!fast) return;
    shellEl.classList.remove("is-hiding");
    if (!visible) {
      shellEl.classList.remove("is-visible");
      void shellEl.offsetWidth;
      shellEl.classList.add("is-visible");
      visible = true;
    } else {
      shellEl.classList.add("is-visible");
    }
  });

  await listen<HudThemePayload>(eventNames.hudTheme, (event) => {
    const raw = event.payload.theme;
    const normalized: ProjectTheme =
      raw === "pyre" || raw === "ember" ? "pyre" : raw === "frost" ? "frost" : "eclipse";
    applyTheme(normalized);
  });
}
