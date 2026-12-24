# The Kubernetes module

`modules/kubernetes/` is a [native module](modules.md#native-binary-modules): a small
Rust program, `ish-module-kubernetes`, that adds one command, `kube`, on top of
`kubectl`. It never shadows `kubectl`. It answers the usual questions (which pods are
unhealthy, what do they log, why did they restart) and does rolling restarts.

It runs `kubectl`, or OpenShift's `oc` if `kubectl` is not installed, so it uses your
kubeconfig, contexts and cloud login plugins as they are. Set `KUBE_CLI` to a name or a
path to choose another one. `KUBE_CLI` and `KUBECONFIG` also work as plain shell
variables, without `export`.

## Install

Install the `ish-module-kubernetes` [package](install.md#module-packages), or build it:
`cargo build --release` writes `target/release/ish-module-kubernetes` next to `ish`.

```console
$ mkdir -p ~/.intentshell/modules/kubernetes
$ cp target/release/ish-module-kubernetes ~/.intentshell/modules/kubernetes/module.bin
$ module enable kubernetes      # load at every startup
$ kube help
```

## Commands

| Command | What it does |
|---|---|
| `kube pods [--bad] [-l SELECTOR] [--json] [FILTER]` | pods with the same READY, STATUS and RESTARTS as `kubectl get pods`, their age and node. `--bad` leaves out pods that are fully ready or have completed. `FILTER` matches any column, ignoring case |
| `kube restarts [--min N] [-l SELECTOR] [--json] [FILTER]` | containers that restarted at least `N` (1) times, latest first: how often, why the last one ended (`OOMKilled`, `Error`), its exit code, how long ago, and the pod's status now |
| `kube logs NAME [OPTIONS]` | see [Logs](#logs) |
| `kube restart NAME... [--wait] [--timeout T] [--dry-run]` | see [Restarts](#restarts) |
| `kube contexts [--json] [FILTER]` | the contexts in your kubeconfig, with `*` at the current one |

`pods`, `restarts`, `logs` and `restart` take `-n NAMESPACE` and `--context NAME`. The
first three also take `-A` for all namespaces. Without them, `kubectl`'s current
context and namespace apply.

`--json` prints an array of objects that [`where` and `sort-by`](tables.md) understand:

```console
$ kube pods -A --json | where restarts > 5 | sort-by restarts
$ kube restarts -A --json | where reason = OOMKilled
```

## Logs

`kube logs NAME` prints the last 100 lines. `NAME` can be:

- a pod, or a part of its name that only one pod has: `kube logs web-7d4`;
- `TYPE/NAME`, for all pods of a workload: `kube logs deploy/web`. The types are
  `deploy`, `sts`, `ds`, `rs`, `job` and `pod`.

If there is more than one container, all of them are shown and each line starts with its
pod and container.

| Option | Meaning |
|---|---|
| `-c CONTAINER` | only this container |
| `--tail N` | the last `N` lines of each container, or `all` |
| `-f` | keep following |
| `-p` | the container that ran before the last restart, which is where a crash is explained |
| `-t` | timestamps |
| `--since T` | only newer than `T`, such as `10m` or `2h` |
| `--grep TEXT` | keep lines containing `TEXT`, ignoring case |
| `--errors` | keep lines that mention error, fatal, panic, exception, fail or critical |

`-n` is the namespace, as in `kubectl`, so the number of lines is `--tail`.

## Restarts

`kube restart web` does a rolling restart (`kubectl rollout restart`) of the deployment,
statefulset or daemonset called `web`. The rollout follows the workload's own update
strategy. If two kinds share the name, `kube` asks for `deploy/web` or `ds/web`.

```console
$ kube restart web -n shop --dry-run
would restart deployment/web (namespace shop, context prod)
$ kube restart web -n shop --wait
restarting deployment/web (namespace shop, context prod)
deployment.apps/web restarted
...
deployment "web" successfully rolled out
```

- Every name is looked up first. If one is wrong, nothing is restarted.
- The namespace and context are always printed, so you can see which cluster it was.
- `--wait` waits for the rollouts and fails if one does not finish within `--timeout`
  (`5m`).
- `kube restart pod/NAME` replaces a single pod by deleting it. It refuses a pod that no
  deployment, statefulset or daemonset would recreate.
- There is no confirmation prompt; `--dry-run` shows what would be restarted.

## Notes

- `kube` runs as a separate process and works in pipelines and redirections.
- Hook event `kube:restarted TYPE/NAME NAMESPACE` fires for each accepted restart.
  Register it with `hook add kube:restarted CMD`.
- Info provider: `info kubernetes` shows the current context and, for its namespace, the
  number of pods, how many are not ready and their restarts, or `cluster=unreachable`.
  Each request to the cluster is limited to 3 seconds.
- The tests (`tests/kubernetes_module_tests.rs`) run against a fake `kubectl` script, so
  they do not need a cluster.
