# The schedule module

`modules/schedule/` is a [native module](modules.md#native-binary-modules) that adds
`sched`: list, add and check cron jobs and systemd timers. On macOS it covers cron; for
launchd see the [services module](services.md).

## Install

Install the `ish-module-schedule` [package](install.md#module-packages), or build it:
`cargo build --release` writes `target/release/ish-module-schedule` next to `ish`.

```console
$ mkdir -p ~/.intentshell/modules/schedule
$ cp target/release/ish-module-schedule ~/.intentshell/modules/schedule/module.bin
$ module enable schedule      # load at every startup
$ sched help
```

## Commands

| Command | What it does |
|---|---|
| `sched list [--mine] [--json] [FILTER]` | your crontab, `/etc/crontab`, `/etc/cron.d` and systemd timers, with the next run |
| `sched check [--json]` | jobs that cannot work or have failed; exit 1 if there are any |
| `sched explain 'WHEN' [-n N]` | a schedule in words, and its next runs |
| `sched add 'WHEN' COMMAND [--name NAME]` | add a job to your crontab |
| `sched add --timer --name NAME 'WHEN' COMMAND` | make a systemd user timer instead |
| `sched test JOB` | run a cron job now, with the environment cron would give it |
| `sched off JOB`, `sched on JOB` | pause and resume a cron job |
| `sched rm JOB [-y]` | remove a job of yours, after asking |
| `sched restore [-y]` | put back the crontab from before the last change |

`WHEN` is a cron schedule such as `30 2 * * *` or `*/5 9-17 * * mon-fri`, or `@daily` and
its siblings. `JOB` is a name, or the ID `sched list` shows. Quote a command that has
pipes, redirections or options.

```console
$ sched add '30 2 * * *' 'tar czf /backup/home-$(date +%F).tgz ~' --name nightly
added: 30 2 * * * tar czf /backup/home-$(date +\%F).tgz ~
runs at 02:30 every day; next: Sat 2026-12-26 02:30
$ sched explain '0 9,17 * * 1-5' -n 2
at 09:00 and 17:00, on Monday to Friday
  Fri 2026-12-25 17:00
  Mon 2026-12-28 09:00
```

## What `sched check` finds

- schedules that are not valid, or that match no date (31 February)
- both day fields set, which cron reads as "either", not "both"
- an unescaped `%`, which ends the command in a crontab
- programs that do not exist, are not executable, or are not on cron's short `PATH`
- files in `/etc/cron.d` and `/etc/cron.daily` that cron skips because of their name, a
  missing newline or a missing execute permission
- timers whose service is missing or failed at its last run

A command the shell has to interpret first (`$HOME/bin/x`, `cd ... && ...`) is not guessed
at, so a clean result does not prove that a job works. `sched test JOB` runs it.

## Good to know

- Only your own crontab is ever changed, and timers this module made. The old crontab is
  saved (readable only by you) before each change.
- `sched add` writes `%` as `\%` for you. Names are kept as `# sched: NAME` comments, and a
  paused job is a comment starting with `#off#`, so the crontab stays an ordinary one.
- User timers run while you are logged in; `loginctl enable-linger` lets them run always.
  A missed run is made up for at the next start.
- Hook events: `sched:added` and `sched:removed`. `info schedule` counts the jobs.
- The tests (`tests/schedule_module_tests.rs`) use a fake `crontab` and `systemctl`.
