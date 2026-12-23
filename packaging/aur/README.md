# AUR packages

Two AUR packages for IntentShell (the binary is `ish`):

| AUR package       | Builds from                                   |
|-------------------|-----------------------------------------------|
| `intentshell`     | the GitHub `v$pkgver` release tarball (pinned sha256) |
| `intentshell-git` | `master` of the GitHub repo (`provides`/`conflicts` `intentshell`) |

Each directory is exactly what goes into its AUR git repo: `PKGBUILD`,
`.SRCINFO` and `intentshell.install` (adds/removes `/usr/bin/ish` in `/etc/shells`).
This is separate from `packaging/arch/`, which builds a local package from your
checkout for testing.

The AUR needs no license file for GPL-2.0-only (it is a common license under
`/usr/share/licenses/spdx`); the package metadata says `GPL-2.0-only`, matching
`Cargo.toml` and `LICENSE`.

## One-time setup (you do this)

1. Log in at <https://aur.archlinux.org> and paste a public SSH key into
   *My Account > SSH Public Key*. Make a dedicated key if you like:
   `ssh-keygen -t ed25519 -f ~/.ssh/aur` and add to `~/.ssh/config`:
   ```
   Host aur.archlinux.org
     IdentityFile ~/.ssh/aur
     User aur
   ```
2. Check the connection: `ssh -T aur@aur.archlinux.org` (prints a greeting; no shell).
3. Check the names are free: <https://aur.archlinux.org/packages?K=intentshell>.
   Pushing to a new name creates the package; an existing one you do not own is rejected.
4. Set the `# Maintainer:` line in both PKGBUILDs to the name and e-mail you want
   public (it is currently the GitHub noreply address).

## Publish

```bash
packaging/aur/publish.sh --dry-run   # clones the (empty) AUR repos, shows what would be pushed
packaging/aur/publish.sh             # asks, commits and pushes both
```

Or by hand, per package: `git clone ssh://aur@aur.archlinux.org/intentshell.git`,
copy `PKGBUILD`, `.SRCINFO`, `intentshell.install` in, `git add`, `git commit`,
`git push` (the branch must be `master`).

## Releasing a new version

1. Tag and push `vX.Y.Z` on GitHub.
2. In `intentshell/PKGBUILD` set `pkgver`, reset `pkgrel=1`, then
   `updpkgsums && makepkg --printsrcinfo > .SRCINFO` on an Arch machine (or in the
   container: `verify.sh` fails if `.SRCINFO` is stale). The sha256 is of
   `https://github.com/roheim/IntentShell/archive/refs/tags/vX.Y.Z.tar.gz`.
3. `publish.sh intentshell`. `intentshell-git` needs no change for new releases
   (AUR helpers compute `pkgver()` themselves).

## Verify

`packaging/aur/verify.sh` builds both packages in a clean `archlinux` container
(amd64, emulated on Apple Silicon), runs `namcap` on the PKGBUILDs and packages,
checks `.SRCINFO` is current, installs the package, runs `ish` and checks
`/etc/shells` is set and cleaned up. Needs Docker and network access.

Last run (Arch container, 0.5.0): both packages build, all tests pass, `.SRCINFO`
is current, `ish` runs and `/etc/shells` is managed correctly. `namcap` reports
only informational warnings: `ld-linux` unused and `gcc-libs` "may not be
needed" (the binary does link `libgcc_s`, so the dependency stays).
