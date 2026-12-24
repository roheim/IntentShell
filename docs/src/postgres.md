# The postgres module

`modules/postgres/` is a [native module](modules.md#native-binary-modules) that
manages and inspects PostgreSQL from `ish`: start, stop, restart and reload the
server, change `postgresql.conf` safely, check health and performance, find
long-running and blocked sessions, look at replication, sizes, indexes and
roles, read the logs and take backups. It adds one command, `pgdb`, so it never
shadows `psql`, `postgres` or `pg_*`.

It is a compiled program (`ish-module-postgres`, Rust, standard library only),
not a script, so it is packaged separately as `ish-module-postgres`: install
it, or the MySQL module, or both. It runs on Linux (systemd, or `pg_ctl`) and
on macOS with Homebrew (`brew services`). Windows is not supported.

Every command that asks the database runs `psql`, so the PostgreSQL client must
be installed. Service control, `check`, `config` and `logs` work without a
connection.

To keep several servers by name and pick one with `pgdb --conn NAME`, see
[Named connections](connections.md).

## Install

```console
$ cargo build --release --bin ish-module-postgres
$ mkdir -p ~/.local/share/ish/modules/postgres
$ cp target/release/ish-module-postgres ~/.local/share/ish/modules/postgres/module.bin
$ module enable postgres     # load it at every startup
$ pgdb help
```

or `module load ./target/release/ish-module-postgres` to try it without
installing. The package `ish-module-postgres` (`./build.sh modules`) installs the
module system-wide, see [Modules, hooks and system info](modules.md).

Starting and stopping the server and editing `postgresql.conf` need privileges.
When you are not root the module runs those steps through `sudo -n`; set
`PGDB_SUDO=0` to never do that. Everything that only reads runs as you.

Starting, stopping and restarting act on the server that the service of this
machine manages. They are refused when the host is remote or the port differs
from the one in its configuration file.

## Connecting, and credentials

`pgdb` honours the usual PostgreSQL client environment (`PGHOST`, `PGPORT`,
`PGUSER`, `PGDATABASE`, `PGSERVICE`, `~/.pgpass`) and adds these:

| Variable | Meaning |
|---|---|
| `PGDB_HOST`, `PGDB_PORT`, `PGDB_USER`, `PGDB_DB` | Where and as whom to connect (database default `postgres`). |
| `PGDB_PASSWORD`, `PGDB_PASSWORD_FILE` | The password, or a file that holds only the password. |
| `PGDB_SSLMODE`, `PGDB_SSLROOTCERT` | TLS settings. |
| `PGDB_TIMEOUT` | Connect timeout in seconds (default `4`). |
| `PGDB_AS` | Run the PostgreSQL programs as this OS user through `sudo -n -u USER`, for peer authentication, for example `PGDB_AS=postgres`. A password is not passed along in that case. |

Passwords reach `psql` through its environment, never on a command line, so they
are not visible in `ps`; they are never printed. `pgdb users` never reads
password hashes, and `pgdb config show` redacts any setting whose name contains
`password`, `secret` or `token`.

## Safe by construction

- **Reads are read-only.** Every query runs with
  `default_transaction_read_only=on` and a statement timeout. Only `kill`,
  `config set`/`unset`/`restore`, the service commands, `backup` and `restore`
  change anything.
- `--dry-run` on any of those prints what would happen and changes nothing.
- `kill` and `restore` ask first (`--yes` skips the question; without a terminal
  they refuse). `restore --clean` asks again and wants the word `DROP`. There is
  no command that drops a database or table.
- **Configuration changes are checked and rolled back.** `pgdb config set` takes
  a checkpoint of the file, edits it in place, checks it (the module's own
  syntax checks plus `postgres -C`, which parses the file) and puts the old file
  back if that fails. It tells you whether the setting needs `pgdb reload` or
  `pgdb restart`, and warns when `postgresql.auto.conf` (`ALTER SYSTEM`)
  overrides it.
- `pgdb start`, `restart` and `reload` check the configuration first and refuse
  to touch a server with a broken one.
- `pgdb stop` and `restart` ask first when clients or standby servers are
  connected.
- Session listings show a shortened query text; `--no-text` hides it, because
  statements can contain your data.

## Commands

| Command | What it does |
|---|---|
| `pgdb status [--json]` | Running or not, version, role (primary or standby), uptime, connections, data directory. Exit status 1 when the server cannot be reached. |
| `pgdb start`, `stop`, `restart`, `reload` `[--dry-run] [--yes]` | Service control (systemd, `brew services`, or `pg_ctl`). `start` and `restart` wait until the server answers. |
| `pgdb check [--json]` | Tools found, service control, configuration syntax (`postgres -C`), connection. |
| `pgdb health [--strict] [--json]` | Service, configuration, connections against `max_connections`, sessions idle in a transaction, long queries, blocked sessions, cache hit ratio, deadlocks, transaction-ID wraparound, replication lag, inactive replication slots, dead rows, free disk space. Exit status 2 on a failure, 1 on warnings with `--strict`. Still reports the local findings when the server cannot be reached. |
| `pgdb perf [--sample N] [--top N] [--json]` | Transactions, rows and rollbacks per second over a sample, cache hit ratio, temporary files, session states, the top statements from `pg_stat_statements` when it is installed, and tables read mostly by sequential scan. |
| `pgdb queries [--min-secs N] [-n N] [--all] [--no-text] [--json]` | Running sessions, longest first, with wait events. `--all` includes idle ones. |
| `pgdb locks [--json]` | Sessions waiting for a lock and the sessions blocking them. |
| `pgdb kill PID [--terminate] [--yes]` | Cancel a query (`pg_cancel_backend`) or end a session (`--terminate`). |
| `pgdb replication [--json]` | Standbys with state and lag and replication slots on a primary; the WAL receiver on a standby. |
| `pgdb sizes [--tables] [--db DB] [-n N] [--json]` | Database sizes, or the largest tables with table and index sizes. |
| `pgdb indexes [--db DB] [-n N] [--json]` | Indexes never used since the statistics were reset, and duplicate indexes. Judge unused ones over a representative period. |
| `pgdb users [--json]` | Roles with their attributes and memberships; warns about several login superusers. |
| `pgdb config show\|get KEY\|set KEY VALUE\|unset KEY\|backups\|restore ID` | Read and change `postgresql.conf`. Numbers with units stay bare, other values are quoted. Values are plain words only and secret-looking keys are refused. The newest 20 checkpoints are kept next to the file. |
| `pgdb logs [-n N] [--errors] [--grep TEXT] [--summary]` | Tail the server log (found through `pg_current_logfile()`, the usual directories, or the journal); `--summary` counts severities, the most frequent errors, slow statements and failed logins. |
| `pgdb backup DB\|--all [--dir DIR] [--format custom\|plain] [--schema-only]`, `pgdb backups` | `pg_dump` (custom format by default) or `pg_dumpall` into a new timestamped file; it never overwrites. |
| `pgdb restore FILE [--db NAME] [--create] [--clean] [--yes]` | `pg_restore` (or `psql -f` for a `.sql` file), after asking. |
| `pgdb version` | The module's and the server's version. |

Reports that take `--json` print one JSON document with numbers as numbers.

```console
$ pgdb health
  [ ok ] systemd unit postgresql is active
  [ ok ] configuration check passes
  [ ok ] PostgreSQL 16.2 answers (primary, up 12-03:11:09)
  [warn] connections 85 of 97 usable (88%)
  [ ok ] no sessions idle in a transaction
  [ ok ] buffer cache hit ratio 99.7%
  [ ok ] data disk 41% free (82.0 GB of 200.0 GB)

PostgreSQL is healthy, with warnings (6 ok, 1 warnings, 0 failures)

$ pgdb queries --min-secs 30
PID   USER   DATABASE  STATE   WAIT           SECS  QUERY
4121  app    shop      active  Lock:relation  75    UPDATE orders SET status = 'paid' WHERE ...
```

## Permissions

For `status`, `health`, `perf`, `queries`, `locks` and `replication` the account
needs `pg_monitor` (or superuser); without it some columns come back empty and a
section that fails is reported as "could not check" while the rest still works.
`kill` needs `pg_signal_backend` for other users' sessions, backups need read
access to what they dump.

## Settings

| Variable | Meaning | Default |
|---|---|---|
| `PGDB_PSQL`, `PGDB_POSTGRES`, `PGDB_PGCTL`, `PGDB_PGDUMP`, `PGDB_PGDUMPALL`, `PGDB_PGRESTORE` | The programs | on `PATH`, else `/usr/lib/postgresql/*/bin`, `/usr/pgsql-*/bin`, Homebrew and Postgres.app |
| `PGDB_CONF` | `postgresql.conf` | `/etc/postgresql/*/*/`, `/var/lib/pgsql/`, Homebrew's `var/postgresql@*`, else `SHOW config_file` |
| `PGDB_SERVICE` | `systemd`, `brew` or `direct` | detected |
| `PGDB_UNIT` | systemd unit | `postgresql`, else the newest `postgresql-NN` |
| `PGDB_BREW` | Homebrew formula | the `postgresql@NN` installed |
| `PGDB_DATA` | data directory for `pg_ctl` (direct mode) | `data_directory` from the configuration |
| `PGDB_LOG` | log file | `pg_current_logfile()`, else the newest log in the usual directories |
| `PGDB_BACKUP_DIR` | where backups go | `/var/backups/postgresql` as root, else `~/postgres-backups` |
| `PGDB_SUDO` | `0` never, `1` always | `sudo -n` when not root (not for brew) |
| `PGDB_READY_TRIES` | seconds `start` and `stop` wait for the server | 20 |

## Limits

- Native modules do not register hooks or `info` providers (yet), so unlike the
  `mongodb` module this one fires no `pgdb:` events and has no `info postgres`;
  `pgdb status --json` serves scripts.
- `pgdb config set` edits `postgresql.conf` only; it does not follow
  `include` files and does not use `ALTER SYSTEM`.
- `pgdb perf` and `health` read the statistics of the database `pgdb` connects
  to for per-table figures (dead rows, sequential scans); use `--db` where a
  command offers it, or `PGDB_DB`.
- Tested with stub `psql`, `pg_dump`, `pg_ctl` and `postgres` programs in
  `tests/postgres_module_tests.rs`, and by hand against PostgreSQL 16 on Ubuntu
  (`pg_ctl` mode, peer authentication through `PGDB_AS`). Not exercised on a
  real macOS or systemd machine.
