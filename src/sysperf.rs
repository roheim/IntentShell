//! Space and performance facts behind the `disks`, `cpuperf` and `diskio`
//! info providers.
//!
//! Space is read from `df -kP` (Unix) or PowerShell (Windows). Performance is
//! measured, not guessed: the kernel counters are read twice, a short
//! interval apart (`INTENTSHELL_INFO_SAMPLE_MS`, default 250), and the
//! difference becomes a rate. Linux reads `/proc/stat` and `/proc/diskstats`;
//! macOS uses `top` and `iostat`; Windows uses the CIM performance counters.
//! The parsers and the maths are pure functions so they are tested everywhere.

use crate::sysinfo::{kv, parse_kv_lines, run_text, Kv};
use std::process::Command;
use std::time::Duration;

/// Sampling interval for the rate-based providers.
pub fn sample_ms() -> u64 {
    std::env::var("INTENTSHELL_INFO_SAMPLE_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(250)
        .clamp(20, 5000)
}

fn sleep_sample() -> u64 {
    let ms = sample_ms();
    std::thread::sleep(Duration::from_millis(ms));
    ms
}

fn ratio_pct(part: f64, whole: f64) -> String {
    if whole <= 0.0 {
        "0.0".to_string()
    } else {
        format!("{:.1}", (part * 100.0 / whole).clamp(0.0, 100.0))
    }
}

// ---- disk space ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct MountSpace {
    pub filesystem: String,
    pub mount: String,
    pub size: u64,
    pub used: u64,
    pub avail: u64,
}

fn is_pseudo(fs: &str, mount: &str) -> bool {
    const FS: [&str; 8] = [
        "tmpfs", "devtmpfs", "udev", "none", "overlay", "shm", "map", "devfs",
    ];
    const MOUNTS: [&str; 5] = ["/dev", "/sys", "/proc", "/run", "/System/Volumes/VM"];
    FS.iter().any(|p| fs == *p || fs.starts_with("map "))
        || MOUNTS
            .iter()
            .any(|m| mount == *m || mount.starts_with(&format!("{m}/")))
}

/// `df -kP` output (1024-byte blocks) to real mounts with byte counts.
pub fn parse_df_kp(text: &str) -> Vec<MountSpace> {
    let mut rows = Vec::new();
    for line in text.lines().skip(1) {
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.len() < 6 {
            continue;
        }
        // Filesystem 1024-blocks Used Available Capacity Mounted-on (the mount point may contain spaces)
        let Some(pi) = p
            .iter()
            .position(|x| x.ends_with('%'))
            .filter(|i| *i >= 4 && *i + 1 < p.len())
        else {
            continue;
        };
        let (Ok(size), Ok(used), Ok(avail)) = (
            p[pi - 3].parse::<u64>(),
            p[pi - 2].parse::<u64>(),
            p[pi - 1].parse::<u64>(),
        ) else {
            continue;
        };
        let (fs, mount) = (p[0], p[pi + 1..].join(" "));
        let mount = mount.as_str();
        if size == 0 || is_pseudo(fs, mount) {
            continue;
        }
        rows.push(MountSpace {
            filesystem: fs.to_string(),
            mount: mount.to_string(),
            size: size * 1024,
            used: used * 1024,
            avail: avail * 1024,
        });
    }
    rows
}

/// `NAME|USED|FREE` lines (bytes) from PowerShell's `Get-PSDrive`.
pub fn parse_psdrive_bytes(text: &str) -> Vec<MountSpace> {
    text.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.trim().split('|').collect();
            if p.len() != 3 || p[0].is_empty() {
                return None;
            }
            let (used, free) = (
                p[1].trim().parse::<u64>().ok()?,
                p[2].trim().parse::<u64>().ok()?,
            );
            if used + free == 0 {
                return None;
            }
            Some(MountSpace {
                filesystem: format!("{}:", p[0]),
                mount: format!("{}:\\", p[0]),
                size: used + free,
                used,
                avail: free,
            })
        })
        .collect()
}

pub fn mounts() -> Result<Vec<MountSpace>, String> {
    if cfg!(windows) {
        let script = "Get-PSDrive -PSProvider FileSystem | ForEach-Object { '{0}|{1}|{2}' -f $_.Name,$_.Used,$_.Free }";
        let out = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .output()
            .map_err(|e| format!("failed to run powershell: {e}"))?;
        Ok(parse_psdrive_bytes(&String::from_utf8_lossy(&out.stdout)))
    } else {
        let out = Command::new("df")
            .args(["-kP"])
            .output()
            .map_err(|e| format!("failed to run df: {e}"))?;
        Ok(parse_df_kp(&String::from_utf8_lossy(&out.stdout)))
    }
}

/// Facts for the `disks` provider: totals plus `mountN_*` keys for every mount.
pub fn mount_facts(rows: &[MountSpace]) -> Kv {
    let (mut size, mut used, mut avail) = (0u64, 0u64, 0u64);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, m) in rows.iter().enumerate() {
        // bind mounts and subvolumes repeat a device: count its space once
        if seen.insert(m.filesystem.clone()) {
            size += m.size;
            used += m.used;
            avail += m.avail;
        }
        out.push(kv(&format!("mount{i}_path"), &m.mount));
        out.push(kv(&format!("mount{i}_filesystem"), &m.filesystem));
        out.push(kv(&format!("mount{i}_size_bytes"), m.size));
        out.push(kv(&format!("mount{i}_used_bytes"), m.used));
        out.push(kv(&format!("mount{i}_avail_bytes"), m.avail));
        out.push(kv(
            &format!("mount{i}_used_pct"),
            ratio_pct(m.used as f64, (m.used + m.avail) as f64),
        ));
    }
    let mut head = vec![
        kv("count", rows.len()),
        kv("total_bytes", size),
        kv("used_bytes", used),
        kv("avail_bytes", avail),
        kv("used_pct", ratio_pct(used as f64, (used + avail) as f64)),
    ];
    head.extend(out);
    head
}

pub fn disks_facts() -> Result<Kv, String> {
    let rows = mounts()?;
    if rows.is_empty() {
        return Err("no disks reported".to_string());
    }
    Ok(mount_facts(&rows))
}

// ---- CPU performance --------------------------------------------------------

/// One `cpu`/`cpuN` line of `/proc/stat`: busy and total jiffies.
#[derive(Debug, Clone, PartialEq)]
pub struct CpuTimes {
    pub name: String,
    pub busy: u64,
    pub total: u64,
}

pub fn parse_proc_stat(text: &str) -> Vec<CpuTimes> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let name = it.next()?;
            if !name.starts_with("cpu") {
                return None;
            }
            let v: Vec<u64> = it.filter_map(|x| x.parse().ok()).collect();
            if v.len() < 4 {
                return None;
            }
            // user nice system idle iowait irq softirq steal ...
            let idle = v[3] + v.get(4).copied().unwrap_or(0);
            let total: u64 = v.iter().take(8).sum();
            Some(CpuTimes {
                name: name.to_string(),
                busy: total.saturating_sub(idle),
                total,
            })
        })
        .collect()
}

/// Utilisation of every CPU between two samples, as `(name, pct)`; `cpu` is the aggregate.
pub fn cpu_utilisation(a: &[CpuTimes], b: &[CpuTimes]) -> Vec<(String, String)> {
    b.iter()
        .filter_map(|n| {
            let o = a.iter().find(|o| o.name == n.name)?;
            let total = n.total.saturating_sub(o.total) as f64;
            let busy = n.busy.saturating_sub(o.busy) as f64;
            Some((n.name.clone(), ratio_pct(busy, total)))
        })
        .collect()
}

/// macOS per-core ticks `[user, system, idle, nice]` as `/proc/stat`-style times: `cpuN` plus the `cpu` aggregate first.
pub fn ticks_to_cpu_times(cores: &[[u64; 4]]) -> Vec<CpuTimes> {
    let times = |name: String, t: [u64; 4]| CpuTimes {
        name,
        busy: t[0] + t[1] + t[3],
        total: t.iter().sum(),
    };
    let mut sum = [0u64; 4];
    for c in cores {
        for (s, v) in sum.iter_mut().zip(c) {
            *s += v;
        }
    }
    let mut out = vec![times("cpu".to_string(), sum)];
    out.extend(
        cores
            .iter()
            .enumerate()
            .map(|(i, c)| times(format!("cpu{i}"), *c)),
    );
    out
}

/// Average of the `cpu MHz` lines of `/proc/cpuinfo`.
pub fn parse_cpuinfo_mhz(text: &str) -> Option<f64> {
    let v: Vec<f64> = text
        .lines()
        .filter(|l| l.starts_with("cpu MHz"))
        .filter_map(|l| l.split_once(':')?.1.trim().parse().ok())
        .collect();
    if v.is_empty() {
        None
    } else {
        Some(v.iter().sum::<f64>() / v.len() as f64)
    }
}

/// `CPU usage: 5.2% user, 10.0% sys, 84.7% idle` from macOS `top`; the last such line wins.
pub fn parse_top_cpu_line(text: &str) -> Option<(f64, f64, f64)> {
    let line = text.lines().rev().find(|l| l.contains("CPU usage:"))?;
    let grab = |label: &str| -> Option<f64> {
        let idx = line.find(label)?;
        let before = line[..idx].trim_end();
        before
            .rsplit(|c: char| c.is_whitespace() || c == ':')
            .next()?
            .trim_end_matches('%')
            .parse()
            .ok()
    };
    Some((grab("user")?, grab("sys")?, grab("idle")?))
}

fn pct_str(v: f64) -> String {
    format!("{:.1}", v.clamp(0.0, 100.0))
}

pub fn cpuperf_facts() -> Result<Kv, String> {
    let mut out = Kv::new();
    if cfg!(windows) {
        let script = "$p = Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor; \
            foreach ($c in $p) { if ($c.Name -eq '_Total') { 'util_pct=' + $c.PercentProcessorTime } else { 'cpu' + ($c.Name -replace ',','_') + '_pct=' + $c.PercentProcessorTime } }; \
            $q = Get-CimInstance Win32_Processor | Select-Object -First 1; \
            'freq_mhz=' + $q.CurrentClockSpeed; 'max_freq_mhz=' + $q.MaxClockSpeed; 'physical_cores=' + $q.NumberOfCores";
        let text = run_text(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", script],
        )
        .ok_or_else(|| "could not read CPU counters from PowerShell".to_string())?;
        out.extend(parse_kv_lines(&text));
        out.insert(0, kv("sample_ms", 0));
        return Ok(order_cpuperf(out));
    }
    if cfg!(target_os = "macos") {
        if let Some(a) = crate::sys::cpu_ticks_per_core() {
            let ms = sleep_sample();
            let b = crate::sys::cpu_ticks_per_core().unwrap_or_else(|| a.clone());
            let util = cpu_utilisation(&ticks_to_cpu_times(&a), &ticks_to_cpu_times(&b));
            if let Some((_, p)) = util.iter().find(|(n, _)| n == "cpu") {
                out.push(kv("util_pct", p));
            }
            out.push(kv("sample_ms", ms));
            for (n, p) in util.iter().filter(|(n, _)| n != "cpu") {
                out.push(kv(&format!("{n}_pct"), p));
            }
        } else {
            // Mach call failed: total only, from top
            let text = run_text("top", &["-l", "2", "-n", "0", "-s", "0"])
                .ok_or_else(|| "could not run top".to_string())?;
            let (user, sys, idle) = parse_top_cpu_line(&text)
                .ok_or_else(|| "could not parse top output".to_string())?;
            out.push(kv("util_pct", pct_str(100.0 - idle)));
            out.push(kv("user_pct", pct_str(user)));
            out.push(kv("system_pct", pct_str(sys)));
            out.push(kv("idle_pct", pct_str(idle)));
        }
        if let Some(p) = run_text("sysctl", &["-n", "hw.physicalcpu"]) {
            out.push(kv("physical_cores", p));
        }
        if let Some(hz) =
            run_text("sysctl", &["-n", "hw.cpufrequency"]).and_then(|t| t.parse::<u64>().ok())
        {
            out.push(kv("freq_mhz", hz / 1_000_000)); // Intel only; Apple silicon does not report it
        }
        return Ok(out);
    }
    let first = std::fs::read_to_string("/proc/stat")
        .map_err(|e| format!("cannot read /proc/stat: {e}"))?;
    let a = parse_proc_stat(&first);
    let ms = sleep_sample();
    let b = parse_proc_stat(&std::fs::read_to_string("/proc/stat").map_err(|e| e.to_string())?);
    let util = cpu_utilisation(&a, &b);
    if let Some((_, p)) = util.iter().find(|(n, _)| n == "cpu") {
        out.push(kv("util_pct", p));
    }
    out.push(kv("sample_ms", ms));
    for (n, p) in util.iter().filter(|(n, _)| n != "cpu") {
        out.push(kv(&format!("{n}_pct"), p));
    }
    if let Some(mhz) = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|t| parse_cpuinfo_mhz(&t))
    {
        out.push(kv("freq_mhz", format!("{mhz:.0}")));
    }
    if let Some(mhz) =
        std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
    {
        out.push(kv("max_freq_mhz", mhz / 1000));
    }
    Ok(out)
}

/// Windows facts arrive in counter order; put the aggregate first.
fn order_cpuperf(mut v: Kv) -> Kv {
    v.sort_by_key(|(k, _)| {
        if k == "sample_ms" {
            0
        } else if k == "util_pct" {
            1
        } else {
            2
        }
    });
    v
}

// ---- disk performance ------------------------------------------------------

/// Cumulative counters of one block device (`/proc/diskstats`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiskCounters {
    pub name: String,
    pub reads: u64,
    pub read_sectors: u64,
    pub read_ms: u64,
    pub writes: u64,
    pub write_sectors: u64,
    pub write_ms: u64,
    pub io_ms: u64,
}

/// Whole physical-looking disks only: no partitions, loop, ram or device-mapper nodes.
pub fn is_whole_disk(name: &str) -> bool {
    if ["loop", "ram", "zram", "fd", "dm-", "sr", "nbd"]
        .iter()
        .any(|p| name.starts_with(p))
    {
        return false;
    }
    let ends_digit = name.chars().last().is_some_and(|c| c.is_ascii_digit());
    if name.starts_with("nvme") || name.starts_with("mmcblk") {
        // nvme0n1 is a disk, nvme0n1p2 a partition
        return !name.rsplit_once('p').is_some_and(|(h, t)| {
            h.chars().last().is_some_and(|c| c.is_ascii_digit())
                && !t.is_empty()
                && t.chars().all(|c| c.is_ascii_digit())
        });
    }
    !ends_digit || name.starts_with("md") // sda1 / vda2 are partitions; md0 is an array
}

pub fn parse_diskstats(text: &str) -> Vec<DiskCounters> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 13 || !is_whole_disk(f[2]) {
                return None;
            }
            let n = |i: usize| f[i].parse::<u64>().ok();
            Some(DiskCounters {
                name: f[2].to_string(),
                reads: n(3)?,
                read_sectors: n(5)?,
                read_ms: n(6)?,
                writes: n(7)?,
                write_sectors: n(9)?,
                write_ms: n(10)?,
                io_ms: n(12)?,
            })
        })
        .collect()
}

/// Rates between two samples taken `ms` apart; sectors are 512 bytes.
pub fn diskio_rates(a: &[DiskCounters], b: &[DiskCounters], ms: u64) -> Kv {
    let secs = ms.max(1) as f64 / 1000.0;
    let d = |n: u64, o: u64| n.saturating_sub(o);
    let (mut rb, mut wb, mut ro, mut wo, mut rms, mut wms, mut busy) =
        (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut per_dev = Vec::new();
    let mut names = Vec::new();
    for n in b {
        let Some(o) = a.iter().find(|o| o.name == n.name) else {
            continue;
        };
        let (drb, dwb) = (
            d(n.read_sectors, o.read_sectors) * 512,
            d(n.write_sectors, o.write_sectors) * 512,
        );
        let (dro, dwo) = (d(n.reads, o.reads), d(n.writes, o.writes));
        rb += drb;
        wb += dwb;
        ro += dro;
        wo += dwo;
        rms += d(n.read_ms, o.read_ms);
        wms += d(n.write_ms, o.write_ms);
        let dbusy = d(n.io_ms, o.io_ms);
        busy += dbusy;
        names.push(n.name.clone());
        per_dev.push(kv(
            &format!("{}_read_bytes_per_sec", n.name),
            (drb as f64 / secs) as u64,
        ));
        per_dev.push(kv(
            &format!("{}_write_bytes_per_sec", n.name),
            (dwb as f64 / secs) as u64,
        ));
        per_dev.push(kv(
            &format!("{}_busy_pct", n.name),
            ratio_pct(dbusy as f64, ms as f64),
        ));
    }
    let lat = |t: u64, ios: u64| {
        if ios == 0 {
            "0.0".to_string()
        } else {
            format!("{:.2}", t as f64 / ios as f64)
        }
    };
    let mut out = vec![
        kv("sample_ms", ms),
        kv("devices", names.len()),
        kv("device_names", names.join(",")),
        kv("read_bytes_per_sec", (rb as f64 / secs) as u64),
        kv("write_bytes_per_sec", (wb as f64 / secs) as u64),
        kv("total_bytes_per_sec", ((rb + wb) as f64 / secs) as u64),
        kv("read_iops", (ro as f64 / secs).round() as u64),
        kv("write_iops", (wo as f64 / secs).round() as u64),
        kv("iops", ((ro + wo) as f64 / secs).round() as u64),
        kv("read_latency_ms", lat(rms, ro)),
        kv("write_latency_ms", lat(wms, wo)),
    ];
    if !names.is_empty() {
        // Busy time is summed over devices; report the average device.
        out.push(kv(
            "busy_pct",
            ratio_pct(busy as f64, ms as f64 * names.len() as f64),
        ));
    }
    out.extend(per_dev);
    out
}

/// `iostat -Id` on macOS: cumulative `(transfers, megabytes)` summed over disks.
pub fn parse_iostat_cumulative(text: &str) -> Option<(f64, f64)> {
    let last = text.lines().rev().find(|l| !l.trim().is_empty())?;
    let nums: Vec<f64> = last
        .split_whitespace()
        .map(|x| x.parse::<f64>())
        .collect::<Result<_, _>>()
        .ok()?;
    if nums.is_empty() || !nums.len().is_multiple_of(3) {
        return None;
    }
    let (mut x, mut mb) = (0.0, 0.0);
    for c in nums.chunks(3) {
        x += c[1];
        mb += c[2];
    }
    Some((x, mb))
}

pub fn diskio_facts() -> Result<Kv, String> {
    if cfg!(windows) {
        let script = "$d = Get-CimInstance Win32_PerfFormattedData_PerfDisk_PhysicalDisk | Where-Object { $_.Name -eq '_Total' }; \
            'read_bytes_per_sec=' + $d.DiskReadBytesPersec; 'write_bytes_per_sec=' + $d.DiskWriteBytesPersec; \
            'read_iops=' + $d.DiskReadsPersec; 'write_iops=' + $d.DiskWritesPersec; \
            'read_latency_ms=' + [math]::Round($d.AvgDisksecPerRead * 1000, 2); 'write_latency_ms=' + [math]::Round($d.AvgDisksecPerWrite * 1000, 2); \
            'busy_pct=' + [math]::Min(100, $d.PercentDiskTime)";
        let text = run_text(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", script],
        )
        .ok_or_else(|| "could not read disk counters from PowerShell".to_string())?;
        let mut facts = parse_kv_lines(&text);
        let get = |f: &Kv, k: &str| {
            f.iter()
                .find(|(n, _)| n == k)
                .and_then(|(_, v)| v.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let (r, w, ro, wo) = (
            get(&facts, "read_bytes_per_sec"),
            get(&facts, "write_bytes_per_sec"),
            get(&facts, "read_iops"),
            get(&facts, "write_iops"),
        );
        facts.push(kv("total_bytes_per_sec", r + w));
        facts.push(kv("iops", ro + wo));
        return Ok(facts);
    }
    if cfg!(target_os = "macos") {
        let a = run_text("iostat", &["-Id"])
            .and_then(|t| parse_iostat_cumulative(&t))
            .ok_or_else(|| "could not read iostat".to_string())?;
        let ms = sleep_sample();
        let b = run_text("iostat", &["-Id"])
            .and_then(|t| parse_iostat_cumulative(&t))
            .ok_or_else(|| "could not read iostat".to_string())?;
        let secs = ms as f64 / 1000.0;
        return Ok(vec![
            kv("sample_ms", ms),
            kv(
                "total_bytes_per_sec",
                (((b.1 - a.1).max(0.0) * 1_048_576.0) / secs) as u64,
            ),
            kv("iops", (((b.0 - a.0).max(0.0)) / secs).round() as u64),
        ]);
    }
    let read = || {
        std::fs::read_to_string("/proc/diskstats")
            .map_err(|e| format!("cannot read /proc/diskstats: {e}"))
    };
    let a = parse_diskstats(&read()?);
    let ms = sleep_sample();
    let b = parse_diskstats(&read()?);
    Ok(diskio_rates(&a, &b, ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn df_kp_skips_pseudo_filesystems() {
        let t = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 1000 400 600 40% /\ntmpfs 50 0 50 0% /run\n/dev/sdb1 2000 500 1500 25% /mnt/data disk\nudev 10 0 10 0% /dev\n";
        let r = parse_df_kp(t);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].size, 1000 * 1024);
        assert_eq!(r[0].avail, 600 * 1024);
        assert_eq!(r[1].mount, "/mnt/data disk");
        let f = mount_facts(&r[..1]);
        assert!(f.contains(&("mount0_path".to_string(), "/".to_string())));
        assert!(f.contains(&("used_pct".to_string(), "40.0".to_string())));
    }

    #[test]
    fn psdrive_bytes() {
        let r = parse_psdrive_bytes("C|100|300\nD|0|0\nbad\n");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].size, 400);
        assert_eq!(r[0].mount, "C:\\");
    }

    #[test]
    fn cpu_utilisation_between_samples() {
        let a = parse_proc_stat("cpu 100 0 100 800 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0\nintr 1\n");
        let b = parse_proc_stat("cpu 150 0 150 900 0 0 0 0\ncpu0 50 0 50 500 0 0 0 0\n");
        assert_eq!(a.len(), 2);
        let u = cpu_utilisation(&a, &b);
        assert_eq!(u[0], ("cpu".to_string(), "50.0".to_string()));
        assert_eq!(u[1], ("cpu0".to_string(), "0.0".to_string()));
    }

    #[test]
    fn macos_ticks_become_per_core_utilisation() {
        let a = ticks_to_cpu_times(&[[10, 10, 80, 0], [0, 0, 100, 0]]);
        let b = ticks_to_cpu_times(&[[30, 20, 150, 0], [0, 0, 200, 0]]);
        let u = cpu_utilisation(&a, &b);
        assert_eq!(u[0], ("cpu".to_string(), "15.0".to_string())); // 30 busy of 200
        assert_eq!(u[1], ("cpu0".to_string(), "30.0".to_string()));
        assert_eq!(u[2], ("cpu1".to_string(), "0.0".to_string()));
    }

    #[test]
    fn mhz_and_top_parsing() {
        assert_eq!(
            parse_cpuinfo_mhz("cpu MHz\t\t: 1000.0\ncpu MHz\t\t: 3000.0\n"),
            Some(2000.0)
        );
        assert_eq!(parse_cpuinfo_mhz("model name: x\n"), None);
        let t = "CPU usage: 9.0% user, 9.0% sys, 82.0% idle\nCPU usage: 5.20% user, 10.00% sys, 84.80% idle\n";
        assert_eq!(parse_top_cpu_line(t), Some((5.2, 10.0, 84.8)));
        assert_eq!(parse_top_cpu_line("nothing"), None);
    }

    #[test]
    fn whole_disk_filter() {
        for n in ["sda", "vdb", "nvme0n1", "mmcblk0", "md0", "xvda"] {
            assert!(is_whole_disk(n), "{n}");
        }
        for n in [
            "sda1",
            "nvme0n1p2",
            "mmcblk0p1",
            "loop0",
            "dm-0",
            "ram0",
            "sr0",
        ] {
            assert!(!is_whole_disk(n), "{n}");
        }
    }

    #[test]
    fn diskstats_rates() {
        let line = |name: &str, r: u64, rs: u64, rms: u64, w: u64, ws: u64, wms: u64, io: u64| {
            format!("   8       0 {name} {r} 0 {rs} {rms} {w} 0 {ws} {wms} 0 {io} 0\n")
        };
        let a = parse_diskstats(
            &(line("sda", 10, 100, 10, 10, 100, 10, 0) + &line("sda1", 1, 1, 1, 1, 1, 1, 1)),
        );
        assert_eq!(a.len(), 1);
        // +100 reads (2000 sectors, 200ms), +50 writes (1000 sectors, 100ms) over 500ms, disk busy 250ms
        let b = parse_diskstats(&line("sda", 110, 2100, 210, 60, 1100, 110, 250));
        let f = diskio_rates(&a, &b, 500);
        let get = |k: &str| f.iter().find(|(n, _)| n == k).unwrap().1.clone();
        assert_eq!(get("read_bytes_per_sec"), "2048000");
        assert_eq!(get("write_bytes_per_sec"), "1024000");
        assert_eq!(get("read_iops"), "200");
        assert_eq!(get("iops"), "300");
        assert_eq!(get("read_latency_ms"), "2.00");
        assert_eq!(get("write_latency_ms"), "2.00");
        assert_eq!(get("busy_pct"), "50.0");
        assert_eq!(get("sda_busy_pct"), "50.0");
    }

    #[test]
    fn iostat_cumulative() {
        let t = "              disk0               disk4 \n    KB/t  xfrs    MB     KB/t  xfrs    MB \n   20.00   100   2.00    10.00    50   1.00 \n";
        assert_eq!(parse_iostat_cumulative(t), Some((150.0, 3.0)));
        assert_eq!(parse_iostat_cumulative("garbage here\n"), None);
    }
}
