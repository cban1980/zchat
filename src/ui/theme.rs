//! Look & feel: themes, the generated stylesheet, user CSS and live reload.
//!
//! * A theme ([`super::themes`]) supplies every color: chat text, nick and
//!   mIRC palettes, hotlist/status bar, and the window chrome (mapped onto
//!   libadwaita's color variables, so header bars, popovers and dialogs follow).
//! * `appearance.theme` picks the slot: `dark` → `theme_name`, `light` →
//!   `theme_name_light`, `system` → whichever matches the desktop preference.
//! * `[appearance.colors]` values override the theme one by one.
//! * After the theme's own `css` come script CSS ([`add_css`]) and finally
//!   `~/.config/zchat/style.css` (user priority).
//! * Theme files and style.css are watched; saving re-applies immediately.
//!
//! Everything here runs on the GTK main thread.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use super::themes::{self, Registry, Theme, ThemeFile, Variant};
use super::window::{sys, sys_err, Engine, Shared};
use crate::config::{Appearance, Colors, ThemeMode, UiStyle};
use crate::event::NetId;

/// Layout rules. Every color is a theme-derived named color (`@zchat_*`,
/// defined in [`palette_css`]) or a libadwaita one the theme overrides.
const BASE_CSS: &str = r#"
/* ---- chat ---- */
.chat-pane { background-color: @zchat_chat_bg; }
.chat-view, .chat-view text { background-color: @zchat_chat_bg; color: @zchat_chat_fg; }
.chat-view text selection { background-color: @zchat_selection; }

/* ---- floating, rounded input bar ---- */
.input-bar {
    margin: 4px 14px 14px 14px;
    padding: 4px 6px;
    border-radius: 14px;
    background-color: @zchat_input_bg;
    color: @zchat_chat_fg;
    border: 1px solid @zchat_border;
    box-shadow: 0 1px 4px @zchat_shadow;
}
.input-bar:focus-within { border-color: alpha(@zchat_accent, 0.7); }
.input-bar entry.message-entry,
.input-bar entry.message-entry:focus-within {
    background: none;
    border: none;
    box-shadow: none;
    outline: none;
    min-height: 34px;
    padding-left: 2px;
    color: @zchat_chat_fg;
}
.input-bar button.circular { min-width: 32px; min-height: 32px; padding: 0; }
.nick-button {
    font-weight: 700;
    padding: 2px 10px;
    border-radius: 10px;
    color: @zchat_accent;
}

/* ---- script popups (Zchat.popup) ---- */
.script-popup {
    padding: 10px 12px 6px 14px;
    border-radius: 14px;
    /* Solid, not the input bar's translucent colour: nothing shows through. */
    background-color: mix(@zchat_chat_bg, @zchat_chat_fg, 0.07);
    color: @zchat_chat_fg;
    border: 1px solid alpha(@zchat_accent, 0.5);
    box-shadow: 0 4px 16px @zchat_shadow;
}
.drop-hint {
    padding: 18px 32px;
    border-radius: 14px;
    background-color: mix(@zchat_chat_bg, @zchat_chat_fg, 0.07);
    color: @zchat_chat_fg;
    border: 2px solid @zchat_accent;
    font-weight: 700;
}
.emoji-popup {
    border-radius: 10px;
    background-color: mix(@zchat_chat_bg, @zchat_chat_fg, 0.07);
    color: @zchat_chat_fg;
    border: 1px solid alpha(@zchat_accent, 0.5);
    box-shadow: 0 4px 16px @zchat_shadow;
}
.emoji-list { background: none; color: @zchat_chat_fg; padding: 4px; }
.emoji-list row { padding: 4px 8px; border-radius: 6px; min-height: 0; }
.emoji-list row:selected { background-color: alpha(@zchat_accent, 0.3); color: @zchat_chat_fg; }
.script-popup .popup-title { font-weight: 700; color: @zchat_accent; }
.script-popup .popup-body { color: @zchat_chat_fg; }
.script-popup .popup-body link { color: @zchat_accent; }
.script-popup .popup-hint { font-size: smaller; opacity: 0.6; }

/* ---- buffer sidebar ---- */
.buffer-list, .user-list { background: none; color: @zchat_sidebar_fg; }
.buffer-list { padding: 6px 6px 12px 6px; }
.buffer-list row { padding: 5px 10px; border-radius: 8px; margin: 1px 0; }
.buffer-list row:selected { background-color: @zchat_row_selected; color: @zchat_sidebar_fg; }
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
.buffer-list label.buf-name.unread { opacity: 1; font-weight: 700; color: @zchat_unread; }
.buffer-list row:selected label.buf-name { opacity: 1; }
.status-dot {
    min-width: 5px; min-height: 5px;
    border-radius: 99px;
    border: 2px solid alpha(@zchat_sidebar_fg, 0.45);
}
.status-dot.online { border-color: @zchat_online; background-color: @zchat_online; box-shadow: 0 0 6px alpha(@zchat_online, 0.6); }
.badge {
    font-size: 0.75em;
    font-weight: 800;
    min-width: 12px;
    padding: 1px 7px;
    border-radius: 99px;
    background-color: alpha(@zchat_sidebar_fg, 0.18);
    color: @zchat_sidebar_fg;
}
.badge.hl { background-color: @zchat_badge_hl_bg; color: @zchat_badge_hl_fg; }

/* ---- members ---- */
.members-pane { background-color: @zchat_sidebar_bg; color: @zchat_sidebar_fg; }
.members-title { padding: 14px 16px 6px 16px; opacity: 0.85; }
.user-list { padding: 0 6px 12px 6px; }
.user-list row { padding: 3px 8px; border-radius: 8px; }
.user-list row:selected { background-color: @zchat_row_selected; color: @zchat_sidebar_fg; }
.member-section {
    font-size: 0.72em;
    font-weight: 800;
    letter-spacing: 0.08em;
    opacity: 0.55;
    padding: 10px 4px 2px 4px;
}
.member-mode { font-weight: 800; opacity: 0.5; }

/* ---- resizable panes ---- */
.buflist-pane { background-color: @zchat_sidebar_bg; color: @zchat_sidebar_fg; }
paned.zpane > separator {
    min-width: 1px;
    background-color: @zchat_border;
    /* invisible grab area wider than the drawn line */
    margin: 0 -3px;
    padding: 0 3px;
    background-clip: content-box;
}
paned.zpane > separator:hover { background-color: alpha(@zchat_accent, 0.6); }

/* ---- status bar ---- */
.status-bar {
    padding: 3px 12px;
    font-size: 0.9em;
    background-color: @zchat_bar_bg;
    color: @zchat_bar_fg;
    border-top: 1px solid @zchat_border;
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
.style-weechat .buffer-list row:selected { background-color: alpha(@zchat_accent_bg, 0.35); }
.style-weechat .members-title { padding: 6px 10px 2px 10px; font-size: 0.85em; }
.style-weechat .user-list { padding: 0 2px; }
.style-weechat .user-list row { padding: 0 8px; border-radius: 0; min-height: 0; }
.style-weechat .member-section { padding: 6px 4px 0 4px; }
.style-weechat .input-bar {
    margin: 0; border-radius: 0; border: none; box-shadow: none;
    border-top: 1px solid @zchat_border;
    background-color: @zchat_input_flat_bg;
    padding: 2px 6px 2px 0;
}
.style-weechat .nick-button { padding: 2px 4px 2px 8px; border-radius: 0; }
.style-weechat .status-bar { border-top: none; }

/* ---- Preferences theme gallery ---- */
.theme-card { padding: 6px; border-radius: 12px; border: 2px solid transparent; }
.theme-card.selected-theme { border-color: @zchat_accent; }
.theme-swatch { border-radius: 8px; }
"#;

/// Theme color key → the libadwaita CSS variables / named colors it sets.
const ADW_MAP: &[(&str, &[&str])] = &[
    ("window_background", &["window-bg-color", "dialog-bg-color"]),
    (
        "window_foreground",
        &[
            "window-fg-color",
            "dialog-fg-color",
            "card-fg-color",
            "popover-fg-color",
        ],
    ),
    ("background", &["view-bg-color"]),
    ("foreground", &["view-fg-color"]),
    (
        "sidebar_background",
        &[
            "sidebar-bg-color",
            "sidebar-backdrop-color",
            "secondary-sidebar-bg-color",
            "secondary-sidebar-backdrop-color",
        ],
    ),
    (
        "sidebar_foreground",
        &["sidebar-fg-color", "secondary-sidebar-fg-color"],
    ),
    (
        "headerbar_background",
        &["headerbar-bg-color", "headerbar-backdrop-color"],
    ),
    ("headerbar_foreground", &["headerbar-fg-color"]),
    ("input_background", &["card-bg-color"]),
    (
        "popover_background",
        &["popover-bg-color", "dialog-bg-color"],
    ),
    ("accent", &["accent-bg-color", "accent-color"]),
    ("accent_foreground", &["accent-fg-color"]),
    ("border", &["border-color", "borders"]),
    ("success", &["success-color", "success-bg-color"]),
    ("warning", &["warning-color", "warning-bg-color"]),
    (
        "error",
        &[
            "error-color",
            "error-bg-color",
            "destructive-color",
            "destructive-bg-color",
        ],
    ),
];

struct Ctx {
    registry: Registry,
    /// The appearance last applied (re-applied on file changes).
    app: Option<Appearance>,
    theme: Rc<Theme>,
    base: Rc<Colors>,
    effective: Rc<Colors>,
    script_css: Vec<(String, String)>,
    provider: Option<gtk::CssProvider>,
    user_provider: Option<gtk::CssProvider>,
    monitors: Vec<gio::FileMonitor>,
    hook: Option<Rc<dyn Fn()>>,
}

impl Ctx {
    fn new() -> Ctx {
        let registry = Registry::load(&themes::themes_dir());
        for e in &registry.errors {
            log::warn!("theme: {e}");
        }
        let theme = Rc::new(registry.get_or_default("", Variant::Dark));
        let base = Rc::new(theme.colors.clone());
        Ctx {
            registry,
            app: None,
            effective: base.clone(),
            base,
            theme,
            script_css: Vec::new(),
            provider: None,
            user_provider: None,
            monitors: Vec::new(),
            hook: None,
        }
    }
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
    static RELOAD: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    static REFRESH_PENDING: Cell<bool> = const { Cell::new(false) };
}

fn with<R>(f: impl FnOnce(&mut Ctx) -> R) -> R {
    CTX.with(|c| {
        let mut c = c.borrow_mut();
        let first = c.is_none();
        let ctx = c.get_or_insert_with(Ctx::new);
        let r = f(ctx);
        drop(c);
        if first {
            start_watching();
        }
        r
    })
}

// =========================================================================
// Applying
// =========================================================================

/// Apply the theme, overrides and stylesheets for `app`. Safe to call
/// repeatedly (Preferences, /theme, reloads) — everything reloads in place.
/// Doesn't re-render existing chat text; see [`preview`] for that.
pub fn apply(app: &Appearance) {
    let style = adw::StyleManager::default();
    // In "system" mode let libadwaita (or our GTK-theme heuristic) decide
    // first, then pick the slot that matches.
    if app.theme == ThemeMode::System {
        style.set_color_scheme(
            if !style.system_supports_color_schemes() && gtk_theme_prefers_dark() {
                adw::ColorScheme::PreferDark
            } else {
                adw::ColorScheme::Default
            },
        );
    }
    let dark_slot = match app.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => style.is_dark(),
    };
    let theme = with(|c| {
        let (name, variant) = if dark_slot {
            (&app.theme_name, Variant::Dark)
        } else {
            (&app.theme_name_light, Variant::Light)
        };
        if !name.trim().is_empty() && c.registry.get(name).is_none() {
            log::warn!("theme {name:?} not found; using the default");
        }
        Rc::new(c.registry.get_or_default(name, variant))
    });
    if app.theme != ThemeMode::System {
        style.set_color_scheme(match theme.variant {
            Variant::Dark => adw::ColorScheme::ForceDark,
            Variant::Light => adw::ColorScheme::ForceLight,
        });
    }

    let base = Rc::new(theme.colors.clone());
    let effective = Rc::new(app.colors.over(&base));
    let (css, provider, user_provider) = with(|c| {
        let mut css = build_css(app, &theme, &effective);
        for (id, extra) in &c.script_css {
            css.push_str(&format!("\n/* script: {id} */\n{extra}\n"));
        }
        let provider = c
            .provider
            .get_or_insert_with(|| new_provider(gtk::STYLE_PROVIDER_PRIORITY_APPLICATION))
            .clone();
        let user_provider = c
            .user_provider
            .get_or_insert_with(|| new_provider(gtk::STYLE_PROVIDER_PRIORITY_USER))
            .clone();
        c.theme = theme.clone();
        c.base = base;
        c.effective = effective;
        c.app = Some(app.clone());
        (css, provider, user_provider)
    });
    provider.load_from_string(&css);
    let user_css = std::fs::read_to_string(themes::user_css_path()).unwrap_or_default();
    user_provider.load_from_string(&user_css);
}

/// [`apply`] and then re-render open buffers, lists and the status bar
/// (via the hook the main window registers).
pub fn preview(app: &Appearance) {
    apply(app);
    schedule_refresh();
}

/// The main window's "re-render everything with the current colors" hook.
pub fn set_refresh_hook(f: impl Fn() + 'static) {
    with(|c| c.hook = Some(Rc::new(f)));
}

fn schedule_refresh() {
    if REFRESH_PENDING.replace(true) {
        return;
    }
    glib::idle_add_local_once(|| {
        REFRESH_PENDING.set(false);
        let hook = with(|c| c.hook.clone());
        if let Some(h) = hook {
            h();
        }
    });
}

/// Re-apply the last appearance (after a registry or CSS change).
fn reapply() {
    if let Some(app) = with(|c| c.app.clone()) {
        preview(&app);
    }
}

/// Re-read theme files and style.css from disk and re-apply. Returns
/// problems found in theme files.
pub fn reload() -> Vec<String> {
    let errors = with(|c| {
        let mut fresh = Registry::load(&themes::themes_dir());
        fresh.take_scripts_from(&c.registry);
        c.registry = fresh;
        c.registry.errors.clone()
    });
    for e in &errors {
        log::warn!("theme: {e}");
    }
    reapply();
    errors
}

/// Debounced [`reload`] (editors write files in several steps).
fn request_reload() {
    RELOAD.with(|r| {
        if let Some(id) = r.borrow_mut().take() {
            id.remove();
        }
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(250), || {
            RELOAD.with(|r| r.borrow_mut().take());
            reload();
        });
        *r.borrow_mut() = Some(id);
    });
}

/// Watch the themes folder, style.css and the desktop dark/light switch.
fn start_watching() {
    let dir = themes::themes_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut monitors = Vec::new();
    match gio::File::for_path(&dir)
        .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
    {
        Ok(m) => monitors.push(m),
        Err(e) => log::warn!("cannot watch {}: {e}", dir.display()),
    }
    match gio::File::for_path(themes::user_css_path())
        .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
    {
        Ok(m) => monitors.push(m),
        Err(e) => log::warn!("cannot watch style.css: {e}"),
    }
    for m in &monitors {
        m.connect_changed(|_, _, _, ev| {
            if matches!(
                ev,
                gio::FileMonitorEvent::ChangesDoneHint
                    | gio::FileMonitorEvent::Created
                    | gio::FileMonitorEvent::Deleted
                    | gio::FileMonitorEvent::Changed
                    | gio::FileMonitorEvent::MovedIn
                    | gio::FileMonitorEvent::MovedOut
                    | gio::FileMonitorEvent::Renamed
            ) {
                request_reload();
            }
        });
    }
    CTX.with(|c| {
        if let Some(c) = c.borrow_mut().as_mut() {
            c.monitors = monitors;
        }
    });
    adw::StyleManager::default().connect_dark_notify(|_| {
        let system = with(|c| c.app.as_ref().is_some_and(|a| a.theme == ThemeMode::System));
        if system {
            glib::idle_add_local_once(reapply);
        }
    });
}

fn new_provider(priority: u32) -> gtk::CssProvider {
    let p = gtk::CssProvider::new();
    p.connect_parsing_error(|_, section, err| {
        log::warn!("CSS {}: {err}", section.to_str());
    });
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &p, priority);
    }
    p
}

// =========================================================================
// Queries (used by the window, Preferences and the Ruby API)
// =========================================================================

/// Effective colors: the active theme with `[appearance.colors]` on top.
pub fn colors() -> Rc<Colors> {
    with(|c| c.effective.clone())
}

/// The active theme's own colors (no user overrides).
pub fn base_colors() -> Rc<Colors> {
    with(|c| c.base.clone())
}

/// The active theme.
pub fn current() -> Rc<Theme> {
    with(|c| c.theme.clone())
}

/// Every known theme (built-in, user files, script-defined).
pub fn all() -> Vec<Rc<Theme>> {
    with(|c| c.registry.all())
}

pub fn find(name: &str) -> Option<Theme> {
    with(|c| c.registry.get(name))
}

/// Register (or replace) a theme from a script. Re-applies if it's active.
pub fn define(id: String, file: ThemeFile) {
    let active = with(|c| {
        c.registry.upsert(id.clone(), file, themes::Source::Script);
        c.theme.id == id
    });
    if active {
        reapply();
    }
}

/// Add (or replace) a named block of script CSS.
pub fn add_css(id: &str, css: &str) {
    with(|c| {
        c.script_css.retain(|(i, _)| i != id);
        c.script_css.push((id.to_string(), css.to_string()));
    });
    reapply();
}

/// Remove a block added with [`add_css`]. Returns whether it existed.
pub fn remove_css(id: &str) -> bool {
    let removed = with(|c| {
        let before = c.script_css.len();
        c.script_css.retain(|(i, _)| i != id);
        before != c.script_css.len()
    });
    if removed {
        reapply();
    }
    removed
}

/// Ids of script CSS blocks.
fn css_ids() -> Vec<String> {
    with(|c| c.script_css.iter().map(|(i, _)| i.clone()).collect())
}

// =========================================================================
// Stylesheet generation
// =========================================================================

/// `@define-color`s + libadwaita variables for the theme's colors.
fn palette_css(c: &Colors) -> String {
    let set = |s: &str| valid_color(s).then(|| s.trim().to_string());
    let mut root = String::new();
    let mut named = String::new();
    for (key, targets) in ADW_MAP {
        let Some(v) = c.get(key).and_then(|s| set(s)) else {
            continue;
        };
        for t in *targets {
            root.push_str(&format!("  --{t}: {v};\n"));
            named.push_str(&format!("@define-color {} {v};\n", t.replace('-', "_")));
        }
    }
    // Header/sidebar text follows the window text unless set separately.
    if let Some(fg) = set(&c.window_foreground) {
        for (key, targets) in [
            (
                "sidebar_foreground",
                &["sidebar-fg-color", "secondary-sidebar-fg-color"][..],
            ),
            ("headerbar_foreground", &["headerbar-fg-color"][..]),
        ] {
            if c.get(key).and_then(|s| set(s)).is_none() {
                for t in targets {
                    root.push_str(&format!("  --{t}: {fg};\n"));
                    named.push_str(&format!("@define-color {} {fg};\n", t.replace('-', "_")));
                }
            }
        }
    }
    let pick = |v: &str, fallback: &str| set(v).unwrap_or_else(|| fallback.to_string());
    let zchat = [
        ("chat_bg", pick(&c.background, "@view_bg_color")),
        ("chat_fg", pick(&c.foreground, "@view_fg_color")),
        (
            "selection",
            pick(&c.selection, "alpha(@accent_bg_color, 0.35)"),
        ),
        ("accent", pick(&c.accent, "@accent_color")),
        ("accent_bg", pick(&c.accent, "@accent_bg_color")),
        (
            "sidebar_bg",
            pick(&c.sidebar_background, "@sidebar_bg_color"),
        ),
        (
            "sidebar_fg",
            set(&c.sidebar_foreground)
                .or_else(|| set(&c.window_foreground))
                .unwrap_or_else(|| "@window_fg_color".into()),
        ),
        (
            "row_selected",
            pick(&c.selection, "alpha(@accent_bg_color, 0.25)"),
        ),
        (
            "input_bg",
            pick(&c.input_background, "alpha(@card_bg_color, 0.9)"),
        ),
        ("input_flat_bg", pick(&c.input_background, "@zchat_chat_bg")),
        ("border", pick(&c.border, "alpha(@borders, 0.8)")),
        ("shadow", "alpha(black, 0.18)".into()),
        (
            "bar_bg",
            pick(&c.bar_background, "alpha(@window_fg_color, 0.06)"),
        ),
        ("bar_fg", pick(&c.bar_foreground, "@window_fg_color")),
        ("unread", pick(&c.unread, "@zchat_sidebar_fg")),
        ("badge_hl_bg", pick(&c.unread_highlight, "@zchat_accent_bg")),
        (
            "badge_hl_fg",
            pick(&c.accent_foreground, "@accent_fg_color"),
        ),
        ("online", pick(&c.success, "@success_color")),
    ];
    for (name, value) in zchat {
        named.push_str(&format!("@define-color zchat_{name} {value};\n"));
    }
    if root.is_empty() {
        named
    } else {
        format!(":root {{\n{root}}}\n{named}")
    }
}

fn build_css(app: &Appearance, theme: &Theme, c: &Colors) -> String {
    let mut css = palette_css(c);
    css.push_str(BASE_CSS);
    // Header bars inside a ToolbarView are flat (window-colored) unless
    // the theme gives them their own color.
    if valid_color(&c.headerbar_background) {
        css.push_str(&format!(
            "toolbarview > .top-bar {{ background-color: {}; }}\n",
            c.headerbar_background.trim()
        ));
    }
    if valid_color(&c.headerbar_foreground) {
        css.push_str(&format!(
            "toolbarview > .top-bar, toolbarview > .top-bar headerbar {{ color: {}; }}\n",
            c.headerbar_foreground.trim()
        ));
    }

    // Fonts: the user's choice, else the theme's, else the defaults.
    let default_chat = Appearance::default().chat_font;
    let chat_font = if (app.chat_font.trim().is_empty() || app.chat_font == default_chat)
        && !theme.fonts.chat.is_empty()
    {
        theme.fonts.chat.clone()
    } else if app.chat_font.trim().is_empty() {
        default_chat
    } else {
        app.chat_font.clone()
    };
    css.push_str(&format!(".chat-view {{ {} }}\n", font_to_css(&chat_font)));
    let input_font = [&app.input_font, &theme.fonts.input, &chat_font]
        .into_iter()
        .find(|f| !f.trim().is_empty())
        .cloned()
        .unwrap_or_default();
    css.push_str(&format!(
        ".input-bar entry {{ {} }}\n",
        font_to_css(&input_font)
    ));
    let list_font = if !app.list_font.trim().is_empty() {
        app.list_font.clone()
    } else if !theme.fonts.list.trim().is_empty() {
        theme.fonts.list.clone()
    } else if app.layout.style == UiStyle::Weechat {
        chat_font.clone()
    } else {
        String::new()
    };
    if !list_font.trim().is_empty() {
        let f = font_to_css(&list_font);
        css.push_str(&format!(".status-bar {{ {f} }}\n"));
        css.push_str(&format!(
            ".buffer-list row label.buf-name, .user-list row label {{ {f} }}\n"
        ));
    }

    if !theme.css.trim().is_empty() {
        css.push_str(&format!("\n/* theme: {} */\n{}\n", theme.id, theme.css));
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

// =========================================================================
// /theme
// =========================================================================

/// `/theme [name|list|reload|info|css]`
pub(super) fn command(state: &Shared, engine: &Engine, net: NetId, buffer: &str, args: &str) {
    let say = |t: &str| sys(state, net, buffer, t);
    let arg = args.trim();
    match arg.to_ascii_lowercase().as_str() {
        "" | "info" => {
            let t = current();
            let a = state.borrow().config.appearance.clone();
            say(&format!(
                "Theme: {} ({}, {}{}){}",
                t.name,
                t.id,
                t.variant.label(),
                if t.author.is_empty() {
                    String::new()
                } else {
                    format!(", by {}", t.author)
                },
                if t.description.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", t.description)
                },
            ));
            say(&format!(
                "Mode: {} · dark theme: {} · light theme: {}{}",
                a.theme.label(),
                or_default(&a.theme_name, themes::DEFAULT_DARK),
                or_default(&a.theme_name_light, themes::DEFAULT_LIGHT),
                if a.colors.is_empty() {
                    ""
                } else {
                    " · with color overrides"
                },
            ));
            say("Use /theme list, /theme <name>, /theme reload. User themes: ~/.config/zchat/themes/*.toml, extra CSS: ~/.config/zchat/style.css");
        }
        "list" | "ls" => {
            let cur = current().id.clone();
            for t in all() {
                say(&format!(
                    "{} {:<18} {:<20} {} · {}",
                    if t.id == cur { "*" } else { " " },
                    t.id,
                    t.name,
                    t.variant.label(),
                    t.source.label()
                ));
            }
        }
        "reload" => {
            let errors = reload();
            if errors.is_empty() {
                say("Themes and style.css reloaded.");
            } else {
                for e in errors {
                    sys_err(state, net, buffer, &format!("theme: {e}"));
                }
            }
        }
        "css" => {
            let ids = css_ids();
            say(&if ids.is_empty() {
                "No script CSS loaded.".to_string()
            } else {
                format!("Script CSS: {}", ids.join(", "))
            });
        }
        _ => {
            let Some(t) = find(arg) else {
                return sys_err(
                    state,
                    net,
                    buffer,
                    &format!("No theme called \u{201c}{arg}\u{201d} — see /theme list"),
                );
            };
            let mut cfg = state.borrow().config.clone();
            themes::select_into(&mut cfg.appearance, &t);
            super::window::apply_config(state, engine, cfg);
            say(&format!("Theme set to {} ({}).", t.name, t.variant.label()));
        }
    }
}

fn or_default<'a>(v: &'a str, d: &'a str) -> &'a str {
    if v.trim().is_empty() {
        d
    } else {
        v
    }
}
