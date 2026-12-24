# The ssh module

`modules/ssh/` in the source tree is a [native module](modules.md#native-binary-modules)
written in Rust. It adds one command, `sshx`, that manages SSH **hosts**
(`~/.ssh/config`), **keys** (`~/.ssh/*.pub`) and **tunnels** (background port
forwards). It wraps the ordinary `ssh`, `ssh-keygen` and `ssh-copy-id`, so
OpenSSH must be installed; `sshx` never replaces `ssh` itself.

## Install

`cargo build --release` builds `target/release/ish-module-ssh` next to `ish`.
Copy it into a module directory and load it:

```console
$ mkdir -p ~/.local/share/ish/modules
$ cp target/release/ish-module-ssh ~/.local/share/ish/modules/
$ module enable ssh
$ sshx help
```

It is also packaged as `ish-module-ssh` (`./build.sh modules`), see
[Module packages](install.md#module-packages).

## Hosts

| Command | What it does |
|---|---|
| `sshx hosts [--json]` | Lists concrete `Host` entries (wildcards are skipped). |
| `sshx host add NAME HOSTNAME [--user U] [--port P] [--key FILE] [--jump H]` | Appends a `Host` block. Refuses duplicates; the old file is kept as `config.ishbak`. |
| `sshx host show NAME` | Prints the block. |
| `sshx host rm NAME` | Removes the block (not for entries that share a `Host` line with other patterns). |
| `sshx connect NAME [COMMAND...]` | Runs `ssh NAME [COMMAND...]`. |

`sshx connect NAME` also takes a [named connection](connections.md), from your
`connections.conf` or the system-wide one. So do `tunnel add` and `key copy`.

## Keys

| Command | What it does |
|---|---|
| `sshx keys [--json]` | Name, type, bits, fingerprint, whether the private half exists, comment. |
| `sshx key new NAME [--type ed25519\|rsa\|ecdsa] [--comment C] [--no-passphrase]` | `ssh-keygen` into `~/.ssh/NAME` (default ed25519; rsa is 4096 bits). Never overwrites. |
| `sshx key rm NAME --yes` | Deletes the key pair; without `--yes` it only says what it would delete. |
| `sshx key copy NAME HOST` | `ssh-copy-id -i NAME.pub HOST`. |
| `sshx known rm HOST` | `ssh-keygen -R HOST`. |

## Tunnels

Tunnel definitions are saved in `$INTENTSHELL_HOME/ssh/tunnels`. `up` starts
`ssh -f -N -M -S SOCKET -L|-R|-D SPEC HOST` (with `ExitOnForwardFailure` and
`BatchMode`), so the state is read back through the control socket and `down`
stops exactly that process.

```console
$ sshx tunnel add db -L 5433:localhost:5432 prod
$ sshx tunnel up db
$ sshx tunnel list
Name  Type  Spec                  Host  State
db    -L    5433:localhost:5432   prod  up
$ sshx tunnel down db
```

`tunnel rm NAME` stops the tunnel if needed and forgets it. Authentication must
work without prompts (agent or passphrase-less key), because the tunnel runs in
the background.

## Environment

`SSHX_DIR` (default `~/.ssh`), `SSHX_SSH`, `SSHX_KEYGEN`, `SSHX_COPY_ID`
(replace the programs), `INTENTSHELL_HOME`. Tests use fake `ssh` scripts
(`tests/ssh_module_tests.rs`). The module
registers no hooks and fires no events.
