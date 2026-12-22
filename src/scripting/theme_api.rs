//! Ruby theme queries (`Zchat.__host("theme_info")` & co.); the public
//! wrappers (`Zchat.theme`, `Zchat.set_theme`, `Zchat.define_theme`,
//! `Zchat.add_css`, `Zchat.remove_css`, `Zchat.themes`) are at the end of
//! `data/prelude.rb`, the thin `__theme_*` shims in its primitives section.
//!
//! JSON in, JSON out, so they work with both script backends. All of these
//! run on the GTK main thread.

use serde_json::{json, Map, Value as Json};

use crate::config::Colors;
use crate::ui::{theme, themes};

/// Answer a theme query, or `None` if `name` isn't one.
pub(super) fn query(name: &str, a: &[Json]) -> Option<Json> {
    let s = |i: usize| a.get(i).and_then(Json::as_str).unwrap_or("").to_string();
    Some(match name {
        "theme_info" => theme_info(),
        "theme_list" => theme_list(),
        "theme_exists" => Json::Bool(theme::find(&s(0)).is_some()),
        "define_theme" => match define_theme(&s(0), a.get(1), a.get(2), a.get(3), a.get(4)) {
            Ok(id) => json!({ "id": id }),
            Err(e) => json!({ "error": e }),
        },
        "add_css" => {
            theme::add_css(&s(0), &s(1));
            Json::Null
        }
        "remove_css" => Json::Bool(theme::remove_css(&s(0))),
        _ => return None,
    })
}

fn colors_map(c: &Colors) -> Map<String, Json> {
    let mut m = Map::new();
    for key in Colors::KEYS {
        let v = c.get(key).cloned().unwrap_or_default();
        if !v.is_empty() {
            m.insert(key.to_string(), Json::String(v));
        }
    }
    m
}

/// The active theme with the effective (override-applied) colors.
fn theme_info() -> Json {
    let t = theme::current();
    let c = theme::colors();
    json!({
        "id": t.id, "name": t.name, "variant": t.variant.label(),
        "author": t.author, "description": t.description,
        "source": t.source.label(), "colors": colors_map(&c),
        "nicks": c.nicks, "mirc": c.mirc,
    })
}

fn theme_list() -> Json {
    Json::Array(
        theme::all()
            .iter()
            .map(|t| {
                json!({
                    "id": t.id, "name": t.name, "variant": t.variant.label(),
                    "source": t.source.label(),
                })
            })
            .collect(),
    )
}

fn str_map(v: Option<&Json>) -> Vec<(String, String)> {
    match v {
        Some(Json::Object(o)) => o
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    Json::String(s) => s.clone(),
                    other => other.to_string(),
                };
                (k.clone(), v)
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn str_list(v: Option<&Json>) -> Vec<String> {
    match v {
        Some(Json::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(String::from)
                    .unwrap_or_else(|| x.to_string())
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `meta`/`colors` are String→String maps (the prelude normalizes keys).
/// Returns the theme's id.
fn define_theme(
    name: &str,
    meta: Option<&Json>,
    colors: Option<&Json>,
    nicks: Option<&Json>,
    mirc: Option<&Json>,
) -> Result<String, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("theme name is empty".into());
    }
    let mut file = themes::ThemeFile {
        name: name.clone(),
        ..Default::default()
    };
    for (k, v) in str_map(meta) {
        match k.as_str() {
            "author" => file.author = v,
            "description" => file.description = v,
            "inherits" | "base" => file.inherits = v,
            "css" => file.css = v,
            "variant" => {
                file.variant = Some(match v.as_str() {
                    "light" => themes::Variant::Light,
                    "dark" => themes::Variant::Dark,
                    _ => return Err(format!("variant must be :dark or :light, not {v}")),
                })
            }
            "font" | "chat_font" => file.fonts.chat = v,
            "input_font" => file.fonts.input = v,
            "list_font" => file.fonts.list = v,
            _ => return Err(format!("unknown theme option {k}")),
        }
    }
    for (k, v) in str_map(colors) {
        match file.colors.get_mut(&k) {
            Some(slot) => *slot = v,
            None => {
                return Err(format!(
                    "unknown color {k} (known: {})",
                    Colors::KEYS.join(", ")
                ))
            }
        }
    }
    let mirc = str_list(mirc);
    if !mirc.is_empty() && mirc.len() != 16 {
        return Err("mirc needs exactly 16 colors".into());
    }
    file.colors.nicks = str_list(nicks);
    file.colors.mirc = mirc;
    let id = themes::slug(&name);
    theme::define(id.clone(), file);
    Ok(id)
}
