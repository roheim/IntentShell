//! End-to-end tests of the module binary, in a private INTENTSHELL_HOME.
#![cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::Command;

struct Env {
    home: PathBuf,
    data: PathBuf,
}

impl Env {
    fn new(tag: &str) -> Env {
        let base = std::env::temp_dir().join(format!("ish-backup-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("data");
        std::fs::create_dir_all(data.join("sub")).unwrap();
        std::fs::write(data.join("a.txt"), "alpha\n").unwrap();
        std::fs::write(data.join("sub/b.txt"), "beta\n").unwrap();
        std::fs::write(data.join("skip.tmp"), "junk\n").unwrap();
        // Make the files older than the first backup so the comparison is not skipped.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for f in ["a.txt", "sub/b.txt", "skip.tmp"] {
            std::fs::File::options()
                .write(true)
                .open(data.join(f))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        Env {
            home: base.join("home"),
            data,
        }
    }
    fn run(&self, args: &[&str]) -> (i32, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_ish-module-backup"))
            .args(args)
            .env("INTENTSHELL_HOME", &self.home)
            .output()
            .unwrap();
        (
            o.status.code().unwrap(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    }
    fn p(&self) -> String {
        self.data.display().to_string()
    }
}
impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.home.parent().unwrap());
    }
}

fn archives(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".tar.gz"))
        .collect();
    v.sort();
    v
}

#[test]
fn manifest_for_the_shell() {
    let e = Env::new("man");
    let (c, out) = e.run(&["--ish-manifest"]);
    assert_eq!(c, 0);
    assert!(
        out.contains("command: backup") && out.contains("description:") && out.contains("version:"),
        "{out}"
    );
}

#[test]
fn backup_test_restore_files_and_dump() {
    let e = Env::new("full");
    let (c, out) = e.run(&[
        "add",
        "docs",
        "--path",
        &e.p(),
        "--exclude",
        "*.tmp",
        "--db",
        "cmd:facts=echo 'CREATE TABLE t(x);'",
        "--keep",
        "2",
        "--schedule",
        "daily",
    ]);
    assert_eq!(c, 0, "{out}");
    let (c, out) = e.run(&["run", "docs", "--test"]);
    assert_eq!(c, 0, "{out}");
    assert!(
        out.contains("2 files restored")
            && out.contains("cmd facts: non-empty")
            && out.contains("restore test passed"),
        "{out}"
    );

    let (c, out) = e.run(&["status"]);
    assert_eq!(c, 0, "{out}");
    assert!(out.contains("docs") && out.contains("ok"), "{out}");
    let (_, json) = e.run(&["list", "--json"]);
    assert!(
        json.contains("\"name\":\"docs\"") && json.contains("\"last_test_status\":\"ok\""),
        "{json}"
    );

    // Restore into an empty directory: excluded file is absent, dump is there.
    let to = e.home.parent().unwrap().join("restored");
    let (c, out) = e.run(&["restore", "docs", "--to", to.to_str().unwrap()]);
    assert_eq!(c, 0, "{out}");
    // the job stores canonical paths (on macOS the temp dir is a symlink into /private)
    let data = std::fs::canonicalize(&e.data).unwrap();
    let rel = data.strip_prefix("/").unwrap();
    assert_eq!(
        std::fs::read_to_string(to.join(rel).join("sub/b.txt")).unwrap(),
        "beta\n"
    );
    assert!(!to.join(rel).join("skip.tmp").exists());
    assert!(to.join("db/cmd.facts.dump").is_file());
    // ...and never into a directory that has content.
    let (c, out) = e.run(&["restore", "docs", "--to", to.to_str().unwrap()]);
    assert_ne!(c, 0);
    assert!(out.contains("not an empty directory"), "{out}");
}

#[test]
fn retention_keeps_newest_n() {
    let e = Env::new("keep");
    e.run(&["add", "k", "--path", &e.p(), "--keep", "2"]);
    for _ in 0..3 {
        let (c, out) = e.run(&["run", "k"]);
        assert_eq!(c, 0, "{out}");
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    let dir = e.home.join("backup/archives/k");
    assert_eq!(archives(&dir).len(), 2, "{:?}", archives(&dir));
    // Manifests go with their archives.
    let manifests = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().ends_with(".manifest"))
        .count();
    assert_eq!(manifests, 2);
}

#[test]
fn restore_test_catches_a_corrupted_archive() {
    let e = Env::new("corrupt");
    e.run(&["add", "c", "--path", &e.p()]);
    assert_eq!(e.run(&["run", "c"]).0, 0);
    let a = archives(&e.home.join("backup/archives/c")).remove(0);
    let path = e.home.join("backup/archives/c").join(a);
    let mut bytes = std::fs::read(&path).unwrap();
    let n = bytes.len() / 2;
    bytes[n] ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    let (c, out) = e.run(&["test", "c"]);
    assert_eq!(c, 1, "{out}");
    assert!(out.contains("checksum differs"), "{out}");
    let (c, out) = e.run(&["status"]);
    assert_eq!(c, 1, "{out}");
}

#[test]
fn failing_dump_fails_the_run_keeps_old_archives_and_notifies() {
    let e = Env::new("fail");
    let note = e.home.parent().unwrap().join("note");
    let hook = format!("echo $BACKUP_STATUS:$BACKUP_JOB > {}", note.display());
    e.run(&[
        "add",
        "f",
        "--path",
        &e.p(),
        "--db",
        "cmd:bad=exit 3",
        "--on-failure",
        &hook,
    ]);
    let (c, out) = e.run(&["run", "f"]);
    assert_eq!(c, 1, "{out}");
    assert!(
        out.contains("FAILED") && out.contains("bad dump failed"),
        "{out}"
    );
    assert!(archives(&e.home.join("backup/archives/f")).is_empty());
    assert_eq!(std::fs::read_to_string(note).unwrap().trim(), "failed:f");
    assert_eq!(e.run(&["status"]).0, 1);
}

#[test]
fn custom_verify_command_decides() {
    let e = Env::new("verify");
    e.run(&[
        "add",
        "v",
        "--path",
        &e.p(),
        "--verify",
        "test -f \"$BACKUP_RESTORE_DIR$(dirname \"$BACKUP_ARCHIVE\")/nope\"",
    ]);
    let (c, out) = e.run(&["run", "v", "--test"]);
    assert_eq!(c, 1, "{out}");
    assert!(out.contains("verify command"), "{out}");
}

#[test]
fn due_runs_only_jobs_that_are_due() {
    let e = Env::new("due");
    e.run(&["add", "d", "--path", &e.p(), "--schedule", "daily"]);
    e.run(&["add", "manual", "--path", &e.p()]);
    let (c, out) = e.run(&["due"]);
    assert_eq!(c, 0, "{out}");
    assert!(out.contains("d: ok") && !out.contains("manual"), "{out}");
    let (_, out) = e.run(&["due"]);
    assert!(
        !out.contains("backing up"),
        "second call must not run again: {out}"
    );
}

#[test]
fn input_is_validated_and_secrets_are_hidden() {
    let e = Env::new("val");
    assert_ne!(e.run(&["add", "../x", "--path", &e.p()]).0, 0);
    assert_ne!(e.run(&["add", "x"]).0, 0);
    assert_ne!(
        e.run(&["add", "x", "--path", &e.p(), "--schedule", "whenever"])
            .0,
        0
    );
    assert_ne!(
        e.run(&["add", "x", "--path", &e.p(), "--db", "oracle:x"]).0,
        0
    );
    assert_eq!(
        e.run(&["add", "s", "--path", &e.p(), "--env", "PGPASSWORD=hunter2"])
            .0,
        0
    );
    let (_, out) = e.run(&["show", "s"]);
    assert!(
        !out.contains("hunter2") && out.contains("PGPASSWORD=****"),
        "{out}"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(e.home.join("backup/jobs/s.job"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "job files hold secrets");
    assert_ne!(
        e.run(&["add", "s", "--path", &e.p()]).0,
        0,
        "no silent overwrite"
    );
}

#[test]
fn sqlite_dump_is_restored_and_checked_when_sqlite3_exists() {
    if Command::new("sqlite3").arg("-version").output().is_err() {
        eprintln!("sqlite3 not installed; skipping");
        return;
    }
    let e = Env::new("sqlite");
    let db = e.data.join("app.db");
    assert!(Command::new("sqlite3")
        .arg(&db)
        .arg("CREATE TABLE t(x); INSERT INTO t VALUES (1),(2);")
        .status()
        .unwrap()
        .success());
    e.run(&["add", "s", "--db", &format!("sqlite:{}", db.display())]);
    let (c, out) = e.run(&["run", "s", "--test"]);
    assert_eq!(c, 0, "{out}");
    assert!(
        out.contains("restored into a scratch database, integrity ok, 1 tables"),
        "{out}"
    );
}

/// A stand-in mongodump that, like the real one, exits 0 for a missing database.
#[test]
fn an_empty_mongo_dump_is_a_failure_and_the_name_is_kept_with_a_uri() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new("mongo");
    let bin = e.data.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("mongodump");
    std::fs::write(
        &tool,
        "#!/bin/sh\necho \"$*\" >> \"$0.args\"\nfor a in \"$@\"; do case $a in --archive=*) echo x > \"${a#*=}\";; esac; done\ncase \"$*\" in *'--db shop'*) echo 'done dumping `shop.t` (1 document)' >&2;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_ish-module-backup"))
            .args(args)
            .env("INTENTSHELL_HOME", &e.home)
            .env("PATH", &path)
            .output()
            .unwrap();
        (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    };
    let uri = "MONGO_URI=mongodb://127.0.0.1:1";
    assert!(run(&["add", "good", "--db", "mongo:shop", "--env", uri]).0);
    assert!(run(&["add", "bad", "--db", "mongo:nosuch", "--env", uri]).0);
    let (ok, out) = run(&["run", "good"]);
    assert!(ok, "{out}");
    let (ok, out) = run(&["run", "bad"]);
    assert!(!ok && out.contains("nothing was dumped"), "{out}");
    let args = std::fs::read_to_string(bin.join("mongodump.args")).unwrap();
    assert!(args.contains("--db nosuch"), "{args}");
}
