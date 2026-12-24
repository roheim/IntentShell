//! IntentShell native module for Redis: service control, memory, clients and
//! the slow log. Speaks RESP2 over TCP with std only (no TLS, no crates).
//!
//! Build: `cargo build --release` in this directory, then install
//! `target/release/module` as `redis/module.bin` in a module directory.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::Command;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- RESP

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Nil,
    Int(i64),
    Str(String),
    Err(String),
    Arr(Vec<Val>),
}

impl Val {
    fn text(&self) -> String {
        match self {
            Val::Str(s) => s.clone(),
            Val::Int(i) => i.to_string(),
            Val::Err(e) => e.clone(),
            Val::Nil => String::new(),
            Val::Arr(_) => String::new(),
        }
    }
}

pub fn encode(args: &[&str]) -> Vec<u8> {
    let mut o = format!("*{}\r\n", args.len()).into_bytes();
    for a in args {
        o.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
        o.extend_from_slice(a.as_bytes());
        o.extend_from_slice(b"\r\n");
    }
    o
}

pub fn read_val<R: BufRead>(r: &mut R) -> io::Result<Val> {
    let mut line = String::new();
    if r.read_line(&mut line)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed",
        ));
    }
    let line = line.trim_end_matches(['\r', '\n']);
    let (t, rest) = line.split_at(line.chars().next().map(|c| c.len_utf8()).unwrap_or(0));
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
    match t {
        "+" => Ok(Val::Str(rest.to_string())),
        "-" => Ok(Val::Err(rest.to_string())),
        ":" => Ok(Val::Int(rest.parse().map_err(|_| bad("bad integer"))?)),
        "$" => {
            let n: i64 = rest.parse().map_err(|_| bad("bad bulk length"))?;
            if n < 0 {
                return Ok(Val::Nil);
            }
            let mut buf = vec![0u8; n as usize + 2];
            r.read_exact(&mut buf)?;
            buf.truncate(n as usize);
            Ok(Val::Str(String::from_utf8_lossy(&buf).into_owned()))
        }
        "*" => {
            let n: i64 = rest.parse().map_err(|_| bad("bad array length"))?;
            if n < 0 {
                return Ok(Val::Nil);
            }
            let mut v = Vec::new();
            for _ in 0..n {
                v.push(read_val(r)?);
            }
            Ok(Val::Arr(v))
        }
        _ => Err(bad("unexpected reply")),
    }
}

// ---------------------------------------------------------------- connection

#[derive(Debug, Clone)]
pub struct Opts {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub db: u32,
    pub json: bool,
}

/// `redis://[user:pass@]host[:port][/db]` into `o`.
pub fn apply_url(o: &mut Opts, url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("redis://")
        .ok_or("only redis:// URLs are supported (no TLS)")?;
    let (auth_host, db) = match rest.split_once('/') {
        Some((a, d)) => (a, d),
        None => (rest, ""),
    };
    let host = match auth_host.rsplit_once('@') {
        Some((auth, h)) => {
            match auth.split_once(':') {
                Some((u, p)) => {
                    if !u.is_empty() {
                        o.user = Some(u.to_string());
                    }
                    o.password = Some(p.to_string());
                }
                None => o.password = Some(auth.to_string()),
            }
            h
        }
        None => auth_host,
    };
    match host.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.parse::<u16>().is_ok() => {
            o.host = h.to_string();
            o.port = p.parse().unwrap();
        }
        _ => {
            if !host.is_empty() {
                o.host = host.to_string();
            }
        }
    }
    if !db.is_empty() {
        o.db = db.parse().map_err(|_| format!("bad database '{db}'"))?;
    }
    Ok(())
}

pub struct Conn {
    r: BufReader<TcpStream>,
    w: TcpStream,
}

impl Conn {
    pub fn open(o: &Opts) -> Result<Conn, String> {
        let addr = (o.host.as_str(), o.port)
            .to_socket_addrs()
            .map_err(|e| format!("{}:{}: {e}", o.host, o.port))?
            .next()
            .ok_or_else(|| format!("{}:{}: no address", o.host, o.port))?;
        let s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
            .map_err(|e| format!("cannot connect to {}:{}: {e}", o.host, o.port))?;
        s.set_read_timeout(Some(Duration::from_secs(10))).ok();
        s.set_write_timeout(Some(Duration::from_secs(10))).ok();
        let mut c = Conn {
            r: BufReader::new(s.try_clone().map_err(|e| e.to_string())?),
            w: s,
        };
        if let Some(p) = &o.password {
            let r = match &o.user {
                Some(u) => c.cmd(&["AUTH", u, p]),
                None => c.cmd(&["AUTH", p]),
            };
            r.map_err(|e| format!("authentication failed: {e}"))?;
        }
        if o.db != 0 {
            c.cmd(&["SELECT", &o.db.to_string()])?;
        }
        Ok(c)
    }

    /// Send one command; a Redis error reply becomes `Err`.
    pub fn cmd(&mut self, args: &[&str]) -> Result<Val, String> {
        self.w.write_all(&encode(args)).map_err(|e| e.to_string())?;
        match read_val(&mut self.r).map_err(|e| e.to_string())? {
            Val::Err(e) => Err(e),
            v => Ok(v),
        }
    }

    /// Send a command whose success may be a closed connection (SHUTDOWN).
    fn send_only(&mut self, args: &[&str]) -> Result<(), String> {
        self.w.write_all(&encode(args)).map_err(|e| e.to_string())?;
        match read_val(&mut self.r) {
            Ok(Val::Err(e)) => Err(e),
            _ => Ok(()),
        }
    }
}

// ---------------------------------------------------------------- output

pub enum Report {
    Kv(Vec<(String, String)>),
    Table(Vec<&'static str>, Vec<Vec<String>>),
    Text(String),
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn json_val(s: &str) -> String {
    let plain_int =
        s.parse::<i64>().is_ok() && !(s.len() > 1 && s.starts_with('0')) && !s.starts_with('+');
    if plain_int {
        s.to_string()
    } else {
        json_str(s)
    }
}

pub fn render(r: &Report, json: bool) -> String {
    match (r, json) {
        (Report::Kv(kv), true) => {
            let f: Vec<String> = kv
                .iter()
                .map(|(k, v)| format!("{}:{}", json_str(k), json_val(v)))
                .collect();
            format!("{{{}}}\n", f.join(","))
        }
        (Report::Kv(kv), false) => {
            let w = kv.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
            kv.iter().map(|(k, v)| format!("{k:<w$}  {v}\n")).collect()
        }
        (Report::Table(h, rows), true) => {
            let objs: Vec<String> = rows
                .iter()
                .map(|row| {
                    let f: Vec<String> = h
                        .iter()
                        .zip(row)
                        .map(|(k, v)| format!("{}:{}", json_str(k), json_val(v)))
                        .collect();
                    format!("{{{}}}", f.join(","))
                })
                .collect();
            format!("[{}]\n", objs.join(","))
        }
        (Report::Table(h, rows), false) => {
            let mut w: Vec<usize> = h.iter().map(|x| x.len()).collect();
            for row in rows {
                for (i, c) in row.iter().enumerate() {
                    w[i] = w[i].max(c.chars().count());
                }
            }
            let line = |cells: Vec<String>| {
                let mut s = String::new();
                for (i, c) in cells.iter().enumerate() {
                    if i + 1 == cells.len() {
                        s.push_str(c);
                    } else {
                        s.push_str(&format!("{:<1$}  ", c, w[i]));
                    }
                }
                s.push('\n');
                s
            };
            let mut o = line(h.iter().map(|x| x.to_uppercase()).collect());
            for row in rows {
                o.push_str(&line(row.clone()));
            }
            o
        }
        (Report::Text(t), true) => format!("{}\n", json_str(t)),
        (Report::Text(t), false) => format!("{}\n", t.trim_end()),
    }
}

// ---------------------------------------------------------------- helpers

/// `INFO` text into a map (section headers and blank lines skipped).
pub fn info_map(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.to_string(), v.trim().to_string()))
        .collect()
}

/// One `CLIENT LIST` line (`id=3 addr=... name= ...`) into a map.
pub fn client_fields(line: &str) -> HashMap<String, String> {
    line.split(' ')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Unix seconds as `YYYY-MM-DD HH:MM:SS` (UTC).
pub fn fmt_time(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub fn fmt_ms(us: i64) -> String {
    format!("{:.3}", us as f64 / 1000.0)
}

pub fn fmt_bytes(b: i64) -> String {
    let u = ["B", "K", "M", "G", "T"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i + 1 < u.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b}B")
    } else {
        format!("{v:.2}{}", u[i])
    }
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        let t: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{t}…")
    } else {
        s.to_string()
    }
}

fn info(c: &mut Conn, section: &str) -> Result<HashMap<String, String>, String> {
    Ok(info_map(&c.cmd(&["INFO", section])?.text()))
}

fn get<'a>(m: &'a HashMap<String, String>, k: &str) -> &'a str {
    m.get(k).map(|s| s.as_str()).unwrap_or("")
}

// ---------------------------------------------------------------- commands

fn cmd_ping(c: &mut Conn) -> Result<Report, String> {
    let t = Instant::now();
    c.cmd(&["PING"])?;
    Ok(Report::Kv(vec![
        ("reply".into(), "PONG".into()),
        (
            "latency_ms".into(),
            format!("{:.3}", t.elapsed().as_secs_f64() * 1000.0),
        ),
    ]))
}

fn cmd_status(c: &mut Conn) -> Result<Report, String> {
    let s = info(c, "server")?;
    let cl = info(c, "clients")?;
    let m = info(c, "memory")?;
    let r = info(c, "replication")?;
    let st = info(c, "stats")?;
    let keys = c.cmd(&["DBSIZE"])?.text();
    let mut kv: Vec<(String, String)> = vec![];
    let mut push = |k: &str, v: String| kv.push((k.to_string(), v));
    push("version", get(&s, "redis_version").into());
    push("mode", get(&s, "redis_mode").into());
    push("port", get(&s, "tcp_port").into());
    push("uptime_seconds", get(&s, "uptime_in_seconds").into());
    push("role", get(&r, "role").into());
    push("connected_clients", get(&cl, "connected_clients").into());
    push("used_memory", get(&m, "used_memory_human").into());
    push("keys", keys);
    push("ops_per_sec", get(&st, "instantaneous_ops_per_sec").into());
    push("keyspace_hits", get(&st, "keyspace_hits").into());
    push("keyspace_misses", get(&st, "keyspace_misses").into());
    Ok(Report::Kv(kv))
}

fn config_get(c: &mut Conn, k: &str) -> Result<String, String> {
    match c.cmd(&["CONFIG", "GET", k])? {
        Val::Arr(a) if a.len() >= 2 => Ok(a[1].text()),
        _ => Ok(String::new()),
    }
}

fn cmd_memory(c: &mut Conn, a: &[String]) -> Result<Report, String> {
    match a.first().map(|s| s.as_str()) {
        None | Some("stats") | Some("info") => {
            let m = info(c, "memory")?;
            let used: i64 = get(&m, "used_memory").parse().unwrap_or(0);
            let max: i64 = get(&m, "maxmemory").parse().unwrap_or(0);
            let mut kv = vec![
                ("used".to_string(), get(&m, "used_memory_human").to_string()),
                ("used_bytes".into(), used.to_string()),
                ("rss".into(), get(&m, "used_memory_rss_human").to_string()),
                ("peak".into(), get(&m, "used_memory_peak_human").to_string()),
                (
                    "dataset".into(),
                    get(&m, "used_memory_dataset")
                        .parse()
                        .map(fmt_bytes)
                        .unwrap_or_default(),
                ),
                (
                    "fragmentation_ratio".into(),
                    get(&m, "mem_fragmentation_ratio").to_string(),
                ),
                ("allocator".into(), get(&m, "mem_allocator").to_string()),
                (
                    "maxmemory".into(),
                    if max == 0 {
                        "unlimited".into()
                    } else {
                        fmt_bytes(max)
                    },
                ),
                (
                    "maxmemory_policy".into(),
                    get(&m, "maxmemory_policy").to_string(),
                ),
            ];
            if max > 0 {
                kv.push((
                    "used_percent".into(),
                    format!("{:.1}", used as f64 * 100.0 / max as f64),
                ));
            }
            kv.push(("keys".into(), c.cmd(&["DBSIZE"])?.text()));
            Ok(Report::Kv(kv))
        }
        Some("doctor") => Ok(Report::Text(c.cmd(&["MEMORY", "DOCTOR"])?.text())),
        Some("key") | Some("usage") => {
            if a.len() < 2 {
                return Err("usage: redis memory key KEY...".into());
            }
            let mut rows = vec![];
            for k in &a[1..] {
                let bytes = match c.cmd(&["MEMORY", "USAGE", k, "SAMPLES", "0"])? {
                    Val::Int(n) => n.to_string(),
                    _ => "-".into(),
                };
                let ty = c.cmd(&["TYPE", k])?.text();
                let ttl = c.cmd(&["TTL", k])?.text();
                rows.push(vec![k.clone(), ty, bytes, ttl]);
            }
            Ok(Report::Table(vec!["key", "type", "bytes", "ttl"], rows))
        }
        Some("purge") => {
            c.cmd(&["MEMORY", "PURGE"])?;
            Ok(Report::Text("purged".into()))
        }
        Some(x) => Err(format!(
            "unknown memory subcommand '{x}' (stats, key, doctor, purge)"
        )),
    }
}

fn client_rows(c: &mut Conn) -> Result<Vec<HashMap<String, String>>, String> {
    let t = c.cmd(&["CLIENT", "LIST"])?.text();
    Ok(t.lines()
        .filter(|l| !l.trim().is_empty())
        .map(client_fields)
        .collect())
}

fn cmd_clients(c: &mut Conn, a: &[String]) -> Result<Report, String> {
    match a.first().map(|s| s.as_str()) {
        None | Some("list") => {
            let mut rows: Vec<Vec<String>> = client_rows(c)?
                .iter()
                .map(|f| {
                    ["id", "addr", "name", "age", "idle", "db", "cmd"]
                        .iter()
                        .map(|k| f.get(*k).cloned().unwrap_or_default())
                        .collect()
                })
                .collect();
            rows.sort_by_key(|r| r[0].parse::<i64>().unwrap_or(0));
            Ok(Report::Table(
                vec!["id", "addr", "name", "age", "idle", "db", "cmd"],
                rows,
            ))
        }
        Some("count") | Some("summary") => {
            let cl = info(c, "clients")?;
            let rows = client_rows(c)?;
            let idle60 = rows
                .iter()
                .filter(|f| {
                    f.get("idle")
                        .and_then(|v| v.parse::<i64>().ok())
                        .unwrap_or(0)
                        >= 60
                })
                .count();
            Ok(Report::Kv(vec![
                ("connected".into(), get(&cl, "connected_clients").into()),
                ("blocked".into(), get(&cl, "blocked_clients").into()),
                ("idle_over_60s".into(), idle60.to_string()),
                ("maxclients".into(), config_get(c, "maxclients")?),
                ("timeout".into(), config_get(c, "timeout")?),
            ]))
        }
        Some("kill") => {
            let t = a.get(1).ok_or("usage: redis clients kill ID|ADDR:PORT")?;
            let n = if t.contains(':') {
                c.cmd(&["CLIENT", "KILL", t])?;
                1
            } else {
                match c.cmd(&["CLIENT", "KILL", "ID", t])? {
                    Val::Int(n) => n,
                    _ => 0,
                }
            };
            if n == 0 {
                return Err(format!("no such client: {t}"));
            }
            Ok(Report::Text(format!("killed {t}")))
        }
        Some("kill-idle") => {
            let secs: i64 = a
                .get(1)
                .and_then(|s| s.parse().ok())
                .ok_or("usage: redis clients kill-idle SECONDS")?;
            let me = c.cmd(&["CLIENT", "ID"])?.text();
            let mut n = 0;
            for f in client_rows(c)? {
                let id = f.get("id").cloned().unwrap_or_default();
                let idle: i64 = f.get("idle").and_then(|v| v.parse().ok()).unwrap_or(0);
                if id != me && idle >= secs {
                    c.cmd(&["CLIENT", "KILL", "ID", &id])?;
                    n += 1;
                }
            }
            Ok(Report::Text(format!(
                "killed {n} client(s) idle for {secs}s or more"
            )))
        }
        Some(x) => Err(format!(
            "unknown clients subcommand '{x}' (list, count, kill, kill-idle)"
        )),
    }
}

fn cmd_slow(c: &mut Conn, a: &[String]) -> Result<Report, String> {
    match a.first().map(|s| s.as_str()) {
        Some("len") => Ok(Report::Kv(vec![(
            "entries".into(),
            c.cmd(&["SLOWLOG", "LEN"])?.text(),
        )])),
        Some("reset") => {
            c.cmd(&["SLOWLOG", "RESET"])?;
            Ok(Report::Text("slow log cleared".into()))
        }
        Some("threshold") => match a.get(1) {
            None => {
                let us = config_get(c, "slowlog-log-slower-than")?;
                Ok(Report::Kv(vec![
                    ("threshold_us".into(), us),
                    ("max_len".into(), config_get(c, "slowlog-max-len")?),
                ]))
            }
            Some(v) => {
                v.parse::<i64>()
                    .map_err(|_| format!("bad threshold '{v}' (microseconds)"))?;
                c.cmd(&["CONFIG", "SET", "slowlog-log-slower-than", v])?;
                Ok(Report::Text(format!(
                    "slow queries are now those over {v} microseconds"
                )))
            }
        },
        other => {
            let n = match other {
                None => "10".to_string(),
                Some(x) if x.parse::<u32>().is_ok() => x.to_string(),
                Some(x) => {
                    return Err(format!(
                        "unknown slow subcommand '{x}' (N, len, reset, threshold)"
                    ))
                }
            };
            let v = c.cmd(&["SLOWLOG", "GET", &n])?;
            let mut rows = vec![];
            if let Val::Arr(entries) = v {
                for e in entries {
                    let Val::Arr(f) = e else { continue };
                    if f.len() < 4 {
                        continue;
                    }
                    let ts = match &f[1] {
                        Val::Int(t) => fmt_time(*t),
                        _ => String::new(),
                    };
                    let us = match &f[2] {
                        Val::Int(u) => fmt_ms(*u),
                        _ => String::new(),
                    };
                    let cmdline = match &f[3] {
                        Val::Arr(w) => w.iter().map(|x| x.text()).collect::<Vec<_>>().join(" "),
                        _ => String::new(),
                    };
                    rows.push(vec![
                        f[0].text(),
                        ts,
                        us,
                        f.get(4).map(|x| x.text()).unwrap_or_default(),
                        trunc(&cmdline, 100),
                    ]);
                }
            }
            Ok(Report::Table(
                vec!["id", "time_utc", "ms", "client", "command"],
                rows,
            ))
        }
    }
}

// ---------------------------------------------------------------- service

#[derive(Debug, PartialEq)]
pub enum Manager {
    Custom(Vec<String>),
    Systemd(String),
    Brew,
    Direct,
}

fn ok_status(prog: &str, args: &[&str]) -> bool {
    Command::new(prog)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn detect_manager() -> Manager {
    if let Ok(c) = std::env::var("REDIS_SERVICE_CMD") {
        let w: Vec<String> = c.split_whitespace().map(String::from).collect();
        if !w.is_empty() {
            return Manager::Custom(w);
        }
    }
    for u in ["redis-server", "redis", "valkey"] {
        if ok_status("systemctl", &["cat", &format!("{u}.service")]) {
            return Manager::Systemd(u.to_string());
        }
    }
    if ok_status("brew", &["list", "--formula", "redis"]) {
        return Manager::Brew;
    }
    Manager::Direct
}

fn manager_name(m: &Manager) -> String {
    match m {
        Manager::Custom(w) => format!("custom ({})", w[0]),
        Manager::Systemd(u) => format!("systemd ({u})"),
        Manager::Brew => "brew services".into(),
        Manager::Direct => "direct".into(),
    }
}

/// The port in a redis.conf, or Redis's own default.
fn conf_port(text: &str) -> u16 {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("port "))
        .filter_map(|p| p.trim().parse().ok())
        .next_back()
        .unwrap_or(6379)
}

/// A system service manages one server on this machine, so it must not be
/// started or stopped when the command is aimed at a different one.
fn check_target(o: &Opts, m: &Manager) -> Result<(), String> {
    // Set by ish when a named connection goes through an SSH server.
    if let (Ok(via), false) = (
        std::env::var("ISH_CONNECTION_VIA"),
        matches!(m, Manager::Custom(_)),
    ) {
        return Err(format!(
            "service control only acts on the server of this machine, not the one reached through {via}"
        ));
    }
    let confs: &[&str] = match m {
        Manager::Systemd(_) => &["/etc/redis/redis.conf", "/etc/redis.conf"],
        Manager::Brew => &["/opt/homebrew/etc/redis.conf", "/usr/local/etc/redis.conf"],
        _ => return Ok(()),
    };
    let own = std::env::var("REDIS_CONFIG").ok();
    let managed = own
        .iter()
        .map(String::as_str)
        .chain(confs.iter().copied())
        .find_map(|p| std::fs::read_to_string(p).ok())
        .map(|t| conf_port(&t))
        .unwrap_or(6379);
    let local = matches!(o.host.as_str(), "127.0.0.1" | "::1" | "localhost");
    if local && o.port == managed {
        return Ok(());
    }
    Err(format!(
        "{} manages the local server on port {managed}, not {}:{}; set REDIS_SERVICE_CMD to control that one",
        manager_name(m),
        o.host,
        o.port
    ))
}

fn run_visible(prog: &str, args: &[&str]) -> Result<(), String> {
    let st = Command::new(prog)
        .args(args)
        .status()
        .map_err(|e| format!("{prog}: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!(
            "{prog} {} failed ({st}); you may need sudo",
            args.join(" ")
        ))
    }
}

fn wait_for(o: &Opts, up: bool, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let alive = Conn::open(o).and_then(|mut c| c.cmd(&["PING"])).is_ok();
        if alive == up {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn cmd_service(o: &Opts, a: &[String]) -> Result<Report, String> {
    let action = a.first().map(|s| s.as_str()).unwrap_or("status");
    if !["start", "stop", "restart", "status"].contains(&action) {
        return Err(format!(
            "unknown service action '{action}' (start, stop, restart, status)"
        ));
    }
    let m = detect_manager();
    let mname = manager_name(&m);
    let running = |o: &Opts| Conn::open(o).and_then(|mut c| c.cmd(&["PING"])).is_ok();
    if action == "status" {
        let up = running(o);
        return Ok(Report::Kv(vec![
            ("manager".into(), mname),
            ("running".into(), if up { "yes" } else { "no" }.into()),
            ("address".into(), format!("{}:{}", o.host, o.port)),
        ]));
    }
    check_target(o, &m)?;
    let direct_stop = |o: &Opts| -> Result<(), String> {
        let mut c = Conn::open(o)?;
        c.send_only(&["SHUTDOWN"])
    };
    match (&m, action) {
        (Manager::Custom(w), act) => run_visible(
            &w[0],
            &w[1..]
                .iter()
                .map(|s| s.as_str())
                .chain([act])
                .collect::<Vec<_>>(),
        )?,
        (Manager::Systemd(u), act) => run_visible("systemctl", &[act, &format!("{u}.service")])?,
        (Manager::Brew, act) => run_visible("brew", &["services", act, "redis"])?,
        (Manager::Direct, "start") => {
            if running(o) {
                return Ok(Report::Text("already running".into()));
            }
            let mut args = vec![
                "--daemonize".to_string(),
                "yes".into(),
                "--port".into(),
                o.port.to_string(),
            ];
            if let Ok(cfg) = std::env::var("REDIS_CONFIG") {
                args.insert(0, cfg);
            }
            let a2: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            run_visible("redis-server", &a2)?
        }
        (Manager::Direct, "stop") => direct_stop(o)?,
        (Manager::Direct, _) => {
            if running(o) {
                direct_stop(o)?;
                wait_for(o, false, 10);
            }
            let port = o.port.to_string();
            run_visible("redis-server", &["--daemonize", "yes", "--port", &port])?
        }
    }
    let want_up = action != "stop";
    // Custom managers are trusted for stop only when the port does not answer anymore.
    let ok = wait_for(o, want_up, 10);
    if ok {
        Ok(Report::Kv(vec![
            ("manager".into(), mname),
            ("action".into(), action.into()),
            ("running".into(), if want_up { "yes" } else { "no" }.into()),
        ]))
    } else {
        Err(format!(
            "{action}: redis is still {} on {}:{} after 10s",
            if want_up { "down" } else { "up" },
            o.host,
            o.port
        ))
    }
}

// ---------------------------------------------------------------- main

const HELP: &str = "\
redis - manage a Redis server

usage: redis [options] COMMAND [args]

commands:
  ping                         check the server answers, with latency
  status                       version, role, uptime, clients, memory, keys, hit counters
  service start|stop|restart|status
                               control the server (systemd, brew services, or direct)
  memory [stats]               memory use, peak, fragmentation, maxmemory and policy
  memory key KEY...            bytes, type and ttl of keys
  memory doctor | purge        Redis memory advice / release allocator memory
  clients [list]               connected clients
  clients count                totals, blocked, idle, maxclients
  clients kill ID|ADDR:PORT    disconnect a client
  clients kill-idle SECONDS    disconnect clients idle for that long (not this one)
  slow [N]                     the N (default 10) latest slow queries
  slow len | reset             size of / clear the slow log
  slow threshold [MICROSECONDS] show or set slowlog-log-slower-than

options (also: REDIS_HOST, REDIS_PORT, REDIS_URL,
  REDIS_USER, REDIS_DB, REDIS_PASSWORD or REDISCLI_AUTH):
  -h, --host HOST   (default 127.0.0.1)    -p, --port PORT   (default 6379)
  -u, --user USER   -a, --password PW      -n, --db N
  --url redis://[user:pass@]host[:port][/db]
  --json            machine-readable output
Service control: REDIS_SERVICE_CMD='cmd words' runs `cmd words ACTION`;
REDIS_CONFIG names the config file for a direct start.
";

const MANIFEST: &str = "description: Redis management: service control, memory, clients and slow queries\nversion: 0.8.0\ncommand: redis\n\
connection: redis host=REDIS_HOST port=REDIS_PORT user=REDIS_USER database=REDIS_DB password=REDIS_PASSWORD\n\
connection-unset: REDIS_URL REDISCLI_AUTH\n\
connection-override: -h --host -p --port --url\n";

fn default_opts() -> Result<Opts, String> {
    let mut o = Opts {
        host: "127.0.0.1".into(),
        port: 6379,
        user: None,
        password: None,
        db: 0,
        json: false,
    };
    if let Ok(u) = std::env::var("REDIS_URL") {
        apply_url(&mut o, &u)?;
    }
    if let Ok(h) = std::env::var("REDIS_HOST") {
        o.host = h;
    }
    if let Ok(p) = std::env::var("REDIS_PORT") {
        o.port = p.parse().map_err(|_| format!("bad REDIS_PORT '{p}'"))?;
    }
    if let Ok(u) = std::env::var("REDIS_USER") {
        o.user = Some(u);
    }
    if let Ok(n) = std::env::var("REDIS_DB") {
        o.db = n.parse().map_err(|_| format!("bad REDIS_DB '{n}'"))?;
    }
    if let Some(p) = std::env::var("REDIS_PASSWORD")
        .ok()
        .or_else(|| std::env::var("REDISCLI_AUTH").ok())
    {
        o.password = Some(p);
    }
    Ok(o)
}

/// Split global options out of `args`; returns the remaining words.
pub fn parse_args(o: &mut Opts, args: &[String]) -> Result<Vec<String>, String> {
    let mut rest = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
        match a.as_str() {
            "-h" | "--host" => o.host = val("--host")?,
            "-p" | "--port" => {
                let v = val("--port")?;
                o.port = v.parse().map_err(|_| format!("bad port '{v}'"))?
            }
            "-u" | "--user" => o.user = Some(val("--user")?),
            "-a" | "--password" => o.password = Some(val("--password")?),
            "-n" | "--db" => {
                let v = val("--db")?;
                o.db = v.parse().map_err(|_| format!("bad db '{v}'"))?
            }
            "--url" => apply_url(o, &val("--url")?)?,
            "--json" => o.json = true,
            _ => rest.push(a.clone()),
        }
    }
    Ok(rest)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let mut o = default_opts()?;
    let mut rest = parse_args(&mut o, args)?;
    if rest.first().map(|s| s.as_str()) == Some("redis") {
        rest.remove(0); // the shell passes the command name first
    }
    let Some(cmd) = rest.first() else {
        return Ok((HELP.into(), 0));
    };
    let a = &rest[1..];
    if matches!(cmd.as_str(), "help" | "--help") {
        return Ok((HELP.into(), 0));
    }
    let report = match cmd.as_str() {
        "service" => cmd_service(&o, a)?,
        "ping" | "status" | "memory" | "clients" | "slow" => {
            let mut c = Conn::open(&o)?;
            match cmd.as_str() {
                "ping" => cmd_ping(&mut c)?,
                "status" => cmd_status(&mut c)?,
                "memory" => cmd_memory(&mut c, a)?,
                "clients" => cmd_clients(&mut c, a)?,
                _ => cmd_slow(&mut c, a)?,
            }
        }
        x => return Err(format!("unknown command '{x}' (try: redis help)")),
    };
    Ok((render(&report, o.json), 0))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|s| s.as_str()) == Some("--ish-manifest") {
        print!("{MANIFEST}");
        return;
    }
    match run(&args) {
        Ok((out, code)) => {
            let _ = io::stdout().write_all(out.as_bytes());
            std::process::exit(code);
        }
        Err(e) => {
            eprintln!("redis: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resp_roundtrip() {
        assert_eq!(encode(&["GET", "k"]), b"*2\r\n$3\r\nGET\r\n$1\r\nk\r\n");
        let mut r = io::Cursor::new(b"*3\r\n:1\r\n$2\r\nhi\r\n$-1\r\n".to_vec());
        assert_eq!(
            read_val(&mut r).unwrap(),
            Val::Arr(vec![Val::Int(1), Val::Str("hi".into()), Val::Nil])
        );
        let mut r = io::Cursor::new(b"-ERR nope\r\n".to_vec());
        assert_eq!(read_val(&mut r).unwrap(), Val::Err("ERR nope".into()));
    }

    #[test]
    fn url_parsing() {
        let mut o = default_opts().unwrap();
        apply_url(&mut o, "redis://bob:s3@db.example:7000/2").unwrap();
        assert_eq!((o.host.as_str(), o.port, o.db), ("db.example", 7000, 2));
        assert_eq!(
            (o.user.as_deref(), o.password.as_deref()),
            (Some("bob"), Some("s3"))
        );
        assert!(apply_url(&mut o, "rediss://x").is_err());
    }

    #[test]
    fn info_and_clients() {
        let m = info_map("# Memory\r\nused_memory:10\r\nmaxmemory_policy:noeviction\r\n");
        assert_eq!(m["used_memory"], "10");
        let f = client_fields("id=3 addr=1.2.3.4:5 name= age=7 idle=0 db=0 cmd=get");
        assert_eq!(f["addr"], "1.2.3.4:5");
        assert_eq!(f["name"], "");
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_time(0), "1970-01-01 00:00:00");
        assert_eq!(fmt_time(1_700_000_000), "2023-11-14 22:13:20");
        assert_eq!(fmt_ms(12345), "12.345");
        assert_eq!(fmt_bytes(1536), "1.50K");
    }

    #[test]
    fn service_manager_only_acts_on_its_own_server() {
        assert_eq!(conf_port("# port 1\nport 7000\n"), 7000);
        assert_eq!(conf_port("bind 127.0.0.1\n"), 6379);
        let mut o = default_opts().unwrap();
        o.host = "db.example".into();
        assert!(check_target(&o, &Manager::Brew).is_err());
        assert!(check_target(&o, &Manager::Direct).is_ok());
        o.host = "127.0.0.1".into();
        o.port = 1;
        assert!(check_target(&o, &Manager::Systemd("redis".into())).is_err());
    }

    #[test]
    fn json_output() {
        let r = Report::Kv(vec![
            ("a".into(), "1".into()),
            ("b".into(), "x\"y".into()),
            ("c".into(), "007".into()),
        ]);
        assert_eq!(
            render(&r, true),
            "{\"a\":1,\"b\":\"x\\\"y\",\"c\":\"007\"}\n"
        );
    }
}
