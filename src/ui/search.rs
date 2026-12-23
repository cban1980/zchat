//! Find in buffer: a search bar over the chat view that highlights every
//! match in the current buffer, starting from the newest. Ctrl+F opens it;
//! Enter / F3 go to the older match, Shift+Enter / Shift+F3 to the newer
//! one, Escape closes. Also `/lastlog <text>`.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, glib};

use super::window::{print, sys, Part, Shared, State};
use crate::event::NetId;

/// At most this many matches are highlighted.
const MAX_MATCHES: usize = 2000;

#[derive(Clone)]
pub(super) struct Search {
    bar: gtk::SearchBar,
    entry: gtk::SearchEntry,
    count: gtk::Label,
    inner: Rc<RefCell<Inner>>,
}

#[derive(Default)]
struct Inner {
    buffer: Option<gtk::TextBuffer>,
    matches: Vec<(gtk::TextMark, gtk::TextMark)>,
    cur: usize,
}

impl Inner {
    fn clear(&mut self) {
        if let Some(buf) = self.buffer.take() {
            let (s, e) = buf.bounds();
            buf.remove_tag_by_name("search", &s, &e);
            buf.remove_tag_by_name("search-cur", &s, &e);
            for (a, b) in self.matches.drain(..) {
                buf.delete_mark(&a);
                buf.delete_mark(&b);
            }
        }
        self.matches.clear();
        self.cur = 0;
    }
}

fn tag(buf: &gtk::TextBuffer, name: &str, bg: &str) {
    let table = buf.tag_table();
    if table.lookup(name).is_none() {
        let t = gtk::TextTag::builder().name(name).background(bg).build();
        // Above every other tag so the match color wins.
        table.add(&t);
        t.set_priority(table.size() - 1);
    }
}

/// Build the bar (above the chat view) and wire Ctrl+F.
pub(super) fn wire(state: &Shared) {
    let (chat_box, window) = {
        let st = state.borrow();
        (st.w.chat_box.clone(), st.w.window.clone())
    };
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Find in buffer")
        .hexpand(true)
        .build();
    let prev = gtk::Button::builder()
        .icon_name("go-up-symbolic")
        .tooltip_text("Older match (Enter, F3)")
        .build();
    let next = gtk::Button::builder()
        .icon_name("go-down-symbolic")
        .tooltip_text("Newer match (Shift+Enter, Shift+F3)")
        .build();
    let count = gtk::Label::new(None);
    count.add_css_class("dim-label");
    count.add_css_class("numeric");
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Close (Escape)")
        .css_classes(["flat"])
        .build();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let nav = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    nav.add_css_class("linked");
    nav.append(&prev);
    nav.append(&next);
    row.append(&entry);
    row.append(&count);
    row.append(&nav);
    row.append(&close);
    let clamp = adw::Clamp::builder().maximum_size(560).child(&row).build();
    let bar = gtk::SearchBar::builder()
        .child(&clamp)
        .show_close_button(false)
        .build();
    bar.connect_entry(&entry);
    chat_box.prepend(&bar);

    let s = Search {
        bar: bar.clone(),
        entry: entry.clone(),
        count,
        inner: Rc::new(RefCell::new(Inner::default())),
    };
    state.borrow_mut().search = Some(s.clone());
    let weak = Rc::downgrade(state);

    {
        let (s, weak) = (s.clone(), weak.clone());
        entry.connect_search_changed(move |_| run(&weak, &s));
    }
    {
        let (s, weak) = (s.clone(), weak.clone());
        entry.connect_activate(move |_| step(&weak, &s, -1));
    }
    {
        let (s, weak) = (s.clone(), weak.clone());
        entry.connect_next_match(move |_| step(&weak, &s, -1));
    }
    {
        let (s, weak) = (s.clone(), weak.clone());
        entry.connect_previous_match(move |_| step(&weak, &s, 1));
    }
    {
        let (s, weak) = (s.clone(), weak.clone());
        next.connect_clicked(move |_| step(&weak, &s, 1));
    }
    {
        let (s, weak) = (s.clone(), weak.clone());
        prev.connect_clicked(move |_| step(&weak, &s, -1));
    }
    {
        let bar = bar.clone();
        close.connect_clicked(move |_| bar.set_search_mode(false));
    }
    {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (s, weak) = (s.clone(), weak.clone());
        keys.connect_key_pressed(move |_, key, _, mods| {
            if key == gdk::Key::Return && mods.contains(gdk::ModifierType::SHIFT_MASK) {
                step(&weak, &s, 1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        entry.add_controller(keys);
    }
    {
        let (s, weak) = (s.clone(), weak.clone());
        bar.connect_search_mode_enabled_notify(move |b| {
            if !b.is_search_mode() {
                s.inner.borrow_mut().clear();
                s.count.set_label("");
                if let Some(st) = weak.upgrade() {
                    if let Ok(st) = st.try_borrow() {
                        st.w.entry.grab_focus();
                    }
                }
            }
        });
    }

    // Ctrl+F anywhere in the window; F3 / Shift+F3 step through matches.
    let keys = gtk::ShortcutController::new();
    keys.set_scope(gtk::ShortcutScope::Global);
    {
        let s = s.clone();
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>f"),
            Some(gtk::CallbackAction::new(move |_, _| {
                open(&s, None);
                glib::Propagation::Stop
            })),
        ));
    }
    for (trigger, dir) in [("F3", -1), ("<Shift>F3", 1)] {
        let (s, weak) = (s.clone(), weak.clone());
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(trigger),
            Some(gtk::CallbackAction::new(move |_, _| {
                if !s.bar.is_search_mode() {
                    open(&s, None);
                } else {
                    step(&weak, &s, dir);
                }
                glib::Propagation::Stop
            })),
        ));
    }
    window.add_controller(keys);
}

/// Show the bar (optionally with `text`) and focus it.
fn open(s: &Search, text: Option<&str>) {
    s.bar.set_search_mode(true);
    if let Some(t) = text {
        s.entry.set_text(t);
    }
    s.entry.grab_focus();
    s.entry.select_region(0, -1);
}

/// `/find [text]`: open the search bar.
pub(super) fn find(state: &Shared, text: &str) {
    let s = state.borrow().search.clone();
    if let Some(s) = s {
        open(&s, (!text.is_empty()).then_some(text));
    }
}

/// The current buffer changed: search it instead.
pub(super) fn buffer_switched(state: &Shared) {
    let s = state.try_borrow().ok().and_then(|st| st.search.clone());
    if let Some(s) = s.filter(|s| s.bar.is_search_mode()) {
        run(&Rc::downgrade(state), &s);
    }
}

fn current_text(st: &State) -> Option<gtk::TextBuffer> {
    st.cur().map(|b| b.text.clone())
}

fn run(weak: &Weak<RefCell<State>>, s: &Search) {
    let Some(state) = weak.upgrade() else { return };
    let Some(buf) = state.try_borrow().ok().and_then(|st| current_text(&st)) else {
        return;
    };
    let needle = s.entry.text().to_string();
    let mut inner = s.inner.borrow_mut();
    inner.clear();
    if needle.is_empty() {
        s.count.set_label("");
        return;
    }
    tag(&buf, "search", "rgba(255,200,0,0.30)");
    tag(&buf, "search-cur", "rgba(255,140,0,0.75)");
    let flags = gtk::TextSearchFlags::CASE_INSENSITIVE | gtk::TextSearchFlags::VISIBLE_ONLY;
    let mut it = buf.start_iter();
    while let Some((a, b)) = it.forward_search(&needle, flags, None) {
        buf.apply_tag_by_name("search", &a, &b);
        inner.matches.push((
            buf.create_mark(None, &a, true),
            buf.create_mark(None, &b, false),
        ));
        if inner.matches.len() >= MAX_MATCHES {
            break;
        }
        it = b;
    }
    inner.buffer = Some(buf);
    // Start at the most recent match.
    inner.cur = inner.matches.len().saturating_sub(1);
    drop(inner);
    show_current(&state, s);
}

fn step(weak: &Weak<RefCell<State>>, s: &Search, dir: i32) {
    let Some(state) = weak.upgrade() else { return };
    {
        let mut inner = s.inner.borrow_mut();
        let n = inner.matches.len();
        if n == 0 {
            return;
        }
        inner.cur = (inner.cur as i64 + i64::from(dir)).rem_euclid(n as i64) as usize;
    }
    show_current(&state, s);
}

fn show_current(state: &Shared, s: &Search) {
    let inner = s.inner.borrow();
    let Some(buf) = inner.buffer.clone() else {
        return;
    };
    let (start, end) = buf.bounds();
    buf.remove_tag_by_name("search-cur", &start, &end);
    let n = inner.matches.len();
    if n == 0 {
        s.count.set_label("no matches");
        s.entry.add_css_class("error");
        return;
    }
    s.entry.remove_css_class("error");
    let more = if n >= MAX_MATCHES { "+" } else { "" };
    s.count
        .set_label(&format!("{} of {n}{more}", inner.cur + 1));
    let (a, b) = &inner.matches[inner.cur];
    buf.apply_tag_by_name("search-cur", &buf.iter_at_mark(a), &buf.iter_at_mark(b));
    if let Ok(st) = state.try_borrow() {
        st.w.follow.set(false);
        st.w.view.scroll_to_mark(a, 0.1, true, 0.0, 0.4);
    }
}

/// `/lastlog [-n] <text>`: print the lines of this buffer that contain `text`.
pub(super) fn lastlog(state: &Shared, net: NetId, buffer: &str, args: &str) {
    let needle = args.trim().to_lowercase();
    if needle.is_empty() {
        super::window::sys_err(state, net, buffer, "usage: /lastlog <text>");
        return;
    }
    let lines: Vec<String> = {
        let st = state.borrow();
        let Some(b) = st.buffer(net, buffer) else {
            return;
        };
        let (s, e) = b.text.bounds();
        b.text
            .text(&s, &e, false)
            .lines()
            .filter(|l| l.to_lowercase().contains(&needle) && !l.contains("new messages"))
            .map(|l| l.replace('\t', " ").trim().to_string())
            .collect()
    };
    let total = lines.len();
    let shown = &lines[total.saturating_sub(200)..];
    sys(
        state,
        net,
        buffer,
        &format!(
            "Lastlog “{}”: {total} line(s){}",
            args.trim(),
            if total > shown.len() {
                " (showing the last 200)"
            } else {
                ""
            }
        ),
    );
    for l in shown {
        print(
            state,
            net,
            buffer,
            &[Part::T("≡", "event"), Part::Tab, Part::T(l, "")],
            false,
        );
    }
}
