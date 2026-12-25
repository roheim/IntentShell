use crate::ansi::{paint, BOLD, BRIGHT_CYAN, CYAN, DIM, GRAY, GREEN, MAGENTA, YELLOW};
use crate::risk::{assess_command, conceal, reveal};

pub fn explain_command(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return paint("Nothing to explain.\n", DIM);
    }

    if let Some(intent) = trimmed.strip_prefix('?').map(str::trim) {
        let mut out = String::new();
        out.push_str(&format!(
            "{}  {}\n",
            paint("✦ Intent Query", &format!("{BOLD}{MAGENTA}")),
            intent
        ));
        out.push_str(&paint(
            "  IntentShell translates this natural-language goal into a concrete shell command,\n  classifies its risk, and asks before running.\n",
            DIM,
        ));
        return out;
    }

    let risk = assess_command(trimmed);
    let mut out = String::new();
    out.push_str(&format!(
        "{}  {}  {}\n",
        paint("Explain", &format!("{BOLD}{BRIGHT_CYAN}")),
        risk.level.badge(),
        if risk.undoable {
            paint("↺ undoable via auto-snap", GREEN)
        } else {
            String::new()
        }
    ));
    out.push_str(&format!("  {}\n", paint(trimmed, BOLD)));
    out.push_str(&paint(&format!("  {}\n", "─".repeat(56)), GRAY));

    explain_stages(trimmed, &mut out);

    if !risk.reasons.is_empty() {
        out.push_str(&format!(
            "\n  {}\n",
            paint("Safety Notes:", &format!("{BOLD}{YELLOW}"))
        ));
        for r in &risk.reasons {
            out.push_str(&format!("    • {r}\n"));
        }
    }

    out
}

fn explain_stages(line: &str, out: &mut String) {
    let (line, substitutions) = conceal(line);
    let mut shown = String::new();
    let stages = split_pipeline_stages(&line);
    for (idx, (conn, stage)) in stages.iter().enumerate() {
        if idx > 0 {
            let conn_desc = match conn.as_str() {
                "|" => "pipes stdout into →",
                "&&" => "if previous succeeds, runs →",
                "||" => "if previous fails, runs →",
                ";" => "then runs →",
                _ => "→",
            };
            shown.push_str(&format!("  {}\n", paint(conn_desc, YELLOW)));
        }
        explain_stage(stage, &mut shown);
    }
    out.push_str(&reveal(&shown));
    for command in &substitutions {
        out.push_str(&format!("  {}\n", paint("a substitution runs →", YELLOW)));
        explain_stages(command, out);
    }
}

fn explain_stage(stage: &str, out: &mut String) {
    let tokens: Vec<String> = split_words_simple(stage);
    if tokens.is_empty() {
        return;
    }
    let mut idx = 0;
    let mut env_vars = Vec::new();
    while idx < tokens.len() && tokens[idx].contains('=') && !tokens[idx].starts_with('-') {
        let mut var = tokens[idx].clone();
        idx += 1;
        // A list, `hosts=[web1 web2]`, goes on to its closing bracket.
        while var.contains("=[") && !var.ends_with(']') && idx < tokens.len() {
            var.push(' ');
            var.push_str(&tokens[idx]);
            idx += 1;
        }
        env_vars.push(var);
    }
    if !env_vars.is_empty() {
        out.push_str(&format!(
            "  {} sets environment: {}\n",
            paint("•", CYAN),
            paint(&env_vars.join(", "), GREEN)
        ));
    }
    if idx >= tokens.len() {
        return;
    }
    if !tokens[idx].starts_with('(') && reveal(&tokens[idx]).starts_with("((") {
        out.push_str(&format!(
            "  {} {} — evaluate arithmetic; succeeds unless the result is 0\n",
            paint("•", CYAN),
            paint(&tokens[idx], &format!("{BOLD}{GREEN}"))
        ));
        return;
    }
    let mut sudo = false;
    if tokens[idx] == "sudo" {
        sudo = true;
        out.push_str(&format!(
            "  {} {} — execute the command as root (superuser)\n",
            paint("•", CYAN),
            paint("sudo", &format!("{BOLD}{YELLOW}"))
        ));
        idx += 1;
        if idx >= tokens.len() {
            return;
        }
    }
    let _ = sudo;
    let bin = crate::winvocab::base_name(&tokens[idx]);
    let args = &tokens[idx + 1..];

    let canon = crate::winvocab::canonicalize(&tokens[idx], args);
    let summary = match &canon {
        Some(c) => crate::winvocab::describe(&c.original)
            .unwrap_or_else(|| describe_binary(c.bin, &c.args)),
        None => crate::winvocab::describe(&bin.to_ascii_lowercase())
            .unwrap_or_else(|| describe_binary(bin, args)),
    };
    out.push_str(&format!(
        "  {} {} — {}\n",
        paint("•", CYAN),
        paint(bin, &format!("{BOLD}{GREEN}")),
        summary
    ));
    if let Some(c) = &canon {
        out.push_str(&format!(
            "      {} {}\n",
            paint("≈ Unix equivalent:", DIM),
            paint(format!("{} {}", c.bin, c.args.join(" ")).trim(), DIM)
        ));
    }

    // `conn run ... -- COMMAND`: explain the command the servers get.
    let remote = crate::risk::remote_command(bin, args);
    if let Some((line, end)) = &remote {
        for (_, stage) in split_pipeline_stages(line) {
            out.push_str(&format!("  {}\n", paint("on each server, runs →", YELLOW)));
            explain_stage(&stage, out);
        }
        if *end < args.len() {
            out.push_str(&format!("  {}\n", paint("with the table here →", YELLOW)));
        }
    }

    // Describe notable flags and redirections
    let mut i = remote.map_or(0, |(_, end)| end);
    while i < args.len() {
        let a = &args[i];
        // `where size > 1mb` compares; a redirect can only follow a full test.
        if bin == "where" && i % 4 == 1 {
            i += 1;
            continue;
        }
        if matches!(a.as_str(), ">" | ">>" | "<" | "2>" | "2>>" | "&>" | "&>>") {
            let target = args.get(i + 1).map(|s| s.as_str()).unwrap_or("<missing>");
            let desc = match a.as_str() {
                ">" => "overwrite file with stdout",
                ">>" => "append stdout to file",
                "<" => "read stdin from file",
                "2>" => "redirect stderr (overwrite)",
                "2>>" => "redirect stderr (append)",
                "&>" => "redirect stdout & stderr (overwrite)",
                "&>>" => "redirect stdout & stderr (append)",
                _ => "redirect",
            };
            out.push_str(&format!(
                "      {} {} → {desc}\n",
                paint(&format!("{a} {target}"), YELLOW),
                ""
            ));
            i += 2;
            continue;
        }
        if let Some(desc) = describe_other_redirect(a) {
            out.push_str(&format!("      {} → {desc}\n", paint(a, YELLOW)));
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            if let Some(desc) = describe_flag(bin, a) {
                out.push_str(&format!("      {} → {desc}\n", paint(a, CYAN)));
            }
        } else if a.starts_with('-') && a.len() > 1 {
            if let Some(desc) = describe_flag(bin, a) {
                out.push_str(&format!("      {} → {desc}\n", paint(a, CYAN)));
            } else if a.len() > 2 && a.chars().skip(1).all(|c| c.is_ascii_alphabetic()) {
                for ch in a.chars().skip(1) {
                    let single = format!("-{ch}");
                    if let Some(desc) = describe_flag(bin, &single) {
                        out.push_str(&format!("      {} → {desc}\n", paint(&single, CYAN)));
                    }
                }
            }
        }
        i += 1;
    }
}

/// Redirections beyond the common ones: `>|`, `<>`, `2>&1`, `3>`, `3>&-`.
fn describe_other_redirect(word: &str) -> Option<String> {
    let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, op) = word.split_at(digits);
    let fd = match (number, op.starts_with('<')) {
        ("" | "0", true) => "stdin".to_string(),
        ("" | "1", false) => "stdout".to_string(),
        ("2", _) => "stderr".to_string(),
        (n, _) => format!("descriptor {n}"),
    };
    Some(match (word, op) {
        ("2>&1", _) => "merge stderr into stdout".to_string(),
        (_, ">|") => format!("overwrite file with {fd}, also with set -C"),
        (_, "<>") => format!("open file for reading and writing as {fd}"),
        (_, ">") => format!("overwrite file with {fd}"),
        (_, ">>") => format!("append {fd} to file"),
        (_, "<") => format!("open file for reading as {fd}"),
        (_, ">&-" | "<&-") => format!("close {fd}"),
        (_, ">&1") => format!("send {fd} to stdout"),
        (_, ">&2") => format!("send {fd} to stderr"),
        _ => match op.strip_prefix(">&").or(op.strip_prefix("<&")) {
            Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                format!("make {fd} the same as descriptor {n}")
            }
            _ => return None,
        },
    })
}

fn describe_binary(bin: &str, args: &[String]) -> &'static str {
    match bin {
        "if" => "run commands if a condition succeeds",
        "for" => "repeat commands for each item",
        "while" => "repeat commands as long as a condition succeeds",
        "select" => "show a menu and run commands for the item chosen",
        "declare" | "typeset" => "set variables with attributes",
        "let" => "calculate",
        "shopt" => "show or switch options about patterns and the like",
        "mapfile" | "readarray" => "read lines into a list",
        "pushd" => "go to a directory and remember the current one",
        "popd" => "go back to the directory that pushd left",
        "match" | "case" => "run the commands of the first pattern that fits a word",
        "[[" => "test strings, numbers and files",
        "try" => "run commands, and the `catch` part if one of them fails",
        "ls" => "list directory contents",
        "files" | "ll" => "IntentShell structured directory listing with sizes & metadata",
        "procs" => "IntentShell structured process table",
        "disk" => "IntentShell disk usage overview",
        "kernel" if args.first().is_some_and(|a| a == "set") => {
            "change a kernel setting until the next boot"
        }
        "kernel" => "show the kernel, its modules, settings or log",
        // `where git` can also be the Windows program.
        "where"
            if args
                .iter()
                .take(2)
                .any(|a| a.contains(['=', '<', '>']) || a == "contains") =>
        {
            "keep the table rows that pass a test"
        }
        "sort-by" => "sort table rows by a column",
        "conn" if args.first().is_some_and(|a| a == "run") => {
            "run one command on several SSH servers and collect the results in a table"
        }
        "conn" => "IntentShell named connections for SSH and databases",
        "cd" => "change current working directory",
        "pwd" => "print current working directory",
        "cat" => "concatenate and print file contents",
        "head" => "print the first lines of input",
        "tail" => "print the last lines of input",
        "less" | "more" => "page through text output interactively",
        "grep" | "rg" | "egrep" => "search text for lines matching a pattern",
        "find" => "recursively search directories for files matching predicates",
        "fd" => "fast modern alternative to find",
        "sort" => "sort lines of text",
        "uniq" => "report or omit repeated adjacent lines",
        "wc" => "count lines, words, and bytes",
        "cut" => "extract columns or fields from each line",
        "awk" => "pattern scanning and text processing language",
        "sed" => "stream editor for filtering and transforming text",
        "xargs" => "build and run commands from standard input",
        "tee" => "read stdin and write to both stdout and files",
        "cp" => "copy files or directories",
        "mv" => "move or rename files or directories",
        "rm" => "remove (delete) files or directories",
        "mkdir" => "create directories",
        "rmdir" => "remove empty directories",
        "touch" => "create empty files or update modification timestamps",
        "ln" => "create hard or symbolic links",
        "chmod" => "change file permission bits (mode)",
        "chown" => "change file owner and group",
        "truncate" => "shrink or extend file size (often empties a file)",
        "tar" => "create, list, or extract tar archives",
        "zip" => "compress files into a ZIP archive",
        "unzip" => "extract files from a ZIP archive",
        "gzip" | "gunzip" => "compress or decompress .gz files",
        "curl" => "transfer data from or to a URL",
        "wget" => "download files from the web",
        "ssh" => "connect to a remote machine over SSH",
        "scp" => "copy files securely over SSH",
        "rsync" => "efficiently synchronize files locally or over SSH",
        "ps" => "report a snapshot of running processes",
        "top" | "htop" => "display live system resource and process activity",
        "kill" => "send a signal (default SIGTERM) to process IDs",
        "pkill" | "killall" => "send a signal to processes matching a name",
        "lsof" => "list open files and network sockets",
        "netstat" | "ss" => "display network connections and listening ports",
        "du" => "estimate file and directory disk usage",
        "df" => "report filesystem disk space usage",
        "uname" => "print operating system and kernel details",
        "which" | "type" => "locate or identify a command",
        "echo" => "print arguments to standard output",
        "printf" => "format and print data to standard output",
        "jq" => "slice, filter, and transform JSON data",
        "dd" => "convert and copy raw files/blocks",
        "docker" => "manage containers, images, and Docker services",
        "cargo" => "Rust build system and package manager",
        "rustc" => "Rust compiler",
        "npm" | "pnpm" | "yarn" => "JavaScript package manager and script runner",
        "python" | "python3" => "run Python interpreter or script",
        "git" => match args.first().map(|s| s.as_str()) {
            Some("status") => "show working tree status",
            Some("diff") => "show changes between commits or working tree",
            Some("log") => "show commit history",
            Some("add") => "stage file changes for the next commit",
            Some("commit") => "record staged changes as a new commit",
            Some("push") => "upload local commits to a remote repository",
            Some("pull") => "fetch and integrate changes from a remote repository",
            Some("fetch") => "download objects and refs from a remote",
            Some("branch") => "list, create, or delete branches",
            Some("checkout") | Some("switch") => "switch branches or restore files",
            Some("restore") => "restore working tree files",
            Some("reset") => "reset current HEAD to a specified state",
            Some("clean") => "remove untracked files from working tree",
            Some("rebase") => "reapply commits on top of another base",
            Some("merge") => "join two or more development histories",
            Some("stash") => "temporarily save uncommitted changes",
            Some("clone") => "clone a repository into a new directory",
            _ => "Git version control system",
        },
        "snap" => "IntentShell content-addressed directory snapshots",
        "undo" => "IntentShell rollback of the last auto-snapshotted filesystem transaction",
        "tx" => "IntentShell filesystem transaction log",
        "dryrun" | "plan" => "IntentShell pre-execution impact preview",
        "explain" => "IntentShell offline command explainer",
        "ai" => "IntentShell AI: chat with a model, plan commands, settings",
        _ => "run command or executable",
    }
}

fn describe_flag(bin: &str, flag: &str) -> Option<&'static str> {
    match (bin, flag) {
        ("rm", "-r") | ("rm", "-R") | ("rm", "--recursive") => {
            Some("remove directories and their contents recursively")
        }
        ("rm", "-f") | ("rm", "--force") => Some("ignore missing files and never prompt"),
        ("rm", "-i") => Some("prompt before every removal"),
        ("rm", "-v") => Some("verbose: print each removed file"),
        ("ls", "-l") => Some("long listing format with permissions, owner, size, date"),
        ("ls", "-a") => Some("include hidden dotfiles"),
        ("ls", "-h") => Some("human-readable file sizes (KB, MB, GB)"),
        ("ls", "-t") => Some("sort by modification time, newest first"),
        ("ls", "-r") => Some("reverse sort order"),
        ("ls", "-S") => Some("sort by file size, largest first"),
        ("cp" | "mv", "-r") | ("cp", "-R") => Some("copy directories recursively"),
        ("cp" | "mv", "-i") => Some("prompt before overwriting existing files"),
        ("cp" | "mv", "-f") => Some("force overwrite without prompting"),
        ("cp" | "mv", "-v") => Some("verbose output of copied/moved paths"),
        ("cp" | "mv", "-n") => Some("no-clobber: do not overwrite existing files"),
        ("chmod" | "chown", "-R") | ("chmod" | "chown", "--recursive") => {
            Some("apply recursively to all files in directory")
        }
        ("grep" | "rg", "-i") => Some("case-insensitive search"),
        ("grep" | "rg", "-r") | ("grep", "-R") => Some("search directories recursively"),
        ("grep" | "rg", "-n") => Some("show line numbers"),
        ("grep" | "rg", "-v") => Some("invert match (show non-matching lines)"),
        ("grep" | "rg", "-l") => Some("only print filenames containing a match"),
        ("grep" | "rg", "-c") => Some("only print count of matching lines"),
        ("grep" | "rg", "-E") => Some("use extended regular expressions"),
        ("tar", "-x") => Some("extract files from archive"),
        ("tar", "-c") => Some("create a new archive"),
        ("tar", "-t") => Some("list contents of archive"),
        ("tar", "-z") => Some("filter archive through gzip (.tar.gz / .tgz)"),
        ("tar", "-j") => Some("filter archive through bzip2 (.tar.bz2)"),
        ("tar", "-J") => Some("filter archive through xz (.tar.xz)"),
        ("tar", "-v") => Some("verbose: list files processed"),
        ("tar", "-f") => Some("specify archive filename"),
        ("curl", "-s") => Some("silent mode (no progress meter)"),
        ("curl", "-S") => Some("show error even when silent"),
        ("curl", "-L") => Some("follow HTTP redirects"),
        ("curl", "-I") => Some("fetch HTTP response headers only"),
        ("curl", "-X") => Some("specify HTTP request method"),
        ("curl", "-H") => Some("add custom HTTP header"),
        ("curl", "-d") | ("curl", "--data") => Some("send HTTP POST request body"),
        ("curl", "-o") => Some("write output to specified file"),
        ("curl", "-O") => Some("save output using the remote filename"),
        ("du", "-s") => Some("summarize total per argument"),
        ("du", "-h") => Some("human-readable sizes"),
        ("du", "-d") => Some("max directory depth"),
        ("df", "-h") => Some("human-readable disk sizes"),
        ("sort" | "sort-by", "-r") => Some("sort in reverse order"),
        ("sort", "-n") => Some("numeric sort"),
        ("sort", "-h") => Some("human-numeric sort (2K, 1G)"),
        ("sort", "-u") => Some("output only unique lines"),
        ("sort", "-k") => Some("sort by key/column field"),
        ("wc", "-l") => Some("count lines"),
        ("wc", "-w") => Some("count words"),
        ("wc", "-c") => Some("count bytes"),
        ("tail", "-f") => Some("follow file as new lines are appended"),
        ("tail" | "head", "-n") => Some("number of lines to display"),
        ("kill", "-9") | ("kill", "-KILL") => Some("SIGKILL: force immediate termination"),
        ("kill", "-15") | ("kill", "-TERM") => Some("SIGTERM: request graceful shutdown"),
        ("git", "--hard") => Some("reset index AND working tree (discards local edits)"),
        ("git", "--force") | ("git", "-f") => Some("force operation, bypassing safety checks"),
        ("git", "--oneline") => Some("compact one-line-per-commit format"),
        ("git", "--stat") => Some("show diffstat summary of changed files"),
        ("git", "-m") => Some("inline commit message"),
        ("git", "-p") => Some("interactively pick hunks"),
        ("git", "-d") => Some("delete branch or include untracked directories"),
        ("git", "-n") => Some("dry run: show what would happen without doing it"),
        ("find", "-name") => Some("match filename pattern (case-sensitive)"),
        ("find", "-iname") => Some("match filename pattern (case-insensitive)"),
        ("find", "-type") => Some("filter by type: f (file), d (dir), l (symlink)"),
        ("find", "-size") => Some("filter by file size (e.g. +10M, -1k)"),
        ("find", "-mtime") => Some("filter by modification time in days"),
        ("find", "-delete") => Some("DELETE matching files (irreversible without backup!)"),
        ("find", "-exec") => Some("execute a command on each matching path"),
        ("mkdir", "-p") => Some("create parent directories as needed; no error if existing"),
        ("ln", "-s") => Some("create a symbolic (soft) link"),
        ("ln", "-f") => Some("replace existing destination link"),
        ("rsync", "-a") => Some("archive mode (recursive, preserves perms/times/links)"),
        ("rsync", "-v") => Some("verbose output"),
        ("rsync", "-z") => Some("compress data during transfer"),
        ("rsync", "-n") | ("rsync", "--dry-run") => Some("trial run without making changes"),
        ("rsync", "--delete") => Some("delete extraneous files from destination"),
        ("lsof", "-i") => Some("show network connections / listening ports"),
        _ => None,
    }
}

fn split_pipeline_stages(cmd: &str) -> Vec<(String, String)> {
    let mut stages = Vec::new();
    let mut conn = String::new();
    let mut start = 0;
    let bytes = cmd.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            // The `|` in a pattern such as `@(a|b)` is no pipe.
            c if !in_single
                && !in_double
                && crate::pattern::opens_group(c as char, bytes.get(i + 1).map(|c| *c as char))
                && !cmd[start..i].trim().is_empty() =>
            {
                let end = cmd[i..].find([')', '\n', '\'', '"']);
                i += end.filter(|end| bytes[i + end] == b')').unwrap_or(0);
            }
            // `>|` writes to a file.
            b'|' if !in_single && !in_double && i > 0 && bytes[i - 1] == b'>' => {}
            b'|' if !in_single && !in_double => {
                let seg = cmd[start..i].trim().to_string();
                if !seg.is_empty() {
                    stages.push((conn.clone(), seg));
                }
                if i + 1 < bytes.len() && bytes[i + 1] == b'|' {
                    conn = "||".to_string();
                    i += 1;
                } else {
                    conn = "|".to_string();
                }
                start = i + 1;
            }
            b'&' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'&' => {
                let seg = cmd[start..i].trim().to_string();
                if !seg.is_empty() {
                    stages.push((conn.clone(), seg));
                }
                conn = "&&".to_string();
                i += 1;
                start = i + 1;
            }
            b';' if !in_single && !in_double => {
                let seg = cmd[start..i].trim().to_string();
                if !seg.is_empty() {
                    stages.push((conn.clone(), seg));
                }
                conn = ";".to_string();
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    let tail = cmd[start..].trim().to_string();
    if !tail.is_empty() {
        stages.push((conn, tail));
    }
    stages
}

pub(crate) fn split_words_simple(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_s = false;
    let mut in_d = false;
    for ch in s.chars() {
        match ch {
            '\'' if !in_d => {
                in_s = !in_s;
                cur.push(ch);
            }
            '"' if !in_s => {
                in_d = !in_d;
                cur.push(ch);
            }
            ' ' | '\t' if !in_s && !in_d => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}
