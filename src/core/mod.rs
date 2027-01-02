//! Bouncer support, Quassel style: a headless `zchat-core` daemon stays on
//! IRC around the clock and keeps backlog; desktop clients attach to it and
//! detach again without dropping off IRC.
//!
//! ```text
//!  zchat (GUI) ──ssh host zchat-core attach──▶ zchat-core (Unix socket / named pipe) ──▶ IRC
//! ```
//!
//! * [`proto`]  — the line-delimited JSON protocol.
//! * [`server`] — the daemon (`zchat-core serve`) and its helper commands.
//! * [`ipc`]    — the daemon's local endpoint (a Unix socket).
//! * [`service`] — keeping the daemon running per OS (`zchat-core install`).
//! * [`link`]   — the client side, used by the GUI in place of the local IRC core.
//! * [`state`]  — per-network state the core tracks for (re)attaching clients.

// The daemon runs on Unix only; a Windows client reaches it over SSH.
#[cfg(unix)]
pub mod ipc;
#[cfg(feature = "gui")]
pub mod link;
pub mod proto;
#[cfg(unix)]
pub mod server;
#[cfg(unix)]
pub mod service;
pub mod state;
