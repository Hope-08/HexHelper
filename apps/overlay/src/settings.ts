import { api } from "./api";
import { esc, formatBytes, formatNumber, protocolLabel, requireElement } from "./dom";
import type {
  HotkeyConfig,
  ProfileTemplate,
  ProfileView,
  Protocol,
  ReasoningEffort,
  SaveSettingsRequest,
  SettingsView,
  StatusView,
} from "./types";

export interface SettingsCallbacks {
  onStatusChange(status: StatusView): void;
  onHotkeysSaved(hotkeys: HotkeyConfig): void;
}

export interface SettingsController {
  element: HTMLElement;
  onShow(): void;
}

interface DraftProfile {
  name: string;
  protocol: Protocol;
  base_url: string;
  api_key_input: string;
  clear_api_key: boolean;
  api_key_masked: string;
  has_api_key: boolean;
  model: string;
  max_tokens: number;
  reasoning_effort: ReasoningEffort | "";
  timeout_ms: number | null;
}

interface Draft {
  enabled: boolean;
  active_profile: string;
  timeout_ms: number;
  profiles: DraftProfile[];
  hotkeys: HotkeyConfig;
}

const PROTOCOLS: Protocol[] = [
  "openai_chat",
  "openai_responses",
  "anthropic",
  "gemini",
  "ollama",
];

const EFFORTS: Array<{ value: ReasoningEffort | ""; label: string }> = [
  { value: "", label: "默认" },
  { value: "none", label: "none（极速关闭思考）" },
  { value: "low", label: "low" },
  { value: "medium", label: "medium" },
  { value: "high", label: "high" },
];

function messageOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function draftFromView(view: SettingsView): Draft {
  const profiles: DraftProfile[] = view.profiles.map((profile: ProfileView) => ({
    name: profile.name,
    protocol: profile.protocol,
    base_url: profile.base_url,
    api_key_input: "",
    clear_api_key: false,
    api_key_masked: profile.api_key_masked,
    has_api_key: profile.has_api_key,
    model: profile.model,
    max_tokens: profile.max_tokens,
    reasoning_effort: profile.reasoning_effort ?? "",
    timeout_ms: profile.timeout_ms,
  }));
  let active = view.active_profile;
  if (profiles.length > 0 && !profiles.some((profile) => profile.name === active)) {
    active = profiles[0].name;
  }
  return {
    enabled: view.enabled,
    active_profile: active,
    timeout_ms: view.timeout_ms,
    profiles,
    hotkeys: { ...view.hotkeys },
  };
}

function requestFromDraft(draft: Draft): SaveSettingsRequest {
  return {
    enabled: draft.enabled,
    active_profile: draft.active_profile,
    timeout_ms: draft.timeout_ms,
    profiles: draft.profiles.map((profile) => ({
      name: profile.name,
      protocol: profile.protocol,
      base_url: profile.base_url,
      api_key:
        profile.api_key_input.trim() === "" ? null : profile.api_key_input.trim(),
      clear_api_key: profile.clear_api_key,
      model: profile.model,
      max_tokens: profile.max_tokens,
      reasoning_effort: profile.reasoning_effort === "" ? null : profile.reasoning_effort,
      timeout_ms: profile.timeout_ms,
    })),
    hotkeys: { ...draft.hotkeys },
  };
}

export function createSettingsView(
  initialStatus: StatusView,
  callbacks: SettingsCallbacks,
): SettingsController {
  let status: StatusView = initialStatus;
  let view: SettingsView | null = null;
  let draft: Draft | null = null;
  let selectedProfileIndex = 0;
  let loaded = false;
  let loading = false;
  let syncBusy = false;
  let ocrBusy = false;
  let saveBusy = false;
  let testBusy = false;
  let settingsMessage: { text: string; kind: "info" | "error" | "success" } | null = null;
  let maintenanceMessage: { text: string; kind: "info" | "error" | "success" } | null = null;

  const element = document.createElement("div");
  element.className = "view";
  element.id = "view-settings";
  element.innerHTML = `
    <section class="hx-panel">
      <div class="sec-head">
        <span class="sec-title">数据与 OCR 模型</span>
        <span id="st-patch-meta" class="sec-meta"></span>
      </div>
      <div id="st-status" class="maint-grid"></div>
      <div class="maint-actions">
        <button id="btn-sync" class="btn small">同步最新数据</button>
        <button id="btn-ocr" class="btn small">检查 / 下载 OCR</button>
      </div>
      <div id="st-maint-message" class="inline-note hidden"></div>
    </section>

    <section class="hx-panel">
      <div class="sec-head">
        <span class="sec-title">聪明层模型配置</span>
        <span id="st-config-path" class="sec-meta"></span>
      </div>
      <div id="st-llm-top"></div>
      <div id="st-profile-tabs" class="profile-tabs"></div>
      <div id="st-profile-editor"></div>
      <details class="debug-fold compact" id="st-templates-wrap">
        <summary><span>新增 5 协议模板</span></summary>
        <div id="st-templates" class="template-pills"></div>
      </details>
      <div class="settings-footer">
        <button id="btn-save-settings" class="btn-hex-primary compact">保存配置</button>
        <button id="btn-test-llm" class="btn small">保存并测连通</button>
      </div>
      <div id="st-settings-message" class="inline-note hidden"></div>
    </section>

    <section class="hx-panel">
      <div class="sec-head">
        <span class="sec-title">全局热键</span>
        <span class="sec-meta">保存后立即生效</span>
      </div>
      <div id="st-hotkeys" class="form-grid three"></div>
      <div id="st-root" class="path-footnote muted"></div>
    </section>
  `;

  const patchMetaEl = requireElement<HTMLSpanElement>("#st-patch-meta", element);
  const rootEl = requireElement<HTMLDivElement>("#st-root", element);
  const statusEl = requireElement<HTMLDivElement>("#st-status", element);
  const syncButton = requireElement<HTMLButtonElement>("#btn-sync", element);
  const ocrButton = requireElement<HTMLButtonElement>("#btn-ocr", element);
  const maintMessageEl = requireElement<HTMLDivElement>("#st-maint-message", element);
  const configPathEl = requireElement<HTMLSpanElement>("#st-config-path", element);
  const llmTopEl = requireElement<HTMLDivElement>("#st-llm-top", element);
  const profileTabsEl = requireElement<HTMLDivElement>("#st-profile-tabs", element);
  const profileEditorEl = requireElement<HTMLDivElement>("#st-profile-editor", element);
  const templatesEl = requireElement<HTMLDivElement>("#st-templates", element);
  const saveButton = requireElement<HTMLButtonElement>("#btn-save-settings", element);
  const testButton = requireElement<HTMLButtonElement>("#btn-test-llm", element);
  const settingsMessageEl = requireElement<HTMLDivElement>("#st-settings-message", element);
  const hotkeysEl = requireElement<HTMLDivElement>("#st-hotkeys", element);

  function syncSelectedIndex(): void {
    if (!draft || draft.profiles.length === 0) {
      selectedProfileIndex = 0;
      return;
    }
    if (selectedProfileIndex < 0 || selectedProfileIndex >= draft.profiles.length) {
      const activeIdx = draft.profiles.findIndex((p) => p.name === draft?.active_profile);
      selectedProfileIndex = activeIdx >= 0 ? activeIdx : 0;
    }
  }

  function renderMessage(
    node: HTMLDivElement,
    message: { text: string; kind: "info" | "error" | "success" } | null,
  ): void {
    if (!message) {
      node.classList.add("hidden");
      return;
    }
    node.textContent = message.text;
    node.dataset.kind = message.kind;
    node.classList.remove("hidden");
  }

  function renderStatus(): void {
    patchMetaEl.textContent = status.patch ? `补丁 ${status.patch}` : "未同步";
    rootEl.textContent = `便携目录：${status.portable_root}${status.dev_fallback ? "（开发回退）" : ""}`;
    const bundleText = status.bundle_ready
      ? `${formatNumber(status.hero_count)} 英雄 / ${formatNumber(status.augment_count)} 海克斯`
      : status.bundle_error ?? "未同步";
    const ocrText = status.ocr_ready
      ? `模型 ${formatBytes(status.ocr_model_bytes)} · ${formatNumber(status.ocr_dict_lines)} 字`
      : status.ocr_issues[0] || "缺少模型";

    statusEl.innerHTML = `
      <div class="maint-stat">
        <span class="maint-k">胜率知识库</span>
        <strong class="${status.bundle_ready ? "ok-text" : "warn-text"}">${esc(bundleText)}</strong>
      </div>
      <div class="maint-stat">
        <span class="maint-k">本地 ONNX OCR</span>
        <strong class="${status.ocr_ready ? "ok-text" : "warn-text"}">${esc(ocrText)}</strong>
      </div>
    `;
    syncButton.disabled = syncBusy;
    syncButton.textContent = syncBusy ? "同步中…" : "同步最新数据";
    ocrButton.disabled = ocrBusy;
    ocrButton.textContent = ocrBusy ? "下载中…" : "检查 / 下载 OCR";
    renderMessage(maintMessageEl, maintenanceMessage);
  }

  function renderLlmTop(): void {
    if (!draft) {
      llmTopEl.innerHTML = "";
      return;
    }
    llmTopEl.innerHTML = `
      <div class="llm-global-row">
        <label class="toggle-wrap">
          <input id="st-enabled" type="checkbox" ${draft.enabled ? "checked" : ""} />
          <span>启用聪明层</span>
        </label>
        <label class="inline-field">
          <span>全局超时</span>
          <input id="st-timeout" type="number" min="1" step="500" value="${draft.timeout_ms}" />
          <span class="muted">ms</span>
        </label>
      </div>
    `;
  }

  function renderTemplates(): void {
    if (!view || !draft || view.templates.length === 0) {
      templatesEl.innerHTML = "";
      return;
    }
    templatesEl.innerHTML = view.templates
      .map(
        (template: ProfileTemplate, index: number) =>
          `<button class="pill-btn" data-add-template="${index}">+ ${esc(
            protocolLabel(template.protocol),
          )}</button>`,
      )
      .join("");
  }

  function renderProfileTabsAndEditor(): void {
    if (!draft || draft.profiles.length === 0) {
      profileTabsEl.innerHTML = "";
      profileEditorEl.innerHTML = "";
      return;
    }
    syncSelectedIndex();
    const currentDraft = draft;

    profileTabsEl.innerHTML = currentDraft.profiles
      .map((profile, index) => {
        const isEditing = index === selectedProfileIndex;
        const isActive = profile.name === currentDraft.active_profile;
        return `
          <button class="prof-tab${isEditing ? " editing" : ""}${isActive ? " active-prof" : ""}" data-select-profile="${index}">
            ${isActive ? `<span class="active-dot" title="当前使用中"></span>` : ""}
            <span>${esc(profile.name)}</span>
          </button>
        `;
      })
      .join("");

    const index = selectedProfileIndex;
    const profile = currentDraft.profiles[index];
    const isActive = profile.name === currentDraft.active_profile;
    const canRemove = currentDraft.profiles.length > 1 && !isActive;

    const keyStatus = profile.clear_api_key
      ? "保存后清除"
      : profile.api_key_input.trim() !== ""
        ? "待保存新 Key"
        : profile.has_api_key
          ? profile.api_key_masked
          : "未配置";
    const placeholderKey =
      profile.has_api_key && !profile.clear_api_key
        ? `留空保持不变（${profile.api_key_masked}）`
        : "输入 API Key";

    const protocolOptions = PROTOCOLS.map(
      (protocol) =>
        `<option value="${protocol}" ${protocol === profile.protocol ? "selected" : ""}>${esc(
          protocolLabel(protocol),
        )}</option>`,
    ).join("");
    const effortOptions = EFFORTS.map(
      (effort) =>
        `<option value="${effort.value}" ${
          effort.value === profile.reasoning_effort ? "selected" : ""
        }>${esc(effort.label)}</option>`,
    ).join("");

    profileEditorEl.innerHTML = `
      <div class="profile-editor" data-profile-card="${index}">
        <div class="editor-bar">
          <div class="editor-title">
            <strong>${esc(profile.name)}</strong>
            ${
              isActive
                ? `<span class="active-tag">当前生效</span>`
                : `<button class="pill-btn accent" data-activate-profile="${index}">设为生效</button>`
            }
          </div>
          ${
            canRemove
              ? `<button class="link-btn danger" data-remove-profile="${index}">删除</button>`
              : ""
          }
        </div>
        <div class="form-grid two">
          <label>协议
            <select data-field="protocol" data-profile-index="${index}">${protocolOptions}</select>
          </label>
          <label>模型名
            <input data-field="model" data-profile-index="${index}" type="text" value="${esc(
              profile.model,
            )}" spellcheck="false" />
          </label>
          <label class="span-2">接口地址 (base_url)
            <input data-field="base_url" data-profile-index="${index}" type="text" value="${esc(
              profile.base_url,
            )}" placeholder="留空使用官方默认地址" spellcheck="false" />
          </label>
          <label class="span-2">API Key
            <input data-field="api_key_input" data-profile-index="${index}" type="password" value="${esc(
              profile.api_key_input,
            )}" placeholder="${esc(placeholderKey)}" autocomplete="off" spellcheck="false" />
          </label>
          <div class="span-2 key-row">
            <span class="muted key-status">状态：${esc(keyStatus)}</span>
            ${
              profile.has_api_key && !profile.clear_api_key
                ? `<button class="link-btn" data-clear-key="${index}">清除 Key</button>`
                : ""
            }
          </div>
          <label>最大输出 (max_tokens)
            <input data-field="max_tokens" data-profile-index="${index}" type="number" min="1" step="256" value="${
              profile.max_tokens
            }" />
          </label>
          <label>思考强度 (reasoning)
            <select data-field="reasoning_effort" data-profile-index="${index}">${effortOptions}</select>
          </label>
        </div>
      </div>
    `;
  }

  function renderHotkeys(): void {
    if (!draft) {
      hotkeysEl.innerHTML = "";
      return;
    }
    hotkeysEl.innerHTML = `
      <label>触发识卡
        <input data-hotkey="trigger_analyze" type="text" value="${esc(
          draft.hotkeys.trigger_analyze,
        )}" placeholder="F8" spellcheck="false" />
      </label>
      <label>鼠标穿透
        <input data-hotkey="toggle_click_through" type="text" value="${esc(
          draft.hotkeys.toggle_click_through,
        )}" placeholder="F9" spellcheck="false" />
      </label>
      <label>显隐浮窗
        <input data-hotkey="toggle_visibility" type="text" value="${esc(
          draft.hotkeys.toggle_visibility,
        )}" placeholder="F10" spellcheck="false" />
      </label>
    `;
  }

  function renderSettingsHeader(): void {
    configPathEl.textContent = view ? view.config_source : "";
    renderMessage(settingsMessageEl, settingsMessage);
    saveButton.disabled = saveBusy || testBusy || !draft;
    testButton.disabled = saveBusy || testBusy || !draft;
    saveButton.textContent = saveBusy ? "保存中…" : "保存配置";
    testButton.textContent = testBusy ? "测试中…" : "保存并测连通";
  }

  function renderAll(): void {
    renderStatus();
    renderLlmTop();
    renderTemplates();
    renderProfileTabsAndEditor();
    renderHotkeys();
    renderSettingsHeader();
  }

  async function refreshStatusOnly(): Promise<void> {
    const next = await api.getStatus();
    status = next;
    callbacks.onStatusChange(next);
    renderStatus();
  }

  async function loadSettings(): Promise<void> {
    if (loading) return;
    loading = true;
    try {
      const next = await api.getSettings();
      view = next;
      draft = draftFromView(next);
      const activeIdx = draft.profiles.findIndex((p) => p.name === draft?.active_profile);
      selectedProfileIndex = activeIdx >= 0 ? activeIdx : 0;
      loaded = true;
      renderAll();
    } catch (error) {
      settingsMessage = { text: `读取配置失败：${messageOf(error)}`, kind: "error" };
      renderSettingsHeader();
    } finally {
      loading = false;
    }
  }

  async function onShow(): Promise<void> {
    try {
      await refreshStatusOnly();
    } catch (error) {
      maintenanceMessage = { text: `刷新状态失败：${messageOf(error)}`, kind: "error" };
      renderStatus();
    }
    if (!loaded) {
      await loadSettings();
    } else {
      renderAll();
    }
  }

  async function saveSettingsInternal(showMessage: boolean): Promise<boolean> {
    if (!draft) return false;
    saveBusy = true;
    settingsMessage = null;
    renderSettingsHeader();
    try {
      const saved = await api.saveSettings(requestFromDraft(draft));
      view = saved;
      draft = draftFromView(saved);
      syncSelectedIndex();
      callbacks.onHotkeysSaved(saved.hotkeys);
      if (showMessage) {
        settingsMessage = {
          text: `配置已保存，全局热键已更新`,
          kind: "success",
        };
      }
      try {
        await refreshStatusOnly();
      } catch {
        // 状态刷新失败不影响保存结果
      }
      return true;
    } catch (error) {
      settingsMessage = { text: `保存失败：${messageOf(error)}`, kind: "error" };
      return false;
    } finally {
      saveBusy = false;
      renderAll();
    }
  }

  async function saveAndTest(): Promise<void> {
    if (!draft || saveBusy || testBusy) return;
    const saved = await saveSettingsInternal(false);
    if (!saved) return;
    testBusy = true;
    settingsMessage = null;
    renderSettingsHeader();
    try {
      const result = await api.testLlmConnection();
      const meta = `${result.profile}${result.elapsed_ms ? ` · ${result.elapsed_ms} ms` : ""}`;
      settingsMessage = {
        text: `${result.message}（${meta}）`,
        kind: result.ok ? "success" : "error",
      };
    } catch (error) {
      settingsMessage = { text: `测试连接失败：${messageOf(error)}`, kind: "error" };
    } finally {
      testBusy = false;
      renderSettingsHeader();
    }
  }

  async function syncData(): Promise<void> {
    if (syncBusy) return;
    syncBusy = true;
    maintenanceMessage = null;
    renderStatus();
    try {
      const next = await api.syncData();
      status = next;
      callbacks.onStatusChange(next);
      maintenanceMessage = {
        text: `已同步补丁 ${next.patch ?? "-"}（${formatNumber(next.hero_count)} 英雄 / ${formatNumber(
          next.augment_count,
        )} 海克斯）`,
        kind: "success",
      };
    } catch (error) {
      maintenanceMessage = { text: messageOf(error), kind: "error" };
    } finally {
      syncBusy = false;
      renderStatus();
    }
  }

  async function ensureOcr(): Promise<void> {
    if (ocrBusy) return;
    ocrBusy = true;
    maintenanceMessage = null;
    renderStatus();
    try {
      const result = await api.ensureOcrModels();
      status = result.status;
      callbacks.onStatusChange(result.status);
      if (result.downloaded.length > 0) {
        maintenanceMessage = {
          text: `OCR 模型下载完成（${result.downloaded.join("、")}）`,
          kind: "success",
        };
      } else if (result.status.ocr_ready) {
        maintenanceMessage = {
          text: "本地 OCR 模型校验就绪",
          kind: "success",
        };
      } else {
        maintenanceMessage = {
          text: `OCR 未就绪：${result.status.ocr_issues.join("；")}`,
          kind: "error",
        };
      }
    } catch (error) {
      maintenanceMessage = { text: messageOf(error), kind: "error" };
    } finally {
      ocrBusy = false;
      renderStatus();
    }
  }

  function addTemplate(index: number): void {
    if (!view || !draft) return;
    const template = view.templates[index];
    if (!template) return;
    const baseName = template.suggested_name || template.protocol;
    let name = baseName;
    let suffix = 2;
    while (draft.profiles.some((profile) => profile.name === name)) {
      name = `${baseName}_${suffix}`;
      suffix += 1;
    }
    draft.profiles.push({
      name,
      protocol: template.protocol,
      base_url: template.base_url,
      api_key_input: "",
      clear_api_key: false,
      api_key_masked: "未配置",
      has_api_key: false,
      model: template.model,
      max_tokens: template.max_tokens,
      reasoning_effort: template.reasoning_effort ?? "",
      timeout_ms: null,
    });
    selectedProfileIndex = draft.profiles.length - 1;
    settingsMessage = {
      text: `已新增配置 ${name}，填写密钥后点击保存`,
      kind: "info",
    };
    renderProfileTabsAndEditor();
    renderSettingsHeader();
  }

  function updateKeyStatusDom(index: number): void {
    if (!draft) return;
    const profile = draft.profiles[index];
    const statusNode = profileEditorEl.querySelector<HTMLElement>(".key-status");
    if (!profile || !statusNode) return;
    const text = profile.clear_api_key
      ? "保存后清除"
      : profile.api_key_input.trim() !== ""
        ? "待保存新 Key"
        : profile.has_api_key
          ? profile.api_key_masked
          : "未配置";
    statusNode.textContent = `状态：${text}`;
  }

  function onProfileFieldEvent(event: Event): void {
    if (!draft) return;
    const target = event.target as HTMLInputElement | HTMLSelectElement;
    const field = target.dataset.field;
    const index = Number(target.dataset.profileIndex);
    if (!field || !Number.isInteger(index) || index < 0 || index >= draft.profiles.length) {
      return;
    }
    const profile = draft.profiles[index];
    switch (field) {
      case "protocol":
        profile.protocol = target.value as Protocol;
        break;
      case "model":
        profile.model = target.value;
        break;
      case "base_url":
        profile.base_url = target.value;
        break;
      case "api_key_input":
        profile.api_key_input = target.value;
        if (target.value.trim() !== "" && profile.clear_api_key) {
          profile.clear_api_key = false;
        }
        updateKeyStatusDom(index);
        break;
      case "max_tokens":
        profile.max_tokens = target.value.trim() === "" ? 0 : Number(target.value);
        break;
      case "reasoning_effort":
        profile.reasoning_effort = target.value as ReasoningEffort | "";
        break;
      default:
        break;
    }
  }

  profileTabsEl.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const tab = target.closest<HTMLButtonElement>("[data-select-profile]");
    if (!tab) return;
    const idx = Number(tab.dataset.selectProfile);
    if (Number.isInteger(idx)) {
      selectedProfileIndex = idx;
      renderProfileTabsAndEditor();
    }
  });

  profileEditorEl.addEventListener("input", onProfileFieldEvent);
  profileEditorEl.addEventListener("change", onProfileFieldEvent);

  profileEditorEl.addEventListener("click", (event) => {
    if (!draft) return;
    const target = event.target as HTMLElement;
    const activateButton = target.closest<HTMLButtonElement>("[data-activate-profile]");
    if (activateButton) {
      const index = Number(activateButton.dataset.activateProfile);
      const profile = draft.profiles[index];
      if (profile) {
        draft.active_profile = profile.name;
        renderProfileTabsAndEditor();
      }
      return;
    }
    const clearButton = target.closest<HTMLButtonElement>("[data-clear-key]");
    if (clearButton) {
      const index = Number(clearButton.dataset.clearKey);
      const profile = draft.profiles[index];
      if (profile) {
        profile.clear_api_key = true;
        profile.api_key_input = "";
        renderProfileTabsAndEditor();
      }
      return;
    }
    const removeButton = target.closest<HTMLButtonElement>("[data-remove-profile]");
    if (removeButton) {
      const index = Number(removeButton.dataset.removeProfile);
      if (Number.isInteger(index) && index >= 0 && index < draft.profiles.length) {
        const removed = draft.profiles[index];
        if (draft.profiles.length > 1 && removed.name !== draft.active_profile) {
          draft.profiles.splice(index, 1);
          selectedProfileIndex = Math.max(0, index - 1);
          renderProfileTabsAndEditor();
        }
      }
    }
  });

  templatesEl.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const button = target.closest<HTMLButtonElement>("[data-add-template]");
    if (button) {
      const index = Number(button.dataset.addTemplate);
      if (Number.isInteger(index)) addTemplate(index);
    }
  });

  llmTopEl.addEventListener("input", (event) => {
    if (!draft) return;
    const target = event.target as HTMLInputElement;
    if (target.id === "st-timeout") {
      draft.timeout_ms = target.value.trim() === "" ? 0 : Number(target.value);
    }
  });

  llmTopEl.addEventListener("change", (event) => {
    if (!draft) return;
    const target = event.target as HTMLInputElement;
    if (target.id === "st-enabled") {
      draft.enabled = target.checked;
    } else if (target.id === "st-timeout") {
      draft.timeout_ms = target.value.trim() === "" ? 0 : Number(target.value);
    }
  });

  hotkeysEl.addEventListener("input", (event) => {
    if (!draft) return;
    const target = event.target as HTMLInputElement;
    const key = target.dataset.hotkey as keyof HotkeyConfig | undefined;
    if (key) {
      draft.hotkeys[key] = target.value;
    }
  });

  element.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    if (target.closest("#btn-sync")) {
      void syncData();
      return;
    }
    if (target.closest("#btn-ocr")) {
      void ensureOcr();
      return;
    }
    if (target.closest("#btn-save-settings")) {
      void saveSettingsInternal(true);
      return;
    }
    if (target.closest("#btn-test-llm")) {
      void saveAndTest();
    }
  });

  renderAll();

  return {
    element,
    onShow() {
      void onShow();
    },
  };
}
