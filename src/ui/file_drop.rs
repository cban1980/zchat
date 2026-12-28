//! Files dropped on the chat and pictures pasted into the input line, handed
//! to scripts as `:file` events.
//!
//! zchat does nothing with them itself: without a script that handles
//! `:file` the chat takes neither.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::commands::Ctx;
use super::window::{Engine, Shared};

/// How long a pasted picture's file is kept for the scripts.
const PASTED_FOR: Duration = Duration::from_secs(600);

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
            drop.formats().contains_type(gdk::FileList::static_type()) && wanted(&engine)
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
        let engine = engine.clone();
        // The program they came from is waiting for the drop to finish.
        glib::idle_add_local_once(move || hand_over(&state, &engine, &ctx, &paths, false));
        true
    });
    chat.add_controller(target);
}

/// Does a script handle `:file`?
fn wanted(engine: &Engine) -> bool {
    engine
        .try_borrow()
        .is_ok_and(|e| e.as_ref().is_some_and(|e| e.has_handlers("file")))
}

/// One `:file` event for each path.
fn hand_over(state: &Shared, engine: &Engine, ctx: &Ctx, paths: &[PathBuf], pasted: bool) {
    let (network, nick) = {
        let st = state.borrow();
        let nick = st.nets.get(&ctx.net).map(|n| n.nick.clone());
        (st.net_name(ctx.net), nick.unwrap_or_default())
    };
    let Ok(engine) = engine.try_borrow() else {
        return;
    };
    let Some(engine) = engine.as_ref() else {
        return;
    };
    for (i, path) in paths.iter().enumerate() {
        engine.set_context(ctx.net, &network, &ctx.buffer, &nick);
        let mut fields = vec![
            ("path", path.to_string_lossy().into_owned()),
            ("buffer", ctx.buffer.clone()),
            ("network", network.clone()),
            ("number", (i + 1).to_string()),
            ("count", paths.len().to_string()),
        ];
        if pasted {
            fields.push(("pasted", "1".into()));
        }
        engine.dispatch("file", &fields);
    }
}

/// Pasting a picture into the input line. Copied text always wins, so what
/// is offered as both (spreadsheet cells) is pasted as before.
pub(super) fn wire_paste(state: &Shared, engine: &Engine) {
    let entry = state.borrow().w.entry.clone();
    let Some(text) = entry.delegate().and_downcast::<gtk::Text>() else {
        return;
    };
    let (weak, engine) = (Rc::downgrade(state), engine.clone());
    text.connect_paste_clipboard(move |text| {
        let clipboard = text.clipboard();
        let formats = clipboard.formats();
        if formats.contains_type(String::static_type())
            || !formats.contains_type(gdk::Texture::static_type())
            || !wanted(&engine)
        {
            return;
        }
        let Some(state) = weak.upgrade() else { return };
        text.stop_signal_emission_by_name("paste-clipboard");
        let ctx = state.borrow().current_ctx();
        let engine = engine.clone();
        glib::spawn_future_local(async move {
            let saved = match clipboard.read_texture_future().await {
                Ok(Some(picture)) => gio::spawn_blocking(move || save(&picture))
                    .await
                    .unwrap_or_else(|_| Err("can't save it".into())),
                Ok(None) => Err("the clipboard is empty".into()),
                Err(e) => Err(e.message().to_string()),
            };
            match saved {
                Ok(path) => {
                    hand_over(&state, &engine, &ctx, std::slice::from_ref(&path), true);
                    glib::timeout_add_local_once(PASTED_FOR, move || {
                        let _ = std::fs::remove_file(path);
                    });
                }
                Err(e) => super::window::toast(&state, &format!("Can't paste the picture: {e}")),
            }
        });
    });
}

/// Write a pasted picture where only this user can read it.
fn save(picture: &gdk::Texture) -> Result<PathBuf, String> {
    let dir = glib::user_runtime_dir().join("zchat-pasted");
    save_in(&dir, &picture.save_to_png_bytes()).map_err(|e| e.to_string())
}

fn save_in(dir: &Path, png: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // Left by a zchat that was closed before its time was up.
    for old in std::fs::read_dir(dir)?.flatten() {
        let age = old
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| t.elapsed());
        if age.is_ok_and(|a| a.is_ok_and(|a| a > PASTED_FOR)) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let ms = glib::real_time() / 1000;
    let path = dir.join(format!("pasted-{ms}.png"));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(png)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn pasted_pictures_are_private_and_old_ones_removed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("zchat-paste-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = std::fs::File::create(dir.join("pasted-1.png")).unwrap();
        old.set_modified(std::time::SystemTime::now() - super::PASTED_FOR * 2)
            .unwrap();
        let path = super::save_in(&dir, b"png").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"png");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
