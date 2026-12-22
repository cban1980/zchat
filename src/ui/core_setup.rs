//! "Bouncer Core" dialog: settings for attaching to a `zchat-core` over SSH,
//! plus one-click setup of the core on the server (upload the binary, copy
//! networks, install the systemd user service, enable lingering, verify).

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use super::window::{apply_config, Engine, Shared};
use crate::config::{Config, CoreLink};

enum Log {
    Line(String),
    Err(String),
    Step(String),
    Done(bool),
}

/// Where to find a zchat-core binary to upload for a server whose `uname -m`
/// is `uname_m`: an explicit override, the packaged per-arch static builds
/// (`<prefix>/lib/zchat/zchat-core-<arch>`, arch = x86_64, aarch64 or armv7),
/// or a dev build. Errors name the arch when nothing fits.
pub(super) fn find_core_binary(uname_m: &str) -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("ZCHAT_CORE_BINARY")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Ok(p);
    }
    let (arch, triple) = match uname_m.trim() {
        "x86_64" | "amd64" => ("x86_64", "x86_64-unknown-linux-musl"),
        "aarch64" | "arm64" => ("aarch64", "aarch64-unknown-linux-musl"),
        // armv8l: 32-bit userland on a 64-bit ARM kernel.
        "armv7l" | "armv7" | "armv8l" => ("armv7", "armv7-unknown-linux-musleabihf"),
        other => return Err(format!("zchat has no core build for “{other}” servers (supported: x86_64, aarch64, armv7). Build zchat-core for it and set ZCHAT_CORE_BINARY.")),
    };
    let native =
        arch == std::env::consts::ARCH || (arch == "armv7" && std::env::consts::ARCH == "arm");
    let name = format!("zchat-core-{arch}");
    let mut cands = vec![PathBuf::from("/usr/lib/zchat").join(&name)];
    let exe = std::env::current_exe().ok();
    let dir = exe.as_deref().and_then(|e| e.parent());
    if let Some(dir) = dir {
        // <prefix>/bin/zchat → <prefix>/lib/zchat (/usr/local, ~/.local, Flatpak /app)
        // and target/<profile>/zchat → target/<triple>/<profile>/zchat-core (dev).
        cands.push(dir.join(&name));
        if let Some(up) = dir.parent() {
            cands.push(up.join("lib/zchat").join(&name));
            cands.push(up.join(triple).join("release/zchat-core"));
            cands.push(up.join(triple).join("debug/zchat-core"));
        }
    }
    if native {
        cands.push(PathBuf::from("/usr/lib/zchat/zchat-core"));
        if let Some(dir) = dir {
            cands.push(dir.join("zchat-core-static"));
            cands.push(dir.join("zchat-core"));
        }
    }
    cands.into_iter().find(|p| p.is_file()).ok_or_else(|| {
        format!("No zchat-core binary for {arch} found to upload. Build one with: cargo build --release --target {triple} --no-default-features --bin zchat-core (or set ZCHAT_CORE_BINARY).")
    })
}

/// Run a shell command on the core host; returns (success, stdout+stderr lines).
fn ssh(link: &CoreLink, cmd: &str, stdin: Option<&[u8]>) -> (bool, Vec<String>, Vec<String>) {
    let child = Command::new("ssh")
        .args(link.ssh_command(cmd))
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return (false, vec![], vec![format!("could not run ssh: {e}")]),
    };
    if let (Some(data), Some(mut si)) = (stdin, child.stdin.take()) {
        use std::io::Write;
        let data = data.to_vec();
        // Write on a thread so a full stdout pipe can't deadlock us.
        std::thread::spawn(move || {
            let _ = si.write_all(&data);
        });
    }
    match child.wait_with_output() {
        Ok(o) => {
            let split = |b: &[u8]| {
                String::from_utf8_lossy(b)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(String::from)
                    .collect::<Vec<_>>()
            };
            (o.status.success(), split(&o.stdout), split(&o.stderr))
        }
        Err(e) => (false, vec![], vec![e.to_string()]),
    }
}

/// Headless `zchat --setup-core [--test] [--copy-networks]`: the same steps
/// as the dialog's buttons, printed to the terminal. Returns success.
pub fn cli(config: &Config, test_only: bool, copy: bool) -> bool {
    let import = (copy && !test_only).then(|| {
        let c = Config {
            identity: config.identity.clone(),
            networks: config.networks.clone(),
            behavior: config.behavior.clone(),
            ..Config::default()
        };
        toml::to_string(&c).unwrap_or_default()
    });
    let (tx, rx) = async_channel::unbounded();
    let link = config.core.clone();
    std::thread::spawn(move || run_steps(link, !test_only, import, tx));
    while let Ok(m) = rx.recv_blocking() {
        match m {
            Log::Line(l) => println!("  {l}"),
            Log::Err(l) => println!("  ! {l}"),
            Log::Step(l) => println!("▸ {l}"),
            Log::Done(ok) => {
                println!("{}", if ok { "✓ done" } else { "✗ failed" });
                return ok;
            }
        }
    }
    false
}

fn run_steps(link: CoreLink, setup: bool, import: Option<String>, tx: async_channel::Sender<Log>) {
    let send = |l: Log| {
        let _ = tx.send_blocking(l);
    };
    let ok = (|| -> bool {
        let p = link.remote_bin();
        send(Log::Step(format!("Connecting to {} with ssh…", link.host)));
        let (ok, out, err) = ssh(&link, "uname -m", None);
        err.iter().for_each(|l| send(Log::Err(l.clone())));
        if !ok {
            send(Log::Err("SSH failed. zchat needs key-based login (no password prompts): check host, port, user and key file.".into()));
            return false;
        }
        let arch = out.first().cloned().unwrap_or_default();
        send(Log::Line(format!("server architecture: {arch}")));

        if setup {
            let bin = match find_core_binary(&arch) {
                Ok(b) => b,
                Err(e) => {
                    send(Log::Err(e));
                    return false;
                }
            };
            let data = match std::fs::read(&bin) {
                Ok(d) => d,
                Err(e) => {
                    send(Log::Err(format!("reading {}: {e}", bin.display())));
                    return false;
                }
            };
            send(Log::Step(format!(
                "Uploading {} ({:.1} MB)…",
                bin.display(),
                data.len() as f64 / 1e6
            )));
            let cmd = format!("set -e; mkdir -p \"$(dirname {p})\"; cat > {p}.new; chmod 755 {p}.new; mv -f {p}.new {p}; {p} version");
            let (ok, out, err) = ssh(&link, &cmd, Some(&data));
            out.iter().for_each(|l| send(Log::Line(l.clone())));
            err.iter().for_each(|l| send(Log::Err(l.clone())));
            if !ok {
                send(Log::Err("Upload failed — if the binary doesn't run there, it may need a static (musl) build.".into()));
                return false;
            }
            if let Some(toml) = &import {
                send(Log::Step(
                    "Copying your identity and networks to the core…".into(),
                ));
                let (ok, out, err) =
                    ssh(&link, &format!("{p} import-config"), Some(toml.as_bytes()));
                out.iter().for_each(|l| send(Log::Line(l.clone())));
                err.iter().for_each(|l| send(Log::Err(l.clone())));
                if !ok {
                    return false;
                }
            }
            send(Log::Step("Installing and starting the service…".into()));
            let (ok, out, err) = ssh(&link, &format!("{p} install"), None);
            out.iter().for_each(|l| send(Log::Line(l.clone())));
            err.iter().for_each(|l| send(Log::Err(l.clone())));
            if !ok {
                return false;
            }
        }
        send(Log::Step("Checking the core…".into()));
        let (ok, out, err) = ssh(&link, &format!("{p} status"), None);
        out.iter().for_each(|l| send(Log::Line(l.clone())));
        err.iter().for_each(|l| send(Log::Err(l.clone())));
        if !ok
            && err
                .iter()
                .any(|l| l.contains("not found") || l.contains("No such file"))
        {
            send(Log::Err(
                "zchat-core is not installed there yet — use “Set up core on server”.".into(),
            ));
        }
        ok
    })();
    send(Log::Done(ok));
}

pub(super) fn present(state: &Shared, engine: &Engine) {
    let (window, cfg, remote) = {
        let st = state.borrow();
        (st.w.window.clone(), st.config.clone(), st.remote)
    };
    let link = Rc::new(RefCell::new(cfg.core.clone()));

    let dialog = adw::Dialog::builder()
        .title("Bouncer Core")
        .content_width(620)
        .content_height(720)
        .build();
    let header = adw::HeaderBar::new();
    let save = gtk::Button::with_label("Save");
    save.add_css_class("suggested-action");
    header.pack_end(&save);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);

    let page = adw::PreferencesPage::new();

    // ---- Connection ----
    let g = adw::PreferencesGroup::builder()
        .title("Core")
        .description(
            "zchat-core runs on a server you can reach with SSH. It stays connected to IRC while zchat is closed and keeps the backlog, like Quassel. zchat attaches over SSH, so no extra port is opened.",
        )
        .build();
    let enabled = adw::SwitchRow::builder()
        .title("Attach to a core")
        .subtitle("Use the core's networks instead of connecting directly (restart to apply)")
        .active(cfg.core.enabled)
        .build();
    let host = adw::EntryRow::builder()
        .title("SSH host")
        .text(&cfg.core.host)
        .build();
    let port = adw::SpinRow::with_range(1.0, 65535.0, 1.0);
    port.set_title("SSH port");
    port.set_value(f64::from(cfg.core.port));
    let user = adw::EntryRow::builder()
        .title("SSH user (empty = default)")
        .text(&cfg.core.user)
        .build();
    let key = adw::EntryRow::builder()
        .title("Private key file (empty = agent / ~/.ssh/config)")
        .text(&cfg.core.identity_file)
        .build();
    let pick = gtk::Button::from_icon_name("document-open-symbolic");
    pick.set_valign(gtk::Align::Center);
    pick.add_css_class("flat");
    pick.set_tooltip_text(Some("Choose key file"));
    key.add_suffix(&pick);
    let remote_path = adw::EntryRow::builder()
        .title("zchat-core path on the server")
        .text(&cfg.core.remote_path)
        .build();
    let backlog = adw::SpinRow::with_range(0.0, 5000.0, 100.0);
    backlog.set_title("Backlog to fetch");
    backlog.set_subtitle("Past events per network shown when attaching");
    backlog.set_value(f64::from(cfg.core.backlog_lines));
    let extra = adw::EntryRow::builder()
        .title("Extra ssh arguments")
        .text(&cfg.core.ssh_args)
        .build();
    for w in [
        enabled.upcast_ref::<gtk::Widget>(),
        host.upcast_ref(),
        port.upcast_ref(),
        user.upcast_ref(),
        key.upcast_ref(),
        remote_path.upcast_ref(),
        backlog.upcast_ref(),
        extra.upcast_ref(),
    ] {
        g.add(w);
    }
    page.add(&g);

    // ---- Setup ----
    let g2 = adw::PreferencesGroup::builder()
        .title("Set up")
        .description("Uploads zchat-core, installs a systemd user service that keeps it running after you log out (lingering), and checks it. Safe to run again to update the core.")
        .build();
    let copy = adw::SwitchRow::builder()
        .title("Copy my networks and identity to the core")
        .subtitle("Replaces the core's network list with yours")
        .active(!remote)
        .build();
    g2.add(&copy);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.set_margin_top(8);
    let test = gtk::Button::with_label("Test Connection");
    let setup = gtk::Button::with_label("Set Up Core on Server…");
    setup.add_css_class("suggested-action");
    let spinner = adw::Spinner::new();
    spinner.set_visible(false);
    buttons.append(&spinner);
    buttons.append(&test);
    buttons.append(&setup);
    g2.add(&buttons);

    let log_view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .build();
    let log_scroll = gtk::ScrolledWindow::builder()
        .child(&log_view)
        .min_content_height(200)
        .build();
    log_scroll.add_css_class("card");
    log_scroll.set_margin_top(12);
    g2.add(&log_scroll);
    page.add(&g2);

    let buf = log_view.buffer();
    buf.create_tag(Some("err"), &[("foreground", &"#ff7b72")]);
    buf.create_tag(Some("step"), &[("weight", &700)]);
    buf.create_tag(Some("ok"), &[("foreground", &"#56d364"), ("weight", &700)]);

    tv.set_content(Some(&page));
    dialog.set_child(Some(&tv));

    // Gather the form into a CoreLink.
    let read_form = {
        let (enabled, host, port, user, key, remote_path, backlog, extra) = (
            enabled.clone(),
            host.clone(),
            port.clone(),
            user.clone(),
            key.clone(),
            remote_path.clone(),
            backlog.clone(),
            extra.clone(),
        );
        move || CoreLink {
            enabled: enabled.is_active(),
            host: host.text().trim().to_string(),
            port: port.value() as u16,
            user: user.text().trim().to_string(),
            identity_file: key.text().trim().to_string(),
            remote_path: remote_path.text().trim().to_string(),
            backlog_lines: backlog.value() as u32,
            ssh_args: extra.text().trim().to_string(),
        }
    };
    let read_form = Rc::new(read_form);

    {
        let key = key.clone();
        let dialog = dialog.clone();
        pick.connect_clicked(move |_| {
            let fd = gtk::FileDialog::builder()
                .title("Choose SSH private key")
                .build();
            if let Some(home) = dirs::home_dir() {
                fd.set_initial_folder(Some(&gtk::gio::File::for_path(home.join(".ssh"))));
            }
            let key = key.clone();
            let parent = dialog.root().and_downcast::<gtk::Window>();
            fd.open(parent.as_ref(), None::<&gtk::gio::Cancellable>, move |r| {
                if let Some(p) = r.ok().and_then(|f| f.path()) {
                    key.set_text(&p.to_string_lossy());
                }
            });
        });
    }

    // Run test/setup on a worker thread, streaming into the log.
    let start = {
        let (buf, log_view, spinner, test, setup, copy) = (
            buf.clone(),
            log_view.clone(),
            spinner.clone(),
            test.clone(),
            setup.clone(),
            copy.clone(),
        );
        let read_form = read_form.clone();
        let state = state.clone();
        let link = link.clone();
        move |do_setup: bool| {
            let form = read_form();
            if form.host.is_empty() {
                buf.set_text("Enter the SSH host first.\n");
                return;
            }
            *link.borrow_mut() = form.clone();
            let import = (do_setup && copy.is_active()).then(|| {
                let st = state.borrow();
                let (identity, networks) = st
                    .local_profile
                    .clone()
                    .unwrap_or_else(|| (st.config.identity.clone(), st.config.networks.clone()));
                let c = Config {
                    identity,
                    networks,
                    behavior: st.config.behavior.clone(),
                    ..Config::default()
                };
                toml::to_string(&c).unwrap_or_default()
            });
            buf.set_text("");
            spinner.set_visible(true);
            test.set_sensitive(false);
            setup.set_sensitive(false);
            let (tx, rx) = async_channel::unbounded();
            std::thread::spawn(move || run_steps(form, do_setup, import, tx));
            let (buf, log_view, spinner, test, setup) = (
                buf.clone(),
                log_view.clone(),
                spinner.clone(),
                test.clone(),
                setup.clone(),
            );
            glib::spawn_future_local(async move {
                while let Ok(m) = rx.recv().await {
                    let (text, tag) = match m {
                        Log::Line(l) => (format!("  {l}\n"), None),
                        Log::Err(l) => (format!("  {l}\n"), Some("err")),
                        Log::Step(l) => (format!("▸ {l}\n"), Some("step")),
                        Log::Done(ok) => {
                            spinner.set_visible(false);
                            test.set_sensitive(true);
                            setup.set_sensitive(true);
                            if ok {
                                (if do_setup { "✓ The core is set up. Turn on “Attach to a core”, Save, and restart zchat.\n" } else { "✓ Core reachable.\n" }.to_string(), Some("ok"))
                            } else {
                                ("✗ Failed — see above.\n".to_string(), Some("err"))
                            }
                        }
                    };
                    let mut end = buf.end_iter();
                    match tag {
                        Some(t) => buf.insert_with_tags_by_name(&mut end, &text, &[t]),
                        None => buf.insert(&mut end, &text),
                    }
                    let mark = buf.create_mark(None, &buf.end_iter(), false);
                    log_view.scroll_mark_onscreen(&mark);
                    buf.delete_mark(&mark);
                }
            });
        }
    };
    let start = Rc::new(start);
    {
        let start = start.clone();
        test.connect_clicked(move |_| start(false));
    }
    {
        let start = start.clone();
        let enabled = enabled.clone();
        setup.connect_clicked(move |_| {
            start(true);
            enabled.set_active(true);
        });
    }

    {
        let state = state.clone();
        let engine = engine.clone();
        let dialog_c = dialog.clone();
        let read_form = read_form.clone();
        save.connect_clicked(move |_| {
            let form = read_form();
            let was = state.borrow().config.core.clone();
            let mut cfg = state.borrow().config.clone();
            cfg.core = form.clone();
            apply_config(&state, &engine, cfg);
            dialog_c.close();
            if was.enabled != form.enabled || (form.enabled && was != form) {
                ask_restart(&state);
            }
        });
    }

    dialog.present(Some(&window));
}

/// Offer to restart zchat so a changed core setting takes effect.
fn ask_restart(state: &Shared) {
    let (window, app) = {
        let st = state.borrow();
        (st.w.window.clone(), st.app.clone())
    };
    let enabled = state.borrow().config.core.enabled;
    let alert = adw::AlertDialog::builder()
        .heading("Restart zchat?")
        .body(if enabled {
            "zchat will close its own IRC connections and attach to the core."
        } else {
            "zchat will detach from the core (which keeps running) and connect to IRC directly."
        })
        .build();
    alert.add_responses(&[("later", "Later"), ("restart", "Restart Now")]);
    alert.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("restart"));
    alert.connect_response(None, move |_, r| {
        if r == "restart" {
            crate::RESTART.store(true, std::sync::atomic::Ordering::SeqCst);
            app.quit();
        }
    });
    alert.present(Some(&window));
}
