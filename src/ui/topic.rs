//! The channel topic in the header: click it to change it, if the channel
//! lets you.

use super::window::*;
use crate::event::{ClientCommand, NetId};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::rc::Rc;

/// May someone listed as `entry` ("@alice") change the topic? Operators and
/// half-ops always, everyone else only where the modes are known to lack `t`.
fn may_edit(net: NetId, entry: &str, modes_known: bool, modes: &str) -> bool {
    is_op_entry(net, entry) || (modes_known && !modes.contains('t'))
}

/// The channel on screen, its topic with formatting codes, if you may change it.
fn editable(st: &State) -> Option<(NetId, String, String)> {
    let b = st.cur()?;
    if b.kind != BufKind::Channel
        || !b.joined
        || !st.connected(b.net)
        || !st.config.appearance.show_topic_bar
    {
        return None;
    }
    let me = b.users.get(&fold(b.net, &st.nick(b.net)))?;
    may_edit(b.net, me, !b.mode_line.is_empty(), &b.modes)
        .then(|| (b.net, b.name.clone(), b.topic_raw.clone()))
}

/// What to send as the topic: one line.
fn one_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\r', '\n', '\0'], " ")
}

/// Is (x, y) on the title's second line, where the topic is? The first line
/// stays plain title bar (double-click to maximise).
fn on_topic(title: &adw::WindowTitle, x: f64, y: f64) -> bool {
    title
        .pick(x, y, gtk::PickFlags::DEFAULT)
        .is_some_and(|w| w.has_css_class("subtitle"))
}

pub(super) fn wire(state: &Shared) {
    let title = state.borrow().w.title.clone();

    // Rights come and go with modes, so they are looked up when needed.
    title.set_has_tooltip(true);
    {
        let state = state.clone();
        title.connect_query_tooltip(move |_, _, _, _, tip| {
            let Ok(st) = state.try_borrow() else {
                return false;
            };
            let topic = st.cur().map_or("", |b| b.topic.as_str());
            let text = match (editable(&st).is_some(), topic.is_empty()) {
                (true, true) => "No topic. Click to set one".to_string(),
                (true, false) => format!("{topic}\n\nClick to change the topic"),
                (false, false) => topic.to_string(),
                (false, true) => return false,
            };
            tip.set_text(Some(&text));
            true
        });
    }

    let motion = gtk::EventControllerMotion::new();
    {
        let (state, title) = (state.clone(), title.clone());
        motion.connect_motion(move |_, x, y| {
            let Ok(st) = state.try_borrow() else {
                return;
            };
            let hand = on_topic(&title, x, y) && editable(&st).is_some();
            title.set_cursor_from_name(hand.then_some("pointer"));
        });
    }
    title.add_controller(motion);

    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .build();
    {
        let (state, title) = (state.clone(), title.clone());
        // On release: a drag that starts here still moves the window.
        click.connect_released(move |g, n, x, y| {
            if n != 1 || !on_topic(&title, x, y) {
                return;
            }
            let Some((net, chan, topic)) = editable(&state.borrow()) else {
                return;
            };
            g.set_state(gtk::EventSequenceState::Claimed);
            open(&state, &title, net, &chan, &topic);
        });
    }
    title.add_controller(click);
}

fn open(state: &Shared, title: &adw::WindowTitle, net: NetId, chan: &str, topic: &str) {
    let max = net_isupport(net).topiclen;
    let (window, entry) = {
        let st = state.borrow();
        (st.w.window.clone(), st.w.entry.clone())
    };

    let view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    let buf = view.buffer();
    buf.begin_irreversible_action();
    buf.set_text(topic);
    buf.end_irreversible_action();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .min_content_height(64)
        .max_content_height(200)
        .width_request((window.width() - 60).clamp(260, 520))
        .child(&view)
        .build();
    scroller.add_css_class("card");

    let heading = gtk::Label::builder()
        .label(format!("Topic of {chan}"))
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    heading.add_css_class("heading");
    let count = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    count.add_css_class("caption");
    let cancel = gtk::Button::with_label("Cancel");
    let save = gtk::Button::with_label("Save");
    save.add_css_class("suggested-action");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    buttons.append(&count);
    buttons.append(&cancel);
    buttons.append(&save);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    for set in [
        gtk::Box::set_margin_top,
        gtk::Box::set_margin_bottom,
        gtk::Box::set_margin_start,
        gtk::Box::set_margin_end,
    ] {
        set(&col, 6);
    }
    col.append(&heading);
    col.append(&scroller);
    col.append(&buttons);

    let pop = gtk::Popover::builder().child(&col).build();
    pop.set_parent(title);
    pop.connect_closed(move |p| {
        entry.grab_focus_without_selecting();
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });

    let text = |b: &gtk::TextBuffer| one_line(&b.text(&b.start_iter(), &b.end_iter(), true));
    let check = {
        let (count, save) = (count.clone(), save.clone());
        let had_topic = !topic.is_empty();
        move |b: &gtk::TextBuffer| {
            let len = text(b).len();
            let over = max > 0 && len > max;
            count.set_label(&match (max, over) {
                (0, _) => String::new(),
                (_, true) => format!("{} too long", len - max),
                (_, false) => format!("{len} / {max}"),
            });
            save.set_sensitive(!over);
            save.set_label(if len == 0 && had_topic {
                "Remove topic"
            } else {
                "Save"
            });
        }
    };
    check(&buf);
    buf.connect_changed(check);

    let submit: Rc<dyn Fn()> = {
        let (state, chan, before) = (state.clone(), chan.to_string(), topic.to_string());
        let (pop, save, buf) = (pop.downgrade(), save.downgrade(), buf.clone());
        Rc::new(move || {
            // Too long: stay open.
            if !save.upgrade().is_some_and(|s| s.is_sensitive()) {
                return;
            }
            let new = text(&buf);
            if new != before {
                send_to(
                    &state,
                    net,
                    ClientCommand::Raw(format!("TOPIC {chan} :{new}")),
                );
            }
            if let Some(p) = pop.upgrade() {
                p.popdown();
            }
        })
    };
    {
        let submit = submit.clone();
        save.connect_clicked(move |_| submit());
    }
    {
        let pop = pop.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(p) = pop.upgrade() {
                p.popdown();
            }
        });
    }
    // Enter saves; Escape closes (the popover's own). The formatting keys are
    // those of the input line.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, mods| {
        if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
            submit();
            return glib::Propagation::Stop;
        }
        if let Some(code) = super::input::format_code(key, mods) {
            buf.insert_at_cursor(code);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    view.add_controller(keys);

    // Once the click has finished, or it would dismiss the popover again.
    glib::idle_add_local_once(move || {
        pop.popup();
        view.grab_focus();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_edit() {
        let net = 911;
        let mut i = crate::irc::Isupport::default();
        i.apply(["PREFIX=(ohv)@%+"]);
        set_net_isupport(net, &i);
        assert!(may_edit(net, "@me", true, "+nt"));
        assert!(may_edit(net, "@me", false, ""));
        assert!(may_edit(net, "%me", true, "+nt"));
        assert!(!may_edit(net, "+me", true, "+nt"));
        assert!(!may_edit(net, "me", true, "+nt"));
        assert!(may_edit(net, "me", true, "+n"));
        // The modes haven't come yet.
        assert!(!may_edit(net, "me", false, ""));
    }

    #[test]
    fn topics_are_one_line() {
        assert_eq!(one_line("a\r\nb\nc\rQUIT"), "a b c QUIT");
        assert_eq!(one_line("\x02bold\x02 é"), "\x02bold\x02 é");
    }
}
