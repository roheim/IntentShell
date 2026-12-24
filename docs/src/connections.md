# Named connections

`ish` reads named SSH and database connections from a system-wide file and a
per-user file. Define as many of each type as you like and pick one by name.

## The files

| Scope | Path |
|---|---|
| System-wide | `/etc/ish/connections.conf` (Windows: `%ProgramData%\ish\connections.conf`) |
| Per user | `$INTENTSHELL_HOME/connections.conf` (default `~/.intentshell/connections.conf`) |

```ini
# one section per connection: [type.name]
[ssh.web]
host = web1.example.com
user = deploy
key = ~/.ssh/id_ed25519

[ssh.backup]
host = backup.example.com

[postgres.local]
default = yes
database = dev

[postgres.prod]
host = db.example.com
user = david
database = shop
password_command = security find-generic-password -s shop-db -w
```

- Names use letters, digits, `-` and `_`. The same name may appear under different types.
- Comments are whole lines starting with `#`.
- The files are data, not scripts, so `--norc` does not skip them.
- A world-writable file is refused. An error names the file and line, and no
  command that uses a connection runs until it is fixed.

## Keys

| Type | Module command | Keys |
|---|---|---|
| `ssh` | `sshx` | `host` (required), `user`, `port`, `key`, `jump`, `groups` |
| `postgres` | `pgdb` | `host`, `port`, `user`, `database`, `sslmode`, `sslrootcert` |
| `mysql` | `mydb` | `host`, `port`, `user`, `socket`, `ssl_ca` |
| `mongodb` | `mdb` | `host`, `port`, `user`, `authdb`, `tls`, `tls_ca` |
| `redis` | `redis` | `host`, `port`, `user`, `database` (a number) |

The database types also take `default = yes`, `via` (see
[Databases over SSH](#databases-over-ssh)) and one password key (below). An
unknown key is an error.

## Adding a connection

```console
$ conn add ssh.web
$ conn add postgres.shop --from .env
$ conn add redis.cache host=10.0.0.5 port=6380
```

`conn add TYPE.NAME` appends a section to your file and prints it, with the file
each value came from. `KEY=VALUE` arguments win over what is found. `--dry-run`
writes nothing, and `--system` writes the system-wide file (usually needs root).
An existing connection is never changed.

Without `--from`, it looks here:

| Type | Client files | Server file (only for a local connection) |
|---|---|---|
| `ssh` | the `Host NAME` block of `~/.ssh/config` | |
| `postgres` | section `[NAME]` of `~/.pg_service.conf`; `~/.pgpass` if it has one entry | `postgresql.conf` |
| `mysql` | `[client]` of `~/.my.cnf` | `my.cnf` |
| `redis` | | `redis.conf` |
| `mongodb` | | `mongod.conf` |

A server's file describes the server on this machine. If you meant another one,
give `host=`, and the server file is not read.

`--from FILE` reads only that file. It can be an application's `.env` or config
with a connection URL (`postgres://`, `mysql://`, `mongodb://`, `redis://`), or
a file in one of the formats above. Included files are not followed.

Passwords are never copied. `conn add` says where it saw one, so you can add a
`password_file`, `password_env` or `password_command` line.

## Using a connection

```console
$ pgdb --conn prod status
$ sshx connect backup
$ conn list
```

`--conn NAME` (or `--conn=NAME`) works for `pgdb`, `mydb`, `mdb` and `redis`,
anywhere before `--`. The module has to be [loaded](modules.md).

| Command | What it does |
|---|---|
| `conn list [TYPE] [--json]` | Connections, which file each comes from, and the defaults. |
| `conn show [TYPE.]NAME [--json]` | The merged settings, including where the password comes from, never the password. |
| `conn files [--json]` | Both paths and whether each was read. |
| `conn run NAME\|@GROUP... -- COMMAND` | One command on several SSH servers. See [below](#one-command-on-many-servers). |

`sshx connect`, `sshx tunnel add` and `sshx key copy` take SSH connection names.

## Databases over SSH

`via` names one of your SSH servers. Use it for a database that only that server
can reach:

```ini
[ssh.web]
host = web1.example.com
user = deploy

[postgres.shop]
via = web
host = db.internal
user = david
```

```console
$ pgdb --conn shop status
```

`ish` opens an SSH tunnel for the command and closes it when the command ends.
It works for `postgres`, `mysql`, `mongodb` and `redis`, also for the default
connection and in pipelines.

- `host` and `port` are as seen from the SSH server. Without a `host`, the
  database runs on the SSH server itself. Without a `port`, the type's usual
  port is used.
- `via` takes the names `sshx connect` takes: an SSH connection (with its `jump`,
  if it has one), a host of `~/.ssh/config`, or a host name.
- The login cannot ask questions. The key has to be in `ssh-agent` or have no
  passphrase, and the server has to be in `known_hosts`. Run
  `sshx connect NAME` once if it is new.
- `start`, `stop` and `restart` are refused, because they act on this machine.
- While the command runs, other users of this machine can reach the tunnel's
  local port. The database still asks them for a password if it needs one.
- For `postgres`, `sslmode = verify-full` checks the certificate against `host`.
  For `mongodb` with `tls`, the certificate has to be valid for `127.0.0.1`.
- `via` cannot be combined with `socket`, or with `redis --host`, `--port` or
  `--url`.
- `SSHX_SSH` names another `ssh` program and `SSHX_DIR` another `~/.ssh`, as for
  [`sshx`](ssh.md).

## One command on many servers

Put SSH connections in groups (separated by spaces or commas):

```ini
[ssh.web1]
host = web1.example.com
groups = web, eu

[ssh.web2]
host = web2.example.com
groups = web
```

`conn run` runs a command on all of them at once and shows one table:

```console
$ conn run @web -- uptime
$ conn run @web db1 -- 'cd /srv/app && git log -1 --oneline'
$ conn run @all -- df -h / | where status != 0
$ conn run @eu -- systemctl is-active nginx | where output != active
$ hosts=[web1 db1]
$ conn run $hosts --json -- uname -r
```

Before the `--`, which is required, come the servers: connection names,
`@GROUP`, or `@all` for every SSH connection. A server named twice runs the
command once. If any name is unknown, nothing runs.

| Option | Meaning |
|---|---|
| `-j N`, `--jobs N` | Servers at a time (default 10). `-j 1` goes one by one. |
| `--timeout SECS` | Give up on a server after this long. Without it only connecting has a limit, of 10 seconds. The local `ssh` is stopped; the command may go on running on the server. |
| `-y`, `--yes` | Do not ask first. |
| `--json` | JSON instead of a table, with long lines of output in full. |

The table has one row per server, ready for
[`where` and `sort-by`](tables.md#filtering-and-sorting):

| Column | Content |
|---|---|
| Server | The connection name. |
| Result | `ok`, `failed`, `no connection`, `timed out`, or after Ctrl-C `interrupted` and `not started`. |
| Status | The command's exit status, or `-`. `ssh` reports its own errors as 255. |
| Time | Seconds. Compare it as a number: `where time > 2`. |
| Output | What the command printed, then its error output, up to 1 MB of each. |

The status of `conn run` is 0 if the command succeeded on every server, 1 if
not, 2 for wrong usage and 130 after Ctrl-C.

**Quoting.** A single quoted word is a command line for the server's shell, so
`'cd /srv && ls *.log'` works there. Several words arrive on the server as the
same words. Unquoted `*`, `$NAME`, `|`, `&&` and `>` belong to the shell you type in.

**Asking first.** Because one line can now change many machines, `conn run`
lists the servers and asks before running anything that is not known to only
read, such as `systemctl restart nginx` or a script of yours. Commands like
`uptime`, `df` and `systemctl status` run right away. Scripts are not asked, but
a command rated [DANGEROUS](safety.md#commands-on-other-servers) is refused there
without `--yes`. `undo` does not reach other machines.

**Logging in.** `ssh` runs without password or host key questions, so use a key
or `ssh-agent`, and connect once with `sshx connect NAME` to accept a new host
key. The servers get no standard input. `conn run` needs only the `ssh`
program, not the `ssh` module; it follows `SSHX_SSH` and `SSHX_DIR` like the
module does.

## Which value wins

1. A user section adds to the system section of the same name, and wins key by
   key. An administrator can set the host and you add your own user. The three
   password keys count as one setting.
2. Command-line options such as `redis --host` beat everything.
3. With `--conn NAME`, the connection beats environment variables. All the
   connection variables of that type are unset first, including `PGHOST`,
   `PGSERVICE`, `MDB_URI` and `REDIS_URL`.
4. Without `--conn`, the connection marked `default = yes` is used. It is ignored
   entirely if any connection variable of that type is set, or `redis` is given
   `--host`, `--port` or `--url`, so its password never goes to another server.

A default in your file beats a default in the system file. Two defaults for one
type in the same file is an error.

For SSH names, your connection file wins over `~/.ssh/config`, which wins over
the system connection file. An administrator's entry never replaces your own
host alias.

## Passwords

A `password =` line is an error. Use one of these:

| Key | The password comes from |
|---|---|
| `password_file` | A file only you can read. On Unix, a group- or world-readable file is refused. |
| `password_env` | An environment variable you name. |
| `password_command` | The output of a command, such as the macOS Keychain, `secret-tool` or `op`. |

The command runs each time the connection is used, as you, without a shell (so
no pipes or `$VARIABLES`; quotes group words), with a 30 second limit. The
password is given only to the module's process. It is not kept in a shell
variable, printed, or written to history.

SSH has no password key. Keys stay in `~/.ssh` and passphrases in `ssh-agent`.

## Modules of your own

A [native module](modules.md#native-binary-modules) takes a connection type by
printing these lines in its manifest:

```text
connection: mytype host=MYMOD_HOST user=MYMOD_USER password=MYMOD_PASSWORD
connection-unset: MYMOD_URL
connection-override: --host
```

`connection:` names the type and the variable for each key. `connection-unset:`
lists further variables that would change where the module connects.
`connection-override:` lists options with which the default connection must not
apply. A module takes one type. Types other than the five above accept any key.

`via` works for your type too, if it has `host` and `port` variables and the
connection gives a `port`. The module gets `127.0.0.1` and the tunnel's port. To
keep the real host name, for example to check a certificate, add a variable for
the address: `hostaddr=MYMOD_ADDR`. `ISH_CONNECTION_VIA` holds the SSH name, so
the module can tell that the server is not on this machine. A module that lists
`via` itself (`via=MYMOD_VIA`) gets the name and no tunnel.
