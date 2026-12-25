# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

IntentShell is a POSIX-ish interactive shell for macOS/Linux written in Rust (edition 2021, no async). The library crate is `intentshell` (`src/lib.rs`) and the binary is `ish` (`src/main.rs`). Dependencies are only `libc`, `serde`, and `serde_json`; the line editor, SHA-256, and HTTP-free offline planner are all hand-rolled, so prefer extending existing modules over adding crates. Runs on Linux, macOS and native Windows: all `libc` / `std::os::unix` use lives in `src/sys` (the platform layer, with `unix.rs` and `windows.rs` backends; the Windows one declares its few kernel32 calls itself), and stdout/stderr/stdin routing for builtins goes through `src/ioctx.rs` (`outln!`, `errln!`, scoped redirects) rather than `dup2`.

See also `AGENTS.md` (agent quick start), `docs/src/development.md` (developer guide) and `docs/src/hooks.md` (hook system reference). Rule for modules: if a module needs new core hooks, add them; never change existing hooks; make every hook as flexible as possible.

## Commands

```bash
cargo build --release          # binary at target/release/ish
cargo run -- -c "files --json" # run a command string
cargo run -- script.ish        # run a script
./start-linux.sh               # build if stale, then start (also start-macos.sh, start-windows.sh)
./clean.sh --dry-run           # list build output; without the flag, delete it per category after asking
docs/check-docs.sh             # docs vs code consistency
INTENTSHELL_HOME=$(mktemp -d) target/release/ish tests/features.ish   # end-to-end script
cargo run -- --explain "rm -rf dist"
cargo run -- --dry-run "rm *.log"
cargo run -- check script.ish  # find mistakes in a script without running it
cargo test                     # all tests (tests/intentshell_tests.rs plus one *_module_tests.rs per bundled module)
cargo test snapshot_and_undo   # run one test by name substring
```

CI (`.github/workflows/`) builds and tests on Linux, macOS and Windows, runs CodeQL, publishes the docs and builds release assets on `v*` tags; its clippy/rustfmt job is advisory. `cargo clippy` and `cargo fmt` are the defaults. Tests use the library API directly (`Shell::new(false)`, `eval_script`, `parse_script`, etc.) and create temp dirs under `std::env::temp_dir()` rather than touching `~/.intentshell`; set `INTENTSHELL_HOME` if a test needs an isolated state dir.

## Architecture

Input flows: **lexer → parser (AST) → exec**, with expansion, risk, and snapshot layers hooked into execution.

- `main.rs` dispatches CLI modes (`-c`, script path, `--explain`, `--dry-run`, piped stdin, else the interactive REPL) and all of them end in `exec::eval_script(&mut Shell, &str)`.
- `lexer.rs` / `parser.rs` / `ast.rs`: tokenization (including `needs_continuation` for multi-line input) and parsing into `Statement`/`List`/`Pipeline`/`Command` (a `SimpleCommand` or a block). Control flow uses `if/then/elif/else/end`, `match/then/else/end`, `for/do/end`, `while/do/end`, `try/catch/end`, `fn name(a, b) ... end` (not POSIX `fi`/`done`).
- `expand.rs`: variables, lists (`x=[a b]`), string operators (`${VAR:-default}`, `${VAR%pat}`), `$(...)`, `~`, and globbing (incl. `**`); patterns are matched in `pattern.rs`. `$(...)` goes through `exec::capture_command`, which captures stdout into an in-memory buffer scope (`ioctx`) and returns the status.
- `exec.rs`: the evaluator. Runs builtins, functions and blocks in-process, otherwise spawns child processes; handles pipelines (programs run side by side, in-process stages one after another), `&&`/`||`/`;`, redirections, background jobs. Before running a mutating command it asks `snapshot::extract_mutated_paths` which files will change and records a transaction (gated by `Config.auto_snapshot`, size-capped by `INTENTSHELL_SNAP_MAX_MB`). It also routes natural-language input to `intent` when the first word isn't a command (`INTENTSHELL_AUTO_INTENT`).
- `shell.rs`: `Shell` is the single mutable state object passed everywhere (vars, functions, jobs, `last_status`, `should_exit`/`return_signal`, `Config`, `History`, `SnapshotStore`). `Config::default()` reads the `INTENTSHELL_*` env vars; `load_rc` (implemented in `rc.rs`) runs the startup files: `~/.intentshellrc` and `config.intentshell` from `INTENTSHELL_HOME` (default `~/.intentshell`) always, `~/.ish_profile` / `~/.ishrc` for interactive shells.
- `builtins.rs`: all builtins via `all_builtins()` / `is_builtin` / `run_builtin`. New builtins must be registered in `all_builtins()` (completion and highlighting depend on that list). Structured ones (`files`, `procs`, `disk`, `env`, `tx`, `snap list`, `history`) render through `Table::emit` in `table.rs`, which provides both the table and `--json` output and hands the rows to `where` / `sort-by` (`filter.rs`) in a pipeline.
- Safety layer, each usable standalone (also behind `--explain` / `--dry-run`):
  - `risk.rs`: `assess_command` → `RiskLevel` (SAFE/CAUTION/DANGEROUS); drives highlight colors and the dangerous-command confirmation.
  - `explain.rs`: plain-English breakdown of pipelines/flags.
  - `dryrun.rs`: previews effects of `rm`/`mv`/`cp`/`chmod`/`touch`/`mkdir`/`truncate`/redirections without touching disk.
  - `snapshot.rs`: content-addressed store (SHA-256 blobs in `<home>/store/`, via `sha256.rs`), `Transaction` records, `undo`/`snap save|list|restore`.
- Extensions, each usable standalone and registered as builtins (`module`, `hook`, `info`):
  - `modules.rs`: script modules are `ish` scripts (per-user data dirs, `$INTENTSHELL_HOME/modules`, `INTENTSHELL_MODULE_PATH`, then system dirs; see `modules::standard_dirs`; enabled lists and `config.intentshell` also exist system-wide under `/etc/ish`); loading tracks what a module defines so `module unload` can remove it. Enabled modules (`modules.enabled`) autoload from `rc.rs` between `config.intentshell` and `~/.ishrc`. Native (binary) modules are executables `NAME/module.bin` or `ish-module-NAME` answering `--ish-manifest`; their commands run as `BIN COMMAND ARGS` via `exec::native_rewrite` (separate process, no `dlopen`).
  - `hooks.rs`: `hooks::run(shell, event, args)` fires registered commands (core events: startup, prompt, preexec, postexec, chdir, exit; custom events need a `ns:` prefix). Call sites: `Shell::load_rc_with`, `cmd_cd`, and the REPL / `finish` in `main.rs`.
  - `info.rs` + `sysinfo.rs`: providers (`os`, `cpu`, `memory`, `load`, `uptime`, `procs`, `disk`) return key/value facts; per-platform data collection and its pure parsers live in `sysinfo.rs`.
- `check.rs`: `ish check FILE...`, the static script checker. It parses and walks a script and never evaluates it; a check must not fire on correct scripts (`tests/check_tests.rs` runs it over the bundled `.ish` files). When you add or change language features or builtin table columns, update it.
- `logging.rs`: per-user activity log (`<home>/logs/ish.log`), written only by the binary (`main.rs`), with secret redaction and `logrotate` setup. It writes nothing into a state directory owned by another user.
- `connections.rs`: named SSH/database connections from `connections.conf` (system dir and `$INTENTSHELL_HOME`), the `conn` builtin (`conn add` prefills from service config files in `connections_import.rs`), `conn run` in `connections_run.rs` (one command on many SSH servers; rated by `risk::assess_remote`), and `--conn` handling for native modules that declare `connection:` manifest lines. `tunnel.rs` opens the `ssh -L` tunnel of a connection with `via = NAME` for as long as the command runs, and holds the SSH name lookup shared with the `ssh` module.
- `ai.rs` / `aichat.rs`: provider choice (`ai.conf` in the system dir and `$INTENTSHELL_HOME`, `INTENTSHELL_LLM_*`, API key sources) and requests through `http.rs` (`curl`; keys never on a command line); `ai chat`, `ai setup`, `ai test`. Tests in `tests/ai_tests.rs` use a fake local server.
- `aicontext.rs` / `scrub.rs`: what `ai chat` can see of the machine (activity log, services, connections). `gather` collects a topic with secrets removed; `aichat.rs` sends it only after `confirm` showed that exact text and got a yes, and never when `can_ask` is false (scripts). Anything new that leaves the machine must go through the same path. Tests in `tests/ai_setup_tests.rs`.
- `intent.rs`: `?` goal / natural-language planning. `plan_offline` is a deterministic planner that must keep working with no network; with a provider configured it asks the model through `ai::complete` first and falls back. `looks_like_natural_language` decides auto-detection.
- REPL UI: `editor.rs` (raw-mode termios line editor, keybindings, ghost suggestions, Ctrl+R; `vikeys.rs` has the command mode of `set -o vi`), `keys.rs` (key tables and `bind`), `progcomp.rs` (`complete`, `compgen`; asked first by Tab), `histexp.rs` (`set -H`), `highlight.rs`, `complete.rs`, `history.rs`, `ansi.rs` (honors `NO_COLOR`).

- Module packaging: `packaging/modules/build-modules.sh` (driven by `./build.sh modules*`) builds one `ish-module-<name>` package per directory under `modules/` (deb, rpm, Arch, macOS tarball/pkg, AUR files), reading name/version/description from the binary's `--ish-manifest` (or `module.ish` headers for script modules); no per-module packaging files (native modules, those with a `main.rs` or their own `Cargo.toml` and `src/main.rs` like `backup`, `netdiag`, `redis`, `services`, are compiled with cargo and packaged per architecture). `verify.sh` install-tests them in containers.

## Conventions

- Errors from the evaluator are printed with the `intentshell:` prefix and return an `i32` exit status; status codes (2 for parse errors, 127 for missing script) mirror shell conventions.
- Feature docs, env var table, and keybindings live in `README.md`; update it when adding user-facing behavior, together with the book page (`docs/src/`) and man page (`man/`), and run `docs/check-docs.sh`. The bundled modules (all native) each have a book page and tests. `apache`, `certfw`, `disk`, `docker`, `git`, `kubernetes`, `math`, `mongodb`, `mysql`, `nginx`, `packages`, `postgres`, `schedule`, `ssh` and `terraform` are `modules/NAME/main.rs` built as `[[bin]] ish-module-NAME` from the root `Cargo.toml` (tests in `tests/`; `modules/dbcommon/lib.rs` is shared by the two SQL ones, and `modules/modcommon/lib.rs` by `certfw`, `disk`, `packages`, `schedule` and `terraform`, whose tests use `tests/common/toolbox.rs`); `backup`, `netdiag`, `redis` and `services` are standalone crates. Packages of native modules are per architecture.
