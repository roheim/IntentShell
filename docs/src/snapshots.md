# Snapshots and undo

Before a command changes files, `ish` copies their current state into a
content-addressed store. `undo` puts it back. This is on by default.

```console
$ echo precious > notes.txt
  ↺ saved tx-0001 (1 path(s)) — run `undo` to revert
$ echo oops > notes.txt
  ↺ saved tx-0002 (1 path(s)) — run `undo` to revert
$ undo
↺ Undid tx-0002 (echo oops > notes.txt) — 1 restored, 0 removed
$ cat notes.txt
precious
```

The `↺` badge in the prompt tells you snapshots are on. The dim "saved" line is
printed in the interactive shell only.

## What is covered

Automatic snapshots are taken before each command, including every program in a
pipeline and background commands, in these cases:

| Case | Paths recorded |
|---|---|
| `rm`, `truncate`, `touch`, `mkdir` | every non-option argument (except `/`, `/*`, `.` and `..`) |
| `mv` | the sources and the destination (or the destination directory plus the file name) |
| `cp` | the destination |
| `chmod` | the files after the mode argument |
| `tee` | every file it writes |
| `ln` | the names it creates or replaces |
| `sed -i` | the files it edits, and the backups it makes |
| `>`, `>>`, `2>`, `2>>`, `&>`, `&>>` | the redirection target (nothing under `/dev`) |

Writing through a symbolic link also saves the file the link points at.

The program may be named with a path (`/bin/rm`). A path that does not exist
yet is recorded as *missing*, so rolling back removes what the command
created. Directories are recorded recursively: `rm -r project` saves every file
under `project`.

**Not covered:**

- commands that change files by other means: `tar`, `rsync`, `git`, package
  managers, editors, your own scripts
- ownership, extended attributes and hard links. Contents, permission bits and
  symbolic link targets are saved.

Use `snap save` for a safety net around anything else.

## Undo

`undo` rolls back the most recent automatic transaction that has not already
been undone. `undo ID` rolls back a specific one, including a manual snapshot.

Rolling back:

- writes the saved contents and permissions back,
- recreates deleted files, directories and symbolic links, and
- removes what the command created.

Files that were put into a new directory after the command are kept, and so is
the directory: if `mkdir build` is followed by a long compile, `undo` of the
`mkdir` leaves `build/` and says how many items stay. Only for a command that
ran in the background (`cp -r a b &`) the whole new directory is removed.
Changes to paths the transaction did not
record are left alone. Afterwards the transaction is marked `[undone]`.

## Transactions

```console
$ tx
╭─────────┬──────┬────────┬────────┬───────┬──────────────────╮
│ ID      │ Kind │ State  │ When   │ Items │ Command          │
├─────────┼──────┼────────┼────────┼───────┼──────────────────┤
│ tx-0003 │ Auto │ active │ 0s ago │ 1     │ rm a.txt         │
│ tx-0002 │ Auto │ active │ 0s ago │ 1     │ echo two > b.txt │
│ tx-0001 │ Auto │ active │ 0s ago │ 1     │ echo one > a.txt │
╰─────────┴──────┴────────┴────────┴───────┴──────────────────╯
$ tx show tx-0003
tx-0003  Auto  [active]  0s ago
  command: rm a.txt
  cwd:     /tmp/demo
╭──────┬──────┬──────────────────────╮
│ Kind │ Size │ Path                 │
├──────┼──────┼──────────────────────┤
│ File │ 4 B  │ /tmp/demo/a.txt      │
╰──────┴──────┴──────────────────────╯
```

`tx` shows the 30 newest (`--json` works). The numbers in identifiers are
shared between automatic transactions and snapshots, so the identifier after
`tx-0003` is `snap-0004`, not `snap-0001`.

## Manual snapshots

```console
$ snap save before refactor
✓ Saved snapshot snap-0004 (4 entries) — "before refactor"
$ snap list
╭───────────┬─────────────────┬───────┬─────────┬───────────╮
│ ID        │ Label           │ Items │ Created │ Directory │
├───────────┼─────────────────┼───────┼─────────┼───────────┤
│ snap-0004 │ before refactor │ 4     │ 0s ago  │ /tmp/demo │
╰───────────┴─────────────────┴───────┴─────────┴───────────╯
$ snap restore snap-0004
✓ Restored snap-0004 ("before refactor"): 4 restored, 0 removed
```

| Command | Effect |
|---|---|
| `snap save [label]` | Record the current directory tree. The directories `.git`, `target`, `node_modules` and `.intentshell` are skipped. |
| `snap list [--json]` | List manual snapshots (the default for `snap` alone). |
| `snap restore ID` | Write every recorded file back and recreate recorded directories. Files created after the snapshot are **not** deleted. |
| `snap prune [--days N] [--all] [--dry-run]` | Delete automatic transactions older than `N` days (default 30), with `--all` manual snapshots too, then the stored contents nothing uses any more. |
| `snap drop ID` | Forget a snapshot (removes its record, not the stored contents). |
| `snap on` / `snap off` | Switch automatic snapshots for this session. |
| `snap status` | On/off state, number of transactions, number and size of stored blobs. |

Restoring a snapshot does not remove files that you added afterwards. If you
want a perfectly clean state, restore and then delete the extras yourself, or
use `dryrun` to check first.

## Limits and switches

All files in a single transaction together may not exceed
`INTENTSHELL_SNAP_MAX_MB` megabytes (default 50). When the limit is hit at the
interactive prompt, the shell asks before running the command without a way to
undo it. Scripts print a warning and go on:

```text
! auto-snap skipped: snapshot size limit exceeded (50 MB cap; raise with INTENTSHELL_SNAP_MAX_MB)
```

Turn snapshots off for a session with `snap off`, or start the shell with
`INTENTSHELL_AUTO_SNAP=0`. The setting `snap off > /dev/null` in
`config.intentshell` turns them off for every session; see
[Configuration](configuration.md).

## The store

```text
~/.intentshell/store/
├── blobs/ab/abcdef0123…      file contents, named by SHA-256
└── tx/tx-0001.json           one record per transaction or snapshot
```

A record holds the identifier, time, kind (`Auto`, `Snapshot` or `Undo`), label,
directory, command, an `undone` flag, and an entry for every path (kind,
permission bits, size, digest, link target). File contents are stored once per
distinct digest, no matter how many transactions mention them.

The store is **not cleaned up automatically**, and `snap drop` removes only the
record. To reclaim the space, run `snap prune`; `snap prune --days 0 --all`
discards all undo history. Contents written in the last minute are kept. Because the store lives on the same disk as the files it
protects, treat it as a safety net for slips, not as a backup.
