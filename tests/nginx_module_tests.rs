//! Tests for the bundled `nginx` module (`modules/nginx/module.ish`).
//!
//! Most tests drive the real `ish` binary against a stub `nginx` (a shell
//! script that fails `-t` when the config contains the word BROKEN and keeps a
//! pid file) and a stub `certbot`, inside a temp directory, so nothing on the
//! machine is touched. One test uses a real nginx when it is installed and is
//! skipped otherwise.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

const STUB_NGINX: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/calls.log"
mode=start
while [ $# -gt 0 ]; do
  case "$1" in
    -t) mode=test ;;
    -s) mode=signal; sig=$2; shift ;;
    -v|-V) mode=ver ;;
    -c|-p) shift ;;
  esac
  shift
done
case $mode in
  ver) echo "nginx version: nginx/1.99.0" >&2 ;;
  test)
    if cat "$D"/sites-enabled/* 2>/dev/null | grep -q BROKEN; then
      echo "nginx: [emerg] unknown directive \"BROKEN\" in $D/sites-enabled" >&2
      echo "nginx: configuration file $D/nginx.conf test failed" >&2
      exit 1
    fi
    echo "nginx: configuration file $D/nginx.conf test is successful" >&2 ;;
  signal)
    case $sig in
      quit|stop) [ -f "$D/nginx.pid" ] && kill "$(cat "$D/nginx.pid")" 2>/dev/null; rm -f "$D/nginx.pid" ;;
      reload) echo reload >> "$D/reloads.log" ;;
    esac ;;
  start) sleep 600 >/dev/null 2>&1 </dev/null & echo $! > "$D/nginx.pid" ;;
esac
exit 0
"#;

const STUB_CERTBOT: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/certbot.log"
d=""
while [ $# -gt 0 ]; do
  case "$1" in -d) [ -z "$d" ] && d=$2; shift ;; esac
  shift
done
mkdir -p "$D/certs/$d"
openssl req -x509 -newkey rsa:2048 -nodes -days 80 -subj "/CN=$d" \
  -keyout "$D/certs/$d/privkey.pem" -out "$D/certs/$d/fullchain.pem" 2>/dev/null
"#;

struct Rig {
    dir: PathBuf,
}

fn module_path() -> String {
    format!("{}/modules/nginx/module.ish", env!("CARGO_MANIFEST_DIR"))
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("ish-nginx-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("logs")).unwrap();
        fs::write(
            dir.join("nginx.conf"),
            format!(
                "pid {d}/nginx.pid;\nevents {{}}\nhttp {{ include {d}/sites-enabled/*; }}\n",
                d = dir.display()
            ),
        )
        .unwrap();
        write_exec(&dir.join("nginx"), STUB_NGINX);
        write_exec(&dir.join("certbot"), STUB_CERTBOT);
        write_exec(&dir.join("df"), "#!/bin/sh\nprintf 'Filesystem 1024-blocks Used Available Capacity Mounted\\n/dev/x 100 10 90 10%% /\\n'\n");
        Rig { dir }
    }

    /// Run `script` in an ish that has loaded the module; returns (stdout+stderr, status).
    fn run(&self, script: &str) -> (String, i32) {
        let d = self.dir.display().to_string();
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .arg("-c")
            .arg(format!("module load {}\n{script}", module_path()))
            .env("INTENTSHELL_HOME", self.dir.join("home"))
            .env("NO_COLOR", "1")
            .env("NGX_BIN", self.dir.join("nginx"))
            .env("NGX_CONF", self.dir.join("nginx.conf"))
            .env("NGX_ROOT", &d)
            .env("NGX_LOG_DIR", self.dir.join("logs"))
            .env("NGX_CERT_DIR", self.dir.join("certs"))
            .env("NGX_CERTBOT", self.dir.join("certbot"))
            .env("NGX_DF", self.dir.join("df"))
            .env("NGX_PID", self.dir.join("nginx.pid"))
            .env("NGX_SERVICE", "direct")
            .env("NGX_SUDO", "0")
            .env("NGX_IPV6", "0")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (text, out.status.code().unwrap_or(-1))
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).unwrap_or_default()
    }

    fn exists(&self, rel: &str) -> bool {
        fs::symlink_metadata(self.dir.join(rel)).is_ok()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // stop a stub "nginx" that a test left running
        if let Ok(pid) = fs::read_to_string(self.dir.join("nginx.pid")) {
            if !pid.trim().is_empty() {
                let _ = Command::new("kill").arg(pid.trim()).status();
            }
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn module_loads_and_help_lists_commands() {
    let rig = Rig::new("help");
    let (out, st) = rig.run("ngx help");
    assert_eq!(st, 0, "{out}");
    for word in [
        "ngx add",
        "ngx health",
        "ngx cert get",
        "ngx ratelimit",
        "ngx lb",
        "--dry-run",
    ] {
        assert!(out.contains(word), "help should mention {word}: {out}");
    }
    let (out, _) = rig.run("ngx nonsense");
    assert!(out.contains("unknown command"), "{out}");
}

#[test]
fn add_dry_run_writes_nothing() {
    let rig = Rig::new("dry");
    let (out, st) = rig.run("ngx add example.com --proxy http://127.0.0.1:3000 --dry-run");
    assert_eq!(st, 0, "{out}");
    assert!(out.contains("would write"), "{out}");
    assert!(out.contains("proxy_pass http://127.0.0.1:3000;"), "{out}");
    assert!(!rig.exists("sites-available/example.com.conf"));
    assert!(!rig.exists("sites-enabled/example.com.conf"));
    assert!(!rig.exists("ish-backups"), "a dry run takes no checkpoint");
}

#[test]
fn add_list_disable_enable_and_remove() {
    let rig = Rig::new("lifecycle");
    let (out, st) = rig.run("ngx add Example.COM --static /srv/www/example --www");
    assert_eq!(st, 0, "{out}");
    assert!(out.contains("add example.com applied"), "{out}");
    let conf = rig.read("sites-available/example.com.conf");
    assert!(
        conf.contains("server_name example.com www.example.com;"),
        "{conf}"
    );
    assert!(conf.contains("root /srv/www/example;"), "{conf}");
    assert!(rig.exists("sites-enabled/example.com.conf"));

    let (out, _) = rig.run("ngx list");
    assert!(
        out.contains("example.com") && out.contains("static") && out.contains("enabled"),
        "{out}"
    );
    let (out, _) = rig.run("ngx list --json");
    assert!(
        out.contains("\"domain\":\"example.com\"") && out.contains("\"state\":\"enabled\""),
        "{out}"
    );

    let (_, st) = rig.run("ngx add example.com --static /x");
    assert_ne!(st, 0, "adding an existing domain must fail");

    let (out, st) = rig.run("ngx disable example.com");
    assert_eq!(st, 0, "{out}");
    assert!(!rig.exists("sites-enabled/example.com.conf"));
    assert!(rig.exists("sites-available/example.com.conf"));
    let (out, _) = rig.run("ngx list");
    assert!(out.contains("disabled"), "{out}");

    let (_, st) = rig.run("ngx enable example.com");
    assert_eq!(st, 0);
    assert!(rig.exists("sites-enabled/example.com.conf"));

    // rm without --yes and no terminal must not remove anything
    let (_, st) = rig.run("ngx rm example.com");
    assert_ne!(st, 0);
    assert!(rig.exists("sites-available/example.com.conf"));
    let (out, st) = rig.run("ngx rm example.com --yes");
    assert_eq!(st, 0, "{out}");
    assert!(!rig.exists("sites-available/example.com.conf"));
    assert!(!rig.exists("sites-enabled/example.com.conf"));
}

#[test]
fn input_is_validated_before_anything_is_written() {
    let rig = Rig::new("validate");
    for bad in [
        "ngx add 'a;b.com' --static",
        "ngx add ok.com --proxy 'http://x;rm -rf /'",
        "ngx add ok.com --proxy ftp://example.org",
        "ngx add ok.com --static relative/path",
        "ngx add ok.com --static --port 99999",
        "ngx add ok.com --lb 'bad server'",
        "ngx add ok.com --ssl",
    ] {
        let (out, st) = rig.run(bad);
        assert_ne!(st, 0, "{bad} should fail: {out}");
    }
    assert!(!rig.exists("sites-available/ok.com.conf"));
    let (_, st) = rig.run("ngx block 999.1.1.1");
    assert_ne!(st, 0);
}

#[test]
fn a_config_nginx_rejects_is_rolled_back() {
    let rig = Rig::new("rollback");
    // The stub rejects any enabled config containing BROKEN.
    let (out, st) = rig.run("ngx add bad.example --static /srv/BROKEN");
    assert_ne!(st, 0, "{out}");
    assert!(out.contains("rolling back"), "{out}");
    assert!(
        !rig.exists("sites-available/bad.example.conf"),
        "failed add must be undone"
    );
    assert!(!rig.exists("sites-enabled/bad.example.conf"));

    // A bad hand edit of an existing domain is restored too.
    assert_eq!(rig.run("ngx add good.example --static /srv/good").1, 0);
    let before = rig.read("sites-available/good.example.conf");
    fs::write(rig.dir.join("new.conf"), "server { BROKEN; }\n").unwrap();
    let (out, st) = rig.run(&format!(
        "ngx edit good.example --file {}/new.conf",
        rig.dir.display()
    ));
    assert_ne!(st, 0, "{out}");
    assert_eq!(rig.read("sites-available/good.example.conf"), before);
    assert!(rig.exists("sites-enabled/good.example.conf"));
}

#[test]
fn edit_with_structured_flags_and_file() {
    let rig = Rig::new("edit");
    assert_eq!(
        rig.run("ngx add app.example --proxy http://127.0.0.1:3000")
            .1,
        0
    );
    let (out, st) = rig.run("ngx edit app.example --proxy http://127.0.0.1:4000 --www --port 8080");
    assert_eq!(st, 0, "{out}");
    let conf = rig.read("sites-available/app.example.conf");
    assert!(
        conf.contains("proxy_pass http://127.0.0.1:4000;") && conf.contains("listen 8080;"),
        "{conf}"
    );
    assert!(
        conf.contains("server_name app.example www.app.example;"),
        "{conf}"
    );

    // --dry-run shows a diff and changes nothing
    let (out, st) = rig.run("ngx edit app.example --redirect https://example.org --dry-run");
    assert_eq!(st, 0, "{out}");
    assert!(out.contains("return 301 https://example.org"), "{out}");
    assert_eq!(rig.read("sites-available/app.example.conf"), conf);

    // a whole-file replacement marks the domain as hand edited, so it is no longer regenerated
    fs::write(
        rig.dir.join("mine.conf"),
        "server { listen 9000; server_name app.example; return 204; }\n",
    )
    .unwrap();
    let (out, st) = rig.run(&format!(
        "ngx edit app.example --file {}/mine.conf",
        rig.dir.display()
    ));
    assert_eq!(st, 0, "{out}");
    let (out, st) = rig.run("ngx edit app.example --port 9001");
    assert_ne!(st, 0, "{out}");
    assert!(out.contains("edited by hand"), "{out}");
}

#[test]
fn service_commands_check_config_first() {
    let rig = Rig::new("service");
    assert!(rig.run("ngx status").0.contains("not running"));
    let (out, st) = rig.run("ngx start");
    assert_eq!(st, 0, "{out}");
    assert!(out.contains("started"), "{out}");
    assert!(rig.run("ngx status").0.contains("running (pid"));
    assert!(rig.run("ngx start").0.contains("already running"));
    let (out, st) = rig.run("ngx reload");
    assert_eq!(st, 0, "{out}");
    assert!(rig.read("reloads.log").contains("reload"));

    // a broken config blocks reload and restart
    assert_eq!(rig.run("ngx add x.example --static /srv/x").1, 0);
    fs::write(rig.dir.join("sites-available/x.example.conf"), "BROKEN\n").unwrap();
    let reloads = rig.read("reloads.log").lines().count();
    let (out, st) = rig.run("ngx reload");
    assert_ne!(st, 0);
    assert!(out.contains("not touching the running server"), "{out}");
    let (_, st) = rig.run("ngx restart");
    assert_ne!(st, 0);
    assert_eq!(
        rig.read("reloads.log").lines().count(),
        reloads,
        "no reload with a bad config"
    );
    let (out, st) = rig.run("ngx test");
    assert_ne!(st, 0, "{out}");

    fs::write(rig.dir.join("sites-available/x.example.conf"), "# ok\n").unwrap();
    let (out, st) = rig.run("ngx restart");
    assert_eq!(st, 0, "{out}");
    let (out, st) = rig.run("ngx stop");
    assert_eq!(st, 0, "{out}");
    assert!(rig.run("ngx status").0.contains("not running"));
}

#[test]
fn changes_reload_a_running_server() {
    let rig = Rig::new("reload");
    assert_eq!(rig.run("ngx start").1, 0);
    let (out, st) = rig.run("ngx add live.example --static /srv/live");
    assert_eq!(st, 0, "{out}");
    assert!(out.contains("nginx reloaded"), "{out}");
    assert!(rig.read("reloads.log").contains("reload"));
}

#[test]
fn ratelimit_block_harden_and_lb() {
    let rig = Rig::new("features");
    assert_eq!(
        rig.run("ngx add site.example --proxy http://127.0.0.1:3000")
            .1,
        0
    );

    let (out, st) = rig.run("ngx ratelimit site.example --rate 10r/s --burst 5");
    assert_eq!(st, 0, "{out}");
    assert!(rig
        .read("ish-snippets/site.example/http-ratelimit.conf")
        .contains("rate=10r/s"));
    assert!(rig
        .read("ish-snippets/site.example/server-ratelimit.conf")
        .contains("burst=5"));
    assert_ne!(rig.run("ngx ratelimit site.example --rate fast").1, 0);
    assert_eq!(rig.run("ngx ratelimit site.example off").1, 0);
    assert!(!rig.exists("ish-snippets/site.example/server-ratelimit.conf"));

    assert_eq!(rig.run("ngx block 203.0.113.0/24 site.example").1, 0);
    assert_eq!(rig.run("ngx block 198.51.100.7").1, 0);
    assert_eq!(
        rig.run("ngx block 198.51.100.7").1,
        0,
        "blocking twice is harmless"
    );
    assert!(rig
        .read("ish-snippets/site.example/server-block.conf")
        .contains("deny 203.0.113.0/24;"));
    assert_eq!(
        rig.read("ish-snippets/_global/server-block.conf")
            .matches("deny 198.51.100.7;")
            .count(),
        1
    );
    let (out, _) = rig.run("ngx blocklist site.example");
    assert!(
        out.contains("198.51.100.7") && out.contains("203.0.113.0/24"),
        "{out}"
    );
    assert_eq!(rig.run("ngx unblock 198.51.100.7").1, 0);
    assert!(!rig.exists("ish-snippets/_global/server-block.conf"));

    // the domain file includes the snippets, so they take effect without regenerating it
    let conf = rig.read("sites-available/site.example.conf");
    assert!(
        conf.contains("ish-snippets/site.example/server-*.conf")
            && conf.contains("ish-snippets/_global/server-*.conf"),
        "{conf}"
    );

    let (out, _) = rig.run("ngx security site.example");
    assert!(
        out.contains("[warn]") && out.contains("ngx harden"),
        "{out}"
    );
    assert_eq!(rig.run("ngx harden site.example").1, 0);
    let (out, _) = rig.run("ngx security site.example");
    assert!(
        out.contains("server_tokens off") && out.contains("clickjacking protection header set"),
        "{out}"
    );
    assert!(rig
        .read("ish-snippets/site.example/server-hardening.conf")
        .contains("server_tokens off;"));

    // proxy -> load balanced, keeping the other snippets
    let (out, st) =
        rig.run("ngx lb site.example 10.0.0.1:8080,10.0.0.2:8080=3 --method least_conn");
    assert_eq!(st, 0, "{out}");
    let up = rig.read("ish-snippets/site.example/http-upstream.conf");
    assert!(
        up.contains("upstream ngx_site_example")
            && up.contains("least_conn;")
            && up.contains("server 10.0.0.2:8080 weight=3"),
        "{up}"
    );
    assert!(rig
        .read("sites-available/site.example.conf")
        .contains("proxy_pass http://ngx_site_example;"));
    assert!(rig.exists("ish-snippets/site.example/server-hardening.conf"));
    assert_ne!(
        rig.run("ngx lb site.example 10.0.0.1").1,
        0,
        "servers need a port"
    );

    // add with --lb in one go
    let (out, st) = rig.run("ngx add api.example --lb 10.0.0.1:80,10.0.0.2:80 --method ip_hash");
    assert_eq!(st, 0, "{out}");
    assert!(rig
        .read("ish-snippets/api.example/http-upstream.conf")
        .contains("ip_hash;"));
}

#[test]
fn redirect_template_and_aliases() {
    let rig = Rig::new("redirect");
    let (out, st) = rig.run("ngx add old.example --template redirect --to https://new.example/");
    assert_eq!(st, 0, "{out}");
    assert!(rig
        .read("sites-available/old.example.conf")
        .contains("return 301 https://new.example$request_uri;"));
    assert!(rig.run("ngx sites").0.contains("old.example"));
    assert!(rig.run("ngx templates").0.contains("reverse proxy"));
}

#[test]
fn restore_brings_back_a_removed_domain() {
    let rig = Rig::new("restore");
    assert_eq!(rig.run("ngx add keep.example --static /srv/keep").1, 0);
    assert_eq!(rig.run("ngx rm keep.example --yes").1, 0);
    assert!(!rig.exists("sites-available/keep.example.conf"));
    assert!(rig.run("ngx backups").0.contains("rm-keep.example"));
    let (out, st) = rig.run("ngx restore latest");
    assert_eq!(st, 0, "{out}");
    assert!(rig.exists("sites-available/keep.example.conf"));
    assert!(rig.exists("sites-enabled/keep.example.conf"));
    assert_ne!(rig.run("ngx restore ../etc").1, 0);
}

#[test]
fn logs_tail_and_summary() {
    let rig = Rig::new("logs");
    assert_eq!(rig.run("ngx add l.example --static /srv/l").1, 0);
    let mut log = String::new();
    for _ in 0..6 {
        log += "10.0.0.1 - - [22/Dec/2026:10:00:00 +0000] \"GET /ok HTTP/1.1\" 200 12 \"-\" \"curl\"\n";
    }
    for _ in 0..3 {
        log += "10.0.0.9 - - [22/Dec/2026:10:00:01 +0000] \"GET /missing HTTP/1.1\" 404 162 \"-\" \"curl\"\n";
    }
    log +=
        "10.0.0.9 - - [22/Dec/2026:10:00:02 +0000] \"POST /api HTTP/1.1\" 502 150 \"-\" \"curl\"\n";
    fs::write(rig.dir.join("logs/l.example.access.log"), log).unwrap();
    fs::write(
        rig.dir.join("logs/l.example.error.log"),
        "2026/12/22 [error] boom\n",
    )
    .unwrap();

    let (out, st) = rig.run("ngx logs l.example --summary");
    assert_eq!(st, 0, "{out}");
    assert!(
        out.contains("total 10") && out.contains("4xx 3") && out.contains("5xx 1"),
        "{out}"
    );
    assert!(
        out.contains("404  /missing") && out.contains("502  /api") && out.contains("10.0.0.9"),
        "{out}"
    );
    let (out, _) = rig.run("ngx logs l.example -n 2");
    assert!(out.contains("/api") && !out.contains("/ok"), "{out}");
    assert!(rig.run("ngx logs l.example error").0.contains("boom"));
    assert_ne!(rig.run("ngx logs nosuch.example").1, 0);
}

fn have(cmd: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {cmd}"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn certbot_flow_enables_https_and_reports_expiry() {
    if !have("openssl") {
        eprintln!("skipped: openssl not installed");
        return;
    }
    let rig = Rig::new("cert");
    assert_eq!(rig.run("ngx add secure.example --static /srv/s --www").1, 0);
    // certbot needs a running nginx
    assert_ne!(
        rig.run("ngx cert get secure.example --email me@example.org")
            .1,
        0
    );
    assert_eq!(rig.run("ngx start").1, 0);

    let (out, st) = rig.run("ngx cert get secure.example --email me@example.org --dry-run");
    assert_eq!(st, 0, "{out}");
    assert!(
        out.contains("would run:")
            && out.contains("--nginx")
            && out.contains("-d www.secure.example"),
        "{out}"
    );
    assert!(!rig.exists("certbot.log"), "dry run must not call certbot");

    let (out, st) = rig.run("ngx cert get secure.example --email me@example.org");
    assert_eq!(st, 0, "{out}");
    let calls = rig.read("certbot.log");
    assert!(
        calls.contains("certonly --nginx") && calls.contains("-m me@example.org"),
        "{calls}"
    );
    let conf = rig.read("sites-available/secure.example.conf");
    assert!(
        conf.contains("listen 443 ssl;") && conf.contains("ssl_certificate "),
        "{conf}"
    );
    assert!(
        conf.contains("return 301 https://$host$request_uri;"),
        "http side redirects"
    );
    assert!(conf.contains("ssl_protocols TLSv1.2 TLSv1.3;"));

    let (out, _) = rig.run("ngx cert status");
    assert!(
        out.contains("secure.example") && out.contains("79 days") || out.contains("80 days"),
        "{out}"
    );
    let (out, _) = rig.run("ngx list");
    assert!(out.contains("yes"), "{out}");
    let (out, _) = rig.run("ngx security secure.example");
    assert!(out.contains("no legacy TLS versions"), "{out}");
    assert!(out.contains("no Strict-Transport-Security"), "{out}");

    // turning HTTPS off regenerates the plain config
    assert_eq!(rig.run("ngx ssl secure.example off").1, 0);
    assert!(!rig
        .read("sites-available/secure.example.conf")
        .contains("ssl_certificate "));
    // ...and on again reuses the certificate
    assert_eq!(rig.run("ngx ssl secure.example on").1, 0);
}

#[test]
fn cert_expiry_shows_in_status_with_a_short_lived_certificate() {
    if !have("openssl") {
        return;
    }
    let rig = Rig::new("expiry");
    assert_eq!(rig.run("ngx add soon.example --static /srv/s").1, 0);
    let cdir = rig.dir.join("certs/soon.example");
    fs::create_dir_all(&cdir).unwrap();
    let ok = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "5",
            "-subj",
            "/CN=soon.example",
            "-keyout",
        ])
        .arg(cdir.join("privkey.pem"))
        .arg("-out")
        .arg(cdir.join("fullchain.pem"))
        .output()
        .unwrap();
    assert!(ok.status.success());
    let (out, _) = rig.run("ngx cert status");
    assert!(out.contains("critical"), "5 days left is critical: {out}");
    let (out, _) = rig.run("ngx health");
    assert!(out.contains("certificate expires in"), "{out}");
}

#[test]
fn info_provider_reports_facts() {
    let rig = Rig::new("info");
    assert_eq!(rig.run("ngx add i.example --static /srv/i").1, 0);
    let (out, _) = rig.run("info nginx.domains");
    assert_eq!(out.trim(), "1", "{out}");
    assert_eq!(rig.run("info nginx.running").0.trim(), "no");
    assert_eq!(rig.run("ngx start").1, 0);
    assert_eq!(rig.run("info nginx.running").0.trim(), "yes");
    assert_eq!(rig.run("info nginx.version").0.trim(), "1.99.0");
    let (out, _) = rig.run("info nginx --json");
    assert!(out.contains("\"domains_enabled\": 1"), "{out}");
}

/// Everything against a real nginx on a high port, when one is installed.
#[test]
fn real_nginx_serves_a_domain_and_passes_the_health_check() {
    let nginx = [
        "/usr/sbin/nginx",
        "/usr/local/sbin/nginx",
        "/opt/homebrew/bin/nginx",
        "/usr/local/bin/nginx",
        "/usr/bin/nginx",
    ]
    .iter()
    .find(|p| Path::new(p).exists())
    .map(|p| p.to_string());
    let Some(nginx) = nginx else {
        eprintln!("skipped: nginx not installed");
        return;
    };
    if !have("curl") {
        eprintln!("skipped: curl not installed");
        return;
    }
    let rig = Rig::new("real");
    let d = rig.dir.display().to_string();
    fs::create_dir_all(rig.dir.join("www")).unwrap();
    fs::write(rig.dir.join("www/index.html"), "hello from ish\n").unwrap();
    fs::write(
        rig.dir.join("nginx.conf"),
        format!(
            "daemon on;\npid {d}/nginx.pid;\nerror_log {d}/logs/error.log;\nevents {{ worker_connections 32; }}\nhttp {{\n  access_log {d}/logs/access.log;\n  include {d}/sites-enabled/*;\n}}\n"
        ),
    )
    .unwrap();
    // use the real binary instead of the stub, with a private prefix
    let port = 20000 + (std::process::id() % 20000) as u16;
    let script = |s: &str| -> (String, i32) {
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .arg("-c")
            .arg(format!("module load {}\n{s}", module_path()))
            .env("INTENTSHELL_HOME", rig.dir.join("home"))
            .env("NO_COLOR", "1")
            .env("NGX_BIN", &nginx)
            .env("NGX_CONF", rig.dir.join("nginx.conf"))
            .env("NGX_PREFIX", &d)
            .env("NGX_DF", rig.dir.join("df"))
            .env("NGX_ROOT", &d)
            .env("NGX_LOG_DIR", rig.dir.join("logs"))
            .env("NGX_PID", rig.dir.join("nginx.pid"))
            .env("NGX_SERVICE", "direct")
            .env("NGX_SUDO", "0")
            .env("NGX_IPV6", "0")
            .stdin(std::process::Stdio::null())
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
    let (out, st) = script(&format!(
        "ngx add real.example --static {d}/www --port {port}\nngx start"
    ));
    assert_eq!(st, 0, "{out}");
    let (out, st) = script("ngx health");
    assert_eq!(st, 0, "{out}");
    assert!(
        out.contains(&format!("real.example: port {port} (http) answers 200")),
        "{out}"
    );
    assert!(out.contains("nginx is healthy"), "{out}");

    // a real rejected config is rolled back and nginx keeps serving
    fs::write(rig.dir.join("bad.conf"), "server { not_a_directive on; }\n").unwrap();
    let (out, st) = script(&format!("ngx edit real.example --file {d}/bad.conf"));
    assert_ne!(st, 0, "{out}");
    assert!(out.contains("rolling back"), "{out}");
    let (out, st) = script("ngx health");
    assert_eq!(st, 0, "{out}");

    let (out, st) = script("ngx stop");
    assert_eq!(st, 0, "{out}");
    let (out, st) = script("ngx health");
    assert_eq!(st, 2, "stopped nginx is unhealthy: {out}");
}
