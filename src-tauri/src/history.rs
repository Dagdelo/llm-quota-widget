use crate::models::HistoryPoint;
use crate::state::history_path;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;

const RETENTION_SECS: i64 = 7 * 24 * 3600;
const MAX_LINES_BEFORE_PRUNE: usize = 3000;
const MAX_SPARKLINE_POINTS: usize = 48;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HistoryRecord {
    ts: i64,
    provider: String,
    used: f64,
    remaining: f64,
}

pub struct HistoryStore {
    entries: HashMap<String, Vec<HistoryPoint>>,
    line_count: usize,
}

impl HistoryStore {
    pub fn load() -> Self {
        let path = history_path();
        let mut entries: HashMap<String, Vec<HistoryPoint>> = HashMap::new();
        let mut line_count = 0usize;
        let now = chrono::Utc::now().timestamp();
        let cutoff = now - RETENTION_SECS;

        if let Ok(raw) = fs::read_to_string(&path) {
            for line in raw.lines() {
                line_count += 1;
                if let Ok(rec) = serde_json::from_str::<HistoryRecord>(line) {
                    if rec.ts >= cutoff {
                        entries.entry(rec.provider).or_default().push(HistoryPoint {
                            ts: rec.ts,
                            used_percent: rec.used,
                            remaining_percent: rec.remaining,
                        });
                    }
                }
            }
        }

        let mut store = Self {
            entries,
            line_count,
        };
        if store.line_count > MAX_LINES_BEFORE_PRUNE {
            store.compact(now);
        }
        store
    }

    pub fn record(&mut self, provider: &str, ts: i64, used: f64, remaining: f64) {
        let list = self.entries.entry(provider.to_string()).or_default();
        if let Some(last) = list.last() {
            if ts - last.ts < 60 && (last.used_percent - used).abs() < 0.5 {
                return;
            }
        }
        let point = HistoryPoint {
            ts,
            used_percent: (used * 10.0).round() / 10.0,
            remaining_percent: (remaining * 10.0).round() / 10.0,
        };
        list.push(point.clone());

        let rec = HistoryRecord {
            ts,
            provider: provider.to_string(),
            used: point.used_percent,
            remaining: point.remaining_percent,
        };
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(history_path())
        {
            if let Ok(line) = serde_json::to_string(&rec) {
                let _ = writeln!(f, "{line}");
                self.line_count += 1;
            }
        }

        if self.line_count > MAX_LINES_BEFORE_PRUNE {
            self.compact(ts);
        }
    }

    pub fn series(&self, provider: &str) -> Vec<HistoryPoint> {
        let Some(list) = self.entries.get(provider) else {
            return Vec::new();
        };
        let cutoff = chrono::Utc::now().timestamp() - 48 * 3600;
        let recent: Vec<&HistoryPoint> = list.iter().filter(|p| p.ts >= cutoff).collect();
        let slice = if recent.len() >= 2 {
            recent
        } else {
            list.iter().rev().take(MAX_SPARKLINE_POINTS).collect::<Vec<_>>().into_iter().rev().collect()
        };

        if slice.len() <= MAX_SPARKLINE_POINTS {
            return slice.into_iter().cloned().collect();
        }
        let step = slice.len() as f64 / MAX_SPARKLINE_POINTS as f64;
        let mut out = Vec::with_capacity(MAX_SPARKLINE_POINTS);
        for i in 0..MAX_SPARKLINE_POINTS {
            let idx = ((i as f64) * step).floor() as usize;
            out.push(slice[idx.min(slice.len() - 1)].clone());
        }
        if let Some(last) = slice.last() {
            if out.last().map(|p| p.ts) != Some(last.ts) {
                out.pop();
                out.push((*last).clone());
            }
        }
        out
    }

    fn compact(&mut self, now: i64) {
        let cutoff = now - RETENTION_SECS;
        let mut lines = Vec::new();
        for (provider, pts) in &mut self.entries {
            pts.retain(|p| p.ts >= cutoff);
            if pts.len() > 800 {
                let drain = pts.len() - 800;
                pts.drain(0..drain);
            }
            for p in pts.iter() {
                let rec = HistoryRecord {
                    ts: p.ts,
                    provider: provider.clone(),
                    used: p.used_percent,
                    remaining: p.remaining_percent,
                };
                if let Ok(line) = serde_json::to_string(&rec) {
                    lines.push(line);
                }
            }
        }
        let path = history_path();
        let tmp = path.with_extension("jsonl.tmp");
        if fs::write(&tmp, lines.join("\n") + if lines.is_empty() { "" } else { "\n" }).is_ok() {
            let _ = fs::rename(&tmp, &path);
            self.line_count = lines.len();
        }
    }
}
