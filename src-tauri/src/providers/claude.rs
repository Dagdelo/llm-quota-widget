use crate::models::{ProviderSnapshot, ProviderStatus, QuotaGroup, QuotaWindow};
use crate::providers::{compute_pace_ratio, find_in_path};
use crate::state::{claude_sessions_dir, claude_snapshot_path};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::process::Command;

#[cfg(windows)]
use crate::providers::CREATE_NO_WINDOW;

const SESSION_RETENTION_SECS: i64 = 7 * 24 * 3600;
const STALE_TMP_SECS: u64 = 300;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ClaudeCacheWindow {
    used_percentage: Option<f64>,
    utilization: Option<f64>,
    resets_at: Option<Value>,
    #[serde(default)]
    at_limit: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ClaudeCacheFile {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    api_sig: Option<String>,
    #[serde(default)]
    last_api_at: Option<i64>,
    captured_at: i64,
    source: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    session_cost_usd: Option<f64>,
    five_hour: Option<ClaudeCacheWindow>,
    seven_day: Option<ClaudeCacheWindow>,
    #[serde(default)]
    fable: Option<ClaudeCacheWindow>,
    #[serde(default)]
    rate_limits: Option<Value>,
}

impl ClaudeCacheFile {
    fn effective_api_ts(&self) -> i64 {
        self.last_api_at.unwrap_or(self.captured_at)
    }

    fn effective_fable(&self) -> Option<ClaudeCacheWindow> {
        if let Some(ref f) = self.fable {
            if extract_used_percent(f).is_some() {
                return Some(f.clone());
            }
        }
        let rl = self.rate_limits.as_ref()?;
        extract_fable_from_value(rl)
    }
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

fn parse_window_value(v: &Value) -> Option<ClaudeCacheWindow> {
    let obj = v.as_object()?;
    let used_percentage = obj
        .get("used_percentage")
        .or_else(|| obj.get("usedPercentage"))
        .and_then(|x| x.as_f64());
    let utilization = obj.get("utilization").and_then(|x| x.as_f64());
    if used_percentage.is_none() && utilization.is_none() {
        return None;
    }
    let resets_at = obj
        .get("resets_at")
        .or_else(|| obj.get("resetsAt"))
        .cloned();
    let at_limit = obj
        .get("at_limit")
        .or_else(|| obj.get("atLimit"))
        .and_then(|x| x.as_bool());

    Some(ClaudeCacheWindow {
        used_percentage,
        utilization,
        resets_at,
        at_limit,
    })
}

fn extract_fable_from_scopes(scopes: &Value) -> Option<ClaudeCacheWindow> {
    let obj = scopes.as_object()?;
    let mut candidates = Vec::new();
    if let Some(claimed) = obj.get("claimed").and_then(parse_window_value) {
        candidates.push(claimed);
    }
    if let Some(others) = obj.get("others").and_then(|x| x.as_object()) {
        for val in others.values() {
            if let Some(w) = parse_window_value(val) {
                candidates.push(w);
            }
        }
    }
    candidates.into_iter().max_by(|a, b| {
        extract_used_percent(a)
            .unwrap_or(-1.0)
            .partial_cmp(&extract_used_percent(b).unwrap_or(-1.0))
            .unwrap_or(Ordering::Equal)
    })
}

fn extract_fable_from_value(v: &Value) -> Option<ClaudeCacheWindow> {
    if let Some(w) = v
        .get("fable")
        .or_else(|| v.get("seven_day_overage_included"))
        .and_then(parse_window_value)
    {
        return Some(w);
    }
    if let Some(scopes) = v.get("usageScopes").or_else(|| v.get("usage_scopes")) {
        if let Some(w) = extract_fable_from_scopes(scopes) {
            return Some(w);
        }
    }
    if let Some(arr) = v.get("model_scoped").and_then(|x| x.as_array()) {
        for item in arr {
            let name = item
                .get("display_name")
                .or_else(|| item.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if name.to_lowercase().contains("fable") {
                if let Some(w) = parse_window_value(item) {
                    return Some(w);
                }
            }
        }
    }
    None
}

fn parse_rate_limit_line(v: &Value, probe: &mut ClaudeCacheFile) -> bool {
    let mut found_any = false;

    if let Some(info) = v.get("rate_limit_info").filter(|x| x.is_object()) {
        // Modern Claude Code emits structured unifiedWindows + usageScopes
        if let Some(uw) = info.get("unifiedWindows").and_then(|x| x.as_object()) {
            if let Some(w5) = uw.get("five_hour").and_then(parse_window_value) {
                probe.five_hour = Some(w5);
                found_any = true;
            }
            if let Some(w7) = uw.get("seven_day").and_then(parse_window_value) {
                probe.seven_day = Some(w7);
                found_any = true;
            }
            if let Some(wf) = uw
                .get("seven_day_overage_included")
                .and_then(parse_window_value)
            {
                probe.fable = Some(wf);
                found_any = true;
            }
        }

        if let Some(wf) = extract_fable_from_value(info) {
            probe.fable = Some(wf);
            found_any = true;
        }

        // Fallback to flat rate_limit_info fields if unifiedWindows wasn't present
        let rl_type = info
            .get("rateLimitType")
            .or_else(|| info.get("rate_limit_type"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if let Some(win) = parse_window_value(info) {
            if rl_type.contains("five") || rl_type.contains("5h") {
                if probe.five_hour.is_none() {
                    probe.five_hour = Some(win);
                    found_any = true;
                }
            } else if rl_type.contains("overage_included") || rl_type.contains("fable") {
                if probe.fable.is_none() {
                    probe.fable = Some(win);
                    found_any = true;
                }
            } else if rl_type.contains("seven") || rl_type.contains("7d") {
                if probe.seven_day.is_none() {
                    probe.seven_day = Some(win);
                    found_any = true;
                }
            }
        }
    }

    if let Some(rl) = v.get("rate_limits").filter(|x| x.is_object()) {
        if let Some(w5) = rl.get("five_hour").and_then(parse_window_value) {
            probe.five_hour = Some(w5);
            found_any = true;
        }
        if let Some(w7) = rl.get("seven_day").and_then(parse_window_value) {
            probe.seven_day = Some(w7);
            found_any = true;
        }
        if let Some(wf) = extract_fable_from_value(rl) {
            probe.fable = Some(wf);
            found_any = true;
        }
    }

    found_any
}

fn build_claude_window(
    w: &ClaudeCacheWindow,
    id: &str,
    label: &str,
    window_minutes: u32,
    observed_at: i64,
    now: i64,
) -> Option<QuotaWindow> {
    let raw_used = extract_used_percent(w)?;
    let resets_at = parse_ts(&w.resets_at);
    let reset_elapsed = resets_at
        .map(|r| r <= now && observed_at < r)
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
        let desc = if w.at_limit == Some(true) {
            Some("At bucket limit".to_string())
        } else {
            None
        };
        (u, r, desc)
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

fn compare_freshness(
    a: &ClaudeCacheFile,
    b: &ClaudeCacheFile,
    a_used: Option<f64>,
    b_used: Option<f64>,
) -> Ordering {
    a.effective_api_ts()
        .cmp(&b.effective_api_ts())
        .then_with(|| {
            let a_headless = a.source.as_deref() == Some("headless");
            let b_headless = b.source.as_deref() == Some("headless");
            a_headless.cmp(&b_headless)
        })
        .then_with(|| a.captured_at.cmp(&b.captured_at))
        .then_with(|| {
            a_used
                .unwrap_or(-1.0)
                .partial_cmp(&b_used.unwrap_or(-1.0))
                .unwrap_or(Ordering::Equal)
        })
}

fn pick_newest_for_window<'a>(
    caches: &'a [ClaudeCacheFile],
    get_win: impl Fn(&ClaudeCacheFile) -> Option<ClaudeCacheWindow>,
) -> Option<(&'a ClaudeCacheFile, ClaudeCacheWindow)> {
    let mut best: Option<(&ClaudeCacheFile, ClaudeCacheWindow)> = None;
    for c in caches {
        let Some(w) = get_win(c) else { continue };
        let Some(used) = extract_used_percent(&w) else {
            continue;
        };
        match &best {
            None => best = Some((c, w)),
            Some((cur_c, cur_w)) => {
                let cur_used = extract_used_percent(cur_w);
                if compare_freshness(c, cur_c, Some(used), cur_used) == Ordering::Greater {
                    best = Some((c, w));
                }
            }
        }
    }
    best
}

fn snapshot_from_caches(caches: &[ClaudeCacheFile], now: i64) -> ProviderSnapshot {
    if caches.is_empty() {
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
    }

    let newest_meta = caches
        .iter()
        .max_by(|a, b| compare_freshness(a, b, None, None))
        .unwrap();

    // Prefer latest interactive session for active model / cost display when newest is a headless probe
    let model_meta = caches
        .iter()
        .filter(|c| c.model.is_some())
        .max_by(|a, b| compare_freshness(a, b, None, None))
        .unwrap_or(newest_meta);

    let best_5h = pick_newest_for_window(caches, |c| c.five_hour.clone());
    let best_7d = pick_newest_for_window(caches, |c| c.seven_day.clone());
    let best_fable = pick_newest_for_window(caches, |c| c.effective_fable());

    let mut windows = Vec::new();
    let mut latest_window_ts: Option<i64> = None;

    if let Some((c5, w5)) = best_5h {
        let obs = c5.effective_api_ts();
        if let Some(qw) = build_claude_window(&w5, "claude-5h", "5-hour", 300, obs, now) {
            latest_window_ts = Some(latest_window_ts.map(|t| t.max(obs)).unwrap_or(obs));
            windows.push(qw);
        }
    }
    if let Some((c7, w7)) = best_7d {
        let obs = c7.effective_api_ts();
        if let Some(qw) = build_claude_window(&w7, "claude-7d", "7-day", 10080, obs, now) {
            latest_window_ts = Some(latest_window_ts.map(|t| t.max(obs)).unwrap_or(obs));
            windows.push(qw);
        }
    }
    if let Some((cf, wf)) = best_fable {
        let obs = cf.effective_api_ts();
        if let Some(qw) = build_claude_window(&wf, "claude-fable", "Fable", 10080, obs, now) {
            latest_window_ts = Some(latest_window_ts.map(|t| t.max(obs)).unwrap_or(obs));
            windows.push(qw);
        }
    }

    let updated_at = latest_window_ts.unwrap_or_else(|| newest_meta.effective_api_ts());

    let source_label = match newest_meta.source.as_deref() {
        Some("wsl") => "statusLine · WSL2".to_string(),
        Some("windows") => "statusLine · Win".to_string(),
        Some("headless") => "Claude Sync probe".to_string(),
        Some(other) => format!("statusLine · {other}"),
        None => "statusLine cache".to_string(),
    };

    let age = now.saturating_sub(updated_at);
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

    let active_model = match (&model_meta.model, &model_meta.effort) {
        (Some(m), Some(e)) if !e.is_empty() && e != "-" => Some(format!("{m} · {e}")),
        (Some(m), _) => Some(m.clone()),
        _ => None,
    };

    let credits_note = model_meta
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
        updated_at: Some(updated_at),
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

fn load_all_claude_caches(now: i64) -> Vec<ClaudeCacheFile> {
    let mut caches = Vec::new();
    let sessions_dir = claude_sessions_dir();

    if let Ok(entries) = fs::read_dir(&sessions_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if fname.contains(".tmp.") {
                if let Ok(age) = fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .and_then(|t| {
                        SystemTime::now()
                            .duration_since(t)
                            .map_err(|_| std::io::Error::other("clock"))
                    })
                {
                    if age.as_secs() > STALE_TMP_SECS {
                        let _ = fs::remove_file(&p);
                    }
                }
                continue;
            }
            if p.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&p) {
                if let Ok(c) = serde_json::from_str::<ClaudeCacheFile>(&raw) {
                    if now.saturating_sub(c.captured_at) > SESSION_RETENTION_SECS {
                        let _ = fs::remove_file(&p);
                        continue;
                    }
                    caches.push(c);
                }
            }
        }
    }

    let legacy = claude_snapshot_path();
    if let Ok(raw) = fs::read_to_string(&legacy) {
        if let Ok(c) = serde_json::from_str::<ClaudeCacheFile>(&raw) {
            if now.saturating_sub(c.captured_at) <= SESSION_RETENTION_SECS {
                caches.push(c);
            }
        }
    }

    caches
}

fn caches_need_fable_sync(caches: &[ClaudeCacheFile], now: i64) -> bool {
    let latest_fable_ts = pick_newest_for_window(caches, |c| c.effective_fable())
        .map(|(c, _)| c.effective_api_ts());

    let Some(fable_ts) = latest_fable_ts else {
        // No Fable reading captured yet
        return true;
    };

    // If a Fable session had newer API activity than our last Fable bucket reading, refresh
    let latest_fable_turn = caches
        .iter()
        .filter(|c| {
            c.model
                .as_deref()
                .map(|m| m.to_lowercase().contains("fable"))
                .unwrap_or(false)
        })
        .map(|c| c.effective_api_ts())
        .max();

    if let Some(turn_ts) = latest_fable_turn {
        if turn_ts > fable_ts && now.saturating_sub(turn_ts) < SESSION_RETENTION_SECS {
            return true;
        }
    }

    false
}

pub fn needs_fable_sync(now: i64) -> bool {
    let caches = load_all_claude_caches(now);
    caches_need_fable_sync(&caches, now)
}

pub fn read_claude_snapshot() -> ProviderSnapshot {
    let now = chrono::Utc::now().timestamp();
    let caches = load_all_claude_caches(now);
    snapshot_from_caches(&caches, now)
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

fn write_cache_atomic(path: &Path, cache: &ClaudeCacheFile) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(cache)
        .map_err(|e| format!("Failed serializing Claude cache: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("Failed writing Claude cache: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("Failed renaming Claude cache: {e}"))?;
    Ok(())
}

/// Runs a minimal 1-turn Haiku headless probe to capture `rate_limit_event` frames
/// (including `unifiedWindows` and Fable `usageScopes`) without spending Fable quota.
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
    let now = chrono::Utc::now().timestamp();
    let mut probe = ClaudeCacheFile {
        session_id: Some("_headless".to_string()),
        api_sig: None,
        last_api_at: Some(now),
        captured_at: now,
        source: Some("headless".to_string()),
        model: None,
        effort: None,
        session_cost_usd: None,
        five_hour: None,
        seven_day: None,
        fable: None,
        rate_limits: None,
    };
    let mut found_any = false;

    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if parse_rate_limit_line(&v, &mut probe) {
            found_any = true;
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
        let _ = json!({});
        return Err(
            "Claude probe completed but emitted no rate_limit_event; run an interactive Claude turn so statusLine captures it".into(),
        );
    }

    let headless_path = claude_sessions_dir().join("_headless.json");
    write_cache_atomic(&headless_path, &probe)?;

    Ok(read_claude_snapshot())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(pct: f64, resets_at: i64) -> ClaudeCacheWindow {
        ClaudeCacheWindow {
            used_percentage: Some(pct),
            utilization: None,
            resets_at: Some(json!(resets_at)),
            at_limit: None,
        }
    }

    fn cache(
        sid: &str,
        last_api_at: i64,
        captured_at: i64,
        source: &str,
        five_hour: Option<ClaudeCacheWindow>,
        seven_day: Option<ClaudeCacheWindow>,
    ) -> ClaudeCacheFile {
        ClaudeCacheFile {
            session_id: Some(sid.into()),
            api_sig: Some(format!("{sid}-{last_api_at}")),
            last_api_at: Some(last_api_at),
            captured_at,
            source: Some(source.into()),
            model: Some(sid.into()),
            effort: None,
            session_cost_usd: None,
            five_hour,
            seven_day,
            fable: None,
            rate_limits: None,
        }
    }

    #[test]
    fn idle_session_with_older_last_api_at_does_not_overwrite_active_session() {
        let now = 1_800_000_000;
        let reset = now + 500_000;
        let idle = cache("fable", now - 7200, now, "wsl", None, Some(win(7.0, reset)));
        let active = cache("sonnet", now - 10, now - 10, "wsl", None, Some(win(37.0, reset)));

        let snap = snapshot_from_caches(&[idle, active], now);
        assert_eq!(snap.primary_pressure(), Some((37.0, 63.0)));
        assert_eq!(snap.active_model.as_deref(), Some("sonnet"));
    }

    #[test]
    fn early_reset_with_newer_last_api_at_drops_usage_even_with_same_resets_at() {
        let now = 1_800_000_000;
        let reset = now + 500_000;
        let before_reset = cache("tab1", now - 300, now - 300, "wsl", None, Some(win(40.0, reset)));
        let after_reset = cache("tab2", now - 5, now - 5, "wsl", None, Some(win(2.0, reset)));

        let snap = snapshot_from_caches(&[before_reset, after_reset], now);
        assert_eq!(snap.primary_pressure(), Some((2.0, 98.0)));
    }

    #[test]
    fn null_five_hour_in_newer_session_preserves_valid_five_hour_from_peer() {
        let now = 1_800_000_000;
        let reset_5h = now + 10_000;
        let reset_7d = now + 500_000;
        let s1 = cache(
            "s1",
            now - 60,
            now - 60,
            "wsl",
            Some(win(42.0, reset_5h)),
            Some(win(35.0, reset_7d)),
        );
        let s2 = cache("s2", now - 5, now - 5, "wsl", None, Some(win(37.0, reset_7d)));

        let snap = snapshot_from_caches(&[s1, s2], now);
        let wins = &snap.groups[0].windows;
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].id, "claude-5h");
        assert_eq!(wins[0].used_percent, 42.0);
        assert_eq!(wins[1].id, "claude-7d");
        assert_eq!(wins[1].used_percent, 37.0);
    }

    #[test]
    fn headless_sync_probe_overrides_older_statusline_snapshot() {
        let now = 1_800_000_000;
        let reset = now + 500_000;
        let stale = cache("tab1", now - 600, now - 600, "wsl", None, Some(win(37.0, reset)));
        let sync = cache("_headless", now, now, "headless", None, Some(win(0.0, reset)));

        let snap = snapshot_from_caches(&[stale, sync], now);
        assert_eq!(snap.primary_pressure(), Some((0.0, 100.0)));
        assert_eq!(snap.source, "Claude Sync probe");
    }

    #[test]
    fn parses_unified_windows_and_usage_scopes_from_rate_limit_event() {
        let line: Value = json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "status": "allowed",
                "resetsAt": 1799229600,
                "rateLimitType": "seven_day",
                "unifiedWindows": {
                    "seven_day": { "utilization": 0.44, "resetsAt": 1799229600, "status": "allowed" }
                },
                "usageScopes": {
                    "others": {
                        "264d05e766ec": { "utilization": 0.86, "resets_at": 1799229600, "at_limit": false }
                    }
                }
            }
        });

        let mut probe = ClaudeCacheFile {
            captured_at: 1798718000,
            last_api_at: Some(1798718000),
            source: Some("headless".into()),
            ..Default::default()
        };
        assert!(parse_rate_limit_line(&line, &mut probe));
        let snap = snapshot_from_caches(&[probe], 1798718000);
        let wins = &snap.groups[0].windows;
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].id, "claude-7d");
        assert_eq!(wins[0].used_percent, 44.0);
        assert_eq!(wins[1].id, "claude-fable");
        assert_eq!(wins[1].label, "Fable");
        assert_eq!(wins[1].used_percent, 86.0);
        assert_eq!(wins[1].remaining_percent, 14.0);
    }

    #[test]
    fn fable_window_merges_with_newer_seven_day_statusline_and_triggers_sync_after_fable_turn() {
        let now = 1_800_000_000;
        let reset = now + 500_000;
        let mut probe = cache("_headless", now - 300, now - 300, "headless", None, Some(win(44.0, reset)));
        probe.model = None;
        probe.fable = Some(win(86.0, reset));

        let opus_turn = cache("Opus 5.6", now - 20, now - 20, "wsl", None, Some(win(45.0, reset)));
        let snap = snapshot_from_caches(&[probe.clone(), opus_turn.clone()], now);
        let wins = &snap.groups[0].windows;
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].id, "claude-7d");
        assert_eq!(wins[0].used_percent, 45.0);
        assert_eq!(wins[1].id, "claude-fable");
        assert_eq!(wins[1].used_percent, 86.0);
        assert_eq!(snap.active_model.as_deref(), Some("Opus 5.6"));
        assert!(!caches_need_fable_sync(&[probe.clone(), opus_turn], now));

        let fable_turn = cache("Fable 5.2", now - 5, now - 5, "wsl", None, Some(win(46.0, reset)));
        assert!(caches_need_fable_sync(&[probe, fable_turn], now));
    }
}
