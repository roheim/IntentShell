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
    /// The write end of a pipe to the next pipeline stage.
    Pipe(File),
    Buffer(Vec<u8>),
    /// The stderr of the enclosing scope (`>&2`).
    Stderr,
}

/// Where logical stderr goes.
pub enum ErrSink {
    Real,
    File(File),
    /// This scope's stdout (`2>&1`).
    ToStdout,
    /// The enclosing scope's stdout (`2>&1 > file`).
    ToOuterStdout,
}

/// Where logical stdin comes from. Files and pipes are handed to child
/// processes as they are, so a child only consumes what it reads.
pub enum Source {
    Real,
    File(File),
}

struct Layer {
    out: Option<Sink>,
    err: Option<ErrSink>,
    stdin: Option<Source>,
    /// The reader of this layer's `Sink::Pipe` has gone away.
    closed: bool,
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
            s.push(Layer {
                out,
                err,
                stdin,
                closed: false,
            });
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

/// Where a stream ends up once every scope is taken into account.
#[derive(Clone, Copy)]
enum Slot {
    RealOut,
    RealErr,
    /// The `out` / `err` sink of the layer with this index.
    Out(usize),
    Err(usize),
}

fn resolve(layers: &[Layer], mut want_err: bool) -> Slot {
    // Only layers below `top` are visible.
    let mut top = layers.len();
    loop {
        if want_err {
            match layers[..top].iter().rposition(|l| l.err.is_some()) {
                None => return Slot::RealErr,
                Some(i) => match &layers[i].err {
                    Some(ErrSink::ToStdout) => top = i + 1,
                    Some(ErrSink::ToOuterStdout) => top = i,
                    Some(ErrSink::File(_)) => return Slot::Err(i),
                    _ => return Slot::RealErr,
                },
            }
        } else {
            match layers[..top].iter().rposition(|l| l.out.is_some()) {
                None => return Slot::RealOut,
                Some(i) => match &layers[i].out {
                    Some(Sink::Stderr) => top = i,
                    Some(Sink::Real) | None => return Slot::RealOut,
                    Some(_) => return Slot::Out(i),
                },
            }
        }
        want_err = !want_err;
    }
}

/// The destination of a stream, for building the `Stdio` of an external
/// process.
pub enum Dest {
    Stdout,
    Stderr,
    File(File),
    /// An in-memory buffer; pass the number to `write_buffer`.
    Buffer(usize),
}

fn dest(want_err: bool) -> Dest {
    STACK.with(|s| {
        let s = s.borrow();
        let slot = resolve(&s, want_err);
        let file = match slot {
            Slot::RealOut => return Dest::Stdout,
            Slot::RealErr => return Dest::Stderr,
            Slot::Out(i) => match &s[i].out {
                Some(Sink::File(f) | Sink::Pipe(f)) => f,
                _ => return Dest::Buffer(i),
            },
            Slot::Err(i) => match &s[i].err {
                Some(ErrSink::File(f)) => f,
                _ => return Dest::Stderr,
            },
        };
        match file.try_clone() {
            Ok(f) => Dest::File(f),
            Err(_) if want_err => Dest::Stderr,
            Err(_) => Dest::Stdout,
        }
    })
}

pub fn out_dest() -> Dest {
    dest(false)
}

pub fn err_dest() -> Dest {
    dest(true)
}

/// Append to the buffer that `Dest::Buffer` named.
pub fn write_buffer(index: usize, bytes: &[u8]) {
    STACK.with(|s| {
        if let Some(l) = s.borrow_mut().get_mut(index) {
            if let Some(Sink::Buffer(b)) = &mut l.out {
                b.extend_from_slice(bytes);
            }
        }
    });
}

/// True once the next pipeline stage has stopped reading, so that loops
/// writing to it can stop too.
pub fn pipe_closed() -> bool {
    STACK.with(|s| s.borrow().iter().any(|l| l.closed))
}

/// Note that a child was killed for writing to a pipe nobody reads.
pub fn child_hit_closed_pipe() {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        if let Slot::Out(i) = resolve(&s, false) {
            if matches!(s[i].out, Some(Sink::Pipe(_))) {
                s[i].closed = true;
            }
        }
    });
}

/// The innermost redirected stdin. `Ok(None)` is the process's own stdin.
/// Reading from the returned handle advances the scope's stdin as well.
pub fn stdin_file() -> io::Result<Option<File>> {
    STACK.with(|s| {
        for l in s.borrow().iter().rev() {
            match &l.stdin {
                Some(Source::File(f)) => return f.try_clone().map(Some),
                Some(Source::Real) => return Ok(None),
                None => {}
            }
        }
        Ok(None)
    })
}

pub fn write_out(bytes: &[u8]) {
    write(false, bytes);
}

pub fn write_err(bytes: &[u8]) {
    write(true, bytes);
}

fn write(want_err: bool, bytes: &[u8]) {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        match resolve(&s, want_err) {
            Slot::RealOut => {
                let _ = io::stdout().write_all(bytes);
            }
            Slot::RealErr => {
                let _ = io::stderr().write_all(bytes);
            }
            Slot::Err(i) => {
                if let Some(ErrSink::File(f)) = &mut s[i].err {
                    let _ = f.write_all(bytes);
                }
            }
            Slot::Out(i) => {
                let layer = &mut s[i];
                match &mut layer.out {
                    Some(Sink::File(f)) => {
                        let _ = f.write_all(bytes);
                    }
                    Some(Sink::Pipe(f)) => {
                        if let Err(e) = f.write_all(bytes) {
                            layer.closed |= e.kind() == io::ErrorKind::BrokenPipe;
                        }
                    }
                    Some(Sink::Buffer(b)) => b.extend_from_slice(bytes),
                    _ => {}
                }
            }
        }
    });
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
                    Source::File(f) => read_line_from(f, line),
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
