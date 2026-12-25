//! `shopt`: options about patterns, `source`, `echo` and the like, which in
//! `bash` have names of their own next to those of `set -o`.

use crate::shell::Shell;

/// What can be done about an option.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// It can be switched, and is on or off at the start.
    Switch(bool),
    /// `ish` always behaves as if it were on, or off.
    Always(bool),
}
use Kind::{Always, Switch};

const OPTIONS: &[(&str, Kind)] = &[
    ("autocd", Switch(false)),
    ("cdable_vars", Always(false)),
    ("cdspell", Always(false)),
    ("checkhash", Always(false)),
    ("checkwinsize", Always(true)),
    ("cmdhist", Always(true)),
    ("dotglob", Switch(false)),
    ("execfail", Switch(false)),
    ("expand_aliases", Switch(true)),
    ("extglob", Switch(true)),
    ("extquote", Always(true)),
    ("failglob", Switch(false)),
    ("globstar", Switch(true)),
    ("histappend", Always(true)),
    ("huponexit", Always(false)),
    ("inherit_errexit", Switch(false)),
    ("interactive_comments", Always(true)),
    ("lastpipe", Always(true)),
    ("nocaseglob", Switch(false)),
    ("nocasematch", Switch(false)),
    ("nullglob", Switch(false)),
    ("progcomp", Always(true)),
    ("shift_verbose", Switch(false)),
    ("sourcepath", Switch(true)),
    ("xpg_echo", Switch(false)),
];

/// Which options are not as they are at the start, one bit each.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Shopt(u32);

impl Shopt {
    /// Is `name` on? No if there is no such option.
    pub fn is_on(&self, name: &str) -> bool {
        let at = OPTIONS.iter().position(|(n, _)| *n == name);
        at.is_some_and(|at| self.state(at))
    }

    fn state(&self, at: usize) -> bool {
        match OPTIONS[at].1 {
            Switch(start) => start != (self.0 & (1 << at) != 0),
            Always(on) => on,
        }
    }

    fn set(&mut self, at: usize, on: bool) {
        if self.state(at) != on {
            self.0 ^= 1 << at;
        }
    }

    /// The commands that make these options from those at the start.
    pub fn commands(&self) -> String {
        let changed = (0..OPTIONS.len()).filter(|at| self.0 & (1 << at) != 0);
        changed.map(|at| self.command(at) + "\n").collect()
    }

    fn command(&self, at: usize) -> String {
        let sign = if self.state(at) { 's' } else { 'u' };
        format!("shopt -{sign} {}", OPTIONS[at].0)
    }
}

/// `shopt [-s|-u] [-p] [-q] [-o] [NAME...]`: switch options or show them.
pub fn cmd_shopt(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut switch, mut quiet, mut commands, mut of_set) = (None, false, false, false);
    let mut names = args;
    while let [option, rest @ ..] = names {
        let Some(letters) = option.strip_prefix('-').filter(|l| !l.is_empty()) else {
            break;
        };
        names = rest;
        for letter in letters.chars() {
            match letter {
                's' | 'u' if switch == Some(letter == 'u') => {
                    errln!("intentshell: shopt: -s and -u do not go together");
                    return 2;
                }
                's' | 'u' => switch = Some(letter == 's'),
                'q' => quiet = true,
                'p' => commands = true,
                'o' => of_set = true,
                _ => {
                    errln!("intentshell: shopt: unknown option '-{letter}'");
                    errln!("usage: shopt [-s | -u] [-p] [-q] [-o] [NAME ...]");
                    return 2;
                }
            }
        }
    }
    if of_set {
        return crate::builtins::shopt_of_set(shell, switch, quiet, commands, names);
    }
    if names.is_empty() {
        for at in 0..OPTIONS.len() {
            let on = shell.shopt.state(at);
            if !quiet && switch.map_or(true, |s| s == on) {
                show(&shell.shopt, at, commands);
            }
        }
        return 0;
    }
    let mut status = 0;
    for name in names {
        let Some(at) = OPTIONS.iter().position(|(n, _)| n == name) else {
            errln!("intentshell: shopt: {name}: no such option (shopt lists them)");
            status = 1;
            continue;
        };
        match (switch, OPTIONS[at].1) {
            (None, _) => {
                if !quiet {
                    show(&shell.shopt, at, commands);
                }
                if !shell.shopt.state(at) {
                    status = 1;
                }
            }
            (Some(on), Always(is)) if on != is => {
                let state = if is { "on" } else { "off" };
                errln!("intentshell: shopt: {name} is always {state} in ish");
                status = 1;
            }
            (Some(on), _) => shell.shopt.set(at, on),
        }
    }
    status
}

fn show(shopt: &Shopt, at: usize, command: bool) {
    if command {
        outln!("{}", shopt.command(at));
    } else {
        let state = if shopt.state(at) { "on" } else { "off" };
        outln!("{:<15}\t{state}", OPTIONS[at].0);
    }
}

/// Is there an option `name`? For `ish check`.
pub fn exists(name: &str) -> bool {
    OPTIONS.iter().any(|(n, _)| *n == name)
}

/// The names of all options, for completion.
pub fn names() -> impl Iterator<Item = &'static str> {
    OPTIONS.iter().map(|(n, _)| *n)
}
