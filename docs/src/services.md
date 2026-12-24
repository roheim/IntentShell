# The services module

`modules/services/` in the source tree is a [native module](modules.md#native-binary-modules):
a small Rust program (no dependencies) that adds the command `svc` for
**systemd** on Linux and **launchd** on macOS. It shows failed services, reads
logs and restarts things, with the same commands on both systems.

## Install

```console
$ cargo build --release --manifest-path modules/services/Cargo.toml
$ mkdir -p ~/.local/share/ish/modules/services
$ cp modules/services/target/release/module ~/.local/share/ish/modules/services/module.bin
$ module enable services
$ svc help
```

It is also packaged as `ish-module-services` (`./build.sh modules`), see
[Module packages](install.md#module-packages).

## Commands

| Command | What it does |
| --- | --- |
| `svc [list] [FILTER] [--failed] [--running] [--json]` | table of services (name, load, active, sub state, description) |
| `svc failed [--json] [--check]` | only failed services; `--check` exits 1 if there are any |
| `svc status NAME` | detailed status (`systemctl status`, or `launchctl list LABEL`) |
| `svc logs NAME [-n LINES] [--since WHEN] [-f]` | recent log lines, `-f` to follow |
| `svc start\|stop\|restart\|enable\|disable NAME` | change a service |
| `svc restart --failed [--dry-run]` | restart every failed service |

Output works in pipelines (`svc failed --json | jq ...`).

* **systemd**: `NAME` may omit `.service`. `--user` talks to the user manager.
  Logs come from `journalctl -u`.
* **launchd**: `NAME` may be a unique part of the label (`svc restart nginx`).
  The domain is `gui/<uid>`, or `system` with `--system`. A job counts as
  failed when it has no PID and a non-zero last exit status, other than a TERM
  or KILL signal (a normal stop, or macOS ending an idle job). Logs come from
  `log show` / `log stream` filtered on the process named like the last part
  of the label, so they are a best guess for jobs that run another binary.
* Changing system services usually needs root, so run `sudo ish -c 'svc restart nginx'`
  or use `--user`.

## Testing

`tests/services_module_tests.rs` builds the module and runs it against stub
`systemctl`, `journalctl`, `launchctl`, `log` and `id` scripts. The module reads
`SVC_BACKEND` (`systemd` or `launchd`) and `SVC_SYSTEMCTL`, `SVC_JOURNALCTL`,
`SVC_LAUNCHCTL`, `SVC_LOG`, `SVC_ID` to replace the tools.
