//! Named connections for SSH, databases and more.
//!
//! Two data files are read and merged: a system-wide `connections.conf`
//! (`/etc/ish`, `%ProgramData%\ish`) and a per-user one in `$INTENTSHELL_HOME`.
//! See `docs/src/connections.md`.
//!
//! A native module says which connection type it takes with a manifest line:
//!
//! ```text
//! connection: postgres host=PGDB_HOST password=PGDB_PASSWORD
//! connection-unset: PGHOST PGSERVICE
//! connection-override: --host
//! ```
//!
//! The shell then handles `--conn NAME` for the module's commands. A module
//! that needs more than environment variables (like `ssh`) calls [`load`].

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::table::Table;

pub const FILE_NAME: &str = "connections.conf";

const PASSWORD_KEYS: [&str; 3] = ["password_file", "password_env", "password_command"];
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Keys of the built-in types. Other types (third-party modules) take any key.
pub(crate) fn known_keys(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "ssh" => &["host", "user", "port", "key", "jump", "groups"],
        "postgres" => &[
            "host",
            "port",
            "user",
            "database",
            "sslmode",
            "sslrootcert",
            "via",
        ],
        "mysql" => &["host", "port", "user", "socket", "ssl_ca", "via"],
        "mongodb" => &["host", "port", "user", "authdb", "tls", "tls_ca", "via"],
        "redis" => &["host", "port", "user", "database", "via"],
        _ => return None,
    })
}

/// One setting and the file it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub value: String,
    pub file: PathBuf,
    /// True when it came from the per-user file.
    pub user: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Connection {
    pub kind: String,
    pub name: String,
    pub keys: BTreeMap<String, Setting>,
    /// The per-user file has a section of this name.
    pub user_defined: bool,
}

impl Connection {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.keys.get(key).map(|s| s.value.as_str())
    }
    pub fn is_default(&self) -> bool {
        self.get("default") == Some("yes")
    }
    /// The password this connection points to. Runs `password_command`.
    pub fn password(&self) -> Result<Option<String>, String> {
        let id = format!("{}.{}", self.kind, self.name);
        let secret = if let Some(f) = self.get("password_file") {
            read_secret_file("password_file", &expand_home(f)).map_err(|e| format!("{id}: {e}"))?
        } else if let Some(var) = self.get("password_env") {
            std::env::var(var).map_err(|_| format!("{id}: password_env: {var} is not set"))?
        } else if let Some(cmd) = self.get("password_command") {
            run_secret_command(cmd).map_err(|e| format!("{id}: password_command: {e}"))?
        } else {
            return Ok(None);
        };
        let secret = secret.trim_end_matches(['\n', '\r']).to_string();
        if secret.is_empty() {
            return Err(format!("{id}: the password is empty"));
        }
        if secret.chars().any(|c| c.is_control()) {
            return Err(format!("{id}: the password has a control character"));
        }
        Ok(Some(secret))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Connections {
    map: BTreeMap<(String, String), Connection>,
    /// The system and user paths, and whether each was read.
    pub files: Vec<(PathBuf, bool)>,
}

impl Connections {
    pub fn iter(&self) -> impl Iterator<Item = &Connection> {
        self.map.values()
    }
    pub fn find(&self, kind: &str, name: &str) -> Option<&Connection> {
        self.map.get(&(kind.to_string(), name.to_string()))
    }
    /// The default of a type: the user file's choice beats the system file's.
    pub fn default_for(&self, kind: &str) -> Option<&Connection> {
        let all: Vec<&Connection> = self
            .iter()
            .filter(|c| c.kind == kind && c.is_default())
            .collect();
        all.iter()
            .find(|c| c.keys["default"].user)
            .or_else(|| all.first())
            .copied()
    }
}

/// Read both files. Missing files are fine; anything wrong in one is an error.
pub fn load(system_dir: Option<&Path>, ish_home: &Path) -> Result<Connections, String> {
    let mut out = Connections::default();
    let system = system_dir.map(|d| (d.join(FILE_NAME), false));
    for (path, user) in system.into_iter().chain([(ish_home.join(FILE_NAME), true)]) {
        let read = match std::fs::read_to_string(&path) {
            Ok(text) => {
                if std::fs::metadata(&path)
                    .ok()
                    .and_then(|m| crate::sys::file_mode(&m))
                    .is_some_and(|mode| mode & 0o002 != 0)
                {
                    return Err(format!(
                        "{} is world-writable; refusing to read it",
                        path.display()
                    ));
                }
                merge(&mut out, parse(&text, &path, user)?);
                true
            }
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        out.files.push((path, read));
    }
    Ok(out)
}

/// Load the files the way the shell would, for a module process.
pub fn load_standard(ish_home: &Path) -> Result<Connections, String> {
    let (_, _, system) = crate::modules::standard_dirs(
        crate::modules::Os::current(),
        &crate::modules::Env::from_env(),
    );
    load(system.as_deref(), ish_home)
}

fn merge(into: &mut Connections, sections: Vec<Connection>) {
    for new in sections {
        let slot = into
            .map
            .entry((new.kind.clone(), new.name.clone()))
            .or_insert_with(|| Connection {
                kind: new.kind.clone(),
                name: new.name.clone(),
                ..Connection::default()
            });
        slot.user_defined |= new.user_defined;
        // The three password keys count as one setting.
        if PASSWORD_KEYS.iter().any(|k| new.keys.contains_key(*k)) {
            for k in PASSWORD_KEYS {
                slot.keys.remove(k);
            }
        }
        slot.keys.extend(new.keys);
    }
}

pub(crate) fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn boolean(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "yes" | "true" | "on" | "1" => Some(true),
        "no" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// Parse one file into its sections.
pub fn parse(text: &str, path: &Path, user: bool) -> Result<Vec<Connection>, String> {
    let mut out: Vec<Connection> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let fail = |m: String| format!("{}:{}: {m}", path.display(), i + 1);
        let line = raw.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(head) = line.strip_prefix('[') {
            let (kind, name) = head
                .strip_suffix(']')
                .and_then(|h| h.split_once('.'))
                .filter(|(k, n)| valid_name(k) && valid_name(n))
                .ok_or_else(|| fail("expected [type.name]".into()))?;
            if out.iter().any(|c| c.kind == kind && c.name == name) {
                return Err(fail(format!("[{kind}.{name}] appears twice")));
            }
            out.push(Connection {
                kind: kind.to_string(),
                name: name.to_string(),
                keys: BTreeMap::new(),
                user_defined: user,
            });
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(fail("expected key = value".into()));
        };
        let (key, mut value) = (key.trim().to_string(), value.trim().to_string());
        let Some(section) = out.last_mut() else {
            return Err(fail("a setting before the first [type.name]".into()));
        };
        let kind = section.kind.clone();
        if key == "password" {
            return Err(fail(
                "passwords are not stored here; use password_file, password_env or password_command"
                    .into(),
            ));
        }
        let is_password = PASSWORD_KEYS.contains(&key.as_str());
        if let Some(keys) = known_keys(&kind) {
            let extra = kind != "ssh" && (is_password || key == "default");
            if !extra && !keys.contains(&key.as_str()) {
                return Err(fail(format!("unknown key '{key}' for {kind}")));
            }
        }
        if value.is_empty() {
            return Err(fail(format!("'{key}' has no value")));
        }
        if value.chars().any(|c| c.is_control()) {
            return Err(fail(format!("'{key}' has a control character")));
        }
        match key.as_str() {
            "host" | "user" | "jump" | "via" if value.starts_with('-') => {
                return Err(fail(format!("'{key}' must not start with '-'")));
            }
            "port" if value.parse::<u16>().is_err() => {
                return Err(fail(format!("invalid port '{value}'")));
            }
            "groups" if kind == "ssh" => {
                crate::connections_run::check_groups(&value).map_err(fail)?;
            }
            "default" | "tls" => {
                let b = boolean(&value).ok_or_else(|| fail(format!("'{key}' is yes or no")))?;
                value = if b { "yes" } else { "no" }.to_string();
            }
            _ => {}
        }
        if is_password && PASSWORD_KEYS.iter().any(|k| section.keys.contains_key(*k)) {
            return Err(fail("only one password_* key per connection".into()));
        }
        let setting = Setting {
            value,
            file: path.to_path_buf(),
            user,
        };
        if section.keys.insert(key.clone(), setting).is_some() {
            return Err(fail(format!("'{key}' appears twice")));
        }
    }
    let mut defaults: Vec<&str> = Vec::new();
    for c in out.iter().filter(|c| c.is_default()) {
        if defaults.contains(&c.kind.as_str()) {
            return Err(format!(
                "{}: more than one default {} connection",
                path.display(),
                c.kind
            ));
        }
        defaults.push(&c.kind);
    }
    Ok(out)
}

/// `~` and `~/...` relative to the home directory.
pub fn expand_home(s: &str) -> PathBuf {
    match (s.strip_prefix('~'), crate::sys::home_dir()) {
        (Some(""), Some(h)) => h,
        (Some(rest), Some(h)) if rest.starts_with(['/', '\\']) => h.join(&rest[1..]),
        _ => PathBuf::from(s),
    }
}

/// Read a secret from a file that only its owner can read; `key` is the
/// setting that named it.
pub(crate) fn read_secret_file(key: &str, path: &Path) -> Result<String, String> {
    let fail = |e: std::io::Error| format!("{key} {}: {e}", path.display());
    let meta = std::fs::metadata(path).map_err(fail)?;
    if crate::sys::file_mode(&meta).is_some_and(|mode| mode & 0o077 != 0) {
        return Err(format!(
            "{key} {} can be read by others (chmod 600 it)",
            path.display()
        ));
    }
    std::fs::read_to_string(path).map_err(fail)
}

/// Words of a command line: quotes group, nothing else is special.
fn split_words(s: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_with(String::new).push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_with(String::new);
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_with(String::new).push(c),
        }
    }
    if quote.is_some() {
        return Err("unterminated quote".into());
    }
    words.extend(word);
    Ok(words)
}

pub(crate) fn run_secret_command(line: &str) -> Result<String, String> {
    let words = split_words(line)?;
    let (prog, args) = words.split_first().ok_or("empty command")?;
    let mut command = Command::new(prog);
    command.args(args).stdout(Stdio::piped());
    crate::sys::restore_sigint_in_child(&mut command);
    let mut child = command.spawn().map_err(|e| format!("{prog}: {e}"))?;
    let mut pipe = child.stdout.take().ok_or("no output pipe")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let read = pipe.read_to_string(&mut out);
        let _ = tx.send(read.map(|_| out));
    });
    let start = Instant::now();
    let output = rx.recv_timeout(COMMAND_TIMEOUT);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => {
                return Err(format!("{prog} failed ({status})"))
            }
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < COMMAND_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{prog} timed out"));
            }
        }
    }
    match output {
        Ok(Ok(out)) => Ok(out),
        _ => Err(format!("could not read the output of {prog}")),
    }
}

// ------------------------------------------------------ module settings ----

/// What a module declared in its manifest.
#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub kind: String,
    /// (connection key, environment variable).
    pub vars: Vec<(String, String)>,
    /// Further variables a named connection must not inherit.
    pub unset: Vec<String>,
    /// Options that pick a server by hand, so the default must not apply.
    pub overrides: Vec<String>,
}

fn valid_var(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

impl Spec {
    /// The value of a `connection:` manifest line.
    pub fn parse(value: &str) -> Option<Spec> {
        let mut words = value.split_whitespace();
        let kind = words.next().filter(|k| valid_name(k))?.to_string();
        let vars = words
            .filter_map(|w| w.split_once('='))
            .filter(|(k, v)| !k.is_empty() && valid_var(v))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Some(Spec {
            kind,
            vars,
            unset: Vec::new(),
            overrides: Vec::new(),
        })
    }

    /// Add the variables of a `connection-unset:` manifest line.
    pub fn add_unset(&mut self, value: &str) {
        self.unset.extend(
            value
                .split_whitespace()
                .filter(|v| valid_var(v))
                .map(String::from),
        );
    }

    /// Does the module have a variable for this key?
    pub fn takes(&self, key: &str) -> bool {
        self.vars.iter().any(|(k, _)| k == key)
    }

    /// Every variable that describes a connection of this type.
    pub fn all_vars(&self) -> impl Iterator<Item = &str> {
        self.vars
            .iter()
            .map(|(_, v)| v.as_str())
            .chain(self.unset.iter().map(String::as_str))
    }

    /// The variables to set for a connection.
    pub fn env_for(&self, c: &Connection) -> Result<Vec<(String, String)>, String> {
        let mut env = Vec::new();
        for (key, var) in &self.vars {
            let value = match key.as_str() {
                "password" => c.password()?,
                "tls" => c
                    .get("tls")
                    .map(|v| if v == "yes" { "1" } else { "0" }.to_string()),
                _ => c.get(key).map(String::from),
            };
            if let Some(v) = value {
                env.push((var.clone(), v));
            }
        }
        Ok(env)
    }
}

/// Take `--conn NAME` / `--conn=NAME` (before any `--`) out of a command's arguments.
pub fn take_conn_option(args: &mut Vec<String>) -> Result<Option<String>, String> {
    let mut name = None;
    let mut i = 0;
    while i < args.len() && args[i] != "--" {
        let found = if args[i] == "--conn" {
            args.remove(i);
            if i >= args.len() {
                return Err("--conn needs a connection name".into());
            }
            Some(args.remove(i))
        } else if let Some(v) = args[i].strip_prefix("--conn=") {
            let v = v.to_string();
            args.remove(i);
            Some(v)
        } else {
            i += 1;
            None
        };
        if let Some(n) = found {
            if n.is_empty() {
                return Err("--conn needs a connection name".into());
            }
            name = Some(n);
        }
    }
    Ok(name)
}

// ------------------------------------------------------------- builtin ----

const USAGE: &str =
    "usage: conn list [TYPE] [--json] | conn show [TYPE.]NAME | conn files | conn add TYPE.NAME | conn run NAME|@GROUP... -- COMMAND";

/// The `conn` builtin.
pub fn cmd(shell: &mut crate::shell::Shell, args: &[String]) -> i32 {
    if args.first().map(String::as_str) == Some("add") {
        let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
        return match crate::connections_import::add(
            shell.system_dir.as_deref(),
            &shell.intentshell_home,
            &rest,
        ) {
            Ok(text) => {
                out!("{text}");
                0
            }
            Err(e) => {
                errln!("conn: {e}");
                1
            }
        };
    }
    if args.first().map(String::as_str) == Some("run") {
        return crate::connections_run::cmd(shell, &args[1..]);
    }
    let json = args.iter().any(|a| a == "--json");
    let rest: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| *a != "--json")
        .collect();
    let result = load(shell.system_dir.as_deref(), &shell.intentshell_home)
        .and_then(|all| report(&all, &rest));
    match result {
        Ok(table) => {
            table.emit(json);
            0
        }
        Err(e) => {
            errln!("conn: {e}");
            1
        }
    }
}

fn report(all: &Connections, args: &[&str]) -> Result<Table, String> {
    match args {
        [] | ["list"] | ["list", _] => {
            let kind = args.get(1);
            let mut t = Table::new(vec![
                "Type", "Name", "Host", "Via", "Default", "From", "Groups",
            ]);
            for c in all.iter().filter(|c| kind.map_or(true, |k| c.kind == *k)) {
                let mut from: Vec<&str> = c
                    .keys
                    .values()
                    .map(|s| if s.user { "user" } else { "system" })
                    .collect();
                from.sort_unstable();
                from.dedup();
                let default = all.default_for(&c.kind).is_some_and(|d| d.name == c.name);
                t.add_row(vec![
                    c.kind.clone(),
                    c.name.clone(),
                    c.get("host").unwrap_or("").to_string(),
                    c.get("via").unwrap_or("").to_string(),
                    if default { "yes" } else { "" }.to_string(),
                    from.join("+"),
                    c.get("groups").unwrap_or("").to_string(),
                ]);
            }
            Ok(t)
        }
        ["show", id] => {
            let found: Vec<&Connection> = all
                .iter()
                .filter(|c| c.name == *id || format!("{}.{}", c.kind, c.name) == *id)
                .collect();
            let c = match found.as_slice() {
                [c] => c,
                [] => return Err(format!("no connection named '{id}'")),
                _ => return Err(format!("'{id}' is ambiguous; use TYPE.{id}")),
            };
            // Settings only say where a password comes from, never what it is.
            let mut t = Table::new(vec!["Key", "Value", "File"]);
            for (k, s) in &c.keys {
                t.add_row(vec![
                    k.clone(),
                    s.value.clone(),
                    s.file.display().to_string(),
                ]);
            }
            Ok(t)
        }
        ["files"] => {
            let mut t = Table::new(vec!["File", "Read"]);
            for (path, read) in &all.files {
                t.add_row(vec![
                    path.display().to_string(),
                    if *read { "yes" } else { "not found" }.to_string(),
                ]);
            }
            Ok(t)
        }
        _ => Err(USAGE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(system: &str, user: &str) -> Connections {
        let mut c = Connections::default();
        merge(
            &mut c,
            parse(system, Path::new("system"), false).expect("system"),
        );
        merge(&mut c, parse(user, Path::new("user"), true).expect("user"));
        c
    }

    fn error(text: &str) -> String {
        parse(text, Path::new("f"), true).expect_err("should fail")
    }

    #[test]
    fn user_section_wins_key_by_key() {
        let c = build(
            "[postgres.prod]\nhost = db\nuser = app\npassword_command = x y\n",
            "# mine\n[postgres.prod]\nuser = david\npassword_env = PW\n",
        );
        let p = c.find("postgres", "prod").unwrap();
        assert_eq!(p.get("host"), Some("db"));
        assert_eq!(p.get("user"), Some("david"));
        assert_eq!(p.get("password_env"), Some("PW"));
        assert_eq!(p.get("password_command"), None);
        assert!(p.user_defined);
    }

    #[test]
    fn many_of_a_type_and_the_same_name_across_types() {
        let c = build(
            "",
            "[ssh.web]\nhost=a\n[ssh.backup]\nhost=b\n[redis.web]\nhost=c\n",
        );
        assert_eq!(c.iter().count(), 3);
        assert_eq!(c.find("ssh", "web").unwrap().get("host"), Some("a"));
        assert_eq!(c.find("redis", "web").unwrap().get("host"), Some("c"));
    }

    #[test]
    fn defaults() {
        let sys = "[redis.a]\ndefault = yes\n";
        assert_eq!(build(sys, "").default_for("redis").unwrap().name, "a");
        let c = build(sys, "[redis.b]\ndefault = true\n");
        assert_eq!(c.default_for("redis").unwrap().name, "b");
        let c = build(sys, "[redis.a]\ndefault = no\n");
        assert!(c.default_for("redis").is_none());
    }

    #[test]
    fn refused_input() {
        assert!(error("[postgres.a]\npassword = x\n").contains("not stored here"));
        assert!(error("[postgres.a]\nhots = x\n").contains("unknown key"));
        assert!(error("[ssh.a]\ndefault = yes\n").contains("unknown key"));
        assert!(error("host = x\n").contains("before the first"));
        assert!(error("[nodot]\n").contains("f:1"));
        assert!(error("[ssh.a]\nhost = -oProxyCommand=x\n").contains("start with"));
        assert!(error("[redis.a]\nvia = -oProxyCommand=x\n").contains("start with"));
        assert!(error("[ssh.a]\nvia = b\n").contains("unknown key"));
        assert!(error("[redis.a]\nport = many\n").contains("invalid port"));
        assert!(error("[redis.a]\npassword_env=A\npassword_file=b\n").contains("only one"));
        assert!(error("[redis.a]\ndefault=yes\n[redis.b]\ndefault=yes\n").contains("more than one"));
        assert!(parse("[mine.a]\nanything = 1\n", Path::new("f"), true).is_ok());
    }

    #[test]
    fn conn_option_and_words() {
        let mut a: Vec<String> = ["x", "--conn", "p", "--", "--conn=q"]
            .map(String::from)
            .to_vec();
        assert_eq!(take_conn_option(&mut a).unwrap().as_deref(), Some("p"));
        assert_eq!(a, ["x", "--", "--conn=q"]);
        assert!(take_conn_option(&mut vec!["--conn".to_string()]).is_err());
        assert_eq!(
            split_words("op read 'a b' \"\" c:\\d").unwrap(),
            ["op", "read", "a b", "", "c:\\d"]
        );
    }
}
