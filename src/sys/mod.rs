//! Platform layer.
//!
//! Everything in IntentShell that touches POSIX-only APIs (termios, file
//! descriptors, signals, `waitpid`, Unix permission bits, symlinks) lives
//! behind this module. The rest of the crate must not use `libc` or
//! `std::os::unix` directly. Only the Unix backend exists today; native
//! Windows support would add a sibling backend (see the Windows port notes).

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(not(unix))]
compile_error!(
    "IntentShell currently supports only Unix-like systems (Linux, macOS). \
     On Windows, run it inside WSL2; see the README."
);
