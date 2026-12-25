# IntentShell

IntentShell (`ish`) is a shell for macOS, Linux and Windows, written in Rust. It runs
ordinary commands, pipelines and scripts, and wraps them in a safety and intent
layer:

- **An intent bar.** Type `?` and a goal in plain English. `ish` plans a
  concrete command, shows its risk level and an explanation, and asks before it
  runs anything. This works offline; a language model is optional.
- **Explain and dry run.** `explain` breaks a command line into plain-English
  stages with a risk level. `dryrun` previews which files a command would
  delete, overwrite or create, without touching the disk.
- **Automatic undo.** Before `rm`, `mv`, `cp`, `chmod`, `touch`, `mkdir`,
  `truncate` and output redirections change a file, the old contents go into a
  content-addressed store. `undo` puts them back.
- **Structured tables.** `files`, `procs`, `disk`, `env`, `tx` and `history`
  print tables and, with `--json`, JSON.
- **Modules, hooks and system info.** Modules are `ish` scripts or native
  programs. The bundled ones manage NGINX, Apache, PostgreSQL, MySQL and
  MariaDB, MongoDB, Redis, Docker, Kubernetes, system services, SSH and local
  git repositories, and add backups, network diagnostics and a calculator. `hook`
  lets them react to the shell, and `info` reads CPU, memory, disks, network
  and more.
- **Named connections and an activity log.** Keep SSH hosts and database
  servers [by name](connections.md), and see what each user ran in their own
  [log](logging.md).
- **A modern line editor.** Syntax highlighting that doubles as a safety check,
  history suggestions, fuzzy history search and completion, with no external
  library.

```console
$ rm report.txt
$ undo
↺ Undid tx-0003 (rm report.txt) — 1 restored, 0 removed
```

The version documented here is **0.8.0**.

## What it is not

IntentShell is not a drop-in replacement for `bash` or `sh`. Its command lines
look familiar, but blocks end with `end`, functions are declared with `fn`, and
there is no word splitting (unless you ask for it with [`set -o sh`](language/sh-mode.md)). Scripts written for POSIX shells need to keep their
own interpreter. [Differences from POSIX sh](limitations.md) lists everything
that matters.

The safety layer informs and records; it does not stop you. A command that you
type runs as typed. Confirmation is required in two places: for a *dangerous*
command proposed by the intent bar, and for a command that may change other
machines through [`conn run`](connections.md#one-command-on-many-servers).

## Where to go next

| If you want to... | Read |
|---|---|
| Install it | [Installation](install.md) |
| Try the main features in ten minutes | [Getting started](getting-started.md) |
| Write scripts | [Language overview](language/overview.md) |
| Know what a builtin does | [Builtin commands](builtins.md) |
| Understand undo | [Snapshots and undo](snapshots.md) |
| Use plain-English requests | [The intent bar](intent.md) |
| Set up and use AI | [Using AI](ai.md) |
| Extend the shell or manage a service | [Modules, hooks and system info](modules.md) |
| Change IntentShell itself | [Developer guide](development.md) |
| Set options, startup files, API keys | [Configuration](configuration.md) |
| Read this offline as man pages | [Man pages](man-pages.md) |

IntentShell is released under the GNU General Public License, version 2 only.
The source is at <https://github.com/roheim/IntentShell>.
