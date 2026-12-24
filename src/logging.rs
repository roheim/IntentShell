//! Activity log for `ish`, rotated by `logrotate`.
//!
//! The `ish` binary appends one line per session event or command to
//! `$INTENTSHELL_HOME/logs/ish.log`. `INTENTSHELL_LOG=off` turns it off.
//!
//! Every user has their own log, readable only by them, and each line names
//! the user. Nothing is written when the state directory belongs to someone
//! else (`sudo` that keeps `HOME`): root must not create or append to files
//! inside another user's directory.
//!
//! The log is per user, so ish does not need root to rotate it: it keeps a
//! `logrotate.conf` next to the log and runs `logrotate` on it at most once a
//! day. On macOS the same configuration is also placed in Homebrew's
//! `etc/logrotate.d`, so `brew services start logrotate` rotates it too. The
//! rule is size based, so it does not matter which of the two runs first.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Longest command text kept in one log line, in characters.
const MAX_COMMAND_CHARS: usize = 1000;
/// How often ish runs `logrotate` itself.
const ROTATE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// False when `INTENTSHELL_LOG` is `off`, `0`, `false` or `no`.
pub fn enabled() -> bool {
    match env::var("INTENTSHELL_LOG") {
        Ok(v) => !matches!(
            v.to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        ),
        Err(_) => true,
    }
}

pub fn log_dir(ish_home: &Path) -> PathBuf {
    ish_home.join("logs")
}

pub fn log_path(ish_home: &Path) -> PathBuf {
    log_dir(ish_home).join("ish.log")
}

/// Create the log directory, readable by its owner only. `logrotate` refuses
/// to rotate inside a group- or world-writable directory, whatever the umask.
fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.is_dir() {
        fs::create_dir_all(dir)?;
        let _ = crate::sys::set_file_mode(dir, 0o700);
    }
    Ok(())
}

/// Append `message` to the log. Failures are ignored: logging must never get
/// in the way of the shell.
pub fn write(ish_home: &Path, level: &str, message: &str) {
    if !enabled() || !crate::sys::owned_by_me(ish_home) || ensure_dir(&log_dir(ish_home)).is_err() {
        return;
    }
    let path = log_path(ish_home);
    let new = !path.exists();
    let line = format!(
        "{} {level} ish[{}] user={}: {}\n",
        timestamp(now_unix()),
        std::process::id(),
        user_field(),
        one_line(message)
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        if new {
            let _ = crate::sys::set_file_mode(&path, 0o600);
        }
        // One write per line keeps lines from concurrent shells apart.
        let _ = f.write_all(line.as_bytes());
    }
}

/// The user's name, plus who ran `sudo` when that is how they got here.
fn user_field() -> String {
    let user = crate::sys::user_name();
    match env::var("SUDO_USER") {
        Ok(by) if !by.is_empty() && by != user => format!("{user} sudo_user={}", one_line(&by)),
        _ => user,
    }
}

/// The log message for a command that finished: `what status=N cwd="..." cmd="..."`.
pub fn command_message(what: &str, command: &str, cwd: &Path, status: i32) -> String {
    let mut cmd = redact(command.trim());
    if let Some((end, _)) = cmd.char_indices().nth(MAX_COMMAND_CHARS) {
        cmd.truncate(end);
        cmd.push_str("...");
    }
    format!(
        "{what} status={status} cwd=\"{}\" cmd=\"{cmd}\"",
        cwd.display()
    )
}

/// Escape control characters so one entry is always one line.
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Split into words and the whitespace between them, keeping quoted text whole.
fn split_words(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quote, mut escaped) = (0, None::<char>, false);
    let mut in_space = false;
    for (i, c) in s.char_indices() {
        let space = quote.is_none() && !escaped && c.is_whitespace();
        if i > start && space != in_space {
            parts.push(&s[start..i]);
            start = i;
        }
        in_space = space;
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && (c == '"' || c == '\'') {
            quote = Some(c);
        }
    }
    if start < s.len() {
        parts.push(&s[start..]);
    }
    parts
}

fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    [
        "PASSWORD",
        "PASSWD",
        "SECRET",
        "TOKEN",
        "APIKEY",
        "API_KEY",
        "API-KEY",
        "ACCESS_KEY",
    ]
    .iter()
    .any(|k| n.contains(k))
}

/// `scheme://user:password@host` -> `scheme://user:***@host`.
fn redact_url(word: &str) -> Option<String> {
    let start = word.find("://")? + 3;
    let authority = &word[start..];
    let authority = &authority[..authority.find('/').unwrap_or(authority.len())];
    let at = authority.rfind('@')?;
    let colon = authority[..at].find(':')?;
    Some(format!(
        "{}***{}",
        &word[..start + colon + 1],
        &word[start + at..]
    ))
}

/// Best-effort removal of passwords and tokens before a command is logged:
/// `NAME=value` and `--name value` with a secret-looking name, `Bearer x`, and
/// passwords inside URLs.
pub fn redact(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut hide_next = false;
    for part in split_words(command) {
        if part.trim().is_empty() {
            out.push_str(part);
            continue;
        }
        if hide_next {
            hide_next = false;
            out.push_str("***");
            continue;
        }
        let bare = part.trim_matches(|c| c == '"' || c == '\'');
        if let Some((name, value)) = part.split_once('=') {
            if !value.is_empty() && is_secret_name(name) {
                out.push_str(name);
                out.push_str("=***");
                continue;
            }
        }
        if (bare.starts_with("--") && !bare.contains('=') && is_secret_name(bare))
            || bare.eq_ignore_ascii_case("bearer")
        {
            hide_next = true;
        } else if bare.to_ascii_lowercase().starts_with("authorization:")
            || bare.to_ascii_lowercase().starts_with("bearer ")
        {
            // A whole quoted header: drop it rather than parse it.
            out.push_str("\"***\"");
            continue;
        }
        match redact_url(part) {
            Some(r) => out.push_str(&r),
            None => out.push_str(part),
        }
    }
    out
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `YYYY-MM-DDTHH:MM:SSZ` (UTC).
pub fn timestamp(unix: u64) -> String {
    let (days, secs) = (unix / 86_400, unix % 86_400);
    // Howard Hinnant's civil-from-days, for days since 1970-01-01.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// The `logrotate` rule for `log`, or `None` if the path cannot be written
/// safely into a configuration file.
pub fn rotation_config(log: &Path) -> Option<String> {
    let path = log.to_str()?;
    if path.contains(['"', '\n', '*', '?', '[']) {
        return None;
    }
    Some(format!(
        "# Written by ish; changes are overwritten.\n\
         \"{path}\" {{\n    \
             size 1M\n    \
             rotate 5\n    \
             compress\n    \
             delaycompress\n    \
             missingok\n    \
             notifempty\n    \
             nocreate\n\
         }}\n"
    ))
}

/// Write `content` to `path` unless it is already there. `logrotate` ignores
/// configuration files that others can write to, so the mode is set too.
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if fs::read_to_string(path).ok().as_deref() != Some(content) {
        fs::write(path, content)?;
        crate::sys::set_file_mode(path, 0o644)?;
    }
    Ok(())
}

/// Put the rule in `<prefix>/etc/logrotate.d` for the first Homebrew prefix
/// that has one. Returns the file written.
///
/// Only the user who owns that directory is registered: Homebrew's service
/// runs as them, and `logrotate` rejects configuration files owned by others.
/// Other users' logs are rotated by their own `ish`.
pub fn register_with_homebrew(prefixes: &[PathBuf], user: &str, config: &str) -> Option<PathBuf> {
    let dir = prefixes
        .iter()
        .map(|p| p.join("etc").join("logrotate.d"))
        .find(|d| d.is_dir())?;
    if !crate::sys::owned_by_me(&dir) {
        return None;
    }
    let file = dir.join(format!("intentshell-{user}"));
    write_if_changed(&file, config).ok()?;
    Some(file)
}

fn homebrew_prefixes() -> Vec<PathBuf> {
    env::var_os("HOMEBREW_PREFIX")
        .map(PathBuf::from)
        .into_iter()
        .chain(["/opt/homebrew", "/usr/local"].map(PathBuf::from))
        .collect()
}

/// `logrotate` usually lives in an `sbin` directory that is not on a normal
/// user's `PATH`.
pub fn find_logrotate() -> Option<PathBuf> {
    crate::shell::Shell::find_executable("logrotate").or_else(|| {
        [
            "/usr/sbin",
            "/sbin",
            "/usr/local/sbin",
            "/opt/homebrew/sbin",
            "/opt/homebrew/opt/logrotate/sbin",
            "/usr/local/opt/logrotate/sbin",
        ]
        .iter()
        .map(|d| Path::new(d).join("logrotate"))
        .find(|p| crate::shell::is_executable(p))
    })
}

fn due(stamp: &Path) -> bool {
    match fs::metadata(stamp).and_then(|m| m.modified()) {
        Ok(t) => t.elapsed().map(|e| e >= ROTATE_EVERY).unwrap_or(true),
        Err(_) => true,
    }
}

/// Hook the log up to `logrotate`, if it is installed (never on Windows).
pub fn setup_rotation(ish_home: &Path) {
    if cfg!(windows) || !enabled() || !crate::sys::owned_by_me(ish_home) {
        return;
    }
    let Some(logrotate) = find_logrotate() else {
        return;
    };
    // logrotate runs from other directories, so the paths must be absolute.
    let home = match env::current_dir() {
        Ok(cwd) => cwd.join(ish_home),
        Err(_) => ish_home.to_path_buf(),
    };
    let dir = log_dir(&home);
    let Some(config) = rotation_config(&log_path(&home)) else {
        return;
    };
    let conf = dir.join("logrotate.conf");
    if ensure_dir(&dir).is_err() || write_if_changed(&conf, &config).is_err() {
        return;
    }
    // Only the default state directory goes into Homebrew's configuration, so
    // throwaway INTENTSHELL_HOMEs do not replace the real entry.
    if cfg!(target_os = "macos") && env::var_os("INTENTSHELL_HOME").is_none() {
        register_with_homebrew(&homebrew_prefixes(), &crate::sys::user_name(), &config);
    }
    let stamp = dir.join("logrotate.stamp");
    if !due(&stamp) || fs::write(&stamp, "").is_err() {
        return;
    }
    let result = Command::new(logrotate)
        .arg("-s")
        .arg(dir.join("logrotate.state"))
        .arg(&conf)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !matches!(result, Ok(s) if s.success()) {
        write(&home, "warn", "logrotate failed; see logs/logrotate.conf");
    }
}
