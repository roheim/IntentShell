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

    for segment in split_blocks(split_rough_segments(trimmed)) {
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
        if tokens[idx] == "sudo" {
            bump(
                &mut level,
                RiskLevel::Dangerous,
                &mut reasons,
                "Runs with elevated root privileges (sudo).",
            );
            idx += 1;
            if idx >= tokens.len() {
                continue;
            }
        }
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

        // Check redirections (`2>&1` and `>&2` write to no file, `where size >
        // 1mb` compares)
        let files = segment.replace("2>&1", "").replace(">&2", "");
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
        undoable,
    }
}

/// Splits blocks written on one line, so that the `rm` in
/// `for f in * do rm -rf $f end` is a segment of its own.
fn split_blocks(segments: Vec<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_block = false;
    for segment in segments {
        let mut command: Vec<String> = Vec::new();
        for word in crate::explain::split_words_simple(segment) {
            in_block |= command.is_empty()
                && matches!(
                    word.as_str(),
                    "if" | "for" | "while" | "match" | "try" | "!"
                );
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
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'|' | b';' if !in_single && !in_double => {
                parts.push(cmd[start..i].trim());
                if i + 1 < bytes.len() && bytes[i + 1] == b'|' {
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
