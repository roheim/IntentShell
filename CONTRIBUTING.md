# Contributing to IntentShell

Thanks for helping out. Bug reports, docs fixes and small features are all welcome.

## Getting started

```bash
cargo build --release   # binary at target/release/ish
cargo test              # all tests (tests/intentshell_tests.rs and the module tests)
docs/check-docs.sh      # docs vs code
cargo clippy --all-targets   # CI runs these two as an advisory job
cargo fmt
```

Read `docs/src/development.md` and `AGENTS.md` for the architecture. A few rules:

- The only dependencies are `libc`, `serde` and `serde_json`. Extend existing
  modules rather than adding crates.
- Platform-specific code lives in `src/sys`. Builtin output goes through `ioctx`.
- New builtins must be added to `BUILTINS` in `src/builtins.rs`.
- Modules that need new core hooks add them; existing hooks never change.
- Update `README.md` and `docs/` for user-facing changes (`docs/check-docs.sh`
  checks docs against the code).

## Pull requests

1. Fork and branch from `master`.
2. Add or update tests for behaviour changes.
3. Make sure `cargo test` passes on your platform.
4. Fill in the pull request template and keep the change focused.

Security problems: see [SECURITY.md](SECURITY.md), not a public issue.

By contributing you agree your work is licensed under GPL-2.0-only, like the project.
