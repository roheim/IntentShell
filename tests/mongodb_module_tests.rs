//! Tests for the bundled `mongodb` module (`modules/mongodb`, command `mdb`).
//!
//! Nothing here depends on the machine's MongoDB, services, sudo or disk:
//!
//! * service and config tests use a stub `mongod` (a shell script that fails
//!   `--outputConfig` when the config says BROKEN and keeps a pid file);
//! * database tests run the real `mdb.js` under `node` against a fake `mongosh`
//!   (`tests/fixtures/mongodb/fake-mongosh.js`) that answers from a JSON file and
//!   logs everything it is sent. They are skipped when `node` is missing;
//! * backups use a stub `mongodump` / `mongorestore`;
//! * the last test talks to a real server: an already running one named by
//!   `MDB_TEST_PORT` (see `tests/mongodb-container.sh`), else a throwaway mongod
//!   it starts on a free port when `mongod` and `mongosh` are installed, else it
//!   is skipped.
#![cfg(unix)]

use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

const STUB_MONGOD: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/calls.log"
mode=start
conf=""
pidf="$D/mongod.pid"
while [ $# -gt 0 ]; do
  case "$1" in
    --outputConfig) mode=check ;;
    --version) mode=ver ;;
    --config) conf=$2; shift ;;
    --pidfilepath) pidf=$2; shift ;;
    --logpath) shift ;;
  esac
  shift
done
case $mode in
  ver) echo "db version v7.0.99"; echo "Build Info: {}" ;;
  check)
    if grep -q BROKEN "$conf"; then echo "Error parsing command line: BROKEN is not a valid option" >&2; exit 2; fi
    cat "$conf"
    exit 0 ;;
  start) sleep 600 >/dev/null 2>&1 </dev/null & echo $! > "$pidf" ;;
esac
exit 0
"#;

const STUB_DUMP: &str = r#"#!/bin/sh
D="$(dirname "$0")"
if [ "$1" = --help ]; then echo "      --config=  path to a YAML config file"; exit 0; fi
echo "$0 $*" >> "$D/dump.log"
out=""
cfg=""
while [ $# -gt 0 ]; do
  case "$1" in
    --out) out=$2; shift ;;
    --config) cfg=$2; shift ;;
  esac
  shift
done
if [ -n "$cfg" ]; then
  echo "$cfg" > "$D/dump-cfg-path"
  cat "$cfg" > "$D/dump-cfg-content"
fi
if [ -n "$out" ]; then mkdir -p "$out/admin" && echo bson > "$out/admin/x.bson"; fi
exit 0
"#;

struct Rig {
    dir: PathBuf,
    have_node: bool,
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn node_path() -> Option<String> {
    let out = Command::new("sh")
        .arg("-c")
        .arg("command -v node")
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if p.is_empty() {
        None
    } else {
        Some(p)
    }
}

const CONF: &str = "storage:\n  dbPath: DIR/data\nsystemLog:\n  destination: file\n  path: DIR/mongod.log\nnet:\n  port: 27017\n  bindIp: 127.0.0.1\nsecurity:\n  authorization: enabled\nprocessManagement:\n  pidFilePath: DIR/mongod.pid\n";

/// The answers of a healthy standalone server (7.0), keyed like fake-mongosh.js expects.
fn healthy() -> Value {
    let cache = json!({
        "bytes currently in the cache": 2_000_000_000u64, "maximum bytes configured": 8_000_000_000u64,
        "tracked dirty bytes in the cache": 100_000_000u64, "pages requested from the cache": 1_000_000u64,
        "pages read into cache": 2000, "unmodified pages evicted": 10, "modified pages evicted": 5, "pages written from cache": 300
    });
    let ss = json!({
        "host": "db1:27017", "version": "7.0.5", "process": "mongod", "uptime": 864000, "uptimeMillis": 864_000_000u64,
        "connections": {"current": 40, "available": 960, "totalCreated": 5000, "active": 5},
        "mem": {"resident": 900, "virtual": 3000}, "storageEngine": {"name": "wiredTiger"},
        "globalLock": {"currentQueue": {"total": 0, "readers": 0, "writers": 0}, "activeClients": {"total": 3, "readers": 1, "writers": 0}},
        "opcounters": {"insert": 1000, "query": 2000, "update": 300, "delete": 100, "getmore": 50, "command": 9000},
        "network": {"bytesIn": 1_000_000, "bytesOut": 5_000_000},
        "wiredTiger": {"cache": cache},
        "locks": {"Global": {"acquireCount": {"r": 1000, "w": 100}, "acquireWaitCount": {"r": 50}, "timeAcquiringMicros": {"r": 5000}}},
        "metrics": {"cursor": {"open": {"total": 2}, "timedOut": 7}}, "asserts": {"regular": 0, "warning": 1, "user": 20},
        "extra_info": {"page_faults": 10},
        "opLatencies": {"reads": {"latency": 2_000_000, "ops": 1000}, "writes": {"latency": 1_000_000, "ops": 100}, "commands": {"latency": 900_000, "ops": 9000}}
    });
    let mut second = ss.clone();
    second["uptimeMillis"] = json!(864_001_000u64);
    second["opcounters"] = json!({"insert": 1010, "query": 2050, "update": 300, "delete": 100, "getmore": 50, "command": 9100});
    second["network"] = json!({"bytesIn": 1_002_048, "bytesOut": 5_010_240});
    second["opLatencies"] = json!({"reads": {"latency": 2_050_000, "ops": 1050}, "writes": {"latency": 1_020_000, "ops": 110}, "commands": {"latency": 910_000, "ops": 9100}});
    json!({
        "auth": null,
        "answers": {
            "buildInfo": {"version": "7.0.5"},
            "serverStatus": ss,
            "serverStatus.second": second,
            "hello": {"isWritablePrimary": true, "maxBsonObjectSize": 16777216},
            "getCmdLineOpts": {"parsed": {"net": {"bindIp": "127.0.0.1", "port": 27017}, "security": {"authorization": "enabled"},
                "net2": {"tls": {"certificateKeyFilePassword": "hunter2"}}, "storage": {"dbPath": "/data"}}},
            "dbStats": {"fsUsedSize": 40_000_000_000u64, "fsTotalSize": 100_000_000_000u64, "collections": 2, "objects": 12345, "dataSize": 5_000_000, "storageSize": 6_000_000, "indexes": 3, "indexSize": 1_000_000},
            "listDatabases": {"databases": [{"name": "shop", "sizeOnDisk": 7_000_000, "empty": false}, {"name": "admin", "sizeOnDisk": 40960, "empty": false}], "totalSize": 7_040_960u64},
            "replSetGetStatus": {"ok": 0, "code": 76, "error": "not running with --replSet"},
            "hostInfo": {"system": {"memSizeMB": 16000, "numCores": 8}, "os": {"name": "Ubuntu", "version": "22.04"}},
            "aggregate.$currentOp": [
                {"opid": 101, "op": "query", "ns": "shop.orders", "secs_running": 12, "client": "10.0.0.5:51000", "appName": "web", "planSummary": "COLLSCAN", "numYields": 3, "effectiveUsers": [{"user": "app", "db": "admin"}], "command": {"find": "orders", "filter": {"ssn": "SECRET-VALUE-123"}}},
                {"opid": 102, "op": "update", "ns": "shop.carts", "secs_running": 1, "client": "10.0.0.6:51001", "appName": "web", "waitingForLock": true, "planSummary": "IXSCAN { _id: 1 }"},
                {"opid": 103, "op": "command", "ns": "admin.$cmd", "secs_running": 0, "client": "127.0.0.1:1", "appName": "ish-mdb"},
                {"opid": 104, "op": "none", "ns": "local.oplog.rs", "secs_running": 99, "desc": "rsSync"}
            ],
            "listCollections": {"cursor": {"firstBatch": [{"name": "orders", "type": "collection"}, {"name": "carts", "type": "collection"}], "id": 0}},
            "aggregate.$collStats.orders": [{"storageStats": {"count": 1000, "size": 500000, "storageSize": 600000, "avgObjSize": 500, "nindexes": 3, "totalIndexSize": 90000, "indexSizes": {"_id_": 20000, "c_1": 30000, "c_1_n_1": 40000}}}],
            "aggregate.$collStats.carts": [{"storageStats": {"count": 10, "size": 1000, "storageSize": 4096, "avgObjSize": 100, "nindexes": 1, "totalIndexSize": 4096, "indexSizes": {"_id_": 4096}}}],
            "aggregate.$indexStats.orders": [
                {"name": "_id_", "key": {"_id": 1}, "accesses": {"ops": 500, "since": "2026-01-01T00:00:00Z"}},
                {"name": "c_1", "key": {"c": 1}, "accesses": {"ops": 0, "since": "2026-01-01T00:00:00Z"}},
                {"name": "c_1_n_1", "key": {"c": 1, "n": 1}, "accesses": {"ops": 42, "since": "2026-01-01T00:00:00Z"}}
            ],
            "aggregate.$indexStats.carts": [{"name": "_id_", "key": {"_id": 1}, "accesses": {"ops": 5, "since": "2026-01-01T00:00:00Z"}}],
            "listIndexes": {"cursor": {"firstBatch": [{"name": "_id_", "key": {"_id": 1}}, {"name": "c_1", "key": {"c": 1}}, {"name": "c_1_n_1", "key": {"c": 1, "n": 1}}], "id": 0}},
            "usersInfo": {"users": [{"user": "root", "db": "admin", "roles": [{"role": "root", "db": "admin"}], "mechanisms": ["SCRAM-SHA-256"],
                "credentials": {"SCRAM-SHA-256": {"storedKey": "STOREDKEY-SECRET", "serverKey": "SERVERKEY-SECRET"}}}]},
            "rolesInfo": {"roles": [{"role": "appRW", "db": "shop", "isBuiltin": false, "roles": [{"role": "readWrite", "db": "shop"}]}]},
            "shop.profile": {"was": 1, "slowms": 100},
            "profile": {"was": 0, "slowms": 100},
            "shop.find": {"cursor": {"firstBatch": [
                {"ts": "2026-12-22T10:00:00Z", "op": "query", "ns": "shop.orders", "millis": 850, "planSummary": "COLLSCAN", "docsExamined": 100000, "nreturned": 3, "command": {"filter": {"ssn": "SECRET-VALUE-123"}}},
                {"ts": "2026-12-22T10:01:00Z", "op": "update", "ns": "shop.carts", "millis": 200, "planSummary": "IXSCAN", "docsExamined": 1, "nreturned": 1}
            ], "id": 0}},
            "killOp": {"info": "attempting to kill op"},
            "getLog": {"log": []}
        }
    })
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("ish-mongodb-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::write(
            dir.join("mongod.conf"),
            CONF.replace("DIR", &dir.display().to_string()),
        )
        .unwrap();
        fs::write(dir.join("mongod.log"), "").unwrap();
        write_exec(&dir.join("mongod"), STUB_MONGOD);
        write_exec(&dir.join("mongodump"), STUB_DUMP);
        write_exec(&dir.join("mongorestore"), STUB_DUMP);
        let have_node = node_path().is_some();
        if have_node {
            write_exec(
                &dir.join("mongosh"),
                &format!(
                    "#!/bin/sh\nexec node '{}/tests/fixtures/mongodb/fake-mongosh.js' \"$@\"\n",
                    env!("CARGO_MANIFEST_DIR")
                ),
            );
        }
        let rig = Rig { dir, have_node };
        rig.set_db(healthy());
        rig
    }

    fn set_db(&self, v: Value) {
        fs::write(self.dir.join("db.json"), serde_json::to_string(&v).unwrap()).unwrap();
    }

    fn edit_db(&self, f: impl FnOnce(&mut Value)) {
        let mut v = healthy();
        f(&mut v);
        self.set_db(v);
    }

    fn conf(&self) -> PathBuf {
        self.dir.join("mongod.conf")
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).unwrap_or_default()
    }

    /// Run `script` in an ish that has loaded the module; returns (stdout+stderr, status).
    fn run(&self, script: &str) -> (String, i32) {
        self.run_with(script, "", &[])
    }

    fn run_with(&self, script: &str, stdin: &str, extra: &[(&str, &str)]) -> (String, i32) {
        let d = &self.dir;
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ish"));
        cmd.arg("-c")
            .arg(format!(
                "module load {}\n{script}",
                env!("CARGO_BIN_EXE_ish-module-mongodb")
            ))
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", d)
            .env("TMPDIR", d)
            .env("INTENTSHELL_HOME", d.join("home"))
            .env("NO_COLOR", "1")
            .env("MDB_BIN", d.join("mongod"))
            .env("MDB_CONF", self.conf())
            .env("MDB_SERVICE", "direct")
            .env("MDB_SUDO", "0")
            .env("MDB_PID", d.join("mongod.pid"))
            .env("MDB_LOG", d.join("mongod.log"))
            .env("MDB_THP_FILE", d.join("no-thp"))
            .env("MDB_PROC", d.join("no-proc"))
            .env("MDB_DUMP", d.join("mongodump"))
            .env("MDB_RESTORE", d.join("mongorestore"))
            .env("MDB_BACKUP_DIR", d.join("backups"))
            .env("MDB_WAIT", "6")
            .env("MDB_READY_TRIES", "2")
            .env("FAKE_MDB_DIR", d);
        if self.have_node {
            cmd.env("MDB_SHELL", d.join("mongosh"));
        } else {
            cmd.env("MDB_SHELL", d.join("no-such-mongosh"));
        }
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).ok();
        let out = child.wait_with_output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (text, out.status.code().unwrap_or(-1))
    }

    /// For tests that need the database half; false (and a note) without node.
    fn need_node(&self) -> bool {
        if !self.have_node {
            eprintln!("skipped: node is not installed");
        }
        self.have_node
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Ok(p) = fs::read_to_string(self.dir.join("mongod.pid")) {
            let _ = Command::new("kill").arg(p.trim()).output();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn parse_json(out: &str) -> Value {
    if let Ok(v) = serde_json::from_str::<Value>(out.trim()) {
        return v;
    }
    let line = out
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{') || l.trim_start().starts_with('['))
        .unwrap_or_else(|| panic!("no JSON in:\n{out}"));
    serde_json::from_str(line).unwrap_or_else(|e| panic!("bad JSON ({e}) in:\n{out}"))
}

// ---------------------------------------------------------------- basics ----

#[test]
fn help_and_unknown_command() {
    let rig = Rig::new("help");
    let (out, rc) = rig.run("mdb help");
    assert_eq!(rc, 0, "{out}");
    for word in [
        "mdb start",
        "mdb health",
        "mdb perf",
        "mdb slow",
        "mdb repl",
        "mdb indexes",
        "mdb backup",
        "mdb config",
    ] {
        assert!(out.contains(word), "help lacks {word}:\n{out}");
    }
    let (out, rc) = rig.run("mdb frobnicate");
    assert_eq!(rc, 1);
    assert!(out.contains("unknown command: frobnicate"), "{out}");
}

#[test]
fn command_name_does_not_shadow_mongo_binaries() {
    let rig = Rig::new("names");
    let (out, _) = rig.run("module info mongodb");
    assert!(out.contains("mdb"), "{out}");
    for name in ["mongod", "mongo", "mongosh"] {
        assert!(
            !out.lines().any(|l| l.trim() == name),
            "module defines {name}:\n{out}"
        );
    }
}

// --------------------------------------------------------- config / check ----

#[test]
fn check_accepts_and_rejects_configuration() {
    let rig = Rig::new("check");
    let (out, rc) = rig.run("mdb check");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("mongod accepts the configuration") && out.contains("configuration ok"),
        "{out}"
    );
    fs::write(
        rig.conf(),
        format!(
            "{}\nBROKEN: 1\n",
            CONF.replace("DIR", &rig.dir.display().to_string())
        ),
    )
    .unwrap();
    let (out, rc) = rig.run("mdb check");
    assert_eq!(rc, 1, "{out}");
    assert!(
        out.contains("[FAIL] mongod:") && out.contains("configuration has errors"),
        "{out}"
    );
}

#[test]
fn check_lints_the_file_itself() {
    let rig = Rig::new("lint");
    fs::write(rig.conf(), "net:\n\tport: 27017\n").unwrap();
    let (out, rc) = rig.run("mdb check");
    assert_eq!(rc, 1);
    assert!(out.contains("tab characters"), "{out}");
    fs::write(rig.conf(), "net:\n  port: abc\n  bindIp: 0.0.0.0\n").unwrap();
    let (out, rc) = rig.run("mdb check");
    assert_eq!(rc, 1);
    assert!(
        out.contains("net.port is not a port number")
            && out.contains("bindIp is 0.0.0.0 but authentication is off"),
        "{out}"
    );
    let (out, _) = rig.run("mdb check --json");
    let v = parse_json(&out);
    assert_eq!(v["ok"], json!(false));
    assert!(v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["level"] == "fail"));
}

#[test]
fn config_get_and_secrets_are_never_printed() {
    let rig = Rig::new("secrets");
    let mut c = fs::read_to_string(rig.conf()).unwrap();
    c.push_str("setParameter:\n  tlsPassword: hunter2\n");
    c.push_str("net2:\n  tls:\n    certificateKeyFilePassword: hunter2\n");
    fs::write(rig.conf(), c).unwrap();
    let (out, rc) = rig.run("mdb config get net.port\nmdb config show\nmdb check\nmdb config get net2.tls.certificateKeyFilePassword");
    assert!(out.contains("27017"), "{out}");
    assert!(!out.contains("hunter2"), "a secret leaked:\n{out}");
    assert!(
        out.contains("<redacted>") && out.contains("refusing to print"),
        "{out}"
    );
    assert_eq!(rc, 1);
    let (out, rc) = rig.run("mdb config set setParameter.tlsPassword abc");
    assert_eq!(rc, 1);
    assert!(out.contains("refusing to write"), "{out}");
}

#[test]
fn config_set_edits_in_place_inserts_and_dry_runs() {
    let rig = Rig::new("cset");
    let before = rig.read("mongod.conf");
    let (out, rc) = rig.run("mdb config set net.port 27020 --dry-run");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("port: 27020") && out.contains("would run: configuration check"),
        "{out}"
    );
    assert_eq!(rig.read("mongod.conf"), before, "dry run changed the file");

    let (out, rc) = rig.run("mdb config set net.port 27020");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("net.port set to 27020") && out.contains("config ok"),
        "{out}"
    );
    let now = rig.read("mongod.conf");
    assert!(
        now.contains("  port: 27020") && !now.contains("27017"),
        "{now}"
    );
    assert!(
        now.contains("security:\n  authorization: enabled"),
        "other sections untouched:\n{now}"
    );

    // a key under sections that do not exist yet creates them, at the right depth
    let (out, rc) = rig.run("mdb config set storage.wiredTiger.engineConfig.cacheSizeGB 2");
    assert_eq!(rc, 0, "{out}");
    let now = rig.read("mongod.conf");
    assert!(
        now.contains("storage:\n  dbPath:")
            && now.contains("  wiredTiger:\n    engineConfig:\n      cacheSizeGB: 2"),
        "{now}"
    );
    let (out, _) = rig.run("mdb config get storage.wiredTiger.engineConfig.cacheSizeGB");
    assert_eq!(out.trim(), "2");

    // a brand new top-level section goes at the end
    let (_, rc) = rig.run("mdb config set operationProfiling.slowOpThresholdMs 50");
    assert_eq!(rc, 0);
    assert!(rig
        .read("mongod.conf")
        .trim_end()
        .ends_with("operationProfiling:\n  slowOpThresholdMs: 50"));

    // it also validated the result with the stub mongod
    assert!(rig.read("calls.log").contains("--outputConfig"));
}

#[test]
fn config_set_rolls_back_a_change_that_fails_the_check_and_can_restore() {
    let rig = Rig::new("crollback");
    let before = rig.read("mongod.conf");
    let (out, rc) = rig.run("mdb config set storage.dbPath /does/not/exist");
    assert_eq!(rc, 1, "{out}");
    assert!(
        out.contains("storage.dbPath /does/not/exist does not exist")
            && out.contains("restoring the previous file"),
        "{out}"
    );
    assert_eq!(
        rig.read("mongod.conf"),
        before,
        "the bad change was not rolled back"
    );

    // validation of keys and values
    for bad in [
        "mdb config set net.port",
        "mdb config set 1bad x",
        "mdb config set net.bindIp 'a b'",
        "mdb config set net.bindIp 'x;y'",
    ] {
        let (out, rc) = rig.run(bad);
        assert_eq!(rc, 1, "{bad}: {out}");
    }
    assert_eq!(rig.read("mongod.conf"), before);

    // checkpoints and restore
    let (_, rc) = rig.run("mdb config set net.port 27030");
    assert_eq!(rc, 0);
    let (out, _) = rig.run("mdb config backups");
    assert!(out.contains("-config"), "{out}");
    let (out, rc) = rig.run("mdb config restore latest");
    assert_eq!(rc, 0, "{out}");
    assert_eq!(rig.read("mongod.conf"), before);
}

#[test]
fn config_set_fires_a_hook() {
    let rig = Rig::new("chook");
    let marker = rig.dir.join("hook.out");
    let (out, rc) = rig.run(&format!(
        "fn on_cfg(a, b)\n  echo \"$HOOK_EVENT $1 $2\" > {m}\nend\nhook add mdb:config on_cfg\nmdb config set net.port 27040\nmdb config set net.port 27041 --dry-run",
        m = marker.display()
    ));
    assert_eq!(rc, 0, "{out}");
    assert_eq!(
        fs::read_to_string(&marker).unwrap().trim(),
        "mdb:config net.port 27040"
    );
}

// --------------------------------------------------------------- service ----

#[test]
fn start_stop_restart_status_cycle() {
    let rig = Rig::new("svc");
    let (out, rc) = rig.run("mdb status");
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("mongod 7.0.99: not running"), "{out}");

    let (out, rc) = rig.run("mdb start --dry-run");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("would run:")
            && out.contains(if cfg!(target_os = "macos") {
                "nohup "
            } else {
                "--fork"
            }),
        "{out}"
    );
    assert!(
        !rig.dir.join("mongod.pid").exists(),
        "dry run started mongod"
    );

    let (out, rc) = rig.run("mdb start");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("mongod started (pid "), "{out}");
    let (out, _) = rig.run("mdb start");
    assert!(out.contains("already running"), "{out}");
    let pid1 = rig.read("mongod.pid").trim().to_string();

    let (out, rc) = rig.run("mdb status");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("running (pid ") && out.contains("config:       ok"),
        "{out}"
    );

    let (out, rc) = rig.run("mdb restart --dry-run");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("would run: kill -TERM"), "{out}");
    let (out, rc) = rig.run("mdb restart");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("mongod restarted"), "{out}");
    assert_ne!(
        rig.read("mongod.pid").trim(),
        pid1,
        "restart did not start a new process"
    );

    let (out, rc) = rig.run("mdb stop");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("mongod stopped"), "{out}");
    let (out, _) = rig.run("mdb stop");
    assert!(out.contains("not running"), "{out}");
}

#[test]
fn service_commands_stay_on_the_server_they_are_aimed_at() {
    let rig = Rig::new("target");
    for (var, value) in [
        ("MDB_PORT", "27999"),
        ("MDB_HOST", "db.example"),
        ("MDB_URI", "mongodb://u:p%40x@db.example:27017/admin"),
        ("MDB_URI", "mongodb://127.0.0.1:27999"),
    ] {
        for cmd in ["mdb start", "mdb stop", "mdb restart"] {
            let (out, rc) = rig.run_with(cmd, "", &[(var, value)]);
            assert_eq!(rc, 1, "{var}={value} {cmd}: {out}");
            assert!(
                out.contains("server") && !out.contains("p%40x"),
                "{var}={value} {cmd}: {out}"
            );
        }
    }
    assert!(!rig.dir.join("mongod.pid").exists(), "a server was started");
    let (out, rc) = rig.run_with(
        "mdb start --dry-run",
        "",
        &[("MDB_URI", "mongodb://u:pw@localhost/admin")],
    );
    assert_eq!(rc, 0, "{out}");
}

#[test]
fn start_and_restart_refuse_a_broken_config() {
    let rig = Rig::new("brokensvc");
    let (_, rc) = rig.run("mdb start");
    assert_eq!(rc, 0);
    let pid = rig.read("mongod.pid");
    fs::write(
        rig.conf(),
        format!(
            "{}\nBROKEN: 1\n",
            CONF.replace("DIR", &rig.dir.display().to_string())
        ),
    )
    .unwrap();
    let (out, rc) = rig.run("mdb restart");
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("not touching the server"), "{out}");
    assert_eq!(
        rig.read("mongod.pid"),
        pid,
        "a running server was restarted with a broken config"
    );
    let (out, rc) = rig.run("mdb stop");
    assert_eq!(rc, 0, "stop needs no valid config: {out}");
}

#[test]
fn service_commands_fire_hook_events() {
    let rig = Rig::new("svchook");
    let log = rig.dir.join("events.log");
    let (out, rc) = rig.run(&format!(
        "fn ev(a)\n  echo \"$HOOK_EVENT\" >> {l}\nend\nhook add mdb:started ev\nhook add mdb:stopped ev\nhook add mdb:restarted ev\nmdb start\nmdb restart\nmdb stop\nmdb stop",
        l = log.display()
    ));
    assert_eq!(rc, 0, "{out}");
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "mdb:started\nmdb:restarted\nmdb:stopped\n"
    );
}

#[test]
fn stopping_a_replica_set_primary_asks_first() {
    let rig = Rig::new("primary");
    if !rig.need_node() {
        return;
    }
    rig.edit_db(|v| {
        v["answers"]["hello"] =
            json!({"setName": "rs0", "isWritablePrimary": true, "hosts": ["a:1", "b:1", "c:1"]})
    });
    let (_, rc) = rig.run("mdb start");
    assert_eq!(rc, 0);
    let (out, rc) = rig.run("mdb stop");
    assert_eq!(rc, 1, "{out}");
    assert!(
        out.contains("PRIMARY of a 3-member replica set") && out.contains("not done"),
        "{out}"
    );
    assert!(rig.dir.join("mongod.pid").exists());
    let (out, rc) = rig.run_with("mdb restart --dry-run\nmdb stop", "y\n", &[]);
    assert_eq!(rc, 0, "{out}");
    let (out, rc) = rig.run("mdb start\nmdb stop --yes");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("mongod stopped"), "{out}");
}

// -------------------------------------------------------------- database ----

#[test]
fn status_shows_the_database_and_json() {
    let rig = Rig::new("status");
    if !rig.need_node() {
        return;
    }
    rig.run("mdb start");
    let (out, rc) = rig.run("mdb status");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("version:      7.0.5 (mongod, wiredTiger)")
            && out.contains("role:         standalone"),
        "{out}"
    );
    assert!(
        out.contains("connections:  40 open, 960 available")
            && out.contains("cache 1.9 GB of 7.5 GB"),
        "{out}"
    );
    let (out, rc) = rig.run("mdb status --json");
    assert_eq!(rc, 0);
    let v = parse_json(&out);
    assert_eq!(v["running"], json!(true));
    assert_eq!(v["config_ok"], json!(true));
    assert_eq!(v["database"]["version"], json!("7.0.5"));
    assert_eq!(v["database"]["connections_current"], json!(40));
}

#[test]
fn status_explains_an_unreachable_or_unauthenticated_database() {
    let rig = Rig::new("status-auth");
    if !rig.need_node() {
        return;
    }
    rig.edit_db(|v| v["auth"] = json!({"user": "root", "password": "p4ss-w0rd"}));
    rig.run("mdb start");
    let (out, _) = rig.run("mdb status");
    assert!(
        out.contains("not reachable") && out.contains("requires authentication"),
        "{out}"
    );
    let (out, rc) = rig.run_with(
        "mdb status",
        "",
        &[("MDB_USER", "root"), ("MDB_PASSWORD", "p4ss-w0rd")],
    );
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("version:      7.0.5"), "{out}");
}

#[test]
fn health_reports_a_healthy_server() {
    let rig = Rig::new("health");
    if !rig.need_node() {
        return;
    }
    rig.run("mdb start");
    let (out, rc) = rig.run("mdb health");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("MongoDB is healthy (") && out.contains("0 warnings, 0 failures"),
        "{out}"
    );
    assert!(
        out.contains("[ ok ] connections 40 of 1000 used (4%)")
            && out.contains("data disk 40% used"),
        "{out}"
    );
    let (out, rc) = rig.run("mdb health --json");
    assert_eq!(rc, 0);
    let v = parse_json(&out);
    assert_eq!(v["status"], json!("healthy"));
    assert!(v["checks"].as_array().unwrap().len() >= 8);
}

#[test]
fn health_flags_problems_and_sets_the_exit_status() {
    let rig = Rig::new("unhealthy");
    if !rig.need_node() {
        return;
    }
    rig.run("mdb start");
    // warnings only: restart + a deep lock queue; --strict turns them into status 1
    rig.edit_db(|v| {
        v["answers"]["serverStatus"]["uptime"] = json!(60);
        v["answers"]["serverStatus"]["globalLock"]["currentQueue"]["total"] = json!(12);
    });
    let (out, rc) = rig.run("mdb health");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("restarted recently")
            && out.contains("12 operations queued for locks")
            && out.contains("healthy, with warnings"),
        "{out}"
    );
    let (_, rc) = rig.run("mdb health --strict");
    assert_eq!(rc, 1);

    // failures: connections nearly exhausted, auth off on a public address, disk 98%, a down member, no primary
    rig.edit_db(|v| {
        v["answers"]["serverStatus"]["connections"] = json!({"current": 980, "available": 20, "totalCreated": 9});
        v["answers"]["getCmdLineOpts"] = json!({"parsed": {"net": {"bindIp": "0.0.0.0"}}});
        v["answers"]["dbStats"] = json!({"fsUsedSize": 98, "fsTotalSize": 100});
        v["answers"]["hello"] = json!({"setName": "rs0", "secondary": true});
        v["answers"]["replSetGetStatus"] = json!({"set": "rs0", "members": [
            {"name": "a:1", "health": 0, "stateStr": "(not reachable/healthy)", "lastHeartbeatMessage": "Connection refused"},
            {"name": "b:1", "health": 1, "stateStr": "SECONDARY", "optimeDate": "2026-12-22T10:00:00Z"}]});
    });
    let (out, rc) = rig.run("mdb health");
    assert_eq!(rc, 2, "{out}");
    for needle in [
        "[FAIL] connections 980 of 1000 used (98%)",
        "[FAIL] authentication is off and mongod listens on 0.0.0.0",
        "[FAIL] data disk 98% used",
        "[FAIL] member a:1 is down: Connection refused",
        "[FAIL] replica set rs0 has no primary",
        "UNHEALTHY",
    ] {
        assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
    }
}

#[test]
fn health_still_reports_local_findings_when_the_database_is_down() {
    let rig = Rig::new("health-down");
    if !rig.need_node() {
        return;
    }
    rig.edit_db(|v| v["connect_error"] = json!("connect ECONNREFUSED 127.0.0.1:27017"));
    let (out, rc) = rig.run("mdb health");
    assert_eq!(rc, 2, "{out}");
    assert!(
        out.contains("mongod is not running") && out.contains("cannot connect to the database"),
        "{out}"
    );
    // and without mongosh at all
    let (out, rc) = rig.run_with("mdb health", "", &[("MDB_SHELL", "/no/such/mongosh")]);
    assert_eq!(rc, 2, "{out}");
    assert!(out.contains("mongosh not found"), "{out}");
}

#[test]
fn perf_computes_rates_from_two_samples() {
    let rig = Rig::new("perf");
    if !rig.need_node() {
        return;
    }
    let (out, rc) = rig.run("mdb perf");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("insert 10   query 50   update 0   delete 0   getmore 0   command 100"),
        "{out}"
    );
    assert!(
        out.contains("connections:  40 open, 960 available") && out.contains("hit ratio 99.8%"),
        "{out}"
    );
    assert!(
        out.contains("reads 1 ms") && out.contains("writes 2 ms"),
        "{out}"
    );
    let (out, _) = rig.run("mdb perf --json");
    let v = parse_json(&out);
    assert_eq!(v["ops_per_sec"]["query"].as_f64(), Some(50.0));
    assert_eq!(v["cache"]["max_bytes"], json!(8_000_000_000u64));
    assert_eq!(v["network_in_bytes_per_sec"].as_f64(), Some(2048.0));
}

#[test]
fn ops_hides_internal_ops_and_never_shows_query_documents() {
    let rig = Rig::new("ops");
    if !rig.need_node() {
        return;
    }
    let (out, rc) = rig.run("mdb ops");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("shop.orders") && out.contains("COLLSCAN") && out.contains("waiting-lock"),
        "{out}"
    );
    assert!(
        !out.contains("SECRET-VALUE-123"),
        "an operation's query leaked:\n{out}"
    );
    assert!(
        !out.contains("rsSync") && !out.contains("admin.$cmd"),
        "internal ops shown:\n{out}"
    );
    let first = out.lines().position(|l| l.contains("101")).unwrap();
    let second = out.lines().position(|l| l.contains("102")).unwrap();
    assert!(first < second, "longest running first");
    let (out, _) = rig.run("mdb ops --min-secs 5 --json");
    let v = parse_json(&out);
    assert_eq!(v["total"], json!(1));
    assert_eq!(v["ops"][0]["opid"], json!(101));
    assert!(!out.contains("SECRET-VALUE-123"));
}

#[test]
fn slow_reads_the_profiler_and_hides_commands() {
    let rig = Rig::new("slow");
    if !rig.need_node() {
        return;
    }
    let (out, rc) = rig.run("mdb slow shop --ms 150");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("850") && out.contains("shop.orders") && out.contains("COLLSCAN"),
        "{out}"
    );
    assert!(
        out.contains("never shown") && !out.contains("SECRET-VALUE-123"),
        "{out}"
    );
    // profiling off: says how to turn it on
    rig.edit_db(|v| v["answers"]["shop.profile"] = json!({"was": 0, "slowms": 100}));
    let (out, _) = rig.run("mdb slow shop");
    assert!(
        out.contains("profiling is off for: shop") && out.contains("mdb profile DB slow 100"),
        "{out}"
    );
}

#[test]
fn slow_falls_back_to_the_log_when_the_profiler_is_off() {
    let rig = Rig::new("slowlog");
    if !rig.need_node() {
        return;
    }
    rig.edit_db(|v| {
        v["answers"]["shop.profile"] = json!({"was": 0, "slowms": 100});
        v["answers"]["getLog"] = json!({"log": [
            "{\"t\":{},\"s\":\"I\",\"msg\":\"Slow query\",\"attr\":{\"ns\":\"shop.orders\",\"durationMillis\":777,\"planSummary\":\"COLLSCAN\",\"type\":\"command\",\"command\":{\"filter\":{\"x\":\"SECRET-VALUE-123\"}}}}",
            "2026-12-22T10:00:00.000+0000 I COMMAND  [conn5] command shop.carts command: find { find: \"carts\" } planSummary: IXSCAN 300ms"
        ]});
    });
    let (out, _) = rig.run("mdb slow shop");
    assert!(
        out.contains("777")
            && out.contains("shop.orders")
            && out.contains("300")
            && out.contains("shop.carts"),
        "{out}"
    );
    assert!(
        out.contains("server log") && !out.contains("SECRET-VALUE-123"),
        "{out}"
    );
}

#[test]
fn memory_connections_and_locks() {
    let rig = Rig::new("mem");
    if !rig.need_node() {
        return;
    }
    let (out, rc) = rig.run("mdb memory");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("8 cores, 16000 MB RAM")
            && out.contains("900 MB resident")
            && out.contains("dirty"),
        "{out}"
    );
    let (out, _) = rig.run("mdb connections");
    assert!(
        out.contains("open: 40") && out.contains("10.0.0.5") && out.contains("web"),
        "{out}"
    );
    assert!(
        !out.contains("127.0.0.1"),
        "our own connection counted:\n{out}"
    );
    let (out, _) = rig.run("mdb locks");
    assert!(
        out.contains("Global") && out.contains("5%")
            || out.contains("4.8%")
            || out.contains("WAIT%"),
        "{out}"
    );
    assert!(
        out.contains("operations waiting for a lock") && out.contains("shop.carts"),
        "{out}"
    );
}

#[test]
fn replication_status() {
    let rig = Rig::new("repl");
    if !rig.need_node() {
        return;
    }
    let (out, _) = rig.run("mdb repl");
    assert!(out.contains("replication is not enabled"), "{out}");
    rig.edit_db(|v| {
        v["answers"]["replSetGetStatus"] = json!({"set": "rs0", "members": [
            {"name": "a:1", "health": 1, "stateStr": "PRIMARY", "uptime": 5000, "optimeDate": "2026-12-22T10:00:30Z", "self": true},
            {"name": "b:1", "health": 1, "stateStr": "SECONDARY", "uptime": 4000, "optimeDate": "2026-12-22T10:00:25Z", "pingMs": 3, "syncSourceHost": "a:1"}]});
        v["answers"]["local.find"] = json!({"cursor": {"firstBatch": [{"ts": {"t": 1_766_400_000u64, "i": 1}}], "id": 0}});
        v["answers"]["local.collStats"] = json!({"maxSize": 1_000_000_000u64, "size": 400_000_000u64});
    });
    let (out, rc) = rig.run("mdb repl");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("replica set rs0")
            && out.contains("PRIMARY")
            && out.contains("5s")
            && out.contains("syncing")
            || out.contains("a:1"),
        "{out}"
    );
    assert!(out.contains("oplog: window"), "{out}");
    let (out, _) = rig.run("mdb repl --json");
    let v = parse_json(&out);
    assert_eq!(v["members"][1]["lag_s"], json!(5));
}

#[test]
fn sizes_and_indexes() {
    let rig = Rig::new("sizes");
    if !rig.need_node() {
        return;
    }
    let (out, _) = rig.run("mdb dbs");
    assert!(
        out.contains("shop") && out.contains("total on disk: 6.7 MB"),
        "{out}"
    );
    let (out, _) = rig.run("mdb colls shop");
    let orders = out.lines().position(|l| l.starts_with("orders")).unwrap();
    let carts = out.lines().position(|l| l.starts_with("carts")).unwrap();
    assert!(orders < carts, "largest collection first:\n{out}");
    let (out, _) = rig.run("mdb colls shop --json");
    assert_eq!(parse_json(&out)["collections"][0]["count"], json!(1000));
    let (out, rc) = rig.run("mdb colls");
    assert_eq!(rc, 2, "{out}");
    assert!(out.contains("usage: mdb colls"), "{out}");

    let (out, _) = rig.run("mdb indexes shop orders");
    let c1 = out.lines().find(|l| l.contains(" c_1 ")).unwrap();
    assert!(
        c1.contains("UNUSED") && c1.contains("PREFIX-OF-ANOTHER"),
        "{out}"
    );
    assert!(
        !out.lines()
            .find(|l| l.contains("c_1_n_1"))
            .unwrap()
            .contains("UNUSED"),
        "{out}"
    );
    assert!(
        !out.lines()
            .find(|l| l.contains("_id_"))
            .unwrap()
            .contains("UNUSED"),
        "{out}"
    );
    assert!(
        out.contains("1 unused, 1 index(es) that are a prefix"),
        "{out}"
    );
}

#[test]
fn users_roles_and_options_never_print_credentials() {
    let rig = Rig::new("users");
    if !rig.need_node() {
        return;
    }
    let (out, rc) = rig.run("mdb users\nmdb users --json\nmdb roles\nmdb opts\nmdb opts --json");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("root") && out.contains("root@admin") && out.contains("appRW"),
        "{out}"
    );
    for secret in ["STOREDKEY-SECRET", "SERVERKEY-SECRET", "hunter2"] {
        assert!(
            !out.contains(secret),
            "credential-like token leaked in output:\n{out}"
        );
    }
    assert!(
        out.contains("net2.tls.certificateKeyFilePassword = <redacted>"),
        "{out}"
    );
}

// ------------------------------------------------------------ the actions ----

#[test]
fn killop_and_profile_confirm_and_dry_run() {
    let rig = Rig::new("actions");
    if !rig.need_node() {
        return;
    }
    let (out, rc) = rig.run("mdb killop 101 --dry-run");
    assert_eq!(rc, 0);
    assert!(out.contains("would run: killOp 101"), "{out}");
    assert!(
        !rig.read("mongosh.log").contains("killOp"),
        "dry run reached the server"
    );

    let (out, rc) = rig.run("mdb killop 101");
    assert_eq!(rc, 1, "no answer means no: {out}");
    assert!(
        out.contains("not killed") && !rig.read("mongosh.log").contains("\"action\":\"killOp\""),
        "{out}"
    );

    let (out, rc) = rig.run("mdb killop 101 --yes");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("kill operation 101"), "{out}");
    assert!(
        rig.read("mongosh.log").contains("\"action\":\"killOp\""),
        "killOp never sent"
    );
    let (out, rc) = rig.run("mdb killop 'a;b' --yes");
    assert_eq!(rc, 1);
    assert!(out.contains("not an operation id"), "{out}");

    // profile: reading is free, 'all' asks
    let (out, rc) = rig.run("mdb profile shop");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("shop: profiling slow"), "{out}");
    let (out, rc) = rig.run("mdb profile shop all");
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("profiling not changed"), "{out}");
    let (_, rc) = rig.run("mdb profile shop slow 50");
    assert_eq!(rc, 0);
    assert!(rig
        .read("mongosh.log")
        .contains("\"command\":{\"profile\":1,\"slowms\":50}"));
    let (_, rc) = rig.run("mdb profile shop bogus");
    assert_eq!(rc, 1);
}

// ------------------------------------------------------- credentials ----

#[test]
fn passwords_never_reach_a_command_line_or_the_output() {
    let rig = Rig::new("creds");
    if !rig.need_node() {
        return;
    }
    rig.edit_db(|v| {
        v["auth"] = json!({"user": "root", "password": "Pa$$w0rd-SECRET"});
        v["connect_error"] = Value::Null;
    });
    let env = [("MDB_USER", "root"), ("MDB_PASSWORD", "Pa$$w0rd-SECRET")];
    let (out, rc) = rig.run_with("mdb dbs\nmdb users\nmdb perf\nmdb health", "", &env);
    assert!(!out.contains("Pa$$w0rd-SECRET"), "{out}");
    assert!(
        out.contains("shop"),
        "login should have worked (rc={rc}):\n{out}"
    );
    let log = rig.read("mongosh.log");
    assert!(
        !log.contains("Pa$$w0rd-SECRET"),
        "the password reached mongosh's command line or URI:\n{log}"
    );
    assert!(log.contains("\"auth\":\"root\""), "{log}");

    // a wrong password is reported without echoing it
    let (out, rc) = rig.run_with(
        "mdb dbs",
        "",
        &[("MDB_USER", "root"), ("MDB_PASSWORD", "wrong-SECRET")],
    );
    assert_eq!(rc, 3, "{out}");
    assert!(
        out.contains("Authentication failed") && !out.contains("wrong-SECRET"),
        "{out}"
    );

    // MDB_PASSWORD_FILE works
    fs::write(rig.dir.join("pw"), "Pa$$w0rd-SECRET\n").unwrap();
    let (out, _) = rig.run_with(
        "mdb dbs",
        "",
        &[
            ("MDB_USER", "root"),
            ("MDB_PASSWORD_FILE", rig.dir.join("pw").to_str().unwrap()),
        ],
    );
    assert!(out.contains("shop"), "{out}");

    // credentials inside a URI are masked in error messages
    rig.edit_db(|v| v["connect_error"] = json!("could not connect to %URI%"));
    let (out, rc) = rig.run_with(
        "mdb dbs",
        "",
        &[(
            "MDB_URI",
            "mongodb://root:UriPW-SECRET@db.example:27017/admin",
        )],
    );
    assert_eq!(rc, 3, "{out}");
    assert!(
        out.contains("mongodb://***@db.example") && !out.contains("UriPW-SECRET"),
        "{out}"
    );
}

// ------------------------------------------------------------- logs ----

#[test]
fn logs_tail_filter_and_summarize() {
    let rig = Rig::new("logs");
    let mut log = String::new();
    log.push_str("{\"t\":{},\"s\":\"I\",\"c\":\"NETWORK\",\"msg\":\"Connection accepted\"}\n");
    log.push_str(
        "{\"t\":{},\"s\":\"E\",\"c\":\"STORAGE\",\"msg\":\"WiredTiger error: disk full\"}\n",
    );
    log.push_str(
        "{\"t\":{},\"s\":\"E\",\"c\":\"STORAGE\",\"msg\":\"WiredTiger error: disk full\"}\n",
    );
    log.push_str(
        "{\"t\":{},\"s\":\"W\",\"c\":\"CONTROL\",\"msg\":\"Access control is not enabled\"}\n",
    );
    log.push_str("{\"t\":{},\"s\":\"I\",\"c\":\"COMMAND\",\"msg\":\"Slow query\",\"attr\":{\"ns\":\"shop.orders\"}}\n");
    log.push_str(
        "2026-12-22T10:00:00.000+0000 I ACCESS   [conn9] Authentication failed for user x\n",
    );
    fs::write(rig.dir.join("mongod.log"), log).unwrap();
    let (out, rc) = rig.run("mdb logs -n 2");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("Authentication failed") && !out.contains("Connection accepted"),
        "{out}"
    );
    let (out, _) = rig.run("mdb logs --errors");
    assert_eq!(out.matches("disk full").count(), 2, "{out}");
    assert!(!out.contains("Connection accepted"), "{out}");
    let (out, _) = rig.run("mdb logs --slow");
    assert!(
        out.contains("Slow query") && !out.contains("disk full"),
        "{out}"
    );
    let (out, _) = rig.run("mdb logs --summary");
    assert!(
        out.contains("error 2")
            && out.contains("warning 1")
            && out.contains("slow queries 1")
            && out.contains("failed logins 1"),
        "{out}"
    );
    assert!(out.contains("2  WiredTiger error: disk full"), "{out}");
    let (out, rc) = rig.run("mdb logs -n abc");
    assert_eq!(rc, 1);
    assert!(out.contains("-n needs a number"), "{out}");
}

#[test]
fn health_notices_errors_in_the_log() {
    let rig = Rig::new("healthlog");
    if !rig.need_node() {
        return;
    }
    fs::write(
        rig.dir.join("mongod.log"),
        "{\"s\":\"E\",\"msg\":\"boom\"}\n{\"s\":\"F\",\"msg\":\"bang\"}\n",
    )
    .unwrap();
    rig.run("mdb start");
    let (out, rc) = rig.run("mdb health");
    assert_eq!(rc, 2, "{out}");
    assert!(
        out.contains("fatal entries in the last 500 log lines"),
        "{out}"
    );
}

// ----------------------------------------------------------- backups ----

#[test]
fn backup_passes_the_password_through_a_private_file() {
    let rig = Rig::new("backup");
    let env = [
        ("MDB_USER", "root"),
        ("MDB_PASSWORD", "Pa$$w0rd-SECRET\"quote"),
    ];
    let (out, rc) = rig.run("mdb backup --dry-run --gzip");
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("would run: mongodump of all databases --gzip")
            && !rig.dir.join("backups").exists(),
        "{out}"
    );

    let (out, rc) = rig.run_with("mdb backup --db shop --gzip", "", &env);
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("backup written to") && out.contains("-shop"),
        "{out}"
    );
    assert!(!out.contains("Pa$$w0rd-SECRET"), "{out}");
    let calls = rig.read("dump.log");
    assert!(
        !calls.contains("Pa$$w0rd-SECRET"),
        "the password is on mongodump's command line:\n{calls}"
    );
    assert!(
        calls.contains("--username root")
            && calls.contains("--db shop")
            && calls.contains("--gzip")
            && calls.contains("--config "),
        "{calls}"
    );
    assert_eq!(
        rig.read("dump-cfg-content").trim(),
        "password: \"Pa$$w0rd-SECRET\\\"quote\"",
        "password file content"
    );
    let cfg = rig.read("dump-cfg-path");
    assert!(
        !Path::new(cfg.trim()).exists(),
        "the temporary password file was left behind: {cfg}"
    );

    let (out, rc) = rig.run("mdb backups");
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("-shop"), "{out}");
    let (out, rc) = rig.run("mdb backup --oplog --db shop");
    assert_eq!(rc, 1);
    assert!(out.contains("--oplog needs a whole-server backup"), "{out}");
    let (out, rc) = rig.run("mdb backup --dir 'rel/path'");
    assert_eq!(rc, 1);
    assert!(out.contains("absolute path"), "{out}");
}

#[test]
fn restore_asks_and_drop_needs_a_typed_word() {
    let rig = Rig::new("restore");
    let src = rig.dir.join("dump1");
    fs::create_dir_all(src.join("shop")).unwrap();
    let cmd = format!("mdb restore {}", src.display());
    let (out, rc) = rig.run(&cmd);
    assert_eq!(rc, 1, "no input means no: {out}");
    assert!(
        out.contains("not restored") && !rig.dir.join("dump.log").exists(),
        "{out}"
    );
    let (out, rc) = rig.run_with(&cmd, "y\n", &[]);
    assert_eq!(rc, 0, "{out}");
    assert!(rig.read("dump.log").contains(&src.display().to_string()));
    let (out, rc) = rig.run_with(&format!("{cmd} --drop"), "y\n", &[]);
    assert_eq!(rc, 1, "y is not enough for --drop: {out}");
    let (out, rc) = rig.run_with(&format!("{cmd} --drop --db shop"), "DROP\n", &[]);
    assert_eq!(rc, 0, "{out}");
    let calls = rig.read("dump.log");
    assert!(
        calls.contains("--drop") && calls.contains("--nsInclude shop.*"),
        "{calls}"
    );
    let (out, rc) = rig.run(&format!("{cmd} --drop --dry-run"));
    assert_eq!(rc, 0);
    assert!(out.contains("would be DROPPED"), "{out}");
    let (out, rc) = rig.run("mdb restore /no/such/dir --yes");
    assert_eq!(rc, 1);
    assert!(out.contains("not a backup directory"), "{out}");
}

// ----------------------------------------------------------------- info ----

#[test]
fn info_provider() {
    let rig = Rig::new("info");
    let (out, rc) = rig.run("info mongodb --json");
    assert_eq!(rc, 0, "{out}");
    let v = parse_json(&out);
    assert_eq!(v["running"], json!("no"));
    assert_eq!(v["binary_version"], json!("7.0.99"));
    assert_eq!(v["config_ok"], json!("yes"));
    if rig.need_node() {
        rig.run("mdb start");
        let (out, _) = rig.run("info mongodb --json");
        let v = parse_json(&out);
        assert_eq!(v["running"], json!("yes"));
        assert_eq!(v["role"], json!("standalone"));
        assert_eq!(v["version"], json!("7.0.5"));
    }
}

// -------------------------------------------------- a real mongod/mongosh ----

fn which(name: &str) -> Option<String> {
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name}"))
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if p.is_empty() {
        None
    } else {
        Some(p)
    }
}

/// Runs the module against a real server and checks that every report parses
/// and has the facts a real server must have. Uses `MDB_TEST_PORT` (a server
/// that is already running, such as the one tests/mongodb-container.sh starts)
/// or starts a throwaway mongod; skipped when neither is possible.
#[test]
fn real_server_smoke() {
    let Some(mongosh) = which("mongosh") else {
        eprintln!("skipped: mongosh is not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("ish-mongodb-real-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("data")).unwrap();
    let mut child = None;
    let port: String = match std::env::var("MDB_TEST_PORT") {
        Ok(p) => p,
        Err(_) => {
            let Some(mongod) = which("mongod") else {
                eprintln!("skipped: mongod is not installed and MDB_TEST_PORT is not set");
                return;
            };
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            child = Some(
                Command::new(mongod)
                    .args([
                        "--dbpath",
                        dir.join("data").to_str().unwrap(),
                        "--port",
                        &port.to_string(),
                        "--bind_ip",
                        "127.0.0.1",
                    ])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            port.to_string()
        }
    };
    let run = |script: &str| -> (String, i32) {
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .arg("-c")
            .arg(format!(
                "module load {}\n{script}",
                env!("CARGO_BIN_EXE_ish-module-mongodb")
            ))
            .env("INTENTSHELL_HOME", dir.join("home"))
            .env("NO_COLOR", "1")
            .env("MDB_PORT", &port)
            .env("MDB_SHELL", &mongosh)
            .env("MDB_TIMEOUT_MS", "15000")
            .env("MDB_SUDO", "0")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            out.status.code().unwrap_or(-1),
        )
    };
    // wait for the server
    let mut up = false;
    for _ in 0..40 {
        if run("mdb status --json").0.contains("\"database\":{") {
            up = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let result = std::panic::catch_unwind(|| {
        assert!(up, "the server never answered");
        for (cmd, needle) in [
            ("mdb perf --json", "\"ops_per_sec\""),
            ("mdb memory --json", "\"resident_mb\""),
            ("mdb connections --json", "\"current\""),
            ("mdb locks --json", "\"queue\""),
            ("mdb ops --json", "\"ops\""),
            ("mdb repl --json", "\"enabled\""),
            ("mdb dbs --json", "\"databases\""),
            ("mdb opts --json", "\"options\""),
            ("mdb roles --json", "\"roles\""),
        ] {
            let (out, rc) = run(cmd);
            assert_eq!(rc, 0, "{cmd}: {out}");
            assert!(out.contains(needle), "{cmd}: {out}");
            let _ = parse_json(&out);
        }
        let (out, _) = run("mdb health");
        assert!(out.contains("MongoDB is "), "{out}");
        let (out, rc) = run("mdb slow nosuchdb");
        assert_eq!(rc, 0, "{out}");
    });
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
    let _ = fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}
