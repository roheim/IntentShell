# Man pages

IntentShell ships eight manual pages. They contain the same material as this
book, in the form `man` expects, and are installed by the RPM, DEB and
Arch packages and included in the macOS tarball.

| Page | Contents |
|---|---|
| `ish(1)` | Command-line options, invocation modes, startup files, exit status, files |
| `ish-language(7)` | Syntax and semantics of the command language |
| `ish-builtins(7)` | Every builtin command and the structured table builtins |
| `ish-safety(7)` | Risk levels, `explain`, `dryrun`, automatic snapshots, `undo`, the store |
| `ish-intent(7)` | The intent bar, offline planner, AI providers, `ai chat`, automatic detection |
| `ish-modules(7)` | Modules, hooks, and the `info` system facts |
| `ish-repl(7)` | Prompt, key bindings, history, completion, highlighting |
| `ish-config(5)` | Environment variables, startup files, connection and AI settings files, the state directory |

```console
$ man ish
$ man 7 ish-language
$ man -k intentshell      # needs the man database to be rebuilt after install
```

## Reading them without installing

From a source checkout, use `man -l` (Linux, groff `man-db`) or pass the file to
`man` (macOS and BSD):

```console
$ man -l man/ish.1               # Linux
$ man man/ish.1                  # macOS
$ mandoc man/ish.1 | less        # anywhere mandoc is installed
$ groff -man -Tutf8 man/ish.1 | less -R
```

## Format

The pages are written in `man(7)` macros (not `mdoc`), so that they render the
same with groff on Linux and with mandoc on macOS and BSD. They are plain roff
source files in `man/`, with no build step and no generator. Check them with:

```console
$ mandoc -Tlint man/*
$ groff -man -Tutf8 -ww -z man/*      # silent when clean
```

`docs/check-docs.sh` runs those checks if the tools are installed.
