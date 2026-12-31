use crate::models::{ProviderSnapshot, ProviderStatus, QuotaGroup, QuotaWindow};
use crate::providers::{compute_pace_ratio, find_in_path};
use crate::state::claude_snapshot_path;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use tokio::process::Command;

#[cfg(windows)]
use crate::providers::CREATE_NO_WINDOW;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ClaudeCacheWindow {
    used_percentage: Option<f64>,
    utilization: Option<f64>,
    resets_at: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ClaudeCacheFile {
    captured_at: i64,
    source: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    session_cost_usd: Option<f64>,
    five_hour: Option<ClaudeCacheWindow>,
    seven_day: Option<ClaudeCacheWindow>,
}

fn parse_ts(v: &Option<Value>) -> Option<i64> {
    let val = v.as_ref()?;
    if let Some(i) = val.as_i64() {
        return Some(if i > 1_000_000_000_000 { i / 1000 } else { i });
    }
    if let Some(f) = val.as_f64() {
        let i = f.floor() as i64;
        return Some(if i > 1_000_000_000_000 { i / 1000 } else { i });
    }
    if let Some(s) = val.as_str() {
        if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp());
        }
        if let Ok(i) = s.parse::<i64>() {
            return Some(if i > 1_000_000_000_000 { i / 1000 } else { i });
        }
    }
    None
}

fn extract_used_percent(w: &ClaudeCacheWindow) -> Option<f64> {
    if let Some(p) = w.used_percentage {
        return Some(p.clamp(0.0, 100.0));
    }
    if let Some(u) = w.utilization {
        let pct = if u <= 1.0 { u * 100.0 } else { u };
        return Some(pct.clamp(0.0, 100.0));
    }
    None
}

fn build_claude_window(
    w: &ClaudeCacheWindow,
    id: &str,
    label: &str,
    window_minutes: u32,
    captured_at: i64,
    now: i64,
) -> Option<QuotaWindow> {
    let raw_used = extract_used_percent(w)?;
    let resets_at = parse_ts(&w.resets_at);
    let reset_elapsed = resets_at
        .map(|r| r <= now && captured_at < r)
        .unwrap_or(false);

    let (used_percent, remaining_percent, description) = if reset_elapsed {
        (
            0.0,
            100.0,
            Some("Reset passed; waiting for next Claude turn or Sync".to_string()),
        )
    } else {
        let u = (raw_used * 10.0).round() / 10.0;
        let r = ((100.0 - u) * 10.0).round() / 10.0;
        (u, r, None)
    };

    let pace_ratio = if reset_elapsed {
        None
    } else {
        compute_pace_ratio(used_percent, Some(window_minutes), resets_at, now)
    };

    Some(QuotaWindow {
        id: id.to_string(),
        label: label.to_string(),
        window_minutes: Some(window_minutes),
        used_percent,
        remaining_percent,
        resets_at,
        reset_elapsed,
        pace_ratio,
        description,
    })
}

pub fn read_claude_snapshot() -> ProviderSnapshot {
    let now = chrono::Utc::now().timestamp();
    let path = claude_snapshot_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return ProviderSnapshot {
            id: "claude".into(),
            name: "Claude Code".into(),
            status: ProviderStatus::AwaitingData,
            source: "statusLine cache".into(),
            plan: None,
            active_model: None,
            updated_at: None,
            checked_at: now,
            error: Some("Run any Claude Code turn (Win or WSL2) or click Sync to populate".into()),
            groups: vec![],
            credits_note: None,
            history: vec![],
        };
    };

    let cache: ClaudeCacheFile = match serde_json::from_str(&raw) {
        Ok(c) => c,
        Err(e) => {
            return ProviderSnapshot {
                id: "claude".into(),
                name: "Claude Code".into(),
                status: ProviderStatus::Error,
                source: "statusLine cache".into(),
                plan: None,
                active_model: None,
                updated_at: None,
                checked_at: now,
                error: Some(format!("Invalid Claude snapshot JSON: {e}")),
                groups: vec![],
                credits_note: None,
                history: vec![],
            };
        }
    };

    let mut windows = Vec::new();
    if let Some(ref w5) = cache.five_hour {
        if let Some(qw) = build_claude_window(w5, "claude-5h", "5-hour", 300, cache.captured_at, now)
        {
            windows.push(qw);
        }
    }
    if let Some(ref w7) = cache.seven_day {
        if let Some(qw) =
            build_claude_window(w7, "claude-7d", "7-day", 10080, cache.captured_at, now)
        {
            windows.push(qw);
        }
    }

    let source_label = match cache.source.as_deref() {
        Some("wsl") => "statusLine · WSL2".to_string(),
        Some("windows") => "statusLine · Win".to_string(),
        Some("headless") => "Claude Sync probe".to_string(),
        Some(other) => format!("statusLine · {other}"),
        None => "statusLine cache".to_string(),
    };

    let age = now.saturating_sub(cache.captured_at);
    let all_elapsed = !windows.is_empty() && windows.iter().all(|w| w.reset_elapsed);
    let status = if windows.is_empty() {
        ProviderStatus::AwaitingData
    } else if all_elapsed {
        ProviderStatus::ResetPassed
    } else if age <= 900 {
        ProviderStatus::Live
    } else {
        ProviderStatus::Cached
    };

    let active_model = match (&cache.model, &cache.effort) {
        (Some(m), Some(e)) if !e.is_empty() && e != "-" => Some(format!("{m} · {e}")),
        (Some(m), _) => Some(m.clone()),
        _ => None,
    };

    let credits_note = cache
        .session_cost_usd
        .filter(|&c| c > 0.0)
        .map(|c| format!("Last session cost: ${c:.2}"));

    ProviderSnapshot {
        id: "claude".into(),
        name: "Claude Code".into(),
        status,
        source: source_label,
        plan: None,
        active_model,
        updated_at: Some(cache.captured_at),
        checked_at: now,
        error: None,
        groups: if windows.is_empty() {
            vec![]
        } else {
            vec![QuotaGroup {
                name: "Claude Subscription".into(),
                models_hint: None,
                windows,
            }]
        },
        credits_note,
        history: vec![],
    }
}

fn resolve_claude() -> Option<PathBuf> {
    if let Some(home) = dirs::home_dir() {
        let local_bin = home.join(".local").join("bin").join("claude.exe");
        if local_bin.is_file() {
            return Some(local_bin);
        }
    }
    find_in_path(&["claude.exe", "claude.cmd", "claude"])
}

fn write_cache_atomic(cache: &ClaudeCacheFile) -> Result<(), String> {
    let path = claude_snapshot_path();
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(cache)
        .map_err(|e| format!("Failed serializing Claude cache: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("Failed writing Claude cache: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("Failed renaming Claude cache: {e}"))?;
    Ok(())
}

/// Runs a minimal 1-turn Haiku headless probe ONLY when explicitly invoked by the user,
/// capturing any `rate_limit_event` frames from Claude Code's stream-json output.
pub async fn sync_claude_headless() -> Result<ProviderSnapshot, String> {
    let claude_bin = resolve_claude()
        .ok_or_else(|| "claude.exe not found in %USERPROFILE%\\.local\\bin or PATH".to_string())?;

    let mut cmd = Command::new(&claude_bin);
    cmd.args([
        "-p",
        "ok",
        "--model",
        "haiku",
        "--no-session-persistence",
        "--tools",
        "",
        "--output-format",
        "stream-json",
        "--verbose",
        "--max-turns",
        "1",
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| "Timed out running Claude headless sync".to_string())?
        .map_err(|e| format!("Failed to spawn claude.exe: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut existing: ClaudeCacheFile = fs::read_to_string(claude_snapshot_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let now = chrono::Utc::now().timestamp();
    let mut found_any = false;

    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };

        // Handle {"type":"rate_limit_event","rate_limit_info":{...}}
        if let Some(info) = v.get("rate_limit_info").filter(|x| x.is_object()) {
            let rl_type = info
                .get("rateLimitType")
                .or_else(|| info.get("rate_limit_type"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let util = info
                .get("utilization")
                .or_else(|| info.get("usedPercentage"))
                .or_else(|| info.get("used_percentage"))
                .and_then(|x| x.as_f64());
            let resets_at = info
                .get("resetsAt")
                .or_else(|| info.get("resets_at"))
                .cloned();

            if let Some(u) = util {
                let used_pct = if u <= 1.0 { u * 100.0 } else { u };
                let win = ClaudeCacheWindow {
                    used_percentage: Some(used_pct),
                    utilization: None,
                    resets_at,
                };
                if rl_type.contains("five") || rl_type.contains("5h") {
                    existing.five_hour = Some(win);
                    found_any = true;
                } else if rl_type.contains("seven") || rl_type.contains("7d") {
                    existing.seven_day = Some(win);
                    found_any = true;
                }
            }
        }

        // Also handle nested rate_limits object if present
        if let Some(rl) = v.get("rate_limits").filter(|x| x.is_object()) {
            if let Some(w5) = rl.get("five_hour").filter(|x| x.is_object()) {
                if let Ok(parsed) = serde_json::from_value::<ClaudeCacheWindow>(w5.clone()) {
                    existing.five_hour = Some(parsed);
                    found_any = true;
                }
            }
            if let Some(w7) = rl.get("seven_day").filter(|x| x.is_object()) {
                if let Ok(parsed) = serde_json::from_value::<ClaudeCacheWindow>(w7.clone()) {
                    existing.seven_day = Some(parsed);
                    found_any = true;
                }
            }
        }
    }

    if !found_any {
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "Claude sync failed: {}",
                stderr.trim().chars().take(180).collect::<String>()
            ));
        }
        // Even if the stream didn't include a rate_limit_event (e.g. clean 0% window),
        // don't wipe existing cache; report clearly.
        let _ = json!({});
        return Err(
            "Claude probe completed but emitted no rate_limit_event; run an interactive Claude turn so statusLine captures it".into()
        );
    }

    existing.captured_at = now;
    existing.source = Some("headless".to_string());
    write_cache_atomic(&existing)?;

    Ok(read_claude_snapshot())
}
