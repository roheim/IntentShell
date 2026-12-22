//! Platform layer.
//!
//! Everything in IntentShell that touches POSIX-only APIs (termios, file
//! descriptors, signals, `waitpid`, Unix permission bits, symlinks) lives
//! behind this module. The rest of the crate must not use `libc` or
//! `std::os::unix` directly. `unix.rs` covers Linux and macOS, `windows.rs` covers native Windows
//! (declaring the few kernel32 functions it needs, so no extra crate).

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(any(unix, windows)))]
compile_error!("IntentShell supports Unix-like systems (Linux, macOS) and Windows only.");
