# Builtin commands

Builtins run inside the shell, so they can change its state, and they work in
pipelines and with redirection like any other command. A builtin is found
after aliases and functions and before programs in `$PATH`, so it shadows a
program of the same name. In particular, **`env` alone, or with one word, is
the structured table builtin**. With options, an assignment or a command it is
the program: `env -i sh`, `env LANG=C sort file`.

`if`, `match`, `for`, `while`, `try`, `fn`, `return`, `break` and `continue`
belong to the language, not to the builtins; see [Control flow and
functions](language/control-flow.md).

The list below is complete. It is also what tab completion offers and what
syntax highlighting colors as a builtin.

## Shell and environment

| Command | What it does |
|---|---|
| `cd [dir]` | Change directory. No argument goes to `$HOME`. `cd -` returns to the previous directory and prints it. `~` is expanded. After following a symbolic link the directory keeps the name of the link, and `..` leads back out of it; `-P` uses the real path instead, and `-L` is the default. A directory that is not here is also looked for in those of `$CDPATH`. Status 1 on failure. |
| `pushd [DIR\|+N\|-N]`, `popd [+N\|-N]`, `dirs [-c] [-l] [-p] [-v]` | Go to `DIR` and remember where you were, go back, or show the directories remembered. `pushd` alone swaps the first two, `+N` and `-N` count from the left and from the right, and `dirs -c` forgets them. |
| `conn add TYPE.NAME [KEY=VALUE...] [--from FILE] [--system] [--dry-run]` | Add a connection, filled in from the service's config files. See [Adding a connection](connections.md#adding-a-connection). |
| `conn run NAME\|@GROUP... [-j N] [--timeout SECS] [--yes] [--json] -- COMMAND` | Run a command on several SSH servers at once. See [One command on many servers](connections.md#one-command-on-many-servers). |
| `conn [list [TYPE] \| show [TYPE.]NAME \| files] [--json]` | Show the [named connections](connections.md) for SSH and databases. Passwords are never shown. |
| `pwd [-L \| -P]` | Print the working directory, with `-P` as its real path without symbolic links. |
| `export [NAME[=value] ...]` | Export variables to child processes, optionally assigning. With no arguments, print the environment as `NAME=value` lines, and with `-p` as commands. `export -n NAME` stops exporting it. |
| `declare [OPTIONS] [NAME[=value] ...]`, `typeset` | Set variables with attributes: `-i` calculates what is assigned, `-l` and `-u` turn it into lower or upper case, `-x` exports, `-r` protects, `-a` makes a list, `-A` one with [names as keys](language/expansion.md#names-as-keys), `-n` a [reference](language/expansion.md#references) to another variable, `+` instead of `-` ends an attribute. In a function `-g` keeps the variable when the function returns. `-p` shows variables as commands, `-f` functions as they were written, and `-F` only their names. |
| `let EXPRESSION ...` | Calculate, as [`((...))`](language/arithmetic.md#commands) does. Status 1 when the last result is 0. |
| `set NAME=value ...` or `set NAME = value` | Assign shell variables. The spaced form joins the rest of the words with single spaces. With no arguments, list shell variables, sorted. |
| `set -e`, `set +e` | End the script when a command fails, or go on as usual. See [try and set -e](language/control-flow.md#try-and-set--e). |
| `set -f`, `set -u`, `set -x`, `set -o pipefail` | `-f` leaves patterns as they are instead of matching file names. `-u` makes an unset variable an error (`${NAME:-}` still works). `-x` prints each command to standard error before it runs. `pipefail` makes a pipeline fail when any stage does. `+` turns an option off, `-o errexit`, `noglob`, `nounset` and `xtrace` are the long names, and they combine as in `set -euo pipefail`. Other options are an error. |
| `set -o sh` | Follow `sh` where `ish` differs on purpose: split variables into words, take patterns from them and share the variables of functions. See [Running sh scripts](language/sh-mode.md). |
| `set -a`, `set -C`, `set -n`, `set -E`, `set -T`, `set -o` | `-a` (`allexport`) exports every variable that is set. `-C` (`noclobber`) makes `>` an error when the file exists; `>\|` still writes. `-n` (`noexec`) reads the rest of a script without running it. `-E` (`errtrace`) and `-T` (`functrace`) make functions, `( )` and `$( )` run the `ERR` and `DEBUG` traps too. `set -o` lists the options and `set +o` prints them as commands. |
| `set -k`, `set +B`, `set -t` | `-k` (`keyword`) puts every `NAME=value` in a command into its environment, not only those in front. `+B` (`braceexpand`) leaves `{a,b}` as it is. `-t` (`onecmd`) ends the shell after the line that runs. |
| `set -o vi`, `set -o emacs` | The keys of [`vi`](repl.md#the-keys-of-vi) at the prompt, or the ones from the start. |
| `set -H`, `set -b` | `-H` (`histexpand`): `!!` and the like stand for [commands of the history](repl.md#history-expansion). `-b` (`notify`): tell at once when a background job ends, also while you type. Both are off at the start and only matter at the prompt. |
| `set -o ignoreeof`, `set +o history`, `set -o posix` | `Ctrl+D` does not end the shell; commands do not go into the history; the same as `set -o sh`, but `set +o posix` leaves the rules of `sh` on. |
| `set -h`, `set -p`, `set -o nolog`, `set -o interactive-comments` | Accepted for scripts that set them. They change nothing, because `ish` does not remember where programs are and takes no functions from its environment. |
| `set -v`, `set -P`, `set -m` | `-v` (`verbose`) prints the lines of a script to standard error as they are read. `-P` (`physical`) makes `cd` and `pwd` use real paths. `-m` (`monitor`) turns job control on in a script that runs in a terminal, so that each program is a job that `Ctrl+Z` stops; it is on at the prompt, and not available on Windows. |
| `shopt [-s\|-u] [-p] [-q] [-o] [NAME ...]` | Switch the options [below](#options-of-shopt) on (`-s`) or off (`-u`), or show them; `-p` shows them as commands. `-q` prints nothing: the status is 0 if all of them are on. `-o` is about the options of `set -o`. |
| `set -- ARG ...` | Replace `$1`, `$2`, ... with `ARG ...` (none: clear them). |
| `unset [-v\|-f] NAME ...` | Remove variables from the shell and the environment, or with `-f` functions. Without either, a `NAME` that is no variable removes the function. |
| `alias [NAME[=text] ...]` | Define an alias, show one (`alias NAME`), or list all. See [how the command word is resolved](language/overview.md#how-the-command-word-is-resolved). |
| `unalias NAME ...` | Remove aliases. |
| `type NAME ...`, `which NAME ...` | Say whether each name is an alias, a function (with its definition), a builtin or a program (and its path). Status 1 if any is not found. |
| `source FILE [ARG ...]`, `. FILE` | Run `FILE` in the current shell, so its definitions and variables stay. A name without a `/` is also looked up in `PATH`. With `ARG`s, those are `$1`, `$2`, ... for the file. `return` ends the file early. |
| `exit [n]` | Exit with status `n` (default: the last status). |
| `eval ARG ...` | Join the arguments and run them as a script in the current shell. |
| `command NAME ...`, `builtin NAME ...` | Run `NAME` without looking at aliases and functions; `builtin` accepts only builtins. `command -p NAME` finds a program where the system keeps its own, whatever `PATH` says. `command -v NAME` prints what would run, `command -V NAME` describes it, both with status 1 when there is nothing. |
| `exec [-a NAME] [-c] [-l] COMMAND ...` | Replace the shell with a program. `-a` gives it another name, `-c` an empty environment, and `-l` makes it a login shell. With only redirections, as in `exec >log 2>&1`, they stay for the rest of the script. Inside `( )` and `$( )`, and on Windows, the program runs and then that shell ends. |
| `local NAME[=value] ...` | Give a variable a value inside a function. Everything a function changes is discarded when it returns, with or without `local`. |
| `readonly [NAME[=value] ...]` | Protect variables. A later change is an error that ends the script. With no arguments, list them. |
| `ulimit [-S\|-H] [-a\|-RESOURCE] [LIMIT]` | Show or set a resource limit: `-c`, `-d`, `-f` (the default), `-l`, `-m`, `-s` and `-v` in kbytes, `-n` open files, `-t` seconds, `-u` processes. `LIMIT` is a number, `unlimited`, `hard` or `soft`. Without `-S` or `-H` both limits are set; inside `( )` only the soft one, which is put back afterwards. Not on Windows. |
| `umask [-S] [-p] [MODE]` | Show or set the mask for the permissions of new files: octal, as in `umask 022`, or what to allow, as in `umask u=rwx,g=rx,o=`. `-S` shows it that way and `-p` as a command. Not on Windows. |
| `complete [OPTIONS] NAME ...`, `complete -p`, `complete -r` | Say what `Tab` offers for the arguments of a command, list the rules or remove them. See [Your own completions](repl.md#your-own-completions). |
| `compgen [OPTIONS] [WORD]` | Print what a rule with these options gives for `WORD`. Status 1 when that is nothing. |
| `compopt [-o\|+o OPTION] [NAME ...]` | Change the options of the rules for `NAME`, or of the completion that is being made. |
| `bind [OPTIONS] [KEYS:ACTION ...]` | Show or change what the keys do at the prompt. See [Changing the keys](repl.md#changing-the-keys). |
| `caller [N]` | Print the line and file that the running function was called from; with a number also the function, for the call `N` further out. Status 1 when there is none. |
| `enable [-n] [-a] [NAME ...]` | Turn builtins off with `-n`, so that the program of that name runs, and on again without. With no names, list those that are on, off (`-n`) or all (`-a`). |
| `logout [N]` | Leave a login shell. In others it is an error. |
| `trap COMMAND EVENT ...`, `trap - EVENT ...`, `trap` | Run `COMMAND` on an event, stop doing so, or list the traps. An event is `EXIT`, a signal by name or number (`trap -l` lists them), `ERR` for a command that fails where `set -e` would end the script, `DEBUG` before every command, or `RETURN` when `source` or the function that set the trap ends (`set -T`: every function). An empty command ignores the signal. A trap runs when the command that was running has finished; a signal also ends `wait`. In a trap `$BASH_COMMAND` is the command that was running. Windows has only `INT` (`Ctrl+C`) and `QUIT` (`Ctrl+Break`). |
| `getopts OPTSTRING NAME [ARG ...]` | Read the next option of `ARG ...` (default `$1 ...`) into `NAME`, its value into `OPTARG`. A `:` after a letter means it takes a value; a leading `:` turns off the messages. Status 1 when the options are done; `OPTIND` is the first argument left. |
| `hash [-t] [NAME ...]` | Status 1 if there is no such command; `-t` prints its path. `ish` looks programs up each time, so there is nothing to forget with `-r`. |
| `times` | The CPU time, user and system, of the shell and then of the programs it ran. |
| `time PIPELINE` | Run it and print the elapsed and CPU time to standard error. CPU time covers programs, not builtins. |
| `true`, `false`, `:` | Return 0, 1 and 0. |
| `shift [n]` | Drop the first `n` (default 1) positional parameters. Status 1 if there are fewer. |

Three aliases exist from the start: `ll` for `files`, `..` for `cd ..` and `...`
for `cd ../..`.

### Options of shopt

| Option | At the start | What it does when it is on |
|---|---|---|
| `autocd` | off | At the prompt, the name of a directory goes there. |
| `dotglob` | off | Patterns match names that start with a dot. |
| `execfail` | off | A script goes on when `exec` cannot run the program. |
| `expand_aliases` | on | Aliases are used. |
| `extglob` | on | Listed for scripts that turn it on: patterns such as `@(a\|b)` always work. |
| `failglob` | off | A pattern without a matching file is an error. |
| `globstar` | on | `**` matches any number of directories. |
| `inherit_errexit` | off | `set -e` holds inside `$( )` too. |
| `nocaseglob` | off | File patterns do not tell upper from lower case. |
| `nocasematch` | off | The same for `case`, `match`, `[[ ]]` and `${NAME/pattern/text}`. |
| `nullglob` | off | A pattern without a matching file gives no word. |
| `shift_verbose` | off | `shift` prints an error when there are too few arguments. |
| `sourcepath` | on | `source NAME` looks in the directories of `PATH` too. |
| `xpg_echo` | off | `echo` interprets escapes without `-e`. |

`shopt` also lists options whose behavior is fixed in `ish`, so that scripts
can set them to what they are: `checkwinsize`, `cmdhist`, `extquote`,
`histappend`, `interactive_comments`, `lastpipe` and `progcomp` are always on;
`cdable_vars`, `cdspell`, `checkhash` and `huponexit` are always off, and
turning one of them on is an error.

## Tests and I/O

### test and [

`test EXPR` and `[ EXPR ]` (the closing `]` is required) set the exit status.

| Arguments | True when |
|---|---|
| one: `STRING` | the string is not empty |
| `-e FILE` | the path exists |
| `-f FILE` | it is a regular file |
| `-d FILE` | it is a directory |
| `-L FILE`, `-h FILE` | it is a symbolic link |
| `-r FILE`, `-w FILE` | it may be read, written |
| `-p FILE`, `-S FILE` | it is a named pipe, a socket |
| `-s FILE` | it exists and is not empty |
| `-x FILE` | any execute permission bit is set |
| `A -nt B`, `A -ot B` | `A` is newer, older than `B` (a missing file is the oldest) |
| `A -ef B` | both names are the same file |
| `-t FD` | descriptor `FD` is a terminal, as in `test -t 1` |
| `-o OPTION` | the option of `set -o` is on |
| `-O FILE`, `-G FILE` | it belongs to you, to your group |
| `-N FILE` | it was changed since it was last read |
| `-b FILE`, `-c FILE` | it is a block or character device |
| `-g FILE`, `-u FILE`, `-k FILE` | its set-group-ID, set-user-ID or sticky bit is set |
| `-z STRING` | the string is empty |
| `-n STRING` | the string is not empty |
| `-v NAME` | the variable is set, also when it is empty |
| `! STRING` | the string is empty |
| `A = B`, `A == B`, `A != B` | string comparison |
| `A '<' B`, `A '>' B` | the order of two strings; quoted, because `<` alone is a redirection (not in `[[ ]]`) |
| `A -eq B`, `-ne`, `-lt`, `-le`, `-gt`, `-ge` | integer comparison |
| `! EXPR...` | a longer expression is false |

`-a` (and), `-o` (or) and `\( \)` combine expressions inside one `test`. An
operator that `test` does not know, or a number that is not one, prints a
message and gives status 2. Combining tests with `&&` and `||` also works:

```ish
if test -f a && test -f b then echo both end
```

### echo, printf, read

| Command | What it does |
|---|---|
| `echo [-n] [-e] ARG ...` | Print the arguments separated by spaces, plus a newline. `-n` omits the newline; `-e` interprets `\n`, `\t`, `\r`, `\\` and `\0`. `-ne` and `-en` work. Options are recognized only before the first other argument. |
| `printf FORMAT [ARG ...]` | Print `FORMAT` with the same escapes as `echo -e`, filling in `%s %b %c %d %i %u %o %x %X %e %f %g %%` with the usual flags, width and precision (`%-5s`, `%03d`, `%.2f`). The format is used again while arguments are left. A missing argument is empty or 0; a bad number gives status 1. `%q` quotes the argument for the shell. `%(FORMAT)T` prints a time in seconds since 1970 as `date` does, as in `printf '%(%Y-%m-%d)T\n' -1`; -1 or nothing is now, -2 is when the shell started. No newline is added. `printf -v NAME FORMAT ...` puts the text into `NAME` instead. |
| `read [OPTION ...] [NAME ...]` | Read one line from standard input. Each `NAME` gets one word, split at spaces and tabs, and the last gets the rest of the line; with no `NAME` the line goes into `REPLY`. A set `IFS` gives the separating characters instead, as in `IFS=: read user rest`. Status 1 at end of file. The options are [below](#options-of-read). |
| `mapfile [-t] [-n COUNT] [-s SKIP] [-u FD] [NAME]`, `readarray` | Read all lines of standard input into the list `NAME` (default `MAPFILE`), as in `ls \| mapfile -t rows`. `-t` removes the line ends, `-n` stops after `COUNT` lines and `-s` leaves out the first ones. |

#### Options of read

| Option | What it does |
|---|---|
| `-a NAME` | Put the words into the list `NAME`. |
| `-d CHAR` | Read up to `CHAR` instead of the end of the line; `-d ''` reads up to a zero byte, so all of a text file. |
| `-e` | Edit the line with the keys of the prompt, when it is typed. `-i TEXT` starts with `TEXT`. |
| `-n COUNT` | Read at most `COUNT` characters. Keys count at once, without `Enter`: `read -n 1 key`. |
| `-N COUNT` | Read exactly `COUNT` characters, also line ends, and do not split them. |
| `-p PROMPT` | Print a prompt first. |
| `-r` | Keep backslashes. They are kept anyway, except after `set -o sh`. |
| `-s` | Do not show what is typed, as for a password. |
| `-t SECONDS` | Give up after that time, which may be `0.5`, with status 142 and what was there. `-t 0` only asks whether there is input. |
| `-u FD` | Read from [descriptor](language/pipelines.md#other-descriptors) `FD`. |

Options can be written together, as in `read -rsn1 key`.

## Job control

| Command | What it does |
|---|---|
| `jobs` | List jobs, running or stopped. |
| `disown [-a] [%id\|PID ...]` | Forget jobs, by default the latest. They go on running. |
| `fg [%id]` | Bring a job to the foreground, resume it if it was stopped, and return its exit status. With no `%id`, the last stopped job, or else the latest. `Ctrl+C` and `Ctrl+Z` reach the job while it has the terminal. |
| `wait [%id\|PID ...]` | Wait until the named jobs, or all of them, have ended. The status is that of the last one named, 0 with no argument, 127 for a job there is none of. `wait -n` waits for whichever job ends next. |
| `suspend [-f]` | Stop the shell itself, as `Ctrl+Z` stops a program, and go back to the shell that started it. A login shell needs `-f`. Not on Windows. |
| `bg [%id]` | Let a stopped job go on in the background. |

## Kernel

`kernel` looks at the kernel of the system `ish` runs on.

| Command | What it does |
|---|---|
| `kernel` or `kernel info` | A table of facts: name, release, architecture and, on Linux and macOS, the build and boot command line. |
| `kernel modules` | The loaded modules (kernel extensions on macOS, drivers on Windows). |
| `kernel params [PATTERN]` | The settings `sysctl` knows, those whose name contains `PATTERN` or matches it as a glob. Not on Windows. |
| `kernel get NAME` | Print one setting, such as `net.ipv4.ip_forward`. |
| `kernel set NAME=VALUE` | Change a setting until the next boot, and print the old value. It needs root and is rated dangerous. `undo` does not reverse it. |
| `kernel log [-n LINES]` | The kernel log (`dmesg`; the System event log on Windows, the last 50 by default). Reading it may need root. |

`info`, `modules` and `params` take `--json` and work with `where` and
`sort-by`, as in `kernel modules | sort-by size`.

## Safety and intent

These are described in [Risk levels, explain and dry run](safety.md),
[Snapshots and undo](snapshots.md) and [The intent bar](intent.md).

| Command | What it does |
|---|---|
| `explain [COMMAND...]` | Plain-English breakdown and risk level. With no argument, explains the previous command line. Nothing runs. |
| `dryrun COMMAND...`, `plan COMMAND...` | Preview the file-system impact. `dryrun ? GOAL` previews what the planner chooses for the goal. |
| `snap [save [LABEL...] \| list \| restore ID \| drop ID \| prune [--days N] [--all] [--dry-run] \| on \| off \| status]` | Snapshots and the automatic-snapshot switch. `create` is a synonym of `save`, `ls` of `list`, `rm` and `delete` of `drop`. With no subcommand, `snap` lists. |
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
| `fc -l [-n] [-r] [FIRST [LAST]]` | List commands of the history, by default the last 16. `FIRST` and `LAST` are numbers, negative numbers counted from the end, or how the command starts. `-n` leaves out the numbers and `-r` turns the order around. |
| `fc [-e EDITOR] [FIRST [LAST]]` | Change commands, by default the last one, in an editor (`$FCEDIT`, `$EDITOR` or `vi`) and run them. |
| `fc -s [OLD=NEW] [COMMAND]` | Run a command of the history again, with `OLD` replaced by `NEW`. |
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
