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

function buildSummaryHtml(
  fast: FastLayerPayload,
  smart: SmartLayerPayload | null,
  smartPending: boolean,
): string {
  if (smart?.status === "ok" && smart.advice) {
    const advice = smart.advice;
    const badge = advice.should_reroll
      ? `<span class="sum-pill is-reroll">建议刷新 · ${esc(advice.pick)}</span>`
      : `<span class="sum-pill">AI 首推 · ${esc(advice.pick)}</span>`;

    const segs = [
      advice.counter_note && advice.counter_note !== "—"
        ? `<span class="sum-k">阵容</span><span class="sum-v">${esc(advice.counter_note)}</span>`
        : "",
      advice.synergy && !advice.synergy.startsWith("无明显") && advice.synergy !== "—"
        ? `<span class="sum-k">联动</span><span class="sum-v">${esc(advice.synergy)}</span>`
        : "",
      advice.build_shift && advice.build_shift !== "—"
        ? `<span class="sum-k">出装</span><span class="sum-v">${esc(advice.build_shift)}</span>`
        : "",
    ].filter(Boolean);

    const body =
      segs.join('<span class="sum-dot">·</span>') ||
      `<span class="sum-v">${esc(advice.pick)}综合表现最好</span>`;

    return `${badge}<div class="sum-line">${body}</div>`;
  }

  const fallback = fast.local_summary;
  const pickName = fallback?.pick ?? fast.ranked[0]?.augment_name ?? "";
  const badge = fallback?.should_reroll
    ? `<span class="sum-pill is-reroll">建议刷新</span>`
    : `<span class="sum-pill is-local">大数据推荐${pickName ? ` · ${esc(pickName)}` : ""}</span>`;
  const text = fallback
    ? `<span class="sum-v">${esc(fallback.headline)}</span>${
        fallback.detail
          ? `<span class="sum-dot">·</span><span class="sum-v dim">${esc(fallback.detail)}</span>`
          : ""
      }`
    : `<span class="sum-v">已按大数据胜率排序</span>`;
  const pending = smartPending
    ? `<span class="sum-pending"><span class="pulse-dot"></span>AI 分析中</span>`
    : "";

  return `${badge}<div class="sum-line">${text}</div>${pending}`;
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
      <div class="holo-shell" id="holo-shell">
        <svg class="chassis-chrome" viewBox="0 0 1080 114" preserveAspectRatio="none" aria-hidden="true">
          <path d="M 11 1 L 1070 1 L 1079 10 L 1079 104 L 1070 113 L 10 113 L 1 104 L 1 11 Z"
                fill="none" stroke="rgba(226,232,240,0.14)" stroke-width="1"/>
          <path d="M 1 38 L 1 11 L 11 1 L 124 1"
                fill="none" stroke="rgba(241,245,249,0.54)" stroke-width="1.5"/>
        </svg>
        <div class="holo-grid" id="holo-grid"></div>
        <div class="holo-divider" id="holo-divider" aria-hidden="true">
          <span class="div-glow" id="div-glow"></span>
          <span class="div-line"></span>
        </div>
        <footer class="hud-summary" id="hud-summary"></footer>
      </div>
    </div>
  `;

  const scalerEl = root.querySelector<HTMLDivElement>("#hud-scaler")!;
  const shellEl = root.querySelector<HTMLDivElement>("#holo-shell")!;
  const chassisEl = root.querySelector<SVGSVGElement>(".chassis-chrome")!;
  const gridEl = root.querySelector<HTMLDivElement>("#holo-grid")!;
  const divGlowEl = root.querySelector<HTMLSpanElement>("#div-glow")!;
  const summaryEl = root.querySelector<HTMLElement>("#hud-summary")!;

  const HUD_BASE_WIDTH = 1080;
  const HUD_BASE_HEIGHT = 114;
  let chassisWidth = HUD_BASE_WIDTH;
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
    // 画板宽度按整像素比较，避免 resize 的微小浮点抖动反复重建 chassis SVG。
    const roundedWidth = Math.round(canvasWidth);
    if (roundedWidth !== chassisWidth) {
      chassisWidth = roundedWidth;
      chassisEl.setAttribute("viewBox", `0 0 ${roundedWidth} 114`);
      chassisEl.innerHTML = `
        <path d="M 11 1 L ${roundedWidth - 10} 1 L ${roundedWidth - 1} 10 L ${roundedWidth - 1} 104 L ${roundedWidth - 10} 113 L 10 113 L 1 104 L 1 11 Z"
              fill="none" stroke="rgba(226,232,240,0.14)" stroke-width="1"/>
        <path d="M 1 38 L 1 11 L 11 1 L 124 1"
              fill="none" stroke="rgba(241,245,249,0.54)" stroke-width="1.5"/>
      `;
    }
    scalerEl.style.transform = `scale(${scale})`;
  }
  fitViewport();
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
    const cellPct = 100 / slotCount;
    let heroSlotIndex = 0;
    shellEl.dataset.slots = String(slotCount);
    gridEl.style.setProperty("--slot-count", String(slotCount));

    gridEl.innerHTML = slots
      .map((cand, index) => {
        const flashCls = changedMask[index] ? " is-slot-flash" : "";
        if (!cand) {
          return `
            <article class="holo-card is-empty${flashCls}">
              <div class="card-top-slot"></div>
              <div class="card-body">
                <div class="card-left">
                  <div class="card-top-row"><span class="rank-text">卡 ${index + 1}</span></div>
                  <div class="card-sub">等待识别</div>
                </div>
                <div class="card-wr muted-wr">--</div>
              </div>
            </article>
          `;
        }

        const isHero = cand.augment_id === heroId;
        if (isHero) heroSlotIndex = index;
        const tier = computeTier(cand.all_wilson, fast!.hero.win_rate, cand.all_games);
        const rankText = isHero
          ? isReroll
            ? `${tier.label} · 相对最稳`
            : `${tier.label} · 首推`
          : tier.label;

        const subLine = [
          cand.top_games > 0 ? `高分 ${pct(cand.top_wilson)}` : "",
          formatCompactGames(cand.all_games),
        ]
          .filter(Boolean)
          .join(" · ");

        const topRow = isHero
          ? `<div class="card-top-slot is-hero-slot">
               <span class="hero-kicker">HERO PICK</span>
               <span class="hero-laser" aria-hidden="true"><span class="laser-flare"></span></span>
             </div>`
          : `<div class="card-top-slot"></div>`;

        return `
          <article class="holo-card${isHero ? " is-hero" : ""}${flashCls}">
            ${topRow}
            <div class="card-body">
              <div class="card-left">
                <div class="card-top-row">
                  <span class="rank-text${isHero ? " is-hero-rank" : ""}">${esc(rankText)}</span>
                </div>
                <div class="card-sub">${esc(subLine || "暂无样本")}</div>
              </div>
              <div class="card-wr">${cand.all_games > 0 ? pct(cand.all_wilson) : "--"}</div>
            </div>
          </article>
        `;
      })
      .join("");

    // 让中间分界线的发光段精准对齐到当前首推卡正下方（3 卡与 4 卡共用同一套比例）
    divGlowEl.style.width = `${cellPct * 0.972}%`;
    divGlowEl.style.left = `${heroSlotIndex * cellPct + cellPct * 0.014}%`;
  }

  function renderSummary(): void {
    if (!fast) return;
    summaryEl.innerHTML = buildSummaryHtml(fast, smart, smartPending);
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
      const prevHero = resolveHeroCandidateId(fast, smart);
      smart = event.payload;
      smartPending = false;
      const nextHero = resolveHeroCandidateId(fast, smart);
      if (prevHero !== nextHero) {
        renderSlots([]);
      }
      renderSummary();
    }
  });

  await listen<void>(eventNames.hudHide, () => {
    visible = false;
    // 自动隐藏代表本轮选卡结束，清空缓存内容，避免之后按 F10 重新显示旧卡片。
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
