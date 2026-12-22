//! Answers ssh's prompts (password, key passphrase, unknown host key) with
//! dialogs. The askpass server (see [`crate::sshauth`]) runs on its own
//! thread; each prompt is handed to the GTK main loop and the server thread
//! waits for the answer.

use adw::prelude::*;
use gtk::glib;

use crate::sshauth::{self, PromptKind, Reply, Request};

type Job = (Request, async_channel::Sender<Option<Reply>>);

/// Start answering ssh prompts for this app. Call once, before the IRC
/// thread starts (it may need a password right away) and before `run`.
pub fn install(app: &adw::Application) {
    let Ok(exe) = std::env::current_exe() else {
        log::warn!("askpass: can't find our own executable; ssh prompts are disabled");
        return;
    };
    let (tx, rx) = async_channel::unbounded::<Job>();
    let handler: sshauth::Handler = Box::new(move |req: &Request| {
        let (rtx, rrx) = async_channel::bounded(1);
        tx.send_blocking((req.clone(), rtx)).ok()?;
        rrx.recv_blocking().ok().flatten()
    });
    if let Err(e) = sshauth::start_server(exe, handler) {
        log::warn!("askpass: {e}; ssh prompts are disabled");
        return;
    }
    app.connect_startup(move |app| {
        let (app, rx) = (app.clone(), rx.clone());
        glib::spawn_future_local(async move {
            // One prompt at a time.
            while let Ok((req, reply)) = rx.recv().await {
                let answer = ask(&app, &req).await;
                let _ = reply.send(answer).await;
            }
        });
    });
}

/// The window to put a dialog over, waiting for one to exist at startup.
async fn parent(app: &adw::Application) -> Option<gtk::Window> {
    for _ in 0..100 {
        if let Some(w) = app
            .active_window()
            .or_else(|| app.windows().first().cloned())
        {
            return Some(w);
        }
        glib::timeout_future(std::time::Duration::from_millis(100)).await;
    }
    None
}

async fn ask(app: &adw::Application, req: &Request) -> Option<Reply> {
    let window = parent(app).await;
    let prompt = req.prompt.trim().to_string();
    let target = req
        .target
        .rsplit_once(':')
        .map_or(req.target.as_str(), |t| t.0);

    let alert = adw::AlertDialog::new(None, None);
    alert.set_body_use_markup(false);
    alert.add_response("cancel", "Cancel");
    alert.set_close_response("cancel");

    let mut entry = None;
    let mut save = None;
    match req.kind {
        PromptKind::HostKey => {
            alert.set_heading(Some("Trust this server?"));
            alert.set_body(&format!(
                "This is the first connection to {target}. Compare the fingerprint below with the server's (ask its admin, or run ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub there).\n\n{}",
                host_key_text(&prompt)
            ));
            alert.add_response("ok", "Trust and Connect");
        }
        PromptKind::Confirm => {
            alert.set_heading(Some("SSH confirmation"));
            alert.set_body(&prompt);
            alert.add_response("ok", "Allow");
        }
        kind => {
            alert.set_heading(Some(match kind {
                PromptKind::Password => "SSH Password",
                PromptKind::Passphrase => "Key Passphrase",
                _ => "SSH Login",
            }));
            // Name the core only when ssh is really asking for the core
            // login; a jump host or other prompt is shown as ssh wrote it.
            alert.set_body(&if req.is_core_login() {
                format!("Log in to {target} for the zchat core.")
            } else {
                format!("ssh asks: {prompt}")
            });
            let e = gtk::PasswordEntry::builder()
                .show_peek_icon(true)
                .activates_default(true)
                .placeholder_text(if kind == PromptKind::Password {
                    prompt.trim_end_matches(':').trim()
                } else {
                    ""
                })
                .build();
            let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
            bx.append(&e);
            if req.is_core_login() && sshauth::keyring_available() {
                let c = gtk::CheckButton::with_label("Save in the keyring");
                c.set_tooltip_text(Some(
                    "Store the password in your desktop keyring (Secret Service) so zchat can reconnect without asking",
                ));
                c.set_active(req.keyring);
                bx.append(&c);
                save = Some(c);
            } else if kind == PromptKind::Password {
                let l = gtk::Label::new(Some("Remembered until zchat quits."));
                l.add_css_class("dim-label");
                l.add_css_class("caption");
                bx.append(&l);
            }
            alert.set_extra_child(Some(&bx));
            alert.add_response("ok", "Log In");
            entry = Some(e);
        }
    }
    alert.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    // Trusting a host key must be a deliberate click, never a stray Enter.
    alert.set_default_response(Some(if req.kind == PromptKind::HostKey {
        "cancel"
    } else {
        "ok"
    }));
    if let Some(e) = &entry {
        let e = e.clone();
        alert.connect_map(move |_| {
            e.grab_focus();
        });
    }

    let window = window?;
    let r = alert.choose_future(&window).await;
    if r != "ok" {
        return None;
    }
    Some(match (req.kind, entry) {
        (PromptKind::HostKey, _) => Reply {
            text: "yes".into(),
            save: false,
        },
        (PromptKind::Confirm, _) => Reply {
            text: String::new(),
            save: false,
        },
        (_, Some(e)) => Reply {
            text: e.text().to_string(),
            save: save.is_some_and(|c| c.is_active()),
        },
        _ => return None,
    })
}

/// ssh's host-key prompt minus the question (we ask it with buttons).
fn host_key_text(prompt: &str) -> String {
    prompt
        .lines()
        .filter(|l| !l.contains("(yes/no"))
        .collect::<Vec<_>>()
        .join("\n")
}
