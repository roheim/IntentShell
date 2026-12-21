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
| `history [--json] [QUERY]` | #, When, Exit, Command (a query drops `#`) | See [The interactive shell](repl.md#history). |

## Working with JSON

`ish` does not parse JSON itself, but the output pipes straight into tools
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
