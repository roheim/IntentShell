//! Jobs: programs running behind the prompt, and, at a terminal on Linux and
//! macOS, stopping them with Ctrl+Z and resuming them with `fg` and `bg`.

use std::process::Child;

use crate::ansi::{paint, DIM};
use crate::ioctx::{self, Dest};
use crate::shell::{Job, Shell};
use crate::sys::{self, Waited};

/// One process of a job.
#[derive(Debug)]
pub struct Member {
    pub pid: u32,
    /// Absent for a copy of the shell made to run a background job.
    pub child: Option<Child>,
    pub status: Option<i32>,
    pub stopped: bool,
}

impl Member {
    pub fn new(child: Child) -> Member {
        Member {
            pid: child.id(),
            child: Some(child),
            status: None,
            stopped: false,
        }
    }

    pub fn forked(pid: u32) -> Member {
        Member {
            pid,
            child: None,
            status: None,
            stopped: false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Stopped,
    /// With the status of the last process.
    Done(i32),
}

/// Look at each process of a job. With `block`, until each has ended or
/// stopped.
pub fn poll(members: &mut [Member], block: bool) -> State {
    for m in members.iter_mut() {
        if m.status.is_some() || (block && m.stopped) {
            continue;
        }
        match sys::wait_member(m.pid, m.child.as_mut(), block) {
            Waited::Running => {}
            Waited::Stopped => m.stopped = true,
            Waited::Exited(code) => {
                m.status = Some(code);
                m.stopped = false;
            }
        }
    }
    if let Some(all) = members.iter().map(|m| m.status).collect::<Option<Vec<_>>>() {
        return State::Done(all.last().copied().unwrap_or(0));
    }
    if members.iter().all(|m| m.status.is_some() || m.stopped) {
        State::Stopped
    } else {
        State::Running
    }
}

/// `set -m` and `set +m`. False if the system has no job control.
pub fn monitor(shell: &mut Shell, on: bool) -> bool {
    if cfg!(windows) && on {
        return false;
    }
    if !shell.config.interactive && shell.subshell_depth == 0 {
        if on {
            sys::start_job_control();
        } else {
            sys::stop_job_control();
        }
    }
    shell.options.monitor = on;
    true
}

/// Does the next program get a process group and the terminal? At the prompt
/// and after `set -m`, but not while its output is being collected.
pub fn controls(shell: &Shell) -> bool {
    shell.options.monitor
        && (shell.config.interactive || shell.subshell_depth == 0)
        && sys::job_control()
        && !matches!(ioctx::out_dest(), Dest::Buffer(_))
        && !matches!(ioctx::err_dest(), Dest::Buffer(_))
}

/// Add a job to the table and give its number.
pub fn add(shell: &mut Shell, members: Vec<Member>, command: &str, stopped: bool) -> usize {
    let id = shell.next_job_id;
    shell.next_job_id += 1;
    let pid = members.first().map_or(0, |m| m.pid);
    shell.jobs.push(Job {
        id,
        pid,
        command: command.to_string(),
        running: true,
        stopped,
    });
    shell.job_children.insert(id, members);
    id
}

/// Wait for the job that has the terminal, then take the terminal back. If it
/// was stopped it goes into the job table and the status is that of Ctrl+Z.
/// `Ok` is the status of each process.
pub fn foreground(
    shell: &mut Shell,
    mut members: Vec<Member>,
    command: &str,
) -> Result<Vec<i32>, i32> {
    let state = poll(&mut members, true);
    // A job that did not end by itself may have left the terminal changed.
    let damaged =
        state == State::Stopped || members.iter().any(|m| m.status.is_some_and(|s| s > 128));
    let modes = sys::take_terminal(damaged);
    if state != State::Stopped {
        if members.last().is_some_and(|m| m.status == Some(130)) {
            sys::mark_interrupted();
            // Ctrl-C reached only the program, but is meant for a script too.
            if !shell.config.interactive && !shell.traps.contains_key("INT") {
                shell.should_exit = Some(130);
            }
        }
        return Ok(members.iter().map(|m| m.status.unwrap_or(1)).collect());
    }
    let id = add(shell, members, command, true);
    shell.job_modes.insert(id, modes);
    errln!("\n[{id}]+ Stopped  {command}");
    Err(sys::STOPPED_STATUS)
}

/// `fg`: give the job the terminal, resume it and wait.
pub fn resume_foreground(shell: &mut Shell, job: Job) -> i32 {
    let Some(mut members) = shell.job_children.remove(&job.id) else {
        return 1;
    };
    let modes = shell.job_modes.remove(&job.id).flatten();
    if !controls(shell) {
        // Ctrl-C goes to the job while it has the terminal.
        let _loan = sys::lend_terminal(job.pid);
        return match poll(&mut members, true) {
            State::Done(status) => status,
            _ => 1,
        };
    }
    sys::give_terminal_to(job.pid, modes.as_ref());
    if job.stopped {
        resume(&mut members, job.pid);
    }
    match foreground(shell, members, &job.command) {
        Ok(statuses) => statuses.last().copied().unwrap_or(0),
        Err(status) => status,
    }
}

fn resume(members: &mut [Member], group: u32) {
    for m in members.iter_mut() {
        m.stopped = false;
    }
    sys::continue_group(group);
}

/// `bg`: let a stopped job go on without the terminal.
pub fn resume_background(shell: &mut Shell, id: usize) {
    let Some(job) = shell.jobs.iter_mut().find(|j| j.id == id) else {
        return;
    };
    job.stopped = false;
    let (group, command) = (job.pid, job.command.clone());
    if let Some(members) = shell.job_children.get_mut(&id) {
        resume(members, group);
    }
    outln!("{}", paint(&format!("[{id}] {command} &"), DIM));
}

/// Run `f` in a copy of the shell, as the background job `command`.
pub fn fork(
    shell: &mut Shell,
    command: &str,
    announce: bool,
    f: impl FnOnce(&mut Shell) -> i32,
) -> std::io::Result<u32> {
    ioctx::flush();
    let control = controls(shell);
    match sys::fork_job(control)? {
        Some(pid) => {
            let id = add(shell, vec![Member::forked(pid)], command, false);
            shell.last_background = Some(pid);
            if announce {
                outln!("[{id}] {pid}  {command}");
            }
            Ok(pid)
        }
        None => {
            // The child: a subshell that ends when `f` returns.
            become_copy(shell);
            let status = f(shell);
            let status = shell.should_exit.unwrap_or(status);
            let status = crate::exec::run_exit_trap(shell, status);
            ioctx::flush();
            sys::exit_now(status)
        }
    }
}

/// In a copy of the shell that was just made: it is a subshell of its own,
/// with no jobs or traps.
pub fn become_copy(shell: &mut Shell) {
    shell.config.interactive = false;
    shell.subshell_depth += 1;
    shell.jobs.clear();
    shell.job_children.clear();
    shell.orphans.clear();
    shell.traps.clear();
    crate::shellcmds::watch_signals(shell);
    ioctx::let_go();
}

/// Collect the processes nothing waits for that have ended.
pub fn reap(shell: &mut Shell) {
    shell
        .orphans
        .retain_mut(|m| poll(std::slice::from_mut(m), false) == State::Running);
}

/// What there is to tell about the jobs since the last time, a line for each.
pub fn news(shell: &mut Shell) -> Vec<String> {
    use crate::ansi::{paint, GREEN};
    let (finished, stopped) = shell.poll_jobs();
    let ended = finished
        .iter()
        .map(|j| format!("{} [{}] done  {}", paint("✓", GREEN), j.id, j.command));
    let stopped = stopped
        .iter()
        .map(|j| format!("[{}]+ Stopped  {}", j.id, j.command));
    ended.chain(stopped).collect()
}

/// `disown`: forget a job, which goes on running.
pub fn disown(shell: &mut Shell, id: usize) {
    shell.jobs.retain(|j| j.id != id);
    shell.job_modes.remove(&id);
    if let Some(members) = shell.job_children.remove(&id) {
        shell.orphans.extend(members);
    }
}
