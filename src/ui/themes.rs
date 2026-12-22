//! Theme files: parsing, the built-in set, user themes from
//! `~/.config/zchat/themes/*.toml` and themes defined by scripts.
//!
//! A theme is a TOML file:
//!
//! ```toml
//! name = "Nord"
//! author = "…"
//! description = "…"
//! variant = "dark"            # or "light"; guessed from the background if missing
//! inherits = "zchat-dark"     # optional: start from another theme
//! css = """ .chat-view { letter-spacing: 0.2px; } """   # optional extra CSS
//!
//! [fonts]                     # optional, used unless the user picked a font
//! chat = "JetBrains Mono 11"
//!
//! [colors]                    # same keys as [appearance.colors]
//! background = "#2e3440"
//! nicks = ["#88c0d0", …]
//! mirc = [ 16 colors ]
//! ```
//!
//! This module has no GTK dependency; [`super::theme`] does the applying.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use crate::config::{Colors, Config};

/// Built-in themes, compiled into the binary.
const BUILTIN: &[(&str, &str)] = &[
    (
        "zchat-dark",
        include_str!("../../data/themes/zchat-dark.toml"),
    ),
    (
        "zchat-light",
        include_str!("../../data/themes/zchat-light.toml"),
    ),
    (
        "solarized-dark",
        include_str!("../../data/themes/solarized-dark.toml"),
    ),
    (
        "solarized-light",
        include_str!("../../data/themes/solarized-light.toml"),
    ),
    (
        "gruvbox-dark",
        include_str!("../../data/themes/gruvbox-dark.toml"),
    ),
    (
        "gruvbox-light",
        include_str!("../../data/themes/gruvbox-light.toml"),
    ),
    ("nord", include_str!("../../data/themes/nord.toml")),
    ("dracula", include_str!("../../data/themes/dracula.toml")),
    (
        "catppuccin-mocha",
        include_str!("../../data/themes/catppuccin-mocha.toml"),
    ),
    (
        "catppuccin-latte",
        include_str!("../../data/themes/catppuccin-latte.toml"),
    ),
    (
        "tokyo-night",
        include_str!("../../data/themes/tokyo-night.toml"),
    ),
    (
        "classic-terminal",
        include_str!("../../data/themes/classic-terminal.toml"),
    ),
];

pub const DEFAULT_DARK: &str = "zchat-dark";
pub const DEFAULT_LIGHT: &str = "zchat-light";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    #[default]
    Dark,
    Light,
}

impl Variant {
    pub fn label(self) -> &'static str {
        match self {
            Variant::Dark => "dark",
            Variant::Light => "light",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ThemeFonts {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub chat: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub input: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub list: String,
}

impl ThemeFonts {
    fn is_empty(&self) -> bool {
        self == &ThemeFonts::default()
    }
}

/// The on-disk format.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ThemeFile {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<Variant>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub inherits: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub css: String,
    #[serde(skip_serializing_if = "ThemeFonts::is_empty")]
    pub fonts: ThemeFonts,
    pub colors: Colors,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Builtin,
    User(PathBuf),
    Script,
}

impl Source {
    pub fn label(&self) -> &'static str {
        match self {
            Source::Builtin => "built-in",
            Source::User(_) => "user",
            Source::Script => "script",
        }
    }
}

/// A loaded theme (after `inherits` is resolved).
#[derive(Clone, Debug)]
pub struct Theme {
    /// Lookup key: file stem / slug, e.g. "catppuccin-mocha".
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub variant: Variant,
    pub colors: Colors,
    pub fonts: ThemeFonts,
    pub css: String,
    pub source: Source,
}

impl Theme {
    /// Serialize as a self-contained theme file (inheritance flattened).
    pub fn to_toml(&self) -> String {
        let file = ThemeFile {
            name: self.name.clone(),
            author: self.author.clone(),
            description: self.description.clone(),
            variant: Some(self.variant),
            inherits: String::new(),
            css: self.css.clone(),
            fonts: self.fonts.clone(),
            colors: self.colors.clone(),
        };
        let body = toml::to_string_pretty(&file).unwrap_or_default();
        format!(
            "# zchat theme — drop into ~/.config/zchat/themes/ and pick it in\n\
             # Preferences → Appearance or with /theme <name>.\n\
             # Colors take any CSS color; omitted keys use libadwaita's defaults.\n\n{body}"
        )
    }

    /// A copy under a new name/id (for "Duplicate as custom theme").
    pub fn renamed(&self, name: &str) -> Theme {
        let mut t = self.clone();
        t.name = name.to_string();
        t.id = slug(name);
        t.author.clear();
        t.source = Source::Script;
        t
    }
}

/// Lowercase ASCII id: "Tokyo Night" → "tokyo-night".
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "theme".into()
    } else {
        out
    }
}

/// Rough perceived lightness of a `#rgb`/`#rrggbb` color (0–1).
fn lightness(color: &str) -> Option<f64> {
    let h = color.trim().strip_prefix('#')?;
    let (r, g, b) = match h.len() {
        3 | 4 => {
            let p = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|v| v * 17);
            (p(0)?, p(1)?, p(2)?)
        }
        6 | 8 => {
            let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
            (p(0)?, p(2)?, p(4)?)
        }
        _ => return None,
    };
    Some((0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64) / 255.0)
}

pub fn parse(text: &str) -> Result<ThemeFile, String> {
    toml::from_str::<ThemeFile>(text).map_err(|e| e.to_string())
}

/// Every theme zchat knows about. Later sources win on id clashes:
/// built-in < user files < script-defined.
#[derive(Default)]
pub struct Registry {
    files: Vec<(String, ThemeFile, Source)>,
    pub errors: Vec<String>,
}

impl Registry {
    /// Built-ins plus every `*.toml` in `dir`.
    pub fn load(dir: &Path) -> Registry {
        let mut r = Registry::default();
        for (id, text) in BUILTIN {
            match parse(text) {
                Ok(f) => r.files.push((id.to_string(), f, Source::Builtin)),
                Err(e) => r.errors.push(format!("built-in {id}: {e}")),
            }
        }
        r.load_dir(dir);
        r
    }

    fn load_dir(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .collect();
        paths.sort();
        for path in paths {
            let id = path
                .file_stem()
                .map(|s| slug(&s.to_string_lossy()))
                .unwrap_or_default();
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| parse(&t))
            {
                Ok(mut f) => {
                    if f.name.trim().is_empty() {
                        f.name = id.clone();
                    }
                    self.upsert(id, f, Source::User(path));
                }
                Err(e) => self.errors.push(format!("{}: {e}", path.display())),
            }
        }
    }

    /// Add or replace a theme by id.
    pub fn upsert(&mut self, id: String, file: ThemeFile, source: Source) {
        self.files.retain(|(i, _, _)| *i != id);
        self.files.push((id, file, source));
    }

    /// Carry script-defined themes over to a freshly loaded registry.
    pub fn take_scripts_from(&mut self, old: &Registry) {
        for (id, f, s) in &old.files {
            if *s == Source::Script {
                self.upsert(id.clone(), f.clone(), Source::Script);
            }
        }
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        let want = slug(name);
        self.files
            .iter()
            .rposition(|(id, _, _)| *id == want)
            .or_else(|| {
                self.files
                    .iter()
                    .rposition(|(_, f, _)| f.name.trim().eq_ignore_ascii_case(name))
            })
    }

    /// Look a theme up by id or display name, resolving `inherits`.
    pub fn get(&self, name: &str) -> Option<Theme> {
        self.resolve(self.index_of(name)?, 0)
    }

    fn resolve(&self, idx: usize, depth: usize) -> Option<Theme> {
        let (id, f, source) = &self.files[idx];
        let parent = if f.inherits.trim().is_empty() || depth > 8 {
            None
        } else {
            self.index_of(&f.inherits)
                .filter(|&p| p != idx)
                .and_then(|p| self.resolve(p, depth + 1))
        };
        let (colors, fonts, css) = match &parent {
            Some(p) => {
                let mut fonts = p.fonts.clone();
                for (mine, theirs) in [
                    (&f.fonts.chat, &mut fonts.chat),
                    (&f.fonts.input, &mut fonts.input),
                    (&f.fonts.list, &mut fonts.list),
                ] {
                    if !mine.is_empty() {
                        *theirs = mine.clone();
                    }
                }
                let css = [p.css.as_str(), f.css.as_str()]
                    .iter()
                    .filter(|s| !s.trim().is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join("\n");
                (f.colors.over(&p.colors), fonts, css)
            }
            None => (f.colors.clone(), f.fonts.clone(), f.css.clone()),
        };
        let variant = f
            .variant
            .or_else(|| {
                lightness(&colors.background)
                    .or_else(|| lightness(&colors.window_background))
                    .map(|l| {
                        if l > 0.5 {
                            Variant::Light
                        } else {
                            Variant::Dark
                        }
                    })
            })
            .or(parent.as_ref().map(|p| p.variant))
            .unwrap_or_default();
        Some(Theme {
            id: id.clone(),
            name: if f.name.trim().is_empty() {
                id.clone()
            } else {
                f.name.clone()
            },
            author: f.author.clone(),
            description: f.description.clone(),
            variant,
            colors,
            fonts,
            css,
            source: source.clone(),
        })
    }

    /// All themes, built-ins first then alphabetical.
    pub fn all(&self) -> Vec<Rc<Theme>> {
        let mut out: Vec<Rc<Theme>> = (0..self.files.len())
            .filter_map(|i| self.resolve(i, 0).map(Rc::new))
            .collect();
        out.sort_by(|a, b| {
            let rank = |t: &Theme| match t.source {
                Source::Builtin => 0,
                _ => 1,
            };
            let builtin_pos = |t: &Theme| BUILTIN.iter().position(|(id, _)| *id == t.id);
            rank(a)
                .cmp(&rank(b))
                .then(builtin_pos(a).cmp(&builtin_pos(b)))
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    /// The theme `name`, else the built-in default for `variant`.
    pub fn get_or_default(&self, name: &str, variant: Variant) -> Theme {
        let fallback = match variant {
            Variant::Dark => DEFAULT_DARK,
            Variant::Light => DEFAULT_LIGHT,
        };
        let name = if name.trim().is_empty() {
            fallback
        } else {
            name
        };
        self.get(name)
            .or_else(|| self.get(fallback))
            .unwrap_or_else(|| Theme {
                id: fallback.into(),
                name: fallback.into(),
                author: String::new(),
                description: String::new(),
                variant,
                colors: Colors::default(),
                fonts: ThemeFonts::default(),
                css: String::new(),
                source: Source::Builtin,
            })
    }
}

/// `~/.config/zchat/themes`
pub fn themes_dir() -> PathBuf {
    Config::config_dir().join("themes")
}

/// `~/.config/zchat/style.css`
pub fn user_css_path() -> PathBuf {
    Config::config_dir().join("style.css")
}

/// Starter content for a new style.css.
pub const USER_CSS_TEMPLATE: &str = "\
/* zchat user stylesheet — loaded after the theme and reloaded on save.
 *
 * Useful selectors: .chat-view, .input-bar, .buffer-list, .user-list,
 * .status-bar, .members-pane, .buflist-pane, .badge, .badge.hl, .nick-button,
 * and .style-weechat (on the window in the WeeChat layout).
 * Theme colors are available as @zchat_chat_bg, @zchat_chat_fg, @zchat_accent,
 * @zchat_bar_bg, @zchat_bar_fg, @zchat_sidebar_bg, @zchat_input_bg … and
 * libadwaita's own (@window_bg_color, @accent_bg_color, …).
 *
 * Example:
 *   .chat-view { letter-spacing: 0.2px; }
 *   .status-bar { font-weight: bold; }
 */
";

/// Which config slot a theme goes into: dark themes into `theme_name`,
/// light ones into `theme_name_light`. Outside "system" mode the scheme
/// follows the chosen theme.
pub fn select_into(app: &mut crate::config::Appearance, theme: &Theme) {
    use crate::config::ThemeMode;
    match theme.variant {
        Variant::Dark => app.theme_name = theme.id.clone(),
        Variant::Light => app.theme_name_light = theme.id.clone(),
    }
    if app.theme != ThemeMode::System {
        app.theme = match theme.variant {
            Variant::Dark => ThemeMode::Dark,
            Variant::Light => ThemeMode::Light,
        };
    }
}

/// Pick a free file path in the themes dir for `id`.
pub fn free_path(id: &str) -> PathBuf {
    let dir = themes_dir();
    let mut path = dir.join(format!("{id}.toml"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{id}-{n}.toml"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_parse_and_are_complete() {
        let r = Registry::load(Path::new("/nonexistent"));
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        for (id, _) in BUILTIN {
            let t = r.get(id).unwrap();
            assert_eq!(t.colors.mirc.len(), 16, "{id} mirc");
            assert!(t.colors.nicks.len() >= 6, "{id} nicks");
            for key in [
                "timestamp",
                "system",
                "error",
                "event",
                "notice",
                "action",
                "link",
                "hotlist_low",
                "hotlist_message",
                "hotlist_private",
                "hotlist_highlight",
                "bar_background",
                "bar_foreground",
                "bar_dim",
            ] {
                assert!(!t.colors.get(key).unwrap().is_empty(), "{id} lacks {key}");
            }
        }
        assert_eq!(r.get("Tokyo Night").unwrap().id, "tokyo-night");
        assert_eq!(r.get("zchat-light").unwrap().variant, Variant::Light);
    }

    #[test]
    fn inherits_and_roundtrip() {
        let mut r = Registry::load(Path::new("/nonexistent"));
        let f =
            parse("name = \"Mine\"\ninherits = \"nord\"\n[colors]\nlink = \"#ff0000\"\n").unwrap();
        r.upsert("mine".into(), f, Source::Script);
        let t = r.get("mine").unwrap();
        assert_eq!(t.colors.link, "#ff0000");
        assert_eq!(t.variant, Variant::Dark);
        assert_eq!(
            t.colors.background,
            r.get("nord").unwrap().colors.background
        );
        let back = parse(&t.to_toml()).unwrap();
        assert_eq!(back.colors, t.colors);
        assert_eq!(slug("  Tokyo Night!! "), "tokyo-night");
    }

    #[test]
    fn variant_guessed_from_background() {
        let mut r = Registry::default();
        let f = parse("name = \"x\"\n[colors]\nbackground = \"#fafafa\"\n").unwrap();
        r.upsert("x".into(), f, Source::Script);
        assert_eq!(r.get("x").unwrap().variant, Variant::Light);
    }
}
