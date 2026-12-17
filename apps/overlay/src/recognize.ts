import { api } from "./api";
import {
  computeTier,
  esc,
  formatCompactGames,
  pct,
  protocolLabel,
  rarityLabel,
  requireElement,
  tagMeta,
} from "./dom";
import type {
  AnalysisErrorPayload,
  FastLayerPayload,
  HotkeyConfig,
  ModeRequest,
  ModeView,
  SmartLayerPayload,
} from "./types";

export interface RecognizeController {
  element: HTMLElement;
  onFast(payload: FastLayerPayload): void;
  onSmart(payload: SmartLayerPayload): void;
  onError(payload: AnalysisErrorPayload): void;
  setHotkeys(hotkeys: HotkeyConfig): void;
}

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

export function createRecognizeView(
  initialMode: ModeView,
  hotkeys: HotkeyConfig,
): RecognizeController {
  let mode: ModeView = { ...initialMode };
  let currentHotkeys: HotkeyConfig = { ...hotkeys };
  let customImage = initialMode.replay_image;
  let customMatch = initialMode.replay_match_json;
  let fast: FastLayerPayload | null = null;
  let smart: SmartLayerPayload | null = null;
  let analyzing = false;
  let smartPending = false;
  let errorMessage: string | null = null;
  let modeMessage: string | null = null;
  let picked: string[] = [];

  const element = document.createElement("div");
  element.className = "view";
  element.id = "view-recognize";
  element.innerHTML = `
    <section class="command-deck">
      <div class="deck-main">
        <div class="mode-switch" id="mode-switch"></div>
        <button id="btn-analyze" class="btn-hex-primary">
          <span class="btn-hex-label">识卡分析</span>
          <kbd id="analyze-kbd"></kbd>
        </button>
      </div>
      <div id="replay-bar"></div>
      <div id="rec-mode-message" class="inline-note hidden"></div>
      <div id="rec-error" class="alert error hidden"></div>
    </section>
    <div id="fast-panel"></div>
    <div id="smart-panel"></div>
    <section class="picked-bar" id="picked-panel"></section>
  `;

  const modeSwitch = requireElement<HTMLDivElement>("#mode-switch", element);
  const replayBar = requireElement<HTMLDivElement>("#replay-bar", element);
  const analyzeButton = requireElement<HTMLButtonElement>("#btn-analyze", element);
  const modeMessageEl = requireElement<HTMLDivElement>("#rec-mode-message", element);
  const errorEl = requireElement<HTMLDivElement>("#rec-error", element);
  const fastPanel = requireElement<HTMLDivElement>("#fast-panel", element);
  const smartPanel = requireElement<HTMLDivElement>("#smart-panel", element);
  const pickedPanel = requireElement<HTMLElement>("#picked-panel", element);

  function renderModeArea(): void {
    const live = mode.mode === "live";
    modeSwitch.innerHTML = `
      <button class="seg-item ${live ? "active" : ""}" data-mode="live">实机</button>
      <button class="seg-item ${!live ? "active" : ""}" data-mode="replay">回放</button>
    `;
    if (live) {
      replayBar.innerHTML = "";
      return;
    }
    replayBar.innerHTML = `
      <div class="replay-strip">
        <span class="replay-label">快速样本</span>
        <div class="replay-pills">
          <button class="pill-btn ${mode.replay_preset === "1080p" ? "active" : ""}" data-replay-preset="1080p">1080p</button>
          <button class="pill-btn ${mode.replay_preset === "3440x1440" ? "active" : ""}" data-replay-preset="3440x1440">21:9 带鱼屏</button>
        </div>
        <details class="replay-custom-details">
          <summary>自定义路径</summary>
          <div class="custom-replay-box">
            <label>截图路径
              <input id="custom-image-input" type="text" value="${esc(customImage)}" placeholder="例如 F:\\screenshots\\augments.png" spellcheck="false" />
            </label>
            <label>对局 JSON
              <input id="custom-match-input" type="text" value="${esc(customMatch)}" placeholder="fixtures/allgamedata_sample.json" spellcheck="false" />
            </label>
            <div class="custom-replay-foot">
              <span class="muted truncate" title="${esc(mode.replay_image)}">${esc(mode.replay_image)}</span>
              <button id="btn-apply-custom-replay" class="btn small">应用</button>
            </div>
          </div>
        </details>
      </div>
    `;
  }

  function renderStatusAndMessages(): void {
    analyzeButton.disabled = analyzing;
    analyzeButton.innerHTML = analyzing
      ? `<span class="spinner sm"></span><span class="btn-hex-label">识别中…</span><kbd>${esc(currentHotkeys.trigger_analyze)}</kbd>`
      : `<span class="btn-hex-label">识卡分析</span><kbd>${esc(currentHotkeys.trigger_analyze)}</kbd>`;

    if (modeMessage) {
      modeMessageEl.textContent = modeMessage;
      modeMessageEl.classList.remove("hidden");
    } else {
      modeMessageEl.classList.add("hidden");
    }
    if (errorMessage) {
      errorEl.textContent = errorMessage;
      errorEl.classList.remove("hidden");
    } else {
      errorEl.classList.add("hidden");
    }
  }

  function renderFast(): void {
    if (!fast) {
      const tip = analyzing
        ? `<div class="hero-empty analyzing"><span class="spinner"></span><div><strong>正在截取画面并运行本地 OCR</strong><p>约 0.1–0.4 秒先出 Wilson 极速排名，随后异步刷新军师建议</p></div></div>`
        : mode.mode === "live"
          ? `<div class="hero-empty">
               <div class="empty-sigil">◈</div>
               <strong>等待三选一海克斯</strong>
               <p>进入无边框海克斯大乱斗后按 <kbd>${esc(currentHotkeys.trigger_analyze)}</kbd>，立即读取阵容并评分</p>
             </div>`
          : `<div class="hero-empty">
               <div class="empty-sigil">◈</div>
               <strong>离线回放已就绪</strong>
               <p>点击上方「1080p」或「21:9 带鱼屏」样本，立即体验真实 ONNX OCR 与推荐效果</p>
             </div>`;
      fastPanel.innerHTML = tip;
      return;
    }

    const hero = fast.hero;
    const enemies = fast.enemies.length
      ? fast.enemies.map((enemy) => `<span class="enemy-tag">${esc(enemy)}</span>`).join("")
      : `<span class="muted">敌方未知</span>`;
    const topBuild = hero.core_builds.length
      ? `<div class="build-strip"><span class="build-k">三件套</span><span class="build-v">${esc(
          hero.core_builds[0].join(" › "),
        )}</span></div>`
      : "";

    const notice = fast.notice ? `<div class="alert warn">${esc(fast.notice)}</div>` : "";
    const maxWilson = Math.max(
      0.55,
      ...fast.ranked.map((item) => Math.max(item.all_wilson, item.top_wilson)),
    );
    const minWilson = 0.36;

    const cards = fast.ranked.length
      ? fast.ranked
          .map((candidate, index) => {
            const tier = computeTier(candidate.all_wilson, hero.win_rate, candidate.all_games);
            const selected = picked.includes(candidate.augment_name);
            const barRatio =
              candidate.all_games > 0
                ? Math.max(
                    8,
                    Math.min(
                      100,
                      ((candidate.all_wilson - minWilson) / Math.max(0.08, maxWilson - minWilson)) *
                        100,
                    ),
                  )
                : 0;
            const tags = candidate.tags
              .map((tag) => {
                const meta = tagMeta(tag);
                return `<span class="tag ${meta.cls}">${esc(meta.label)}</span>`;
              })
              .join("");
            const isTop = index === 0 && candidate.all_games > 0;
            const desc = candidate.description
              ? `<p class="aug-desc" title="${esc(candidate.description)}">${esc(candidate.description)}</p>`
              : "";
            const topSegment =
              candidate.top_games > 0
                ? `<span class="stat-sep"></span><span>高分 <b>${pct(candidate.top_wilson)}</b></span>`
                : "";
            return `
              <article class="aug-card rarity-${esc(candidate.rarity)}${isTop ? " is-best" : ""}${
                selected ? " is-picked" : ""
              }">
                <div class="aug-top">
                  <span class="tier-badge ${tier.cls}">${esc(tier.label)}</span>
                  <div class="aug-identity">
                    <div class="aug-name-row">
                      <strong class="aug-name">${esc(candidate.augment_name)}</strong>
                      <span class="rarity-chip rarity-${esc(candidate.rarity)}">${esc(
                        rarityLabel(candidate.rarity),
                      )}</span>
                      ${isTop ? `<span class="best-badge">首选</span>` : ""}
                    </div>
                    ${tags ? `<div class="aug-tags">${tags}</div>` : ""}
                  </div>
                  <div class="aug-score-col">
                    <strong class="wilson-num">${
                      candidate.all_games > 0 ? pct(candidate.all_wilson) : "--"
                    }</strong>
                    <button class="pick-btn${selected ? " done" : ""}" data-mark-picked="${esc(
                      candidate.augment_name,
                    )}" ${selected ? "disabled" : ""}>${selected ? "已选" : "+ 选"}</button>
                  </div>
                </div>
                <div class="aug-bar-row">
                  <div class="wr-track">
                    <div class="wr-fill ${tier.cls}" style="width:${barRatio.toFixed(1)}%"></div>
                  </div>
                  <div class="aug-substats">
                    <span>胜率 <b>${candidate.all_games > 0 ? pct(candidate.all_win_rate) : "--"}</b></span>
                    <span>${formatCompactGames(candidate.all_games)}</span>
                    ${topSegment}
                  </div>
                </div>
                ${desc}
              </article>
            `;
          })
          .join("")
      : `<div class="hero-empty"><strong>未识别到有效海克斯</strong><p>请到「校准」页对齐三个红框后再试</p></div>`;

    const ocrMatchedCount = fast.ocr_slots.filter((s) => Boolean(s.matched_name)).length;
    const ocrRows = fast.ocr_slots
      .map((slot) => {
        const match = slot.matched_name
          ? `<strong>${esc(slot.matched_name)}</strong> <span class="muted">(${(
              slot.match_score ?? 0
            ).toFixed(2)})</span>`
          : `<span class="warn-text">未匹配</span>`;
        return `
          <div class="ocr-line">
            <span class="ocr-idx">槽 ${slot.slot + 1}</span>
            <span class="ocr-txt">${slot.raw_text ? esc(slot.raw_text) : "（空）"}</span>
            <span class="muted">${(slot.ocr_confidence * 100).toFixed(0)}%</span>
            <span class="ocr-res">${match}</span>
          </div>
        `;
      })
      .join("");

    fastPanel.innerHTML = `
      <section class="match-banner">
        <div class="match-hero-line">
          <div class="hero-id">
            <strong class="hero-name">${esc(hero.name)}</strong>
            <span class="hero-wr">${pct(hero.win_rate)}</span>
          </div>
          <div class="enemy-strip">${enemies}</div>
        </div>
        ${topBuild}
      </section>
      ${notice}
      <section class="aug-list">${cards}</section>
      <details class="debug-fold">
        <summary>
          <span>识别详情 (${ocrMatchedCount}/${fast.ocr_slots.length})</span>
          <span class="muted">${fast.elapsed_ms} ms · ${fast.image_width}×${fast.image_height}</span>
        </summary>
        <div class="ocr-debug-list">
          ${ocrRows}
          <div class="ocr-meta muted">${esc(fast.source_label)} · ${esc(fast.layout_source)}</div>
        </div>
      </details>
    `;
  }

  function renderSmart(): void {
    if (!fast && !smart && !smartPending) {
      smartPanel.innerHTML = "";
      return;
    }
    if (smartPending) {
      smartPanel.innerHTML = `
        <section class="advisor-card pending">
          <div class="advisor-head">
            <span class="advisor-title">战术军师</span>
            <span class="advisor-thinking"><span class="spinner sm"></span>结合阵容推演中…</span>
          </div>
        </section>
      `;
      return;
    }
    if (!smart) {
      smartPanel.innerHTML = "";
      return;
    }

    const metaParts = [
      smart.protocol ? protocolLabel(smart.protocol) : "",
      smart.elapsed_ms ? `${(smart.elapsed_ms / 1000).toFixed(1)}s` : "",
    ].filter(Boolean);

    if (smart.status === "ok" && smart.advice) {
      const advice = smart.advice;
      const rerollCls = advice.should_reroll ? "reroll-yes" : "reroll-no";
      const rerollText = advice.should_reroll ? "建议重随" : "直接拿";
      smartPanel.innerHTML = `
        <section class="advisor-card ready">
          <div class="advisor-head">
            <div class="advisor-verdict">
              <span class="advisor-kicker">军师裁决</span>
              <strong class="advisor-pick">${esc(advice.pick)}</strong>
            </div>
            <div class="advisor-badges">
              <span class="verdict-pill ${rerollCls}">${rerollText}</span>
              ${
                advice.confidence
                  ? `<span class="conf-pill">置信 ${esc(advice.confidence)}</span>`
                  : ""
              }
            </div>
          </div>
          <div class="advisor-points">
            <div class="advisor-row">
              <span class="advisor-key">联动</span>
              <p>${esc(advice.synergy || "无明显质变")}</p>
            </div>
            <div class="advisor-row">
              <span class="advisor-key">针对</span>
              <p>${esc(advice.counter_note || "—")}</p>
            </div>
            <div class="advisor-row">
              <span class="advisor-key">出装</span>
              <p>${esc(advice.build_shift || "保持常规核心三件套")}</p>
            </div>
          </div>
          <details class="debug-fold compact">
            <summary>
              <span>原始 JSON</span>
              <span class="muted">${esc(metaParts.join(" · "))}</span>
            </summary>
            <pre class="raw-pre">${esc(smart.raw_json ?? JSON.stringify(advice, null, 2))}</pre>
          </details>
        </section>
      `;
      return;
    }

    const kind = smart.status === "skipped" ? "warn" : "error";
    smartPanel.innerHTML = `
      <section class="advisor-card">
        <div class="advisor-head">
          <span class="advisor-title">战术军师</span>
          <span class="muted">${esc(metaParts.join(" · "))}</span>
        </div>
        <div class="alert ${kind}">${esc(smart.message)}</div>
      </section>
    `;
  }

  function renderPicked(): void {
    const chips = picked.length
      ? picked.map((name) => `<span class="picked-chip">${esc(name)}</span>`).join("")
      : `<span class="muted">本局暂未标记已选强化</span>`;
    pickedPanel.innerHTML = `
      <div class="picked-left">
        <span class="picked-label">已选 <b>${picked.length}</b></span>
        <div class="picked-chips">${chips}</div>
      </div>
      ${
        picked.length > 0
          ? `<button id="btn-clear-picked" class="link-btn">新局清空</button>`
          : ""
      }
    `;
  }

  function renderAll(): void {
    renderStatusAndMessages();
    renderFast();
    renderSmart();
    renderPicked();
  }

  async function setModeRequest(request: ModeRequest): Promise<ModeView | null> {
    try {
      const next = await api.setMode(request);
      mode = next;
      customImage = next.replay_image;
      customMatch = next.replay_match_json;
      modeMessage = null;
      renderModeArea();
      renderStatusAndMessages();
      renderFast();
      return next;
    } catch (error) {
      modeMessage = messageOf(error);
      renderStatusAndMessages();
      return null;
    }
  }

  async function switchMode(target: "live" | "replay"): Promise<void> {
    if (target === "live") {
      await setModeRequest({ mode: "live" });
      return;
    }
    const preset = mode.replay_preset || "1080p";
    await setModeRequest({
      mode: "replay",
      replay_preset: preset,
      replay_image: preset === "custom" ? customImage.trim() : undefined,
      replay_match_json: preset === "custom" ? customMatch.trim() : undefined,
    });
  }

  async function quickReplay(preset: string): Promise<void> {
    const next = await setModeRequest({ mode: "replay", replay_preset: preset });
    if (!next) return;
    await triggerAnalysis();
  }

  async function applyCustomReplay(): Promise<void> {
    const imageInput = element.querySelector<HTMLInputElement>("#custom-image-input");
    const matchInput = element.querySelector<HTMLInputElement>("#custom-match-input");
    customImage = imageInput ? imageInput.value : customImage;
    customMatch = matchInput ? matchInput.value : customMatch;
    if (!customImage.trim()) {
      modeMessage = "请填写自定义截图路径";
      renderStatusAndMessages();
      return;
    }
    const next = await setModeRequest({
      mode: "replay",
      replay_preset: "custom",
      replay_image: customImage.trim(),
      replay_match_json: customMatch.trim(),
    });
    if (next) {
      modeMessage = "已应用自定义回放路径，点击「识卡分析」开始";
      renderStatusAndMessages();
    }
  }

  async function triggerAnalysis(): Promise<void> {
    if (analyzing) return;
    analyzing = true;
    smartPending = true;
    smart = null;
    fast = null;
    errorMessage = null;
    modeMessage = null;
    renderAll();
    try {
      await api.triggerAnalysis();
    } catch (error) {
      analyzing = false;
      smartPending = false;
      errorMessage = messageOf(error);
      renderAll();
    }
  }

  async function markPicked(name: string): Promise<void> {
    try {
      picked = await api.markPicked(name);
      renderFast();
      renderPicked();
    } catch (error) {
      errorMessage = messageOf(error);
      renderStatusAndMessages();
    }
  }

  async function clearPicked(): Promise<void> {
    try {
      picked = await api.clearPicked();
      renderFast();
      renderPicked();
      modeMessage = "已清空本局已选海克斯";
      renderStatusAndMessages();
    } catch (error) {
      errorMessage = messageOf(error);
      renderStatusAndMessages();
    }
  }

  element.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const modeButton = target.closest<HTMLButtonElement>("[data-mode]");
    if (modeButton) {
      void switchMode(modeButton.dataset.mode === "replay" ? "replay" : "live");
      return;
    }
    const presetButton = target.closest<HTMLButtonElement>("[data-replay-preset]");
    if (presetButton) {
      const preset = presetButton.dataset.replayPreset;
      if (preset) void quickReplay(preset);
      return;
    }
    if (target.closest("#btn-apply-custom-replay")) {
      void applyCustomReplay();
      return;
    }
    if (target.closest("#btn-analyze")) {
      void triggerAnalysis();
      return;
    }
    const markButton = target.closest<HTMLButtonElement>("[data-mark-picked]");
    if (markButton) {
      const name = markButton.dataset.markPicked;
      if (name) void markPicked(name);
      return;
    }
    if (target.closest("#btn-clear-picked")) {
      void clearPicked();
    }
  });

  renderModeArea();
  renderAll();

  return {
    element,
    onFast(payload: FastLayerPayload) {
      fast = payload;
      analyzing = false;
      errorMessage = null;
      picked = payload.picked;
      smartPending = true;
      renderStatusAndMessages();
      renderFast();
      renderPicked();
      renderSmart();
    },
    onSmart(payload: SmartLayerPayload) {
      smart = payload;
      smartPending = false;
      renderSmart();
    },
    onError(payload: AnalysisErrorPayload) {
      analyzing = false;
      smartPending = false;
      errorMessage = payload.message;
      renderStatusAndMessages();
      renderFast();
      renderSmart();
    },
    setHotkeys(next: HotkeyConfig) {
      currentHotkeys = { ...next };
      renderStatusAndMessages();
    },
  };
}
