use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    Compact,
    Detailed,
}

impl Default for ViewMode {
    fn default() -> Self {
        Self::Compact
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DisplayMode {
    Remaining,
    Used,
}

impl Default for DisplayMode {
    fn default() -> Self {
        Self::Remaining
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatus {
    Live,
    Cached,
    ResetPassed,
    AwaitingData,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub id: String,
    pub label: String,
    pub window_minutes: Option<u32>,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub resets_at: Option<i64>,
    pub reset_elapsed: bool,
    pub pace_ratio: Option<f64>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaGroup {
    pub name: String,
    pub models_hint: Option<String>,
    pub windows: Vec<QuotaWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryPoint {
    pub ts: i64,
    pub used_percent: f64,
    pub remaining_percent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSnapshot {
    pub id: String,
    pub name: String,
    pub status: ProviderStatus,
    pub source: String,
    pub plan: Option<String>,
    pub active_model: Option<String>,
    pub updated_at: Option<i64>,
    pub checked_at: i64,
    pub error: Option<String>,
    pub groups: Vec<QuotaGroup>,
    pub credits_note: Option<String>,
    pub history: Vec<HistoryPoint>,
}

impl ProviderSnapshot {
    /// Returns the highest-pressure (max used_percent) window for compact summary,
    /// tray tooltip, and sparkline recording. For AGY, prefers the Gemini Models
    /// group over third-party Claude/GPT models.
    pub fn primary_pressure(&self) -> Option<(f64, f64)> {
        if self.id == "claude" {
            for g in &self.groups {
                if let Some(w) = g.windows.iter().find(|w| w.id == "claude-7d") {
                    return Some((w.used_percent, w.remaining_percent));
                }
            }
        }

        let gemini_groups: Vec<&QuotaGroup> = if self.id == "agy" {
            self.groups
                .iter()
                .filter(|g| g.name.to_lowercase().contains("gemini"))
                .collect()
        } else {
            Vec::new()
        };
        let source_groups: Vec<&QuotaGroup> = if !gemini_groups.is_empty() {
            gemini_groups
        } else {
            self.groups.iter().collect()
        };

        let mut best: Option<(f64, f64)> = None;
        for g in source_groups {
            for w in &g.windows {
                match best {
                    None => best = Some((w.used_percent, w.remaining_percent)),
                    Some((cur_used, _)) if w.used_percent > cur_used => {
                        best = Some((w.used_percent, w.remaining_percent));
                    }
                    _ => {}
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_window(id: &str, used: f64) -> QuotaWindow {
        QuotaWindow {
            id: id.into(),
            label: id.into(),
            window_minutes: Some(10080),
            used_percent: used,
            remaining_percent: 100.0 - used,
            resets_at: None,
            reset_elapsed: false,
            pace_ratio: None,
            description: None,
        }
    }

    #[test]
    fn agy_primary_pressure_prefers_gemini_group() {
        let snap = ProviderSnapshot {
            id: "agy".into(),
            name: "Antigravity".into(),
            status: ProviderStatus::Live,
            source: "agy usage --json".into(),
            plan: None,
            active_model: None,
            updated_at: Some(1),
            checked_at: 1,
            error: None,
            groups: vec![
                QuotaGroup {
                    name: "Gemini Models".into(),
                    models_hint: None,
                    windows: vec![
                        sample_window("gemini-5h", 7.0),
                        sample_window("gemini-weekly", 24.0),
                    ],
                },
                QuotaGroup {
                    name: "Claude and GPT models".into(),
                    models_hint: None,
                    windows: vec![sample_window("3p-weekly", 50.0)],
                },
            ],
            credits_note: None,
            history: vec![],
        };

        assert_eq!(snap.primary_pressure(), Some((24.0, 76.0)));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub view_mode: ViewMode,
    pub display_mode: DisplayMode,
    pub always_on_top: bool,
    pub launch_at_login: bool,
    pub poll_interval_active_sec: u64,
    pub poll_interval_idle_sec: u64,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub detailed_height: Option<u32>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            view_mode: ViewMode::Compact,
            display_mode: DisplayMode::Remaining,
            always_on_top: false,
            launch_at_login: false,
            poll_interval_active_sec: 120,
            poll_interval_idle_sec: 600,
            window_x: None,
            window_y: None,
            detailed_height: Some(640),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardPayload {
    pub providers: Vec<ProviderSnapshot>,
    pub settings: AppSettings,
    pub server_now: i64,
    pub refreshing: bool,
    pub syncing_claude: bool,
}
