//! Follow the scripts folder while zchat runs (`scripting.watch`): a script
//! is reloaded when its file is saved, unloaded when the file goes away, and
//! (with `scripting.autoload`) loaded when a new `.rb` file appears. Scripts
//! that are disabled or were unloaded by hand stay as they are.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use super::window::{sys, Engine, Shared, GLOBAL, STATUS};
use crate::scripting::{is_script_file, DirChange};

/// Editors write a file in several steps: wait this long after the last
/// change before looking.
const SETTLE: Duration = Duration::from_millis(300);

struct Watch {
    dir: PathBuf,
    monitor: gio::FileMonitor,
    pending: Option<glib::SourceId>,
}

thread_local! {
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

/// Start, move or stop the watch to match the config (call after scripting
/// starts and whenever the scripting settings change).
pub(in crate::ui) fn update(state: &Shared, engine: &Engine) {
    let (on, dir) = {
        let st = state.borrow();
        let s = &st.config.scripting;
        (s.enabled && s.watch, st.config.scripts_dir())
    };
    let on = on && engine.borrow().is_some();
    if on && WATCH.with(|w| w.borrow().as_ref().is_some_and(|w| w.dir == dir)) {
        return;
    }
    if let Some(old) = WATCH.with(|w| w.borrow_mut().take()) {
        old.monitor.cancel();
        if let Some(id) = old.pending {
            id.remove();
        }
    }
    if !on {
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let monitor = match gio::File::for_path(&dir)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    {
        Ok(m) => m,
        Err(e) => {
            log::warn!("cannot watch {}: {e}", dir.display());
            return;
        }
    };
    let (s, e) = (state.clone(), engine.clone());
    monitor.connect_changed(move |_, file, other, _event| {
        let script =
            |f: Option<&gio::File>| f.and_then(|f| f.path()).is_some_and(|p| is_script_file(&p));
        if script(Some(file)) || script(other) {
            schedule(&s, &e);
        }
    });
    WATCH.with(|w| {
        *w.borrow_mut() = Some(Watch {
            dir,
            monitor,
            pending: None,
        })
    });
}

/// (Re)start the settle timer.
fn schedule(state: &Shared, engine: &Engine) {
    WATCH.with(|w| {
        let mut w = w.borrow_mut();
        let Some(w) = w.as_mut() else { return };
        if let Some(id) = w.pending.take() {
            id.remove();
        }
        let (s, e) = (state.clone(), engine.clone());
        w.pending = Some(glib::timeout_add_local_once(SETTLE, move || {
            WATCH.with(|w| {
                if let Some(w) = w.borrow_mut().as_mut() {
                    w.pending = None;
                }
            });
            sync(&s, &e);
        }));
    });
}

fn sync(state: &Shared, engine: &Engine) {
    let (dir, disabled, autoload) = {
        let st = state.borrow();
        let s = &st.config.scripting;
        (st.config.scripts_dir(), s.disabled.clone(), s.autoload)
    };
    // A script is running (this fired from inside a nested main loop):
    // look again in a moment.
    let Ok(mut guard) = engine.try_borrow_mut() else {
        schedule(state, engine);
        return;
    };
    let Some(eng) = guard.as_mut() else { return };
    let changes = eng.sync_dir(&dir, &disabled, autoload);
    drop(guard);
    for c in &changes {
        // Load errors were already printed by the prelude.
        let line = match c {
            DirChange::Loaded(n) => format!("Script {n} loaded (new file in the scripts folder)"),
            DirChange::Reloaded(n) => format!("Script {n} reloaded (its file changed)"),
            DirChange::Unloaded(n) => format!("Script {n} unloaded (its file was removed)"),
            DirChange::Failed(_) => continue,
        };
        sys(state, GLOBAL, STATUS, &line);
    }
    if !changes.is_empty() {
        super::scripts_ui::refresh_open();
    }
}
