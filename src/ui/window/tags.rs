//! Text tags of the chat view: static styles, colors, lazily created tags.

use crate::config::Colors;
use crate::ui::theme::valid_color;

use super::*;

const STATIC_TAGS: &[&str] = &[
    "ts",
    "sys",
    "err",
    "event",
    "notice",
    "action",
    "script",
    "self",
    "highlight",
];

pub(in crate::ui) fn make_tags(buf: &gtk::TextBuffer, colors: &Colors) {
    let table = buf.tag_table();
    for name in STATIC_TAGS {
        table.add(&gtk::TextTag::builder().name(*name).build());
    }
    table.add(&gtk::TextTag::builder().name("b").weight(700).build());
    table.add(
        &gtk::TextTag::builder()
            .name("i")
            .style(gtk::pango::Style::Italic)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("u")
            .underline(gtk::pango::Underline::Single)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("s")
            .strikethrough(true)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("m")
            .family("monospace")
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("rev")
            .background("#d0d0d0")
            .foreground("#101010")
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("daysep")
            .justification(gtk::Justification::Center)
            .indent(0)
            .scale(0.85)
            .weight(600)
            .pixels_above_lines(10)
            .pixels_below_lines(10)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("readmarker")
            .justification(gtk::Justification::Center)
            .indent(0)
            .scale(0.8)
            .weight(700)
            .build(),
    );
    apply_tag_colors(buf, colors);
}

pub(in crate::ui) fn set_fg(tag: &gtk::TextTag, color: &str) {
    if valid_color(color) {
        tag.set_foreground(Some(color.trim()));
    } else {
        tag.set_property("foreground-set", false);
    }
}

fn set_bg(tag: &gtk::TextTag, color: &str) {
    if valid_color(color) {
        tag.set_background(Some(color.trim()));
    } else {
        tag.set_property("background-set", false);
    }
}

pub(in crate::ui) fn apply_tag_colors(buf: &gtk::TextBuffer, c: &Colors) {
    let table = buf.tag_table();
    let get = |n: &str| table.lookup(n);
    if let Some(t) = get("ts") {
        set_fg(&t, &c.timestamp);
        t.set_scale(0.9);
    }
    if let Some(t) = get("sys") {
        set_fg(&t, &c.system);
    }
    if let Some(t) = get("err") {
        set_fg(&t, &c.error);
        t.set_weight(600);
    }
    if let Some(t) = get("event") {
        set_fg(&t, &c.event);
    }
    if let Some(t) = get("notice") {
        set_fg(&t, &c.notice);
    }
    if let Some(t) = get("action") {
        set_fg(&t, &c.action);
        t.set_style(gtk::pango::Style::Italic);
    }
    if let Some(t) = get("script") {
        set_fg(&t, &c.script);
    }
    if let Some(t) = get("self") {
        set_fg(&t, &c.own_message);
    }
    if let Some(t) = get("daysep") {
        set_fg(&t, &c.timestamp);
    }
    if let Some(t) = get("readmarker") {
        set_fg(&t, &c.error);
    }
    if let Some(t) = get("highlight") {
        set_bg(&t, &c.highlight_background);
        set_fg(&t, &c.highlight_foreground);
    }
    if let Some(t) = get("rev") {
        // Reverse video: swap the chat colors (fixed grey if the theme
        // leaves them to libadwaita).
        let (fg, bg) = (&c.foreground, &c.background);
        set_bg(&t, if valid_color(fg) { fg } else { "#d0d0d0" });
        set_fg(&t, if valid_color(bg) { bg } else { "#101010" });
    }
    let palette = c.nicks.clone();
    let link = c.link.clone();
    table.foreach(|tag| {
        let Some(name) = tag.name() else { return };
        if let Some(idx) = name
            .strip_prefix("nick")
            .and_then(|n| n.parse::<usize>().ok())
        {
            match palette.get(idx) {
                Some(col) => set_fg(tag, col),
                None => tag.set_property("foreground-set", false),
            }
        } else if name.starts_with("url:") {
            set_fg(tag, &link);
        }
    });
}

pub(in crate::ui) fn lazy_tag(
    buf: &gtk::TextBuffer,
    name: &str,
    init: impl FnOnce(&gtk::TextTag),
) -> gtk::TextTag {
    let table = buf.tag_table();
    if let Some(t) = table.lookup(name) {
        return t;
    }
    let t = gtk::TextTag::builder().name(name).build();
    init(&t);
    table.add(&t);
    t
}

/// Remove per-link/nick/color tags that no longer cover any text.
/// Returns the number of tags left.
pub(in crate::ui) fn prune_tags(text: &gtk::TextBuffer) -> i32 {
    let table = text.tag_table();
    let mut dead = Vec::new();
    table.foreach(|t| {
        let dynamic = t.name().is_some_and(|n| {
            ["url:", "who:", "fg:", "bg:", "sf:"]
                .iter()
                .any(|p| n.starts_with(p))
        });
        if dynamic {
            let mut it = text.start_iter();
            if !it.starts_tag(Some(t)) && !it.forward_to_tag_toggle(Some(t)) {
                dead.push(t.clone());
            }
        }
    });
    for t in &dead {
        table.remove(t);
    }
    table.size()
}
