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
| `ssh` | `sshx` | `host` (required), `user`, `port`, `key`, `jump` |
| `postgres` | `pgdb` | `host`, `port`, `user`, `database`, `sslmode`, `sslrootcert` |
| `mysql` | `mydb` | `host`, `port`, `user`, `socket`, `ssl_ca` |
| `mongodb` | `mdb` | `host`, `port`, `user`, `authdb`, `tls`, `tls_ca` |
| `redis` | `redis` | `host`, `port`, `user`, `database` (a number) |

The database types also take `default = yes` and one password key (below). An
unknown key is an error.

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

`sshx connect`, `sshx tunnel add` and `sshx key copy` take SSH connection names.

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
