# Getting started

This walk-through takes about ten minutes and touches only a scratch
directory. Start the shell with `ish`:

```console
$ mkdir -p /tmp/ish-demo && cd /tmp/ish-demo
$ ish
✦ IntentShell 0.7.0  intent: offline  auto-snap: ON  type `help` or `? <goal>`
/tmp/ish-demo ↺ ❯
```

The prompt shows the directory, the Git branch (if any), a `↺` badge while
automatic snapshots are on, and a `❯` that is preceded by the exit status of
the previous command when it was not 0. Leave with `Ctrl+D` on an empty line.

## Ordinary commands

Anything you would type in another shell works the same way:

```console
/tmp/ish-demo ↺ ❯ echo hello > a.txt
/tmp/ish-demo ↺ ❯ cat a.txt | tr a-z A-Z
HELLO
/tmp/ish-demo ↺ ❯ for f in *.txt do echo "file: $f" end
file: a.txt
```

Blocks close with `end`, not `fi` or `done`. The
[language reference](language/overview.md) has the details.

## Structured tables

```console
/tmp/ish-demo ↺ ❯ files
╭───────┬──────┬──────┬──────┬──────────╮
│ Name  │ Type │ Mode │ Size │ Modified │
├───────┼──────┼──────┼──────┼──────────┤
│ a.txt │ file │ 644  │ 6 B  │ 4s ago   │
╰───────┴──────┴──────┴──────┴──────────╯
/tmp/ish-demo ↺ ❯ files --json
[
  {
    "mode": "644",
    "modified": "9s ago",
    "name": "a.txt",
    "size": "6 B",
    "type": "file"
  }
]
```

`ll` is an alias for `files`. `procs`, `disk`, `env`, `tx` and `history` work
the same way. See [Structured tables and JSON](tables.md).

## Explain first, run second

```console
/tmp/ish-demo ↺ ❯ explain rm -rf build && cat a.txt | grep h
Explain  ✖ DANGEROUS  ↺ undoable via auto-snap
  rm -rf build && cat a.txt | grep h
  ────────────────────────────────────────────────────────
  • rm — remove (delete) files or directories
      -r → remove directories and their contents recursively
      -f → ignore missing files and never prompt
  if previous succeeds, runs →
  • cat — concatenate and print file contents
  pipes stdout into →
  • grep — search text for lines matching a pattern

  Safety Notes:
    • Recursive forced deletion (rm -rf) removes files without prompting.
```

While you type, `Ctrl+X` (or `Alt+E`) explains the current line without running
it. `explain` with no argument explains the previous command. From outside the
shell: `ish --explain "rm -rf build"`.

## Preview, then do

```console
/tmp/ish-demo ↺ ❯ touch b.log c.log
/tmp/ish-demo ↺ ❯ dryrun rm *.log
Dry Run  ▲ CAUTION  (no changes made)
  rm *.log
  ────────────────────────────────────────────────────────
  − Would DELETE file: b.log (1 item(s), 0 B)
  − Would DELETE file: c.log (1 item(s), 0 B)
  Σ Total impact: 2 item(s), 0 B freed

  Risk Notes:
    • Deletes files from disk (auto-snapshotted by IntentShell if enabled).
```

## Undo

```console
/tmp/ish-demo ↺ ❯ rm *.log
  ↺ saved tx-0001 (2 path(s)) — run `undo` to revert
/tmp/ish-demo ↺ ❯ ls
a.txt
/tmp/ish-demo ↺ ❯ undo
↺ Undid tx-0001 (rm *.log) — 2 restored, 0 removed
/tmp/ish-demo ↺ ❯ ls
a.txt  b.log  c.log
```

`tx` lists what has been recorded, and `snap save "before refactor"` takes a
named snapshot of the whole directory. Details, limits and what is *not*
covered are in [Snapshots and undo](snapshots.md).

## Say what you want

```console
/tmp/ish-demo ↺ ❯ ? find log files larger than 1kb

✦ Intent Plan [offline]  ● SAFE
  $ find . -type f -not -path '*/.git/*' -name '*.log' -size +1k
  Searches recursively for files matching your criteria.
  alt: files
  [Enter] run  [d] dry-run  [e] edit  [?] explain  [q] cancel ›
```

Press Enter to run it, `d` for a dry run, `e` to edit the command, `?` for an
explanation or `q` to cancel. Dangerous plans need an explicit `y`. The
planner works offline; add an API key or a local model to handle requests it
does not know. See [The intent bar](intent.md).

## Write a script

```ish
#!/usr/bin/env ish
# greet.ish
name=${1:-world}
fn shout(text)
  echo "$text!" | tr a-z A-Z
end
shout "hello, $name"
```

```console
$ chmod +x greet.ish
$ ./greet.ish Ada
HELLO, ADA!
```

## Make it yours

Put aliases and functions into `~/.ishrc`. It is an ordinary `ish` script run
when an interactive shell starts (see
[Configuration](configuration.md#startup-files) for the other startup files):

```ish
alias gs='git status -sb'
fn mkcd(dir)
  mkdir -p $dir && cd $dir
end
```

[Configuration](configuration.md) lists every setting.
