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

export interface CompactRingPair {
  outer: QuotaWindow;
  inner: QuotaWindow | null;
}

function preferredProviderGroups(p: ProviderSnapshot) {
  if (p.id === "agy") {
    const gemini = p.groups.filter((g) => g.name.toLowerCase().includes("gemini"));
    if (gemini.length > 0) return gemini;
  }
  return p.groups;
}

function isFiveHourWindow(w: QuotaWindow): boolean {
  const id = w.id.toLowerCase();
  const label = w.label.toLowerCase();
  return w.window_minutes === 300 || id.includes("5h") || label.includes("5-hour");
}

function isFableWindow(w: QuotaWindow): boolean {
  const id = w.id.toLowerCase();
  const label = w.label.toLowerCase();
  return id.includes("fable") || label.includes("fable");
}

function isWeeklyWindow(w: QuotaWindow): boolean {
  if (isFableWindow(w)) return false;
  const id = w.id.toLowerCase();
  const label = w.label.toLowerCase();
  return (
    w.window_minutes === 10080 ||
    id.includes("7d") ||
    id.includes("weekly") ||
    label.includes("7-day") ||
    label.includes("weekly")
  );
}

/**
 * Selects the outer (7-day default) and optional inner ring for compact mode.
 * For Claude, prefers Fable on the inner ring (falling back to 5-hour).
 * For AGY and Codex, uses 5-hour on the inner ring when available.
 */
export function compactWindows(p: ProviderSnapshot): CompactRingPair | null {
  const windows = preferredProviderGroups(p).flatMap((g) => g.windows);
  if (windows.length === 0) return null;

  const weekly = windows.find(isWeeklyWindow) ?? null;
  const fiveHour = windows.find(isFiveHourWindow) ?? null;
  const fable = p.id === "claude" ? (windows.find(isFableWindow) ?? null) : null;
  const preferredInner = p.id === "claude" ? (fable ?? fiveHour) : fiveHour;

  if (weekly && preferredInner) {
    return { outer: weekly, inner: preferredInner };
  }
  if (weekly) {
    return { outer: weekly, inner: null };
  }
  if (preferredInner) {
    return { outer: preferredInner, inner: null };
  }

  const longest = windows.reduce((a, b) =>
    (b.window_minutes ?? 0) > (a.window_minutes ?? 0) ? b : a,
  );
  return { outer: longest, inner: null };
}

export function primaryWindow(p: ProviderSnapshot): QuotaWindow | null {
  const pair = compactWindows(p);
  return pair ? pair.outer : null;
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
