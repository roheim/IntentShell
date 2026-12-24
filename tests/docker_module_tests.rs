//! The native docker/podman module (`dk`), tested against a fake engine script
//! so nothing depends on Docker being installed.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

const FAKE: &str = r#"#!/bin/sh
echo "$@" >> "$FAKE_LOG"
S=$(printf '\037')
case "$1" in
  --version) echo "Fake 1.0" ;;
  ps)
    case "$*" in
      *"-q"*) printf 'aaa\nbbb\n' ;;
      *exited*) printf "c1${S}old${S}alpine${S}exited${S}Exited (0) 2 days ago\n" ;;
      *"-a"*) printf "a1${S}web${S}nginx${S}running${S}Up 3 hours${S}80/tcp\nc1${S}old${S}alpine${S}exited${S}Exited (0) 2 days ago${S}\n" ;;
      *) printf "a1${S}web${S}nginx${S}running${S}Up 3 hours${S}80/tcp\n" ;;
    esac ;;
  images)
    case "$*" in
      *dangling*) printf "d1${S}<none>${S}<none>${S}12MB\n" ;;
      *) printf "i1${S}nginx${S}latest${S}50MB${S}2 weeks ago\nd1${S}<none>${S}<none>${S}12MB${S}1 day ago\n" ;;
    esac ;;
  volume)
    case "$2" in ls) printf 'v1\n' ;; rm) echo "$3" ;; esac ;;
  stats) printf "web${S}0.5%%${S}10MiB / 1GiB${S}1kB / 2kB${S}0B / 0B\n" ;;
  logs) printf 'starting\nERROR: db down\nok\n'; echo 'warn: Fail to reach cache' >&2 ;;
  rm|rmi) echo "$2" ;;
  exec|stop|start|restart) echo "$@" ;;
  system) echo "TYPE TOTAL" ;;
esac
"#;

struct Env {
    home: PathBuf,
    engine: PathBuf,
    log: PathBuf,
}

fn setup(tag: &str) -> Env {
    let d = std::env::temp_dir().join(format!("ish-docker-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = d.join("modules/docker");
    std::fs::create_dir_all(&m).unwrap();
    // A link, not a copy: running a just-copied binary can fail with "Text file busy".
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_ish-module-docker"),
        m.join("module.bin"),
    )
    .unwrap();
    let engine = d.join("fake-engine");
    std::fs::write(&engine, FAKE).unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    Env {
        log: d.join("calls.log"),
        home: d,
        engine,
    }
}

fn dk(env: &Env, script: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("-c")
        .arg(format!("module load docker\n{script}"))
        .env("INTENTSHELL_HOME", &env.home)
        .env("DK_ENGINE", &env.engine)
        .env("FAKE_LOG", &env.log)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn calls(env: &Env) -> String {
    std::fs::read_to_string(&env.log).unwrap_or_default()
}

#[test]
fn loads_and_lists_containers() {
    let e = setup("ps");
    let out = dk(&e, "module info docker\ndk ps\ndk ps -a old\ndk ps --json");
    assert!(out.contains("commands:  dk"), "{out}");
    assert!(
        out.contains("web") && out.contains("nginx") && out.contains("Up 3 hours"),
        "{out}"
    );
    assert!(out.contains("Exited (0)"), "{out}");
    assert!(out.contains("\"name\": \"web\""), "{out}");
    let _ = std::fs::remove_dir_all(&e.home);
}

#[test]
fn images_mark_dangling_and_stats() {
    let e = setup("img");
    let out = dk(&e, "dk images\ndk stats");
    assert!(out.contains("dangling"), "{out}");
    assert!(out.contains("10MiB / 1GiB"), "{out}");
    let _ = std::fs::remove_dir_all(&e.home);
}

#[test]
fn logs_filter_merges_streams() {
    let e = setup("logs");
    let out = dk(&e, "dk logs web --errors -n 20");
    assert!(
        out.contains("ERROR: db down") && out.contains("Fail to reach cache"),
        "{out}"
    );
    assert!(!out.contains("starting"), "{out}");
    assert!(calls(&e).contains("logs --tail 20 web"), "{}", calls(&e));
    let out = dk(&e, "dk logs web --grep OK");
    assert!(out.lines().any(|l| l == "ok"), "{out}");
    let out = dk(&e, "dk logs web");
    assert!(out.contains("starting"), "{out}");
    let _ = std::fs::remove_dir_all(&e.home);
}

#[test]
fn clean_is_a_dry_run_without_yes() {
    let e = setup("clean");
    let out = dk(&e, "dk clean --volumes");
    assert!(
        out.contains("stopped containers (1)") && out.contains("old"),
        "{out}"
    );
    assert!(
        out.contains("dangling images (1)") && out.contains("unused volumes (1)"),
        "{out}"
    );
    assert!(out.contains("nothing was removed"), "{out}");
    let c = calls(&e);
    assert!(
        !c.lines()
            .any(|l| l.starts_with("rm ") || l.starts_with("rmi ") || l.starts_with("volume rm")),
        "{c}"
    );
    let _ = std::fs::remove_dir_all(&e.home);
}

#[test]
fn clean_yes_removes() {
    let e = setup("cleany");
    let out = dk(&e, "dk clean --yes");
    assert!(
        out.contains("removed 1 of 1 containers") && out.contains("removed 1 of 1 images"),
        "{out}"
    );
    let c = calls(&e);
    assert!(c.contains("rm c1") && c.contains("rmi d1"), "{c}");
    assert!(!c.contains("volume rm"), "volumes need --volumes: {c}");
    let _ = std::fs::remove_dir_all(&e.home);
}

#[test]
fn lifecycle_and_shell_pass_through() {
    let e = setup("life");
    let out = dk(&e, "dk stop --all\ndk sh web ls -l\ndk rm\ndk bogus");
    let c = calls(&e);
    assert!(c.contains("stop aaa bbb"), "{c}");
    // no TTY in a test run, so none is asked for
    assert!(c.contains("exec -i web ls -l"), "{c}");
    assert!(out.contains("usage: dk rm"), "{out}");
    assert!(out.contains("unknown command 'bogus'"), "{out}");
    let _ = std::fs::remove_dir_all(&e.home);
}

#[test]
fn missing_engine_is_reported() {
    let e = setup("none");
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("-c")
        .arg("module load docker\ndk ps")
        .env("INTENTSHELL_HOME", &e.home)
        .env("DK_ENGINE", "no-such-engine-xyz")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        text.contains("DK_ENGINE=no-such-engine-xyz was not found"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&e.home);
}

#[test]
fn clean_fires_event_and_info_provider_works() {
    let e = setup("events");
    let out = dk(
        &e,
        "fn done(a, b, c)\n  echo \"cleaned $a $b $c\"\nend\nhook add dk:cleaned done\ndk clean --yes\ninfo docker",
    );
    assert!(out.contains("cleaned 1 1 0"), "{out}");
    assert!(out.contains("running") && out.contains("images"), "{out}");
    let _ = std::fs::remove_dir_all(&e.home);
}
