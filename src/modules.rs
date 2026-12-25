//! Modules: user-installed `ish` scripts that extend the shell.
//!
//! A module is a plain `ish` script, either `NAME.ish` or `NAME/module.ish`,
//! found in the per-user data directory, `$INTENTSHELL_HOME/modules`, a
//! directory listed in `INTENTSHELL_MODULE_PATH`, or a system-wide directory
//! (see [`standard_dirs`]). Loading one evaluates it in the running shell,
//! exactly as `source` would. What it defines (functions, aliases, hooks, info
//! providers) is tracked so `module unload` can take it all out again.
//!
//! Safety model: a module is code that runs with your privileges, the same
//! trust level as `~/.ishrc`. There is no native plugin loading (no `dlopen`),
//! no network fetching, and nothing is loaded from the current directory
//! implicitly. A module only auto-loads if you ran `module enable NAME`, and a
//! group- or world-writable module file is refused on auto-load (and warned
//! about on explicit load) on Unix.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ansi::{paint, DIM, GREEN, RED, YELLOW};
use crate::rc::{RcEntry, RcStatus};
use crate::shell::Shell;
use crate::table::Table;

#[derive(Debug, Clone)]
pub struct ModuleState {
    pub name: String,
    pub path: PathBuf,
    /// Exit status of the module script.
    pub status: i32,
    pub functions: Vec<String>,
    pub aliases: Vec<String>,
    /// Commands a native (binary) module registered; empty for `ish` modules.
    pub commands: Vec<String>,
    /// Shell-variable prefixes passed to a native module (default `NAME_`; extra ones from `env:` manifest lines).
    pub env_prefixes: Vec<String>,
    /// Connection type a native module takes (see `crate::connections`).
    pub connection: Option<crate::connections::Spec>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Meta {
    pub description: String,
    pub version: String,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        && !name.contains("..")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    MacOs,
    Windows,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// Where the platform keeps things, gathered from the environment.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub program_files: Option<PathBuf>,
    pub program_data: Option<PathBuf>,
}

impl Env {
    pub fn from_env() -> Env {
        let abs = |k: &str| {
            env::var_os(k)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        Env {
            home: crate::sys::home_dir(),
            xdg_data_home: abs("XDG_DATA_HOME"),
            local_app_data: abs("LOCALAPPDATA"),
            program_files: abs("ProgramFiles"),
            program_data: abs("ProgramData"),
        }
    }
}

/// The standard per-user and system-wide module directories, most specific first,
/// and the system configuration directory (`config.intentshell`, `modules.enabled`).
///
/// - Linux: `$XDG_DATA_HOME/ish/modules` (default `~/.local/share/ish/modules`);
///   system `/usr/local/share/ish/modules`, `/usr/lib/ish/modules`; config `/etc/ish`.
/// - macOS: `~/.local/share/ish/modules` and `~/Library/Application Support/ish/modules`;
///   system `/usr/local/share/ish/modules`, `/Library/Application Support/ish/modules`;
///   config `/etc/ish`.
/// - Windows: `%LOCALAPPDATA%\ish\modules`; system `%ProgramFiles%\ish\modules`,
///   `%ProgramData%\ish\modules`; config `%ProgramData%\ish`.
pub fn standard_dirs(os: Os, e: &Env) -> (Vec<PathBuf>, Vec<PathBuf>, Option<PathBuf>) {
    let mut user = Vec::new();
    let mut system = Vec::new();
    let sys_cfg = match os {
        Os::Windows => {
            user.extend(
                e.local_app_data
                    .iter()
                    .map(|d| d.join("ish").join("modules")),
            );
            system.extend(
                e.program_files
                    .iter()
                    .map(|d| d.join("ish").join("modules")),
            );
            system.extend(e.program_data.iter().map(|d| d.join("ish").join("modules")));
            e.program_data.as_ref().map(|d| d.join("ish"))
        }
        _ => {
            let data = e
                .xdg_data_home
                .clone()
                .or_else(|| e.home.as_ref().map(|h| h.join(".local").join("share")));
            user.extend(data.map(|d| d.join("ish").join("modules")));
            if os == Os::MacOs {
                if let Some(h) = &e.home {
                    let mac = h
                        .join("Library")
                        .join("Application Support")
                        .join("ish")
                        .join("modules");
                    if !user.contains(&mac) {
                        user.push(mac);
                    }
                    // The plain ~/.local/share location works on macOS too, even with XDG_DATA_HOME set.
                    let plain = h.join(".local").join("share").join("ish").join("modules");
                    if !user.contains(&plain) {
                        user.insert(1.min(user.len()), plain);
                    }
                }
                system.push(PathBuf::from("/usr/local/share/ish/modules"));
                system.push(PathBuf::from("/Library/Application Support/ish/modules"));
            } else {
                system.push(PathBuf::from("/usr/local/share/ish/modules"));
                system.push(PathBuf::from("/usr/lib/ish/modules"));
            }
            Some(PathBuf::from("/etc/ish"))
        }
    };
    (user, system, sys_cfg)
}

/// Search order: `$INTENTSHELL_HOME/modules` is checked after the per-user data
/// directories, then `INTENTSHELL_MODULE_PATH`, then the system-wide directories.
pub fn search_dirs(shell: &Shell) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push = |d: PathBuf| {
        if !d.as_os_str().is_empty() && !dirs.contains(&d) {
            dirs.push(d);
        }
    };
    for d in &shell.user_module_dirs {
        push(d.clone());
    }
    push(shell.intentshell_home.join("modules"));
    if let Some(p) = env::var_os("INTENTSHELL_MODULE_PATH") {
        for d in env::split_paths(&p) {
            push(d);
        }
    }
    for d in &shell.system_module_dirs {
        push(d.clone());
    }
    dirs
}

/// The directory `module new` writes to: the first per-user directory.
pub fn new_module_dir(shell: &Shell) -> PathBuf {
    shell
        .user_module_dirs
        .first()
        .cloned()
        .unwrap_or_else(|| shell.intentshell_home.join("modules"))
}

/// File name of a native module's executable inside `NAME/`.
pub const NATIVE_NESTED: &str = "module.bin";
/// Prefix of a flat native module executable: `ish-module-NAME`.
pub const NATIVE_PREFIX: &str = "ish-module-";

/// A native module is an executable, not an `ish` script: `NAME/module.bin` or
/// `ish-module-NAME` (optionally with `.exe` on Windows).
pub fn is_native(path: &Path) -> bool {
    let f = path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let f = f.strip_suffix(".exe").unwrap_or(&f);
    f == NATIVE_NESTED || f.starts_with(NATIVE_PREFIX)
}

fn is_exec_file(p: &Path) -> bool {
    p.is_file()
}

fn entry_in(dir: &Path, name: &str) -> Option<PathBuf> {
    // Native modules win over a script of the same name.
    for f in [NATIVE_NESTED.to_string(), format!("{NATIVE_NESTED}.exe")] {
        let p = dir.join(name).join(&f);
        if is_exec_file(&p) {
            return Some(p);
        }
    }
    for f in [
        format!("{NATIVE_PREFIX}{name}"),
        format!("{NATIVE_PREFIX}{name}.exe"),
    ] {
        let p = dir.join(f);
        if is_exec_file(&p) {
            return Some(p);
        }
    }
    let nested = dir.join(name).join("module.ish");
    if nested.is_file() {
        return Some(nested);
    }
    let flat = dir.join(format!("{name}.ish"));
    flat.is_file().then_some(flat)
}

pub fn find(shell: &Shell, name: &str) -> Option<PathBuf> {
    if !valid_name(name) {
        return None;
    }
    search_dirs(shell).iter().find_map(|d| entry_in(d, name))
}

/// Every installed module, first directory wins on duplicate names.
pub fn available(shell: &Shell) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for dir in search_dirs(shell) {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                let n = n.strip_suffix(".exe").map(str::to_string).unwrap_or(n);
                let n = n
                    .strip_prefix(NATIVE_PREFIX)
                    .map(str::to_string)
                    .unwrap_or(n);
                n.strip_suffix(".ish").map(str::to_string).unwrap_or(n)
            })
            .collect();
        names.sort();
        for n in names {
            if valid_name(&n) && !found.iter().any(|(f, _)| *f == n) {
                if let Some(p) = entry_in(&dir, &n) {
                    found.push((n, p));
                }
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Header comments of the module file: `# description: ...` and `# version: ...`.
pub fn metadata(text: &str) -> Meta {
    let mut m = Meta::default();
    for line in text.lines().take(20) {
        let Some(c) = line.trim().strip_prefix('#') else {
            continue;
        };
        let c = c.trim();
        if let Some(v) = c.strip_prefix("description:") {
            m.description = v.trim().to_string();
        } else if let Some(v) = c.strip_prefix("version:") {
            m.version = v.trim().to_string();
        }
    }
    m
}

/// Metadata and commands of a native module, from `BIN --ish-manifest`:
/// lines of `description: ...`, `version: ...` and one `command: NAME` per command.
pub fn native_manifest(path: &Path) -> Result<(Meta, Vec<String>), String> {
    native_manifest_full(path).map(|m| (m.0, m.1))
}

/// Like [`native_manifest`], plus `hook: EVENT`, `info: NAME` and `env: PREFIX_` lines.
/// Description and version, then the `command:`, `hook:`, `info:` and `env:` values.
pub type Manifest = (
    Meta,
    Vec<String>,
    Vec<String>,
    Vec<String>,
    Vec<String>,
    Option<crate::connections::Spec>,
);

pub fn native_manifest_full(path: &Path) -> Result<Manifest, String> {
    let out = std::process::Command::new(path)
        .arg("--ish-manifest")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{}: --ish-manifest failed ({})",
            path.display(),
            out.status
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut meta = Meta::default();
    let mut cmds = Vec::new();
    let mut hooks = Vec::new();
    let mut infos = Vec::new();
    let mut envs = Vec::new();
    let mut conn: Option<crate::connections::Spec> = None;
    let mut unset = String::new();
    let mut overrides = String::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "description" => meta.description = v.to_string(),
            "version" => meta.version = v.to_string(),
            "command" if valid_name(v) => cmds.push(v.to_string()),
            "hook" if crate::hooks::valid_event(v) => hooks.push(v.to_string()),
            "info" if crate::info::valid_name(v) => infos.push(v.to_string()),
            "env"
                if !v.is_empty()
                    && v.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') =>
            {
                envs.push(v.to_string())
            }
            "connection" => conn = crate::connections::Spec::parse(v),
            "connection-override" => {
                overrides.push(' ');
                overrides.push_str(v);
            }
            "connection-unset" => {
                unset.push(' ');
                unset.push_str(v);
            }
            _ => {}
        }
    }
    if let Some(c) = &mut conn {
        c.add_unset(&unset);
        c.overrides = overrides.split_whitespace().map(String::from).collect();
    }
    Ok((meta, cmds, hooks, infos, envs, conn))
}

/// Metadata of any module file, script or native.
pub fn file_meta(path: &Path) -> Meta {
    if is_native(path) {
        native_manifest(path).map(|(m, _)| m).unwrap_or_default()
    } else {
        fs::read_to_string(path)
            .map(|t| metadata(&t))
            .unwrap_or_default()
    }
}

fn enabled_file(shell: &Shell) -> PathBuf {
    shell.intentshell_home.join("modules.enabled")
}

fn read_names(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| valid_name(l))
        .collect()
}

/// Modules enabled for this user (`$INTENTSHELL_HOME/modules.enabled`).
pub fn enabled(shell: &Shell) -> Vec<String> {
    read_names(&enabled_file(shell))
}

/// Modules enabled system-wide (`<system dir>/modules.enabled`, e.g. `/etc/ish`).
pub fn system_enabled(shell: &Shell) -> Vec<String> {
    shell
        .system_dir
        .as_ref()
        .map(|d| read_names(&d.join("modules.enabled")))
        .unwrap_or_default()
}

pub fn set_enabled(shell: &Shell, name: &str, on: bool) -> std::io::Result<()> {
    let mut names = enabled(shell);
    names.retain(|n| n != name);
    if on {
        names.push(name.to_string());
    }
    let mut text = names.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    fs::write(enabled_file(shell), text)
}

pub(crate) fn too_open(path: &Path) -> bool {
    fs::metadata(path)
        .ok()
        .and_then(|m| crate::sys::file_mode(&m))
        .is_some_and(|mode| mode & 0o022 != 0)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Loaded {
    Fresh(i32),
    AlreadyLoaded,
}

/// Resolve `spec` (a module name, or a path to a `.ish` file or module directory).
pub(crate) fn resolve(shell: &Shell, spec: &str) -> Result<(String, PathBuf), String> {
    if spec.contains('/')
        || spec.contains('\\')
        || spec.ends_with(".ish")
        || spec.starts_with(NATIVE_PREFIX)
    {
        let p = PathBuf::from(crate::expand::expand_tilde(spec));
        let file = if p.is_dir() {
            [NATIVE_NESTED, "module.bin.exe", "module.ish"]
                .iter()
                .map(|f| p.join(f))
                .find(|f| f.is_file())
                .unwrap_or_else(|| p.join("module.ish"))
        } else {
            p.clone()
        };
        if !file.is_file() {
            return Err(format!("{spec}: no such module file"));
        }
        let nested = file
            .file_name()
            .is_some_and(|f| f == "module.ish" || f == NATIVE_NESTED || f == "module.bin.exe");
        let name = if nested {
            file.parent().and_then(|d| d.file_name())
        } else {
            file.file_stem()
        }
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
        let name = name
            .trim_end_matches(".ish")
            .trim_start_matches(NATIVE_PREFIX)
            .to_string();
        if !valid_name(&name) {
            return Err(format!(
                "{spec}: cannot derive a valid module name ('{name}')"
            ));
        }
        return Ok((name, file));
    }
    if !valid_name(spec) {
        return Err(format!(
            "invalid module name '{spec}' (letters, digits, - _ .)"
        ));
    }
    match find(shell, spec) {
        Some(p) => Ok((spec.to_string(), p)),
        None => {
            let dirs: Vec<String> = search_dirs(shell)
                .iter()
                .map(|d| d.display().to_string())
                .collect();
            Err(format!(
                "module '{spec}' not found (searched {})",
                dirs.join(", ")
            ))
        }
    }
}

/// Load a module into the running shell.
pub fn load(shell: &mut Shell, spec: &str, auto: bool) -> Result<Loaded, String> {
    let (name, path) = resolve(shell, spec)?;
    if shell.modules.iter().any(|m| m.name == name) {
        return Ok(Loaded::AlreadyLoaded);
    }
    if too_open(&path) {
        if auto {
            return Err(format!(
                "{} is group- or world-writable; refusing to auto-load it",
                path.display()
            ));
        }
        errln!(
            "intentshell: warning: {} is group- or world-writable",
            path.display()
        );
    }
    if is_native(&path) {
        let (_, cmds, hooks, infos, envs, connection) = native_manifest_full(&path)?;
        for c in &cmds {
            if let Some(other) = shell.native_commands.get(c) {
                return Err(format!(
                    "command '{c}' is already provided by {}",
                    other.display()
                ));
            }
        }
        for c in &cmds {
            shell.native_commands.insert(c.clone(), path.clone());
        }
        // `hook: EVENT` runs `BIN --ish-hook EVENT ARGS`; `info: NAME` runs `BIN --ish-info NAME`.
        let q = format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
        let prev_owner = shell.current_module.replace(name.clone());
        for ev in &hooks {
            crate::hooks::add(shell, ev, &format!("{q} --ish-hook {ev}"));
        }
        for n in &infos {
            let _ = crate::info::register(shell, n, &format!("{q} --ish-info {n}"));
        }
        shell.current_module = prev_owner;
        shell.modules.push(ModuleState {
            name,
            path,
            status: 0,
            functions: vec![],
            aliases: vec![],
            commands: cmds,
            env_prefixes: envs,
            connection,
        });
        return Ok(Loaded::Fresh(0));
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;

    let fns_before: Vec<String> = shell.functions.keys().cloned().collect();
    let aliases_before: Vec<String> = shell.aliases.keys().cloned().collect();
    let prev_owner = shell.current_module.replace(name.clone());
    let saved_dir = shell.vars.get("MODULE_DIR").cloned();
    let saved_name = shell.vars.get("MODULE_NAME").cloned();
    let dir = path
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    shell.vars.insert("MODULE_DIR".to_string(), dir);
    shell.vars.insert("MODULE_NAME".to_string(), name.clone());

    // Modules are written for `ish`, whatever the script that loads one uses.
    let sh = std::mem::replace(&mut shell.options.sh, false);
    let status = crate::exec::eval_script(shell, &text);
    shell.options.sh = sh;
    shell.return_signal = None;

    restore_var(shell, "MODULE_DIR", saved_dir);
    restore_var(shell, "MODULE_NAME", saved_name);
    shell.current_module = prev_owner;

    // What this module added, minus anything a module it loaded itself already owns.
    let claimed = |n: &String, pick: fn(&ModuleState) -> &Vec<String>| {
        shell.modules.iter().any(|m| pick(m).contains(n))
    };
    let mut functions: Vec<String> = shell
        .functions
        .keys()
        .filter(|k| !fns_before.contains(k) && !claimed(k, |m| &m.functions))
        .cloned()
        .collect();
    let mut aliases: Vec<String> = shell
        .aliases
        .keys()
        .filter(|k| !aliases_before.contains(k) && !claimed(k, |m| &m.aliases))
        .cloned()
        .collect();
    functions.sort();
    aliases.sort();
    shell.modules.push(ModuleState {
        name,
        path,
        status,
        functions,
        aliases,
        commands: vec![],
        env_prefixes: vec![],
        connection: None,
    });
    Ok(Loaded::Fresh(status))
}

fn restore_var(shell: &mut Shell, name: &str, old: Option<String>) {
    match old {
        Some(v) => shell.vars.insert(name.to_string(), v),
        None => shell.vars.remove(name),
    };
}

/// Remove a loaded module's functions, aliases, hooks and providers.
/// Variables it set stay; they are ordinary shell state.
pub fn unload(shell: &mut Shell, name: &str) -> Result<(), String> {
    let Some(idx) = shell.modules.iter().position(|m| m.name == name) else {
        return Err(format!("module '{name}' is not loaded"));
    };
    let m = shell.modules.remove(idx);
    for f in &m.functions {
        shell.functions.remove(f);
    }
    for a in &m.aliases {
        shell.aliases.remove(a);
    }
    for c in &m.commands {
        shell.native_commands.remove(c);
    }
    crate::hooks::remove_owned_by(shell, name);
    crate::info::remove_owned_by(shell, name);
    Ok(())
}

/// The modules that load at startup, in order.
pub fn autoload_names(shell: &Shell) -> Vec<String> {
    if env::var("INTENTSHELL_MODULES")
        .is_ok_and(|v| matches!(v.to_lowercase().as_str(), "0" | "false" | "off"))
    {
        return Vec::new();
    }
    let mut names = system_enabled(shell);
    for n in enabled(shell) {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// Load every enabled module, recording each in `shell.rc_report`.
/// Called by the startup-file loader between `config.intentshell` and the rc files.
pub fn autoload(shell: &mut Shell) {
    for name in autoload_names(shell) {
        let path = find(shell, &name).unwrap_or_else(|| new_module_dir(shell).join(&name));
        let status = match load(shell, &name, true) {
            Ok(Loaded::Fresh(0)) => RcStatus::Loaded,
            Ok(Loaded::Fresh(c)) => RcStatus::Failed(c),
            Ok(Loaded::AlreadyLoaded) => RcStatus::Skipped("already loaded"),
            Err(e) => {
                errln!("intentshell: module {name}: {e}");
                if find(shell, &name).is_none() {
                    RcStatus::Missing
                } else {
                    RcStatus::Failed(1)
                }
            }
        };
        shell.rc_report.push(RcEntry {
            path,
            kind: "module",
            status,
        });
    }
}

const TEMPLATE: &str = r#"# description: What this module does, in one line
# version: 0.1.0
#
# Loaded with `module load NAME`; `module enable NAME` loads it at startup.
# $MODULE_DIR is this directory and $MODULE_NAME the module's name, but only
# while the file runs, so copy what a function needs: DIR="$MODULE_DIR".

# A system-info provider: print key=value lines, then query it with `info NAME`.
fn NAME_stats()
  echo "answer=42"
end
info register NAME NAME_stats

# A hook: runs after every successful `cd` ($1 old directory, $2 new one).
fn NAME_on_cd(old, new)
  true
end
hook add chdir NAME_on_cd
"#;

fn scaffold(shell: &Shell, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) || name.contains('.') {
        return Err(format!(
            "invalid module name '{name}' (letters, digits, - and _)"
        ));
    }
    if find(shell, name).is_some() {
        return Err(format!("module '{name}' already exists"));
    }
    let ident = name.replace('-', "_");
    let dir = new_module_dir(shell).join(name);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = dir.join("module.ish");
    let body = TEMPLATE
        .replace("NAME_", &format!("{ident}_"))
        .replace("info register NAME ", &format!("info register {ident} "))
        .replace("`info NAME`", &format!("`info {ident}`"))
        .replace("`module load NAME`", &format!("`module load {name}`"))
        .replace("`module enable NAME`", &format!("`module enable {name}`"));
    fs::write(&file, body).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

const USAGE: &str =
    "usage: module [list | load NAME|PATH | unload NAME | reload NAME | enable NAME | disable NAME | info NAME | new NAME | path] [--json]";

pub fn cmd(shell: &mut Shell, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let rest: Vec<&str> = args
        .iter()
        .filter(|a| *a != "--json")
        .map(|s| s.as_str())
        .collect();
    let fail = |msg: String| {
        errln!("intentshell: module: {msg}");
        1
    };
    match rest.as_slice() {
        [] | ["list"] | ["ls"] => {
            let en = enabled(shell);
            let mut tbl = Table::new(vec![
                "Module",
                "Version",
                "Enabled",
                "Loaded",
                "Description",
            ]);
            let mut names: Vec<(String, Option<PathBuf>)> = available(shell)
                .into_iter()
                .map(|(n, p)| (n, Some(p)))
                .collect();
            for m in &shell.modules {
                if !names.iter().any(|(n, _)| *n == m.name) {
                    names.push((m.name.clone(), Some(m.path.clone())));
                }
            }
            names.sort();
            for (name, path) in names {
                let meta = path.as_ref().map(|p| file_meta(p)).unwrap_or_default();
                let loaded = match shell.modules.iter().find(|m| m.name == name) {
                    Some(m) if m.status == 0 => paint("yes", GREEN),
                    Some(m) => paint(&format!("error ({})", m.status), RED),
                    None => "no".to_string(),
                };
                let loaded = if json {
                    crate::ansi::strip_ansi(&loaded)
                } else {
                    loaded
                };
                tbl.add_row(vec![
                    name.clone(),
                    if meta.version.is_empty() {
                        "-".to_string()
                    } else {
                        meta.version
                    },
                    if en.contains(&name) { "yes" } else { "no" }.to_string(),
                    loaded,
                    meta.description,
                ]);
            }
            if json || !tbl.rows.is_empty() || crate::ioctx::table_wanted() {
                tbl.emit(json);
            } else {
                outln!("{}", paint("No modules installed. `module new NAME` creates one; `module path` shows where they live.", YELLOW));
            }
            0
        }
        ["load", spec] => match load(shell, spec, false) {
            Ok(Loaded::Fresh(0)) => 0,
            Ok(Loaded::Fresh(c)) => {
                errln!("intentshell: module: '{spec}' loaded but exited with status {c}");
                c
            }
            Ok(Loaded::AlreadyLoaded) => {
                outln!("module '{spec}' is already loaded (use `module reload {spec}`)");
                0
            }
            Err(e) => fail(e),
        },
        ["unload", name] => match unload(shell, name) {
            Ok(()) => 0,
            Err(e) => fail(e),
        },
        ["reload", name] => {
            let spec = shell
                .modules
                .iter()
                .find(|m| m.name == *name)
                .map(|m| m.path.display().to_string());
            let Some(spec) = spec else {
                return fail(format!("module '{name}' is not loaded"));
            };
            if let Err(e) = unload(shell, name) {
                return fail(e);
            }
            match load(shell, &spec, false) {
                Ok(Loaded::Fresh(c)) => c,
                Ok(Loaded::AlreadyLoaded) => 0,
                Err(e) => fail(e),
            }
        }
        ["enable", name] => {
            if find(shell, name).is_none() {
                return fail(format!(
                    "module '{name}' not found; install it first (`module path` shows where)"
                ));
            }
            match set_enabled(shell, name, true) {
                Ok(()) => {
                    outln!("{} will load at startup", name);
                    0
                }
                Err(e) => fail(format!(
                    "cannot write {}: {e}",
                    enabled_file(shell).display()
                )),
            }
        }
        ["disable", name] => match set_enabled(shell, name, false) {
            Ok(()) => 0,
            Err(e) => fail(format!(
                "cannot write {}: {e}",
                enabled_file(shell).display()
            )),
        },
        ["info", name] => {
            let Some(path) = shell
                .modules
                .iter()
                .find(|m| m.name == *name)
                .map(|m| m.path.clone())
                .or_else(|| find(shell, name))
            else {
                return fail(format!("module '{name}' not found"));
            };
            let meta = file_meta(&path);
            let state = shell.modules.iter().find(|m| m.name == *name).cloned();
            let hooks: Vec<String> = {
                let mut h: Vec<String> = shell
                    .hooks
                    .iter()
                    .flat_map(|(ev, l)| {
                        l.iter()
                            .filter(|e| e.owner.as_deref() == Some(*name))
                            .map(move |e| format!("{ev}: {}", e.command))
                    })
                    .collect();
                h.sort();
                h
            };
            let mut providers: Vec<String> = shell
                .providers
                .iter()
                .filter(|(_, p)| p.owner.as_deref() == Some(*name))
                .map(|(n, _)| n.clone())
                .collect();
            providers.sort();
            if json {
                let v = serde_json::json!({
                    "name": name,
                    "path": path.display().to_string(),
                    "description": meta.description,
                    "version": meta.version,
                    "enabled": enabled(shell).contains(&name.to_string()),
                    "loaded": state.is_some(),
                    "status": state.as_ref().map(|s| s.status),
                    "functions": state.as_ref().map(|s| s.functions.clone()).unwrap_or_default(),
                    "aliases": state.as_ref().map(|s| s.aliases.clone()).unwrap_or_default(),
                    "commands": state.as_ref().map(|s| s.commands.clone()).unwrap_or_default(),
                    "native": is_native(&path),
                    "hooks": hooks,
                    "providers": providers,
                });
                outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                outln!(
                    "{} {}",
                    paint(name, crate::ansi::BOLD),
                    paint(&meta.version, DIM)
                );
                if !meta.description.is_empty() {
                    outln!("  {}", meta.description);
                }
                outln!("  file:      {}", path.display());
                outln!(
                    "  enabled:   {}",
                    if enabled(shell).contains(&name.to_string()) {
                        "yes"
                    } else {
                        "no"
                    }
                );
                outln!(
                    "  loaded:    {}",
                    if state.is_some() { "yes" } else { "no" }
                );
                if let Some(s) = &state {
                    outln!(
                        "  functions: {}",
                        if s.functions.is_empty() {
                            "-".to_string()
                        } else {
                            s.functions.join(" ")
                        }
                    );
                    outln!(
                        "  commands:  {}",
                        if s.commands.is_empty() {
                            "-".to_string()
                        } else {
                            s.commands.join(" ")
                        }
                    );
                    outln!(
                        "  aliases:   {}",
                        if s.aliases.is_empty() {
                            "-".to_string()
                        } else {
                            s.aliases.join(" ")
                        }
                    );
                    outln!(
                        "  hooks:     {}",
                        if hooks.is_empty() {
                            "-".to_string()
                        } else {
                            hooks.join("; ")
                        }
                    );
                    outln!(
                        "  providers: {}",
                        if providers.is_empty() {
                            "-".to_string()
                        } else {
                            providers.join(" ")
                        }
                    );
                }
            }
            0
        }
        ["new", name] => match scaffold(shell, name) {
            Ok(p) => {
                outln!("created {}", p.display());
                0
            }
            Err(e) => fail(e),
        },
        ["path"] => {
            for d in search_dirs(shell) {
                outln!("{}", d.display());
            }
            0
        }
        _ => {
            errln!("intentshell: module: {USAGE}");
            2
        }
    }
}
