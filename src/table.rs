use std::collections::HashMap;

use crate::ansi::{display_width, paint, BOLD, CYAN, DIM, GRAY};

pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Exact values behind rounded cells (a size in bytes, an age in
    /// seconds), by row and column. `where` and `sort-by` prefer them.
    pub exact: HashMap<(usize, usize), f64>,
    /// The JSON objects the rows were read from, if they came from JSON.
    pub origin: Vec<serde_json::Value>,
    /// Longer lines in a cell are cut in the table (not in JSON).
    pub max_width: usize,
}

impl Table {
    pub fn new(headers: Vec<impl Into<String>>) -> Self {
        Self {
            headers: headers.into_iter().map(|h| h.into()).collect(),
            rows: Vec::new(),
            exact: HashMap::new(),
            origin: Vec::new(),
            max_width: 64,
        }
    }

    pub fn add_row(&mut self, row: Vec<impl Into<String>>) {
        self.rows.push(row.into_iter().map(|c| c.into()).collect());
    }

    /// Attach the exact value behind a cell of the last row.
    pub fn set_exact(&mut self, col: usize, value: f64) {
        if let Some(row) = self.rows.len().checked_sub(1) {
            self.exact.insert((row, col), value);
        }
    }

    /// Print as a table or as JSON. A following `where` or `sort-by` gets the
    /// table itself.
    pub fn emit(self, json: bool) {
        crate::ioctx::write_table(self, json);
    }

    pub fn to_text(&self, json: bool) -> String {
        if json {
            serde_json::to_string_pretty(&self.to_json()).unwrap_or_default() + "\n"
        } else {
            self.render()
        }
    }

    pub fn render(&self) -> String {
        if self.headers.is_empty() {
            return String::new();
        }
        let cols = self.headers.len();
        let mut widths: Vec<usize> = self.headers.iter().map(|h| display_width(h)).collect();
        for row in &self.rows {
            for (i, cell) in row.iter().enumerate().take(cols) {
                for line in cell.lines() {
                    widths[i] = widths[i].max(display_width(line));
                }
            }
        }
        // Cap individual column widths to prevent extreme terminal wrapping
        for w in &mut widths {
            *w = (*w).min(self.max_width);
        }

        let mut out = String::new();
        // Top border
        out.push_str(&paint("╭", GRAY));
        for (i, w) in widths.iter().enumerate() {
            out.push_str(&paint(&"─".repeat(*w + 2), GRAY));
            if i + 1 < cols {
                out.push_str(&paint("┬", GRAY));
            }
        }
        out.push_str(&paint("╮\n", GRAY));

        // Header row
        out.push_str(&paint("│", GRAY));
        for (i, h) in self.headers.iter().enumerate() {
            let pad = widths[i].saturating_sub(display_width(h));
            out.push(' ');
            out.push_str(&paint(h, &format!("{BOLD}{CYAN}")));
            out.push_str(&" ".repeat(pad + 1));
            out.push_str(&paint("│", GRAY));
        }
        out.push('\n');

        // Header separator
        out.push_str(&paint("├", GRAY));
        for (i, w) in widths.iter().enumerate() {
            out.push_str(&paint(&"─".repeat(*w + 2), GRAY));
            if i + 1 < cols {
                out.push_str(&paint("┼", GRAY));
            }
        }
        out.push_str(&paint("┤\n", GRAY));

        // Rows. A cell with several lines makes the row as high as it needs.
        for row in &self.rows {
            let height = row.iter().take(cols).map(|c| c.lines().count()).max();
            for n in 0..height.unwrap_or(1).max(1) {
                out.push_str(&paint("│", GRAY));
                for (i, w) in widths.iter().enumerate() {
                    let cell = row.get(i).and_then(|s| s.lines().nth(n)).unwrap_or("");
                    let cw = display_width(cell);
                    out.push(' ');
                    if cw <= *w {
                        out.push_str(cell);
                        out.push_str(&" ".repeat(*w - cw));
                    } else {
                        let truncated: String = crate::ansi::strip_ansi(cell)
                            .chars()
                            .take(w.saturating_sub(1))
                            .collect();
                        out.push_str(&truncated);
                        out.push('…');
                    }
                    out.push(' ');
                    out.push_str(&paint("│", GRAY));
                }
                out.push('\n');
            }
        }

        // Bottom border
        out.push_str(&paint("╰", GRAY));
        for (i, w) in widths.iter().enumerate() {
            out.push_str(&paint(&"─".repeat(*w + 2), GRAY));
            if i + 1 < cols {
                out.push_str(&paint("┴", GRAY));
            }
        }
        out.push_str(&paint("╯", GRAY));
        out.push('\n');
        if self.rows.is_empty() {
            out.push_str(&paint("  (empty)\n", DIM));
        }
        out
    }

    pub fn to_json(&self) -> serde_json::Value {
        if !self.origin.is_empty() {
            return serde_json::Value::Array(self.origin.clone());
        }
        let arr: Vec<serde_json::Value> = self
            .rows
            .iter()
            .map(|row| {
                let mut map = serde_json::Map::new();
                for (i, h) in self.headers.iter().enumerate() {
                    let val = row
                        .get(i)
                        .map(|s| crate::ansi::strip_ansi(s))
                        .unwrap_or_default();
                    map.insert(
                        h.to_lowercase().replace(' ', "_"),
                        serde_json::Value::String(val),
                    );
                }
                serde_json::Value::Object(map)
            })
            .collect();
        serde_json::Value::Array(arr)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    const TB: u64 = GB * 1024;
    if bytes >= TB {
        format!("{:.1} TB", bytes as f64 / TB as f64)
    } else if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// Seconds since `ts`, the exact value behind `format_relative_time`.
pub fn age_seconds(ts: u64) -> f64 {
    crate::history::now_unix().saturating_sub(ts) as f64
}

pub fn format_relative_time(ts: u64) -> String {
    let now = crate::history::now_unix();
    if ts == 0 {
        return "-".to_string();
    }
    let diff = now.saturating_sub(ts);
    if diff < 60 {
        format!("{diff}s ago")
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}
