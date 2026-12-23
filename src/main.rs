//! zchat — an XChat/HexChat-style IRC client written in Rust with a GTK4 /
//! libadwaita UI and embedded Ruby scripting.
//!
//! Threading model:
//! * main thread  — GTK main loop + the Ruby VM (MRI is not thread-safe)
//! * tokio thread — the async IRC core (sockets, TLS, protocol)
//!
//! They talk over two `async_channel` queues (see [`event`]).

// No console window behind the GUI on Windows (release builds).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// Shared with the headless core (see lib.rs); re-exported so `crate::config`
// etc. keep working inside the GUI modules.
pub(crate) use zchat::{
    automation, config, core, event, format, interface, irc, links, logging, sshauth, util,
};

mod scripting;
mod tray;
mod ui;

use adw::prelude::*;

/// Set to re-exec zchat after the GTK app quits (e.g. switching bouncer mode).
pub static RESTART: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const APP_ID: &str = "io.github.cban1980.zchat";

#[cfg(unix)]
mod libc_sig {
    pub const SIGHUP: i32 = 1;
    pub const SIGINT: i32 = 2;
    pub const SIGTERM: i32 = 15;
}

fn main() -> gtk::glib::ExitCode {
    // ssh runs us as its askpass helper (see crate::sshauth): forward the
    // prompt to the running zchat and print the answer. Nothing else.
    if std::env::var_os(crate::sshauth::ENV_SOCK).is_some() {
        let prompt = std::env::args().nth(1).unwrap_or_default();
        return gtk::glib::ExitCode::from(crate::sshauth::askpass_main(&prompt));
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("zchat {}", env!("ZCHAT_VERSION"));
        return gtk::glib::ExitCode::SUCCESS;
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let mut config = config::Config::load();

    // Headless helpers (no window): set up / test the bouncer core.
    if args
        .iter()
        .any(|a| a == "--setup-core" || a == "--test-core")
    {
        if args.iter().any(|a| a == "--password") {
            config.core.auth = config::CoreAuth::Password;
        }
        if config.core.host.trim().is_empty() {
            eprintln!(
                "Set the core host first (Main menu → Bouncer Core, or [core] in {}).",
                config::Config::path().display()
            );
            return gtk::glib::ExitCode::FAILURE;
        }
        let test_only = args.iter().any(|a| a == "--test-core");
        let ok = ui::core_setup::cli(
            &config,
            test_only,
            args.iter().any(|a| a == "--copy-networks"),
        );
        return if ok {
            gtk::glib::ExitCode::SUCCESS
        } else {
            gtk::glib::ExitCode::FAILURE
        };
    }
    if let Some(a) = args.iter().find(|a| a.starts_with('-')) {
        eprintln!("zchat: unknown option {a}\nusage: zchat [--version | --setup-core [--copy-networks] [--password] | --test-core [--password]]");
        return gtk::glib::ExitCode::FAILURE;
    }

    let (cmd_tx, cmd_rx) = async_channel::unbounded::<event::NetCommand>();
    let (ui_tx, ui_rx) = async_channel::unbounded::<event::NetEvent>();
    scripting::install_globals(cmd_tx.clone(), ui_tx.clone());

    let app = adw::Application::builder().application_id(APP_ID).build();
    // Answer ssh's password / host-key prompts with dialogs (bouncer mode).
    ui::askpass::install(&app);

    // The IRC core gets its own Tokio runtime on a background thread.
    let core_link = config.core.clone();
    let identd = config.identd.clone();
    std::thread::Builder::new()
        .name("zchat-irc".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("failed to build tokio runtime");
            if core_link.enabled {
                // Bouncer mode: IRC runs in zchat-core on another machine.
                rt.block_on(crate::core::link::run(cmd_rx, ui_tx, core_link));
            } else {
                rt.block_on(irc::client::run(cmd_rx, ui_tx, identd));
            }
        })
        .expect("failed to spawn IRC thread");

    {
        let config = config.clone();
        app.connect_startup(move |_| ui::theme::apply(&config.appearance));
    }
    app.connect_shutdown(|_| tray::remove_status_file());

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
            #[cfg(unix)]
            for sig in [libc_sig::SIGTERM, libc_sig::SIGINT, libc_sig::SIGHUP] {
                let app = app.clone();
                gtk::glib::unix_signal_add_local(sig, move || {
                    app.quit();
                    gtk::glib::ControlFlow::Break
                });
            }
        }
    });

    // Don't let GTK try to parse our (nonexistent) CLI flags.
    let code = app.run_with_args::<&str>(&[]);
    crate::sshauth::stop_server();
    if RESTART.load(std::sync::atomic::Ordering::SeqCst) {
        if let Ok(exe) = std::env::current_exe() {
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                let err = std::process::Command::new(exe).exec();
                log::error!("restart failed: {err}");
            }
            // No exec(): start a new instance and let this one end.
            #[cfg(not(unix))]
            if let Err(e) = std::process::Command::new(exe).spawn() {
                log::error!("restart failed: {e}");
            }
        }
    }
    code
}
