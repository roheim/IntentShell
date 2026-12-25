use crate::ansi::{
    color_enabled, BOLD, BRIGHT_BLUE, BRIGHT_CYAN, BRIGHT_GREEN, BRIGHT_MAGENTA, BRIGHT_RED, CYAN,
    GRAY, GREEN, MAGENTA, RESET, YELLOW,
};
use crate::builtins::is_builtin;
use crate::intent::looks_like_natural_language;
use crate::shell::Shell;

/// Highlight `line` with ANSI colors, translated to the active theme.
pub fn highlight_line(line: &str) -> String {
    crate::theme::apply(&highlight_standard(line))
}

fn highlight_standard(line: &str) -> String {
    if !color_enabled() || line.is_empty() {
        return line.to_string();
    }
    let trimmed = line.trim_start();
    if trimmed.starts_with('?')
        && (trimmed.len() == 1
            || trimmed
                .as_bytes()
                .get(1)
                .is_some_and(|b| b.is_ascii_whitespace()))
    {
        let leading = &line[..line.len() - trimmed.len()];
        return format!(
            "{leading}{BOLD}{BRIGHT_MAGENTA}?{RESET}{MAGENTA}{}{RESET}",
            &trimmed[1..]
        );
    }

    let mut out = String::with_capacity(line.len() * 2);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut expect_cmd = true;
    let mut first_cmd_word = String::new();
    let mut is_first_stage = true;

    while i < chars.len() {
        let c = chars[i];

        // Comment
        if c == '#' && (i == 0 || chars[i - 1].is_whitespace()) {
            let rest: String = chars[i..].iter().collect();
            out.push_str(&format!("{GRAY}{rest}{RESET}"));
            break;
        }

        // Whitespace
        if c.is_whitespace() {
            out.push(c);
            i += 1;
            continue;
        }

        // Operators
        if matches!(c, '|' | ';' | '&' | '>' | '<') {
            let start = i;
            i += 1;
            if i < chars.len() && chars[i] == c {
                i += 1;
            }
            if (c == '>' || c == '<') && i < chars.len() && chars[i] == '&' {
                i += 1;
            }
            let op: String = chars[start..i].iter().collect();
            out.push_str(&format!("{BOLD}{YELLOW}{op}{RESET}"));
            if matches!(c, '|' | ';' | '&') {
                expect_cmd = true;
                is_first_stage = false;
            }
            continue;
        }

        // Single-quoted string
        if c == '\'' {
            let start = i;
            i += 1;
            // In `$'...'` a backslash quotes the closing quote too.
            let ansi = start > 0 && chars[start - 1] == '$';
            while i < chars.len() && chars[i] != '\'' {
                i += if ansi && chars[i] == '\\' { 2 } else { 1 };
            }
            i = i.min(chars.len());
            if i < chars.len() {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push_str(&format!("{YELLOW}{s}{RESET}"));
            expect_cmd = false;
            continue;
        }

        // Double-quoted string
        if c == '"' {
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                if chars[i] == '"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push_str(&format!("{YELLOW}{s}{RESET}"));
            expect_cmd = false;
            continue;
        }

        // Variable
        if c == '$' {
            let start = i;
            i += 1;
            if i < chars.len() && chars[i] == '{' {
                while i < chars.len() && chars[i] != '}' {
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
            } else {
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '?' | '$' | '@'))
                {
                    i += 1;
                }
            }
            let v: String = chars[start..i].iter().collect();
            out.push_str(&format!("{CYAN}{v}{RESET}"));
            expect_cmd = false;
            continue;
        }

        // Regular word
        let start = i;
        while i < chars.len()
            && !chars[i].is_whitespace()
            && !matches!(chars[i], '|' | ';' | '&' | '>' | '<' | '\'' | '"')
        {
            i += 1;
        }
        let word: String = chars[start..i].iter().collect();

        if expect_cmd {
            if is_first_stage {
                first_cmd_word = word.clone();
            }
            if matches!(
                word.as_str(),
                "if" | "then"
                    | "elif"
                    | "else"
                    | "for"
                    | "select"
                    | "function"
                    | "coproc"
                    | "in"
                    | "while"
                    | "until"
                    | "time"
                    | "do"
                    | "end"
                    | "fi"
                    | "done"
                    | "fn"
                    | "return"
                    | "break"
                    | "continue"
                    | "match"
                    | "case"
                    | "esac"
                    | "[["
                    | "]]"
                    | "try"
                    | "catch"
                    | "{"
                    | "}"
            ) {
                out.push_str(&format!("{BOLD}{MAGENTA}{word}{RESET}"));
            } else if matches!(
                word.as_str(),
                "sudo" | "rm" | "dd" | "mkfs" | "shutdown" | "reboot"
            ) {
                out.push_str(&format!("{BOLD}{BRIGHT_RED}{word}{RESET}"));
            } else if is_builtin(&word) {
                out.push_str(&format!("{BOLD}{BRIGHT_GREEN}{word}{RESET}"));
            } else if word.contains('=') && !word.starts_with('-') {
                out.push_str(&format!("{CYAN}{word}{RESET}"));
                continue;
            } else if Shell::find_executable(&word).is_some() {
                out.push_str(&format!("{BRIGHT_CYAN}{word}{RESET}"));
            } else if is_first_stage && looks_like_natural_language(trimmed) {
                // Entire line looks like natural language intent!
                return format!("{MAGENTA}{line}{RESET}");
            } else {
                out.push_str(&format!("{BRIGHT_RED}{word}{RESET}"));
            }
            expect_cmd = false;
        } else if word.starts_with('-') {
            if first_cmd_word == "rm"
                && (word.contains('r') || word.contains('R'))
                && word.contains('f')
            {
                out.push_str(&format!("{BOLD}{BRIGHT_RED}{word}{RESET}"));
            } else {
                out.push_str(&format!("{BRIGHT_BLUE}{word}{RESET}"));
            }
        } else if word.starts_with('/') || word.starts_with("./") || word.starts_with("~/") {
            out.push_str(&format!("{GREEN}{word}{RESET}"));
        } else {
            out.push_str(&word);
        }
    }

    out
}
