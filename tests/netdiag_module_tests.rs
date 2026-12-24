//! Tests for the bundled native `netdiag` module (`modules/netdiag`, a Rust
//! crate built here into a temp dir). TLS tests need the `openssl` CLI to
//! make a certificate and serve it, and are skipped when it is missing.
#![cfg(unix)]

use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

/// Build the module once; returns the path of the binary.
fn module_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let root = env!("CARGO_MANIFEST_DIR");
        let target =
            std::env::temp_dir().join(format!("ish-netdiag-target-{}", std::process::id()));
        let st = Command::new(env!("CARGO"))
            .args(["build", "--quiet", "--manifest-path"])
            .arg(format!("{root}/modules/netdiag/Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .status()
            .unwrap();
        assert!(st.success(), "building modules/netdiag failed");
        target.join("debug/netdiag")
    })
}

fn netdiag(args: &[&str]) -> (String, i32) {
    let out = Command::new(module_bin()).args(args).output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
        out.status.code().unwrap_or(-1),
    )
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn have_openssl() -> bool {
    Command::new("openssl")
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// A throwaway self-signed cert and an `openssl s_server` on `port`.
struct Server {
    child: Child,
    dir: PathBuf,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn tls_server(tag: &str, tls_flag: &str, days: u32) -> (Server, u16) {
    let dir = std::env::temp_dir().join(format!("ish-netdiag-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (k, c) = (dir.join("k.pem"), dir.join("c.pem"));
    let st = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=localhost",
        ])
        .args([
            "-addext",
            "subjectAltName=DNS:localhost,DNS:*.wild.test",
            "-days",
            &days.to_string(),
        ])
        .arg("-keyout")
        .arg(&k)
        .arg("-out")
        .arg(&c)
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    let port = free_port();
    let child = Command::new("openssl")
        .args([
            "s_server",
            "-quiet",
            "-accept",
            &port.to_string(),
            tls_flag,
            "-cert",
        ])
        .arg(&c)
        .arg("-key")
        .arg(&k)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    (Server { child, dir }, port)
}

#[test]
fn manifest_lists_the_command() {
    let (out, rc) = netdiag(&["--ish-manifest"]);
    assert_eq!(rc, 0);
    assert!(
        out.contains("command: netdiag")
            && out.contains("description:")
            && out.contains("version:"),
        "{out}"
    );
}

#[test]
fn port_reports_open_and_closed() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let open = l.local_addr().unwrap().port().to_string();
    let (out, rc) = netdiag(&["port", "127.0.0.1", &open]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("open"), "{out}");
    let closed = free_port().to_string();
    let (out, rc) = netdiag(&["port", "127.0.0.1", &format!("{open},{closed}")]);
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("closed"), "{out}");
    let (_, rc) = netdiag(&["port", "127.0.0.1", "nope"]);
    assert_eq!(rc, 2);
}

#[test]
fn dns_resolves_and_checks_expectation() {
    let (out, rc) = netdiag(&["dns", "127.0.0.1", "--expect", "127.0.0.1"]);
    assert_eq!(rc, 0, "{out}");
    let (out, rc) = netdiag(&["dns", "127.0.0.1", "--expect", "10.9.9.9"]);
    assert_eq!(rc, 1, "{out}");
    let (out, rc) = netdiag(&["dns", "no-such-host.invalid"]);
    assert_eq!(rc, 1, "{out}");
}

#[test]
fn tls_reads_certificate_directly_and_via_fallback() {
    if !have_openssl() {
        return;
    }
    for (tag, flag) in [("t12", "-tls1_2"), ("t13", "-tls1_3")] {
        let (_srv, port) = tls_server(tag, flag, 90);
        let target = format!("localhost:{port}");
        let (out, rc) = netdiag(&["tls", &target]);
        assert_eq!(rc, 0, "{tag}: {out}");
        assert!(out.contains("subject  localhost"), "{tag}: {out}");
        assert!(
            out.contains("expires in 89") || out.contains("expires in 90"),
            "{tag}: {out}"
        );
        assert!(
            out.contains("*.wild.test") && out.contains("matches"),
            "{tag}: {out}"
        );
        // warn threshold above the remaining lifetime
        let (out, rc) = netdiag(&["tls", &target, "--warn", "365"]);
        assert_eq!(rc, 1, "{tag}: {out}");
        assert!(out.contains("WARN"), "{tag}: {out}");
        // the IP is not in the certificate
        let (out, rc) = netdiag(&["tls", &format!("127.0.0.1:{port}")]);
        assert_eq!(rc, 1, "{tag}: {out}");
        assert!(out.contains("not covered"), "{tag}: {out}");
    }
}

#[test]
fn tls_failure_on_a_plain_port() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = l.accept() {
            let _ = s.write_all(b"hello, not tls\r\n");
        }
    });
    let (out, rc) = netdiag(&["tls", &format!("localhost:{port}")]);
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains("FAIL"), "{out}");
}

#[test]
fn works_as_an_ish_module() {
    let home = std::env::temp_dir().join(format!("ish-netdiag-home-{}", std::process::id()));
    let m = home.join("modules/netdiag");
    std::fs::create_dir_all(&m).unwrap();
    // A link, not a copy: running a just-copied binary can fail with "Text file busy".
    std::os::unix::fs::symlink(module_bin(), m.join("module.bin")).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("-c")
        .arg(format!(
            "module load netdiag\nnetdiag port 127.0.0.1 {port} | cat\nmodule info netdiag"
        ))
        .env("INTENTSHELL_HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains(&format!("127.0.0.1:{port}")) && text.contains("open"),
        "{text}"
    );
    assert!(text.contains("commands:  netdiag"), "{text}");
}
