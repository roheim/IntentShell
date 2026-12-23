# Writing .ish files

A `.ish` file is a plain text file of IntentShell commands, run top to bottom.
This page builds one step by step and lists the traps that catch people who
come from `sh` or `bash`. The [language reference](language/overview.md) has
the full rules.

## Your first script

Save this as `hello.ish`:

```ish
#!/usr/bin/env ish
# hello.ish: greet someone
echo "hello, ${1:-world}"
```

Run it by naming it, or make it executable and run it directly (Linux and
macOS):

```console
$ ish hello.ish
hello, world
$ chmod +x hello.ish
$ ./hello.ish Ada
hello, Ada
```

The first line tells the system to run the file with `ish`. To `ish` itself it
is a comment, like any word starting with `#`.

Use `ish --norc script.ish` while you write. Without it, your
[startup files](configuration.md#startup-files) run first, and a script can come
to depend on something only your machine has.

## Arguments

| In a script | Meaning |
|---|---|
| `$0` | the script's path |
| `$1`, `$2`, ... | the arguments |
| `$#` | how many there are |
| `$@` | all of them, joined into **one** word |

Because `$@` is one word, `for a in "$@"` runs once. To visit each argument, use
`shift`:

```ish
while test $# -gt 0 do
  echo "argument: $1"
  shift
end
```

Check for required arguments near the top:

```ish
if test $# -lt 1 then
  echo "usage: $0 DIRECTORY"
  exit 2
end
```

## Variables

```ish
name=Ada
greeting="hello $name"       # double quotes expand variables
price='$5'                   # single quotes do not
today=$(date +%F)            # the output of a command
total=$((2 + 3 * 4))         # integer arithmetic
editor=${EDITOR:-vi}         # a default if unset or empty
echo "$greeting, $price, $today, $total, $editor"
```

A variable is never split into several words, so `$file` stays one argument even
when the name has spaces. The default in `${NAME:-default}` is taken as plain
text, so a `$HOME` inside it is not expanded. See [Variables and expansion](language/expansion.md).

## Decisions

A condition is a command, true when it succeeds. Blocks close with `end`:

```ish
if test -d src then
  echo "found a source directory"
elif test -f Makefile then
  echo "found a Makefile"
else
  echo "neither"
end

test -f notes.txt || echo "no notes yet"
```

There is no `case`; use an `elif` chain. `test` has no `-a` or `-o`, so join two
tests with `&&` or `||`.

## Loops

```ish
for f in *.log do
  if test -f "$f" then echo "log: $f" end
end

i=1
while test $i -le 3 do
  echo "pass $i"
  i=$((i + 1))
end
```

The `test -f` matters: a pattern that matches nothing stays as typed, so without
matches the loop runs once with `f` set to `*.log`.

A `for` loop gets one item per word you write or per file a pattern matches. It
does **not** split a variable or `$(...)` into lines. To go through a file line
by line, count the lines and pick each one:

```ish
printf 'alpha\nbeta\n' > names.txt

total=$(wc -l < names.txt)
i=1
while test $i -le $total do
  line=$(sed -n ${i}p names.txt)
  echo "$i: $line"
  i=$((i + 1))
end
```

Do not write `while read line do ... end < names.txt` or `cat names.txt | while
...`. A redirection after `end` and a pipe into a loop do not work.

## Functions

```ish
fn area(width, height)
  echo $((width * height))
end

size=$(area 3 4)
echo "area is $size"
```

Parameters are named and separated by commas. **Variables changed inside a
function are lost when it returns.** Hand results back by printing them and
capturing with `$(...)`, or with `return N` for a status:

```ish
fn is_empty(dir)
  test -z "$(ls -A $dir)"
end

mkdir -p scratch
if is_empty scratch then echo "scratch is empty" end
```

Define a function above the first line that calls it.

## Asking questions

```ish
read -p "Continue? [y/N] " answer
if test "$answer" != y then
  echo "stopped"
  exit 1
end
```

## When something fails

A script **keeps going** after a failed command, and `set -e` does nothing.
Check the commands that matter:

```ish
fn die(message)
  sh -c 'echo "$1" >&2' _ "$message"   # write to standard error
  exit 1
end

mkdir -p build || die "cannot create build/"
cd build || die "cannot enter build/"
```

- `$?` holds the status of the last command.
- `exit N` ends the script with status `N`. This is also true inside `$(...)`,
  where `sh` would only leave the substitution.
- To keep a command's error output in a file, use `cmd &> log.txt`. `>&2` is not
  supported, hence the `sh -c` in `die`.
- A syntax error anywhere means nothing in the file runs, and the status is 2.

## Staying safe

A script runs without confirmation prompts. Before running a risky line, look at
it from your prompt:

```console
$ ish --explain 'rm -rf build'
$ ish --dry-run 'rm *.log'
```

Changes made by commands such as `rm` and by `>` are
[snapshotted](snapshots.md) automatically, within size limits. After a script
run, `tx` lists what was recorded and `undo` rolls back the latest entry.

## A complete script

```ish
#!/usr/bin/env ish
# tidy.ish: move *.log files from a directory into a dated folder
#   usage: tidy.ish DIRECTORY

if test $# -ne 1 then
  echo "usage: $0 DIRECTORY"
  exit 2
end
if ! test -d "$1" then
  echo "not a directory: $1"
  exit 2
end

cd "$1"
dest=old-logs/$(date +%F)
moved=0

for f in *.log do
  if test -f "$f" then
    mkdir -p $dest
    mv "$f" $dest/ && moved=$((moved + 1))
  end
end

echo "moved $moved file(s)"
```

## Other kinds of .ish files

The same language is used in places besides scripts you run yourself:

| File | What it is for |
|---|---|
| `~/.ishrc` | aliases, functions and settings for your interactive shell. See [Configuration](configuration.md#startup-files). |
| a shared library file | functions for several scripts. Load it with `source FILE` (or `. FILE`) so they stay defined. |
| `NAME.ish` or `NAME/module.ish` in a module directory | a [module](modules.md): functions, hooks and info providers you can load, unload and share. `module new NAME` writes a template. |

To load a library that sits next to your script:

```ish
here=$(dirname "$0")
source "$here/lib.ish"
```

## Checklist for sh users

| You might write | Write instead |
|---|---|
| `fi`, `done` | `end` (`fi` and `done` are also accepted) |
| `name() { ...; }` | `fn name(a, b) ... end` |
| `case` | `if` / `elif` |
| `for a in "$@"` | `while test $# -gt 0` with `shift` |
| `set -e` | `command \|\| die "message"` |
| `echo oops >&2` | `sh -c 'echo "$1" >&2' _ "oops"` |
| `<<EOF` here-documents | `printf` or several `echo` lines |

More in [Differences from POSIX sh](limitations.md). If a script must also run
where `ish` is not installed, write it for `sh` instead.
