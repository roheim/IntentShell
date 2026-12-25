# Differences from POSIX sh

`ish` looks like `sh` and `bash` for everyday command lines, but it is a
different, smaller language. This page lists what differs, so that you can
tell a deliberate design choice from a gap.

## Deliberate differences

| Topic | POSIX `sh` / `bash` | `ish` |
|---|---|---|
| Block endings | `fi`, `done`, `esac`, `}` | `end` for `if`, `match`, `for`, `while`, `try` and `fn` (`fi` and `done` are also accepted) |
| Choosing by pattern | `case $f in *.jpg) ... ;; esac` | [`match`](language/control-flow.md#match): `match $f *.jpg then ... end` |
| Arrays | `a=(x y)`, `"${a[@]}"` | [lists](language/expansion.md#lists): `a=[x y]`, `$a` |
| Functions | `name() { ... }` | `fn name(a, b) ... end`, with named parameters |
| Word splitting | unquoted `$var` splits on whitespace | never; a variable is always one word (`$@` is one per argument, quoted or not, and a list one per item) |
| Subshells | a separate process | `( ... )` and `$(...)` run in the shell, which puts its state back afterwards; `$$` is the same inside |
| Pipelines | each stage in a subshell | builtins, functions and blocks run in the shell itself, so the last stage can set variables |
| Function variables | global unless declared `local` | every change inside a function is discarded on return |
| `then` / `do` | required | optional |
| `test` | many options | the ones listed in [Builtin commands](builtins.md#tests-and-io) |
| Natural language | none | a line that is not a command may be planned as an [intent](intent.md) |

## Accepted but different

These run without a parse error and do something other than `sh` or `bash`
would, so check for them when you port a script.
[`ish check`](language/scripts.md#checking-a-script) does not catch all of them.

| You write | What `ish` does | Instead |
|---|---|---|
| `read a b` | takes one name: the last one gets the whole line | read one line, then take it apart |
| `read -r`, `-a`, `-t` | the options have no effect | |
| `IFS=:` | `IFS` has no effect | `cut`, or the [string operators](language/expansion.md#string-operators) |
| `$'a\tb'` | prints the `$` and keeps `\t` as text | `printf` or `echo -e` |
| `${@:2}`, `${*:2}` | cuts characters, not arguments | `shift` |
| `printf -v name ...` | prints instead of setting `name` | `name=$(printf ...)` |
| `unset -f name` | the function stays | |
| `$LINENO`, `$-` | `$LINENO` is empty and `$-` is printed as typed | |

## Not supported

These produce an error or "command not found", or are treated as plain text.
`ish check` finds most of them in a script:

- `[[ ... ]]`, `((...))`, `~user`, process substitution
- the `name() { ... }` form of a function (write `fn name() ... end`)
- parameter expansion other than the listed
  [string operators](language/expansion.md#string-operators): no `${!NAME}` or
  `${NAME@Q}`, and `^^` and `,,` take no pattern
- `NAME+=text` outside `$((...))`, and decimal numbers inside it
- redirection of file descriptors other than 0, 1 and 2 (`3>`, `exec 3<file`),
  `>|` and `<>`
- `set` options other than `-e`, `-u`, `-x` and `-o pipefail`
- the builtins `:`, `declare`, `let`, `select`, `mapfile`, `ulimit`, `pushd`,
  `popd`, `disown`, `suspend`, `times` and `hash` (use `true` for `:`)
- `cd -P`, `export -p` and `-n`, `wait -n` and `test -v`
- `trap` for signals other than `HUP`, `INT` and `TERM`, and `ERR` or `DEBUG`
- reading `/etc/profile` or `~/.profile` (see [Configuration](configuration.md))

## Job control and platforms

- At the prompt, `Ctrl+Z` does nothing for the programs of `$(...)`, or of a
  pipeline that has a builtin, function or block in it.
- On Windows there is no job control. Only a single program runs in the
  background, and everything else runs in the foreground.
- On Windows `trap` has only `EXIT`, `umask` is not available, `exec` runs the
  program and then ends the shell, and `time` reports no CPU time. The
  [`kernel`](builtins.md#kernel) settings are not available either.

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
