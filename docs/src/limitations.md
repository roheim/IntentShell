# Differences from POSIX sh

`ish` looks like `sh` and `bash` for everyday command lines, but it is a
different, smaller language. This page lists what differs, so that you can
tell a deliberate design choice from a gap. Everything here is true of version
0.8.0.

## Deliberate differences

| Topic | POSIX `sh` / `bash` | `ish` |
|---|---|---|
| Block endings | `fi`, `done`, `esac`, `}` | `end` for `if`, `match`, `for`, `while`, `try` and `fn` (`fi` and `done` are also accepted) |
| Choosing by pattern | `case $f in *.jpg) ... ;; esac` | [`match`](language/control-flow.md#match): `match $f *.jpg then ... end` |
| Arrays | `a=(x y)`, `"${a[@]}"` | [lists](language/expansion.md#lists): `a=[x y]`, `$a` |
| Functions | `name() { ... }` | `fn name(a, b) ... end`, with named parameters |
| Word splitting | unquoted `$var` splits on whitespace | never; a variable is always one word (`$@` is one per argument, quoted or not, and a list one per item) |
| Pipelines | each stage in a subshell | builtins, functions and blocks run in the shell itself, so the last stage can set variables |
| Function variables | global unless declared `local` | every change inside a function is discarded on return |
| `then` / `do` | required | optional |
| `test` | `-a`, `-o`, `-r`, `-w`, ... | the options listed in [Builtin commands](builtins.md#tests-and-io) |
| Natural language | none | a line that is not a command may be planned as an [intent](intent.md) |

## Not supported

These produce a parse error or "command not found", or are treated as plain
text. [`ish check`](language/scripts.md#checking-a-script) finds most of them in a
script:

- `until`, subshells `( ... )`, brace groups `{ ...; }`, `[[ ... ]]`
- here-documents (`<<`) and here-strings (`<<<`)
- backquote command substitution (`` `cmd` ``), brace expansion (`{a,b}`),
  `~user`, process substitution
- parameter expansion other than the listed
  [string operators](language/expansion.md#string-operators): no `${NAME:1:2}`,
  `${NAME^^}`, `${NAME:?message}` or `${!NAME}`
- arithmetic assignment (`+=`, `++`), exponentiation, octal numbers
- redirection of file descriptors other than 0, 1 and 2 (`3>`)
- builtins `eval`, `exec`, `local`, `wait`, `trap`, `getopts`, `ulimit`,
  `umask`, `command`, `builtin` and `readonly`; `set -u` and `-x` are accepted
  but do nothing
- `printf` conversions other than `%s`
- running a builtin, function, pipeline or list in the background
- job suspension and `Ctrl+Z`; `bg` only prints a notice
- reading `/etc/profile` or `~/.profile` (see [Configuration](configuration.md))

## Behavior that surprises people

- **A glob that matches nothing stays as typed**, so `rm *.nothing` tries to
  delete a file literally called `*.nothing`.
- **A value in brackets is a list.** `ids=[1 2 3]` has three items, and
  `HOST=[::1]` has one. Quote the value to keep the brackets.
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
