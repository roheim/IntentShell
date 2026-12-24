# The backup module

`modules/backup/` in the source tree is a [native module](modules.md#native-binary-modules):
a small Rust program (no dependencies) that adds the command `backup`. It makes
scheduled backups of files and databases and, above all, **tests that they can be
restored**. A backup nobody has restored is a hope, not a backup.

It runs on Linux and macOS and needs `tar` and `gzip`, plus the dump tool of
each database you back up (`sqlite3`, `pg_dump`, `mysqldump`, `mongodump`).

## Install

```console
$ cargo build --release --manifest-path modules/backup/Cargo.toml
$ mkdir -p ~/.local/share/ish/modules
$ cp modules/backup/target/release/ish-module-backup ~/.local/share/ish/modules/
$ module enable backup
$ backup help
```

It is also packaged as `ish-module-backup` (`./build.sh modules`), see
[Module packages](install.md#module-packages).

## Define a job

A job says what to back up, where the archives go and how many to keep.

```console
$ backup add docs --path ~/Documents --exclude '*.tmp' --keep 14 --schedule daily
$ backup add shop --db postgres:shop --db sqlite:/var/lib/app/app.db \
      --env PGPASSWORD=secret --dest /mnt/backups/shop --schedule "every 6h" --test-after
```

Database specs: `sqlite:/abs/file.db`, `postgres:NAME`, `mysql:NAME`,
`mongo:NAME` (set `MONGO_URI` with `--env` to use a connection string; a dump
that contains no collections fails), and
`cmd:LABEL=COMMAND` for anything else: the standard output of COMMAND is the dump.

Jobs are plain text files in `$INTENTSHELL_HOME/backup/jobs/NAME.job`, created
with mode 600 because `env =` lines may hold passwords (`backup show` masks
them, and they reach the dump tools through the environment, never the command
line). Archives default to `$INTENTSHELL_HOME/backup/archives/NAME/` as
`NAME-YYYYMMDD-HHMMSS.tar.gz` plus a `.manifest` with the SHA-256, so
tampering and bit rot are detected. The files are stored with their absolute
path, and database dumps under `db/`.

## Run, test, restore

```console
$ backup run docs --test       # back up now, then restore-test the result
$ backup test docs             # restore-test the newest archive (or --archive FILE)
$ backup restore docs --to /tmp/back    # extract into an empty directory
$ backup status                # exit status 1 if any job needs attention
```

A restore test:

1. checks the archive against the checksum in its manifest;
2. extracts it into a scratch directory;
3. compares every restored file with the live copy (files changed since the
   backup are counted, not compared);
4. restores each database dump into a scratch database (SQLite always;
   PostgreSQL and MySQL when a server answers, otherwise only the dump's
   structure is checked and the report says so; MongoDB with
   `mongorestore --dryRun`), and drops the scratch database again;
5. runs the job's own `--verify COMMAND` (environment: `BACKUP_RESTORE_DIR`,
   `BACKUP_DUMP_DIR`, `BACKUP_ARCHIVE`, `BACKUP_JOB`), for example a query
   that expects certain rows.

A failed dump or a failed test marks the job failed; old archives are never
pruned by a failed run. Restore never overwrites anything and never touches a
live database: it prints the command that loads each dump.

## Schedules

`--schedule` is `hourly`, `daily`, `weekly` or `every N m|h|d`. `backup due`
runs the jobs that are due, so one hourly cron entry serves every job:

```console
$ backup schedule show       # the line, and whether it is installed
$ backup schedule install    # adds it to your crontab (marked "# ish-backup")
$ backup schedule remove
```

Without cron, call `backup due` from launchd or a systemd timer. `backup
status` calls a job overdue after two missed intervals.

## Notifications

`--on-success CMD` and `--on-failure CMD` run through `sh -c` after each run
with `BACKUP_JOB`, `BACKUP_STATUS`, `BACKUP_ERROR` and `BACKUP_ARCHIVE` set, so
a mail, a chat message or a hook into any other tool is one line. The module
registers no hooks of its own.

## Tests

```console
$ cargo test --manifest-path modules/backup/Cargo.toml
```

The end-to-end tests drive the binary with `cmd:` databases, so they need
nothing but `tar` and `gzip`; the SQLite test runs when `sqlite3` is installed.
The PostgreSQL, MySQL and MongoDB paths have not been run against real servers.
