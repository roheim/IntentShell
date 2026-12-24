# RPM spec for IntentShell (ish).
#
# One spec for Fedora, RHEL-family (RHEL, Rocky, Alma, CentOS Stream) and
# SUSE (SLES, openSUSE Leap/Tumbleweed). Build with packaging/rpm/build-rpm.sh.
#
# Source0 is the project source tarball (git archive).
# Source1 is the output of `cargo vendor` (a tarball with a top-level vendor/
# directory) so the build needs no network access and works in mock/OBS/COPR.

# Rust binaries leave an empty debugsources list on RHEL 8 and 9 (rpmbuild errors out).
%if 0%{?rhel}
%global debug_package %{nil}
%endif

%bcond_without check

Name:           intentshell
Version:        0.8.0
Release:        1%{?dist}
Summary:        Intent-aware, snapshot-safe, AI-native shell

License:        GPL-2.0-only
URL:            https://github.com/roheim/IntentShell
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.xz

# Cargo.lock is format v4, which needs Rust/Cargo 1.78 or newer.
# Fedora, RHEL 9+ (rust-toolset / cargo), and SLES 15 SP6+ / Leap 15.6 meet that.
BuildRequires:  cargo >= 1.78
BuildRequires:  rust >= 1.78
BuildRequires:  gcc
BuildRequires:  tar
BuildRequires:  xz
%if %{with check}
# The module tests run ps and diff.
BuildRequires:  procps
BuildRequires:  diffutils
%endif

# Rotates the ish activity log (~/.intentshell/logs/ish.log).
Requires:       logrotate
Requires(post):   grep
Requires(postun): grep
Requires(postun): sed

%description
IntentShell (ish) is a shell for Linux and macOS with a built-in safety and
intent layer: natural-language command planning (offline by default),
plain-English command explanations, dry-run previews, automatic
content-addressed undo snapshots, structured tables with JSON output, and an
interactive line editor with syntax highlighting and completion.

%prep
%setup -q -n %{name}-%{version}
tar -xJf %{SOURCE1}
mkdir -p .cargo
cat > .cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
EOF

%build
export CARGO_HOME="$PWD/.cargo-home"
cargo build --release --locked --offline

%install
install -Dpm0755 target/release/ish %{buildroot}%{_bindir}/ish
install -Dpm0644 packaging/linux/ish.desktop %{buildroot}%{_datadir}/applications/ish.desktop
install -Dpm0644 assets/logo/ish-icon.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/ish.svg
install -Dpm0644 man/ish.1 %{buildroot}%{_mandir}/man1/ish.1
install -Dpm0644 man/ish-config.5 %{buildroot}%{_mandir}/man5/ish-config.5
install -Dpm0644 man/ish-builtins.7 %{buildroot}%{_mandir}/man7/ish-builtins.7
install -Dpm0644 man/ish-intent.7 %{buildroot}%{_mandir}/man7/ish-intent.7
install -Dpm0644 man/ish-language.7 %{buildroot}%{_mandir}/man7/ish-language.7
install -Dpm0644 man/ish-modules.7 %{buildroot}%{_mandir}/man7/ish-modules.7
install -Dpm0644 man/ish-repl.7 %{buildroot}%{_mandir}/man7/ish-repl.7
install -Dpm0644 man/ish-safety.7 %{buildroot}%{_mandir}/man7/ish-safety.7

%check
%if %{with check}
export CARGO_HOME="$PWD/.cargo-home"
export INTENTSHELL_HOME="$PWD/.ish-test-home"
cargo test --release --locked --offline
%endif

%post
# Register ish as a valid login shell (chsh requires it to be in /etc/shells).
if [ ! -f /etc/shells ]; then
    : > /etc/shells
fi
if ! grep -qxF '%{_bindir}/ish' /etc/shells; then
    echo '%{_bindir}/ish' >> /etc/shells
fi

%postun
# Only on full removal, not on upgrade.
if [ "$1" -eq 0 ] && [ -f /etc/shells ]; then
    sed -i '\|^%{_bindir}/ish$|d' /etc/shells
fi

%files
%license LICENSE
%doc README.md
%{_bindir}/ish
%{_datadir}/applications/ish.desktop
%{_datadir}/icons/hicolor/scalable/apps/ish.svg
%{_mandir}/man1/ish.1*
%{_mandir}/man5/ish-config.5*
%{_mandir}/man7/ish-*.7*

%changelog
* Thu Dec 24 2026 roheim <297956+roheim@users.noreply.github.com> - 0.8.0-1
- Update to 0.8.0: language additions, application icons, disk images, package fixes

* Thu Dec 24 2026 roheim <297956+roheim@users.noreply.github.com> - 0.7.0-1
- Update to 0.7.0: AI chat, ai.conf, Gemini, Kimi and DeepSeek providers

* Thu Dec 24 2026 roheim <297956+roheim@users.noreply.github.com> - 0.6.0-1
- Update to 0.6.0: named connections and conn add, activity log, logo

* Wed Dec 23 2026 roheim <297956+roheim@users.noreply.github.com> - 0.5.0-1
- Update to 0.5.0: all bundled modules versioned 0.5.0, release workflow

* Tue Dec 22 2026 roheim <297956+roheim@users.noreply.github.com> - 0.4.0-1
- Update to 0.4.0: Arch Linux packaging, distro/release selector for build-rpm.sh, push.sh release helper

* Tue Dec 22 2026 roheim <297956+roheim@users.noreply.github.com> - 0.3.0-1
- Update to 0.3.0: Windows port

* Mon Dec 21 2026 roheim <297956+roheim@users.noreply.github.com> - 0.2.0-1
- Update to 0.2.0: scripting basics, .ish feature tests, RPM packaging, build.sh

* Mon Dec 21 2026 roheim <297956+roheim@users.noreply.github.com> - 0.1.0-1
- Initial RPM packaging for Fedora, RHEL-family and SUSE
