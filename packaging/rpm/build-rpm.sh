#!/usr/bin/env bash
# Build IntentShell RPMs for Fedora, RHEL-family and SUSE.
#
#   packaging/rpm/build-rpm.sh --target fedora|rhel|sles   # build in a container
#   packaging/rpm/build-rpm.sh --target host               # build on this RPM-based machine
#
# Container targets need podman or docker and work from macOS or Linux.
# The source tarball is made with `git archive HEAD`, so commit first.
# Output lands in dist/rpm/<target>/ (override with OUT=...).
set -euo pipefail

SPEC_REL=packaging/rpm/intentshell.spec
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
OUT=${OUT:-$ROOT/dist/rpm}

IMAGE_FEDORA=${ISH_RPM_IMAGE_FEDORA:-registry.fedoraproject.org/fedora:latest}
IMAGE_RHEL=${ISH_RPM_IMAGE_RHEL:-docker.io/library/almalinux:9}
IMAGE_SLES=${ISH_RPM_IMAGE_SLES:-docker.io/opensuse/leap:15.6}

usage() {
    sed -n '2,10p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

# ---- runs inside the build environment (container or host) ------------------
inner() {
    local src_dir=$1 out_dir=$2
    local version
    version=$(awk '/^Version:/ {print $2; exit}' "$src_dir/$SPEC_REL")

    if command -v dnf >/dev/null 2>&1; then
        dnf -y install rpm-build cargo rust gcc tar xz gzip
    elif command -v zypper >/dev/null 2>&1; then
        zypper --non-interactive install --no-recommends rpm-build cargo rust gcc tar xz gzip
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

    rpmbuild --define "_topdir $top" -ba "$top/SPECS/intentshell.spec"

    mkdir -p "$out_dir/rpms"
    find "$top/RPMS" "$top/SRPMS" -name '*.rpm' -exec cp {} "$out_dir/rpms/" \;
}

# ---- host side ---------------------------------------------------------------
main() {
    local target=""
    while [ $# -gt 0 ]; do
        case $1 in
            --target) target=${2:-}; shift 2 ;;
            -h|--help) usage 0 ;;
            --inner) shift; inner "$@"; return ;;   # internal
            *) usage 1 ;;
        esac
    done
    [ -n "$target" ] || usage 1

    local version
    version=$(awk '/^Version:/ {print $2; exit}' "$ROOT/$SPEC_REL")
    local dest=$OUT/$target
    mkdir -p "$dest"

    git -C "$ROOT" archive --format=tar.gz --prefix="intentshell-$version/" \
        -o "$dest/intentshell-$version.tar.gz" HEAD

    if [ "$target" = host ]; then
        inner "$ROOT" "$dest"
    else
        local image engine mount_opts=""
        case $target in
            fedora) image=$IMAGE_FEDORA ;;
            rhel)   image=$IMAGE_RHEL ;;
            sles)   image=$IMAGE_SLES ;;
            *) usage 1 ;;
        esac
        if command -v podman >/dev/null 2>&1; then engine=podman; mount_opts=",Z"
        elif command -v docker >/dev/null 2>&1; then engine=docker
        else echo "need podman or docker for --target $target" >&2; exit 1; fi

        "$engine" run --rm \
            -v "$ROOT:/src:ro$mount_opts" -v "$dest:/out:rw$mount_opts" \
            "$image" bash /src/packaging/rpm/build-rpm.sh --inner /src /out
    fi

    echo "RPMs written to $dest/rpms/"
}

main "$@"
