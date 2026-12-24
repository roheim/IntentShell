//! Helpers shared by the native database modules (`postgres`, `mysql`).
//!
//! This is a plain source file, not a crate and not a module: each module binary
//! pulls it in with `#[path = "../dbcommon/lib.rs"] mod common;`. It uses only
//! `std` and `serde_json`, like the rest of IntentShell.
#![allow(dead_code)]

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ------------------------------------------------------------ manifest ------

/// Answer `--ish-manifest` (see `docs/src/modules.md`, "Native modules").
pub fn manifest(description: &str, version: &str, commands: &[&str]) -> String {
    let mut s = format!("description: {description}\nversion: {version}\n");
    for c in commands {
        s.push_str(&format!("command: {c}\n"));
    }
    s
}

// ---------------------------------------------------------- arguments ------

#[derive(Debug, Default)]
pub struct Args {
    pub pos: Vec<String>,
    pub flags: HashSet<String>,
    pub vals: HashMap<String, String>,
}

impl Args {
    /// `valued` lists the `--name VALUE` options; every other `--name` is a switch.
    /// `-y` is `--yes`, `-n N` is `--n N`. `--` ends option parsing.
    pub fn parse(raw: &[String], valued: &[&str]) -> Result<Args, String> {
        let mut a = Args::default();
        let mut i = 0;
        let mut rest = false;
        while i < raw.len() {
            let t = &raw[i];
            i += 1;
            if rest || !t.starts_with('-') || t == "-" {
                a.pos.push(t.clone());
                continue;
            }
            if t == "--" {
                rest = true;
                continue;
            }
            let name = if t == "-y" {
                "yes".to_string()
            } else if t == "-n" {
                "n".to_string()
            } else if let Some(n) = t.strip_prefix("--") {
                n.to_string()
            } else {
                return Err(format!("unknown option {t}"));
            };
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (name, None),
            };
            if valued.contains(&name.as_str()) {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        let v = raw
                            .get(i)
                            .cloned()
                            .ok_or(format!("--{name} needs a value"))?;
                        i += 1;
                        v
                    }
                };
                a.vals.insert(name, v);
            } else if inline.is_some() {
                return Err(format!("--{name} takes no value"));
            } else {
                a.flags.insert(name);
            }
        }
        Ok(a)
    }
    pub fn flag(&self, n: &str) -> bool {
        self.flags.contains(n)
    }
    pub fn val(&self, n: &str) -> Option<&str> {
        self.vals.get(n).map(|s| s.as_str())
    }
    pub fn num(&self, n: &str, default: u64) -> Result<u64, String> {
        match self.val(n) {
            None => Ok(default),
            Some(v) => v
                .parse::<u64>()
                .map_err(|_| format!("--{n} needs a number, got '{v}'")),
        }
    }
    pub fn pos(&self, i: usize) -> Option<&str> {
        self.pos.get(i).map(|s| s.as_str())
    }
}

// --------------------------------------------------------- validation ------

/// Names of databases, roles, tables and settings: letters, digits, `_ . - $`.
pub fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-$".contains(c))
        && !s.starts_with('-')
}

pub fn valid_path(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.chars().any(|c| c.is_control())
}

/// A configuration value we are willing to write: no quotes, newlines or `#`.
pub fn valid_conf_value(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c.is_control() || "'\"`#\\;$".contains(c))
}

/// Quote a string as a SQL literal (standard SQL: double the quotes).
pub fn sql_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

// ----------------------------------------------------------- running ------

#[derive(Debug, Clone)]
pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
    /// stderr if there is any, else stdout; trimmed.
    pub fn msg(&self) -> String {
        let e = self.stderr.trim();
        if e.is_empty() {
            self.stdout.trim().to_string()
        } else {
            e.to_string()
        }
    }
}

pub type Env = Vec<(String, String)>;

/// Run a program, capturing output. Code 127 if it cannot start, 124 on timeout.
pub fn run(
    prog: &str,
    args: &[String],
    env: &[(String, String)],
    timeout: Duration,
    stdin: Option<&Path>,
) -> Out {
    let mut c = Command::new(prog);
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    match stdin {
        Some(p) => match fs::File::open(p) {
            Ok(f) => c.stdin(Stdio::from(f)),
            Err(e) => {
                return Out {
                    code: 1,
                    stdout: String::new(),
                    stderr: format!("{}: {e}", p.display()),
                }
            }
        },
        None => c.stdin(Stdio::null()),
    };
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            return Out {
                code: 127,
                stdout: String::new(),
                stderr: format!("{prog}: {e}"),
            }
        }
    };
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    // A daemon started by the command (pg_ctl start) keeps the pipes open after the
    // command itself has exited, so the readers are only waited for a moment.
    let (tx1, rx1) = std::sync::mpsc::channel();
    let (tx2, rx2) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let mut chunk = [0u8; 8192];
        while let Ok(n) = so.read(&mut chunk) {
            if n == 0 {
                break;
            }
            b.extend_from_slice(&chunk[..n]);
            let _ = tx1.send(b.clone());
        }
        let _ = tx1.send(b);
    });
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let mut chunk = [0u8; 8192];
        while let Ok(n) = se.read(&mut chunk) {
            if n == 0 {
                break;
            }
            b.extend_from_slice(&chunk[..n]);
            let _ = tx2.send(b.clone());
        }
        let _ = tx2.send(b);
    });
    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(1),
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break 124;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break 1,
        }
    };
    let grace = Duration::from_millis(1500);
    let drain = |rx: std::sync::mpsc::Receiver<Vec<u8>>| {
        let mut last = Vec::new();
        let until = Instant::now() + grace;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(v) => last = v,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&last).to_string()
    };
    let stdout = drain(rx1);
    let mut stderr = drain(rx2);
    if code == 124 {
        stderr.push_str(&format!("timed out after {}s\n", timeout.as_secs()));
    }
    Out {
        code,
        stdout,
        stderr,
    }
}

pub fn strs(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for d in std::env::split_paths(&path) {
        let p = d.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// `dirs` may end in `*`-style version directories: a directory entry whose path
/// is `PREFIX*` (e.g. `/usr/lib/postgresql/` + every child + `/bin`).
pub fn find_tool(name: &str, override_env: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Ok(p) = std::env::var(override_env) {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    if let Some(p) = find_in_path(name) {
        return Some(p);
    }
    for d in extra_dirs {
        let p = d.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Children of `dir` whose names sort highest first (newest version first).
pub fn children_desc(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort_by_key(|b| std::cmp::Reverse(version_key(b)));
    v
}

fn version_key(p: &Path) -> Vec<u64> {
    let n = p
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut key = Vec::new();
    let mut cur = String::new();
    for c in n.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            cur.push(c);
        } else if !cur.is_empty() {
            key.push(cur.parse().unwrap_or(0));
            cur.clear();
        }
    }
    key
}

// ---------------------------------------------------------- privilege ------

pub fn is_root() -> bool {
    if let Ok(v) = std::env::var("ISH_DB_FAKE_ROOT") {
        return v == "1";
    }
    let o = run("id", &strs(&["-u"]), &[], Duration::from_secs(5), None);
    o.ok() && o.stdout.trim() == "0"
}

/// Should privileged steps be prefixed with `sudo`? `mode` is the module's
/// `*_SUDO` setting: `0` never, `1` always, empty = when not root.
pub fn use_sudo(mode: &str, brew: bool) -> bool {
    match mode {
        "0" => false,
        "1" => true,
        _ => !brew && !is_root() && find_in_path("sudo").is_some(),
    }
}

pub fn priv_cmd(sudo: bool, prog: &str, args: &[String]) -> (String, Vec<String>) {
    if sudo {
        let mut v = vec!["-n".to_string(), prog.to_string()];
        v.extend_from_slice(args);
        ("sudo".to_string(), v)
    } else {
        (prog.to_string(), args.to_vec())
    }
}

pub fn run_priv(sudo: bool, prog: &str, args: &[String], timeout: Duration) -> Out {
    let (p, a) = priv_cmd(sudo, prog, args);
    run(&p, &a, &[], timeout, None)
}

// -------------------------------------------------------------- files ------

/// Read a file, through `sudo cat` when we may not read it ourselves.
pub fn read_file(path: &Path, sudo: bool) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && sudo => {
            let o = run_priv(
                true,
                "cat",
                &[path.display().to_string()],
                Duration::from_secs(10),
            );
            if o.ok() {
                Ok(o.stdout)
            } else {
                Err(format!("{}: {}", path.display(), o.msg()))
            }
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Replace a file's content in place (keeping owner and mode), through `sudo cp`
/// when we may not write it ourselves.
pub fn write_file(path: &Path, content: &str, sudo: bool) -> Result<(), String> {
    match fs::write(path, content) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && sudo => {
            let tmp =
                std::env::temp_dir().join(format!("ish-db-{}-{}", std::process::id(), now_secs()));
            fs::write(&tmp, content).map_err(|e| format!("{}: {e}", tmp.display()))?;
            let o = run_priv(
                true,
                "cp",
                &[tmp.display().to_string(), path.display().to_string()],
                Duration::from_secs(10),
            );
            let _ = fs::remove_file(&tmp);
            if o.ok() {
                Ok(())
            } else {
                Err(format!("{}: {}", path.display(), o.msg()))
            }
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn make_dir(path: &Path, sudo: bool) -> Result<(), String> {
    match fs::create_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && sudo => {
            let o = run_priv(
                true,
                "mkdir",
                &strs(&["-p", &path.display().to_string()]),
                Duration::from_secs(10),
            );
            if o.ok() {
                Ok(())
            } else {
                Err(format!("{}: {}", path.display(), o.msg()))
            }
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Create a private (0600) file, refusing to overwrite.
pub fn create_private(path: &Path, content: &str) -> Result<(), String> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(content.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS` in UTC.
pub fn stamp(secs: u64) -> String {
    let (y, m, d) = civil(secs / 86400);
    let r = secs % 86400;
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        r / 3600,
        r % 3600 / 60,
        r % 60
    )
}

/// Days since 1970-01-01 to (year, month, day).
pub fn civil(days: u64) -> (i64, u32, u32) {
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ------------------------------------------------- configuration files ------

fn strip_comment(v: &str) -> &str {
    // a '#' that starts the value or follows whitespace, outside quotes
    let mut q: Option<char> = None;
    let mut prev_ws = true;
    for (i, c) in v.char_indices() {
        match q {
            Some(qc) if c == qc => q = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => q = Some(c),
            None if c == '#' && prev_ws => return &v[..i],
            _ => {}
        }
        prev_ws = c.is_whitespace();
    }
    v
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    for q in ['\'', '"'] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return v[1..v.len() - 1].replace("''", "'");
        }
    }
    v.to_string()
}

pub fn norm_key(k: &str, dash_eq: bool) -> String {
    let k = k.trim().to_ascii_lowercase();
    if dash_eq {
        k.replace('-', "_")
    } else {
        k
    }
}

/// `Some((key, value))` for an assignment line (`key = value`, `key=value`, or
/// PostgreSQL's `key value`); `None` for blanks, comments and section headers.
pub fn parse_assignment(line: &str, dash_eq: bool) -> Option<(String, String)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') || t.starts_with(';') || t.starts_with('[') {
        return None;
    }
    let t = strip_comment(t).trim();
    let (k, v) = match t.find(|c: char| c == '=' || c.is_whitespace()) {
        Some(i) => {
            let rest = t[i..].trim_start();
            (&t[..i], rest.strip_prefix('=').unwrap_or(rest))
        }
        None => (t, ""),
    };
    if k.is_empty() {
        return None;
    }
    Some((norm_key(k, dash_eq), unquote(v)))
}

fn section_of(line: &str) -> Option<String> {
    let t = line.trim();
    if t.starts_with('[') && t.ends_with(']') {
        Some(t[1..t.len() - 1].trim().to_ascii_lowercase())
    } else {
        None
    }
}

/// Line index ranges `(start, end)` of the lines belonging to `section` (`None` =
/// the whole file).
fn section_ranges(lines: &[&str], section: Option<&str>) -> Vec<(usize, usize)> {
    let Some(sec) = section else {
        return vec![(0, lines.len())];
    };
    let mut out = Vec::new();
    let mut cur: Option<usize> = None;
    for (i, l) in lines.iter().enumerate() {
        if let Some(s) = section_of(l) {
            if let Some(st) = cur.take() {
                out.push((st, i));
            }
            if s == sec {
                cur = Some(i + 1);
            }
        }
    }
    if let Some(st) = cur {
        out.push((st, lines.len()));
    }
    out
}

/// The effective value of `key`: the last assignment wins.
pub fn conf_get(text: &str, section: Option<&str>, key: &str, dash_eq: bool) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let want = norm_key(key, dash_eq);
    let mut found = None;
    for (s, e) in section_ranges(&lines, section) {
        for l in &lines[s..e] {
            if let Some((k, v)) = parse_assignment(l, dash_eq) {
                if k == want {
                    found = Some(v);
                }
            }
        }
    }
    found
}

/// Refuse to drive the local service when the connection settings point at a
/// different server. `managed` is the port the configuration file sets (or the
/// default), `None` when no configuration file could be read.
pub fn check_service_target(
    host: Option<&str>,
    port: Option<&str>,
    managed: Option<u16>,
) -> Result<(), String> {
    if let Ok(via) = std::env::var(intentshell::tunnel::VIA_VAR) {
        return Err(format!(
            "service control only acts on the server of this machine, not the one reached through {via}"
        ));
    }
    let local = host.map_or(true, |h| {
        matches!(h, "" | "localhost" | "127.0.0.1" | "::1") || h.starts_with('/')
    });
    if !local {
        return Err(format!(
            "service control only acts on the server of this machine, not {}",
            host.unwrap_or_default()
        ));
    }
    if let (Some(p), Some(m)) = (port.and_then(|p| p.parse::<u16>().ok()), managed) {
        if p != m {
            return Err(format!(
                "the service on this machine uses port {m}, not {p}; point the CONF variable at the configuration file of that server, or unset the port"
            ));
        }
    }
    Ok(())
}

/// The service in `brew services list` output matching one of `prefixes`:
/// a started one if there is one, else the first.
pub fn pick_brew(list: &str, prefixes: &[&str]) -> Option<String> {
    let rows: Vec<(&str, &str)> = list
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?, w.next().unwrap_or("")))
        })
        .filter(|(n, _)| prefixes.iter().any(|p| n.starts_with(p)))
        .collect();
    rows.iter()
        .find(|(_, s)| *s == "started")
        .or(rows.first())
        .map(|(n, _)| n.to_string())
}

/// Set `key` to the already rendered `value`: replace the last assignment in
/// place, else append (creating `[section]` when needed).
pub fn conf_set(
    text: &str,
    section: Option<&str>,
    key: &str,
    value: &str,
    dash_eq: bool,
) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let want = norm_key(key, dash_eq);
    let mut last: Option<usize> = None;
    let ranges = section_ranges(&lines, section);
    for (s, e) in &ranges {
        for (i, l) in lines.iter().enumerate().take(*e).skip(*s) {
            if parse_assignment(l, dash_eq).is_some_and(|(k, _)| k == want) {
                last = Some(i);
            }
        }
    }
    let new_line = format!("{key} = {value}");
    let mut out: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    if let Some(i) = last {
        let indent: String = lines[i].chars().take_while(|c| c.is_whitespace()).collect();
        out[i] = format!("{indent}{new_line}");
    } else if let Some((s, e)) = ranges.last().copied() {
        // after the last non-blank line of the section
        let mut at = e;
        while at > s && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        out.insert(at, new_line);
    } else if let Some(sec) = section {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push(format!("[{sec}]"));
        out.push(new_line);
    } else {
        out.push(new_line);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Remove every assignment of `key` (in `section`). Returns the new text and how
/// many lines went.
pub fn conf_unset(text: &str, section: Option<&str>, key: &str, dash_eq: bool) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let want = norm_key(key, dash_eq);
    let ranges = section_ranges(&lines, section);
    let mut drop = HashSet::new();
    for (s, e) in &ranges {
        for (i, l) in lines.iter().enumerate().take(*e).skip(*s) {
            if parse_assignment(l, dash_eq).is_some_and(|(k, _)| k == want) {
                drop.insert(i);
            }
        }
    }
    let kept: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !drop.contains(i))
        .map(|(_, l)| *l)
        .collect();
    let mut s = kept.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    (s, drop.len())
}

/// Keys that must never be printed.
pub fn is_secret_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    ["password", "secret", "token", "passwd"]
        .iter()
        .any(|w| k.contains(w))
}

/// `text` with the value of every secret-looking assignment replaced by `***`.
pub fn redact_conf(text: &str, dash_eq: bool) -> String {
    text.lines()
        .map(|l| match parse_assignment(l, dash_eq) {
            Some((k, _)) if is_secret_key(&k) => {
                let indent: String = l.chars().take_while(|c| c.is_whitespace()).collect();
                format!("{indent}{k} = ***")
            }
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ------------------------------------------------ configuration backups ------

pub const KEEP_BACKUPS: usize = 20;

pub fn backup_dir(conf: &Path) -> PathBuf {
    let mut s = conf.as_os_str().to_os_string();
    s.push(".ish-backups");
    PathBuf::from(s)
}

/// Copy the configuration file into its backup directory; returns the id (file name).
pub fn checkpoint(conf: &Path, label: &str, sudo: bool) -> Result<String, String> {
    let text = read_file(conf, sudo)?;
    let dir = backup_dir(conf);
    make_dir(&dir, sudo)?;
    let mut id = format!("{}-{label}", stamp(now_secs()));
    let mut n = 1;
    while dir.join(&id).exists() {
        n += 1;
        id = format!("{}-{label}-{n}", stamp(now_secs()));
    }
    write_new(&dir.join(&id), &text, sudo)?;
    prune_backups(conf, sudo);
    Ok(id)
}

fn write_new(path: &Path, content: &str, sudo: bool) -> Result<(), String> {
    match create_private(path, content) {
        Ok(()) => Ok(()),
        Err(_) if sudo => write_file(path, content, true),
        Err(e) => Err(e),
    }
}

pub fn list_backups(conf: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(backup_dir(conf))
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn prune_backups(conf: &Path, sudo: bool) {
    let all = list_backups(conf);
    if all.len() > KEEP_BACKUPS {
        for old in &all[..all.len() - KEEP_BACKUPS] {
            let p = backup_dir(conf).join(old);
            if fs::remove_file(&p).is_err() && sudo {
                let _ = run_priv(
                    true,
                    "rm",
                    &strs(&["-f", &p.display().to_string()]),
                    Duration::from_secs(5),
                );
            }
        }
    }
}

/// Resolve `latest` or an id (or unique id prefix) to a backup file path.
pub fn find_backup(conf: &Path, id: &str) -> Result<PathBuf, String> {
    let all = list_backups(conf);
    if id == "latest" {
        return all
            .last()
            .map(|n| backup_dir(conf).join(n))
            .ok_or_else(|| "there are no checkpoints".to_string());
    }
    if all.iter().any(|n| n == id) {
        return Ok(backup_dir(conf).join(id));
    }
    let hits: Vec<&String> = all.iter().filter(|n| n.starts_with(id)).collect();
    match hits.len() {
        1 => Ok(backup_dir(conf).join(hits[0])),
        0 => Err(format!("no checkpoint '{id}' (see `config backups`)")),
        _ => Err(format!(
            "'{id}' matches {} checkpoints, be more specific",
            hits.len()
        )),
    }
}

// ------------------------------------------------------------- service ------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Systemd,
    Brew,
    Direct,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Systemd => "systemd",
            Kind::Brew => "brew",
            Kind::Direct => "direct",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "systemd" => Some(Kind::Systemd),
            "brew" => Some(Kind::Brew),
            "direct" => Some(Kind::Direct),
            _ => None,
        }
    }
    /// How the server is run on this machine.
    pub fn detect() -> Kind {
        if cfg!(target_os = "macos") && find_in_path("brew").is_some() {
            Kind::Brew
        } else if Path::new("/run/systemd/system").is_dir() && find_in_path("systemctl").is_some() {
            Kind::Systemd
        } else {
            Kind::Direct
        }
    }
}

pub fn systemd_has_unit(unit: &str) -> bool {
    let o = run(
        "systemctl",
        &strs(&["cat", &format!("{unit}.service")]),
        &[],
        Duration::from_secs(10),
        None,
    );
    o.ok()
}

pub fn systemd_active(unit: &str) -> bool {
    let o = run(
        "systemctl",
        &strs(&["is-active", unit]),
        &[],
        Duration::from_secs(10),
        None,
    );
    o.stdout.trim() == "active"
}

// ------------------------------------------------------------ output ------

pub fn human_bytes(n: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = n;
    let mut i = 0;
    while v.abs() >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} B", v as i64)
    } else {
        format!("{v:.1} {}", units[i])
    }
}

pub fn human_secs(s: u64) -> String {
    let (d, h, m, sec) = (s / 86400, s % 86400 / 3600, s % 3600 / 60, s % 60);
    if d > 0 {
        format!("{d}-{h:02}:{m:02}:{sec:02}")
    } else {
        format!("{h:02}:{m:02}:{sec:02}")
    }
}

pub fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut w: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            if i < w.len() {
                w[i] = w[i].max(c.chars().count());
            }
        }
    }
    let line = |cells: Vec<String>| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 == cells.len() {
                s.push_str(c);
            } else {
                s.push_str(&format!("{c:<width$}  ", width = w[i]));
            }
        }
        s.trim_end().to_string()
    };
    let mut out = line(headers.iter().map(|h| h.to_string()).collect());
    out.push('\n');
    for r in rows {
        out.push_str(&line(r.clone()));
        out.push('\n');
    }
    out
}

pub fn truncate(s: &str, n: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n {
        one
    } else {
        let t: String = one.chars().take(n.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

pub fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

// ------------------------------------------------------------- health ------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    pub fn tag(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub items: Vec<(Level, String, String)>,
}

impl Report {
    pub fn add(&mut self, level: Level, name: &str, msg: String) {
        self.items.push((level, name.to_string(), msg));
    }
    pub fn count(&self, l: Level) -> usize {
        self.items.iter().filter(|i| i.0 == l).count()
    }
    pub fn worst(&self) -> Level {
        self.items.iter().map(|i| i.0).max().unwrap_or(Level::Ok)
    }
    pub fn render(&self, what: &str) -> String {
        let mut s = String::new();
        for (l, _, m) in &self.items {
            s.push_str(&format!("  [{:^4}] {m}\n", l.tag()));
        }
        let (o, w, f) = (
            self.count(Level::Ok),
            self.count(Level::Warn),
            self.count(Level::Fail),
        );
        let verdict = match self.worst() {
            Level::Ok => "healthy",
            Level::Warn => "healthy, with warnings",
            Level::Fail => "NOT healthy",
        };
        s.push_str(&format!(
            "\n{what} is {verdict} ({o} ok, {w} warnings, {f} failures)\n"
        ));
        s
    }
    pub fn json(&self) -> Value {
        serde_json::json!({
            "status": match self.worst() { Level::Ok => "ok", Level::Warn => "warn", Level::Fail => "fail" },
            "ok": self.count(Level::Ok), "warnings": self.count(Level::Warn), "failures": self.count(Level::Fail),
            "checks": self.items.iter().map(|(l, n, m)| serde_json::json!({"level": l.tag().to_lowercase(), "check": n, "message": m})).collect::<Vec<_>>(),
        })
    }
    /// Exit status: 2 on failures, 1 on warnings with `strict`.
    pub fn exit_code(&self, strict: bool) -> i32 {
        match self.worst() {
            Level::Fail => 2,
            Level::Warn if strict => 1,
            _ => 0,
        }
    }
}

// ---------------------------------------------------------- prompting ------

/// Ask a yes/no question. `--yes` answers it; without a terminal the answer is no.
pub fn confirm(question: &str, yes: bool) -> bool {
    if yes {
        return true;
    }
    if !std::io::stdin().is_terminal() {
        eprintln!("{question} (not a terminal: pass --yes to go ahead)");
        return false;
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut l = String::new();
    std::io::stdin().read_line(&mut l).is_ok() && matches!(l.trim(), "y" | "Y" | "yes")
}

/// Require the user to type `word` (read from stdin, terminal or pipe).
pub fn confirm_typed(question: &str, word: &str) -> bool {
    eprint!("{question} Type {word} to continue: ");
    let _ = std::io::stderr().flush();
    let mut l = String::new();
    std::io::stdin().read_line(&mut l).is_ok() && l.trim() == word
}

// ------------------------------------------------------------- misc ------

pub fn env_or(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v,
        _ => default.to_string(),
    }
}

pub fn env_opt(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Last `n` lines of a file (reads at most the last 4 MB).
pub fn tail_file(path: &Path, n: usize) -> Result<Vec<String>, String> {
    use std::io::{Seek, SeekFrom};
    let mut f = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let max = 4 * 1024 * 1024;
    let from = len.saturating_sub(max);
    f.seek(SeekFrom::Start(from)).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(n);
    Ok(lines.split_off(skip))
}

/// Free kilobytes on the filesystem holding `path` (`df -Pk`).
pub fn disk_free(path: &Path) -> Option<(u64, u64)> {
    let o = run(
        "df",
        &strs(&["-Pk", &path.display().to_string()]),
        &[],
        Duration::from_secs(5),
        None,
    );
    if !o.ok() {
        return None;
    }
    let line = o.stdout.lines().nth(1)?;
    let f: Vec<&str> = line.split_whitespace().collect();
    let total: u64 = f.get(1)?.parse().ok()?;
    let avail: u64 = f.get(3)?.parse().ok()?;
    Some((total * 1024, avail * 1024))
}

/// Print rows as a table, or as a JSON array of objects (numbers stay numbers).
pub fn emit_rows(headers: &[&str], rows: &[Vec<String>], json: bool) {
    if json {
        let arr: Vec<Value> = rows
            .iter()
            .map(|r| {
                let mut m = serde_json::Map::new();
                for (i, h) in headers.iter().enumerate() {
                    let v = r.get(i).cloned().unwrap_or_default();
                    m.insert(h.to_lowercase().replace(' ', "_"), json_scalar(&v));
                }
                Value::Object(m)
            })
            .collect();
        print_json(&Value::Array(arr));
    } else {
        print!("{}", table(headers, rows));
    }
}

/// A number when the text is one (no leading zeros), else the string.
pub fn json_scalar(v: &str) -> Value {
    let plain = !v.is_empty()
        && !(v.len() > 1 && v.starts_with('0') && !v.starts_with("0."))
        && !v.starts_with('+');
    if plain {
        if let Ok(i) = v.parse::<i64>() {
            return Value::from(i);
        }
        if let Ok(f) = v.parse::<f64>() {
            if f.is_finite()
                && v.chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
            {
                return Value::from(f);
            }
        }
    }
    Value::from(v)
}

pub fn num(s: &str) -> f64 {
    s.trim().parse::<f64>().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_target_and_brew_choice() {
        assert!(check_service_target(None, None, Some(3306)).is_ok());
        assert!(check_service_target(Some("127.0.0.1"), Some("3306"), Some(3306)).is_ok());
        assert!(check_service_target(Some("db1"), None, Some(3306)).is_err());
        assert!(check_service_target(None, Some("3307"), Some(3306)).is_err());
        assert!(check_service_target(None, Some("3307"), None).is_ok());
        let list = "Name Status\nmariadb@10.6 none\nmariadb started me\n";
        assert_eq!(pick_brew(list, &["mariadb"]).as_deref(), Some("mariadb"));
        assert_eq!(pick_brew("x none", &["mariadb"]), None);
    }

    #[test]
    fn args_parse_flags_and_values() {
        let raw = strs(&["a", "--json", "--top", "5", "-n", "3", "--db=x", "-y", "b"]);
        let a = Args::parse(&raw, &["top", "n", "db"]).unwrap();
        assert_eq!(a.pos, vec!["a", "b"]);
        assert!(a.flag("json") && a.flag("yes"));
        assert_eq!(a.num("top", 1).unwrap(), 5);
        assert_eq!(a.val("db"), Some("x"));
        assert!(Args::parse(&strs(&["--top"]), &["top"]).is_err());
        assert!(Args::parse(&strs(&["-x"]), &[]).is_err());
    }

    #[test]
    fn pg_style_conf() {
        let t = "# c\nmax_connections = 100  # comment\nshared_buffers '128MB'\nlisten_addresses = 'localhost'\n";
        assert_eq!(
            conf_get(t, None, "max_connections", false).as_deref(),
            Some("100")
        );
        assert_eq!(
            conf_get(t, None, "shared_buffers", false).as_deref(),
            Some("128MB")
        );
        let s = conf_set(t, None, "max_connections", "200", false);
        assert!(s.contains("max_connections = 200\n") && !s.contains("100"));
        let s = conf_set(t, None, "work_mem", "8MB", false);
        assert!(s.ends_with("work_mem = 8MB\n"));
        let (s, n) = conf_unset(t, None, "shared_buffers", false);
        assert_eq!(n, 1);
        assert!(!s.contains("shared_buffers"));
    }

    #[test]
    fn mysql_style_conf_sections() {
        let t = "[client]\nport=3306\n\n[mysqld]\nbind-address = 127.0.0.1\nmax_connections=50\n\n[mysqldump]\nquick\n";
        assert_eq!(
            conf_get(t, Some("mysqld"), "bind_address", true).as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(conf_get(t, Some("mysqld"), "port", true), None);
        let s = conf_set(t, Some("mysqld"), "max_connections", "200", true);
        assert!(s.contains("max_connections = 200"));
        let s = conf_set(t, Some("mysqld"), "slow_query_log", "1", true);
        let i = s.find("slow_query_log").unwrap();
        assert!(i < s.find("[mysqldump]").unwrap() && i > s.find("max_connections").unwrap());
        let s = conf_set("[client]\nport=1\n", Some("mysqld"), "x", "1", true);
        assert!(s.ends_with("[mysqld]\nx = 1\n"));
    }

    #[test]
    fn redaction_and_validation() {
        assert_eq!(
            redact_conf("a = 1\nssl_key_password = hunter2", false),
            "a = 1\nssl_key_password = ***"
        );
        assert!(
            valid_ident("my-db_1")
                && !valid_ident("a b")
                && !valid_ident("-x")
                && !valid_ident("a;b")
        );
        assert!(!valid_conf_value("a'b") && !valid_conf_value("") && valid_conf_value("128MB"));
        assert_eq!(sql_str("o'k"), "'o''k'");
    }

    #[test]
    fn dates_and_sizes() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_700_000_000), "20231114-221320");
        assert_eq!(human_bytes(1536.0), "1.5 KB");
        assert_eq!(human_secs(90061), "1-01:01:01");
    }

    #[test]
    fn report_verdict() {
        let mut r = Report::default();
        r.add(Level::Ok, "a", "fine".into());
        r.add(Level::Warn, "b", "meh".into());
        assert_eq!(r.exit_code(false), 0);
        assert_eq!(r.exit_code(true), 1);
        r.add(Level::Fail, "c", "bad".into());
        assert_eq!(r.exit_code(false), 2);
        assert!(r.render("X").contains("NOT healthy"));
    }
}
