# Development

How to build zchat from source and run its checks. The code layout, the CI jobs and the conventions for new settings, commands and events are described in [CONTRIBUTING.md](../CONTRIBUTING.md).

## Build dependencies

| Distro | Packages |
|---|---|
| Arch | `rust gtk4 libadwaita ruby clang` (plus `base-devel`, `pkgconf`) |
| Debian/Ubuntu | `cargo rustc libgtk-4-dev libadwaita-1-dev ruby-dev libclang-dev pkg-config build-essential` |
| Fedora | `cargo rust gtk4-devel libadwaita-devel ruby-devel clang-devel pkgconf-pkg-config gcc` |

libadwaita **1.6 or newer** is required. Rust **1.87** or newer (Debian 13 has 1.85: use its `rustup` package). Ruby (MRI) **3.3, 3.4 and 4.0** are tested; zchat links the libruby it was built against, so rebuild it when your distro moves to a new Ruby minor version.

## Build and run

```sh
cargo run --release
```

On Arch you can also build a package from `packaging/arch/PKGBUILD` (`makepkg -si`). `make && sudo make install` (or `make PREFIX=~/.local install`) installs the client, the bouncer cores and the desktop files on any Linux. See [packaging/README.md](../packaging/README.md).

`zchat --version` (or `-V`) prints the version and git commit. Other options: `zchat --setup-core [--copy-networks] [--password]` and `zchat --test-core [--password]` (see [Manual and command-line setup](bouncer-setup.md#manual-and-command-line-setup)); any other option is an error.

## Platforms

zchat is developed on Linux. Releases are built and tested for Arch, Debian 13 and Fedora 45 / openSUSE Tumbleweed (x86_64); other distributions with GTK ≥ 4.12, libadwaita ≥ 1.6 and Ruby ≥ 3.0 can build it from source. The bouncer core is a static Linux binary for seven server architectures (see [Supported server architectures](bouncer-setup.md#supported-server-architectures)); on a server that isn't Linux, build `zchat-core` there and the setup assistant uses it.

The client, but not the bouncer, also builds for Windows: see [zchat on Windows](windows.md).

## Checks and tests

Before sending a change, run the same checks as CI:

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --no-default-features -- -D warnings
cargo test && cargo test --no-default-features
ruby -c data/scripts/*.rb && ruby src/scripting/prelude_test.rb
```

Other tools in the tree:

- `tools/ci-local.sh [rust|msrv|scripts|audit]…` runs the CI jobs in Docker with the same pinned images, without touching your `target/`.
- `tests/integration` runs zchat-core and the IRC client against a fake IRC server (`tools/fakeircd/fakeircd.py`).
- `tools/smoke.sh` builds zchat and runs `tools/smoke/smoke.py`, the offscreen GUI tests: zchat on a broadway display with a private D-Bus, driven from a Ruby script against the fake IRC server, with screenshots. `--list` shows the scenarios, `--binary` tests an installed package.
- `tools/smoke/core-setup-e2e.sh` runs `zchat --setup-core` against a real SSH server. Use it only in throwaway containers, since it writes to `~/.ssh`.
- `tools/release/build.sh VERSION` builds and verifies a full release with Docker, without GitHub Actions.

Details on each are in [CONTRIBUTING.md](../CONTRIBUTING.md). Packaging (Makefile, Arch, deb, rpm, static cores, releases) is covered in [packaging/README.md](../packaging/README.md).
