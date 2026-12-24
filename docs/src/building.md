# Building from source

## Requirements

- Rust and Cargo **1.78 or newer** (the lock file is format v4). Install from
  <https://rustup.rs>.
- A C linker (`cc`; the MSVC linker on Windows). The only dependencies are
  `libc` (Unix only), `serde` and `serde_json`.
- `ish` builds on macOS, Linux and Windows. On Windows use `build-windows.ps1` (see [Installation](install.md#windows)); the MSVC toolchain needs the Visual Studio Build Tools.
- Docker, to build RPM and DEB packages from any host. `git`, because the
  packaging builds from `git archive HEAD`.

## Compile and run

```console
$ git clone https://github.com/roheim/IntentShell
$ cd IntentShell
$ cargo build --release
$ ./target/release/ish
```

The binary is `target/release/ish`. `cargo install --path .` puts it in
`~/.cargo/bin`. Neither step installs the man pages; copy `man/*.1`, `man/*.5`
and `man/*.7` into the matching `man1`, `man5` and `man7` directories of your
`MANPATH`, for example under `/usr/local/share/man`.

Useful commands:

```console
$ cargo run -- -c "files --json"      # run a command string
$ cargo run -- script.ish             # run a script
$ cargo run -- --explain "rm -rf dist"
$ cargo run -- --dry-run "rm *.log"
$ cargo test                          # unit and integration tests
$ INTENTSHELL_HOME=$(mktemp -d) target/release/ish tests/features.ish
```

`tests/features.ish` is the end-to-end feature test, written in `ish` itself. It
needs `INTENTSHELL_HOME` pointing at a scratch directory. It cannot cover the
interactive line editor (needs a terminal) or live language-model providers
(need a network).

The launchers `start-linux.sh`, `start-macos.sh` and `start-windows.sh` (the
last from Git Bash or MSYS2) run `cargo build --release --locked` when
`target/release/ish` is missing or older than `src/`, `Cargo.toml` or
`Cargo.lock`, then start it with your arguments. `ISH_BIN=/path/to/ish` skips
the build and uses that binary. On Windows the launcher builds through
`build-windows.ps1`.

## Everything at once: build.sh

```console
$ ./build.sh                       # macOS tarball, Fedora/RHEL/SLES RPMs, one .deb, an Arch package
$ ./build.sh macos --universal     # arm64 + x86_64 binary
$ ./build.sh fedora rhel           # just some targets
$ ./build.sh --list                # what can run on this machine
```

| Target | Output | Built where |
|---|---|---|
| `macos` | `dist/macos/ish-<version>-macos-<arch>.dmg` (installer `.pkg` inside, with `ish.app`) and `.tar.gz` | natively on a Mac with Rust |
| `macos-bundle` | `dist/macos/ish-with-modules-<version>-macos-<arch>.dmg` (one installer with `ish` and every module) | natively on a Mac with Rust |
| `fedora` | `dist/rpm/fedora-44/rpms/` | Fedora 44 container |
| `rhel` | `dist/rpm/rhel-9/rpms/` | AlmaLinux 9 container |
| `sles` | `dist/rpm/sles-15.6/rpms/` | openSUSE Leap 15.6 container |
| `deb` | `dist/deb/compat/debs/` | Ubuntu 22.04 container; installs on Debian 12+, Ubuntu 22.04+, Mint 21+ |
| `debian`, `ubuntu` | `dist/deb/<target>/debs/` | distro-native builds, opt-in |
| `arch` | `dist/arch/pkgs/` | archlinux container (`makepkg`); for Arch, Manjaro, EndeavourOS |

| `modules-deb`, `modules-rpm`, `modules-arch`, `modules-macos` | `dist/modules/<format>/` | one `ish-module-<name>` package per directory under `modules/`; `modules` builds all four |
| `modules-aur` | `dist/modules/aur/` | `PKGBUILD` and `.SRCINFO` per module, opt-in, never published |

Two wrappers pick sensible sets: `./build-macos.sh` builds the macOS `.dmg` and
tarball, the macOS module packages and the combined `.dmg`, and `./build-linux.sh` builds the deb,
the RPMs, the Arch package and the Linux module packages (it needs Docker).
Options and target names pass through to `build.sh`, for example
`./build-macos.sh --universal` (modules, and so the combined `.dmg`, are always
built for the Mac's own architecture). Windows has `build-windows.ps1`.

Targets that cannot run on the current machine are skipped when you ask for
"all", and fail when you name them. RPM, DEB and Arch builds package `git archive
HEAD`, so **commit first**; uncommitted changes are not included.

## Cleaning up: clean.sh

```console
$ ./clean.sh --dry-run             # list what each category would delete, with sizes
$ ./clean.sh                       # the same list, asking before each category
```

| Category | Deletes |
|---|---|
| `build` | `target/` and `modules/*/target/` |
| `modules` | `modules/*/module.bin` (`.exe` on Windows) |
| `packages` | `dist/`, including packages of older versions |
| `junk` | `.DS_Store`, `*.rs.bk`, `*.pdb`, `rustc-ice-*.txt`, `mutants.out*/` |

Categories with nothing to delete are skipped. Enter means no, and `q` stops.
Files tracked by git are never deleted, and nothing outside the checkout is
touched. Documentation is kept, including the built book in `docs/book/`. On
Windows, run it from Git Bash or MSYS2.

## RPM packages

```console
$ packaging/rpm/build-rpm.sh fedora              # or rhel, sles, host
$ packaging/rpm/build-rpm.sh rhel:8 rhel:9       # several releases in one go
$ packaging/rpm/build-rpm.sh sles:tumbleweed     # DISTRO:RELEASE picks the release
$ packaging/rpm/build-rpm.sh                     # on a terminal: a menu
$ packaging/rpm/build-rpm.sh --list              # distros, default releases, images
$ sudo dnf install dist/rpm/fedora-44/rpms/intentshell-*.x86_64.rpm
```

Defaults are `fedora:44`, `rhel:9` (AlmaLinux) and `sles:15.6` (openSUSE Leap);
`all` builds each default. `--target DISTRO[:RELEASE]` still works, and
`--no-check` skips `cargo test` in `%check`. Output goes to
`dist/rpm/<distro>-<release>/rpms/`.

One spec file, `packaging/rpm/intentshell.spec`, serves all RPM distributions.
Inside the container the script installs `rpm-build cargo rust gcc`, vendors the
crates with `cargo vendor --locked` (so the build is offline), and runs
`rpmbuild -ba`. `cargo test` runs in `%check`. Override the images with
`ISH_RPM_IMAGE_FEDORA`, `ISH_RPM_IMAGE_RHEL` and `ISH_RPM_IMAGE_SLES`. The
package installs `/usr/bin/ish`, the man pages, `LICENSE` and `README.md`, and
registers the shell in `/etc/shells`. Details: `packaging/rpm/README.md`.

## DEB packages

```console
$ packaging/deb/build-deb.sh --target compat     # or ubuntu, debian, host
$ sudo apt install ./dist/deb/compat/debs/intentshell_*_amd64.deb
```

`packaging/deb/debian/` is a normal debhelper directory. Man pages are listed in
`debian/manpages` and installed by `dh_installman`. Details:
`packaging/deb/README.md`.

## Arch package

```console
$ packaging/arch/build-arch.sh                   # or --target host on an Arch machine
$ sudo pacman -U dist/arch/pkgs/intentshell-*.pkg.tar.zst
```

`packaging/arch/PKGBUILD` builds from the `git archive HEAD` tarball; `makepkg`
runs as an unprivileged user in the container. Override the image with
`ISH_ARCH_IMAGE`. Details: `packaging/arch/README.md`.

## Module packages

Every directory under `modules/` is packaged on its own as `ish-module-<name>`
(deb, rpm, Arch, and a macOS tarball, `.pkg` and `.dmg`; per CPU architecture for native
modules, which all the bundled ones are). They depend on
`intentshell`, install into the system module directory (`/usr/lib/ish/modules`
on Linux, `/usr/local/share/ish/modules` on macOS) and do not enable the module.

```console
$ ./build.sh modules                              # all formats, into dist/modules/
$ packaging/modules/build-modules.sh --format deb nginx
$ packaging/modules/verify.sh                     # build and install-test in distro containers
```

The set of modules comes from the directory listing and each package's name,
version and description from the binary's `--ish-manifest` (native modules) or the
`# version:` and `# description:` header lines of `module.ish`, so a new module needs no packaging changes. Details:
`packaging/modules/README.md`.

## Continuous integration

The repository's workflows are in `.github/workflows/`:

| Workflow | When | What |
|---|---|---|
| `ci.yml` | push to `master`, pull requests | `cargo build --release --locked` and `cargo test --locked` on Ubuntu, macOS and Windows, the standalone module crates tested and every module packaged (Ubuntu and macOS), a Windows smoke test, the macOS and Windows installers tested by installing them, a Windows zip artifact, and an advisory lint job (`cargo clippy -D warnings`, `cargo fmt --check`) |
| `codeql.yml` | push, pull requests, weekly | CodeQL code scanning |
| `docs.yml` | changes to `docs/` or `man/` | runs `docs/check-docs.sh`, builds the book and deploys it to GitHub Pages from `master` |
| `release.yml` | a pushed `v*` tag, or manually | builds Linux and macOS tarballs, the macOS `.dmg` files (`ish`, each module, and `ish` with all modules, for Apple silicon and Intel), the Windows zip and the `.deb`, writes `SHA256SUMS` and attaches everything to the GitHub release |

Dependabot proposes cargo and GitHub Actions updates weekly. The RPM, Arch and
deb packaging directories also carry `github-workflow.yml.example` files, which
are not enabled.

## Publishing: push.sh

Sandboxed Claude sessions can push `claude/*` branches but not `master` or tags.
`push.sh` runs from your own checkout and does the rest: it merges pending
`claude/*` branches into `master`, tags `v<Cargo version>`, and pushes after
asking you. It never force-pushes and never moves an existing tag.

```console
$ ./push.sh --dry-run --merge-all --tag   # preview, changes nothing
$ ./push.sh --merge-all --tag             # merge, tag, confirm, push
$ ./push.sh                               # just push master and new tags
```

## Releasing

1. Bump `version` in `Cargo.toml`.
2. Update `Version:` and `%changelog` in `packaging/rpm/intentshell.spec`, and
   add an entry on top of `packaging/deb/debian/changelog`, and set `pkgver`
   in `packaging/arch/PKGBUILD`.
3. Update the version in the `.TH` line of each man page and in
   `docs/book.toml`'s text if it appears there. `docs/check-docs.sh` checks the
   man pages.
4. Commit, then `./build.sh`, then `./push.sh --tag` to publish. Pushing the
   `v<version>` tag also runs `release.yml`, which attaches the tarballs, the
   macOS `.dmg` files, the Windows zip, the `.deb` and `SHA256SUMS` to the GitHub release.
