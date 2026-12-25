# Differences from POSIX sh

`ish` looks like `sh` and `bash` for everyday command lines, but it is a
different, smaller language. This page lists what differs, so that you can
tell a deliberate design choice from a gap.

## Deliberate differences

| Topic | POSIX `sh` / `bash` | `ish` |
|---|---|---|
| Block endings | `fi`, `done`, `esac`, `}` | `end` for `if`, `match`, `for`, `while`, `try` and `fn` (`fi` and `done` are also accepted) |
| Patterns from variables | `p='*.txt'; [[ $f == $p ]]` matches by the pattern | a variable is always plain text, in `[[`, `case` and `match` |
| Arrays | `a=(x y)`, `"${a[@]}"` | [lists](language/expansion.md#lists): `a=[x y]`, `$a` |
| Functions | `name() { ... }` | also `fn name(a, b) ... end`, with named parameters |
| Word splitting | unquoted `$var` splits on whitespace | never; a variable is always one word (`$@` is one per argument, quoted or not, and a list one per item) |
| Subshells | a separate process | `( ... )` and `$(...)` run in the shell, which puts its state back afterwards; `$$` is the same inside |
| Pipelines | each stage in a subshell | builtins, functions and blocks run in the shell itself, so the last stage can set variables |
| Function variables | global unless declared `local` | every change inside a function is discarded on return, except with `declare -g` |
| `then` / `do` | required | optional |
| `test` | many options | the ones listed in [Builtin commands](builtins.md#tests-and-io) |
| Natural language | none | a line that is not a command may be planned as an [intent](intent.md) |

## Accepted but different

These run without a parse error and do something other than `sh` or `bash`
would, so check for them when you port a script.
[`ish check`](language/scripts.md#checking-a-script) does not catch all of them.

| You write | What `ish` does | Instead |
|---|---|---|
| `read line` | backslashes are kept, as with `read -r` | |
| `IFS=:` | only `read` and `"$*"` use it; `$var` is not split | `read -a`, or the [string operators](language/expansion.md#string-operators) |
| `cd`, `pwd` | always use the real path of a directory, as with `-P` | |
| `cmd <&-`, `>&-` | connects the stream to nothing instead of closing it | |
| `declare -f` | prints only the names of functions | |
| `${NAME@Q}` | always writes single quotes | |

## Not supported

These produce an error or "command not found", or are treated as plain text.
`ish check` finds most of them in a script:

- parameter expansion other than the listed
  [string operators](language/expansion.md#string-operators), such as
  `${!PREFIX*}`
- in a regular expression after `=~`: back-references (`\1`) and `\w`, `\d`, `\b`
- redirections that choose a descriptor themselves (`{fd}>file`)
- `set` options that `set -o` does not list, such as `-m` and `-v`
- `declare -A` (lists with names as keys) and `-n` (references)
- `trap` for `RETURN`
- reading `/etc/profile` or `~/.profile` (see [Configuration](configuration.md))

## Job control and platforms

- At the prompt, `Ctrl+Z` does nothing for the programs of `$(...)`, or of a
  pipeline that has a builtin, function or block in it.
- On Windows there is no job control. Only a single program runs in the
  background, and everything else runs in the foreground.
- On Windows `trap` has only `EXIT`, `umask` is not available, `exec` runs the
  program and then ends the shell, `time` reports no CPU time, there
  is no `ulimit` or process substitution, and programs do not get descriptors
  from 3 on. The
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
