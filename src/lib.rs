//! zchat's toolkit-independent parts: configuration, the async IRC core,
//! logging, and the bouncer ("core") protocol used by the `zchat-core`
//! daemon and the desktop client.

pub mod automation;
pub mod config;
pub mod core;
pub mod event;
pub mod format;
pub mod interface;
pub mod irc;
pub mod links;
pub mod logging;
pub mod platform;
#[cfg(feature = "gui")]
pub mod sshauth;
pub mod util;
