#!/usr/bin/env bash
# Test the macOS disk image: install it, then open ish through ish.app. For CI.
#
#   packaging/macos/test-install.sh dist/macos/ish-<version>-macos-<arch>.dmg
#
# Installs for real with sudo, so it refuses to run where ish is already installed.
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: test-install.sh IMAGE.dmg" >&2; exit 2; }
app=/Applications/ish.app
for f in "$app" /usr/local/bin/ish; do
    [ ! -e "$f" ] || { echo "$f is already installed; not touching it" >&2; exit 2; }
done
tmp=$(mktemp -d)
trap 'hdiutil detach -quiet "$tmp/dmg" 2>/dev/null || true; rm -rf "$tmp"' EXIT
check() { local what=$1; shift; "$@" || { echo "FAILED: $what" >&2; exit 1; }; echo "ok: $what"; }

before=$(stat -f '%Sp %Su:%Sg' /Applications)
mkdir "$tmp/dmg"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$tmp/dmg" "$1"
sudo installer -pkg "$tmp"/dmg/*.pkg -target /
check "ish is installed" test -x /usr/local/bin/ish
check "ish.app is installed" test -x "$app/Contents/MacOS/ish"
check "/Applications keeps its permissions" test "$(stat -f '%Sp %Su:%Sg' /Applications)" = "$before"

open "$app"
pid=
for _ in $(seq 40); do
    pid=$(pgrep -x ish | head -1) && break
    sleep 0.5
done
check "opening ish.app starts ish" test -n "$pid"
sleep 2
check "it is the installed ish, in a terminal, still open" \
    grep -qE '^ttys[0-9]+ +/usr/local/bin/ish$' <<<"$(ps -o tty=,command= -p "$pid")"
kill -HUP "$pid"
echo "macOS installer: all checks passed"
