//! `coproc [NAME] COMMAND`: a command in the background whose input and output
//! the shell holds, as the descriptors `${NAME[1]}` and `${NAME[0]}`.

use std::fs::File;
use std::io;

use crate::ast::Statement;
use crate::ioctx::{self, Scope, Sink, Source};
use crate::shell::Shell;
use crate::sys;

/// Start `body` and set the variables `name` and `name_PID`.
pub fn start(shell: &mut Shell, name: &str, body: &[Statement], text: &str) -> i32 {
    if !sys::CAN_FORK {
        errln!("intentshell: coproc: not available on this system");
        return 1;
    }
    match launch(shell, body, text) {
        Ok((from, to, pid)) => {
            shell.set_list(name, vec![from.to_string(), to.to_string()]);
            shell.set_var(&format!("{name}_PID"), &pid.to_string());
            0
        }
        Err(e) => {
            errln!("intentshell: coproc: {e}");
            1
        }
    }
}

/// The descriptors to read from and to write to, and the process.
fn launch(shell: &mut Shell, body: &[Statement], text: &str) -> io::Result<(u32, u32, u32)> {
    let (its_input, to) = sys::pipe_pair()?;
    let (from, its_output) = sys::pipe_pair()?;
    let mut ours: Option<(File, File)> = Some((from, to));
    let pid = crate::jobs::fork(shell, text, false, |shell| {
        // Its input ends only when nobody holds the other end.
        ours = None;
        let _scope = Scope::push(
            Some(Sink::File(its_output)),
            None,
            Some(Source::File(its_input)),
        );
        crate::exec::exec_block(shell, body)
    })?;
    let Some((from, to)) = ours else {
        unreachable!("only the copy gives them up");
    };
    let from = ioctx::hold(from).ok_or_else(|| io::Error::other("no descriptor is free"))?;
    let to = ioctx::hold(to).ok_or_else(|| io::Error::other("no descriptor is free"))?;
    Ok((from, to, pid))
}
