import { listen } from "@tauri-apps/api/event";
import { api, eventNames } from "./api";
import {
  applyTheme,
  esc,
  formatCompactGames,
  loadSavedTheme,
  pct,
} from "./dom";
import type {
  ChampSelectAugmentView,
  ChampSelectHeroView,
  ChampSelectHudPayload,
  HudThemePayload,
  ProjectTheme,
} from "./types";

const ARTBOARD_WIDTH = 340;
const ARTBOARD_HEIGHT = 520;

const THEME_NAMES: Record<ProjectTheme, string> = {
  eclipse: "源计划：净化",
  pyre: "源计划：林",
  frost: "源计划：联合",
};

const heroIconCache = new Map<string, string>();
const heroIconInflight = new Set<string>();
const heroIconRetries = new Map<string, number>();
let heroIconRetryTimer: number | null = null;
let activeShell: HTMLElement | null = null;

function firstGlyph(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) return "–";
  return Array.from(trimmed)[0] ?? "–";
}

function signedPct(value: number, digits = 1): string {
  if (!Number.isFinite(value)) return "--";
  const sign = value > 0 ? "+" : "";
  return `${sign}${(value * 100).toFixed(digits)}%`;
}

function rarityClass(rarity: string): string {
  const normalized = rarity.trim().toLowerCase();
  if (normalized === "prismatic" || normalized === "gold" || normalized === "silver") {
    return `cs-rarity--${normalized}`;
  }
  return "cs-rarity--unknown";
}

function renderAvatar(size: "lg" | "sm", hero: ChampSelectHeroView): string {
  const cached = heroIconCache.get(hero.name);
  const nameAttr = ` data-hero-name="${esc(hero.name)}"`;
  const img = cached
    ? `<img class="cs-avatar-img"${nameAttr} src="${esc(cached)}" data-icon-url="${esc(cached)}" alt="" />`
    : `<img class="cs-avatar-img"${nameAttr} alt="" hidden />`;
  const fallbackHidden = cached ? " hidden" : "";
  return `
    <div class="cs-avatar cs-avatar--${size}">
      ${img}
      <span class="cs-avatar__fallback"${fallbackHidden}>${esc(firstGlyph(hero.name))}</span>
    </div>
  `;
}

function applyCachedIcons(shell: HTMLElement): void {
  shell.querySelectorAll<HTMLImageElement>("img.cs-avatar-img[data-hero-name]").forEach((img) => {
    const name = img.dataset.heroName ?? "";
    const url = heroIconCache.get(name);
    if (!url || img.dataset.iconUrl === url) return;
    img.dataset.iconUrl = url;
    img.onload = () => {
      img.hidden = false;
      const fallback = img.parentElement?.querySelector<HTMLElement>(".cs-avatar__fallback");
      if (fallback) fallback.hidden = true;
    };
    img.onerror = () => {
      img.hidden = true;
      img.removeAttribute("src");
      img.dataset.iconUrl = "";
      const fallback = img.parentElement?.querySelector<HTMLElement>(".cs-avatar__fallback");
      if (fallback) fallback.hidden = false;
    };
    img.src = url;
  });
}

function scheduleIconRetry(shell: HTMLElement, names: string[]): void {
  const stillMissing = names.filter(
    (name) => !heroIconCache.has(name) && (heroIconRetries.get(name) ?? 0) < 2,
  );
  if (stillMissing.length === 0) return;
  for (const name of stillMissing) {
    heroIconRetries.set(name, (heroIconRetries.get(name) ?? 0) + 1);
  }
  if (heroIconRetryTimer === null) {
    heroIconRetryTimer = window.setTimeout(() => {
      heroIconRetryTimer = null;
      if (activeShell === shell) hydrateIcons(shell);
    }, 1600);
  }
}

function hydrateIcons(shell: HTMLElement): void {
  applyCachedIcons(shell);
  const missing = new Set<string>();
  shell
    .querySelectorAll<HTMLImageElement>("img.cs-avatar-img[data-hero-name]")
    .forEach((img) => {
      const name = img.dataset.heroName ?? "";
      if (name && !heroIconCache.has(name) && !heroIconInflight.has(name)) {
        missing.add(name);
      }
    });
  if (missing.size === 0) return;
  const names = Array.from(missing);
  for (const name of names) heroIconInflight.add(name);
  void api
    .resolveHeroIcons(names)
    .then((resolved) => {
      for (const name of names) heroIconInflight.delete(name);
      for (const [name, url] of Object.entries(resolved)) {
        if (url) {
          heroIconCache.set(name, url);
          heroIconRetries.delete(name);
        }
      }
      if (activeShell === shell) applyCachedIcons(shell);
      scheduleIconRetry(shell, names);
    })
    .catch(() => {
      for (const name of names) heroIconInflight.delete(name);
      scheduleIconRetry(shell, names);
    });
}

function renderCurrent(
  hero: ChampSelectHeroView | null,
  syncing: boolean,
  unavailable = false,
): string {
  if (!hero) {
    return `
      <section class="cs-current cs-current--empty">
        <div class="cs-current__placeholder">${unavailable ? "数据源暂不可用" : "正在读取选人数据…"}</div>
      </section>
    `;
  }
  const tier = hero.tier.trim();
  const rank = hero.rank > 0 ? `<span class="cs-rank num">#${hero.rank}</span>` : "";
  const wr = syncing ? "--" : pct(hero.win_rate, 1);
  const games = syncing ? (unavailable ? "暂不可用" : "同步中") : formatCompactGames(hero.games);
  return `
    <section class="cs-current">
      <span class="cs-current__bar" aria-hidden="true"></span>
      ${renderAvatar("lg", hero)}
      <div class="cs-current__body">
        <div class="cs-current__eyebrow">当前英雄</div>
        <div class="cs-current__name-row">
          <span class="cs-current__name" title="${esc(hero.name)}">${esc(hero.name)}</span>
          ${tier ? `<span class="cs-tier">${esc(tier)}</span>` : ""}
        </div>
        <div class="cs-current__meta">
          ${rank}
          <span class="cs-current__wr num">${wr}</span>
          <span class="cs-current__games num">${esc(games)}</span>
        </div>
      </div>
    </section>
  `;
}

function renderAugments(
  rows: ChampSelectAugmentView[],
  syncing: boolean,
  unavailable = false,
): string {
  if (syncing && rows.length === 0) {
    const label = unavailable ? "暂不可用…" : "同步中…";
    return [0, 1, 2]
      .map(
        (index) => `
          <div class="cs-aug-row is-placeholder">
            <span class="cs-aug-index num">${index + 1}</span>
            <span class="cs-rarity cs-rarity--unknown"></span>
            <span class="cs-aug-name">${label}</span>
            <span class="cs-aug-wr num">--</span>
          </div>
        `,
      )
      .join("");
  }
  if (rows.length === 0) {
    return `<div class="cs-empty-line">暂无海克斯预告</div>`;
  }
  return rows
    .slice(0, 3)
    .map((row, index) => {
      const subParts: string[] = [];
      if (row.tier.trim()) subParts.push(`评级 ${row.tier.trim()}`);
      if (row.lift > 0) subParts.push(`提升 ${signedPct(row.lift)}`);
      if (row.games > 0) subParts.push(formatCompactGames(row.games));
      return `
        <div class="cs-aug-row">
          <span class="cs-aug-index num">${index + 1}</span>
          <span class="cs-rarity ${rarityClass(row.rarity)}" title="${esc(row.rarity)}"></span>
          <div class="cs-aug-main">
            <span class="cs-aug-name ellipsis" title="${esc(row.name)}">${esc(row.name)}</span>
            <span class="cs-aug-sub num ellipsis">${esc(subParts.join(" · ") || "暂无样本")}</span>
          </div>
          <span class="cs-aug-wr num">${pct(row.win_rate, 1)}</span>
        </div>
      `;
    })
    .join("");
}

function renderBench(
  rows: ChampSelectHeroView[],
  syncing: boolean,
  unavailable = false,
): string {
  if (syncing && rows.length === 0) {
    const label = unavailable ? "暂不可用…" : "同步中…";
    return [0, 1, 2, 3, 4]
      .map(
        (index) => `
          <div class="cs-bench-row is-placeholder">
            <span class="cs-bench-index num">${index + 1}</span>
            <div class="cs-avatar cs-avatar--sm"><span class="cs-avatar__fallback">–</span></div>
            <div class="cs-bench-main"><span class="cs-bench-name">${label}</span></div>
            <div class="cs-bench-stats num"><span class="cs-bench-wr">--</span></div>
          </div>
        `,
      )
      .join("");
  }
  if (rows.length === 0) {
    return `<div class="cs-empty-line">暂无备选英雄</div>`;
  }
  return rows
    .slice(0, 5)
    .map((row, index) => {
      const positive = row.win_rate_delta > 0;
      const deltaClass = positive
        ? "is-positive"
        : row.win_rate_delta < 0
          ? "is-negative"
          : "is-zero";
      const metaParts: string[] = [];
      if (row.tier.trim()) metaParts.push(row.tier.trim());
      if (row.rank > 0) metaParts.push(`#${row.rank}`);
      metaParts.push(formatCompactGames(row.games));
      return `
        <div class="cs-bench-row${positive ? " is-positive" : ""}">
          <span class="cs-bench-index num">${index + 1}</span>
          ${renderAvatar("sm", row)}
          <div class="cs-bench-main">
            <span class="cs-bench-name ellipsis" title="${esc(row.name)}">${esc(row.name)}</span>
            <span class="cs-bench-meta num ellipsis">${esc(metaParts.join(" · "))}</span>
          </div>
          <div class="cs-bench-stats num">
            <span class="cs-bench-wr">${pct(row.win_rate, 1)}</span>
            <span class="cs-bench-delta ${deltaClass}">${signedPct(row.win_rate_delta, 1)}</span>
          </div>
        </div>
      `;
    })
    .join("");
}

function footerMeta(payload: ChampSelectHudPayload | null): string {
  if (!payload) return "";
  return [payload.source_label, payload.band_label, payload.data_date]
    .filter((part) => part.trim() !== "")
    .join(" · ");
}

function renderHud(payload: ChampSelectHudPayload | null, theme: ProjectTheme): string {
  const syncing = Boolean(payload?.syncing);
  const unavailable = Boolean(payload?.unavailable);
  const current = payload?.current ?? null;
  const bench = payload?.bench ?? [];
  const augments = payload?.augment_previews ?? [];
  const heading = unavailable ? "数据源暂不可用" : syncing ? "数据同步中" : "英雄推荐";
  const syncTag = unavailable ? "暂不可用" : "同步中";
  return `
    <div class="cs-frame">
      <div class="cs-panel">
        <div class="cs-top-beam" aria-hidden="true"></div>
        <header class="cs-header">
          <div class="cs-header-title">
            <span class="cs-eyebrow">海克斯大乱斗 · 选人</span>
            <span class="cs-heading">${heading}</span>
          </div>
          ${syncing ? `<span class="cs-sync-tag num">${syncTag}</span>` : ""}
        </header>

        ${renderCurrent(current, syncing, unavailable)}

        <section class="cs-section cs-aug-section" aria-label="海克斯预告">
          <div class="cs-section-head">
            <h2 class="cs-section-title">海克斯预告</h2>
            <span class="cs-section-sub num">Top 3</span>
          </div>
          <div class="cs-aug-list">${renderAugments(augments, syncing, unavailable)}</div>
        </section>

        <section class="cs-section cs-bench-section" aria-label="备选英雄">
          <div class="cs-section-head">
            <h2 class="cs-section-title">备选英雄</h2>
            <span class="cs-section-sub num">Top 5 · 对比当前英雄</span>
          </div>
          <div class="cs-bench-list">${renderBench(bench, syncing, unavailable)}</div>
        </section>

        <footer class="cs-footer">
          <span class="cs-footer-left ellipsis">${esc(footerMeta(payload))}</span>
          <span class="cs-footer-theme">${esc(THEME_NAMES[theme])}</span>
        </footer>
      </div>
    </div>
  `;
}

export async function mountChampSelectHudWindow(root: HTMLElement): Promise<void> {
  document.body.dataset.windowRole = "champ-select";
  let currentTheme = loadSavedTheme();
  applyTheme(currentTheme);

  let payload: ChampSelectHudPayload | null = null;
  let visible = false;

  root.innerHTML = `
    <div class="cs-stage" id="cs-stage">
      <div class="cs-shell" id="cs-shell"></div>
    </div>
  `;
  const stageEl = root.querySelector<HTMLDivElement>("#cs-stage")!;
  const shellEl = root.querySelector<HTMLDivElement>("#cs-shell")!;
  activeShell = shellEl;

  function fitViewport(): void {
    const scale = Math.min(
      window.innerWidth / ARTBOARD_WIDTH,
      window.innerHeight / ARTBOARD_HEIGHT,
    );
    if (!Number.isFinite(scale) || scale <= 0) return;
    stageEl.style.transform = `scale(${scale})`;
  }

  function render(): void {
    shellEl.innerHTML = renderHud(payload, currentTheme);
    hydrateIcons(shellEl);
  }

  function show(): void {
    if (!visible) {
      shellEl.classList.remove("is-visible");
      void shellEl.offsetWidth;
      shellEl.classList.add("is-visible");
      visible = true;
    }
  }

  fitViewport();
  window.addEventListener("resize", fitViewport);
  render();

  await listen<ChampSelectHudPayload>(eventNames.champSelectHudData, (event) => {
    payload = event.payload;
    render();
    fitViewport();
    show();
  });

  await listen<void>(eventNames.champSelectHudShow, () => {
    render();
    show();
  });

  await listen<void>(eventNames.champSelectHudHide, () => {
    visible = false;
    shellEl.classList.remove("is-visible");
  });

  await listen<HudThemePayload>(eventNames.hudTheme, (event) => {
    const raw = event.payload.theme;
    currentTheme =
      raw === "pyre" || raw === "ember" ? "pyre" : raw === "frost" ? "frost" : "eclipse";
    applyTheme(currentTheme);
    render();
  });
}
