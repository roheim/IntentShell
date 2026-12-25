# Running sh scripts

`ish` understands the block endings, functions, tests and arrays of `sh` and
`bash`, but [a few rules differ on purpose](../limitations.md#deliberate-differences).
`set -o sh` turns on the rules of `sh` for those:

```sh
#!/usr/bin/env ish
set -o sh

hosts="web1 web2"
count=0
visit() {
  count=$((count + 1))
  echo "visiting $1"
}
for host in $hosts; do visit $host; done
echo "$count hosts"
```

This visits both hosts and prints `2 hosts`. Without the option the loop runs
once, and `count` stays 0.

`set +o sh` goes back. `set -o posix` turns the option on too. `ish --sh script.sh` turns the option on for a script
without changing it, and `ish --sh -c '...'` for one command line.

## What the option changes

| | Without | With `set -o sh` |
|---|---|---|
| `$var`, `${var}` and `$(command)` without quotes | one word each, or one per item of a list | split into words at the characters of `IFS` (blanks and newlines if it is unset); an empty one is no word at all |
| A variable that holds a pattern, such as `$glob` | plain text | matches file names, and is a pattern in `case`, `[[ ]]` and `${var%$pattern}`; `"$glob"` is plain text |
| Variables set in a function | end with the call | stay, except the ones declared with `local` or `declare` |
| `$a` of a list | every item | the first item; `${a[@]}` is every item |
| `read` | keeps backslashes | a backslash quotes the next character, and at the end of a line continues it; `read -r` keeps them |
| `x=[abc]` | a list with one item | the text `[abc]` |

Everything else stays as it is, also the features that `sh` does not have:
tables, `match`, snapshots and [the intent bar](../intent.md). A value with
several words in brackets, `x=[a b]`, is still a list.

A function keeps the rules it was defined with. So functions from `~/.ishrc`
work the same when a script with the option calls them, and the other way
around. [Modules](../modules.md) and [hooks](../hooks.md) always run with the
rules of `ish`.

## The profile files of the system

An interactive login shell (`ish --login`) reads `/etc/profile` and then
`~/.profile`, as `sh` does, and follows the rules of `sh` while it does. If there
is a `~/.ish_profile`, that is read in place of `~/.profile`; to have both, put
this into it:

```ish
set -o sh
source ~/.profile
set +o sh
```

`ish --norc` reads none of them, and [`rc`](../configuration.md#startup-files)
shows what was read. On Windows only `~/.ish_profile` counts.

## Checking first

[`ish check`](scripts.md#checking-a-script) knows the option, and names the
commands and options in the script that `ish` does not have. For a script that
does not set it, use `ish --sh check script.sh`.

What `ish` lacks altogether is listed under
[Differences from POSIX sh](../limitations.md#not-supported). A script that
needs those still runs with its own shell, as in `bash script.sh`.
