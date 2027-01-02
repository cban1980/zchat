# Networks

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

## Server features (ISUPPORT)

zchat follows what each server announces when you connect (`RPL_ISUPPORT`, numeric 005), per network:

- **CASEMAPPING:** which nicks and channels are the same. With the usual `rfc1459`, `[nick]` and `{nick}` (and `\` / `|`, `~` / `^`) are one person and share one query; with `ascii` they are two. Until the server says, `rfc1459` is assumed.
- **CHANTYPES:** what counts as a channel (`#`, `&`, `+` …).
- **PREFIX:** member status symbols and their order, including symbols other than `~ & @ % +`. The member list groups them as operators (`o` and above), half-ops, voiced and users.
- **STATUSMSG:** a message to `@#chan` / `+#chan` is shown in `#chan`, marked `[@]` / `[+]`.
- **MODES**, **TARGMAX**, **TOPICLEN**, **KICKLEN**, **AWAYLEN:** how many modes or targets go in one line, and how long topics, kick reasons and away messages may be (zchat cuts longer ones and says so).
- **EXCEPTS**, **INVEX**, **EXTBAN**, **CHANMODES:** which lists Channel Settings shows and how `/quiet` works.

## Preset networks

A new configuration starts with three networks, IRCnet first as the default:

| Network | Servers (tried in order) | Joins |
|---|---|---|
| IRCnet | ircnet.tngnet.nl, ssl.irc.atw-inter.net (TLS, 6697), open.ircnet.net, irc.swepipe.net, irc.swipnet.se (6667) | #linux.se, #isp |
| EFnet | irc.swepipe.se (Sweden), irc.homelien.no, irc.underworld.no (Norway), efnet.deic.eu (Denmark), irc.efnet.org, all on port 6667 | #gunnit, #slayradio |
| DALnet | irc.dal.net:6697 (TLS) | |

These are servers that let in clients from Sweden. Several IRCnet servers refuse plaintext clients without ident (irc.swepipe.net, irc.atw-inter.net); with the [ident server](#ident-server) reachable on port 113 they work too, and every server logs you in faster (servers wait about 30 s for an ident answer that never comes). IRCnet also limits connections per IP address across the whole network, so a bouncer and a client at the same address count together. The EFnet servers use plain port 6667 because their TLS certificates are self-signed; switch a server to TLS with **TOFU** verification in its network settings if you want encryption. Existing configurations are not changed: add a preset with the **Presets** button next to **+** in the Network List. A network of the same name without servers gets the preset's servers; one with servers is left alone.

## Ident server

zchat has a built-in ident server (RFC 1413), on by default except on Windows (`[identd] enabled`, `port`). IRC servers ask it which user owns the connection, and show you as `user` instead of `~user`; some IRCnet servers refuse clients without ident. It answers only for zchat's own IRC connections (not those through a proxy), and only to the server at the other end; every other query gets `NO-USER`. In bouncer mode the bouncer answers instead, with the same settings in its own config.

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

## Server list and failover

Each network has an ordered list of servers, written as `[[networks.servers]]` tables (`host`, `port`, `tls`, optional `password` for `PASS`). They are tried in order; on reconnect zchat moves on to the next one. A host connected ad hoc with `/server <host>` is saved to the list of the matching network (or a new one) when `behavior.save_adhoc_servers` is on (the default).

## Per-network settings

Each `[[networks]]` entry supports:

- **General:** `name`, `autoconnect`, `servers`
- **Auth:** `sasl` (`none` / `plain` / `external`), `sasl_account`, `sasl_password`, `sasl_scram` (with `sasl = "plain"`: use SCRAM-SHA-256, which never sends the password and checks the server's signature, so a server that doesn't know your password can't pretend to; default off), `sasl_required` (disconnect, and don't reconnect, when SASL fails, isn't offered or the server skips it, instead of going on unauthenticated; default off), `allow_plaintext_sasl` (SASL with a password is refused on connections without TLS unless this is set). zchat follows the mechanisms the server lists (`sasl=…` in CAP LS, or 908): with SCRAM chosen it uses PLAIN on a server without SCRAM-SHA-256 and the other way round, and after a 908 that lacks the mechanism it tried it tries the other one once. The password is used as is (no SASLprep). Older bouncer cores ignore `sasl_scram` / `sasl_required` and use PLAIN. On plaintext connections zchat waits for the server's CAP reply before sending the server password, so an STS upgrade happens first; an STS port seen over plaintext is used for that session only and saved once a TLS connection confirms the policy
- **TLS / proxy / binding / encoding:** see the sections below
- **IRCv3:** `ircv3_caps` (capabilities requested when offered; `sasl` is added automatically, and so are `batch`, `server-time`, `message-tags`, `echo-message`, `cap-notify` and `account-tag`; a `"-name"` entry turns one off. `extended-monitor`, `no-implicit-names` and `labeled-response` aren't requested: zchat doesn't use them), `chathistory` (fetch recent channel history on join where the server supports CHATHISTORY, default on), `chathistory_lines` (default 100)
- **Notify list:** `notify` (nicks to watch, also edited with `/notify`; zchat uses MONITOR, or polls with ISON on servers without it, and prints/notifies when they come online or leave)
- **NickServ** (for networks without SASL, such as DALnet): `nickserv_password`, `nickserv_service` (`"NickServ"`, or a full address such as `"NickServ@services.dal.net"`, which zchat uses on DALnet by itself), `nickserv_nick` (the registered nick; empty = your nick), `nickserv_reclaim` (GHOST / RELEASE whoever has it; default on). zchat identifies after registering and whenever NickServ asks; with the bouncer, the bouncer does it, also while zchat is closed
- **After connect:** `user_modes` (e.g. `+iw`), `connect_commands` (raw lines, or `/`-prefixed zchat commands), `autojoin_delay_secs`, `autojoin` (`"#chan key"` for keyed channels)
- **Reliability:** `auto_reconnect`, `reconnect_delay_secs` (doubles on each failed attempt, up to 5 minutes), `reconnect_max_attempts` (0 = forever), `rejoin_on_kick`, `ping_timeout_secs`, `connect_timeout_secs`
- **Flood control:** `flood_burst`, `flood_interval_ms`
- **Overrides** (unset = use the global value):
  - identity: `nick`, `alt_nicks`, `username`, `realname`, `quit_message`, `part_message`, `away_message`
  - `logging_enabled` (overrides `[logging] enabled`)
  - `[networks.behavior]` table, with any of: `show_joins_parts`, `show_quits`, `show_nick_changes`, `server_notices_to_status`, `server_notices_buffer`, `open_query_on_privmsg`, `highlight_words`, `highlight_ignore_nicks`, `notify_on_highlight`, `notify_on_private`, `beep_on_highlight`, `ignore`, `ctcp_version_reply`, `reply_to_ctcp`, `auto_away_minutes`, `replace_emoji_shortcodes`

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

## TLS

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

## Proxy, binding and IP family

- `proxy` = `none` / `socks5` / `http` (HTTP CONNECT), with `proxy_host` (default `127.0.0.1`), `proxy_port` (default 9050), `proxy_username`, `proxy_password`. `proxy_remote_dns` (default on) lets a SOCKS5 proxy resolve the server name (needed for Tor `.onion`).
- `bind_host` binds the outgoing socket to a local address / vhost (empty = any).
- `ip_family` = `any` / `v4` / `v6`.

## Encoding

`encoding` (default `"UTF-8"`) accepts any WHATWG encoding label, e.g. `windows-1252`, `ISO-8859-15`, `KOI8-R`, `Shift_JIS`, `GBK`, `Big5`. With UTF-8, incoming lines that are not valid UTF-8 are decoded with `fallback_encoding` (default `windows-1252`). Long outgoing messages are split by their *encoded* byte size to stay within the IRC line limit; splits never fall inside a character, emoji ZWJ sequence, flag pair or combining sequence, and prefer a space near the end of the piece.
