//! The Script Manager (`/scripts`, main menu → Scripts…) and the `/script`
//! command: list, enable/disable, load/unload/reload, edit, create and
//! install scripts, per-script settings generated from the options scripts
//! declare, the Ruby backend choice, and a console with a Ruby REPL.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use super::commands::Ctx;
use super::window::{apply_config, sys, sys_err, toast, Engine, Shared};
use crate::scripting::{self, LogEntry, ScriptInfo, ScriptStatus, EXAMPLES};

const TEMPLATE: &str = r##"# NAME.rb — describe what this script does.
#
# API reference: https://github.com/cban1980/zchat/blob/main/docs/scripting.md

Zchat.register(name: "NAME", version: "0.1", author: "AUTHOR",
               description: "What it does, in one line")

cfg = Zchat.config
cfg.declare(:greeting, "hello", "What /NAME says") # editable in the Script Manager

Zchat.command("NAME", "/NAME [text] — say the greeting") do |args, ctx|
  Zchat.say("#{cfg[:greeting]} #{args}".strip, to: ctx[:buffer])
end

Zchat.on(:privmsg) do |ev|
  # ev[:from], ev[:target], ev[:text], ev[:network] …
  nil # return :eat to hide the message
end

Zchat.on_unload { Zchat.log("bye") }
"##;

// ---- Shared operations (dialog and /script) --------------------------------

fn dir_and_disabled(state: &Shared) -> (PathBuf, Vec<String>) {
    let st = state.borrow();
    (
        st.config.scripts_dir(),
        st.config.scripting.disabled.clone(),
    )
}

fn rescan(state: &Shared, engine: &Engine) {
    let (dir, disabled) = dir_and_disabled(state);
    if let Some(e) = engine.borrow_mut().as_mut() {
        e.rescan(&dir, &disabled);
    }
}

fn list(engine: &Engine) -> Vec<ScriptInfo> {
    engine
        .borrow()
        .as_ref()
        .map(|e| e.scripts())
        .unwrap_or_default()
}

/// Enable (load) or disable (unload, and remember) a script.
fn set_enabled(state: &Shared, engine: &Engine, name: &str, on: bool) -> Result<(), String> {
    let mut cfg = state.borrow().config.clone();
    cfg.scripting.disabled.retain(|d| d != name);
    if !on {
        cfg.scripting.disabled.push(name.to_string());
        cfg.scripting.disabled.sort();
    }
    let changed = cfg.scripting.disabled != state.borrow().config.scripting.disabled;
    if changed {
        apply_config(state, engine, cfg);
    }
    rescan(state, engine);
    let mut guard = engine.borrow_mut();
    let eng = guard.as_mut().ok_or("Ruby scripting is disabled")?;
    if on {
        eng.reload(name)
    } else {
        eng.unload(name);
        Ok(())
    }
}

fn reload(engine: &Engine, name: &str) -> Result<(), String> {
    match engine.borrow_mut().as_mut() {
        Some(e) => e.reload(name),
        None => Err("Ruby scripting is disabled".into()),
    }
}

fn unload(engine: &Engine, name: &str) -> bool {
    engine.borrow_mut().as_mut().is_some_and(|e| e.unload(name))
}

/// Install a bundled example and load it.
fn install(state: &Shared, engine: &Engine, name: &str) -> Result<PathBuf, String> {
    let (dir, _) = dir_and_disabled(state);
    let path = scripting::install_example(&dir, name).map_err(|e| e.to_string())?;
    rescan(state, engine);
    if let Some(e) = engine.borrow_mut().as_mut() {
        e.load_file(&path)?;
    }
    Ok(path)
}

/// Open a file (or folder) with the desktop's default application.
fn open_path(state: &Shared, path: &Path) {
    let window = state.borrow().w.window.clone();
    gtk::FileLauncher::new(Some(&gio::File::for_path(path))).launch(
        Some(&window),
        None::<&gio::Cancellable>,
        |_| {},
    );
}

/// `path` with the home folder shown as `~`.
fn tilde(path: &Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Make a valid script file name from what the user typed.
fn sanitize(name: &str) -> String {
    name.trim()
        .trim_end_matches(".rb")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn create(state: &Shared, engine: &Engine, name: &str) -> Result<PathBuf, String> {
    let name = sanitize(name);
    if name.is_empty() {
        return Err("give the script a name".into());
    }
    let (dir, _) = dir_and_disabled(state);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.rb"));
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    let author = state.borrow().config.identity.nick.clone();
    let body = TEMPLATE.replace("NAME", &name).replace("AUTHOR", &author);
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    rescan(state, engine);
    if let Some(e) = engine.borrow_mut().as_mut() {
        let _ = e.load_file(&path);
    }
    Ok(path)
}

fn status_word(s: &ScriptStatus) -> &'static str {
    match s {
        ScriptStatus::Loaded => "loaded",
        ScriptStatus::Disabled => "disabled",
        ScriptStatus::Failed(_) => "error",
        ScriptStatus::Unloaded => "not loaded",
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

// ---- /script ---------------------------------------------------------------

/// `/script [list|load|unload|reload|enable|disable|install|edit] [name]`
pub(super) fn command(state: &Shared, engine: &Engine, ctx: &Ctx, args: &str) {
    let (net, cur) = (ctx.net, ctx.buffer.as_str());
    let (sub, name) = args.split_once(' ').unwrap_or((args, ""));
    let name = name.trim().trim_end_matches(".rb");
    if engine.borrow().is_none() {
        return sys_err(state, net, cur, "Ruby scripting is disabled");
    }
    let need = |what: &str| {
        sys_err(state, net, cur, &format!("usage: /script {what} <name>"));
    };
    let report = |r: Result<(), String>, ok: &str| match r {
        Ok(()) => sys(state, net, cur, ok),
        Err(e) => sys_err(state, net, cur, first_line(&e)),
    };
    match sub {
        "" | "list" => {
            rescan(state, engine);
            let scripts = list(engine);
            if scripts.is_empty() {
                sys(state, net, cur, "No scripts. /script install <example> or /scripts to add one.");
            }
            for s in scripts {
                let title = if s.title.is_empty() || s.title == s.name {
                    String::new()
                } else {
                    format!(" — {}", s.title)
                };
                let ver = if s.version.is_empty() {
                    String::new()
                } else {
                    format!(" v{}", s.version)
                };
                sys(
                    state,
                    net,
                    cur,
                    &format!("  {:<10} {}{ver}{title}", status_word(&s.status), s.name),
                );
            }
        }
        "load" | "reload" if name.is_empty() => {
            super::commands::reload_scripts(state, engine);
        }
        "load" | "reload" => {
            rescan(state, engine);
            let known = engine.borrow().as_ref().and_then(|e| e.path_of(name));
            let r = match known {
                Some(_) => reload(engine, name),
                None => {
                    let p = PathBuf::from(name);
                    match engine.borrow_mut().as_mut() {
                        Some(e) => e.load_file(&p),
                        None => Err("Ruby scripting is disabled".into()),
                    }
                }
            };
            report(r, &format!("Loaded {name}"));
        }
        "unload" if name.is_empty() => need("unload"),
        "unload" => {
            if unload(engine, name) {
                sys(state, net, cur, &format!("Unloaded {name}"));
            } else {
                sys_err(state, net, cur, &format!("No script named {name}"));
            }
        }
        "enable" | "disable" if name.is_empty() => need(sub),
        "enable" | "disable" => {
            let on = sub == "enable";
            report(
                set_enabled(state, engine, name, on),
                &format!("{name} {}", if on { "enabled" } else { "disabled" }),
            );
        }
        "install" if name.is_empty() => {
            sys(state, net, cur, "Bundled examples (/script install <name>):");
            for e in EXAMPLES {
                sys(state, net, cur, &format!("  {:<14} {}", e.name(), e.description()));
            }
        }
        "install" => match install(state, engine, name) {
            Ok(p) => sys(state, net, cur, &format!("Installed and loaded {}", p.display())),
            Err(e) => sys_err(state, net, cur, first_line(&e)),
        },
        "edit" if name.is_empty() => need("edit"),
        "edit" => {
            rescan(state, engine);
            match engine.borrow().as_ref().and_then(|e| e.path_of(name)) {
                Some(p) => open_path(state, &p),
                None => sys_err(state, net, cur, &format!("No script named {name}")),
            }
        }
        other => sys_err(
            state,
            net,
            cur,
            &format!("unknown /script subcommand {other} (list, load, unload, reload, enable, disable, install, edit)"),
        ),
    }
}

// ---- The dialog ------------------------------------------------------------

struct Ui {
    state: Shared,
    engine: Engine,
    dialog: adw::PreferencesDialog,
    installed: adw::PreferencesGroup,
    examples: adw::PreferencesGroup,
    rows: RefCell<Vec<(adw::PreferencesGroup, gtk::Widget)>>,
}

/// Open the Script Manager.
pub(super) fn present(state: &Shared, engine: &Engine) {
    present_at(state, engine, None);
}

/// Open the Script Manager, at script `open`'s own page if it is loaded.
pub(super) fn present_at(state: &Shared, engine: &Engine, open: Option<&str>) {
    let window = state.borrow().w.window.clone();
    if engine.borrow().is_none() {
        toast(state, "Ruby scripting is disabled (Preferences)");
        return;
    }
    rescan(state, engine);

    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Scripts");
    dialog.set_search_enabled(true);
    dialog.set_content_width(680);
    dialog.set_content_height(720);

    let page = adw::PreferencesPage::builder()
        .name("scripts")
        .title("Scripts")
        .icon_name("text-x-script-symbolic")
        .build();
    page.add(&ruby_group(state, engine));

    let installed = adw::PreferencesGroup::builder()
        .title("Installed")
        .description(format!(
            "Scripts in {}. Click one for details and settings.",
            super::esc(&tilde(&dir_and_disabled(state).0))
        ))
        .build();
    let examples = adw::PreferencesGroup::builder()
        .title("Examples")
        .description(
            "Bundled with zchat. Installing copies one into your scripts folder and loads it.",
        )
        .build();
    page.add(&installed);
    page.add(&examples);
    dialog.add(&page);

    let ui = Rc::new(Ui {
        state: state.clone(),
        engine: engine.clone(),
        dialog: dialog.clone(),
        installed,
        examples,
        rows: RefCell::new(Vec::new()),
    });
    header_buttons(&ui);
    refresh(&ui);
    OPEN.with(|o| *o.borrow_mut() = Rc::downgrade(&ui));

    dialog.add(&console_page(state, engine));
    dialog.connect_closed(|_| {
        scripting::set_log_listener(None);
        OPEN.with(|o| *o.borrow_mut() = std::rc::Weak::new());
    });
    dialog.present(Some(&window));
    if let Some(name) = open {
        script_page(&ui, name);
    }
}

fn ruby_group(state: &Shared, engine: &Engine) -> adw::PreferencesGroup {
    let (kind, version, running) = engine
        .borrow()
        .as_ref()
        .map(|e| (e.backend_kind(), e.ruby_version(), e.running()))
        .unwrap_or(("none", String::new(), false));
    let cfg = state.borrow().config.scripting.clone();
    let g = adw::PreferencesGroup::builder()
        .title("Ruby")
        .description("Changing the backend or interpreter takes effect after restarting zchat.")
        .build();
    let status = adw::ActionRow::builder()
        .title(if running {
            format!("Running: {kind}")
        } else {
            format!("Not running: {kind} (restarting…)")
        })
        .subtitle(&version)
        .subtitle_selectable(true)
        .build();
    status.add_prefix(&gtk::Image::from_icon_name(if running {
        "emblem-ok-symbolic"
    } else {
        "dialog-warning-symbolic"
    }));
    g.add(&status);

    let backend = adw::ComboRow::builder()
        .title("Backend")
        .subtitle("Run scripts inside zchat, or in a separate ruby process (3.0 or newer, with your own gems, isolated from crashes)")
        .model(&gtk::StringList::new(&["Embedded", "External"]))
        .selected(u32::from(cfg.backend == "external"))
        .build();
    let ruby = adw::EntryRow::builder()
        .title("Ruby command (external backend)")
        .text(&cfg.ruby)
        .show_apply_button(true)
        .visible(cfg.backend == "external" || cfg!(windows))
        .build();
    ruby.set_tooltip_text(Some(
        "e.g. ruby, ~/.rbenv/versions/3.2.4/bin/ruby, mise exec ruby@3.3 -- ruby",
    ));
    {
        let (state, engine, ruby) = (state.clone(), engine.clone(), ruby.clone());
        backend.connect_selected_notify(move |r| {
            let external = r.selected() == 1;
            ruby.set_visible(external);
            let mut cfg = state.borrow().config.clone();
            cfg.scripting.backend = if external { "external" } else { "embedded" }.into();
            apply_config(&state, &engine, cfg);
        });
    }
    {
        let (state, engine) = (state.clone(), engine.clone());
        ruby.connect_apply(move |r| {
            let mut cfg = state.borrow().config.clone();
            cfg.scripting.ruby = r.text().trim().to_string();
            apply_config(&state, &engine, cfg);
        });
    }
    // The Windows client only has the external backend.
    backend.set_visible(cfg!(unix));
    g.add(&backend);
    g.add(&ruby);

    let autoload = adw::SwitchRow::builder()
        .title("Load scripts at startup")
        .subtitle("Every enabled script in the scripts folder, and new ones added while zchat runs")
        .active(cfg.autoload)
        .build();
    {
        let (state, engine) = (state.clone(), engine.clone());
        autoload.connect_active_notify(move |r| {
            let mut cfg = state.borrow().config.clone();
            cfg.scripting.autoload = r.is_active();
            apply_config(&state, &engine, cfg);
        });
    }
    g.add(&autoload);
    let watch = adw::SwitchRow::builder()
        .title("Follow the scripts folder")
        .subtitle("Reload a script when its file is saved, unload it when the file is deleted")
        .active(cfg.watch)
        .build();
    {
        let (state, engine) = (state.clone(), engine.clone());
        watch.connect_active_notify(move |r| {
            let mut cfg = state.borrow().config.clone();
            cfg.scripting.watch = r.is_active();
            apply_config(&state, &engine, cfg);
        });
    }
    g.add(&watch);
    g
}

fn flat_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tip));
    b.set_valign(gtk::Align::Center);
    b.add_css_class("flat");
    b
}

fn header_buttons(ui: &Rc<Ui>) {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let new = flat_button("document-new-symbolic", "New script from a template…");
    let folder = flat_button("folder-open-symbolic", "Open the scripts folder");
    let reload_all = flat_button("view-refresh-symbolic", "Reload all scripts");
    bx.append(&new);
    bx.append(&folder);
    bx.append(&reload_all);
    ui.installed.set_header_suffix(Some(&bx));
    {
        let ui = ui.clone();
        new.connect_clicked(move |_| new_script_dialog(&ui));
    }
    {
        let ui = ui.clone();
        folder.connect_clicked(move |_| {
            let (dir, _) = dir_and_disabled(&ui.state);
            let _ = std::fs::create_dir_all(&dir);
            open_path(&ui.state, &dir);
        });
    }
    {
        let ui = ui.clone();
        reload_all.connect_clicked(move |_| {
            super::commands::reload_scripts(&ui.state, &ui.engine);
            refresh(&ui);
        });
    }
}

thread_local! {
    /// The Script Manager while it is open.
    static OPEN: RefCell<std::rc::Weak<Ui>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// Update the open Script Manager's list (after the folder watcher loaded
/// or unloaded scripts).
pub(super) fn refresh_open() {
    if let Some(ui) = OPEN.with(|o| o.borrow().upgrade()) {
        refresh(&ui);
    }
}

/// Rebuild the Installed and Examples lists.
fn refresh(ui: &Rc<Ui>) {
    for (g, w) in ui.rows.borrow_mut().drain(..) {
        g.remove(&w);
    }
    rescan(&ui.state, &ui.engine);
    let scripts = list(&ui.engine);
    let mut rows = Vec::new();
    if scripts.is_empty() {
        let r = adw::ActionRow::builder()
            .title("No scripts yet")
            .subtitle("Create one with the + button, or install an example below")
            .build();
        ui.installed.add(&r);
        rows.push((ui.installed.clone(), r.upcast()));
    }
    for s in &scripts {
        let r = script_row(ui, s);
        ui.installed.add(&r);
        rows.push((ui.installed.clone(), r.upcast()));
    }
    for ex in EXAMPLES {
        let installed = scripts.iter().any(|s| s.name == ex.name());
        let r = adw::ActionRow::builder()
            .title(ex.name())
            .subtitle(super::esc(&ex.description()))
            .build();
        if installed {
            let l = gtk::Label::new(Some("Installed"));
            l.add_css_class("dim-label");
            r.add_suffix(&l);
        } else {
            let b = gtk::Button::with_label("Install");
            b.set_valign(gtk::Align::Center);
            let (ui2, name) = (ui.clone(), ex.name());
            b.connect_clicked(move |_| {
                match install(&ui2.state, &ui2.engine, name) {
                    Ok(_) => toast(&ui2.state, &format!("Installed {name}")),
                    Err(e) => toast(&ui2.state, first_line(&e)),
                }
                let ui3 = ui2.clone();
                glib::idle_add_local_once(move || refresh(&ui3));
            });
            r.add_suffix(&b);
        }
        ui.examples.add(&r);
        rows.push((ui.examples.clone(), r.upcast()));
    }
    *ui.rows.borrow_mut() = rows;
}

fn script_row(ui: &Rc<Ui>, s: &ScriptInfo) -> adw::ActionRow {
    let title = if s.title.is_empty() {
        &s.name
    } else {
        &s.title
    };
    let mut sub = vec![format!("{}.rb", s.name)];
    if !s.version.is_empty() {
        sub.push(format!("v{}", s.version));
    }
    if !s.author.is_empty() {
        sub.push(s.author.clone());
    }
    let mut subtitle = sub.join(" · ");
    match &s.status {
        ScriptStatus::Failed(e) => subtitle = format!("{subtitle}\n⚠ {}", first_line(e)),
        ScriptStatus::Loaded if !s.description.is_empty() => {
            subtitle = format!("{subtitle} — {}", s.description)
        }
        ScriptStatus::Loaded => {}
        other => subtitle = format!("{subtitle} — {}", status_word(other)),
    }
    let r = adw::ActionRow::builder()
        .title(super::esc(title))
        .subtitle(super::esc(&subtitle))
        .activatable(true)
        .build();
    let (icon, tip) = match &s.status {
        ScriptStatus::Loaded => ("emblem-ok-symbolic", "Loaded"),
        ScriptStatus::Failed(_) => ("dialog-warning-symbolic", "Failed to load"),
        ScriptStatus::Disabled => ("media-playback-pause-symbolic", "Disabled"),
        ScriptStatus::Unloaded => ("media-playback-stop-symbolic", "Not loaded"),
    };
    let img = gtk::Image::from_icon_name(icon);
    img.set_tooltip_text(Some(tip));
    if matches!(s.status, ScriptStatus::Failed(_)) {
        img.add_css_class("warning");
    }
    r.add_prefix(&img);

    let sw = gtk::Switch::builder()
        .active(s.status != ScriptStatus::Disabled)
        .valign(gtk::Align::Center)
        .tooltip_text("Enabled (loaded at startup)")
        .build();
    {
        let (ui, name) = (ui.clone(), s.name.clone());
        sw.connect_state_set(move |_, on| {
            if let Err(e) = set_enabled(&ui.state, &ui.engine, &name, on) {
                toast(&ui.state, first_line(&e));
            }
            let ui2 = ui.clone();
            glib::idle_add_local_once(move || refresh(&ui2));
            glib::Propagation::Proceed
        });
    }
    r.add_suffix(&sw);
    r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    {
        let (ui, name) = (ui.clone(), s.name.clone());
        r.connect_activated(move |_| script_page(&ui, &name));
    }
    r
}

fn new_script_dialog(ui: &Rc<Ui>) {
    let alert = adw::AlertDialog::new(
        Some("New Script"),
        Some("A script with a command, an event handler and a setting is created in your scripts folder, loaded, and opened in your editor."),
    );
    let entry = gtk::Entry::builder()
        .placeholder_text("name (letters, digits, - and _)")
        .activates_default(true)
        .build();
    alert.set_extra_child(Some(&entry));
    alert.add_responses(&[("cancel", "Cancel"), ("create", "Create")]);
    alert.set_response_appearance("create", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("create"));
    alert.set_close_response("cancel");
    let ui2 = ui.clone();
    alert.connect_response(None, move |_, resp| {
        if resp != "create" {
            return;
        }
        match create(&ui2.state, &ui2.engine, &entry.text()) {
            Ok(path) => {
                open_path(&ui2.state, &path);
                refresh(&ui2);
            }
            Err(e) => toast(&ui2.state, &e),
        }
    });
    alert.present(Some(&ui.dialog));
}

/// Details, actions and settings of one script (a subpage).
fn script_page(ui: &Rc<Ui>, name: &str) {
    let Some(s) = list(&ui.engine).into_iter().find(|s| s.name == name) else {
        return;
    };
    let page = adw::PreferencesPage::new();

    let about = adw::PreferencesGroup::builder().title("About").build();
    let row = |title: &str, value: &str| {
        let r = adw::ActionRow::builder()
            .title(title)
            .subtitle(super::esc(value))
            .subtitle_selectable(true)
            .build();
        r.add_css_class("property");
        r
    };
    about.add(&row("File", &s.path.display().to_string()));
    about.add(&row("Status", status_word(&s.status)));
    for (t, v) in [
        ("Version", &s.version),
        ("Author", &s.author),
        ("Description", &s.description),
        ("Commands", &s.commands),
    ] {
        if !v.is_empty() {
            about.add(&row(t, v));
        }
    }
    if let ScriptStatus::Failed(e) = &s.status {
        let r = row("Error", e);
        r.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        about.add(&r);
    }
    page.add(&about);

    let actions = adw::PreferencesGroup::builder().title("Actions").build();
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bx.set_halign(gtk::Align::Start);
    let loaded = s.status == ScriptStatus::Loaded;
    let reload_b = gtk::Button::with_label(if loaded { "Reload" } else { "Load" });
    reload_b.add_css_class("suggested-action");
    let unload_b = gtk::Button::with_label("Unload");
    unload_b.set_sensitive(loaded);
    let edit_b = gtk::Button::with_label("Edit");
    bx.append(&reload_b);
    bx.append(&unload_b);
    bx.append(&edit_b);
    actions.add(&bx);
    page.add(&actions);
    {
        let (ui, name) = (ui.clone(), s.name.clone());
        reload_b.connect_clicked(move |_| {
            match reload(&ui.engine, &name) {
                Ok(()) => toast(&ui.state, &format!("Reloaded {name}")),
                Err(e) => toast(&ui.state, first_line(&e)),
            }
            ui.dialog.pop_subpage();
            refresh(&ui);
            script_page(&ui, &name);
        });
    }
    {
        let (ui, name) = (ui.clone(), s.name.clone());
        unload_b.connect_clicked(move |_| {
            unload(&ui.engine, &name);
            ui.dialog.pop_subpage();
            refresh(&ui);
        });
    }
    {
        let (ui, path) = (ui.clone(), s.path.clone());
        edit_b.connect_clicked(move |_| open_path(&ui.state, &path));
    }

    let opts = ui
        .engine
        .borrow()
        .as_ref()
        .map(|e| e.options(name))
        .unwrap_or_default();
    if !opts.is_empty() {
        let g = adw::PreferencesGroup::builder()
            .title("Settings")
            .description("Saved immediately; the script sees the new value at once.")
            .build();
        for o in opts {
            g.add(&option_row(ui, name, o));
        }
        page.add(&g);
    }

    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&page));
    let title = if s.title.is_empty() {
        s.name.clone()
    } else {
        s.title.clone()
    };
    let sub = adw::NavigationPage::new(&tv, &title);
    {
        let ui = ui.clone();
        sub.connect_hidden(move |_| refresh(&ui));
    }
    ui.dialog.push_subpage(&sub);
}

fn humanize(key: &str) -> String {
    let s = key.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => s,
    }
}

fn option_row(ui: &Rc<Ui>, script: &str, o: scripting::ScriptOption) -> gtk::Widget {
    let set = {
        let (engine, script, key) = (ui.engine.clone(), script.to_string(), o.key.clone());
        move |v: String| {
            if let Some(e) = engine.borrow().as_ref() {
                e.set_option(&script, &key, &v);
            }
        }
    };
    let title = humanize(&o.key);
    let tip = format!("{} (default: {})", o.key, o.default);
    match o.kind.as_str() {
        "bool" => {
            let r = adw::SwitchRow::builder()
                .title(&title)
                .subtitle(super::esc(&o.description))
                .active(o.value == "true")
                .tooltip_text(&tip)
                .build();
            r.connect_active_notify(move |r| set(r.is_active().to_string()));
            r.upcast()
        }
        "int" | "float" => {
            let float = o.kind == "float";
            let r = adw::SpinRow::with_range(-1e9, 1e9, if float { 0.1 } else { 1.0 });
            r.set_digits(if float { 2 } else { 0 });
            r.set_title(&title);
            r.set_subtitle(&super::esc(&o.description));
            r.set_tooltip_text(Some(&tip));
            r.set_value(o.value.parse().unwrap_or(0.0));
            r.connect_value_notify(move |r| {
                set(if float {
                    r.value().to_string()
                } else {
                    (r.value().round() as i64).to_string()
                })
            });
            r.upcast()
        }
        "choice" => {
            let strs: Vec<&str> = o.choices.iter().map(String::as_str).collect();
            let r = adw::ComboRow::builder()
                .title(&title)
                .subtitle(super::esc(&o.description))
                .model(&gtk::StringList::new(&strs))
                .tooltip_text(&tip)
                .build();
            if let Some(i) = o.choices.iter().position(|c| *c == o.value) {
                r.set_selected(i as u32);
            }
            let choices = o.choices.clone();
            r.connect_selected_notify(move |r| {
                if let Some(c) = choices.get(r.selected() as usize) {
                    set(c.clone());
                }
            });
            r.upcast()
        }
        "password" => {
            let r = adw::PasswordEntryRow::builder()
                .title(if o.description.is_empty() {
                    &title
                } else {
                    &o.description
                })
                .text(&o.value)
                .show_apply_button(true)
                .tooltip_text(&o.key)
                .build();
            r.connect_apply(move |r| set(r.text().to_string()));
            r.upcast()
        }
        kind => {
            let r = adw::EntryRow::builder()
                .title(if o.description.is_empty() {
                    &title
                } else {
                    &o.description
                })
                .text(&o.value)
                .show_apply_button(true)
                .tooltip_text(&tip)
                .build();
            let set = Rc::new(set);
            if matches!(kind, "folder" | "file") {
                r.add_suffix(&choose_button(&r, kind == "folder", &title, set.clone()));
            }
            r.connect_apply(move |r| set(r.text().to_string()));
            r.upcast()
        }
    }
}

/// The button that picks the path of a `folder` or `file` option.
fn choose_button(
    row: &adw::EntryRow,
    folder: bool,
    title: &str,
    set: Rc<impl Fn(String) + 'static>,
) -> gtk::Button {
    let (icon, tip) = if folder {
        ("folder-open-symbolic", "Choose folder…")
    } else {
        ("document-open-symbolic", "Choose file…")
    };
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let (row, title) = (row.downgrade(), title.to_string());
    button.connect_clicked(move |b| {
        let Some(r) = row.upgrade() else { return };
        let dialog = gtk::FileDialog::builder().title(&title).modal(true).build();
        // Start where the option points now.
        let now = r.text();
        if !now.is_empty() {
            let now = gio::File::for_parse_name(&now);
            if folder {
                dialog.set_initial_folder(Some(&now));
            } else {
                dialog.set_initial_file(Some(&now));
            }
        }
        let (row, set) = (row.clone(), set.clone());
        let done = move |res: Result<gio::File, glib::Error>| {
            let Some(path) = res.ok().and_then(|f| f.path()) else {
                return;
            };
            let path = path.to_string_lossy();
            if let Some(r) = row.upgrade() {
                // Saved right away: there is nothing left to apply.
                r.set_show_apply_button(false);
                r.set_text(&path);
                r.set_show_apply_button(true);
            }
            set(path.into_owned());
        };
        let parent = b.root().and_downcast::<gtk::Window>();
        if folder {
            dialog.select_folder(parent.as_ref(), None::<&gio::Cancellable>, done);
        } else {
            dialog.open(parent.as_ref(), None::<&gio::Cancellable>, done);
        }
    });
    button
}

// ---- Console ---------------------------------------------------------------

fn console_page(state: &Shared, engine: &Engine) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .name("console")
        .title("Console")
        .icon_name("utilities-terminal-symbolic")
        .build();
    let g = adw::PreferencesGroup::builder()
        .title("Console")
        .description("Script errors with backtraces, Zchat.log output and a Ruby REPL (locals persist; runs in the current buffer's context).")
        .build();

    let buf = gtk::TextBuffer::new(None);
    for (name, color) in [
        ("error", "#e5534b"),
        ("warn", "#d29922"),
        ("dim", "#8b949e"),
        ("result", "#57ab5a"),
    ] {
        let t = gtk::TextTag::new(Some(name));
        t.set_foreground(Some(color));
        buf.tag_table().add(&t);
    }
    let bold = gtk::TextTag::new(Some("input"));
    bold.set_weight(700);
    buf.tag_table().add(&bold);

    let view = gtk::TextView::builder()
        .buffer(&buf)
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(8)
        .right_margin(8)
        .top_margin(6)
        .bottom_margin(6)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&view)
        .min_content_height(420)
        .vexpand(true)
        .build();
    scroller.add_css_class("card");

    let append: Rc<dyn Fn(&LogEntry)> = {
        let (buf, view) = (buf.clone(), view.clone());
        Rc::new(move |e: &LogEntry| {
            let mut it = buf.end_iter();
            if buf.char_count() > 0 {
                buf.insert(&mut it, "\n");
            }
            buf.insert_with_tags_by_name(&mut it, &format!("{} ", e.time), &["dim"]);
            let tag = match e.level.as_str() {
                "error" => "error",
                "warn" => "warn",
                "input" => "input",
                "result" => "result",
                _ => "",
            };
            let who = if e.level == "input" || e.level == "result" {
                String::new()
            } else {
                format!("[{}] ", e.script)
            };
            let text = format!("{who}{}", e.text);
            if tag.is_empty() {
                buf.insert(&mut it, &text);
            } else {
                buf.insert_with_tags_by_name(&mut it, &text, &[tag]);
            }
            let mark = buf.create_mark(None, &buf.end_iter(), false);
            view.scroll_mark_onscreen(&mark);
            buf.delete_mark(&mark);
        })
    };
    for e in scripting::log_entries() {
        append(&e);
    }
    scripting::set_log_listener(Some(append));

    let entry = gtk::Entry::builder()
        .placeholder_text("Ruby — e.g. Zchat.buffers.map { |b| b[:name] }")
        .hexpand(true)
        .build();
    entry.add_css_class("monospace");
    let clear = flat_button("edit-clear-all-symbolic", "Clear the console");
    {
        let buf = buf.clone();
        clear.connect_clicked(move |_| {
            scripting::clear_log();
            buf.set_text("");
        });
    }
    let history: Rc<RefCell<(Vec<String>, usize)>> = Rc::new(RefCell::new((Vec::new(), 0)));
    {
        let (engine, history) = (engine.clone(), history.clone());
        let _ = state;
        entry.connect_activate(move |e| {
            let code = e.text().to_string();
            if code.trim().is_empty() {
                return;
            }
            e.set_text("");
            {
                let mut h = history.borrow_mut();
                h.0.push(code.clone());
                h.1 = h.0.len();
            }
            scripting::log("input", "console", &format!("› {code}"));
            scripting::sync_context();
            let res = engine.borrow().as_ref().map(|eng| eng.eval_console(&code));
            match res {
                Some((true, out)) => scripting::log("result", "console", &format!("⇒ {out}")),
                Some((false, out)) => scripting::log("error", "console", &out),
                None => scripting::log("error", "console", "Ruby scripting is disabled"),
            }
        });
    }
    // Up/Down: REPL history.
    {
        let keys = gtk::EventControllerKey::new();
        let (entry2, history) = (entry.clone(), history.clone());
        keys.connect_key_pressed(move |_, key, _, _| {
            let mut h = history.borrow_mut();
            let (list, pos) = (&h.0, h.1);
            let new = match key {
                gtk::gdk::Key::Up if pos > 0 => pos - 1,
                gtk::gdk::Key::Down if pos < list.len() => pos + 1,
                _ => return glib::Propagation::Proceed,
            };
            let text = list.get(new).cloned().unwrap_or_default();
            h.1 = new;
            entry2.set_text(&text);
            entry2.set_position(-1);
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
    }

    let input = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    input.set_margin_top(8);
    input.append(&gtk::Label::new(Some("rb›")));
    input.append(&entry);
    input.append(&clear);

    let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bx.append(&scroller);
    bx.append(&input);
    g.add(&bx);
    page.add(&g);
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names_and_template_is_valid() {
        assert_eq!(sanitize(" my script.rb "), "my_script");
        assert_eq!(sanitize("ok-name_1"), "ok-name_1");
        assert_eq!(humanize("max_per_minute"), "Max per minute");
        assert!(TEMPLATE.contains("Zchat.register("));
    }
}
