# zchat

zchat is an IRC client for Linux and Windows in the style of XChat and HexChat, written in Rust with GTK4 and libadwaita. It can be scripted in Ruby, and it has an optional bouncer core that runs on your own server and is reached over SSH.

## Install

Each [release](https://github.com/cban1980/zchat/releases) has packages for x86_64 Linux and Windows:

| System | File | Install with |
|---|---|---|
| Arch, Manjaro, Omarchy | `zchat-<ver>-1-x86_64.pkg.tar.zst` | `sudo pacman -U zchat-*.pkg.tar.zst` |
| Debian 13 | `zchat_<ver>-1_amd64.deb`, `zchat-core_<ver>-1_amd64.deb` | `sudo apt install ./zchat_*.deb ./zchat-core_*.deb` |
| Fedora 45 | `zchat-<ver>-1.fc45.x86_64.rpm`, `zchat-core-…fc*.rpm` | `sudo dnf install ./zchat-*.fc*.rpm` |
| openSUSE Tumbleweed | `zchat-<ver>-1.suse.x86_64.rpm`, `zchat-core-…suse…rpm` | `sudo zypper install --allow-unsigned-rpm ./zchat-*.suse*.rpm` |
| Windows 10 (1809+), 11 | `zchat-<ver>-windows-x64-setup.exe` | Run it. It offers to install Ruby and the OpenSSH client if they are missing. See [zchat on Windows](docs/windows.md). |
| Bouncer servers | `zchat-core-<ver>-linux-<arch>` (x86_64, aarch64, armv7, riscv64, ppc64le, loongarch64, s390x), or all of them in `zchat-cores-<ver>-linux.tar.gz` | Static binaries. Every client package above already includes them, so you only need these to set up a server by hand. |

The packages are built against that release's GTK and Ruby (the .deb needs libruby3.3, the .rpm Fedora's Ruby 4.0). On other distributions or versions, build from source. The packages are not signed by a distribution key, which is why zypper needs `--allow-unsigned-rpm`. Check them against the release's `SHA256SUMS`:

```sh
sha256sum -c SHA256SUMS --ignore-missing
```

### Building from source

You need Rust 1.87 or newer, GTK 4.12 or newer, libadwaita 1.6 or newer, Ruby (MRI) with its headers, and clang. On Arch:

```sh
sudo pacman -S --needed base-devel pkgconf rust gtk4 libadwaita ruby clang
cargo run --release
```

`make && sudo make install` installs the client, the bouncer cores and the desktop files. Package names for Debian and Fedora, and other ways to build, are in [docs/development.md](docs/development.md).

## Getting started

Start zchat from your application menu or with `zchat`. On first start it writes a default configuration with three networks: IRCnet (the default), EFnet and DALnet.

1. Pick a network from the **Connect** menu in the header bar, or type `/connect IRCnet`. To add your own network, open the Network List with `Ctrl+Shift+S`, or connect to any server with `/server irc.example.org 6697 -tls`.
2. Join a channel with `/join #channel`.
3. Type `/help` for the list of commands.

Settings are in Preferences (`Ctrl+,`) and in `~/.config/zchat/config.toml`. Scripts go in `~/.local/share/zchat/scripts/`, and logs (when enabled) in `~/.local/share/zchat/logs/`.

To keep your nick online and your backlog while zchat is closed, set up the bouncer from the main menu (**Bouncer…**) or with `/core`.

## Documentation

- [Features](docs/features.md): an overview of what zchat supports
- [Configuration](docs/configuration.md): the config file, interface, layout, notifications, keyboard shortcuts, tray icon, menus, link handlers and channel settings
- [Networks](docs/networks.md): preset networks, server lists, SASL and NickServ, TLS, proxies, encodings and the ident server
- [Commands](docs/commands.md): the built-in `/commands`
- [File transfers](docs/dcc.md): DCC send, receive and chat
- [Theming](docs/theming.md): built-in themes, theme files and custom CSS
- [Scripting](docs/scripting.md): writing Ruby scripts, and the API reference
- [Bouncer](docs/bouncer-setup.md): setting up and running `zchat-core` on a server
- [Windows](docs/windows.md): installing and building on Windows, and what is different there
- [Development](docs/development.md): building from source, platforms and tests
- [Packaging](packaging/README.md): the Makefile, distribution packages, static cores and releases

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) describes the code layout, the workflow and the checks a change has to pass.

## License

GPL-2.0-or-later. See [LICENSE](LICENSE).
