//! `pkg`: a native IntentShell module that gives apt, dnf, pacman and Homebrew
//! one set of commands.
//!
//! The manager is found on the `PATH`; `PACKAGES_MANAGER` (apt, dnf, pacman or
//! brew) chooses one. Every change shows the command it runs and asks first.

#[path = "../modcommon/lib.rs"]
mod common;

use common::*;
use std::collections::HashMap;

const VERSION: &str = "0.8.0";
const DESCRIPTION: &str = "One command for apt, dnf, pacman and Homebrew packages";

const HELP: &str = "\
pkg - packages, the same way on apt, dnf, pacman and Homebrew

  pkg search TEXT [--json]            packages whose name or description matches
  pkg list [-e] [--json] [FILTER]     installed packages (-e: only those you asked for)
  pkg outdated [--json] [FILTER]      installed packages with a newer version
  pkg info NAME                       details of a package
  pkg files NAME                      files an installed package owns
  pkg owner PATH|COMMAND              which package a file belongs to
  pkg install NAME... [-y] [-n]       install
  pkg remove NAME... [--purge] [-y] [-n]
                                      remove (--purge: settings too, on apt and pacman)
  pkg upgrade [NAME...] [-y] [-n]     upgrade everything, or only NAME
  pkg orphans [--remove] [-y]         dependencies nothing needs any more
  pkg refresh                         update the list of available packages
  pkg manager [--json]                which package manager is used

Changes show the command first and ask. -y (--yes) skips the question, and is
needed in scripts. -n (--dry-run) only shows what would happen.
Set PACKAGES_MANAGER to apt, dnf, pacman or brew to choose one.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(match args.first().map(String::as_str) {
        Some("--ish-manifest") => {
            println!(
                "description: {DESCRIPTION}\nversion: {VERSION}\ncommand: pkg\ninfo: packages"
            );
            0
        }
        Some("--ish-info") => info(),
        Some("pkg") => finish("pkg", dispatch(&args[1..])),
        _ => {
            eprintln!("ish-module-packages: run it through IntentShell: module load packages");
            2
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Manager {
    Apt,
    Dnf,
    Pacman,
    Brew,
}
use Manager::*;

impl Manager {
    const ALL: [Manager; 4] = [Apt, Dnf, Pacman, Brew];

    fn name(self) -> &'static str {
        match self {
            Apt => "apt",
            Dnf => "dnf",
            Pacman => "pacman",
            Brew => "brew",
        }
    }

    /// The program whose presence means this manager is in use.
    fn program(self) -> &'static str {
        match self {
            Apt => "apt-get",
            m => m.name(),
        }
    }

    fn detect() -> Result<Manager, String> {
        if let Some(want) = env_var("PACKAGES_MANAGER") {
            let m = Manager::ALL
                .into_iter()
                .find(|m| m.name() == want)
                .ok_or_else(|| {
                    format!("PACKAGES_MANAGER={want}: expected apt, dnf, pacman or brew")
                })?;
            return if have(m.program()) {
                Ok(m)
            } else {
                Err(format!("{} is not installed", m.program()))
            };
        }
        Manager::ALL
            .into_iter()
            .find(|m| have(m.program()))
            .ok_or_else(|| "no supported package manager found (apt, dnf, pacman, brew)".into())
    }

    /// Homebrew refuses to run as root; the others need it for changes.
    fn as_root<'a>(self, argv: &[&'a str]) -> Vec<&'a str> {
        if self == Brew {
            argv.to_vec()
        } else {
            elevated(argv)
        }
    }
}

fn info() -> i32 {
    match Manager::detect() {
        Ok(m) => {
            println!("manager={}", m.name());
            if let Ok(l) = installed(m) {
                println!("installed={}", l.len());
            }
        }
        Err(_) => println!("manager=none"),
    }
    0
}

fn dispatch(args: &[String]) -> Outcome {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    if matches!(sub, "help" | "-h" | "--help") {
        print!("{HELP}");
        return Ok(0);
    }
    let rest = Args::new(&args[1..]);
    let run: fn(Manager, Args) -> Outcome = match sub {
        "search" => cmd_search,
        "list" | "ls" => cmd_list,
        "outdated" => cmd_outdated,
        "info" | "show" => cmd_info,
        "files" => cmd_files,
        "owner" => cmd_owner,
        "install" | "add" => cmd_install,
        "remove" | "rm" => cmd_remove,
        "upgrade" => cmd_upgrade,
        "orphans" => cmd_orphans,
        "refresh" | "update" => cmd_refresh,
        "manager" => cmd_manager,
        other => return Err(format!("unknown command '{other}' (try: pkg help)")),
    };
    run(Manager::detect()?, rest)
}

/// Package names go to a program run as root: no options, no shell characters.
fn valid_name(n: &str) -> bool {
    n.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '@')
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || "@._+:/-=~".contains(c))
}

fn names(a: Args, usage: &str) -> Result<Vec<String>, String> {
    let v = a.rest()?;
    if v.is_empty() {
        return Err(format!("usage: {usage}"));
    }
    check_names(&v)?;
    Ok(v)
}

fn check_names(v: &[String]) -> Result<(), String> {
    match v.iter().find(|n| !valid_name(n)) {
        Some(bad) => Err(format!("'{bad}' is not a package name")),
        None => Ok(()),
    }
}

fn one_name(a: Args, usage: &str) -> Result<String, String> {
    let mut v = names(a, usage)?;
    if v.len() > 1 {
        return Err(format!("usage: {usage}"));
    }
    Ok(v.remove(0))
}

// ---------------------------------------------------------------- looking --

fn cmd_search(m: Manager, mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let text = a.rest()?.join(" ");
    if text.is_empty() {
        return Err("usage: pkg search TEXT".into());
    }
    let c = output(&match m {
        Apt => vec!["apt-cache", "search", "--", &text],
        Dnf => vec!["dnf", "-q", "search", "--", &text],
        Pacman => vec!["pacman", "-Ss", "--", &text],
        Brew => vec!["brew", "search", "--", &text],
    })?;
    let rows = parse_search(m, &c.out);
    // Finding nothing is exit 1 for pacman and brew; a real failure says more.
    let err = c.err.trim();
    let none = err.is_empty() || err.contains("No matches") || err.contains("No formulae or casks");
    if c.code != 0 && rows.is_empty() && !none {
        return Err(err.to_string());
    }
    show(&["name", "description"], &rows, json);
    Ok(i32::from(rows.is_empty()))
}

fn parse_search(m: Manager, text: &str) -> Vec<Vec<String>> {
    let pair = |a: &str, b: &str| vec![a.trim().to_string(), b.trim().to_string()];
    let lines = text.lines().filter(|l| !l.trim().is_empty());
    let mut rows: Vec<Vec<String>> = match m {
        Apt => lines
            .filter_map(|l| l.split_once(" - "))
            .map(|(n, d)| pair(n, d))
            .collect(),
        // dnf 4: "name.arch : text" under "=== headings"; dnf 5: " name.arch<TAB>text".
        Dnf => lines
            .filter(|l| !l.starts_with('='))
            .filter_map(|l| l.split_once('\t').or_else(|| l.split_once(" : ")))
            .map(|(n, d)| pair(strip_arch(n.trim()), d))
            .collect(),
        Pacman => {
            let mut v: Vec<Vec<String>> = vec![];
            for l in lines {
                if l.starts_with(' ') {
                    if let Some(r) = v.last_mut() {
                        r[1] = l.trim().to_string();
                    }
                } else {
                    let full = l.split_whitespace().next().unwrap_or_default();
                    v.push(pair(full.rsplit('/').next().unwrap_or(full), ""));
                }
            }
            v
        }
        Brew => lines
            .filter(|l| !l.starts_with("==>"))
            .flat_map(str::split_whitespace)
            .map(|n| pair(n, ""))
            .collect(),
    };
    let mut seen = std::collections::HashSet::new();
    rows.retain(|r| seen.insert(r[0].clone()));
    rows
}

fn strip_arch(n: &str) -> &str {
    match n.rsplit_once('.') {
        Some((base, "x86_64" | "aarch64" | "noarch" | "i686" | "ppc64le" | "s390x" | "src")) => {
            base
        }
        _ => n,
    }
}

/// (name, version) of every installed package.
fn installed(m: Manager) -> Result<Vec<Vec<String>>, String> {
    let text = capture(&match m {
        Apt => vec![
            "dpkg-query",
            "-W",
            "-f",
            "${db:Status-Status} ${binary:Package} ${Version}\n",
        ],
        Dnf => vec!["rpm", "-qa", "--qf", "%{NAME} %{VERSION}-%{RELEASE}\n"],
        Pacman => vec!["pacman", "-Q"],
        Brew => vec!["brew", "list", "--versions"],
    })?;
    let mut rows: Vec<Vec<String>> = text
        .lines()
        .filter_map(|l| match m {
            // Removed packages whose settings remain are listed too: skip them.
            Apt => l.strip_prefix("installed "),
            _ => Some(l),
        })
        .filter_map(|l| l.split_once(' '))
        .map(|(n, v)| vec![n.to_string(), v.trim().to_string()])
        .collect();
    rows.sort();
    Ok(rows)
}

/// Names of the packages the user asked for, as opposed to dependencies.
fn chosen(m: Manager) -> Result<Vec<String>, String> {
    let text = capture(&match m {
        Apt => vec!["apt-mark", "showmanual"],
        Dnf => vec![
            "dnf",
            "-q",
            "repoquery",
            "--userinstalled",
            "--qf",
            "%{name}\n",
        ],
        Pacman => vec!["pacman", "-Qqe"],
        Brew => vec!["brew", "leaves", "--installed-on-request"],
    })?;
    Ok(words(&text))
}

fn words(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

fn cmd_list(m: Manager, mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let explicit = a.flag(&["-e", "--explicit"]);
    let filter = a.at_most_one("FILTER")?;
    let mut rows = installed(m)?;
    if explicit {
        let keep: std::collections::HashSet<String> = chosen(m)?.into_iter().collect();
        // dpkg writes "name:arch" for packages that can be installed per architecture.
        rows.retain(|r| {
            keep.contains(&r[0]) || r[0].split(':').next().is_some_and(|n| keep.contains(n))
        });
    }
    rows.retain(|r| matches(&r[..1], filter.as_deref()));
    show(&["name", "version"], &rows, json);
    Ok(0)
}

fn outdated(m: Manager) -> Result<Vec<Vec<String>>, String> {
    match m {
        Apt => Ok(parse_apt_upgradable(&capture(&[
            "apt",
            "list",
            "--upgradable",
        ])?)),
        Dnf => {
            // Exit 100 means there are updates.
            let c = output(&["dnf", "-q", "check-update"])?;
            if c.code != 0 && c.code != 100 {
                return Err(c.err.trim().to_string());
            }
            let have: HashMap<String, String> = installed(m)?
                .into_iter()
                .map(|r| (r[0].clone(), r[1].clone()))
                .collect();
            Ok(parse_dnf_updates(&c.out, &have))
        }
        Pacman => {
            // checkupdates (pacman-contrib) looks at fresh lists without touching the system's.
            let c = if have("checkupdates") {
                output(&["checkupdates"])?
            } else {
                output(&["pacman", "-Qu"])?
            };
            Ok(parse_arrow_list(&c.out))
        }
        Brew => parse_brew_outdated(&capture(&["brew", "outdated", "--json=v2"])?),
    }
}

/// `name/suite new arch [upgradable from: old]`
fn parse_apt_upgradable(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once('/')?;
            let old = rest.split_once("upgradable from: ")?.1;
            let new = rest.split_whitespace().nth(1)?;
            Some(vec![
                name.into(),
                old.trim_end_matches(']').into(),
                new.into(),
            ])
        })
        .collect()
}

fn parse_dnf_updates(text: &str, have: &HashMap<String, String>) -> Vec<Vec<String>> {
    text.lines()
        .take_while(|l| !l.to_lowercase().starts_with("obsoleting"))
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() != 3 || !f[0].contains('.') {
                return None;
            }
            let name = strip_arch(f[0]);
            // The epoch is not part of what rpm lists as installed.
            let new = f[1].split_once(':').map_or(f[1], |(_, v)| v);
            let old = have.get(name).cloned().unwrap_or_default();
            Some(vec![name.to_string(), old, new.to_string()])
        })
        .collect()
}

/// `name old -> new`
fn parse_arrow_list(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 4 && f[2] == "->").then(|| vec![f[0].into(), f[1].into(), f[3].into()])
        })
        .collect()
}

fn parse_brew_outdated(text: &str) -> Result<Vec<Vec<String>>, String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("unexpected output from brew: {e}"))?;
    let mut rows = vec![];
    for kind in ["formulae", "casks"] {
        for p in v[kind].as_array().into_iter().flatten() {
            let s = |k: &str| p[k].as_str().unwrap_or_default().to_string();
            let old = match &p["installed_versions"] {
                serde_json::Value::Array(a) => a
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                x => x.as_str().unwrap_or_default().to_string(),
            };
            rows.push(vec![s("name"), old, s("current_version")]);
        }
    }
    Ok(rows)
}

fn cmd_outdated(m: Manager, mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let filter = a.at_most_one("FILTER")?;
    let mut rows = outdated(m)?;
    rows.retain(|r| matches(&r[..1], filter.as_deref()));
    if rows.is_empty() && !json {
        println!("everything is up to date");
    } else {
        show(&["name", "installed", "available"], &rows, json);
    }
    if !json && m == Pacman && !have("checkupdates") {
        eprintln!("pkg: as of the last `pkg upgrade`; install pacman-contrib for a fresh answer");
    }
    Ok(0)
}

fn cmd_info(m: Manager, a: Args) -> Outcome {
    let n = one_name(a, "pkg info NAME")?;
    match m {
        Apt => inherit(&["apt-cache", "show", "--no-all-versions", &n]),
        Dnf => inherit(&["dnf", "-q", "info", &n]),
        Pacman => {
            // Installed details when it is installed, else what the repository says.
            let local = output(&["pacman", "-Qi", &n])?;
            if local.code == 0 {
                print!("{}", local.out);
                return Ok(0);
            }
            inherit(&["pacman", "-Si", &n])
        }
        Brew => inherit(&["brew", "info", &n]),
    }
}

fn cmd_files(m: Manager, a: Args) -> Outcome {
    let n = one_name(a, "pkg files NAME")?;
    inherit(&match m {
        Apt => vec!["dpkg", "-L", &n],
        Dnf => vec!["rpm", "-ql", &n],
        Pacman => vec!["pacman", "-Qlq", &n],
        Brew => vec!["brew", "list", &n],
    })
}

fn cmd_owner(m: Manager, a: Args) -> Outcome {
    let what = a
        .at_most_one("PATH")?
        .ok_or("usage: pkg owner PATH|COMMAND")?;
    let path = if what.contains('/') {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(&what)
    } else {
        find_in_path(&what).ok_or_else(|| format!("no command '{what}' on the PATH"))?
    };
    if !path.exists() {
        return Err(format!("{}: no such file", path.display()));
    }
    let real = path.canonicalize().unwrap_or_else(|_| path.clone());
    if m == Brew {
        return match cellar_name(&real.to_string_lossy()) {
            Some(n) => {
                println!("{n}");
                Ok(0)
            }
            None => Err(format!("{} was not installed by brew", path.display())),
        };
    }
    // With a merged /usr, dpkg may know /usr/bin/x as /bin/x and the other way round.
    let mut tries = vec![path.display().to_string(), real.display().to_string()];
    for t in tries.clone() {
        match t.strip_prefix("/usr") {
            Some(short) => tries.push(short.to_string()),
            None => tries.push(format!("/usr{t}")),
        }
    }
    for t in &tries {
        let c = output(&match m {
            Apt => vec!["dpkg", "-S", t],
            Dnf => vec!["rpm", "-qf", "--qf", "%{NAME}\n", t],
            _ => vec!["pacman", "-Qqo", t],
        })?;
        if c.code == 0 {
            let line = c.out.lines().next().unwrap_or_default();
            // dpkg: "name: /path" or "name:arch: /path"
            println!("{}", line.split(": ").next().unwrap_or(line));
            return Ok(0);
        }
    }
    Err(format!("no package owns {}", path.display()))
}

/// `/opt/homebrew/Cellar/NAME/VERSION/...` or `.../Caskroom/NAME/...`
fn cellar_name(path: &str) -> Option<&str> {
    let mut parts = path.split('/');
    parts.find(|p| *p == "Cellar" || *p == "Caskroom")?;
    parts.next()
}

fn cmd_manager(m: Manager, mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    a.rest()?;
    let path = find_in_path(m.program()).unwrap_or_default();
    let row = vec![m.name().to_string(), path.display().to_string()];
    show(&["manager", "path"], &[row], json);
    Ok(0)
}

// --------------------------------------------------------------- changing --

struct Change {
    yes: bool,
    dry: bool,
}

impl Change {
    fn take(a: &mut Args) -> Change {
        Change {
            yes: a.flag(&["-y", "--yes"]),
            dry: a.flag(&["-n", "--dry-run"]),
        }
    }
}

/// Show what `argv` would do where the manager can say so without root.
fn preview(m: Manager, argv: &[&str]) -> Result<(), String> {
    match m {
        Apt => {
            let mut v = vec!["apt-get", "-s"];
            v.extend_from_slice(&argv[1..]);
            let (add, up, del) = parse_apt_simulation(&capture(&v)?);
            for (label, list) in [("install", add), ("upgrade", up), ("remove", del)] {
                if !list.is_empty() {
                    println!("{label} ({}): {}", list.len(), list.join(" "));
                }
            }
        }
        Pacman => {
            let mut v = argv.to_vec();
            v.extend(["--print", "--print-format", "  %n %v"]);
            print!("{}", capture(&v)?);
        }
        Brew => {
            let mut v = argv.to_vec();
            v.push("--dry-run");
            // `brew uninstall` has no dry run; the command line says it all.
            if argv[1] != "uninstall" {
                print!("{}", capture(&v)?);
            }
        }
        Dnf => {}
    }
    Ok(())
}

/// Lines `Inst NAME [OLD] (NEW ...)` and `Remv NAME [OLD]` of `apt-get -s`.
fn parse_apt_simulation(text: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut add, mut up, mut del) = (vec![], vec![], vec![]);
    for l in text.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        match f.as_slice() {
            ["Inst", n, old, ..] if old.starts_with('[') => up.push(n.to_string()),
            ["Inst", n, ..] => add.push(n.to_string()),
            ["Remv" | "Purg", n, ..] if !del.contains(&n.to_string()) => del.push(n.to_string()),
            _ => {}
        }
    }
    (add, up, del)
}

/// Preview, confirm and run one change; `yes_flag` makes the manager itself not ask.
fn change(m: Manager, c: &Change, argv: &[&str], yes_flag: Option<&str>) -> Outcome {
    let shown_cmd = m.as_root(argv);
    println!("command: {}", shown(&shown_cmd));
    if m == Dnf {
        // dnf needs root even to look, and asks after its own summary.
        if !c.yes && !c.dry && !interactive() {
            confirm("", false)?;
        }
        let mut v = argv.to_vec();
        if c.dry {
            v.push("--assumeno");
        } else if c.yes {
            v.push("-y");
        }
        let code = inherit(&m.as_root(&v))?;
        return Ok(if c.dry { 0 } else { code });
    }
    preview(m, argv)?;
    if c.dry {
        return Ok(0);
    }
    confirm("Go ahead?", c.yes)?;
    let mut v = argv.to_vec();
    v.extend(yes_flag);
    inherit(&m.as_root(&v))
}

fn yes_flag(m: Manager) -> Option<&'static str> {
    match m {
        Apt | Dnf => Some("-y"),
        Pacman => Some("--noconfirm"),
        Brew => None,
    }
}

fn run_change(m: Manager, c: &Change, base: &[&str], names: &[String], event: &str) -> Outcome {
    let mut argv = base.to_vec();
    argv.extend(names.iter().map(String::as_str));
    let code = change(m, c, &argv, yes_flag(m))?;
    if code == 0 && !c.dry {
        fire(event, names);
    }
    Ok(code)
}

fn cmd_install(m: Manager, mut a: Args) -> Outcome {
    let c = Change::take(&mut a);
    let n = names(a, "pkg install NAME... [-y] [-n]")?;
    let base: &[&str] = match m {
        Apt => &["apt-get", "install"],
        Dnf => &["dnf", "install"],
        Pacman => &["pacman", "-S", "--needed"],
        Brew => &["brew", "install"],
    };
    run_change(m, &c, base, &n, "pkg:installed")
}

fn cmd_remove(m: Manager, mut a: Args) -> Outcome {
    let c = Change::take(&mut a);
    let purge = a.flag(&["--purge"]);
    let n = names(a, "pkg remove NAME... [--purge] [-y] [-n]")?;
    let base: &[&str] = match (m, purge) {
        (Apt, false) => &["apt-get", "remove"],
        (Apt, true) => &["apt-get", "purge"],
        (Dnf, _) => &["dnf", "remove"],
        (Pacman, false) => &["pacman", "-R"],
        (Pacman, true) => &["pacman", "-Rn"],
        (Brew, _) => &["brew", "uninstall"],
    };
    run_change(m, &c, base, &n, "pkg:removed")
}

fn cmd_upgrade(m: Manager, mut a: Args) -> Outcome {
    let c = Change::take(&mut a);
    let n = a.rest()?;
    check_names(&n)?;
    if m == Pacman && !n.is_empty() {
        return Err("Arch does not support upgrading single packages: run `pkg upgrade`".into());
    }
    let base: &[&str] = match (m, n.is_empty()) {
        (Apt, true) => &["apt-get", "upgrade"],
        (Apt, false) => &["apt-get", "install", "--only-upgrade"],
        (Dnf, _) => &["dnf", "upgrade"],
        // The dry run cannot refresh the lists, which would need root.
        (Pacman, _) if c.dry => &["pacman", "-Su"],
        (Pacman, _) => {
            println!("command: {}", shown(&m.as_root(&["pacman", "-Syu"])));
            // pacman lists the packages and asks itself, after refreshing.
            if !c.yes && !interactive() {
                confirm("", false)?;
            }
            let mut v = vec!["pacman", "-Syu"];
            if c.yes {
                v.push("--noconfirm");
            }
            let code = inherit(&m.as_root(&v))?;
            if code == 0 {
                fire("pkg:upgraded", &[]);
            }
            return Ok(code);
        }
        (Brew, _) => &["brew", "upgrade"],
    };
    run_change(m, &c, base, &n, "pkg:upgraded")
}

fn orphans(m: Manager) -> Result<Vec<String>, String> {
    Ok(match m {
        Apt => parse_apt_simulation(&capture(&["apt-get", "-s", "autoremove"])?).2,
        Dnf => words(&capture(&[
            "dnf",
            "-q",
            "repoquery",
            "--unneeded",
            "--qf",
            "%{name}\n",
        ])?),
        // Exit 1 means none.
        Pacman => words(&output(&["pacman", "-Qdtq"])?.out),
        Brew => words(&capture(&["brew", "autoremove", "--dry-run"])?)
            .into_iter()
            .filter(|l| !l.starts_with("==>"))
            .collect(),
    })
}

fn cmd_orphans(m: Manager, mut a: Args) -> Outcome {
    let c = Change::take(&mut a);
    let remove = a.flag(&["--remove"]);
    a.rest()?;
    let list = orphans(m)?;
    if list.is_empty() {
        println!("no orphaned packages");
        return Ok(0);
    }
    println!("{}", list.join("\n"));
    if !remove {
        println!("\nnothing was removed. Run `pkg orphans --remove` to remove them.");
        return Ok(0);
    }
    let base: &[&str] = match m {
        Apt => &["apt-get", "autoremove"],
        Dnf => &["dnf", "autoremove"],
        Pacman => &["pacman", "-Rns"],
        Brew => &["brew", "autoremove"],
    };
    let named: &[String] = if m == Pacman { &list } else { &[] };
    run_change(m, &c, base, named, "pkg:removed")
}

fn cmd_refresh(m: Manager, a: Args) -> Outcome {
    a.rest()?;
    match m {
        Apt => inherit(&elevated(&["apt-get", "update"])),
        Dnf => inherit(&elevated(&["dnf", "makecache"])),
        Pacman => Err(
            "Arch does not support refreshing without upgrading: run `pkg upgrade`, which does both"
                .into(),
        ),
        Brew => inherit(&["brew", "update"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_names() {
        for ok in [
            "ripgrep",
            "g++",
            "libc6:amd64",
            "user/tap/x",
            "python@3.12",
            "nginx=1.2-3~a",
        ] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["-o", "--root=/", "a;b", "a b", "", "$(x)"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn search_output_of_each_manager() {
        let r = parse_search(Apt, "ripgrep - fast grep - in Rust\n");
        assert_eq!(r, [["ripgrep", "fast grep - in Rust"]]);
        let four = "==== Name Matched: rg ====\nripgrep.x86_64 : Line search\n";
        let five =
            "Matched fields: name\n ripgrep.x86_64\tLine search\n ripgrep.src\tLine search\n";
        assert_eq!(parse_search(Dnf, four), [["ripgrep", "Line search"]]);
        assert_eq!(parse_search(Dnf, five), [["ripgrep", "Line search"]]);
        let r = parse_search(
            Pacman,
            "extra/ripgrep 14.1-1 [installed]\n    A search tool\n",
        );
        assert_eq!(r, [["ripgrep", "A search tool"]]);
        let r = parse_search(Brew, "==> Formulae\nripgrep\nripgrep-all\n");
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn outdated_output_of_each_manager() {
        let r = parse_apt_upgradable(
            "Listing...\ncurl/noble-updates 8.5.0-2 amd64 [upgradable from: 8.5.0-1]\n",
        );
        assert_eq!(r, [["curl", "8.5.0-1", "8.5.0-2"]]);
        let have = HashMap::from([("vim".to_string(), "9.0-1".to_string())]);
        let r = parse_dnf_updates(
            "\nvim.x86_64   2:9.1-1   updates\nObsoleting Packages\nold.noarch 1 x\n",
            &have,
        );
        assert_eq!(r, [["vim", "9.0-1", "9.1-1"]]);
        assert_eq!(parse_arrow_list("a 1 -> 2\n"), [["a", "1", "2"]]);
        let r = parse_brew_outdated(
            r#"{"formulae":[{"name":"jq","installed_versions":["1.6"],"current_version":"1.7"}],
                "casks":[{"name":"zed","installed_versions":"0.1","current_version":"0.2"}]}"#,
        )
        .unwrap();
        assert_eq!(r, [["jq", "1.6", "1.7"], ["zed", "0.1", "0.2"]]);
    }

    #[test]
    fn apt_simulation() {
        let (a, u, d) = parse_apt_simulation(
            "Inst new (1 x)\nInst old [1] (2 x)\nRemv gone [1]\nConf new (1 x)\nPurg gone [1]\n",
        );
        assert_eq!(
            (a, u, d),
            (vec!["new".into()], vec!["old".into()], vec!["gone".into()])
        );
    }

    #[test]
    fn brew_owner() {
        assert_eq!(
            cellar_name("/opt/homebrew/Cellar/jq/1.7/bin/jq"),
            Some("jq")
        );
        assert_eq!(cellar_name("/usr/bin/jq"), None);
    }
}
