import { api } from "./api";
import { esc, requireElement } from "./dom";
import type {
  CalibrationOcrResult,
  CalibrationView,
  LayoutConfig,
  ModeView,
  NormRect,
  PixelBox,
} from "./types";

export interface CalibrationCallbacks {
  onModeReplay(preset: string): Promise<void>;
  onSwitchLive(): Promise<void>;
}

export interface CalibrationController {
  element: HTMLElement;
  onShow(mode: ModeView): void;
}

interface DragState {
  index: number;
  mode: "move" | "resize";
  startX: number;
  startY: number;
  origin: PixelBox;
  scaleX: number;
  scaleY: number;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function normToPixelBox(slot: NormRect, width: number, height: number): PixelBox {
  const x = clamp(Math.round(width / 2 + slot.dx * height), 0, width);
  const y = clamp(Math.round(height / 2 + slot.dy * height), 0, height);
  const w = clamp(Math.round(slot.w * height), 0, width - x);
  const h = clamp(Math.round(slot.h * height), 0, height - y);
  return { x, y, w, h };
}

function layoutToBoxes(layout: LayoutConfig, width: number, height: number): PixelBox[] {
  return layout.slots.map((slot) => normToPixelBox(slot, width, height));
}

function frameKey(view: CalibrationView | null): string | null {
  if (!view?.frame) return null;
  return `${view.frame.width}x${view.frame.height}|${view.frame.source}`;
}

export function createCalibrationView(callbacks: CalibrationCallbacks): CalibrationController {
  let view: CalibrationView | null = null;
  let currentMode: ModeView | null = null;
  let boxes: PixelBox[] = [];
  let selected = 0;
  let ocrResult: CalibrationOcrResult | null = null;
  let busy = false;
  let message: { text: string; kind: "info" | "error" | "success" } | null = null;
  let drag: DragState | null = null;
  let lastImageUrl = "";

  const element = document.createElement("div");
  element.className = "drawer-body cal-layout";
  element.innerHTML = `
    <div class="cal-left">
      <div class="cal-top-bar">
        <div class="cal-pills">
          <button type="button" class="pill-blade" data-cal-preset="1080p">载入 1080p 示例</button>
          <button type="button" class="pill-blade" data-cal-preset="3440x1440">载入 21:9 示例</button>
          <button type="button" class="pill-blade ghost" id="cal-refresh-frame">刷新刚截的图</button>
        </div>
        <span id="cal-res-tag" class="mono-dim"></span>
      </div>
      <div id="cal-empty" class="cal-empty">
        <strong>还没有可对齐的画面</strong>
        <p>先在游戏里按一次识卡，或点上方示例图试试红框对齐</p>
      </div>
      <div id="cal-stage-wrap" class="cal-stage-wrap hidden">
        <div id="cal-stage" class="cal-stage">
          <img id="cal-image" alt="游戏选卡预览图" draggable="false" />
          <div id="cal-overlay" class="cal-overlay"></div>
        </div>
      </div>
    </div>
    <div class="cal-right">
      <div class="cal-card">
        <div class="cal-card-title">拖动 3 个框套住海克斯名字</div>
        <p class="cal-tip">如果换了电脑或分辨率认不准，把框拖到三张卡标题上，点「记住这个位置」即可，每台电脑只需调一次。</p>
        <div class="cal-btn-stack">
          <button type="button" id="cal-save" class="blade-primary">记住这个位置</button>
          <div class="cal-btn-row">
            <button type="button" id="cal-test" class="pill-blade">测一下能不能认准</button>
            <button type="button" id="cal-reset" class="pill-blade ghost">还原默认</button>
          </div>
        </div>
        <div id="cal-message" class="inline-msg hidden"></div>
        <div id="cal-ocr-result" class="cal-result-list"></div>
      </div>

      <div class="cal-card compact">
        <div class="cal-card-title">识卡模式切换</div>
        <div class="mode-row">
          <button type="button" class="pill-blade" id="cal-mode-live">游戏实机</button>
          <button type="button" class="pill-blade" data-run-replay="1080p">模拟 1080p</button>
          <button type="button" class="pill-blade" data-run-replay="3440x1440">模拟 21:9</button>
        </div>
        <details class="mini-fold">
          <summary>载入本地自定义截图</summary>
          <div class="custom-path-row">
            <input id="cal-custom-path" type="text" placeholder="粘贴 PNG / JPG 截图完整路径" spellcheck="false" />
            <button type="button" class="pill-blade" id="cal-load-custom">载入</button>
          </div>
        </details>
      </div>
    </div>
  `;

  const resTagEl = requireElement<HTMLSpanElement>("#cal-res-tag", element);
  const emptyEl = requireElement<HTMLDivElement>("#cal-empty", element);
  const stageWrap = requireElement<HTMLDivElement>("#cal-stage-wrap", element);
  const stage = requireElement<HTMLDivElement>("#cal-stage", element);
  const imageEl = requireElement<HTMLImageElement>("#cal-image", element);
  const overlay = requireElement<HTMLDivElement>("#cal-overlay", element);
  const messageEl = requireElement<HTMLDivElement>("#cal-message", element);
  const ocrResultEl = requireElement<HTMLDivElement>("#cal-ocr-result", element);
  const testButton = requireElement<HTMLButtonElement>("#cal-test", element);
  const saveButton = requireElement<HTMLButtonElement>("#cal-save", element);
  const resetButton = requireElement<HTMLButtonElement>("#cal-reset", element);
  const customPathInput = requireElement<HTMLInputElement>("#cal-custom-path", element);
  const liveBtn = requireElement<HTMLButtonElement>("#cal-mode-live", element);

  function syncBoxGeometry(): void {
    if (!view?.frame) return;
    const { width, height } = view.frame;
    boxes.forEach((box, index) => {
      const boxEl = overlay.querySelector<HTMLElement>(`[data-box-index="${index}"]`);
      if (!boxEl) return;
      boxEl.style.left = `${(box.x / width) * 100}%`;
      boxEl.style.top = `${(box.y / height) * 100}%`;
      boxEl.style.width = `${(box.w / width) * 100}%`;
      boxEl.style.height = `${(box.h / height) * 100}%`;
    });
  }

  function renderBoxes(): void {
    if (!view?.frame || boxes.length !== 3) {
      overlay.innerHTML = "";
      return;
    }
    const { width, height } = view.frame;
    overlay.innerHTML = boxes
      .map((box, index) => {
        const left = (box.x / width) * 100;
        const top = (box.y / height) * 100;
        const boxWidth = (box.w / width) * 100;
        const boxHeight = (box.h / height) * 100;
        return `
          <div class="cal-box${index === selected ? " selected" : ""}" data-box-index="${index}" style="left:${left}%;top:${top}%;width:${boxWidth}%;height:${boxHeight}%">
            <span class="cal-box-label">卡 ${index + 1}</span>
            <span class="cal-handle" title="拖动右下角缩放大小"></span>
          </div>
        `;
      })
      .join("");
  }

  function renderMessage(): void {
    if (!message) {
      messageEl.classList.add("hidden");
      return;
    }
    messageEl.textContent = message.text;
    messageEl.dataset.kind = message.kind;
    messageEl.classList.remove("hidden");
  }

  function renderOcrResult(): void {
    if (!ocrResult) {
      ocrResultEl.innerHTML = "";
      return;
    }
    const okCount = ocrResult.slots.filter((slot) => Boolean(slot.matched_name)).length;
    const rows = ocrResult.slots
      .map((slot) => {
        const right = slot.matched_name
          ? `<span class="ok-txt">${esc(slot.matched_name)}</span>`
          : `<span class="warn-txt">没认出来</span>`;
        return `
          <div class="cal-res-row">
            <span class="cal-res-idx">卡 ${slot.slot + 1}</span>
            <span class="cal-res-raw">${slot.raw_text ? esc(slot.raw_text) : "（空白）"}</span>
            ${right}
          </div>
        `;
      })
      .join("");
    ocrResultEl.innerHTML = `
      <div class="cal-res-head">
        <span>测试结果（${okCount}/3 认准）</span>
        <span class="mono-dim">${ocrResult.elapsed_ms} ms</span>
      </div>
      ${rows}
    `;
  }

  function render(): void {
    const frame = view?.frame ?? null;
    liveBtn.classList.toggle("active", !currentMode || currentMode.mode === "live");
    if (frame) {
      resTagEl.textContent = `${frame.width} × ${frame.height}`;
      emptyEl.classList.add("hidden");
      stageWrap.classList.remove("hidden");
      if (lastImageUrl !== frame.image_data_url) {
        lastImageUrl = frame.image_data_url;
        imageEl.src = frame.image_data_url;
      }
      renderBoxes();
    } else {
      resTagEl.textContent = "";
      emptyEl.classList.remove("hidden");
      stageWrap.classList.add("hidden");
      overlay.innerHTML = "";
    }
    const disabled = busy || !frame;
    testButton.disabled = disabled;
    saveButton.disabled = disabled;
    resetButton.disabled = disabled;
    testButton.textContent = busy ? "识别中…" : "测一下能不能认准";
    renderMessage();
    renderOcrResult();
  }

  function applyView(next: CalibrationView, keepSameFrame: boolean): void {
    const previousKey = frameKey(view);
    const nextKey = frameKey(next);
    view = next;
    const canKeep =
      keepSameFrame &&
      previousKey !== null &&
      previousKey === nextKey &&
      boxes.length === 3;
    if (next.frame && !canKeep) {
      boxes = layoutToBoxes(next.layout, next.frame.width, next.frame.height);
      selected = 0;
      ocrResult = null;
    }
    if (!next.frame) {
      boxes = [];
      ocrResult = null;
    }
    render();
  }

  async function refresh(force: boolean): Promise<void> {
    if (busy) return;
    busy = true;
    render();
    try {
      const next = await api.getCalibrationView();
      applyView(next, !force);
      if (force) {
        message = { text: "已刷新刚刚截取的画面", kind: "info" };
      }
    } catch (error) {
      message = { text: messageOf(error), kind: "error" };
    } finally {
      busy = false;
      render();
    }
  }

  async function loadPreset(preset: string): Promise<void> {
    if (busy) return;
    busy = true;
    render();
    try {
      const next = await api.loadCalibrationFrame({ preset });
      applyView(next, false);
      message = { text: `已载入 ${preset} 示例画面`, kind: "info" };
    } catch (error) {
      message = { text: messageOf(error), kind: "error" };
    } finally {
      busy = false;
      render();
    }
  }

  async function loadCustomPath(): Promise<void> {
    if (busy) return;
    const path = customPathInput.value.trim();
    if (!path) {
      message = { text: "请先粘贴截图文件路径", kind: "error" };
      render();
      return;
    }
    busy = true;
    render();
    try {
      const next = await api.loadCalibrationFrame({ image_path: path });
      applyView(next, false);
      message = { text: "已载入自定义截图", kind: "info" };
    } catch (error) {
      message = { text: messageOf(error), kind: "error" };
    } finally {
      busy = false;
      render();
    }
  }

  async function testOcr(): Promise<void> {
    if (busy || !view?.frame || boxes.length !== 3) return;
    busy = true;
    message = null;
    render();
    try {
      const result = await api.testCalibrationOcr(boxes);
      ocrResult = result;
      const okCount = result.slots.filter((slot) => Boolean(slot.matched_name)).length;
      message = {
        text: okCount === 3 ? "三张卡全部认准了，可以保存" : `认出了 ${okCount}/3 张，建议微调框的位置`,
        kind: okCount === 3 ? "success" : "info",
      };
    } catch (error) {
      message = { text: messageOf(error), kind: "error" };
    } finally {
      busy = false;
      render();
    }
  }

  async function saveLayout(): Promise<void> {
    if (busy || !view?.frame || boxes.length !== 3) return;
    busy = true;
    message = null;
    render();
    try {
      const result = await api.saveCalibrationLayout(boxes);
      view.layout = result.layout;
      view.layout_path = result.path;
      view.layout_exists = true;
      message = {
        text: `已记住 ${result.width}×${result.height} 分辨率的对齐位置`,
        kind: "success",
      };
    } catch (error) {
      message = { text: messageOf(error), kind: "error" };
    } finally {
      busy = false;
      render();
    }
  }

  function resetDefault(): void {
    if (!view?.frame) return;
    boxes = layoutToBoxes(view.default_layout, view.frame.width, view.frame.height);
    selected = 0;
    ocrResult = null;
    message = { text: "已还原默认框位，点「记住这个位置」保存", kind: "info" };
    render();
  }

  function onPointerMove(event: PointerEvent): void {
    if (!drag || !view?.frame) return;
    const { width, height } = view.frame;
    const dx = (event.clientX - drag.startX) * drag.scaleX;
    const dy = (event.clientY - drag.startY) * drag.scaleY;
    const origin = drag.origin;
    const minSize = Math.max(10, height * 0.015);
    if (drag.mode === "move") {
      boxes[drag.index] = {
        x: clamp(origin.x + dx, 0, width - origin.w),
        y: clamp(origin.y + dy, 0, height - origin.h),
        w: origin.w,
        h: origin.h,
      };
    } else {
      boxes[drag.index] = {
        x: origin.x,
        y: origin.y,
        w: clamp(origin.w + dx, minSize, width - origin.x),
        h: clamp(origin.h + dy, minSize, height - origin.y),
      };
    }
    syncBoxGeometry();
  }

  function onPointerEnd(): void {
    if (!drag) return;
    drag = null;
    window.removeEventListener("pointermove", onPointerMove);
    window.removeEventListener("pointerup", onPointerEnd);
    window.removeEventListener("pointercancel", onPointerEnd);
    renderBoxes();
  }

  stage.addEventListener("pointerdown", (event) => {
    if (!view?.frame || boxes.length !== 3) return;
    const target = event.target as HTMLElement;
    const boxEl = target.closest<HTMLElement>(".cal-box");
    if (!boxEl) return;
    const index = Number(boxEl.dataset.boxIndex);
    if (!Number.isInteger(index) || index < 0 || index >= boxes.length) return;
    event.preventDefault();
    selected = index;
    renderBoxes();
    const rect = stage.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    drag = {
      index,
      mode: target.closest(".cal-handle") ? "resize" : "move",
      startX: event.clientX,
      startY: event.clientY,
      origin: { ...boxes[index] },
      scaleX: view.frame.width / rect.width,
      scaleY: view.frame.height / rect.height,
    };
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerEnd);
    window.addEventListener("pointercancel", onPointerEnd);
  });

  element.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const presetButton = target.closest<HTMLButtonElement>("[data-cal-preset]");
    if (presetButton) {
      const preset = presetButton.dataset.calPreset;
      if (preset) void loadPreset(preset);
      return;
    }
    if (target.closest("#cal-refresh-frame")) {
      void refresh(true);
      return;
    }
    if (target.closest("#cal-load-custom")) {
      void loadCustomPath();
      return;
    }
    if (target.closest("#cal-test")) {
      void testOcr();
      return;
    }
    if (target.closest("#cal-save")) {
      void saveLayout();
      return;
    }
    if (target.closest("#cal-reset")) {
      resetDefault();
      return;
    }
    if (target.closest("#cal-mode-live")) {
      void callbacks.onSwitchLive().then(() => {
        if (currentMode) currentMode = { ...currentMode, mode: "live" };
        message = { text: "已切回游戏实机识卡模式", kind: "info" };
        render();
      });
      return;
    }
    const runReplay = target.closest<HTMLButtonElement>("[data-run-replay]");
    if (runReplay) {
      const preset = runReplay.dataset.runReplay;
      if (preset) void callbacks.onModeReplay(preset);
    }
  });

  render();

  return {
    element,
    onShow(mode: ModeView) {
      currentMode = { ...mode };
      if (!busy) {
        void refresh(false);
      }
    },
  };
}
