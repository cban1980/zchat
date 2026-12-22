//! Process-global senders for the Ruby primitives. They are plain `fn`s
//! with no captured state, so the two queue senders are parked here once
//! at startup.

use std::sync::OnceLock;

use crate::event::{AppEvent, ClientCommand, NetCommand, NetEvent, NetId};

/// Global sender the scripting layer uses to push commands.
static CMD_TX: OnceLock<async_channel::Sender<NetCommand>> = OnceLock::new();
/// Global sender the scripting layer uses to push events.
static UI_TX: OnceLock<async_channel::Sender<NetEvent>> = OnceLock::new();

/// Record the global senders. Safe to call once at startup.
pub fn install_globals(
    cmd_tx: async_channel::Sender<NetCommand>,
    ui_tx: async_channel::Sender<NetEvent>,
) {
    let _ = CMD_TX.set(cmd_tx);
    let _ = UI_TX.set(ui_tx);
}

/// Queue a command for a network session (used by Ruby primitives).
pub fn emit_command(net: NetId, cmd: ClientCommand) {
    if let Some(tx) = CMD_TX.get() {
        let _ = tx.send_blocking((net, cmd));
    }
}

/// Queue an app event (used by Ruby primitives).
pub fn emit_app_event(net: NetId, ev: AppEvent) {
    if let Some(tx) = UI_TX.get() {
        let _ = tx.send_blocking((net, ev));
    }
}
