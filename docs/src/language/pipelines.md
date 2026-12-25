# Pipelines, lists and redirection

## Pipelines

`a | b | c` connects standard output to standard input from left to right.
Builtins, functions, aliases, blocks and external programs can be mixed freely.
A newline is allowed after the `|`.

```ish
printf 'b\na\nc\n' | sort | head -1      # a
files --json | grep size
cat hosts.txt | while read h do ping -c1 $h end
for n in 3 1 2 do echo $n end | sort
```

- Builtins, functions and blocks run inside the shell. In the **last** stage they
  can set variables that are still there afterwards, so a `while read` loop can
  count. `exit`, `return` and `break` in an earlier stage end only that stage.
- Between two stages that run inside the shell, the first finishes before the
  second starts. Output to a program streams.
- A loop stops when the program reading its output exits, as in
  `while true do echo y end | head -1`.
- A program in a `while read` loop shares the loop's input. One that reads its
  standard input, such as `ssh`, takes the remaining lines; give it
  `< /dev/null`.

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

Either side can also be a block, `return`, `break` or `continue`:

```ish
fn load(file)
  test -f $file || return 1
  cat $file
end
```

### Background jobs

`command &` starts one external command in the background and prints
`[id] pid  command`. Builtins, functions, pipelines and lists cannot run in the
background; they run in the foreground. `jobs` lists the running jobs, `fg
[%id]` waits for one, `wait` waits for them all, `kill %id` ends one, and
finished jobs are announced before the next prompt. As in `sh`, a job reads
nothing from the terminal. On Linux and macOS each job has a process group of its
own, so `Ctrl+C` on a later command leaves it running.
Background commands are not covered by [automatic snapshots](../snapshots.md).

## Redirection

| Operator | Effect |
|---|---|
| `> file` | write standard output to `file`, truncating it |
| `>> file` | append standard output |
| `< file` | read standard input from `file` |
| `2> file`, `2>> file` | write or append standard error |
| `&> file`, `&>> file` | write or append both standard output and standard error |
| `2>&1` | send standard error to where standard output goes |
| `>&2` (or `1>&2`) | send standard output to where standard error goes |

Redirections work on builtins, functions, aliases and blocks as well as
programs. For a block they follow the closing word:

```ish
while read line do echo "> $line" end < notes.txt
if test -d src then ls src end > listing.txt
echo "missing file" >&2
```

The target word is
expanded (variables, `~`, command substitution) but not globbed. Other file
descriptor numbers (`3>`) are a parse error. `a |& b` pipes both outputs.

### Here-documents and here-strings

```ish
cat <<EOF > config
user = $USER
EOF

read first <<< "$line"
```

`<<WORD` feeds the following lines, up to a line that is just `WORD`, to the
command. Variables and `$(...)` in them are expanded unless `WORD` is quoted
(`<<'EOF'`). `<<-WORD` removes leading tabs. `<<< text` feeds one line.

Redirections apply from left to right, as in POSIX: `cmd > out.txt 2>&1` sends
both streams to the file (so does `cmd &> out.txt`), `cmd 2>&1 | less` pipes
both, and `cmd 2>&1 > /dev/null | less` pipes only the errors.

The writing redirections `>`, `>>`, `&>` and `&>>` take part in
[automatic snapshots](../snapshots.md), so overwriting a file with `>` can be
undone.
