//! Preferences → Appearance → Theme: color-scheme mode, a gallery of theme
//! cards with live preview, and theme file management (duplicate, import,
//! export, themes folder, style.css).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio};

use crate::config::{Config, ThemeMode};
use crate::ui::theme;
use crate::ui::themes::{self, Theme, Variant};

type Cfg = Rc<RefCell<Config>>;

/// Everything the gallery needs to redraw itself.
struct Gallery {
    cfg: Cfg,
    flow: gtk::FlowBox,
    mode: adw::ComboRow,
    guard: Cell<bool>,
    /// (theme id, card) in display order.
    cards: RefCell<Vec<(String, gtk::Widget)>>,
}

/// Add the "Theme" (mode + gallery) and "Manage themes" groups to `page`.
pub fn add_groups(page: &adw::PreferencesPage, dialog: &adw::PreferencesDialog, cfg: &Cfg) {
    let group = adw::PreferencesGroup::builder()
        .title("Theme")
        .description(
            "Click a theme to apply it. Dark themes are used in dark mode, light ones in \
             light mode; “Follow system” switches between your two picks.",
        )
        .build();

    let labels: Vec<&str> = ThemeMode::ALL.iter().map(|m| m.label()).collect();
    let mode = adw::ComboRow::builder()
        .title("Color scheme")
        .model(&gtk::StringList::new(&labels))
        .build();
    group.add(&mode);

    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(3)
        .max_children_per_line(4)
        .column_spacing(10)
        .row_spacing(10)
        .margin_top(10)
        .margin_bottom(10)
        .build();
    group.add(&flow);

    let g = Rc::new(Gallery {
        cfg: cfg.clone(),
        flow: flow.clone(),
        mode: mode.clone(),
        guard: Cell::new(false),
        cards: RefCell::new(Vec::new()),
    });
    rebuild(&g);

    {
        let g = g.clone();
        mode.connect_selected_notify(move |r| {
            if g.guard.get() {
                return;
            }
            if let Some(m) = ThemeMode::ALL.get(r.selected() as usize) {
                g.cfg.borrow_mut().appearance.theme = *m;
                preview(&g);
            }
        });
    }
    {
        let g = g.clone();
        flow.connect_child_activated(move |_, child| {
            let idx = child.index();
            let id = g.cards.borrow().get(idx as usize).map(|(id, _)| id.clone());
            if let Some(t) = id.and_then(|id| theme::find(&id)) {
                themes::select_into(&mut g.cfg.borrow_mut().appearance, &t);
                preview(&g);
            }
        });
    }

    // ---- file actions ----
    page.add(&group);
    let actions = adw::PreferencesGroup::builder()
        .title("Manage themes")
        .description(format!(
            "Theme files live in {} and reload when saved",
            themes::themes_dir().display()
        ))
        .build();
    let action_row = |title: &str, subtitle: &str, icon: &str| {
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(subtitle)
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name(icon));
        actions.add(&row);
        row
    };

    let dup = action_row(
        "Duplicate as custom theme…",
        "Save the current theme, including your color overrides, as a new editable file",
        "edit-copy-symbolic",
    );
    {
        let g = g.clone();
        let dialog = dialog.clone();
        dup.connect_activated(move |_| duplicate(&dialog, &g));
    }
    let export = action_row(
        "Export…",
        "Write the current theme (with overrides) to a .toml file",
        "document-save-symbolic",
    );
    {
        let g = g.clone();
        let dialog = dialog.clone();
        export.connect_activated(move |_| export_theme(&dialog, &g));
    }
    let import = action_row(
        "Import…",
        "Copy a theme .toml into your themes folder and apply it",
        "document-open-symbolic",
    );
    {
        let g = g.clone();
        let dialog = dialog.clone();
        import.connect_activated(move |_| import_theme(&dialog, &g));
    }
    let folder = action_row(
        "Open themes folder",
        "Browse your theme files in the file manager",
        "folder-open-symbolic",
    );
    {
        let dialog = dialog.clone();
        folder.connect_activated(move |_| {
            let dir = themes::themes_dir();
            let _ = std::fs::create_dir_all(&dir);
            launch(&dialog, &dir);
        });
    }
    let css = action_row(
        "Edit style.css",
        "Your own CSS, applied last and reloaded on save",
        "text-editor-symbolic",
    );
    {
        let dialog = dialog.clone();
        css.connect_activated(move |_| {
            let path = themes::user_css_path();
            if !path.exists() {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&path, themes::USER_CSS_TEMPLATE);
            }
            launch(&dialog, &path);
        });
    }
    let reload = action_row(
        "Reload themes",
        "Re-read theme files and style.css (also happens automatically on save)",
        "view-refresh-symbolic",
    );
    {
        let g = g.clone();
        let dialog = dialog.clone();
        reload.connect_activated(move |_| {
            let errors = theme::reload();
            rebuild(&g);
            if !errors.is_empty() {
                dialog.add_toast(adw::Toast::new(&format!(
                    "Theme problems: {}",
                    errors.join("; ")
                )));
            }
        });
    }
    page.add(&actions);
}

/// Apply the dialog's (unsaved) appearance live and refresh the marks.
fn preview(g: &Rc<Gallery>) {
    let app = g.cfg.borrow().appearance.clone();
    theme::preview(&app);
    mark(g);
}

/// Recreate all cards (after the set of themes changed).
fn rebuild(g: &Rc<Gallery>) {
    g.flow.remove_all();
    let mut cards = Vec::new();
    for t in theme::all() {
        let card = card(&t);
        g.flow.append(&card);
        cards.push((t.id.clone(), card));
    }
    *g.cards.borrow_mut() = cards;
    mark(g);
}

/// Highlight the themes in use and sync the mode row.
fn mark(g: &Rc<Gallery>) {
    let a = g.cfg.borrow().appearance.clone();
    let dark = themes::slug(if a.theme_name.trim().is_empty() {
        themes::DEFAULT_DARK
    } else {
        &a.theme_name
    });
    let light = themes::slug(if a.theme_name_light.trim().is_empty() {
        themes::DEFAULT_LIGHT
    } else {
        &a.theme_name_light
    });
    let active = theme::current().id.clone();
    for (id, card) in g.cards.borrow().iter() {
        let in_use = match a.theme {
            ThemeMode::Dark => *id == dark,
            ThemeMode::Light => *id == light,
            ThemeMode::System => *id == dark || *id == light,
        };
        if in_use {
            card.add_css_class("selected-theme");
        } else {
            card.remove_css_class("selected-theme");
        }
        card.set_tooltip_text(Some(&if *id == active {
            "In use".to_string()
        } else if in_use {
            "Selected for the other light/dark mode".to_string()
        } else {
            "Click to apply".to_string()
        }));
    }
    g.guard.set(true);
    let pos = ThemeMode::ALL
        .iter()
        .position(|m| *m == a.theme)
        .unwrap_or(0);
    g.mode.set_selected(pos as u32);
    g.guard.set(false);
}

fn rgba(s: &str) -> Option<gdk::RGBA> {
    gdk::RGBA::parse(s.trim()).ok()
}

/// A preview card: a tiny drawing of the window in the theme's colors.
fn card(t: &Theme) -> gtk::Widget {
    let c = t.colors.clone();
    let light = t.variant == Variant::Light;
    let area = gtk::DrawingArea::builder()
        .content_width(150)
        .content_height(78)
        .build();
    area.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let fallback = |s: &str, dark: &str, lightc: &str| {
            rgba(s)
                .or_else(|| rgba(if light { lightc } else { dark }))
                .unwrap_or(gdk::RGBA::BLACK)
        };
        let fill = |col: &gdk::RGBA, x: f64, y: f64, ww: f64, hh: f64| {
            cr.set_source_rgba(
                col.red() as f64,
                col.green() as f64,
                col.blue() as f64,
                col.alpha() as f64,
            );
            cr.rectangle(x, y, ww, hh);
            let _ = cr.fill();
        };
        let chat_bg = fallback(&c.background, "#1d1d20", "#ffffff");
        let side_bg = fallback(&c.sidebar_background, "#2e2e32", "#ebebed");
        let head_bg = fallback(&c.headerbar_background, "#2e2e32", "#ebebed");
        let fg = fallback(&c.foreground, "#ffffff", "#000000");
        let bar = fallback(&c.bar_background, "#303030", "#e0e0e0");
        let side_w = (w * 0.28).round();
        fill(&chat_bg, 0.0, 0.0, w, h);
        fill(&head_bg, 0.0, 0.0, w, 10.0);
        fill(&side_bg, 0.0, 10.0, side_w, h - 10.0);
        fill(&bar, side_w, h - 10.0, w - side_w, 10.0);
        // Buffer list entries in hotlist colors.
        for (i, col) in [
            &c.hotlist_highlight,
            &c.hotlist_message,
            &c.hotlist_private,
            &c.hotlist_low,
        ]
        .iter()
        .enumerate()
        {
            let col = fallback(col, "#aaaaaa", "#555555");
            fill(
                &col,
                6.0,
                16.0 + i as f64 * 9.0,
                side_w - 14.0 - (i as f64 * 4.0),
                4.0,
            );
        }
        // Chat lines: timestamp, nick, text.
        let ts = fallback(&c.timestamp, "#888888", "#888888");
        let nicks: Vec<gdk::RGBA> = c.nicks.iter().filter_map(|n| rgba(n)).collect();
        for i in 0..5 {
            let y = 16.0 + i as f64 * 11.0;
            let x = side_w + 6.0;
            fill(&ts, x, y, 12.0, 4.0);
            let nick = nicks
                .get((i * 3) % nicks.len().max(1))
                .copied()
                .unwrap_or(fg);
            fill(&nick, x + 16.0, y, 16.0, 4.0);
            let text = if i == 2 {
                fallback(&c.link, "#61afef", "#0969da")
            } else if i == 4 {
                fallback(&c.event, "#7fa37f", "#3f7d3f")
            } else {
                fg
            };
            let len: f64 = [52.0, 38.0, 46.0, 30.0, 44.0][i];
            fill(&text, x + 36.0, y, len.min(w - x - 40.0), 4.0);
        }
        // Accent dot.
        let accent = fallback(&c.accent, "#3584e4", "#3584e4");
        fill(&accent, w - 14.0, 2.0, 8.0, 6.0);
    });
    let frame = gtk::Frame::builder().child(&area).build();
    frame.add_css_class("theme-swatch");

    let name = gtk::Label::builder()
        .label(&t.name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading"])
        .build();
    let mut sub = t.variant.label().to_string();
    if !matches!(t.source, themes::Source::Builtin) {
        sub.push_str(&format!(" · {}", t.source.label()));
    }
    if !t.author.is_empty() {
        sub.push_str(&format!(" · {}", t.author));
    }
    let sub = gtk::Label::builder()
        .label(&sub)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
    vbox.add_css_class("theme-card");
    vbox.append(&frame);
    vbox.append(&name);
    vbox.append(&sub);
    if !t.description.is_empty() {
        vbox.set_tooltip_text(Some(&t.description));
    }
    vbox.upcast()
}

/// The active theme with the user's `[appearance.colors]` baked in.
fn current_with_overrides(g: &Gallery) -> Theme {
    let mut t = (*theme::current()).clone();
    t.colors = g.cfg.borrow().appearance.colors.over(&t.colors);
    t
}

fn parent_window(w: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    w.root().and_downcast::<gtk::Window>()
}

fn launch(dialog: &adw::PreferencesDialog, path: &std::path::Path) {
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    let d = dialog.clone();
    launcher.launch(
        parent_window(dialog).as_ref(),
        gio::Cancellable::NONE,
        move |r| {
            if let Err(e) = r {
                d.add_toast(adw::Toast::new(&format!("Could not open: {e}")));
            }
        },
    );
}

fn duplicate(dialog: &adw::PreferencesDialog, g: &Rc<Gallery>) {
    let base = current_with_overrides(g);
    let entry = gtk::Entry::builder()
        .text(format!("{} (custom)", base.name))
        .activates_default(true)
        .build();
    let alert = adw::AlertDialog::new(
        Some("Duplicate theme"),
        Some("The copy is saved in your themes folder; edit the file and it reloads live."),
    );
    alert.set_extra_child(Some(&entry));
    alert.add_responses(&[("cancel", "Cancel"), ("save", "Create")]);
    alert.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("save"));
    alert.set_close_response("cancel");
    let g = g.clone();
    let d = dialog.clone();
    alert.connect_response(Some("save"), move |_, _| {
        let name = entry.text().trim().to_string();
        if name.is_empty() {
            return;
        }
        let new = base.renamed(&name);
        let path = themes::free_path(&new.id);
        let id = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or(new.id.clone());
        if let Err(e) = std::fs::create_dir_all(themes::themes_dir())
            .and_then(|_| std::fs::write(&path, new.to_toml()))
        {
            d.add_toast(adw::Toast::new(&format!("Could not save theme: {e}")));
            return;
        }
        install_and_select(&d, &g, &id);
        d.add_toast(adw::Toast::new(&format!("Saved {}", path.display())));
    });
    alert.present(Some(dialog));
}

/// Reload themes, select `id` and redraw the gallery.
fn install_and_select(dialog: &adw::PreferencesDialog, g: &Rc<Gallery>, id: &str) {
    let errors = theme::reload();
    rebuild(g);
    match theme::find(id) {
        Some(t) => {
            themes::select_into(&mut g.cfg.borrow_mut().appearance, &t);
            preview(g);
        }
        None => dialog.add_toast(adw::Toast::new(&format!(
            "Theme not loaded: {}",
            errors.join("; ")
        ))),
    }
}

fn toml_filter() -> gio::ListStore {
    let f = gtk::FileFilter::new();
    f.set_name(Some("zchat themes (*.toml)"));
    f.add_pattern("*.toml");
    let store = gio::ListStore::new::<gtk::FileFilter>();
    store.append(&f);
    store
}

fn export_theme(dialog: &adw::PreferencesDialog, g: &Rc<Gallery>) {
    let t = current_with_overrides(g);
    let fd = gtk::FileDialog::builder()
        .title("Export theme")
        .initial_name(format!("{}.toml", t.id))
        .filters(&toml_filter())
        .build();
    let d = dialog.clone();
    fd.save(
        parent_window(dialog).as_ref(),
        gio::Cancellable::NONE,
        move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else { return };
            match std::fs::write(&path, t.to_toml()) {
                Ok(()) => d.add_toast(adw::Toast::new(&format!("Exported {}", path.display()))),
                Err(e) => d.add_toast(adw::Toast::new(&format!("Export failed: {e}"))),
            }
        },
    );
}

fn import_theme(dialog: &adw::PreferencesDialog, g: &Rc<Gallery>) {
    let fd = gtk::FileDialog::builder()
        .title("Import theme")
        .filters(&toml_filter())
        .build();
    let d = dialog.clone();
    let g = g.clone();
    fd.open(
        parent_window(dialog).as_ref(),
        gio::Cancellable::NONE,
        move |res| {
            let Ok(file) = res else { return };
            let Some(src) = file.path() else { return };
            let text = match std::fs::read_to_string(&src) {
                Ok(t) => t,
                Err(e) => return d.add_toast(adw::Toast::new(&format!("Could not read: {e}"))),
            };
            let parsed = match themes::parse(&text) {
                Ok(p) => p,
                Err(e) => {
                    return d.add_toast(adw::Toast::new(&format!(
                        "Not a zchat theme: {}",
                        e.lines().next().unwrap_or_default()
                    )))
                }
            };
            let stem = src
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let id = themes::slug(if parsed.name.trim().is_empty() {
                &stem
            } else {
                &parsed.name
            });
            let dest = themes::free_path(&id);
            if let Err(e) = std::fs::create_dir_all(themes::themes_dir())
                .and_then(|_| std::fs::write(&dest, &text))
            {
                return d.add_toast(adw::Toast::new(&format!("Import failed: {e}")));
            }
            let id = dest
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or(id);
            install_and_select(&d, &g, &id);
        },
    );
}
