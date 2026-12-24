//! `ai chat` with logs, services and connections: what is offered, that
//! nothing is sent without a yes, and that secrets are taken out first.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;

use intentshell::ai;
use intentshell::aichat::chat_with;
use intentshell::aicontext::{self, Offer, Topic};
use intentshell::exec::eval_script;
use intentshell::scrub::scrub;
use intentshell::shell::Shell;

mod common;
use common::fake_server;

fn temp_home() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "ish-ai-setup-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("logs")).unwrap();
    d
}

fn shell_for(url: &str) -> Shell {
    let mut shell = Shell::new(false);
    shell.intentshell_home = temp_home();
    shell.system_dir = None;
    shell.config.llm_provider = "auto".into();
    shell.config.llm_model = None;
    shell.config.llm_url = None;
    fs::write(
        shell.intentshell_home.join(ai::FILE_NAME),
        format!(
            "provider = openai\n[openai]\nurl = {url}/x\nmodel = tiny\nkey_env = ISH_TEST_NO_KEY\n"
        ),
    )
    .unwrap();
    fs::write(
        shell.intentshell_home.join("logs/ish.log"),
        "2026-12-24T08:00:00Z info ish[1] user=a: command status=1 cwd=\"/w\" cmd=\"mysql -phunter22 -u app\"\n",
    )
    .unwrap();
    fs::write(
        shell.intentshell_home.join("connections.conf"),
        "[postgres.prod]\nhost = db.internal\nuser = app\npassword_command = op read op://vault/pg\n",
    )
    .unwrap();
    shell
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(String::from).collect()
}

fn text_reply(text: &str) -> String {
    serde_json::json!({"choices": [{"message": {"content": text}}]}).to_string()
}

fn sent(requests: &Receiver<(String, String)>) -> Vec<String> {
    requests.try_iter().map(|(_, body)| body).collect()
}

/// Run `ai chat LINE` with a user who gives `answer`; returns the status and
/// everything they were shown.
fn chat_asking(shell: &mut Shell, line: &str, answer: bool) -> (i32, Vec<String>) {
    let shown = RefCell::new(Vec::new());
    let mut ask = |o: &Offer| {
        shown.borrow_mut().push(o.text.clone());
        answer
    };
    let status = chat_with(shell, &words(line), Some(&mut ask));
    (status, shown.into_inner())
}

// ---------------------------------------------------------------- consent --

#[test]
fn with_sends_exactly_what_was_shown_after_a_yes() {
    let (url, requests) = fake_server(vec![text_reply("ok")]);
    let mut shell = shell_for(&url);
    let (status, shown) = chat_asking(&mut shell, "--with logs,connections why", true);
    assert_eq!((status, shown.len()), (0, 1));
    assert!(shown[0].contains("status=1") && shown[0].contains("db.internal"));
    assert!(!shown[0].contains("hunter22") && !shown[0].contains("op://"));
    let bodies = sent(&requests);
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    let content = body["messages"][1]["content"].as_str().unwrap();
    assert_eq!(content, format!("why\n\n{}", shown[0]));
}

#[test]
fn with_sends_only_the_question_after_a_no() {
    let (url, requests) = fake_server(vec![text_reply("ok")]);
    let mut shell = shell_for(&url);
    let (status, shown) = chat_asking(&mut shell, "--with logs,connections why", false);
    assert_eq!((status, shown.len()), (0, 1));
    let bodies = sent(&requests);
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains("why"));
    assert!(!bodies[0].contains("status=1") && !bodies[0].contains("db.internal"));
}

#[test]
fn the_model_can_ask_and_the_user_decides() {
    for answer in [true, false] {
        let (url, requests) = fake_server(vec![
            text_reply("`ISH-REQUEST: connections`"),
            text_reply("done"),
        ]);
        let mut shell = shell_for(&url);
        let (status, shown) = chat_asking(&mut shell, "which databases", answer);
        assert_eq!((status, shown.len()), (0, 1));
        let bodies = sent(&requests);
        assert_eq!(bodies.len(), 2);
        assert!(!bodies[0].contains("db.internal"), "sent before the yes");
        assert_eq!(bodies[1].contains("db.internal"), answer);
        assert_eq!(bodies[1].contains("declined"), !answer);
    }
}

#[test]
fn asking_for_the_same_thing_again_does_not_nag() {
    let (url, requests) = fake_server(vec![text_reply("ISH-REQUEST: logs")]);
    let mut shell = shell_for(&url);
    let (status, shown) = chat_asking(&mut shell, "why", false);
    assert_eq!((status, shown.len()), (1, 1));
    assert!(sent(&requests).len() <= 4);

    // A no to `--with` counts as well.
    let (_, shown) = chat_asking(&mut shell, "--with logs why", false);
    assert_eq!(shown.len(), 1);
}

#[test]
fn a_script_sends_nothing_extra_and_never_offers() {
    let (url, requests) = fake_server(vec![text_reply("ISH-REQUEST: logs")]);
    let mut shell = shell_for(&url);
    assert_eq!(
        eval_script(&mut shell, "ai chat --with logs,connections why"),
        0
    );
    let bodies = sent(&requests);
    assert_eq!(bodies.len(), 1, "a script must not answer a request");
    assert!(!bodies[0].contains("ISH-REQUEST"));
    assert!(!bodies[0].contains("status=1") && !bodies[0].contains("db.internal"));
}

#[test]
fn unknown_topics_are_refused_before_anything_is_sent() {
    let (url, requests) = fake_server(vec![text_reply("ok")]);
    let mut shell = shell_for(&url);
    for bad in [
        "--with passwords why",
        "--with log:-f why",
        "--with log:a;b why",
        "--with",
    ] {
        assert_eq!(chat_asking(&mut shell, bad, true), (1, vec![]), "{bad}");
    }
    assert!(sent(&requests).is_empty());
}

/// The real binary on a terminal: the preview, a yes, a no, and output that
/// goes elsewhere.
#[cfg(unix)]
#[test]
fn on_a_terminal_the_user_is_shown_the_text_and_asked() {
    use std::io::{Read, Write};
    use std::os::fd::FromRawFd;
    use std::time::{Duration, Instant};

    let (url, requests) = fake_server(vec![
        text_reply("ISH-REQUEST: logs"),
        text_reply("first answer"),
        text_reply("second answer"),
        text_reply("third answer"),
    ]);
    let home = shell_for(&url).intentshell_home;
    let (mut master, mut slave) = (0, 0);
    let null = std::ptr::null_mut();
    let opened = unsafe { libc::openpty(&mut master, &mut slave, null, null as _, null as _) };
    assert_eq!(opened, 0);
    let (master, slave) = unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("--norc")
        .env("INTENTSHELL_HOME", &home)
        .env("INTENTSHELL_LOG", "off")
        .env("INTENTSHELL_LLM_PROVIDER", "openai")
        .env_remove("INTENTSHELL_LLM_URL")
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut reader = master.try_clone().unwrap();
    std::thread::spawn(move || {
        let (mut buf, mut bytes) = ([0; 4096], Vec::new());
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            bytes.extend_from_slice(&buf[..n]);
            // A read can end inside a character.
            if let Ok(s) = String::from_utf8(bytes.clone()) {
                let _ = tx.send(s);
                bytes.clear();
            }
        }
    });
    // Returns the output up to `what`; the rest is kept for the next call.
    let mut seen = String::new();
    let mut wait = |what: &str| {
        let start = Instant::now();
        loop {
            if let Some(at) = seen.find(what) {
                let rest = seen.split_off(at + what.len());
                return std::mem::replace(&mut seen, rest);
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "no {what:?} in {seen:?}"
            );
            if let Ok(s) = rx.recv_timeout(Duration::from_millis(100)) {
                seen.push_str(&s);
            }
        }
    };
    let mut master = &master;
    let mut type_in = |s: &str| master.write_all(s.as_bytes()).unwrap();

    wait("❯");
    type_in("ai chat why\r");
    let shown = wait("[y/N]");
    assert!(shown.contains("sent to custom at http://127.0.0.1:"));
    assert!(shown.contains("mysql -p***") && !shown.contains("hunter22"));
    assert_eq!(sent(&requests).len(), 1);
    type_in("y\r");
    wait("first answer");
    let bodies = sent(&requests);
    assert!(bodies[0].contains("mysql -p***") && !bodies[0].contains("hunter22"));

    // Enter is a no, also when there is piped input.
    wait("❯");
    type_in("echo piped | ai chat --with logs why\r");
    wait("[y/N]");
    type_in("\r");
    wait("second answer");
    let bodies = sent(&requests);
    assert!(bodies[0].contains("piped") && !bodies[0].contains("mysql"));

    // The question cannot be seen, so it is not asked.
    wait("❯");
    type_in("ai chat --with logs why 2>/dev/null\r");
    wait("third answer");
    assert!(!sent(&requests)[0].contains("mysql"));

    let _ = child.kill();
    let _ = child.wait();
}

// ----------------------------------------------------------------- topics --

#[test]
fn requests_are_read_from_a_reply() {
    let t = |s| aicontext::requested(s);
    assert_eq!(t("Just an answer"), None);
    assert_eq!(
        t("**ISH-REQUEST: logs, log:nginx.service**"),
        Some(vec![Topic::Logs, Topic::ServiceLog("nginx.service".into())])
    );
    assert_eq!(t("Sure.\nish-request: /etc/shadow"), Some(vec![]));
}

#[test]
fn connections_leave_out_password_settings_and_key_paths() {
    let shell = shell_for("http://unused");
    fs::write(
        shell.intentshell_home.join("connections.conf"),
        "[ssh.web]\nhost = web1\nkey = ~/.ssh/deploy\n[mine.x]\nhost = h\napi_thing = zzz\n\
         [redis.r]\nhost = r1\npassword_env = R_PW\n",
    )
    .unwrap();
    let text = aicontext::gather(&shell, &Topic::Connections).unwrap();
    assert!(text.contains("ssh.web host=web1"), "{text}");
    for hidden in [".ssh", "zzz", "R_PW", "password"] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
}

#[test]
fn a_password_in_a_file_is_removed_wherever_it_shows_up() {
    let shell = shell_for("http://unused");
    let home = &shell.intentshell_home;
    let pw = home.join("pw");
    fs::write(&pw, "correct-horse\n").unwrap();
    let _ = intentshell::sys::set_file_mode(&pw, 0o600);
    fs::write(
        home.join("connections.conf"),
        format!("[redis.r]\nhost = r\npassword_file = {}\n", pw.display()),
    )
    .unwrap();
    fs::write(home.join("logs/ish.log"), "x cmd=\"login correct-horse\"\n").unwrap();
    let text = aicontext::gather(&shell, &Topic::Logs).unwrap();
    assert_eq!(text, "x cmd=\"login ***\"");
}

#[test]
fn hidden_characters_cannot_make_the_preview_lie() {
    let shell = shell_for("http://unused");
    fs::write(
        shell.intentshell_home.join("logs/ish.log"),
        "a\u{1b}[2Jb\u{202e}c\u{200b}d\re </setup> f\n",
    )
    .unwrap();
    let text = aicontext::gather(&shell, &Topic::Logs).unwrap();
    assert_eq!(text, "a[2Jbcde <\\/setup> f");
}

#[test]
fn a_long_log_keeps_its_newest_lines() {
    let shell = shell_for("http://unused");
    let log: String = (0..5000)
        .map(|i| format!("line {i} {}\n", "x ".repeat(400)))
        .collect();
    fs::write(shell.intentshell_home.join("logs/ish.log"), log).unwrap();
    let text = aicontext::gather(&shell, &Topic::Logs).unwrap();
    assert!(text.contains("line 4999 ") && !text.contains("line 10 "));
    assert!(text.len() < 20_000, "{}", text.len());
}

#[cfg(unix)]
#[test]
fn the_services_module_supplies_services_and_their_logs() {
    use std::os::unix::fs::PermissionsExt;
    let mut shell = shell_for("http://unused");
    let ask_for = |shell: &Shell| aicontext::instructions(shell).contains("log:NAME");
    let log = Topic::ServiceLog("nginx".into());
    assert!(!ask_for(&shell));
    assert!(aicontext::gather(&shell, &log).is_err());

    let bin = shell.intentshell_home.join("svc.sh");
    fs::write(&bin, "#!/bin/sh\necho \"ran $* token=abc\"\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    shell.native_commands.insert("svc".into(), bin);
    assert!(ask_for(&shell));
    assert_eq!(
        aicontext::gather(&shell, &log).unwrap(),
        "ran svc logs nginx -n 50 token=***"
    );
    let text = aicontext::gather(&shell, &Topic::Services).unwrap();
    assert!(text.contains("ran svc failed") && text.contains("ran svc list --running"));
}

// ---------------------------------------------------------------- secrets --

#[test]
fn secrets_are_removed() {
    for (line, secret) in [
        ("PASSWORD=hunter2 run", "hunter2"),
        ("cmd=\"DB_PASS=hunter2 run\"", "hunter2"),
        ("PASSWORD=\"my pass phrase\" run", "phrase"),
        ("PASSWORD=ab'c d'ef run", "d'ef"),
        ("{\"password\": \"a, b\", \"user\": 1}", "a, b"),
        ("{\\\"password\\\":\\\"abcd\\\"}", "abcd"),
        ("password: hunter2", "hunter2"),
        ("password = hunter2", "hunter2"),
        ("tool --password hunter2 x", "hunter2"),
        ("tool --api-key=abc123 x", "abc123"),
        ("mysql -u root -phunter2 db", "hunter2"),
        ("sshpass -p hunter2 ssh h", "hunter2"),
        ("curl -u bob:hunter2 http://h", "hunter2"),
        ("curl --user 'bob:hun ter2' http://h", "ter2"),
        ("redis-cli -a hunter2 ping", "hunter2"),
        ("redis-cli auth bob hunter2", "hunter2"),
        ("requirepass hunter2", "hunter2"),
        ("CREATE USER x IDENTIFIED BY 'hunter2'", "hunter2"),
        ("ALTER ROLE x PASSWORD 'hunter2'", "hunter2"),
        ("postgres://app:p@ss/w@db/x", "ss/w"),
        ("Authorization: Basic Ym9iOnB3", "Ym9iOnB3"),
        ("curl -H 'Authorization: Bearer abc.def' h", "abc.def"),
        ("Cookie: a=1; session=zzz9", "zzz9"),
        ("bearer abc123", "abc123"),
        ("Server=h;Uid=a;Pwd=hunter2;", "hunter2"),
        ("GET /cb?code=1&access_token=abc123", "abc123"),
        ("echo sk-ant-api03-abcdefghijkl", "abcdefghijkl"),
        ("push ghp_abcdefghijklmnop1234", "abcdefghijklmnop1234"),
        ("id AKIAIOSFODNN7EXAMPLE", "IOSFODNN7"),
        ("x wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "K7MDENG"),
        ("MYSQL_PWD=hunter2 mysql", "hunter2"),
        ("mysql -p'hun ter2' db", "ter2"),
        ("mysql -p$ecret2 db", "ecret2"),
        ("x 0123456789abcdef0123456789abcdef", "0123456789abcdef"),
        (
            "a -----BEGIN RSA PRIVATE KEY-----\nMIIabc\nxyz\n-----END RSA PRIVATE KEY----- b",
            "MIIabc",
        ),
        ("-----BEGIN PRIVATE KEY-----\nMIIabc", "MIIabc"),
    ] {
        let out = scrub(line, &[]);
        assert!(!out.contains(secret), "{line} -> {out}");
        assert!(out.contains("***"), "{line} -> {out}");
        assert_eq!(scrub(&out, &[]), out, "not stable: {line}");
    }
}

#[test]
fn ordinary_text_is_left_alone() {
    for line in [
        "2026-12-24T08:39:12Z info ish[30842] user=alice: command status=0 cwd=\"/home/a\" cmd=\"echo hi\"",
        "Failed password for root from 10.0.0.1 port 22 ssh2",
        "PWD=/home/alice",
        "docker run -p 80:80 nginx",
        "curl -fsSL https://example.com:8080/install.sh",
        "git clone ssh://git@github.com/x/y.git",
        "nginx.service loaded active running A high performance web server",
        "/Users/alice/Code/OpenSource/IntentShell/target/release/ish",
        "Größe: 10 → fertig",
    ] {
        assert_eq!(scrub(line, &[]), line);
    }
}

#[test]
fn known_values_are_removed_longest_first() {
    let known = ["swordfish".to_string(), "swordfish-2".into(), "ab".into()];
    assert_eq!(scrub("x swordfish-2 swordfish ab", &known), "x *** *** ab");
}
