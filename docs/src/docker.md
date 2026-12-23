# The Docker and Podman module

`modules/docker/` is a [native module](modules.md#native-binary-modules): a small
Rust program, `ish-module-docker`, that adds one command, `dk`, on top of the
`docker` or `podman` command line. It never shadows `docker`. It covers the daily
loop (what is running, what does it log, get me a shell) and a cleanup that shows
what it would remove before it removes anything.

It uses Docker if it is installed, otherwise Podman. Set `DK_ENGINE` to a name or a
path to choose (for example `DK_ENGINE=podman`).

## Install

`cargo build --release` builds `target/release/ish-module-docker` next to `ish`. Put
it where the shell looks for modules, as `docker/module.bin` or `ish-module-docker`:

```console
$ mkdir -p ~/.intentshell/modules/docker
$ cp target/release/ish-module-docker ~/.intentshell/modules/docker/module.bin
$ module enable docker      # load at every startup
$ dk help
```

## Commands

| Command | What it does |
|---|---|
| `dk ps [-a] [--json] [FILTER]` | containers: id, name, image, state, status, ports. `FILTER` matches any column, ignoring case |
| `dk images [-a] [--json] [FILTER]` | images; untagged (dangling) ones are marked |
| `dk stats [--json]` | CPU, memory, network and block I/O of running containers (one sample) |
| `dk logs NAME [-n N] [-f] [-t] [--since T] [--grep TEXT] [--errors]` | the last `N` (100) lines. `--grep` keeps lines containing `TEXT`; `--errors` keeps lines that mention error, fatal, panic, exception, fail or critical. Both read stdout and stderr together and work with `-f` |
| `dk sh NAME [COMMAND...]` | an interactive shell in a container: bash if the image has it, else `sh`; or run `COMMAND` |
| `dk start`, `stop`, `restart NAME...` | lifecycle; `dk stop --all` stops every running container |
| `dk rm [-f] NAME...`, `dk rmi [-f] IMAGE...` | remove containers or images |
| `dk clean [--volumes] [--yes] [--json]` | see below |
| `dk df` | disk used by images, containers and volumes |
| `dk engine [--json]` | which engine, where, and its version |

`--json` prints an array of objects, for use with `jq`.

## Cleanup

`dk clean` lists what it would remove: stopped (exited or created) containers and
dangling images, plus unused volumes when you pass `--volumes`. It **removes nothing**
until you run it again with `--yes`, one item at a time, reporting any that the engine
refuses. Volumes hold data, so they are only looked at, and only removed, with
`--volumes`. Running containers and tagged images are never touched.

```console
$ dk clean --volumes
stopped containers (2):
  3f2a1b  old-job (alpine, Exited (0) 2 days ago)
dangling images (1):
  d41d8c  <none>:<none> (12MB)

nothing was removed. Run again with --yes to remove the items above.
```

## Notes

- `dk` runs as a separate process and works in pipelines and redirections.
- Hook event `dk:cleaned CONTAINERS IMAGES VOLUMES` fires after `dk clean --yes`, with
  the number of items actually removed. Register it with `hook add dk:cleaned CMD`.
- Info provider: `info docker` shows the engine and how many containers (running and
  total) and images it has, or `daemon=unreachable`.
- The tests (`tests/docker_module_tests.rs`) run against a fake engine script, so they
  do not need Docker.
