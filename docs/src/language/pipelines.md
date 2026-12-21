# Pipelines, lists and redirection

## Pipelines

`a | b | c` connects standard output to standard input from left to right.
Builtins and external programs can be mixed freely. A newline is allowed after
the `|`.

```ish
printf 'b\na\nc\n' | sort | head -1      # a
files --json | grep size
```

The status of a pipeline is that of its **last** command; failures of earlier
stages are ignored. A `!` in front of a pipeline negates its status (0 becomes
1, anything else becomes 0):

```ish
! grep -q secret config && echo "no secret found"
```

## Lists

| Form | Meaning |
|---|---|
| `a ; b`, or a newline | run `a`, then `b` |
| `a && b` | run `b` only if `a` succeeded |
| `a \|\| b` | run `b` only if `a` failed |
| `a &` | start a single external command in the background |

`&&` and `||` have the same precedence and are evaluated left to right, so
`false && echo x || echo y` prints `y`. A newline is allowed after either.

### Background jobs

`command &` starts one external command in the background and prints
`[id] pid  command`. Builtins, functions, pipelines and lists cannot run in the
background; they run in the foreground. `jobs` lists the running jobs, `fg
[%id]` waits for one, and finished jobs are announced before the next prompt.
Background commands are not covered by [automatic snapshots](../snapshots.md).

## Redirection

| Operator | Effect |
|---|---|
| `> file` | write standard output to `file`, truncating it |
| `>> file` | append standard output |
| `< file` | read standard input from `file` |
| `2> file`, `2>> file` | write or append standard error |
| `&> file`, `&>> file` | write or append both standard output and standard error |
| `2>&1` | send standard error to the shell's own standard output |

Redirections work on builtins as well as programs. The target word is
expanded (variables, `~`, command substitution) but not globbed. Other file
descriptor numbers, here-documents and here-strings are not supported.

> **`2>&1` is not POSIX here.** It points standard error at the *shell's*
> standard output, so it does not follow a `>` or `|` on the same command:
> `cmd > out.txt 2>&1` leaves the error output on the terminal, and
> `cmd 2>&1 | less` does not feed errors into `less`. Use `&>` to capture both
> streams in a file. Inside `$(...)` the shell's standard output *is* the
> substitution, so `x=$(cmd 2>&1)` works as expected.

The writing redirections `>`, `>>`, `&>` and `&>>` take part in
[automatic snapshots](../snapshots.md), so overwriting a file with `>` can be
undone.
