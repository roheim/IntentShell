# The hook system

This page is the reference for hooks: what they are, every event the core
fires with its exact arguments, the rules a hook runs under, how modules use
them, and how to add a new core event. The user-level tour is in
[Modules, hooks and system info](modules.md); the code is `src/hooks.rs`.

## Model

A **hook** is a command registered for an **event**. An event is a name the
shell fires at a fixed point in its life. When it fires, the shell runs every
command registered for that name, in registration order, passing the event's
payload as positional arguments.

```console
$ hook add chdir my_on_cd       # register
$ hook list                     # event, command, owning module
$ hook events                   # core events and when they fire
$ hook rm chdir my_on_cd
$ hook run custom:refresh a b   # fire an event by hand
```

`hook list` and `hook events` accept `--json`.

A hook command is usually an `ish` function, but anything the evaluator can
run works (a builtin, an external program, a script). The shell builds the
line `COMMAND 'arg1' 'arg2' ...` (each argument single-quoted, so spaces and
quotes in the payload arrive intact) and evaluates it with
`exec::eval_script`. That means hooks go through the normal executor:
snapshots, risk assessment and redirections all apply as they would for a
command you typed.

## Core events

| Event | Fires | `$1` | `$2` | Where in the code |
|---|---|---|---|---|
| `startup` | after the startup files and enabled modules loaded; in every run (`-c`, script, piped, interactive) | | | `Shell::load_rc_with` in `src/shell.rs` |
| `prompt` | before each interactive prompt is drawn (not for continuation lines) | | | REPL loop in `src/main.rs` |
| `preexec` | before an interactive command line runs | the line | | REPL loop in `src/main.rs` |
| `postexec` | after it ran | the line | its exit status | REPL loop in `src/main.rs` |
| `chdir` | after `cd` succeeded | old directory | new directory | `cmd_cd` in `src/builtins.rs` |
| `exit` | when the shell is about to exit, in every mode | exit status | | `finish` and the Ctrl-D branch in `src/main.rs` |

Notes that are easy to get wrong:

- `preexec`, `postexec` and `prompt` fire only in the interactive shell. A
  script or `ish -c` never fires them, but does fire `startup` and `exit`.
- `chdir` fires only when `cd` succeeds. It sees the directory change made by
  the `cd` builtin, not one made inside a child process.
- `exit` receives the status as text (`0`, `4`). On Ctrl-D it is the status of
  the last command.
- The same hook command can be registered for several events; `$HOOK_EVENT`
  tells it which one is firing.

## Rules a hook runs under

These are enforced by `hooks::run` and covered by tests; rely on them.

1. **Order.** Hooks for one event run in the order they were added. Adding
   the same command to the same event twice is ignored (`hook add` says so).
2. **`$HOOK_EVENT`** is set to the event name while hooks run and restored
   (or removed) afterwards.
3. **Failure is contained.** A hook that exits non-zero prints
   `intentshell: hook EVENT: 'CMD' exited with status N` and the remaining
   hooks still run. `hooks::run` returns how many failed; `hook run` exits 1
   if any did.
4. **`$?` is preserved.** The shell's last status is the same after the hooks
   as before them.
5. **No recursion.** While hooks run, `Shell::in_hook` is true and a nested
   `hooks::run` returns at once. A `cd` inside a `chdir` hook does not fire
   `chdir` again. The one exception is an explicit `hook run EVENT`, which
   clears the flag for its own call.
6. **`exit` inside a hook** skips the remaining hooks of that event (and is
   reported as a failed hook). It does not change the shell's exit status: the
   shell was already exiting with the status it announced in `$1`.
7. **Variables are copies.** `ish` functions get their own copy of the
   variables, so an assignment inside a hook is lost on return. Use
   `export NAME=value` to publish a value. The prompt, for example, reads the
   exported `PROMPT_EXTRA` (`src/editor.rs`).
8. **Output goes to the terminal.** A hook that prints writes between the
   prompt and your input. Keep `prompt` hooks quiet.

## Custom events

Modules may define events of their own. A custom name must contain a colon,
`namespace:event`, where both parts are non-empty and use only letters, digits,
`_` and `-` (`valid_event` in `src/hooks.rs`). The namespace requirement makes
a typo in a core event name (`pre_exec`) an error rather than a hook that
never fires. Fire a custom event from a module with `hook run`:

```ish
fn bar_refresh()
  # ...recompute something...
  hook run bar:refreshed "$value"
end
```

Anyone can then `hook add bar:refreshed their_fn`. Use your module's name as
the namespace. The bundled modules do this: `modules/apache/module.ish` fires
`apache:changed ACTION DOMAIN` and `apache:service ACTION STATUS` (see
[Apache HTTPD module](apache.md)).
`modules/mongodb` fires `mdb:started`, `mdb:config` and other `mdb:` events (see
[the mongodb module](mongodb.md#hook-events)).

## Ownership and modules

`hook add` run while a module loads records that module as the owner
(`Shell::current_module`). `module unload NAME` removes every hook it owns
(`hooks::remove_owned_by`), `module info NAME` lists them, and `hook list`
shows the owner in its `Module` column (`-` for a hook you added by hand).
Hooks registered by a module are therefore always removable without touching
anyone else's.

A module's whole interaction with the core is: define functions, `hook add`
them to events, optionally `info register` a provider. There is no native
plugin interface (by design; see the safety notes in [modules](modules.md)).

Providers pair well with hooks, because the `info` values are plain strings.
No hook changed to make them available. For example, warn after each command
when the disk is nearly full, or put the busiest core in the prompt:

```ish
fn disk_watch()
  used=$(info disk.use_pct)
  if test "$used" -gt 90
    echo "warning: root disk is ${used}% full"
  end
end
hook add postexec disk_watch
```

Note that `cpuperf`, `diskio` and `network` sample for `INTENTSHELL_INFO_SAMPLE_MS`
(250 ms by default), so avoid reading them from `prompt` or `preexec` hooks
unless you lower it.

## Examples

Show the load average in the prompt:

```ish
fn load_prompt()
  export PROMPT_EXTRA="load $(info load.load1)"
end
hook add prompt load_prompt
```

Ring the bell when a command takes a while to fail:

```ish
fn bell_on_fail()
  if test "$2" != "0"
    printf '\a'
  end
end
hook add postexec bell_on_fail
```

Log directory changes:

```ish
fn log_cd()
  echo "$1 -> $2" >> ~/.cd.log
end
hook add chdir log_cd
```

One function for several events:

```ish
fn trace()
  echo "[$HOOK_EVENT] $# args: $1"
end
hook add preexec trace
hook add exit trace
```

## Adding a new core event

The project rule: **if a module needs something from the core, add a new hook;
never change an existing one**, and make the new hook as flexible as it can
be. Existing hooks are a public contract that users' rc files and modules
depend on, so do not rename an event, move where it fires, reorder or change
the meaning of its arguments, or change its failure semantics. If an existing
event almost fits, add a second event rather than bending the first.

Make the new event flexible:

- **Carry the whole story in the payload.** Give the hook everything the
  firing site knows (paths, the full command line, statuses, a name of what
  happened), so a module does not have to ask the core for more. A hook that
  can be written without re-deriving state is flexible.
- **Fire at a seam, not inside a feature.** Fire at the point where the
  thing happened, with a name for the event itself (`chdir`), not for one
  consumer's purpose (`update_git_prompt`). Many modules should be able to
  use it.
- **Keep payload order stable and positional.** Put the most commonly needed
  value first. Document each argument; undocumented arguments become an
  accidental contract.
- **Fire it on every path** that produces the event (interactive and
  non-interactive, success and failure) unless the event is inherently
  interactive; document any limit.
- **Prefer a hook over a special case.** If the core would otherwise need an
  `if module_x_enabled` branch, that is a missing hook.

Steps:

1. Add `("name", "when it fires and what $1, $2 are")` to `EVENTS` in
   `src/hooks.rs`. `hook events`, `hook add` validation and the error message
   pick it up automatically.
2. Call `crate::hooks::run(shell, "name", &args)` at the firing site. `args`
   is a `&[String]`. The REPL calls live in `src/main.rs`; builtin-level
   events fire from the builtin (see `cmd_cd`).
3. Add a test in `tests/intentshell_tests.rs` next to
   `hooks_run_in_order_with_arguments_and_survive_failures`: register a hook,
   trigger the event, assert the arguments.
4. Update the event table above, the table in [modules](modules.md), the
   `hook` entry in [Builtin commands](builtins.md) and `man/ish-modules.7` /
   `man/ish-builtins.7`, and the event list in `README.md`. Run
   `docs/check-docs.sh`.
5. Only if the event can be raised by a module rather than the core, skip all
   of this and use a namespaced custom event instead.

## Limits

- Hooks are synchronous. A slow hook delays the prompt or the exit.
- There is no priority; order is registration order. Modules load in the order
  listed in the enabled lists.
- There is no way for a hook to cancel or alter what the core is about to do.
  `preexec` observes the command line; it cannot rewrite it.
- Hooks registered in a script or `ish -c` live for that process only.
