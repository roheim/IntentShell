#!/usr/bin/env bash
# Start IntentShell (macOS).
#
#   ./start-macos.sh [ish options | script.ish ...]
#
# Runs target/release/ish, building it first with build-macos.sh (the "macos" target)
# when it is missing or older than the sources. Every argument is passed
# straight to ish, so `./start-macos.sh -c "files --json"` and
# `./start-macos.sh script.ish` work; with no arguments you get the interactive
# shell. Set ISH_BIN to use a different binary and skip the build.
# After a build it also runs `brew install logrotate` and
# `brew services start logrotate` if needed (ISH_SKIP_LOGROTATE=1 to skip).
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
BIN=${ISH_BIN:-$ROOT/target/release/ish}
[ "$(uname -s)" = Darwin ] || echo "start-macos.sh: warning: this is not macOS; try start-linux.sh" >&2
if [ -z "${ISH_BIN:-}" ]; then
    stale=0
    if [ ! -x "$BIN" ]; then
        stale=1
    elif [ -n "$(find "$ROOT/src" "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" -newer "$BIN" -print -quit 2>/dev/null)" ]; then
        stale=1
    fi
    if [ "$stale" = 1 ]; then
        command -v cargo >/dev/null 2>&1 || { echo "start-macos.sh: cargo not found; install Rust from https://rustup.rs" >&2; exit 127; }
        echo "start-macos.sh: building ish with build-macos.sh..." >&2
        "$ROOT/build-macos.sh" macos >&2
    fi
    # logrotate rotates the ish log (ISH_SKIP_LOGROTATE=1 to skip).
    if [ "$stale" = 1 ] && [ "$(uname -s)" = Darwin ]; then
        "$ROOT/packaging/macos/setup-logrotate.sh"
    fi
fi
exec "$BIN" "$@"
