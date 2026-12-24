# Module packages

Every module under `modules/` ships as its **own** install package, separate from
the core `intentshell` package. `build-modules.sh` is driven by the directory
listing: add `modules/<name>/main.rs` (a native binary), a standalone crate
(`modules/<name>/Cargo.toml` + `src/main.rs`, with a `Cargo.lock`) or
`modules/<name>/module.ish` (a script) and the next build produces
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
| deb | `ish-module-NAME_VERSION-1_<arch>.deb` (`_all` for script modules) | Ubuntu 22.04 container | `/usr/lib/ish/modules/NAME/` |
| rpm | `ish-module-NAME-VERSION-1.<arch>.rpm` (`noarch` for script modules) | AlmaLinux 9 container (one RPM for Fedora, RHEL family, SUSE) | `/usr/lib/ish/modules/NAME/` |
| arch | `ish-module-NAME-VERSION-1-<arch>.pkg.tar.zst` | archlinux container | `/usr/lib/ish/modules/NAME/` |
| macos | `ish-module-NAME-VERSION-macos-<arch>.tar.gz` (no `<arch>` for script modules), plus a `.pkg` and a `.dmg` holding that installer when built on a Mac | the host | `/usr/local/share/ish/modules/NAME/` |
| aur | `PKGBUILD` + `.SRCINFO` | archlinux container | generated only, never published |

- A native module package is per architecture (amd64/arm64, x86_64/aarch64) and
  holds `module.bin`; build the binaries first (`cargo build --release --bins`,
  or point `MODULE_BIN_DIR` at them). Standalone crates are built by the
  script itself and copied there. Script modules stay architecture independent. Sources come from the working tree (not `git archive`).
- Name, version and description come from `module.bin --ish-manifest`, or the
  `# version:`/`# description:` header lines of `module.ish`. A missing version fails the build.
- Each package depends on `intentshell`. Set `ISH_MODULE_CORE_MIN=0.7.0` to
  require a minimum core version for a build.
- The directories are in `ish`'s system-wide module search path, so the shell
  finds the module at once (`module list`). **Nothing enables it**: no install
  script touches `modules.enabled`. The user runs `module enable NAME`.
- Files are root-owned, mode 644, as `ish` refuses to auto-load group- or
  world-writable modules.
- A per-user module of the same name still wins over the packaged one.

## macOS

```bash
sudo tar -xzf ish-module-nginx-0.7.0-macos-aarch64.tar.gz -C /usr/local   # or `sudo installer -pkg ... -target /`
```

Or open `ish-module-nginx-0.7.0-macos-aarch64.dmg` and run the installer in it.

The `.pkg` and `.dmg` are made only where `pkgbuild` exists (a Mac); the tarball
can be built anywhere. None of them can express a dependency on the core package.

`./build.sh macos-bundle` makes one more disk image,
`dist/macos/ish-with-modules-<version>-macos-<arch>.dmg`. Its installer holds `ish`
and every module; **Customize** in the installer leaves modules out.

## AUR

`./build.sh modules-aur` writes `dist/modules/aur/ish-module-NAME/{PKGBUILD,.SRCINFO}`.
They download the GitHub release tag `v<Cargo.toml version>` (override with
`ISH_MODULE_TAG`), so the tag must contain the module, and `sha256sums` is
`SKIP` until you run `updpkgsums` on the real tag. Review and publish by hand,
as for the core AUR packages in `packaging/aur/`.

## Options

`MODULES_DIR` (source directory), `OUT`, `ISH_MODULE_IMAGE_DEB|RPM|ARCH`,
`ISH_MODULE_DOCKER_ARGS` (proxy / CA bundle flags), `ISH_ARCH_PLATFORM`,
`ISH_MODULE_DMG=0` (skip the macOS `.dmg` files).
