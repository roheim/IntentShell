# The interactive shell

Run `ish` in a terminal to get the interactive shell. It prints a banner with
the version, the active [intent provider](intent.md) and whether
[automatic snapshots](snapshots.md) are on, then reads one command at a time
with its own line editor. The editor uses the terminal directly (termios), so
there is no readline or other library behind it.

## The prompt

```text
~/code/project ⎇ main ↺ ❯
```

From left to right: the working directory (`~` for home), the Git branch if
one is found in this or a parent directory, a `↺` badge while automatic
snapshots are on, and a chevron. After a command that failed, the chevron is
preceded by its exit status, in red (`1 ❯`).

Input that is not finished continues on a `···` line: an open quote, `$(`, `${`
or list, a trailing `\`, `|`, `&&` or `||`, or an `if`, `match`, `for`, `while`,
`try` or `fn` block without its `end`. `Ctrl+C` throws the pending lines away. `ish` ignores `SIGINT` itself, so
`Ctrl+C` at the prompt only cancels the line, while programs you start receive
the signal as usual. While a line runs, `Ctrl+C` ends all of it, loops and
functions included, with status 130.

Finished background jobs are announced before the next prompt:
`✓ [1] done  sleep 5`. After `set -b` they are announced at once, above the line you
are typing.

## Key bindings

| Key | Action |
|---|---|
| `Enter` | Run the line |
| `Ctrl+C` | Cancel the line |
| `Ctrl+D` | Exit on an empty line; otherwise delete the character under the cursor |
| `Ctrl+A`, `Home` | Start of line |
| `Ctrl+E`, `End` | End of line |
| `Ctrl+B`, `Left` | One character left |
| `Ctrl+F`, `Right` | One character right; at the end of the line, accept the suggestion |
| `Alt+B`, `Ctrl+Left` | One word left |
| `Alt+F`, `Ctrl+Right` | One word right |
| `Backspace`, `Delete` | Delete before or under the cursor |
| `Ctrl+W` | Delete the previous word |
| `Ctrl+K` | Delete to the end of the line |
| `Ctrl+U` | Delete to the start of the line |
| `Alt+D`, `Alt+Backspace` | Delete the next or the previous word |
| `Ctrl+Y` | Put back what was deleted last with one of these four or `Ctrl+W` |
| `Ctrl+_` | Undo |
| `Ctrl+T`, `Alt+T` | Swap two characters, or two words |
| `Alt+U`, `Alt+L`, `Alt+C` | Upper case, lower case or a capital for the word |
| `Alt+.` | The last word of the command before; again for older ones |
| `Ctrl+V` | Put in the next key as it is |
| `Ctrl+L` | Clear the screen |
| `Tab` | Complete |
| `Up`, `Down` | History entries that start with what you have typed |
| `Ctrl+P`, `Ctrl+N` | The entry before, and the one after |
| `Ctrl+R` | Fuzzy history search |
| `Ctrl+X`, `Alt+E` | [Explain](safety.md#explain) the current line without running it |

`Alt` keys are sent as an escape prefix. On macOS Terminal and iTerm2, enable
"Use Option as Meta key" for `Alt+B`, `Alt+F` and `Alt+E` to work.

### Changing the keys

`bind` takes the notation and the names of `readline`, so lines for `bash` work.
Put them in [`~/.ishrc`](configuration.md):

```bash
bind '"\C-o": kill-whole-line'          # a key and what it does
bind '"\C-g": "git status\C-m"'         # text that is typed for you
bind -x '"\C-t": READLINE_LINE="$READLINE_LINE | less"'   # a command
bind 'set completion-ignore-case on'
bind -f ~/.inputrc                      # a file with such lines
```

In the keys `\C-` stands for Ctrl, `\M-` for Alt and `\e` for Esc. A command of
`bind -x` finds the line in `$READLINE_LINE` and the cursor in `$READLINE_POINT`,
and can change both. `ish` does not read `~/.inputrc` by itself.

| Option | |
|---|---|
| `-l`, `-p`, `-P` | The names of the actions; with their keys, as `bind` reads them or in words |
| `-s`, `-S`, `-X` | The keys that type text, and those of `-x` |
| `-v`, `-V` | The settings: `completion-ignore-case`, `editing-mode`, `show-all-if-ambiguous` (list the candidates at the first `Tab`) and `bell-style` (`ish` never rings) |
| `-q NAME`, `-u NAME` | Which keys an action has; take them all away |
| `-r KEYS` | The keys do nothing any more |
| `-m KEYMAP` | Which keys are meant: `emacs`, `vi-insert` or `vi-command`. Without it, those in use for typing |

Beyond the names of `readline` there are `accept-suggestion` and `explain-line`. A
key that begins a longer one, as `Ctrl+X` does after you bind `"\C-x\C-e"`, waits
half a second for the rest.

### The keys of vi

`set -o vi` gives the prompt the two modes of `vi`. You start by typing; `Esc` goes to
the commands, and `i`, `a`, `I`, `A` or a change goes back.

| Keys | |
|---|---|
| `h` `l` `w` `b` `e` `W` `B` `E` `0` `^` `$` `\|` `%` `f` `F` `t` `T` `;` `,` | Move. A number in front repeats it |
| `d` `c` `y` and a move, `dd` `cc` `yy` `D` `C` `Y` `x` `X` `s` `S` | Delete, change or copy |
| `p` `P` `r` `R` `~` `u` `U` `.` | Paste, replace, turn the case, undo, repeat |
| `j` `k` `G` `/` `?` `n` `N` | Go through the history, and search in it |
| `v` `#` `=` `\` `_` | Edit the line in `$EDITOR` and run it, keep it as a comment, list or complete, put in the last word of the command before |

The keys with Ctrl from the table above work in both modes. `set -o emacs` goes back.

## History

Every command you run in the interactive shell is appended to
`~/.intentshell/history` as one JSON line holding the time, the command, the
directory and the exit status. A command that repeats the previous one only
updates that entry. The last 5000 entries are kept in memory; the file is only
ever appended to. Scripts and `ish -c` do not write history.

- `history` shows the last 40 entries; `history word` shows the 40 best fuzzy
  matches; `history --json` gives JSON; `history clear` empties the file.
- **Suggestions.** While you type, the most recent entry that starts with your
  text appears dimmed after the cursor. `Right` or `Ctrl+F` accepts it.
- **Up and Down** walk through entries that begin with the text you had typed,
  newest first and without duplicates. `Down` past the newest restores your text.
- **Ctrl+R** opens a list of the best matches. Type to narrow it, press
  `Ctrl+R` again to move down the list, `Enter` to put the selection on the
  line (it does not run until you press `Enter` again), `Esc` to cancel. Matching
  is fuzzy: exact matches first, then entries that start with or contain your
  text, then entries that contain your letters in order, so `gcm` finds
  `git commit -m "fix"`.

### History expansion

After `set -H`, parts of a line that begin with `!` stand for earlier commands, as
in `bash`. The line that comes out is shown and then runs. This is off at the start,
so that `echo hi!!` prints what it says.

| Written | Stands for |
|---|---|
| `!!`, `!-2`, `!12` | The last command, the one before it, number 12 of `history` |
| `!git`, `!?commit?` | The last one that starts with, or contains, this text |
| `!$`, `!^`, `!*`, `!:2`, `!git:1-3` | The last argument of the last command, the first, all of them, the second; some of another command |
| `!!:h`, `:t`, `:r`, `:e` | Of a path: the directory, the name, without the extension, the extension |
| `!!:s/old/new/`, `!!:gs/old/new/`, `^old^new^` | With a replacement, once or everywhere |
| `!!:p`, `!!:q` | Only show it; put it in quotes |

`!` stays as it is in single quotes, after a backslash, and in front of a space or `=`.

## Completion

`Tab` completes the word before the cursor. A single candidate is inserted. With
several, their common prefix is inserted, and if that adds nothing, up to 24
candidates are listed.

| Position | Candidates |
|---|---|
| First word | builtins, aliases, shell functions, executables in `$PATH` (plus files if there are few matches) |
| Second word of `git`, `cargo`, `docker`, `snap`, `ai`, `tx`, `history`, `intentshell` | a built-in list of subcommands |
| Anywhere else | files and directories (directories end in `/`; dot files only when you type the dot) |

### Your own completions

`complete` sets a rule for the arguments of a command. The options are those
of `bash`. Put the rules in [`~/.ishrc`](configuration.md):

```bash
complete -W 'start stop status' service-tool
complete -d mkcd                        # directories only
complete -f -X '!*.pdf' viewer          # only files that match

_deploy() {
    COMPREPLY=($(compgen -W "$(ls servers)" -- "$2"))
}
complete -F _deploy deploy
```

| Option | What is offered |
|---|---|
| `-W WORDS` | These words; variables and `$(...)` in them are replaced each time |
| `-F FUNCTION` | What the function puts into `COMPREPLY`. Its arguments are the command, the word and the word before it. `COMP_WORDS`, `COMP_CWORD`, `COMP_LINE` and `COMP_POINT` have the whole line. Status 124 means that it changed the rules and they should be looked up again |
| `-C COMMAND` | The lines that the command prints; it gets the same arguments |
| `-G PATTERN` | Files that match |
| `-A ACTION` | Names of a kind: `alias` (`-a`), `builtin` (`-b`), `command` (`-c`), `directory` (`-d`), `export` (`-e`), `file` (`-f`), `group` (`-g`), `job` (`-j`), `keyword` (`-k`), `service` (`-s`), `user` (`-u`), `variable` (`-v`), `arrayvar`, `binding`, `disabled`, `enabled`, `function`, `helptopic`, `hostname`, `running`, `setopt`, `shopt`, `signal` or `stopped` |
| `-X PATTERN` | Leaves out what matches, or with `!` in front what does not. `&` is the word |
| `-P TEXT`, `-S TEXT` | Puts text in front of each, or after it |
| `-o OPTION` | `nospace`: no space after it. `filenames`: treat the results as files. `default`, `dirnames`, `bashdefault`: offer files, directories or what `ish` would, if there is nothing. `plusdirs`: directories as well. `nosort`, `noquote`, `fullquote` |
| `-D`, `-E`, `-I` | Instead of a name: for commands without a rule, for an empty line, for the first word |

`complete -p` prints the rules as commands and `complete -r NAME` removes one.
For a file with completion functions written for `bash`, turn on the
[rules of `sh`](language/sh-mode.md) while it is read:
`set -o sh; source FILE; set +o sh`. The functions keep them.

`compgen` takes the same options and prints the result, and `compopt` changes the
options from inside a function.

## Syntax highlighting

The line is colored while you type, so you can see problems before pressing
`Enter`:

| Color | Meaning |
|---|---|
| Magenta | control words (`if`, `for`, `fn`, ...), or a whole line that is an intent or reads like plain English |
| Bold red | `sudo`, `rm`, `dd`, `mkfs`, `shutdown`, `reboot`, and `rm -rf` style flags |
| Bold green | builtins |
| Bright cyan | programs found in `$PATH` |
| Red | a command word that does not exist |
| Yellow | quoted strings and operators (`\| ; & > <`) |
| Cyan | variables and assignments |
| Blue | options (`-l`) |
| Gray | comments |

Colors are used only when output goes to a terminal and `NO_COLOR` is not set. Pick a palette with the `theme` builtin; see [Color themes](configuration.md#color-themes).

## Natural language

If you type something that is not a command and reads like a request, the shell
says so and plans it as an intent:

```console
~ ↺ ❯ show largest folders
✦ 'show' isn't a command — planning as natural language intent…
```

Turn this off with `ai auto off` or `INTENTSHELL_AUTO_INTENT=0`. See
[The intent bar](intent.md) for the exact rule.
