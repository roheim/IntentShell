#!/usr/bin/env bash
# Make ish.app, the macOS app that opens a terminal window running ish.
#
#   packaging/macos/make-app.sh VERSION OUTPUT_DIR      -> OUTPUT_DIR/ish.app
#
# The app holds no copy of the shell: it opens Resources/ish.command, which starts the
# installed ish (/usr/local/bin/ish first). macOS opens .command files in Terminal, or in
# the terminal app the user made the default. Used by build.sh.
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: make-app.sh VERSION OUTPUT_DIR" >&2; exit 2; }
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
app=$2/ish.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 0644 "$ROOT/assets/logo/ish.icns" "$app/Contents/Resources/ish.icns"
install -m 0755 "$ROOT/packaging/macos/app/ish.command" "$app/Contents/Resources/ish.command"
install -m 0755 "$ROOT/packaging/macos/app/launcher" "$app/Contents/MacOS/ish"
sed "s/@VERSION@/$1/g" "$ROOT/packaging/macos/app/Info.plist" >"$app/Contents/Info.plist"
printf 'APPL????' >"$app/Contents/PkgInfo"
plutil -lint -s "$app/Contents/Info.plist"
