//! The Redis native module (modules/redis), built with rustc and run against an
//! in-process fake Redis server, so no real Redis is needed.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;

fn build() -> PathBuf {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(build_once).clone()
}

fn build_once() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("ish-redis-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("module.bin");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let st = Command::new(rustc)
        .args(["--edition", "2021", "-o"])
        .arg(&bin)
        .arg(root.join("modules/redis/src/main.rs"))
        .status()
        .unwrap();
    assert!(st.success());
    bin
}

fn read_cmd<R: BufRead>(r: &mut R) -> Option<Vec<String>> {
    let mut l = String::new();
    if r.read_line(&mut l).ok()? == 0 {
        return None;
    }
    let n: usize = l.trim()[1..].parse().ok()?;
    let mut out = vec![];
    for _ in 0..n {
        l.clear();
        r.read_line(&mut l).ok()?;
        let len: usize = l.trim()[1..].parse().ok()?;
        let mut b = vec![0u8; len + 2];
        r.read_exact(&mut b).ok()?;
        out.push(String::from_utf8_lossy(&b[..len]).into_owned());
    }
    Some(out)
}

fn bulk(s: &str) -> String {
    format!("${}\r\n{s}\r\n", s.len())
}

fn reply(cmd: &[String], log: &std::sync::Mutex<Vec<String>>) -> String {
    log.lock().unwrap().push(cmd.join(" "));
    let up: Vec<String> = cmd.iter().map(|s| s.to_uppercase()).collect();
    match (up[0].as_str(), up.get(1).map(|s| s.as_str())) {
        ("PING", _) => "+PONG\r\n".into(),
        ("AUTH", _) => "+OK\r\n".into(),
        ("DBSIZE", _) => ":42\r\n".into(),
        ("INFO", Some("MEMORY")) => bulk("# Memory\r\nused_memory:1048576\r\nused_memory_human:1.00M\r\nused_memory_rss_human:2.00M\r\nused_memory_peak_human:3.00M\r\nmem_fragmentation_ratio:1.50\r\nmem_allocator:jemalloc\r\nmaxmemory:2097152\r\nmaxmemory_policy:allkeys-lru\r\n"),
        ("INFO", Some("SERVER")) => bulk("# Server\r\nredis_version:7.2.4\r\nredis_mode:standalone\r\ntcp_port:6379\r\nuptime_in_seconds:99\r\n"),
        ("INFO", Some("CLIENTS")) => bulk("# Clients\r\nconnected_clients:3\r\nblocked_clients:0\r\n"),
        ("INFO", Some("REPLICATION")) => bulk("# Replication\r\nrole:master\r\n"),
        ("INFO", Some("STATS")) => bulk("# Stats\r\ninstantaneous_ops_per_sec:5\r\nkeyspace_hits:10\r\nkeyspace_misses:2\r\n"),
        ("MEMORY", Some("USAGE")) => ":72\r\n".into(),
        ("TYPE", _) => "+string\r\n".into(),
        ("TTL", _) => ":-1\r\n".into(),
        ("CLIENT", Some("LIST")) => bulk("id=7 addr=127.0.0.1:50000 name= age=100 idle=90 db=0 cmd=get\nid=8 addr=127.0.0.1:50001 name=app age=5 idle=0 db=1 cmd=client|list\n"),
        ("CLIENT", Some("ID")) => ":8\r\n".into(),
        ("CLIENT", Some("KILL")) => ":1\r\n".into(),
        ("CONFIG", Some("GET")) => format!("*2\r\n{}{}", bulk(&cmd[2]), bulk("10000")),
        ("CONFIG", Some("SET")) => "+OK\r\n".into(),
        ("SLOWLOG", Some("LEN")) => ":2\r\n".into(),
        ("SLOWLOG", Some("RESET")) => "+OK\r\n".into(),
        ("SLOWLOG", Some("GET")) => "*1\r\n*6\r\n:14\r\n:1700000000\r\n:12345\r\n*3\r\n$4\r\nKEYS\r\n$1\r\n*\r\n$2\r\nxx\r\n$14\r\n127.0.0.1:5000\r\n$0\r\n\r\n".into(),
        _ => "-ERR unknown command\r\n".into(),
    }
}

fn fake() -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let log2 = log.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let log = log2.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut w = s;
                while let Some(c) = read_cmd(&mut r) {
                    if w.write_all(reply(&c, &log).as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, log)
}

fn run(bin: &PathBuf, port: u16, args: &[&str]) -> (String, bool) {
    let o = Command::new(bin)
        .arg("redis")
        .args(args)
        .env("REDIS_PORT", port.to_string())
        .env_remove("REDIS_URL")
        .env_remove("REDIS_HOST")
        .output()
        .unwrap();
    (
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
        o.status.success(),
    )
}

#[test]
fn redis_module_commands_against_fake_server() {
    let bin = build();
    let (port, log) = fake();

    let m = Command::new(&bin).arg("--ish-manifest").output().unwrap();
    assert!(String::from_utf8_lossy(&m.stdout).contains("command: redis"));

    let (o, ok) = run(&bin, port, &["status"]);
    assert!(ok, "{o}");
    assert!(
        o.contains("7.2.4") && o.contains("master") && o.contains("42"),
        "{o}"
    );

    let (o, _) = run(&bin, port, &["memory"]);
    assert!(o.contains("allkeys-lru") && o.contains("50.0"), "{o}");

    let (o, _) = run(&bin, port, &["memory", "key", "foo"]);
    assert!(o.contains("foo") && o.contains("72"), "{o}");

    let (o, _) = run(&bin, port, &["--json", "clients"]);
    assert!(
        o.contains("\"addr\":\"127.0.0.1:50000\"") && o.contains("\"idle\":90"),
        "{o}"
    );

    let (o, _) = run(&bin, port, &["clients", "count"]);
    assert!(
        o.contains("connected") && o.contains("idle_over_60s  1"),
        "{o}"
    );

    let (o, ok) = run(&bin, port, &["clients", "kill-idle", "60"]);
    assert!(ok && o.contains("killed 1"), "{o}");
    assert!(log
        .lock()
        .unwrap()
        .contains(&"CLIENT KILL ID 7".to_string()));
    assert!(
        !log.lock()
            .unwrap()
            .contains(&"CLIENT KILL ID 8".to_string()),
        "must not kill itself"
    );

    let (o, _) = run(&bin, port, &["slow", "5"]);
    assert!(
        o.contains("2023-11-14 22:13:20") && o.contains("12.345") && o.contains("KEYS * xx"),
        "{o}"
    );

    let (o, _) = run(&bin, port, &["slow", "threshold", "500"]);
    assert!(o.contains("500 microseconds"), "{o}");
    assert!(log
        .lock()
        .unwrap()
        .contains(&"CONFIG SET slowlog-log-slower-than 500".to_string()));

    let (o, ok) = run(&bin, port, &["bogus"]);
    assert!(!ok && o.contains("unknown command"), "{o}");

    let (o, ok) = run(&bin, port, &["-a", "pw", "ping"]);
    assert!(ok && o.contains("PONG"), "{o}");
    assert!(log.lock().unwrap().contains(&"AUTH pw".to_string()));
}

#[test]
fn redis_service_uses_custom_manager_and_reports_status() {
    let bin = build();
    let (port, _) = fake();
    let (o, ok) = run(&bin, port, &["service", "status"]);
    assert!(ok && o.contains("running") && o.contains("yes"), "{o}");

    // A closed port reads as stopped.
    let dead = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let o = Command::new(&bin)
        .args(["redis", "service", "stop"])
        .env("REDIS_PORT", dead.to_string())
        .env("REDIS_SERVICE_CMD", "true")
        .output()
        .unwrap();
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success() && t.contains("custom (true)") && t.contains("no"),
        "{t}"
    );
}

#[test]
fn redis_module_loads_in_the_shell() {
    let bin = build();
    let home = std::env::temp_dir().join(format!("ish-redis-home-{}", std::process::id()));
    let m = home.join("modules/redis");
    std::fs::create_dir_all(&m).unwrap();
    // A link, not a copy: running a just-copied binary can fail with "Text file busy".
    std::os::unix::fs::symlink(&bin, m.join("module.bin")).unwrap();
    let (port, _) = fake();
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("-c")
        .arg("module load redis\nredis ping | cat")
        .env("INTENTSHELL_HOME", &home)
        .env("REDIS_PORT", port.to_string())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("PONG"),
        "{:?}",
        out
    );
}
