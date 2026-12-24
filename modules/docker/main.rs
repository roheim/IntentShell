//! `dk`: a native IntentShell module for Docker and Podman.
//!
//! The executable is `ish-module-docker`. IntentShell runs it with
//! `--ish-manifest` on `module load`, and afterwards as `BIN dk ARGS...`.
//! It shells out to the `docker` or `podman` CLI (Docker is preferred; set
//! `DK_ENGINE` to a name or path to choose). Only the standard library and
//! `serde_json` are used.
//!
//! Fields are requested with a unit-separator (0x1f) delimited `--format`
//! template, which Docker and Podman both support, so the output is parsed
//! the same way for either engine.

use std::io::IsTerminal;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SEP: char = '\u{1f}';
const VERSION: &str = "0.7.0";
const DESCRIPTION: &str = "Docker and Podman: containers, images, logs and safe cleanup";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("--ish-manifest") => {
            println!("description: {DESCRIPTION}\nversion: {VERSION}\ncommand: dk\ninfo: docker");
            0
        }
        Some("--ish-info") => info(),
        Some("dk") => dispatch(&args[1..]),
        _ => {
            eprintln!("ish-module-docker: run it through IntentShell: module load docker");
            2
        }
    }
}

/// `info docker`: key=value facts about the engine and what it holds.
fn info() -> i32 {
    let Ok(e) = Engine::detect() else {
        println!("engine=none");
        return 0;
    };
    println!("engine={}", e.name);
    let count = |args: &[&str]| {
        e.capture(args)
            .map(|o| o.lines().filter(|l| !l.trim().is_empty()).count())
    };
    match (
        count(&["ps", "-q"]),
        count(&["ps", "-aq"]),
        count(&["images", "-q"]),
    ) {
        (Ok(running), Ok(all), Ok(images)) => {
            println!("running={running}\ncontainers={all}\nimages={images}");
            0
        }
        _ => {
            println!("daemon=unreachable");
            0
        }
    }
}

/// Fire a custom `dk:` event; the shell reads `ISH_EVENT_FILE` after the command.
fn fire(event: &str, args: &[String]) {
    use std::io::Write;
    let Some(path) = std::env::var_os("ISH_EVENT_FILE") else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{event}\t{}", args.join("\t"));
    }
}

fn dispatch(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    if matches!(sub, "help" | "-h" | "--help") {
        print!("{HELP}");
        return 0;
    }
    let engine = match Engine::detect() {
        Ok(e) => e,
        Err(m) => {
            eprintln!("dk: {m}");
            return 127;
        }
    };
    let result = match sub {
        "ps" => cmd_ps(&engine, rest),
        "images" => cmd_images(&engine, rest),
        "stats" => cmd_stats(&engine, rest),
        "logs" => cmd_logs(&engine, rest),
        "sh" | "shell" => cmd_sh(&engine, rest),
        "start" | "stop" | "restart" => cmd_lifecycle(&engine, sub, rest),
        "rm" => cmd_rm(&engine, "rm", rest),
        "rmi" => cmd_rm(&engine, "rmi", rest),
        "clean" => cmd_clean(&engine, rest),
        "df" => Ok(engine.inherit(&["system", "df"])),
        "engine" => cmd_engine(&engine, rest),
        other => Err(format!("unknown command '{other}' (try: dk help)")),
    };
    match result {
        Ok(code) => code,
        Err(m) => {
            eprintln!("dk: {m}");
            1
        }
    }
}

const HELP: &str = "\
dk - Docker and Podman from IntentShell

  dk ps [-a] [--json] [FILTER]       containers (running; -a for all)
  dk images [-a] [--json] [FILTER]   images; dangling ones are marked
  dk stats [--json]                  CPU, memory and I/O of running containers
  dk logs NAME [-n N] [-f] [-t] [--since T] [--grep TEXT] [--errors]
                                     last N (100) lines; --grep and --errors filter
  dk sh NAME [COMMAND...]            shell in a container (bash if present, else sh)
  dk start|stop|restart NAME...      lifecycle; `dk stop --all` stops every running one
  dk rm [-f] NAME...                 remove containers
  dk rmi [-f] IMAGE...               remove images
  dk clean [--volumes] [--yes]       list stopped containers and dangling images
                                     (and unused volumes); remove only with --yes
  dk df                              disk used by images, containers and volumes
  dk engine [--json]                 which engine is used, and its version

The engine is docker, else podman. Set DK_ENGINE to a name or path to choose.
";

// ---------------------------------------------------------------- engine --

struct Engine {
    path: PathBuf,
    name: String,
}

impl Engine {
    fn detect() -> Result<Engine, String> {
        let var = std::env::var("DK_ENGINE").ok().filter(|v| !v.is_empty());
        let found = match var {
            Some(v) => {
                let p = Path::new(&v);
                if p.components().count() > 1 {
                    p.is_file().then(|| p.to_path_buf())
                } else {
                    find_in_path(&v)
                }
                .ok_or_else(|| format!("DK_ENGINE={v} was not found"))?
            }
            None => find_in_path("docker")
                .or_else(|| find_in_path("podman"))
                .ok_or("neither docker nor podman is installed (or set DK_ENGINE)")?,
        };
        let name = found
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        Ok(Engine { path: found, name })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(&self.path);
        c.args(args);
        c
    }

    /// Run with the terminal attached; returns the exit status.
    fn inherit(&self, args: &[&str]) -> i32 {
        match self.command(args).status() {
            Ok(s) => s.code().unwrap_or(1),
            Err(e) => {
                eprintln!("dk: cannot run {}: {e}", self.path.display());
                127
            }
        }
    }

    /// Run and capture stdout; an engine failure becomes its error message.
    fn capture(&self, args: &[&str]) -> Result<String, String> {
        let out = self
            .command(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {}: {e}", self.path.display()))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = err.trim();
            return Err(if err.is_empty() {
                format!("{} {} failed ({})", self.name, args.join(" "), out.status)
            } else {
                err.to_string()
            });
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// Rows of `fields` (Go template field names such as `.ID`) from a listing command.
    fn rows(&self, args: &[&str], fields: &[&str]) -> Result<Vec<Vec<String>>, String> {
        let format = format_template(fields);
        let mut full: Vec<&str> = args.to_vec();
        full.push("--format");
        full.push(&format);
        Ok(parse_rows(&self.capture(&full)?, fields.len()))
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for cand in [name.to_string(), format!("{name}.exe")] {
            let p = dir.join(&cand);
            if is_executable(&p) {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

fn format_template(fields: &[&str]) -> String {
    fields
        .iter()
        .map(|f| format!("{{{{{f}}}}}"))
        .collect::<Vec<_>>()
        .join(&SEP.to_string())
}

fn parse_rows(text: &str, n: usize) -> Vec<Vec<String>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let mut cols: Vec<String> = l.split(SEP).map(|c| c.trim().to_string()).collect();
            cols.resize(n, String::new());
            cols
        })
        .collect()
}

// ----------------------------------------------------------------- output --

fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 == cells.len() {
                s.push_str(c);
            } else {
                s.push_str(&format!("{c:<w$}  ", w = widths[i]));
            }
        }
        s.trim_end().to_string() + "\n"
    };
    let mut out = line(headers.to_vec());
    for r in rows {
        out.push_str(&line(r.iter().map(String::as_str).collect()));
    }
    out
}

fn json_rows(keys: &[&str], rows: &[Vec<String>]) -> String {
    let arr: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut m = serde_json::Map::new();
            for (k, v) in keys.iter().zip(r) {
                m.insert((*k).to_string(), serde_json::Value::String(v.clone()));
            }
            serde_json::Value::Object(m)
        })
        .collect();
    serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".into())
}

fn matches_filter(row: &[String], filter: &Option<String>) -> bool {
    match filter {
        None => true,
        Some(f) => {
            let f = f.to_lowercase();
            row.iter().any(|c| c.to_lowercase().contains(&f))
        }
    }
}

/// Split `-a`, `--json` and one positional filter from the arguments.
struct ListOpts {
    all: bool,
    json: bool,
    filter: Option<String>,
}

fn list_opts(args: &[String]) -> Result<ListOpts, String> {
    let mut o = ListOpts {
        all: false,
        json: false,
        filter: None,
    };
    for a in args {
        match a.as_str() {
            "-a" | "--all" => o.all = true,
            "--json" => o.json = true,
            s if s.starts_with('-') => return Err(format!("unknown option '{s}'")),
            s if o.filter.is_none() => o.filter = Some(s.to_string()),
            _ => return Err("only one FILTER is allowed".into()),
        }
    }
    Ok(o)
}

fn show(headers: &[&str], keys: &[&str], rows: &[Vec<String>], json: bool) {
    if json {
        println!("{}", json_rows(keys, rows));
    } else if rows.is_empty() {
        println!("(none)");
    } else {
        print!("{}", table(headers, rows));
    }
}

// --------------------------------------------------------------- commands --

const PS_FIELDS: [&str; 6] = [".ID", ".Names", ".Image", ".State", ".Status", ".Ports"];

fn cmd_ps(e: &Engine, args: &[String]) -> Result<i32, String> {
    let o = list_opts(args)?;
    let mut a = vec!["ps"];
    if o.all {
        a.push("-a");
    }
    let rows: Vec<_> = e
        .rows(&a, &PS_FIELDS)?
        .into_iter()
        .filter(|r| matches_filter(r, &o.filter))
        .collect();
    show(
        &["ID", "NAME", "IMAGE", "STATE", "STATUS", "PORTS"],
        &["id", "name", "image", "state", "status", "ports"],
        &rows,
        o.json,
    );
    Ok(0)
}

fn cmd_images(e: &Engine, args: &[String]) -> Result<i32, String> {
    let o = list_opts(args)?;
    let mut a = vec!["images"];
    if o.all {
        a.push("-a");
    }
    let fields = [".ID", ".Repository", ".Tag", ".Size", ".CreatedSince"];
    let rows: Vec<_> = e
        .rows(&a, &fields)?
        .into_iter()
        .filter(|r| matches_filter(r, &o.filter))
        .collect();
    if o.json {
        println!(
            "{}",
            json_rows(&["id", "repository", "tag", "size", "created"], &rows)
        );
    } else if rows.is_empty() {
        println!("(none)");
    } else {
        let marked: Vec<Vec<String>> = rows
            .iter()
            .map(|r| {
                let mut r = r.clone();
                if is_dangling(&r[1], &r[2]) {
                    r.push("dangling".into());
                } else {
                    r.push(String::new());
                }
                r
            })
            .collect();
        print!(
            "{}",
            table(&["ID", "REPOSITORY", "TAG", "SIZE", "CREATED", ""], &marked)
        );
    }
    Ok(0)
}

fn is_dangling(repo: &str, tag: &str) -> bool {
    repo == "<none>" || repo.is_empty() || (tag == "<none>" && repo == "<none>")
}

fn cmd_stats(e: &Engine, args: &[String]) -> Result<i32, String> {
    let o = list_opts(args)?;
    if o.filter.is_some() || o.all {
        return Err("usage: dk stats [--json]".into());
    }
    let fields = [".Name", ".CPUPerc", ".MemUsage", ".NetIO", ".BlockIO"];
    let rows = e.rows(&["stats", "--no-stream"], &fields)?;
    show(
        &["NAME", "CPU", "MEMORY", "NET I/O", "BLOCK I/O"],
        &["name", "cpu", "memory", "net_io", "block_io"],
        &rows,
        o.json,
    );
    Ok(0)
}

struct LogOpts {
    name: String,
    tail: String,
    follow: bool,
    timestamps: bool,
    since: Option<String>,
    grep: Option<String>,
    errors: bool,
}

fn log_opts(args: &[String]) -> Result<LogOpts, String> {
    let mut o = LogOpts {
        name: String::new(),
        tail: "100".into(),
        follow: false,
        timestamps: false,
        since: None,
        grep: None,
        errors: false,
    };
    let mut i = 0;
    let value = |i: &mut usize, flag: &str| -> Result<String, String> {
        *i += 1;
        args.get(*i)
            .cloned()
            .ok_or_else(|| format!("{flag} needs a value"))
    };
    while i < args.len() {
        match args[i].as_str() {
            "-f" | "--follow" => o.follow = true,
            "-t" | "--timestamps" => o.timestamps = true,
            "--errors" => o.errors = true,
            "-n" | "--tail" => {
                let v = value(&mut i, "-n")?;
                if v != "all" && v.parse::<u64>().is_err() {
                    return Err(format!("-n expects a number or 'all', got '{v}'"));
                }
                o.tail = v;
            }
            "--since" => o.since = Some(value(&mut i, "--since")?),
            "--grep" => o.grep = Some(value(&mut i, "--grep")?),
            s if s.starts_with('-') => return Err(format!("unknown option '{s}'")),
            s if o.name.is_empty() => o.name = s.to_string(),
            _ => return Err("only one container is allowed".into()),
        }
        i += 1;
    }
    if o.name.is_empty() {
        return Err(
            "usage: dk logs NAME [-n N] [-f] [-t] [--since T] [--grep TEXT] [--errors]".into(),
        );
    }
    Ok(o)
}

const ERROR_WORDS: [&str; 6] = ["error", "fatal", "panic", "exception", "fail", "critical"];

fn line_wanted(line: &str, grep: &Option<String>, errors: bool) -> bool {
    let low = line.to_lowercase();
    if let Some(g) = grep {
        if !low.contains(&g.to_lowercase()) {
            return false;
        }
    }
    !errors || ERROR_WORDS.iter().any(|w| low.contains(w))
}

fn cmd_logs(e: &Engine, args: &[String]) -> Result<i32, String> {
    let o = log_opts(args)?;
    let mut a: Vec<&str> = vec!["logs", "--tail", &o.tail];
    if o.follow {
        a.push("-f");
    }
    if o.timestamps {
        a.push("-t");
    }
    if let Some(s) = &o.since {
        a.push("--since");
        a.push(s);
    }
    a.push(&o.name);
    if o.grep.is_none() && !o.errors {
        return Ok(e.inherit(&a));
    }
    // Containers write to stdout and stderr; merge both so the filter sees everything.
    let mut child = merged_command(e, &a)
        .stdout(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .map_err(|x| x.to_string())?;
    let stdout = child.stdout.take().ok_or("no output from the engine")?;
    let mut shown = 0usize;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if line_wanted(&line, &o.grep, o.errors) {
            println!("{line}");
            shown += 1;
        }
    }
    let status = child.wait().map_err(|x| x.to_string())?;
    if shown == 0 && status.success() {
        eprintln!("dk: no matching lines");
    }
    Ok(status.code().unwrap_or(1))
}

#[cfg(unix)]
fn merged_command(e: &Engine, args: &[&str]) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c")
        .arg("exec \"$@\" 2>&1")
        .arg("dk")
        .arg(&e.path)
        .args(args);
    c
}

#[cfg(not(unix))]
fn merged_command(e: &Engine, args: &[&str]) -> Command {
    e.command(args)
}

fn cmd_sh(e: &Engine, args: &[String]) -> Result<i32, String> {
    let Some(name) = args.first() else {
        return Err("usage: dk sh NAME [COMMAND...]".into());
    };
    // A TTY only when there is one, so `dk sh NAME COMMAND` works in scripts.
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let mut a: Vec<&str> = vec!["exec", if tty { "-it" } else { "-i" }, name];
    if args.len() > 1 {
        a.extend(args[1..].iter().map(String::as_str));
    } else {
        a.extend([
            "sh",
            "-c",
            "command -v bash >/dev/null 2>&1 && exec bash || exec sh",
        ]);
    }
    Ok(e.inherit(&a))
}

fn cmd_lifecycle(e: &Engine, verb: &str, args: &[String]) -> Result<i32, String> {
    let mut names: Vec<String> = args.iter().filter(|a| *a != "--all").cloned().collect();
    if args.iter().any(|a| a == "--all") {
        if verb != "stop" {
            return Err("--all is only for `dk stop`".into());
        }
        names = e
            .capture(&["ps", "-q"])?
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if names.is_empty() {
            println!("no running containers");
            return Ok(0);
        }
    }
    if names.is_empty() {
        return Err(format!("usage: dk {verb} NAME..."));
    }
    let mut a: Vec<&str> = vec![verb];
    a.extend(names.iter().map(String::as_str));
    Ok(e.inherit(&a))
}

fn cmd_rm(e: &Engine, verb: &str, args: &[String]) -> Result<i32, String> {
    if args.iter().all(|a| a.starts_with('-')) {
        return Err(format!("usage: dk {verb} [-f] NAME..."));
    }
    let mut a: Vec<&str> = vec![verb];
    a.extend(args.iter().map(String::as_str));
    Ok(e.inherit(&a))
}

fn cmd_engine(e: &Engine, args: &[String]) -> Result<i32, String> {
    let json = args.iter().any(|a| a == "--json");
    let version = e
        .capture(&["--version"])
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|m| format!("(unavailable: {m})"));
    if json {
        let v = serde_json::json!({"engine": e.name, "path": e.path.display().to_string(), "version": version});
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        println!(
            "engine:  {}\npath:    {}\nversion: {}",
            e.name,
            e.path.display(),
            version
        );
    }
    Ok(0)
}

// ------------------------------------------------------------------ clean --

#[derive(Debug, Default, PartialEq)]
struct CleanPlan {
    containers: Vec<(String, String)>, // id, description
    images: Vec<(String, String)>,
    volumes: Vec<(String, String)>,
}

fn cmd_clean(e: &Engine, args: &[String]) -> Result<i32, String> {
    let (mut yes, mut volumes, mut json) = (false, false, false);
    for a in args {
        match a.as_str() {
            "-y" | "--yes" => yes = true,
            "--volumes" => volumes = true,
            "--json" => json = true,
            s => {
                return Err(format!(
                    "unknown option '{s}' (usage: dk clean [--volumes] [--yes])"
                ))
            }
        }
    }
    let plan = build_plan(e, volumes)?;
    if json {
        let item = |v: &[(String, String)]| -> Vec<serde_json::Value> {
            v.iter()
                .map(|(id, d)| serde_json::json!({"id": id, "description": d}))
                .collect()
        };
        let out = serde_json::json!({
            "removed": yes,
            "containers": item(&plan.containers),
            "images": item(&plan.images),
            "volumes": item(&plan.volumes),
        });
        if !yes {
            println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
            return Ok(0);
        }
    }
    let empty = plan.containers.is_empty() && plan.images.is_empty() && plan.volumes.is_empty();
    if !json {
        print_plan(&plan, volumes);
    }
    if empty {
        return Ok(0);
    }
    if !yes {
        if !json {
            println!("\nnothing was removed. Run again with --yes to remove the items above.");
        }
        return Ok(0);
    }
    let mut failed = false;
    let mut counts = [0usize; 3];
    for (n, (label, verb, ids)) in [
        ("containers", vec!["rm"], ids_of(&plan.containers)),
        ("images", vec!["rmi"], ids_of(&plan.images)),
        ("volumes", vec!["volume", "rm"], ids_of(&plan.volumes)),
    ]
    .into_iter()
    .enumerate()
    {
        if ids.is_empty() {
            continue;
        }
        let mut done = 0;
        for id in &ids {
            let mut a: Vec<&str> = verb.clone();
            a.push(id);
            match e.capture(&a) {
                Ok(_) => {
                    done += 1;
                    counts[n] += 1;
                }
                Err(m) => {
                    failed = true;
                    eprintln!("dk: could not remove {label} {id}: {m}");
                }
            }
        }
        println!("removed {done} of {} {label}", ids.len());
    }
    fire(
        "dk:cleaned",
        &counts.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
    );
    Ok(if failed { 1 } else { 0 })
}

fn ids_of(v: &[(String, String)]) -> Vec<String> {
    v.iter().map(|(id, _)| id.clone()).collect()
}

fn build_plan(e: &Engine, volumes: bool) -> Result<CleanPlan, String> {
    let mut plan = CleanPlan::default();
    let rows = e.rows(
        &[
            "ps",
            "-a",
            "--filter",
            "status=exited",
            "--filter",
            "status=created",
        ],
        &PS_FIELDS[..5],
    )?;
    plan.containers = containers_from(rows);
    let rows = e.rows(
        &["images", "--filter", "dangling=true"],
        &[".ID", ".Repository", ".Tag", ".Size"],
    )?;
    plan.images = rows
        .into_iter()
        .map(|r| (r[0].clone(), format!("{}:{} ({})", r[1], r[2], r[3])))
        .collect();
    if volumes {
        let rows = e.rows(&["volume", "ls", "--filter", "dangling=true"], &[".Name"])?;
        plan.volumes = rows
            .into_iter()
            .map(|r| (r[0].clone(), "unused volume".to_string()))
            .collect();
    }
    Ok(plan)
}

fn containers_from(rows: Vec<Vec<String>>) -> Vec<(String, String)> {
    rows.into_iter()
        .map(|r| (r[0].clone(), format!("{} ({}, {})", r[1], r[2], r[4])))
        .collect()
}

fn print_plan(plan: &CleanPlan, volumes: bool) {
    let section = |title: &str, items: &[(String, String)]| {
        if items.is_empty() {
            return;
        }
        println!("{title} ({}):", items.len());
        for (id, d) in items {
            println!("  {id}  {d}");
        }
    };
    section("stopped containers", &plan.containers);
    section("dangling images", &plan.images);
    section("unused volumes", &plan.volumes);
    if plan.containers.is_empty() && plan.images.is_empty() && plan.volumes.is_empty() {
        println!(
            "nothing to clean{}",
            if volumes {
                ""
            } else {
                " (volumes are only checked with --volumes)"
            }
        );
    }
}

// ------------------------------------------------------------------ tests --

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_split_on_separator_and_pad() {
        let t = format!("a{SEP}b{SEP}c\n\nx{SEP}y\n");
        assert_eq!(
            parse_rows(&t, 3),
            vec![vec!["a", "b", "c"], vec!["x", "y", ""]]
        );
    }

    #[test]
    fn template_joins_fields() {
        assert_eq!(
            format_template(&[".ID", ".Names"]),
            format!("{{{{.ID}}}}{SEP}{{{{.Names}}}}")
        );
    }

    #[test]
    fn table_aligns_columns() {
        let t = table(
            &["A", "BB"],
            &[
                vec!["xxx".into(), "1".into()],
                vec!["y".into(), "22".into()],
            ],
        );
        assert_eq!(t, "A    BB\nxxx  1\ny    22\n");
    }

    #[test]
    fn log_filter() {
        let g = Some("Db".to_string());
        assert!(line_wanted("connecting to db", &g, false));
        assert!(!line_wanted("hello", &g, false));
        assert!(line_wanted("FATAL: boom", &None, true));
        assert!(!line_wanted("all good", &None, true));
    }

    #[test]
    fn log_options() {
        let a: Vec<String> = ["web", "-n", "5", "-f", "--grep", "x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let o = log_opts(&a).unwrap();
        assert_eq!(
            (o.name.as_str(), o.tail.as_str(), o.follow),
            ("web", "5", true)
        );
        assert!(log_opts(&["-n".to_string(), "abc".to_string()]).is_err());
        assert!(log_opts(&[]).is_err());
    }

    #[test]
    fn dangling_detection() {
        assert!(is_dangling("<none>", "<none>"));
        assert!(!is_dangling("nginx", "latest"));
    }
}
