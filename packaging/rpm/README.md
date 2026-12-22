# RPM packaging

One spec file, `intentshell.spec`, covers:

| Family | Targets | Container used by `--target` |
|---|---|---|
| Fedora | Fedora 44 (pinned; other releases via `ISH_RPM_IMAGE_FEDORA`) | `fedora` → `registry.fedoraproject.org/fedora:44` |
| RHEL-family | RHEL, Rocky, AlmaLinux, CentOS Stream 9+ | `rhel` → `almalinux:9` |
| SUSE | SLES 15 SP6+, openSUSE Leap 15.6, Tumbleweed | `sles` → `opensuse/leap:15.6` |

The package installs `/usr/bin/ish`, the license and README, and registers
`/usr/bin/ish` in `/etc/shells` (removed again on uninstall, kept on upgrade),
so `chsh -s /usr/bin/ish` works.

## Build

Needs `git` plus `docker`. Works from macOS or Linux; no Rust or
rpmbuild is needed on the host. The tarball is `git archive HEAD`, so commit first.

```bash
packaging/rpm/build-rpm.sh                    # no argument on a terminal: pick from a menu
packaging/rpm/build-rpm.sh fedora             # one distro, default release
packaging/rpm/build-rpm.sh rhel:8 rhel:9      # several, with explicit releases
packaging/rpm/build-rpm.sh sles:tumbleweed
packaging/rpm/build-rpm.sh all                # fedora + rhel + sles defaults
packaging/rpm/build-rpm.sh --list             # show distros, defaults and images
packaging/rpm/build-rpm.sh fedora --no-check  # skip cargo test
```

`DISTRO` is `fedora`, `rhel`, `sles`, `host` or `all`; `DISTRO:RELEASE` picks
a release (`fedora:43`, `rhel:10`, `sles:15.6`, `sles:tumbleweed`). RPMs and the
SRPM end up in `dist/rpm/<distro>-<release>/rpms/`. Override the image with
`ISH_RPM_IMAGE_FEDORA`, `ISH_RPM_IMAGE_RHEL`, `ISH_RPM_IMAGE_SLES` (for example
a Rocky image, or `registry.suse.com/bci/bci-base:15.6` with SLES repositories
enabled). On an RPM-based machine with `dnf` or `zypper` and root access you can
build in place with `host`.

Inside the environment the script installs `rpm-build cargo rust gcc`, runs
`cargo vendor --locked`, and then `rpmbuild -ba`. Dependencies are vendored
into a second source tarball, so the build itself is offline (suitable for
mock, COPR, and the Open Build Service). `cargo test` runs in `%check`; build
with `--without check` to skip it.

## Requirements and notes

- Rust and Cargo 1.78 or newer, because `Cargo.lock` is format v4. That is
  satisfied by current Fedora, RHEL 9 (`cargo`/`rust` from AppStream, or
  `rust-toolset`), RHEL 8 with a recent `rust-toolset`, and SLES 15 SP6 /
  Leap 15.6. On older SUSE releases install a newer toolchain via rustup
  and build with `--target host`, or adjust `BuildRequires`.
- Debuginfo is disabled on RHEL 8 and older (a known empty-debugsources issue
  with Rust there); it is on elsewhere.
- Bumping the version: edit `Version:` in the spec to match `Cargo.toml` and add
  a `%changelog` entry.

## Other ways to build

- **mock**: `rpmbuild -bs` the spec with the two sources, then
  `mock -r fedora-44-x86_64 intentshell-*.src.rpm` (or `epel-9-x86_64`,
  `opensuse-leap-15.6-x86_64`).
- **COPR / OBS**: upload the SRPM produced above.
- **CI**: `github-workflow.yml.example` is a ready-made GitHub Actions workflow (copy it to `.github/workflows/rpm.yml`) that builds the three targets (Fedora 44, AlmaLinux 9, openSUSE Leap 15.6) and uploads the RPMs.
