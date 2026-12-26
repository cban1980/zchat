//! Preferences: opening them and applying a changed config.

use crate::config::Config;
use crate::event::ClientCommand;
use crate::ui::theme::{self};

use super::*;

pub(in crate::ui) fn open_preferences(state: &Shared, engine: &Engine) {
    open_preferences_page(state, engine, "general");
}

pub(in crate::ui) fn open_preferences_page(state: &Shared, engine: &Engine, page: &str) {
    let (window, cfg) = {
        let st = state.borrow();
        (st.w.window.clone(), st.config.clone())
    };
    let state = state.clone();
    let engine = engine.clone();
    let opened = cfg.clone();
    crate::ui::prefs::present_page(&window, &cfg, page, move |new| {
        let new = keep_runtime_changes(new, &opened, &state.borrow().config);
        apply_config(&state, &engine, new)
    });
}

/// Settings the main window changes while Preferences is open (pane widths
/// and toggles, zoom, window size, buffer order and per-buffer settings,
/// aliases): keep the window's value unless the dialog itself changed it.
pub(in crate::ui) fn keep_runtime_changes(
    mut new: Config,
    opened: &Config,
    live: &Config,
) -> Config {
    macro_rules! keep {
        ($($f:tt)+) => {
            if new.$($f)+ == opened.$($f)+ {
                new.$($f)+ = live.$($f)+.clone();
            }
        };
    }
    keep!(appearance.layout.buflist_width);
    keep!(appearance.layout.nicklist_width);
    keep!(appearance.layout.show_buflist);
    keep!(appearance.layout.buffer_order);
    keep!(appearance.show_user_list);
    keep!(interface.zoom_percent);
    keep!(interface.window_width);
    keep!(interface.window_height);
    keep!(interface.window_maximized);
    keep!(interface.aliases);
    keep!(interface.buffers);
    keep!(behavior.ignore);
    keep!(snotice_filters);
    new
}

/// Persist + live-apply a new configuration.
/// Save the current config without any side effects (used for layout
/// tweaks like pane widths). Keeps the local profile in bouncer mode.
pub(in crate::ui) fn save_config_quiet(state: &Shared) {
    let st = state.borrow();
    let mut c = st.config.clone();
    if let Some((id, nets)) = st.local_profile.clone() {
        c.identity = id;
        c.networks = nets;
    }
    if let Err(e) = c.save() {
        log::warn!("could not save layout: {e}");
    }
}

pub(in crate::ui) fn apply_config(state: &Shared, engine: &Engine, new: Config) {
    let old = state.borrow().config.clone();
    // Bouncer mode: identity + networks live in the core. Push edits there
    // and keep the local file's own copy.
    let mut to_save = new.clone();
    if let Some((id, nets)) = state.borrow().local_profile.clone() {
        if old.identity != new.identity
            || old.networks != new.networks
            || old.behavior != new.behavior
        {
            let tx = state.borrow().cmd_tx.clone();
            let _ = tx.send_blocking((
                GLOBAL,
                ClientCommand::CoreSync {
                    identity: new.identity.clone(),
                    networks: new.networks.clone(),
                    behavior: Some(new.behavior.clone()),
                },
            ));
        }
        to_save.identity = id;
        to_save.networks = nets;
    }
    if old.core != new.core {
        toast(state, "Bouncer settings saved — restart zchat to apply");
    }
    if let Err(e) = to_save.save() {
        sys_err(
            state,
            GLOBAL,
            STATUS,
            &format!("Could not save config: {e}"),
        );
    }
    {
        let mut st = state.borrow_mut();
        let mut log_cfg = new.logging.clone();
        log_cfg.enabled = true;
        st.logger.set_config(&log_cfg);
        st.config = new.clone();
    }
    theme::apply(&new.appearance);
    crate::ui::view_css::apply(&new);
    if old.interface.highlight_regex != new.interface.highlight_regex {
        crate::ui::activity::compile_highlights(state);
    }
    let (ol, nl) = (&old.appearance.layout, &new.appearance.layout);
    if ol.buflist_position != nl.buflist_position
        || ol.nicklist_position != nl.nicklist_position
        || ol.buflist_width != nl.buflist_width
        || ol.nicklist_width != nl.nicklist_width
    {
        crate::ui::layout::build_panes(state);
    }
    crate::ui::layout::relayout_buflist(state);
    crate::ui::layout::apply_visibility(state);
    crate::ui::layout::update_status(state);
    apply_view_settings(state);
    rebuild_networks_menu(state);
    update_nick_button(state);
    crate::ui::commands::apply_entry_settings(state);

    if old.scripting.enabled != new.scripting.enabled
        || old.scripting.backend != new.scripting.backend
        || old.scripting.ruby != new.scripting.ruby
        || old.behavior.tray_icon != new.behavior.tray_icon
        || old.identd != new.identd
    {
        toast(state, "Some changes take effect after restarting zchat");
    } else if old.scripting.directory != new.scripting.directory && engine.borrow().is_some() {
        crate::ui::commands::reload_scripts(state, engine);
    }
    crate::ui::script_watch::update(state, engine);
    update_tray(state);
}
