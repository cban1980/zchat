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
   (covers `/usr/local`, `~/.local`)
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
version plus the git commit (`0.2.21 (1a2b3c4)`). Builds without `.git` can
set `ZCHAT_GIT_HASH`.

## Generic Linux (Makefile)

```sh
make                              # client + all cores (CORE_ARCHES="x86_64 aarch64 armv7")
make CORE_ARCHES=x86_64           # only the native core: no cross targets needed
make check                        # cargo test
sudo make install                 # PREFIX=/usr/local
make PREFIX=~/.local install      # per user
make DESTDIR=pkgdir PREFIX=/usr install   # for distro packages
make uninstall
make dist                         # target/dist/zchat-<ver>-linux-<arch>.tar.gz (unpack, ./install.sh)
```

Installs `bin/zchat`, `lib/zchat/zchat-core-<arch>`, a `bin/zchat-core`
symlink to the host one, the desktop file, AppStream metainfo, scalable and
symbolic icons, README, LICENSE and the example scripts in
`share/zchat/scripts/`. Variables: `PREFIX`, `DESTDIR`, `BINDIR`, `LIBDIR`,
`DATADIR`, `CARGO_FLAGS` (default `--locked`), `CORE_ARCHES`, `TARGET_DIR`.

## Arch Linux

`packaging/arch/PKGBUILD` (`zchat`, replaces the older `zchat-git`):

```sh
cd packaging/arch
gh release download v0.2.21 -R cban1980/zchat -p 'zchat-cores-*'
makepkg -si
```

Builds the client and `zchat-core` from the release tag, runs `cargo test`
in `check()`, and installs the seven static cores from the release's
`zchat-cores` tarball into `/usr/lib/zchat/`, plus `zchat-core@.service`,
desktop file, metainfo and icons. Rebuild after a `ruby` soname bump.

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
cores tarball the packages bundle, the Arch, Debian, Fedora and openSUSE
packages, the Windows installer (`windows.yml`), `SHA256SUMS`, and a GitHub
Release with all of them. To add a
platform, add a job uploading an artifact named `dist-<name>` and list it in
the `release` job's `needs`. Dependabot (`.github/dependabot.yml`) proposes
weekly updates of the pinned actions and of the Cargo dependencies.

## Windows

`packaging/windows/` has the bundle script, the Inno Setup installer and the
program's icon; [docs/windows.md](../docs/windows.md) tells how to build them.
It needs Windows, so `tools/release/build.sh` can't make it: take the
`dist-windows` artifact of the Release workflow.

The installer downloads a fixed RubyInstaller version when Ruby is missing.
To update it, change `RubyVersion` and `RubySha256` in `zchat.iss` together.

## Local release builds (without GitHub Actions)

`tools/release/` builds the same artifact set from a git tag with Docker, for
when Actions is unavailable (billing, outage) or to rehearse a release:

```sh
tools/release/build.sh v0.2.21                 # everything, then verify
tools/release/build.sh 0.2.21 deb arch         # some targets (cores are built first)
tools/release/build.sh --dry-run 0.2.21        # print the commands only
tools/release/build.sh --reuse-cores 0.2.21 suse      # keep OUT/0.2.21/work/cores
```

Targets: `cores arch deb fedora suse`. Options: `--out DIR` (default
`target/release-local`), `--cache DIR` (default `~/.cache/zchat-release`: the
cores' cargo target dir), `--jobs N`, `--no-tests`, `--no-verify`.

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
   they would from the release (the Arch and rpm recipes are
   patched in the container to use the local files instead of GitHub URLs,
   like in `release.yml`).
4. `dist/`: everything a release uploads (packages, the cores tarball, `zchat-core-<ver>-linux-<arch>`) plus `SHA256SUMS`.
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
fails when the two differ (it also compares the core architectures; the
Alpine image is only the local tests' throwaway ssh server). Bump an image in both, run `check-drift.sh`, and run
`actionlint` on the workflow. Differences that remain on purpose: the local
Arch/rpm builds use a tag clone instead of the workflow's checkout.

## Debian / Ubuntu (.deb)

Build deps: `rustup libgtk-4-dev libadwaita-1-dev ruby-dev libclang-dev pkg-config build-essential dpkg-dev` (Debian ≥ 13, Ubuntu ≥ 24.10 for libadwaita 1.6).

```sh
rustup default stable      # Debian 13's own rustc (1.85) is too old; zchat needs 1.87
cargo install cargo-deb --version "~2.7" --locked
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
