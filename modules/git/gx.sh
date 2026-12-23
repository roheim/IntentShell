#!/bin/sh
# Helper for the `git` module (module.ish). Plain POSIX sh: the parts that are
# awkward in ish (scanning diffs, tables, loops over repositories) live here.
# Run as: sh gx.sh COMMAND [ARGS]. It never changes a repository except where
# a command says so; module.ish decides when to call it.

cmd=$1
[ $# -gt 0 ] && shift

case "$cmd" in

# scan: look at what is staged and print one finding per line as
#   KIND|FILE|DETAIL      KIND is secret, key, file, large, marker or binary
scan)
  max_mb=${1:-5}
  (
  # Sensitive-looking file names.
  git diff --cached --name-only --diff-filter=AM | while IFS= read -r f; do
    b=$(basename "$f")
    case "$b" in
      .env|.env.*|*.pem|*.p12|*.pfx|*.key|id_rsa|id_dsa|id_ecdsa|id_ed25519|*.keystore|*.jks|.netrc|.npmrc|.pypirc|credentials|credentials.json)
        case "$b" in *.example|*.sample|*.template) ;; *) echo "file|$f|looks like a credentials file" ;; esac ;;
    esac
  done
  # Large files (size of the staged blob).
  git diff --cached --name-only --diff-filter=AM | while IFS= read -r f; do
    sz=$(git cat-file -s ":$f" 2>/dev/null || echo 0)
    if [ "$sz" -gt $((max_mb * 1024 * 1024)) ]; then
      echo "large|$f|$((sz / 1024 / 1024)) MB (limit $max_mb MB; set GX_MAX_MB to change)"
    fi
  done
  # Added lines only (-U0). awk just splits them into a file list and a line
  # list (same line numbers); grep -E does the matching, since awk dialects
  # differ on regex intervals.
  tmp=$(mktemp -d)
  git diff --cached -U0 --no-color --no-ext-diff | awk -v fl="$tmp/files" -v ll="$tmp/lines" '
    /^\+\+\+ b\// { file = substr($0, 7); next }
    /^\+\+\+ / { next }
    /^\+/ { print file > fl; print substr($0, 2) > ll }'
  if [ -s "$tmp/lines" ]; then
    hit() { # PATTERN KIND DETAIL
      grep -nE -e "$1" "$tmp/lines" | cut -d: -f1 | while read -r n; do
        echo "$2|$(sed -n "${n}p" "$tmp/files")|$3"
      done
    }
    hit '^(<<<<<<<|>>>>>>>)( |$)' marker "conflict marker left in the file"
    hit '[-]{5}BEGIN ([A-Z]+ )?PRIVATE KEY[-]{5}' key "private key"
    hit 'AKIA[0-9A-Z]{16}' secret "AWS access key id"
    hit 'gh[pousr]_[A-Za-z0-9]{36,}' secret "GitHub token"
    hit 'xox[baprs]-[A-Za-z0-9-]{10,}' secret "Slack token"
    hit 'sk-[A-Za-z0-9_-]{20,}' secret "API key (sk-...)"
    hit "([Aa][Pp][Ii][_-]?[Kk][Ee][Yy]|[Ss][Ee][Cc][Rr][Ee][Tt]|[Pp]ass(wor)?d|[Tt][Oo][Kk][Ee][Nn])[A-Za-z0-9_]*[[:space:]]*[:=][[:space:]]*[\"'][^\"' ]{8,}[\"']" secret "hard-coded credential"
  fi
  rm -rf "$tmp"
  ) | sort -u
  ;;

# branches BASE: table of local branches
#   NAME | upstream | ahead/behind | merged into BASE | age | last subject
branches)
  base=$1
  cur=$(git symbolic-ref --short -q HEAD)
  merged=$(git branch --format='%(refname:short)' --merged "$base" 2>/dev/null)
  git for-each-ref --sort=-committerdate \
    --format='%(refname:short)|%(upstream:short)|%(upstream:track,nobracket)|%(committerdate:relative)|%(subject)' refs/heads |
  awk -F'|' -v cur="$cur" -v base="$base" -v merged="$merged" '
    BEGIN { n = split(merged, m, "\n"); for (i = 1; i <= n; i++) isMerged[m[i]] = 1
            printf "%-2s %-28s %-24s %-14s %-8s %s\n", "", "BRANCH", "UPSTREAM", "STATE", "MERGED", "LAST COMMIT" }
    {
      mark = ($1 == cur) ? "*" : " "
      up = ($2 == "") ? "-" : $2
      st = ($3 == "") ? ($2 == "" ? "local" : "in sync") : $3
      mg = ($1 == base) ? "base" : (isMerged[$1] ? "yes" : "no")
      printf "%-2s %-28s %-24s %-14s %-8s %s (%s)\n", mark, $1, up, st, mg, substr($5, 1, 50), $4
    }'
  ;;

# stale-locks [MINUTES]: lock files in the git dir untouched for MINUTES (10):
# no git operation holds a lock that long, so they are leftovers of a crash
stale-locks)
  gd=$(git rev-parse --absolute-git-dir) || exit 1
  find "$gd" -name '*.lock' -type f -mmin +"${1:-10}" 2>/dev/null
  ;;

# old-stashes DAYS: stash refs (stash@{n}) older than DAYS, oldest last
old-stashes)
  days=$1
  now=$(date +%s)
  git stash list --format='%gd|%ct' 2>/dev/null | while IFS='|' read -r ref ts; do
    age=$(( (now - ts) / 86400 ))
    [ "$age" -ge "$days" ] && echo "$ref|$age"
  done
  ;;

# nextver KIND LAST: next version from the last tag (v1.2.3 or 1.2.3)
nextver)
  kind=$1
  last=$2
  pre=""
  case "$last" in v*) pre=v; last=${last#v} ;; esac
  [ -z "$last" ] && { last=0.0.0; pre=v; }
  echo "$last" | awk -F. -v kind="$kind" -v pre="$pre" '
    { maj = $1 + 0; min = $2 + 0; pat = $3 + 0 }
    kind == "major" { maj++; min = 0; pat = 0 }
    kind == "minor" { min++; pat = 0 }
    kind == "patch" { pat++ }
    { printf "%s%d.%d.%d\n", pre, maj, min, pat }'
  ;;

# repos DIR [--fetch]: status table of every repository under DIR (3 levels)
repos)
  dir=${1:-.}
  fetch=$2
  printf '%-34s %-18s %-8s %-9s %s\n' REPO BRANCH CHANGES SYNC STASH
  find "$dir" -maxdepth 3 -name .git -prune 2>/dev/null | sort | while IFS= read -r g; do
    r=$(dirname "$g")
    [ "$fetch" = "--fetch" ] && git -C "$r" fetch --quiet --all --prune >/dev/null 2>&1
    br=$(git -C "$r" symbolic-ref --short -q HEAD || echo "(detached)")
    ch=$(git -C "$r" status --porcelain 2>/dev/null | wc -l | tr -d ' ')
    st=$(git -C "$r" stash list 2>/dev/null | wc -l | tr -d ' ')
    sync="-"
    if git -C "$r" rev-parse -q --verify '@{u}' >/dev/null 2>&1; then
      lr=$(git -C "$r" rev-list --left-right --count '@{u}...HEAD' 2>/dev/null)
      behind=$(echo "$lr" | awk '{print $1}')
      ahead=$(echo "$lr" | awk '{print $2}')
      if [ "$ahead" = 0 ] && [ "$behind" = 0 ]; then sync="ok"; else sync="+$ahead/-$behind"; fi
    fi
    name=$(printf '%s' "$r" | sed "s#^$dir/##")
    [ "$name" = "$r" ] && name=$r
    printf '%-34s %-18s %-8s %-9s %s\n' "$name" "$br" "$ch" "$sync" "$st"
  done
  ;;

# repo-paths DIR: one repository path per line
repo-paths)
  find "${1:-.}" -maxdepth 3 -name .git -prune 2>/dev/null | sort | while IFS= read -r g; do dirname "$g"; done
  ;;

# large-tracked MB: tracked files bigger than MB megabytes
large-tracked)
  mb=${1:-5}
  git ls-files -z 2>/dev/null | xargs -0 -n 200 sh -c '
    for f in "$@"; do
      [ -f "$f" ] || continue
      sz=$(wc -c < "$f" | tr -d " ")
      [ "$sz" -gt '"$((mb * 1024 * 1024))"' ] && echo "$((sz / 1024 / 1024)) MB  $f"
    done' _
  ;;

# backups: safety backups, newest first
backups)
  git for-each-ref --sort=-refname --format='%(refname)' refs/ish/backup | grep -v -- '-wip$' | while IFS= read -r r; do
    id=${r#refs/ish/backup/}
    sha=$(git rev-parse --short "$r")
    subj=$(git log -1 --format=%s "$r")
    w=""
    git show-ref --verify --quiet "$r-wip" && w="  +uncommitted changes"
    echo "$id  $sha  $subj$w"
  done
  ;;

# prune-backups KEEP: drop all but the newest KEEP backups
prune-backups)
  keep=$1
  git for-each-ref --sort=-refname --format='%(refname)' refs/ish/backup | grep -v -- '-wip$' | tail -n +$((keep + 1)) | while IFS= read -r r; do
    git update-ref -d "$r"
    git update-ref -d "$r-wip" 2>/dev/null
  done
  ;;

# lost: unreachable commits
lost)
  found=0
  for sha in $(git fsck --no-reflogs --lost-found 2>/dev/null | sed -n 's/^dangling commit //p'); do
    git log -1 --format='%h  %ci  %s' "$sha"
    found=1
  done
  [ "$found" = 0 ] && echo "gx: nothing lost (no unreachable commits)"
  exit 0
  ;;

*)
  echo "gx.sh: unknown command: $cmd" >&2
  exit 2
  ;;
esac
