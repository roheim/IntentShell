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
                use_pct: parts.iter().find(|p| p.ends_with('%')).copied().unwrap_or("-").to_string(),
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
        let (Ok(used), Ok(free)) = (parts[1].trim().parse::<u64>(), parts[2].trim().parse::<u64>()) else {
            continue;
        };
        let size = used + free;
        let pct = if size == 0 { 0 } else { used * 100 / size };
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
    fn parses_df() {
        let r = parse_df("Filesystem Size Used Avail Use% Mounted on\n/dev/sda1 100G 40G 60G 40% /\n");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].mount, "/");
    }
}
