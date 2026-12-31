export type ViewMode = "compact" | "detailed";
export type DisplayMode = "remaining" | "used";
export type ThemePref = "system" | "dark" | "light";
export type ProviderStatus =
  | "live"
  | "cached"
  | "reset_passed"
  | "awaiting_data"
  | "error";

export interface QuotaWindow {
  id: string;
  label: string;
  window_minutes: number | null;
  used_percent: number;
  remaining_percent: number;
  resets_at: number | null;
  reset_elapsed: boolean;
  pace_ratio: number | null;
  description: string | null;
}

export interface QuotaGroup {
  name: string;
  models_hint: string | null;
  windows: QuotaWindow[];
}

export interface HistoryPoint {
  ts: number;
  used_percent: number;
  remaining_percent: number;
}

export interface ProviderSnapshot {
  id: string;
  name: string;
  status: ProviderStatus;
  source: string;
  plan: string | null;
  active_model: string | null;
  updated_at: number | null;
  checked_at: number;
  error: string | null;
  groups: QuotaGroup[];
  credits_note: string | null;
  history: HistoryPoint[];
}

export interface AppSettings {
  view_mode: ViewMode;
  display_mode: DisplayMode;
  always_on_top: boolean;
  launch_at_login: boolean;
  poll_interval_active_sec: number;
  poll_interval_idle_sec: number;
  window_x: number | null;
  window_y: number | null;
  detailed_height: number | null;
}

export interface DashboardPayload {
  providers: ProviderSnapshot[];
  settings: AppSettings;
  server_now: number;
  refreshing: boolean;
  syncing_claude: boolean;
}
