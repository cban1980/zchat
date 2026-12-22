//! Editable color palettes (nick colors, the 16 mIRC colors).

use crate::config::Config;

use super::*;

/// Which color palette a flowbox edits.
#[derive(Clone, Copy)]
pub(in crate::ui) enum Palette {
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

pub(in crate::ui) fn palette_vec(c: &mut Config, p: Palette) -> &mut Vec<String> {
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
pub(in crate::ui) fn theme_palette(p: Palette) -> Vec<String> {
    let c = crate::ui::theme::base_colors();
    match p {
        Palette::Nicks => c.nicks.clone(),
        Palette::Mirc => c.mirc.clone(),
    }
}

pub(in crate::ui) fn palette_flowbox() -> gtk::FlowBox {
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
pub(in crate::ui) fn rebuild_palette(fb: &gtk::FlowBox, cfg: &Cfg, p: Palette) {
    fb.remove_all();
    let (values, count) = {
        let c = cfg.borrow();
        let v = match p {
            Palette::Nicks => &c.appearance.colors.nicks,
            Palette::Mirc => &c.appearance.colors.mirc,
        };
        let v = if v.is_empty() {
            theme_palette(p)
        } else {
            v.clone()
        };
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
