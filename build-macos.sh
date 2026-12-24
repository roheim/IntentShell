#!/usr/bin/env bash
# Build the macOS artifacts: the .dmg installer, the release tarball, the module packages
# (each also as a .dmg) and one .dmg with ish and every module together.
#
#   ./build-macos.sh [options] [target ...]
#
# A thin wrapper around build.sh. With no target it builds "macos"
# (dist/macos/ish-<version>-macos-<arch>.dmg and .tar.gz), "modules-macos"
# (dist/modules/macos/) and "macos-bundle"
# (dist/macos/ish-with-modules-<version>-macos-<arch>.dmg). Any option or target build.sh accepts is passed
# through, e.g. --universal for an arm64 + x86_64 binary, or --help.
# Needs a Mac with a Rust toolchain.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
targets=(macos modules-macos macos-bundle)
for a in "$@"; do case $a in -h|--help|-l|--list) targets=() ;; -*) ;; *) targets=() ;; esac; done
exec "$ROOT/build.sh" "$@" ${targets[@]+"${targets[@]}"}
