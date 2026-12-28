//! The input entry: keys, history, completion, buffer switching.

use std::time::Instant;

use gtk::{gdk, glib};

use crate::event::ClientCommand;
use crate::ui::window::{
    send_to, switch_to_key, BufKind, Completion, Engine, Shared, GLOBAL, STATUS,
};

use super::*;

pub(in crate::ui) fn wire(state: &Shared, engine: &Engine) {
    let (entry, list, nick_button) = {
        let st = state.borrow();
        (
            st.w.entry.clone(),
            st.w.buffer_list.clone(),
            st.w.nick_button.clone(),
        )
    };

    // Switching buffers from the sidebar.
    {
        let state = state.clone();
        list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let name = row.widget_name().to_string();
            let same = state
                .try_borrow()
                .map(|s| s.current == name)
                .unwrap_or(true);
            if !same {
                switch_to_key(&state, &name);
                if let Ok(st) = state.try_borrow() {
                    st.w.entry.grab_focus();
                }
            }
        });
    }

    // Submitting input.
    {
        let state = state.clone();
        let engine = engine.clone();
        entry.connect_activate(move |e| {
            let line = e.text().to_string();
            e.set_text("");
            if line.is_empty() {
                return;
            }
            let (ctx, was_auto_away) = {
                let mut st = state.borrow_mut();
                let ctx = st.current_ctx();
                let max = st.config.behavior.input_history_size.max(1);
                push_history(&mut st.history, &line, max);
                let cur = st.current.clone();
                if let Some(b) = st.buffers.get_mut(&cur) {
                    push_history(&mut b.history, &line, max);
                    b.draft.clear();
                }
                st.history_pos = None;
                st.completion = None;
                st.last_input = Instant::now();
                let mut back = Vec::new();
                for (id, n) in st.nets.iter_mut() {
                    if std::mem::replace(&mut n.auto_away, false) {
                        back.push(*id);
                    }
                }
                (ctx, back)
            };
            for id in was_auto_away {
                send_to(&state, id, ClientCommand::Raw("AWAY".into()));
            }
            // Several lines (Shift+Enter, a paste): only the first may be a
            // command; the rest are sent as text, so a pasted "/rb …" line
            // can't run code. Scripts' :input modifiers may rewrite or drop
            // each line first.
            for l in multiline_safe(&line) {
                let info = [("network", state.borrow().net_name(ctx.net))];
                if let Some(l) = crate::scripting::modify("input", ctx.net, &ctx.buffer, &l, &info)
                {
                    if !l.is_empty() {
                        handle_input(&state, &engine, &ctx, &l);
                    }
                }
            }
        });
    }

    // History (Up/Down), nick completion (Tab), buffer switching (Alt+1..9, Ctrl+PgUp/PgDn).
    {
        let state = state.clone();
        let entry_c = entry.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, keyval, _, mods| {
            if let Some(p) = crate::ui::input::key(&state, &entry_c, keyval, mods) {
                return p;
            }
            if mods.contains(gdk::ModifierType::ALT_MASK) {
                if let Some(n) = keyval
                    .to_unicode()
                    .and_then(|c| c.to_digit(10))
                    .filter(|n| *n > 0)
                {
                    switch_nth(&state, n as usize - 1);
                    return glib::Propagation::Stop;
                }
            }
            if mods.contains(gdk::ModifierType::CONTROL_MASK)
                && matches!(keyval, gdk::Key::Page_Up | gdk::Key::Page_Down)
            {
                crate::ui::input::relative(
                    &state,
                    if keyval == gdk::Key::Page_Up { -1 } else { 1 },
                );
                return glib::Propagation::Stop;
            }
            match keyval {
                gdk::Key::Tab => {
                    complete_nick(&state, &entry_c);
                    glib::Propagation::Stop
                }
                gdk::Key::Up | gdk::Key::Down => {
                    // Up/Down: this buffer's history; Ctrl+Up/Down: all buffers.
                    let mut st = state.borrow_mut();
                    let global = mods.contains(gdk::ModifierType::CONTROL_MASK)
                        || !st.config.interface.history_per_buffer;
                    let list = if global {
                        st.history.clone()
                    } else {
                        st.cur().map(|b| b.history.clone()).unwrap_or_default()
                    };
                    if list.is_empty() {
                        return glib::Propagation::Stop;
                    }
                    let len = list.len();
                    let pos = match (keyval == gdk::Key::Up, st.history_pos) {
                        (true, None) => Some(len - 1),
                        (true, Some(p)) => Some(p.min(len).saturating_sub(1)),
                        (false, Some(p)) if p + 1 < len => Some(p + 1),
                        (false, _) => None,
                    };
                    st.history_pos = pos;
                    let text = pos.and_then(|p| list.get(p).cloned()).unwrap_or_default();
                    drop(st);
                    entry_c.set_text(&text);
                    entry_c.set_position(-1);
                    glib::Propagation::Stop
                }
                _ => {
                    if let Ok(mut st) = state.try_borrow_mut() {
                        st.completion = None;
                    }
                    glib::Propagation::Proceed
                }
            }
        });
        entry.add_controller(keys);
    }

    // Click the nick button to prefill /nick.
    {
        let entry = entry.clone();
        nick_button.connect_clicked(move |_| {
            entry.set_text("/nick ");
            entry.grab_focus();
            entry.set_position(-1);
        });
    }
}

/// Lines of a multi-line input: the first as typed, later lines that start
/// with "/" escaped as "//" (sent as text). Empty lines are dropped.
pub(in crate::ui) fn multiline_safe(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, l) in text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .enumerate()
    {
        if i > 0 && l.starts_with('/') && !l.starts_with("//") {
            out.push(format!("/{l}"));
        } else {
            out.push(l.to_string());
        }
    }
    out
}

/// Append to an input history, skipping an immediate repeat.
fn push_history(h: &mut Vec<String>, line: &str, max: usize) {
    if h.last().map(String::as_str) != Some(line) {
        h.push(line.to_string());
    }
    if h.len() > max {
        h.drain(..h.len() - max);
    }
}

fn switch_nth(state: &Shared, n: usize) {
    let key = crate::ui::layout::ordered_keys(&state.borrow())
        .get(n)
        .cloned();
    if let Some(k) = key {
        switch_to_key(state, &k);
    }
}

fn complete_nick(state: &Shared, entry: &gtk::Entry) {
    let text = entry.text().to_string();
    let cursor = (entry.position().max(0) as usize).min(text.chars().count());
    let byte_cursor = text
        .char_indices()
        .nth(cursor)
        .map(|(i, _)| i)
        .unwrap_or(text.len());

    let mut st = state.borrow_mut();
    if st.completion.is_none() {
        let start = text[..byte_cursor].rfind(' ').map(|i| i + 1).unwrap_or(0);
        let prefix = text[start..byte_cursor].to_lowercase();
        let mut candidates: Vec<String> = if let Some(p) = prefix.strip_prefix('/') {
            // Complete command names.
            COMMANDS
                .iter()
                .flat_map(|c| c.names)
                .filter(|n| n.starts_with(p))
                .map(|n| format!("/{n}"))
                .collect()
        } else if prefix.len() >= 3 && prefix.starts_with(':') {
            // :shortcode → emoji (the whole word is replaced by the emoji).
            crate::ui::emoji::complete(&prefix[1..])
                .into_iter()
                .map(|(_, e)| e.to_string())
                .collect()
        } else if prefix.starts_with('#') {
            let net = st.cur().map(|b| b.net).unwrap_or(GLOBAL);
            st.buffers
                .values()
                .filter(|b| b.net == net && b.kind == BufKind::Channel)
                .map(|b| b.name.clone())
                .filter(|n| n.to_lowercase().starts_with(&prefix))
                .collect()
        } else {
            let Some(b) = st.cur() else { return };
            // Nothing typed: whoever you are talking with, if anybody.
            if prefix.is_empty() && byte_cursor > 0 {
                return;
            }
            let me = st.nets.get(&b.net).map_or("", |n| n.nick.as_str());
            crate::ui::talk::candidates(b, me, &text[start..byte_cursor])
        };
        if prefix.starts_with(['/', '#']) {
            candidates.sort_by_key(|c| c.to_lowercase());
        }
        candidates.dedup();
        // Scripts may add, drop or reorder candidates.
        let (net, buf) = st
            .cur()
            .map(|b| (b.net, b.name.clone()))
            .unwrap_or((GLOBAL, STATUS.into()));
        drop(st);
        let word = text[start..byte_cursor].to_string();
        candidates = crate::scripting::complete(net, &buf, &word, candidates);
        st = state.borrow_mut();
        if candidates.is_empty() {
            return;
        }
        st.completion = Some(Completion {
            prefix_start: start,
            rest: text[byte_cursor..].trim_start().to_string(),
            candidates,
            index: 0,
        });
    } else if let Some(c) = st.completion.as_mut() {
        c.index = (c.index + 1) % c.candidates.len();
    }
    let c = st.completion.as_ref().unwrap();
    let word = &c.candidates[c.index];
    let is_nick = !word.starts_with('/')
        && !word.starts_with('#')
        && word
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || "[]\\`_^{|}-".contains(ch));
    let suffix = if c.prefix_start == 0 && is_nick {
        st.config.behavior.completion_suffix.clone()
    } else {
        " ".into()
    };
    let done = format!("{}{}{}", &text[..c.prefix_start], word, suffix);
    let cursor = done.chars().count() as i32;
    let new_text = done + &c.rest;
    drop(st);
    entry.set_text(&new_text);
    entry.set_position(cursor);
}

/// Apply input-related settings (emoji button) to the entry.
pub(in crate::ui) fn apply_entry_settings(state: &Shared) {
    let st = state.borrow();
    st.w.emoji_button
        .set_visible(st.config.behavior.show_emoji_button);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_commands_become_text() {
        assert_eq!(
            multiline_safe("/me hi\n/rb system('x')\n\nok"),
            vec!["/me hi", "//rb system('x')", "ok"]
        );
        assert_eq!(multiline_safe("a\n//b"), vec!["a", "//b"]);
    }
}
