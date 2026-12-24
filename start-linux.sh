#!/usr/bin/env bash
# Start IntentShell (Linux).
#
#   ./start-linux.sh [ish options | script.ish ...]
#
# Runs target/release/ish, building it first with `cargo build --release`
# when it is missing or older than the sources. Every argument is passed
# straight to ish, so `./start-linux.sh -c "files --json"` and
# `./start-linux.sh script.ish` work; with no arguments you get the interactive
# shell. Set ISH_BIN to use a different binary and skip the build.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
BIN=${ISH_BIN:-$ROOT/target/release/ish}
[ "$(uname -s)" = Linux ] || echo "start-linux.sh: warning: this is not Linux; try start-macos.sh" >&2
if [ -z "${ISH_BIN:-}" ]; then
    stale=0
    if [ ! -x "$BIN" ]; then
        stale=1
    elif [ -n "$(find "$ROOT/src" "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" -newer "$BIN" -print -quit 2>/dev/null)" ]; then
        stale=1
    fi
    if [ "$stale" = 1 ]; then
        command -v cargo >/dev/null 2>&1 || { echo "start-linux.sh: cargo not found; install Rust from https://rustup.rs or your package manager" >&2; exit 127; }
        echo "start-linux.sh: building ish..." >&2
        (cd "$ROOT" && cargo build --release --locked) >&2
    fi
fi
if ! PATH="$PATH:/usr/sbin:/sbin" command -v logrotate >/dev/null 2>&1; then
    echo "start-linux.sh: note: logrotate is not installed, so the ish log will not be rotated (install the 'logrotate' package)" >&2
fi
exec "$BIN" "$@"
