use crate::ansi::{paint, BOLD, BRIGHT_RED, GREEN, YELLOW};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    Safe,
    Caution,
    Dangerous,
}

impl RiskLevel {
    pub fn label(self) -> &'static str {
        match self {
            RiskLevel::Safe => "SAFE",
            RiskLevel::Caution => "CAUTION",
            RiskLevel::Dangerous => "DANGEROUS",
        }
    }

    pub fn badge(self) -> String {
        match self {
            RiskLevel::Safe => paint("● SAFE", &format!("{BOLD}{GREEN}")),
            RiskLevel::Caution => paint("▲ CAUTION", &format!("{BOLD}{YELLOW}")),
            RiskLevel::Dangerous => paint("✖ DANGEROUS", &format!("{BOLD}{BRIGHT_RED}")),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RiskAssessment {
    pub level: RiskLevel,
    pub reasons: Vec<String>,
    pub undoable: bool,
}

pub fn assess_command(cmd_line: &str) -> RiskAssessment {
    let trimmed = cmd_line.trim();
    if trimmed.is_empty() {
        return RiskAssessment {
            level: RiskLevel::Safe,
            reasons: vec![],
            undoable: false,
        };
    }

    let mut level = RiskLevel::Safe;
    let mut reasons = Vec::new();
    let mut undoable = false;
    // Part of the line changes other machines, where no snapshot reaches.
    let mut on_servers = false;

    let bump = |level: &mut RiskLevel, new: RiskLevel, reasons: &mut Vec<String>, msg: &str| {
        if new > *level {
            *level = new;
        }
        if !reasons.iter().any(|r| r == msg) {
            reasons.push(msg.to_string());
        }
    };

    // Split on top-level pipeline/chain delimiters roughly
    let lower = trimmed.to_lowercase();
    if lower.contains("curl ")
        && (lower.contains("| sh")
            || lower.contains("|sh")
            || lower.contains("| bash")
            || lower.contains("|bash"))
    {
        bump(
            &mut level,
            RiskLevel::Dangerous,
            &mut reasons,
            "Piping remote download directly into a shell executes untrusted code.",
        );
    }
    if lower.contains("wget ")
        && (lower.contains("| sh")
            || lower.contains("|sh")
            || lower.contains("| bash")
            || lower.contains("|bash"))
    {
        bump(
            &mut level,
            RiskLevel::Dangerous,
            &mut reasons,
            "Piping remote download directly into a shell executes untrusted code.",
        );
    }

    for msg in crate::winvocab::whole_line_risks(&lower) {
        bump(&mut level, RiskLevel::Dangerous, &mut reasons, msg);
    }

    // What `$(...)` and `<(...)` run counts as if it stood on its own.
    let (line, substitutions) = conceal(trimmed);
    for command in &substitutions {
        let inner = assess_command(command);
        for r in &inner.reasons {
            bump(&mut level, inner.level, &mut reasons, r);
        }
        undoable |= inner.undoable;
    }

    for segment in split_blocks(split_rough_segments(&line)) {
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let mut idx = 0;
        // Skip env assignments like FOO=bar
        while idx < tokens.len() && tokens[idx].contains('=') && !tokens[idx].starts_with('-') {
            idx += 1;
        }
        if idx >= tokens.len() {
            continue;
        }
        // These run the command that follows.
        while idx + 1 < tokens.len()
            && matches!(tokens[idx], "command" | "builtin" | "exec" | "time")
        {
            idx += 1;
            // Their options, and the name after `exec -a`.
            while let Some(letters) = tokens[idx].strip_prefix('-').filter(|l| {
                idx + 1 < tokens.len() && !l.is_empty() && l.chars().all(|c| "aclp".contains(c))
            }) {
                idx += if letters.ends_with('a') { 2 } else { 1 };
                idx = idx.min(tokens.len() - 1);
            }
        }
        if tokens[idx] == "eval" {
            let segment = reveal(&segment);
            let args = crate::explain::split_words_simple(&segment).split_off(idx + 1);
            let line = args
                .iter()
                .map(|a| a.trim_matches(['\'', '"']))
                .collect::<Vec<_>>()
                .join(" ");
            let inner = assess_command(&line);
            for r in &inner.reasons {
                bump(&mut level, inner.level, &mut reasons, r);
            }
            continue;
        }
        if tokens[idx] == "conn" {
            let segment = reveal(&segment);
            let args: Vec<String> = crate::explain::split_words_simple(&segment).split_off(idx + 1);
            if let Some((line, end)) = remote_command("conn", &args) {
                let remote = assess_remote(&line);
                for r in &remote.reasons {
                    bump(&mut level, remote.level, &mut reasons, r);
                }
                on_servers |= remote.level > RiskLevel::Safe;
                if args[end..]
                    .iter()
                    .any(|a| a.contains('>') && !a.contains(">&"))
                {
                    bump(
                        &mut level,
                        RiskLevel::Caution,
                        &mut reasons,
                        "Output redirection '>' overwrites target file if it exists.",
                    );
                }
                continue;
            }
        }
        if tokens[idx] == "sudo" {
            bump(
                &mut level,
                RiskLevel::Dangerous,
                &mut reasons,
                "Runs with elevated root privileges (sudo).",
            );
        }
        let from_xargs = crate::winvocab::base_name(tokens[idx]) == "xargs";
        idx += behind_wrappers(&tokens[idx..]).unwrap_or(0);
        let undoable_before = undoable;
        let raw_bin = crate::winvocab::base_name(tokens[idx]);
        let raw_args = &tokens[idx + 1..];
        let owned_args: Vec<String> = raw_args.iter().map(|a| a.to_string()).collect();
        let canon = crate::winvocab::canonicalize(tokens[idx], &owned_args);
        let canon_args: Vec<&str>;
        let (bin, args): (&str, &[&str]) = match &canon {
            Some(c) => {
                canon_args = c.args.iter().map(|a| a.as_str()).collect();
                (c.bin, &canon_args[..])
            }
            None => (raw_bin, raw_args),
        };
        match raw_bin.to_ascii_lowercase().as_str() {
            "robocopy" if crate::winvocab::robocopy_deletes(&owned_args) => {
                bump(&mut level, RiskLevel::Dangerous, &mut reasons, "robocopy /mir or /purge deletes files in the destination that are not in the source.");
            }
            "reg" => {
                if let Some((dangerous, msg)) = crate::winvocab::reg_risk(&owned_args) {
                    bump(
                        &mut level,
                        if dangerous {
                            RiskLevel::Dangerous
                        } else {
                            RiskLevel::Caution
                        },
                        &mut reasons,
                        msg,
                    );
                }
            }
            "runas" => {
                bump(
                    &mut level,
                    RiskLevel::Dangerous,
                    &mut reasons,
                    "Runs a program as another (possibly administrator) user.",
                );
            }
            _ => {}
        }

        match bin {
            "rm" => {
                let recursive = args.iter().any(|a| {
                    *a == "--recursive"
                        || (a.starts_with('-')
                            && !a.starts_with("--")
                            && (a.contains('r') || a.contains('R')))
                });
                let force = args.iter().any(|a| {
                    *a == "--force"
                        || (a.starts_with('-') && !a.starts_with("--") && a.contains('f'))
                });
                let targets_root = args.iter().any(|a| crate::winvocab::is_root_like(a));
                if targets_root {
                    bump(
                        &mut level,
                        RiskLevel::Dangerous,
                        &mut reasons,
                        "Targets root, home, or current directory with rm.",
                    );
                } else if recursive && force {
                    bump(
                        &mut level,
                        RiskLevel::Dangerous,
                        &mut reasons,
                        "Recursive forced deletion (rm -rf) removes files without prompting.",
                    );
                    undoable = true;
                } else if recursive {
                    bump(
                        &mut level,
                        RiskLevel::Dangerous,
                        &mut reasons,
                        "Recursive deletion removes entire directory trees.",
                    );
                    undoable = true;
                } else {
                    bump(
                        &mut level,
                        RiskLevel::Caution,
                        &mut reasons,
                        "Deletes files from disk (auto-snapshotted by IntentShell if enabled).",
                    );
                    undoable = true;
                }
            }
            "mv" => {
                bump(
                    &mut level,
                    RiskLevel::Caution,
                    &mut reasons,
                    "Moves or renames files (may overwrite destination).",
                );
                undoable = true;
            }
            "cp" => {
                bump(
                    &mut level,
                    RiskLevel::Caution,
                    &mut reasons,
                    "Copies files (may overwrite existing destination files).",
                );
                undoable = true;
            }
            "chmod" => {
                let is_777 = args
                    .iter()
                    .any(|a| *a == "777" || *a == "0777" || *a == "a+rwx");
                let recursive = args.iter().any(|a| *a == "-R" || *a == "--recursive");
                if is_777 || recursive {
                    bump(
                        &mut level,
                        RiskLevel::Dangerous,
                        &mut reasons,
                        "Broad or recursive permission change.",
                    );
                } else {
                    bump(
                        &mut level,
                        RiskLevel::Caution,
                        &mut reasons,
                        "Changes file permissions.",
                    );
                }
                undoable = true;
            }
            "kernel" if args.first().is_some_and(|a| *a == "set") => {
                bump(
                    &mut level,
                    RiskLevel::Dangerous,
                    &mut reasons,
                    "Changes a setting of the running kernel.",
                );
            }
            "chown" => {
                bump(
                    &mut level,
                    RiskLevel::Dangerous,
                    &mut reasons,
                    "Changes file ownership.",
                );
            }
            "dd" => {
                bump(
                    &mut level,
                    RiskLevel::Dangerous,
                    &mut reasons,
                    "Low-level block copy (dd) can overwrite disks or partitions.",
                );
            }
            "mkfs" | "fdisk" | "diskutil" | "parted" => {
                bump(
                    &mut level,
                    RiskLevel::Dangerous,
                    &mut reasons,
                    "Disk formatting or partitioning tool.",
                );
            }
            "kill" | "killall" | "pkill" => {
                bump(
                    &mut level,
                    RiskLevel::Caution,
                    &mut reasons,
                    "Terminates running processes.",
                );
                if args.iter().any(|a| *a == "-9" || *a == "-KILL") {
                    bump(
                        &mut level,
                        RiskLevel::Dangerous,
                        &mut reasons,
                        "Force-kills processes (SIGKILL) with no chance to clean up.",
                    );
                }
            }
            "shutdown" | "reboot" | "halt" => {
                bump(
                    &mut level,
                    RiskLevel::Dangerous,
                    &mut reasons,
                    "Shuts down or reboots the system.",
                );
            }
            "truncate" => {
                bump(
                    &mut level,
                    RiskLevel::Caution,
                    &mut reasons,
                    "Truncates file contents in place.",
                );
                undoable = true;
            }
            "git" => {
                if let Some(sub) = args.first() {
                    match *sub {
                        "reset" if args.contains(&"--hard") => {
                            bump(
                                &mut level,
                                RiskLevel::Dangerous,
                                &mut reasons,
                                "git reset --hard discards uncommitted local changes.",
                            );
                        }
                        "clean" if args.iter().any(|a| a.contains('f')) => {
                            bump(
                                &mut level,
                                RiskLevel::Dangerous,
                                &mut reasons,
                                "git clean -f permanently removes untracked files.",
                            );
                        }
                        "push"
                            if args.iter().any(|a| {
                                *a == "--force" || *a == "-f" || *a == "--force-with-lease"
                            }) =>
                        {
                            bump(
                                &mut level,
                                RiskLevel::Dangerous,
                                &mut reasons,
                                "Force-push rewrites remote git history.",
                            );
                        }
                        "checkout" | "restore" | "rebase" | "merge" | "commit" | "push"
                        | "pull" => {
                            bump(
                                &mut level,
                                RiskLevel::Caution,
                                &mut reasons,
                                "Modifies git working tree, commits, or remote refs.",
                            );
                        }
                        _ => {}
                    }
                }
            }
            "mkdir" | "touch" | "ln" | "tee" | "tar" | "unzip" | "rsync" => {
                bump(
                    &mut level,
                    RiskLevel::Caution,
                    &mut reasons,
                    &format!("Creates or modifies files via '{bin}'."),
                );
                if matches!(bin, "touch" | "mkdir") {
                    undoable = true;
                }
            }
            "brew" | "apt" | "apt-get" | "dnf" | "pacman" | "npm" | "cargo" | "pip" | "pip3"
                if args.iter().any(|a| {
                    matches!(
                        *a,
                        "install" | "uninstall" | "remove" | "upgrade" | "purge" | "update"
                    )
                }) =>
            {
                bump(
                    &mut level,
                    RiskLevel::Caution,
                    &mut reasons,
                    &format!("Modifies installed packages via '{bin}'."),
                );
            }
            _ => {}
        }

        // The names come from the input, so nothing could be saved.
        if from_xargs {
            undoable = undoable_before;
        }

        // Check redirections (`2>&1` and `>&2` write to no file, `where size >
        // 1mb` compares)
        let files = without_copies(&segment);
        let overwrites = if bin == "where" {
            args.iter()
                .enumerate()
                .any(|(i, a)| i % 4 != 1 && a.starts_with('>') && !a.starts_with(">>"))
        } else {
            files.contains(" > ") || files.contains('>') && !files.contains(">>")
        };
        if overwrites && !files.contains("/dev/null") {
            bump(
                &mut level,
                RiskLevel::Caution,
                &mut reasons,
                "Output redirection '>' overwrites target file if it exists.",
            );
            undoable = true;
        }
    }

    RiskAssessment {
        level,
        reasons,
        undoable: undoable && !on_servers,
    }
}

/// For `conn run TARGET... -- COMMAND` as typed (`args` follow `conn`): the
/// command the servers get, and where in `args` it ends. Redirections after it
/// are this shell's.
pub(crate) fn remote_command(bin: &str, args: &[String]) -> Option<(String, usize)> {
    if bin != "conn" || args.first().map(String::as_str) != Some("run") {
        return None;
    }
    let start = args.iter().position(|a| a == "--")? + 1;
    let redirects = |a: &String| {
        a.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&')
            .starts_with(['<', '>'])
    };
    let end = args[start..]
        .iter()
        .position(redirects)
        .map_or(args.len(), |n| start + n);
    let words: Vec<String> = args[start..end].iter().map(|w| unquote(w)).collect();
    Some((crate::connections_run::remote_line(&words), end))
}

/// A word as typed, without its quotes.
fn unquote(word: &str) -> String {
    let mut quote = None;
    let mut out = String::new();
    for c in word.chars() {
        match quote {
            Some(q) if q == c => quote = None,
            None if c == '\'' || c == '"' => quote = Some(c),
            _ => out.push(c),
        }
    }
    out
}

/// Rate a command line for the shell of another machine. `undo` cannot reach
/// it, so only a command known to just read is SAFE.
pub fn assess_remote(line: &str) -> RiskAssessment {
    let mut found = assess_command(line);
    let mut add = |more: RiskAssessment| {
        found.level = found.level.max(more.level);
        for r in more.reasons {
            if !found.reasons.contains(&r) {
                found.reasons.push(r);
            }
        }
    };
    // `assess_command` does not split at these.
    let plain = line.replace("2>&1", "").replace(">&2", "");
    let separators = ['\n', '&', '(', ')', '`'];
    if plain.contains(separators) {
        add(assess_command(&plain.replace(separators, ";")));
    }
    // `sh -c 'COMMAND'`
    let words = crate::explain::split_words_simple(line);
    for (i, w) in words.iter().enumerate() {
        if matches!(
            crate::winvocab::base_name(w),
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash"
        ) {
            let flag = words[i + 1..]
                .iter()
                .position(|f| f.starts_with('-') && !f.starts_with("--") && f.ends_with('c'));
            if let Some(inner) = flag.and_then(|n| words.get(i + n + 2)) {
                add(assess_remote(&unquote(inner)));
            }
        }
    }
    for r in &mut found.reasons {
        if let Some((text, _)) = r.split_once(" (auto-snapshotted") {
            *r = format!("{text}.");
        }
    }
    if found.level == RiskLevel::Safe && !only_reads(line) {
        found.level = RiskLevel::Caution;
        found
            .reasons
            .push("Not known to only read, so it may change the servers.".into());
    }
    if found.level > RiskLevel::Safe {
        let note = "Runs on every server given; `undo` does not work there.";
        if !found.reasons.iter().any(|r| r == note) {
            found.reasons.push(note.into());
        }
    }
    found.undoable = false;
    found
}

/// Is every command in this line known to change nothing? When in doubt, no.
fn only_reads(line: &str) -> bool {
    let mut line = line.to_string();
    for harmless in [
        "2>/dev/null",
        "2> /dev/null",
        ">/dev/null",
        "> /dev/null",
        "2>&1",
    ] {
        // Only as a whole word: `>/dev/nullx` is a file.
        for end in [" ", ";", "|"] {
            line = line.replace(&format!("{harmless}{end}"), end);
        }
        line = line.strip_suffix(harmless).unwrap_or(&line).to_string();
    }
    if line.contains(['>', '`', '(', ')', '\n', '\\']) || line.replace("&&", "").contains('&') {
        return false;
    }
    split_rough_segments(&line).into_iter().all(|segment| {
        let words: Vec<String> = crate::explain::split_words_simple(segment)
            .iter()
            .map(|w| unquote(w))
            .collect();
        let Some((bin, args)) = words.split_first() else {
            return true;
        };
        let first = args.first().map(String::as_str);
        let no_arg = |bad: &[&str]| !args.iter().any(|a| bad.iter().any(|b| a.starts_with(b)));
        match bin.as_str() {
            "uptime" | "df" | "du" | "free" | "ls" | "cat" | "head" | "tail" | "grep" | "egrep"
            | "fgrep" | "wc" | "uname" | "whoami" | "id" | "pwd" | "ps" | "echo" | "printf"
            | "stat" | "cut" | "tr" | "nproc" | "lscpu" | "lsblk" | "vmstat" | "netstat"
            | "test" | "[" | "true" | "false" | "which" | "groups" | "who" | "w" | "last"
            | "lsof" | "md5sum" | "sha256sum" | "readlink" | "getent" | "cd" => true,
            // Not with an option such as `-o FILE`, `-ro FILE` or `--output=FILE`.
            "sort" => !args.iter().any(|a| a.starts_with('-') && a.contains('o')),
            "hostname" => args.is_empty() || first == Some("-f"),
            "ss" => no_arg(&["-K", "--kill"]),
            "date" => args.iter().all(|a| a.starts_with('+') || a == "-u"),
            "journalctl" => no_arg(&[
                "--vacuum", "--rotate", "--flush", "--sync", "--setup", "--update",
            ]),
            "systemctl" => matches!(
                first,
                Some(
                    "status"
                        | "is-active"
                        | "is-enabled"
                        | "is-failed"
                        | "list-units"
                        | "list-timers"
                        | "show"
                        | "cat"
                )
            ),
            "docker" | "podman" => {
                matches!(
                    first,
                    Some("ps" | "images" | "logs" | "stats" | "version" | "info")
                )
            }
            _ => false,
        }
    })
}

/// Private characters that stand for ASCII ones in a concealed line.
const CONCEALED: u32 = 0xE000;

fn hide(text: &[char], out: &mut String) {
    out.extend(text.iter().map(|c| match c {
        c if c.is_ascii() => char::from_u32(CONCEALED + *c as u32).unwrap_or(*c),
        c => *c,
    }));
}

/// Undoes [`conceal`].
pub(crate) fn reveal(line: &str) -> String {
    line.chars()
        .map(|c| match (c as u32).checked_sub(CONCEALED) {
            Some(n) if n < 128 => n as u8 as char,
            _ => c,
        })
        .collect()
}

/// `line` with arithmetic, the inside of `[[ ... ]]` and substitutions made
/// unreadable, because `>` or `;` in them is not an operator of the line. Also
/// returns the commands that the substitutions run.
pub(crate) fn conceal(line: &str) -> (String, Vec<String>) {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut commands = Vec::new();
    let mut in_double = false;
    let mut i = 0;
    while i < chars.len() {
        let rest = &chars[i..];
        // Arithmetic, `$((` or `((`: what is between the parentheses.
        let arithmetic = match rest {
            ['$', '(', '(', ..] => Some(3),
            ['(', '(', ..] if !in_double && at_command(&out, true) => Some(2),
            _ => None,
        };
        let arithmetic =
            arithmetic.and_then(|start| Some((start, crate::lexer::arithmetic_end(rest, start)?)));
        if let Some((start, end)) = arithmetic {
            hide(&rest[..end + 2], &mut out);
            let inside: String = rest[start..end].iter().collect();
            commands.extend(conceal(&inside).1);
            i += end + 2;
            continue;
        }
        match rest {
            ['\\', _, ..] => {
                out.extend(&rest[..2]);
                i += 2;
            }
            ['[', '[', c, ..] if !in_double && c.is_whitespace() && at_command(&out, false) => {
                out.push_str("[[ ");
                match condition_end(&rest[3..]) {
                    Some(end) => {
                        hide(&rest[3..3 + end], &mut out);
                        let inside: String = rest[3..3 + end].iter().collect();
                        commands.extend(conceal(&inside).1);
                        i += 3 + end;
                    }
                    None => i += 3,
                }
            }
            ['$', '(', ..] | ['<' | '>', '(', ..] if rest[0] == '$' || !in_double => {
                match closing_paren(&rest[2..]) {
                    Some(end) => {
                        hide(&rest[..end + 3], &mut out);
                        commands.push(rest[2..2 + end].iter().collect());
                        i += end + 3;
                    }
                    None => {
                        out.extend(&rest[..2]);
                        i += 2;
                    }
                }
            }
            ['`', ..] if rest[1..].contains(&'`') => {
                let end = 1 + quoted_end(&rest[1..], '`', true).unwrap_or(0);
                hide(&rest[..=end], &mut out);
                commands.push(rest[1..end.max(1)].iter().collect());
                i += end + 1;
            }
            ['\'', ..] if !in_double => {
                let ansi = out.ends_with('$');
                let len = quoted_end(&rest[1..], '\'', ansi).map_or(rest.len(), |n| n + 2);
                out.extend(&rest[..len]);
                i += len;
            }
            ['#', ..] if !in_double && (out.is_empty() || out.ends_with(char::is_whitespace)) => {
                let len = rest.iter().position(|c| *c == '\n').unwrap_or(rest.len());
                out.extend(&rest[..len]);
                i += len;
            }
            _ => {
                in_double ^= rest[0] == '"';
                out.push(rest[0]);
                i += 1;
            }
        }
    }
    (out, commands)
}

/// Is a command expected after `before`? `for ((` counts for arithmetic.
fn at_command(before: &str, arithmetic: bool) -> bool {
    let trimmed = before.trim_end_matches([' ', '\t']);
    let word = trimmed.rsplit(char::is_whitespace).next().unwrap_or("");
    trimmed.is_empty()
        || trimmed.ends_with([';', '|', '&', '(', ')', '\n'])
        || (trimmed.len() < before.len()
            && (crate::lexer::opens_body(word) || (arithmetic && word == "for")))
}

/// Where the quotation that `text` is the rest of ends.
fn quoted_end(text: &[char], quote: char, escapes: bool) -> Option<usize> {
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            '\\' if escapes => i += 1,
            c if c == quote => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Where the `)` is that ends the command at the start of `text`.
fn closing_paren(text: &[char]) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            '\\' => i += 1,
            '\'' => {
                let ansi = i > 0 && text[i - 1] == '$';
                i += 1 + quoted_end(&text[i + 1..], '\'', ansi)?;
            }
            '"' => i += 1 + double_quoted_end(&text[i + 1..])?,
            '(' => depth += 1,
            ')' if depth == 0 => return Some(i),
            ')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Like [`quoted_end`] for `"`, past the quotes inside a `$(...)`.
fn double_quoted_end(text: &[char]) -> Option<usize> {
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            '\\' => i += 1,
            '"' => return Some(i),
            '$' if text.get(i + 1) == Some(&'(') => i += 2 + closing_paren(&text[i + 2..])?,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Where the ` ]]` is that ends the condition at the start of `text`.
fn condition_end(text: &[char]) -> Option<usize> {
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            '\\' => i += 1,
            '\'' => i += 1 + quoted_end(&text[i + 1..], '\'', false)?,
            '"' => i += 1 + double_quoted_end(&text[i + 1..])?,
            '$' if text.get(i + 1) == Some(&'(') => i += 2 + closing_paren(&text[i + 2..])?,
            c if c.is_whitespace() && text[i + 1..].starts_with(&[']', ']']) => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Where the command starts in `words`, past programs that run another one:
/// `env A=1 nice -n 5 rm x` is about `rm`. `None` if there is no such program,
/// or nothing after it.
pub fn behind_wrappers(words: &[&str]) -> Option<usize> {
    let mut at = 0;
    loop {
        // Options that take the next word, and words before the command.
        let (with_value, mut operands) = match crate::winvocab::base_name(words.get(at)?) {
            "env" => (&["-u", "-C", "-S"][..], 0),
            "nice" => (&["-n"][..], 0),
            "nohup" | "setsid" => (&[][..], 0),
            "stdbuf" => (&["-i", "-o", "-e"][..], 0),
            "timeout" => (&["-k", "-s"][..], 1),
            "xargs" => (&["-I", "-n", "-P", "-L", "-d", "-a", "-s", "-E"][..], 0),
            "sudo" => (&["-u", "-g", "-h", "-p", "-C", "-D", "-U"][..], 0),
            _ => return (at > 0).then_some(at),
        };
        let assigns = matches!(words[at], "env" | "sudo");
        at += 1;
        while let Some(word) = words.get(at) {
            if with_value.contains(word) {
                at += 1;
            } else if !word.starts_with('-') && !(assigns && word.contains('=')) {
                if operands == 0 {
                    break;
                }
                operands -= 1;
            }
            at += 1;
        }
    }
}

/// `segment` without `N>&M`, `N>&-` and `N<>`, which overwrite nothing.
fn without_copies(segment: &str) -> String {
    let mut out = segment.replace("<>", "");
    let mut from = 0;
    while let Some(at) = out[from..].find(">&").map(|i| i + from) {
        if out[at + 2..].starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '$') {
            out.replace_range(at..at + 2, "");
        }
        from = at + 1;
        while !out.is_char_boundary(from) {
            from += 1;
        }
    }
    out
}

/// Splits blocks written on one line, so that the `rm` in
/// `for f in * do rm -rf $f end` is a segment of its own.
fn split_blocks(segments: Vec<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_block = false;
    // In a `case`, where `PATTERN)` comes before the command.
    let mut in_case = false;
    // Subshells not yet closed.
    let mut open = 0;
    for segment in segments {
        let mut command: Vec<String> = Vec::new();
        for mut word in crate::explain::split_words_simple(segment) {
            // `name() {` and `name () {` come before the command too.
            if word == "()" || (command.is_empty() && word.ends_with("()")) {
                command.clear();
                continue;
            }
            if in_case && word.ends_with(')') && !word.contains("$(") {
                command.push(word.trim_end_matches(')').to_string());
                out.push(std::mem::take(&mut command).join(" "));
                continue;
            }
            // `(rm x)` and `{ rm x; }` run `rm`.
            // So does `function name {`.
            if command.len() == 2 && command[0] == "function" && word == "{" {
                command.clear();
                continue;
            }
            if command.is_empty() {
                if word == "{" || word == "}" {
                    continue;
                }
                // As does `!(rm x)`.
                if word.starts_with("!(") {
                    word.remove(0);
                }
                let bare = word.trim_start_matches('(');
                open += word.len() - bare.len();
                word = bare.to_string();
            }
            while open > 0 && word.ends_with(')') && !word.contains("$(") {
                word.pop();
                open -= 1;
            }
            if word.is_empty() {
                continue;
            }
            in_block |= command.is_empty()
                && matches!(
                    word.as_str(),
                    "if" | "for" | "select" | "while" | "until" | "match" | "case" | "try" | "!"
                );
            in_case |= command.is_empty() && word == "case";
            if in_block
                && (crate::lexer::opens_body(&word)
                    || matches!(word.as_str(), "end" | "fi" | "done"))
            {
                out.push(std::mem::take(&mut command).join(" "));
            } else {
                command.push(word);
            }
        }
        out.push(command.join(" "));
    }
    out
}

fn split_rough_segments(cmd: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = cmd.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    // In `$'...'`, where a backslash quotes the closing quote too.
    let mut ansi = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            // What a backslash quotes does not open, close or separate.
            b'\\'
                if (!in_single || ansi)
                    && matches!(
                        bytes.get(i + 1),
                        Some(b'\'' | b'"' | b'|' | b';' | b'&' | b'\\' | b'$')
                    ) =>
            {
                i += 1
            }
            b'$' if !in_single && !in_double && bytes.get(i + 1) == Some(&b'\'') => {
                (in_single, ansi) = (true, true);
                i += 1;
            }
            b'\'' if !in_double => (in_single, ansi) = (!in_single, false),
            b'"' if !in_single => in_double = !in_double,
            // `>|` writes to a file.
            b'|' if !in_single && !in_double && i > 0 && bytes[i - 1] == b'>' => {}
            b'|' | b';' if !in_single && !in_double => {
                parts.push(cmd[start..i].trim());
                // `||` and `|&` are one operator.
                if i + 1 < bytes.len() && matches!(bytes[i + 1], b'|' | b'&') {
                    i += 1;
                }
                start = i + 1;
            }
            b'&' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'&' => {
                parts.push(cmd[start..i].trim());
                i += 1;
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start <= cmd.len() {
        parts.push(cmd[start..].trim());
    }
    parts
}
