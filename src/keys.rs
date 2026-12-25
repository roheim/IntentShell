//! What the keys of the line editor do, and `bind`, which changes it.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::shell::Shell;

macro_rules! actions {
    ($($action:ident $name:literal,)*) => {
        /// Something the line editor can do. The names are those of `readline`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Action { $($action,)* }

        const ACTIONS: &[(&str, Action)] = &[$(($name, Action::$action),)*];
    };
}

actions! {
    Abort "abort",
    AcceptLine "accept-line",
    AcceptSuggestion "accept-suggestion",
    BackwardChar "backward-char",
    BackwardDeleteChar "backward-delete-char",
    BackwardKillLine "backward-kill-line",
    BackwardKillWord "backward-kill-word",
    BackwardWord "backward-word",
    BeginningOfHistory "beginning-of-history",
    BeginningOfLine "beginning-of-line",
    CapitalizeWord "capitalize-word",
    ClearScreen "clear-screen",
    Complete "complete",
    DeleteChar "delete-char",
    DeleteHorizontalSpace "delete-horizontal-space",
    DowncaseWord "downcase-word",
    EditAndExecute "edit-and-execute-command",
    EmacsMode "emacs-editing-mode",
    EndOfFile "end-of-file",
    EndOfHistory "end-of-history",
    EndOfLine "end-of-line",
    ExplainLine "explain-line",
    ForwardChar "forward-char",
    ForwardWord "forward-word",
    SearchBackward "history-search-backward",
    SearchForward "history-search-forward",
    ExpandHistory "history-expand-line",
    InsertComment "insert-comment",
    KillLine "kill-line",
    KillWholeLine "kill-whole-line",
    KillWord "kill-word",
    MagicSpace "magic-space",
    NextHistory "next-history",
    PossibleCompletions "possible-completions",
    PreviousHistory "previous-history",
    QuotedInsert "quoted-insert",
    RedrawLine "redraw-current-line",
    ReverseSearch "reverse-search-history",
    RevertLine "revert-line",
    SelfInsert "self-insert",
    TabInsert "tab-insert",
    TransposeChars "transpose-chars",
    TransposeWords "transpose-words",
    Undo "undo",
    UnixLineDiscard "unix-line-discard",
    UnixWordRubout "unix-word-rubout",
    UpcaseWord "upcase-word",
    ViMode "vi-editing-mode",
    ViMovementMode "vi-movement-mode",
    Yank "yank",
    YankLastArg "yank-last-arg",
}

/// Other names for some of them.
const ALIASES: &[(&str, &str)] = &[
    ("insert-last-argument", "yank-last-arg"),
    ("shell-forward-word", "forward-word"),
    ("shell-backward-word", "backward-word"),
    ("shell-kill-word", "kill-word"),
    ("shell-backward-kill-word", "unix-word-rubout"),
    ("forward-search-history", "reverse-search-history"),
    (
        "history-substring-search-backward",
        "reverse-search-history",
    ),
    ("shell-expand-line", "history-expand-line"),
    ("undo-line", "undo"),
];

/// The names of the actions, in order.
pub fn names() -> impl Iterator<Item = &'static str> {
    ACTIONS.iter().map(|(name, _)| *name)
}

fn action(name: &str) -> Option<Action> {
    let alias = ALIASES.iter().find(|(from, _)| *from == name);
    let name = alias.map_or(name, |(_, to)| to);
    let found = ACTIONS.iter().find(|(n, _)| *n == name);
    found.map(|(_, action)| *action)
}

/// What a key does.
#[derive(Debug, Clone, PartialEq)]
pub enum Binding {
    Run(Action),
    /// Other keys, as if they were typed.
    Macro(Vec<u8>),
    /// `bind -x`: a command for the shell.
    Command(String),
}

/// `vi` has keys of their own for typing and for moving about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keymap {
    Emacs,
    ViInsert,
    ViCommand,
}

/// The keys that the user changed, and the settings of the editor.
#[derive(Debug, Clone, Default)]
pub struct Bindings {
    /// By key map. `None` means that the key does nothing any more.
    maps: Rc<[BTreeMap<Vec<u8>, Option<Binding>>; 3]>,
    /// `completion-ignore-case`
    pub ignore_case: bool,
    /// `show-all-if-ambiguous`
    pub show_all: bool,
    /// What was cut last, for `yank`.
    pub cut: Vec<char>,
}

use Action::*;

/// Keys that work in every key map.
const COMMON: &[(&[u8], Action)] = &[
    (b"\x03", Abort),
    (b"\x04", EndOfFile),
    (b"\n", AcceptLine),
    (b"\r", AcceptLine),
    (b"\x0c", ClearScreen),
    (b"\x0e", NextHistory),
    (b"\x10", PreviousHistory),
    (b"\x12", ReverseSearch),
    (b"\x18", ExplainLine),
    (b"\x1b[A", SearchBackward),
    (b"\x1b[B", SearchForward),
    (b"\x1b[C", ForwardChar),
    (b"\x1b[D", BackwardChar),
    (b"\x1b[H", BeginningOfLine),
    (b"\x1b[F", EndOfLine),
    (b"\x1bOA", SearchBackward),
    (b"\x1bOB", SearchForward),
    (b"\x1bOC", ForwardChar),
    (b"\x1bOD", BackwardChar),
    (b"\x1bOH", BeginningOfLine),
    (b"\x1bOF", EndOfLine),
    (b"\x1b[1~", BeginningOfLine),
    (b"\x1b[4~", EndOfLine),
    (b"\x1b[3~", DeleteChar),
    (b"\x1b[1;5C", ForwardWord),
    (b"\x1b[1;5D", BackwardWord),
];

/// Keys for typing.
const TYPING: &[(&[u8], Action)] = &[
    (b"\x01", BeginningOfLine),
    (b"\x02", BackwardChar),
    (b"\x05", EndOfLine),
    (b"\x06", ForwardChar),
    (b"\x08", BackwardDeleteChar),
    (b"\t", Complete),
    (b"\x0b", KillLine),
    (b"\x14", TransposeChars),
    (b"\x15", UnixLineDiscard),
    (b"\x16", QuotedInsert),
    (b"\x17", UnixWordRubout),
    (b"\x19", Yank),
    (b"\x1f", Undo),
    (b"\x7f", BackwardDeleteChar),
];

/// Keys with Alt, which `vi` has no room for: there Esc is a key by itself.
const WITH_ALT: &[(&[u8], Action)] = &[
    (b"\x1b\x7f", BackwardKillWord),
    (b"\x1b#", InsertComment),
    (b"\x1b.", YankLastArg),
    (b"\x1b<", BeginningOfHistory),
    (b"\x1b>", EndOfHistory),
    (b"\x1b?", PossibleCompletions),
    (b"\x1b\\", DeleteHorizontalSpace),
    (b"\x1b^", ExpandHistory),
    (b"\x1b_", YankLastArg),
    (b"\x1bb", BackwardWord),
    (b"\x1bc", CapitalizeWord),
    (b"\x1bd", KillWord),
    (b"\x1be", ExplainLine),
    (b"\x1bf", ForwardWord),
    (b"\x1bl", DowncaseWord),
    (b"\x1br", RevertLine),
    (b"\x1bt", TransposeWords),
    (b"\x1bu", UpcaseWord),
];

const VI_INSERT: &[(&[u8], Action)] = &[(b"\x1b", ViMovementMode)];

const VI_COMMAND: &[(&[u8], Action)] = &[(b"\x05", EmacsMode), (b"\t", Complete)];

/// The keys that `map` has at the start.
fn standard(map: Keymap) -> impl Iterator<Item = &'static (&'static [u8], Action)> {
    let more: [&'static [(&'static [u8], Action)]; 2] = match map {
        Keymap::Emacs => [TYPING, WITH_ALT],
        Keymap::ViInsert => [TYPING, VI_INSERT],
        Keymap::ViCommand => [VI_COMMAND, &[]],
    };
    COMMON.iter().chain(more[0]).chain(more[1])
}

impl Bindings {
    /// What the keys `typed` do in `map`.
    pub fn find(&self, map: Keymap, typed: &[u8]) -> Option<Binding> {
        let own = &self.maps[map as usize];
        // Enter and Ctrl+J cannot be told apart.
        let other = match typed {
            b"\r" => own.get(&b"\n"[..]),
            _ => None,
        };
        if let Some(own) = own.get(typed).or(other) {
            return own.clone();
        }
        let found = standard(map).find(|(keys, _)| *keys == typed);
        found.map(|(_, action)| Binding::Run(*action))
    }

    /// May more keys follow `typed`?
    pub fn goes_on(&self, map: Keymap, typed: &[u8]) -> bool {
        let longer = |keys: &[u8]| keys.len() > typed.len() && keys.starts_with(typed);
        let own = &self.maps[map as usize];
        own.iter().any(|(keys, b)| b.is_some() && longer(keys))
            || standard(map).any(|(keys, _)| longer(keys) && !own.contains_key(*keys))
    }

    fn set(&mut self, map: Keymap, keys: Vec<u8>, binding: Option<Binding>) {
        Rc::make_mut(&mut self.maps)[map as usize].insert(keys, binding);
    }

    /// Every key of `map` that does something, in order.
    fn all(&self, map: Keymap) -> BTreeMap<Vec<u8>, Binding> {
        let mut all: BTreeMap<Vec<u8>, Binding> = standard(map)
            .map(|(keys, action)| (keys.to_vec(), Binding::Run(*action)))
            .collect();
        for (keys, binding) in &self.maps[map as usize] {
            match binding {
                Some(binding) => all.insert(keys.clone(), binding.clone()),
                None => all.remove(keys),
            };
        }
        all
    }

    /// Commands that set the changed keys again.
    pub fn commands(&self) -> String {
        let mut out = String::new();
        let names = ["emacs", "vi-insert", "vi-command"];
        for (map, name) in self.maps.iter().zip(names) {
            for (keys, binding) in map {
                let keys = show(keys);
                let (option, text) = match binding {
                    Some(Binding::Run(a)) => ("", format!("\"{keys}\": {}", name_of(*a))),
                    Some(Binding::Macro(m)) => ("", format!("\"{keys}\": \"{}\"", show(m))),
                    Some(Binding::Command(c)) => ("-x ", format!("\"{keys}\": {c}")),
                    None => ("-r ", keys),
                };
                let text = text.replace('\'', "'\\''");
                out.push_str(&format!("bind -m {name} {option}'{text}'\n"));
            }
        }
        out
    }
}

fn name_of(action: Action) -> &'static str {
    let found = ACTIONS.iter().find(|(_, a)| *a == action);
    found.map_or("", |(name, _)| name)
}

/// Keys as `bind` writes them, such as `\C-a` and `\e[A`.
fn show(keys: &[u8]) -> String {
    let mut out = String::new();
    for c in String::from_utf8_lossy(keys).chars() {
        match c {
            '\u{1b}' => out.push_str("\\e"),
            '\u{7f}' => out.push_str("\\C-?"),
            '"' | '\\' => out.extend(['\\', c]),
            c if (c as u32) < 32 => {
                let letter = (c as u8 + 64) as char;
                out.push_str(&format!("\\C-{}", letter.to_ascii_lowercase()));
            }
            c => out.push(c),
        }
    }
    out
}

/// The keys that a text such as `\C-x\e[A` stands for.
fn read_keys(text: &str) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut chars = text.chars().peekable();
    let (mut control, mut meta) = (false, false);
    while let Some(c) = chars.next() {
        let mut plain = c.to_string().into_bytes();
        if c == '\\' {
            let number =
                |chars: &mut std::iter::Peekable<std::str::Chars>, first: u32, base, max| {
                    let mut value = first;
                    for _ in 0..max {
                        let Some(digit) = chars.peek().and_then(|c| c.to_digit(base)) else {
                            break;
                        };
                        value = value * base + digit;
                        chars.next();
                    }
                    value as u8
                };
            let next = chars.next().unwrap_or('\\');
            let prefix = chars.peek() == Some(&'-');
            plain = match next {
                'C' if prefix => {
                    chars.next();
                    control = true;
                    continue;
                }
                'M' if prefix => {
                    chars.next();
                    meta = true;
                    continue;
                }
                'a' => vec![7],
                'b' => vec![8],
                'd' => vec![127],
                'e' => vec![27],
                'f' => vec![12],
                'n' => vec![10],
                'r' => vec![13],
                't' => vec![9],
                'v' => vec![11],
                'x' => vec![number(&mut chars, 0, 16, 2)],
                '0'..='7' => {
                    let first = next.to_digit(8).unwrap_or(0);
                    vec![number(&mut chars, first, 8, 2)]
                }
                other => other.to_string().into_bytes(),
            };
        }
        if std::mem::take(&mut control) {
            plain = plain.iter().map(|b| control_of(*b)).collect();
        }
        if std::mem::take(&mut meta) {
            out.push(27);
        }
        out.extend(plain);
    }
    out
}

fn control_of(key: u8) -> u8 {
    match key {
        b'?' => 127,
        key => key.to_ascii_uppercase() & 0x1f,
    }
}

/// The key that a name such as `Control-u` or `Meta-Rubout` stands for.
fn read_key_name(name: &str) -> Option<Vec<u8>> {
    let mut rest = name;
    let (mut control, mut meta) = (false, false);
    while let Some((prefix, after)) = rest.split_once('-').filter(|(_, a)| !a.is_empty()) {
        match prefix.to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "c" => control = true,
            "meta" | "m" => meta = true,
            _ => return None,
        }
        rest = after;
    }
    let mut key = match rest.to_ascii_lowercase().as_str() {
        "rubout" | "del" => vec![127],
        "escape" | "esc" => vec![27],
        "lfd" | "newline" => vec![10],
        "ret" | "return" => vec![13],
        "space" | "spc" => vec![b' '],
        "tab" => vec![9],
        _ if rest.chars().count() == 1 => rest.as_bytes().to_vec(),
        _ => return None,
    };
    if control {
        key = key.iter().map(|b| control_of(*b)).collect();
    }
    if meta {
        key.insert(0, 27);
    }
    Some(key)
}

/// The keys in front of the colon of `"\C-a": action`, and what comes after.
fn split_binding(line: &str) -> Result<(Vec<u8>, &str), String> {
    let line = line.trim_start();
    let (keys, rest) = if let Some(quoted) = line.strip_prefix('"') {
        let end = closing(quoted, '"').ok_or(format!("{line}: a quote is missing"))?;
        (read_keys(&quoted[..end]), &quoted[end + 1..])
    } else {
        let end = line.rfind(':').filter(|_| !line.contains(' '));
        let end = end.or_else(|| line.find(": ")).or_else(|| line.find(':'));
        let end = end.ok_or(format!("{line}: a colon is missing"))?;
        let name = line[..end].trim();
        let keys = read_key_name(name).ok_or(format!("{name}: no such key"))?;
        (keys, &line[end..])
    };
    let rest = rest.trim_start().strip_prefix(':');
    let rest = rest.ok_or(format!("{line}: a colon is missing"))?;
    if keys.is_empty() {
        return Err(format!("{line}: which key?"));
    }
    Ok((keys, rest.trim()))
}

/// Where the text before the next `quote` that has no backslash ends.
fn closing(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return Some(i),
            _ => {}
        }
    }
    None
}

/// The settings that can be changed with `set NAME VALUE`.
fn settings(shell: &Shell) -> Vec<(&'static str, &'static str)> {
    let on = |yes: bool| if yes { "on" } else { "off" };
    vec![
        // The editor never rings.
        ("bell-style", "none"),
        ("completion-ignore-case", on(shell.bindings.ignore_case)),
        (
            "editing-mode",
            if shell.options.vi { "vi" } else { "emacs" },
        ),
        ("show-all-if-ambiguous", on(shell.bindings.show_all)),
    ]
}

/// One line of an `inputrc` file.
fn apply(shell: &mut Shell, map: Option<Keymap>, line: &str) -> Result<(), String> {
    let line = line.trim();
    let mut words = line.split_whitespace();
    if words.next() == Some("set") {
        let name = words.next().unwrap_or_default().to_ascii_lowercase();
        let value = words.next().unwrap_or_default().to_ascii_lowercase();
        let on = matches!(value.as_str(), "" | "on" | "1");
        match name.as_str() {
            "bell-style" => {}
            "completion-ignore-case" => shell.bindings.ignore_case = on,
            "show-all-if-ambiguous" => shell.bindings.show_all = on,
            "editing-mode" => shell.options.vi = value == "vi",
            _ => {
                return Err(format!(
                    "{name}: ish has no such setting (bind -v lists them)"
                ))
            }
        }
        return Ok(());
    }
    let (keys, target) = split_binding(line)?;
    let macro_quote = target.chars().next().filter(|c| matches!(c, '"' | '\''));
    let binding = if let Some(quote) = macro_quote {
        let body = &target[1..];
        let end = closing(body, quote).ok_or(format!("{line}: a quote is missing"))?;
        Binding::Macro(read_keys(&body[..end]))
    } else {
        let name = target.split_whitespace().next().unwrap_or_default();
        let found = action(&name.to_ascii_lowercase());
        Binding::Run(found.ok_or(format!("{name}: no such action (bind -l lists them)"))?)
    };
    let map = map.unwrap_or(current_map(shell));
    shell.bindings.set(map, keys, Some(binding));
    Ok(())
}

fn current_map(shell: &Shell) -> Keymap {
    match shell.options.vi {
        true => Keymap::ViInsert,
        false => Keymap::Emacs,
    }
}

/// `bind -f`: an `inputrc` file. What `ish` does not have in it is counted and
/// left out, because such files are written for other programs too.
fn read_file(
    shell: &mut Shell,
    map: Option<Keymap>,
    file: &str,
    depth: usize,
) -> Result<usize, String> {
    let text = std::fs::read_to_string(crate::expand::expand_tilde(file));
    let text = text.map_err(|e| format!("{file}: {e}"))?;
    let mut map = map;
    let mut skipped = 0;
    // For each `$if`: does its part count?
    let mut conditions: Vec<bool> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(directive) = line.strip_prefix('$') {
            let (word, rest) = directive.split_once(' ').unwrap_or((directive, ""));
            let rest = rest.trim();
            match word {
                "if" => conditions.push(match rest.split_once('=') {
                    Some(("mode", mode)) => (mode == "vi") == shell.options.vi,
                    Some(("term", term)) => shell
                        .get_var("TERM")
                        .is_some_and(|t| t == term || t.split('-').next() == Some(term)),
                    _ => matches!(rest.to_ascii_lowercase().as_str(), "bash" | "ish"),
                }),
                "else" => {
                    if let Some(last) = conditions.last_mut() {
                        *last = !*last;
                    }
                }
                "endif" => {
                    conditions.pop();
                }
                "include" if depth < 8 && conditions.iter().all(|c| *c) => {
                    skipped += read_file(shell, map, rest, depth + 1).unwrap_or(1);
                }
                _ => {}
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') || conditions.contains(&false) {
            continue;
        }
        if let Some(name) = line.strip_prefix("set keymap ") {
            map = keymap(name.trim()).map(|(map, _)| map);
        } else if apply(shell, map, line).is_err() {
            skipped += 1;
        }
    }
    Ok(skipped)
}

/// A key map by its name, and the key that all its keys start with.
fn keymap(name: &str) -> Option<(Keymap, &'static [u8])> {
    Some(match name {
        "emacs" | "emacs-standard" => (Keymap::Emacs, b""),
        "emacs-meta" => (Keymap::Emacs, b"\x1b"),
        "emacs-ctlx" => (Keymap::Emacs, b"\x18"),
        "vi" | "vi-move" | "vi-command" => (Keymap::ViCommand, b""),
        "vi-insert" => (Keymap::ViInsert, b""),
        _ => return None,
    })
}

const USAGE: &str = "usage: bind [-lpsvPSVX] [-m KEYMAP] [-f FILE] [-q NAME] [-u NAME] [-r KEYS]
            [-x KEYS:COMMAND] [KEYS:ACTION | KEYS:\"TEXT\" | 'set NAME VALUE']";

/// `bind`: show or change what the keys do.
pub fn bind(shell: &mut Shell, args: &[String]) -> i32 {
    let mut chosen = None;
    let mut prefix: &[u8] = b"";
    let mut shows: Vec<char> = Vec::new();
    // Changes, in the order they are written.
    let mut changes: Vec<(char, String)> = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let letters = arg.strip_prefix('-').unwrap_or_default();
        if letters.is_empty() {
            changes.push((' ', arg.clone()));
            continue;
        }
        if letters == "-" {
            changes.extend(rest.by_ref().map(|a| (' ', a.clone())));
            break;
        }
        for (i, letter) in letters.char_indices() {
            match letter {
                'l' | 'p' | 's' | 'v' | 'P' | 'S' | 'V' | 'X' => shows.push(letter),
                'm' | 'f' | 'q' | 'u' | 'r' | 'x' => {
                    let glued = &letters[i + 1..];
                    let value = match glued {
                        "" => rest.next().cloned(),
                        glued => Some(glued.to_string()),
                    };
                    let Some(value) = value else {
                        errln!("intentshell: bind: -{letter} needs a value");
                        return 2;
                    };
                    if letter != 'm' {
                        changes.push((letter, value));
                        break;
                    }
                    let Some((map, first)) = keymap(&value) else {
                        errln!("intentshell: bind: {value}: no such key map");
                        errln!("  there are emacs, vi-insert and vi-command");
                        return 1;
                    };
                    (chosen, prefix) = (Some(map), first);
                    break;
                }
                _ => {
                    errln!("intentshell: bind: unknown option '-{letter}'");
                    errln!("{USAGE}");
                    return 2;
                }
            }
        }
    }
    if args.is_empty() {
        errln!("{USAGE}");
        return 2;
    }
    let map = chosen.unwrap_or(current_map(shell));
    let mut status = 0;
    for (letter, value) in changes {
        let result = match letter {
            ' ' if prefix.is_empty() => apply(shell, chosen, &value),
            ' ' | 'x' => split_binding(&value).and_then(|(keys, target)| {
                let keys = [prefix, &keys].concat();
                if letter == ' ' {
                    let line = format!("\"{}\": {target}", show(&keys));
                    return apply(shell, chosen, &line);
                }
                // The command may be in quotes of its own.
                let body = target.strip_prefix('"');
                let command = match body.and_then(|b| closing(b, '"').map(|end| &b[..end])) {
                    Some(quoted) => quoted.replace("\\\"", "\"").replace("\\\\", "\\"),
                    None => target.to_string(),
                };
                shell.bindings.set(map, keys, Some(Binding::Command(command)));
                Ok(())
            }),
            'r' => {
                let keys = [prefix, &read_keys(value.trim_matches('"'))].concat();
                shell.bindings.set(map, keys, None);
                Ok(())
            }
            'f' => read_file(shell, chosen, &value, 0).map(|skipped| {
                if skipped > 0 {
                    errln!("intentshell: bind: {value}: left out {skipped} lines that ish has nothing for");
                }
            }),
            _ => match action(&value) {
                None => Err(format!("{value}: no such action (bind -l lists them)")),
                Some(wanted) => {
                    let all = shell.bindings.all(map).into_iter();
                    let keys: Vec<Vec<u8>> = all
                        .filter(|(_, b)| *b == Binding::Run(wanted))
                        .map(|(keys, _)| keys)
                        .collect();
                    if letter == 'u' {
                        for keys in keys {
                            shell.bindings.set(map, keys, None);
                        }
                    } else if keys.is_empty() {
                        outln!("{value} is not bound to any keys.");
                        status = 1;
                    } else {
                        outln!("{value} can be invoked via {}.", listed(&keys));
                    }
                    Ok(())
                }
            },
        };
        if let Err(e) = result {
            errln!("intentshell: bind: {e}");
            status = 1;
        }
    }
    for letter in shows {
        list(shell, map, letter);
    }
    status
}

fn listed(keys: &[Vec<u8>]) -> String {
    let all: Vec<String> = keys.iter().map(|k| format!("\"{}\"", show(k))).collect();
    all.join(", ")
}

/// The lists of `bind`: small letters print what `bind` reads.
fn list(shell: &Shell, map: Keymap, letter: char) {
    let all = shell.bindings.all(map);
    match letter {
        'l' => names().for_each(|name| outln!("{name}")),
        'p' | 'P' => {
            for (name, action) in ACTIONS {
                let keys: Vec<Vec<u8>> = all
                    .iter()
                    .filter(|(_, b)| **b == Binding::Run(*action))
                    .map(|(keys, _)| keys.clone())
                    .collect();
                match (letter, keys.is_empty()) {
                    ('p', true) => outln!("# {name} (not bound)"),
                    ('p', false) => {
                        for keys in keys {
                            outln!("\"{}\": {name}", show(&keys));
                        }
                    }
                    (_, true) => outln!("{name} is not bound to any keys"),
                    _ => outln!("{name} can be found on {}.", listed(&keys)),
                }
            }
        }
        'v' | 'V' => {
            for (name, value) in settings(shell) {
                match letter {
                    'v' => outln!("set {name} {value}"),
                    _ => outln!("{name} is set to `{value}'"),
                }
            }
        }
        _ => {
            for (keys, binding) in &all {
                match (letter, binding) {
                    ('s', Binding::Macro(m)) => outln!("\"{}\": \"{}\"", show(keys), show(m)),
                    ('S', Binding::Macro(m)) => outln!("{} outputs {}", show(keys), show(m)),
                    ('X', Binding::Command(c)) => {
                        let c = c.replace('\\', "\\\\").replace('"', "\\\"");
                        outln!("\"{}\": \"{c}\"", show(keys));
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_and_shown() {
        for (text, keys) in [
            ("\\C-a", &b"\x01"[..]),
            ("\\C-x\\C-r", b"\x18\x12"),
            ("\\e[A", b"\x1b[A"),
            ("\\C-?", b"\x7f"),
            ("a\\\"b\\\\", b"a\"b\\"),
        ] {
            assert_eq!(read_keys(text), keys);
            assert_eq!(show(keys), text);
        }
        assert_eq!(
            read_keys("\\M-f\\M-\\C-h\\x41\\101\\t"),
            b"\x1bf\x1b\x08AA\t"
        );
        assert_eq!(read_key_name("Control-u"), Some(vec![21]));
        assert_eq!(read_key_name("Meta-Rubout"), Some(vec![27, 127]));
        assert_eq!(read_key_name("nothing"), None);
    }

    #[test]
    fn a_binding_is_cut_at_its_colon() {
        let cut = |line| split_binding(line).unwrap();
        assert_eq!(cut("\"\\C-a\": \"x: y\""), (vec![1], "\"x: y\""));
        assert_eq!(cut("\"a:b\":kill-line"), (b"a:b".to_vec(), "kill-line"));
        assert_eq!(cut("C-u: kill-line"), (vec![21], "kill-line"));
        assert!(split_binding("nothing").is_err());
        assert!(split_binding("\"\": yank").is_err());
    }
}
