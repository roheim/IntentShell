//! Language-model access: provider settings (`ai.conf` and environment),
//! the request itself, and the text that comes back.
//!
//! `ai.conf` is read from the system config directory and then from
//! `$INTENTSHELL_HOME`; a session setting (`ai provider`, `ai model`) or an
//! `INTENTSHELL_LLM_*` variable wins over both. See `docs/src/ai.md`.
//!
//! API keys never appear on a command line: they reach `curl` on its stdin.

use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::connections::{expand_home, read_secret_file, run_secret_command};
use crate::shell::Shell;

pub const FILE_NAME: &str = "ai.conf";

/// Providers that can be chosen by name (`auto` and `offline` aside).
pub const PROVIDERS: [&str; 3] = ["openai", "anthropic", "ollama"];

const DEFAULT_TIMEOUT_SECS: u32 = 30;
/// Thinking models count their reasoning toward this, so keep it generous.
const ANTHROPIC_MAX_TOKENS: u32 = 4096;
const KEY_KEYS: [&str; 3] = ["key_env", "key_file", "key_command"];

pub fn default_model(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "claude-haiku-5-5",
        "ollama" => "qwen2.5-coder:7b",
        _ => "gpt-6-luna",
    }
}

fn default_url(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "https://api.anthropic.com/v1/messages",
        "ollama" => "http://127.0.0.1:11434",
        _ => "https://api.openai.com/v1/chat/completions",
    }
}

fn key_variable(provider: &str) -> Option<&'static str> {
    match provider {
        "openai" => Some("OPENAI_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        _ => None,
    }
}

// ------------------------------------------------------------- settings ----

/// The merged contents of the `ai.conf` files.
#[derive(Debug, Clone, Default)]
pub struct FileConfig {
    pub provider: Option<String>,
    pub timeout: Option<u32>,
    /// `(provider, key)` to value.
    values: std::collections::BTreeMap<(String, String), String>,
    /// The system and user paths, and whether each was read.
    pub files: Vec<(PathBuf, bool)>,
}

impl FileConfig {
    pub fn get(&self, provider: &str, key: &str) -> Option<&str> {
        self.values
            .get(&(provider.to_string(), key.to_string()))
            .map(String::as_str)
    }

    /// Apply one file's text on top of what is already there.
    pub fn merge(&mut self, text: &str, path: &Path) -> Result<(), String> {
        let mut section: Option<String> = None;
        let mut seen = std::collections::BTreeSet::new();
        for (i, raw) in text.lines().enumerate() {
            let fail = |m: String| format!("{}:{}: {m}", path.display(), i + 1);
            let line = raw.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(head) = line.strip_prefix('[') {
                let name = head
                    .strip_suffix(']')
                    .filter(|n| PROVIDERS.contains(n))
                    .ok_or_else(|| fail("expected [openai], [anthropic] or [ollama]".into()))?;
                section = Some(name.to_string());
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(fail("expected key = value".into()));
            };
            let (key, value) = (key.trim(), value.trim());
            if value.is_empty() {
                return Err(fail(format!("'{key}' has no value")));
            }
            if value.chars().any(char::is_control) {
                return Err(fail(format!("'{key}' has a control character")));
            }
            if matches!(key, "key" | "api_key") {
                return Err(fail(
                    "keys are not stored here; use key_env, key_file or key_command".into(),
                ));
            }
            let kind = if KEY_KEYS.contains(&key) { "key" } else { key };
            if !seen.insert((section.clone(), kind.to_string())) {
                return Err(fail(format!("'{kind}' is set twice")));
            }
            match (&section, key) {
                (None, "provider") => {
                    self.provider = Some(
                        known_provider(value)
                            .ok_or_else(|| fail(format!("unknown provider '{value}'")))?,
                    );
                }
                (None, "timeout") => {
                    self.timeout = Some(
                        value
                            .parse()
                            .ok()
                            .filter(|t| (1..=600).contains(t))
                            .ok_or_else(|| fail("timeout is 1 to 600 seconds".into()))?,
                    );
                }
                (Some(p), "model" | "url" | "key_env" | "key_file" | "key_command") => {
                    if kind == "key" {
                        // A nearer file's key source replaces the other one.
                        for k in KEY_KEYS {
                            self.values.remove(&(p.clone(), k.to_string()));
                        }
                    }
                    self.values
                        .insert((p.clone(), key.to_string()), value.to_string());
                }
                _ => return Err(fail(format!("unknown setting '{key}' here"))),
            }
        }
        Ok(())
    }
}

/// The canonical name of a provider setting, or `None` if it is not one.
pub fn known_provider(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    (PROVIDERS.contains(&name.as_str()) || name == "auto" || name == "offline").then_some(name)
}

/// Read the system and user files. Missing files are fine.
pub fn load_config(system_dir: Option<&Path>, ish_home: &Path) -> Result<FileConfig, String> {
    let mut out = FileConfig::default();
    let system = system_dir.map(|d| d.join(FILE_NAME));
    for path in system.into_iter().chain([ish_home.join(FILE_NAME)]) {
        let read = match std::fs::read_to_string(&path) {
            Ok(text) => {
                // It can name a command to run, so others must not write it.
                if std::fs::metadata(&path)
                    .ok()
                    .and_then(|m| crate::sys::file_mode(&m))
                    .is_some_and(|mode| mode & 0o002 != 0)
                {
                    return Err(format!(
                        "{} is world-writable; refusing to read it",
                        path.display()
                    ));
                }
                out.merge(&text, &path)?;
                true
            }
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        out.files.push((path, read));
    }
    Ok(out)
}

/// The template `ai setup` writes.
pub fn template(provider: &str) -> String {
    let mut text = format!(
        "# AI settings for ish. See `man ish-intent` or the book page \"Using AI\".\n\
         # Never put an API key in this file: point to it instead.\n\
         provider = {provider}\n\
         # timeout = 30\n"
    );
    for p in PROVIDERS {
        let on = if p == provider { "" } else { "# " };
        text.push_str(&format!("\n{on}[{p}]\n# model = {}\n", default_model(p)));
        match key_variable(p) {
            Some(_) => text.push_str(&format!(
                "# key_file = ~/.intentshell/{p}.key\n\
                 # key_command = security find-generic-password -s ish-{p} -w\n"
            )),
            None => text.push_str("# url = http://127.0.0.1:11434\n"),
        }
    }
    text
}

// ----------------------------------------------------------- resolution ----

/// Where the API key comes from. The key itself is read only for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    None,
    Env(String),
    File(String),
    Command(String),
}

impl KeySource {
    fn read(&self) -> Result<Option<String>, String> {
        let key = match self {
            KeySource::None => return Ok(None),
            KeySource::Env(v) => env::var(v).map_err(|_| format!("{v} is not set"))?,
            KeySource::File(f) => read_secret_file("key_file", &expand_home(f))?,
            KeySource::Command(c) => {
                run_secret_command(c).map_err(|e| format!("key_command: {e}"))?
            }
        };
        let key = key.trim().to_string();
        if key.is_empty() || key.chars().any(char::is_control) {
            return Err("the API key is empty or has a control character".to_string());
        }
        Ok(Some(key))
    }

    pub fn describe(&self) -> String {
        match self {
            KeySource::None => "none".to_string(),
            KeySource::Env(v) => format!("${v}"),
            KeySource::File(f) => format!("file {f}"),
            KeySource::Command(c) => {
                format!("command {}", c.split_whitespace().next().unwrap_or(""))
            }
        }
    }
}

/// What a request would use right now.
#[derive(Debug, Clone)]
pub struct Resolved {
    /// `offline`, `openai`, `custom`, `anthropic` or `ollama`.
    pub name: String,
    pub model: String,
    pub url: String,
    pub key: KeySource,
    pub timeout: u32,
    /// Why the provider is `offline`.
    pub reason: String,
    pub files: Vec<(PathBuf, bool)>,
}

fn env_set(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

fn key_source(cfg: &FileConfig, provider: &str) -> KeySource {
    // A key named in ai.conf beats the usual variable, so that a key meant for
    // one server is never replaced by another service's.
    if let Some(f) = cfg.get(provider, "key_file") {
        KeySource::File(f.to_string())
    } else if let Some(c) = cfg.get(provider, "key_command") {
        KeySource::Command(c.to_string())
    } else if let Some(v) = cfg.get(provider, "key_env") {
        match env_set(v) {
            Some(_) => KeySource::Env(v.to_string()),
            None => KeySource::None,
        }
    } else {
        match key_variable(provider).filter(|v| env_set(v).is_some()) {
            Some(v) => KeySource::Env(v.to_string()),
            None => KeySource::None,
        }
    }
}

/// Decide the provider, model, endpoint and key source. Runs no commands.
pub fn resolve(shell: &Shell) -> Result<Resolved, String> {
    let session = shell.config.llm_provider.to_ascii_lowercase();
    if session == "offline" {
        return Ok(offline(Vec::new(), "offline was chosen"));
    }
    let cfg = load_config(shell.system_dir.as_deref(), &shell.intentshell_home)?;
    let chosen = match session.as_str() {
        p if PROVIDERS.contains(&p) => session.clone(),
        _ => cfg.provider.clone().unwrap_or_else(|| "auto".to_string()),
    };
    let custom_url = |p: &str| -> Option<String> {
        let env_url = (p == "openai")
            .then(|| shell.config.llm_url.clone())
            .flatten();
        env_url.or_else(|| cfg.get(p, "url").map(str::to_string))
    };
    let ollama_host = env_set("OLLAMA_HOST");

    let provider = match chosen.as_str() {
        "offline" => return Ok(offline(cfg.files, "offline was chosen")),
        "auto" => {
            if custom_url("openai").is_some() || key_source(&cfg, "openai") != KeySource::None {
                "openai"
            } else if key_source(&cfg, "anthropic") != KeySource::None {
                "anthropic"
            } else if ollama_host.is_some()
                || cfg.get("ollama", "url").is_some()
                || cfg.get("ollama", "model").is_some()
            {
                "ollama"
            } else {
                return Ok(offline(cfg.files, "no provider is configured"));
            }
        }
        p => p,
    }
    .to_string();

    let custom = custom_url(&provider);
    let key = key_source(&cfg, &provider);
    let needs_key = match provider.as_str() {
        "openai" => custom.is_none(),
        "anthropic" => true,
        _ => false,
    };
    if needs_key && key == KeySource::None {
        let var = cfg
            .get(&provider, "key_env")
            .or(key_variable(&provider))
            .unwrap_or_default();
        let reason = format!("{var} is not set");
        return Ok(offline(cfg.files, &reason));
    }

    let url = if provider == "ollama" {
        let base = ollama_host
            .or(custom.clone())
            .unwrap_or_else(|| default_url("ollama").to_string());
        let base = if base.contains("://") {
            base
        } else {
            format!("http://{base}")
        };
        format!("{}/api/chat", base.trim_end_matches('/'))
    } else {
        custom
            .clone()
            .unwrap_or_else(|| default_url(&provider).to_string())
    };
    let model = shell
        .config
        .llm_model
        .clone()
        .or_else(|| cfg.get(&provider, "model").map(str::to_string))
        .unwrap_or_else(|| default_model(&provider).to_string());
    let name = if provider == "openai" && custom.is_some() {
        "custom".to_string()
    } else {
        provider
    };
    Ok(Resolved {
        name,
        model,
        url,
        key,
        timeout: cfg.timeout.unwrap_or(DEFAULT_TIMEOUT_SECS),
        reason: String::new(),
        files: cfg.files,
    })
}

fn offline(files: Vec<(PathBuf, bool)>, reason: &str) -> Resolved {
    Resolved {
        name: "offline".to_string(),
        model: String::new(),
        url: String::new(),
        key: KeySource::None,
        timeout: DEFAULT_TIMEOUT_SECS,
        reason: reason.to_string(),
        files,
    }
}

#[derive(Debug, Clone)]
pub struct ProviderStatus {
    pub active: String,
    pub details: String,
}

pub fn provider_status(shell: &Shell) -> ProviderStatus {
    match resolve(shell) {
        Ok(r) if r.name == "offline" => ProviderStatus {
            active: r.name,
            details: format!(
                "Offline planner, no network calls ({}; see `ai setup`)",
                r.reason
            ),
        },
        Ok(r) => ProviderStatus {
            details: format!("model {}, key {}, {}", r.model, r.key.describe(), r.url),
            active: r.name,
        },
        Err(e) => ProviderStatus {
            active: "offline".to_string(),
            details: e,
        },
    }
}

// -------------------------------------------------------------- request ----

/// One turn of a conversation.
#[derive(Debug, Clone)]
pub struct Message {
    /// True for the model's own earlier replies.
    pub assistant: bool,
    pub content: String,
}

impl Message {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            assistant: false,
            content: content.into(),
        }
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            assistant: true,
            content: content.into(),
        }
    }
}

/// Send `messages` to the resolved provider and return the reply's text.
pub fn complete(to: &Resolved, system: &str, messages: &[Message]) -> Result<String, String> {
    if to.name == "offline" {
        return Err(format!(
            "no AI provider: {} (run `ai setup`, then `ai status`)",
            to.reason
        ));
    }
    let mut turns: Vec<serde_json::Value> = messages
        .iter()
        .map(|m| {
            let role = if m.assistant { "assistant" } else { "user" };
            serde_json::json!({"role": role, "content": m.content})
        })
        .collect();
    let key = to.key.read()?;
    let mut headers = Vec::new();
    let body = if to.name == "anthropic" {
        if let Some(k) = &key {
            headers.push(format!("x-api-key: {k}"));
        }
        headers.push("anthropic-version: 2023-06-01".to_string());
        serde_json::json!({
            "model": to.model,
            "max_tokens": ANTHROPIC_MAX_TOKENS,
            "system": system,
            "messages": turns,
        })
    } else {
        if let Some(k) = &key {
            headers.push(format!("Authorization: Bearer {k}"));
        }
        turns.insert(0, serde_json::json!({"role": "system", "content": system}));
        // No temperature or token limit: several current models reject them.
        serde_json::json!({"model": to.model, "stream": false, "messages": turns})
    };
    let payload = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let raw = crate::http::post_json(&to.url, &headers, &payload, to.timeout)?;
    reply_text(&raw)
}

/// The text of a reply in the OpenAI, Anthropic or Ollama shape.
pub fn reply_text(raw: &[u8]) -> Result<String, String> {
    let resp: serde_json::Value = serde_json::from_slice(raw).map_err(|_| {
        let text = sanitize(&String::from_utf8_lossy(raw));
        let start: String = text.trim().chars().take(200).collect();
        format!("the server did not answer with JSON: {start}")
    })?;
    if let Some(err) = resp.get("error").filter(|e| !e.is_null()) {
        let msg = err
            .get("message")
            .and_then(|m| m.as_str())
            .or_else(|| err.as_str())
            .unwrap_or("unknown error");
        return Err(sanitize(msg));
    }
    let direct = resp
        .pointer("/choices/0/message/content")
        .or_else(|| resp.pointer("/message/content"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    // Anthropic returns typed blocks, and thinking blocks can come first.
    let blocks = || {
        let text: String = resp
            .get("content")?
            .as_array()?
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect();
        (!text.is_empty()).then_some(text)
    };
    direct
        .or_else(blocks)
        .ok_or_else(|| "the reply has no text".to_string())
}

/// Drop control characters (terminal escape sequences among them), keeping
/// newlines and tabs: a model's reply must not be able to rewrite the screen.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect()
}
