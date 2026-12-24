//! Tests for the bundled `mysql` module (`modules/mysql`, native binary
//! `ish-module-mysql`, command `mydb`).
//!
//! Nothing here depends on the machine's MySQL or MariaDB, services, sudo or
//! disk: a stub `mysql` answers from a file of `PATTERN=>OUTPUT` lines and logs
//! its arguments and the option file it was given; `mysqldump`, `mysqld`,
//! `mysqladmin` and `mysqld_safe` are stubs too.
#![cfg(unix)]

mod dbtest;
use dbtest::*;

const BIN: &str = env!("CARGO_BIN_EXE_ish-module-mysql");

const FAKE_MYSQL: &str = r#"#!/bin/sh
D="$(dirname "$0")"
if [ -e "$D/down" ]; then echo "ERROR 2002 (HY000): Can't connect to local MySQL server through socket '/run/mysqld/mysqld.sock' (2)" >&2; exit 1; fi
sql=""; prev=""; cnf=""
for a in "$@"; do
  if [ "$prev" = -e ]; then sql=$a; fi
  case "$a" in --defaults-extra-file=*) cnf=${a#--defaults-extra-file=} ;; esac
  prev=$a
done
printf '%s\n' "$*" >> "$D/mysql.log"
printf '%s\n' "$sql" >> "$D/sql.log"
if [ -n "$cnf" ]; then { echo "--- option file (mode $(stat -c %a "$cnf" 2>/dev/null || stat -f %Lp "$cnf"))"; cat "$cnf"; } >> "$D/cnf.log"; echo "$cnf" >> "$D/cnf.paths"; fi
if [ ! -t 0 ]; then cat > "$D/stdin.log"; fi
while IFS= read -r line; do
  pat=${line%%=>*}; out=${line#*=>}
  [ -z "$pat" ] && continue
  case "$sql" in *"$pat"*) printf '%b\n' "$out"; exit 0 ;; esac
done < "$D/answers"
exit 0
"#;

const STUB_ADMIN: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/admin.log"
touch "$D/down"
"#;

const STUB_SAFE: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "start" >> "$D/admin.log"
rm -f "$D/down"
"#;

const STUB_MYSQLD: &str = r#"#!/bin/sh
for a in "$@"; do case "$a" in --defaults-file=*) f=${a#--defaults-file=} ;; esac; done
if grep -q BROKEN "$f"; then echo "2026-01-01  0 [ERROR] mysqld: unknown variable 'BROKEN=1'" >&2; exit 1; fi
exit 0
"#;

const STUB_DUMP: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/dump.log"
for a in "$@"; do case "$a" in --defaults-extra-file=*) cat "${a#--defaults-extra-file=}" >> "$D/dump.cnf" ;; --result-file=*) echo "-- dump" > "${a#--result-file=}" ;; esac; done
"#;

struct Env {
    s: Scratch,
}

impl Env {
    fn new(tag: &str, answers: &str) -> Env {
        let s = Scratch::new(tag);
        s.script("mysql", FAKE_MYSQL);
        s.script("mysqladmin", STUB_ADMIN);
        s.script("mysqld_safe", STUB_SAFE);
        s.script("mysqld", STUB_MYSQLD);
        s.script("mysqldump", STUB_DUMP);
        s.write("answers", answers);
        s.write("my.cnf", "[client]\nport = 3306\n\n[mysqld]\nbind-address = 127.0.0.1\nmax_connections = 100\n\n[mysqldump]\nquick\n");
        Env { s }
    }
    fn mydb(&self, args: &[&str]) -> Run {
        self.mydb_with(args, &[], None)
    }
    fn mydb_with(&self, args: &[&str], extra: &[(&str, String)], stdin: Option<&str>) -> Run {
        let p = |n: &str| self.s.path(n).display().to_string();
        let mut env: Vec<(&str, String)> = vec![
            ("MYDB_MYSQL", p("mysql")),
            ("MYDB_MYSQLADMIN", p("mysqladmin")),
            ("MYDB_MYSQLD_SAFE", p("mysqld_safe")),
            ("MYDB_MYSQLD", p("mysqld")),
            ("MYDB_MYSQLDUMP", p("mysqldump")),
            ("MYDB_CONF", p("my.cnf")),
            ("MYDB_BACKUP_DIR", p("backups")),
            ("MYDB_SERVICE", "direct".into()),
            ("MYDB_SUDO", "0".into()),
            ("MYDB_READY_TRIES", "3".into()),
        ];
        for (k, v) in extra {
            env.retain(|(k2, _)| k2 != k);
            env.push((Box::leak(k.to_string().into_boxed_str()), v.clone()));
        }
        let mut a = vec!["mydb"];
        a.extend_from_slice(args);
        run(BIN, &a, &env, stdin)
    }
}

const STATUS: &str = "SELECT VERSION(), @@GLOBAL.datadir, @@GLOBAL.read_only, @@GLOBAL.max_connections, @@GLOBAL.port=>8.0.36\\t/var/lib/mysql/\\t0\\t151\\t3306\\t/run/mysqld/mysqld.sock";
const VARS: &str = "SHOW GLOBAL STATUS=>Uptime\\t3661\\nThreads_connected\\t12\\nThreads_running\\t2\\nQuestions\\t5000\\nSlow_queries\\t3\\nMax_used_connections\\t40\\nConnections\\t1000\\nAborted_connects\\t10";

#[test]
fn manifest_names_the_command() {
    let r = run(BIN, &["--ish-manifest"], &[], None);
    assert_eq!(r.code, 0);
    assert!(
        r.out.contains("command: mydb\n") && r.out.contains("description: Manage MySQL"),
        "{}",
        r.out
    );
}

#[test]
fn status_reports_and_exit_code_follows_reachability() {
    let e = Env::new("status", &format!("{STATUS}\n{VARS}\n"));
    let r = e.mydb(&["status"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("8.0.36")
            && r.out.contains("12 of 151")
            && r.out.contains("01:01:01")
            && r.out.contains("5000 total, 3 slow"),
        "{}",
        r.out
    );
    let j = e.mydb(&["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&j.out).unwrap();
    assert_eq!(v["running"], true);
    assert_eq!(v["threads_connected"], 12.0);
    e.s.write("down", "");
    let r = e.mydb(&["status"]);
    assert_eq!(r.code, 1);
    assert!(
        r.out.contains("not reachable") && r.out.contains("ERROR 2002"),
        "{}",
        r.out
    );
}

#[test]
fn password_goes_through_a_private_option_file_that_is_deleted() {
    let e = Env::new("secret", &format!("{STATUS}\n{VARS}\n"));
    e.s.write("pw", "s3cret\"pw\n");
    let r = e.mydb_with(
        &["status"],
        &[
            ("MYDB_PASSWORD_FILE", e.s.path("pw").display().to_string()),
            ("MYDB_USER", "monitor".into()),
            ("MYDB_HOST", "db1".into()),
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.all());
    let cnf = e.s.read("cnf.log");
    assert!(
        cnf.contains("(mode 600)")
            && cnf.contains("user=monitor")
            && cnf.contains("host=db1")
            && cnf.contains(r#"password="s3cret\"pw""#),
        "{cnf}"
    );
    assert!(
        !e.s.read("mysql.log").contains("s3cret"),
        "password on a command line"
    );
    for p in e.s.read("cnf.paths").lines() {
        assert!(
            !std::path::Path::new(p).exists(),
            "option file {p} was left behind"
        );
    }
    assert!(!r.all().contains("s3cret"));
}

#[test]
fn reads_are_read_only_sessions_and_kill_is_not() {
    let e = Env::new("ro", &format!("{STATUS}\n{VARS}\nFROM information_schema.processlist WHERE ID = 42=>42\\troot\\tshop\\tQuery\\t0\n"));
    e.mydb(&["status"]);
    assert!(
        e.s.read("sql.log")
            .lines()
            .all(|l| l.starts_with("SET SESSION TRANSACTION READ ONLY; ") || l.starts_with("SHOW")),
        "{}",
        e.s.read("sql.log")
    );
    let r = e.mydb(&["kill", "42", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    let last = e.s.read("sql.log").lines().last().unwrap().to_string();
    assert_eq!(last, "KILL QUERY 42");
    let r = e.mydb(&["kill", "42", "--terminate", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert_eq!(e.s.read("sql.log").lines().last().unwrap(), "KILL 42");
}

#[test]
fn kill_asks_first_and_checks_the_id() {
    let e = Env::new(
        "kill",
        "ID = 42=>42\\troot\\tshop\\tQuery\\t0\nID = 43=>43\\troot\\tshop\\tQuery\\t1\n",
    );
    assert_eq!(e.mydb(&["kill", "42"]).code, 1);
    assert!(!e.s.read("sql.log").contains("KILL QUERY"));
    assert!(e
        .mydb(&["kill", "43", "--yes"])
        .err
        .contains("this very connection"));
    assert!(e.mydb(&["kill", "1 OR 1"]).err.contains("must be a number"));
    assert!(e
        .mydb(&["kill", "99", "--yes"])
        .err
        .contains("no connection with id 99"));
    let d = e.mydb(&["kill", "42", "--dry-run"]);
    assert!(
        d.out.contains("dry run") && !e.s.read("sql.log").contains("KILL QUERY"),
        "{}",
        d.out
    );
}

#[test]
fn health_grades_findings() {
    let answers = format!(
        "{STATUS}\nSELECT VERSION(), @@GLOBAL.datadir, @@GLOBAL.read_only, @@GLOBAL.max_connections, @@GLOBAL.open_files_limit=>8.0.36\\t/nonexistent/\\t0\\t100\\t1024\\t1\n\
         SHOW GLOBAL STATUS=>Uptime\\t3661\\nThreads_connected\\t96\\nThreads_running\\t60\\nMax_used_connections\\t99\\nConnections\\t1000\\nAborted_connects\\t200\\nInnodb_row_lock_current_waits\\t2\\nInnodb_buffer_pool_reads\\t500000\\nInnodb_buffer_pool_read_requests\\t2000000\n\
         COMMAND = 'Query' AND TIME > 300=>3\n"
    );
    let e = Env::new("health", &answers);
    let r = e.mydb(&["health"]);
    assert_eq!(r.code, 2, "{}", r.all());
    assert!(
        r.out.contains("[FAIL] connections 96 of 100 used (96%)"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("60 thread(s) running") && r.out.contains("[warn]"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("200 of 1000 connection attempts failed"),
        "{}",
        r.out
    );
    assert!(r.out.contains("hit ratio 75.00%"), "{}", r.out);
    assert!(
        r.out.contains("waiting for a row lock")
            && r.out.contains("3 query(ies) running for over 5 minutes"),
        "{}",
        r.out
    );
    let j: serde_json::Value = serde_json::from_str(&e.mydb(&["health", "--json"]).out).unwrap();
    assert_eq!(j["status"], "fail");
}

#[test]
fn health_with_the_server_down_fails_with_status_2() {
    let e = Env::new("down", "");
    e.s.write("down", "");
    let r = e.mydb(&["health"]);
    assert_eq!(r.code, 2, "{}", r.all());
    assert!(
        r.out.contains("cannot connect") && r.out.contains("NOT healthy"),
        "{}",
        r.out
    );
}

#[test]
fn health_reports_broken_replication() {
    let answers = format!(
        "{STATUS}\nSELECT VERSION(), @@GLOBAL.datadir, @@GLOBAL.read_only, @@GLOBAL.max_connections, @@GLOBAL.open_files_limit=>8.0.36\\t/nonexistent/\\t0\\t100\\t1024\\t1\n{VARS}\nSHOW REPLICA STATUS=>Replica_IO_Running: Yes\\nReplica_SQL_Running: No\\nLast_SQL_Error: Duplicate entry '1' for key 'PRIMARY'\\nSeconds_Behind_Source: NULL\n"
    );
    let e = Env::new("repl", &answers);
    let r = e.mydb(&["health"]);
    assert_eq!(r.code, 2, "{}", r.all());
    assert!(
        r.out
            .contains("replication is broken: IO thread Yes, SQL thread No")
            && r.out.contains("Duplicate entry"),
        "{}",
        r.out
    );
    let r = e.mydb(&["replication"]);
    assert!(
        r.out.contains("role: replica") && r.out.contains("SQL thread No"),
        "{}",
        r.out
    );
}

#[test]
fn sessions_locks_and_sizes_render_rows() {
    let e = Env::new(
        "rows",
        "FROM information_schema.processlist WHERE ID <> CONNECTION_ID()=>7\\tapp\\tshop\\tQuery\\tstatistics\\t125\\tSELECT * FROM orders\n\
         innodb_lock_waits=>9\\t4\\t7\\tUPDATE orders\\tBEGIN\n\
         GROUP BY table_schema ORDER BY 2 DESC=>shop\\t1073741824\\t12\n",
    );
    let r = e.mydb(&["queries"]);
    assert!(
        r.out.contains("125")
            && r.out.contains("statistics")
            && r.out.contains("SELECT * FROM orders"),
        "{}",
        r.out
    );
    let v: serde_json::Value = serde_json::from_str(&e.mydb(&["queries", "--json"]).out).unwrap();
    assert_eq!(v[0]["id"], 7);
    assert_eq!(v[0]["secs"], 125);
    let r = e.mydb(&["locks"]);
    assert!(
        r.out.contains("BLOCKER ID") && r.out.contains("UPDATE orders"),
        "{}",
        r.out
    );
    let r = e.mydb(&["sizes"]);
    assert!(
        r.out.contains("shop") && r.out.contains("1.0 GB"),
        "{}",
        r.out
    );
}

#[test]
fn redundant_indexes_are_found() {
    let e = Env::new("idx", "FROM information_schema.statistics=>shop\\torders\\tPRIMARY\\t0\\tid\\nshop\\torders\\ta\\t1\\tcust\\nshop\\torders\\tab\\t1\\tcust,day\\nshop\\torders\\tcust_dup\\t1\\tcust\\nshop\\tusers\\tPRIMARY\\t0\\tid\\nshop\\tusers\\temail\\t0\\temail\n");
    let r = e.mydb(&["indexes"]);
    assert!(
        r.out.contains("shop.orders") && r.out.contains("a ") && r.out.contains("ab"),
        "{}",
        r.out
    );
    assert!(!r.out.contains("shop.users"), "{}", r.out);
    let v: serde_json::Value = serde_json::from_str(&e.mydb(&["indexes", "--json"]).out).unwrap();
    assert!(
        v["redundant"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["index"] == "a" && x["covered_by"] == "ab"),
        "{v}"
    );
}

#[test]
fn identifier_arguments_are_validated() {
    let e = Env::new("valid", "");
    for args in [
        &["backup", "a;b"][..],
        &["sizes", "--db", "x y"],
        &["indexes", "--db", "-rf"],
        &["config", "get", "a;b"],
    ] {
        let r = e.mydb(args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.all());
        assert!(r.err.contains("not a valid"), "{args:?}: {}", r.all());
    }
    assert!(e.mydb(&["frobnicate"]).err.contains("unknown command"));
}

#[test]
fn config_set_edits_the_mysqld_section_checks_and_rolls_back() {
    let e = Env::new("conf", "@@GLOBAL.max_connections=>100\n");
    let conf = || e.s.read("my.cnf");
    let r = e.mydb(&["config", "set", "max_connections", "250"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        conf().contains("max_connections = 250")
            && !conf().contains("= 100")
            && r.out.contains("checkpoint "),
        "{}",
        conf()
    );
    // a new option lands inside [mysqld], not at the end of the file
    e.mydb(&["config", "set", "slow-query-log", "1"]);
    let c = conf();
    assert!(
        c.find("slow-query-log").unwrap() < c.find("[mysqldump]").unwrap()
            && c.find("slow-query-log").unwrap() > c.find("[mysqld]").unwrap(),
        "{c}"
    );
    // dash and underscore spellings are the same option
    e.mydb(&["config", "set", "slow_query_log", "0"]);
    assert_eq!(conf().matches("slow").count(), 1, "{}", conf());
    let before = conf();
    let r = e.mydb(&["config", "set", "innodb_buffer_pool_size", "lots"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(r.err.contains("put back") && conf() == before);
    let r = e.mydb(&["config", "set", "max_connections", "BROKEN"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert_eq!(conf(), before);
    for bad in [
        &["config", "set", "max_connections", "1'; DROP"][..],
        &["config", "set", "ssl_password", "x"],
        &["config", "set", "a.b", "1"],
    ] {
        assert_eq!(e.mydb(bad).code, 1, "{bad:?}");
    }
    assert_eq!(conf(), before);
    assert!(
        e.mydb(&["config", "set", "max_connections", "9", "--dry-run"])
            .out
            .contains("dry run")
            && conf() == before
    );
    let first = e
        .mydb(&["config", "backups"])
        .out
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert_eq!(e.mydb(&["config", "restore", &first, "--yes"]).code, 0);
    assert!(
        conf().contains("max_connections = 100") && !conf().contains("slow"),
        "{}",
        conf()
    );
    let r = e.mydb(&["config", "unset", "bind-address"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(!conf().contains("bind"));
}

#[test]
fn config_never_prints_secrets() {
    let e = Env::new("show", "");
    let mut c = e.s.read("my.cnf");
    c.push_str("[client]\npassword = hunter2\n");
    e.s.write("my.cnf", &c);
    let r = e.mydb(&["config", "show"]);
    assert!(
        !r.out.contains("hunter2") && r.out.contains("max_connections = 100"),
        "{}",
        r.out
    );
    assert!(!e
        .mydb(&["config", "get", "password"])
        .all()
        .contains("hunter2"));
}

#[test]
fn start_stop_restart_wait_for_the_server() {
    let e = Env::new("svc", &format!("{STATUS}\n{VARS}\n"));
    e.s.write("down", "");
    let r = e.mydb(&["start", "--dry-run"]);
    assert!(
        r.out.contains("mysqld_safe")
            && r.out.contains("dry run")
            && e.s.read("admin.log").is_empty(),
        "{}",
        r.all()
    );
    let r = e.mydb(&["start"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("started") && !exists(&e.s.path("down")),
        "{}",
        r.all()
    );
    assert!(e.mydb(&["start"]).out.contains("already running"));
    let r = e.mydb(&["restart", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("restarted") && e.s.read("admin.log").contains("shutdown"),
        "{}",
        r.all()
    );
    let r = e.mydb(&["stop"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(r.out.contains("stopped") && exists(&e.s.path("down")));
}

#[test]
fn stop_asks_first_when_clients_are_connected() {
    let e = Env::new(
        "ask",
        &format!("{STATUS}\nSELECT COUNT(*) FROM information_schema.processlist=>5\n"),
    );
    let r = e.mydb(&["stop"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.err.contains("5 client connection") && e.s.read("admin.log").is_empty(),
        "{}",
        r.err
    );
    assert_eq!(e.mydb(&["stop", "--yes"]).code, 0);
}

#[test]
fn start_refuses_a_broken_configuration() {
    let e = Env::new("broken", "");
    e.s.write("down", "");
    e.s.write("my.cnf", "[mysqld]\nport = 99999\n");
    let r = e.mydb(&["start"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.err.contains("refusing to start") && e.s.read("admin.log").is_empty(),
        "{}",
        r.err
    );
}

#[test]
fn backup_uses_mysqldump_with_the_password_in_an_option_file() {
    let e = Env::new("backup", "");
    let pw = [("MYDB_PASSWORD", "topsecret".to_string())];
    let r = e.mydb_with(&["backup", "shop", "--dry-run"], &pw, None);
    assert!(
        r.out.contains("--single-transaction")
            && r.out.contains("dry run")
            && !exists(&e.s.path("backups")),
        "{}",
        r.all()
    );
    let r = e.mydb_with(&["backup", "shop"], &pw, None);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("shop-") && r.out.contains(".sql"),
        "{}",
        r.out
    );
    assert!(
        !e.s.read("dump.log").contains("topsecret") && e.s.read("dump.cnf").contains("topsecret")
    );
    assert!(!r.all().contains("topsecret"));
    assert!(e.mydb(&["backups"]).out.contains("shop-"));
    let r = e.mydb(&["backup", "--all", "--dry-run"]);
    assert!(r.out.contains("--all-databases"), "{}", r.out);
    assert!(e.mydb(&["backup"]).err.contains("usage"));
}

#[test]
fn restore_asks_and_wants_drop_typed_for_a_destructive_dump() {
    let e = Env::new("restore", "");
    let plain = e.s.write("plain.sql", "CREATE TABLE t (id int);\n");
    let drops = e.s.write(
        "drops.sql",
        "DROP TABLE IF EXISTS `t`;\nCREATE TABLE t (id int);\n",
    );
    let (p, d) = (plain.display().to_string(), drops.display().to_string());
    assert_eq!(e.mydb(&["restore", &p, "--db", "shop"]).code, 1);
    assert!(e.s.read("stdin.log").is_empty());
    let r = e.mydb(&["restore", &p, "--db", "shop", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        e.s.read("stdin.log").contains("CREATE TABLE") && e.s.read("mysql.log").contains("-D shop"),
        "{}",
        e.s.read("mysql.log")
    );
    let r = e.mydb_with(&["restore", &d, "--db", "shop", "--yes"], &[], Some("no\n"));
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(r.err.contains("not confirmed"));
    let r = e.mydb_with(
        &["restore", &d, "--db", "shop", "--yes", "--create"],
        &[],
        Some("DROP\n"),
    );
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(e
        .s
        .read("sql.log")
        .contains("CREATE DATABASE IF NOT EXISTS `shop`"));
    let r = e.mydb(&["restore", &d, "--dry-run"]);
    assert!(r.out.contains("drops and recreates"), "{}", r.out);
}

#[test]
fn users_flag_risky_accounts_and_hide_hashes() {
    let e = Env::new("users", "FROM mysql.user ORDER BY=>root\\tlocalhost\\tmysql_native_password\\tN\\tN\\tY\\nadmin\\t%\\tcaching_sha2_password\\tY\\tN\\tY\\n\\t%\\tmysql_native_password\\tN\\tN\\tN\n");
    let r = e.mydb(&["users"]);
    assert!(
        r.out.contains("root") && r.out.contains("locked") && r.out.contains("SUPER"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("1 anonymous account")
            && r.out.contains("SUPER account(s) can connect from any host"),
        "{}",
        r.out
    );
    let sql = e.s.read("sql.log");
    assert!(
        !sql.contains("authentication_string") && !sql.contains("Password,"),
        "{sql}"
    );
}

#[test]
fn logs_filter_and_summarise_a_file() {
    let e = Env::new("logs", "");
    e.s.write("err.log", "2026-01-01 0 [Note] ready\n2026-01-01 0 [ERROR] Table './x' is marked as crashed\n2026-01-01 0 [ERROR] Table './x' is marked as crashed\n2026-01-01 0 [Warning] Access denied for user 'bob'\n");
    let env = [("MYDB_LOG", e.s.path("err.log").display().to_string())];
    let r = e.mydb_with(&["logs", "--errors"], &env, None);
    assert!(
        r.out.contains("marked as crashed") && !r.out.contains("ready"),
        "{}",
        r.out
    );
    let r = e.mydb_with(&["logs", "--summary"], &env, None);
    assert!(
        r.out
            .contains("2 errors, 1 warnings, 1 access denied, 2 crash signs"),
        "{}",
        r.out
    );
    assert_eq!(
        e.mydb_with(&["logs", "-n", "1"], &env, None)
            .out
            .lines()
            .count(),
        1
    );
}

#[test]
fn loads_as_a_native_module_in_ish() {
    let e = Env::new("ish", &format!("{STATUS}\n{VARS}\n"));
    let home = e.s.path("home");
    let mdir = home.join("modules");
    std::fs::create_dir_all(&mdir).unwrap();
    // A link, not a copy: running a just-copied binary can fail with "Text file busy".
    std::os::unix::fs::symlink(BIN, mdir.join("ish-module-mysql")).unwrap();
    let env = [
        ("INTENTSHELL_HOME", home.display().to_string()),
        ("MYDB_MYSQL", e.s.path("mysql").display().to_string()),
        ("MYDB_CONF", e.s.path("my.cnf").display().to_string()),
        ("MYDB_SERVICE", "direct".into()),
    ];
    let r = run(
        env!("CARGO_BIN_EXE_ish"),
        &[
            "-c",
            "module load mysql\nmydb status | head -3\nmodule info mysql\nmodule unload mysql",
        ],
        &env,
        None,
    );
    assert!(
        r.out.contains("MySQL is running") && r.out.contains("version:      8.0.36"),
        "{}",
        r.all()
    );
    assert!(r.out.contains("commands:  mydb"), "{}", r.all());
}
