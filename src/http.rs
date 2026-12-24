//! Minimal HTTPS JSON POST used by the live LLM providers.
//!
//! IntentShell has no TLS stack of its own, so this delegates to the system
//! `curl`, which ships with macOS, every mainstream Linux distribution and
//! Windows 10 (1803) and later as `curl.exe`.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn curl_program() -> &'static str {
    // Plain `curl` on Windows can resolve to the PowerShell alias for
    // Invoke-WebRequest in some shells; `curl.exe` is always the real tool.
    if cfg!(windows) {
        "curl.exe"
    } else {
        "curl"
    }
}

/// POST `body` as JSON to `url` with extra `headers` ("Name: value") and
/// return the raw response body.
///
/// The URL and headers (which carry API keys) go to `curl` as a config on its
/// stdin, never on the command line where other users could see them. The body
/// goes through a private temporary file.
pub fn post_json(
    url: &str,
    headers: &[String],
    body: &[u8],
    timeout_secs: u32,
) -> Result<Vec<u8>, String> {
    let body_file = TempBody::create(body)?;
    let mut config = format!("url = {}\n", quoted(url));
    config.push_str("header = \"Content-Type: application/json\"\n");
    for h in headers {
        config.push_str(&format!("header = {}\n", quoted(h)));
    }
    let data = format!("@{}", body_file.0.display());
    config.push_str(&format!("data-binary = {}\n", quoted(&data)));
    if is_loopback(url) {
        // A local model server must not be reached through a proxy.
        config.push_str("noproxy = \"*\"\n");
    }

    let mut cmd = Command::new(curl_program());
    cmd.args(["-sS", "--max-time", &timeout_secs.to_string(), "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Ctrl+C cancels a slow request; the shell itself ignores it.
    crate::sys::restore_sigint_in_child(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| {
        format!(
            "failed to invoke {} (is curl installed?): {e}",
            curl_program()
        )
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(config.as_bytes());
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(output.stdout)
}

/// A value in curl's config-file quoting.
fn quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_loopback(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    };
    host == "localhost" || host == "::1" || host.starts_with("127.")
}

/// The request body on disk, readable by its owner, removed when dropped.
struct TempBody(PathBuf);

impl TempBody {
    fn create(body: &[u8]) -> Result<TempBody, String> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "ish-ai-{}-{}-{nanos}.json",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let fail = |e: std::io::Error| format!("request file {}: {e}", path.display());
        // `create_new` refuses a path someone else planted.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(fail)?;
        let guard = TempBody(path.clone());
        crate::sys::set_file_mode(&path, 0o600).map_err(fail)?;
        file.write_all(body).map_err(fail)?;
        Ok(guard)
    }
}

impl Drop for TempBody {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
