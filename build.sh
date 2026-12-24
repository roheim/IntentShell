#!/usr/bin/env bash
# Build IntentShell for every supported target.
#
#   ./build.sh [options] [target ...]
#
# Targets (default: all of them):
#   macos    native release build on a Mac (tarball: ish, ish.app, LICENSE, README, man pages, plus a .dmg holding an installer .pkg) -> dist/macos/ish-<version>-macos-<arch>.{tar.gz,dmg}
#   macos-bundle   one .dmg whose installer holds ish and every module -> dist/macos/ish-with-modules-<version>-macos-<arch>.dmg
#   fedora   RPMs built in a Docker Fedora 44 container -> dist/rpm/fedora-44/rpms/
#   rhel     RPMs built in an AlmaLinux 9 container -> dist/rpm/rhel-9/rpms/
#   sles     RPMs built in an openSUSE Leap 15.6 container -> dist/rpm/sles-15.6/rpms/
#   deb      one .deb for Debian 12+, Ubuntu 22.04+ and Linux Mint 21+ (built on Ubuntu 22.04
#            in Docker) -> dist/deb/compat/debs/
#   debian   .deb built on Debian 13 (only needed if you want a distro-native build)
#   ubuntu   .deb built on Ubuntu 24.04 (likewise)
#   arch     .pkg.tar.zst for Arch Linux and derivatives, built in an archlinux container
#            in Docker -> dist/arch/pkgs/
#   modules  every module as its own package (the four targets below; "modules" is shorthand)
#   modules-deb    ish-module-<name>_<ver>-1_all.deb (_<arch>.deb for native modules) per directory under modules/ -> dist/modules/deb/
#   modules-rpm    ish-module-<name>-<ver>-1.noarch.rpm (.<arch>.rpm for native modules; Fedora, RHEL family, SUSE) -> dist/modules/rpm/
#   modules-arch   ish-module-<name> .pkg.tar.zst -> dist/modules/arch/
#   modules-macos  ish-module-<name>-<ver>-macos.tar.gz (+ .pkg and .dmg on a Mac) -> dist/modules/macos/
#   modules-aur    PKGBUILD + .SRCINFO per module for the AUR (opt-in, never published) -> dist/modules/aur/
#
# Options:
#   -t, --target LIST   comma-separated targets (same as positional arguments)
#   -u, --universal     macOS: build arm64 + x86_64 and join them with lipo
#   -l, --list          list targets and whether each can run on this machine
#   -k, --keep-going    (default) build the remaining targets after a failure
#   -x, --fail-fast     stop at the first failure
#   -h, --help          show this help
#
# Targets that cannot run here (macos and macos-bundle on Linux, RPM/deb targets without
# docker) are skipped when you build "all", and fail when you name them.
# "all" builds macos, macos-bundle, fedora, rhel, sles, deb, arch and the four modules-* targets
# (debian, ubuntu and modules-aur are opt-in).
# RPM, deb and arch targets package `git archive HEAD`, so commit your changes first.
# modules-* targets package the working tree. Script modules need no Rust; native ones (a main.rs, or
# their own Cargo.toml) are compiled with cargo (in the container for deb, rpm and arch) and their packages are per CPU architecture.
# Exit status is non-zero if any selected target failed.
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$ROOT"
DIST=${DIST:-$ROOT/dist}
MODULE_TARGETS=(modules-deb modules-rpm modules-arch modules-macos)
ALL_TARGETS=(macos macos-bundle fedora rhel sles deb arch "${MODULE_TARGETS[@]}")
KNOWN_TARGETS=(macos macos-bundle fedora rhel sles deb debian ubuntu arch "${MODULE_TARGETS[@]}" modules-aur)

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    B=$'\033[1m'; G=$'\033[32m'; R=$'\033[31m'; Y=$'\033[33m'; N=$'\033[0m'
else
    B=; G=; R=; Y=; N=
fi

usage() { sed -n '2,37p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
log()  { printf '%s==>%s %s\n' "$B" "$N" "$*"; }
die()  { printf '%serror:%s %s\n' "$R" "$N" "$*" >&2; exit 2; }

version() { awk -F'"' '/^version *=/ {print $2; exit}' "$ROOT/Cargo.toml"; }
# can_run <target>: prints a reason and returns 1 if the target is unavailable.
can_run() {
    case $1 in
        macos|macos-bundle)
            [ "$(uname -s)" = Darwin ] || { echo "needs macOS (this is $(uname -s))"; return 1; }
            command -v cargo >/dev/null 2>&1 || { echo "cargo not found (install Rust: https://rustup.rs)"; return 1; }
            if [ "$UNIVERSAL" = 1 ]; then
                command -v rustup >/dev/null 2>&1 || { echo "--universal needs rustup for the extra target"; return 1; }
                command -v lipo >/dev/null 2>&1 || { echo "lipo not found (install Xcode command line tools)"; return 1; }
            fi ;;
        modules-*)
            [ -n "$(ls -d "$ROOT"/modules/*/module.ish "$ROOT"/modules/*/main.rs 2>/dev/null)" ] || { echo "no modules under modules/"; return 1; }
            case $1 in modules-macos)
                if [ -n "$(ls "$ROOT"/modules/*/main.rs "$ROOT"/modules/*/src/main.rs 2>/dev/null)" ]; then command -v cargo >/dev/null 2>&1 || { echo "cargo not found (native modules need Rust: https://rustup.rs)"; return 1; }; fi ;;
            *)
                command -v docker >/dev/null 2>&1 || { echo "needs docker"; return 1; } ;;
            esac ;;
        fedora|rhel|sles|deb|debian|ubuntu|arch)
            command -v docker >/dev/null 2>&1 || { echo "needs docker"; return 1; }
            command -v git >/dev/null 2>&1 || { echo "git not found"; return 1; }
            git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1 || { echo "not a git checkout"; return 1; } ;;
    esac
}

# core_pkg STAGE PKG: the installer package for $STAGE/ish (installs under /usr/local, and
# ish.app in /Applications).
core_pkg() {
    local stage=$1 pkg=$2 root=$1/pkgroot section
    install -d "$root/usr/local/bin" "$root/usr/local/share/doc/ish" "$root/usr/local/share/man"
    install -m 0755 "$stage/ish" "$root/usr/local/bin/ish"
    install -m 0644 LICENSE README.md "$root/usr/local/share/doc/ish/"
    for section in 1 5 7; do
        install -d "$root/usr/local/share/man/man$section"
        install -m 0644 man/*."$section" "$root/usr/local/share/man/man$section/"
    done
    install -d -m 0775 "$root/Applications"
    packaging/macos/make-app.sh "$(version)" "$root/Applications"
    xattr -cr "$root" 2>/dev/null || true
    mkdir -p "$(dirname "$pkg")" "$stage/scripts"
    # postinstall: brew install logrotate && brew services start logrotate
    install -m 0755 packaging/macos/scripts/postinstall packaging/macos/setup-logrotate.sh "$stage/scripts/"
    COPYFILE_DISABLE=1 pkgbuild --scripts "$stage/scripts" --root "$root" --component-plist packaging/macos/components.plist \
        --identifier org.intentshell.ish --version "$(version)" \
        --install-location / "$pkg"
}

build_macos() {
    local stage version arch section tarball
    version=$(version)
    [ -n "$version" ] || { echo "could not read version from Cargo.toml" >&2; return 1; }
    stage=$(mktemp -d)
    (
        set -e
        if [ "$UNIVERSAL" = 1 ]; then
            rustup target add aarch64-apple-darwin x86_64-apple-darwin
            cargo build --release --locked --target aarch64-apple-darwin
            cargo build --release --locked --target x86_64-apple-darwin
            lipo -create -output "$stage/ish" \
                target/aarch64-apple-darwin/release/ish target/x86_64-apple-darwin/release/ish
            arch=universal
        else
            cargo build --release --locked
            cp target/release/ish "$stage/ish"
            arch=$(uname -m)
        fi
        cp LICENSE README.md "$stage/"
        for section in 1 5 7; do
            mkdir -p "$stage/man/man$section"
            cp man/*."$section" "$stage/man/man$section/"
        done
        packaging/macos/make-app.sh "$version" "$stage"
        mkdir -p "$DIST/macos"
        tarball=$DIST/macos/ish-$version-macos-$arch.tar.gz
        tar -czf "$tarball" -C "$stage" ish ish.app LICENSE README.md man
        # Installer package (installs under /usr/local), shipped inside a disk image.
        local dmgdir=$stage/dmg dmg
        core_pkg "$stage" "$dmgdir/Install IntentShell.pkg"
        cp LICENSE "$dmgdir/LICENSE"
        dmg=$DIST/macos/ish-$version-macos-$arch.dmg
        packaging/macos/make-dmg.sh "IntentShell $version" "$dmgdir" "$dmg"
        printf '%s\n' "$dmg" >"$stage.artifact"
    )
    local rc=$?
    [ $rc -eq 0 ] && ARTIFACT=$(cat "$stage.artifact")
    rm -rf "$stage" "$stage.artifact"
    return $rc
}

xml_escape() { sed 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g; s/"/\&quot;/g'; }

# build_macos_bundle: one disk image whose installer holds ish and every module. The
# modules are separate choices in the installer (Customize), all selected; ish is
# required. The component packages are the ones the macos and modules-macos targets make.
build_macos_bundle() {
    local stage version arch
    version=$(version)
    [ -n "$version" ] || { echo "could not read version from Cargo.toml" >&2; return 1; }
    [ "$UNIVERSAL" = 1 ] && echo "note: modules are built for this Mac's architecture only, so --universal does not apply to macos-bundle"
    stage=$(mktemp -d)
    (
        set -e
        cargo build --release --locked --bins
        cp target/release/ish "$stage/ish"
        arch=$(uname -m)
        core_pkg "$stage" "$stage/pkgs/ish.pkg"
        ISH_MODULE_DMG=0 OUT=$stage/modules packaging/modules/build-modules.sh --format macos
        packaging/modules/build-modules.sh --list >"$stage/list"
        local pkg mver desc file id choices= outline= refs= dmg
        while read -r pkg mver desc; do
            file=$(ls "$stage/modules/$pkg-$mver"*.pkg)
            pkgutil --expand "$file" "$stage/expanded"
            id=$(sed -n 's/.*<pkg-info.* identifier="\([^"]*\)".*/\1/p' "$stage/expanded/PackageInfo")
            rm -rf "$stage/expanded"
            [ -n "$id" ] || { echo "no package identifier in $file" >&2; exit 1; }
            cp "$file" "$stage/pkgs/$pkg.pkg"
            desc=$(printf '%s' "$desc" | xml_escape)
            outline+="        <line choice=\"$pkg\"/>"$'\n'
            choices+="    <choice id=\"$pkg\" title=\"${pkg#ish-module-} module\" description=\"$desc\"><pkg-ref id=\"$id\"/></choice>"$'\n'
            refs+="    <pkg-ref id=\"$id\" version=\"$mver\">$pkg.pkg</pkg-ref>"$'\n'
        done <"$stage/list"
        [ -n "$refs" ] || { echo "no modules to bundle" >&2; exit 1; }
        cat >"$stage/distribution.xml" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
    <title>IntentShell $version with modules</title>
    <options customize="allow" require-scripts="false" hostArchitectures="$arch"/>
    <domains enable_localSystem="true"/>
    <choices-outline>
        <line choice="ish"/>
$outline    </choices-outline>
    <choice id="ish" title="IntentShell (ish)" description="The ish shell, the ish app that opens it, its man pages and documentation." start_selected="true" start_enabled="false"><pkg-ref id="org.intentshell.ish"/></choice>
$choices    <pkg-ref id="org.intentshell.ish" version="$version">ish.pkg</pkg-ref>
$refs</installer-gui-script>
EOF
        mkdir -p "$stage/dmg" "$DIST/macos"
        productbuild --distribution "$stage/distribution.xml" --package-path "$stage/pkgs" \
            "$stage/dmg/Install IntentShell with modules.pkg"
        cp LICENSE "$stage/dmg/LICENSE"
        dmg=$DIST/macos/ish-with-modules-$version-macos-$arch.dmg
        packaging/macos/make-dmg.sh "IntentShell $version with modules" "$stage/dmg" "$dmg"
        printf '%s\n' "$dmg" >"$stage.artifact"
    )
    local rc=$?
    [ $rc -eq 0 ] && ARTIFACT=$(cat "$stage.artifact")
    rm -rf "$stage" "$stage.artifact"
    return $rc
}

build_rpm() {
    if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
        printf '%swarning:%s uncommitted changes are NOT included (RPMs use git archive HEAD)\n' "$Y" "$N"
    fi
    OUT=$DIST/rpm "$ROOT/packaging/rpm/build-rpm.sh" --target "$1" || return 1
    case $1 in fedora) _rel=44 ;; rhel) _rel=9 ;; sles) _rel=15.6 ;; esac
    ARTIFACT="$DIST/rpm/$1-$_rel/rpms/"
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

build_arch() {
    if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
        printf '%swarning:%s uncommitted changes are NOT included (the package uses git archive HEAD)\n' "$Y" "$N"
    fi
    OUT=$DIST/arch "$ROOT/packaging/arch/build-arch.sh" || return 1
    ARTIFACT="$DIST/arch/pkgs/"
}

build_modules() {
    # native modules are Rust binaries: build them first (the packager reads their manifests)
    (cd "$ROOT" && cargo build --release --bins) || return 1
    OUT=$DIST/modules/${1#modules-} "$ROOT/packaging/modules/build-modules.sh" --format "${1#modules-}" || return 1
    ARTIFACT="$DIST/modules/${1#modules-}/"
}

# Bash reads a script as it runs. The braces make it read everything up to the final
# exit first, so changing this file during a long build cannot derail it.
{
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
        modules) REQUESTED+=("${MODULE_TARGETS[@]}"); shift ;;
        macos|macos-bundle|fedora|rhel|sles|deb|debian|ubuntu|arch|modules-deb|modules-rpm|modules-arch|modules-macos|modules-aur) REQUESTED+=("$1"); shift ;;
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
    case $t in macos) build_macos ;; macos-bundle) build_macos_bundle ;; deb|debian|ubuntu) build_deb "$t" ;; arch) build_arch ;; modules-*) build_modules "$t" ;; *) build_rpm "$t" ;; esac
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
}
