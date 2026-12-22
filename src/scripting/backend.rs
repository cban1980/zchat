//! The interface both Ruby backends implement.
//!
//! Everything zchat asks of Ruby is "call `Zchat.<method>(*args)`", with
//! JSON-shaped arguments and results, so the embedded VM and the external
//! `ruby` process share all the dispatch code in `mod.rs`.

use std::time::Duration;

use serde_json::Value as Json;

pub trait ScriptBackend {
    /// Call `Zchat.<method>(*args)` and wait for the result. `None` when the
    /// call raised, timed out (external backend) or Ruby isn't running.
    fn call(&self, method: &str, args: Vec<Json>, timeout: Duration) -> Option<Json>;
    /// Call without waiting for (or caring about) the result.
    fn cast(&self, method: &str, args: Vec<Json>);
    /// "embedded" or "external".
    fn kind(&self) -> &'static str;
    /// `RUBY_DESCRIPTION` of the interpreter running the scripts.
    fn ruby_description(&self) -> String;
    /// True while scripts can run (the external process may be restarting).
    fn running(&self) -> bool {
        true
    }
}

/// How long hook calls (events, modifiers, status items…) may take in the
/// external backend before zchat gives up and carries on without them.
pub const HOOK_TIMEOUT: Duration = Duration::from_millis(500);
/// Loading a script (it may `require` gems).
pub const LOAD_TIMEOUT: Duration = Duration::from_secs(15);
/// Console / `/rb` evaluation.
pub const EVAL_TIMEOUT: Duration = Duration::from_secs(10);
