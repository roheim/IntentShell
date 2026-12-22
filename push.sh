#!/usr/bin/env bash
# Publish master (and release tags) from your own checkout.
#
#   ./push.sh [options]
#
# Sandboxed Claude sessions can push claude/* branches but not master or tags.
# This script runs on your machine, shows what is pending, optionally merges
# claude/* branches into master, and pushes master plus any new tags.
#
# Options:
#   -m, --merge BRANCH   merge origin/BRANCH (e.g. claude/foo) into master first;
#                        repeatable. Fast-forwards when possible, else a merge commit.
#   -a, --merge-all      merge every origin/claude/* branch that is ahead of master
#   -t, --tag            create an annotated tag v<Cargo.toml version> on master if missing
#   -T, --no-tags        do not push tags
#   -r, --remote NAME    remote to use (default: origin)
#   -b, --main NAME      main branch (default: master)
#   -n, --dry-run        show the plan and run `git push --dry-run`; change nothing
#   -y, --yes            skip the confirmation prompt
#   -h, --help           show this help
#
# Safety: never force-pushes, never rewrites or moves an existing tag, refuses
# to run on a dirty tree or off the main branch, and aborts if local and remote
# master have diverged or a merge conflicts (the merge is rolled back).
# Exit status: 0 done / nothing to do, 1 aborted by you, 2 error.
set -uo pipefail

DRY_TAG= REMOTE=origin MAIN=master DRY=0 YES=0 PUSH_TAGS=1 MK_TAG=0 ALL=0
MERGES=()

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    B=$'\033[1m'; R=$'\033[31m'; Y=$'\033[33m'; N=$'\033[0m'
else
    B=; R=; Y=; N=
fi
usage() { sed -n '2,27p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
log()  { printf '%s==>%s %s\n' "$B" "$N" "$*"; }
warn() { printf '%swarning:%s %s\n' "$Y" "$N" "$*" >&2; }
die()  { printf '%serror:%s %s\n' "$R" "$N" "$*" >&2; exit 2; }

while [ $# -gt 0 ]; do
    case $1 in
        -m|--merge)   [ $# -ge 2 ] || die "$1 needs a branch name"; MERGES+=("$2"); shift ;;
        -a|--merge-all) ALL=1 ;;
        -t|--tag)     MK_TAG=1 ;;
        -T|--no-tags) PUSH_TAGS=0 ;;
        -r|--remote)  [ $# -ge 2 ] || die "$1 needs a name"; REMOTE=$2; shift ;;
        -b|--main)    [ $# -ge 2 ] || die "$1 needs a name"; MAIN=$2; shift ;;
        -n|--dry-run) DRY=1 ;;
        -y|--yes)     YES=1 ;;
        -h|--help)    usage 0 ;;
        *) echo "unknown option: $1" >&2; usage 2 ;;
    esac
    shift
done

cd "$(git rev-parse --show-toplevel 2>/dev/null)" || die "not inside a git repository"

# --- preflight -------------------------------------------------------------
cur=$(git symbolic-ref --short -q HEAD || true)
[ "$cur" = "$MAIN" ] || die "on '${cur:-detached HEAD}', not '$MAIN'; run: git switch $MAIN"
[ -z "$(git status --porcelain)" ] || die "working tree is dirty; commit or stash first"
[ -z "$(git ls-files -u)" ] && [ ! -e "$(git rev-parse --git-path MERGE_HEAD)" ] \
    || die "a merge is in progress; finish or abort it first"

log "Fetching $REMOTE"
git fetch --prune "$REMOTE" || die "fetch failed"
git rev-parse -q --verify "refs/remotes/$REMOTE/$MAIN" >/dev/null \
    || die "$REMOTE/$MAIN does not exist"

# --- main vs remote main ---------------------------------------------------
read -r behind ahead < <(git rev-list --left-right --count "$REMOTE/$MAIN...$MAIN")
if [ "$behind" -gt 0 ] && [ "$ahead" -gt 0 ]; then
    die "$MAIN and $REMOTE/$MAIN have diverged ($ahead local, $behind remote commits). Resolve by hand; this script will not rewrite history."
fi
if [ "$behind" -gt 0 ]; then
    log "$MAIN is $behind commit(s) behind $REMOTE/$MAIN"
    if [ "$DRY" = 1 ]; then echo "  (dry run) would fast-forward"
    else git merge --ff-only "$REMOTE/$MAIN" >/dev/null || die "fast-forward failed"; fi
fi

# --- claude/* branches -----------------------------------------------------
log "Pending branches on $REMOTE (claude/*)"
pending=()
while read -r ref; do
    br=${ref#"refs/remotes/$REMOTE/"}
    n=$(git rev-list --count "$MAIN..$ref")
    [ "$n" -gt 0 ] || continue
    pending+=("$br")
    printf '  %-45s %s commit(s) ahead\n' "$br" "$n"
    git log --oneline --no-decorate "$MAIN..$ref" | head -5 | sed 's/^/      /'
done < <(git for-each-ref --format='%(refname)' "refs/remotes/$REMOTE/claude/")
[ ${#pending[@]} -gt 0 ] || echo "  none"

if [ "$ALL" = 1 ]; then MERGES+=(${pending[@]+"${pending[@]}"}); fi

# --- merges ----------------------------------------------------------------
planned_merges=()
for br in ${MERGES[@]+"${MERGES[@]}"}; do
    git rev-parse -q --verify "refs/remotes/$REMOTE/$br" >/dev/null \
        || die "no such branch on $REMOTE: $br"
    case " ${planned_merges[*]-} " in *" $br "*) continue ;; esac
    planned_merges+=("$br")
done

if [ ${#planned_merges[@]} -gt 0 ]; then
    log "Merging into $MAIN: ${planned_merges[*]}"
    for br in "${planned_merges[@]}"; do
        ref=$REMOTE/$br
        if git merge-base --is-ancestor "$ref" "$MAIN"; then echo "  $br: already in $MAIN"; continue; fi
        if git merge-base --is-ancestor "$MAIN" "$ref"; then how="fast-forward"; else how="merge commit"; fi
        if [ "$DRY" = 1 ]; then
            # Check for conflicts without touching the tree.
            if git merge-tree --write-tree "$MAIN" "$ref" >/dev/null 2>&1; then
                echo "  (dry run) $br: would $how"
            else
                echo "  (dry run) $br: would CONFLICT; resolve by hand"
            fi
            continue
        fi
        if [ "$how" = "fast-forward" ]; then
            git merge --ff-only "$ref" >/dev/null || die "fast-forward of $br failed"
        else
            if ! git merge --no-ff -m "Merge $ref into $MAIN" "$ref" >/dev/null 2>&1; then
                git merge --abort 2>/dev/null
                die "merge of $br conflicts; rolled back. Merge it by hand."
            fi
        fi
        echo "  $br: $how"
    done
fi

# --- tags ------------------------------------------------------------------
if [ "$MK_TAG" = 1 ]; then
    ver=$(awk -F'"' '/^version *=/ {print $2; exit}' Cargo.toml)
    [ -n "$ver" ] || die "could not read version from Cargo.toml"
    tag=v$ver
    if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
        echo "tag $tag already exists"
    elif [ "$DRY" = 1 ]; then
        echo "(dry run) would create annotated tag $tag"; DRY_TAG=$tag
    else
        git tag -a "$tag" -m "IntentShell $ver" || die "could not create tag $tag"
        echo "created tag $tag"
    fi
fi

new_tags=()
if [ "$PUSH_TAGS" = 1 ]; then
    remote_tags=$(git ls-remote --tags "$REMOTE" 2>/dev/null | awk '{print $2}' | grep -v '\^{}$' || true)
    while read -r t; do
        [ -n "$t" ] || continue
        if printf '%s\n' "$remote_tags" | grep -qx "refs/tags/$t"; then
            local_sha=$(git rev-parse "refs/tags/$t^{}")
            remote_line=$(git ls-remote "$REMOTE" "refs/tags/$t^{}" "refs/tags/$t" | awk 'END{print $1}')
            [ "$remote_line" = "$local_sha" ] || warn "tag $t differs from $REMOTE; leaving it alone"
            continue
        fi
        new_tags+=("$t")
    done < <(git tag --list)
fi

# --- plan ------------------------------------------------------------------
read -r behind ahead < <(git rev-list --left-right --count "$REMOTE/$MAIN...$MAIN")
log "Plan"
echo "  $MAIN -> $REMOTE/$MAIN: $ahead commit(s) to push"
[ "$ahead" -gt 0 ] && git log --oneline --no-decorate "$REMOTE/$MAIN..$MAIN" | head -20 | sed 's/^/      /'
echo "  tags to push: ${new_tags[*]:-none}${DRY_TAG:+ (+ $DRY_TAG, to be created)}"

if [ "$DRY" = 1 ]; then
    if [ "$ahead" -gt 0 ] || [ ${#new_tags[@]} -gt 0 ]; then
        log "git push --dry-run"
        git push --dry-run "$REMOTE" "$MAIN" ${new_tags[@]+"${new_tags[@]/#/refs/tags/}"}
    fi
    log "Dry run: nothing was changed or pushed"
    exit 0
fi

if [ "$ahead" -eq 0 ] && [ ${#new_tags[@]} -eq 0 ]; then
    log "Nothing to push"; exit 0
fi

if [ "$YES" != 1 ]; then
    [ -t 0 ] || die "not a terminal; pass --yes to push without a prompt"
    read -r -p "Push to $REMOTE? [y/N] " ans
    case $ans in y|Y|yes|YES) ;; *) echo "aborted; local changes (merges, tags) are kept"; exit 1 ;; esac
fi

# No --force anywhere: a non-fast-forward is rejected by git.
git push "$REMOTE" "$MAIN" ${new_tags[@]+"${new_tags[@]/#/refs/tags/}"} || die "push failed"
log "Pushed"
