//! The `mysql` module for IntentShell: a native (binary) module that adds the
//! `mydb` command. It manages and inspects MySQL and MariaDB: service control,
//! safe configuration changes, health and performance checks, sessions, locks,
//! replication, sizes, indexes, accounts, logs and backups.
//!
//! Everything that asks the database runs the `mysql` client; the password goes
//! through a private temporary option file, never a command line. See
//! `docs/src/mysql.md`.

#[path = "../dbcommon/lib.rs"]
mod common;

use common::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const VERSION: &str = "0.8.0";
/// Named connections (see `intentshell::connections`).
const CONNECTION: &str = "\
connection: mysql host=MYDB_HOST port=MYDB_PORT user=MYDB_USER socket=MYDB_SOCKET ssl_ca=MYDB_SSL_CA password=MYDB_PASSWORD
connection-unset: MYDB_PASSWORD_FILE MYSQL_HOST MYSQL_PWD MYSQL_TCP_PORT MYSQL_UNIX_PORT
";

const DESCRIPTION: &str = "Manage MySQL and MariaDB: service control, safe config changes, health, performance, sessions, locks, replication, sizes, indexes, accounts, logs, backups";

type R = Result<i32, String>;

// ------------------------------------------------------------- settings ------

struct Cfg {
    as_user: Option<String>,
    sudo: bool,
    timeout: u64,
    /// `[client]` option lines (host, port, user, socket, ssl-ca) without the password.
    client_opts: Vec<String>,
    password: Option<String>,
}

fn my_bin_dirs() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/usr/sbin"), PathBuf::from("/usr/libexec")];
    for base in ["/opt/homebrew/opt", "/usr/local/opt"] {
        for d in children_desc(base) {
            let n = d
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if n.starts_with("mysql") || n.starts_with("mariadb") {
                v.push(d.join("bin"));
            }
        }
    }
    v.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/local/mysql/bin",
        ]
        .map(PathBuf::from),
    );
    v
}

fn find_my_tool(names: &[&str], over: &str) -> Option<PathBuf> {
    for n in names {
        if let Some(p) = find_tool(n, over, &my_bin_dirs()) {
            return Some(p);
        }
    }
    None
}

impl Cfg {
    fn load() -> Result<Cfg, String> {
        let timeout: u64 = env_or("MYDB_TIMEOUT", "4")
            .parse()
            .map_err(|_| "MYDB_TIMEOUT must be a number of seconds".to_string())?;
        let mut opts = Vec::new();
        for (var, key) in [
            ("MYDB_HOST", "host"),
            ("MYDB_PORT", "port"),
            ("MYDB_USER", "user"),
            ("MYDB_SOCKET", "socket"),
            ("MYDB_SSL_CA", "ssl-ca"),
        ] {
            if let Some(v) = env_opt(var) {
                if v.chars().any(|c| c.is_control()) {
                    return Err(format!("{var} has a control character"));
                }
                opts.push(format!("{key}={v}"));
            }
        }
        let password = match (env_opt("MYDB_PASSWORD"), env_opt("MYDB_PASSWORD_FILE")) {
            (Some(p), _) => Some(p),
            (None, Some(f)) => Some(
                fs::read_to_string(&f)
                    .map_err(|e| format!("MYDB_PASSWORD_FILE {f}: {e}"))?
                    .trim_end_matches(['\n', '\r'])
                    .to_string(),
            ),
            _ => None,
        };
        if password
            .as_ref()
            .is_some_and(|p| p.chars().any(|c| c.is_control()))
        {
            return Err("the password has a control character".into());
        }
        let as_user = env_opt("MYDB_AS");
        if let Some(u) = &as_user {
            if !valid_ident(u) {
                return Err("MYDB_AS is not a valid user name".into());
            }
        }
        let kind = Kind::detect();
        Ok(Cfg {
            as_user,
            sudo: use_sudo(&env_or("MYDB_SUDO", ""), kind == Kind::Brew),
            timeout,
            client_opts: opts,
            password,
        })
    }

    /// Run a MySQL client program (`mysql`, `mysqladmin`, `mysqldump`) with the
    /// connection options in a private option file that exists only for the call.
    fn client(&self, prog: &Path, args: Vec<String>, secs: u64, stdin: Option<&Path>) -> Out {
        let mut file: Option<PathBuf> = None;
        let mut all = Vec::new();
        let pw = if self.as_user.is_some() {
            None
        } else {
            self.password.as_ref()
        };
        if !self.client_opts.is_empty() || pw.is_some() {
            let p = std::env::temp_dir().join(format!(
                "ish-mydb-{}-{}.cnf",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.subsec_nanos())
                    .unwrap_or(0)
            ));
            let mut text = String::from("[client]\n");
            for o in &self.client_opts {
                text.push_str(o);
                text.push('\n');
            }
            if let Some(pw) = pw {
                text.push_str(&format!(
                    "password=\"{}\"\n",
                    pw.replace('\\', "\\\\").replace('"', "\\\"")
                ));
            }
            if let Err(e) = create_private(&p, &text) {
                return Out {
                    code: 1,
                    stdout: String::new(),
                    stderr: e,
                };
            }
            all.push(format!("--defaults-extra-file={}", p.display()));
            file = Some(p);
        }
        // The client reads ~/.my.cnf after that file, so say these again where
        // they cannot be overridden.
        all.extend(self.client_opts.iter().map(|o| format!("--{o}")));
        all.extend(args);
        let o = match &self.as_user {
            Some(u) => {
                let mut a = vec![
                    "-n".to_string(),
                    "-u".to_string(),
                    u.clone(),
                    prog.display().to_string(),
                ];
                a.extend(all);
                run("sudo", &a, &[], Duration::from_secs(secs), stdin)
            }
            None => run(
                &prog.display().to_string(),
                &all,
                &[],
                Duration::from_secs(secs),
                stdin,
            ),
        };
        if let Some(f) = file {
            let _ = fs::remove_file(f);
        }
        o
    }

    fn mysql(&self) -> Result<PathBuf, String> {
        find_my_tool(&["mysql", "mariadb"], "MYDB_MYSQL")
            .ok_or_else(|| "mysql client not found (install it, or set MYDB_MYSQL)".to_string())
    }

    fn query_db(&self, sql: &str, ro: bool, db: Option<&str>) -> Result<Vec<Vec<String>>, String> {
        let bin = self.mysql()?;
        let mut args = strs(&["-B", "-N", &format!("--connect-timeout={}", self.timeout)]);
        if let Some(d) = db {
            args.extend(strs(&["-D", d]));
        }
        let stmt = if ro {
            format!("SET SESSION TRANSACTION READ ONLY; {sql}")
        } else {
            sql.to_string()
        };
        args.extend(strs(&["-e", &stmt]));
        let o = self.client(&bin, args, 30, None);
        if !o.ok() {
            let m = o.msg();
            return Err(m
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("mysql failed")
                .to_string());
        }
        Ok(o.stdout
            .lines()
            .map(|l| {
                l.split('\t')
                    .map(|s| {
                        if s == "NULL" {
                            String::new()
                        } else {
                            s.to_string()
                        }
                    })
                    .collect()
            })
            .collect())
    }

    fn query(&self, sql: &str) -> Result<Vec<Vec<String>>, String> {
        self.query_db(sql, true, None)
    }

    fn scalar(&self, sql: &str) -> Result<String, String> {
        Ok(self
            .query(sql)?
            .into_iter()
            .next()
            .and_then(|r| r.into_iter().next())
            .unwrap_or_default())
    }

    fn reachable(&self) -> Result<(), String> {
        self.query("SELECT 1").map(|_| ())
    }

    /// `SHOW GLOBAL STATUS` or `VARIABLES` as a map.
    fn show(&self, what: &str, like: &[&str]) -> Result<BTreeMap<String, String>, String> {
        let filter = if like.is_empty() {
            String::new()
        } else {
            format!(
                " WHERE Variable_name IN ({})",
                like.iter()
                    .map(|s| sql_str(s))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        };
        let rows = self.query(&format!("SHOW GLOBAL {what}{filter}"))?;
        Ok(rows
            .into_iter()
            .filter(|r| r.len() >= 2)
            .map(|r| (r[0].to_lowercase(), r[1].clone()))
            .collect())
    }
}

fn g(m: &BTreeMap<String, String>, k: &str) -> f64 {
    m.get(k).map(|v| num(v)).unwrap_or(0.0)
}

// ------------------------------------------------------------- service ------

struct Service {
    kind: Kind,
    unit: String,
    brew: String,
}

fn detect_service() -> Result<Service, String> {
    let kind = match env_opt("MYDB_SERVICE") {
        Some(s) => Kind::parse(&s).ok_or("MYDB_SERVICE must be systemd, brew or direct")?,
        None => Kind::detect(),
    };
    let mut unit = env_or("MYDB_UNIT", "");
    if unit.is_empty() {
        unit = "mysql".into();
        if kind == Kind::Systemd {
            for u in ["mariadb", "mysql", "mysqld", "mysql-server"] {
                if systemd_has_unit(u) {
                    unit = u.to_string();
                    break;
                }
            }
        }
    }
    let mut brew = env_or("MYDB_BREW", "");
    if brew.is_empty() {
        brew = "mysql".into();
        if kind == Kind::Brew {
            let o = run(
                "brew",
                &strs(&["services", "list"]),
                &[],
                Duration::from_secs(20),
                None,
            );
            if let Some(n) = pick_brew(&o.stdout, &["mysql", "mariadb"]) {
                brew = n;
            }
        }
    }
    Ok(Service { kind, unit, brew })
}

fn check_target(cfg: &Cfg) -> Result<(), String> {
    let managed = conf_path(cfg)
        .ok()
        .and_then(|p| read_file(&p, cfg.sudo).ok())
        .map(|t| {
            conf_get(&t, Some("mysqld"), "port", true)
                .and_then(|v| v.parse().ok())
                .unwrap_or(3306)
        });
    let host = env_opt("MYDB_HOST").or_else(|| env_opt("MYSQL_HOST"));
    let port = env_opt("MYDB_PORT").or_else(|| env_opt("MYSQL_TCP_PORT"));
    check_service_target(host.as_deref(), port.as_deref(), managed)
}

// ----------------------------------------------------------- configuration ------

fn conf_candidates() -> Vec<PathBuf> {
    [
        "/etc/mysql/mysql.conf.d/mysqld.cnf",
        "/etc/mysql/mariadb.conf.d/50-server.cnf",
        "/etc/my.cnf.d/mysql-server.cnf",
        "/etc/my.cnf.d/mariadb-server.cnf",
        "/etc/mysql/my.cnf",
        "/etc/my.cnf",
        "/opt/homebrew/etc/my.cnf",
        "/usr/local/etc/my.cnf",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn conf_path(cfg: &Cfg) -> Result<PathBuf, String> {
    if let Some(p) = env_opt("MYDB_CONF") {
        return Ok(PathBuf::from(p));
    }
    let existing: Vec<PathBuf> = conf_candidates()
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    for p in &existing {
        if read_file(p, cfg.sudo)
            .is_ok_and(|t| t.lines().any(|l| l.trim().eq_ignore_ascii_case("[mysqld]")))
        {
            return Ok(p.clone());
        }
    }
    existing
        .into_iter()
        .next()
        .ok_or_else(|| "no my.cnf found: set MYDB_CONF".into())
}

const SECTION: &str = "mysqld";

fn size_ok(v: &str) -> bool {
    let t = v.trim_end_matches(['K', 'k', 'M', 'm', 'G', 'g', 'T', 't']);
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
}

fn conf_lint(text: &str) -> Vec<(Level, String)> {
    let mut out = Vec::new();
    let mut sec = String::new();
    for (n, l) in text.lines().enumerate() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if t.starts_with('[') {
            if !t.ends_with(']') {
                out.push((
                    Level::Fail,
                    format!(
                        "line {}: unterminated section header: {}",
                        n + 1,
                        truncate(t, 40)
                    ),
                ));
            } else {
                sec = t[1..t.len() - 1].trim().to_lowercase();
            }
            continue;
        }
        if t.starts_with("!include") {
            continue;
        }
        if sec.is_empty() {
            out.push((
                Level::Fail,
                format!(
                    "line {}: option outside any [section]: {}",
                    n + 1,
                    truncate(t, 40)
                ),
            ));
            continue;
        }
        let Some((k, v)) = parse_assignment(l, true) else {
            continue;
        };
        let mut bad = |m: &str| out.push((Level::Fail, format!("line {}: {k}: {m}", n + 1)));
        if sec == SECTION || sec == "mariadbd" || sec == "server" {
            match k.as_str() {
                "port" if v.parse::<u32>().map_or(true, |p| p == 0 || p > 65535) => {
                    bad("must be a port number (1-65535)")
                }
                "max_connections" if v.parse::<u32>().map_or(true, |p| p == 0) => {
                    bad("must be a positive number")
                }
                "innodb_buffer_pool_size"
                | "key_buffer_size"
                | "max_allowed_packet"
                | "tmp_table_size"
                    if !size_ok(&v) =>
                {
                    bad("must be a size like 512M or 1G")
                }
                "bind_address" if v.is_empty() => bad("is empty"),
                _ => {}
            }
        }
    }
    out
}

fn conf_check(cfg: &Cfg, path: &Path) -> Vec<(Level, String)> {
    let text = match read_file(path, cfg.sudo) {
        Ok(t) => t,
        Err(e) => return vec![(Level::Fail, format!("cannot read configuration: {e}"))],
    };
    let mut out = conf_lint(&text);
    if out.iter().any(|(l, _)| *l == Level::Fail) {
        return out;
    }
    out.push((Level::Ok, "configuration syntax is fine".into()));
    if let Some(bin) = find_my_tool(&["mysqld", "mariadbd"], "MYDB_MYSQLD") {
        let a = strs(&[
            &format!("--defaults-file={}", path.display()),
            "--validate-config",
        ]);
        let o = match &cfg.as_user {
            Some(u) => {
                let mut v = strs(&["-n", "-u", u, &bin.display().to_string()]);
                v.extend(a);
                run("sudo", &v, &[], Duration::from_secs(20), None)
            }
            None => run(
                &bin.display().to_string(),
                &a,
                &[],
                Duration::from_secs(20),
                None,
            ),
        };
        let m = o.msg();
        if o.ok() {
            out.push((Level::Ok, "mysqld accepts the configuration".into()));
        } else if m.contains("unknown option")
            || m.contains("unknown variable") && m.contains("validate")
        {
            // MariaDB and old MySQL have no --validate-config
        } else if m.contains("[ERROR]")
            && (m.contains("unknown variable")
                || m.contains("unknown option")
                || m.contains("Unknown suffix")
                || m.contains("Error while setting value"))
        {
            out.push((
                Level::Fail,
                format!(
                    "mysqld rejects the configuration: {}",
                    m.lines().find(|l| l.contains("[ERROR]")).unwrap_or("")
                ),
            ));
        }
    }
    out
}

fn cmd_config(cfg: &Cfg, a: &Args) -> R {
    let sub = a.pos(1).unwrap_or("show");
    let path = conf_path(cfg)?;
    let dry = a.flag("dry-run");
    match sub {
        "show" => {
            let t = read_file(&path, cfg.sudo)?;
            println!("# {}", path.display());
            println!(
                "{}",
                redact_conf(&t, true)
                    .lines()
                    .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            Ok(0)
        }
        "get" => {
            let key = a
                .pos(2)
                .ok_or("usage: mydb config get KEY")?
                .to_ascii_lowercase();
            if !valid_ident(&key) {
                return Err("not a valid option name".into());
            }
            let t = read_file(&path, cfg.sudo)?;
            let file = conf_get(&t, Some(SECTION), &key, true);
            let secret = is_secret_key(&key);
            println!(
                "file:    {}",
                if secret {
                    "***".to_string()
                } else {
                    file.unwrap_or_else(|| "(not set, default)".into())
                }
            );
            if !secret {
                let var = key.replace('-', "_");
                if let Ok(v) = cfg.scalar(&format!("SELECT @@GLOBAL.{var}")) {
                    println!("running: {v}");
                }
            }
            Ok(0)
        }
        "set" | "unset" => {
            let key = a
                .pos(2)
                .ok_or(format!(
                    "usage: mydb config {sub} KEY{}",
                    if sub == "set" { " VALUE" } else { "" }
                ))?
                .to_ascii_lowercase();
            if !valid_ident(&key) || key.contains('.') {
                return Err("not a valid option name".into());
            }
            if is_secret_key(&key) {
                return Err(
                    "refusing to handle an option that looks like a secret: edit the file yourself"
                        .into(),
                );
            }
            let old = read_file(&path, cfg.sudo)?;
            let (new, what) = if sub == "set" {
                let v = a.pos(3).ok_or("usage: mydb config set KEY VALUE")?;
                if !valid_conf_value(v) {
                    return Err(
                        "value must be a plain word (no quotes, #, $ or control characters)".into(),
                    );
                }
                (
                    conf_set(&old, Some(SECTION), &key, v, true),
                    format!("[{SECTION}] {key} = {v}"),
                )
            } else {
                let (t, n) = conf_unset(&old, Some(SECTION), &key, true);
                if n == 0 {
                    println!("{key} is not set in [{SECTION}] of {}", path.display());
                    return Ok(0);
                }
                (t, format!("remove {key}"))
            };
            println!("{}: {what}", path.display());
            if dry {
                println!("dry run: nothing changed");
                return Ok(0);
            }
            let id = checkpoint(&path, "before-set", cfg.sudo)?;
            write_file(&path, &new, cfg.sudo)?;
            let findings = conf_check(cfg, &path);
            if let Some((_, m)) = findings.iter().find(|(l, _)| *l == Level::Fail) {
                write_file(&path, &old, cfg.sudo)?;
                return Err(format!(
                    "{m}\nthe previous file was put back (checkpoint {id})"
                ));
            }
            println!("checkpoint {id}; configuration check passed");
            println!("takes effect at the next `mydb restart` (dynamic variables can also be changed with SET GLOBAL)");
            Ok(0)
        }
        "backups" => {
            for b in list_backups(&path) {
                println!("{b}");
            }
            Ok(0)
        }
        "restore" => {
            let id = a.pos(2).ok_or("usage: mydb config restore ID|latest")?;
            let src = find_backup(&path, id)?;
            let text = read_file(&src, cfg.sudo)?;
            println!("restore {} -> {}", src.display(), path.display());
            if dry {
                println!("dry run: nothing changed");
                return Ok(0);
            }
            if !confirm(
                "Replace the configuration with this checkpoint?",
                a.flag("yes"),
            ) {
                return Ok(1);
            }
            let cur = checkpoint(&path, "before-restore", cfg.sudo)?;
            write_file(&path, &text, cfg.sudo)?;
            println!("restored (the replaced file is checkpoint {cur})");
            Ok(0)
        }
        _ => {
            Err("usage: mydb config show|get KEY|set KEY VALUE|unset KEY|backups|restore ID".into())
        }
    }
}

fn cmd_check(cfg: &Cfg, a: &Args) -> R {
    let mut r = Report::default();
    for (names, over, must) in [
        (&["mysql", "mariadb"][..], "MYDB_MYSQL", true),
        (&["mysqld", "mariadbd"][..], "MYDB_MYSQLD", false),
        (&["mysqldump", "mariadb-dump"][..], "MYDB_MYSQLDUMP", false),
        (
            &["mysqladmin", "mariadb-admin"][..],
            "MYDB_MYSQLADMIN",
            false,
        ),
    ] {
        match find_my_tool(names, over) {
            Some(p) => r.add(
                Level::Ok,
                names[0],
                format!("{}: {}", names[0], p.display()),
            ),
            None => r.add(
                if must { Level::Fail } else { Level::Warn },
                names[0],
                format!("{} not found", names[0]),
            ),
        }
    }
    let svc = detect_service()?;
    r.add(
        Level::Ok,
        "service",
        format!(
            "service control: {} ({})",
            svc.kind.name(),
            match svc.kind {
                Kind::Systemd => svc.unit.clone(),
                Kind::Brew => svc.brew.clone(),
                Kind::Direct => "mysqld_safe / mysqladmin".into(),
            }
        ),
    );
    match conf_path(cfg) {
        Ok(p) => {
            r.add(
                Level::Ok,
                "conf",
                format!("configuration file {}", p.display()),
            );
            for (l, m) in conf_check(cfg, &p) {
                r.add(l, "conf-check", m);
            }
        }
        Err(e) => r.add(Level::Warn, "conf", e),
    }
    match cfg.reachable() {
        Ok(()) => r.add(Level::Ok, "connect", "the server answers".into()),
        Err(e) => r.add(Level::Warn, "connect", format!("cannot connect: {e}")),
    }
    if a.flag("json") {
        print_json(&r.json());
    } else {
        print!("{}", r.render("The MySQL setup"));
    }
    Ok(r.exit_code(false))
}

// ---------------------------------------------------------------- status ------

fn cmd_status(cfg: &Cfg, a: &Args) -> R {
    let json = a.flag("json");
    let svc = detect_service()?;
    let q = "SELECT VERSION(), @@GLOBAL.datadir, @@GLOBAL.read_only, @@GLOBAL.max_connections, @@GLOBAL.port, @@GLOBAL.socket";
    match cfg.query(q) {
        Ok(rows) => {
            let r = rows.into_iter().next().ok_or("empty answer")?;
            let st = cfg.show(
                "STATUS",
                &[
                    "Uptime",
                    "Threads_connected",
                    "Threads_running",
                    "Questions",
                    "Slow_queries",
                ],
            )?;
            let repl = replica_status(cfg).ok().flatten();
            let role = if repl.is_some() {
                "replica"
            } else {
                "primary or standalone"
            };
            if json {
                print_json(
                    &json!({"running": true, "version": r[0], "role": role, "uptime_s": g(&st, "uptime"), "threads_connected": g(&st, "threads_connected"), "threads_running": g(&st, "threads_running"),
                    "max_connections": json_scalar(&r[3]), "questions": g(&st, "questions"), "slow_queries": g(&st, "slow_queries"), "read_only": r[2] == "1", "datadir": r[1], "port": json_scalar(&r[4]), "socket": r[5], "service": svc.kind.name()}),
                );
            } else {
                println!("MySQL is running");
                println!("  version:      {}", r[0]);
                println!(
                    "  role:         {role}{}",
                    if r[2] == "1" { " (read-only)" } else { "" }
                );
                println!("  uptime:       {}", human_secs(g(&st, "uptime") as u64));
                println!(
                    "  connections:  {} of {} ({} running)",
                    g(&st, "threads_connected"),
                    r[3],
                    g(&st, "threads_running")
                );
                println!(
                    "  queries:      {} total, {} slow",
                    g(&st, "questions"),
                    g(&st, "slow_queries")
                );
                println!("  data dir:     {}", r[1]);
                println!("  listen:       port {}, socket {}", r[4], r[5]);
            }
            Ok(0)
        }
        Err(e) => {
            let active = if svc.kind == Kind::Systemd {
                Some(systemd_active(&svc.unit))
            } else {
                None
            };
            if json {
                print_json(&json!({"running": false, "service_active": active, "error": e}));
            } else {
                println!("MySQL is not reachable: {e}");
                if let Some(act) = active {
                    println!(
                        "  systemd unit {} is {}",
                        svc.unit,
                        if act {
                            "active (check the connection settings)"
                        } else {
                            "not active"
                        }
                    );
                }
            }
            Ok(1)
        }
    }
}

/// Replica status as a column map; `None` when this server is not a replica.
fn replica_status(cfg: &Cfg) -> Result<Option<BTreeMap<String, String>>, String> {
    let bin = cfg.mysql()?;
    for stmt in ["SHOW REPLICA STATUS\\G", "SHOW SLAVE STATUS\\G"] {
        let o = cfg.client(&bin, strs(&["-B", "-e", stmt]), 20, None);
        if !o.ok() {
            continue;
        }
        let mut m = BTreeMap::new();
        for l in o.stdout.lines() {
            if let Some((k, v)) = l.trim().split_once(": ") {
                m.insert(k.trim().to_lowercase(), v.trim().to_string());
            } else if let Some(k) = l.trim().strip_suffix(':') {
                m.insert(k.trim().to_lowercase(), String::new());
            }
        }
        return Ok(if m.is_empty() { None } else { Some(m) });
    }
    Err("cannot read replica status (needs the REPLICATION CLIENT privilege)".into())
}

fn rget<'a>(m: &'a BTreeMap<String, String>, a: &str, b: &str) -> &'a str {
    m.get(a)
        .or_else(|| m.get(b))
        .map(|s| s.as_str())
        .unwrap_or("")
}

// ------------------------------------------------------- start/stop/etc ------

fn cmd_service(cfg: &Cfg, act: &str, a: &Args) -> R {
    let svc = detect_service()?;
    let dry = a.flag("dry-run");
    if act == "start" || act == "restart" {
        if let Ok(p) = conf_path(cfg) {
            if let Some((_, m)) = conf_check(cfg, &p)
                .into_iter()
                .find(|(l, _)| *l == Level::Fail)
            {
                return Err(format!("refusing to {act}: {m}"));
            }
        }
    }
    let was_up = cfg.reachable().is_ok();
    if act == "start" && was_up {
        println!("MySQL is already running");
        return Ok(0);
    }
    if act == "stop" && !was_up && svc.kind != Kind::Systemd {
        println!("MySQL is not running");
        return Ok(0);
    }
    if (act == "stop" || act == "restart") && was_up {
        let n = cfg.scalar("SELECT COUNT(*) FROM information_schema.processlist WHERE ID <> CONNECTION_ID() AND COMMAND NOT IN ('Daemon','Binlog Dump','Binlog Dump GTID')").unwrap_or_default();
        let sessions = n.parse::<u32>().unwrap_or(0);
        let replica = replica_status(cfg).ok().flatten().is_some();
        if sessions > 0 || replica {
            let q = format!(
                "{act}: {sessions} client connection(s) will be dropped{}. Go ahead?",
                if replica {
                    " and replication will pause"
                } else {
                    ""
                }
            );
            if !dry && !confirm(&q, a.flag("yes")) {
                return Ok(1);
            }
        }
    }
    check_target(cfg)?;
    let mut steps: Vec<(String, Vec<String>)> = Vec::new();
    match svc.kind {
        Kind::Systemd => steps.push(priv_cmd(cfg.sudo, "systemctl", &strs(&[act, &svc.unit]))),
        Kind::Brew => steps.push(("brew".into(), strs(&["services", act, &svc.brew]))),
        Kind::Direct => {
            let stop = |cfg: &Cfg| -> Result<(String, Vec<String>), String> {
                let adm = find_my_tool(&["mysqladmin", "mariadb-admin"], "MYDB_MYSQLADMIN")
                    .ok_or("mysqladmin not found (set MYDB_MYSQLADMIN)")?;
                Ok(match &cfg.as_user {
                    Some(u) => (
                        "sudo".into(),
                        strs(&["-n", "-u", u, &adm.display().to_string(), "shutdown"]),
                    ),
                    None => (adm.display().to_string(), strs(&["shutdown"])),
                })
            };
            let start = || -> Result<(String, Vec<String>), String> {
                let safe = find_my_tool(&["mysqld_safe", "mariadbd-safe"], "MYDB_MYSQLD_SAFE")
                    .ok_or("mysqld_safe not found (set MYDB_MYSQLD_SAFE)")?;
                let line = format!("nohup {} >/dev/null 2>&1 &", safe.display());
                Ok(("sh".into(), strs(&["-c", &line])))
            };
            if act == "stop" || act == "restart" {
                steps.push(stop(cfg)?);
            }
            if act == "start" || act == "restart" {
                steps.push(start()?);
            }
        }
    }
    for (p, a2) in &steps {
        println!("{p} {}", a2.join(" "));
    }
    if dry {
        println!("dry run: nothing changed");
        return Ok(0);
    }
    for (p, a2) in &steps {
        let o = run(p, a2, &[], Duration::from_secs(180), None);
        if !o.ok() {
            return Err(format!("{act} failed: {}", o.msg()));
        }
        if svc.kind == Kind::Direct && steps.len() == 2 && p != "sh" {
            for _ in 0..30 {
                if cfg.reachable().is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
    let tries: u32 = env_or("MYDB_READY_TRIES", "30").parse().unwrap_or(30);
    let want_up = act != "stop";
    let mut ok = false;
    for _ in 0..tries {
        if cfg.reachable().is_ok() == want_up {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    if !ok {
        return Err(format!(
            "{act}: the command ran but the server is {} after {tries}s (see `mydb logs`)",
            if want_up {
                "not answering"
            } else {
                "still answering"
            }
        ));
    }
    println!(
        "MySQL {}",
        match act {
            "start" => "started",
            "stop" => "stopped",
            _ => "restarted",
        }
    );
    Ok(0)
}

// ---------------------------------------------------------------- health ------

fn cmd_health(cfg: &Cfg, a: &Args) -> R {
    let mut r = Report::default();
    let svc = detect_service()?;
    if svc.kind == Kind::Systemd {
        if systemd_active(&svc.unit) {
            r.add(
                Level::Ok,
                "service",
                format!("systemd unit {} is active", svc.unit),
            );
        } else {
            r.add(
                Level::Warn,
                "service",
                format!("systemd unit {} is not active", svc.unit),
            );
        }
    }
    if let Ok(p) = conf_path(cfg) {
        match conf_check(cfg, &p)
            .into_iter()
            .find(|(l, _)| *l == Level::Fail || *l == Level::Warn)
        {
            Some((l, m)) => r.add(l, "config", m),
            None => r.add(Level::Ok, "config", "configuration check passes".into()),
        }
    }
    let info = match cfg.query("SELECT VERSION(), @@GLOBAL.datadir, @@GLOBAL.read_only, @@GLOBAL.max_connections, @@GLOBAL.open_files_limit, @@GLOBAL.slow_query_log") {
        Ok(rows) if !rows.is_empty() => rows[0].clone(),
        Ok(_) => return Err("empty answer".into()),
        Err(e) => {
            r.add(Level::Fail, "connect", format!("cannot connect: {e}"));
            return finish_health(&r, a);
        }
    };
    let st = cfg.show("STATUS", &[])?;
    r.add(
        Level::Ok,
        "server",
        format!(
            "MySQL {} answers (up {})",
            info[0],
            human_secs(g(&st, "uptime") as u64)
        ),
    );

    let used = g(&st, "threads_connected");
    let max = num(&info[3]).max(1.0);
    let pct = 100.0 * used / max;
    r.add(
        if pct >= 95.0 {
            Level::Fail
        } else if pct >= 80.0 {
            Level::Warn
        } else {
            Level::Ok
        },
        "connections",
        format!(
            "connections {used} of {max} used ({pct:.0}%), highest ever {}",
            g(&st, "max_used_connections")
        ),
    );
    let running = g(&st, "threads_running");
    r.add(
        if running >= 50.0 {
            Level::Warn
        } else {
            Level::Ok
        },
        "threads-running",
        format!("{running} thread(s) running"),
    );
    let (ab, conn) = (g(&st, "aborted_connects"), g(&st, "connections"));
    if conn > 100.0 && ab / conn > 0.05 {
        r.add(Level::Warn, "aborted", format!("{ab} of {conn} connection attempts failed ({:.0}%): bad passwords or network trouble", 100.0 * ab / conn));
    }
    let (reads, reqs) = (
        g(&st, "innodb_buffer_pool_reads"),
        g(&st, "innodb_buffer_pool_read_requests"),
    );
    if reqs > 1_000_000.0 {
        let hit = 100.0 * (1.0 - reads / reqs);
        r.add(
            if hit < 95.0 { Level::Warn } else { Level::Ok },
            "buffer-pool",
            format!("InnoDB buffer pool hit ratio {hit:.2}%"),
        );
    }
    let (disk, tmp) = (
        g(&st, "created_tmp_disk_tables"),
        g(&st, "created_tmp_tables"),
    );
    if tmp > 1000.0 && disk / tmp > 0.25 {
        r.add(
            Level::Warn,
            "tmp-tables",
            format!(
                "{:.0}% of temporary tables went to disk",
                100.0 * disk / tmp
            ),
        );
    }
    let (open, limit) = (g(&st, "open_files"), num(&info[4]).max(1.0));
    if open / limit > 0.85 {
        r.add(
            Level::Warn,
            "open-files",
            format!("{open} of {limit} open files used"),
        );
    }
    if g(&st, "innodb_row_lock_current_waits") > 0.0 {
        r.add(
            Level::Warn,
            "row-locks",
            format!(
                "{} transaction(s) waiting for a row lock (see `mydb locks`)",
                g(&st, "innodb_row_lock_current_waits")
            ),
        );
    }
    if let Ok(rows) = cfg.query("SELECT COUNT(*) FROM information_schema.processlist WHERE COMMAND = 'Query' AND TIME > 300 AND ID <> CONNECTION_ID()") {
        let n = rows.first().map(|r| num(&r[0])).unwrap_or(0.0);
        r.add(if n > 0.0 { Level::Warn } else { Level::Ok }, "long-queries", if n > 0.0 { format!("{n} query(ies) running for over 5 minutes (see `mydb queries`)") } else { "no queries running for over 5 minutes".into() });
    }
    if info[5] == "0" {
        r.add(
            Level::Ok,
            "slow-log",
            format!(
                "the slow query log is off ({} slow queries counted since start)",
                g(&st, "slow_queries")
            ),
        );
    }
    match replica_status(cfg) {
        Ok(Some(m)) => {
            let io = rget(&m, "slave_io_running", "replica_io_running");
            let sql = rget(&m, "slave_sql_running", "replica_sql_running");
            let lag = rget(&m, "seconds_behind_master", "seconds_behind_source");
            let err = rget(&m, "last_error", "last_sql_error");
            if io != "Yes" || sql != "Yes" {
                r.add(
                    Level::Fail,
                    "replication",
                    format!(
                        "replication is broken: IO thread {io}, SQL thread {sql}{}",
                        if err.is_empty() {
                            String::new()
                        } else {
                            format!(" ({})", truncate(err, 80))
                        }
                    ),
                );
            } else {
                let l: u64 = lag.parse().unwrap_or(0);
                r.add(
                    if l > 300 {
                        Level::Fail
                    } else if l > 30 {
                        Level::Warn
                    } else {
                        Level::Ok
                    },
                    "replication",
                    format!("replica is running, {l}s behind the source"),
                );
            }
        }
        Ok(None) => {}
        Err(e) => r.add(Level::Warn, "replication", e),
    }
    if let Some((total, avail)) = disk_free(Path::new(&info[1])) {
        if total > 0 {
            let free = 100.0 * avail as f64 / total as f64;
            r.add(
                if free < 5.0 {
                    Level::Fail
                } else if free < 15.0 {
                    Level::Warn
                } else {
                    Level::Ok
                },
                "disk",
                format!(
                    "data disk {free:.0}% free ({} of {})",
                    human_bytes(avail as f64),
                    human_bytes(total as f64)
                ),
            );
        }
    }
    finish_health(&r, a)
}

fn finish_health(r: &Report, a: &Args) -> R {
    if a.flag("json") {
        print_json(&r.json());
    } else {
        print!("{}", r.render("MySQL"));
    }
    Ok(r.exit_code(a.flag("strict")))
}

// ------------------------------------------------------------------ perf ------

const COUNTERS: &[&str] = &[
    "Questions",
    "Com_select",
    "Com_insert",
    "Com_update",
    "Com_delete",
    "Bytes_received",
    "Bytes_sent",
    "Slow_queries",
    "Innodb_rows_read",
    "Innodb_rows_inserted",
    "Innodb_rows_updated",
    "Innodb_rows_deleted",
    "Created_tmp_disk_tables",
    "Select_full_join",
    "Sort_merge_passes",
    "Threads_connected",
    "Threads_running",
    "Innodb_buffer_pool_reads",
    "Innodb_buffer_pool_read_requests",
    "Connections",
    "Aborted_connects",
];

fn cmd_perf(cfg: &Cfg, a: &Args) -> R {
    let secs = a.num("sample", 1)?.clamp(1, 60);
    let top = a.num("top", 5)?.clamp(1, 50);
    let s1 = cfg.show("STATUS", COUNTERS)?;
    std::thread::sleep(Duration::from_secs(secs));
    let s2 = cfg.show("STATUS", COUNTERS)?;
    let d = |k: &str| (g(&s2, k) - g(&s1, k)).max(0.0) / secs as f64;
    let (reads, reqs) = (
        g(&s2, "innodb_buffer_pool_reads"),
        g(&s2, "innodb_buffer_pool_read_requests"),
    );
    let hit = if reqs > 0.0 {
        (100.0 * (1.0 - reads / reqs)).max(0.0)
    } else {
        100.0
    };
    let stmts = top_statements(cfg, top);
    if a.flag("json") {
        print_json(
            &json!({"sample_s": secs, "queries_per_s": d("questions"), "selects_per_s": d("com_select"), "inserts_per_s": d("com_insert"), "updates_per_s": d("com_update"), "deletes_per_s": d("com_delete"),
            "rows_read_per_s": d("innodb_rows_read"), "rows_inserted_per_s": d("innodb_rows_inserted"), "rows_updated_per_s": d("innodb_rows_updated"), "rows_deleted_per_s": d("innodb_rows_deleted"),
            "bytes_in_per_s": d("bytes_received"), "bytes_out_per_s": d("bytes_sent"), "slow_queries_per_s": d("slow_queries"), "tmp_disk_tables_per_s": d("created_tmp_disk_tables"),
            "full_joins_per_s": d("select_full_join"), "buffer_pool_hit_pct": hit, "threads_connected": g(&s2, "threads_connected"), "threads_running": g(&s2, "threads_running"),
            "top_statements": stmts.as_ref().map(|rows| rows.iter().map(|r| json!({"calls": json_scalar(&r[0]), "total_ms": json_scalar(&r[1]), "mean_ms": json_scalar(&r[2]), "rows_sent": json_scalar(&r[3]), "statement": r[4]})).collect::<Vec<_>>())}),
        );
        return Ok(0);
    }
    println!("per second (sampled over {secs}s)");
    println!(
        "  queries {:.0}   select {:.0}   insert {:.0}   update {:.0}   delete {:.0}",
        d("questions"),
        d("com_select"),
        d("com_insert"),
        d("com_update"),
        d("com_delete")
    );
    println!(
        "  InnoDB rows read {:.0}   inserted {:.0}   updated {:.0}   deleted {:.0}",
        d("innodb_rows_read"),
        d("innodb_rows_inserted"),
        d("innodb_rows_updated"),
        d("innodb_rows_deleted")
    );
    println!(
        "  network in {}/s   out {}/s",
        human_bytes(d("bytes_received")),
        human_bytes(d("bytes_sent"))
    );
    println!("  slow queries {:.2}   tmp tables on disk {:.2}   full joins {:.2}   sort merge passes {:.2}", d("slow_queries"), d("created_tmp_disk_tables"), d("select_full_join"), d("sort_merge_passes"));
    println!(
        "InnoDB buffer pool hit ratio {hit:.2}%   threads: {} connected, {} running",
        g(&s2, "threads_connected"),
        g(&s2, "threads_running")
    );
    match stmts {
        Some(rows) => {
            println!("\ntop statements by total time");
            print!("{}", table(&["CALLS", "TOTAL MS", "MEAN MS", "ROWS SENT", "STATEMENT"], &rows));
        }
        None => println!("\nperformance_schema statement digests are not available (performance_schema is off): turn it on for per-statement timings"),
    }
    Ok(0)
}

fn top_statements(cfg: &Cfg, n: u64) -> Option<Vec<Vec<String>>> {
    let q = format!("SELECT COUNT_STAR, ROUND(SUM_TIMER_WAIT/1000000000,1), ROUND(AVG_TIMER_WAIT/1000000000,2), SUM_ROWS_SENT, LEFT(REPLACE(REPLACE(DIGEST_TEXT, CHAR(10), ' '), CHAR(9), ' '), 100) \
        FROM performance_schema.events_statements_summary_by_digest WHERE DIGEST_TEXT IS NOT NULL ORDER BY SUM_TIMER_WAIT DESC LIMIT {n}");
    cfg.query(&q).ok().filter(|r| !r.is_empty())
}

// -------------------------------------------------- sessions, locks, kill ------

fn cmd_queries(cfg: &Cfg, a: &Args) -> R {
    let min = a.num("min-secs", 0)?;
    let n = a.num("n", 20)?;
    let text = if a.flag("no-text") {
        "''"
    } else {
        "LEFT(REPLACE(REPLACE(COALESCE(INFO,''), CHAR(10), ' '), CHAR(9), ' '), 80)"
    };
    let idle = if a.flag("all") {
        ""
    } else {
        "AND COMMAND NOT IN ('Sleep','Daemon','Binlog Dump','Binlog Dump GTID')"
    };
    let q = format!("SELECT ID, COALESCE(USER,''), COALESCE(DB,''), COMMAND, COALESCE(STATE,''), TIME, {text} FROM information_schema.processlist \
        WHERE ID <> CONNECTION_ID() {idle} AND TIME >= {min} ORDER BY TIME DESC LIMIT {n}");
    let rows = cfg.query(&q)?;
    emit_rows(
        &[
            "ID", "USER", "DATABASE", "COMMAND", "STATE", "SECS", "QUERY",
        ],
        &rows,
        a.flag("json"),
    );
    Ok(0)
}

fn cmd_locks(cfg: &Cfg, a: &Args) -> R {
    let qa = "SELECT r.trx_mysql_thread_id, TIMESTAMPDIFF(SECOND, r.trx_wait_started, NOW()), b.trx_mysql_thread_id, LEFT(COALESCE(r.trx_query,''), 50), LEFT(COALESCE(b.trx_query,''), 50) \
        FROM information_schema.innodb_lock_waits w JOIN information_schema.innodb_trx b ON b.trx_id = w.blocking_trx_id JOIN information_schema.innodb_trx r ON r.trx_id = w.requesting_trx_id";
    let qb = "SELECT waiting_pid, wait_age_secs, blocking_pid, LEFT(COALESCE(waiting_query,''), 50), LEFT(COALESCE(blocking_query,''), 50) FROM sys.innodb_lock_waits";
    let rows = cfg.query(qa).or_else(|_| cfg.query(qb))?;
    if rows.is_empty() && !a.flag("json") {
        println!("no transaction is waiting for a lock");
        return Ok(0);
    }
    emit_rows(
        &[
            "WAITING ID",
            "WAITED S",
            "BLOCKER ID",
            "WAITING QUERY",
            "BLOCKER QUERY",
        ],
        &rows,
        a.flag("json"),
    );
    Ok(0)
}

fn cmd_kill(cfg: &Cfg, a: &Args) -> R {
    let id = a
        .pos(1)
        .ok_or("usage: mydb kill ID [--terminate] [--yes] [--dry-run]")?;
    if id.parse::<u64>().is_err() {
        return Err("ID must be a number".into());
    }
    let rows = cfg.query(&format!("SELECT ID, COALESCE(USER,''), COALESCE(DB,''), COMMAND, ID = CONNECTION_ID() FROM information_schema.processlist WHERE ID = {id}"))?;
    let Some(r) = rows.first() else {
        return Err(format!("no connection with id {id}"));
    };
    if r[4] == "1" {
        return Err("that is this very connection".into());
    }
    let (stmt, what) = if a.flag("terminate") {
        (format!("KILL {id}"), "terminate the connection")
    } else {
        (format!("KILL QUERY {id}"), "cancel the running query")
    };
    println!(
        "{what}: id {} user {} database {} command {}",
        r[0], r[1], r[2], r[3]
    );
    if a.flag("dry-run") {
        println!("dry run: nothing changed");
        return Ok(0);
    }
    if !confirm("Go ahead?", a.flag("yes")) {
        return Ok(1);
    }
    cfg.query_db(&stmt, false, None)?;
    println!("done");
    Ok(0)
}

// ----------------------------------------------------------- replication ------

fn cmd_replication(cfg: &Cfg, a: &Args) -> R {
    let repl = replica_status(cfg)?;
    let binlog = cfg
        .query("SHOW MASTER STATUS")
        .or_else(|_| cfg.query("SHOW BINARY LOG STATUS"))
        .unwrap_or_default();
    let replicas: Vec<Vec<String>> = cfg.query("SELECT ID, COALESCE(HOST,'') FROM information_schema.processlist WHERE COMMAND LIKE 'Binlog Dump%'").unwrap_or_default();
    if a.flag("json") {
        print_json(&json!({"is_replica": repl.is_some(),
            "replica": repl.as_ref().map(|m| json!({"io_running": rget(m, "slave_io_running", "replica_io_running"), "sql_running": rget(m, "slave_sql_running", "replica_sql_running"),
                "seconds_behind": json_scalar(rget(m, "seconds_behind_master", "seconds_behind_source")), "source": rget(m, "master_host", "source_host"), "last_error": rget(m, "last_error", "last_sql_error")})),
            "binlog": binlog.first().map(|r| json!({"file": r[0], "position": json_scalar(r.get(1).map(|s| s.as_str()).unwrap_or(""))})),
            "attached_replicas": replicas.iter().map(|r| r[1].clone()).collect::<Vec<_>>()}));
        return Ok(0);
    }
    match &repl {
        Some(m) => {
            println!(
                "role: replica of {}:{}",
                rget(m, "master_host", "source_host"),
                rget(m, "master_port", "source_port")
            );
            println!(
                "  IO thread {}, SQL thread {}, {}s behind",
                rget(m, "slave_io_running", "replica_io_running"),
                rget(m, "slave_sql_running", "replica_sql_running"),
                rget(m, "seconds_behind_master", "seconds_behind_source")
            );
            let e = rget(m, "last_error", "last_sql_error");
            if !e.is_empty() {
                println!("  last error: {}", truncate(e, 120));
            }
        }
        None => println!("role: not a replica"),
    }
    match binlog.first() {
        Some(r) => println!(
            "binary log: {} at position {}",
            r[0],
            r.get(1).cloned().unwrap_or_default()
        ),
        None => println!("binary log: off or not visible to this account"),
    }
    println!(
        "attached replicas: {}",
        if replicas.is_empty() {
            "none".to_string()
        } else {
            replicas
                .iter()
                .map(|r| r[1].clone())
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    Ok(0)
}

// -------------------------------------------------- sizes, indexes, users ------

const SYSTEM_SCHEMAS: &str = "'mysql','information_schema','performance_schema','sys'";

fn cmd_sizes(cfg: &Cfg, a: &Args) -> R {
    let n = a.num("n", 20)?;
    if a.flag("tables") || a.val("db").is_some() {
        let filter = match a.val("db") {
            Some(d) if valid_ident(d) => format!("table_schema = {}", sql_str(d)),
            Some(_) => return Err("not a valid database name".into()),
            None => format!("table_schema NOT IN ({SYSTEM_SCHEMAS})"),
        };
        let rows = cfg.query(&format!("SELECT CONCAT(table_schema,'.',table_name), COALESCE(data_length,0)+COALESCE(index_length,0), COALESCE(data_length,0), COALESCE(index_length,0), COALESCE(table_rows,0) \
            FROM information_schema.tables WHERE {filter} AND table_type='BASE TABLE' ORDER BY 2 DESC LIMIT {n}"))?;
        if a.flag("json") {
            emit_rows(
                &[
                    "table",
                    "total_bytes",
                    "data_bytes",
                    "index_bytes",
                    "estimated_rows",
                ],
                &rows,
                true,
            );
        } else {
            let t: Vec<Vec<String>> = rows
                .iter()
                .map(|r| {
                    vec![
                        r[0].clone(),
                        human_bytes(num(&r[1])),
                        human_bytes(num(&r[2])),
                        human_bytes(num(&r[3])),
                        r[4].clone(),
                    ]
                })
                .collect();
            print!(
                "{}",
                table(&["TABLE", "TOTAL", "DATA", "INDEXES", "ROWS (EST)"], &t)
            );
        }
        return Ok(0);
    }
    let rows = cfg.query(&format!("SELECT table_schema, SUM(COALESCE(data_length,0)+COALESCE(index_length,0)), COUNT(*) FROM information_schema.tables GROUP BY table_schema ORDER BY 2 DESC LIMIT {n}"))?;
    if a.flag("json") {
        emit_rows(&["database", "bytes", "tables"], &rows, true);
    } else {
        let t: Vec<Vec<String>> = rows
            .iter()
            .map(|r| vec![r[0].clone(), human_bytes(num(&r[1])), r[2].clone()])
            .collect();
        print!("{}", table(&["DATABASE", "SIZE", "TABLES"], &t));
    }
    Ok(0)
}

/// Pairs `(redundant index, covering index)` among `(name, columns, unique)` of one table.
fn redundant(indexes: &[(String, Vec<String>, bool)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, (n1, c1, u1)) in indexes.iter().enumerate() {
        for (j, (n2, c2, _)) in indexes.iter().enumerate() {
            if i == j || *u1 && c1 != c2 {
                continue;
            }
            let covers = c2.len() > c1.len() && c2[..c1.len()] == c1[..];
            let same = c1 == c2 && (j < i || indexes[j].2 && !*u1);
            if (covers || same) && !(*u1 && c1 == c2) && n1 != "PRIMARY" {
                out.push((n1.clone(), n2.clone()));
                break;
            }
        }
    }
    out
}

fn cmd_indexes(cfg: &Cfg, a: &Args) -> R {
    let n = a.num("n", 20)? as usize;
    let filter = match a.val("db") {
        Some(d) if valid_ident(d) => format!("table_schema = {}", sql_str(d)),
        Some(_) => return Err("not a valid database name".into()),
        None => format!("table_schema NOT IN ({SYSTEM_SCHEMAS})"),
    };
    let rows = cfg.query(&format!("SELECT table_schema, table_name, index_name, non_unique, GROUP_CONCAT(column_name ORDER BY seq_in_index SEPARATOR ',') FROM information_schema.statistics \
        WHERE {filter} AND index_type <> 'FULLTEXT' AND index_type <> 'SPATIAL' GROUP BY table_schema, table_name, index_name, non_unique ORDER BY 1,2,3"))?;
    let mut tables: BTreeMap<String, Vec<(String, Vec<String>, bool)>> = BTreeMap::new();
    for r in &rows {
        tables
            .entry(format!("{}.{}", r[0], r[1]))
            .or_default()
            .push((
                r[2].clone(),
                r[4].split(',').map(|s| s.to_string()).collect(),
                r[3] == "0",
            ));
    }
    let mut red: Vec<Vec<String>> = Vec::new();
    for (t, idx) in &tables {
        for (a1, b1) in redundant(idx) {
            red.push(vec![t.clone(), a1, b1]);
        }
    }
    let unused = cfg.query(&format!("SELECT object_schema, object_name, index_name FROM sys.schema_unused_indexes WHERE object_schema NOT IN ({SYSTEM_SCHEMAS}) LIMIT {n}")).ok();
    if a.flag("json") {
        print_json(
            &json!({"redundant": red.iter().map(|r| json!({"table": r[0], "index": r[1], "covered_by": r[2]})).collect::<Vec<_>>(),
            "unused": unused.as_ref().map(|u| u.iter().map(|r| json!({"schema": r[0], "table": r[1], "index": r[2]})).collect::<Vec<_>>())}),
        );
        return Ok(0);
    }
    println!("redundant indexes (the first is a prefix of, or a duplicate of, the second):");
    if red.is_empty() {
        println!("  none");
    } else {
        print!(
            "{}",
            table(
                &["TABLE", "INDEX", "COVERED BY"],
                &red.iter().take(n).cloned().collect::<Vec<_>>()
            )
        );
    }
    println!("\nunused indexes since the server started:");
    match unused {
        Some(u) if u.is_empty() => println!("  none"),
        Some(u) => print!("{}", table(&["SCHEMA", "TABLE", "INDEX"], &u)),
        None => {
            println!("  not available (needs performance_schema and the sys schema, MySQL 5.7+)")
        }
    }
    Ok(0)
}

fn cmd_users(cfg: &Cfg, a: &Args) -> R {
    let rows = cfg.query("SELECT user, host, plugin, account_locked, password_expired, Super_priv FROM mysql.user ORDER BY user, host")
        .or_else(|_| cfg.query("SELECT user, host, plugin, 'N', 'N', Super_priv FROM mysql.user ORDER BY user, host"))?;
    if a.flag("json") {
        let v: Vec<_> = rows.iter().map(|r| json!({"user": r[0], "host": r[1], "plugin": r[2], "locked": r[3] == "Y", "password_expired": r[4] == "Y", "super": r[5] == "Y"})).collect();
        print_json(&json!(v));
        return Ok(0);
    }
    let t: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                r[0].clone(),
                r[1].clone(),
                r[2].clone(),
                if r[3] == "Y" {
                    "locked".into()
                } else {
                    String::new()
                },
                if r[4] == "Y" {
                    "expired".into()
                } else {
                    String::new()
                },
                if r[5] == "Y" {
                    "SUPER".into()
                } else {
                    String::new()
                },
            ]
        })
        .collect();
    print!(
        "{}",
        table(
            &["USER", "HOST", "PLUGIN", "LOCKED", "PASSWORD", "PRIVILEGE"],
            &t
        )
    );
    let anon = rows.iter().filter(|r| r[0].is_empty()).count();
    let wide = rows.iter().filter(|r| r[1] == "%" && r[5] == "Y").count();
    if anon > 0 {
        println!("\nnote: {anon} anonymous account(s): remove them unless you need them");
    }
    if wide > 0 {
        println!("note: {wide} SUPER account(s) can connect from any host (%)");
    }
    Ok(0)
}

// ------------------------------------------------------------------ logs ------

fn log_file(cfg: &Cfg) -> Option<PathBuf> {
    if let Some(p) = env_opt("MYDB_LOG") {
        return Some(PathBuf::from(p));
    }
    if let Ok(v) = cfg.scalar("SELECT @@GLOBAL.log_error") {
        let p = PathBuf::from(&v);
        if v.starts_with('/') && p.is_file() {
            return Some(p);
        }
    }
    let mut cands: Vec<PathBuf> = [
        "/var/log/mysql/error.log",
        "/var/log/mysqld.log",
        "/var/log/mariadb/mariadb.log",
        "/var/log/mysql/mysqld.log",
        "/var/log/mysql.err",
    ]
    .iter()
    .map(PathBuf::from)
    .filter(|p| p.is_file())
    .collect();
    for base in ["/opt/homebrew/var/mysql", "/usr/local/var/mysql"] {
        if let Ok(rd) = fs::read_dir(base) {
            cands.extend(
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "err")),
            );
        }
    }
    cands.sort_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    cands.pop()
}

fn cmd_logs(cfg: &Cfg, a: &Args) -> R {
    let n = a.num("n", 50)? as usize;
    let wide = a.flag("errors") || a.val("grep").is_some() || a.flag("summary");
    let lines: Vec<String> = match log_file(cfg) {
        Some(p) => tail_file(&p, if wide { 20000 } else { n })?,
        None => {
            let svc = detect_service()?;
            if svc.kind != Kind::Systemd {
                return Err(
                    "no log file found (the server may log to the journal or stderr): set MYDB_LOG"
                        .into(),
                );
            }
            let o = run(
                "journalctl",
                &strs(&["-u", &svc.unit, "-n", "5000", "--no-pager", "-o", "cat"]),
                &[],
                Duration::from_secs(20),
                None,
            );
            if !o.ok() {
                return Err(format!("journalctl: {}", o.msg()));
            }
            o.stdout.lines().map(|s| s.to_string()).collect()
        }
    };
    if a.flag("summary") {
        let (mut err, mut warn, mut denied, mut crash) = (0, 0, 0, 0);
        let mut msgs: BTreeMap<String, usize> = BTreeMap::new();
        for l in &lines {
            if l.contains("[ERROR]") {
                err += 1;
                if let Some(i) = l.find("[ERROR]") {
                    *msgs.entry(truncate(&l[i..], 90)).or_default() += 1;
                }
            } else if l.contains("[Warning]") {
                warn += 1;
            }
            if l.contains("Access denied") {
                denied += 1;
            }
            if l.contains("crashed")
                || l.contains("mysqld got signal")
                || l.contains("InnoDB: Assertion")
            {
                crash += 1;
            }
        }
        println!("last {} log lines: {err} errors, {warn} warnings, {denied} access denied, {crash} crash signs", lines.len());
        let mut top: Vec<_> = msgs.into_iter().collect();
        top.sort_by_key(|y| std::cmp::Reverse(y.1));
        for (m, c) in top.into_iter().take(5) {
            println!("  {c:>5}  {m}");
        }
        return Ok(0);
    }
    let pat = a.val("grep").map(|s| s.to_lowercase());
    let sel: Vec<&String> = lines
        .iter()
        .filter(|l| {
            (!a.flag("errors")
                || l.contains("[ERROR]")
                || l.contains("[Warning]")
                || l.contains("ERROR"))
                && pat
                    .as_ref()
                    .map_or(true, |p| l.to_lowercase().contains(p.as_str()))
        })
        .collect();
    for l in &sel[sel.len().saturating_sub(n)..] {
        println!("{l}");
    }
    Ok(0)
}

// --------------------------------------------------------------- backups ------

fn backup_dir_path(a: &Args) -> PathBuf {
    if let Some(d) = a.val("dir") {
        return PathBuf::from(d);
    }
    if let Some(d) = env_opt("MYDB_BACKUP_DIR") {
        return PathBuf::from(d);
    }
    if is_root() {
        PathBuf::from("/var/backups/mysql")
    } else {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join("mysql-backups")
    }
}

fn cmd_backup(cfg: &Cfg, a: &Args) -> R {
    let all = a.flag("all");
    let db = a.pos(1);
    if all == db.is_some() {
        return Err("usage: mydb backup DB | --all [--dir DIR] [--dry-run]".into());
    }
    if let Some(d) = db {
        if !valid_ident(d) {
            return Err("not a valid database name".into());
        }
    }
    let dir = backup_dir_path(a);
    if !valid_path(&dir.display().to_string()) {
        return Err("invalid backup directory".into());
    }
    let file = dir.join(format!("{}-{}.sql", db.unwrap_or("all"), stamp(now_secs())));
    let bin = find_my_tool(&["mysqldump", "mariadb-dump"], "MYDB_MYSQLDUMP")
        .ok_or("mysqldump not found (set MYDB_MYSQLDUMP)")?;
    let mut args = strs(&[
        "--single-transaction",
        "--routines",
        "--events",
        "--triggers",
        &format!("--result-file={}", file.display()),
    ]);
    match db {
        Some(d) => args.push(d.to_string()),
        None => args.push("--all-databases".into()),
    }
    println!("{} {}", bin.display(), args.join(" "));
    if a.flag("dry-run") {
        println!("dry run: nothing written");
        return Ok(0);
    }
    make_dir(&dir, false)?;
    if file.exists() {
        return Err(format!("{} exists already", file.display()));
    }
    let o = cfg.client(&bin, args, 6 * 3600, None);
    if !o.ok() {
        let _ = fs::remove_file(&file);
        return Err(format!("mysqldump failed: {}", o.msg()));
    }
    let size = fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    println!("wrote {} ({})", file.display(), human_bytes(size as f64));
    Ok(0)
}

fn cmd_backups(a: &Args) -> R {
    let dir = backup_dir_path(a);
    let mut rows = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        let mut v: Vec<_> = rd.flatten().filter(|e| e.path().is_file()).collect();
        v.sort_by_key(|e| e.file_name());
        for e in v {
            let m = e.metadata().ok();
            let secs = m
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            rows.push(vec![
                e.file_name().to_string_lossy().to_string(),
                m.map(|m| m.len().to_string()).unwrap_or_default(),
                stamp(secs),
            ]);
        }
    }
    if rows.is_empty() && !a.flag("json") {
        println!("no backups in {}", dir.display());
        return Ok(0);
    }
    if a.flag("json") {
        emit_rows(&["file", "bytes", "modified"], &rows, true);
    } else {
        println!("{}", dir.display());
        let t: Vec<Vec<String>> = rows
            .iter()
            .map(|r| vec![r[0].clone(), human_bytes(num(&r[1])), r[2].clone()])
            .collect();
        print!("{}", table(&["FILE", "SIZE", "WHEN (UTC)"], &t));
    }
    Ok(0)
}

fn cmd_restore(cfg: &Cfg, a: &Args) -> R {
    let file = a
        .pos(1)
        .ok_or("usage: mydb restore FILE [--db NAME] [--create] [--yes] [--dry-run]")?;
    if !valid_path(file) || !Path::new(file).is_file() {
        return Err(format!("{file}: no such backup file"));
    }
    let db = a.val("db");
    if let Some(d) = db {
        if !valid_ident(d) {
            return Err("not a valid database name".into());
        }
    }
    let head = fs::read(file)
        .map(|b| String::from_utf8_lossy(&b[..b.len().min(4 << 20)]).to_string())
        .unwrap_or_default();
    let drops = head.contains("DROP TABLE IF EXISTS") || head.contains("DROP DATABASE");
    let bin = cfg.mysql()?;
    println!(
        "{} < {file}{}",
        bin.display(),
        db.map(|d| format!("   (into database {d})"))
            .unwrap_or_default()
    );
    if a.flag("dry-run") {
        println!(
            "dry run: nothing restored{}",
            if drops {
                " (this dump drops and recreates existing tables)"
            } else {
                ""
            }
        );
        return Ok(0);
    }
    if !confirm(
        &format!(
            "Restore {file}{}?",
            db.map(|d| format!(" into {d}")).unwrap_or_default()
        ),
        a.flag("yes"),
    ) {
        return Ok(1);
    }
    if drops
        && !confirm_typed(
            "This dump drops and recreates tables that already exist.",
            "DROP",
        )
    {
        return Err("not confirmed".into());
    }
    if let (Some(d), true) = (db, a.flag("create")) {
        cfg.query_db(&format!("CREATE DATABASE IF NOT EXISTS `{d}`"), false, None)?;
    }
    let mut args = strs(&[&format!("--connect-timeout={}", cfg.timeout)]);
    if let Some(d) = db {
        args.extend(strs(&["-D", d]));
    }
    let o = cfg.client(&bin, args, 6 * 3600, Some(Path::new(file)));
    if !o.ok() {
        return Err(format!("restore failed: {}", o.msg()));
    }
    println!("restored {file}");
    Ok(0)
}

fn cmd_version(cfg: &Cfg) -> R {
    println!("mydb {VERSION} (IntentShell mysql module)");
    match cfg.scalar("SELECT VERSION()") {
        Ok(v) => println!("server {v}"),
        Err(e) => println!("server: not reachable ({e})"),
    }
    Ok(0)
}

fn help() -> String {
    "mydb: manage and inspect MySQL and MariaDB\n\n\
     service    mydb status | start | stop | restart              [--dry-run] [--yes]\n\
     checks     mydb check | health [--strict]                    [--json]\n\
     activity   mydb perf [--sample N] [--top N] | queries [--min-secs N] [--all] [--no-text] | locks | kill ID [--terminate]\n\
     data       mydb replication | sizes [--tables] [--db DB] | indexes [--db DB] | users\n\
     config     mydb config show | get KEY | set KEY VALUE | unset KEY | backups | restore ID|latest\n\
     logs       mydb logs [-n N] [--errors] [--grep TEXT] [--summary]\n\
     backups    mydb backup DB|--all [--dir DIR] | backups | restore FILE [--db NAME] [--create]\n\n\
     Connection: MYDB_HOST MYDB_PORT MYDB_USER MYDB_SOCKET MYDB_PASSWORD(_FILE) MYDB_SSL_CA, or ~/.my.cnf.\n\
     MYDB_AS=root runs the clients as that OS user through sudo (socket authentication).\n\
     Reports take --json. Full reference: docs/src/mysql.md\n"
        .to_string()
}

fn real_main() -> R {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().map(|s| s.as_str()) == Some("--ish-manifest") {
        print!("{}{CONNECTION}", manifest(DESCRIPTION, VERSION, &["mydb"]));
        return Ok(0);
    }
    let args = if raw.first().map(|s| s.as_str()) == Some("mydb") {
        &raw[1..]
    } else {
        &raw[..]
    };
    let a = Args::parse(
        args,
        &["sample", "top", "n", "min-secs", "db", "dir", "grep"],
    )?;
    let cmd = a.pos(0).unwrap_or("help");
    if matches!(cmd, "help" | "-h" | "--help") || a.flag("help") {
        print!("{}", help());
        return Ok(0);
    }
    let cfg = Cfg::load()?;
    match cmd {
        "status" => cmd_status(&cfg, &a),
        "start" | "stop" | "restart" => cmd_service(&cfg, cmd, &a),
        "check" | "test" => cmd_check(&cfg, &a),
        "health" => cmd_health(&cfg, &a),
        "perf" => cmd_perf(&cfg, &a),
        "queries" | "ops" => cmd_queries(&cfg, &a),
        "locks" => cmd_locks(&cfg, &a),
        "kill" => cmd_kill(&cfg, &a),
        "replication" | "repl" => cmd_replication(&cfg, &a),
        "sizes" | "dbs" => cmd_sizes(&cfg, &a),
        "indexes" => cmd_indexes(&cfg, &a),
        "users" => cmd_users(&cfg, &a),
        "config" => cmd_config(&cfg, &a),
        "logs" => cmd_logs(&cfg, &a),
        "backup" => cmd_backup(&cfg, &a),
        "backups" => cmd_backups(&a),
        "restore" => cmd_restore(&cfg, &a),
        "version" => cmd_version(&cfg),
        other => Err(format!("unknown command '{other}' (try `mydb help`)")),
    }
}

fn main() {
    match real_main() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("mydb: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ix(n: &str, cols: &[&str], unique: bool) -> (String, Vec<String>, bool) {
        (
            n.to_string(),
            cols.iter().map(|s| s.to_string()).collect(),
            unique,
        )
    }

    #[test]
    fn finds_prefix_and_duplicate_indexes() {
        let t = vec![
            ix("PRIMARY", &["id"], true),
            ix("a", &["x"], false),
            ix("ab", &["x", "y"], false),
            ix("a2", &["x"], false),
        ];
        let r = redundant(&t);
        assert!(r.contains(&("a".into(), "ab".into())), "{r:?}");
        assert!(!r.iter().any(|(i, _)| i == "PRIMARY" || i == "ab"), "{r:?}");
    }

    #[test]
    fn lint_checks_mysqld_section_only() {
        assert!(conf_lint(
            "[mysqld]\nport = 3306\nmax_connections=100\ninnodb_buffer_pool_size = 1G\n"
        )
        .is_empty());
        assert_eq!(conf_lint("[mysqld]\nport = 70000\n").len(), 1);
        assert_eq!(
            conf_lint("[mysqld]\ninnodb_buffer_pool_size = lots\n").len(),
            1
        );
        assert_eq!(conf_lint("port = 3306\n").len(), 1);
        assert!(conf_lint("[client]\nport = 70000\n").is_empty());
        assert_eq!(conf_lint("[mysqld\n").len(), 1);
    }

    #[test]
    fn sizes_are_recognised() {
        assert!(size_ok("512M") && size_ok("1073741824") && !size_ok("big") && !size_ok(""));
    }
}
