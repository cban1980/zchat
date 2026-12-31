pub mod activity;
pub mod askpass;
pub mod chan_settings;
pub mod chanlist;
pub mod commands;
pub mod core_setup;
mod dcc;
pub mod emoji;
mod emoji_popup;
mod events;
mod file_drop;
pub mod input;
pub mod layout;
pub mod menus;
pub mod prefs;
pub mod preview;
mod script_host;
pub mod script_watch;
pub mod scripts_ui;
pub mod search;
pub mod snotices;
mod talk;
pub mod theme;
pub mod themes;
mod topic;
mod typing;
pub mod urls;
pub mod view_css;
pub mod window;

/// Remove every row of `list`. Not `ListBox::remove_all` or a
/// `first_child()` loop: a context menu's popover is a child of the list
/// while it closes (its action runs first), `ListBox::remove` refuses it,
/// and both of those loop forever on it (zchat 0.2.2 hung on "Query" in
/// the nick menu).
pub(crate) fn clear_rows(list: &gtk::ListBox) {
    use gtk::prelude::*;
    let mut rows = Vec::new();
    let mut c = list.first_child();
    while let Some(w) = c {
        c = w.next_sibling();
        if let Ok(row) = w.downcast::<gtk::ListBoxRow>() {
            rows.push(row);
        }
    }
    for row in rows {
        list.remove(&row);
    }
}

/// Escape text for Pango markup (titles, subtitles, labels).
pub(crate) fn esc(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}
