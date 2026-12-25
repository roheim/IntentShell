//! Runs a native module in `ish` with fake system tools in front of the real
//! ones, so that tests need neither the tools nor root, and change nothing.
#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Toolbox {
    pub dir: PathBuf,
    module: &'static str,
    env: Vec<(String, String)>,
}

impl Toolbox {
    /// `bin` is the module's compiled program; `tag` keeps tests apart.
    pub fn new(module: &'static str, bin: &str, tag: &str) -> Toolbox {
        let dir = std::env::temp_dir().join(format!("ish-{module}-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = dir.join("ish/modules").join(module);
        std::fs::create_dir_all(&m).unwrap();
        for d in ["bin", "home", "work"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        // A link, not a copy: running a just-copied binary can fail with "Text file busy".
        std::os::unix::fs::symlink(bin, m.join("module.bin")).unwrap();
        let t = Toolbox {
            dir,
            module,
            env: vec![],
        };
        // Not root, and a sudo that only notes it was used.
        t.tool("id", "echo 1000")
            .tool("sudo", "echo \"sudo $*\" >> \"$CALLS\"\nexec \"$@\"")
    }

    /// Add a fake tool: the body of a shell script.
    pub fn tool(self, name: &str, body: &str) -> Toolbox {
        let p = self.dir.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    pub fn env(mut self, k: &str, v: &str) -> Toolbox {
        self.env.push((k.into(), v.into()));
        self
    }

    pub fn path(&self, p: &str) -> PathBuf {
        self.dir.join(p)
    }

    /// Write a file below the test's directory, with its parents.
    pub fn file(&self, p: &str, text: &str) -> PathBuf {
        let f = self.dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, text).unwrap();
        f
    }

    /// Run a script with the module loaded; both output streams and the status.
    pub fn run(&self, script: &str) -> (String, i32) {
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .arg("-c")
            .arg(format!("module load {}\n{script}", self.module))
            .current_dir(self.dir.join("work"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.dir.join("bin").display()),
            )
            .env("INTENTSHELL_HOME", self.dir.join("ish"))
            .env("HOME", self.dir.join("home"))
            .env("CALLS", self.dir.join("calls.log"))
            .env("BOX", &self.dir)
            .env("NO_COLOR", "1")
            .env_remove("SSH_CONNECTION")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("CARGO_HOME")
            .envs(self.env.iter().cloned())
            .stdin(Stdio::null())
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
    }

    /// What the fake tools noted down in `$CALLS`.
    pub fn calls(&self) -> String {
        read(&self.dir.join("calls.log"))
    }
}

impl Drop for Toolbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}
