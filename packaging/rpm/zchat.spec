# Fedora / openSUSE / RHEL-family (EPEL 10) spec for zchat + zchat-core.
# Crates are vendored (Source1, made by packaging/rpm/make-vendor.sh) so the
# build works offline (COPR, OBS, mock).
#   rpmbuild -ba packaging/rpm/zchat.spec  (sources in ~/rpmbuild/SOURCES)
# Build only the headless core (no GTK/Ruby):  --without gui
# The client also ships the static cores it uploads to bouncer servers
# (Source2, from the release, or `make cores cores-dist`):  --without cores
# leaves them out.

%bcond_without gui
%bcond_without cores
# The cores in /usr/lib/zchat are prebuilt static binaries, mostly for other
# architectures: they carry no build-id, which rpmbuild would refuse.
%if %{with cores}
%global _build_id_links none
%global _missing_build_ids_terminate_build 0
# Some are linked against the glibc of their own architecture: their
# libraries are not requirements of this package.
%global __requires_exclude_from ^%{_prefix}/lib/zchat/.*$
%global __provides_exclude_from ^%{_prefix}/lib/zchat/.*$
%endif
# Fedora defines this; openSUSE does not.
%{!?_metainfodir:%global _metainfodir %{_datadir}/metainfo}

Name:           zchat
Version:        0.2.22
Release:        1%{?dist}
Summary:        XChat/HexChat-style IRC client with Ruby scripting
License:        GPL-2.0-or-later
URL:            https://github.com/cban1980/zchat
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.xz
%if %{with cores}
Source2:        %{url}/releases/download/v%{version}/zchat-cores-%{version}-linux.tar.gz
%endif

BuildRequires:  cargo >= 1.87
BuildRequires:  rust >= 1.87
BuildRequires:  gcc
%if %{with gui}
BuildRequires:  pkgconfig(gtk4) >= 4.12
BuildRequires:  pkgconfig(libadwaita-1) >= 1.6
BuildRequires:  ruby-devel
BuildRequires:  clang-devel
BuildRequires:  desktop-file-utils
Requires:       hicolor-icon-theme
Recommends:     openssh-clients
Requires:       zchat-core = %{version}-%{release}
# The scripting prelude needs json, which is not in the Ruby library package
# (Fedora: rubygem-json; openSUSE: the ruby4.0 package provides it).
Requires:       rubygem(json)
%endif

%global _description %{expand:
zchat is an XChat/HexChat-style IRC client written in Rust with a GTK4 +
libadwaita UI and embedded Ruby scripting. It can attach to a zchat-core
bouncer over SSH.}

%description %_description

%package -n zchat-core
Summary:        Headless IRC bouncer core for zchat
%{?systemd_requires}
BuildRequires:  systemd-rpm-macros

%description -n zchat-core
zchat-core stays connected to your IRC networks and keeps backlog while
zchat is closed (Quassel-style). zchat attaches to it over SSH.

%prep
%autosetup -n %{name}-%{version} -a 1
%if %{with gui} && %{with cores}
tar -xzf %{SOURCE2}
%endif
mkdir -p .cargo
cat > .cargo/config.toml <<'CFG'
[source.crates-io]
replace-with = "vendored-sources"
[source.vendored-sources]
directory = "vendor"
CFG

%build
export RUSTFLAGS="%{?build_rustflags}"
%if %{with gui}
cargo build --release --offline --locked
%else
cargo build --release --offline --locked --no-default-features --bin zchat-core
%endif

%install
install -Dm755 target/release/zchat-core %{buildroot}%{_bindir}/zchat-core
install -Dm644 packaging/systemd/zchat-core@.service %{buildroot}%{_unitdir}/zchat-core@.service
%if %{with gui}
install -Dm755 target/release/zchat %{buildroot}%{_bindir}/zchat
install -Dm644 data/io.github.cban1980.zchat.desktop %{buildroot}%{_datadir}/applications/io.github.cban1980.zchat.desktop
install -Dm644 data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg
install -Dm644 data/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg %{buildroot}%{_datadir}/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg
install -Dm644 data/io.github.cban1980.zchat.metainfo.xml %{buildroot}%{_metainfodir}/io.github.cban1980.zchat.metainfo.xml
install -d %{buildroot}%{_datadir}/zchat/scripts
install -m644 data/scripts/*.rb %{buildroot}%{_datadir}/zchat/scripts/
%if %{with cores}
# Static binaries for other machines: nothing here to strip or link.
install -d %{buildroot}%{_prefix}/lib/zchat
install -m755 zchat-cores-%{version}/zchat-core-* %{buildroot}%{_prefix}/lib/zchat/
%endif
%endif

%check
%if %{with gui}
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.cban1980.zchat.desktop
%endif
cargo test --release --offline --locked --no-default-features --lib

%post -n zchat-core
%systemd_post 'zchat-core@.service'

%preun -n zchat-core
%systemd_preun 'zchat-core@*.service'

%postun -n zchat-core
%systemd_postun_with_restart 'zchat-core@*.service'

%if %{with gui}
%files
%license LICENSE
%doc README.md docs
%{_bindir}/zchat
%{_datadir}/applications/io.github.cban1980.zchat.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg
%{_datadir}/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg
%{_metainfodir}/io.github.cban1980.zchat.metainfo.xml
%{_datadir}/zchat/
%if %{with cores}
%{_prefix}/lib/zchat/
%endif
%endif

%files -n zchat-core
%license LICENSE
%{_bindir}/zchat-core
%{_unitdir}/zchat-core@.service

%changelog
* Sat Jan 02 2027 cban1980 - 0.2.22-1
- zchat also runs on Windows; nothing changes on Linux

* Sat Jan 02 2027 cban1980 - 0.2.21-1
- Coming back to the window clears the mention mark of the open buffer

* Thu Dec 31 2026 cban1980 - 0.2.20-1
- Click the topic in the header to change it; the channel settings window
  keeps the formatting codes of a topic

* Mon Dec 28 2026 cban1980 - 0.2.19-1
- Link previews: scripts can describe more sites (Zchat.preview_site), and
  posts without a picture show their text

* Mon Dec 28 2026 cban1980 - 0.2.18-1
- Files dropped on the chat and pictures pasted with Ctrl+V go to scripts
  that handle the :file event
- Link rule "images": open picture links from any site in an app
- Script settings: folders and files are picked with a button
- Mentions, private messages and joins look different in shape, and the
  default themes no longer depend on telling red from green
- Tab completes the nick you are talking with first

* Mon Dec 28 2026 cban1980 - 0.2.17-1
- Link previews: images, YouTube and Spotify (off by default)
- Emoji: matches listed while typing :name, replaced as it is finished
- Ignore masks also match reactions and typing from nicks with []\~
- WHOIS: "actually using host" reads the right way round
- zbus 5.19.1 (RUSTSEC-2026-0724); needs Rust 1.87 to build

* Sun Dec 27 2026 cban1980 - 0.2.16-1
- Bouncer: remembers closed queries across restarts and clients
- Bouncer: networks keep their ids when it restarts

* Sun Dec 27 2026 cban1980 - 0.2.15-1
- CTCPs and notices no longer open queries (bouncer mode)
- Notices go to the sender's query if one is open

* Sun Dec 27 2026 cban1980 - 0.2.14-1
- No "Unknown command: CAP" line on servers without CAP (DALnet)

* Sun Dec 27 2026 cban1980 - 0.2.13-1
- DCC file transfers: send, receive, resume, passive (reverse) DCC
- DCC chat in =nick buffers; File Transfers window and preferences

* Sat Dec 26 2026 cban1980 - 0.2.12-1
- CTCP fixes; client settings synced to the bouncer on attach
- Server replies shown in words where they belong; casemapping, STATUSMSG, PREFIX, ISUPPORT limits
- Accounts, SCRAM-SHA-256, require-SASL, typing/reactions/SETNAME, netsplit grouping, away restored
- Ban/except/invex/quiet lists, /quiet, host ban masks
- IRC operator commands, server notices buffer and filter rules

* Thu Dec 24 2026 cban1980 - 0.2.11-1
- Bouncer: re-attach keeps buffers and adds only missed lines
- Bouncer: backlog kept per channel/query; open queries restored on attach
- zchat-core attach exits when the core goes away

* Thu Dec 24 2026 cban1980 - 0.2.10-1
- Fix queries showing only their newest line after switching buffers
- Keep an open query when someone takes its nick

* Thu Dec 24 2026 cban1980 - 0.2.9-1
- Shorter README; the reference documentation moves to docs/ and is packaged

* Wed Dec 23 2026 cban1980 - 0.2.8-1
- Scripts: Zchat.popup, a card over the chat view that q or Esc closes
- Scripts: :backlog and :backlog_done events for the bouncer's replay

* Wed Dec 23 2026 cban1980 - 0.2.7-1
- The chat view keeps following new lines after scrolls that never moved it
- Remove the "new messages" read marker
- Faster printing with long scrollback; Linux-only cleanup

* Wed Dec 23 2026 cban1980 - 0.2.6-1
- Link handlers: open chosen sites' links with an app (YouTube in mpv, Spotify in Spotify)

* Wed Dec 23 2026 cban1980 - 0.2.5-1
- Channels open at their newest line also with a long backlog
- Identify again when NickServ asks after a services split or restart
- Mode prefix (@, +) in front of nicks in messages; no gap below the newest line

* Wed Dec 23 2026 cban1980 - 0.2.4-1
- NickServ identify built in, also done by the bouncer while detached
- dalnet services script; masked password script options
- Open buffers at their newest line; tighter message bar

* Wed Dec 23 2026 cban1980 - 0.2.3-1
- Fix the GUI hanging on Query from the member list's nick menu
- Preset servers that accept clients from Sweden

* Wed Dec 23 2026 cban1980 - 0.2.2-1
- Ship the static bouncer cores for all seven server architectures
- Scripts follow the scripts folder (~/.local/share/zchat/scripts)
- Fix the repeating update-core notice; do not retry networks without servers
- Preset networks IRCnet, EFnet and DALnet; built-in identd

* Tue Dec 22 2026 cban1980 - 0.2.1-1
- Fix embedded Ruby crash on Ruby 4.0; require rubygem(json)
- Build on openSUSE (metainfodir fallback)

* Tue Dec 22 2026 cban1980 - 0.2.0-1
- Themes, Ruby scripting API with external Ruby backend, bouncer setup
  assistant, IRCv3 support, security fixes, more platforms

* Tue Dec 22 2026 cban1980 - 0.1.0-1
- Initial package
