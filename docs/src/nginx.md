# The nginx module

`modules/nginx/` in the source tree builds `ish-module-nginx`, a native [module](modules.md) (a Rust
binary that carries its `ish` script inside) that
manages NGINX from `ish`: start and stop the server, add and edit domains,
get Let's Encrypt certificates, read logs, check health and security. It is a
plain `ish` script that calls `nginx`, `certbot`, `curl`, `openssl`, `awk` and
`sed`; it adds one command, `ngx`, and an `info nginx` provider.

It targets Linux (systemd, or a plain `nginx` binary) and Homebrew nginx on
macOS. Windows is not supported.

## Install

```console
$ cargo build --release
$ mkdir -p ~/.local/share/ish/modules/nginx
$ cp target/release/ish-module-nginx ~/.local/share/ish/modules/nginx/module.bin
$ module enable nginx        # load it at every startup
$ ngx help
```

or try it without installing: `module load target/release/ish-module-nginx`.

Changing files under `/etc/nginx` needs root. When you are not root the module
runs those steps through `sudo`; set `NGX_SUDO=0` to never do that.

## Safe by construction

Every change (add, edit, rm, enable, disable, ssl, ratelimit, block, harden,
lb, restore) goes through the same steps:

1. A **checkpoint** (a tarball of the domain files, links and snippets in
   `ish-backups/` next to `nginx.conf`) is taken.
2. The change is written.
3. `nginx -t` runs. If it fails, the checkpoint is restored and the error is
   shown; nothing is reloaded.
4. If nginx is running it is reloaded; if the reload fails, the checkpoint is
   restored.

`ngx start`, `restart` and `reload` run `nginx -t` first and refuse to touch a
running server with a broken configuration. `ngx backups` lists checkpoints and
`ngx restore ID|latest` returns to one (that is also a checked change).

Add `--dry-run` to any change to print the files it would write and the
commands it would run, without touching anything.

## Commands

| Command | What it does |
|---|---|
| `ngx status` | Running or not, pid, uptime, workers, memory, config check, domain counts. |
| `ngx start`, `stop`, `restart`, `reload` | Service control (systemd, `brew services`, or the binary directly). |
| `ngx test` | `nginx -t`. |
| `ngx health [--strict]` | Checks: binary, process, config, include path, disk space of the log directory, and per enabled domain: every listening port answers on localhost with the right `Host`, certificate expiry, recent 5xx ratio, critical error-log entries. Exit status 2 on a failure, 1 on warnings with `--strict`. |
| `ngx list [--json]` (`sites`) | Domains with type, target, enabled state, HTTPS and certificate days left. |
| `ngx add DOMAIN ...` | Create a domain from a template (below) and enable it. |
| `ngx edit DOMAIN ...` | Structured change, replace from a file, or edit in `$EDITOR`. |
| `ngx rm DOMAIN [--yes]`, `enable`, `disable` | Remove, or switch a domain on and off without deleting it. |
| `ngx show DOMAIN` | The domain file and its snippets. |
| `ngx cert get DOMAIN --email ADDRESS [--www] [--staging]` | Run certbot and turn on HTTPS. |
| `ngx cert renew [--test]`, `ngx cert status [DOMAIN]` | Renew (then reload), or show days left with a warning at `NGX_CERT_WARN_DAYS` (21) and critical at 7. |
| `ngx ssl DOMAIN on\|off [--cert F --key F]` | Switch HTTPS using an existing certificate. |
| `ngx logs DOMAIN\|all [access\|error] [-n N] [-f] [--summary]` | Tail a log. `--summary` counts 2xx/3xx/4xx/5xx over the last 1000 requests with the most frequent error URLs and clients. |
| `ngx security [DOMAIN] [--live]` | Audit TLS versions, HSTS, security headers, `server_tokens`, `autoindex`, rate limiting. `--live` also requests the site and tries TLS 1.0/1.1 handshakes. |
| `ngx harden DOMAIN [off]` | Add security headers and hide the version. |
| `ngx ratelimit DOMAIN --rate 10r/s [--burst N]`, `off` | Per-client request limit (429 when exceeded). |
| `ngx block IP\|CIDR [DOMAIN]`, `unblock`, `blocklist` | Deny addresses on one domain, or on every managed domain without `DOMAIN`. |
| `ngx lb DOMAIN host:port[=weight],... [--method least_conn\|ip_hash]` | Balance load across servers. |
| `ngx backups`, `ngx restore ID\|latest` | Checkpoints. |
| `info nginx [--json]` | `running`, `pid`, `workers`, `memory_mb`, `version`, `config_ok`, `domains`, `domains_enabled`. |

## Templates

```console
$ ngx add example.com --static /var/www/example --www
$ ngx add app.example.com --proxy http://127.0.0.1:3000
$ ngx add old.example.com --redirect https://example.com
$ ngx add api.example.com --lb 10.0.0.1:8080,10.0.0.2:8080=2 --method least_conn
$ ngx add example.com --static --ssl --email me@example.com   # also gets a certificate
```

`--template static|proxy|redirect` with `--root DIR` or `--to URL` are
equivalent spellings. `--port N` changes the HTTP port, `--no-enable` leaves
the domain disabled. Domain names, URLs, paths, ports and addresses are
validated before anything is written.

Domain files live in `sites-available/` and are linked into `sites-enabled/`
(Debian layout). Where only `servers/` (Homebrew) or `conf.d/` exists, that is
the enabled directory instead. Rate limits, blocks, the hardening headers and
the load-balancer upstream live in snippet files under `ish-snippets/` that
each domain file includes, so regenerating a domain never loses them.

A domain stays *managed* (and can be changed with `--proxy`, `--port`, `ssl`,
`lb`...) until you replace its file with your own through `ngx edit DOMAIN` or
`--file`; after that those commands refuse and you edit the file by hand, so
your changes are never overwritten.

## HTTPS

`ngx cert get` runs `certbot certonly --nginx` (nginx must be running and the
domain reachable on port 80), then rewrites the domain with a redirect from
HTTP and a TLS server using `/etc/letsencrypt/live/DOMAIN/`. Certificate
renewal is certbot's own timer; `ngx cert renew` runs it by hand and reloads.
`ngx health` and `ngx list` warn before expiry.

## Settings

Environment variables read when the module loads:

| Variable | Meaning | Default |
|---|---|---|
| `NGX_BIN` | nginx binary | `nginx` on `PATH`, else the usual sbin directories |
| `NGX_CONF` | main configuration file (passed as `-c`) | the binary's built-in path (`nginx -V`) |
| `NGX_PREFIX` | nginx prefix (passed as `-p`, only with `NGX_CONF`) | unset |
| `NGX_ROOT` | directory holding `sites-*`, snippets and backups | directory of the main file |
| `NGX_AVAIL`, `NGX_ENABLED` | domain file and enabled-link directories | see above |
| `NGX_LOG_DIR` | per-domain logs | `/var/log/nginx` (Homebrew's `var/log/nginx`) |
| `NGX_CERT_DIR` | certificates | `/etc/letsencrypt/live` |
| `NGX_CERTBOT` | certbot command | `$CERTBOT_BIN`, else `certbot` |
| `NGX_DF` | df command (disk check in `health`) | `df` |
| `NGX_PID` | pid file | from the config or the build |
| `NGX_SERVICE` | `systemd`, `brew` or `direct` | detected; `direct` when `NGX_CONF` names a file of your own |
| `NGX_SUDO` | `0` never, `1` always | `sudo` when not root (not for brew) |
| `NGX_IPV6` | `0` or `1`: write `listen [::]` lines | on when the host has IPv6 |
| `NGX_STATUS_URL` | a `stub_status` URL, adds connection counts to `status` and `health` | unset |
| `NGX_CERT_WARN_DAYS` | certificate warning threshold | `21` |

## Limits

- Templates write `listen ... ssl;` without `http2`, so they work on every
  nginx version; add `http2 on;` with `ngx edit` on 1.25.1 or later.
- WebSocket proxying is not set up by the proxy template.
- `--dry-run` shows the change but cannot run `nginx -t` on it, because
  nothing is written; the real run does.
- The security audit reads the domain file, its snippets and the main
  `nginx.conf`; settings in other included files are not seen.
- Not exercised on a real macOS or systemd machine in the tests; the tests use
  a stub nginx and certbot, plus a real nginx when installed.
