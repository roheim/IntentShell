use std::fs::{File, OpenOptions};
use std::io::{self, Cursor, Read};
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};

use crate::ansi::{paint, DIM, MAGENTA, RED, YELLOW};
use crate::ast::{
    List, ListOp, Pipeline, Redirect, RedirectKind, SimpleCommand, Statement, StmtKind,
};
use crate::builtins::{is_builtin, run_builtin};
use crate::expand::{expand_word_single, expand_words};
use crate::intent::{handle_intent_interactive, looks_like_natural_language};
use crate::ioctx::{self, ErrKind, ErrSink, OutKind, Scope, Sink, Source};
use crate::parser::parse_script;
use crate::shell::{Job, LoopSignal, Shell};
use crate::snapshot::{extract_mutated_paths, TxKind};
use crate::sys;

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
    // Run in-process with stdout routed into a buffer; external commands get a
    // pipe whose output is copied into the same buffer.
    let scope = Scope::push(Some(Sink::Buffer(Vec::new())), None, None);
    let prev_interactive = shell.config.interactive;
    shell.config.interactive = false;
    let _ = eval_script(shell, input);
    shell.config.interactive = prev_interactive;
    String::from_utf8_lossy(&scope.finish()).into_owned()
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
                    errln!("intentshell: while loop iteration guard reached");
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
        if shell.should_exit.is_some()
            || shell.return_signal.is_some()
            || shell.loop_signal.is_some()
        {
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
        if status == 0 {
            1
        } else {
            0
        }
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

    // Command provided by a native (binary) module
    if let Some(status) = native_dispatch(shell, &args, &assigns, &cmd.redirects) {
        return status;
    }

    // External command?
    if Shell::find_executable(bin).is_some() {
        return exec_external(shell, &args, &assigns, &[], &cmd.redirects);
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

    errln!(
        "{} command not found: {}  {}",
        paint("intentshell:", RED),
        bin,
        paint("(tip: prefix with '?' for intent mode)", DIM)
    );
    127
}

/// A command provided by a native module runs as `BIN COMMAND ARGS...` with
/// `INTENTSHELL_HOME` and `ISH_MODULE_DIR` set. Functions and builtins win.
struct Rewritten {
    args: Vec<String>,
    assigns: Vec<(String, String)>,
    /// Variables the module must not inherit.
    unset: Vec<String>,
}

fn native_rewrite(
    shell: &Shell,
    args: &[String],
    assigns: &[(String, String)],
) -> Option<Result<Rewritten, String>> {
    if shell.functions.contains_key(&args[0]) || is_builtin(&args[0]) {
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
    let env = spec.env_for(conn)?;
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
    redirects: &[Redirect],
) -> Option<i32> {
    let Rewritten {
        args: nargs,
        assigns: mut nassigns,
        unset,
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
    let status = exec_external(shell, &nargs, &nassigns, &unset, redirects);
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
                crate::exec::eval_script(shell, script);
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

/// The redirections of one command, opened in order.
struct Resolved {
    out: Option<File>,
    err: ResolvedErr,
    stdin: Option<File>,
}

enum ResolvedErr {
    Inherit,
    File(File),
    /// `2>&1` with stdout not redirected to a file by this command.
    ToStdout,
}

fn open_for_write(target: &str, append: bool) -> Result<File, String> {
    if append {
        OpenOptions::new().create(true).append(true).open(target)
    } else {
        File::create(target)
    }
    .map_err(|e| format!("{target}: {e}"))
}

fn resolve_redirects(shell: &mut Shell, redirects: &[Redirect]) -> Result<Resolved, String> {
    let mut r = Resolved {
        out: None,
        err: ResolvedErr::Inherit,
        stdin: None,
    };
    for rd in redirects {
        let target = expand_word_single(shell, &rd.target);
        match rd.kind {
            RedirectKind::StdoutTrunc => r.out = Some(open_for_write(&target, false)?),
            RedirectKind::StdoutAppend => r.out = Some(open_for_write(&target, true)?),
            RedirectKind::Stdin => {
                r.stdin = Some(File::open(&target).map_err(|e| format!("{target}: {e}"))?)
            }
            RedirectKind::StderrTrunc => r.err = ResolvedErr::File(open_for_write(&target, false)?),
            RedirectKind::StderrAppend => r.err = ResolvedErr::File(open_for_write(&target, true)?),
            RedirectKind::BothTrunc | RedirectKind::BothAppend => {
                let f = open_for_write(&target, rd.kind == RedirectKind::BothAppend)?;
                let f2 = f.try_clone().map_err(|e| e.to_string())?;
                r.out = Some(f);
                r.err = ResolvedErr::File(f2);
            }
            RedirectKind::StderrToOut => {
                r.err = match &r.out {
                    Some(f) => ResolvedErr::File(f.try_clone().map_err(|e| e.to_string())?),
                    None => ResolvedErr::ToStdout,
                };
            }
        }
    }
    Ok(r)
}

/// A command ready to spawn, plus what the shell must do around the spawn.
struct Prepared {
    command: Command,
    /// Data to copy into the child's stdin on a helper thread.
    feed: Option<Box<dyn Read + Send>>,
    /// Read end of the pipe holding the child's stdout (pipeline hand-off or
    /// capture), if any.
    out_reader: Option<File>,
    /// `out_reader` must be drained into the shell's logical stdout.
    capture: bool,
}

struct Running {
    child: std::process::Child,
    out_reader: Option<File>,
    capture: bool,
    feeder: Option<JoinHandle<()>>,
}

fn prepare_external(
    shell: &mut Shell,
    args: &[String],
    assigns: &[(String, String)],
    unset: &[String],
    redirects: &[Redirect],
    input: Option<Source>,
    pipe_out: bool,
) -> Result<Prepared, String> {
    let res = resolve_redirects(shell, redirects)?;
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]);
    for k in unset {
        command.env_remove(k);
    }
    for (k, v) in assigns {
        command.env(k, v);
    }

    // stdin: an explicit `<` wins, then the previous pipeline stage, then the
    // enclosing scope's stdin.
    let mut feed = None;
    match res.stdin {
        Some(f) => {
            command.stdin(Stdio::from(f));
        }
        None => {
            let src = match input {
                Some(s) => s,
                None => ioctx::take_stdin(),
            };
            if let Source::Reader(r) = src {
                command.stdin(Stdio::piped());
                feed = Some(r);
            }
        }
    }

    // stdout
    let mut out_reader = None;
    let mut capture = false;
    let stdout_w: Option<File> = if let Some(f) = res.out {
        Some(f)
    } else if pipe_out {
        let (r, w) = sys::pipe_pair().map_err(|e| e.to_string())?;
        out_reader = Some(r);
        Some(w)
    } else {
        match ioctx::current_out() {
            OutKind::Real => None,
            OutKind::File(f) => Some(f),
            OutKind::Buffer => {
                let (r, w) = sys::pipe_pair().map_err(|e| e.to_string())?;
                out_reader = Some(r);
                capture = true;
                Some(w)
            }
        }
    };
    if let Some(w) = &stdout_w {
        command.stdout(Stdio::from(w.try_clone().map_err(|e| e.to_string())?));
    }

    // stderr
    let err_kind = match res.err {
        ResolvedErr::File(f) => ErrKind::File(f),
        ResolvedErr::ToStdout => ErrKind::ToStdout,
        ResolvedErr::Inherit => ioctx::current_err(),
    };
    match err_kind {
        ErrKind::Real => {}
        ErrKind::File(f) => {
            command.stderr(Stdio::from(f));
        }
        ErrKind::ToStdout => match &stdout_w {
            Some(w) => {
                command.stderr(Stdio::from(w.try_clone().map_err(|e| e.to_string())?));
            }
            None => {
                command.stderr(sys::stdout_stdio().map_err(|e| e.to_string())?);
            }
        },
    }
    drop(stdout_w);

    sys::restore_sigint_in_child(&mut command);
    Ok(Prepared {
        command,
        feed,
        out_reader,
        capture,
    })
}

fn spawn_prepared(p: Prepared) -> io::Result<Running> {
    let Prepared {
        mut command,
        feed,
        out_reader,
        capture,
    } = p;
    ioctx::flush();
    let mut child = command.spawn()?;
    // Close the shell's copies of the child's pipe ends so readers see EOF.
    drop(command);
    let feeder = feed.map(|mut reader| {
        let mut stdin = child.stdin.take();
        thread::spawn(move || {
            if let Some(w) = stdin.as_mut() {
                let _ = io::copy(&mut reader, w);
            }
        })
    });
    Ok(Running {
        child,
        out_reader,
        capture,
        feeder,
    })
}

/// Drain captured output into the logical stdout, then wait for the child.
fn finish_running(mut run: Running) -> i32 {
    if run.capture {
        if let Some(mut r) = run.out_reader.take() {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            ioctx::write_out(&buf);
        }
    }
    let code = match run.child.wait() {
        Ok(st) => sys::exit_status_code(st),
        Err(_) => 1,
    };
    if let Some(h) = run.feeder.take() {
        let _ = h.join();
    }
    code
}

fn exec_external(
    shell: &mut Shell,
    args: &[String],
    assigns: &[(String, String)],
    unset: &[String],
    redirects: &[Redirect],
) -> i32 {
    let prepared = match prepare_external(shell, args, assigns, unset, redirects, None, false) {
        Ok(p) => p,
        Err(e) => {
            errln!("{} {e}", paint("intentshell:", RED));
            return 1;
        }
    };
    match spawn_prepared(prepared) {
        Ok(run) => finish_running(run),
        Err(e) => {
            errln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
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
    let prepared = match prepare_external(shell, &args, &assigns, &[], &cmd.redirects, None, false)
    {
        Ok(p) => p,
        Err(e) => {
            errln!("{} {e}", paint("intentshell:", RED));
            return 1;
        }
    };
    match spawn_prepared(prepared) {
        Ok(run) => {
            let pid = run.child.id();
            let id = shell.next_job_id;
            shell.job_children.insert(id, run.child);
            shell.next_job_id += 1;
            outln!("[{id}] {pid}  {}", cmd.raw);
            shell.jobs.push(Job {
                id,
                pid,
                command: cmd.raw.clone(),
                running: true,
            });
            0
        }
        Err(e) => {
            errln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
            126
        }
    }
}

fn exec_multi_pipeline(shell: &mut Shell, cmds: &[SimpleCommand]) -> i32 {
    // Output of the previous stage, handed to the next one as its stdin.
    let mut prev: Option<Source> = None;
    let mut running: Vec<Running> = Vec::new();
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

        if is_builtin(&args[0]) {
            let (status, bytes) = run_builtin_stage(
                shell,
                &args[0],
                &args[1..],
                &cmd.redirects,
                prev.take(),
                !is_last,
            );
            if is_last {
                last_builtin_status = Some(status);
            } else {
                prev = Some(Source::Reader(Box::new(Cursor::new(bytes))));
            }
            continue;
        }

        let (args, assigns, unset) = match native_rewrite(shell, &args, &assigns) {
            Some(Ok(r)) => (r.args, r.assigns, r.unset),
            Some(Err(e)) => {
                errln!("{} {e}", paint("intentshell:", RED));
                return 1;
            }
            None => (args, assigns, Vec::new()),
        };
        let prepared = match prepare_external(
            shell,
            &args,
            &assigns,
            &unset,
            &cmd.redirects,
            prev.take(),
            !is_last,
        ) {
            Ok(p) => p,
            Err(e) => {
                errln!("{} {e}", paint("intentshell:", RED));
                return 1;
            }
        };
        match spawn_prepared(prepared) {
            Ok(mut run) => {
                if !is_last {
                    if let Some(r) = run.out_reader.take() {
                        prev = Some(Source::Reader(Box::new(r)));
                    }
                } else {
                    last_builtin_status = None;
                }
                running.push(run);
            }
            Err(e) => {
                errln!("{} {}: {e}", paint("intentshell:", RED), args[0]);
                return 127;
            }
        }
    }

    let mut status = 0;
    for run in running {
        status = finish_running(run);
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
    run_builtin_stage(shell, bin, args, redirects, None, false).0
}

/// Run a builtin with its redirections applied to the logical streams.
/// `input` feeds its stdin (previous pipeline stage); with `capture` its
/// stdout is returned as bytes (for the next stage) unless redirected.
fn run_builtin_stage(
    shell: &mut Shell,
    bin: &str,
    args: &[String],
    redirects: &[Redirect],
    input: Option<Source>,
    capture: bool,
) -> (i32, Vec<u8>) {
    let res = match resolve_redirects(shell, redirects) {
        Ok(r) => r,
        Err(e) => {
            errln!("intentshell: {e}");
            return (1, Vec::new());
        }
    };
    let out = match res.out {
        Some(f) => Some(Sink::File(f)),
        None if capture => Some(Sink::Buffer(Vec::new())),
        None => None,
    };
    let err = match res.err {
        ResolvedErr::Inherit => None,
        ResolvedErr::File(f) => Some(ErrSink::File(f)),
        ResolvedErr::ToStdout => Some(ErrSink::ToStdout),
    };
    let stdin = match res.stdin {
        Some(f) => Some(Source::Reader(Box::new(f))),
        None => input,
    };
    let scope = Scope::push(out, err, stdin);
    let code = run_builtin(shell, bin, args);
    (code, scope.finish())
}

fn maybe_auto_snapshot(shell: &Shell, args: &[String], redir_targets: &[String], raw_cmd: &str) {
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
        Err(msg) => {
            errln!("{} auto-snap skipped: {msg}", paint("!", YELLOW));
        }
    }
}

fn quote_if_needed(s: &str) -> String {
    if s.contains(' ') || s.contains('\t') || s.contains('\'') || s.contains('"') {
        format!("'{}'", s.replace('\'', "'\\''"))
    } else {
        s.to_string()
    }
}
