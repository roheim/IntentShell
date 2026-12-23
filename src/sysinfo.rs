//! Process and disk listings for the `procs` and `disk` builtins.
//!
//! Unix uses `ps` and `df`; Windows uses `tasklist` and PowerShell's
//! `Get-PSDrive`. The parsers are pure functions so they can be tested on
//! every platform.

use std::process::Command;

pub struct ProcInfo {
    pub pid: String,
    /// CPU percentage, if the platform tool reports it.
    pub cpu: Option<f64>,
    /// Memory: a percentage on Unix, a size in KB on Windows.
    pub mem: Option<String>,
    pub command: String,
}

pub struct DiskInfo {
    pub filesystem: String,
    pub size: String,
    pub used: String,
    pub avail: String,
    pub use_pct: String,
    pub mount: String,
}

pub fn processes() -> Result<Vec<ProcInfo>, String> {
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .output()
            .map_err(|e| format!("failed to run tasklist: {e}"))?;
        Ok(parse_tasklist_csv(&String::from_utf8_lossy(&out.stdout)))
    } else {
        let out = Command::new("ps")
            .args(["-axo", "pid,pcpu,pmem,comm"])
            .output()
            .map_err(|e| format!("failed to run ps: {e}"))?;
        Ok(parse_ps(&String::from_utf8_lossy(&out.stdout)))
    }
}

pub fn disks() -> Result<Vec<DiskInfo>, String> {
    if cfg!(windows) {
        let script = "Get-PSDrive -PSProvider FileSystem | ForEach-Object { '{0}|{1}|{2}' -f $_.Name,$_.Used,$_.Free }";
        let out = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .output()
            .map_err(|e| format!("failed to run powershell: {e}"))?;
        Ok(parse_psdrive(&String::from_utf8_lossy(&out.stdout)))
    } else {
        let out = Command::new("df")
            .args(["-h"])
            .output()
            .map_err(|e| format!("failed to run df: {e}"))?;
        Ok(parse_df(&String::from_utf8_lossy(&out.stdout)))
    }
}

pub fn parse_ps(text: &str) -> Vec<ProcInfo> {
    let mut rows = Vec::new();
    for line in text.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(cpu), Some(mem)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        rows.push(ProcInfo {
            pid: pid.to_string(),
            cpu: cpu.parse().ok(),
            mem: Some(format!("{mem}%")),
            command: parts.collect::<Vec<_>>().join(" "),
        });
    }
    rows
}

pub fn parse_df(text: &str) -> Vec<DiskInfo> {
    let mut rows = Vec::new();
    for line in text.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 6 {
            rows.push(DiskInfo {
                filesystem: parts[0].to_string(),
                size: parts[1].to_string(),
                used: parts[2].to_string(),
                avail: parts[3].to_string(),
                use_pct: parts
                    .iter()
                    .find(|p| p.ends_with('%'))
                    .copied()
                    .unwrap_or("-")
                    .to_string(),
                mount: parts[parts.len() - 1].to_string(),
            });
        }
    }
    rows
}

/// `tasklist /FO CSV /NH` lines: `"Image Name","PID","Session Name","Session#","Mem Usage"`.
pub fn parse_tasklist_csv(text: &str) -> Vec<ProcInfo> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let fields = split_csv_line(line.trim());
        if fields.len() < 5 {
            continue;
        }
        rows.push(ProcInfo {
            pid: fields[1].clone(),
            cpu: None,
            mem: Some(fields[4].clone()),
            command: fields[0].clone(),
        });
    }
    rows
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_q && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => in_q = !in_q,
            ',' if !in_q => fields.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    fields.push(cur);
    fields
}

/// Lines of `Name|UsedBytes|FreeBytes` from the PowerShell snippet in [`disks`].
pub fn parse_psdrive(text: &str) -> Vec<DiskInfo> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() != 3 || parts[0].is_empty() {
            continue;
        }
        let (Ok(used), Ok(free)) = (
            parts[1].trim().parse::<u64>(),
            parts[2].trim().parse::<u64>(),
        ) else {
            continue;
        };
        let size = used + free;
        let pct = (used * 100).checked_div(size).unwrap_or(0);
        rows.push(DiskInfo {
            filesystem: format!("{}:", parts[0]),
            size: human(size),
            used: human(used),
            avail: human(free),
            use_pct: format!("{pct}%"),
            mount: format!("{}:\\", parts[0]),
        });
    }
    rows
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes}B")
    } else {
        format!("{v:.1}{}", UNITS[u])
    }
}

// ---------------------------------------------------------------------------
// System facts for the `info` builtin and the module/hook API.
//
// Every collector returns ordered `(key, value)` pairs. Byte quantities are
// plain integers of bytes under keys ending in `_bytes`; percentages are
// numbers under keys ending in `_pct`. Linux reads `/proc`, macOS asks
// `sysctl`/`vm_stat`, Windows asks PowerShell. The parsers are pure functions
// so they are tested on every platform.
// ---------------------------------------------------------------------------

pub type Kv = Vec<(String, String)>;

pub(crate) fn kv(k: &str, v: impl ToString) -> (String, String) {
    (k.to_string(), v.to_string())
}

pub(crate) fn run_text(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn logical_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

fn pct(part: u64, whole: u64) -> String {
    if whole == 0 {
        "0.0".to_string()
    } else {
        format!("{:.1}", part as f64 * 100.0 / whole as f64)
    }
}

/// `key=value` lines (the PowerShell snippets and module providers use this shape).
pub fn parse_kv_lines(text: &str) -> Kv {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            let k = k.trim();
            if k.is_empty() || k.contains(char::is_whitespace) {
                return None;
            }
            Some((k.to_string(), v.trim().to_string()))
        })
        .collect()
}

fn lookup<'a>(pairs: &'a Kv, key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// `/proc/meminfo` text to memory facts (values there are in kB).
pub fn parse_proc_meminfo(text: &str) -> Kv {
    let get = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|n| n.parse::<u64>().ok())
            .map(|kb| kb * 1024)
    };
    let total = get("MemTotal").unwrap_or(0);
    let avail = get("MemAvailable").or_else(|| get("MemFree")).unwrap_or(0);
    let used = total.saturating_sub(avail);
    let swap_total = get("SwapTotal").unwrap_or(0);
    let swap_used = swap_total.saturating_sub(get("SwapFree").unwrap_or(0));
    memory_pairs(total, avail, used, swap_total, swap_used)
}

fn memory_pairs(total: u64, avail: u64, used: u64, swap_total: u64, swap_used: u64) -> Kv {
    vec![
        kv("total_bytes", total),
        kv("available_bytes", avail),
        kv("used_bytes", used),
        kv("used_pct", pct(used, total)),
        kv("swap_total_bytes", swap_total),
        kv("swap_used_bytes", swap_used),
    ]
}

/// macOS `vm_stat` text: (page size, free + inactive + speculative pages).
pub fn parse_vm_stat(text: &str) -> Option<(u64, u64)> {
    let first = text.lines().next()?;
    let size: u64 = first
        .split("page size of")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |label: &str| -> u64 {
        text.lines()
            .find_map(|l| l.strip_prefix(label)?.strip_prefix(':'))
            .and_then(|r| r.trim().trim_end_matches('.').parse::<u64>().ok())
            .unwrap_or(0)
    };
    let avail = pages("Pages free") + pages("Pages inactive") + pages("Pages speculative");
    Some((size, avail))
}

/// macOS `sysctl -n vm.swapusage`: `total = 2048.00M  used = 1024.00M  free = ...`.
pub fn parse_swapusage(text: &str) -> (u64, u64) {
    let grab = |label: &str| -> u64 {
        let Some(rest) = text.split(label).nth(1) else {
            return 0;
        };
        let rest = rest.trim_start_matches([' ', '=']).trim_start();
        let num: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let unit = rest[num.len()..].chars().next().unwrap_or('B');
        let v: f64 = num.parse().unwrap_or(0.0);
        let mult = match unit {
            'K' => 1024.0,
            'M' => 1024.0 * 1024.0,
            'G' => 1024.0 * 1024.0 * 1024.0,
            _ => 1.0,
        };
        (v * mult) as u64
    };
    (grab("total"), grab("used"))
}

/// `/proc/loadavg` or macOS `{ 1.2 1.3 1.4 }`: the first three numbers.
pub fn parse_loadavg(text: &str) -> Option<(f64, f64, f64)> {
    let nums: Vec<f64> = text
        .split(|c: char| c.is_whitespace() || c == '{' || c == '}')
        .filter_map(|t| t.parse::<f64>().ok())
        .take(3)
        .collect();
    if nums.len() == 3 {
        Some((nums[0], nums[1], nums[2]))
    } else {
        None
    }
}

/// `/proc/uptime`: seconds since boot.
pub fn parse_proc_uptime(text: &str) -> Option<u64> {
    text.split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .map(|s| s as u64)
}

/// macOS `kern.boottime`: `{ sec = 1700000000, usec = 0 } Tue ...`.
pub fn parse_boottime(text: &str) -> Option<u64> {
    text.split("sec =")
        .nth(1)?
        .trim_start()
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// First `model name` line of `/proc/cpuinfo`.
pub fn parse_cpuinfo_model(text: &str) -> Option<String> {
    text.lines()
        .find(|l| {
            l.starts_with("model name") || l.starts_with("Model") || l.starts_with("Hardware")
        })
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// `PRETTY_NAME` from `/etc/os-release`.
pub fn parse_os_release(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim().trim_matches('"').to_string())
}

fn unix_load_pct(l1: f64) -> String {
    format!("{:.1}", l1 * 100.0 / logical_cpus() as f64)
}

const WINDOWS_SCRIPT: &str = "$os=Get-CimInstance Win32_OperatingSystem; \
$cpu=Get-CimInstance Win32_Processor | Select-Object -First 1; \
'cpu.model='+$cpu.Name; 'cpu.load_pct='+$cpu.LoadPercentage; \
'mem.total_kb='+$os.TotalVisibleMemorySize; 'mem.free_kb='+$os.FreePhysicalMemory; \
'uptime='+[int]((Get-Date)-$os.LastBootUpTime).TotalSeconds; \
'os.name='+$os.Caption; 'os.kernel='+$os.Version";

fn windows_facts() -> Kv {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", WINDOWS_SCRIPT])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    parse_kv_lines(&out)
}

pub fn os_facts() -> Result<Kv, String> {
    let mut out = vec![
        kv("family", std::env::consts::OS),
        kv("arch", std::env::consts::ARCH),
    ];
    if let Some(h) = run_text("hostname", &[]) {
        out.push(kv("hostname", h));
    }
    if cfg!(windows) {
        let w = windows_facts();
        for (key, name) in [("name", "os.name"), ("kernel", "os.kernel")] {
            if let Some(v) = lookup(&w, name) {
                out.push(kv(key, v));
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Some(v) = run_text("sw_vers", &["-productVersion"]) {
            out.push(kv("name", format!("macOS {v}")));
        }
        if let Some(v) = run_text("uname", &["-r"]) {
            out.push(kv("kernel", v));
        }
    } else {
        if let Some(n) = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| parse_os_release(&t))
        {
            out.push(kv("name", n));
        }
        if let Some(v) = run_text("uname", &["-r"]) {
            out.push(kv("kernel", v));
        }
    }
    Ok(out)
}

pub fn cpu_facts() -> Result<Kv, String> {
    let mut out = vec![kv("count", logical_cpus())];
    if cfg!(windows) {
        let w = windows_facts();
        if let Some(m) = lookup(&w, "cpu.model") {
            out.push(kv("model", m.trim()));
        }
        if let Some(p) = lookup(&w, "cpu.load_pct").filter(|p| !p.is_empty()) {
            out.push(kv("load_pct", p));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(m) = run_text("sysctl", &["-n", "machdep.cpu.brand_string"]) {
            out.push(kv("model", m));
        }
        if let Some((l1, _, _)) =
            run_text("sysctl", &["-n", "vm.loadavg"]).and_then(|t| parse_loadavg(&t))
        {
            out.push(kv("load_pct", unix_load_pct(l1)));
        }
    } else {
        if let Some(m) = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|t| parse_cpuinfo_model(&t))
        {
            out.push(kv("model", m));
        }
        if let Some((l1, _, _)) = std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|t| parse_loadavg(&t))
        {
            out.push(kv("load_pct", unix_load_pct(l1)));
        }
    }
    Ok(out)
}

pub fn load_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        return Err(
            "load averages do not exist on Windows (see `info cpu` for load_pct)".to_string(),
        );
    }
    let text = if cfg!(target_os = "macos") {
        run_text("sysctl", &["-n", "vm.loadavg"])
    } else {
        std::fs::read_to_string("/proc/loadavg").ok()
    };
    let (a, b, c) = text
        .and_then(|t| parse_loadavg(&t))
        .ok_or_else(|| "could not read the load average".to_string())?;
    Ok(vec![kv("load1", a), kv("load5", b), kv("load15", c)])
}

pub fn memory_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let w = windows_facts();
        let kb = |k: &str| {
            lookup(&w, k)
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|v| v * 1024)
        };
        let (Some(total), Some(free)) = (kb("mem.total_kb"), kb("mem.free_kb")) else {
            return Err("could not query memory through PowerShell".to_string());
        };
        Ok(memory_pairs(total, free, total.saturating_sub(free), 0, 0)
            .into_iter()
            .take(4)
            .collect())
    } else if cfg!(target_os = "macos") {
        let total: u64 = run_text("sysctl", &["-n", "hw.memsize"])
            .and_then(|t| t.parse().ok())
            .ok_or_else(|| "could not read hw.memsize".to_string())?;
        let (page, free_pages) = run_text("vm_stat", &[])
            .and_then(|t| parse_vm_stat(&t))
            .ok_or_else(|| "could not read vm_stat".to_string())?;
        let avail = (page * free_pages).min(total);
        let (swap_total, swap_used) = run_text("sysctl", &["-n", "vm.swapusage"])
            .map(|t| parse_swapusage(&t))
            .unwrap_or((0, 0));
        Ok(memory_pairs(
            total,
            avail,
            total - avail,
            swap_total,
            swap_used,
        ))
    } else {
        let text =
            std::fs::read_to_string("/proc/meminfo").map_err(|e| format!("/proc/meminfo: {e}"))?;
        Ok(parse_proc_meminfo(&text))
    }
}

pub fn uptime_facts() -> Result<Kv, String> {
    let secs = if cfg!(windows) {
        lookup(&windows_facts(), "uptime").and_then(|v| v.trim().parse::<u64>().ok())
    } else if cfg!(target_os = "macos") {
        let boot = run_text("sysctl", &["-n", "kern.boottime"]).and_then(|t| parse_boottime(&t));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs());
        boot.zip(now).map(|(b, n)| n.saturating_sub(b))
    } else {
        std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|t| parse_proc_uptime(&t))
    }
    .ok_or_else(|| "could not read the uptime".to_string())?;
    Ok(vec![kv("seconds", secs), kv("human", human_duration(secs))])
}

pub fn human_duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h {m}m")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m {}s", secs % 60)
    }
}

pub fn proc_facts() -> Result<Kv, String> {
    let all = processes()?;
    let mut out = vec![kv("count", all.len())];
    if let Some(top) = all.iter().filter(|p| p.cpu.is_some()).max_by(|a, b| {
        a.cpu
            .partial_cmp(&b.cpu)
            .unwrap_or(std::cmp::Ordering::Equal)
    }) {
        out.push(kv("top_cpu_command", &top.command));
        out.push(kv("top_cpu_pid", &top.pid));
        out.push(kv("top_cpu_pct", top.cpu.unwrap_or(0.0)));
    }
    Ok(out)
}

pub fn disk_facts() -> Result<Kv, String> {
    let all = disks()?;
    let root = if cfg!(windows) {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        all.iter().find(|d| d.filesystem.eq_ignore_ascii_case(&sys))
    } else {
        all.iter().find(|d| d.mount == "/")
    };
    let d = root
        .or_else(|| all.first())
        .ok_or_else(|| "no disks reported".to_string())?;
    Ok(vec![
        kv("mount", &d.mount),
        kv("filesystem", &d.filesystem),
        kv("size", &d.size),
        kv("used", &d.used),
        kv("avail", &d.avail),
        kv("use_pct", d.use_pct.trim_end_matches('%')),
        kv("count", all.len()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps() {
        let r = parse_ps("  PID %CPU %MEM COMM\n    1  0.5  0.1 /sbin/init\n");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].command, "/sbin/init");
        assert_eq!(r[0].cpu, Some(0.5));
    }

    #[test]
    fn parses_tasklist_csv() {
        let r = parse_tasklist_csv("\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\n\"my,app.exe\",\"42\",\"Console\",\"1\",\"1,024 K\"\n");
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].command, "my,app.exe");
        assert_eq!(r[1].pid, "42");
        assert_eq!(r[1].mem.as_deref(), Some("1,024 K"));
    }

    #[test]
    fn parses_psdrive() {
        let r = parse_psdrive("C|107374182400|107374182400\nbad line\n");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].use_pct, "50%");
        assert_eq!(r[0].size, "200.0G");
        assert_eq!(r[0].mount, "C:\\");
    }

    #[test]
    fn parses_proc_files() {
        let m = parse_proc_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\nSwapTotal: 200 kB\nSwapFree: 150 kB\n");
        assert_eq!(lookup(&m, "total_bytes"), Some("1024000"));
        assert_eq!(lookup(&m, "used_bytes"), Some("614400"));
        assert_eq!(lookup(&m, "used_pct"), Some("60.0"));
        assert_eq!(lookup(&m, "swap_used_bytes"), Some("51200"));
        assert_eq!(
            parse_loadavg("0.52 0.58 0.59 1/345 12345"),
            Some((0.52, 0.58, 0.59))
        );
        assert_eq!(parse_loadavg("{ 1.20 1.30 1.40 }"), Some((1.2, 1.3, 1.4)));
        assert_eq!(parse_proc_uptime("350735.47 234388.90"), Some(350735));
        assert_eq!(
            parse_cpuinfo_model("processor\t: 0\nmodel name\t: Fancy CPU @ 3GHz\n").as_deref(),
            Some("Fancy CPU @ 3GHz")
        );
        assert_eq!(
            parse_os_release("NAME=x\nPRETTY_NAME=\"Fedora Linux 44\"\n").as_deref(),
            Some("Fedora Linux 44")
        );
    }

    #[test]
    fn parses_macos_and_windows_output() {
        let vm = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:   100.\nPages inactive:   50.\nPages speculative:  10.\n";
        assert_eq!(parse_vm_stat(vm), Some((16384, 160)));
        assert_eq!(
            parse_swapusage("total = 2048.00M  used = 1024.50M  free = 1023.50M  (encrypted)"),
            (2147483648, 1074266112)
        );
        assert_eq!(
            parse_boottime("{ sec = 1700000000, usec = 0 } Tue Nov 14 2023"),
            Some(1700000000)
        );
        let w =
            parse_kv_lines("cpu.model=Intel(R) Core\n\nmem.total_kb=1024\nbad line\nuptime=90\n");
        assert_eq!(lookup(&w, "cpu.model"), Some("Intel(R) Core"));
        assert_eq!(lookup(&w, "mem.total_kb"), Some("1024"));
        assert_eq!(w.len(), 3);
    }

    #[test]
    fn durations_are_human() {
        assert_eq!(human_duration(59), "0m 59s");
        assert_eq!(human_duration(3700), "1h 1m");
        assert_eq!(human_duration(90000), "1d 1h 0m");
    }

    #[test]
    fn parses_df() {
        let r =
            parse_df("Filesystem Size Used Avail Use% Mounted on\n/dev/sda1 100G 40G 60G 40% /\n");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].mount, "/");
    }
}
