//! Windows backend for the platform layer.
//!
//! Only a handful of kernel32 functions are needed, so they are declared
//! here directly instead of pulling in a bindings crate.

use std::ffi::c_void;
use std::fs::{self, File, Metadata};
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use super::Ready;

type Handle = *mut c_void;
type Bool = i32;
type Dword = u32;

const STD_INPUT_HANDLE: Dword = -10i32 as Dword;
const STD_OUTPUT_HANDLE: Dword = -11i32 as Dword;

const ENABLE_PROCESSED_INPUT: Dword = 0x0001;
const ENABLE_LINE_INPUT: Dword = 0x0002;
const ENABLE_ECHO_INPUT: Dword = 0x0004;
const ENABLE_VIRTUAL_TERMINAL_INPUT: Dword = 0x0200;
const ENABLE_PROCESSED_OUTPUT: Dword = 0x0001;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: Dword = 0x0004;

const CTRL_C_EVENT: Dword = 0;
const CTRL_BREAK_EVENT: Dword = 1;
const CP_UTF8: u32 = 65001;

type HandlerRoutine = unsafe extern "system" fn(Dword) -> Bool;

#[link(name = "kernel32")]
extern "system" {
    fn GetStdHandle(which: Dword) -> Handle;
    fn GetConsoleMode(h: Handle, mode: *mut Dword) -> Bool;
    fn SetConsoleMode(h: Handle, mode: Dword) -> Bool;
    fn SetConsoleCtrlHandler(handler: Option<HandlerRoutine>, add: Bool) -> Bool;
    fn SetConsoleOutputCP(cp: u32) -> Bool;
    fn SetConsoleCP(cp: u32) -> Bool;
    fn FlushConsoleInputBuffer(h: Handle) -> Bool;
    fn GetCurrentProcess() -> Handle;
    fn GetProcessTimes(
        process: Handle,
        created: *mut [u32; 2],
        ended: *mut [u32; 2],
        kernel: *mut [u32; 2],
        user: *mut [u32; 2],
    ) -> Bool;
    fn GetFileType(h: Handle) -> Dword;
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: *mut c_void,
        size: Dword,
        read: *mut Dword,
        available: *mut Dword,
        left: *mut Dword,
    ) -> Bool;
    fn WaitForSingleObject(h: Handle, milliseconds: Dword) -> Dword;
    fn CreatePipe(read: *mut Handle, write: *mut Handle, attrs: *mut c_void, size: Dword) -> Bool;
}

/// `struct tm` of the C runtime.
#[repr(C)]
#[derive(Default)]
struct Tm([i32; 9]);

extern "C" {
    fn _localtime64_s(time: *mut Tm, seconds: *const i64) -> i32;
    fn strftime(text: *mut u8, size: usize, format: *const u8, time: *const Tm) -> usize;
}

// ---- pipes and standard streams ---------------------------------------------

/// Create an anonymous pipe: `(read end, write end)`. The handles are not
/// inheritable; the standard library makes a handle inheritable when it is
/// passed to a child through `Stdio`.
pub fn pipe_pair() -> io::Result<(File, File)> {
    let mut r: Handle = std::ptr::null_mut();
    let mut w: Handle = std::ptr::null_mut();
    let ok = unsafe { CreatePipe(&mut r, &mut w, std::ptr::null_mut(), 0) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        Ok((
            File::from_raw_handle(r as RawHandle),
            File::from_raw_handle(w as RawHandle),
        ))
    }
}

/// A `Stdio` that refers to this process's real stdout (used for `2>&1`
/// when stdout itself is not redirected).
pub fn stdout_stdio() -> io::Result<Stdio> {
    Ok(Stdio::from(io::stdout().as_handle().try_clone_to_owned()?))
}

/// The process's stderr as a `Stdio` for a child's stdout.
pub fn stderr_stdio() -> io::Result<Stdio> {
    Ok(Stdio::from(io::stderr().as_handle().try_clone_to_owned()?))
}

// ---- terminal ---------------------------------------------------------------

fn get_mode(h: Handle) -> Option<Dword> {
    let mut m: Dword = 0;
    if unsafe { GetConsoleMode(h, &mut m) } != 0 {
        Some(m)
    } else {
        None
    }
}

/// One-time terminal setup: UTF-8 code page and ANSI escape processing for
/// colored output.
pub fn init_terminal() {
    unsafe {
        SetConsoleOutputCP(CP_UTF8);
        SetConsoleCP(CP_UTF8);
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if let Some(m) = get_mode(out) {
            SetConsoleMode(
                out,
                m | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            );
        }
    }
}

/// Puts the console into raw VT mode and restores the previous modes on drop.
pub struct RawModeGuard {
    stdin: Handle,
    stdout: Handle,
    orig_in: Dword,
    orig_out: Option<Dword>,
}

impl RawModeGuard {
    pub fn enter() -> io::Result<Self> {
        unsafe {
            let stdin = GetStdHandle(STD_INPUT_HANDLE);
            let stdout = GetStdHandle(STD_OUTPUT_HANDLE);
            let orig_in = get_mode(stdin).ok_or_else(io::Error::last_os_error)?;
            let raw_in = (orig_in
                & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
                | ENABLE_VIRTUAL_TERMINAL_INPUT;
            if SetConsoleMode(stdin, raw_in) == 0 {
                return Err(io::Error::last_os_error());
            }
            let orig_out = get_mode(stdout);
            if let Some(m) = orig_out {
                SetConsoleMode(
                    stdout,
                    m | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
                );
            }
            Ok(Self {
                stdin,
                stdout,
                orig_in,
                orig_out,
            })
        }
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        unsafe {
            SetConsoleMode(self.stdin, self.orig_in);
            if let Some(m) = self.orig_out {
                SetConsoleMode(self.stdout, m);
            }
        }
    }
}

/// How the console behaves while `read` waits for keys.
pub struct TypingMode {
    console: Handle,
    orig: Dword,
    by_key: bool,
    echo: bool,
}

impl TypingMode {
    /// Show what is typed or not, and hand over whole lines or single keys.
    pub fn enter(console: &File, echo: bool, by_key: bool) -> Option<Self> {
        if echo && !by_key {
            return None;
        }
        let console = console.as_raw_handle() as Handle;
        let orig = get_mode(console)?;
        let mut mode = orig & !ENABLE_ECHO_INPUT;
        if by_key {
            mode &= !ENABLE_LINE_INPUT;
        }
        // SAFETY: a console handle that is open.
        unsafe { SetConsoleMode(console, mode) };
        Some(Self {
            console,
            orig,
            by_key,
            echo,
        })
    }

    /// The character that a key stands for. The console shows nothing by
    /// itself while it hands over single keys.
    pub fn typed(&self, c: char) -> char {
        let c = if self.by_key && c == '\r' { '\n' } else { c };
        if self.by_key && self.echo {
            use io::Write;
            let _ = write!(io::stdout(), "{c}");
            let _ = io::stdout().flush();
        }
        c
    }

    /// Put the console back. Ctrl-C ends the shell without help.
    pub fn leave(self) -> bool {
        false
    }
}

impl Drop for TypingMode {
    fn drop(&mut self) {
        // SAFETY: the mode was read from this console.
        unsafe { SetConsoleMode(self.console, self.orig) };
    }
}

pub fn end_by_interrupt() {}

/// Wait until `file` has something to read or is at its end, for as long as
/// it takes with no `limit`.
pub fn wait_readable(file: &File, limit: Option<Duration>) -> io::Result<Ready> {
    const FILE_TYPE_CHAR: Dword = 2;
    const FILE_TYPE_PIPE: Dword = 3;
    let Some(limit) = limit else {
        return Ok(Ready::Yes);
    };
    let handle = file.as_raw_handle() as Handle;
    // SAFETY: `file` keeps the handle open.
    match unsafe { GetFileType(handle) } {
        FILE_TYPE_CHAR => {
            let time = limit.as_millis().min(u128::from(u32::MAX - 1)) as Dword;
            // SAFETY: as above.
            let signaled = unsafe { WaitForSingleObject(handle, time) } == 0;
            Ok(if signaled { Ready::Yes } else { Ready::No })
        }
        FILE_TYPE_PIPE => {
            let end = std::time::Instant::now() + limit;
            loop {
                let mut available = 0;
                let null = std::ptr::null_mut();
                // SAFETY: only `available` is written.
                let open = unsafe {
                    PeekNamedPipe(handle, null, 0, null.cast(), &mut available, null.cast())
                };
                // A pipe whose writer is gone is at its end.
                if open == 0 || available > 0 {
                    return Ok(Ready::Yes);
                }
                if std::time::Instant::now() >= end {
                    return Ok(Ready::No);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        _ => Ok(Ready::Yes),
    }
}

/// The local time `seconds` after 1970, written as `strftime` does.
pub fn format_time(format: &str, seconds: i64) -> String {
    // The runtime ends the program at a letter it does not know.
    const KNOWN: &str = "aAbBcCdDeFgGhHIjmMnprRStTuUVwWxXyYzZ%";
    let mut safe = String::new();
    let mut chars = format.chars().filter(|c| *c != '\0').peekable();
    while let Some(c) = chars.next() {
        safe.push(c);
        if c == '%' {
            match chars.peek() {
                Some(next) if KNOWN.contains(*next) => safe.extend(chars.next()),
                _ => safe.push('%'),
            }
        }
    }
    safe.push('\0');
    let mut time = Tm::default();
    let mut text = vec![0u8; 256 + 64 * safe.len()];
    // SAFETY: the runtime fills `time`, and writes at most as much as the
    // buffer holds; the format ends in a 0.
    let len = unsafe {
        if _localtime64_s(&mut time, &seconds) != 0 {
            return String::new();
        }
        strftime(text.as_mut_ptr(), text.len(), safe.as_ptr(), &time)
    };
    text.truncate(len);
    String::from_utf8_lossy(&text).into_owned()
}

// ---- signals and processes --------------------------------------------------

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// Note Ctrl-C from now on, while a line typed at the prompt runs.
pub fn watch_interrupt() {
    INTERRUPTED.store(false, Ordering::Relaxed);
    WATCHING.store(true, Ordering::Relaxed);
}

/// Was Ctrl-C pressed since `watch_interrupt`?
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

/// Ctrl-C reaches the shell itself too, so there is nothing to do.
pub fn mark_interrupted() {}

/// End `watch_interrupt`.
pub fn unwatch_interrupt(_trapped: bool) {
    INTERRUPTED.store(false, Ordering::Relaxed);
    WATCHING.store(false, Ordering::Relaxed);
}

/// The two console events that `trap` knows, by the names of the signals that
/// the same keys send elsewhere.
const EVENTS: [(&str, i32, Dword); 2] = [("INT", 2, CTRL_C_EVENT), ("QUIT", 3, CTRL_BREAK_EVENT)];

/// Bits by event: caught by a trap, ignored by one, and arrived.
static CAUGHT: AtomicU32 = AtomicU32::new(0);
static IGNORED: AtomicU32 = AtomicU32::new(0);
static PENDING: AtomicU32 = AtomicU32::new(0);
/// The shell is interactive, and neither key ends it.
static STAYS: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn ctrl_handler(event: Dword) -> Bool {
    if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
        return 0;
    }
    if CAUGHT.load(Ordering::Relaxed) & (1 << event) != 0 {
        PENDING.fetch_or(1 << event, Ordering::Relaxed);
        return 1;
    }
    if IGNORED.load(Ordering::Relaxed) & (1 << event) != 0 {
        return 1;
    }
    // Swallow Ctrl-C / Ctrl-Break in the shell itself; the foreground child
    // sharing the console still receives the event and terminates.
    if WATCHING.load(Ordering::Relaxed) {
        INTERRUPTED.store(true, Ordering::Relaxed);
    }
    STAYS.load(Ordering::Relaxed) as Bool
}

/// Forget keys that were typed but not read yet.
pub fn discard_typed_input() {
    unsafe {
        FlushConsoleInputBuffer(GetStdHandle(STD_INPUT_HANDLE));
    }
}

/// Keep Ctrl-C from terminating the shell.
pub fn ignore_sigint_in_shell() {
    STAYS.store(true, Ordering::Relaxed);
    handle_events();
}

fn handle_events() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: the handler only touches atomics.
        unsafe { SetConsoleCtrlHandler(Some(ctrl_handler), 1) };
    });
}

/// Children keep the default Ctrl-C behaviour (a console handler is not
/// inherited), so nothing to do.
pub fn restore_sigint_in_child(_command: &mut Command) {}

/// End a child process.
pub fn terminate(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// Let a helper process outlive a Ctrl-C meant for the command it serves.
pub fn keep_through_ctrl_c(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP);
}

/// Shell-style exit code.
pub fn exit_status_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

// ---- file permissions and symlinks -----------------------------------------

/// Windows has no Unix permission bits.
pub fn file_mode(_meta: &Metadata) -> Option<u32> {
    None
}

/// Is this an executable file? Decided by extension against `PATHEXT`.
pub fn is_executable(path: &Path, meta: &Metadata) -> bool {
    if !meta.is_file() {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext = format!(".{}", ext.to_ascii_lowercase());
    pathext().iter().any(|e| e.eq_ignore_ascii_case(&ext))
}

/// `rw` or `r-` depending on the read-only attribute.
pub fn mode_display(meta: &Metadata) -> String {
    if meta.permissions().readonly() {
        "r-"
    } else {
        "rw"
    }
    .to_string()
}

/// Apply the read-only attribute from Unix-style mode bits.
pub fn set_file_mode(path: &Path, mode: u32) -> io::Result<()> {
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_readonly(mode & 0o200 == 0);
    fs::set_permissions(path, perms)
}

/// Create a symbolic link at `link` pointing to `target` (needs Developer
/// Mode or an elevated prompt).
pub fn symlink(target: &str, link: &Path) -> io::Result<()> {
    let resolved = link
        .parent()
        .map(|p| p.join(target))
        .unwrap_or_else(|| PathBuf::from(target));
    if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

// ---- paths and environment --------------------------------------------------

/// Profile directories are already private to their user on Windows.
pub fn owned_by_me(_path: &Path) -> bool {
    true
}

/// What to open for the target of a redirection. Scripts write `/dev/null`,
/// which is called `NUL` here.
pub fn device_path(target: &str) -> &str {
    if target == "/dev/null" {
        "NUL"
    } else {
        target
    }
}

pub fn user_name() -> String {
    std::env::var("USERNAME").unwrap_or_else(|_| "unknown".to_string())
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// The root of the current drive.
pub fn root_dir() -> PathBuf {
    std::env::current_dir()
        .ok()
        .and_then(|d| d.ancestors().last().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

pub fn is_path_like(word: &str) -> bool {
    word.contains('/') || word.contains('\\')
}

fn pathext() -> Vec<String> {
    match std::env::var("PATHEXT") {
        Ok(v) if !v.is_empty() => v
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect(),
        _ => vec![".com".into(), ".exe".into(), ".bat".into(), ".cmd".into()],
    }
}

/// File names to try for command `cmd` in PATH directory `dir`: the name as
/// given, then with each `PATHEXT` extension appended.
pub fn executable_candidates(dir: &Path, cmd: &str) -> Vec<PathBuf> {
    let mut v = vec![dir.join(cmd)];
    if Path::new(cmd).extension().is_none() {
        for ext in pathext() {
            v.push(dir.join(format!("{cmd}{ext}")));
        }
    }
    v
}

/// Per-core scheduler ticks are only read on macOS (see `unix.rs`).
pub fn cpu_ticks_per_core() -> Option<Vec<[u64; 4]>> {
    None
}

/// May this process read the file? (`test -r`)
pub fn can_read(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

/// May this process write the file? (`test -w`)
pub fn can_write(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| !m.permissions().readonly())
}

/// Windows has none of these modes and kinds of files.
pub fn file_test(_test: char, _meta: &Metadata) -> bool {
    false
}

/// Programs find their own name on Windows.
pub fn set_arg0(_command: &mut Command, _name: &str) {}

pub fn is_fifo(_meta: &Metadata) -> bool {
    false
}

pub fn is_socket(_meta: &Metadata) -> bool {
    false
}

/// Are these two names for the same file? (`test -ef`)
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Windows has no numeric user id, so `$UID` and `$PPID` stay unset.
pub fn process_owner() -> Option<u32> {
    None
}

pub fn parent_id() -> Option<u32> {
    None
}

// Windows has no job control: Ctrl+Z does not stop programs.

pub const STOPPED_STATUS: i32 = 148;

pub fn start_job_control() {}

pub fn stop_job_control() {}

/// Can the shell make a copy of itself? See `crate::copy` for what is done
/// instead.
pub const CAN_FORK: bool = false;

/// CPU time of the programs that have ended, in units of 100 ns: user, system.
static ENDED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Wait until a program has ended, and count the CPU time it used.
pub fn wait_for(child: &mut Child) -> io::Result<ExitStatus> {
    let status = child.wait()?;
    count_times(child);
    Ok(status)
}

fn count_times(child: &Child) {
    let times = process_times(child.as_raw_handle() as Handle);
    for (total, time) in ENDED.iter().zip(times) {
        total.fetch_add(time, Ordering::Relaxed);
    }
}

/// CPU time of a process, in units of 100 ns: user, system.
fn process_times(process: Handle) -> [u64; 2] {
    let (mut created, mut ended, mut kernel, mut user) =
        ([0u32; 2], [0u32; 2], [0u32; 2], [0u32; 2]);
    // SAFETY: each pointer is to a FILETIME, which is two 32-bit halves.
    let ok = unsafe { GetProcessTimes(process, &mut created, &mut ended, &mut kernel, &mut user) };
    let number = |t: [u32; 2]| u64::from(t[0]) | u64::from(t[1]) << 32;
    if ok == 0 {
        [0, 0]
    } else {
        [number(user), number(kernel)]
    }
}

fn seconds(times: [u64; 2]) -> (f64, f64) {
    (times[0] as f64 / 1e7, times[1] as f64 / 1e7)
}

pub fn job_control() -> bool {
    false
}

#[derive(Debug, Clone, Copy)]
pub enum Place {
    Here,
    Background,
    Foreground(Option<u32>),
}

pub fn place(_command: &mut Command, _place: Place) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    Running,
    Stopped,
    Exited(i32),
}

pub fn wait_member(_pid: u32, child: Option<&mut Child>, block: bool) -> Waited {
    let Some(child) = child else {
        return Waited::Exited(127);
    };
    let ended = if block {
        child.wait().map(Some)
    } else {
        child.try_wait()
    };
    match ended {
        Ok(None) => Waited::Running,
        Ok(Some(status)) => {
            count_times(child);
            Waited::Exited(exit_status_code(status))
        }
        Err(_) => Waited::Exited(127),
    }
}

pub fn continue_group(_group: u32) {}

#[derive(Clone, Copy)]
pub struct TerminalModes;

pub fn give_terminal_to(_group: u32, _modes: Option<&TerminalModes>) {}

pub fn take_terminal(_repair: bool) -> Option<TerminalModes> {
    None
}

/// Windows cannot copy a process; the job runs in the foreground instead.
pub fn fork_job(_control: bool) -> std::io::Result<Option<u32>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

pub fn exit_now(code: i32) -> ! {
    std::process::exit(code)
}

pub struct TerminalLoan;

pub fn lend_terminal(_pid: u32) -> Option<TerminalLoan> {
    None
}

/// A file that swallows what is written and has nothing to read.
pub fn null_file() -> io::Result<File> {
    fs::OpenOptions::new().read(true).write(true).open("NUL")
}

/// The process's own standard input (0), output (1) or error (2).
pub fn standard_file(fd: u32) -> io::Result<File> {
    let handle = match fd {
        0 => io::stdin().as_handle().try_clone_to_owned()?,
        1 => io::stdout().as_handle().try_clone_to_owned()?,
        _ => io::stderr().as_handle().try_clone_to_owned()?,
    };
    Ok(File::from(handle))
}

pub fn inherited(_fd: u32) -> Option<File> {
    None
}

/// Programs on Windows have no descriptors by number, so only the shell's own
/// commands see those from 3 on.
pub fn pass_descriptors(
    _command: &mut Command,
    _descriptors: Vec<(u32, Option<File>)>,
) -> io::Result<()> {
    Ok(())
}

/// Windows has no file mode mask.
pub fn umask(_mode: Option<u32>) -> Option<u32> {
    None
}

fn event_bit(name: &str) -> Option<u32> {
    let (_, _, event) = EVENTS.iter().find(|(n, _, _)| *n == name)?;
    Some(1 << event)
}

/// `trap` handles Ctrl-C (`INT`) and Ctrl-Break (`QUIT`) on Windows.
pub fn catch_signal(name: &str) -> bool {
    let Some(bit) = event_bit(name) else {
        return false;
    };
    IGNORED.fetch_and(!bit, Ordering::Relaxed);
    CAUGHT.fetch_or(bit, Ordering::Relaxed);
    handle_events();
    true
}

pub fn ignore_signal(name: &str) -> bool {
    let Some(bit) = event_bit(name) else {
        return false;
    };
    CAUGHT.fetch_and(!bit, Ordering::Relaxed);
    IGNORED.fetch_or(bit, Ordering::Relaxed);
    handle_events();
    true
}

pub fn release_signal(name: &str) {
    if let Some(bit) = event_bit(name) {
        CAUGHT.fetch_and(!bit, Ordering::Relaxed);
        IGNORED.fetch_and(!bit, Ordering::Relaxed);
    }
}

pub fn signal_number(name: &str) -> Option<i32> {
    let (_, number, _) = EVENTS.iter().find(|(n, _, _)| *n == name)?;
    Some(*number)
}

pub fn signal_waiting() -> Option<&'static str> {
    let pending = PENDING.load(Ordering::Relaxed);
    let found = EVENTS.iter().find(|(_, _, e)| pending & (1 << e) != 0);
    found.map(|(name, _, _)| *name)
}

pub fn take_signal() -> Option<(&'static str, i32)> {
    let (name, number, event) = EVENTS
        .iter()
        .find(|(_, _, e)| PENDING.load(Ordering::Relaxed) & (1 << e) != 0)?;
    PENDING.fetch_and(!(1 << event), Ordering::Relaxed);
    Some((name, *number))
}

pub fn suspend(_force: bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "not supported on Windows",
    ))
}

/// CPU seconds `(user, system)` used by this process.
pub fn own_times() -> (f64, f64) {
    // SAFETY: gives a constant that stands for this process.
    seconds(process_times(unsafe { GetCurrentProcess() }))
}

/// Windows cannot replace a process: run the program and leave with its status.
pub fn replace_process(mut command: Command) -> io::Result<()> {
    let status = command.status()?;
    std::process::exit(exit_status_code(status))
}

/// CPU seconds `(user, system)` used by the programs that have ended.
pub fn children_times() -> (f64, f64) {
    seconds([
        ENDED[0].load(Ordering::Relaxed),
        ENDED[1].load(Ordering::Relaxed),
    ])
}

fn no_substitution() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "not supported on Windows")
}

pub fn substitution_pipe(_reads: bool) -> io::Result<(File, File)> {
    Err(no_substitution())
}

pub fn fd_path(_file: &File) -> String {
    String::new()
}

pub fn fork_plain() -> io::Result<Option<u32>> {
    Err(no_substitution())
}

pub fn resource_limit(_flag: char) -> Option<(u64, u64)> {
    None
}

pub fn set_resource_limit(_flag: char, _soft: u64, _hard: u64) -> io::Result<()> {
    Err(no_substitution())
}

pub fn user_home(_name: &str) -> Option<std::path::PathBuf> {
    None
}
