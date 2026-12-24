# Variables and expansion

Within a word, tilde, parameter, command-substitution and arithmetic expansion
are performed from left to right. Globbing is then applied to the result.

## Variables

```ish
name=Ada
echo $name ${name}s        # Ada Adas
echo ${missing:-default}   # default
echo ${empty:-default}     # default (also when set but empty)
```

Names consist of letters, digits and underscores and do not start with a digit.
An unset variable expands to nothing. `${NAME:-default}` is the only
parameter-expansion operator; `${#NAME}`, `${NAME#pat}` and `${NAME/a/b}` are not
supported.

Lookup order: special parameters, then the shell's own variables, then the
environment.

| Parameter | Value |
|---|---|
| `$?` | exit status of the last command |
| `$$` | process ID of the shell |
| `$#` | number of positional parameters |
| `$@` | all positional parameters, each as its own word, quoted or not; none at all when there are none |
| `$*` | all positional parameters joined by single spaces, as one word |
| `$0` | the script name, or the name given to `ish -c` (otherwise `intentshell`) |
| `$1`, `$2`, ... | positional parameters of the script, or of the running function |
| `$PWD` | the current directory |

`export NAME=value` puts a variable into the environment of child processes;
`set NAME = value` and `NAME=value` set shell variables;
`unset NAME` removes one. See [Builtin commands](../builtins.md).

## Tilde

A word that starts with `~` or `~/` expands to `$HOME`. `~user` is not
supported, and a quoted `"~"` stays literal.

## Command substitution

`$(command)` runs the command and is replaced by its standard output with
trailing newlines removed. Substitutions nest and may contain pipelines and
quotes. Backquotes are not special.

```ish
today=$(date +%F)
count=$(ls | wc -l)
echo "inner: $(echo $(echo deep))"
```

Builtins and functions work inside `$(...)` too. `exit` in it ends only the
substitution.

A line that only assigns variables has the status of its last substitution, or 0
if there is none:

```ish
page=$(curl -fsS $url) || echo "download failed"
```

## Arithmetic

`$((expression))` is replaced by the value of an integer expression. See
[Arithmetic](arithmetic.md).

## Globbing

A word with an unquoted `*`, `?` or `[` is a pattern. It is replaced by the
sorted list of matching paths. Pattern characters that come from a variable or
from quoted text are not special.

| Pattern | Matches |
|---|---|
| `*` | any run of characters in one path component |
| `?` | one character |
| `[abc]`, `[a-z]` | one character from a set or range |
| `[!abc]`, `[^abc]` | one character not in the set |
| `**` | zero or more directories, as in `**/*.rs` (to a depth of 12) |

Names that begin with a dot match only a pattern component that itself begins
with a dot, and `**` never enters hidden directories. A pattern that matches
nothing is left as it is, and there is no brace expansion (`{a,b}` stays
literal).

```console
$ echo *.txt
a1.txt a2.txt
$ echo **/*.txt
a1.txt a2.txt sub/deep.txt
$ echo "*.txt"
*.txt
$ x='*.txt'; echo $x
*.txt
```
