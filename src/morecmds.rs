//! Builtins that `bash` has beyond plain `sh`: `declare`, `let`, `mapfile`,
//! `pushd`, `popd`, `dirs`, `times`, `hash` and `suspend`.

use std::path::{Path, PathBuf};

use crate::parser::is_valid_ident;
use crate::shell::Shell;
use crate::sys;

fn usage(cmd: &str, message: &str) -> i32 {
    errln!("intentshell: {cmd}: {message}");
    2
}

/// `value` so that the shell reads it back as the same text.
fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// `let EXPRESSION...`: like `((...))` for each. The status is that of the last.
pub fn let_(shell: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() {
        return usage("let", "usage: let EXPRESSION...");
    }
    let mut status = 0;
    for expr in args {
        let value = crate::expand::expand_arith(shell, expr);
        if shell.expand_failed {
            return 1;
        }
        status = i32::from(!value.truth());
    }
    status
}

/// `declare [-AaFfgilnprux] [NAME[=VALUE]...]`, also called `typeset`.
pub fn declare(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut set, mut clear) = (String::new(), String::new());
    let mut names = Vec::new();
    let mut options = true;
    for a in args {
        if options && a == "--" {
            options = false;
            continue;
        }
        let (letters, target) = match (a.strip_prefix('-'), a.strip_prefix('+')) {
            (Some(l), _) if options && !l.is_empty() => (l, &mut set),
            (_, Some(l)) if options && !l.is_empty() => (l, &mut clear),
            _ => {
                names.push(a);
                continue;
            }
        };
        if let Some(c) = letters.chars().find(|c| !"AanFfgilprux".contains(*c)) {
            return usage("declare", &format!("unsupported option '-{c}'"));
        }
        target.push_str(letters);
    }
    let has = |c: char| set.contains(c);
    if has('f') || has('F') {
        return functions(shell, &names, has('F'));
    }
    if has('p') || names.is_empty() {
        return print(shell, &names, &set);
    }
    for word in names {
        let assignment = word.split_once('=').map(|(k, v)| shell.appending(k, v));
        let (name, value) = match &assignment {
            Some((k, v)) => (*k, Some(v.as_str())),
            None => (word.as_str(), None),
        };
        if !is_valid_ident(name) {
            errln!(
                "intentshell: declare: '{word}' is not a name (a list is written NAME=(a b) here)"
            );
            return 1;
        }
        if clear.contains('n') {
            shell.refs.remove(name);
            continue;
        }
        if shell.function_depth > 0 && !has('g') {
            shell.note_local(name);
        }
        if has('n') {
            let Some(other) = value else {
                return usage("declare", "-n needs the name it stands for: NAME=OTHER");
            };
            if !is_valid_ident(other) {
                return usage(
                    "declare",
                    &format!("'{other}' is not the name of a variable"),
                );
            }
            if shell.resolve(other) == name {
                return usage("declare", &format!("{name} would stand for itself"));
            }
            shell.vars.remove(name);
            shell.lists.remove(name);
            shell.keys.remove(name);
            shell.refs.insert(name.to_string(), other.to_string());
            continue;
        }
        if has('g') {
            shell.globals.insert(name.to_string());
        } else if shell.function_depth > 0 && value.is_none() && !has('x') && !has('r') {
            // A new variable of the function, whatever it is outside.
            shell.vars.remove(name);
            shell.lists.remove(name);
            shell.keys.remove(name);
            shell.refs.remove(name);
        }
        if has('A') {
            shell.make_map(name);
        }
        let mut kept = shell.attributes.remove(name).unwrap_or_default();
        kept.retain(|c| !clear.contains(c));
        for c in set.chars().filter(|c| "ilu".contains(*c)) {
            // The last of upper and lower case counts.
            kept.retain(|k| k != c && !("lu".contains(k) && "lu".contains(c)));
            kept.push(c);
        }
        if !kept.is_empty() {
            shell.attributes.insert(name.to_string(), kept);
        }
        if let Some(value) = value {
            shell.set_var(name, value);
        } else if has('a') && shell.get_list(name).is_none() {
            shell.set_list(name, Vec::new());
        }
        if shell.expand_failed {
            return 1;
        }
        if has('x') {
            shell.export_var(name, None);
        } else if clear.contains('x') {
            shell.unexport_var(name);
        }
        if has('r') {
            shell.readonly.insert(name.to_string());
        }
    }
    0
}

/// `declare -f [NAME...]`: which functions there are.
fn functions(shell: &Shell, names: &[&String], only_names: bool) -> i32 {
    if names.is_empty() {
        let mut all: Vec<_> = shell.functions.keys().collect();
        all.sort();
        for name in all {
            match only_names {
                true => outln!("declare -f {name}"),
                false => outln!("{}", shell.functions[name].source),
            }
        }
        return 0;
    }
    let mut status = 0;
    for name in names {
        match shell.functions.get(*name) {
            Some(_) if only_names => outln!("{name}"),
            Some(f) => outln!("{}", f.source),
            None => status = 1,
        }
    }
    status
}

/// `declare -p [NAME...]`. Without names, all variables that have the
/// attributes asked for.
fn print(shell: &Shell, names: &[&String], wanted: &str) -> i32 {
    let mut all: Vec<&String> = shell.vars.keys().collect();
    all.sort();
    let mut status = 0;
    for name in if names.is_empty() { &all } else { names } {
        let value = match (shell.get_list(name), shell.get_var(name)) {
            (Some(items), _) => {
                let items: Vec<_> = if shell.is_map(name) {
                    let keys = shell.list_keys(name).into_iter();
                    keys.zip(items)
                        .map(|(k, v)| format!("[{}]={}", quoted(&k), quoted(v)))
                        .collect()
                } else {
                    items.iter().map(|i| quoted(i)).collect()
                };
                format!("({})", items.join(" "))
            }
            (None, Some(text)) => quoted(&text),
            (None, None) => {
                errln!("intentshell: declare: {name}: not found");
                status = 1;
                continue;
            }
        };
        let mut flags = shell.attributes.get(*name).cloned().unwrap_or_default();
        for (c, on) in [
            ('A', shell.is_map(name)),
            ('a', shell.get_list(name).is_some() && !shell.is_map(name)),
            ('r', shell.readonly.contains(*name)),
            ('x', std::env::var_os(name).is_some()),
        ] {
            if on {
                flags.push(c);
            }
        }
        if names.is_empty() && !wanted.chars().all(|c| c == 'p' || flags.contains(c)) {
            continue;
        }
        if flags.is_empty() {
            flags.push('-');
        }
        outln!("declare -{flags} {name}={value}");
    }
    status
}

/// `mapfile [-t] [-n COUNT] [-s SKIP] [-u FD] [NAME]`, also called `readarray`: the
/// lines of standard input as a list.
pub fn mapfile(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut trim, mut count, mut skip) = (false, 0usize, 0usize);
    let mut from = None;
    let mut name = "MAPFILE";
    let mut args = args.iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-t" => trim = true,
            "-n" | "-s" | "-u" => {
                let Some(n) = args.next().and_then(|n| n.parse().ok()) else {
                    return usage("mapfile", &format!("{a} needs a number"));
                };
                match a.as_str() {
                    "-n" => count = n,
                    "-s" => skip = n,
                    _ => from = Some(n),
                }
            }
            option if option.starts_with('-') => {
                let what = format!("unsupported option '{option}' (it has -t, -n, -s and -u)");
                return usage("mapfile", &what);
            }
            other if is_valid_ident(other) => name = other,
            other => return usage("mapfile", &format!("'{other}' is not a name")),
        }
    }
    let _scope = match from
        .map(|fd| crate::ioctx::reading_from(fd as u32))
        .transpose()
    {
        Ok(scope) => scope,
        Err(e) => {
            errln!("intentshell: mapfile: {e}");
            return 1;
        }
    };
    let mut lines = Vec::new();
    loop {
        if count > 0 && lines.len() == count {
            break;
        }
        let mut line = String::new();
        match crate::ioctx::read_line(&mut line) {
            Ok(0) => break,
            Ok(_) if skip > 0 => {
                skip -= 1;
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                errln!("intentshell: mapfile: {e}");
                return 1;
            }
        }
        if trim && line.ends_with('\n') {
            line.pop();
            if cfg!(windows) && line.ends_with('\r') {
                line.pop();
            }
        }
        lines.push(line);
    }
    shell.set_list(name, lines);
    0
}

// ---- the directory stack ----------------------------------------------------

/// The directory the shell is in, then those that `pushd` left.
fn stack(shell: &Shell) -> Vec<PathBuf> {
    let mut all = vec![shell.pwd()];
    all.extend(shell.dir_stack.iter().cloned());
    all
}

/// The place that `+N` (from the left) or `-N` (from the right) names.
fn place(word: &str, len: usize) -> Option<Option<usize>> {
    let (from_right, digits) = match (word.strip_prefix('+'), word.strip_prefix('-')) {
        (Some(d), _) => (false, d),
        (_, Some(d)) => (true, d),
        _ => return None,
    };
    let n: usize = digits.parse().ok()?;
    Some(if n >= len {
        None
    } else if from_right {
        Some(len - 1 - n)
    } else {
        Some(n)
    })
}

/// `pushd [DIRECTORY | +N | -N]`
pub fn pushd(shell: &mut Shell, args: &[String]) -> i32 {
    let mut all = stack(shell);
    let word = args.iter().find(|a| *a != "--");
    match word.map(|w| (w, place(w, all.len()))) {
        None if all.len() < 2 => {
            errln!("intentshell: pushd: there is no other directory");
            return 1;
        }
        None => all.swap(0, 1),
        Some((_, Some(Some(n)))) => all.rotate_left(n),
        Some((w, Some(None))) => {
            errln!("intentshell: pushd: {w}: the stack is not that deep");
            return 1;
        }
        Some((w, None)) => all.insert(0, PathBuf::from(crate::expand::expand_tilde(w))),
    }
    go_to(shell, "pushd", all)
}

/// `popd [+N | -N]`
pub fn popd(shell: &mut Shell, args: &[String]) -> i32 {
    let mut all = stack(shell);
    if all.len() < 2 {
        errln!("intentshell: popd: the stack is empty");
        return 1;
    }
    let n = match args.first() {
        None => 0,
        Some(w) => match place(w, all.len()) {
            Some(Some(n)) => n,
            Some(None) => {
                errln!("intentshell: popd: {w}: the stack is not that deep");
                return 1;
            }
            None => return usage("popd", "usage: popd [+N | -N]"),
        },
    };
    all.remove(n);
    go_to(shell, "popd", all)
}

/// Make `all` the stack: go to its first directory, unless the shell is there.
fn go_to(shell: &mut Shell, cmd: &str, mut all: Vec<PathBuf>) -> i32 {
    let first = all.remove(0);
    if first != shell.pwd() && !crate::builtins::change_directory(shell, cmd, &first) {
        return 1;
    }
    shell.dir_stack = all;
    dirs(shell, &[])
}

/// `dirs [-c] [-l] [-p] [-v]`
pub fn dirs(shell: &mut Shell, args: &[String]) -> i32 {
    let mut flags = String::new();
    for a in args {
        match a.strip_prefix('-') {
            Some(f) if !f.is_empty() && f.chars().all(|c| "clpv".contains(c)) => flags += f,
            _ => return usage("dirs", "usage: dirs [-c] [-l] [-p] [-v]"),
        }
    }
    if flags.contains('c') {
        shell.dir_stack.clear();
        return 0;
    }
    let home = sys::home_dir().filter(|_| !flags.contains('l'));
    let shown: Vec<String> = stack(shell)
        .iter()
        .map(|d| with_tilde(d, home.as_deref()))
        .collect();
    if flags.contains('v') {
        for (i, d) in shown.iter().enumerate() {
            outln!("{i:2}  {d}");
        }
    } else {
        outln!(
            "{}",
            shown.join(if flags.contains('p') { "\n" } else { " " })
        );
    }
    0
}

fn with_tilde(dir: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| dir.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    }
}

// ---- processes --------------------------------------------------------------

/// `times`: CPU time of the shell, then of the programs it ran.
pub fn times() -> i32 {
    let shown = |s: f64| format!("{}m{:.3}s", (s / 60.0) as u64, s % 60.0);
    for (user, system) in [sys::own_times(), sys::children_times()] {
        outln!("{} {}", shown(user), shown(system));
    }
    0
}

/// `hash [-r] [-t] [NAME...]`. `ish` looks a program up each time, so there
/// is nothing to remember or forget; only whether NAME exists counts.
pub fn hash(shell: &Shell, args: &[String]) -> i32 {
    let mut status = 0;
    let mut show = false;
    for a in args {
        match a.as_str() {
            "-r" => {}
            "-t" => show = true,
            option if option.starts_with('-') => {
                return usage("hash", &format!("unsupported option '{option}'"))
            }
            name => match Shell::find_executable(name) {
                Some(path) if show => outln!("{}", path.display()),
                Some(_) => {}
                None if !show
                    && (shell.functions.contains_key(name)
                        || crate::builtins::is_builtin(name)) => {}
                None => {
                    errln!("intentshell: hash: {name}: not found");
                    status = 1;
                }
            },
        }
    }
    status
}

/// `suspend [-f]`: stop the shell, as Ctrl+Z does a program, until the shell
/// that started it continues it.
pub fn suspend(args: &[String]) -> i32 {
    let force = args.iter().any(|a| a == "-f");
    if !force && !sys::job_control() {
        errln!("intentshell: suspend: there is no job control here");
        return 1;
    }
    crate::ioctx::flush();
    match sys::suspend(force) {
        Ok(()) => 0,
        Err(e) => {
            errln!("intentshell: suspend: {e}");
            1
        }
    }
}
