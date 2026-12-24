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

## for

```ish
for f in *.log do
  echo "found $f"
end
```

The words after `in` are expanded, including globs and command substitutions,
and the body runs once for each result with the variable set to it. The
variable keeps its last value after the loop. `done` is accepted in place of
`end`. `for a in "$@"` visits each argument. A `for` without `in` is a parse
error. Because there is no word splitting, `for w in $text` iterates once; to
loop over lines or words, list them out, use globs, or read them with `while
read`:

```ish
git branch | while read b do echo "branch: $b" end
```

## while

```ish
i=0
while test $i -lt 3 do
  i=$((i + 1))
  echo $i
end
```

A loop that would run more than a million times is stopped with an error.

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

## Functions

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
