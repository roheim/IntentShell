# Debian packaging (Debian, Ubuntu, Linux Mint)

The `debian/` directory here is a normal debhelper packaging directory. It
produces one binary package, `intentshell`, which installs `/usr/bin/ish` plus
the README and license, and registers `/usr/bin/ish` in `/etc/shells` (via
`add-shell`, removed again with `remove-shell` on uninstall and purge, kept on
upgrade) so `chsh -s /usr/bin/ish` works.

## Which target do I use?

Linux Mint is built on Ubuntu (Mint 21.x on 22.04, Mint 22.x on 24.04) and LMDE
on Debian, so there is no separate Mint package: the same `.deb` installs on
Debian, Ubuntu and Mint.

| `--target` | Container | Notes |
|---|---|---|
| `compat` | `ubuntu:22.04` | **Recommended.** Built against the oldest glibc we support (2.35), so the one `.deb` installs on Debian 12+, Ubuntu 22.04+, Linux Mint 21+ and LMDE 6+. |
| `ubuntu` | `ubuntu:24.04` | Distro-native build; needs glibc 2.39 (Ubuntu 24.04+, Mint 22+, Debian 13). |
| `debian` | `debian:13` | Distro-native build; needs glibc 2.41 (Debian 13+). |
| `host` | none | Build in place on a Debian-based machine (needs `sudo`/root for apt). |

## Build

Needs `git` plus `docker`. Works from macOS or Linux; no Rust or dpkg is needed
on the host. The architecture of the `.deb` follows the Docker host (amd64 on
Intel/AMD, arm64 on Apple Silicon and ARM Linux).

```bash
git commit ...                                  # the tarball is `git archive HEAD`
packaging/deb/build-deb.sh --target compat      # or: ./build.sh deb
sudo apt install ./dist/deb/compat/debs/intentshell_*.deb
```

The package ends up in `dist/deb/<target>/debs/`. Override the images with
`ISH_DEB_IMAGE_COMPAT`, `ISH_DEB_IMAGE_UBUNTU`, `ISH_DEB_IMAGE_DEBIAN`. To pass
extra flags to `docker run` (for example a proxy or a custom CA bundle), set
`ISH_DEB_DOCKER_ARGS`.

Inside the container the script installs `build-essential debhelper cargo`,
runs `cargo vendor --locked`, copies `debian/` into the unpacked tree and runs
`dpkg-buildpackage -us -uc -b`. Dependencies are vendored, so the compile and
`cargo test` (run in `dh_auto_test`; skip with `DEB_BUILD_OPTIONS=nocheck`)
are offline.

## Requirements and notes

- Rust and Cargo 1.78 or newer, because `Cargo.lock` is format v4. If the
  distro's default `cargo` is older (Ubuntu 22.04 ships 1.75), the script
  installs a versioned `cargo-1.85`/`1.82`/`1.80`/`1.78` package, and only falls
  back to rustup if none exists.
- Verified install, upgrade, remove and `/etc/shells` handling on Debian 12 and
  13, Ubuntu 22.04 and 24.04, and the `linuxmintd/mint21-amd64` image.
- No dbgsym package is produced (`dh_strip --no-automatic-dbgsym`).
- Bumping the version: add a new entry at the top of `debian/changelog`
  (`0.5.0-1`) matching `Cargo.toml`. `build-deb.sh` takes the version from it.
- The source format is `3.0 (quilt)` but only binary packages are built here.
  To publish to a PPA or Debian archive you would also need a source upload
  (`dpkg-buildpackage -S`) and an `.orig.tar.gz`.

## CI

`github-workflow.yml.example` is a ready-made GitHub Actions workflow (copy it
to `.github/workflows/deb.yml`) that builds the `compat` package and uploads it.
