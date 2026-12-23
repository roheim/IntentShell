use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{Word, WordPart};
use crate::shell::Shell;

pub fn expand_words(shell: &mut Shell, words: &[Word]) -> Vec<String> {
    let mut out = Vec::new();
    for w in words {
        let expanded = expand_word_with_glob(shell, w);
        out.extend(expanded);
    }
    out
}

pub fn expand_word_single(shell: &mut Shell, word: &Word) -> String {
    let (s, _quoted) = expand_word_parts(shell, &word.parts, true);
    s
}

pub fn expand_word_with_glob(shell: &mut Shell, word: &Word) -> Vec<String> {
    let (s, has_unquoted_glob) = expand_word_parts(shell, &word.parts, true);
    if !has_unquoted_glob {
        return vec![s];
    }
    let matches = expand_glob(&s);
    if matches.is_empty() {
        vec![s]
    } else {
        matches
    }
}

fn expand_word_parts(shell: &mut Shell, parts: &[WordPart], allow_tilde: bool) -> (String, bool) {
    let mut out = String::new();
    let mut has_unquoted_glob = false;

    for (idx, part) in parts.iter().enumerate() {
        match part {
            WordPart::Literal(s) => {
                let text = if allow_tilde && idx == 0 {
                    expand_tilde(s)
                } else {
                    s.clone()
                };
                if text.contains('*')
                    || text.contains('?')
                    || (text.contains('[') && text.contains(']'))
                {
                    has_unquoted_glob = true;
                }
                out.push_str(&text);
            }
            WordPart::SingleQuoted(s) => {
                out.push_str(s);
            }
            WordPart::DoubleQuoted(inner) => {
                let (s, _) = expand_word_parts(shell, inner, false);
                out.push_str(&s);
            }
            WordPart::Var(name) => {
                if let Some(val) = shell.get_var(name) {
                    out.push_str(&val);
                }
            }
            WordPart::VarDefault(name, default_val) => match shell.get_var(name) {
                Some(val) if !val.is_empty() => out.push_str(&val),
                _ => out.push_str(default_val),
            },
            WordPart::Arith(expr) => match crate::arith::eval(shell, expr) {
                Ok(n) => out.push_str(&n.to_string()),
                Err(e) => {
                    errln!("intentshell: arithmetic: {e}");
                    out.push('0');
                }
            },
            WordPart::CmdSubst(cmd) => {
                let captured = crate::exec::capture_command_output(shell, cmd);
                out.push_str(captured.trim_end_matches(&['\n', '\r'][..]));
            }
        }
    }

    (out, has_unquoted_glob)
}

pub fn expand_tilde(s: &str) -> String {
    if s == "~" {
        if let Some(home) = crate::sys::home_dir() {
            return home.to_string_lossy().to_string();
        }
    } else if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = crate::sys::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    s.to_string()
}

pub fn expand_glob(pattern: &str) -> Vec<String> {
    if !(pattern.contains('*') || pattern.contains('?') || pattern.contains('[')) {
        return vec![];
    }
    let is_abs = pattern.starts_with('/');
    let parts: Vec<&str> = pattern.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return vec![];
    }

    let start_dir = if is_abs {
        crate::sys::root_dir()
    } else {
        PathBuf::from(".")
    };

    let mut current = vec![start_dir];
    for (idx, seg) in parts.iter().enumerate() {
        let mut next = Vec::new();
        let is_last = idx + 1 == parts.len();

        if *seg == "**" {
            // Recursive match
            for base in &current {
                next.push(base.clone());
                collect_recursive(base, &mut next, 0);
            }
            current = next;
            continue;
        }

        let seg_is_glob = seg.contains('*') || seg.contains('?') || seg.contains('[');
        for base in &current {
            if !seg_is_glob {
                let cand = base.join(seg);
                if cand.exists() || cand.symlink_metadata().is_ok() {
                    next.push(cand);
                }
            } else if let Ok(entries) = fs::read_dir(base) {
                let show_hidden = seg.starts_with('.');
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    if fname.starts_with('.') && !show_hidden {
                        continue;
                    }
                    if glob_match(seg, &fname) {
                        let p = entry.path();
                        if is_last || p.is_dir() {
                            next.push(p);
                        }
                    }
                }
            }
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }

    let mut results: Vec<String> = current
        .into_iter()
        .map(|p| format_glob_path(&p, is_abs))
        .collect();
    results.sort();
    results
}

fn collect_recursive(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" || name.starts_with('.') {
                continue;
            }
            let p = entry.path();
            if p.is_dir() {
                out.push(p.clone());
                collect_recursive(&p, out, depth + 1);
            }
        }
    }
}

fn format_glob_path(p: &Path, is_abs: bool) -> String {
    let s = p.to_string_lossy().to_string();
    if is_abs {
        s
    } else {
        s.strip_prefix("./").unwrap_or(&s).to_string()
    }
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_chars(&p, &t)
}

fn glob_match_chars(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && p[pi] == '?' {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == '[' {
            if let Some((matched, next_pi)) = match_char_class(&p[pi..], t[ti]) {
                if matched {
                    pi += next_pi;
                    ti += 1;
                    continue;
                }
            }
            if let Some(sp) = star_pi {
                pi = sp + 1;
                star_ti += 1;
                ti = star_ti;
            } else {
                return false;
            }
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_char_class(p: &[char], ch: char) -> Option<(bool, usize)> {
    // p[0] == '['
    let mut i = 1;
    let negate = if i < p.len() && (p[i] == '!' || p[i] == '^') {
        i += 1;
        true
    } else {
        false
    };
    let mut matched = false;
    let mut first = true;
    while i < p.len() {
        if p[i] == ']' && !first {
            return Some((if negate { !matched } else { matched }, i + 1));
        }
        first = false;
        if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
            if ch >= p[i] && ch <= p[i + 2] {
                matched = true;
            }
            i += 3;
        } else {
            if ch == p[i] {
                matched = true;
            }
            i += 1;
        }
    }
    None
}
