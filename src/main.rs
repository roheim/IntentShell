use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::Path;

use intentshell::ansi::{init_color, paint, BOLD, BRIGHT_CYAN, BRIGHT_MAGENTA, CYAN, DIM, GREEN};
use intentshell::dryrun::dryrun_command;
use intentshell::editor::{format_prompt, read_line_interactive, ReadResult};
use intentshell::exec::eval_script;
use intentshell::explain::explain_command;
use intentshell::intent::provider_status;
use intentshell::lexer::needs_continuation;
use intentshell::logging;
use intentshell::rc::{RcOptions, RcStatus};
use intentshell::shell::Shell;

fn main() {
    intentshell::sys::init_terminal();
    init_color();
    let (rc_opts, args) = match parse_rc_flags(env::args().collect()) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("intentshell: {msg}");
            std::process::exit(2);
        }
    };

    if args.len() > 1 {
        match args[1].as_str() {
            "-v" | "--version" => {
                println!("intentshell {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" => {
                print_cli_help();
                return;
            }
            "--explain" => {
                let cmd = args[2..].join(" ");
                print!("{}", explain_command(&cmd));
                return;
            }
            "--dry-run" => {
                let mut shell = Shell::new(false);
                let cmd = args[2..].join(" ");
                print!("{}", dryrun_command(&mut shell, &cmd));
                return;
            }
            "check" => {
                std::process::exit(intentshell::check::run(&args[2..], rc_opts.norc));
            }
            option if option == intentshell::copy::OPTION => {
                // Another `ish` asks for a copy of itself (see `copy`).
                let text = args.get(2).map(|f| intentshell::copy::receive(f.as_ref()));
                let Some(Ok(text)) = text else {
                    std::process::exit(2);
                };
                let mut shell = Shell::new(false);
                shell.subshell_depth = 1;
                shell.pid = args.get(3).and_then(|p| p.parse().ok()).unwrap_or(0);
                let code = eval_script(&mut shell, &text);
                let code = shell.should_exit.unwrap_or(code);
                let code = intentshell::exec::run_exit_trap(&mut shell, code);
                std::process::exit(code);
            }
            "-c" => {
                let mut shell = Shell::new(false);
                start_logging(&mut shell, &rc_opts);
                if let Some(cmd) = args.get(2) {
                    if args.len() > 3 {
                        shell.script_name = args[3].clone();
                        shell.positional_args = args[4..].to_vec();
                    }
                    let cwd = shell.cwd();
                    let code = eval_script(&mut shell, cmd);
                    {
                        let code = shell.should_exit.unwrap_or(code);
                        log_command(&shell, "run mode=command", cmd, &cwd, code);
                        finish(&mut shell, code);
                    }
                } else {
                    eprintln!("intentshell: -c requires a command string");
                    std::process::exit(2);
                }
            }
            script_path => {
                let mut shell = Shell::new(false);
                shell.script_name = script_path.to_string();
                shell.calls.enter("main", script_path, 0);
                shell.positional_args = args[2..].to_vec();
                start_logging(&mut shell, &rc_opts);
                match fs::read_to_string(script_path) {
                    Ok(content) => {
                        let cwd = shell.cwd();
                        let code = eval_script(&mut shell, &content);
                        {
                            let code = shell.should_exit.unwrap_or(code);
                            let line = args[1..].join(" ");
                            log_command(&shell, "run mode=script", &line, &cwd, code);
                            finish(&mut shell, code);
                        }
                    }
                    Err(e) => {
                        let msg = format!("{script_path}: {e}");
                        logging::write(&shell.intentshell_home, "error", &msg);
                        eprintln!("intentshell: {script_path}: {e}");
                        std::process::exit(127);
                    }
                }
            }
        }
    }

    // Non-interactive stdin piped into intentshell
    if !io::stdin().is_terminal() {
        let mut shell = Shell::new(false);
        start_logging(&mut shell, &rc_opts);
        let mut input = String::new();
        let _ = io::stdin().read_to_string(&mut input);
        let cwd = shell.cwd();
        let code = eval_script(&mut shell, &input);
        {
            let code = shell.should_exit.unwrap_or(code);
            log_command(&shell, "run mode=stdin", &input, &cwd, code);
            finish(&mut shell, code);
        }
    }

    // Interactive REPL
    let mut shell = Shell::new(true);
    start_logging(&mut shell, &rc_opts);
    logging::write(&shell.intentshell_home, "info", "session start");
    intentshell::sys::ignore_sigint_in_shell();
    intentshell::sys::start_job_control();
    shell.options.monitor = intentshell::sys::job_control();
    print_banner(&shell);

    let mut buffer = String::new();
    // Leaving with stopped jobs takes asking twice.
    let mut warned = false;
    loop {
        for news in intentshell::jobs::news(&mut shell) {
            println!("{news}");
        }

        let prompt = if buffer.is_empty() {
            intentshell::hooks::run(&mut shell, "prompt", &[]);
            format_prompt(&shell)
        } else {
            paint("··· ❯ ", DIM)
        };

        match read_line_interactive(&mut shell, &prompt, !buffer.is_empty()) {
            ReadResult::Line(mut line) => {
                if shell.options.histexpand {
                    match expand_history(&mut shell, &line) {
                        Some(expanded) => line = expanded,
                        None => {
                            buffer.clear();
                            continue;
                        }
                    }
                }
                if !buffer.is_empty() {
                    buffer.push('\n');
                }
                buffer.push_str(&line);

                if needs_continuation(&buffer) && !buffer.trim_start().starts_with('?') {
                    continue;
                }

                let full = std::mem::take(&mut buffer);
                let trimmed = full.trim();
                if trimmed.is_empty() {
                    continue;
                }

                let cwd_str = shell.cwd().to_string_lossy().to_string();
                intentshell::hooks::run(&mut shell, "preexec", &[trimmed.to_string()]);
                // A trap for INT sees Ctrl-C itself.
                let watch = !shell.traps.contains_key("INT");
                if watch {
                    intentshell::sys::watch_interrupt();
                }
                let mut code = eval_script(&mut shell, trimmed);
                if watch && intentshell::sys::interrupted() {
                    code = 130;
                    shell.last_status = code;
                }
                intentshell::sys::unwatch_interrupt(shell.traps.contains_key("INT"));
                shell.return_signal = None;
                intentshell::hooks::run(
                    &mut shell,
                    "postexec",
                    &[trimmed.to_string(), code.to_string()],
                );
                shell.last_command = trimmed.to_string();
                let entry = shell.history_text.take();
                let entry = entry.as_deref().unwrap_or(trimmed);
                if shell.options.records() {
                    shell.history.push(entry, &cwd_str, code);
                }
                log_command(&shell, "command", trimmed, cwd_str.as_ref(), code);

                if shell.should_exit.is_some() && stay_for_stopped_jobs(&shell, warned) {
                    shell.should_exit = None;
                    warned = true;
                } else if trimmed != "jobs" {
                    warned = false;
                }
                if shell.options.onecmd {
                    shell.should_exit.get_or_insert(code);
                }
                if let Some(exit_code) = shell.should_exit {
                    log_session_end(&shell, exit_code);
                    finish(&mut shell, exit_code);
                }
            }
            ReadResult::Interrupted => {
                buffer.clear();
            }
            ReadResult::Eof if shell.options.ignoreeof => {
                eprintln!("Use `exit` to leave the shell.");
            }
            ReadResult::Eof => {
                if stay_for_stopped_jobs(&shell, warned) {
                    warned = true;
                    continue;
                }
                println!("{}", paint("bye ✦", DIM));
                let status = shell.last_status.to_string();
                intentshell::hooks::run(&mut shell, "exit", &[status]);
                log_session_end(&shell, shell.last_status);
                break;
            }
        }
    }
}

/// `set -H`: the line with `!!` and the like replaced, which is shown. `None` if
/// there is nothing to run.
fn expand_history(shell: &mut Shell, line: &str) -> Option<String> {
    let commands: Vec<&str> = shell.history.commands().collect();
    match intentshell::histexp::expand(line, &commands) {
        Ok(None) => Some(line.to_string()),
        Ok(Some(expanded)) => {
            println!("{}", expanded.text);
            if expanded.only_print {
                let cwd = shell.cwd().to_string_lossy().to_string();
                shell.history.push(&expanded.text, &cwd, 0);
                return None;
            }
            Some(expanded.text)
        }
        Err(message) => {
            eprintln!("intentshell: {message}");
            shell.last_status = 1;
            None
        }
    }
}

fn stay_for_stopped_jobs(shell: &Shell, warned: bool) -> bool {
    let stay = !warned && shell.jobs.iter().any(|j| j.stopped);
    if stay {
        eprintln!("intentshell: there are stopped jobs (see `jobs`); exit again to leave them");
    }
    stay
}

/// Load the startup files, then set up the log (which they may turn off).
fn start_logging(shell: &mut Shell, opts: &RcOptions) {
    shell.load_rc_with(opts);
    logging::setup_rotation(&shell.intentshell_home);
    for entry in &shell.rc_report {
        if let RcStatus::Failed(code) = entry.status {
            let msg = format!("startup file {} status={code}", entry.path.display());
            logging::write(&shell.intentshell_home, "warn", &msg);
        }
    }
}

fn log_command(shell: &Shell, what: &str, command: &str, cwd: &Path, status: i32) {
    let msg = logging::command_message(what, command, cwd, status);
    logging::write(&shell.intentshell_home, "info", &msg);
}

fn log_session_end(shell: &Shell, status: i32) {
    let msg = format!("session end status={status}");
    logging::write(&shell.intentshell_home, "info", &msg);
}

/// Fire the `exit` hooks, then leave with `code`.
fn finish(shell: &mut Shell, code: i32) -> ! {
    let code = intentshell::exec::run_exit_trap(shell, code);
    shell.should_exit = None;
    intentshell::hooks::run(shell, "exit", &[code.to_string()]);
    std::process::exit(code);
}

/// Pull the startup-file flags (`--norc`, `--rcfile FILE`, `--login`/`-l`) off
/// the front of the argument list; everything after them is left untouched.
fn parse_rc_flags(args: Vec<String>) -> Result<(RcOptions, Vec<String>), String> {
    let mut opts = RcOptions {
        // `login` and terminal emulators mark a login shell with `-ish`.
        login: args[0].starts_with('-'),
        system_profile: cfg!(unix).then(|| "/etc/profile".into()),
        ..Default::default()
    };
    let mut rest = vec![args[0].clone()];
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--norc" => opts.norc = true,
            "--login" | "-l" => opts.login = true,
            "--sh" => opts.sh = true,
            "--rcfile" => {
                i += 1;
                let Some(f) = args.get(i) else {
                    return Err("--rcfile requires a file name".to_string());
                };
                opts.rcfile = Some(f.into());
            }
            a if a.starts_with("--rcfile=") => opts.rcfile = Some(a["--rcfile=".len()..].into()),
            _ => break,
        }
        i += 1;
    }
    rest.extend(args[i..].iter().cloned());
    Ok((opts, rest))
}

fn print_banner(shell: &Shell) {
    let st = provider_status(shell);
    let snap = if shell.config.auto_snapshot {
        "ON"
    } else {
        "OFF"
    };
    println!(
        "{} {}  {}  {}  {}",
        paint("✦ IntentShell", &format!("{BOLD}{BRIGHT_MAGENTA}")),
        paint(env!("CARGO_PKG_VERSION"), DIM),
        paint(&format!("intent: {}", st.active), CYAN),
        paint(&format!("auto-snap: {snap}"), GREEN),
        paint("type `help` or `? <goal>`", DIM),
    );
}

fn print_cli_help() {
    println!(
        "{} {} — An intent-aware, snapshot-safe shell for macOS, Linux and Windows\n",
        paint("ish (IntentShell)", &format!("{BOLD}{BRIGHT_CYAN}")),
        env!("CARGO_PKG_VERSION")
    );
    println!("USAGE:");
    println!("  ish                       Start interactive shell");
    println!("  ish -c \"<command>\"        Execute a command string");
    println!("  ish <script.ish>          Execute an IntentShell script");
    println!("  ish --explain <cmd>       Explain a command without running it");
    println!("  ish --dry-run <cmd>       Preview filesystem impact without running it");
    println!("  ish check <script.ish>    Find mistakes in a script without running it");
    println!("  ish --version             Show version");
    println!();
    println!("STARTUP FILES (flags go before -c / the script):");
    println!("  --norc                    Read no startup files");
    println!("  --rcfile <file>           Use <file> instead of ~/.ishrc");
    println!("  -l, --login               Also read the profile files (interactive)");
    println!("  --sh                      Follow sh: split variables into words (set -o sh)");
    println!("  Inside ish, `rc` shows which files were considered and loaded.");
    println!();
    println!("LOG:");
    println!(
        "  $INTENTSHELL_HOME/logs/ish.log, rotated by logrotate (INTENTSHELL_LOG=off to disable)"
    );
}
