# The redis module

`modules/redis/` is a [native module](modules.md#native-binary-modules): a small
Rust program that manages and inspects a Redis (or Valkey) server from `ish`. It
adds one command, `redis`, and covers four areas: service control, memory,
clients and the slow query log. It speaks the Redis protocol directly over TCP
with the standard library only, so it needs neither `redis-cli` nor any crate.
There is no TLS support; connect to a local or tunnelled server.

To keep several servers by name and pick one with `redis --conn NAME`, see
[Named connections](connections.md).

## Build and install

```console
$ cd modules/redis && cargo build --release
$ mkdir -p ~/.local/share/ish/modules/redis
$ cp target/release/module ~/.local/share/ish/modules/redis/module.bin
$ module enable redis
$ redis help
```

The module is a separate crate, outside the shell's own build. The per-module
packages of `build.sh modules` only pick up script modules (a `module.ish`), so
this one is installed by copying the binary as shown above.

## Connecting

By default `127.0.0.1:6379`. Options go anywhere on the line; environment
variables set the defaults:

| Option | Variable | Meaning |
|---|---|---|
| `-h`, `--host` | `REDIS_HOST` | server host |
| `-p`, `--port` | `REDIS_PORT` | server port |
| `-u`, `--user` | `REDIS_USER` | ACL user |
| `-a`, `--password` | `REDIS_PASSWORD`, `REDISCLI_AUTH` | password (prefer the variable, which stays off the process list) |
| `-n`, `--db` | `REDIS_DB` | database number |
| `--conn` | | a [named connection](connections.md) |
| `--url` | `REDIS_URL` | `redis://[user:pass@]host[:port][/db]` |
| `--json` | | JSON output for every command |

## Commands

```console
$ redis status                 # version, role, uptime, clients, memory, keys, hits
$ redis ping                   # reply and latency
$ redis service status         # manager in use and whether the server answers
$ redis service restart        # start | stop | restart | status
$ redis memory                 # used, rss, peak, fragmentation, maxmemory, policy
$ redis memory key user:1 s:2  # bytes, type and ttl per key
$ redis memory doctor          # Redis's own advice;  redis memory purge
$ redis clients                # id, address, name, age, idle, db, last command
$ redis clients count          # connected, blocked, idle over 60s, maxclients
$ redis clients kill 42        # by id, or by ADDR:PORT
$ redis clients kill-idle 600  # everyone idle for 10 minutes or more (not itself)
$ redis slow 20                # the 20 latest slow queries, with time and duration
$ redis slow threshold 5000    # show / set slowlog-log-slower-than (microseconds)
$ redis slow len ; redis slow reset
$ redis --json clients | jq .
```

## Service control

A systemd or Homebrew service is only started, stopped or restarted when the
command targets the local server on the port in that service's `redis.conf`
(or `REDIS_CONFIG`); for any other target, set `REDIS_SERVICE_CMD`.

`redis service` picks the first manager that applies: a command given in
`REDIS_SERVICE_CMD` (it runs as `CMD ACTION`), a systemd unit (`redis-server`,
`redis` or `valkey`), Homebrew (`brew services`), or else the programs
themselves (`redis-server --daemonize yes`, and a protocol `SHUTDOWN` to stop;
`REDIS_CONFIG` names the config file for that start). After `start`, `stop` or
`restart` it waits up to ten seconds for the server to answer (or stop
answering) and fails if it does not. systemd usually needs root; run the command
with `sudo` if it says so.

## Notes

- `slow` shows what Redis recorded: the log only fills once a command exceeds
  the threshold (default 10000 µs), so lower it with `slow threshold` first.
- Native modules do not register hooks or info providers, so this module adds
  none and changes no existing hook.
- Tests (`tests/redis_module_tests.rs`) run the module against an in-process fake
  server, so they need no Redis installed.
