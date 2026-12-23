//! `ish-module-apache`: the native `apache` module (command `apache`).
//!
//! The module logic is `module.ish` next to this file, embedded in the binary
//! and run with the shell's own interpreter (see `intentshell::native`).

use intentshell::native::{run, Embedded};

fn main() {
    let code = run(&Embedded {
        name: "apache",
        script: include_str!("module.ish"),
        commands: &["apache"],
        info: &[("apache", "apache_facts")],
        env_prefix: "APACHE_",
        files: &[
        ],
    });
    std::process::exit(code);
}
