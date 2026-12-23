# Packaging zchat

zchat is two programs:

- **`zchat`** — the GTK4/libadwaita client. Links libruby (embedded MRI) at
  build time, so a package must be rebuilt when the Ruby soname changes.
- **`zchat-core`** — the headless bouncer. The client uploads it to a server
  over SSH ("Set Up Core on Server…"), so packages ship **static musl builds
  for every server architecture**, not just the host's:

  | Server `uname -m` | File | Rust target |
  |---|---|---|
  | `x86_64` | `zchat-core-x86_64` | `x86_64-unknown-linux-musl` |
  | `aarch64` / `arm64` (Raspberry Pi 3/4/5 with a 64-bit OS) | `zchat-core-aarch64` | `aarch64-unknown-linux-musl` |
  | `armv7l` / `armv8l` (Raspberry Pi 2/3/4 with a 32-bit OS) | `zchat-core-armv7` | `armv7-unknown-linux-musleabihf` |
  | `riscv64` | `zchat-core-riscv64` | `riscv64gc-unknown-linux-musl` (cargo zigbuild) |
  | `ppc64le` | `zchat-core-ppc64le` | `powerpc64le-unknown-linux-musl` (cargo zigbuild) |
  | `loongarch64` | `zchat-core-loongarch64` | `loongarch64-unknown-linux-musl` (cargo zigbuild) |
  | `s390x` | `zchat-core-s390x` | `s390x-unknown-linux-gnu.2.17` (cargo zigbuild; glibc ≥ 2.17) |

  ARMv6 (Pi 1, Pi Zero) is not covered.

  Each release has all seven in **`zchat-cores-<ver>-linux.tar.gz`**
  (`zchat-cores-<ver>/zchat-core-<arch>`, plus `SHA256SUMS`; made with `make
  cores cores-dist`). The distro recipes take the cores from it, since few
  distro toolchains can build them all, and install them into
  `/usr/lib/zchat/` in the client package. Their own `zchat-core` package
  is built from source for the host.

## Where the client looks for cores

For a server whose `uname -m` maps to `<arch>`, the first existing file wins:

1. `$ZCHAT_CORE_BINARY` (any file, used as-is)
2. `/usr/lib/zchat/zchat-core-<arch>`
3. `<dir of zchat>/zchat-core-<arch>`
4. `<prefix>/lib/zchat/zchat-core-<arch>`, where zchat is `<prefix>/bin/zchat`
   (covers `/usr/local`, `~/.local`, Flatpak's `/app`)
5. `target/<triple>/{release,debug}/zchat-core` (running from a source tree)
6. host arch only: `/usr/lib/zchat/zchat-core`, `zchat-core-static` or
   `zchat-core` next to the executable

So install the cores as **`<libdir>/zchat/zchat-core-<arch>`** (libdir
`/usr/lib`, not `/usr/lib64`, or next to the binary), and optionally symlink
the host one to `<bindir>/zchat-core`.

## Building the static cores

```sh
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl armv7-unknown-linux-musleabihf
packaging/build-cores.sh                 # all three → target/cores/zchat-core-<arch>
packaging/build-cores.sh x86_64          # just one
```

Requirements: **clang** (compiles ring's C/asm for any target) and
**rust-lld** (ships with rustup toolchains; otherwise install lld and the
script uses `ld.lld`). No musl-gcc or cross sysroot is needed: Rust's musl
targets bring their own libc. The settings live in `.cargo/config.toml`, so a
plain `cargo build --release --no-default-features --bin zchat-core --target
<triple>` works too. To smoke-test ARM builds on x86_64, `qemu-user-static`
with binfmt runs them directly (`target/cores/zchat-core-aarch64 version`).

`zchat --version` and `zchat-core version` print the same string: the Cargo
version plus the git commit (`0.2.5 (1a2b3c4)`). Builds without `.git` can
set `ZCHAT_GIT_HASH`.

## Generic Linux (Makefile, tarball)

```sh
make                              # client + all cores (CORE_ARCHES="x86_64 aarch64 armv7")
make CORE_ARCHES=x86_64           # only the native core: no cross targets needed
make check                        # cargo test
sudo make install                 # PREFIX=/usr/local
make PREFIX=~/.local install      # per user
make DESTDIR=pkgdir PREFIX=/usr install   # for distro packages
make uninstall
make dist                         # target/dist/zchat-<ver>-linux-<arch>.tar.gz
```

Installs `bin/zchat`, `lib/zchat/zchat-core-<arch>`, a `bin/zchat-core`
symlink to the host one, the desktop file, AppStream metainfo, scalable and
symbolic icons, README, LICENSE and the example scripts in
`share/zchat/scripts/`. Variables: `PREFIX`, `DESTDIR`, `BINDIR`, `LIBDIR`,
`DATADIR`, `CARGO_FLAGS` (default `--locked`), `CORE_ARCHES`, `TARGET_DIR`.

The release tarball is the same tree plus `install.sh`:

```sh
tar xf zchat-0.2.5-linux-x86_64.tar.gz && cd zchat-0.2.5-linux-x86_64
./install.sh                 # ~/.local (as root: /usr/local); --prefix DIR; --uninstall
```

It needs gtk4, libadwaita ≥ 1.6, the Ruby it was built against (3.4 on the
release builds, which are made on Arch) and openssh.

## Arch Linux

`packaging/arch/PKGBUILD` (`zchat`, replaces the older `zchat-git`):

```sh
cd packaging/arch
gh release download v0.2.5 -R cban1980/zchat -p 'zchat-cores-*'   # while the repo is private
makepkg -si
```

Builds the client and `zchat-core` from the release tag, runs `cargo test`
in `check()`, and installs the seven static cores from the release's
`zchat-cores` tarball into `/usr/lib/zchat/`, plus `zchat-core@.service`,
desktop file, metainfo and icons. Rebuild after a `ruby` soname bump.

## Flatpak

`packaging/flatpak/io.github.cban1980.zchat.yml` — GNOME 51 runtime, Rust
and LLVM (libclang for the Ruby bindings) SDK extensions; Ruby 3.4 and the
OpenSSH client are built as modules.

```sh
# 1. vendored crates for the offline build (re-run when Cargo.lock changes)
curl -LO https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
python3 flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json
# 2. cores to bundle (built outside the sandbox)
make cores
# 3. build and install for this user
flatpak install --user flathub org.gnome.Sdk//51 org.freedesktop.Sdk.Extension.rust-stable//26.08 org.freedesktop.Sdk.Extension.llvm22//26.08
flatpak-builder --user --install --force-clean build-flatpak packaging/flatpak/io.github.cban1980.zchat.yml
flatpak run io.github.cban1980.zchat
```

(`flatpak-cargo-generator.py` needs Python's `aiohttp` and `tomlkit`.)
`cargo-sources.json` is git-ignored because it goes stale with every
`Cargo.lock` change; commit it in the Flathub repo instead. For Flathub,
replace the `dir` sources with a `git` source (tag + commit) and the cores
with `file` sources of the release's `zchat-core-<arch>` assets (+ sha256).

**SSH and the sandbox.** The bouncer link runs `ssh`. The manifest bundles
the OpenSSH client and grants `~/.ssh` (read-write, so new hosts can be added
to `known_hosts`) and the ssh-agent socket — the sandbox otherwise stays
intact. The alternative, a `/app/bin/ssh` wrapper calling `flatpak-spawn
--host ssh`, uses your host's ssh and its config exactly, but needs
`--talk-name=org.freedesktop.Flatpak`, which allows running any host command
and so defeats the sandbox. It is included, commented out, in the manifest.

Other notes: the tray uses `--talk-name=org.kde.StatusNotifierWatcher` and
`--own-name=org.kde.*`; the waybar status file is shared through
`xdg-run/zchat`; config and logs live in `~/.var/app/io.github.cban1980.zchat/`
(copy `~/.config/zchat` there to reuse a native setup); Ruby scripts can only
use gems bundled in the Flatpak.

## Desktop integration files

| File | Installed as |
|---|---|
| `data/io.github.cban1980.zchat.desktop` | `share/applications/` |
| `data/io.github.cban1980.zchat.metainfo.xml` | `share/metainfo/` |
| `data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg` | `share/icons/hicolor/scalable/apps/` |
| `data/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg` | `share/icons/hicolor/symbolic/apps/` |

Validate after changes:

```sh
desktop-file-validate data/io.github.cban1980.zchat.desktop
appstreamcli validate data/io.github.cban1980.zchat.metainfo.xml
```

Add a `<release>` entry to the metainfo for every release.

## Releases (GitHub)

`.github/workflows/release.yml` runs on `v*` tags (and manually, without
publishing): static cores for all seven server architectures (x86_64, aarch64,
armv7, riscv64, ppc64le, loongarch64, s390x; run in qemu where possible), the
cores tarball the distro packages bundle, the Linux x86_64 tarball, the Arch,
Debian, Fedora, openSUSE, Alpine and Void packages, the AppImage and the
Flatpak, `SHA256SUMS`, and a GitHub Release with all of them. To add a
platform, add a job uploading an artifact named `dist-<name>` and list it in
the `release` job's `needs`. Dependabot (`.github/dependabot.yml`) proposes
weekly updates of the pinned actions and of the Cargo dependencies.

## Local release builds (without GitHub Actions)

`tools/release/` builds the same artifact set from a git tag with Docker, for
when Actions is unavailable (billing, outage) or to rehearse a release:

```sh
tools/release/build.sh v0.2.5                 # everything, then verify
tools/release/build.sh 0.2.5 deb apk          # some targets (cores are built first)
tools/release/build.sh --dry-run 0.2.5        # print the commands only
tools/release/build.sh --reuse-cores 0.2.5 flatpak   # keep OUT/0.2.5/work/cores
```

Targets: `cores tarball arch deb fedora suse apk void appimage flatpak`.
Options: `--out DIR` (default `target/release-local`), `--cache DIR` (default
`~/.cache/zchat-release`: the cores' cargo target dir, a void-packages clone,
flatpak-builder state and the generated `cargo-sources.json`), `--jobs N`,
`--no-tests`, `--no-verify`.

What it does, in `OUT/<version>/`:

1. `work/`: `git archive` of the tag (`src/zchat-<ver>/`, `zchat-<ver>.tar.gz`)
   and a bare clone of it (for the Arch and rpm recipes). Nothing is built
   from the working tree, so uncommitted changes are never in a release.
2. `cores` (on the host): the seven static cores with `packaging/build-cores.sh`
   and `cargo zigbuild`, `make cores-dist`, and a smoke run of every core the
   host (or qemu-user) can execute. Needs rustup, clang, make, `zig`
   (`ZIG_DIR=/path/to/zig-dir` if not on `PATH`) and docker. It runs
   `rustup target add` and installs `cargo-zigbuild` when missing.
3. every other target, in parallel, in its pinned container
   (`tools/release/targets/<target>.sh`, mounting `work/` read-only).
   The distro recipes get the cores tarball and the tag's source exactly as
   they would from the release (the Arch, Alpine, Void and rpm recipes are
   patched in the container to use the local files instead of GitHub URLs,
   like in `release.yml`).
4. `dist/`: everything a release uploads (packages, tarballs, the cores
   tarball, `zchat-core-<ver>-linux-<arch>`) plus `SHA256SUMS`.
5. verification (`tools/release/verify.sh`), per package: install it in a clean
   container of its distribution, check that the seven cores are in
   `/usr/lib/zchat`, run the offscreen GUI scenarios of `tools/smoke/smoke.py`
   and `tools/smoke/core-setup-e2e.sh` against a throwaway sshd container of a
   different libc. Results in `verify/<target>.txt`.

`SUMMARY.txt` lists the per-target build exit codes, the verification verdicts
and the files in `dist/`; `logs/<target>.log` has each build's output. The exit
status is 0 only when everything built and verified. The script never pushes,
tags or publishes: attach `dist/*` to the release by hand (`gh release create`
/ `gh release upload`), and the package recipes' checksums follow from it.

All container images are pinned by digest in **`tools/release/images.env`**
(the one place for the local side). `.github/workflows/release.yml` repeats
them, since a workflow cannot source that file; `tools/release/check-drift.sh`
fails when the two differ (it also compares the flatpak generator pin and the
core architectures). Bump an image in both, run `check-drift.sh`, and run
`actionlint` on the workflow. Differences that remain on purpose: the local
Arch/rpm builds use a tag clone instead of the workflow's checkout, and
void-packages is cloned unpinned in both.

---

# Other distributions and operating systems

Everything above is the Linux packaging (static cores, Makefile/tarball, Arch, Flatpak, releases). This part covers the rest.

Two programs come out of one source tree:

- **zchat** — the GTK4/libadwaita client with embedded Ruby (`cargo build --release`).
- **zchat-core** — the headless bouncer (`cargo build --release --no-default-features --bin zchat-core`): no GTK, no Ruby, only a C compiler for *ring*.

Most recipes build both and split them into two packages, so servers can install `zchat-core` alone.

General build requirements: Rust ≥ 1.85, a C compiler; for the client also GTK ≥ 4.12, libadwaita ≥ 1.6, Ruby (MRI 3.3–4.0) with headers, libclang (bindgen for rb-sys), pkg-config. zchat links the libruby it was built against: rebuild on Ruby minor-version bumps. Where Ruby is installed under a versioned name (`ruby34` on the BSDs, keg-only on Homebrew) the recipes point `RUBY=` at it; `LIBCLANG_PATH=` likewise for libclang.

Status legend: **verified** = built (and where noted installed/run) here; **untested** = written to the platform's conventions but never run on it. Only the Linux packages are built and tested for releases (`.github/workflows/release.yml`, or locally `tools/release/build.sh`): Arch, Debian, Fedora, openSUSE and Gentoo. The other recipes are kept but not built anywhere, so they may lag behind.

| Directory | Platform | Status |
|---|---|---|
| `debian/` → `Cargo.toml` `[package.metadata.deb]` | Debian, Ubuntu, Mint, Crostini | **verified** (Debian 13, rustc 1.85, Ruby 3.3: both .debs built, installed, GUI smoke-tested) |
| `rpm/` | Fedora, openSUSE, RHEL/EPEL | **verified** (Fedora 45 and openSUSE Tumbleweed, Ruby 4.0: built, installed, GUI smoke-tested); EPEL untested |
| `alpine/` | Alpine | **verified** (Alpine 3.25, Ruby 4.0: `abuild -r`, installed, GUI smoke-tested) |
| `gentoo/` | Gentoo | **verified** (release ebuild emerged in a Gentoo stage3 container, GUI smoke-tested) |
| `void/` | Void Linux | **verified** (`xbps-src pkg`, installed, GUI smoke-tested) |
| `nix/` + `/flake.nix` | Nix, NixOS | untested |
| `appimage/` | any glibc Linux | **verified** (built on Debian 13, GUI smoke-tested on Fedora 45) |
| `flatpak/` | any Linux with Flatpak | **verified** (GNOME 51 runtime: bundle built, installed, GUI smoke-tested in the sandbox) |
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

Static cores for more Linux architectures (named `zchat-core-<uname -m>`, see "Where the client looks for cores"): riscv64, ppc64le, loongarch64 (musl) and s390x (glibc 2.17) build with `cargo zigbuild` and were run under qemu-user (**verified**); they are built with the rest by `tools/release/cores.sh` and the `cores` job in release.yml.

---

## Debian / Ubuntu (.deb)

Build deps: `cargo rustc libgtk-4-dev libadwaita-1-dev ruby-dev libclang-dev pkg-config build-essential dpkg-dev` (Debian ≥ 13, Ubuntu ≥ 24.10 for libadwaita 1.6).

```sh
cargo install cargo-deb --version "~2.7" --locked   # 2.7 builds with Debian's rustc 1.85
mkdir -p target/cores && tar -xzf zchat-cores-<ver>-linux.tar.gz -C target/cores --strip-components=1   # or: make cores
cargo deb                  # target/debian/zchat_<ver>_<arch>.deb   (client + cores; depends on zchat-core)
cargo deb --variant core   # target/debian/zchat-core_<ver>_<arch>.deb (no GTK)
sudo apt install ./target/debian/zchat*.deb
```

`zchat-core` ships `zchat-core@.service`: `sudo systemctl enable --now zchat-core@alice` runs a bouncer for user alice. Per-user installs (the client's "Set up core") use a user unit instead.

## Fedora / openSUSE / RHEL (.rpm)

Build deps: `rpm-build cargo rust gcc pkgconfig(gtk4) pkgconfig(libadwaita-1) ruby-devel clang-devel desktop-file-utils systemd-rpm-macros`.

```sh
packaging/rpm/make-vendor.sh          # sources + vendored crates → ~/rpmbuild/SOURCES
cp zchat-cores-<ver>-linux.tar.gz ~/rpmbuild/SOURCES/   # Source2, from the release
rpmbuild -ba packaging/rpm/zchat.spec # --without gui: only zchat-core; --without cores: no Source2
```

The vendored tarball makes the build work offline (COPR, OBS, mock). Packages: `zchat` (with the cores in `/usr/lib/zchat/`), `zchat-core` (with `zchat-core@.service`).

## Alpine

```sh
cp packaging/alpine/* ~/aports/testing/zchat/ && cd ~/aports/testing/zchat
abuild checksum && abuild -r
```

The client package includes the cores from the release's `zchat-cores` tarball (a source in the APKBUILD; while the repo is private, put the file next to the APKBUILD). Subpackages: `zchat`, `zchat-core`, `zchat-core-openrc` (`/etc/init.d/zchat-core`, set `ZCHAT_CORE_USER` in `/etc/conf.d/zchat-core`; symlink `zchat-core.<user>` for more users).

## Gentoo

`packaging/gentoo/net-irc/zchat/zchat-<ver>.ebuild` builds a release from three release files: the source tarball, `zchat-<ver>-crates.tar.xz` (the crates, vendored with `tools/release/gentoo-crates.sh <ver>`) and the `zchat-cores` tarball, whose cores it installs in `/usr/lib/zchat`. While the repo is private, Portage can't fetch them (`RESTRICT=fetch`): download them into `$(portageq distdir)` with `gh release download`, as `emerge` prints. Copy `packaging/gentoo/net-irc` into a local overlay, run `ebuild zchat-<ver>.ebuild manifest`, then `emerge net-irc/zchat`. `USE=-gui` builds only the core. OpenRC service included. `zchat-9999.ebuild` is a live ebuild (git master; it needs `CRATES`, e.g. from `pycargoebuild`).

## Void Linux

Copy `packaging/void/srcpkgs/zchat` (and the `zchat-core` symlink) into `void-packages/srcpkgs/`, run `xgensum -i zchat`, then `./xbps-src pkg zchat`. The client package includes the cores from the release's `zchat-cores` tarball (a distfile; while the repo is private, put it in `hostdir/sources/zchat-<ver>/`). The `zchat-core` subpackage installs a runit service (`/etc/sv/zchat-core`, user in `conf`).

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

Uses linuxdeploy + linuxdeploy-plugin-gtk (GTK 4), bundles libruby and the Ruby standard library (an AppRun hook sets `RUBYLIB`). The plugin's hook is patched so it neither forces X11 nor overrides zchat's theme (set `APPIMAGE_GTK_THEME` to force one). Static cores in `target/cores/` (`make cores`, or the release's `zchat-core-<ver>-linux-<arch>` files renamed to `zchat-core-<arch>`) are bundled in `usr/lib/zchat` for "Set up core on server…".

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
