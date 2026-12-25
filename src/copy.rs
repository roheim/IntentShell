//! A copy of the shell in another process, for systems that cannot fork: a new
//! `ish` that is handed the variables, functions, aliases and options of this
//! one as a script, and then runs a command.

use std::io;
use std::path::{Path, PathBuf};

use crate::shell::Shell;

/// The option with which the new shell is started.
pub const OPTION: &str = "--copy";

/// Commands that give a fresh shell what this one has.
pub fn state(shell: &mut Shell) -> String {
    let mut out = String::from("set +euxafv\n");
    let quoted = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mut names: Vec<&String> = shell.functions.keys().collect();
    names.sort();
    for name in names {
        let f = &shell.functions[name];
        let sign = if f.sh { '-' } else { '+' };
        out.push_str(&format!("set {sign}o sh\n{}\n", f.source));
    }
    out.push_str("set +o sh\nunalias -a\n");
    for (name, text) in &shell.aliases {
        out.push_str(&format!("alias {}\n", quoted(&format!("{name}={text}"))));
    }
    out.push_str("set --");
    for arg in &shell.positional_args {
        out.push(' ');
        out.push_str(&quoted(arg));
    }
    out.push('\n');
    let refs: Vec<(String, String)> = shell.refs.drain().collect();
    let scope = crate::ioctx::Scope::push(Some(crate::ioctx::Sink::Buffer(Vec::new())), None, None);
    crate::morecmds::declare(shell, &["-p".to_string()]);
    out.push_str(&String::from_utf8_lossy(&scope.finish()));
    for (name, other) in &refs {
        out.push_str(&format!("declare -n {name}={other}\n"));
    }
    shell.refs = refs.into_iter().collect();
    out.push_str(&shell.shopt.commands());
    for name in &shell.disabled {
        out.push_str(&format!("enable -n {name}\n"));
    }
    out.push_str(&shell.completions.commands());
    out.push_str(&shell.bindings.commands());
    // Last, so that they do not act on what is above.
    let o = &shell.options;
    for (option, on) in [
        ("allexport", o.allexport),
        ("errtrace", o.errtrace),
        ("functrace", o.functrace),
        ("keyword", o.keyword),
        ("privileged", o.privileged),
        ("noclobber", o.noclobber),
        ("noglob", shell.noglob),
        ("nounset", shell.nounset),
        ("physical", o.physical),
        ("pipefail", shell.pipefail),
        ("errexit", shell.errexit),
        ("sh", o.sh),
        ("xtrace", shell.xtrace),
        ("vi", o.vi),
        ("histexpand", o.histexpand),
        ("notify", o.notify),
    ] {
        if on {
            out.push_str(&format!("set -o {option}\n"));
        }
    }
    for (option, off) in [("braceexpand", o.no_braces), ("hashall", o.no_hash)] {
        if off {
            out.push_str(&format!("set +o {option}\n"));
        }
    }
    out
}

/// Write the script for a copy that runs `command`, and give the arguments
/// that start it. It removes the file itself.
pub fn prepare(shell: &mut Shell, command: &str) -> io::Result<Vec<String>> {
    let file = temporary("copy");
    let text = format!("{}{command}\n", state(shell));
    write_private(&file, text.as_bytes())?;
    let program = std::env::current_exe()?;
    Ok(vec![
        program.display().to_string(),
        OPTION.to_string(),
        file.display().to_string(),
        shell.pid.to_string(),
    ])
}

/// What the copy was told to run. Reading it takes the file away.
pub fn receive(file: &Path) -> io::Result<String> {
    let text = std::fs::read_to_string(file)?;
    let _ = std::fs::remove_file(file);
    Ok(text)
}

/// A new name in the directory for temporary files.
pub(crate) fn temporary(what: &str) -> PathBuf {
    static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let number = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    std::env::temp_dir().join(format!("ish-{what}-{}-{number}-{time}", std::process::id()))
}

/// Write a file that is new and that only the user can read.
pub(crate) fn write_private(file: &Path, text: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)?;
    let _ = crate::sys::set_file_mode(file, 0o600);
    f.write_all(text)
}
