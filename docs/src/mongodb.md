# The mongodb module

`modules/mongodb/` builds `ish-module-mongodb`, a native [module](modules.md) (a Rust binary that carries its files inside) that manages and inspects MongoDB
from `ish`: start, stop and restart the server, change its configuration safely,
check its health and performance, find slow and long-running operations, look at
replication, sizes, indexes and users, read the logs and take backups. It adds
one command, `mdb`, and an `info mongodb` provider. The command is called `mdb`
so that it never shadows `mongod`, `mongosh` or `mongo`.

It targets Linux (systemd, or a plain `mongod` binary) and Homebrew MongoDB on
macOS (`brew services`, formula `mongodb-community`). Windows is not supported.

The module is three files that are compiled into one binary (the helpers are unpacked on first use):

- `module.ish` is the command (service control, configuration, logs, backups);
- `mdb.js` is everything that asks the database. It runs inside `mongosh`;
- `dump.sh` runs `mongodump` and `mongorestore`.

You need `mongosh` for every command that talks to the database (`status`,
`health`, `perf`, ...). Service control, `check`, `config`, `logs` and the
local half of `health` work without it. `backup` and `restore` need the MongoDB
Database Tools (`mongodump`, `mongorestore`).

To keep several servers by name and pick one with `mdb --conn NAME`, see
[Named connections](connections.md).

## Install

```console
$ cargo build --release
$ mkdir -p ~/.local/share/ish/modules/mongodb
$ cp target/release/ish-module-mongodb ~/.local/share/ish/modules/mongodb/module.bin
$ module enable mongodb      # load it at every startup
$ mdb help
```

or try it without installing: `module load target/release/ish-module-mongodb`. The
package `ish-module-mongodb` (built by `./build.sh modules`) installs the same
directory system-wide, see [Modules, hooks and system info](modules.md).

Starting and stopping the server and editing `/etc/mongod.conf` need root. When
you are not root the module runs those steps through `sudo`; set `MDB_SUDO=0`
to never do that. Everything that only reads the database runs as you.

## Connecting, and credentials

By default `mdb` connects to `127.0.0.1:27017` without TLS. Change that with
environment variables read when a command runs:

| Variable | Meaning |
|---|---|
| `MDB_URI` | A full connection string; replaces the next four. |
| `MDB_HOST`, `MDB_PORT` | Where `mongod` listens. |
| `MDB_USER`, `MDB_AUTHDB` | Login name and its authentication database (default `admin`). |
| `MDB_PASSWORD`, `MDB_PASSWORD_FILE` | The password, or a file that holds only the password. |
| `MDB_TLS=1`, `MDB_TLS_CA` | Use TLS, with this CA file. |
| `MDB_TIMEOUT_MS` | How long to wait for the server (default `4000`). |

Passwords are never put on a command line, so they are not visible in `ps`:
they reach `mongosh` through its environment and `mongodump` through a private
temporary file that is deleted when it exits. They are never printed, and a
connection string is shown with its credentials replaced by `***`. `mdb users`
shows names and roles, never password hashes, and `mdb opts` and `mdb config`
redact any setting whose name contains `password`, `secret` or `token`.

## Safe by construction

- **Reads are read-only.** Only `killop`, `profile`, `backup`, `restore`,
  `config set`/`restore` and the service commands change anything, and none of
  them drops data without being told to.
- `--dry-run` on any of those prints what would happen and changes nothing.
- `killop` and `restore` ask first (`--yes` skips the question).
  `restore --drop` and `profile DB all` ask again, and `--drop` needs you to
  type `DROP`. There is no command that drops a database or a collection.
- **Configuration changes are checked and rolled back.** `mdb config set` takes
  a checkpoint of the file, edits it in place, validates it (the module's own
  checks plus `mongod --config FILE --outputConfig`, which parses the file and
  exits, on servers that have it) and puts the old file back if that fails.
  MongoDB reads its configuration at startup, so the module tells you to
  `mdb restart` rather than restarting for you.
- `mdb start` and `mdb restart` check the configuration first and refuse to
  touch a server with a broken one.
- Stopping or restarting the **primary of a replica set** (which causes an
  election and a short write outage) asks first.
- `mdb start`, `stop` and `restart` act on this machine's server. They are
  refused when `MDB_HOST` or `MDB_URI` names another host, or a port that differs
  from `net.port` in the configuration file.
- Operation listings never show query documents, only the type, namespace and
  plan, because those documents contain your data.

## Commands

| Command | What it does |
|---|---|
| `mdb status [--json]` | Running or not, pid, uptime, memory, configuration check, data path, listen address; with `mongosh`, also version, role, connections and cache. Exit status 1 when not running. |
| `mdb start`, `stop`, `restart` `[--dry-run] [--yes]` | Service control (systemd, `brew services`, or the binary itself: `--fork`, or `nohup` on macOS). |
| `mdb check [--json]` (`test`) | Validate the configuration file: YAML shape, tabs, port, `dbPath` and log directory exist, authentication, bind address, and `mongod --outputConfig`. |
| `mdb health [--strict] [--json]` | Process, open-file limit, transparent huge pages, configuration, recent log errors; then through the database: connections, uptime, WiredTiger cache, lock queue, authentication and bind address, data disk, replica set, long-running operations. Exit status 2 on a failure, 1 on warnings with `--strict`. Still reports the local findings when the database cannot be reached. |
| `mdb perf [--sample N] [--json]` | Operations per second (two samples, default 1 s), network, connections, memory, cache and hit ratio, lock queue, cursors, average latency, page faults, asserts. |
| `mdb ops [--min-secs N] [-n N] [--all] [--json]` | Running operations, longest first, with namespace, client, user and `waiting-lock` / `COLLSCAN` flags. |
| `mdb slow [DB] [--ms N] [-n N] [--json]` | Slowest operations from the profiler of one or every database; falls back to the server's recent log lines when profiling is off. |
| `mdb profile DB [off\|slow [MS]\|all]` | Show or set the profiling level. |
| `mdb killop OPID [--yes]` | Abort one operation. |
| `mdb memory`, `connections`, `locks` | Memory and cache detail; connections by client address and application; lock statistics and operations waiting for locks. |
| `mdb repl [--json]` | Replica set members with state, health, lag and sync source, and the oplog window. |
| `mdb dbs`, `mdb colls DB [-n N] [--all]` | Database and collection sizes, largest first. |
| `mdb indexes DB [COLL]` | Index usage counters and sizes; flags unused indexes and indexes that are a prefix of another. Counters restart with the server, so judge over a representative period. |
| `mdb users`, `mdb roles [--builtin]` | Users with their roles, and custom roles. |
| `mdb opts [--json]` | The effective server options, secrets redacted. |
| `mdb config show\|get KEY\|set KEY VALUE\|backups\|restore ID\|latest` | Read and change `mongod.conf` by dotted key (`net.port`, `storage.wiredTiger.engineConfig.cacheSizeGB`). Missing sections are created. Values are plain words only, and keys that look like secrets are refused. |
| `mdb logs [-n N] [-f] [--errors] [--slow] [--summary]` | Tail the log (the journal when there is no log file); filter errors or slow queries; `--summary` counts severities, the most frequent errors, slow queries and failed logins. Understands the JSON log of 4.4+ and the older text log. |
| `mdb backup [--db NAME] [--dir DIR] [--gzip] [--oplog]`, `mdb backups` | `mongodump` into a new timestamped directory (never overwrites). |
| `mdb restore DIR [--db NAME] [--drop] [--gzip]` | `mongorestore`, after asking. |
| `info mongodb [--json]` | `running`, `pid`, `rss_mb`, `binary_version`, `config_ok`, and with `mongosh`: `version`, `role`, `replica_set`, `uptime_s`, connections, cache. |

Every report that takes `--json` prints one JSON document with numbers as
numbers, for scripts.

```console
$ mdb health
  [ ok ] mongod process: pid 812, up 12-03:11:09, 4132 MB resident
  [ ok ] configuration check passes
  [ ok ] no errors in the last 500 log lines
  [ ok ] MongoDB 7.0.5 answers (primary)
  [ ok ] connections 128 of 51200 used (0.3%)
  [warn] WiredTiger cache is 96% full (7.2 GB of 7.5 GB)
  [ ok ] replica set rs0: 3 members, primary db1:27017

MongoDB is healthy, with warnings (11 ok, 1 warnings, 0 failures)

$ mdb perf
operations/s (sampled over 1s)
  insert 120   query 3400   update 85   delete 2   getmore 40   command 910
...
$ mdb slow shop --ms 200
MS   DATABASE  NAMESPACE   OP     PLAN      EXAMINED  RETURNED  WHEN
850  shop      shop.orders query  COLLSCAN    100000         3  2026-12-22T10:00:00Z
```

## Permissions

With authentication on, give the account `mdb` uses the built-in
`clusterMonitor` role for `status`, `health`, `perf`, `repl`, `locks` and
`memory`; add `inprog` (in `clusterMonitor`) for `ops` and `connections`,
`killop` (`hostManager`) to abort operations, `dbAdmin` on a database for its
profiler, `userAdmin` or `viewUser` for `users` and `roles`, and `backup` for
`mdb backup`. A section the account may not read is reported as not
authorized and the rest still works.

## Hook events

The module fires these [hook](modules.md#hooks) events after a real change (not
in a dry run), so you can react to them (notify, refresh a status bar, ...):

| Event | Arguments |
|---|---|
| `mdb:started`, `mdb:stopped`, `mdb:restarted` | `$1` the pid |
| `mdb:config` | `$1` key, `$2` value (or `restore`, and the checkpoint id) |
| `mdb:killop` | `$1` operation id |
| `mdb:profile` | `$1` database, `$2` level |
| `mdb:backup`, `mdb:restore` | `$1` the directory |

```ish
fn tell_me(what)
  echo "mongodb: $HOOK_EVENT"
end
hook add mdb:restarted tell_me
```

## Settings

Environment variables read when the module loads:

| Variable | Meaning | Default |
|---|---|---|
| `MDB_BIN` | `mongod` binary | `mongod` on `PATH`, else the usual directories |
| `MDB_SHELL` | `mongosh` | `mongosh` on `PATH` |
| `MDB_DUMP`, `MDB_RESTORE` | `mongodump`, `mongorestore` | on `PATH` |
| `MDB_CONF` | configuration file | `/etc/mongod.conf`, or Homebrew's `etc/mongod.conf` |
| `MDB_CONF_BACKUP` | where `config set` keeps checkpoints (newest 20) | `MDB_CONF.ish-backups` |
| `MDB_SERVICE` | `systemd`, `brew` or `direct` | detected |
| `MDB_UNIT` | systemd unit | `mongod`, or `mongodb` where only that exists |
| `MDB_BREW` | Homebrew formula for `brew services` | `mongodb-community` (or the `@version` one installed) |
| `MDB_PID` | pid file | systemd's main pid, else `processManagement.pidFilePath`, else a process search |
| `MDB_LOG` | log file | `systemLog.path`, else `/var/log/mongodb/mongod.log` (Homebrew's `var/log/mongodb/mongo.log`) |
| `MDB_BACKUP_DIR` | where backups go | `/var/backups/mongodb` as root, else `~/mongodb-backups` |
| `MDB_SUDO` | `0` never, `1` always | `sudo` when not root (not for brew) |
| `MDB_WAIT`, `MDB_READY_TRIES` | how long `start` waits for the process and for an answer | 20 s, 20 tries |

## Limits

- `mdb config set` replaces a value in place or inserts it; it cannot edit a
  value written as an inline `{...}` or list, and it drops a trailing `# comment`
  on the line it changes. Edit the file yourself for anything fancier, then run
  `mdb check`.
- Sharded clusters: commands work against the `mongos` or shard you connect to
  (`mdb health` reads that one node); there is no cluster-wide view.
- Database commands need `mongosh`; the legacy `mongo` shell is not supported.
- Backups with a password need MongoDB Database Tools 4.2 or newer (older ones
  have no way to take a password without exposing it, and the module refuses).
- Tested with a fake `mongosh` (the real `mdb.js` runs on `node`), a stub
  `mongod`, `mongodump` and `mongorestore`, and, when a server is available, a
  real one (`MDB_TEST_PORT=PORT cargo test --test mongodb_module_tests`, or
  `tests/mongodb-container.sh` to start one in Docker). It has been run against
  MongoDB 4.0 with `mongosh` 1.10; newer servers are covered by the fake only
  until the container script is run. Not exercised on a real macOS or systemd
  machine.
