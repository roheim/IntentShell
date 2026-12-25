# Writing .ish files

A `.ish` file is a plain text file of IntentShell commands, run top to bottom.
This page builds one step by step and lists the traps that catch people who
come from `sh` or `bash`. The [language reference](language/overview.md) has
the full rules. For syntax colors in VS Code, see [Editor support](editors.md).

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
| `$@` | all of them, each as its own word |
| `$*` | all of them, joined into one word |

```ish
for a in "$@" do
  echo "argument: $a"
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

Unless the script has [`set -o sh`](language/sh-mode.md), a variable is never split into several words, so `$file` stays one argument even
when the name has spaces.

A few forms take a value apart, which saves calls to `basename` or `sed`:

```ish
file=photos/cat.jpeg
echo ${file##*/}             # cat.jpeg: without everything up to the last /
echo ${file%.*}              # photos/cat: without the extension
echo ${file/cat/dog}         # photos/dog.jpeg
echo ${#file}                # 15: the length
```

A list holds several values:

```ish
hosts=[web1 web2 db1]
hosts=[$hosts db2]           # add one
echo "${#hosts} hosts, the first is ${hosts[0]}"
for h in $hosts do echo "checking $h" end
```

See [Variables and expansion](language/expansion.md).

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

`test` has no `-a` or `-o`, so join two tests with `&&` or `||`.

To compare one value with several patterns, use `match`:

```ish
match $1
  start, restart then echo "starting"
  *.conf then echo "a configuration file"
  else echo "usage: $0 start|restart|FILE.conf"
end
```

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

A `for` loop gets one item per word you write, per file a pattern matches or per
item of a list. It does **not** split a variable or `$(...)` into lines. To go
through the lines of a command's output, make them a list:

```ish
users=[$(cut -d: -f1 /etc/passwd)]
for u in $users do echo "user: $u" end
```

For a file, or for output that is long or slow to arrive, use `while read`:

```ish
printf 'alpha\nbeta\n' > names.txt

count=0
while read line do
  count=$((count + 1))
  echo "$count: $line"
end < names.txt

ls | while read name do echo "entry: $name" end
```

Variables set in the loop are still there after it.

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
capturing with `$(...)`, or with `return N` for a status. A function's output can
also be piped or redirected like that of any command.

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

A script **keeps going** after a failed command. Put `set -e` at the top to end
it at the first failure instead, or use `try` around the steps that belong
together:

```ish
try
  mkdir -p build
  cp -r src build/
  tar -czf app.tar.gz build
catch
  echo "packaging failed with status $?" >&2
  exit 1
end
```

[Control flow](language/control-flow.md#try-and-set--e) describes what counts as
a failure. You can also check single commands:

```ish
fn die(message)
  echo "$message" >&2
  exit 1
end

mkdir -p build || die "cannot create build/"
cd build || die "cannot enter build/"
```

- `$?` holds the status of the last command.
- `x=$(cmd)` has the status of `cmd`, so `x=$(cmd) || die "cmd failed"` works.
- `exit N` ends the script with status `N`. Inside `$(...)` it only leaves the
  substitution, so call `die` outside of it.
- To keep a command's error output in a file, use `cmd &> log.txt`.
- A syntax error anywhere means nothing in the file runs, and the status is 2.

## Finding mistakes

`ish check` looks for mistakes without running anything: unclosed blocks, forms
that only work in `bash`, tests that are always false, misspelled names and more.

```console
$ ish check hello.ish
hello.ish: no mistakes found
```

See [Checking a script](language/scripts.md#checking-a-script).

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
| `$a` for the first item of an array | `${a[0]}`, because `$a` is every item |
| `for x in $words` | a list, `words=[a b c]`, because text is not split |
| `count=$((count + 1))` in a function, for the caller | `declare -g count=...`, or print the value |
| `function name { ... }` | `fn name() ... end` or `name() { ... }` |
| `read -ra parts` | `read -a parts` |

The first line is a matter of style. To keep the others as they are in a script
from `sh`, start it with [`set -o sh`](language/sh-mode.md), which covers `$a`,
splitting and the variables of functions.

More in [Differences from POSIX sh](limitations.md). If a script must also run
where `ish` is not installed, write it for `sh` instead.
