# The certificates and firewall module

`modules/certfw/` is a [native module](modules.md#native-binary-modules) that adds two
commands: `cert` for the certificate files on this machine, and `fw` for the ports it
offers to the network.

## Install

Install the `ish-module-certfw` [package](install.md#module-packages), or build it:
`cargo build --release` writes `target/release/ish-module-certfw` next to `ish`.

```console
$ mkdir -p ~/.intentshell/modules/certfw
$ cp target/release/ish-module-certfw ~/.intentshell/modules/certfw/module.bin
$ module enable certfw      # load at every startup
$ cert help
```

## Certificates

| Command | What it does |
|---|---|
| `cert list [PATH...] [--json]` | certificates found, soonest to expire first |
| `cert check [PATH...] [--warn DAYS] [--json]` | only those expired or expiring within DAYS (30); exit 1 if any |
| `cert show FILE` | every certificate in a PEM file |
| `cert match CERT KEY` | whether a private key belongs to a certificate (needs `openssl`) |

Without a PATH the usual places are searched: Let's Encrypt, nginx, Apache and `/etc/ssl`.
Lists of trusted authorities are left out. Some of these directories need root.

This reads files. To see the certificate a server really presents, use
[`netdiag tls HOST`](netdiag.md): the two differ when a server was not reloaded after a
renewal.

To be told every morning, with the [schedule module](schedule.md):

```console
$ sched add '0 8 * * *' "ish -c 'module load certfw; cert check'" --name certs
```

## Ports and the firewall

| Command | What it does |
|---|---|
| `fw ports [--all] [--json]` | ports other machines may reach, and the program behind each; `--all` adds those for this machine only |
| `fw status` | which firewall is used, whether it is on, and its rules |
| `fw check [--json]` | a firewall that is off, or a database listening on every interface; exit 1 if any |
| `fw open PORT[/udp] [--from ADDRESS] [-y] [-n]` | let connections in, from anywhere or one address or network |
| `fw close PORT[/udp] [--from ADDRESS] [-y] [-n]` | remove that rule again |

- `fw ports` goes by the address a program listens on. The firewall may still block it.
- `open` and `close` work with ufw and firewalld. They show the commands and ask first;
  `-n` only shows them, and scripts need `-y`. With nftables, iptables and macOS the module
  only reads.
- They never turn a firewall on or off, and closing the port of your own SSH connection
  is refused without `--force`.
- Names of other users' programs, and the state of some firewalls, need root.

Hook events: `cert:expiring COUNT`, `fw:opened PORT FROM` and `fw:closed PORT FROM`.
`info firewall` shows the firewall and the number of reachable ports. The tests
(`tests/certfw_module_tests.rs`) use fake firewalls.
