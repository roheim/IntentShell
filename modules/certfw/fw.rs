//! `fw`: listening ports, the firewall's state, and opening or closing a port
//! with ufw or firewalld.

use crate::common::*;
use std::collections::BTreeMap;

const HELP: &str = "\
fw - open ports and the firewall

  fw ports [--all] [--json]           ports programs listen on that other machines may
                                      reach (--all: also those only for this machine)
  fw status                           which firewall is used, whether it is on, its rules
  fw check [--json]                   no firewall, or a database open to the network;
                                      exit 1 if there is a problem
  fw open PORT[/udp] [--from ADDRESS] [-y] [-n]
                                      let connections in, from anywhere or one network
  fw close PORT[/udp] [--from ADDRESS] [-y] [-n]
                                      remove that rule again

open and close work with ufw and firewalld, show the commands and ask first
(-n only shows them). They never turn a firewall on or off, and closing the
port of your own SSH connection is refused without --force.
";

pub fn dispatch(args: &[String]) -> Outcome {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    if matches!(sub, "help" | "-h" | "--help") {
        print!("{HELP}");
        return Ok(0);
    }
    let rest = Args::new(&args[1..]);
    match sub {
        "ports" => cmd_ports(rest),
        "status" => cmd_status(rest),
        "check" => cmd_check(rest),
        "open" => cmd_change(rest, true),
        "close" => cmd_change(rest, false),
        other => Err(format!("unknown command '{other}' (try: fw help)")),
    }
}

pub fn info() -> i32 {
    if let Ok(l) = listening() {
        println!("listening={}", l.len());
        println!("reachable={}", l.iter().filter(|p| p.reachable()).count());
    }
    let f = Firewall::detect();
    println!("firewall={}", f.name());
    0
}

// ------------------------------------------------------------------ ports --

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Port {
    number: u16,
    proto: &'static str,
    address: String,
    program: String,
}

impl Port {
    /// Bound to more than the loopback interface.
    fn reachable(&self) -> bool {
        let a = self.address.split('%').next().unwrap_or_default();
        let a = a.strip_prefix("::ffff:").unwrap_or(a);
        !(a.starts_with("127.") || a == "::1" || a == "localhost")
    }

    fn anywhere(&self) -> bool {
        matches!(self.address.as_str(), "*" | "0.0.0.0" | "::")
    }
}

/// `ADDRESS:PORT`, with IPv6 addresses in brackets.
fn split_address(s: &str) -> Option<(String, u16)> {
    let (a, p) = s.rsplit_once(':')?;
    Some((a.trim_start_matches('[').replace(']', ""), p.parse().ok()?))
}

/// Lines of `ss -Htulnp`: netid state recvq sendq local peer [process]
fn parse_ss(text: &str) -> Vec<Port> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (address, number) = split_address(f.get(4)?)?;
            Some(Port {
                number,
                proto: match *f.first()? {
                    "tcp" => "tcp",
                    "udp" => "udp",
                    _ => return None,
                },
                address,
                // users:(("nginx",pid=12,fd=6),...)
                program: l
                    .split_once("((\"")
                    .and_then(|(_, r)| r.split_once('"'))
                    .map(|(n, _)| n.to_string())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// `lsof -nP -F pcPnT` prints one field per line, its first letter the kind.
fn parse_lsof(text: &str) -> Vec<Port> {
    let mut v = vec![];
    let (mut program, mut proto) = (String::new(), "tcp");
    for l in text.lines().filter(|l| l.is_char_boundary(1)) {
        let (k, val) = l.split_at(1);
        match k {
            "c" => program = val.to_string(),
            "P" => proto = if val == "UDP" { "udp" } else { "tcp" },
            // A name with an arrow is a connection, not a listener.
            "n" if !val.contains("->") => {
                if let Some((address, number)) = split_address(val) {
                    v.push(Port {
                        number,
                        proto,
                        address,
                        program: program.clone(),
                    });
                }
            }
            _ => {}
        }
    }
    v
}

fn listening() -> Result<Vec<Port>, String> {
    let mut v = if have("ss") {
        parse_ss(&capture(&["ss", "-Htulnp"])?)
    } else if have("lsof") {
        // lsof exits 1 when it finds nothing.
        let mut t = output(&["lsof", "-nP", "-iTCP", "-sTCP:LISTEN", "-FpcPn"])?.out;
        t.push_str(&output(&["lsof", "-nP", "-iUDP", "-FpcPn"])?.out);
        parse_lsof(&t)
    } else {
        return Err("this needs ss (iproute2) or lsof".into());
    };
    v.sort();
    v.dedup();
    Ok(v)
}

/// One row per port and program: listening on IPv4 and IPv6 is one thing.
fn grouped(ports: &[Port]) -> Vec<Port> {
    let mut m: BTreeMap<(u16, &str, bool, &str), Vec<&str>> = BTreeMap::new();
    for p in ports {
        m.entry((p.number, p.proto, p.reachable(), &p.program))
            .or_default()
            .push(&p.address);
    }
    m.into_iter()
        .map(|((number, proto, _, program), addrs)| Port {
            number,
            proto: if proto == "udp" { "udp" } else { "tcp" },
            address: addrs.join(", "),
            program: program.to_string(),
        })
        .collect()
}

fn cmd_ports(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let all = a.flag(&["--all", "-a"]);
    a.rest()?;
    let ports = listening()?;
    let reach: Vec<Port> = ports.iter().filter(|p| p.reachable()).cloned().collect();
    let hidden = ports.len() - reach.len();
    let shown = grouped(if all { &ports } else { &reach });
    let rows: Vec<Vec<String>> = shown
        .iter()
        .map(|p| {
            let first = p.address.split(", ").next().unwrap_or_default();
            let one = Port {
                address: first.to_string(),
                ..p.clone()
            };
            vec![
                format!("{}/{}", p.number, p.proto),
                p.program.clone(),
                if one.reachable() {
                    "network".into()
                } else {
                    "this machine".into()
                },
                p.address.clone(),
            ]
        })
        .collect();
    show(&["port", "program", "reach", "address"], &rows, json);
    if !json && !all && hidden > 0 {
        println!("\nplus {hidden} for this machine only (--all)");
    }
    if ports.iter().any(|p| p.program.is_empty()) && !is_root() {
        eprintln!("fw: programs of other users have no name here (try with sudo)");
    }
    Ok(0)
}

// --------------------------------------------------------------- firewall --

#[derive(Clone, Copy, Debug, PartialEq)]
enum Firewall {
    Ufw,
    Firewalld,
    /// Rules made directly, or by another tool.
    Nft,
    Iptables,
    /// macOS's application firewall.
    MacOs,
    None,
}

#[derive(Debug, PartialEq)]
enum State {
    On,
    Off,
    /// Only root may ask.
    Unknown,
}

const MAC_FW: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";

impl Firewall {
    fn detect() -> Firewall {
        use Firewall::*;
        if cfg!(target_os = "macos") && std::path::Path::new(MAC_FW).exists() && !have("ufw") {
            return MacOs;
        }
        let firewalld = have("firewall-cmd");
        // With both installed, the one that is running counts.
        if have("ufw") && !(firewalld && Firewalld.state() == State::On) {
            return Ufw;
        }
        if firewalld {
            Firewalld
        } else if have("nft") {
            Nft
        } else if have("iptables") {
            Iptables
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Firewall::Ufw => "ufw",
            Firewall::Firewalld => "firewalld",
            Firewall::Nft => "nftables",
            Firewall::Iptables => "iptables",
            Firewall::MacOs => "macos",
            Firewall::None => "none",
        }
    }

    fn state(self) -> State {
        let run = |argv: &[&str]| output(argv).ok();
        let yes = |b: bool| if b { State::On } else { State::Off };
        match self {
            Firewall::Ufw => match run(&["ufw", "status"]) {
                Some(c) if c.code == 0 => yes(c.out.contains("Status: active")),
                // Without root ufw will not answer, but its settings file may.
                _ => match std::fs::read_to_string("/etc/ufw/ufw.conf") {
                    Ok(t) => yes(t.lines().any(|l| l.trim() == "ENABLED=yes")),
                    Err(_) => State::Unknown,
                },
            },
            Firewall::Firewalld => match run(&["firewall-cmd", "--state"]) {
                Some(c) => yes(c.code == 0),
                None => State::Unknown,
            },
            Firewall::Nft => match run(&["nft", "list", "ruleset"]) {
                Some(c) if c.code == 0 => yes(nft_filters(&c.out)),
                _ => State::Unknown,
            },
            Firewall::Iptables => match run(&["iptables", "-S", "INPUT"]) {
                Some(c) if c.code == 0 => {
                    yes(c.out.contains("-P INPUT DROP") || c.out.contains("-j "))
                }
                _ => State::Unknown,
            },
            Firewall::MacOs => match run(&[MAC_FW, "--getglobalstate"]) {
                Some(c) if c.code == 0 => yes(!c.out.contains("State = 0")),
                _ => State::Unknown,
            },
            Firewall::None => State::Off,
        }
    }
}

/// Does a ruleset filter what comes in? NAT tables of container tools do not.
fn nft_filters(rules: &str) -> bool {
    let mut lines = rules.lines().map(str::trim);
    while let Some(l) = lines.next() {
        if !(l.starts_with("type filter") && l.contains("hook input")) {
            continue;
        }
        if l.contains("policy drop") {
            return true;
        }
        // The rest of this chain, up to its closing brace.
        for r in lines.by_ref().take_while(|r| *r != "}") {
            if ["drop", "reject", "jump", "goto"]
                .iter()
                .any(|w| r.split_whitespace().any(|x| x == *w))
            {
                return true;
            }
        }
    }
    false
}

fn cmd_status(a: Args) -> Outcome {
    a.rest()?;
    let f = Firewall::detect();
    if f == Firewall::None {
        println!("firewall: none installed");
        return Ok(1);
    }
    let s = f.state();
    println!(
        "firewall: {} ({})",
        f.name(),
        match s {
            State::On => "on",
            State::Off => "off",
            State::Unknown => "only root can see whether it is on",
        }
    );
    let argv: &[&str] = match f {
        Firewall::Ufw => &["ufw", "status", "verbose"],
        Firewall::Firewalld => &["firewall-cmd", "--list-all"],
        Firewall::Nft => &["nft", "list", "ruleset"],
        Firewall::Iptables => &["iptables", "-S"],
        _ => return Ok(i32::from(s == State::Off)),
    };
    if s == State::Off {
        return Ok(1);
    }
    let c = output(argv)?;
    if c.code == 0 {
        print!("{}", c.out);
        Ok(0)
    } else {
        // Reading rules needs root; say how instead of asking for a password.
        println!("its rules: {}", shown(&elevated(argv)));
        Ok(i32::from(s == State::Unknown))
    }
}

/// Services that should hardly ever face a network without protection.
fn private_service(port: u16) -> Option<&'static str> {
    Some(match port {
        2375 => "Docker without TLS",
        3306 => "MySQL",
        5432 => "PostgreSQL",
        5984 => "CouchDB",
        6379 => "Redis",
        9200 => "Elasticsearch",
        11211 => "memcached",
        27017 => "MongoDB",
        23 => "telnet",
        _ => return None,
    })
}

fn cmd_check(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    a.rest()?;
    let ports = listening()?;
    let f = Firewall::detect();
    let state = f.state();
    let open: Vec<Port> = grouped(
        &ports
            .iter()
            .filter(|p| p.reachable())
            .cloned()
            .collect::<Vec<_>>(),
    );
    let mut rows: Vec<Vec<String>> = vec![];
    if state == State::Off && !open.is_empty() {
        let list: Vec<String> = open
            .iter()
            .map(|p| format!("{}/{}", p.number, p.proto))
            .collect();
        rows.push(vec![
            "firewall".into(),
            format!(
                "{}, and the network can reach {}",
                if f == Firewall::None {
                    "none is installed".to_string()
                } else {
                    format!("{} is off", f.name())
                },
                list.join(" ")
            ),
        ]);
    }
    for p in &open {
        let on_all = ports
            .iter()
            .any(|x| (x.number, x.proto) == (p.number, p.proto) && x.anywhere());
        if let (true, "tcp", Some(what)) = (on_all, p.proto, private_service(p.number)) {
            rows.push(vec![
                format!("{}/{}", p.number, p.proto),
                format!("{what} listens on every network interface"),
            ]);
        }
    }
    if rows.is_empty() && !json {
        println!("no problems found ({} reachable ports)", open.len());
    } else {
        show(&["where", "problem"], &rows, json);
    }
    if state == State::Unknown {
        eprintln!(
            "fw: only root can see whether {} is on (try with sudo)",
            f.name()
        );
    }
    Ok(i32::from(!rows.is_empty()))
}

// --------------------------------------------------------------- changing --

/// `443`, `443/tcp` or `53/udp`.
fn parse_port(s: &str) -> Result<(u16, &'static str), String> {
    let (n, proto) = match s.split_once('/') {
        None => (s, "tcp"),
        Some((n, "tcp")) => (n, "tcp"),
        Some((n, "udp")) => (n, "udp"),
        Some(_) => return Err(format!("'{s}': use PORT, PORT/tcp or PORT/udp")),
    };
    match n.parse::<u16>() {
        Ok(p) if p > 0 => Ok((p, proto)),
        _ => Err(format!("'{n}' is not a port (1 to 65535)")),
    }
}

/// An IP address, optionally with `/BITS`.
fn valid_source(s: &str) -> bool {
    let (ip, bits) = match s.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let Ok(ip) = ip.parse::<std::net::IpAddr>() else {
        return false;
    };
    let max = if ip.is_ipv4() { 32 } else { 128 };
    bits.map_or(true, |b| b.parse::<u32>().is_ok_and(|b| b <= max))
}

/// The commands that add (`open`) or remove an allow rule.
fn rule_commands(
    f: Firewall,
    open: bool,
    port: u16,
    proto: &str,
    from: Option<&str>,
) -> Result<Vec<Vec<String>>, String> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let one = format!("{port}/{proto}");
    let number = port.to_string();
    match f {
        Firewall::Ufw => {
            let mut c = vec!["ufw"];
            if !open {
                c.push("delete");
            }
            c.push("allow");
            match from {
                Some(src) => c.extend(["from", src, "to", "any", "port", &number, "proto", proto]),
                None => c.push(&one),
            }
            Ok(vec![v(&c)])
        }
        Firewall::Firewalld => {
            let verb = if open { "add" } else { "remove" };
            let rule = match from {
                None => format!("--{verb}-port={one}"),
                Some(src) => {
                    let family = if src.contains(':') { "ipv6" } else { "ipv4" };
                    format!("--{verb}-rich-rule=rule family=\"{family}\" source address=\"{src}\" port port=\"{port}\" protocol=\"{proto}\" accept")
                }
            };
            // The first changes the running firewall, the second what a restart loads.
            Ok(vec![
                v(&["firewall-cmd", &rule]),
                v(&["firewall-cmd", "--permanent", &rule]),
            ])
        }
        other => Err(format!(
            "open and close work with ufw and firewalld, and this machine uses {}",
            other.name()
        )),
    }
}

/// The port of the SSH connection this shell runs in.
fn own_ssh_port() -> Option<u16> {
    // "client-ip client-port server-ip server-port"
    env_var("SSH_CONNECTION")?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()
}

fn cmd_change(mut a: Args, open: bool) -> Outcome {
    let verb = if open { "open" } else { "close" };
    let yes = a.flag(&["-y", "--yes"]);
    let dry = a.flag(&["-n", "--dry-run"]);
    let force = a.flag(&["--force"]);
    let from = a.value(&["--from"])?;
    let spec = a
        .at_most_one("PORT")?
        .ok_or_else(|| format!("usage: fw {verb} PORT[/udp] [--from ADDRESS] [-y] [-n]"))?;
    let (port, proto) = parse_port(&spec)?;
    if let Some(s) = from.as_deref().filter(|s| !valid_source(s)) {
        return Err(format!(
            "'{s}' is not an address or network like 10.0.0.0/8"
        ));
    }
    if !open && proto == "tcp" && own_ssh_port() == Some(port) && !force {
        return Err(format!(
            "port {port} carries your SSH connection, and closing it could lock you out (--force to do it anyway)"
        ));
    }
    let f = Firewall::detect();
    let commands = rule_commands(f, open, port, proto, from.as_deref())?;
    for c in &commands {
        let c: Vec<&str> = c.iter().map(String::as_str).collect();
        println!("command: {}", shown(&elevated(&c)));
    }
    if open && from.is_none() {
        if let Some(what) = private_service(port) {
            println!("warning: {port} is usually {what}; consider --from ADDRESS");
        }
    }
    if f.state() == State::Off {
        println!(
            "note: {} is off, so this has no effect until it is on",
            f.name()
        );
    }
    if dry {
        return Ok(0);
    }
    confirm("Go ahead?", yes)?;
    for c in &commands {
        let c: Vec<&str> = c.iter().map(String::as_str).collect();
        let code = inherit(&elevated(&c))?;
        if code != 0 {
            return Ok(code);
        }
    }
    let event = if open { "fw:opened" } else { "fw:closed" };
    fire(
        event,
        &[format!("{port}/{proto}"), from.unwrap_or_default()],
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ss_output() {
        let t = "udp UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:* users:((\"systemd-resolve\",pid=1,fd=2))\n\
                 tcp LISTEN 0 511 0.0.0.0:80 0.0.0.0:* users:((\"nginx\",pid=9,fd=6),(\"nginx\",pid=8,fd=6))\n\
                 tcp LISTEN 0 511 [::]:80 [::]:* users:((\"nginx\",pid=9,fd=7))\n\
                 tcp LISTEN 0 9 [::1]:631 [::]:*\n\
                 tcp LISTEN 0 9 *:22 *:*\n";
        let p = parse_ss(t);
        assert_eq!(p.len(), 5);
        assert!(!p[0].reachable() && p[1].reachable() && !p[3].reachable());
        assert_eq!((p[1].program.as_str(), p[1].number), ("nginx", 80));
        assert!(p[4].anywhere());
        let g = grouped(&p);
        let web = g.iter().find(|x| x.number == 80).unwrap();
        assert_eq!(web.address, "0.0.0.0, ::");
    }

    #[test]
    fn lsof_output() {
        let t = "p12\ncnode\nf23\nPTCP\nn*:3000\nf24\nPTCP\nn127.0.0.1:9229\np13\ncx\nf3\nPUDP\nn*:*\nf4\nPUDP\nn[::1]:5->[::1]:6\n";
        let p = parse_lsof(t);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].program.as_str(), p[0].number), ("node", 3000));
        assert!(p[0].reachable() && !p[1].reachable());
    }

    #[test]
    fn nftables_rules() {
        assert!(!nft_filters(""));
        assert!(!nft_filters("table ip nat {\n chain P {\n type nat hook prerouting priority 0; policy accept;\n jump DOCKER\n }\n}"));
        assert!(!nft_filters("table inet f {\n chain input {\n type filter hook input priority 0; policy accept;\n }\n chain forward {\n type filter hook forward priority 0; policy drop;\n }\n}"));
        assert!(nft_filters(
            "chain input {\n type filter hook input priority 0; policy drop;\n }"
        ));
        assert!(nft_filters("chain input {\n type filter hook input priority 0; policy accept;\n tcp dport 23 drop\n }"));
    }

    #[test]
    fn ports_and_sources() {
        assert_eq!(parse_port("443"), Ok((443, "tcp")));
        assert_eq!(parse_port("53/udp"), Ok((53, "udp")));
        for bad in ["0", "70000", "x", "80/sctp", ""] {
            assert!(parse_port(bad).is_err(), "{bad}");
        }
        assert!(valid_source("10.0.0.0/8") && valid_source("fe80::1"));
        assert!(!valid_source("10.0.0.0/33") && !valid_source("any; rm") && !valid_source("host"));
    }

    #[test]
    fn rules() {
        let c = |f, open, from| rule_commands(f, open, 443, "tcp", from).unwrap();
        assert_eq!(c(Firewall::Ufw, true, None), [["ufw", "allow", "443/tcp"]]);
        assert_eq!(
            c(Firewall::Ufw, false, Some("10.0.0.0/8"))[0].join(" "),
            "ufw delete allow from 10.0.0.0/8 to any port 443 proto tcp"
        );
        let f = c(Firewall::Firewalld, true, None);
        assert_eq!(f[1], ["firewall-cmd", "--permanent", "--add-port=443/tcp"]);
        assert!(rule_commands(Firewall::Nft, true, 1, "tcp", None).is_err());
    }
}
