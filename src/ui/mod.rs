pub mod activity;
pub mod askpass;
pub mod chan_settings;
pub mod chanlist;
pub mod commands;
pub mod core_setup;
pub mod emoji;
mod events;
pub mod input;
pub mod layout;
pub use zchat::format;
pub mod menus;
pub mod prefs;
pub mod prefs_bouncer;
pub mod prefs_theme;
mod script_host;
pub mod scripts_ui;
pub mod search;
pub mod theme;
pub mod themes;
pub mod urls;
pub mod view_css;
pub mod window;

/// Escape text for Pango markup (titles, subtitles, labels).
pub(crate) fn esc(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}
