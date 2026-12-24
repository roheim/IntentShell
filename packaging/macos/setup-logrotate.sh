#!/bin/sh
# Install logrotate with Homebrew and start its daily service, so the ish log
# gets rotated:
#
#   brew install logrotate
#   brew services start logrotate
#
# Run by start-macos.sh and the .pkg installer. Safe to run again. It never
# fails the caller. Set ISH_SKIP_LOGROTATE=1 to do nothing.
[ "${ISH_SKIP_LOGROTATE:-}" = 1 ] && exit 0

brew=$(command -v brew 2>/dev/null || true)
for b in /opt/homebrew/bin/brew /usr/local/bin/brew; do
    [ -n "$brew" ] || { [ -x "$b" ] && brew=$b; }
done
if [ -z "$brew" ]; then
    echo "ish: Homebrew not found, so logrotate was not installed (https://brew.sh)." >&2
    exit 0
fi

# On a shared Mac, Homebrew belongs to one user; only they can manage it.
# Everyone else's log is rotated by ish itself.
if [ ! -O "$("$brew" --prefix)/etc" ]; then
    exit 0
fi

if ! "$brew" list --versions logrotate >/dev/null 2>&1; then
    echo "ish: installing logrotate with Homebrew..." >&2
    "$brew" install logrotate >&2 || { echo "ish: 'brew install logrotate' failed" >&2; exit 0; }
fi
if ! "$brew" services list 2>/dev/null | grep -Eq '^logrotate[[:space:]]+(started|scheduled)'; then
    "$brew" services start logrotate >&2 || echo "ish: 'brew services start logrotate' failed" >&2
fi
exit 0
