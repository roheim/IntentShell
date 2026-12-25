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
| `a &` | run `a` in the background |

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

`command &` runs a command in the background and prints `[id] pid  command`.
A single program is started as it is. Builtins, functions, pipelines, lists
and blocks run in a copy of the shell, so what they change stays there. `jobs`
lists the jobs, `wait` waits for them, `kill %id` ends one with all its
processes, and finished jobs are announced before the next prompt.

At the prompt on Linux and macOS, `Ctrl+Z` stops the program in the
foreground. `fg` brings it back and `bg` lets it go on in the background. A
background job that reads from the terminal is stopped until `fg` gives it the
terminal. Leaving the shell with stopped jobs takes a second `exit`. In
scripts a background job reads nothing from the terminal.

In a pipeline, `Ctrl+Z` stops programs that follow builtins such as `history`
or `files`, as in `history | less`. It does nothing for the programs of
`$(...)`, and of a pipeline with a function, a block or a builtin such as
`read` in it, because the shell itself is busy there.

On Windows there is no job control: `Ctrl+Z` does nothing. A builtin, function,
list or block in the background runs in a new `ish` that is given the
variables, functions, aliases and options.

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
| `>\| file` | like `>`, also when `set -C` protects existing files |
| `<> file` | open `file` for reading and writing |
| `N> file`, `N< file`, `N>> file`, ... | the same for descriptor `N`, from 0 to 99 |
| `N>&M`, `N<&M` | make descriptor `N` the same as `M` |
| `N>&-`, `N<&-` | close descriptor `N` |
| `{name}> file` | open `file` as a free descriptor from 10 on and put its number into the variable `name`; also before the other operators. It stays open until `exec {name}>&-` |
Redirections work on builtins, functions, aliases and blocks as well as
programs. For a block they follow the closing word:

```ish
while read line do echo "> $line" end < notes.txt
if test -d src then ls src end > listing.txt
echo "missing file" >&2
```

The target word is
expanded (variables, `~`, command substitution) but not globbed. `a |& b` pipes
both outputs.

### Other descriptors

`exec` with only redirections keeps them, so a file can stay open for several
commands:

```ish
exec 3> report.txt
echo "first" >&3
echo "second" >&3
exec 3>&-

while read -u 4 host do ssh $host uptime end 4< hosts.txt
```

The second example leaves standard input to `ssh`. Descriptors that the shell
was started with can be used as well. On Windows programs do not get the
descriptors from 3 on (the shell's own commands do), and closing 0, 1 or 2
connects them to nothing instead.

`{name}>` lets the shell choose a number that is free, so that functions do not
get in each other's way:

```ish
exec {log}>> run.log
echo "started" >&$log
exec {log}>&-
```

### Talking to a command

`coproc` starts a command in the background and holds both its input and its
output. `${COPROC[1]}` is the descriptor to write to, `${COPROC[0]}` the one to
read from, and `$COPROC_PID` the process:

```ish
coproc bc -l
echo "scale=3; 10 / 3" >&${COPROC[1]}
read answer <&${COPROC[0]}
echo $answer                  # 3.333
exec {COPROC[1]}>&-           # no more input, so bc ends
```

`coproc NAME { ...; }` uses another name, for several at a time; a name needs a
block after it. Many programs hold their output back until there is a lot of it
when it does not go to a terminal, so `read` can wait forever. The descriptors
stay open until `exec` closes them, and subshells and programs do not get them.
Windows has no `coproc`.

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

The writing redirections, such as `>`, `>>` and `&>`, take part in
[automatic snapshots](../snapshots.md), so overwriting a file with `>` can be
undone.
