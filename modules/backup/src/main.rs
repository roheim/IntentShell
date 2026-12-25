//! `backup`: scheduled file and database backups with restore tests.
//! An IntentShell native module: run `ish-module-backup --ish-manifest`.
mod archive;
mod db;
mod job;
mod sha256;
mod util;
mod verify;

use job::{Job, State};
use std::path::{Path, PathBuf};
use std::process::Command;
use util::*;

const HELP: &str = "backup: scheduled file and database backups with restore tests

  backup add NAME [--path DIR|FILE]... [--db SPEC]... [options]
        options: --exclude GLOB  --dest DIR  --keep N (default 7)
                 --schedule hourly|daily|weekly|\"every 6h\"  --env KEY=VALUE
                 --verify CMD  --on-success CMD  --on-failure CMD
                 --test-after  --force (replace an existing job)
        db SPEC: sqlite:/abs/file.db  postgres:NAME  mysql:NAME  mongo:NAME
                 cmd:LABEL=COMMAND (stdout of COMMAND is the dump)
  backup list [--json]            jobs, schedule, last run and last restore test
  backup show NAME                the job file and its archives
  backup run [NAME|--all] [--test]   back up now (--test: restore-test it after)
  backup test [NAME|--all] [--archive FILE]   restore-test the newest (or given) archive
  backup restore NAME --to EMPTYDIR [--archive FILE]   extract; prints how to load the dumps
  backup prune [NAME]             apply the keep limit
  backup status [--json]          like list; exit 1 when a job failed, is overdue or untested
  backup due                      run every job whose schedule says it is due (for cron)
  backup schedule show|install|remove   manage the crontab entry that runs `backup due`
  backup rm NAME [--archives]     delete a job (and its archives)

Jobs live in $INTENTSHELL_HOME/backup/jobs/NAME.job (plain text, mode 600).
Archives default to $INTENTSHELL_HOME/backup/archives/NAME/. A restore never
overwrites anything and never touches a live database.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--ish-manifest") {
        println!("description: Scheduled file and database backups with restore tests\nversion: {}\ncommand: backup", env!("CARGO_PKG_VERSION"));
        return;
    }
    // The shell runs `BIN backup ARGS...`; running the binary directly works too.
    let args: &[String] = if args.first().map(String::as_str) == Some("backup") {
        &args[1..]
    } else {
        &args
    };
    let code = match dispatch(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("backup: {e}");
            2
        }
    };
    std::process::exit(code);
}

fn dispatch(args: &[String]) -> Result<i32, String> {
    let rest = args.get(1..).unwrap_or(&[]);
    match args.first().map(String::as_str) {
        None | Some("help" | "-h" | "--help") => {
            println!("{HELP}");
            Ok(0)
        }
        Some("add") => add(rest),
        Some("list") => status(rest, false),
        Some("status") => status(rest, true),
        Some("show") => show(rest),
        Some("run") => run_cmd(rest),
        Some("test") => test_cmd(rest),
        Some("restore") => restore_cmd(rest),
        Some("prune") => prune_cmd(rest),
        Some("due") => due(),
        Some("schedule") => schedule(rest),
        Some("rm") => rm(rest),
        Some(x) => Err(format!("unknown command '{x}' (try: backup help)")),
    }
}

fn names_from(rest: &[String]) -> Result<Vec<String>, String> {
    match rest
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(String::as_str)
    {
        Some(n) => Ok(vec![n.to_string()]),
        None if rest.iter().any(|a| a == "--all")
            || rest.is_empty()
            || rest.iter().all(|a| a.starts_with("--")) =>
        {
            let v = job::all_names();
            if v.is_empty() {
                Err("no jobs yet (backup add NAME --path DIR)".into())
            } else {
                Ok(v)
            }
        }
        None => unreachable!(),
    }
}

fn take(rest: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    rest.get(*i).cloned().ok_or(format!("{flag} needs a value"))
}

fn add(rest: &[String]) -> Result<i32, String> {
    let name = rest
        .first()
        .filter(|a| !a.starts_with("--"))
        .ok_or("usage: backup add NAME --path DIR ... (backup help)")?;
    let mut j = Job {
        name: name.clone(),
        keep: 7,
        ..Job::default()
    };
    let mut force = false;
    let mut i = 1;
    while i < rest.len() {
        let f = rest[i].clone();
        match f.as_str() {
            "--path" => {
                let p = take(rest, &mut i, &f)?;
                let abs = std::fs::canonicalize(&p).map_err(|e| format!("{p}: {e}"))?;
                j.paths.push(abs.display().to_string());
            }
            "--exclude" => j.excludes.push(take(rest, &mut i, &f)?),
            "--db" => j.dbs.push(take(rest, &mut i, &f)?),
            "--env" => {
                let v = take(rest, &mut i, &f)?;
                let (k, val) = v.split_once('=').ok_or("--env needs KEY=VALUE")?;
                j.env.push((k.into(), val.into()));
            }
            "--dest" => j.dest = Some(take(rest, &mut i, &f)?),
            "--keep" => {
                j.keep = take(rest, &mut i, &f)?
                    .parse()
                    .map_err(|_| "--keep needs a number")?
            }
            "--schedule" => j.schedule = Some(take(rest, &mut i, &f)?),
            "--verify" => j.verify = Some(take(rest, &mut i, &f)?),
            "--on-success" => j.on_success = Some(take(rest, &mut i, &f)?),
            "--on-failure" => j.on_failure = Some(take(rest, &mut i, &f)?),
            "--test-after" => j.test_after = true,
            "--force" => force = true,
            _ => return Err(format!("unknown option '{f}'")),
        }
        i += 1;
    }
    if j.keep == 0 {
        return Err("--keep must be at least 1".into());
    }
    if job::job_path(name).exists() && !force {
        return Err(format!("job '{name}' exists (use --force to replace it)"));
    }
    if let Some(d) = &j.dest {
        if !d.starts_with('/') {
            return Err("--dest must be an absolute path".into());
        }
    }
    j.save()?;
    println!("job '{name}' saved: {}", job::job_path(name).display());
    println!("next: backup run {name} --test");
    Ok(0)
}

fn show(rest: &[String]) -> Result<i32, String> {
    let name = rest.first().ok_or("usage: backup show NAME")?;
    let j = Job::load(name)?;
    println!("{}", job::job_path(name).display());
    for l in j.render().lines().filter(|l| !l.starts_with('#')) {
        // Never print secrets that a job keeps in its environment.
        match l.strip_prefix("env = ").and_then(|e| e.split_once('=')) {
            Some((k, _)) => println!("env = {k}=********"),
            None => println!("{l}"),
        }
    }
    let st = State::load(name);
    if let Some(t) = st.num("last_ok") {
        println!("last backup: {}", human(t));
    }
    let arcs = archive::list(&j);
    println!("archives in {}: {}", j.dest_dir().display(), arcs.len());
    for a in arcs.iter().rev().take(10) {
        let m = archive::Manifest::read(a);
        println!(
            "  {}  {}",
            a.file_name().unwrap().to_string_lossy(),
            m.map(|m| size(m.size)).unwrap_or("no manifest".into())
        );
    }
    Ok(0)
}

/// One backup run with state, retention and notification hooks.
fn run_job(j: &Job, test_after: bool) -> bool {
    let mut st = State::load(&j.name);
    let lock = job::state_path(&format!("{}.lock", j.name));
    if let Some(d) = lock.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let fresh = std::fs::metadata(&lock)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|e| e.as_secs() < 6 * 3600)
        .unwrap_or(false);
    if fresh {
        eprintln!(
            "backup: {}: another run is in progress ({})",
            j.name,
            lock.display()
        );
        return false;
    }
    let _ = std::fs::write(&lock, std::process::id().to_string());
    let started = now();
    println!("{}: backing up…", j.name);
    let result = archive::make(j);
    st.set("last_run", started);
    let ok = match &result {
        Ok(m) => {
            st.set("last_status", "ok");
            st.set("last_error", "");
            st.set("last_ok", started);
            st.set("last_archive", m.archive.display());
            println!("{}: ok  {}  {}", j.name, m.archive.display(), size(m.size));
            for (f, b) in &m.dumps {
                println!("  dump {f}  {}", size(*b));
            }
            for g in archive::prune(j) {
                println!("  pruned {}", g.display());
            }
            true
        }
        Err(e) => {
            st.set("last_status", "failed");
            st.set("last_error", e);
            eprintln!("{}: FAILED: {e}", j.name);
            false
        }
    };
    let mut ok = ok;
    if ok && (test_after || j.test_after) {
        if let Ok(m) = &result {
            ok = run_test(j, &m.archive, &mut st);
        }
    }
    st.save(&j.name);
    let _ = std::fs::remove_file(&lock);
    let hook = if ok { &j.on_success } else { &j.on_failure };
    if let Some(cmd) = hook {
        let mut c = Command::new("sh");
        c.arg("-c")
            .arg(cmd)
            .env("BACKUP_JOB", &j.name)
            .env("BACKUP_STATUS", if ok { "ok" } else { "failed" });
        c.env("BACKUP_ERROR", st.get("last_error"));
        if let Ok(m) = &result {
            c.env("BACKUP_ARCHIVE", &m.archive);
        }
        if let Err(e) = util::run(&mut c) {
            eprintln!("backup: {}: notification command failed: {e}", j.name);
        }
    }
    ok
}

fn run_test(j: &Job, archive: &Path, st: &mut State) -> bool {
    println!(
        "{}: restore test of {}",
        j.name,
        archive.file_name().unwrap().to_string_lossy()
    );
    let rep = verify::test(j, archive);
    for l in &rep.lines {
        println!("{l}");
    }
    st.set("last_test", now());
    st.set(
        "last_test_status",
        if rep.passed() { "ok" } else { "failed" },
    );
    st.set("last_test_error", rep.failures.join("; "));
    println!(
        "{}: restore test {}",
        j.name,
        if rep.passed() { "passed" } else { "FAILED" }
    );
    if !rep.passed() {
        st.set(
            "last_error",
            format!("restore test failed: {}", rep.failures.join("; ")),
        );
        st.set("last_status", "failed");
    }
    rep.passed()
}

fn run_cmd(rest: &[String]) -> Result<i32, String> {
    let test = rest.iter().any(|a| a == "--test");
    let mut bad = 0;
    for n in names_from(rest)? {
        if !run_job(&Job::load(&n)?, test) {
            bad += 1;
        }
    }
    Ok(if bad > 0 { 1 } else { 0 })
}

fn pick_archive(j: &Job, rest: &[String]) -> Result<PathBuf, String> {
    if let Some(i) = rest.iter().position(|a| a == "--archive") {
        let p = rest.get(i + 1).ok_or("--archive needs a file")?;
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(format!("{}: no such archive", p.display()))
        };
    }
    archive::list(j).pop().ok_or(format!(
        "{}: no archives yet (backup run {})",
        j.name, j.name
    ))
}

fn test_cmd(rest: &[String]) -> Result<i32, String> {
    let mut bad = 0;
    for n in names_from(
        &rest
            .iter()
            .take_while(|a| *a != "--archive")
            .cloned()
            .collect::<Vec<_>>(),
    )? {
        let j = Job::load(&n)?;
        let a = pick_archive(&j, rest)?;
        let mut st = State::load(&n);
        if !run_test(&j, &a, &mut st) {
            bad += 1;
        }
        st.save(&n);
    }
    Ok(if bad > 0 { 1 } else { 0 })
}

fn restore_cmd(rest: &[String]) -> Result<i32, String> {
    let name = rest
        .first()
        .filter(|a| !a.starts_with("--"))
        .ok_or("usage: backup restore NAME --to EMPTYDIR [--archive FILE]")?;
    let j = Job::load(name)?;
    let i = rest
        .iter()
        .position(|a| a == "--to")
        .ok_or("--to EMPTYDIR is required")?;
    let to = PathBuf::from(rest.get(i + 1).ok_or("--to needs a directory")?);
    let a = pick_archive(&j, rest)?;
    let hints = verify::restore(&j, &a, &to)?;
    println!(
        "restored {} into {}",
        a.file_name().unwrap().to_string_lossy(),
        to.display()
    );
    println!(
        "files are under {}/ (original absolute paths, without the leading /)",
        to.display()
    );
    for h in hints {
        println!("  load: {h}");
    }
    Ok(0)
}

fn prune_cmd(rest: &[String]) -> Result<i32, String> {
    for n in names_from(rest)? {
        let gone = archive::prune(&Job::load(&n)?);
        println!("{n}: pruned {}", gone.len());
    }
    Ok(0)
}

#[derive(Debug)]
struct Row {
    name: String,
    schedule: String,
    last_ok: Option<u64>,
    last_status: String,
    last_test: Option<u64>,
    last_test_status: String,
    archives: usize,
    problem: Option<String>,
}

fn rows() -> Vec<Row> {
    let t = now();
    job::all_names()
        .into_iter()
        .map(|n| {
            let j = Job::load(&n);
            let st = State::load(&n);
            let sched = j.as_ref().ok().and_then(|j| j.schedule.clone());
            let mut problem = j.as_ref().err().cloned();
            if problem.is_none() {
                if st.get("last_status") == "failed" {
                    problem = Some(format!("last run failed: {}", st.get("last_error")));
                } else if st.get("last_run").is_empty() {
                    problem = Some("never run".into());
                } else if let Some(iv) = sched.as_deref().and_then(|s| job::interval(s).ok()) {
                    // Overdue means two missed intervals, so a run that is merely late is not an alarm.
                    if st
                        .num("last_ok")
                        .map(|o| t.saturating_sub(o) > 2 * iv)
                        .unwrap_or(true)
                    {
                        problem = Some("overdue".into());
                    }
                }
                if problem.is_none() && st.get("last_test").is_empty() {
                    problem = Some("never restore-tested".into());
                }
            }
            Row {
                archives: j.as_ref().map(|j| archive::list(j).len()).unwrap_or(0),
                name: n,
                schedule: sched.unwrap_or("-".into()),
                last_ok: st.num("last_ok"),
                last_status: st.get("last_status").into(),
                last_test: st.num("last_test"),
                last_test_status: st.get("last_test_status").into(),
                problem,
            }
        })
        .collect()
}

fn status(rest: &[String], strict: bool) -> Result<i32, String> {
    let rows = rows();
    let t = now();
    if rest.iter().any(|a| a == "--json") {
        let items: Vec<String> = rows
            .iter()
            .map(|r| {
                let n = |v: Option<u64>| v.map(|x| x.to_string()).unwrap_or("null".into());
                format!(
                    "{{\"name\":{},\"schedule\":{},\"last_ok\":{},\"last_status\":{},\"last_test\":{},\"last_test_status\":{},\"archives\":{},\"problem\":{}}}",
                    jstr(&r.name), jstr(&r.schedule), n(r.last_ok), jstr(&r.last_status), n(r.last_test), jstr(&r.last_test_status), r.archives,
                    r.problem.as_deref().map(jstr).unwrap_or("null".into())
                )
            })
            .collect();
        println!("[{}]", items.join(","));
    } else if rows.is_empty() {
        println!("no jobs yet: backup add NAME --path DIR [--db SPEC] [--schedule daily]");
    } else {
        println!(
            "{:<16} {:<10} {:<14} {:<18} {:>4}  NOTE",
            "JOB", "SCHEDULE", "LAST BACKUP", "RESTORE TEST", "N"
        );
        for r in &rows {
            let b = r
                .last_ok
                .map(|o| format!("{} ago", ago(t - o.min(t))))
                .unwrap_or("never".into());
            let tt = r
                .last_test
                .map(|o| format!("{} {} ago", r.last_test_status, ago(t - o.min(t))))
                .unwrap_or("never".into());
            println!(
                "{:<16} {:<10} {:<14} {:<18} {:>4}  {}",
                r.name,
                r.schedule,
                b,
                tt,
                r.archives,
                r.problem.as_deref().unwrap_or("")
            );
        }
    }
    Ok(if strict && rows.iter().any(|r| r.problem.is_some()) {
        1
    } else {
        0
    })
}

fn due() -> Result<i32, String> {
    let t = now();
    let mut bad = 0;
    for n in job::all_names() {
        let j = Job::load(&n)?;
        let Some(iv) = j.schedule.as_deref().map(job::interval).transpose()? else {
            continue;
        };
        let st = State::load(&n);
        // Cron fires a little before the interval is over; allow a minute of slack.
        let due = st
            .num("last_run")
            .map(|l| t.saturating_sub(l) + 60 >= iv)
            .unwrap_or(true);
        if due && !run_job(&j, false) {
            bad += 1;
        }
    }
    Ok(if bad > 0 { 1 } else { 0 })
}

const MARK: &str = "# ish-backup";

fn cron_line() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let log = root().join("backup.log");
    Ok(format!(
        "17 * * * * INTENTSHELL_HOME={} {} due >> {} 2>&1 {MARK}",
        shq(&home().display().to_string()),
        shq(&exe.display().to_string()),
        shq(&log.display().to_string())
    ))
}

fn crontab_read() -> Vec<String> {
    run(Command::new("crontab").arg("-l"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn crontab_write(lines: &[String]) -> Result<(), String> {
    use std::io::Write;
    let mut ch = Command::new("crontab")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("crontab: {e}"))?;
    let mut text = lines.join("\n");
    text.push('\n');
    ch.stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .map_err(|e| e.to_string())?;
    if ch.wait().map_err(|e| e.to_string())?.success() {
        Ok(())
    } else {
        Err("crontab rejected the new table".into())
    }
}

fn schedule(rest: &[String]) -> Result<i32, String> {
    let line = cron_line()?;
    match rest.first().map(String::as_str) {
        None | Some("show") => {
            println!("{line}");
            let installed = crontab_read().iter().any(|l| l.ends_with(MARK));
            println!(
                "# {}; each job's own schedule decides when it really runs",
                if installed {
                    "installed in your crontab"
                } else {
                    "not installed (backup schedule install)"
                }
            );
            Ok(0)
        }
        Some("install") => {
            if !have("crontab") {
                return Err("no crontab command; run `backup due` from your own scheduler (launchd, systemd timer)".into());
            }
            let mut v: Vec<String> = crontab_read()
                .into_iter()
                .filter(|l| !l.ends_with(MARK))
                .collect();
            v.push(line.clone());
            crontab_write(&v)?;
            println!("installed hourly runner:\n{line}");
            Ok(0)
        }
        Some("remove") => {
            let v: Vec<String> = crontab_read();
            let kept: Vec<String> = v.iter().filter(|l| !l.ends_with(MARK)).cloned().collect();
            if kept.len() != v.len() {
                crontab_write(&kept)?;
            }
            println!("removed ({} line)", v.len() - kept.len());
            Ok(0)
        }
        Some(x) => Err(format!(
            "unknown schedule command '{x}' (show, install, remove)"
        )),
    }
}

fn rm(rest: &[String]) -> Result<i32, String> {
    let name = rest
        .first()
        .filter(|a| !a.starts_with("--"))
        .ok_or("usage: backup rm NAME [--archives]")?;
    let j = Job::load(name)?;
    let mut n = 0;
    if rest.iter().any(|a| a == "--archives") {
        for a in archive::list(&j) {
            let _ = std::fs::remove_file(archive::manifest_path(&a));
            if std::fs::remove_file(&a).is_ok() {
                n += 1;
            }
        }
    }
    let _ = std::fs::remove_file(job::job_path(name));
    let _ = std::fs::remove_file(job::state_path(name));
    println!(
        "job '{name}' removed{}",
        if n > 0 {
            format!(", {n} archives deleted")
        } else {
            String::new()
        }
    );
    Ok(0)
}
