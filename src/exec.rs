use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::io::{FromRawFd, IntoRawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

use crate::ansi::{paint, DIM, MAGENTA, RED, YELLOW};
use crate::ast::{List, ListOp, Pipeline, Redirect, RedirectKind, SimpleCommand, Statement, StmtKind};
use crate::builtins::{is_builtin, run_builtin};
use crate::expand::{expand_word_single, expand_words};
use crate::intent::{handle_intent_interactive, looks_like_natural_language};
use crate::parser::parse_script;
use crate::shell::{Job, LoopSignal, Shell};
use crate::snapshot::{extract_mutated_paths, TxKind};

pub fn eval_script(shell: &mut Shell, input: &str) -> i32 {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return shell.last_status;
    }

    let script = match parse_script(input) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{} {e}", paint("intentshell:", RED));
            shell.last_status = 2;
            return 2;
        }
    };

    let mut status = shell.last_status;
    for stmt in &script.statements {
        status = exec_statement(shell, stmt);
        shell.last_status = status;
        // A stray `break`/`continue` outside any loop is ignored.
        shell.loop_signal = None;
        if shell.should_exit.is_some() || shell.return_signal.is_some() {
            break;
        }
    }
    status
}

pub fn capture_command_output(shell: &mut Shell, input: &str) -> String {
    // Capture stdout via an OS pipe for pure in-process IntentShell execution or fallback to sub-process
    unsafe {
        let mut fds = [0 as libc::c_int; 2];
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return String::new();
        }
        let read_fd = fds[0];
        let write_fd = fds[1];
        let saved_stdout = libc::dup(libc::STDOUT_FILENO);
        if saved_stdout < 0 {
            libc::close(read_fd);
            libc::close(write_fd);
            return String::new();
        }
        libc::dup2(write_fd, libc::STDOUT_FILENO);
        libc::close(write_fd);

        let prev_interactive = shell.config.interactive;
        shell.config.interactive = false;
        let _ = eval_script(shell, input);
        shell.config.interactive = prev_interactive;

        let _ = std::io::stdout().flush();
        libc::dup2(saved_stdout, libc::STDOUT_FILENO);
        libc::close(saved_stdout);

        let mut reader = File::from_raw_fd(read_fd);
        let mut out = String::new();
        let _ = reader.read_to_string(&mut out);
        out
    }
}

pub fn exec_statement(shell: &mut Shell, stmt: &Statement) -> i32 {
    if stmt.background {
        if let StmtKind::List(list) = &stmt.kind {
            if list.first.commands.len() == 1 && list.rest.is_empty() {
                return exec_background(shell, &list.first.commands[0]);
            }
        }
    }

    match &stmt.kind {
        StmtKind::Intent(query) => handle_intent_interactive(shell, query),
        StmtKind::List(list) => exec_list(shell, list),
        StmtKind::If {
            condition,
            then_body,
            elif_branches,
            else_body,
        } => {
            if exec_list(shell, condition) == 0 {
                return exec_block(shell, then_body);
            }
            for (cond, body) in elif_branches {
                if exec_list(shell, cond) == 0 {
                    return exec_block(shell, body);
                }
            }
            if let Some(body) = else_body {
                return exec_block(shell, body);
            }
            0
        }
        StmtKind::For { var, items, body } => {
            let expanded = expand_words(shell, items);
            let mut status = 0;
            for item in expanded {
                shell.set_var(var, &item);
                status = exec_block(shell, body);
                if shell.should_exit.is_some() || shell.return_signal.is_some() {
                    break;
                }
                if loop_should_break(shell) {
                    break;
                }
            }
            status
        }
        StmtKind::While { condition, body } => {
            let mut status = 0;
            let mut guard = 0usize;
            while exec_list(shell, condition) == 0 {
                status = exec_block(shell, body);
                if shell.should_exit.is_some() || shell.return_signal.is_some() {
                    break;
                }
                if loop_should_break(shell) {
                    break;
                }
                guard += 1;
                if guard > 1_000_000 {
                    eprintln!("intentshell: while loop iteration guard reached");
                    break;
                }
            }
            status
        }
        StmtKind::FnDef { name, params, body } => {
            shell.functions.insert(
                name.clone(),
                crate::shell::FunctionDef {
                    params: params.clone(),
                    body: body.clone(),
                },
            );
            0
        }
        StmtKind::Return(val) => {
            let code = val
                .as_ref()
                .and_then(|w| expand_word_single(shell, w).parse::<i32>().ok())
                .unwrap_or(shell.last_status);
            shell.return_signal = Some(code);
            code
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

/// Consumes a pending `break`/`continue`; returns true if the loop must stop.
fn loop_should_break(shell: &mut Shell) -> bool {
    matches!(shell.loop_signal.take(), Some(LoopSignal::Break))
}

fn exec_block(shell: &mut Shell, stmts: &[Statement]) -> i32 {
    let mut status = shell.last_status;
    for s in stmts {
        status = exec_statement(shell, s);
        shell.last_status = status;
        if shell.should_exit.is_some() || shell.return_signal.is_some() || shell.loop_signal.is_some() {
            break;
        }
    }
    status
}

fn exec_list(shell: &mut Shell, list: &List) -> i32 {
    let mut status = exec_pipeline(shell, &list.first);
    shell.last_status = status;
    for (op, pipe) in &list.rest {
        match op {
            ListOp::And => {
                if status == 0 {
                    status = exec_pipeline(shell, pipe);
                    shell.last_status = status;
                }
            }
            ListOp::Or => {
                if status != 0 {
                    status = exec_pipeline(shell, pipe);
                    shell.last_status = status;
                }
            }
        }
    }
    status
}

fn exec_pipeline(shell: &mut Shell, pipe: &Pipeline) -> i32 {
    let status = if pipe.commands.len() == 1 {
        exec_simple(shell, &pipe.commands[0])
    } else {
        exec_multi_pipeline(shell, &pipe.commands)
    };
    if pipe.negated {
        if status == 0 { 1 } else { 0 }
    } else {
        status
    }
}

fn exec_simple(shell: &mut Shell, cmd: &SimpleCommand) -> i32 {
    let args = expand_words(shell, &cmd.words);
    let assigns: Vec<(String, String)> = cmd
        .assignments
        .iter()
        .map(|(k, v)| (k.clone(), expand_word_single(shell, v)))
        .collect();

    // Pure variable assignment: x=hello
    if args.is_empty() {
        for (k, v) in assigns {
            shell.set_var(&k, &v);
        }
        return 0;
    }

    // Check alias expansion (single level, avoid infinite recursion)
    if let Some(alias_val) = shell.aliases.get(&args[0]).cloned() {
        if alias_val.split_whitespace().next() != Some(args[0].as_str()) {
            let mut expanded = alias_val;
            if args.len() > 1 {
                expanded.push(' ');
                expanded.push_str(
                    &args[1..]
                        .iter()
                        .map(|a| quote_if_needed(a))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            return eval_script(shell, &expanded);
        }
    }

    let bin = &args[0];

    // Shell function call
    if let Some(fdef) = shell.functions.get(bin).cloned() {
        let saved_pos = shell.positional_args.clone();
        let saved_vars = shell.vars.clone();
        shell.positional_args = args[1..].to_vec();
        for (idx, param) in fdef.params.iter().enumerate() {
            let val = args.get(idx + 1).cloned().unwrap_or_default();
            shell.vars.insert(param.clone(), val);
        }
        for (k, v) in &assigns {
            shell.vars.insert(k.clone(), v.clone());
        }
        let mut status = exec_block(shell, &fdef.body);
        shell.loop_signal = None;
        if let Some(ret) = shell.return_signal.take() {
            status = ret;
        }
        shell.positional_args = saved_pos;
        shell.vars = saved_vars;
        return status;
    }

    // Check auto-snapshot before mutating commands or output redirections
    let redir_targets: Vec<String> = cmd
        .redirects
        .iter()
        .filter(|r| {
            matches!(
                r.kind,
                RedirectKind::StdoutTrunc
                    | RedirectKind::StdoutAppend
                    | RedirectKind::BothTrunc
                    | RedirectKind::BothAppend
            )
        })
        .map(|r| expand_word_single(shell, &r.target))
        .collect();

    maybe_auto_snapshot(shell, &args, &redir_targets, &cmd.raw);

    // Builtins
    if is_builtin(bin) {
        return run_builtin_with_redirects(shell, bin, &args[1..], &cmd.redirects);
    }

    // External command?
    if Shell::find_executable(bin).is_some() {
        return exec_external(shell, &args, &assigns, &cmd.redirects);
    }

    // Auto-intent fallback: if it looks like natural language and no binary matches
    if shell.config.auto_intent && cmd.redirects.is_empty() && assigns.is_empty() {
        let raw_line = if !cmd.raw.is_empty() {
            cmd.raw.clone()
        } else {
            args.join(" ")
        };
        if looks_like_natural_language(&raw_line) {
            if shell.config.interactive {
                println!(
                    "{}",
                    paint(
                        &format!("✦ '{}' isn't a command — planning as natural language intent…", bin),
                        MAGENTA
                    )
                );
            }
            return handle_intent_interactive(shell, &raw_line);
        }
    }

    eprintln!(
        "{} command not found: {}  {}",
        paint("intentshell:", RED),
        bin,
        paint("(tip: prefix with '?' for intent mode)", DIM)
    );
    127
}

fn exec_external(
    shell: &mut Shell,
    args: &[String],
    assigns: &[(String, String)],
    redirects: &[Redirect],
) -> i32 {
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]);
    for (k, v) in assigns {
        command.env(k, v);
    }

    if let Err(e) = apply_redirects_to_command(shell, &mut command, redirects) {
        eprintln!("{} {e}", paint("intentshell:", RED));
        return 1;
    }

    restore_sigint_in_child(&mut command);

    match command.status() {
        Ok(status) => exit_status_code(status),
        Err(e) => {
            eprintln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
            126
        }
    }
}

fn exec_background(shell: &mut Shell, cmd: &SimpleCommand) -> i32 {
    let args = expand_words(shell, &cmd.words);
    if args.is_empty() {
        return 0;
    }
    let assigns: Vec<(String, String)> = cmd
        .assignments
        .iter()
        .map(|(k, v)| (k.clone(), expand_word_single(shell, v)))
        .collect();
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]);
    for (k, v) in assigns {
        command.env(k, v);
    }
    if let Err(e) = apply_redirects_to_command(shell, &mut command, &cmd.redirects) {
        eprintln!("{} {e}", paint("intentshell:", RED));
        return 1;
    }
    match command.spawn() {
        Ok(child) => {
            let pid = child.id();
            let id = shell.next_job_id;
            shell.next_job_id += 1;
            println!("[{id}] {pid}  {}", cmd.raw);
            shell.jobs.push(Job {
                id,
                pid,
                command: cmd.raw.clone(),
                running: true,
            });
            0
        }
        Err(e) => {
            eprintln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
            126
        }
    }
}

fn exec_multi_pipeline(shell: &mut Shell, cmds: &[SimpleCommand]) -> i32 {
    let mut prev_stdout: Option<std::process::ChildStdout> = None;
    let mut children: Vec<std::process::Child> = Vec::new();
    let total = cmds.len();
    let mut last_builtin_status: Option<i32> = None;

    for (idx, cmd) in cmds.iter().enumerate() {
        let is_last = idx + 1 == total;
        let args = expand_words(shell, &cmd.words);
        if args.is_empty() {
            continue;
        }
        let assigns: Vec<(String, String)> = cmd
            .assignments
            .iter()
            .map(|(k, v)| (k.clone(), expand_word_single(shell, v)))
            .collect();

        // Check if this stage is a builtin -> run into a pipe
        if is_builtin(&args[0]) {
            let mut pipe_fds = [0 as libc::c_int; 2];
            let created_pipe = if !is_last {
                unsafe { libc::pipe(pipe_fds.as_mut_ptr()) == 0 }
            } else {
                false
            };

            let status = unsafe {
                let saved_in = prev_stdout.take().map(|out| {
                    let s = libc::dup(libc::STDIN_FILENO);
                    let fd = out.into_raw_fd();
                    libc::dup2(fd, libc::STDIN_FILENO);
                    libc::close(fd);
                    s
                });
                let saved_out = if created_pipe {
                    let s = libc::dup(libc::STDOUT_FILENO);
                    libc::dup2(pipe_fds[1], libc::STDOUT_FILENO);
                    libc::close(pipe_fds[1]);
                    Some(s)
                } else {
                    None
                };

                let code = run_builtin_with_redirects(shell, &args[0], &args[1..], &cmd.redirects);
                let _ = std::io::stdout().flush();

                if let Some(s) = saved_out {
                    libc::dup2(s, libc::STDOUT_FILENO);
                    libc::close(s);
                }
                if let Some(s) = saved_in {
                    libc::dup2(s, libc::STDIN_FILENO);
                    libc::close(s);
                }
                code
            };

            if created_pipe {
                unsafe {
                    let file = File::from_raw_fd(pipe_fds[0]);
                    let child_stdout: std::process::ChildStdout =
                        std::process::ChildStdout::from(std::os::unix::io::OwnedFd::from(file));
                    prev_stdout = Some(child_stdout);
                }
            }
            if is_last {
                last_builtin_status = Some(status);
            }
            continue;
        }

        let mut command = Command::new(&args[0]);
        command.args(&args[1..]);
        for (k, v) in assigns {
            command.env(k, v);
        }

        if let Some(prev) = prev_stdout.take() {
            command.stdin(Stdio::from(prev));
        }
        if !is_last {
            command.stdout(Stdio::piped());
        }
        if let Err(e) = apply_redirects_to_command(shell, &mut command, &cmd.redirects) {
            eprintln!("{} {e}", paint("intentshell:", RED));
            return 1;
        }

        restore_sigint_in_child(&mut command);

        match command.spawn() {
            Ok(mut child) => {
                if !is_last {
                    prev_stdout = child.stdout.take();
                }
                children.push(child);
                if is_last {
                    last_builtin_status = None;
                }
            }
            Err(e) => {
                eprintln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
                return 127;
            }
        }
    }

    let mut status = 0;
    for mut child in children {
        if let Ok(st) = child.wait() {
            status = exit_status_code(st);
        }
    }
    last_builtin_status.unwrap_or(status)
}

fn run_builtin_with_redirects(
    shell: &mut Shell,
    bin: &str,
    args: &[String],
    redirects: &[Redirect],
) -> i32 {
    if redirects.is_empty() {
        return run_builtin(shell, bin, args);
    }

    let mut saved: Vec<(libc::c_int, libc::c_int)> = Vec::new();
    for r in redirects {
        let target = expand_word_single(shell, &r.target);
        unsafe {
            match r.kind {
                RedirectKind::StdoutTrunc | RedirectKind::StdoutAppend => {
                    let f = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(r.kind == RedirectKind::StdoutTrunc)
                        .append(r.kind == RedirectKind::StdoutAppend)
                        .open(&target);
                    match f {
                        Ok(file) => {
                            saved.push((libc::STDOUT_FILENO, libc::dup(libc::STDOUT_FILENO)));
                            let fd = file.into_raw_fd();
                            libc::dup2(fd, libc::STDOUT_FILENO);
                            libc::close(fd);
                        }
                        Err(e) => {
                            eprintln!("intentshell: {target}: {e}");
                            restore_fds(saved);
                            return 1;
                        }
                    }
                }
                RedirectKind::StderrTrunc | RedirectKind::StderrAppend => {
                    let f = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(r.kind == RedirectKind::StderrTrunc)
                        .append(r.kind == RedirectKind::StderrAppend)
                        .open(&target);
                    match f {
                        Ok(file) => {
                            saved.push((libc::STDERR_FILENO, libc::dup(libc::STDERR_FILENO)));
                            let fd = file.into_raw_fd();
                            libc::dup2(fd, libc::STDERR_FILENO);
                            libc::close(fd);
                        }
                        Err(e) => {
                            eprintln!("intentshell: {target}: {e}");
                            restore_fds(saved);
                            return 1;
                        }
                    }
                }
                RedirectKind::BothTrunc | RedirectKind::BothAppend => {
                    let f = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(r.kind == RedirectKind::BothTrunc)
                        .append(r.kind == RedirectKind::BothAppend)
                        .open(&target);
                    match f {
                        Ok(file) => {
                            saved.push((libc::STDOUT_FILENO, libc::dup(libc::STDOUT_FILENO)));
                            saved.push((libc::STDERR_FILENO, libc::dup(libc::STDERR_FILENO)));
                            let fd = file.into_raw_fd();
                            libc::dup2(fd, libc::STDOUT_FILENO);
                            libc::dup2(fd, libc::STDERR_FILENO);
                            libc::close(fd);
                        }
                        Err(e) => {
                            eprintln!("intentshell: {target}: {e}");
                            restore_fds(saved);
                            return 1;
                        }
                    }
                }
                RedirectKind::StderrToOut => {
                    saved.push((libc::STDERR_FILENO, libc::dup(libc::STDERR_FILENO)));
                    libc::dup2(libc::STDOUT_FILENO, libc::STDERR_FILENO);
                }
                RedirectKind::Stdin => match File::open(&target) {
                    Ok(file) => {
                        saved.push((libc::STDIN_FILENO, libc::dup(libc::STDIN_FILENO)));
                        let fd = file.into_raw_fd();
                        libc::dup2(fd, libc::STDIN_FILENO);
                        libc::close(fd);
                    }
                    Err(e) => {
                        eprintln!("intentshell: {target}: {e}");
                        restore_fds(saved);
                        return 1;
                    }
                },
            }
        }
    }

    let code = run_builtin(shell, bin, args);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    unsafe {
        restore_fds(saved);
    }
    code
}

unsafe fn restore_fds(saved: Vec<(libc::c_int, libc::c_int)>) {
    for (orig, dup_fd) in saved.into_iter().rev() {
        libc::dup2(dup_fd, orig);
        libc::close(dup_fd);
    }
}

fn apply_redirects_to_command(
    shell: &mut Shell,
    command: &mut Command,
    redirects: &[Redirect],
) -> Result<(), String> {
    for r in redirects {
        let target = expand_word_single(shell, &r.target);
        match r.kind {
            RedirectKind::StdoutTrunc => {
                let f = File::create(&target).map_err(|e| format!("{target}: {e}"))?;
                command.stdout(Stdio::from(f));
            }
            RedirectKind::StdoutAppend => {
                let f = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&target)
                    .map_err(|e| format!("{target}: {e}"))?;
                command.stdout(Stdio::from(f));
            }
            RedirectKind::Stdin => {
                let f = File::open(&target).map_err(|e| format!("{target}: {e}"))?;
                command.stdin(Stdio::from(f));
            }
            RedirectKind::StderrTrunc => {
                let f = File::create(&target).map_err(|e| format!("{target}: {e}"))?;
                command.stderr(Stdio::from(f));
            }
            RedirectKind::StderrAppend => {
                let f = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&target)
                    .map_err(|e| format!("{target}: {e}"))?;
                command.stderr(Stdio::from(f));
            }
            RedirectKind::BothTrunc | RedirectKind::BothAppend => {
                let f = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(r.kind == RedirectKind::BothTrunc)
                    .append(r.kind == RedirectKind::BothAppend)
                    .open(&target)
                    .map_err(|e| format!("{target}: {e}"))?;
                let f2 = f.try_clone().map_err(|e| e.to_string())?;
                command.stdout(Stdio::from(f));
                command.stderr(Stdio::from(f2));
            }
            RedirectKind::StderrToOut => {
                // Handled via dup2 if stdout was already redirected to a file, else inherit
                unsafe {
                    let dup_out = libc::dup(libc::STDOUT_FILENO);
                    if dup_out >= 0 {
                        command.stderr(Stdio::from_raw_fd(dup_out));
                    }
                }
            }
        }
    }
    Ok(())
}

fn maybe_auto_snapshot(
    shell: &Shell,
    args: &[String],
    redir_targets: &[String],
    raw_cmd: &str,
) {
    if !shell.config.auto_snapshot {
        return;
    }
    let cwd = shell.cwd();
    let paths = extract_mutated_paths(args, redir_targets, &cwd);
    if paths.is_empty() {
        return;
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
            if shell.config.interactive {
                eprintln!(
                    "{}",
                    paint(
                        &format!("  ↺ saved {} ({} path(s)) — run `undo` to revert", tx.id, tx.entries.len()),
                        DIM
                    )
                );
            }
        }
        Ok(None) => {}
        Err(msg) => {
            eprintln!("{} auto-snap skipped: {msg}", paint("!", YELLOW));
        }
    }
}

fn restore_sigint_in_child(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
}

fn exit_status_code(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        code
    } else if let Some(sig) = status.signal() {
        128 + sig
    } else {
        1
    }
}

fn quote_if_needed(s: &str) -> String {
    if s.contains(' ') || s.contains('\t') || s.contains('\'') || s.contains('"') {
        format!("'{}'", s.replace('\'', "'\\''"))
    } else {
        s.to_string()
    }
}
