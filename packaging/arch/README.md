# Arch Linux packaging

`PKGBUILD` and `intentshell.install` produce one package, `intentshell`, that
installs `/usr/bin/ish`, the man pages (`man ish`), the README and the license,
and registers `/usr/bin/ish` in `/etc/shells` (added on install and upgrade,
removed on uninstall) so `chsh -s /usr/bin/ish` works. It works on Arch Linux,
Manjaro, EndeavourOS and other Arch derivatives.

## Build

Needs `git` plus `docker`. Works from macOS or Linux; no Arch tooling is needed
on the host. The container image is `archlinux:latest` (x86_64 only), so on Apple Silicon it runs emulated (`--platform linux/amd64`, override with `ISH_ARCH_PLATFORM`) and is slower.

```bash
git commit ...                       # the tarball is `git archive HEAD`
packaging/arch/build-arch.sh         # or: ./build.sh arch
sudo pacman -U dist/arch/pkgs/intentshell-*.pkg.tar.zst
```

Output goes to `dist/arch/pkgs/`. Override the image with `ISH_ARCH_IMAGE`, and
pass extra `docker run` flags (proxy, CA bundle) with `ISH_ARCH_DOCKER_ARGS`.

On an Arch machine you can build in place instead:
`packaging/arch/build-arch.sh --target host` (runs `makepkg -s`, so it needs
`base-devel`; pacman may ask for sudo to install `rust`).

Inside the container the script installs `base-devel rust`, then runs
`makepkg` as an unprivileged user (makepkg refuses root). `prepare()` runs
`cargo fetch --locked`, so the build needs network access; `check()` runs
`cargo test`.

## Notes

- `Cargo.lock` is format v4 and needs Rust 1.78 or newer; Arch ships current
  Rust.
- `PKGBUILD` builds from a local `git archive` tarball (`sha256sums=('SKIP')`).
  To publish on the AUR, switch `source` to the GitHub release tarball as noted
  at the top of the file and run `updpkgsums`.
- Bumping the version: change `pkgver` (and reset `pkgrel=1`) to match
  `Cargo.toml`.

## CI

`github-workflow.yml.example` is a ready-made GitHub Actions workflow (copy it
to `.github/workflows/arch.yml`).
