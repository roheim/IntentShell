use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read};

use intentshell::ansi::{init_color, paint, BOLD, BRIGHT_CYAN, BRIGHT_MAGENTA, CYAN, DIM, GREEN};
use intentshell::dryrun::dryrun_command;
use intentshell::editor::{format_prompt, read_line_interactive, ReadResult};
use intentshell::exec::eval_script;
use intentshell::explain::explain_command;
use intentshell::intent::provider_status;
use intentshell::lexer::needs_continuation;
use intentshell::shell::Shell;

fn main() {
    init_color();
    let args: Vec<String> = env::args().collect();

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
            "-c" => {
                let mut shell = Shell::new(false);
                shell.load_rc();
                if let Some(cmd) = args.get(2) {
                    if args.len() > 3 {
                        shell.script_name = args[3].clone();
                        shell.positional_args = args[4..].to_vec();
                    }
                    let code = eval_script(&mut shell, cmd);
                    std::process::exit(shell.should_exit.unwrap_or(code));
                } else {
                    eprintln!("intentshell: -c requires a command string");
                    std::process::exit(2);
                }
            }
            script_path => {
                let mut shell = Shell::new(false);
                shell.script_name = script_path.to_string();
                shell.positional_args = args[2..].to_vec();
                shell.load_rc();
                match fs::read_to_string(script_path) {
                    Ok(content) => {
                        let code = eval_script(&mut shell, &content);
                        std::process::exit(shell.should_exit.unwrap_or(code));
                    }
                    Err(e) => {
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
        shell.load_rc();
        let mut input = String::new();
        let _ = io::stdin().read_to_string(&mut input);
        let code = eval_script(&mut shell, &input);
        std::process::exit(shell.should_exit.unwrap_or(code));
    }

    // Interactive REPL
    let mut shell = Shell::new(true);
    shell.load_rc();
    ignore_sigint_in_shell();
    print_banner(&shell);

    let mut buffer = String::new();
    loop {
        let finished = shell.reap_jobs();
        for job in finished {
            println!("{} [{}] done  {}", paint("✓", GREEN), job.id, job.command);
        }

        let prompt = if buffer.is_empty() {
            format_prompt(&shell)
        } else {
            paint("··· ❯ ", DIM)
        };

        match read_line_interactive(&shell, &prompt, !buffer.is_empty()) {
            ReadResult::Line(line) => {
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
                let code = eval_script(&mut shell, trimmed);
                shell.last_command = trimmed.to_string();
                shell.history.push(trimmed, &cwd_str, code);

                if let Some(exit_code) = shell.should_exit {
                    std::process::exit(exit_code);
                }
            }
            ReadResult::Interrupted => {
                buffer.clear();
            }
            ReadResult::Eof => {
                println!("{}", paint("bye ✦", DIM));
                break;
            }
        }
    }
}

fn ignore_sigint_in_shell() {
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
}

fn print_banner(shell: &Shell) {
    let st = provider_status(shell);
    let snap = if shell.config.auto_snapshot { "ON" } else { "OFF" };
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
        "{} {} — An intent-aware, snapshot-safe shell for macOS and Linux\n",
        paint("ish (IntentShell)", &format!("{BOLD}{BRIGHT_CYAN}")),
        env!("CARGO_PKG_VERSION")
    );
    println!("USAGE:");
    println!("  ish                       Start interactive shell");
    println!("  ish -c \"<command>\"        Execute a command string");
    println!("  ish <script.ish>          Execute an IntentShell script");
    println!("  ish --explain <cmd>       Explain a command without running it");
    println!("  ish --dry-run <cmd>       Preview filesystem impact without running it");
    println!("  ish --version             Show version");
}
