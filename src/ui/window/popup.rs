//! Script popups: a card floating over the chat view (`Zchat.popup`).
//!
//! Each buffer has at most one popup; it shows while that buffer is on
//! screen. `q` or Esc closes it, so does its × button. A popup only takes
//! the keyboard when you aren't typing, so one that appears while you
//! write never swallows your keys.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gtk::{gdk, glib};

use super::*;

/// The popup widgets (one card per window; its content follows the buffer).
pub(in crate::ui) struct Popup {
    pub card: gtk::Box,
    title: gtk::Label,
    body: gtk::Label,
    /// When the input line last changed: don't steal focus mid-sentence.
    typed: Rc<Cell<Instant>>,
}

/// One buffer's popup.
#[derive(Clone, Debug)]
pub(in crate::ui) struct PopupData {
    pub id: String,
    pub title: String,
    pub text: String,
}

pub(super) fn build() -> Popup {
    let title = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    title.add_css_class("popup-title");
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Close (q or Esc)")
        .valign(gtk::Align::Center)
        .build();
    close.add_css_class("flat");
    close.add_css_class("circular");
    close.set_action_name(Some("win.popup-close"));
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    head.append(&title);
    head.append(&close);

    // A wrapped, selectable label (a TextView in a natural-height scroller
    // relayouts in a loop); mIRC formatting becomes Pango markup.
    let body = gtk::Label::builder()
        .xalign(0.0)
        .yalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .use_markup(true)
        .build();
    body.add_css_class("popup-body");
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(380)
        .child(&body)
        .build();

    let hint = gtk::Label::builder()
        .label("q or Esc to close")
        .xalign(1.0)
        .build();
    hint.add_css_class("popup-hint");

    let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
    card.add_css_class("script-popup");
    card.set_halign(gtk::Align::Center);
    card.set_valign(gtk::Align::End);
    card.set_width_request(560);
    card.set_margin_bottom(10);
    card.set_margin_start(16);
    card.set_margin_end(16);
    card.append(&head);
    card.append(&scroll);
    card.append(&hint);
    card.set_visible(false);
    card.set_focusable(true);
    Popup {
        card,
        title,
        body,
        typed: Rc::new(Cell::new(Instant::now() - Duration::from_secs(60))),
    }
}

/// Keys, the close action, links in the popup and typing detection.
pub(in crate::ui) fn wire(state: &Shared) {
    let (window, card, body, entry, typed) = {
        let st = state.borrow();
        (
            st.w.window.clone(),
            st.w.popup.card.clone(),
            st.w.popup.body.clone(),
            st.w.entry.clone(),
            st.w.popup.typed.clone(),
        )
    };
    let close = gio::SimpleAction::new("popup-close", None);
    {
        let state = state.clone();
        close.connect_activate(move |_, _| close_current(&state));
    }
    window.add_action(&close);

    // In the card: q and Esc close it.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let state = state.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let plain = !mods.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            );
            if plain && matches!(key, gdk::Key::q | gdk::Key::Q | gdk::Key::Escape) {
                close_current(&state);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    card.add_controller(keys);

    // Anywhere in the window: Esc closes a visible popup first.
    let esc = gtk::EventControllerKey::new();
    esc.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let state = state.clone();
        let card = card.clone();
        esc.connect_key_pressed(move |_, key, _, mods| {
            if key == gdk::Key::Escape && mods.is_empty() && card.is_visible() {
                close_current(&state);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(esc);

    // Links in the popup open like links in the chat (link handlers too).
    {
        let state = state.clone();
        body.connect_activate_link(move |_, uri| {
            open_url(&state, uri);
            glib::Propagation::Stop
        });
    }

    entry.connect_changed(move |_| typed.set(Instant::now()));
}

/// Show (or update) the popup `id` in a buffer; it appears when that buffer
/// is on screen. An unknown buffer means the one on screen.
pub(in crate::ui) fn show(
    state: &Shared,
    net: NetId,
    buffer: &str,
    id: &str,
    title: &str,
    text: &str,
) {
    let on_screen = {
        let mut st = state.borrow_mut();
        let k = bkey(net, buffer);
        let k = if st.buffers.contains_key(&k) {
            k
        } else {
            st.current.clone()
        };
        st.popups.insert(
            k.clone(),
            PopupData {
                id: id.to_string(),
                title: title.to_string(),
                text: text.to_string(),
            },
        );
        k == st.current
    };
    if on_screen {
        render(state, true);
    }
}

/// Close the popup `id`, wherever it is.
pub(in crate::ui) fn close_id(state: &Shared, id: &str) {
    let was_shown = {
        let mut st = state.borrow_mut();
        let cur = st.current.clone();
        let shown = st.popups.get(&cur).is_some_and(|p| p.id == id);
        st.popups.retain(|_, p| p.id != id);
        shown
    };
    if was_shown {
        render(state, false);
        focus_entry(state);
    }
}

/// Close the popup of the buffer on screen (q, Esc, ×).
pub(in crate::ui) fn close_current(state: &Shared) {
    {
        let mut st = state.borrow_mut();
        let cur = st.current.clone();
        st.popups.remove(&cur);
    }
    render(state, false);
    focus_entry(state);
}

/// The buffer on screen changed: show its popup, if it has one.
pub(in crate::ui) fn buffer_switched(state: &Shared) {
    render(state, false);
}

fn focus_entry(state: &Shared) {
    let entry = state.borrow().w.entry.clone();
    entry.grab_focus_without_selecting();
}

fn render(state: &Shared, take_focus: bool) {
    let (data, card, title, body, entry, typed, mirc) = {
        let st = state.borrow();
        (
            st.popups.get(&st.current).cloned(),
            st.w.popup.card.clone(),
            st.w.popup.title.clone(),
            st.w.popup.body.clone(),
            st.w.entry.clone(),
            st.w.popup.typed.get(),
            st.config
                .appearance
                .render_mirc_formatting
                .then(|| crate::ui::theme::colors().mirc.clone()),
        )
    };
    let Some(d) = data else {
        card.set_visible(false);
        return;
    };
    title.set_label(if d.title.is_empty() {
        "zchat"
    } else {
        &d.title
    });
    body.set_markup(&markup(&d.text, mirc.as_deref()));
    card.set_visible(true);
    // Take the keyboard only when you aren't in the middle of typing.
    let idle = typed.elapsed() > Duration::from_millis(1500);
    let window = state.borrow().w.window.clone();
    let in_entry = gtk::prelude::GtkWindowExt::focus(&window)
        .is_some_and(|f| f == entry.clone().upcast::<gtk::Widget>() || f.is_ancestor(&entry));
    if take_focus && entry.text().is_empty() && idle && in_entry {
        // After the card has been laid out, not in the middle of showing it.
        glib::idle_add_local_once(move || {
            if card.is_visible() {
                card.grab_focus();
            }
        });
    }
}

/// mIRC-formatted text as Pango markup: styles, colours (`palette` = the
/// theme's 16 mIRC colours; None = plain text) and links as `<a href>`.
fn markup(text: &str, palette: Option<&[String]>) -> String {
    let esc = |s: &str| glib::markup_escape_text(s).to_string();
    let mut out = String::new();
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for span in crate::format::parse(line) {
            let mut attrs = String::new();
            if let Some(pal) = palette {
                let st = &span.style;
                for (on, a) in [
                    (st.bold, r#" weight="bold""#),
                    (st.italic, r#" style="italic""#),
                    (st.underline, r#" underline="single""#),
                    (st.strike, r#" strikethrough="true""#),
                    (st.monospace, r#" font_family="monospace""#),
                ] {
                    if on {
                        attrs.push_str(a);
                    }
                }
                let hex = |c| crate::format::color_css(c, pal).filter(|c| is_hex(c));
                if let Some(c) = st.fg.and_then(hex) {
                    attrs.push_str(&format!(r#" foreground="{c}""#));
                }
                if let Some(c) = st.bg.and_then(hex) {
                    attrs.push_str(&format!(r#" background="{c}""#));
                }
            }
            let mut piece = esc(&span.text);
            if !attrs.is_empty() {
                piece = format!("<span{attrs}>{piece}</span>");
            }
            if let Some(url) = &span.url {
                piece = format!(r#"<a href="{}">{piece}</a>"#, esc(url));
            }
            out.push_str(&piece);
        }
    }
    out
}

fn is_hex(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_escapes_styles_and_links() {
        let pal: Vec<String> = (0..16).map(|i| format!("#0000{i:02x}")).collect();
        let m = markup(
            "\x02\x0304FALSE\x0F <b> & https://e.org/a?b=1&c=2\nnext",
            Some(&pal),
        );
        assert!(
            m.contains(r##"<span weight="bold" foreground="#000004">FALSE</span>"##),
            "{m}"
        );
        assert!(m.contains("&lt;b&gt; &amp; "), "{m}");
        assert!(
            m.contains(r#"<a href="https://e.org/a?b=1&amp;c=2">"#),
            "{m}"
        );
        assert!(m.ends_with("\nnext"), "{m}");
        // Formatting off: plain text, links still clickable.
        let plain = markup("\x0304red\x0F", None);
        assert_eq!(plain, "red");
        // Colours that aren't plain hex are left out rather than breaking the markup.
        let odd: Vec<String> = (0..16).map(|_| "rgb(1,2,3)".to_string()).collect();
        assert_eq!(markup("\x0304x", Some(&odd)), "x");
    }
}
