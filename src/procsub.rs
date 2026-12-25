//! Process substitution: `<(command)` and `>(command)`. The command runs in a
//! copy of the shell at the other end of a pipe, and the word becomes the name
//! of our end, `/dev/fd/N`.

use std::fs::File;
use std::io;

use crate::ioctx::{self, Scope, Sink, Source};
use crate::jobs::Member;
use crate::shell::Shell;
use crate::sys;

/// A substitution whose pipe is still open.
pub struct ProcSub {
    /// Our end, which the command that uses it opens by its name.
    end: File,
    member: Member,
    /// `>(command)`: the command reads what is written.
    reads: bool,
}

/// Run `command` beside the shell and give the file name that reaches it: its
/// output with `<(command)`, its input with `>(command)`.
pub fn start(shell: &mut Shell, command: &str, reads: bool) -> io::Result<String> {
    let (ours, theirs) = sys::substitution_pipe(reads)?;
    let path = sys::fd_path(&ours);
    ioctx::flush();
    match sys::fork_plain()? {
        Some(pid) => {
            shell.procsubs.push(ProcSub {
                end: ours,
                member: Member::forked(pid),
                reads,
            });
            Ok(path)
        }
        None => {
            // The copy keeps no end of this or any earlier substitution, or
            // their commands would never see their input end.
            drop(ours);
            shell.procsubs.clear();
            crate::jobs::become_copy(shell);
            let status = {
                let _scope = if reads {
                    Scope::push(None, None, Some(Source::File(theirs)))
                } else {
                    Scope::push(Some(Sink::File(theirs)), None, None)
                };
                crate::exec::eval_script(shell, command)
            };
            ioctx::flush();
            sys::exit_now(status)
        }
    }
}

/// Close the pipes opened since there were `mark` of them. A command that read
/// from us is waited for, so that what it prints comes before what follows.
pub fn release(shell: &mut Shell, mark: usize) {
    if shell.procsubs.len() <= mark {
        return;
    }
    let closed: Vec<(Member, bool)> = shell
        .procsubs
        .drain(mark..)
        .map(|p| {
            drop(p.end);
            (p.member, p.reads)
        })
        .collect();
    for (member, reads) in closed {
        if reads {
            sys::wait_member(member.pid, None, true);
        } else {
            shell.orphans.push(member);
        }
    }
}
