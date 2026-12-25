//! Process substitution: `<(command)` and `>(command)`. The command runs in a
//! copy of the shell at the other end of a pipe, and the word becomes the name
//! of our end, `/dev/fd/N`.
//!
//! Where a process cannot be copied (Windows), the word is a temporary file.
//! The command of `<(command)` runs before the one that reads the file, and that
//! of `>(command)` after the one that writes it.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::ioctx::{self, Scope, Sink, Source};
use crate::jobs::Member;
use crate::shell::Shell;
use crate::sys;

/// A substitution that is still in use.
pub enum ProcSub {
    Pipe {
        /// Our end, which the command that uses it opens by its name.
        end: File,
        member: Member,
        /// `>(command)`: the command reads what is written.
        reads: bool,
    },
    /// A temporary file, and the command that gets what is written to it.
    Stored {
        file: PathBuf,
        command: Option<String>,
    },
}

/// Is this the file of a substitution?
pub fn is_stored(target: &str) -> bool {
    let name = Path::new(target).file_name().and_then(|n| n.to_str());
    name.is_some_and(|n| n.starts_with("ish-sub-"))
        && Path::new(target).parent()
            == Some(
                crate::copy::temporary("x")
                    .parent()
                    .unwrap_or(Path::new("")),
            )
}

/// [`start`] with a temporary file.
pub fn start_stored(shell: &mut Shell, command: &str, reads: bool) -> io::Result<String> {
    let file = crate::copy::temporary("sub");
    crate::copy::write_private(&file, b"")?;
    if !reads {
        let out = OpenOptions::new().append(true).open(&file)?;
        run_aside(
            shell,
            command,
            Scope::push(Some(Sink::File(out)), None, None),
        );
    }
    let path = file.display().to_string();
    shell.procsubs.push(ProcSub::Stored {
        file,
        command: reads.then(|| command.to_string()),
    });
    Ok(path)
}

/// Run `command` as `( )` does, with the streams of `scope`.
fn run_aside(shell: &mut Shell, command: &str, scope: Scope) {
    let status = shell.last_status;
    crate::exec::run_contained(shell, command);
    shell.last_status = status;
    drop(scope);
}

/// Run `command` beside the shell and give the file name that reaches it: its
/// output with `<(command)`, its input with `>(command)`.
pub fn start(shell: &mut Shell, command: &str, reads: bool) -> io::Result<String> {
    if !sys::CAN_FORK {
        return start_stored(shell, command, reads);
    }
    let (ours, theirs) = sys::substitution_pipe(reads)?;
    let path = sys::fd_path(&ours);
    ioctx::flush();
    match sys::fork_plain()? {
        Some(pid) => {
            shell.procsubs.push(ProcSub::Pipe {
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
    let used: Vec<ProcSub> = shell.procsubs.drain(mark..).collect();
    let mut closed = Vec::new();
    for sub in used {
        match sub {
            ProcSub::Pipe { end, member, reads } => {
                drop(end);
                closed.push((member, reads));
            }
            ProcSub::Stored { file, command } => {
                if let Some(command) = command {
                    if let Ok(written) = File::open(&file) {
                        let scope = Scope::push(None, None, Some(Source::File(written)));
                        run_aside(shell, &command, scope);
                    }
                }
                let _ = std::fs::remove_file(&file);
            }
        }
    }
    for (member, reads) in closed {
        if reads {
            sys::wait_member(member.pid, None, true);
        } else {
            shell.orphans.push(member);
        }
    }
}
