//! AI provider settings, `ai chat`, and the request sent to a fake provider.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};

use intentshell::ai;
use intentshell::exec::{capture_command_output, eval_script};
use intentshell::intent::plan_intent;
use intentshell::shell::Shell;

fn temp_home() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "ish-ai-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// A shell that reads only the given `ai.conf`, whatever the environment says.
fn shell_with(conf: &str) -> Shell {
    let home = temp_home();
    if !conf.is_empty() {
        fs::write(home.join(ai::FILE_NAME), conf).unwrap();
    }
    let mut shell = Shell::new(false);
    shell.intentshell_home = home;
    shell.system_dir = None;
    shell.config.llm_provider = "auto".into();
    shell.config.llm_model = None;
    shell.config.llm_url = None;
    shell
}

/// Answer every request with `body`; hands back each request's head and body.
fn fake_server(body: &'static str) -> (String, Receiver<(String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if lower.starts_with("expect:") {
                    stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
                }
                head.push_str(&line);
            }
            let mut sent = vec![0; length];
            reader.read_exact(&mut sent).unwrap();
            let _ = tx.send((head, String::from_utf8(sent).unwrap()));
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    (url, rx)
}

fn ollama_shell(url: &str) -> Shell {
    // OLLAMA_HOST would win over the url in the file.
    std::env::remove_var("OLLAMA_HOST");
    shell_with(&format!(
        "provider = ollama\n[ollama]\nurl = {url}\nmodel = tiny\n"
    ))
}

const OLLAMA_HI: &str = r#"{"message":{"role":"assistant","content":"hi \u001b[2Jthere\n"}}"#;

#[test]
fn chat_prints_the_reply_without_escape_sequences() {
    let (url, requests) = fake_server(OLLAMA_HI);
    let mut shell = ollama_shell(&url);
    let out = capture_command_output(&mut shell, "ai chat say hello");
    assert_eq!(out, "hi [2Jthere\n");
    let (head, body) = requests.recv().unwrap();
    assert!(head.starts_with("POST /api/chat "), "{head}");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["model"], "tiny");
    assert_eq!(body["messages"][1]["content"], "say hello");
}

#[test]
fn chat_sends_piped_and_redirected_input() {
    let (url, requests) = fake_server(OLLAMA_HI);
    let mut shell = ollama_shell(&url);
    let log = shell.intentshell_home.join("build.log");
    fs::write(&log, "error: \"quoted\" \\ slash\n").unwrap();
    for line in [
        format!("cat {} | ai chat why", log.display()),
        format!("ai chat why < {}", log.display()),
    ] {
        capture_command_output(&mut shell, &line);
        let (_, body) = requests.recv().unwrap();
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body["messages"][1]["content"],
            "why\n\n<input>\nerror: \"quoted\" \\ slash\n\n</input>"
        );
    }
}

#[test]
fn key_from_a_private_file_reaches_anthropic_and_blocks_are_read_by_type() {
    let reply = r#"{"content":[{"type":"thinking","thinking":""},{"type":"text","text":"ok"}]}"#;
    let (url, requests) = fake_server(reply);
    let mut shell = shell_with("");
    let key = shell.intentshell_home.join("key");
    fs::write(&key, "sk-secret\n").unwrap();
    let _ = intentshell::sys::set_file_mode(&key, 0o600);
    fs::write(
        shell.intentshell_home.join(ai::FILE_NAME),
        format!(
            "provider = anthropic\n[anthropic]\nurl = {url}/v1/messages\nkey_file = {}\n",
            key.display()
        ),
    )
    .unwrap();
    assert_eq!(capture_command_output(&mut shell, "ai chat hi"), "ok\n");
    let (head, body) = requests.recv().unwrap();
    assert!(head.to_ascii_lowercase().contains("x-api-key: sk-secret"));
    assert!(!body.contains("sk-secret"));
    assert!(body.contains(ai::provider("anthropic").unwrap().model));
}

#[test]
fn planner_uses_the_provider_and_rejects_control_characters() {
    let good = r#"{"message":{"content":"{\"command\":\"echo planned\",\"explanation\":\"x\"}"}}"#;
    let (url, _r) = fake_server(good);
    let shell = ollama_shell(&url);
    let plan = plan_intent(&shell, "anything at all").unwrap();
    assert_eq!(
        (plan.command.as_str(), plan.source.as_str()),
        ("echo planned", "ollama")
    );

    let bad = r#"{"message":{"content":"{\"command\":\"rm -rf x\\rls\"}"}}"#;
    let (url, _r) = fake_server(bad);
    let shell = ollama_shell(&url);
    let plan = plan_intent(&shell, "undo").unwrap();
    assert_eq!(plan.source, "offline");
}

#[test]
fn errors_from_the_provider_fail_the_command() {
    let (url, _r) = fake_server(r#"{"error":{"message":"model not found"}}"#);
    let mut shell = ollama_shell(&url);
    assert_eq!(eval_script(&mut shell, "ai chat hi"), 1);
    assert_eq!(eval_script(&mut shell, "ai test"), 1);
}

#[test]
fn offline_chat_and_unknown_provider_fail() {
    let mut shell = shell_with("provider = offline\n");
    assert_eq!(eval_script(&mut shell, "ai chat hi"), 1);
    assert_eq!(eval_script(&mut shell, "ai provider olama"), 1);
    assert_eq!(shell.config.llm_provider, "auto");
}

#[test]
fn config_files_are_merged_and_checked() {
    let path = PathBuf::from("ai.conf");
    let mut cfg = ai::FileConfig::default();
    cfg.merge("provider = openai\n[openai]\nkey_command = a b\n", &path)
        .unwrap();
    cfg.merge("[openai]\nkey_env = MINE\nmodel = m\n", &path)
        .unwrap();
    assert_eq!(cfg.get("openai", "key_env"), Some("MINE"));
    assert_eq!(cfg.get("openai", "key_command"), None);
    assert_eq!(cfg.provider.as_deref(), Some("openai"));
    for bad in [
        "[openai]\nkey = sk-1\n",
        "[gemnii]\n",
        "provider = nope\n",
        "model = m\n",
        "timeout = 0\n",
        "[openai]\nkey_env = A\nkey_file = b\n",
    ] {
        assert!(
            ai::FileConfig::default().merge(bad, &path).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn setup_writes_a_file_that_loads_and_never_overwrites() {
    for name in [
        "auto",
        "openai",
        "anthropic",
        "gemini",
        "kimi",
        "deepseek",
        "ollama",
        "offline",
    ] {
        let mut shell = shell_with("");
        assert_eq!(eval_script(&mut shell, &format!("ai setup {name}")), 0);
        let cfg = ai::load_config(None, &shell.intentshell_home).unwrap();
        assert_eq!(cfg.provider.as_deref(), Some(name));
        assert_eq!(eval_script(&mut shell, "ai setup"), 1);
    }
}

#[test]
fn openai_style_providers_send_their_own_key_to_their_own_endpoint() {
    let reply = r#"{"choices":[{"message":{"reasoning_content":"hm","content":"ok"}}]}"#;
    for name in ["gemini", "kimi", "deepseek"] {
        let (url, requests) = fake_server(reply);
        let mut shell = shell_with("");
        let key = shell.intentshell_home.join("key");
        fs::write(&key, format!("sk-{name}")).unwrap();
        let _ = intentshell::sys::set_file_mode(&key, 0o600);
        // No provider line: `auto` must find the one that is configured.
        let conf = format!("[{name}]\nkey_file = {}\n", key.display());
        let conf_path = shell.intentshell_home.join(ai::FILE_NAME);
        fs::write(&conf_path, &conf).unwrap();
        let to = ai::resolve(&shell).unwrap();
        let p = ai::provider(name).unwrap();
        assert_eq!((to.name.as_str(), to.model.as_str()), (name, p.model));
        assert!(to.url.starts_with("https://") && to.url.ends_with("/chat/completions"));

        fs::write(&conf_path, format!("{conf}url = {url}/x\n")).unwrap();
        assert_eq!(capture_command_output(&mut shell, "ai chat hi"), "ok\n");
        let (head, body) = requests.recv().unwrap();
        assert!(
            head.contains(&format!("Authorization: Bearer sk-{name}")),
            "{head}"
        );
        assert!(body.contains(p.model));
    }
}

#[test]
fn familiar_names_choose_the_provider() {
    let mut shell = shell_with("provider = ChatGPT\n[chatgpt]\nmodel = m\n");
    let cfg = ai::load_config(None, &shell.intentshell_home).unwrap();
    assert_eq!(cfg.provider.as_deref(), Some("openai"));
    assert_eq!(cfg.get("openai", "model"), Some("m"));
    assert_eq!(eval_script(&mut shell, "ai provider moonshot"), 0);
    assert_eq!(shell.config.llm_provider, "kimi");
}

#[test]
fn gemini_errors_come_in_an_array() {
    let raw = br#"[{"error":{"code":400,"message":"Please pass a valid API key"}}]"#;
    assert_eq!(
        ai::reply_text(raw).unwrap_err(),
        "Please pass a valid API key"
    );
}
