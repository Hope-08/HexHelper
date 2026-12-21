import { listen } from "@tauri-apps/api/event";
import { api, eventNames } from "./api";
import {
  applyTheme,
  esc,
  formatNumber,
  loadSavedTheme,
  pct,
} from "./dom";
import type {
  HudThemePayload,
  ItemHudCoreRow,
  ItemHudMode,
  ItemHudPayload,
  ItemHudTopItem,
  ProjectTheme,
} from "./types";

const ARTBOARD_SIZE: Record<ItemHudMode, { width: number; height: number }> = {
  full: { width: 400, height: 560 },
  compact: { width: 380, height: 440 },
};
const ALT_ROW_COUNT: Record<ItemHudMode, number> = { full: 4, compact: 2 };
const TOP_ITEM_COUNT = 10;
const CORE_METER_MIN = 22;

const THEME_NAMES: Record<ProjectTheme, string> = {
  eclipse: "源计划：净化",
  pyre: "源计划：林",
  frost: "源计划：联合",
};

/** 核心路线/备选行使用短名以便在 3 列 76px 槽位内显示，Top 10 保留完整名称。 */
const ITEM_SHORT_NAMES: Record<string, string> = {
  灭世者的死亡之帽: "死亡之帽",
  兰德里的折磨: "兰德里",
  兰德里的苦楚: "兰德里",
  鬼索的狂暴之刃: "狂暴之刃",
  破败王者之刃: "破败王者",
};

const iconCache = new Map<string, string>();
const iconInflight = new Set<string>();
const iconRetries = new Map<string, number>();
let iconRetryTimer: number | null = null;
let activeShell: HTMLElement | null = null;

function shortItemName(name: string): string {
  return ITEM_SHORT_NAMES[name] ?? name;
}

function firstGlyph(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) return "–";
  return Array.from(trimmed)[0] ?? "–";
}

function meterWidth(winRate: number): number {
  if (!Number.isFinite(winRate)) return CORE_METER_MIN;
  const percent = winRate * 100;
  return Math.max(CORE_METER_MIN, Math.min(100, ((percent - 45) / 15) * 100));
}

/** 副指标：优先场次，其次出场率，双源对照弹窗复用同一规则。 */
export function secondaryMetric(item: {
  games: number | null;
  pick_rate: number | null;
}): string {
  if (item.games != null) return `${formatNumber(item.games)}场`;
  if (item.pick_rate != null) return `出场 ${pct(item.pick_rate, 1)}`;
  return "–";
}

function renderItemFlags(item: { low_sample: boolean; low_share: boolean }): string {
  const flags: string[] = [];
  if (item.low_sample) flags.push('<span class="ih-low-sample-tag">低样本</span>');
  if (item.low_share) flags.push('<span class="ih-low-share-tag">低占比</span>');
  return flags.join("");
}

function renderNativeIcon(
  size: "lg" | "sm" | "xs",
  itemName: string,
  glyph: string,
  sync = false,
): string {
  const cached = itemName ? iconCache.get(itemName) : undefined;
  const nameAttr = itemName ? ` data-item-name="${esc(itemName)}"` : "";
  const img = cached
    ? `<img class="ih-icon-img"${nameAttr} src="${esc(cached)}" data-icon-url="${esc(cached)}" alt="" />`
    : `<img class="ih-icon-img"${nameAttr} alt="" hidden />`;
  const fallbackHidden = cached ? " hidden" : "";
  return `
    <div class="ih-native-icon ih-native-icon--${size}${sync ? " is-sync" : ""}">
      ${img}
      <span class="ih-native-icon__fallback"${fallbackHidden}>${esc(glyph)}</span>
    </div>
  `;
}

function applyCachedIcons(shell: HTMLElement): void {
  shell.querySelectorAll<HTMLImageElement>("img.ih-icon-img[data-item-name]").forEach((img) => {
    const name = img.dataset.itemName ?? "";
    const url = iconCache.get(name);
    if (!url || img.dataset.iconUrl === url) return;
    img.dataset.iconUrl = url;
    img.onload = () => {
      img.hidden = false;
      const fallback = img.parentElement?.querySelector<HTMLElement>(".ih-native-icon__fallback");
      if (fallback) fallback.hidden = true;
    };
    img.onerror = () => {
      img.hidden = true;
      img.removeAttribute("src");
      img.dataset.iconUrl = "";
      const fallback = img.parentElement?.querySelector<HTMLElement>(".ih-native-icon__fallback");
      if (fallback) fallback.hidden = false;
    };
    img.src = url;
  });
}

function hydrateIcons(shell: HTMLElement): void {
  applyCachedIcons(shell);
  const missing = new Set<string>();
  shell
    .querySelectorAll<HTMLImageElement>("img.ih-icon-img[data-item-name]")
    .forEach((img) => {
      const name = img.dataset.itemName ?? "";
      if (name && !iconCache.has(name) && !iconInflight.has(name)) {
        missing.add(name);
      }
    });
  if (missing.size === 0) return;
  const names = Array.from(missing);
  for (const name of names) iconInflight.add(name);
  void api
    .resolveItemIcons(names)
    .then((resolved) => {
      for (const name of names) iconInflight.delete(name);
      for (const [name, url] of Object.entries(resolved)) {
        if (url) {
          iconCache.set(name, url);
          iconRetries.delete(name);
        }
      }
      if (activeShell) applyCachedIcons(activeShell);
      // 网络抖动导致部分图标缺失时，最多自动补拉两轮。
      const stillMissing = names.filter(
        (name) => !iconCache.has(name) && (iconRetries.get(name) ?? 0) < 2,
      );
      if (stillMissing.length > 0) {
        for (const name of stillMissing) {
          iconRetries.set(name, (iconRetries.get(name) ?? 0) + 1);
        }
        if (iconRetryTimer === null) {
          iconRetryTimer = window.setTimeout(() => {
            iconRetryTimer = null;
            if (activeShell) hydrateIcons(activeShell);
          }, 1500);
        }
      }
    })
    .catch(() => {
      for (const name of names) iconInflight.delete(name);
      const stillMissing = names.filter(
        (name) => (iconRetries.get(name) ?? 0) < 2,
      );
      if (stillMissing.length > 0) {
        for (const name of stillMissing) {
          iconRetries.set(name, (iconRetries.get(name) ?? 0) + 1);
        }
        if (iconRetryTimer === null) {
          iconRetryTimer = window.setTimeout(() => {
            iconRetryTimer = null;
            if (activeShell) hydrateIcons(activeShell);
          }, 1500);
        }
      }
    });
}

function renderHeroBuild(
  row: ItemHudCoreRow | undefined,
  syncing: boolean,
  unavailable = false,
): string {
  if (syncing) {
    const placeholderText = unavailable ? "暂不可用" : "同步中";
    const placeholders = [0, 1, 2]
      .map(
        () => `
          <div class="ih-hero-item">
            ${renderNativeIcon("lg", "", "–", true)}
            <span class="ih-hero-item-name is-dim">${placeholderText}</span>
          </div>`,
      )
      .join('<span class="ih-hero-arrow">›</span>');
    return `
      <div class="ih-hero-build is-sync">
        <span class="ih-hero-bar"></span>
        <div class="ih-hero-head">
          <div class="ih-hero-label-row">
            <span class="ih-pill">首推</span>
            <span class="ih-hero-label">核心三件套</span>
          </div>
          <div class="ih-hero-stats">
            <span class="ih-hero-wr is-dim">–</span>
          </div>
        </div>
        <div class="ih-hero-icons">${placeholders}</div>
        <div class="ih-hero-meter"></div>
      </div>
    `;
  }
  if (!row) {
    return `
      <div class="ih-hero-build is-empty">
        <span class="ih-hero-bar"></span>
        <div class="ih-hero-head">
          <div class="ih-hero-label-row">
            <span class="ih-pill">首推</span>
            <span class="ih-hero-label">核心三件套</span>
          </div>
          <div class="ih-hero-stats">
            <span class="ih-hero-wr is-dim">–</span>
          </div>
        </div>
        <div class="ih-hero-empty">暂无核心路线</div>
        <div class="ih-hero-meter"></div>
      </div>
    `;
  }

  const iconCells = row.items
    .slice(0, 3)
    .map((fullName) => {
      const displayName = shortItemName(fullName);
      return `
        <div class="ih-hero-item" title="${esc(fullName)}">
          ${renderNativeIcon("lg", fullName, firstGlyph(displayName))}
          <span class="ih-hero-item-name">${esc(displayName)}</span>
        </div>`;
    })
    .join('<span class="ih-hero-arrow">›</span>');

  return `
    <div class="ih-hero-build">
      <span class="ih-hero-bar"></span>
      <div class="ih-hero-head">
        <div class="ih-hero-label-row">
          <span class="ih-pill">首推</span>
          <span class="ih-hero-label">核心三件套</span>
          ${renderItemFlags(row)}
        </div>
        <div class="ih-hero-stats">
          <span class="ih-hero-wr">${pct(row.win_rate, 1)}</span>
          <span class="ih-hero-games">${esc(secondaryMetric(row))}</span>
        </div>
      </div>
      <div class="ih-hero-icons">${iconCells}</div>
      <div class="ih-hero-meter">
        <div class="ih-hero-meter-fill" style="width:${meterWidth(row.win_rate).toFixed(1)}%"></div>
      </div>
    </div>
  `;
}

function renderAltRow(
  index: number,
  row: ItemHudCoreRow | undefined,
  syncing: boolean,
): string {
  const rank = index + 1;
  if (syncing) {
    const icons = [0, 1, 2]
      .map(() => renderNativeIcon("sm", "", "–", true))
      .join("");
    return `
      <div class="ih-alt-row is-placeholder">
        <span class="ih-alt-rank">${rank}</span>
        <div class="ih-alt-icons">${icons}</div>
        <span class="ih-alt-names is-dim">–</span>
        <div class="ih-alt-stats">
          <span class="ih-alt-wr is-dim">–</span>
        </div>
      </div>
    `;
  }
  if (!row) return "";

  const icons = row.items
    .slice(0, 3)
    .map((fullName) => renderNativeIcon("sm", fullName, firstGlyph(shortItemName(fullName))))
    .join("");
  const displayNames = row.items.map(shortItemName).join(" › ");
  return `
    <div class="ih-alt-row">
      <span class="ih-alt-rank">${rank}</span>
      <div class="ih-alt-icons">${icons}</div>
      <div class="ih-alt-body">
        <span class="ih-alt-names" title="${esc(row.items.join(" › "))}">${esc(displayNames)}</span>
        ${renderItemFlags(row)}
      </div>
      <div class="ih-alt-stats">
        <span class="ih-alt-wr">${pct(row.win_rate, 1)}</span>
        <span class="ih-alt-games">${esc(secondaryMetric(row))}</span>
      </div>
    </div>
  `;
}

function renderAltHint(
  payload: ItemHudPayload | null,
  syncing: boolean,
  mode: ItemHudMode,
): string {
  if (payload?.unavailable) {
    return `<div class="ih-alt-hint">腾讯国服接口暂不可用，稍后自动重试；可切回 aramhex-data</div>`;
  }
  if (syncing || !payload || mode !== "full" || payload.cores.length >= 5) return "";
  const text =
    payload.source === "aramhex"
      ? "aramhex 仅提供 3 套核心路线 · 切换腾讯源查看 5 套"
      : "暂无更多核心路线";
  return `<div class="ih-alt-hint">${esc(text)}</div>`;
}

function renderTopCell(
  index: number,
  item: ItemHudTopItem | undefined,
  syncing: boolean,
  unavailable = false,
): string {
  if (syncing) {
    const rank = index + 1;
    const name =
      index === 0 ? (unavailable ? "腾讯源暂不可用…" : "装备数据同步中…") : "–";
    return `
      <div class="ih-top-cell is-placeholder">
        <span class="ih-top-rank">${rank}</span>
        ${renderNativeIcon("xs", "", "–", true)}
        <div class="ih-top-content">
          <div class="ih-top-left">
            <span class="ih-top-name">${esc(name)}</span>
          </div>
          <div class="ih-top-right">
            <span class="ih-top-wr">–</span>
            <span class="ih-top-games">–</span>
          </div>
        </div>
      </div>
    `;
  }
  if (!item) return "";

  const isFirst = index === 0;
  const flags = renderItemFlags(item);
  return `
    <div class="ih-top-cell${isFirst ? " is-first" : ""}">
      <span class="ih-top-rank">${item.rank}</span>
      ${renderNativeIcon("xs", item.name, firstGlyph(item.name))}
      <div class="ih-top-content">
        <div class="ih-top-left">
          <span class="ih-top-name" title="${esc(item.name)}">${esc(item.name)}</span>
          ${flags ? `<span class="ih-top-flags">${flags}</span>` : ""}
        </div>
        <div class="ih-top-right">
          <span class="ih-top-wr">${pct(item.win_rate, 1)}</span>
          <span class="ih-top-games">${esc(secondaryMetric(item))}</span>
        </div>
      </div>
    </div>
  `;
}

function footerMeta(payload: ItemHudPayload | null, syncing: boolean): string {
  if (!payload) return syncing ? "同步中" : "";
  return [payload.source_label, payload.band_label, payload.data_date]
    .filter((part) => part.trim() !== "")
    .join(" · ");
}

function renderHud(
  payload: ItemHudPayload | null,
  theme: ProjectTheme,
  mode: ItemHudMode,
): string {
  const syncing = !payload || payload.syncing;
  const unavailable = Boolean(payload?.unavailable);
  const heroName = payload?.hero_name || "等待对局";
  const tag = unavailable ? "暂不可用" : payload?.tag || (syncing ? "同步中" : "核心推荐");
  const cores = payload?.cores ?? [];
  const top10 = payload?.top10 ?? [];
  const heroRow = syncing ? undefined : cores[0];
  const altCount = ALT_ROW_COUNT[mode];
  const altHtml = syncing
    ? Array.from({ length: altCount }, (_, index) =>
        renderAltRow(index + 1, undefined, true),
      ).join("")
    : cores
        .slice(1, 1 + altCount)
        .map((row, index) => renderAltRow(index + 1, row, false))
        .join("");
  const topHtml = syncing
    ? Array.from({ length: TOP_ITEM_COUNT }, (_, index) =>
        renderTopCell(index, undefined, true, unavailable),
      ).join("")
    : top10
        .slice(0, TOP_ITEM_COUNT)
        .map((item, index) => renderTopCell(index, item, false))
        .join("");
  const topSub = unavailable
    ? "腾讯源暂不可用"
    : syncing
      ? "同步中"
      : payload?.source === "tencent"
        ? "国服胜率"
        : "高分段胜率";

  return `
    <div class="ih-artboard mode-${mode}">
      <div class="ih-frame">
        <div class="ih-panel">
          <div class="ih-top-beam" aria-hidden="true"></div>
          <header class="ih-header">
            <div class="ih-header-text">
              <div class="ih-eyebrow">出装方案</div>
              <div class="ih-hero-name">${esc(heroName)}</div>
            </div>
            <span class="ih-tag">${esc(tag)}</span>
          </header>

          ${renderHeroBuild(heroRow, syncing, unavailable)}
          <div class="ih-alt-list">${altHtml}</div>
          ${renderAltHint(payload, syncing, mode)}

          <section class="ih-top-section">
            <div class="ih-top-head">
              <h2 class="ih-top-title">单件装备 Top 10</h2>
              <span class="ih-top-sub">${esc(topSub)}</span>
            </div>
            <div class="ih-top-grid">${topHtml}</div>
          </section>

          <footer class="ih-footer">
            <span class="ih-footer-left">${esc(footerMeta(payload, syncing))}</span>
            <span class="ih-footer-theme">${esc(THEME_NAMES[theme])}</span>
          </footer>
        </div>
      </div>
    </div>
  `;
}

export async function mountItemHudWindow(root: HTMLElement): Promise<void> {
  document.body.dataset.windowRole = "item-hud";
  let currentTheme = loadSavedTheme();
  applyTheme(currentTheme);

  let payload: ItemHudPayload | null = null;
  let mode: ItemHudMode = "full";
  let visible = false;

  root.innerHTML = `
    <div class="ih-stage mode-full" id="ih-stage">
      <div class="ih-shell mode-full" id="ih-shell"></div>
    </div>
  `;
  const stageEl = root.querySelector<HTMLDivElement>("#ih-stage")!;
  const shellEl = root.querySelector<HTMLDivElement>("#ih-shell")!;
  activeShell = shellEl;

  function applyMode(next: ItemHudMode): void {
    if (next === mode) return;
    mode = next;
    const nextClass = next === "full" ? "mode-full" : "mode-compact";
    const prevClass = next === "full" ? "mode-compact" : "mode-full";
    for (const el of [stageEl, shellEl]) {
      el.classList.remove(prevClass);
      el.classList.add(nextClass);
    }
  }

  function fitViewport(): void {
    const { width, height } = ARTBOARD_SIZE[mode];
    const scale = Math.min(window.innerWidth / width, window.innerHeight / height);
    if (!Number.isFinite(scale) || scale <= 0) return;
    stageEl.style.transform = `scale(${scale})`;
  }

  function render(): void {
    shellEl.innerHTML = renderHud(payload, currentTheme, mode);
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

  await listen<ItemHudPayload>(eventNames.itemHudData, (event) => {
    payload = event.payload;
    applyMode(event.payload.mode === "compact" ? "compact" : "full");
    render();
    fitViewport();
    show();
  });

  await listen<void>(eventNames.itemHudShow, () => {
    render();
    show();
  });

  await listen<void>(eventNames.itemHudHide, () => {
    visible = false;
    shellEl.classList.remove("is-visible");
  });

  await listen<void>(eventNames.itemHudClear, () => {
    payload = null;
    visible = false;
    shellEl.classList.remove("is-visible");
    render();
  });

  await listen<HudThemePayload>(eventNames.hudTheme, (event) => {
    const raw = event.payload.theme;
    currentTheme =
      raw === "pyre" || raw === "ember" ? "pyre" : raw === "frost" ? "frost" : "eclipse";
    applyTheme(currentTheme);
    render();
  });
}
