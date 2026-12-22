# Contributing to zchat

## Architecture

- **Main thread:** runs the GTK4/libadwaita main loop *and* the embedded Ruby (MRI) VM. MRI is not thread-safe here, so all Ruby calls happen on this thread.
- **Tokio thread:** the IRC core (connection, TLS, SASL, flood control, reconnect).
- **Event bus:** two `async_channel` queues defined in `src/event.rs`. `ClientCommand` flows into the IRC core (from the UI or from scripts); `AppEvent` flows out to the GTK loop, which updates the UI and fans events out to Ruby. The sender halves are also stored in process-global cells so Ruby primitives (plain `fn`s) can reach them.

## Modules

| Path | Role |
|---|---|
| `src/main.rs` | Startup, app wiring |
| `src/config.rs` | TOML config (`~/.config/zchat/config.toml`), defaults, load/save |
| `src/event.rs` | `ClientCommand`, `AppEvent`, `ConnectParams`, channels |
| `src/irc/` | IRC protocol: `message.rs` (parsing), `client.rs` (async connection, encoding `Codec`, `split_text`), `tls.rs` (trust modes, client certs), `proxy.rs` (SOCKS5/HTTP) |
| `src/scripting/` | Ruby engine (magnus); loads `data/prelude.rb`, dispatches events and commands |
| `src/ui/` | GTK UI: `window.rs` (main window, event handling, `script_view`), `layout.rs` (resizable panes, numbered buffer list, status bar), `commands.rs` (built-in `/commands`, `BUILTIN_HELP`, completion, key handling), `menus.rs` (right-click menus), `chan_settings.rs` (Channel Settings window), `prefs.rs` (Preferences, Network List; `prefs_interface.rs` has the Interface and Notifications pages), `activity.rs` (read marker, notification levels, smart filter, netsplits, highlight regexes, sounds), `search.rs` (find bar, `/lastlog`), `chanlist.rs` (`/list` browser), `urls.rs` (links list), `input.rs` (input keys, paste guard, aliases, zoom), `view_css.rs` (zoom/compact/away CSS), `core_setup.rs` (bouncer setup dialog), `emoji.rs` (shortcodes), `theme.rs` (CSS/colors) |
| `src/lib.rs` | Library shared by both binaries: `automation.rs` (highlights, ignore, auto-op matching, log lines), `format.rs`, `logging.rs`, `util.rs` |
| `src/core/` | Bouncer: `proto.rs` (JSON line protocol), `server.rs` (`zchat-core serve/attach/status/install`), `state.rs` (per-network tracking, backlog), `link.rs` (client side, over SSH) |
| `src/bin/zchat-core.rs` | Headless core binary (`cargo build --no-default-features --bin zchat-core`; static: `--target x86_64-unknown-linux-musl`) |
| `src/tray.rs` | StatusNotifierItem tray icon and `$XDG_RUNTIME_DIR/zchat/status.json` |
| `data/prelude.rb` | The public Ruby `Zchat` API |
| `scripts/` | Example user scripts |

## Workflow

```sh
cargo fmt
cargo clippy --all-targets
cargo test
ruby -c scripts/*.rb
```

New settings go in `src/config.rs` with a default (`#[serde(default)]` keeps old configs working) and should be mirrored in the README config summary. New built-in commands go in `BUILTIN_HELP` in `src/ui/commands.rs` and the README command table. New script-visible events are added in `script_view` in `src/ui/window.rs` and documented in the README event table; new Ruby API goes in `data/prelude.rb`.
