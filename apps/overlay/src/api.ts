import { invoke } from "@tauri-apps/api/core";
import type {
  Bootstrap,
  ItemComparisonView,
  ItemDataSource,
  ItemHudMode,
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
  previewItemHud: () => call<void>("preview_item_hud"),
  previewChampSelectHud: () => call<void>("preview_champ_select_hud"),
  resolveItemIcons: (names: string[]) =>
    call<Record<string, string>>("resolve_item_icons", { names }),
  resolveHeroIcons: (names: string[]) =>
    call<Record<string, string>>("resolve_hero_icons", { names }),
  getSettings: () => call<SettingsView>("get_settings"),
  saveSettings: (request: SaveSettingsRequest) =>
    call<SettingsView>("save_settings", { request }),
  setItemSource: (source: ItemDataSource) => call<void>("set_item_source", { source }),
  setCardSource: (source: ItemDataSource) => call<void>("set_card_source", { source }),
  setChampSelectSource: (source: ItemDataSource) =>
    call<void>("set_champ_select_source", { source }),
  setChampSelectHudEnabled: (enabled: boolean) =>
    call<void>("set_champ_select_hud_enabled", { enabled }),
  setItemHudMode: (mode: ItemHudMode) => call<void>("set_item_hud_mode", { mode }),
  setItemHudEnabled: (enabled: boolean) => call<void>("set_item_hud_enabled", { enabled }),
  setItemHudAlwaysShow: (enabled: boolean) =>
    call<void>("set_item_hud_always_show", { enabled }),
  setCardHudEnabled: (enabled: boolean) => call<void>("set_card_hud_enabled", { enabled }),
  getItemComparison: () => call<ItemComparisonView>("get_item_comparison"),
  listModels: (request: ListModelsRequest) =>
    call<string[]>("list_models", { request }),
  testLlmConnection: () => call<TestConnectionResult>("test_llm_connection"),
  checkSyncData: (force = false) => call<SyncCheckResult>("check_sync_data", { force }),
  minimizeMainWindow: () => call<void>("minimize_main_window"),
  toggleMaximizeMainWindow: () => call<boolean>("toggle_maximize_main_window"),
  hideMainWindow: () => call<void>("hide_main_window"),
  showMainWindow: () => call<void>("show_main_window"),
};

export const eventNames = {
  hudFast: "hud-fast",
  hudSmart: "hud-smart",
  hudHide: "hud-hide",
  hudShow: "hud-show",
  hudTheme: "hud-theme",
  itemHudData: "item-hud-data",
  itemHudShow: "item-hud-show",
  itemHudHide: "item-hud-hide",
  itemHudClear: "item-hud-clear",
  champSelectHudData: "champ-select-hud-data",
  champSelectHudShow: "champ-select-hud-show",
  champSelectHudHide: "champ-select-hud-hide",
  watcherStatus: "watcher-status",
  statusUpdated: "status-updated",
  notice: "app-notice",
} as const;
