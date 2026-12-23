# Apache HTTPD module

`modules/apache/` in the source tree builds `ish-module-apache`, a native [module](modules.md) (a Rust
binary that carries its `ish` script inside) that
manages Apache HTTPD 2.4: the service, virtual hosts, Let's Encrypt
certificates, logs and a health check. It adds one command, `apache`, and an
`info apache` provider. Linux (Debian/Ubuntu, RHEL/Fedora, SUSE) and Homebrew
`httpd` on macOS are supported; Windows is not.

## Installing

Build it, copy it into a module directory and enable it:

```console
$ cargo build --release
$ mkdir -p ~/.local/share/ish/modules/apache
$ cp target/release/ish-module-apache ~/.local/share/ish/modules/apache/module.bin
$ module enable apache       # load at every startup
```

Commands that write to `/etc`, read the logs or control the service run
through `sudo` when `ish` is not root. Set `APACHE_SUDO=0` to never do that or
`APACHE_SUDO=1` to always do it. Homebrew runs as your user and never uses it.

## Layouts

The layout is detected on first use and can be forced with `APACHE_STYLE`.

| Style | Config | Sites | Enable / disable | Service |
|---|---|---|---|---|
| `debian` | `/etc/apache2` | `sites-available/NAME.conf` | symlink in `sites-enabled` | `apache2` |
| `rhel` | `/etc/httpd` | `conf.d/NAME.conf` | rename to `NAME.conf.disabled` | `httpd` |
| `suse` | `/etc/apache2` | `vhosts.d/NAME.conf` | rename to `NAME.conf.disabled` | `apache2` |
| `brew` | `$(brew --prefix)/etc/httpd` | `conf.d/NAME.conf` | rename to `NAME.conf.disabled` | `apachectl -k` |

On Homebrew, add `IncludeOptional conf.d/*.conf` to `httpd.conf` once.

## Commands

| Command | What it does |
|---|---|
| `apache start`, `stop`, `restart`, `reload` | Control the service. `start`, `restart` and `reload` run `configtest` first and refuse on errors, so a bad config never takes the running server down. `--dry-run` shows the command. |
| `apache status` | Running or stopped, version, config test result, enabled and total sites. |
| `apache test` | `apachectl configtest`. |
| `apache health [--strict]` | Checks the service, config, ports 80/443, an HTTP probe of every enabled site, certificate expiry, critical lines in the error log, the 5xx rate, log disk usage, and workers (with `mod_status`). Prints `[ OK ]`, `[WARN]` or `[FAIL]`; exits 2 on a failure, and 1 on warnings only with `--strict`. |
| `apache sites` (or `list [--json]`) | List virtual hosts with state, type, TLS and target. |
| `apache add DOMAIN [--static [DIR] \| --proxy URL \| --redirect URL] [--www] [--ssl --email ADDR] [--dry-run]` | Create, enable and reload a site. The config test runs first and the site is removed again if it fails. |
| `apache edit DOMAIN [--no-reload]` | Open the file in `$EDITOR` (default `vi`). The old version is backed up, and restored if the new one fails the config test; the rejected edit is kept next to the backup. |
| `apache rm DOMAIN [--yes] [--dry-run]` | Back up and delete a site. The document root is never touched. Asks unless `--yes`. |
| `apache enable DOMAIN`, `apache disable DOMAIN` | Switch a site on or off without deleting it. Rolled back if the config test fails. |
| `apache cert [status]` | Certificate expiry per site; exit status 1 when one is expired or expiring. |
| `apache cert get DOMAIN --email ADDR [--staging] [--dry-run]` | Obtain a certificate with `certbot --apache`. |
| `apache cert renew [--dry-run]` | `certbot renew`, then test and reload. With `--dry-run`, certbot's own simulation. |
| `apache logs [DOMAIN] [access\|error] [-n N] [-f]` | Tail the main or a site's log. |
| `apache logs [DOMAIN] --summary [-n LINES]` (or `logs summary`) | Counts of 2xx/3xx/4xx/5xx and the top failing URLs. |
| `apache security [DOMAIN] [--live] [--strict]` | Audit `ServerTokens`, `ServerSignature`, `TraceEnable`, TLS protocol versions, HSTS, security headers, directory listing, open proxies and rate limiting. `--live` also requests the site and tries TLS 1.0/1.1 handshakes. Exit status 2 on a failure, 1 on warnings with `--strict`. |
| `apache harden DOMAIN [off]`, `apache harden --global [off]` | Per site: security headers (and HSTS on TLS sites), `ServerSignature Off`. `--global`: `ServerTokens Prod`, `ServerSignature Off`, `TraceEnable Off` for the whole server. |
| `apache ratelimit DOMAIN --rate 10r/s [--burst N]`, `... off` | Per-client request limit (`r/s` or `r/m`) using `mod_evasive`; clients over the limit get HTTP 429 for 10 seconds. |
| `apache block IP\|CIDR [DOMAIN]`, `unblock`, `blocklist [DOMAIN]` | Deny addresses (IPv4, IPv6, CIDR) on one site, or on every managed site without `DOMAIN`. |
| `apache lb DOMAIN host:port[=weight],... [--method least_conn\|byrequests\|bytraffic]` | Balance load across servers with `mod_proxy_balancer`. Only for sites this module created. |
| `apache show DOMAIN` | Print a site's config file. |
| `apache backups [DOMAIN]`, `apache restore ID\|latest [DOMAIN]` | List saved configs (made by `edit`, `rm`), or put one back; checked and rolled back like any change. |
| `apache templates [show NAME [DOMAIN]]` | List or preview the templates. |

Every change (`add`, `edit`, `rm`, `enable`, `disable`, `harden`, `ratelimit`,
`block`, `lb`, `restore`) is tested with `configtest` and undone if it fails.

Templates for `apache add` (also spelled `--template NAME`, `--root DIR`, `--to URL`; `--tls` is a synonym of `--ssl`): `static` (default, serves a document root, default
`/var/www/DOMAIN/public`), `proxy` (reverse proxy, `--to` defaults to
`http://127.0.0.1:3000`, enables `mod_proxy` on Debian) and `redirect`
(permanent redirect, needs `--to`) and `lb` (`--lb host:port[=weight],...` with `--method`, enables `mod_proxy_balancer` on Debian). Domain names are validated before anything
is written. `--tls` runs `apache cert get` after the site is live.

## Hooks and info

The module fires custom hook events, so other modules can react:

| Event | Arguments |
|---|---|
| `apache:changed` | action (`add`, `edit`, `rm`, `enable`, `disable`, `cert`), domain |
| `apache:service` | action, exit status |
| `apache:cert-expiring` | domain, days left (fired by `apache cert status`) |

```ish
fn warn_cert(domain, days) echo "certificate for $domain: $days days left" end
hook add apache:cert-expiring warn_cert
```

`info apache` returns `state`, `style`, `sites`, `sites_enabled` and
`cert_min_days`, for example `info apache.cert_min_days` in a prompt hook.

## Settings

| Variable | Meaning |
|---|---|
| `APACHE_STYLE`, `APACHE_ETC`, `APACHE_AVAIL`, `APACHE_ENABLED`, `APACHE_LOGDIR`, `APACHE_WWW` | Layout overrides. |
| `APACHE_CTL`, `APACHE_SVC` | The control script and service name. |
| `APACHE_MANAGER` | `systemd`, `ctl` or `brew`; default is systemd on Linux when present, otherwise `apachectl -k`. |
| `APACHE_PIDFILE` | PID file used to tell whether Apache runs when not using systemd. |
| `APACHE_LE_DIR` | Let's Encrypt `live` directory, default `/etc/letsencrypt/live`. |
| `APACHE_CERTBOT`, `APACHE_CURL`, `APACHE_DF` | Programs to use instead of `certbot`, `curl` and `df`. |
| `APACHE_PORT`, `APACHE_PORT_TLS` | Ports `health` expects Apache to listen on; default 80 and 443. |
| `APACHE_SNIP` | Snippet directory, default `$APACHE_ETC/ish-snippets`. |
| `APACHE_SUDO` | `0` never use sudo, `1` always; default: sudo when not root. |
| `APACHE_A2ENMOD` | The `a2enmod` command used to enable modules on Debian. |
| `APACHE_CERT_EMAIL` | Default email for `cert get`. |
| `APACHE_CERT_WARN_DAYS` | Warn when a certificate has fewer days left; default 21. |

Backups are kept in `$INTENTSHELL_HOME/apache/backups`.

## Snippets

Harden, ratelimit and block settings live in small files under
`$APACHE_ETC/ish-snippets/` (`DOMAIN.harden.conf`, `DOMAIN.ratelimit.conf`,
`DOMAIN.block.conf`). The module adds one `IncludeOptional .../DOMAIN.*.conf`
line to the site's file (and to certbot's `DOMAIN-le-ssl.conf`) the first time,
and templates include it from the start, so editing a site by hand never loses
them. `apache rm` removes the site's snippets with it.

Limits:

- Rate limiting needs `mod_evasive` (Debian `libapache2-mod-evasive`, RHEL
  `mod_evasive` from EPEL), which Apache does not ship. The module warns when
  it is not loaded. Stock Apache has no request-rate limit of its own.
- `lb` rewrites the site's file, so it refuses sites you edited by hand, and a
  `DOMAIN-le-ssl.conf` that certbot made earlier keeps the old backend.
- The module relies on standard tools (`awk`, `sed`, `grep`, `curl`,
  `openssl`) and has not been run on a real macOS or SUSE machine.
