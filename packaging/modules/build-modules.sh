#!/usr/bin/env bash
# Build one install package per IntentShell module.
#
#   packaging/modules/build-modules.sh --format deb|rpm|arch|macos|aur [options] [MODULE ...]
#   packaging/modules/build-modules.sh --list
#
# Every directory under modules/ that holds a module.ish becomes its own package
# named ish-module-<name>, so a new module needs no packaging changes. Nothing
# here is listed per module: the description and version come from the
# "# description:" and "# version:" header lines of module.ish.
#
# A script module's package is architecture independent. A native module (a
# directory with a main.rs and a [[bin]] ish-module-NAME in the root Cargo.toml,
# see docs/src/modules.md) is compiled with cargo and its package is for one CPU
# architecture; it ships NAME/module.ish (only the headers) and NAME/module.bin.
# Each package depends on the core
# `intentshell` package and installs the module directory into the system-wide
# module path the shell searches (/usr/lib/ish/modules on Linux, and
# /usr/local/share/ish/modules on macOS). It never enables the module: the user
# runs `module enable NAME` in ish.
#
# Formats:
#   deb    ish-module-NAME_VERSION-1_all.deb          (built in an Ubuntu 22.04 container)
#   rpm    ish-module-NAME-VERSION-1.noarch.rpm       (AlmaLinux 9 container; one RPM for
#                                                      Fedora, RHEL family and SUSE)
#   arch   ish-module-NAME-VERSION-1-any.pkg.tar.zst  (archlinux container)
#   macos  ish-module-NAME-VERSION-macos.tar.gz (extract into /usr/local), plus a
#          .pkg installer when run on a Mac with pkgbuild
#   aur    PKGBUILD + .SRCINFO per module for the AUR, sourced from the GitHub
#          release tag (generated only; nothing is published)
#
# Options:
#   --format F      package format (required unless --list)
#   --list          list the modules found and their versions, then exit
#   -h, --help      show this help
# Environment:
#   MODULES_DIR     modules source directory (default <repo>/modules)
#   OUT             output directory (default <repo>/dist/modules/<format>)
#   ISH_MODULE_IMAGE_DEB / _RPM / _ARCH   container images
#   ISH_MODULE_DOCKER_ARGS                extra flags for `docker run` (proxy, CA bundle)
#   ISH_MODULE_CORE_MIN   minimum core version to require, e.g. 0.5.0 (default: any)
#   ISH_MODULE_TAG        git tag the AUR package downloads (default v<Cargo.toml version>)
#
# Container formats need Docker and work from macOS or Linux. The sources are
# read from the working tree, not from `git archive`. Native modules are built
# inside the container (a Rust toolchain is installed with rustup when the
# container has none) and so match its libc: the deb is built on Ubuntu 22.04
# and runs on Debian 12+/Ubuntu 22.04+, the rpm on AlmaLinux 9 and newer.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
MODULES_DIR=${MODULES_DIR:-$ROOT/modules}
URL=https://github.com/roheim/IntentShell
MAINTAINER='roheim <297956+roheim@users.noreply.github.com>'
LIBDIR=usr/lib/ish/modules          # Linux system module directory (relative to /)
MACDIR=usr/local/share/ish/modules  # macOS system module directory (relative to /)

IMAGE_DEB=${ISH_MODULE_IMAGE_DEB:-docker.io/library/ubuntu:22.04}
IMAGE_RPM=${ISH_MODULE_IMAGE_RPM:-docker.io/library/almalinux:9}
IMAGE_ARCH=${ISH_MODULE_IMAGE_ARCH:-docker.io/library/archlinux:latest}
PLATFORM_ARCH=${ISH_ARCH_PLATFORM:-linux/amd64}   # the archlinux image is amd64-only

usage() { sed -n '2,42p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
die()   { printf 'error: %s\n' "$*" >&2; exit 1; }

# ---- module metadata ----------------------------------------------------------
# header_field FILE NAME: value of a leading "# NAME: value" comment line.
header_field() {
    awk -v key="$2" '
        /^#/ { l = $0; sub(/^#[ \t]*/, "", l)
               if (index(l, key ":") == 1) { sub(/^[^:]*:[ \t]*/, "", l); sub(/[ \t]+$/, "", l); print l; exit }
               next }
        /^[ \t]*$/ { next }
        { exit }' "$1"
}

# discover DIR [NAME...]: print the module names to package, one per line.
discover() {
    local dir=$1 d n; shift
    if [ $# -gt 0 ]; then
        for n in "$@"; do
            [ -f "$dir/$n/module.ish" ] || die "no module '$n' (expected $dir/$n/module.ish)"
            printf '%s\n' "$n"
        done
        return
    fi
    for d in "$dir"/*/; do
        [ -f "${d}module.ish" ] || continue
        basename "$d"
    done
}

# load_meta NAME: set pkg, version, desc for module NAME (validates them).
load_meta() {
    local name=$1 file=$MODS/$1/module.ish
    [[ $name =~ ^[a-z0-9][a-z0-9._-]*$ ]] \
        || die "module name '$name' must be lowercase letters, digits, '.', '_' or '-'"
    pkg=ish-module-${name//_/-}
    version=$(header_field "$file" version)
    desc=$(header_field "$file" description)
    [ -n "$version" ] || die "$name: module.ish needs a '# version: X.Y.Z' header line"
    [[ $version =~ ^[0-9]+(\.[0-9A-Za-z]+)*$ ]] \
        || die "$name: version '$version' must look like 1.2.3 (digits and dots; no '-')"
    [ -n "$desc" ] || desc="IntentShell module $name"
    desc=${desc//$'\r'/}
    native=0
    [ -f "$MODS/$name/main.rs" ] && native=1
    return 0
}

# ---- native modules -----------------------------------------------------------
NATIVE_OUT=${NATIVE_OUT:-}   # where built module.bin files are collected: NATIVE_OUT/NAME/module.bin

# cargo_ok: a cargo new enough for the modules (1.78+) is on PATH.
cargo_ok() { cargo --version 2>/dev/null | awk '{split($2,v,"."); exit !(v[1]>1 || v[2]>=78)}'; }

ensure_rust() {
    cargo_ok && return 0
    echo "installing a Rust toolchain with rustup" >&2
    export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
    curl -fsSL "https://static.rust-lang.org/rustup/dist/$(uname -m)-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init
    chmod +x /tmp/rustup-init
    /tmp/rustup-init -y --profile minimal --default-toolchain stable >/dev/null
    export PATH="$CARGO_HOME/bin:$PATH"
    cargo_ok || die "no usable cargo"
}

# build_native NAME: compile bin ish-module-NAME into $NATIVE_OUT/NAME/module.bin. The
# tree is copied first because /src is read-only in the containers.
build_native() {
    local name=$1 src
    [ -x "$NATIVE_OUT/$name/module.bin" ] && return 0
    src=$(mktemp -d)
    ( cd "$ROOT" && tar --exclude=./target --exclude=./.git --exclude=./dist -cf - . ) | tar -xf - -C "$src"
    ( cd "$src" && cargo build --release --locked --bin "ish-module-$name" ) || die "cargo build failed for module $name"
    mkdir -p "$NATIVE_OUT/$name"
    install -m755 "$src/target/release/ish-module-$name" "$NATIVE_OUT/$name/module.bin"
    rm -rf "$src"
}

core_dep_deb()  { if [ -n "${ISH_MODULE_CORE_MIN:-}" ]; then echo "intentshell (>= $ISH_MODULE_CORE_MIN)"; else echo intentshell; fi; }
core_dep_rpm()  { if [ -n "${ISH_MODULE_CORE_MIN:-}" ]; then echo "intentshell >= $ISH_MODULE_CORE_MIN"; else echo intentshell; fi; }
core_dep_arch() { if [ -n "${ISH_MODULE_CORE_MIN:-}" ]; then echo "intentshell>=$ISH_MODULE_CORE_MIN"; else echo intentshell; fi; }

# stage_tree NAME ROOTDIR SUBDIR: copy the module into ROOTDIR/SUBDIR/NAME with
# root-friendly modes (dirs 755, files 644).
stage_tree() {
    local name=$1 root=$2 sub=$3
    mkdir -p "$root/$sub"
    if [ "${native:-0}" = 1 ]; then
        # only the header file and the binary: the Rust sources stay out of the package
        mkdir -p "$root/$sub/$name"
        cp "$MODS/$name/module.ish" "$root/$sub/$name/module.ish"
        cp "$NATIVE_OUT/$name/module.bin" "$root/$sub/$name/module.bin"
    else
        cp -R "$MODS/$name" "$root/$sub/$name"
    fi
    find "$root/$sub/$name" -type d -exec chmod 755 {} +
    find "$root/$sub/$name" -type f -exec chmod 644 {} +
    [ -f "$root/$sub/$name/module.bin" ] && chmod 755 "$root/$sub/$name/module.bin"
    return 0
}

# ---- per-format builders (run inside the container or on the host) ------------
build_deb() {
    local name=$1 out=$2 w
    load_meta "$name"
    w=$(mktemp -d)
    stage_tree "$name" "$w/root" "$LIBDIR"
    install -Dm644 "$ROOT/LICENSE" "$w/root/usr/share/doc/$pkg/copyright"
    mkdir -p "$w/root/DEBIAN"
    local kb debarch=all
    [ "$native" = 1 ] && debarch=$(dpkg --print-architecture)
    kb=$(du -sk "$w/root/usr" | cut -f1)
    cat > "$w/root/DEBIAN/control" <<EOF
Package: $pkg
Version: $version-1
Section: shells
Priority: optional
Architecture: $debarch
Maintainer: $MAINTAINER
Depends: $(core_dep_deb)
Installed-Size: $kb
Homepage: $URL
Description: $desc
 IntentShell (ish) module "$name". Installed into /usr/lib/ish/modules.
 It is not enabled automatically: run "module enable $name" in ish.
EOF
    chmod 755 "$w/root/DEBIAN"
    mkdir -p "$out"
    dpkg-deb --root-owner-group -Zxz --build "$w/root" "$out/${pkg}_${version}-1_${debarch}.deb" >/dev/null
    rm -rf "$w"
    echo "built $out/${pkg}_${version}-1_${debarch}.deb"
}

build_rpm() {
    local name=$1 out=$2 w buildarch=
    load_meta "$name"
    [ "$native" = 1 ] || buildarch="BuildArch:      noarch"
    w=$(mktemp -d)
    stage_tree "$name" "$w/stage" "$LIBDIR"
    cp "$ROOT/LICENSE" "$w/LICENSE"
    cat > "$w/$pkg.spec" <<EOF
# One RPM for Fedora, the RHEL family and SUSE (noarch for script modules).
%global debug_package %{nil}
# gzip payload: readable by every rpm in the supported distros
%global _binary_payload w9.gzdio
%global _build_id_links none
%global __os_install_post %{nil}

Name:           $pkg
Version:        $version
Release:        1
Summary:        $desc
License:        GPL-2.0-only
URL:            $URL
$buildarch
Requires:       $(core_dep_rpm)

%description
IntentShell (ish) module "$name". It is installed into /usr/lib/ish/modules and
is not enabled automatically: run "module enable $name" in ish.

%install
mkdir -p %{buildroot}
cp -a $w/stage/. %{buildroot}/
install -Dpm0644 $w/LICENSE %{buildroot}%{_licensedir}/%{name}/LICENSE

%files
%defattr(-,root,root,-)
%license %{_licensedir}/%{name}/LICENSE
%dir /usr/lib/ish
%dir /usr/lib/ish/modules
/usr/lib/ish/modules/$name

%changelog
* $(LC_ALL=C date '+%a %b %d %Y') roheim <297956+roheim@users.noreply.github.com> - $version-1
- Package the $name module
EOF
    mkdir -p "$out"
    rpmbuild -bb --define "_topdir $w/rpmbuild" --define "_rpmdir $w/rpms" "$w/$pkg.spec" >"$w/rpmbuild.log" 2>&1 \
        || { cat "$w/rpmbuild.log" >&2; return 1; }
    find "$w/rpms" -name '*.rpm' -exec cp {} "$out/" \;
    rm -rf "$w"
    echo "built $out/$pkg-$version-1.$([ "$native" = 1 ] && uname -m || echo noarch).rpm"
}

# arch_pkgbuild NAME MODE: write ./PKGBUILD in the current dir. MODE local: sources
# a tarball built here; MODE aur: sources the GitHub release tag.
arch_pkgbuild() {
    local name=$1 mode=$2 dep tag
    dep=$(core_dep_arch)
    {
        printf '# Maintainer: %s\n\n' "$MAINTAINER"
        printf 'pkgname=%s\npkgver=%s\npkgrel=1\n' "$pkg" "$version"
        printf "pkgdesc='%s'\n" "${desc//\'/}"
        local archs="'any'"
        if [ "$native" = 1 ]; then archs="'$(uname -m)'"; [ "$mode" = aur ] && archs="'x86_64' 'aarch64'"; fi
        printf "arch=(%s)\nurl='%s'\nlicense=('GPL-2.0-only')\ndepends=('%s')\n" "$archs" "$URL" "$dep"
        [ "$native" = 1 ] && [ "$mode" = aur ] && printf "makedepends=('cargo')\n"
        if [ "$mode" = aur ]; then
            tag=${ISH_MODULE_TAG:-v$(awk -F'"' '/^version *=/ {print $2; exit}' "$ROOT/Cargo.toml")}
            printf '_tag=%s\n' "$tag"
            printf 'source=("ish-${_tag}.tar.gz::$url/archive/refs/tags/${_tag}.tar.gz")\n'
            printf "sha256sums=('SKIP')  # run updpkgsums once the tag exists\n"
            if [ "$native" = 1 ]; then
                printf '\nbuild() {\n  cd "$srcdir/IntentShell-${_tag#v}"\n  cargo build --release --locked --bin ish-module-%s\n}\n' "$name"
                printf '\npackage() {\n  cd "$srcdir/IntentShell-${_tag#v}"\n'
                printf '  install -Dm644 modules/%s/module.ish "$pkgdir/usr/lib/ish/modules/%s/module.ish"\n' "$name" "$name"
                printf '  install -Dm755 target/release/ish-module-%s "$pkgdir/usr/lib/ish/modules/%s/module.bin"\n' "$name" "$name"
            else
                printf '\npackage() {\n  cd "$srcdir/IntentShell-${_tag#v}"\n'
                printf '  find modules/%s -type f -exec install -Dm644 {} "$pkgdir/usr/lib/ish/{}" \\;\n' "$name"
            fi
            printf '  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"\n'
        else
            printf 'source=("$pkgname-$pkgver.tar.gz")\n'
            printf "sha256sums=('%s')\n" "$(sha256sum "$pkg-$version.tar.gz" | cut -d' ' -f1)"
            printf '\npackage() {\n  cd "$srcdir"\n'
            printf '  find %s -type f -exec install -Dm644 {} "$pkgdir/usr/lib/ish/modules/{}" \\;\n' "$name"
            [ "$native" = 1 ] && printf '  chmod 755 "$pkgdir/usr/lib/ish/modules/%s/module.bin"\n' "$name"
            printf '  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"\n'
        fi
        printf '}\n'
    } > PKGBUILD
}

build_arch() {   # runs as a non-root user (makepkg refuses root)
    local name=$1 out=$2 w
    load_meta "$name"
    w=$(mktemp -d)
    stage_tree "$name" "$w/files" .
    cp "$ROOT/LICENSE" "$w/files/LICENSE"
    ( cd "$w/files" && tar -czf "$w/$pkg-$version.tar.gz" "$name" LICENSE )
    ( cd "$w" && arch_pkgbuild "$name" local && PKGDEST="$out" makepkg -f --noconfirm --nodeps )  # intentshell is not in the builder's repos; depends= is still recorded
    rm -rf "$w"
}

build_aur() {
    local name=$1 out=$2 w
    load_meta "$name"
    w=$(mktemp -d)
    ( cd "$w" && arch_pkgbuild "$name" aur && makepkg --printsrcinfo > .SRCINFO )
    mkdir -p "$out/$pkg"
    cp "$w/PKGBUILD" "$w/.SRCINFO" "$out/$pkg/"
    rm -rf "$w"
    echo "wrote $out/$pkg/{PKGBUILD,.SRCINFO}"
}

build_macos() {
    local name=$1 out=$2 w tarball tarflags=() suffix=macos
    load_meta "$name"
    [ "$native" = 1 ] && suffix=macos-$(uname -m)
    w=$(mktemp -d)
    stage_tree "$name" "$w/root" "$MACDIR"
    mkdir -p "$out"
    if tar --version 2>/dev/null | grep -qi 'gnu tar'; then
        tarflags=(--owner=0 --group=0 --numeric-owner)
    else
        tarflags=(--uid 0 --gid 0 --uname root --gname wheel)
    fi
    # Extract with: sudo tar -xzf FILE -C /usr/local   (the archive holds share/ish/modules/NAME)
    tarball=$out/$pkg-$version-$suffix.tar.gz
    tar -czf "$tarball" "${tarflags[@]}" -C "$w/root/usr/local" share
    echo "built $tarball"
    if command -v pkgbuild >/dev/null 2>&1; then
        pkgbuild --root "$w/root" --identifier "io.github.roheim.intentshell.module.$name" \
            --version "$version" --ownership recommended --install-location / \
            "$out/$pkg-$version.pkg" >/dev/null
        echo "built $out/$pkg-$version.pkg"
    else
        echo "pkgbuild not found (not a Mac): skipped the .pkg installer"
    fi
    rm -rf "$w"
}

# ---- container wrapper --------------------------------------------------------
# Runs inside the container: install the tools for FORMAT, then build every module.
inner() {
    local format=$1 mods=$2 out=$3; shift 3
    MODS=$mods
    export DEBIAN_FRONTEND=noninteractive
    case $format in
        deb) apt-get update -qq && apt-get install -y --no-install-recommends dpkg-dev xz-utils curl ca-certificates gcc libc6-dev >/dev/null ;;
        rpm) dnf install -y rpm-build gcc >/dev/null ;;
        arch|aur)
            pacman --disable-sandbox -Syu --noconfirm --needed base-devel sudo rust >/dev/null
            useradd -m builder
            ;;
    esac
    local name
    # native modules are compiled here, as root, into a directory the builder can read
    NATIVE_OUT=/tmp/ish-native; export NATIVE_OUT
    if [ "$format" != aur ]; then
        for name in "$@"; do
            if [ -f "$MODS/$name/main.rs" ]; then ensure_rust; build_native "$name"; fi
        done
        if [ -d "$NATIVE_OUT" ]; then chmod -R a+rX "$NATIVE_OUT"; fi
    fi
    case $format in
        deb|rpm) for name in "$@"; do "build_$format" "$name" "$out"; done ;;
        arch|aur)
            # makepkg needs a non-root user: re-run this script as 'builder' per module.
            mkdir -p "$out"; chmod 777 "$out"
            for name in "$@"; do
                sudo -u builder env HOME=/home/builder MODULES_DIR="$mods" NATIVE_OUT="$NATIVE_OUT" ISH_MODULE_TAG="${ISH_MODULE_TAG:-}" \
                    ISH_MODULE_CORE_MIN="${ISH_MODULE_CORE_MIN:-}" \
                    bash "$ROOT/packaging/modules/build-modules.sh" --as-builder "$format" "$out" "$name"
            done ;;
    esac
}

main() {
    local format="" list=0 names=()
    while [ $# -gt 0 ]; do
        case $1 in
            --format) format=${2:-}; shift 2 ;;
            --list) list=1; shift ;;
            -h|--help) usage 0 ;;
            --inner) shift; ROOT=/src; inner "$@"; return ;;                # internal
            --as-builder) ROOT=/src; MODS=$MODULES_DIR; "build_$2" "$4" "$3"; return ;;   # internal
            -*) usage 1 ;;
            *) names+=("$1"); shift ;;
        esac
    done
    MODS=$MODULES_DIR
    local found=() line
    # no mapfile: macOS ships bash 3.2
    while IFS= read -r line; do [ -n "$line" ] && found+=("$line"); done < <(discover "$MODS" ${names[@]+"${names[@]}"})
    if [ "$list" = 1 ]; then
        local n
        for n in ${found[@]+"${found[@]}"}; do
            load_meta "$n"
            printf '%-24s %-10s %s\n' "$pkg" "$version" "$desc"
        done
        return
    fi
    [ -n "$format" ] || usage 1
    case $format in deb|rpm|arch|macos|aur) ;; *) die "unknown format '$format' (deb, rpm, arch, macos, aur)" ;; esac
    [ ${#found[@]} -gt 0 ] || { echo "no modules found in $MODS (nothing to package)"; return 0; }
    local n
    for n in "${found[@]}"; do load_meta "$n"; done   # validate everything before building anything

    local out=${OUT:-$ROOT/dist/modules/$format}
    mkdir -p "$out"
    out=$(cd "$out" && pwd)

    if [ "$format" = macos ]; then
        for n in "${found[@]}"; do
            if [ -f "$MODS/$n/main.rs" ] && [ -z "$NATIVE_OUT" ]; then
                command -v cargo >/dev/null 2>&1 || die "module $n is native: need cargo (https://rustup.rs)"
                NATIVE_OUT=$(mktemp -d)
            fi
        done
        for n in "${found[@]}"; do
            [ -f "$MODS/$n/main.rs" ] && build_native "$n"
            build_macos "$n" "$out"
        done
        if [ -n "$NATIVE_OUT" ]; then rm -rf "$NATIVE_OUT"; fi
    else
        command -v docker >/dev/null 2>&1 || die "need docker for --format $format"
        local image platform=()
        case $format in
            deb) image=$IMAGE_DEB ;;
            rpm) image=$IMAGE_RPM ;;
            arch|aur) image=$IMAGE_ARCH; platform=(--platform "$PLATFORM_ARCH") ;;
        esac
        # shellcheck disable=SC2086  # ISH_MODULE_DOCKER_ARGS: extra docker flags (proxy, CA bundle)
        docker run --rm ${platform[@]+"${platform[@]}"} ${ISH_MODULE_DOCKER_ARGS:-} \
            -e ISH_MODULE_CORE_MIN="${ISH_MODULE_CORE_MIN:-}" -e ISH_MODULE_TAG="${ISH_MODULE_TAG:-}" \
            -v "$ROOT:/src:ro" -v "$(cd "$MODS" && pwd):/mods:ro" -v "$out:/out:rw" \
            "$image" bash /src/packaging/modules/build-modules.sh --inner "$format" /mods /out "${found[@]}"
    fi
    echo "Packages written to $out/"
}

main "$@"
