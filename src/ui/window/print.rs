//! Printing lines into buffers.

use gtk::{gdk, glib};

use crate::event::NetId;
use crate::format;
use crate::interface::NotifyLevel;
use crate::ui::theme::{self, nick_color_index};

use super::*;

pub(in crate::ui) enum Part<'a> {
    /// Literal text with a static tag ("" = untagged). Not formatted.
    T(&'a str, &'a str),
    /// A nick: colored (if enabled), prefixed/truncated per settings.
    Nick(&'a str),
    /// Message body: mIRC formatting + clickable links, plus an extra tag.
    Body(&'a str, &'a str),
    /// End of the nick column (a tab when nicks are aligned, else a space).
    Tab,
}

/// Append a line to buffer `buffer` of `net` (created as query/channel if missing).
/// Lines are laid out as `time ⇥ nick-column ⇥ message`; parts before
/// [`Part::Tab`] go in the right-aligned nick column.
pub(in crate::ui) fn print(
    state: &Shared,
    net: NetId,
    buffer: &str,
    parts: &[Part],
    highlight: bool,
) {
    print_ex(state, net, buffer, parts, highlight, None);
}

/// Insert a line break at `iter`. If the line it ends is hidden by the smart
/// filter, the break is hidden with it, so the line takes no space at all.
pub(in crate::ui) fn newline(text: &gtk::TextBuffer, iter: &mut gtk::TextIter) {
    let offset = iter.offset();
    text.insert(iter, "\n");
    if offset == 0 {
        return;
    }
    let prev = text.iter_at_offset(offset - 1);
    let tags: Vec<gtk::TextTag> = prev
        .tags()
        .into_iter()
        .filter(|t| {
            t.name()
                .is_some_and(|n| n == "filtered" || n.starts_with("sf:"))
        })
        .collect();
    if !tags.is_empty() {
        let start = text.iter_at_offset(offset);
        for t in &tags {
            text.apply_tag(t, &start, iter);
        }
    }
}

/// [`print`], optionally hiding the line with the smart filter: `hide` is
/// `Some(nick)` for a join/part/quit/nick line of someone who hasn't spoken
/// recently (`Some("")`: hidden for good, e.g. a part). Hidden lines count
/// as no activity; a hidden join is revealed if the nick speaks.
fn print_ex(
    state: &Shared,
    net: NetId,
    buffer: &str,
    parts: &[Part],
    highlight: bool,
    hide: Option<&str>,
) {
    let k = bkey(net, buffer);
    {
        // Re-attached: this buffer was kept; skip what is already on screen.
        let mut st = state.borrow_mut();
        let replay = st.replay_ts;
        if let Some(ts) = replay {
            let skip = match st.buffers.get_mut(&k) {
                Some(b) => b.wm.replay_seen(ts),
                None => st.closed_queries.get(&k).is_some_and(|c| ts <= c.upto),
            };
            if skip {
                return;
            }
        }
    }
    if !state.borrow().buffers.contains_key(&k) {
        let kind = if buffer == STATUS {
            BufKind::Status
        } else if is_chan(net, buffer) {
            BufKind::Channel
        } else {
            BufKind::Query
        };
        ensure_buffer(state, net, buffer, kind);
    }
    // Joins/parts/mode lines etc. are "low" activity in the hotlist.
    let low_only = matches!(parts.first(), Some(Part::T(_, "event" | "sys")));
    let mut plain = String::new();
    // Replayed into a kept buffer: new to this client, so it is logged.
    let gap_line;
    {
        let mut st = state.borrow_mut();
        let level = crate::ui::activity::level(&st, net, buffer);
        let window_active = st.w.window.is_active() && st.w.window.is_visible();
        let replay_ts = st.replay_ts;
        let live_ts = st.live_ts;
        let is_current = st.current == k;
        let colors = theme::colors();
        let adj = st.w.scroller.vadjustment();
        let follow = st.w.follow.clone();
        let following = follow.get();
        let view = st.w.view.clone();
        let State {
            buffers, config, ..
        } = &mut *st;
        let a = &config.appearance;
        let iface = &config.interface;
        let Some(b) = buffers.get_mut(&k) else {
            return;
        };
        let at_bottom = following || adj.value() + adj.page_size() >= adj.upper() - 4.0;
        let aligned = a.align_nicks;
        // Replayed lines are history, except those a kept buffer missed
        // while detached (re-attach).
        let unseen = !(is_current && window_active) && (replay_ts.is_none() || b.wm.reconcile);

        let text = b.text.clone();
        let now = match replay_ts {
            Some(ts) => glib::DateTime::from_unix_local(ts).ok(),
            None => glib::DateTime::now_local().ok(),
        };

        // Day separator.
        if a.show_day_separators {
            let day = now
                .as_ref()
                .and_then(|d| d.format("%Y-%m-%d").ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            if !b.last_day.is_empty() && b.last_day != day {
                let label = now
                    .as_ref()
                    .and_then(|d| d.format("%A, %e %B %Y").ok())
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let mut iter = text.end_iter();
                newline(&text, &mut iter);
                text.insert_with_tags_by_name(
                    &mut iter,
                    &format!("──────  {}  ──────", label.trim()),
                    &["daysep"],
                );
            }
            b.last_day = day;
        }

        let mut iter = text.end_iter();
        if text.char_count() > 0 {
            newline(&text, &mut iter);
        }
        let line_start = text.create_mark(None, &iter, true);

        if a.show_timestamps {
            let ts = now
                .as_ref()
                .and_then(|d| d.format(&a.timestamp_format).ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            if !ts.is_empty() {
                text.insert_with_tags_by_name(&mut iter, &ts, &["ts"]);
                plain.push_str(&ts);
                plain.push(' ');
            }
        }
        if aligned {
            text.insert(&mut iter, "\t");
        } else if a.show_timestamps {
            text.insert(&mut iter, " ");
        }
        // Lines without an explicit nick column get an empty one.
        if aligned && !parts.iter().any(|p| matches!(p, Part::Tab)) {
            text.insert(&mut iter, "\t");
        }

        for part in parts {
            match part {
                Part::Tab => {
                    text.insert(&mut iter, if aligned { "\t" } else { " " });
                    plain.push(' ');
                }
                Part::T(s, tag) => {
                    plain.push_str(s);
                    if tag.is_empty() {
                        text.insert(&mut iter, s);
                    } else {
                        text.insert_with_tags_by_name(&mut iter, s, &[tag]);
                    }
                }
                Part::Nick(n) => {
                    // Only the highest prefix ("@+bob" → "@bob"), as in the
                    // member list.
                    let mut shown = match b.users.get(&fold(net, n)) {
                        Some(e) if a.show_nick_prefix_in_messages => {
                            let top = member_prefix(net, e).chars().next();
                            top.map_or_else(|| n.to_string(), |c| format!("{c}{n}"))
                        }
                        _ => n.to_string(),
                    };
                    let max = if aligned {
                        a.nick_column_width.max(4) as usize
                    } else {
                        a.nick_max_width as usize
                    };
                    if max > 0 && shown.chars().count() > max {
                        shown = shown.chars().take(max - 1).collect::<String>() + "…";
                    }
                    if !aligned {
                        shown = format!("<{shown}>");
                    }
                    plain.push_str(&shown);
                    let nick_ref = lazy_tag(&text, &format!("who:{}", fold(net, n)), |_| {});
                    if a.colored_nicks && !colors.nicks.is_empty() {
                        let idx = nick_color_index(n, colors.nicks.len());
                        let col = colors.nicks[idx].clone();
                        let tag = lazy_tag(&text, &format!("nick{idx}"), |t| {
                            set_fg(t, &col);
                            t.set_weight(700);
                        });
                        text.insert_with_tags(&mut iter, &shown, &[&tag, &nick_ref]);
                    } else {
                        let bold = text.tag_table().lookup("b").expect("b tag");
                        text.insert_with_tags(&mut iter, &shown, &[&bold, &nick_ref]);
                    }
                }
                Part::Body(s, extra) => {
                    insert_formatted(&text, &mut iter, s, extra, a, iface.emoji_size_percent);
                    // Own messages to services: no passwords in the log.
                    let masked = (*extra == "self")
                        .then(|| crate::automation::mask_secrets(buffer, s))
                        .flatten();
                    plain.push_str(&format::strip(masked.as_deref().unwrap_or(s)));
                }
            }
        }

        let start = text.iter_at_mark(&line_start);
        let end = text.end_iter();
        if highlight {
            text.apply_tag_by_name("highlight", &start, &end);
        }
        if let Some(nick) = hide {
            let filtered = lazy_tag(&text, "filtered", |t| t.set_invisible(true));
            text.apply_tag(&filtered, &start, &end);
            if !nick.is_empty() {
                let unmask = lazy_tag(&text, &format!("sf:{}", fold(net, nick)), |_| {});
                text.apply_tag(&unmask, &start, &end);
            }
        }
        text.delete_mark(&line_start);

        // Trim in batches: let the buffer grow 10% past the limit, then cut
        // back to it, instead of deleting a line (and re-laying out the
        // top) for every new one.
        let max = a.max_scrollback_lines.max(100);
        if text.line_count() > max + (max / 10).max(50) {
            let mut start = text.start_iter();
            if let Some(mut cut) = text.iter_at_line(text.line_count() - max) {
                text.delete(&mut start, &mut cut);
            }
            // Links, nicks and colors each have a tag; drop those whose
            // lines have scrolled away so the table doesn't grow forever.
            if text.tag_table().size() > b.tag_limit {
                let left = prune_tags(&text);
                b.tag_limit = (left * 2).max(1000);
            }
        }

        text.move_mark(&b.end_mark, &text.end_iter());
        if let Some(ts) = replay_ts.or(live_ts) {
            b.wm.note(ts);
        }
        gap_line = replay_ts.is_some() && b.wm.reconcile;
        if is_current && at_bottom {
            // At the end when the line came: keep following it (also heals a
            // `follow` cleared by a scroll that never moved the view).
            follow.set(true);
            view.scroll_to_mark(&b.end_mark, 0.0, true, 0.0, 1.0);
        }
        if unseen && hide.is_none() && level != NotifyLevel::Mute {
            let counts_as_low = low_only || level == NotifyLevel::Highlights;
            if highlight {
                b.highlights += 1;
            }
            if b.kind != BufKind::Status && !is_current {
                if counts_as_low && !highlight {
                    b.low += 1;
                } else {
                    b.unread += 1;
                }
            }
            if !is_current || highlight {
                update_badge(b);
            }
        }
    }
    {
        let mut st = state.borrow_mut();
        let network = st.net_name(net);
        let name = st
            .buffers
            .get(&k)
            .map(|b| b.name.clone())
            .unwrap_or_default();
        if (st.replay_ts.is_none() || gap_line)
            && (net == GLOBAL || st.config.logging_enabled_for(&network))
        {
            st.logger.log(&network, &name, &plain);
        }
    }
    // Links in what someone said (not topics, events or status lines).
    if parts.iter().any(|p| matches!(p, Part::Nick(_))) {
        for p in parts {
            if let Part::Body(s, _) = p {
                crate::ui::preview::offer(state, net, buffer, s);
            }
        }
    }
    crate::ui::layout::schedule(state);
    update_tray(state);
}

/// Pictographic characters that get the "emoji" (larger) tag.
fn is_emoji(c: char) -> bool {
    matches!(c as u32,
        0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2300..=0x23FF | 0x1FC00..=0x1FFFF)
}

/// Joiners, variation selectors, keycaps and tag characters continue an emoji.
fn is_emoji_glue(c: char) -> bool {
    matches!(
        c as u32,
        0x200D | 0xFE0E | 0xFE0F | 0x20E3 | 0xE0020..=0xE007F
    )
}

/// Split `s` into (text, is_emoji) runs.
fn emoji_runs(s: &str) -> Vec<(&str, bool)> {
    let mut out: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    let mut cur: Option<bool> = None;
    for (i, c) in s.char_indices() {
        let e = if is_emoji_glue(c) {
            cur.unwrap_or(false)
        } else {
            is_emoji(c)
        };
        match cur {
            Some(prev) if prev != e => {
                out.push((&s[start..i], prev));
                start = i;
            }
            _ => {}
        }
        cur = Some(e);
    }
    if let Some(e) = cur {
        out.push((&s[start..], e));
    }
    out
}

fn insert_formatted(
    text: &gtk::TextBuffer,
    iter: &mut gtk::TextIter,
    s: &str,
    extra: &str,
    a: &crate::config::Appearance,
    emoji_percent: u32,
) {
    let table = text.tag_table();
    let colors = theme::colors();
    for span in format::parse(s) {
        let mut tags: Vec<gtk::TextTag> = Vec::new();
        if !extra.is_empty() {
            if let Some(t) = table.lookup(extra) {
                tags.push(t);
            }
        }
        if a.render_mirc_formatting {
            let st = &span.style;
            for (on, name) in [
                (st.bold, "b"),
                (st.italic, "i"),
                (st.underline, "u"),
                (st.strike, "s"),
                (st.monospace, "m"),
                (st.reverse, "rev"),
            ] {
                if on {
                    if let Some(t) = table.lookup(name) {
                        tags.push(t);
                    }
                }
            }
            if let Some(css) = st.fg.and_then(|c| format::color_css(c, &colors.mirc)) {
                tags.push(lazy_tag(text, &format!("fg:{css}"), |t| {
                    t.set_foreground(Some(&css))
                }));
            }
            if let Some(css) = st.bg.and_then(|c| format::color_css(c, &colors.mirc)) {
                tags.push(lazy_tag(text, &format!("bg:{css}"), |t| {
                    t.set_background(Some(&css))
                }));
            }
        }
        if span.url.is_some() {
            let link = colors.link.clone();
            // One tag for all links; the link is the tagged text (url_at).
            tags.push(lazy_tag(text, "url", |t| {
                set_fg(t, &link);
                t.set_underline(gtk::pango::Underline::Single);
            }));
        }
        let refs: Vec<&gtk::TextTag> = tags.iter().collect();
        if emoji_percent == 100 || span.url.is_some() {
            text.insert_with_tags(iter, &span.text, &refs);
            continue;
        }
        for (run, emoji) in emoji_runs(&span.text) {
            if emoji {
                let e = lazy_tag(text, "emoji", |t| {
                    t.set_scale(f64::from(emoji_percent) / 100.0)
                });
                let mut with = refs.clone();
                with.push(&e);
                text.insert_with_tags(iter, run, &with);
            } else {
                text.insert_with_tags(iter, run, &refs);
            }
        }
    }
}

pub(in crate::ui) fn sys(state: &Shared, net: NetId, buffer: &str, text: &str) {
    print(
        state,
        net,
        buffer,
        &[Part::T("•", "sys"), Part::Tab, Part::T(text, "sys")],
        false,
    );
}

pub(in crate::ui) fn sys_err(state: &Shared, net: NetId, buffer: &str, text: &str) {
    print(
        state,
        net,
        buffer,
        &[Part::T("!", "err"), Part::Tab, Part::T(text, "err")],
        false,
    );
}

pub(in crate::ui) fn ev_line(state: &Shared, net: NetId, buffer: &str, glyph: &str, text: &str) {
    ev_line_ex(state, net, buffer, glyph, text, None);
}

pub(in crate::ui) fn ev_line_ex(
    state: &Shared,
    net: NetId,
    buffer: &str,
    glyph: &str,
    text: &str,
    hide: Option<&str>,
) {
    print_ex(
        state,
        net,
        buffer,
        &[Part::T(glyph, "event"), Part::Tab, Part::T(text, "event")],
        false,
        hide,
    );
}

pub(in crate::ui) fn url_at(view: &gtk::TextView, x: f64, y: f64) -> Option<String> {
    let iter = iter_at(view, x, y)?;
    url_around(&iter)
}

/// The link at `iter`: the text the shared "url" tag covers there. Should
/// two links ever touch, the one containing `iter` is picked.
pub(in crate::ui) fn url_around(iter: &gtk::TextIter) -> Option<String> {
    let tag = iter.buffer().tag_table().lookup("url")?;
    if !iter.has_tag(&tag) {
        return None;
    }
    let mut start = *iter;
    if !start.starts_tag(Some(&tag)) {
        start.backward_to_tag_toggle(Some(&tag));
    }
    let mut end = *iter;
    end.forward_to_tag_toggle(Some(&tag));
    let text = start.text(&end).to_string();
    crate::format::url_at_char(&text, (iter.offset() - start.offset()).max(0) as usize)
}

pub(in crate::ui) fn iter_at(view: &gtk::TextView, x: f64, y: f64) -> Option<gtk::TextIter> {
    let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
    view.iter_at_location(bx, by)
}

pub(in crate::ui) fn wire_link_clicks(state: &Shared) {
    let view = state.borrow().w.view.clone();
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    {
        let view = view.clone();
        let state = state.clone();
        click.connect_released(move |_, _, x, y| {
            if view.buffer().has_selection() {
                return;
            }
            if iter_at(&view, x, y).is_some_and(|i| crate::ui::preview::click(&state, &i)) {
                return;
            }
            if let Some(url) = url_at(&view, x, y) {
                open_url(&state, &url);
            }
        });
    }
    view.add_controller(click);

    let motion = gtk::EventControllerMotion::new();
    {
        let view = view.clone();
        motion.connect_motion(move |_, x, y| {
            let over_preview =
                iter_at(&view, x, y).is_some_and(|i| crate::ui::preview::is_clickable(&i));
            let cursor = if over_preview || url_at(&view, x, y).is_some() {
                "pointer"
            } else {
                "text"
            };
            view.set_cursor_from_name(Some(cursor));
        });
    }
    view.add_controller(motion);
}
