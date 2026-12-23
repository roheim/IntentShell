#!/usr/bin/env bash
# Build every module package (deb, rpm, arch, aur files) and install-test them in
# clean distro containers: the dependency on `intentshell` must be enforced, the
# files must land in the system module directory with sane modes, the module must
# not be enabled, and removal must leave nothing behind. Needs docker.
#
#   packaging/modules/verify.sh            # all modules under modules/ (or $MODULES_DIR)
#
# Output goes to $OUT (default dist/modules-verify). Pass extra docker flags
# (proxy, CA bundle) via ISH_MODULE_DOCKER_ARGS.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
export MODULES_DIR=${MODULES_DIR:-$ROOT/modules}
OUT=${OUT:-$ROOT/dist/modules-verify}
PLATFORM=${ISH_ARCH_PLATFORM:-linux/amd64}
mkdir -p "$OUT"
NAMES=()  # no mapfile: macOS ships bash 3.2
for d in "$MODULES_DIR"/*/; do { [ -f "${d}module.ish" ] || [ -f "${d}main.rs" ] || [ -f "${d}src/main.rs" ]; } && NAMES+=("$(basename "$d")"); done
[ ${#NAMES[@]} -gt 0 ] || { echo "no modules in $MODULES_DIR" >&2; exit 1; }
echo "modules: ${NAMES[*]}"

for f in deb rpm arch aur; do
    echo "== build $f"
    OUT=$OUT/$f "$HERE/build-modules.sh" --format "$f"
done

# run_install_test IMAGE PLATFORM DIR WITH WITHOUT REMOVE: run in the container, with the
# built packages in /pkgs and the module sources in /mods. WITH is the plain install
# command (must fail: no intentshell), WITHOUT ignores dependencies, REMOVE takes the
# packages out again.
run_install_test() {
    local image=$1 platform=$2 dir=$3 with=$4 without=$5 remove=$6
    echo "== install test: $image"
    # shellcheck disable=SC2086
    docker run --rm ${platform:+--platform "$platform"} ${ISH_MODULE_DOCKER_ARGS:-} \
        -v "$OUT/$dir:/pkgs:ro" -v "$MODULES_DIR:/mods:ro" -e NAMES="${NAMES[*]}" \
        -e WITH="$with" -e WITHOUT="$without" -e REMOVE="$remove" "$image" sh -ec '
        set -e
        cd /pkgs
        # 1. the dependency on the core package is enforced
        if out=$(sh -c "$WITH" 2>&1); then echo "FAIL: installed without intentshell"; exit 1; fi
        echo "$out" | grep -qi intentshell || { echo "FAIL: error does not mention intentshell:"; echo "$out"; exit 1; }
        echo "ok: refused without intentshell"
        # 2. install ignoring the dependency
        sh -c "$WITHOUT" >/dev/null
        for n in $NAMES; do
            if [ -f /mods/$n/main.rs ] || [ -f /mods/$n/src/main.rs ]; then
                f=/usr/lib/ish/modules/$n/module.bin
                [ -x "$f" ] || { echo "FAIL: $f missing or not executable"; exit 1; }
                m=$(stat -c %a "$f"); [ "$m" = 755 ] || { echo "FAIL: $f mode $m"; exit 1; }
                [ "$(stat -c %U "$f")" = root ] || { echo "FAIL: $f not root-owned"; exit 1; }
                "$f" --ish-manifest | grep -q "^version:" || { echo "FAIL: $f has no manifest"; exit 1; }
                continue
            fi
            f=/usr/lib/ish/modules/$n/module.ish
            [ -f "$f" ] || { echo "FAIL: $f missing"; exit 1; }
            m=$(stat -c %a "$f"); [ "$m" = 644 ] || { echo "FAIL: $f mode $m"; exit 1; }
            [ "$(stat -c %U "$f")" = root ] || { echo "FAIL: $f not root-owned"; exit 1; }
            [ "$(sha256sum <"$f")" = "$(sha256sum <"/mods/$n/module.ish")" ] || { echo "FAIL: $f differs from source"; exit 1; }
        done
        [ ! -e /etc/ish/modules.enabled ] || { echo "FAIL: a module was enabled"; exit 1; }
        echo "ok: installed to /usr/lib/ish/modules, not enabled"
        # 3. removal
        sh -c "$REMOVE" >/dev/null
        [ -z "$(ls -A /usr/lib/ish/modules 2>/dev/null)" ] || { echo "FAIL: files left after removal"; ls -R /usr/lib/ish; exit 1; }
        echo "ok: removed cleanly"
    '
}

PKGS='$(for n in $NAMES; do printf "ish-module-%s " "$n"; done)'
for img in docker.io/library/ubuntu:22.04 docker.io/library/debian:12 docker.io/library/debian:13; do
    run_install_test "$img" "" deb/ "dpkg -i *.deb" "dpkg -i --force-depends *.deb" "dpkg -r $PKGS"
done
for img in registry.fedoraproject.org/fedora:44 docker.io/library/almalinux:9 docker.io/opensuse/leap:15.6; do
    run_install_test "$img" "" rpm/ "rpm -i *.rpm" "rpm -i --nodeps *.rpm" "rpm -e $PKGS"
done
run_install_test docker.io/library/archlinux:latest "$PLATFORM" arch/ \
    "pacman -U --noconfirm *.pkg.tar.zst" "pacman -U --noconfirm --nodeps --nodeps *.pkg.tar.zst" "pacman -R --noconfirm $PKGS"
echo
echo "AUR files:"; ls "$OUT"/aur/*/
echo "All module package checks passed."
