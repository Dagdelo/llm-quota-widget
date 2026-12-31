mod history;
mod models;
mod providers;
mod startup;
mod state;

use crate::history::HistoryStore;
use crate::models::{
    AppSettings, DashboardPayload, DisplayMode, ProviderSnapshot, ProviderStatus, ViewMode,
};
use notify::{EventKind, RecursiveMode, Watcher};
use std::sync::Arc;
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WindowEvent};
use tokio::sync::RwLock;

const COMPACT_WIDTH: f64 = 424.0;
const COMPACT_HEIGHT: f64 = 188.0;
const DETAILED_WIDTH: f64 = 436.0;
const DEFAULT_DETAILED_HEIGHT: f64 = 740.0;

struct InnerState {
    claude: ProviderSnapshot,
    codex: ProviderSnapshot,
    agy: ProviderSnapshot,
    settings: AppSettings,
    history: HistoryStore,
    refreshing: bool,
    syncing_claude: bool,
    window_visible: bool,
    last_active_poll: i64,
    last_reset_triggered: i64,
}

#[derive(Clone)]
struct SharedState {
    inner: Arc<RwLock<InnerState>>,
}

impl SharedState {
    fn new() -> Self {
        let now = chrono::Utc::now().timestamp();
        let mut settings = state::load_settings();
        settings.launch_at_login = startup::is_enabled();
        let history = HistoryStore::load();

        let mut claude = providers::claude::read_claude_snapshot();
        claude.history = history.series("claude");

        let codex = placeholder_snapshot("codex", "Codex", "codex app-server", now, history.series("codex"));
        let agy = placeholder_snapshot("agy", "Antigravity", "agy usage --json", now, history.series("agy"));

        Self {
            inner: Arc::new(RwLock::new(InnerState {
                claude,
                codex,
                agy,
                settings,
                history,
                refreshing: true,
                syncing_claude: false,
                window_visible: true,
                last_active_poll: 0,
                last_reset_triggered: 0,
            })),
        }
    }

    async fn payload(&self) -> DashboardPayload {
        let guard = self.inner.read().await;
        DashboardPayload {
            providers: vec![
                guard.claude.clone(),
                guard.codex.clone(),
                guard.agy.clone(),
            ],
            settings: guard.settings.clone(),
            server_now: chrono::Utc::now().timestamp(),
            refreshing: guard.refreshing,
            syncing_claude: guard.syncing_claude,
        }
    }

    async fn record_and_attach_history(&self, snap: &mut ProviderSnapshot) {
        let mut guard = self.inner.write().await;
        if let Some((used, rem)) = snap.primary_pressure() {
            let ts = snap.updated_at.unwrap_or(snap.checked_at);
            guard.history.record(&snap.id, ts, used, rem);
        }
        snap.history = guard.history.series(&snap.id);
    }
}

fn placeholder_snapshot(
    id: &str,
    name: &str,
    source: &str,
    now: i64,
    history: Vec<crate::models::HistoryPoint>,
) -> ProviderSnapshot {
    ProviderSnapshot {
        id: id.into(),
        name: name.into(),
        status: ProviderStatus::AwaitingData,
        source: source.into(),
        plan: None,
        active_model: None,
        updated_at: None,
        checked_at: now,
        error: None,
        groups: vec![],
        credits_note: None,
        history,
    }
}

fn format_tray_tooltip(payload: &DashboardPayload) -> String {
    let suffix = match payload.settings.display_mode {
        DisplayMode::Remaining => "left",
        DisplayMode::Used => "used",
    };
    let mut parts = Vec::new();
    for p in &payload.providers {
        let short = match p.id.as_str() {
            "claude" => "Claude",
            "codex" => "Codex",
            "agy" => "AGY",
            _ => &p.name,
        };
        if let Some((used, rem)) = p.primary_pressure() {
            let val = match payload.settings.display_mode {
                DisplayMode::Remaining => rem,
                DisplayMode::Used => used,
            };
            parts.push(format!("{short}: {:.0}% {suffix}", val));
        } else {
            parts.push(format!("{short}: --"));
        }
    }
    format!("LLM Quota: {}", parts.join(" · "))
}

async fn emit_update(app: &AppHandle, shared: &SharedState) {
    let payload = shared.payload().await;
    if let Some(tray) = app.tray_by_id("main-tray") {
        let _ = tray.set_tooltip(Some(format_tray_tooltip(&payload)));
    }
    let _ = app.emit("quota-updated", &payload);
}

async fn refresh_all_providers(app: &AppHandle, shared: &SharedState) {
    {
        let mut guard = shared.inner.write().await;
        guard.refreshing = true;
    }
    emit_update(app, shared).await;

    let (agy_res, codex_res) = tokio::join!(
        providers::agy::fetch_agy(),
        providers::codex::fetch_codex(),
    );
    let mut agy_snap = agy_res;
    let mut codex_snap = codex_res;
    let mut claude_snap = providers::claude::read_claude_snapshot();

    shared.record_and_attach_history(&mut claude_snap).await;
    shared.record_and_attach_history(&mut codex_snap).await;
    shared.record_and_attach_history(&mut agy_snap).await;

    {
        let mut guard = shared.inner.write().await;
        guard.claude = claude_snap;
        guard.codex = codex_snap;
        guard.agy = agy_snap;
        guard.refreshing = false;
        guard.last_active_poll = chrono::Utc::now().timestamp();
    }
    emit_update(app, shared).await;
}

async fn reload_claude_from_disk(app: &AppHandle, shared: &SharedState) {
    let mut snap = providers::claude::read_claude_snapshot();
    shared.record_and_attach_history(&mut snap).await;
    {
        let mut guard = shared.inner.write().await;
        guard.claude = snap;
    }
    emit_update(app, shared).await;
}

async fn reload_codex_from_jsonl_if_newer(app: &AppHandle, shared: &SharedState) {
    let Some(mut snap) = providers::codex::read_latest_codex_jsonl().await else {
        return;
    };
    let should_apply = {
        let guard = shared.inner.read().await;
        let cur_ts = guard.codex.updated_at.unwrap_or(0);
        let new_ts = snap.updated_at.unwrap_or(0);
        new_ts > cur_ts || guard.codex.groups.is_empty()
    };
    if !should_apply {
        return;
    }
    shared.record_and_attach_history(&mut snap).await;
    {
        let mut guard = shared.inner.write().await;
        guard.codex = snap;
    }
    emit_update(app, shared).await;
}

fn apply_window_mode(app: &AppHandle, settings: &AppSettings) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let _ = win.set_always_on_top(settings.always_on_top);
    match settings.view_mode {
        ViewMode::Compact => {
            let _ = win.set_size(LogicalSize::new(COMPACT_WIDTH, COMPACT_HEIGHT));
        }
        ViewMode::Detailed => {
            let h = settings
                .detailed_height
                .map(|v| (v as f64).clamp(440.0, 960.0))
                .unwrap_or(DEFAULT_DETAILED_HEIGHT);
            let _ = win.set_size(LogicalSize::new(DETAILED_WIDTH, h));
        }
    }
}

fn restore_window_position(app: &AppHandle, settings: &AppSettings) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if let (Some(x), Some(y)) = (settings.window_x, settings.window_y) {
        if (-3000..=8000).contains(&x) && (-1000..=4000).contains(&y) {
            let _ = win.set_position(PhysicalPosition::new(x, y));
            return;
        }
    }
    // Default near bottom-right corner above taskbar if monitor info is available
    if let Ok(Some(monitor)) = win.current_monitor() {
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let w_px = (COMPACT_WIDTH * scale) as i32;
        let h_px = (COMPACT_HEIGHT * scale) as i32;
        let margin = (20.0 * scale) as i32;
        let taskbar = (64.0 * scale) as i32;
        let x = (size.width as i32 - w_px - margin).max(20);
        let y = (size.height as i32 - h_px - taskbar).max(20);
        let _ = win.set_position(PhysicalPosition::new(x, y));
    }
}

fn show_and_focus_window(app: &AppHandle, shared: &SharedState) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        let shared_c = shared.clone();
        tauri::async_runtime::spawn(async move {
            shared_c.inner.write().await.window_visible = true;
        });
    }
}

#[tauri::command]
async fn get_dashboard(state: State<'_, SharedState>) -> Result<DashboardPayload, String> {
    Ok(state.payload().await)
}

#[tauri::command]
async fn refresh_all(
    app: AppHandle,
    state: State<'_, SharedState>,
) -> Result<DashboardPayload, String> {
    refresh_all_providers(&app, &state).await;
    Ok(state.payload().await)
}

#[tauri::command]
async fn sync_claude(
    app: AppHandle,
    state: State<'_, SharedState>,
) -> Result<DashboardPayload, String> {
    {
        let mut guard = state.inner.write().await;
        if guard.syncing_claude {
            return Ok(DashboardPayload {
                providers: vec![
                    guard.claude.clone(),
                    guard.codex.clone(),
                    guard.agy.clone(),
                ],
                settings: guard.settings.clone(),
                server_now: chrono::Utc::now().timestamp(),
                refreshing: guard.refreshing,
                syncing_claude: true,
            });
        }
        guard.syncing_claude = true;
    }
    emit_update(&app, &state).await;

    let res = providers::claude::sync_claude_headless().await;
    match res {
        Ok(mut snap) => {
            state.record_and_attach_history(&mut snap).await;
            {
                let mut guard = state.inner.write().await;
                guard.claude = snap;
                guard.syncing_claude = false;
            }
            emit_update(&app, &state).await;
            Ok(state.payload().await)
        }
        Err(err) => {
            {
                let mut guard = state.inner.write().await;
                guard.syncing_claude = false;
                guard.claude.error = Some(err.clone());
            }
            emit_update(&app, &state).await;
            Err(err)
        }
    }
}

#[tauri::command]
async fn set_view_mode(
    app: AppHandle,
    state: State<'_, SharedState>,
    mode: ViewMode,
) -> Result<DashboardPayload, String> {
    let settings = {
        let mut guard = state.inner.write().await;
        guard.settings.view_mode = mode;
        state::save_settings(&guard.settings);
        guard.settings.clone()
    };
    apply_window_mode(&app, &settings);
    emit_update(&app, &state).await;
    Ok(state.payload().await)
}

#[tauri::command]
async fn set_display_mode(
    app: AppHandle,
    state: State<'_, SharedState>,
    mode: DisplayMode,
) -> Result<DashboardPayload, String> {
    {
        let mut guard = state.inner.write().await;
        guard.settings.display_mode = mode;
        state::save_settings(&guard.settings);
    }
    emit_update(&app, &state).await;
    Ok(state.payload().await)
}

#[tauri::command]
async fn set_always_on_top(
    app: AppHandle,
    state: State<'_, SharedState>,
    enabled: bool,
) -> Result<DashboardPayload, String> {
    {
        let mut guard = state.inner.write().await;
        guard.settings.always_on_top = enabled;
        state::save_settings(&guard.settings);
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_always_on_top(enabled);
    }
    emit_update(&app, &state).await;
    Ok(state.payload().await)
}

#[tauri::command]
async fn set_launch_at_login(
    app: AppHandle,
    state: State<'_, SharedState>,
    enabled: bool,
) -> Result<DashboardPayload, String> {
    startup::set_enabled(enabled)?;
    {
        let mut guard = state.inner.write().await;
        guard.settings.launch_at_login = enabled;
        state::save_settings(&guard.settings);
    }
    emit_update(&app, &state).await;
    Ok(state.payload().await)
}

#[tauri::command]
async fn set_poll_intervals(
    app: AppHandle,
    state: State<'_, SharedState>,
    active_sec: u64,
    idle_sec: u64,
) -> Result<DashboardPayload, String> {
    let active = active_sec.clamp(30, 1800);
    let idle = idle_sec.clamp(active, 3600);
    {
        let mut guard = state.inner.write().await;
        guard.settings.poll_interval_active_sec = active;
        guard.settings.poll_interval_idle_sec = idle;
        state::save_settings(&guard.settings);
    }
    emit_update(&app, &state).await;
    Ok(state.payload().await)
}

#[tauri::command]
async fn hide_to_tray(app: AppHandle, state: State<'_, SharedState>) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    state.inner.write().await.window_visible = false;
    Ok(())
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

fn spawn_file_watchers(app: AppHandle, shared: SharedState) {
    // 1. Watch %LOCALAPPDATA%\llm-quota-widget for claude-snapshot.json changes
    let claude_dir = state::app_data_dir();
    let app_c = app.clone();
    let shared_c = shared.clone();
    std::thread::spawn(move || {
        let (tx, rx) = std::sync::mpsc::channel();
        let Ok(mut watcher) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                let dominated = matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_));
                if dominated
                    && ev.paths.iter().any(|p| {
                        p.file_name().and_then(|s| s.to_str()) == Some("claude-snapshot.json")
                    })
                {
                    let _ = tx.send(());
                }
            }
        }) else {
            return;
        };
        if watcher.watch(&claude_dir, RecursiveMode::NonRecursive).is_err() {
            return;
        }
        while rx.recv().is_ok() {
            // Debounce rapid atomic write/rename events
            std::thread::sleep(Duration::from_millis(200));
            while rx.try_recv().is_ok() {}
            let a = app_c.clone();
            let s = shared_c.clone();
            tauri::async_runtime::spawn(async move {
                reload_claude_from_disk(&a, &s).await;
            });
        }
    });

    // 2. Watch local Windows ~/.codex/sessions for instant Codex session updates
    if let Some(home) = dirs::home_dir() {
        let codex_dir = home.join(".codex").join("sessions");
        if codex_dir.is_dir() {
            std::thread::spawn(move || {
                let (tx, rx) = std::sync::mpsc::channel();
                let Ok(mut watcher) =
                    notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                        if let Ok(ev) = res {
                            if matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_))
                                && ev.paths.iter().any(|p| {
                                    p.extension().and_then(|s| s.to_str()) == Some("jsonl")
                                })
                            {
                                let _ = tx.send(());
                            }
                        }
                    })
                else {
                    return;
                };
                if watcher.watch(&codex_dir, RecursiveMode::Recursive).is_err() {
                    return;
                }
                while rx.recv().is_ok() {
                    std::thread::sleep(Duration::from_secs(2));
                    while rx.try_recv().is_ok() {}
                    let a = app.clone();
                    let s = shared.clone();
                    tauri::async_runtime::spawn(async move {
                        reload_codex_from_jsonl_if_newer(&a, &s).await;
                    });
                }
            });
        }
    }
}

fn spawn_adaptive_scheduler(app: AppHandle, shared: SharedState) {
    tauri::async_runtime::spawn(async move {
        // Immediate startup fetch
        refresh_all_providers(&app, &shared).await;

        let mut interval = tokio::time::interval(Duration::from_secs(15));
        loop {
            interval.tick().await;
            let now = chrono::Utc::now().timestamp();

            let (should_poll, claude_reset_crossed) = {
                let guard = shared.inner.read().await;
                let cadence = if guard.window_visible {
                    guard.settings.poll_interval_active_sec
                } else {
                    guard.settings.poll_interval_idle_sec
                } as i64;
                let overdue = now.saturating_sub(guard.last_active_poll) >= cadence;

                // Smart reset-boundary trigger: refresh right after a reset timestamp crosses
                let mut reset_crossed = false;
                for p in [&guard.agy, &guard.codex] {
                    for g in &p.groups {
                        for w in &g.windows {
                            if let Some(r) = w.resets_at {
                                if r <= now && r > guard.last_reset_triggered && now - r <= 300 {
                                    reset_crossed = true;
                                }
                            }
                        }
                    }
                }

                let claude_crossed = guard.claude.groups.iter().any(|g| {
                    g.windows
                        .iter()
                        .any(|w| !w.reset_elapsed && w.resets_at.map(|r| r <= now).unwrap_or(false))
                });

                (overdue || reset_crossed, claude_crossed)
            };

            if should_poll {
                {
                    let mut guard = shared.inner.write().await;
                    guard.last_reset_triggered = now;
                }
                refresh_all_providers(&app, &shared).await;
            } else if claude_reset_crossed {
                reload_claude_from_disk(&app, &shared).await;
            }
        }
    });
}

