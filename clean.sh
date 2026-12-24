#!/usr/bin/env bash
# Delete generated files from this checkout, one category at a time.
#
#   ./clean.sh [options]
#
# For each category that has something to delete, this lists the paths and their
# sizes and asks before deleting them. The default answer is no.
#
# Categories:
#   build     cargo output: target/ and modules/*/target/
#   modules   compiled modules: modules/*/module.bin (.exe on Windows)
#   packages  everything build.sh wrote to dist/, older versions included
#   docs      the built book: docs/book/
#   junk      .DS_Store, *.rs.bk, *.pdb, rustc-ice-*.txt and mutants.out*/
#
# Options:
#   -n, --dry-run   list what each category would delete; ask nothing, delete nothing
#   -h, --help      show this help
#
# Answers: y deletes the category, n (or Enter) keeps it, q stops.
#
# Safety: a path that is, or contains, a file tracked by git is never deleted, and
# nothing outside this checkout is touched (~/.intentshell and ~/.cargo stay).
# Exit status: 0 done / nothing to do, 1 something could not be deleted, 2 usage error.
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd) || exit 2
cd "$ROOT" || exit 2

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    B=$'\033[1m'; G=$'\033[32m'; R=$'\033[31m'; Y=$'\033[33m'; N=$'\033[0m'
else
    B=; G=; R=; Y=; N=
fi
usage() { sed -n '2,24p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }

DRY=0
while [ $# -gt 0 ]; do
    case $1 in
        -n|--dry-run) DRY=1 ;;
        -h|--help)    usage 0 ;;
        *) printf 'unknown argument: %s\n\n' "$1" >&2; usage 2 >&2 ;;
    esac
    shift
done

[ -f Cargo.toml ] && [ -f build.sh ] || { echo "clean.sh: $ROOT is not an IntentShell checkout" >&2; exit 2; }

# In a git checkout, tracked files are protected. If git is there but cannot answer
# (not installed, or it refuses the directory), stop instead of deleting unchecked.
IN_GIT=0
if [ -e .git ]; then
    git ls-files >/dev/null || { echo "clean.sh: git cannot list the tracked files, so nothing was deleted" >&2; exit 2; }
    IN_GIT=1
fi

# candidates CATEGORY: print the paths it covers, NUL-separated (they may not exist).
candidates() {
    case $1 in
        build)    printf '%s\0' target modules/*/target ;;
        modules)  printf '%s\0' modules/*/module.bin modules/*/module.bin.exe ;;
        packages) printf '%s\0' dist ;;
        docs)     printf '%s\0' docs/book ;;
        junk)
            # skip .git, .claude (may hold other worktrees) and what other categories cover
            find . \( -path ./.git -o -path ./.claude -o -path ./dist -o -path ./docs/book \
                      -o -path ./target -o -path './modules/*/target' \) -prune \
                -o -type d -name 'mutants.out*' -prune -print0 \
                -o -type f \( -name .DS_Store -o -name '*.rs.bk' -o -name '*.pdb' \
                              -o -name 'rustc-ice-*.txt' \) -print0 ;;
    esac
}

describe() {
    case $1 in
        build)    echo "cargo build output (the next build starts from scratch)" ;;
        modules)  echo "compiled module binaries" ;;
        packages) echo "built packages and installers in dist/" ;;
        docs)     echo "the built documentation book" ;;
        junk)     echo "editor, OS and compiler leftovers" ;;
    esac
}

human() { awk -v k="$1" 'BEGIN { split("KB MB GB TB", u, " "); i = 1
    while (k >= 1024 && i < 4) { k /= 1024; i++ }
    printf (i == 1 ? "%d %s" : "%.1f %s"), k, u[i] }'; }
size_kb() { du -sk -- "$1" 2>/dev/null | awk '{ s = $1 } END { print s + 0 }'; }
exists() { [ -e "$1" ] || [ -L "$1" ]; }

FOUND=0 FREED=0 FAILED=0
for category in build modules packages docs junk; do
    PATHS=() total=0 listing=
    while IFS= read -r -d '' path; do
        path=${path#./}
        exists "$path" || continue
        if [ "$IN_GIT" = 1 ] && [ -n "$(git ls-files -- ":(literal)$path")" ]; then
            printf '%swarning:%s keeping %s: it has files tracked by git\n' "$Y" "$N" "$path" >&2
            continue
        fi
        kb=$(size_kb "$path")
        total=$((total + kb))
        PATHS+=("$path")
        listing+=$(printf '  %9s  %s' "$(human "$kb")" "$path")$'\n'
    done < <(candidates "$category")
    [ ${#PATHS[@]} -gt 0 ] || continue
    FOUND=1

    printf '%s==> %s%s: %s, %s\n%s' "$B" "$category" "$N" "$(describe "$category")" "$(human "$total")" "$listing"
    if [ "$DRY" = 1 ]; then
        FREED=$((FREED + total))
        echo
        continue
    fi

    while :; do
        printf 'Delete %s? [y/N/q] ' "$category"
        # end of input counts as "no"
        IFS= read -r answer || { answer=n; echo; }
        case $answer in
            y|Y|yes|Yes|YES) answer=y; break ;;
            n|N|no|No|NO|'') answer=n; break ;;
            q|Q|quit)        answer=q; break ;;
            *) echo "Please answer y, n or q." ;;
        esac
    done
    [ "$answer" = q ] && { echo "Stopped."; break; }
    if [ "$answer" = n ]; then
        printf 'Kept %s.\n\n' "$category"
        continue
    fi
    left=0 ok=1
    for path in "${PATHS[@]}"; do
        rm -rf -- "$path"
        if exists "$path"; then left=$((left + $(size_kb "$path"))); FAILED=1 ok=0
            printf '%serror:%s could not delete all of %s\n' "$R" "$N" "$path" >&2
        fi
    done
    FREED=$((FREED + total - left))
    [ "$ok" = 0 ] || printf '%sDeleted%s %s.\n' "$G" "$N" "$category"
    echo
done

if [ "$FOUND" = 0 ]; then
    echo "Nothing to clean."
elif [ "$DRY" = 1 ]; then
    echo "Dry run: nothing was deleted. All categories together: $(human "$FREED")."
else
    echo "Freed $(human "$FREED")."
fi
exit $FAILED
