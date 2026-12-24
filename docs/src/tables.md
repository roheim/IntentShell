# Structured tables and JSON

Several builtins print a table instead of free-form text. Each also accepts
`--json`, which prints a JSON array of objects instead.

```console
$ files
╭───────┬──────┬──────┬───────┬──────────╮
│ Name  │ Type │ Mode │ Size  │ Modified │
├───────┼──────┼──────┼───────┼──────────┤
│ a.txt │ file │ 644  │ 4 B   │ 0s ago   │
│ b.txt │ file │ 644  │ 8 B   │ 0s ago   │
╰───────┴──────┴──────┴───────┴──────────╯
$ files --json
[
  { "mode": "644", "modified": "0s ago", "name": "a.txt", "size": "4 B", "type": "file" },
  ...
]
```

(Actual output is pretty-printed with one key per line, keys sorted
alphabetically.)

## The JSON shape

- The output is an array with one object per row. An empty table is `[]`.
- Keys are the column headings in lower case, with spaces replaced by
  underscores: `Use%` becomes `use%`, `Name` becomes `name`.
- **Every value is a string**, exactly as shown in the table (`"size": "4 B"`,
  `"modified": "3m ago"`). Convert numbers yourself.
- Colors never appear in JSON.

A table with no rows prints `(empty)` in text mode.

Tables are colored only when output goes to a terminal, so you can pipe the
text form into other tools too.

## The tables

| Command | Columns | Notes |
|---|---|---|
| `files [-a] [--json] [DIR]` | Name, Type, Mode, Size, Modified | `Type` is `dir`, `file` or `link`; `Mode` is octal. Directories first, then names, ignoring case. Dot files only with `-a` (or `--all`). `ll` is an alias. |
| `procs [--json] [FILTER]` | PID, CPU, MEM, Command | The 25 busiest processes by CPU, from `ps -axo pid,pcpu,pmem,comm`. `FILTER` matches the command or the PID, ignoring case. |
| `disk [--json]` | Filesystem, Size, Used, Avail, Use%, Mounted | From `df -h`. |
| `env [--json] [FILTER]` | Variable, Value | Sorted by name. `FILTER` matches names or values, ignoring case. Values of variables whose names contain `KEY`, `TOKEN`, `SECRET` or `PASS` (in capitals) are shown as bullets. |
| `tx [--json]` | ID, Kind, State, When, Items, Command | The 30 newest [transactions](snapshots.md), newest first. |
| `snap list [--json]` | ID, Label, Items, Created, Directory | Manual snapshots, newest first. |
| `conn run [--json] @GROUP -- COMMAND` | Server, Result, Status, Time, Output | One row per SSH server. See [One command on many servers](connections.md#one-command-on-many-servers). |
| `history [--json] [QUERY]` | #, When, Exit, Command (a query drops `#`) | See [The interactive shell](repl.md#history). |

`info`, `hook list`, `module list`, `conn list`, `theme` and `rc` print tables as
well.

## Filtering and sorting

`where` keeps the rows that pass a test, and `sort-by` sorts them:

```console
$ files | where size > 1mb | sort-by modified
$ files | where name contains .log and modified > 7d
$ procs | where cpu >= 20 or mem >= 10
$ history | where exit != 0 | sort-by command
$ files ~/Downloads | where size > 100mb | sort-by size -r --json
```

- A test is `COLUMN OPERATOR VALUE`. The operators are `=` (or `==`), `!=`, `>`,
  `>=`, `<`, `<=` and `contains`. `and` binds more tightly than `or`.
- Column names are the headings or the JSON keys, in any case.
- Sizes take the units `kb`, `mb`, `gb` and `tb` (1 KB is 1024 bytes) and times
  `s`, `m`, `h`, `d` and `w`. A larger time is longer ago, so
  `modified < 1h` means within the last hour. Percent signs are optional.
- `files`, `tx`, `snap list`, `history` and `conn run` compare the exact size, age or time, not
  the rounded one in the table.
- Text is compared as written; `contains` ignores case.
- `sort-by` goes from low to high, or from high to low with `-r`. Rows without a
  number in the column, such as the size of a directory, go last.
- The result is a table again, for another `where`, for `sort-by`, or for any
  program as text. Add `--json` to the last one for JSON.
- `procs`, `tx` and `history` print only some rows, but give a `where` or
  `sort-by` right behind them all of them.

Both also read a JSON array of objects, from a file or from another program:

```console
$ docker ps --format json | jq -s . | where State = running
$ where status >= 500 < requests.json
```

They exit with status 2 if there is no such column or no table to read, and
with 0 even if no row is left. A `>` that follows a complete test is a
redirection: `files | where size > 1mb > big.txt`. If `where` is not followed by
a comparison, it is an ordinary command name, as `where git` is on Windows.

## Working with JSON

For anything beyond filtering and sorting, the output pipes straight into tools
such as `jq`:

```console
$ files --json | jq -r '.[] | select(.type == "dir") | .name'
$ procs --json | jq -r '.[0] | "\(.command) uses \(.cpu)"'
$ disk --json | jq -r '.[] | select(.["use%"] == "100%") | .mounted'
```

Inside a script, text tools work on the plain table, and `env` is a handy way to
check a variable without leaking secrets:

```ish
env AWS            # secrets masked
env --json HOME
```

Since `env` here is the table builtin, call `/usr/bin/env` when you need the
regular program (for example `/usr/bin/env FOO=1 command`).
