//! zchat — an XChat/HexChat-style IRC client written in Rust with a GTK4 /
//! libadwaita UI and embedded Ruby scripting.
//!
//! Threading model:
//! * main thread  — GTK main loop + the Ruby VM (MRI is not thread-safe)
//! * tokio thread — the async IRC core (sockets, TLS, protocol)
//!
//! They talk over two `async_channel` queues (see [`event`]).

mod config;
mod event;
mod irc;
mod logging;
mod scripting;
mod tray;
mod ui;

use adw::prelude::*;

const APP_ID: &str = "io.github.cban1980.zchat";

mod libc_sig {
    pub const SIGHUP: i32 = 1;
    pub const SIGINT: i32 = 2;
    pub const SIGTERM: i32 = 15;
}

fn main() -> gtk::glib::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let config = config::Config::load();

    let (cmd_tx, cmd_rx) = async_channel::unbounded::<event::NetCommand>();
    let (ui_tx, ui_rx) = async_channel::unbounded::<event::NetEvent>();
    event::install_globals(cmd_tx.clone(), ui_tx.clone());

    // The IRC core gets its own Tokio runtime on a background thread.
    std::thread::Builder::new()
        .name("zchat-irc".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("failed to build tokio runtime");
            rt.block_on(irc::client::run(cmd_rx, ui_tx));
        })
        .expect("failed to spawn IRC thread");

    let app = adw::Application::builder().application_id(APP_ID).build();

    {
        let config = config.clone();
        app.connect_startup(move |_| ui::theme::apply(&config.appearance));
    }

    // The receiver can only be handed to one window; keep it in a cell.
    let ui_rx = std::cell::RefCell::new(Some(ui_rx));
    app.connect_activate(move |app| {
        // Second launch (or hidden in the tray): just show the window.
        if let Some(win) = app.windows().first() {
            win.present();
            return;
        }
        if let Some(rx) = ui_rx.borrow_mut().take() {
            ui::window::build(app, config.clone(), cmd_tx.clone(), rx);
            // Embedded Ruby installs its own SIGTERM/SIGINT handlers, which
            // would only fire inside Ruby code; quit cleanly instead.
            for sig in [libc_sig::SIGTERM, libc_sig::SIGINT, libc_sig::SIGHUP] {
                let app = app.clone();
                glib::unix_signal_add_local(sig, move || {
                    app.quit();
                    glib::ControlFlow::Break
                });
            }
        }
    });

    // Don't let GTK try to parse our (nonexistent) CLI flags.
    app.run_with_args::<&str>(&[])
}
