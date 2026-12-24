//! `conn add`: write a new connection, filled in from the service's own
//! configuration files where they have one. Passwords are never copied.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::connections::{self, expand_home, known_keys, FILE_NAME};

/// What was read out of configuration files.
#[derive(Debug, Default)]
pub struct Found {
    /// (key, value, file it came from). The first value for a key wins.
    pub keys: Vec<(String, String, PathBuf)>,
    /// Things the user should know, such as a password that was left behind.
    pub notes: Vec<String>,
}

impl Found {
    fn set(&mut self, key: &str, value: &str, from: &Path) {
        let value = value.trim();
        // Values the connection file would refuse are skipped.
        let ok = !value.is_empty()
            && !value.chars().any(char::is_control)
            && !(matches!(key, "host" | "user" | "jump") && value.starts_with('-'))
            && (key != "port" || value.parse::<u16>().is_ok());
        if ok && !self.keys.iter().any(|(k, _, _)| k == key) {
            self.keys
                .push((key.to_string(), value.to_string(), from.to_path_buf()));
        }
    }
    fn password_left(&mut self, from: &Path) {
        let note = format!("a password in {} was not copied", from.display());
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    for q in ['"', '\''] {
        if let Some(inner) = s.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner;
        }
    }
    s
}

/// An address a client can connect to, from a server's listen setting.
fn listen_address(v: &str) -> String {
    let first = v
        .split([',', ' '])
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("");
    match first.trim_start_matches('-') {
        "" => String::new(),
        "*" | "0.0.0.0" | "::" | "[::]" => "127.0.0.1".to_string(),
        a => a.to_string(),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(n)) => {
                out.push(n);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `scheme://[user[:password]@]host[:port][/database][?query]`
fn from_url(kind: &str, url: &str, file: &Path, f: &mut Found) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let wanted: &[&str] = match kind {
        "postgres" => &["postgres", "postgresql"],
        "mysql" => &["mysql", "mariadb"],
        "mongodb" => &["mongodb"],
        "redis" => &["redis"],
        "ssh" => &["ssh"],
        _ => return false,
    };
    if !wanted.contains(&scheme) {
        return false;
    }
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (login, hosts) = match authority.rsplit_once('@') {
        Some((l, h)) => (Some(l), h),
        None => (None, authority),
    };
    if let Some(login) = login {
        let (user, password) = match login.split_once(':') {
            Some((u, p)) => (u, Some(p)),
            None => (login, None),
        };
        f.set("user", &percent_decode(user), file);
        if password.is_some_and(|p| !p.is_empty()) {
            f.password_left(file);
        }
    }
    let first = hosts.split(',').next().unwrap_or("");
    let (host, port) = if let Some(v6) = first.strip_prefix('[') {
        let (h, tail) = v6.split_once(']').unwrap_or((v6, ""));
        (h, tail.strip_prefix(':'))
    } else {
        match first.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (first, None),
        }
    };
    f.set("host", host, file);
    if let Some(p) = port {
        f.set("port", p, file);
    }
    match kind {
        "postgres" | "redis" => f.set("database", &percent_decode(path), file),
        "mongodb" => {
            for (k, v) in query.split('&').filter_map(|p| p.split_once('=')) {
                match k {
                    "authSource" => f.set("authdb", v, file),
                    "tls" | "ssl" if v == "true" => f.set("tls", "yes", file),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    if kind == "postgres" {
        for (k, v) in query.split('&').filter_map(|p| p.split_once('=')) {
            if k == "sslmode" {
                f.set("sslmode", v, file);
            }
        }
    }
    true
}

/// `.env` files and the like: any `NAME=URL` or `name: URL` line of the right scheme.
fn from_urls(kind: &str, text: &str, file: &Path, f: &mut Found) {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let value = line
            .split_once('=')
            .filter(|(k, _)| !k.contains("://"))
            .or_else(|| line.split_once(": "))
            .map(|(_, v)| v)
            .unwrap_or(line);
        let value = unquote(value.trim().trim_end_matches(','));
        if from_url(kind, value, file, f) {
            return;
        }
    }
}

/// `Host NAME` blocks of an OpenSSH config; the first value of an option wins.
fn from_ssh_config(name: &str, text: &str, file: &Path, f: &mut Found) {
    let mut matching = false;
    for line in text.lines() {
        let line = line.trim();
        let Some((k, v)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let v = unquote(v.trim_start_matches(|c: char| c.is_whitespace() || c == '='));
        match k.to_ascii_lowercase().as_str() {
            "host" => matching = v.split_whitespace().any(|p| p == name),
            "match" => matching = false,
            "hostname" if matching => f.set("host", v, file),
            "user" if matching => f.set("user", v, file),
            "port" if matching => f.set("port", v, file),
            "identityfile" if matching => f.set("key", v, file),
            "proxyjump" if matching => f.set("jump", v, file),
            _ => {}
        }
    }
    // `Host web` with no HostName connects to "web".
    let named = text.lines().any(|l| {
        let mut w = l.split_whitespace();
        w.next().is_some_and(|k| k.eq_ignore_ascii_case("host")) && w.any(|p| p == name)
    });
    if named {
        f.set("host", name, file);
    }
}

/// `[section]` / `key = value` files: pg_service.conf and my.cnf.
fn ini<'a>(text: &'a str, section: &str) -> Vec<(String, &'a str)> {
    let mut inside = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(s) = line.strip_prefix('[') {
            inside = s.trim_end_matches(']') == section;
        } else if inside {
            if let Some((k, v)) = line.split_once('=') {
                out.push((k.trim().replace('_', "-"), unquote(v)));
            }
        }
    }
    out
}

fn from_pg_service(name: &str, text: &str, file: &Path, f: &mut Found) {
    for (k, v) in ini(text, name) {
        match k.as_str() {
            "host" | "port" | "user" | "sslmode" | "sslrootcert" => f.set(&k, v, file),
            "dbname" => f.set("database", v, file),
            "password" => f.password_left(file),
            _ => {}
        }
    }
}

/// `host:port:database:user:password`; only used when the file has one entry.
fn from_pgpass(text: &str, file: &Path, f: &mut Found) {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let [line] = lines.as_slice() else {
        return;
    };
    let fields: Vec<&str> = line.splitn(5, ':').collect();
    if fields.len() == 5 {
        for (key, v) in ["host", "port", "database", "user"].iter().zip(&fields) {
            if *v != "*" {
                f.set(key, v, file);
            }
        }
        // libpq reads the password from .pgpass by itself.
        f.notes.push(format!(
            "PostgreSQL clients read the password from {} themselves",
            file.display()
        ));
    }
}

/// postgresql.conf and redis.conf: `key value` or `key = value`.
fn server_settings(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| {
        let l = l.trim();
        if l.starts_with('#') {
            return None;
        }
        let (k, v) = l.split_once(|c: char| c.is_whitespace() || c == '=')?;
        let v = v.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        // A trailing comment.
        let v = v.split(" #").next().unwrap_or("").trim();
        Some((k, unquote(v)))
    })
}

fn from_postgresql_conf(text: &str, file: &Path, f: &mut Found) {
    for (k, v) in server_settings(text) {
        match k {
            "port" => f.set("port", v, file),
            "listen_addresses" => f.set("host", &listen_address(v), file),
            _ => {}
        }
    }
}

fn from_redis_conf(text: &str, file: &Path, f: &mut Found) {
    for (k, v) in server_settings(text) {
        match k {
            "port" => f.set("port", v, file),
            "bind" => f.set("host", &listen_address(v), file),
            "requirepass" => f.password_left(file),
            _ => {}
        }
    }
}

fn from_my_cnf(text: &str, file: &Path, f: &mut Found) {
    for (k, v) in ini(text, "client") {
        match k.as_str() {
            "host" | "port" | "user" | "socket" => f.set(&k, v, file),
            "ssl-ca" => f.set("ssl_ca", v, file),
            "password" => f.password_left(file),
            _ => {}
        }
    }
    for (k, v) in ini(text, "mysqld") {
        match k.as_str() {
            "port" => f.set("port", v, file),
            "socket" => f.set("socket", v, file),
            "bind-address" => f.set("host", &listen_address(v), file),
            _ => {}
        }
    }
}

/// The `net:` section of mongod.conf (YAML).
fn from_mongod_conf(text: &str, file: &Path, f: &mut Found) {
    let mut section = String::new();
    let mut sub = String::new();
    for line in text.lines() {
        let body = line.trim();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let Some((k, v)) = body.split_once(':') else {
            continue;
        };
        let v = unquote(v.split(" #").next().unwrap_or("").trim());
        if indent == 0 {
            section = k.to_string();
            sub.clear();
            continue;
        }
        if section != "net" {
            continue;
        }
        if v.is_empty() {
            sub = k.to_string();
            continue;
        }
        match k {
            "port" => f.set("port", v, file),
            "bindIp" => f.set("host", &listen_address(v), file),
            "mode" if matches!(sub.as_str(), "tls" | "ssl") && v.starts_with("require") => {
                f.set("tls", "yes", file)
            }
            "CAFile" => f.set("tls_ca", v, file),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Format {
    SshConfig,
    PgService,
    PgPass,
    PostgresqlConf,
    MyCnf,
    RedisConf,
    MongodConf,
}

fn read_as(format: Format, name: &str, text: &str, file: &Path, f: &mut Found) {
    match format {
        Format::SshConfig => from_ssh_config(name, text, file, f),
        Format::PgService => from_pg_service(name, text, file, f),
        Format::PgPass => from_pgpass(text, file, f),
        Format::PostgresqlConf => from_postgresql_conf(text, file, f),
        Format::MyCnf => from_my_cnf(text, file, f),
        Format::RedisConf => from_redis_conf(text, file, f),
        Format::MongodConf => from_mongod_conf(text, file, f),
    }
}

/// Read a file the user pointed at: connection URLs, else the type's own format.
pub fn from_file(kind: &str, name: &str, file: &Path) -> Result<Found, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut f = Found::default();
    from_urls(kind, &text, file, &mut f);
    if !f.keys.is_empty() {
        return Ok(f);
    }
    let base = file
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let format = match kind {
        "ssh" => Format::SshConfig,
        "postgres" if base.contains("pgpass") => Format::PgPass,
        "postgres" if base.contains("service") => Format::PgService,
        "postgres" => Format::PostgresqlConf,
        "mysql" => Format::MyCnf,
        "redis" => Format::RedisConf,
        "mongodb" => Format::MongodConf,
        _ => return Ok(f),
    };
    read_as(format, name, &text, file, &mut f);
    Ok(f)
}

/// Where a type's configuration usually is: client files first, then the
/// server's (of which only the first that exists is read).
type Files = Vec<(PathBuf, Format)>;

fn usual_files(kind: &str) -> (Files, Files) {
    let env = |v: &str| {
        std::env::var_os(v)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    let home = |p: &str| expand_home(&format!("~/{p}"));
    let paths = |own: &str, usual: &[&str], format: Format| {
        env(own)
            .into_iter()
            .chain(usual.iter().map(PathBuf::from))
            .map(|p| (p, format))
            .collect::<Vec<_>>()
    };
    match kind {
        "ssh" => (
            vec![(
                env("SSHX_DIR")
                    .unwrap_or_else(|| home(".ssh"))
                    .join("config"),
                Format::SshConfig,
            )],
            vec![],
        ),
        "postgres" => {
            let mut server: Vec<PathBuf> = env("PGDB_CONF").into_iter().collect();
            if let Ok(dir) = std::fs::read_dir("/etc/postgresql") {
                // Newest version first.
                let mut versions: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
                versions.sort_by_key(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|n| n.parse::<u32>().ok())
                });
                server.extend(
                    versions
                        .iter()
                        .rev()
                        .map(|v| v.join("main/postgresql.conf")),
                );
            }
            server.extend(
                [
                    "/var/lib/pgsql/data/postgresql.conf",
                    "/opt/homebrew/var/postgres/postgresql.conf",
                    "/usr/local/var/postgres/postgresql.conf",
                ]
                .map(PathBuf::from),
            );
            (
                vec![
                    (
                        env("PGSERVICEFILE").unwrap_or_else(|| home(".pg_service.conf")),
                        Format::PgService,
                    ),
                    (
                        env("PGPASSFILE").unwrap_or_else(|| home(".pgpass")),
                        Format::PgPass,
                    ),
                ],
                server
                    .into_iter()
                    .map(|p| (p, Format::PostgresqlConf))
                    .collect(),
            )
        }
        "mysql" => (
            vec![(home(".my.cnf"), Format::MyCnf)],
            paths(
                "MYDB_CONF",
                &[
                    "/etc/mysql/my.cnf",
                    "/etc/my.cnf",
                    "/opt/homebrew/etc/my.cnf",
                    "/usr/local/etc/my.cnf",
                ],
                Format::MyCnf,
            ),
        ),
        "redis" => (
            vec![],
            paths(
                "REDIS_CONFIG",
                &[
                    "/etc/redis/redis.conf",
                    "/etc/redis.conf",
                    "/opt/homebrew/etc/redis.conf",
                    "/usr/local/etc/redis.conf",
                ],
                Format::RedisConf,
            ),
        ),
        "mongodb" => (
            vec![],
            paths(
                "MDB_CONF",
                &[
                    "/etc/mongod.conf",
                    "/opt/homebrew/etc/mongod.conf",
                    "/usr/local/etc/mongod.conf",
                ],
                Format::MongodConf,
            ),
        ),
        _ => (vec![], vec![]),
    }
}

/// Look in the usual places. `host` is one the user gave. A server's file never
/// adds to a connection that points at another machine, by its host or through
/// an SSH server (`via`).
pub fn discover(kind: &str, name: &str, host: Option<&str>, via: bool) -> Found {
    let (client, server) = usual_files(kind);
    let mut f = Found::default();
    let read = |path: &Path, format: Format, f: &mut Found| match std::fs::read_to_string(path) {
        Ok(text) => {
            read_as(format, name, &text, path, f);
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            f.notes
                .push(format!("{} could not be read: {e}", path.display()));
            false
        }
        Err(_) => false,
    };
    for (path, format) in client {
        // A service section names this connection; other sources only guess.
        let named = matches!(format, Format::PgPass) && !f.keys.is_empty();
        // A .pgpass entry for another server says nothing about this one.
        let elsewhere = matches!(format, Format::PgPass)
            && host.is_some_and(|h| {
                let mut entry = Found::default();
                read(&path, format, &mut entry);
                entry.keys.iter().any(|(k, v, _)| k == "host" && v != h)
            });
        if !named && !elsewhere {
            read(&path, format, &mut f);
        }
    }
    let found = f.keys.iter().find(|(k, _, _)| k == "host");
    let local = host
        .or(found.map(|(_, v, _)| v.as_str()))
        .map_or(true, |v| {
            v == "localhost" || v == "127.0.0.1" || v == "::1" || v.starts_with('/')
        });
    if local && !via {
        for (path, format) in server {
            if read(&path, format, &mut f) {
                break;
            }
        }
    }
    f
}

pub const USAGE: &str =
    "usage: conn add TYPE.NAME [KEY=VALUE...] [--from FILE] [--system] [--dry-run]";

/// `conn add`. Returns the text to print.
pub fn add(system_dir: Option<&Path>, ish_home: &Path, args: &[&str]) -> Result<String, String> {
    let mut from = None;
    let mut dry = false;
    let mut system = false;
    let mut id = None;
    let mut given: Vec<(&str, &str)> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "--dry-run" => dry = true,
            "--system" => system = true,
            "--from" => from = Some(*it.next().ok_or("--from needs a file")?),
            a if a.starts_with("--from=") => from = a.strip_prefix("--from="),
            a if a.starts_with("--") => return Err(format!("unknown option {a}")),
            a => match a.split_once('=') {
                Some(pair) => given.push(pair),
                None if id.is_none() => id = Some(a),
                None => return Err(USAGE.into()),
            },
        }
    }
    let (kind, name) = id.and_then(|i| i.split_once('.')).ok_or(USAGE)?;
    let valid = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if !valid(kind) || !valid(name) {
        return Err("TYPE and NAME use letters, digits, '-' and '_'".into());
    }

    let dir = if system {
        system_dir.ok_or("there is no system directory on this platform")?
    } else {
        ish_home
    };
    let path = dir.join(FILE_NAME);
    let old = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if connections::parse(&old, &path, !system)?
        .iter()
        .any(|c| c.kind == kind && c.name == name)
    {
        return Err(format!(
            "{kind}.{name} is already in {}; edit it there",
            path.display()
        ));
    }

    let found = match from {
        Some(file) => from_file(kind, name, &expand_home(file))?,
        None => {
            let host = given.iter().find(|(k, _)| k.trim() == "host");
            let via = given.iter().any(|(k, _)| k.trim() == "via");
            discover(kind, name, host.map(|(_, v)| v.trim()), via)
        }
    };
    let mut lines: Vec<(String, String, Option<PathBuf>)> = given
        .iter()
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string(), None))
        .collect();
    let known = known_keys(kind);
    for (k, v, file) in found.keys {
        let fits = known.map_or(true, |keys| keys.contains(&k.as_str()));
        if fits && !lines.iter().any(|(n, _, _)| *n == k) {
            lines.push((k, v, Some(file)));
        }
    }
    if lines.is_empty() {
        let mut msg = format!(
            "nothing found for {kind}.{name}; give KEY=VALUE (such as host=...) or --from FILE"
        );
        for n in found.notes {
            msg.push_str(&format!("\n  {n}"));
        }
        return Err(msg);
    }

    // The type's own order: host first.
    lines.sort_by_key(|(k, _, _)| {
        known
            .and_then(|keys| keys.iter().position(|n| n == k))
            .unwrap_or(usize::MAX)
    });

    let mut section = format!("[{kind}.{name}]\n");
    for (k, v, _) in &lines {
        section.push_str(&format!("{k} = {v}\n"));
    }
    // Refuse anything the file could not be read back with, such as `password=`.
    let mut text = old;
    if !text.is_empty() {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
    }
    text.push_str(&section);
    connections::parse(&text, &path, !system)?;

    let mut out = section;
    for (k, _, file) in &lines {
        if let Some(f) = file {
            out.push_str(&format!("# {k} from {}\n", f.display()));
        }
    }
    for n in &found.notes {
        out.push_str(&format!("# note: {n}\n"));
    }
    if dry {
        out.push_str(&format!("# not written (--dry-run): {}\n", path.display()));
    } else {
        write(&path, &text, system).map_err(|e| format!("{}: {e}", path.display()))?;
        out.push_str(&format!("# added to {}\n", path.display()));
    }
    Ok(out)
}

/// Replace the file in one step. A new user file is private; a system one is
/// readable by everyone.
fn write(path: &Path, text: &str, system: bool) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{FILE_NAME}.{}", std::process::id()));
    let mode = std::fs::metadata(path)
        .ok()
        .and_then(|m| crate::sys::file_mode(&m))
        .unwrap_or(if system { 0o644 } else { 0o600 });
    let result = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| crate::sys::set_file_mode(&tmp, mode & 0o7777))
        .and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(f: &'a Found, key: &str) -> Option<&'a str> {
        f.keys
            .iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, v, _)| v.as_str())
    }

    fn run(format: Format, name: &str, text: &str) -> Found {
        let mut f = Found::default();
        read_as(format, name, text, Path::new("f"), &mut f);
        f
    }

    #[test]
    fn ssh_config_blocks() {
        let text = "Host other\n  HostName no\nHost web w2\n  HostName = web1\n  User deploy\n  IdentityFile \"~/.ssh/a b\"\nHost *\n  Port 22\n";
        let f = run(Format::SshConfig, "web", text);
        assert_eq!(get(&f, "host"), Some("web1"));
        assert_eq!(get(&f, "key"), Some("~/.ssh/a b"));
        assert_eq!(get(&f, "port"), None);
        assert_eq!(
            get(&run(Format::SshConfig, "w2", "Host w2\n"), "host"),
            Some("w2")
        );
        assert!(run(Format::SshConfig, "none", text).keys.is_empty());
    }

    #[test]
    fn urls_drop_the_password() {
        let mut f = Found::default();
        from_urls(
            "postgres",
            "A=1\nexport DATABASE_URL=\"postgresql://bob:p%40ss@db:6000/shop?sslmode=require\"\n",
            Path::new(".env"),
            &mut f,
        );
        assert_eq!(get(&f, "host"), Some("db"));
        assert_eq!(get(&f, "user"), Some("bob"));
        assert_eq!(get(&f, "database"), Some("shop"));
        assert_eq!(get(&f, "sslmode"), Some("require"));
        assert!(!format!("{f:?}").contains("p%40ss"));
        assert!(f.notes[0].contains("not copied"));
        let mut f = Found::default();
        from_urls(
            "redis",
            "url: redis://:pw@[::1]:7000/2\n",
            Path::new("c"),
            &mut f,
        );
        assert_eq!(get(&f, "host"), Some("::1"));
        assert_eq!(get(&f, "port"), Some("7000"));
    }

    #[test]
    fn server_files() {
        let f = run(
            Format::PostgresqlConf,
            "a",
            "#port = 1\nport = 5433 # x\nlisten_addresses = '*'\n",
        );
        assert_eq!(
            (get(&f, "port"), get(&f, "host")),
            (Some("5433"), Some("127.0.0.1"))
        );
        let f = run(
            Format::RedisConf,
            "a",
            "bind 10.0.0.5 -::1\nport 6390\nrequirepass hunter2\n",
        );
        assert_eq!(get(&f, "host"), Some("10.0.0.5"));
        assert!(!format!("{f:?}").contains("hunter2"));
        let f = run(
            Format::MyCnf,
            "a",
            "[client]\nuser=bob\npassword=hunter2\n[mysqld]\nport=3307\nuser=mysql\n",
        );
        assert_eq!(
            (get(&f, "user"), get(&f, "port")),
            (Some("bob"), Some("3307"))
        );
        assert!(!format!("{f:?}").contains("hunter2"));
        let f = run(
            Format::MongodConf,
            "a",
            "storage:\n  port: 1\nnet:\n  port: 27018\n  bindIp: 0.0.0.0\n  tls:\n    mode: requireTLS\n",
        );
        assert_eq!(
            (get(&f, "port"), get(&f, "tls")),
            (Some("27018"), Some("yes"))
        );
    }
}
