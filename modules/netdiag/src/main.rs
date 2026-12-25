//! netdiag: network diagnostics for IntentShell (a native module).
//!
//!   netdiag dns HOST [--expect ADDR]
//!   netdiag port HOST PORT[,PORT|LO-HI]... [--timeout MS]
//!   netdiag tls HOST[:PORT] [--warn DAYS] [--timeout MS]
//!   netdiag check HOST[:PORT]
//!
//! Exit status: 0 all good, 1 a check failed or warned, 2 usage error.

mod der;
mod tls;

use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HELP: &str = "\
netdiag: DNS, port and TLS certificate diagnostics

usage:
  netdiag dns HOST [--expect ADDR]           resolve HOST; fail if ADDR is not among the answers
  netdiag port HOST PORTS [--timeout MS]     PORTS: 80  80,443  8000-8010  (open/closed/filtered)
  netdiag tls HOST[:PORT] [--warn DAYS]      certificate expiry and host name match (default port 443, warn at 30 days)
  netdiag check HOST[:PORT]                  dns + port + tls in one go

exit status: 0 ok, 1 a check failed or warned, 2 usage error";

pub fn resolve_first(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("no addresses for {host}"))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn fmt_date(t: i64) -> String {
    let (y, m, d) = der::civil_from_days(t.div_euclid(86400));
    let s = t.rem_euclid(86400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        s / 3600,
        s % 3600 / 60
    )
}

/// Split `--flag VALUE` pairs out of the arguments.
fn take_opt(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    if let Some(i) = args.iter().position(|a| a == flag) {
        if i + 1 >= args.len() {
            return Err(format!("{flag} needs a value"));
        }
        let v = args.remove(i + 1);
        args.remove(i);
        return Ok(Some(v));
    }
    Ok(None)
}

fn num<T: std::str::FromStr>(s: &str, what: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad {what}: {s}"))
}

fn timeout_opt(args: &mut Vec<String>) -> Result<Duration, String> {
    let ms: u64 = match take_opt(args, "--timeout")? {
        Some(v) => num(&v, "timeout")?,
        None => 3000,
    };
    Ok(Duration::from_millis(ms.max(1)))
}

fn split_host_port(s: &str) -> Result<(String, u16), String> {
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => Ok((h.to_string(), num(p, "port")?)),
        _ => Ok((s.trim_matches(|c| c == '[' || c == ']').to_string(), 443)),
    }
}

fn parse_ports(spec: &str) -> Result<Vec<u16>, String> {
    let mut out = vec![];
    for part in spec.split(',').filter(|p| !p.is_empty()) {
        if let Some((a, b)) = part.split_once('-') {
            let (a, b): (u16, u16) = (num(a, "port")?, num(b, "port")?);
            if a > b || b - a > 1024 {
                return Err(format!("bad port range: {part}"));
            }
            out.extend(a..=b);
        } else {
            out.push(num(part, "port")?);
        }
    }
    if out.is_empty() {
        return Err("no ports given".into());
    }
    Ok(out)
}

fn cmd_dns(mut args: Vec<String>) -> Result<i32, String> {
    let expect = take_opt(&mut args, "--expect")?;
    let [host] = &args[..] else {
        return Err("usage: netdiag dns HOST [--expect ADDR]".into());
    };
    let t = Instant::now();
    let addrs: Vec<String> = match (host.as_str(), 0).to_socket_addrs() {
        Ok(a) => {
            let mut v: Vec<String> = a.map(|s| s.ip().to_string()).collect();
            v.dedup();
            v
        }
        Err(e) => {
            println!("dns   FAIL  {host}: {e}");
            return Ok(1);
        }
    };
    let ms = t.elapsed().as_millis();
    for a in &addrs {
        println!("dns   {host} -> {a}");
    }
    println!("dns   OK    {} address(es) in {ms} ms", addrs.len());
    if let Some(e) = expect {
        if !addrs.contains(&e) {
            println!("dns   FAIL  expected {e}, got {}", addrs.join(", "));
            return Ok(1);
        }
    }
    Ok(0)
}

fn probe(host: &str, port: u16, timeout: Duration) -> (&'static str, u128) {
    let t = Instant::now();
    let addr = match resolve_first(host, port) {
        Ok(a) => a,
        Err(_) => return ("unresolved", 0),
    };
    let state = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(_) => "open",
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => "closed",
        Err(_) => "filtered",
    };
    (state, t.elapsed().as_millis())
}

fn cmd_port(mut args: Vec<String>) -> Result<i32, String> {
    let timeout = timeout_opt(&mut args)?;
    let [host, spec] = &args[..] else {
        return Err("usage: netdiag port HOST PORTS [--timeout MS]".into());
    };
    let mut bad = 0;
    for p in parse_ports(spec)? {
        let (state, ms) = probe(host, p, timeout);
        println!("port  {host}:{p:<5} {state:<10} {ms} ms");
        if state != "open" {
            bad = 1;
        }
    }
    Ok(bad)
}

/// Print the certificate report; returns 0 ok, 1 expired/expiring/mismatch.
fn report(host: &str, c: &der::Cert, warn_days: i64) -> i32 {
    let days = (c.not_after - now()).div_euclid(86400);
    println!("tls   subject  {}", c.subject_cn);
    println!("tls   issuer   {}", c.issuer_cn);
    println!(
        "tls   valid    {} .. {}",
        fmt_date(c.not_before),
        fmt_date(c.not_after)
    );
    if !c.sans.is_empty() {
        println!("tls   names    {}", c.sans.join(", "));
    }
    let mut status = 0;
    if now() < c.not_before {
        println!("tls   FAIL  certificate is not valid yet");
        status = 1;
    }
    if c.not_after < now() {
        println!("tls   FAIL  certificate expired {} day(s) ago", -days);
        status = 1;
    } else if days < warn_days {
        println!("tls   WARN  expires in {days} day(s) (threshold {warn_days})");
        status = 1;
    } else {
        println!("tls   OK    expires in {days} day(s)");
    }
    if der::host_covered(c, host) {
        println!("tls   OK    host name {host} matches");
    } else {
        println!("tls   FAIL  host name {host} is not covered by the certificate");
        status = 1;
    }
    status
}

fn cmd_tls(mut args: Vec<String>) -> Result<i32, String> {
    let timeout = timeout_opt(&mut args)?;
    let warn: i64 = match take_opt(&mut args, "--warn")? {
        Some(v) => num(&v, "days")?,
        None => 30,
    };
    let [target] = &args[..] else {
        return Err("usage: netdiag tls HOST[:PORT] [--warn DAYS]".into());
    };
    let (host, port) = split_host_port(target)?;
    match tls::fetch(&host, port, timeout) {
        Ok(c) => Ok(report(&host, &c, warn)),
        Err(e) => {
            println!("tls   FAIL  {host}:{port}: {e}");
            Ok(1)
        }
    }
}

fn cmd_check(args: Vec<String>) -> Result<i32, String> {
    let [target] = &args[..] else {
        return Err("usage: netdiag check HOST[:PORT]".into());
    };
    let (host, port) = split_host_port(target)?;
    let mut status = cmd_dns(vec![host.clone()])?;
    status |= cmd_port(vec![host.clone(), port.to_string()])?;
    status |= cmd_tls(vec![format!("{host}:{port}")])?;
    Ok(status)
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--ish-manifest") {
        println!("description: Network diagnostics: DNS, open ports, TLS certificate expiry");
        println!("version: {}", env!("CARGO_PKG_VERSION"));
        println!("command: netdiag");
        return;
    }
    // The shell runs `BIN netdiag SUBCOMMAND ...`; direct use omits the command word.
    if args.first().map(String::as_str) == Some("netdiag") {
        args.remove(0);
    }
    if args.is_empty() || matches!(args[0].as_str(), "help" | "-h" | "--help") {
        println!("{HELP}");
        return;
    }
    let sub = args.remove(0);
    let res = match sub.as_str() {
        "dns" => cmd_dns(args),
        "port" | "ports" => cmd_port(args),
        "tls" | "cert" => cmd_tls(args),
        "check" => cmd_check(args),
        _ => Err(format!("unknown subcommand '{sub}' (try: netdiag help)")),
    };
    match res {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("netdiag: {e}");
            std::process::exit(2);
        }
    }
}
