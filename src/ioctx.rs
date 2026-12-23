//! The shell's logical stdin / stdout / stderr.
//!
//! Builtins and the evaluator never touch file descriptors 0, 1 and 2 to
//! implement redirection. Instead they write through this module, which
//! routes output to wherever the current scope says: the real terminal, a
//! file, or an in-memory buffer (used for `$(...)` and for builtin stages of
//! a pipeline). External processes get the equivalent `Stdio` handles built
//! by `exec.rs`. This keeps the evaluator free of POSIX `dup2` tricks, which
//! is what a native Windows port needs.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read, Write};

/// Where logical stdout goes.
pub enum Sink {
    Real,
    File(File),
    Buffer(Vec<u8>),
}

/// Where logical stderr goes.
pub enum ErrSink {
    Real,
    File(File),
    /// Follow whatever stdout currently is (`2>&1`).
    ToStdout,
}

/// Where logical stdin comes from.
pub enum Source {
    Real,
    Reader(Box<dyn Read + Send>),
}

struct Layer {
    out: Option<Sink>,
    err: Option<ErrSink>,
    stdin: Option<Source>,
}

thread_local! {
    // Innermost scope last. A stream not overridden by a layer is taken from
    // the layer below it, and finally from the real process streams.
    static STACK: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
}

/// Overrides the logical streams until finished or dropped. `None` keeps the
/// stream of the enclosing scope.
pub struct Scope {
    depth: usize,
}

impl Scope {
    pub fn push(out: Option<Sink>, err: Option<ErrSink>, stdin: Option<Source>) -> Scope {
        let depth = STACK.with(|s| {
            let mut s = s.borrow_mut();
            s.push(Layer { out, err, stdin });
            s.len()
        });
        Scope { depth }
    }

    /// Leave the scope and return anything buffered in it.
    pub fn finish(self) -> Vec<u8> {
        let mut me = self;
        me.pop()
    }

    fn pop(&mut self) -> Vec<u8> {
        if self.depth == 0 {
            return Vec::new();
        }
        flush();
        let depth = std::mem::replace(&mut self.depth, 0);
        STACK.with(|s| {
            let mut s = s.borrow_mut();
            s.truncate(depth);
            match s.pop().and_then(|l| l.out) {
                Some(Sink::Buffer(b)) => b,
                _ => Vec::new(),
            }
        })
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.pop();
    }
}

/// How the current scope routes stdout, for building the `Stdio` of an
/// external process.
pub enum OutKind {
    Real,
    File(File),
    Buffer,
}

pub fn current_out() -> OutKind {
    STACK.with(|s| {
        for l in s.borrow().iter().rev() {
            match &l.out {
                Some(Sink::File(f)) => {
                    return f.try_clone().map(OutKind::File).unwrap_or(OutKind::Real)
                }
                Some(Sink::Buffer(_)) => return OutKind::Buffer,
                Some(Sink::Real) => return OutKind::Real,
                None => {}
            }
        }
        OutKind::Real
    })
}

pub enum ErrKind {
    Real,
    File(File),
    ToStdout,
}

pub fn current_err() -> ErrKind {
    STACK.with(|s| {
        for l in s.borrow().iter().rev() {
            match &l.err {
                Some(ErrSink::File(f)) => {
                    return f.try_clone().map(ErrKind::File).unwrap_or(ErrKind::Real)
                }
                Some(ErrSink::ToStdout) => return ErrKind::ToStdout,
                Some(ErrSink::Real) => return ErrKind::Real,
                None => {}
            }
        }
        ErrKind::Real
    })
}

/// Take the current logical stdin so it can be handed to a child process;
/// the scope falls back to the real stdin afterwards.
pub fn take_stdin() -> Source {
    STACK.with(|s| {
        for l in s.borrow_mut().iter_mut().rev() {
            if l.stdin.is_some() {
                return l.stdin.replace(Source::Real).unwrap_or(Source::Real);
            }
        }
        Source::Real
    })
}

pub fn write_out(bytes: &[u8]) {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        for l in s.iter_mut().rev() {
            match &mut l.out {
                Some(Sink::File(f)) => {
                    let _ = f.write_all(bytes);
                    return;
                }
                Some(Sink::Buffer(b)) => {
                    b.extend_from_slice(bytes);
                    return;
                }
                Some(Sink::Real) => break,
                None => {}
            }
        }
        let _ = io::stdout().write_all(bytes);
    });
}

pub fn write_err(bytes: &[u8]) {
    let to_stdout = STACK.with(|s| {
        let mut s = s.borrow_mut();
        for l in s.iter_mut().rev() {
            match &mut l.err {
                Some(ErrSink::File(f)) => {
                    let _ = f.write_all(bytes);
                    return false;
                }
                Some(ErrSink::ToStdout) => return true,
                Some(ErrSink::Real) => break,
                None => {}
            }
        }
        let _ = io::stderr().write_all(bytes);
        false
    });
    if to_stdout {
        write_out(bytes);
    }
}

pub fn flush() {
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
}

/// Read one line (including the newline) from logical stdin. Reads
/// byte-by-byte from non-terminal sources so that no data is buffered past the
/// line: every redirect starts at the top of its own file and successive
/// reads continue where the last one stopped.
pub fn read_line(line: &mut String) -> io::Result<usize> {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        for l in s.iter_mut().rev() {
            if let Some(src) = &mut l.stdin {
                return match src {
                    Source::Real => break,
                    Source::Reader(r) => read_line_from(r.as_mut(), line),
                };
            }
        }
        use std::io::BufRead;
        io::stdin().lock().read_line(line)
    })
}

fn read_line_from(r: &mut dyn Read, line: &mut String) -> io::Result<usize> {
    let mut bytes = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match r.read(&mut b) {
            Ok(0) => break,
            Ok(_) => {
                bytes.push(b[0]);
                if b[0] == b'\n' {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    line.push_str(&String::from_utf8_lossy(&bytes));
    Ok(bytes.len())
}

pub fn write_out_fmt(args: std::fmt::Arguments<'_>) {
    write_out(args.to_string().as_bytes());
}

pub fn write_err_fmt(args: std::fmt::Arguments<'_>) {
    write_err(args.to_string().as_bytes());
}

/// `print!` through the logical stdout.
#[macro_export]
macro_rules! out {
    ($($arg:tt)*) => { $crate::ioctx::write_out_fmt(format_args!($($arg)*)) };
}

/// `println!` through the logical stdout.
#[macro_export]
macro_rules! outln {
    () => { $crate::ioctx::write_out(b"\n") };
    ($($arg:tt)*) => {{
        $crate::ioctx::write_out_fmt(format_args!($($arg)*));
        $crate::ioctx::write_out(b"\n");
    }};
}

/// `eprint!` through the logical stderr.
#[macro_export]
macro_rules! err {
    ($($arg:tt)*) => { $crate::ioctx::write_err_fmt(format_args!($($arg)*)) };
}

/// `eprintln!` through the logical stderr.
#[macro_export]
macro_rules! errln {
    () => { $crate::ioctx::write_err(b"\n") };
    ($($arg:tt)*) => {{
        $crate::ioctx::write_err_fmt(format_args!($($arg)*));
        $crate::ioctx::write_err(b"\n");
    }};
}
