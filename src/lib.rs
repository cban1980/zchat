//! zchat's toolkit-independent parts: configuration, the async IRC core,
//! logging, and the bouncer ("core") protocol used by the `zchat-core`
//! daemon and the desktop client.

pub mod automation;
pub mod config;
pub mod core;
pub mod dcc;
pub mod event;
pub mod format;
pub mod interface;
pub mod irc;
#[cfg(all(windows, feature = "gui"))]
#[path = "windows/keyring.rs"]
mod keyring;
pub mod links;
pub mod logging;
pub mod oper;
#[cfg_attr(windows, path = "windows/platform.rs")]
pub mod platform;
#[cfg(feature = "gui")]
pub mod preview;
pub mod snotice;
#[cfg(feature = "gui")]
pub mod sshauth;
pub mod util;
