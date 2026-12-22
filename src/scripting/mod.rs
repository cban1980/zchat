//! Embedded Ruby (MRI) scripting via `magnus`.
//!
//! MRI is single-threaded with respect to its VM, so the engine is created and
//! used exclusively on the GTK main thread. Ruby handlers never run on the
//! Tokio thread; events are marshalled to the main loop first.

use std::path::{Path, PathBuf};

mod theme_api;

use magnus::{embed, function, prelude::*, RHash, RModule, Ruby, Value};

use std::cell::Cell;

use crate::event::{emit_app_event, emit_command, AppEvent, ClientCommand, NetId};

thread_local! {
    /// The network the currently-running Ruby code acts on. Set by
    /// [`ScriptEngine::set_context`] before every call into Ruby.
    static CURRENT_NET: Cell<NetId> = const { Cell::new(0) };
}

const PRELUDE: &str = include_str!("../../data/prelude.rb");

pub struct ScriptEngine {
    // Keeps the Ruby VM alive; dropping it tears the VM down.
    _vm: embed::Cleanup,
    loaded: Vec<PathBuf>,
}

// ---- Native primitives exposed to Ruby -----------------------------------

fn rb_send_raw(line: String) {
    emit_command(CURRENT_NET.get(), ClientCommand::Raw(line));
}

fn rb_print(buffer: Option<String>, text: String) {
    emit_app_event(CURRENT_NET.get(), AppEvent::Script { buffer, text });
}

fn rb_exec(buffer: Option<String>, line: String) {
    emit_app_event(CURRENT_NET.get(), AppEvent::ScriptCommand { buffer, line });
}

impl ScriptEngine {
    /// Boot the Ruby VM and evaluate the prelude.
    ///
    /// # Safety-ish
    /// Must be called at most once per process, on the main thread.
    pub fn new() -> Result<ScriptEngine, String> {
        // SAFETY: called once, on the main thread, before any other Ruby use.
        let vm = unsafe { embed::init() };
        let ruby: &Ruby = &vm;

        let setup = || -> Result<(), magnus::Error> {
            let m = ruby.define_module("Zchat")?;
            m.define_module_function("__send_raw", function!(rb_send_raw, 1))?;
            m.define_module_function("__print", function!(rb_print, 2))?;
            m.define_module_function("__exec", function!(rb_exec, 2))?;
            theme_api::register(&m)?;
            ruby.eval::<Value>(PRELUDE)?;
            Ok(())
        };
        setup().map_err(|e| format!("ruby prelude failed: {e}"))?;

        Ok(ScriptEngine {
            _vm: vm,
            loaded: Vec::new(),
        })
    }

    fn ruby(&self) -> &Ruby {
        &self._vm
    }

    fn module(&self) -> Option<RModule> {
        self.ruby()
            .class_object()
            .const_get::<_, RModule>("Zchat")
            .ok()
    }

    /// Ruby version string, for the status buffer banner.
    pub fn ruby_version(&self) -> String {
        self.ruby()
            .eval::<String>("RUBY_DESCRIPTION")
            .unwrap_or_else(|_| "ruby (unknown)".into())
    }

    /// Load every `*.rb` in `dir` (sorted, so `00-foo.rb` style ordering works).
    pub fn load_dir(&mut self, dir: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "rb"))
            .collect();
        files.sort();
        files.into_iter().filter(|f| self.load_file(f)).count()
    }

    /// Load a single script. Errors are reported into the status buffer by
    /// the prelude; returns whether it loaded cleanly.
    pub fn load_file(&mut self, path: &Path) -> bool {
        let Some(m) = self.module() else { return false };
        let ok = m
            .funcall::<_, _, bool>("__load", (path.to_string_lossy().to_string(),))
            .unwrap_or(false);
        if ok {
            self.loaded.push(path.to_path_buf());
        }
        ok
    }

    pub fn loaded(&self) -> &[PathBuf] {
        &self.loaded
    }

    /// Update the context scripts see: current buffer, own nick and network.
    pub fn set_context(&self, net: NetId, network: &str, buffer: &str, nick: &str) {
        CURRENT_NET.set(net);
        if let Some(m) = self.module() {
            let _ = m.funcall::<_, _, Value>(
                "__set_context",
                (
                    buffer.to_string(),
                    nick.to_string(),
                    network.to_string(),
                    net,
                ),
            );
        }
    }

    /// Script-registered menu items for a context (`"nick"`, `"channel"`, …):
    /// `(id, label)` pairs; labels may contain `/` for submenus.
    pub fn menu_items(&self, context: &str) -> Vec<(i64, String)> {
        let Some(m) = self.module() else {
            return vec![];
        };
        m.funcall::<_, _, Vec<(i64, String)>>("__menu_items", (self.ruby().to_symbol(context),))
            .unwrap_or_default()
    }

    /// Run a script menu item with the popup's context fields.
    pub fn run_menu(&self, id: i64, fields: &[(&str, String)]) {
        let Some(m) = self.module() else { return };
        let ruby = self.ruby();
        let hash = ruby.hash_new();
        for (k, v) in fields {
            let _ = hash.aset(ruby.to_symbol(k), v.as_str());
        }
        let _ = m.funcall::<_, _, Value>("__run_menu", (id, hash));
    }

    /// Fire an event at Ruby handlers. Returns true if a handler returned `:eat`.
    pub fn dispatch(&self, event: &str, fields: &[(&str, String)]) -> bool {
        let Some(m) = self.module() else { return false };
        let ruby = self.ruby();
        let hash = ruby.hash_new();
        for (k, v) in fields {
            let _ = hash.aset(ruby.to_symbol(k), v.as_str());
        }
        let _ = hash.aset(ruby.to_symbol("event"), ruby.to_symbol(event));
        dispatch_call(&m, ruby, event, hash)
    }

    /// Try a `/command` registered by a script. Returns true if handled.
    pub fn run_command(&self, name: &str, args: &str) -> bool {
        let Some(m) = self.module() else { return false };
        m.funcall::<_, _, bool>("__run_command", (name.to_string(), args.to_string()))
            .unwrap_or(false)
    }

    /// Evaluate arbitrary Ruby (for `/rb <code>`); returns `inspect` of the result.
    pub fn eval(&self, code: &str) -> String {
        let wrapped = format!(
            "begin; ({code}).inspect; rescue Exception => e; \"#{{e.class}}: #{{e.message}}\"; end"
        );
        match self.ruby().eval::<String>(&wrapped) {
            Ok(s) => s,
            Err(e) => format!("error: {e}"),
        }
    }

    /// Names and help strings of script-registered commands.
    pub fn commands(&self) -> Vec<(String, Option<String>)> {
        let Some(m) = self.module() else {
            return vec![];
        };
        let Ok(h) = m.funcall::<_, _, RHash>("commands", ()) else {
            return vec![];
        };
        let mut out = Vec::new();
        let _ = h.foreach(|k: String, v: Option<String>| {
            out.push((k, v));
            Ok(magnus::r_hash::ForEach::Continue)
        });
        out.sort();
        out
    }
}

fn dispatch_call(m: &RModule, ruby: &Ruby, event: &str, hash: RHash) -> bool {
    m.funcall::<_, _, bool>("__dispatch", (ruby.to_symbol(event), hash))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Boots the embedded VM against whatever libruby this was built with
    /// (CI runs it with several distro Rubies) and loads the bundled examples.
    /// The VM can only be initialised once per process, so this is one test.
    #[test]
    fn ruby_vm_boots_and_loads_examples() {
        let mut engine = ScriptEngine::new().expect("prelude");
        assert!(engine.ruby_version().starts_with("ruby "));
        assert_eq!(engine.eval("1 + 1"), "2");
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
        let n = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "rb")
            })
            .count();
        assert_eq!(engine.load_dir(&dir), n);
    }
}
