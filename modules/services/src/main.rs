//! `services`: a native IntentShell module for systemd (Linux) and launchd (macOS).
//!
//! Provides one command, `svc`: list services, show the failed ones, status,
//! logs, and start/stop/restart/enable/disable (also `restart --failed`).
//! It only shells out to `systemctl`/`journalctl` or `launchctl`/`log`/`id`, so
//! it needs no crates. Tests replace those tools with stubs through
//! `SVC_SYSTEMCTL`, `SVC_JOURNALCTL`, `SVC_LAUNCHCTL`, `SVC_LOG`, `SVC_ID`
//! and pick the backend with `SVC_BACKEND=systemd|launchd`.

use std::process::{Command, Stdio};

const MANIFEST: &str = "description: Services: failed units, logs and restarts on systemd and launchd\nversion: 0.8.0\ncommand: svc\n";

const HELP: &str = "svc: manage systemd (Linux) and launchd (macOS) services

  svc [list] [FILTER] [--failed|--running] [--json]   list services
  svc failed [--json] [--check]                        failed services (--check: exit 1 if any)
  svc status NAME                                      detailed status
  svc logs NAME [-n LINES] [--since WHEN] [-f]         recent log lines (-f follows)
  svc start|stop|restart|enable|disable NAME           change a service
  svc restart --failed [--dry-run]                     restart every failed service

Options: --user (systemd user units), --system (launchd system domain),
         --json (machine readable output).
NAME may omit '.service' on systemd, and may be a unique part of the label on launchd.
Changing system services usually needs root: run the command with sudo.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Systemd,
    Launchd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Service {
    name: String,
    /// systemd load state, or "loaded" on launchd.
    load: String,
    /// "active", "failed", "inactive" ... (launchd: "active" when running).
    active: String,
    /// systemd sub state, or "running"/"idle"/"failed" on launchd.
    sub: String,
    description: String,
}

impl Service {
    fn failed(&self) -> bool {
        self.active == "failed" || self.sub == "failed"
    }
    fn running(&self) -> bool {
        self.sub == "running"
    }
}

/// Parse `systemctl list-units --plain --no-legend` / `--failed` output.
fn parse_systemd(text: &str) -> Vec<Service> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line
            .trim_start_matches(|c: char| c == '●' || c == '*' || c == '×' || c.is_whitespace());
        let mut it = line.split_whitespace();
        let (Some(name), Some(load), Some(active), Some(sub)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        if !name.contains('.') {
            continue;
        }
        out.push(Service {
            name: name.to_string(),
            load: load.to_string(),
            active: active.to_string(),
            sub: sub.to_string(),
            description: it.collect::<Vec<_>>().join(" "),
        });
    }
    out
}

/// Parse `launchctl list` output: `PID<TAB>Status<TAB>Label`, `-` for no PID.
fn parse_launchd(text: &str) -> Vec<Service> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(pid), Some(status), Some(label)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        if pid == "PID" {
            continue;
        }
        let Ok(code) = status.parse::<i32>() else {
            continue;
        };
        let (active, sub) = if pid != "-" {
            ("active", "running")
        } else if code != 0 && code != -9 && code != -15 {
            // launchd reports a signal as a negative status. TERM is a normal
            // stop, and macOS ends idle jobs with KILL all the time.
            ("failed", "failed")
        } else {
            ("inactive", "idle")
        };
        out.push(Service {
            name: label.to_string(),
            load: "loaded".into(),
            active: active.into(),
            sub: sub.into(),
            description: if pid == "-" && code != 0 {
                format!("last exit status {code}")
            } else {
                String::new()
            },
        });
    }
    out
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn render_json(list: &[Service]) -> String {
    let items: Vec<String> = list
        .iter()
        .map(|s| {
            format!(
                "{{\"name\":{},\"load\":{},\"active\":{},\"sub\":{},\"description\":{}}}",
                json_str(&s.name),
                json_str(&s.load),
                json_str(&s.active),
                json_str(&s.sub),
                json_str(&s.description)
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

fn render_table(list: &[Service]) -> String {
    let head = ["SERVICE", "LOAD", "ACTIVE", "SUB", "DESCRIPTION"];
    let rows: Vec<[&str; 5]> = list
        .iter()
        .map(|s| [&*s.name, &*s.load, &*s.active, &*s.sub, &*s.description])
        .collect();
    let mut w = head.map(str::len);
    for r in &rows {
        for i in 0..5 {
            w[i] = w[i].max(r[i].chars().count());
        }
    }
    let line = |r: &[&str; 5]| {
        let mut s = String::new();
        for i in 0..4 {
            s.push_str(&format!("{:<width$}  ", r[i], width = w[i]));
        }
        s.push_str(r[4]);
        s.trim_end().to_string()
    };
    let mut out = vec![line(&head)];
    out.extend(rows.iter().map(line));
    out.join("\n")
}

fn tool(var: &str, default: &str) -> String {
    std::env::var(var)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn backend() -> Backend {
    match std::env::var("SVC_BACKEND").as_deref() {
        Ok("systemd") => Backend::Systemd,
        Ok("launchd") => Backend::Launchd,
        _ if cfg!(target_os = "macos") => Backend::Launchd,
        _ => Backend::Systemd,
    }
}

/// Run a tool and capture stdout; Err carries a message.
fn capture(prog: &str, args: &[String]) -> Result<String, String> {
    let out = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("{prog}: {e}"))?;
    // systemctl --failed and friends may exit non-zero with useful output.
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() && text.trim().is_empty() {
        return Err(format!("{prog} failed ({})", out.status));
    }
    Ok(text)
}

/// Run a tool with inherited stdio and return its exit status.
fn passthrough(prog: &str, args: &[String]) -> i32 {
    match Command::new(prog).args(args).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("svc: {prog}: {e}");
            127
        }
    }
}

fn strs(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[derive(Default)]
struct Opts {
    json: bool,
    failed: bool,
    running: bool,
    user: bool,
    system: bool,
    follow: bool,
    check: bool,
    dry_run: bool,
    lines: Option<String>,
    since: Option<String>,
    rest: Vec<String>,
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut value = |name: &str| -> Result<String, String> {
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a {
            "--json" => o.json = true,
            "--failed" => o.failed = true,
            "--running" => o.running = true,
            "--user" => o.user = true,
            "--system" => o.system = true,
            "-f" | "--follow" => o.follow = true,
            "--check" => o.check = true,
            "--dry-run" => o.dry_run = true,
            "-n" | "--lines" => {
                let v = value(a)?;
                if v.parse::<u32>().is_err() {
                    return Err(format!("{a}: '{v}' is not a number"));
                }
                o.lines = Some(v);
            }
            "--since" => o.since = Some(value(a)?),
            _ if a.starts_with('-') && a.len() > 1 => return Err(format!("unknown option {a}")),
            _ => o.rest.push(a.to_string()),
        }
        i += 1;
    }
    Ok(o)
}

fn list_services(b: Backend, o: &Opts) -> Result<Vec<Service>, String> {
    match b {
        Backend::Systemd => {
            let mut a = strs(&[
                "list-units",
                "--type=service",
                "--all",
                "--plain",
                "--no-legend",
                "--no-pager",
            ]);
            if o.user {
                a.insert(0, "--user".into());
            }
            Ok(parse_systemd(&capture(
                &tool("SVC_SYSTEMCTL", "systemctl"),
                &a,
            )?))
        }
        Backend::Launchd => Ok(parse_launchd(&capture(
            &tool("SVC_LAUNCHCTL", "launchctl"),
            &strs(&["list"]),
        )?)),
    }
}

/// Turn what the user typed into a service name the backend understands.
fn resolve(b: Backend, o: &Opts, name: &str) -> Result<String, String> {
    match b {
        Backend::Systemd => {
            let known = ["service", "socket", "timer", "target", "mount", "path"];
            let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
            Ok(if known.contains(&ext) {
                name.to_string()
            } else {
                format!("{name}.service")
            })
        }
        Backend::Launchd => {
            let all = list_services(b, o)?;
            if all.iter().any(|s| s.name == name) {
                return Ok(name.to_string());
            }
            let hits: Vec<&Service> = all.iter().filter(|s| s.name.contains(name)).collect();
            match hits.len() {
                1 => Ok(hits[0].name.clone()),
                0 => Err(format!("no service matches '{name}'")),
                _ => Err(format!(
                    "'{name}' is ambiguous: {}",
                    hits.iter()
                        .take(8)
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
        }
    }
}

fn launchd_domain(o: &Opts) -> String {
    if o.system {
        return "system".into();
    }
    let uid = capture(&tool("SVC_ID", "id"), &strs(&["-u"])).unwrap_or_default();
    format!("gui/{}", uid.trim())
}

fn cmd_list(b: Backend, o: &Opts, failed_only: bool) -> i32 {
    let mut list = match list_services(b, o) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("svc: {e}");
            return 1;
        }
    };
    if failed_only || o.failed {
        list.retain(Service::failed);
    }
    if o.running {
        list.retain(Service::running);
    }
    if let Some(f) = o.rest.first() {
        let f = f.to_lowercase();
        list.retain(|s| s.name.to_lowercase().contains(&f));
    }
    if o.json {
        println!("{}", render_json(&list));
    } else if list.is_empty() {
        println!(
            "{}",
            if failed_only {
                "no failed services"
            } else {
                "no services"
            }
        );
    } else {
        println!("{}", render_table(&list));
    }
    if o.check && !list.is_empty() {
        1
    } else {
        0
    }
}

fn cmd_status(b: Backend, o: &Opts, name: &str) -> i32 {
    let n = match resolve(b, o, name) {
        Ok(n) => n,
        Err(e) => return fail(&e),
    };
    match b {
        Backend::Systemd => {
            let mut a = strs(&["status", "--no-pager", "--full"]);
            if o.user {
                a.insert(0, "--user".into());
            }
            a.push(n);
            passthrough(&tool("SVC_SYSTEMCTL", "systemctl"), &a)
        }
        Backend::Launchd => passthrough(
            &tool("SVC_LAUNCHCTL", "launchctl"),
            &["list".to_string(), n],
        ),
    }
}

fn cmd_logs(b: Backend, o: &Opts, name: &str) -> i32 {
    let n = match resolve(b, o, name) {
        Ok(n) => n,
        Err(e) => return fail(&e),
    };
    match b {
        Backend::Systemd => {
            let mut a = strs(&["--no-pager", "-u"]);
            a.push(n);
            if o.user {
                a.insert(0, "--user".into());
            }
            a.push("-n".into());
            a.push(o.lines.clone().unwrap_or_else(|| "50".into()));
            if let Some(s) = &o.since {
                a.push("--since".into());
                a.push(s.clone());
            }
            if o.follow {
                a.push("-f".into());
            }
            passthrough(&tool("SVC_JOURNALCTL", "journalctl"), &a)
        }
        Backend::Launchd => {
            // The unified log is keyed by process name: use the label's last part.
            let proc_name = n.rsplit('.').next().unwrap_or(&n).to_string();
            let predicate = format!("process == \"{}\"", proc_name.replace('"', ""));
            let log = tool("SVC_LOG", "log");
            let mut a = vec![
                if o.follow { "stream" } else { "show" }.to_string(),
                "--style".into(),
                "compact".into(),
            ];
            if !o.follow {
                a.push("--last".into());
                a.push(o.since.clone().unwrap_or_else(|| "1h".into()));
            }
            a.push("--predicate".into());
            a.push(predicate);
            if o.follow {
                return passthrough(&log, &a);
            }
            match capture(&log, &a) {
                Ok(t) => {
                    let lines: Vec<&str> = t.lines().collect();
                    let n: usize = o
                        .lines
                        .as_deref()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(50);
                    for l in &lines[lines.len().saturating_sub(n)..] {
                        println!("{l}");
                    }
                    0
                }
                Err(e) => fail(&e),
            }
        }
    }
}

fn fail(msg: &str) -> i32 {
    eprintln!("svc: {msg}");
    1
}

/// The command line a state change runs, as program + args.
fn action_cmd(b: Backend, o: &Opts, verb: &str, name: &str) -> (String, Vec<String>) {
    match b {
        Backend::Systemd => {
            let mut a = vec![verb.to_string(), name.to_string()];
            if o.user {
                a.insert(0, "--user".into());
            }
            (tool("SVC_SYSTEMCTL", "systemctl"), a)
        }
        Backend::Launchd => {
            let target = format!("{}/{}", launchd_domain(o), name);
            let a = match verb {
                "restart" => strs(&["kickstart", "-k"]),
                "start" => strs(&["kickstart"]),
                "stop" => strs(&["kill", "SIGTERM"]),
                v => vec![v.to_string()],
            };
            let mut a = a;
            a.push(target);
            (tool("SVC_LAUNCHCTL", "launchctl"), a)
        }
    }
}

fn cmd_action(b: Backend, o: &Opts, verb: &str) -> i32 {
    if verb == "restart" && o.failed {
        let failed: Vec<Service> = match list_services(b, o) {
            Ok(l) => l.into_iter().filter(Service::failed).collect(),
            Err(e) => return fail(&e),
        };
        if failed.is_empty() {
            println!("no failed services");
            return 0;
        }
        let mut bad = 0;
        for s in &failed {
            let (p, a) = action_cmd(b, o, "restart", &s.name);
            if o.dry_run {
                println!("would run: {p} {}", a.join(" "));
            } else {
                println!("restarting {}", s.name);
                if passthrough(&p, &a) != 0 {
                    bad += 1;
                }
            }
        }
        return if bad > 0 { 1 } else { 0 };
    }
    let Some(name) = o.rest.first() else {
        return fail(&format!("{verb} needs a service name"));
    };
    let n = match resolve(b, o, name) {
        Ok(n) => n,
        Err(e) => return fail(&e),
    };
    let (p, a) = action_cmd(b, o, verb, &n);
    if o.dry_run {
        println!("would run: {p} {}", a.join(" "));
        return 0;
    }
    passthrough(&p, &a)
}

fn run(args: &[String]) -> i32 {
    // args[0] is the command name the shell invoked (`svc`).
    let args = if args.first().is_some_and(|a| a == "svc") {
        &args[1..]
    } else {
        args
    };
    let (verb, rest) = match args.first() {
        Some(v) if !v.starts_with('-') => (v.as_str(), &args[1..]),
        _ => ("list", args),
    };
    if matches!(verb, "help") || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{HELP}");
        return 0;
    }
    let o = match parse_opts(rest) {
        Ok(o) => o,
        Err(e) => return fail(&e),
    };
    let b = backend();
    let name = || {
        o.rest
            .first()
            .cloned()
            .ok_or_else(|| format!("{verb} needs a service name"))
    };
    match verb {
        "list" | "ls" => cmd_list(b, &o, false),
        "failed" => cmd_list(b, &o, true),
        "status" => name()
            .map(|n| cmd_status(b, &o, &n))
            .unwrap_or_else(|e| fail(&e)),
        "logs" | "log" => name()
            .map(|n| cmd_logs(b, &o, &n))
            .unwrap_or_else(|e| fail(&e)),
        "start" | "stop" | "restart" | "enable" | "disable" => cmd_action(b, &o, verb),
        // `svc nginx` is a shortcut for a filtered list.
        other => {
            let mut o = o;
            o.rest.insert(0, other.to_string());
            cmd_list(b, &o, false)
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--ish-manifest") {
        print!("{MANIFEST}");
        return;
    }
    std::process::exit(run(&args));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_lines_parse() {
        let t = "● foo.service loaded failed failed Foo daemon\nssh.service loaded active running OpenBSD Secure Shell server\nnoise\n";
        let v = parse_systemd(t);
        assert_eq!(v.len(), 2);
        assert!(v[0].failed() && v[0].description == "Foo daemon");
        assert!(v[1].running());
    }

    #[test]
    fn launchd_lines_parse() {
        let t = "PID\tStatus\tLabel\n123\t0\tcom.a.run\n-\t0\tcom.b.idle\n-\t78\tcom.c.bad\n";
        let v = parse_launchd(t);
        assert_eq!(v.len(), 3);
        assert!(v[0].running() && !v[1].failed() && v[2].failed());
        assert_eq!(v[2].description, "last exit status 78");
        let v = parse_launchd("-\t-9\tcom.d.idle\n-\t-15\tcom.e.stopped\n-\t-11\tcom.f.crash\n");
        assert!(!v[0].failed() && !v[1].failed() && v[2].failed());
    }

    #[test]
    fn json_escapes() {
        assert_eq!(json_str("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }

    #[test]
    fn systemd_name_gets_suffix() {
        let o = Opts::default();
        assert_eq!(
            resolve(Backend::Systemd, &o, "nginx").unwrap(),
            "nginx.service"
        );
        assert_eq!(resolve(Backend::Systemd, &o, "x.timer").unwrap(), "x.timer");
    }
}
