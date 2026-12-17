import { listen } from "@tauri-apps/api/event";
import "./styles.css";
import { api, eventNames } from "./api";
import { createCalibrationView } from "./calibration";
import { esc, requireElement, showToast } from "./dom";
import { createRecognizeView } from "./recognize";
import { createSettingsView } from "./settings";
import type {
  AnalysisErrorPayload,
  AppNoticePayload,
  Bootstrap,
  FastLayerPayload,
  HotkeyConfig,
  OverlayStatePayload,
  SmartLayerPayload,
  StatusView,
} from "./types";

type TabKey = "recognize" | "calibration" | "settings";

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

async function bootstrapApp(): Promise<void> {
  const appRoot = requireElement<HTMLDivElement>("#app");
  let boot: Bootstrap;
  try {
    boot = await api.bootstrap();
  } catch (error) {
    appRoot.innerHTML = `<div class="fatal">启动失败：${esc(messageOf(error))}</div>`;
    return;
  }

  appRoot.innerHTML = `
    <div class="shell">
      <header class="topbar">
        <div class="brand-drag" data-tauri-drag-region>
          <svg class="hex-sigil" data-tauri-drag-region viewBox="0 0 24 24" aria-hidden="true">
            <polygon points="12,1.8 21,7 21,17 12,22.2 3,17 3,7" fill="none" stroke="currentColor" stroke-width="1.6"/>
            <polygon points="12,6.2 17,9.1 17,14.9 12,17.8 7,14.9 7,9.1" fill="currentColor" opacity="0.22"/>
            <circle cx="12" cy="12" r="2.2" fill="currentColor"/>
          </svg>
          <span class="brand-name" data-tauri-drag-region>HexHelper</span>
          <button id="btn-patch-badge" class="patch-pill" title="查看数据与模型状态"></button>
        </div>
        <nav class="nav-tabs" id="tabs" aria-label="主导航">
          <button class="nav-tab active" data-tab="recognize">战局</button>
          <button class="nav-tab" data-tab="calibration">校准</button>
          <button class="nav-tab" data-tab="settings">设置</button>
        </nav>
        <div class="win-controls">
          <button id="btn-click-through" class="win-btn" title="切换鼠标穿透">透</button>
          <button id="btn-hide" class="win-btn" title="隐藏浮窗">隐</button>
        </div>
      </header>
      <div id="click-banner" class="click-banner hidden">
        <span>鼠标穿透已开启</span>
        <span>按 <kbd id="banner-key"></kbd> 恢复交互</span>
      </div>
      <main class="views" id="views"></main>
      <footer class="hud-footer" id="hud-footer"></footer>
    </div>
  `;

  let status: StatusView = boot.status;
  let clickThrough = boot.click_through;
  let hotkeys: HotkeyConfig = { ...boot.hotkeys };
  let activeTab: TabKey = "recognize";

  const recognize = createRecognizeView(boot.mode, hotkeys);
  const calibration = createCalibrationView();
  const settings = createSettingsView(boot.status, {
    onStatusChange(next) {
      status = next;
      renderStatusMeta();
    },
    onHotkeysSaved(next) {
      hotkeys = { ...next };
      recognize.setHotkeys(hotkeys);
      renderChrome();
    },
  });

  const viewsRoot = requireElement<HTMLElement>("#views");
  viewsRoot.append(recognize.element, calibration.element, settings.element);

  const viewMap: Record<TabKey, HTMLElement> = {
    recognize: recognize.element,
    calibration: calibration.element,
    settings: settings.element,
  };
  const clickButton = requireElement<HTMLButtonElement>("#btn-click-through");
  const hideButton = requireElement<HTMLButtonElement>("#btn-hide");
  const patchBadge = requireElement<HTMLButtonElement>("#btn-patch-badge");
  const tabsEl = requireElement<HTMLElement>("#tabs");
  const hudFooter = requireElement<HTMLElement>("#hud-footer");
  const clickBanner = requireElement<HTMLDivElement>("#click-banner");
  const bannerKey = requireElement<HTMLElement>("#banner-key");

  function renderStatusMeta(): void {
    const ready = status.bundle_ready && status.ocr_ready;
    patchBadge.className = `patch-pill ${ready ? "ready" : "warn"}`;
    patchBadge.innerHTML = `<span class="dot"></span><span>${esc(status.patch ?? "未同步")}</span>`;
    patchBadge.title = ready
      ? `补丁 ${status.patch ?? "-"} · 数据与 OCR 就绪（点击打开设置）`
      : `${status.bundle_ready ? "数据就绪" : "数据未同步"} / ${status.ocr_ready ? "OCR就绪" : "OCR未就绪"}（点击打开设置）`;

    const readyText = ready
      ? `<span class="foot-ok">数据/OCR 就绪</span>`
      : `<span class="foot-warn">${!status.bundle_ready ? "待同步数据" : "待下载OCR"}</span>`;

    hudFooter.innerHTML = `
      <div class="foot-keys">
        <span><kbd>${esc(hotkeys.trigger_analyze)}</kbd> 识卡</span>
        <span><kbd>${esc(hotkeys.toggle_click_through)}</kbd> 穿透</span>
        <span><kbd>${esc(hotkeys.toggle_visibility)}</kbd> 显隐</span>
      </div>
      <div class="foot-state">${readyText}</div>
    `;
  }

  function renderChrome(): void {
    clickButton.classList.toggle("active", clickThrough);
    clickButton.textContent = clickThrough ? "穿透" : "透";
    clickButton.title = `切换鼠标穿透（${hotkeys.toggle_click_through}）`;
    hideButton.title = `隐藏浮窗（${hotkeys.toggle_visibility}）`;
    clickBanner.classList.toggle("hidden", !clickThrough);
    bannerKey.textContent = hotkeys.toggle_click_through;
    renderStatusMeta();
  }

  function setActiveTab(tab: TabKey): void {
    activeTab = tab;
    tabsEl.querySelectorAll<HTMLButtonElement>(".nav-tab").forEach((button) => {
      button.classList.toggle("active", button.dataset.tab === tab);
    });
    (Object.keys(viewMap) as TabKey[]).forEach((key) => {
      viewMap[key].classList.toggle("active", key === tab);
    });
    if (tab === "calibration") calibration.onShow();
    if (tab === "settings") settings.onShow();
  }

  tabsEl.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const button = target.closest<HTMLButtonElement>("[data-tab]");
    if (!button) return;
    const tab = button.dataset.tab;
    if (tab === "recognize" || tab === "calibration" || tab === "settings") {
      setActiveTab(tab);
    }
  });

  patchBadge.addEventListener("click", () => {
    setActiveTab("settings");
  });

  clickButton.addEventListener("click", async () => {
    try {
      clickThrough = await api.toggleClickThrough();
      renderChrome();
    } catch (error) {
      showToast(messageOf(error), "error");
    }
  });

  hideButton.addEventListener("click", async () => {
    try {
      await api.toggleVisibility();
    } catch (error) {
      showToast(messageOf(error), "error");
    }
  });

  await listen<FastLayerPayload>(eventNames.fast, (event) => {
    recognize.onFast(event.payload);
    if (activeTab !== "recognize") {
      setActiveTab("recognize");
    }
  });
  await listen<SmartLayerPayload>(eventNames.smart, (event) => {
    recognize.onSmart(event.payload);
  });
  await listen<AnalysisErrorPayload>(eventNames.error, (event) => {
    recognize.onError(event.payload);
    showToast(event.payload.message, "error");
  });
  await listen<OverlayStatePayload>(eventNames.overlayState, (event) => {
    clickThrough = event.payload.click_through;
    renderChrome();
  });
  await listen<AppNoticePayload>(eventNames.notice, (event) => {
    showToast(event.payload.message, "error");
  });

  renderChrome();
  setActiveTab("recognize");
}

void bootstrapApp();
