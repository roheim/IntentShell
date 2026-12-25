# The disk module

`modules/disk/` is a [native module](modules.md#native-binary-modules) that adds `space`:
find what fills a drive, and clean up what can be made again. The builtin
[`disk`](builtins.md) shows how full each drive is.

## Install

Install the `ish-module-disk` [package](install.md#module-packages), or build it:
`cargo build --release` writes `target/release/ish-module-disk` next to `ish`.

```console
$ mkdir -p ~/.intentshell/modules/disk
$ cp target/release/ish-module-disk ~/.intentshell/modules/disk/module.bin
$ module enable disk      # load at every startup
$ space help
```

## Finding what is big

| Command | What it does |
|---|---|
| `space check [--warn PERCENT] [--json]` | drives above PERCENT (85) full, or out of inodes on Linux; exit 1 if any |
| `space top [DIR] [-n N] [--json]` | the biggest things directly in DIR |
| `space files [DIR] [-n N] [--min SIZE] [--older DAYS] [--json]` | the biggest files anywhere under DIR |
| `space deleted [--json]` | deleted files a program still has open, whose space is not free yet (Linux) |

Sizes are what the files take on the disk. Hard links count once, symbolic links are not
followed, and other drives mounted below DIR are left out.

## Cleaning up

| Command | What it does |
|---|---|
| `space clean [--only LIST] [--trash] [-y] [--json]` | caches of pip, npm, Yarn, Cargo, Go and thumbnails; package downloads of apt, dnf, pacman and Homebrew; system logs older than two weeks |
| `space builds [DIR] [--older DAYS] [-y] [--json]` | Rust `target/`, `node_modules/` and Python caches that nothing has changed for DAYS (30) |

```console
$ space clean
UP TO   NAME   WHAT                  WHERE OR COMMAND
2.1G    npm    npm package downloads /home/me/.npm/_cacache
310.4M  apt    downloaded packages   apt-get clean
Clean all of these? [y/N]
```

- Both list what they would delete and ask. Without a terminal they only list, until you
  add `-y` (`--yes`).
- Only this fixed list is ever touched. System caches are cleaned by the tool that owns
  them, with `sudo` when needed. A cache directory that is a symbolic link is left alone.
- A build directory counts only next to its project: `target/` needs a `Cargo.toml` and
  Cargo's own tag file, `node_modules/` needs a `package.json`.
- The trash cannot be made again, so it is included only with `--trash`.
- For containers use `dk clean` ([docker](docker.md)), and for packages nothing needs
  `pkg orphans` ([packages](packages.md)).

Deleting here is not covered by [`undo`](snapshots.md): the point is to free the space.

The hook event `space:cleaned BYTES` fires after a cleanup. The tests
(`tests/disk_module_tests.rs`) work on small trees in a temporary directory.
