# The packages module

`modules/packages/` is a [native module](modules.md#native-binary-modules) that adds one
command, `pkg`, with the same subcommands for apt, dnf, pacman and Homebrew. It runs the
manager that is installed; set `PACKAGES_MANAGER` to `apt`, `dnf`, `pacman` or `brew` to
choose one.

## Install

Install the `ish-module-packages` [package](install.md#module-packages), or build it:
`cargo build --release` writes `target/release/ish-module-packages` next to `ish`.

```console
$ mkdir -p ~/.intentshell/modules/packages
$ cp target/release/ish-module-packages ~/.intentshell/modules/packages/module.bin
$ module enable packages      # load at every startup
$ pkg help
```

## Commands

| Command | What it does |
|---|---|
| `pkg search TEXT [--json]` | packages whose name or description matches; exit 1 when there are none |
| `pkg list [-e] [--json] [FILTER]` | installed packages; `-e` leaves out dependencies |
| `pkg outdated [--json] [FILTER]` | installed packages with a newer version |
| `pkg info NAME`, `pkg files NAME` | details of a package, and the files it installed |
| `pkg owner PATH\|COMMAND` | the package a file or command came from |
| `pkg install NAME... [-y] [-n]` | install |
| `pkg remove NAME... [--purge] [-y] [-n]` | remove; `--purge` deletes settings too (apt and pacman) |
| `pkg upgrade [NAME...] [-y] [-n]` | upgrade everything, or only the packages named |
| `pkg orphans [--remove] [-y]` | dependencies that nothing needs any more |
| `pkg refresh` | update the list of available packages |
| `pkg manager [--json]` | which manager is used |

```console
$ pkg install jq
command: sudo apt-get install jq
install (2): jq libjq1
Go ahead? [y/N]
```

## Changes

- Every change prints the real command first, then what it would install, upgrade or
  remove, and asks. With dnf, and for `pkg upgrade` on Arch, the manager's own summary and
  question do that job.
- `-y` (`--yes`) skips the question. Without a terminal it is required, so a script cannot
  change packages by accident. `-n` (`--dry-run`) stops after the preview.
- apt, dnf and pacman changes run with `sudo` unless you are root. Homebrew never does.
- Arch supports neither upgrading single packages nor refreshing the lists alone, so
  `pkg upgrade NAME` and `pkg refresh` say so there instead of leaving a half upgraded
  system.

## Good to know

- Hook events: `pkg:installed`, `pkg:removed` and `pkg:upgraded`, with the package names.
- `info packages` shows the manager and the number of installed packages.
- The tests (`tests/packages_module_tests.rs`) use fake package managers.
