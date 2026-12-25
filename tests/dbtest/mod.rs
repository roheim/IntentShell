//! Helpers for the database module tests (`postgres_module_tests.rs`,
//! `mysql_module_tests.rs`): a scratch directory, executable stub scripts and a
//! runner for the module binary. Nothing here touches a real database, service,
//! sudo or the machine's own configuration.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub struct Scratch {
    pub dir: PathBuf,
}

impl Scratch {
    pub fn new(tag: &str) -> Scratch {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("ish-dbtest-{}-{tag}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Scratch { dir }
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    pub fn write(&self, name: &str, content: &str) -> PathBuf {
        let p = self.path(name);
        fs::write(&p, content).unwrap();
        p
    }
    pub fn script(&self, name: &str, content: &str) -> PathBuf {
        // Written by another program: a file this process has open for writing
        // can be inherited by a program that a parallel test starts just then,
        // and running it fails with "Text file busy".
        let p = self.path(name);
        let mut writer = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(&p)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = writer.stdin.take().unwrap();
        std::io::Write::write_all(&mut stdin, content.as_bytes()).unwrap();
        drop(stdin);
        assert!(writer.wait().unwrap().success());
        p
    }
    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap_or_default()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Run {
    pub fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

/// Run `bin` with `args` and `env`, in an otherwise clean environment.
pub fn run(bin: &str, args: &[&str], env: &[(&str, String)], stdin: Option<&str>) -> Run {
    let mut c = Command::new(bin);
    c.args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", std::env::temp_dir())
        .env("NO_COLOR", "1");
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match stdin {
        Some(_) => c.stdin(Stdio::piped()).spawn().unwrap(),
        None => c.stdin(Stdio::null()).spawn().unwrap(),
    };
    if let Some(s) = stdin {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    }
    let o = child.wait_with_output().unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).to_string(),
        err: String::from_utf8_lossy(&o.stderr).to_string(),
    }
}

pub fn exists(p: &Path) -> bool {
    p.exists()
}
