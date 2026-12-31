use crate::models::{ProviderSnapshot, ProviderStatus, QuotaGroup, QuotaWindow};
use crate::providers::{compute_pace_ratio, find_in_path};
use chrono::DateTime;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

#[cfg(windows)]
use crate::providers::CREATE_NO_WINDOW;

enum CodexCommand {
    NativeExe(PathBuf),
    CmdWrapper(PathBuf),
}

fn resolve_codex() -> Option<CodexCommand> {
    if let Some(p) = find_in_path(&["codex.exe"]) {
        return Some(CodexCommand::NativeExe(p));
    }
    if let Some(cmd_path) = find_in_path(&["codex.cmd", "codex"]) {
        if let Some(parent) = cmd_path.parent() {
            let native = parent
                .join("node_modules")
                .join("@openai")
                .join("codex")
                .join("node_modules")
                .join("@openai")
                .join("codex-win32-x64")
                .join("vendor")
                .join("x86_64-pc-windows-msvc")
                .join("bin")
                .join("codex.exe");
            if native.is_file() {
                return Some(CodexCommand::NativeExe(native));
            }
        }
        return Some(CodexCommand::CmdWrapper(cmd_path));
    }
    None
}

fn format_window_label(mins: Option<u32>, fallback: &str) -> String {
    match mins {
        Some(300) => "5-hour".to_string(),
        Some(10080) => "7-day".to_string(),
        Some(m) if m >= 1440 && m % 1440 == 0 => format!("{}-day", m / 1440),
        Some(m) if m >= 60 && m % 60 == 0 => format!("{}-hour", m / 60),
        Some(m) => format!("{m}m"),
        None => fallback.to_string(),
    }
}

fn capitalize_plan(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn parse_window_obj(obj: &Value, id: &str, fallback_label: &str, now: i64) -> Option<QuotaWindow> {
    let used = obj
        .get("usedPercent")
        .or_else(|| obj.get("used_percent"))
        .and_then(|v| v.as_f64())?;
    let used_percent = (used.clamp(0.0, 100.0) * 10.0).round() / 10.0;
    let remaining_percent = ((100.0 - used_percent) * 10.0).round() / 10.0;
    let window_minutes = obj
        .get("windowDurationMins")
        .or_else(|| obj.get("window_minutes"))
        .and_then(|v| v.as_u64())
        .map(|m| m as u32);
    let resets_at = obj
        .get("resetsAt")
        .or_else(|| obj.get("resets_at"))
        .and_then(|v| v.as_i64());
    let reset_elapsed = resets_at.map(|r| r <= now).unwrap_or(false);
    let pace_ratio = if reset_elapsed {
        None
    } else {
        compute_pace_ratio(used_percent, window_minutes, resets_at, now)
    };

    Some(QuotaWindow {
        id: id.to_string(),
        label: format_window_label(window_minutes, fallback_label),
        window_minutes,
        used_percent,
        remaining_percent,
        resets_at,
        reset_elapsed,
        pace_ratio,
        description: None,
    })
}

fn parse_rate_limit_entry(entry: &Value, default_name: &str, now: i64) -> (QuotaGroup, Option<String>, Option<String>) {
    let limit_id = entry
        .get("limitId")
        .or_else(|| entry.get("limit_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("codex");
    let limit_name = entry
        .get("limitName")
        .or_else(|| entry.get("limit_name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let plan = entry
        .get("planType")
        .or_else(|| entry.get("plan_type"))
        .and_then(|v| v.as_str())
        .map(capitalize_plan);

    let mut windows = Vec::new();
    if let Some(sec) = entry.get("secondary").filter(|v| v.is_object()) {
        if let Some(w) = parse_window_obj(sec, &format!("{limit_id}-secondary"), "Secondary", now) {
            windows.push(w);
        }
    }
    if let Some(pri) = entry.get("primary").filter(|v| v.is_object()) {
        if let Some(w) = parse_window_obj(pri, &format!("{limit_id}-primary"), "Primary", now) {
            windows.push(w);
        }
    }
    // Order shorter windows first (e.g. 5h before 7d)
    windows.sort_by_key(|w| w.window_minutes.unwrap_or(u32::MAX));

    let credits_note = entry.get("credits").and_then(|c| {
        if c.get("unlimited").and_then(|v| v.as_bool()) == Some(true) {
            Some("Unlimited credits".to_string())
        } else if c.get("hasCredits").or_else(|| c.get("has_credits")).and_then(|v| v.as_bool()) == Some(true) {
            let bal = c.get("balance").and_then(|v| v.as_str()).unwrap_or("0");
            Some(format!("Credits: {bal}"))
        } else {
            None
        }
    });

    let group_name = limit_name
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            if limit_id == "codex" {
                default_name.to_string()
            } else {
                capitalize_plan(limit_id)
            }
        });

    (
        QuotaGroup {
            name: group_name,
            models_hint: None,
            windows,
        },
        plan,
        credits_note,
    )
}

async fn fetch_via_app_server(now: i64) -> Result<ProviderSnapshot, String> {
    let codex_cmd = resolve_codex().ok_or_else(|| "codex CLI not found in PATH".to_string())?;

    let mut cmd = match codex_cmd {
        CodexCommand::NativeExe(exe) => {
            let mut c = Command::new(exe);
            c.args(["app-server", "--stdio"]);
            c
        }
        CodexCommand::CmdWrapper(wrapper) => {
            let mut c = Command::new("cmd.exe");
            c.args(["/C", &wrapper.to_string_lossy(), "app-server", "--stdio"]);
            c
        }
    };

    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn codex app-server: {e}"))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Failed to open codex app-server stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to open codex app-server stdout".to_string())?;

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "clientInfo": { "name": "llm-quota-widget", "version": "0.1.0" } }
    });
    let init_notif = json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} });
    let read_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "account/rateLimits/read",
        "params": {}
    });

    let payload = format!("{init_req}\n{init_notif}\n{read_req}\n");
    if let Err(e) = stdin.write_all(payload.as_bytes()).await {
        let _ = child.kill().await;
        return Err(format!("Failed writing JSON-RPC to codex: {e}"));
    }
    let _ = stdin.flush().await;

    let mut reader = BufReader::new(stdout).lines();
    let result_val = tokio::time::timeout(Duration::from_secs(12), async {
        while let Ok(Some(line)) = reader.next_line().await {
            if let Ok(val) = serde_json::from_str::<Value>(&line) {
                if val.get("id").and_then(|v| v.as_i64()) == Some(2) {
                    if let Some(err) = val.get("error") {
                        return Err(format!("codex RPC error: {err}"));
                    }
                    return val
                        .get("result")
                        .cloned()
                        .ok_or_else(|| "codex RPC missing result".to_string());
                }
            }
        }
        Err("codex app-server closed before responding".to_string())
    })
    .await;

    let _ = child.kill().await;

    let res = match result_val {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err("Timed out waiting for codex app-server".to_string()),
    };

    let mut groups = Vec::new();
    let mut plan: Option<String> = None;
    let mut credits_parts: Vec<String> = Vec::new();

    if let Some(by_id) = res.get("rateLimitsByLimitId").and_then(|v| v.as_object()) {
        if !by_id.is_empty() {
            let mut keys: Vec<&String> = by_id.keys().collect();
            keys.sort();
            for k in keys {
                let entry = &by_id[k];
                let (grp, p, cred) = parse_rate_limit_entry(entry, "Codex Allowance", now);
                if plan.is_none() {
                    plan = p;
                }
                if let Some(c) = cred {
                    if !credits_parts.contains(&c) {
                        credits_parts.push(c);
                    }
                }
                if !grp.windows.is_empty() {
                    groups.push(grp);
                }
            }
        }
    }

    if groups.is_empty() {
        if let Some(rl) = res.get("rateLimits").filter(|v| v.is_object()) {
            let (grp, p, cred) = parse_rate_limit_entry(rl, "Codex Allowance", now);
            plan = p;
            if let Some(c) = cred {
                credits_parts.push(c);
            }
            if !grp.windows.is_empty() {
                groups.push(grp);
            }
        }
    }

    if let Some(reset_count) = res
        .pointer("/rateLimitResetCredits/availableCount")
        .and_then(|v| v.as_u64())
    {
        if reset_count > 0 {
            credits_parts.push(format!("{reset_count} reset credit(s) available"));
        }
    }

    Ok(ProviderSnapshot {
        id: "codex".into(),
        name: "Codex".into(),
        status: ProviderStatus::Live,
        source: "codex app-server".into(),
        plan,
        active_model: None,
        updated_at: Some(now),
        checked_at: now,
        error: None,
        groups,
        credits_note: if credits_parts.is_empty() {
            None
        } else {
            Some(credits_parts.join(" · "))
        },
        history: vec![],
    })
}

fn collect_recent_jsonl_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(years) = fs::read_dir(root) else {
        return files;
    };
    let mut y_dirs: Vec<PathBuf> = years
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    y_dirs.sort();
    for y in y_dirs.into_iter().rev().take(2) {
        let Ok(months) = fs::read_dir(&y) else { continue };
        let mut m_dirs: Vec<PathBuf> = months
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        m_dirs.sort();
        for m in m_dirs.into_iter().rev().take(2) {
            let Ok(days) = fs::read_dir(&m) else { continue };
            let mut d_dirs: Vec<PathBuf> = days
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            d_dirs.sort();
            for d in d_dirs.into_iter().rev().take(3) {
                let Ok(entries) = fs::read_dir(&d) else { continue };
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("jsonl") {
                        files.push(p);
                    }
                }
                if files.len() >= 12 {
                    break;
                }
            }
            if files.len() >= 12 {
                break;
            }
        }
        if files.len() >= 12 {
            break;
        }
    }
    files.sort_by_key(|p| {
        fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
    });
    files.into_iter().rev().take(4).collect()
}

fn read_tail_rate_limit(path: &Path) -> Option<(i64, Value)> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(131_072);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = String::new();
    f.read_to_string(&mut buf).ok()?;

    let mut latest: Option<(i64, Value)> = None;
    for line in buf.lines() {
        if !line.contains("rate_limits") {
            continue;
        }
        if let Ok(obj) = serde_json::from_str::<Value>(line) {
            let rl = obj
                .pointer("/payload/rate_limits")
                .or_else(|| obj.get("rate_limits"))
                .filter(|v| v.is_object());
            if let Some(rl_val) = rl {
                let ts = obj
                    .get("timestamp")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.timestamp())
                    .unwrap_or_else(|| chrono::Utc::now().timestamp());
                latest = Some((ts, rl_val.clone()));
            }
        }
    }
    latest
}

pub fn codex_session_roots() -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    if let Some(home) = dirs::home_dir() {
        let win = home.join(".codex").join("sessions");
        if win.is_dir() {
            roots.push(("Windows session".to_string(), win));
        }
    }
    // Check common WSL distro home paths without blocking indefinitely
    let wsl_candidates = [
        r"\\wsl.localhost\Ubuntu-26.04\home\henrique\.codex\sessions",
        r"\\wsl.localhost\Ubuntu\home\henrique\.codex\sessions",
    ];
    for c in wsl_candidates {
        let p = PathBuf::from(c);
        if p.is_dir() {
            roots.push(("WSL2 session".to_string(), p));
            break;
        }
    }
    roots
}

pub async fn read_latest_codex_jsonl() -> Option<ProviderSnapshot> {
    let now = chrono::Utc::now().timestamp();
    let res = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::task::spawn_blocking(move || {
            let mut best: Option<(i64, String, Value)> = None;
            for (label, root) in codex_session_roots() {
                for file in collect_recent_jsonl_files(&root) {
                    if let Some((ts, rl)) = read_tail_rate_limit(&file) {
                        if best.as_ref().map(|(bts, _, _)| ts > *bts).unwrap_or(true) {
                            best = Some((ts, label.clone(), rl));
                        }
                    }
                }
            }
            best
        }),
    )
    .await
    .ok()?
    .ok()?;

    let (ts, source_label, rl) = res?;
    let (grp, plan, cred) = parse_rate_limit_entry(&rl, "Codex Allowance", now);
    let all_elapsed = !grp.windows.is_empty() && grp.windows.iter().all(|w| w.reset_elapsed);

    Some(ProviderSnapshot {
        id: "codex".into(),
        name: "Codex".into(),
        status: if all_elapsed {
            ProviderStatus::ResetPassed
        } else {
            ProviderStatus::Cached
        },
        source: format!("{source_label} JSONL"),
        plan,
        active_model: None,
        updated_at: Some(ts),
        checked_at: now,
        error: None,
        groups: if grp.windows.is_empty() {
            vec![]
        } else {
            vec![grp]
        },
        credits_note: cred,
        history: vec![],
    })
}

pub async fn fetch_codex() -> ProviderSnapshot {
    let now = chrono::Utc::now().timestamp();
    match fetch_via_app_server(now).await {
        Ok(snap) => snap,
        Err(rpc_err) => {
            if let Some(mut fallback) = read_latest_codex_jsonl().await {
                fallback.error = Some(format!("Live RPC unavailable ({rpc_err}); showing latest session"));
                fallback
            } else {
                ProviderSnapshot {
                    id: "codex".into(),
                    name: "Codex".into(),
                    status: ProviderStatus::Error,
                    source: "codex app-server".into(),
                    plan: None,
                    active_model: None,
                    updated_at: None,
                    checked_at: now,
                    error: Some(rpc_err),
                    groups: vec![],
                    credits_note: None,
                    history: vec![],
                }
            }
        }
    }
}
