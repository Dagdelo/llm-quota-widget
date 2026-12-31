use crate::models::{ProviderSnapshot, ProviderStatus, QuotaGroup, QuotaWindow};
use crate::providers::{compute_pace_ratio, find_in_path};
use chrono::DateTime;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;
use tokio::process::Command;

#[cfg(windows)]
use crate::providers::CREATE_NO_WINDOW;

fn resolve_agy() -> Option<PathBuf> {
    if let Some(local) = dirs::data_local_dir() {
        let p = local.join("agy").join("bin").join("agy.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    find_in_path(&["agy.exe", "agy"])
}

fn window_minutes_from_key(key: &str) -> Option<u32> {
    match key.to_lowercase().as_str() {
        "5h" | "five_hour" => Some(300),
        "weekly" | "7d" | "seven_day" => Some(10080),
        "daily" | "24h" => Some(1440),
        _ => None,
    }
}

fn friendly_window_label(window: &str, name: &str) -> String {
    match window.to_lowercase().as_str() {
        "5h" | "five_hour" => "5-hour".to_string(),
        "weekly" | "7d" | "seven_day" => "7-day".to_string(),
        _ => name
            .replace(" Limit Remaining", "")
            .replace(" Remaining", "")
            .trim()
            .to_string(),
    }
}

fn sort_key(window: &str) -> u8 {
    match window.to_lowercase().as_str() {
        "5h" | "five_hour" => 0,
        "daily" | "24h" => 1,
        "weekly" | "7d" | "seven_day" => 2,
        _ => 3,
    }
}

pub async fn fetch_agy() -> ProviderSnapshot {
    let now = chrono::Utc::now().timestamp();
    let Some(agy_bin) = resolve_agy() else {
        return ProviderSnapshot {
            id: "agy".into(),
            name: "Antigravity".into(),
            status: ProviderStatus::Error,
            source: "agy usage --json".into(),
            plan: None,
            active_model: None,
            updated_at: None,
            checked_at: now,
            error: Some("agy CLI not found in PATH or %LOCALAPPDATA%\\agy\\bin".into()),
            groups: vec![],
            credits_note: None,
            history: vec![],
        };
    };

    let mut cmd = Command::new(&agy_bin);
    cmd.args(["usage", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = match tokio::time::timeout(Duration::from_secs(15), cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            return error_snapshot(now, format!("Failed to run agy usage: {e}"));
        }
        Err(_) => {
            return error_snapshot(now, "Timed out waiting for agy usage --json".into());
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.trim();
        return error_snapshot(
            now,
            if msg.is_empty() {
                format!("agy usage exited with {}", output.status)
            } else {
                msg.chars().take(180).collect()
            },
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = match serde_json::from_str(&stdout) {
        Ok(v) => v,
        Err(e) => return error_snapshot(now, format!("Failed to parse agy JSON: {e}")),
    };

    let groups_val = parsed
        .pointer("/command/data/groups")
        .and_then(|v| v.as_array());

    let Some(groups_arr) = groups_val else {
        return error_snapshot(now, "Unexpected agy usage JSON structure".into());
    };

    let mut groups = Vec::new();
    for g in groups_arr {
        let g_name = g
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Models")
            .to_string();
        let models_hint = g
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| s.trim_start_matches("Models within this group:").trim().to_string())
            .filter(|s| !s.is_empty());

        let mut windows = Vec::new();
        if let Some(buckets) = g.get("buckets").and_then(|v| v.as_array()) {
            let mut indexed: Vec<(u8, QuotaWindow)> = Vec::new();
            for b in buckets {
                let id = b
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("bucket")
                    .to_string();
                let raw_win = b.get("window").and_then(|v| v.as_str()).unwrap_or("");
                let raw_name = b.get("name").and_then(|v| v.as_str()).unwrap_or(raw_win);
                let rem_frac = b
                    .get("remaining_fraction")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                let remaining_percent = (rem_frac * 1000.0).round() / 10.0;
                let used_percent = ((100.0 - remaining_percent) * 10.0).round() / 10.0;
                let resets_at = b
                    .get("reset_time")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.timestamp());
                let window_minutes = window_minutes_from_key(raw_win);
                let pace_ratio = compute_pace_ratio(used_percent, window_minutes, resets_at, now);
                let description = b
                    .get("description")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());

                indexed.push((
                    sort_key(raw_win),
                    QuotaWindow {
                        id,
                        label: friendly_window_label(raw_win, raw_name),
                        window_minutes,
                        used_percent,
                        remaining_percent,
                        resets_at,
                        reset_elapsed: false,
                        pace_ratio,
                        description,
                    },
                ));
            }
            indexed.sort_by_key(|(k, _)| *k);
            windows = indexed.into_iter().map(|(_, w)| w).collect();
        }

        groups.push(QuotaGroup {
            name: g_name,
            models_hint,
            windows,
        });
    }

    ProviderSnapshot {
        id: "agy".into(),
        name: "Antigravity".into(),
        status: ProviderStatus::Live,
        source: "agy usage --json".into(),
        plan: None,
        active_model: None,
        updated_at: Some(now),
        checked_at: now,
        error: None,
        groups,
        credits_note: None,
        history: vec![],
    }
}

fn error_snapshot(now: i64, msg: String) -> ProviderSnapshot {
    ProviderSnapshot {
        id: "agy".into(),
        name: "Antigravity".into(),
        status: ProviderStatus::Error,
        source: "agy usage --json".into(),
        plan: None,
        active_model: None,
        updated_at: None,
        checked_at: now,
        error: Some(msg),
        groups: vec![],
        credits_note: None,
        history: vec![],
    }
}
