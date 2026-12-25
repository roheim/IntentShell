//! The shell's logical stdin / stdout / stderr.
//!
//! Builtins and the evaluator never touch file descriptors 0, 1 and 2 to
//! implement redirection. Instead they write through this module, which
//! routes output to wherever the current scope says: the real terminal, a
//! file, or an in-memory buffer (used for `$(...)` and for builtin stages of
//! a pipeline). External processes get the equivalent `Stdio` handles built
//! by `exec.rs`. This keeps the evaluator free of POSIX `dup2` tricks, which
//! is what a native Windows port needs.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{self, Read, Write};

use crate::table::Table;

/// Where logical stdout goes.
pub enum Sink {
    Real,
    File(File),
    /// The write end of a pipe to the next pipeline stage.
    Pipe(File),
    Buffer(Vec<u8>),
    /// A buffer for the next pipeline stage when the shell runs that itself.
    Stage(Handover),
    /// Where another stream goes that is there already (`>&2`).
    At(Slot),
}

/// Output of one pipeline stage for the next: text, or a single table that
/// `where` and `sort-by` can use as it is.
#[derive(Default)]
pub struct Handover {
    bytes: Vec<u8>,
    /// The table, and whether it was asked for as JSON.
    table: Option<(Table, bool)>,
    /// The next stage is `where` or `sort-by`.
    to_filter: bool,
}

impl Handover {
    pub fn new(to_filter: bool) -> Handover {
        Handover {
            to_filter,
            ..Default::default()
        }
    }

    /// Text around a table turns the table into text as well.
    fn write(&mut self, bytes: &[u8]) {
        if let Some((table, json)) = self.table.take() {
            self.bytes.extend_from_slice(table.to_text(json).as_bytes());
        }
        self.bytes.extend_from_slice(bytes);
    }

    pub fn into_source(self) -> io::Result<Source> {
        match self.table {
            Some(t) => Ok(Source::Table(Some(t))),
            None => feed(self.bytes).map(Source::File),
        }
    }
}

/// A pipe that delivers `bytes`, filled by a helper thread.
pub(crate) fn feed(bytes: Vec<u8>) -> io::Result<File> {
    let (r, mut w) = crate::sys::pipe_pair()?;
    std::thread::spawn(move || {
        let _ = w.write_all(&bytes);
    });
    Ok(r)
}

/// Where logical stderr goes.
pub enum ErrSink {
    Real,
    File(File),
    /// Where another stream goes that is there already (`2>&1`).
    At(Slot),
}

/// A descriptor from 3 on.
pub enum Extra {
    File(File),
    At(Slot),
    /// The process's own stdin (`3<&0`).
    Stdin,
    Closed,
}

/// Where a redirection such as `N>&M` finds its stream.
pub enum Stream {
    File(File),
    At(Slot),
    Stdin,
}

/// Where logical stdin comes from. Files and pipes are handed to child
/// processes as they are, so a child only consumes what it reads.
pub enum Source {
    Real,
    File(File),
    /// A table (and whether it was asked for as JSON) until something reads it.
    /// Only `where` and `sort-by` take it as it is; others get its text.
    Table(Option<(Table, bool)>),
}

impl Source {
    /// The file or pipe to read from, or `None` for the process's own stdin.
    fn file(&mut self) -> io::Result<Option<&mut File>> {
        if let Source::Table(t) = self {
            let text = t.take().map(|(t, json)| t.to_text(json));
            *self = Source::File(feed(text.unwrap_or_default().into_bytes())?);
        }
        match self {
            Source::File(f) => Ok(Some(f)),
            _ => Ok(None),
        }
    }
}

struct Layer {
    out: Option<Sink>,
    err: Option<ErrSink>,
    stdin: Option<Source>,
    extra: Vec<(u32, Extra)>,
    /// `exec` made this layer, so another `exec` changes it.
    by_exec: bool,
    /// The reader of this layer's `Sink::Pipe` has gone away.
    closed: bool,
}

thread_local! {
    // Innermost scope last. A stream not overridden by a layer is taken from
    // the layer below it, and finally from the real process streams.
    static STACK: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
    /// The ends of the pipes of `coproc`, with the numbers they go by. They stay
    /// until something closes them, whatever scope they were opened in.
    static HELD: RefCell<Vec<(u32, File)>> = const { RefCell::new(Vec::new()) };
    static LOST: Cell<bool> = const { Cell::new(false) };
}

/// Overrides the logical streams until finished or dropped. `None` keeps the
/// stream of the enclosing scope.
pub struct Scope {
    depth: usize,
}

impl Scope {
    pub fn push(out: Option<Sink>, err: Option<ErrSink>, stdin: Option<Source>) -> Scope {
        Scope::with_extra(out, err, stdin, Vec::new())
    }

    /// [`Scope::push`] with descriptors from 3 on.
    pub fn with_extra(
        out: Option<Sink>,
        err: Option<ErrSink>,
        stdin: Option<Source>,
        extra: Vec<(u32, Extra)>,
    ) -> Scope {
        let depth = STACK.with(|s| {
            let mut s = s.borrow_mut();
            s.push(Layer {
                out,
                err,
                stdin,
                extra,
                by_exec: false,
                closed: false,
            });
            s.len()
        });
        Scope { depth }
    }

    /// Keep the streams until the scope around this one ends, for `exec`.
    /// What an earlier `exec` opened and this one replaces is closed.
    pub fn keep(mut self) {
        flush();
        let depth = std::mem::replace(&mut self.depth, 0);
        STACK.with(|s| {
            let mut s = s.borrow_mut();
            let Some(new) = s.get_mut(depth - 1) else {
                return;
            };
            // `exec 63>&-` ends the pipe itself.
            for (fd, extra) in &new.extra {
                if matches!(extra, Extra::Closed) {
                    HELD.with(|h| h.borrow_mut().retain(|(n, _)| n != fd));
                }
            }
            new.by_exec = true;
            if depth < 2 || !s[depth - 2].by_exec {
                return;
            }
            let Some(new) = s.pop() else { return };
            let old = &mut s[depth - 2];
            // A standard stream that is open again is not closed any more.
            let set = [new.stdin.is_some(), new.out.is_some(), new.err.is_some()];
            old.extra
                .retain(|(n, _)| !set.get(*n as usize).is_some_and(|s| *s));
            old.out = new.out.or(old.out.take());
            old.err = new.err.or(old.err.take());
            old.stdin = new.stdin.or(old.stdin.take());
            for (fd, extra) in new.extra {
                old.extra.retain(|(n, _)| *n != fd);
                old.extra.push((fd, extra));
            }
        });
    }

    /// Leave the scope and return anything buffered in it.
    pub fn finish(mut self) -> Vec<u8> {
        match self.pop() {
            Some(Sink::Buffer(b)) => b,
            _ => Vec::new(),
        }
    }

    /// Leave the scope of a `Sink::Stage`.
    pub fn finish_stage(mut self) -> Handover {
        match self.pop() {
            Some(Sink::Stage(h)) => h,
            _ => Handover::default(),
        }
    }

    fn pop(&mut self) -> Option<Sink> {
        if self.depth == 0 {
            return None;
        }
        flush();
        let depth = std::mem::replace(&mut self.depth, 0);
        STACK.with(|s| {
            let mut s = s.borrow_mut();
            s.truncate(depth);
            s.pop().and_then(|l| l.out)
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
pub enum Slot {
    RealOut,
    RealErr,
    /// The `out` / `err` sink of the layer with this index.
    Out(usize),
    Err(usize),
}

fn resolve(layers: &[Layer], want_err: bool) -> Slot {
    if want_err {
        match layers.iter().rposition(|l| l.err.is_some()) {
            None => Slot::RealErr,
            Some(i) => match &layers[i].err {
                Some(ErrSink::At(slot)) => *slot,
                Some(ErrSink::File(_)) => Slot::Err(i),
                _ => Slot::RealErr,
            },
        }
    } else {
        match layers.iter().rposition(|l| l.out.is_some()) {
            None => Slot::RealOut,
            Some(i) => match &layers[i].out {
                Some(Sink::At(slot)) => *slot,
                Some(Sink::Real) | None => Slot::RealOut,
                Some(_) => Slot::Out(i),
            },
        }
    }
}

/// Did `>&-` or `<&-` close the standard stream `fd`?
fn is_closed(fd: u32) -> bool {
    let sets = |l: &&Layer| match fd {
        0 => l.stdin.is_some(),
        1 => l.out.is_some(),
        2 => l.err.is_some(),
        _ => false,
    };
    STACK.with(|s| {
        let s = s.borrow();
        let last = s.iter().rev().find(sets);
        last.is_some_and(|l| l.extra.iter().any(|(n, _)| *n == fd))
    })
}

/// Did something write to standard output since the last call, though it was
/// closed?
pub fn wrote_to_closed() -> bool {
    LOST.with(|l| l.replace(false))
}

/// What descriptor `fd` is now, for a copy of it. `None` if it is closed.
pub fn stream(fd: u32) -> io::Result<Option<Stream>> {
    if is_closed(fd) {
        return Ok(None);
    }
    if fd == 0 {
        return Ok(Some(match stdin_file()? {
            Some(f) => Stream::File(f),
            None => Stream::Stdin,
        }));
    }
    STACK.with(|s| {
        let s = s.borrow();
        if fd > 2 {
            let found = s
                .iter()
                .rev()
                .flat_map(|l| &l.extra)
                .find(|(n, _)| *n == fd);
            return Ok(match found {
                Some((_, Extra::File(f))) => Some(Stream::File(f.try_clone()?)),
                Some((_, Extra::At(slot))) => Some(Stream::At(*slot)),
                Some((_, Extra::Stdin)) => Some(Stream::Stdin),
                Some((_, Extra::Closed)) => None,
                None => match held(fd)? {
                    Some(file) => Some(Stream::File(file)),
                    None => crate::sys::inherited(fd).map(Stream::File),
                },
            });
        }
        let slot = resolve(&s, fd == 2);
        // A file is copied, because `exec` may put another in its place.
        let file = match slot {
            Slot::Out(i) => match &s[i].out {
                Some(Sink::File(f)) => Some(f),
                _ => None,
            },
            Slot::Err(i) => match &s[i].err {
                Some(ErrSink::File(f)) => Some(f),
                _ => None,
            },
            _ => None,
        };
        Ok(Some(match file {
            Some(f) => Stream::File(f.try_clone()?),
            None => Stream::At(slot),
        }))
    })
}

fn held(fd: u32) -> io::Result<Option<File>> {
    HELD.with(|h| {
        let h = h.borrow();
        let file = h.iter().find(|(n, _)| *n == fd).map(|(_, f)| f);
        file.map(File::try_clone).transpose()
    })
}

/// Keep `file` open under a free number, which it gives.
pub fn hold(file: File) -> Option<u32> {
    let free = |fd: &u32| matches!(stream(*fd), Ok(None));
    let fd = (10..64).rev().find(free)?;
    // An earlier file of this number was closed.
    STACK.with(|s| {
        for layer in s.borrow_mut().iter_mut() {
            layer.extra.retain(|(n, _)| *n != fd);
        }
    });
    HELD.with(|h| h.borrow_mut().push((fd, file)));
    Some(fd)
}

/// Close what [`hold`] keeps, in a copy of the shell.
pub fn let_go() {
    HELD.with(|h| h.borrow_mut().clear());
}

/// Is descriptor `fd` a terminal? (`test -t`)
pub fn is_terminal(fd: u32) -> bool {
    use std::io::IsTerminal;
    match stream(fd) {
        Ok(Some(Stream::File(f))) => f.is_terminal(),
        Ok(Some(Stream::Stdin)) => !stdin_redirected() && io::stdin().is_terminal(),
        Ok(Some(Stream::At(Slot::RealOut))) => io::stdout().is_terminal(),
        Ok(Some(Stream::At(Slot::RealErr))) => io::stderr().is_terminal(),
        _ => false,
    }
}

/// A scope whose stdin is descriptor `fd`, for `read -u`.
pub fn reading_from(fd: u32) -> io::Result<Scope> {
    let source = match stream(fd)? {
        Some(Stream::File(f)) => Source::File(f),
        Some(Stream::Stdin) => Source::Real,
        _ => {
            let message = format!("{fd}: bad file descriptor");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
        }
    };
    Ok(Scope::push(None, None, Some(source)))
}

/// The descriptors from 3 on that a program gets, or `None` for a closed one.
pub fn extra_dests() -> Vec<(u32, Option<Dest>)> {
    let mut fds: Vec<u32> = STACK.with(|s| {
        let s = s.borrow();
        s.iter().flat_map(|l| &l.extra).map(|(n, _)| *n).collect()
    });
    fds.sort_unstable();
    fds.dedup();
    fds.into_iter()
        .filter(|fd| *fd > 2 || is_closed(*fd))
        .map(|fd| {
            let to = match stream(fd) {
                Ok(Some(Stream::File(f))) => Some(Dest::File(f)),
                Ok(Some(Stream::Stdin)) => Some(Dest::Stdin),
                Ok(Some(Stream::At(slot))) => Some(STACK.with(|s| dest_of(&s.borrow(), slot))),
                _ => None,
            };
            (fd, to)
        })
        .collect()
}

/// The destination of a stream, for building the `Stdio` of an external
/// process.
pub enum Dest {
    Stdin,
    Stdout,
    Stderr,
    File(File),
    /// An in-memory buffer; pass the number to `write_buffer`.
    Buffer(usize),
}

fn dest(want_err: bool) -> Dest {
    STACK.with(|s| {
        let s = s.borrow();
        dest_of(&s, resolve(&s, want_err))
    })
}

fn dest_of(s: &[Layer], slot: Slot) -> Dest {
    let (file, otherwise) = match slot {
        Slot::RealOut => return Dest::Stdout,
        Slot::RealErr => return Dest::Stderr,
        Slot::Out(i) => match &s[i].out {
            Some(Sink::File(f) | Sink::Pipe(f)) => (f, Dest::Stdout),
            _ => return Dest::Buffer(i),
        },
        Slot::Err(i) => match &s[i].err {
            Some(ErrSink::File(f)) => (f, Dest::Stderr),
            _ => return Dest::Stderr,
        },
    };
    file.try_clone().map_or(otherwise, Dest::File)
}

pub fn out_dest() -> Dest {
    dest(false)
}

pub fn err_dest() -> Dest {
    dest(true)
}

/// Append to the buffer that `Dest::Buffer` named.
pub fn write_buffer(index: usize, bytes: &[u8]) {
    STACK.with(
        |s| match s.borrow_mut().get_mut(index).map(|l| &mut l.out) {
            Some(Some(Sink::Buffer(b))) => b.extend_from_slice(bytes),
            Some(Some(Sink::Stage(h))) => h.write(bytes),
            _ => {}
        },
    );
}

/// Print a table, or hand it to the next pipeline stage as it is.
pub fn write_table(table: Table, json: bool) {
    let text = STACK.with(|s| {
        let mut s = s.borrow_mut();
        if let Slot::Out(i) = resolve(&s, false) {
            if let Some(Sink::Stage(h)) = &mut s[i].out {
                if h.bytes.is_empty() && h.table.is_none() {
                    h.table = Some((table, json));
                    return None;
                }
            }
        }
        Some(table.to_text(json))
    });
    if let Some(text) = text {
        write_out(text.as_bytes());
    }
}

/// Is a `where` or `sort-by` waiting for this output?
pub fn table_wanted() -> bool {
    STACK.with(|s| {
        let s = s.borrow();
        matches!(resolve(&s, false), Slot::Out(i)
            if matches!(&s[i].out, Some(Sink::Stage(h)) if h.to_filter))
    })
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
        let mut s = s.borrow_mut();
        match s.iter_mut().rev().find_map(|l| l.stdin.as_mut()) {
            Some(src) => src.file()?.map(|f| f.try_clone()).transpose(),
            None => Ok(None),
        }
    })
}

/// Is stdin a pipe, file or table rather than the process's own?
pub fn stdin_redirected() -> bool {
    STACK.with(|s| {
        s.borrow()
            .iter()
            .rev()
            .find_map(|l| l.stdin.as_ref())
            .is_some_and(|src| !matches!(src, Source::Real))
    })
}

/// Take a table that the previous pipeline stage handed over.
pub fn take_table() -> Option<Table> {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        match s.iter_mut().rev().find_map(|l| l.stdin.as_mut())? {
            Source::Table(t) => t.take().map(|(table, _)| table),
            _ => None,
        }
    })
}

pub fn write_out(bytes: &[u8]) {
    if !bytes.is_empty() && is_closed(1) {
        LOST.with(|l| l.set(true));
    }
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
                    Some(Sink::Stage(h)) => h.write(bytes),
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
        if let Some(src) = s.iter_mut().rev().find_map(|l| l.stdin.as_mut()) {
            if let Some(f) = src.file()? {
                return read_line_from(f, line);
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
