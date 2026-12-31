use crate::models::AppSettings;
use std::fs;
use std::path::PathBuf;

pub fn app_data_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("llm-quota-widget");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("state.json")
}

pub fn claude_snapshot_path() -> PathBuf {
    app_data_dir().join("claude-snapshot.json")
}

pub fn claude_sessions_dir() -> PathBuf {
    let dir = app_data_dir().join("claude-sessions");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn history_path() -> PathBuf {
    app_data_dir().join("history.jsonl")
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return AppSettings::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_settings(settings: &AppSettings) {
    let path = settings_path();
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }
}
