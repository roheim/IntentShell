//! Support for native modules that carry their `ish` logic inside the binary.
//!
//! A bundled module such as `ish-module-nginx` is a Rust executable that
//! embeds its `module.ish` (and helper files) and runs them with this crate's
//! interpreter, one process per command. It speaks the native module protocol
//! (see `docs/src/modules.md`): `--ish-manifest`, `BIN COMMAND ARGS`,
//! `--ish-info PROVIDER`. Custom hook events the script fires are forwarded
//! to the shell through `$ISH_EVENT_FILE`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use crate::exec::eval_script;
use crate::shell::Shell;

/// What an embedded module is made of.
pub struct Embedded {
    pub name: &'static str,
    /// The module script (`module.ish`).
    pub script: &'static str,
    /// Commands the module provides (functions defined by the script).
    pub commands: &'static [&'static str],
    /// Info providers: (provider name, function printing key=value lines).
    pub info: &'static [(&'static str, &'static str)],
    /// Settings prefix, e.g. `NGX_`.
    pub env_prefix: &'static str,
    /// Helper files the script reads next to itself via `$MODULE_DIR`: (file name, content).
    pub files: &'static [(&'static str, &'static str)],
}

fn quote(a: &str) -> String {
    format!("'{}'", a.replace('\'', "'\\''"))
}

/// Directory holding the helper files (extracted once per version and content).
fn module_dir(spec: &Embedded) -> PathBuf {
    if spec.files.is_empty() {
        return std::env::temp_dir();
    }
    let mut h: u64 = 1469598103934665603;
    for (n, c) in spec.files {
        for b in n.bytes().chain(c.bytes()) {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
    }
    let dir = std::env::temp_dir().join(format!("ish-module-{}-{h:x}", spec.name));
    if !dir.is_dir() {
        let tmp = std::env::temp_dir().join(format!(
            "ish-module-{}-{h:x}.{}",
            spec.name,
            std::process::id()
        ));
        if fs::create_dir_all(&tmp).is_ok() {
            for (n, c) in spec.files {
                let _ = fs::write(tmp.join(n), c);
            }
            if fs::rename(&tmp, &dir).is_err() {
                let _ = fs::remove_dir_all(&tmp);
            }
        }
    }
    dir
}

fn make_shell(spec: &Embedded) -> Shell {
    let mut shell = Shell::new(false);
    shell.config.auto_snapshot = false;
    shell.config.auto_intent = false;
    if let Ok(f) = std::env::var("ISH_EVENT_FILE") {
        shell.event_sink = Some(PathBuf::from(f));
    }
    shell
        .vars
        .insert("MODULE_DIR".into(), module_dir(spec).display().to_string());
    shell
        .vars
        .insert("MODULE_NAME".into(), spec.name.to_string());
    shell
}

/// The whole `main` of an embedded native module. Returns the exit status.
pub fn run(spec: &Embedded) -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("--ish-manifest") => {
            let meta = crate::modules::metadata(spec.script);
            let mut o = std::io::stdout();
            let _ = writeln!(o, "description: {}", meta.description);
            let _ = writeln!(o, "version: {}", meta.version);
            // `# connection:` / `# connection-unset:` header lines of the script.
            for line in spec.script.lines().take_while(|l| l.starts_with('#')) {
                let line = line.trim_start_matches('#').trim();
                if line.starts_with("connection:") || line.starts_with("connection-unset:") {
                    let _ = writeln!(o, "{line}");
                }
            }
            for c in spec.commands {
                let _ = writeln!(o, "command: {c}");
            }
            for (p, _) in spec.info {
                let _ = writeln!(o, "info: {p}");
            }
            if !spec.env_prefix.is_empty() {
                let _ = writeln!(o, "env: {}", spec.env_prefix);
            }
            return 0;
        }
        Some("--ish-info") => {
            let provider = argv.get(1).cloned().unwrap_or_default();
            let Some((_, f)) = spec.info.iter().find(|(p, _)| *p == provider) else {
                return 2;
            };
            let mut shell = make_shell(spec);
            eval_script(&mut shell, spec.script);
            shell.return_signal = None;
            let code = eval_script(&mut shell, f);
            crate::ioctx::flush();
            return code;
        }
        Some("--ish-hook") => return 0,
        _ => {}
    }
    // Invoked by the shell as `BIN COMMAND ARGS...`.
    let Some(cmd) = argv.first() else {
        eprintln!(
            "ish-module-{}: not meant to be run directly; load it with `module load`",
            spec.name
        );
        return 2;
    };
    let mut shell = make_shell(spec);
    eval_script(&mut shell, spec.script);
    shell.return_signal = None;
    let line = std::iter::once(cmd.clone())
        .chain(argv[1..].iter().map(|a| quote(a)))
        .collect::<Vec<_>>()
        .join(" ");
    let code = eval_script(&mut shell, &line);
    crate::ioctx::flush();
    shell.should_exit.unwrap_or(code)
}
