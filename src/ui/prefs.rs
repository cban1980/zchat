//! The Preferences dialog. It edits every field of [`Config`].
//!
//! The dialog works on a private copy of the config (`Rc<RefCell<Config>>`).
//! Every widget writes into that copy as it changes. When the dialog is
//! closed, the copy is handed to the caller's `on_apply` callback, but only
//! if it differs from the config the dialog was opened with. Saving to disk
//! and live-applying are the caller's job.

#![allow(clippy::type_complexity, clippy::needless_range_loop)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};

use crate::config::{
    Colors, Config, IpFamily, MenuItem, Menus, Network, ProxyType, SaslMechanism, ServerAddr,
    TlsVerify, TlsVersion, COMMON_ENCODINGS, DEFAULT_CAPS,
};

type Cfg = Rc<RefCell<Config>>;
type Refreshers = Rc<RefCell<Vec<Box<dyn Fn()>>>>;

/// Accessor for a global config field: `g!(identity.nick)`.
macro_rules! g {
    ($($path:tt)+) => {
        |c: &mut Config| Some(&mut c.$($path)+)
    };
}

/// Accessor for a field of network `idx`: `nf!(idx, host)`.
/// Yields `None` if the network no longer exists.
macro_rules! nf {
    ($idx:ident, $field:ident) => {
        move |c: &mut Config| c.networks.get_mut($idx).map(|n| &mut n.$field)
    };
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Open the Preferences dialog over `parent` on `page`: "general", "networks",
/// "appearance", "behavior", "logging" or "menus". Unknown names open General.
pub fn present_page(
    parent: &impl IsA<gtk::Widget>,
    config: &Config,
    page: &str,
    on_apply: impl Fn(Config) + 'static,
) {
    let built = build(config, on_apply);
    built.dialog.set_visible_page_name(page_name(page));
    built.dialog.present(Some(parent));
}

/// Like [`present_page`], but opens straight into the settings of the network
/// called `network_name` (case-insensitive). Opens the Networks page if no
/// such network exists.
pub fn present_network(
    parent: &impl IsA<gtk::Widget>,
    config: &Config,
    network_name: &str,
    on_apply: impl Fn(Config) + 'static,
) {
    let built = build(config, on_apply);
    built.dialog.set_visible_page_name("networks");
    built.dialog.present(Some(parent));
    let idx = config
        .networks
        .iter()
        .position(|n| n.name.eq_ignore_ascii_case(network_name));
    if let Some(idx) = idx {
        open_network(&built.networks, idx);
    }
}

fn page_name(page: &str) -> &'static str {
    match page {
        "networks" => "networks",
        "appearance" => "appearance",
        "layout" => "layout",
        "behavior" | "behaviour" => "behavior",
        "logging" | "scripts" => "logging",
        "menus" => "menus",
        _ => "general",
    }
}

struct Built {
    dialog: adw::PreferencesDialog,
    networks: Rc<NetCtx>,
}

fn build(config: &Config, on_apply: impl Fn(Config) + 'static) -> Built {
    let original = config.clone();
    let cfg: Cfg = Rc::new(RefCell::new(config.clone()));

    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Preferences");
    dialog.set_search_enabled(true);

    let (networks_page, networks) = networks_page(&dialog, &cfg);
    let pages = [
        ("general", general_page(&cfg)),
        ("networks", networks_page),
        ("appearance", appearance_page(&dialog, &cfg)),
        ("layout", layout_page(&cfg)),
        ("behavior", behavior_page(&cfg)),
        ("logging", logging_scripts_page(&cfg)),
        ("menus", menus_page(&dialog, &cfg)),
        ("bouncer", super::prefs_bouncer::page(&dialog, &cfg)),
    ];
    for (name, page) in pages {
        page.set_name(Some(name));
        dialog.add(&page);
    }

    let applied = Cell::new(false);
    let cfg_c = cfg.clone();
    dialog.connect_closed(move |_| {
        if applied.replace(true) {
            return;
        }
        let edited = cfg_c.borrow().clone();
        if edited != original {
            on_apply(edited);
        }
    });

    Built { dialog, networks }
}

// ---------------------------------------------------------------------------
// Generic helpers
// ---------------------------------------------------------------------------

/// Pins a closure to the higher-ranked accessor signature (needed when an
/// accessor is stored in a `let` before use).
fn accessor<T, F: Fn(&mut Config) -> Option<&mut T>>(f: F) -> F {
    f
}

fn read<T: Clone>(cfg: &Cfg, f: &impl Fn(&mut Config) -> Option<&mut T>) -> Option<T> {
    f(&mut cfg.borrow_mut()).map(|v| v.clone())
}

fn write<T>(cfg: &Cfg, f: &impl Fn(&mut Config) -> Option<&mut T>, value: T) {
    if let Some(slot) = f(&mut cfg.borrow_mut()) {
        *slot = value;
    }
}

fn page(title: &str, icon: &str) -> adw::PreferencesPage {
    adw::PreferencesPage::builder()
        .title(title)
        .icon_name(icon)
        .build()
}

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    // Titles and descriptions are parsed as markup: escape "&", "<host>"…
    let g = adw::PreferencesGroup::builder().title(esc(title)).build();
    if let Some(d) = description {
        g.set_description(Some(&esc(d)));
    }
    g
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn root_window(w: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    w.as_ref().root().and_downcast::<gtk::Window>()
}

/// Ask for confirmation, then run `on_confirm` if the user agrees.
fn confirm(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    action: &str,
    on_confirm: impl Fn() + 'static,
) {
    confirm_or_cancel(parent, heading, body, action, on_confirm, || {});
}

/// Like [`confirm`], but `on_cancel` runs if the user declines or closes the alert.
fn confirm_or_cancel(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    action: &str,
    on_confirm: impl Fn() + 'static,
    on_cancel: impl Fn() + 'static,
) {
    let alert = adw::AlertDialog::new(Some(heading), Some(body));
    alert.add_responses(&[("cancel", "Cancel"), ("confirm", action)]);
    alert.set_response_appearance("confirm", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    alert.connect_response(None, move |_, response| {
        if response == "confirm" {
            on_confirm();
        } else {
            on_cancel();
        }
    });
    alert.present(Some(parent));
}

/// A text row. Without a hint it's an `adw::EntryRow`; with a hint it's an
/// `adw::ActionRow` (hint as subtitle) with an entry suffix. `suffix` can
/// add an extra widget that acts on the editable, such as a folder picker.
fn text_row_raw(
    title: &str,
    hint: Option<&str>,
    initial: &str,
    on_change: impl Fn(String) + 'static,
    suffix: Option<&dyn Fn(&gtk::Editable) -> gtk::Widget>,
) -> gtk::Widget {
    match hint {
        None => {
            let row = adw::EntryRow::builder().title(title).text(initial).build();
            let editable = row.clone().upcast::<gtk::Editable>();
            if let Some(make) = suffix {
                row.add_suffix(&make(&editable));
            }
            row.connect_changed(move |e| on_change(e.text().to_string()));
            row.upcast()
        }
        Some(hint) => {
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(hint)
                .use_markup(false)
                .build();
            let entry = gtk::Entry::builder()
                .text(initial)
                .valign(gtk::Align::Center)
                .width_chars(20)
                .build();
            row.add_suffix(&entry);
            let editable = entry.clone().upcast::<gtk::Editable>();
            if let Some(make) = suffix {
                row.add_suffix(&make(&editable));
            }
            entry.connect_changed(move |e| on_change(e.text().to_string()));
            row.upcast()
        }
    }
}

/// A text row bound to a `String` field.
fn text_row<A>(cfg: &Cfg, title: &str, hint: Option<&str>, f: A) -> gtk::Widget
where
    A: Fn(&mut Config) -> Option<&mut String> + 'static,
{
    let initial = read(cfg, &f).unwrap_or_default();
    let cfg = cfg.clone();
    text_row_raw(title, hint, &initial, move |s| write(&cfg, &f, s), None)
}

/// A text row bound to a `Vec<String>` field, edited as a comma-separated list.
fn list_row<A>(cfg: &Cfg, title: &str, hint: Option<&str>, f: A) -> gtk::Widget
where
    A: Fn(&mut Config) -> Option<&mut Vec<String>> + 'static,
{
    let initial = read(cfg, &f).unwrap_or_default().join(", ");
    let cfg = cfg.clone();
    text_row_raw(
        title,
        hint,
        &initial,
        move |s| write(&cfg, &f, split_list(&s)),
        None,
    )
}

/// What a [`path_row`] picks.
#[derive(Clone, Copy)]
enum PathKind {
    Folder,
    PemFile,
}

fn pem_file_dialog(title: &str) -> gtk::FileDialog {
    let pem = gtk::FileFilter::new();
    pem.set_name(Some("PEM files"));
    for pattern in ["*.pem", "*.crt", "*.cer", "*.key"] {
        pem.add_pattern(pattern);
    }
    let all = gtk::FileFilter::new();
    all.set_name(Some("All files"));
    all.add_pattern("*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&pem);
    filters.append(&all);
    gtk::FileDialog::builder()
        .title(title)
        .modal(true)
        .filters(&filters)
        .default_filter(&pem)
        .build()
}

/// A path text row with a picker button and a clear button.
fn path_row<A>(cfg: &Cfg, title: &str, hint: Option<&str>, kind: PathKind, f: A) -> gtk::Widget
where
    A: Fn(&mut Config) -> Option<&mut String> + 'static,
{
    let initial = read(cfg, &f).unwrap_or_default();
    let cfg = cfg.clone();
    let dialog_title = title.to_string();
    let make_buttons = move |editable: &gtk::Editable| -> gtk::Widget {
        let (icon, tip) = match kind {
            PathKind::Folder => ("folder-open-symbolic", "Choose folder…"),
            PathKind::PemFile => ("document-open-symbolic", "Choose file…"),
        };
        let pick = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tip)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text("Clear")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let editable = editable.clone();
            let dialog_title = dialog_title.clone();
            pick.connect_clicked(move |b| {
                let editable = editable.clone();
                let done = move |res: Result<gio::File, glib::Error>| {
                    if let Some(path) = res.ok().and_then(|f| f.path()) {
                        editable.set_text(&path.to_string_lossy());
                    }
                };
                let parent = root_window(b);
                match kind {
                    PathKind::Folder => gtk::FileDialog::builder()
                        .title(dialog_title.as_str())
                        .modal(true)
                        .build()
                        .select_folder(parent.as_ref(), None::<&gio::Cancellable>, done),
                    PathKind::PemFile => pem_file_dialog(&dialog_title).open(
                        parent.as_ref(),
                        None::<&gio::Cancellable>,
                        done,
                    ),
                }
            });
        }
        {
            let editable = editable.clone();
            clear.connect_clicked(move |_| editable.set_text(""));
        }
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bx.append(&pick);
        bx.append(&clear);
        bx.upcast()
    };
    text_row_raw(
        title,
        hint,
        &initial,
        move |s| write(&cfg, &f, s),
        Some(&make_buttons),
    )
}

/// A password row bound to an `Option<String>` field (empty = `None`).
fn password_row<A>(cfg: &Cfg, title: &str, f: A) -> adw::PasswordEntryRow
where
    A: Fn(&mut Config) -> Option<&mut Option<String>> + 'static,
{
    let initial = read(cfg, &f).flatten().unwrap_or_default();
    let row = adw::PasswordEntryRow::builder()
        .title(title)
        .text(initial)
        .build();
    let cfg = cfg.clone();
    row.connect_changed(move |e| {
        let text = e.text().to_string();
        write(&cfg, &f, if text.is_empty() { None } else { Some(text) });
    });
    row
}

fn switch_row<A>(cfg: &Cfg, title: &str, hint: Option<&str>, f: A) -> adw::SwitchRow
where
    A: Fn(&mut Config) -> Option<&mut bool> + 'static,
{
    let row = adw::SwitchRow::builder()
        .title(title)
        .active(read(cfg, &f).unwrap_or_default())
        .build();
    if let Some(h) = hint {
        row.set_subtitle(&esc(h));
    }
    let cfg = cfg.clone();
    row.connect_active_notify(move |r| write(&cfg, &f, r.is_active()));
    row
}

/// Numeric types that can be edited with a spin row.
trait Num: Copy + Default + 'static {
    fn to_f64(self) -> f64;
    fn from_f64(v: f64) -> Self;
}

macro_rules! impl_num {
    ($($t:ty),*) => {
        $(impl Num for $t {
            fn to_f64(self) -> f64 { self as f64 }
            fn from_f64(v: f64) -> Self { v.round() as $t }
        })*
    };
}
impl_num!(u16, u32, u64, i32, usize);

fn spin_row<T, A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    (min, max, step): (f64, f64, f64),
    f: A,
) -> adw::SpinRow
where
    T: Num,
    A: Fn(&mut Config) -> Option<&mut T> + 'static,
{
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_digits(0);
    if let Some(h) = hint {
        row.set_subtitle(&esc(h));
    }
    row.set_value(read(cfg, &f).unwrap_or_default().to_f64());
    let cfg = cfg.clone();
    row.connect_value_notify(move |r| write(&cfg, &f, T::from_f64(r.value())));
    row
}

fn combo_row<E, A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    all: &'static [E],
    label: fn(E) -> &'static str,
    f: A,
) -> adw::ComboRow
where
    E: Copy + PartialEq + 'static,
    A: Fn(&mut Config) -> Option<&mut E> + 'static,
{
    let labels: Vec<&str> = all.iter().map(|e| label(*e)).collect();
    let current = read(cfg, &f);
    let selected = current
        .and_then(|c| all.iter().position(|e| *e == c))
        .unwrap_or(0) as u32;
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&labels))
        .selected(selected)
        .build();
    if let Some(h) = hint {
        row.set_subtitle(&esc(h));
    }
    let cfg = cfg.clone();
    row.connect_selected_notify(move |r| {
        if let Some(e) = all.get(r.selected() as usize) {
            write(&cfg, &f, *e);
        }
    });
    row
}

// ---------------------------------------------------------------------------
// Color & font helpers
// ---------------------------------------------------------------------------

fn rgba_to_css(c: &gdk::RGBA) -> String {
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (to8(c.red()), to8(c.green()), to8(c.blue()));
    if c.alpha() >= 0.999 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgba({r},{g},{b},{:.2})", c.alpha())
    }
}

fn css_to_rgba(s: &str) -> gdk::RGBA {
    gdk::RGBA::parse(s.trim()).unwrap_or(gdk::RGBA::TRANSPARENT)
}

fn color_button() -> gtk::ColorDialogButton {
    let dialog = gtk::ColorDialog::builder()
        .with_alpha(true)
        .modal(true)
        .build();
    let button = gtk::ColorDialogButton::new(Some(dialog));
    button.set_valign(gtk::Align::Center);
    button
}

/// A row with a color button bound to a CSS color `String`. If
/// `allow_empty`, a flat button resets the field to "" (follow the theme).
/// The row's refresh closure is added to `refreshers` so a reset can update
/// it.
fn color_row<A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    allow_empty: bool,
    refreshers: &Refreshers,
    f: A,
) -> adw::ActionRow
where
    A: Fn(&mut Config) -> Option<&mut String> + 'static,
{
    let f = Rc::new(f);
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    let button = color_button();
    let guard = Rc::new(Cell::new(false));

    let hint = hint.map(String::from);
    let set_subtitle = {
        let row = row.clone();
        move |value: &str| {
            let v = if value.is_empty() {
                "Theme default"
            } else {
                value
            };
            match &hint {
                Some(h) => row.set_subtitle(&format!("{h} · {v}")),
                None => row.set_subtitle(v),
            }
        }
    };
    let set_subtitle = Rc::new(set_subtitle);

    let refresh = {
        let cfg = cfg.clone();
        let f = f.clone();
        let button = button.clone();
        let guard = guard.clone();
        let set_subtitle = set_subtitle.clone();
        move || {
            let value = read(&cfg, &*f).unwrap_or_default();
            let shown = if value.is_empty() {
                // Not overridden: show the active theme's color.
                let mut tc = Config::default();
                tc.appearance.colors = (*super::theme::base_colors()).clone();
                f(&mut tc).cloned().unwrap_or_default()
            } else {
                value.clone()
            };
            guard.set(true);
            button.set_rgba(&css_to_rgba(&shown));
            guard.set(false);
            set_subtitle(&value);
        }
    };
    refresh();

    {
        let cfg = cfg.clone();
        let f = f.clone();
        let guard = guard.clone();
        let set_subtitle = set_subtitle.clone();
        button.connect_rgba_notify(move |b| {
            if guard.get() {
                return;
            }
            let css = rgba_to_css(&b.rgba());
            write(&cfg, &*f, css.clone());
            set_subtitle(&css);
        });
    }

    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));

    // Every color can follow the theme now; `allow_empty` is kept for callers.
    let _ = allow_empty;
    {
        let reset = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text("Reset to theme")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let cfg = cfg.clone();
        let refresh = refresh.clone();
        reset.connect_clicked(move |_| {
            write(&cfg, &*f, String::new());
            refresh();
        });
        row.add_suffix(&reset);
    }

    refreshers.borrow_mut().push(Box::new(refresh));
    row
}

/// Which color palette a flowbox edits.
#[derive(Clone, Copy)]
enum Palette {
    Nicks,
    Mirc,
}

const MIRC_NAMES: [&str; 16] = [
    "White",
    "Black",
    "Navy",
    "Green",
    "Red",
    "Maroon",
    "Purple",
    "Orange",
    "Yellow",
    "Light green",
    "Teal",
    "Cyan",
    "Blue",
    "Pink",
    "Grey",
    "Light grey",
];

fn palette_vec(c: &mut Config, p: Palette) -> &mut Vec<String> {
    let theme = theme_palette(p);
    let v = match p {
        Palette::Nicks => &mut c.appearance.colors.nicks,
        Palette::Mirc => &mut c.appearance.colors.mirc,
    };
    // An empty override follows the theme; editing starts from its palette.
    if v.is_empty() {
        *v = theme;
    }
    v
}

/// The active theme's own palette.
fn theme_palette(p: Palette) -> Vec<String> {
    let c = super::theme::base_colors();
    match p {
        Palette::Nicks => c.nicks.clone(),
        Palette::Mirc => c.mirc.clone(),
    }
}

fn palette_flowbox() -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(4)
        .max_children_per_line(16)
        .column_spacing(6)
        .row_spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .build()
}

/// Fill `fb` with one color button per palette entry.
fn rebuild_palette(fb: &gtk::FlowBox, cfg: &Cfg, p: Palette) {
    fb.remove_all();
    let (values, count) = {
        let c = cfg.borrow();
        let v = match p {
            Palette::Nicks => &c.appearance.colors.nicks,
            Palette::Mirc => &c.appearance.colors.mirc,
        };
        let v = if v.is_empty() { theme_palette(p) } else { v.clone() };
        let n = match p {
            Palette::Nicks => v.len(),
            Palette::Mirc => 16,
        };
        (v, n)
    };
    let mirc_defaults = theme_palette(Palette::Mirc);
    for i in 0..count {
        let value = values
            .get(i)
            .cloned()
            .or_else(|| mirc_defaults.get(i).cloned())
            .unwrap_or_default();
        let button = color_button();
        button.set_rgba(&css_to_rgba(&value));
        let label = match p {
            Palette::Nicks => format!("{}", i + 1),
            Palette::Mirc => format!("{i}"),
        };
        button.set_tooltip_text(Some(&match p {
            Palette::Nicks => format!("Nick color {}", i + 1),
            Palette::Mirc => format!("{i}: {}", MIRC_NAMES[i]),
        }));
        let cfg = cfg.clone();
        button.connect_rgba_notify(move |b| {
            let css = rgba_to_css(&b.rgba());
            let mut c = cfg.borrow_mut();
            let v = palette_vec(&mut c, p);
            if matches!(p, Palette::Mirc) && v.len() < 16 {
                let defaults = theme_palette(Palette::Mirc);
                let start = v.len();
                v.extend(defaults.into_iter().skip(start));
            }
            if let Some(slot) = v.get_mut(i) {
                *slot = css;
            }
        });
        let cell = gtk::Box::new(gtk::Orientation::Vertical, 2);
        cell.append(&button);
        let caption = gtk::Label::new(Some(&label));
        caption.add_css_class("caption");
        caption.add_css_class("dim-label");
        cell.append(&caption);
        fb.append(&cell);
    }
}

/// A row with a font button bound to a Pango font description `String`.
/// If `empty_label` is set, the font is optional: a clear button sets it to
/// "", and the subtitle explains what an unset font means.
fn font_row<A>(cfg: &Cfg, title: &str, empty_label: Option<&'static str>, f: A) -> adw::ActionRow
where
    A: Fn(&mut Config) -> Option<&mut String> + 'static,
{
    let f = Rc::new(f);
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    let button = gtk::FontDialogButton::new(Some(
        gtk::FontDialog::builder().title(title).modal(true).build(),
    ));
    button.set_valign(gtk::Align::Center);
    button.set_use_font(true);
    button.set_use_size(true);

    let set_subtitle = {
        let row = row.clone();
        move |value: &str| match (value.is_empty(), empty_label) {
            (true, Some(l)) => row.set_subtitle(l),
            _ => row.set_subtitle(""),
        }
    };

    let guard = Rc::new(Cell::new(false));
    let initial = read(cfg, &*f).unwrap_or_default();
    if !initial.is_empty() {
        button.set_font_desc(&pango::FontDescription::from_string(&initial));
    }
    set_subtitle(&initial);

    {
        let cfg = cfg.clone();
        let f = f.clone();
        let guard = guard.clone();
        let set_subtitle = set_subtitle.clone();
        button.connect_font_desc_notify(move |b| {
            if guard.get() {
                return;
            }
            let value = b
                .font_desc()
                .map(|d| d.to_str().to_string())
                .unwrap_or_default();
            set_subtitle(&value);
            write(&cfg, &*f, value);
        });
    }
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));

    if empty_label.is_some() {
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text("Unset (use the default)")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let cfg = cfg.clone();
        let button = button.clone();
        clear.connect_clicked(move |_| {
            guard.set(true);
            button.set_property("font-desc", None::<pango::FontDescription>);
            guard.set(false);
            write(&cfg, &*f, String::new());
            set_subtitle("");
        });
        row.add_suffix(&clear);
    }
    row
}

// ---------------------------------------------------------------------------
// General
// ---------------------------------------------------------------------------

fn general_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("General", "avatar-default-symbolic");

    let id = group(
        "Identity",
        Some("Used on every network unless the network overrides it"),
    );
    id.add(&text_row(cfg, "Nickname", None, g!(identity.nick)));
    id.add(&list_row(
        cfg,
        "Alternative nicknames",
        Some("Comma-separated; tried in order if your nick is taken"),
        g!(identity.alt_nicks),
    ));
    id.add(&text_row(
        cfg,
        "Username",
        Some("The ident sent in USER"),
        g!(identity.username),
    ));
    id.add(&text_row(
        cfg,
        "Real name",
        Some("The gecos field shown in WHOIS"),
        g!(identity.realname),
    ));
    page.add(&id);

    let msgs = group("Messages", None);
    msgs.add(&text_row(
        cfg,
        "Quit message",
        None,
        g!(identity.quit_message),
    ));
    msgs.add(&text_row(
        cfg,
        "Part message",
        Some("Empty = no message"),
        g!(identity.part_message),
    ));
    msgs.add(&text_row(
        cfg,
        "Away message",
        None,
        g!(identity.away_message),
    ));
    page.add(&msgs);

    page
}

// ---------------------------------------------------------------------------
// Networks
// ---------------------------------------------------------------------------

struct NetCtx {
    dialog: adw::PreferencesDialog,
    cfg: Cfg,
    list: gtk::ListBox,
    default_combo: adw::ComboRow,
    /// Network names in the same order as `default_combo`'s entries.
    default_names: RefCell<Vec<String>>,
    combo_guard: Cell<bool>,
}

fn networks_page(dialog: &adw::PreferencesDialog, cfg: &Cfg) -> (adw::PreferencesPage, Rc<NetCtx>) {
    let page = page("Networks", "network-server-symbolic");

    let startup = group("Startup", None);
    let default_combo = adw::ComboRow::builder()
        .title("Default network")
        .subtitle("Used for connect on startup and when no network is given")
        .build();
    startup.add(&default_combo);
    startup.add(&switch_row(
        cfg,
        "Connect on startup",
        Some("Connect to the default network when zchat starts (networks can also be set to connect on startup individually)"),
        g!(behavior.autoconnect),
    ));
    page.add(&startup);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let nets = group("Networks", Some("Select a network to edit it"));
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add network")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    nets.set_header_suffix(Some(&add));
    nets.add(&list);
    page.add(&nets);

    let ctx = Rc::new(NetCtx {
        dialog: dialog.clone(),
        cfg: cfg.clone(),
        list,
        default_combo,
        default_names: RefCell::new(Vec::new()),
        combo_guard: Cell::new(false),
    });

    {
        let ctx_c = ctx.clone();
        ctx.default_combo.connect_selected_notify(move |row| {
            if ctx_c.combo_guard.get() {
                return;
            }
            let name = ctx_c
                .default_names
                .borrow()
                .get(row.selected() as usize)
                .cloned();
            if let Some(name) = name {
                ctx_c.cfg.borrow_mut().behavior.default_network = name;
            }
        });
    }

    {
        let ctx_c = ctx.clone();
        add.connect_clicked(move |_| {
            let idx = {
                let mut c = ctx_c.cfg.borrow_mut();
                let mut name = String::from("New network");
                let mut n = 2;
                while c.networks.iter().any(|x| x.name == name) {
                    name = format!("New network {n}");
                    n += 1;
                }
                c.networks.push(Network {
                    name,
                    servers: vec![],
                    autojoin: vec![],
                    ..Network::default()
                });
                c.networks.len() - 1
            };
            rebuild_networks(&ctx_c);
            open_network(&ctx_c, idx);
        });
    }

    rebuild_networks(&ctx);
    (page, ctx)
}

/// Rebuild the network list and the default-network combo from the config.
fn rebuild_networks(ctx: &Rc<NetCtx>) {
    let (nets, default): (Vec<(String, String, bool)>, String) = {
        let c = ctx.cfg.borrow();
        (
            c.networks
                .iter()
                .map(|n| {
                    let sub = match n.servers.split_first() {
                        None => "No servers".to_string(),
                        Some((first, [])) => first.label(),
                        Some((first, rest)) => format!("{} and {} more", first.label(), rest.len()),
                    };
                    (n.name.clone(), sub, n.autoconnect)
                })
                .collect(),
            c.behavior.default_network.clone(),
        )
    };

    ctx.list.remove_all();
    if nets.is_empty() {
        let row = adw::ActionRow::builder()
            .title("No networks")
            .subtitle("Use + to add one")
            .build();
        ctx.list.append(&row);
    }
    for (idx, (name, sub, autoconnect)) in nets.iter().enumerate() {
        let title = if name.is_empty() {
            "(unnamed)"
        } else {
            name.as_str()
        };
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(sub)
            .use_markup(false)
            .activatable(true)
            .build();
        if name.eq_ignore_ascii_case(&default) {
            row.add_prefix(
                &gtk::Image::builder()
                    .icon_name("starred-symbolic")
                    .tooltip_text("Default network")
                    .build(),
            );
        }
        if *autoconnect {
            row.add_suffix(
                &gtk::Image::builder()
                    .icon_name("media-playback-start-symbolic")
                    .tooltip_text("Connects on startup")
                    .css_classes(["accent"])
                    .build(),
            );
        }
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete network")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let ctx = ctx.clone();
            delete.connect_clicked(move |_| confirm_delete(&ctx, idx, false));
        }
        row.add_suffix(&delete);
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let ctx_c = ctx.clone();
        row.connect_activated(move |_| open_network(&ctx_c, idx));
        ctx.list.append(&row);
    }

    // Default-network combo. Keep an unknown configured default as an entry
    // so that opening the dialog never silently changes it.
    let mut names: Vec<String> = nets.iter().map(|(n, _, _)| n.clone()).collect();
    let mut labels: Vec<String> = names.clone();
    let mut selected = names.iter().position(|n| n.eq_ignore_ascii_case(&default));
    if selected.is_none() && !default.is_empty() {
        names.insert(0, default.clone());
        labels.insert(0, format!("{default} (not configured)"));
        selected = Some(0);
    }
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    ctx.combo_guard.set(true);
    *ctx.default_names.borrow_mut() = names;
    ctx.default_combo
        .set_model(Some(&gtk::StringList::new(&label_refs)));
    ctx.default_combo.set_selected(selected.unwrap_or(0) as u32);
    ctx.combo_guard.set(false);
}

fn confirm_delete(ctx: &Rc<NetCtx>, idx: usize, pop: bool) {
    let name = ctx
        .cfg
        .borrow()
        .networks
        .get(idx)
        .map(|n| n.name.clone())
        .unwrap_or_default();
    let ctx_c = ctx.clone();
    confirm(
        &ctx.dialog,
        "Delete network?",
        &format!("“{name}” and all its settings will be removed."),
        "Delete",
        move || {
            {
                let mut c = ctx_c.cfg.borrow_mut();
                if idx < c.networks.len() {
                    c.networks.remove(idx);
                }
            }
            if pop {
                // The subpage's `hidden` handler rebuilds the list.
                ctx_c.dialog.pop_subpage();
            } else {
                rebuild_networks(&ctx_c);
            }
        },
    );
}

/// Push a subpage that edits every field of network `idx`.
fn open_network(ctx: &Rc<NetCtx>, idx: usize) {
    let cfg = &ctx.cfg;
    let title = cfg
        .borrow()
        .networks
        .get(idx)
        .map(|n| n.name.clone())
        .unwrap_or_default();
    let prefs = adw::PreferencesPage::new();

    // Network
    let general = group("Network", None);
    general.add(&text_row(cfg, "Name", None, nf!(idx, name)));
    general.add(&switch_row(
        cfg,
        "Connect on startup",
        Some("Connect to this network when zchat starts"),
        nf!(idx, autoconnect),
    ));
    prefs.add(&general);

    // Servers (failover list) and the TLS settings that depend on them.
    let servers_group = group(
        "Servers",
        Some("Tried in order; the next one is used when a connection fails"),
    );
    let servers_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    servers_group.add(&servers_list);
    let add_server = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add server")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    servers_group.set_header_suffix(Some(&add_server));
    prefs.add(&servers_group);

    let update_tls = tls_groups(ctx, idx, &prefs);
    let servers = Rc::new(ServersUi {
        cfg: cfg.clone(),
        dialog: ctx.dialog.clone(),
        idx,
        list: servers_list,
        on_change: update_tls,
    });
    servers.rebuild();
    {
        let servers = servers.clone();
        add_server.connect_clicked(move |_| {
            let si = servers.with_servers(|v| {
                v.push(ServerAddr::default());
                v.len() - 1
            });
            servers.rebuild();
            servers.edit(si);
        });
    }

    // Authentication
    let auth = group(
        "Authentication",
        Some("SASL authenticates you before registration"),
    );
    auth.add(&combo_row(
        cfg,
        "SASL mechanism",
        None,
        &SaslMechanism::ALL,
        SaslMechanism::label,
        nf!(idx, sasl),
    ));
    auth.add(&text_row(cfg, "SASL account", None, nf!(idx, sasl_account)));
    auth.add(&password_row(cfg, "SASL password", nf!(idx, sasl_password)));
    prefs.add(&auth);

    // Connection
    let conn = group("Connection", None);
    conn.add(&text_row(
        cfg,
        "Bind host",
        Some("Local IPv4/IPv6 address or hostname to connect from (vhost); empty = any"),
        nf!(idx, bind_host),
    ));
    conn.add(&combo_row(
        cfg,
        "IP family",
        None,
        &IpFamily::ALL,
        IpFamily::label,
        nf!(idx, ip_family),
    ));
    conn.add(&spin_row(
        cfg,
        "Connect timeout",
        Some("Seconds"),
        (1.0, 600.0, 1.0),
        nf!(idx, connect_timeout_secs),
    ));
    conn.add(&spin_row(
        cfg,
        "Ping timeout",
        Some("Disconnect after this many silent seconds (pings at half)"),
        (10.0, 3600.0, 10.0),
        nf!(idx, ping_timeout_secs),
    ));
    prefs.add(&conn);

    prefs.add(&proxy_group(cfg, idx));
    prefs.add(&ircv3_group(cfg, idx));

    prefs.add(&encoding_group(cfg, idx));

    // Overrides
    prefs.add(&identity_overrides(cfg, idx));
    let modes = group("User modes", None);
    modes.add(&text_row(
        cfg,
        "User modes",
        Some("Set on yourself after connecting, e.g. +iw"),
        nf!(idx, user_modes),
    ));
    prefs.add(&modes);
    prefs.add(&behavior_overrides(cfg, idx));
    prefs.add(&logging_override(cfg, idx));

    // Channels
    let chans = group("Channels", None);
    chans.add(&list_row(
        cfg,
        "Autojoin",
        Some("Comma-separated; “#chan key” for keyed channels"),
        nf!(idx, autojoin),
    ));
    chans.add(&spin_row(
        cfg,
        "Autojoin delay",
        Some("Seconds to wait after connect commands (lets NickServ/cloaks settle)"),
        (0.0, 300.0, 1.0),
        nf!(idx, autojoin_delay_secs),
    ));
    chans.add(&switch_row(
        cfg,
        "Rejoin on kick",
        None,
        nf!(idx, rejoin_on_kick),
    ));
    prefs.add(&chans);

    // Connect commands
    let cmds = group(
        "Connect commands",
        Some(
            "One per line, run after registering and before autojoin. \
             Raw IRC lines (e.g. PRIVMSG NickServ :IDENTIFY pass) or /commands",
        ),
    );
    cmds.add(&commands_editor(cfg, idx));
    prefs.add(&cmds);

    // Reconnect
    let recon = group("Reconnect", None);
    recon.add(&switch_row(
        cfg,
        "Reconnect automatically",
        None,
        nf!(idx, auto_reconnect),
    ));
    recon.add(&spin_row(
        cfg,
        "Reconnect delay",
        Some("Seconds"),
        (1.0, 3600.0, 1.0),
        nf!(idx, reconnect_delay_secs),
    ));
    recon.add(&spin_row(
        cfg,
        "Max attempts",
        Some("0 = retry forever"),
        (0.0, 1000.0, 1.0),
        nf!(idx, reconnect_max_attempts),
    ));
    prefs.add(&recon);

    // Flood control
    let flood = group(
        "Flood control",
        Some("Limits outgoing lines so the server doesn't kick you"),
    );
    flood.add(&spin_row(
        cfg,
        "Burst",
        Some("Lines sent without delay"),
        (1.0, 100.0, 1.0),
        nf!(idx, flood_burst),
    ));
    flood.add(&spin_row(
        cfg,
        "Interval",
        Some("Milliseconds between lines after the burst"),
        (0.0, 10000.0, 100.0),
        nf!(idx, flood_interval_ms),
    ));
    prefs.add(&flood);

    // Danger zone
    let danger = group("", None);
    let delete = gtk::Button::builder()
        .label("Delete network")
        .halign(gtk::Align::Center)
        .css_classes(["destructive-action", "pill"])
        .build();
    {
        let ctx = ctx.clone();
        delete.connect_clicked(move |_| confirm_delete(&ctx, idx, true));
    }
    danger.add(&delete);
    prefs.add(&danger);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&prefs));
    let sub = adw::NavigationPage::new(&toolbar, if title.is_empty() { "Network" } else { &title });
    {
        let ctx = ctx.clone();
        sub.connect_hidden(move |_| rebuild_networks(&ctx));
    }
    ctx.dialog.push_subpage(&sub);
}

fn tls_verify_hint(mode: TlsVerify) -> &'static str {
    match mode {
        TlsVerify::System => "Verify the chain against the system CAs (and the CA file below)",
        TlsVerify::Tofu => "The first certificate seen is pinned automatically",
        TlsVerify::Pinned => "Only certificates whose SHA-256 fingerprint is pinned below",
        TlsVerify::Insecure => "Any certificate is accepted: no protection against interception",
    }
}

/// The "TLS / Certificates" and "Pinned fingerprints" groups.
/// Returns a closure that refreshes the groups' sensitivity from whether
/// any of the network's servers uses TLS; call it when the servers change.
fn tls_groups(ctx: &Rc<NetCtx>, idx: usize, prefs: &adw::PreferencesPage) -> Rc<dyn Fn()> {
    let cfg = &ctx.cfg;
    let tls = group("TLS / Certificates", None);

    // Trust mode, with a warning (and revert on cancel) for Insecure.
    let verify_acc = accessor(nf!(idx, tls_verify));
    let current = read(cfg, &verify_acc).unwrap_or_default();
    let labels: Vec<&str> = TlsVerify::ALL.iter().map(|m| m.label()).collect();
    let trust = adw::ComboRow::builder()
        .title("Certificate trust")
        .subtitle(tls_verify_hint(current))
        .model(&gtk::StringList::new(&labels))
        .selected(
            TlsVerify::ALL
                .iter()
                .position(|m| *m == current)
                .unwrap_or(0) as u32,
        )
        .build();
    tls.add(&trust);

    // Pinned fingerprints, in their own group so they can be emphasised.
    let fp_group = group("Pinned fingerprints", None);
    let fp_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    fp_group.add(&fp_list);
    let fp_state = Rc::new(FingerprintUi {
        cfg: cfg.clone(),
        idx,
        list: fp_list,
        group: fp_group.clone(),
    });
    fp_state.rebuild();

    let prev = Rc::new(Cell::new(current));
    let guard = Rc::new(Cell::new(false));
    {
        let cfg = cfg.clone();
        let dialog = ctx.dialog.clone();
        let fp_state = fp_state.clone();
        trust.connect_selected_notify(move |row| {
            if guard.get() {
                return;
            }
            let Some(&mode) = TlsVerify::ALL.get(row.selected() as usize) else {
                return;
            };
            let apply = {
                let cfg = cfg.clone();
                let row = row.clone();
                let prev = prev.clone();
                let fp_state = fp_state.clone();
                move || {
                    write(&cfg, &nf!(idx, tls_verify), mode);
                    prev.set(mode);
                    row.set_subtitle(tls_verify_hint(mode));
                    fp_state.rebuild();
                }
            };
            if mode == TlsVerify::Insecure && prev.get() != TlsVerify::Insecure {
                let revert = {
                    let row = row.clone();
                    let prev = prev.clone();
                    let guard = guard.clone();
                    move || {
                        let pos = TlsVerify::ALL
                            .iter()
                            .position(|m| *m == prev.get())
                            .unwrap_or(0);
                        guard.set(true);
                        row.set_selected(pos as u32);
                        guard.set(false);
                    }
                };
                confirm_or_cancel(
                    &dialog,
                    "Accept any certificate?",
                    "zchat will not verify the server's certificate. Anyone between you and the \
                     server can read and change your traffic, including passwords. Prefer \
                     “Trust on first use” or pinning a fingerprint for self-signed servers.",
                    "Accept Any Certificate",
                    apply,
                    revert,
                );
            } else {
                apply();
            }
        });
    }

    let ca = path_row(
        cfg,
        "CA file",
        Some("Extra PEM CA bundle to trust in addition to the system CAs"),
        PathKind::PemFile,
        nf!(idx, tls_ca_file),
    );
    let cert = path_row(
        cfg,
        "Client certificate",
        Some("PEM certificate for CertFP / SASL EXTERNAL (may include the key)"),
        PathKind::PemFile,
        nf!(idx, tls_client_cert),
    );
    let key = path_row(
        cfg,
        "Client key",
        Some("PEM private key; empty = taken from the certificate file"),
        PathKind::PemFile,
        nf!(idx, tls_client_key),
    );
    let min_ver = combo_row(
        cfg,
        "Minimum TLS version",
        None,
        &TlsVersion::ALL,
        TlsVersion::label,
        nf!(idx, tls_min_version),
    );
    let sni = switch_row(
        cfg,
        "Send SNI",
        Some("Send the server name in the TLS handshake"),
        nf!(idx, tls_sni),
    );
    let sts = switch_row(
        cfg,
        "Honor STS",
        Some("Upgrade to TLS when a server advertises a Strict Transport Security policy"),
        nf!(idx, sts),
    );
    tls.add(&ca);
    tls.add(&cert);
    tls.add(&key);
    tls.add(&min_ver);
    tls.add(&sni);
    tls.add(&sts);

    // Everything except STS only matters when some server uses TLS.
    let dependents: [gtk::Widget; 7] = [
        trust.upcast(),
        ca,
        cert,
        key,
        min_ver.upcast(),
        sni.upcast(),
        fp_group.clone().upcast(),
    ];
    let update: Rc<dyn Fn()> = {
        let cfg = cfg.clone();
        let tls = tls.clone();
        Rc::new(move || {
            let any_tls = cfg
                .borrow()
                .networks
                .get(idx)
                .is_some_and(|n| n.servers.iter().any(|s| s.tls));
            for w in &dependents {
                w.set_sensitive(any_tls);
            }
            tls.set_description(Some(if any_tls {
                "Applies to the servers that use TLS"
            } else {
                "No server uses TLS, so these settings are inactive"
            }));
        })
    };
    update();

    prefs.add(&tls);
    prefs.add(&fp_group);
    update
}

/// The editable list of pinned certificate fingerprints for one network.
struct FingerprintUi {
    cfg: Cfg,
    idx: usize,
    list: gtk::ListBox,
    group: adw::PreferencesGroup,
}

impl FingerprintUi {
    fn rebuild(self: &Rc<Self>) {
        let idx = self.idx;
        let (fps, mode) = {
            let c = self.cfg.borrow();
            c.networks
                .get(idx)
                .map(|n| (n.tls_fingerprints.clone(), n.tls_verify))
                .unwrap_or_default()
        };
        let pinned = mode == TlsVerify::Pinned;

        let desc = match (pinned, fps.is_empty()) {
            (true, true) => {
                "Required in this mode. No fingerprints are pinned yet, so connecting will fail"
            }
            (true, false) => "Required in this mode: only these certificates are accepted",
            (false, _) => "SHA-256 certificate fingerprints that are always accepted",
        };
        self.group.set_description(Some(desc));
        if pinned {
            self.list.add_css_class("accent");
        } else {
            self.list.remove_css_class("accent");
        }

        self.list.remove_all();
        for (i, fp) in fps.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(fp.as_str())
                .use_markup(false)
                .title_selectable(true)
                .css_classes(["monospace", "property"])
                .build();
            if pinned {
                row.add_prefix(&gtk::Image::from_icon_name("channel-secure-symbolic"));
            }
            let remove = gtk::Button::builder()
                .icon_name("list-remove-symbolic")
                .tooltip_text("Remove fingerprint")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let me = self.clone();
            remove.connect_clicked(move |_| {
                {
                    let mut c = me.cfg.borrow_mut();
                    if let Some(n) = c.networks.get_mut(me.idx) {
                        if i < n.tls_fingerprints.len() {
                            n.tls_fingerprints.remove(i);
                        }
                    }
                }
                me.rebuild();
            });
            row.add_suffix(&remove);
            self.list.append(&row);
        }

        let add = adw::EntryRow::builder()
            .title("Add fingerprint (SHA-256, hex)")
            .show_apply_button(true)
            .build();
        let me = self.clone();
        add.connect_apply(move |e| {
            let fp = e.text().trim().to_string();
            if fp.is_empty() {
                return;
            }
            {
                let mut c = me.cfg.borrow_mut();
                if let Some(n) = c.networks.get_mut(me.idx) {
                    if !n
                        .tls_fingerprints
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(&fp))
                    {
                        n.tls_fingerprints.push(fp);
                    }
                }
            }
            // Rebuilding destroys this row; do it once the signal has returned.
            let me = me.clone();
            glib::idle_add_local_once(move || me.rebuild());
        });
        self.list.append(&add);
    }
}

fn proxy_group(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let proxy = group("Proxy", None);
    let kind = combo_row(
        cfg,
        "Proxy type",
        None,
        &ProxyType::ALL,
        ProxyType::label,
        nf!(idx, proxy),
    );
    let host = text_row(cfg, "Proxy host", None, nf!(idx, proxy_host));
    let port = spin_row(
        cfg,
        "Proxy port",
        None,
        (1.0, 65535.0, 1.0),
        nf!(idx, proxy_port),
    );
    let user = text_row(
        cfg,
        "Proxy username",
        Some("Empty = no authentication"),
        nf!(idx, proxy_username),
    );
    let pass = password_row(cfg, "Proxy password", nf!(idx, proxy_password));
    let dns = switch_row(
        cfg,
        "Remote DNS",
        Some("SOCKS5: let the proxy resolve names, needed for Tor .onion"),
        nf!(idx, proxy_remote_dns),
    );
    proxy.add(&kind);
    proxy.add(&host);
    proxy.add(&port);
    proxy.add(&user);
    proxy.add(&pass);
    proxy.add(&dns);

    let dependents: [gtk::Widget; 4] = [host, port.upcast(), user, pass.upcast()];
    let update = move |row: &adw::ComboRow| {
        let t = ProxyType::ALL
            .get(row.selected() as usize)
            .copied()
            .unwrap_or_default();
        for w in &dependents {
            w.set_sensitive(t != ProxyType::None);
        }
        dns.set_sensitive(t == ProxyType::Socks5);
    };
    update(&kind);
    kind.connect_selected_notify(update);
    proxy
}

fn ircv3_group(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let caps = group("IRCv3", None);
    let f = accessor(nf!(idx, ircv3_caps));
    let initial = read(cfg, &f).unwrap_or_default().join(", ");
    let cfg = cfg.clone();
    let make_reset = |editable: &gtk::Editable| -> gtk::Widget {
        let reset = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text("Reset to defaults")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let editable = editable.clone();
        reset.connect_clicked(move |_| editable.set_text(&DEFAULT_CAPS.join(", ")));
        reset.upcast()
    };
    caps.add(&text_row_raw(
        "Capabilities",
        Some("Comma-separated; requested when offered. sasl is requested automatically when SASL is enabled"),
        &initial,
        move |s| write(&cfg, &f, split_list(&s)),
        Some(&make_reset),
    ));
    caps
}

// ---------------------------------------------------------------------------
// Servers
// ---------------------------------------------------------------------------

/// The ordered server (failover) list of one network.
struct ServersUi {
    cfg: Cfg,
    dialog: adw::PreferencesDialog,
    idx: usize,
    list: gtk::ListBox,
    /// Called after every change (refreshes TLS group sensitivity).
    on_change: Rc<dyn Fn()>,
}

/// Accessor for field `$f` of server `$si` of network `$idx`.
macro_rules! sf {
    ($idx:ident, $si:ident, $f:ident) => {
        move |c: &mut Config| {
            c.networks
                .get_mut($idx)
                .and_then(|n| n.servers.get_mut($si))
                .map(|s| &mut s.$f)
        }
    };
}

impl ServersUi {
    fn with_servers<R>(&self, f: impl FnOnce(&mut Vec<ServerAddr>) -> R) -> R {
        let mut c = self.cfg.borrow_mut();
        match c.networks.get_mut(self.idx) {
            Some(n) => f(&mut n.servers),
            None => f(&mut Vec::new()),
        }
    }

    fn rebuild(self: &Rc<Self>) {
        let servers = self.with_servers(|v| v.clone());
        self.list.remove_all();
        if servers.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No servers")
                    .subtitle("Use + to add one")
                    .build(),
            );
        }
        let last = servers.len().saturating_sub(1);
        for (si, server) in servers.iter().enumerate() {
            let title = if server.host.is_empty() {
                format!("(no host):{}", server.port)
            } else {
                server.label()
            };
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(if si == 0 {
                    "Primary".to_string()
                } else {
                    format!("Fallback {si}")
                })
                .use_markup(false)
                .activatable(true)
                .build();
            if server.tls {
                row.add_prefix(&gtk::Image::from_icon_name("channel-secure-symbolic"));
            } else {
                row.add_prefix(&gtk::Image::from_icon_name("channel-insecure-symbolic"));
            }
            let button = |icon: &str, tip: &str| {
                gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build()
            };
            let up = button("go-up-symbolic", "Move up");
            up.set_sensitive(si > 0);
            let down = button("go-down-symbolic", "Move down");
            down.set_sensitive(si < last);
            let edit = button("document-edit-symbolic", "Edit server");
            let delete = button("user-trash-symbolic", "Remove server");
            {
                let me = self.clone();
                up.connect_clicked(move |_| me.swap(si, si.wrapping_sub(1)));
            }
            {
                let me = self.clone();
                down.connect_clicked(move |_| me.swap(si, si + 1));
            }
            {
                let me = self.clone();
                edit.connect_clicked(move |_| me.edit(si));
            }
            {
                let me = self.clone();
                delete.connect_clicked(move |_| {
                    me.with_servers(|v| {
                        if si < v.len() {
                            v.remove(si);
                        }
                    });
                    me.schedule_rebuild();
                });
            }
            {
                let me = self.clone();
                row.connect_activated(move |_| me.edit(si));
            }
            row.add_suffix(&up);
            row.add_suffix(&down);
            row.add_suffix(&edit);
            row.add_suffix(&delete);
            self.list.append(&row);
        }
        (self.on_change)();
    }

    /// Rebuild after the current signal returns (the clicked row is destroyed).
    fn schedule_rebuild(self: &Rc<Self>) {
        let me = self.clone();
        glib::idle_add_local_once(move || me.rebuild());
    }

    fn swap(self: &Rc<Self>, a: usize, b: usize) {
        let moved = self.with_servers(|v| {
            let ok = a < v.len() && b < v.len();
            if ok {
                v.swap(a, b);
            }
            ok
        });
        if moved {
            self.schedule_rebuild();
        }
    }

    /// Push a subpage that edits server `si`.
    fn edit(self: &Rc<Self>, si: usize) {
        let idx = self.idx;
        let cfg = &self.cfg;
        let prefs = adw::PreferencesPage::new();
        let grp = group("Server", None);
        grp.add(&text_row(
            cfg,
            "Host",
            Some("Hostname, IPv4 or IPv6 address"),
            sf!(idx, si, host),
        ));
        let port = spin_row(cfg, "Port", None, (1.0, 65535.0, 1.0), sf!(idx, si, port));
        let tls = switch_row(
            cfg,
            "Use TLS",
            Some("Encrypt the connection (usually port 6697)"),
            sf!(idx, si, tls),
        );
        {
            // Switch between the conventional plaintext and TLS ports.
            let port = port.clone();
            tls.connect_active_notify(move |t| {
                let p = port.value() as u16;
                if t.is_active() && p == 6667 {
                    port.set_value(6697.0);
                } else if !t.is_active() && p == 6697 {
                    port.set_value(6667.0);
                }
            });
        }
        grp.add(&port);
        grp.add(&tls);
        grp.add(&password_row(
            cfg,
            "Server password (PASS)",
            sf!(idx, si, password),
        ));
        prefs.add(&grp);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&prefs));
        let sub = adw::NavigationPage::new(&toolbar, "Server");
        let me = self.clone();
        sub.connect_hidden(move |_| me.rebuild());
        self.dialog.push_subpage(&sub);
    }
}

// ---------------------------------------------------------------------------
// Encodings
// ---------------------------------------------------------------------------

fn encoding_group(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let grp = group("Encoding", Some("UTF-8 is recommended; emoji need UTF-8"));
    let (combo, entry) = encoding_rows(cfg, "Encoding", None, accessor(nf!(idx, encoding)));
    grp.add(&combo);
    grp.add(&entry);
    let (combo, entry) = encoding_rows(
        cfg,
        "Fallback encoding",
        Some("Used for lines that aren't valid UTF-8"),
        accessor(nf!(idx, fallback_encoding)),
    );
    grp.add(&combo);
    grp.add(&entry);
    grp
}

/// An editable encoding chooser: a combo of common encodings plus an
/// "Other encoding label" entry holding the stored value. Picking from the
/// combo fills the entry; typing in the entry selects the matching combo
/// item (or "Other").
fn encoding_rows<A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    f: A,
) -> (adw::ComboRow, adw::EntryRow)
where
    A: Fn(&mut Config) -> Option<&mut String> + 'static,
{
    let other = COMMON_ENCODINGS.len() as u32;
    let position = move |v: &str| {
        COMMON_ENCODINGS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(v.trim()))
            .map(|p| p as u32)
            .unwrap_or(other)
    };
    let mut labels: Vec<&str> = COMMON_ENCODINGS.to_vec();
    labels.push("Other…");
    let initial = read(cfg, &f).unwrap_or_default();
    let combo = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&labels))
        .selected(position(&initial))
        .enable_search(true)
        .build();
    if let Some(h) = hint {
        combo.set_subtitle(&esc(h));
    }
    let entry = adw::EntryRow::builder()
        .title(format!("{title}: other encoding label"))
        .text(initial)
        .build();
    let guard = Rc::new(Cell::new(false));
    {
        let entry = entry.clone();
        let guard = guard.clone();
        combo.connect_selected_notify(move |c| {
            if guard.get() {
                return;
            }
            if let Some(e) = COMMON_ENCODINGS.get(c.selected() as usize) {
                guard.set(true);
                entry.set_text(e);
                guard.set(false);
            }
        });
    }
    {
        let cfg = cfg.clone();
        let combo = combo.clone();
        let entry_guard = guard;
        entry.connect_changed(move |e| {
            let text = e.text().trim().to_string();
            let pos = position(&text);
            write(&cfg, &f, text);
            if !entry_guard.get() {
                entry_guard.set(true);
                combo.set_selected(pos);
                entry_guard.set(false);
            }
        });
    }
    (combo, entry)
}

// ---------------------------------------------------------------------------
// Per-network overrides (None = use the global value)
// ---------------------------------------------------------------------------

/// A value type that can be edited in an override row.
trait OvValue: Clone + 'static {
    fn editor() -> gtk::Widget;
    fn show(w: &gtk::Widget, v: &Self);
    fn get(w: &gtk::Widget) -> Self;
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>);
    fn describe(v: &Self) -> String;
}

fn ov_entry() -> gtk::Widget {
    gtk::Entry::builder()
        .valign(gtk::Align::Center)
        .width_chars(16)
        .build()
        .upcast()
}

impl OvValue for String {
    fn editor() -> gtk::Widget {
        ov_entry()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        if let Some(e) = w.downcast_ref::<gtk::Entry>() {
            e.set_text(v);
        }
    }
    fn get(w: &gtk::Widget) -> Self {
        w.downcast_ref::<gtk::Entry>()
            .map(|e| e.text().to_string())
            .unwrap_or_default()
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        if let Some(e) = w.downcast_ref::<gtk::Entry>() {
            e.connect_changed(move |_| f());
        }
    }
    fn describe(v: &Self) -> String {
        if v.is_empty() {
            "(empty)".into()
        } else {
            v.clone()
        }
    }
}

impl OvValue for Vec<String> {
    fn editor() -> gtk::Widget {
        ov_entry()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        String::show(w, &v.join(", "));
    }
    fn get(w: &gtk::Widget) -> Self {
        split_list(&String::get(w))
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        String::on_change(w, f);
    }
    fn describe(v: &Self) -> String {
        if v.is_empty() {
            "(none)".into()
        } else {
            v.join(", ")
        }
    }
}

impl OvValue for bool {
    fn editor() -> gtk::Widget {
        gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .tooltip_text("Value for this network")
            .build()
            .upcast()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        if let Some(s) = w.downcast_ref::<gtk::Switch>() {
            s.set_active(*v);
        }
    }
    fn get(w: &gtk::Widget) -> Self {
        w.downcast_ref::<gtk::Switch>()
            .is_some_and(|s| s.is_active())
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        if let Some(s) = w.downcast_ref::<gtk::Switch>() {
            s.connect_active_notify(move |_| f());
        }
    }
    fn describe(v: &Self) -> String {
        if *v {
            "On".into()
        } else {
            "Off".into()
        }
    }
}

impl OvValue for u32 {
    fn editor() -> gtk::Widget {
        let s = gtk::SpinButton::with_range(0.0, 1440.0, 1.0);
        s.set_valign(gtk::Align::Center);
        s.upcast()
    }
    fn show(w: &gtk::Widget, v: &Self) {
        if let Some(s) = w.downcast_ref::<gtk::SpinButton>() {
            s.set_value(*v as f64);
        }
    }
    fn get(w: &gtk::Widget) -> Self {
        w.downcast_ref::<gtk::SpinButton>()
            .map(|s| s.value() as u32)
            .unwrap_or_default()
    }
    fn on_change(w: &gtk::Widget, f: Box<dyn Fn()>) {
        if let Some(s) = w.downcast_ref::<gtk::SpinButton>() {
            s.connect_value_changed(move |_| f());
        }
    }
    fn describe(v: &Self) -> String {
        v.to_string()
    }
}

/// A row for an `Option<T>` override. The subtitle shows the global value.
/// The "Override" switch toggles between `None` (value widget insensitive,
/// showing the global value) and `Some` (initialised from the global value).
/// Returns the row and a closure that clears the override.
fn override_row<T, A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    ov: A,
    global: fn(&Config) -> T,
) -> (adw::ActionRow, Box<dyn Fn()>)
where
    T: OvValue,
    A: Fn(&mut Config) -> Option<&mut Option<T>> + 'static,
{
    let ov = Rc::new(ov);
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    let editor = T::editor();
    let toggle = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .tooltip_text("Override for this network")
        .build();
    let caption = gtk::Label::builder()
        .label("Override")
        .css_classes(["caption", "dim-label"])
        .margin_start(6)
        .build();
    row.add_suffix(&editor);
    row.add_suffix(&gtk::Separator::new(gtk::Orientation::Vertical));
    row.add_suffix(&caption);
    row.add_suffix(&toggle);

    let guard = Rc::new(Cell::new(false));
    let hint = hint.map(String::from);
    let refresh: Rc<dyn Fn()> = {
        let cfg = cfg.clone();
        let ov = ov.clone();
        let row = row.clone();
        let editor = editor.clone();
        let toggle = toggle.clone();
        let guard = guard.clone();
        Rc::new(move || {
            let current = read(&cfg, &*ov).flatten();
            let global_value = global(&cfg.borrow());
            guard.set(true);
            T::show(&editor, current.as_ref().unwrap_or(&global_value));
            editor.set_sensitive(current.is_some());
            toggle.set_active(current.is_some());
            guard.set(false);
            let g = format!("Global: {}", T::describe(&global_value));
            match &hint {
                Some(h) => row.set_subtitle(&format!("{h} · {g}")),
                None => row.set_subtitle(&g),
            }
        })
    };
    refresh();

    {
        let cfg = cfg.clone();
        let ov = ov.clone();
        let guard = guard.clone();
        let refresh = refresh.clone();
        toggle.connect_active_notify(move |t| {
            if guard.get() {
                return;
            }
            let value = t.is_active().then(|| global(&cfg.borrow()));
            write(&cfg, &*ov, value);
            refresh();
        });
    }
    {
        let cfg = cfg.clone();
        let ov = ov.clone();
        let editor_c = editor.clone();
        let toggle = toggle.clone();
        T::on_change(
            &editor,
            Box::new(move || {
                if guard.get() || !toggle.is_active() {
                    return;
                }
                write(&cfg, &*ov, Some(T::get(&editor_c)));
            }),
        );
    }

    let cfg = cfg.clone();
    let clear = Box::new(move || {
        write(&cfg, &*ov, None);
        refresh();
    });
    (row, clear)
}

/// Accumulates override rows for one group and adds a "Reset all
/// overrides" button to its header.
struct OverrideGroup {
    group: adw::PreferencesGroup,
    clears: Rc<RefCell<Vec<Box<dyn Fn()>>>>,
}

impl OverrideGroup {
    fn new(title: &str, description: &str) -> Self {
        let group = group(title, Some(description));
        let clears: Rc<RefCell<Vec<Box<dyn Fn()>>>> = Rc::new(RefCell::new(Vec::new()));
        let reset = gtk::Button::builder()
            .label("Reset all")
            .tooltip_text("Reset all overrides (use the global settings)")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let c = clears.clone();
        reset.connect_clicked(move |_| {
            for clear in c.borrow().iter() {
                clear();
            }
        });
        group.set_header_suffix(Some(&reset));
        OverrideGroup { group, clears }
    }

    fn add<T, A>(&self, cfg: &Cfg, title: &str, hint: Option<&str>, ov: A, global: fn(&Config) -> T)
    where
        T: OvValue,
        A: Fn(&mut Config) -> Option<&mut Option<T>> + 'static,
    {
        let (row, clear) = override_row(cfg, title, hint, ov, global);
        self.group.add(&row);
        self.clears.borrow_mut().push(clear);
    }
}

/// Accessor for `$idx`'s behavior override `$f`.
macro_rules! nbf {
    ($idx:ident, $f:ident) => {
        move |c: &mut Config| c.networks.get_mut($idx).map(|n| &mut n.behavior.$f)
    };
}

fn identity_overrides(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let g = OverrideGroup::new(
        "Identity (overrides)",
        "Turn on Override to use a different value on this network",
    );
    g.add(cfg, "Nickname", None, nf!(idx, nick), |c| {
        c.identity.nick.clone()
    });
    g.add(
        cfg,
        "Alternative nicks",
        Some("Comma-separated"),
        nf!(idx, alt_nicks),
        |c| c.identity.alt_nicks.clone(),
    );
    g.add(cfg, "Username", None, nf!(idx, username), |c| {
        c.identity.username.clone()
    });
    g.add(cfg, "Real name", None, nf!(idx, realname), |c| {
        c.identity.realname.clone()
    });
    g.add(cfg, "Quit message", None, nf!(idx, quit_message), |c| {
        c.identity.quit_message.clone()
    });
    g.add(cfg, "Part message", None, nf!(idx, part_message), |c| {
        c.identity.part_message.clone()
    });
    g.add(cfg, "Away message", None, nf!(idx, away_message), |c| {
        c.identity.away_message.clone()
    });
    g.group
}

fn behavior_overrides(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let g = OverrideGroup::new(
        "Behavior (overrides)",
        "Turn on Override to use a different value on this network",
    );
    g.add(
        cfg,
        "Show joins and parts",
        None,
        nbf!(idx, show_joins_parts),
        |c| c.behavior.show_joins_parts,
    );
    g.add(cfg, "Show quits", None, nbf!(idx, show_quits), |c| {
        c.behavior.show_quits
    });
    g.add(
        cfg,
        "Show nick changes",
        None,
        nbf!(idx, show_nick_changes),
        |c| c.behavior.show_nick_changes,
    );
    g.add(
        cfg,
        "Server notices to status",
        None,
        nbf!(idx, server_notices_to_status),
        |c| c.behavior.server_notices_to_status,
    );
    g.add(
        cfg,
        "Open query on private message",
        None,
        nbf!(idx, open_query_on_privmsg),
        |c| c.behavior.open_query_on_privmsg,
    );
    g.add(
        cfg,
        "Highlight words",
        Some("Comma-separated"),
        nbf!(idx, highlight_words),
        |c| c.behavior.highlight_words.clone(),
    );
    g.add(
        cfg,
        "Never highlight from",
        Some("Comma-separated nicks"),
        nbf!(idx, highlight_ignore_nicks),
        |c| c.behavior.highlight_ignore_nicks.clone(),
    );
    g.add(
        cfg,
        "Notify on highlight",
        None,
        nbf!(idx, notify_on_highlight),
        |c| c.behavior.notify_on_highlight,
    );
    g.add(
        cfg,
        "Notify on private message",
        None,
        nbf!(idx, notify_on_private),
        |c| c.behavior.notify_on_private,
    );
    g.add(
        cfg,
        "Beep on highlight",
        None,
        nbf!(idx, beep_on_highlight),
        |c| c.behavior.beep_on_highlight,
    );
    g.add(
        cfg,
        "Ignore list",
        Some("Comma-separated nicks or masks"),
        nbf!(idx, ignore),
        |c| c.behavior.ignore.clone(),
    );
    g.add(cfg, "Reply to CTCP", None, nbf!(idx, reply_to_ctcp), |c| {
        c.behavior.reply_to_ctcp
    });
    g.add(
        cfg,
        "CTCP VERSION reply",
        None,
        nbf!(idx, ctcp_version_reply),
        |c| c.behavior.ctcp_version_reply.clone(),
    );
    g.add(
        cfg,
        "Auto-away after",
        Some("Minutes, 0 = off"),
        nbf!(idx, auto_away_minutes),
        |c| c.behavior.auto_away_minutes,
    );
    g.add(
        cfg,
        "Replace emoji shortcodes",
        None,
        nbf!(idx, replace_emoji_shortcodes),
        |c| c.behavior.replace_emoji_shortcodes,
    );
    g.group
}

fn logging_override(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let g = OverrideGroup::new(
        "Logging (override)",
        "Log this network differently from the global setting",
    );
    g.add(
        cfg,
        "Enable logging",
        None,
        nf!(idx, logging_enabled),
        |c| c.logging.enabled,
    );
    g.group
}

/// A multi-line editor for `connect_commands` (one command per line).
fn commands_editor(cfg: &Cfg, idx: usize) -> gtk::Widget {
    let f = accessor(nf!(idx, connect_commands));
    let initial = read(cfg, &f).unwrap_or_default().join("\n");
    let cfg = cfg.clone();
    multiline_editor(&initial, move |text| {
        let lines: Vec<String> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.trim_end().to_string())
            .collect();
        write(&cfg, &f, lines);
    })
}

/// A framed, monospace, multi-line text editor.
fn multiline_editor(initial: &str, on_change: impl Fn(&str) + 'static) -> gtk::Widget {
    let view = gtk::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    view.buffer().set_text(initial);
    view.buffer().connect_changed(move |buf| {
        on_change(&buf.text(&buf.start_iter(), &buf.end_iter(), false));
    });
    let scroller = gtk::ScrolledWindow::builder()
        .child(&view)
        .min_content_height(110)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let frame = gtk::Frame::builder()
        .child(&scroller)
        .css_classes(["card"])
        .build();
    frame.upcast()
}

// ---------------------------------------------------------------------------
// Appearance
// ---------------------------------------------------------------------------

fn appearance_page(dialog: &adw::PreferencesDialog, cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Appearance", "applications-graphics-symbolic");

    super::prefs_theme::add_groups(&page, dialog, cfg);

    let fonts = group("Fonts", None);
    fonts.add(&font_row(cfg, "Chat font", None, g!(appearance.chat_font)));
    fonts.add(&font_row(
        cfg,
        "Input font",
        Some("Not set: same as the chat font"),
        g!(appearance.input_font),
    ));
    fonts.add(&font_row(
        cfg,
        "List font",
        Some("Not set: system UI font"),
        g!(appearance.list_font),
    ));
    page.add(&fonts);

    let chat = group("Chat view", None);
    chat.add(&switch_row(
        cfg,
        "Show timestamps",
        None,
        g!(appearance.show_timestamps),
    ));
    chat.add(&text_row(
        cfg,
        "Timestamp format",
        Some("strftime-style, e.g. %H:%M or [%d %b %H:%M:%S]"),
        g!(appearance.timestamp_format),
    ));
    chat.add(&switch_row(
        cfg,
        "Colored nicks",
        Some("Color each nick from the nick palette"),
        g!(appearance.colored_nicks),
    ));
    chat.add(&switch_row(
        cfg,
        "Render mIRC formatting",
        Some("Show bold/color/italic/underline codes; otherwise strip them"),
        g!(appearance.render_mirc_formatting),
    ));
    chat.add(&switch_row(
        cfg,
        "Show nick mode prefix",
        Some("Show @ / + in front of nicks in messages"),
        g!(appearance.show_nick_prefix_in_messages),
    ));
    chat.add(&spin_row(
        cfg,
        "Nick max width",
        Some("Truncate longer nicks in the chat view (0 = never)"),
        (0.0, 64.0, 1.0),
        g!(appearance.nick_max_width),
    ));
    chat.add(&spin_row(
        cfg,
        "Line spacing",
        Some("Extra pixels between lines"),
        (0.0, 20.0, 1.0),
        g!(appearance.line_spacing),
    ));
    chat.add(&spin_row(
        cfg,
        "Scrollback lines",
        Some("Max lines kept per buffer"),
        (100.0, 1_000_000.0, 100.0),
        g!(appearance.max_scrollback_lines),
    ));
    page.add(&chat);

    let layout = group("Layout", None);
    layout.add(&switch_row(
        cfg,
        "Show user list",
        None,
        g!(appearance.show_user_list),
    ));
    layout.add(&switch_row(
        cfg,
        "Show topic in the header",
        None,
        g!(appearance.show_topic_bar),
    ));
    layout.add(&switch_row(
        cfg,
        "Show avatars",
        Some("Small avatars next to nicks"),
        g!(appearance.show_avatars),
    ));
    layout.add(&switch_row(
        cfg,
        "Show day separators",
        Some("A divider when the date changes"),
        g!(appearance.show_day_separators),
    ));
    let align = switch_row(
        cfg,
        "Align nicks in a column",
        Some("Messages start at the same position"),
        g!(appearance.align_nicks),
    );
    let width = spin_row(
        cfg,
        "Nick column width",
        Some("Characters"),
        (6.0, 30.0, 1.0),
        g!(appearance.nick_column_width),
    );
    align
        .bind_property("active", &width, "sensitive")
        .sync_create()
        .build();
    layout.add(&align);
    layout.add(&width);
    page.add(&layout);

    // Colors
    let refreshers: Refreshers = Rc::new(RefCell::new(Vec::new()));
    let colors = group(
        "Colors",
        Some("Any CSS color; rows with a clear button can follow the theme"),
    );
    let rows: [(
        &str,
        Option<&str>,
        bool,
        fn(&mut Config) -> Option<&mut String>,
    ); 21] = [
        ("Background", None, true, |c| {
            Some(&mut c.appearance.colors.background)
        }),
        ("Foreground", None, true, |c| {
            Some(&mut c.appearance.colors.foreground)
        }),
        ("Timestamp", None, false, |c| {
            Some(&mut c.appearance.colors.timestamp)
        }),
        ("System messages", None, false, |c| {
            Some(&mut c.appearance.colors.system)
        }),
        ("Errors", None, false, |c| {
            Some(&mut c.appearance.colors.error)
        }),
        (
            "Events",
            Some("Joins, parts, quits, nick changes, topic"),
            false,
            |c| Some(&mut c.appearance.colors.event),
        ),
        ("Notices", None, false, |c| {
            Some(&mut c.appearance.colors.notice)
        }),
        ("Actions (/me)", None, false, |c| {
            Some(&mut c.appearance.colors.action)
        }),
        ("Script output", None, false, |c| {
            Some(&mut c.appearance.colors.script)
        }),
        ("Own messages", None, true, |c| {
            Some(&mut c.appearance.colors.own_message)
        }),
        ("Highlight background", None, false, |c| {
            Some(&mut c.appearance.colors.highlight_background)
        }),
        ("Highlight text", None, true, |c| {
            Some(&mut c.appearance.colors.highlight_foreground)
        }),
        ("Links", None, false, |c| {
            Some(&mut c.appearance.colors.link)
        }),
        (
            "Unread buffer",
            Some("Sidebar entry with unread messages"),
            true,
            |c| Some(&mut c.appearance.colors.unread),
        ),
        (
            "Highlighted buffer",
            Some("Sidebar entry with a highlight"),
            true,
            |c| Some(&mut c.appearance.colors.unread_highlight),
        ),
        ("Activity: low", Some("Joins, parts and other events (WeeChat style lists)"), false, |c| {
            Some(&mut c.appearance.colors.hotlist_low)
        }),
        ("Activity: messages", None, false, |c| Some(&mut c.appearance.colors.hotlist_message)),
        ("Activity: private", None, false, |c| Some(&mut c.appearance.colors.hotlist_private)),
        ("Activity: highlight", None, false, |c| Some(&mut c.appearance.colors.hotlist_highlight)),
        ("Status bar background", None, true, |c| Some(&mut c.appearance.colors.bar_background)),
        ("Status bar text", None, true, |c| Some(&mut c.appearance.colors.bar_foreground)),
    ];
    for (title, hint, allow_empty, f) in rows {
        colors.add(&color_row(cfg, title, hint, allow_empty, &refreshers, f));
    }
    page.add(&colors);

    // Nick palette
    let nick_fb = palette_flowbox();
    let nicks = group(
        "Nick colors",
        Some("Each nick gets a color from this palette"),
    );
    let nick_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add color")
        .css_classes(["flat"])
        .build();
    let remove = gtk::Button::builder()
        .icon_name("list-remove-symbolic")
        .tooltip_text("Remove last color")
        .css_classes(["flat"])
        .build();
    nick_buttons.append(&remove);
    nick_buttons.append(&add);
    nicks.set_header_suffix(Some(&nick_buttons));
    {
        let cfg = cfg.clone();
        let fb = nick_fb.clone();
        add.connect_clicked(move |_| {
            {
                let mut c = cfg.borrow_mut();
                let defaults = theme_palette(Palette::Nicks);
                let nicks = palette_vec(&mut c, Palette::Nicks);
                let next = defaults
                    .get(nicks.len() % defaults.len().max(1))
                    .cloned()
                    .unwrap_or_else(|| "#888888".into());
                nicks.push(next);
            }
            rebuild_palette(&fb, &cfg, Palette::Nicks);
        });
    }
    {
        let cfg = cfg.clone();
        let fb = nick_fb.clone();
        remove.connect_clicked(move |_| {
            let changed = {
                let mut c = cfg.borrow_mut();
                // Keep at least one color so nick coloring has something to use.
                let nicks = palette_vec(&mut c, Palette::Nicks);
                nicks.len() > 1 && nicks.pop().is_some()
            };
            if changed {
                rebuild_palette(&fb, &cfg, Palette::Nicks);
            }
        });
    }
    rebuild_palette(&nick_fb, cfg, Palette::Nicks);
    nicks.add(&nick_fb);
    page.add(&nicks);

    // mIRC palette
    let mirc_fb = palette_flowbox();
    let mirc = group(
        "mIRC colors",
        Some("Colors 0–15 used for \\x03 color codes"),
    );
    rebuild_palette(&mirc_fb, cfg, Palette::Mirc);
    mirc.add(&mirc_fb);
    page.add(&mirc);

    // Reset
    let reset_group = group("", None);
    let reset_row = adw::ActionRow::builder()
        .title("Reset colors to theme")
        .subtitle("Clears your color overrides so every color, the nick palette and the mIRC palette follow the theme")
        .build();
    let reset = gtk::Button::builder()
        .label("Reset")
        .valign(gtk::Align::Center)
        .css_classes(["destructive-action"])
        .build();
    reset_row.add_suffix(&reset);
    reset_group.add(&reset_row);
    page.add(&reset_group);
    {
        let dialog = dialog.clone();
        let cfg = cfg.clone();
        reset.connect_clicked(move |_| {
            let cfg = cfg.clone();
            let refreshers = refreshers.clone();
            let nick_fb = nick_fb.clone();
            let mirc_fb = mirc_fb.clone();
            confirm(
                &dialog,
                "Reset colors?",
                "Your color overrides will be removed; everything follows the selected theme.",
                "Reset",
                move || {
                    cfg.borrow_mut().appearance.colors = Colors::default();
                    for refresh in refreshers.borrow().iter() {
                        refresh();
                    }
                    rebuild_palette(&nick_fb, &cfg, Palette::Nicks);
                    rebuild_palette(&mirc_fb, &cfg, Palette::Mirc);
                },
            );
        });
    }

    page
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

fn layout_page(cfg: &Cfg) -> adw::PreferencesPage {
    use crate::config::{BufGrouping, BufSort, Side, UiStyle};
    let page = page("Layout", "view-dual-symbolic");

    let style = group("Style", Some("Pane sizes are changed by dragging the dividers in the main window"));
    style.add(&combo_row(
        cfg,
        "List style",
        Some("WeeChat: compact, numbered text lists · Modern: icons and badges"),
        &[UiStyle::Weechat, UiStyle::Modern],
        |s| match s {
            UiStyle::Weechat => "WeeChat",
            UiStyle::Modern => "Modern",
        },
        g!(appearance.layout.style),
    ));
    page.add(&style);

    const SIDES: &[Side] = &[Side::Left, Side::Right];
    fn side_label(s: Side) -> &'static str {
        match s {
            Side::Left => "Left",
            Side::Right => "Right",
        }
    }
    let bufs = group("Buffer list", None);
    bufs.add(&switch_row(cfg, "Show buffer list", None, g!(appearance.layout.show_buflist)));
    bufs.add(&combo_row(cfg, "Position", None, SIDES, side_label, g!(appearance.layout.buflist_position)));
    bufs.add(&combo_row(
        cfg,
        "Grouping",
        Some("Tree puts channels and queries under their network"),
        &[BufGrouping::Tree, BufGrouping::Flat],
        |g| match g {
            BufGrouping::Tree => "Tree",
            BufGrouping::Flat => "Flat",
        },
        g!(appearance.layout.buflist_grouping),
    ));
    bufs.add(&combo_row(
        cfg,
        "Sort by",
        Some("Number keeps the opening order; /buffer move <n> reorders"),
        &[BufSort::Number, BufSort::Name, BufSort::Activity],
        |s| match s {
            BufSort::Number => "Number",
            BufSort::Name => "Name",
            BufSort::Activity => "Activity",
        },
        g!(appearance.layout.buflist_sort),
    ));
    bufs.add(&text_row(
        cfg,
        "Row format",
        Some("${number} ${indent} ${nick_prefix} ${name} ${short_name} ${network} ${type} ${hotlist} (WeeChat style)"),
        g!(appearance.layout.buflist_format),
    ));
    bufs.add(&text_row(cfg, "Indent", Some("Inserted by ${indent} for channels under a network"), g!(appearance.layout.buflist_indent)));
    bufs.add(&spin_row(cfg, "Width", Some("Pixels"), (80.0, 800.0, 10.0), g!(appearance.layout.buflist_width)));
    page.add(&bufs);

    let nicks = group("Nick list", None);
    nicks.add(&switch_row(cfg, "Show nick list", Some("In channel buffers"), g!(appearance.show_user_list)));
    nicks.add(&combo_row(cfg, "Position", None, SIDES, side_label, g!(appearance.layout.nicklist_position)));
    nicks.add(&spin_row(cfg, "Width", Some("Pixels"), (80.0, 800.0, 10.0), g!(appearance.layout.nicklist_width)));
    page.add(&nicks);

    let bar = group("Status bar", None);
    bar.add(&switch_row(cfg, "Show status bar", None, g!(appearance.layout.show_status_bar)));
    bar.add(&text_row(
        cfg,
        "Format",
        Some("${time} ${network} ${nick} ${usermodes} ${number} ${buffer} ${modes} ${users} ${away} ${hotlist}"),
        g!(appearance.layout.status_format),
    ));
    page.add(&bar);
    page
}

// ---------------------------------------------------------------------------
// Behavior
// ---------------------------------------------------------------------------

fn behavior_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Behavior", "preferences-other-symbolic");

    let events = group("Events", None);
    events.add(&switch_row(
        cfg,
        "Show joins and parts",
        None,
        g!(behavior.show_joins_parts),
    ));
    events.add(&switch_row(
        cfg,
        "Show quits",
        None,
        g!(behavior.show_quits),
    ));
    events.add(&switch_row(
        cfg,
        "Show nick changes",
        None,
        g!(behavior.show_nick_changes),
    ));
    events.add(&switch_row(
        cfg,
        "Server notices to status buffer",
        Some("Otherwise they appear in the current buffer"),
        g!(behavior.server_notices_to_status),
    ));
    events.add(&switch_row(
        cfg,
        "Open query on private message",
        Some("Open a buffer when someone messages you privately"),
        g!(behavior.open_query_on_privmsg),
    ));
    page.add(&events);

    let hl = group("Highlights & notifications", None);
    hl.add(&list_row(
        cfg,
        "Highlight words",
        Some("Comma-separated; whole-word, case-insensitive. Your nick always counts"),
        g!(behavior.highlight_words),
    ));
    hl.add(&list_row(
        cfg,
        "Never highlight from",
        Some("Comma-separated nicks (e.g. bots)"),
        g!(behavior.highlight_ignore_nicks),
    ));
    hl.add(&switch_row(
        cfg,
        "Notify on highlight",
        Some("Desktop notification"),
        g!(behavior.notify_on_highlight),
    ));
    hl.add(&switch_row(
        cfg,
        "Notify on private message",
        Some("Desktop notification"),
        g!(behavior.notify_on_private),
    ));
    hl.add(&switch_row(
        cfg,
        "Beep on highlight",
        None,
        g!(behavior.beep_on_highlight),
    ));
    page.add(&hl);

    let tray = group("Tray", None);
    let tray_icon = switch_row(
        cfg,
        "Show tray icon",
        Some("Unread/highlight counts in your desktop bar; restart to apply"),
        g!(behavior.tray_icon),
    );
    let close_to_tray = switch_row(
        cfg,
        "Close to tray",
        Some("Closing the window keeps zchat running in the tray"),
        g!(behavior.close_to_tray),
    );
    tray_icon
        .bind_property("active", &close_to_tray, "sensitive")
        .sync_create()
        .build();
    tray.add(&tray_icon);
    tray.add(&close_to_tray);
    page.add(&tray);

    let ignore = group("Ignore", None);
    ignore.add(&list_row(
        cfg,
        "Ignore list",
        Some("Comma-separated nicks or nick!user@host globs; their messages are hidden"),
        g!(behavior.ignore),
    ));
    page.add(&ignore);

    let servers = group("Servers", None);
    servers.add(&switch_row(
        cfg,
        "Save ad-hoc servers",
        Some("Add servers connected with /server <host> to the network list"),
        g!(behavior.save_adhoc_servers),
    ));
    page.add(&servers);

    let ctcp = group("CTCP", None);
    ctcp.add(&switch_row(
        cfg,
        "Reply to CTCP requests",
        None,
        g!(behavior.reply_to_ctcp),
    ));
    ctcp.add(&text_row(
        cfg,
        "VERSION reply",
        Some("Empty = zchat's default version string"),
        g!(behavior.ctcp_version_reply),
    ));
    page.add(&ctcp);

    let input = group("Input", None);
    input.add(&text_row(
        cfg,
        "Nick completion suffix",
        Some("Added after a completed nick at line start, e.g. “: ”"),
        g!(behavior.completion_suffix),
    ));
    input.add(&switch_row(
        cfg,
        "Replace emoji shortcodes",
        Some("Turn :shortcodes: such as :thumbsup: into emoji when sending"),
        g!(behavior.replace_emoji_shortcodes),
    ));
    input.add(&switch_row(
        cfg,
        "Show emoji button",
        Some("Emoji picker button in the input line (Ctrl+. also opens it)"),
        g!(behavior.show_emoji_button),
    ));
    input.add(&spin_row(
        cfg,
        "Input history size",
        Some("Lines remembered per buffer"),
        (0.0, 100_000.0, 50.0),
        g!(behavior.input_history_size),
    ));
    input.add(&spin_row(
        cfg,
        "Auto-away after",
        Some("Idle minutes before marking you away (0 = off)"),
        (0.0, 1440.0, 1.0),
        g!(behavior.auto_away_minutes),
    ));
    page.add(&input);

    page
}

// ---------------------------------------------------------------------------
// Logging & scripts
// ---------------------------------------------------------------------------

fn logging_scripts_page(cfg: &Cfg) -> adw::PreferencesPage {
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
        Some("Empty = ~/.config/zchat/scripts"),
        PathKind::Folder,
        g!(scripting.directory),
    ));
    scripting.add(&switch_row(
        cfg,
        "Autoload scripts",
        Some("Load every .rb file in the scripts directory at startup"),
        g!(scripting.autoload),
    ));
    page.add(&scripting);

    page
}

// ---------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------

/// Which right-click menu a group edits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Nick,
    Channel,
    Query,
    Network,
    Url,
    Text,
}

impl MenuKind {
    const ALL: [MenuKind; 6] = [
        MenuKind::Nick,
        MenuKind::Channel,
        MenuKind::Query,
        MenuKind::Network,
        MenuKind::Url,
        MenuKind::Text,
    ];

    fn title(self) -> &'static str {
        match self {
            MenuKind::Nick => "Nicks",
            MenuKind::Channel => "Channels",
            MenuKind::Query => "Queries",
            MenuKind::Network => "Networks",
            MenuKind::Url => "Links",
            MenuKind::Text => "Selected text",
        }
    }

    fn description(self) -> &'static str {
        match self {
            MenuKind::Nick => "User list and nicks in the chat view",
            MenuKind::Channel => "Channel buffers in the sidebar and channel names in chat",
            MenuKind::Query => "Private message buffers in the sidebar",
            MenuKind::Network => "A network's status buffer in the sidebar",
            MenuKind::Url => "Links in the chat view",
            MenuKind::Text => "Text selected in the chat view",
        }
    }

    fn items(self, m: &mut Menus) -> &mut Vec<MenuItem> {
        match self {
            MenuKind::Nick => &mut m.nick,
            MenuKind::Channel => &mut m.channel,
            MenuKind::Query => &mut m.query,
            MenuKind::Network => &mut m.network,
            MenuKind::Url => &mut m.url,
            MenuKind::Text => &mut m.text,
        }
    }
}

fn menus_page(dialog: &adw::PreferencesDialog, cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Menus", "open-menu-symbolic");

    let help = group("Right-click menus", None);
    let text = gtk::Label::builder()
        .use_markup(true)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .label(
            "Each item runs a zchat command line. Placeholders: \
             <tt>%n</tt> nick, <tt>%c</tt> channel, <tt>%b</tt> buffer, <tt>%N</tt> network, \
             <tt>%u</tt> link, <tt>%t</tt> selected text, <tt>%m</tt> your nick, <tt>%%</tt> a literal %.\n\
             Put several commands on separate lines. A “/” in the label makes a submenu \
             (<tt>Operator/Give Op</tt>); a label of <tt>-</tt> is a separator.\n\
             Scripts can add items too: <tt>Zchat.menu(:nick, \"Label\") { |m| … }</tt>",
        )
        .build();
    help.add(&text);
    page.add(&help);

    for kind in MenuKind::ALL {
        let grp = group(kind.title(), Some(kind.description()));
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        grp.add(&list);
        let ui = Rc::new(MenuUi {
            cfg: cfg.clone(),
            dialog: dialog.clone(),
            kind,
            list,
        });

        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let mk = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build()
        };
        let add = mk("list-add-symbolic", "Add item");
        let sep = mk("view-more-horizontal-symbolic", "Add separator");
        let reset = mk("edit-undo-symbolic", "Reset to defaults");
        buttons.append(&add);
        buttons.append(&sep);
        buttons.append(&reset);
        grp.set_header_suffix(Some(&buttons));

        {
            let ui = ui.clone();
            add.connect_clicked(move |_| {
                let i = ui.with_items(|v| {
                    v.push(MenuItem {
                        label: "New item".into(),
                        command: String::new(),
                    });
                    v.len() - 1
                });
                ui.rebuild();
                ui.edit(i);
            });
        }
        {
            let ui = ui.clone();
            sep.connect_clicked(move |_| {
                ui.with_items(|v| {
                    v.push(MenuItem {
                        label: "-".into(),
                        command: String::new(),
                    })
                });
                ui.rebuild();
            });
        }
        {
            let ui = ui.clone();
            reset.connect_clicked(move |_| {
                let ui = ui.clone();
                let ui_d = ui.clone();
                confirm(
                    &ui_d.dialog,
                    &format!("Reset {} menu?", kind.title().to_lowercase()),
                    "Your items in this menu will be replaced by the defaults.",
                    "Reset",
                    move || {
                        let defaults = kind.items(&mut Menus::default()).clone();
                        ui.with_items(|v| *v = defaults);
                        ui.rebuild();
                    },
                );
            });
        }

        ui.rebuild();
        page.add(&grp);
    }
    page
}

/// One menu's editable item list.
struct MenuUi {
    cfg: Cfg,
    dialog: adw::PreferencesDialog,
    kind: MenuKind,
    list: gtk::ListBox,
}

impl MenuUi {
    fn with_items<R>(&self, f: impl FnOnce(&mut Vec<MenuItem>) -> R) -> R {
        f(self.kind.items(&mut self.cfg.borrow_mut().menus))
    }

    fn rebuild(self: &Rc<Self>) {
        let items = self.with_items(|v| v.clone());
        self.list.remove_all();
        if items.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No items")
                    .subtitle("This menu is hidden while it's empty")
                    .build(),
            );
        }
        let last = items.len().saturating_sub(1);
        for (i, item) in items.iter().enumerate() {
            let separator = item.label.trim() == "-";
            let row = adw::ActionRow::builder().use_markup(false).build();
            if separator {
                row.set_title("Separator");
                row.add_css_class("dim-label");
            } else {
                row.set_title(
                    &item
                        .label
                        .split('/')
                        .map(str::trim)
                        .collect::<Vec<_>>()
                        .join(" › "),
                );
                let cmd = item.command.trim().replace('\n', "  ⏎  ");
                row.set_subtitle(if cmd.is_empty() { "(no command)" } else { &cmd });
                row.set_activatable(true);
                let me = self.clone();
                row.connect_activated(move |_| me.edit(i));
            }

            let button = |icon: &str, tip: &str| {
                gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build()
            };
            let up = button("go-up-symbolic", "Move up");
            up.set_sensitive(i > 0);
            let down = button("go-down-symbolic", "Move down");
            down.set_sensitive(i < last);
            let delete = button("user-trash-symbolic", "Delete item");
            {
                let me = self.clone();
                up.connect_clicked(move |_| me.swap(i, i.wrapping_sub(1)));
            }
            {
                let me = self.clone();
                down.connect_clicked(move |_| me.swap(i, i + 1));
            }
            {
                let me = self.clone();
                delete.connect_clicked(move |_| {
                    me.with_items(|v| {
                        if i < v.len() {
                            v.remove(i);
                        }
                    });
                    me.schedule_rebuild();
                });
            }
            row.add_suffix(&up);
            row.add_suffix(&down);
            if !separator {
                let edit = button("document-edit-symbolic", "Edit item");
                let me = self.clone();
                edit.connect_clicked(move |_| me.edit(i));
                row.add_suffix(&edit);
            }
            row.add_suffix(&delete);
            self.list.append(&row);
        }
    }

    /// Rebuild after the current signal returns (the clicked row is destroyed).
    fn schedule_rebuild(self: &Rc<Self>) {
        let me = self.clone();
        glib::idle_add_local_once(move || me.rebuild());
    }

    fn swap(self: &Rc<Self>, a: usize, b: usize) {
        let moved = self.with_items(|v| {
            if a < v.len() && b < v.len() {
                v.swap(a, b);
                true
            } else {
                false
            }
        });
        if moved {
            self.schedule_rebuild();
        }
    }

    /// Push a subpage that edits item `i`'s label and command.
    fn edit(self: &Rc<Self>, i: usize) {
        let kind = self.kind;
        let cfg = &self.cfg;
        let prefs = adw::PreferencesPage::new();

        let item = group("Item", None);
        item.add(&text_row(
            cfg,
            "Label",
            Some("“/” makes submenus, e.g. Operator/Give Op; “-” is a separator"),
            move |c: &mut Config| kind.items(&mut c.menus).get_mut(i).map(|m| &mut m.label),
        ));
        prefs.add(&item);

        let cmd = group(
            "Commands",
            Some(
                "One zchat command per line. Placeholders: %n nick, %c channel, %b buffer, \
                  %N network, %u link, %t selected text, %m your nick, %% literal %",
            ),
        );
        let f = accessor(move |c: &mut Config| {
            kind.items(&mut c.menus).get_mut(i).map(|m| &mut m.command)
        });
        let initial = read(cfg, &f).unwrap_or_default();
        let cfg_c = cfg.clone();
        cmd.add(&multiline_editor(&initial, move |text| {
            write(&cfg_c, &f, text.trim_end().to_string());
        }));
        prefs.add(&cmd);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&prefs));
        let sub = adw::NavigationPage::new(&toolbar, &format!("{} menu item", kind.title()));
        let me = self.clone();
        sub.connect_hidden(move |_| me.rebuild());
        self.dialog.push_subpage(&sub);
    }
}
