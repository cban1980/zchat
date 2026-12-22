# Packaging zchat

Two programs come out of one source tree:

- **zchat** — the GTK4/libadwaita client with embedded Ruby (`cargo build --release`).
- **zchat-core** — the headless bouncer (`cargo build --release --no-default-features --bin zchat-core`): no GTK, no Ruby, only a C compiler for *ring*.

Most recipes build both and split them into two packages, so servers can install `zchat-core` alone.

General build requirements: Rust ≥ 1.85, a C compiler; for the client also GTK ≥ 4.12, libadwaita ≥ 1.6, Ruby (MRI 3.3–4.0) with headers, libclang (bindgen for rb-sys), pkg-config. zchat links the libruby it was built against: rebuild on Ruby minor-version bumps. Where Ruby is installed under a versioned name (`ruby34` on the BSDs, keg-only on Homebrew) the recipes point `RUBY=` at it; `LIBCLANG_PATH=` likewise for libclang.

Status legend: **verified** = built (and where noted installed/run) here; **untested** = written to the platform's conventions but never run on it. CI for most of them is in [`.github/workflows/platforms.yml`](../.github/workflows/platforms.yml).

| Directory | Platform | Status |
|---|---|---|
| `arch/` | Arch Linux (PKGBUILD) | see the Arch section (other maintainer) |
| `debian/` → `Cargo.toml` `[package.metadata.deb]` | Debian, Ubuntu, Mint, Crostini | **verified** (Debian 13, rustc 1.85, Ruby 3.3: both .debs built and installed) |
| `rpm/` | Fedora, openSUSE, RHEL/EPEL | **verified** (Fedora 45, Ruby 4.0: rpmbuild, both rpms installed); openSUSE/EPEL untested |
| `alpine/` | Alpine | **verified** `abuild -r` builds, tests and packages all subpackages (alpine:latest); not installed |
| `gentoo/` | Gentoo | untested |
| `void/` | Void Linux | untested |
| `nix/` + `/flake.nix` | Nix, NixOS | untested |
| `appimage/` | any glibc Linux | untested |
| `snap/` | Ubuntu Snap | untested |
| `container/` | Docker, Podman | **verified** (image built, core running, `docker exec … status` / `attach`) |
| `systemd/`, `openrc/`, `runit/` | system services for the core | untested (OpenRC/runit) / systemd unit syntax only |
| `freebsd/` | FreeBSD port (DragonFly DPorts follows) | untested; core cross-checks clean for x86_64-unknown-freebsd |
| `openbsd/` | OpenBSD port | untested |
| `netbsd/` | NetBSD pkgsrc (also pkgsrc on illumos/macOS) | untested; core cross-checks clean |
| `illumos/` | OmniOS, OpenIndiana, SmartOS, Solaris 11 (SMF) | untested; core cross-checks clean for x86_64-unknown-illumos |
| `macos/` | Homebrew formulas, `.app` bundle, LaunchAgent | untested; core cross-compiles for x86_64/aarch64-apple-darwin |
| `windows/` | MSYS2 build, Inno Setup, Scoop, winget | core **verified** for x86_64-pc-windows-gnu (serve/status/attach under Wine); GUI and installers untested |
| `bsd/gen-crates.sh` | regenerates the BSD crate lists from Cargo.lock | verified |

Static cores for more Linux architectures (named `zchat-core-<uname -m>`, the scheme the client looks for): riscv64, ppc64le, loongarch64 (musl) and s390x (glibc 2.17) build with `cargo zigbuild` and were run under qemu-user (**verified**); see the `extra-arch-cores` job in platforms.yml.

---

## Debian / Ubuntu (.deb)

Build deps: `cargo rustc libgtk-4-dev libadwaita-1-dev ruby-dev libclang-dev pkg-config build-essential dpkg-dev` (Debian ≥ 13, Ubuntu ≥ 24.10 for libadwaita 1.6).

```sh
cargo install cargo-deb --version "~2.7" --locked   # 2.7 builds with Debian's rustc 1.85
cargo deb                  # target/debian/zchat_<ver>_<arch>.deb   (client; depends on zchat-core)
cargo deb --variant core   # target/debian/zchat-core_<ver>_<arch>.deb (no GTK)
sudo apt install ./target/debian/zchat*.deb
```

`zchat-core` ships `zchat-core@.service`: `sudo systemctl enable --now zchat-core@alice` runs a bouncer for user alice. Per-user installs (the client's "Set up core") use a user unit instead.

## Fedora / openSUSE / RHEL (.rpm)

Build deps: `rpm-build cargo rust gcc pkgconfig(gtk4) pkgconfig(libadwaita-1) ruby-devel clang-devel desktop-file-utils systemd-rpm-macros`.

```sh
packaging/rpm/make-vendor.sh          # sources + vendored crates → ~/rpmbuild/SOURCES
rpmbuild -ba packaging/rpm/zchat.spec # --without gui: only zchat-core
```

The vendored tarball makes the build work offline (COPR, OBS, mock). Packages: `zchat`, `zchat-core` (with `zchat-core@.service`).

## Alpine

```sh
cp packaging/alpine/* ~/aports/testing/zchat/ && cd ~/aports/testing/zchat
abuild checksum && abuild -r
```

Subpackages: `zchat`, `zchat-core`, `zchat-core-openrc` (`/etc/init.d/zchat-core`, set `ZCHAT_CORE_USER` in `/etc/conf.d/zchat-core`; symlink `zchat-core.<user>` for more users).

## Gentoo

`packaging/gentoo/net-irc/zchat/zchat-9999.ebuild` (live ebuild; for releases copy to `zchat-<ver>.ebuild` and fill `CRATES` with `pycargoebuild`). `USE=-gui` builds only the core. OpenRC service included.

## Void Linux

Copy `packaging/void/srcpkgs/zchat` (and the `zchat-core` symlink) into `void-packages/srcpkgs/`, run `xgensum -i zchat`, then `./xbps-src pkg zchat`. The `zchat-core` subpackage installs a runit service (`/etc/sv/zchat-core`, user in `conf`).

## Nix / NixOS

```sh
nix build .#zchat        # client (+ core)
nix build .#zchat-core   # core only
nix run .
```

NixOS bouncer host:

```nix
{ inputs.zchat.url = "github:cban1980/zchat";
  # in your configuration:
  imports = [ inputs.zchat.nixosModules.zchat-core ];
  services.zchat-core.users = [ "alice" ]; }
```

## AppImage

On the oldest distro you want to support with libadwaita ≥ 1.6 (Debian 13 is used in CI):

```sh
packaging/appimage/build-appimage.sh     # → target/appimage/zchat-<arch>.AppImage
```

Uses linuxdeploy + linuxdeploy-plugin-gtk (GTK 4), bundles libruby and the Ruby standard library (an AppRun hook sets `RUBYLIB`). If a static core was built (`target/<arch>-unknown-linux-musl/release/zchat-core`) it is bundled for "Set up core".

## Snap

`packaging/snap/snapcraft.yaml` (strict, gnome extension). Needs a GNOME SDK snap with libadwaita ≥ 1.6 — check `snapcraft extensions`. Untested.

## Containers (core only)

```sh
docker build -f packaging/container/Containerfile -t zchat-core .
docker compose -f packaging/container/compose.yaml up -d
docker exec zchat-core zchat-core status
docker exec -i zchat-core zchat-core import-config < ~/.config/zchat/config.toml && docker restart zchat-core
```

A static musl core on Alpine (~25 MB image), non-root (uid 1000), state in the `/data` volume, read-only root filesystem, no ports (outgoing IRC only). To attach from zchat over SSH, put `packaging/container/zchat-core-docker` on the server as `~/.local/bin/zchat-core` (the path zchat runs); it forwards to `docker exec -i zchat-core zchat-core …`. Use the client's **Test Connection**, not "Set up core" (that would replace the shim). The SSH user needs docker access (or use rootless Podman with `ZCHAT_CONTAINER_ENGINE=podman`).

## WSL and ChromeOS

Both are Linux: use the Debian/Ubuntu or Fedora packages, the AppImage or Flatpak.

- **WSL 2**: WSLg runs the GTK client (Wayland). The tray needs an SNI host, which WSLg lacks: it stays off. A core in WSL only keeps running with systemd enabled (`[boot] systemd=true` in `/etc/wsl.conf`) and the distro running; a real server is the better bouncer host.
- **ChromeOS (Crostini)**: the default container is Debian 12, whose libadwaita is too old — upgrade the container to Debian 13 or use the Flatpak.

## FreeBSD (and DragonFly BSD)

Port in `packaging/freebsd/net-im/zchat` (copy to `/usr/ports/net-im/zchat`):

```sh
make makesum                    # fill distinfo
make install                    # GUI option on: client + core
make config                     # turn GUI off for a server: core only
sysrc zchat_core_enable=YES zchat_core_runas=alice && service zchat_core start
```

Uses `USES=cargo`, `Makefile.crates` (regenerate with `packaging/bsd/gen-crates.sh` or `make cargo-crates`). The rc.d script runs the core under daemon(8) as `zchat_core_runas`, logging to syslog. DragonFly's DPorts are generated from FreeBSD ports, so the same port applies (Rust is tier 3 there; untested).

## OpenBSD

Port in `packaging/openbsd/net/zchat` (copy to `/usr/ports/net/zchat`, or `mystuff/`):

```sh
make makesum && make install           # client + core
env FLAVOR=no_gui make install         # core only
rcctl enable zchat_core && rcctl set zchat_core user alice && rcctl start zchat_core
```

Rust on OpenBSD comes from ports (`lang/rust`) and links dynamically (static binaries are not supported). WANTLIB is a best guess: run `make port-lib-depends-check`.

## NetBSD (pkgsrc)

`packaging/netbsd/chat/zchat` → `/usr/pkgsrc/chat/zchat`; `make distinfo && make install`. `PKG_OPTIONS.zchat=-gui` for core only. rc.d script: `zchat_core=YES`, `zchat_core_runas=alice`. pkgsrc also runs on illumos (SmartOS/OmniOS) and macOS, so this recipe covers the core there too. Whether pkgsrc's `x11/libadwaita` is new enough was not checked.

## illumos (OmniOS, OpenIndiana, SmartOS) and Solaris 11

No GTK4/libadwaita packages: core only. Build with Rust from the OS (`ooce/developer/rust` on OmniOS, pkgsrc on SmartOS, rustup on OpenIndiana/Solaris):

```sh
cargo build --release --no-default-features --bin zchat-core
```

`zchat-core install` starts it but cannot add a boot entry (illumos cron has no `@reboot`); import `packaging/illumos/zchat-core.xml` (SMF, one instance per user — instructions inside).

## macOS (Apple Silicon and Intel)

Homebrew (builds natively, so each architecture gets its own bottle):

```sh
brew install --HEAD packaging/macos/zchat.rb        # client + core
brew install --HEAD packaging/macos/zchat-core.rb   # core only (no GTK)
brew services start zchat-core                      # bouncer as a LaunchAgent/Daemon
```

`packaging/macos/make-app.sh` builds `zchat.app` (uses Homebrew's GTK/Ruby, not self-contained) and a universal2 `zchat-core-macos-universal` with `lipo`. Per-user installs without Homebrew: `zchat-core install` writes `~/Library/LaunchAgents/io.github.cban1980.zchat-core.plist` (template also in `macos/`). No tray icon on macOS yet.

## Windows (x64 and ARM64)

Build in MSYS2 — **UCRT64** for x64, **CLANGARM64** for Windows on ARM (GTK and Ruby are MinGW builds; MSVC can't embed Ruby):

```sh
pacman -S --needed $MINGW_PACKAGE_PREFIX-{rust,gtk4,libadwaita,ruby,clang,pkgconf,ntldd,librsvg,imagemagick} git zip
packaging/windows/build-msys2.sh                 # → target/windows/zchat/ and a .zip
iscc /DArch=x64 packaging\windows\zchat.iss      # per-user installer (no admin)
```

The bundle carries the GTK DLLs, gdk-pixbuf loaders, compiled schemas, Adwaita icons and the Ruby standard library next to `bin/`. `scoop/zchat.json` and `winget/` manifests point at release assets (hashes to fill in on release). The client uses Windows' built-in OpenSSH (`ssh.exe`) to reach a core; "Set up core" needs a Unix server. A core on Windows listens on a per-user named pipe (owner-only DACL) and `zchat-core install` adds a logon task; serve/status/attach were run under Wine, `install` was not. No tray yet.

## Not supported

- **Haiku**: no GTK 4; tokio/mio do not support Haiku.
- **Phones** (Android, iOS): not supported.
