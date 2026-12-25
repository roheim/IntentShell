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
`✓ [1] done  sleep 5`.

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
| `Ctrl+L` | Clear the screen |
| `Tab` | Complete |
| `Up`, `Down` | History entries that start with what you have typed |
| `Ctrl+R` | Fuzzy history search |
| `Ctrl+X`, `Alt+E` | [Explain](safety.md#explain) the current line without running it |

`Alt` keys are sent as an escape prefix. On macOS Terminal and iTerm2, enable
"Use Option as Meta key" for `Alt+B`, `Alt+F` and `Alt+E` to work.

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

## Completion

`Tab` completes the word before the cursor. A single candidate is inserted. With
several, their common prefix is inserted, and if that adds nothing, up to 24
candidates are listed.

| Position | Candidates |
|---|---|
| First word | builtins, aliases, shell functions, executables in `$PATH` (plus files if there are few matches) |
| Second word of `git`, `cargo`, `docker`, `snap`, `ai`, `tx`, `history`, `intentshell` | a built-in list of subcommands |
| Anywhere else | files and directories (directories end in `/`; dot files only when you type the dot) |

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
