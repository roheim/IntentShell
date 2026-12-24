# AGENTS.md

Entry point for AI coding agents (and a quick start for humans). `CLAUDE.md`
has the architecture overview; the full guides are `docs/src/development.md`
(developer guide) and `docs/src/hooks.md` (hook system).

## Do first

```bash
cargo build --release
cargo test                         # one test: cargo test NAME_SUBSTRING
docs/check-docs.sh                 # docs vs code consistency
INTENTSHELL_HOME=$(mktemp -d) target/release/ish tests/features.ish
./start-linux.sh                   # build if stale and start (start-macos.sh, start-windows.sh)
./clean.sh --dry-run               # list build output; without the flag, delete it per category after asking
```

Never run tests or experiments against `~/.intentshell`; set `INTENTSHELL_HOME`
to a temp dir.

## Rules

- Rust 2021, no async, deps only `libc`/`serde`/`serde_json`. Do not add crates.
- All platform-specific code lives in `src/sys` (`unix.rs` and `windows.rs`).
- Builtins print with `outln!`/`errln!` (`src/ioctx.rs`), never `println!`.
- New builtin: add to `BUILTINS` and `run_builtin` in `src/builtins.rs`, then
  document it in `docs/src/builtins.md` and `man/ish-builtins.7`.
- New syntax: update the VS Code grammar in `editors/vscode/scripts/build-grammar.js`
  and its tests. Builtins are read from `src/builtins.rs`.
- New `INTENTSHELL_*` variable: document in `docs/src/configuration.md` and
  `man/ish-config.5`.
- Modules are `ish` scripts or native executables (Rust preferred; C/C++/Go allowed), see `docs/src/modules.md`. Never `dlopen`.
- **Hooks: if a module needs new core behavior, add a new hook in
  `src/hooks.rs` (`EVENTS` plus a `hooks::run` call). Never rename, move or
  change the arguments of an existing hook. Make each new hook as flexible as
  possible (full payload, fired on every path).** See `docs/src/hooks.md`.
- Update `README.md`, the book page and the man page with any user-visible
  change, and add a test in `tests/intentshell_tests.rs` (module tests are in
  `tests/<name>_module_tests.rs`). A new directory under `modules/` needs a
  `# description:` and `# version:` header, a book page and a `SUMMARY.md` line;
  packaging picks it up by itself.
- Syntax is `if/then/elif/else/end`, `match/then/else/end`, `for/do/end`,
  `while/do/end`, `try/catch/end`, `fn name(a, b) ... end`; lists are
  `x=[a b]`. Functions get a copy of variables; use `export`.
- Errors print `intentshell: ...` and return an `i32` status.
- Do not commit to or push `master`; work on a branch and open a PR.

## Where things are

`main.rs` CLI/REPL, `exec.rs` evaluator, `builtins.rs`, `shell.rs` state,
`risk.rs`/`explain.rs`/`dryrun.rs`/`snapshot.rs` safety layer, `intent.rs`
planner, `ai.rs`/`aichat.rs` AI providers and `ai chat`,
`aicontext.rs`/`scrub.rs` what it may see of the machine and secret removal,
`check.rs` script checker (`ish check`), `modules.rs`/`native.rs`/`hooks.rs`/`info.rs`/`sysinfo.rs` extensions,
`connections.rs` named connections, `logging.rs` activity log, `rc.rs`
startup files. The table is in `docs/src/development.md`.
