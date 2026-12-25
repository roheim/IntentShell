//! Hooks: named events the core fires, and commands that listen for them.
//!
//! A hook is an `ish` function (or any command) registered with
//! `hook add EVENT COMMAND`. When the core reaches the event it runs each
//! registered command in order, passing the event's arguments as `$1`, `$2`, ...
//! Modules use hooks to react to the shell; see `crate::modules`.
//!
//! Hooks never break the shell: a failing hook prints a warning and the rest
//! still run, a hook cannot trigger further hooks, and `$?` is restored
//! afterwards.

use crate::ansi::{paint, DIM, YELLOW};
use crate::shell::Shell;
use crate::table::Table;

/// Events the core fires, with when and with which arguments.
pub const EVENTS: &[(&str, &str)] = &[
    ("startup", "after the startup files and modules have loaded"),
    ("prompt", "before each interactive prompt is drawn"),
    (
        "preexec",
        "before an interactive command line runs; $1 is the line",
    ),
    (
        "postexec",
        "after it ran; $1 is the line, $2 its exit status",
    ),
    (
        "chdir",
        "after `cd` succeeded; $1 is the old directory, $2 the new one",
    ),
    (
        "exit",
        "when the shell is about to exit; $1 is the exit status",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookEntry {
    pub command: String,
    /// The module that registered it, removed again when that module unloads.
    pub owner: Option<String>,
}

pub fn is_core_event(name: &str) -> bool {
    EVENTS.iter().any(|(n, _)| *n == name)
}

/// Core events, or custom ones namespaced with a colon (`mymod:refreshed`).
pub fn valid_event(name: &str) -> bool {
    if is_core_event(name) {
        return true;
    }
    match name.split_once(':') {
        Some((ns, ev)) => {
            let ok = |s: &str| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            };
            ok(ns) && ok(ev)
        }
        None => false,
    }
}

fn quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// Fire `event`. Returns how many hooks exited non-zero.
pub fn run(shell: &mut Shell, event: &str, args: &[String]) -> usize {
    if let Some(sink) = &shell.event_sink {
        if !is_core_event(event) {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(sink)
            {
                let _ = writeln!(
                    f,
                    "{}",
                    std::iter::once(event)
                        .chain(args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join("\t")
                );
            }
        }
    }
    if shell.in_hook {
        return 0;
    }
    let entries = match shell.hooks.get(event) {
        Some(e) if !e.is_empty() => e.clone(),
        _ => return 0,
    };
    shell.in_hook = true;
    let saved_status = shell.last_status;
    let saved_vars = shell.vars.get("HOOK_EVENT").cloned();
    shell
        .vars
        .insert("HOOK_EVENT".to_string(), event.to_string());
    let mut failures = 0;
    for entry in entries {
        let line = std::iter::once(entry.command.clone())
            .chain(args.iter().map(|a| quote(a)))
            .collect::<Vec<_>>()
            .join(" ");
        // A failing hook is reported below; it must not end a `try` or script.
        shell.unchecked += 1;
        let sh = std::mem::replace(&mut shell.options.sh, false);
        let code = crate::exec::eval_script(shell, &line);
        shell.options.sh = sh;
        shell.unchecked -= 1;
        shell.return_signal = None;
        if code != 0 {
            failures += 1;
            errln!(
                "intentshell: hook {event}: '{}' exited with status {code}",
                entry.command
            );
        }
        if shell.should_exit.is_some() {
            break;
        }
    }
    match saved_vars {
        Some(v) => shell.vars.insert("HOOK_EVENT".to_string(), v),
        None => shell.vars.remove("HOOK_EVENT"),
    };
    shell.last_status = saved_status;
    shell.in_hook = false;
    failures
}

pub fn add(shell: &mut Shell, event: &str, command: &str) -> bool {
    let owner = shell.current_module.clone();
    let list = shell.hooks.entry(event.to_string()).or_default();
    if list.iter().any(|h| h.command == command) {
        return false;
    }
    list.push(HookEntry {
        command: command.to_string(),
        owner,
    });
    true
}

pub fn remove(shell: &mut Shell, event: &str, command: &str) -> bool {
    let Some(list) = shell.hooks.get_mut(event) else {
        return false;
    };
    let before = list.len();
    list.retain(|h| h.command != command);
    let removed = list.len() != before;
    if list.is_empty() {
        shell.hooks.remove(event);
    }
    removed
}

/// Drop every hook a module registered.
pub fn remove_owned_by(shell: &mut Shell, owner: &str) {
    for list in shell.hooks.values_mut() {
        list.retain(|h| h.owner.as_deref() != Some(owner));
    }
    shell.hooks.retain(|_, l| !l.is_empty());
}

const USAGE: &str = "usage: hook [list | events | add EVENT COMMAND | rm EVENT COMMAND | run EVENT [ARG...]] [--json]";

pub fn cmd(shell: &mut Shell, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let rest: Vec<&str> = args
        .iter()
        .filter(|a| *a != "--json")
        .map(|s| s.as_str())
        .collect();
    match rest.as_slice() {
        [] | ["list"] => {
            let mut events: Vec<&String> = shell.hooks.keys().collect();
            events.sort();
            let mut tbl = Table::new(vec!["Event", "Command", "Module"]);
            for ev in events {
                for h in &shell.hooks[ev] {
                    tbl.add_row(vec![
                        ev.clone(),
                        h.command.clone(),
                        h.owner.clone().unwrap_or_else(|| "-".into()),
                    ]);
                }
            }
            print_table(tbl, json);
            0
        }
        ["events"] => {
            let mut tbl = Table::new(vec!["Event", "Fires"]);
            for (n, d) in EVENTS {
                tbl.add_row(vec![n.to_string(), d.to_string()]);
            }
            print_table(tbl, json);
            if !json && !crate::ioctx::table_wanted() {
                outln!(
                    "{}",
                    paint(
                        "Custom events are allowed when namespaced, e.g. mymod:refreshed.",
                        DIM
                    )
                );
            }
            0
        }
        ["add", event, command] => {
            if !valid_event(event) {
                return unknown_event(event);
            }
            if !add(shell, event, command) {
                outln!("hook: '{command}' is already registered for {event}");
            }
            0
        }
        ["rm", event, command] | ["remove", event, command] => {
            if remove(shell, event, command) {
                0
            } else {
                errln!("intentshell: hook: no '{command}' hook on {event}");
                1
            }
        }
        ["run", event, extra @ ..] => {
            if !valid_event(event) {
                return unknown_event(event);
            }
            let extra: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
            // `hook run` is an explicit request, so it works even from inside a hook.
            let was = std::mem::replace(&mut shell.in_hook, false);
            let failed = run(shell, event, &extra);
            shell.in_hook = was;
            if failed > 0 {
                1
            } else {
                0
            }
        }
        _ => {
            errln!("intentshell: hook: {USAGE}");
            2
        }
    }
}

fn unknown_event(event: &str) -> i32 {
    let names: Vec<&str> = EVENTS.iter().map(|(n, _)| *n).collect();
    errln!(
        "intentshell: hook: unknown event '{event}' (core events: {}; custom events need a namespace like mymod:{event})",
        names.join(", ")
    );
    1
}

fn print_table(tbl: Table, json: bool) {
    if json || !tbl.rows.is_empty() || crate::ioctx::table_wanted() {
        tbl.emit(json);
    } else {
        outln!(
            "{}",
            paint("No hooks registered. Try `hook events`.", YELLOW)
        );
    }
}
