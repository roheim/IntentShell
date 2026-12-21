//! Unix (Linux, macOS) backend for the platform layer.

use std::fs::{self, File, Metadata};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{ChildStdout, Command, ExitStatus, Stdio};

// ---- raw file descriptors ---------------------------------------------------

pub use libc::{c_int, close, dup, dup2, pipe, STDERR_FILENO, STDIN_FILENO, STDOUT_FILENO};

/// Take ownership of a raw fd as a `File`.
///
/// # Safety
/// `fd` must be open and owned by the caller.
pub unsafe fn file_from_raw_fd(fd: c_int) -> File {
    File::from_raw_fd(fd)
}

/// Take ownership of a raw fd as `Stdio` for a child process.
///
/// # Safety
/// `fd` must be open and owned by the caller.
pub unsafe fn stdio_from_raw_fd(fd: c_int) -> Stdio {
    Stdio::from_raw_fd(fd)
}

pub fn file_into_raw_fd(file: File) -> c_int {
    file.into_raw_fd()
}

pub fn child_stdout_into_raw_fd(out: ChildStdout) -> c_int {
    out.into_raw_fd()
}

pub fn file_into_child_stdout(file: File) -> ChildStdout {
    ChildStdout::from(OwnedFd::from(file))
}

// ---- terminal raw mode ------------------------------------------------------

/// Puts stdin into raw mode and restores the previous mode on drop.
pub struct RawModeGuard {
    fd: c_int,
    orig: libc::termios,
}

impl RawModeGuard {
    pub fn enter() -> io::Result<Self> {
        let fd = io::stdin().as_raw_fd();
        unsafe {
            let mut orig: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut orig) != 0 {
                return Err(io::Error::last_os_error());
            }
            let mut raw = orig;
            raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
            raw.c_iflag &= !(libc::IXON | libc::ICRNL | libc::BRKINT | libc::INPCK | libc::ISTRIP);
            raw.c_oflag &= !(libc::OPOST);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(fd, libc::TCSAFLUSH, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { fd, orig })
        }
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = libc::tcsetattr(self.fd, libc::TCSAFLUSH, &self.orig);
        }
    }
}

// ---- signals and processes --------------------------------------------------

/// Ignore Ctrl-C in the shell process itself.
pub fn ignore_sigint_in_shell() {
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
}

/// Make a child process start with the default SIGINT disposition.
pub fn restore_sigint_in_child(command: &mut Command) {
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
}

/// Block until `pid` exits; returns its exit code (1 if it did not exit normally).
pub fn wait_pid_blocking(pid: u32) -> i32 {
    unsafe {
        let mut status: c_int = 0;
        libc::waitpid(pid as libc::pid_t, &mut status, 0);
        if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            1
        }
    }
}

/// Non-blocking check: returns true if `pid` has finished (and reaps it).
pub fn try_reap_pid(pid: u32) -> bool {
    unsafe {
        let mut status: c_int = 0;
        libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) > 0
    }
}

/// Shell-style exit code: the code, or 128 + signal number.
pub fn exit_status_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        code
    } else if let Some(sig) = status.signal() {
        128 + sig
    } else {
        1
    }
}

// ---- file permissions and symlinks -----------------------------------------

/// Unix permission bits of a file, if the platform has them.
pub fn file_mode(meta: &Metadata) -> Option<u32> {
    Some(meta.permissions().mode())
}

/// Is the file marked executable?
pub fn is_executable_meta(meta: &Metadata) -> bool {
    meta.permissions().mode() & 0o111 != 0
}

/// Set Unix permission bits.
pub fn set_file_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// Create a symbolic link at `link` pointing to `target`.
pub fn symlink(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}
