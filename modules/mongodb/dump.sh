#!/bin/sh
# dump.sh: the mongodump / mongorestore half of the IntentShell `mongodb`
# module. Run by module.ish as `sh dump.sh dump|restore ...`.
#
# It exists so a password never appears on a command line: credentials come from
# the environment (MDB_URI, MDB_USER, MDB_PASSWORD, MDB_AUTHDB, MDB_HOST,
# MDB_PORT, MDB_TLS, MDB_TLS_CA) and are handed to the tool through a private
# temporary --config file that is removed on exit.
#
#   dump.sh dump    OUTDIR DB|- "FLAGS"     FLAGS: --gzip --oplog (DB - means all)
#   dump.sh restore DIR    DB|- "FLAGS"     FLAGS: --gzip --drop
#   MDB_DUMP / MDB_RESTORE name the binaries (default mongodump / mongorestore).

set -u
mode=${1:-}
dir=${2:-}
[ -n "$mode" ] && [ -n "$dir" ] || { echo "usage: dump.sh dump|restore DIR [options]" >&2; exit 2; }
shift 2

db=${1:--}
[ "$db" = - ] && db=""
extra=${2:-}
# $extra holds only the fixed flags --gzip --oplog --drop, set by module.ish
for f in $extra; do
  case "$f" in --gzip|--oplog|--drop) ;; *) echo "dump.sh: unknown option $f" >&2; exit 2 ;; esac
done

case $mode in
  dump) bin=${MDB_DUMP:-mongodump} ;;
  restore) bin=${MDB_RESTORE:-mongorestore} ;;
  *) echo "dump.sh: unknown mode $mode" >&2; exit 2 ;;
esac

umask 077
# a password is only handed over through --config, which database tools older than 4.2 lack
if [ -n "${MDB_PASSWORD:-}${MDB_URI:-}" ] && ! "$bin" --help 2>&1 | grep -q -- '--config'; then
  echo "dump.sh: $bin is too old to take a password without putting it on the command line; install MongoDB Database Tools 100.x or newer" >&2
  exit 1
fi
cfg=$(mktemp "${TMPDIR:-/tmp}/ish-mdb.XXXXXX") || exit 1
trap 'rm -f "$cfg"' EXIT HUP INT TERM

# YAML double-quoted scalar
q() { printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')"; }

if [ -n "${MDB_URI:-}" ]; then
  printf 'uri: %s\n' "$(q "$MDB_URI")" > "$cfg"
  set -- --config "$cfg"
else
  host=${MDB_HOST:-127.0.0.1}
  port=${MDB_PORT:-27017}
  if [ -n "${MDB_PASSWORD:-}" ]; then printf 'password: %s\n' "$(q "$MDB_PASSWORD")" > "$cfg"; fi
  set -- --host "$host" --port "$port"
  if [ -n "${MDB_USER:-}" ]; then
    set -- "$@" --username "$MDB_USER" --authenticationDatabase "${MDB_AUTHDB:-admin}"
    [ -s "$cfg" ] && set -- "$@" --config "$cfg"
  fi
  if [ "${MDB_TLS:-0}" = 1 ]; then
    set -- "$@" --ssl
    [ -n "${MDB_TLS_CA:-}" ] && set -- "$@" --sslCAFile "$MDB_TLS_CA"
  fi
fi

# shellcheck disable=SC2086
if [ "$mode" = dump ]; then
  [ -n "$db" ] && set -- "$@" --db "$db"
  mkdir -p "$dir" || exit 1
  "$bin" "$@" $extra --out "$dir"
else
  [ -n "$db" ] && set -- "$@" --nsInclude "$db.*"
  "$bin" "$@" $extra "$dir"
fi
