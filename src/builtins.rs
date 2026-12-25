use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ansi::{
    paint, BOLD, BRIGHT_CYAN, BRIGHT_GREEN, BRIGHT_MAGENTA, CYAN, DIM, GREEN, RED, YELLOW,
};
use crate::dryrun::dryrun_command;
use crate::explain::explain_command;
use crate::intent::{handle_intent_interactive, provider_status};
use crate::shell::Shell;
use crate::snapshot::TxKind;
use crate::sys;
use crate::table::{age_seconds, format_bytes, format_relative_time, Table};

const BUILTINS: &[&str] = &[
    "disown",
    "ulimit",
    "declare",
    "typeset",
    "let",
    "mapfile",
    "readarray",
    "pushd",
    "popd",
    "dirs",
    "times",
    "hash",
    "suspend",
    ":",
    "cd",
    "conn",
    "pwd",
    "echo",
    "printf",
    "export",
    "set",
    "unset",
    "alias",
    "unalias",
    "type",
    "which",
    "source",
    ".",
    "exit",
    "true",
    "false",
    "test",
    "[",
    "jobs",
    "fg",
    "bg",
    "wait",
    "read",
    "caller",
    "complete",
    "compgen",
    "compopt",
    "bind",
    "enable",
    "fc",
    "logout",
    "shift",
    "shopt",
    "eval",
    "command",
    "builtin",
    "exec",
    "local",
    "readonly",
    "umask",
    "trap",
    "getopts",
    // IntentShell-native commands
    "explain",
    "dryrun",
    "plan",
    "snap",
    "undo",
    "tx",
    "ai",
    "history",
    "theme",
    "help",
    "intentshell",
    // Structured table builtins
    "files",
    "procs",
    "disk",
    "kernel",
    "env",
    "where",
    "sort-by",
    // Startup files
    "rc",
    // Extensions
    "module",
    "hook",
    "info",
];

pub fn all_builtins() -> &'static [&'static str] {
    BUILTINS
}

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.contains(&name)
}

pub fn run_builtin(shell: &mut Shell, name: &str, args: &[String]) -> i32 {
    match name {
        "cd" => cmd_cd(shell, args),
        "conn" => crate::connections::cmd(shell, args),
        "pwd" => cmd_pwd(shell, args),
        "echo" => cmd_echo(shell, args),
        "printf" => cmd_printf(shell, args),
        "export" => cmd_export(shell, args),
        "set" => cmd_set(shell, args),
        "unset" => cmd_unset(shell, args),
        "alias" => cmd_alias(shell, args),
        "unalias" => {
            for a in args {
                shell.aliases.remove(a);
            }
            0
        }
        "type" | "which" => cmd_type(shell, args),
        "complete" => crate::progcomp::complete(shell, args),
        "compgen" => crate::progcomp::compgen(shell, args),
        "compopt" => crate::progcomp::compopt(shell, args),
        "bind" => crate::keys::bind(shell, args),
        "caller" => crate::scriptcmds::caller(shell, args),
        "enable" => crate::scriptcmds::enable(shell, args),
        "fc" => crate::scriptcmds::fc(shell, args),
        "logout" => crate::scriptcmds::logout(shell, args),
        "shopt" => crate::shopt::cmd_shopt(shell, args),
        "source" | "." => cmd_source(shell, args),
        "exit" => {
            let code = args
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(shell.last_status);
            shell.should_exit = Some(code);
            code
        }
        "true" | ":" => 0,
        "false" => 1,
        "test" | "[" => cmd_test(shell, name, args),
        "jobs" => cmd_jobs(shell),
        "fg" => cmd_fg(shell, args),
        "wait" => cmd_wait(shell, args),
        "bg" => cmd_bg(shell, args),
        "read" => crate::readcmd::read(shell, args),
        "eval" => crate::shellcmds::eval(shell, args),
        "disown" => crate::shellcmds::disown(shell, args),
        "ulimit" => crate::shellcmds::ulimit(shell, args),
        "declare" | "typeset" => crate::morecmds::declare(shell, args),
        "let" => crate::morecmds::let_(shell, args),
        "mapfile" | "readarray" => crate::morecmds::mapfile(shell, args),
        "pushd" => crate::morecmds::pushd(shell, args),
        "popd" => crate::morecmds::popd(shell, args),
        "dirs" => crate::morecmds::dirs(shell, args),
        "times" => crate::morecmds::times(),
        "hash" => crate::morecmds::hash(shell, args),
        "suspend" => crate::morecmds::suspend(args),
        "command" => crate::shellcmds::command(shell, args),
        // Running a command through these is handled by the evaluator.
        "builtin" | "exec" => 0,
        "local" => crate::shellcmds::local(shell, args),
        "readonly" => crate::shellcmds::readonly(shell, args),
        "umask" => crate::shellcmds::umask(shell, args),
        "trap" => crate::shellcmds::trap(shell, args),
        "getopts" => crate::shellcmds::getopts(shell, args),
        "shift" => {
            let n = args
                .first()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            if n <= shell.positional_args.len() {
                shell.positional_args.drain(0..n);
                0
            } else {
                if shell.shopt.is_on("shift_verbose") {
                    errln!("intentshell: shift: {n}: there are not that many arguments");
                }
                1
            }
        }
        "explain" => {
            let input = args.join(" ");
            let target = if input.is_empty() {
                shell.last_command.clone()
            } else {
                input
            };
            out!("{}", explain_command(&target));
            0
        }
        "dryrun" | "plan" => {
            let input = args.join(" ");
            if input.trim().starts_with('?') {
                let q = input.trim().trim_start_matches('?').trim();
                match crate::intent::plan_intent(shell, q) {
                    Ok(p) => {
                        out!("{}", dryrun_command(shell, &p.command));
                        0
                    }
                    Err(e) => {
                        errln!("intentshell: {e}");
                        1
                    }
                }
            } else {
                out!("{}", dryrun_command(shell, &input));
                0
            }
        }
        "snap" => cmd_snap(shell, args),
        "rc" => cmd_rc(shell, args),
        "module" => crate::modules::cmd(shell, args),
        "hook" => crate::hooks::cmd(shell, args),
        "info" => crate::info::cmd(shell, args),
        "undo" => cmd_undo(shell, args),
        "tx" => cmd_tx(shell, args),
        "ai" => cmd_ai(shell, args),
        "history" => cmd_history(shell, args),
        "theme" => cmd_theme(args),
        "files" => cmd_files(args),
        "procs" => cmd_procs(args),
        "disk" => cmd_disk(args),
        "kernel" => crate::kernel::cmd(args),
        "env" => cmd_env(args),
        "where" => crate::filter::cmd_where(args),
        "sort-by" => crate::filter::cmd_sort_by(args),
        "help" => cmd_help(),
        "intentshell" => cmd_intentshell(shell, args),
        _ => 127,
    }
}

fn cmd_cd(shell: &mut Shell, args: &[String]) -> i32 {
    let mut args = args;
    let mut physical = shell.options.physical;
    while let [option, rest @ ..] = args {
        match option.as_str() {
            "-P" => physical = true,
            "-L" => physical = false,
            "--" => {
                args = rest;
                break;
            }
            _ => break,
        }
        args = rest;
    }
    let target = if let Some(arg) = args.first() {
        if arg == "-" {
            let previous = shell.prev_dir.clone();
            match previous.or_else(|| env::var_os("OLDPWD").map(PathBuf::from)) {
                Some(p) => {
                    outln!("{}", p.display());
                    p
                }
                None => {
                    errln!("intentshell: cd: OLDPWD not set");
                    return 1;
                }
            }
        } else {
            let target = PathBuf::from(crate::expand::expand_tilde(arg));
            match in_cdpath(shell, &target) {
                Some(found) => {
                    outln!("{}", found.display());
                    found
                }
                None => target,
            }
        }
    } else {
        sys::home_dir().unwrap_or_else(sys::root_dir)
    };

    i32::from(!enter_directory(shell, "cd", &target, physical))
}

/// Where `cd name` leads by way of `$CDPATH`, if not to `./name`.
fn in_cdpath(shell: &Shell, target: &Path) -> Option<PathBuf> {
    use std::path::Component;
    if !matches!(target.components().next(), Some(Component::Normal(_)))
        || target.starts_with(".")
        || target.to_string_lossy().starts_with("./")
    {
        return None;
    }
    let path = shell.get_var("CDPATH").filter(|p| !p.is_empty())?;
    for dir in env::split_paths(&path) {
        let here = dir.as_os_str().is_empty() || dir == Path::new(".");
        if here && target.is_dir() {
            return None;
        }
        let found = dir.join(target);
        if !here && found.is_dir() {
            return Some(if found.is_absolute() {
                found
            } else {
                without_dots(&shell.pwd().join(found))
            });
        }
    }
    None
}

/// `path` with `.` and `..` worked out from its names alone.
fn without_dots(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// Go to `target` for the builtin `cmd`, or say why not.
pub(crate) fn change_directory(shell: &mut Shell, cmd: &str, target: &Path) -> bool {
    let physical = shell.options.physical;
    enter_directory(shell, cmd, target, physical)
}

/// [`change_directory`], where `..` goes back over a symbolic link and `$PWD`
/// keeps its name, unless `physical`.
fn enter_directory(shell: &mut Shell, cmd: &str, target: &Path, physical: bool) -> bool {
    let current = shell.pwd();
    let logical = (!physical && cfg!(unix)).then(|| without_dots(&current.join(target)));
    let there = logical.as_ref().is_some_and(|dir| {
        // `missing/..` is not a way to stay here.
        target.is_dir() && env::set_current_dir(dir).is_ok()
    });
    let entered = if there {
        Ok(())
    } else {
        env::set_current_dir(target)
    };
    match entered {
        Ok(()) => {
            shell.logical_dir = logical.filter(|_| there);
            if shell.logical_dir.is_none() {
                shell.logical_dir = Some(shell.cwd());
            }
            shell.prev_dir = Some(current.clone());
            let now = shell.pwd();
            env::set_var("OLDPWD", &current);
            if cfg!(unix) {
                env::set_var("PWD", &now);
            }
            let hook_args = [current.display().to_string(), now.display().to_string()];
            crate::hooks::run(shell, "chdir", &hook_args);
            true
        }
        Err(e) => {
            errln!("intentshell: {cmd}: {}: {e}", target.display());
            false
        }
    }
}

fn cmd_pwd(shell: &Shell, args: &[String]) -> i32 {
    let mut physical = shell.options.physical;
    for a in args {
        match a.as_str() {
            "-P" => physical = true,
            "-L" => physical = false,
            _ => {
                errln!("intentshell: pwd: usage: pwd [-L | -P]");
                return 2;
            }
        }
    }
    let dir = if physical { shell.cwd() } else { shell.pwd() };
    outln!("{}", dir.display());
    0
}

fn cmd_echo(shell: &Shell, args: &[String]) -> i32 {
    let mut no_newline = false;
    let mut interpret_escapes = shell.shopt.is_on("xpg_echo");
    let mut start = 0;
    while start < args.len() {
        let letters = args[start].strip_prefix('-').unwrap_or_default();
        if letters.is_empty() || !letters.chars().all(|c| "neE".contains(c)) {
            break;
        }
        for c in letters.chars() {
            match c {
                'n' => no_newline = true,
                c => interpret_escapes = c == 'e',
            }
        }
        start += 1;
    }
    let joined = args[start..].join(" ");
    let out = if interpret_escapes {
        unescape(&joined)
    } else {
        joined
    };
    if no_newline {
        out!("{out}");
    } else {
        outln!("{out}");
    }
    0
}

/// `unset [-v|-f] NAME...`: a variable, or with `-f` a function. Without
/// either, the function goes when there is no such variable.
/// `list[index]` with the index worked out, or `None` for a plain name.
fn settled_item(shell: &mut Shell, name: &str) -> Option<String> {
    let (list, index) = name.strip_suffix(']')?.split_once('[')?;
    crate::parser::is_valid_ident(list)
        .then(|| crate::expand::item_name(shell, list, index.trim_matches('"')))
}

fn cmd_unset(shell: &mut Shell, args: &[String]) -> i32 {
    let (option, names) = match args.first().map(String::as_str) {
        Some(o @ ("-f" | "-v")) => (Some(o), &args[1..]),
        _ => (None, args),
    };
    for name in names {
        let settled = settled_item(shell, name);
        let name = settled.as_ref().unwrap_or(name);
        if name.ends_with(']') {
            shell.unset_var(name);
            continue;
        }
        let is_var = shell.get_var(name).is_some() || shell.get_list(name).is_some();
        if option == Some("-f") || (option.is_none() && !is_var) {
            shell.functions.remove(name);
        }
        if option != Some("-f") {
            shell.unset_var(name);
        }
    }
    0
}

fn cmd_printf(shell: &mut Shell, args: &[String]) -> i32 {
    // `printf -v NAME FORMAT ...` puts the text into NAME.
    let (target, args) = match args {
        [option, name, rest @ ..] if option == "-v" => {
            if !crate::parser::is_valid_ident(name) {
                errln!("intentshell: printf: '{name}' is not a name");
                return 2;
            }
            (Some(name), rest)
        }
        _ => (None, args),
    };
    let args = match args.first() {
        Some(a) if a == "--" => &args[1..],
        _ => args,
    };
    let Some(fmt) = args.first() else {
        return 0;
    };
    let (text, problem) = crate::printf::format(fmt, &args[1..], unescape);
    match target {
        Some(name) => shell.set_var(name, &text),
        None => out!("{text}"),
    }
    match problem {
        Some(p) => {
            errln!("intentshell: printf: {p}");
            1
        }
        None => 0,
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('0') => out.push('\0'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `export [-n] [NAME[=VALUE]...]`, `export -p` to list them as commands.
fn cmd_export(shell: &mut Shell, args: &[String]) -> i32 {
    if args == ["-p"] {
        for (k, v) in env::vars().filter(|(k, _)| crate::parser::is_valid_ident(k)) {
            outln!("export {k}='{}'", v.replace('\'', "'\\''"));
        }
        return 0;
    }
    if let Some(("-n", names)) = args.split_first().map(|(a, rest)| (a.as_str(), rest)) {
        for a in names {
            let (name, value) = match a.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (a.as_str(), None),
            };
            if !crate::parser::is_valid_ident(name) {
                return bad_name("export", a);
            }
            shell.unexport_var(name);
            if let Some(value) = value {
                shell.set_var(name, value);
            }
        }
        return 0;
    }
    let args = match args.first() {
        Some(a) if a == "--" => &args[1..],
        _ => args,
    };
    if args.is_empty() {
        for (k, v) in env::vars() {
            outln!("{k}={v}");
        }
        return 0;
    }
    for a in args {
        if let Some((k, v)) = a.split_once('=') {
            let (k, v) = shell.appending(k, v);
            shell.export_var(k, Some(&v));
        } else if crate::parser::is_valid_ident(a) {
            shell.export_var(a, None);
        } else {
            return bad_name("export", a);
        }
    }
    0
}

/// `export hosts=[a b]` arrives here as `hosts=[a` and `b]`.
fn bad_name(cmd: &str, word: &str) -> i32 {
    errln!("intentshell: {cmd}: '{word}' is not a name (assign a list without {cmd}: NAME=[a b])");
    1
}

fn cmd_set(shell: &mut Shell, args: &[String]) -> i32 {
    // Support: set x = value  OR  set x=value  OR  set  OR  set -e / set +e
    if args.is_empty() {
        let mut keys: Vec<_> = shell.vars.keys().cloned().collect();
        keys.sort();
        for k in keys {
            match shell.get_list(&k) {
                Some(items) => outln!("{k}=[{}]", items.join(" ")),
                None => outln!("{k}={}", shell.vars[&k]),
            }
        }
        return 0;
    }
    if args.len() >= 3 && args[1] == "=" {
        let val = args[2..].join(" ");
        shell.set_var(&args[0], &val);
        return 0;
    }
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a == "--" {
            shell.positional_args = args[i..].to_vec();
            break;
        }
        if let Some((k, v)) = a.split_once('=') {
            let (k, v) = shell.appending(k, v);
            shell.set_var(k, &v);
            continue;
        }
        let on = a.starts_with('-');
        let Some(flags) = a.strip_prefix(['-', '+']) else {
            if !crate::parser::is_valid_ident(a) {
                return bad_name("set", a);
            }
            continue;
        };
        for flag in flags.chars() {
            let name = match flag {
                'e' => "errexit",
                'u' => "nounset",
                'x' => "xtrace",
                'f' => "noglob",
                'a' => "allexport",
                'C' => "noclobber",
                'n' => "noexec",
                'E' => "errtrace",
                'T' => "functrace",
                'm' => "monitor",
                'P' => "physical",
                'v' => "verbose",
                'h' => "hashall",
                'k' => "keyword",
                'p' => "privileged",
                't' => "onecmd",
                'B' => "braceexpand",
                'H' => "histexpand",
                'b' => "notify",
                'o' if args.get(i).is_none() => {
                    print_options(shell, on);
                    continue;
                }
                'o' => {
                    i += 1;
                    args.get(i - 1).map_or("", String::as_str)
                }
                _ => return bad_option(a),
            };
            match name {
                "errexit" => shell.errexit = on,
                "nounset" => shell.nounset = on,
                "xtrace" => shell.xtrace = on,
                "pipefail" => shell.pipefail = on,
                "noglob" => shell.noglob = on,
                "allexport" => shell.options.allexport = on,
                "noclobber" => shell.options.noclobber = on,
                // At the prompt there would be no way back.
                "noexec" => shell.options.noexec = on && !shell.config.interactive,
                "errtrace" => shell.options.errtrace = on,
                "functrace" => shell.options.functrace = on,
                "physical" => shell.options.physical = on,
                "sh" => shell.options.sh = on,
                "verbose" => shell.options.verbose = on,
                "hashall" => shell.options.no_hash = !on,
                "keyword" => shell.options.keyword = on,
                // Comments always are, and `bash` ignores the other one too.
                "interactive-comments" if on => {}
                "nolog" => {}
                "privileged" => shell.options.privileged = on,
                "braceexpand" => shell.options.no_braces = !on,
                "history" => shell.options.no_history = !on,
                "vi" => shell.options.vi = on,
                // The keys of the prompt are those of one or the other.
                "emacs" => shell.options.vi &= !on,
                "histexpand" => shell.options.histexpand = on,
                "notify" => shell.options.notify = on,
                "ignoreeof" => shell.options.ignoreeof = on,
                "onecmd" => {
                    shell.options.onecmd = on;
                    shell.last_line = shell.line;
                }
                // `set +o posix` is how scripts ask for the features of `bash`.
                // It does not take the rules of `sh` away from them.
                "posix" => {
                    shell.options.posix = on;
                    shell.options.sh |= on;
                }
                "monitor" => {
                    if !crate::jobs::monitor(shell, on) {
                        errln!("intentshell: set: there is no job control on this system");
                        return 1;
                    }
                }
                _ => return bad_option(name),
            }
        }
    }
    0
}

/// `shopt -o`: the options of `set -o`, with the letters of `shopt`.
pub(crate) fn shopt_of_set(
    shell: &mut Shell,
    switch: Option<bool>,
    quiet: bool,
    commands: bool,
    names: &[String],
) -> i32 {
    if let Some(on) = switch.filter(|_| !names.is_empty()) {
        let sign = if on { "-o" } else { "+o" };
        let all = names.iter().flat_map(|n| [sign.to_string(), n.clone()]);
        return cmd_set(shell, &all.collect::<Vec<_>>());
    }
    let mut status = 0;
    for (name, on) in options(shell) {
        let shown = match switch {
            Some(wanted) => wanted == on,
            None => names.is_empty() || names.iter().any(|n| n == name),
        };
        if shown && !names.is_empty() && !on {
            status = 1;
        }
        if shown && !quiet {
            print_option(name, on, !commands);
        }
    }
    if let Some(unknown) = names.iter().find(|n| option_is_on(shell, n).is_none()) {
        bad_option(unknown);
        return 1;
    }
    status
}

/// Every option of `set -o`, in order, and whether it is on.
fn options(shell: &Shell) -> Vec<(&'static str, bool)> {
    let o = &shell.options;
    vec![
        ("allexport", o.allexport),
        ("braceexpand", !o.no_braces),
        ("emacs", !o.vi),
        ("errexit", shell.errexit),
        ("errtrace", o.errtrace),
        ("functrace", o.functrace),
        ("hashall", !o.no_hash),
        ("histexpand", o.histexpand),
        ("history", !o.no_history),
        ("ignoreeof", o.ignoreeof),
        ("keyword", o.keyword),
        ("monitor", o.monitor),
        ("noclobber", o.noclobber),
        ("noexec", o.noexec),
        ("noglob", shell.noglob),
        ("notify", o.notify),
        ("nounset", shell.nounset),
        ("onecmd", o.onecmd),
        ("physical", o.physical),
        ("pipefail", shell.pipefail),
        ("posix", o.posix),
        ("privileged", o.privileged),
        ("sh", o.sh),
        ("verbose", o.verbose),
        ("vi", o.vi),
        ("xtrace", shell.xtrace),
    ]
}

/// The names of the options.
pub(crate) fn option_names(shell: &Shell) -> Vec<String> {
    let all = options(shell).into_iter();
    all.map(|(name, _)| name.to_string()).collect()
}

/// Is the option `name` on? `None` if there is no such option.
pub fn option_is_on(shell: &Shell, name: &str) -> Option<bool> {
    let found = options(shell).into_iter().find(|(n, _)| *n == name);
    found.map(|(_, on)| on)
}

/// `set -o` for people, `set +o` as commands.
fn print_options(shell: &Shell, table: bool) {
    for (name, on) in options(shell) {
        print_option(name, on, table);
    }
}

fn print_option(name: &str, on: bool, table: bool) {
    if table {
        outln!("{name:<15} {}", if on { "on" } else { "off" });
    } else {
        outln!("set {}o {name}", if on { '-' } else { '+' });
    }
}

fn bad_option(option: &str) -> i32 {
    errln!("intentshell: set: unsupported option '{option}' (set -o lists them)");
    2
}

fn cmd_alias(shell: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() {
        let mut keys: Vec<_> = shell.aliases.keys().cloned().collect();
        keys.sort();
        for k in keys {
            outln!("alias {k}='{}'", shell.aliases[&k]);
        }
        return 0;
    }
    for a in args {
        if let Some((k, v)) = a.split_once('=') {
            shell.aliases.insert(k.to_string(), v.to_string());
        } else if let Some(val) = shell.aliases.get(a) {
            outln!("alias {a}='{val}'");
        } else {
            errln!("intentshell: alias: {a}: not found");
            return 1;
        }
    }
    0
}

fn cmd_type(shell: &Shell, args: &[String]) -> i32 {
    let mut status = 0;
    for a in args {
        if let Some(al) = shell.aliases.get(a) {
            outln!("{a} is aliased to '{al}'");
        } else if let Some(f) = shell.functions.get(a) {
            outln!("{a} is a shell function\n{}", f.source);
        } else if shell.has_builtin(a) {
            outln!("{a} is a IntentShell builtin");
        } else if let Some(p) = Shell::find_executable(a) {
            outln!("{}", p.display());
        } else {
            errln!("{a}: not found");
            status = 1;
        }
    }
    status
}

/// The file `name` in a directory of `PATH`, for `source`. The current directory
/// comes first, and under `set -o sh` last.
fn found_on_path(shell: &Shell, name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let plain = path.components().count() == 1 && !name.contains(std::path::is_separator);
    if !plain || !shell.shopt.is_on("sourcepath") || (path.is_file() && !shell.options.sh) {
        return None;
    }
    let dirs = env::var_os("PATH")?;
    let mut files = env::split_paths(&dirs).map(|dir| dir.join(name));
    files.find(|file| file.is_file())
}

fn cmd_source(shell: &mut Shell, args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        errln!("intentshell: source: missing filename");
        return 1;
    };
    let expanded = crate::expand::expand_tilde(path);
    let file = found_on_path(shell, &expanded).unwrap_or_else(|| PathBuf::from(&expanded));
    match fs::read_to_string(&file) {
        Ok(content) => {
            // What follows the name are the arguments of the file.
            let outer = (args.len() > 1)
                .then(|| std::mem::replace(&mut shell.positional_args, args[1..].to_vec()));
            let line = shell.line;
            shell
                .calls
                .enter("source", &file.display().to_string(), line);
            let status = crate::exec::eval_script(shell, &content);
            shell.calls.leave();
            shell.line = line;
            if let Some(outer) = outer {
                shell.positional_args = outer;
            }
            // `return` ends the file, not the script or function that reads it.
            let status = shell.return_signal.take().unwrap_or(status);
            crate::exec::run_return_trap(shell);
            status
        }
        Err(e) => {
            errln!("intentshell: source: {expanded}: {e}");
            1
        }
    }
}

fn cmd_test(shell: &Shell, name: &str, args: &[String]) -> i32 {
    let mut slice = args;
    if name == "[" {
        if slice.last().map(|s| s.as_str()) == Some("]") {
            slice = &slice[..slice.len() - 1];
        } else {
            errln!("intentshell: [: missing ']'");
            return 2;
        }
    }
    match crate::test_expr::eval(shell, slice) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            errln!("intentshell: {name}: {e}");
            2
        }
    }
}

fn cmd_jobs(shell: &mut Shell) -> i32 {
    shell.reap_jobs();
    if shell.jobs.is_empty() {
        outln!("{}", paint("No background jobs.", DIM));
        return 0;
    }
    for j in &shell.jobs {
        let state = if j.stopped { "stopped" } else { "running" };
        outln!("[{}] {}  {state}  {}", j.id, j.pid, j.command);
    }
    0
}

/// The job that `fg` or `bg` means: the one named, or else the last stopped
/// one, or else the last one.
fn chosen_job(shell: &Shell, args: &[String]) -> Option<usize> {
    match args.first().map(String::as_str) {
        None | Some("%%" | "%+") => shell
            .jobs
            .iter()
            .rposition(|j| j.stopped)
            .or_else(|| shell.jobs.len().checked_sub(1)),
        Some(s) => {
            let id: usize = s.trim_start_matches('%').parse().ok()?;
            shell.jobs.iter().position(|j| j.id == id)
        }
    }
}

fn cmd_fg(shell: &mut Shell, args: &[String]) -> i32 {
    shell.reap_jobs();
    let Some(pos) = chosen_job(shell, args) else {
        errln!("intentshell: fg: no matching job");
        return 1;
    };
    let job = shell.jobs.remove(pos);
    outln!("{}", job.command);
    crate::ioctx::flush();
    crate::jobs::resume_foreground(shell, job)
}

fn cmd_bg(shell: &mut Shell, args: &[String]) -> i32 {
    shell.reap_jobs();
    let Some(pos) = chosen_job(shell, args) else {
        errln!("intentshell: bg: no matching job");
        return 1;
    };
    let id = shell.jobs[pos].id;
    crate::jobs::resume_background(shell, id);
    0
}

/// `wait [%JOB|PID ...]`: until the jobs end. The status is that of the last
/// one named, or 0 when none is.
fn cmd_wait(shell: &mut Shell, args: &[String]) -> i32 {
    let mut status = 0;
    // A signal that has a trap ends the wait, and then the trap runs.
    let trapped = || sys::signal_waiting().filter(|s| *s != "CHLD");
    let mut args = args;
    if args.first().is_some_and(|a| a == "-n") {
        args = &[];
        status = loop {
            if !shell.job_statuses.is_empty() {
                break shell.job_statuses.remove(0).1;
            }
            if !shell.jobs.iter().any(|j| !j.stopped) {
                break 127;
            }
            if trapped().is_some() || sys::interrupted() {
                break 0;
            }
            pause(shell);
        };
    } else if args.is_empty() {
        while trapped().is_none() && shell.jobs.iter().any(|j| !j.stopped) && !sys::interrupted() {
            pause(shell);
        }
        shell.job_statuses.clear();
    }
    for a in args {
        let named = |j: &crate::shell::Job| match a.strip_prefix('%') {
            Some(n) => n.parse() == Ok(j.id),
            None => a.parse() == Ok(j.pid),
        };
        while trapped().is_none()
            && shell.jobs.iter().any(|j| named(j) && !j.stopped)
            && !sys::interrupted()
        {
            pause(shell);
        }
        if trapped().is_some() {
            break;
        }
        status = match shell.job_statuses.iter().position(|(j, _)| named(j)) {
            Some(i) => shell.job_statuses.remove(i).1,
            None => {
                if shell.jobs.iter().any(&named) {
                    sys::STOPPED_STATUS
                } else {
                    errln!("intentshell: wait: {a}: no such job");
                    127
                }
            }
        };
    }
    if let Some(number) = trapped().and_then(sys::signal_number) {
        status = 128 + number;
    }
    // Ctrl-C at the prompt; a script is ended by it anyway.
    if sys::interrupted() {
        status = 130;
    }
    status
}

fn pause(shell: &mut Shell) {
    shell.reap_jobs();
    if !shell.jobs.is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `snap prune [--days N] [--all] [--dry-run]`
fn snap_prune(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut days, mut manual, mut dry_run) = (30u64, false, false);
    let mut args = args.iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--all" => manual = true,
            "--dry-run" => dry_run = true,
            "--days" => match args.next().and_then(|d| d.parse().ok()) {
                Some(d) => days = d,
                None => {
                    errln!("intentshell: snap prune: --days needs a number");
                    return 2;
                }
            },
            _ => {
                errln!("intentshell: snap prune [--days N] [--all] [--dry-run]");
                return 2;
            }
        }
    }
    // One past now, so that `--days 0` includes what was just recorded.
    let before = (crate::history::now_unix() + 1).saturating_sub(days.saturating_mul(86_400));
    let grace = std::time::Duration::from_secs(60);
    match shell.snapshots.prune(before, manual, grace, dry_run) {
        Ok(p) => {
            outln!(
                "{} {} record(s) and {} stored file(s), {}",
                if dry_run { "Would remove" } else { "Removed" },
                p.transactions,
                p.blobs,
                format_bytes(p.bytes)
            );
            0
        }
        Err(e) => {
            errln!("intentshell: snap prune: {e}");
            1
        }
    }
}

fn cmd_snap(shell: &mut Shell, args: &[String]) -> i32 {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("list");
    match sub {
        "on" => {
            shell.config.auto_snapshot = true;
            outln!("{} auto-snapshot enabled", paint("●", GREEN));
            0
        }
        "off" => {
            shell.config.auto_snapshot = false;
            outln!("{} auto-snapshot disabled", paint("○", YELLOW));
            0
        }
        "status" => {
            let (blobs, bytes) = shell.snapshots.total_store_size();
            let txs = shell.snapshots.list_transactions();
            outln!(
                "Auto-snap: {}  |  Transactions: {}  |  Blobs: {} ({})  |  Store: {}",
                if shell.config.auto_snapshot {
                    paint("ON", GREEN)
                } else {
                    paint("OFF", YELLOW)
                },
                txs.len(),
                blobs,
                format_bytes(bytes),
                shell.snapshots.root.display()
            );
            0
        }
        "save" | "create" => {
            let label = if args.len() > 1 {
                args[1..].join(" ")
            } else {
                "manual checkpoint".to_string()
            };
            let cwd = shell.cwd();
            match shell.snapshots.capture_directory(
                &cwd,
                &label,
                shell.config.auto_snapshot_max_bytes,
            ) {
                Ok(tx) => {
                    outln!(
                        "{} Saved snapshot {} ({} entries) — \"{}\"",
                        paint("✓", BRIGHT_GREEN),
                        paint(&tx.id, BOLD),
                        tx.entries.len(),
                        tx.label
                    );
                    0
                }
                Err(e) => {
                    errln!("{} snap save failed: {e}", paint("intentshell:", RED));
                    1
                }
            }
        }
        "list" | "ls" => {
            let json = args.iter().any(|a| a == "--json");
            let txs: Vec<_> = shell
                .snapshots
                .list_transactions()
                .into_iter()
                .filter(|t| t.kind == TxKind::Snapshot)
                .collect();
            let mut tbl = Table::new(vec!["ID", "Label", "Items", "Created", "Directory"]);
            for t in txs.iter().rev() {
                tbl.add_row(vec![
                    t.id.clone(),
                    t.label.clone(),
                    t.entries.len().to_string(),
                    format_relative_time(t.timestamp),
                    t.cwd.clone(),
                ]);
                tbl.set_exact(3, age_seconds(t.timestamp));
            }
            tbl.emit(json);
            0
        }
        "restore" => {
            let Some(id) = args.get(1) else {
                errln!("intentshell: snap restore <id>");
                return 1;
            };
            match shell.snapshots.restore_tx(id, false) {
                Ok((tx, restored, removed)) => {
                    outln!(
                        "{} Restored {} (\"{}\"): {restored} restored, {removed} removed",
                        paint("✓", BRIGHT_GREEN),
                        paint(&tx.id, BOLD),
                        tx.label
                    );
                    0
                }
                Err(e) => {
                    errln!("{} {e}", paint("intentshell:", RED));
                    1
                }
            }
        }
        "prune" => snap_prune(shell, &args[1..]),
        "drop" | "rm" | "delete" => {
            let Some(id) = args.get(1) else {
                errln!("intentshell: snap drop <id>");
                return 1;
            };
            match shell.snapshots.delete_tx(id) {
                Ok(()) => {
                    outln!("{} Dropped {id}", paint("✓", GREEN));
                    0
                }
                Err(e) => {
                    errln!("intentshell: {e}");
                    1
                }
            }
        }
        _ => {
            outln!("Usage: snap <save [label] | list [--json] | restore <id> | drop <id> | on | off | status>");
            1
        }
    }
}

fn cmd_undo(shell: &mut Shell, args: &[String]) -> i32 {
    let target_id = if let Some(id) = args.first() {
        id.clone()
    } else {
        match shell.snapshots.last_undoable_tx() {
            Some(tx) => tx.id,
            None => {
                outln!("{}", paint("Nothing to undo.", DIM));
                return 0;
            }
        }
    };

    match shell.snapshots.restore_tx(&target_id, true) {
        Ok((tx, restored, removed)) => {
            outln!(
                "{} Undid {} ({}) — {restored} restored, {removed} removed",
                paint("↺", BRIGHT_GREEN),
                paint(&tx.id, BOLD),
                paint(&tx.command, CYAN)
            );
            if tx.kept > 0 {
                outln!(
                    "  {} item(s) added after the command are still there",
                    tx.kept
                );
            }
            0
        }
        Err(e) => {
            errln!("{} undo failed: {e}", paint("intentshell:", RED));
            1
        }
    }
}

fn cmd_tx(shell: &mut Shell, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    if args.first().map(|s| s.as_str()) == Some("show") {
        let Some(id) = args.get(1) else {
            errln!("intentshell: tx show <id>");
            return 1;
        };
        match shell.snapshots.load_tx(id) {
            Ok(tx) => {
                if !crate::ioctx::table_wanted() {
                    outln!(
                        "{}  {:?}  {}  {}",
                        paint(&tx.id, &format!("{BOLD}{BRIGHT_CYAN}")),
                        tx.kind,
                        if tx.undone {
                            paint("[undone]", DIM)
                        } else {
                            paint("[active]", GREEN)
                        },
                        format_relative_time(tx.timestamp)
                    );
                    outln!("  command: {}", tx.command);
                    outln!("  cwd:     {}", tx.cwd);
                }
                let mut tbl = Table::new(vec!["Kind", "Size", "Path"]);
                for e in &tx.entries {
                    tbl.add_row(vec![
                        format!("{:?}", e.kind),
                        format_bytes(e.size),
                        e.path.clone(),
                    ]);
                    tbl.set_exact(1, e.size as f64);
                }
                tbl.emit(false);
                return 0;
            }
            Err(e) => {
                errln!("intentshell: {e}");
                return 1;
            }
        }
    }

    let txs = shell.snapshots.list_transactions();
    let mut tbl = Table::new(vec!["ID", "Kind", "State", "When", "Items", "Command"]);
    for t in txs.iter().rev().take(row_limit(30)) {
        let state = if t.undone { "undone" } else { "active" };
        tbl.add_row(vec![
            t.id.clone(),
            format!("{:?}", t.kind),
            state.to_string(),
            format_relative_time(t.timestamp),
            t.entries.len().to_string(),
            t.command.clone(),
        ]);
        tbl.set_exact(3, age_seconds(t.timestamp));
    }
    tbl.emit(json);
    0
}

fn cmd_ai(shell: &mut Shell, args: &[String]) -> i32 {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("status");
    match sub {
        "status" => {
            let st = provider_status(shell);
            outln!(
                "{} active provider: {}  —  {}",
                paint("✦", BRIGHT_MAGENTA),
                paint(&st.active, &format!("{BOLD}{BRIGHT_CYAN}")),
                st.details
            );
            if let Ok(to) = crate::ai::resolve(shell) {
                for (path, read) in &to.files {
                    let note = if *read { "read" } else { "not found" };
                    outln!("  config: {} ({note})", path.display());
                }
            }
            outln!(
                "  auto-intent: {}  (toggle with `ai auto on|off`)",
                if shell.config.auto_intent {
                    paint("ON", GREEN)
                } else {
                    paint("OFF", YELLOW)
                }
            );
            0
        }
        "provider" => {
            if let Some(p) = args.get(1) {
                let Some(p) = crate::ai::known_provider(p) else {
                    errln!(
                        "intentshell: ai: unknown provider '{p}' (auto, {} or offline)",
                        crate::ai::provider_names(", ")
                    );
                    return 1;
                };
                outln!("{} LLM provider set to '{p}'", paint("✦", BRIGHT_MAGENTA));
                shell.config.llm_provider = p;
                0
            } else {
                outln!("{}", shell.config.llm_provider);
                0
            }
        }
        "model" => {
            if let Some(m) = args.get(1) {
                shell.config.llm_model = Some(m.clone());
                outln!("{} LLM model set to '{m}'", paint("✦", BRIGHT_MAGENTA));
                0
            } else {
                outln!(
                    "{}",
                    shell.config.llm_model.as_deref().unwrap_or("(default)")
                );
                0
            }
        }
        "auto" => match args.get(1).map(|s| s.as_str()) {
            Some("on") => {
                shell.config.auto_intent = true;
                outln!("auto-intent ON");
                0
            }
            Some("off") => {
                shell.config.auto_intent = false;
                outln!("auto-intent OFF");
                0
            }
            _ => {
                outln!(
                    "{}",
                    if shell.config.auto_intent {
                        "on"
                    } else {
                        "off"
                    }
                );
                0
            }
        },
        "chat" => crate::aichat::chat(shell, &args[1..]),
        "setup" => crate::aichat::setup(shell, &args[1..]),
        "test" => crate::aichat::test(shell),
        "ask" => {
            let q = args[1..].join(" ");
            handle_intent_interactive(shell, &q)
        }
        _ => {
            outln!("Usage: ai <status | setup [provider] | test | chat [-] [--with topics] [prompt] | ask <goal> | provider <auto|{}|offline> | model <name> | auto <on|off>>", crate::ai::provider_names("|"));
            1
        }
    }
}

fn cmd_history(shell: &mut Shell, args: &[String]) -> i32 {
    if args.first().map(|s| s.as_str()) == Some("clear") {
        shell.history.clear();
        outln!("History cleared.");
        return 0;
    }
    let json = args.iter().any(|a| a == "--json");
    let query = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| s.as_str());
    if let Some(q) = query {
        let matches = shell.history.search_fuzzy(q);
        let mut tbl = Table::new(vec!["When", "Exit", "Command"]);
        for e in matches.into_iter().take(row_limit(40)) {
            tbl.add_row(vec![
                format_relative_time(e.timestamp),
                e.exit_code.to_string(),
                e.command.clone(),
            ]);
            tbl.set_exact(0, age_seconds(e.timestamp));
        }
        tbl.emit(json);
        return 0;
    }
    let start = shell.history.entries.len().saturating_sub(row_limit(40));
    let mut tbl = Table::new(vec!["#", "When", "Exit", "Command"]);
    for (idx, e) in shell.history.entries.iter().enumerate().skip(start) {
        let code = if e.exit_code == 0 {
            paint("0", GREEN)
        } else {
            paint(&e.exit_code.to_string(), RED)
        };
        tbl.add_row(vec![
            (idx + 1).to_string(),
            format_relative_time(e.timestamp),
            code,
            e.command.clone(),
        ]);
        tbl.set_exact(1, age_seconds(e.timestamp));
    }
    tbl.emit(json);
    0
}

/// Tables that show only the top rows give `where` and `sort-by` all of them.
fn row_limit(shown: usize) -> usize {
    if crate::ioctx::table_wanted() {
        usize::MAX
    } else {
        shown
    }
}

fn cmd_files(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let show_all = args.iter().any(|a| a == "-a" || a == "--all");
    let target = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| PathBuf::from(crate::expand::expand_tilde(s)))
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let Ok(entries) = fs::read_dir(&target) else {
        errln!("intentshell: files: cannot read '{}'", target.display());
        return 1;
    };

    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !show_all && name.starts_with('.') {
            continue;
        }
        let meta = match fs::symlink_metadata(entry.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let ft = meta.file_type();
        let kind = if ft.is_dir() {
            "dir"
        } else if ft.is_symlink() {
            "link"
        } else {
            "file"
        };
        let styled_name = if ft.is_dir() {
            paint(&format!("{name}/"), &format!("{BOLD}{BRIGHT_CYAN}"))
        } else if ft.is_symlink() {
            paint(&name, MAGENTA)
        } else if sys::is_executable(&entry.path(), &meta) {
            paint(&name, BRIGHT_GREEN)
        } else {
            name.clone()
        };
        let mode = sys::mode_display(&meta);
        let size = if ft.is_dir() {
            "-".to_string()
        } else {
            format_bytes(meta.len())
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        rows.push((
            ft.is_dir(),
            name,
            kind.to_string(),
            styled_name,
            mode,
            size,
            format_relative_time(mtime),
            (!ft.is_dir()).then_some(meta.len()),
            mtime,
        ));
    }

    rows.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });

    let mut tbl = Table::new(vec!["Name", "Type", "Mode", "Size", "Modified"]);
    for (_, _, kind, styled_name, mode, size, modified, bytes, mtime) in rows {
        tbl.add_row(vec![styled_name, kind, mode, size, modified]);
        if let Some(b) = bytes {
            tbl.set_exact(3, b as f64);
        }
        if mtime > 0 {
            tbl.set_exact(4, age_seconds(mtime));
        }
    }
    tbl.emit(json);
    0
}

fn cmd_procs(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let filter = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| s.to_lowercase());
    let procs = match crate::sysinfo::processes() {
        Ok(p) => p,
        Err(e) => {
            errln!("intentshell: procs: {e}");
            return 1;
        }
    };
    let mut rows: Vec<_> = procs
        .into_iter()
        .filter(|p| match &filter {
            Some(f) => p.command.to_lowercase().contains(f) || p.pid.contains(f),
            None => true,
        })
        .collect();
    rows.sort_by(|a, b| {
        b.cpu
            .unwrap_or(0.0)
            .partial_cmp(&a.cpu.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut tbl = Table::new(vec!["PID", "CPU", "MEM", "Command"]);
    for p in rows.into_iter().take(row_limit(25)) {
        let cpu = p
            .cpu
            .map(|c| format!("{c}%"))
            .unwrap_or_else(|| "-".to_string());
        tbl.add_row(vec![
            p.pid,
            cpu,
            p.mem.unwrap_or_else(|| "-".to_string()),
            p.command,
        ]);
    }
    tbl.emit(json);
    0
}

fn cmd_disk(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let disks = match crate::sysinfo::disks() {
        Ok(d) => d,
        Err(e) => {
            errln!("intentshell: disk: {e}");
            return 1;
        }
    };
    let mut tbl = Table::new(vec![
        "Filesystem",
        "Size",
        "Used",
        "Avail",
        "Use%",
        "Mounted",
    ]);
    for d in disks {
        tbl.add_row(vec![
            d.filesystem,
            d.size,
            d.used,
            d.avail,
            d.use_pct,
            d.mount,
        ]);
    }
    tbl.emit(json);
    0
}

fn cmd_rc(shell: &Shell, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let mut tbl = Table::new(vec!["File", "Kind", "Status"]);
    for e in &shell.rc_report {
        tbl.add_row(vec![
            e.path.display().to_string(),
            e.kind.to_string(),
            e.status.label(),
        ]);
    }
    tbl.emit(json);
    0
}

fn cmd_env(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let filter = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| s.to_lowercase());
    let mut pairs: Vec<(String, String)> = env::vars().collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    let mut tbl = Table::new(vec!["Variable", "Value"]);
    for (k, v) in pairs {
        if let Some(ref f) = filter {
            if !k.to_lowercase().contains(f) && !v.to_lowercase().contains(f) {
                continue;
            }
        }
        let val = if k.contains("KEY")
            || k.contains("TOKEN")
            || k.contains("SECRET")
            || k.contains("PASS")
        {
            "••••••••".to_string()
        } else {
            v
        };
        tbl.add_row(vec![k, val]);
    }
    tbl.emit(json);
    0
}

fn cmd_intentshell(shell: &Shell, args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        Some("version") | Some("-v") | Some("--version") => {
            outln!("intentshell {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => {
            let (blobs, bytes) = shell.snapshots.total_store_size();
            let st = provider_status(shell);
            outln!(
                "{} {}  ({})",
                paint("IntentShell", &format!("{BOLD}{BRIGHT_MAGENTA}")),
                env!("CARGO_PKG_VERSION"),
                if cfg!(target_os = "macos") {
                    "macOS"
                } else {
                    "Linux"
                }
            );
            outln!("  home:         {}", shell.intentshell_home.display());
            outln!(
                "  auto-snap:    {} ({} blobs, {})",
                if shell.config.auto_snapshot {
                    "ON"
                } else {
                    "OFF"
                },
                blobs,
                format_bytes(bytes)
            );
            outln!("  intent:       {} ({})", st.active, st.details);
            outln!("  history:      {} entries", shell.history.entries.len());
            0
        }
    }
}

fn cmd_theme(args: &[String]) -> i32 {
    use crate::theme;
    let json = args.iter().any(|a| a == "--json");
    let rest: Vec<&str> = args
        .iter()
        .filter(|a| *a != "--json")
        .map(|s| s.as_str())
        .collect();
    let tc = theme::truecolor();
    match rest.as_slice() {
        [] | ["list"] | ["ls"] => {
            let active = theme::active().name;
            if json {
                let items: Vec<_> = theme::all()
                    .iter()
                    .map(|t| {
                        serde_json::json!({
                            "name": t.name,
                            "description": t.description,
                            "dark": t.dark,
                            "active": t.name == active,
                        })
                    })
                    .collect();
                outln!(
                    "{}",
                    serde_json::to_string_pretty(&items).unwrap_or_default()
                );
                return 0;
            }
            let mut tbl = Table::new(vec!["", "Theme", "Description", "Palette"]);
            for t in theme::all() {
                let palette = if crate::ansi::color_enabled() {
                    theme::swatch(t, tc)
                } else {
                    String::new()
                };
                tbl.add_row(vec![
                    if t.name == active {
                        "*".to_string()
                    } else {
                        String::new()
                    },
                    t.name.to_string(),
                    t.description.to_string(),
                    palette,
                ]);
            }
            tbl.emit(false);
            if !crate::ioctx::table_wanted() {
                outln!("Switch with `theme NAME`; set INTENTSHELL_THEME or put `theme NAME` in config.intentshell to keep it.");
            }
            0
        }
        ["show"] | ["current"] => {
            let t = theme::active();
            if json {
                outln!(
                    "{}",
                    serde_json::json!({"name": t.name, "description": t.description, "dark": t.dark})
                );
            } else {
                outln!("{}", t.name);
            }
            0
        }
        ["preview", name] => match theme::find(name) {
            Some(t) => {
                theme_preview(t, tc);
                0
            }
            None => theme_unknown(name),
        },
        ["set", name] | [name] => {
            if theme::set_active(name) {
                outln!("Theme set to {}.", theme::active().name);
                theme_preview(theme::active(), tc);
                0
            } else {
                theme_unknown(name)
            }
        }
        _ => {
            errln!("theme: usage: theme [list | show | preview NAME | NAME] [--json]");
            2
        }
    }
}

fn theme_unknown(name: &str) -> i32 {
    let names: Vec<&str> = crate::theme::all().iter().map(|t| t.name).collect();
    errln!(
        "theme: unknown theme '{name}' (available: {})",
        names.join(", ")
    );
    1
}

fn theme_preview(t: &crate::theme::Theme, tc: bool) {
    if !crate::ansi::color_enabled() {
        return;
    }
    let sample = format!(
        "{BOLD}{CYAN}~/src{RESET} {YELLOW}\u{23c7} main{RESET} {BOLD}{CYAN}\u{276f}{RESET} {GREEN}ls{RESET} {BRIGHT_BLUE}-la{RESET} {GREEN}./dist{RESET} {BOLD}{YELLOW}|{RESET} {BRIGHT_CYAN}grep{RESET} foo   {GREEN}SAFE{RESET} {YELLOW}CAUTION{RESET} {BRIGHT_RED}DANGEROUS{RESET}",
        BOLD = crate::ansi::BOLD,
        RESET = crate::ansi::RESET,
        CYAN = CYAN,
        YELLOW = YELLOW,
        GREEN = GREEN,
        BRIGHT_BLUE = crate::ansi::BRIGHT_BLUE,
        BRIGHT_CYAN = BRIGHT_CYAN,
        BRIGHT_RED = crate::ansi::BRIGHT_RED,
    );
    outln!("  {}", crate::theme::apply_to(t, &sample, tc));
}

fn cmd_help() -> i32 {
    outln!(
        "{}",
        paint(
            "IntentShell — Intent-Aware, Snapshot-Safe Shell",
            &format!("{BOLD}{BRIGHT_MAGENTA}")
        )
    );
    outln!(
        "{}",
        paint(
            "────────────────────────────────────────────────────────",
            DIM
        )
    );
    outln!(
        "  {} <query>           Plan & run natural language (e.g. `? find large rs files`)",
        paint("?", BRIGHT_MAGENTA)
    );
    outln!(
        "  {} <cmd>       Explain any command, pipeline, flags, and safety risks",
        paint("explain", BRIGHT_CYAN)
    );
    outln!(
        "  {} <cmd>        Preview filesystem impact without touching disk",
        paint("dryrun", BRIGHT_CYAN)
    );
    outln!(
        "  {} [id]           Roll back last auto-snapshotted file transaction",
        paint("undo", BRIGHT_GREEN)
    );
    outln!(
        "  {} <subcmd>       Snapshots: save [label], list, restore <id>, drop <id>, on/off",
        paint("snap", BRIGHT_GREEN)
    );
    outln!(
        "  {} [show <id>]      Inspect recorded filesystem transactions (--json)",
        paint("tx", BRIGHT_GREEN)
    );
    outln!(
        "  {} [--json]            Startup files considered, and whether they loaded",
        paint("rc", CYAN)
    );
    outln!(
        "  {} <subcmd>        Modules: list, load, unload, enable, new, ...",
        paint("module", CYAN)
    );
    outln!(
        "  {} <subcmd>          Hooks the core fires: list, events, add, rm, run",
        paint("hook", CYAN)
    );
    outln!(
        "  {} [name[.key]]      System info: os, cpu, memory, load, uptime, procs, disk, ... (--json)",
        paint("info", CYAN)
    );
    outln!(
        "  {} <subcmd>         Named SSH/database connections: list, show, add, run, files",
        paint("conn", CYAN)
    );
    outln!(
        "  {} <subcmd>         AI: setup, test, chat, ask, status, provider, model, auto",
        paint("ai", BRIGHT_MAGENTA)
    );
    outln!(
        "  {} [query]     Search command history (--json, clear)",
        paint("history", CYAN)
    );
    outln!(
        "  {} [name]        List or switch color themes (list, preview NAME, --json)",
        paint("theme", CYAN)
    );
    outln!(
        "  {} [-a] [--json] Structured directory listing (aliased as `ll`)",
        paint("files", CYAN)
    );
    outln!(
        "  {} [filter]      Structured process table (--json)",
        paint("procs", CYAN)
    );
    outln!(
        "  {} [--json]       Structured disk space overview",
        paint("disk", CYAN)
    );
    outln!(
        "  {} [...]        Kernel facts, modules, settings and log",
        paint("kernel", CYAN)
    );
    outln!(
        "  {} [filter]        Structured environment table (masks secrets)",
        paint("env", CYAN)
    );
    outln!(
        "  {} <test>        Filter a table (e.g. `files | where size > 1mb`)",
        paint("where", CYAN)
    );
    outln!(
        "  {} <column>    Sort a table; -r starts with the highest",
        paint("sort-by", CYAN)
    );
    outln!(
        "  {}                IntentShell diagnostics & configuration summary",
        paint("intentshell", CYAN)
    );
    outln!();
    outln!("{}", paint("REPL Shortcuts:", BOLD));
    outln!("  Tab               Context-aware completion (paths, PATH, git, intentshell)");
    outln!("  Right / Ctrl+F    Accept ghost autosuggestion from history");
    outln!("  Ctrl+R            Interactive fuzzy history search");
    outln!("  Ctrl+X / Alt+E    Explain current command line without running");
    outln!("  Up / Down         Prefix-aware history navigation");
    outln!("  Ctrl+A / Ctrl+E   Jump to start / end of line");
    outln!("  Ctrl+W / K / U    Delete word / to end / to start");
    outln!("  Ctrl+L / C / D    Clear screen / cancel line / exit");
    0
}

use crate::ansi::MAGENTA;
