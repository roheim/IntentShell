#!/usr/bin/env bash
# Start IntentShell (Windows, from Git Bash, MSYS2 or Cygwin).
#
#   ./start-windows.sh [ish options | script.ish ...]
#
# Runs target/release/ish.exe, building it first with build-windows.ps1
# when it is missing or older than the sources. Every argument is passed
# straight to ish, so `./start-windows.sh -c "files --json"` and
# `./start-windows.sh script.ish` work; with no arguments you get the interactive
# shell. Set ISH_BIN to use a different binary and skip the build.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
BIN=${ISH_BIN:-$ROOT/target/release/ish.exe}
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ;; *) echo "start-windows.sh: warning: run this from Git Bash, MSYS2 or Cygwin" >&2 ;; esac
if [ -z "${ISH_BIN:-}" ]; then
    stale=0
    if [ ! -x "$BIN" ]; then
        stale=1
    elif [ -n "$(find "$ROOT/src" "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" -newer "$BIN" -print -quit 2>/dev/null)" ]; then
        stale=1
    fi
    if [ "$stale" = 1 ]; then
        command -v cargo >/dev/null 2>&1 || { echo "start-windows.sh: cargo not found; install Rust from https://rustup.rs (MSVC or GNU toolchain)" >&2; exit 127; }
        PS=$(command -v powershell.exe || command -v pwsh.exe || command -v pwsh || true)
        [ -n "$PS" ] || { echo "start-windows.sh: PowerShell not found; cannot run build-windows.ps1" >&2; exit 127; }
        echo "start-windows.sh: building ish with build-windows.ps1..." >&2
        (cd "$ROOT" && "$PS" -NoProfile -ExecutionPolicy Bypass -File ./build-windows.ps1) >&2
    fi
fi
exec "$BIN" "$@"
