<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/ish-wordmark-dark.svg">
    <img src="assets/logo/ish-wordmark-light.svg" alt="ish" height="120">
  </picture>
</p>

# IntentShell ✦

[![CI](https://github.com/roheim/IntentShell/actions/workflows/ci.yml/badge.svg)](https://github.com/roheim/IntentShell/actions/workflows/ci.yml) [![License: GPL-2.0](https://img.shields.io/badge/license-GPL--2.0-blue.svg)](LICENSE)

**An intent-aware, snapshot-safe, AI-native shell for macOS, Linux and Windows, written in Rust.**

IntentShell combines seamless POSIX/Unix command passthrough with a built-in safety and intent layer: natural-language planning, offline command explanation, dry-run impact previews, automatic content-addressed undo snapshots, structured tables with JSON output, and a responsive interactive REPL.

---

## Key Features

For a shorter overview with links to every guide, see [FEATURES.md](FEATURES.md).

- **Dual-Mode Intent Bar (`? <goal>` + auto-detect)**
  - Run normal commands directly (`ls -la`, `git status`, `cat app.log | grep ERR | wc -l`).
  - Prefix with `?` (or type plain English whose first word is not an existing command, e.g. `show disk usage`) to plan a command, see its risk level and explanation, dry-run it, edit it, or execute it.
  - Works **100% offline** out of the box with a deterministic cross-platform planner for file search, disk usage, ports, git, archives, processes, line counts, and more.
  - Optional planning by a language model; see AI below.

- **AI (`ai chat`, optional)**
  - Ask a question, or ask about piped text: `cargo build 2>&1 | ai chat "why does this fail?"`. `ai chat` alone starts a conversation; replies are only text and never run.
  - It can use your logs, services and connections: `ai chat --with services "is anything broken?"`, or the model asks. You are shown the exact text, with recognized passwords and keys removed, and nothing is sent without a yes. Scripts never send any of it.
  - ChatGPT's models (OpenAI), Claude (Anthropic), Gemini, Kimi, DeepSeek, local Ollama, or any OpenAI-compatible server. Set the provider's key variable (such as `OPENAI_API_KEY`), or run `ai setup` and keep the key in a keychain or private file; then `ai test`. Setup and usage: [docs/src/ai.md](docs/src/ai.md).

- **Built-in Explain Engine (`explain <cmd>` / `Ctrl+X` / `Alt+E`)**
  - Breaks pipelines, redirections, flags, and commands into plain-English stages with risk badges (`SAFE`, `CAUTION`, `DANGEROUS`).
  - Works inline in the REPL (`Ctrl+X` or `Alt+E` explains the current line without running it) and from the CLI (`ish --explain "..."`).

- **Dry-Run Mode (`dryrun <cmd>` / `plan <cmd>`)**
  - Previews exact files, counts, byte totals, overwrites, and permission changes for `rm`, `mv`, `cp`, `chmod`, `touch`, `mkdir`, `truncate`, and `>`/`>>` redirections without touching disk.

- **Transactional Undo & Content-Addressed Snapshots (`snap`, `undo`, `tx`)**
  - Automatically snapshots targeted files before mutating commands (`rm`, `mv`, `cp`, `chmod`, `touch`, `mkdir`, `truncate`, `tee`, `ln`, `sed -i`, `>`/`>>`/`2>`) in `~/.intentshell/store/` using SHA-256 deduplicated blobs.
  - Run `undo` to roll back the latest transaction (or `undo <tx-id>` for a specific one).
  - Create manual directory checkpoints with `snap save "before refactor"`, inspect with `snap list`, and restore with `snap restore <id>`.

- **Structured Table Builtins (with `--json`)**
  - `files [-a] [--json]` (aliased as `ll`)
  - `procs [filter] [--json]`
  - `disk [--json]`
  - `env [filter] [--json]` (automatically masks `KEY`, `TOKEN`, `SECRET`, `PASS`)
  - `tx [show <id>] [--json]`
  - `kernel [modules|params] [--json]`: the running kernel, its modules and settings (also `kernel get`, `kernel set`, `kernel log`)
  - `snap list [--json]`
  - `history [query] [--json]`
  - `theme [list] [--json]`
  - Filter and sort any of them: `files | where size > 1mb | sort-by modified`, `procs | where cpu > 20`

- **Color Themes (`theme`)**
  - Ten built-in themes: `default` (your terminal's own colors), `dracula`, `nord`, `solarized-dark`, `solarized-light`, `gruvbox`, `monokai`, `tokyo-night`, `catppuccin`, `one-dark`.
  - `theme` lists them, `theme NAME` switches, `theme preview NAME` shows a sample. Make it permanent with `INTENTSHELL_THEME=nord` or a `theme nord` line in `~/.intentshell/config.intentshell`.
  - Themes recolor the prompt, syntax highlighting, risk labels, explain output and tables; `NO_COLOR` still disables everything. Uses 24-bit color when `COLORTERM=truecolor`, else the 256-color palette.

- **Modules, Hooks and System Info (`module`, `hook`, `info`)**
  - Modules are `ish` scripts or native programs (run as a separate process, never loaded into the shell), kept in `~/.local/share/ish/modules/` (macOS also `~/Library/Application Support/ish/modules/`, Windows `%LOCALAPPDATA%\ish\modules\`) or system-wide in `/usr/local/share/ish/modules/` (`%ProgramFiles%\ish\modules\`): `module new NAME`, `module load NAME`, `module enable NAME` (load at startup), `module unload NAME`. They run with your privileges like `~/.ishrc`; nothing is downloaded, nothing loads unless enabled, per user (`module enable`, `module load` in your rc) or system-wide (`/etc/ish/modules.enabled`, `/etc/ish/config.intentshell`). See the safety notes in the docs.
  - A bundled `nginx` module (`modules/nginx/`, copy it into a module directory) manages NGINX: `ngx start|stop|restart|status|health`, `ngx add|edit|rm|enable|disable DOMAIN` from static/proxy/redirect/load-balancer templates, Let's Encrypt via certbot, per-domain log summaries, a security audit, rate limiting and IP blocking. Every change is tested with `nginx -t` and rolled back on failure; `--dry-run` previews it. See `docs/src/nginx.md`.
  - A bundled `git` module (`modules/git/`) looks after local repositories with the command `gx`: `gx status` (says what to do next), `gx save` (scans staged changes for secrets, huge files and conflict markers before committing), `gx sync`, `gx undo`/`gx restore` (automatic backup before anything destructive), `gx conflicts`, `gx health`, `gx cleanup`, `gx release`, `gx wt`, `gx repos`. `--dry-run` previews any change. See `docs/src/git.md`.
  - `modules/netdiag/` is a native (Rust) network diagnostics module: `netdiag dns HOST`, `netdiag port HOST 80,443`, `netdiag tls HOST --warn 30` for DNS, open ports and TLS certificate expiry. Build it with `modules/netdiag/build.sh`. See `docs/src/netdiag.md`.
  - `modules/services/` is a native (Rust) module for systemd and launchd: `svc failed`, `svc logs NAME`, `svc restart NAME`, `svc restart --failed`. See `docs/src/services.md`.
  - `modules/apache/` builds `ish-module-apache`, a native module managing Apache HTTPD 2.4 (service, virtual hosts, Let's Encrypt, logs, health check): load it and run `apache help`. See [docs/src/apache.md](docs/src/apache.md).
  - `modules/math/` is a calculator and maths toolbox: `math '2*(3+4)^2'`, variables, statistics (also from a file column), unit/data-size/time/base conversion, percentages, loans and interest, primes and factors, big numbers, matrices, equation solving, derivatives and integrals, and ASCII plots. A native Rust module (`ish-module-math`). See `docs/src/math.md`.
  - `modules/mongodb/` manages MongoDB (command `mdb`): `mdb start|stop|restart|status|check`, `mdb health`, `mdb perf`, `mdb ops|slow|killop`, `mdb repl`, `mdb dbs|colls|indexes`, `mdb users|roles`, `mdb config set` (checked and rolled back), `mdb logs`, `mdb backup|restore`. Passwords never reach a command line, `--json` and `--dry-run` work throughout. See [docs/src/mongodb.md](docs/src/mongodb.md).
  - `modules/redis/` is a native (Rust binary) module for Redis (command `redis`): `redis service start|stop|restart|status`, `redis memory [key K]`, `redis clients [count|kill|kill-idle]`, `redis slow [N|threshold|reset]`, `redis status`, with `--json` throughout. No dependencies. See [docs/src/redis.md](docs/src/redis.md).
  - `modules/backup/` is a native (Rust) module that adds `backup`: scheduled file and database backups (SQLite, PostgreSQL, MySQL, MongoDB, any dump command) with checksums, retention, and restore tests that really restore. See [docs/src/backup.md](docs/src/backup.md).
  - `modules/ssh/` is a native (Rust) module (command `sshx`) for SSH hosts, keys and saved tunnels. See [docs/src/ssh.md](docs/src/ssh.md).
  - `modules/postgres/` (command `pgdb`) and `modules/mysql/` (command `mydb`, MySQL and MariaDB) are native Rust modules, each its own package: service control, `health`, `perf`, `queries`/`locks`/`kill`, `replication`, `sizes`, `indexes`, `users`, `config set` (checked and rolled back), `logs`, `backup`/`restore`. Reads run read-only, passwords never reach a command line, `--json` and `--dry-run` work throughout. See [docs/src/postgres.md](docs/src/postgres.md) and [docs/src/mysql.md](docs/src/mysql.md).
  - `modules/docker/` is a native (Rust) module for Docker and Podman (command `dk`): `dk ps|images|stats`, `dk logs` with `--grep`/`--errors`, `dk sh`, lifecycle, and `dk clean` (a dry run until `--yes`). See [docs/src/docker.md](docs/src/docker.md).
  - `modules/kubernetes/` is a native (Rust) module for Kubernetes on top of `kubectl` (command `kube`): `kube pods [--bad]`, `kube restarts` (which containers restarted and why), `kube logs` by partial pod name or `deploy/NAME` with `--grep`/`--errors`, and `kube restart NAME` (rolling restart; `--dry-run`, `--wait`). See [docs/src/kubernetes.md](docs/src/kubernetes.md).
  - `modules/packages/` (command `pkg`) searches, installs, upgrades and removes packages the same way on apt, dnf, pacman and Homebrew, and shows what it will do before it asks. See [docs/src/packages.md](docs/src/packages.md).
  - `modules/schedule/` (command `sched`) lists, adds and checks cron jobs and systemd timers, and says a schedule in words with its next runs. See [docs/src/schedule.md](docs/src/schedule.md).
  - `modules/disk/` (command `space`) finds what fills a drive and cleans up caches and old build output, only after listing them. See [docs/src/disk.md](docs/src/disk.md).
  - `modules/certfw/` (commands `cert` and `fw`) warns about certificates that expire soon, shows which ports the network can reach, and opens or closes one with ufw or firewalld. See [docs/src/certfw.md](docs/src/certfw.md).
  - `modules/terraform/` (command `tf`) sums up Terraform and OpenTofu plans and applies exactly the plan it showed, after asking; deleting needs the workspace name typed in. See [docs/src/terraform.md](docs/src/terraform.md).
  - Hooks let modules react to the core: `hook add chdir my_fn` (events: `startup`, `prompt`, `preexec`, `postexec`, `chdir`, `exit`).
  - `info` reads system facts (`os`, `cpu`, `memory`, `load`, `uptime`, `procs`, `disk`, and `disks` for every mount, `cpuperf` for per-core and total CPU use, `diskio` for throughput, IOPS and latency, `network`, `thermal`, `battery`, `services`, `updates`, `logins`, `containers`, `gpu`) as a table, `--json`, or one bare value (`info memory.used_pct`); modules add providers with `info register`.

- **Modern Interactive REPL (pure `libc` termios on macOS & Linux)**
  - Live syntax highlighting with risk coloring and intent detection
  - Inline ghost autosuggestions from history (`Right` / `Ctrl+F` to accept)
  - Fuzzy reverse history search (`Ctrl+R`)
  - Context-aware `Tab` completion (builtins, `$PATH`, files, `git`, `cargo`, `docker`, `snap`, `ai`, `tx`), and your own rules with `complete` / `compgen`, as in `bash`
  - Keys that you can change with `bind`, the keys of `vi` (`set -o vi`), and `!!` / `!$` / `^old^new` (`set -H`)
  - Prefix-aware history navigation (`Up`/`Down`), multi-line continuation, and persistent history (`~/.intentshell/history`)

- **Real Scripting Core**
  - Quotes, escapes, `$VAR`, `${VAR:-default}`, `$(...)`, `( ... )` subshells, `{ ...; }` groups, `~`, globs (`*`, `?`, `[...]`, `**`, `@(a|b)`, `!(a)`)
  - String operators: `${#name}`, `${file%.txt}`, `${path##*/}`, `${path/old/new}`
  - Lists: `hosts=[web1 web2]`, `for h in $hosts do ... end`, `${hosts[0]}`, `lines=[$(cmd)]`; or as in `bash`: `a=(x y)`, `"${a[@]}"`, `a[1]=z`, `declare -A`, `declare -n`
  - Pipelines (`|`), chains (`&&`, `||`, `;`), redirections (`>`, `>>`, `<`, `2>`, `2>>`, `2>&1`, `>&2`, `&>`, `&>>`, `>|`, `<>`, `3>file`, `>&3`, `exec 3>&-`), job control (`&`, `Ctrl+Z`, `jobs`, `fg`, `bg`, `wait`)
  - Control flow: `if ... then ... elif ... else ... end`, `match $f *.jpg, *.png then ... else ... end`, `for x in ... do ... end`, `while ... do ... end`, `fn name(a, b) ... end`, `return`; also `name() { ... }`, `case ... esac`, `[[ ... ]]`, `:` and `x+=text` as in `sh`
  - `IFS` for `read`, `set -f`, `ulimit`, `disown` and process substitution `<(cmd)` `>(cmd)`
  - Error handling: `try ... catch ... end`, and `set -e` for a whole script
  - Functions and blocks work in pipes and redirections: `cat hosts | while read h do ... end`, `report > out.txt`
  - `x=$(cmd)` keeps the status of `cmd`; `"$@"` passes arguments on one by one
  - Arithmetic: `$((x + 1))` supports `+ - * / %`, comparisons, `&& ||`, bit ops, shifts, `?:`, parentheses, hex literals and decimal numbers (`1.5`); `((n > 3))` is a condition and `for ((i=0; i<3; i++))` a loop
  - From `bash`: `declare`, `let`, `mapfile`, `select`, `pushd`, `popd`, `times`, `suspend`, `wait -n`, `trap` for all signals, `ERR` and `DEBUG`
  - Regular expressions: `[[ $tag =~ ^v([0-9]+) ]]`, with the matches in `BASH_REMATCH`
  - How to write `.ish` scripts: [docs/src/writing-ish-files.md](docs/src/writing-ish-files.md)
  - Syntax colors for `.ish` files in VS Code: [docs/src/editors.md](docs/src/editors.md)
  - Loop control: `break` and `continue` inside `for` / `while`; `$?` holds the last exit status

---

## Build & Run

```bash
cargo build --release
./target/release/ish
```

Or use the launcher for your platform, which builds `ish` if it is missing or out of date and then starts it (arguments are passed through): `./start-linux.sh`, `./start-macos.sh`, or `./start-windows.sh` from Git Bash/MSYS2.

### CLI Usage

```bash
ish                           # Start interactive shell
ish -c "files --json"         # Execute a command string
ish script.ish                # Execute an IntentShell script
ish --explain "rm -rf dist"   # Explain a command without running it
ish --dry-run "rm *.log"      # Preview impact without touching disk
ish check deploy.ish          # Find mistakes in a script without running it
ish --version                 # Show version
```

### Build all targets

```bash
./build.sh                  # macOS tarball + Fedora, RHEL, SLES RPMs + a .deb + an Arch package (skips what this machine can't build)
./build.sh macos --universal  # arm64 + x86_64 binary
./build.sh fedora rhel      # just some targets; ./build.sh --list shows what is available
./build-macos.sh              # shortcut: macOS .dmg installer + tarball + module packages (.tar.gz, .pkg, .dmg) + one .dmg with ish and all modules (options pass through, e.g. --universal)
./build-linux.sh              # shortcut: deb, RPMs, Arch and the Linux module packages (needs docker)
./clean.sh                    # delete build output, asking per category; ./clean.sh --dry-run only lists it
```

Artifacts go to `dist/`. The macOS `.dmg` holds an installer package (`ish` in `/usr/local/bin`, the **ish** app in Applications that opens it in a terminal window, man pages, docs). The macOS tarball contains `ish`, `ish.app`, the license, the README and `man/man{1,5,7}/`; copy the pages into a directory on your `MANPATH` (for example `/usr/local/share/man`) to use `man ish`. macOS builds natively and needs Rust; the RPM, deb and Arch targets need Docker and a committed tree.

### Publishing releases (`push.sh`)

Sandboxed Claude sessions can push `claude/*` branches but not `master` or tags. Run `push.sh` from your own checkout to publish them:

```bash
./push.sh --dry-run --merge-all --tag   # preview: pending branches, merge/conflict check, git push --dry-run
./push.sh --merge claude/some-branch    # merge one branch into master, then confirm and push
./push.sh --merge-all --tag             # merge every pending claude/* branch, tag v<Cargo version>, push
./push.sh                               # just push master and any new tags
```

It fetches, lists pending `claude/*` branches, fast-forwards or merge-commits the ones you name (a conflict rolls the merge back), shows what will be pushed, and asks before pushing. Options: `--yes` skips the prompt, `--no-tags` skips tags, `--remote`/`--main` change `origin`/`master`. It never force-pushes or moves an existing tag, and aborts on a dirty tree, when not on `master`, or when local and remote `master` have diverged.

### Windows

IntentShell runs natively on Windows 10 and 11 (Windows Terminal recommended) and unchanged inside WSL2.

**Native:** download the `ish-<version>-windows-x86_64.zip` build (or build it yourself, see below), unzip it, and double-click `install.cmd`. It needs no administrator rights: it installs `ish` for you alone, adds an **ish** shortcut to the Start menu and puts `ish` on your `PATH`.

```powershell
.\build-windows.ps1            # needs Rust; writes dist\windows\ish-<version>-windows-<arch>.zip
ish                            # interactive shell
ish -c "files --json"          # one command
```

What works natively: the language, pipelines and redirection, all builtins (including `files`, `procs`, `disk`, `env`, snapshots and `undo`), `explain`, `dry-run` and the safety layer, which also understands Windows commands (`del /s`, `rd /s /q`, `Remove-Item -Recurse`, `robocopy /mir`, `icacls`, `reg delete`, `iwr ... | iex`, ...). The offline intent planner works; live LLM providers use `curl.exe`, which ships with Windows 10 1803 and later.

What differs: there are no Unix tools unless you install them (`ls`, `cat`, `grep` ... come with Git for Windows or MSYS2, or use the IntentShell builtins and PowerShell/cmd programs). Unix permission bits do not exist (only the read-only attribute is saved and restored by snapshots), and symlink creation needs Developer Mode or an elevated prompt. On Windows a backslash is a path separator, so `cd C:\Users\me` works; it only escapes characters that are special to the shell (space, quotes, `$`, `|`, `*`, ...), and globs use `/`. Native Windows support is new: please report problems.

**WSL2:** install a distribution (`wsl --install -d Ubuntu`) and follow the Linux instructions, keeping projects on the Linux filesystem (`~/`) rather than `/mnt/c`.

### Install from RPM (Fedora 44, RHEL-family, SUSE)

```bash
packaging/rpm/build-rpm.sh fedora   # or rhel, sles, rhel:8, sles:tumbleweed, all (no argument: menu)
sudo dnf install dist/rpm/fedora-44/rpms/intentshell-*.x86_64.rpm   # zypper in on SUSE
```

The RPM also installs the man pages (`man ish`). See [`packaging/rpm/README.md`](packaging/rpm/README.md) for details.

### Install from .deb (Debian, Ubuntu, Linux Mint)

```bash
./build.sh deb                         # or: packaging/deb/build-deb.sh --target compat
sudo apt install ./dist/deb/compat/debs/intentshell_*_amd64.deb
```

One package covers Debian 12+, Ubuntu 22.04+, Linux Mint 21+ and LMDE, and installs the man pages. See
[`packaging/deb/README.md`](packaging/deb/README.md) for details.

### Install on Arch Linux (and Manjaro, EndeavourOS)

```bash
./build.sh arch                        # or: packaging/arch/build-arch.sh
sudo pacman -U dist/arch/pkgs/intentshell-*.pkg.tar.zst
```

Built in an `archlinux` container with `makepkg`; installs the man pages and registers the shell in `/etc/shells`. See
[`packaging/arch/README.md`](packaging/arch/README.md) for details.

### Install a module package

Each of the nineteen modules (`apache`, `backup`, `certfw`, `disk`, `docker`, `git`, `kubernetes`, `math`, `mongodb`, `mysql`, `netdiag`, `nginx`, `packages`, `postgres`, `redis`, `schedule`, `services`, `ssh`, `terraform`) is packaged separately as `ish-module-<name>`, so you only install the ones you want:

```bash
./build.sh modules                    # deb, rpm, arch and macOS packages for every module -> dist/modules/
sudo apt install ./dist/modules/deb/ish-module-nginx_*.deb    # or dnf/zypper/pacman -U, or sudo tar -xzf ...-macos-*.tar.gz -C /usr/local
```

On a Mac each module also comes as a `.dmg` with an installer in it, and `./build.sh macos-bundle` makes one `.dmg` that installs `ish` and all the modules together (`dist/macos/ish-with-modules-<version>-macos-<arch>.dmg`; **Customize** in the installer leaves modules out).

The packages depend on `intentshell`, install into the system module directory and do not enable anything; run `module enable nginx` in ish. A new directory under `modules/` is picked up automatically. See [`packaging/modules/README.md`](packaging/modules/README.md).

### Documentation

- **Web docs** (mdBook sources in [`docs/`](docs/src/SUMMARY.md), published to GitHub Pages by the `Docs` workflow): install, getting started, the language, builtins, configuration, safety and snapshots, modules and hooks (with a page for each bundled module), and building from source. Build them with `mdbook build docs` (output in `docs/book/`) or read the Markdown directly.
- **Man pages** (in [`man/`](man/)): `ish(1)`, `ish-config(5)`, and `ish-language(7)`, `ish-builtins(7)`, `ish-safety(7)`, `ish-intent(7)`, `ish-repl(7)`, `ish-modules(7)`. The RPM, the .deb, the Arch package and the macOS tarball install them; to read one straight from a checkout, run `man ./man/ish.1`.
- **For contributors and AI agents:** [`AGENTS.md`](AGENTS.md), the [developer guide](docs/src/development.md) and the [hook system reference](docs/src/hooks.md).
- `docs/check-docs.sh` checks that the docs still match the code (builtins, environment variables, version, packaging).
- **Project policies:** [`CONTRIBUTING.md`](CONTRIBUTING.md), [`SECURITY.md`](SECURITY.md) (report vulnerabilities privately), [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md). Issue and pull request templates live in `.github/`.

### Logging

Each user's commands and sessions are logged to their own `~/.intentshell/logs/ish.log` (readable only by them, secrets redacted on a best-effort basis; `INTENTSHELL_LOG=off` disables it). If `logrotate` is installed, `ish` rotates the log with it (over 1 MB, five kept). The Linux packages depend on `logrotate`; on macOS the `.pkg` installer and `start-macos.sh` run `brew install logrotate` and `brew services start logrotate`. Details: [logging](docs/src/logging.md).

### Startup files

| File | Runs for |
|---|---|
| `~/.intentshellrc` (older name), then `~/.intentshell/config.intentshell` | every run, including `-c` and scripts |
| `/etc/profile`, then `~/.ish_profile` or else `~/.profile` | interactive login shells |
| `~/.ishrc` (or `~/.config/ish/ishrc`) | interactive shells |

`ish --sh` (or `set -o sh` in a script) follows `sh` for word splitting, patterns in variables and function variables: [running sh scripts](docs/src/language/sh-mode.md). `ish --norc` reads none of them, `ish --rcfile FILE` uses `FILE` instead of `~/.ishrc`, and the `rc` builtin shows which ones loaded. Details: [configuration](docs/src/configuration.md#startup-files).

### Named connections

Keep any number of SSH hosts and database servers by name, in `/etc/ish/connections.conf` (system-wide) and `~/.intentshell/connections.conf` (yours):

```ini
[postgres.prod]
host = db.example.com
user = david
password_command = security find-generic-password -s shop-db -w
```

Then `pgdb --conn prod status`, `sshx connect NAME` and `conn list`. Add `via = NAME` to reach a database through one of your SSH servers. Run one command on a group of SSH servers with `conn run @web -- uptime | where status != 0`; it asks before anything that may change them. Passwords are never written in the file. Details: [named connections](docs/src/connections.md).

### AI provider

`~/.intentshell/ai.conf` (written by `ai setup PROVIDER`) sets the provider, models, endpoint, timeout and where to find the key. `ai status` shows what is in use. Details: [using AI](docs/src/ai.md).

### Environment Variables

| Variable | Description | Default |
|---|---|---|
| `INTENTSHELL_HOME` | Directory for history, snapshots, and `config.intentshell` | `~/.intentshell` |
| `INTENTSHELL_AUTO_SNAP` | Enable automatic pre-mutation snapshots (`0`/`off` to disable) | `1` (ON) |
| `INTENTSHELL_SNAP_MAX_MB` | Size cap per auto-snapshot transaction (in MB) | `50` |
| `INTENTSHELL_AUTO_INTENT` | Auto-plan natural language when first word isn't a command | `1` (ON) |
| `INTENTSHELL_LLM_PROVIDER` | `auto`, `openai`, `anthropic`, `gemini`, `kimi`, `deepseek`, `ollama`, or `offline` | `auto` |
| `INTENTSHELL_LLM_MODEL` | Override model name for the active LLM provider | provider default |
| `INTENTSHELL_LLM_URL` | Custom OpenAI-compatible chat completions endpoint | unset |
| `INTENTSHELL_THEME` | Color theme name (see `theme list`) | `default` |
| `INTENTSHELL_MODULE_PATH` | Extra directories searched for modules | unset |
| `INTENTSHELL_INFO_SAMPLE_MS` | Sampling interval of the rate-based `info` providers (`cpuperf`, `diskio`, `network`), 20 to 5000 | `250` |
| `INTENTSHELL_MODULES` | `0`/`off` skips auto-loading enabled modules | `1` (ON) |
| `INTENTSHELL_LOG` | `0`/`off` turns off the activity log | `1` (ON) |
| `NO_COLOR` | Disable ANSI colors | unset |

### REPL Keybindings

| Shortcut | Action |
|---|---|
| `Tab` | Context-aware completion |
| `Right` / `Ctrl+F` | Move right / accept ghost autosuggestion |
| `Ctrl+R` | Interactive fuzzy history search |
| `Ctrl+X` / `Alt+E` | Explain current command line without executing |
| `Up` / `Down` | Prefix-aware history navigation |
| `Ctrl+A` / `Ctrl+E` | Jump to start / end of line |
| `Ctrl+W` / `K` / `U` | Delete previous word / to end / to start |
| `Ctrl+L` | Clear screen |
| `Ctrl+C` / `Ctrl+D` | Cancel line / exit on empty line |

---

## Testing

```bash
cargo test                      # unit, integration and module tests (stubs and fakes, no services needed)
docs/check-docs.sh              # docs vs code consistency
INTENTSHELL_HOME=$(mktemp -d) target/release/ish tests/features.ish   # end-to-end feature script
(cd editors/vscode && npm ci && npm test)   # VS Code syntax colors (needs Node 20+)
```

CI builds and tests on Ubuntu, macOS and Windows for every pull request, runs CodeQL and an advisory clippy/rustfmt job, and a pushed `v*` tag builds release assets (tarballs, macOS `.dmg` files for `ish` and the modules, Windows zip, `.deb`, the VS Code extension, `SHA256SUMS`). `tests/mongodb-container.sh` runs the mongodb module against a real server in Docker.
