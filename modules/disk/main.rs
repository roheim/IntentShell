//! `space`: a native IntentShell module that finds what fills a drive and
//! cleans up what can be made again.
//!
//! Nothing outside a fixed list of caches and build directories is ever
//! deleted, and nothing at all without `--yes` or an answered question.

#[path = "../modcommon/lib.rs"]
mod common;
mod walk;

use common::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use walk::{size_of, Walk};

const VERSION: &str = "0.8.0";
const DESCRIPTION: &str = "Disk space: find what fills a drive and clean it up safely";

const HELP: &str = "\
space - what fills a drive, and safe cleanup

  space check [--warn PERCENT] [--json]    drives above PERCENT (85) full; exit 1 if any
  space top [DIR] [-n N] [--json]          the biggest things directly in DIR (here)
  space files [DIR] [-n N] [--min SIZE] [--older DAYS] [--json]
                                           the biggest files under DIR
  space deleted [--json]                   deleted files still open, so not yet freed (Linux)
  space clean [--only LIST] [--trash] [-y] [--json]
                                           package and tool caches, old logs, thumbnails
  space builds [DIR] [--older DAYS] [-y] [--json]
                                           build output untouched for DAYS (30):
                                           Rust target/, node_modules/, Python caches

clean and builds only list what they would delete until you confirm or add -y.
They touch nothing but caches and build output, which are made again when
needed. The trash is not, so it is included only with --trash.
SIZE is a number with K, M or G. Sizes are the space used on the disk; other
drives mounted under DIR are left out. Docker has its own: dk clean.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(match args.first().map(String::as_str) {
        Some("--ish-manifest") => {
            println!("description: {DESCRIPTION}\nversion: {VERSION}\ncommand: space");
            0
        }
        Some("space") => finish("space", dispatch(&args[1..])),
        _ => {
            eprintln!("ish-module-disk: run it through IntentShell: module load disk");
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
        "check" => cmd_check(rest),
        "top" => cmd_top(rest),
        "files" => cmd_files(rest),
        "deleted" => cmd_deleted(rest),
        "clean" => cmd_clean(rest),
        "builds" => cmd_builds(rest),
        other => Err(format!("unknown command '{other}' (try: space help)")),
    }
}

fn directory(a: Args) -> Result<PathBuf, String> {
    let d = PathBuf::from(a.at_most_one("DIR")?.unwrap_or_else(|| ".".into()));
    if d.is_dir() {
        Ok(d)
    } else {
        Err(format!("{}: not a directory", d.display()))
    }
}

/// `100M`, `2G`, `500K` or plain bytes.
fn parse_size(s: &str) -> Result<u64, String> {
    let t = s.trim().trim_end_matches(['B', 'b']).trim_end_matches('i');
    let (num, unit) = match t.chars().last() {
        Some(c) if c.is_ascii_alphabetic() => (&t[..t.len() - 1], c.to_ascii_uppercase()),
        _ => (t, 'B'),
    };
    let mult = match unit {
        'B' => 1u64,
        'K' => 1 << 10,
        'M' => 1 << 20,
        'G' => 1 << 30,
        'T' => 1 << 40,
        _ => return Err(format!("'{s}' is not a size (try 100M or 2G)")),
    };
    num.parse::<f64>()
        .ok()
        .filter(|n| *n >= 0.0 && n.is_finite())
        .map(|n| (n * mult as f64) as u64)
        .ok_or_else(|| format!("'{s}' is not a size (try 100M or 2G)"))
}

fn days_ago(days: u64) -> SystemTime {
    SystemTime::now()
        .checked_sub(Duration::from_secs(days.saturating_mul(86400)))
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

// ---------------------------------------------------------------- looking --

/// Size, used, available, percent and mount point from `df -Pk`.
fn parse_df(text: &str) -> Vec<(u64, u64, u64, u32, String)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let pct = l.split_whitespace().position(|w| {
                w.ends_with('%') && w[..w.len() - 1].bytes().all(|b| b.is_ascii_digit())
            })?;
            let f: Vec<&str> = l.split_whitespace().collect();
            if pct < 3 || f.len() <= pct + 1 {
                return None;
            }
            let kb = |s: &str| s.parse::<u64>().ok().map(|n| n * 1024);
            Some((
                kb(f[pct - 3])?,
                kb(f[pct - 2])?,
                kb(f[pct - 1])?,
                f[pct].trim_end_matches('%').parse().ok()?,
                f[pct + 1..].join(" "),
            ))
        })
        .collect()
}

/// Read-only images and kernel mounts are always "full" and mean nothing.
fn worth_checking(size: u64, mount: &str) -> bool {
    size > 0
        && ![
            "/snap/",
            "/proc",
            "/sys",
            "/dev",
            "/run",
            "/System/Volumes/VM",
        ]
        .iter()
        .any(|p| mount.starts_with(p))
}

fn cmd_check(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let warn = a.number::<u32>(&["--warn"])?.unwrap_or(85);
    a.rest()?;
    // df exits 1 when one mount cannot be read, and still lists the others.
    let mut rows = vec![];
    let mut seen = false;
    for (what, flags) in [("space", "-Pk"), ("files", "-Pi")] {
        // Only GNU df has -P with -i; elsewhere running out of inodes is not an issue.
        if what == "files" && !cfg!(target_os = "linux") {
            continue;
        }
        let text = output(&["df", flags])?.out;
        for (size, used, avail, pct, mount) in parse_df(&text) {
            if !worth_checking(size, &mount) {
                continue;
            }
            seen = true;
            if pct >= warn {
                let amount = |n: u64| match what {
                    "files" => (n / 1024).to_string(),
                    _ => human(n),
                };
                rows.push(vec![
                    mount,
                    what.to_string(),
                    format!("{pct}%"),
                    amount(used),
                    amount(avail),
                ]);
            }
        }
    }
    if !seen {
        return Err("df listed no drives".into());
    }
    if rows.is_empty() && !json {
        println!("every drive is below {warn}%");
    } else {
        show(&["mount", "limit", "used_pct", "used", "free"], &rows, json);
        if !json {
            println!("\nsee what fills one: space top {}", rows[0][0]);
        }
    }
    Ok(i32::from(!rows.is_empty()))
}

fn unreadable_note(n: usize) {
    if n > 0 {
        eprintln!("space: {n} directories could not be read, so the real numbers are higher");
    }
}

fn cmd_top(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let n = a.number::<usize>(&["-n"])?.unwrap_or(15);
    let dir = directory(a)?;
    let mut w = Walk::new(&dir)?;
    let sizes = w.children(&dir);
    let total: u64 = sizes.iter().map(|(_, s)| s).sum();
    let rows: Vec<Vec<String>> = sizes
        .iter()
        .take(n)
        .map(|(p, s)| {
            let pct = (*s as f64 * 100.0 / total.max(1) as f64).round();
            let slash = if p.is_dir() && !p.is_symlink() {
                "/"
            } else {
                ""
            };
            vec![human(*s), format!("{pct}%"), format!("{}{slash}", tidy(p))]
        })
        .collect();
    if json {
        let v: Vec<_> = sizes
            .iter()
            .take(n)
            .map(|(p, s)| serde_json::json!({"path": tidy(p), "bytes": s}))
            .collect();
        print_json(&v.into());
    } else {
        show(&["size", "share", "path"], &rows, false);
        println!("\n{} in {}", human(total), dir.display());
    }
    unreadable_note(w.unreadable);
    Ok(0)
}

/// Paths under the current directory read better without `./`.
fn tidy(p: &Path) -> String {
    p.strip_prefix(".").unwrap_or(p).display().to_string()
}

fn cmd_files(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let n = a.number::<usize>(&["-n"])?.unwrap_or(20);
    let min = a.value(&["--min"])?.map_or(Ok(0), |s| parse_size(&s))?;
    let before = a.number::<u64>(&["--older"])?.map(days_ago);
    let dir = directory(a)?;
    let mut w = Walk::new(&dir)?;
    let mut found: Vec<(u64, u64, PathBuf)> = vec![];
    w.files(&dir, &mut |p, m, size| {
        let modified = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if size >= min && before.map_or(true, |b| modified < b) {
            let age = modified.elapsed().map_or(0, |e| e.as_secs() / 86400);
            found.push((size, age, p.to_path_buf()));
            // Keep memory flat on trees with millions of files.
            if found.len() > n.saturating_mul(4).max(1000) {
                found.sort_by_key(|f| std::cmp::Reverse(f.0));
                found.truncate(n);
            }
        }
    });
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    found.truncate(n);
    if json {
        let v: Vec<_> = found
            .iter()
            .map(|(s, d, p)| serde_json::json!({"path": tidy(p), "bytes": s, "age_days": d}))
            .collect();
        print_json(&v.into());
    } else {
        let rows: Vec<Vec<String>> = found
            .iter()
            .map(|(s, d, p)| vec![human(*s), format!("{d}d"), tidy(p)])
            .collect();
        show(&["size", "age", "path"], &rows, false);
    }
    unreadable_note(w.unreadable);
    Ok(0)
}

/// Files that were deleted while a program had them open keep their space
/// until it closes them: the usual reason `df` and `du` disagree.
#[cfg(target_os = "linux")]
fn cmd_deleted(mut a: Args) -> Outcome {
    use std::os::unix::fs::MetadataExt;
    let json = a.flag(&["--json"]);
    a.rest()?;
    let mut rows: Vec<(u64, Vec<String>)> = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut hidden = 0;
    for proc in std::fs::read_dir("/proc")
        .map_err(|e| format!("/proc: {e}"))?
        .flatten()
    {
        let pid = proc.file_name().to_string_lossy().to_string();
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(proc.path().join("fd")) else {
            hidden += 1;
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let target = target.to_string_lossy().to_string();
            let Some(name) = target.strip_suffix(" (deleted)") else {
                continue;
            };
            let Ok(m) = std::fs::metadata(fd.path()) else {
                continue;
            };
            // Shared memory and sockets are not on a disk.
            if !m.is_file() || name.starts_with("/memfd:") || name.starts_with("/dev/shm") {
                continue;
            }
            if m.blocks() == 0 || !seen.insert((m.dev(), m.ino())) {
                continue;
            }
            let comm = std::fs::read_to_string(proc.path().join("comm")).unwrap_or_default();
            let bytes = m.blocks() * 512;
            rows.push((
                bytes,
                vec![
                    human(bytes),
                    pid.clone(),
                    comm.trim().to_string(),
                    name.to_string(),
                ],
            ));
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    let total: u64 = rows.iter().map(|r| r.0).sum();
    let rows: Vec<Vec<String>> = rows.into_iter().map(|r| r.1).collect();
    if rows.is_empty() && !json {
        println!("no deleted files are held open");
    } else {
        show(&["size", "pid", "program", "path"], &rows, json);
        if !json {
            println!("\n{} is freed when these programs restart", human(total));
        }
    }
    if hidden > 0 {
        eprintln!("space: {hidden} processes of other users could not be read (try with sudo)");
    }
    Ok(0)
}

#[cfg(not(target_os = "linux"))]
fn cmd_deleted(_: Args) -> Outcome {
    Err("this works only on Linux (elsewhere, try: lsof +L1)".into())
}

// --------------------------------------------------------------- cleaning --

/// How something is cleaned.
enum How {
    /// Delete what is inside these directories.
    Empty(Vec<PathBuf>),
    /// Let the tool that owns the files do it.
    Tool(Vec<&'static str>, bool),
}

struct Target {
    name: &'static str,
    what: &'static str,
    bytes: u64,
    how: How,
}

fn clean_targets(trash: bool) -> Vec<Target> {
    let Some(h) = home() else { return vec![] };
    let mac = cfg!(target_os = "macos");
    let cache = if mac {
        h.join("Library/Caches")
    } else {
        env_var("XDG_CACHE_HOME").map_or(h.join(".cache"), PathBuf::from)
    };
    let cargo = env_var("CARGO_HOME").map_or(h.join(".cargo"), PathBuf::from);
    let mut own: Vec<(&'static str, &'static str, Vec<PathBuf>)> = vec![
        ("pip", "Python package downloads", vec![cache.join("pip")]),
        (
            "npm",
            "npm package downloads",
            vec![h.join(".npm/_cacache")],
        ),
        (
            "yarn",
            "Yarn package downloads",
            vec![cache.join(if mac { "Yarn" } else { "yarn" })],
        ),
        (
            "cargo",
            "Rust crate downloads",
            vec![cargo.join("registry/cache"), cargo.join("registry/src")],
        ),
        ("go", "Go build cache", vec![cache.join("go-build")]),
        (
            "thumbnails",
            "image previews",
            vec![cache.join("thumbnails")],
        ),
    ];
    if trash {
        own.push((
            "trash",
            "deleted files, gone for good",
            if mac {
                vec![h.join(".Trash")]
            } else {
                let t = env_var("XDG_DATA_HOME").map_or(h.join(".local/share"), PathBuf::from);
                vec![t.join("Trash/files"), t.join("Trash/info")]
            },
        ));
    }
    let mut v: Vec<Target> = own
        .into_iter()
        .map(|(name, what, mut dirs)| {
            // A cache that is a link may lead anywhere, so it is left alone.
            dirs.retain(|d| d.is_dir() && !d.is_symlink());
            Target {
                name,
                what,
                bytes: dirs.iter().map(|d| size_of(d)).sum(),
                how: How::Empty(dirs),
            }
        })
        .collect();
    let mut tool = |name, what, dir: &str, argv: Vec<&'static str>, root: bool| {
        if have(argv[0]) {
            let bytes = size_of(Path::new(dir));
            let how = How::Tool(argv, root);
            v.push(Target {
                name,
                what,
                bytes,
                how,
            });
        }
    };
    tool(
        "apt",
        "downloaded packages",
        "/var/cache/apt/archives",
        vec!["apt-get", "clean"],
        true,
    );
    tool(
        "dnf",
        "downloaded packages",
        "/var/cache/dnf",
        vec!["dnf", "clean", "packages"],
        true,
    );
    // paccache keeps the last three versions, so a downgrade stays possible.
    tool(
        "pacman",
        "old downloaded packages",
        "/var/cache/pacman/pkg",
        vec!["paccache", "-r"],
        true,
    );
    if have("brew") {
        let dir = capture(&["brew", "--cache"]).unwrap_or_default();
        tool(
            "brew",
            "downloads and old versions",
            dir.trim(),
            vec!["brew", "cleanup"],
            false,
        );
    }
    tool(
        "journal",
        "system logs older than two weeks",
        "/var/log/journal",
        vec!["journalctl", "--vacuum-time=2weeks"],
        true,
    );
    v.retain(|t| t.bytes > 0);
    v.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    v
}

fn cmd_clean(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let yes = a.flag(&["-y", "--yes"]);
    let mut trash = a.flag(&["--trash"]);
    let only = a.value(&["--only"])?;
    a.rest()?;
    const KNOWN: [&str; 12] = [
        "pip",
        "npm",
        "yarn",
        "cargo",
        "go",
        "thumbnails",
        "trash",
        "apt",
        "dnf",
        "pacman",
        "brew",
        "journal",
    ];
    let wanted: Option<Vec<&str>> = only
        .as_deref()
        .map(|o| o.split(',').map(str::trim).collect());
    if let Some(bad) = wanted.iter().flatten().find(|w| !KNOWN.contains(w)) {
        return Err(format!("'{bad}' is not one of: {}", KNOWN.join(", ")));
    }
    trash |= wanted.as_ref().is_some_and(|w| w.contains(&"trash"));
    let mut targets = clean_targets(trash);
    if let Some(w) = &wanted {
        targets.retain(|t| w.contains(&t.name));
    }
    let rows: Vec<Vec<String>> = targets
        .iter()
        .map(|t| {
            let how = match &t.how {
                How::Empty(d) => d
                    .iter()
                    .map(|d| d.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                How::Tool(argv, _) => argv.join(" "),
            };
            vec![human(t.bytes), t.name.into(), t.what.into(), how]
        })
        .collect();
    if json && !yes {
        let v: Vec<_> = targets
            .iter()
            .zip(&rows)
            .map(|(t, r)| {
                serde_json::json!({"name": t.name, "what": t.what, "bytes": t.bytes, "how": r[3]})
            })
            .collect();
        print_json(&v.into());
        return Ok(0);
    }
    if targets.is_empty() {
        println!("nothing to clean");
        return Ok(0);
    }
    if !json {
        // A tool may keep part of what it owns, so its number is an upper limit.
        show(&["up_to", "name", "what", "where_or_command"], &rows, false);
    }
    if !go_ahead("Clean all of these?", yes)? {
        return Ok(0);
    }
    let (mut freed, mut failed) = (0u64, false);
    for t in &targets {
        let done = match &t.how {
            How::Empty(dirs) => dirs.iter().try_for_each(|d| empty_dir(d)),
            How::Tool(argv, root) => {
                let argv = if *root { elevated(argv) } else { argv.clone() };
                let ran = if json {
                    capture(&argv).map(|_| 0)
                } else {
                    inherit(&argv)
                };
                match ran {
                    Ok(0) => Ok(()),
                    Ok(c) => Err(format!("{} failed (exit {c})", shown(&argv))),
                    Err(e) => Err(e),
                }
            }
        };
        match done {
            Ok(()) => {
                let left = match &t.how {
                    How::Empty(dirs) => dirs.iter().map(|d| size_of(d)).sum(),
                    How::Tool(..) => clean_targets(false)
                        .iter()
                        .find(|n| n.name == t.name)
                        .map_or(0, |n| n.bytes),
                };
                freed += t.bytes.saturating_sub(left);
            }
            Err(e) => {
                failed = true;
                eprintln!("space: {}: {e}", t.name);
            }
        }
    }
    report(freed, json);
    Ok(i32::from(failed))
}

fn report(freed: u64, json: bool) {
    if json {
        print_json(&serde_json::json!({ "freed_bytes": freed }));
    } else {
        println!("freed {}", human(freed));
    }
    fire("space:cleaned", &[freed.to_string()]);
}

/// Ask in a terminal; a script without `--yes` gets the listing only.
fn go_ahead(question: &str, yes: bool) -> Result<bool, String> {
    if !yes && !interactive() {
        println!("\nnothing was deleted. Run again with --yes to delete these.");
        return Ok(false);
    }
    confirm(question, yes).map(|_| true)
}

/// Delete what is in `dir`, keeping the directory itself. Links are removed,
/// never followed.
fn empty_dir(dir: &Path) -> Result<(), String> {
    let mut first = None;
    for e in std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
    {
        if let Err(x) = delete(&e.path()) {
            first.get_or_insert(format!("{}: {x}", e.path().display()));
        }
    }
    first.map_or(Ok(()), Err)
}

fn delete(p: &Path) -> std::io::Result<()> {
    if p.symlink_metadata()?.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

// ----------------------------------------------------------------- builds --

/// Whether `dir` is build output that the project next to it can make again.
fn build_kind(dir: &Path) -> Option<&'static str> {
    let beside = |f: &str| dir.with_file_name(f).is_file();
    match dir.file_name()?.to_str()? {
        // Cargo tags its output directory; a hand-made `target` has no tag.
        "target" if beside("Cargo.toml") && dir.join("CACHEDIR.TAG").is_file() => Some("rust"),
        "node_modules" if beside("package.json") => Some("node"),
        "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" => Some("python"),
        _ => None,
    }
}

fn cmd_builds(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let yes = a.flag(&["-y", "--yes"]);
    let days = a.number::<u64>(&["--older"])?.unwrap_or(30);
    let dir = directory(a)?;
    let before = days_ago(days);
    let mut w = Walk::new(&dir)?;
    let mut found: Vec<(u64, u64, &'static str, PathBuf)> = vec![];
    w.dirs(&dir, &mut |p| {
        let Some(kind) = build_kind(p) else {
            return true;
        };
        let (bytes, newest) = walk::size_and_newest(p);
        if newest < before {
            let age = newest.elapsed().map_or(0, |e| e.as_secs() / 86400);
            found.push((bytes, age, kind, p.to_path_buf()));
        }
        false
    });
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.3.cmp(&b.3)));
    if json && !yes {
        let v: Vec<_> = found
            .iter()
            .map(|(s, d, k, p)| {
                serde_json::json!({"path": tidy(p), "kind": k, "bytes": s, "age_days": d})
            })
            .collect();
        print_json(&v.into());
        return Ok(0);
    }
    if found.is_empty() {
        println!("no build output older than {days} days");
        return Ok(0);
    }
    if !json {
        let rows: Vec<Vec<String>> = found
            .iter()
            .map(|(s, d, k, p)| vec![human(*s), format!("{d}d"), k.to_string(), tidy(p)])
            .collect();
        show(&["size", "unused", "kind", "path"], &rows, false);
        println!("\n{} in all", human(found.iter().map(|f| f.0).sum()));
    }
    if !go_ahead("Delete these directories?", yes)? {
        return Ok(0);
    }
    let (mut freed, mut failed) = (0, false);
    for (bytes, _, _, p) in &found {
        match delete(p) {
            Ok(()) => freed += bytes,
            Err(e) => {
                failed = true;
                eprintln!("space: {}: {e}", p.display());
            }
        }
    }
    report(freed, json);
    Ok(i32::from(failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("100M"), Ok(100 << 20));
        assert_eq!(parse_size("1.5g"), Ok(3 << 29));
        assert_eq!(parse_size("2GiB"), Ok(2 << 30));
        assert_eq!(parse_size("512"), Ok(512));
        for bad in ["", "M", "10X", "-5M"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn df_lines() {
        let linux = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 1000 900 100 90% /\nmap auto 0 0 0 - /x\n/dev/b 10 5 5 50% /My Drive\n";
        let r = parse_df(linux);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], (1_024_000, 921_600, 102_400, 90, "/".into()));
        assert_eq!(r[1].4, "/My Drive");
        assert!(!worth_checking(10, "/snap/core/1"));
        assert!(!worth_checking(0, "/x"));
        assert!(worth_checking(10, "/"));
    }
}
