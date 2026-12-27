//! The Preferences dialog. It edits every field of [`Config`].
//!
//! The dialog works on a private copy of the config (`Rc<RefCell<Config>>`).
//! Every widget writes into that copy as it changes. Changes are applied
//! live: once the copy has stopped changing for a moment it is handed to
//! the caller's `on_apply` callback (and once more when the dialog closes,
//! if anything is still pending). Saving to disk and applying are the
//! caller's job.

#![allow(clippy::type_complexity, clippy::needless_range_loop)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::config::Config;

type Cfg = Rc<RefCell<Config>>;
type Refreshers = Rc<RefCell<Vec<Box<dyn Fn()>>>>;

/// Accessor for a global config field: `g!(identity.nick)`.
macro_rules! g {
    ($($path:tt)+) => {
        |c: &mut Config| Some(&mut c.$($path)+)
    };
}

/// Accessor for a field of network `idx`: `nf!(idx, host)`.
/// Yields `None` if the network no longer exists.
macro_rules! nf {
    ($idx:ident, $field:ident) => {
        move |c: &mut Config| c.networks.get_mut($idx).map(|n| &mut n.$field)
    };
}

mod appearance;
mod behavior;
pub(in crate::ui) mod bouncer;
mod general;
mod interface;
mod links;
mod logging;
mod menus;
mod networks;
mod palette;
mod rows;
mod snotices;
mod theme;

use appearance::*;
use behavior::*;
use general::*;
use logging::*;
use menus::*;
use networks::*;
use palette::*;
use rows::*;

/// Open the Preferences dialog over `parent` on `page`: "general", "networks",
/// "interface", "notifications", "appearance", "behavior", "logging" or
/// "menus". Unknown names open General.
pub fn present_page(
    parent: &impl IsA<gtk::Widget>,
    config: &Config,
    page: &str,
    on_apply: impl Fn(Config) + 'static,
) {
    let built = build(config, on_apply);
    built.dialog.set_visible_page_name(page_name(page));
    built.dialog.present(Some(parent));
}

/// Like [`present_page`], but opens straight into the settings of the network
/// called `network_name` (case-insensitive). Opens the Networks page if no
/// such network exists.
pub fn present_network(
    parent: &impl IsA<gtk::Widget>,
    config: &Config,
    network_name: &str,
    on_apply: impl Fn(Config) + 'static,
) {
    let built = build(config, on_apply);
    built.dialog.set_visible_page_name("networks");
    built.dialog.present(Some(parent));
    let idx = config
        .networks
        .iter()
        .position(|n| n.name.eq_ignore_ascii_case(network_name));
    if let Some(idx) = idx {
        open_network(&built.networks, idx);
    }
}

fn page_name(page: &str) -> &'static str {
    match page {
        "networks" => "networks",
        "appearance" | "colors" | "theme" => "appearance",
        "interface" | "layout" | "chat" | "input" | "window" => "interface",
        "notifications" | "highlights" | "sounds" | "tray" => "notifications",
        "behavior" | "behaviour" | "links" | "snotices" | "server-notices" | "dcc" => "behavior",
        "logging" | "scripts" => "logging",
        "menus" => "menus",
        _ => "general",
    }
}

struct Built {
    dialog: adw::PreferencesDialog,
    networks: Rc<NetCtx>,
}

fn build(config: &Config, on_apply: impl Fn(Config) + 'static) -> Built {
    let original = config.clone();
    let cfg: Cfg = Rc::new(RefCell::new(config.clone()));

    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Preferences");
    dialog.set_search_enabled(true);
    // Wide enough for every page tab in the header bar.
    dialog.set_content_width(820);

    let (networks_page, networks) = networks_page(&dialog, &cfg);
    let pages = [
        ("general", general_page(&cfg)),
        ("networks", networks_page),
        ("interface", interface::interface_page(&cfg)),
        ("notifications", interface::notifications_page(&cfg)),
        ("appearance", appearance_page(&dialog, &cfg)),
        ("behavior", behavior_page(&cfg)),
        ("logging", logging_scripts_page(&cfg)),
        ("menus", menus_page(&dialog, &cfg)),
        ("bouncer", crate::ui::prefs::bouncer::page(&dialog, &cfg)),
    ];
    for (name, page) in pages {
        page.set_name(Some(name));
        dialog.add(&page);
    }

    // Live apply: every 300 ms, hand over the copy if it changed and has
    // been stable since the previous tick (so typing isn't applied per key).
    let on_apply = Rc::new(on_apply);
    let applied = Rc::new(RefCell::new(original));
    let seen: Rc<RefCell<Option<Config>>> = Rc::new(RefCell::new(None));
    let closed = Rc::new(Cell::new(false));
    {
        let (cfg, applied, on_apply, closed) = (
            cfg.clone(),
            applied.clone(),
            on_apply.clone(),
            closed.clone(),
        );
        glib::timeout_add_local(std::time::Duration::from_millis(300), move || {
            if closed.get() {
                return glib::ControlFlow::Break;
            }
            let now = cfg.borrow().clone();
            let stable = seen.borrow().as_ref() == Some(&now);
            if stable && now != *applied.borrow() {
                *applied.borrow_mut() = now.clone();
                on_apply(now);
            } else if !stable {
                *seen.borrow_mut() = Some(now);
            }
            glib::ControlFlow::Continue
        });
    }
    let cfg_c = cfg.clone();
    dialog.connect_closed(move |_| {
        if closed.replace(true) {
            return;
        }
        let edited = cfg_c.borrow().clone();
        if edited != *applied.borrow() {
            on_apply(edited);
        }
    });

    Built { dialog, networks }
}

use super::esc;
