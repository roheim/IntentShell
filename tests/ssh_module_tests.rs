//! The native `ssh` module (`modules/ssh`, command `sshx`), run through the real
//! shell against fake `ssh`, `ssh-keygen` and `ssh-copy-id` scripts, so no test
//! needs OpenSSH installed or touches the real `~/.ssh`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Env {
    root: PathBuf,
}

impl Env {
    fn new(tag: &str) -> Env {
        let root = std::env::temp_dir().join(format!("ish-ssh-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("mods")).unwrap();
        std::fs::create_dir_all(root.join("fake")).unwrap();
        std::fs::create_dir_all(root.join("ssh")).unwrap();
        std::os::unix::fs::symlink(
            env!("CARGO_BIN_EXE_ish-module-ssh"),
            root.join("mods/ish-module-ssh"),
        )
        .unwrap();
        let log = root.join("calls.log");
        // Fake ssh: log the call; -O check/exit work off the control socket file; -f creates it.
        script(
            &root.join("fake/ssh"),
            &format!(
                "#!/bin/sh\necho \"ssh $*\" >> {log}\nsock=; op=; prev=\n\
                 for a in \"$@\"; do [ \"$prev\" = -S ] && sock=$a; [ \"$prev\" = -O ] && op=$a; prev=$a; done\n\
                 case \"$op\" in check) [ -e \"$sock\" ]; exit $?;; exit) rm -f \"$sock\"; exit 0;; esac\n\
                 [ -n \"$sock\" ] && : > \"$sock\"\nexit 0\n",
                log = log.display()
            ),
        );
        script(
            &root.join("fake/ssh-keygen"),
            &format!(
                "#!/bin/sh\necho \"keygen $*\" >> {log}\n\
                 if [ \"$1\" = -lf ]; then echo \"256 SHA256:abcdef $(cut -d' ' -f3- \"$2\") (ED25519)\"; exit 0; fi\n\
                 if [ \"$1\" = -t ]; then f=$4; echo priv > \"$f\"; echo \"ssh-ed25519 AAAA $6\" > \"$f.pub\"; fi\nexit 0\n",
                log = log.display()
            ),
        );
        script(
            &root.join("fake/ssh-copy-id"),
            &format!("#!/bin/sh\necho \"copyid $*\" >> {}\n", log.display()),
        );
        Env { root }
    }

    fn ish(&self, script: &str) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .arg("-c")
            .arg(script)
            .env("INTENTSHELL_HOME", self.root.join("home"))
            .env("INTENTSHELL_MODULE_PATH", self.root.join("mods"))
            .env("SSHX_DIR", self.root.join("ssh"))
            .env("SSHX_SSH", self.root.join("fake/ssh"))
            .env("SSHX_KEYGEN", self.root.join("fake/ssh-keygen"))
            .env("SSHX_COPY_ID", self.root.join("fake/ssh-copy-id"))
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

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("calls.log")).unwrap_or_default()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn script(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn hosts_add_list_show_remove() {
    let e = Env::new("hosts");
    std::fs::write(
        e.root.join("ssh/config"),
        "Host *\n    ServerAliveInterval 30\n\nHost old\n    HostName old.example.com\n",
    )
    .unwrap();
    let out = e.ish(
        "module load ssh\nsshx host add web web.example.com --user deploy --port 2222 --key ~/.ssh/id_web --jump bastion\n\
         sshx hosts\nsshx host show web\nsshx host add web x\nsshx host rm old\nsshx hosts --json",
    );
    assert!(out.contains("added host web"), "{out}");
    assert!(
        out.contains("web.example.com") && out.contains("deploy") && out.contains("2222"),
        "{out}"
    );
    assert!(out.contains("    ProxyJump bastion"), "{out}");
    assert!(out.contains("already exists"), "{out}");
    assert!(out.contains("removed host old"), "{out}");
    let cfg = std::fs::read_to_string(e.root.join("ssh/config")).unwrap();
    assert!(
        !cfg.contains("old.example.com") && cfg.contains("ServerAliveInterval 30"),
        "{cfg}"
    );
    assert!(e.root.join("ssh/config.ishbak").exists());
    let json = &out[out.find("[\n").unwrap()..=out.rfind(']').unwrap()];
    let v: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["name"], "web");
}

#[test]
fn host_rejects_bad_input() {
    let e = Env::new("bad");
    let out = e.ish(
        "module load ssh\nsshx host add -x h\nsshx host add a b --port abc\nsshx host show nope",
    );
    assert!(out.contains("invalid name"), "{out}");
    assert!(out.contains("invalid port"), "{out}");
    assert!(out.contains("no such host: nope"), "{out}");
}

#[test]
fn keys_new_list_copy_remove() {
    let e = Env::new("keys");
    let out = e.ish(
        "module load ssh\nsshx key new work --comment me@laptop --no-passphrase\nsshx keys\nsshx key copy work web\n\
         sshx key rm work\nsshx key rm work --yes\nsshx keys",
    );
    assert!(
        out.contains("SHA256:abcdef") && out.contains("ed25519") && out.contains("me@laptop"),
        "{out}"
    );
    assert!(out.contains("repeat with --yes"), "{out}");
    assert!(out.contains("removed key work"), "{out}");
    assert!(out.contains("removed key work\n(none)"), "{out}");
    let log = e.log();
    assert!(
        log.contains("keygen -t ed25519 -f") && log.contains("-N"),
        "{log}"
    );
    assert!(
        log.contains("copyid -i") && log.contains("work.pub web"),
        "{log}"
    );
}

#[test]
fn tunnels_lifecycle() {
    let e = Env::new("tun");
    let out = e.ish(
        "module load ssh\nsshx tunnel add db -L 5433:localhost:5432 prod\nsshx tunnel list\nsshx tunnel up db\n\
         sshx tunnel list\nsshx tunnel up db\nsshx tunnel down db\nsshx tunnel list\nsshx tunnel rm db\nsshx tunnel list",
    );
    assert!(out.contains("saved tunnel db"), "{out}");
    assert!(
        out.contains("tunnel db up (-L 5433:localhost:5432 via prod)"),
        "{out}"
    );
    assert!(out.contains("already up"), "{out}");
    assert!(out.contains("tunnel db down"), "{out}");
    assert!(out.contains("removed tunnel db\n(none)"), "{out}");
    let states: Vec<&str> = out.lines().filter(|l| l.starts_with("db ")).collect();
    assert!(
        states[0].ends_with("down") && states[1].ends_with("up") && states[2].ends_with("down"),
        "{out}"
    );
    assert!(e.log().contains("-f -N -M"), "{}", e.log());
}

#[test]
fn connect_and_known_hosts_call_the_tools() {
    let e = Env::new("conn");
    let out = e
        .ish("module load ssh\nsshx connect web uptime\nsshx known rm web.example.com\nsshx bogus");
    assert!(out.contains("unknown command 'bogus'"), "{out}");
    let log = e.log();
    assert!(log.contains("ssh web uptime"), "{log}");
    let known = e.root.join("ssh").join("known_hosts");
    let want = format!("keygen -R web.example.com -f {}", known.display());
    assert!(log.contains(&want), "{log}");
}
