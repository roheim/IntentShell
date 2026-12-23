//! Minimal HTTPS JSON POST used by the live LLM providers.
//!
//! IntentShell has no TLS stack of its own, so this delegates to the system
//! `curl`, which ships with macOS, every mainstream Linux distribution and
//! Windows 10 (1803) and later as `curl.exe`.

use std::io::Write;
use std::process::{Command, Stdio};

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
pub fn post_json(
    url: &str,
    headers: &[String],
    body: &[u8],
    timeout_secs: u32,
) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(curl_program());
    cmd.args([
        "-sS",
        "--max-time",
        &timeout_secs.to_string(),
        "-X",
        "POST",
        url,
        "-H",
        "Content-Type: application/json",
    ]);
    for h in headers {
        cmd.args(["-H", h]);
    }
    cmd.args(["--data-binary", "@-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        format!(
            "failed to invoke {} (is curl installed?): {e}",
            curl_program()
        )
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body);
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).to_string());
    }
    Ok(output.stdout)
}
