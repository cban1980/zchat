//! Files dropped on the chat, handed to scripts as `:file` events.
//!
//! zchat does nothing with them itself: without a script that handles
//! `:file` the chat doesn't take files at all.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use super::window::{Engine, Shared};

/// The card shown over the chat while files are held above it.
pub(super) fn build() -> gtk::Label {
    let hint = gtk::Label::builder()
        .label("Drop files here")
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .can_target(false)
        .visible(false)
        .build();
    hint.add_css_class("drop-hint");
    hint
}

pub(super) fn wire(state: &Shared, engine: &Engine) {
    let (chat, hint) = {
        let st = state.borrow();
        (st.w.chat_box.clone(), st.w.drop_hint.clone())
    };
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    // Before the input line, which would insert the path as text.
    target.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let engine = engine.clone();
        target.connect_accept(move |_, drop| {
            drop.formats().contains_type(gdk::FileList::static_type())
                && engine
                    .try_borrow()
                    .is_ok_and(|e| e.as_ref().is_some_and(|e| e.has_handlers("file")))
        });
    }
    {
        let hint = hint.clone();
        target.connect_enter(move |_, _, _| {
            hint.set_visible(true);
            gdk::DragAction::COPY
        });
    }
    {
        let hint = hint.clone();
        target.connect_leave(move |_| hint.set_visible(false));
    }
    let (weak, engine) = (Rc::downgrade(state), engine.clone());
    target.connect_drop(move |_, value, _, _| {
        hint.set_visible(false);
        let (Some(state), Ok(files)) = (weak.upgrade(), value.get::<gdk::FileList>()) else {
            return false;
        };
        let paths: Vec<_> = files.files().iter().filter_map(|f| f.path()).collect();
        if paths.is_empty() {
            return false;
        }
        // Where they were dropped, even if you switch buffers right after.
        let ctx = state.borrow().current_ctx();
        let network = state.borrow().net_name(ctx.net);
        let engine = engine.clone();
        // The program they came from is waiting for the drop to finish.
        glib::idle_add_local_once(move || {
            let nick = state
                .borrow()
                .nets
                .get(&ctx.net)
                .map(|n| n.nick.clone())
                .unwrap_or_default();
            let count = paths.len().to_string();
            for (i, path) in paths.iter().enumerate() {
                let Ok(engine) = engine.try_borrow() else {
                    return;
                };
                let Some(engine) = engine.as_ref() else {
                    return;
                };
                engine.set_context(ctx.net, &network, &ctx.buffer, &nick);
                engine.dispatch(
                    "file",
                    &[
                        ("path", path.to_string_lossy().into_owned()),
                        ("buffer", ctx.buffer.clone()),
                        ("network", network.clone()),
                        ("number", (i + 1).to_string()),
                        ("count", count.clone()),
                    ],
                );
            }
        });
        true
    });
    chat.add_controller(target);
}
