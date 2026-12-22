//! Bouncer support, Quassel style: a headless `zchat-core` daemon stays on
//! IRC around the clock and keeps backlog; desktop clients attach to it and
//! detach again without dropping off IRC.
//!
//! ```text
//!  zchat (GUI) ──ssh host zchat-core attach──▶ zchat-core (unix socket) ──▶ IRC
//! ```
//!
//! * [`proto`]  — the line-delimited JSON protocol.
//! * [`server`] — the daemon (`zchat-core serve`) and its helper commands.
//! * [`link`]   — the client side, used by the GUI in place of the local IRC core.
//! * [`state`]  — per-network state the core tracks for (re)attaching clients.

#[cfg(feature = "gui")]
pub mod link;
pub mod proto;
pub mod server;
pub mod state;
