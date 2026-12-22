//! The embedded backend: MRI linked into zchat through `magnus`.
//!
//! Supported: any Ruby rb-sys 0.9 can bind (zchat is tested with 3.1–4.0;
//! the prelude itself only needs 3.0). The VM lives on the GTK main thread
//! and can be started once per process.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use magnus::{
    embed, function, prelude::*, value::Qfalse, value::Qtrue, Error, Float, Integer, RArray, RHash,
    RModule, RString, Ruby, Symbol, Value,
};
use serde_json::Value as Json;

use super::backend::ScriptBackend;

static STARTED: AtomicBool = AtomicBool::new(false);

pub struct Embedded {
    // Keeps the Ruby VM alive; dropping it tears the VM down.
    _vm: embed::Cleanup,
}

fn rb_emit(args: &[Value]) -> Result<(), Error> {
    let Some((op, rest)) = args.split_first() else {
        return Ok(());
    };
    let op = String::try_convert(*op)?;
    let rest: Vec<Json> = rest.iter().map(|v| to_json(*v)).collect();
    super::handle_emit(&op, &rest);
    Ok(())
}

fn rb_host(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    let Some((name, rest)) = args.split_first() else {
        return Ok(ruby.qnil().as_value());
    };
    let name = String::try_convert(*name)?;
    let rest: Vec<Json> = rest.iter().map(|v| to_json(*v)).collect();
    Ok(from_json(ruby, &super::host_query(&name, &rest)))
}

impl Embedded {
    /// Boot the VM and evaluate the prelude. Fails (instead of panicking)
    /// when a VM was already started in this process.
    pub fn new(prelude: &str) -> Result<Embedded, String> {
        if STARTED.swap(true, Ordering::SeqCst) {
            return Err("the embedded Ruby VM can only start once — restart zchat".into());
        }
        // SAFETY: called once (guarded above), on the main thread.
        let vm = unsafe { embed::init() };
        let ruby: &Ruby = &vm;
        let setup = || -> Result<(), Error> {
            let m = ruby.define_module("Zchat")?;
            m.define_module_function("__emit", function!(rb_emit, -1))?;
            m.define_module_function("__host", function!(rb_host, -1))?;
            // Evaluated with a file name so backtraces can tell prelude
            // frames from script frames.
            let binding: Value = ruby.class_object().const_get("TOPLEVEL_BINDING")?;
            let _: Value = ruby
                .module_kernel()
                .funcall("eval", (prelude, binding, "(zchat prelude)", 1))?;
            Ok(())
        };
        setup().map_err(|e| format!("ruby prelude failed: {e}"))?;
        Ok(Embedded { _vm: vm })
    }
}

fn zchat(ruby: &Ruby) -> Option<RModule> {
    ruby.class_object().const_get::<_, RModule>("Zchat").ok()
}

impl ScriptBackend for Embedded {
    fn call(&self, method: &str, args: Vec<Json>, _timeout: Duration) -> Option<Json> {
        let ruby = Ruby::get().ok()?;
        let m = zchat(&ruby)?;
        // The arguments live in a Ruby array, not a Vec: the GC does not
        // scan the Rust heap, so converting a later argument (which
        // allocates) could free an earlier one (seen as a segfault in
        // __dispatch on Ruby 4.0/musl).
        let argv = ruby.ary_new_capa(args.len());
        for a in &args {
            let _ = argv.push(from_json(&ruby, a));
        }
        // SAFETY: nothing touches `argv` until funcall has copied the
        // arguments onto the Ruby stack; `argv` stays live (black_box) so
        // the GC keeps marking its elements until then.
        let result = m.funcall::<_, _, Value>(method, unsafe { argv.as_slice() });
        std::hint::black_box(argv);
        match result {
            Ok(v) => Some(to_json(v)),
            Err(e) => {
                super::log("error", "zchat", &format!("{method}: {e}"));
                None
            }
        }
    }

    fn cast(&self, method: &str, args: Vec<Json>) {
        let _ = self.call(method, args, Duration::ZERO);
    }

    fn kind(&self) -> &'static str {
        "embedded"
    }

    fn ruby_description(&self) -> String {
        Ruby::get()
            .ok()
            .and_then(|r| r.eval::<String>("RUBY_DESCRIPTION").ok())
            .unwrap_or_else(|| "ruby (unknown)".into())
    }
}

/// Ruby → JSON: nil, booleans, numbers, strings, symbols (as strings),
/// arrays and hashes; anything else becomes its `to_s`.
fn to_json(v: Value) -> Json {
    if v.is_nil() {
        return Json::Null;
    }
    if Qtrue::from_value(v).is_some() {
        return Json::Bool(true);
    }
    if Qfalse::from_value(v).is_some() {
        return Json::Bool(false);
    }
    if let Some(s) = RString::from_value(v) {
        return Json::String(s.to_string().unwrap_or_default());
    }
    if let Some(s) = Symbol::from_value(v) {
        return Json::String(s.name().map(|n| n.to_string()).unwrap_or_default());
    }
    if let Some(i) = Integer::from_value(v) {
        return match i.to_i64() {
            Ok(n) => Json::from(n),
            Err(_) => Json::String(i.to_string()),
        };
    }
    if let Some(f) = Float::from_value(v) {
        return serde_json::Number::from_f64(f.to_f64())
            .map(Json::Number)
            .unwrap_or(Json::Null);
    }
    if let Some(a) = RArray::from_value(v) {
        return Json::Array(a.into_iter().map(to_json).collect());
    }
    if let Some(h) = RHash::from_value(v) {
        let mut map = serde_json::Map::new();
        let _ = h.foreach(|k: Value, val: Value| {
            let key = match to_json(k) {
                Json::String(s) => s,
                other => other.to_string(),
            };
            map.insert(key, to_json(val));
            Ok(magnus::r_hash::ForEach::Continue)
        });
        return Json::Object(map);
    }
    Json::String(v.to_string())
}

/// JSON → Ruby; object keys become Symbols (as the prelude expects).
fn from_json(ruby: &Ruby, j: &Json) -> Value {
    match j {
        Json::Null => ruby.qnil().as_value(),
        Json::Bool(true) => ruby.qtrue().as_value(),
        Json::Bool(false) => ruby.qfalse().as_value(),
        Json::Number(n) => match n.as_i64() {
            Some(i) => ruby.integer_from_i64(i).as_value(),
            None => ruby.float_from_f64(n.as_f64().unwrap_or(0.0)).as_value(),
        },
        Json::String(s) => ruby.str_new(s).as_value(),
        Json::Array(a) => {
            let arr = ruby.ary_new_capa(a.len());
            for x in a {
                let _ = arr.push(from_json(ruby, x));
            }
            arr.as_value()
        }
        Json::Object(o) => {
            let h = ruby.hash_new();
            for (k, v) in o {
                let _ = h.aset(ruby.to_symbol(k), from_json(ruby, v));
            }
            h.as_value()
        }
    }
}
