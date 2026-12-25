# Differences from POSIX sh

`ish` looks like `sh` and `bash` for everyday command lines, but it is a
different language. This page lists what differs, so that you can
tell a deliberate design choice from a gap.

## Deliberate differences

`set -o sh` or `ish --sh` turns on the rules of `sh` for the rows marked with
\*. See [Running sh scripts](language/sh-mode.md).

| Topic | POSIX `sh` / `bash` | `ish` |
|---|---|---|
| Block endings | `fi`, `done`, `esac`, `}` | `end` for `if`, `match`, `for`, `while`, `try` and `fn` (`fi` and `done` are also accepted) |
| Patterns from variables \* | `p='*.txt'; [[ $f == $p ]]` matches by the pattern | a variable is always plain text, in `[[`, `case` and `match` |
| Arrays \* | `$a` is the first item, and there may be gaps | `$a` is every item, one word each, and a [list](language/expansion.md#lists) has no gaps |
| Functions | `name() { ... }` | also `fn name(a, b) ... end`, with named parameters |
| Word splitting \* | unquoted `$var` splits on whitespace | never; a variable is always one word (`$@` is one per argument, quoted or not, and a list one per item) |
| Subshells | a separate process | `( ... )` and `$(...)` run in the shell, which puts its state back afterwards; `$$` is the same inside |
| Pipelines | each stage in a subshell | builtins, functions and blocks run in the shell itself, so the last stage can set variables |
| Function variables \* | global unless declared `local` | every change inside a function is discarded on return, except with `declare -g` |
| `then` / `do` | required | optional |
| `test` | many options | the ones listed in [Builtin commands](builtins.md#tests-and-io) |
| Natural language | none | a line that is not a command may be planned as an [intent](intent.md) |

## Accepted but different

These run without a parse error and do something other than `sh` or `bash`
would, so check for them when you port a script.
[`ish check`](language/scripts.md#checking-a-script) does not catch all of them.

| You write | What `ish` does | Instead |
|---|---|---|
| `read line` | backslashes are kept, as with `read -r` | `set -o sh` |
| `IFS=:` | only `read` and `"$*"` use it; `$var` is not split | `set -o sh`, `read -a`, or the [string operators](language/expansion.md#string-operators) |
| `unset 'a[1]'` | the items after it move up | |
| `a=([5]=x)` | the items before it exist and are empty | `declare -A a` |
| `return 300`, `return -1` | `$?` is 300 and -1, not 44 and 255 | a status from 0 to 255 |
| `${PIPESTATUS[0]}`, `$FUNCNAME`, `$BASH_SOURCE`, `$BASH_VERSION`, `$BASHPID`, `$EUID`, `$EPOCHSECONDS`, `$HOSTNAME`, `$OSTYPE`, `$-` | not set by the shell, so empty unless the environment has them | `set -o pipefail`; `id -u`, `date +%s`, `hostname`, `uname` |
| `$OPTIND` before the first `getopts` | empty, not 1 | `OPTIND=1` |
| `echo -e '\x41'`, `printf '\101'` | only `\n`, `\t`, `\r`, `\\` and `\0` are escapes | `echo $'\x41'` |
| `echo -E text` | prints `-E` too | `echo text` |
| `$"text"` | a `$` and then the text | `"text"` |
| `read -p PROMPT` | prints the prompt also when the input is not a terminal | |
| `time { ...; }` | does not print the times | `time ( ... )` |
| `type -t NAME`, `type -a`, `type -P` | takes the option for a name; the status is 1 | `command -v NAME` |

## Not supported

These produce an error or "command not found", or are treated as plain text.
`ish check` finds most of them in a script:

- the options `-t`, `-s`, `-n`, `-N`, `-d`, `-i` and `-e` of `read`, and options written
  together, as in `read -ra`: write `read -a`
- `function name { ... }`: write `name() { ... }` or `fn name() ... end`
- `for x in a b; { ... }` with braces
- parameter expansion other than the listed
  [string operators](language/expansion.md#string-operators), such as
  `${NAME@A}`, `${NAME@E}` and `${NAME@a}`
- extended patterns such as `@(a|b)` and `!(a)`, and `shopt`
- numbers in another base, `$((16#ff))`: `0x` and a leading `0` work
- `%q`, `%g` and `%(...)T` in `printf`
- the tests `-t`, `-o OPTION`, `-O`, `-G`, `-N`, `-g`, `-u`, `-k`, `-b` and `-c`, and `<` and `>`
  in `test` and `[` (`[[ a < b ]]` works)
- `exec -a NAME`, `command -p`, and letters in `umask`, as in `umask -S` and
  `umask u=rwx`
- `coproc`, `caller`, `enable`, `complete`, `compgen`, `bind`, `fc` and `logout`
- `set` options that `set -o` does not list, such as `-h`, `-k` and `-o vi`
- reading `/etc/profile` and `~/.profile` at login, unless you
  [ask for it](language/sh-mode.md#the-profile-files-of-the-system)

## Job control and platforms

- At the prompt, `Ctrl+Z` does nothing for the programs of `$(...)`, or of a
  pipeline that has a function, a block or a builtin such as `read` in it. The
  shell runs those itself, so that they can set variables, and cannot stop.
- Windows cannot copy a running process and has no signals. So there is no job
  control, `exec` runs the program and then ends the shell, and
  `<(command)` has to end before the command that reads it starts. `trap` has only
  `EXIT`, `ERR`, `DEBUG`, `RETURN`, `INT` and `QUIT`.
- Windows also has no `umask`, no `ulimit` and no [`kernel`](builtins.md#kernel)
  settings, and programs there do not get descriptors from 3 on.

## Behavior that surprises people

- **A glob that matches nothing stays as typed**, as in `sh`, so `rm *.nothing` tries to
  delete a file literally called `*.nothing`.
- **A value in brackets is a list.** `ids=[1 2 3]` has three items, and
  `HOST=[::1]` has one. Quote the value to keep the brackets.
- **`find rust files` runs `find`.** Automatic natural-language detection only
  triggers when the first word is *not* an existing command. Prefix the line
  with `?` to be sure. See [The intent bar](intent.md#automatic-detection).
- **Startup files run before scripts**, so a script can behave differently on
  two machines. See [Scripts](language/scripts.md).
- **`INTENTSHELL_HOME` in a startup file has no effect**, because the shell
  finds that file with it.

## Writing portable scripts

If a script has to run on machines without `ish`, write it for `sh` and give it
`#!/bin/sh`. Put scripts that use `ish` features in `*.ish` files with
`#!/usr/bin/env ish`. `ish` can run many of those scripts too, with
[`ish --sh`](language/sh-mode.md), and POSIX tools from its own scripts,
so wrapping `sh -c '...'` is an escape hatch for a POSIX snippet.
