//! Preferences → Logging & Scripts.

use crate::config::Config;

use super::*;

pub(in crate::ui) fn logging_scripts_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Logging & Scripts", "document-edit-symbolic");

    let logging = group("Logging", Some("Write chat logs to disk"));
    logging.add(&switch_row(
        cfg,
        "Enable logging",
        None,
        g!(logging.enabled),
    ));
    logging.add(&path_row(
        cfg,
        "Log directory",
        Some("Empty = ~/.local/share/zchat/logs"),
        PathKind::Folder,
        g!(logging.directory),
    ));
    logging.add(&text_row(
        cfg,
        "Log timestamp format",
        Some("strftime-style, e.g. %Y-%m-%d %H:%M:%S"),
        g!(logging.timestamp_format),
    ));
    logging.add(&switch_row(
        cfg,
        "Log status buffers",
        Some("Also log server/status buffers"),
        g!(logging.log_status_buffer),
    ));
    page.add(&logging);

    let scripting = group("Ruby scripting", None);
    scripting.add(&switch_row(
        cfg,
        "Enable scripting",
        None,
        g!(scripting.enabled),
    ));
    scripting.add(&path_row(
        cfg,
        "Scripts directory",
        Some("Empty = ~/.local/share/zchat/scripts"),
        PathKind::Folder,
        g!(scripting.directory),
    ));
    scripting.add(&switch_row(
        cfg,
        "Autoload scripts",
        Some("Load every .rb file in the scripts directory at startup, and new ones added while zchat runs"),
        g!(scripting.autoload),
    ));
    scripting.add(&switch_row(
        cfg,
        "Follow the scripts directory",
        Some("Reload a script when its file is saved and unload it when the file is deleted"),
        g!(scripting.watch),
    ));
    page.add(&scripting);

    page
}
