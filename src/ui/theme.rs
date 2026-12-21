//! Look & feel: dark by default, optionally following the desktop/GTK theme.
//!
//! * `dark`   — force libadwaita's dark variant (default).
//! * `light`  — force light.
//! * `system` — follow the desktop color-scheme preference (via the settings
//!   portal). If the portal can't tell us (common on wlroots/Hyprland setups),
//!   fall back to the active GTK theme name / `gtk-application-prefer-dark-theme`.
//!
//! The base stylesheet only uses libadwaita's named colors (`@window_bg_color`,
//! `@accent_color`, …) so it tracks the active variant and accent color; any
//! color the user sets in `appearance.colors` overrides it. [`apply`] can be
//! called repeatedly (e.g. after Preferences change) — it reloads in place.

use std::cell::RefCell;

use crate::config::{Appearance, ThemeMode};

const BASE_CSS: &str = r#"
/* ---- chat ---- */
.chat-pane { background-color: @view_bg_color; }
.chat-view, .chat-view text { background-color: @view_bg_color; color: @view_fg_color; }
.chat-view text selection { background-color: alpha(@accent_bg_color, 0.35); }

/* ---- floating, rounded input bar ---- */
.input-bar {
    margin: 4px 14px 14px 14px;
    padding: 4px 6px;
    border-radius: 14px;
    background-color: alpha(@card_bg_color, 0.9);
    border: 1px solid alpha(@borders, 0.8);
    box-shadow: 0 1px 4px alpha(black, 0.18);
}
.input-bar:focus-within { border-color: alpha(@accent_color, 0.7); }
.input-bar entry.message-entry,
.input-bar entry.message-entry:focus-within {
    background: none;
    border: none;
    box-shadow: none;
    outline: none;
    min-height: 34px;
}
.input-bar button.circular { min-width: 32px; min-height: 32px; padding: 0; }
.nick-button {
    font-weight: 700;
    padding: 2px 10px;
    border-radius: 10px;
    color: @accent_color;
}

/* ---- buffer sidebar ---- */
.buffer-list { padding: 6px 6px 12px 6px; }
.buffer-list row { padding: 5px 10px; border-radius: 8px; margin: 1px 0; }
.buffer-list row.net-row { margin-top: 10px; }
.buffer-list row.net-row:first-child { margin-top: 0; }
.buffer-list row.chan-row, .buffer-list row.query-row { margin-left: 12px; }
.buffer-list label.network-name {
    font-weight: 800;
    font-size: 0.82em;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    opacity: 0.75;
}
.buffer-list label.channel-glyph { font-weight: 700; opacity: 0.45; min-width: 12px; }
.buffer-list label.buf-name { opacity: 0.8; }
.buffer-list label.buf-name.unread { opacity: 1; font-weight: 700; color: @window_fg_color; }
.buffer-list row:selected label.buf-name { opacity: 1; }
.status-dot {
    min-width: 8px; min-height: 8px;
    border-radius: 99px;
    background-color: alpha(@window_fg_color, 0.3);
}
.status-dot.online { background-color: @success_color; box-shadow: 0 0 6px alpha(@success_color, 0.6); }
.badge {
    font-size: 0.75em;
    font-weight: 800;
    min-width: 12px;
    padding: 1px 7px;
    border-radius: 99px;
    background-color: alpha(@window_fg_color, 0.18);
    color: @window_fg_color;
}
.badge.hl { background-color: @accent_bg_color; color: @accent_fg_color; }

/* ---- members ---- */
.members-pane { background-color: @sidebar_bg_color; border-left: 1px solid alpha(@borders, 0.5); }
.members-title { padding: 14px 16px 6px 16px; opacity: 0.85; }
.user-list { padding: 0 6px 12px 6px; background: none; }
.user-list row { padding: 3px 8px; border-radius: 8px; }
.member-section {
    font-size: 0.72em;
    font-weight: 800;
    letter-spacing: 0.08em;
    opacity: 0.55;
    padding: 10px 4px 2px 4px;
}
.member-mode { font-weight: 800; opacity: 0.5; }

/* ---- resizable panes ---- */
.buflist-pane { background-color: @sidebar_bg_color; }
.members-pane { border-left: none; }
paned.zpane > separator {
    min-width: 1px;
    background-color: alpha(@borders, 0.6);
    /* invisible grab area wider than the drawn line */
    margin: 0 -3px;
    padding: 0 3px;
    background-clip: content-box;
}
paned.zpane > separator:hover { background-color: alpha(@accent_color, 0.6); }

/* ---- status bar ---- */
.status-bar {
    padding: 3px 12px;
    font-size: 0.9em;
    background-color: alpha(@window_fg_color, 0.06);
    border-top: 1px solid alpha(@borders, 0.5);
}

/* ---- WeeChat style: compact, text-first lists ---- */
.style-weechat .buffer-list { padding: 4px 2px; }
.style-weechat .buffer-list row { padding: 1px 8px; border-radius: 0; margin: 0; min-height: 0; }
.style-weechat .buffer-list row.net-row,
.style-weechat .buffer-list row.chan-row,
.style-weechat .buffer-list row.query-row { margin: 0; }
.style-weechat .buffer-list label.buf-name,
.style-weechat .buffer-list label.network-name {
    opacity: 1; font-weight: 400; font-size: 1em; letter-spacing: 0; text-transform: none;
}
.style-weechat .buffer-list row:selected { background-color: alpha(@accent_bg_color, 0.35); }
.style-weechat .members-title { padding: 6px 10px 2px 10px; font-size: 0.85em; }
.style-weechat .user-list { padding: 0 2px; }
.style-weechat .user-list row { padding: 0 8px; border-radius: 0; min-height: 0; }
.style-weechat .member-section { padding: 6px 4px 0 4px; }
.style-weechat .input-bar {
    margin: 0; border-radius: 0; border: none; box-shadow: none;
    border-top: 1px solid alpha(@borders, 0.5);
    background-color: @view_bg_color;
}
.style-weechat .status-bar { border-top: none; }
"#;

thread_local! {
    static PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

/// Apply color scheme + stylesheet from the appearance settings.
pub fn apply(app: &Appearance) {
    let style = adw::StyleManager::default();
    style.set_color_scheme(match app.theme {
        ThemeMode::Dark => adw::ColorScheme::ForceDark,
        ThemeMode::Light => adw::ColorScheme::ForceLight,
        ThemeMode::System => {
            if !style.system_supports_color_schemes() && gtk_theme_prefers_dark() {
                adw::ColorScheme::PreferDark
            } else {
                adw::ColorScheme::Default
            }
        }
    });

    let css = build_css(app);
    PROVIDER.with(|cell| {
        let mut cell = cell.borrow_mut();
        let provider = cell.get_or_insert_with(|| {
            let p = gtk::CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            p
        });
        provider.load_from_string(&css);
    });
}

fn build_css(app: &Appearance) -> String {
    let c = &app.colors;
    let mut css = String::from(BASE_CSS);

    css.push_str(&format!(
        ".chat-view {{ {} }}\n",
        font_to_css(&app.chat_font)
    ));
    let input_font = if app.input_font.trim().is_empty() {
        &app.chat_font
    } else {
        &app.input_font
    };
    css.push_str(&format!(
        ".input-bar entry {{ {} }}\n",
        font_to_css(input_font)
    ));
    let list_font = if app.list_font.trim().is_empty() && app.layout.style == crate::config::UiStyle::Weechat {
        &app.chat_font
    } else {
        &app.list_font
    };
    if !list_font.trim().is_empty() {
        let f = font_to_css(list_font);
        css.push_str(&format!(".status-bar {{ {f} }}\n"));
        css.push_str(&format!(
            ".buffer-list row label.buf-name, .user-list row label {{ {f} }}\n"
        ));
    }

    let mut text_rule = String::new();
    if valid_color(&c.background) {
        text_rule.push_str(&format!("background-color: {};", c.background));
    }
    if valid_color(&c.foreground) {
        text_rule.push_str(&format!("color: {};", c.foreground));
    }
    if !text_rule.is_empty() {
        css.push_str(&format!(".chat-view text {{ {text_rule} }}\n"));
        if valid_color(&c.background) {
            css.push_str(&format!(
                ".chat-view, .chat-pane {{ background-color: {}; }}\n",
                c.background
            ));
        }
    }
    if valid_color(&c.bar_background) {
        css.push_str(&format!(".status-bar {{ background-color: {}; }}\n", c.bar_background));
    }
    if valid_color(&c.bar_foreground) {
        css.push_str(&format!(".status-bar {{ color: {}; }}\n", c.bar_foreground));
    }
    if valid_color(&c.unread) {
        css.push_str(&format!(
            ".buffer-list label.buf-name.unread {{ color: {}; }}\n",
            c.unread
        ));
    }
    if valid_color(&c.unread_highlight) {
        css.push_str(&format!(
            ".badge.hl {{ background-color: {}; }}\n",
            c.unread_highlight
        ));
    }
    css
}

/// True if `s` is a non-empty color GTK can parse (keeps junk out of the CSS).
pub fn valid_color(s: &str) -> bool {
    !s.trim().is_empty() && gtk::gdk::RGBA::parse(s.trim()).is_ok()
}

/// Heuristic: does the active GTK theme look dark?
fn gtk_theme_prefers_dark() -> bool {
    if let Some(settings) = gtk::Settings::default() {
        if settings.is_gtk_application_prefer_dark_theme() {
            return true;
        }
        if let Some(name) = settings.gtk_theme_name() {
            if name.to_ascii_lowercase().contains("dark") {
                return true;
            }
        }
    }
    std::env::var("GTK_THEME")
        .map(|t| t.to_ascii_lowercase().contains("dark"))
        .unwrap_or(false)
}

/// Turn a Pango-style description ("JetBrains Mono Bold 11") into CSS.
fn font_to_css(desc: &str) -> String {
    let fd = gtk::pango::FontDescription::from_string(desc);
    let mut out = String::new();
    if let Some(f) = fd.family().filter(|f| !f.is_empty()) {
        out.push_str(&format!("font-family: \"{f}\", monospace;"));
    }
    let size = fd.size() / gtk::pango::SCALE;
    if size > 0 {
        out.push_str(&format!("font-size: {size}pt;"));
    }
    let weight = fd.weight();
    if weight != gtk::pango::Weight::Normal {
        out.push_str(&format!("font-weight: {};", weight.into_glib_weight()));
    }
    match fd.style() {
        gtk::pango::Style::Italic => out.push_str("font-style: italic;"),
        gtk::pango::Style::Oblique => out.push_str("font-style: oblique;"),
        _ => {}
    }
    out
}

trait WeightExt {
    fn into_glib_weight(self) -> i32;
}
impl WeightExt for gtk::pango::Weight {
    fn into_glib_weight(self) -> i32 {
        use gtk::pango::Weight::*;
        match self {
            Thin => 100,
            Ultralight => 200,
            Light | Semilight | Book => 300,
            Normal => 400,
            Medium => 500,
            Semibold => 600,
            Bold => 700,
            Ultrabold => 800,
            Heavy | Ultraheavy => 900,
            _ => 400,
        }
    }
}

/// Stable palette index for a nick.
pub fn nick_color_index(nick: &str, palette_len: usize) -> usize {
    if palette_len == 0 {
        return 0;
    }
    let mut h: u32 = 2166136261;
    for b in nick.to_ascii_lowercase().bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    (h as usize) % palette_len
}
