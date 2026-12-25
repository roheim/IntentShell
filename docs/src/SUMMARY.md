# Summary

[Introduction](introduction.md)

# Using IntentShell

- [Installation](install.md)
- [Getting started](getting-started.md)
- [Writing .ish files](writing-ish-files.md)
- [Editor support](editors.md)
- [The interactive shell](repl.md)
- [Configuration](configuration.md)
- [Logging](logging.md)
- [Named connections](connections.md)

# Language reference

- [Language overview](language/overview.md)
  - [Variables and expansion](language/expansion.md)
  - [Arithmetic](language/arithmetic.md)
  - [Pipelines, lists and redirection](language/pipelines.md)
  - [Control flow and functions](language/control-flow.md)
  - [Scripts](language/scripts.md)
  - [Running sh scripts](language/sh-mode.md)
- [Builtin commands](builtins.md)
- [Structured tables and JSON](tables.md)
- [Modules, hooks and system info](modules.md)
  - [The hook system](hooks.md)
  - [The nginx module](nginx.md)
  - [Apache HTTPD module](apache.md)
  - [The math module](math.md)
  - [The services module](services.md)
  - [The git module](git.md)
  - [The mongodb module](mongodb.md)
  - [The netdiag module](netdiag.md)
  - [The redis module](redis.md)
  - [The backup module](backup.md)
  - [The postgres module](postgres.md)
  - [The mysql module](mysql.md)
  - [The Docker and Podman module](docker.md)
  - [The Kubernetes module](kubernetes.md)
  - [The ssh module](ssh.md)
  - [The packages module](packages.md)
  - [The schedule module](schedule.md)
  - [The disk module](disk.md)
  - [The certificates and firewall module](certfw.md)
  - [The terraform module](terraform.md)
- [Differences from POSIX sh](limitations.md)

# Safety, intent and AI

- [Risk levels, explain and dry run](safety.md)
- [Snapshots and undo](snapshots.md)
- [The intent bar](intent.md)
- [Using AI](ai.md)

# Project

- [Building from source](building.md)
- [Developer guide](development.md)
- [Man pages](man-pages.md)
- [Maintaining this documentation](maintaining.md)
