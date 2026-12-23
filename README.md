# zchat

An XChat/HexChat-style IRC client written in Rust, with a GTK4 + libadwaita UI and **Ruby scripting** (embedded MRI via [`magnus`](https://github.com/matsadler/magnus)).

> _Screenshot placeholder — add `docs/screenshot.png` and link it here._

## Features

- **Multi-network:** several networks connected at once, sidebar grouped per network, per-network server lists with failover and per-network overrides
- **Modern IRC:** IRCv3 server-time, batch, echo-message, away-notify, account-notify, extended-join, chghost, invite-notify, cap-notify, message-tags, CHATHISTORY on join (soju, Ergo …), MONITOR notify list (ISON fallback), lag meter, away members dimmed, netsplits summarised, channels rejoined after reconnect
- **Security:** TLS trust modes (system / TOFU / pinned / insecure), client certificates (CertFP, SASL EXTERNAL), SASL PLAIN, STS, SOCKS5 / HTTP proxies
- **Encodings:** UTF-8 by default, any WHATWG encoding per network, with a fallback for invalid UTF-8
- **Emoji:** picker button, `:shortcode:` replacement and Tab completion
- **Right-click menus** for nicks, channels, queries, networks, links and selected text — configurable in TOML and extensible from Ruby
- **Ruby scripting:** events, `/commands`, menus, input/output modifiers, timers, script buffers, status-bar items, per-script settings, a Script Manager with a REPL; embedded Ruby or any external Ruby ≥ 3.0
- **WeeChat-style layout:** numbered buffer tree, activity hotlist, status bar, mouse-resizable panes that can sit on either side
- **Channel settings window:** modes, topic, members with hostnames, per-channel auto-op lists and the ban list in one place
- **Bouncer core:** a headless `zchat-core` on your server stays connected and keeps backlog, reached over SSH (Quassel-style)
- **Desktop integration:** tray icon (StatusNotifierItem) with unread/highlight counts, close-to-tray, waybar status file
- **Modern conveniences:** read marker and jump-to-unread, search in buffer (`Ctrl+F`, `/lastlog`), per-buffer notification levels (all / highlights / muted), smart join/part filter, collapsed netsplits, a `/list` channel browser, a links list, `/alias`, highlight regexes, paste protection, multi-line input, per-buffer input history and drafts, away nicks dimmed, unread count in the window title, zoom
- Channel and query buffers, member list, nick coloring, mIRC color/format rendering, highlights, ignore list, desktop notifications, optional logging
- Dark by default; `appearance.theme = "system"` follows the desktop / GTK color scheme
- License: GPL-2.0-or-later

## Build dependencies

| Distro | Packages |
|---|---|
| Arch | `rust gtk4 libadwaita ruby clang` (plus `base-devel`, `pkgconf`) |
| Debian/Ubuntu | `cargo rustc libgtk-4-dev libadwaita-1-dev ruby-dev libclang-dev pkg-config build-essential` |
| Fedora | `cargo rust gtk4-devel libadwaita-devel ruby-devel clang-devel pkgconf-pkg-config gcc` |

libadwaita **1.6 or newer** is required. Rust **1.85** or newer (Debian 13's). Ruby (MRI) **3.3, 3.4 and 4.0** are tested; zchat links the libruby it was built against, so rebuild it when your distro moves to a new Ruby minor version.

## Install

Each [release](https://github.com/cban1980/zchat/releases) has packages for the common Linux systems (x86_64):

| System | File | Install with |
|---|---|---|
| Arch, Manjaro, Omarchy | `zchat-<ver>-1-x86_64.pkg.tar.zst` | `sudo pacman -U zchat-*.pkg.tar.zst` |
| Debian 13 | `zchat_<ver>-1_amd64.deb`, `zchat-core_<ver>-1_amd64.deb` | `sudo apt install ./zchat_*.deb ./zchat-core_*.deb` |
| Fedora 45 | `zchat-<ver>-1.fc45.x86_64.rpm`, `zchat-core-…fc*.rpm` | `sudo dnf install ./zchat-*.fc*.rpm` |
| openSUSE Tumbleweed | `zchat-<ver>-1.suse.x86_64.rpm`, `zchat-core-…suse…rpm` | `sudo zypper install --allow-unsigned-rpm ./zchat-*.suse*.rpm` |
| Alpine | `zchat-<ver>-r0.apk`, `zchat-core-…apk`, `zchat-core-openrc-…apk` | `sudo apk add --allow-untrusted ./zchat-*.apk` |
| Void | `zchat-<ver>_1.x86_64.xbps`, `zchat-core-…xbps` | `xbps-rindex -a *.xbps && sudo xbps-install -R $PWD zchat` |
| Any Linux (sandboxed) | `zchat-<ver>-x86_64.flatpak` | `flatpak install --user zchat-*.flatpak` (needs the Flathub remote for the GNOME runtime) |
| Any Linux (portable) | `zchat-<ver>-x86_64.AppImage` | `chmod +x` it and run it |
| Other Linux with libadwaita ≥ 1.6 and Ruby 3.4 | `zchat-<ver>-linux-x86_64.tar.gz` | unpack, then `./install.sh` (into `~/.local`; as root `/usr/local`) |
| Bouncer servers | `zchat-core-<ver>-linux-<arch>` (x86_64, aarch64, armv7, riscv64, ppc64le, loongarch64, s390x), or all of them in `zchat-cores-<ver>-linux.tar.gz` | static binaries: copy one to the server by hand if you like; every package above already includes them for **Set up core on server…** |

The distro packages link that release's GTK and Ruby (the .deb needs libruby3.3, the .rpm Fedora's Ruby 4.0); on other versions build one from [`packaging/`](packaging/README.md). They are not signed by a distribution key (hence `--allow-untrusted` / `--allow-unsigned-rpm`); check them against the release's `SHA256SUMS` (`sha256sum -c SHA256SUMS --ignore-missing`).

## Build and run

```sh
cargo run --release
```

On Arch you can also build a package from `packaging/arch/PKGBUILD` (`makepkg -si`). `make && sudo make install` (or `make PREFIX=~/.local install`) installs the client, the bouncer cores and the desktop files anywhere; release tarballs come with an `install.sh`. A Flatpak manifest is in `packaging/flatpak/`. See [packaging/README.md](packaging/README.md) for all of these.

`zchat --version` (or `-V`) prints the version and git commit. Other options: `zchat --setup-core [--copy-networks] [--password]` and `zchat --test-core [--password]` (see [Bouncer core](#bouncer-core)); any other option is an error.

## Platforms

The **client** is the GTK app; the **core** is the headless `zchat-core` bouncer (no GTK/Ruby needed). ✓ = builds and runs (verified), ◐ = builds / recipe written but not run on that system, ✗ = not possible.

| Platform | Client | Core | Packages ([`packaging/`](packaging/README.md)) |
|---|---|---|---|
| Arch, Manjaro, Omarchy | ✓ | ✓ | PKGBUILD |
| Debian 13, Ubuntu ≥ 24.10 | ✓ (.deb built + GUI-tested on Debian 13) | ✓ | `.deb` via cargo-deb (`zchat`, `zchat-core`) |
| Fedora, RHEL-likes, openSUSE | ✓ (rpms built + GUI-tested on Fedora 45 and openSUSE Tumbleweed, Ruby 4.0) | ✓ | `.spec` (`zchat`, `zchat-core`) |
| Alpine | ✓ (.apk built + GUI-tested on Alpine 3.25, Ruby 4.0) | ✓ (static musl; OpenRC service) | APKBUILD |
| Void | ✓ (.xbps built + GUI-tested) | ✓ | xbps template (+ runit service) |
| Gentoo | ◐ | ◐ | ebuild (`gui` USE flag) |
| NixOS / Nix | ◐ | ◐ | `flake.nix` (+ NixOS module for the core) |
| Any Linux | ✓ AppImage, Flatpak (built + GUI-tested); ◐ Snap | ✓ static cores: x86_64, aarch64, armv7, riscv64, ppc64le, loongarch64; s390x (glibc ≥ 2.17) | AppImage script, Flatpak manifest, snapcraft.yaml |
| Containers (Docker/Podman) | ✗ | ✓ (image built + run) | `Containerfile`, `compose.yaml` |
| WSL 2, ChromeOS (Crostini) | ◐ use the Linux packages (WSLg / Debian 13 container) | ✓ | — |
| FreeBSD, DragonFly BSD | ◐ (gtk4 + libadwaita in ports) | ◐ (cross-checked, not run) | port `net-im/zchat` (GUI option; rc.d) — DPorts picks it up |
| OpenBSD | ◐ | ◐ (native rustc only) | port `net/zchat` (`no_gui` flavor; rc.d) |
| NetBSD | ◐ | ◐ (cross-checked) | pkgsrc `chat/zchat` (`gui` option; rc.d) |
| illumos (OmniOS, OpenIndiana, SmartOS) | ✗ (no libadwaita packages) | ◐ (cross-checked) | SMF manifest; pkgsrc recipe applies |
| Solaris 11 | ✗ | ◐ (untested target) | SMF manifest |
| macOS (Apple Silicon, Intel) | ◐ (no tray yet) | ◐ (cross-compiled; LaunchAgent) | Homebrew formulas `zchat`, `zchat-core`; `.app` script |
| Windows 10/11 x64, ARM64 | ◐ (MSYS2 build script; no tray yet) | ✓ x64 (MinGW build; serve/status/attach over the named pipe run under Wine) | Inno Setup, Scoop, winget |
| Haiku | ✗ (no GTK4) | ✗ (tokio/mio unsupported) | — |
| Phones (Android, iOS) | ✗ | ✗ | — |

Bouncer servers can run any system with a core. "Set up core" uploads a static core to Linux servers; on other servers install `zchat-core` with their package manager first, and the assistant uses it.

## Configuration

zchat reads `~/.config/zchat/config.toml`. A complete default file is written on first launch. Every field is optional, so missing settings fall back to defaults. Most settings are also editable in the Preferences window (`Ctrl+,`) and the Network List (`Ctrl+Shift+S`).

| Section | What it controls |
|---|---|
| `[identity]` | Global defaults: `nick`, `alt_nicks` (tried in order on 433), `username` (ident), `realname`, `quit_message`, `part_message`, `away_message` |
| `[appearance]` | `theme` (`dark` / `light` / `system`), `theme_name`, `theme_name_light` (see [Theming](#theming)), `layout` (see [Layout](#layout)), `chat_font`, `input_font`, `list_font` (Pango descriptions, e.g. `"JetBrains Mono 11"`), `show_timestamps`, `timestamp_format`, `colored_nicks`, `render_mirc_formatting`, `show_user_list`, `show_topic_bar`, `align_nicks`, `nick_column_width`, `show_day_separators`, `show_avatars`, `line_spacing`, `max_scrollback_lines`, `show_nick_prefix_in_messages`, `nick_max_width` |
| `[appearance.colors]` | The color keys of a theme file (see [Theme files](#theme-files)), e.g. `background`, `link`, `nicks` (palette), `mirc` (16 colors). Any CSS color; empty = follow the theme |
| `[behavior]` | `autoconnect`, `default_network` (default `IRCnet`), `show_joins_parts`, `show_quits`, `show_nick_changes`, `server_notices_to_status`, `open_query_on_privmsg`, `highlight_words`, `highlight_ignore_nicks`, `notify_on_highlight`, `notify_on_private`, `beep_on_highlight`, `ignore` (nicks or `nick!user@host` globs), `ctcp_version_reply`, `reply_to_ctcp`, `completion_suffix`, `tray_icon`, `close_to_tray`, `save_adhoc_servers`, `replace_emoji_shortcodes`, `show_emoji_button`, `input_history_size`, `auto_away_minutes`, `away_on_detach`, `keep_nick` (see [Bouncer core](#bouncer-core)), `link_handlers` (see [Opening links with apps](#opening-links-with-apps)) |
| `[logging]` | `enabled`, `directory` (empty = `~/.local/share/zchat/logs`), `timestamp_format`, `log_status_buffer` |
| `[scripting]` | `enabled`, `directory` (empty = `~/.local/share/zchat/scripts`), `autoload`, `watch` (default `true`; follow the folder: load added, reload saved, unload deleted scripts), `disabled` (script names not loaded), `backend` (`embedded` / `external`), `ruby` (external interpreter command). Script settings live in `script_settings.json` |
| `[core]` | Bouncer mode: `enabled`, `host`, `port`, `user`, `auth` (`key` / `password`), `identity_file`, `save_password` (keyring), `remote_path`, `backlog_lines`, `ssh_args`, `setup_hint` — see [docs/bouncer-setup.md](docs/bouncer-setup.md) |
| `[identd]` | Built-in ident server: `enabled` (default `true`), `port` (default `113`) — see [Ident server](#ident-server) |
| `[interface]` | Chat view, notifications, input, window and per-buffer settings — see [Interface and notifications](#interface-and-notifications) |
| `[menus]` | Right-click menu items — see [Right-click menus](#right-click-menus) |
| `[[networks]]` | One table per network — see below |

## Networks

zchat can be connected to several networks at the same time. The sidebar groups buffers per network (each network has a status buffer), and the header **Connect ▾** menu connects to any configured network. Networks marked `autoconnect = true` connect at startup (several may be set).

| Command | |
|---|---|
| `/server <name\|host> [port] [-tls] [nick]` | Connect to a configured network, or to any host |
| `/newserver <name\|host> [port] [-tls]` | Open an *additional* connection |
| `/connect [network]` | Connect a configured network (the default one if omitted) |
| `/networks` | List configured networks |
| `/editnet [network]` (`/netsettings`) | Edit a network's servers and overrides |
| `/reconnect`, `/disconnect` | Reconnect / disconnect the current network (`/disconnect` cancels auto-reconnect) |
| `/close` | Close the current buffer; on a network's status buffer, close the network |

`Ctrl+Shift+S` opens the **Network List**, where networks are added and edited.

### Preset networks

A new configuration starts with three networks, IRCnet first as the default:

| Network | Servers (tried in order) | Joins |
|---|---|---|
| IRCnet | ircnet.tngnet.nl, ssl.irc.atw-inter.net (TLS, 6697), open.ircnet.net, irc.swepipe.net, irc.swipnet.se (6667) | #linux.se, #isp |
| EFnet | irc.swepipe.se (Sweden), irc.homelien.no, irc.underworld.no (Norway), efnet.deic.eu (Denmark), irc.efnet.org — port 6667 | #gunnit, #slayradio |
| DALnet | irc.dal.net:6697 (TLS) | |

These are servers that let in clients from Sweden. Several IRCnet servers refuse plaintext clients without ident (irc.swepipe.net, irc.atw-inter.net); with the [ident server](#ident-server) reachable on port 113 they work too, and every server logs you in faster (servers wait about 30 s for an ident answer that never comes). IRCnet also limits connections per IP address across the whole network, so a bouncer and a client at the same address count together. The EFnet servers use plain port 6667 because their TLS certificates are self-signed; switch a server to TLS with **TOFU** verification in its network settings if you want encryption. Existing configurations are not changed: add a preset with the **Presets** button next to **+** in the Network List. A network of the same name without servers gets the preset's servers; one with servers is left alone.

### Ident server

zchat has a built-in ident server (RFC 1413), on by default (`[identd] enabled`, `port`). IRC servers ask it which user owns the connection, and show you as `user` instead of `~user`; some IRCnet servers refuse clients without ident. It answers only for zchat's own IRC connections (not those through a proxy), and only to the server at the other end; every other query gets `NO-USER`. In bouncer mode the bouncer answers instead, with the same settings in its own config.

Port 113 needs permission on Linux. When zchat can't open it, it says so in the status buffer and goes on without ident. Two ways to allow it:

```sh
# let normal users open ports from 113 up (lasts until reboot; put it in /etc/sysctl.d/ to keep it)
sudo sysctl net.ipv4.ip_unprivileged_port_start=113
# or: set [identd] port = 1113 and redirect 113 to it
sudo nft add table ip nat
sudo nft add chain ip nat prerouting '{ type nat hook prerouting priority -100; }'
sudo nft add rule ip nat prerouting tcp dport 113 redirect to :1113
```

Behind a home router, port 113 must also be forwarded to the computer running zchat (or the bouncer), or the server's query never arrives. Turn identd off if oidentd or another ident server already runs.

### Server list and failover

Each network has an ordered list of servers, written as `[[networks.servers]]` tables (`host`, `port`, `tls`, optional `password` for `PASS`). They are tried in order; on reconnect zchat moves on to the next one. A host connected ad hoc with `/server <host>` is saved to the list of the matching network (or a new one) when `behavior.save_adhoc_servers` is on (the default).

### Per-network settings

Each `[[networks]]` entry supports:

- **General:** `name`, `autoconnect`, `servers`
- **Auth:** `sasl` (`none` / `plain` / `external`), `sasl_account`, `sasl_password`, `allow_plaintext_sasl` (SASL PLAIN is refused on connections without TLS unless this is set). On plaintext connections zchat waits for the server's CAP reply before sending the server password, so an STS upgrade happens first; an STS port seen over plaintext is used for that session only and saved once a TLS connection confirms the policy
- **TLS / proxy / binding / encoding:** see the sections below
- **IRCv3:** `ircv3_caps` (capabilities requested when offered; `sasl` is added automatically, and so are `batch`, `server-time`, `message-tags`, `echo-message` and `cap-notify`; a `"-name"` entry turns one off), `chathistory` (fetch recent channel history on join where the server supports CHATHISTORY, default on), `chathistory_lines` (default 100)
- **Notify list:** `notify` (nicks to watch, also edited with `/notify`; zchat uses MONITOR, or polls with ISON on servers without it, and prints/notifies when they come online or leave)
- **NickServ** (for networks without SASL, such as DALnet): `nickserv_password`, `nickserv_service` (`"NickServ"`, or a full address such as `"NickServ@services.dal.net"`, which zchat uses on DALnet by itself), `nickserv_nick` (the registered nick; empty = your nick), `nickserv_reclaim` (GHOST / RELEASE whoever has it; default on). zchat identifies after registering and whenever NickServ asks; with the bouncer, the bouncer does it, also while zchat is closed
- **After connect:** `user_modes` (e.g. `+iw`), `connect_commands` (raw lines, or `/`-prefixed zchat commands), `autojoin_delay_secs`, `autojoin` (`"#chan key"` for keyed channels)
- **Reliability:** `auto_reconnect`, `reconnect_delay_secs` (doubles on each failed attempt, up to 5 minutes), `reconnect_max_attempts` (0 = forever), `rejoin_on_kick`, `ping_timeout_secs`, `connect_timeout_secs`
- **Flood control:** `flood_burst`, `flood_interval_ms`
- **Overrides** (unset = use the global value):
  - identity: `nick`, `alt_nicks`, `username`, `realname`, `quit_message`, `part_message`, `away_message`
  - `logging_enabled` (overrides `[logging] enabled`)
  - `[networks.behavior]` table, with any of: `show_joins_parts`, `show_quits`, `show_nick_changes`, `server_notices_to_status`, `open_query_on_privmsg`, `highlight_words`, `highlight_ignore_nicks`, `notify_on_highlight`, `notify_on_private`, `beep_on_highlight`, `ignore`, `ctcp_version_reply`, `reply_to_ctcp`, `auto_away_minutes`, `replace_emoji_shortcodes`

```toml
[identity]                      # global defaults
nick = "zed"
username = "zed"
realname = "Zed"

[behavior]
show_joins_parts = true

[[networks]]
name = "Libera.Chat"
autoconnect = true
sasl = "plain"
sasl_account = "zed"
sasl_password = "hunter2"
user_modes = "+i"
autojoin = ["#zchat"]
nick = "zed_libera"             # override: this network only
away_message = "brb"
logging_enabled = true          # log here even if [logging] enabled = false

[networks.behavior]             # override only what differs from [behavior]
show_joins_parts = false
highlight_words = ["zchat"]

[[networks.servers]]            # tried in order; next one on reconnect
host = "irc.libera.chat"
port = 6697
tls = true

[[networks.servers]]
host = "irc.eu.libera.chat"
port = 6697
tls = true
```

### TLS

| Key | Meaning |
|---|---|
| `tls_verify` | `system` (default; system CAs plus `tls_ca_file`, pinned fingerprints also accepted), `tofu` (trust the first certificate seen, then require it), `pinned` (only certificates whose SHA-256 fingerprint is in `tls_fingerprints`), `insecure` (accept anything) |
| `tls_fingerprints` | Pinned SHA-256 fingerprints (hex, colons optional) |
| `tls_ca_file` | Extra PEM CA bundle (e.g. a private network's CA) |
| `tls_client_cert`, `tls_client_key` | PEM client certificate (and key, if not in the same file) for CertFP / `sasl = "external"` |
| `tls_min_version` | `"1.2"` (default) or `"1.3"` |
| `tls_sni` | Send the server name during the handshake (default on) |
| `sts` | Honour IRCv3 STS: upgrade to TLS when a plaintext server advertises it (default on) |

- `/trustcert [fingerprint]` pins the last rejected certificate (or the given fingerprint) for the current network.
- `/certfp` shows your client certificate's fingerprint, e.g. for NickServ `CERT ADD`.

### Proxy, binding and IP family

- `proxy` = `none` / `socks5` / `http` (HTTP CONNECT), with `proxy_host` (default `127.0.0.1`), `proxy_port` (default 9050), `proxy_username`, `proxy_password`. `proxy_remote_dns` (default on) lets a SOCKS5 proxy resolve the server name (needed for Tor `.onion`).
- `bind_host` binds the outgoing socket to a local address / vhost (empty = any).
- `ip_family` = `any` / `v4` / `v6`.

### Encoding

`encoding` (default `"UTF-8"`) accepts any WHATWG encoding label, e.g. `windows-1252`, `ISO-8859-15`, `KOI8-R`, `Shift_JIS`, `GBK`, `Big5`. With UTF-8, incoming lines that are not valid UTF-8 are decoded with `fallback_encoding` (default `windows-1252`). Long outgoing messages are split by their *encoded* byte size to stay within the IRC line limit; splits never fall inside a character, emoji ZWJ sequence, flag pair or combining sequence, and prefer a space near the end of the piece.

## Emoji

- An emoji picker button sits next to the input line (`behavior.show_emoji_button`; `Ctrl+.` also opens it).
- With `behavior.replace_emoji_shortcodes` (default on), known `:shortcode:`s such as `:thumbsup:` are replaced with the emoji when you send. Unknown codes, URLs and things like `12:30:45` are left alone.
- `Tab` after `:sho…` (at least two characters after the colon) cycles through matching shortcodes and replaces the word with the emoji.

## Right-click menus

Nicks (member list and chat), channels, queries, a network's status buffer, links and selected text all have context menus. They are defined in `[menus]` as lists of `{ label, command }` items, one list per context: `nick`, `channel`, `query`, `network`, `url`, `text`. The defaults are written to your config file; edit them freely.

- `command` is a zchat command line; several commands may be separated by newlines.
- `/` in a `label` creates submenus (`"Operator/Kick"`); a label of `"-"` is a separator.
- Placeholders:

| | | | |
|---|---|---|---|
| `%n` nick | `%c` channel | `%b` buffer | `%N` network |
| `%u` URL | `%t` selected text | `%m` your own nick | `%%` literal `%` |

```toml
[[menus.nick]]
label = "Fun/Slap"
command = "/me slaps %n around a bit with a large trout"

[[menus.nick]]
label = "-"
command = ""
```

Note that setting `menus.nick` replaces the whole default list for that context, so copy the defaults you want to keep. Scripts can add items too — see below.

## Opening links with apps

Links to chosen sites can open in an app instead of the browser: YouTube in mpv, Spotify in the Spotify app, and so on. Set them up in **Preferences → Behavior → Links** (the ⋯ button adds ready-made ones for YouTube, youtu.be and Twitch → mpv, and Spotify → the Spotify app), or in the config:

```toml
[[behavior.link_handlers]]
pattern = "youtube.com"          # also www., m., music.youtube.com
command = "mpv {url}"

[[behavior.link_handlers]]
pattern = "open.spotify.com"
command = "spotify --uri={spotify_uri}"
```

- `pattern`: a host, which also matches its subdomains (`*.example.org` matches only subdomains), optionally with a path prefix that matches whole segments (`open.spotify.com/track`). Only `http(s)` links use handlers; the first enabled match wins (`enabled = false` turns one off).
- `command`: the program and its arguments, split like a shell splits them (quotes, backslashes) but **never run through a shell**: the link is passed as one argument, so nothing in a link can run commands. `{url}` is the link; `{spotify_uri}` turns `https://open.spotify.com/track/ID` into `spotify:track:ID`; without either, the link is added at the end.
- If the program can't be started, zchat says so in the current buffer and opens the link in the browser. Right-click a link → **Open in Browser** (or `/openurl -browser <url>`) skips the handlers.

## Layout

The window layout follows WeeChat; everything else (commands, keys, how messages look) stays zchat's own. All of it is in **Preferences → Interface** and `[appearance.layout]`.

- **Buffer list:** numbered buffers, channels and queries indented under their network (`buflist_grouping = "tree"`) or one flat list. Sort by `number` (opening order, change it with `/buffer move <n>`; the order is saved), `name` or `activity`.
- **Row format** (`buflist_format`, WeeChat style only): `${number}`, `${indent}`, `${nick_prefix}` (your mode in the channel), `${name}`, `${short_name}`, `${network}`, `${type}`, `${hotlist}`. Default: `${number}${indent}${nick_prefix}${name} ${hotlist}`.
- **Activity colours:** buffer names and counts are coloured by level — low (joins, parts…), message, private and highlight (`hotlist_*` colours).
- **Status bar** above the input (`show_status_bar`, `status_format`): `${time}`, `${network}`, `${nick}`, `${usermodes}`, `${number}`, `${buffer}`, `${modes}`, `${users}`, `${away}`, `${lag}` (" lag 1.2s", shown once server lag reaches 0.5 s), `${hotlist}` (an `[Act: 3,5]` list of buffers with activity). Default: `[${time}] [${network}/${nick}${usermodes}] ${number}:${buffer}${modes}${users}${away}${lag} ${hotlist}`.
- **Panes:** drag the dividers to resize the buffer list and the nick list; widths are saved (`buflist_width`, `nicklist_width`). Each can go left or right (`buflist_position`, `nicklist_position`) and be hidden with the header buttons. The nick list only shows in channels.
- **Style:** `style = "weechat"` (default) gives compact, text-only, numbered lists in the chat font; `"modern"` uses icons, avatars and badges.
- The channel topic is the header subtitle (`show_topic_bar`); nicks are right-aligned in a column (`align_nicks`, `nick_column_width`, `nick_max_width`); day separators (`show_day_separators`).
- WHOIS / WHOWAS replies are printed in the window you are currently looking at.

## Interface and notifications

**Preferences → Interface** holds everything about how the window looks and behaves (chat view, nicks, joins/parts, buffer list, nick list, header and status bar, input, window and tray); **Preferences → Notifications** holds highlights, desktop notifications, sound and per-buffer levels. Every setting applies right away, while the dialog is open. The settings live in `[interface]` (plus the older `[appearance]`/`[behavior]` keys):

| Key | Default | Meaning |
|---|---|---|
| `compact` | `false` | Tighter margins, rows and input bar |
| `zoom_percent` | `100` | Chat text zoom (`Ctrl+Plus` / `Ctrl+Minus` / `Ctrl+0`) |
| `emoji_size_percent` | `120` | Emoji size relative to the text |
| `nick_align_right` | `true` | Right-align nicks in the nick column |
| `show_read_marker` | `true` | A "new messages" line where you left each buffer |
| `smart_filter`, `smart_filter_minutes` | `false`, `10` | Hide joins/parts/quits of people who haven't spoken in that many minutes |
| `collapse_netsplits` | `true` | One line per netsplit / netjoin instead of one per user |
| `highlight_regex` | `[]` | Extra highlight patterns (case-insensitive regexes) |
| `sound`, `sound_file` | `false`, `""` | Play a sound on highlights and private messages (empty: the desktop's message sound) |
| `notify_when_focused` | `false` | Notify for other buffers even while zchat is focused |
| `notify_show_text` | `true` | Put the message text in notifications |
| `title_unread_count` | `true` | `(3) #chan — zchat` in the window title |
| `paste_confirm_lines` | `3` | Ask before sending a paste of this many lines (`0` = never; a paste starting with `/` always asks) |
| `history_per_buffer`, `keep_drafts` | `true`, `true` | Input history and unsent text per buffer |
| `start_hidden` | `false` | Start in the tray |
| `remember_window_size` | `true` | Restore size and maximized state (`window_width`, `window_height`, `window_maximized`) |

`[interface.buffers]` stores per-buffer settings (`"Network/#chan" = { notify = "highlights", smart_filter = false }`), set with `/buffer notify`, `/mute`, `/filter` or the buffer's right-click menu. `[interface.aliases]` stores `/alias` definitions.

In multi-line input (`Shift+Enter`, pastes) only the first line can be a command; later lines that start with `/` are sent as text.

## Channel settings and auto-op

**Channel Settings…** in a channel's right-click menu (or `/chanset [#chan] [members|autoop|bans]`) opens a window for that channel. It asks the server for the modes, the member list (WHO) and the ban list, and updates as things change:

- **Channel:** topic; switches for `+n +t +i +m +s +p`, the key and the user limit — Apply sends only what changed.
- **Members:** every member with their `user@host`. The **⋯** menu adds them to this channel's auto-op list by nick, by `*!*@host` or by exact mask (op, half-op or voice), or ops/voices/kicks/bans them now.
- **Auto-op:** this channel's list; add a nick (wildcards allowed) or mask with a mode, or remove entries.
- **Bans:** the ban list with who set each ban; add or unban.

Auto-op lists are **per channel** and stored per network (`[[networks.auto_modes]]` with `channel`, `mask`, `mode`). When a matching user joins and you hold enough channel status, zchat (or the bouncer core) gives them the mode. From the input line: `/autoop [list|add <nick|mask> [o|h|v]|del <n|mask>] [#chan]` — the channel defaults to the one you are in.

## Bouncer core

`zchat-core` is a small headless program that runs on a server, stays connected to your networks, and keeps backlog while zchat is closed — like a Quassel core. zchat talks to it over SSH, so there is nothing to expose to the internet.

**Setup:** main menu → **Bouncer…**, Preferences → **Bouncer**, or `/core` opens a step-by-step assistant. Enter the server address (`user@host:port`). zchat tries your existing SSH keys, can create a key for you and install it with your password once, or logs in with a password each time (optionally saved in the desktop keyring). It shows the server's fingerprint on first contact, then uploads a static `zchat-core` (Linux servers; elsewhere it uses the one from the server's package manager), installs a service — a systemd user service with lingering (or tells you the `sudo` command), a LaunchAgent on macOS, else an `@reboot` crontab entry (BSDs, Linux without systemd) — and copies your networks. **See [docs/bouncer-setup.md](docs/bouncer-setup.md) for the full how-to, troubleshooting and removal.** From a terminal: `zchat --setup-core [--copy-networks] [--password]` and `zchat --test-core`.

Preferences → Bouncer shows the live status (attached, core version, networks, uptime) and has buttons to update the core, start/stop/restart its service, view its log and detach. When the core's version differs from zchat's, zchat offers **Update Core**.

When the bouncer is enabled, zchat attaches on start, replays the backlog (`backlog_lines`, default 1000), restores channels, members and topics, and lists mentions and private messages you missed. Network and identity changes made in Preferences are sent to the core. `/detach` closes the client and leaves the core connected.

The core also does these on its own:

- auto-op lists (above),
- marks you away while no client is attached (`behavior.away_on_detach`),
- regains your nick when it frees up (`behavior.keep_nick`),
- answers CTCP while detached, runs connect commands and writes chat logs.

Ruby scripts run in the client only.

On the server, `zchat-core` has these subcommands: `status`, `start|stop|restart`, `log [N]` (last N lines), `install` (sets up the service: systemd user unit, LaunchAgent, `@reboot` crontab or logon task), `import-config` (reads a client `config.toml` on stdin and adopts its identity and networks), `version`, and `serve` / `attach`, which the service and zchat over SSH use. With systemd: `systemctl --user status zchat-core`. Config: `~/.config/zchat-core/config.toml`; state and backlog: `~/.local/share/zchat-core/` (macOS: `~/Library/Application Support/zchat-core/`; Windows: `%APPDATA%\zchat-core\`). Packages also ship system services (rc.d, OpenRC, runit, SMF, a `zchat-core@user` systemd template) — see [`packaging/`](packaging/README.md).

### Supported server architectures

The core is a static Linux binary, so it runs on any distribution. zchat picks the build matching the server's `uname -m`:

| Server | Core |
|---|---|
| x86_64 PCs, VPSes | `zchat-core-x86_64` |
| 64-bit ARM (`aarch64`): Raspberry Pi 3/4/5 with a 64-bit OS, ARM VPSes | `zchat-core-aarch64` |
| 32-bit ARM (`armv7l`): Raspberry Pi 2/3/4 with a 32-bit OS | `zchat-core-armv7` |
| RISC-V (`riscv64`) | `zchat-core-riscv64` |
| POWER (`ppc64le`) | `zchat-core-ppc64le` |
| LoongArch (`loongarch64`) | `zchat-core-loongarch64` |
| IBM Z (`s390x`, glibc ≥ 2.17) | `zchat-core-s390x` |

Every Linux package, the AppImage, the Flatpak and the release tarball include all seven (in `/usr/lib/zchat/` or `lib/zchat/`). From a source checkout, build them with `packaging/build-cores.sh` (needs `rustup target add …` and clang, see [packaging/README.md](packaging/README.md)). Anything else (ARMv6 Pi Zero/1): build `zchat-core` there or cross-compile it, and point `ZCHAT_CORE_BINARY` at it; riscv64, ppc64le, loongarch64 and s390x cores build with `cargo zigbuild` (see the release workflow's `cores` job). BSD, macOS and illumos servers: install `zchat-core` from their package manager (see [Platforms](#platforms)) and the setup assistant uses it.

## Tray icon and status bar

With `behavior.tray_icon` (default on) zchat shows a StatusNotifierItem tray icon (Linux and the BSDs; macOS and Windows have no tray yet, so closing the window quits). Its tooltip lists unread/highlight counts and network connection states; it switches to a "needs attention" state when there is a highlight. Left-click toggles the window; the menu offers Show/Hide, network connect entries, mark-all-read, Preferences and Quit. With `behavior.close_to_tray` (default on), closing the window hides it to the tray instead of quitting.

[Omarchy](https://omarchy.org)'s bar shows SNI tray icons, so zchat appears there without any configuration.

For bars that don't speak SNI, zchat also writes `$XDG_RUNTIME_DIR/zchat/status.json` (atomically) in waybar's custom-module JSON format, e.g.:

```json
{"text":"3","tooltip":"zchat — 3 unread, 1 highlights\n● Libera","class":"highlight","alt":"highlight"}
```

`class` / `alt` is `highlight`, `unread` or `idle`; `text` is the highlight count, else the unread count, and empty when idle. A waybar module that just reads the file:

```jsonc
"custom/zchat": {
    "exec": "cat $XDG_RUNTIME_DIR/zchat/status.json 2>/dev/null || echo '{\"text\":\"\",\"class\":\"idle\"}'",
    "return-type": "json",
    "interval": 2,
    "format": "{icon} {text}",
    "format-icons": { "highlight": "󰵅", "unread": "󰍡", "idle": "󰭹" }
}
```

## Keyboard

| Keys | Action |
|---|---|
| `Alt+1` … `Alt+9` | Switch to buffer 1–9 |
| `Ctrl+PgUp` / `Ctrl+PgDn` | Previous / next buffer |
| `Alt+←` / `Alt+→` | Previous / next buffer |
| `Alt+A` | Next buffer with activity (highlights first) |
| `Alt+M` | Scroll to the read marker |
| `Ctrl+Shift+A` | Mark all buffers as read |
| `Tab` | Complete nicks, `#channels`, `/commands` and `:emoji` (repeat to cycle) |
| `Up` / `Down` | Input history of this buffer (`behavior.input_history_size`) |
| `Ctrl+Up` / `Ctrl+Down` | Input history of all buffers |
| `Shift+Enter` | New line in the input |
| `PgUp` / `PgDn`, `Ctrl+Home` / `Ctrl+End` | Scroll the chat / to the top or bottom |
| `Ctrl+F` | Find in buffer; `Enter` / `F3` older match, `Shift+Enter` / `Shift+F3` newer, `Esc` closes |
| `Ctrl+B` `Ctrl+K` `Ctrl+I` `Ctrl+U` `Ctrl+R` `Ctrl+O` | Insert bold, color, italic, underline, reverse, reset codes |
| `Ctrl+Plus` / `Ctrl+Minus` / `Ctrl+0` | Zoom the chat text |
| `Ctrl+,` | Preferences |
| `Ctrl+Shift+S` | Network List |
| `Ctrl+.` | Emoji picker |

## Theming

A theme sets every color in the window: chat text, the nick and mIRC palettes, hotlist and status bar, and the window chrome (header bar, sidebars, input bar, popovers and dialogs, via libadwaita's color variables). Pick one in **Preferences → Appearance**: the gallery previews each theme and applies it as soon as you click it. You can also use `/theme`.

Built-in themes: **zchat Dark** (default) and **zchat Light** (libadwaita's own chrome and your desktop accent color), **Solarized Dark/Light**, **Gruvbox Dark/Light**, **Nord**, **Dracula**, **Catppuccin Mocha/Latte**, **Tokyo Night** and **Classic Terminal** (black background, VGA colors and blue bars, like WeeChat or irssi in a terminal; looks best with the WeeChat layout).

```toml
[appearance]
theme = "system"                 # "dark" | "light" | "system"
theme_name = "nord"              # used in dark mode (default "zchat-dark")
theme_name_light = "catppuccin-latte"  # used in light mode (default "zchat-light")

[appearance.colors]              # optional overrides on top of the theme
link = "#ffcc66"
```

- `theme = "dark"` uses `theme_name`, `"light"` uses `theme_name_light`, and `"system"` switches between them as the desktop / GTK color scheme changes. Clicking a theme in the gallery fills the dark or light slot to match it.
- Any `[appearance.colors]` value overrides the theme. Empty means follow the theme. **Reset colors to theme** in Preferences clears all overrides. Configs from before themes existed are migrated automatically: values that match the old defaults become "follow the theme".
- Theme fonts (`[fonts]` in a theme) are used unless you picked your own.

### Theme files

User themes are `~/.config/zchat/themes/<id>.toml`. The file name is the id you use with `/theme <id>`, and a file with a built-in's id replaces that theme. Saving a theme file applies the change immediately. **Duplicate as custom theme…** in Preferences writes the current theme, including your overrides, to a new file you can edit. **Import…** and **Export…** copy theme files in and out.

```toml
name = "Midnight"
author = "you"
description = "Nord, but darker"
variant = "dark"                 # or "light"; guessed from the background if missing
inherits = "nord"                # optional: start from another theme
css = """
.status-bar { font-weight: bold; }
"""

[fonts]                          # optional
chat = "JetBrains Mono 11"

[colors]
background = "#0b0e14"
foreground = "#d8dee9"
link = "#ffcc66"
nicks = ["#88c0d0", "#a3be8c", "#ebcb8b", "#b48ead"]
mirc = ["#ffffff", "#000000", "#00007f", "#009300", "#ff0000", "#7f0000", "#9c009c", "#fc7f00",
        "#ffff00", "#00fc00", "#009393", "#00ffff", "#0000fc", "#ff00ff", "#7f7f7f", "#d2d2d2"]
```

Color keys (all optional; any CSS color):

| Group | Keys |
|---|---|
| Chat | `background`, `foreground`, `timestamp`, `system`, `error`, `event`, `notice`, `action`, `script`, `own_message`, `highlight_background`, `highlight_foreground`, `link`, `selection` |
| Buffer list / activity | `unread`, `unread_highlight`, `hotlist_low`, `hotlist_message`, `hotlist_private`, `hotlist_highlight` |
| Status bar | `bar_background`, `bar_foreground`, `bar_dim` |
| Window chrome | `window_background`, `window_foreground`, `sidebar_background`, `sidebar_foreground`, `headerbar_background`, `headerbar_foreground`, `input_background`, `popover_background`, `accent`, `accent_foreground`, `border`, `success`, `warning` |
| Palettes | `nicks` (any length), `mirc` (exactly 16) |

Chrome keys left out fall back to libadwaita's colors for the theme's variant.

### Custom CSS

`~/.config/zchat/style.css` loads after everything else and reloads when you save it. **Edit style.css** in Preferences creates the file with a short guide. Useful selectors: `.chat-view`, `.input-bar`, `.buffer-list`, `.user-list`, `.status-bar`, `.members-pane`, `.buflist-pane`, `.badge`, `.badge.hl`, `.nick-button`, and `.style-weechat` (set on the window in the WeeChat layout). Theme colors are available as named colors: `@zchat_chat_bg`, `@zchat_chat_fg`, `@zchat_accent`, `@zchat_sidebar_bg`, `@zchat_bar_bg`, `@zchat_input_bg`, …

### `/theme`

| Command | |
|---|---|
| `/theme` | Show the current theme and mode |
| `/theme list` | List all themes (`*` marks the active one) |
| `/theme <id or name>` | Switch theme (saved to the config) |
| `/theme reload` | Re-read theme files and style.css and report errors |
| `/theme css` | List CSS blocks added by scripts |

### Ruby

```ruby
Zchat.theme            # => { id: "nord", name: "Nord", variant: :dark, author:, description:,
                       #      source: :builtin, colors: { "link" => "#88c0d0", … }, nicks: [...], mirc: [...] }
Zchat.themes           # => [{ id:, name:, variant:, source: }, …]
Zchat.set_theme("dracula")   # like /theme dracula; applies on the next main-loop turn

# Register a theme (unknown keys raise ArgumentError); returns its id
Zchat.define_theme("Midnight", inherits: "nord", background: "#0b0e14", link: "#ffcc66",
                   nicks: %w[#88c0d0 #a3be8c #ebcb8b])

# Extra CSS on top of the theme; the same id replaces the block
id = Zchat.add_css(".status-bar { font-weight: bold; }")
Zchat.remove_css(id)
```

`Zchat.theme[:colors]` includes your `[appearance.colors]` overrides. Themes defined by scripts show up in the gallery and in `/theme list` as `script`.

## Built-in commands

Type `/help` in the app for the list. Anything not recognized as a built-in or script command is sent to the server as a raw IRC command, as in HexChat. Use `//text` to send a literal line starting with `/`.

| Command | Description |
|---|---|
| `/server`, `/newserver`, `/connect`, `/networks`, `/reconnect`, `/disconnect`, `/editnet` | Network management — see [Networks](#networks) |
| `/trustcert [fingerprint]`, `/certfp` | TLS certificate pinning / client certificate fingerprint |
| `/join #chan [key]` (`/j`) | Join a channel |
| `/part [#chan] [reason]` (`/leave`) | Leave a channel |
| `/cycle [#chan]` (`/rejoin`) | Part and rejoin |
| `/msg <target> <text>` (`/privmsg`), `/say <text>` | Send a message (`/say` even if the text starts with `/`) |
| `/query <nick> [text]` | Open a private buffer |
| `/me <action>` (`/action`), `/notice <target> <text>` | Action / notice |
| `/ctcp <nick> <cmd> [args]` | CTCP request (VERSION, PING, TIME…) |
| `/nick <newnick>` | Change nickname |
| `/away [message]`, `/back` | Set or clear away status |
| `/topic [text]` | Show or set the topic |
| `/mode [target] <modes>`, `/umode <modes>` | Channel / user modes |
| `/op /deop /voice /devoice /hop /dehop <nicks…>` | Change member status |
| `/kick <nick> [reason]` (`/k`), `/ban <nick\|mask>`, `/unban <mask>`, `/kickban <nick> [reason]` (`/kb`) | Moderation |
| `/invite <nick> [#chan]` | Invite someone |
| `/whois <nick>` (`/wi`), `/whowas <nick>`, `/who <mask>` | Look someone up |
| `/names [#chan]` | List members |
| `/list [args]` | Channel browser (filter, sort by users, double-click to join) |
| `/find [text]` (`/search`), `/lastlog <text>` | Search the buffer / print matching lines |
| `/urls` (`/links`) | Links in the current buffer |
| `/allread` | Mark all buffers as read |
| `/buffer notify [all\|highlights\|mute]`, `/mute`, `/unmute` | Per-buffer notification level |
| `/filter [on\|off\|default]` | Smart join/part filter for this buffer |
| `/alias [name [commands]]`, `/unalias <name>` | Your own commands: `$1`…`$9`, `$2-`, `$*`, `$nick`, `$chan`, `$network`; `;` separates commands |
| `/notify [list\|add\|del] [nick…]` | This network's notify list (MONITOR, ISON fallback); `/notify nick` adds |
| `/ignore [mask]`, `/unignore <mask>` | Manage the ignore list |
| `/quit [reason]` | Quit IRC |
| `/raw <line>` (`/quote`) | Send a raw IRC line |
| `/close`, `/clear` | Close / clear the current buffer |
| `/buffer <n\|name>` (`/buf`), `/buffer move <n>` | Jump to a buffer / move the current one |
| `/chanset [#chan] [members\|autoop\|bans]` (`/cs`, `/channelsettings`) | Channel settings window |
| `/autoop [list\|add\|del] [#chan]` (`/aop`) | Per-channel auto-op list |
| `/core` (`/bouncer`), `/detach` | Bouncer core settings / close and leave the core connected |
| `/copy <text>`, `/openurl [-browser] <url>` (`/url`) | Copy to clipboard / open a link (with its [link handler](#opening-links-with-apps); `-browser`: in the browser) |
| `/prefs [page]` (`/preferences`, `/settings`) | Open Preferences (optionally on `interface`, `notifications`, `networks`, …) |
| `/rb <ruby code>` (`/ruby`) | Evaluate Ruby |
| `/scripts`, `/script [list\|load\|unload\|reload\|enable\|disable\|install\|edit] [name]` | Script Manager / manage scripts from the input line |
| `/load <file.rb>`, `/reload` | Load a script file / reload all scripts |
| `/help` | List commands, including script commands |

## Scripting with Ruby

Scripts are `.rb` files in `~/.local/share/zchat/scripts/` (`scripting.directory`), loaded at startup. zchat follows the folder while it runs: copy a script in and it loads, save it and it reloads, delete it and it unloads. **Main menu → Scripts…** (`/scripts`) opens the Script Manager: enable/disable, reload, edit, create from a template, install bundled examples, per-script settings, and a console with a Ruby REPL. **The full API reference is in [docs/scripting.md](docs/scripting.md).**

```ruby
Zchat.register(name: "Greeter", version: "1.0", author: "me")
cfg = Zchat.config
cfg.declare(:channel, "#mychan", "Where to greet")        # editable in the Script Manager

Zchat.on(:join) do |ev|                                     # events; return :eat to hide
  Zchat.say("welcome, #{ev[:who]}!", to: ev[:channel]) if ev[:channel] == cfg[:channel]
  nil
end
Zchat.command("hug", "/hug <nick>") { |args, ctx| Zchat.action("hugs #{args}", to: ctx[:buffer]) }
Zchat.on_input { |text, _| text.gsub("teh", "the") }       # rewrite (or drop with nil) what you type
Zchat.every(60_000) { Zchat.refresh_status }                # timers
Zchat.status_item(:clock) { Time.now.strftime("%H:%M") }    # ${script:clock} in the status bar
notes = Zchat.buffer("notes") { |line, buf| buf.print("noted: #{line}") }   # a buffer of your own
```

What scripts can do: events (`Zchat.on`), `/commands`, right-click menu items, **modifiers** for typed input, outgoing IRC lines and displayed messages, CTCP handlers, timers and non-blocking `Zchat.spawn`, script-owned buffers, status-bar items, Tab-completion hooks, state queries (`Zchat.buffers`, `channels`, `users` with modes/hosts/away, `topic`, `networks`, `me`), buffer switching and queries, notifications, clipboard, opening URLs, highlight/ignore helpers, a console log, persistent per-script settings, `register`/`on_unload` metadata and lifecycle, and themes. Unloading a script removes everything it registered; errors are caught and reported with backtraces.

**Ruby versions.** Scripts run either in the Ruby linked into zchat (`scripting.backend = "embedded"`, the default) or in any external `ruby` ≥ 3.0 you choose — rbenv, rvm, mise, asdf, with your own gems and crash isolation (`backend = "external"`, `ruby = "mise exec ruby@3.3 -- ruby"`). The API is tested on Ruby 3.0–3.4. See [Choosing a Ruby](docs/scripting.md#choosing-a-ruby-embedded-or-external).

Bundled examples (`/script install <name>`): `autogreet`, `autoreplace`, `ctcp_extras`, `dalnet`, `highlights`, `ignore_bots`, `nowplaying`, `slap`, `url_titles`.

**DALnet services:** identifying to NickServ is built in: set the password under Preferences → Networks → DALnet → **NickServ** (or `/dalnet password` once the script is installed). zchat, or the bouncer while zchat is closed, identifies after connecting and whenever NickServ asks, and takes your nick back with GHOST/RELEASE; it sends the password only to `NickServ@services.dal.net`, so a look-alike nick can't collect it. `/script install dalnet` adds the rest (settings: `/dalnet settings`): ChanServ founder identify, ops when you join, getting you unbanned or invited and rejoining, new-memo notifications, a `dalnet` buffer for the services' replies where you can type `ns …`, `cs …` or `ms …`, `/ns` `/cs` `/ms` anywhere, menus, and `${script:dalnet}` for the status bar.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

GPL-2.0-or-later. See [LICENSE](LICENSE).
