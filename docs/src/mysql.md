# The mysql module

`modules/mysql/` is a [native module](modules.md#native-binary-modules) that
manages and inspects MySQL and MariaDB from `ish`: start, stop and restart the
server, change `my.cnf` safely, check health and performance, find long-running
and blocked sessions, look at replication, sizes, indexes and accounts, read the
logs and take backups. It adds one command, `mydb`, so it never shadows `mysql`,
`mysqld` or `mysqladmin`.

It is a compiled program (`ish-module-mysql`, Rust, standard library only), not
a script, so it is packaged separately as `ish-module-mysql`: install it, or the
PostgreSQL module, or both. It runs on Linux (systemd, or `mysqld_safe`) and on
macOS with Homebrew (`brew services`). Windows is not supported.

Every command that asks the database runs the `mysql` client (or `mariadb`), so
that must be installed. Service control, `check`, `config` and `logs` work
without a connection.

To keep several servers by name and pick one with `mydb --conn NAME`, see
[Named connections](connections.md).

## Install

```console
$ cargo build --release --bin ish-module-mysql
$ mkdir -p ~/.local/share/ish/modules/mysql
$ cp target/release/ish-module-mysql ~/.local/share/ish/modules/mysql/module.bin
$ module enable mysql      # load it at every startup
$ mydb help
```

or `module load ./target/release/ish-module-mysql` to try it without installing.
The package `ish-module-mysql` (`./build.sh modules`) installs the module
system-wide, see [Modules, hooks and system info](modules.md).

Starting and stopping the server and editing `my.cnf` need privileges. When you
are not root the module runs those steps through `sudo -n`; set `MYDB_SUDO=0` to
never do that. Everything that only reads runs as you.

Starting, stopping and restarting act on the server that the service of this
machine manages. They are refused when the host is remote or the port differs
from the one in its configuration file.

## Connecting, and credentials

By default the `mysql` client reads `~/.my.cnf` and the system configuration, so
an existing login keeps working. `mydb` adds these environment variables:

| Variable | Meaning |
|---|---|
| `MYDB_HOST`, `MYDB_PORT`, `MYDB_USER`, `MYDB_SOCKET` | Where and as whom to connect. |
| `MYDB_PASSWORD`, `MYDB_PASSWORD_FILE` | The password, or a file that holds only the password. |
| `MYDB_SSL_CA` | CA file for TLS. |
| `MYDB_TIMEOUT` | Connect timeout in seconds (default `4`). |
| `MYDB_AS` | Run the MySQL programs as this OS user through `sudo -n -u USER`, for socket authentication, for example `MYDB_AS=root`. A password is not passed along in that case. |

The password is never put on a command line: it goes into a private (mode 600)
temporary option file that is passed with `--defaults-extra-file` and deleted
when the program exits. It is never printed. `mydb users` shows names, hosts,
plugins and flags, never hashes, and `mydb config show` redacts any option whose
name contains `password`, `secret` or `token`.

## Safe by construction

- **Reads are read-only.** Queries run in a `READ ONLY` session. Only `kill`,
  `config set`/`unset`/`restore`, the service commands, `backup` and `restore`
  change anything.
- `--dry-run` on any of those prints what would happen and changes nothing.
- `kill` and `restore` ask first (`--yes` skips the question; without a terminal
  they refuse). A dump that drops and recreates tables (the `mysqldump` default)
  also needs the word `DROP` typed. There is no command that drops a database or
  table.
- **Configuration changes are checked and rolled back.** `mydb config set` takes
  a checkpoint of the file, edits the `[mysqld]` section in place, checks it
  (the module's own checks plus `mysqld --validate-config` on servers that have
  it) and puts the old file back if that fails.
- `mydb start` and `restart` check the configuration first and refuse to touch a
  server with a broken one.
- `mydb stop` and `restart` ask first when clients are connected or the server
  is a replica.
- Session listings show a shortened statement; `--no-text` hides it, because
  statements can contain your data.

## Commands

| Command | What it does |
|---|---|
| `mydb status [--json]` | Running or not, version, role, uptime, connections, queries, data directory, listen address. Exit status 1 when the server cannot be reached. |
| `mydb start`, `stop`, `restart` `[--dry-run] [--yes]` | Service control (systemd, `brew services`, or `mysqld_safe` and `mysqladmin shutdown`). They wait until the server answers or is gone. |
| `mydb check [--json]` | Tools found, service control, configuration syntax, connection. |
| `mydb health [--strict] [--json]` | Service, configuration, connections against `max_connections`, running threads, aborted connections, InnoDB buffer pool hit ratio, temporary tables on disk, open files, row-lock waits, long queries, replication (threads and lag), free disk space. Exit status 2 on a failure, 1 on warnings with `--strict`. |
| `mydb perf [--sample N] [--top N] [--json]` | Queries and row operations per second over a sample, network, slow queries, temporary tables, full joins, buffer pool hit ratio, and the top statements from `performance_schema` when it is on. |
| `mydb queries [--min-secs N] [-n N] [--all] [--no-text] [--json]` | Running statements, longest first. `--all` includes sleeping connections. |
| `mydb locks [--json]` | Transactions waiting for an InnoDB lock and the ones blocking them. |
| `mydb kill ID [--terminate] [--yes]` | `KILL QUERY` or, with `--terminate`, `KILL` of one connection. |
| `mydb replication [--json]` | Replica threads, lag and last error (`SHOW REPLICA STATUS`, or `SLAVE` on older servers), the binary log position and attached replicas. |
| `mydb sizes [--tables] [--db DB] [-n N] [--json]` | Database sizes, or the largest tables with data and index sizes. |
| `mydb indexes [--db DB] [-n N] [--json]` | Redundant indexes (a prefix of, or a duplicate of, another) found from `information_schema`, and unused indexes from the `sys` schema where it exists. |
| `mydb users [--json]` | Accounts with plugin, locked and expired flags and `SUPER`; warns about anonymous accounts and `SUPER` accounts open to every host. |
| `mydb config show\|get KEY\|set KEY VALUE\|unset KEY\|backups\|restore ID` | Read and change the `[mysqld]` section. `-` and `_` in option names are the same. Values are plain words only and secret-looking keys are refused. Most options take effect at the next `mydb restart`. The newest 20 checkpoints are kept next to the file. |
| `mydb logs [-n N] [--errors] [--grep TEXT] [--summary]` | Tail the error log (`log_error`, the usual paths, or the journal); `--summary` counts errors and warnings, the most frequent errors, access-denied lines and crash signs. |
| `mydb backup DB\|--all [--dir DIR]`, `mydb backups` | `mysqldump --single-transaction --routines --events --triggers` into a new timestamped `.sql` file; it never overwrites. |
| `mydb restore FILE [--db NAME] [--create] [--yes]` | Feed a dump to the `mysql` client, after asking. |
| `mydb version` | The module's and the server's version. |

Reports that take `--json` print one JSON document with numbers as numbers.

```console
$ mydb health
  [ ok ] systemd unit mysql is active
  [ ok ] configuration check passes
  [ ok ] MySQL 8.0.36 answers (up 12-03:11:09)
  [warn] connections 85 of 100 used (85%), highest ever 97
  [ ok ] InnoDB buffer pool hit ratio 99.91%
  [ ok ] replica is running, 0s behind the source
  [ ok ] data disk 41% free (82.0 GB of 200.0 GB)

MySQL is healthy, with warnings (7 ok, 1 warnings, 0 failures)
```

## Permissions

`PROCESS` shows other users' statements in `queries` and `locks`,
`REPLICATION CLIENT` allows `replication` and the replica checks in `health`,
`SELECT` on `mysql.user` allows `users`, `CONNECTION_ADMIN` (or `SUPER`) allows
`kill` for other users' connections, and a backup user needs `SELECT`,
`LOCK TABLES`, `SHOW VIEW`, `EVENT` and `TRIGGER`. A section that fails is
reported as "could not check" or an error while the rest still works.

## Settings

| Variable | Meaning | Default |
|---|---|---|
| `MYDB_MYSQL`, `MYDB_MYSQLD`, `MYDB_MYSQLD_SAFE`, `MYDB_MYSQLADMIN`, `MYDB_MYSQLDUMP` | The programs (`mariadb`, `mariadbd` and so on are found too) | on `PATH`, else the usual and Homebrew directories |
| `MYDB_CONF` | The option file to edit | the first of the usual files with a `[mysqld]` section |
| `MYDB_SERVICE` | `systemd`, `brew` or `direct` | detected |
| `MYDB_UNIT` | systemd unit | `mariadb`, `mysql`, `mysqld` or `mysql-server`, whichever exists |
| `MYDB_BREW` | Homebrew formula | the `mysql` or `mariadb` one installed |
| `MYDB_LOG` | error log | `log_error`, else the usual paths |
| `MYDB_BACKUP_DIR` | where backups go | `/var/backups/mysql` as root, else `~/mysql-backups` |
| `MYDB_SUDO` | `0` never, `1` always | `sudo -n` when not root (not for brew) |
| `MYDB_READY_TRIES` | seconds `start` and `stop` wait for the server | 30 |

## Limits

- Native modules do not register hooks or `info` providers (yet), so unlike the
  `mongodb` module this one fires no `mydb:` events and has no `info mysql`;
  `mydb status --json` serves scripts.
- `mydb config set` edits one file; it does not follow `!include` directives and
  does not run `SET GLOBAL` or `SET PERSIST`.
- Unused-index and lock detail need `performance_schema` and the `sys` schema;
  where they are missing the module says so.
- Tested with stub `mysql`, `mysqldump`, `mysqld` and `mysqladmin` programs in
  `tests/mysql_module_tests.rs`, and by hand against MariaDB 10.11 on Ubuntu
  (`mysqld_safe` mode, socket authentication through `MYDB_AS`). MySQL 8 is
  covered by the stubs only; it was not run for real. Not exercised on a real
  macOS or systemd machine.
