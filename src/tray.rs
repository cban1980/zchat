//! System tray / desktop-bar indicator (StatusNotifierItem via `ksni`) plus a
//! waybar-style JSON status file.
//!
//! SNI is a D-Bus protocol: Linux and the BSDs. On macOS and Windows there
//! is no tray yet ([`TrayHandle::spawn`] returns `None`, so closing the
//! window quits instead of hiding it).
//!
//! The tray runs on its own thread; clicks are delivered to the GTK side as
//! [`TrayAction`]s through an `async_channel`.

#[cfg(all(unix, not(target_os = "macos")))]
use ksni::blocking::TrayMethods;
#[cfg(all(unix, not(target_os = "macos")))]
use ksni::menu::{MenuItem, StandardItem, SubMenu};
use std::sync::mpsc;

const ICON_NAME: &str = "io.github.cban1980.zchat";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    /// Left click: show/hide the main window.
    Toggle,
    /// Menu items: explicit, since opening the menu takes focus away from
    /// the window (a toggle would then always show it).
    Show,
    Hide,
    Quit,
    Preferences,
    /// Connect to the named network.
    Connect(String),
    MarkAllRead,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayState {
    pub unread: u32,
    pub highlights: u32,
    /// (network name, connected)
    pub networks: Vec<(String, bool)>,
    pub window_visible: bool,
}

impl TrayState {
    fn summary(&self) -> String {
        format!(
            "zchat — {} unread, {} highlights",
            self.unread, self.highlights
        )
    }

    fn network_lines(&self) -> String {
        self.networks
            .iter()
            .map(|(n, c)| format!("{} {}", if *c { "●" } else { "○" }, n))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
struct ZTray {
    state: TrayState,
    tx: async_channel::Sender<TrayAction>,
}

#[cfg(all(unix, not(target_os = "macos")))]
impl ZTray {
    fn send(&self, a: TrayAction) {
        let _ = self.tx.send_blocking(a);
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
impl ksni::Tray for ZTray {
    fn id(&self) -> String {
        "zchat".into()
    }
    fn title(&self) -> String {
        "zchat".into()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::Communications
    }
    fn status(&self) -> ksni::Status {
        if self.state.highlights > 0 {
            ksni::Status::NeedsAttention
        } else {
            ksni::Status::Active
        }
    }
    fn icon_name(&self) -> String {
        ICON_NAME.into()
    }
    fn attention_icon_name(&self) -> String {
        // Themes without our icon fall back to a generic "new mail" icon.
        "mail-unread".into()
    }
    fn overlay_icon_name(&self) -> String {
        if self.state.highlights == 0 && self.state.unread > 0 {
            "mail-unread".into()
        } else {
            String::new()
        }
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            icon_name: ICON_NAME.into(),
            icon_pixmap: Vec::new(),
            title: self.state.summary(),
            description: self.state.network_lines(),
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayAction::Toggle);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let (toggle, toggle_action) = if self.state.window_visible {
            ("Hide zchat", TrayAction::Hide)
        } else {
            ("Show zchat", TrayAction::Show)
        };
        let networks: Vec<MenuItem<Self>> = if self.state.networks.is_empty() {
            vec![StandardItem {
                label: "No networks".into(),
                enabled: false,
                ..Default::default()
            }
            .into()]
        } else {
            self.state
                .networks
                .iter()
                .map(|(name, connected)| {
                    let n = name.clone();
                    StandardItem {
                        label: format!("{}{}", if *connected { "● " } else { "   " }, name),
                        activate: Box::new(move |t: &mut Self| {
                            t.send(TrayAction::Connect(n.clone()))
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect()
        };
        vec![
            StandardItem {
                label: toggle.into(),
                activate: Box::new(move |t: &mut Self| t.send(toggle_action.clone())),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            SubMenu {
                label: "Networks".into(),
                submenu: networks,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Mark all read".into(),
                icon_name: "mail-mark-read".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayAction::MarkAllRead)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Preferences…".into(),
                icon_name: "preferences-system".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayAction::Preferences)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayAction::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Cheap-to-clone handle for pushing state to the tray thread.
#[derive(Clone)]
pub struct TrayHandle {
    tx: mpsc::Sender<TrayState>,
}

impl TrayHandle {
    /// No tray on macOS/Windows yet.
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    pub fn spawn(_actions: async_channel::Sender<TrayAction>) -> Option<TrayHandle> {
        log::info!("tray: not supported on this platform yet");
        None
    }

    /// Spawn the tray service on its own thread. Returns `None` (and logs) if
    /// no StatusNotifierWatcher/host is available. Never panics.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn spawn(actions: async_channel::Sender<TrayAction>) -> Option<TrayHandle> {
        let (state_tx, state_rx) = mpsc::channel::<TrayState>();
        let (ready_tx, ready_rx) = mpsc::channel::<bool>();
        let spawned = std::thread::Builder::new()
            .name("zchat-tray".into())
            .spawn(move || {
                let tray = ZTray {
                    state: TrayState::default(),
                    tx: actions,
                };
                // A Flatpak may not own the spec's StatusNotifierItem-PID-ID
                // name (finish-args can't express that pattern); hosts
                // accept the unique name instead.
                let sandboxed = std::env::var_os("FLATPAK_ID").is_some();
                let handle = match tray.disable_dbus_name(sandboxed).spawn() {
                    Ok(h) => h,
                    Err(e) => {
                        log::warn!("tray: StatusNotifierItem unavailable: {e}");
                        let _ = ready_tx.send(false);
                        return;
                    }
                };
                let _ = ready_tx.send(true);
                // Ends when every TrayHandle is dropped.
                while let Ok(mut st) = state_rx.recv() {
                    while let Ok(newer) = state_rx.try_recv() {
                        st = newer; // coalesce bursts
                    }
                    if handle.update(|t| t.state = st).is_none() {
                        break;
                    }
                }
                handle.shutdown().wait();
            });
        if spawned.is_err() {
            log::warn!("tray: could not start tray thread");
            return None;
        }
        match ready_rx.recv() {
            Ok(true) => Some(TrayHandle { tx: state_tx }),
            _ => None,
        }
    }

    pub fn update(&self, state: TrayState) {
        let _ = self.tx.send(state);
    }
}

/// Write `$XDG_RUNTIME_DIR/zchat/status.json` (atomically) for bar modules
/// that don't speak SNI. Output looks like
/// `{"text":"3","tooltip":"zchat — 3 unread, 1 highlights\n● Libera","class":"highlight","alt":"highlight"}`.
/// `class`/`alt` is one of `highlight`, `unread`, `idle`; `text` is empty when idle.
///
/// Example waybar module (`~/.config/waybar/config`):
/// ```json
/// "custom/zchat": {
///     "exec": "cat $XDG_RUNTIME_DIR/zchat/status.json 2>/dev/null || echo '{\"text\":\"\",\"class\":\"idle\"}'",
///     "return-type": "json",
///     "interval": 2,
///     "format": "{icon} {text}",
///     "format-icons": { "highlight": "󰵅", "unread": "󰍡", "idle": "󰭹" },
///     "on-click": "zchat"
/// }
/// ```
pub fn write_status_file(state: &TrayState) {
    use std::io::Write;
    let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&rt).join("zchat");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let class = if state.highlights > 0 {
        "highlight"
    } else if state.unread > 0 {
        "unread"
    } else {
        "idle"
    };
    let text = if state.highlights > 0 {
        state.highlights.to_string()
    } else if state.unread > 0 {
        state.unread.to_string()
    } else {
        String::new()
    };
    let mut tooltip = state.summary();
    if !state.networks.is_empty() {
        tooltip.push('\n');
        tooltip.push_str(&state.network_lines());
    }
    let json = format!(
        "{{\"text\":{},\"tooltip\":{},\"class\":{},\"alt\":{}}}\n",
        json_str(&text),
        json_str(&tooltip),
        json_str(class),
        json_str(class)
    );
    let tmp = dir.join("status.json.tmp");
    let res = (|| -> std::io::Result<()> {
        // No fsync: the runtime dir is a tmpfs and this changes often;
        // the rename alone keeps readers from seeing a partial file.
        std::fs::File::create(&tmp)?.write_all(json.as_bytes())?;
        std::fs::rename(&tmp, dir.join("status.json"))
    })();
    if let Err(e) = res {
        log::debug!("tray: status file write failed: {e}");
    }
}

/// Remove the status file when zchat exits, so bars don't show stale counts.
pub fn remove_status_file() {
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
        let _ = std::fs::remove_file(std::path::Path::new(&rt).join("zchat/status.json"));
    }
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}
