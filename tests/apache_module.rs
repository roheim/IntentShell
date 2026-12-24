//! Tests for `modules/apache/module.ish`, run through the real `ish` binary with a
//! stubbed `apachectl`, `certbot` and `curl` (a Debian-style layout in a temp dir).
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Fixture {
    root: PathBuf,
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!("ish-apache-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in [
            "bin",
            "etc/sites-available",
            "etc/sites-enabled",
            "log",
            "www",
            "le",
            "home",
        ] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let r = root.display();
        script(
            &root.join("bin/apachectl"),
            &format!(
                r#"echo "$@" >> {r}/ctl.log
case "$1" in
 configtest) if [ -e {r}/fail ] || grep -rq BADDIRECTIVE {r}/etc 2>/dev/null; then echo "AH00526: Invalid command 'BADDIRECTIVE'" >&2; exit 1; fi; echo "Syntax OK" >&2;;
 -v) echo "Server version: Apache/2.4.58 (Test)";;
 -V) echo "Server MPM:     event";;
 -M) cat {r}/modules.txt;;
 -k) if [ "$2" = start ]; then sleep 120 >/dev/null 2>&1 & echo $! > {r}/pid; fi
     if [ "$2" = stop ]; then kill $(cat {r}/pid) 2>/dev/null; rm -f {r}/pid; fi;;
esac"#
            ),
        );
        fs::write(
            root.join("modules.txt"),
            " proxy_module (shared)\n proxy_http_module (shared)\n proxy_balancer_module (shared)\n lbmethod_byrequests_module (shared)\n lbmethod_bybusyness_module (shared)\n lbmethod_bytraffic_module (shared)\n headers_module (shared)\n evasive20_module (shared)\n",
        )
        .unwrap();
        script(
            &root.join("bin/a2enmod"),
            &format!(r#"echo "a2enmod $@" >> {r}/a2enmod.log; [ ! -e {r}/a2enmod.fail ]"#),
        );
        script(
            &root.join("bin/sudo"),
            &format!(r#"echo "sudo $@" >> {r}/sudo.log; exec "$@""#),
        );
        script(
            &root.join("bin/certbot"),
            &format!(r#"echo "certbot $@" >> {r}/certbot.log"#),
        );
        script(
            &root.join("bin/curl"),
            r#"case "$*" in *server-status*) printf 'BusyWorkers: 2\nIdleWorkers: 8\n';; *) printf '200 0.012';; esac"#,
        );
        script(&root.join("bin/df"), "printf 'Filesystem 1024-blocks Used Available Capacity Mounted\\n/dev/x 100 10 90 10%% /\\n'");
        script(
            &root.join("bin/editor"),
            &format!(r#"cat {r}/editor.payload >> "$1""#),
        );
        fs::write(root.join("editor.payload"), "# touched\n").unwrap();
        Fixture { root }
    }

    fn path(&self, p: &str) -> PathBuf {
        self.root.join(p)
    }

    fn ctl_log(&self) -> String {
        fs::read_to_string(self.path("ctl.log")).unwrap_or_default()
    }

    /// Run ish script lines with the module loaded; returns (stdout+stderr, status).
    fn run(&self, lines: &str) -> (String, i32) {
        self.run_with(lines, &[])
    }

    fn run_with(&self, lines: &str, extra: &[(&str, &str)]) -> (String, i32) {
        let r = self.root.display().to_string();
        let module = env!("CARGO_BIN_EXE_ish-module-apache");
        let script = format!("module load {module} >/dev/null\n{lines}\n");
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .arg("--norc")
            .arg("-c")
            .arg(&script)
            .env("INTENTSHELL_HOME", format!("{r}/home"))
            .env("APACHE_STYLE", "debian")
            .env("APACHE_ETC", format!("{r}/etc"))
            .env("APACHE_LOGDIR", format!("{r}/log"))
            .env("APACHE_WWW", format!("{r}/www"))
            .env("APACHE_CTL", format!("{r}/bin/apachectl"))
            .env("APACHE_MANAGER", "ctl")
            .env("APACHE_PIDFILE", format!("{r}/pid"))
            .env("APACHE_LE_DIR", format!("{r}/le"))
            .env("APACHE_CERTBOT", format!("{r}/bin/certbot"))
            .env("APACHE_CURL", format!("{r}/bin/curl"))
            .env("EDITOR", format!("{r}/bin/editor"))
            .env("APACHE_SUDO", "0")
            .env("APACHE_DF", format!("{r}/bin/df"))
            .env("APACHE_A2ENMOD", format!("{r}/bin/a2enmod"))
            .env("APACHE_PORT", "59991")
            .env("APACHE_PORT_TLS", "59992")
            .envs(extra.iter().copied())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (text, out.status.code().unwrap_or(-1))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn lifecycle_tests_config_before_every_change() {
    let f = Fixture::new("life");
    let (out, _) = f
        .run("apache status\napache start\napache status\napache reload\napache stop\napache stop");
    assert!(out.contains("apache:   stopped"), "{out}");
    assert!(out.contains("apache: start ok"), "{out}");
    assert!(out.contains("apache:   running"), "{out}");
    assert!(out.contains("apache: stop ok"), "{out}");
    assert!(out.contains("apache: not running"), "{out}");
    let log = f.ctl_log();
    assert!(
        log.contains("-k start") && log.contains("-k graceful") && log.contains("-k stop"),
        "{log}"
    );
    // configtest ran before the start and the reload
    let first_start = log.find("-k start").unwrap();
    assert!(log[..first_start].contains("configtest"), "{log}");
}

#[test]
fn a_bad_config_blocks_restart() {
    let f = Fixture::new("badcfg");
    fs::write(
        f.path("etc/sites-available/x.conf"),
        "<VirtualHost *:80>\nBADDIRECTIVE\n</VirtualHost>\n",
    )
    .unwrap();
    let (out, st) = f.run("apache restart");
    assert_ne!(st, 0, "{out}");
    assert!(out.contains("configuration test failed"), "{out}");
    assert!(!f.ctl_log().contains("-k restart"), "{}", f.ctl_log());
}

#[test]
fn add_creates_enables_and_reloads_each_template() {
    let f = Fixture::new("add");
    let (out, st) = f.run(
        "apache start\n\
         apache add example.com --www\n\
         apache add app.example.com --template proxy --to http://127.0.0.1:8080\n\
         apache add old.example.com --template redirect --to https://example.org\n\
         apache sites",
    );
    assert_eq!(st, 0, "{out}");
    let conf = fs::read_to_string(f.path("etc/sites-available/example.com.conf")).unwrap();
    assert!(
        conf.contains("ServerName example.com") && conf.contains("ServerAlias www.example.com"),
        "{conf}"
    );
    assert!(conf.contains("DocumentRoot"), "{conf}");
    assert!(f.path("etc/sites-enabled/example.com.conf").exists());
    assert!(f.path("www/example.com/public/index.html").exists());
    let p = fs::read_to_string(f.path("etc/sites-available/app.example.com.conf")).unwrap();
    assert!(p.contains("ProxyPass / http://127.0.0.1:8080/"), "{p}");
    let r = fs::read_to_string(f.path("etc/sites-available/old.example.com.conf")).unwrap();
    assert!(
        r.contains("Redirect permanent / https://example.org/"),
        "{r}"
    );
    assert!(
        out.contains("proxy") && out.contains("redirect") && out.contains("static"),
        "{out}"
    );
    assert!(
        f.ctl_log().matches("-k graceful").count() >= 3,
        "{}",
        f.ctl_log()
    );
}

#[test]
fn add_dry_run_writes_nothing_and_bad_input_is_refused() {
    let f = Fixture::new("dry");
    let (out, _) = f.run("apache add example.com --dry-run");
    assert!(
        out.contains("would write") && out.contains("ServerName example.com"),
        "{out}"
    );
    assert!(!f.path("etc/sites-available/example.com.conf").exists());
    let (out, st) = f.run("apache add ../evil");
    assert_ne!(st, 0);
    assert!(out.contains("usage: apache add"), "{out}");
    let (out, st) = f.run("apache add r.com --template redirect");
    assert_ne!(st, 0);
    assert!(out.contains("needs --to"), "{out}");
    let (out, _) = f.run("apache add a.com\napache add a.com");
    assert!(out.contains("already exists"), "{out}");
}

#[test]
fn edit_rolls_back_when_the_config_test_fails() {
    let f = Fixture::new("edit");
    f.run("apache add example.com");
    let before = fs::read_to_string(f.path("etc/sites-available/example.com.conf")).unwrap();
    fs::write(f.path("editor.payload"), "BADDIRECTIVE x\n").unwrap();
    let (out, st) = f.run("apache edit example.com");
    assert_ne!(st, 0, "{out}");
    assert!(out.contains("restored the previous version"), "{out}");
    assert_eq!(
        fs::read_to_string(f.path("etc/sites-available/example.com.conf")).unwrap(),
        before
    );
    let backups: Vec<String> = fs::read_dir(f.path("home/apache/backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        backups.iter().any(|n| n.ends_with(".failed.conf")),
        "{backups:?}"
    );
    // a good edit is kept
    fs::write(f.path("editor.payload"), "# fine\n").unwrap();
    let (out, st) = f.run("apache edit example.com");
    assert_eq!(st, 0, "{out}");
    assert!(
        fs::read_to_string(f.path("etc/sites-available/example.com.conf"))
            .unwrap()
            .contains("# fine")
    );
}

#[test]
fn disable_enable_and_rm_keep_a_backup() {
    let f = Fixture::new("toggle");
    f.run("apache add example.com");
    let (out, _) = f.run("apache disable example.com\napache sites");
    assert!(
        out.contains("disabled example.com") && out.contains("disabled "),
        "{out}"
    );
    assert!(!f.path("etc/sites-enabled/example.com.conf").exists());
    assert!(f.path("etc/sites-available/example.com.conf").exists());
    let (_, st) = f.run("apache enable example.com");
    assert_eq!(st, 0);
    assert!(f.path("etc/sites-enabled/example.com.conf").exists());
    // rm without --yes and no input cancels
    let (out, _) = f.run("apache rm example.com </dev/null");
    assert!(out.contains("cancelled"), "{out}");
    assert!(f.path("etc/sites-available/example.com.conf").exists());
    f.run("apache block 1.2.3.4 example.com");
    assert!(f.path("etc/ish-snippets/example.com.block.conf").exists());
    let (out, st) = f.run("apache rm example.com --yes");
    assert_eq!(st, 0, "{out}");
    assert!(
        !f.path("etc/ish-snippets/example.com.block.conf").exists(),
        "snippets go with the site"
    );
    assert!(!f.path("etc/sites-available/example.com.conf").exists());
    assert!(!f.path("etc/sites-enabled/example.com.conf").exists());
    assert!(
        f.path("www/example.com/public").exists(),
        "document root must survive rm"
    );
    let n = fs::read_dir(f.path("home/apache/backups")).unwrap().count();
    assert_eq!(n, 1);
}

#[test]
fn flat_layouts_enable_by_renaming() {
    let f = Fixture::new("flat");
    let r = f.root.display().to_string();
    fs::create_dir_all(f.path("etc/conf.d")).unwrap();
    let module = env!("CARGO_BIN_EXE_ish-module-apache");
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["--norc", "-c"])
        .arg(format!("module load {module} >/dev/null\napache add a.com\napache disable a.com\napache sites\napache enable a.com"))
        .env("INTENTSHELL_HOME", format!("{r}/home"))
        .env("APACHE_STYLE", "rhel")
        .env("APACHE_SUDO", "0")
        .env("APACHE_ETC", format!("{r}/etc"))
        .env("APACHE_LOGDIR", format!("{r}/log"))
        .env("APACHE_WWW", format!("{r}/www"))
        .env("APACHE_CTL", format!("{r}/bin/apachectl"))
        .env("APACHE_MANAGER", "ctl")
        .env("APACHE_PIDFILE", format!("{r}/pid"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("disabled"), "{text}");
    assert!(f.path("etc/conf.d/a.com.conf").exists());
}

#[test]
fn cert_get_calls_certbot_and_status_warns_before_expiry() {
    let f = Fixture::new("cert");
    f.run("apache add example.com");
    let (out, st) = f.run("apache cert get example.com");
    assert_eq!(st, 2, "{out}");
    assert!(out.contains("email is needed"), "{out}");
    let (out, _) = f.run("apache cert get example.com --email me@example.org --dry-run");
    assert!(
        out.contains("would run: certbot --apache -d example.com"),
        "{out}"
    );
    assert!(!f.path("certbot.log").exists());
    let (out, st) = f.run("apache cert get example.com --email me@example.org");
    assert_eq!(st, 0, "{out}");
    let log = fs::read_to_string(f.path("certbot.log")).unwrap();
    assert!(
        log.contains("--apache -d example.com") && log.contains("-m me@example.org"),
        "{log}"
    );
    let (out, _) = f.run("apache cert renew --dry-run");
    assert!(
        fs::read_to_string(f.path("certbot.log"))
            .unwrap()
            .contains("renew --dry-run"),
        "{out}"
    );

    // A certificate that expires in 10 days is flagged, and a hook fires.
    if Command::new("openssl").arg("version").output().is_ok() {
        fs::create_dir_all(f.path("le/example.com")).unwrap();
        let ok = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "10",
                "-subj",
                "/CN=example.com",
                "-keyout",
            ])
            .arg(f.path("key.pem"))
            .arg("-out")
            .arg(f.path("le/example.com/cert.pem"))
            .output()
            .unwrap()
            .status
            .success();
        if ok {
            let (out, st) = f.run(
                "fn note(d, n) echo \"HOOK $d $n\" end\nhook add apache:cert-expiring note\napache cert status\necho rc=$?",
            );
            assert!(out.contains("EXPIRING"), "{out}");
            assert!(
                out.contains("HOOK example.com 9") || out.contains("HOOK example.com 10"),
                "{out}"
            );
            assert!(out.contains("rc=1"), "{out} {st}");
            let (out, _) = f.run("info apache.cert_min_days");
            assert!(out.trim() == "9" || out.trim() == "10", "{out}");
        }
    }
}

#[test]
fn logs_tail_and_summarize_status_codes() {
    let f = Fixture::new("logs");
    f.run("apache add example.com");
    let line = |code: u32, path: &str| {
        format!("1.2.3.4 - - [22/Dec/2026:10:00:00 +0000] \"GET {path} HTTP/1.1\" {code} 10 \"-\" \"x\"\n")
    };
    let log = [
        line(200, "/"),
        line(404, "/missing"),
        line(404, "/missing"),
        line(500, "/boom"),
    ]
    .concat();
    fs::write(f.path("log/example.com-access.log"), log).unwrap();
    let (out, _) = f.run("apache logs summary example.com");
    assert!(
        out.contains("requests 4   2xx 1   3xx 0   4xx 2   5xx 1"),
        "{out}"
    );
    assert!(out.contains("2 404 /missing"), "{out}");
    let (out, _) = f.run("apache logs example.com access -n 1");
    assert!(out.contains("/boom") && !out.contains("/missing"), "{out}");
    let (out, st) = f.run("apache logs nosuch.com");
    assert_ne!(st, 0);
    assert!(out.contains("no such log"), "{out}");
}

#[test]
fn health_reports_ok_warn_and_fail_with_an_exit_status() {
    let f = Fixture::new("health");
    f.run("apache add example.com");
    let (out, st) = f.run("apache health");
    assert_eq!(st, 2, "stopped Apache is a failure: {out}");
    assert!(out.contains("[FAIL] Apache is not running"), "{out}");
    assert!(out.contains("[ OK ] configuration test passes"), "{out}");
    assert!(out.contains("[ OK ] example.com: HTTP 200"), "{out}");
    assert!(out.contains("workers: 2 busy, 8 idle"), "{out}");
    let (out, _) = f.run("apache start\napache health\napache stop");
    assert!(out.contains("[ OK ] Apache is running"), "{out}");
    // a broken config is a failure too
    fs::write(
        f.path("etc/sites-available/example.com.conf"),
        "<VirtualHost *:80>\nBADDIRECTIVE\n</VirtualHost>\n",
    )
    .unwrap();
    let (out, st) = f.run("apache health");
    assert_eq!(st, 2);
    assert!(out.contains("[FAIL] configuration test fails"), "{out}");
}

#[test]
fn templates_info_provider_and_unknown_commands() {
    let f = Fixture::new("misc");
    let (out, _) = f.run("apache templates show redirect foo.com");
    assert!(
        out.contains("ServerName foo.com") && out.contains("Redirect permanent"),
        "{out}"
    );
    let (out, _) = f.run("apache add a.com\ninfo apache.sites_enabled\ninfo apache.state");
    assert!(out.contains("1") && out.contains("stopped"), "{out}");
    let (out, st) = f.run("apache frobnicate");
    assert_eq!(st, 2);
    assert!(out.contains("unknown command"), "{out}");
    let (out, _) = f.run("apache");
    assert!(out.contains("apache start|stop|restart|reload"), "{out}");
}

#[test]
fn unloading_removes_the_module_functions() {
    let f = Fixture::new("unload");
    let (out, _) = f.run("apache help\nmodule unload apache\napache help");
    assert!(out.contains("command not found: apache"), "{out}");
}

#[test]
fn shorthand_flags_show_backups_and_restore() {
    let f = Fixture::new("short");
    let (out, st) = f.run(
        "apache add a.com --static /srv/a --www\napache add b.com --proxy http://127.0.0.1:9\napache add c.com --redirect https://x.org\napache show a.com",
    );
    assert_eq!(st, 0, "{out}");
    assert!(out.contains("DocumentRoot /srv/a"), "{out}");
    assert!(fs::read_to_string(f.path("etc/sites-available/b.com.conf"))
        .unwrap()
        .contains("ProxyPass / http://127.0.0.1:9/"));
    assert!(fs::read_to_string(f.path("etc/sites-available/c.com.conf"))
        .unwrap()
        .contains("https://x.org/"));
    // remove, then bring it back from the backup
    f.run("apache rm a.com --yes");
    assert!(!f.path("etc/sites-available/a.com.conf").exists());
    let (out, _) = f.run("apache backups a.com");
    assert!(out.contains("a.com.") && out.contains(".removed"), "{out}");
    let (out, st) = f.run("apache restore latest a.com");
    assert_eq!(st, 0, "{out}");
    assert!(f.path("etc/sites-enabled/a.com.conf").exists());
    let (out, st) = f.run("apache restore nonsense");
    assert_ne!(st, 0);
    assert!(out.contains("no such backup"), "{out}");
}

#[test]
fn health_strict_turns_warnings_into_a_status() {
    let f = Fixture::new("strict");
    // An `ss` that reports no listeners: without ss or lsof (as in minimal build
    // containers) the port check is skipped and there is nothing to warn about.
    fs::create_dir_all(f.path("ssbin")).unwrap();
    script(&f.path("ssbin/ss"), "exit 0");
    let path = format!(
        "{}:{}",
        f.path("ssbin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let env = [("PATH", path.as_str())];
    f.run("apache start");
    let (out, st) = f.run_with("apache health", &env);
    assert!(out.contains("nothing listening on port 59991"), "{out}");
    assert_eq!(st, 0, "warnings alone are not failures: {out}");
    let (out, st) = f.run_with("apache health --strict", &env);
    assert_eq!(st, 1, "{out}");
    f.run("apache stop");
}

#[test]
fn harden_adds_a_snippet_the_site_includes_and_can_be_undone() {
    let f = Fixture::new("harden");
    f.run("apache add a.com");
    let (out, st) = f.run("apache harden a.com --dry-run");
    assert_eq!(st, 0, "{out}");
    assert!(
        out.contains("X-Frame-Options") && !f.path("etc/ish-snippets/a.com.harden.conf").exists()
    );
    let (out, st) = f.run("apache harden a.com");
    assert_eq!(st, 0, "{out}");
    let snip = fs::read_to_string(f.path("etc/ish-snippets/a.com.harden.conf")).unwrap();
    assert!(
        snip.contains("X-Content-Type-Options") && snip.contains("ServerSignature Off"),
        "{snip}"
    );
    let vhost = fs::read_to_string(f.path("etc/sites-available/a.com.conf")).unwrap();
    assert!(
        vhost.contains("IncludeOptional") && vhost.contains("ish-snippets/a.com.*.conf"),
        "{vhost}"
    );
    assert_eq!(
        vhost.matches("IncludeOptional").count(),
        1,
        "include must not be duplicated: {vhost}"
    );
    let (out, _) = f.run("apache security a.com");
    assert!(out.contains("[ OK ] a.com: X-Frame-Options set"), "{out}");
    let (_, st) = f.run("apache harden a.com off");
    assert_eq!(st, 0);
    assert!(!f.path("etc/ish-snippets/a.com.harden.conf").exists());
    // a failing config test undoes the change
    fs::write(f.path("fail"), "").unwrap();
    let (out, st) = f.run("apache harden a.com");
    assert_ne!(st, 0, "{out}");
    assert!(out.contains("undoing the harden change"), "{out}");
    assert!(!f.path("etc/ish-snippets/a.com.harden.conf").exists());
    // global hardening writes the Debian conf-available file and links it
    fs::remove_file(f.path("fail")).unwrap();
    let (_, st) = f.run("apache harden --global");
    assert_eq!(st, 0);
    assert!(
        fs::read_to_string(f.path("etc/conf-available/ish-harden.conf"))
            .unwrap()
            .contains("TraceEnable Off")
    );
    assert!(f.path("etc/conf-enabled/ish-harden.conf").exists());
}

#[test]
fn block_unblock_and_blocklist_per_site_and_everywhere() {
    let f = Fixture::new("block");
    f.run("apache add a.com\napache add b.com");
    let (out, st) = f.run("apache block 1.2.3.4 a.com\napache block 10.0.0.0/8\napache blocklist");
    assert_eq!(st, 0, "{out}");
    let a = fs::read_to_string(f.path("etc/ish-snippets/a.com.block.conf")).unwrap();
    assert!(
        a.contains("Require not ip 1.2.3.4") && a.contains("Require not ip 10.0.0.0/8"),
        "{a}"
    );
    let b = fs::read_to_string(f.path("etc/ish-snippets/b.com.block.conf")).unwrap();
    assert!(
        b.contains("Require not ip 10.0.0.0/8") && !b.contains("1.2.3.4"),
        "{b}"
    );
    assert!(
        out.contains("a.com 1.2.3.4") && out.contains("b.com 10.0.0.0/8"),
        "{out}"
    );
    let (out, _) = f.run("apache block 1.2.3.4 a.com");
    assert!(out.contains("already blocked"), "{out}");
    let (out, st) = f.run("apache block not-an-ip a.com");
    assert_ne!(st, 0);
    assert!(out.contains("not an IP address"), "{out}");
    f.run("apache unblock 10.0.0.0/8");
    f.run("apache unblock 1.2.3.4 a.com");
    assert!(!f.path("etc/ish-snippets/a.com.block.conf").exists());
    assert!(!f.path("etc/ish-snippets/b.com.block.conf").exists());
    let (out, _) = f.run("apache blocklist");
    assert!(out.contains("nothing is blocked"), "{out}");
    let (out, _) = f.run("apache block ::1 nosuch.com");
    assert!(out.contains("no such site"), "{out}");
}

#[test]
fn ratelimit_writes_mod_evasive_settings_and_validates_input() {
    let f = Fixture::new("rate");
    f.run("apache add a.com");
    let (out, st) = f.run("apache ratelimit a.com --rate 10r/s --burst 5");
    assert_eq!(st, 0, "{out}");
    let snip = fs::read_to_string(f.path("etc/ish-snippets/a.com.ratelimit.conf")).unwrap();
    assert!(
        snip.contains("DOSPageCount 15")
            && snip.contains("DOSPageInterval 1")
            && snip.contains("DOSHTTPStatus 429"),
        "{snip}"
    );
    let (out, _) = f.run("apache security a.com");
    assert!(
        out.contains("[ OK ] a.com: rate limiting configured"),
        "{out}"
    );
    let (_, st) = f.run("apache ratelimit a.com --rate 600r/m");
    assert_eq!(st, 0);
    assert!(
        fs::read_to_string(f.path("etc/ish-snippets/a.com.ratelimit.conf"))
            .unwrap()
            .contains("DOSPageInterval 60")
    );
    let (out, st) = f.run("apache ratelimit a.com --rate fast");
    assert_ne!(st, 0);
    assert!(out.contains("--rate needs"), "{out}");
    f.run("apache ratelimit a.com off");
    assert!(!f.path("etc/ish-snippets/a.com.ratelimit.conf").exists());
    // a missing module is reported
    fs::write(f.path("modules.txt"), " proxy_module\n").unwrap();
    fs::write(f.path("a2enmod.fail"), "").unwrap();
    let (out, _) = f.run("apache ratelimit a.com --rate 5r/s");
    assert!(out.contains("mod_evasive"), "{out}");
}

#[test]
fn load_balancer_template_and_lb_command() {
    let f = Fixture::new("lb");
    let (out, st) = f.run(
        "apache add lb.com --lb 10.0.0.1:80,10.0.0.2:80=3 --method least_conn --www\napache sites",
    );
    assert_eq!(st, 0, "{out}");
    let c = fs::read_to_string(f.path("etc/sites-available/lb.com.conf")).unwrap();
    assert!(
        c.contains("BalancerMember http://10.0.0.1:80 loadfactor=1"),
        "{c}"
    );
    assert!(
        c.contains("BalancerMember http://10.0.0.2:80 loadfactor=3"),
        "{c}"
    );
    assert!(
        c.contains("lbmethod=bybusyness") && c.contains("ProxyPass / balancer://lb_com/"),
        "{c}"
    );
    assert!(c.contains("ServerAlias www.lb.com"), "{c}");
    assert!(out.contains("lb") && out.contains("2 members"), "{out}");
    // change the servers of a managed site, keeping the www alias
    let (out, st) = f.run("apache lb lb.com 10.9.9.9:8080 --method bytraffic");
    assert_eq!(st, 0, "{out}");
    let c = fs::read_to_string(f.path("etc/sites-available/lb.com.conf")).unwrap();
    assert!(
        c.contains("10.9.9.9:8080")
            && !c.contains("10.0.0.1")
            && c.contains("bytraffic")
            && c.contains("www.lb.com"),
        "{c}"
    );
    let (out, st) = f.run("apache lb lb.com not-a-server");
    assert_ne!(st, 0);
    assert!(out.contains("servers must look like"), "{out}");
    // a hand-written site is never rewritten
    fs::write(
        f.path("etc/sites-available/mine.com.conf"),
        "<VirtualHost *:80>\nServerName mine.com\n</VirtualHost>\n",
    )
    .unwrap();
    let (out, st) = f.run("apache lb mine.com 10.0.0.1:80");
    assert_ne!(st, 0);
    assert!(out.contains("was not created by this module"), "{out}");
    assert!(
        fs::read_to_string(f.path("etc/sites-available/mine.com.conf"))
            .unwrap()
            .contains("mine.com")
    );
    // a failing test restores the previous file
    let before = fs::read_to_string(f.path("etc/sites-available/lb.com.conf")).unwrap();
    fs::write(f.path("fail"), "").unwrap();
    let (_, st) = f.run("apache lb lb.com 10.1.1.1:80");
    assert_ne!(st, 0);
    assert_eq!(
        fs::read_to_string(f.path("etc/sites-available/lb.com.conf")).unwrap(),
        before
    );
}

#[test]
fn security_audit_flags_weak_tls_and_open_proxies() {
    let f = Fixture::new("sec");
    let (out, st) = f.run("apache security");
    assert_eq!(st, 0, "{out}");
    assert!(out.contains("[WARN] ServerTokens is not Prod"), "{out}");
    fs::write(
        f.path("etc/sites-available/tls.conf"),
        "<VirtualHost *:443>\nServerName tls.com\nSSLEngine on\nSSLProtocol all -SSLv3 +TLSv1\nProxyRequests On\nOptions Indexes\n</VirtualHost>\n",
    )
    .unwrap();
    let (out, st) = f.run("apache security tls");
    assert_eq!(st, 2, "{out}");
    assert!(out.contains("[FAIL] tls: SSLProtocol enables"), "{out}");
    assert!(out.contains("[FAIL] tls: ProxyRequests On"), "{out}");
    assert!(out.contains("[WARN] tls: no HSTS header"), "{out}");
    assert!(out.contains("directory listing is on"), "{out}");
    fs::write(
        f.path("etc/sites-available/tls.conf"),
        "<VirtualHost *:443>\nServerName tls.com\nSSLEngine on\nSSLProtocol -all +TLSv1.2 +TLSv1.3\n</VirtualHost>\n",
    )
    .unwrap();
    let (out, _) = f.run("apache security tls");
    assert!(out.contains("[ OK ] tls: TLS protocols limited"), "{out}");
    let (_, st) = f.run("apache security tls --strict");
    assert_eq!(st, 1, "warnings make --strict fail");
    let (out, st) = f.run("apache security nosuch");
    assert_ne!(st, 0);
    assert!(out.contains("no such site"), "{out}");
}

#[test]
fn list_json_is_valid_and_complete() {
    let f = Fixture::new("json");
    f.run(
        "apache add a.com --www\napache add b.com --proxy http://127.0.0.1:1\napache disable b.com",
    );
    let (out, st) = f.run("apache list --json");
    assert_eq!(st, 0, "{out}");
    let v: serde_json::Value =
        serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{e}: {out}"));
    let a = v.as_array().unwrap();
    assert_eq!(a.len(), 2);
    assert_eq!(a[0]["site"], "a.com");
    assert_eq!(a[0]["enabled"], true);
    assert_eq!(a[0]["type"], "static");
    assert!(a[0]["cert_days"].is_null());
    assert_eq!(a[1]["site"], "b.com");
    assert_eq!(a[1]["enabled"], false);
    assert_eq!(a[1]["type"], "proxy");
    let (out, _) = f.run("apache sites --json");
    assert!(
        serde_json::from_str::<serde_json::Value>(out.trim()).is_ok(),
        "{out}"
    );
}

#[test]
fn privileged_steps_go_through_sudo_when_asked() {
    let f = Fixture::new("sudo");
    let path = format!(
        "{}:{}",
        f.path("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let (out, st) = f.run_with(
        "apache add a.com\napache block 1.2.3.4 a.com\napache rm a.com --yes",
        &[("APACHE_SUDO", "1"), ("PATH", &path)],
    );
    assert_eq!(st, 0, "{out}");
    let log = fs::read_to_string(f.path("sudo.log")).unwrap_or_default();
    assert!(
        log.contains("sudo sh -c") && log.contains("configtest"),
        "{log}"
    );
    assert!(!f.path("etc/sites-available/a.com.conf").exists());
    // with APACHE_SUDO=0 nothing is elevated
    let _ = fs::remove_file(f.path("sudo.log"));
    f.run_with("apache add b.com", &[("APACHE_SUDO", "0"), ("PATH", &path)]);
    assert!(!f.path("sudo.log").exists());
}
