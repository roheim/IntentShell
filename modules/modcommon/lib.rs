//! Shared helpers of the `packages`, `schedule`, `disk`, `certfw` and
//! `terraform` modules, which include this file with `#[path]`: finding and
//! running tools, tables and JSON, confirmation, and custom hook events.
#![allow(dead_code)]

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a command returns: its exit status, or a message printed as `CMD: MESSAGE`.
pub type Outcome = Result<i32, String>;

/// Report an outcome on behalf of `cmd` and turn it into an exit status.
pub fn finish(cmd: &str, r: Outcome) -> i32 {
    r.unwrap_or_else(|m| {
        eprintln!("{cmd}: {m}");
        1
    })
}

// ---------------------------------------------------------------- options --

/// The arguments of a subcommand: flags are taken out one by one, and
/// [`Args::rest`] rejects any that nobody asked for.
pub struct Args(Vec<String>);

impl Args {
    pub fn new(a: &[String]) -> Args {
        Args(a.to_vec())
    }

    /// Everything before a bare `--` is searched for options.
    fn end(&self) -> usize {
        self.0
            .iter()
            .position(|a| a == "--")
            .unwrap_or(self.0.len())
    }

    /// Take a flag without a value; true when it was given.
    pub fn flag(&mut self, names: &[&str]) -> bool {
        let end = self.end();
        let mut i = 0;
        let before = self.0.len();
        self.0.retain(|a| {
            i += 1;
            i > end || !names.contains(&a.as_str())
        });
        self.0.len() != before
    }

    /// Take an option with a value, `--name VALUE` or `--name=VALUE`.
    pub fn value(&mut self, names: &[&str]) -> Result<Option<String>, String> {
        let end = self.end();
        for i in 0..end {
            if names.contains(&self.0[i].as_str()) {
                if i + 1 >= end {
                    return Err(format!("{} needs a value", self.0[i]));
                }
                let v = self.0.remove(i + 1);
                self.0.remove(i);
                return Ok(Some(v));
            }
            if let Some((k, v)) = self.0[i].split_once('=') {
                if k.starts_with("--") && names.contains(&k) {
                    let v = v.to_string();
                    self.0.remove(i);
                    return Ok(Some(v));
                }
            }
        }
        Ok(None)
    }

    pub fn number<T: std::str::FromStr>(&mut self, names: &[&str]) -> Result<Option<T>, String> {
        match self.value(names)? {
            None => Ok(None),
            Some(v) => v
                .parse()
                .map(Some)
                .map_err(|_| format!("{} expects a number, got '{v}'", names[0])),
        }
    }

    /// The remaining words; an option left over is an error.
    pub fn rest(self) -> Result<Vec<String>, String> {
        let end = self.end();
        if let Some(bad) = self.0[..end]
            .iter()
            .find(|a| a.starts_with('-') && a.len() > 1)
        {
            return Err(format!("unknown option '{bad}'"));
        }
        let mut v = self.0;
        if end < v.len() {
            v.remove(end);
        }
        Ok(v)
    }

    /// At most one remaining word.
    pub fn at_most_one(self, what: &str) -> Result<Option<String>, String> {
        let mut v = self.rest()?;
        if v.len() > 1 {
            return Err(format!("only one {what} is allowed"));
        }
        Ok(v.pop())
    }
}

// ------------------------------------------------------------------ tools --

pub fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn home() -> Option<PathBuf> {
    env_var("HOME")
        .or_else(|| env_var("USERPROFILE"))
        .map(PathBuf::from)
}

/// Where this module keeps its own files: `$INTENTSHELL_HOME/NAME`.
pub fn state_dir(name: &str) -> Result<PathBuf, String> {
    let base = env_var("INTENTSHELL_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".intentshell")))
        .ok_or("HOME is not set")?;
    let d = base.join(name);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    Ok(d)
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    // System tools (ss, nft, ufw) are often outside an ordinary user's PATH.
    dirs.extend(["/usr/sbin", "/sbin", "/usr/local/sbin"].map(PathBuf::from));
    dirs.iter()
        .flat_map(|d| [d.join(name), d.join(format!("{name}.exe"))])
        .find(|p| is_executable(p))
}

pub fn have(name: &str) -> bool {
    find_in_path(name).is_some()
}

#[cfg(unix)]
pub fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
pub fn is_executable(p: &Path) -> bool {
    p.is_file()
}

fn command(argv: &[&str]) -> Command {
    let prog = find_in_path(argv[0]).unwrap_or_else(|| PathBuf::from(argv[0]));
    let mut c = Command::new(prog);
    c.args(&argv[1..]);
    c
}

pub struct Captured {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// Run a tool with plain English output and collect what it printed.
pub fn output(argv: &[&str]) -> Result<Captured, String> {
    let o = command(argv)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", argv[0]))?;
    Ok(Captured {
        code: o.status.code().unwrap_or(1),
        out: String::from_utf8_lossy(&o.stdout).to_string(),
        err: String::from_utf8_lossy(&o.stderr).to_string(),
    })
}

/// Like [`output`], but a failure becomes the tool's error message.
pub fn capture(argv: &[&str]) -> Result<String, String> {
    let c = output(argv)?;
    if c.code == 0 {
        return Ok(c.out);
    }
    let err = c.err.trim();
    Err(if err.is_empty() {
        format!("{} failed (exit {})", argv.join(" "), c.code)
    } else {
        err.to_string()
    })
}

/// Run with the terminal attached; returns the exit status.
pub fn inherit(argv: &[&str]) -> Outcome {
    let _ = std::io::stdout().flush();
    let s = command(argv)
        .status()
        .map_err(|e| format!("cannot run {}: {e}", argv[0]))?;
    Ok(s.code().unwrap_or(1))
}

/// Run `argv` with `text` on its standard input.
pub fn feed(argv: &[&str], text: &str) -> Result<(), String> {
    let mut child = command(argv)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", argv[0]))?;
    if let Some(mut i) = child.stdin.take() {
        i.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let s = child.wait().map_err(|e| e.to_string())?;
    if s.success() {
        Ok(())
    } else {
        Err(format!(
            "{} failed (exit {})",
            argv.join(" "),
            s.code().unwrap_or(1)
        ))
    }
}

pub fn is_root() -> bool {
    output(&["id", "-u"]).is_ok_and(|c| c.out.trim() == "0")
}

/// `argv` as root: unchanged for root, otherwise with `sudo` in front.
pub fn elevated<'a>(argv: &[&'a str]) -> Vec<&'a str> {
    let mut v = Vec::new();
    if !is_root() && have("sudo") {
        v.push("sudo");
    }
    v.extend_from_slice(argv);
    v
}

/// A command line as a person would type it.
pub fn shown(argv: &[&str]) -> String {
    argv.iter()
        .map(|a| {
            let plain = !a.is_empty()
                && a.chars()
                    .all(|c| c.is_alphanumeric() || "-_./:=@+,%".contains(c));
            if plain {
                a.to_string()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ----------------------------------------------------------- confirmation --

pub fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

fn read_answer(prompt: &str) -> String {
    eprint!("{prompt} ");
    let _ = std::io::stderr().flush();
    let mut s = String::new();
    let _ = std::io::stdin().lock().read_line(&mut s);
    s.trim().to_string()
}

/// Ask before a change. `yes` (the `--yes` flag) skips the question; without a
/// terminal and without `--yes` nothing happens and the caller gets an error.
pub fn confirm(question: &str, yes: bool) -> Result<(), String> {
    if yes {
        return Ok(());
    }
    if !interactive() {
        return Err("nothing was changed: add --yes to go ahead without a terminal".into());
    }
    match read_answer(&format!("{question} [y/N]"))
        .to_lowercase()
        .as_str()
    {
        "y" | "yes" => Ok(()),
        _ => Err("cancelled, nothing was changed".into()),
    }
}

/// Ask for `word` to be typed in full, for changes that destroy something.
pub fn confirm_word(question: &str, word: &str) -> Result<(), String> {
    if !interactive() {
        return Err("nothing was changed: this needs a terminal to confirm".into());
    }
    if read_answer(&format!("{question} Type '{word}' to continue:")) == word {
        Ok(())
    } else {
        Err("cancelled, nothing was changed".into())
    }
}

// ----------------------------------------------------------------- output --

pub fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (w, c) in widths.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (c, w) in cells.iter().zip(&widths) {
            s.push_str(&format!("{c:<w$}  "));
        }
        s.trim_end().to_string() + "\n"
    };
    let mut out = line(headers.to_vec());
    for r in rows {
        out.push_str(&line(r.iter().map(String::as_str).collect()));
    }
    out
}

/// Print rows as a table whose headers are the upper-cased keys, or as JSON.
pub fn show(keys: &[&str], rows: &[Vec<String>], json: bool) {
    if json {
        let arr: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| {
                keys.iter()
                    .zip(r)
                    .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.clone())))
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            })
            .collect();
        print_json(&arr.into());
    } else if rows.is_empty() {
        println!("(none)");
    } else {
        let heads: Vec<String> = keys
            .iter()
            .map(|k| k.to_uppercase().replace('_', " "))
            .collect();
        let heads: Vec<&str> = heads.iter().map(String::as_str).collect();
        print!("{}", table(&heads, rows));
    }
}

pub fn print_json(v: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

pub fn matches(row: &[String], filter: Option<&str>) -> bool {
    let Some(f) = filter else { return true };
    let f = f.to_lowercase();
    row.iter().any(|c| c.to_lowercase().contains(&f))
}

pub fn human(bytes: u64) -> String {
    let mut v = bytes as f64;
    for unit in ["B", "K", "M", "G", "T"] {
        if v < 1024.0 || unit == "T" {
            return if unit == "B" {
                format!("{bytes}B")
            } else {
                format!("{v:.1}{unit}")
            };
        }
        v /= 1024.0;
    }
    unreachable!()
}

/// Fire a custom event; the shell reads `ISH_EVENT_FILE` after the command.
pub fn fire(event: &str, args: &[String]) {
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

#[cfg(test)]
mod common_tests {
    use super::*;

    fn args(a: &[&str]) -> Args {
        Args(a.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn options_are_taken_and_leftovers_rejected() {
        let mut a = args(&["-n", "5", "x", "--json", "--min=3M", "--", "--json"]);
        assert_eq!(a.number::<usize>(&["-n"]).unwrap(), Some(5));
        assert!(a.flag(&["--json"]));
        assert!(!a.flag(&["--json"]));
        assert_eq!(a.value(&["--min"]).unwrap().as_deref(), Some("3M"));
        assert_eq!(a.rest().unwrap(), ["x", "--json"]);
        assert!(args(&["--nope"]).rest().is_err());
        assert!(args(&["-n"]).value(&["-n"]).is_err());
        assert!(args(&["a", "b"]).at_most_one("NAME").is_err());
    }

    #[test]
    fn sizes_and_quoting() {
        assert_eq!(human(512), "512B");
        assert_eq!(human(1536), "1.5K");
        assert_eq!(human(5 << 30), "5.0G");
        assert_eq!(shown(&["a", "b c", "it's"]), "a 'b c' 'it'\\''s'");
    }

    #[test]
    fn tables_align() {
        let t = table(&["A", "B"], &[vec!["xxx".into(), "1".into()]]);
        assert_eq!(t, "A    B\nxxx  1\n");
    }
}
