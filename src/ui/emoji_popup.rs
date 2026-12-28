//! Emoji in the input line: a list of matches while you type `:smi`, and
//! `:smile:` turned into the emoji as its last colon is typed.
//!
//! The list floats above the input line and never takes the keyboard focus;
//! `input::key` passes it the keys it uses while it is open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use super::emoji::{finished, search, typed};
use super::window::Shared;

#[derive(Clone)]
pub(super) struct EmojiPopup {
    pub card: gtk::ScrolledWindow,
    list: gtk::ListBox,
    /// The emoji of each row.
    shown: Rc<RefCell<Vec<&'static str>>>,
    /// Up/Down were used: Enter then picks instead of sending.
    moved: Rc<Cell<bool>>,
    /// The input text the list was closed for with Esc.
    dismissed: Rc<RefCell<Option<String>>>,
}

pub(super) fn build() -> EmojiPopup {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Browse)
        .activate_on_single_click(true)
        .can_focus(false)
        .build();
    list.add_css_class("emoji-list");
    let card = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(232)
        .width_request(280)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .can_focus(false)
        .visible(false)
        .build();
    card.add_css_class("emoji-popup");
    EmojiPopup {
        card,
        list,
        shown: Rc::default(),
        moved: Rc::default(),
        dismissed: Rc::default(),
    }
}

pub(super) fn wire(state: &Shared) {
    let (entry, popup) = {
        let st = state.borrow();
        (st.w.entry.clone(), st.w.emoji_popup.clone())
    };
    {
        let entry = entry.clone();
        let p = popup.clone();
        popup.list.connect_row_activated(move |_, row| {
            p.list.select_row(Some(row));
            accept(&entry, &p);
            entry.grab_focus_without_selecting();
        });
    }
    let before = RefCell::new(String::new());
    let weak = Rc::downgrade(state);
    entry.connect_changed(move |e| {
        let text = e.text().to_string();
        let old = before.replace(text.clone());
        // The cursor moves after this signal, and the entry can't be edited
        // from it.
        let (weak, e) = (weak.clone(), e.clone());
        glib::idle_add_local_full(glib::Priority::HIGH, move || {
            if let Some(state) = weak.upgrade() {
                if e.text() == text {
                    update(&state, &e, &old, &text);
                }
            }
            glib::ControlFlow::Break
        });
    });
}

/// Is what is being typed a message? In other commands (`/rb`, `/alias`, …)
/// colons mean something else.
fn is_message(text: &str) -> bool {
    // Later lines are sent as text, whatever they start with.
    let Some(cmd) = text.strip_prefix('/').filter(|t| !t.contains('\n')) else {
        return true;
    };
    let cmd = cmd.split(' ').next().unwrap_or("").to_ascii_lowercase();
    cmd.starts_with('/')
        || matches!(
            cmd.as_str(),
            "me" | "say" | "msg" | "m" | "notice" | "query" | "q"
        )
}

fn byte_at(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(i, _)| i)
}

/// Was `new` made from `old` by typing one character that ends at byte `at`?
/// (Not by undo, a paste, the history or a restored draft.)
fn typed_one(old: &str, new: &str, at: usize) -> bool {
    let Some(c) = new[..at].chars().next_back() else {
        return false;
    };
    let start = at - c.len_utf8();
    new.len() == old.len() + c.len_utf8()
        && old.starts_with(&new[..start])
        && old.ends_with(&new[at..])
}

fn update(state: &Shared, entry: &gtk::Entry, old: &str, text: &str) {
    let (popup, replace, suggest) = {
        let Ok(st) = state.try_borrow() else { return };
        let net = st.current_ctx().net;
        let b = st.behavior(net);
        (
            st.w.emoji_popup.clone(),
            b.replace_emoji_shortcodes,
            b.suggest_emoji,
        )
    };
    let at = byte_at(text, entry.position().max(0) as usize);
    if !is_message(&text[..at]) {
        return hide(&popup);
    }
    if replace && typed_one(old, text, at) {
        if let Some((start, emoji)) = finished(&text[..at]) {
            hide(&popup);
            return put(entry, text, start, at, emoji);
        }
    }
    let word = typed(&text[..at]).filter(|_| suggest);
    let matches = word.map(|(_, w)| search(w)).unwrap_or_default();
    let dismissed = popup.dismissed.borrow().as_deref().is_some_and(|d| {
        // Until this word is done.
        text.starts_with(d) || d.starts_with(text)
    });
    if matches.is_empty() {
        popup.dismissed.replace(None);
        return hide(&popup);
    }
    if dismissed {
        return;
    }
    popup.dismissed.replace(None);
    // Nothing typed (a restored draft, the history): don't pop up.
    if !typed_one(old, text, at)
        && !typed_one(text, old, byte_at(old, entry.position() as usize + 1))
    {
        return hide(&popup);
    }
    popup.moved.set(false);
    popup.list.remove_all();
    for (code, emoji) in &matches {
        let label = gtk::Label::builder()
            .label(format!("{emoji}  :{code}:"))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let row = gtk::ListBoxRow::builder()
            .child(&label)
            .can_focus(false)
            .build();
        popup.list.append(&row);
    }
    popup
        .shown
        .replace(matches.into_iter().map(|(_, e)| e).collect());
    popup.list.select_row(popup.list.row_at_index(0).as_ref());
    popup.card.vadjustment().set_value(0.0);
    popup.card.set_visible(true);
}

fn hide(p: &EmojiPopup) {
    p.card.set_visible(false);
    p.moved.set(false);
}

/// Replace bytes `start..end` of the entry's `text` with `with`.
fn put(entry: &gtk::Entry, text: &str, start: usize, end: usize, with: &str) {
    let chars = |b: usize| text[..b].chars().count() as i32;
    let start = chars(start);
    entry.delete_text(start, chars(end));
    entry.set_position(start);
    super::input::insert_raw(entry, with);
}

/// Put the selected emoji in place of the `:word` before the cursor.
fn accept(entry: &gtk::Entry, p: &EmojiPopup) {
    let emoji = p
        .list
        .selected_row()
        .and_then(|r| p.shown.borrow().get(r.index() as usize).copied());
    hide(p);
    let text = entry.text().to_string();
    let at = byte_at(&text, entry.position().max(0) as usize);
    if let (Some(emoji), Some((start, _))) = (emoji, typed(&text[..at])) {
        let space = if text[at..].starts_with(' ') { "" } else { " " };
        put(entry, &text, start, at, &format!("{emoji}{space}"));
    }
}

/// A key pressed in the input line. True if the open list used it.
pub(super) fn key(
    state: &Shared,
    entry: &gtk::Entry,
    keyval: gdk::Key,
    mods: gdk::ModifierType,
) -> bool {
    let p = state.borrow().w.emoji_popup.clone();
    let other = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SHIFT_MASK;
    if !p.card.is_visible() || mods.intersects(other) {
        return false;
    }
    match keyval {
        gdk::Key::Up | gdk::Key::Down => {
            let n = p.shown.borrow().len() as i32;
            let at = p.list.selected_row().map_or(0, |r| r.index());
            let next = at + if keyval == gdk::Key::Up { -1 } else { 1 };
            if let Some(row) = p.list.row_at_index(next.rem_euclid(n.max(1))) {
                p.list.select_row(Some(&row));
                if let Some(r) = row.compute_bounds(&p.list) {
                    let (y, h) = (f64::from(r.y()), f64::from(r.height()));
                    p.card.vadjustment().clamp_page(y, y + h);
                }
            }
            p.moved.set(true);
        }
        gdk::Key::Tab => accept(entry, &p),
        gdk::Key::Return | gdk::Key::KP_Enter if p.moved.get() => accept(entry, &p),
        gdk::Key::Escape => {
            p.dismissed.replace(Some(entry.text().to_string()));
            hide(&p);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_in_messages() {
        for t in [
            "hi :smi",
            "/me is :smi",
            "/msg bob :smi",
            "//x :smi",
            "",
            "a\n/rb :smi",
        ] {
            assert!(is_message(t), "{t}");
        }
        for t in ["/rb puts :smile", "/alias x :smi", "/quote PRIVMSG a :smi"] {
            assert!(!is_message(t), "{t}");
        }
    }

    #[test]
    fn only_what_was_typed() {
        assert!(typed_one("a :smile", "a :smile:", 9));
        assert!(typed_one(":smile b", ":smile: b", 7));
        // Undo, a paste, the history.
        assert!(!typed_one("", ":smile:", 7));
        assert!(!typed_one("😄", ":smile:", 7));
        assert!(!typed_one(":smile:x", ":smile:", 7));
        assert!(!typed_one("", "", 0));
    }
}
