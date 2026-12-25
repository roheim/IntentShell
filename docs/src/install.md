# Installation

IntentShell installs one program, `ish`. Pick the section for your system.
All packages install the man pages too (see [Man pages](man-pages.md)).

| System | How |
|---|---|
| macOS (Apple silicon or Intel) | [Disk image or tarball](#macos) |
| Fedora, RHEL, Rocky, AlmaLinux, CentOS Stream | [RPM](#fedora-rhel-and-suse-rpm) |
| SLES, openSUSE Leap, Tumbleweed | [RPM](#fedora-rhel-and-suse-rpm) |
| Debian, Ubuntu, Linux Mint, LMDE | [DEB](#debian-ubuntu-and-linux-mint-deb) |
| Arch Linux, Manjaro, EndeavourOS | [pacman package](#arch-linux-pacman) |
| Windows 10/11 | [Zip with installer](#windows) (native) or WSL2 with a Linux package |
| Anything else with Rust | [From source](building.md), or the `start-*.sh` launchers |
| Bundled modules (nginx, git, the databases, Docker, Kubernetes, SSH, ...) | [Module packages](#module-packages) |

The packages are built by the scripts in this repository (`build.sh`,
`packaging/rpm/build-rpm.sh`, `packaging/deb/build-deb.sh`,
`packaging/arch/build-arch.sh`). Builds are
described in [Building from source](building.md). The commands below use the
file names those scripts produce.

The Linux packages depend on `logrotate`, which rotates the
[activity log](logging.md). On macOS the installer sets it up with Homebrew.
They also add **ish** to the desktop's application menu, under System with the
terminals. It opens a terminal window running `ish`, in the terminal your desktop
uses for command-line programs.

## Windows

`powershell -ExecutionPolicy Bypass -File .\build-windows.ps1` on a machine with
Rust installed writes `dist\windows\ish-<version>-windows-<arch>.zip`, which
holds `ish.exe`, an installer, the licence and the README (the CI workflow
publishes the same zip as a build artifact). Unzip it and double-click
`install.cmd`, or run the installer from PowerShell:

```powershell
Expand-Archive ish-0.8.0-windows-x86_64.zip -DestinationPath .
powershell -ExecutionPolicy Bypass -File .\ish-0.8.0-windows-x86_64\install.ps1
```

It installs for your account only and needs no administrator rights:

- `ish.exe` goes to `%LOCALAPPDATA%\Programs\ish`, and that folder is added to
  your `PATH` (`-NoPath` leaves `PATH` alone, `-InstallDir` picks another folder).
- An **ish** shortcut goes in the Start menu. Like the ones for Command Prompt
  and PowerShell, it opens a terminal window in your home folder, in Windows
  Terminal if that is your default terminal. Right-click it to pin it to Start or
  the taskbar.

`ish.exe` is not signed, so Windows may ask you to confirm it the first time.
To upgrade, close `ish` and run the newer version's installer.

Differences from Linux and macOS: Unix tools such as `ls` and `grep` are not
installed by default, Unix permission bits are not saved by snapshots (only the
read-only attribute), and symbolic links need Developer Mode. The safety layer
recognises Windows commands such as `del`, `rd /s`, `Remove-Item`, `robocopy`
and `reg delete`. You can also run the Linux package inside WSL2.

## macOS

`./build.sh macos` on a Mac with Rust installed writes
`dist/macos/ish-<version>-macos-<arch>.dmg` and
`dist/macos/ish-<version>-macos-<arch>.tar.gz`.

The disk image holds `Install IntentShell.pkg`. Open the image and run the
installer; it puts `ish` in `/usr/local/bin`, the man pages in
`/usr/local/share/man`, the licence and README in `/usr/local/share/doc/ish`, and
the **ish** app in Applications.

Open **ish** from Applications, Spotlight or Launchpad to get a terminal window
running `ish`; drag it to the Dock to keep it there. It uses Terminal, or the
terminal app you made the default for `.command` files (iTerm2 has a menu item for
that). The app only starts the installed `ish`, so it needs `ish` in
`/usr/local/bin`, on your `PATH`, in `/opt/homebrew/bin` or in `~/.cargo/bin`.

If Homebrew is present it also runs `brew install logrotate` and
`brew services start logrotate`; after a manual (tarball) install, run those two
yourself.
The package is unsigned, so Gatekeeper asks you to confirm it the first time
(right-click, Open, or System Settings, Privacy & Security, Open Anyway).

The tarball holds the `ish` binary, `ish.app`, the licence, the README and the man pages,
for a manual install:

```console
$ tar -xzf ish-0.8.0-macos-arm64.tar.gz
$ sudo install -m 0755 ish /usr/local/bin/ish
$ cp -R ish.app /Applications/
$ sudo install -d /usr/local/share/man/man1 /usr/local/share/man/man5 /usr/local/share/man/man7
$ sudo install -m 0644 man/man1/*.1 /usr/local/share/man/man1/
$ sudo install -m 0644 man/man5/*.5 /usr/local/share/man/man5/
$ sudo install -m 0644 man/man7/*.7 /usr/local/share/man/man7/
```

`/usr/local/bin` is on the default `PATH`, and `man` on macOS normally searches
`/usr/local/share/man`. If `man ish` finds nothing, add the directory to
`MANPATH`. On Apple silicon with Homebrew you may prefer `/opt/homebrew/bin` and
`/opt/homebrew/share/man`.

`./build.sh macos --universal` builds one binary that runs on both Apple
silicon and Intel Macs.

## Fedora, RHEL and SUSE (RPM)

One spec file covers all three families. After building (see
[Building from source](building.md#rpm-packages)):

```console
# Fedora, RHEL, Rocky, AlmaLinux, CentOS Stream
$ sudo dnf install dist/rpm/fedora-44/rpms/intentshell-*.x86_64.rpm

# SLES, openSUSE
$ sudo zypper install dist/rpm/sles-15.6/rpms/intentshell-*.x86_64.rpm
```

The package installs `/usr/bin/ish`, the man pages, the licence and the README,
and adds `/usr/bin/ish` to `/etc/shells`. It removes that line again when you
uninstall the package, but not when you upgrade it.

Building needs Rust and Cargo 1.78 or newer. The packaging targets Fedora 44,
AlmaLinux 9 (for RHEL-family systems) and openSUSE Leap 15.6 (SLES 15 SP6).

## Debian, Ubuntu and Linux Mint (DEB)

```console
$ sudo apt install ./dist/deb/compat/debs/intentshell_*_amd64.deb
```

The `compat` build is made on Ubuntu 22.04 so that a single package installs on
Debian 12 and newer, Ubuntu 22.04 and newer, Linux Mint 21 and newer, and LMDE.
Distro-native builds for Debian 13 and Ubuntu 24.04 are available as the
`debian` and `ubuntu` targets. The package registers `/usr/bin/ish` in
`/etc/shells` through `add-shell` and removes it on remove and purge.

## Arch Linux (pacman)

```console
$ sudo pacman -U dist/arch/pkgs/intentshell-*.pkg.tar.zst
```

Built by `./build.sh arch` in an `archlinux` container, so it uses current Arch
Rust. The package installs `/usr/bin/ish`, the man pages, the licence and the
README, and adds `/usr/bin/ish` to `/etc/shells` (removed again on uninstall).

## Module packages

Each bundled module is packaged separately as `ish-module-<name>`, so you only
install the ones you want. Build them with `./build.sh modules` (output in
`dist/modules/`), then:

```console
$ sudo apt install ./dist/modules/deb/ish-module-nginx_*.deb     # Debian, Ubuntu, Mint
$ sudo dnf install dist/modules/rpm/ish-module-nginx-*.rpm    # or zypper install
$ sudo pacman -U dist/modules/arch/ish-module-nginx-*.pkg.tar.zst
$ sudo tar -xzf dist/modules/macos/ish-module-nginx-*-macos-*.tar.gz -C /usr/local
```

On macOS you can also open `dist/modules/macos/ish-module-<name>-<version>-macos-<arch>.dmg`
and run the installer in it. To install `ish` and the modules together, build
`./build.sh macos-bundle` and open
`dist/macos/ish-with-modules-<version>-macos-<arch>.dmg`: its installer adds `ish`
and all the modules, and **Customize** lets you leave modules out.

The bundled modules are native programs, so build or download the package for
your CPU architecture. The packages depend on `intentshell`, install into the system module directory
(`/usr/lib/ish/modules` on Linux, `/usr/local/share/ish/modules` on macOS) and
do not enable anything. In `ish`, run `module enable nginx` to load it at
startup. See [Modules](modules.md) and [Building from source](building.md#module-packages).

## Trying it without installing

From a source checkout, a launcher builds `ish` when it is missing or older
than the sources, then starts it. Arguments go straight to `ish`:

```console
$ ./start-linux.sh                    # or ./start-macos.sh
$ ./start-linux.sh -c "files --json"
$ ./start-windows.sh                  # Git Bash or MSYS2
```

Set `ISH_BIN` to run a different binary without building.

## Making ish your login shell

Once `ish` is listed in `/etc/shells`:

```console
$ chsh -s /usr/bin/ish
```

On macOS, add the path to `/etc/shells` first (`echo /usr/local/bin/ish | sudo
tee -a /etc/shells`), then run `chsh -s /usr/local/bin/ish`.

Think before doing this. `ish` is not POSIX, and many tools assume `$SHELL` can run
POSIX syntax. As a login shell `ish` reads `/etc/profile` and `~/.profile`. Using it
as your terminal's shell while keeping the system login shell as it is, is the
safer start: most terminal emulators let you set the command to run.

## Checking the installation

```console
$ ish --version
intentshell 0.8.0
$ ish -c 'echo hello from $0'
hello from intentshell
$ man ish
```

To run the project's own feature test against the installed binary:

```console
$ INTENTSHELL_HOME=$(mktemp -d) ish tests/features.ish
```

(The script is in the source tree; it writes to a scratch directory only.)

## Uninstalling

Remove the package (`dnf remove intentshell`, `zypper remove intentshell`,
`apt remove intentshell`), or delete the files you installed by hand (on macOS
also `/Applications/ish.app`). On Windows, run the installed copy of the installer:

```powershell
powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\ish\install.ps1" -Uninstall
```

Your state directory, `~/.intentshell`, is never removed. It contains your history
and the snapshot store; delete it yourself if you no longer want it.
