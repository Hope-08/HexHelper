import { listen } from "@tauri-apps/api/event";
import "./styles.css";
import { api, eventNames } from "./api";
import { createCalibrationView } from "./calibration";
import { applyTheme, esc, loadSavedTheme, pct, requireElement, showToast } from "./dom";
import { createRecognizeView, type HeaderSnapshot } from "./recognize";
import { createSettingsView } from "./settings";
import type {
  AnalysisErrorPayload,
  AppNoticePayload,
  Bootstrap,
  FastLayerPayload,
  HotkeyConfig,
  HudMode,
  OverlayStatePayload,
  SmartLayerPayload,
  StatusView,
} from "./types";

type DrawerKind = "none" | "calibration" | "settings";

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

const ICONS = {
  gear: `<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>`,
  target: `<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="7"/><line x1="12" y1="2" x2="12" y2="6"/><line x1="12" y1="18" x2="12" y2="22"/><line x1="2" y1="12" x2="6" y2="12"/><line x1="18" y1="12" x2="22" y2="12"/><circle cx="12" cy="12" r="1.5" fill="currentColor"/></svg>`,
  eyeOff: `<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94"/><path d="M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19"/><line x1="2" y1="2" x2="22" y2="22"/></svg>`,
  cursorThrough: `<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 4l7.2 16 2.5-6.3L20 11.2 4 4z"/><line x1="14" y1="14" x2="20" y2="20" stroke-dasharray="2.2 2.2"/></svg>`,
  expand: `<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9"/></svg>`,
  hex: `<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><polygon points="12,2 20.5,7 20.5,17 12,22 3.5,17 3.5,7"/><polygon points="12,7 16.5,9.6 16.5,14.4 12,17 7.5,14.4 7.5,9.6" fill="currentColor" opacity="0.28"/></svg>`,
};

async function bootstrapApp(): Promise<void> {
  applyTheme(loadSavedTheme());

  const appRoot = requireElement<HTMLDivElement>("#app");
  let boot: Bootstrap;
  try {
    boot = await api.bootstrap();
  } catch (error) {
    appRoot.innerHTML = `<div class="fatal">启动失败：${esc(messageOf(error))}</div>`;
    return;
  }

  let status: StatusView = boot.status;
  let clickThrough = boot.click_through;
  let hotkeys: HotkeyConfig = { ...boot.hotkeys };
  let hudMode: HudMode =
    boot.hud_mode === "dock" || boot.hud_mode === "drawer" ? boot.hud_mode : "hud";
  let activeDrawer: DrawerKind = "none";
  let headerState: HeaderSnapshot = {
    hero: null,
    heroIconUrl: null,
    itemIcons: [],
    enemies: [],
    picked: [],
    analyzing: false,
    mode: boot.mode,
  };

  appRoot.innerHTML = `
    <div class="dock-wrap" id="dock-wrap">
      <div class="dock-blade">
        <span class="dock-drag" data-tauri-drag-region title="按住拖动光刃"></span>
        <button type="button" class="dock-trigger" id="btn-dock-analyze">
          <span class="dock-dot"></span>
          <span id="dock-label">F8 识卡</span>
        </button>
        <button type="button" class="dock-expand" id="btn-dock-expand" title="展开面板">
          ${ICONS.expand}
        </button>
        <span class="dock-drag" data-tauri-drag-region title="按住拖动光刃"></span>
        <div class="dock-glow-line" aria-hidden="true"></div>
      </div>
    </div>

    <div class="hud-frame" id="hud-frame">
      <div class="hud-shell">
        <div class="top-notches" aria-hidden="true"></div>
        <header class="topbar">
          <div class="top-left" id="top-left" data-tauri-drag-region></div>
          <div class="top-right">
            <button type="button" id="btn-click-through" class="hud-icon-btn" title="鼠标点穿透">
              ${ICONS.cursorThrough}
            </button>
            <button type="button" id="btn-settings" class="hud-icon-btn" title="设置与配色">
              ${ICONS.gear}
              <span class="warn-dot hidden" id="settings-warn-dot"></span>
            </button>
            <button type="button" id="btn-calibration" class="hud-icon-btn" title="框选对齐与模拟">
              ${ICONS.target}
            </button>
            <button type="button" id="btn-dock" class="hud-icon-btn" title="收起为顶部光刃">
              ${ICONS.eyeOff}
            </button>
            <button type="button" id="btn-analyze" class="analyze-blade"></button>
          </div>
        </header>

        <div id="click-strip" class="click-strip hidden">
          <span>鼠标点穿透已开启 — 按 <kbd id="click-strip-key"></kbd> 恢复点击</span>
        </div>

        <main id="hud-main" class="hud-main"></main>

        <section id="drawer-host" class="drawer-host hidden">
          <div class="drawer-head">
            <div class="drawer-title-wrap">
              <span class="drawer-accent-bar"></span>
              <strong id="drawer-title"></strong>
            </div>
            <button type="button" id="btn-close-drawer" class="drawer-close" title="收起抽屉">关闭 ×</button>
          </div>
          <div id="drawer-content" class="drawer-content"></div>
        </section>
      </div>
    </div>
  `;

  const topLeftEl = requireElement<HTMLDivElement>("#top-left");
  const clickBtn = requireElement<HTMLButtonElement>("#btn-click-through");
  const settingsBtn = requireElement<HTMLButtonElement>("#btn-settings");
  const settingsWarnDot = requireElement<HTMLSpanElement>("#settings-warn-dot");
  const calibrationBtn = requireElement<HTMLButtonElement>("#btn-calibration");
  const dockBtn = requireElement<HTMLButtonElement>("#btn-dock");
  const analyzeBtn = requireElement<HTMLButtonElement>("#btn-analyze");
  const dockLabelEl = requireElement<HTMLSpanElement>("#dock-label");
  const dockAnalyzeBtn = requireElement<HTMLButtonElement>("#btn-dock-analyze");
  const dockExpandBtn = requireElement<HTMLButtonElement>("#btn-dock-expand");
  const clickStripEl = requireElement<HTMLDivElement>("#click-strip");
  const clickStripKeyEl = requireElement<HTMLElement>("#click-strip-key");
  const hudMainEl = requireElement<HTMLElement>("#hud-main");
  const drawerHostEl = requireElement<HTMLElement>("#drawer-host");
  const drawerTitleEl = requireElement<HTMLElement>("#drawer-title");
  const drawerContentEl = requireElement<HTMLDivElement>("#drawer-content");
  const closeDrawerBtn = requireElement<HTMLButtonElement>("#btn-close-drawer");

  const recognize = createRecognizeView(boot.mode, hotkeys, {
    onHeaderChange(snapshot) {
      headerState = snapshot;
      renderTopBar();
    },
    onOpenCalibration() {
      void toggleDrawer("calibration");
    },
    onOpenSettings() {
      void toggleDrawer("settings");
    },
  });

  const calibration = createCalibrationView({
    async onModeReplay(preset) {
      await setDrawer("none");
      await recognize.quickReplay(preset);
    },
    async onSwitchLive() {
      await recognize.switchMode("live");
    },
  });

  const settings = createSettingsView(boot.status, {
    onStatusChange(next) {
      status = next;
      renderChrome();
    },
    onHotkeysSaved(next) {
      hotkeys = { ...next };
      recognize.setHotkeys(hotkeys);
      renderChrome();
      renderTopBar();
    },
    onThemeChange() {
      // 主题色变量已直接作用于 :root，此处无需额外重绘。
    },
  });

  hudMainEl.append(recognize.element);

  function syncBodyHudMode(next: HudMode): void {
    hudMode = next;
    document.body.dataset.hudMode = next;
    if (next === "dock") {
      activeDrawer = "none";
      drawerHostEl.classList.add("hidden");
      settingsBtn.classList.remove("active");
      calibrationBtn.classList.remove("active");
    }
  }

  async function setHudModeRemote(next: HudMode): Promise<void> {
    syncBodyHudMode(next);
    try {
      await api.setHudMode(next);
    } catch (error) {
      showToast(messageOf(error), "error");
    }
  }

  async function setDrawer(target: DrawerKind): Promise<void> {
    activeDrawer = target;
    settingsBtn.classList.toggle("active", target === "settings");
    calibrationBtn.classList.toggle("active", target === "calibration");
    if (target === "none") {
      drawerHostEl.classList.add("hidden");
      drawerContentEl.replaceChildren();
      await setHudModeRemote("hud");
      return;
    }
    drawerTitleEl.textContent = target === "settings" ? "设置与源计划配色" : "框选对齐与模拟体验";
    drawerContentEl.replaceChildren(
      target === "settings" ? settings.element : calibration.element,
    );
    drawerHostEl.classList.remove("hidden");
    await setHudModeRemote("drawer");
    if (target === "settings") {
      settings.onShow();
    } else {
      calibration.onShow(headerState.mode);
    }
  }

  async function toggleDrawer(target: Exclude<DrawerKind, "none">): Promise<void> {
    if (activeDrawer === target) {
      await setDrawer("none");
    } else {
      await setDrawer(target);
    }
  }

  function renderTopBar(): void {
    const { hero, heroIconUrl, itemIcons, picked, analyzing, mode } = headerState;
    if (hero) {
      const portrait = heroIconUrl
        ? `<img class="hero-avatar-img" src="${heroIconUrl}" alt="${esc(hero.name)}" />`
        : `<div class="hero-avatar-fallback">${ICONS.hex}</div>`;

      const itemsHtml =
        itemIcons.length > 0
          ? `<div class="build-icons" title="常用核心三件套">${itemIcons
              .map((item) =>
                item.url
                  ? `<span class="item-slot" title="${esc(item.name)}"><img src="${item.url}" alt="${esc(
                      item.name,
                    )}" /></span>`
                  : `<span class="item-slot text-fallback" title="${esc(item.name)}">${esc(
                      item.name.slice(0, 1),
                    )}</span>`,
              )
              .join("")}</div>`
          : "";

      const pickedHtml =
        picked.length > 0
          ? `<button type="button" class="picked-pill" id="btn-top-clear-picked" title="本局已拿：${esc(
              picked.join("、"),
            )}（点击清空开新局）">已拿 ${picked.length} · 清空</button>`
          : "";

      const modeTag =
        mode.mode === "replay"
          ? `<span class="replay-tag">模拟</span>`
          : "";

      topLeftEl.innerHTML = `
        <div class="hero-avatar" data-tauri-drag-region>${portrait}</div>
        <div class="hero-meta" data-tauri-drag-region>
          <strong class="hero-name" data-tauri-drag-region>${esc(hero.name)}</strong>
          <span class="hero-wr" data-tauri-drag-region>${pct(hero.win_rate)}</span>
        </div>
        ${itemsHtml}
        ${pickedHtml}
        ${modeTag}
      `;
    } else {
      const patchText = status.patch ? status.patch : "待更新";
      topLeftEl.innerHTML = `
        <div class="brand-lockup" data-tauri-drag-region>
          <span class="brand-hex" data-tauri-drag-region>${ICONS.hex}</span>
          <span class="brand-title" data-tauri-drag-region>HEXHELPER</span>
          <span class="brand-patch" data-tauri-drag-region>${esc(patchText)}</span>
        </div>
      `;
    }

    analyzeBtn.disabled = analyzing;
    analyzeBtn.innerHTML = analyzing
      ? `<span class="mini-spin"></span><span>识卡中…</span>`
      : `<span>${esc(hotkeys.trigger_analyze)} 识卡</span>`;
    dockLabelEl.textContent = analyzing ? "识卡中…" : `${hotkeys.trigger_analyze} 识卡`;
  }

  function renderChrome(): void {
    const ready = status.bundle_ready && status.ocr_ready;
    settingsWarnDot.classList.toggle("hidden", ready);
    clickBtn.classList.toggle("active", clickThrough);
    clickBtn.title = `鼠标点穿透（${hotkeys.toggle_click_through}）`;
    dockBtn.title = `收起为顶部光刃（${hotkeys.toggle_visibility}）`;
    clickStripEl.classList.toggle("hidden", !clickThrough);
    clickStripKeyEl.textContent = hotkeys.toggle_click_through;
  }

  topLeftEl.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    if (target.closest("#btn-top-clear-picked")) {
      void recognize.clearPicked();
    }
  });

  clickBtn.addEventListener("click", async () => {
    try {
      clickThrough = await api.toggleClickThrough();
      renderChrome();
    } catch (error) {
      showToast(messageOf(error), "error");
    }
  });

  settingsBtn.addEventListener("click", () => {
    void toggleDrawer("settings");
  });

  calibrationBtn.addEventListener("click", () => {
    void toggleDrawer("calibration");
  });

  dockBtn.addEventListener("click", () => {
    void setHudModeRemote("dock");
  });

  closeDrawerBtn.addEventListener("click", () => {
    void setDrawer("none");
  });

  analyzeBtn.addEventListener("click", () => {
    void (async () => {
      if (activeDrawer !== "none") {
        await setDrawer("none");
      }
      await recognize.triggerAnalysis();
    })();
  });

  dockAnalyzeBtn.addEventListener("click", () => {
    void (async () => {
      await setHudModeRemote("hud");
      await recognize.triggerAnalysis();
    })();
  });

  dockExpandBtn.addEventListener("click", () => {
    void setHudModeRemote("hud");
  });

  await listen<FastLayerPayload>(eventNames.fast, (event) => {
    if (hudMode === "dock") {
      syncBodyHudMode("hud");
    }
    recognize.onFast(event.payload);
  });

  await listen<SmartLayerPayload>(eventNames.smart, (event) => {
    recognize.onSmart(event.payload);
  });

  await listen<AnalysisErrorPayload>(eventNames.error, (event) => {
    if (hudMode === "dock") {
      syncBodyHudMode("hud");
    }
    recognize.onError(event.payload);
    showToast(event.payload.message, "error");
  });

  await listen<OverlayStatePayload>(eventNames.overlayState, (event) => {
    clickThrough = event.payload.click_through;
    const nextMode = event.payload.hud_mode;
    if (nextMode === "dock" || nextMode === "hud" || nextMode === "drawer") {
      syncBodyHudMode(nextMode);
    }
    renderChrome();
  });

  await listen<AppNoticePayload>(eventNames.notice, (event) => {
    showToast(event.payload.message, "error");
  });

  syncBodyHudMode(hudMode);
  renderChrome();
  renderTopBar();
}

void bootstrapApp();
