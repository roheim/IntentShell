//! What `( ... )` and `$(...)` keep to themselves.
//!
//! Both run inside the shell's own process, so instead of forking the state is
//! set aside first and put back afterwards: variables and the environment,
//! aliases, functions, arguments, options, hooks, modules, the directory, the
//! file mode mask and traps (whose `EXIT` runs at the end). Files, and
//! background jobs that were started, stay.

use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::shell::Shell;

/// Run `f`, then put the shell's state back as it was.
pub fn isolated<T>(shell: &mut Shell, f: impl FnOnce(&mut Shell) -> T) -> T {
    let saved = Saved::take(shell);
    // The traps of the shell around it are not run in here.
    let options = shell.options;
    shell.traps.retain(|event, _| match event.as_str() {
        "ERR" => options.errtrace,
        "DEBUG" | "RETURN" => options.functrace,
        _ => false,
    });
    shell.subshell_depth += 1;
    // `exec >file` in here lasts only as long.
    let scope = crate::ioctx::Scope::push(None, None, None);
    let out = f(shell);
    crate::exec::run_exit_trap(shell, shell.last_status);
    drop(scope);
    shell.subshell_depth -= 1;
    saved.restore(shell);
    out
}

struct Saved {
    vars: HashMap<String, String>,
    lists: HashMap<String, Vec<String>>,
    keys: HashMap<String, Vec<String>>,
    refs: HashMap<String, String>,
    locals: Vec<Option<HashMap<String, crate::shell::SavedVar>>>,
    environment: Vec<(OsString, OsString)>,
    aliases: HashMap<String, String>,
    functions: HashMap<String, crate::shell::FunctionDef>,
    positional_args: Vec<String>,
    directory: Option<PathBuf>,
    prev_dir: Option<PathBuf>,
    logical_dir: Option<PathBuf>,
    options: (bool, bool, bool, bool, bool),
    hooks: HashMap<String, Vec<crate::hooks::HookEntry>>,
    providers: HashMap<String, crate::info::ProviderEntry>,
    modules: Vec<crate::modules::ModuleState>,
    native_commands: HashMap<String, PathBuf>,
    readonly: HashSet<String>,
    traps: HashMap<String, String>,
    getopts: crate::shellcmds::Getopts,
    changed_mask: Option<u32>,
    noglob: bool,
    more_options: crate::shell::Options,
    shopt: crate::shopt::Shopt,
    disabled: HashSet<String>,
    attributes: HashMap<String, String>,
    globals: HashSet<String>,
    completions: crate::progcomp::Completions,
    bindings: crate::keys::Bindings,
    dir_stack: Vec<PathBuf>,
    changed_limits: Vec<(char, u64)>,
}

impl Saved {
    fn take(shell: &mut Shell) -> Saved {
        Saved {
            vars: shell.vars.clone(),
            lists: shell.lists.clone(),
            keys: shell.keys.clone(),
            refs: shell.refs.clone(),
            locals: shell.locals.clone(),
            environment: env::vars_os().collect(),
            aliases: shell.aliases.clone(),
            functions: shell.functions.clone(),
            positional_args: shell.positional_args.clone(),
            directory: env::current_dir().ok(),
            prev_dir: shell.prev_dir.clone(),
            logical_dir: shell.logical_dir.clone(),
            options: (
                shell.errexit,
                shell.nounset,
                shell.xtrace,
                shell.pipefail,
                shell.config.auto_snapshot,
            ),
            hooks: shell.hooks.clone(),
            providers: shell.providers.clone(),
            modules: shell.modules.clone(),
            native_commands: shell.native_commands.clone(),
            readonly: shell.readonly.clone(),
            traps: shell.traps.clone(),
            getopts: shell.getopts,
            changed_mask: shell.changed_mask.take(),
            noglob: shell.noglob,
            more_options: shell.options,
            shopt: shell.shopt,
            disabled: shell.disabled.clone(),
            completions: shell.completions.clone(),
            bindings: shell.bindings.clone(),
            attributes: shell.attributes.clone(),
            globals: shell.globals.clone(),
            dir_stack: shell.dir_stack.clone(),
            changed_limits: std::mem::take(&mut shell.changed_limits),
        }
    }

    fn restore(self, shell: &mut Shell) {
        shell.vars = self.vars;
        shell.lists = self.lists;
        shell.keys = self.keys;
        shell.refs = self.refs;
        shell.locals = self.locals;
        restore_environment(self.environment);
        shell.aliases = self.aliases;
        shell.functions = self.functions;
        shell.positional_args = self.positional_args;
        if let Some(dir) = self.directory {
            if env::current_dir().ok().as_ref() != Some(&dir) {
                if let Err(e) = env::set_current_dir(&dir) {
                    errln!("intentshell: cannot go back to {}: {e}", dir.display());
                }
            }
        }
        shell.prev_dir = self.prev_dir;
        shell.logical_dir = self.logical_dir;
        (
            shell.errexit,
            shell.nounset,
            shell.xtrace,
            shell.pipefail,
            shell.config.auto_snapshot,
        ) = self.options;
        shell.hooks = self.hooks;
        shell.providers = self.providers;
        shell.modules = self.modules;
        shell.native_commands = self.native_commands;
        shell.readonly = self.readonly;
        shell.traps = self.traps;
        shell.getopts = self.getopts;
        if let Some(mask) = shell.changed_mask {
            crate::sys::umask(Some(mask));
        }
        shell.changed_mask = self.changed_mask;
        shell.noglob = self.noglob;
        shell.options = self.more_options;
        shell.shopt = self.shopt;
        shell.disabled = self.disabled;
        shell.completions = self.completions;
        shell.bindings = self.bindings;
        shell.attributes = self.attributes;
        shell.globals = self.globals;
        shell.dir_stack = self.dir_stack;
        for (flag, soft) in std::mem::take(&mut shell.changed_limits).into_iter().rev() {
            if let Some((_, hard)) = crate::sys::resource_limit(flag) {
                let _ = crate::sys::set_resource_limit(flag, soft, hard);
            }
        }
        shell.changed_limits = self.changed_limits;
        crate::shellcmds::watch_signals(shell);
    }
}

fn restore_environment(saved: Vec<(OsString, OsString)>) {
    let kept: HashSet<&OsString> = saved.iter().map(|(k, _)| k).collect();
    for (name, _) in env::vars_os() {
        if !kept.contains(&name) {
            env::remove_var(name);
        }
    }
    for (name, value) in &saved {
        if env::var_os(name).as_ref() != Some(value) {
            env::set_var(name, value);
        }
    }
}
