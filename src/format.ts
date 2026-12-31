import type { DisplayMode, ProviderSnapshot, QuotaWindow } from "./types";

export function formatCountdown(resetsAt: number | null, nowSec: number): string {
  if (!resetsAt) return "";
  const diff = Math.floor(resetsAt - nowSec);
  if (diff <= 0) return "reset";
  const days = Math.floor(diff / 86400);
  const hours = Math.floor((diff % 86400) / 3600);
  const mins = Math.floor((diff % 3600) / 60);
  const secs = diff % 60;
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${mins}m`;
  if (mins > 0) return `${mins}m`;
  return `${secs}s`;
}

export function formatClockTime(unixSec: number | null): string {
  if (!unixSec) return "";
  const d = new Date(unixSec * 1000);
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  const hhmm = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  if (sameDay) return hhmm;
  const day = d.toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" });
  return `${day} ${hhmm}`;
}

export function formatAge(updatedAt: number | null, nowSec: number): string {
  if (!updatedAt) return "never";
  const diff = Math.max(0, Math.floor(nowSec - updatedAt));
  if (diff < 15) return "just now";
  if (diff < 60) return `${diff}s ago`;
  const mins = Math.floor(diff / 60);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  return `${Math.floor(hrs / 24)}d ago`;
}

export function healthTone(remainingPercent: number): "ok" | "warn" | "crit" {
  if (remainingPercent <= 20) return "crit";
  if (remainingPercent <= 50) return "warn";
  return "ok";
}

export function displayValue(w: QuotaWindow, mode: DisplayMode): number {
  const raw = mode === "remaining" ? w.remaining_percent : w.used_percent;
  return Math.max(0, Math.min(100, Math.round(raw)));
}

/**
 * Returns where linear time sits along the current quota bar (0..100),
 * aligned with the active display mode (remaining = time remaining %, used = time elapsed %).
 */
export function timeMarkerPercent(
  w: QuotaWindow,
  mode: DisplayMode,
  nowSec: number,
): number | null {
  if (!w.window_minutes || !w.resets_at || w.reset_elapsed) return null;
  const totalSecs = w.window_minutes * 60;
  const remSecs = w.resets_at - nowSec;
  if (totalSecs <= 0 || remSecs <= 0 || remSecs >= totalSecs) return null;
  const remFrac = remSecs / totalSecs;
  const pct = mode === "remaining" ? remFrac * 100 : (1 - remFrac) * 100;
  return Math.max(2, Math.min(98, pct));
}

export function formatPace(ratio: number | null): { text: string; tone: "ok" | "warn" | "crit" } | null {
  if (ratio === null || !Number.isFinite(ratio)) return null;
  if (ratio >= 1.45) return { text: `${ratio.toFixed(1)}x burn`, tone: "crit" };
  if (ratio >= 1.15) return { text: `${ratio.toFixed(1)}x pace`, tone: "warn" };
  if (ratio <= 0.72) return { text: "under pace", tone: "ok" };
  return { text: "on pace", tone: "ok" };
}

export function primaryWindow(p: ProviderSnapshot): QuotaWindow | null {
  const preferredGroups =
    p.id === "agy"
      ? p.groups.filter((g) => g.name.toLowerCase().includes("gemini"))
      : p.groups;
  const sourceGroups = preferredGroups.length > 0 ? preferredGroups : p.groups;

  let best: QuotaWindow | null = null;
  for (const g of sourceGroups) {
    for (const w of g.windows) {
      if (!best || w.used_percent > best.used_percent) {
        best = w;
      }
    }
  }
  return best;
}

export function allWindows(p: ProviderSnapshot): Array<{ groupName: string; window: QuotaWindow }> {
  const out: Array<{ groupName: string; window: QuotaWindow }> = [];
  for (const g of p.groups) {
    for (const w of g.windows) {
      out.push({ groupName: g.name, window: w });
    }
  }
  return out;
}

export function escapeHtml(str: string): string {
  return str
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}
