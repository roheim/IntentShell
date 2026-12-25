use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub timestamp: u64,
    pub command: String,
    pub cwd: String,
    pub exit_code: i32,
}

#[derive(Debug, Clone)]
pub struct History {
    pub entries: Vec<HistoryEntry>,
    pub path: PathBuf,
    max_entries: usize,
}

impl History {
    pub fn load(path: PathBuf) -> Self {
        let mut entries = Vec::new();
        if let Ok(content) = fs::read_to_string(&path) {
            for line in content.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(entry) = serde_json::from_str::<HistoryEntry>(line) {
                    entries.push(entry);
                } else {
                    entries.push(HistoryEntry {
                        timestamp: 0,
                        command: line.to_string(),
                        cwd: String::new(),
                        exit_code: 0,
                    });
                }
            }
        }
        Self {
            entries,
            path,
            max_entries: 5000,
        }
    }

    pub fn push(&mut self, command: &str, cwd: &str, exit_code: i32) {
        let cmd = command.trim();
        if cmd.is_empty() {
            return;
        }
        // Deduplicate consecutive identical commands
        if self.entries.last().map(|e| e.command.as_str()) == Some(cmd) {
            if let Some(last) = self.entries.last_mut() {
                last.exit_code = exit_code;
                last.timestamp = now_unix();
            }
            return;
        }
        let entry = HistoryEntry {
            timestamp: now_unix(),
            command: cmd.to_string(),
            cwd: cwd.to_string(),
            exit_code,
        };
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            if let Ok(json) = serde_json::to_string(&entry) {
                let _ = writeln!(f, "{json}");
            }
        }
        self.entries.push(entry);
        if self.entries.len() > self.max_entries {
            let drain = self.entries.len() - self.max_entries;
            self.entries.drain(0..drain);
        }
    }

    /// The commands, with the last one last.
    pub fn commands(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.entries.iter().map(|e| e.command.as_str())
    }

    pub fn suggest(&self, prefix: &str) -> Option<&str> {
        if prefix.is_empty() {
            return None;
        }
        for entry in self.entries.iter().rev() {
            if entry.command.starts_with(prefix) && entry.command != prefix {
                return Some(&entry.command);
            }
        }
        None
    }

    pub fn search_fuzzy(&self, query: &str) -> Vec<&HistoryEntry> {
        let q = query.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut scored: Vec<(i64, usize, &HistoryEntry)> = Vec::new();
        for (idx, entry) in self.entries.iter().enumerate().rev() {
            if !seen.insert(entry.command.as_str()) {
                continue;
            }
            if q.is_empty() {
                scored.push((0, idx, entry));
                continue;
            }
            let lower = entry.command.to_lowercase();
            if let Some(score) = fuzzy_score(&lower, &q) {
                scored.push((score, idx, entry));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        scored.into_iter().map(|(_, _, e)| e).collect()
    }

    pub fn prefix_matches(&self, prefix: &str) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for entry in self.entries.iter().rev() {
            if (prefix.is_empty() || entry.command.starts_with(prefix))
                && seen.insert(entry.command.clone())
            {
                out.push(entry.command.clone());
            }
        }
        out
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        let _ = fs::write(&self.path, "");
    }
}

pub fn fuzzy_score(haystack: &str, needle: &str) -> Option<i64> {
    if haystack == needle {
        return Some(10_000);
    }
    if haystack.starts_with(needle) {
        return Some(5_000 - haystack.len() as i64);
    }
    if let Some(pos) = haystack.find(needle) {
        return Some(2_000 - pos as i64 * 2 - haystack.len() as i64);
    }
    // Subsequence match
    let mut h_chars = haystack.char_indices();
    let mut last_idx = 0usize;
    let mut score = 500i64;
    for nc in needle.chars() {
        let mut found = false;
        for (hi, hc) in h_chars.by_ref() {
            if hc == nc {
                let gap = hi.saturating_sub(last_idx);
                score -= gap as i64;
                if hi == 0
                    || matches!(
                        haystack.as_bytes().get(hi.saturating_sub(1)),
                        Some(b' ' | b'/' | b'-' | b'_')
                    )
                {
                    score += 10;
                }
                last_idx = hi + 1;
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
    }
    Some(score)
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn default_history_stats(history: &History) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for entry in &history.entries {
        if let Some(cmd) = entry.command.split_whitespace().next() {
            *map.entry(cmd.to_string()).or_insert(0) += 1;
        }
    }
    map
}
