import { invoke } from "@tauri-apps/api/core";
import type {
  Bootstrap,
  HotkeyConfig,
  ListModelsRequest,
  ProjectTheme,
  SaveSettingsRequest,
  SettingsView,
  StatusView,
  SyncCheckResult,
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
  setAutoDetect: (enabled: boolean) => call<boolean>("set_auto_detect", { enabled }),
  setHudTheme: (theme: ProjectTheme) => call<string>("set_hud_theme", { theme }),
  previewHud: () => call<void>("preview_hud"),
  triggerManualAnalyze: () => call<void>("trigger_manual_analyze"),
  getSettings: () => call<SettingsView>("get_settings"),
  saveSettings: (request: SaveSettingsRequest) =>
    call<SettingsView>("save_settings", { request }),
  saveHotkeys: (hotkeysInput: HotkeyConfig) =>
    call<HotkeyConfig>("save_hotkeys", { hotkeysInput }),
  listModels: (request: ListModelsRequest) =>
    call<string[]>("list_models", { request }),
  testLlmConnection: () => call<TestConnectionResult>("test_llm_connection"),
  checkSyncData: (force = false) => call<SyncCheckResult>("check_sync_data", { force }),
  minimizeMainWindow: () => call<void>("minimize_main_window"),
  toggleMaximizeMainWindow: () => call<boolean>("toggle_maximize_main_window"),
  hideMainWindow: () => call<void>("hide_main_window"),
};

export const eventNames = {
  hudFast: "hud-fast",
  hudSmart: "hud-smart",
  hudHide: "hud-hide",
  hudShow: "hud-show",
  hudTheme: "hud-theme",
  watcherStatus: "watcher-status",
  statusUpdated: "status-updated",
  notice: "app-notice",
} as const;
