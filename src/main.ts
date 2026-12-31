import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  compactWindows,
  displayValue,
  escapeHtml,
  formatAge,
  formatClockTime,
  formatCountdown,
  formatPace,
  healthTone,
  timeMarkerPercent,
} from "./format";
import { renderSparkline } from "./sparkline";
import type {
  DashboardPayload,
  DisplayMode,
  ProviderSnapshot,
  ThemePref,
  ViewMode,
} from "./types";

const THEME_STORAGE_KEY = "llm-quota-theme";
const SUPPORTS_TYPED_ATTR = CSS.supports("width: attr(value type(<number>))");

const appEl = document.getElementById("app") as HTMLElement;
const contentEl = document.getElementById("content") as HTMLElement;
const liveStatusEl = document.getElementById("live-status") as HTMLElement;

const btnDisplay = document.getElementById("btn-display") as HTMLButtonElement;
const btnPin = document.getElementById("btn-pin") as HTMLButtonElement;
const btnRefresh = document.getElementById("btn-refresh") as HTMLButtonElement;
const btnMode = document.getElementById("btn-mode") as HTMLButtonElement;
const btnSettings = document.getElementById("btn-settings") as HTMLButtonElement;
const btnPopClose = document.getElementById("btn-pop-close") as HTMLButtonElement;
const iconMode = document.getElementById("icon-mode") as unknown as SVGSVGElement;
const btnMin = document.getElementById("btn-min") as HTMLButtonElement;
const btnClose = document.getElementById("btn-close") as HTMLButtonElement;

const settingsPopover = document.getElementById("settings-popover") as HTMLElement;
const radRem = document.getElementById("rad-rem") as HTMLInputElement;
const radUsed = document.getElementById("rad-used") as HTMLInputElement;
const themeRadios = Array.from(
  document.querySelectorAll<HTMLInputElement>('input[name="theme"]'),
);
const chkPin = document.getElementById("chk-pin") as HTMLInputElement;
const chkStartup = document.getElementById("chk-startup") as HTMLInputElement;
const selPoll = document.getElementById("sel-poll") as HTMLSelectElement;
const btnPopSyncClaude = document.getElementById("btn-pop-sync-claude") as HTMLButtonElement;
const btnPopQuit = document.getElementById("btn-pop-quit") as HTMLButtonElement;

let state: DashboardPayload | null = null;
let clockOffsetSec = 0;

function nowSec(): number {
  return Math.floor(Date.now() / 1000) + clockOffsetSec;
}

function announce(msg: string): void {
  liveStatusEl.textContent = msg;
}

function applyTheme(pref: ThemePref): void {
  appEl.dataset.theme = pref;
  document.documentElement.style.colorScheme =
    pref === "system" ? "light dark" : pref;
  localStorage.setItem(THEME_STORAGE_KEY, pref);
  for (const r of themeRadios) {
    r.checked = r.value === pref;
  }
}

function statusDescriptor(p: ProviderSnapshot): { text: string; cls: string } {
  switch (p.status) {
    case "live":
      return { text: "Live", cls: "is-live" };
    case "cached":
      return { text: "Cached", cls: "is-cached" };
    case "reset_passed":
      return { text: "Reset passed", cls: "is-reset" };
    case "awaiting_data":
      return { text: "Waiting", cls: "" };
    case "error":
      return { text: "Error", cls: "is-error" };
  }
}

function compactShortName(p: ProviderSnapshot): string {
  if (p.id === "claude") return "Claude";
  if (p.id === "codex") return "Codex";
  if (p.id === "agy") return "AGY";
  return p.name;
}

function compactWindowTag(label: string): string {
  return label.replace("-hour", "h").replace("-day", "d");
}

function compactMetaText(
  resetsAt: number | null,
  resetElapsed: boolean,
  label: string,
  now: number,
): string {
  const tag = compactWindowTag(label);
  if (resetElapsed) return `Reset · ${tag}`;
  const cd = formatCountdown(resetsAt, now);
  if (!cd) return tag;
  return cd === "reset" ? `Reset · ${tag}` : `${cd} · ${tag}`;
}

function renderCompact(payload: DashboardPayload): string {
  const mode = payload.settings.display_mode;
  const modeWord = mode === "remaining" ? "remaining" : "used";
  const now = nowSec();

  const cells = payload.providers
    .map((p) => {
      const pair = compactWindows(p);
      const shortName = compactShortName(p);

      if (!pair) {
        const sub =
          payload.refreshing && p.status === "awaiting_data"
            ? "Syncing..."
            : p.id === "claude"
              ? "Click to sync"
              : p.status === "error"
                ? "Check error"
                : "Awaiting turn";
        return `
          <button
            type="button"
            class="dial-cell"
            data-expand="${p.id}"
            aria-label="${escapeHtml(p.name)}: ${escapeHtml(sub)}. Open detailed view."
          >
            <div class="progress-ring-wrapper">
              <progress
                class="progress-ring ring-outer tone-muted"
                max="100"
                value="0"
                style="--value: 0"
                aria-label="${escapeHtml(p.name)} quota"
                aria-valuetext="${escapeHtml(sub)}"
              ></progress>
              <div class="progress-ring-content" aria-hidden="true">--</div>
            </div>
            <span class="dial-name">${escapeHtml(shortName)}</span>
            <span class="dial-meta">${escapeHtml(sub)}</span>
          </button>
        `;
      }

      const { outer, inner } = pair;
      const outerVal = displayValue(outer, mode);
      const outerTone = healthTone(outer.remaining_percent);
      const outerTag = compactWindowTag(outer.label);
      const outerMeta = compactMetaText(outer.resets_at, outer.reset_elapsed, outer.label, now);
      const outerInlineStyle = SUPPORTS_TYPED_ATTR ? "" : `style="--value: ${outerVal}"`;

      let innerHtml = "";
      let innerValHtml = "";
      let innerMetaHtml = "";
      let ariaExtra = "";

      if (inner) {
        const innerVal = displayValue(inner, mode);
        const innerTone = healthTone(inner.remaining_percent);
        const innerTag = compactWindowTag(inner.label);
        const innerMeta = compactMetaText(inner.resets_at, inner.reset_elapsed, inner.label, now);
        const innerInlineStyle = SUPPORTS_TYPED_ATTR ? "" : `style="--value: ${innerVal}"`;

        innerHtml = `
          <span class="inner-ring-hit" title="${escapeHtml(inner.label)}: ${innerVal}% ${modeWord}">
            <progress
              class="progress-ring ring-inner tone-${innerTone}"
              max="100"
              value="${innerVal}"
              ${innerInlineStyle}
              aria-label="${escapeHtml(p.name)} ${escapeHtml(inner.label)} quota"
              aria-valuetext="${innerVal}% ${modeWord}"
            ></progress>
          </span>
        `;
        innerValHtml = `
          <span class="ring-val ring-val-inner" aria-hidden="true">
            ${innerVal}<span class="pct-unit">%</span>
          </span>
        `;
        innerMetaHtml = `
          <span
            class="dial-meta dial-meta-inner"
            data-compact-countdown="${inner.reset_elapsed ? "" : inner.resets_at ?? ""}"
            data-compact-tag="${escapeHtml(innerTag)}"
          >${escapeHtml(innerMeta)}</span>
        `;
        ariaExtra = `, ${inner.label} ${innerVal}% ${modeWord}`;
      }

      return `
        <button
          type="button"
          class="dial-cell${inner ? " has-inner" : ""}"
          data-expand="${p.id}"
          aria-label="${escapeHtml(p.name)}: ${escapeHtml(outer.label)} ${outerVal}% ${modeWord}${ariaExtra}. Open detailed view."
        >
          <div class="progress-ring-wrapper">
            <progress
              class="progress-ring ring-outer tone-${outerTone}"
              max="100"
              value="${outerVal}"
              ${outerInlineStyle}
              aria-label="${escapeHtml(p.name)} ${escapeHtml(outer.label)} quota"
              aria-valuetext="${outerVal}% ${modeWord}"
            ></progress>
            ${innerHtml}
            <div class="progress-ring-content" aria-hidden="true">
              <span class="ring-val ring-val-outer">
                ${outerVal}<span class="pct-unit">%</span>
              </span>
              ${innerValHtml}
            </div>
          </div>
          <span class="dial-name">${escapeHtml(shortName)}</span>
          <span
            class="dial-meta dial-meta-outer"
            data-compact-countdown="${outer.reset_elapsed ? "" : outer.resets_at ?? ""}"
            data-compact-tag="${escapeHtml(outerTag)}"
          >${escapeHtml(outerMeta)}</span>
          ${innerMetaHtml}
        </button>
      `;
    })
    .join("");

  return `<div class="dial-strip">${cells}</div>`;
}

function renderDetailed(payload: DashboardPayload): string {
  const mode = payload.settings.display_mode;
  const suffix = mode === "remaining" ? "left" : "used";
  const oppSuffix = mode === "remaining" ? "used" : "left";
  const now = nowSec();

  const sections = payload.providers
    .map((p) => {
      const st = statusDescriptor(p);
      const age = formatAge(p.updated_at, now);

      const metaParts = [
        p.plan ? escapeHtml(p.plan) : null,
        `<span class="status-word ${st.cls}">${st.text}</span>`,
        `<span data-updated="${p.updated_at ?? ""}">${escapeHtml(age)}</span>`,
      ].filter(Boolean);

      const syncBtn =
        p.id === "claude"
          ? `<button type="button" class="btn-inline" data-sync-claude ${payload.syncing_claude ? "disabled" : ""}>${payload.syncing_claude ? "Syncing..." : "Sync"}</button>`
          : "";

      const groupsHtml = p.groups
        .map((g) => {
          const showGroupHeader = p.groups.length > 1 || Boolean(g.models_hint);
          const groupHead = showGroupHeader
            ? `
              <div class="group-head">
                <h3 class="group-title">${escapeHtml(g.name)}</h3>
                ${g.models_hint ? `<p class="group-models">${escapeHtml(g.models_hint)}</p>` : ""}
              </div>
            `
            : "";

          const winsHtml = g.windows
            .map((w) => {
              const val = displayValue(w, mode);
              const oppVal = 100 - val;
              const tone = healthTone(w.remaining_percent);
              const pace = formatPace(w.pace_ratio);
              const paceHtml = pace
                ? `<span class="pace-text tone-${pace.tone}">${escapeHtml(pace.text)}</span>`
                : "";
              const marker = timeMarkerPercent(w, mode, now);
              const markerHtml =
                marker !== null
                  ? `<span class="pace-tick" style="inset-inline-start: ${marker.toFixed(1)}%" title="Linear window pace marker" aria-hidden="true"></span>`
                  : "";

              const cd = formatCountdown(w.resets_at, now);
              const clock = formatClockTime(w.resets_at);
              let resetText = "No active window timer";
              if (w.reset_elapsed) {
                resetText = "Reset passed, awaiting next turn";
              } else if (w.resets_at && cd) {
                resetText = `Resets in ${cd}${clock ? ` (${clock})` : ""}`;
              }

              return `
                <div class="win-row">
                  <div class="win-top">
                    <span class="win-label-group">
                      <span class="win-label">${escapeHtml(w.label)}</span>
                      ${paceHtml}
                    </span>
                    <span class="win-pct tone-${tone}">${val}% ${suffix}</span>
                  </div>
                  <div class="bar-wrap">
                    <progress
                      class="qbar tone-${tone}"
                      max="100"
                      value="${val}"
                      aria-label="${escapeHtml(p.name)} ${escapeHtml(w.label)} quota"
                      aria-valuetext="${val}% ${suffix}"
                    ></progress>
                    ${markerHtml}
                  </div>
                  <div class="win-meta">
                    <span data-reset-meta="${w.resets_at ?? ""}" data-reset-elapsed="${w.reset_elapsed ? "1" : "0"}">${escapeHtml(resetText)}</span>
                    <span>${oppVal}% ${oppSuffix}</span>
                  </div>
                </div>
              `;
            })
            .join("");

          return `<div class="group-block">${groupHead}${winsHtml}</div>`;
        })
        .join("");

      const emptyOrError =
        p.groups.length === 0
          ? `<p class="provider-note ${p.status === "error" ? "is-error" : ""}">${escapeHtml(
              p.error ?? (payload.refreshing ? "Fetching quota..." : "No quota data yet."),
            )}</p>`
          : p.error
            ? `<p class="provider-note is-error">${escapeHtml(p.error)}</p>`
            : "";

      const extraLine = [p.active_model, p.credits_note].filter(Boolean).join(" · ");

      return `
        <section class="provider-section">
          <div class="provider-head">
            <div class="provider-id">
              <h2 class="provider-heading">
                <span class="provider-rule ${p.id}" aria-hidden="true"></span>
                <span>${escapeHtml(p.name)}</span>
              </h2>
              <p class="provider-status-line">${metaParts.join(" · ")}</p>
            </div>
            ${syncBtn}
          </div>
          ${groupsHtml}
          ${emptyOrError}
          <div class="provider-foot">
            <div class="foot-text">
              <span class="foot-line">${escapeHtml(p.source)}</span>
              ${extraLine ? `<span class="foot-line">${escapeHtml(extraLine)}</span>` : ""}
            </div>
            ${renderSparkline(p.history, mode, p.id)}
          </div>
        </section>
      `;
    })
    .join("");

  return `<div class="detailed-stack">${sections}</div>`;
}

function syncChrome(payload: DashboardPayload): void {
  const { settings, refreshing } = payload;
  appEl.dataset.mode = settings.view_mode;
  appEl.classList.toggle("is-refreshing", refreshing);

  btnDisplay.textContent = settings.display_mode === "remaining" ? "% left" : "% used";
  btnPin.setAttribute("aria-pressed", String(settings.always_on_top));
  btnMode.setAttribute("aria-expanded", String(settings.view_mode === "detailed"));
  iconMode.style.transform =
    settings.view_mode === "detailed" ? "rotate(180deg)" : "rotate(0deg)";

  radRem.checked = settings.display_mode === "remaining";
  radUsed.checked = settings.display_mode === "used";
  chkPin.checked = settings.always_on_top;
  chkStartup.checked = settings.launch_at_login;

  const pollKey = `${settings.poll_interval_active_sec}:${settings.poll_interval_idle_sec}`;
  if ([...selPoll.options].some((o) => o.value === pollKey)) {
    selPoll.value = pollKey;
  }
}

function render(payload: DashboardPayload): void {
  state = payload;
  clockOffsetSec = payload.server_now - Math.floor(Date.now() / 1000);
  syncChrome(payload);
  contentEl.innerHTML =
    payload.settings.view_mode === "compact" ? renderCompact(payload) : renderDetailed(payload);
}

function tickCountdowns(): void {
  if (!state) return;
  const now = nowSec();
  for (const el of contentEl.querySelectorAll<HTMLElement>("[data-compact-countdown]")) {
    const raw = el.dataset.compactCountdown;
    if (!raw) continue;
    const ts = Number(raw);
    if (Number.isFinite(ts) && ts > 0) {
      const cd = formatCountdown(ts, now);
      const tag = el.dataset.compactTag;
      el.textContent = tag && cd !== "reset" ? `${cd} · ${tag}` : cd === "reset" ? "Reset" : `Resets ${cd}`;
    }
  }
  for (const el of contentEl.querySelectorAll<HTMLElement>("[data-reset-meta]")) {
    if (el.dataset.resetElapsed === "1") continue;
    const raw = el.dataset.resetMeta;
    if (!raw) continue;
    const ts = Number(raw);
    if (Number.isFinite(ts) && ts > 0) {
      const cd = formatCountdown(ts, now);
      const clock = formatClockTime(ts);
      el.textContent =
        cd === "reset" ? "Reset passed, refreshing..." : `Resets in ${cd} (${clock})`;
    }
  }
  for (const el of contentEl.querySelectorAll<HTMLElement>("[data-updated]")) {
    const raw = el.dataset.updated;
    if (!raw) continue;
    const ts = Number(raw);
    if (Number.isFinite(ts) && ts > 0) {
      el.textContent = formatAge(ts, now);
    }
  }
}

async function toggleMode(forced?: ViewMode): Promise<void> {
  if (!state) return;
  const next: ViewMode =
    forced ?? (state.settings.view_mode === "compact" ? "detailed" : "compact");
  const updated = await invoke<DashboardPayload>("set_view_mode", { mode: next });
  render(updated);
}

async function setDisplay(mode: DisplayMode): Promise<void> {
  const updated = await invoke<DashboardPayload>("set_display_mode", { mode });
  render(updated);
}

async function togglePin(next?: boolean): Promise<void> {
  if (!state) return;
  const enabled = next ?? !state.settings.always_on_top;
  const updated = await invoke<DashboardPayload>("set_always_on_top", { enabled });
  render(updated);
}

async function triggerRefresh(): Promise<void> {
  announce("Refreshing quotas");
  const updated = await invoke<DashboardPayload>("refresh_all");
  render(updated);
  announce("Quotas updated");
}

async function triggerClaudeSync(): Promise<void> {
  announce("Syncing Claude Code quota");
  try {
    const updated = await invoke<DashboardPayload>("sync_claude");
    render(updated);
    announce("Claude Code quota synced");
  } catch (err) {
    announce(`Claude sync failed: ${String(err)}`);
  }
}

// Return focus to trigger when popover closes via internal close button
btnPopClose.addEventListener("click", () => {
  queueMicrotask(() => btnSettings.focus());
});

// Toolbar events
btnMode.addEventListener("click", () => void toggleMode());
btnDisplay.addEventListener("click", () => {
  if (!state) return;
  const next: DisplayMode = state.settings.display_mode === "remaining" ? "used" : "remaining";
  void setDisplay(next);
});
btnPin.addEventListener("click", () => void togglePin());
btnRefresh.addEventListener("click", () => void triggerRefresh());
btnMin.addEventListener("click", () => void getCurrentWindow().minimize());
btnClose.addEventListener("click", () => void invoke("hide_to_tray"));

// Settings controls
radRem.addEventListener("change", () => {
  if (radRem.checked) void setDisplay("remaining");
});
radUsed.addEventListener("change", () => {
  if (radUsed.checked) void setDisplay("used");
});
for (const r of themeRadios) {
  r.addEventListener("change", () => {
    if (r.checked) applyTheme(r.value as ThemePref);
  });
}
chkPin.addEventListener("change", () => void togglePin(chkPin.checked));
chkStartup.addEventListener("change", async () => {
  try {
    const updated = await invoke<DashboardPayload>("set_launch_at_login", {
      enabled: chkStartup.checked,
    });
    render(updated);
  } catch (err) {
    chkStartup.checked = !chkStartup.checked;
    announce(`Startup toggle failed: ${String(err)}`);
  }
});
selPoll.addEventListener("change", async () => {
  const [a, i] = selPoll.value.split(":").map(Number);
  const updated = await invoke<DashboardPayload>("set_poll_intervals", {
    activeSec: a,
    idleSec: i,
  });
  render(updated);
});

btnPopSyncClaude.addEventListener("click", () => {
  settingsPopover.hidePopover?.();
  btnSettings.focus();
  void triggerClaudeSync();
});
btnPopQuit.addEventListener("click", () => void invoke("quit_app"));

// Delegated clicks inside dynamic content
contentEl.addEventListener("click", (e) => {
  const target = e.target as HTMLElement;
  if (target.closest("[data-sync-claude]")) {
    void triggerClaudeSync();
    return;
  }
  if (target.closest("[data-expand]")) {
    void toggleMode("detailed");
  }
});

// Keyboard shortcuts
window.addEventListener("keydown", (e) => {
  if (e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement) return;
  if (e.ctrlKey && e.key.toLowerCase() === "q") {
    e.preventDefault();
    void invoke("quit_app");
    return;
  }
  if (e.ctrlKey || e.altKey || e.metaKey) return;
  switch (e.key.toLowerCase()) {
    case "m":
      void toggleMode();
      break;
    case "r":
      void triggerRefresh();
      break;
    case "p":
      void togglePin();
      break;
    case "u":
      if (state) {
        void setDisplay(state.settings.display_mode === "remaining" ? "used" : "remaining");
      }
      break;
  }
});

async function boot(): Promise<void> {
  const savedTheme = (localStorage.getItem(THEME_STORAGE_KEY) as ThemePref | null) ?? "system";
  applyTheme(savedTheme);

  await listen<DashboardPayload>("quota-updated", (event) => {
    render(event.payload);
  });
  const initial = await invoke<DashboardPayload>("get_dashboard");
  render(initial);
  setInterval(tickCountdowns, 1000);
}

void boot();
