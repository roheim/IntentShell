# Logging

`ish` keeps an activity log for each user in
`~/.intentshell/logs/ish.log` (`$INTENTSHELL_HOME/logs/ish.log`).

```text
2026-12-24T08:39:07Z info ish[30842] user=alice: session start
2026-12-24T08:39:12Z info ish[30842] user=alice: command status=0 cwd="/home/alice" cmd="echo hi"
2026-12-24T08:39:15Z info ish[30842] user=alice: session end status=0
```

Times are UTC and `ish[N]` is the process ID. The log records the start and end
of interactive sessions, each command line with its exit status, one `run` line
for `ish -c`, a script or piped input, and startup files that fail. Commands
inside a script are not listed one by one, and `--explain` and `--dry-run` are
not logged. Long commands are cut at 1000 characters.

Turn it off with `INTENTSHELL_LOG=off` in the environment, or for every run with
`export INTENTSHELL_LOG=off` in `config.intentshell`.

## Several users

Each user has their own log, state and rotation rule under their own home
directory. The `logs` directory and the log are readable only by their owner,
and no root access or shared directory is involved. `root` has its own log too.

- With `sudo` that keeps your `HOME`, `ish` writes nothing: the state directory
  belongs to you, and `root` does not write into it. Use `sudo -H` to log to
  root's own log; such lines also carry `sudo_user=NAME`.
- On a shared Mac, Homebrew belongs to one user. Only that user's log is added
  to Homebrew's `logrotate.d`; everyone else's is rotated by their own `ish`.

## Secrets

Before a command is written, `ish` replaces values that look like secrets with
`***`: `NAME=value` and `--name value` where the name contains `PASSWORD`,
`PASSWD`, `SECRET`, `TOKEN`, `APIKEY`, `API_KEY` or `ACCESS_KEY`, `Bearer`
tokens, `Authorization:` headers and passwords in URLs. This is a best effort.
A secret given any other way (for example `mysql -pSECRET`) is logged as typed.
The command history is a separate file and is not redacted.

The log stays on your machine. `ai chat` can use its last lines, but [only after
showing them to you and getting a yes](ai.md#questions-about-your-own-setup).

## Rotation

If `logrotate` is installed, `ish` writes `logs/logrotate.conf` and runs
`logrotate` with it at most once a day. A log over 1 MB is rotated, five old
logs are kept and they are compressed. The system's `/etc/logrotate.d` is not
used, because it runs as root and the logs belong to individual users.

**Linux:** the DEB, RPM and Arch packages depend on `logrotate`. If you build
from source, install the `logrotate` package yourself.

**macOS:** the `.pkg` installer and `start-macos.sh` run these for you when
Homebrew is present (`ISH_SKIP_LOGROTATE=1` skips it in `start-macos.sh`):

```console
$ brew install logrotate
$ brew services start logrotate
```

`ish` then also places its rule in Homebrew's `etc/logrotate.d` (as
`intentshell-USER`), so the daily Homebrew service rotates the log. This happens
only for the default state directory.

**Windows:** the log is written, but there is no `logrotate`, so it is not
rotated.
