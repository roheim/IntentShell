# Risk levels, explain and dry run

The safety layer has four parts that can each be used alone: risk assessment,
`explain`, `dryrun`, and [snapshots with undo](snapshots.md). It **informs and
records; it does not block**. A command you type runs as typed, whatever its
risk level. A risk level asks for confirmation in two places only: the
[intent bar](intent.md), where a dangerous plan needs an explicit `y`, and
[`conn run`](connections.md#one-command-on-many-servers), which acts on other
machines.

## Risk levels

`ish` classifies a command line as SAFE, CAUTION or DANGEROUS. The level
colors the line while you type, labels intent plans and explanations, and
decides whether a planned command needs an explicit `y`.

The classification is a **text heuristic**. It splits the line at `|`, `;`, `&&`
and `||`, and looks at each part for known commands and flags. It does not look
inside functions, scripts or substitutions, and it is not a security boundary.

**DANGEROUS**

- anything run with `sudo`
- a download piped into a shell (`curl ... | sh`, `wget ... | bash`)
- `rm` of `/`, `/*`, `~`, `~/*`, `.` or `..`, and any recursive `rm`
- `chmod 777` or `a+rwx`, `chmod -R`, `chown`
- `dd`, `mkfs`, `fdisk`, `diskutil`, `parted`
- `kill -9` and `kill -KILL`
- `shutdown`, `reboot`, `halt`
- `git reset --hard`, `git clean -f`, and `git push` with `--force`, `-f` or
  `--force-with-lease`

**CAUTION**

- a plain `rm`, `mv`, `cp`, `truncate`, other `chmod` forms
- `kill`, `killall`, `pkill`
- `mkdir`, `touch`, `ln`, `tee`, `tar`, `unzip`, `rsync`
- `git checkout`, `restore`, `rebase`, `merge`, `commit`, `push`, `pull`
- installing, removing, upgrading or updating packages with `brew`, `apt`,
  `apt-get`, `dnf`, `pacman`, `npm`, `cargo`, `pip`, `pip3`
- an output redirection `>` (unless the target is `/dev/null`)

**SAFE** is everything else.

An assessment also lists the reasons and says whether the change is
*undoable*, which is true for the commands that
[automatic snapshots](snapshots.md#what-is-covered) cover.

### Commands on other servers

`conn run ... -- COMMAND` is rated by the command the servers get, and more
strictly, because `undo` cannot help there. Only commands known to just read
(`uptime`, `df`, `cat`, `grep`, `systemctl status`, `docker ps` and the like) are
SAFE. Everything `ish` does not know is CAUTION. The rating also looks inside
`$(...)`, `sh -c '...'` and behind `&`.

In the interactive shell, CAUTION and DANGEROUS list the servers and ask, and
Enter means no. In a script, CAUTION runs and DANGEROUS is refused without
`--yes`. `explain` describes the remote command, and `dryrun` lists the servers.

## Explain

`explain COMMAND...` and `ish --explain COMMAND...` print a plain-English
breakdown without running anything. With no argument, `explain` describes the
previous command line. In the interactive shell, `Ctrl+X` or `Alt+E` explains
the line you are editing.

The output has the risk badge, one block per stage with what the program does
and what each common flag means, how stages connect (`pipes stdout into →`, `if
previous succeeds, runs →`, `if previous fails, runs →`, `then runs →`), what
redirections do, and the safety notes behind the level.

```console
$ ish --explain "sudo tar -xzvf backup.tar.gz > /dev/null"
Explain  ✖ DANGEROUS
  sudo tar -xzvf backup.tar.gz > /dev/null
  ────────────────────────────────────────────────────────
  • sudo — execute the command as root (superuser)
  • tar — create, list, or extract tar archives
      -x → extract files from archive
      -z → filter archive through gzip (.tar.gz / .tgz)
      -v → verbose: list files processed
      -f → specify archive filename
      > /dev/null  → overwrite file with stdout

  Safety Notes:
    • Runs with elevated root privileges (sudo).
    • Creates or modifies files via 'tar'.
```

About eighty common commands are described (file tools, text tools, archives,
network tools, process tools, `git`, `docker`, `cargo`, `npm` and more). Others
show up as "run command or executable".

## Dry run

`dryrun COMMAND...` (alias `plan`) and `ish --dry-run COMMAND...` show what a
command line would do to the file system, without doing it.

| Command | Preview |
|---|---|
| `rm` | files and directories that would go, with item counts and total size |
| `mv`, `cp` | sources and destinations, and whether an existing file would be overwritten |
| `chmod` | the old and new mode of each file |
| `touch`, `mkdir`, `truncate` | what would be created, updated or truncated |
| `>`, `>>`, `&>`, `2>`, `<` | whether the target would be created, overwritten or appended to, and whether an input file exists |
| anything else | `Would execute: command args` |

Pipelines and `&&`/`||` lists are previewed stage by stage. Compound statements
(`if`, `match`, `for`, `while`, `try`, `fn`) are reported as "would execute its body" and not
examined. The risk badge and notes come with every preview.

```console
$ ish --dry-run "mv a exist"
Dry Run  ▲ CAUTION  (no changes made)
  mv a exist
  ────────────────────────────────────────────────────────
  → a → exist [OVERWRITES existing!]

  Risk Notes:
    • Moves or renames files (may overwrite destination).

$ ish --dry-run "rm -r d"
Dry Run  ✖ DANGEROUS  (no changes made)
  rm -r d
  ────────────────────────────────────────────────────────
  − Would DELETE dir: d (2 item(s), 3 B)
  Σ Total impact: 2 item(s), 3 B freed
  ...
```

Variables and globs in the command's words are expanded for the preview, which
is why `dryrun rm *.log` can list the matching files.

> **Command substitutions are executed.** `$(...)` inside the words of a
> previewed command is run to compute the expansion. `dryrun 'echo $(touch
> x)'` creates `x`. Do not preview a line whose substitutions have side effects.
> A plain assignment such as `x=$(cmd)` is not evaluated by the preview.

`dryrun ? GOAL` previews whatever command the [intent planner](intent.md)
proposes for the goal.
