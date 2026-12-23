#!/usr/bin/env bash
# Build the Linux packages: .deb, RPMs (Fedora, RHEL family, SUSE), Arch,
# and the per-module packages for those formats.
#
#   ./build-linux.sh [options] [target ...]
#
# A thin wrapper around build.sh. With no target it builds deb, fedora, rhel,
# sles, arch, modules-deb, modules-rpm and modules-arch into dist/. Any option
# or target build.sh accepts is passed through (e.g. "debian", "ubuntu",
# "modules-aur", --fail-fast, --list, --help); naming targets replaces the
# default set. Needs docker and git, and packages `git archive HEAD`, so
# commit your changes first.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
targets=(deb fedora rhel sles arch modules-deb modules-rpm modules-arch)
for a in "$@"; do case $a in -h|--help|-l|--list) targets=() ;; -*) ;; *) targets=() ;; esac; done
exec "$ROOT/build.sh" "$@" ${targets[@]+"${targets[@]}"}
