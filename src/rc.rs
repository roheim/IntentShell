//! Startup file ("rc") discovery and loading.
//!
//! Load order (each step is skipped when its file does not exist):
//!
//! 0. `/etc/ish/config.intentshell` (`%ProgramData%\\ish` on Windows) — system-wide, every run
//! 1. `~/.intentshellrc` — legacy, every run
//! 2. `$INTENTSHELL_HOME/config.intentshell` — settings, every run
//!    Modules turned on with `module enable` load right after this one.
//! 3. login shells only (`--login`), interactive only: `/etc/profile`, then
//!    `~/.ish_profile`, or if there is none `~/.profile`. The two files that
//!    `ish` shares with `sh` run with the rules of `sh`. Not on Windows.
//! 4. the interactive rc — interactive shells only: `--rcfile FILE` if given,
//!    otherwise the first existing of `~/.ishrc` and
//!    `$XDG_CONFIG_HOME/ish/ishrc` (default `~/.config/ish/ishrc`)
//!
//! `--rcfile FILE` is an explicit request, so it also runs for `-c`, scripts
//! and piped input. `--norc` skips everything above.

use std::env;
use std::path::{Path, PathBuf};

use crate::shell::Shell;

#[derive(Debug, Clone, Default)]
pub struct RcOptions {
    /// `--norc`: load no startup files at all.
    pub norc: bool,
    /// `--rcfile FILE`: replaces the `~/.ishrc` / XDG lookup.
    pub rcfile: Option<PathBuf>,
    /// `--login` / `-l`: also read `~/.ish_profile` (interactive only).
    pub login: bool,
    /// The profile of the system for login shells, `/etc/profile`. With it
    /// `~/.profile` is read too.
    pub system_profile: Option<PathBuf>,
    /// `--sh`: start with `set -o sh`, after the startup files.
    pub sh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RcStatus {
    Loaded,
    /// The file ran but reported a non-zero status.
    Failed(i32),
    Missing,
    /// Not applicable to this run, with the reason.
    Skipped(&'static str),
}

impl RcStatus {
    pub fn label(&self) -> String {
        match self {
            RcStatus::Loaded => "loaded".to_string(),
            RcStatus::Failed(c) => format!("error (status {c})"),
            RcStatus::Missing => "not found".to_string(),
            RcStatus::Skipped(why) => format!("skipped ({why})"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RcEntry {
    pub path: PathBuf,
    pub kind: &'static str,
    pub status: RcStatus,
}

/// `$XDG_CONFIG_HOME` if it is an absolute path, else `<home>/.config`.
fn xdg_config_home(home: Option<&Path>) -> Option<PathBuf> {
    match env::var_os("XDG_CONFIG_HOME") {
        Some(v) if Path::new(&v).is_absolute() => Some(PathBuf::from(v)),
        _ => home.map(|h| h.join(".config")),
    }
}

/// Load startup files into `shell` and record what happened in `shell.rc_report`.
pub fn load(shell: &mut Shell, opts: &RcOptions) {
    let home = crate::sys::home_dir();
    let config_home = xdg_config_home(home.as_deref());
    load_from(shell, opts, home.as_deref(), config_home.as_deref());
}

/// Run a file that is written for `sh`, with the rules of `sh`.
fn run_as_sh(shell: &mut Shell, path: &Path, content: &str) -> i32 {
    let before = shell.options;
    shell.options.sh = true;
    shell.calls.enter("source", &path.display().to_string(), 0);
    let status = crate::exec::eval_script(shell, content);
    shell.calls.leave();
    shell.options = before;
    // `return` ends the file.
    shell.return_signal.take().unwrap_or(status)
}

/// [`load`] with the home and config directories given explicitly.
pub fn load_from(
    shell: &mut Shell,
    opts: &RcOptions,
    home: Option<&Path>,
    config_home: Option<&Path>,
) {
    // A failing command in a startup file must not end the shell, even after
    // `set -e`.
    shell.unchecked += 1;
    shell.in_startup = true;
    shell.login = opts.login;
    let interactive = shell.config.interactive;
    let mut report: Vec<RcEntry> = Vec::new();

    // Plan: (path, kind, skip reason).
    let mut plan: Vec<(PathBuf, &'static str, Option<&'static str>)> = Vec::new();
    let norc = if opts.norc { Some("--norc") } else { None };
    if let Some(d) = &shell.system_dir {
        plan.push((d.join("config.intentshell"), "system", norc));
    }
    if let Some(h) = &home {
        plan.push((h.join(".intentshellrc"), "legacy", norc));
    }
    plan.push((
        shell.intentshell_home.join("config.intentshell"),
        "config",
        norc,
    ));
    let why = norc.or(if !interactive {
        Some("not interactive")
    } else if !opts.login {
        Some("not a login shell")
    } else {
        None
    });
    if let Some(file) = &opts.system_profile {
        plan.push((file.clone(), "sh profile", why));
    }
    if let Some(h) = &home {
        let own = h.join(".ish_profile");
        let instead = own.is_file().then_some("~/.ish_profile is there");
        plan.push((own, "profile", why));
        if opts.system_profile.is_some() {
            plan.push((h.join(".profile"), "sh profile", why.or(instead)));
        }
    }
    match &opts.rcfile {
        Some(p) => plan.push((
            PathBuf::from(crate::expand::expand_tilde(&p.to_string_lossy())),
            "rcfile",
            norc,
        )),
        None => {
            let why = norc.or(if interactive {
                None
            } else {
                Some("not interactive")
            });
            if let Some(h) = &home {
                plan.push((h.join(".ishrc"), "ishrc", why));
            }
            if let Some(c) = config_home {
                plan.push((c.join("ish").join("ishrc"), "ishrc", why));
            }
        }
    }

    let mut ishrc_loaded = false;
    for (path, kind, skip) in plan {
        let explicit = kind == "rcfile";
        let status = if let Some(why) = skip {
            RcStatus::Skipped(why)
        } else if kind == "ishrc" && ishrc_loaded {
            RcStatus::Skipped("an earlier ishrc was loaded")
        } else if !path.is_file() {
            if explicit {
                eprintln!("intentshell: --rcfile: {}: no such file", path.display());
            }
            RcStatus::Missing
        } else {
            match std::fs::read_to_string(&path) {
                Ok(content) => {
                    if kind == "ishrc" {
                        ishrc_loaded = true;
                    }
                    let status = if kind == "sh profile" {
                        run_as_sh(shell, &path, &content)
                    } else {
                        crate::exec::eval_script(shell, &content)
                    };
                    match status {
                        0 => RcStatus::Loaded,
                        c => RcStatus::Failed(c),
                    }
                }
                Err(e) => {
                    eprintln!("intentshell: {}: {e}", path.display());
                    RcStatus::Failed(1)
                }
            }
        };
        report.push(RcEntry { path, kind, status });
        if kind == "config" && skip.is_none() {
            // Modules sit between the settings file and the interactive rc files.
            shell.rc_report = std::mem::take(&mut report);
            crate::modules::autoload(shell);
            report = std::mem::take(&mut shell.rc_report);
        }
    }

    shell.unchecked -= 1;
    shell.in_startup = false;
    shell.options.sh |= opts.sh;
    // Startup files must not leak their exit status into `$?`.
    shell.last_status = 0;
    shell.rc_report = report;
}
