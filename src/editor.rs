use std::io::{self, Read, Write};

use crate::ansi::{
    display_width, paint, BOLD, BRIGHT_CYAN, BRIGHT_MAGENTA, CYAN, DIM, GRAY, GREEN, YELLOW,
};
use crate::complete::complete;
use crate::explain::explain_command;
use crate::highlight::highlight_line;
use crate::intent::looks_like_natural_language;
use crate::shell::Shell;
use crate::sys::RawModeGuard;

pub enum ReadResult {
    Line(String),
    Eof,
    Interrupted,
}

/// What is being typed.
#[derive(Clone, Copy, PartialEq)]
enum Typing {
    Command,
    /// More of a command that goes on over several lines.
    Continuation,
    /// Text for `read -e`: no colors and no suggestions.
    Text,
}

pub fn read_line_interactive(shell: &Shell, prompt: &str, continuation: bool) -> ReadResult {
    let typing = match continuation {
        true => Typing::Continuation,
        false => Typing::Command,
    };
    edit(shell, prompt, typing, "")
}

/// Read a line of text with the keys of the prompt, starting with `initial`.
pub fn read_text(shell: &Shell, prompt: &str, initial: &str) -> ReadResult {
    edit(shell, prompt, Typing::Text, initial)
}

fn edit(shell: &Shell, prompt: &str, typing: Typing, initial: &str) -> ReadResult {
    let suggests = typing == Typing::Command;
    let _guard = match RawModeGuard::enter() {
        Ok(g) => g,
        Err(_) => {
            // Fallback to plain line read if terminal doesn't support termios
            print!("{prompt}");
            let _ = io::stdout().flush();
            let mut line = String::new();
            return match io::stdin().read_line(&mut line) {
                Ok(0) => ReadResult::Eof,
                Ok(_) => ReadResult::Line(line.trim_end_matches(&['\n', '\r'][..]).to_string()),
                Err(_) => ReadResult::Eof,
            };
        }
    };

    let mut buf: Vec<char> = initial.chars().collect();
    let mut cursor: usize = buf.len();
    let mut hist_matches: Vec<String> = Vec::new();
    let mut hist_idx: Option<usize> = None;
    let mut saved_buf: Vec<char> = Vec::new();

    let render = |buf: &[char], cursor: usize, prompt_str: &str| {
        let line: String = buf.iter().collect();
        let active_prompt = if suggests && looks_like_natural_language(&line) {
            prompt_str.replace("❯", &paint("✦", &format!("{BOLD}{BRIGHT_MAGENTA}")))
        } else {
            prompt_str.to_string()
        };
        let highlighted = match typing {
            Typing::Text => line.clone(),
            _ => highlight_line(&line),
        };
        let ghost = if suggests && cursor == buf.len() && !line.is_empty() {
            shell
                .history
                .suggest(&line)
                .map(|s| paint(&s[line.len()..], DIM))
                .unwrap_or_default()
        } else {
            String::new()
        };

        let mut out = String::new();
        out.push_str("\r\x1b[2K");
        out.push_str(&active_prompt);
        out.push_str(&highlighted);
        out.push_str(&ghost);

        let prompt_w = display_width(&active_prompt);
        let target_col = prompt_w + cursor + 1;
        out.push_str(&format!("\r\x1b[{target_col}G"));

        let mut stdout = io::stdout();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
    };

    render(&buf, cursor, prompt);

    let mut stdin = io::stdin();
    let mut byte_buf = [0u8; 4];

    loop {
        let n = match stdin.read(&mut byte_buf[..1]) {
            Ok(0) => return ReadResult::Eof,
            Ok(n) => n,
            Err(_) => return ReadResult::Eof,
        };
        let _ = n;
        let b = byte_buf[0];

        match b {
            // Enter
            b'\r' | b'\n' => {
                let mut stdout = io::stdout();
                let _ = stdout.write_all(b"\r\n");
                let _ = stdout.flush();
                return ReadResult::Line(buf.iter().collect());
            }
            // Ctrl+C
            3 => {
                let mut stdout = io::stdout();
                let _ = stdout.write_all(b"^C\r\n");
                let _ = stdout.flush();
                return ReadResult::Interrupted;
            }
            // Ctrl+D
            4 => {
                if buf.is_empty() {
                    let mut stdout = io::stdout();
                    let _ = stdout.write_all(b"\r\n");
                    let _ = stdout.flush();
                    return ReadResult::Eof;
                }
                if cursor < buf.len() {
                    buf.remove(cursor);
                }
                render(&buf, cursor, prompt);
            }
            // Ctrl+A (start of line)
            1 => {
                cursor = 0;
                render(&buf, cursor, prompt);
            }
            // Ctrl+E (end of line)
            5 => {
                cursor = buf.len();
                render(&buf, cursor, prompt);
            }
            // Ctrl+B (left)
            2 => {
                cursor = cursor.saturating_sub(1);
                render(&buf, cursor, prompt);
            }
            // Ctrl+F (right or accept ghost)
            6 => {
                if cursor < buf.len() {
                    cursor += 1;
                } else {
                    let line: String = buf.iter().collect();
                    if let Some(s) = shell.history.suggest(&line) {
                        buf = s.chars().collect();
                        cursor = buf.len();
                    }
                }
                render(&buf, cursor, prompt);
            }
            // Ctrl+K (delete to end)
            11 => {
                buf.truncate(cursor);
                render(&buf, cursor, prompt);
            }
            // Ctrl+U (delete to start)
            21 => {
                buf.drain(0..cursor);
                cursor = 0;
                render(&buf, cursor, prompt);
            }
            // Ctrl+W (delete previous word)
            23 => {
                let orig = cursor;
                while cursor > 0 && buf[cursor - 1].is_whitespace() {
                    cursor -= 1;
                }
                while cursor > 0 && !buf[cursor - 1].is_whitespace() {
                    cursor -= 1;
                }
                buf.drain(cursor..orig);
                render(&buf, cursor, prompt);
            }
            // Ctrl+L (clear screen)
            12 => {
                let mut stdout = io::stdout();
                let _ = stdout.write_all(b"\x1b[2J\x1b[H");
                let _ = stdout.flush();
                render(&buf, cursor, prompt);
            }
            // Ctrl+X (explain current line without executing)
            24 => {
                let line: String = buf.iter().collect();
                if !line.trim().is_empty() {
                    let _ = io::stdout().write_all(b"\r\n");
                    let explanation = explain_command(&line).replace('\n', "\r\n");
                    print!("{explanation}\r\n");
                    let _ = io::stdout().flush();
                }
                render(&buf, cursor, prompt);
            }
            // Ctrl+R (fuzzy reverse history search)
            18 => {
                if let Some(selected) = fuzzy_history_picker(shell, &buf.iter().collect::<String>())
                {
                    buf = selected.chars().collect();
                    cursor = buf.len();
                }
                render(&buf, cursor, prompt);
            }
            // Backspace / DEL
            127 | 8 => {
                if cursor > 0 {
                    cursor -= 1;
                    buf.remove(cursor);
                    hist_idx = None;
                }
                render(&buf, cursor, prompt);
            }
            // Tab completion
            b'\t' => {
                let line: String = buf.iter().collect();
                let res = complete(shell, &line, cursor);
                if res.candidates.len() > 1 && res.replacement == line {
                    let mut stdout = io::stdout();
                    let _ = stdout.write_all(b"\r\n");
                    let display: Vec<String> = res
                        .candidates
                        .iter()
                        .take(24)
                        .map(|c| {
                            if c.ends_with('/') {
                                paint(c, BRIGHT_CYAN)
                            } else {
                                c.clone()
                            }
                        })
                        .collect();
                    let _ = stdout.write_all(display.join("  ").as_bytes());
                    if res.candidates.len() > 24 {
                        let _ = stdout.write_all(
                            paint(&format!("  …(+{} more)", res.candidates.len() - 24), DIM)
                                .as_bytes(),
                        );
                    }
                    let _ = stdout.write_all(b"\r\n");
                    let _ = stdout.flush();
                } else if res.replacement != line {
                    let delta = res.replacement.chars().count() as isize - buf.len() as isize;
                    buf = res.replacement.chars().collect();
                    cursor = ((cursor as isize + delta).max(0) as usize).min(buf.len());
                }
                render(&buf, cursor, prompt);
            }
            // Escape sequences
            27 => {
                let mut seq = [0u8; 2];
                if stdin.read(&mut seq[..1]).ok() != Some(1) {
                    continue;
                }
                if seq[0] == b'[' {
                    if stdin.read(&mut seq[1..2]).ok() != Some(1) {
                        continue;
                    }
                    match seq[1] {
                        // Up arrow (prefix-aware history)
                        b'A' => {
                            if hist_idx.is_none() {
                                saved_buf = buf.clone();
                                let prefix: String = buf.iter().collect();
                                hist_matches = shell.history.prefix_matches(&prefix);
                                if !hist_matches.is_empty() {
                                    hist_idx = Some(0);
                                    buf = hist_matches[0].chars().collect();
                                    cursor = buf.len();
                                }
                            } else if let Some(i) = hist_idx {
                                if i + 1 < hist_matches.len() {
                                    hist_idx = Some(i + 1);
                                    buf = hist_matches[i + 1].chars().collect();
                                    cursor = buf.len();
                                }
                            }
                            render(&buf, cursor, prompt);
                        }
                        // Down arrow
                        b'B' => {
                            if let Some(i) = hist_idx {
                                if i == 0 {
                                    hist_idx = None;
                                    buf = saved_buf.clone();
                                    cursor = buf.len();
                                } else {
                                    hist_idx = Some(i - 1);
                                    buf = hist_matches[i - 1].chars().collect();
                                    cursor = buf.len();
                                }
                            }
                            render(&buf, cursor, prompt);
                        }
                        // Right arrow (or accept ghost suggestion)
                        b'C' => {
                            if cursor < buf.len() {
                                cursor += 1;
                            } else {
                                let line: String = buf.iter().collect();
                                if let Some(s) = shell.history.suggest(&line) {
                                    buf = s.chars().collect();
                                    cursor = buf.len();
                                }
                            }
                            render(&buf, cursor, prompt);
                        }
                        // Left arrow
                        b'D' => {
                            cursor = cursor.saturating_sub(1);
                            render(&buf, cursor, prompt);
                        }
                        // Home
                        b'H' => {
                            cursor = 0;
                            render(&buf, cursor, prompt);
                        }
                        // End
                        b'F' => {
                            cursor = buf.len();
                            render(&buf, cursor, prompt);
                        }
                        // Extended CSI (e.g. Delete = \x1b[3~, Ctrl+Left/Right = \x1b[1;5D/C)
                        b'3' => {
                            let mut tilde = [0u8; 1];
                            let _ = stdin.read(&mut tilde);
                            if cursor < buf.len() {
                                buf.remove(cursor);
                            }
                            render(&buf, cursor, prompt);
                        }
                        b'1' => {
                            let mut rest = [0u8; 3];
                            let _ = stdin.read(&mut rest);
                            if rest[0] == b';' && rest[1] == b'5' {
                                if rest[2] == b'D' {
                                    move_word_left(&buf, &mut cursor);
                                } else if rest[2] == b'C' {
                                    move_word_right(&buf, &mut cursor);
                                }
                            }
                            render(&buf, cursor, prompt);
                        }
                        _ => {}
                    }
                } else if seq[0] == b'b' {
                    move_word_left(&buf, &mut cursor);
                    render(&buf, cursor, prompt);
                } else if seq[0] == b'f' {
                    move_word_right(&buf, &mut cursor);
                    render(&buf, cursor, prompt);
                } else if seq[0] == b'e' {
                    // Alt+E -> explain current line
                    let line: String = buf.iter().collect();
                    if !line.trim().is_empty() {
                        print!("\r\n{}\r\n", explain_command(&line).replace('\n', "\r\n"));
                        let _ = io::stdout().flush();
                    }
                    render(&buf, cursor, prompt);
                }
            }
            // Regular printable ASCII or UTF-8 lead byte
            _ if b >= 32 => {
                let width = utf8_char_len(b);
                let mut bytes = vec![b];
                if width > 1 {
                    let mut rest = vec![0u8; width - 1];
                    if stdin.read_exact(&mut rest).is_ok() {
                        bytes.extend(rest);
                    }
                }
                if let Ok(s) = String::from_utf8(bytes) {
                    for ch in s.chars() {
                        buf.insert(cursor, ch);
                        cursor += 1;
                    }
                    hist_idx = None;
                }
                render(&buf, cursor, prompt);
            }
            _ => {}
        }
    }
}

fn fuzzy_history_picker(shell: &Shell, initial: &str) -> Option<String> {
    let mut query = initial.to_string();
    let mut selected = 0usize;
    let mut stdin = io::stdin();
    let mut b = [0u8; 1];

    loop {
        let matches = shell.history.search_fuzzy(&query);
        let max_show = 6usize.min(matches.len());
        if selected >= max_show && max_show > 0 {
            selected = max_show - 1;
        }

        let mut out = String::new();
        out.push_str("\r\x1b[2K");
        out.push_str(&format!(
            "{} {}  {}",
            paint("⌕ history ›", &format!("{BOLD}{BRIGHT_CYAN}")),
            query,
            paint(
                &format!("({} matches — Enter select, Esc cancel)", matches.len()),
                DIM
            )
        ));
        for (idx, entry) in matches.iter().take(max_show).enumerate() {
            let marker = if idx == selected {
                paint("▸ ", &format!("{BOLD}{GREEN}"))
            } else {
                "  ".to_string()
            };
            let cmd_disp = if idx == selected {
                paint(&entry.command, BOLD)
            } else {
                paint(&entry.command, GRAY)
            };
            out.push_str(&format!("\r\n\x1b[2K  {marker}{cmd_disp}"));
        }
        // Move cursor back up to search line
        if max_show > 0 {
            out.push_str(&format!("\x1b[{max_show}A"));
        }
        let col = display_width("⌕ history › ") + query.chars().count() + 1;
        out.push_str(&format!("\r\x1b[{col}G"));
        let _ = io::stdout().write_all(out.as_bytes());
        let _ = io::stdout().flush();

        if stdin.read(&mut b).ok() != Some(1) {
            clear_picker_lines(max_show);
            return None;
        }
        match b[0] {
            b'\r' | b'\n' => {
                clear_picker_lines(max_show);
                return matches.get(selected).map(|e| e.command.clone());
            }
            3 | 7 => {
                clear_picker_lines(max_show);
                return None;
            }
            27 => {
                // Arrow or bare Esc
                clear_picker_lines(max_show);
                return None;
            }
            18 => {
                if selected + 1 < max_show {
                    selected += 1;
                } else {
                    selected = 0;
                }
            }
            127 | 8 => {
                query.pop();
                selected = 0;
            }
            ch if ch >= 32 => {
                query.push(ch as char);
                selected = 0;
            }
            _ => {}
        }
    }
}

fn clear_picker_lines(lines: usize) {
    let mut out = String::new();
    out.push_str("\r\x1b[2K");
    for _ in 0..lines {
        out.push_str("\r\n\x1b[2K");
    }
    if lines > 0 {
        out.push_str(&format!("\x1b[{lines}A"));
    }
    out.push('\r');
    let _ = io::stdout().write_all(out.as_bytes());
    let _ = io::stdout().flush();
}

fn move_word_left(buf: &[char], cursor: &mut usize) {
    while *cursor > 0 && buf[*cursor - 1].is_whitespace() {
        *cursor -= 1;
    }
    while *cursor > 0 && !buf[*cursor - 1].is_whitespace() {
        *cursor -= 1;
    }
}

fn move_word_right(buf: &[char], cursor: &mut usize) {
    while *cursor < buf.len() && !buf[*cursor].is_whitespace() {
        *cursor += 1;
    }
    while *cursor < buf.len() && buf[*cursor].is_whitespace() {
        *cursor += 1;
    }
}

fn utf8_char_len(lead: u8) -> usize {
    if lead & 0x80 == 0 {
        1
    } else if lead & 0xE0 == 0xC0 {
        2
    } else if lead & 0xF0 == 0xE0 {
        3
    } else if lead & 0xF8 == 0xF0 {
        4
    } else {
        1
    }
}

pub fn format_prompt(shell: &Shell) -> String {
    let cwd = shell.cwd_display();
    let branch = shell
        .git_branch()
        .map(|b| format!(" {}", paint(&format!("⎇ {b}"), YELLOW)))
        .unwrap_or_default();
    let extra = match shell.get_var("PROMPT_EXTRA") {
        Some(e) if !e.is_empty() => format!(" {}", paint(&e, DIM)),
        _ => String::new(),
    };
    let branch = format!("{branch}{extra}");
    let status_dot = if shell.last_status == 0 {
        paint("❯", &format!("{BOLD}{CYAN}"))
    } else {
        paint(
            &format!("{} ❯", shell.last_status),
            &format!("{BOLD}{}", crate::ansi::BRIGHT_RED),
        )
    };
    let snap_badge = if shell.config.auto_snapshot {
        paint("↺", DIM)
    } else {
        String::new()
    };
    if snap_badge.is_empty() {
        format!(
            "{} {}{} ",
            paint(&cwd, &format!("{BOLD}{}", CYAN)),
            branch,
            status_dot
        )
    } else {
        format!(
            "{} {}{} {} ",
            paint(&cwd, &format!("{BOLD}{}", CYAN)),
            branch,
            snap_badge,
            status_dot
        )
    }
}
