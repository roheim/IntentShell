#!/usr/bin/env bash
# Build the IntentShell .deb for Debian, Ubuntu and Linux Mint.
#
#   packaging/deb/build-deb.sh --target debian|ubuntu|compat   # build in a container
#   packaging/deb/build-deb.sh --target host            # build on this Debian-based machine
#
# Container targets need Docker and work from macOS or Linux.
# The source tarball is made with `git archive HEAD`, so commit first.
# Output lands in dist/deb/<target>/ (override with OUT=...).
set -euo pipefail

VERSION_FILE=packaging/deb/debian/changelog
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
OUT=${OUT:-$ROOT/dist/deb}

IMAGE_DEBIAN=${ISH_DEB_IMAGE_DEBIAN:-docker.io/library/debian:13}
IMAGE_UBUNTU=${ISH_DEB_IMAGE_UBUNTU:-docker.io/library/ubuntu:24.04}
# compat = oldest glibc we support (Ubuntu 22.04), so one .deb runs on everything newer
IMAGE_COMPAT=${ISH_DEB_IMAGE_COMPAT:-docker.io/library/ubuntu:22.04}

usage() {
    sed -n '2,9p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

# ---- runs inside the build environment (container or host) ------------------
inner() {
    local src_dir=$1 out_dir=$2
    local version work
    version=$(dpkg-parsechangelog -l "$src_dir/$VERSION_FILE" -S Version 2>/dev/null \
        || sed -n '1s/^[^(]*(\([^)]*\)).*/\1/p' "$src_dir/$VERSION_FILE")
    local upstream=${version%-*}

    export DEBIAN_FRONTEND=noninteractive
    if [ "$(id -u)" -ne 0 ]; then SUDO=sudo; else SUDO=; fi
    $SUDO apt-get update
    $SUDO apt-get install -y --no-install-recommends \
        build-essential debhelper fakeroot dpkg-dev ca-certificates tar gzip xz-utils curl cargo iproute2

    # Cargo.lock is format v4 and needs Cargo 1.78+. If the distro's default
    # cargo is older, use a versioned toolchain package (Ubuntu 24.04, Debian
    # 12 backports), and as a last resort install one with rustup.
    cargo_ok() { cargo --version 2>/dev/null | awk '{split($2,v,"."); exit !(v[1]>1 || v[2]>=78)}'; }
    if ! cargo_ok; then
        local v
        for v in 1.85 1.82 1.80 1.78; do
            if $SUDO apt-get install -y --no-install-recommends "cargo-$v" "rustc-$v" >/dev/null 2>&1; then
                export PATH="/usr/lib/rust-$v/bin:$PATH"
                break
            fi
        done
    fi
    if ! cargo_ok; then
        echo "no suitable distro cargo; installing a toolchain with rustup" >&2
        export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
        curl -fsSL "https://static.rust-lang.org/rustup/dist/$(uname -m)-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init
        chmod +x /tmp/rustup-init
        /tmp/rustup-init -y --profile minimal --default-toolchain stable
        export PATH="$CARGO_HOME/bin:$PATH"
    fi
    cargo --version

    work=$(mktemp -d)
    tar -xzf "$out_dir/intentshell-$upstream.tar.gz" -C "$work"
    local tree=$work/intentshell-$upstream
    ( cd "$tree" && CARGO_HOME="$work/cargo-vendor-home" cargo vendor --locked vendor >/dev/null )
    mkdir -p "$tree/.cargo"
    cat > "$tree/.cargo/config.toml" <<'CFG'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
CFG
    cp -r "$src_dir/packaging/deb/debian" "$tree/debian"

    ( cd "$tree" && dpkg-buildpackage -us -uc -b )

    mkdir -p "$out_dir/debs"
    cp "$work"/*.deb "$out_dir/debs/"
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
    version=$(sed -n '1s/^[^(]*(\([^)]*\)).*/\1/p' "$ROOT/$VERSION_FILE")
    local upstream=${version%-*}
    local dest=$OUT/$target
    mkdir -p "$dest"

    git -C "$ROOT" -c tar.umask=0022 archive --format=tar.gz --prefix="intentshell-$upstream/" \
        -o "$dest/intentshell-$upstream.tar.gz" HEAD

    if [ "$target" = host ]; then
        inner "$ROOT" "$dest"
    else
        local image
        case $target in
            debian) image=$IMAGE_DEBIAN ;;
            ubuntu) image=$IMAGE_UBUNTU ;;
            compat) image=$IMAGE_COMPAT ;;
            *) usage 1 ;;
        esac
        command -v docker >/dev/null 2>&1 || { echo "need docker for --target $target" >&2; exit 1; }

        # shellcheck disable=SC2086  # ISH_DEB_DOCKER_ARGS: extra docker flags (proxy, CA bundle)
        docker run --rm ${ISH_DEB_DOCKER_ARGS:-} \
            -v "$ROOT:/src:ro" -v "$dest:/out:rw" \
            "$image" bash /src/packaging/deb/build-deb.sh --inner /src /out
    fi

    echo "Packages written to $dest/debs/"
}

main "$@"
