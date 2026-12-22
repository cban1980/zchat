//! Preferences → Bouncer: the core's live status, the login settings, the
//! setup assistant, and managing the core on the server (update, service
//! start/stop/restart, log).
//!
//! Like every Preferences page it edits the dialog's config copy; the
//! dialog applies it when it closes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::config::{Config, CoreAuth, CoreLink};
use crate::sshauth::{self, Session};
use crate::ui::core_setup::{self, format_address, parse_address, work, LogView, RemoteInfo};

type Cfg = Rc<RefCell<Config>>;
type SharedSession = Rc<RefCell<Option<Arc<Session>>>>;
type Edit = Rc<dyn Fn(&dyn Fn(&mut CoreLink))>;
type RemoteJob = Box<dyn FnOnce(&Session, &core_setup::Logger) -> Result<String, String> + Send>;

/// The Bouncer page for the Preferences dialog.
pub fn page(dialog: &adw::PreferencesDialog, cfg: &Cfg) -> adw::PreferencesPage {
    build(dialog, cfg).0
}

/// The page, plus a function that opens the setup assistant.
pub(in crate::ui) fn build(
    dialog: &adw::PreferencesDialog,
    cfg: &Cfg,
) -> (adw::PreferencesPage, Rc<dyn Fn()>) {
    let page = adw::PreferencesPage::builder()
        .title("Bouncer")
        .icon_name("network-server-symbolic")
        .name("bouncer")
        .build();
    let session: SharedSession = Rc::new(RefCell::new(None));
    let restart_pending = Rc::new(Cell::new(false));
    // Set while widgets are filled from the config (not user edits).
    let loading = Rc::new(Cell::new(false));

    // ---- Status ----------------------------------------------------------
    let status = adw::PreferencesGroup::builder()
        .title("Bouncer")
        .description("zchat-core runs on a server you can reach with SSH. It stays connected to IRC while zchat is closed and keeps your messages, like a Quassel core. zchat attaches over SSH, so no extra port is opened.")
        .build();
    let setup_row = adw::ActionRow::builder()
        .title("Not set up yet")
        .subtitle("The assistant installs the bouncer on your server in a few steps")
        .build();
    let setup_btn = gtk::Button::with_label("Set Up…");
    setup_btn.set_valign(gtk::Align::Center);
    setup_btn.add_css_class("suggested-action");
    setup_row.add_suffix(&setup_btn);
    status.add(&setup_row);

    let here = adw::ActionRow::builder().title("This zchat").build();
    here.add_css_class("property");
    let reconnect = gtk::Button::with_label("Reconnect");
    reconnect.set_valign(gtk::Align::Center);
    reconnect.set_tooltip_text(Some("Attach again now"));
    here.add_suffix(&reconnect);
    status.add(&here);

    let server = adw::ActionRow::builder()
        .title("Server")
        .subtitle("Press Check to look at the core on the server")
        .build();
    server.add_css_class("property");
    let check = gtk::Button::with_label("Check");
    check.set_valign(gtk::Align::Center);
    server.add_suffix(&check);
    status.add(&server);
    page.add(&status);

    // ---- Connection ------------------------------------------------------
    let conn = adw::PreferencesGroup::builder().title("Connection").build();
    let enabled = adw::SwitchRow::builder()
        .title("Use the bouncer")
        .subtitle("Attach to the core instead of connecting to IRC directly (restarts zchat)")
        .build();
    let addr = adw::EntryRow::builder()
        .title("Server address (user@host:port)")
        .show_apply_button(true)
        .build();
    let auth = adw::ComboRow::builder()
        .title("Log in with")
        .model(&gtk::StringList::new(&["SSH key", "Password"]))
        .build();
    let key = adw::EntryRow::builder()
        .title("Key file (empty = ssh agent / ~/.ssh/config)")
        .show_apply_button(true)
        .build();
    let pick = gtk::Button::from_icon_name("document-open-symbolic");
    pick.set_valign(gtk::Align::Center);
    pick.add_css_class("flat");
    pick.set_tooltip_text(Some("Choose key file"));
    key.add_suffix(&pick);
    let save_pw = adw::SwitchRow::builder()
        .title("Remember the password in the keyring")
        .subtitle(if sshauth::keyring_available() {
            "Stored in your desktop keyring (Secret Service) instead of asking at each connect"
        } else {
            "Needs secret-tool (libsecret); without it the password is remembered until zchat quits"
        })
        .sensitive(sshauth::keyring_available())
        .build();
    let forget = gtk::Button::with_label("Forget");
    forget.set_valign(gtk::Align::Center);
    forget.set_tooltip_text(Some(
        "Delete the saved password from the keyring and from memory",
    ));
    save_pw.add_suffix(&forget);
    let adv = adw::ExpanderRow::builder()
        .title("Advanced")
        .subtitle("Core path, backlog, extra ssh options")
        .build();
    let remote_path = adw::EntryRow::builder()
        .title("zchat-core path on the server")
        .show_apply_button(true)
        .build();
    let backlog = adw::SpinRow::with_range(0.0, 5000.0, 100.0);
    backlog.set_title("Backlog to fetch");
    backlog.set_subtitle("Past events per network shown when attaching");
    let extra = adw::EntryRow::builder()
        .title("Extra ssh arguments (e.g. -J jumphost)")
        .show_apply_button(true)
        .build();
    adv.add_row(&remote_path);
    adv.add_row(&backlog);
    adv.add_row(&extra);
    for w in [
        enabled.upcast_ref::<gtk::Widget>(),
        addr.upcast_ref(),
        auth.upcast_ref(),
        key.upcast_ref(),
        save_pw.upcast_ref(),
        adv.upcast_ref(),
    ] {
        conn.add(w);
    }
    page.add(&conn);

    // ---- Manage ----------------------------------------------------------
    let manage = adw::PreferencesGroup::builder()
        .title("Manage the Core")
        .build();
    let assistant = adw::ActionRow::builder()
        .title("Setup assistant")
        .subtitle("Change the server or login, install the core again, copy networks")
        .build();
    let assistant_btn = gtk::Button::with_label("Run…");
    assistant_btn.set_valign(gtk::Align::Center);
    assistant.add_suffix(&assistant_btn);
    let update = adw::ActionRow::builder()
        .title("Update or reinstall zchat-core")
        .subtitle("Uploads this zchat's core and restarts the service")
        .build();
    let update_btn = gtk::Button::with_label("Update");
    update_btn.set_valign(gtk::Align::Center);
    update.add_suffix(&update_btn);
    let service = adw::ActionRow::builder()
        .title("Service")
        .subtitle("zchat-core start/stop/restart on the server (systemd, launchd, or direct)")
        .build();
    let svc_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    svc_box.set_valign(gtk::Align::Center);
    let svc_buttons: Vec<(gtk::Button, &str)> =
        [("Start", "start"), ("Stop", "stop"), ("Restart", "restart")]
            .into_iter()
            .map(|(l, v)| {
                let b = gtk::Button::with_label(l);
                svc_box.append(&b);
                (b, v)
            })
            .collect();
    service.add_suffix(&svc_box);
    let logrow = adw::ActionRow::builder()
        .title("Core log")
        .subtitle("The last 200 lines from journalctl")
        .build();
    let log_btn = gtk::Button::with_label("View");
    log_btn.set_valign(gtk::Align::Center);
    logrow.add_suffix(&log_btn);
    let detach = adw::ActionRow::builder()
        .title("Detach")
        .subtitle("Close zchat — the bouncer stays connected and collects messages")
        .build();
    let detach_btn = gtk::Button::with_label("Detach");
    detach_btn.set_valign(gtk::Align::Center);
    detach.add_suffix(&detach_btn);
    for r in [&assistant, &update, &service, &logrow, &detach] {
        manage.add(r);
    }
    let activity = LogView::new(140);
    activity.widget.set_visible(false);
    activity.widget.set_margin_top(12);
    manage.add(&activity.widget);
    page.add(&manage);

    // ---- Filling and reading the fields ---------------------------------
    let reload = {
        let (cfg, loading) = (cfg.clone(), loading.clone());
        let (enabled, addr, auth, key, save_pw, remote_path, backlog, extra) = (
            enabled.clone(),
            addr.clone(),
            auth.clone(),
            key.clone(),
            save_pw.clone(),
            remote_path.clone(),
            backlog.clone(),
            extra.clone(),
        );
        let (setup_row, here, server, manage) = (
            setup_row.clone(),
            here.clone(),
            server.clone(),
            manage.clone(),
        );
        Rc::new(move || {
            let c = cfg.borrow().core.clone();
            loading.set(true);
            enabled.set_active(c.enabled);
            addr.set_text(&format_address(&c));
            auth.set_selected(u32::from(c.auth == CoreAuth::Password));
            key.set_text(&c.identity_file);
            save_pw.set_active(c.save_password);
            remote_path.set_text(&c.remote_path);
            backlog.set_value(f64::from(c.backlog_lines));
            extra.set_text(&c.ssh_args);
            key.set_visible(c.auth == CoreAuth::Key);
            save_pw.set_visible(c.auth == CoreAuth::Password);
            let set_up = !c.host.trim().is_empty();
            setup_row.set_visible(!set_up);
            here.set_visible(set_up);
            server.set_visible(set_up);
            manage.set_sensitive(set_up);
            loading.set(false);
        })
    };
    reload();

    let edit = {
        let (cfg, loading, session) = (cfg.clone(), loading.clone(), session.clone());
        move |f: &dyn Fn(&mut CoreLink)| {
            if loading.get() {
                return;
            }
            let mut c = cfg.borrow_mut();
            let before = c.core.clone();
            f(&mut c.core);
            if c.core != before {
                // A different login: the open session is for the old one.
                if let Some(s) = session.borrow_mut().take() {
                    std::thread::spawn(move || s.close());
                }
            }
        }
    };
    let edit: Edit = Rc::new(edit);
    {
        let edit = edit.clone();
        addr.connect_apply(move |e| {
            let (user, host, port) = parse_address(&e.text());
            edit(&|c| {
                c.host = host.clone();
                c.user = user.clone().unwrap_or_default();
                c.port = port.unwrap_or(22);
            });
        });
    }
    {
        let (edit, key, save_pw) = (edit.clone(), key.clone(), save_pw.clone());
        auth.connect_selected_notify(move |r| {
            let pw = r.selected() == 1;
            key.set_visible(!pw);
            save_pw.set_visible(pw);
            edit(&|c| {
                c.auth = if pw {
                    CoreAuth::Password
                } else {
                    CoreAuth::Key
                }
            });
        });
    }
    {
        let edit = edit.clone();
        key.connect_apply(move |e| {
            let t = e.text().trim().to_string();
            edit(&|c| c.identity_file = t.clone());
        });
    }
    {
        let edit = edit.clone();
        save_pw.connect_active_notify(move |s| {
            let on = s.is_active();
            edit(&|c| c.save_password = on);
        });
    }
    {
        let (cfg, dialog) = (cfg.clone(), dialog.clone());
        forget.connect_clicked(move |_| {
            let target = cfg.borrow().core.target();
            let msg = if sshauth::keyring_clear(&target) {
                "Saved password deleted"
            } else {
                "Password forgotten (nothing was saved in the keyring)"
            };
            dialog.add_toast(adw::Toast::new(msg));
        });
    }
    {
        let edit = edit.clone();
        remote_path.connect_apply(move |e| {
            let t = e.text().trim().to_string();
            edit(&|c| c.remote_path = t.clone());
        });
    }
    {
        let edit = edit.clone();
        backlog.connect_value_notify(move |s| {
            let v = s.value() as u32;
            edit(&|c| c.backlog_lines = v);
        });
    }
    {
        let edit = edit.clone();
        extra.connect_apply(move |e| {
            let t = e.text().trim().to_string();
            edit(&|c| c.ssh_args = t.clone());
        });
    }
    {
        let (key, edit, dialog) = (key.clone(), edit.clone(), dialog.clone());
        pick.connect_clicked(move |_| {
            let fd = gtk::FileDialog::builder()
                .title("Choose SSH private key")
                .build();
            if let Some(home) = dirs::home_dir() {
                fd.set_initial_folder(Some(&gio::File::for_path(home.join(".ssh"))));
            }
            let (key, edit) = (key.clone(), edit.clone());
            let parent = dialog.root().and_downcast::<gtk::Window>();
            fd.open(parent.as_ref(), None::<&gio::Cancellable>, move |r| {
                if let Some(p) = r.ok().and_then(|f| f.path()) {
                    let t = sshauth::tilde_path(&p);
                    key.set_text(&t);
                    edit(&|c| c.identity_file = t.clone());
                }
            });
        });
    }

    // Switching modes needs a restart: close the dialog (which applies and
    // saves the config), then restart once it is gone.
    {
        let restart_pending = restart_pending.clone();
        dialog.connect_closed(move |_| {
            if restart_pending.get() {
                glib::idle_add_local_once(core_setup::restart_app);
            }
        });
    }
    let offer_restart = {
        let (dialog, restart_pending) = (dialog.clone(), restart_pending.clone());
        Rc::new(move |on: bool| {
            if on == crate::core::link::status().active {
                return;
            }
            let (d, rp) = (dialog.clone(), restart_pending.clone());
            core_setup::ask_restart(&dialog, on, move || {
                rp.set(true);
                d.close();
            });
        })
    };
    {
        let (edit, offer_restart, loading) = (edit.clone(), offer_restart.clone(), loading.clone());
        enabled.connect_active_notify(move |s| {
            if loading.get() {
                return;
            }
            let on = s.is_active();
            edit(&|c| c.enabled = on);
            offer_restart(on);
        });
    }

    // ---- Setup assistant ---------------------------------------------
    let open_wizard: Rc<dyn Fn()> = {
        let (cfg, dialog, reload, offer_restart) = (
            cfg.clone(),
            dialog.clone(),
            reload.clone(),
            offer_restart.clone(),
        );
        Rc::new(move || {
            let link = cfg.borrow().core.clone();
            // In bouncer mode the in-memory networks are the core's own;
            // the local profile is the one on disk.
            let profile = if crate::core::link::status().active {
                Config::load()
            } else {
                cfg.borrow().clone()
            };
            let (cfg, reload, offer_restart) = (cfg.clone(), reload.clone(), offer_restart.clone());
            core_setup::wizard(&dialog, link, profile, move |link, use_it| {
                cfg.borrow_mut().core = link;
                reload();
                offer_restart(use_it);
            });
        })
    };
    {
        let open_wizard = open_wizard.clone();
        setup_btn.connect_clicked(move |_| open_wizard());
    }
    {
        let open_wizard = open_wizard.clone();
        assistant_btn.connect_clicked(move |_| open_wizard());
    }

    // ---- Live status ---------------------------------------------------
    let tick = {
        let (here, reconnect, detach) = (here.clone(), reconnect.clone(), detach.clone());
        move || {
            let s = crate::core::link::status();
            reconnect.set_visible(s.active && !s.attached);
            detach.set_visible(s.active && s.attached);
            here.set_subtitle(&if !s.active {
                "Connecting to IRC directly (the bouncer is not in use)".to_string()
            } else if s.attached {
                let (up, all) = s.networks;
                let mut t = format!(
                    "Attached to zchat-core {} — {up} of {all} network(s) connected",
                    s.core_version.as_deref().unwrap_or("?")
                );
                if let Some(since) = s.since {
                    t.push_str(&format!(", for {}", duration(since.elapsed())));
                }
                t
            } else {
                format!("Not attached: {}", s.message)
            });
        }
    };
    tick();
    {
        let weak = page.downgrade();
        glib::timeout_add_local(Duration::from_secs(2), move || {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            tick();
            glib::ControlFlow::Continue
        });
    }
    reconnect.connect_clicked(|_| crate::core::link::retry_now());
    detach_btn.connect_clicked(|_| {
        if let Some(app) = gio::Application::default() {
            app.quit();
        }
    });

    // ---- Remote actions -------------------------------------------------
    // Run `f` with a logged-in session (reused while the login is unchanged).
    let remote = {
        let (cfg, session, activity, manage, check) = (
            cfg.clone(),
            session.clone(),
            activity.clone(),
            manage.clone(),
            check.clone(),
        );
        Rc::new(
            move |show_log: bool, f: RemoteJob, done: Box<dyn FnOnce(Result<String, String>)>| {
                let link = cfg.borrow().core.clone();
                let cached = session.borrow().clone();
                manage.set_sensitive(false);
                check.set_sensitive(false);
                if show_log {
                    activity.widget.set_visible(true);
                    activity.clear();
                }
                let (session, manage, check, activity_c) = (
                    session.clone(),
                    manage.clone(),
                    check.clone(),
                    activity.clone(),
                );
                work(
                    show_log.then_some(&activity),
                    move |log| {
                        let sess = match cached.filter(|s| s.alive() && s.link == link) {
                            Some(s) => s,
                            None => {
                                log.step(format!("Logging in to {}…", format_address(&link)));
                                match Session::open(&link, false) {
                                    Ok(s) => Arc::new(s),
                                    Err(e) => return (None, Err(e)),
                                }
                            }
                        };
                        let r = f(&sess, log);
                        (Some(sess), r)
                    },
                    move |(sess, r)| {
                        *session.borrow_mut() = sess;
                        manage.set_sensitive(true);
                        check.set_sensitive(true);
                        if show_log {
                            match &r {
                                Ok(m) => activity_c.result(true, m),
                                Err(e) => activity_c.result(false, e),
                            }
                        }
                        done(r);
                    },
                );
            },
        )
    };

    let show_info = {
        let server = server.clone();
        move |i: &RemoteInfo| {
            let mut t = match &i.version {
                None => "zchat-core is not installed".to_string(),
                Some(v) if !i.running => format!("zchat-core {v} is installed but not running"),
                Some(v) => i
                    .status
                    .first()
                    .cloned()
                    .unwrap_or_else(|| format!("zchat-core {v}")),
            };
            if !i.service.is_empty() {
                t.push_str(&format!("\nservice {}", i.service));
                if !i.since.is_empty() && i.service == "active" {
                    t.push_str(&format!(" since {}", i.since));
                }
            }
            if let (Some(v), Some(s)) = (&i.version, core_setup::shipped_version(&i.arch)) {
                if *v != s {
                    t.push_str(&format!("\nupdate available: {v} → {s}"));
                }
            }
            if i.linger == Some(false) {
                t.push_str(&format!(
                    "\nstops when you log out of the server — run there: {}",
                    i.linger_command()
                ));
            }
            server.set_subtitle(&t);
        }
    };
    let show_info = Rc::new(show_info);
    let do_check = {
        let (remote, server, show_info) = (remote.clone(), server.clone(), show_info.clone());
        Rc::new(move || {
            server.set_subtitle("Checking…");
            let info: Arc<std::sync::Mutex<Option<RemoteInfo>>> = Default::default();
            let info_w = info.clone();
            let (server, show_info) = (server.clone(), show_info.clone());
            remote(
                false,
                Box::new(move |sess, _| {
                    let i = core_setup::remote_info(sess)?;
                    *info_w.lock().unwrap() = Some(i);
                    Ok(String::new())
                }),
                Box::new(move |r| match (r, info.lock().unwrap().take()) {
                    (Ok(_), Some(i)) => show_info(&i),
                    (Err(e), _) => server.set_subtitle(&e),
                    _ => {}
                }),
            );
        })
    };
    {
        let do_check = do_check.clone();
        check.connect_clicked(move |_| do_check());
    }
    {
        let (remote, do_check) = (remote.clone(), do_check.clone());
        update_btn.connect_clicked(move |_| {
            let do_check = do_check.clone();
            remote(
                true,
                Box::new(|sess, log| {
                    core_setup::install_core(sess, log).map(|linger| match linger {
                        Some(cmd) => format!("Core installed. It stops when you log out of the server until an admin runs: {cmd}"),
                        None => "Core installed and running".into(),
                    })
                }),
                Box::new(move |_| do_check()),
            );
        });
    }
    for (b, verb) in svc_buttons {
        let (remote, do_check) = (remote.clone(), do_check.clone());
        b.connect_clicked(move |_| {
            let do_check = do_check.clone();
            remote(
                true,
                Box::new(move |sess, log| {
                    log.step(format!("zchat-core {verb}"));
                    // Cores before `start|stop|restart` existed exit 64 (usage): use systemd then.
                    let p = sess.link.remote_bin();
                    let o = sess.run(
                        &format!("{p} {verb} 2>&1; rc=$?; [ $rc = 64 ] || exit $rc; systemctl --user {verb} zchat-core.service"),
                        None,
                    );
                    o.err.iter().for_each(|l| log.err(l.clone()));
                    if o.ok {
                        Ok(format!("Service {verb} done"))
                    } else {
                        Err(o.reason(sess.link.port))
                    }
                }),
                Box::new(move |_| do_check()),
            );
        });
    }
    {
        let (remote, dialog) = (remote.clone(), dialog.clone());
        log_btn.connect_clicked(move |_| {
            let view = LogView::new(400);
            let tv = adw::ToolbarView::new();
            tv.add_top_bar(&adw::HeaderBar::new());
            view.widget.set_margin_start(12);
            view.widget.set_margin_end(12);
            view.widget.set_margin_bottom(12);
            tv.set_content(Some(&view.widget));
            dialog.push_subpage(&adw::NavigationPage::new(&tv, "Core Log"));
            let lines: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
            let lw = lines.clone();
            remote(
                false,
                Box::new(move |sess, _| {
                    let p = sess.link.remote_bin();
                    let o = sess.run(
                        &format!("{p} log 200 2>&1; rc=$?; [ $rc = 64 ] || exit $rc; journalctl --user -u zchat-core.service -n 200 --no-pager -o short-iso 2>&1"),
                        None,
                    );
                    *lw.lock().unwrap() = o.out.clone();
                    if o.ok {
                        Ok(String::new())
                    } else {
                        Err(o.reason(sess.link.port))
                    }
                }),
                Box::new(move |r| {
                    for l in lines.lock().unwrap().iter() {
                        view.push(&core_setup::Log::Line(l.clone()));
                    }
                    if let Err(e) = r {
                        view.result(false, &e);
                    }
                }),
            );
        });
    }
    // Close the shared ssh connection with the dialog.
    {
        let session = session.clone();
        dialog.connect_closed(move |_| {
            if let Some(s) = session.borrow_mut().take() {
                std::thread::spawn(move || s.close());
            }
        });
    }

    (page, open_wizard)
}

fn duration(d: Duration) -> String {
    let m = d.as_secs() / 60;
    match (m / 1440, (m / 60) % 24, m % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}
