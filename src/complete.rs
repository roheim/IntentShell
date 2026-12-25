use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;

use crate::builtins::all_builtins;
use crate::expand::expand_tilde;
use crate::shell::{is_executable, Shell};

pub struct CompletionResult {
    pub replacement: String,
    pub candidates: Vec<String>,
}

pub fn complete(shell: &Shell, line: &str, cursor: usize) -> CompletionResult {
    let before = &line[..cursor.min(line.len())];
    let word_start = before
        .rfind(|c: char| c.is_whitespace() || matches!(c, '|' | ';' | '&'))
        .map(|i| i + 1)
        .unwrap_or(0);
    let prefix = &before[word_start..];
    let tokens: Vec<&str> = before.split_whitespace().collect();

    let is_first_word =
        word_start == 0 || before[..word_start].trim_end().ends_with(['|', ';', '&']);

    let candidates: Vec<String> =
        if is_first_word && !prefix.contains('/') && !prefix.starts_with('.') {
            complete_command(shell, prefix)
        } else if !is_first_word && tokens.len() <= 2 && !prefix.contains('/') {
            let cmd = tokens.first().copied().unwrap_or("");
            let sub = complete_subcommand(cmd, prefix);
            if !sub.is_empty() {
                sub
            } else {
                complete_path(prefix)
            }
        } else {
            complete_path(prefix)
        };

    if candidates.is_empty() {
        return CompletionResult {
            replacement: line.to_string(),
            candidates: vec![],
        };
    }

    let chosen = if candidates.len() == 1 {
        candidates[0].clone()
    } else {
        common_prefix(&candidates)
    };

    let mut replacement = String::new();
    replacement.push_str(&line[..word_start]);
    replacement.push_str(&chosen);
    if candidates.len() == 1 && !chosen.ends_with('/') {
        replacement.push(' ');
    }
    replacement.push_str(&line[cursor.min(line.len())..]);

    CompletionResult {
        replacement,
        candidates,
    }
}

fn complete_command(shell: &Shell, prefix: &str) -> Vec<String> {
    let mut set = BTreeSet::new();

    for b in all_builtins() {
        if b.starts_with(prefix) {
            set.insert((*b).to_string());
        }
    }
    for a in shell.aliases.keys() {
        if a.starts_with(prefix) {
            set.insert(a.clone());
        }
    }
    for f in shell.functions.keys() {
        if f.starts_with(prefix) {
            set.insert(f.clone());
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            if let Ok(entries) = fs::read_dir(dir) {
                for e in entries.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with(prefix) && is_executable(&e.path()) {
                        set.insert(name);
                    }
                }
            }
        }
    }

    // Also include local directories/files if few matches
    if set.len() < 3 {
        for p in complete_path(prefix) {
            set.insert(p);
        }
    }

    set.into_iter().take(60).collect()
}

fn complete_subcommand(cmd: &str, prefix: &str) -> Vec<String> {
    let options: &[&str] = match cmd {
        "git" => &[
            "add", "branch", "checkout", "clone", "commit", "diff", "fetch", "init", "log",
            "merge", "pull", "push", "rebase", "reset", "restore", "show", "stash", "status",
            "switch", "tag",
        ],
        "snap" => &[
            "save", "list", "restore", "drop", "prune", "on", "off", "status",
        ],
        "kernel" => &["info", "modules", "params", "get", "set", "log"],
        "ai" => &[
            "status", "setup", "test", "chat", "ask", "provider", "model", "auto",
        ],
        "tx" => &["show", "--json"],
        "history" => &["clear", "--json"],
        "theme" => &[
            "list",
            "show",
            "preview",
            "--json",
            "default",
            "dracula",
            "nord",
            "solarized-dark",
            "solarized-light",
            "gruvbox",
            "monokai",
            "tokyo-night",
            "catppuccin",
            "one-dark",
        ],
        "intentshell" => &["version", "status"],
        "cargo" => &[
            "add", "bench", "build", "check", "clean", "clippy", "doc", "fmt", "init", "install",
            "new", "run", "test", "update",
        ],
        "docker" => &[
            "build", "compose", "exec", "images", "inspect", "logs", "ps", "pull", "push", "rm",
            "rmi", "run", "start", "stop",
        ],
        "shopt" => {
            let names = crate::shopt::names().chain(["-s", "-u", "-p", "-q", "-o"]);
            return names
                .filter(|o| o.starts_with(prefix))
                .map(str::to_string)
                .collect();
        }
        _ => return vec![],
    };

    options
        .iter()
        .filter(|o| o.starts_with(prefix))
        .map(|s| (*s).to_string())
        .collect()
}

fn complete_path(prefix: &str) -> Vec<String> {
    let expanded = expand_tilde(prefix);
    let (dir_prefix, display_dir, name_prefix) = if let Some(pos) = expanded.rfind('/') {
        let d = &expanded[..=pos];
        let dd = if prefix.starts_with("~/") {
            let ppos = prefix.rfind('/').unwrap_or(0);
            &prefix[..=ppos]
        } else {
            d
        };
        (
            d.to_string(),
            dd.to_string(),
            expanded[pos + 1..].to_string(),
        )
    } else {
        (".".to_string(), String::new(), expanded)
    };

    let show_hidden = name_prefix.starts_with('.');
    let mut results = Vec::new();
    if let Ok(entries) = fs::read_dir(Path::new(&dir_prefix)) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && !show_hidden {
                continue;
            }
            if !name.starts_with(&name_prefix) {
                continue;
            }
            let is_dir = e.path().is_dir();
            let mut full = format!("{display_dir}{name}");
            if is_dir {
                full.push('/');
            }
            results.push(full);
        }
    }
    results.sort();
    results.into_iter().take(60).collect()
}

fn common_prefix(items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut prefix: Vec<char> = items[0].chars().collect();
    for item in &items[1..] {
        let chars: Vec<char> = item.chars().collect();
        let mut len = 0;
        while len < prefix.len() && len < chars.len() && prefix[len] == chars[len] {
            len += 1;
        }
        prefix.truncate(len);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}
