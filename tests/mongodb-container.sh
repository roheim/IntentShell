#!/bin/sh
# Run the real-server test of the mongodb module against MongoDB in a container.
#
#   tests/mongodb-container.sh [IMAGE]        default image: mongo:7
#   REPLSET=1 tests/mongodb-container.sh      start it as a one-member replica set
#
# Needs docker (or podman: DOCKER=podman) and, on the host, mongosh. The server
# listens on a free port of 127.0.0.1 only, and is removed afterwards. The test
# is `real_server_smoke` in tests/mongodb_module_tests.rs; it reads MDB_TEST_PORT.
set -eu

IMAGE=${1:-mongo:7}
DOCKER=${DOCKER:-docker}
NAME=ish-mdb-test-$$
ROOT=$(cd "$(dirname "$0")/.." && pwd)

command -v "$DOCKER" >/dev/null 2>&1 || { echo "$DOCKER not found" >&2; exit 2; }
command -v mongosh >/dev/null 2>&1 || { echo "mongosh not found on the host (the module needs it)" >&2; exit 2; }

args=""
[ "${REPLSET:-0}" = 1 ] && args="--replSet rs0"

cleanup() { "$DOCKER" rm -f "$NAME" >/dev/null 2>&1 || true; }
trap cleanup EXIT INT TERM

# shellcheck disable=SC2086
"$DOCKER" run -d --name "$NAME" -p 127.0.0.1::27017 "$IMAGE" $args >/dev/null
port=$("$DOCKER" port "$NAME" 27017/tcp | head -n 1 | sed 's/.*://')
echo "MongoDB ($IMAGE) on 127.0.0.1:$port"

i=0
until mongosh --quiet --port "$port" --eval 'db.runCommand({ping:1}).ok' 2>/dev/null | grep -q 1; do
  i=$((i + 1))
  [ "$i" -gt 60 ] && { echo "the server did not come up" >&2; "$DOCKER" logs "$NAME" | tail -20 >&2; exit 1; }
  sleep 1
done

if [ "${REPLSET:-0}" = 1 ]; then
  mongosh --quiet --port "$port" --eval 'rs.initiate({_id:"rs0",members:[{_id:0,host:"127.0.0.1:27017"}]})' >/dev/null
  sleep 5
fi

cd "$ROOT"
MDB_TEST_PORT=$port cargo test --test mongodb_module_tests real_server_smoke -- --nocapture
