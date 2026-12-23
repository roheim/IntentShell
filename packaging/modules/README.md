# Module packages

Every module under `modules/` ships as its **own** install package, separate from
the core `intentshell` package. `build-modules.sh` is driven by the directory
listing: add `modules/<name>/module.ish` and the next build produces
`ish-module-<name>` in every format. Nothing in the packaging is per module.

```bash
./build.sh modules                       # deb, rpm, arch and macos packages for every module
./build.sh modules-deb modules-rpm       # just some formats (also modules-arch, modules-macos, modules-aur)
packaging/modules/build-modules.sh --format deb nginx   # one format, one module
packaging/modules/build-modules.sh --list               # what would be packaged
packaging/modules/verify.sh                             # build all and install-test in distro containers
```

Output lands in `dist/modules/<format>/`.

## What a package is

| Format | File | Built in | Installs to |
|---|---|---|---|
| deb | `ish-module-NAME_VERSION-1_all.deb` (`_amd64`/`_arm64` for native modules) | Ubuntu 22.04 container | `/usr/lib/ish/modules/NAME/` |
| rpm | `ish-module-NAME-VERSION-1.noarch.rpm` (`.x86_64`/`.aarch64` for native modules) | AlmaLinux 9 container (one RPM for Fedora, RHEL family, SUSE) | `/usr/lib/ish/modules/NAME/` |
| arch | `ish-module-NAME-VERSION-1-any.pkg.tar.zst` | archlinux container | `/usr/lib/ish/modules/NAME/` |
| macos | `ish-module-NAME-VERSION-macos.tar.gz`, plus `.pkg` when built on a Mac | the host | `/usr/local/share/ish/modules/NAME/` |
| aur | `PKGBUILD` + `.SRCINFO` | archlinux container | generated only, never published |

- A script module's package is architecture independent and needs no Rust
  toolchain. A **native** module (a directory with `main.rs`, built as the
  `ish-module-NAME` bin of the root `Cargo.toml`, e.g. `postgres` and `mysql`) is
  compiled with cargo, in the container for deb, rpm and arch (a Rust toolchain
  is installed with rustup there when the image has none), and on the host for
  macOS. Its package holds only `module.ish` and `module.bin` (mode 755), is for
  one CPU architecture (`_amd64.deb`, `.x86_64.rpm`, `-macos-arm64.tar.gz`, ...)
  and links against the container's libc: the deb (Ubuntu 22.04) runs on
  Debian 12+ and Ubuntu 22.04+, the rpm (AlmaLinux 9) on RHEL 9+ and recent Fedora.
  Sources come from the working tree (not `git archive`).
- Name, version and description come from the `# version:` and `# description:`
  header lines of `module.ish`. A missing version fails the build.
- Each package depends on `intentshell`. Set `ISH_MODULE_CORE_MIN=0.5.0` to
  require a minimum core version for a build.
- The directories are in `ish`'s system-wide module search path, so the shell
  finds the module at once (`module list`). **Nothing enables it**: no install
  script touches `modules.enabled`. The user runs `module enable NAME`.
- Files are root-owned, mode 644, as `ish` refuses to auto-load group- or
  world-writable modules.
- A per-user module of the same name still wins over the packaged one.

## macOS

```bash
sudo tar -xzf ish-module-nginx-0.1.0-macos.tar.gz -C /usr/local   # or double-click / `sudo installer -pkg ... -target /`
```

A `.pkg` is made only where `pkgbuild` exists (a Mac); the tarball can be built
anywhere. Neither can express a dependency on the core tarball.

## AUR

`./build.sh modules-aur` writes `dist/modules/aur/ish-module-NAME/{PKGBUILD,.SRCINFO}`.
They download the GitHub release tag `v<Cargo.toml version>` (override with
`ISH_MODULE_TAG`), so the tag must contain the module, and `sha256sums` is
`SKIP` until you run `updpkgsums` on the real tag. Review and publish by hand,
as for the core AUR packages in `packaging/aur/`.

## Options

`MODULES_DIR` (source directory), `OUT`, `ISH_MODULE_IMAGE_DEB|RPM|ARCH`,
`ISH_MODULE_DOCKER_ARGS` (proxy / CA bundle flags), `ISH_ARCH_PLATFORM`.
