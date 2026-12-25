//! The certfw module (`cert` and `fw`), with fake firewalls and socket lists.
#![cfg(unix)]

#[path = "common/toolbox.rs"]
mod toolbox;
use toolbox::Toolbox;

fn setup(tag: &str) -> Toolbox {
    let t = Toolbox::new("certfw", env!("CARGO_BIN_EXE_ish-module-certfw"), tag);
    let etc = t.path("etc").display().to_string();
    t.env("CERTFW_ETC", &etc)
}

const SS: &str = "cat <<'E'\n\
tcp LISTEN 0 511 0.0.0.0:80 0.0.0.0:* users:((\"nginx\",pid=9,fd=6))\n\
tcp LISTEN 0 511 [::]:80 [::]:* users:((\"nginx\",pid=9,fd=7))\n\
tcp LISTEN 0 100 *:6379 *:* users:((\"redis-server\",pid=5,fd=6))\n\
tcp LISTEN 0 100 127.0.0.1:5432 0.0.0.0:* users:((\"postgres\",pid=4,fd=6))\nE";

fn with_ufw(tag: &str, state: &str) -> Toolbox {
    setup(tag).tool("ss", SS).tool(
        "ufw",
        &format!(
            "echo \"ufw $*\" >> \"$CALLS\"\n[ \"$1\" = status ] && echo 'Status: {state}'\nexit 0"
        ),
    )
}

/// A self-signed certificate; None when there is no openssl to make it.
fn certificate(t: &Toolbox, name: &str, days: &str) -> Option<()> {
    let dir = t.path("etc/nginx/ssl");
    std::fs::create_dir_all(&dir).unwrap();
    std::process::Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes"])
        .args(["-days", days, "-subj", &format!("/CN={name}.example")])
        .arg("-keyout")
        .arg(dir.join(format!("{name}.key")))
        .arg("-out")
        .arg(dir.join(format!("{name}.crt")))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| ())
}

#[test]
fn certificates_that_expire_soon() {
    let t = setup("certs");
    if certificate(&t, "soon", "5").is_none() || certificate(&t, "later", "400").is_none() {
        eprintln!("skipped: no openssl");
        return;
    }
    let (out, code) = t.run("cert list");
    assert_eq!(code, 0, "{out}");
    let (soon, later) = (out.find("soon.example"), out.find("later.example"));
    assert!(soon.is_some() && soon < later, "{out}");
    let (out, code) = t.run("cert check");
    assert!(
        code == 1 && out.contains("days left") && !out.contains("later"),
        "{out}"
    );
    let (out, code) = t.run("cert check --warn 2");
    assert!(code == 0 && out.contains("2 certificates checked"), "{out}");
    let dir = t.path("etc/nginx/ssl").display().to_string();
    let (out, code) = t.run(&format!("cert match {dir}/soon.crt {dir}/soon.key"));
    assert!(code == 0 && out.starts_with("yes"), "{out}");
    let (out, code) = t.run(&format!("cert match {dir}/soon.crt {dir}/later.key"));
    assert!(code == 1 && out.starts_with("no"), "{out}");
}

#[test]
fn a_named_file_must_hold_a_certificate() {
    let t = setup("named");
    let f = t.file("work/x.pem", "hello").display().to_string();
    let (out, code) = t.run(&format!("cert check {f}"));
    assert!(code == 1 && out.contains("no PEM certificate"), "{out}");
}

#[test]
fn ports_say_who_can_reach_them() {
    let t = with_ufw("ports", "active");
    let (out, code) = t.run("fw ports");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("80/tcp") && out.contains("nginx") && out.contains("0.0.0.0, ::"),
        "{out}"
    );
    assert!(!out.contains("postgres") && out.contains("plus 1"), "{out}");
    let (out, _) = t.run("fw ports --all");
    assert!(out.contains("this machine"), "{out}");
}

#[test]
fn check_reports_exposed_databases_and_a_firewall_that_is_off() {
    let t = with_ufw("off", "inactive");
    let (out, code) = t.run("fw check");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("ufw is off"), "{out}");
    assert!(out.contains("Redis listens on every"), "{out}");
    assert!(!out.contains("PostgreSQL"), "{out}");
    let t = with_ufw("on", "active");
    let (out, _) = t.run("fw check");
    assert!(!out.contains("is off"), "{out}");
}

#[test]
fn opening_and_closing_a_port() {
    let t = with_ufw("open", "active");
    let (out, code) = t.run("fw open 443");
    assert!(code == 1 && out.contains("sudo ufw allow 443/tcp"), "{out}");
    assert!(!t.calls().contains("allow"), "{}", t.calls());
    let (out, code) = t.run("fw open 5432 --from 10.0.0.0/8 -y\nfw close 443 -y");
    assert_eq!(code, 0, "{out}");
    let calls = t.calls();
    assert!(
        calls.contains("ufw allow from 10.0.0.0/8 to any port 5432 proto tcp")
            && calls.contains("ufw delete allow 443/tcp"),
        "{calls}"
    );
    let (_, code) = t.run("fw open 443 --from 'any; true' -y");
    assert_eq!(code, 1);
}

#[test]
fn the_port_of_your_own_ssh_connection_stays_open() {
    let t = with_ufw("ssh", "active").env("SSH_CONNECTION", "10.0.0.9 50000 10.0.0.1 2222");
    let (out, code) = t.run("fw close 2222 -y");
    assert!(code == 1 && out.contains("lock you out"), "{out}");
    assert!(!t.calls().contains("delete"), "{}", t.calls());
    let (_, code) = t.run("fw close 2222 -y --force");
    assert_eq!(code, 0);
}
