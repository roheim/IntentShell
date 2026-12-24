# Builtin commands

Builtins run inside the shell, so they can change its state, and they work in
pipelines and with redirection like any other command. A builtin is found
after aliases and functions and before programs in `$PATH`, so it shadows a
program of the same name. In particular, **`env` is the structured table
builtin, not `/usr/bin/env`**; run `/usr/bin/env` when you need the program.

`if`, `match`, `for`, `while`, `try`, `fn`, `return`, `break` and `continue`
belong to the language, not to the builtins; see [Control flow and
functions](language/control-flow.md).

The list below is complete. It is also what tab completion offers and what
syntax highlighting colors as a builtin.

## Shell and environment

| Command | What it does |
|---|---|
| `cd [dir]` | Change directory. No argument goes to `$HOME`. `cd -` returns to the previous directory and prints it. `~` is expanded. Status 1 on failure. |
| `conn add TYPE.NAME [KEY=VALUE...] [--from FILE] [--system] [--dry-run]` | Add a connection, filled in from the service's config files. See [Adding a connection](connections.md#adding-a-connection). |
| `conn run NAME\|@GROUP... [-j N] [--timeout SECS] [--yes] [--json] -- COMMAND` | Run a command on several SSH servers at once. See [One command on many servers](connections.md#one-command-on-many-servers). |
| `conn [list [TYPE] \| show [TYPE.]NAME \| files] [--json]` | Show the [named connections](connections.md) for SSH and databases. Passwords are never shown. |
| `pwd` | Print the working directory. |
| `export [NAME[=value] ...]` | Export variables to child processes, optionally assigning. With no arguments, print the environment as `NAME=value` lines. |
| `set NAME=value ...` or `set NAME = value` | Assign shell variables. The spaced form joins the rest of the words with single spaces. With no arguments, list shell variables, sorted. |
| `set -e`, `set +e` | End the script when a command fails, or go on as usual. See [try and set -e](language/control-flow.md#try-and-set--e). Other option letters are accepted but do nothing. |
| `unset NAME ...` | Remove variables from the shell and the environment. |
| `alias [NAME[=text] ...]` | Define an alias, show one (`alias NAME`), or list all. Aliases replace only the first word. |
| `unalias NAME ...` | Remove aliases. |
| `type NAME ...`, `which NAME ...` | Say whether each name is an alias, a function, a builtin or a program (and its path). Status 1 if any is not found. |
| `source FILE`, `. FILE` | Run `FILE` in the current shell, so its definitions and variables stay. `return` ends the file early. |
| `exit [n]` | Exit with status `n` (default: the last status). |
| `true`, `false` | Return 0 and 1. |
| `shift [n]` | Drop the first `n` (default 1) positional parameters. Status 1 if there are fewer. |

Three aliases exist from the start: `ll` for `files`, `..` for `cd ..` and `...`
for `cd ../..`.

## Tests and I/O

### test and [

`test EXPR` and `[ EXPR ]` (the closing `]` is required) set the exit status.

| Arguments | True when |
|---|---|
| one: `STRING` | the string is not empty |
| `-e FILE` | the path exists |
| `-f FILE` | it is a regular file |
| `-d FILE` | it is a directory |
| `-L FILE` | it is a symbolic link |
| `-s FILE` | it exists and is not empty |
| `-x FILE` | any execute permission bit is set |
| `-z STRING` | the string is empty |
| `-n STRING` | the string is not empty |
| `! STRING` | the string is empty |
| `A = B`, `A == B`, `A != B` | string comparison |
| `A -eq B`, `-ne`, `-lt`, `-le`, `-gt`, `-ge` | integer comparison |
| `! EXPR...` | a longer expression is false |

There is no `-a`, `-o`, `-r`, `-w` or parenthesized grouping. Combine tests with
`&&` and `||`:

```ish
if test -f a && test -f b then echo both end
```

### echo, printf, read

| Command | What it does |
|---|---|
| `echo [-n] [-e] ARG ...` | Print the arguments separated by spaces, plus a newline. `-n` omits the newline; `-e` interprets `\n`, `\t`, `\r`, `\\` and `\0`. `-ne` and `-en` work. Options are recognized only before the first other argument. |
| `printf FORMAT [ARG ...]` | Print `FORMAT` with the same escapes as `echo -e`, replacing each `%s` with the next argument (empty if missing). **Only `%s` is supported**; `%d` is printed literally. No newline is added. |
| `read [-p PROMPT] [NAME]` | Read one line from standard input into `NAME` (default `REPLY`). `-p` prints a prompt first. Status 1 at end of file. |

## Job control

| Command | What it does |
|---|---|
| `jobs` | List background jobs started with `&`. |
| `fg [%id]` | Wait for a job (the latest by default) and return its exit status. |
| `bg` | Prints a notice. Background jobs already run asynchronously. |

## Safety and intent

These are described in [Risk levels, explain and dry run](safety.md),
[Snapshots and undo](snapshots.md) and [The intent bar](intent.md).

| Command | What it does |
|---|---|
| `explain [COMMAND...]` | Plain-English breakdown and risk level. With no argument, explains the previous command line. Nothing runs. |
| `dryrun COMMAND...`, `plan COMMAND...` | Preview the file-system impact. `dryrun ? GOAL` previews what the planner chooses for the goal. |
| `snap [save [LABEL...] \| list \| restore ID \| drop ID \| on \| off \| status]` | Snapshots and the automatic-snapshot switch. `create` is a synonym of `save`, `ls` of `list`, `rm` and `delete` of `drop`. With no subcommand, `snap` lists. |
| `undo [ID]` | Roll back the most recent automatic transaction, or the named one. Prints `Nothing to undo.` if there is none. |
| `tx [--json]`, `tx show ID` | List the 30 newest transactions, or show one. |
| `ai [status \| setup [PROVIDER] \| test \| chat [-] [--with TOPICS] [PROMPT...] \| ask GOAL... \| provider [NAME] \| model [NAME] \| auto [on\|off]]` | [Use AI](ai.md): `chat` answers a question (with piped input, and with logs, services or connections after you agree), `ask` plans a command, `setup` and `test` configure a provider. `status` is the default. |
| `history [--json] [QUERY]`, `history clear` | Show the last 40 history entries, or the 40 best fuzzy matches. |
| `theme [list \| show \| preview NAME \| NAME] [--json]` | List the ten color themes (the active one is starred), show the current one, preview one, or switch to one. See [Color themes](configuration.md#color-themes). |
| `help` | A command summary. |
| `rc [--json]` | List the [startup files](configuration.md#startup-files) considered for this shell and whether each was loaded. |
| `module [list \| load NAME\|PATH \| unload NAME \| reload NAME \| enable NAME \| disable NAME \| info NAME \| new NAME \| path] [--json]` | Install and load [modules](modules.md): `ish` scripts or native programs that add commands, hooks and info providers. `enable` loads one at every startup. |
| `hook [list \| events \| add EVENT COMMAND \| rm EVENT COMMAND \| run EVENT [ARG...]] [--json]` | Attach commands to [events](modules.md#hooks) the core fires: `startup`, `prompt`, `preexec`, `postexec`, `chdir`, `exit`. |
| `info [NAME \| NAME.KEY \| all \| register NAME COMMAND \| unregister NAME] [--json]` | [System facts](modules.md#system-info): `os`, `cpu`, `memory`, `load`, `uptime`, `procs`, `disk`, `disks`, `cpuperf`, `diskio`, `network`, `thermal`, `battery`, `services`, `updates`, `logins`, `containers`, `gpu`, and providers modules register. `info memory.used_pct` prints one bare value. |
| `intentshell [version]` | Diagnostics: version, platform, home directory, snapshot state and store size, provider, history size. `intentshell version` prints just the version. |

## Structured table builtins

`files`, `procs`, `disk`, `env`, plus `tx`, `snap list` and `history` above.
They are covered in [Structured tables and JSON](tables.md), as are the two
commands that work on their rows:

| Command | What it does |
|---|---|
| `where COLUMN OP VALUE [and\|or ...] [--json]` | Keep the rows that pass, as in `files \| where size > 1mb`. `OP` is `=`, `!=`, `>`, `>=`, `<`, `<=` or `contains`. |
| `sort-by COLUMN [-r] [--json]` | Sort the rows, with `-r` from high to low. |

## Exit status

Builtins return 0 on success and 1 for failures such as a missing file, an
unknown snapshot, or bad usage, unless stated otherwise.
