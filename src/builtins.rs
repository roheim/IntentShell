use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use crate::ansi::{paint, BOLD, BRIGHT_CYAN, BRIGHT_GREEN, BRIGHT_MAGENTA, CYAN, DIM, GREEN, RED, YELLOW};
use crate::dryrun::dryrun_command;
use crate::explain::explain_command;
use crate::intent::{handle_intent_interactive, provider_status};
use crate::shell::Shell;
use crate::snapshot::TxKind;
use crate::table::{format_bytes, format_relative_time, Table};

const BUILTINS: &[&str] = &[
    "cd", "pwd", "echo", "printf", "export", "set", "unset", "alias", "unalias",
    "type", "which", "source", ".", "exit", "true", "false", "test", "[",
    "jobs", "fg", "bg", "read", "shift",
    // IntentShell-native commands
    "explain", "dryrun", "plan", "snap", "undo", "tx", "ai", "history", "help", "intentshell",
    // Structured table builtins
    "files", "procs", "disk", "env",
];

pub fn all_builtins() -> &'static [&'static str] {
    BUILTINS
}

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.contains(&name)
}

pub fn run_builtin(shell: &mut Shell, name: &str, args: &[String]) -> i32 {
    match name {
        "cd" => cmd_cd(shell, args),
        "pwd" => {
            println!("{}", shell.cwd().display());
            0
        }
        "echo" => cmd_echo(args),
        "printf" => cmd_printf(args),
        "export" => cmd_export(shell, args),
        "set" => cmd_set(shell, args),
        "unset" => {
            for a in args {
                shell.unset_var(a);
            }
            0
        }
        "alias" => cmd_alias(shell, args),
        "unalias" => {
            for a in args {
                shell.aliases.remove(a);
            }
            0
        }
        "type" | "which" => cmd_type(shell, args),
        "source" | "." => cmd_source(shell, args),
        "exit" => {
            let code = args
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(shell.last_status);
            shell.should_exit = Some(code);
            code
        }
        "true" => 0,
        "false" => 1,
        "test" | "[" => cmd_test(name, args),
        "jobs" => cmd_jobs(shell),
        "fg" => cmd_fg(shell, args),
        "bg" => {
            println!("{}", paint("Background jobs run asynchronously.", DIM));
            0
        }
        "read" => cmd_read(shell, args),
        "shift" => {
            let n = args.first().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1);
            if n <= shell.positional_args.len() {
                shell.positional_args.drain(0..n);
                0
            } else {
                1
            }
        }
        "explain" => {
            let input = args.join(" ");
            let target = if input.is_empty() {
                shell.last_command.clone()
            } else {
                input
            };
            print!("{}", explain_command(&target));
            0
        }
        "dryrun" | "plan" => {
            let input = args.join(" ");
            if input.trim().starts_with('?') {
                let q = input.trim().trim_start_matches('?').trim();
                match crate::intent::plan_intent(shell, q) {
                    Ok(p) => {
                        print!("{}", dryrun_command(shell, &p.command));
                        0
                    }
                    Err(e) => {
                        eprintln!("intentshell: {e}");
                        1
                    }
                }
            } else {
                print!("{}", dryrun_command(shell, &input));
                0
            }
        }
        "snap" => cmd_snap(shell, args),
        "undo" => cmd_undo(shell, args),
        "tx" => cmd_tx(shell, args),
        "ai" => cmd_ai(shell, args),
        "history" => cmd_history(shell, args),
        "files" => cmd_files(args),
        "procs" => cmd_procs(args),
        "disk" => cmd_disk(args),
        "env" => cmd_env(args),
        "help" => cmd_help(),
        "intentshell" => cmd_intentshell(shell, args),
        _ => 127,
    }
}

fn cmd_cd(shell: &mut Shell, args: &[String]) -> i32 {
    let target = if let Some(arg) = args.first() {
        if arg == "-" {
            match shell.prev_dir.clone() {
                Some(p) => {
                    println!("{}", p.display());
                    p
                }
                None => {
                    eprintln!("intentshell: cd: OLDPWD not set");
                    return 1;
                }
            }
        } else {
            PathBuf::from(crate::expand::expand_tilde(arg))
        }
    } else {
        match env::var_os("HOME") {
            Some(h) => PathBuf::from(h),
            None => PathBuf::from("/"),
        }
    };

    let current = shell.cwd();
    match env::set_current_dir(&target) {
        Ok(()) => {
            shell.prev_dir = Some(current);
            0
        }
        Err(e) => {
            eprintln!("intentshell: cd: {}: {e}", target.display());
            1
        }
    }
}

fn cmd_echo(args: &[String]) -> i32 {
    let mut no_newline = false;
    let mut interpret_escapes = false;
    let mut start = 0;
    while start < args.len() {
        match args[start].as_str() {
            "-n" => {
                no_newline = true;
                start += 1;
            }
            "-e" => {
                interpret_escapes = true;
                start += 1;
            }
            "-ne" | "-en" => {
                no_newline = true;
                interpret_escapes = true;
                start += 1;
            }
            _ => break,
        }
    }
    let joined = args[start..].join(" ");
    let out = if interpret_escapes {
        unescape(&joined)
    } else {
        joined
    };
    if no_newline {
        print!("{out}");
    } else {
        println!("{out}");
    }
    0
}

fn cmd_printf(args: &[String]) -> i32 {
    if let Some(fmt) = args.first() {
        let mut out = unescape(fmt);
        let mut arg_idx = 1;
        while let Some(pos) = out.find("%s") {
            let replacement = args.get(arg_idx).map(|s| s.as_str()).unwrap_or("");
            out.replace_range(pos..pos + 2, replacement);
            arg_idx += 1;
        }
        print!("{out}");
    }
    0
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('0') => out.push('\0'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn cmd_export(shell: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() {
        for (k, v) in env::vars() {
            println!("{k}={v}");
        }
        return 0;
    }
    for a in args {
        if let Some((k, v)) = a.split_once('=') {
            shell.export_var(k, Some(v));
        } else {
            shell.export_var(a, None);
        }
    }
    0
}

fn cmd_set(shell: &mut Shell, args: &[String]) -> i32 {
    // Support: set x = value  OR  set x=value  OR  set
    if args.is_empty() {
        let mut keys: Vec<_> = shell.vars.keys().cloned().collect();
        keys.sort();
        for k in keys {
            println!("{k}={}", shell.vars[&k]);
        }
        return 0;
    }
    if args.len() >= 3 && args[1] == "=" {
        let val = args[2..].join(" ");
        shell.set_var(&args[0], &val);
        return 0;
    }
    for a in args {
        if let Some((k, v)) = a.split_once('=') {
            shell.set_var(k, v);
        }
    }
    0
}

fn cmd_alias(shell: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() {
        let mut keys: Vec<_> = shell.aliases.keys().cloned().collect();
        keys.sort();
        for k in keys {
            println!("alias {k}='{}'", shell.aliases[&k]);
        }
        return 0;
    }
    for a in args {
        if let Some((k, v)) = a.split_once('=') {
            shell.aliases.insert(k.to_string(), v.to_string());
        } else if let Some(val) = shell.aliases.get(a) {
            println!("alias {a}='{val}'");
        } else {
            eprintln!("intentshell: alias: {a}: not found");
            return 1;
        }
    }
    0
}

fn cmd_type(shell: &Shell, args: &[String]) -> i32 {
    let mut status = 0;
    for a in args {
        if let Some(al) = shell.aliases.get(a) {
            println!("{a} is aliased to '{al}'");
        } else if shell.functions.contains_key(a) {
            println!("{a} is a shell function");
        } else if is_builtin(a) {
            println!("{a} is a IntentShell builtin");
        } else if let Some(p) = Shell::find_executable(a) {
            println!("{}", p.display());
        } else {
            eprintln!("{a}: not found");
            status = 1;
        }
    }
    status
}

fn cmd_source(shell: &mut Shell, args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("intentshell: source: missing filename");
        return 1;
    };
    let expanded = crate::expand::expand_tilde(path);
    match fs::read_to_string(&expanded) {
        Ok(content) => crate::exec::eval_script(shell, &content),
        Err(e) => {
            eprintln!("intentshell: source: {expanded}: {e}");
            1
        }
    }
}

fn cmd_test(name: &str, args: &[String]) -> i32 {
    let mut slice = args;
    if name == "[" {
        if slice.last().map(|s| s.as_str()) == Some("]") {
            slice = &slice[..slice.len() - 1];
        } else {
            eprintln!("intentshell: [: missing ']'");
            return 2;
        }
    }
    let ok = eval_test(slice);
    if ok { 0 } else { 1 }
}

fn eval_test(args: &[String]) -> bool {
    match args.len() {
        0 => false,
        1 => !args[0].is_empty(),
        2 => match args[0].as_str() {
            "!" => args[1].is_empty(),
            "-e" => PathBuf::from(&args[1]).exists(),
            "-f" => PathBuf::from(&args[1]).is_file(),
            "-d" => PathBuf::from(&args[1]).is_dir(),
            "-z" => args[1].is_empty(),
            "-n" => !args[1].is_empty(),
            "-s" => fs::metadata(&args[1]).map(|m| m.len() > 0).unwrap_or(false),
            "-L" => fs::symlink_metadata(&args[1]).map(|m| m.file_type().is_symlink()).unwrap_or(false),
            "-x" => fs::metadata(&args[1])
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false),
            _ => false,
        },
        3 => {
            let (a, op, b) = (&args[0], args[1].as_str(), &args[2]);
            match op {
                "=" | "==" => a == b,
                "!=" => a != b,
                "-eq" => parse_num(a) == parse_num(b),
                "-ne" => parse_num(a) != parse_num(b),
                "-lt" => parse_num(a) < parse_num(b),
                "-le" => parse_num(a) <= parse_num(b),
                "-gt" => parse_num(a) > parse_num(b),
                "-ge" => parse_num(a) >= parse_num(b),
                _ => false,
            }
        }
        _ => {
            if args[0] == "!" {
                !eval_test(&args[1..])
            } else {
                false
            }
        }
    }
}

fn parse_num(s: &str) -> Option<i64> {
    s.trim().parse::<i64>().ok()
}

fn cmd_jobs(shell: &mut Shell) -> i32 {
    shell.reap_jobs();
    if shell.jobs.is_empty() {
        println!("{}", paint("No background jobs.", DIM));
        return 0;
    }
    for j in &shell.jobs {
        println!("[{}] {}  running  {}", j.id, j.pid, j.command);
    }
    0
}

fn cmd_fg(shell: &mut Shell, args: &[String]) -> i32 {
    shell.reap_jobs();
    let idx = if let Some(s) = args.first() {
        let id: usize = s.trim_start_matches('%').parse().unwrap_or(0);
        shell.jobs.iter().position(|j| j.id == id)
    } else {
        if shell.jobs.is_empty() { None } else { Some(shell.jobs.len() - 1) }
    };
    let Some(pos) = idx else {
        eprintln!("intentshell: fg: no matching job");
        return 1;
    };
    let job = shell.jobs.remove(pos);
    println!("{}", job.command);
    unsafe {
        let mut status: libc::c_int = 0;
        libc::waitpid(job.pid as libc::pid_t, &mut status, 0);
        if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            1
        }
    }
}

fn cmd_read(shell: &mut Shell, args: &[String]) -> i32 {
    let mut prompt = None;
    let mut var_name = "REPLY".to_string();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-p" && i + 1 < args.len() {
            prompt = Some(args[i + 1].clone());
            i += 2;
        } else {
            var_name = args[i].clone();
            i += 1;
        }
    }
    if let Some(p) = prompt {
        print!("{p}");
        let _ = io::stdout().flush();
    }
    let mut line = String::new();
    match io::stdin().lock().read_line(&mut line) {
        Ok(0) => 1,
        Ok(_) => {
            shell.set_var(&var_name, line.trim_end_matches(&['\n', '\r'][..]));
            0
        }
        Err(_) => 1,
    }
}

fn cmd_snap(shell: &mut Shell, args: &[String]) -> i32 {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("list");
    match sub {
        "on" => {
            shell.config.auto_snapshot = true;
            println!("{} auto-snapshot enabled", paint("●", GREEN));
            0
        }
        "off" => {
            shell.config.auto_snapshot = false;
            println!("{} auto-snapshot disabled", paint("○", YELLOW));
            0
        }
        "status" => {
            let (blobs, bytes) = shell.snapshots.total_store_size();
            let txs = shell.snapshots.list_transactions();
            println!(
                "Auto-snap: {}  |  Transactions: {}  |  Blobs: {} ({})  |  Store: {}",
                if shell.config.auto_snapshot {
                    paint("ON", GREEN)
                } else {
                    paint("OFF", YELLOW)
                },
                txs.len(),
                blobs,
                format_bytes(bytes),
                shell.snapshots.root.display()
            );
            0
        }
        "save" | "create" => {
            let label = if args.len() > 1 {
                args[1..].join(" ")
            } else {
                "manual checkpoint".to_string()
            };
            let cwd = shell.cwd();
            match shell.snapshots.capture_directory(&cwd, &label, shell.config.auto_snapshot_max_bytes) {
                Ok(tx) => {
                    println!(
                        "{} Saved snapshot {} ({} entries) — \"{}\"",
                        paint("✓", BRIGHT_GREEN),
                        paint(&tx.id, BOLD),
                        tx.entries.len(),
                        tx.label
                    );
                    0
                }
                Err(e) => {
                    eprintln!("{} snap save failed: {e}", paint("intentshell:", RED));
                    1
                }
            }
        }
        "list" | "ls" => {
            let json = args.iter().any(|a| a == "--json");
            let txs: Vec<_> = shell
                .snapshots
                .list_transactions()
                .into_iter()
                .filter(|t| t.kind == TxKind::Snapshot)
                .collect();
            let mut tbl = Table::new(vec!["ID", "Label", "Items", "Created", "Directory"]);
            for t in txs.iter().rev() {
                tbl.add_row(vec![
                    t.id.clone(),
                    t.label.clone(),
                    t.entries.len().to_string(),
                    format_relative_time(t.timestamp),
                    t.cwd.clone(),
                ]);
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
            } else {
                print!("{}", tbl.render());
            }
            0
        }
        "restore" => {
            let Some(id) = args.get(1) else {
                eprintln!("intentshell: snap restore <id>");
                return 1;
            };
            match shell.snapshots.restore_tx(id, false) {
                Ok((tx, restored, removed)) => {
                    println!(
                        "{} Restored {} (\"{}\"): {restored} restored, {removed} removed",
                        paint("✓", BRIGHT_GREEN),
                        paint(&tx.id, BOLD),
                        tx.label
                    );
                    0
                }
                Err(e) => {
                    eprintln!("{} {e}", paint("intentshell:", RED));
                    1
                }
            }
        }
        "drop" | "rm" | "delete" => {
            let Some(id) = args.get(1) else {
                eprintln!("intentshell: snap drop <id>");
                return 1;
            };
            match shell.snapshots.delete_tx(id) {
                Ok(()) => {
                    println!("{} Dropped {id}", paint("✓", GREEN));
                    0
                }
                Err(e) => {
                    eprintln!("intentshell: {e}");
                    1
                }
            }
        }
        _ => {
            println!("Usage: snap <save [label] | list [--json] | restore <id> | drop <id> | on | off | status>");
            1
        }
    }
}

fn cmd_undo(shell: &mut Shell, args: &[String]) -> i32 {
    let target_id = if let Some(id) = args.first() {
        id.clone()
    } else {
        match shell.snapshots.last_undoable_tx() {
            Some(tx) => tx.id,
            None => {
                println!("{}", paint("Nothing to undo.", DIM));
                return 0;
            }
        }
    };

    match shell.snapshots.restore_tx(&target_id, true) {
        Ok((tx, restored, removed)) => {
            println!(
                "{} Undid {} ({}) — {restored} restored, {removed} removed",
                paint("↺", BRIGHT_GREEN),
                paint(&tx.id, BOLD),
                paint(&tx.command, CYAN)
            );
            0
        }
        Err(e) => {
            eprintln!("{} undo failed: {e}", paint("intentshell:", RED));
            1
        }
    }
}

fn cmd_tx(shell: &mut Shell, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    if args.first().map(|s| s.as_str()) == Some("show") {
        let Some(id) = args.get(1) else {
            eprintln!("intentshell: tx show <id>");
            return 1;
        };
        match shell.snapshots.load_tx(id) {
            Ok(tx) => {
                println!(
                    "{}  {:?}  {}  {}",
                    paint(&tx.id, &format!("{BOLD}{BRIGHT_CYAN}")),
                    tx.kind,
                    if tx.undone { paint("[undone]", DIM) } else { paint("[active]", GREEN) },
                    format_relative_time(tx.timestamp)
                );
                println!("  command: {}", tx.command);
                println!("  cwd:     {}", tx.cwd);
                let mut tbl = Table::new(vec!["Kind", "Size", "Path"]);
                for e in &tx.entries {
                    tbl.add_row(vec![
                        format!("{:?}", e.kind),
                        format_bytes(e.size),
                        e.path.clone(),
                    ]);
                }
                print!("{}", tbl.render());
                return 0;
            }
            Err(e) => {
                eprintln!("intentshell: {e}");
                return 1;
            }
        }
    }

    let txs = shell.snapshots.list_transactions();
    let mut tbl = Table::new(vec!["ID", "Kind", "State", "When", "Items", "Command"]);
    for t in txs.iter().rev().take(30) {
        let state = if t.undone { "undone" } else { "active" };
        tbl.add_row(vec![
            t.id.clone(),
            format!("{:?}", t.kind),
            state.to_string(),
            format_relative_time(t.timestamp),
            t.entries.len().to_string(),
            t.command.clone(),
        ]);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
    } else {
        print!("{}", tbl.render());
    }
    0
}

fn cmd_ai(shell: &mut Shell, args: &[String]) -> i32 {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("status");
    match sub {
        "status" => {
            let st = provider_status(shell);
            println!(
                "{} active provider: {}  —  {}",
                paint("✦", BRIGHT_MAGENTA),
                paint(&st.active, &format!("{BOLD}{BRIGHT_CYAN}")),
                st.details
            );
            println!(
                "  auto-intent: {}  (toggle with `ai auto on|off`)",
                if shell.config.auto_intent { paint("ON", GREEN) } else { paint("OFF", YELLOW) }
            );
            0
        }
        "provider" => {
            if let Some(p) = args.get(1) {
                shell.config.llm_provider = p.clone();
                println!("{} LLM provider set to '{p}'", paint("✦", BRIGHT_MAGENTA));
                0
            } else {
                println!("{}", shell.config.llm_provider);
                0
            }
        }
        "model" => {
            if let Some(m) = args.get(1) {
                shell.config.llm_model = Some(m.clone());
                println!("{} LLM model set to '{m}'", paint("✦", BRIGHT_MAGENTA));
                0
            } else {
                println!("{}", shell.config.llm_model.as_deref().unwrap_or("(default)"));
                0
            }
        }
        "auto" => {
            match args.get(1).map(|s| s.as_str()) {
                Some("on") => { shell.config.auto_intent = true; println!("auto-intent ON"); 0 }
                Some("off") => { shell.config.auto_intent = false; println!("auto-intent OFF"); 0 }
                _ => { println!("{}", if shell.config.auto_intent { "on" } else { "off" }); 0 }
            }
        }
        "ask" => {
            let q = args[1..].join(" ");
            handle_intent_interactive(shell, &q)
        }
        _ => {
            println!("Usage: ai <status | provider <auto|openai|anthropic|ollama|offline> | model <name> | auto <on|off> | ask <query>>");
            1
        }
    }
}

fn cmd_history(shell: &mut Shell, args: &[String]) -> i32 {
    if args.first().map(|s| s.as_str()) == Some("clear") {
        shell.history.clear();
        println!("History cleared.");
        return 0;
    }
    let json = args.iter().any(|a| a == "--json");
    let query = args.iter().find(|a| !a.starts_with('-')).map(|s| s.as_str());
    if let Some(q) = query {
        let matches = shell.history.search_fuzzy(q);
        let mut tbl = Table::new(vec!["When", "Exit", "Command"]);
        for e in matches.into_iter().take(40) {
            tbl.add_row(vec![
                format_relative_time(e.timestamp),
                e.exit_code.to_string(),
                e.command.clone(),
            ]);
        }
        if json {
            println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
        } else {
            print!("{}", tbl.render());
        }
        return 0;
    }
    let start = shell.history.entries.len().saturating_sub(40);
    let mut tbl = Table::new(vec!["#", "When", "Exit", "Command"]);
    for (idx, e) in shell.history.entries.iter().enumerate().skip(start) {
        let code = if e.exit_code == 0 {
            paint("0", GREEN)
        } else {
            paint(&e.exit_code.to_string(), RED)
        };
        tbl.add_row(vec![
            (idx + 1).to_string(),
            format_relative_time(e.timestamp),
            code,
            e.command.clone(),
        ]);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
    } else {
        print!("{}", tbl.render());
    }
    0
}

fn cmd_files(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let show_all = args.iter().any(|a| a == "-a" || a == "--all");
    let target = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| PathBuf::from(crate::expand::expand_tilde(s)))
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let Ok(entries) = fs::read_dir(&target) else {
        eprintln!("intentshell: files: cannot read '{}'", target.display());
        return 1;
    };

    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !show_all && name.starts_with('.') {
            continue;
        }
        let meta = match fs::symlink_metadata(entry.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let ft = meta.file_type();
        let kind = if ft.is_dir() {
            "dir"
        } else if ft.is_symlink() {
            "link"
        } else {
            "file"
        };
        let styled_name = if ft.is_dir() {
            paint(&format!("{name}/"), &format!("{BOLD}{BRIGHT_CYAN}"))
        } else if ft.is_symlink() {
            paint(&name, MAGENTA)
        } else if meta.permissions().mode() & 0o111 != 0 {
            paint(&name, BRIGHT_GREEN)
        } else {
            name.clone()
        };
        let mode = format!("{:03o}", meta.permissions().mode() & 0o777);
        let size = if ft.is_dir() { "-".to_string() } else { format_bytes(meta.len()) };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        rows.push((ft.is_dir(), name, kind.to_string(), styled_name, mode, size, format_relative_time(mtime)));
    }

    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));

    let mut tbl = Table::new(vec!["Name", "Type", "Mode", "Size", "Modified"]);
    for (_, _, kind, styled_name, mode, size, mtime) in rows {
        tbl.add_row(vec![styled_name, kind, mode, size, mtime]);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
    } else {
        print!("{}", tbl.render());
    }
    0
}

fn cmd_procs(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let filter = args.iter().find(|a| !a.starts_with('-')).map(|s| s.to_lowercase());
    let output = Command::new("ps")
        .args(["-axo", "pid,pcpu,pmem,comm"])
        .output();
    let Ok(out) = output else {
        eprintln!("intentshell: procs: failed to run ps");
        return 1;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows: Vec<(f64, String, String, String, String)> = Vec::new();
    for line in text.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(cpu), Some(mem)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let cmd = parts.collect::<Vec<_>>().join(" ");
        if let Some(ref f) = filter {
            if !cmd.to_lowercase().contains(f) && !pid.contains(f) {
                continue;
            }
        }
        let cpu_f: f64 = cpu.parse().unwrap_or(0.0);
        rows.push((cpu_f, pid.to_string(), format!("{cpu}%"), format!("{mem}%"), cmd));
    }
    rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut tbl = Table::new(vec!["PID", "CPU", "MEM", "Command"]);
    for (_, pid, cpu, mem, cmd) in rows.into_iter().take(25) {
        tbl.add_row(vec![pid, cpu, mem, cmd]);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
    } else {
        print!("{}", tbl.render());
    }
    0
}

fn cmd_disk(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let output = Command::new("df").args(["-h"]).output();
    let Ok(out) = output else {
        eprintln!("intentshell: disk: failed to run df");
        return 1;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut tbl = Table::new(vec!["Filesystem", "Size", "Used", "Avail", "Use%", "Mounted"]);
    for line in text.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 6 {
            let mount = parts[parts.len() - 1];
            let use_pct = parts.iter().find(|p| p.ends_with('%')).copied().unwrap_or("-");
            tbl.add_row(vec![
                parts[0].to_string(),
                parts[1].to_string(),
                parts[2].to_string(),
                parts[3].to_string(),
                use_pct.to_string(),
                mount.to_string(),
            ]);
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
    } else {
        print!("{}", tbl.render());
    }
    0
}

fn cmd_env(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let filter = args.iter().find(|a| !a.starts_with('-')).map(|s| s.to_lowercase());
    let mut pairs: Vec<(String, String)> = env::vars().collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    let mut tbl = Table::new(vec!["Variable", "Value"]);
    for (k, v) in pairs {
        if let Some(ref f) = filter {
            if !k.to_lowercase().contains(f) && !v.to_lowercase().contains(f) {
                continue;
            }
        }
        let val = if k.contains("KEY") || k.contains("TOKEN") || k.contains("SECRET") || k.contains("PASS") {
            "••••••••".to_string()
        } else {
            v
        };
        tbl.add_row(vec![k, val]);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default());
    } else {
        print!("{}", tbl.render());
    }
    0
}

fn cmd_intentshell(shell: &Shell, args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        Some("version") | Some("-v") | Some("--version") => {
            println!("intentshell {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => {
            let (blobs, bytes) = shell.snapshots.total_store_size();
            let st = provider_status(shell);
            println!(
                "{} {}  ({})",
                paint("IntentShell", &format!("{BOLD}{BRIGHT_MAGENTA}")),
                env!("CARGO_PKG_VERSION"),
                if cfg!(target_os = "macos") { "macOS" } else { "Linux" }
            );
            println!("  home:         {}", shell.intentshell_home.display());
            println!("  auto-snap:    {} ({} blobs, {})", if shell.config.auto_snapshot { "ON" } else { "OFF" }, blobs, format_bytes(bytes));
            println!("  intent:       {} ({})", st.active, st.details);
            println!("  history:      {} entries", shell.history.entries.len());
            0
        }
    }
}

fn cmd_help() -> i32 {
    println!("{}", paint("IntentShell — Intent-Aware, Snapshot-Safe Shell", &format!("{BOLD}{BRIGHT_MAGENTA}")));
    println!("{}", paint("────────────────────────────────────────────────────────", DIM));
    println!("  {} <query>           Plan & run natural language (e.g. `? find large rs files`)", paint("?", BRIGHT_MAGENTA));
    println!("  {} <cmd>       Explain any command, pipeline, flags, and safety risks", paint("explain", BRIGHT_CYAN));
    println!("  {} <cmd>        Preview filesystem impact without touching disk", paint("dryrun", BRIGHT_CYAN));
    println!("  {} [id]           Roll back last auto-snapshotted file transaction", paint("undo", BRIGHT_GREEN));
    println!("  {} <subcmd>       Snapshots: save [label], list, restore <id>, drop <id>, on/off", paint("snap", BRIGHT_GREEN));
    println!("  {} [show <id>]      Inspect recorded filesystem transactions (--json)", paint("tx", BRIGHT_GREEN));
    println!("  {} <subcmd>         AI planner: status, provider, model, auto, ask", paint("ai", BRIGHT_MAGENTA));
    println!("  {} [query]     Search command history (--json, clear)", paint("history", CYAN));
    println!("  {} [-a] [--json] Structured directory listing (aliased as `ll`)", paint("files", CYAN));
    println!("  {} [filter]      Structured process table (--json)", paint("procs", CYAN));
    println!("  {} [--json]       Structured disk space overview", paint("disk", CYAN));
    println!("  {} [filter]        Structured environment table (masks secrets)", paint("env", CYAN));
    println!("  {}                IntentShell diagnostics & configuration summary", paint("intentshell", CYAN));
    println!();
    println!("{}", paint("REPL Shortcuts:", BOLD));
    println!("  Tab               Context-aware completion (paths, PATH, git, intentshell)");
    println!("  Right / Ctrl+F    Accept ghost autosuggestion from history");
    println!("  Ctrl+R            Interactive fuzzy history search");
    println!("  Ctrl+X / Alt+E    Explain current command line without running");
    println!("  Up / Down         Prefix-aware history navigation");
    println!("  Ctrl+A / Ctrl+E   Jump to start / end of line");
    println!("  Ctrl+W / K / U    Delete word / to end / to start");
    println!("  Ctrl+L / C / D    Clear screen / cancel line / exit");
    0
}

use crate::ansi::MAGENTA;
