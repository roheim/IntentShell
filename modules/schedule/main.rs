//! `sched`: a native IntentShell module for cron jobs and systemd timers.
//!
//! Reads the user's crontab, `/etc/crontab`, `/etc/cron.d` and systemd timers;
//! changes only the user's own crontab and user timers it created itself.
//! `SCHEDULE_ETC` replaces `/etc`, and `SCHEDULE_NOW` the clock, in tests.

#[path = "../modcommon/lib.rs"]
mod common;
mod expr;

use common::*;
use expr::{Expr, Moment};
use std::path::{Path, PathBuf};

const VERSION: &str = "0.8.0";
const DESCRIPTION: &str = "Scheduled jobs: list, add and check cron jobs and systemd timers";

const HELP: &str = "\
sched - cron jobs and systemd timers

  sched list [--mine] [--json] [FILTER]   every job, with its next run
  sched check [--json]                    find jobs that cannot work or have failed
  sched explain 'WHEN' [-n N]             a schedule in words, and its next N (5) runs
  sched add 'WHEN' COMMAND [--name NAME]  add a job to your crontab
  sched add --timer --name NAME 'WHEN' COMMAND
                                          make a systemd user timer instead
  sched test JOB                          run a cron job now, with cron's environment
  sched off JOB, sched on JOB             pause and resume a cron job
  sched rm JOB [-y]                       remove a job of yours
  sched restore [-y]                      put back the crontab from before the last change

WHEN is a cron schedule ('30 2 * * *', '*/5 9-17 * * mon-fri', '@daily').
JOB is a name, or an ID that `sched list` shows. Quote COMMAND if it has
redirections or pipes. The old crontab is saved before each change.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(match args.first().map(String::as_str) {
        Some("--ish-manifest") => {
            println!(
                "description: {DESCRIPTION}\nversion: {VERSION}\ncommand: sched\ninfo: schedule"
            );
            0
        }
        Some("--ish-info") => info(),
        Some("sched") => finish("sched", dispatch(&args[1..])),
        _ => {
            eprintln!("ish-module-schedule: run it through IntentShell: module load schedule");
            2
        }
    });
}

fn dispatch(args: &[String]) -> Outcome {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    if matches!(sub, "help" | "-h" | "--help") {
        print!("{HELP}");
        return Ok(0);
    }
    let rest = Args::new(&args[1..]);
    match sub {
        "list" | "ls" => cmd_list(rest),
        "check" => cmd_check(rest),
        "explain" | "next" => cmd_explain(rest),
        "add" => cmd_add(rest),
        "test" | "run" => cmd_test(rest),
        "off" => cmd_switch(rest, false),
        "on" => cmd_switch(rest, true),
        "rm" | "remove" => cmd_rm(rest),
        "restore" => cmd_restore(rest),
        other => Err(format!("unknown command '{other}' (try: sched help)")),
    }
}

fn info() -> i32 {
    let mine = my_crontab()
        .map(|t| parse_crontab(&t, "crontab", false))
        .unwrap_or_default();
    println!("crontab_jobs={}", mine.iter().filter(|j| j.on).count());
    println!("system_jobs={}", system_jobs().len());
    println!("timers={}", timers().len());
    0
}

/// Local wall-clock time, from `date` so that the time zone is the system's.
fn now() -> Moment {
    env_var("SCHEDULE_NOW")
        .or_else(|| capture(&["date", "+%Y-%m-%d %H:%M"]).ok())
        .and_then(|s| Moment::parse(&s))
        .unwrap_or(Moment {
            year: 1970,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
        })
}

fn etc() -> PathBuf {
    PathBuf::from(env_var("SCHEDULE_ETC").unwrap_or_else(|| "/etc".into()))
}

// ---------------------------------------------------------------- crontab --

/// Marks a comment line that names the job below it.
const NAME_MARK: &str = "# sched: ";
/// In front of a paused job's line.
const OFF_MARK: &str = "#off# ";

#[derive(Clone, Debug, PartialEq)]
struct Job {
    id: String,
    source: String,
    /// Line number in its file, from 1.
    line: usize,
    when: String,
    user: String,
    command: String,
    on: bool,
}

/// Split `fields` leading words off a line, keeping the rest as it is.
fn split_fields(line: &str, fields: usize) -> Option<(Vec<&str>, &str)> {
    let mut rest = line.trim_start();
    let mut v = vec![];
    for _ in 0..fields {
        let end = rest.find(char::is_whitespace)?;
        v.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some((v, rest))
}

/// `NAME=value`, as opposed to a job.
fn is_setting(line: &str) -> bool {
    line.split_once('=').is_some_and(|(k, _)| {
        let k = k.trim().trim_matches(['"', '\'']);
        !k.is_empty()
            && !k.starts_with(|c: char| c.is_ascii_digit())
            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The jobs in a crontab. System files have a user name before the command.
/// Lines that are not a job at all come back with an empty command.
fn parse_crontab(text: &str, source: &str, with_user: bool) -> Vec<Job> {
    let mut jobs = vec![];
    let mut name: Option<String> = None;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if let Some(n) = line.strip_prefix(NAME_MARK) {
            name = Some(n.trim().to_string());
            continue;
        }
        let (line, on) = match line.strip_prefix(OFF_MARK) {
            Some(l) => (l, false),
            None => (line, true),
        };
        if line.is_empty() || line.starts_with('#') || is_setting(line) {
            name = None;
            continue;
        }
        let time_fields = if line.starts_with('@') { 1 } else { 5 };
        let split = split_fields(line, time_fields + usize::from(with_user));
        let (when, user, command) = match split {
            Some((f, cmd)) => (
                f[..time_fields].join(" "),
                if with_user {
                    f[time_fields].to_string()
                } else {
                    String::new()
                },
                cmd.to_string(),
            ),
            None => (line.to_string(), String::new(), String::new()),
        };
        jobs.push(Job {
            id: name.take().unwrap_or_else(|| (i + 1).to_string()),
            source: source.to_string(),
            line: i + 1,
            when,
            user,
            command,
            on,
        });
    }
    jobs
}

/// The user's crontab; an absent one is empty.
fn my_crontab() -> Result<String, String> {
    if !have("crontab") {
        return Ok(String::new());
    }
    let c = output(&["crontab", "-l"])?;
    if c.code == 0 {
        return Ok(c.out);
    }
    if c.err.contains("no crontab") {
        Ok(String::new())
    } else {
        Err(c.err.trim().to_string())
    }
}

fn backup_file() -> Result<PathBuf, String> {
    Ok(state_dir("schedule")?.join("crontab.before"))
}

/// Save the old crontab, then install the new one.
fn install_crontab(old: &str, new: &str) -> Result<(), String> {
    let b = backup_file()?;
    write_private(&b, old).map_err(|e| format!("{}: {e}", b.display()))?;
    feed(&["crontab", "-"], new)
}

/// A crontab can hold passwords, so the copy is readable only by its owner.
fn write_private(p: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(p)?.write_all(text.as_bytes())
}

/// Files of `/etc/cron.d` and `/etc/crontab` with their content.
fn system_files() -> Vec<(PathBuf, String)> {
    let mut paths = vec![etc().join("crontab")];
    let mut more: Vec<PathBuf> = std::fs::read_dir(etc().join("cron.d"))
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    more.retain(|p| !file_name(p).starts_with('.'));
    more.sort();
    paths.extend(more);
    paths
        .into_iter()
        .filter_map(|p| std::fs::read_to_string(&p).ok().map(|t| (p, t)))
        .collect()
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn system_jobs() -> Vec<Job> {
    system_files()
        .iter()
        .flat_map(|(p, t)| parse_crontab(t, &p.display().to_string(), true))
        .collect()
}

// ----------------------------------------------------------------- timers --

#[derive(Debug, Default, PartialEq)]
struct Timer {
    name: String,
    scope: &'static str,
    active: String,
    next: String,
    last: String,
    unit: String,
    result: String,
    loaded: String,
}

/// `systemctl show` output: blocks of KEY=VALUE separated by empty lines.
fn parse_blocks(text: &str) -> Vec<std::collections::HashMap<String, String>> {
    text.split("\n\n")
        .map(|b| {
            b.lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<std::collections::HashMap<_, _>>()
        })
        .filter(|m| !m.is_empty())
        .collect()
}

fn timers_of(scope: &'static str) -> Vec<Timer> {
    let mut base = vec!["systemctl"];
    if scope == "user" {
        base.push("--user");
    }
    let show = |what: &[&str]| -> Vec<_> {
        let mut a = base.clone();
        a.push("show");
        a.extend_from_slice(what);
        capture(&a).map(|t| parse_blocks(&t)).unwrap_or_default()
    };
    let mut list: Vec<Timer> = show(&[
        "*.timer",
        "--property=Id,ActiveState,NextElapseUSecRealtime,LastTriggerUSec,Unit",
    ])
    .into_iter()
    .map(|mut m| {
        let mut take = |k: &str| m.remove(k).unwrap_or_default();
        Timer {
            name: take("Id"),
            scope,
            active: take("ActiveState"),
            next: take("NextElapseUSecRealtime"),
            last: take("LastTriggerUSec"),
            unit: take("Unit"),
            ..Timer::default()
        }
    })
    .filter(|t| !t.name.is_empty())
    .collect();
    if list.is_empty() {
        return list;
    }
    // How the service that each timer starts did the last time.
    let units: Vec<String> = list.iter().map(|t| t.unit.clone()).collect();
    let mut ask: Vec<&str> = units
        .iter()
        .map(String::as_str)
        .filter(|u| !u.is_empty())
        .collect();
    ask.push("--property=Id,Result,LoadState");
    let results = show(&ask);
    for t in &mut list {
        if let Some(m) = results.iter().find(|m| m.get("Id") == Some(&t.unit)) {
            t.result = m.get("Result").cloned().unwrap_or_default();
            t.loaded = m.get("LoadState").cloned().unwrap_or_default();
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

fn timers() -> Vec<Timer> {
    if !have("systemctl") {
        return vec![];
    }
    let mut v = timers_of("user");
    v.extend(timers_of("system"));
    v
}

// ------------------------------------------------------------------- list --

fn next_text(when: &str, from: Moment) -> String {
    match Expr::parse(when) {
        Err(_) if when.contains('~') => "at a random time".into(),
        Err(_) => "invalid schedule".into(),
        Ok(Expr::Reboot) => "at startup".into(),
        Ok(e) => e
            .next(from, 1)
            .first()
            .map_or("never".into(), |m| m.to_string()),
    }
}

fn cmd_list(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let mine = a.flag(&["--mine"]);
    let filter = a.at_most_one("FILTER")?;
    let from = now();
    let mut jobs = parse_crontab(&my_crontab()?, "crontab", false);
    if !mine {
        jobs.extend(system_jobs());
    }
    let mut rows: Vec<Vec<String>> = jobs
        .iter()
        .map(|j| {
            vec![
                j.id.clone(),
                j.source.clone(),
                j.when.clone(),
                if j.on {
                    next_text(&j.when, from)
                } else {
                    "off".into()
                },
                j.user.clone(),
                j.command.clone(),
            ]
        })
        .collect();
    let scopes: &[&str] = if mine { &["user"] } else { &["user", "system"] };
    for t in timers().iter().filter(|t| scopes.contains(&t.scope)) {
        rows.push(vec![
            t.name.clone(),
            format!("{} timer", t.scope),
            String::new(),
            match (t.active.as_str(), t.next.as_str()) {
                ("active", "") => "relative to the last run".into(),
                ("active", n) => n.to_string(),
                _ => "off".into(),
            },
            String::new(),
            t.unit.clone(),
        ]);
    }
    rows.retain(|r| matches(r, filter.as_deref()));
    show(
        &["id", "source", "schedule", "next", "user", "command"],
        &rows,
        json,
    );
    Ok(0)
}

fn cmd_explain(mut a: Args) -> Outcome {
    let n = a.number::<usize>(&["-n"])?.unwrap_or(5);
    let words = a.rest()?;
    if words.is_empty() {
        return Err("usage: sched explain 'WHEN' [-n N]".into());
    }
    let e = Expr::parse(&words.join(" "))?;
    println!("{}", e.english());
    if e == Expr::Reboot {
        return Ok(0);
    }
    let runs = e.next(now(), n.max(1));
    if runs.is_empty() {
        println!("  never: no date matches");
        return Ok(1);
    }
    for r in runs {
        println!("  {r}");
    }
    Ok(0)
}

// ------------------------------------------------------------------ check --

/// What is wrong with a job, and whether that is certain to break it.
fn job_problems(j: &Job, from: Moment, path: &str) -> Vec<String> {
    let mut v = vec![];
    match Expr::parse(&j.when) {
        // `0~30` is a random minute in cronie: valid, but nothing to work out.
        Err(_) if j.when.contains('~') => {}
        Err(e) => {
            v.push(format!("the schedule is not valid: {e}"));
            return v;
        }
        Ok(e) => {
            if e != Expr::Reboot && e.next(from, 1).is_empty() {
                v.push("it never runs: no date matches the schedule".into());
            }
            if e.either_day() {
                v.push(format!(
                    "both day fields are set, so it runs when either matches: {}",
                    e.english()
                ));
            }
        }
    }
    if j.command.is_empty() {
        v.push("there is no command".into());
        return v;
    }
    if unescaped_percent(&j.command) {
        v.push("an unescaped % ends the command in cron: write \\%".into());
    }
    if let Some(p) = missing_program(&j.command, path) {
        v.push(p);
    }
    v
}

fn unescaped_percent(cmd: &str) -> bool {
    cmd.char_indices()
        .any(|(i, c)| c == '%' && !cmd[..i].ends_with('\\'))
}

/// The first word of a command, when it plainly names a program that is absent.
/// Anything the shell would interpret is left alone rather than guessed at.
fn missing_program(cmd: &str, path: &str) -> Option<String> {
    const SHELL_WORDS: [&str; 24] = [
        "[", "[[", ".", ":", "!", "{", "case", "cd", "command", "echo", "eval", "exec", "export",
        "for", "if", "set", "source", "test", "true", "ulimit", "umask", "until", "wait", "while",
    ];
    let word = cmd
        .split_whitespace()
        .find(|w| !is_setting(w))?
        .trim_end_matches(';');
    let plain = word
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._+-[".contains(c));
    if !plain
        || SHELL_WORDS.contains(&word)
        || cmd.contains(['"', '\'']) && cmd.starts_with(is_quote)
    {
        return None;
    }
    if word.starts_with('/') {
        let p = Path::new(word);
        return if !p.exists() {
            Some(format!("{word} does not exist"))
        } else if !is_executable(p) {
            Some(format!("{word} is not executable"))
        } else {
            None
        };
    }
    if word.contains('/') {
        return None; // relative to the home directory of whoever runs it
    }
    let found = path
        .split(':')
        .any(|d| is_executable(&Path::new(d).join(word)));
    (!found).then(|| format!("'{word}' is not on cron's PATH ({path}): use its full path"))
}

fn is_quote(c: char) -> bool {
    c == '"' || c == '\''
}

/// The PATH a crontab sets for its jobs, or cron's default.
fn crontab_path(text: &str, default: &str) -> String {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("PATH"))
        .filter_map(|l| l.trim_start().strip_prefix('='))
        .next_back()
        .map(|v| v.trim().trim_matches(is_quote).to_string())
        .unwrap_or_else(|| default.to_string())
}

const CRON_PATH: &str = "/usr/bin:/bin";

fn cmd_check(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    a.rest()?;
    let from = now();
    let mut rows: Vec<Vec<String>> = vec![];
    let mut checked = 0;
    let mut add = |src: &str, id: &str, p: String| rows.push(vec![src.into(), id.into(), p]);

    let mine = my_crontab()?;
    let path = crontab_path(&mine, CRON_PATH);
    for j in parse_crontab(&mine, "crontab", false)
        .iter()
        .filter(|j| j.on)
    {
        checked += 1;
        for p in job_problems(j, from, &path) {
            add("crontab", &j.id, p);
        }
    }
    let debian = etc().join("debian_version").exists();
    for (file, text) in system_files() {
        let src = file.display().to_string();
        // Debian's cron reads only names without a dot; others have no such rule.
        if debian && file.parent().is_some_and(|p| p.ends_with("cron.d")) {
            let n = file_name(&file);
            if !n
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                add(&src, "", format!("cron skips files named like '{n}'"));
                continue;
            }
        }
        if !text.is_empty() && !text.ends_with('\n') {
            add(
                &src,
                "",
                "the last line has no newline, so cron ignores it".into(),
            );
        }
        let path = crontab_path(&text, CRON_PATH);
        for j in parse_crontab(&text, &src, true).iter().filter(|j| j.on) {
            checked += 1;
            for p in job_problems(j, from, &path) {
                add(&src, &j.id, p);
            }
        }
    }
    for (file, problem) in periodic_problems(debian) {
        add(&file.display().to_string(), "", problem.into());
    }
    for t in timers() {
        checked += 1;
        let src = format!("{} timer", t.scope);
        if t.loaded == "not-found" {
            add(&src, &t.name, format!("{} does not exist", t.unit));
        } else if !matches!(t.result.as_str(), "" | "success") {
            add(
                &src,
                &t.name,
                format!("{} failed at its last run ({})", t.unit, t.result),
            );
        }
    }
    if json || !rows.is_empty() {
        show(&["source", "id", "problem"], &rows, json);
    } else {
        println!("{checked} jobs checked, no problems found");
    }
    Ok(i32::from(!rows.is_empty()))
}

/// Scripts in `/etc/cron.daily` and its siblings that will be passed over.
fn periodic_problems(debian: bool) -> Vec<(PathBuf, &'static str)> {
    let mut v = vec![];
    for period in ["hourly", "daily", "weekly", "monthly"] {
        let Ok(dir) = std::fs::read_dir(etc().join(format!("cron.{period}"))) else {
            continue;
        };
        for p in dir.flatten().map(|e| e.path()).filter(|p| p.is_file()) {
            let n = file_name(&p);
            if n.starts_with('.') || n.contains(".dpkg-") || n.contains(".rpm") {
                continue;
            }
            if debian && n.contains('.') {
                v.push((p, "it is skipped, because its name has a dot in it"));
            } else if !is_executable(&p) {
                v.push((p, "it is skipped, because it is not executable"));
            }
        }
    }
    v.sort();
    v
}

// --------------------------------------------------------------- changing --

fn valid_name(n: &str) -> bool {
    n.starts_with(|c: char| c.is_ascii_alphabetic())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn cmd_add(mut a: Args) -> Outcome {
    // Options come first or between WHEN and the command's words; `--` ends them.
    let timer = a.flag(&["--timer"]);
    let name = a.value(&["--name"])?;
    if let Some(n) = &name {
        if !valid_name(n) {
            return Err(format!(
                "'{n}' is not a usable name (letters, digits, - and _)"
            ));
        }
    }
    let words = a
        .rest()
        .map_err(|e| format!("{e} (quote the command, or put -- before it, to give it options)"))?;
    let [when, command @ ..] = &words[..] else {
        return Err("usage: sched add 'WHEN' COMMAND [--name NAME]".into());
    };
    let command = command.join(" ");
    if command.trim().is_empty() {
        return Err("usage: sched add 'WHEN' COMMAND [--name NAME]".into());
    }
    if command.contains('\n') || when.contains('\n') {
        return Err("a job is a single line".into());
    }
    if timer {
        let name = name.ok_or("--timer needs --name NAME")?;
        return add_timer(&name, when, &command);
    }
    if !have("crontab") {
        return Err("crontab is not installed (install cron, or use --timer)".into());
    }
    let e = Expr::parse(when)?;
    let when = when.split_whitespace().collect::<Vec<_>>().join(" ");
    let from = now();
    if e != Expr::Reboot && e.next(from, 1).is_empty() {
        return Err("no date matches this schedule, so it would never run".into());
    }
    let old = my_crontab()?;
    let jobs = parse_crontab(&old, "crontab", false);
    if let Some(n) = &name {
        if jobs.iter().any(|j| j.id == *n) {
            return Err(format!("there is already a job named '{n}'"));
        }
    }
    let command = escape_percent(&command);
    if jobs.iter().any(|j| j.when == when && j.command == command) {
        return Err("the same job is already in your crontab".into());
    }
    let mut new = old.clone();
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    if let Some(n) = &name {
        new.push_str(&format!("{NAME_MARK}{n}\n"));
    }
    let line = format!("{when} {command}");
    new.push_str(&format!("{line}\n"));
    install_crontab(&old, &new)?;
    println!("added: {line}");
    println!("runs {}; next: {}", e.english(), next_text(&when, from));
    if let Some(p) = missing_program(&command, &crontab_path(&new, CRON_PATH)) {
        println!("warning: {p}");
    }
    fire("sched:added", &[name.unwrap_or_default(), line]);
    Ok(0)
}

/// `%` means a newline in a crontab; the user meant the character.
fn escape_percent(cmd: &str) -> String {
    let mut s = String::new();
    for c in cmd.chars() {
        if c == '%' && !s.ends_with('\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// The user's crontab and the job in it called `id`.
fn my_job(a: Args, usage: &str) -> Result<(String, Job), String> {
    let id = a
        .at_most_one("JOB")?
        .ok_or_else(|| format!("usage: {usage}"))?;
    let text = my_crontab()?;
    match parse_crontab(&text, "crontab", false)
        .into_iter()
        .find(|j| j.id == id)
    {
        Some(j) => Ok((text, j)),
        None => Err(format!(
            "no job '{id}' in your crontab (see: sched list --mine)"
        )),
    }
}

fn cmd_switch(a: Args, on: bool) -> Outcome {
    let (old, j) = my_job(a, if on { "sched on JOB" } else { "sched off JOB" })?;
    if j.on == on {
        println!("'{}' is already {}", j.id, if on { "on" } else { "off" });
        return Ok(0);
    }
    let new: String = old
        .lines()
        .enumerate()
        .map(|(i, l)| match (i + 1 == j.line, on) {
            (false, _) => format!("{l}\n"),
            (true, false) => format!("{OFF_MARK}{l}\n"),
            (true, true) => format!("{}\n", l.trim_start().trim_start_matches(OFF_MARK)),
        })
        .collect();
    install_crontab(&old, &new)?;
    println!(
        "{}: {} {}",
        if on { "on" } else { "off" },
        j.when,
        j.command
    );
    Ok(0)
}

fn cmd_rm(mut a: Args) -> Outcome {
    let yes = a.flag(&["-y", "--yes"]);
    let id = a.at_most_one("JOB")?.ok_or("usage: sched rm JOB [-y]")?;
    if let Some(files) = own_timer(&id)? {
        return remove_timer(&id, &files, yes);
    }
    let (old, j) = my_job(Args::new(&[id]), "sched rm JOB [-y]")?;
    println!("{} {}", j.when, j.command);
    confirm("Remove this job?", yes)?;
    let lines: Vec<&str> = old.lines().collect();
    let new: String = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            let is_job = i + 1 == j.line;
            let is_its_name = i + 2 == j.line && l.trim().starts_with(NAME_MARK);
            !is_job && !is_its_name
        })
        .map(|(_, l)| format!("{l}\n"))
        .collect();
    install_crontab(&old, &new)?;
    println!("removed (undo with: sched restore)");
    fire("sched:removed", &[j.id]);
    Ok(0)
}

fn cmd_restore(mut a: Args) -> Outcome {
    let yes = a.flag(&["-y", "--yes"]);
    a.rest()?;
    let saved = std::fs::read_to_string(backup_file()?)
        .map_err(|_| "no saved crontab: nothing was changed with sched yet")?;
    let current = my_crontab()?;
    if saved == current {
        println!("your crontab is already the saved one");
        return Ok(0);
    }
    if saved.is_empty() {
        println!("(the saved crontab is empty)");
    } else {
        print!("{saved}");
    }
    confirm("Replace your crontab with this?", yes)?;
    install_crontab(&current, &saved)?;
    println!("restored (run it again to go back)");
    Ok(0)
}

/// Run a job the way cron does: /bin/sh, a short PATH, the home directory, and
/// what follows an unescaped % as its input.
fn cmd_test(a: Args) -> Outcome {
    use std::process::{Command, Stdio};
    let (text, j) = my_job(a, "sched test JOB")?;
    let (cmd, input) = cron_command(&j.command);
    let mut c = Command::new("/bin/sh");
    c.arg("-c").arg(&cmd).env_clear();
    for k in ["HOME", "USER", "LOGNAME"] {
        if let Some(v) = env_var(k) {
            c.env(k, v);
        }
    }
    c.env("SHELL", "/bin/sh").env("PATH", CRON_PATH);
    for l in text.lines().take(j.line).map(str::trim) {
        if is_setting(l) {
            let (k, v) = l.split_once('=').unwrap_or((l, ""));
            c.env(k.trim(), v.trim().trim_matches(is_quote));
        }
    }
    if let Some(h) = home() {
        c.current_dir(h);
    }
    println!("running: {cmd}");
    let mut child = c
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run /bin/sh: {e}"))?;
    if let Some(mut i) = child.stdin.take() {
        use std::io::Write;
        let _ = i.write_all(input.as_bytes());
    }
    let code = child.wait().map_err(|e| e.to_string())?.code().unwrap_or(1);
    println!("exit status {code}");
    Ok(code)
}

fn cron_command(raw: &str) -> (String, String) {
    let (mut cmd, mut input, mut in_input) = (String::new(), String::new(), false);
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        let c = match c {
            '\\' if it.peek() == Some(&'%') => {
                it.next();
                '%'
            }
            '%' if !in_input => {
                in_input = true;
                continue;
            }
            '%' => '\n',
            c => c,
        };
        if in_input {
            input.push(c);
        } else {
            cmd.push(c);
        }
    }
    if in_input {
        input.push('\n');
    }
    (cmd, input)
}

// ------------------------------------------------------- timers we create --

const UNIT_MARK: &str = "# Made by ish: sched add --timer";

fn unit_dir() -> Result<PathBuf, String> {
    env_var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")))
        .map(|d| d.join("systemd/user"))
        .ok_or_else(|| "HOME is not set".into())
}

/// The unit files of timer `id`, when this module made them.
fn own_timer(id: &str) -> Result<Option<[PathBuf; 2]>, String> {
    let base = id.strip_suffix(".timer").unwrap_or(id);
    if !valid_name(base) {
        return Ok(None);
    }
    let files = ["timer", "service"].map(|x| (base, x));
    let dir = unit_dir()?;
    let files = files.map(|(b, x)| dir.join(format!("{b}.{x}")));
    let ours = std::fs::read_to_string(&files[0]).is_ok_and(|t| t.starts_with(UNIT_MARK));
    Ok(ours.then_some(files))
}

/// Quote a command for `ExecStart=`, where % $ and \ are special.
fn unit_quote(cmd: &str) -> String {
    let mut s = String::from("\"");
    for c in cmd.chars() {
        match c {
            '%' => s.push_str("%%"),
            '$' => s.push_str("$$"),
            '"' | '\\' => {
                s.push('\\');
                s.push(c);
            }
            c => s.push(c),
        }
    }
    s + "\""
}

fn add_timer(name: &str, when: &str, command: &str) -> Outcome {
    if !have("systemctl") {
        return Err("--timer needs systemd".into());
    }
    let calendar = Expr::parse(when)?.on_calendar()?;
    let dir = unit_dir()?;
    let timer = dir.join(format!("{name}.timer"));
    let service = dir.join(format!("{name}.service"));
    for f in [&timer, &service] {
        if f.exists() {
            return Err(format!("{} already exists", f.display()));
        }
    }
    let write = |p: &Path, text: String| {
        write_private(p, &text).map_err(|e| format!("{}: {e}", p.display()))
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write(
        &service,
        format!(
            "{UNIT_MARK}\n[Unit]\nDescription={name} (scheduled with ish)\n\n[Service]\nType=oneshot\nExecStart=/bin/sh -c {}\n",
            unit_quote(command)
        ),
    )?;
    write(
        &timer,
        format!(
            "{UNIT_MARK}\n[Unit]\nDescription={name} (scheduled with ish)\n\n[Timer]\nOnCalendar={calendar}\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n"
        ),
    )?;
    let unit = format!("{name}.timer");
    let started = capture(&["systemctl", "--user", "daemon-reload"])
        .and_then(|_| capture(&["systemctl", "--user", "enable", "--now", &unit]));
    if let Err(e) = started {
        let _ = std::fs::remove_file(&timer);
        let _ = std::fs::remove_file(&service);
        let _ = capture(&["systemctl", "--user", "daemon-reload"]);
        return Err(format!("systemd did not accept the timer: {e}"));
    }
    println!("added {unit}: runs {}", Expr::parse(when)?.english());
    println!("logs: journalctl --user -u {name}");
    println!("It runs only while you are logged in, unless you run: loginctl enable-linger");
    fire("sched:added", &[name.to_string(), command.to_string()]);
    Ok(0)
}

fn remove_timer(id: &str, files: &[PathBuf; 2], yes: bool) -> Outcome {
    let unit = file_name(&files[0]);
    for f in files {
        println!("{}", f.display());
    }
    confirm("Stop this timer and delete these files?", yes)?;
    capture(&["systemctl", "--user", "disable", "--now", &unit])?;
    for f in files {
        std::fs::remove_file(f).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    capture(&["systemctl", "--user", "daemon-reload"])?;
    println!("removed {unit}");
    fire("sched:removed", &[id.to_string()]);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAB: &str = "MAILTO=me@example.com\n# a comment\n\n# sched: nightly\n30 2 * * *  /usr/bin/true  --all\n#off# @daily echo off\n* * * bad\n";

    #[test]
    fn crontab_lines() {
        let j = parse_crontab(TAB, "crontab", false);
        assert_eq!(j.len(), 3);
        assert_eq!((j[0].id.as_str(), j[0].line, j[0].on), ("nightly", 5, true));
        assert_eq!(j[0].command, "/usr/bin/true  --all");
        assert_eq!((j[1].id.as_str(), j[1].on), ("6", false));
        assert_eq!(j[1].when, "@daily");
        assert!(j[2].command.is_empty());
        let s = parse_crontab("17 * * * * root cd / && run\n", "x", true);
        assert_eq!(
            (s[0].user.as_str(), s[0].command.as_str()),
            ("root", "cd / && run")
        );
    }

    #[test]
    fn a_command_with_an_equals_sign_is_not_a_setting() {
        assert!(is_setting("PATH=/bin"));
        assert!(is_setting("MAILTO = x"));
        assert!(!is_setting("0 1 * * * A=1 run"));
        assert!(!is_setting("@daily x=1"));
    }

    #[test]
    fn percent_signs() {
        assert!(unescaped_percent("date +%F"));
        assert!(!unescaped_percent("date +\\%F"));
        assert_eq!(escape_percent("date +%F \\%"), "date +\\%F \\%");
        assert_eq!(
            cron_command("cat \\%%one%two"),
            ("cat %".to_string(), "one\ntwo\n".to_string())
        );
    }

    #[test]
    fn missing_programs_are_reported_only_when_sure() {
        let p = "/nowhere";
        assert!(missing_program("backup --all", p)
            .unwrap()
            .contains("backup"));
        assert!(missing_program("/no/such/tool x", p).is_some());
        for fine in [
            "cd /x && y",
            "[ -x /a ] && /a",
            "$HOME/bin/x",
            "(a; b)",
            "if true; then x; fi",
            "\"/a b/c\" d",
            "bin/run",
        ] {
            assert_eq!(missing_program(fine, p), None, "{fine}");
        }
    }

    #[test]
    fn unit_files_quote_the_command() {
        assert_eq!(unit_quote(r#"echo "$A" 5% \"#), r#""echo \"$$A\" 5%% \\""#);
    }
}
