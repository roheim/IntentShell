# Language overview

`ish` reads input as a sequence of **statements**, parses each into a tree, and
runs them one at a time. A script can therefore define a function and call it on
the next line. This chapter covers the shape of the language; the following
pages cover [expansion](expansion.md), [arithmetic](arithmetic.md),
[pipelines and redirection](pipelines.md), [control flow and
functions](control-flow.md), and [scripts](scripts.md).

## Statements and comments

Statements are separated by newlines or semicolons. A word that *starts* with
`#` begins a comment that runs to the end of the line. A `#` inside a word, as
in `a#b`, is an ordinary character. A backslash at the end of a line joins it
with the next.

```ish
# a comment
echo one; echo two        # trailing comment
echo con\
tinued                    # prints "continued"
echo a#b                  # prints a#b
```

In the interactive shell, input keeps going on the next line while a quote or
`$(` is open, a line ends in `|`, `&&` or `||`, or a block has not been closed
with `end`.

## Quoting

| Form | Effect |
|---|---|
| `\c` | quotes the next character, also in patterns: `rm \*` removes a file called `*` |
| `'...'` | everything literal |
| `$'...'` | literal, with escapes such as `\n`, `\t`, `\x41` and `\u00e9` decoded |
| `"..."` | keeps spacing; expands `$VAR`, `${VAR}`, `$(...)` and `$((...))`. A backslash escapes only `"`, `\`, `$` and a backquote inside; before any other character it stays. |

```ish
echo 'single $HOME'        # single $HOME
echo "double $HOME"        # double /home/me
echo say \"hi\"            # say "hi"
echo "say \"hi\""          # say "hi"
```

**There is no word splitting.** A variable or command substitution always
yields exactly one word, however many spaces it holds. Only `$@` and
[lists](expansion.md#lists) give several: one for each argument or item.

```ish
files="a b c"
for f in $files do echo "[$f]" end     # prints [a b c], once
```

Quoting therefore matters for keeping text away from glob expansion, not for
protecting spaces.

## Reserved words

```text
if  then  elif  else  end  fi
for  in  do  done  while
match  try  catch
fn  return  break  continue  !
```

A reserved word is recognized in command position and where it closes the
block being parsed. For that reason, do not pass a bare `end`, `else`, `elif`,
`fi`, `do`, `done` or `catch` as an *argument* inside a block; quote it
(`'end'`) if you need the word itself.

## Simple commands

A simple command is optional assignments, a command word, arguments and
redirections:

```ish
NAME=value command arg ...
```

A line of only assignments sets shell variables:

```ish
greeting="hello world"
count=$((count + 1))
hosts=[web1 web2]          # a list
```

Assignments in front of a command go into that command's environment only:

```console
$ X=1 sh -c 'echo child=$X'; echo "after: ${X:-unset}"
child=1
after: unset
```

A shell variable is passed to child processes only if it was `export`ed or
already exists in the environment.

### How the command word is resolved

1. An **alias** of that name, unless it is quoted (`'ls'`, or `\ls` except
   on Windows, where `\` belongs to a path). The text may
   start with another alias, or with its own name (`alias ls='ls -l'`), which
   then means the command. An alias that ends in a blank makes the next word an
   alias too, as in `alias sudo='sudo '`.
2. A **function** defined with `fn`. Functions shadow builtins and programs.
3. A [**builtin**](../builtins.md).
4. An **external program**: the word itself if it contains a `/`, otherwise the
   first executable of that name in `$PATH`.
5. If automatic intent is on and the line reads like English, it is
   [planned as an intent](../intent.md#automatic-detection).
6. Otherwise: `intentshell: command not found: NAME`, status 127.

A program that is found but cannot be started gives 126; one killed by a signal
gives 128 plus the signal number.

## Intent queries

A line that starts with `?` followed by whitespace (or is only `?`) is not
parsed as shell code. The rest of the line is a goal in plain English; see
[The intent bar](../intent.md).

## Exit status

Every command has an exit status; `$?` holds that of the last one. `0` means
success. `exit [n]` ends the shell or script. Parse errors give 2, and a script
file that cannot be read gives 127.
