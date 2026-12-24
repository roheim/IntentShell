//! The native `services` module (modules/services): built with cargo, installed
//! as a native module and driven through the shell against stub
//! systemctl/journalctl/launchctl scripts, so no real init system is needed.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn module_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("modules/services");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let st = Command::new(cargo)
            .args(["build", "--quiet", "--manifest-path"])
            .arg(dir.join("Cargo.toml"))
            .env_remove("CARGO_TARGET_DIR")
            .status()
            .unwrap();
        assert!(st.success(), "building modules/services failed");
        dir.join("target/debug/module")
    })
}

fn stub(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn setup(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ish-svc-{}-{tag}", std::process::id()));
    let m = d.join("modules/services");
    std::fs::create_dir_all(&m).unwrap();
    // A link, not a copy: running a just-copied binary can fail with "Text file busy".
    std::os::unix::fs::symlink(module_bin(), m.join("module.bin")).unwrap();
    let calls = d.join("calls");
    stub(
        &d,
        "systemctl",
        &format!(
            "echo \"systemctl $*\" >> {c}\ncase \"$*\" in\n*list-units*) printf 'ssh.service loaded active running OpenBSD Secure Shell\\nfoo.service loaded failed failed Foo daemon\\nbar.service loaded failed failed Bar\\n';;\nesac",
            c = calls.display()
        ),
    );
    stub(
        &d,
        "journalctl",
        &format!(
            "echo \"journalctl $*\" >> {c}\necho logline",
            c = calls.display()
        ),
    );
    stub(
        &d,
        "launchctl",
        &format!(
            "echo \"launchctl $*\" >> {c}\ncase \"$1\" in\nlist) printf 'PID\\tStatus\\tLabel\\n42\\t0\\tcom.example.web\\n-\\t78\\tcom.example.broken\\n';;\nesac",
            c = calls.display()
        ),
    );
    stub(&d, "id", "echo 501");
    stub(
        &d,
        "log",
        &format!(
            "echo \"log $*\" >> {c}\necho l1\necho l2\necho l3",
            c = calls.display()
        ),
    );
    d
}

fn ish(d: &Path, backend: &str, script: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("-c")
        .arg(script)
        .env("INTENTSHELL_HOME", d)
        .env("NO_COLOR", "1")
        .env("SVC_BACKEND", backend)
        .env("SVC_SYSTEMCTL", d.join("systemctl"))
        .env("SVC_JOURNALCTL", d.join("journalctl"))
        .env("SVC_LAUNCHCTL", d.join("launchctl"))
        .env("SVC_ID", d.join("id"))
        .env("SVC_LOG", d.join("log"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn calls(d: &Path) -> String {
    std::fs::read_to_string(d.join("calls")).unwrap_or_default()
}

#[test]
fn systemd_failed_list_json_and_pipeline() {
    let d = setup("sd1");
    let out = ish(
        &d,
        "systemd",
        "module load services\nsvc failed\nsvc failed --json | cat\nsvc --running",
    );
    let _ = std::fs::remove_dir_all(&d);
    assert!(
        out.contains("foo.service") && out.contains("bar.service"),
        "{out}"
    );
    assert!(out.contains("\"name\":\"foo.service\""), "{out}");
    assert!(out.contains("ssh.service"), "{out}");
}

#[test]
fn systemd_logs_and_restart() {
    let d = setup("sd2");
    let out = ish(&d, "systemd", "module load services\nsvc logs nginx -n 5 --since today\nsvc restart nginx\nsvc restart --failed\nsvc stop --user x");
    let c = calls(&d);
    let _ = std::fs::remove_dir_all(&d);
    assert!(out.contains("logline"), "{out}");
    assert!(
        c.contains("journalctl --no-pager -u nginx.service -n 5 --since today"),
        "{c}"
    );
    assert!(c.contains("systemctl restart nginx.service"), "{c}");
    assert!(
        c.contains("systemctl restart foo.service") && c.contains("systemctl restart bar.service"),
        "{c}"
    );
    assert!(c.contains("systemctl --user stop x.service"), "{c}");
}

#[test]
fn launchd_failed_restart_and_logs() {
    let d = setup("ld");
    let out = ish(&d, "launchd", "module load services\nsvc failed\nsvc restart broken\nsvc logs web -n 2\nsvc stop --system web");
    let c = calls(&d);
    let _ = std::fs::remove_dir_all(&d);
    assert!(
        out.contains("com.example.broken") && !out.contains("no failed"),
        "{out}"
    );
    assert!(
        c.contains("launchctl kickstart -k gui/501/com.example.broken"),
        "{c}"
    );
    assert!(c.contains("--predicate process == \"web\""), "{c}");
    assert!(
        out.contains("l2") && out.contains("l3") && !out.contains("l1"),
        "{out}"
    );
    assert!(
        c.contains("launchctl kill SIGTERM system/com.example.web"),
        "{c}"
    );
}

#[test]
fn check_flag_and_bad_usage() {
    let d = setup("chk");
    let out = ish(&d, "systemd", "module load services\nsvc failed --check\necho status=$?\nsvc bogus-option --nope\nsvc restart");
    let _ = std::fs::remove_dir_all(&d);
    assert!(out.contains("status=1"), "{out}");
    assert!(out.contains("unknown option --nope"), "{out}");
    assert!(out.contains("restart needs a service name"), "{out}");
}
