//! Channel Settings window: topic and channel modes, the member list with
//! user@host (fetched with WHO), the channel's auto-op list — fillable
//! straight from a member — and the ban list.
//!
//! Opening it asks the server for MODE, WHO and the ban list; the replies
//! are routed here (not printed) and the window refreshes itself as state
//! changes.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use super::window::{apply_config, send_to, strip_prefix, Engine, Shared};
use crate::config::AutoMode;
use crate::event::{ClientCommand, NetId};

/// Simple on/off channel modes shown as switches.
const FLAGS: &[(char, &str, &str)] = &[
    (
        'n',
        "No outside messages",
        "Only members can send to the channel (+n)",
    ),
    (
        't',
        "Topic lock",
        "Only operators can change the topic (+t)",
    ),
    ('i', "Invite only", "Users need an invite to join (+i)"),
    (
        'm',
        "Moderated",
        "Only voiced users and operators can speak (+m)",
    ),
    ('s', "Secret", "Hidden from /list and /whois (+s)"),
    ('p', "Private", "Hidden from /list (+p)"),
];

#[derive(Default)]
struct Pending {
    who: bool,
    bans: bool,
    modes: bool,
}

#[derive(Clone)]
pub(super) struct Handle {
    net: NetId,
    channel: String,
    pending: Rc<RefCell<Pending>>,
    bans: Rc<RefCell<Vec<(String, String)>>>,
    /// Bans being collected while the 367 replies arrive.
    incoming: Rc<RefCell<Vec<(String, String)>>>,
}

/// Route WHO / ban-list / mode replies for the open window. Returns true if
/// the reply was consumed (requested by the window, so not printed).
pub(super) fn on_numeric(state: &Shared, net: NetId, code: u16, text: &str) -> bool {
    let Some(h) = state.borrow().chan_dialog.clone() else {
        return false;
    };
    let chan = text.split_whitespace().next().unwrap_or("");
    if h.net != net || !chan.eq_ignore_ascii_case(&h.channel) {
        return false;
    }
    let mut p = h.pending.borrow_mut();
    match code {
        352 => p.who,
        315 => std::mem::take(&mut p.who),
        324 => std::mem::take(&mut p.modes),
        367 if p.bans => {
            let f: Vec<&str> = text.split_whitespace().collect();
            if let Some(mask) = f.get(1) {
                h.incoming
                    .borrow_mut()
                    .push((mask.to_string(), f.get(2).unwrap_or(&"").to_string()));
            }
            true
        }
        368 if p.bans => {
            p.bans = false;
            *h.bans.borrow_mut() = std::mem::take(&mut *h.incoming.borrow_mut());
            true
        }
        _ => false,
    }
}

fn raw(state: &Shared, net: NetId, line: String) {
    send_to(state, net, ClientCommand::Raw(line));
}

fn request(state: &Shared, h: &Handle, who: bool, bans: bool, modes: bool) {
    {
        let mut p = h.pending.borrow_mut();
        p.who |= who;
        p.bans |= bans;
        p.modes |= modes;
    }
    if modes {
        raw(state, h.net, format!("MODE {}", h.channel));
    }
    if who {
        raw(state, h.net, format!("WHO {}", h.channel));
    }
    if bans {
        h.incoming.borrow_mut().clear();
        raw(state, h.net, format!("MODE {} +b", h.channel));
    }
}

/// Member rows (prefixed nick, user@host) plus the auto-op entries they were tagged with.
type MembersView = (Vec<(String, String)>, Vec<AutoMode>);

/// Snapshot of what the window shows, read from the client state.
#[derive(Clone, PartialEq, Default)]
struct Snap {
    topic: String,
    mode_line: String,
    /// (prefixed nick, user@host)
    members: Vec<(String, String)>,
    auto: Vec<AutoMode>,
    bans: Vec<(String, String)>,
    i_am_op: bool,
}

fn snapshot(state: &Shared, h: &Handle) -> Option<Snap> {
    let st = state.borrow();
    let b = st.buffer(h.net, &h.channel)?;
    let ns = st.nets.get(&h.net);
    let me = st.nick(h.net).to_lowercase();
    let mut members: Vec<(String, String)> = b
        .users
        .iter()
        .map(|(k, v)| {
            (
                v.clone(),
                ns.and_then(|n| n.hosts.get(k)).cloned().unwrap_or_default(),
            )
        })
        .collect();
    let rank = |n: &str| "~&@%+".find(n.chars().next().unwrap_or(' ')).unwrap_or(9);
    members.sort_by_key(|(n, _)| (rank(n), strip_prefix(n).to_lowercase()));
    let i_am_op = b
        .users
        .get(&me)
        .is_some_and(|u| u.starts_with(['~', '&', '@', '%']));
    let auto = st
        .config
        .network(&st.net_name(h.net))
        .map(|n| {
            n.auto_modes
                .iter()
                .filter(|e| e.channel.trim().eq_ignore_ascii_case(&h.channel))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    Some(Snap {
        topic: b.topic.clone(),
        mode_line: if b.mode_line.is_empty() {
            b.modes.clone()
        } else {
            b.mode_line.clone()
        },
        members,
        auto,
        bans: h.bans.borrow().clone(),
        i_am_op,
    })
}

/// Parse "+ntkl key 50" into (flags, key, limit).
fn parse_mode_line(line: &str) -> (String, String, u32) {
    let mut w = line.split_whitespace();
    let flags: String = w
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    let (mut key, mut limit) = (String::new(), 0);
    for c in flags.chars() {
        match c {
            'k' => key = w.next().unwrap_or("").to_string(),
            'l' => limit = w.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            _ => {}
        }
    }
    (flags, key, limit)
}

/// The MODE change (e.g. "-k+il old 20") turning `current` (a 324 mode line)
/// into the wanted switches, key and limit; None if nothing changes.
fn mode_diff(
    current: &str,
    wanted: &[(char, bool)],
    new_key: &str,
    new_limit: u32,
) -> Option<String> {
    let (flags, key, limit) = parse_mode_line(current);
    let (mut plus, mut minus, mut pargs, mut margs) =
        (String::new(), String::new(), Vec::new(), Vec::new());
    for (c, on) in wanted {
        match (flags.contains(*c), *on) {
            (false, true) => plus.push(*c),
            (true, false) => minus.push(*c),
            _ => {}
        }
    }
    if new_key != key {
        if flags.contains('k') {
            minus.push('k');
            // Servers want the key to remove it; "*" works when it's hidden.
            margs.push(if key.is_empty() {
                "*".to_string()
            } else {
                key.clone()
            });
        }
        if !new_key.is_empty() {
            plus.push('k');
            pargs.push(new_key.to_string());
        }
    }
    if new_limit != limit {
        if new_limit == 0 {
            minus.push('l');
        } else {
            plus.push('l');
            pargs.push(new_limit.to_string());
        }
    }
    if plus.is_empty() && minus.is_empty() {
        return None;
    }
    let mut m = String::new();
    if !minus.is_empty() {
        m.push('-');
        m.push_str(&minus);
    }
    if !plus.is_empty() {
        m.push('+');
        m.push_str(&plus);
    }
    let args: Vec<String> = margs.into_iter().chain(pargs).collect();
    Some(format!("{m} {}", args.join(" ")).trim_end().to_string())
}

/// Edit this channel's auto-op entries in the config and apply it.
fn edit_auto(state: &Shared, engine: &Engine, h: &Handle, f: impl FnOnce(&mut Vec<AutoMode>)) {
    let mut cfg = state.borrow().config.clone();
    let name = state.borrow().net_name(h.net);
    let Some(n) = cfg.network_mut(&name) else {
        super::window::toast(state, "Auto-op lists need a configured network");
        return;
    };
    f(&mut n.auto_modes);
    apply_config(state, engine, cfg);
}

fn add_auto(state: &Shared, engine: &Engine, h: &Handle, mask: &str, mode: &str) {
    let mask = mask.trim().to_string();
    if mask.is_empty() {
        return;
    }
    let chan = h.channel.clone();
    edit_auto(state, engine, h, |v| {
        v.retain(|e| {
            !(e.channel.eq_ignore_ascii_case(&chan) && e.mask.eq_ignore_ascii_case(&mask))
        });
        v.push(AutoMode {
            channel: chan.clone(),
            mask: mask.clone(),
            mode: mode.to_string(),
        });
    });
    super::window::toast(state, &format!("Auto +{mode} for {mask} in {}", h.channel));
}

fn host_mask(userhost: &str) -> Option<String> {
    userhost
        .split_once('@')
        .map(|(_, host)| format!("*!*@{host}"))
}

fn mode_name(m: &str) -> &'static str {
    match m {
        "o" => "operator",
        "h" => "half-op",
        _ => "voice",
    }
}

pub(super) fn open(state: &Shared, engine: &Engine, net: NetId, channel: &str, page: Option<&str>) {
    if let Some(old) = state.borrow_mut().chan_dialog.take() {
        drop(old);
    }
    let channel = state
        .borrow()
        .buffer(net, channel)
        .map(|b| b.name.clone())
        .unwrap_or_else(|| channel.to_string());
    let h = Handle {
        net,
        channel: channel.clone(),
        pending: Default::default(),
        bans: Default::default(),
        incoming: Default::default(),
    };
    state.borrow_mut().chan_dialog = Some(h.clone());
    request(state, &h, true, true, true);

    let dialog = adw::PreferencesDialog::new();
    dialog.set_title(&format!("{channel} — Channel Settings"));
    dialog.set_search_enabled(true);
    dialog.set_content_width(620);
    dialog.set_content_height(640);

    // ---------------- Channel page: topic + modes ----------------
    let page_chan = adw::PreferencesPage::builder()
        .name("channel")
        .title("Channel")
        .icon_name("emblem-system-symbolic")
        .build();
    let topic_group = adw::PreferencesGroup::builder().title("Topic").build();
    let topic_row = adw::EntryRow::builder()
        .title("Topic")
        .show_apply_button(true)
        .build();
    topic_group.add(&topic_row);
    {
        let (state, h) = (state.clone(), h.clone());
        topic_row.connect_apply(move |r| {
            raw(&state, h.net, format!("TOPIC {} :{}", h.channel, r.text()))
        });
    }
    page_chan.add(&topic_group);

    let modes_group = adw::PreferencesGroup::builder()
        .title("Modes")
        .description("Changes are sent when you press Apply")
        .build();
    let switches: Vec<(char, adw::SwitchRow)> = FLAGS
        .iter()
        .map(|(c, t, d)| {
            let r = adw::SwitchRow::builder().title(*t).subtitle(*d).build();
            modes_group.add(&r);
            (*c, r)
        })
        .collect();
    let key_row = adw::PasswordEntryRow::builder()
        .title("Channel key (+k) — empty for none")
        .build();
    modes_group.add(&key_row);
    let limit_row = adw::SpinRow::with_range(0.0, 100000.0, 1.0);
    limit_row.set_title("User limit (+l)");
    limit_row.set_subtitle("0 = no limit");
    modes_group.add(&limit_row);
    let apply_btn = gtk::Button::builder()
        .label("Apply")
        .valign(gtk::Align::Center)
        .build();
    apply_btn.add_css_class("suggested-action");
    let reload_btn = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Refresh from server")
        .valign(gtk::Align::Center)
        .build();
    reload_btn.add_css_class("flat");
    let hb = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    hb.append(&reload_btn);
    hb.append(&apply_btn);
    modes_group.set_header_suffix(Some(&hb));
    page_chan.add(&modes_group);
    let op_note = adw::PreferencesGroup::builder()
        .description(
            "You are not a channel operator here — the server will refuse mode and topic changes.",
        )
        .build();
    page_chan.add(&op_note);
    {
        let (state, h) = (state.clone(), h.clone());
        reload_btn.connect_clicked(move |_| request(&state, &h, true, true, true));
    }
    {
        let (state, h) = (state.clone(), h.clone());
        let switches = switches.clone();
        let (key_row, limit_row) = (key_row.clone(), limit_row.clone());
        apply_btn.connect_clicked(move |_| {
            let Some(snap) = snapshot(&state, &h) else {
                return;
            };
            let wanted: Vec<(char, bool)> =
                switches.iter().map(|(c, r)| (*c, r.is_active())).collect();
            let Some(change) = mode_diff(
                &snap.mode_line,
                &wanted,
                key_row.text().trim(),
                limit_row.value() as u32,
            ) else {
                super::window::toast(&state, "No mode changes");
                return;
            };
            raw(&state, h.net, format!("MODE {} {change}", h.channel));
            request(&state, &h, false, false, true);
        });
    }

    // ---------------- Members page ----------------
    let page_members = adw::PreferencesPage::builder()
        .name("members")
        .title("Members")
        .icon_name("system-users-symbolic")
        .build();
    // ---------------- Auto-op page ----------------
    let page_auto = adw::PreferencesPage::builder()
        .name("autoop")
        .title("Auto-op")
        .icon_name("starred-symbolic")
        .build();
    let add_group = adw::PreferencesGroup::builder()
        .title("Add Entry")
        .description("A nick (wildcards allowed, e.g. alice*) or a full mask like *!*@host.example. Members can also be added from the Members page.")
        .build();
    let mask_row = adw::EntryRow::builder().title("Nick or mask").build();
    let mode_row = adw::ComboRow::builder()
        .title("Give")
        .model(&gtk::StringList::new(&[
            "Operator (+o)",
            "Half-op (+h)",
            "Voice (+v)",
        ]))
        .build();
    let add_btn = gtk::Button::builder()
        .label("Add")
        .valign(gtk::Align::Center)
        .build();
    add_btn.add_css_class("suggested-action");
    add_group.set_header_suffix(Some(&add_btn));
    add_group.add(&mask_row);
    add_group.add(&mode_row);
    page_auto.add(&add_group);
    {
        let (state, engine, h) = (state.clone(), engine.clone(), h.clone());
        let (mask_row, mode_row) = (mask_row.clone(), mode_row.clone());
        let entry = mask_row.clone();
        let add = Rc::new(move || {
            let m = ["o", "h", "v"][mode_row.selected().min(2) as usize];
            add_auto(&state, &engine, &h, &mask_row.text(), m);
            mask_row.set_text("");
        });
        let a = add.clone();
        add_btn.connect_clicked(move |_| a());
        entry.connect_entry_activated(move |_| add());
    }

    // ---------------- Bans page ----------------
    let page_bans = adw::PreferencesPage::builder()
        .name("bans")
        .title("Bans")
        .icon_name("action-unavailable-symbolic")
        .build();
    let ban_add = adw::PreferencesGroup::builder().title("Add Ban").build();
    let ban_row = adw::EntryRow::builder()
        .title("Mask, e.g. *!*@host.example")
        .show_apply_button(true)
        .build();
    ban_add.add(&ban_row);
    page_bans.add(&ban_add);
    {
        let (state, h) = (state.clone(), h.clone());
        ban_row.connect_apply(move |r| {
            let m = r.text().trim().to_string();
            if !m.is_empty() {
                raw(&state, h.net, format!("MODE {} +b {m}", h.channel));
                r.set_text("");
                let (state, h) = (state.clone(), h.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                    request(&state, &h, false, true, false)
                });
            }
        });
    }

    dialog.add(&page_chan);
    dialog.add(&page_members);
    dialog.add(&page_auto);
    dialog.add(&page_bans);
    if let Some(p) = page {
        let p = match p.to_lowercase().as_str() {
            "members" | "users" | "nicks" => "members",
            "autoop" | "auto-op" | "aop" | "auto" => "autoop",
            "bans" | "ban" => "bans",
            _ => "channel",
        };
        dialog.set_visible_page_name(p);
    }

    // ---------------- Refresh ----------------
    // Dynamic groups are rebuilt whenever their part of the snapshot changes.
    let members_group: Rc<RefCell<Option<adw::PreferencesGroup>>> = Default::default();
    let auto_group: Rc<RefCell<Option<adw::PreferencesGroup>>> = Default::default();
    let bans_group: Rc<RefCell<Option<adw::PreferencesGroup>>> = Default::default();
    let last: Rc<RefCell<Option<Snap>>> = Default::default();
    // What the Members page currently shows (it may lag while hidden).
    let members_shown: Rc<RefCell<Option<MembersView>>> = Default::default();

    let refresh = {
        let (state, engine, h) = (state.clone(), engine.clone(), h.clone());
        let weak_dialog = dialog.downgrade();
        move || -> bool {
            let Some(dialog) = weak_dialog.upgrade() else {
                return false;
            };
            let Some(snap) = snapshot(&state, &h) else {
                return true;
            };
            let prev = last.borrow().clone().unwrap_or_default();
            let first = last.borrow().is_none();
            let members_visible = dialog.visible_page_name().as_deref() == Some("members");
            let members_stale =
                members_shown.borrow().as_ref() != Some(&(snap.members.clone(), snap.auto.clone()));
            if !first && prev == snap && !(members_visible && members_stale) {
                return true;
            }

            if first || prev.topic != snap.topic {
                topic_row.set_text(&snap.topic);
            }
            if first || prev.mode_line != snap.mode_line {
                let (flags, key, limit) = parse_mode_line(&snap.mode_line);
                for (c, r) in &switches {
                    r.set_active(flags.contains(*c));
                }
                key_row.set_text(&key);
                key_row.set_title(if flags.contains('k') && key.is_empty() {
                    "Channel key (+k) — set, but hidden by the server"
                } else {
                    "Channel key (+k) — empty for none"
                });
                limit_row.set_value(limit as f64);
            }
            op_note.set_visible(!snap.i_am_op);

            // Members (only while visible: big channels change constantly).
            let shown_now = (snap.members.clone(), snap.auto.clone());
            let stale = members_shown.borrow().as_ref() != Some(&shown_now);
            if stale && (members_visible || members_shown.borrow().is_none()) {
                *members_shown.borrow_mut() = Some(shown_now);
                if let Some(g) = members_group.borrow_mut().take() {
                    page_members.remove(&g);
                }
                let g = adw::PreferencesGroup::builder()
                    .title(format!("{} members", snap.members.len()))
                    .description("Hostnames come from WHO; use ⋯ to add someone to this channel's auto-op list")
                    .build();
                let netcfg = state
                    .borrow()
                    .config
                    .network(&state.borrow().net_name(h.net))
                    .cloned();
                for (pnick, uh) in &snap.members {
                    let nick = strip_prefix(pnick).to_string();
                    let full = format!("{nick}!{uh}");
                    let auto = netcfg.as_ref().and_then(|n| {
                        zchat::automation::auto_mode_for(n, &h.channel, &nick, &full)
                    });
                    let row = adw::ActionRow::builder()
                        .title(glib::markup_escape_text(pnick).to_string())
                        .subtitle(if uh.is_empty() {
                            "fetching host…".to_string()
                        } else {
                            glib::markup_escape_text(uh).to_string()
                        })
                        .build();
                    if let Some(m) = auto {
                        let tag = gtk::Label::new(Some(&format!("auto +{m}")));
                        tag.add_css_class("dim-label");
                        tag.add_css_class("caption");
                        row.add_suffix(&tag);
                    }
                    row.add_suffix(&member_menu(&state, &engine, &h, &nick, uh));
                    g.add(&row);
                }
                page_members.add(&g);
                *members_group.borrow_mut() = Some(g);
            }

            // Auto-op list
            if first || prev.auto != snap.auto {
                if let Some(g) = auto_group.borrow_mut().take() {
                    page_auto.remove(&g);
                }
                let g = adw::PreferencesGroup::builder()
                    .title(format!(
                        "Auto-op List for {}",
                        glib::markup_escape_text(&h.channel)
                    ))
                    .description(if snap.auto.is_empty() {
                        "Empty — matching users get their mode when they join."
                    } else {
                        "Matching users get their mode when they join (if you are an operator)."
                    })
                    .build();
                for e in &snap.auto {
                    let row = adw::ActionRow::builder()
                        .title(glib::markup_escape_text(&e.mask).to_string())
                        .subtitle(format!("+{} — {}", e.mode, mode_name(&e.mode)))
                        .build();
                    let del = gtk::Button::builder()
                        .icon_name("user-trash-symbolic")
                        .tooltip_text("Remove")
                        .valign(gtk::Align::Center)
                        .build();
                    del.add_css_class("flat");
                    let (state, engine, h, mask) =
                        (state.clone(), engine.clone(), h.clone(), e.mask.clone());
                    del.connect_clicked(move |_| {
                        let chan = h.channel.clone();
                        let mask = mask.clone();
                        edit_auto(&state, &engine, &h, |v| {
                            v.retain(|e| {
                                !(e.channel.eq_ignore_ascii_case(&chan)
                                    && e.mask.eq_ignore_ascii_case(&mask))
                            })
                        });
                    });
                    row.add_suffix(&del);
                    g.add(&row);
                }
                page_auto.add(&g);
                *auto_group.borrow_mut() = Some(g);
            }

            // Bans
            if first || prev.bans != snap.bans {
                if let Some(g) = bans_group.borrow_mut().take() {
                    page_bans.remove(&g);
                }
                let g = adw::PreferencesGroup::builder()
                    .title(format!("Ban List ({})", snap.bans.len()))
                    .build();
                for (mask, by) in &snap.bans {
                    let row = adw::ActionRow::builder()
                        .title(glib::markup_escape_text(mask).to_string())
                        .subtitle(if by.is_empty() {
                            String::new()
                        } else {
                            format!("set by {}", glib::markup_escape_text(by))
                        })
                        .build();
                    let del = gtk::Button::builder()
                        .icon_name("user-trash-symbolic")
                        .tooltip_text("Unban")
                        .valign(gtk::Align::Center)
                        .build();
                    del.add_css_class("flat");
                    let (state, h, mask) = (state.clone(), h.clone(), mask.clone());
                    del.connect_clicked(move |_| {
                        raw(&state, h.net, format!("MODE {} -b {mask}", h.channel));
                        let (state, h) = (state.clone(), h.clone());
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(700),
                            move || request(&state, &h, false, true, false),
                        );
                    });
                    row.add_suffix(&del);
                    g.add(&row);
                }
                page_bans.add(&g);
                *bans_group.borrow_mut() = Some(g);
            }
            *last.borrow_mut() = Some(snap);
            true
        }
    };
    refresh();
    glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
        if refresh() {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    });
    {
        let state = state.clone();
        dialog.connect_closed(move |_| {
            let mut st = state.borrow_mut();
            if st
                .chan_dialog
                .as_ref()
                .is_some_and(|d| Rc::ptr_eq(&d.pending, &h.pending))
            {
                st.chan_dialog = None;
            }
        });
    }
    let window = state.borrow().w.window.clone();
    dialog.present(Some(&window));
}

/// "⋯" button on a member row: auto-op by nick or host, plus direct actions.
fn member_menu(
    state: &Shared,
    engine: &Engine,
    h: &Handle,
    nick: &str,
    userhost: &str,
) -> gtk::MenuButton {
    let btn = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text("Add to auto-op / actions")
        .build();
    btn.add_css_class("flat");
    let pop = gtk::Popover::new();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
    col.set_margin_top(6);
    col.set_margin_bottom(6);
    col.set_margin_start(6);
    col.set_margin_end(6);
    let heading = |t: &str| {
        let l = gtk::Label::builder().label(t).xalign(0.0).build();
        l.add_css_class("heading");
        l.set_margin_top(4);
        l
    };
    let item = |label: &str, f: Box<dyn Fn()>| {
        let b = gtk::Button::builder().label(label).build();
        b.add_css_class("flat");
        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
            l.set_xalign(0.0);
        }
        let pop = pop.clone();
        b.connect_clicked(move |_| {
            pop.popdown();
            f();
        });
        b
    };
    let hostmask = host_mask(userhost);
    col.append(&heading(&format!("Auto-mode for nick “{nick}”")));
    for (m, l) in [("o", "Auto-op"), ("h", "Auto-half-op"), ("v", "Auto-voice")] {
        let (state, engine, h, nick) = (state.clone(), engine.clone(), h.clone(), nick.to_string());
        col.append(&item(
            l,
            Box::new(move || add_auto(&state, &engine, &h, &nick, m)),
        ));
    }
    if let Some(hm) = &hostmask {
        col.append(&heading(&format!("Auto-mode for host {hm}")));
        for (m, l) in [("o", "Auto-op"), ("h", "Auto-half-op"), ("v", "Auto-voice")] {
            let (state, engine, h, hm) = (state.clone(), engine.clone(), h.clone(), hm.clone());
            col.append(&item(
                l,
                Box::new(move || add_auto(&state, &engine, &h, &hm, m)),
            ));
        }
        let full = format!("{nick}!{userhost}");
        let (state, engine, h) = (state.clone(), engine.clone(), h.clone());
        col.append(&item(
            &format!("Auto-op exact {full}"),
            Box::new(move || add_auto(&state, &engine, &h, &full, "o")),
        ));
    }
    col.append(&heading("Now"));
    let acts: Vec<(&str, String)> = vec![
        ("Op", format!("MODE {} +o {nick}", h.channel)),
        ("Deop", format!("MODE {} -o {nick}", h.channel)),
        ("Voice", format!("MODE {} +v {nick}", h.channel)),
        ("Devoice", format!("MODE {} -v {nick}", h.channel)),
        ("Kick", format!("KICK {} {nick}", h.channel)),
    ];
    for (l, line) in acts {
        let (state, net) = (state.clone(), h.net);
        col.append(&item(l, Box::new(move || raw(&state, net, line.clone()))));
    }
    if let Some(hm) = hostmask {
        let (state, h2) = (state.clone(), h.clone());
        col.append(&item(
            &format!("Ban {hm}"),
            Box::new(move || {
                raw(&state, h2.net, format!("MODE {} +b {hm}", h2.channel));
                let (state, h2) = (state.clone(), h2.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                    request(&state, &h2, false, true, false)
                });
            }),
        ));
    }
    pop.set_child(Some(&col));
    btn.set_popover(Some(&pop));
    btn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_line() {
        assert_eq!(
            parse_mode_line("+ntkl secret 50"),
            ("ntkl".into(), "secret".into(), 50)
        );
        assert_eq!(parse_mode_line("+lnt 5"), ("lnt".into(), String::new(), 5));
        assert_eq!(parse_mode_line(""), (String::new(), String::new(), 0));
        assert_eq!(
            host_mask("~al@host.example").as_deref(),
            Some("*!*@host.example")
        );
    }

    #[test]
    fn diffs() {
        let off = |c| (c, false);
        let on = |c| (c, true);
        // Nothing changed.
        assert_eq!(mode_diff("+nt", &[on('n'), on('t'), off('i')], "", 0), None);
        // Toggle flags.
        assert_eq!(
            mode_diff("+nt", &[on('n'), off('t'), on('i')], "", 0).as_deref(),
            Some("-t+i")
        );
        // Set a key and a limit.
        assert_eq!(
            mode_diff("+n", &[on('n')], "pw", 20).as_deref(),
            Some("+kl pw 20")
        );
        // Change the key: remove old, add new; drop the limit.
        assert_eq!(
            mode_diff("+nkl old 5", &[on('n')], "new", 0).as_deref(),
            Some("-kl+k old new")
        );
        // A key the server hides shows as an empty field: empty = unchanged.
        assert_eq!(mode_diff("+k", &[], "", 0), None);
        assert_eq!(mode_diff("+k", &[], "pw", 0).as_deref(), Some("-k+k * pw"));
        // Unchanged limit/key are left alone.
        assert_eq!(
            mode_diff("+ntl 50", &[on('n'), on('t'), on('m')], "", 50).as_deref(),
            Some("+m")
        );
    }
}
