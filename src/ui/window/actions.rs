//! Window actions (`win.*`) and opening files/links.

use gtk::{gio, glib};

use crate::event::ClientCommand;

use super::*;

pub(in crate::ui) fn wire_window_actions(state: &Shared, engine: &Engine) {
    let (window, app) = {
        let st = state.borrow();
        (st.w.window.clone(), st.app.clone())
    };
    let add = |name: &str, f: Box<dyn Fn()>| {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| f());
        window.add_action(&action);
    };
    {
        let state = state.clone();
        add(
            "connect-default",
            Box::new(move || {
                let name = state
                    .borrow()
                    .config
                    .default_network()
                    .map(|n| n.name.clone());
                match name {
                    Some(n) => {
                        connect_network(&state, &n, false);
                    }
                    None => sys_err(
                        &state,
                        GLOBAL,
                        STATUS,
                        "No networks configured — add one in the Network List.",
                    ),
                }
            }),
        );
    }
    {
        let state = state.clone();
        let action = gio::SimpleAction::new("connect-network", Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, param| {
            if let Some(name) = param.and_then(|p| p.get::<String>()) {
                connect_network(&state, &name, false);
            }
        });
        window.add_action(&action);
    }
    {
        let state = state.clone();
        add(
            "disconnect",
            Box::new(move || {
                let net = state.borrow().current_ctx().net;
                send_to(&state, net, ClientCommand::Disconnect);
            }),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "preferences",
            Box::new(move || open_preferences(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "network-list",
            Box::new(move || open_preferences_page(&state, &engine, "networks")),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "core-setup",
            Box::new(move || crate::ui::core_setup::present(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        add("mark-all-read", Box::new(move || mark_all_read(&state)));
    }
    {
        let state = state.clone();
        add(
            "jump-activity",
            Box::new(move || crate::ui::input::jump_to_activity(&state)),
        );
    }
    {
        let state = state.clone();
        add(
            "find",
            Box::new(move || crate::ui::search::find(&state, "")),
        );
    }
    {
        let state = state.clone();
        add("urls", Box::new(move || crate::ui::urls::open(&state)));
    }
    {
        let state = state.clone();
        add(
            "channel-list",
            Box::new(move || {
                let net = state.borrow().current_ctx().net;
                crate::ui::chanlist::open(&state, net, "");
            }),
        );
    }
    {
        let state = state.clone();
        add(
            "file-transfers",
            Box::new(move || crate::ui::dcc::show_window(&state)),
        );
    }
    {
        // Clicking a desktop notification opens its buffer.
        let state = state.clone();
        let action = gio::SimpleAction::new("open-buffer", Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, param| {
            let window = state.borrow().w.window.clone();
            window.present();
            if let Some(k) = param.and_then(|p| p.get::<String>()) {
                switch_to_key(&state, &k);
            }
        });
        app.add_action(&action);
    }
    app.set_accels_for_action("win.preferences", &["<Control>comma"]);
    app.set_accels_for_action("win.network-list", &["<Control><Shift>s"]);
    app.set_accels_for_action("win.mark-all-read", &["<Control><Shift>a"]);
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "show-help",
            Box::new(move || {
                let ctx = state.borrow().current_ctx();
                crate::ui::commands::handle_input(&state, &engine, &ctx, "/help");
            }),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "scripts",
            Box::new(move || crate::ui::scripts_ui::present(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "reload-scripts",
            Box::new(move || crate::ui::commands::reload_scripts(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        add(
            "open-scripts",
            Box::new(move || {
                let dir = state.borrow().config.scripts_dir();
                open_folder(&state, &dir);
            }),
        );
    }
    {
        let state = state.clone();
        add(
            "open-logs",
            Box::new(move || {
                let dir = state.borrow().config.logging.dir();
                open_folder(&state, &dir);
            }),
        );
    }
    {
        let window = window.clone();
        add(
            "about",
            Box::new(move || {
                let about = adw::AboutDialog::builder()
                    .application_name("zchat")
                    .application_icon("io.github.cban1980.zchat")
                    .version(env!("ZCHAT_VERSION"))
                    .comments("An XChat-style IRC client in Rust, scriptable with Ruby.")
                    .license_type(gtk::License::Gpl20)
                    .website("https://github.com/cban1980/zchat")
                    .build();
                about.present(Some(&window));
            }),
        );
    }
}

fn open_folder(state: &Shared, dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let window = state.borrow().w.window.clone();
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(dir)));
    launcher.launch(Some(&window), None::<&gio::Cancellable>, |_| {});
}

/// Open a link: with the app of the first matching link handler
/// (Preferences → Behavior → Links), else in the default browser.
pub(in crate::ui) fn open_url(state: &Shared, url: &str) {
    open_url_with(state, url, true);
}

/// `handlers: false` always uses the default browser ("Open in Browser").
pub(in crate::ui) fn open_url_with(state: &Shared, url: &str, handlers: bool) {
    let full = if url.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www.")) {
        format!("https://{url}")
    } else {
        url.to_string()
    };
    // Only web, mail and IRC links: a file:// or custom-scheme URL from a
    // script or a chat line could open local files or launch handlers.
    let scheme = full.split_once(':').map(|t| t.0.to_ascii_lowercase());
    if !matches!(
        scheme.as_deref(),
        Some("http" | "https" | "ftp" | "mailto" | "irc" | "ircs")
    ) {
        log::warn!("not opening {full}: only http(s), ftp, mailto and irc(s) links are opened");
        return;
    }
    if handlers && run_link_handler(state, &full) {
        return;
    }
    let window = state.borrow().w.window.clone();
    gtk::UriLauncher::new(&full).launch(Some(&window), None::<&gio::Cancellable>, |_| {});
}

/// Start the app of the first link handler matching `url`. False when
/// none matches; when the app can't be started that is said in the current
/// buffer and false returned too, so the link still opens in the browser.
fn run_link_handler(state: &Shared, url: &str) -> bool {
    let (handler, ctx) = {
        let st = state.borrow();
        let h = crate::links::find(&st.config.behavior.link_handlers, url).cloned();
        (h, st.current_ctx())
    };
    let Some(h) = handler else { return false };
    let fail = |why: String| {
        sys_err(
            state,
            ctx.net,
            &ctx.buffer,
            &format!(
                "link handler for {}: {why}; opening in the browser",
                h.pattern
            ),
        );
        false
    };
    let argv = match crate::links::argv(&h.command, url) {
        Ok(a) => a,
        Err(e) => return fail(format!("bad command ({e})")),
    };
    let args: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    // No shell: the link is one argument. Output is dropped (a GUI app
    // has nowhere to show it); gio reaps the process.
    match gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE,
    ) {
        Ok(_) => true,
        Err(e) => fail(format!("can't run {}: {}", argv[0], e.message())),
    }
}
