use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command as Process, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use crate::ansi::{paint, DIM, MAGENTA, RED, YELLOW};
use crate::ast::{
    ArmEnd, Command, CondExpr, FdOp, List, ListOp, Pipeline, Redirect, RedirectKind, SimpleCommand,
    Statement, StmtKind, Word, WordPart,
};
use crate::builtins::run_builtin;
use crate::expand::{
    expand_arith, expand_int, expand_regex, expand_value, expand_word_single, expand_words,
    pattern_of, Value,
};
use crate::intent::{handle_intent_interactive, looks_like_natural_language};
use crate::ioctx::{self, Dest, ErrSink, Extra, Handover, Scope, Sink, Source, Stream};
use crate::jobs::{self, Member};
use crate::parser::parse_script;
use crate::shell::{FunctionDef, LoopSignal, Shell};
use crate::snapshot::{extract_mutated_paths, TxKind, OVER_LIMIT};
use crate::sys;
use crate::tunnel::{SshSettings, Tunnel, VIA_VAR};

pub fn eval_script(shell: &mut Shell, input: &str) -> i32 {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return shell.last_status;
    }

    let script = match parse_script(input) {
        Ok(s) => s,
        Err(e) => {
            errln!("{} {e}", paint("intentshell:", RED));
            shell.last_status = 2;
            return 2;
        }
    };

    let mut status = shell.last_status;
    // `set -v` prints the lines up to here.
    let mut shown = 0;
    for (i, stmt) in script.statements.iter().enumerate() {
        let next = script.statements.get(i + 1).map(|s| s.start);
        let end = lines_end(input, stmt.start, next);
        if shell.options.verbose && !shell.in_trap && !shell.in_hook && end > shown {
            errln!("{}", input[shown..end].trim_end_matches('\n'));
        }
        shown = shown.max(end);
        status = exec_statement(shell, stmt);
        shell.last_status = status;
        run_pending_traps(shell);
        // A stray `break`/`continue` outside any loop is ignored.
        shell.loop_signal = None;
        if shell.unwinding() {
            break;
        }
    }
    status
}

/// Where the lines of the statement at `start` end, when the next one begins
/// at `next`. Blank lines and comments in between belong to the next one.
fn lines_end(input: &str, start: usize, next: Option<usize>) -> usize {
    let Some(next) = next else {
        return input.len();
    };
    let mut end = input[..next].rfind('\n').map_or(0, |i| i + 1);
    if end <= start {
        // Both are on one line, which is shown with the first.
        return input[next..]
            .find('\n')
            .map_or(input.len(), |i| next + i + 1);
    }
    while let Some(before) = input[..end].strip_suffix('\n') {
        let line = before.rfind('\n').map_or(0, |i| i + 1);
        let text = before[line..].trim_start();
        if line <= start || !(text.is_empty() || text.starts_with('#')) {
            break;
        }
        end = line;
    }
    end
}

pub fn capture_command_output(shell: &mut Shell, input: &str) -> String {
    capture_command(shell, input).0
}

/// Run `input` for `$(...)`: its standard output and exit status.
pub fn capture_command(shell: &mut Shell, input: &str) -> (String, i32) {
    if input.trim().is_empty() {
        return (String::new(), 0);
    }
    // Run in-process with stdout routed into a buffer; external commands get a
    // pipe whose output is copied into the same buffer.
    let scope = Scope::push(Some(Sink::Buffer(Vec::new())), None, None);
    let prev_interactive = shell.config.interactive;
    shell.config.interactive = false;
    // The caller sees the status, so a `try` or `set -e` out here does not end
    // the commands in there. Nor does a `set -e` in there reach out here.
    let failed = std::mem::take(&mut shell.expand_failed);
    // The caller sees the status, so a `try` or `set -e` out here does not end
    // the commands in there.
    let outer = (shell.unchecked, shell.try_depth);
    let inherits = shell.shopt.is_on("inherit_errexit");
    if !inherits {
        (shell.unchecked, shell.try_depth) = (0, 0);
    }
    let status = crate::subshell::isolated(shell, |shell| {
        shell.errexit &= inherits;
        shell.options.verbose = false;
        contained(shell, |sh| eval_script(sh, input))
    });
    (shell.unchecked, shell.try_depth) = outer;
    shell.expand_failed = failed;
    shell.config.interactive = prev_interactive;
    let text = String::from_utf8_lossy(&scope.finish()).into_owned();
    (text, status)
}

/// Run something that `exit`, `return`, `break` or a failure can end without
/// ending the shell, function or loop around it.
fn contained(shell: &mut Shell, run: impl FnOnce(&mut Shell) -> i32) -> i32 {
    let status = run(shell);
    // `exit` here is the end for the EXIT trap of a subshell.
    let status = if shell.subshell_depth > 0 && shell.traps.contains_key("EXIT") {
        let code = shell.return_signal.or(shell.fail_signal).unwrap_or(status);
        run_exit_trap(shell, code)
    } else {
        status
    };
    let exit = shell.should_exit.take();
    let ret = shell.return_signal.take();
    let fail = shell.fail_signal.take();
    shell.loop_signal = None;
    exit.or(ret).or(fail).unwrap_or(status)
}

/// A command failed and nothing tests its status: go to the enclosing
/// `catch`, or end the script under `set -e`.
fn command_failed(shell: &mut Shell, status: i32) {
    if shell.unchecked > 0 || shell.unwinding() {
        return;
    }
    if shell.try_depth > 0 {
        shell.fail_signal = Some(status);
        return;
    }
    shell.last_status = status;
    run_event_trap(shell, "ERR", shell.options.errtrace);
    if shell.should_exit.is_some() {
        return;
    }
    if shell.errexit && !shell.config.interactive {
        shell.should_exit = Some(status);
    }
}

/// Did expanding the current command go wrong? Then it must not run: the
/// caller returns status 1. `set -u` and `${x:?}` also end a script.
fn expansion_failed(shell: &mut Shell) -> bool {
    let fatal = std::mem::take(&mut shell.expand_fatal);
    if !std::mem::take(&mut shell.expand_failed) {
        return false;
    }
    if fatal && shell.try_depth == 0 && !shell.config.interactive {
        shell.should_exit = Some(1);
    } else {
        command_failed(shell, 1);
    }
    true
}

pub fn exec_statement(shell: &mut Shell, stmt: &Statement) -> i32 {
    crate::jobs::reap(shell);
    if shell.options.noexec {
        return 0;
    }
    let mark = shell.made.borrow().len();
    let status = closing_substitutions(shell, |shell| {
        if stmt.background {
            return run_in_background(shell, stmt);
        }
        exec_kind(shell, &stmt.kind)
    });
    // A background command is still at work, so there is no telling yet.
    for (id, made) in shell.made.get_mut().split_off(mark) {
        if !stmt.background {
            shell.snapshots.note_made(&id, &made);
        }
    }
    status
}

fn exec_kind(shell: &mut Shell, kind: &StmtKind) -> i32 {
    match kind {
        StmtKind::Intent(query) => handle_intent_interactive(shell, query),
        StmtKind::List(list) => exec_list(shell, list),
        StmtKind::If {
            condition,
            then_body,
            elif_branches,
            else_body,
        } => {
            let status = exec_condition(shell, condition);
            if shell.unwinding() {
                return status;
            }
            if status == 0 {
                return exec_block(shell, then_body);
            }
            for (cond, body) in elif_branches {
                let status = exec_condition(shell, cond);
                if shell.unwinding() {
                    return status;
                }
                if status == 0 {
                    return exec_block(shell, body);
                }
            }
            if let Some(body) = else_body {
                return exec_block(shell, body);
            }
            0
        }
        StmtKind::For {
            var,
            items,
            menu,
            body,
        } => {
            let expanded = expand_words(shell, items);
            if expansion_failed(shell) {
                return 1;
            }
            if *menu {
                return exec_select(shell, var, &expanded, body);
            }
            let mut status = 0;
            for item in expanded {
                shell.set_var(var, &item);
                if expansion_failed(shell) {
                    return 1;
                }
                status = exec_block(shell, body);
                if shell.unwinding() {
                    break;
                }
                if loop_should_break(shell) {
                    break;
                }
            }
            status
        }
        StmtKind::While {
            until,
            condition,
            body,
        } => {
            let mut status = 0;
            while (exec_condition(shell, condition) == 0) != *until && !shell.unwinding() {
                status = exec_block(shell, body);
                if shell.unwinding() {
                    break;
                }
                if loop_should_break(shell) {
                    break;
                }
            }
            status
        }
        StmtKind::FnDef {
            name,
            params,
            body,
            source,
        } => {
            shell.functions.insert(
                name.clone(),
                crate::shell::FunctionDef {
                    source: source.clone(),
                    sh: shell.options.sh,
                    file: shell.calls.file().to_string(),
                    params: params.clone(),
                    body: body.clone(),
                },
            );
            0
        }
        StmtKind::Match {
            subject,
            arms,
            else_body,
        } => {
            let text = expand_word_single(shell, subject);
            if expansion_failed(shell) {
                return 1;
            }
            let mut status = None;
            // The arm before this one ended with `;&`.
            let mut falls = false;
            for arm in arms {
                let fits = falls
                    || arm
                        .patterns
                        .iter()
                        .any(|pattern| pattern_of(shell, pattern).matches(&text));
                if !fits {
                    continue;
                }
                let done = exec_block(shell, &arm.body);
                status = Some(done);
                falls = arm.then == ArmEnd::FallThrough;
                if arm.then == ArmEnd::Done || shell.unwinding() || shell.loop_signal.is_some() {
                    return done;
                }
                shell.last_status = done;
            }
            match (status, else_body) {
                (Some(status), _) => status,
                (None, Some(body)) => exec_block(shell, body),
                (None, None) => 0,
            }
        }
        StmtKind::Try { body, catch_body } => {
            let unchecked = std::mem::replace(&mut shell.unchecked, 0);
            shell.try_depth += 1;
            let status = exec_block(shell, body);
            shell.try_depth -= 1;
            shell.unchecked = unchecked;
            let Some(failed) = shell.fail_signal.take() else {
                return status;
            };
            shell.last_status = failed;
            match catch_body {
                Some(body) if body.is_empty() => 0,
                Some(body) => exec_block(shell, body),
                None => failed,
            }
        }
        StmtKind::Arith(text) => {
            let value = expand_arith(shell, text);
            i32::from(expansion_failed(shell) || !value.truth())
        }
        StmtKind::ForArith {
            init,
            condition,
            step,
            body,
        } => exec_for_arithmetic(shell, init, condition, step, body),
        StmtKind::Cond(expr) => {
            let result = eval_cond(shell, expr);
            if expansion_failed(shell) {
                return 1;
            }
            match result {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(e) => {
                    errln!("intentshell: [[: {e}");
                    2
                }
            }
        }
        StmtKind::Return(val) => {
            let code = val
                .as_ref()
                .and_then(|w| expand_word_single(shell, w).parse::<i32>().ok())
                .unwrap_or(shell.last_status);
            if expansion_failed(shell) {
                return 1;
            }
            shell.return_signal = Some(code);
            code
        }
        StmtKind::Group(body) => exec_block(shell, body),
        StmtKind::Subshell(body) => exec_subshell(shell, body),
        StmtKind::Coproc { name, body } => {
            let text = body.first().map_or("", |s| s.source.as_str());
            crate::coproc::start(shell, name, body, &format!("coproc {text}"))
        }
        StmtKind::Break => {
            shell.loop_signal = Some(LoopSignal::Break);
            0
        }
        StmtKind::Continue => {
            shell.loop_signal = Some(LoopSignal::Continue);
            0
        }
    }
}

/// The expression of `[[ ... ]]`. Words are not split or matched with files,
/// and the right side of `==` and `!=` is a pattern.
fn eval_cond(shell: &mut Shell, expr: &CondExpr) -> Result<bool, String> {
    Ok(match expr {
        CondExpr::Or(a, b) => eval_cond(shell, a)? || eval_cond(shell, b)?,
        CondExpr::And(a, b) => eval_cond(shell, a)? && eval_cond(shell, b)?,
        CondExpr::Not(a) => !eval_cond(shell, a)?,
        CondExpr::Word(w) => !expand_word_single(shell, w).is_empty(),
        CondExpr::Unary(op, w) => {
            let value = expand_word_single(shell, w);
            crate::test_expr::eval(shell, &[op.clone(), value])?
        }
        CondExpr::Binary(a, op, b) => {
            let a = expand_word_single(shell, a);
            match op.as_str() {
                "=" | "==" | "!=" => pattern_of(shell, b).matches(&a) != (op == "!="),
                "=~" => {
                    // Quoted text stands for itself; the rest, also from a
                    // variable, is the expression.
                    let regex = crate::regex::Regex::new(&expand_regex(shell, b))?;
                    let regex = regex.ignoring_case(shell.shopt.is_on("nocasematch"));
                    let found = regex.captures(&a)?;
                    let matched = found.is_some();
                    shell.set_list("BASH_REMATCH", found.unwrap_or_default());
                    matched
                }
                "<" => a < expand_word_single(shell, b),
                ">" => a > expand_word_single(shell, b),
                _ => {
                    let b = expand_word_single(shell, b);
                    crate::test_expr::eval(shell, &[a, op.clone(), b])?
                }
            }
        }
    })
}

fn exec_for_arithmetic(
    shell: &mut Shell,
    init: &str,
    condition: &str,
    step: &str,
    body: &[Statement],
) -> i32 {
    // Any of the three may be left out.
    let run = |shell: &mut Shell, text: &str, missing: bool| {
        if text.trim().is_empty() {
            return missing;
        }
        expand_arith(shell, text).truth()
    };
    run(shell, init, true);
    let mut status = 0;
    while !expansion_failed(shell) && run(shell, condition, true) && !shell.unwinding() {
        status = exec_block(shell, body);
        if shell.unwinding() || loop_should_break(shell) {
            break;
        }
        run(shell, step, true);
    }
    if expansion_failed(shell) {
        return 1;
    }
    status
}

/// `select NAME in ITEMS`: show the items as a menu, read a number and run the
/// body with the item in NAME and the line in `REPLY`, until `break` or the
/// end of the input.
fn exec_select(shell: &mut Shell, var: &str, items: &[String], body: &[Statement]) -> i32 {
    if items.is_empty() {
        return 0;
    }
    let mut status = 0;
    let mut show = true;
    while !shell.unwinding() {
        if show {
            for (i, item) in items.iter().enumerate() {
                errln!("{}) {item}", i + 1);
            }
        }
        let prompt = shell.get_var("PS3").unwrap_or_else(|| "#? ".to_string());
        err!("{prompt}");
        ioctx::flush();
        let mut line = String::new();
        if !matches!(ioctx::read_line(&mut line), Ok(n) if n > 0) {
            errln!();
            return 1;
        }
        let line = line.trim();
        // An empty line asks for the menu again.
        show = line.is_empty();
        if show {
            continue;
        }
        let chosen = line.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let item = chosen.and_then(|n| items.get(n));
        shell.set_var("REPLY", line);
        shell.set_var(var, item.map_or("", String::as_str));
        if expansion_failed(shell) {
            return 1;
        }
        status = exec_block(shell, body);
        if loop_should_break(shell) {
            break;
        }
    }
    status
}

/// `( ... )`: what it changes in the shell is undone at the end, and `exit` or
/// `return` end it alone.
fn exec_subshell(shell: &mut Shell, body: &[Statement]) -> i32 {
    // Inside `try`, the first failure ends the subshell, as `set -e` would.
    let in_try = shell.try_depth > 0;
    let outer = (shell.try_depth, shell.config.interactive);
    shell.try_depth = 0;
    let status = crate::subshell::isolated(shell, |shell| {
        if in_try {
            shell.errexit = true;
            shell.config.interactive = false;
        }
        contained(shell, |sh| exec_block(sh, body))
    });
    (shell.try_depth, shell.config.interactive) = outer;
    status
}

/// Run `input` as `( )` does, without its status counting for anything.
pub(crate) fn run_contained(shell: &mut Shell, input: &str) -> i32 {
    let outer = (shell.unchecked, shell.try_depth);
    let failed = std::mem::take(&mut shell.expand_failed);
    (shell.unchecked, shell.try_depth) = (0, 0);
    let status = crate::subshell::isolated(shell, |shell| {
        shell.errexit = false;
        contained(shell, |sh| eval_script(sh, input))
    });
    (shell.unchecked, shell.try_depth) = outer;
    shell.expand_failed = failed;
    status
}

/// Consumes a pending `break`/`continue`; returns true if the loop must stop.
fn loop_should_break(shell: &mut Shell) -> bool {
    matches!(shell.loop_signal.take(), Some(LoopSignal::Break))
}

/// Run a builtin, which fails if it writes to an output closed with `>&-`.
fn checked_builtin(shell: &mut Shell, name: &str, args: &[String]) -> i32 {
    ioctx::wrote_to_closed();
    let status = run_builtin(shell, name, args);
    if ioctx::wrote_to_closed() {
        errln!("intentshell: {name}: standard output is closed");
        return if status == 0 { 1 } else { status };
    }
    status
}

/// Run the traps of signals that have arrived.
pub fn run_pending_traps(shell: &mut Shell) {
    while let Some((name, number)) = sys::take_signal() {
        match shell.traps.get(name).cloned() {
            Some(command) => run_trap(shell, &command),
            // Caught only so that the EXIT trap runs.
            None if shell.traps.contains_key("EXIT") => shell.should_exit = Some(128 + number),
            None => {}
        }
    }
}

/// Run the trap of `ERR` or `DEBUG`, in a function only if it `reaches` there.
fn run_event_trap(shell: &mut Shell, event: &str, reaches: bool) {
    if shell.in_trap || (shell.function_depth > 0 && !reaches) {
        return;
    }
    if let Some(command) = shell.traps.get(event).cloned() {
        let subst = shell.subst_status.take();
        run_trap(shell, &command);
        shell.subst_status = subst;
    }
}

/// The `RETURN` trap, when a function or a `source` ends.
pub(crate) fn run_return_trap(shell: &mut Shell) {
    if !shell.unwinding() {
        run_event_trap(shell, "RETURN", true);
    }
}

fn run_trap(shell: &mut Shell, command: &str) {
    let status = shell.last_status;
    let outer = std::mem::replace(&mut shell.unchecked, 0);
    let nested = std::mem::replace(&mut shell.in_trap, true);
    eval_script(shell, command);
    shell.in_trap = nested;
    shell.unchecked = outer;
    shell.last_status = status;
}

/// Run the `EXIT` trap, once. Returns the status to leave with: `code`, unless
/// the trap itself calls `exit`.
pub fn run_exit_trap(shell: &mut Shell, code: i32) -> i32 {
    let Some(command) = shell.traps.remove("EXIT") else {
        return code;
    };
    let exit = shell.should_exit.take();
    let code = exit.unwrap_or(code);
    shell.last_status = code;
    run_trap(shell, &command);
    let chosen = shell.should_exit.take();
    shell.should_exit = chosen.or(exit);
    chosen.unwrap_or(code)
}

pub fn exec_block(shell: &mut Shell, stmts: &[Statement]) -> i32 {
    let mut status = shell.last_status;
    for s in stmts {
        status = exec_statement(shell, s);
        shell.last_status = status;
        run_pending_traps(shell);
        if shell.unwinding() || shell.loop_signal.is_some() {
            break;
        }
    }
    status
}

/// Run a list whose status is only being tested.
fn exec_condition(shell: &mut Shell, list: &List) -> i32 {
    shell.unchecked += 1;
    let status = exec_list(shell, list);
    shell.unchecked -= 1;
    status
}

fn exec_list(shell: &mut Shell, list: &List) -> i32 {
    let mut status = 0;
    let stages = std::iter::once((None, &list.first))
        .chain(list.rest.iter().map(|(op, pipe)| (Some(*op), pipe)));
    for (idx, (op, pipe)) in stages.enumerate() {
        match op {
            Some(ListOp::And) if status != 0 => continue,
            Some(ListOp::Or) if status == 0 => continue,
            _ => {}
        }
        // `&&` and `||` test everything but the last command.
        let tested = idx < list.rest.len() || pipe.negated;
        shell.unchecked += usize::from(tested);
        status = exec_pipeline(shell, pipe);
        shell.unchecked -= usize::from(tested);
        shell.last_status = status;
        // A block has already dealt with the failures inside it. A subshell
        // has only ended itself.
        let block = matches!(pipe.commands.as_slice(), [Command::Block { kind, .. }]
            if !matches!(**kind, StmtKind::Subshell(_) | StmtKind::Cond(_) | StmtKind::Arith(_)));
        if status != 0 && !tested && !block {
            command_failed(shell, status);
        }
        if shell.unwinding() || shell.loop_signal.is_some() {
            break;
        }
    }
    status
}

fn exec_pipeline(shell: &mut Shell, pipe: &Pipeline) -> i32 {
    closing_substitutions(shell, |shell| exec_stages(shell, pipe))
}

fn exec_stages(shell: &mut Shell, pipe: &Pipeline) -> i32 {
    let started = pipe
        .timed
        .then(|| (std::time::Instant::now(), sys::children_times()));
    let status = match pipe.commands.as_slice() {
        [Command::Simple(cmd)] => exec_simple(shell, cmd),
        [Command::Block {
            kind,
            redirects,
            raw,
            ..
        }] => {
            let redirs = expand_redirects(shell, redirects);
            if expansion_failed(shell) {
                return 1;
            }
            exec_redirected_block(shell, kind, &redirs, raw)
        }
        cmds => exec_multi_pipeline(shell, cmds),
    };
    if let Some((start, (user, system))) = started {
        let (user_now, system_now) = sys::children_times();
        errln!(
            "\nreal\t{:.3}s\nuser\t{:.3}s\nsys\t{:.3}s",
            start.elapsed().as_secs_f64(),
            user_now - user,
            system_now - system
        );
    }
    if pipe.negated && !shell.unwinding() {
        i32::from(status == 0)
    } else {
        status
    }
}

fn exec_redirected_block(shell: &mut Shell, kind: &StmtKind, redirs: &[Redir], raw: &str) -> i32 {
    if redirs.is_empty() {
        return exec_kind(shell, kind);
    }
    if !maybe_auto_snapshot(shell, &[], &written_files(redirs), raw) {
        return 1;
    }
    with_redirects(redirs, || exec_kind(shell, kind))
}

fn expand_assignments(shell: &mut Shell, cmd: &SimpleCommand) -> Vec<(String, String)> {
    cmd.assignments
        .iter()
        .map(|(k, v)| {
            let value = expand_word_single(shell, v);
            match k.strip_suffix('+') {
                Some(name) => (
                    name.to_string(),
                    shell.get_var(name).unwrap_or_default() + &value,
                ),
                None => (k.clone(), value),
            }
        })
        .collect()
}

/// `declare -A m=([a]=1)`, `local a=(x y)` and the like: declare the names, then
/// give them their lists. `None` if the command has no such argument.
fn declare_lists(shell: &mut Shell, cmd: &SimpleCommand) -> Option<i32> {
    let list_of = |w: &Word| match w.parts.as_slice() {
        [WordPart::Literal(_), WordPart::List { .. } | WordPart::Pairs(_)] => {
            crate::parser::try_split_assignment(w)
        }
        _ => None,
    };
    let mut lists = Vec::new();
    let mut plain = cmd.clone();
    for w in &mut plain.words {
        if let Some((target, value)) = list_of(w) {
            *w = Word::plain(target.trim_end_matches('+'));
            lists.push((target, value));
        }
    }
    if lists.is_empty() {
        return None;
    }
    let name = plain.words.first().and_then(Word::as_literal);
    // Nothing can be assigned any more once a name is readonly.
    let options = plain.words.iter().skip(1).filter_map(Word::as_literal);
    let readonly = name.as_deref() == Some("readonly")
        || options
            .take_while(|o| o.starts_with('-'))
            .any(|o| o.contains('r'));
    let give = |shell: &mut Shell| {
        for (target, value) in &lists {
            let items = match value.parts.as_slice() {
                [WordPart::Pairs(_)] => Value::List(Vec::new()),
                _ => expand_value(shell, value),
            };
            if !shell.expand_failed {
                assign(shell, target, value, items);
            }
        }
        i32::from(expansion_failed(shell))
    };
    if readonly {
        for word in plain.words.iter().skip(1).filter_map(Word::as_literal) {
            if word.starts_with('-') && word.contains('A') {
                for (target, _) in &lists {
                    shell.make_map(target.trim_end_matches('+'));
                }
            }
        }
        let status = give(shell);
        return Some(if status == 0 {
            exec_simple(shell, &plain)
        } else {
            status
        });
    }
    // Set outside this function, it stays what it is there.
    let status = exec_simple(shell, &plain);
    Some(if status == 0 { give(shell) } else { status })
}

/// Do the assignment `target=word`, where the word has the value `value`. The
/// target may be an item (`a[1]`) and may end in a `+`.
fn assign(shell: &mut Shell, target: &str, word: &Word, value: Value) {
    let (name, appends) = match target.strip_suffix('+') {
        Some(name) => (name, true),
        None => (target, false),
    };
    if let Some((list, index)) = name.strip_suffix(']').and_then(|n| n.split_once('[')) {
        let item = crate::expand::item_name(shell, list, index);
        if shell.expand_failed {
            return;
        }
        let mut text = value.into_text();
        if appends {
            text.insert_str(0, &shell.get_var(&item).unwrap_or_default());
        }
        shell.set_var(&item, &text);
        return;
    }
    if let [WordPart::Pairs(items)] = word.parts.as_slice() {
        assign_pairs(shell, name, items, appends);
        return;
    }
    // `m=()` empties a list with names, which stays one.
    if shell.is_map(name) && !matches!(&value, Value::List(items) if items.is_empty()) {
        errln!("intentshell: {name}: write the keys: {name}=([key]=value)");
        shell.expand_failed = true;
        return;
    }
    let value = if appends {
        appended(shell, name, value)
    } else {
        value
    };
    let is_map = shell.is_map(name);
    match value {
        Value::Text(s) => shell.set_var(name, &s),
        Value::List(items) => shell.set_list(name, items),
    }
    if is_map {
        shell.make_map(name);
    }
}

/// `name=([key]=value ...)`. An item without a key comes after the one before.
fn assign_pairs(shell: &mut Shell, name: &str, items: &[(Option<Word>, Word)], appends: bool) {
    let is_map = shell.is_map(name);
    let mut next = 0i64;
    if appends {
        next = shell.list_keys(name).len() as i64;
    } else {
        shell.set_list(name, Vec::new());
        if is_map {
            shell.make_map(name);
        }
    }
    for (key, value) in items {
        let value = expand_word_single(shell, value);
        let key = match key {
            Some(key) if is_map => expand_word_single(shell, key),
            Some(key) => {
                next = expand_int(shell, &key.raw_approx());
                next.to_string()
            }
            None if is_map => {
                errln!("intentshell: {name}: write the key of '{value}': [key]={value}");
                shell.expand_failed = true;
                return;
            }
            None => next.to_string(),
        };
        if shell.expand_failed {
            return;
        }
        next += 1;
        shell.set_var(&format!("{name}[{key}]"), &value);
    }
}

/// `name+=value`: text is added to the end of text, items to a list.
fn appended(shell: &Shell, name: &str, value: Value) -> Value {
    let old = match shell.get_list(name) {
        Some(items) => Value::List(items.to_vec()),
        None => Value::Text(shell.get_var(name).unwrap_or_default()),
    };
    match (old, value) {
        (Value::Text(old), Value::Text(new)) => Value::Text(old + &new),
        (Value::List(mut old), Value::List(new)) => {
            old.extend(new);
            Value::List(old)
        }
        (Value::List(mut old), Value::Text(new)) => {
            old.push(new);
            Value::List(old)
        }
        (Value::Text(old), Value::List(mut new)) => {
            if !old.is_empty() {
                new.insert(0, old);
            }
            Value::List(new)
        }
    }
}

/// `set -k`: the command with the assignments among its words in front.
fn with_keywords<'a>(shell: &Shell, cmd: &'a SimpleCommand) -> Cow<'a, SimpleCommand> {
    let is_assignment = |w: &&Word| crate::parser::try_split_assignment(w).is_some();
    if !shell.options.keyword || !cmd.words.iter().any(|w| is_assignment(&w)) {
        return Cow::Borrowed(cmd);
    }
    let mut cmd = cmd.clone();
    let (assignments, words) = cmd.words.iter().partition::<Vec<&Word>, _>(is_assignment);
    let assignments = assignments.into_iter();
    let assignments: Vec<_> = assignments
        .filter_map(crate::parser::try_split_assignment)
        .collect();
    cmd.words = words.into_iter().cloned().collect();
    cmd.assignments.extend(assignments);
    Cow::Owned(cmd)
}

fn exec_simple(shell: &mut Shell, cmd: &SimpleCommand) -> i32 {
    let cmd = &*with_keywords(shell, cmd);
    // `set -t` was on an earlier line.
    if shell.options.onecmd && shell.function_depth == 0 && cmd.line != shell.last_line {
        shell.should_exit = Some(shell.last_status);
        return shell.last_status;
    }
    // In a trap `$LINENO` is where the shell was.
    if !shell.in_trap {
        shell.line = cmd.line;
        if !shell.traps.is_empty() {
            shell.trap_command.clone_from(&cmd.raw);
            run_event_trap(shell, "DEBUG", shell.options.functrace);
            if shell.unwinding() {
                return shell.last_status;
            }
        }
    }
    shell.subst_status = None;
    shell.expand_failed = false;
    if let Some(status) = declare_lists(shell, cmd) {
        return status;
    }
    let args = expand_words(shell, &cmd.words);
    if expansion_failed(shell) {
        return 1;
    }

    // Only assignments (x=hello) and redirections (> file). The status is
    // that of the last `$(...)`.
    if args.is_empty() {
        for (k, v) in &cmd.assignments {
            let value = match v.parts.as_slice() {
                [WordPart::Pairs(_)] => Value::Text(v.raw_approx()),
                _ => expand_value(shell, v),
            };
            if expansion_failed(shell) {
                return 1;
            }
            if shell.xtrace {
                trace(&[format!("{k}={}", quote_if_needed(&shown(&value)))]);
            }
            assign(shell, k, v, value);
        }
        let redirs = expand_redirects(shell, &cmd.redirects);
        let status = shell.subst_status.take().unwrap_or(0);
        if expansion_failed(shell) {
            return 1;
        }
        if redirs.is_empty() {
            return status;
        }
        if !maybe_auto_snapshot(shell, &[], &written_files(&redirs), &cmd.raw) {
            return 1;
        }
        return with_redirects(&redirs, || status);
    }

    let assigns = expand_assignments(shell, cmd);
    let redirs = expand_redirects(shell, &cmd.redirects);
    if expansion_failed(shell) {
        return 1;
    }
    if name_is_quoted(cmd) {
        shell.active_aliases.push(args[0].clone());
        let status = run_command(shell, &args, &assigns, &redirs, &cmd.raw);
        shell.active_aliases.pop();
        return status;
    }
    run_command(shell, &args, &assigns, &redirs, &cmd.raw)
}

/// Run `f` with the variables of `assigns` set, then put them back.
fn with_assigns(
    shell: &mut Shell,
    assigns: &[(String, String)],
    f: impl FnOnce(&mut Shell) -> i32,
) -> i32 {
    let before: Vec<_> = assigns
        .iter()
        .map(|(name, value)| {
            let old = (
                shell.vars.get(name).cloned(),
                shell.lists.get(name).cloned(),
                std::env::var_os(name),
            );
            shell.set_var(name, value);
            (name, old)
        })
        .collect();
    let status = f(shell);
    for (name, (var, list, environment)) in before.into_iter().rev() {
        match var {
            Some(v) => shell.vars.insert(name.clone(), v),
            None => shell.vars.remove(name),
        };
        match list {
            Some(l) => shell.lists.insert(name.clone(), l),
            None => shell.lists.remove(name),
        };
        if let Some(value) = environment {
            std::env::set_var(name, value);
        }
    }
    status
}

/// Run `f`, then close the process substitutions it opened.
fn closing_substitutions(shell: &mut Shell, f: impl FnOnce(&mut Shell) -> i32) -> i32 {
    let mark = shell.procsubs.len();
    let status = f(shell);
    crate::procsub::release(shell, mark);
    status
}

fn shown(value: &Value) -> String {
    match value {
        Value::Text(s) => s.clone(),
        Value::List(items) => items.join(" "),
    }
}

/// Print a command for `set -x`.
fn trace(words: &[String]) {
    errln!("+ {}", words.join(" "));
}

fn trace_command(shell: &Shell, args: &[String], assigns: &[(String, String)]) {
    if shell.xtrace {
        let words: Vec<String> = assigns
            .iter()
            .map(|(k, v)| format!("{k}={}", quote_if_needed(v)))
            .chain(args.iter().map(|a| quote_if_needed(a)))
            .collect();
        trace(&words);
    }
}

/// The text that alias `name` stands for, unless it is being run already.
fn alias_text(shell: &Shell, name: &str) -> Option<String> {
    if !shell.shopt.is_on("expand_aliases") {
        return None;
    }
    shell
        .aliases
        .get(name)
        .filter(|_| !shell.active_aliases.iter().any(|a| a == name))
        .cloned()
}

/// Is the name of the command quoted (`\ls`, `'ls'`)? Then no alias is meant.
fn name_is_quoted(cmd: &SimpleCommand) -> bool {
    let quoted = |p: &WordPart| matches!(p, WordPart::SingleQuoted(_) | WordPart::DoubleQuoted(_));
    (cmd.assignments.is_empty() && cmd.raw.trim_start().starts_with('\\'))
        || cmd
            .words
            .first()
            .is_some_and(|w| w.parts.iter().any(quoted))
}

/// `args` with the aliases in front replaced, and the names of these. Aliases
/// that are more than a command with its words (a pipeline, a redirection)
/// give `None`: they are run as text.
fn expand_aliases(shell: &mut Shell, args: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    let mut args = args.to_vec();
    let mut used: Vec<String> = Vec::new();
    // Where a name that may be an alias is. An alias that ends in a blank
    // makes the word after it one too, as in `alias sudo='sudo '`.
    let mut at = 0;
    while let Some(name) = args.get(at).cloned() {
        let Some(text) = alias_text(shell, &name).filter(|_| !used.contains(&name)) else {
            break;
        };
        let words = plain_words(&text)?;
        let words = expand_words(shell, &words);
        let next = at + words.len();
        args.splice(at..=at, words);
        used.push(name);
        if text.ends_with([' ', '\t']) {
            // The words so far are settled only if they are not aliases.
            let again = alias_text(shell, &args[at]).is_some_and(|_| !used.contains(&args[at]));
            if !again {
                at = next;
            }
        }
    }
    (!args.is_empty()).then_some((args, used))
}

/// The words of `text` if it is one command and nothing else.
fn plain_words(text: &str) -> Option<Vec<Word>> {
    let mut script = parse_script(text).ok()?;
    let statement = script.statements.pop()?;
    let StmtKind::List(mut list) = statement.kind else {
        return None;
    };
    let plain = script.statements.is_empty()
        && !statement.background
        && list.rest.is_empty()
        && !list.first.negated
        && !list.first.timed
        && list.first.commands.len() == 1;
    match list.first.commands.pop()? {
        Command::Simple(c)
            if plain
                && c.assignments.is_empty()
                && c.redirects.is_empty()
                && !c.words.is_empty() =>
        {
            Some(c.words)
        }
        _ => None,
    }
}

/// `env NAME=VALUE PROGRAM`, `env -i` and the like are for the program. The
/// builtin is the table: `env`, `env WORD` and `env --json`.
fn runs_program(args: &[String]) -> bool {
    let options = |a: &&String| a.starts_with('-') && *a != "--json";
    args.iter().filter(|a| *a != "--json").count() > 1
        || args.iter().any(|a| a.contains('='))
        || args.iter().any(|a| options(&a))
}

/// `where` is also an English word and a Windows program: it is the table
/// filter only when it has input or is followed by a comparison.
fn is_builtin_call(shell: &Shell, args: &[String]) -> bool {
    shell.has_builtin(&args[0])
        && !(args[0] == "env" && runs_program(&args[1..]))
        && (args[0] != "where"
            || args.len() == 1
            || ioctx::stdin_redirected()
            || args.get(2).is_some_and(|op| crate::filter::is_operator(op)))
}

/// `command -p NAME ARG...` as `NAME ARG...`, where a program is the one that the
/// system came with, whatever `PATH` says.
fn with_standard_path(shell: &Shell, args: &[String]) -> Option<Vec<String>> {
    let [command, option, name, rest @ ..] = args else {
        return None;
    };
    if command != "command" || option != "-p" || shell.functions.contains_key("command") {
        return None;
    }
    let mut words = vec![name.clone()];
    if !shell.has_builtin(name) {
        if let Some(path) = Shell::find_standard(name) {
            words[0] = path.display().to_string();
        }
    }
    words.extend_from_slice(rest);
    Some(words)
}

/// Run a command whose words are already expanded.
fn run_command(
    shell: &mut Shell,
    args: &[String],
    assigns: &[(String, String)],
    redirs: &[Redir],
    raw: &str,
) -> i32 {
    trace_command(shell, args, assigns);

    // `command NAME` and `builtin NAME` run NAME without aliases or functions.
    let standard = with_standard_path(shell, args);
    let mut args = standard.as_deref().unwrap_or(args);
    let mut plain = standard.is_some();
    while args.len() > 1
        && matches!(args[0].as_str(), "command" | "builtin")
        && !args[1].starts_with('-')
        && (plain || !shell.functions.contains_key(&args[0]))
    {
        if args[0] == "builtin" && !shell.has_builtin(&args[1]) {
            errln!("intentshell: builtin: {}: not a builtin", args[1]);
            return 1;
        }
        args = &args[1..];
        plain = true;
    }
    let bin = &args[0];

    if bin == "exec" && (plain || !shell.functions.contains_key(bin)) {
        if !maybe_auto_snapshot(shell, &args[1..], &written_files(redirs), raw) {
            return 1;
        }
        return exec_replace(shell, &args[1..], assigns, redirs);
    }

    if let Some(mut text) = alias_text(shell, bin).filter(|_| !plain) {
        let mark = shell.active_aliases.len();
        let status = if let Some((words, used)) = expand_aliases(shell, args) {
            shell.active_aliases.extend(used);
            run_command(shell, &words, assigns, redirs, raw)
        } else {
            if !maybe_auto_snapshot(shell, &[], &written_files(redirs), raw) {
                return 1;
            }
            shell.active_aliases.push(bin.clone());
            for a in &args[1..] {
                text.push(' ');
                text.push_str(&quote_if_needed(a));
            }
            for (name, value) in assigns.iter().rev() {
                text.insert_str(0, &format!("{name}={} ", quote_if_needed(value)));
            }
            with_redirects(redirs, || eval_script(shell, &text))
        };
        shell.active_aliases.truncate(mark);
        return status;
    }

    // Shell function call
    if let Some(fdef) = shell.functions.get(bin).cloned().filter(|_| !plain) {
        if !maybe_auto_snapshot(shell, &[], &written_files(redirs), raw) {
            return 1;
        }
        return with_redirects(redirs, || {
            call_function(shell, bin, &fdef, &args[1..], assigns)
        });
    }

    // Check auto-snapshot before mutating commands or output redirections
    if !maybe_auto_snapshot(shell, args, &written_files(redirs), raw) {
        return 1;
    }

    // Builtins
    let piped_file = redirs.iter().any(|(k, _)| k.feeds_stdin());
    if is_builtin_call(shell, args)
        || (piped_file && shell.has_builtin(bin) && !(bin == "env" && runs_program(&args[1..])))
    {
        shell.expand_failed = false;
        // `IFS=: read a b`: these see what is assigned in front of them.
        let status = if matches!(
            bin.as_str(),
            "read" | "eval" | "source" | "." | "mapfile" | "readarray" | "let"
        ) {
            with_assigns(shell, assigns, |shell| {
                with_redirects(redirs, || checked_builtin(shell, bin, &args[1..]))
            })
        } else {
            with_redirects(redirs, || checked_builtin(shell, bin, &args[1..]))
        };
        // It tried to change a readonly variable.
        return if expansion_failed(shell) { 1 } else { status };
    }

    // Command provided by a native (binary) module
    if let Some(status) = native_dispatch(shell, args, assigns, redirs, raw) {
        return status;
    }

    // External command?
    if Shell::find_executable(bin).is_some() {
        // `kill` is a program and knows nothing about the shell's jobs.
        if bin == "kill" {
            let pids = job_pids(shell, args);
            let status = with_redirects(redirs, || exec_external(shell, &pids, assigns, &[], raw));
            if !args
                .iter()
                .any(|a| matches!(a.as_str(), "-STOP" | "-TSTP" | "-CONT" | "-0"))
            {
                wake_killed_jobs(shell, args);
            }
            return status;
        }
        return with_redirects(redirs, || exec_external(shell, args, assigns, &[], raw));
    }

    // `shopt -s autocd`: the name of a directory goes there.
    if shell.shopt.is_on("autocd") && shell.config.interactive && args.len() == 1 {
        let dir = std::path::Path::new(bin);
        if dir.is_dir() && redirs.is_empty() && assigns.is_empty() {
            outln!("cd -- {}", quote_if_needed(bin));
            return run_builtin(shell, "cd", args);
        }
    }

    // Auto-intent fallback: if it looks like natural language and no binary matches
    if shell.config.auto_intent && redirs.is_empty() && assigns.is_empty() {
        let raw_line = if !raw.is_empty() {
            raw.to_string()
        } else {
            args.join(" ")
        };
        if looks_like_natural_language(&raw_line) {
            if shell.config.interactive {
                outln!(
                    "{}",
                    paint(
                        &format!(
                            "✦ '{}' isn't a command — planning as natural language intent…",
                            bin
                        ),
                        MAGENTA
                    )
                );
            }
            return handle_intent_interactive(shell, &raw_line);
        }
    }

    with_redirects(redirs, || command_not_found(bin))
}

/// Replace each `%N` that names a job with its process id.
fn job_pids(shell: &Shell, args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in args {
        let job = a
            .strip_prefix('%')
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| shell.jobs.iter().find(|j| j.id == n));
        let Some(job) = job else {
            out.push(a.clone());
            continue;
        };
        if cfg!(windows) {
            out.push(job.pid.to_string());
            continue;
        }
        // The whole process group, so that pipelines end too.
        if !out.iter().any(|a| a == "--") {
            out.push("--".to_string());
        }
        out.push(format!("-{}", job.pid));
    }
    out
}

/// `kill` of a stopped job has to resume it, or the signal waits.
fn wake_killed_jobs(shell: &Shell, args: &[String]) {
    for a in args {
        let job = a
            .strip_prefix('%')
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| shell.jobs.iter().find(|j| j.id == n && j.stopped));
        if let Some(job) = job {
            sys::continue_group(job.pid);
        }
    }
}

/// Whether `exec` was given `-l`, its `-a NAME`, and whether it was given `-c`.
type ExecOptions<'a> = (bool, Option<&'a str>, bool);

fn exec_options(args: &[String]) -> Result<(&[String], ExecOptions<'_>), String> {
    let (mut login, mut name, mut clean) = (false, None, false);
    let mut args = args;
    while let [word, rest @ ..] = args {
        let Some(letters) = word.strip_prefix('-').filter(|l| !l.is_empty()) else {
            break;
        };
        args = rest;
        if letters == "-" {
            break;
        }
        for (i, letter) in letters.char_indices() {
            match letter {
                'l' => login = true,
                'c' => clean = true,
                'a' if i + 1 < letters.len() => name = Some(&letters[i + 1..]),
                'a' => {
                    let [value, rest @ ..] = args else {
                        return Err("-a needs a name".to_string());
                    };
                    name = Some(value.as_str());
                    args = rest;
                }
                _ => {
                    return Err(format!(
                        "unsupported option '-{letter}' (it has -a, -c and -l)"
                    ))
                }
            }
            if letter == 'a' {
                break;
            }
        }
    }
    Ok((args, (login, name, clean)))
}

/// `exec CMD ARG...` replaces the shell with a program. `exec` with only
/// redirections keeps them for the rest of the shell.
fn exec_replace(
    shell: &mut Shell,
    args: &[String],
    assigns: &[(String, String)],
    redirs: &[Redir],
) -> i32 {
    let (args, start) = match exec_options(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            errln!("{} exec: {e}", paint("intentshell:", RED));
            return 2;
        }
    };
    let login;
    let start = match start {
        // A login shell has a dash before its name.
        (true, name, clean) => {
            login = format!(
                "-{}",
                name.or(args.first().map(String::as_str)).unwrap_or("")
            );
            Start {
                name: Some(&login),
                clean,
                ..Start::default()
            }
        }
        (false, name, clean) => Start {
            name,
            clean,
            ..Start::default()
        },
    };
    if args.is_empty() {
        return match enter_redirects(redirs) {
            Ok(scope) => {
                scope.keep();
                0
            }
            Err(e) => {
                errln!("{} {e}", paint("intentshell:", RED));
                1
            }
        };
    }
    let status = with_redirects(redirs, || {
        if Shell::find_executable(&args[0]).is_none() {
            return command_not_found(&args[0]);
        }
        // Inside `( )` and `$( )` the shell has to stay, as it does while
        // output is being collected in memory.
        let buffered = matches!(ioctx::out_dest(), Dest::Buffer(_))
            || matches!(ioctx::err_dest(), Dest::Buffer(_));
        if shell.subshell_depth > 0 || buffered {
            return run_here(args, assigns, &start);
        }
        let result =
            external_command(args, assigns, &start, sys::Place::Here).and_then(|(command, _)| {
                ioctx::flush();
                sys::replace_process(command)
            });
        match result {
            Ok(()) => 0,
            Err(e) => {
                errln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
                126
            }
        }
    });
    // A script ends here whether the program ran or could not.
    let stays = matches!(status, 126 | 127) && shell.shopt.is_on("execfail");
    if !shell.config.interactive && !stays {
        shell.should_exit = Some(status);
    }
    status
}

fn command_not_found(bin: &str) -> i32 {
    errln!(
        "{} command not found: {}  {}",
        paint("intentshell:", RED),
        bin,
        paint("(tip: prefix with '?' for intent mode)", DIM)
    );
    127
}

/// Call the function `name`, or give `None` if there is none.
pub fn run_function(shell: &mut Shell, name: &str, args: &[String]) -> Option<i32> {
    let fdef = shell.functions.get(name)?.clone();
    Some(call_function(shell, name, &fdef, args, &[]))
}

fn call_function(
    shell: &mut Shell,
    name: &str,
    fdef: &FunctionDef,
    args: &[String],
    assigns: &[(String, String)],
) -> i32 {
    // A function runs as it was written, whatever its caller uses.
    let outer_sh = std::mem::replace(&mut shell.options.sh, fdef.sh);
    let line = shell.line;
    shell.calls.enter(name, &fdef.file, line);
    let status = if fdef.sh {
        call_sh_function(shell, fdef, args, assigns)
    } else {
        shell.locals.push(None);
        let status = call_ish_function(shell, fdef, args, assigns);
        shell.locals.pop();
        status
    };
    shell.options.sh = outer_sh;
    shell.calls.leave();
    shell.line = line;
    status
}

/// A function of `set -o sh`: only its parameters and what it declares with
/// `local` or `declare` end with it.
fn call_sh_function(
    shell: &mut Shell,
    fdef: &FunctionDef,
    args: &[String],
    assigns: &[(String, String)],
) -> i32 {
    let saved_pos = std::mem::replace(&mut shell.positional_args, args.to_vec());
    shell.locals.push(Some(HashMap::new()));
    for (i, name) in fdef.params.iter().enumerate() {
        shell.note_local(name);
        shell.unset_var(name);
        shell.set_var(name, args.get(i).map_or("", String::as_str));
    }
    for (name, value) in assigns {
        shell.note_local(name);
        shell.set_var(name, value);
    }
    let status = run_function_body(shell, fdef);
    shell.positional_args = saved_pos;
    for (name, saved) in shell.locals.pop().flatten().unwrap_or_default() {
        shell.put_back(&name, saved);
    }
    if shell.function_depth == 0 {
        shell.globals.clear();
        shell.through_refs.clear();
    }
    status
}

/// The commands of a function, with its `RETURN` trap.
fn run_function_body(shell: &mut Shell, fdef: &FunctionDef) -> i32 {
    // The trap around it is for the function around it, unless `set -T`.
    let outer_trap = match shell.options.functrace {
        true => None,
        false => shell.traps.remove("RETURN"),
    };
    shell.function_depth += 1;
    let status = exec_block(shell, &fdef.body);
    let returned = shell.return_signal.take();
    run_return_trap(shell);
    shell.return_signal = returned;
    shell.function_depth -= 1;
    if let Some(command) = outer_trap {
        shell.traps.entry("RETURN".into()).or_insert(command);
    }
    shell.loop_signal = None;
    shell.return_signal.take().unwrap_or(status)
}

fn call_ish_function(
    shell: &mut Shell,
    fdef: &FunctionDef,
    args: &[String],
    assigns: &[(String, String)],
) -> i32 {
    let saved_pos = std::mem::replace(&mut shell.positional_args, args.to_vec());
    let saved_getopts = shell.getopts;
    let saved_vars = shell.vars.clone();
    let saved_lists = shell.lists.clone();
    let saved_keys = shell.keys.clone();
    let saved_refs = shell.refs.clone();
    let saved_through = std::mem::take(&mut shell.through_refs);
    let saved_attributes = shell.attributes.clone();
    let params = fdef
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), args.get(i).cloned().unwrap_or_default()));
    for (k, v) in params.chain(assigns.iter().cloned()) {
        shell.lists.remove(&k);
        shell.keys.remove(&k);
        shell.refs.remove(&k);
        shell.vars.insert(k, v);
    }
    let status = run_function_body(shell, fdef);
    shell.getopts = saved_getopts;
    shell.positional_args = saved_pos;
    let vars = std::mem::replace(&mut shell.vars, saved_vars);
    let lists = std::mem::replace(&mut shell.lists, saved_lists);
    let attributes = std::mem::replace(&mut shell.attributes, saved_attributes);
    let keys = std::mem::replace(&mut shell.keys, saved_keys);
    shell.refs = saved_refs;
    // What `declare -g` named stays as the function left it, and so does what
    // it set through a reference.
    let through = std::mem::replace(&mut shell.through_refs, saved_through);
    for name in shell.globals.iter().chain(&through) {
        carry(name, &vars, &mut shell.vars);
        carry(name, &lists, &mut shell.lists);
        carry(name, &keys, &mut shell.keys);
        carry(name, &attributes, &mut shell.attributes);
    }
    // The caller may have it from its own caller in the same way.
    if shell.function_depth > 0 {
        let own: Vec<String> = through
            .into_iter()
            .filter(|t| shell.refs.values().any(|r| r == t))
            .collect();
        shell.through_refs.extend(own);
    }
    if shell.function_depth == 0 {
        shell.globals.clear();
    }
    status
}

fn carry<T: Clone>(name: &str, from: &HashMap<String, T>, to: &mut HashMap<String, T>) {
    match from.get(name) {
        Some(value) => to.insert(name.to_string(), value.clone()),
        None => to.remove(name),
    };
}

/// A command provided by a native module runs as `BIN COMMAND ARGS...` with
/// `INTENTSHELL_HOME` and `ISH_MODULE_DIR` set. Functions and builtins win.
struct Rewritten {
    args: Vec<String>,
    assigns: Vec<(String, String)>,
    /// Variables the module must not inherit.
    unset: Vec<String>,
    /// Open while the module runs.
    tunnel: Option<Tunnel>,
}

fn native_rewrite(
    shell: &Shell,
    args: &[String],
    assigns: &[(String, String)],
) -> Option<Result<Rewritten, String>> {
    if shell.functions.contains_key(&args[0]) || shell.has_builtin(&args[0]) {
        return None;
    }
    let (bin, nargs, module) = match shell.native_commands.get(&args[0]) {
        Some(bin) => {
            let mut v = vec![bin.display().to_string(), args[0].clone()];
            v.extend_from_slice(&args[1..]);
            (
                bin.clone(),
                v,
                shell.modules.iter().find(|m| m.commands.contains(&args[0])),
            )
        }
        None => {
            let m = shell.modules.iter().find(|m| {
                crate::modules::is_native(&m.path) && m.path.display().to_string() == args[0]
            })?;
            (m.path.clone(), args.to_vec(), Some(m))
        }
    };
    let mut nassigns = assigns.to_vec();
    nassigns.push((
        "INTENTSHELL_HOME".to_string(),
        shell.intentshell_home.display().to_string(),
    ));
    // Settings: shell variables named MODULE_* (e.g. MATH_PREC for module `math`)
    // reach the module even when they were not exported.
    if let Some(m) = module {
        let mut prefixes = vec![format!(
            "{}_",
            m.name.to_uppercase().replace(['-', '.'], "_")
        )];
        prefixes.extend(m.env_prefixes.iter().cloned());
        for (k, v) in &shell.vars {
            if prefixes.iter().any(|p| k.starts_with(p.as_str()))
                && !nassigns.iter().any(|(n, _)| n == k)
            {
                nassigns.push((k.clone(), v.clone()));
            }
        }
    }
    nassigns.push(("ISH_MODULE_BIN".to_string(), bin.display().to_string()));
    nassigns.push((
        "ISH_MODULE_DIR".to_string(),
        bin.parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
    ));
    let mut out = Rewritten {
        args: nargs,
        assigns: nassigns,
        unset: Vec::new(),
        tunnel: None,
    };
    if let Some(spec) = module.and_then(|m| m.connection.as_ref()) {
        if let Err(e) = apply_connection(shell, spec, &mut out) {
            return Some(Err(format!("{}: {e}", args[0])));
        }
    }
    Some(Ok(out))
}

/// Turn `--conn NAME`, or the type's default connection, into the variables
/// the module reads (see `crate::connections`).
fn apply_connection(
    shell: &Shell,
    spec: &crate::connections::Spec,
    out: &mut Rewritten,
) -> Result<(), String> {
    // args is BIN COMMAND ARGS...
    let mut rest = out.args.split_off(out.args.len().min(2));
    let named = crate::connections::take_conn_option(&mut rest)?;
    let help = matches!(
        rest.first().map(String::as_str),
        None | Some("help" | "--help" | "-h" | "version" | "--version")
    );
    let by_hand = rest.iter().any(|a| spec.overrides.contains(a));
    out.args.extend(rest);
    let set = |v: &str| {
        out.assigns.iter().any(|(n, x)| n == v && !x.is_empty())
            || std::env::var_os(v).is_some_and(|x| !x.is_empty())
    };
    if named.is_none() && (help || by_hand || spec.all_vars().any(set)) {
        return Ok(());
    }
    let ssh_setting = |v: &str| shell.get_var(v).filter(|s| !s.is_empty());
    let all = crate::connections::load(shell.system_dir.as_deref(), &shell.intentshell_home)?;
    let conn =
        match &named {
            Some(n) => Some(all.find(&spec.kind, n).ok_or_else(|| {
                format!("no {} connection named '{n}' (see: conn list)", spec.kind)
            })?),
            None => all.default_for(&spec.kind),
        };
    let Some(conn) = conn else {
        return Ok(());
    };
    let mut conn = conn.clone();
    // A type with its own `via` setting handles it itself.
    if conn.get("via").is_some() && !spec.takes("via") {
        if by_hand {
            return Err(format!(
                "{} cannot be combined with a connection that has 'via'",
                spec.overrides.join(", ")
            ));
        }
        let ssh = SshSettings {
            program: ssh_setting("SSHX_SSH").unwrap_or_else(|| "ssh".to_string()),
            dir: ssh_setting("SSHX_DIR").map(Into::into),
        };
        out.tunnel = Tunnel::open(&all, &mut conn, spec.takes("hostaddr"), &ssh)?;
        out.assigns.push((
            VIA_VAR.to_string(),
            conn.get("via").unwrap_or_default().to_string(),
        ));
    }
    let env = spec.env_for(&conn)?;
    if named.is_some() {
        out.unset = spec.all_vars().map(String::from).collect();
        out.assigns.retain(|(n, _)| !out.unset.contains(n));
    }
    out.assigns.extend(env);
    Ok(())
}

/// Run a native module command, then act on what it asked for in `ISH_EVENT_FILE`:
/// lines `EVENT<TAB>ARG...` fire a custom hook event; lines starting with `!` are
/// `ish` script run in the shell as the module (so it can `export`, `hook add`, ...).
fn native_dispatch(
    shell: &mut Shell,
    args: &[String],
    assigns: &[(String, String)],
    redirs: &[Redir],
    raw: &str,
) -> Option<i32> {
    let Rewritten {
        args: nargs,
        assigns: mut nassigns,
        unset,
        tunnel,
    } = match native_rewrite(shell, args, assigns)? {
        Ok(r) => r,
        Err(e) => {
            errln!("{} {e}", paint("intentshell:", RED));
            return Some(1);
        }
    };
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let evfile = std::env::temp_dir().join(format!(
        "ish-events-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    nassigns.push(("ISH_EVENT_FILE".to_string(), evfile.display().to_string()));
    // Only the module's own output is redirected, not that of its hooks.
    let status = with_redirects(redirs, || {
        let status = exec_external(shell, &nargs, &nassigns, &unset, raw);
        drop(tunnel);
        status
    });
    if let Ok(text) = std::fs::read_to_string(&evfile) {
        let _ = std::fs::remove_file(&evfile);
        let owner = shell
            .modules
            .iter()
            .find(|m| m.path.display().to_string() == nargs[0])
            .map(|m| m.name.clone());
        for line in text.lines() {
            if let Some(script) = line.strip_prefix('!') {
                let prev = std::mem::replace(&mut shell.current_module, owner.clone());
                let saved = shell.last_status;
                shell.unchecked += 1;
                crate::exec::eval_script(shell, script);
                shell.unchecked -= 1;
                shell.return_signal = None;
                shell.last_status = saved;
                shell.current_module = prev;
                continue;
            }
            let mut f = line.split('\t').map(str::to_string);
            if let Some(ev) = f.next() {
                if crate::hooks::valid_event(&ev) && !crate::hooks::is_core_event(&ev) {
                    let rest: Vec<String> = f.collect();
                    crate::hooks::run(shell, &ev, &rest);
                }
            }
        }
    }
    Some(status)
}

/// A redirection with its target expanded.
type Redir = (RedirectKind, String);

fn expand_redirects(shell: &mut Shell, redirects: &[Redirect]) -> Vec<Redir> {
    redirects
        .iter()
        .filter_map(|r| {
            let mut target = expand_word_single(shell, &r.target);
            if r.kind == RedirectKind::HereString {
                target.push('\n');
            }
            // `>&"$x"` with the name of a file in `x` writes to it, as `&>` does.
            let mut kind = r.kind;
            let is_fd = |t: &str| t.trim_end_matches('-').bytes().all(|b| b.is_ascii_digit());
            if kind == RedirectKind::Fd(1, FdOp::Dup) && r.var.is_none() && !is_fd(&target) {
                kind = RedirectKind::BothTrunc;
            }
            // `set -C`; `>|` writes anyway, and devices are no loss.
            if shell.options.noclobber
                && kind.overwrites()
                && !matches!(kind, RedirectKind::Fd(_, FdOp::Clobber))
                && std::path::Path::new(&target).is_file()
            {
                errln!("intentshell: {target}: cannot overwrite existing file (set -C)");
                shell.expand_failed = true;
            }
            if let (Some(name), false) = (&r.var, shell.expand_failed) {
                if let Err(e) = open_named(shell, name, r.kind, target) {
                    errln!("{} {e}", paint("intentshell:", RED));
                    shell.expand_failed = true;
                }
                return None;
            }
            Some((kind, target))
        })
        .collect()
}

/// `{name}>file`: open it as a free descriptor that stays open, as after
/// `exec`, and put its number into `name`. `{name}>&-` closes that again.
fn open_named(
    shell: &mut Shell,
    name: &str,
    kind: RedirectKind,
    target: String,
) -> Result<(), String> {
    let RedirectKind::Fd(_, op) = kind else {
        return Ok(());
    };
    let closes = op == FdOp::Dup && target.trim_start_matches('&') == "-";
    let fd = if closes {
        let value = shell.get_var(name).unwrap_or_default();
        let bad = |_| format!("{name}: '{value}' is not a descriptor");
        value.parse::<u32>().map_err(bad)?
    } else {
        (10..100)
            .find(|fd| matches!(ioctx::stream(*fd), Ok(None)))
            .ok_or("no descriptor is free")?
    };
    enter_redirects(&[(RedirectKind::Fd(fd, op), target)])?.keep();
    if !closes {
        shell.set_var(name, &fd.to_string());
    }
    Ok(())
}

/// The files that take part in automatic snapshots.
fn written_files(redirs: &[Redir]) -> Vec<String> {
    redirs
        .iter()
        .filter(|(kind, _)| kind.overwrites() || kind.appends())
        .map(|(_, target)| target.clone())
        // A pipe of `>(command)` is not a file to save.
        .filter(|target| {
            !target.starts_with("/dev/fd/")
                && !crate::procsub::is_stored(target)
                && target != "/dev/null"
        })
        .collect()
}

fn open_for_write(target: &str, append: bool) -> Result<File, String> {
    let path = sys::device_path(target);
    if append {
        OpenOptions::new().create(true).append(true).open(path)
    } else {
        File::create(path)
    }
    .map_err(|e| format!("{target}: {e}"))
}

/// Run `f` with the redirections in effect, or fail with status 1 if a file
/// cannot be opened.
fn with_redirects(redirs: &[Redir], f: impl FnOnce() -> i32) -> i32 {
    if redirs.is_empty() {
        return f();
    }
    match enter_redirects(redirs) {
        Ok(_scope) => f(),
        Err(e) => {
            errln!("{} {e}", paint("intentshell:", RED));
            1
        }
    }
}

/// Apply redirections from left to right, as a new innermost scope.
fn enter_redirects(redirs: &[Redir]) -> Result<Scope, String> {
    // What each descriptor is so far; `None` once it is closed.
    let mut streams: BTreeMap<u32, Option<Stream>> = BTreeMap::new();
    let text = |e: io::Error| e.to_string();
    for (kind, target) in redirs {
        let named = |e: io::Error| format!("{target}: {e}");
        let (fd, op) = match kind {
            RedirectKind::StdoutTrunc => (1, FdOp::Write),
            RedirectKind::StdoutAppend => (1, FdOp::Append),
            RedirectKind::Stdin => (0, FdOp::Read),
            RedirectKind::StderrTrunc => (2, FdOp::Write),
            RedirectKind::StderrAppend => (2, FdOp::Append),
            RedirectKind::StderrToOut => (2, FdOp::Dup),
            RedirectKind::StdoutToErr => (1, FdOp::Dup),
            RedirectKind::BothTrunc => (1, FdOp::Write),
            RedirectKind::BothAppend => (1, FdOp::Append),
            RedirectKind::HereDoc | RedirectKind::HereString => (0, FdOp::Here),
            RedirectKind::Fd(fd, op) => (*fd, *op),
        };
        let stream = match op {
            FdOp::Read => Some(Stream::File(
                File::open(sys::device_path(target)).map_err(named)?,
            )),
            FdOp::ReadWrite => {
                let mut options = OpenOptions::new();
                options.read(true).write(true).create(true).truncate(false);
                Some(Stream::File(
                    options.open(sys::device_path(target)).map_err(named)?,
                ))
            }
            FdOp::Write | FdOp::Clobber => Some(Stream::File(open_for_write(target, false)?)),
            FdOp::Append => Some(Stream::File(open_for_write(target, true)?)),
            FdOp::Here => {
                let pipe = ioctx::feed(target.clone().into_bytes()).map_err(text)?;
                Some(Stream::File(pipe))
            }
            FdOp::Dup => match target.trim_start_matches('&') {
                "-" => None,
                from => {
                    let bad = || format!("{from}: bad file descriptor");
                    let from: u32 = from.parse().map_err(|_| bad())?;
                    let now = match streams.get(&from) {
                        Some(Some(Stream::File(f))) => {
                            Some(Stream::File(f.try_clone().map_err(text)?))
                        }
                        Some(Some(Stream::At(slot))) => Some(Stream::At(*slot)),
                        Some(Some(Stream::Stdin)) => Some(Stream::Stdin),
                        Some(None) => None,
                        None => ioctx::stream(from).map_err(text)?,
                    };
                    Some(now.ok_or_else(bad)?)
                }
            },
        };
        if matches!(kind, RedirectKind::BothTrunc | RedirectKind::BothAppend) {
            if let Some(Stream::File(f)) = &stream {
                let copy = f.try_clone().map_err(text)?;
                streams.insert(2, Some(Stream::File(copy)));
            }
        }
        streams.insert(fd, stream);
    }
    let (mut out, mut err, mut stdin, mut extra) = (None, None, None, Vec::new());
    for (fd, stream) in streams {
        // A closed standard stream leads nowhere for the shell itself, and is
        // closed for programs.
        let closed = stream.is_none() && fd < 3;
        let stream = match stream {
            None if fd < 3 => Some(Stream::File(sys::null_file().map_err(text)?)),
            stream => stream,
        };
        if closed {
            extra.push((fd, Extra::Closed));
        }
        match (fd, stream) {
            (0, Some(Stream::File(f))) => stdin = Some(Source::File(f)),
            (0, Some(Stream::Stdin)) => stdin = Some(Source::Real),
            (1, Some(Stream::File(f))) => out = Some(Sink::File(f)),
            (1, Some(Stream::At(slot))) => out = Some(Sink::At(slot)),
            (2, Some(Stream::File(f))) => err = Some(ErrSink::File(f)),
            (2, Some(Stream::At(slot))) => err = Some(ErrSink::At(slot)),
            (0..=2, _) => return Err(format!("{fd}: cannot be used in this direction")),
            (_, Some(Stream::File(f))) => extra.push((fd, Extra::File(f))),
            (_, Some(Stream::At(slot))) => extra.push((fd, Extra::At(slot))),
            (_, Some(Stream::Stdin)) => extra.push((fd, Extra::Stdin)),
            (_, None) => extra.push((fd, Extra::Closed)),
        }
    }
    Ok(Scope::with_extra(out, err, stdin, extra))
}

struct Running {
    child: std::process::Child,
    /// Output that goes to in-memory buffers, collected by helper threads.
    captures: Vec<(usize, JoinHandle<Vec<u8>>)>,
}

/// What is special about how a program starts.
#[derive(Default)]
struct Start<'a> {
    /// Variables to leave out of its environment.
    unset: &'a [String],
    /// Give it an empty environment (`exec -c`).
    clean: bool,
    /// The name it is given in place of its own (`exec -a`).
    name: Option<&'a str>,
}

impl<'a> Start<'a> {
    fn without(unset: &'a [String]) -> Self {
        Start {
            unset,
            ..Start::default()
        }
    }
}

/// Start a program with the logical streams as its stdin, stdout and stderr.
fn spawn_external(
    args: &[String],
    assigns: &[(String, String)],
    start: &Start,
    place: sys::Place,
) -> io::Result<Running> {
    let (mut command, pipes) = external_command(args, assigns, start, place)?;
    ioctx::flush();
    let child = command.spawn()?;
    // Close the shell's copies of the child's pipe ends so readers see EOF.
    drop(command);
    let captures = pipes
        .into_iter()
        .map(|(index, mut reader, writer)| {
            drop(writer);
            let handle = thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = reader.read_to_end(&mut buf);
                buf
            });
            (index, handle)
        })
        .collect();
    Ok(Running { child, captures })
}

/// Pipes that collect output for in-memory buffers: buffer, read and write end.
type Captures = Vec<(usize, File, File)>;

/// A program with its standard streams set up, not yet started.
fn external_command(
    args: &[String],
    assigns: &[(String, String)],
    start: &Start,
    place: sys::Place,
) -> io::Result<(Process, Captures)> {
    let mut command = match start.clean {
        // Without `PATH` in its environment the program is not found by name.
        true => Process::new(Shell::find_executable(&args[0]).unwrap_or_else(|| (&args[0]).into())),
        false => Process::new(&args[0]),
    };
    command.args(&args[1..]);
    if let Some(name) = start.name {
        sys::set_arg0(&mut command, name);
    } else if start.clean {
        sys::set_arg0(&mut command, &args[0]);
    }
    if start.clean {
        command.env_clear();
    }
    for k in start.unset {
        command.env_remove(k);
    }
    for (k, v) in assigns.iter().filter(|_| !start.clean) {
        command.env(k, v);
    }
    if let Some(f) = ioctx::stdin_file()? {
        command.stdin(Stdio::from(f));
    } else if matches!(place, sys::Place::Background) && !sys::job_control() {
        // As in `sh`, a job does not compete for what is typed.
        command.stdin(Stdio::null());
    }

    // One pipe per buffer, shared when stdout and stderr go to the same one.
    let mut pipes: Captures = Vec::new();
    let mut buffer_writer = |index: usize| -> io::Result<File> {
        if let Some((_, _, w)) = pipes.iter().find(|(i, _, _)| *i == index) {
            return w.try_clone();
        }
        let (r, w) = sys::pipe_pair()?;
        let copy = w.try_clone()?;
        pipes.push((index, r, w));
        Ok(copy)
    };
    match ioctx::out_dest() {
        Dest::Stdout | Dest::Stdin => {}
        Dest::Stderr => {
            command.stdout(sys::stderr_stdio()?);
        }
        Dest::File(f) => {
            command.stdout(Stdio::from(f));
        }
        Dest::Buffer(i) => {
            command.stdout(Stdio::from(buffer_writer(i)?));
        }
    }
    match ioctx::err_dest() {
        Dest::Stdout => {
            command.stderr(sys::stdout_stdio()?);
        }
        Dest::Stderr | Dest::Stdin => {}
        Dest::File(f) => {
            command.stderr(Stdio::from(f));
        }
        Dest::Buffer(i) => {
            command.stderr(Stdio::from(buffer_writer(i)?));
        }
    }
    let mut extra = Vec::new();
    for (fd, to) in ioctx::extra_dests() {
        let file = match to {
            None => None,
            Some(Dest::Stdin) => Some(sys::standard_file(0)?),
            Some(Dest::Stdout) => Some(sys::standard_file(1)?),
            Some(Dest::Stderr) => Some(sys::standard_file(2)?),
            Some(Dest::File(f)) => Some(f),
            Some(Dest::Buffer(i)) => Some(buffer_writer(i)?),
        };
        extra.push((fd, file));
    }
    if !extra.is_empty() {
        sys::pass_descriptors(&mut command, extra)?;
    }

    sys::restore_sigint_in_child(&mut command);
    sys::place(&mut command, place);
    Ok((command, pipes))
}

/// Collect captured output, then wait for the child.
fn finish_running(mut run: Running) -> i32 {
    for (index, handle) in run.captures {
        if let Ok(bytes) = handle.join() {
            ioctx::write_buffer(index, &bytes);
        }
    }
    match sys::wait_for(&mut run.child) {
        Ok(st) => sys::exit_status_code(st),
        Err(_) => 1,
    }
}

/// Run a program and wait for it. At the prompt it is a job of its own, which
/// Ctrl+Z can stop.
fn exec_external(
    shell: &mut Shell,
    args: &[String],
    assigns: &[(String, String)],
    unset: &[String],
    raw: &str,
) -> i32 {
    if !jobs::controls(shell) {
        return run_here(args, assigns, &Start::without(unset));
    }
    let place = sys::Place::Foreground(None);
    match spawn_external(args, assigns, &Start::without(unset), place) {
        Ok(run) => {
            let command = if raw.is_empty() {
                args.join(" ")
            } else {
                raw.to_string()
            };
            match jobs::foreground(shell, vec![Member::new(run.child)], &command) {
                Ok(statuses) => after_program(statuses[0]),
                Err(stopped) => stopped,
            }
        }
        Err(e) => cannot_start(&args[0], &e),
    }
}

/// Run a program in the shell's own process group.
fn run_here(args: &[String], assigns: &[(String, String)], start: &Start) -> i32 {
    match spawn_external(args, assigns, start, sys::Place::Here) {
        Ok(run) => after_program(finish_running(run)),
        Err(e) => cannot_start(&args[0], &e),
    }
}

fn after_program(status: i32) -> i32 {
    // 128 + SIGPIPE
    if status == 141 {
        ioctx::child_hit_closed_pipe();
    }
    status
}

fn cannot_start(bin: &str, e: &io::Error) -> i32 {
    errln!("{} {bin}: {e}", paint("intentshell:", RED));
    126
}

fn exec_background(shell: &mut Shell, cmd: &SimpleCommand) -> i32 {
    let cmd = &*with_keywords(shell, cmd);
    let args = expand_words(shell, &cmd.words);
    if args.is_empty() {
        return 0;
    }
    let assigns = expand_assignments(shell, cmd);
    let redirs = expand_redirects(shell, &cmd.redirects);
    if expansion_failed(shell) {
        return 1;
    }
    trace_command(shell, &args, &assigns);
    if !maybe_auto_snapshot(shell, &args, &written_files(&redirs), &cmd.raw) {
        return 1;
    }
    let mut started = None;
    let status = with_redirects(&redirs, || {
        match spawn_external(&args, &assigns, &Start::default(), sys::Place::Background) {
            Ok(run) => {
                started = Some(run.child);
                0
            }
            Err(e) => {
                errln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
                126
            }
        }
    });
    if let Some(child) = started {
        register_job(shell, child, &cmd.raw);
    }
    status
}

/// Put a program that was started in the background into the job table.
fn register_job(shell: &mut Shell, child: std::process::Child, command: &str) {
    let pid = child.id();
    shell.last_background = Some(pid);
    let id = jobs::add(shell, vec![Member::new(child)], command, false);
    outln!("[{id}] {pid}  {command}");
}

/// Run `command` in the background by a new `ish` with the state of this one.
pub fn start_copy(shell: &mut Shell, command: &str) -> io::Result<std::process::Child> {
    let args = crate::copy::prepare(shell, command)?;
    spawn_external(&args, &[], &Start::default(), sys::Place::Background).map(|run| run.child)
}

/// `... &`. A single program is started as it is; a builtin, function,
/// pipeline, list or block runs in a copy of the shell.
fn run_in_background(shell: &mut Shell, stmt: &Statement) -> i32 {
    let mut raw = String::new();
    if let StmtKind::List(list) = &stmt.kind {
        if let ([Command::Simple(cmd)], true, false) = (
            list.first.commands.as_slice(),
            list.rest.is_empty(),
            list.first.negated,
        ) {
            let name = cmd.words.first().and_then(|w| w.as_literal());
            let shells_own = name
                .as_deref()
                .is_some_and(|n| shell.functions.contains_key(n) || shell.aliases.contains_key(n));
            let in_shell = shells_own || name.as_deref().map_or(true, |n| shell.has_builtin(n));
            if !in_shell {
                return exec_background(shell, cmd);
            }
        }
        let parts: Vec<String> = std::iter::once(&list.first)
            .chain(list.rest.iter().map(|(_, p)| p))
            .flat_map(|p| p.commands.iter().map(command_text))
            .collect();
        raw = parts.join(" … ");
    }
    // As it was written, if that is one line.
    if !stmt.source.is_empty() && !stmt.source.contains('\n') {
        raw = stmt.source.clone();
    }
    if raw.is_empty() {
        raw = "(block)".to_string();
    }
    let collected = matches!(ioctx::out_dest(), Dest::Buffer(_));
    // The text of a here-document is not part of the source.
    let complete = parse_script(&stmt.source).is_ok();
    if collected || (!sys::CAN_FORK && !complete) {
        return exec_kind(shell, &stmt.kind);
    }
    if !sys::CAN_FORK {
        return match start_copy(shell, &stmt.source) {
            Ok(child) => {
                register_job(shell, child, &raw);
                0
            }
            Err(e) => cannot_start(&raw, &e),
        };
    }
    match jobs::fork(shell, &raw, true, |shell| exec_kind(shell, &stmt.kind)) {
        Ok(_) => 0,
        Err(e) => cannot_start(&raw, &e),
    }
}

fn command_text(command: &Command) -> String {
    match command {
        Command::Simple(cmd) => cmd.raw.clone(),
        Command::Block { raw, .. } => raw.clone(),
    }
}

/// One stage of a pipeline, expanded and ready to run.
struct Stage<'a> {
    work: Work<'a>,
    redirs: Vec<Redir>,
    raw: &'a str,
}

enum Work<'a> {
    /// A separate process.
    External {
        args: Vec<String>,
        assigns: Vec<(String, String)>,
        unset: Vec<String>,
        /// Closed when the whole pipeline has finished.
        _tunnel: Option<Tunnel>,
    },
    /// A function, alias or builtin, run by the shell itself.
    Internal {
        args: Vec<String>,
        assigns: Vec<(String, String)>,
        /// The name was quoted, so it is no alias.
        quoted: bool,
    },
    Block(&'a StmtKind),
    Assignments(&'a SimpleCommand),
    NotFound(String),
    /// Could not be prepared; the message is already printed.
    Failed,
}

impl Stage<'_> {
    fn is_external(&self) -> bool {
        matches!(self.work, Work::External { .. })
    }

    /// Is this a builtin that needs nothing from the terminal and does not run
    /// other commands?
    fn ends_soon(&self, shell: &Shell) -> bool {
        const QUIET: &[&str] = &[
            "alias", "bind", "complete", "declare", "dirs", "disk", "echo", "export", "files",
            "hash", "help", "history", "info", "jobs", "printf", "procs", "pwd", "set", "snap",
            "sort-by", "trap", "tx", "type", "typeset", "where", "which",
        ];
        matches!(&self.work, Work::Internal { args, .. }
            if QUIET.contains(&args[0].as_str())
                && alias_text(shell, &args[0]).is_none()
                && !shell.functions.contains_key(&args[0]))
    }

    /// Does this stage read a table from the stage before it?
    fn is_table_filter(&self, shell: &Shell) -> bool {
        matches!(&self.work, Work::Internal { args, .. }
            if matches!(args[0].as_str(), "where" | "sort-by")
                && alias_text(shell, &args[0]).is_none()
                && !shell.functions.contains_key(&args[0]))
            && !self.redirs.iter().any(|(k, _)| k.feeds_stdin())
    }
}

fn prepare_stage<'a>(shell: &mut Shell, cmd: &'a Command, first: bool) -> Stage<'a> {
    shell.expand_failed = false;
    let mut stage = expand_stage(shell, cmd, first);
    if expansion_failed(shell) {
        stage.work = Work::Failed;
    }
    stage
}

fn expand_stage<'a>(shell: &mut Shell, cmd: &'a Command, first: bool) -> Stage<'a> {
    let cmd = match cmd {
        Command::Simple(cmd) => cmd,
        Command::Block {
            kind,
            redirects,
            raw,
            ..
        } => {
            return Stage {
                work: Work::Block(kind),
                redirs: expand_redirects(shell, redirects),
                raw,
            }
        }
    };
    let mut args = expand_words(shell, &cmd.words);
    if args.is_empty() {
        return Stage {
            work: Work::Assignments(cmd),
            redirs: Vec::new(),
            raw: &cmd.raw,
        };
    }
    let assigns = expand_assignments(shell, cmd);
    let redirs = expand_redirects(shell, &cmd.redirects);
    let quoted = name_is_quoted(cmd);
    let mut settled = quoted;
    // A program behind an alias runs beside the others, like any program.
    if !quoted && alias_text(shell, &args[0]).is_some() {
        if let Some((words, _)) = expand_aliases(shell, &args) {
            let name = &words[0];
            if !shell.functions.contains_key(name)
                && !shell.has_builtin(name)
                && !matches!(name.as_str(), "command" | "builtin" | "exec")
            {
                args = words;
                settled = true;
            }
        }
    }
    let bin = &args[0];
    let internal = (!settled && alias_text(shell, bin).is_some())
        || shell.functions.contains_key(bin)
        || is_builtin_call(shell, &args)
        || (!first && shell.has_builtin(bin) && !(bin == "env" && runs_program(&args[1..])));
    let work = if internal {
        Work::Internal {
            args,
            assigns,
            quoted,
        }
    } else if let Some(rewritten) = native_rewrite(shell, &args, &assigns) {
        match rewritten {
            Ok(r) => Work::External {
                args: r.args,
                assigns: r.assigns,
                unset: r.unset,
                _tunnel: r.tunnel,
            },
            Err(e) => {
                errln!("{} {e}", paint("intentshell:", RED));
                Work::Failed
            }
        }
    } else if Shell::find_executable(bin).is_some() {
        Work::External {
            args,
            assigns,
            unset: Vec::new(),
            _tunnel: None,
        }
    } else {
        Work::NotFound(args[0].clone())
    };
    Stage {
        work,
        redirs,
        raw: &cmd.raw,
    }
}

/// Programs run side by side. Stages that the shell runs itself go one after
/// another, once every program has started: between two of them the output is
/// buffered, and towards a program it streams.
fn exec_multi_pipeline(shell: &mut Shell, cmds: &[Command]) -> i32 {
    let stages: Vec<Stage> = cmds
        .iter()
        .enumerate()
        .map(|(i, c)| prepare_stage(shell, c, i == 0))
        .collect();
    let total = stages.len();
    let mut stdins: Vec<Option<Source>> = (0..total).map(|_| None).collect();
    let mut stdouts: Vec<Option<File>> = (0..total).map(|_| None).collect();
    let mut statuses = vec![0; total];
    // `history | less`: builtins that come first and end soon are run before
    // the programs start, which then are a job like any other.
    let lead = match stages.iter().position(Stage::is_external) {
        Some(n)
            if jobs::controls(shell)
                && stages[n..].iter().all(Stage::is_external)
                && stages[..n].iter().all(|s| s.ends_soon(shell)) =>
        {
            n
        }
        _ => 0,
    };
    for i in 0..lead {
        let to_filter = stages[i + 1].is_table_filter(shell);
        let scope = Scope::push(
            Some(Sink::Stage(Handover::new(to_filter))),
            None,
            stdins[i].take(),
        );
        statuses[i] = contained(shell, |sh| run_internal_stage(sh, &stages[i]));
        stdins[i + 1] = scope.finish_stage().into_source().ok();
    }
    let mut internal_before = false;
    for i in lead..total - 1 {
        internal_before |= !stages[i].is_external();
        if !stages[i].is_external() && !stages[i + 1].is_external() {
            continue;
        }
        let pipe = sys::pipe_pair().and_then(|(r, w)| {
            // The reader may not start before an earlier internal stage has
            // finished, so keep the program in between from blocking on it.
            let stall = internal_before && stages[i].is_external() && !stages[i + 1].is_external();
            Ok((if stall { spool(r)? } else { r }, w))
        });
        match pipe {
            Ok((r, w)) => {
                stdins[i + 1] = Some(Source::File(r));
                stdouts[i] = Some(w);
            }
            Err(e) => {
                errln!("{} {e}", paint("intentshell:", RED));
                return 1;
            }
        }
    }

    // Programs only: they make one job, led by the first.
    let control = jobs::controls(shell) && stages[lead..].iter().all(Stage::is_external);
    let mut leader = None;
    let mut running: Vec<(usize, Running)> = Vec::new();
    for (i, stage) in stages.iter().enumerate() {
        let Work::External {
            args,
            assigns,
            unset,
            ..
        } = &stage.work
        else {
            continue;
        };
        trace_command(shell, args, assigns);
        if !maybe_auto_snapshot(shell, args, &written_files(&stage.redirs), stage.raw) {
            // Closing its ends of the pipes lets the neighbours finish.
            stdins[i] = None;
            stdouts[i] = None;
            statuses[i] = 1;
            continue;
        }
        let scope = Scope::push(stdouts[i].take().map(Sink::Pipe), None, stdins[i].take());
        let mut started = None;
        statuses[i] = with_redirects(&stage.redirs, || {
            let place = if control {
                sys::Place::Foreground(leader)
            } else {
                sys::Place::Here
            };
            match spawn_external(args, assigns, &Start::without(unset), place) {
                Ok(run) => {
                    leader.get_or_insert(run.child.id());
                    started = Some(run);
                    0
                }
                Err(e) => {
                    errln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
                    126
                }
            }
        });
        drop(scope);
        running.extend(started.map(|r| (i, r)));
    }

    // Output of the previous internal stage.
    let mut handed: Option<Source> = None;
    for (i, stage) in stages.iter().enumerate().skip(lead) {
        if stage.is_external() {
            continue;
        }
        let stdin = stdins[i].take().or(handed.take());
        if i + 1 == total {
            let scope = Scope::push(None, None, stdin);
            statuses[i] = run_internal_stage(shell, stage);
            drop(scope);
            continue;
        }
        let next_internal = !stages[i + 1].is_external();
        let out = match stdouts[i].take() {
            Some(w) => Sink::Pipe(w),
            None => Sink::Stage(Handover::new(stages[i + 1].is_table_filter(shell))),
        };
        let scope = Scope::push(Some(out), None, stdin);
        statuses[i] = contained(shell, |sh| run_internal_stage(sh, stage));
        let output = scope.finish_stage();
        if next_internal {
            handed = match output.into_source() {
                Ok(src) => Some(src),
                Err(e) => {
                    errln!("{} {e}", paint("intentshell:", RED));
                    None
                }
            };
        }
    }

    if control && !running.is_empty() {
        let (stages_run, members): (Vec<usize>, Vec<Member>) = running
            .into_iter()
            .map(|(i, run)| (i, Member::new(run.child)))
            .unzip();
        let command: Vec<&str> = stages.iter().map(|s| s.raw).collect();
        match jobs::foreground(shell, members, &command.join(" | ")) {
            Ok(ended) => {
                for (i, status) in stages_run.into_iter().zip(ended) {
                    statuses[i] = status;
                }
            }
            Err(stopped) => return stopped,
        }
    } else {
        for (i, run) in running {
            statuses[i] = finish_running(run);
        }
    }
    if shell.pipefail {
        return statuses
            .iter()
            .rev()
            .copied()
            .find(|s| *s != 0)
            .unwrap_or(0);
    }
    statuses[total - 1]
}

fn run_internal_stage(shell: &mut Shell, stage: &Stage) -> i32 {
    match &stage.work {
        Work::Internal {
            args,
            assigns,
            quoted,
        } => {
            let mark = shell.active_aliases.len();
            if *quoted {
                shell.active_aliases.push(args[0].clone());
            }
            let status = run_command(shell, args, assigns, &stage.redirs, stage.raw);
            shell.active_aliases.truncate(mark);
            status
        }
        Work::Block(kind) => exec_redirected_block(shell, kind, &stage.redirs, stage.raw),
        Work::Assignments(cmd) => exec_simple(shell, cmd),
        Work::NotFound(bin) => {
            if !maybe_auto_snapshot(shell, &[], &written_files(&stage.redirs), stage.raw) {
                return 1;
            }
            with_redirects(&stage.redirs, || command_not_found(bin))
        }
        Work::External { .. } | Work::Failed => 1,
    }
}

/// Read `from` as fast as it delivers, keeping what the reader of the
/// returned pipe has not asked for yet in memory.
fn spool(mut from: File) -> io::Result<File> {
    let (r, mut w) = sys::pipe_pair()?;
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
    thread::spawn(move || {
        for chunk in rx {
            if w.write_all(&chunk).is_err() {
                break;
            }
        }
    });
    Ok(r)
}

/// Save what the command is about to change. `false` means do not run it:
/// there is no way back and the user did not accept that.
#[must_use]
fn maybe_auto_snapshot(
    shell: &Shell,
    args: &[String],
    redir_targets: &[String],
    raw_cmd: &str,
) -> bool {
    if !shell.config.auto_snapshot {
        return true;
    }
    let cwd = shell.cwd();
    let paths = extract_mutated_paths(args, redir_targets, &cwd);
    if paths.is_empty() {
        return true;
    }
    let label = if raw_cmd.is_empty() {
        args.join(" ")
    } else {
        raw_cmd.to_string()
    };
    match shell.snapshots.capture_paths(
        &paths,
        TxKind::Auto,
        &label,
        &label,
        &cwd,
        shell.config.auto_snapshot_max_bytes,
    ) {
        Ok(Some(tx)) => {
            let new = tx.entries.iter().filter(|e| !e.existed);
            let new: Vec<_> = new.map(|e| e.path.clone().into()).collect();
            if !new.is_empty() {
                shell.made.borrow_mut().push((tx.id.clone(), new));
            }
            if shell.config.interactive {
                errln!(
                    "{}",
                    paint(
                        &format!(
                            "  ↺ saved {} ({} path(s)) — run `undo` to revert",
                            tx.id,
                            tx.entries.len()
                        ),
                        DIM
                    )
                );
            }
        }
        Ok(None) => {}
        Err(msg) if msg.starts_with(OVER_LIMIT) && at_the_prompt(shell) => {
            errln!("{} {msg}", paint("!", YELLOW));
            eprint!("Run it anyway, with no way to undo? [y/N] ");
            let _ = io::stderr().flush();
            let mut answer = String::new();
            let read = io::stdin().read_line(&mut answer);
            if read.is_err() || !matches!(answer.trim(), "y" | "Y" | "yes") {
                errln!("intentshell: not run");
                return false;
            }
        }
        Err(msg) => {
            errln!("{} auto-snap skipped: {msg}", paint("!", YELLOW));
        }
    }
    true
}

/// Is someone there to answer? Scripts and startup files are not asked.
fn at_the_prompt(shell: &Shell) -> bool {
    shell.config.interactive && io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// Quote an argument unless it reads back as the same word without quotes.
fn quote_if_needed(s: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "_-+./:,=@%".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
