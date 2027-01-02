# Scripting zchat with Ruby

zchat is scripted in Ruby. A script is a `.rb` file in your scripts folder
(`~/.local/share/zchat/scripts/`, i.e. `$XDG_DATA_HOME/zchat/scripts`, or
`scripting.directory`). It can react to IRC
events, add `/commands` and right-click menu items, rewrite what you type or
see, keep its own buffers and status-bar items, run timers and background
programs, and keep settings that you edit in the Script Manager.

- [Quick start](#quick-start)
- [Managing scripts](#managing-scripts)
- [Choosing a Ruby](#choosing-a-ruby-embedded-or-external)
- [API reference](#api-reference)
- [Bundled examples](#bundled-examples)
- [Security](#security)

## Quick start

Open **Main menu → Scripts…** (or type `/scripts`), click **New script…**,
give it a name. zchat writes a template, loads it and opens it in your
editor. Every time you save, zchat reloads it. You can also just copy a `.rb`
file into the folder: it is loaded straight away.

```ruby
# ~/.local/share/zchat/scripts/greet.rb — greet people joining #mychan.
Zchat.register(name: "Greeter", version: "1.0", author: "me",
               description: "Says hi to people who join")

cfg = Zchat.config
cfg.declare(:channel, "#mychan", "Where to greet")      # shows up in the Script Manager
cfg.declare(:message, "welcome, %s!", "%s is their nick")

Zchat.on(:join) do |ev|
  next unless ev[:channel].casecmp?(cfg[:channel])
  next if ev[:who] == Zchat.nick
  Zchat.say(format(cfg[:message], ev[:who]), to: ev[:channel])
  nil # don't hide the join line
end

Zchat.command("hug", "/hug <nick> — hug someone") do |args, ctx|
  Zchat.action("hugs #{args}", to: ctx[:buffer])
end
```

A few more of the API's pieces, each described in the
[API reference](#api-reference):

```ruby
Zchat.on_input { |text, _| text.gsub("teh", "the") }       # rewrite (or drop with nil) what you type
Zchat.every(60_000) { Zchat.refresh_status }                # timers
Zchat.status_item(:clock) { Time.now.strftime("%H:%M") }    # ${script:clock} in the status bar
notes = Zchat.buffer("notes") { |line, buf| buf.print("noted: #{line}") }   # a buffer of your own
```

## Managing scripts

### Loading and unloading by adding and removing files

While zchat runs it follows the scripts folder:

| You… | zchat… |
|---|---|
| copy or save a new `.rb` file into the folder | loads it |
| save changes to a loaded script | reloads it (a script whose load failed is tried again) |
| delete the file, or move it out of the folder | unloads it |
| rename it | unloads the old name, loads the new one |

Scripts you switched **off**, and scripts you unloaded by hand (`/script
unload`, **Unload**), stay unloaded when their file changes; load them again
with **Load** or `/script load`. Hidden files (names starting with `.`, such as
editor swap files) are ignored. Each change is noted in the status buffer, and
load errors are shown as usual.

Turn this off with **Follow the scripts folder** in the Script Manager or in
Preferences (`scripting.watch = false`). New files are loaded only with
**Load scripts at startup** on (`scripting.autoload`); with it off they are
just listed, ready to load by hand.

zchat ≤ 0.2.1 kept scripts in `~/.config/zchat/scripts/`. The first start
of a newer zchat moves that folder to `~/.local/share/zchat/scripts/` (unless
you set `scripting.directory`), and says so in the status buffer. Script
settings stay in `~/.config/zchat/script_settings.json`.

### The Script Manager

The **Script Manager** (`/scripts`) lists every script in the folder with its
state (loaded, disabled, error, not loaded), name, version, author and
description. From there you can:

- switch a script **on/off** (off = unloaded and not loaded at startup; the
  list is `scripting.disabled` in the config),
- open a script for **details**: file, commands it registered, the full load
  error, **Reload / Load**, **Unload**, **Edit** (opens your default editor
  for `.rb` files), and a **Settings** page generated from the options the
  script declared,
- create a **new script** from a template, open the **folder**, **reload all**,
- **install** one of the bundled examples,
- pick the Ruby **backend** and interpreter (see below),
- use the **Console** tab: errors with backtraces, `Zchat.log` output,
  anything scripts print to stdout (external backend), and a Ruby **REPL**
  (local variables persist; code runs in the context of the buffer you are in).

From the input line:

| Command | |
|---|---|
| `/scripts` | Open the Script Manager |
| `/script [list]` | List scripts and their state |
| `/script load <name\|path>`, `/script reload <name>` | (Re)load one script; without a name: reload all |
| `/script unload <name>` | Unload (until next start) |
| `/script enable <name>`, `/script disable <name>` | Persistently enable / disable |
| `/script install [example]` | List / install a bundled example |
| `/script edit <name>` | Open in your editor |
| `/load <file.rb>` | Load a file from anywhere |
| `/reload` | Unload everything and load the folder again |
| `/rb <code>` | Evaluate Ruby (same context as the console) |

Unloading or reloading a script removes **everything it registered** —
handlers, commands, menu items, modifiers, timers, status items, completion
and CTCP handlers, its buffers — after running its `Zchat.on_unload` blocks.
Each script is loaded into its own anonymous module, so constants and
top-level methods of different scripts don't clash and reloading doesn't
warn about redefined constants.

A failing handler never takes zchat down: the exception (even `exit`) is
caught, a one-line summary goes to the *zchat* status buffer and the full
backtrace to the console. Ruby can't interrupt an endless loop in the
embedded VM, though — use the external backend if you run code you don't
trust to terminate.

## Choosing a Ruby: embedded or external

On Windows only the external backend exists.

| | `scripting.backend = "embedded"` (default) | `scripting.backend = "external"` |
|---|---|---|
| Ruby | the libruby zchat was built against | any `ruby` ≥ 3.0 you point it at |
| Gems | that Ruby's gems | your gems, bundler, rbenv/rvm/mise/asdf |
| Speed | direct calls | JSON over a pipe (fast enough for IRC) |
| A crash / `exit!` / segfault in a C extension | takes zchat down | the process restarts (1 s → 60 s backoff) and scripts are reloaded |
| A script that hangs | hangs zchat | hooks time out after 0.5 s (text passes through unchanged); a call that stays stuck for 5 s gets the process killed and restarted |

Change it in the Script Manager (Ruby group) or in `config.toml`; it takes
effect after restarting zchat:

```toml
[scripting]
backend = "external"
ruby = "ruby"                                   # whatever is first on $PATH
# ruby = "~/.rbenv/versions/3.2.4/bin/ruby"     # rbenv
# ruby = "~/.rvm/rubies/ruby-3.3.6/bin/ruby"    # rvm
# ruby = "mise exec ruby@3.3 -- ruby"           # mise
# ruby = "asdf exec ruby"                       # asdf (uses ~/.tool-versions)
# ruby = "BUNDLE_GEMFILE=$HOME/.config/zchat/Gemfile bundle exec ruby"   # bundler
```

`ruby` is a shell command line (a leading `~/` is expanded); zchat appends the
path of its host script. `Zchat.backend` tells a script where it runs and
`Zchat.ruby_version` which Ruby; the Script Manager shows both.

**Supported versions.** The scripting API (`data/prelude.rb`), the external
host script and the bundled examples need **Ruby 3.0 or newer** and are
tested on 3.0, 3.1, 3.2, 3.3 and 3.4. The embedded backend uses
[magnus](https://github.com/matsadler/magnus) 0.7 / rb-sys 0.9, which
supports building against Ruby 3.0–3.4; CI builds and tests it against 3.2,
3.3 and 3.4. To build against a particular Ruby, put it first on `$PATH` (or
set `RUBY=/path/to/ruby`) when running `cargo build`; it needs a shared
libruby (`--enable-shared`, the default for distro packages; with
ruby-build/mise use `RUBY_CONFIGURE_OPTS=--enable-shared`).

In external mode scripts' `puts`/`warn` output shows up in the console; state
queries (`Zchat.buffers`, `Zchat.users`…) work from the main thread only, but
everything that just *does* something (`Zchat.print`, `say`, `log`…) is safe
from Ruby threads too.

## API reference

Everything lives in the `Zchat` module. Calls act on the **context**: the
network and buffer of the event being handled, or the buffer you are in for
commands, menus, timers and the console.

### Script metadata and lifecycle

| | |
|---|---|
| `Zchat.register(name:, version:, author:, description:, license:)` | Metadata shown in the Script Manager (all optional) |
| `Zchat.script_name` | File name of the running script without `.rb` (`"console"` in the REPL) |
| `Zchat.scripts` | `[Zchat::ScriptMeta]` of loaded scripts |
| `Zchat.on_unload { … }` | Run when the script is unloaded or reloaded |
| `Zchat.ruby_version`, `Zchat.backend` | e.g. `"3.3.6"`, `:embedded` / `:external` |
| `Zchat::VERSION` | API version |

### Events

```ruby
handler = Zchat.on(:privmsg) { |ev| … }
Zchat.off(:privmsg, handler)
```

`ev` is a Hash with symbol keys; values are Strings, plus `:network` (name)
and `:event`. Return `:eat` to stop zchat's default display/handling.

| Event | Fields |
|---|---|
| `:connected` | `server`, `addr` |
| `:registered` | `server`, `nick` |
| `:disconnected` | `reason` |
| `:privmsg` | `from`, `mask`, `target`, `text` (CTCP requests arrive with `\x01` delimiters) |
| `:notice` | `from`, `mask`, `target`, `text` |
| `:join` | `who`, `channel` |
| `:part` | `who`, `channel`, `reason` |
| `:quit` | `who`, `reason` (a netsplit gives one `:quit` per nick, with the two servers as `reason`) |
| `:kick` | `channel`, `who`, `by`, `reason` |
| `:mode` | `target`, `by`, `modes` |
| `:nick` | `old`, `new` |
| `:topic` | `channel`, `topic`, `by` (who changed it; empty for the topic shown on join) |
| `:invite` | `from`, `channel` |
| `:away` | `who`, `message` (empty = back) |
| `:numeric` | `code` (3 digits, e.g. `"433"`), `text` |
| `:notify` | `nick`, `online` (`"true"` / `"false"`) — a nick on the notify list came online / went offline |
| `:backlog` | Bouncer mode: one line of the backlog the core replays when zchat attaches. `type` (the event it would have been: `"privmsg"`, `"join"`, …), that event's fields, and `ts` (its unix time). Your own lines are included. Returning `:eat` does nothing |
| `:backlog_done` | Bouncer mode: the replay is over; `lines` = how many `:backlog` events were sent |
| `:file` | A file was dropped on the chat, or a picture pasted into the input line; one event for each file. `path`, `buffer` and `network` (where it happened), `number` and `count` (1 of 3), `pasted` (`"1"` for a pasted picture: a PNG that zchat deletes after 10 minutes). zchat takes them only while a script handles this, and does nothing else with them (after zchat 0.2.17) |

Replayed backlog never reaches the other handlers, so a greeter doesn't greet
yesterday's joins. To read what was said while zchat was closed, handle
`:backlog`; zchat only sends it while some script does.

Typed input is not an event: `Zchat.on(:input)` never fires. Use `Zchat.on_input` (a modifier, below).

### Commands and menus

```ruby
Zchat.command("hello", "/hello [name] — say hi") { |args, ctx| … }   # ctx: {buffer:, nick:, network:, net:}
Zchat.remove_command("hello")
Zchat.commands                                  # { "hello" => "/hello [name] — say hi", … }

id = Zchat.menu(:nick, "Fun/Slap") { |m| Zchat.action("slaps #{m[:nick]}", to: m[:channel]) }
Zchat.menu_remove(id)
```

Script commands show in `/help`. Menu contexts: `:nick`, `:channel`,
`:query`, `:network`, `:url`, `:text`; `/` in the label makes submenus; the
block gets whichever of `:nick`, `:channel`, `:buffer`, `:network`, `:url`,
`:text` apply.

### Modifiers: rewrite or drop text

```ruby
Zchat.on_input   { |text, info| text.gsub("teh", "the") }       # each typed line, before /commands run
Zchat.on_send    { |line, info| line }                          # each IRC line zchat sends ("PRIVMSG #c :hi")
Zchat.on_display { |text, info| info[:from] == "spam" ? nil : text }  # incoming messages/notices/actions
Zchat.modifier(:input) { … }                    # same as on_input
Zchat.remove_modifier(:input, block)
```

Return the new **String**, or **`nil`/`false` to drop** the text. Any other
value (`true`, a Symbol…) leaves it unchanged; so does a modifier that raises
or (external backend) takes longer than 0.5 s. Modifiers of several scripts
are chained. `info` has `:buffer`, `:net`, `:kind`, plus for `:display`
`:type` (`"privmsg"`, `"notice"`, `"action"`), `:from`, `:mask`, `:target`,
`:network`. `:send` doesn't see lines scripts send with `Zchat.raw`.

### CTCP

```ruby
Zchat.ctcp("FINGER") { |args, ev| "no fingers here" }   # String → reply; nil → no reply
```

A request with a script handler isn't answered or shown by zchat itself.

### Output and actions

| | |
|---|---|
| `Zchat.print(text, buffer: nil, network: nil)` | Print locally (never sent). mIRC colour codes work |
| `Zchat.say(text, to: nil)` (`msg`) | Send a message (default: current buffer); multi-line text is split |
| `Zchat.action(text, to: nil)` | `/me` |
| `Zchat.notice(target, text)` | NOTICE |
| `Zchat.join(channel, key = nil)`, `Zchat.part(channel, reason = nil)` | |
| `Zchat.raw(line, network: nil)` | Raw IRC line, to the context network or the one named. zchat doesn't show or log it (nor the server's echo of a PRIVMSG/NOTICE), so it suits passwords |
| `Zchat.exec(line, buffer: nil, network: nil)` | Run a zchat command as if typed: `Zchat.exec("/whois bob")` |
| `Zchat.notify(title, body)` | Desktop notification |
| `Zchat.open_settings(script = nil)` | Open a script's page (its settings) in the Script Manager; default: the running script |
| `Zchat.popup(text, title: "", id: nil, buffer: nil, network: nil)` | A card floating over a buffer's chat view (default: the context buffer); it shows while that buffer is on screen, and **q** or **Esc** closes it. Calling again with the same `id` updates it in place. mIRC colours work and links are clickable. One popup per buffer. Returns the id |
| `Zchat.popup_close(id)` | Close a popup |
| `Zchat.copy(text)` | Copy to the clipboard |
| `Zchat.open_url(url)` | Open in the browser |
| `Zchat.log(text, level: :info)` | Script console (`:info`, `:warn`, `:error`) |
| `Zchat.ignore(mask)`, `Zchat.unignore(mask)` | Edit the ignore list |

### State

| | |
|---|---|
| `Zchat.nick`, `Zchat.network`, `Zchat.current_buffer`, `Zchat.context` | The context |
| `Zchat.me(network: nil)` | `{nick:, network:, net:, away:, usermodes:, connected:}` |
| `Zchat.networks` | `[{id:, name:, nick:, connected:, away:, usermodes:}]` |
| `Zchat.buffers` | `[{net:, network:, name:, kind:, topic:, modes:, unread:, highlights:, current:, joined:, users:}]`; `kind` is `:status`, `:channel`, `:query` or `:script` |
| `Zchat.channels(network = nil)` | Joined channel names |
| `Zchat.users(channel = nil, network: nil)` | `[Zchat::User]`: `nick`, `prefix` (`"@"`…), `host` (`"user@host"` or nil), `away` (message or nil); `op?`, `halfop?`, `voice?`, `away?` |
| `Zchat.user(nick, channel = nil)` | One member or nil |
| `Zchat.topic(channel = nil, network: nil)` | |
| `Zchat.highlight?(text, from: "")` | Would this highlight you (nick + highlight words)? |
| `Zchat.ignored?(nick, mask = nil)` | Is it on the ignore list? |

`network:` takes a name or id; the default is the context network.

### Buffers

```ruby
Zchat.switch_to("#rust", network: "libera")
Zchat.open_query("alice")
Zchat.close_buffer("#old")

notes = Zchat.buffer("notes") { |line, buf| buf.print("noted: #{line}") }   # a script-owned buffer
notes.print("hello")       # also: puts, <<, clear, switch_to, show, close, on_input { … }
Zchat.find_buffer("notes")
```

A script buffer sits in the buffer list under *zchat*; what you type there
goes to its block (`/commands` still work). Printing re-opens it if you
closed it. It is closed when the script unloads.

### Timers and background work

```ruby
t = Zchat.timer(5000) { … }                  # once, after 5 s
Zchat.after(2.5) { … }                       # seconds
tick = Zchat.every(1000) { |t| t.cancel if done? }
tick.cancel; tick.active?; Zchat.cancel_timer(tick)
Zchat.timers                                 # this script's timers

Zchat.spawn("curl", "-s", url, timeout: 10) { |output, status| … }   # never blocks the UI
```

Timers run on zchat's main loop, in the context of the buffer you are in.
`Zchat.spawn` runs a program (stdout + stderr captured) and calls the block
when it exits; raises `Zchat::Error` if it can't start. Don't block (no
`sleep`, no slow network calls) in handlers — use `spawn` or timers.

### Status bar

```ruby
Zchat.status_item(:np) { "♪ #{track}" }
Zchat.refresh_status            # after the text changed
Zchat.remove_status_item(:np)
```

Put `${script:np}` in the status bar format (Preferences → Layout, or
`appearance.layout.status_format`). The block runs on every status redraw;
keep it cheap.

### Link previews

```ruby
Zchat.preview_site("Vimeo", links: ["vimeo.com/#"],
                   ask: "https://vimeo.com/api/oembed.json?url={link}",
                   pictures: ["vimeocdn.com"], video: true)
Zchat.remove_preview_site("Vimeo")
```

Describes a site, so that zchat can preview links to it. zchat fetches, with
the user's [Link previews](configuration.md#link-previews) setting, the
network's proxy and the usual limits; the script never sees the link.

- `links`: which links. `*` is any part of the path and `#` a number; more may
  follow, except after `/$`. `*.example.org/…` is any name under example.org,
  `…/watch?v=*` a parameter. Other parameters are dropped before asking.
- `ask`: the address to ask, with `{link}` or `{1}`, `{2}`… (what the wildcards
  stood for). The answer is oEmbed or other JSON. Without `ask` the page itself
  is read, for its `og:` tags. `ask: false` asks nothing; give a `picture`.
- `title`, `author`, `picture`: where these are in the JSON (`"author.name"`,
  `"pics.0.url"`, or an Array of places to try). For a page, `title` and
  `author` can be `"title"` or `"description"`. `picture` can also be an
  address with `{1}` in it.
- `after`: the JSON starts after this text (for data inside a page).
- `pictures`: domains the pictures may come from, besides the site itself.
- `video`: draw a play button on the picture.

A mistake in a description is reported in the script log. `previews.rb` in
[zchat-scripts](https://github.com/cban1980/zchat-scripts) describes the big sites.

### Completion

```ruby
Zchat.on_complete { |word, candidates, info| candidates + ["zchat"] if word.start_with?("zc") }
```

Return a new Array of candidates for Tab completion, or nil to keep them.

### Settings

```ruby
cfg = Zchat.config                          # this script's settings
cfg.declare(:interval, 300, "Seconds between checks")      # type from the default
cfg.declare(:mode, "short", "Format", choices: %w[short long])
cfg.declare(:ratio, 0.5, "Ratio", type: :float)
cfg.declare(:pw, "", "Password", type: :password)        # a masked text row
cfg.declare(:dir, "~/Pictures", "Folder", type: :folder) # text with a button to choose it (also :file)
cfg[:interval]                # stored value, else the declared default
cfg[:interval] = 600          # saved immediately
cfg.get(:x, "fallback"); cfg.reset(:interval); cfg.key?(:x); cfg.to_h
cfg.on_change { |key, value| … }            # also fires for edits in the Script Manager
Zchat.option(:x, 1, "…")      # shorthand for Zchat.config.declare
```

Types: `:bool`, `:int`, `:float`, `:string`, `:password`, `:choice`,
`:folder`, `:file` (the last two after zchat 0.2.17; an older one raises
`Zchat::Error` for a type it doesn't know).
Declared options get a switch / number / text / masked text / drop-down / path row on
the script's page in the Script Manager (`Zchat.open_settings` opens it). Values may be any JSON type and are kept per script in
`~/.config/zchat/script_settings.json` (mode 0600), so they survive reloads,
restarts and backend changes.

### Theming

`Zchat.theme`, `Zchat.themes`, `Zchat.set_theme`, `Zchat.define_theme`,
`Zchat.add_css`, `Zchat.remove_css`: see [Theming → Ruby](theming.md#ruby).
They work in both backends.

## Bundled examples

Installable from the Script Manager or with `/script install <name>`
(nothing is installed or enabled by default):

| Script | Shows off |
|---|---|
| `autogreet` | events, delayed timers, declared options |
| `autoreplace` | `:input` modifier, a `/replace` command that edits its own setting |
| `ctcp_extras` | `Zchat.ctcp` (FINGER, USERINFO, SOURCE, UPTIME), `Zchat.log` |
| `dalnet` | DALnet's ChanServ and MemoServ (NickServ identify is built in): founder identify, ops on join, unban/invite and rejoin, memo notifications, a `dalnet` buffer with its own input, `/ns` `/cs` `/ms` `/dalnet`, menus, a status item, a settings page with masked passwords |
| `highlights` | a script buffer with its own input, `highlight?`, notifications, a log file |
| `ignore_bots` | `:eat`, collecting hidden messages into a buffer |
| `nowplaying` | `/np` via `playerctl`, `Zchat.spawn`, a `${script:np}` status item |
| `slap` | commands and nick-menu items |
| `url_titles` | fetching page titles with `curl` in the background, rate limiting |

### DALnet services

Identifying to NickServ is built in, not part of the script: set the password
under Preferences → Networks → DALnet → **NickServ** (or `/dalnet password`
once the script is installed). zchat, or the bouncer while zchat is closed,
identifies after connecting and whenever NickServ asks, and takes your nick
back with GHOST/RELEASE. It sends the password only to
`NickServ@services.dal.net`, so a look-alike nick can't collect it.

`/script install dalnet` adds the rest (settings: `/dalnet settings`):
ChanServ founder identify, ops when you join, getting you unbanned or invited
and rejoining, new-memo notifications, a `dalnet` buffer for the services'
replies where you can type `ns …`, `cs …` or `ms …`, `/ns` `/cs` `/ms`
anywhere, menus, and `${script:dalnet}` for the status bar.

## Security

Scripts are code running as you. zchat refuses to load a script whose file or
directory is owned by another user (root excepted) or is writable by group or
others (`chmod go-w`), and says so in the status buffer and console. The
external backend's host script is written with mode 0600 into a private
(0700) `$XDG_RUNTIME_DIR/zchat/`. IRC text only ever reaches scripts as data
(Hash values), never as code.
