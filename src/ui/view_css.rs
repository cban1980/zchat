//! Stylesheet for `[interface]` settings: chat zoom, compact density and
//! the hooks for away nicks and the search bar. Loaded above the theme
//! (see `theme.rs`) so it can scale the theme's chat font.

use std::cell::RefCell;

use crate::config::Config;

const CSS: &str = r#"
/* Nicks of users who are away (away-notify / WHO). */
.user-list row.away label { opacity: 0.45; font-style: italic; }
/* Compact density. */
.compact .input-bar { margin: 2px 6px 6px 6px; padding: 1px 4px; }
.compact .input-bar entry.message-entry { min-height: 26px; }
.compact .buffer-list row { padding-top: 1px; padding-bottom: 1px; }
.compact .user-list row { padding-top: 0; padding-bottom: 0; min-height: 0; }
.compact .members-title { padding-top: 4px; padding-bottom: 2px; }
.compact .status-bar { padding-top: 1px; padding-bottom: 1px; }
"#;

thread_local! {
    static PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

/// (Re)load the stylesheet for `cfg`.
pub(super) fn apply(cfg: &Config) {
    let mut css = String::from(CSS);
    let zoom = cfg.interface.zoom_percent.clamp(50, 300);
    if zoom != 100 {
        let fd = gtk::pango::FontDescription::from_string(&cfg.appearance.chat_font);
        let base = if fd.size() > 0 {
            fd.size() as f64 / gtk::pango::SCALE as f64
        } else {
            11.0
        };
        css.push_str(&format!(
            ".chat-view {{ font-size: {:.1}pt; }}\n",
            base * f64::from(zoom) / 100.0
        ));
    }
    PROVIDER.with(|cell| {
        let mut cell = cell.borrow_mut();
        let provider = cell.get_or_insert_with(|| {
            let p = gtk::CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
                );
            }
            p
        });
        provider.load_from_string(&css);
    });
}
