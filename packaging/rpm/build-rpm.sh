#!/usr/bin/env bash
# Build IntentShell RPMs for Fedora, RHEL-family and SUSE.
#
# Usage: packaging/rpm/build-rpm.sh [DISTRO[:RELEASE]]... [options]
#
#   DISTRO is fedora, rhel, sles, host or all. With no DISTRO on a terminal
#   you get a menu. Examples:
#     build-rpm.sh fedora            # Fedora (default release)
#     build-rpm.sh rhel:8 rhel:9     # two RHEL-family releases
#     build-rpm.sh sles:tumbleweed   # openSUSE Tumbleweed
#     build-rpm.sh all               # every default below
#     build-rpm.sh host              # build in place on an RPM-based machine
#   (--target DISTRO[:RELEASE] is accepted as an alias.)
#
# Options:
#   --list        show distros, default releases and images, then exit
#   --no-check    skip `cargo test` in the RPM %check stage
#   -h, --help    this help
#
# Defaults: fedora:44  rhel:9 (AlmaLinux image)  sles:15.6 (openSUSE Leap image)
# Container builds need Docker and work from macOS or Linux.
# The source tarball is `git archive HEAD`, so commit first.
# Output lands in dist/rpm/<distro>-<release>/rpms/ (override with OUT=...).
# Override an image entirely with ISH_RPM_IMAGE_FEDORA / _RHEL / _SLES.
set -euo pipefail

SPEC_REL=packaging/rpm/intentshell.spec
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
OUT=${OUT:-$ROOT/dist/rpm}

DEFAULT_FEDORA=44
DEFAULT_RHEL=9
DEFAULT_SLES=15.6

usage() {
    sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

# image_for DISTRO RELEASE -> container image
image_for() {
    local distro=$1 rel=$2
    case $distro in
        fedora) echo "${ISH_RPM_IMAGE_FEDORA:-registry.fedoraproject.org/fedora:$rel}" ;;
        rhel)   echo "${ISH_RPM_IMAGE_RHEL:-docker.io/library/almalinux:$rel}" ;;
        sles)
            if [ "$rel" = tumbleweed ]; then
                echo "${ISH_RPM_IMAGE_SLES:-docker.io/opensuse/tumbleweed:latest}"
            else
                echo "${ISH_RPM_IMAGE_SLES:-docker.io/opensuse/leap:$rel}"
            fi ;;
        *) return 1 ;;
    esac
}

default_release() {
    case $1 in fedora) echo $DEFAULT_FEDORA ;; rhel) echo $DEFAULT_RHEL ;; sles) echo $DEFAULT_SLES ;; esac
}

list_targets() {
    printf '%-8s %-9s %s\n' DISTRO DEFAULT IMAGE
    local d
    for d in fedora rhel sles; do
        printf '%-8s %-9s %s\n' "$d" "$(default_release $d)" "$(image_for $d "$(default_release $d)")"
    done
    echo "Pick another release with DISTRO:RELEASE, e.g. fedora:43, rhel:10, sles:tumbleweed."
}

menu() {
    echo "Build an RPM for:" >&2
    echo "  1) Fedora $DEFAULT_FEDORA" >&2
    echo "  2) RHEL-family $DEFAULT_RHEL (AlmaLinux)" >&2
    echo "  3) SLES-family $DEFAULT_SLES (openSUSE Leap)" >&2
    echo "  4) All of the above" >&2
    echo "  5) This machine (host)" >&2
    local choice
    read -r -p "Choice [1-5]: " choice
    case $choice in
        1) echo fedora ;; 2) echo rhel ;; 3) echo sles ;; 4) echo all ;; 5) echo host ;;
        *) echo "invalid choice" >&2; exit 1 ;;
    esac
}

# ---- runs inside the build environment (container or host) ------------------
inner() {
    local src_dir=$1 out_dir=$2
    local version
    version=$(awk '/^Version:/ {print $2; exit}' "$src_dir/$SPEC_REL")

    if command -v dnf >/dev/null 2>&1; then
        dnf -y install rpm-build cargo rust gcc tar xz gzip procps diffutils
    elif command -v zypper >/dev/null 2>&1; then
        zypper --non-interactive install --no-recommends rpm-build cargo rust gcc tar xz gzip procps diffutils
    else
        echo "need dnf or zypper (is this an RPM-based system?)" >&2
        exit 1
    fi

    local top work
    top=$(mktemp -d)
    work=$(mktemp -d)
    mkdir -p "$top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}

    cp "$out_dir/intentshell-$version.tar.gz" "$top/SOURCES/"
    tar -xzf "$out_dir/intentshell-$version.tar.gz" -C "$work"
    ( cd "$work/intentshell-$version" && cargo vendor --locked vendor >/dev/null )
    tar -cJf "$top/SOURCES/intentshell-$version-vendor.tar.xz" -C "$work/intentshell-$version" vendor
    cp "$src_dir/$SPEC_REL" "$top/SPECS/"

    local rpmbuild_args=()
    [ "${ISH_RPM_NOCHECK:-0}" = 1 ] && rpmbuild_args+=(--without check)
    rpmbuild --define "_topdir $top" ${rpmbuild_args[@]+"${rpmbuild_args[@]}"} -ba "$top/SPECS/intentshell.spec"

    mkdir -p "$out_dir/rpms"
    find "$top/RPMS" "$top/SRPMS" -name '*.rpm' -exec cp {} "$out_dir/rpms/" \;
}

# ---- host side ---------------------------------------------------------------
build_one() {
    local distro=$1 rel=$2
    local version dest
    version=$(awk '/^Version:/ {print $2; exit}' "$ROOT/$SPEC_REL")
    dest=$OUT/$distro${rel:+-$rel}
    mkdir -p "$dest"

    git -C "$ROOT" -c tar.umask=0022 archive --format=tar.gz --prefix="intentshell-$version/" \
        -o "$dest/intentshell-$version.tar.gz" HEAD

    echo "==> Building intentshell $version for $distro${rel:+ $rel}"
    if [ "$distro" = host ]; then
        inner "$ROOT" "$dest"
    else
        command -v docker >/dev/null 2>&1 || { echo "need docker for '$distro'" >&2; exit 1; }
        local image
        image=$(image_for "$distro" "$rel")
        docker run --rm -e ISH_RPM_NOCHECK="${ISH_RPM_NOCHECK:-0}" \
            -v "$ROOT:/src:ro" -v "$dest:/out:rw" \
            "$image" bash /src/packaging/rpm/build-rpm.sh --inner /src /out
    fi
    echo "==> RPMs for $distro${rel:+ $rel} written to $dest/rpms/"
}

main() {
    local specs=()
    while [ $# -gt 0 ]; do
        case $1 in
            --inner) shift; inner "$@"; return ;;   # internal: runs in the container
            --target) specs+=("${2:?--target needs a value}"); shift 2 ;;
            --list) list_targets; exit 0 ;;
            --no-check) ISH_RPM_NOCHECK=1; export ISH_RPM_NOCHECK; shift ;;
            -h|--help) usage 0 ;;
            -*) echo "unknown option: $1" >&2; usage 1 ;;
            *) specs+=("$1"); shift ;;
        esac
    done

    if [ ${#specs[@]} -eq 0 ]; then
        if [ -t 0 ]; then specs=("$(menu)"); else usage 1; fi
    fi

    # Expand "all", validate everything before building anything.
    local expanded=() s
    for s in "${specs[@]}"; do
        if [ "$s" = all ]; then
            expanded+=(fedora rhel sles)
        else
            expanded+=("$s")
        fi
    done
    for s in "${expanded[@]}"; do
        case ${s%%:*} in
            fedora|rhel|sles|host) ;;
            *) echo "unknown distro '$s' (use fedora, rhel, sles, host, all)" >&2; exit 1 ;;
        esac
        if [ "${s%%:*}" = host ] && [ "$s" != host ]; then
            echo "'host' takes no release" >&2; exit 1
        fi
    done

    if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
        echo "warning: uncommitted changes are NOT included (build uses git archive HEAD)" >&2
    fi

    for s in "${expanded[@]}"; do
        local distro=${s%%:*} rel=""
        if [ "$distro" != host ]; then
            rel=${s#*:}
            [ "$rel" = "$s" ] && rel=$(default_release "$distro")
        fi
        build_one "$distro" "$rel"
    done
}

main "$@"
