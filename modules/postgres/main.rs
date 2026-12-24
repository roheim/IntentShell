//! The `postgres` module for IntentShell: a native (binary) module that adds the
//! `pgdb` command. It manages and inspects PostgreSQL: service control, safe
//! configuration changes, health and performance checks, slow and blocking
//! sessions, replication, sizes, indexes, roles, logs and backups.
//!
//! Everything that asks the database runs `psql` (read-only unless a command
//! changes something), steered by environment variables so passwords never
//! appear in a process list. See `docs/src/postgres.md`.

#[path = "../dbcommon/lib.rs"]
mod common;

use common::*;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const VERSION: &str = "0.8.0";
/// Named connections (see `intentshell::connections`).
const CONNECTION: &str = "\
connection: postgres host=PGDB_HOST hostaddr=PGHOSTADDR port=PGDB_PORT user=PGDB_USER database=PGDB_DB sslmode=PGDB_SSLMODE sslrootcert=PGDB_SSLROOTCERT password=PGDB_PASSWORD
connection-unset: PGDB_PASSWORD_FILE PGHOST PGHOSTADDR PGPORT PGUSER PGDATABASE PGPASSWORD PGSERVICE PGSSLMODE PGSSLROOTCERT
";

const DESCRIPTION: &str = "Manage PostgreSQL: service control, safe config changes, health, performance, sessions, locks, replication, sizes, indexes, roles, logs, backups";

type R = Result<i32, String>;

// ------------------------------------------------------------- settings ------

struct Cfg {
    psql: Option<PathBuf>,
    as_user: Option<String>,
    sudo: bool,
    conn_env: Env,
}

fn pg_bin_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for d in children_desc("/usr/lib/postgresql") {
        v.push(d.join("bin"));
    }
    for d in children_desc("/usr") {
        if d.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("pgsql-"))
        {
            v.push(d.join("bin"));
        }
    }
    for base in ["/opt/homebrew/opt", "/usr/local/opt"] {
        for d in children_desc(base) {
            if d.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("postgresql"))
            {
                v.push(d.join("bin"));
            }
        }
    }
    v.push(PathBuf::from(
        "/Applications/Postgres.app/Contents/Versions/latest/bin",
    ));
    v.push(PathBuf::from("/opt/homebrew/bin"));
    v.push(PathBuf::from("/usr/local/bin"));
    v
}

fn find_pg_tool(name: &str, over: &str) -> Option<PathBuf> {
    find_tool(name, over, &pg_bin_dirs())
}

impl Cfg {
    fn load() -> Result<Cfg, String> {
        let mut env: Env = vec![("PGAPPNAME".into(), "ish-pgdb".into())];
        let timeout: u64 = env_or("PGDB_TIMEOUT", "4")
            .parse()
            .map_err(|_| "PGDB_TIMEOUT must be a number of seconds".to_string())?;
        env.push(("PGCONNECT_TIMEOUT".into(), timeout.to_string()));
        for (ours, theirs) in [
            ("PGDB_HOST", "PGHOST"),
            ("PGDB_PORT", "PGPORT"),
            ("PGDB_USER", "PGUSER"),
            ("PGDB_DB", "PGDATABASE"),
            ("PGDB_SSLMODE", "PGSSLMODE"),
            ("PGDB_SSLROOTCERT", "PGSSLROOTCERT"),
        ] {
            if let Some(v) = env_opt(ours) {
                env.push((theirs.into(), v));
            }
        }
        if let Some(p) = env_opt("PGDB_PASSWORD") {
            env.push(("PGPASSWORD".into(), p));
        } else if let Some(f) = env_opt("PGDB_PASSWORD_FILE") {
            let t = fs::read_to_string(&f).map_err(|e| format!("PGDB_PASSWORD_FILE {f}: {e}"))?;
            env.push((
                "PGPASSWORD".into(),
                t.trim_end_matches(['\n', '\r']).to_string(),
            ));
        }
        if !env.iter().any(|(k, _)| k == "PGDATABASE") && std::env::var("PGDATABASE").is_err() {
            env.push(("PGDATABASE".into(), "postgres".into()));
        }
        let as_user = env_opt("PGDB_AS");
        if let Some(u) = &as_user {
            if !valid_ident(u) {
                return Err("PGDB_AS is not a valid user name".into());
            }
        }
        let kind = Kind::detect();
        Ok(Cfg {
            psql: find_pg_tool("psql", "PGDB_PSQL"),
            as_user,
            sudo: use_sudo(&env_or("PGDB_SUDO", ""), kind == Kind::Brew),
            conn_env: env,
        })
    }

    /// Run a PostgreSQL client program with the connection environment.
    fn client(&self, prog: &Path, args: Vec<String>, ro: bool, db: Option<&str>, secs: u64) -> Out {
        let mut env = self.conn_env.clone();
        if let Some(d) = db {
            env.retain(|(k, _)| k != "PGDATABASE");
            env.push(("PGDATABASE".into(), d.to_string()));
        }
        if ro {
            env.push((
                "PGOPTIONS".into(),
                format!(
                    "-c default_transaction_read_only=on -c statement_timeout={}",
                    secs.min(60) * 1000
                ),
            ));
        }
        match &self.as_user {
            Some(u) => {
                env.retain(|(k, _)| k != "PGPASSWORD");
                let mut a = vec![
                    "-n".to_string(),
                    "-u".to_string(),
                    u.clone(),
                    "env".to_string(),
                ];
                for (k, v) in &env {
                    a.push(format!("{k}={v}"));
                }
                a.push(prog.display().to_string());
                a.extend(args);
                run("sudo", &a, &[], Duration::from_secs(secs), None)
            }
            None => run(
                &prog.display().to_string(),
                &args,
                &env,
                Duration::from_secs(secs),
                None,
            ),
        }
    }

    fn psql(&self) -> Result<&PathBuf, String> {
        self.psql.as_ref().ok_or_else(|| {
            "psql not found (install the PostgreSQL client, or set PGDB_PSQL)".to_string()
        })
    }

    /// Run SQL; rows of tab-separated fields. `ro` makes the session read-only.
    fn query_db(&self, sql: &str, ro: bool, db: Option<&str>) -> Result<Vec<Vec<String>>, String> {
        let psql = self.psql()?;
        let args = strs(&[
            "-X",
            "-q",
            "-A",
            "-t",
            "-F",
            "\t",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            sql,
        ]);
        let o = self.client(psql, args, ro, db, 30);
        if !o.ok() {
            let m = o.msg();
            return Err(m
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("psql failed")
                .to_string());
        }
        Ok(o.stdout
            .lines()
            .map(|l| l.split('\t').map(|s| s.to_string()).collect())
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
}

// ------------------------------------------------------------- service ------

struct Service {
    kind: Kind,
    unit: String,
    brew: String,
}

fn detect_service() -> Result<Service, String> {
    let kind = match env_opt("PGDB_SERVICE") {
        Some(s) => Kind::parse(&s).ok_or("PGDB_SERVICE must be systemd, brew or direct")?,
        None => Kind::detect(),
    };
    let mut unit = env_or("PGDB_UNIT", "");
    if unit.is_empty() && kind == Kind::Systemd {
        unit = "postgresql".into();
        if !systemd_has_unit("postgresql") {
            let o = run(
                "systemctl",
                &strs(&[
                    "list-unit-files",
                    "postgresql*.service",
                    "--no-legend",
                    "--no-pager",
                ]),
                &[],
                Duration::from_secs(10),
                None,
            );
            let mut names: Vec<String> = o
                .stdout
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .filter(|n| !n.contains('@'))
                .map(|n| n.trim_end_matches(".service").to_string())
                .collect();
            names.sort();
            if let Some(n) = names.pop() {
                unit = n;
            }
        }
    }
    if unit.is_empty() {
        unit = "postgresql".into();
    }
    let mut brew = env_or("PGDB_BREW", "");
    if brew.is_empty() {
        brew = "postgresql".into();
        if kind == Kind::Brew {
            let o = run(
                "brew",
                &strs(&["services", "list"]),
                &[],
                Duration::from_secs(20),
                None,
            );
            if let Some(n) = pick_brew(&o.stdout, &["postgresql"]) {
                brew = n;
            }
        }
    }
    Ok(Service { kind, unit, brew })
}

// ----------------------------------------------------------- configuration ------

fn conf_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for ver in children_desc("/etc/postgresql") {
        for cl in children_desc(&ver.display().to_string()) {
            v.push(cl.join("postgresql.conf"));
        }
    }
    v.push("/var/lib/pgsql/data/postgresql.conf".into());
    for d in children_desc("/var/lib/pgsql") {
        v.push(d.join("data/postgresql.conf"));
    }
    v.push("/var/lib/postgresql/data/postgresql.conf".into());
    for base in ["/opt/homebrew/var", "/usr/local/var"] {
        for d in children_desc(base) {
            if d.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("postgres"))
            {
                v.push(d.join("postgresql.conf"));
            }
        }
    }
    v
}

fn conf_path(cfg: &Cfg) -> Result<PathBuf, String> {
    if let Some(p) = env_opt("PGDB_CONF") {
        return Ok(PathBuf::from(p));
    }
    if let Some(p) = conf_candidates().into_iter().find(|p| p.is_file()) {
        return Ok(p);
    }
    if let Ok(p) = cfg.scalar("SHOW config_file") {
        if !p.is_empty() {
            return Ok(PathBuf::from(p));
        }
    }
    Err("no postgresql.conf found: set PGDB_CONF".into())
}

const RESTART_PARAMS: &[&str] = &[
    "shared_buffers",
    "max_connections",
    "port",
    "listen_addresses",
    "unix_socket_directories",
    "wal_level",
    "max_wal_senders",
    "max_replication_slots",
    "max_worker_processes",
    "shared_preload_libraries",
    "archive_mode",
    "huge_pages",
    "max_prepared_transactions",
    "track_commit_timestamp",
    "wal_buffers",
    "max_locks_per_transaction",
    "hot_standby",
    "data_directory",
    "hba_file",
    "ident_file",
    "logging_collector",
    "ssl_ciphers",
];

fn render_value(v: &str) -> String {
    let bare = {
        let t = v.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let unit = &v[t.len()..];
        let num = !t.is_empty()
            && t.chars().all(|c| c.is_ascii_digit() || c == '.')
            && t.matches('.').count() <= 1;
        (num && [
            "", "B", "kB", "MB", "GB", "TB", "us", "ms", "s", "min", "h", "d",
        ]
        .contains(&unit))
            || ["on", "off", "true", "false", "yes", "no"].contains(&v.to_lowercase().as_str())
    };
    if bare {
        v.to_string()
    } else {
        format!("'{}'", v.replace('\'', "''"))
    }
}

/// Findings about the text of a configuration file.
fn conf_lint(text: &str) -> Vec<(Level, String)> {
    let mut out = Vec::new();
    for (n, l) in text.lines().enumerate() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.matches('\'').count() % 2 == 1 && !t.contains("''") {
            out.push((
                Level::Fail,
                format!("line {}: unterminated quote: {}", n + 1, truncate(t, 60)),
            ));
            continue;
        }
        match parse_assignment(l, false) {
            None => out.push((
                Level::Fail,
                format!("line {}: cannot read: {}", n + 1, truncate(t, 60)),
            )),
            Some((k, v)) => {
                let mut bad =
                    |msg: &str| out.push((Level::Fail, format!("line {}: {k}: {msg}", n + 1)));
                match k.as_str() {
                    "port" if v.parse::<u32>().map_or(true, |p| p == 0 || p > 65535) => {
                        bad("must be a port number (1-65535)")
                    }
                    "max_connections" if v.parse::<u32>().map_or(true, |p| p == 0) => {
                        bad("must be a positive number")
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

/// Lint plus `postgres -C` on the file, when the binary is there.
fn conf_check(cfg: &Cfg, path: &Path) -> Vec<(Level, String)> {
    let text = match read_file(path, cfg.sudo) {
        Ok(t) => t,
        Err(e) => return vec![(Level::Fail, format!("cannot read configuration: {e}"))],
    };
    let mut out = conf_lint(&text);
    if out.iter().any(|(l, _)| *l == Level::Fail) {
        return out;
    }
    match find_pg_tool("postgres", "PGDB_POSTGRES") {
        None => out.push((
            Level::Warn,
            "postgres binary not found: syntax checked by this module only".into(),
        )),
        Some(bin) => {
            let mut a = strs(&[
                "-C",
                "max_connections",
                "-c",
                &format!("config_file={}", path.display()),
            ]);
            // `postgres -C` needs the data directory; the configuration file
            // usually sits inside it and does not name it.
            let data = env_opt("PGDB_DATA")
                .or_else(|| conf_get(&text, None, "data_directory", false))
                .or_else(|| {
                    path.parent()
                        .filter(|d| d.join("PG_VERSION").is_file())
                        .map(|d| d.display().to_string())
                });
            if let Some(d) = data {
                a.insert(0, "-D".into());
                a.insert(1, d);
            }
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
            let hard = [
                "syntax error",
                "invalid value",
                "unrecognized configuration parameter",
                "invalid unit",
                "parameter \"",
            ];
            if o.ok() {
                out.push((Level::Ok, "postgres accepts the configuration".into()));
            } else if hard.iter().any(|h| m.contains(h)) {
                out.push((
                    Level::Fail,
                    format!(
                        "postgres rejects the configuration: {}",
                        m.lines().next().unwrap_or("")
                    ),
                ));
            } else {
                out.push((
                    Level::Warn,
                    format!(
                        "could not validate with postgres: {}",
                        m.lines().next().unwrap_or("")
                    ),
                ));
            }
        }
    }
    if out.iter().all(|(l, _)| *l == Level::Ok) || out.is_empty() {
        out.insert(0, (Level::Ok, "configuration syntax is fine".into()));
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
            for l in t.lines() {
                if parse_assignment(l, false).is_some() {
                    println!("{}", redact_conf(l, false));
                }
            }
            Ok(0)
        }
        "get" => {
            let key = a
                .pos(2)
                .ok_or("usage: pgdb config get KEY")?
                .to_ascii_lowercase();
            if !valid_ident(&key) {
                return Err("not a valid setting name".into());
            }
            let t = read_file(&path, cfg.sudo)?;
            let file = conf_get(&t, None, &key, false);
            let secret = is_secret_key(&key);
            let show = |v: &str| {
                if secret {
                    "***".to_string()
                } else {
                    v.to_string()
                }
            };
            println!(
                "file:    {}",
                file.as_deref()
                    .map(show)
                    .unwrap_or_else(|| "(not set, default)".into())
            );
            if !secret {
                if let Ok(rows) = cfg.query(&format!("SELECT setting, coalesce(unit,''), context, pending_restart FROM pg_settings WHERE name = {}", sql_str(&key))) {
                    if let Some(r) = rows.first() {
                        println!("running: {}{}   (context: {}{})", r[0], r[1], r[2], if r.get(3).is_some_and(|p| p == "t") { ", RESTART PENDING" } else { "" });
                    }
                }
            }
            Ok(0)
        }
        "set" | "unset" => {
            let key = a
                .pos(2)
                .ok_or(format!(
                    "usage: pgdb config {sub} KEY{}",
                    if sub == "set" { " VALUE" } else { "" }
                ))?
                .to_ascii_lowercase();
            if !valid_ident(&key) || key.contains('-') {
                return Err("not a valid setting name".into());
            }
            if is_secret_key(&key) {
                return Err(
                    "refusing to handle a setting that looks like a secret: edit the file yourself"
                        .into(),
                );
            }
            let old = read_file(&path, cfg.sudo)?;
            let (new, what) = if sub == "set" {
                let v = a.pos(3).ok_or("usage: pgdb config set KEY VALUE")?;
                if !valid_conf_value(v) {
                    return Err(
                        "value must be a plain word (no quotes, #, $ or control characters)".into(),
                    );
                }
                (
                    conf_set(&old, None, &key, &render_value(v), false),
                    format!("{key} = {}", render_value(v)),
                )
            } else {
                let (t, n) = conf_unset(&old, None, &key, false);
                if n == 0 {
                    println!("{key} is not set in {}", path.display());
                    return Ok(0);
                }
                (t, format!("remove {key}"))
            };
            println!("{}: {what}", path.display());
            if let Some(auto) = path.parent().map(|p| p.join("postgresql.auto.conf")) {
                if read_file(&auto, cfg.sudo)
                    .ok()
                    .is_some_and(|t| conf_get(&t, None, &key, false).is_some())
                {
                    println!("warning: postgresql.auto.conf (ALTER SYSTEM) also sets {key} and takes precedence");
                }
            }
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
            let restart = RESTART_PARAMS.contains(&key.as_str())
                || cfg
                    .query(&format!(
                        "SELECT context FROM pg_settings WHERE name = {}",
                        sql_str(&key)
                    ))
                    .ok()
                    .and_then(|r| r.first().map(|x| x[0] == "postmaster"))
                    .unwrap_or(false);
            println!(
                "{}",
                if restart {
                    "this setting needs `pgdb restart`"
                } else {
                    "apply it with `pgdb reload`"
                }
            );
            Ok(0)
        }
        "backups" => {
            for b in list_backups(&path) {
                println!("{b}");
            }
            Ok(0)
        }
        "restore" => {
            let id = a.pos(2).ok_or("usage: pgdb config restore ID|latest")?;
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
            Err("usage: pgdb config show|get KEY|set KEY VALUE|unset KEY|backups|restore ID".into())
        }
    }
}

fn cmd_check(cfg: &Cfg, a: &Args) -> R {
    let mut r = Report::default();
    for (n, over) in [
        ("psql", "PGDB_PSQL"),
        ("postgres", "PGDB_POSTGRES"),
        ("pg_dump", "PGDB_PGDUMP"),
        ("pg_restore", "PGDB_PGRESTORE"),
    ] {
        match find_pg_tool(n, over) {
            Some(p) => r.add(Level::Ok, n, format!("{n}: {}", p.display())),
            None => r.add(
                if n == "psql" {
                    Level::Fail
                } else {
                    Level::Warn
                },
                n,
                format!("{n} not found"),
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
                Kind::Direct => "pg_ctl".into(),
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
        print!("{}", r.render("The PostgreSQL setup"));
    }
    Ok(r.exit_code(false))
}

// ---------------------------------------------------------------- status ------

fn cmd_status(cfg: &Cfg, a: &Args) -> R {
    let json = a.flag("json");
    let svc = detect_service()?;
    let q = "SELECT version(), extract(epoch from now()-pg_postmaster_start_time())::bigint, pg_is_in_recovery(), \
        (SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend'), \
        (SELECT setting FROM pg_settings WHERE name='max_connections'), \
        coalesce((SELECT setting FROM pg_settings WHERE name='data_directory'),''), \
        coalesce((SELECT setting FROM pg_settings WHERE name='config_file'),''), \
        (SELECT count(*) FROM pg_database WHERE NOT datistemplate)";
    match cfg.query(q) {
        Ok(rows) => {
            let r = rows.into_iter().next().ok_or("empty answer")?;
            let ver = r[0]
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ");
            let up: u64 = r[1].parse().unwrap_or(0);
            let role = if r[2] == "t" { "standby" } else { "primary" };
            if json {
                print_json(
                    &json!({"running": true, "version": ver, "role": role, "uptime_s": up, "connections": json_scalar(&r[3]), "max_connections": json_scalar(&r[4]),
                    "data_directory": r[5], "config_file": r[6], "databases": json_scalar(&r[7]), "service": svc.kind.name()}),
                );
            } else {
                println!("PostgreSQL is running");
                println!("  version:      {ver}");
                println!("  role:         {role}");
                println!("  uptime:       {}", human_secs(up));
                println!("  connections:  {} of {}", r[3], r[4]);
                println!("  databases:    {}", r[7]);
                if !r[5].is_empty() {
                    println!("  data dir:     {}", r[5]);
                }
                if !r[6].is_empty() {
                    println!("  config file:  {}", r[6]);
                }
            }
            Ok(0)
        }
        Err(e) => {
            let active = match svc.kind {
                Kind::Systemd => Some(systemd_active(&svc.unit)),
                _ => None,
            };
            if json {
                print_json(&json!({"running": false, "service_active": active, "error": e}));
            } else {
                println!("PostgreSQL is not reachable: {e}");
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

// ------------------------------------------------------- start/stop/etc ------

fn check_target(cfg: &Cfg) -> Result<(), String> {
    let managed = conf_path(cfg)
        .ok()
        .and_then(|p| read_file(&p, cfg.sudo).ok())
        .map(|t| {
            conf_get(&t, None, "port", false)
                .and_then(|v| v.trim_matches('\'').parse().ok())
                .unwrap_or(5432)
        });
    let host = env_opt("PGDB_HOST").or_else(|| env_opt("PGHOST"));
    let port = env_opt("PGDB_PORT").or_else(|| env_opt("PGPORT"));
    check_service_target(host.as_deref(), port.as_deref(), managed)
}

fn svc_command(cfg: &Cfg, svc: &Service, act: &str) -> Result<(String, Vec<String>), String> {
    check_target(cfg)?;
    Ok(match svc.kind {
        Kind::Systemd => priv_cmd(cfg.sudo, "systemctl", &strs(&[act, &svc.unit])),
        Kind::Brew => (
            "brew".into(),
            strs(&[
                "services",
                if act == "reload" { "restart" } else { act },
                &svc.brew,
            ]),
        ),
        Kind::Direct => {
            let pgctl =
                find_pg_tool("pg_ctl", "PGDB_PGCTL").ok_or("pg_ctl not found (set PGDB_PGCTL)")?;
            let conf = conf_path(cfg)?;
            let text = read_file(&conf, cfg.sudo).unwrap_or_default();
            let data = env_opt("PGDB_DATA")
                .or_else(|| conf_get(&text, None, "data_directory", false))
                .unwrap_or_else(|| {
                    conf.parent()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                });
            let mut a = strs(&["-D", &data, "-w"]);
            if Path::new(&data) != conf.parent().unwrap_or(Path::new("")) {
                a.extend(strs(&["-o", &format!("-c config_file={}", conf.display())]));
            }
            match act {
                "start" => {
                    a.extend(strs(&["-l", &format!("{data}/ish-pgdb.log"), "start"]));
                }
                "stop" => a.extend(strs(&["-m", "fast", "stop"])),
                _ => a.push(act.to_string()),
            }
            match &cfg.as_user {
                Some(u) => {
                    let mut v = strs(&["-n", "-u", u, &pgctl.display().to_string()]);
                    v.extend(a);
                    ("sudo".into(), v)
                }
                None => (pgctl.display().to_string(), a),
            }
        }
    })
}

fn cmd_service(cfg: &Cfg, act: &str, a: &Args) -> R {
    let svc = detect_service()?;
    let dry = a.flag("dry-run");
    if act == "reload" && cfg.reachable().is_ok() && svc.kind == Kind::Direct {
        // fall through to pg_ctl reload
    }
    if act == "start" || act == "restart" || act == "reload" {
        if let Ok(p) = conf_path(cfg) {
            let bad: Vec<_> = conf_check(cfg, &p)
                .into_iter()
                .filter(|(l, _)| *l == Level::Fail)
                .collect();
            if let Some((_, m)) = bad.first() {
                return Err(format!("refusing to {act}: {m}"));
            }
        }
    }
    let was_up = cfg.reachable().is_ok();
    if act == "start" && was_up {
        println!("PostgreSQL is already running");
        return Ok(0);
    }
    if act == "stop" && !was_up && svc.kind != Kind::Systemd {
        println!("PostgreSQL is not running");
        return Ok(0);
    }
    if (act == "stop" || act == "restart") && was_up {
        let n = cfg.scalar("SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend' AND pid<>pg_backend_pid()").unwrap_or_default();
        let standbys = cfg
            .scalar("SELECT count(*) FROM pg_stat_replication")
            .unwrap_or_default();
        if (n != "0" && !n.is_empty()) || (standbys != "0" && !standbys.is_empty()) {
            let q = format!("{act}: {n} client session(s) and {} standby server(s) will be disconnected. Go ahead?", if standbys.is_empty() { "0" } else { &standbys });
            if !dry && !confirm(&q, a.flag("yes")) {
                return Ok(1);
            }
        }
    }
    let (prog, args) = svc_command(cfg, &svc, act)?;
    println!("{} {}", prog, args.join(" "));
    if dry {
        println!("dry run: nothing changed");
        return Ok(0);
    }
    let o = run(&prog, &args, &[], Duration::from_secs(180), None);
    if !o.ok() {
        return Err(format!("{act} failed: {}", o.msg()));
    }
    let tries: u32 = env_or("PGDB_READY_TRIES", "20").parse().unwrap_or(20);
    let want_up = act != "stop";
    if act != "reload" {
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
                "{act}: the command ran but the server is {} after {tries}s (see `pgdb logs`)",
                if want_up {
                    "not answering"
                } else {
                    "still answering"
                }
            ));
        }
    }
    println!(
        "PostgreSQL {}",
        match act {
            "start" => "started",
            "stop" => "stopped",
            "restart" => "restarted",
            _ => "reloaded",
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
            .find(|(l, _)| *l != Level::Ok)
        {
            Some((l, m)) => r.add(l, "config", m),
            None => r.add(Level::Ok, "config", "configuration check passes".into()),
        }
    }
    let info = cfg.query("SELECT version(), extract(epoch from now()-pg_postmaster_start_time())::bigint, pg_is_in_recovery(), coalesce((SELECT setting FROM pg_settings WHERE name='data_directory'),'')");
    let info = match info {
        Ok(rows) if !rows.is_empty() => rows[0].clone(),
        Ok(_) => return Err("empty answer".into()),
        Err(e) => {
            r.add(Level::Fail, "connect", format!("cannot connect: {e}"));
            return finish_health(&r, a);
        }
    };
    let recovery = info[2] == "t";
    r.add(
        Level::Ok,
        "server",
        format!(
            "{} answers ({}, up {})",
            info[0]
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" "),
            if recovery { "standby" } else { "primary" },
            human_secs(info[1].parse().unwrap_or(0))
        ),
    );

    let sql =
        |r: &mut Report, name: &str, q: &str, f: &dyn Fn(&mut Report, &[Vec<String>])| match cfg
            .query(q)
        {
            Ok(rows) if rows.is_empty() => {}
            Ok(rows) => f(r, &rows),
            Err(e) => r.add(Level::Warn, name, format!("{name}: could not check ({e})")),
        };
    sql(&mut r, "connections", "SELECT (SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend'), current_setting('max_connections')::int, current_setting('superuser_reserved_connections')::int", &|r, rows| {
        let (used, max, res) = (num(&rows[0][0]), num(&rows[0][1]), num(&rows[0][2]));
        let pct = 100.0 * used / (max - res).max(1.0);
        let l = if pct >= 95.0 { Level::Fail } else if pct >= 80.0 { Level::Warn } else { Level::Ok };
        r.add(l, "connections", format!("connections {used} of {} usable ({pct:.0}%)", max - res));
    });
    sql(&mut r, "idle-in-transaction", "SELECT count(*), coalesce(max(extract(epoch from now()-xact_start))::bigint,0) FROM pg_stat_activity WHERE state LIKE 'idle in transaction%'", &|r, rows| {
        let (n, age) = (num(&rows[0][0]), num(&rows[0][1]) as u64);
        if n == 0.0 {
            r.add(Level::Ok, "idle-in-transaction", "no sessions idle in a transaction".into());
        } else {
            let l = if age > 3600 { Level::Fail } else if age > 300 { Level::Warn } else { Level::Ok };
            r.add(l, "idle-in-transaction", format!("{n} session(s) idle in a transaction, the oldest for {} (holds locks and blocks vacuum)", human_secs(age)));
        }
    });
    sql(&mut r, "long-queries", "SELECT count(*) FROM pg_stat_activity WHERE state='active' AND backend_type='client backend' AND pid<>pg_backend_pid() AND now()-query_start > interval '5 minutes'", &|r, rows| {
        let n = num(&rows[0][0]);
        if n > 0.0 {
            r.add(Level::Warn, "long-queries", format!("{n} query(ies) running for over 5 minutes (see `pgdb queries`)"));
        } else {
            r.add(Level::Ok, "long-queries", "no queries running for over 5 minutes".into());
        }
    });
    sql(
        &mut r,
        "blocked",
        "SELECT count(*) FROM pg_stat_activity WHERE cardinality(pg_blocking_pids(pid)) > 0",
        &|r, rows| {
            let n = num(&rows[0][0]);
            if n > 0.0 {
                r.add(
                    Level::Warn,
                    "blocked",
                    format!("{n} session(s) waiting for a lock (see `pgdb locks`)"),
                );
            } else {
                r.add(Level::Ok, "blocked", "no sessions waiting for locks".into());
            }
        },
    );
    sql(&mut r, "cache", "SELECT coalesce(sum(blks_hit),0), coalesce(sum(blks_read),0), coalesce(sum(deadlocks),0) FROM pg_stat_database", &|r, rows| {
        let (hit, read, dl) = (num(&rows[0][0]), num(&rows[0][1]), num(&rows[0][2]));
        if hit + read > 100_000.0 {
            let ratio = 100.0 * hit / (hit + read);
            let l = if ratio < 90.0 { Level::Warn } else { Level::Ok };
            r.add(l, "cache", format!("buffer cache hit ratio {ratio:.1}%"));
        }
        if dl > 0.0 {
            r.add(Level::Warn, "deadlocks", format!("{dl} deadlock(s) since the statistics were reset"));
        }
    });
    sql(&mut r, "wraparound", "SELECT datname, age(datfrozenxid) FROM pg_database WHERE datallowconn ORDER BY 2 DESC LIMIT 1", &|r, rows| {
        if let Some(x) = rows.first() {
            let age = num(&x[1]);
            let l = if age > 1.6e9 { Level::Fail } else if age > 1.0e9 { Level::Warn } else { Level::Ok };
            r.add(l, "wraparound", format!("oldest transaction age {} in {} ({:.0}% of the 2 billion limit)", age as u64, x[0], age / 2.0e7));
        }
    });
    if recovery {
        sql(
            &mut r,
            "replay-lag",
            "SELECT coalesce(extract(epoch from now()-pg_last_xact_replay_timestamp()),0)::bigint",
            &|r, rows| {
                let lag = num(&rows[0][0]) as u64;
                let l = if lag > 300 {
                    Level::Fail
                } else if lag > 30 {
                    Level::Warn
                } else {
                    Level::Ok
                };
                r.add(
                    l,
                    "replay-lag",
                    format!("standby replay delay {lag}s (grows on an idle primary)"),
                );
            },
        );
    } else {
        sql(&mut r, "replication", "SELECT count(*), coalesce(max(pg_wal_lsn_diff(pg_current_wal_lsn(), replay_lsn)),0)::bigint FROM pg_stat_replication", &|r, rows| {
            let (n, lag) = (num(&rows[0][0]), num(&rows[0][1]));
            if n > 0.0 {
                let l = if lag > 1e9 { Level::Fail } else if lag > 1e8 { Level::Warn } else { Level::Ok };
                r.add(l, "replication", format!("{n} standby server(s) attached, worst replay lag {}", human_bytes(lag)));
            }
        });
        sql(
            &mut r,
            "slots",
            "SELECT count(*) FROM pg_replication_slots WHERE NOT active",
            &|r, rows| {
                let n = num(&rows[0][0]);
                if n > 0.0 {
                    r.add(Level::Warn, "slots", format!("{n} inactive replication slot(s): they hold back WAL and fill the disk"));
                }
            },
        );
    }
    sql(&mut r, "bloat", "SELECT schemaname||'.'||relname, n_dead_tup, round(100.0*n_dead_tup/greatest(n_live_tup+n_dead_tup,1)) FROM pg_stat_user_tables WHERE n_dead_tup > 10000 ORDER BY n_dead_tup DESC LIMIT 1", &|r, rows| {
        if let Some(x) = rows.first() {
            let l = if num(&x[2]) > 20.0 { Level::Warn } else { Level::Ok };
            r.add(l, "bloat", format!("{} has {} dead rows ({}%): vacuum may be behind", x[0], x[1], x[2]));
        }
    });
    if !info[3].is_empty() {
        match disk_free(Path::new(&info[3])) {
            Some((total, avail)) if total > 0 => {
                let free = 100.0 * avail as f64 / total as f64;
                let l = if free < 5.0 {
                    Level::Fail
                } else if free < 15.0 {
                    Level::Warn
                } else {
                    Level::Ok
                };
                r.add(
                    l,
                    "disk",
                    format!(
                        "data disk {free:.0}% free ({} of {})",
                        human_bytes(avail as f64),
                        human_bytes(total as f64)
                    ),
                );
            }
            _ => {}
        }
    }
    finish_health(&r, a)
}

fn finish_health(r: &Report, a: &Args) -> R {
    if a.flag("json") {
        print_json(&r.json());
    } else {
        print!("{}", r.render("PostgreSQL"));
    }
    Ok(r.exit_code(a.flag("strict")))
}

// ------------------------------------------------------------------ perf ------

fn counters(cfg: &Cfg) -> Result<Vec<f64>, String> {
    let rows = cfg.query("SELECT coalesce(sum(xact_commit),0), coalesce(sum(xact_rollback),0), coalesce(sum(tup_returned),0), coalesce(sum(tup_fetched),0), coalesce(sum(tup_inserted),0), \
        coalesce(sum(tup_updated),0), coalesce(sum(tup_deleted),0), coalesce(sum(blks_read),0), coalesce(sum(blks_hit),0), coalesce(sum(temp_files),0), coalesce(sum(temp_bytes),0) FROM pg_stat_database")?;
    Ok(rows
        .first()
        .map(|r| r.iter().map(|x| num(x)).collect())
        .unwrap_or_default())
}

fn cmd_perf(cfg: &Cfg, a: &Args) -> R {
    let secs = a.num("sample", 1)?.clamp(1, 60);
    let top = a.num("top", 5)?.clamp(1, 50);
    let c1 = counters(cfg)?;
    std::thread::sleep(Duration::from_secs(secs));
    let c2 = counters(cfg)?;
    if c1.len() < 11 || c2.len() < 11 {
        return Err("could not read pg_stat_database".into());
    }
    let d = |i: usize| (c2[i] - c1[i]).max(0.0) / secs as f64;
    let (reads, hits) = (c2[7], c2[8]);
    let hit = if reads + hits > 0.0 {
        100.0 * hits / (reads + hits)
    } else {
        100.0
    };
    let act = cfg.query("SELECT coalesce(sum((state='active')::int),0), coalesce(sum((state='idle')::int),0), coalesce(sum((state LIKE 'idle in transaction%')::int),0), coalesce(sum((wait_event_type='Lock')::int),0) FROM pg_stat_activity WHERE backend_type='client backend'")?;
    let act = act.first().cloned().unwrap_or_default();
    let stmts = top_statements(cfg, top);
    let seq = cfg.query(&format!("SELECT schemaname||'.'||relname, seq_scan, seq_tup_read, n_live_tup FROM pg_stat_user_tables WHERE seq_scan > 0 ORDER BY seq_tup_read DESC LIMIT {top}")).unwrap_or_default();
    if a.flag("json") {
        print_json(&json!({"sample_s": secs,
            "transactions_per_s": d(0) + d(1), "rollbacks_per_s": d(1), "rows_returned_per_s": d(2), "rows_fetched_per_s": d(3),
            "rows_inserted_per_s": d(4), "rows_updated_per_s": d(5), "rows_deleted_per_s": d(6), "cache_hit_pct": hit,
            "temp_files": c2[9], "temp_bytes": c2[10],
            "sessions": {"active": json_scalar(act.first().map(|s| s.as_str()).unwrap_or("0")), "idle": json_scalar(act.get(1).map(|s| s.as_str()).unwrap_or("0")), "idle_in_transaction": json_scalar(act.get(2).map(|s| s.as_str()).unwrap_or("0")), "waiting_on_lock": json_scalar(act.get(3).map(|s| s.as_str()).unwrap_or("0"))},
            "top_statements": stmts.as_ref().map(|(_, rows)| rows.iter().map(|r| json!({"calls": json_scalar(&r[0]), "total_ms": json_scalar(&r[1]), "mean_ms": json_scalar(&r[2]), "rows": json_scalar(&r[3]), "query": r[4]})).collect::<Vec<_>>()),
            "seq_scan_tables": seq.iter().map(|r| json!({"table": r[0], "seq_scans": json_scalar(&r[1]), "rows_read": json_scalar(&r[2]), "live_rows": json_scalar(&r[3])})).collect::<Vec<_>>()}));
        return Ok(0);
    }
    println!("per second (sampled over {secs}s)");
    println!("  transactions {:.0}   rollbacks {:.0}", d(0) + d(1), d(1));
    println!(
        "  rows returned {:.0}   fetched {:.0}   inserted {:.0}   updated {:.0}   deleted {:.0}",
        d(2),
        d(3),
        d(4),
        d(5),
        d(6)
    );
    println!(
        "buffer cache hit ratio {hit:.2}%   temp files {} ({})",
        c2[9],
        human_bytes(c2[10])
    );
    if act.len() >= 4 {
        println!(
            "sessions: {} active, {} idle, {} idle in transaction, {} waiting for a lock",
            act[0], act[1], act[2], act[3]
        );
    }
    match stmts {
        Some((_, rows)) => {
            println!("\ntop statements by total time");
            print!("{}", table(&["CALLS", "TOTAL MS", "MEAN MS", "ROWS", "QUERY"], &rows));
        }
        None => println!("\npg_stat_statements is not installed in this database: CREATE EXTENSION pg_stat_statements (and preload it) for per-query timings"),
    }
    if !seq.is_empty() {
        println!("\ntables read mostly by sequential scan");
        print!(
            "{}",
            table(&["TABLE", "SEQ SCANS", "ROWS READ", "LIVE ROWS"], &seq)
        );
    }
    Ok(0)
}

/// `Some` rows when pg_stat_statements is usable.
fn top_statements(cfg: &Cfg, n: u64) -> Option<(bool, Vec<Vec<String>>)> {
    if cfg
        .scalar("SELECT count(*) FROM pg_extension WHERE extname='pg_stat_statements'")
        .ok()?
        == "0"
    {
        return None;
    }
    for (t, m) in [
        ("total_exec_time", "mean_exec_time"),
        ("total_time", "mean_time"),
    ] {
        let q = format!("SELECT calls, round({t}::numeric,1), round({m}::numeric,2), rows, left(regexp_replace(query, '\\s+', ' ', 'g'), 100) FROM pg_stat_statements ORDER BY {t} DESC LIMIT {n}");
        if let Ok(rows) = cfg.query(&q) {
            return Some((true, rows));
        }
    }
    None
}

// -------------------------------------------------- sessions, locks, kill ------

fn cmd_queries(cfg: &Cfg, a: &Args) -> R {
    let min = a.num("min-secs", 0)?;
    let n = a.num("n", 20)?;
    let text = if a.flag("no-text") {
        "''"
    } else {
        "left(regexp_replace(query, '\\s+', ' ', 'g'), 80)"
    };
    let idle = if a.flag("all") {
        ""
    } else {
        "AND state <> 'idle'"
    };
    let q = format!("SELECT pid, coalesce(usename,''), coalesce(datname,''), coalesce(state,''), coalesce(wait_event_type||':'||wait_event,''), coalesce(extract(epoch from now()-query_start)::bigint,0), {text} \
        FROM pg_stat_activity WHERE backend_type='client backend' AND pid<>pg_backend_pid() {idle} AND coalesce(extract(epoch from now()-query_start),0) >= {min} ORDER BY query_start NULLS LAST LIMIT {n}");
    let rows = cfg.query(&q)?;
    emit_rows(
        &["PID", "USER", "DATABASE", "STATE", "WAIT", "SECS", "QUERY"],
        &rows,
        a.flag("json"),
    );
    Ok(0)
}

fn cmd_locks(cfg: &Cfg, a: &Args) -> R {
    let q = "SELECT w.pid, coalesce(w.usename,''), coalesce(extract(epoch from now()-w.query_start)::bigint,0), b.pid, coalesce(b.usename,''), coalesce(b.state,''), \
        left(regexp_replace(w.query, '\\s+', ' ', 'g'), 50), left(regexp_replace(b.query, '\\s+', ' ', 'g'), 50) \
        FROM pg_stat_activity w CROSS JOIN LATERAL unnest(pg_blocking_pids(w.pid)) AS bp(pid) JOIN pg_stat_activity b ON b.pid = bp.pid ORDER BY 3 DESC";
    let rows = cfg.query(q)?;
    if rows.is_empty() && !a.flag("json") {
        println!("no session is waiting for a lock");
        return Ok(0);
    }
    emit_rows(
        &[
            "WAITING PID",
            "USER",
            "WAITED S",
            "BLOCKER PID",
            "BLOCKER USER",
            "BLOCKER STATE",
            "WAITING QUERY",
            "BLOCKER QUERY",
        ],
        &rows,
        a.flag("json"),
    );
    Ok(0)
}

fn cmd_kill(cfg: &Cfg, a: &Args) -> R {
    let pid = a
        .pos(1)
        .ok_or("usage: pgdb kill PID [--terminate] [--yes] [--dry-run]")?;
    if pid.parse::<u32>().is_err() {
        return Err("PID must be a number".into());
    }
    let rows = cfg.query(&format!("SELECT pid, coalesce(usename,''), coalesce(datname,''), coalesce(state,''), pid = pg_backend_pid() FROM pg_stat_activity WHERE pid = {pid}"))?;
    let Some(r) = rows.first() else {
        return Err(format!("no session with pid {pid}"));
    };
    if r[4] == "t" {
        return Err("that is this very session".into());
    }
    let (func, what) = if a.flag("terminate") {
        (
            "pg_terminate_backend",
            "terminate the session (it disconnects)",
        )
    } else {
        ("pg_cancel_backend", "cancel the running query")
    };
    println!(
        "{what}: pid {} user {} database {} state {}",
        r[0], r[1], r[2], r[3]
    );
    if a.flag("dry-run") {
        println!("dry run: nothing changed");
        return Ok(0);
    }
    if !confirm("Go ahead?", a.flag("yes")) {
        return Ok(1);
    }
    let ok = cfg.query_db(&format!("SELECT {func}({pid})"), false, None)?;
    if ok.first().and_then(|r| r.first()).is_some_and(|v| v == "t") {
        println!("done");
        Ok(0)
    } else {
        Err("the server refused (not allowed, or the session is gone)".into())
    }
}

// ----------------------------------------------------------- replication ------

fn cmd_replication(cfg: &Cfg, a: &Args) -> R {
    let json = a.flag("json");
    let recovery = cfg.scalar("SELECT pg_is_in_recovery()")? == "t";
    if recovery {
        let rows = cfg.query("SELECT coalesce(status,''), coalesce(sender_host,''), coalesce(sender_port::text,''), coalesce(slot_name,''), \
            coalesce(extract(epoch from now()-pg_last_xact_replay_timestamp())::bigint,0) FROM pg_stat_wal_receiver")?;
        if json {
            print_json(
                &json!({"role": "standby", "receiver": rows.first().map(|r| json!({"status": r[0], "sender": format!("{}:{}", r[1], r[2]), "slot": r[3], "replay_delay_s": json_scalar(&r[4])}))}),
            );
        } else {
            println!("role: standby");
            match rows.first() {
                Some(r) => println!(
                    "receiver: {} from {}:{} slot '{}', replay delay {}s",
                    r[0], r[1], r[2], r[3], r[4]
                ),
                None => println!("receiver: none (not streaming)"),
            }
        }
        return Ok(0);
    }
    let rows = cfg.query("SELECT coalesce(application_name,''), coalesce(client_addr::text,''), coalesce(state,''), coalesce(sync_state,''), \
        coalesce(pg_wal_lsn_diff(pg_current_wal_lsn(), sent_lsn),0)::bigint, coalesce(pg_wal_lsn_diff(pg_current_wal_lsn(), replay_lsn),0)::bigint, coalesce(extract(epoch from replay_lag)::numeric(10,2)::text,'') FROM pg_stat_replication ORDER BY 1")?;
    let slots = cfg.query("SELECT slot_name, slot_type, active, coalesce(pg_wal_lsn_diff(pg_current_wal_lsn(), restart_lsn),0)::bigint FROM pg_replication_slots ORDER BY 1").unwrap_or_default();
    if json {
        print_json(&json!({"role": "primary",
            "standbys": rows.iter().map(|r| json!({"name": r[0], "address": r[1], "state": r[2], "sync": r[3], "sent_lag_bytes": json_scalar(&r[4]), "replay_lag_bytes": json_scalar(&r[5]), "replay_lag_s": json_scalar(&r[6])})).collect::<Vec<_>>(),
            "slots": slots.iter().map(|r| json!({"name": r[0], "type": r[1], "active": r[2] == "t", "retained_bytes": json_scalar(&r[3])})).collect::<Vec<_>>()}));
        return Ok(0);
    }
    println!("role: primary");
    if rows.is_empty() {
        println!("no standby servers are attached");
    } else {
        let t: Vec<Vec<String>> = rows
            .iter()
            .map(|r| {
                vec![
                    r[0].clone(),
                    r[1].clone(),
                    r[2].clone(),
                    r[3].clone(),
                    human_bytes(num(&r[4])),
                    human_bytes(num(&r[5])),
                    r[6].clone(),
                ]
            })
            .collect();
        print!(
            "{}",
            table(
                &[
                    "NAME",
                    "ADDRESS",
                    "STATE",
                    "SYNC",
                    "SENT LAG",
                    "REPLAY LAG",
                    "REPLAY S"
                ],
                &t
            )
        );
    }
    if !slots.is_empty() {
        println!("\nreplication slots");
        let t: Vec<Vec<String>> = slots
            .iter()
            .map(|r| {
                vec![
                    r[0].clone(),
                    r[1].clone(),
                    if r[2] == "t" {
                        "yes".into()
                    } else {
                        "NO".into()
                    },
                    human_bytes(num(&r[3])),
                ]
            })
            .collect();
        print!("{}", table(&["SLOT", "TYPE", "ACTIVE", "WAL RETAINED"], &t));
    }
    Ok(0)
}

// -------------------------------------------------- sizes, indexes, users ------

fn cmd_sizes(cfg: &Cfg, a: &Args) -> R {
    let n = a.num("n", 20)?;
    if a.flag("tables") || a.val("db").is_some() {
        let db = a.val("db");
        if let Some(d) = db {
            if !valid_ident(d) {
                return Err("not a valid database name".into());
            }
        }
        let q = format!("SELECT n.nspname||'.'||c.relname, pg_total_relation_size(c.oid), pg_relation_size(c.oid), pg_indexes_size(c.oid), c.reltuples::bigint \
            FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE c.relkind IN ('r','m','p') AND n.nspname NOT IN ('pg_catalog','information_schema','pg_toast') ORDER BY 2 DESC LIMIT {n}");
        let rows = cfg.query_db(&q, true, db)?;
        if a.flag("json") {
            let h = [
                "table",
                "total_bytes",
                "table_bytes",
                "index_bytes",
                "estimated_rows",
            ];
            emit_rows(&h, &rows, true);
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
                table(&["TABLE", "TOTAL", "TABLE", "INDEXES", "ROWS (EST)"], &t)
            );
        }
        return Ok(0);
    }
    let rows = cfg.query(&format!("SELECT datname, pg_database_size(datname) FROM pg_database WHERE NOT datistemplate AND datallowconn ORDER BY 2 DESC LIMIT {n}"))?;
    if a.flag("json") {
        emit_rows(&["database", "bytes"], &rows, true);
    } else {
        let t: Vec<Vec<String>> = rows
            .iter()
            .map(|r| vec![r[0].clone(), human_bytes(num(&r[1]))])
            .collect();
        print!("{}", table(&["DATABASE", "SIZE"], &t));
    }
    Ok(0)
}

fn cmd_indexes(cfg: &Cfg, a: &Args) -> R {
    let n = a.num("n", 20)?;
    let db = a.val("db");
    if let Some(d) = db {
        if !valid_ident(d) {
            return Err("not a valid database name".into());
        }
    }
    let unused = cfg.query_db(&format!("SELECT s.schemaname||'.'||s.relname, s.indexrelname, s.idx_scan, pg_relation_size(s.indexrelid) FROM pg_stat_user_indexes s \
        JOIN pg_index i ON i.indexrelid = s.indexrelid WHERE s.idx_scan = 0 AND NOT i.indisunique AND NOT i.indisprimary ORDER BY 4 DESC LIMIT {n}"), true, db)?;
    let dup = cfg.query_db("SELECT n.nspname||'.'||t.relname, string_agg(ic.relname, ', ' ORDER BY ic.relname), sum(pg_relation_size(i.indexrelid))::bigint \
        FROM pg_index i JOIN pg_class ic ON ic.oid=i.indexrelid JOIN pg_class t ON t.oid=i.indrelid JOIN pg_namespace n ON n.oid=t.relnamespace \
        WHERE n.nspname NOT IN ('pg_catalog','information_schema','pg_toast') \
        GROUP BY n.nspname, t.relname, i.indrelid, i.indkey::text, i.indclass::text, i.indcollation::text, coalesce(i.indexprs::text,''), coalesce(i.indpred::text,'') HAVING count(*) > 1", true, db)?;
    if a.flag("json") {
        print_json(&json!({
            "unused": unused.iter().map(|r| json!({"table": r[0], "index": r[1], "scans": json_scalar(&r[2]), "bytes": json_scalar(&r[3])})).collect::<Vec<_>>(),
            "duplicates": dup.iter().map(|r| json!({"table": r[0], "indexes": r[1], "bytes": json_scalar(&r[2])})).collect::<Vec<_>>()}));
        return Ok(0);
    }
    println!(
        "indexes never used since the statistics were reset (judge over a representative period):"
    );
    if unused.is_empty() {
        println!("  none");
    } else {
        let t: Vec<Vec<String>> = unused
            .iter()
            .map(|r| vec![r[0].clone(), r[1].clone(), human_bytes(num(&r[3]))])
            .collect();
        print!("{}", table(&["TABLE", "INDEX", "SIZE"], &t));
    }
    println!("\nduplicate indexes (same columns, same table):");
    if dup.is_empty() {
        println!("  none");
    } else {
        let t: Vec<Vec<String>> = dup
            .iter()
            .map(|r| vec![r[0].clone(), r[1].clone(), human_bytes(num(&r[2]))])
            .collect();
        print!("{}", table(&["TABLE", "INDEXES", "SIZE"], &t));
    }
    Ok(0)
}

fn cmd_users(cfg: &Cfg, a: &Args) -> R {
    let rows = cfg.query("SELECT rolname, rolsuper, rolcreatedb, rolcreaterole, rolcanlogin, rolreplication, rolbypassrls, coalesce(to_char(rolvaliduntil,'YYYY-MM-DD'),''), rolconnlimit, \
        coalesce((SELECT string_agg(g.rolname, ',' ORDER BY g.rolname) FROM pg_auth_members m JOIN pg_roles g ON g.oid=m.roleid WHERE m.member=r.oid),'') FROM pg_roles r WHERE rolname NOT LIKE 'pg\\_%' ORDER BY 1")?;
    if a.flag("json") {
        let v: Vec<_> = rows.iter().map(|r| json!({"role": r[0], "superuser": r[1] == "t", "createdb": r[2] == "t", "createrole": r[3] == "t", "login": r[4] == "t", "replication": r[5] == "t", "bypassrls": r[6] == "t",
            "valid_until": r[7], "connection_limit": json_scalar(&r[8]), "member_of": r[9]})).collect();
        print_json(&json!(v));
        return Ok(0);
    }
    let t: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let flags: String = [(1, 'S'), (2, 'D'), (3, 'R'), (4, 'L'), (5, 'r'), (6, 'B')]
                .iter()
                .map(|(i, c)| if r[*i] == "t" { *c } else { '-' })
                .collect();
            vec![
                r[0].clone(),
                flags,
                r[7].clone(),
                if r[8] == "-1" {
                    "".into()
                } else {
                    r[8].clone()
                },
                r[9].clone(),
            ]
        })
        .collect();
    print!(
        "{}",
        table(
            &["ROLE", "FLAGS", "VALID UNTIL", "CONN LIMIT", "MEMBER OF"],
            &t
        )
    );
    println!("\nflags: S superuser, D create databases, R create roles, L can log in, r replication, B bypass row security");
    let sup: Vec<&str> = rows
        .iter()
        .filter(|r| r[1] == "t" && r[4] == "t")
        .map(|r| r[0].as_str())
        .collect();
    if sup.len() > 1 {
        println!(
            "note: {} superusers can log in: {}",
            sup.len(),
            sup.join(", ")
        );
    }
    Ok(0)
}

// ------------------------------------------------------------------ logs ------

fn log_file(cfg: &Cfg) -> Option<PathBuf> {
    if let Some(p) = env_opt("PGDB_LOG") {
        return Some(PathBuf::from(p));
    }
    if let Ok(rows) = cfg.query("SELECT coalesce(pg_current_logfile(),''), (SELECT setting FROM pg_settings WHERE name='data_directory'), (SELECT setting FROM pg_settings WHERE name='log_directory')") {
        if let Some(r) = rows.first() {
            let f = r[0].trim();
            if !f.is_empty() {
                let p = PathBuf::from(f);
                let p = if p.is_absolute() { p } else { PathBuf::from(r.get(1).cloned().unwrap_or_default()).join(p) };
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    for dir in [
        "/var/log/postgresql",
        "/var/lib/pgsql/data/log",
        "/var/lib/pgsql/log",
        "/opt/homebrew/var/log",
        "/usr/local/var/log",
    ] {
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if (n.contains("postgres") || dir.contains("pgsql")) && n.ends_with(".log") {
                    cands.push(e.path());
                }
            }
        }
    }
    cands.sort_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    cands.pop()
}

fn is_error_line(l: &str) -> bool {
    ["ERROR:", "FATAL:", "PANIC:", "ERROR  ", "FATAL  "]
        .iter()
        .any(|k| l.contains(k))
}

fn cmd_logs(cfg: &Cfg, a: &Args) -> R {
    let n = a.num("n", 50)? as usize;
    let lines: Vec<String> = match log_file(cfg) {
        Some(p) => tail_file(
            &p,
            if a.flag("errors") || a.val("grep").is_some() || a.flag("summary") {
                20000
            } else {
                n
            },
        )?,
        None => {
            let svc = detect_service()?;
            if svc.kind != Kind::Systemd {
                return Err(
                    "no log file found (the server may log to stderr): set PGDB_LOG".into(),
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
        let (mut err, mut fatal, mut panic, mut warn) = (0, 0, 0, 0);
        let mut msgs: std::collections::BTreeMap<String, usize> = Default::default();
        let mut slow = 0;
        let mut login_fail = 0;
        for l in &lines {
            if l.contains("PANIC:") {
                panic += 1;
            } else if l.contains("FATAL:") {
                fatal += 1;
                if l.contains("authentication failed") || l.contains("no pg_hba.conf entry") {
                    login_fail += 1;
                }
            } else if l.contains("ERROR:") {
                err += 1;
            } else if l.contains("WARNING:") {
                warn += 1;
            }
            if let Some(i) = l.find("ERROR:").or_else(|| l.find("FATAL:")) {
                *msgs.entry(truncate(&l[i..], 90)).or_default() += 1;
            }
            if l.contains("duration:") {
                slow += 1;
            }
        }
        println!("last {} log lines: {panic} PANIC, {fatal} FATAL, {err} ERROR, {warn} WARNING; {slow} slow statements logged; {login_fail} failed logins", lines.len());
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
            (!a.flag("errors") || is_error_line(l))
                && pat
                    .as_ref()
                    .map_or(true, |p| l.to_lowercase().contains(p.as_str()))
        })
        .collect();
    let skip = sel.len().saturating_sub(n);
    for l in &sel[skip..] {
        println!("{l}");
    }
    Ok(0)
}

// --------------------------------------------------------------- backups ------

fn backup_dir_path(a: &Args) -> PathBuf {
    if let Some(d) = a.val("dir") {
        return PathBuf::from(d);
    }
    if let Some(d) = env_opt("PGDB_BACKUP_DIR") {
        return PathBuf::from(d);
    }
    if is_root() {
        PathBuf::from("/var/backups/postgresql")
    } else {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join("postgres-backups")
    }
}

fn cmd_backup(cfg: &Cfg, a: &Args) -> R {
    let all = a.flag("all");
    let db = a.pos(1);
    if all == db.is_some() {
        return Err("usage: pgdb backup DB | --all [--dir DIR] [--format custom|plain] [--schema-only] [--dry-run]".into());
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
    let plain = all || a.val("format") == Some("plain");
    if let Some(f) = a.val("format") {
        if f != "custom" && f != "plain" {
            return Err("--format must be custom or plain".into());
        }
    }
    let name = format!(
        "{}-{}.{}",
        db.unwrap_or("all"),
        stamp(now_secs()),
        if plain { "sql" } else { "dump" }
    );
    let file = dir.join(&name);
    let (tool, over) = if all {
        ("pg_dumpall", "PGDB_PGDUMPALL")
    } else {
        ("pg_dump", "PGDB_PGDUMP")
    };
    let bin = find_pg_tool(tool, over).ok_or(format!("{tool} not found (set {over})"))?;
    let mut args = strs(&["-f", &file.display().to_string()]);
    if !all && !plain {
        args.push("-Fc".into());
    }
    if a.flag("schema-only") {
        args.push("--schema-only".into());
    }
    if let Some(d) = db {
        args.push(d.to_string());
    }
    println!("{} {}", bin.display(), args.join(" "));
    if a.flag("dry-run") {
        println!("dry run: nothing written");
        return Ok(0);
    }
    make_dir(&dir, cfg.sudo && cfg.as_user.is_some())?;
    if file.exists() {
        return Err(format!("{} exists already", file.display()));
    }
    let o = cfg.client(&bin, args, false, None, 6 * 3600);
    if !o.ok() {
        let _ = fs::remove_file(&file);
        return Err(format!("{tool} failed: {}", o.msg()));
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
        .ok_or("usage: pgdb restore FILE [--db NAME] [--create] [--clean] [--yes] [--dry-run]")?;
    if !valid_path(file) || !Path::new(file).is_file() {
        return Err(format!("{file}: no such backup file"));
    }
    let sql = file.ends_with(".sql");
    let db = a.val("db").map(|s| s.to_string());
    if let Some(d) = &db {
        if !valid_ident(d) {
            return Err("not a valid database name".into());
        }
    }
    if db.is_none() && !a.flag("create") && !sql {
        return Err(
            "name the target with --db NAME (or --create to recreate the database from the dump)"
                .into(),
        );
    }
    let (bin, args, target) = if sql {
        let psql = cfg.psql()?.clone();
        (
            psql,
            strs(&["-X", "-q", "-v", "ON_ERROR_STOP=1", "-f", file]),
            db.clone(),
        )
    } else {
        let bin = find_pg_tool("pg_restore", "PGDB_PGRESTORE")
            .ok_or("pg_restore not found (set PGDB_PGRESTORE)")?;
        let mut v = strs(&["-d", db.as_deref().unwrap_or("postgres")]);
        if a.flag("create") {
            v.push("--create".into());
        }
        if a.flag("clean") {
            v.extend(strs(&["--clean", "--if-exists"]));
        }
        v.push(file.to_string());
        (bin, v, None)
    };
    println!("{} {}", bin.display(), args.join(" "));
    if a.flag("dry-run") {
        println!("dry run: nothing restored");
        return Ok(0);
    }
    if !confirm(
        &format!(
            "Restore {file} into {}?",
            db.as_deref().unwrap_or("the database named in the dump")
        ),
        a.flag("yes"),
    ) {
        return Ok(1);
    }
    if a.flag("clean")
        && !confirm_typed(
            "--clean drops existing objects before recreating them.",
            "DROP",
        )
    {
        return Err("not confirmed".into());
    }
    let o = cfg.client(&bin, args, false, target.as_deref(), 6 * 3600);
    if !o.ok() {
        return Err(format!("restore failed: {}", o.msg()));
    }
    println!("restored {file}");
    Ok(0)
}

fn cmd_version(cfg: &Cfg) -> R {
    println!("pgdb {VERSION} (IntentShell postgres module)");
    match cfg.scalar("SHOW server_version") {
        Ok(v) => println!("server {v}"),
        Err(e) => println!("server: not reachable ({e})"),
    }
    Ok(0)
}

fn help() -> String {
    "pgdb: manage and inspect PostgreSQL\n\n\
     service    pgdb status | start | stop | restart | reload     [--dry-run] [--yes]\n\
     checks     pgdb check | health [--strict]                    [--json]\n\
     activity   pgdb perf [--sample N] [--top N] | queries [--min-secs N] [--all] [--no-text] | locks | kill PID [--terminate]\n\
     data       pgdb replication | sizes [--tables] [--db DB] | indexes [--db DB] | users\n\
     config     pgdb config show | get KEY | set KEY VALUE | unset KEY | backups | restore ID|latest\n\
     logs       pgdb logs [-n N] [--errors] [--grep TEXT] [--summary]\n\
     backups    pgdb backup DB|--all [--dir DIR] [--format custom|plain] | backups | restore FILE --db NAME [--create] [--clean]\n\n\
     Connection: PGDB_HOST PGDB_PORT PGDB_USER PGDB_DB PGDB_PASSWORD(_FILE) PGDB_SSLMODE, or the usual PG* variables, ~/.pgpass, PGSERVICE.\n\
     PGDB_AS=postgres runs the clients as that OS user through sudo (peer authentication).\n\
     Reports take --json. Full reference: docs/src/postgres.md\n"
        .to_string()
}

fn real_main() -> R {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().map(|s| s.as_str()) == Some("--ish-manifest") {
        print!("{}{CONNECTION}", manifest(DESCRIPTION, VERSION, &["pgdb"]));
        return Ok(0);
    }
    // The shell runs `BIN pgdb ARGS...`; a direct call may leave the name out.
    let args = if raw.first().map(|s| s.as_str()) == Some("pgdb") {
        &raw[1..]
    } else {
        &raw[..]
    };
    let a = Args::parse(
        args,
        &[
            "sample", "top", "n", "min-secs", "db", "dir", "format", "grep",
        ],
    )?;
    let cmd = a.pos(0).unwrap_or("help");
    if matches!(cmd, "help" | "-h" | "--help") || a.flag("help") {
        print!("{}", help());
        return Ok(0);
    }
    let cfg = Cfg::load()?;
    match cmd {
        "status" => cmd_status(&cfg, &a),
        "start" | "stop" | "restart" | "reload" => cmd_service(&cfg, cmd, &a),
        "check" | "test" => cmd_check(&cfg, &a),
        "health" => cmd_health(&cfg, &a),
        "perf" => cmd_perf(&cfg, &a),
        "queries" | "ops" => cmd_queries(&cfg, &a),
        "locks" => cmd_locks(&cfg, &a),
        "kill" => cmd_kill(&cfg, &a),
        "replication" | "repl" => cmd_replication(&cfg, &a),
        "sizes" | "dbs" => cmd_sizes(&cfg, &a),
        "indexes" => cmd_indexes(&cfg, &a),
        "users" | "roles" => cmd_users(&cfg, &a),
        "config" => cmd_config(&cfg, &a),
        "logs" => cmd_logs(&cfg, &a),
        "backup" => cmd_backup(&cfg, &a),
        "backups" => cmd_backups(&a),
        "restore" => cmd_restore(&cfg, &a),
        "version" => cmd_version(&cfg),
        other => Err(format!("unknown command '{other}' (try `pgdb help`)")),
    }
}

fn main() {
    match real_main() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("pgdb: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_rendered_like_postgres_wants_them() {
        assert_eq!(render_value("128MB"), "128MB");
        assert_eq!(render_value("200"), "200");
        assert_eq!(render_value("on"), "on");
        assert_eq!(render_value("localhost"), "'localhost'");
        assert_eq!(render_value("*"), "'*'");
        assert_eq!(render_value("1.5GB"), "1.5GB");
    }

    #[test]
    fn lint_finds_bad_lines() {
        assert!(conf_lint("port = 5432\nmax_connections = 100\n").is_empty());
        assert_eq!(conf_lint("port = 99999\n").len(), 1);
        assert_eq!(conf_lint("max_connections = lots\n").len(), 1);
        assert_eq!(conf_lint("shared_buffers = '128MB\n").len(), 1);
    }
}
