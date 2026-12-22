# Differences from POSIX sh

`ish` looks like `sh` and `bash` for everyday command lines, but it is a
different, smaller language. This page lists what differs, so that you can
tell a deliberate design choice from a gap. Everything here is true of version
0.4.0.

## Deliberate differences

| Topic | POSIX `sh` / `bash` | `ish` |
|---|---|---|
| Block endings | `fi`, `done`, `esac`, `}` | `end` for `if`, `for`, `while` and `fn` (`fi` and `done` are also accepted) |
| Functions | `name() { ... }` | `fn name(a, b) ... end`, with named parameters |
| Word splitting | unquoted `$var` splits on whitespace | never; a variable is always one word |
| Function variables | global unless declared `local` | every change inside a function is discarded on return |
| `then` / `do` | required | optional |
| `test` | `-a`, `-o`, `-r`, `-w`, ... | the options listed in [Builtin commands](builtins.md#tests-and-io) |
| Natural language | none | a line that is not a command may be planned as an [intent](intent.md) |

## Not supported

These produce a parse error or "command not found", or are treated as plain
text:

- `case`, `until`, subshells `( ... )`, brace groups `{ ...; }`, `[[ ... ]]`
- here-documents (`<<`) and here-strings (`<<<`)
- backquote command substitution (`` `cmd` ``), brace expansion (`{a,b}`),
  `~user`, process substitution
- parameter expansion other than `${NAME}` and `${NAME:-default}`: no `${#NAME}`,
  `${NAME:=x}`, `${NAME#pat}`, `${NAME%pat}`, `${NAME/a/b}`, arrays
- arithmetic assignment (`+=`, `++`), exponentiation, octal numbers
- redirection of other file descriptors (`3>`, `>&2`)
- builtins `eval`, `exec`, `local`, `wait`, `trap`, `getopts`, `ulimit`,
  `umask`, `command`, `builtin` and `readonly`; `set -e`, `-u` and `-x` are
  accepted but do nothing
- `printf` conversions other than `%s`
- running a builtin, function, pipeline or list in the background
- job suspension and `Ctrl+Z`; `bg` only prints a notice
- reading `/etc/profile` or `~/.profile` (see [Configuration](configuration.md))

## Behavior that surprises people

- **`2>&1` follows the shell, not the command.** `cmd > file 2>&1` leaves
  errors on the terminal; use `cmd &> file`. See
  [Pipelines, lists and redirection](language/pipelines.md#redirection).
- **A glob that matches nothing stays as typed**, so `rm *.nothing` tries to
  delete a file literally called `*.nothing`.
- **`env` is a builtin table**, not the `env` program.
- **`find rust files` runs `find`.** Automatic natural-language detection only
  triggers when the first word is *not* an existing command. Prefix the line
  with `?` to be sure. See [The intent bar](intent.md#automatic-detection).
- **`dryrun` runs command substitutions.** `$(...)` inside a previewed command
  line is executed to compute the preview. See
  [Risk levels, explain and dry run](safety.md#dry-run).
- **`undo` removes what a command created**, including anything that has since
  been put inside it. See [Snapshots and undo](snapshots.md).
- **Aliases are single-level** and replace only the first word of a command.
- **Startup files run before scripts**, so a script can behave differently on
  two machines. See [Scripts](language/scripts.md).
- **`INTENTSHELL_*` variables exported in a startup file have no effect**,
  because the shell reads them first.

## Writing portable scripts

If a script has to run on machines without `ish`, write it for `sh` and give it
`#!/bin/sh`. Put scripts that use `ish` features in `*.ish` files with
`#!/usr/bin/env ish`. `ish` can still *run* POSIX tools from its own scripts,
so wrapping `sh -c '...'` is an escape hatch for a POSIX snippet.
