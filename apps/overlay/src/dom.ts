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
  if (!Number.isFinite(games) || games <= 0) return "0 场";
  if (games >= 10000) return `${(games / 10000).toFixed(1)}万场`;
  return `${games.toLocaleString("zh-CN")} 场`;
}

export function protocolLabel(protocol: string): string {
  switch (protocol) {
    case "openai_chat":
      return "OpenAI Chat";
    case "openai_responses":
      return "OpenAI Responses";
    case "anthropic":
      return "Anthropic";
    case "gemini":
      return "Gemini";
    case "ollama":
      return "Ollama";
    default:
      return protocol || "未知协议";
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
      return rarity || "海克斯";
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
      return { label: "高分黑科技", cls: "tag-gem" };
    case "low_sample":
      return { label: "低样本", cls: "tag-low" };
    case "trap_warning":
      return { label: "慎选雷区", cls: "tag-trap" };
    default:
      return { label: tag, cls: "tag-neutral" };
  }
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
  }, 3400);
}
