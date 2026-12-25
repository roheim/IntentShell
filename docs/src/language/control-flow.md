# Control flow and functions

A **condition** is any command list. It is true when its exit status is 0. The
usual condition is the `test` builtin, or its alias `[ ... ]`; see
[Builtin commands](../builtins.md#tests-and-io). A **list** below means one or more
statements separated by newlines or semicolons. Every block is closed with
`end`.

## if

```ish
if test -f Cargo.toml then
  echo "a Rust project"
elif test -f package.json then
  echo "a Node project"
else
  echo "something else"
end
```

`elif` and `else` are optional. `fi` is accepted in place of `end`, and the word
`then` may be left out. The whole statement may be written on one line:

```ish
if test $n -gt 3 then echo big else echo small end
```

Conditions can be lists and can be negated:

```ish
if ! grep -q TODO notes.txt && test -d src then echo clean end
```

## match

`match` compares a word with patterns and runs the first part that fits:

```ish
match $file
  *.jpg, *.png then echo image
  *.tar.gz, *.zip then
    echo archive
    tar -tf $file | head
  "read me" then echo docs
  else echo other
end
```

Patterns are written as in [Globbing](expansion.md#globbing), but here `*` also
matches `/`. Several patterns for one part are separated by commas. Quoted text
and the values of variables are compared as they are.

`else` is optional and comes last. If nothing fits, `match` does nothing and its
status is 0. It fits on one line, too:

```ish
match $answer y, yes then echo "go on" else exit 1 end
```

## case

`case` is written as in `sh` and works as `match` does:

```ish
case $file in
  *.jpg|*.png) echo image ;;
  *.txt)       echo text ;;
  *)           echo other ;;
esac
```

The first pattern that fits wins. After `;&` instead of `;;` the commands of the
next pattern run too, and after `;;&` the patterns below are tried as well. Inside
`$( )`, write the pattern as `(a)`.

## [[ ... ]]

`[[ EXPRESSION ]]` tests strings, numbers and files. Its words are not split or
matched with file names, so a variable needs no quotes.

```ish
if [[ -f $f && $f == *.log ]] then echo log end
```

It has the tests of [`test`](../builtins.md#tests-and-io), with `&&`, `||`, `!`
and parentheses. `==` and `!=` take a pattern on the right; a pattern held in a
variable is plain text, as in `match`. `<` and `>` compare strings.

`=~` takes an extended regular expression on the right. The text that matched is
then in `${BASH_REMATCH[0]}`, and that of each `( )` in the items after it.
Quoted text matches as it is; the value of an unquoted variable is an
expression. Apart from the POSIX forms there are `\w`, `\d`, `\s` for a letter,
digit or `_`, a digit and a blank (in capitals: anything else), `\b` for the edge
of a word, and `\1` for the text of the first group.

```ish
if [[ $tag =~ ^v([0-9]+)\.([0-9]+)$ ]] then
  echo "major ${BASH_REMATCH[1]}, minor ${BASH_REMATCH[2]}"
end
```

For numbers there is also [`((...))`](arithmetic.md#commands), as in
`if ((n > 3)) then`.

## for

```ish
for f in *.log do
  echo "found $f"
end
```

The words after `in` are expanded, including globs and command substitutions,
and the body runs once for each result with the variable set to it. The
variable keeps its last value after the loop. `done` is accepted in place of
`end`. `for a in "$@"` visits each argument. Without `in`, it goes
through the arguments. There is also [`for ((i = 0; i < 3; i++))`](arithmetic.md#commands). Because there is no word splitting, `for w in $text` iterates once. To
loop over lines, put them in a [list](expansion.md#lists) or read them with
`while read`. The body can also be in braces on the same line, as in
`for x in a b; { echo $x; }`:

```ish
branches=[$(git branch)]
for b in $branches do echo "branch: $b" end

git branch | while read b do echo "branch: $b" end
```

## while and until

```ish
i=0
# `until` runs the body while the condition fails
while test $i -lt 3 do
  i=$((i + 1))
  echo $i
end
```

A loop runs until its condition ends it. At the prompt `Ctrl+C` stops it.

## break and continue

`break` leaves the innermost `for` or `while`; `continue` skips to its next
iteration. Both can follow `&&` or `||`. Outside a loop they do nothing.

```ish
for n in 1 2 3 4 do
  if test $n -eq 2 then continue end
  if test $n -eq 4 then break end
  echo $n
end
# prints 1 and 3
```

## Groups and subshells

`{ a; b; }` runs commands as one, to redirect or pipe them together. Put a `;`
or a new line before the `}`. `( a; b )` does the same, and then undoes what the
commands changed in the shell: variables, the environment, aliases, functions,
options and the directory. `exit` in it ends only the subshell. `$(...)` keeps
its changes to itself in the same way.

```ish
{ date; echo done; } >> log.txt
(cd build && make)          # the shell stays where it was
```

## try and set -e

A script normally goes on after a command fails. `try` stops at the first
failure and runs the `catch` part, where `$?` is the status of the command that
failed:

```ish
try
  cargo build --release
  scp target/release/app server:
  ssh server systemctl restart app
catch
  echo "deploy failed: $?" >&2
  exit 1
end
```

- When nothing fails, `catch` is skipped. When it runs, the status of the whole
  block is that of its last command.
- `catch` is optional. Without it, a failure ends only the block: the script
  goes on, and `$?` is the status of the command that failed.
- A failure inside a function called from the block counts, too.
- A failure that is tested does not count: a condition of `if` or `while`, a
  command before `&&` or `||`, and a command after `!`. Neither does any stage
  of a pipeline but the last.
- `x=$(command)` fails when the command does. Inside `$(...)` the commands run
  on after a failure.

`set -e` applies the same rule to a whole script: it ends with the status of the
first command that fails outside a `try`. `set +e` turns this off. `set -e` has
no effect at the interactive prompt or while startup files run.

## Functions

The `sh` form `name() { ...; }` works too. It has no named parameters, so it
reads `$1`, `$2` and so on, and `name() ( ... )` runs in a subshell.
`function name { ...; }` is the same.

```ish
fn greet(name, greeting)
  echo "$greeting, $name"
end

greet world Hello          # Hello, world
```

`fn NAME(PARAM, PARAM)` defines a function. Parentheses are required when there
are parameters, and parameters are separated by commas. A one-line definition
works too: `fn add(a, b) echo $((a + b)) end`.

On a call:

- Named parameters are set to the first arguments. Missing ones are empty.
- `$1`, `$2`, `$#`, `$@` and `$*` are set to all of the arguments, and `shift` changes
  only the function's copy.
- Assignments in front of the call (`LEVEL=3 build`) are visible inside the
  function.
- **Every variable change made inside the function is discarded when it
  returns.** The working directory, exported variables and files are not rolled
  back.

To hand a value back, print it and capture it, or return a status:

```ish
fn is_even(n)
  test $((n % 2)) -eq 0
end

fn fact(n)
  if test $n -le 1 then
    echo 1
  else
    prev=$(fact $((n - 1)))
    echo $((n * prev))
  end
end

is_even 4 && echo "4 is even"
echo "5! = $(fact 5)"
```

`return [n]` leaves the function with status `n`; without a number it uses the
status of the previous command. It can follow `&&` or `||`, as in
`test -f $1 || return 1`. A function with no `return` returns the status
of its last command. Functions can call themselves.

Functions are defined when the `fn` statement runs, so define a function before
you call it. They shadow builtins and programs of the same name, and appear in
tab completion.

## exit

`exit [n]` ends the shell, script or `ish -c` with status `n`, or with the
status of the previous command if `n` is omitted.

## select

`select` shows a numbered menu on standard error, reads a number and runs its
body with the item in the variable and the line in `REPLY`. It asks again until
`break` or the end of the input. `PS3` is the prompt, and an empty line shows
the menu again.

```ish
select host in web1 web2 db1 do
  if test -z "$host" then continue end
  ssh $host uptime
  break
end
```

## A longer example

```ish
#!/usr/bin/env ish
# backup.ish: copy changed files into a dated folder

dest=$HOME/backups/$(date +%F)
mkdir -p $dest

fn backup_one(file)
  if test -f $file then
    cp $file $dest/
    echo "saved $file"
  end
end

for f in *.md do
  backup_one $f
end
echo "done: $(ls $dest | wc -l) files in $dest"
```
