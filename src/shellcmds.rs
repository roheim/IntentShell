//! The `sh` builtins that manage the shell itself: `eval`, `command`, `local`,
//! `readonly`, `umask`, `trap` and `getopts`.

use crate::shell::Shell;
use crate::sys;

/// `eval ARG...`: run the arguments, joined by spaces, as a script.
pub fn eval(shell: &mut Shell, args: &[String]) -> i32 {
    let input = args.join(" ");
    if input.trim().is_empty() {
        return 0;
    }
    let script = match crate::parser::parse_script(&input) {
        Ok(script) => script,
        Err(e) => {
            errln!("intentshell: eval: {e}");
            return 2;
        }
    };
    // As if written here, so `return`, `break` and `continue` reach outside.
    crate::exec::exec_block(shell, &script.statements)
}

/// `command -v NAME...` and `command -V NAME...`. Running a command with
/// `command NAME` is handled by the evaluator.
pub fn command(shell: &mut Shell, args: &[String]) -> i32 {
    let (verbose, names) = match args.first().map(String::as_str) {
        None | Some("-p") => return 0,
        Some("-v" | "-pv") => (false, &args[1..]),
        Some("-V" | "-pV") => (true, &args[1..]),
        Some(other) => {
            errln!("intentshell: command: unsupported option '{other}'");
            return 2;
        }
    };
    let mut status = 0;
    for name in names {
        let alias = shell.aliases.get(name);
        let found = if let Some(text) = alias {
            Some((
                format!("alias {name}='{text}'"),
                format!("is aliased to '{text}'"),
            ))
        } else if shell.functions.contains_key(name) {
            Some((name.clone(), "is a shell function".to_string()))
        } else if crate::builtins::is_builtin(name) {
            Some((name.clone(), "is a IntentShell builtin".to_string()))
        } else {
            Shell::find_executable(name).map(|p| {
                let p = p.display().to_string();
                (p.clone(), format!("is {p}"))
            })
        };
        match found {
            Some((short, _)) if !verbose => outln!("{short}"),
            Some((_, long)) => outln!("{name} {long}"),
            None => {
                if verbose {
                    errln!("{name}: not found");
                }
                status = 1;
            }
        }
    }
    status
}

/// `local NAME[=value]...` in a function. What a function changes is undone
/// when it returns anyway, so this only gives the variable its value.
pub fn local(shell: &mut Shell, args: &[String]) -> i32 {
    if shell.function_depth == 0 {
        errln!("intentshell: local: can only be used in a function");
        return 1;
    }
    // `local -A m`, `local -n r=name`: as `declare` does it.
    if args.first().is_some_and(|a| a.starts_with(['-', '+'])) {
        return crate::morecmds::declare(shell, args);
    }
    for a in args {
        let assignment = a.split_once('=').map(|(k, v)| shell.appending(k, v));
        match assignment.as_ref().map(|(k, v)| (*k, v.as_str())) {
            Some((name, value)) if crate::parser::is_valid_ident(name) => {
                shell.note_local(name);
                shell.set_var(name, value)
            }
            None if crate::parser::is_valid_ident(a) => {
                shell.note_local(a);
                // Unset inside the function, whatever it was outside.
                shell.vars.remove(a);
                shell.lists.remove(a);
                shell.keys.remove(a);
                shell.refs.remove(a);
            }
            _ => {
                errln!("intentshell: local: '{a}' is not a name");
                return 1;
            }
        }
    }
    0
}

/// `readonly NAME[=value]...`, or with no argument a list of them.
pub fn readonly(shell: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() || args == ["-p"] {
        let mut names: Vec<_> = shell.readonly.iter().cloned().collect();
        names.sort();
        for name in names {
            match shell.get_var(&name) {
                Some(v) => outln!("readonly {name}={v}"),
                None => outln!("readonly {name}"),
            }
        }
        return 0;
    }
    // `readonly -a NAME` and `-A`: what it holds says that already.
    let options = args.iter().take_while(|a| a.starts_with('-')).count();
    for a in &args[options..] {
        let assignment = a.split_once('=').map(|(k, v)| shell.appending(k, v));
        let (name, value) = match assignment.as_ref() {
            Some((name, value)) => (*name, Some(value.as_str())),
            None => (a.as_str(), None),
        };
        if !crate::parser::is_valid_ident(name) {
            errln!("intentshell: readonly: '{a}' is not a name");
            return 1;
        }
        if let Some(value) = value {
            shell.set_var(name, value);
        }
        shell.readonly.insert(name.to_string());
    }
    0
}

/// `umask [-p] [-S] [MODE]`, with the mode in octal or as in `u=rwx,g-w`.
pub fn umask(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut letters, mut command) = (false, false);
    let mut args = args;
    while let [option, rest @ ..] = args {
        match option.as_str() {
            "-S" => letters = true,
            "-p" => command = true,
            "-pS" | "-Sp" => (letters, command) = (true, true),
            _ => break,
        }
        args = rest;
    }
    let Some(now) = sys::umask(None) else {
        errln!("intentshell: umask: not supported on this system");
        return 1;
    };
    let mut mask = now;
    if let Some(mode) = args.first() {
        let octal = u32::from_str_radix(mode, 8).ok().filter(|m| *m <= 0o777);
        match octal.or_else(|| symbolic_mask(mode, now)) {
            Some(new) => mask = new,
            None => {
                errln!("intentshell: umask: '{mode}' is not a mode such as 022 or u=rwx,g=rx");
                return 1;
            }
        }
        sys::umask(Some(mask));
        shell.changed_mask.get_or_insert(now);
        if !letters {
            return 0;
        }
    }
    let text = match letters {
        true => symbolic(mask),
        false => format!("{mask:04o}"),
    };
    match command {
        true if letters => outln!("umask -S {text}"),
        true => outln!("umask {text}"),
        false => outln!("{text}"),
    }
    0
}

/// What the mask lets through: `u=rwx,g=rx,o=rx`.
fn symbolic(mask: u32) -> String {
    let part = |(who, shift): (char, u32)| {
        let letters = [(4, 'r'), (2, 'w'), (1, 'x')];
        let given = letters.iter().filter(|(bit, _)| mask >> shift & bit == 0);
        format!("{who}={}", given.map(|(_, c)| *c).collect::<String>())
    };
    [('u', 6), ('g', 3), ('o', 0)].map(part).join(",")
}

/// The mask after `u=rwx,g+w,o-x`, which names what is let through.
fn symbolic_mask(mode: &str, mask: u32) -> Option<u32> {
    let mut given = !mask & 0o777;
    for clause in mode.split(',') {
        let at = clause.find(['=', '+', '-'])?;
        let mut who = 0;
        for c in clause[..at].chars() {
            who |= match c {
                'u' => 0o700,
                'g' => 0o070,
                'o' => 0o007,
                'a' => 0o777,
                _ => return None,
            };
        }
        if at == 0 {
            who = 0o777;
        }
        let mut bits = 0;
        for c in clause[at + 1..].chars() {
            bits |= match c {
                'r' => 0o444,
                'w' => 0o222,
                'x' => 0o111,
                _ => return None,
            };
        }
        match clause.as_bytes()[at] {
            b'=' => given = given & !who | bits & who,
            b'+' => given |= bits & who,
            _ => given &= !(bits & who),
        }
    }
    Some(!given & 0o777)
}

/// The signals that `trap` can catch.
pub const SIGNALS: &[&str] = &[
    "HUP", "INT", "QUIT", "USR1", "USR2", "PIPE", "ALRM", "TERM", "CHLD", "CONT", "TSTP", "TTIN",
    "TTOU", "WINCH",
];

/// Its other events: the end of the shell, a command that failed, before every
/// command, and the end of a function or of `source`.
const EVENTS: &[&str] = &["EXIT", "ERR", "DEBUG", "RETURN"];

/// Every event that `trap` knows, by name.
fn trap_events() -> impl Iterator<Item = &'static str> {
    EVENTS.iter().chain(SIGNALS).copied()
}

/// `trap COMMAND EVENT...`, `trap - EVENT...` and `trap` to list them.
pub fn trap(shell: &mut Shell, args: &[String]) -> i32 {
    let args = match args.first() {
        Some(a) if a == "--" => &args[1..],
        _ => args,
    };
    let Some((action, events)) = args.split_first() else {
        for name in trap_events() {
            if let Some(command) = shell.traps.get(name) {
                outln!("trap -- '{}' {name}", command.replace('\'', "'\\''"));
            }
        }
        return 0;
    };
    if action == "-l" {
        for name in SIGNALS {
            if let Some(number) = sys::signal_number(name) {
                outln!("{number:2}  SIG{name}");
            }
        }
        return 0;
    }
    if action == "-p" {
        for name in trap_events().filter(|n| events.is_empty() || events.iter().any(|e| e == n)) {
            if let Some(command) = shell.traps.get(name) {
                outln!("trap -- '{}' {name}", command.replace('\'', "'\\''"));
            }
        }
        return 0;
    }
    if events.is_empty() {
        errln!("intentshell: trap: usage: trap COMMAND EVENT...");
        return 2;
    }
    let mut status = 0;
    for event in events {
        let upper = event.to_ascii_uppercase();
        let upper = upper.strip_prefix("SIG").unwrap_or(&upper);
        let name = match upper {
            "0" => "EXIT",
            number if number.bytes().all(|b| b.is_ascii_digit()) => SIGNALS
                .iter()
                .find(|s| number.parse().ok() == sys::signal_number(s))
                .copied()
                .unwrap_or(number),
            other => other,
        };
        let Some(name) = trap_events().find(|t| *t == name) else {
            let known: Vec<_> = trap_events().collect();
            errln!(
                "intentshell: trap: '{event}' is not one of {}",
                known.join(" ")
            );
            status = 1;
            continue;
        };
        if action == "-" {
            shell.traps.remove(name);
        } else {
            shell.traps.insert(name.to_string(), action.clone());
        }
        if !watch_signals(shell) {
            errln!("intentshell: trap: {name} is not supported on this system");
            status = 1;
        }
    }
    status
}

/// Catch or release the signals that the traps now need.
pub fn watch_signals(shell: &Shell) -> bool {
    // A script with an EXIT trap runs it when a signal ends it, too.
    let cleanup = shell.traps.contains_key("EXIT") && !shell.config.interactive;
    let mut ok = true;
    for name in SIGNALS {
        ok &= match shell.traps.get(*name) {
            Some(command) if command.is_empty() => sys::ignore_signal(name),
            Some(_) => sys::catch_signal(name),
            None if cleanup && matches!(*name, "HUP" | "INT" | "TERM") => {
                // As far as the system has them.
                sys::catch_signal(name);
                true
            }
            None => {
                sys::release_signal(name);
                true
            }
        };
    }
    ok || shell.traps.keys().all(|k| EVENTS.contains(&k.as_str()))
}

/// Where `getopts` is within the current argument.
#[derive(Debug, Clone, Copy, Default)]
pub struct Getopts {
    /// `OPTIND` as this left it; another value means the script reset it.
    index: usize,
    /// Characters of the current argument already used.
    used: usize,
}

/// `getopts OPTSTRING NAME [ARG...]`
pub fn getopts(shell: &mut Shell, args: &[String]) -> i32 {
    let [spec, name, rest @ ..] = args else {
        errln!("intentshell: getopts: usage: getopts OPTSTRING NAME [ARG...]");
        return 2;
    };
    let words = if rest.is_empty() {
        shell.positional_args.clone()
    } else {
        rest.to_vec()
    };
    let silent = spec.starts_with(':');
    let mut index = shell
        .get_var("OPTIND")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let mut used = if shell.getopts.index == index {
        shell.getopts.used
    } else {
        0
    };
    shell.unset_var("OPTARG");
    let word: Vec<char> = match words.get(index - 1) {
        Some(w) if used > 0 || (w.len() > 1 && w.starts_with('-') && w != "--") => {
            w.chars().collect()
        }
        other => {
            if other.is_some_and(|w| w == "--") {
                index += 1;
            }
            finish_getopts(shell, index, 0);
            shell.set_var(name, "?");
            return 1;
        }
    };
    used = used.max(1);
    let option = word.get(used).copied().unwrap_or('?');
    used += 1;
    let takes_value = spec
        .find(option)
        .filter(|_| option != ':')
        .map(|at| spec[at + option.len_utf8()..].starts_with(':'));
    let mut result = option.to_string();
    match takes_value {
        None => {
            result = "?".to_string();
            if silent {
                shell.set_var("OPTARG", &option.to_string());
            } else {
                errln!("intentshell: getopts: illegal option -- {option}");
            }
        }
        Some(true) if used < word.len() => {
            let value: String = word[used..].iter().collect();
            shell.set_var("OPTARG", &value);
            used = word.len();
        }
        Some(true) => match words.get(index) {
            Some(value) => {
                shell.set_var("OPTARG", value);
                index += 1;
                used = word.len();
            }
            None => {
                used = word.len();
                if silent {
                    result = ":".to_string();
                    shell.set_var("OPTARG", &option.to_string());
                } else {
                    result = "?".to_string();
                    errln!("intentshell: getopts: option requires an argument -- {option}");
                }
            }
        },
        Some(false) => {}
    }
    if used >= word.len() {
        index += 1;
        used = 0;
    }
    finish_getopts(shell, index, used);
    shell.set_var(name, &result);
    0
}

fn finish_getopts(shell: &mut Shell, index: usize, used: usize) {
    shell.getopts = Getopts { index, used };
    shell.set_var("OPTIND", &index.to_string());
}

/// `disown [-a|-h] [%N ...]`: forget jobs, by default the latest.
pub fn disown(shell: &mut Shell, args: &[String]) -> i32 {
    let all = args.iter().any(|a| a == "-a");
    let mut ids = Vec::new();
    for a in args.iter().filter(|a| *a != "-a" && *a != "-h") {
        let job = match a.strip_prefix('%') {
            Some(n) => shell.jobs.iter().find(|j| n.parse() == Ok(j.id)),
            None => shell.jobs.iter().find(|j| a.parse() == Ok(j.pid)),
        };
        let Some(job) = job else {
            errln!("intentshell: disown: {a}: no such job");
            return 1;
        };
        ids.push(job.id);
    }
    if all {
        ids = shell.jobs.iter().map(|j| j.id).collect();
    } else if ids.is_empty() {
        let Some(job) = shell.jobs.last() else {
            errln!("intentshell: disown: no jobs");
            return 1;
        };
        ids.push(job.id);
    }
    for id in ids {
        crate::jobs::disown(shell, id);
    }
    0
}

/// The resources of `ulimit`: its option, the bytes or things that one unit
/// of its number stands for, and what it limits.
const LIMITS: &[(char, u64, &str)] = &[
    ('c', 1024, "core file size (kbytes)"),
    ('d', 1024, "data size (kbytes)"),
    ('f', 1024, "file size (kbytes)"),
    ('l', 1024, "locked memory (kbytes)"),
    ('m', 1024, "resident memory (kbytes)"),
    ('n', 1, "open files"),
    ('s', 1024, "stack size (kbytes)"),
    ('t', 1, "cpu time (seconds)"),
    ('u', 1, "processes"),
    ('v', 1024, "virtual memory (kbytes)"),
];

/// `ulimit [-S|-H] [-a | -RESOURCE] [LIMIT]`
pub fn ulimit(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut soft, mut hard, mut all, mut flag) = (false, false, false, 'f');
    let mut value = None;
    for a in args {
        let Some(options) = a.strip_prefix('-') else {
            value = Some(a.as_str());
            continue;
        };
        for c in options.chars() {
            match c {
                'S' => soft = true,
                'H' => hard = true,
                'a' => all = true,
                _ if LIMITS.iter().any(|l| l.0 == c) => flag = c,
                _ => {
                    errln!("intentshell: ulimit: unsupported option '-{c}'");
                    return 2;
                }
            }
        }
    }
    let shown = |(now, most): (u64, u64), unit: u64| match if hard && !soft { most } else { now } {
        u64::MAX => "unlimited".to_string(),
        v => (v / unit).to_string(),
    };
    let unavailable = || {
        errln!("intentshell: ulimit: resource limits are not available here");
        1
    };
    if all {
        for &(c, unit, what) in LIMITS {
            let Some(limit) = crate::sys::resource_limit(c) else {
                return unavailable();
            };
            outln!("-{c}  {what:<26} {}", shown(limit, unit));
        }
        return 0;
    }
    let unit = LIMITS.iter().find(|l| l.0 == flag).map_or(1, |l| l.1);
    let Some((now, most)) = crate::sys::resource_limit(flag) else {
        return unavailable();
    };
    let Some(value) = value else {
        outln!("{}", shown((now, most), unit));
        return 0;
    };
    let new = match value {
        "unlimited" => u64::MAX,
        "hard" => most,
        "soft" => now,
        n => match n.parse::<u64>().ok().and_then(|n| n.checked_mul(unit)) {
            Some(n) => n,
            None => {
                errln!("intentshell: ulimit: '{value}' is not a limit");
                return 2;
            }
        },
    };
    // Without -S or -H both are set. A hard limit cannot be raised again, so
    // inside `( )` it is left as it is.
    let inside = shell.subshell_depth > 0;
    if inside && hard && !soft {
        errln!("intentshell: ulimit: a hard limit cannot be set inside ( )");
        return 1;
    }
    let new_soft = if soft || !hard { new } else { now };
    let new_hard = if (hard || !soft) && !inside {
        new
    } else {
        most
    };
    match crate::sys::set_resource_limit(flag, new_soft, new_hard) {
        Ok(()) => {
            if inside {
                shell.changed_limits.push((flag, now));
            }
            0
        }
        Err(e) => {
            errln!("intentshell: ulimit: {e}");
            1
        }
    }
}
