# The git module

`modules/git/main.rs` builds `ish-module-git`, a native [module](modules.md) (a Rust binary) that looks after local git
repositories from `ish`: a status that says what to do next, commits that check
what they are about to record, one-step sync, undo with automatic backups,
cleanup, a health check, releases, worktrees and a view over many repositories.
It calls the ordinary `git` binary and adds one command, `gx` (so it never
shadows `git`), and an `info git` provider. The scan for secrets is built in, so
nothing besides `git` is needed.

## Install

```console
$ cargo build --release
$ module load target/release/ish-module-git   # try it
$ module enable git                         # load at every startup
$ gx help
```

It ships as its own package, `ish-module-git` (see [Building](building.md#module-packages)).

## Daily commands

| Command | What it does |
|---|---|
| `gx status [--json]` | branch, upstream, ahead/behind, staged/modified/untracked counts, stashes, a merge or rebase in progress, and a `next` line |
| `gx save [MSG] [-a\|-u] [--auto] [--push]` | stage (`-a` everything, `-u` tracked files), scan the staged changes, commit. `--auto` writes the message from the file names |
| `gx sync [--rebase\|--merge] [--autostash] [--push]` | fetch all remotes (pruning), then fast-forward the branch. A diverged branch needs `--rebase` or `--merge` |
| `gx push` | push, setting the upstream the first time |
| `gx new BRANCH [FROM]`, `gx switch BRANCH` | create / switch; `switch` carries uncommitted work along, stashing it when it would collide |
| `gx stash [MSG]`, `list`, `pop`, `show [N]`, `drop [N]` | stash including untracked files; a dropped stash can still be applied by its SHA |
| `gx log [N]`, `gx amend [MSG]`, `gx ignore PATTERN...` | graph log; amend (refuses a pushed commit without `--force`); add to `.gitignore` and untrack |

### Safe commits

`gx save` refuses to commit when the staged changes contain a private key, an
AWS, GitHub, Slack or `sk-` key, a hard-coded `password = "..."`, a credentials
file (`.env`, `id_rsa`, `*.pem`, ...), a file over `GX_MAX_MB` (5), or leftover
conflict markers. It lists each finding. Fix it or unstage the file; `--force`
commits anyway. It also refuses while conflicts are unresolved, and tells you
when git has no `user.name`/`user.email`.

## Undo and recovery

Before anything that can lose work (`undo`, `discard`, `amend`, `sync`,
`restore`) the module records a **backup**: a ref `refs/ish/backup/ID` at `HEAD`,
plus `ID-wip` holding the uncommitted tracked changes. Nothing is garbage
collected while those refs exist; the newest `GX_KEEP_BACKUPS` (30) are kept.

| Command | What it does |
|---|---|
| `gx undo [N]` | take back the last N commits, keeping the changes staged |
| `gx undo reflog [N]`, `gx undo to REF` | see where `HEAD` has been; return to a point (hard reset, after a backup) |
| `gx discard FILE...` | throw away uncommitted changes in files |
| `gx backups`, `gx restore ID\|latest` | list backups; put commits and uncommitted changes back |
| `gx lost`, `gx recover SHA [BRANCH]` | find unreachable commits; make a branch from one |

Untracked files are not touched by these operations, so they are not part of a
backup.

## Conflicts

`gx conflicts` lists the conflicted files with the number of conflict blocks and
the next steps. `gx conflicts take ours|theirs FILE` picks a side and stages it;
the words always mean "my work" and "their work", also during a rebase (where
git itself swaps them). `gx conflicts continue` checks that no markers remain and
finishes the merge, rebase, cherry-pick or revert; `gx conflicts abort` goes back.

## Maintenance

- `gx health [--strict]` prints OK/WARN/FAIL lines: identity, `git fsck`,
  repository size (`GX_BIG_REPO_MB`), loose objects, large tracked files,
  stale locks, an operation in progress, detached HEAD, uncommitted work,
  unpushed or behind commits, old stashes, merged branches, missing `.gitignore`.
  Exit status 1 on FAIL (and on WARN with `--strict`).
- `gx branches` lists branches with upstream, state, whether they are merged
  into the base branch, and age.
- `gx cleanup [--yes] [--gc]` previews, and with `--yes` removes: branches merged
  into the base or whose remote is gone, stashes older than `GX_STASH_DAYS` (30),
  lock files untouched for 10 minutes, and stale remote-tracking branches.
  Removed branches stay recoverable: `gx recover refs/ish/deleted/NAME NAME`.

The base branch is `GX_BASE`, else `origin/HEAD`, else `main`/`master`/`trunk`/`develop`.

## Releases, worktrees, many repositories

- `gx release [patch|minor|major|X.Y.Z] [-m MSG] [--push]` tags the next version
  (from the last `vX.Y.Z` tag) with the commit subjects since then as the tag
  message. It must run from the base branch with a clean tree (or `--force`).
  `gx tags` lists tags; `gx changelog [FROM]` prints the notes.
- `gx wt list | add BRANCH [PATH] | rm PATH | prune` manages worktrees (the new
  one defaults to `../REPO-BRANCH`).
- `gx repos [DIR] [--fetch]` shows branch, changes, ahead/behind and stashes of
  every repository under `DIR` (three levels deep). `gx all sync|fetch|status|health [DIR]`
  runs one of those in each.

## Options, settings, events

`--dry-run` (or `-n`) on any change prints what would happen and changes nothing;
`--force` overrides a refusal; `--yes` confirms `gx cleanup`.

Settings are environment variables read at load: `GX_MAX_MB`, `GX_BASE`,
`GX_PROTECTED` (branches `gx save` warns about, default `main master`),
`GX_STASH_DAYS`, `GX_KEEP_BACKUPS`, `GX_BIG_REPO_MB`.

The module fires its own [hook](hooks.md) events, so no core hook was needed:
`gx:saved SHA BRANCH`, `gx:synced BRANCH`, `gx:cleaned COUNT`,
`gx:released TAG`, `gx:backup ID LABEL` (its output is hidden) and
`gx:restored ID`. `gx prompt on` adds a `prompt` hook that shows `(branch*)` in
the prompt through `PROMPT_EXTRA`.
