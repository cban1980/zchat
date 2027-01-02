# Configuration

zchat reads `~/.config/zchat/config.toml`. A complete default file is written on first launch. Every field is optional, so missing settings fall back to defaults. Most settings are also editable in the Preferences window (`Ctrl+,`) and the Network List (`Ctrl+Shift+S`).

| Section | What it controls |
|---|---|
| `[identity]` | Global defaults: `nick`, `alt_nicks` (tried in order on 433), `username` (ident), `realname`, `quit_message`, `part_message`, `away_message` |
| `[appearance]` | `theme` (`dark` / `light` / `system`), `theme_name`, `theme_name_light` (see [Theming](theming.md)), `layout` (see [Layout](#layout)), `chat_font`, `input_font`, `list_font` (Pango descriptions, e.g. `"JetBrains Mono 11"`), `show_timestamps`, `timestamp_format`, `colored_nicks`, `render_mirc_formatting`, `show_user_list`, `show_topic_bar`, `align_nicks`, `nick_column_width`, `show_day_separators`, `show_avatars`, `line_spacing`, `max_scrollback_lines`, `show_nick_prefix_in_messages`, `nick_max_width` |
| `[appearance.colors]` | The color keys of a theme file (see [Theme files](theming.md#theme-files)), e.g. `background`, `link`, `nicks` (palette), `mirc` (16 colors). Any CSS color; empty = follow the theme |
| `[behavior]` | `autoconnect`, `default_network` (default `IRCnet`), `show_joins_parts`, `show_quits`, `show_nick_changes`, `server_notices_to_status`, `server_notices_buffer` (see [Server notices](#server-notices)), `open_query_on_privmsg`, `highlight_words`, `highlight_ignore_nicks`, `notify_on_highlight`, `notify_on_private`, `beep_on_highlight`, `ignore` (nicks, `nick!user@host` globs, or `account:NAME` / `$a:NAME` for a services account), `ctcp_version_reply`, `reply_to_ctcp`, `completion_suffix`, `tray_icon`, `close_to_tray`, `save_adhoc_servers`, `replace_emoji_shortcodes`, `suggest_emoji`, `show_emoji_button`, `input_history_size`, `auto_away_minutes`, `away_on_detach`, `keep_nick` (see [Bouncer](bouncer-setup.md#what-the-core-does-by-itself)), `link_handlers` (see [Opening links with apps](#opening-links-with-apps)), `link_previews` (see [Link previews](#link-previews)) |
| `[logging]` | `enabled`, `directory` (empty = `~/.local/share/zchat/logs`), `timestamp_format`, `log_status_buffer` |
| `[scripting]` | `enabled`, `directory` (empty = `~/.local/share/zchat/scripts`), `autoload`, `watch` (default `true`; follow the folder: load added, reload saved, unload deleted scripts), `disabled` (script names not loaded), `backend` (`embedded` / `external`), `ruby` (external interpreter command). Script settings live in `script_settings.json` |
| `[core]` | Bouncer mode: `enabled`, `host`, `port`, `user`, `auth` (`key` / `password`), `identity_file`, `save_password` (keyring), `remote_path`, `backlog_lines`, `ssh_args`, `setup_hint`; see [Bouncer](bouncer-setup.md#manual-and-command-line-setup) |
| `[identd]` | Built-in ident server: `enabled` (default `true`, `false` on Windows), `port` (default `113`); see [Ident server](networks.md#ident-server) |
| `[dcc]` | File transfers and DCC chat: `download_dir`, `auto_accept`, `auto_accept_nicks`, `auto_resume`, `ip`, `port_min`, `port_max`, `passive`, `timeout_secs`; see [DCC](dcc.md#settings) |
| `[interface]` | Chat view, notifications, input, window and per-buffer settings; see [Interface and notifications](#interface-and-notifications) |
| `[menus]` | Right-click menu items; see [Right-click menus](#right-click-menus) |
| `[[networks]]` | One table per network: see [Networks](networks.md) |
| `[[snotice_filters]]` | Rules for server notices: see [Server notices](#server-notices) |

## Interface and notifications

**Preferences → Interface** holds everything about how the window looks and behaves (chat view, nicks, joins/parts, buffer list, nick list, header and status bar, input, window and tray); **Preferences → Notifications** holds highlights, desktop notifications, sound and per-buffer levels. Every setting applies right away, while the dialog is open. The settings live in `[interface]` (plus the older `[appearance]`/`[behavior]` keys):

| Key | Default | Meaning |
|---|---|---|
| `compact` | `false` | Tighter margins, rows and input bar |
| `zoom_percent` | `100` | Chat text zoom (`Ctrl+Plus` / `Ctrl+Minus` / `Ctrl+0`) |
| `emoji_size_percent` | `120` | Emoji size relative to the text |
| `nick_align_right` | `true` | Right-align nicks in the nick column |
| `smart_filter`, `smart_filter_minutes` | `false`, `10` | Hide joins/parts/quits of people who haven't spoken in that many minutes |
| `collapse_netsplits` | `true` | One line per netsplit / netjoin instead of one per user |
| `show_typing` | `true` | Show "bob is typing…" in the status bar (IRCv3 `+typing` notifications) |
| `send_typing` | `true` | Tell others while you type in a channel or query: `+typing=active` at most every 3 s while the input has text, `done` when you clear it without sending (only where the server enabled `message-tags`) |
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

## Layout

The window layout follows WeeChat; everything else (commands, keys, how messages look) stays zchat's own. All of it is in **Preferences → Interface** and `[appearance.layout]`.

- **Buffer list:** numbered buffers, channels and queries indented under their network (`buflist_grouping = "tree"`) or one flat list. Sort by `number` (opening order, change it with `/buffer move <n>`; the order is saved), `name` or `activity`.
- **Row format** (`buflist_format`, WeeChat style only): `${number}`, `${indent}`, `${nick_prefix}` (your mode in the channel), `${name}`, `${short_name}`, `${network}`, `${type}`, `${hotlist}`. Default: `${number}${indent}${nick_prefix}${name} ${hotlist}`.
- **Activity** is shown by shape as well as colour, so it works for colourblind eyes too. Joins and parts: only a small count. Messages: a **bold** name. Private messages: the name on a filled background. Mentions of you: filled in another colour, and a `!` after the count (`2!`), also in the status bar. The colours are the `hotlist_*` ones.
- **Status bar** above the input (`show_status_bar`, `status_format`): `${time}`, `${network}`, `${nick}`, `${usermodes}`, `${number}`, `${buffer}`, `${modes}`, `${users}`, `${away}`, `${lag}` (" lag 1.2s", shown once server lag reaches 0.5 s), `${hotlist}` (an `[Act: 3,5]` list of buffers with activity), `${typing}` ("✎ bob is typing…"; added at the end when the format doesn't place it). Default: `[${time}] [${network}/${nick}${usermodes}] ${number}:${buffer}${modes}${users}${away}${lag} ${hotlist}`.
- **Panes:** drag the dividers to resize the buffer list and the nick list; widths are saved (`buflist_width`, `nicklist_width`). Each can go left or right (`buflist_position`, `nicklist_position`) and be hidden with the header buttons. The nick list only shows in channels.
- **Style:** `style = "weechat"` (default) gives compact, text-only, numbered lists in the chat font; `"modern"` uses icons, avatars and badges.
- The channel topic is the header subtitle (`show_topic_bar`); click it to change it, if you are an operator or half-op there or the channel is not `+t`; nicks are right-aligned in a column (`align_nicks`, `nick_column_width`, `nick_max_width`); day separators (`show_day_separators`).
- WHOIS / WHOWAS replies are printed in the window you are currently looking at.

## Keyboard

| Keys | Action |
|---|---|
| `Alt+1` … `Alt+9` | Switch to buffer 1–9 |
| `Ctrl+PgUp` / `Ctrl+PgDn` | Previous / next buffer |
| `Alt+←` / `Alt+→` | Previous / next buffer |
| `Alt+A` | Next buffer with activity (highlights first) |
| `Ctrl+Shift+A` | Mark all buffers as read |
| `Tab` | Complete nicks, `#channels`, `/commands` and `:emoji` (repeat to cycle). Nicks come in this order: who you are talking with (they mentioned you or you addressed them in the last half hour), who spoke last, then the rest. On an empty line it names the person you are talking with |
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

## Tray icon and status bar

With `behavior.tray_icon` (default on) zchat shows a StatusNotifierItem tray icon. Its tooltip lists unread/highlight counts and network connection states; it switches to a "needs attention" state when there is a highlight. Left-click toggles the window; the menu offers Show/Hide, network connect entries, mark-all-read, Preferences and Quit. With `behavior.close_to_tray` (default on), closing the window hides it to the tray instead of quitting.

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

## Emoji

- An emoji picker button sits next to the input line (`behavior.show_emoji_button`; `Ctrl+.` also opens it).
- With `behavior.replace_emoji_shortcodes` (default on), known `:shortcode:`s such as `:thumbsup:` are replaced with the emoji as you type the closing colon, and when you send. Unknown codes, URLs and things like `12:30:45` are left alone.
- Typing `:smi` (at least two characters after the colon) lists the matching emoji above the input line, those that start with it first. `↑`/`↓` choose, `Tab` or a click inserts, `Esc` closes the list. `Enter` sends the message as usual, unless you have moved in the list. Turn the list off with `behavior.suggest_emoji = false`; `Tab` then cycles through the matches in the input line.
- Neither happens in commands such as `/rb`, where colons mean something else.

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

Note that setting `menus.nick` replaces the whole default list for that context, so copy the defaults you want to keep. Scripts can add items too: see [Scripting](scripting.md#commands-and-menus).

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
- `pattern = "images"`: links to picture files (`.png`, `.jpg`, `.gif`, `.webp`, `.bmp`, `.tiff`) on any site. The rules are tried in order, so put rules for single sites above it. The program must be able to open links itself, like mpv (after zchat 0.2.17).
- `command`: the program and its arguments, split like a shell splits them (quotes, backslashes) but **never run through a shell**: the link is passed as one argument, so nothing in a link can run commands. `{url}` is the link; `{spotify_uri}` turns `https://open.spotify.com/track/ID` into `spotify:track:ID`; without either, the link is added at the end.
- If the program can't be started, zchat says so in the current buffer and opens the link in the browser. Right-click a link → **Open in Browser** (or `/openurl -browser <url>`) skips the handlers.

## Link previews

zchat can show linked images (PNG, JPEG, GIF, WebP), YouTube videos (picture, title, channel) and Spotify tracks, albums, artists, playlists and podcasts (cover art, title) under the message. This is part of the client; no script is needed. Scripts can add more sites ([how](scripting.md#link-previews)); `previews.rb` from [zchat-scripts](https://github.com/cban1980/zchat-scripts) adds X, Instagram, TikTok, Vimeo and about fifty more. It is **off by default**: turn it on in **Preferences → Behavior → Link Previews**, or in the config:

```toml
[behavior]
link_previews = "click"   # "off", "click" or "auto"
```

- `click` puts a **Show preview** button under the message, and nothing is fetched until you click it. `auto` fetches previews as messages come in; older messages from the bouncer or the server's history get the button instead, and so do links beyond ten a minute.
- Click the picture to open the link (with its [link handler](#opening-links-with-apps), if any), or **Hide** to remove it. `/preview` does what the newest button in the buffer does.
- **Privacy:** fetching a preview shows your IP address to the site, and the client fetches it, not the bouncer. With `auto`, anyone who can post a link to an image on their own server can learn your address. A network's `proxy` is used for previews of links posted there, and zchat never falls back to a direct connection. In bouncer mode the same proxy address is tried from your computer.
- Only HTTPS is used (`http` links are tried as `https`), and addresses of your own computer or local network are refused. With a proxy it is the proxy that looks names up, so such a name can still make it open a connection, but without a valid certificate nothing is requested. Images over 10 MB are refused, animations show their first frame, and nothing is kept on disk.

## Server notices

IRC operators get a stream of server notices ("snotices": connects, exits, kills, K-lines, splits…) and WALLOPS. By default they show in the status buffer (or the current buffer, with `server_notices_to_status = false`), as before. Turn on **Preferences → Behavior → Server notices buffer** (`behavior.server_notices_buffer = true`, or per network in its overrides) and each network gets a `*snotices*` buffer for them, with a colored tag for the kind of notice at the start of each line:

`[connect]` `[exit]` `[nick]` `[kill]` `[xline]` (K/G/Z/D/X-lines, shuns, akills, RESVs: set, removed, expired) `[flood]` (flood and spam warnings) `[oper]` `[link]` (server links and splits) `[rehash]` `[wallops]` (WALLOPS, OPERWALL, LOCOPS, GLOBOPS) `[other]`

The kinds are recognised in the wording of Solanum/charybdis/ircd-seven, hybrid/ratbox, InspIRCd, UnrealIRCd and Bahamut (DALnet). Notices sent before you are registered ("Looking up your hostname…") stay in the status buffer. Lines in these buffers count as low activity in the hotlist, and the buffers can't be messaged.

**Filters** decide per notice; the first rule that matches wins. Edit them in **Preferences → Behavior → Server notice filters**, with `/snfilter`, or in the config:

```toml
# Don't show connects from the web gateway.
[[snotice_filters]]
category = "connect"
regex = "@gateway/web/"
action = "hide"

# Kills are highlights (hotlist, notification).
[[snotice_filters]]
category = "kill"
action = "highlight"

# K-lines and friends in a buffer of their own.
[[snotice_filters]]
category = "xline"
action = "buffer"
target = "*lines*"

# On DALnet only: flood warnings to the status buffer.
[[snotice_filters]]
network = "DALnet"
category = "flood"
action = "status"
```

- `category`: one of the kinds above (empty or `any`: all); `regex`: a regular expression, case-insensitive, matched against the notice text (without formatting codes). Give either or both; a rule with neither matches every notice. A rule with an unknown category, an unknown action or a regex that doesn't compile never matches (zchat says why once, in the zchat buffer).
- `action`: `hide`, `buffer` (to `target`, a buffer name that always gets `*` around it so it can't be taken for a nick), `highlight` (shown where it would go, as a highlight) or `status` (the network's status buffer).
- `network`: only on this network (by name); empty: everywhere.
- Notices no rule matches go to `*snotices*` if the buffer is on, else where they always went.

`/snfilter` manages the same list: `/snfilter list`, `/snfilter add <action> [category=X] [regex=…] [target=…] [network=…]` (a value runs until the next `key=`, so a regex may contain spaces), `/snfilter del <n>`, `/snfilter up <n>`, `/snfilter down <n>`.

In bouncer mode the core stores and replays the notices as it receives them; the client sorts them, so rules apply to replayed notices too, and the rules live in the client's own config.

## Channel settings and auto-op

**Channel Settings…** in a channel's right-click menu (or `/chanset [#chan] [members|autoop|bans|exceptions]`) opens a window for that channel. It asks the server for the modes, the member list (WHO) and the channel's lists, and updates as things change:

- **Channel:** topic; switches for `+n +t +i +m +s +p`, the key and the user limit. Apply sends only what changed.
- **Members:** every member with their `user@host`. The **⋯** menu adds them to this channel's auto-op list by nick, by `*!*@host` or by exact mask (op, half-op or voice), or ops/voices/kicks/bans them now.
- **Auto-op:** this channel's list; add a nick (wildcards allowed) or mask with a mode, or remove entries.
- **Bans:** the ban list with who set each ban, and the quiet list (`+q`) on servers that have one; add or remove entries.
- **Exceptions** (on servers announcing EXCEPTS / INVEX): ban exceptions (`+e`) and invite exceptions (`+I`); add or remove entries.

Auto-op lists are **per channel** and stored per network (`[[networks.auto_modes]]` with `channel`, `mask`, `mode`). When a matching user joins and you hold enough channel status, zchat (or the bouncer core) gives them the mode. From the input line: `/autoop [list|add <nick|mask> [o|h|v]|del <n|mask>] [#chan]`. The channel defaults to the one you are in.

A mask can also be `account:NAME` (or `$a:NAME`; `NAME` may contain wildcards): it matches whoever is logged in to that services account, as the server reports it with extended-join, account-notify or account-tag. A bare nick can be taken by anyone while its owner is away; an account can't, so prefer account entries for ops. The same form works in the ignore list.
