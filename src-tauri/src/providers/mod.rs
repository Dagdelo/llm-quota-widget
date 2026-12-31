pub mod agy;
pub mod claude;
pub mod codex;

use std::path::PathBuf;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Compute burn pace relative to elapsed fraction of the quota window.
/// Returns Some(ratio) where 1.0 = exactly on linear pace, >1.0 = burning faster than budget.
pub fn compute_pace_ratio(
    used_percent: f64,
    window_minutes: Option<u32>,
    resets_at: Option<i64>,
    now: i64,
) -> Option<f64> {
    let mins = window_minutes? as f64;
    let reset = resets_at?;
    if mins <= 0.0 || reset <= now || used_percent <= 0.1 {
        return None;
    }
    let window_secs = mins * 60.0;
    let remaining_secs = (reset - now) as f64;
    if remaining_secs > window_secs {
        return None;
    }
    let elapsed_fraction = (window_secs - remaining_secs) / window_secs;
    if elapsed_fraction < 0.04 {
        return None;
    }
    let used_fraction = (used_percent / 100.0).clamp(0.0, 1.0);
    let ratio = used_fraction / elapsed_fraction;
    Some((ratio * 100.0).round() / 100.0)
}

pub fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
