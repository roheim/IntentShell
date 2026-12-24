#!/usr/bin/env bash
# Make a compressed disk image from a directory, without mounting anything.
#
#   packaging/macos/make-dmg.sh VOLUME_NAME DIRECTORY OUTPUT.dmg
#
# `hdiutil create -srcfolder` mounts a scratch image while it copies and sometimes
# leaves the result attached, so the new .dmg cannot be opened until it is ejected.
# makehybrid + convert never attach an image. Used by build.sh and build-modules.sh.
set -euo pipefail
[ $# -eq 3 ] || { echo "usage: make-dmg.sh VOLUME_NAME DIRECTORY OUTPUT.dmg" >&2; exit 2; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
hdiutil makehybrid -quiet -hfs -hfs-volume-name "$1" -o "$tmp/raw.dmg" "$2"
rm -f "$3"
hdiutil convert -quiet "$tmp/raw.dmg" -format UDZO -o "$3"
