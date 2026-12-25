# Developer guide

For people and AI coding agents who change IntentShell itself. For using the
shell see the rest of this book; for the build commands see
[Building from source](building.md); for hooks see [The hook
system](hooks.md). `AGENTS.md` in the repository root is the short version of
this page for agents.

## Ground rules

- Rust edition 2021, no async. Dependencies are only `libc` (Unix), `serde` and
  `serde_json`. The line editor, SHA-256, the HTTP client and the offline
  planner are hand-written. Extend existing modules instead of adding crates.
- It must build and pass its tests on Linux, macOS and Windows (CI runs all
  three). Keep platform-specific code out of the core, see below.
- Extensions are `ish` scripts or native module executables (separate processes, never `dlopen`).
- If a module needs something from the core, **add a new hook; never change an
  existing one**, and make the new hook as flexible as possible. See
  [Adding a new core event](hooks.md#adding-a-new-core-event).
- When behavior changes, update the code, its tests, `README.md`, the book page
  and the man page together, then run `docs/check-docs.sh`.

## How a command line is processed

```text
text -> lexer -> parser (AST) -> exec
                                  |-- expand   variables, $(...), ~, globs
                                  |-- risk     SAFE / CAUTION / DANGEROUS
                                  |-- snapshot content-addressed backup before mutation
                                  |-- builtins in-process, otherwise a child process
                                  `-- hooks    named events other code listens to
```

Every entry point in `src/main.rs` (`-c`, a script path, `--explain`,
`--dry-run`, piped stdin, the REPL) ends in `exec::eval_script(&mut Shell,
&str)`. `Shell` (`src/shell.rs`) is the single mutable state object passed
everywhere: variables, functions, aliases, jobs, `last_status`, `Config`,
history, the snapshot store, hooks and info providers.

## Source layout

| Path | Role |
|---|---|
| `src/main.rs` | CLI dispatch, the REPL loop, prompt, `finish` (exit) |
| `src/lib.rs` | the `intentshell` library crate; tests link against it |
| `lexer.rs`, `parser.rs`, `ast.rs` | tokens, syntax tree, multi-line continuation |
| `expand.rs`, `arith.rs` | expansion and arithmetic |
| `shellcmds.rs`, `morecmds.rs` | the builtins of `sh`, and those that `bash` adds |
| `regex.rs` | the regular expressions of `=~` |
| `pattern.rs` | the `*`, `?`, `[...]` patterns of globs, `match` and `${x%pat}` |
| `exec.rs` | the evaluator: pipelines, lists, redirections, jobs, auto snapshots, intent routing |
| `builtins.rs` | every builtin: the `BUILTINS` list and `run_builtin` |
| `table.rs`, `filter.rs` | table and `--json` rendering for structured builtins; `where` and `sort-by` |
| `risk.rs`, `explain.rs`, `dryrun.rs` | the safety layer, each usable alone |
| `check.rs` | `ish check`: finds mistakes in a script without running it |
| `snapshot.rs`, `sha256.rs` | snapshot store, transactions, `undo` |
| `intent.rs` | `?` planning, offline planner |
| `ai.rs`, `aichat.rs`, `http.rs` | `ai.conf`, provider choice and requests; `ai chat`, `setup`, `test`; the `curl` call |
| `aicontext.rs`, `scrub.rs` | logs, services and connections for `ai chat`, the question before they are sent; secret removal |
| `modules.rs`, `hooks.rs`, `info.rs` | extensions: `module`, `hook`, `info` |
| `native.rs` | native (binary) modules: manifest, events file |
| `connections.rs`, `connections_import.rs` | named connections, the `conn` builtin, `--conn` |
| `connections_run.rs` | `conn run`: one command on many SSH servers |
| `logging.rs` | the per-user activity log (written only by the binary) |
| `sysinfo.rs`, `sysperf.rs`, `sysextra.rs` | `info` data: basic facts, space and performance, and the extra providers |
| `modules/<name>/` | bundled modules, each a native module binary (`main.rs`, built as `ish-module-NAME`; `nginx`, `apache` and `mongodb` also keep their `module.ish` and helpers, embedded in the binary; `postgres` and `mysql` share `modules/dbcommon/lib.rs`) |
| `rc.rs` | startup files and enabled modules |
| `editor.rs`, `vikeys.rs`, `keys.rs` (`bind`), `progcomp.rs` (`complete`), `histexp.rs` (`!!`), `highlight.rs`, `complete.rs`, `history.rs`, `theme.rs`, `ansi.rs` | REPL UI |
| `ioctx.rs` | where builtins write: `outln!`, `errln!`, scoped redirects and capture |
| `copy.rs` | hands the state of the shell to a new `ish`, for background jobs on Windows |
| `sys/` | the platform layer (`unix.rs`, `windows.rs`) |
| `winvocab.rs` | Windows command vocabulary for risk and explain |
| `tests/intentshell_tests.rs` | the Rust test suite (library API) |
| `tests/features.ish` | end-to-end feature script run by the real binary |
| `tests/*_module_tests.rs`, `tests/apache_module.rs` | per-module tests against stubs and fakes (`tests/fixtures/`); `tests/mongodb-container.sh` runs mongodb against a real server |
| `docs/`, `man/` | this book and the man pages |
| `editors/vscode/` | the VS Code extension; see [Editor support](editors.md) |
| `packaging/` | rpm, deb, arch, aur and per-module packages |
| `build.rs` | builds the icon into `ish.exe`; does nothing on other systems |
| `packaging/macos/app`, `packaging/windows`, `packaging/linux` | `ish.app`, the Windows installer with its Start menu shortcut, and the Linux menu entry |
| `build.sh`, `build-macos.sh`, `build-linux.sh`, `build-windows.ps1`, `start-*.sh`, `clean.sh`, `push.sh` | build, launch, clean and publish scripts |
| `.github/` | workflows, issue and pull request templates, `CODEOWNERS`, Dependabot |

## Conventions

- Evaluator errors print with the `intentshell:` prefix and return an `i32`
  status. Use 2 for parse and usage errors and 127 for a missing script, as
  shells do.
- Builtins write through `outln!`, `out!` and `errln!` from `ioctx.rs`, not
  `println!`, so that redirects, pipes and `$(...)` capture work.
- All `libc` and `std::os::unix` use lives in `src/sys`. Add a function to both
  backends (`unix.rs`, `windows.rs`) rather than `cfg`-ing in the caller.
- Color goes through `ansi.rs`, which honors `NO_COLOR`.
- Language syntax is `if/then/elif/else/end`, `for/do/end`, `while/do/end` and
  `fn name(a, b) ... end`. It is not POSIX (`fi`, `done`).
- Functions get a copy of the variables; publish a value with `export`.

## Recipes

### Add a builtin

1. Add the name to `BUILTINS` in `src/builtins.rs` and a match arm in
   `run_builtin`. Completion and highlighting read that list.
2. For a table, build a `table::Table` so `--json` comes for free.
3. Document it in `docs/src/builtins.md` (as a backticked name, the checker
   looks for `` `name `` ) and in `man/ish-builtins.7`.
4. Add a test, and a line to `tests/features.ish` if documentation depends on
   it.

### Add an environment variable

Read it where `Config::default()` (or the owning module) does, then mention it
in `docs/src/configuration.md` and `man/ish-config.5`. The checker fails if
the code reads a `VAR` that either file does not mention.

### Add a hook

See [Adding a new core event](hooks.md#adding-a-new-core-event).

### Add an info provider

Built-in providers live in `src/info.rs` (dispatch) and `src/sysinfo.rs`
(per-platform collection and pure parsers). Keep parsers pure so they can be
unit-tested without a real machine. Providers that only a module needs belong
in that module (`info register`).

Space and performance providers (`disks`, `cpuperf`, `diskio`) are in
`src/sysperf.rs`; the others (`network`, `thermal`, `battery`, `services`,
`updates`, `logins`, `containers`, `gpu`) in `src/sysextra.rs`. Rates are
measured by reading a kernel counter twice, `sysperf::sample_ms()` apart. To
add one: write pure parsers plus tests, add the collector, list it in
`info::BUILTIN` and `info::collect`, and document its keys in
`docs/src/modules.md` and `man/ish-modules.7`. Never rename or remove an
existing key; add new ones.

### Write a module

A module is an `ish` script: `NAME.ish` or `NAME/module.ish` in a module
directory ([Modules](modules.md)). It defines functions, `hook add`s them and may
`info register` a provider. Everything it registers is tracked for
`module unload`. Use `$MODULE_DIR` (copy it at load time) for files that ship
with the module.

## Testing

```console
$ cargo test                        # everything
$ cargo test hooks_run_in_order     # one test, by name substring
$ INTENTSHELL_HOME=$(mktemp -d) target/release/ish tests/features.ish
```

Tests use the library directly (`Shell::new(false)`, `eval_script`,
`parse_script`) and create their own temp directories. Never let a test touch
`~/.intentshell`; give the shell its own state directory (`INTENTSHELL_HOME`,
or the `module_shell` helper in the test file for module and hook tests).
`features.ish` must be run with `INTENTSHELL_HOME` set for the same reason.

When a test fails, re-run just that test while fixing. `cargo clippy` and
`cargo fmt` are the lint defaults. CI runs them in an advisory job
(`continue-on-error`), so they do not block a merge yet, but keep new code clean.

CI (`.github/workflows/ci.yml`) runs `cargo build --release --locked` and
`cargo test --locked` on Ubuntu, macOS and Windows, plus a Windows smoke test,
the lint job and a Windows zip build. `codeql.yml` scans the code, `docs.yml`
checks and publishes these docs, and `release.yml` builds the release assets
when a `v*` tag is pushed. See [Building from source](building.md#continuous-integration).

## Documentation

`docs/check-docs.sh` checks that builtins, environment variables, versions,
`SUMMARY.md` and man page packaging agree with the code. It cannot read prose,
so search the book and man pages for old values when you change a rule. Details
are in [Maintaining this documentation](maintaining.md).

## Packaging

`./build.sh` builds release artifacts for each target (macOS `.dmg` and tarball, a macOS `.dmg` with the modules included,
RPM for Fedora, RHEL and SLES, DEB, Arch, AUR, and one package per module).
`build-macos.sh` and `build-linux.sh` are shortcuts for the macOS and Linux sets.
A new directory under `modules/` is packaged automatically. The container-based targets package
`git archive HEAD`, so commit first. Each format has a README under
`packaging/`. A man page added to `man/` must also be added to the RPM spec and
`packaging/deb/debian/manpages`; the checker verifies this.

## Pull requests

Keep a change focused, include tests, and update the docs in the same PR. Run
`cargo test` and `docs/check-docs.sh` before pushing, and fill in the pull
request template (`.github/pull_request_template.md`). Pushes to `master` and
tags are done by the maintainer. Report security problems as described in
`SECURITY.md`, not in a public issue; issue templates cover bugs, features and
misclassified risk levels.
