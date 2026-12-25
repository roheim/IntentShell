//! Builtins that scripts and startup files for other shells use: `caller`,
//! `enable`, `fc` and `logout`.

use crate::shell::Shell;

/// Which functions and files are running, for `caller`, `FUNCNAME`,
/// `BASH_SOURCE` and `BASH_LINENO`. The innermost comes first in each list.
#[derive(Debug, Clone, Default)]
pub struct Calls {
    /// The function; `source` for a file, and `main` for the script itself.
    names: Vec<String>,
    /// The file each of them is in.
    files: Vec<String>,
    /// The line each of them was called from.
    lines: Vec<String>,
}

/// The file of a function that was not read from one.
const NO_FILE: &str = "environment";

impl Calls {
    /// Enter the function `name`, a sourced file or the script.
    pub fn enter(&mut self, name: &str, file: &str, line: usize) {
        self.names.insert(0, name.to_string());
        self.files.insert(0, file.to_string());
        self.lines.insert(0, line.to_string());
    }

    pub fn leave(&mut self) {
        for list in [&mut self.names, &mut self.files, &mut self.lines] {
            list.drain(..1.min(list.len()));
        }
    }

    /// The file that is being read, for a function defined in it.
    pub fn file(&self) -> &str {
        self.files.first().map_or(NO_FILE, String::as_str)
    }

    /// The list that the variable `name` stands for.
    pub fn list(&self, name: &str) -> Option<&[String]> {
        let in_function = |n: &&String| !matches!(n.as_str(), "source" | "main");
        let list = match name {
            "FUNCNAME" => &self.names,
            "BASH_SOURCE" => &self.files,
            "BASH_LINENO" => &self.lines,
            _ => return None,
        };
        if list.is_empty() || (name == "FUNCNAME" && !self.names.iter().any(|n| in_function(&n))) {
            return None;
        }
        Some(list)
    }
}

/// `caller [N]`: where the running function or file was called from, and with a
/// number also in which function, for the call that many further out.
pub fn caller(shell: &Shell, args: &[String]) -> i32 {
    let calls = &shell.calls;
    let depth = match args {
        [] => 0,
        [n] => match n.parse::<usize>() {
            Ok(n) => n,
            Err(_) => {
                errln!("intentshell: caller: {n}: not a number");
                errln!("usage: caller [N]");
                return 2;
            }
        },
        _ => {
            errln!("usage: caller [N]");
            return 2;
        }
    };
    // The script itself was not called from anywhere.
    if calls.names.get(depth).map_or(true, |name| name == "main") {
        return 1;
    }
    let line = &calls.lines[depth];
    let file = calls.files.get(depth + 1).map_or("NULL", String::as_str);
    match (args.is_empty(), calls.names.get(depth + 1)) {
        (true, _) => outln!("{line} {file}"),
        (false, Some(name)) => outln!("{line} {name} {file}"),
        (false, None) => return 1,
    }
    0
}

/// `enable [-a] [-n] [-p] [NAME...]`: turn builtins on, or off with `-n`, so
/// that the program of that name runs. Without names, list them.
pub fn enable(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut all, mut off, mut print) = (false, false, false);
    let mut names = args;
    while let [option, rest @ ..] = names {
        let Some(letters) = option.strip_prefix('-').filter(|l| !l.is_empty()) else {
            break;
        };
        names = rest;
        for letter in letters.chars() {
            match letter {
                'a' => all = true,
                'n' => off = true,
                'p' => print = true,
                // Those that POSIX calls special.
                's' => {}
                'f' | 'd' => {
                    errln!("intentshell: enable: -{letter}: ish cannot load builtins from files");
                    errln!("  modules add commands: see `module`");
                    return 1;
                }
                _ => {
                    errln!("intentshell: enable: unknown option '-{letter}'");
                    errln!("usage: enable [-a] [-n] [-p] [NAME ...]");
                    return 2;
                }
            }
        }
    }
    if names.is_empty() || print {
        let mut known = crate::builtins::all_builtins().to_vec();
        known.sort_unstable();
        for name in known {
            let disabled = shell.disabled.contains(name);
            if all || disabled == off {
                outln!("enable {}{name}", if disabled { "-n " } else { "" });
            }
        }
        return 0;
    }
    let mut status = 0;
    for name in names {
        if !crate::builtins::is_builtin(name) {
            errln!("intentshell: enable: {name}: not a builtin");
            status = 1;
        } else if off {
            shell.disabled.insert(name.clone());
        } else {
            shell.disabled.remove(name);
        }
    }
    status
}

/// `logout [N]`: leave a login shell.
pub fn logout(shell: &mut Shell, args: &[String]) -> i32 {
    if !shell.login {
        errln!("intentshell: logout: this is no login shell: use `exit`");
        return 1;
    }
    let code = args.first().and_then(|n| n.parse().ok());
    let code = code.unwrap_or(shell.last_status);
    shell.should_exit = Some(code);
    code
}

/// `fc`: list commands of the history, or run some again after an editor or a
/// replacement changed them.
pub fn fc(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut list, mut bare, mut reverse, mut again) = (false, false, false, false);
    let mut editor = None;
    let mut rest = args.iter();
    let mut words: Vec<&String> = Vec::new();
    while let Some(arg) = rest.next() {
        let letters = arg.strip_prefix('-').unwrap_or_default();
        // `-5` is a place in the history.
        if letters.is_empty() || letters.parse::<u32>().is_ok() || !words.is_empty() {
            words.push(arg);
            continue;
        }
        if letters == "-" {
            words.extend(rest.by_ref());
            break;
        }
        for (i, letter) in letters.char_indices() {
            match letter {
                'l' => list = true,
                'n' => bare = true,
                'r' => reverse = true,
                's' => again = true,
                'e' => {
                    let glued = &letters[i + 1..];
                    editor = match glued {
                        "" => rest.next().cloned(),
                        glued => Some(glued.to_string()),
                    };
                    if editor.is_none() {
                        errln!("intentshell: fc: -e needs an editor");
                        return 2;
                    }
                    break;
                }
                _ => {
                    errln!("intentshell: fc: unknown option '-{letter}'");
                    errln!("usage: fc [-l [-n] [-r]] [-e EDITOR] [FIRST [LAST]]");
                    errln!("       fc -s [OLD=NEW] [COMMAND]");
                    return 2;
                }
            }
        }
    }
    let commands: Vec<String> = shell
        .history
        .entries
        .iter()
        .map(|e| e.command.clone())
        .collect();
    let last = commands.len();
    if last == 0 {
        if list {
            return 0;
        }
        errln!("intentshell: fc: the history is empty");
        return 1;
    }
    // `-e -` is an old way to write `-s`.
    if again || editor.as_deref() == Some("-") {
        let (changes, names): (Vec<&String>, Vec<&String>) =
            words.into_iter().partition(|w| w.contains('='));
        let at = match names.first() {
            Some(word) => place(&commands, word),
            None => Some(last - 1),
        };
        let Some(at) = at else {
            errln!("intentshell: fc: no command found");
            return 1;
        };
        let mut text = commands[at].clone();
        for (old, new) in changes.iter().filter_map(|c| c.split_once('=')) {
            if !old.is_empty() {
                text = text.replace(old, new);
            }
        }
        return run_again(shell, &text);
    }
    let from = match words.first() {
        Some(word) => place(&commands, word),
        None if list => Some(last.saturating_sub(16)),
        None => Some(last - 1),
    };
    let to = match (words.get(1), from) {
        (Some(word), _) => place(&commands, word),
        (None, _) if list => Some(last - 1),
        (None, from) => from,
    };
    let (Some(from), Some(to)) = (from, to) else {
        errln!("intentshell: fc: no command found");
        return 1;
    };
    // Given the other way around, they come the other way around.
    reverse ^= from > to;
    let mut chosen: Vec<usize> = (from.min(to)..=from.max(to)).collect();
    if reverse {
        chosen.reverse();
    }
    if list {
        for at in chosen {
            let number = if bare {
                String::new()
            } else {
                (at + 1).to_string()
            };
            outln!("{number}\t {}", commands[at].replace('\n', "\n\t "));
        }
        return 0;
    }
    let text: String = chosen
        .iter()
        .map(|at| commands[*at].clone() + "\n")
        .collect();
    match edit(shell, &text, editor) {
        Ok(text) if text.trim().is_empty() => 0,
        Ok(text) => run_again(shell, text.trim_end()),
        Err(message) => {
            errln!("intentshell: fc: {message}");
            1
        }
    }
}

/// The place in the history that `word` names: a number, a negative number
/// from the end, or how the command starts.
fn place(commands: &[String], word: &str) -> Option<usize> {
    let last = commands.len();
    match word.parse::<i64>() {
        Ok(0) => Some(last - 1),
        Ok(n) if n < 0 => Some(last.saturating_sub(n.unsigned_abs() as usize)),
        Ok(n) => Some((n as usize).min(last) - 1),
        Err(_) => commands.iter().rposition(|c| c.starts_with(word)),
    }
}

/// Show `text` and run it. The history gets it instead of the `fc` command.
fn run_again(shell: &mut Shell, text: &str) -> i32 {
    errln!("{text}");
    shell.history_text = Some(text.to_string());
    crate::exec::eval_script(shell, text)
}

/// Let the user change `text` in an editor.
pub(crate) fn edit(
    shell: &mut Shell,
    text: &str,
    editor: Option<String>,
) -> Result<String, String> {
    let set = |name: &str| shell.get_var(name).filter(|v| !v.trim().is_empty());
    let standard = if cfg!(windows) { "notepad" } else { "vi" };
    let editor = editor
        .or_else(|| set("FCEDIT"))
        .or_else(|| set("EDITOR"))
        .unwrap_or_else(|| standard.to_string());
    let file = crate::copy::temporary("fc");
    crate::copy::write_private(&file, text.as_bytes()).map_err(|e| e.to_string())?;
    let name = file.display().to_string().replace('\'', "'\\''");
    let status = crate::exec::eval_script(shell, &format!("{editor} '{name}'"));
    let changed = std::fs::read_to_string(&file).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&file);
    if status != 0 {
        return Err(format!("{editor} ended with status {status}"));
    }
    changed
}
