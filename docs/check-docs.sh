#!/usr/bin/env bash
# Check that the documentation still matches the code and the packaging.
#
#   docs/check-docs.sh
#
# Checks (all must pass; tools that are not installed are skipped with a note):
#   - every builtin in src/builtins.rs is documented in docs/src/builtins.md
#     and in man/ish-builtins.7
#   - every environment variable read by the code is documented in
#     docs/src/configuration.md and man/ish-config.5
#   - the version in each man page's .TH line matches Cargo.toml
#   - docs/src/SUMMARY.md lists exactly the pages in docs/src, and relative
#     links between pages point at files that exist
#   - the RPM spec, the Debian manpages file and the macOS tarball script cover
#     every man page
#   - man pages lint cleanly (mandoc -Tlint, groff -ww), if installed
#   - the book builds (mdbook build), if installed
#
# It checks names, versions and files, not prose: it cannot notice that a
# sentence has become false after a behavior change.
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

FAILED=0
note() { printf '  %s\n' "$*"; }
fail() { printf '  FAIL: %s\n' "$*"; FAILED=1; }
step() { printf '%s\n' "$*"; }

escape_re() { printf '%s' "$1" | sed 's/[][\.*^$/|(){}?+]/\\&/g'; }

# ---- builtins -------------------------------------------------------------
step "builtins"
BUILTINS=$(awk '/^const BUILTINS/,/^\];/' src/builtins.rs | grep -o '"[^"]*"' | tr -d '"')
if [ -z "$BUILTINS" ]; then
    fail "could not read the BUILTINS list from src/builtins.rs"
fi
count=0
for name in $BUILTINS; do
    count=$((count + 1))
    # Man pages write `-` as `\-`.
    esc=$(escape_re "$name" | sed 's/-/\\\\?-/g')
    grep -Eq "\`$esc([ \`])" docs/src/builtins.md \
        || fail "builtin '$name' is not documented in docs/src/builtins.md"
    grep -Eq "^\.B[RI]? (.*[ \"])?$esc([ \"]|\$)" man/ish-builtins.7 \
        || fail "builtin '$name' is not documented in man/ish-builtins.7"
done
note "$count builtins checked"

# ---- environment variables ------------------------------------------------
step "environment variables"
VARS=$(grep -ohE 'env::var(_os)?\("[A-Z_0-9]+"\)' src/*.rs | sed 's/.*("\(.*\)")/\1/' | sort -u)
count=0
for v in $VARS; do
    count=$((count + 1))
    grep -q "$v" docs/src/configuration.md \
        || fail "$v is not mentioned in docs/src/configuration.md"
    grep -q "$v" man/ish-config.5 \
        || fail "$v is not mentioned in man/ish-config.5"
done
note "$count variables checked"

# ---- versions ---------------------------------------------------------------
step "versions"
VERSION=$(awk -F'"' '/^version *=/ {print $2; exit}' Cargo.toml)
note "Cargo.toml: $VERSION"
for f in man/*; do
    got=$(sed -n 's/^\.TH .*"IntentShell \([^"]*\)".*/\1/p' "$f" | head -1)
    [ "$got" = "$VERSION" ] || fail "$f has version '${got:-none}' in .TH, expected $VERSION"
done

# ---- book structure -------------------------------------------------------
step "book pages and links"
listed=$(grep -o '([^)]*\.md)' docs/src/SUMMARY.md | tr -d '()' | sort -u)
for p in $listed; do
    [ -f "docs/src/$p" ] || fail "SUMMARY.md lists missing page $p"
done
existing=$(cd docs/src && find . -name '*.md' ! -name SUMMARY.md | sed 's|^\./||' | sort -u)
for p in $existing; do
    printf '%s\n' "$listed" | grep -qx "$p" || fail "docs/src/$p is not listed in SUMMARY.md"
done
for f in $(cd docs/src && find . -name '*.md' | sed 's|^\./||'); do
    dir=$(dirname "docs/src/$f")
    grep -o '](\([^)#]*\)\(#[^)]*\)\{0,1\})' "docs/src/$f" 2>/dev/null \
        | sed 's/^](\(.*\))$/\1/; s/#.*//' | sort -u | while read -r target; do
            case "$target" in
                ''|http*|mailto:*) continue ;;
            esac
            [ -e "$dir/$target" ] || echo "docs/src/$f: broken link to $target"
        done
done > /tmp/ish-docs-links.$$
if [ -s /tmp/ish-docs-links.$$ ]; then
    while read -r line; do fail "$line"; done < /tmp/ish-docs-links.$$
fi
rm -f /tmp/ish-docs-links.$$
note "$(printf '%s\n' "$existing" | wc -l | tr -d ' ') pages checked"

# ---- packaging --------------------------------------------------------------
step "packaging covers every man page"
for f in man/*; do
    base=$(basename "$f")
    grep -q "$base" packaging/rpm/intentshell.spec || fail "RPM spec does not install $base"
    grep -q "$base" packaging/deb/debian/manpages || fail "debian/manpages does not list $base"
done
grep -q 'man/man' build.sh || fail "build.sh does not add man pages to the tarball"

# ---- lint -------------------------------------------------------------------
step "man page lint"
if command -v mandoc >/dev/null 2>&1; then
    out=$(mandoc -Tlint man/* 2>&1)
    if [ -n "$out" ]; then fail "mandoc -Tlint:"; printf '%s\n' "$out" | sed 's/^/        /'; else note "mandoc: clean"; fi
else
    note "mandoc not installed, skipped"
fi
if command -v groff >/dev/null 2>&1; then
    bad=0
    for f in man/*; do
        out=$(groff -man -Tutf8 -ww -z "$f" 2>&1)
        if [ -n "$out" ]; then fail "groff -ww $f:"; printf '%s\n' "$out" | sed 's/^/        /'; bad=1; fi
    done
    [ $bad -eq 0 ] && note "groff: clean"
else
    note "groff not installed, skipped"
fi

# ---- book build -------------------------------------------------------------
step "book build"
if command -v mdbook >/dev/null 2>&1; then
    tmp=$(mktemp -d)
    if mdbook build docs -d "$tmp" >/dev/null 2>"$tmp.log"; then
        note "mdbook: builds ($(find "$tmp" -name '*.html' | wc -l | tr -d ' ') pages)"
    else
        fail "mdbook build failed:"; sed 's/^/        /' "$tmp.log"
    fi
    rm -rf "$tmp" "$tmp.log"
else
    note "mdbook not installed, skipped (cargo install mdbook --locked)"
fi

echo
if [ $FAILED -eq 0 ]; then echo "docs: OK"; else echo "docs: FAILED"; fi
exit $FAILED
