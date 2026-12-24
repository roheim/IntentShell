//! Named connections end to end: the real shell and modules, with fake client
//! programs that record what they were given.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Env {
    root: PathBuf,
}

impl Env {
    fn new(tag: &str, connections: &str) -> Env {
        let root = std::env::temp_dir().join(format!("ish-conn-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["mods", "home", "ssh"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for (name, bin) in [
            ("ssh", env!("CARGO_BIN_EXE_ish-module-ssh")),
            ("postgres", env!("CARGO_BIN_EXE_ish-module-postgres")),
            ("mysql", env!("CARGO_BIN_EXE_ish-module-mysql")),
            ("mongodb", env!("CARGO_BIN_EXE_ish-module-mongodb")),
        ] {
            std::os::unix::fs::symlink(bin, root.join(format!("mods/ish-module-{name}"))).unwrap();
        }
        let log = root.join("calls.log").display().to_string();
        script(
            &root.join("psql"),
            &format!(
                "#!/bin/sh\necho \"psql hostaddr=$PGHOSTADDR port=$PGPORT host=$PGHOST user=$PGUSER db=$PGDATABASE pw=$PGPASSWORD service=$PGSERVICE\" >> {log}\nexit 2\n"
            ),
        );
        script(
            &root.join("mysql"),
            &format!("#!/bin/sh\necho \"mysql $*\" >> {log}\nexit 1\n"),
        );
        script(
            &root.join("fakessh"),
            &format!("#!/bin/sh\necho \"ssh $*\" >> {log}\n"),
        );
        // For tunnels: runs LocalCommand like ssh does once it is connected,
        // then stays until it is stopped.
        script(
            &root.join("tunnelssh"),
            &format!(
                "#!/bin/sh\necho \"ssh pid=$$ $*\" >> {log}\n\
                 for a in \"$@\"; do case $a in LocalCommand=*) sh -c \"${{a#LocalCommand=}}\";; esac; done\n\
                 exec sleep 60\n"
            ),
        );
        std::fs::write(root.join("home/connections.conf"), connections).unwrap();
        Env { root }
    }

    fn ish(&self, line: &str) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .args(["--norc", "-c"])
            .arg(format!(
                "module load ssh; module load postgres; module load mysql; module load mongodb; {line}"
            ))
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.root)
            .env("INTENTSHELL_HOME", self.root.join("home"))
            .env("INTENTSHELL_MODULE_PATH", self.root.join("mods"))
            .env("PGDB_PSQL", self.root.join("psql"))
            .env("PGDB_SUDO", "0")
            .env("MYDB_MYSQL", self.root.join("mysql"))
            .env("MYDB_SUDO", "0")
            .env("SSHX_DIR", self.root.join("ssh"))
            .env("SSHX_SSH", self.root.join("fakessh"))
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

    /// The calls recorded since the last time.
    fn log(&self) -> String {
        let p = self.root.join("calls.log");
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let _ = std::fs::remove_file(p);
        text
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const PG: &str = "[postgres.local]\ndefault = yes\nhost = here\n\
[postgres.prod]\nhost = db.example\nuser = david\ndatabase = shop\npassword_command = echo 's3 cret'\n";

#[test]
fn named_default_and_environment() {
    let e = Env::new("pg", PG);
    e.ish("pgdb --conn prod status");
    let log = e.log();
    assert!(
        log.contains("host=db.example user=david db=shop pw=s3 cret"),
        "{log}"
    );

    e.ish("pgdb status");
    let log = e.log();
    assert!(log.contains("host=here"), "{log}");

    // A connection variable switches the default off altogether...
    e.ish("export PGHOST=elsewhere; pgdb status");
    let log = e.log();
    assert!(log.contains("host=elsewhere"), "{log}");

    // ...but never changes a connection picked by name.
    e.ish("export PGHOST=elsewhere PGSERVICE=old PGDB_PASSWORD=stale; pgdb status --conn=prod");
    let log = e.log();
    assert!(log.contains("host=db.example"), "{log}");
    assert!(log.contains("pw=s3 cret service=\n"), "{log}");
    assert!(
        !log.contains("elsewhere") && !log.contains("stale"),
        "{log}"
    );

    // Also inside a pipeline.
    e.ish("pgdb --conn prod status | cat");
    assert!(e.log().contains("host=db.example"));
}

#[test]
fn errors_stop_the_command() {
    let e = Env::new("err", PG);
    let out = e.ish("pgdb --conn nope status");
    assert!(out.contains("no postgres connection named 'nope'"), "{out}");
    assert_eq!(e.log(), "");

    std::fs::write(
        e.root.join("home/connections.conf"),
        "[postgres.a]\npassword = x\n",
    )
    .unwrap();
    let out = e.ish("pgdb status");
    assert!(out.contains("connections.conf:2"), "{out}");
    assert_eq!(e.log(), "");
}

#[test]
fn password_file_must_be_private() {
    let e = Env::new("pwfile", "");
    let pw = e.root.join("pw");
    std::fs::write(&pw, "hunter2\n").unwrap();
    std::fs::write(
        e.root.join("home/connections.conf"),
        format!("[postgres.a]\npassword_file = {}\n", pw.display()),
    )
    .unwrap();
    std::fs::set_permissions(&pw, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = e.ish("pgdb --conn a status");
    assert!(out.contains("can be read by others"), "{out}");
    std::fs::set_permissions(&pw, std::fs::Permissions::from_mode(0o600)).unwrap();
    e.ish("pgdb --conn a status");
    assert!(e.log().contains("pw=hunter2"));
}

#[test]
fn mysql_gets_options_on_the_command_line() {
    let e = Env::new(
        "my",
        "[mysql.a]\nhost = db.example\nuser = bob\nport = 3307\n",
    );
    e.ish("mydb --conn a status");
    let log = e.log();
    assert!(
        log.contains("--host=db.example --port=3307 --user=bob"),
        "{log}"
    );
}

#[test]
fn conn_builtin_never_shows_a_password() {
    let e = Env::new("builtin", PG);
    let list = e.ish("conn list postgres");
    assert!(list.contains("prod") && list.contains("local"), "{list}");
    let show = e.ish("conn show postgres.prod");
    assert!(show.contains("password_command"), "{show}");
    let json = e.ish("conn list --json");
    assert!(json.contains("db.example"), "{json}");
    let files = e.ish("conn files");
    assert!(files.contains("connections.conf"), "{files}");
}

#[test]
fn conn_add_fills_in_from_config_files() {
    let e = Env::new("add", "# mine\n[redis.a]\nhost = x\n");
    std::fs::write(
        e.root.join("ssh/config"),
        "Host web\n  HostName web1.example\n  User deploy\n",
    )
    .unwrap();
    let out = e.ish("conn add ssh.web port=2200");
    assert!(out.contains("host = web1.example"), "{out}");
    e.ish("sshx connect web");
    assert!(e.log().contains("-l deploy -p 2200 web1.example"));

    // An application's .env: everything but the password.
    let env = e.root.join(".env");
    std::fs::write(&env, "DATABASE_URL=postgres://app:s3cret@db.example/shop\n").unwrap();
    let out = e.ish(&format!("conn add postgres.shop --from {}", env.display()));
    assert!(out.contains("was not copied"), "{out}");
    let file = std::fs::read_to_string(e.root.join("home/connections.conf")).unwrap();
    assert!(file.starts_with("# mine\n[redis.a]\n"), "{file}");
    assert!(
        file.contains("[postgres.shop]\nhost = db.example\nuser = app\ndatabase = shop\n"),
        "{file}"
    );
    assert!(!file.contains("s3cret"), "{file}");

    // Refused: a second one, a password, and --dry-run writes nothing.
    assert!(e.ish("conn add ssh.web host=y").contains("already in"));
    assert!(e
        .ish("conn add postgres.p password=x")
        .contains("not stored here"));
    assert!(e
        .ish("conn add redis.d host=z --dry-run")
        .contains("not written"));
    assert_eq!(
        std::fs::read_to_string(e.root.join("home/connections.conf")).unwrap(),
        file
    );
}

#[test]
fn ssh_names_and_their_precedence() {
    let e = Env::new(
        "ssh",
        "[ssh.web]\nhost = web1.example\nuser = deploy\nport = 2200\n\
         [ssh.backup]\nhost = backup.example\n",
    );
    std::fs::write(
        e.root.join("ssh/config"),
        "Host web\n  HostName old.example\n",
    )
    .unwrap();
    e.ish("sshx connect web uptime");
    let log = e.log();
    assert!(
        log.contains("-l deploy -p 2200 web1.example uptime"),
        "{log}"
    );
    e.ish("sshx connect backup");
    assert!(e.log().contains("backup.example"));
    e.ish("sshx connect other");
    assert!(e.log().trim_end().ends_with("other"));
    e.ish("sshx tunnel add t -L 1:localhost:2 web; sshx tunnel up t");
    assert!(e.log().contains("1:localhost:2 web1.example"));
}

/// Four servers in groups, and an `ssh` that acts by host name.
fn servers(tag: &str) -> Env {
    let e = Env::new(
        tag,
        "[ssh.web1]\nhost = h1\nuser = deploy\nport = 2200\nkey = ~/k\njump = gate\ngroups = web, eu\n\
         [ssh.web2]\nhost = h2\ngroups = web\n[ssh.down]\nhost = hdown\ngroups = eu\n\
         [ssh.slow]\nhost = hslow\n[redis.cache]\nhost = x\n",
    );
    script(
        &e.root.join("fakessh"),
        &format!(
            "#!/bin/sh\necho \"ssh $*\" >> {}\ncase \"$*\" in\n\
             *hdown*) echo 'ssh: connect refused' >&2; exit 255;;\n\
             *hslow*) exec sleep 20;;\n\
             *h2*) echo two; exit 3;;\nesac\nprintf 'one\\n\\033[2Jmore\\n'\n",
            e.root.join("calls.log").display()
        ),
    );
    e
}

#[test]
fn run_on_a_group() {
    let e = servers("run");
    let json = e.ish("conn run @web @eu web1 --json -- uptime; echo status=$?");
    let (json, status) = json.split_once("status=").unwrap();
    assert_eq!(status.trim(), "1");
    let rows: serde_json::Value = serde_json::from_str(json).unwrap();
    let got: Vec<String> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            format!(
                "{} {} {} {}",
                r["server"], r["result"], r["status"], r["output"]
            )
            .replace('"', "")
        })
        .collect();
    assert_eq!(
        got,
        [
            "web1 ok 0 one\\nmore",
            "web2 failed 3 two",
            "down no connection 255 ssh: connect refused",
        ]
    );
    let log = e.log();
    assert_eq!(log.lines().count(), 3, "{log}");
    assert!(log.contains("BatchMode=yes"), "{log}");
    assert!(
        log.contains(&format!(
            "-l deploy -p 2200 -i {}/k -J gate h1 uptime",
            e.root.display()
        )),
        "{log}"
    );

    let table = e.ish("conn run web1 -- uptime; echo status=$?");
    assert!(table.contains("status=0"), "{table}");
    // The second line of output has a row to itself, in the same column.
    let col = |s: &str| table.lines().find_map(|l| l.find(s)).unwrap();
    assert_eq!(col("one"), col("more"), "{table}");

    let out = e.ish("conn run @web -- uptime | where status != 0");
    assert!(out.contains("web2") && !out.contains("web1"), "{out}");
    e.log();
    let out =
        e.ish("hosts=[web2 web1]; conn run $hosts -- ls 'my dir' | where output contains MORE");
    assert!(out.contains("web1") && !out.contains("web2"), "{out}");
    assert!(e.log().contains("h2 ls 'my dir'"));
}

#[test]
fn run_stops_waiting_after_the_timeout() {
    let e = servers("runslow");
    let start = std::time::Instant::now();
    let out = e.ish("conn run slow web1 --timeout 1 -- uptime");
    assert!(start.elapsed().as_secs() < 10);
    assert!(out.contains("timed out") && out.contains("ok"), "{out}");
}

#[test]
fn run_refuses_before_starting_anything() {
    let e = servers("runbad");
    for (line, want) in [
        (
            "conn run @web nosuch -- uptime",
            "no ssh connection named 'nosuch'",
        ),
        (
            "conn run cache -- uptime",
            "no ssh connection named 'cache'",
        ),
        ("conn run @nosuch -- uptime", "in group 'nosuch'"),
        ("conn run @web uptime", "usage"),
        ("echo x | conn run @web -- cat", "passes no input"),
        ("conn run @web -- rm -rf /srv/x", "2 servers: web1, web2"),
        ("c='sudo reboot'; conn run @all -- $c", "4 servers"),
    ] {
        let out = e.ish(line);
        assert!(out.contains(want), "{line}: {out}");
        assert_eq!(e.log(), "", "{line}");
    }
    e.ish("conn run @web --yes -- rm -rf /srv/x");
    assert_eq!(e.log().lines().count(), 2);
    let out = e.ish("dryrun conn run @web -- rm -rf /srv/x");
    assert!(out.contains("Would run on 2 servers: web1, web2"), "{out}");
    assert!(
        out.contains("DANGEROUS") && !out.contains("DELETE"),
        "{out}"
    );
    assert_eq!(e.log(), "");
}

const VIA: &str = "[ssh.web]\nhost = web1.example\nuser = deploy\nport = 2200\n\
[postgres.prod]\nhost = db.example\nuser = david\nvia = web\n\
[postgres.near]\nvia = web\ndefault = yes\n\
[mysql.shop]\nvia = web\nport = 3307\n\
[mysql.sock]\nvia = web\nsocket = /run/x.sock\n\
[mongodb.docs]\nhost = db.example\nvia = web\n";

/// The text between `from` and the next space.
fn field<'a>(text: &'a str, from: &str) -> &'a str {
    let start = text
        .find(from)
        .unwrap_or_else(|| panic!("no {from} in {text}"))
        + from.len();
    text[start..].split_whitespace().next().unwrap_or("")
}

fn via_env(tag: &str) -> (Env, String) {
    let e = Env::new(tag, VIA);
    let ssh = format!("export SSHX_SSH={}; ", e.root.join("tunnelssh").display());
    (e, ssh)
}

#[test]
fn via_reaches_the_database_through_ssh() {
    let (e, ssh) = via_env("via");
    e.ish(&format!("{ssh} pgdb --conn prod status"));
    let log = e.log();
    let forward = field(&log, "-L ");
    let port = forward
        .strip_prefix("127.0.0.1:")
        .and_then(|f| f.strip_suffix(":db.example:5432"))
        .unwrap_or_else(|| panic!("{log}"));
    assert!(log.contains("-l deploy -p 2200"), "{log}");
    assert!(log.contains(" web1.example\n"), "{log}");
    // libpq keeps the real name, for certificates and ~/.pgpass.
    assert!(
        log.contains(&format!(
            "psql hostaddr=127.0.0.1 port={port} host=db.example"
        )),
        "{log}"
    );
    let alive = Command::new("kill")
        .args(["-0", field(&log, "pid=")])
        .output()
        .unwrap();
    assert!(!alive.status.success(), "the tunnel is still open");

    // The default connection, in a pipeline, without a host.
    e.ish(&format!("{ssh} pgdb status | cat"));
    let log = e.log();
    assert!(log.contains(":localhost:5432 "), "{log}");
    assert!(log.contains("psql hostaddr=127.0.0.1"), "{log}");
}

#[test]
fn via_without_a_separate_address_uses_the_local_end() {
    let (e, ssh) = via_env("viamy");
    e.ish(&format!("{ssh} mydb --conn shop status"));
    let log = e.log();
    let forward = field(&log, "-L ");
    assert!(forward.ends_with(":localhost:3307"), "{log}");
    let port = forward.split(':').nth(1).unwrap();
    assert!(
        log.contains(&format!("--host=127.0.0.1 --port={port}")),
        "{log}"
    );
    let out = e.ish(&format!("{ssh} mydb --conn sock status"));
    assert!(out.contains("'via' cannot be used with 'socket'"), "{out}");
    assert_eq!(e.log(), "");
}

#[test]
fn via_failure_stops_the_command() {
    let e = Env::new("viafail", VIA);
    let bad = e.root.join("badssh");
    script(
        &bad,
        "#!/bin/sh\necho 'Permission denied (publickey).' >&2\nexit 255\n",
    );
    let out = e.ish(&format!(
        "export SSHX_SSH={}; pgdb --conn prod status",
        bad.display()
    ));
    assert!(out.contains("Permission denied (publickey)."), "{out}");
    assert!(out.contains("sshx connect web"), "{out}");
    assert_eq!(e.log(), "");
}

#[test]
fn via_never_controls_the_local_service() {
    let (e, ssh) = via_env("viasvc");
    for cmd in [
        "pgdb --conn near restart --yes",
        "mydb --conn shop restart --yes",
        "mdb --conn docs stop --yes",
    ] {
        let out = e.ish(&format!(
            "export MDB_BIN={}; {ssh} {cmd}",
            e.root.join("fakessh").display()
        ));
        assert!(
            out.contains(
                "only acts on the server of this machine, not the one reached through web"
            ),
            "{cmd}: {out}"
        );
    }
}

#[test]
fn via_follows_the_order_of_ssh_names() {
    let (e, ssh) = via_env("viaorder");
    std::fs::write(
        e.root.join("home/connections.conf"),
        "[postgres.a]\nhost = db\nvia = alias\n",
    )
    .unwrap();
    std::fs::write(e.root.join("ssh/config"), "Host alias\n  HostName x\n").unwrap();
    e.ish(&format!("{ssh} pgdb --conn a status"));
    let log = e.log();
    assert!(
        log.contains("/ssh/config") && log.contains(" alias\n"),
        "{log}"
    );
}

#[test]
fn conn_shows_and_adds_via() {
    let e = Env::new("viaconn", VIA);
    let list = e.ish("conn list postgres --json");
    assert!(list.contains("\"via\": \"web\""), "{list}");
    // The server's file describes this machine, not the far end.
    let conf = e.root.join("postgresql.conf");
    std::fs::write(&conf, "port = 6543\n").unwrap();
    let out = e.ish(&format!(
        "export PGDB_CONF={}; conn add postgres.new via=web",
        conf.display()
    ));
    assert!(out.contains("via = web") && !out.contains("6543"), "{out}");
}
