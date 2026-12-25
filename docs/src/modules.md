# Modules, hooks and system info

Three builtins let you extend `ish` without changing its source:

- `module` installs and loads **modules**, which are `ish` scripts or
  [native programs](#native-binary-modules).
- `hook` attaches commands to **events** the shell fires: before each prompt,
  after `cd`, and so on.
- `info` reads **system facts** (CPU, memory, load, uptime, processes, disk, OS)
  from built-in providers, and from providers that modules add.

A module combines the three: it defines functions, hooks them to events, and can
publish its own `info` provider.

## Modules

A script module is an ordinary `ish` script, stored as either a single file or a
directory with a `module.ish` in it, so it can ship other files:

```text
modules/
  hello.ish              # a single file
  sysbar/module.ish      # or a directory
```

`ish` looks for modules in these places, first match wins, so a per-user module
shadows a system-wide one of the same name:

| | Per user | System-wide |
|---|---|---|
| Linux | `$XDG_DATA_HOME/ish/modules/` (default `~/.local/share/ish/modules/`) | `/usr/local/share/ish/modules/`, `/usr/lib/ish/modules/` |
| macOS | `~/.local/share/ish/modules/` (or `$XDG_DATA_HOME/ish/modules/`), `~/Library/Application Support/ish/modules/` | `/usr/local/share/ish/modules/`, `/Library/Application Support/ish/modules/` |
| Windows | `%LOCALAPPDATA%\ish\modules\` | `%ProgramFiles%\ish\modules\`, `%ProgramData%\ish\modules\` |

Modules that ship with the project are available as separate packages,
`ish-module-<name>`, that install into the system-wide directory without enabling
anything (see [Building](building.md#module-packages)).

Between the two come `$INTENTSHELL_HOME/modules` (by default
`~/.intentshell/modules`) and any directories in `INTENTSHELL_MODULE_PATH`
(colon-separated, or semicolon-separated on Windows). `module path` prints the
list in search order, and `module new` writes into the first per-user directory.

```console
$ module new sysbar        # writes a commented template
$ module list              # installed modules and whether each is enabled/loaded
$ module load sysbar       # run it in this shell now
$ module info sysbar       # file, functions, aliases, hooks and providers it added
$ module unload sysbar     # take all of that out again
$ module reload sysbar     # unload + load, after editing the file
$ module enable sysbar     # load it at every startup
$ module disable sysbar
$ module load ./scratch.ish   # an explicit path also works
```

A leading comment block can describe the module; `module list` shows it:

```ish
# description: Show load and memory in the prompt
# version: 0.2.0
```

While the file runs, `$MODULE_NAME` and `$MODULE_DIR` (the directory it lives in)
are set; they are removed afterwards, so a function that needs the directory
later should copy it first: `DIR="$MODULE_DIR"`.

### What unloading removes

`module unload` removes the functions and aliases the module defined, the hooks
it registered, and the `info` providers it registered. Plain variables and
exported environment variables it set stay, like any other shell state.

### Loading at startup

Modules are located in the shared areas above but loaded from configuration, per
user or for the whole machine:

- **Per user:** `module enable NAME` records the name in
  `$INTENTSHELL_HOME/modules.enabled`. Or write `module load NAME` in
  `~/.intentshell/config.intentshell` or `~/.ishrc`.
- **System-wide:** an administrator lists names, one per line, in
  `/etc/ish/modules.enabled` (`%ProgramData%\ish\modules.enabled` on Windows),
  or writes `module load NAME` in `/etc/ish/config.intentshell`
  (`%ProgramData%\ish\config.intentshell`). These apply to every user and run
  first.

Enabled modules load right after the user's `config.intentshell` and before
`~/.ishrc`, system-wide ones first, so your rc file can use them and override
them. `--norc` skips them, as it skips the other startup files, and
`INTENTSHELL_MODULES=0` turns module auto-loading off for a single run (the way
to opt out of a system-wide module). `module disable` edits only your own list.
The `rc` builtin lists them with kind `module`.

### How modules are loaded, and what that means for safety

A module is **code that runs inside your shell with your privileges**, exactly
like `~/.ishrc`. Install only modules you would be willing to put in your rc
file. The design keeps the trust surface small:

- Script modules are evaluated by the same interpreter as everything else.
  [Native modules](#native-binary-modules) are separate programs. There is **no
  native plugin loading** (no `dlopen`, no shared libraries), so no module code
  runs inside the shell process except as `ish` script.
- **No fetching.** `ish` never downloads a module. You copy files into the
  module directory yourself.
- **No implicit search of the current directory.** Names resolve only inside
  the module directories; a file in your working directory is loaded only if
  you give its path explicitly.
- **Nothing auto-loads unless someone enabled it.** Copying a file into a
  module directory does not run it. Enabling system-wide needs write access to
  `/etc/ish`, so it is an administrator's decision.
- On Unix, a module file that is writable by group or others is **refused at
  startup** and produces a warning when loaded by hand, because someone else
  could change what runs.
- Module names are limited to letters, digits, `-`, `_` and `.`, so a name can
  not climb out of the module directory.
- Commands a script module runs go through the normal executor, so automatic
  snapshots, `undo` and the usual risk assessment still apply. What a native
  module does inside its own process is not snapshotted.

This is a convention, not a sandbox: a module can do anything you can. If you do
not trust a module's author, read it first (`module info NAME` shows the file);
for a native module, read its source and build it yourself.

## Hooks

The full reference, including how to add a core event, is [The hook system](hooks.md).

```console
$ hook events                     # the events the core fires
$ hook add chdir my_on_cd         # run my_on_cd after every cd
$ hook list                       # what is registered, and by which module
$ hook rm chdir my_on_cd
$ hook run custom:refresh a b     # fire an event by hand
```

A hook is a function (or any command). The shell runs it with the event's
arguments as `$1`, `$2`, ... and sets `$HOOK_EVENT`. Hooks for one event run in
the order they were added; adding the same command twice does nothing.

| Event | Fires | Arguments |
|---|---|---|
| `startup` | after the startup files and modules loaded, in every run | none |
| `prompt` | before each interactive prompt | none |
| `preexec` | before an interactive command line runs | `$1` the line |
| `postexec` | after it ran | `$1` the line, `$2` its exit status |
| `chdir` | after `cd` succeeded | `$1` old directory, `$2` new directory |
| `exit` | when the shell is about to exit | `$1` the exit status |

`preexec`, `postexec` and `prompt` fire only in the interactive shell. Modules
can define their own events, which must be namespaced with a colon
(`mymod:refreshed`) so that a typo in a core event name is an error instead of a
hook that never fires.

Hooks are safe to leave installed. A hook that fails prints a warning and the
rest still run, a hook cannot trigger other hooks, and `$?` is the same after a
hook as before it.

Functions get their own copy of the shell's variables, so a plain assignment
inside a hook is lost when it returns. To publish a value, use `export`. For
example, `PROMPT_EXTRA`, when set and not empty, is shown in the prompt after
the git branch:

```ish
fn load_prompt()
  export PROMPT_EXTRA="load $(info load.load1)"
end
hook add prompt load_prompt
```

Hooks that print will print into your terminal, between the prompt and your
input; keep `prompt` hooks quiet.

### Events fired by bundled modules

Besides the core events, a module can fire its own namespaced events with
`hook run NS:EVENT ARGS...`; nothing in the core has to change for that. The
bundled `mongodb` module fires `mdb:started`, `mdb:stopped`, `mdb:restarted`,
`mdb:config`, `mdb:killop`, `mdb:profile`, `mdb:backup` and `mdb:restore` after
a real change (see [the mongodb module](mongodb.md#hook-events)). Events with
no hook registered cost nothing and print nothing.

## System info

```console
$ info                    # list providers
$ info memory             # a table of facts
$ info memory --json      # the same as JSON (numbers stay numbers)
$ info memory.used_pct    # one bare value, for scripts: 23.4
$ info all --json         # every provider
```

| Provider | Keys |
|---|---|
| `os` | `family`, `arch`, `hostname`, `name`, `kernel` |
| `cpu` | `count`, `model`, `load_pct` |
| `memory` | `total_bytes`, `available_bytes`, `used_bytes`, `used_pct`, `swap_total_bytes`, `swap_used_bytes` |
| `load` | `load1`, `load5`, `load15` (Linux and macOS) |
| `uptime` | `seconds`, `human` |
| `procs` | `count`, `top_cpu_command`, `top_cpu_pid`, `top_cpu_pct` |
| `disk` | `mount`, `filesystem`, `size`, `used`, `avail`, `use_pct`, `count` (the root file system) |
| `disks` | `count`, `total_bytes`, `used_bytes`, `avail_bytes`, `used_pct`, then per mount `mountN_path`, `mountN_filesystem`, `mountN_size_bytes`, `mountN_used_bytes`, `mountN_avail_bytes`, `mountN_used_pct` |
| `cpuperf` | `util_pct` (all cores), `cpuN_pct` per core, `sample_ms`, `freq_mhz`, `max_freq_mhz`; macOS also `physical_cores` |
| `diskio` | `read_bytes_per_sec`, `write_bytes_per_sec`, `total_bytes_per_sec`, `read_iops`, `write_iops`, `iops`, `read_latency_ms`, `write_latency_ms`, `busy_pct`, `devices`, `DEV_read_bytes_per_sec`, `DEV_write_bytes_per_sec`, `DEV_busy_pct`; macOS reports only `total_bytes_per_sec` and `iops` |
| `network` | `interfaces`, `rx_bytes`, `tx_bytes`, `rx_bytes_per_sec`, `tx_bytes_per_sec`, `errors`, `names`, `listening_ports`, `listening_port_list`, per interface `IF_rx_bytes`, `IF_tx_bytes`, `IF_addr` |
| `thermal` | `max_temp_c`, `sensors`, `fans`, per sensor `CHIP_LABEL_c`, per fan `CHIP_fanN_rpm`; macOS: `cpu_speed_limit_pct`, `throttled` |
| `battery` | `present`, `percent`, `status`, `ac_online`, `health_pct`, `cycle_count`, `power_watts`, `time_remaining` (as far as the platform reports them) |
| `services` | `manager`, `failed_count`, `failed` (first 20 names), `state` (systemd), `total` (launchd, Windows) |
| `updates` | `manager`, `pending_count`, `security_count`, `reboot_required` |
| `logins` | `sessions`, `unique_users`, `users`, `failed_count` (when `lastb` is readable) |
| `containers` | `runtime`, `total`, `running`, `cpu_pct`, per running container `cN_name`, `cN_image`, `cN_cpu_pct`, `cN_mem_bytes` |
| `gpu` | `count`, per GPU `gpuN_name`, `gpuN_util_pct`, `gpuN_mem_used_bytes`, `gpuN_mem_total_bytes`, `gpuN_temp_c` |

Keys ending in `_bytes` are byte counts, shown in the table as `15.7 GB` but
returned raw by `info NAME.KEY` and `--json`. Keys ending in `_pct` are
percentages without the `%`; `_per_sec` keys are rates (shown as `1.2 MB/s`) and `_c` keys are degrees Celsius. `procs` and `disk` are the data behind the
`procs` and `disk` tables; use those for the full listing.

The rate keys (`cpuperf`, `diskio`, `network`) are measured: the kernel
counters are read twice, `INTENTSHELL_INFO_SAMPLE_MS` apart (default 250,
limit 20 to 5000), and the difference becomes the rate. `info cpuperf` therefore
takes about a quarter of a second, and `info all` adds the samples up.
`cpuperf` reports every core (`cpu0_pct`, `cpu1_pct`, ...) and the total
(`util_pct`):

```console
$ info cpuperf.util_pct   # all cores together
$ info cpuperf.cpu3_pct   # one core
$ info diskio --json      # throughput, IOPS and latency, per device too
```

Providers that need a tool or hardware that is not there (`containers` without
Docker or Podman, `gpu` without a GPU, `thermal` in most VMs) return an error,
which `info all` prints and skips. On macOS `thermal` cannot read temperatures
or fans without `sudo`, so it reports thermal throttling instead, and `diskio` has no read/write split. On Windows `thermal`
needs administrator rights, `updates` reports only `reboot_required`, and
`logins` has no failed-login count. `updates` reads the package manager's local
cache and never touches the network, so the count is as fresh as the last
`apt update` or `dnf makecache`. `logins.failed_count` needs read access to
`/var/log/btmp`.

Where the data comes from: `/proc` on Linux; `sysctl` and `vm_stat` on macOS;
PowerShell (`Get-CimInstance`) on Windows. A fact the platform cannot supply is
omitted, and `load` reports an error on Windows. Windows swap figures are not
reported.

### Adding a provider

A provider is a function that prints `key=value` lines. Register it by name:

```ish
fn battery_facts()
  echo "percent=87"
  echo "state=charging"
end
info register battery battery_facts
```

```console
$ info battery.percent
87
```

Provider names are lowercase letters, digits, `-` and `_`, and cannot replace a
built-in. `info unregister NAME` removes one; unloading its module does too.
The function runs each time the provider is queried, so keep it quick.

## A complete example

```ish
# ~/.local/share/ish/modules/sysbar/module.ish
# description: Show load and free memory in the prompt
# version: 0.1.0

fn sysbar_update()
  load=$(info load.load1)
  mem=$(info memory.used_pct)
  export PROMPT_EXTRA="load $load mem $mem%"
end

hook add prompt sysbar_update
```

```console
$ module enable sysbar
```

From the next start, the prompt reads like `~/src ⎇ main load 0.21 mem 23.4% ❯`.
`module unload sysbar` removes the hook (the last `PROMPT_EXTRA` value stays
until you `unset PROMPT_EXTRA`).

## Writing a module that does real work

The bundled `nginx`, `apache` and `mongodb` modules each carry an `ish` script
inside a native program. What they learned the hard way, for the next author of
a script module:

- Ship helper files next to `module.ish` and copy `$MODULE_DIR` into a variable
  while the module loads (`DIR="$MODULE_DIR"`); it is unset afterwards. The
  `mongodb` module keeps its database half in `mdb.js` (run by `mongosh`) and
  its dump wrapper in `dump.sh`, so the shell script stays small and the
  JavaScript can be tested on its own. Packages copy the whole directory.
- Keep secrets out of command lines: pass them through the environment, or a
  private temporary file that is removed on exit, never as an argument.
- `env`, `export` and `test` are builtins here. `env` prints the environment
  (use `sh -c 'VAR=$1 ... ' _ value` to run a command with variables), `export
  NAME=` with an empty value lists the variables (quote it: `export
  NAME="$(cmd)"`), and `test` has no `-r` or `-w` (ask `sh -c 'test -r "$1"' _
  FILE`).
- Functions can be piped and redirected, and `x=$(cmd)` keeps the status of
  `cmd` in `$?`. Neither works in ish 0.7.0 and earlier, so a module that must
  run there captures first and prints the status as a last line. `match`, lists,
  `try` and the string operators other than `${VAR:-text}` are missing there
  as well.
- Unquoted variables are never split. Keep options in a list, `opts=[-a -v]`,
  and pass `$opts`.
- Test against stubs and a fake of the tool you wrap (see `tests/`), so a test
  never depends on what is installed, running or mounted on the machine.

## Native (binary) modules

A module can also be a compiled executable, written in Rust (preferred), C, C++ or Go.
Put it at `NAME/module.bin` (`module.bin.exe` on Windows) or `ish-module-NAME` in any module
directory. It is a separate process: nothing is loaded into the shell, and the same
trust and permission rules as for scripts apply. A native module wins over a script of the same name.

On `module load` the shell runs `BIN --ish-manifest`, which must print lines of

```text
description: One line
version: 1.0.0
command: mycmd
command: mycmd2
```

Each `command:` becomes a command. Typing `mycmd a b` runs `BIN mycmd a b` with
`INTENTSHELL_HOME` and `ISH_MODULE_DIR` set, so it works in pipelines and redirections.
Shell variables named `NAME_*` (for module `name`) are also passed, so settings work whether or
not they were exported. Functions and builtins take precedence over module commands.
`module unload` removes the commands; `module info NAME` lists them.

The manifest can also contain `hook: EVENT` lines and `info: NAME` lines. A hook runs
`BIN --ish-hook EVENT ARGS...` when the event fires; an info provider runs `BIN --ish-info NAME`
and prints `key=value` lines. A command can fire custom events (`ns:event`, never core ones) by
appending lines `EVENT<TAB>ARG<TAB>ARG` to the file named by `ISH_EVENT_FILE`; the shell fires them
after the command finishes (single commands, not inside a pipeline). A line starting with `!` is
`ish` script the shell runs afterwards as the module (to `export` a variable, `hook add`, ...).
`env: PREFIX_` lines name extra shell-variable prefixes passed to the binary (the default is the module
name).
[`connection:` lines](connections.md#modules-of-your-own) give the module named SSH or database
connections. The binary's own path is also run as given, which is how hooks and info providers call it, and
`ISH_MODULE_BIN` holds that path.

### Bundled modules

The bundled modules are all native. Each has its own page.

| Module | Command | What it manages |
|---|---|---|
| [`apache`](apache.md) | `apache` | Apache HTTPD 2.4 |
| [`backup`](backup.md) | `backup` | scheduled, restore-tested backups |
| [`certfw`](certfw.md) | `cert`, `fw` | certificate expiry, open ports, firewall |
| [`disk`](disk.md) | `space` | disk space and safe cleanup |
| [`docker`](docker.md) | `dk` | Docker and Podman |
| [`git`](git.md) | `gx` | local git repositories |
| [`kubernetes`](kubernetes.md) | `kube` | Kubernetes pods, logs and restarts |
| [`math`](math.md) | `math`, `calc` | calculator and maths toolbox |
| [`mongodb`](mongodb.md) | `mdb` | MongoDB |
| [`mysql`](mysql.md) | `mydb` | MySQL and MariaDB |
| [`netdiag`](netdiag.md) | `netdiag` | DNS, ports and TLS certificates |
| [`nginx`](nginx.md) | `ngx` | NGINX |
| [`packages`](packages.md) | `pkg` | apt, dnf, pacman and Homebrew packages |
| [`postgres`](postgres.md) | `pgdb` | PostgreSQL |
| [`redis`](redis.md) | `redis` | Redis and Valkey |
| [`schedule`](schedule.md) | `sched` | cron jobs and systemd timers |
| [`services`](services.md) | `svc` | systemd and launchd services |
| [`ssh`](ssh.md) | `sshx` | SSH hosts, keys and tunnels |
| [`terraform`](terraform.md) | `tf` | Terraform and OpenTofu |

Most are a directory under `modules/` with `main.rs`, the Rust source, built as
`[[bin]] name = "ish-module-NAME"` in the root `Cargo.toml`.
`modules/dbcommon/lib.rs` is shared code that the two database modules include
with `#[path]`, and `modules/modcommon/lib.rs` holds helpers (options, tables, confirmation)
shared by `certfw`, `disk`, `packages`, `schedule` and `terraform`.

`backup`, `netdiag`, `redis` and `services` are standalone crates instead (`modules/NAME/Cargo.toml`
with `src/main.rs`, not part of the shell's build). The module packager builds them itself.

`cargo build --release` produces `target/release/ish-module-NAME`; copy it to
`NAME/module.bin` in a module directory. `./build.sh modules` does the work for packages: it
compiles each native module (inside the container for deb, rpm and arch, so the binary matches
that distribution's libc), and the resulting `ish-module-NAME` package is **per CPU
architecture** (`amd64`/`x86_64`/`aarch64`) and contains `module.bin`. Tests
for a native module run its binary (`env!("CARGO_BIN_EXE_ish-module-NAME")`) against stub programs,
see `tests/postgres_module_tests.rs`.
