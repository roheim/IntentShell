# Scripts

An IntentShell script is a text file of statements, by convention named
`*.ish`. For a step-by-step guide, see [Writing .ish files](../writing-ish-files.md).
Run it by naming it:

```console
$ ish script.ish arg1 arg2
```

`$0` is the script path and `$1`, `$2`, ... are the arguments. To run a
script directly, start it with a shebang line and make it executable. The `#`
makes the shebang a comment for `ish`:

```ish
#!/usr/bin/env ish
echo "hello, ${1:-world}"
```

```console
$ chmod +x hello.ish
$ ./hello.ish Ada
hello, Ada
```

Other ways to run code:

| Invocation | Meaning |
|---|---|
| `ish script.ish args...` | run a file |
| `ish -c 'commands' [name [args...]]` | run a string; `name` becomes `$0` |
| `echo 'commands' \| ish` | run standard input as a script |
| `source file` or `. file` | run a file in the **current** shell, so its functions and variables stay |

## Behavior to know about

- **Some startup files run first.** `~/.intentshellrc` and
  `~/.intentshell/config.intentshell` run before every script, `ish -c` and piped
  input (`~/.ishrc` does not: it is for interactive shells). A script can
  therefore depend on what those two define. For a clean run use
  `ish --norc script.ish`. See [Configuration](../configuration.md#startup-files).
- **Plans are not run.** In a script, a [`?` goal](../intent.md) is printed as a
  plan and never executed.
- **No confirmation prompts.** Commands run as written. Automatic snapshots
  still apply, which you can see with `tx` after the run. The one exception is a
  dangerous [`conn run`](../connections.md#one-command-on-many-servers), which
  needs `--yes`.
- **Exit status.** The script's status is that of its last statement, or the
  value given to `exit`. A parse error gives 2; a missing script file gives 127.
- **A parse error stops everything.** The whole file is parsed before anything
  runs, so a syntax error means no statement at all executes.
- **Piped input** is read to the end and run as one script; it is not
  interactive.

## Exit codes in practice

```ish
#!/usr/bin/env ish
if ! test -d "$1" then
  echo "not a directory: $1"
  exit 2
end
cd "$1"
rm -f *.tmp
echo "cleaned $1"
```

## The project's own test script

`tests/features.ish` in the source tree is a long, real-world example. It runs
about three hundred checks of the language, the builtins, the safety layer and
the offline planner, and prints PASS or FAIL for each:

```console
$ INTENTSHELL_HOME=$(mktemp -d) ish tests/features.ish
```

`INTENTSHELL_HOME` is required; the script refuses to run without it, so that
snapshots and history do not land in your real state directory. Set `ISH_BIN`
to test a binary other than the first `ish` on `PATH`. The script is worth
reading for idioms: it records results in a file because function variables do
not survive the call, and it uses functions such as `check`, `eq` and `has` to
build assertions.
