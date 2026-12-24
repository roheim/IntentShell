use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use intentshell::logging;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ish-log-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn ish(home: &Path, args: &[&str], log: Option<&str>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ish"));
    cmd.arg("--norc")
        .args(args)
        .env("INTENTSHELL_HOME", home)
        .env_remove("INTENTSHELL_LOG");
    if let Some(v) = log {
        cmd.env("INTENTSHELL_LOG", v);
    }
    cmd.output().expect("run ish");
}

fn read_log(home: &Path) -> String {
    fs::read_to_string(logging::log_path(home)).unwrap_or_default()
}

#[test]
fn commands_are_logged_one_per_line() {
    let home = temp_dir("run");
    ish(&home, &["-c", "echo one\nfalse"], None);
    let log = read_log(&home);
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains(" info ish["), "{log}");
    assert!(log.contains("run mode=command status=1 "), "{log}");
    assert!(log.contains("cmd=\"echo one\\nfalse\""), "{log}");
}

#[test]
fn each_line_names_the_user() {
    let home = temp_dir("user");
    ish(&home, &["-c", "true"], None);
    let want = format!(" user={}", intentshell::sys::user_name());
    assert!(read_log(&home).contains(&want), "{}", read_log(&home));
}

/// `sudo` can keep the caller's HOME. Only root can set the situation up.
#[cfg(unix)]
#[test]
fn nothing_is_written_in_another_users_directory() {
    let home = temp_dir("other");
    if std::os::unix::fs::chown(&home, Some(65534), None).is_err() {
        eprintln!("not root, skipped");
        return;
    }
    ish(&home, &["-c", "true"], None);
    assert!(!logging::log_dir(&home).exists());
}

#[test]
fn logging_can_be_turned_off() {
    let home = temp_dir("off");
    ish(&home, &["-c", "echo one"], Some("off"));
    assert!(!logging::log_dir(&home).exists());
}

#[test]
fn secrets_are_redacted() {
    for (input, want) in [
        ("export API_KEY=abc123", "export API_KEY=***"),
        ("DB_PASSWORD='a b c' psql", "DB_PASSWORD=*** psql"),
        ("tool --password hunter2 -v", "tool --password *** -v"),
        ("tool --token=xyz", "tool --token=***"),
        (
            "git clone https://me:s3cret@example.com/r.git",
            "git clone https://me:***@example.com/r.git",
        ),
        (
            "curl -H \"Authorization: Bearer abc\" https://example.com",
            "curl -H \"***\" https://example.com",
        ),
        ("ls -la  'my dir'", "ls -la  'my dir'"),
    ] {
        assert_eq!(logging::redact(input), want, "{input}");
    }
}

#[test]
fn long_commands_are_cut() {
    let msg = logging::command_message("command", &"é".repeat(5000), Path::new("/"), 0);
    assert!(msg.chars().count() < 1100);
    assert!(msg.ends_with("...\""));
}

#[test]
fn timestamps_are_utc_iso_8601() {
    assert_eq!(logging::timestamp(0), "1970-01-01T00:00:00Z");
    assert_eq!(logging::timestamp(951_827_696), "2000-02-29T12:34:56Z");
    assert_eq!(logging::timestamp(1_798_761_599), "2026-12-31T23:59:59Z");
}

#[test]
fn rotation_rule_quotes_the_path_and_rejects_unsafe_ones() {
    let rule = logging::rotation_config(Path::new("/h/my dir/ish.log")).unwrap();
    assert!(rule.contains("\"/h/my dir/ish.log\" {"), "{rule}");
    assert!(rule.contains("size 1M"), "{rule}");
    assert!(logging::rotation_config(Path::new("/h/a*/ish.log")).is_none());
    assert!(logging::rotation_config(Path::new("/h/a\"b/ish.log")).is_none());
}

#[test]
fn homebrew_registration_needs_a_logrotate_d() {
    let dir = temp_dir("brew");
    let prefixes = [dir.join("missing"), dir.join("brew")];
    assert!(logging::register_with_homebrew(&prefixes, "u", "x").is_none());
    fs::create_dir_all(dir.join("brew/etc/logrotate.d")).unwrap();
    let file = logging::register_with_homebrew(&prefixes, "u", "rule\n").unwrap();
    assert_eq!(file, dir.join("brew/etc/logrotate.d/intentshell-u"));
    assert_eq!(fs::read_to_string(file).unwrap(), "rule\n");
}

/// Runs the real `logrotate` when the machine has one.
#[cfg(unix)]
#[test]
fn logrotate_rotates_a_large_log() {
    if logging::find_logrotate().is_none() {
        eprintln!("logrotate not installed, skipped");
        return;
    }
    let home = temp_dir("rotate");
    fs::create_dir_all(logging::log_dir(&home)).unwrap();
    // A fresh directory made under a permissive umask would be refused.
    intentshell::sys::set_file_mode(&logging::log_dir(&home), 0o700).unwrap();
    fs::write(logging::log_path(&home), vec![b'x'; 2 * 1024 * 1024]).unwrap();
    ish(&home, &["-c", "true"], None);
    let rotated = logging::log_dir(&home).join("ish.log.1");
    assert_eq!(fs::metadata(rotated).unwrap().len(), 2 * 1024 * 1024);
    let log = read_log(&home);
    assert_eq!(log.lines().count(), 1, "{log}");
}
