//! Ruby theme primitives (`Zchat.__theme_info` & co.); the public wrappers
//! (`Zchat.theme`, `Zchat.set_theme`, `Zchat.define_theme`, `Zchat.add_css`,
//! `Zchat.remove_css`, `Zchat.themes`) are at the end of `data/prelude.rb`.
//!
//! All of these run on the GTK main thread (Ruby only runs there).

use magnus::{function, Error, RArray, RHash, RModule, Ruby};

use crate::config::Colors;
use crate::ui::{theme, themes};

pub fn register(m: &RModule) -> Result<(), Error> {
    m.define_module_function("__theme_info", function!(theme_info, 0))?;
    m.define_module_function("__theme_list", function!(theme_list, 0))?;
    m.define_module_function("__theme_exists", function!(theme_exists, 1))?;
    m.define_module_function("__define_theme", function!(define_theme, 5))?;
    m.define_module_function("__add_css", function!(add_css, 2))?;
    m.define_module_function("__remove_css", function!(remove_css, 1))?;
    Ok(())
}

fn colors_hash(ruby: &Ruby, c: &Colors) -> Result<RHash, Error> {
    let h = ruby.hash_new();
    for key in Colors::KEYS {
        let v = c.get(key).cloned().unwrap_or_default();
        if !v.is_empty() {
            h.aset(*key, v)?;
        }
    }
    Ok(h)
}

/// The active theme with the effective (override-applied) colors.
fn theme_info(ruby: &Ruby) -> Result<RHash, Error> {
    let t = theme::current();
    let c = theme::colors();
    let h = ruby.hash_new();
    h.aset(ruby.to_symbol("id"), t.id.as_str())?;
    h.aset(ruby.to_symbol("name"), t.name.as_str())?;
    h.aset(ruby.to_symbol("variant"), ruby.to_symbol(t.variant.label()))?;
    h.aset(ruby.to_symbol("author"), t.author.as_str())?;
    h.aset(ruby.to_symbol("description"), t.description.as_str())?;
    h.aset(ruby.to_symbol("source"), ruby.to_symbol(t.source.label()))?;
    h.aset(ruby.to_symbol("colors"), colors_hash(ruby, &c)?)?;
    h.aset(ruby.to_symbol("nicks"), ruby.ary_from_vec(c.nicks.clone()))?;
    h.aset(ruby.to_symbol("mirc"), ruby.ary_from_vec(c.mirc.clone()))?;
    Ok(h)
}

fn theme_list(ruby: &Ruby) -> Result<RArray, Error> {
    let out = ruby.ary_new();
    for t in theme::all() {
        let h = ruby.hash_new();
        h.aset(ruby.to_symbol("id"), t.id.as_str())?;
        h.aset(ruby.to_symbol("name"), t.name.as_str())?;
        h.aset(ruby.to_symbol("variant"), ruby.to_symbol(t.variant.label()))?;
        h.aset(ruby.to_symbol("source"), ruby.to_symbol(t.source.label()))?;
        out.push(h)?;
    }
    Ok(out)
}

fn theme_exists(name: String) -> bool {
    theme::find(&name).is_some()
}

/// `meta`/`colors` are String→String hashes (the prelude normalizes keys).
/// Returns the theme's id.
fn define_theme(
    ruby: &Ruby,
    name: String,
    meta: RHash,
    colors: RHash,
    nicks: Vec<String>,
    mirc: Vec<String>,
) -> Result<String, Error> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(Error::new(
            ruby.exception_arg_error(),
            "theme name is empty",
        ));
    }
    let mut file = themes::ThemeFile {
        name: name.clone(),
        ..Default::default()
    };
    let mut bad: Option<String> = None;
    meta.foreach(|k: String, v: String| {
        match k.as_str() {
            "author" => file.author = v,
            "description" => file.description = v,
            "inherits" | "base" => file.inherits = v,
            "css" => file.css = v,
            "variant" => {
                file.variant = match v.as_str() {
                    "light" => Some(themes::Variant::Light),
                    "dark" => Some(themes::Variant::Dark),
                    _ => {
                        bad = Some(format!("variant must be :dark or :light, not {v}"));
                        None
                    }
                }
            }
            "font" | "chat_font" => file.fonts.chat = v,
            "input_font" => file.fonts.input = v,
            "list_font" => file.fonts.list = v,
            _ => bad = Some(format!("unknown theme option {k}")),
        }
        Ok(magnus::r_hash::ForEach::Continue)
    })?;
    colors.foreach(|k: String, v: String| {
        match file.colors.get_mut(&k) {
            Some(slot) => *slot = v,
            None => {
                bad = Some(format!(
                    "unknown color {k} (known: {})",
                    Colors::KEYS.join(", ")
                ))
            }
        }
        Ok(magnus::r_hash::ForEach::Continue)
    })?;
    if let Some(msg) = bad {
        return Err(Error::new(ruby.exception_arg_error(), msg));
    }
    if !mirc.is_empty() && mirc.len() != 16 {
        return Err(Error::new(
            ruby.exception_arg_error(),
            "mirc needs exactly 16 colors",
        ));
    }
    file.colors.nicks = nicks;
    file.colors.mirc = mirc;
    let id = themes::slug(&name);
    theme::define(id.clone(), file);
    Ok(id)
}

fn add_css(id: String, css: String) {
    theme::add_css(&id, &css);
}

fn remove_css(id: String) -> bool {
    theme::remove_css(&id)
}
