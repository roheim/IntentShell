#!/usr/bin/env bash
# Publish (or update) the AUR packages from this directory. Run it yourself:
# it pushes to the AUR over SSH with *your* key and shows a diff first.
#
#   packaging/aur/publish.sh                 # both packages
#   packaging/aur/publish.sh intentshell     # just one
#   packaging/aur/publish.sh --dry-run       # clone + show the diff, push nothing
#
# One-time setup is in packaging/aur/README.md (account, SSH key).
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
DRY=0; PKGS=()
for a in "$@"; do
    case $a in
        --dry-run) DRY=1 ;;
        -h|--help) sed -n '2,9p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        intentshell|intentshell-git) PKGS+=("$a") ;;
        *) echo "unknown argument: $a" >&2; exit 2 ;;
    esac
done
[ ${#PKGS[@]} -gt 0 ] || PKGS=(intentshell intentshell-git)

WORK=$(mktemp -d); trap 'rm -rf "$WORK"' EXIT
for p in "${PKGS[@]}"; do
    echo "== $p"
    git clone -q "ssh://aur@aur.archlinux.org/$p.git" "$WORK/$p"   # empty repo on first push: that is fine
    git -C "$WORK/$p" checkout -q -B master
    cp "$HERE/$p"/{PKGBUILD,.SRCINFO,intentshell.install} "$WORK/$p/"
    git -C "$WORK/$p" add -A
    if git -C "$WORK/$p" diff --cached --quiet; then echo "no changes"; continue; fi
    git -C "$WORK/$p" --no-pager diff --cached --stat
    [ $DRY -eq 1 ] && continue
    ver=$(sed -n 's/^\tpkgver = //p' "$HERE/$p/.SRCINFO"); rel=$(sed -n 's/^\tpkgrel = //p' "$HERE/$p/.SRCINFO")
    read -r -p "Commit and push $p $ver-$rel to the AUR? [y/N] " ans
    [ "$ans" = y ] || { echo "skipped $p"; continue; }
    git -C "$WORK/$p" commit -q -m "$( [ -n "$(git -C "$WORK/$p" log -1 --format=%H 2>/dev/null)" ] && echo "Update to $ver-$rel" || echo "Initial import" )"
    git -C "$WORK/$p" push origin master
done
