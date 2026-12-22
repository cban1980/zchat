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

  ARMv6 (Pi 1, Pi Zero) is not covered.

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
version plus the git commit (`0.1.0 (1a2b3c4)`). Builds without `.git` can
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
tar xf zchat-0.1.0-linux-x86_64.tar.gz && cd zchat-0.1.0-linux-x86_64
./install.sh                 # ~/.local (as root: /usr/local); --prefix DIR; --uninstall
```

It needs gtk4, libadwaita ≥ 1.6, the Ruby it was built against (3.4 on the
release builds, which are made on Arch) and openssh.

## Arch Linux

`packaging/arch/PKGBUILD` (`zchat-git`):

```sh
cd packaging/arch && makepkg -si
```

Builds the client, runs `cargo test` in `check()`, and builds a core for
each arch whose Rust std is available: x86_64 (`rust-musl`), aarch64
(`rust-aarch64-musl`) and armv7 when using rustup with
`armv7-unknown-linux-musleabihf` added (Arch has no package for it). The
host's core is required. Installs into `/usr/lib/zchat/`, plus desktop file,
metainfo and icons. Rebuild after a `ruby` soname bump.

## Flatpak

`packaging/flatpak/io.github.cban1980.zchat.yml` — GNOME 48 runtime, Rust
and LLVM (libclang for the Ruby bindings) SDK extensions; Ruby 3.4 and the
OpenSSH client are built as modules.

```sh
# 1. vendored crates for the offline build (re-run when Cargo.lock changes)
curl -LO https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
python3 flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json
# 2. cores to bundle (built outside the sandbox)
make cores
# 3. build and install for this user
flatpak install --user flathub org.gnome.Sdk//48 org.freedesktop.Sdk.Extension.rust-stable//24.08 org.freedesktop.Sdk.Extension.llvm19//24.08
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
publishing): static cores for x86_64/aarch64/armv7 (ARM ones smoke-tested in
qemu), the Linux x86_64 tarball with all cores inside, `SHA256SUMS`, and a
GitHub Release with all of them. To add a platform, add a job uploading an
artifact named `dist-<name>` and list it in the `release` job's `needs`.
