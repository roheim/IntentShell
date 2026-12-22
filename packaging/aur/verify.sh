#!/usr/bin/env bash
# Build both AUR packages in a clean archlinux container, run namcap on the
# PKGBUILDs and the built packages, and check the committed .SRCINFO files are
# current. Needs docker. Usage: packaging/aur/verify.sh [intentshell|intentshell-git]
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
IMAGE=${ISH_ARCH_IMAGE:-docker.io/library/archlinux:latest}
PLATFORM=${ISH_ARCH_PLATFORM:-linux/amd64}   # the archlinux image is amd64-only
PKGS=${*:-"intentshell intentshell-git"}

inner() {
    pacman -Syu --noconfirm --needed base-devel rust git namcap sudo
    useradd -m builder
    for p in $PKGS; do
        w=/home/builder/$p; mkdir -p "$w"; cp "/aur/$p"/PKGBUILD "/aur/$p"/*.install "$w/"
        chown -R builder "$w"
        sudo -E -u builder env HOME=/home/builder bash -c "cd $w && makepkg --printsrcinfo | diff - /aur/$p/.SRCINFO && echo '.SRCINFO ok: $p'"
        echo "== namcap PKGBUILD ($p)"; namcap "$w/PKGBUILD" || true
        sudo -E -u builder env HOME=/home/builder bash -c "cd $w && makepkg --noconfirm"
        echo "== namcap package ($p)"; namcap "$w"/*.pkg.tar.zst || true
        pacman -U --noconfirm "$w"/*.pkg.tar.zst
        ish -c 'echo ish works: $((6*7))'
        grep -x /usr/bin/ish /etc/shells
        pacman -R --noconfirm "$p"
        ! grep -qx /usr/bin/ish /etc/shells && echo "shells entry removed ok"
    done
}

if [ "${1:-}" = --inner ]; then PKGS=${2:-$PKGS}; inner; exit; fi
docker run --rm --platform "$PLATFORM" ${ISH_ARCH_DOCKER_ARGS:-} -v "$HERE:/aur:ro" "$IMAGE" \
    bash /aur/verify.sh --inner "$PKGS"
