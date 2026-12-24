//! Databases over SSH: a named connection with `via = NAME` is reached through
//! an `ssh -L` tunnel that lives as long as the command using it.
//! See `docs/src/connections.md`.

use std::io::{BufRead, BufReader, Read};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::connections::{expand_home, Connection, Connections, Setting};

/// The variable that tells a module its server is at the far end of a tunnel,
/// so that it leaves the service of this machine alone. Holds the SSH name.
pub const VIA_VAR: &str = "ISH_CONNECTION_VIA";

const LOCAL: &str = "127.0.0.1";
/// Printed by ssh's `LocalCommand` once it is logged in and forwarding.
const READY: &str = "ish-tunnel-ready";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// What `ssh` is given for a named SSH connection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshTarget {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<String>,
    pub key: Option<String>,
    pub jump: Option<String>,
}

/// Look `name` up among the SSH connections. The user's own connection wins
/// over `~/.ssh/config` (`in_ssh_config` says whether it has the name), which
/// wins over a system-wide connection. `None` leaves the name to `ssh`.
pub fn ssh_target(
    all: &Connections,
    name: &str,
    in_ssh_config: impl FnOnce() -> bool,
) -> Result<Option<SshTarget>, String> {
    let Some(c) = all.find("ssh", name) else {
        return Ok(None);
    };
    if !c.user_defined && in_ssh_config() {
        return Ok(None);
    }
    let get = |k: &str| c.get(k).map(String::from);
    Ok(Some(SshTarget {
        host: get("host").ok_or_else(|| format!("ssh.{name} has no host"))?,
        user: get("user"),
        port: get("port"),
        key: c.get("key").map(|k| expand_home(k).display().to_string()),
        jump: get("jump"),
    }))
}

/// Where the `ssh` module and the tunnels find their program and files.
pub struct SshSettings {
    pub program: String,
    /// `SSHX_DIR`, when it replaces `~/.ssh`.
    pub dir: Option<PathBuf>,
}

impl SshSettings {
    fn config(&self) -> PathBuf {
        self.dir
            .clone()
            .unwrap_or_else(|| expand_home("~/.ssh"))
            .join("config")
    }
}

/// Is `name` written out on a `Host` line?
fn has_host(config: &Path, name: &str) -> bool {
    let text = std::fs::read_to_string(config).unwrap_or_default();
    text.lines().any(|l| {
        let mut words = l
            .split(|c: char| c.is_whitespace() || c == '=')
            .filter(|w| !w.is_empty());
        words.next().is_some_and(|k| k.eq_ignore_ascii_case("host"))
            && words.any(|p| p.trim_matches('"') == name)
    })
}

/// A running tunnel. Dropping it closes it.
#[derive(Debug)]
pub struct Tunnel {
    child: Child,
    /// What ssh wrote to stderr, once it has ended.
    messages: Receiver<String>,
    name: String,
}

impl Tunnel {
    /// Point `conn` at a new tunnel, if it has a `via`. The type's default port
    /// is used when it names none. With `keeps_host` the module has a separate
    /// variable for the address (`hostaddr`), so the host name stays as it is.
    pub fn open(
        all: &Connections,
        conn: &mut Connection,
        keeps_host: bool,
        ssh: &SshSettings,
    ) -> Result<Option<Tunnel>, String> {
        let Some(via) = conn.keys.get("via").cloned() else {
            return Ok(None);
        };
        let id = format!("{}.{}", conn.kind, conn.name);
        if conn.get("socket").is_some() {
            return Err(format!("{id}: 'via' cannot be used with 'socket'"));
        }
        let host = conn.get("host").unwrap_or("localhost").to_string();
        if host.contains(['/', ',']) || host.contains(char::is_whitespace) {
            return Err(format!("{id}: 'via' needs one host name, not '{host}'"));
        }
        let port = conn
            .get("port")
            .or(default_port(&conn.kind))
            .ok_or_else(|| format!("{id}: 'via' needs a port"))?
            .to_string();

        let mut command = Command::new(&ssh.program);
        let config = ssh.config();
        if ssh.dir.is_some() && config.exists() {
            command.arg("-F").arg(&config);
        }
        let name = &via.value;
        let target = ssh_target(all, name, || has_host(&config, name))?.unwrap_or(SshTarget {
            host: name.clone(),
            ..SshTarget::default()
        });
        for (flag, value) in [
            ("-l", &target.user),
            ("-p", &target.port),
            ("-i", &target.key),
            ("-J", &target.jump),
        ] {
            if let Some(v) = value {
                command.arg(flag).arg(v);
            }
        }
        // A shared master connection would keep the forwarding after we are done.
        for option in [
            "BatchMode=yes",
            "ConnectTimeout=10",
            "ControlMaster=no",
            "ControlPath=none",
            "ExitOnForwardFailure=yes",
            "PermitLocalCommand=yes",
        ] {
            command.arg("-o").arg(option);
        }
        command.arg("-o").arg(format!("LocalCommand=echo {READY}"));
        let local = free_port().map_err(|e| format!("no free local port: {e}"))?;
        let far = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        command
            .args(["-N", "-L", &format!("{LOCAL}:{local}:{far}:{port}")])
            .arg(&target.host);
        let tunnel = Tunnel::start(command, name)?;

        let mut set = |key: &str, value: String| {
            let setting = Setting {
                value,
                ..via.clone()
            };
            conn.keys.insert(key.to_string(), setting);
        };
        if keeps_host {
            set("host", host);
            set("hostaddr", LOCAL.to_string());
        } else {
            set("host", LOCAL.to_string());
        }
        set("port", local.to_string());
        Ok(Some(tunnel))
    }

    /// Run ssh and wait until it is logged in and forwarding.
    fn start(mut command: Command, name: &str) -> Result<Tunnel, String> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::sys::keep_through_ctrl_c(&mut command);
        let mut child = command.spawn().map_err(|e| {
            format!(
                "cannot run {}: {e}",
                command.get_program().to_string_lossy()
            )
        })?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let (said, messages) = channel();
        if let Some(mut pipe) = stderr {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                let _ = said.send(String::from_utf8_lossy(&bytes).into_owned());
            });
        }
        let mut tunnel = Tunnel {
            child,
            messages,
            name: name.to_string(),
        };
        let (tx, rx) = channel();
        if let Some(pipe) = stdout {
            std::thread::spawn(move || {
                let mut lines = BufReader::new(pipe).lines().map_while(Result::ok);
                if lines.any(|l| l.trim() == READY) {
                    let _ = tx.send(());
                }
                // Keep the pipe open, so that nothing ssh runs is cut off.
                lines.for_each(drop);
            });
        }
        let reason = match rx.recv_timeout(CONNECT_TIMEOUT) {
            Ok(()) => return Ok(tunnel),
            Err(RecvTimeoutError::Timeout) => "timed out\n".to_string(),
            Err(RecvTimeoutError::Disconnected) => String::new(),
        } + &tunnel.stop();
        Err(format!(
            "no SSH tunnel through '{name}': {}\n(it cannot ask questions; `sshx connect {name}` shows what is missing, such as a key in ssh-agent)",
            reason.trim_end()
        ))
    }

    /// End ssh and return what it had to say.
    fn stop(&mut self) -> String {
        // Asked nicely, ssh also ends the program it uses for a jump host.
        crate::sys::terminate(&mut self.child);
        let start = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) && start.elapsed() < STOP_TIMEOUT {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.messages.recv_timeout(STOP_TIMEOUT).unwrap_or_default()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        // The module only sees a closed connection; ssh knows why.
        let messages = self.stop();
        let mut refused: Vec<&str> = messages
            .lines()
            .filter(|l| l.contains("open failed"))
            .map(|l| l.split_once("open failed: ").map_or(l, |(_, why)| why))
            .collect();
        refused.dedup();
        for why in refused {
            errln!(
                "intentshell: '{}' could not reach the database: {}",
                self.name,
                why.trim()
            );
        }
    }
}

fn default_port(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "postgres" => "5432",
        "mysql" => "3306",
        "mongodb" => "27017",
        "redis" => "6379",
        _ => return None,
    })
}

/// A port nothing listens on right now. If another program takes it first, ssh
/// fails to forward it and the command does not run.
fn free_port() -> std::io::Result<u16> {
    Ok(TcpListener::bind((LOCAL, 0))?.local_addr()?.port())
}
