#!/usr/bin/env bash
# Build one install package per IntentShell module.
#
#   packaging/modules/build-modules.sh --format deb|rpm|arch|macos|aur [options] [MODULE ...]
#   packaging/modules/build-modules.sh --list
#
# Every directory under modules/ that holds a main.rs or its own Cargo.toml with
# src/main.rs (a native module), or a module.ish (a script module), becomes its
# own package named ish-module-<name>,
# so a new module needs no packaging changes. Nothing here is listed per
# module: for a native module the description and version come from
# `ish-module-NAME --ish-manifest`; for a script module from the
# "# description:" and "# version:" header lines of module.ish.
#
# A native module package carries the compiled `ish-module-NAME` binary, installed
# as NAME/module.bin, and is architecture specific (amd64/arm64 ...). Build the
# binaries first (`cargo build --release`; they are found in MODULE_BIN_DIR, default
# target/release) on the oldest system you support, and package on the same
# architecture. Standalone crates are built by this script (when cargo is on the
# PATH) and copied there as ish-module-NAME. A script module package is architecture independent. Both depend
# on the core `intentshell` package and install into the system-wide module path
# the shell searches (/usr/lib/ish/modules on Linux, and /usr/local/share/ish/modules
# on macOS). It never enables the module: the user runs `module enable NAME` in ish.
#
# Formats:
#   deb    ish-module-NAME_VERSION-1_ARCH.deb         (built in an Ubuntu 22.04 container;
#                                                      ARCH is amd64/arm64, or all for scripts)
#   rpm    ish-module-NAME-VERSION-1.ARCH.rpm         (AlmaLinux 9 container; one RPM for
#                                                      Fedora, RHEL family and SUSE)
#   arch   ish-module-NAME-VERSION-1-ARCH.pkg.tar.zst (archlinux container)
#   macos  ish-module-NAME-VERSION-macos-ARCH.tar.gz (extract into /usr/local), plus a
#          .pkg installer and a .dmg disk image holding it when run on a Mac
#   aur    PKGBUILD + .SRCINFO per module for the AUR, sourced from the GitHub
#          release tag and built with cargo (generated only; nothing is published)
#
# Options:
#   --format F      package format (required unless --list)
#   --list          list the modules found and their versions, then exit
#   -h, --help      show this help
# Environment:
#   MODULES_DIR     modules source directory (default <repo>/modules)
#   MODULE_BIN_DIR  where the compiled ish-module-NAME binaries are (default <repo>/target/release)
#   ISH_MODULE_ARCH package architecture override: x86_64 or aarch64 (default: uname -m)
#   OUT             output directory (default <repo>/dist/modules/<format>)
#   ISH_MODULE_IMAGE_DEB / _RPM / _ARCH   container images
#   ISH_MODULE_DOCKER_ARGS                extra flags for `docker run` (proxy, CA bundle)
#   ISH_MODULE_CORE_MIN   minimum core version to require, e.g. 0.8.0 (default: any)
#   ISH_MODULE_DMG        0 skips the macOS .dmg files (the .pkg is still built)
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
BIN_DIR=${MODULE_BIN_DIR:-$ROOT/target/release}
URL=https://github.com/roheim/IntentShell
MAINTAINER='roheim <297956+roheim@users.noreply.github.com>'
LIBDIR=usr/lib/ish/modules          # Linux system module directory (relative to /)
MACDIR=usr/local/share/ish/modules  # macOS system module directory (relative to /)

IMAGE_DEB=${ISH_MODULE_IMAGE_DEB:-docker.io/library/ubuntu:22.04}
IMAGE_RPM=${ISH_MODULE_IMAGE_RPM:-docker.io/library/almalinux:9}
IMAGE_ARCH=${ISH_MODULE_IMAGE_ARCH:-docker.io/library/archlinux:latest}
PLATFORM_ARCH=${ISH_ARCH_PLATFORM:-linux/amd64}   # the archlinux image is amd64-only

usage() { sed -n '2,54p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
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

# A native module is either a [[bin]] of the root package (modules/NAME/main.rs)
# or a standalone crate (modules/NAME/Cargo.toml + src/main.rs).
is_standalone() { [ -f "$1/Cargo.toml" ] && [ -f "$1/src/main.rs" ]; }
is_native()     { [ -f "$1/main.rs" ] || is_standalone "$1"; }
is_module()     { is_native "$1" || [ -f "$1/module.ish" ]; }

# crate_bin CARGO_TOML: the name of the crate's (first) [[bin]].
crate_bin() {
    awk -F'"' '/^\[\[bin\]\]/ { bin = 1; next } /^\[/ { bin = 0 } bin && /^name[ \t]*=/ { print $2; exit }' "$1"
}

# build_standalone NAME DEST: compile the standalone crate $MODS/NAME and copy its
# binary to DEST. Its target directory is outside the module, so a read-only
# source mount works.
build_standalone() {
    local name=$1 dest=$2 crate=$MODS/$1 target bin
    bin=$(crate_bin "$crate/Cargo.toml")
    [ -n "$bin" ] || die "$name: Cargo.toml needs a [[bin]] with a name"
    target=${TMPDIR:-/tmp}/ish-module-target/$name
    cargo build --release --locked --manifest-path "$crate/Cargo.toml" --target-dir "$target" \
        || die "cargo build failed for module $name"
    mkdir -p "$(dirname "$dest")"
    install -m755 "$target/release/$bin" "$dest"
}

# discover DIR [NAME...]: print the module names to package, one per line.
discover() {
    local dir=$1 d n; shift
    if [ $# -gt 0 ]; then
        for n in "$@"; do
            is_module "$dir/$n" || die "no module '$n' (expected $dir/$n/main.rs, Cargo.toml + src/main.rs, or module.ish)"
            printf '%s\n' "$n"
        done
        return
    fi
    for d in "$dir"/*/; do
        is_module "${d%/}" || continue
        basename "$d"
    done
}

# manifest_field BIN NAME: value of a "NAME: value" line of `BIN --ish-manifest`.
manifest_field() {
    "$1" --ish-manifest 2>/dev/null | awk -v key="$2" 'index($0, key ":") == 1 { sub(/^[^:]*:[ \t]*/, ""); sub(/[ \t\r]+$/, ""); print; exit }'
}

# host_arch: the architecture packages are built for (x86_64 or aarch64).
host_arch() {
    case ${ISH_MODULE_ARCH:-$(uname -m)} in
        x86_64|amd64) echo x86_64 ;;
        aarch64|arm64) echo aarch64 ;;
        *) echo "${ISH_MODULE_ARCH:-$(uname -m)}" ;;
    esac
}
deb_arch() { case $(host_arch) in x86_64) echo amd64 ;; aarch64) echo arm64 ;; *) host_arch ;; esac; }

# load_meta NAME: set pkg, version, desc, kind (native|script), bin for module NAME (validates them).
load_meta() {
    local name=$1 file=$MODS/$1/module.ish
    [[ $name =~ ^[a-z0-9][a-z0-9._-]*$ ]] \
        || die "module name '$name' must be lowercase letters, digits, '.', '_' or '-'"
    pkg=ish-module-${name//_/-}
    if is_native "$MODS/$name"; then
        kind=native
        bin=$BIN_DIR/ish-module-$name
        [ -x "$bin" ] || die "$name: $bin not found; build it first (cargo build --release)"
        version=$(manifest_field "$bin" version)
        desc=$(manifest_field "$bin" description)
        [ -n "$version" ] || die "$name: $bin --ish-manifest must print a 'version:' line"
    else
        kind=script
        bin=
        version=$(header_field "$file" version)
        desc=$(header_field "$file" description)
        [ -n "$version" ] || die "$name: module.ish needs a '# version: X.Y.Z' header line"
    fi
    [[ $version =~ ^[0-9]+(\.[0-9A-Za-z]+)*$ ]] \
        || die "$name: version '$version' must look like 1.2.3 (digits and dots; no '-')"
    [ -n "$desc" ] || desc="IntentShell module $name"
    desc=${desc//$'\r'/}
    native=0
    [ "$kind" = native ] && native=1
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
    if is_standalone "$MODS/$name"; then
        build_standalone "$name" "$NATIVE_OUT/$name/module.bin"
        return 0
    fi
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

# stage_module NAME ROOTDIR SUBDIR: a native module installs its binary as NAME/module.bin
# (mode 755); a script module is copied as a tree.
stage_module() {
    local name=$1 root=$2 sub=$3
    if [ "$kind" = native ]; then
        mkdir -p "$root/$sub/$name"
        chmod 755 "$root/$sub/$name"
        install -m755 "$bin" "$root/$sub/$name/module.bin"
    else
        stage_tree "$name" "$root" "$sub"
    fi
}

# ---- per-format builders (run inside the container or on the host) ------------
build_deb() {
    local name=$1 out=$2 w
    load_meta "$name"
    w=$(mktemp -d)
    stage_module "$name" "$w/root" "$LIBDIR"
    local debarch=all
    [ "$kind" = native ] && debarch=$(deb_arch)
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
    stage_module "$name" "$w/stage" "$LIBDIR"
    cp "$ROOT/LICENSE" "$w/LICENSE"
    local archline="BuildArch:      noarch" rpmarch=noarch
    if [ "$kind" = native ]; then
        rpmarch=$(host_arch)
        archline="ExclusiveArch:  $rpmarch"
    fi
    cat > "$w/$pkg.spec" <<EOF
# One RPM for Fedora, the RHEL family and SUSE (noarch for script modules).
%global debug_package %{nil}
# gzip payload: readable by every rpm in the supported distros
%global _binary_payload w9.gzdio
%global _build_id_links none
%global __strip /bin/true

Name:           $pkg
Version:        $version
Release:        1
Summary:        $desc
License:        GPL-2.0-only
URL:            $URL
$archline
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
    echo "built $out/$pkg-$version-1.$rpmarch.rpm"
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
        if [ "$kind" = native ]; then
            if [ "$mode" = aur ]; then archs="'x86_64' 'aarch64'"; else archs="'$(host_arch)'"; fi
        else
            archs="'any'"
        fi
        printf "arch=(%s)\nurl='%s'\nlicense=('GPL-2.0-only')\ndepends=('%s')\n" "$archs" "$URL" "$dep"
        [ "$kind" = native ] && [ "$mode" = aur ] && printf "makedepends=('cargo')\n"
        printf "options=('!debug')\n"  # no empty -debug companion packages
        if [ "$mode" = aur ]; then
            tag=${ISH_MODULE_TAG:-v$(awk -F'"' '/^version *=/ {print $2; exit}' "$ROOT/Cargo.toml")}
            printf '_tag=%s\n' "$tag"
            printf 'source=("ish-${_tag}.tar.gz::$url/archive/refs/tags/${_tag}.tar.gz")\n'
            printf "sha256sums=('SKIP')  # run updpkgsums once the tag exists\n"
            if [ "$kind" = native ]; then
                local how="--bin ish-module-$name" built="ish-module-$name"
                if is_standalone "$MODS/$name"; then
                    how="--manifest-path modules/$name/Cargo.toml --target-dir target"
                    built=$(crate_bin "$MODS/$name/Cargo.toml")
                fi
                printf '\nbuild() {\n  cd "$srcdir/IntentShell-${_tag#v}"\n  cargo build --release --locked %s\n}\n' "$how"
                printf '\npackage() {\n  cd "$srcdir/IntentShell-${_tag#v}"\n'
                printf '  install -Dm755 target/release/%s "$pkgdir/usr/lib/ish/modules/%s/module.bin"\n' "$built" "$name"
            else
                printf '\npackage() {\n  cd "$srcdir/IntentShell-${_tag#v}"\n'
                printf '  find modules/%s -type f -exec install -Dm644 {} "$pkgdir/usr/lib/ish/{}" \\;\n' "$name"
            fi
            printf '  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"\n'
        else
            printf 'source=("$pkgname-$pkgver.tar.gz")\n'
            printf "sha256sums=('%s')\n" "$(sha256sum "$pkg-$version.tar.gz" | cut -d' ' -f1)"
            printf '\npackage() {\n  cd "$srcdir"\n'
            printf '  find %s -type f -exec install -Dm%s {} "$pkgdir/usr/lib/ish/modules/{}" \\;\n' "$name" "$([ "$kind" = native ] && echo 755 || echo 644)"
            printf '  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"\n'
        fi
        printf '}\n'
    } > PKGBUILD
}

build_arch() {   # runs as a non-root user (makepkg refuses root)
    local name=$1 out=$2 w
    load_meta "$name"
    w=$(mktemp -d)
    stage_module "$name" "$w/files" .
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
    stage_module "$name" "$w/root" "$MACDIR"
    local sfx=""
    [ "$kind" = native ] && sfx=-$(host_arch)
    mkdir -p "$out"
    if tar --version 2>/dev/null | grep -qi 'gnu tar'; then
        tarflags=(--owner=0 --group=0 --numeric-owner)
    else
        tarflags=(--uid 0 --gid 0 --uname root --gname wheel)
    fi
    # Extract with: sudo tar -xzf FILE -C /usr/local   (the archive holds share/ish/modules/NAME)
    tarball=$out/$pkg-$version-macos$sfx.tar.gz
    tar -czf "$tarball" "${tarflags[@]}" -C "$w/root/usr/local" share
    echo "built $tarball"
    if command -v pkgbuild >/dev/null 2>&1; then
        pkgbuild --root "$w/root" --identifier "io.github.roheim.intentshell.module.$name" \
            --version "$version" --ownership recommended --install-location / \
            "$out/$pkg-$version$sfx.pkg" >/dev/null
        echo "built $out/$pkg-$version$sfx.pkg"
        if [ "${ISH_MODULE_DMG:-1}" = 0 ]; then rm -rf "$w"; return 0; fi
        # The same installer in a disk image, laid out like the core .dmg (build.sh).
        local dmg=$out/$pkg-$version-macos$sfx.dmg
        mkdir -p "$w/dmg"
        cp "$out/$pkg-$version$sfx.pkg" "$w/dmg/Install $pkg.pkg"
        cp "$ROOT/LICENSE" "$w/dmg/LICENSE"
        "$ROOT/packaging/macos/make-dmg.sh" "$pkg $version" "$w/dmg" "$dmg"
        echo "built $dmg"
    else
        echo "pkgbuild not found (not a Mac): skipped the .pkg installer and the .dmg"
    fi
    rm -rf "$w"
}

# ---- container wrapper --------------------------------------------------------
# Runs inside the container: install the tools for FORMAT, then build every module.
inner() {
    local format=$1 mods=$2 out=$3; shift 3
    MODS=$mods
    BIN_DIR=/modbins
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
        # package the binaries built here, not the host's (another OS or a newer libc)
        BIN_DIR=/tmp/ish-bins; mkdir -p "$BIN_DIR"
        for name in "$@"; do
            if is_native "$MODS/$name"; then
                ensure_rust; build_native "$name"
                install -m755 "$NATIVE_OUT/$name/module.bin" "$BIN_DIR/ish-module-$name"
            fi
        done
    fi
    case $format in
        deb|rpm) for name in "$@"; do "build_$format" "$name" "$out"; done ;;
        arch|aur)
            # makepkg needs a non-root user: re-run this script as 'builder' per module.
            mkdir -p "$out"; chmod 777 "$out"
            for name in "$@"; do
                sudo -u builder env HOME=/home/builder MODULES_DIR="$mods" MODULE_BIN_DIR="$BIN_DIR" ISH_MODULE_ARCH="${ISH_MODULE_ARCH:-}" ISH_MODULE_TAG="${ISH_MODULE_TAG:-}" \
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
    local found=() line n
    # no mapfile: macOS ships bash 3.2
    while IFS= read -r line; do [ -n "$line" ] && found+=("$line"); done < <(discover "$MODS" ${names[@]+"${names[@]}"})
    # standalone crates are not covered by `cargo build` at the root: build them
    # here so their manifests can be read. Without cargo, a prebuilt binary is used.
    if command -v cargo >/dev/null 2>&1; then
        for n in ${found[@]+"${found[@]}"}; do
            if is_standalone "$MODS/$n"; then build_standalone "$n" "$BIN_DIR/ish-module-$n"; fi
        done
    fi
    if [ "$list" = 1 ]; then
        for n in ${found[@]+"${found[@]}"}; do
            load_meta "$n"
            printf '%-24s %-10s %s\n' "$pkg" "$version" "$desc"
        done
        return
    fi
    [ -n "$format" ] || usage 1
    case $format in deb|rpm|arch|macos|aur) ;; *) die "unknown format '$format' (deb, rpm, arch, macos, aur)" ;; esac
    [ ${#found[@]} -gt 0 ] || { echo "no modules found in $MODS (nothing to package)"; return 0; }
    for n in "${found[@]}"; do load_meta "$n"; done   # validate everything before building anything

    local out=${OUT:-$ROOT/dist/modules/$format}
    mkdir -p "$out"
    out=$(cd "$out" && pwd)

    if [ "$format" = macos ]; then
        # packages the binaries in BIN_DIR, which load_meta has checked
        for n in "${found[@]}"; do build_macos "$n" "$out"; done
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
            -e ISH_MODULE_CORE_MIN="${ISH_MODULE_CORE_MIN:-}" -e ISH_MODULE_TAG="${ISH_MODULE_TAG:-}" -e ISH_MODULE_ARCH="${ISH_MODULE_ARCH:-}" \
            -v "$ROOT:/src:ro" -v "$(cd "$MODS" && pwd):/mods:ro" -v "$(cd "$BIN_DIR" && pwd):/modbins:ro" -v "$out:/out:rw" \
            "$image" bash /src/packaging/modules/build-modules.sh --inner "$format" /mods /out "${found[@]}"
    fi
    echo "Packages written to $out/"
}

main "$@"
