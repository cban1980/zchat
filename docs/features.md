# Features

An overview of what zchat does, with links to the pages that describe each part.

## IRC

- Several networks connected at once. The sidebar groups buffers per network, and each network has its own server list with failover and its own overrides of the global settings. See [Networks](networks.md).
- IRCv3: server-time, batch, echo-message, away-notify, account-notify, account-tag, extended-join, chghost, invite-notify, cap-notify, setname and message-tags. CHATHISTORY is fetched on join where the server supports it (soju, Ergo and others).
- Accounts: who is logged in as whom (extended-join, account-notify, account-tag, WHOX) shows in the member list tooltip, together with bots (the `bot` tag / ISUPPORT `BOT`) and realnames; ignore and auto-op entries can name an account (`account:NAME`).
- Typing notifications ("bob is typing…" in the status bar; your own are sent too, see `interface.send_typing`), reactions (`+draft/react`, shown as "bob reacted 👍"), and SETNAME (a quiet line in the status buffer). `UTF8ONLY` servers always get UTF-8.
- A notify list using MONITOR, with an ISON fallback.
- Lag meter, away members dimmed, netsplits summarised (IRCv3 netsplit batches, and classic "hub.net leaf.net" quits grouped per server pair; the netjoin after it is one line too), channels rejoined and your away message restored after a reconnect.
- Server replies in plain words, in the buffer they concern: a failed join (full, invite only, banned, wrong key, registered nicks only, TLS only) or a message the channel refused shows in that channel or where you are, `/whois` answers where you asked, `/names` and another channel's `/topic` print there too. Commands for server queries and IRC operators (`/links`, `/time`, `/stats`, `/knock`, `/oper`, …), see [Commands](commands.md).
- For IRC operators: K/G/Z/D-lines and shuns in the syntax of the network's ircd (a nick bans its host), the SA* and CHG* commands, `/rehash`, `/squit`, `/die -yes`…, see [IRC operator commands](commands.md#irc-operator-commands). Server notices can go to a `*snotices*` buffer per network, tagged by kind (`[connect]`, `[kill]`, `[xline]`…), with filter rules that hide them, move them to other buffers or make them highlights, see [Server notices](configuration.md#server-notices).
- TLS with four trust modes (system, TOFU, pinned, insecure), client certificates (CertFP, SASL EXTERNAL), SASL PLAIN and SCRAM-SHA-256 (with a "require SASL" switch), STS, and SOCKS5 or HTTP proxies.
- UTF-8 by default, any WHATWG encoding per network, with a fallback for invalid UTF-8.
- CTCP VERSION, PING, TIME, SOURCE and CLIENTINFO are answered (rate-limited, never to channels).
- DCC file transfers both ways, with resume and passive (reverse) DCC for clients behind NAT, and DCC chat in `=nick` buffers. A File Transfers window shows progress. Also works in bouncer mode. See [File transfers and DCC chat](dcc.md).
- Channel and query buffers, member list, nick colouring, mIRC colour and formatting codes, highlights, an ignore list, desktop notifications and optional logging.

## Interface

- A WeeChat-style layout: numbered buffer tree, activity hotlist, status bar, and mouse-resizable panes that can sit on either side. See [Layout](configuration.md#layout).
- Search in a buffer (`Ctrl+F`, `/lastlog`), per-buffer notification levels (all, highlights, muted), a smart join/part filter, collapsed netsplits, a `/list` channel browser, a links list, `/alias`, highlight regexes, paste protection, multi-line input, per-buffer input history and drafts, unread count in the window title, and zoom. See [Interface and notifications](configuration.md#interface-and-notifications).
- Optional previews of linked images, YouTube videos and Spotify music under the message, and more sites with a script. Off by default. See [Link previews](configuration.md#link-previews).
- Click the topic in the header to change it, in channels where you may.
- Right-click menus for nicks, channels, queries, networks, links and selected text, configurable in TOML and extensible from Ruby. See [Right-click menus](configuration.md#right-click-menus).
- A channel settings window with modes, topic, members with hostnames, per-channel auto-op lists and the ban, quiet and exception lists in one place. See [Channel settings and auto-op](configuration.md#channel-settings-and-auto-op).
- Emoji: a picker button, a list of matches while you type `:smi`, and `:shortcode:` replacement as you type. See [Emoji](configuration.md#emoji).
- Desktop integration: a tray icon (StatusNotifierItem) with unread and highlight counts, close-to-tray, and a status file for waybar. See [Tray icon and status bar](configuration.md#tray-icon-and-status-bar).
- Dark by default. `appearance.theme = "system"` follows the desktop or GTK colour scheme. See [Theming](theming.md).

## Scripting

Ruby scripts can add event handlers, `/commands`, menu items, input and output modifiers, timers, script buffers, status-bar items and per-script settings. The Script Manager has a REPL. Scripts run in the embedded Ruby or in any external Ruby 3.0 or newer. See [Scripting](scripting.md).

## Bouncer

A headless `zchat-core` on your server stays connected and keeps backlog while zchat is closed, like a Quassel core. zchat reaches it over SSH. See [Bouncer](bouncer-setup.md).
