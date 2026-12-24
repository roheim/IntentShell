#!/usr/bin/env bash
# Make the app icons from ish-icon.svg:
#
#   assets/logo/make-icons.sh
#
#   ish.icns   macOS, used by packaging/macos/make-app.sh. The artwork fills 824 of 1024
#              pixels, the margin macOS app icons have.
#   ish.ico    Windows, built into ish.exe by build.rs.
#
# Both files are committed, so builds need none of these tools. Run it on a Mac after
# changing the logo. Needs rsvg-convert and ImageMagick (brew install librsvg imagemagick).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
for tool in rsvg-convert magick iconutil; do
    command -v "$tool" >/dev/null 2>&1 || { echo "make-icons.sh: $tool not found" >&2; exit 127; }
done
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

mkdir "$tmp/ish.iconset"
mac_png() { # SIZE NAME
    local art=$(($1 * 824 / 1024))
    [ $((($1 - art) % 2)) -eq 0 ] || art=$((art + 1))
    local margin=$((($1 - art) / 2))
    rsvg-convert -w "$art" -h "$art" --page-width "$1" --page-height "$1" \
        --left "$margin" --top "$margin" ish-icon.svg -o "$tmp/ish.iconset/icon_$2.png"
}
for s in 16 32 128 256 512; do
    mac_png "$s" "${s}x$s"
    mac_png $((s * 2)) "${s}x$s@2x"
done
iconutil -c icns "$tmp/ish.iconset" -o ish.icns

pngs=()
for s in 16 20 24 32 40 48 64 256; do
    rsvg-convert -w "$s" -h "$s" ish-icon.svg -o "$tmp/$s.png"
    pngs+=("$tmp/$s.png")
done
magick "${pngs[@]}" ish.ico
ls -l ish.icns ish.ico
