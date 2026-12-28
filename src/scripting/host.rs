//! The bridge from Ruby primitives to the UI.
//!
//! Primitives are plain functions with no access to the window state, so the
//! UI registers a [`Host`] at startup. Queries are answered synchronously
//! (the host must not panic when its state is already borrowed — it returns
//! empty answers instead); actions are queued and run from the main loop so
//! a script can never re-enter a UI borrow.

use std::cell::RefCell;

use crate::event::NetId;

/// One open buffer, as scripts see it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BufferInfo {
    pub net: NetId,
    pub network: String,
    pub name: String,
    /// "status", "channel" or "query".
    pub kind: &'static str,
    pub topic: String,
    pub modes: String,
    pub unread: u32,
    pub highlights: u32,
    pub current: bool,
    pub joined: bool,
    pub users: usize,
}

/// A member of a channel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserInfo {
    pub nick: String,
    /// Mode prefixes, e.g. "@" or "@+".
    pub prefix: String,
    /// "user@host" when known.
    pub host: String,
}

/// A network slot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetInfo {
    pub id: NetId,
    pub name: String,
    pub nick: String,
    pub connected: bool,
    pub away: bool,
    pub usermodes: String,
}

/// Where the user is right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Focus {
    pub net: NetId,
    pub network: String,
    pub buffer: String,
    pub nick: String,
}

/// Something a script asked the UI to do (run later on the main loop).
#[derive(Clone, Debug, PartialEq)]
pub enum HostAction {
    SwitchTo {
        net: NetId,
        name: String,
    },
    OpenQuery {
        net: NetId,
        nick: String,
    },
    /// Create a script-owned buffer (on the global net).
    CreateBuffer {
        name: String,
    },
    CloseBuffer {
        net: NetId,
        name: String,
    },
    ClearBuffer {
        net: NetId,
        name: String,
    },
    Notify {
        title: String,
        body: String,
    },
    Clipboard(String),
    OpenUrl(String),
    RefreshStatus,
    /// The sites scripts describe for link previews.
    PreviewSites(serde_json::Value),
    /// Open the Script Manager at this script's page.
    ScriptSettings(String),
    /// Show or update a popup over a buffer's chat view.
    Popup {
        net: NetId,
        buffer: String,
        id: String,
        title: String,
        text: String,
    },
    PopupClose(String),
}

pub trait Host {
    fn focus(&self) -> Option<Focus>;
    fn buffers(&self) -> Vec<BufferInfo>;
    fn users(&self, net: NetId, channel: &str) -> Vec<UserInfo>;
    fn networks(&self) -> Vec<NetInfo>;
    fn is_highlight(&self, net: NetId, from: &str, text: &str) -> bool;
    fn is_ignored(&self, net: NetId, nick: &str, mask: &str) -> bool;
    fn act(&self, action: HostAction);
}

thread_local! {
    static HOST: RefCell<Option<Box<dyn Host>>> = const { RefCell::new(None) };
}

/// Install the UI host (main thread, once the window exists).
pub fn set_host(host: Box<dyn Host>) {
    HOST.with(|h| *h.borrow_mut() = Some(host));
}

/// Run `f` with the host, or return `default` when none is installed (tests,
/// or a call made while the host itself is being replaced).
pub(super) fn with_host<T>(default: T, f: impl FnOnce(&dyn Host) -> T) -> T {
    HOST.with(|h| match h.try_borrow() {
        Ok(h) => match h.as_deref() {
            Some(host) => f(host),
            None => default,
        },
        Err(_) => default,
    })
}
