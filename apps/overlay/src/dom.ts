import type { ProjectTheme } from "./types";

const THEME_STORAGE_KEY = "hexhelper.project.theme";

export function loadSavedTheme(): ProjectTheme {
  const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
  if (saved === "pyre" || saved === "ember") return "pyre";
  if (saved === "frost" || saved === "eclipse") return saved;
  return "eclipse";
}

export function applyTheme(theme: ProjectTheme): void {
  document.documentElement.dataset.theme = theme;
  window.localStorage.setItem(THEME_STORAGE_KEY, theme);
}

export function esc(value: unknown): string {
  return String(value ?? "").replace(/[&<>"']/g, (char) => {
    switch (char) {
      case "&":
        return "&amp;";
      case "<":
        return "&lt;";
      case ">":
        return "&gt;";
      case '"':
        return "&quot;";
      case "'":
        return "&#39;";
      default:
        return char;
    }
  });
}

export function pct(value: number, digits = 1): string {
  if (!Number.isFinite(value)) return "--";
  return `${(value * 100).toFixed(digits)}%`;
}

export function formatNumber(value: number): string {
  if (!Number.isFinite(value)) return "--";
  return value.toLocaleString("zh-CN");
}

export function formatCompactGames(games: number): string {
  if (!Number.isFinite(games) || games <= 0) return "暂无样本";
  if (games >= 10000) return `${(games / 10000).toFixed(1)}万局`;
  return `${games.toLocaleString("zh-CN")} 局`;
}

export function protocolLabel(protocol: string): string {
  return protocol || "openai_chat";
}

export function computeTier(
  allWilson: number,
  heroBaseWr: number,
  allGames: number,
): { label: string; cls: string } {
  if (!Number.isFinite(allWilson) || allGames <= 0) {
    return { label: "?", cls: "tier-unknown" };
  }
  const base = Number.isFinite(heroBaseWr) && heroBaseWr > 0 ? heroBaseWr : 0.5;
  const delta = allWilson - base;
  if (delta >= 0.03) return { label: "S+", cls: "tier-s-plus" };
  if (delta >= 0.01) return { label: "S", cls: "tier-s" };
  if (delta >= -0.01) return { label: "A", cls: "tier-a" };
  if (delta >= -0.03) return { label: "B", cls: "tier-b" };
  return { label: "C", cls: "tier-c" };
}

export function tagMeta(tag: string): { label: string; cls: string } {
  switch (tag) {
    case "high_elo_gem":
      return { label: "高手爱选", cls: "tag-gem" };
    case "low_sample":
      return { label: "场次较少", cls: "tag-low" };
    case "trap_warning":
      return { label: "胜率偏低", cls: "tag-trap" };
    default:
      return { label: tag, cls: "tag-neutral" };
  }
}

/** 将浏览器 KeyboardEvent 录制成 Tauri 全局快捷键格式（如 Alt+H、Ctrl+F5、Ctrl+Shift+A）。 */
export function recordShortcutFromEvent(event: KeyboardEvent): string | null {
  const key = event.key;
  if (["Control", "Shift", "Alt", "Meta", "Process", "Dead"].includes(key)) {
    return null;
  }
  const mods: string[] = [];
  if (event.ctrlKey) mods.push("Ctrl");
  if (event.altKey) mods.push("Alt");
  if (event.shiftKey) mods.push("Shift");

  let normalized = "";
  if (/^F([1-9]|1[0-2])$/i.test(key)) {
    normalized = key.toUpperCase();
  } else if (key.length === 1 && /[a-z0-9]/i.test(key)) {
    normalized = key.toUpperCase();
  } else if (key === "`" || key === "~") {
    normalized = "Backquote";
  } else if (key === "Tab") {
    normalized = "Tab";
  } else if (key === "Escape") {
    return null;
  } else {
    return null;
  }

  // 单字母/数字必须配合修饰键，避免把 QWER/1234 技能键抢走。
  if (mods.length === 0 && !normalized.startsWith("F") && normalized !== "Backquote") {
    return null;
  }
  return [...mods, normalized].join("+");
}

export function requireElement<T extends HTMLElement>(
  selector: string,
  root: ParentNode = document,
): T {
  const element = root.querySelector<T>(selector);
  if (!element) {
    throw new Error(`缺少界面元素: ${selector}`);
  }
  return element;
}

export function showToast(message: string, kind: "info" | "error" = "info"): void {
  let toast = document.querySelector<HTMLDivElement>("#toast");
  if (!toast) {
    toast = document.createElement("div");
    toast.id = "toast";
    toast.className = "toast";
    document.body.appendChild(toast);
  }
  toast.textContent = message;
  toast.dataset.kind = kind;
  toast.classList.add("visible");
  const current = toast;
  window.clearTimeout((toast as HTMLDivElement & { _timer?: number })._timer);
  (current as HTMLDivElement & { _timer?: number })._timer = window.setTimeout(() => {
    current.classList.remove("visible");
  }, 3000);
}
