//! Tests for the bundled `postgres` module (`modules/postgres`, native binary
//! `ish-module-postgres`, command `pgdb`).
//!
//! Nothing here depends on the machine's PostgreSQL, services, sudo or disk: a
//! stub `psql` answers from a file of `PATTERN=>OUTPUT` lines and logs what it
//! was given (arguments and the connection environment), and `pg_dump`,
//! `pg_ctl` and `postgres` are stubs too.
#![cfg(unix)]

mod dbtest;
use dbtest::*;

const BIN: &str = env!("CARGO_BIN_EXE_ish-module-postgres");

const FAKE_PSQL: &str = r#"#!/bin/sh
D="$(dirname "$0")"
if [ -e "$D/down" ]; then echo 'psql: error: connection to server on socket failed: No such file or directory' >&2; exit 2; fi
sql=""; prev=""
for a in "$@"; do if [ "$prev" = -c ]; then sql=$a; fi; prev=$a; done
printf '%s|PW=%s|OPT=%s|HOST=%s|DB=%s\n' "$*" "$PGPASSWORD" "$PGOPTIONS" "$PGHOST" "$PGDATABASE" >> "$D/psql.log"
printf '%s\n' "$sql" >> "$D/sql.log"
while IFS= read -r line; do
  pat=${line%%=>*}; out=${line#*=>}
  [ -z "$pat" ] && continue
  case "$sql" in *"$pat"*) printf '%b\n' "$out"; exit 0 ;; esac
done < "$D/answers"
exit 0
"#;

const STUB_PGCTL: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/pgctl.log"
case "$*" in
  *stop*) touch "$D/down" ;;
  *start*|*restart*) rm -f "$D/down" ;;
esac
exit 0
"#;

const STUB_POSTGRES: &str = r#"#!/bin/sh
for a in "$@"; do case "$a" in config_file=*) f=${a#config_file=} ;; esac; done
if grep -q BROKEN "$f"; then echo 'FATAL:  syntax error in file "x" line 3, near token "BROKEN"' >&2; exit 1; fi
echo 100
"#;

const STUB_DUMP: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/dump.log"
out=""
while [ $# -gt 0 ]; do case "$1" in -f) out=$2; shift ;; esac; shift; done
echo "-- dump" > "$out"
"#;

struct Env {
    s: Scratch,
}

impl Env {
    fn new(tag: &str, answers: &str) -> Env {
        let s = Scratch::new(tag);
        s.script("psql", FAKE_PSQL);
        s.script("pg_ctl", STUB_PGCTL);
        s.script("postgres", STUB_POSTGRES);
        s.script("pg_dump", STUB_DUMP);
        s.write("answers", answers);
        s.write("postgresql.conf", "# test\nmax_connections = 100\nshared_buffers = 128MB\nlisten_addresses = 'localhost'\ndata_directory = '/nonexistent/pgdata'\n");
        Env { s }
    }
    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("PGDB_PSQL", self.s.path("psql").display().to_string()),
            ("PGDB_PGCTL", self.s.path("pg_ctl").display().to_string()),
            (
                "PGDB_POSTGRES",
                self.s.path("postgres").display().to_string(),
            ),
            ("PGDB_PGDUMP", self.s.path("pg_dump").display().to_string()),
            (
                "PGDB_CONF",
                self.s.path("postgresql.conf").display().to_string(),
            ),
            (
                "PGDB_BACKUP_DIR",
                self.s.path("backups").display().to_string(),
            ),
            ("PGDB_SERVICE", "direct".into()),
            ("PGDB_SUDO", "0".into()),
            ("PGDB_READY_TRIES", "3".into()),
        ]
    }
    fn pgdb(&self, args: &[&str]) -> Run {
        self.pgdb_with(args, &[], None)
    }
    fn pgdb_with(&self, args: &[&str], extra: &[(&str, String)], stdin: Option<&str>) -> Run {
        let mut env = self.env();
        for (k, v) in extra {
            env.retain(|(k2, _)| k2 != k);
            env.push((Box::leak(k.to_string().into_boxed_str()), v.clone()));
        }
        let mut a = vec!["pgdb"];
        a.extend_from_slice(args);
        run(BIN, &a, &env, stdin)
    }
}

const STATUS: &str = "pg_postmaster_start_time=>PostgreSQL 16.2 on x86_64-pc-linux-gnu, compiled by gcc\\t3661\\tf\\t7\\t100\\t/var/lib/postgresql/16/main\\t/etc/postgresql/16/main/postgresql.conf\\t3";

#[test]
fn manifest_names_the_command() {
    let r = run(BIN, &["--ish-manifest"], &[], None);
    assert_eq!(r.code, 0);
    assert!(
        r.out.contains("command: pgdb\n")
            && r.out.contains("version: ")
            && r.out.contains("description: Manage PostgreSQL"),
        "{}",
        r.out
    );
}

#[test]
fn status_reports_and_exit_code_follows_reachability() {
    let e = Env::new("status", &format!("{STATUS}\n"));
    let r = e.pgdb(&["status"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("PostgreSQL 16.2")
            && r.out.contains("primary")
            && r.out.contains("01:01:01")
            && r.out.contains("7 of 100"),
        "{}",
        r.out
    );
    let j = e.pgdb(&["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&j.out).unwrap();
    assert_eq!(v["running"], true);
    assert_eq!(v["connections"], 7);
    assert_eq!(v["role"], "primary");
    e.s.write("down", "");
    let r = e.pgdb(&["status"]);
    assert_eq!(r.code, 1);
    assert!(
        r.out.contains("not reachable") && r.out.contains("No such file"),
        "{}",
        r.out
    );
}

#[test]
fn password_goes_through_the_environment_never_the_command_line() {
    let e = Env::new("secret", &format!("{STATUS}\n"));
    e.s.write("pw", "s3cret-pw\n");
    let r = e.pgdb_with(
        &["status"],
        &[
            ("PGDB_PASSWORD_FILE", e.s.path("pw").display().to_string()),
            ("PGDB_HOST", "db1".into()),
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.all());
    let log = e.s.read("psql.log");
    assert!(log.contains("PW=s3cret-pw|"), "{log}");
    assert!(log.contains("HOST=db1"), "{log}");
    assert!(
        !log.split('|').next().unwrap().contains("s3cret"),
        "password on the command line: {log}"
    );
    assert!(!r.all().contains("s3cret"));
}

#[test]
fn reads_are_read_only_sessions_and_writes_are_not() {
    let e = Env::new("ro", &format!("{STATUS}\nFROM pg_stat_activity WHERE pid = 42=>42\\talice\\tshop\\tactive\\tf\npg_cancel_backend=>t\n"));
    e.pgdb(&["status"]);
    assert!(e
        .s
        .read("psql.log")
        .contains("default_transaction_read_only=on"));
    let r = e.pgdb_with(&["kill", "42", "--yes"], &[], None);
    assert_eq!(r.code, 0, "{}", r.all());
    let sql = e.s.read("sql.log");
    assert!(sql.contains("SELECT pg_cancel_backend(42)"), "{sql}");
    let log = e.s.read("psql.log");
    let last = log.lines().last().unwrap();
    assert!(!last.contains("read_only"), "{last}");
}

#[test]
fn kill_asks_first_and_checks_the_pid() {
    let e = Env::new("kill", "FROM pg_stat_activity WHERE pid = 42=>42\\talice\\tshop\\tactive\\tf\nFROM pg_stat_activity WHERE pid = 43=>43\\tbob\\tshop\\tactive\\tt\n");
    let r = e.pgdb(&["kill", "42"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(!e.s.read("sql.log").contains("pg_cancel_backend"));
    assert!(e
        .pgdb(&["kill", "43", "--yes"])
        .err
        .contains("this very session"));
    assert!(e
        .pgdb(&["kill", "1; DROP"])
        .err
        .contains("PID must be a number"));
    assert!(e
        .pgdb(&["kill", "99", "--yes"])
        .err
        .contains("no session with pid 99"));
    let d = e.pgdb(&["kill", "42", "--terminate", "--dry-run"]);
    assert!(
        d.out.contains("terminate the session") && d.out.contains("dry run"),
        "{}",
        d.out
    );
    assert!(!e.s.read("sql.log").contains("pg_terminate_backend"));
}

#[test]
fn health_grades_findings_and_sets_the_exit_code() {
    let answers = format!(
        "{STATUS}\n\
         superuser_reserved_connections=>97\\t100\\t3\n\
         idle in transaction%'=>0\\t0\n\
         interval '5 minutes'=>0\n\
         cardinality(pg_blocking_pids(pid))=>0\n\
         FROM pg_stat_database=>9000000\\t100\\t0\n\
         datfrozenxid=>shop\\t1700000000\n\
         FROM pg_stat_replication=>0\\t0\n\
         FROM pg_replication_slots WHERE NOT active=>2\n"
    );
    let e = Env::new("health", &answers);
    let r = e.pgdb(&["health"]);
    assert_eq!(r.code, 2, "{}", r.all());
    assert!(
        r.out.contains("[FAIL] connections 97 of 97 usable (100%)"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("oldest transaction age 1700000000") && r.out.contains("[warn]"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("2 inactive replication slot") && r.out.contains("NOT healthy"),
        "{}",
        r.out
    );
}

#[test]
fn health_fails_with_status_2_when_the_server_is_down() {
    let e = Env::new("down", "");
    e.s.write("down", "");
    let r = e.pgdb(&["health"]);
    assert_eq!(r.code, 2, "{}", r.all());
    assert!(
        r.out.contains("cannot connect") && r.out.contains("NOT healthy"),
        "{}",
        r.out
    );
    let j = e.pgdb(&["health", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&j.out).unwrap();
    assert_eq!(v["status"], "fail");
}

#[test]
fn health_warns_on_a_busy_server_and_strict_exits_1() {
    let answers = format!("{STATUS}\nsuperuser_reserved_connections=>90\\t100\\t3\n");
    let e = Env::new("warn", &answers);
    let r = e.pgdb(&["health", "--strict"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.out.contains("connections 90 of 97") && r.out.contains("warnings"),
        "{}",
        r.out
    );
    assert_eq!(e.pgdb(&["health"]).code, 0);
}

#[test]
fn queries_locks_and_sizes_render_rows() {
    let e = Env::new(
        "rows",
        "FROM pg_stat_activity WHERE backend_type=>101\\talice\\tshop\\tactive\\tLock:relation\\t75\\tUPDATE orders SET x = 1\n\
         pg_blocking_pids(w.pid)=>101\\talice\\t75\\t55\\tbob\\tidle in transaction\\tUPDATE orders\\tBEGIN\n\
         pg_database_size=>shop\\t5368709120\\npostgres\\t8000000\n",
    );
    let r = e.pgdb(&["queries"]);
    assert!(
        r.out.contains("101")
            && r.out.contains("Lock:relation")
            && r.out.contains("UPDATE orders SET x = 1"),
        "{}",
        r.out
    );
    let r = e.pgdb(&["queries", "--no-text"]);
    assert!(
        e.s.read("sql.log").contains("'' FROM pg_stat_activity")
            || e.s.read("sql.log").contains(", '' "),
        "{}",
        r.out
    );
    let r = e.pgdb(&["locks"]);
    assert!(
        r.out.contains("BLOCKER PID")
            && r.out.contains("55")
            && r.out.contains("idle in transaction"),
        "{}",
        r.out
    );
    let r = e.pgdb(&["queries", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v[0]["pid"], 101);
    assert_eq!(v[0]["secs"], 75);
    let r = e.pgdb(&["sizes"]);
    assert!(r.out.contains("5.0 GB"), "{}", r.out);
}

#[test]
fn database_and_identifier_arguments_are_validated() {
    let e = Env::new("valid", "");
    for args in [
        &["backup", "a;b"][..],
        &["sizes", "--db", "x y"],
        &["indexes", "--db", "-rf"],
        &["config", "get", "a;b"],
    ] {
        let r = e.pgdb(args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.all());
        assert!(r.err.contains("not a valid"), "{args:?}: {}", r.all());
    }
    assert!(e.pgdb(&["frobnicate"]).err.contains("unknown command"));
}

#[test]
fn config_set_checks_rolls_back_and_restores() {
    let e = Env::new("conf", "SELECT context FROM pg_settings=>postmaster\n");
    let conf = || e.s.read("postgresql.conf");
    // plain set: checkpoint, in-place edit, restart hint
    let r = e.pgdb(&["config", "set", "max_connections", "200"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        conf().contains("max_connections = 200\n") && !conf().contains("= 100"),
        "{}",
        conf()
    );
    assert!(
        r.out.contains("pgdb restart") && r.out.contains("checkpoint "),
        "{}",
        r.out
    );
    // strings are quoted, units are not
    e.pgdb(&["config", "set", "work_mem", "8MB"]);
    e.pgdb(&["config", "set", "log_line_prefix", "%t"]);
    assert!(
        conf().contains("work_mem = 8MB\n") && conf().contains("log_line_prefix = '%t'\n"),
        "{}",
        conf()
    );
    // a value the checks reject puts the old file back
    let before = conf();
    let r = e.pgdb(&["config", "set", "port", "99999"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.err.contains("port") && r.err.contains("put back"),
        "{}",
        r.err
    );
    assert_eq!(conf(), before);
    // the stub postgres rejects BROKEN
    let r = e.pgdb(&["config", "set", "wal_level", "BROKEN"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.err.contains("rejects") && conf() == before,
        "{}{}",
        r.err,
        conf()
    );
    // bad input never reaches the file
    for bad in [
        &["config", "set", "max_connections", "1'; DROP"][..],
        &["config", "set", "ssl_key_password", "x"],
        &["config", "set", "Bad Key", "1"],
    ] {
        assert_eq!(e.pgdb(bad).code, 1, "{bad:?}");
    }
    assert_eq!(conf(), before);
    // dry run changes nothing
    let r = e.pgdb(&["config", "set", "max_connections", "999", "--dry-run"]);
    assert!(r.out.contains("dry run") && conf() == before);
    // restore the first checkpoint (the original file)
    let backups = e.pgdb(&["config", "backups"]).out;
    let first = backups.lines().next().unwrap().to_string();
    let r = e.pgdb(&["config", "restore", &first, "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        conf().contains("max_connections = 100") && !conf().contains("work_mem"),
        "{}",
        conf()
    );
    // unset
    let r = e.pgdb(&["config", "unset", "shared_buffers"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(!conf().contains("shared_buffers"));
}

#[test]
fn config_show_and_get_never_print_secrets() {
    let e = Env::new("show", "SELECT setting=>100\\t\\tpostmaster\\tf\n");
    let mut c = e.s.read("postgresql.conf");
    c.push_str("ssl_passphrase_command_password = hunter2\n");
    e.s.write("postgresql.conf", &c);
    let r = e.pgdb(&["config", "show"]);
    assert!(
        !r.out.contains("hunter2")
            && r.out.contains("max_connections = 100")
            && r.out.contains("***"),
        "{}",
        r.out
    );
    let r = e.pgdb(&["config", "get", "ssl_passphrase_command_password"]);
    assert!(!r.all().contains("hunter2"), "{}", r.all());
    let r = e.pgdb(&["config", "get", "max_connections"]);
    assert!(
        r.out.contains("file:    100") && r.out.contains("running: 100"),
        "{}",
        r.out
    );
}

#[test]
fn start_stop_restart_drive_the_service_and_wait() {
    let e = Env::new("svc", &format!("{STATUS}\n"));
    e.s.write("down", "");
    let r = e.pgdb(&["start", "--dry-run"]);
    assert!(
        r.out.contains("pg_ctl") && r.out.contains("dry run") && e.s.read("pgctl.log").is_empty(),
        "{}",
        r.all()
    );
    let r = e.pgdb(&["start"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("started") && e.s.read("pgctl.log").contains("start"),
        "{}",
        r.all()
    );
    assert!(!exists(&e.s.path("down")));
    assert!(e.pgdb(&["start"]).out.contains("already running"));
    // stop asks first when sessions are connected (and there is no terminal)
    let e2 = Env::new("svc2", &format!("{STATUS}\nSELECT count(*) FROM pg_stat_activity=>4\nSELECT count(*) FROM pg_stat_replication=>0\n"));
    let r = e2.pgdb(&["stop"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(r.err.contains("4 client session"), "{}", r.err);
    assert!(e2.s.read("pgctl.log").is_empty());
    let r = e2.pgdb(&["stop", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("stopped") && exists(&e2.s.path("down")),
        "{}",
        r.all()
    );
}

#[test]
fn start_refuses_a_broken_configuration() {
    let e = Env::new("broken", "");
    e.s.write("down", "");
    e.s.write("postgresql.conf", "max_connections = 100\nport = 99999\n");
    let r = e.pgdb(&["start"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.err.contains("refusing to start") && e.s.read("pgctl.log").is_empty(),
        "{}",
        r.err
    );
}

#[test]
fn backup_uses_pg_dump_and_never_overwrites() {
    let e = Env::new("backup", "");
    let r = e.pgdb(&["backup", "shop", "--dry-run"]);
    assert!(
        r.out.contains("-Fc") && r.out.contains("dry run") && !exists(&e.s.path("backups")),
        "{}",
        r.all()
    );
    let r = e.pgdb(&["backup", "shop"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("shop-") && r.out.contains(".dump"),
        "{}",
        r.out
    );
    let r = e.pgdb(&["backups"]);
    assert!(
        r.out.contains("shop-") && r.out.contains("FILE"),
        "{}",
        r.out
    );
    assert!(e.pgdb(&["backup"]).err.contains("usage"));
    assert!(e.pgdb(&["backup", "shop", "--all"]).err.contains("usage"));
    let r = e.pgdb(&["backup", "shop", "--format", "plain", "--schema-only"]);
    assert!(
        r.out.contains(".sql") && e.s.read("dump.log").contains("--schema-only"),
        "{}",
        r.all()
    );
}

#[test]
fn restore_needs_confirmation_and_a_target() {
    let e = Env::new("restore", "");
    e.s.script(
        "pg_restore",
        "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/restore.log\"\n",
    );
    let dump = e.s.write("a.dump", "x");
    let d = dump.display().to_string();
    let env = [(
        "PGDB_PGRESTORE",
        e.s.path("pg_restore").display().to_string(),
    )];
    assert!(e
        .pgdb_with(&["restore", &d], &env, None)
        .err
        .contains("--db"));
    let r = e.pgdb_with(&["restore", &d, "--db", "shop"], &env, None);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(e.s.read("restore.log").is_empty());
    let r = e.pgdb_with(&["restore", &d, "--db", "shop", "--yes"], &env, None);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        e.s.read("restore.log").contains("-d shop"),
        "{}",
        e.s.read("restore.log")
    );
    // --clean needs the word DROP typed
    let r = e.pgdb_with(
        &["restore", &d, "--db", "shop", "--yes", "--clean"],
        &env,
        Some("no\n"),
    );
    assert_eq!(r.code, 1, "{}", r.all());
    let r = e.pgdb_with(
        &["restore", &d, "--db", "shop", "--yes", "--clean"],
        &env,
        Some("DROP\n"),
    );
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(e.s.read("restore.log").contains("--clean --if-exists"));
}

#[test]
fn users_show_flags_and_never_a_password() {
    let e = Env::new("users", "FROM pg_roles r=>alice\\tt\\tf\\tf\\tt\\tf\\tf\\t\\t-1\\t\\ndbadmin\\tt\\tt\\tt\\tt\\tf\\tf\\t2027-01-01\\t5\\talice\n");
    let r = e.pgdb(&["users"]);
    assert!(
        r.out.contains("alice") && r.out.contains("S--L--") && r.out.contains("flags:"),
        "{}",
        r.out
    );
    assert!(!e.s.read("sql.log").contains("rolpassword"));
}

#[test]
fn logs_filter_and_summarise_a_file() {
    let e = Env::new("logs", "");
    e.s.write(
        "pg.log",
        "2026-01-01 LOG:  ready\n2026-01-01 ERROR:  relation \"x\" does not exist\n2026-01-01 ERROR:  relation \"x\" does not exist\n2026-01-01 FATAL:  password authentication failed for user \"bob\"\n2026-01-01 LOG:  duration: 900 ms\n",
    );
    let env = [("PGDB_LOG", e.s.path("pg.log").display().to_string())];
    let r = e.pgdb_with(&["logs", "--errors"], &env, None);
    assert!(
        r.out.contains("does not exist") && !r.out.contains("ready"),
        "{}",
        r.out
    );
    let r = e.pgdb_with(&["logs", "--summary"], &env, None);
    assert!(
        r.out.contains("1 FATAL, 2 ERROR")
            && r.out.contains("1 slow")
            && r.out.contains("1 failed logins")
            && r.out.contains("    2  "),
        "{}",
        r.out
    );
    let r = e.pgdb_with(&["logs", "-n", "1"], &env, None);
    assert_eq!(r.out.lines().count(), 1);
    let r = e.pgdb_with(&["logs", "--grep", "READY"], &env, None);
    assert!(r.out.contains("ready"));
}

#[test]
fn loads_as_a_native_module_in_ish() {
    let e = Env::new("ish", &format!("{STATUS}\n"));
    let home = e.s.path("home");
    let mdir = home.join("modules/postgres");
    std::fs::create_dir_all(&mdir).unwrap();
    // A link, not a copy: running a just-copied binary can fail with "Text file busy".
    std::os::unix::fs::symlink(BIN, mdir.join("module.bin")).unwrap();
    let mut env = e.env();
    env.push(("INTENTSHELL_HOME", home.display().to_string()));
    let ish = env!("CARGO_BIN_EXE_ish");
    let r = run(ish, &["-c", "module load postgres\npgdb status | head -2\nmodule info postgres\nmodule unload postgres"], &env, None);
    assert!(
        r.out.contains("PostgreSQL is running") && r.out.contains("version:      PostgreSQL 16.2"),
        "{}",
        r.all()
    );
    assert!(r.out.contains("commands:  pgdb"), "{}", r.all());
}
