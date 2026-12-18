import { invoke } from "@tauri-apps/api/core";
import type {
  Bootstrap,
  CalibrationOcrResult,
  CalibrationView,
  FastLayerPayload,
  HudMode,
  LoadCalibrationRequest,
  ModeRequest,
  ModeView,
  OcrEnsureResult,
  PixelBox,
  SaveLayoutResult,
  SaveSettingsRequest,
  SettingsView,
  StatusView,
  TestConnectionResult,
} from "./types";

function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw new Error(errorText(error));
  }
}

export const api = {
  bootstrap: () => call<Bootstrap>("get_bootstrap"),
  getStatus: () => call<StatusView>("get_status"),
  setMode: (request: ModeRequest) => call<ModeView>("set_mode", { request }),
  triggerAnalysis: () => call<void>("trigger_analysis"),
  markPicked: (name: string) => call<string[]>("mark_picked", { name }),
  clearPicked: () => call<string[]>("clear_picked"),
  toggleClickThrough: () => call<boolean>("toggle_click_through"),
  setClickThrough: (enabled: boolean) =>
    call<boolean>("set_click_through", { enabled }),
  toggleVisibility: () => call<boolean>("toggle_visibility"),
  setHudMode: (mode: HudMode) => call<string>("set_hud_mode", { mode }),
  resolveGameAssets: (paths: string[]) =>
    call<Record<string, string>>("resolve_game_assets", { paths }),
  getSettings: () => call<SettingsView>("get_settings"),
  saveSettings: (request: SaveSettingsRequest) =>
    call<SettingsView>("save_settings", { request }),
  testLlmConnection: () => call<TestConnectionResult>("test_llm_connection"),
  syncData: () => call<StatusView>("sync_data"),
  ensureOcrModels: () => call<OcrEnsureResult>("ensure_ocr_models"),
  getCalibrationView: () => call<CalibrationView>("get_calibration_view"),
  loadCalibrationFrame: (request: LoadCalibrationRequest) =>
    call<CalibrationView>("load_calibration_frame", { request }),
  testCalibrationOcr: (boxes: PixelBox[]) =>
    call<CalibrationOcrResult>("test_calibration_ocr", { boxes }),
  saveCalibrationLayout: (boxes: PixelBox[]) =>
    call<SaveLayoutResult>("save_calibration_layout", { boxes }),
};

export const eventNames = {
  fast: "analysis-fast",
  smart: "analysis-smart",
  error: "analysis-error",
  overlayState: "overlay-state",
  notice: "app-notice",
} as const;

export type { FastLayerPayload };
