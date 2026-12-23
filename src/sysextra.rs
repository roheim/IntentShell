//! Further `info` providers: `network`, `thermal`, `battery`, `services`,
//! `updates`, `logins`, `containers` and `gpu`.
//!
//! Each reads the platform with its own tools (`/proc` and `/sys` on Linux,
//! `netstat`, `pmset`, `launchctl` and friends on macOS, PowerShell on
//! Windows). Parsers are pure so they are unit-tested on every platform. A
//! fact the platform cannot supply is omitted; a provider whose tool is not
//! installed returns an error that says which tool is missing.

use crate::sysinfo::{kv, parse_kv_lines, run_text, Kv};
use std::path::Path;

fn ps(script: &str) -> Option<String> {
    run_text(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", script],
    )
}

fn have(tool: &str) -> bool {
    run_text(tool, &["--version"]).is_some()
        || run_text(tool, &["-V"]).is_some()
        || run_text(tool, &["version"]).is_some()
}

fn key_safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
}

// ---- network -----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct NetCounters {
    pub name: String,
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_errs: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errs: u64,
}

/// `/proc/net/dev`, without the loopback interface.
pub fn parse_proc_net_dev(text: &str) -> Vec<NetCounters> {
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let name = name.trim();
            let f: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            if name == "lo" || f.len() < 11 {
                return None;
            }
            Some(NetCounters {
                name: name.to_string(),
                rx_bytes: f[0],
                rx_packets: f[1],
                rx_errs: f[2],
                tx_bytes: f[8],
                tx_packets: f[9],
                tx_errs: f[10],
            })
        })
        .collect()
}

/// `netstat -ib` on macOS: one `<Link#>` row per interface.
pub fn parse_netstat_ib(text: &str) -> Vec<NetCounters> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 10
                || !f[2].starts_with("<Link#")
                || f[0].starts_with("lo")
                || !seen.insert(f[0].to_string())
            {
                return None;
            }
            // Name Mtu Network [Address] Ipkts Ierrs Ibytes Opkts Oerrs Obytes Coll (Address is absent for some)
            let n = f.len();
            let num = |i: usize| f[i].parse::<u64>().ok();
            Some(NetCounters {
                name: f[0].trim_end_matches('*').to_string(),
                rx_packets: num(n - 7)?,
                rx_errs: num(n - 6)?,
                rx_bytes: num(n - 5)?,
                tx_packets: num(n - 4)?,
                tx_errs: num(n - 3)?,
                tx_bytes: num(n - 2)?,
            })
        })
        .collect()
}

/// `ip -o -4 addr` (and `-6`): `(interface, address)` without the prefix length.
pub fn parse_ip_addr_o(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let i = f.iter().position(|x| *x == "inet" || *x == "inet6")?;
            let name = f.get(1)?.trim_end_matches(':');
            let addr = f.get(i + 1)?.split('/').next()?;
            if name == "lo" {
                return None;
            }
            Some((name.to_string(), addr.to_string()))
        })
        .collect()
}

/// Listening TCP sockets in `/proc/net/tcp` (state `0A`): local ports, sorted and unique.
pub fn parse_listen_ports(text: &str) -> Vec<u16> {
    let mut ports: Vec<u16> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.get(3) != Some(&"0A") {
                return None;
            }
            u16::from_str_radix(f[1].rsplit(':').next()?, 16).ok()
        })
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// Ports out of `netstat -an -p tcp` LISTEN lines (`*.22`, `127.0.0.1.631`, `:::80`).
pub fn parse_netstat_listen(text: &str) -> Vec<u16> {
    let mut ports: Vec<u16> = text
        .lines()
        .filter(|l| l.contains("LISTEN"))
        .filter_map(|l| {
            let local = l.split_whitespace().nth(3)?;
            local.rsplit(['.', ':']).next()?.parse().ok()
        })
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

fn net_totals(rows: &[NetCounters]) -> (u64, u64) {
    (
        rows.iter().map(|r| r.rx_bytes).sum(),
        rows.iter().map(|r| r.tx_bytes).sum(),
    )
}

/// Facts from two samples `ms` apart (pass the same sample twice and `ms = 0` for no rates).
pub fn net_facts(
    a: &[NetCounters],
    b: &[NetCounters],
    ms: u64,
    addrs: &[(String, String)],
    ports: &[u16],
) -> Kv {
    let (rx, tx) = net_totals(b);
    let (rx0, tx0) = net_totals(a);
    let mut out = vec![
        kv("interfaces", b.len()),
        kv("rx_bytes", rx),
        kv("tx_bytes", tx),
    ];
    if ms > 0 {
        let secs = ms as f64 / 1000.0;
        out.push(kv("sample_ms", ms));
        out.push(kv(
            "rx_bytes_per_sec",
            (rx.saturating_sub(rx0) as f64 / secs) as u64,
        ));
        out.push(kv(
            "tx_bytes_per_sec",
            (tx.saturating_sub(tx0) as f64 / secs) as u64,
        ));
    }
    out.push(kv(
        "errors",
        b.iter().map(|r| r.rx_errs + r.tx_errs).sum::<u64>(),
    ));
    out.push(kv(
        "names",
        b.iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>()
            .join(","),
    ));
    out.push(kv("listening_ports", ports.len()));
    out.push(kv(
        "listening_port_list",
        ports
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(","),
    ));
    for r in b {
        let k = key_safe(&r.name);
        out.push(kv(&format!("{k}_rx_bytes"), r.rx_bytes));
        out.push(kv(&format!("{k}_tx_bytes"), r.tx_bytes));
        let ips: Vec<&str> = addrs
            .iter()
            .filter(|(n, _)| *n == r.name)
            .map(|(_, a)| a.as_str())
            .collect();
        if !ips.is_empty() {
            out.push(kv(&format!("{k}_addr"), ips.join(",")));
        }
    }
    out
}

pub fn network_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let script = "$s = Get-NetAdapterStatistics; \
            'interfaces=' + @($s).Count; 'rx_bytes=' + ($s | Measure-Object ReceivedBytes -Sum).Sum; 'tx_bytes=' + ($s | Measure-Object SentBytes -Sum).Sum; \
            'names=' + (($s | ForEach-Object { $_.Name }) -join ','); \
            'addresses=' + ((Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -ne '127.0.0.1' } | ForEach-Object { $_.IPAddress }) -join ','); \
            'listening_ports=' + @(Get-NetTCPConnection -State Listen).Count";
        let text = ps(script)
            .ok_or_else(|| "could not read network counters from PowerShell".to_string())?;
        return Ok(parse_kv_lines(&text));
    }
    let ms = crate::sysperf::sample_ms();
    if cfg!(target_os = "macos") {
        let read = || {
            run_text("netstat", &["-ib"])
                .map(|t| parse_netstat_ib(&t))
                .ok_or_else(|| "could not run netstat".to_string())
        };
        let a = read()?;
        std::thread::sleep(std::time::Duration::from_millis(ms));
        let b = read()?;
        let ports = run_text("netstat", &["-an", "-p", "tcp"])
            .map(|t| parse_netstat_listen(&t))
            .unwrap_or_default();
        let mut addrs = Vec::new();
        for r in &b {
            if let Some(t) = run_text("ipconfig", &["getifaddr", &r.name]) {
                addrs.push((r.name.clone(), t));
            }
        }
        return Ok(net_facts(&a, &b, ms, &addrs, &ports));
    }
    let read = || {
        std::fs::read_to_string("/proc/net/dev")
            .map(|t| parse_proc_net_dev(&t))
            .map_err(|e| format!("cannot read /proc/net/dev: {e}"))
    };
    let a = read()?;
    std::thread::sleep(std::time::Duration::from_millis(ms));
    let b = read()?;
    let mut ports =
        parse_listen_ports(&std::fs::read_to_string("/proc/net/tcp").unwrap_or_default());
    ports.extend(parse_listen_ports(
        &std::fs::read_to_string("/proc/net/tcp6").unwrap_or_default(),
    ));
    ports.sort_unstable();
    ports.dedup();
    let addrs = run_text("ip", &["-o", "addr"])
        .map(|t| parse_ip_addr_o(&t))
        .unwrap_or_default();
    Ok(net_facts(&a, &b, ms, &addrs, &ports))
}

// ---- temperatures and fans ---------------------------------------------------

/// Temperatures (millidegrees to °C) and fan speeds from a hwmon-style tree.
/// `root` is `/sys/class/hwmon` on Linux; tests point it at a temp dir.
pub fn hwmon_facts(root: &Path) -> Kv {
    let mut temps: Vec<(String, f64)> = Vec::new();
    let mut fans: Vec<(String, u64)> = Vec::new();
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    dirs.sort();
    for d in dirs {
        let chip = read(d.join("name")).unwrap_or_else(|| "hwmon".to_string());
        let mut files: Vec<_> = std::fs::read_dir(&d)
            .map(|x| {
                x.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for f in files {
            if let Some(stem) = f.strip_suffix("_input") {
                let label =
                    read(d.join(format!("{stem}_label"))).unwrap_or_else(|| stem.to_string());
                let name = key_safe(&format!("{chip}_{label}")).to_lowercase();
                let Some(raw) = read(d.join(&f)).and_then(|v| v.parse::<i64>().ok()) else {
                    continue;
                };
                if stem.starts_with("temp") {
                    temps.push((name, raw as f64 / 1000.0));
                } else if stem.starts_with("fan") {
                    fans.push((name, raw.max(0) as u64));
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(max) = temps
        .iter()
        .map(|t| t.1)
        .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |x| x.max(v))))
    {
        out.push(kv("max_temp_c", format!("{max:.1}")));
    }
    out.push(kv("sensors", temps.len()));
    out.push(kv("fans", fans.len()));
    for (n, t) in &temps {
        out.push(kv(&format!("{n}_c"), format!("{t:.1}")));
    }
    for (n, r) in &fans {
        out.push(kv(&format!("{n}_rpm"), r));
    }
    out
}

/// `pmset -g therm`: `CPU_Speed_Limit = 100`.
pub fn parse_pmset_therm(text: &str) -> Option<u64> {
    text.lines()
        .find(|l| l.contains("CPU_Speed_Limit"))?
        .split('=')
        .nth(1)?
        .trim()
        .parse()
        .ok()
}

/// Win32 `MSAcpi_ThermalZoneTemperature` values are tenths of a kelvin.
pub fn deci_kelvin_to_c(v: f64) -> f64 {
    v / 10.0 - 273.15
}

pub fn thermal_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let text = ps("Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature | ForEach-Object { $_.CurrentTemperature }")
            .ok_or_else(|| "temperatures are not available (needs administrator rights and ACPI thermal zones)".to_string())?;
        let temps: Vec<f64> = text
            .lines()
            .filter_map(|l| l.trim().parse::<f64>().ok())
            .map(deci_kelvin_to_c)
            .collect();
        if temps.is_empty() {
            return Err("no thermal zones reported".to_string());
        }
        let max = temps.iter().cloned().fold(f64::MIN, f64::max);
        let mut out = vec![
            kv("max_temp_c", format!("{max:.1}")),
            kv("sensors", temps.len()),
        ];
        for (i, t) in temps.iter().enumerate() {
            out.push(kv(&format!("zone{i}_c"), format!("{t:.1}")));
        }
        return Ok(out);
    }
    if cfg!(target_os = "macos") {
        // Temperatures and fans need `sudo powermetrics`; report thermal throttling, which does not.
        let limit = run_text("pmset", &["-g", "therm"]).and_then(|t| parse_pmset_therm(&t));
        return match limit {
            Some(l) => Ok(vec![kv("cpu_speed_limit_pct", l), kv("throttled", l < 100)]),
            None => Ok(vec![kv("cpu_speed_limit_pct", 100), kv("throttled", false)]),
        };
    }
    let mut out = hwmon_facts(Path::new("/sys/class/hwmon"));
    if !out.iter().any(|(k, _)| k == "max_temp_c") {
        // Fall back to thermal zones (VMs and some ARM boards have no hwmon temps).
        let mut temps = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/sys/class/thermal") {
            let mut zones: Vec<_> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("thermal_zone"))
                })
                .collect();
            zones.sort();
            for z in zones {
                if let Some(t) = read(z.join("temp")).and_then(|v| v.parse::<f64>().ok()) {
                    temps.push(t / 1000.0);
                }
            }
        }
        if let Some(max) = temps.iter().cloned().reduce(f64::max) {
            out.insert(0, kv("max_temp_c", format!("{max:.1}")));
        }
    }
    if !out.iter().any(|(k, _)| k == "max_temp_c")
        && !out.iter().any(|(k, v)| k == "fans" && v != "0")
    {
        return Err("no temperature or fan sensors found".to_string());
    }
    Ok(out)
}

// ---- battery -------------------------------------------------------------------

/// Read `/sys/class/power_supply` style entries under `root`.
pub fn power_supply_facts(root: &Path) -> Kv {
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    dirs.sort();
    let mut ac = None;
    let mut bat: Option<std::path::PathBuf> = None;
    for d in dirs {
        match read(d.join("type")).as_deref() {
            Some("Mains") => ac = ac.or(read(d.join("online")).map(|v| v == "1")),
            Some("Battery")
                if bat.is_none() && read(d.join("scope")).as_deref() != Some("Device") =>
            {
                bat = Some(d)
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let Some(b) = bat else {
        out.push(kv("present", false));
        if let Some(a) = ac {
            out.push(kv("ac_online", a));
        }
        return out;
    };
    let num = |f: &str| read(b.join(f)).and_then(|v| v.parse::<f64>().ok());
    out.push(kv("present", true));
    if let Some(c) = num("capacity") {
        out.push(kv("percent", c as u64));
    }
    if let Some(s) = read(b.join("status")) {
        out.push(kv("status", s.to_lowercase()));
    }
    if let Some(a) = ac {
        out.push(kv("ac_online", a));
    }
    let (full, design) = (
        num("energy_full").or(num("charge_full")),
        num("energy_full_design").or(num("charge_full_design")),
    );
    if let (Some(f), Some(d)) = (full, design) {
        if d > 0.0 {
            out.push(kv(
                "health_pct",
                format!("{:.1}", (f * 100.0 / d).min(100.0)),
            ));
        }
    }
    if let Some(c) = num("cycle_count") {
        out.push(kv("cycle_count", c as u64));
    }
    if let Some(p) = num("power_now") {
        out.push(kv("power_watts", format!("{:.2}", p / 1_000_000.0)));
    }
    out
}

/// `pmset -g batt`: `InternalBattery-0 (id=1)\t95%; charging; 1:02 remaining present: true`.
pub fn parse_pmset_batt(text: &str) -> Kv {
    let ac = text.contains("'AC Power'");
    let Some(line) = text.lines().find(|l| l.contains('%')) else {
        return vec![kv("present", false), kv("ac_online", ac)];
    };
    let parts: Vec<&str> = line.split(';').map(|p| p.trim()).collect();
    let pct = parts
        .first()
        .and_then(|p| p.split('%').next())
        .and_then(|p| p.rsplit(|c: char| !c.is_ascii_digit()).next())
        .and_then(|p| p.parse::<u64>().ok());
    let mut out = vec![kv("present", true)];
    if let Some(p) = pct {
        out.push(kv("percent", p));
    }
    if let Some(s) = parts.get(1) {
        out.push(kv("status", s));
    }
    out.push(kv("ac_online", ac));
    if let Some(t) = parts
        .get(2)
        .and_then(|p| p.split_whitespace().next())
        .filter(|t| t.contains(':'))
    {
        out.push(kv("time_remaining", t));
    }
    out
}

pub fn battery_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let text = ps("$b = Get-CimInstance Win32_Battery | Select-Object -First 1; if ($b) { 'present=true'; 'percent=' + $b.EstimatedChargeRemaining; 'status=' + $b.BatteryStatus } else { 'present=false' }")
            .ok_or_else(|| "could not read battery from PowerShell".to_string())?;
        let mut f = parse_kv_lines(&text);
        for (k, v) in f.iter_mut() {
            if k == "status" {
                // https://learn.microsoft.com/windows/win32/cimwin32prov/win32-battery
                *v = match v.as_str() {
                    "1" => "discharging",
                    "2" => "ac",
                    "3" => "full",
                    "4" => "low",
                    "5" => "critical",
                    "6" | "7" | "8" | "9" => "charging",
                    _ => "unknown",
                }
                .to_string();
            }
        }
        return Ok(f);
    }
    if cfg!(target_os = "macos") {
        let text =
            run_text("pmset", &["-g", "batt"]).ok_or_else(|| "could not run pmset".to_string())?;
        return Ok(parse_pmset_batt(&text));
    }
    Ok(power_supply_facts(Path::new("/sys/class/power_supply")))
}

// ---- services ---------------------------------------------------------------------

/// `systemctl --failed --no-legend --plain`: unit names.
pub fn parse_systemctl_failed(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            l.trim_start_matches(['●', '*', ' '])
                .split_whitespace()
                .next()
        })
        .map(|s| s.to_string())
        .collect()
}

/// `launchctl list` rows `PID Status Label`: jobs that are not running and last exited non-zero.
pub fn parse_launchctl_failed(text: &str) -> (usize, Vec<String>) {
    let mut total = 0;
    let mut failed = Vec::new();
    for l in text.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        total += 1;
        if f[0] == "-" && f[1] != "0" {
            failed.push(f[2].to_string());
        }
    }
    (total, failed)
}

fn service_list(manager: &str, total: Option<usize>, failed: &[String], extra: Kv) -> Kv {
    let mut out = vec![kv("manager", manager)];
    if let Some(t) = total {
        out.push(kv("total", t));
    }
    out.push(kv("failed_count", failed.len()));
    out.push(kv(
        "failed",
        failed
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join(","),
    ));
    out.extend(extra);
    out
}

pub fn services_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let text = ps("$a = Get-Service | Where-Object { $_.StartType -eq 'Automatic' -and $_.Status -ne 'Running' }; 'total=' + @(Get-Service).Count; 'failed=' + (($a | ForEach-Object { $_.Name }) -join ','); 'failed_count=' + @($a).Count")
            .ok_or_else(|| "could not read services from PowerShell".to_string())?;
        let mut f = vec![kv("manager", "scm")];
        f.extend(parse_kv_lines(&text));
        return Ok(f);
    }
    if cfg!(target_os = "macos") {
        let text = run_text("launchctl", &["list"])
            .ok_or_else(|| "could not run launchctl".to_string())?;
        let (total, failed) = parse_launchctl_failed(&text);
        return Ok(service_list("launchd", Some(total), &failed, vec![]));
    }
    if !have("systemctl") {
        return Err("systemctl not found (only systemd is supported on Linux)".to_string());
    }
    // `systemctl is-system-running` exits non-zero when degraded, so read it directly.
    let state = std::process::Command::new("systemctl")
        .arg("is-system-running")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let failed_out = run_text(
        "systemctl",
        &["--failed", "--no-legend", "--plain", "--no-pager"],
    )
    .unwrap_or_default();
    let failed = parse_systemctl_failed(&failed_out);
    let mut extra = Vec::new();
    if let Some(s) = state {
        extra.push(kv("state", s));
    }
    Ok(service_list("systemd", None, &failed, extra))
}

// ---- updates ------------------------------------------------------------------------

/// `apt list --upgradable`: `(pending, security)`.
pub fn parse_apt_upgradable(text: &str) -> (usize, usize) {
    let lines: Vec<&str> = text.lines().filter(|l| l.contains("[upgradable")).collect();
    (
        lines.len(),
        lines.iter().filter(|l| l.contains("-security")).count(),
    )
}

/// `dnf check-update` lines: `name.arch  version  repo`.
pub fn parse_dnf_check_update(text: &str) -> (usize, usize) {
    let rows: Vec<Vec<&str>> = text
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.len() == 3 && f[0].contains('.') && f[1].chars().any(|c| c.is_ascii_digit()))
        .collect();
    (
        rows.len(),
        rows.iter().filter(|f| f[2].contains("security")).count(),
    )
}

pub fn updates_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let text = ps("'reboot_required=' + (Test-Path 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\WindowsUpdate\\Auto Update\\RebootRequired').ToString().ToLower()")
            .ok_or_else(|| "could not query Windows Update state".to_string())?;
        let mut f = vec![kv("manager", "windows-update")];
        f.extend(parse_kv_lines(&text));
        return Ok(f);
    }
    if cfg!(target_os = "macos") {
        let n = run_text(
            "defaults",
            &[
                "read",
                "/Library/Preferences/com.apple.SoftwareUpdate",
                "RecommendedUpdates",
            ],
        )
        .map(|t| t.matches("Display Name").count())
        .unwrap_or(0);
        return Ok(vec![
            kv("manager", "softwareupdate"),
            kv("pending_count", n),
            kv("reboot_required", false),
        ]);
    }
    // Only the local package cache is consulted: no network, so this is quick but only as fresh as the last refresh.
    let reboot = Path::new("/var/run/reboot-required").exists()
        || Path::new("/run/reboot-required").exists();
    let (manager, pending, security) = if have("apt") {
        let out = std::process::Command::new("apt")
            .args(["list", "--upgradable"])
            .env("LC_ALL", "C")
            .output()
            .map_err(|e| e.to_string())?;
        let (p, s) = parse_apt_upgradable(&String::from_utf8_lossy(&out.stdout));
        ("apt", p, s)
    } else if have("dnf") {
        // exit status 100 means updates are available
        let out = std::process::Command::new("dnf")
            .args(["-C", "-q", "check-update"])
            .output()
            .map_err(|e| e.to_string())?;
        let (p, s) = parse_dnf_check_update(&String::from_utf8_lossy(&out.stdout));
        ("dnf", p, s)
    } else if Path::new("/usr/bin/checkupdates").exists() {
        let out = std::process::Command::new("checkupdates")
            .output()
            .map_err(|e| e.to_string())?;
        (
            "pacman",
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count(),
            0,
        )
    } else {
        return Err("no supported package manager found (apt, dnf, pacman)".to_string());
    };
    Ok(vec![
        kv("manager", manager),
        kv("pending_count", pending),
        kv("security_count", security),
        kv("reboot_required", reboot),
    ])
}

// ---- logins ------------------------------------------------------------------------

/// `who` lines: `(user, tty)`.
pub fn parse_who(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() >= 2 {
                Some((f[0].to_string(), f[1].to_string()))
            } else {
                None
            }
        })
        .collect()
}

/// `query user` (Windows): skip the header; the user name may carry a leading `>`.
pub fn parse_query_user(text: &str) -> Vec<(String, String)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l
                .trim_start_matches(['>', ' '])
                .split_whitespace()
                .collect();
            if f.len() >= 2 {
                Some((f[0].to_string(), f[1].to_string()))
            } else {
                None
            }
        })
        .collect()
}

/// Number of entries in `lastb` output (a trailing `btmp begins` line is not one).
pub fn count_lastb(text: &str) -> usize {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.contains("begins "))
        .count()
}

pub fn login_facts_from(sessions: &[(String, String)], failed: Option<usize>) -> Kv {
    let mut users: Vec<&str> = sessions.iter().map(|s| s.0.as_str()).collect();
    users.sort_unstable();
    users.dedup();
    let mut out = vec![
        kv("sessions", sessions.len()),
        kv("unique_users", users.len()),
        kv("users", users.join(",")),
    ];
    if let Some(f) = failed {
        out.push(kv("failed_count", f));
    }
    out
}

pub fn logins_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let text = run_text("query", &["user"]).unwrap_or_default();
        return Ok(login_facts_from(&parse_query_user(&text), None));
    }
    let who = run_text("who", &[]).ok_or_else(|| "could not run who".to_string())?;
    // `lastb` needs read access to /var/log/btmp (normally root); omit the key when it fails.
    let failed = if cfg!(target_os = "macos") {
        None
    } else {
        run_text("lastb", &[]).map(|t| count_lastb(&t))
    };
    Ok(login_facts_from(&parse_who(&who), failed))
}

// ---- containers --------------------------------------------------------------------

/// Memory usage text such as `12.5MiB / 1.9GiB` (first part) to bytes.
pub fn parse_mem_usage(s: &str) -> Option<u64> {
    let first = s.split('/').next()?.trim();
    let idx = first.find(|c: char| c.is_ascii_alphabetic())?;
    let (n, unit) = first.split_at(idx);
    let n: f64 = n.trim().parse().ok()?;
    let mult = match unit.trim().to_ascii_lowercase().as_str() {
        "b" => 1.0,
        "kb" => 1e3,
        "kib" => 1024.0,
        "mb" => 1e6,
        "mib" => 1048576.0,
        "gb" => 1e9,
        "gib" => 1073741824.0,
        "tb" => 1e12,
        "tib" => 1099511627776.0,
        _ => return None,
    };
    Some((n * mult) as u64)
}

/// `name|image|status` lines from `ps` and `name|cpu%|mem` lines from `stats`.
pub fn container_facts_from(
    runtime: &str,
    total: usize,
    running: &[String],
    stats: &[String],
) -> Kv {
    let mut out = vec![
        kv("runtime", runtime),
        kv("total", total),
        kv("running", running.len()),
    ];
    let mut cpu_sum = 0.0;
    for (i, l) in running.iter().enumerate() {
        let f: Vec<&str> = l.split('|').collect();
        if f.len() < 2 {
            continue;
        }
        out.push(kv(&format!("c{i}_name"), f[0]));
        out.push(kv(&format!("c{i}_image"), f[1]));
        if let Some(s) = stats
            .iter()
            .map(|s| s.split('|').collect::<Vec<_>>())
            .find(|s| s.len() >= 3 && s[0] == f[0])
        {
            if let Ok(c) = s[1].trim_end_matches('%').trim().parse::<f64>() {
                cpu_sum += c;
                out.push(kv(&format!("c{i}_cpu_pct"), format!("{c:.1}")));
            }
            if let Some(m) = parse_mem_usage(s[2]) {
                out.push(kv(&format!("c{i}_mem_bytes"), m));
            }
        }
    }
    out.insert(3, kv("cpu_pct", format!("{cpu_sum:.1}")));
    out
}

pub fn containers_facts() -> Result<Kv, String> {
    let runtime = ["docker", "podman"]
        .into_iter()
        .find(|r| {
            run_text(r, &["version", "--format", "x"]).is_some()
                || run_text(r, &["--version"]).is_some()
        })
        .ok_or_else(|| "no container runtime (docker or podman) found".to_string())?;
    let lines = |args: &[&str]| {
        run_text(runtime, args).map(|t| {
            t.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
        })
    };
    let running = lines(&["ps", "--format", "{{.Names}}|{{.Image}}|{{.Status}}"])
        .ok_or_else(|| format!("{runtime} is installed but its daemon is not reachable"))?;
    let all = lines(&["ps", "-a", "--format", "{{.Names}}"]).unwrap_or_default();
    let stats = if running.is_empty() {
        vec![]
    } else {
        lines(&[
            "stats",
            "--no-stream",
            "--format",
            "{{.Name}}|{{.CPUPerc}}|{{.MemUsage}}",
        ])
        .unwrap_or_default()
    };
    Ok(container_facts_from(
        runtime,
        all.len().max(running.len()),
        &running,
        &stats,
    ))
}

// ---- GPU -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GpuInfo {
    pub name: String,
    pub util_pct: Option<f64>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub temp_c: Option<f64>,
}

/// `nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits` (memory in MiB).
pub fn parse_nvidia_smi(text: &str) -> Vec<GpuInfo> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').map(|x| x.trim()).collect();
            if f.len() < 5 {
                return None;
            }
            let mib = |s: &str| s.parse::<f64>().ok().map(|v| (v * 1048576.0) as u64);
            Some(GpuInfo {
                name: f[0].to_string(),
                util_pct: f[1].parse().ok(),
                mem_used: mib(f[2]),
                mem_total: mib(f[3]),
                temp_c: f[4].parse().ok(),
            })
        })
        .collect()
}

/// AMD/Intel/other GPUs exposed under `/sys/class/drm/card*/device`.
pub fn drm_gpus(root: &Path) -> Vec<GpuInfo> {
    let mut cards: Vec<_> = std::fs::read_dir(root)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    cards.sort();
    cards
        .into_iter()
        .filter(|p| {
            p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit())
            })
        })
        .filter_map(|c| {
            let d = c.join("device");
            let util = read(d.join("gpu_busy_percent")).and_then(|v| v.parse().ok());
            let used = read(d.join("mem_info_vram_used")).and_then(|v| v.parse().ok());
            let total = read(d.join("mem_info_vram_total")).and_then(|v| v.parse().ok());
            if util.is_none() && total.is_none() {
                return None;
            }
            let vendor = read(d.join("vendor")).unwrap_or_default();
            let name = match vendor.as_str() {
                "0x1002" => "AMD GPU",
                "0x8086" => "Intel GPU",
                _ => "GPU",
            };
            Some(GpuInfo {
                name: name.to_string(),
                util_pct: util,
                mem_used: used,
                mem_total: total,
                temp_c: None,
            })
        })
        .collect()
}

pub fn gpu_facts_from(gpus: &[GpuInfo]) -> Kv {
    let mut out = vec![kv("count", gpus.len())];
    for (i, g) in gpus.iter().enumerate() {
        out.push(kv(&format!("gpu{i}_name"), &g.name));
        if let Some(u) = g.util_pct {
            out.push(kv(&format!("gpu{i}_util_pct"), format!("{u:.1}")));
        }
        if let Some(u) = g.mem_used {
            out.push(kv(&format!("gpu{i}_mem_used_bytes"), u));
        }
        if let Some(t) = g.mem_total {
            out.push(kv(&format!("gpu{i}_mem_total_bytes"), t));
        }
        if let Some(t) = g.temp_c {
            out.push(kv(&format!("gpu{i}_temp_c"), format!("{t:.1}")));
        }
    }
    out
}

/// macOS `system_profiler SPDisplaysDataType`: `Chipset Model: Apple M2`.
pub fn parse_system_profiler_gpu(text: &str) -> Vec<GpuInfo> {
    text.lines()
        .filter_map(|l| {
            l.trim().strip_prefix("Chipset Model:").map(|n| GpuInfo {
                name: n.trim().to_string(),
                ..Default::default()
            })
        })
        .collect()
}

pub fn gpu_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let text = ps("Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name + '|' + $_.AdapterRAM }").ok_or_else(|| "could not read video controllers from PowerShell".to_string())?;
        let gpus: Vec<GpuInfo> = text
            .lines()
            .filter_map(|l| {
                let (n, r) = l.split_once('|')?;
                Some(GpuInfo {
                    name: n.trim().to_string(),
                    mem_total: r.trim().parse().ok(),
                    ..Default::default()
                })
            })
            .collect();
        let mut gpus = gpus;
        if let Some(nv) = run_text(
            "nvidia-smi",
            &[
                "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
                "--format=csv,noheader,nounits",
            ],
        ) {
            let n = parse_nvidia_smi(&nv);
            if !n.is_empty() {
                gpus = n;
            }
        }
        return Ok(gpu_facts_from(&gpus));
    }
    if cfg!(target_os = "macos") {
        let text = run_text("system_profiler", &["SPDisplaysDataType"])
            .ok_or_else(|| "could not run system_profiler".to_string())?;
        return Ok(gpu_facts_from(&parse_system_profiler_gpu(&text)));
    }
    if let Some(nv) = run_text(
        "nvidia-smi",
        &[
            "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
            "--format=csv,noheader,nounits",
        ],
    ) {
        let g = parse_nvidia_smi(&nv);
        if !g.is_empty() {
            return Ok(gpu_facts_from(&g));
        }
    }
    let g = drm_gpus(Path::new("/sys/class/drm"));
    if g.is_empty() {
        return Err(
            "no GPU with load information found (looked for nvidia-smi and /sys/class/drm)"
                .to_string(),
        );
    }
    Ok(gpu_facts_from(&g))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ish-sysextra-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn get<'a>(f: &'a Kv, k: &str) -> &'a str {
        f.iter()
            .find(|(n, _)| n == k)
            .unwrap_or_else(|| panic!("missing {k} in {f:?}"))
            .1
            .as_str()
    }

    #[test]
    fn network_parsing_and_rates() {
        let t = "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n  eth0: 1000 10 1 0 0 0 0 0 2000 20 2 0 0 0 0 0\n";
        let a = parse_proc_net_dev(t);
        assert_eq!(a.len(), 1);
        assert_eq!(
            (a[0].rx_bytes, a[0].tx_bytes, a[0].rx_errs, a[0].tx_errs),
            (1000, 2000, 1, 2)
        );
        let b = parse_proc_net_dev(
            &t.replace("1000 10", "1500 10")
                .replace("2000 20", "4000 20"),
        );
        let addrs = parse_ip_addr_o("2: eth0    inet 192.168.1.5/24 brd 192.168.1.255 scope global eth0\n1: lo    inet 127.0.0.1/8 scope host lo\n");
        assert_eq!(addrs, vec![("eth0".to_string(), "192.168.1.5".to_string())]);
        let f = net_facts(&a, &b, 500, &addrs, &[22, 80]);
        assert_eq!(get(&f, "rx_bytes_per_sec"), "1000");
        assert_eq!(get(&f, "tx_bytes_per_sec"), "4000");
        assert_eq!(get(&f, "errors"), "3");
        assert_eq!(get(&f, "eth0_addr"), "192.168.1.5");
        assert_eq!(get(&f, "listening_port_list"), "22,80");
    }

    #[test]
    fn listen_ports() {
        let t = "  sl  local_address rem_address   st\n   0: 00000000:0016 00000000:0000 0A 0:0\n   1: 0100007F:1F90 00000000:0000 0A 0:0\n   2: 0100007F:9999 0100007F:0050 01 0:0\n";
        assert_eq!(parse_listen_ports(t), vec![22, 8080]);
        assert_eq!(parse_netstat_listen("tcp4  0  0  *.22   *.*   LISTEN\ntcp6  0  0  ::1.631  *.*  LISTEN\ntcp4 0 0 1.2.3.4.80 5.6.7.8.1 ESTABLISHED\n"), vec![22, 631]);
        let n = parse_netstat_ib("Name Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes Coll\nlo0 16384 <Link#1> 5 0 500 5 0 500 0\nen0 1500 <Link#4> aa:bb:cc:dd:ee:ff 10 1 1000 20 2 2000 0\nen0 1500 192.168.1 192.168.1.5 10 - 1000 20 - 2000 -\n");
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].rx_bytes, n[0].tx_bytes), (1000, 2000));
    }

    #[test]
    fn hwmon_temperatures_and_fans() {
        let root = tmp("hwmon");
        let h = root.join("hwmon0");
        fs::create_dir_all(&h).unwrap();
        fs::write(h.join("name"), "coretemp\n").unwrap();
        fs::write(h.join("temp1_input"), "45500\n").unwrap();
        fs::write(h.join("temp1_label"), "Package id 0\n").unwrap();
        fs::write(h.join("temp2_input"), "60000\n").unwrap();
        fs::write(h.join("fan1_input"), "1200\n").unwrap();
        let f = hwmon_facts(&root);
        assert_eq!(get(&f, "max_temp_c"), "60.0");
        assert_eq!(get(&f, "sensors"), "2");
        assert_eq!(get(&f, "fans"), "1");
        assert_eq!(get(&f, "coretemp_package_id_0_c"), "45.5");
        assert_eq!(get(&f, "coretemp_fan1_rpm"), "1200");
        assert_eq!(
            parse_pmset_therm(
                "Note: No thermal warning level has been recorded\nCPU_Speed_Limit \t= 80\n"
            ),
            Some(80)
        );
        assert!((deci_kelvin_to_c(3231.5) - 50.0).abs() < 0.01);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn battery_sources() {
        let root = tmp("power");
        let b = root.join("BAT0");
        let a = root.join("AC");
        fs::create_dir_all(&b).unwrap();
        fs::create_dir_all(&a).unwrap();
        fs::write(a.join("type"), "Mains\n").unwrap();
        fs::write(a.join("online"), "1\n").unwrap();
        for (k, v) in [
            ("type", "Battery"),
            ("capacity", "87"),
            ("status", "Charging"),
            ("energy_full", "40000000"),
            ("energy_full_design", "50000000"),
            ("cycle_count", "212"),
            ("power_now", "15000000"),
        ] {
            fs::write(b.join(k), format!("{v}\n")).unwrap();
        }
        let f = power_supply_facts(&root);
        assert_eq!(get(&f, "present"), "true");
        assert_eq!(get(&f, "percent"), "87");
        assert_eq!(get(&f, "status"), "charging");
        assert_eq!(get(&f, "ac_online"), "true");
        assert_eq!(get(&f, "health_pct"), "80.0");
        assert_eq!(get(&f, "power_watts"), "15.00");
        let empty = tmp("power-none");
        assert_eq!(get(&power_supply_facts(&empty), "present"), "false");
        let m = parse_pmset_batt("Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4)\t95%; discharging; 5:12 remaining present: true\n");
        assert_eq!(get(&m, "percent"), "95");
        assert_eq!(get(&m, "status"), "discharging");
        assert_eq!(get(&m, "ac_online"), "false");
        assert_eq!(get(&m, "time_remaining"), "5:12");
        assert_eq!(
            get(
                &parse_pmset_batt("Now drawing from 'AC Power'\n"),
                "present"
            ),
            "false"
        );
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(empty);
    }

    #[test]
    fn services_updates_logins() {
        assert_eq!(
            parse_systemctl_failed(
                "● foo.service loaded failed failed Foo\n  bar.service loaded failed failed Bar\n"
            ),
            vec!["foo.service", "bar.service"]
        );
        let (total, failed) = parse_launchctl_failed(
            "PID\tStatus\tLabel\n123\t0\tcom.a\n-\t0\tcom.b\n-\t78\tcom.c\n",
        );
        assert_eq!((total, failed), (3, vec!["com.c".to_string()]));
        let f = service_list("systemd", None, &["a".into(), "b".into()], vec![]);
        assert_eq!(get(&f, "failed_count"), "2");
        assert_eq!(get(&f, "failed"), "a,b");
        assert_eq!(parse_apt_upgradable("Listing...\nlibc6/jammy-security 2.35 amd64 [upgradable from: 2.34]\nvim/jammy-updates 9 amd64 [upgradable from: 8]\n"), (2, 1));
        assert_eq!(parse_dnf_check_update("\nkernel.x86_64   6.1.0-1.fc44   updates\nopenssl.x86_64  3.2   updates-security\n"), (2, 1));
        let w = parse_who("alice tty1 2026-12-22 10:00\nbob pts/0 2026-12-22 11:00\nalice pts/1 2026-12-22 12:00\n");
        let f = login_facts_from(&w, Some(4));
        assert_eq!(get(&f, "sessions"), "3");
        assert_eq!(get(&f, "users"), "alice,bob");
        assert_eq!(get(&f, "failed_count"), "4");
        assert_eq!(
            count_lastb(
                "root ssh:notty 1.2.3.4 Mon\nbob ssh:notty 1.2.3.4 Mon\n\nbtmp begins Mon Dec 1\n"
            ),
            2
        );
        assert_eq!(
            parse_query_user(" USERNAME SESSIONNAME ID STATE\n>david console 1 Active\n"),
            vec![("david".to_string(), "console".to_string())]
        );
    }

    #[test]
    fn containers_and_gpus() {
        assert_eq!(parse_mem_usage("12.5MiB / 1.9GiB"), Some(13107200));
        assert_eq!(parse_mem_usage("2kB / 1GB"), Some(2000));
        assert_eq!(parse_mem_usage("nonsense"), None);
        let f = container_facts_from(
            "docker",
            3,
            &["web|nginx|Up 2 hours".to_string()],
            &["web|1.50%|10MiB / 2GiB".to_string()],
        );
        assert_eq!(get(&f, "running"), "1");
        assert_eq!(get(&f, "total"), "3");
        assert_eq!(get(&f, "cpu_pct"), "1.5");
        assert_eq!(get(&f, "c0_image"), "nginx");
        assert_eq!(get(&f, "c0_mem_bytes"), "10485760");
        let g = parse_nvidia_smi("NVIDIA RTX 4090, 35, 2048, 24564, 61\n");
        assert_eq!(g.len(), 1);
        let f = gpu_facts_from(&g);
        assert_eq!(get(&f, "gpu0_name"), "NVIDIA RTX 4090");
        assert_eq!(get(&f, "gpu0_util_pct"), "35.0");
        assert_eq!(get(&f, "gpu0_mem_used_bytes"), "2147483648");
        assert_eq!(get(&f, "gpu0_temp_c"), "61.0");
        assert_eq!(
            parse_system_profiler_gpu(
                "Graphics/Displays:\n    Apple M2:\n      Chipset Model: Apple M2\n"
            )[0]
            .name,
            "Apple M2"
        );
        let root = tmp("drm");
        let d = root.join("card0").join("device");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("gpu_busy_percent"), "12\n").unwrap();
        fs::write(d.join("vendor"), "0x1002\n").unwrap();
        fs::create_dir_all(root.join("card0-HDMI-A-1")).unwrap();
        let g = drm_gpus(&root);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].name, "AMD GPU");
        assert_eq!(g[0].util_pct, Some(12.0));
        let _ = fs::remove_dir_all(root);
    }
}
