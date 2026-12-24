#!/usr/bin/env bash
# Build the IntentShell package for Arch Linux (and derivatives: Manjaro, EndeavourOS, ...).
#
#   packaging/arch/build-arch.sh                # build in an archlinux container
#   packaging/arch/build-arch.sh --target host  # build on this Arch machine (uses makepkg -s)
#
# The container target needs Docker and works from macOS or Linux (x86_64 image).
# The source tarball is made with `git archive HEAD`, so commit first.
# Output lands in dist/arch/ (override with OUT=...). Set ISH_ARCH_IMAGE to change
# the image, ISH_ARCH_PLATFORM to change the container platform (default linux/amd64:
# the official archlinux image has no arm64 build, so Apple Silicon runs it emulated),
# and ISH_ARCH_DOCKER_ARGS to pass extra flags to `docker run`.
set -euo pipefail

PKGBUILD_REL=packaging/arch/PKGBUILD
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
OUT=${OUT:-$ROOT/dist/arch}
IMAGE=${ISH_ARCH_IMAGE:-docker.io/library/archlinux:latest}
PLATFORM=${ISH_ARCH_PLATFORM:-linux/amd64}

usage() {
    sed -n '2,9p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

# ---- runs inside the build environment (container or host) ------------------
# inner <src_dir> <out_dir> [as-root]: src_dir holds the repo, out_dir holds the tarball.
inner() {
    local src_dir=$1 out_dir=$2 work
    local version
    version=$(sed -n "s/^pkgver=//p" "$src_dir/$PKGBUILD_REL" | head -1)

    work=$(mktemp -d)
    cp "$src_dir"/packaging/arch/{PKGBUILD,intentshell.install} "$work/"
    cp "$out_dir/intentshell-$version.tar.gz" "$work/"
    mkdir -p "$out_dir/pkgs"

    if [ "$(id -u)" -eq 0 ]; then
        # makepkg refuses to run as root: install the toolchain, then build as a throwaway user.
        # --disable-sandbox: pacman's seccomp download sandbox fails under emulated (amd64-on-arm64) containers.
        pacman --disable-sandbox -Syu --noconfirm --needed base-devel rust sudo logrotate  # logrotate: in depends=, which makepkg checks
        useradd -m builder
        chown -R builder "$work"
        chmod 777 "$out_dir/pkgs"
        sudo -u builder env PKGDEST="$out_dir/pkgs" bash -c "cd '$work' && makepkg --noconfirm"
    else
        ( cd "$work" && PKGDEST="$out_dir/pkgs" makepkg -s --noconfirm )
    fi
}

# ---- host side ---------------------------------------------------------------
main() {
    local target=container
    while [ $# -gt 0 ]; do
        case $1 in
            --target) target=${2:-}; shift 2 ;;
            -h|--help) usage 0 ;;
            --inner) shift; inner "$@"; return ;;   # internal
            *) usage 1 ;;
        esac
    done
    case $target in container|arch|host) ;; *) usage 1 ;; esac

    local version
    version=$(sed -n "s/^pkgver=//p" "$ROOT/$PKGBUILD_REL" | head -1)
    mkdir -p "$OUT"

    git -C "$ROOT" -c tar.umask=0022 archive --format=tar.gz --prefix="intentshell-$version/" \
        -o "$OUT/intentshell-$version.tar.gz" HEAD

    if [ "$target" = host ]; then
        command -v makepkg >/dev/null 2>&1 || { echo "makepkg not found (is this an Arch-based system?)" >&2; exit 1; }
        inner "$ROOT" "$OUT"
    else
        command -v docker >/dev/null 2>&1 || { echo "need docker for the container build" >&2; exit 1; }
        # shellcheck disable=SC2086  # ISH_ARCH_DOCKER_ARGS: extra docker flags (proxy, CA bundle)
        docker run --rm --platform "$PLATFORM" ${ISH_ARCH_DOCKER_ARGS:-} \
            -v "$ROOT:/src:ro" -v "$OUT:/out:rw" \
            "$IMAGE" bash /src/packaging/arch/build-arch.sh --inner /src /out
    fi

    echo "Packages written to $OUT/pkgs/"
}

main "$@"
