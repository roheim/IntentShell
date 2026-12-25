# IntentShell features

What `ish` can do, in one place. Each section links to the page with the full
details. For installing and building, start with the [README](README.md).

**Contents:** [Natural language and AI](#natural-language-and-ai) ·
[Safety](#safety) · [Interactive shell](#interactive-shell) ·
[Scripting](#scripting) · [Structured output](#structured-output) ·
[Modules](#modules) · [Hooks](#hooks) · [Connections](#named-connections) ·
[Configuration and logging](#configuration-and-logging) ·
[Platforms](#platforms) · [Limits](#limits)

## Natural language and AI

| Feature | Try it |
|---|---|
| Plan a command from plain English. You see the command, its risk level and an explanation, then choose to run, dry-run, edit or cancel. | `? find rust files larger than 10kb` |
| Plain English is detected without the `?` when the first word is not a command. | `show largest folders` |
| An offline planner covers common tasks (files, disk space, ports, git, processes, archives) with no network. | `? show listening ports` |
| Ask an AI model a question, with piped input if you like. Replies are text and never run. | `cargo build 2>&1 \| ai chat "why does this fail?"` |
| Let the model see your logs, services or connections. The exact text is shown first, secrets removed, and only a yes sends it. | `ai chat --with services,logs "what broke?"` |
| Choose a provider: OpenAI, Anthropic, Gemini, Kimi, DeepSeek, local Ollama, or any OpenAI-compatible server. | `ai setup`, `ai test`, `ai status` |

AI is optional. Without a provider the offline planner is used. A plan runs
only after you confirm it, and never in a script.
More: [the intent bar](docs/src/intent.md), [using AI](docs/src/ai.md).

## Safety

| Feature | Try it |
|---|---|
| Every command is rated SAFE, CAUTION or DANGEROUS, shown as you type. | `rm -rf dist` (type it, don't run it) |
| Explain a command in plain English without running it. | `explain tar -xzvf backup.tar.gz`, `Ctrl+X` |
| Preview which files a command would delete, overwrite or change. | `dryrun rm *.log` |
| Automatic snapshots before `rm`, `mv`, `cp`, `chmod`, `touch`, `mkdir`, `truncate` and output redirection. | `undo`, `tx`, `tx show ID` |
| Manual checkpoints of a directory. | `snap save "before refactor"`, `snap restore ID` |

Risk levels inform; they do not block a command you type yourself. Snapshots
do not cover changes made by other programs such as `sed -i` or `git`, and
each one is capped at 50 MB by default.
More: [risk, explain and dry run](docs/src/safety.md),
[snapshots and undo](docs/src/snapshots.md).

## Interactive shell

- Syntax highlighting while you type, including risky and unknown commands
- Suggestions from history (`Right` accepts) and fuzzy history search (`Ctrl+R`)
- `Tab` completion for commands, files, and subcommands of `git`, `cargo`, `docker` and others
- Multi-line input, and a prompt with the Git branch, snapshot state and last exit status
- Ten color themes (`theme list`, `theme nord`); `NO_COLOR` is respected

More: [the interactive shell](docs/src/repl.md),
[color themes](docs/src/configuration.md#color-themes).

## Scripting

- Pipelines, `&&`, `||`, `;`, redirection, and background jobs (`&`, `jobs`, `fg`)
- Variables, `${VAR:-default}`, `$(...)`, `~`, and globs including `**`
- String operators such as `${#name}`, `${file%.txt}` and `${path/old/new}`
- Lists: `hosts=[web1 web2]`, `for h in $hosts do ... end`, `${hosts[0]}`
- `if`, `match`, `for`, `while`, `break`, `continue`, and functions with named parameters, all closed with `end`
- `try ... catch ... end` for commands that may fail, and `set -e`
- Integer arithmetic with `$((...))`
- No word splitting: a value is always one word, even with spaces in it
- `ish check script.ish` finds mistakes before you run it: unclosed blocks, `bash` habits, tests that are always false, misspelled names

```ish
fn count_logs(dir)
  n=0
  for f in $dir/*.log do
    if test -s "$f" then n=$((n + 1)) end
  end
  echo "$n non-empty logs in $dir"
end

count_logs /var/log
```

More: [language overview](docs/src/language/overview.md),
[writing `.ish` files](docs/src/writing-ish-files.md),
[syntax colors in VS Code](docs/src/editors.md),
[all builtin commands](docs/src/builtins.md).

## Structured output

These print a table, or JSON with `--json`:

| Command | Shows |
|---|---|
| `files` (alias `ll`) | directory contents |
| `procs [FILTER]` | processes |
| `disk` | disk usage |
| `env [FILTER]` | environment variables, with secrets masked |
| `history [QUERY]` | command history |
| `tx`, `snap list` | undo transactions and snapshots |
| `info [NAME]` | system facts: CPU, memory, disks, network, battery, GPU, containers and more |

Any of these tables can be filtered and sorted:
`files | where size > 1mb | sort-by modified`, `procs | where cpu > 20`.
`info memory.used_pct` prints a single value, ready for a script.
More: [structured tables](docs/src/tables.md),
[system info](docs/src/modules.md#system-info).

## Modules

Modules add commands. Nineteen come with the project, each in its own
`ish-module-NAME` package, and none loads until you run `module enable NAME`.

| Module | Command | What it does |
|---|---|---|
| [`apache`](docs/src/apache.md) | `apache` | Apache HTTPD service, virtual hosts, certificates, logs, health |
| [`backup`](docs/src/backup.md) | `backup` | Scheduled file and database backups, with restore tests |
| [`certfw`](docs/src/certfw.md) | `cert`, `fw` | Certificate expiry warnings, open ports, ufw and firewalld rules |
| [`disk`](docs/src/disk.md) | `space` | Find what fills a drive; clean caches and old build output |
| [`docker`](docs/src/docker.md) | `dk` | Docker and Podman containers, logs, shells, cleanup |
| [`git`](docs/src/git.md) | `gx` | Checked commits, sync, undo, cleanup, releases, worktrees |
| [`kubernetes`](docs/src/kubernetes.md) | `kube` | Kubernetes pods, logs, restart reasons, rolling restarts |
| [`math`](docs/src/math.md) | `math`, `calc` | Calculator, statistics, unit conversion, matrices, equations, plots |
| [`mongodb`](docs/src/mongodb.md) | `mdb` | MongoDB service, health, performance, users, backups |
| [`mysql`](docs/src/mysql.md) | `mydb` | The same for MySQL and MariaDB |
| [`netdiag`](docs/src/netdiag.md) | `netdiag` | DNS, open ports, TLS certificate expiry |
| [`nginx`](docs/src/nginx.md) | `ngx` | NGINX service, domains, certificates, logs, security audit |
| [`packages`](docs/src/packages.md) | `pkg` | Search, install, upgrade and remove packages on apt, dnf, pacman and Homebrew |
| [`postgres`](docs/src/postgres.md) | `pgdb` | PostgreSQL service, health, performance, roles, backups |
| [`redis`](docs/src/redis.md) | `redis` | Redis and Valkey service, memory, clients, slow log |
| [`schedule`](docs/src/schedule.md) | `sched` | Cron jobs and systemd timers: list, add, explain, check |
| [`services`](docs/src/services.md) | `svc` | systemd and launchd services: failures, logs, restarts |
| [`ssh`](docs/src/ssh.md) | `sshx` | SSH hosts, keys and saved tunnels |
| [`terraform`](docs/src/terraform.md) | `tf` | Terraform and OpenTofu: short plans, confirmed applies, drift |

Write your own as an `ish` script or a native program; `module new NAME`
creates a starter. More: [modules](docs/src/modules.md),
[installing module packages](docs/src/install.md#module-packages).

## Hooks

Run your own command when something happens in the shell. The events are
`startup`, `prompt`, `preexec`, `postexec`, `chdir` and `exit`, and modules can
define more.

```ish
fn on_cd(from, to)
  echo "now in $to"
end
hook add chdir on_cd
```

More: [the hook system](docs/src/hooks.md).

## Named connections

Save SSH hosts and database servers by name, for yourself or for the whole
machine, then use the name: `conn add postgres.prod`, `conn list`,
`pgdb --conn prod status`, `sshx connect web`. Passwords are never stored in the
connections file; it points to a private file, an environment variable or a
command such as a keychain lookup. With `via = web`, a database is reached
through your SSH server `web`.
Run one command on a whole group of servers and filter the results:
`conn run @web -- uptime | where status != 0`. It lists the servers and asks
before anything that may change them.
More: [named connections](docs/src/connections.md).

## Configuration and logging

- Startup files: `~/.intentshell/config.intentshell` for every run, `~/.ishrc` for interactive shells. `rc` shows what loaded.
- Settings through `INTENTSHELL_*` environment variables.
- A private activity log per user, with secrets redacted where they can be recognized. `INTENTSHELL_LOG=off` turns it off.

More: [configuration](docs/src/configuration.md), [logging](docs/src/logging.md).

## Platforms

- **Linux:** packages for Debian, Ubuntu, Mint, Fedora, RHEL, SUSE and Arch, with an entry in the application menu
- **macOS:** `.dmg` installer and tarball, with an ish app to open the shell from Applications, Spotlight or the Dock
- **Windows:** native on Windows 10 and 11 with an installer and a Start menu shortcut, or inside WSL2. Most server modules are Linux and macOS only.

More: [installing](docs/src/install.md).

## Limits

`ish` is not a drop-in replacement for `sh` or `bash`. It has no
here-documents, subshells or `Ctrl+Z` job suspension, and it writes `case` as
`match` and arrays as `[a b]`.
See [differences from POSIX sh](docs/src/limitations.md).
