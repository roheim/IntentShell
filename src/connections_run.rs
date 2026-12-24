//! `conn run`: one command on several named SSH connections at once, with the
//! results in one table. See `docs/src/connections.md`.
//!
//! Each server gets its own `ssh` process. They never ask for anything
//! (`BatchMode`), because several prompts at once could not be answered.

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::ansi::{paint, strip_ansi, BOLD, CYAN, DIM, YELLOW};
use crate::connections::{expand_home, load, Connection, Connections};
use crate::risk::{assess_remote, RiskLevel};
use crate::shell::Shell;
use crate::table::Table;

const USAGE: &str = "usage: conn run NAME|@GROUP|@all... [-j N] [--timeout SECS] [--yes] [--json] -- COMMAND\n  The `--` before the command is required.";
const DEFAULT_JOBS: usize = 10;
/// Output kept per server; the rest is read and dropped.
const MAX_OUTPUT: usize = 1024 * 1024;
/// The group of all SSH connections.
const ALL: &str = "all";

/// The names in a `groups =` value, separated by spaces or commas.
pub fn group_names(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|g| !g.is_empty())
}

/// Check a `groups =` value.
pub fn check_groups(value: &str) -> Result<(), String> {
    for g in group_names(value) {
        if g == ALL {
            return Err("the group 'all' always exists; pick another name".into());
        }
        if !crate::connections::valid_name(g) {
            return Err(format!("invalid group name '{g}'"));
        }
    }
    Ok(())
}

/// Quote a word for a POSIX shell, if it needs it.
fn sh_quote(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The line the remote shell gets. One word is a shell line of its own, such
/// as `'cd /srv && ls'`; several words arrive there as the same words.
pub fn remote_line(words: &[String]) -> String {
    match words {
        [line] => line.clone(),
        _ => words
            .iter()
            .map(|w| sh_quote(w))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    targets: Vec<String>,
    command: String,
    jobs: usize,
    timeout: Option<Duration>,
    yes: bool,
    json: bool,
}

/// Parse what follows `conn run`.
fn parse_args(args: &[String]) -> Result<Options, String> {
    let split = args.iter().position(|a| a == "--").ok_or(USAGE)?;
    let mut o = Options {
        jobs: DEFAULT_JOBS,
        command: remote_line(&args[split + 1..]),
        ..Options::default()
    };
    if o.command.trim().is_empty() {
        return Err(USAGE.into());
    }
    let mut words = args[..split].iter();
    while let Some(word) = words.next() {
        let (name, inline) = match word.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ => (word.as_str(), None),
        };
        let mut number = || -> Result<u64, String> {
            inline
                .clone()
                .or_else(|| words.next().cloned())
                .and_then(|v| v.parse().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("{name} needs a number above 0"))
        };
        match name {
            "-j" | "--jobs" => o.jobs = usize::try_from(number()?).unwrap_or(usize::MAX),
            "--timeout" => o.timeout = Some(Duration::from_secs(number()?)),
            "-y" | "--yes" if inline.is_none() => o.yes = true,
            "--json" if inline.is_none() => o.json = true,
            _ if name.starts_with('-') => return Err(format!("unknown option '{word}'\n{USAGE}")),
            _ => o.targets.push(word.clone()),
        }
    }
    if o.targets.is_empty() {
        return Err(USAGE.into());
    }
    Ok(o)
}

/// The connections that names and `@groups` stand for, each once, in the
/// order given. Anything unknown is an error, so nothing runs on a typo.
fn resolve<'a>(all: &'a Connections, targets: &[String]) -> Result<Vec<&'a Connection>, String> {
    let mut out: Vec<&Connection> = Vec::new();
    for target in targets {
        let found: Vec<&Connection> = if let Some(group) = target.strip_prefix('@') {
            all.iter()
                .filter(|c| c.kind == "ssh")
                .filter(|c| {
                    group == ALL || group_names(c.get("groups").unwrap_or("")).any(|g| g == group)
                })
                .collect()
        } else {
            let name = target.strip_prefix("ssh.").unwrap_or(target);
            all.find("ssh", name).into_iter().collect()
        };
        if found.is_empty() {
            return Err(match target.strip_prefix('@') {
                Some(ALL) => "there are no SSH connections (see: conn add ssh.NAME)".into(),
                Some(g) => {
                    format!("no SSH connection is in group '{g}' (add `groups = {g}` to some)")
                }
                None => format!("no ssh connection named '{target}' (see: conn list ssh)"),
            });
        }
        for c in found {
            if c.get("host").is_none() {
                return Err(format!("ssh.{} has no host", c.name));
            }
            if !out.iter().any(|o| o.name == c.name) {
                out.push(c);
            }
        }
    }
    Ok(out)
}

/// A setting of the `ssh` module, so that both use the same program and files.
fn setting(shell: &Shell, name: &str) -> Option<String> {
    shell
        .vars
        .get(name)
        .cloned()
        .or_else(|| std::env::var(name).ok())
        .filter(|v| !v.is_empty())
}

/// Does an `ssh` configuration have a `Host` entry with exactly this name?
fn has_host(config: &str, name: &str) -> bool {
    config.lines().any(|line| {
        let mut words = line
            .split(|c: char| c.is_whitespace() || c == '=')
            .filter(|w| !w.is_empty());
        words.next().is_some_and(|k| k.eq_ignore_ascii_case("host"))
            && words.any(|w| w.trim_matches('"') == name)
    })
}

/// The `ssh` command lines, one per connection, without the remote command.
/// As with `sshx connect`, the user's own connection wins over
/// `~/.ssh/config`, which wins over a system-wide connection.
fn ssh_commands(shell: &Shell, servers: &[&Connection]) -> Vec<Vec<String>> {
    let own_dir = setting(shell, "SSHX_DIR").map(PathBuf::from);
    let config = own_dir
        .clone()
        .unwrap_or_else(|| expand_home("~/.ssh"))
        .join("config");
    let config_text = std::fs::read_to_string(&config).unwrap_or_default();
    let program = setting(shell, "SSHX_SSH").unwrap_or_else(|| "ssh".into());
    servers
        .iter()
        .map(|c| {
            let mut args: Vec<String> = [
                program.as_str(),
                "-n",
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ClearAllForwardings=yes",
            ]
            .map(String::from)
            .to_vec();
            if own_dir.is_some() && config.exists() {
                args.extend(["-F".into(), config.display().to_string()]);
            }
            if !c.user_defined && has_host(&config_text, &c.name) {
                args.push(c.name.clone());
                return args;
            }
            for (flag, key) in [
                ("-l", "user"),
                ("-p", "port"),
                ("-i", "key"),
                ("-J", "jump"),
            ] {
                if let Some(v) = c.get(key) {
                    let v = match key {
                        "key" => expand_home(v).display().to_string(),
                        _ => v.to_string(),
                    };
                    args.extend([flag.to_string(), v]);
                }
            }
            args.push(c.get("host").unwrap_or(&c.name).to_string());
            args
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Exit(i32),
    TimedOut,
    Interrupted,
    NotStarted,
}

struct Outcome {
    end: End,
    time: Duration,
    output: String,
}

/// Read a pipe on a thread of its own into a shared, bounded buffer.
fn collect(mut pipe: impl Read + Send + 'static) -> (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>) {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let shared = Arc::clone(&buffer);
    let (done, wait) = mpsc::channel();
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            if let Ok(mut b) = shared.lock() {
                let room = MAX_OUTPUT.saturating_sub(b.len());
                b.extend_from_slice(&chunk[..n.min(room)]);
            }
        }
        let _ = done.send(());
    });
    (buffer, wait)
}

/// What a server sent, safe to put in a table: no escape sequences or other
/// control characters that could move the cursor.
fn clean(bytes: &[u8]) -> String {
    strip_ansi(&String::from_utf8_lossy(bytes))
        .replace('\t', "    ")
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn run_one(args: &[String], timeout: Option<Duration>) -> Outcome {
    let start = Instant::now();
    let mut command = Command::new(&args[0]);
    command
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::sys::restore_sigint_in_child(&mut command);
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Outcome {
                end: End::Exit(127),
                time: start.elapsed(),
                output: format!("cannot run {}: {e}", args[0]),
            }
        }
    };
    let readers = [
        child.stdout.take().map(collect),
        child.stderr.take().map(collect),
    ];
    let end = loop {
        match child.try_wait() {
            Ok(Some(_)) if crate::sys::interrupted() => break End::Interrupted,
            Ok(Some(status)) => break End::Exit(crate::sys::exit_status_code(status)),
            Ok(None) => {
                let late = timeout.is_some_and(|t| start.elapsed() >= t);
                if late || crate::sys::interrupted() {
                    let _ = child.kill();
                    let _ = child.wait();
                    break if late {
                        End::TimedOut
                    } else {
                        End::Interrupted
                    };
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => break End::Exit(1),
        }
    };
    let time = start.elapsed();
    let mut parts = Vec::new();
    for (buffer, done) in readers.into_iter().flatten() {
        // A shared connection left open by `ControlPersist` can hold the pipe
        // for much longer than the command ran.
        let _ = done.recv_timeout(Duration::from_secs(1));
        let Ok(bytes) = buffer.lock() else { continue };
        let mut text = clean(&bytes);
        if bytes.len() >= MAX_OUTPUT {
            text.push_str("\n(output cut at 1 MB)");
        }
        if !text.is_empty() {
            parts.push(text);
        }
    }
    Outcome {
        end,
        time,
        output: parts.join("\n"),
    }
}

/// Run every command line, at most `jobs` at a time. `progress` gets the
/// number finished. The results are in the order of the command lines.
fn run_all(
    commands: &[Vec<String>],
    jobs: usize,
    timeout: Option<Duration>,
    mut progress: impl FnMut(usize),
) -> Vec<Outcome> {
    let next = AtomicUsize::new(0);
    let mut results: Vec<Option<Outcome>> = commands.iter().map(|_| None).collect();
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        for _ in 0..jobs.min(commands.len()) {
            let (tx, next) = (tx.clone(), &next);
            scope.spawn(move || {
                while !crate::sys::interrupted() {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(args) = commands.get(i) else { break };
                    let _ = tx.send((i, run_one(args, timeout)));
                }
            });
        }
        drop(tx);
        for (finished, (i, outcome)) in rx.into_iter().enumerate() {
            results[i] = Some(outcome);
            progress(finished + 1);
        }
    });
    results
        .into_iter()
        .map(|r| {
            r.unwrap_or(Outcome {
                end: End::NotStarted,
                time: Duration::ZERO,
                output: String::new(),
            })
        })
        .collect()
}

fn table(servers: &[&Connection], outcomes: &[Outcome]) -> Table {
    let mut t = Table::new(vec!["Server", "Result", "Status", "Time", "Output"]);
    t.max_width = 100;
    for (c, o) in servers.iter().zip(outcomes) {
        let (result, status) = match o.end {
            End::Exit(0) => ("ok", "0".to_string()),
            // What `ssh` itself exits with when it cannot connect or log in.
            End::Exit(255) => ("no connection", "255".to_string()),
            End::Exit(n) => ("failed", n.to_string()),
            End::TimedOut => ("timed out", "-".to_string()),
            End::Interrupted => ("interrupted", "-".to_string()),
            End::NotStarted => ("not started", "-".to_string()),
        };
        let seconds = o.time.as_secs_f64();
        t.add_row(vec![
            c.name.clone(),
            result.to_string(),
            status,
            format!("{seconds:.1}s"),
            o.output.clone(),
        ]);
        t.set_exact(3, seconds);
    }
    t
}

/// `1 server: web1` or `3 servers: web1, web2, web3`.
fn describe(servers: &[&Connection]) -> String {
    let names: Vec<&str> = servers.iter().map(|c| c.name.as_str()).collect();
    let s = if names.len() == 1 { "" } else { "s" };
    format!("{} server{s}: {}", names.len(), names.join(", "))
}

/// Ask before anything that may change the servers. `Err` is the exit status.
fn confirm(shell: &Shell, servers: &[&Connection], command: &str) -> Result<(), i32> {
    let risk = assess_remote(command);
    if risk.level == RiskLevel::Safe {
        return Ok(());
    }
    if !shell.config.interactive {
        // A script has nobody to ask. As elsewhere it runs what it says, but
        // a dangerous command on other machines has to be meant.
        if risk.level == RiskLevel::Dangerous {
            errln!(
                "conn: this is dangerous and would run on {}\n  {command}",
                describe(servers)
            );
            for r in &risk.reasons {
                errln!("  - {r}");
            }
            errln!("Nothing was run. Add --yes before the `--` to run it from a script.");
            return Err(1);
        }
        return Ok(());
    }
    errln!(
        "{}  Run on {}",
        risk.level.badge(),
        paint(&describe(servers), BOLD)
    );
    errln!("  {command}");
    for r in &risk.reasons {
        errln!("  {} {}", paint("!", YELLOW), paint(r, YELLOW));
    }
    err!("{} ", paint("Run it? [y/N] ›", BOLD));
    crate::ioctx::flush();
    let mut answer = String::new();
    let read = crate::ioctx::read_line(&mut answer);
    if read.is_ok() && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        return Ok(());
    }
    errln!("{}", paint("Nothing was run.", DIM));
    Err(1)
}

/// `conn run ...`; `args` is what follows `run`. The status is 0 if the
/// command succeeded everywhere, 1 if not, 130 after Ctrl-C.
pub fn cmd(shell: &mut Shell, args: &[String]) -> i32 {
    let options = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            errln!("conn: {e}");
            return 2;
        }
    };
    if crate::ioctx::stdin_redirected() {
        errln!("conn: run passes no input to the servers; put it in the command");
        return 2;
    }
    let all = match load(shell.system_dir.as_deref(), &shell.intentshell_home) {
        Ok(all) => all,
        Err(e) => {
            errln!("conn: {e}");
            return 1;
        }
    };
    let servers = match resolve(&all, &options.targets) {
        Ok(s) => s,
        Err(e) => {
            errln!("conn: {e}");
            return 1;
        }
    };
    if !options.yes {
        if let Err(status) = confirm(shell, &servers, &options.command) {
            return status;
        }
    }

    let mut commands = ssh_commands(shell, &servers);
    for c in &mut commands {
        c.push(options.command.clone());
    }
    let interactive = shell.config.interactive;
    let show = interactive && std::io::stderr().is_terminal();
    let total = servers.len();
    let progress = |done: usize| {
        if show {
            // Rewritten in place, and gone when the table comes.
            let text = if done < total {
                paint(&format!("{done} of {total} servers done"), DIM)
            } else {
                String::new()
            };
            err!("\r\x1b[K{text}");
        }
    };
    progress(0);
    crate::ioctx::flush();
    // In a script, Ctrl-C ends the shell and every `ssh` with it.
    if interactive {
        crate::sys::watch_interrupt();
    }
    let outcomes = run_all(&commands, options.jobs, options.timeout, progress);
    let interrupted = interactive && crate::sys::interrupted();
    if interactive {
        crate::sys::unwatch_interrupt();
    }
    if show {
        err!("\r\x1b[K");
    }
    table(&servers, &outcomes).emit(options.json);
    if interrupted {
        130
    } else {
        i32::from(outcomes.iter().any(|o| o.end != End::Exit(0)))
    }
}

/// What `dryrun` says about `conn run`; `args` is what follows `run`.
pub fn preview(shell: &Shell, args: &[String]) -> String {
    let result = parse_args(args).and_then(|o| {
        let all = load(shell.system_dir.as_deref(), &shell.intentshell_home)?;
        let servers = resolve(&all, &o.targets)?;
        Ok(format!(
            "  {} Would run on {}\n      {}\n",
            paint("→", CYAN),
            describe(&servers),
            paint(&o.command, BOLD)
        ))
    });
    result.unwrap_or_else(|e| format!("  {} conn run: {e}\n", paint("✗", YELLOW)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn arguments() {
        let o = parse_args(&words("@web db -j 3 --timeout=5 --json -- df -h")).unwrap();
        assert_eq!(o.targets, ["@web", "db"]);
        assert_eq!((o.jobs, o.json, o.yes), (3, true, false));
        assert_eq!(o.timeout, Some(Duration::from_secs(5)));
        assert_eq!(o.command, "df -h");
        // Options after `--` belong to the command.
        assert!(!parse_args(&words("a -- x --yes")).unwrap().yes);
        for bad in [
            "a uptime",
            "a --",
            "-- uptime",
            "a -j 0 -- x",
            "a --nope -- x",
        ] {
            assert!(parse_args(&words(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn words_arrive_as_they_are() {
        let line = |w: &[&str]| remote_line(&w.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(line(&["cd /srv && ls"]), "cd /srv && ls");
        assert_eq!(line(&["rm", "my file"]), "rm 'my file'");
        assert_eq!(line(&["echo", "it's", ""]), "echo 'it'\\''s' ''");
    }

    #[test]
    fn output_cannot_control_the_terminal() {
        assert_eq!(clean(b"\x1b[2Ja\tb\r\n\x07c\x1b]0;x\n\n"), "a    b\nc]0;x");
    }

    #[test]
    fn host_entries() {
        let config = "Host *\nHost other web\n  HostName = db\n";
        assert!(has_host(config, "web"));
        assert!(!has_host(config, "db"));
    }
}
