import type { ProjectTheme } from "./types";

const THEME_STORAGE_KEY = "hexhelper.project.theme";

export function loadSavedTheme(): ProjectTheme {
  const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
  if (saved === "ember" || saved === "frost" || saved === "eclipse") {
    return saved;
  }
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

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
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
  switch (protocol) {
    case "openai_chat":
      return "OpenAI 兼容";
    case "openai_responses":
      return "OpenAI 新版接口";
    case "anthropic":
      return "Claude (Anthropic)";
    case "gemini":
      return "Gemini";
    case "ollama":
      return "Ollama";
    default:
      return protocol || "未知接口";
  }
}

export function rarityLabel(rarity: string): string {
  switch (rarity) {
    case "prismatic":
      return "棱彩";
    case "gold":
      return "黄金";
    case "silver":
      return "白银";
    default:
      return "强化";
  }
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

/** 提炼海克斯简短效果摘要，保证次卡清爽一行/两行展示，完整数值靠 tooltip 呈现。 */
export function compactDesc(raw: string, maxLen = 22): string {
  const cleaned = raw.replace(/\s+/g, " ").trim();
  if (!cleaned) return "海克斯强化效果";
  const firstClause = cleaned.split(/[。！？；]/)[0]?.trim() || cleaned;
  if (firstClause.length <= maxLen) return firstClause;
  return `${firstClause.slice(0, maxLen)}…`;
}

/** 当图标尚未缓存或网络离线时渲染精致源计划六边形矢量徽章。 */
export function fallbackAugmentSvg(rarity: string): string {
  const tone =
    rarity === "prismatic"
      ? "#d8b4fe"
      : rarity === "gold"
        ? "#e7c17a"
        : "#9aa4bc";
  return `
    <svg class="aug-svg-fallback" viewBox="0 0 48 48" aria-hidden="true">
      <polygon points="24,4 41,14 41,34 24,44 7,34 7,14" fill="rgba(255,255,255,0.03)" stroke="${tone}" stroke-width="1.8"/>
      <polygon points="24,11 35,17.5 35,30.5 24,37 13,30.5 13,17.5" fill="none" stroke="${tone}" stroke-opacity="0.55" stroke-width="1.2"/>
      <polygon points="24,17 30,24 24,31 18,24" fill="${tone}" fill-opacity="0.82"/>
    </svg>
  `;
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
  }, 3200);
}
