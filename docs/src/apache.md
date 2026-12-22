# Apache HTTPD module

`modules/apache/module.ish` in the source tree is a [module](modules.md) that
manages Apache HTTPD 2.4: the service, virtual hosts, Let's Encrypt
certificates, logs and a health check. It adds one command, `apache`, and an
`info apache` provider. Linux (Debian/Ubuntu, RHEL/Fedora, SUSE) and Homebrew
`httpd` on macOS are supported; Windows is not.

## Installing

Copy it into a module directory and load it:

```console
$ mkdir -p ~/.local/share/ish/modules/apache
$ cp modules/apache/module.ish ~/.local/share/ish/modules/apache/
$ module enable apache       # load at every startup
```

Commands that write to `/etc` or control the service need root, so run `ish`
as root (`sudo ish`). Reading commands (`status`, `sites`, `logs`, `health`)
need only read access.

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
| `apache health` | Checks the service, config, ports 80/443, an HTTP probe of every enabled site, certificate expiry, critical lines in the error log, the 5xx rate, log disk usage, and workers (with `mod_status`). Prints `[ OK ]`, `[WARN]` or `[FAIL]`; exits 0, 1 (warnings) or 2 (failures). |
| `apache sites` | List virtual hosts with state, type, TLS and target. |
| `apache add DOMAIN [--template T] [--root DIR] [--to URL] [--www] [--tls] [--email ADDR] [--dry-run]` | Create, enable and reload a site. The config test runs first and the site is removed again if it fails. |
| `apache edit DOMAIN [--no-reload]` | Open the file in `$EDITOR` (default `vi`). The old version is backed up, and restored if the new one fails the config test; the rejected edit is kept next to the backup. |
| `apache rm DOMAIN [--yes] [--dry-run]` | Back up and delete a site. The document root is never touched. Asks unless `--yes`. |
| `apache enable DOMAIN`, `apache disable DOMAIN` | Switch a site on or off without deleting it. Rolled back if the config test fails. |
| `apache cert [status]` | Certificate expiry per site; exit status 1 when one is expired or expiring. |
| `apache cert get DOMAIN --email ADDR [--staging] [--dry-run]` | Obtain a certificate with `certbot --apache`. |
| `apache cert renew [--dry-run]` | `certbot renew`, then test and reload. With `--dry-run`, certbot's own simulation. |
| `apache logs [DOMAIN] [access\|error] [-n N] [-f]` | Tail the main or a site's log. |
| `apache logs summary [DOMAIN] [-n LINES]` | Counts of 2xx/3xx/4xx/5xx and the top failing URLs. |
| `apache templates [show NAME [DOMAIN]]` | List or preview the templates. |

Templates for `apache add`: `static` (default, serves a document root, default
`/var/www/DOMAIN/public`), `proxy` (reverse proxy, `--to` defaults to
`http://127.0.0.1:3000`, enables `mod_proxy` on Debian) and `redirect`
(permanent redirect, needs `--to`). Domain names are validated before anything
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
| `APACHE_CERTBOT`, `APACHE_CURL` | Programs to use instead of `certbot` and `curl`. |
| `APACHE_CERT_EMAIL` | Default email for `cert get`. |
| `APACHE_CERT_WARN_DAYS` | Warn when a certificate has fewer days left; default 21. |

Backups are kept in `$INTENTSHELL_HOME/apache/backups`.

Not included yet: security header and TLS version checks, load balancing
(`mod_proxy_balancer`) and rate limiting or IP blocking.
