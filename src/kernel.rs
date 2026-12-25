//! The `kernel` builtin: what kernel is running, its loaded modules, its
//! settings (`sysctl`) and its log.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::pattern::Pattern;
use crate::sysinfo;
use crate::table::{format_bytes, Table};

const USAGE: &str = "kernel [info | modules | params [PATTERN] | get NAME | set NAME=VALUE | log [-n LINES]] [--json]";

pub fn cmd(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let args: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| *a != "--json")
        .collect();
    let result = match args.as_slice() {
        [] | ["info"] => info(json),
        ["modules"] => modules(json),
        ["params"] => params(None, json),
        ["params", pattern] => params(Some(pattern), json),
        ["get", name] => get(name).map(|value| outln!("{value}")),
        ["set", assignment] => set(assignment),
        ["log"] => log(None),
        ["log", "-n", n] => match n.parse() {
            Ok(n) => log(Some(n)),
            Err(_) => Err(format!("-n needs a number, not '{n}'")),
        },
        _ => {
            errln!("intentshell: usage: {USAGE}");
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            errln!("intentshell: kernel: {e}");
            1
        }
    }
}

/// Text from the kernel may hold anything; keep it from driving the terminal.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
        .collect()
}

/// Run a system program and give its output, or say why it failed.
fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(match why.trim() {
            "" => format!("{program} failed"),
            why => why.to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn info(json: bool) -> Result<(), String> {
    let mut facts = sysinfo::os_facts()?;
    let mut add = |name: &str, value: Option<String>| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            facts.push((name.to_string(), value));
        }
    };
    if cfg!(target_os = "linux") {
        let read = |p: &str| {
            std::fs::read_to_string(p)
                .ok()
                .map(|t| t.trim().to_string())
        };
        add("build", read("/proc/sys/kernel/version"));
        add("command_line", read("/proc/cmdline"));
        // 0 unless something such as a proprietary module has marked it.
        add("tainted", read("/proc/sys/kernel/tainted"));
    } else if cfg!(target_os = "macos") {
        let read = |name: &str| output("sysctl", &["-n", name]).ok();
        add("build", read("kern.version").map(|t| t.trim().to_string()));
        add(
            "command_line",
            read("kern.bootargs").map(|t| t.trim().to_string()),
        );
    }
    let mut table = Table::new(vec!["Fact", "Value"]);
    for (name, value) in facts {
        table.add_row(vec![name, printable(&value)]);
    }
    table.emit(json);
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub size: u64,
    /// Modules that need this one.
    pub used_by: String,
}

/// `/proc/modules`: `name size refcount user,user, state address`.
pub fn parse_proc_modules(text: &str) -> Vec<Module> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?.to_string();
            let size = fields.next()?.parse().ok()?;
            let used_by = fields.nth(1).unwrap_or("-").trim_end_matches(',');
            Some(Module {
                name,
                size,
                used_by: if used_by == "-" { "" } else { used_by }.to_string(),
            })
        })
        .collect()
}

/// `kextstat -l`: `Index Refs Address Size Wired Name (Version) ...`.
pub fn parse_kextstat(text: &str) -> Vec<Module> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let size = fields.get(3)?.trim_start_matches("0x");
            Some(Module {
                name: fields.get(5)?.to_string(),
                size: u64::from_str_radix(size, 16).ok()?,
                used_by: String::new(),
            })
        })
        .collect()
}

/// `driverquery /fo csv /nh`: `"name","display name","type","date"`.
pub fn parse_driverquery(text: &str) -> Vec<Module> {
    text.lines()
        .filter_map(|line| {
            let name = line.strip_prefix('"')?.split('"').next()?;
            Some(Module {
                name: name.to_string(),
                size: 0,
                used_by: String::new(),
            })
        })
        .collect()
}

fn modules(json: bool) -> Result<(), String> {
    let list = if cfg!(windows) {
        parse_driverquery(&output("driverquery", &["/fo", "csv", "/nh"])?)
    } else if cfg!(target_os = "macos") {
        parse_kextstat(&output("kextstat", &["-l"])?)
    } else {
        let text = std::fs::read_to_string("/proc/modules")
            .map_err(|e| format!("/proc/modules: {e} (a kernel without modules?)"))?;
        parse_proc_modules(&text)
    };
    let mut table = Table::new(vec!["Name", "Size", "Used by"]);
    for (row, m) in list.iter().enumerate() {
        table.add_row(vec![
            printable(&m.name),
            format_bytes(m.size),
            printable(&m.used_by),
        ]);
        table.exact.insert((row, 1), m.size as f64);
    }
    table.emit(json);
    Ok(())
}

const PROC_SYS: &str = "/proc/sys";

/// The file of a setting such as `net.ipv4.ip_forward`.
pub fn param_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "._-/:".contains(c);
    // A slash in a name is a dot in the file, as in `vlan/eth0.100`.
    let parts: Vec<String> = name.split('.').map(|p| p.replace('/', ".")).collect();
    if name.is_empty()
        || name.starts_with('/')
        || !name.chars().all(ok)
        || parts.iter().any(|p| matches!(p.as_str(), "" | "." | ".."))
    {
        return Err(format!("'{name}' is not a setting name"));
    }
    Ok(parts
        .iter()
        .fold(root.to_path_buf(), |p, part| p.join(part)))
}

/// The settings below `dir` that can be read, as `(name, value)`.
pub fn read_params(dir: &Path, prefix: &str, out: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().replace('.', "/");
        let name = if prefix.is_empty() {
            file
        } else {
            format!("{prefix}.{file}")
        };
        match entry.file_type() {
            Ok(t) if t.is_dir() => read_params(&entry.path(), &name, out),
            Ok(t) if t.is_file() => {
                if let Ok(value) = std::fs::read_to_string(entry.path()) {
                    out.push((name, value.trim_end().to_string()));
                }
            }
            _ => {}
        }
    }
}

/// `name: value` lines of macOS `sysctl -a`.
pub fn parse_sysctl(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once(": "))
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

/// Does `name` fit: a glob when it has `*`, `?` or `[`, otherwise a part of it.
pub fn name_matches(name: &str, pattern: &str) -> bool {
    if pattern.contains(['*', '?', '[']) {
        Pattern::new(pattern).matches(name)
    } else {
        name.contains(pattern)
    }
}

fn unsupported() -> String {
    "kernel settings are not available on Windows".to_string()
}

fn params(pattern: Option<&str>, json: bool) -> Result<(), String> {
    let mut list = Vec::new();
    if cfg!(windows) {
        return Err(unsupported());
    } else if cfg!(target_os = "macos") {
        list = parse_sysctl(&output("sysctl", &["-a"])?);
    } else {
        read_params(Path::new(PROC_SYS), "", &mut list);
        if list.is_empty() {
            return Err(format!("nothing to read in {PROC_SYS}"));
        }
    }
    list.sort();
    let mut table = Table::new(vec!["Name", "Value"]);
    for (name, value) in list {
        if pattern.map_or(true, |p| name_matches(&name, p)) {
            table.add_row(vec![printable(&name), printable(&value.replace('\n', " "))]);
        }
    }
    table.emit(json);
    Ok(())
}

fn get(name: &str) -> Result<String, String> {
    if cfg!(windows) {
        Err(unsupported())
    } else if cfg!(target_os = "macos") {
        param_path(Path::new(""), name)?;
        output("sysctl", &["-n", name]).map(|v| v.trim_end().to_string())
    } else {
        let path = param_path(Path::new(PROC_SYS), name)?;
        std::fs::read_to_string(path)
            .map(|v| printable(v.trim_end()))
            .map_err(|e| format!("{name}: {e}"))
    }
}

/// Change a setting until the next boot, and say what it was.
fn set(assignment: &str) -> Result<(), String> {
    let (name, value) = assignment
        .split_once('=')
        .ok_or_else(|| format!("write kernel set NAME=VALUE, not '{assignment}'"))?;
    let old = get(name)?;
    if cfg!(target_os = "macos") {
        output("sysctl", &["-w", assignment])?;
    } else {
        let path = param_path(Path::new(PROC_SYS), name)?;
        // Only an existing setting: never create a file.
        std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{value}\n").as_bytes()))
            .map_err(|e| format!("{name}: {e} (changing settings needs root)"))?;
    }
    outln!("{name}: {old} -> {value}");
    Ok(())
}

fn log(lines: Option<usize>) -> Result<(), String> {
    let text = if cfg!(windows) {
        let count = format!("/c:{}", lines.unwrap_or(50));
        output("wevtutil", &["qe", "System", &count, "/rd:true", "/f:text"])?
    } else {
        output("dmesg", &[]).map_err(|e| format!("{e} (reading the log may need root)"))?
    };
    let all: Vec<&str> = text.lines().collect();
    // `wevtutil` already limits the number of events.
    let skip = match lines {
        Some(n) if !cfg!(windows) => all.len().saturating_sub(n),
        _ => 0,
    };
    for line in &all[skip..] {
        outln!("{}", printable(line));
    }
    Ok(())
}
