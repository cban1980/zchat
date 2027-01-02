# Contributing to zchat

## Architecture

- **Main thread:** runs the GTK4/libadwaita main loop *and* the embedded Ruby (MRI) VM. MRI is not thread-safe here, so all Ruby calls happen on this thread.
- **Tokio thread:** the IRC core (connection, TLS, SASL, flood control, reconnect).
- **Event bus:** two `async_channel` queues defined in `src/event.rs`. `ClientCommand` flows into the IRC core (from the UI or from scripts); `AppEvent` flows out to the GTK loop, which updates the UI and fans events out to Ruby. The GUI also keeps copies of the sender halves in process-global cells (`src/scripting/bus.rs`) so Ruby primitives (plain `fn`s) can reach them.

## Modules

| Path | Role |
|---|---|
| `src/main.rs` | Startup, app wiring; re-exports the lib modules so the GUI uses `crate::config` etc. |
| `src/config.rs` | TOML config (`~/.config/zchat/config.toml`), defaults, load/save |
| `src/event.rs` | `ClientCommand`, `AppEvent`, `ConnectParams`, channels |
| `src/irc/` | IRC protocol: `message.rs` (parsing), `session.rs` (per-connection state machine: registration, CAP/SASL, flood control, WHO, MONITOR/ISON), `client.rs` (async I/O, reconnects), `codec.rs` (encodings, splitting), `isupport.rs` (ISUPPORT, mode parsing), `members.rs` (member lists: NAMES, renames, prefix modes — shared by client and core), `netinfo.rs` (lag, caps, away and notify state), `tls.rs` (trust modes, client certs), `proxy.rs` (SOCKS5/HTTP), `identd.rs` (RFC 1413 ident server) |
| `src/core/` | Bouncer: `proto.rs` (JSON line protocol), `server.rs` (`zchat-core serve/attach/status/install`), `state.rs` (per-network tracking, backlog), `link.rs` (client side, over SSH; filters what the core may send) |
| `src/lib.rs` | Library shared by both binaries: the modules above plus `sshauth.rs` (askpass server/helper, ssh sessions, keys, keyring), `interface.rs` (interface settings types), `automation.rs` (highlights, ignore, auto-op matching, secret masking, log lines), `format.rs` (mIRC formatting, URLs), `logging.rs`, `util.rs` (time, `~/` expansion) |
| `src/bin/zchat-core.rs` | Headless core binary (`cargo build --no-default-features --bin zchat-core`; static cores for all server arches: `packaging/build-cores.sh`) |
| `src/scripting/` | Ruby: `mod.rs` (engine, dispatch, primitives), `backend.rs` + `embedded.rs` (MRI via magnus) / `external.rs` (a separate `ruby` process), `host.rs` (primitives → UI bridge), `bus.rs` (global event senders), `theme_api.rs`, `examples.rs` (bundled scripts) |
| `src/windows/` | The Windows versions of `platform.rs` and the tray, and the Credential Manager; compiled only there |
| `src/tray.rs` | StatusNotifierItem tray icon and `$XDG_RUNTIME_DIR/zchat/status.json` |
| `src/ui/window/` | Main window: `mod.rs` (`State`, `Buffer`, `NetState`, `Widgets`), `build.rs` (widgets, startup, timers), `buffers.rs` (create/close/switch buffers, badges, member list), `print.rs` (`Part`, `print`, `sys`, links), `tags.rs` (text tags), `notify.rs` (desktop notifications, tray state), `net.rs` (`send_to`, connecting, `/trustcert`), `settings.rs` (opening Preferences, `apply_config`), `actions.rs` (`win.*` actions) |
| `src/ui/events/` | Inbound `AppEvent`s: `mod.rs` (`handle_event`: replay, NetInfo, own-message echo, script dispatch/eat, then one handler per event), `connection.rs`, `messages.rs` (incl. CTCP), `membership.rs`, `modes.rs`, `numerics.rs` (incl. WHOIS), `script.rs` (`script_view`: the events scripts see), `bouncer.rs` (core welcome/replay) |
| `src/ui/commands/` | Built-in `/commands`: `mod.rs` (`Ctx`, the `COMMANDS` table, `run_command`: aliases → table → script commands → raw), handlers in `network.rs`, `channel.rs`, `messaging.rs`, `moderation.rs`, `buffers.rs`, `scripting.rs`, `settings.rs` (`/help`); `entry.rs` (input entry keys, history, Tab completion) |
| `src/ui/prefs/` | Preferences: `mod.rs` (dialog, pages), `rows.rs` (config-bound row builders), `palette.rs`, one file per page (`general`, `interface` (+ Notifications), `appearance`, `theme`, `behavior`, `logging`, `menus`, `bouncer`), `networks/` (Network List and editor: `tls`, `servers`, `groups`, `overrides`) |
| `src/ui/` (rest) | `layout.rs` (panes, buffer list, status bar), `menus.rs` (right-click menus), `chan_settings.rs` (Channel Settings window), `activity.rs` (read marker, notification levels, smart filter, netsplits, highlight regexes, sounds), `search.rs` (find bar, `/lastlog`), `chanlist.rs` (`/list` browser), `urls.rs` (links list), `input.rs` (input keys, paste guard, aliases, zoom), `view_css.rs`, `core_setup.rs` (bouncer setup assistant, `--setup-core`), `askpass.rs` (ssh prompt dialogs), `scripts_ui.rs` (Script Manager), `script_watch.rs` (follows the scripts folder), `script_host.rs`, `emoji.rs`, `theme.rs` (CSS/colors), `themes.rs` (theme files, built-ins, live reload); `mod.rs` has `esc` (Pango markup escaping) |
| `data/prelude.rb` | The public Ruby `Zchat` API |
| `data/scripts/` | Bundled example scripts (embedded; installable from the Script Manager) |

## Workflow

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --no-default-features -- -D warnings
cargo test && cargo test --no-default-features
ruby -c data/scripts/*.rb && ruby src/scripting/prelude_test.rb
```

CI (`.github/workflows/ci.yml`) runs on every push to main and every pull request, and fails on any of:

- **rust:** `cargo fmt --check`; clippy with warnings as errors, for the client and for the headless core (`--no-default-features`); the unit tests of both; the integration tests in `tests/integration` (zchat-core and the IRC client against the fake ircd).
- **msrv:** `cargo check` with the `rust-version` from `Cargo.toml` (raise it there when newer Rust is needed).
- **scripts:** shellcheck (warnings and up) on every tracked `.sh`, ruff's error and bug rules (`E9,F,B`) on the Python tools, `ruby -wc` on the bundled Ruby, actionlint on the workflows.
- **audit:** `cargo audit` against Cargo.lock: a known vulnerability fails, unmaintained-crate notices don't. It also runs weekly, so a new advisory shows up without a push.
- **embedded-ruby / ruby-scripts:** the client built against Ruby 3.2–3.4, and the Ruby prelude and external host tests on Ruby 3.0–3.4.

`tools/ci-local.sh [rust|msrv|scripts|audit]…` runs the same checks in Docker with the same pinned images, without touching your `target/`: use it before pushing, or when GitHub Actions can't run.

`tests/sshd_live.rs` exercises the SSH plumbing against a throwaway, unprivileged sshd on localhost (key login only: no PAM). It is skipped unless `ZCHAT_TEST_SSHD=host:port:keyfile:ssh_config:scratch_home` is set. Use an `ssh_config` with its own `UserKnownHostsFile` and `IdentityAgent none`, so the test doesn't touch `~/.ssh`.

The GUI is tested offscreen: `tools/smoke/smoke.py [scenario…]` runs zchat on a broadway display with a private D-Bus against a fake IRC server, drives it from a Ruby script and takes screenshots (`--binary` tests an installed package, `--list` shows the scenarios). `tools/smoke/core-setup-e2e.sh HOST PORT USER KEY` runs `zchat --setup-core` against a real SSH server and checks that the uploaded core runs there; use it in a throwaway container with a package installed and a throwaway server container (it writes to `~/.ssh`).

Packaging (Makefile, Arch, deb, rpm, static cores, releases): see `packaging/README.md`. Releases are built by `.github/workflows/release.yml`, or without Actions by `tools/release/build.sh VERSION` (Docker, from the tag, with the same checks as CI plus installing every package in a clean container: see "Local release builds" in `packaging/README.md`). If you change a pinned image or a build step in one of the two, change the other: `tools/release/check-drift.sh` checks the images. Shell scripts under `tools/` and `packaging/` should pass `shellcheck -S warning`, and workflows `actionlint`. The version shown by `zchat --version` / `zchat-core version` comes from `Cargo.toml` plus the git commit (`build.rs`).

New settings go in `src/config.rs` with a default (`#[serde(default)]` keeps old configs working) and should be mirrored in the config summary in `docs/configuration.md`. New built-in commands are a `Cmd` row in `COMMANDS` (`src/ui/commands/mod.rs`) plus a handler in the matching `src/ui/commands/<area>.rs`; `/help` and Tab completion follow from the row. Add them to the command table in `docs/commands.md` too. A new `AppEvent` gets a dispatcher arm in `src/ui/events/mod.rs` and a handler in the matching `src/ui/events/<area>.rs`; if scripts should see it, add it to `script_view` in `src/ui/events/script.rs` and the event table in `docs/scripting.md`. New Ruby API goes in `data/prelude.rb`. A new Preferences group is a `fn …_group(cfg) -> adw::PreferencesGroup` in its page's file under `src/ui/prefs/`.
