//! Per-network overrides of global settings (identity, behaviour,
//! logging) and connect commands.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::config::Config;

use super::*;

/// A value type that can be edited in an override row.
trait OvValue: Clone + 'static {
    fn editor() -> gtk::Widget;
    fn show(w: &gtk::Widget, v: &Self);
    fn get(w: &gtk::Widget) -> Self;
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>);
    fn describe(v: &Self) -> String;
}

fn ov_entry() -> gtk::Widget {
    gtk::Entry::builder()
        .valign(gtk::Align::Center)
        .width_chars(16)
        .build()
        .upcast()
}

impl OvValue for String {
    fn editor() -> gtk::Widget {
        ov_entry()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        if let Some(e) = w.downcast_ref::<gtk::Entry>() {
            e.set_text(v);
        }
    }
    fn get(w: &gtk::Widget) -> Self {
        w.downcast_ref::<gtk::Entry>()
            .map(|e| e.text().to_string())
            .unwrap_or_default()
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        if let Some(e) = w.downcast_ref::<gtk::Entry>() {
            e.connect_changed(move |_| f());
        }
    }
    fn describe(v: &Self) -> String {
        if v.is_empty() {
            "(empty)".into()
        } else {
            v.clone()
        }
    }
}

impl OvValue for Vec<String> {
    fn editor() -> gtk::Widget {
        ov_entry()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        String::show(w, &v.join(", "));
    }
    fn get(w: &gtk::Widget) -> Self {
        split_list(&String::get(w))
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        String::on_change(w, f);
    }
    fn describe(v: &Self) -> String {
        if v.is_empty() {
            "(none)".into()
        } else {
            v.join(", ")
        }
    }
}

impl OvValue for bool {
    fn editor() -> gtk::Widget {
        gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .tooltip_text("Value for this network")
            .build()
            .upcast()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        if let Some(s) = w.downcast_ref::<gtk::Switch>() {
            s.set_active(*v);
        }
    }
    fn get(w: &gtk::Widget) -> Self {
        w.downcast_ref::<gtk::Switch>()
            .is_some_and(|s| s.is_active())
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        if let Some(s) = w.downcast_ref::<gtk::Switch>() {
            s.connect_active_notify(move |_| f());
        }
    }
    fn describe(v: &Self) -> String {
        if *v {
            "On".into()
        } else {
            "Off".into()
        }
    }
}

impl OvValue for u32 {
    fn editor() -> gtk::Widget {
        let s = gtk::SpinButton::with_range(0.0, 1440.0, 1.0);
        s.set_valign(gtk::Align::Center);
        s.upcast()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        if let Some(s) = w.downcast_ref::<gtk::SpinButton>() {
            s.set_value(*v as f64);
        }
    }
    fn get(w: &gtk::Widget) -> Self {
        w.downcast_ref::<gtk::SpinButton>()
            .map(|s| s.value() as u32)
            .unwrap_or_default()
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        if let Some(s) = w.downcast_ref::<gtk::SpinButton>() {
            s.connect_value_changed(move |_| f());
        }
    }
    fn describe(v: &Self) -> String {
        v.to_string()
    }
}

/// A row for an `Option<T>` override. The subtitle shows the global value.
/// The "Override" switch toggles between `None` (value widget insensitive,
/// showing the global value) and `Some` (initialised from the global value).
/// Returns the row and a closure that clears the override.
fn override_row<T, A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    ov: A,
    global: fn(&Config) -> T,
) -> (adw::ActionRow, Box<dyn Fn()>)
where
    T: OvValue,
    A: Fn(&mut Config) -> Option<&mut Option<T>> + 'static,
{
    let ov = Rc::new(ov);
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    let editor = T::editor();
    let toggle = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .tooltip_text("Override for this network")
        .build();
    let caption = gtk::Label::builder()
        .label("Override")
        .css_classes(["caption", "dim-label"])
        .margin_start(6)
        .build();
    row.add_suffix(&editor);
    row.add_suffix(&gtk::Separator::new(gtk::Orientation::Vertical));
    row.add_suffix(&caption);
    row.add_suffix(&toggle);

    let guard = Rc::new(Cell::new(false));
    let hint = hint.map(String::from);
    let refresh: Rc<dyn Fn()> = {
        let cfg = cfg.clone();
        let ov = ov.clone();
        let row = row.clone();
        let editor = editor.clone();
        let toggle = toggle.clone();
        let guard = guard.clone();
        Rc::new(move || {
            let current = read(&cfg, &*ov).flatten();
            let global_value = global(&cfg.borrow());
            guard.set(true);
            T::show(&editor, current.as_ref().unwrap_or(&global_value));
            editor.set_sensitive(current.is_some());
            toggle.set_active(current.is_some());
            guard.set(false);
            let g = format!("Global: {}", T::describe(&global_value));
            match &hint {
                Some(h) => row.set_subtitle(&format!("{h} · {g}")),
                None => row.set_subtitle(&g),
            }
        })
    };
    refresh();

    {
        let cfg = cfg.clone();
        let ov = ov.clone();
        let guard = guard.clone();
        let refresh = refresh.clone();
        toggle.connect_active_notify(move |t| {
            if guard.get() {
                return;
            }
            let value = t.is_active().then(|| global(&cfg.borrow()));
            write(&cfg, &*ov, value);
            refresh();
        });
    }
    {
        let cfg = cfg.clone();
        let ov = ov.clone();
        let editor_c = editor.clone();
        let toggle = toggle.clone();
        T::on_change(
            &editor,
            Box::new(move || {
                if guard.get() || !toggle.is_active() {
                    return;
                }
                write(&cfg, &*ov, Some(T::get(&editor_c)));
            }),
        );
    }

    let cfg = cfg.clone();
    let clear = Box::new(move || {
        write(&cfg, &*ov, None);
        refresh();
    });
    (row, clear)
}

/// Accumulates override rows for one group and adds a "Reset all
/// overrides" button to its header.
struct OverrideGroup {
    pub(in crate::ui::prefs) group: adw::PreferencesGroup,
    pub(in crate::ui::prefs) clears: Rc<RefCell<Vec<Box<dyn Fn()>>>>,
}

impl OverrideGroup {
    fn new(title: &str, description: &str) -> Self {
        let group = group(title, Some(description));
        let clears: Rc<RefCell<Vec<Box<dyn Fn()>>>> = Rc::new(RefCell::new(Vec::new()));
        let reset = gtk::Button::builder()
            .label("Reset all")
            .tooltip_text("Reset all overrides (use the global settings)")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let c = clears.clone();
        reset.connect_clicked(move |_| {
            for clear in c.borrow().iter() {
                clear();
            }
        });
        group.set_header_suffix(Some(&reset));
        OverrideGroup { group, clears }
    }

    fn add<T, A>(&self, cfg: &Cfg, title: &str, hint: Option<&str>, ov: A, global: fn(&Config) -> T)
    where
        T: OvValue,
        A: Fn(&mut Config) -> Option<&mut Option<T>> + 'static,
    {
        let (row, clear) = override_row(cfg, title, hint, ov, global);
        self.group.add(&row);
        self.clears.borrow_mut().push(clear);
    }
}

/// Accessor for `$idx`'s behavior override `$f`.
macro_rules! nbf {
    ($idx:ident, $f:ident) => {
        move |c: &mut Config| c.networks.get_mut($idx).map(|n| &mut n.behavior.$f)
    };
}

pub(in crate::ui) fn identity_overrides(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let g = OverrideGroup::new(
        "Identity (overrides)",
        "Turn on Override to use a different value on this network",
    );
    g.add(cfg, "Nickname", None, nf!(idx, nick), |c| {
        c.identity.nick.clone()
    });
    g.add(
        cfg,
        "Alternative nicks",
        Some("Comma-separated"),
        nf!(idx, alt_nicks),
        |c| c.identity.alt_nicks.clone(),
    );
    g.add(cfg, "Username", None, nf!(idx, username), |c| {
        c.identity.username.clone()
    });
    g.add(cfg, "Real name", None, nf!(idx, realname), |c| {
        c.identity.realname.clone()
    });
    g.add(cfg, "Quit message", None, nf!(idx, quit_message), |c| {
        c.identity.quit_message.clone()
    });
    g.add(cfg, "Part message", None, nf!(idx, part_message), |c| {
        c.identity.part_message.clone()
    });
    g.add(cfg, "Away message", None, nf!(idx, away_message), |c| {
        c.identity.away_message.clone()
    });
    g.group
}

pub(in crate::ui) fn behavior_overrides(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let g = OverrideGroup::new(
        "Behavior (overrides)",
        "Turn on Override to use a different value on this network",
    );
    g.add(
        cfg,
        "Show joins and parts",
        None,
        nbf!(idx, show_joins_parts),
        |c| c.behavior.show_joins_parts,
    );
    g.add(cfg, "Show quits", None, nbf!(idx, show_quits), |c| {
        c.behavior.show_quits
    });
    g.add(
        cfg,
        "Show nick changes",
        None,
        nbf!(idx, show_nick_changes),
        |c| c.behavior.show_nick_changes,
    );
    g.add(
        cfg,
        "Server notices to status",
        None,
        nbf!(idx, server_notices_to_status),
        |c| c.behavior.server_notices_to_status,
    );
    g.add(
        cfg,
        "Server notices buffer",
        None,
        nbf!(idx, server_notices_buffer),
        |c| c.behavior.server_notices_buffer,
    );
    g.add(
        cfg,
        "Open query on private message",
        None,
        nbf!(idx, open_query_on_privmsg),
        |c| c.behavior.open_query_on_privmsg,
    );
    g.add(
        cfg,
        "Highlight words",
        Some("Comma-separated"),
        nbf!(idx, highlight_words),
        |c| c.behavior.highlight_words.clone(),
    );
    g.add(
        cfg,
        "Never highlight from",
        Some("Comma-separated nicks"),
        nbf!(idx, highlight_ignore_nicks),
        |c| c.behavior.highlight_ignore_nicks.clone(),
    );
    g.add(
        cfg,
        "Notify on highlight",
        None,
        nbf!(idx, notify_on_highlight),
        |c| c.behavior.notify_on_highlight,
    );
    g.add(
        cfg,
        "Notify on private message",
        None,
        nbf!(idx, notify_on_private),
        |c| c.behavior.notify_on_private,
    );
    g.add(
        cfg,
        "Beep on highlight",
        None,
        nbf!(idx, beep_on_highlight),
        |c| c.behavior.beep_on_highlight,
    );
    g.add(
        cfg,
        "Ignore list",
        Some("Comma-separated nicks or masks"),
        nbf!(idx, ignore),
        |c| c.behavior.ignore.clone(),
    );
    g.add(cfg, "Reply to CTCP", None, nbf!(idx, reply_to_ctcp), |c| {
        c.behavior.reply_to_ctcp
    });
    g.add(
        cfg,
        "CTCP VERSION reply",
        None,
        nbf!(idx, ctcp_version_reply),
        |c| c.behavior.ctcp_version_reply.clone(),
    );
    g.add(
        cfg,
        "Auto-away after",
        Some("Minutes, 0 = off"),
        nbf!(idx, auto_away_minutes),
        |c| c.behavior.auto_away_minutes,
    );
    g.add(
        cfg,
        "Replace emoji shortcodes",
        None,
        nbf!(idx, replace_emoji_shortcodes),
        |c| c.behavior.replace_emoji_shortcodes,
    );
    g.group
}

pub(in crate::ui) fn logging_override(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let g = OverrideGroup::new(
        "Logging (override)",
        "Log this network differently from the global setting",
    );
    g.add(
        cfg,
        "Enable logging",
        None,
        nf!(idx, logging_enabled),
        |c| c.logging.enabled,
    );
    g.group
}

/// A multi-line editor for `connect_commands` (one command per line).
pub(in crate::ui) fn commands_editor(cfg: &Cfg, idx: usize) -> gtk::Widget {
    let f = accessor(nf!(idx, connect_commands));
    let initial = read(cfg, &f).unwrap_or_default().join("\n");
    let cfg = cfg.clone();
    multiline_editor(&initial, move |text| {
        let lines: Vec<String> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.trim_end().to_string())
            .collect();
        write(&cfg, &f, lines);
    })
}
