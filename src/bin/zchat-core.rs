//! `zchat-core` — headless zchat bouncer. See `zchat::core`.
//!
//! ```text
//! zchat-core serve          run the daemon (what the service runs)
//! zchat-core attach         bridge stdin/stdout to the running daemon (used over SSH)
//! zchat-core status         show whether the core runs and what it's connected to
//! zchat-core install        keep it running: systemd user unit / LaunchAgent / @reboot crontab / logon task
//! zchat-core start|stop|restart  control it through whatever `install` set up
//! zchat-core log [N]        last N lines of its log (journal or core.log)
//! zchat-core import-config  read a zchat config.toml on stdin; adopt its identity + networks
//! zchat-core version
//! ```

use zchat::core::server;

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "help".into());
    // `attach` speaks the protocol on stdout: keep logs on stderr and quiet.
    let default_log = if cmd == "serve" { "info" } else { "warn" };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_log)).init();

    let rt = || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime")
    };
    let result = match cmd.as_str() {
        "serve" => rt().block_on(server::serve()),
        "attach" => {
            // Not `rt().block_on(..)`: dropping a runtime waits for the
            // blocking stdin read, which never ends once the core has gone —
            // the process (and the ssh session) would linger and the client
            // would never notice that the core died.
            let rt = rt();
            let r = rt.block_on(server::attach());
            rt.shutdown_background();
            r
        }
        "status" => rt().block_on(server::status()),
        "install" => server::install(),
        "start" | "stop" | "restart" => zchat::core::service::control(&cmd),
        "log" => zchat::core::service::print_log(
            std::env::args()
                .nth(2)
                .and_then(|n| n.parse().ok())
                .unwrap_or(200),
        ),
        "import-config" => server::import_config(),
        "version" | "--version" | "-V" => {
            println!(
                "zchat-core {} ({})",
                server::version(),
                std::env::consts::ARCH
            );
            Ok(())
        }
        _ => {
            eprintln!("usage: zchat-core serve|attach|status|install|start|stop|restart|log [N]|import-config|version");
            std::process::exit(if cmd == "help" || cmd == "--help" {
                0
            } else {
                64
            });
        }
    };
    if let Err(e) = result {
        eprintln!("zchat-core: {e:#}");
        std::process::exit(1);
    }
}
