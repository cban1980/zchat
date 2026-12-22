//! Row builders bound to config fields: text, lists, paths, switches,
//! numbers, choices, colors, fonts; plus small dialog helpers.

use std::cell::Cell;
use std::rc::Rc;

use gtk::{gdk, gio, glib, pango};

use crate::config::Config;

use super::*;

/// Pins a closure to the higher-ranked accessor signature (needed when an
/// accessor is stored in a `let` before use).
pub(in crate::ui) fn accessor<T, F: Fn(&mut Config) -> Option<&mut T>>(f: F) -> F {
    f
}

pub(in crate::ui) fn read<T: Clone>(
    cfg: &Cfg,
    f: &impl Fn(&mut Config) -> Option<&mut T>,
) -> Option<T> {
    f(&mut cfg.borrow_mut()).map(|v| v.clone())
}

pub(in crate::ui) fn write<T>(cfg: &Cfg, f: &impl Fn(&mut Config) -> Option<&mut T>, value: T) {
    if let Some(slot) = f(&mut cfg.borrow_mut()) {
        *slot = value;
    }
}

pub(in crate::ui) fn page(title: &str, icon: &str) -> adw::PreferencesPage {
    adw::PreferencesPage::builder()
        .title(title)
        .icon_name(icon)
        .build()
}

pub(in crate::ui) fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    // Titles and descriptions are parsed as markup: escape "&", "<host>"…
    let g = adw::PreferencesGroup::builder().title(esc(title)).build();
    if let Some(d) = description {
        g.set_description(Some(&esc(d)));
    }
    g
}

pub(in crate::ui) fn split_list(s: &str) -> Vec<String> {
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
pub(in crate::ui) fn confirm(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    action: &str,
    on_confirm: impl Fn() + 'static,
) {
    confirm_or_cancel(parent, heading, body, action, on_confirm, || {});
}

/// Like [`confirm`], but `on_cancel` runs if the user declines or closes the alert.
pub(in crate::ui) fn confirm_or_cancel(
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
pub(in crate::ui) fn text_row_raw(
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
pub(in crate::ui) fn text_row<A>(cfg: &Cfg, title: &str, hint: Option<&str>, f: A) -> gtk::Widget
where
    A: Fn(&mut Config) -> Option<&mut String> + 'static,
{
    let initial = read(cfg, &f).unwrap_or_default();
    let cfg = cfg.clone();
    text_row_raw(title, hint, &initial, move |s| write(&cfg, &f, s), None)
}

/// A text row bound to a `Vec<String>` field, edited as a comma-separated list.
pub(in crate::ui) fn list_row<A>(cfg: &Cfg, title: &str, hint: Option<&str>, f: A) -> gtk::Widget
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
pub(in crate::ui) enum PathKind {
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
pub(in crate::ui) fn path_row<A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    kind: PathKind,
    f: A,
) -> gtk::Widget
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
pub(in crate::ui) fn password_row<A>(cfg: &Cfg, title: &str, f: A) -> adw::PasswordEntryRow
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

pub(in crate::ui) fn switch_row<A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    f: A,
) -> adw::SwitchRow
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
pub(in crate::ui) trait Num: Copy + Default + 'static {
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

pub(in crate::ui) fn spin_row<T, A>(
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

pub(in crate::ui) fn combo_row<E, A>(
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

pub(in crate::ui) fn rgba_to_css(c: &gdk::RGBA) -> String {
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (to8(c.red()), to8(c.green()), to8(c.blue()));
    if c.alpha() >= 0.999 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgba({r},{g},{b},{:.2})", c.alpha())
    }
}

pub(in crate::ui) fn css_to_rgba(s: &str) -> gdk::RGBA {
    gdk::RGBA::parse(s.trim()).unwrap_or(gdk::RGBA::TRANSPARENT)
}

pub(in crate::ui) fn color_button() -> gtk::ColorDialogButton {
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
pub(in crate::ui) fn color_row<A>(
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
                tc.appearance.colors = (*crate::ui::theme::base_colors()).clone();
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

/// A row with a font button bound to a Pango font description `String`.
/// If `empty_label` is set, the font is optional: a clear button sets it to
/// "", and the subtitle explains what an unset font means.
pub(in crate::ui) fn font_row<A>(
    cfg: &Cfg,
    title: &str,
    empty_label: Option<&'static str>,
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

/// A framed, monospace, multi-line text editor.
pub(in crate::ui) fn multiline_editor(
    initial: &str,
    on_change: impl Fn(&str) + 'static,
) -> gtk::Widget {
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
