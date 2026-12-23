//! `ish-module-mongodb`: the native `mongodb` module (command `mdb`).
//!
//! The module logic is `module.ish` next to this file, embedded in the binary
//! and run with the shell's own interpreter (see `intentshell::native`).

use intentshell::native::{run, Embedded};

fn main() {
    let code = run(&Embedded {
        name: "mongodb",
        script: include_str!("module.ish"),
        commands: &["mdb"],
        info: &[("mongodb", "_mdb_info")],
        env_prefix: "MDB_",
        files: &[
            ("mdb.js", include_str!("mdb.js")),
            ("dump.sh", include_str!("dump.sh")),
        ],
    });
    std::process::exit(code);
}
