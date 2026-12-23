//! `ish-module-nginx`: the native `nginx` module (command `ngx`).
//!
//! The module logic is `module.ish` next to this file, embedded in the binary
//! and run with the shell's own interpreter (see `intentshell::native`).

use intentshell::native::{run, Embedded};

fn main() {
    let code = run(&Embedded {
        name: "nginx",
        script: include_str!("module.ish"),
        commands: &["ngx"],
        info: &[("nginx", "_ngx_info")],
        env_prefix: "NGX_",
        files: &[
        ],
    });
    std::process::exit(code);
}
