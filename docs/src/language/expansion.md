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
An unset variable expands to nothing.

Lookup order: special parameters, then the shell's own variables, then the
environment.

| Parameter | Value |
|---|---|
| `$?` | exit status of the last command |
| `$$` | process ID of the shell |
| `$!` | process ID of the last background job |
| `$RANDOM` | a new number from 0 to 32767 each time |
| `$SECONDS` | seconds since the shell started |
| `$UID`, `$PPID` | the user's and the parent process's ID (not on Windows) |
| `$#` | number of positional parameters |
| `$-` | the letters of the options in effect: `e`, `i`, `u`, `x` and so on |
| `$@` | all positional parameters, each as its own word, quoted or not; none at all when there are none |
| `$*` | all positional parameters as one word, joined by the first character of `$IFS` or by spaces |
| `$LINENO` | the line of the script that is running |
| `$FUNCNAME`, `$BASH_SOURCE`, `$BASH_LINENO` | the function that runs, the file it is in and the line it was called from; as lists, as in `${FUNCNAME[1]}`, also those around it |
| `$0` | the script name, or the name given to `ish -c` (otherwise `intentshell`) |
| `$1`, `$2`, ... | positional parameters of the script, or of the running function |
| `$PWD` | the current directory |

`export NAME=value` puts a variable into the environment of child processes;
`set NAME = value` and `NAME=value` set shell variables;
`unset NAME` removes one. See [Builtin commands](../builtins.md).

## String operators

| Form | Result |
|---|---|
| `${#NAME}` | the number of characters in the value |
| `${NAME#pattern}`, `${NAME##pattern}` | the value without the shortest or the longest start that matches |
| `${NAME%pattern}`, `${NAME%%pattern}` | the value without the shortest or the longest end that matches |
| `${NAME/pattern/text}`, `${NAME//pattern/text}` | the value with the first match or every match replaced; without `/text` the match is removed |
| `${NAME/#pattern/text}`, `${NAME/%pattern/text}` | the same, but only at the start or at the end |
| `${NAME:-text}` | the value, or `text` if the variable is unset or empty |
| `${NAME:=text}` | the same, and the variable is set to `text` |
| `${NAME:+text}` | `text` if the variable is set and not empty, otherwise nothing |
| `${NAME:?message}` | the value; if it is unset or empty, print `message` and end the script |
| `${NAME-text}`, `${NAME=text}`, `${NAME+text}`, `${NAME?message}` | the same four, but a variable that is set and empty counts as set |
| `${NAME:offset}`, `${NAME:offset:length}` | part of the value (items of a list), counting from 0; negative numbers count from the end, written `${NAME: -3}` |
| `${NAME^^}`, `${NAME,,}` | the value in upper or lower case |
| `${NAME^}`, `${NAME,}` | the same for the first character only |
| `${NAME^^pattern}`, `${NAME,,pattern}` | the same for the characters that match the pattern |
| `${!NAME}` | the value of the variable whose name is in `NAME` |
| `${!PREFIX*}`, `${!PREFIX@}` | the names of all variables that start with `PREFIX` |
| `${NAME@Q}` | the value in quotes, so that the shell reads it back unchanged; `$'...'` if it has line ends or other control characters |
| `${NAME@A}` | a command that makes the variable again, such as `declare -i n='3'`; `${a[@]@A}` does so for a list |
| `${NAME@a}` | the letters of `declare` that apply to it: `a` for a list, `A` for one with names as keys, `i`, `l`, `r`, `u`, `x` |
| `${NAME@E}` | the value with escapes such as `\n` decoded, as in `$'...'` |
| `${a[@]@K}`, `${a[@]@k}` | the keys and items of a list, as one text with the items quoted, or as separate words |
| `${NAME@U}`, `${NAME@L}`, `${NAME@u}` | upper case, lower case, first character in upper case |

```ish
file=/srv/photos/cat.jpeg
echo ${file##*/}            # cat.jpeg
echo ${file%/*}             # /srv/photos
echo ${file%.*}.png         # /srv/photos/cat.png
echo ${#file}               # 20
echo ${file/photos/art}     # /srv/art/cat.jpeg

for f in *.txt do mv "$f" "${f%.txt}.md" end
```

A pattern is written as in [Globbing](#globbing), but here `*` also matches `/`.
Quoted characters and the values of variables are plain text in it, so
`${name#"*"}` removes a real `*`. A `/` in the pattern itself needs a
backslash: `${path//\//:}`. The pattern and the text may contain variables,
`$(...)` and further `${...}`.

Any other `${...}` is a parse error.

## Braces

Unquoted braces with a comma or a range make several words, before anything
else is expanded:

```ish
echo file{1,2}.txt      # file1.txt file2.txt
echo {1..5}             # 1 2 3 4 5
echo {08..10} {a..e..2} # 08 09 10 a c e
```

Braces without either, such as the `{}` of `find -exec`, and quoted braces stay
as they are. Assignments do not expand them.

## Lists

```ish
hosts=[web1 web2 "db 1"]
for h in $hosts do echo "checking $h" end

echo ${#hosts}              # 3
echo ${hosts[0]}            # web1
echo ${hosts[-1]}           # db 1
hosts=[$hosts web3]         # add an item
```

A list is assigned with `NAME=[item item ...]`, without spaces around the `=`.
Line breaks and comments are allowed between the brackets.

- `$hosts` gives one word for each item, and `"$hosts"` one word with all items
  joined by spaces.
- `${hosts[N]}` is a single item. `N` counts from 0, or back from the end if it
  is negative, and can be any [arithmetic](arithmetic.md) expression. An item
  that does not exist is empty.
- `${#hosts}` is the number of items. The other
  [string operators](#string-operators) work on every item: `${files%.txt}`.
- Inside the brackets, patterns become file names, `$other` adds the items of
  another list, and `$(command)` adds one item for each line of output:

```ish
branches=[$(git branch --format='%(refname:short)')]
echo "${#branches} branches, first: ${branches[0]}"
```

The way `bash` writes them works too, and makes the same lists:

```ish
hosts=(web1 web2 "db 1")
hosts[1]=web9               # change one item
hosts+=(web3)               # add items
for h in "${hosts[@]}"; do echo "$h"; done
echo "${#hosts[@]} hosts, at ${!hosts[@]}"
unset 'hosts[0]'            # remove one
```

- `"${hosts[@]}"` is one word for each item, also inside double quotes, and
  `"${hosts[*]}"` one word, joined with the first character of `IFS`.
- `${hosts[@]:1:2}` and the other string operators work on the items, and
  `${hosts[1]:-none}` on a single one.
- In arithmetic an item is written `hosts[i]`, without `$`.
- A list has no gaps. Setting an item far behind the end fills the places in
  between with empty items, and the items after a removed one move up.
- `$hosts` means all items, where `bash` takes the first one.

### Names as keys

```ish
declare -A port=([web]=80 [db]=5432)
port[cache]=6379
echo ${port[db]}
for name in "${!port[@]}"; do echo "$name: ${port[$name]}"; done
```

`declare -A NAME` makes a list whose items have names instead of numbers. They
keep the order in which they were added. `[[ -v port[db] ]]` asks if there is
such a key.

### References

`declare -n NAME=OTHER` makes `NAME` stand for the variable `OTHER`. In a
function this is how a result gets to the caller, since other changes to
variables end with the function:

```ish
fn split(text, into)
  local -n parts=$into
  IFS=: read -r -a parts <<< "$text"
end
split a:b:c items
echo ${items[1]}            # b
```

Only a value that both starts with `[` and ends with `]` is a list: `x=[ab]*`
stays text. Quote other values of that form, such as `HOST="[::1]"`. Outside an
assignment brackets are ordinary characters: write `for h in web1 web2 do`,
without them.

`export hosts` passes the items to programs joined by spaces. Assign the list
first; `export hosts=[a b]` is an error. After `declare`, `local` and
`readonly` a list is written in parentheses: `local parts=(a b)`.

## Tilde

A word that starts with `~` or `~/` expands to `$HOME`. `~user` is the home
directory of that user (not on Windows), `~+` the current directory and `~-`
the previous one. A quoted `"~"` stays literal, and so does the name of a user
who does not exist.

## Command substitution

`$(command)` runs the command and is replaced by its standard output with
trailing newlines removed. Substitutions nest and may contain pipelines and
quotes. `` `command` `` means the same, also inside double quotes; escape or
single-quote a backquote that is meant as text.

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

## Process substitution

`<(command)` becomes the name of a file that holds what `command` prints, and
`>(command)` of one that `command` reads:

```ish
diff <(sort a.txt) <(sort b.txt)
while read line do echo $line end < <(git branch)
make 2>&1 | tee >(grep -i warning > warnings.txt)
```

The command runs at the same time, in a subshell. On Windows the file is a
temporary one: the command of `<(command)` runs to its end first, and that of
`>(command)` runs after the one that writes.

## Arithmetic

`$((expression))` is replaced by the value of an expression. See
[Arithmetic](arithmetic.md).

## Globbing

A word with an unquoted `*`, `?` or `[...]` is a pattern. It is replaced by the
sorted list of matching paths. Pattern characters that come from a variable,
are quoted or follow a backslash are not special: `rm \*` and `rm "*"` remove a
file called `*`.

| Pattern | Matches |
|---|---|
| `*` | any run of characters in one path component |
| `?` | one character |
| `[abc]`, `[a-z]` | one character from a set or range |
| `[!abc]`, `[^abc]` | one character not in the set |
| `[[:digit:]]`, `[[:alpha:]_]` | one character of a class: `alnum`, `alpha`, `blank`, `cntrl`, `digit`, `graph`, `lower`, `print`, `punct`, `space`, `upper` or `xdigit` |
| `@(a\|b)` | one of the patterns between the `\|` |
| `?(a\|b)`, `*(a\|b)`, `+(a\|b)` | the same at most once, any number of times, or at least once |
| `!(a\|b)` | anything but these: `rm !(*.c\|*.h)` keeps the sources |
| `**` | zero or more directories, as in `**/*.rs` (to a depth of 12); at the end of a pattern, all files and directories below |

At the start of a command, `!(` is not a pattern: `!(command)` turns the
status of a subshell around.

A pattern that ends in `/`, such as `*/`, matches only directories.

Names that begin with a dot match only a pattern component that itself begins
with a dot, and `**` never enters hidden directories. A pattern that matches
nothing is left as it is. [`shopt`](../builtins.md#options-of-shopt) changes these
rules: `shopt -s nullglob` drops such a pattern, and `dotglob` includes hidden
names.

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
