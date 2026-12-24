# The netdiag module

`netdiag` is a native (binary) module, written in Rust with no dependencies, that answers
three questions about a host: does its name resolve, is its port reachable, and when does its
TLS certificate expire.

## Building and loading

```sh
modules/netdiag/build.sh          # builds modules/netdiag/module.bin
module load netdiag               # or: module enable netdiag
```

The binary is not committed. It is also packaged as `ish-module-netdiag`
(`./build.sh modules`), see [Module packages](install.md#module-packages). See [Native (binary) modules](modules.md#native-binary-modules)
for how the shell finds and runs it.

## Commands

```text
netdiag dns HOST [--expect ADDR]
netdiag port HOST PORTS [--timeout MS]
netdiag tls HOST[:PORT] [--warn DAYS] [--timeout MS]
netdiag check HOST[:PORT]
```

- `dns` resolves HOST with the system resolver and prints each address and the time taken.
  With `--expect ADDR` it fails unless ADDR is among the answers.
- `port` probes TCP ports: `80`, `80,443` or `8000-8010`. Each port is `open`, `closed`
  (connection refused) or `filtered` (no answer within the timeout, default 3000 ms).
- `tls` fetches the server's certificate (port 443 by default) and prints subject, issuer,
  validity, alternative names and the days left. It warns below `--warn` days (default 30),
  fails when the certificate has expired or does not cover the host name, and checks `*.` wildcards.
- `check` runs `dns`, `port` and `tls` for one host.

Exit status is 0 when everything is fine, 1 when a check failed or warned and 2 for a
usage error, so it works in scripts:

```sh
netdiag tls example.com --warn 14 || echo "renew the certificate"
```

## How the certificate is read

The module sends a TLS 1.2 hello. The server answers with its certificate in the clear, so no
cryptography is needed and the certificate is not verified against a trust store: this tool
checks expiry and names, not trust. A server that only speaks TLS 1.3 hides its certificate, and
`netdiag` then falls back to `openssl s_client` when `openssl` is installed.
