import { api } from "./api";
import { esc, requireElement } from "./dom";
import type {
  CalibrationOcrResult,
  CalibrationView,
  LayoutConfig,
  NormRect,
  PixelBox,
} from "./types";

export interface CalibrationController {
  element: HTMLElement;
  onShow(): void;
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

function pixelBoxToNorm(box: PixelBox, width: number, height: number): NormRect {
  return {
    dx: (box.x - width / 2) / height,
    dy: (box.y - height / 2) / height,
    w: box.w / height,
    h: box.h / height,
  };
}

function frameKey(view: CalibrationView | null): string | null {
  if (!view?.frame) return null;
  return `${view.frame.width}x${view.frame.height}|${view.frame.source}`;
}

export function createCalibrationView(): CalibrationController {
  let view: CalibrationView | null = null;
  let boxes: PixelBox[] = [];
  let selected = 0;
  let ocrResult: CalibrationOcrResult | null = null;
  let busy = false;
  let message: { text: string; kind: "info" | "error" | "success" } | null = null;
  let drag: DragState | null = null;
  let lastImageUrl = "";

  const element = document.createElement("div");
  element.className = "view";
  element.id = "view-calibration";
  element.innerHTML = `
    <section class="hx-panel">
      <div class="sec-head">
        <span class="sec-title">三卡红框校准</span>
        <span id="cal-source" class="sec-meta"></span>
      </div>
      <div class="cal-toolbar">
        <button class="pill-btn" data-cal-preset="1080p">1080p 样本</button>
        <button class="pill-btn" data-cal-preset="3440x1440">21:9 样本</button>
        <button class="pill-btn ghost" id="cal-refresh-frame">刷新最近帧</button>
      </div>
      <details class="debug-fold compact">
        <summary><span>自定义校准截图路径</span></summary>
        <div class="cal-custom-row">
          <input id="cal-custom-path" type="text" placeholder="输入本地 PNG/JPG 路径" spellcheck="false" />
          <button class="btn small" id="cal-load-custom">载入</button>
        </div>
      </details>
      <div id="cal-empty" class="hero-empty compact">
        <strong>暂无预览画面</strong>
        <p>先按热键截取一帧游戏画面，或点击上方样本测试校准</p>
      </div>
      <div id="cal-stage-wrap" class="cal-stage-wrap hidden">
        <div id="cal-stage" class="cal-stage">
          <img id="cal-image" alt="校准预览图" draggable="false" />
          <div id="cal-overlay" class="cal-overlay"></div>
        </div>
        <div class="cal-actions">
          <button id="cal-test" class="btn small">试跑 OCR</button>
          <button id="cal-save" class="btn-hex-primary compact">保存当前分辨率布局</button>
          <button id="cal-reset" class="btn small ghost">重置</button>
        </div>
        <div id="cal-message" class="inline-note hidden"></div>
        <div id="cal-ocr-result" class="cal-ocr-result"></div>
        <details class="debug-fold compact">
          <summary><span>归一化坐标读数（中心锚点 × 高度基准）</span></summary>
          <div id="cal-readout" class="cal-readout"></div>
          <div id="cal-layout-meta" class="ocr-meta muted"></div>
        </details>
      </div>
    </section>
  `;

  const sourceEl = requireElement<HTMLSpanElement>("#cal-source", element);
  const emptyEl = requireElement<HTMLDivElement>("#cal-empty", element);
  const stageWrap = requireElement<HTMLDivElement>("#cal-stage-wrap", element);
  const stage = requireElement<HTMLDivElement>("#cal-stage", element);
  const imageEl = requireElement<HTMLImageElement>("#cal-image", element);
  const overlay = requireElement<HTMLDivElement>("#cal-overlay", element);
  const readoutEl = requireElement<HTMLDivElement>("#cal-readout", element);
  const layoutMetaEl = requireElement<HTMLDivElement>("#cal-layout-meta", element);
  const messageEl = requireElement<HTMLDivElement>("#cal-message", element);
  const ocrResultEl = requireElement<HTMLDivElement>("#cal-ocr-result", element);
  const testButton = requireElement<HTMLButtonElement>("#cal-test", element);
  const saveButton = requireElement<HTMLButtonElement>("#cal-save", element);
  const resetButton = requireElement<HTMLButtonElement>("#cal-reset", element);
  const customPathInput = requireElement<HTMLInputElement>("#cal-custom-path", element);

  function renderReadout(): void {
    if (!view?.frame || boxes.length !== 3) {
      readoutEl.innerHTML = "";
      return;
    }
    const { width, height } = view.frame;
    readoutEl.innerHTML = boxes
      .map((box, index) => {
        const norm = pixelBoxToNorm(box, width, height);
        return `
          <div class="cal-readout-row${index === selected ? " selected" : ""}">
            <span class="ocr-idx">槽 ${index + 1}</span>
            <span class="mono">dx=${norm.dx.toFixed(4)} dy=${norm.dy.toFixed(4)} w=${norm.w.toFixed(4)} h=${norm.h.toFixed(4)}</span>
          </div>
        `;
      })
      .join("");
  }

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
      renderReadout();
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
            <span class="cal-box-label">${index + 1}</span>
            <span class="cal-handle" title="拖动调整宽高"></span>
          </div>
        `;
      })
      .join("");
    renderReadout();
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
    const rows = ocrResult.slots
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
    ocrResultEl.innerHTML = `
      <div class="cal-ocr-head">
        <span>试跑结果</span>
        <span class="muted">${ocrResult.elapsed_ms} ms</span>
      </div>
      <div class="ocr-debug-list">${rows}</div>
    `;
  }

  function render(): void {
    const frame = view?.frame ?? null;
    if (view) {
      layoutMetaEl.textContent = view.layout_path
        ? `${view.layout_exists ? "已加载" : "默认比例"}：${view.layout_path}`
        : "";
    } else {
      layoutMetaEl.textContent = "";
    }
    if (frame) {
      sourceEl.textContent = `${frame.width}×${frame.height}`;
      emptyEl.classList.add("hidden");
      stageWrap.classList.remove("hidden");
      if (lastImageUrl !== frame.image_data_url) {
        lastImageUrl = frame.image_data_url;
        imageEl.src = frame.image_data_url;
      }
      renderBoxes();
    } else {
      sourceEl.textContent = "";
      emptyEl.classList.remove("hidden");
      stageWrap.classList.add("hidden");
      overlay.innerHTML = "";
      readoutEl.innerHTML = "";
    }
    const disabled = busy || !frame;
    testButton.disabled = disabled;
    saveButton.disabled = disabled;
    resetButton.disabled = disabled;
    testButton.textContent = busy ? "识别中…" : "试跑 OCR";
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
        message = { text: "已刷新最近帧", kind: "info" };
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
      message = { text: `已载入 ${preset} 校准图`, kind: "info" };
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
      message = { text: "请输入图片路径", kind: "error" };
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
      message = { text: `OCR 试跑完成（${result.elapsed_ms} ms）`, kind: "success" };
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
        text: `已保存 layout_${result.width}x${result.height}.json`,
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
    message = { text: "已恢复默认比例（需点击保存生效）", kind: "info" };
    render();
  }

  function onPointerMove(event: PointerEvent): void {
    if (!drag || !view?.frame) return;
    const { width, height } = view.frame;
    const dx = (event.clientX - drag.startX) * drag.scaleX;
    const dy = (event.clientY - drag.startY) * drag.scaleY;
    const origin = drag.origin;
    const minSize = Math.max(10, height * 0.015);
    let nextBox: PixelBox;
    if (drag.mode === "move") {
      nextBox = {
        x: clamp(origin.x + dx, 0, width - origin.w),
        y: clamp(origin.y + dy, 0, height - origin.h),
        w: origin.w,
        h: origin.h,
      };
    } else {
      nextBox = {
        x: origin.x,
        y: origin.y,
        w: clamp(origin.w + dx, minSize, width - origin.x),
        h: clamp(origin.h + dy, minSize, height - origin.y),
      };
    }
    boxes[drag.index] = nextBox;
    syncBoxGeometry();
    renderReadout();
  }

  function stopDrag(): void {
    drag = null;
    window.removeEventListener("pointermove", onPointerMove);
    window.removeEventListener("pointerup", onPointerEnd);
    window.removeEventListener("pointercancel", onPointerEnd);
    renderBoxes();
  }

  function onPointerEnd(): void {
    if (!drag) return;
    stopDrag();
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
    }
  });

  render();

  return {
    element,
    onShow() {
      if (!busy) {
        void refresh(false);
      }
    },
  };
}
