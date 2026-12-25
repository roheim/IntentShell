//! Unix (Linux, macOS) backend for the platform layer.

use std::fs::{self, File, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsFd, AsRawFd, FromRawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;

use libc::c_int;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use super::Ready;

// ---- pipes and standard streams ---------------------------------------------

/// Create an anonymous pipe: `(read end, write end)`. Both ends are
/// close-on-exec so they do not leak into child processes.
pub fn pipe_pair() -> io::Result<(File, File)> {
    let mut fds: [c_int; 2] = [0; 2];
    unsafe {
        #[cfg(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        {
            if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        )))]
        {
            if libc::pipe(fds.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            for fd in fds {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
        Ok((File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])))
    }
}

/// A `Stdio` that refers to this process's real stdout (used for `2>&1`
/// when stdout itself is not redirected).
pub fn stdout_stdio() -> io::Result<Stdio> {
    Ok(Stdio::from(io::stdout().as_fd().try_clone_to_owned()?))
}

/// The process's stderr as a `Stdio` for a child's stdout.
pub fn stderr_stdio() -> io::Result<Stdio> {
    Ok(Stdio::from(io::stderr().as_fd().try_clone_to_owned()?))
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
            // ICRNL stays, or a pasted line would not end for a command that
            // reads it.
            raw.c_iflag &= !(libc::IXON | libc::BRKINT | libc::INPCK | libc::ISTRIP);
            raw.c_oflag &= !(libc::OPOST);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            // Not TCSAFLUSH: the next lines of a paste are waiting there.
            if libc::tcsetattr(fd, libc::TCSADRAIN, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { fd, orig })
        }
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = libc::tcsetattr(self.fd, libc::TCSADRAIN, &self.orig);
        }
    }
}

/// How the terminal behaves while `read` waits for keys.
pub struct TypingMode {
    fd: c_int,
    orig: libc::termios,
    /// Ctrl-C would have ended the shell, and is only noted meanwhile.
    ends: bool,
}

impl TypingMode {
    /// Show what is typed or not, and hand over whole lines or single keys.
    pub fn enter(terminal: &File, echo: bool, by_key: bool) -> Option<Self> {
        if echo && !by_key {
            return None;
        }
        let fd = terminal.as_raw_fd();
        // SAFETY: tcgetattr fills the struct, and `fd` is open during both calls.
        unsafe {
            let mut orig: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut orig) != 0 {
                return None;
            }
            let handler: extern "C" fn(c_int) = note_interrupt;
            let before = libc::signal(libc::SIGINT, handler as libc::sighandler_t);
            let ends = before == libc::SIG_DFL;
            if ends {
                INTERRUPTED.store(false, Ordering::Relaxed);
            } else {
                libc::signal(libc::SIGINT, before);
            }
            let mut mode = orig;
            if !echo {
                mode.c_lflag &= !libc::ECHO;
            }
            if by_key {
                mode.c_lflag &= !libc::ICANON;
                mode.c_cc[libc::VMIN] = 1;
                mode.c_cc[libc::VTIME] = 0;
            }
            libc::tcsetattr(fd, libc::TCSADRAIN, &mode);
            Some(Self { fd, orig, ends })
        }
    }

    /// The character that a key stands for.
    pub fn typed(&self, c: char) -> char {
        c
    }

    /// Put the terminal back. True if Ctrl-C has to end the shell now.
    pub fn leave(self) -> bool {
        self.ends && interrupted()
    }
}

impl Drop for TypingMode {
    fn drop(&mut self) {
        // SAFETY: the mode was read from this terminal.
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSADRAIN, &self.orig);
            if self.ends {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
            }
        }
    }
}

/// End the shell as Ctrl-C does.
pub fn end_by_interrupt() {
    // SAFETY: raise has no preconditions.
    unsafe {
        libc::raise(libc::SIGINT);
    }
}

/// Wait until `file` has something to read or is at its end, for as long as
/// it takes with no `limit`.
pub fn wait_readable(file: &File, limit: Option<Duration>) -> io::Result<Ready> {
    let mut poll = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let limit = limit.map_or(-1, |t| {
        // Rounded up, so that a short time does not become none.
        t.as_micros().div_ceil(1000).min(c_int::MAX as u128) as c_int
    });
    // SAFETY: one descriptor, which `file` keeps open.
    match unsafe { libc::poll(&mut poll, 1, limit) } {
        0 => Ok(Ready::No),
        n if n > 0 => Ok(Ready::Yes),
        _ => match io::Error::last_os_error() {
            e if e.kind() == io::ErrorKind::Interrupted => Ok(Ready::Interrupted),
            e => Err(e),
        },
    }
}

/// The local time `seconds` after 1970, written as `strftime` does.
pub fn format_time(format: &str, seconds: i64) -> String {
    extern "C" {
        fn tzset();
    }
    let Ok(format) = std::ffi::CString::new(format) else {
        return String::new();
    };
    // SAFETY: localtime_r fills `time`, and strftime writes at most as much as
    // the buffer holds.
    unsafe {
        let mut time: libc::tm = std::mem::zeroed();
        tzset();
        let seconds = seconds as libc::time_t;
        if libc::localtime_r(&seconds, &mut time).is_null() {
            return String::new();
        }
        let mut text = vec![0u8; 256 + 64 * format.as_bytes().len()];
        let len = libc::strftime(text.as_mut_ptr().cast(), text.len(), format.as_ptr(), &time);
        text.truncate(len);
        String::from_utf8_lossy(&text).into_owned()
    }
}

/// Forget keys that were typed but not read yet.
pub fn discard_typed_input() {
    unsafe {
        libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
    }
}

// ---- signals and processes --------------------------------------------------

/// Ignore Ctrl-C in the shell process itself.
pub fn ignore_sigint_in_shell() {
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

extern "C" fn note_interrupt(_signal: c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

/// Note Ctrl-C from now on instead of ignoring it, while a line typed at the
/// prompt runs.
pub fn watch_interrupt() {
    INTERRUPTED.store(false, Ordering::Relaxed);
    WATCHING.store(true, Ordering::Relaxed);
    let handler: extern "C" fn(c_int) = note_interrupt;
    unsafe {
        libc::signal(libc::SIGINT, handler as libc::sighandler_t);
    }
}

/// Was Ctrl-C pressed since `watch_interrupt`?
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

/// The program in the foreground was ended by Ctrl-C, which reached only it.
pub fn mark_interrupted() {
    if WATCHING.load(Ordering::Relaxed) {
        INTERRUPTED.store(true, Ordering::Relaxed);
    }
}

/// End `watch_interrupt`. Ctrl-C is ignored again, unless it has a trap.
pub fn unwatch_interrupt(trapped: bool) {
    INTERRUPTED.store(false, Ordering::Relaxed);
    WATCHING.store(false, Ordering::Relaxed);
    if !trapped {
        ignore_sigint_in_shell();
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

// ---- job control ------------------------------------------------------------

/// The terminal (a copy of standard input, so redirections do not hide it)
/// while job control is on, else -1.
static TERMINAL: AtomicI32 = AtomicI32::new(-1);

const STOP_SIGNALS: [c_int; 3] = [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU];

/// The exit status of a job stopped with Ctrl+Z.
pub const STOPPED_STATUS: i32 = 128 + libc::SIGTSTP;

/// Turn job control on for an interactive shell that owns its terminal. The
/// shell itself then ignores Ctrl+Z.
pub fn start_job_control() {
    // SAFETY: plain calls on the standard input descriptor.
    unsafe {
        if libc::isatty(libc::STDIN_FILENO) != 1
            || libc::tcgetpgrp(libc::STDIN_FILENO) != libc::getpgrp()
        {
            return;
        }
        let terminal = copy_above(libc::STDIN_FILENO, libc::F_DUPFD_CLOEXEC);
        if terminal < 0 {
            return;
        }
        for signal in STOP_SIGNALS {
            libc::signal(signal, libc::SIG_IGN);
        }
        TERMINAL.store(terminal, Ordering::Relaxed);
    }
}

/// Turn job control off again in a script.
pub fn stop_job_control() {
    let terminal = TERMINAL.swap(-1, Ordering::Relaxed);
    if terminal < 0 {
        return;
    }
    // SAFETY: the descriptor is ours, and the signals were ignored by us.
    unsafe {
        libc::close(terminal);
        for signal in STOP_SIGNALS {
            libc::signal(signal, libc::SIG_DFL);
        }
    }
}

/// Can the shell make a copy of itself?
pub const CAN_FORK: bool = true;

/// Wait until a program has ended.
pub fn wait_for(child: &mut Child) -> io::Result<ExitStatus> {
    child.wait()
}

pub fn job_control() -> bool {
    TERMINAL.load(Ordering::Relaxed) >= 0
}

/// Where a program that is about to start belongs.
#[derive(Debug, Clone, Copy)]
pub enum Place {
    /// With the shell, or with the copy of it that starts the program.
    Here,
    /// A process group of its own, so that Ctrl-C and Ctrl-\\ at the terminal
    /// reach only the foreground.
    Background,
    /// The terminal's foreground group: the one given, or a new one.
    Foreground(Option<u32>),
}

pub fn place(command: &mut Command, place: Place) {
    let terminal = TERMINAL.load(Ordering::Relaxed);
    let (group, foreground) = match place {
        Place::Here => return,
        Place::Background => (0, false),
        Place::Foreground(group) => (group.unwrap_or(0), true),
    };
    command.process_group(group as libc::pid_t);
    if terminal < 0 {
        return;
    }
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            // Before the program can read it; SIGTTOU is still ignored.
            if foreground {
                libc::tcsetpgrp(terminal, libc::getpgrp());
            }
            for signal in STOP_SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    Running,
    Stopped,
    Exited(i32),
}

/// Has the process ended or stopped? With `block`, wait until it has.
pub fn wait_member(pid: u32, _child: Option<&mut Child>, block: bool) -> Waited {
    let flags = libc::WUNTRACED | if block { 0 } else { libc::WNOHANG };
    let mut status: c_int = 0;
    loop {
        // SAFETY: waitpid writes the status it is given.
        let got = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, flags) };
        if got == 0 {
            return Waited::Running;
        }
        if got > 0 {
            break;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Waited::Exited(127);
        }
    }
    if libc::WIFSTOPPED(status) {
        Waited::Stopped
    } else {
        Waited::Exited(exit_status_code(ExitStatus::from_raw(status)))
    }
}

pub fn continue_group(group: u32) {
    // SAFETY: a plain signal to a process group of ours.
    unsafe {
        libc::kill(-(group as libc::pid_t), libc::SIGCONT);
    }
}

/// How a program has set up the terminal.
#[derive(Clone, Copy)]
pub struct TerminalModes(libc::termios);

/// Make the job's group the foreground, set up as it left the terminal.
pub fn give_terminal_to(group: u32, modes: Option<&TerminalModes>) {
    let terminal = TERMINAL.load(Ordering::Relaxed);
    if terminal < 0 {
        return;
    }
    if let Some(modes) = modes {
        // SAFETY: modes came from tcgetattr.
        unsafe { libc::tcsetattr(terminal, libc::TCSADRAIN, &modes.0) };
    }
    give_terminal(terminal, group as libc::pid_t);
}

/// Make the shell the foreground again and return how the terminal was. With
/// `repair`, put back the modes it had before the job got it.
pub fn take_terminal(repair: bool) -> Option<TerminalModes> {
    static SAVED: std::sync::Mutex<Option<libc::termios>> = std::sync::Mutex::new(None);
    let terminal = TERMINAL.load(Ordering::Relaxed);
    if terminal < 0 {
        return None;
    }
    // SAFETY: getpgrp cannot fail; the termios calls fill or read one struct.
    unsafe {
        give_terminal(terminal, libc::getpgrp());
        let mut now: libc::termios = std::mem::zeroed();
        let read = libc::tcgetattr(terminal, &mut now) == 0;
        let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        match (*saved, repair) {
            (Some(good), true) => {
                libc::tcsetattr(terminal, libc::TCSADRAIN, &good);
            }
            _ if read => *saved = Some(now),
            _ => {}
        }
        read.then_some(TerminalModes(now))
    }
}

/// Copy the shell to run a background job: `None` in the copy, the process id
/// in the shell. The copy has a process group of its own.
pub fn fork_job(control: bool) -> io::Result<Option<u32>> {
    // SAFETY: the shell has no other threads that hold locks between commands;
    // the C library looks after its own.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: plain calls; both sides set the group to avoid a race.
    unsafe {
        if pid > 0 {
            libc::setpgid(pid, pid);
            return Ok(Some(pid as u32));
        }
        libc::setpgid(0, 0);
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        if control {
            // Its programs belong to its group, and stop with it.
            for signal in STOP_SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
        } else {
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
            if null >= 0 {
                libc::dup2(null, libc::STDIN_FILENO);
                libc::close(null);
            }
        }
        TERMINAL.store(-1, Ordering::Relaxed);
    }
    Ok(None)
}

/// End a forked copy of the shell without running anything else.
pub fn exit_now(code: i32) -> ! {
    // SAFETY: ends the process.
    unsafe { libc::_exit(code) }
}

/// The terminal, lent to a job; taken back on drop. For a script whose `fg`
/// runs at a terminal.
pub struct TerminalLoan;

/// Make the job led by `pid` the terminal's foreground, if the shell is that
/// now. Ctrl-C then reaches the job and not the shell.
pub fn lend_terminal(pid: u32) -> Option<TerminalLoan> {
    // SAFETY: plain calls on the standard input descriptor.
    let owned = unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) == libc::getpgrp() };
    (owned && give_terminal(libc::STDIN_FILENO, pid as libc::pid_t)).then_some(TerminalLoan)
}

fn give_terminal(terminal: c_int, group: libc::pid_t) -> bool {
    // A process outside the foreground group gets SIGTTOU for this call.
    // SAFETY: the previous disposition is put back right after.
    unsafe {
        let old = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
        let ok = libc::tcsetpgrp(terminal, group) == 0;
        libc::signal(libc::SIGTTOU, old);
        ok
    }
}

impl Drop for TerminalLoan {
    fn drop(&mut self) {
        // SAFETY: getpgrp cannot fail.
        give_terminal(libc::STDIN_FILENO, unsafe { libc::getpgrp() });
    }
}

/// Set the file mode mask, or only read it; returns the one before.
pub fn umask(mode: Option<u32>) -> Option<u32> {
    // Reading it any other way means setting it for a moment, which another
    // thread creating a file would see.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if mode.is_none() {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            let line = status.lines().find_map(|l| l.strip_prefix("Umask:"));
            if let Some(mask) = line.and_then(|v| u32::from_str_radix(v.trim(), 8).ok()) {
                return Some(mask);
            }
        }
    }
    // SAFETY: umask cannot fail.
    unsafe {
        // 0o077 while reading: never more open than asked for.
        let old = libc::umask(mode.unwrap_or(0o077) as libc::mode_t);
        if mode.is_none() {
            libc::umask(old);
        }
        #[allow(clippy::unnecessary_cast)]
        Some(old as u32)
    }
}

// ---- process substitution ---------------------------------------------------

/// A pipe for `<(command)`, or for `>(command)` when the command `reads`: our
/// end, which programs inherit, and the end for the copy of the shell.
pub fn substitution_pipe(reads: bool) -> io::Result<(File, File)> {
    let (read, write) = pipe_pair()?;
    let (ours, theirs) = if reads { (write, read) } else { (read, write) };
    // Above the descriptors that redirections name, and kept by programs.
    let fd = copy_above(ours.as_raw_fd(), libc::F_DUPFD);
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is new and nothing else owns it.
    Ok((unsafe { File::from_raw_fd(fd) }, theirs))
}

/// The name under which a program opens an inherited descriptor.
pub fn fd_path(file: &File) -> String {
    format!("/dev/fd/{}", file.as_raw_fd())
}

/// Copy the shell, in the same process group: `None` in the copy.
pub fn fork_plain() -> io::Result<Option<u32>> {
    // SAFETY: as for `fork_job`.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid > 0 {
        return Ok(Some(pid as u32));
    }
    // A copy that writes to a program that has ended, as in
    // `head -n1 <(while true do echo y end)`, ends too.
    // SAFETY: plain signal dispositions.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    TERMINAL.store(-1, Ordering::Relaxed);
    Ok(None)
}

// ---- descriptors from 3 on --------------------------------------------------

/// A file that swallows what is written and has nothing to read.
pub fn null_file() -> io::Result<File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")
}

/// Duplicate `fd` above the numbers that redirections name, or as far up as
/// `ulimit -n` lets it. `how` is one of the two `F_DUPFD`.
fn copy_above(fd: c_int, how: c_int) -> c_int {
    // SAFETY: fcntl gives a new descriptor or -1.
    unsafe {
        match libc::fcntl(fd, how, 100) {
            -1 => libc::fcntl(fd, how, 10),
            copy => copy,
        }
    }
}

fn copy_of(fd: c_int) -> io::Result<File> {
    let copy = copy_above(fd, libc::F_DUPFD_CLOEXEC);
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: it is new and nothing else owns it.
    Ok(unsafe { File::from_raw_fd(copy) })
}

/// The process's own standard input (0), output (1) or error (2).
pub fn standard_file(fd: u32) -> io::Result<File> {
    copy_of(fd as c_int)
}

/// Descriptor `fd` if the shell was started with it, as by `ish x.ish 3>log`.
/// The shell's own files are all closed when a program starts.
pub fn inherited(fd: u32) -> Option<File> {
    // SAFETY: only asks for the flags of a number.
    let flags = unsafe { libc::fcntl(fd as c_int, libc::F_GETFD) };
    if flags < 0 || flags & libc::FD_CLOEXEC != 0 {
        return None;
    }
    copy_of(fd as c_int).ok()
}

/// Give a program these descriptors, or close those with `None`.
pub fn pass_descriptors(
    command: &mut Command,
    descriptors: Vec<(u32, Option<File>)>,
) -> io::Result<()> {
    let mut wanted = Vec::new();
    for (fd, file) in descriptors {
        let file = file.map(|f| copy_of(f.as_raw_fd())).transpose()?;
        wanted.push((fd as c_int, file));
    }
    // Fill the gaps below the highest number, so that what the standard
    // library opens to start the program does not get one that is replaced.
    let top = wanted.iter().map(|(fd, _)| *fd).max().unwrap_or(0);
    let mut fillers = Vec::new();
    loop {
        let f = null_file()?;
        if f.as_raw_fd() > top {
            break;
        }
        fillers.push(f);
    }
    // SAFETY: dup2 and close are async-signal-safe.
    unsafe {
        command.pre_exec(move || {
            let _ = &fillers;
            for (fd, file) in &wanted {
                match file {
                    Some(f) if libc::dup2(f.as_raw_fd(), *fd) < 0 => {
                        return Err(io::Error::last_os_error())
                    }
                    Some(_) => {}
                    None => {
                        libc::close(*fd);
                    }
                }
            }
            Ok(())
        });
    }
    Ok(())
}

// ---- resource limits for `ulimit` -------------------------------------------

macro_rules! resource {
    ($flag:expr) => {
        match $flag {
            'c' => libc::RLIMIT_CORE,
            'd' => libc::RLIMIT_DATA,
            'f' => libc::RLIMIT_FSIZE,
            'l' => libc::RLIMIT_MEMLOCK,
            'm' => libc::RLIMIT_RSS,
            'n' => libc::RLIMIT_NOFILE,
            's' => libc::RLIMIT_STACK,
            't' => libc::RLIMIT_CPU,
            'u' => libc::RLIMIT_NPROC,
            'v' => libc::RLIMIT_AS,
            _ => return None,
        }
    };
}

/// The soft and hard limit of the resource `ulimit` calls `-flag`, with
/// `u64::MAX` for none.
pub fn resource_limit(flag: char) -> Option<(u64, u64)> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit fills the struct it is given.
    if unsafe { libc::getrlimit(resource!(flag), &mut limit) } != 0 {
        return None;
    }
    let value = |v: libc::rlim_t| {
        if v == libc::RLIM_INFINITY {
            u64::MAX
        } else {
            #[allow(clippy::useless_conversion)]
            u64::from(v)
        }
    };
    Some((value(limit.rlim_cur), value(limit.rlim_max)))
}

pub fn set_resource_limit(flag: char, soft: u64, hard: u64) -> io::Result<()> {
    let value = |v: u64| {
        if v == u64::MAX {
            libc::RLIM_INFINITY
        } else {
            v as libc::rlim_t
        }
    };
    let limit = libc::rlimit {
        rlim_cur: value(soft),
        rlim_max: value(hard),
    };
    let set = || -> Option<c_int> {
        // SAFETY: setrlimit reads one struct.
        Some(unsafe { libc::setrlimit(resource!(flag), &limit) })
    };
    match set() {
        Some(0) => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

// ---- signals for `trap` -----------------------------------------------------

const TRAPPED: &[(&str, c_int)] = &[
    ("HUP", libc::SIGHUP),
    ("INT", libc::SIGINT),
    ("QUIT", libc::SIGQUIT),
    ("USR1", libc::SIGUSR1),
    ("USR2", libc::SIGUSR2),
    ("PIPE", libc::SIGPIPE),
    ("ALRM", libc::SIGALRM),
    ("TERM", libc::SIGTERM),
    ("CHLD", libc::SIGCHLD),
    ("CONT", libc::SIGCONT),
    ("TSTP", libc::SIGTSTP),
    ("TTIN", libc::SIGTTIN),
    ("TTOU", libc::SIGTTOU),
    ("WINCH", libc::SIGWINCH),
];

/// One bit per caught signal that has arrived.
static PENDING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

extern "C" fn note_signal(signal: c_int) {
    PENDING.fetch_or(1 << (signal & 31), Ordering::Relaxed);
}

/// What each signal did before a trap first changed it.
static BEFORE: std::sync::Mutex<Vec<(c_int, libc::sighandler_t)>> =
    std::sync::Mutex::new(Vec::new());

fn set_disposition(name: &str, handler: libc::sighandler_t) -> bool {
    let Some((_, signal)) = TRAPPED.iter().find(|(n, _)| *n == name) else {
        return false;
    };
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the handler only touches an atomic.
    let old = unsafe { libc::signal(*signal, handler) };
    if old != libc::SIG_ERR && !before.iter().any(|(s, _)| s == signal) {
        before.push((*signal, old));
    }
    old != libc::SIG_ERR
}

/// Note the signal for `take_signal` instead of dying of it.
pub fn catch_signal(name: &str) -> bool {
    let handler: extern "C" fn(c_int) = note_signal;
    set_disposition(name, handler as libc::sighandler_t)
}

pub fn ignore_signal(name: &str) -> bool {
    set_disposition(name, libc::SIG_IGN)
}

/// Give a signal back what it did before any trap. One that no trap changed
/// stays as it is, such as `HUP` ignored by `nohup`.
pub fn release_signal(name: &str) {
    let Some((_, signal)) = TRAPPED.iter().find(|(n, _)| *n == name) else {
        return;
    };
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = before.iter().position(|(s, _)| s == signal) {
        let (_, old) = before.remove(at);
        // SAFETY: restoring a disposition that signal() returned.
        unsafe { libc::signal(*signal, old) };
    }
}

pub fn signal_number(name: &str) -> Option<i32> {
    TRAPPED.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// The name of a caught signal that has arrived, which stays for `take_signal`.
pub fn signal_waiting() -> Option<&'static str> {
    let pending = PENDING.load(Ordering::Relaxed);
    TRAPPED
        .iter()
        .find(|(_, signal)| pending & (1 << (signal & 31)) != 0)
        .map(|(name, _)| *name)
}

/// Stop this process until another one continues it.
pub fn suspend(force: bool) -> io::Result<()> {
    // SAFETY: plain calls about this process.
    unsafe {
        // The first process of a terminal has nobody to continue it.
        if !force && libc::getsid(0) == libc::getpid() {
            return Err(io::Error::other(
                "this is a login shell, which nothing would continue",
            ));
        }
        if libc::kill(libc::getpid(), libc::SIGSTOP) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// A caught signal that has arrived: its name and number.
pub fn take_signal() -> Option<(&'static str, i32)> {
    if PENDING.load(Ordering::Relaxed) == 0 {
        return None;
    }
    TRAPPED.iter().find_map(|(name, signal)| {
        let bit = 1 << (signal & 31);
        (PENDING.fetch_and(!bit, Ordering::Relaxed) & bit != 0).then_some((*name, *signal))
    })
}

/// Replace this process with `command`. Returns only if that fails.
pub fn replace_process(mut command: Command) -> io::Result<()> {
    Err(command.exec())
}

/// CPU seconds `(user, system)` used by children that have ended.
pub fn children_times() -> (f64, f64) {
    cpu_times(true)
}

/// CPU seconds `(user, system)` used by this process.
pub fn own_times() -> (f64, f64) {
    cpu_times(false)
}

fn cpu_times(children: bool) -> (f64, f64) {
    // SAFETY: getrusage fills the struct it is given.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        let whose = if children {
            libc::RUSAGE_CHILDREN
        } else {
            libc::RUSAGE_SELF
        };
        if libc::getrusage(whose, &mut usage) != 0 {
            return (0.0, 0.0);
        }
        let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        (seconds(usage.ru_utime), seconds(usage.ru_stime))
    }
}

/// Ask a child process to end.
pub fn terminate(child: &mut std::process::Child) {
    // Not yet waited for, so the id still belongs to this child.
    if matches!(child.try_wait(), Ok(None)) {
        unsafe {
            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
        }
    }
}

/// Let a helper process outlive a Ctrl-C meant for the command it serves. It
/// inherits the shell's own disposition, which ignores it when interactive.
pub fn keep_through_ctrl_c(_command: &mut Command) {}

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

/// Is this an executable file? (`meta` is the metadata of `path`.)
pub fn is_executable(_path: &Path, meta: &Metadata) -> bool {
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

/// Permission bits as shown by `files` (octal on Unix).
pub fn mode_display(meta: &Metadata) -> String {
    format!("{:03o}", meta.permissions().mode() & 0o777)
}

/// One-time terminal setup at startup (nothing to do on Unix).
pub fn init_terminal() {}

/// Set Unix permission bits.
pub fn set_file_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// Create a symbolic link at `link` pointing to `target`.
pub fn symlink(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

fn access(path: &Path, mode: c_int) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a NUL-terminated string that outlives the call.
    unsafe { libc::access(path.as_ptr(), mode) == 0 }
}

/// May this process read the file? (`test -r`)
pub fn can_read(path: &Path) -> bool {
    access(path, libc::R_OK)
}

/// May this process write the file? (`test -w`)
pub fn can_write(path: &Path) -> bool {
    access(path, libc::W_OK)
}

pub fn is_fifo(meta: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    meta.file_type().is_fifo()
}

pub fn is_socket(meta: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    meta.file_type().is_socket()
}

/// The tests of a file that only Unix knows: `b` and `c` for devices, `g`, `u`
/// and `k` for mode bits, `G` for the group of this process.
pub fn file_test(test: char, meta: &Metadata) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    match test {
        'b' => meta.file_type().is_block_device(),
        'c' => meta.file_type().is_char_device(),
        'g' => meta.mode() & 0o2000 != 0,
        'u' => meta.mode() & 0o4000 != 0,
        'k' => meta.mode() & 0o1000 != 0,
        // SAFETY: getegid has no preconditions and cannot fail.
        'G' => meta.gid() == unsafe { libc::getegid() },
        _ => false,
    }
}

/// Start a program under another name (`exec -a`).
pub fn set_arg0(command: &mut Command, name: &str) {
    command.arg0(name);
}

/// Are these two names for the same file? (`test -ef`)
pub fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// The user and parent process ids behind `$UID` and `$PPID`.
pub fn process_owner() -> Option<u32> {
    // SAFETY: getuid has no preconditions and cannot fail.
    Some(unsafe { libc::getuid() })
}

pub fn parent_id() -> Option<u32> {
    Some(std::os::unix::process::parent_id())
}

// ---- paths and environment --------------------------------------------------

/// The user's home directory.
/// Whether `path` belongs to the user this process runs as.
pub fn owned_by_me(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    std::fs::metadata(path).is_ok_and(|m| m.uid() == me)
}

/// What to open for the target of a redirection: here, the name itself.
pub fn device_path(target: &str) -> &str {
    target
}

/// Login name of the user this process runs as (the uid if it has none).
pub fn user_name() -> String {
    // SAFETY: getpwuid returns null or a pointer to a static record, whose
    // name is copied out before anything else can call it again.
    unsafe {
        let uid = libc::geteuid();
        let record = libc::getpwuid(uid);
        if record.is_null() || (*record).pw_name.is_null() {
            return uid.to_string();
        }
        std::ffi::CStr::from_ptr((*record).pw_name)
            .to_string_lossy()
            .into_owned()
    }
}

/// The home directory of the user called `name`.
pub fn user_home(name: &str) -> Option<std::path::PathBuf> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: getpwnam returns null or a pointer to a static record, whose
    // directory is copied out before anything else can call it again.
    unsafe {
        let record = libc::getpwnam(name.as_ptr());
        if record.is_null() || (*record).pw_dir.is_null() {
            return None;
        }
        let dir = std::ffi::CStr::from_ptr((*record).pw_dir);
        Some(std::ffi::OsStr::from_bytes(dir.to_bytes()).into())
    }
}

pub fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
}

/// The root of the filesystem, used as a last-resort working directory.
pub fn root_dir() -> std::path::PathBuf {
    std::path::PathBuf::from("/")
}

/// Does this command word name a path (so PATH is not searched)?
pub fn is_path_like(word: &str) -> bool {
    word.contains('/')
}

/// File names to try for command `cmd` in PATH directory `dir`, in order.
/// (A Windows backend would also try the PATHEXT extensions here.)
pub fn executable_candidates(dir: &Path, cmd: &str) -> Vec<std::path::PathBuf> {
    vec![dir.join(cmd)]
}

// ---- per-core CPU ticks (macOS) ------------------------------------------------

/// Cumulative scheduler ticks per logical CPU as `[user, system, idle, nice]`,
/// read with Mach `host_processor_info`. Only macOS has this; elsewhere `None`.
#[cfg(target_os = "macos")]
pub fn cpu_ticks_per_core() -> Option<Vec<[u64; 4]>> {
    unsafe {
        let mut count: libc::natural_t = 0;
        let mut info: libc::processor_info_array_t = std::ptr::null_mut();
        let mut info_count: libc::mach_msg_type_number_t = 0;
        #[allow(deprecated)]
        let host = libc::mach_host_self();
        let rc = libc::host_processor_info(
            host,
            libc::PROCESSOR_CPU_LOAD_INFO,
            &mut count,
            &mut info,
            &mut info_count,
        );
        if rc != 0 || info.is_null() {
            return None;
        }
        let states = libc::CPU_STATE_MAX as usize;
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let base = i * states;
            if base + states > info_count as usize {
                break;
            }
            let t = |s: libc::c_int| *info.add(base + s as usize) as u32 as u64;
            out.push([
                t(libc::CPU_STATE_USER),
                t(libc::CPU_STATE_SYSTEM),
                t(libc::CPU_STATE_IDLE),
                t(libc::CPU_STATE_NICE),
            ]);
        }
        #[allow(deprecated)]
        libc::vm_deallocate(
            libc::mach_task_self(),
            info as libc::vm_address_t,
            info_count as libc::vm_size_t * std::mem::size_of::<libc::integer_t>(),
        );
        Some(out)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn cpu_ticks_per_core() -> Option<Vec<[u64; 4]>> {
    None
}
