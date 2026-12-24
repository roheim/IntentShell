//! `ish-module-ssh`: a native (binary) IntentShell module that manages SSH
//! hosts (`~/.ssh/config`), keys (`~/.ssh/*.pub`) and tunnels (background
//! `ssh -L/-R/-D` processes with a control socket). It adds the command `sshx`
//! and wraps the ordinary `ssh`, `ssh-keygen` and `ssh-copy-id` programs.
//!
//! Environment: `SSHX_DIR` (default `~/.ssh`), `SSHX_SSH`, `SSHX_KEYGEN`,
//! `SSHX_COPY_ID` (program overrides), `INTENTSHELL_HOME` (tunnel store).

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const VERSION: &str = "0.8.0";

const HELP: &str = "sshx - manage SSH hosts, keys and tunnels

hosts
  sshx hosts [--json]                     list Host entries of ~/.ssh/config
  sshx host add NAME HOSTNAME [--user U] [--port P] [--key FILE] [--jump H]
  sshx host show NAME
  sshx host rm NAME
  sshx connect NAME [COMMAND...]          open a session (runs ssh NAME)
keys
  sshx keys [--json]                      list public keys with fingerprints
  sshx key new NAME [--type ed25519|rsa|ecdsa] [--comment C] [--no-passphrase]
  sshx key rm NAME --yes                  delete NAME and NAME.pub
  sshx key copy NAME HOST                 install the key on HOST (ssh-copy-id)
  sshx known rm HOST                      forget HOST in known_hosts
tunnels
  sshx tunnel add NAME -L|-R|-D SPEC HOST   save a tunnel definition
  sshx tunnel list [--json]               definitions and whether they are up
  sshx tunnel up|down|rm NAME
";

type Res<T> = Result<T, String>;

fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").unwrap_or_default())
}
fn ssh_dir() -> PathBuf {
    env::var_os("SSHX_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".ssh"))
}
fn ish_home() -> PathBuf {
    env::var_os("INTENTSHELL_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".intentshell"))
}
fn prog(var: &str, default: &str) -> String {
    env::var(var)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}
fn config_path() -> PathBuf {
    ssh_dir().join("config")
}

fn valid_name(n: &str) -> Res<()> {
    if !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
        && !n.starts_with('-')
        && !n.starts_with('.')
    {
        Ok(())
    } else {
        Err(format!(
            "invalid name '{n}' (use letters, digits, '_', '-', '.')"
        ))
    }
}

// ---------------------------------------------------------------- config

#[derive(Debug, Clone)]
struct Block {
    patterns: Vec<String>,
    opts: Vec<(String, String)>,
    start: usize,
    end: usize, // exclusive line index
}

fn split_opt(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let (k, v) = match t.find(|c: char| c.is_whitespace() || c == '=') {
        Some(i) => (
            &t[..i],
            t[i..].trim_start_matches(|c: char| c.is_whitespace() || c == '='),
        ),
        None => (t, ""),
    };
    Some((k.to_string(), v.trim().trim_matches('"').to_string()))
}

fn parse_config(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        match split_opt(line) {
            Some((k, v)) if k.eq_ignore_ascii_case("host") => {
                if let Some(b) = out.last_mut() {
                    b.end = i;
                }
                out.push(Block {
                    patterns: v.split_whitespace().map(String::from).collect(),
                    opts: vec![],
                    start: i,
                    end: i + 1,
                });
            }
            Some((k, _)) if k.eq_ignore_ascii_case("match") => {
                if let Some(b) = out.last_mut() {
                    b.end = i;
                }
                // Match blocks are kept out of the list; park an unnamed block so edits skip them.
                out.push(Block {
                    patterns: vec![],
                    opts: vec![],
                    start: i,
                    end: i + 1,
                });
            }
            Some((k, v)) => {
                if let Some(b) = out.last_mut() {
                    b.opts.push((k, v));
                    b.end = i + 1;
                }
            }
            None => {
                if let Some(b) = out.last_mut() {
                    if line.trim().starts_with('#') {
                        b.end = i + 1;
                    }
                }
            }
        }
    }
    if let Some(b) = out.last_mut() {
        b.end = b.end.max(b.start + 1);
    }
    out.retain(|b| !b.patterns.is_empty());
    out
}

fn read_config() -> Res<String> {
    match fs::read_to_string(config_path()) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}", config_path().display())),
    }
}

fn write_config(text: &str) -> Res<()> {
    let p = config_path();
    fs::create_dir_all(ssh_dir()).map_err(|e| e.to_string())?;
    if p.exists() {
        let _ = fs::copy(&p, ssh_dir().join("config.ishbak"));
    }
    fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
    set_mode(&p, 0o600);
    Ok(())
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
}
#[cfg(not(unix))]
fn set_mode(_p: &Path, _mode: u32) {}

fn opt<'a>(b: &'a Block, key: &str) -> &'a str {
    b.opts
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

fn is_wild(p: &str) -> bool {
    p.contains('*') || p.contains('?') || p.starts_with('!')
}

// ---------------------------------------------------------------- output

fn print_table(head: &[&str], rows: &[Vec<String>]) {
    let mut w: Vec<usize> = head.iter().map(|h| h.len()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let s: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{c:<w$}", w = w[i]))
            .collect();
        println!("{}", s.join("  ").trim_end());
    };
    line(head.to_vec());
    for r in rows {
        line(r.iter().map(String::as_str).collect());
    }
}

fn emit(json: bool, head: &[&str], rows: Vec<Vec<String>>) {
    if json {
        let arr: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| {
                let m: serde_json::Map<String, serde_json::Value> = head
                    .iter()
                    .zip(r)
                    .map(|(h, c)| (h.to_lowercase(), serde_json::Value::String(c.clone())))
                    .collect();
                serde_json::Value::Object(m)
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&arr).unwrap());
    } else if rows.is_empty() {
        println!("(none)");
    } else {
        print_table(head, &rows);
    }
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let n = args.len();
    args.retain(|a| a != flag);
    args.len() != n
}

fn take_val(args: &mut Vec<String>, flag: &str) -> Res<Option<String>> {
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

fn run_status(cmd: &mut Command) -> Res<i32> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    cmd.status()
        .map(|s| s.code().unwrap_or(1))
        .map_err(|e| format!("cannot run {name}: {e}"))
}

fn expect_args(args: &[String], n: usize, usage: &str) -> Res<()> {
    if args.len() == n {
        Ok(())
    } else {
        Err(format!("usage: sshx {usage}"))
    }
}

// ---------------------------------------------------------------- hosts

fn cmd_hosts(mut args: Vec<String>) -> Res<i32> {
    let json = take_flag(&mut args, "--json");
    let cfg = read_config()?;
    let rows = parse_config(&cfg)
        .iter()
        .flat_map(|b| {
            b.patterns.iter().filter(|p| !is_wild(p)).map(move |p| {
                let h = opt(b, "HostName");
                vec![
                    p.clone(),
                    if h.is_empty() {
                        p.clone()
                    } else {
                        h.to_string()
                    },
                    opt(b, "User").into(),
                    opt(b, "Port").into(),
                    opt(b, "IdentityFile").into(),
                    opt(b, "ProxyJump").into(),
                ]
            })
        })
        .collect();
    emit(
        json,
        &["Name", "HostName", "User", "Port", "Key", "Jump"],
        rows,
    );
    Ok(0)
}

fn find_block(cfg: &str, name: &str) -> Option<Block> {
    parse_config(cfg)
        .into_iter()
        .find(|b| b.patterns.iter().any(|p| p == name))
}

fn cmd_host(mut args: Vec<String>) -> Res<i32> {
    if args.is_empty() {
        return Err("usage: sshx host add|show|rm ...".into());
    }
    let sub = args.remove(0);
    match sub.as_str() {
        "add" => {
            let user = take_val(&mut args, "--user")?;
            let port = take_val(&mut args, "--port")?;
            let key = take_val(&mut args, "--key")?;
            let jump = take_val(&mut args, "--jump")?;
            expect_args(
                &args,
                2,
                "host add NAME HOSTNAME [--user U] [--port P] [--key FILE] [--jump H]",
            )?;
            valid_name(&args[0])?;
            if args[1].chars().any(char::is_whitespace) {
                return Err("HOSTNAME must not contain spaces".into());
            }
            if let Some(p) = &port {
                p.parse::<u16>()
                    .map_err(|_| format!("invalid port '{p}'"))?;
            }
            let mut cfg = read_config()?;
            if find_block(&cfg, &args[0]).is_some() {
                return Err(format!(
                    "host '{}' already exists (remove it first)",
                    args[0]
                ));
            }
            if !cfg.is_empty() && !cfg.ends_with('\n') {
                cfg.push('\n');
            }
            if !cfg.is_empty() {
                cfg.push('\n');
            }
            cfg.push_str(&format!("Host {}\n    HostName {}\n", args[0], args[1]));
            for (k, v) in [
                ("User", user),
                ("Port", port),
                ("IdentityFile", key),
                ("ProxyJump", jump),
            ] {
                if let Some(v) = v {
                    cfg.push_str(&format!("    {k} {v}\n"));
                }
            }
            write_config(&cfg)?;
            println!("added host {}", args[0]);
            Ok(0)
        }
        "show" => {
            expect_args(&args, 1, "host show NAME")?;
            let cfg = read_config()?;
            let b =
                find_block(&cfg, &args[0]).ok_or_else(|| format!("no such host: {}", args[0]))?;
            println!("Host {}", b.patterns.join(" "));
            for (k, v) in &b.opts {
                println!("    {k} {v}");
            }
            Ok(0)
        }
        "rm" => {
            expect_args(&args, 1, "host rm NAME")?;
            let cfg = read_config()?;
            let b =
                find_block(&cfg, &args[0]).ok_or_else(|| format!("no such host: {}", args[0]))?;
            if b.patterns.len() != 1 {
                return Err(format!(
                    "'{}' shares a Host line with other patterns; edit {} by hand",
                    args[0],
                    config_path().display()
                ));
            }
            let lines: Vec<&str> = cfg.lines().collect();
            let mut out: Vec<&str> = lines[..b.start].to_vec();
            out.extend_from_slice(&lines[b.end.min(lines.len())..]);
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            let mut text = out.join("\n");
            if !text.is_empty() {
                text.push('\n');
            }
            write_config(&text)?;
            println!("removed host {} (backup: config.ishbak)", args[0]);
            Ok(0)
        }
        _ => Err(format!("unknown host command '{sub}'")),
    }
}

/// What `ssh` is given for a host name: options, then the destination.
struct Target {
    host: String,
    user: Option<String>,
    port: Option<String>,
    key: Option<String>,
    jump: Option<String>,
}

/// Look NAME up in the connection files. The user's own connection wins over
/// `~/.ssh/config`, which wins over a system-wide connection.
fn target(name: &str) -> Res<Option<Target>> {
    let all = intentshell::connections::load_standard(&ish_home())?;
    let Some(c) = all.find("ssh", name) else {
        return Ok(None);
    };
    if !c.user_defined && find_block(&read_config()?, name).is_some() {
        return Ok(None);
    }
    let get = |k: &str| c.get(k).map(String::from);
    Ok(Some(Target {
        host: get("host").ok_or_else(|| format!("ssh.{name} has no host"))?,
        user: get("user"),
        port: get("port"),
        key: c.get("key").map(|k| {
            intentshell::connections::expand_home(k)
                .display()
                .to_string()
        }),
        jump: get("jump"),
    }))
}

/// Add `-F` (if there is a config file), the target's options and the host.
/// Returns the destination to put last on the command line.
fn ssh_args(c: &mut Command, name: &str) -> Res<String> {
    if config_path().exists() {
        c.arg("-F").arg(config_path());
    }
    let Some(t) = target(name)? else {
        return Ok(name.to_string());
    };
    for (flag, value) in [
        ("-l", t.user),
        ("-p", t.port),
        ("-i", t.key),
        ("-J", t.jump),
    ] {
        if let Some(v) = value {
            c.arg(flag).arg(v);
        }
    }
    Ok(t.host)
}

fn cmd_connect(mut args: Vec<String>) -> Res<i32> {
    if args.is_empty() {
        return Err("usage: sshx connect NAME [COMMAND...]".into());
    }
    let name = args.remove(0);
    let mut c = Command::new(prog("SSHX_SSH", "ssh"));
    let host = ssh_args(&mut c, &name)?;
    c.arg(host).args(&args);
    run_status(&mut c)
}

// ---------------------------------------------------------------- keys

struct KeyInfo {
    name: String,
    kind: String,
    bits: String,
    fingerprint: String,
    comment: String,
}

fn key_info(pubfile: &Path) -> KeyInfo {
    let name = pubfile
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut k = KeyInfo {
        name,
        kind: "?".into(),
        bits: "?".into(),
        fingerprint: "?".into(),
        comment: String::new(),
    };
    let out = Command::new(prog("SSHX_KEYGEN", "ssh-keygen"))
        .arg("-lf")
        .arg(pubfile)
        .output();
    if let Ok(o) = out {
        if o.status.success() {
            // "256 SHA256:abc comment text (ED25519)"
            let s = String::from_utf8_lossy(&o.stdout);
            let line = s.lines().next().unwrap_or("");
            let mut it = line.split_whitespace();
            k.bits = it.next().unwrap_or("?").into();
            k.fingerprint = it.next().unwrap_or("?").into();
            let rest: Vec<&str> = it.collect();
            if let Some((last, mid)) = rest.split_last() {
                if last.starts_with('(') && last.ends_with(')') {
                    k.kind = last.trim_matches(|c| c == '(' || c == ')').to_lowercase();
                    k.comment = mid.join(" ");
                } else {
                    k.comment = rest.join(" ");
                }
            }
            return k;
        }
    }
    // Fallback: read the type and comment straight from the .pub file.
    if let Ok(t) = fs::read_to_string(pubfile) {
        let f: Vec<&str> = t.split_whitespace().collect();
        if let Some(t) = f.first() {
            k.kind = t.trim_start_matches("ssh-").to_string();
        }
        if f.len() > 2 {
            k.comment = f[2..].join(" ");
        }
    }
    k
}

fn cmd_keys(mut args: Vec<String>) -> Res<i32> {
    let json = take_flag(&mut args, "--json");
    let mut pubs: Vec<PathBuf> = match fs::read_dir(ssh_dir()) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "pub"))
            .collect(),
        Err(_) => vec![],
    };
    pubs.sort();
    let rows = pubs
        .iter()
        .map(|p| {
            let k = key_info(p);
            let private = if p.with_extension("").exists() {
                "yes"
            } else {
                "no"
            };
            vec![
                k.name,
                k.kind,
                k.bits,
                k.fingerprint,
                private.into(),
                k.comment,
            ]
        })
        .collect();
    emit(
        json,
        &["Name", "Type", "Bits", "Fingerprint", "Private", "Comment"],
        rows,
    );
    Ok(0)
}

fn cmd_key(mut args: Vec<String>) -> Res<i32> {
    if args.is_empty() {
        return Err("usage: sshx key new|rm|copy ...".into());
    }
    let sub = args.remove(0);
    match sub.as_str() {
        "new" => {
            let kind = take_val(&mut args, "--type")?.unwrap_or_else(|| "ed25519".into());
            let comment = take_val(&mut args, "--comment")?;
            let nopass = take_flag(&mut args, "--no-passphrase");
            expect_args(
                &args,
                1,
                "key new NAME [--type T] [--comment C] [--no-passphrase]",
            )?;
            valid_name(&args[0])?;
            if !["ed25519", "rsa", "ecdsa"].contains(&kind.as_str()) {
                return Err(format!(
                    "unsupported key type '{kind}' (ed25519, rsa, ecdsa)"
                ));
            }
            let path = ssh_dir().join(&args[0]);
            if path.exists() || path.with_extension("pub").exists() {
                return Err(format!("{} already exists", path.display()));
            }
            fs::create_dir_all(ssh_dir()).map_err(|e| e.to_string())?;
            set_mode(&ssh_dir(), 0o700);
            let comment = comment.unwrap_or_else(|| format!("{}@ish", args[0]));
            let mut c = Command::new(prog("SSHX_KEYGEN", "ssh-keygen"));
            c.args(["-t", &kind, "-f"])
                .arg(&path)
                .args(["-C", &comment]);
            if kind == "rsa" {
                c.args(["-b", "4096"]);
            }
            if nopass {
                c.args(["-N", ""]);
            }
            run_status(&mut c)
        }
        "rm" => {
            let yes = take_flag(&mut args, "--yes");
            expect_args(&args, 1, "key rm NAME --yes")?;
            valid_name(&args[0])?;
            let p = ssh_dir().join(&args[0]);
            let pubf = ssh_dir().join(format!("{}.pub", args[0]));
            if !p.exists() && !pubf.exists() {
                return Err(format!("no such key: {}", args[0]));
            }
            if !yes {
                return Err(format!(
                    "this deletes {} and {}; repeat with --yes",
                    p.display(),
                    pubf.display()
                ));
            }
            for f in [&p, &pubf] {
                if f.exists() {
                    fs::remove_file(f).map_err(|e| format!("{}: {e}", f.display()))?;
                }
            }
            println!("removed key {}", args[0]);
            Ok(0)
        }
        "copy" => {
            expect_args(&args, 2, "key copy NAME HOST")?;
            valid_name(&args[0])?;
            let pubf = ssh_dir().join(format!("{}.pub", args[0]));
            if !pubf.exists() {
                return Err(format!("no such key: {}", pubf.display()));
            }
            let mut c = Command::new(prog("SSHX_COPY_ID", "ssh-copy-id"));
            c.arg("-i").arg(&pubf);
            match target(&args[1])? {
                // The connection's own key is for logging in, so it is not -i.
                Some(t) => {
                    if let Some(p) = t.port {
                        c.arg("-p").arg(p);
                    }
                    if let Some(j) = t.jump {
                        c.arg("-o").arg(format!("ProxyJump={j}"));
                    }
                    if let Some(k) = t.key {
                        c.arg("-o").arg(format!("IdentityFile={k}"));
                    }
                    c.arg(match t.user {
                        Some(u) => format!("{u}@{}", t.host),
                        None => t.host,
                    });
                }
                None => {
                    c.arg(&args[1]);
                }
            }
            run_status(&mut c)
        }
        _ => Err(format!("unknown key command '{sub}'")),
    }
}

fn cmd_known(mut args: Vec<String>) -> Res<i32> {
    if args.first().map(String::as_str) != Some("rm") {
        return Err("usage: sshx known rm HOST".into());
    }
    args.remove(0);
    expect_args(&args, 1, "known rm HOST")?;
    if args[0].starts_with('-') {
        return Err("invalid host".into());
    }
    let mut c = Command::new(prog("SSHX_KEYGEN", "ssh-keygen"));
    c.args(["-R", &args[0]]);
    // ssh-keygen ignores $HOME, so name the file or it edits the real ~/.ssh
    if env::var_os("SSHX_DIR").is_some() {
        c.arg("-f").arg(ssh_dir().join("known_hosts"));
    }
    run_status(&mut c)
}

// ---------------------------------------------------------------- tunnels

#[derive(Debug, Clone)]
struct Tunnel {
    name: String,
    flag: String,
    spec: String,
    host: String,
}

fn tunnel_dir() -> PathBuf {
    ish_home().join("ssh")
}
fn tunnel_file() -> PathBuf {
    tunnel_dir().join("tunnels")
}
fn socket(name: &str) -> PathBuf {
    tunnel_dir().join("ctl").join(format!("{name}.sock"))
}

fn load_tunnels() -> Vec<Tunnel> {
    let text = fs::read_to_string(tunnel_file()).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() == 4).then(|| Tunnel {
                name: f[0].into(),
                flag: f[1].into(),
                spec: f[2].into(),
                host: f[3].into(),
            })
        })
        .collect()
}

fn save_tunnels(t: &[Tunnel]) -> Res<()> {
    fs::create_dir_all(tunnel_dir().join("ctl")).map_err(|e| e.to_string())?;
    let mut s = String::new();
    for x in t {
        s.push_str(&format!("{} {} {} {}\n", x.name, x.flag, x.spec, x.host));
    }
    fs::write(tunnel_file(), s).map_err(|e| e.to_string())
}

fn control(t: &Tunnel, op: &str) -> Res<bool> {
    let st = Command::new(prog("SSHX_SSH", "ssh"))
        .args(["-S"])
        .arg(socket(&t.name))
        .args(["-O", op, &t.host])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("cannot run ssh: {e}"))?;
    Ok(st.success())
}

fn find_tunnel(name: &str) -> Res<Tunnel> {
    load_tunnels()
        .into_iter()
        .find(|t| t.name == name)
        .ok_or_else(|| format!("no such tunnel: {name}"))
}

fn cmd_tunnel(mut args: Vec<String>) -> Res<i32> {
    if args.is_empty() {
        return Err("usage: sshx tunnel add|list|up|down|rm ...".into());
    }
    let sub = args.remove(0);
    match sub.as_str() {
        "add" => {
            expect_args(&args, 4, "tunnel add NAME -L|-R|-D SPEC HOST")?;
            valid_name(&args[0])?;
            if !["-L", "-R", "-D"].contains(&args[1].as_str()) {
                return Err("forward type must be -L, -R or -D".into());
            }
            if args[2].chars().any(char::is_whitespace) || args[3].starts_with('-') {
                return Err("invalid SPEC or HOST".into());
            }
            let mut t = load_tunnels();
            if t.iter().any(|x| x.name == args[0]) {
                return Err(format!("tunnel '{}' already exists", args[0]));
            }
            t.push(Tunnel {
                name: args[0].clone(),
                flag: args[1].clone(),
                spec: args[2].clone(),
                host: args[3].clone(),
            });
            save_tunnels(&t)?;
            println!("saved tunnel {}", args[0]);
            Ok(0)
        }
        "list" => {
            let json = take_flag(&mut args, "--json");
            let mut rows = vec![];
            for t in load_tunnels() {
                let up = socket(&t.name).exists() && control(&t, "check")?;
                rows.push(vec![
                    t.name,
                    t.flag,
                    t.spec,
                    t.host,
                    if up { "up" } else { "down" }.into(),
                ]);
            }
            emit(json, &["Name", "Type", "Spec", "Host", "State"], rows);
            Ok(0)
        }
        "up" => {
            expect_args(&args, 1, "tunnel up NAME")?;
            let t = find_tunnel(&args[0])?;
            fs::create_dir_all(tunnel_dir().join("ctl")).map_err(|e| e.to_string())?;
            if socket(&t.name).exists() {
                if control(&t, "check")? {
                    println!("tunnel {} is already up", t.name);
                    return Ok(0);
                }
                let _ = fs::remove_file(socket(&t.name));
            }
            let mut c = Command::new(prog("SSHX_SSH", "ssh"));
            let host = ssh_args(&mut c, &t.host)?;
            c.args([
                "-f",
                "-N",
                "-M",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "BatchMode=yes",
                "-S",
            ])
            .arg(socket(&t.name))
            .args([&t.flag, &t.spec, &host]);
            let code = run_status(&mut c)?;
            if code == 0 {
                println!(
                    "tunnel {} up ({} {} via {})",
                    t.name, t.flag, t.spec, t.host
                );
            }
            Ok(code)
        }
        "down" => {
            expect_args(&args, 1, "tunnel down NAME")?;
            let t = find_tunnel(&args[0])?;
            if socket(&t.name).exists() && control(&t, "exit")? {
                println!("tunnel {} down", t.name);
            } else {
                let _ = fs::remove_file(socket(&t.name));
                println!("tunnel {} was not running", t.name);
            }
            Ok(0)
        }
        "rm" => {
            expect_args(&args, 1, "tunnel rm NAME")?;
            let t = find_tunnel(&args[0])?;
            if socket(&t.name).exists() {
                let _ = control(&t, "exit");
                let _ = fs::remove_file(socket(&t.name));
            }
            let rest: Vec<Tunnel> = load_tunnels()
                .into_iter()
                .filter(|x| x.name != t.name)
                .collect();
            save_tunnels(&rest)?;
            println!("removed tunnel {}", t.name);
            Ok(0)
        }
        _ => Err(format!("unknown tunnel command '{sub}'")),
    }
}

// ---------------------------------------------------------------- main

fn dispatch(mut args: Vec<String>) -> Res<i32> {
    if args.first().map(String::as_str) == Some("sshx") {
        args.remove(0);
    }
    if args.is_empty() {
        print!("{HELP}");
        return Ok(0);
    }
    let sub = args.remove(0);
    match sub.as_str() {
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(0)
        }
        "version" | "--version" => {
            println!("sshx {VERSION}");
            Ok(0)
        }
        "hosts" => cmd_hosts(args),
        "host" => cmd_host(args),
        "connect" => cmd_connect(args),
        "keys" => cmd_keys(args),
        "key" => cmd_key(args),
        "known" => cmd_known(args),
        "tunnel" | "tunnels" => cmd_tunnel(args),
        _ => Err(format!("unknown command '{sub}' (try: sshx help)")),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--ish-manifest") {
        println!(
            "description: Manage SSH hosts, keys and tunnels\nversion: {VERSION}\ncommand: sshx"
        );
        return ExitCode::SUCCESS;
    }
    let r = dispatch(args);
    let _ = std::io::stdout().flush();
    match r {
        Ok(c) => ExitCode::from(c.clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("sshx: {e}");
            ExitCode::from(2)
        }
    }
}
