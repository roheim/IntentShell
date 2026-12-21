#!/usr/bin/env bash
# Build IntentShell for every supported target.
#
#   ./build.sh [options] [target ...]
#
# Targets (default: all of them):
#   macos    native release build on a Mac -> dist/macos/ish-<version>-macos-<arch>.tar.gz
#   fedora   RPMs built in a Docker Fedora container -> dist/rpm/fedora/rpms/
#   rhel     RPMs built in an AlmaLinux 9 container -> dist/rpm/rhel/rpms/
#   sles     RPMs built in an openSUSE Leap 15.6 container -> dist/rpm/sles/rpms/
#   deb      one .deb for Debian 12+, Ubuntu 22.04+ and Linux Mint 21+ (built on Ubuntu 22.04
#            in Docker) -> dist/deb/compat/debs/
#   debian   .deb built on Debian 13 (only needed if you want a distro-native build)
#   ubuntu   .deb built on Ubuntu 24.04 (likewise)
#
# Options:
#   -t, --target LIST   comma-separated targets (same as positional arguments)
#   -u, --universal     macOS: build arm64 + x86_64 and join them with lipo
#   -l, --list          list targets and whether each can run on this machine
#   -k, --keep-going    (default) build the remaining targets after a failure
#   -x, --fail-fast     stop at the first failure
#   -h, --help          show this help
#
# Targets that cannot run here (macos on Linux, RPM/deb targets without
# docker) are skipped when you build "all", and fail when you name them.
# "all" builds macos, fedora, rhel, sles and deb (debian/ubuntu are opt-in).
# RPM and deb targets package `git archive HEAD`, so commit your changes first.
# Exit status is non-zero if any selected target failed.
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$ROOT"
DIST=${DIST:-$ROOT/dist}
ALL_TARGETS=(macos fedora rhel sles deb)
KNOWN_TARGETS=(macos fedora rhel sles deb debian ubuntu)

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    B=$'\033[1m'; G=$'\033[32m'; R=$'\033[31m'; Y=$'\033[33m'; N=$'\033[0m'
else
    B=; G=; R=; Y=; N=
fi

usage() { sed -n '2,28p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
log()  { printf '%s==>%s %s\n' "$B" "$N" "$*"; }
die()  { printf '%serror:%s %s\n' "$R" "$N" "$*" >&2; exit 2; }

version() { awk -F'"' '/^version *=/ {print $2; exit}' "$ROOT/Cargo.toml"; }
# can_run <target>: prints a reason and returns 1 if the target is unavailable.
can_run() {
    case $1 in
        macos)
            [ "$(uname -s)" = Darwin ] || { echo "needs macOS (this is $(uname -s))"; return 1; }
            command -v cargo >/dev/null 2>&1 || { echo "cargo not found (install Rust: https://rustup.rs)"; return 1; }
            if [ "$UNIVERSAL" = 1 ]; then
                command -v rustup >/dev/null 2>&1 || { echo "--universal needs rustup for the extra target"; return 1; }
                command -v lipo >/dev/null 2>&1 || { echo "lipo not found (install Xcode command line tools)"; return 1; }
            fi ;;
        fedora|rhel|sles|deb|debian|ubuntu)
            command -v docker >/dev/null 2>&1 || { echo "needs docker"; return 1; }
            command -v git >/dev/null 2>&1 || { echo "git not found"; return 1; }
            git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1 || { echo "not a git checkout"; return 1; } ;;
    esac
}

build_macos() {
    local ver arch out stage
    ver=$(version); out=$DIST/macos
    mkdir -p "$out"
    if [ "$UNIVERSAL" = 1 ]; then
        rustup target add aarch64-apple-darwin x86_64-apple-darwin || return 1
        cargo build --release --locked --target aarch64-apple-darwin || return 1
        cargo build --release --locked --target x86_64-apple-darwin || return 1
        stage=$(mktemp -d)
        lipo -create -output "$stage/ish" \
            target/aarch64-apple-darwin/release/ish target/x86_64-apple-darwin/release/ish || return 1
        arch=universal
    else
        cargo build --release --locked || return 1
        stage=$(mktemp -d)
        cp target/release/ish "$stage/ish"
        arch=$(uname -m)
    fi
    cp LICENSE README.md "$stage/"
    local tarball="$out/ish-$ver-macos-$arch.tar.gz"
    tar -czf "$tarball" -C "$stage" ish LICENSE README.md || return 1
    rm -rf "$stage"
    ARTIFACT="$tarball"
}

build_rpm() {
    if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
        printf '%swarning:%s uncommitted changes are NOT included (RPMs use git archive HEAD)\n' "$Y" "$N"
    fi
    OUT=$DIST/rpm "$ROOT/packaging/rpm/build-rpm.sh" --target "$1" || return 1
    ARTIFACT="$DIST/rpm/$1/rpms/"
}

build_deb() {
    if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
        printf '%swarning:%s uncommitted changes are NOT included (debs use git archive HEAD)\n' "$Y" "$N"
    fi
    local dtarget=$1
    [ "$1" = deb ] && dtarget=compat
    OUT=$DIST/deb "$ROOT/packaging/deb/build-deb.sh" --target "$dtarget" || return 1
    ARTIFACT="$DIST/deb/$dtarget/debs/"
}

# ---- argument parsing ---------------------------------------------------------
UNIVERSAL=0; FAIL_FAST=0; LIST=0; REQUESTED=()
while [ $# -gt 0 ]; do
    case $1 in
        -t|--target) [ $# -ge 2 ] || usage 2; IFS=, read -r -a more <<<"$2"; REQUESTED+=("${more[@]}"); shift 2 ;;
        -u|--universal) UNIVERSAL=1; shift ;;
        -l|--list) LIST=1; shift ;;
        -k|--keep-going) FAIL_FAST=0; shift ;;
        -x|--fail-fast) FAIL_FAST=1; shift ;;
        -h|--help) usage 0 ;;
        all) REQUESTED+=("${ALL_TARGETS[@]}"); shift ;;
        macos|fedora|rhel|sles|deb|debian|ubuntu) REQUESTED+=("$1"); shift ;;
        *) printf 'unknown argument: %s\n\n' "$1" >&2; usage 2 ;;
    esac
done

if [ "$LIST" = 1 ]; then
    for t in "${KNOWN_TARGETS[@]}"; do
        if reason=$(can_run "$t"); then printf '%-8s %savailable%s\n' "$t" "$G" "$N"
        else printf '%-8s %sunavailable%s: %s\n' "$t" "$Y" "$N" "$reason"; fi
    done
    exit 0
fi

EXPLICIT=1
if [ ${#REQUESTED[@]} -eq 0 ]; then REQUESTED=("${ALL_TARGETS[@]}"); EXPLICIT=0; fi
# de-duplicate, preserving order
TARGETS=(); for t in "${REQUESTED[@]}"; do
    case " ${TARGETS[*]-} " in *" $t "*) ;; *) TARGETS+=("$t") ;; esac
done
for t in "${TARGETS[@]}"; do
    case " ${KNOWN_TARGETS[*]} " in *" $t "*) ;; *) die "unknown target: $t (use ${KNOWN_TARGETS[*]})" ;; esac
done

# ---- run -----------------------------------------------------------------------
declare -a RESULT_NAME RESULT_STATUS RESULT_NOTE
record() { RESULT_NAME+=("$1"); RESULT_STATUS+=("$2"); RESULT_NOTE+=("$3"); }

log "IntentShell $(version): building ${TARGETS[*]}"
FAILED=0
for t in "${TARGETS[@]}"; do
    echo
    log "[$t]"
    if ! reason=$(can_run "$t"); then
        if [ "$EXPLICIT" = 1 ]; then
            printf '%sFAILED%s  %s\n' "$R" "$N" "$reason"; record "$t" FAIL "$reason"; FAILED=1
            [ "$FAIL_FAST" = 1 ] && break
        else
            printf '%sSKIPPED%s %s\n' "$Y" "$N" "$reason"; record "$t" SKIP "$reason"
        fi
        continue
    fi
    ARTIFACT=""; start=$SECONDS
    case $t in macos) build_macos ;; deb|debian|ubuntu) build_deb "$t" ;; *) build_rpm "$t" ;; esac
    rc=$?
    took=$((SECONDS - start))
    if [ $rc -eq 0 ]; then
        printf '%sOK%s      %s (%ss)\n' "$G" "$N" "$ARTIFACT" "$took"; record "$t" OK "$ARTIFACT"
    else
        printf '%sFAILED%s  exit %s after %ss\n' "$R" "$N" "$rc" "$took"; record "$t" FAIL "exit $rc"; FAILED=1
        [ "$FAIL_FAST" = 1 ] && break
    fi
done

echo
log "Summary"
for i in "${!RESULT_NAME[@]}"; do
    case ${RESULT_STATUS[$i]} in
        OK)   c=$G ;; SKIP) c=$Y ;; *) c=$R ;;
    esac
    printf '  %-8s %s%-7s%s %s\n' "${RESULT_NAME[$i]}" "$c" "${RESULT_STATUS[$i]}" "$N" "${RESULT_NOTE[$i]}"
done
exit $FAILED
