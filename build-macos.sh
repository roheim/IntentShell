#!/usr/bin/env bash
# Build the IntentShell macOS release tarball.
#
#   ./build-macos.sh [options]
#
# Produces dist/macos/ish-<version>-macos-<arch>.tar.gz containing the `ish`
# binary, LICENSE, README.md and the man pages (man/man1, man/man5, man/man7).
# <arch> is the host architecture (arm64 or x86_64), or "universal" with
# --universal.
#
# Options:
#   -u, --universal         build arm64 + x86_64 and join them with lipo
#                           (needs rustup and the Xcode command line tools)
#   -o, --output-dir DIR    where to put the tarball (default: $DIST/macos,
#                           DIST defaults to ./dist)
#       --artifact-file F   write the tarball path to file F (used by build.sh)
#   -h, --help              show this help
#
# Requires macOS and a Rust toolchain (https://rustup.rs). Builds use
# `cargo build --release --locked`, so Cargo.lock must be up to date.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$ROOT"

UNIVERSAL=0
OUT=${DIST:-$ROOT/dist}/macos
ARTIFACT_FILE=

usage() { sed -n '2,20p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
die()   { printf 'error: %s\n' "$*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case $1 in
        -u|--universal) UNIVERSAL=1; shift ;;
        -o|--output-dir) [ $# -ge 2 ] || usage 2; OUT=$2; shift 2 ;;
        --artifact-file) [ $# -ge 2 ] || usage 2; ARTIFACT_FILE=$2; shift 2 ;;
        -h|--help) usage 0 ;;
        *) printf 'unknown argument: %s\n\n' "$1" >&2; usage 2 ;;
    esac
done

[ "$(uname -s)" = Darwin ] || die "needs macOS (this is $(uname -s))"
command -v cargo >/dev/null 2>&1 || die "cargo not found (install Rust: https://rustup.rs)"
if [ "$UNIVERSAL" = 1 ]; then
    command -v rustup >/dev/null 2>&1 || die "--universal needs rustup for the extra target"
    command -v lipo >/dev/null 2>&1 || die "lipo not found (install the Xcode command line tools)"
fi

VERSION=$(awk -F'"' '/^version *=/ {print $2; exit}' Cargo.toml)
[ -n "$VERSION" ] || die "could not read version from Cargo.toml"

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT

if [ "$UNIVERSAL" = 1 ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --locked --target aarch64-apple-darwin
    cargo build --release --locked --target x86_64-apple-darwin
    lipo -create -output "$STAGE/ish" \
        target/aarch64-apple-darwin/release/ish target/x86_64-apple-darwin/release/ish
    ARCH=universal
else
    cargo build --release --locked
    cp target/release/ish "$STAGE/ish"
    ARCH=$(uname -m)
fi

cp LICENSE README.md "$STAGE/"
for section in 1 5 7; do
    mkdir -p "$STAGE/man/man$section"
    cp man/*."$section" "$STAGE/man/man$section/"
done
mkdir -p "$OUT"
TARBALL=$OUT/ish-$VERSION-macos-$ARCH.tar.gz
tar -czf "$TARBALL" -C "$STAGE" ish LICENSE README.md man

[ -z "$ARTIFACT_FILE" ] || printf '%s\n' "$TARBALL" >"$ARTIFACT_FILE"
echo "built $TARBALL"
