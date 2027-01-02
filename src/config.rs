//! User configuration, stored as TOML at `~/.config/zchat/config.toml`.
//! A complete default file is written on first launch; every field is
//! optional when reading (missing fields fall back to defaults), so old
//! config files keep working as new settings are added.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Force dark (the default).
    #[default]
    Dark,
    /// Force light.
    Light,
    /// Follow the desktop / GTK color-scheme preference.
    System,
}

impl ThemeMode {
    #[cfg(feature = "gui")]
    pub const ALL: [ThemeMode; 3] = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System];
    #[cfg(feature = "gui")]
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
            ThemeMode::System => "Follow system / GTK theme",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IpFamily {
    /// Whatever the resolver returns first.
    #[default]
    Any,
    V4,
    V6,
}

impl IpFamily {
    #[cfg(feature = "gui")]
    pub const ALL: [IpFamily; 3] = [IpFamily::Any, IpFamily::V4, IpFamily::V6];
    pub fn label(self) -> &'static str {
        match self {
            IpFamily::Any => "Automatic",
            IpFamily::V4 => "IPv4 only",
            IpFamily::V6 => "IPv6 only",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SaslMechanism {
    /// No SASL.
    #[default]
    None,
    /// SASL PLAIN (account + password).
    Plain,
    /// SASL EXTERNAL (client certificate; reserved for future cert support).
    External,
}

impl SaslMechanism {
    #[cfg(feature = "gui")]
    pub const ALL: [SaslMechanism; 3] = [
        SaslMechanism::None,
        SaslMechanism::Plain,
        SaslMechanism::External,
    ];
    #[cfg(feature = "gui")]
    pub fn label(self) -> &'static str {
        match self {
            SaslMechanism::None => "None",
            SaslMechanism::Plain => "PLAIN (account + password)",
            SaslMechanism::External => "EXTERNAL (client certificate)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TlsVerify {
    /// Verify the chain against the system CAs (plus `tls_ca_file`); a
    /// certificate whose fingerprint is in `tls_fingerprints` is also accepted.
    #[default]
    System,
    /// Trust on first use: remember the first certificate seen, then require it.
    Tofu,
    /// Accept only certificates whose SHA-256 fingerprint is pinned.
    Pinned,
    /// Accept any certificate (no protection against interception).
    Insecure,
}

impl TlsVerify {
    #[cfg(feature = "gui")]
    pub const ALL: [TlsVerify; 4] = [
        TlsVerify::System,
        TlsVerify::Tofu,
        TlsVerify::Pinned,
        TlsVerify::Insecure,
    ];
    #[cfg(feature = "gui")]
    pub fn label(self) -> &'static str {
        match self {
            TlsVerify::System => "Verify with system CAs (recommended)",
            TlsVerify::Tofu => "Trust on first use (remember certificate)",
            TlsVerify::Pinned => "Pinned fingerprints only",
            TlsVerify::Insecure => "Accept any certificate (insecure)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum TlsVersion {
    #[default]
    #[serde(rename = "1.2")]
    Tls12,
    #[serde(rename = "1.3")]
    Tls13,
}

impl TlsVersion {
    #[cfg(feature = "gui")]
    pub const ALL: [TlsVersion; 2] = [TlsVersion::Tls12, TlsVersion::Tls13];
    #[cfg(feature = "gui")]
    pub fn label(self) -> &'static str {
        match self {
            TlsVersion::Tls12 => "TLS 1.2 or newer",
            TlsVersion::Tls13 => "TLS 1.3 only",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProxyType {
    #[default]
    None,
    Socks5,
    Http,
}

impl ProxyType {
    #[cfg(feature = "gui")]
    pub const ALL: [ProxyType; 3] = [ProxyType::None, ProxyType::Socks5, ProxyType::Http];
    pub fn label(self) -> &'static str {
        match self {
            ProxyType::None => "No proxy",
            ProxyType::Socks5 => "SOCKS5",
            ProxyType::Http => "HTTP CONNECT",
        }
    }
}

/// Common encodings offered in Preferences (any WHATWG label also works).
#[cfg(feature = "gui")]
pub const COMMON_ENCODINGS: &[&str] = &[
    "UTF-8",
    "windows-1252",
    "ISO-8859-1",
    "ISO-8859-2",
    "ISO-8859-15",
    "windows-1250",
    "windows-1251",
    "KOI8-R",
    "KOI8-U",
    "ISO-8859-7",
    "windows-1253",
    "ISO-8859-9",
    "windows-1254",
    "ISO-8859-8",
    "windows-1255",
    "windows-1256",
    "Shift_JIS",
    "EUC-JP",
    "ISO-2022-JP",
    "GBK",
    "gb18030",
    "Big5",
    "EUC-KR",
    "windows-874",
];

/// IRCv3 capabilities requested by default when the server offers them.
pub const DEFAULT_CAPS: &[&str] = &[
    "multi-prefix",
    "server-time",
    "away-notify",
    "account-notify",
    "extended-join",
    "chghost",
    "invite-notify",
    "userhost-in-names",
    "cap-notify",
    "setname",
    "message-tags",
];

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Identity {
    pub nick: String,
    /// Tried in order if `nick` is taken (433). If exhausted, `_` is appended.
    pub alt_nicks: Vec<String>,
    /// The ident/username sent in `USER`.
    pub username: String,
    /// The "real name" / gecos field sent in `USER`.
    pub realname: String,
    pub quit_message: String,
    pub part_message: String,
    pub away_message: String,
}

impl Default for Identity {
    fn default() -> Self {
        let user = std::env::var("USER").unwrap_or_else(|_| "zchat".into());
        Self {
            nick: format!("{user}_z"),
            alt_nicks: vec![format!("{user}_z_"), format!("{user}__z")],
            username: user,
            realname: "zchat user".into(),
            quit_message: "zchat — Rust + GTK4 + Ruby".into(),
            part_message: String::new(),
            away_message: "Away".into(),
        }
    }
}

/// One server of a network. A network's servers are tried in order; on
/// reconnect zchat moves on to the next one (failover).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ServerAddr {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    /// Server password (`PASS`) for this server only. Prefer SASL where supported.
    pub password: Option<String>,
}

impl Default for ServerAddr {
    fn default() -> Self {
        ServerAddr {
            host: String::new(),
            port: 6697,
            tls: true,
            password: None,
        }
    }
}

impl ServerAddr {
    pub fn new(host: &str, port: u16, tls: bool) -> Self {
        ServerAddr {
            host: host.into(),
            port,
            tls,
            password: None,
        }
    }
    #[cfg(feature = "gui")]
    pub fn label(&self) -> String {
        format!(
            "{}:{}{}",
            self.host,
            self.port,
            if self.tls { " (TLS)" } else { "" }
        )
    }
}

/// Behaviour settings a network may override. `None` = use the global value.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct BehaviorOverrides {
    pub show_joins_parts: Option<bool>,
    pub show_quits: Option<bool>,
    pub show_nick_changes: Option<bool>,
    pub server_notices_to_status: Option<bool>,
    pub server_notices_buffer: Option<bool>,
    pub open_query_on_privmsg: Option<bool>,
    pub highlight_words: Option<Vec<String>>,
    pub highlight_ignore_nicks: Option<Vec<String>>,
    pub notify_on_highlight: Option<bool>,
    pub notify_on_private: Option<bool>,
    pub beep_on_highlight: Option<bool>,
    pub ignore: Option<Vec<String>>,
    pub ctcp_version_reply: Option<String>,
    pub reply_to_ctcp: Option<bool>,
    pub auto_away_minutes: Option<u32>,
    pub replace_emoji_shortcodes: Option<bool>,
    pub suggest_emoji: Option<bool>,
}

macro_rules! overlay {
    ($out:ident, $ov:ident; $($f:ident),* $(,)?) => {
        $( if let Some(v) = &$ov.$f { $out.$f = v.clone(); } )*
    };
}

impl BehaviorOverrides {
    /// The global behaviour with this network's overrides applied.
    pub fn apply(&self, global: &Behavior) -> Behavior {
        let mut out = global.clone();
        let ov = self;
        overlay!(out, ov; show_joins_parts, show_quits, show_nick_changes, server_notices_to_status,
            server_notices_buffer, open_query_on_privmsg, highlight_words, highlight_ignore_nicks, notify_on_highlight,
            notify_on_private, beep_on_highlight, ignore, ctcp_version_reply, reply_to_ctcp,
            auto_away_minutes, replace_emoji_shortcodes, suggest_emoji);
        out
    }
}

// ---------------------------------------------------------------------------
// Networks
// ---------------------------------------------------------------------------

/// An auto-op list entry: give `mode` to matching users when they join
/// `channel`. Each channel has its own list.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct AutoMode {
    /// The channel this entry belongs to (compared case-insensitively).
    pub channel: String,
    /// Nick glob ("alice*") or full mask glob ("*!*@host.example").
    pub mask: String,
    /// "o" (op), "h" (half-op) or "v" (voice).
    pub mode: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Network {
    /// Display name (e.g. "Libera.Chat").
    pub name: String,
    /// Connect to this network when zchat starts (several may be set).
    pub autoconnect: bool,
    /// Servers tried in order (failover on reconnect).
    pub servers: Vec<ServerAddr>,
    /// How the server certificate is trusted.
    pub tls_verify: TlsVerify,
    /// Pinned SHA-256 certificate fingerprints (hex, colons optional).
    pub tls_fingerprints: Vec<String>,
    /// Extra PEM CA bundle to trust (e.g. a private network's CA). Empty = none.
    pub tls_ca_file: String,
    /// PEM client certificate for CertFP / SASL EXTERNAL. May also contain the key.
    pub tls_client_cert: String,
    /// PEM private key for the client certificate, if not inside `tls_client_cert`.
    pub tls_client_key: String,
    pub tls_min_version: TlsVersion,
    /// Send the server name (SNI) during the handshake.
    pub tls_sni: bool,
    /// Honour IRCv3 STS: upgrade to TLS when a plaintext server advertises it.
    pub sts: bool,
    pub sasl: SaslMechanism,
    pub sasl_account: String,
    pub sasl_password: Option<String>,
    /// Allow SASL PLAIN on a connection without TLS (sends the password in
    /// clear; off by default).
    pub allow_plaintext_sasl: bool,
    /// With `sasl = "plain"` (account + password): authenticate with
    /// SCRAM-SHA-256 instead, which never sends the password and checks
    /// that the server knows it. Falls back to PLAIN only if the server
    /// lacks SCRAM-SHA-256 (a separate flag so older cores, which don't
    /// know it, keep using PLAIN).
    pub sasl_scram: bool,
    /// Disconnect (and don't reconnect) when SASL fails or isn't possible,
    /// instead of carrying on unauthenticated.
    pub sasl_required: bool,
    /// NickServ password: identify after connecting and whenever NickServ
    /// asks (also done by the bouncer while no client is attached).
    pub nickserv_password: Option<String>,
    /// Where IDENTIFY goes: "NickServ", or a full address such as
    /// "NickServ@services.dal.net" so a look-alike nick can't collect it.
    pub nickserv_service: String,
    /// The registered nick (empty: the network's / global nick).
    pub nickserv_nick: String,
    /// Take the registered nick back (GHOST, or RELEASE when services hold
    /// it) when it is in use.
    pub nickserv_reclaim: bool,

    /// Local address/hostname to bind the outgoing socket to (vhost). Empty = any.
    pub bind_host: String,
    pub ip_family: IpFamily,

    pub proxy: ProxyType,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub proxy_username: String,
    pub proxy_password: Option<String>,
    /// SOCKS5: let the proxy resolve the server name (needed for Tor .onion).
    pub proxy_remote_dns: bool,

    /// Character encoding for this network (any WHATWG label: "UTF-8",
    /// "windows-1252", "ISO-8859-15", "KOI8-R", "Shift_JIS", "GBK", "Big5", …).
    pub encoding: String,
    /// With UTF-8, lines that aren't valid UTF-8 are decoded with this instead.
    pub fallback_encoding: String,

    /// IRCv3 capabilities to request when offered (`sasl` is added
    /// automatically, as are the ones zchat relies on: `batch`,
    /// `server-time`, `message-tags`, `echo-message`, `cap-notify` and, with
    /// `chathistory`, `draft/chathistory`). A `-name` entry never requests `name`.
    pub ircv3_caps: Vec<String>,
    /// Fetch recent channel history on join where the server offers it
    /// (IRCv3 CHATHISTORY: soju, Ergo, …).
    pub chathistory: bool,
    /// How many lines of history to fetch per channel.
    pub chathistory_lines: u32,
    /// Notify list: nicks to watch (MONITOR, or ISON polling as a fallback).
    pub notify: Vec<String>,

    // ---- Overrides: `None` (unset) = use the global setting ----
    pub nick: Option<String>,
    pub alt_nicks: Option<Vec<String>>,
    pub username: Option<String>,
    pub realname: Option<String>,
    pub quit_message: Option<String>,
    pub part_message: Option<String>,
    pub away_message: Option<String>,
    pub behavior: BehaviorOverrides,
    pub logging_enabled: Option<bool>,

    /// User modes to set on yourself after registering, e.g. "+iw" or "+x".
    pub user_modes: String,
    /// Channels joined after registering. "#chan key" for keyed channels.
    pub autojoin: Vec<String>,
    /// Raw commands run after registering, before autojoin
    /// (e.g. "PRIVMSG NickServ :IDENTIFY hunter2"). "/"-prefixed lines are run as zchat commands.
    pub connect_commands: Vec<String>,
    /// Seconds to wait after connect commands before autojoining (lets NickServ / cloaks settle).
    pub autojoin_delay_secs: u64,

    pub auto_reconnect: bool,
    pub reconnect_delay_secs: u64,
    /// 0 = retry forever.
    pub reconnect_max_attempts: u32,
    pub rejoin_on_kick: bool,
    /// Auto-op/half-op/voice list (applied when we have ops in the channel).
    pub auto_modes: Vec<AutoMode>,

    /// Disconnect if nothing is received for this many seconds (we PING at half of it).
    pub ping_timeout_secs: u64,
    pub connect_timeout_secs: u64,
    /// Outgoing flood control: max lines in a burst …
    pub flood_burst: u32,
    /// … then one line per this many milliseconds.
    pub flood_interval_ms: u64,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            name: "Libera.Chat".into(),
            autoconnect: false,
            servers: vec![ServerAddr::new("irc.libera.chat", 6697, true)],
            tls_verify: TlsVerify::System,
            tls_fingerprints: vec![],
            tls_ca_file: String::new(),
            tls_client_cert: String::new(),
            tls_client_key: String::new(),
            tls_min_version: TlsVersion::Tls12,
            tls_sni: true,
            sts: true,
            sasl: SaslMechanism::None,
            sasl_account: String::new(),
            sasl_password: None,
            nickserv_password: None,
            nickserv_service: "NickServ".into(),
            nickserv_nick: String::new(),
            nickserv_reclaim: true,
            allow_plaintext_sasl: false,
            sasl_scram: false,
            sasl_required: false,
            bind_host: String::new(),
            ip_family: IpFamily::Any,
            proxy: ProxyType::None,
            proxy_host: "127.0.0.1".into(),
            proxy_port: 9050,
            proxy_username: String::new(),
            proxy_password: None,
            proxy_remote_dns: true,
            encoding: "UTF-8".into(),
            fallback_encoding: "windows-1252".into(),
            ircv3_caps: DEFAULT_CAPS.iter().map(|c| c.to_string()).collect(),
            chathistory: true,
            chathistory_lines: 100,
            notify: Vec::new(),
            nick: None,
            alt_nicks: None,
            username: None,
            realname: None,
            quit_message: None,
            part_message: None,
            away_message: None,
            behavior: BehaviorOverrides::default(),
            logging_enabled: None,
            user_modes: "+i".into(),
            autojoin: vec!["#zchat".into()],
            connect_commands: vec![],
            autojoin_delay_secs: 0,
            auto_reconnect: true,
            reconnect_delay_secs: 10,
            reconnect_max_attempts: 0,
            rejoin_on_kick: false,
            auto_modes: Vec::new(),
            ping_timeout_secs: 240,
            connect_timeout_secs: 20,
            flood_burst: 5,
            flood_interval_ms: 1500,
        }
    }
}

// ---------------------------------------------------------------------------
// Appearance
// ---------------------------------------------------------------------------

/// Declares [`Colors`] plus name-based access to its single-color fields
/// (used by themes, the Ruby API and theme export).
macro_rules! colors_struct {
    ($( $(#[$m:meta])* $field:ident ),* $(,)?) => {
        /// Colors. Empty strings / empty palettes mean "follow the theme":
        /// in `[appearance.colors]` every set value overrides the selected
        /// theme; in a theme file they're the theme's own colors.
        #[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
        #[serde(default)]
        pub struct Colors {
            $( $(#[$m])* #[serde(skip_serializing_if = "String::is_empty")] pub $field: String, )*
            /// Palette for nick coloring (hashed per nick).
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub nicks: Vec<String>,
            /// The 16 mIRC colors (0–15) used when rendering \x03 color codes.
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub mirc: Vec<String>,
        }

        impl Colors {
            /// Names of the single-color fields, in declaration order.
            pub const KEYS: &'static [&'static str] = &[$(stringify!($field)),*];

            pub fn get(&self, key: &str) -> Option<&String> {
                match key { $(stringify!($field) => Some(&self.$field),)* _ => None }
            }

            pub fn get_mut(&mut self, key: &str) -> Option<&mut String> {
                match key { $(stringify!($field) => Some(&mut self.$field),)* _ => None }
            }
        }
    };
}

colors_struct! {
    /// Chat background/foreground.
    background,
    foreground,
    timestamp,
    system,
    error,
    /// Joins, parts, quits, nick changes, topic.
    event,
    notice,
    action,
    script,
    own_message,
    highlight_background,
    highlight_foreground,
    link,
    /// Sidebar: buffer with unread messages / with a highlight.
    unread,
    unread_highlight,
    /// Hotlist (activity) levels, WeeChat style: joins/parts, messages,
    /// private messages, highlights.
    hotlist_low,
    hotlist_message,
    hotlist_private,
    hotlist_highlight,
    /// Status/title bar colors; `bar_dim` is for secondary status text.
    bar_background,
    bar_foreground,
    bar_dim,
    /// Window chrome (libadwaita named colors). Empty = libadwaita's own
    /// color for the theme's light/dark variant.
    window_background,
    window_foreground,
    sidebar_background,
    sidebar_foreground,
    headerbar_background,
    headerbar_foreground,
    /// Input bar, cards and the user list background.
    input_background,
    popover_background,
    /// Accent (selection, focus rings, highlight badges) and text on it.
    accent,
    accent_foreground,
    border,
    /// Connected dot / success, warnings.
    success,
    warning,
    /// Chat text selection.
    selection,
}

impl Colors {
    /// `base` with every non-empty value of `self` on top.
    #[cfg(feature = "gui")]
    pub fn over(&self, base: &Colors) -> Colors {
        let mut out = base.clone();
        for key in Self::KEYS {
            let v = self.get(key).map(|s| s.trim()).unwrap_or_default();
            if !v.is_empty() {
                if let Some(slot) = out.get_mut(key) {
                    *slot = v.to_string();
                }
            }
        }
        if !self.nicks.is_empty() {
            out.nicks = self.nicks.clone();
        }
        if !self.mirc.is_empty() {
            out.mirc = self.mirc.clone();
        }
        out
    }

    /// True if nothing is set (everything follows the theme).
    #[cfg(feature = "gui")]
    pub fn is_empty(&self) -> bool {
        self == &Colors::default()
    }

    /// The colors older zchat versions wrote into every config as defaults
    /// (now the "zchat Dark" theme).
    fn legacy_defaults() -> Colors {
        let mut c = Colors::default();
        for (k, v) in [
            ("timestamp", "#7f8490"),
            ("system", "#8b95a7"),
            ("error", "#ff6b6b"),
            ("event", "#7fa37f"),
            ("notice", "#d7a65f"),
            ("action", "#c678dd"),
            ("script", "#b48ead"),
            ("highlight_background", "rgba(224,108,117,0.18)"),
            ("link", "#61afef"),
            ("hotlist_low", "#8b949e"),
            ("hotlist_message", "#e6edf3"),
            ("hotlist_private", "#7ee787"),
            ("hotlist_highlight", "#ff7bd8"),
            ("bar_background", "#1b2538"),
            ("bar_foreground", "#c9d1d9"),
        ] {
            *c.get_mut(k).expect("known key") = v.into();
        }
        c.nicks = [
            "#e06c75", "#e5a050", "#d7ba7d", "#98c379", "#56b6c2", "#61afef", "#c678dd", "#ff79c6",
            "#8fbcbb", "#b5bd68", "#de935f", "#81a2be",
        ]
        .map(String::from)
        .to_vec();
        c.mirc = [
            "#ffffff", "#000000", "#00007f", "#009300", "#ff0000", "#7f0000", "#9c009c", "#fc7f00",
            "#ffff00", "#00fc00", "#009393", "#00ffff", "#0000fc", "#ff00ff", "#7f7f7f", "#d2d2d2",
        ]
        .map(String::from)
        .to_vec();
        c
    }

    /// Drop values equal to the old built-in defaults so configs written
    /// before themes existed follow the selected theme.
    fn strip_legacy_defaults(&mut self) {
        let legacy = Self::legacy_defaults();
        for key in Self::KEYS {
            let old = legacy.get(key).cloned().unwrap_or_default();
            if let Some(v) = self.get_mut(key) {
                if !old.is_empty() && v.trim() == old {
                    v.clear();
                }
            }
        }
        if self.nicks == legacy.nicks {
            self.nicks.clear();
        }
        if self.mirc == legacy.mirc {
            self.mirc.clear();
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Appearance {
    /// Color scheme mode: `dark` uses `theme_name`, `light` uses
    /// `theme_name_light`, `system` picks one by the desktop preference.
    pub theme: ThemeMode,
    /// Theme for dark mode (a built-in id like "nord", a file stem from
    /// `~/.config/zchat/themes/`, or a theme name). Empty = "zchat-dark".
    /// A field-level default keeps pre-theme configs detectable (migration).
    #[serde(default)]
    pub theme_name: String,
    /// Theme for light mode. Empty = "zchat-light".
    pub theme_name_light: String,
    /// Font for chat buffers (Pango description, e.g. "JetBrains Mono 11").
    pub chat_font: String,
    /// Font for the input line; empty = same as chat_font.
    pub input_font: String,
    /// Font for the buffer and user lists; empty = system UI font.
    pub list_font: String,
    pub show_timestamps: bool,
    /// strftime-style (GLib) format, e.g. "%H:%M", "%H:%M:%S", "[%d %b %H:%M]".
    pub timestamp_format: String,
    pub colored_nicks: bool,
    /// Render mIRC bold/color/italic/underline codes; otherwise strip them.
    pub render_mirc_formatting: bool,
    pub show_user_list: bool,
    /// Show the channel topic as the header subtitle.
    pub show_topic_bar: bool,
    /// Align nicks in a right-justified column (HexChat style); off = "<nick> text".
    pub align_nicks: bool,
    /// Width of the nick column, in characters.
    pub nick_column_width: u32,
    /// Insert a "── Monday, 21 December ──" line when the day changes.
    pub show_day_separators: bool,
    /// Avatars (initials) next to nicks in the member list and queries.
    pub show_avatars: bool,
    pub line_spacing: i32,
    pub max_scrollback_lines: i32,
    /// Show the user-list mode prefix (@, +) in front of nicks in messages.
    pub show_nick_prefix_in_messages: bool,
    /// Max chars of a nick before it gets truncated in the chat view (0 = never).
    pub nick_max_width: u32,
    pub colors: Colors,
    pub layout: Layout,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UiStyle {
    /// Compact text buffer list and member list (WeeChat-like layout).
    #[default]
    Weechat,
    /// Roomier libadwaita look with avatars and pill badges.
    Modern,
}

impl UiStyle {
    #[cfg(feature = "gui")]
    pub const ALL: [UiStyle; 2] = [UiStyle::Weechat, UiStyle::Modern];
    #[cfg(feature = "gui")]
    pub fn label(self) -> &'static str {
        match self {
            UiStyle::Weechat => "WeeChat (compact)",
            UiStyle::Modern => "Modern",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BufGrouping {
    /// Channels and queries listed under their network.
    #[default]
    Tree,
    /// One flat list (network shown per row via ${network}).
    Flat,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BufSort {
    /// Opening order (change with /buffer move).
    #[default]
    Number,
    /// Alphabetical (ignoring #).
    Name,
    /// Most active first (highlights, private, messages).
    Activity,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Left,
    Right,
}

/// Window layout, WeeChat style: buffer list tree with a configurable row
/// format, pane positions, status bar. Format strings take `${var}`
/// placeholders; see docs/configuration.md (Layout) for the list.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Layout {
    pub style: UiStyle,
    pub show_buflist: bool,
    pub buflist_position: Side,
    pub buflist_grouping: BufGrouping,
    pub buflist_sort: BufSort,
    /// Row format. Vars: ${number} ${indent} ${name} ${short_name}
    /// ${network} ${nick_prefix} ${hotlist} ${type}
    pub buflist_format: String,
    /// Indentation inserted by ${indent} for channels/queries (tree grouping).
    pub buflist_indent: String,
    pub nicklist_position: Side,
    /// Pane widths in pixels (drag the dividers to change them).
    pub buflist_width: i32,
    pub nicklist_width: i32,
    /// Manual buffer order from /buffer move, as "network/buffer" names.
    pub buffer_order: Vec<String>,
    pub show_status_bar: bool,
    /// Vars: ${time} ${number} ${buffer} ${network} ${nick} ${usermodes}
    /// ${modes} ${users} ${hotlist} ${lag} ${away} ${typing} (who is typing;
    /// added at the end when the format doesn't place it)
    pub status_format: String,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            style: UiStyle::Weechat,
            show_buflist: true,
            buflist_position: Side::Left,
            buflist_grouping: BufGrouping::Tree,
            buflist_sort: BufSort::Number,
            buflist_format: "${number}${indent}${nick_prefix}${name} ${hotlist}".into(),
            buflist_indent: "  ".into(),
            nicklist_position: Side::Right,
            buflist_width: 210,
            nicklist_width: 170,
            buffer_order: Vec::new(),
            show_status_bar: true,
            status_format: "[${time}] [${network}/${nick}${usermodes}] ${number}:${buffer}${modes}${users}${away}${lag} ${hotlist}".into(),

        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            theme_name: "zchat-dark".into(),
            theme_name_light: "zchat-light".into(),
            chat_font: default_chat_font().into(),
            input_font: String::new(),
            list_font: String::new(),
            show_timestamps: true,
            timestamp_format: "%H:%M".into(),
            colored_nicks: true,
            render_mirc_formatting: true,
            show_user_list: true,
            show_topic_bar: true,
            align_nicks: true,
            nick_column_width: 14,
            show_day_separators: true,
            show_avatars: true,
            line_spacing: 2,
            max_scrollback_lines: 5000,
            show_nick_prefix_in_messages: true,
            nick_max_width: 0,
            colors: Colors::default(),
            layout: Layout::default(),
        }
    }
}

impl Appearance {
    /// Configs from before themes had every color written out; turn the old
    /// defaults back into "follow the theme" and select zchat Dark.
    fn migrate_to_themes(&mut self) {
        if self.theme_name.trim().is_empty() {
            self.colors.strip_legacy_defaults();
            self.theme_name = "zchat-dark".into();
        }
    }
}

// ---------------------------------------------------------------------------
// Behaviour
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Behavior {
    /// Connect to `default_network` on startup.
    pub autoconnect: bool,
    pub default_network: String,
    pub show_joins_parts: bool,
    pub show_quits: bool,
    pub show_nick_changes: bool,
    /// Send server notices to the status buffer instead of the current one.
    pub server_notices_to_status: bool,
    /// Put server notices (and WALLOPS) in a "*snotices*" buffer per
    /// network, tagged by kind; see [`crate::snotice`].
    pub server_notices_buffer: bool,
    /// Open a query buffer when someone messages you privately.
    pub open_query_on_privmsg: bool,
    /// Extra words (case-insensitive, whole-word) that count as a highlight.
    pub highlight_words: Vec<String>,
    /// Nicks whose messages are never highlighted (bots, etc).
    pub highlight_ignore_nicks: Vec<String>,
    /// Desktop notification on highlight / private message.
    pub notify_on_highlight: bool,
    pub notify_on_private: bool,
    pub beep_on_highlight: bool,
    /// Nicks or hostmasks (glob: nick!user@host) whose messages are hidden.
    pub ignore: Vec<String>,
    pub ctcp_version_reply: String,
    pub reply_to_ctcp: bool,
    /// Bouncer: mark yourself away while no client is attached.
    pub away_on_detach: bool,
    /// Bouncer: regain your main nick when it frees up.
    pub keep_nick: bool,
    /// Prefix completed nicks at line start with this suffix ("nick: ").
    pub completion_suffix: String,
    /// Show a tray icon (StatusNotifierItem) with unread/highlight counts.
    pub tray_icon: bool,
    /// Closing the window hides it to the tray instead of quitting.
    pub close_to_tray: bool,
    /// Save servers connected with /server <host> to the network list.
    pub save_adhoc_servers: bool,
    /// Turn :shortcodes: (e.g. :thumbsup:) into emoji as they are typed,
    /// and when sending.
    pub replace_emoji_shortcodes: bool,
    /// List matching emoji while a `:name` is typed.
    pub suggest_emoji: bool,
    /// Show the emoji picker button in the input line (Ctrl+. also opens it).
    pub show_emoji_button: bool,
    pub input_history_size: usize,
    /// Mark yourself away after this many idle minutes (0 = off).
    pub auto_away_minutes: u32,
    /// Open matching links with a specific app (first match wins); other
    /// links open in the default browser. See `crate::links`.
    pub link_handlers: Vec<LinkHandler>,
    /// Show linked images, YouTube videos and Spotify music under messages.
    /// See [`LinkPreviews`].
    pub link_previews: LinkPreviews,
}

/// Previews of links. Fetching one tells the site your IP address, so nothing is fetched unless this is turned on.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LinkPreviews {
    #[default]
    Off,
    /// A "Show preview" button under the message.
    Click,
    /// Fetched as messages come in (not for backlog).
    Auto,
}

/// "Open links to `pattern` with `command`" (e.g. youtube.com → mpv {url}).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkHandler {
    /// A host (subdomains included), optionally with a path prefix:
    /// `youtube.com`, `*.example.org`, `open.spotify.com/track`.
    pub pattern: String,
    /// Program and arguments (never run through a shell). `{url}` is the
    /// link, `{spotify_uri}` a Spotify link as spotify:track:…; with no
    /// placeholder the link is appended.
    pub command: String,
    pub enabled: bool,
}

impl Default for LinkHandler {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            command: String::new(),
            enabled: true,
        }
    }
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            autoconnect: false,
            default_network: "IRCnet".into(),
            show_joins_parts: true,
            show_quits: true,
            show_nick_changes: true,
            server_notices_to_status: true,
            server_notices_buffer: false,
            open_query_on_privmsg: true,
            highlight_words: vec![],
            highlight_ignore_nicks: vec![],
            notify_on_highlight: true,
            notify_on_private: true,
            beep_on_highlight: false,
            ignore: vec![],
            ctcp_version_reply: String::new(),
            reply_to_ctcp: true,
            away_on_detach: true,
            keep_nick: true,
            completion_suffix: ": ".into(),
            tray_icon: true,
            close_to_tray: true,
            save_adhoc_servers: true,
            replace_emoji_shortcodes: true,
            suggest_emoji: true,
            show_emoji_button: true,
            input_history_size: 500,
            auto_away_minutes: 0,
            link_handlers: vec![],
            link_previews: LinkPreviews::Off,
        }
    }
}

// ---------------------------------------------------------------------------
// Logging & scripting
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Logging {
    pub enabled: bool,
    /// Empty = ~/.local/share/zchat/logs
    pub directory: String,
    pub timestamp_format: String,
    pub log_status_buffer: bool,
}

impl Default for Logging {
    fn default() -> Self {
        Self {
            enabled: false,
            directory: String::new(),
            timestamp_format: "%Y-%m-%d %H:%M:%S".into(),
            log_status_buffer: false,
        }
    }
}

impl Logging {
    pub fn dir(&self) -> PathBuf {
        if self.directory.is_empty() {
            dirs::data_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("zchat/logs")
        } else {
            PathBuf::from(&self.directory)
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Scripting {
    pub enabled: bool,
    /// Empty = ~/.local/share/zchat/scripts ($XDG_DATA_HOME/zchat/scripts)
    pub directory: String,
    /// Load the folder's scripts at startup (and, with `watch`, scripts
    /// added to it later).
    pub autoload: bool,
    /// Follow the folder while zchat runs: reload a loaded script when its
    /// file changes, unload it when the file goes away, and (with
    /// `autoload`) load new files.
    pub watch: bool,
    /// Scripts (file names without `.rb`) not loaded at startup.
    pub disabled: Vec<String>,
    /// "embedded" (Ruby linked into zchat) or "external" (run `ruby`).
    pub backend: String,
    /// External backend: the interpreter command, e.g. "ruby",
    /// "~/.rbenv/versions/3.2.4/bin/ruby" or "mise exec ruby@3.3 -- ruby".
    pub ruby: String,
}

impl Default for Scripting {
    fn default() -> Self {
        Self {
            enabled: true,
            directory: String::new(),
            autoload: true,
            watch: true,
            disabled: Vec::new(),
            backend: if cfg!(windows) {
                "external"
            } else {
                "embedded"
            }
            .into(),
            ruby: "ruby".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Right-click menus
// ---------------------------------------------------------------------------

/// One configurable popup item. `command` is a zchat command line with
/// placeholders: %n nick, %c channel, %b buffer, %N network, %u url,
/// %t selected text, %m own nick, %% a literal %. Several commands may be
/// separated by newlines. "/" in `label` creates submenus; a label of "-"
/// is a separator.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
#[derive(Default)]
pub struct MenuItem {
    pub label: String,
    pub command: String,
}

fn items(list: &[(&str, &str)]) -> Vec<MenuItem> {
    list.iter()
        .map(|(l, c)| MenuItem {
            label: (*l).into(),
            command: (*c).into(),
        })
        .collect()
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Menus {
    /// Nicks in the user list and in the chat view.
    pub nick: Vec<MenuItem>,
    /// Channel buffers in the sidebar / channel names in chat.
    pub channel: Vec<MenuItem>,
    /// Query (private message) buffers in the sidebar.
    pub query: Vec<MenuItem>,
    /// A network's status buffer in the sidebar.
    pub network: Vec<MenuItem>,
    /// Links in the chat view.
    pub url: Vec<MenuItem>,
    /// Selected text in the chat view.
    pub text: Vec<MenuItem>,
}

impl Menus {
    /// A nick menu still at the pre-0.2.13 default gets the DCC entries.
    pub fn migrate_nick_menu(&mut self) {
        let new = Menus::default().nick;
        let old: Vec<&MenuItem> = new
            .iter()
            .filter(|m| !m.command.starts_with("/dcc "))
            .collect();
        let same = self.nick.len() == old.len() && self.nick.iter().zip(old).all(|(a, b)| a == b);
        if same {
            self.nick = new;
        }
    }

    /// A link menu still at the pre-0.2.6 default gets "Open in Browser".
    pub fn migrate_url_menu(&mut self) {
        let old = [("Open Link", "/openurl %u"), ("Copy Link", "/copy %u")];
        let same = self.url.len() == old.len()
            && self
                .url
                .iter()
                .zip(old)
                .all(|(m, (l, c))| m.label == l && m.command == c);
        if same {
            self.url = Menus::default().url;
        }
    }
}

impl Default for Menus {
    fn default() -> Self {
        Menus {
            nick: items(&[
                ("Open Query", "/query %n"),
                ("Whois", "/whois %n"),
                ("Send File…", "/dcc send %n"),
                ("DCC Chat", "/dcc chat %n"),
                ("-", ""),
                ("Operator/Give Op", "/op %n"),
                ("Operator/Take Op", "/deop %n"),
                ("Operator/Give Voice", "/voice %n"),
                ("Operator/Take Voice", "/devoice %n"),
                ("Operator/Kick", "/kick %n"),
                ("Operator/Ban", "/ban %n"),
                ("Operator/Kick + Ban", "/kickban %n"),
                ("Operator/Auto-op in This Channel", "/autoop add %n o %c"),
                ("Operator/Auto-voice in This Channel", "/autoop add %n v %c"),
                ("CTCP/Version", "/ctcp %n VERSION"),
                ("CTCP/Ping", "/ctcp %n PING"),
                ("CTCP/Time", "/ctcp %n TIME"),
                ("-", ""),
                ("Copy Nick", "/copy %n"),
                ("Ignore", "/ignore %n"),
            ]),
            channel: items(&[
                ("Channel Settings…", "/chanset %c"),
                ("Auto-op List…", "/chanset %c autoop"),
                ("Ban List…", "/chanset %c bans"),
                ("Show Topic", "/topic %c"),
                ("-", ""),
                ("Rejoin", "/cycle %c"),
                ("Leave", "/part %c"),
                ("Close", "/close"),
            ]),
            query: items(&[
                ("Whois", "/whois %b"),
                ("Copy Nick", "/copy %b"),
                ("-", ""),
                ("Close", "/close"),
            ]),
            network: items(&[
                ("Network Settings…", "/editnet %N"),
                ("-", ""),
                ("Reconnect", "/reconnect"),
                ("Disconnect", "/disconnect"),
                ("Channel List", "/list"),
                ("-", ""),
                ("Close Network", "/close"),
            ]),
            url: items(&[
                ("Open Link", "/openurl %u"),
                ("Open in Browser", "/openurl -browser %u"),
                ("Copy Link", "/copy %u"),
            ]),
            text: items(&[("Copy", "/copy %t"), ("Say Selection", "/say %t")]),
        }
    }
}

// ---------------------------------------------------------------------------
// Root
// ---------------------------------------------------------------------------

/// How zchat logs in to the core host.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CoreAuth {
    /// Public key: `identity_file`, or the ssh agent / `~/.ssh/config`.
    #[default]
    Key,
    /// Password, asked for when connecting (or taken from the keyring).
    Password,
}

/// Bouncer mode: attach to a `zchat-core` running on another machine
/// (reached over SSH) instead of connecting to IRC directly.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct CoreLink {
    /// Attach to the core instead of running IRC connections locally.
    pub enabled: bool,
    /// SSH host running the core.
    pub host: String,
    pub port: u16,
    /// SSH user (empty = ssh's default / ~/.ssh/config).
    pub user: String,
    /// `key` or `password`.
    pub auth: CoreAuth,
    /// Private key file (empty = ssh agent / ~/.ssh/config defaults).
    pub identity_file: String,
    /// Password auth: keep the password in the desktop keyring (Secret
    /// Service, via `secret-tool`) instead of asking at every connect.
    pub save_password: bool,
    /// Path of the zchat-core binary on the server.
    pub remote_path: String,
    /// How many past events per buffer (channel, query) to fetch when attaching.
    pub backlog_lines: u32,
    /// Extra arguments passed to ssh (e.g. "-J jumphost"). They come first,
    /// so their `-o` options override zchat's.
    pub ssh_args: String,
    /// Show the one-time "set up a bouncer" hint at startup.
    pub setup_hint: bool,
}

impl Default for CoreLink {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 22,
            user: String::new(),
            auth: CoreAuth::Key,
            identity_file: String::new(),
            save_password: false,
            remote_path: "~/.local/bin/zchat-core".into(),
            backlog_lines: 1000,
            ssh_args: String::new(),
            setup_hint: true,
        }
    }
}

impl CoreLink {
    /// `user@host` (or just `host`), for display.
    #[cfg(feature = "gui")]
    fn destination(&self) -> String {
        if self.user.trim().is_empty() {
            self.host.trim().to_string()
        } else {
            format!("{}@{}", self.user.trim(), self.host.trim())
        }
    }

    /// The destination as ssh arguments: `-l user -- host`. The `--` ends
    /// option parsing, so neither the host nor the remote command can be
    /// taken for an ssh option (see also [`CoreLink::validate`]).
    #[cfg(feature = "gui")]
    pub fn destination_args(&self) -> Vec<String> {
        let mut a = vec![];
        if !self.user.trim().is_empty() {
            a.push("-l".into());
            a.push(self.user.trim().to_string());
        }
        a.push("--".into());
        a.push(self.host.trim().to_string());
        a
    }

    /// Reject host / user values ssh could misread (options, spaces,
    /// control characters).
    #[cfg(feature = "gui")]
    pub fn validate(&self) -> Result<(), String> {
        let bad =
            |s: &str| s.starts_with('-') || s.chars().any(|c| c.is_whitespace() || c.is_control());
        let host = self.host.trim();
        if host.is_empty() {
            return Err("No server address set".into());
        }
        if bad(host) || host.contains('@') {
            return Err(format!("“{host}” is not a valid server address"));
        }
        let user = self.user.trim();
        if bad(user) || user.contains('@') || user.contains(':') {
            return Err(format!("“{user}” is not a valid user name"));
        }
        Ok(())
    }

    /// A stable name for this login, e.g. for the keyring: `user@host:port`.
    #[cfg(feature = "gui")]
    pub fn target(&self) -> String {
        format!("{}:{}", self.destination(), self.port)
    }

    /// ssh options (everything before the destination). `interactive`: an
    /// askpass helper or a terminal can answer prompts (passwords, key
    /// passphrases, unknown host keys); otherwise ssh runs in BatchMode.
    #[cfg(feature = "gui")]
    pub fn ssh_options(&self, interactive: bool) -> Vec<String> {
        // ssh keeps the first value it sees for an option: the user's own
        // arguments go first so they can override ours.
        let mut a: Vec<String> = self.ssh_args.split_whitespace().map(String::from).collect();
        let mut o = |opt: &str| {
            a.push("-o".into());
            a.push(opt.into());
        };
        o(if interactive {
            "BatchMode=no"
        } else {
            "BatchMode=yes"
        });
        o("ServerAliveInterval=30");
        o("ServerAliveCountMax=3");
        o("ConnectTimeout=15");
        match self.auth {
            CoreAuth::Key => {
                // Never fall back to password prompts on a key login: a
                // reconnect loop would keep asking.
                o("PasswordAuthentication=no");
                o("KbdInteractiveAuthentication=no");
            }
            CoreAuth::Password => {
                o("PubkeyAuthentication=no");
                o("PreferredAuthentications=keyboard-interactive,password");
            }
        }
        a.push("-T".into());
        a.push("-p".into());
        a.push(self.port.to_string());
        if self.auth == CoreAuth::Key && !self.identity_file.trim().is_empty() {
            a.push("-i".into());
            a.push(crate::util::expand_tilde(self.identity_file.trim()));
            a.push("-o".into());
            a.push("IdentitiesOnly=yes".into());
        }
        a
    }

    /// The remote binary path as a shell word (keeps a leading ~ expandable).
    #[cfg(feature = "gui")]
    pub fn remote_bin(&self) -> String {
        let p = self.remote_path.trim();
        let p = if p.is_empty() {
            "~/.local/bin/zchat-core"
        } else {
            p
        };
        match p.strip_prefix("~/") {
            Some(rest) => format!("\"$HOME\"/{}", shell_quote(rest)),
            None => shell_quote(p),
        }
    }
}

/// "Monospace" is fontconfig's alias for the system's monospace font.
#[cfg(not(windows))]
fn default_chat_font() -> &'static str {
    "Monospace 11"
}

#[cfg(windows)]
fn default_chat_font() -> &'static str {
    "Consolas 11"
}

/// Quote for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:@,".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub identity: Identity,
    pub appearance: Appearance,
    pub behavior: Behavior,
    pub logging: Logging,
    pub scripting: Scripting,
    pub menus: Menus,
    pub networks: Vec<Network>,
    pub core: CoreLink,
    /// The built-in ident server.
    pub identd: Identd,
    /// DCC file transfers and chats (client only).
    pub dcc: Dcc,
    /// Client-only interface settings (see [`crate::interface`]).
    pub interface: crate::interface::Interface,
    /// Rules for server notices (`[[snotice_filters]]`), first match wins.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub snotice_filters: Vec<crate::snotice::SnoticeFilter>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            identity: Identity::default(),
            appearance: Appearance::default(),
            behavior: Behavior::default(),
            logging: Logging::default(),
            scripting: Scripting::default(),
            menus: Menus::default(),
            core: CoreLink::default(),
            identd: Identd::default(),
            dcc: Dcc::default(),
            interface: Default::default(),
            networks: preset_networks(),
            snotice_filters: Vec::new(),
        }
    }
}

/// The ident server (RFC 1413) that answers IRC servers' "who is this
/// connection?" for zchat's own connections. See [`crate::irc::identd`].
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Identd {
    pub enabled: bool,
    /// 113 is what servers ask; ports below 1024 need permission on Linux.
    pub port: u16,
}

impl Default for Identd {
    fn default() -> Self {
        Self {
            // Listening makes Windows' firewall ask at the first start.
            enabled: !cfg!(windows),
            port: 113,
        }
    }
}

/// When zchat offers files and chats passively ("reverse DCC": the other
/// side listens and zchat connects), which works from behind NAT.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DccPassive {
    /// Passive when zchat has no public address to offer.
    #[default]
    Auto,
    Always,
    Never,
}

/// DCC settings. See [`crate::dcc`] and docs/dcc.md.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Dcc {
    /// Where received files go. Empty: the XDG download directory.
    pub download_dir: String,
    /// Take file offers without asking (only from nicks in `auto_accept_nicks`
    /// if that is not empty).
    pub auto_accept: bool,
    pub auto_accept_nicks: Vec<String>,
    /// Continue a partly received file of the same name instead of saving
    /// a new copy.
    pub auto_resume: bool,
    /// The address offered to others. Empty: found out (see docs/dcc.md).
    pub ip: String,
    /// Ports to listen on, e.g. 5000–5010 forwarded in the router (0–0: any).
    pub port_min: u16,
    pub port_max: u16,
    pub passive: DccPassive,
    /// How long an offer of ours waits for the other side, in seconds.
    pub timeout_secs: u64,
}

impl Default for Dcc {
    fn default() -> Self {
        Self {
            download_dir: String::new(),
            auto_accept: false,
            auto_accept_nicks: Vec::new(),
            auto_resume: true,
            ip: String::new(),
            port_min: 0,
            port_max: 0,
            passive: DccPassive::Auto,
            timeout_secs: 180,
        }
    }
}

impl Dcc {
    pub fn dir(&self) -> PathBuf {
        if self.download_dir.trim().is_empty() {
            dirs::download_dir()
                .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
                .unwrap_or_else(|| PathBuf::from("."))
        } else {
            PathBuf::from(crate::util::expand_tilde(self.download_dir.trim()))
        }
    }
}

/// The networks a new configuration starts with, and the presets in the
/// Network List. Tried in order; checked from a Swedish connection without
/// ident (2026-12-23), which several IRCnet/EFnet servers refuse.
///
/// - IRCnet: TLS servers with valid certificates first, then plain ones;
///   irc.swepipe.net (Stockholm) lets in plaintext clients only with ident,
///   irc.swipnet.se (Tele2) is a Swedish fallback.
/// - EFnet: Swedish, Norwegian and Danish servers on port 6667 (their TLS
///   certificates are self-signed), then the round robin. irc.du.se refuses
///   clients from outside its own network.
/// - DALnet over TLS.
pub fn preset_networks() -> Vec<Network> {
    let plain = |h: &str| ServerAddr::new(h, 6667, false);
    let tls = |h: &str| ServerAddr::new(h, 6697, true);
    vec![
        Network {
            name: "IRCnet".into(),
            servers: vec![
                tls("ircnet.tngnet.nl"),
                tls("ssl.irc.atw-inter.net"),
                plain("open.ircnet.net"),
                plain("irc.swepipe.net"),
                plain("irc.swipnet.se"),
            ],
            autojoin: vec!["#linux.se".into(), "#isp".into()],
            ..Network::default()
        },
        Network {
            name: "EFnet".into(),
            servers: vec![
                plain("irc.swepipe.se"),
                plain("irc.homelien.no"),
                plain("irc.underworld.no"),
                plain("efnet.deic.eu"),
                plain("irc.efnet.org"),
            ],
            autojoin: vec!["#gunnit".into(), "#slayradio".into()],
            ..Network::default()
        },
        Network {
            name: "DALnet".into(),
            servers: vec![ServerAddr::new("irc.dal.net", 6697, true)],
            autojoin: vec![],
            nickserv_service: "NickServ@services.dal.net".into(),
            ..Network::default()
        },
    ]
}

impl Config {
    #[cfg(feature = "gui")]
    pub fn config_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("zchat")
    }

    #[cfg(feature = "gui")]
    pub fn path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    /// The scripts folder: `scripting.directory`, else
    /// `$XDG_DATA_HOME/zchat/scripts` (~/.local/share/zchat/scripts). Until
    /// [`Config::migrate_scripts_dir`] has moved them, scripts of zchat ≤ 0.2.1
    /// are still found in ~/.config/zchat/scripts.
    #[cfg(feature = "gui")]
    pub fn scripts_dir(&self) -> PathBuf {
        if !self.scripting.directory.is_empty() {
            return PathBuf::from(&self.scripting.directory);
        }
        let (old, new) = Self::scripts_dirs();
        if !new.exists() && old.is_dir() {
            old
        } else {
            new
        }
    }

    /// (where zchat ≤ 0.2.1 kept scripts, the default folder now)
    #[cfg(feature = "gui")]
    fn scripts_dirs() -> (PathBuf, PathBuf) {
        let data = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
        (
            Self::config_dir().join("scripts"),
            data.join("zchat/scripts"),
        )
    }

    /// Move scripts from ~/.config/zchat/scripts to the default folder,
    /// once. `None` when there is nothing to move (or a custom
    /// `scripting.directory` is set); otherwise where they went, or why they
    /// stayed.
    #[cfg(feature = "gui")]
    pub fn migrate_scripts_dir(&self) -> Option<Result<PathBuf, String>> {
        if !self.scripting.directory.is_empty() {
            return None;
        }
        let (old, new) = Self::scripts_dirs();
        move_dir_once(&old, &new)
    }

    /// Add the preset network `name` (see [`preset_networks`]). A network of
    /// that name without servers gets the preset's servers (and channels,
    /// if it has none); one with servers is left alone. Returns its index.
    pub fn add_preset(&mut self, name: &str) -> Option<usize> {
        let preset = preset_networks()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))?;
        match self
            .networks
            .iter()
            .position(|n| n.name.eq_ignore_ascii_case(name))
        {
            Some(i) => {
                let n = &mut self.networks[i];
                if n.servers.is_empty() {
                    n.servers = preset.servers;
                    if n.autojoin.is_empty() {
                        n.autojoin = preset.autojoin;
                    }
                }
                Some(i)
            }
            None => {
                self.networks.push(preset);
                Some(self.networks.len() - 1)
            }
        }
    }

    pub fn network(&self, name: &str) -> Option<&Network> {
        self.networks
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name))
            .or_else(|| self.network_by_host(name))
    }

    /// The identity for `net`: its overrides on top of the global identity.
    pub fn identity_for(&self, net: &Network) -> Identity {
        let g = &self.identity;
        let s = |o: &Option<String>, d: &String| {
            o.as_ref()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().to_string())
                .unwrap_or_else(|| d.clone())
        };
        Identity {
            nick: s(&net.nick, &g.nick),
            alt_nicks: net.alt_nicks.clone().unwrap_or_else(|| g.alt_nicks.clone()),
            username: s(&net.username, &g.username),
            realname: s(&net.realname, &g.realname),
            quit_message: net
                .quit_message
                .clone()
                .unwrap_or_else(|| g.quit_message.clone()),
            part_message: net
                .part_message
                .clone()
                .unwrap_or_else(|| g.part_message.clone()),
            away_message: net
                .away_message
                .clone()
                .unwrap_or_else(|| g.away_message.clone()),
        }
    }

    /// Behaviour for the network named `name` (global if not configured).
    pub fn behavior_for(&self, name: &str) -> Behavior {
        match self.network(name) {
            Some(n) => n.behavior.apply(&self.behavior),
            None => self.behavior.clone(),
        }
    }

    pub fn logging_enabled_for(&self, name: &str) -> bool {
        self.network(name)
            .and_then(|n| n.logging_enabled)
            .unwrap_or(self.logging.enabled)
    }

    /// Find the network a host belongs to.
    pub fn network_by_host(&self, host: &str) -> Option<&Network> {
        self.networks
            .iter()
            .find(|n| n.servers.iter().any(|s| s.host.eq_ignore_ascii_case(host)))
    }

    pub fn network_mut(&mut self, name: &str) -> Option<&mut Network> {
        let idx = self
            .networks
            .iter()
            .position(|n| n.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                self.networks
                    .iter()
                    .position(|n| n.servers.iter().any(|s| s.host.eq_ignore_ascii_case(name)))
            })?;
        self.networks.get_mut(idx)
    }

    #[cfg(feature = "gui")]
    pub fn default_network(&self) -> Option<&Network> {
        self.network(&self.behavior.default_network)
            .or_else(|| self.networks.first())
    }

    /// Load the config, writing a default one if none exists. Parse errors
    /// are logged and fall back to defaults rather than aborting startup.
    #[cfg(feature = "gui")]
    pub fn load() -> Config {
        Self::load_from(&Self::path())
    }

    /// Load from `path`, writing the defaults there if it doesn't exist.
    pub fn load_from(path: &std::path::Path) -> Config {
        let path = path.to_path_buf();
        match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<Config>(&text) {
                Ok(mut cfg) => {
                    cfg.appearance.migrate_to_themes();
                    cfg.menus.migrate_url_menu();
                    cfg.menus.migrate_nick_menu();
                    cfg
                }
                Err(e) => {
                    log::error!("invalid config at {}: {e}; using defaults", path.display());
                    Config::default()
                }
            },
            Err(_) => {
                let cfg = Config::default();
                if let Err(e) = cfg.save_to(&path) {
                    log::warn!("could not write default config: {e}");
                }
                cfg
            }
        }
    }

    #[cfg(feature = "gui")]
    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        let path = path.to_path_buf();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
            // Holds passwords: owner only.
            crate::platform::set_private_dir(dir)?;
        }
        let body = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let header = "# zchat configuration — edit here or via the Preferences window.\n\
                      # appearance.theme = \"dark\" | \"light\" | \"system\" (system follows your GTK/desktop scheme)\n\
                      # appearance.theme_name / theme_name_light pick the dark / light theme (/theme list, ~/.config/zchat/themes/)\n\
                      # Colors accept any CSS color (\"#rrggbb\", \"rgba(...)\", names); empty = follow the theme.\n\n";
        // Write atomically so a crash mid-save can't truncate the config.
        let tmp = path.with_extension("toml.tmp");
        {
            use std::io::Write;
            let mut f = crate::platform::private_options(
                std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true),
            )
            .open(&tmp)?;
            crate::platform::set_private_file(&f)?;
            f.write_all(format!("{header}{body}").as_bytes())?;
        }
        std::fs::rename(tmp, path)
    }
}

/// Move the folder `old` to `new` unless `new` already exists or there is
/// no `old`. Returns `None` when nothing was to be done.
#[cfg(feature = "gui")]
fn move_dir_once(old: &std::path::Path, new: &std::path::Path) -> Option<Result<PathBuf, String>> {
    if new.exists() || !old.is_dir() {
        return None;
    }
    let moved = new
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::rename(old, new));
    Some(match moved {
        Ok(()) => Ok(new.to_path_buf()),
        Err(e) => Err(format!(
            "could not move {} to {}: {e}",
            old.display(),
            new.display()
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_adding_them() {
        let cfg = Config::default();
        let names: Vec<_> = cfg.networks.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["IRCnet", "EFnet", "DALnet"]);
        assert_eq!(cfg.behavior.default_network, "IRCnet");
        let efnet = &cfg.networks[1];
        assert_eq!(efnet.autojoin, ["#gunnit", "#slayradio"]);
        assert_eq!(efnet.servers[0].host, "irc.swepipe.se");
        assert_eq!(cfg.networks[0].autojoin, ["#linux.se", "#isp"]);
        assert!(cfg.networks.iter().all(|n| !n.servers.is_empty()));

        // A DALnet saved without servers gets the preset's; one with servers
        // is left alone; a missing one is added.
        let mut c = Config {
            networks: vec![
                Network {
                    name: "dalnet".into(),
                    servers: vec![],
                    autojoin: vec!["#mine".into()],
                    ..Network::default()
                },
                Network {
                    name: "EFnet".into(),
                    servers: vec![ServerAddr::new("irc.example.org", 6667, false)],
                    autojoin: vec![],
                    ..Network::default()
                },
            ],
            ..Config::default()
        };
        assert_eq!(c.add_preset("DALnet"), Some(0));
        assert_eq!(c.networks[0].servers[0].host, "irc.dal.net");
        assert_eq!(c.networks[0].autojoin, ["#mine"]);
        assert_eq!(c.add_preset("efnet"), Some(1));
        assert_eq!(c.networks[1].servers[0].host, "irc.example.org");
        assert_eq!(c.add_preset("IRCnet"), Some(2));
        assert_eq!(c.add_preset("nope"), None);
    }

    #[cfg(feature = "gui")]
    #[test]
    fn scripts_folder_moves_once() {
        let base = std::env::temp_dir().join(format!("zchat-mv-{}", std::process::id()));
        let (old, new) = (base.join("config/scripts"), base.join("data/zchat/scripts"));
        assert!(move_dir_once(&old, &new).is_none(), "nothing to move");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("a.rb"), "x").unwrap();
        assert_eq!(move_dir_once(&old, &new), Some(Ok(new.clone())));
        assert!(new.join("a.rb").is_file() && !old.exists());
        // Already moved: a new old folder is left alone.
        std::fs::create_dir_all(&old).unwrap();
        assert!(move_dir_once(&old, &new).is_none());
        assert!(old.is_dir());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(feature = "gui")]
    #[test]
    fn core_link_ssh_options() {
        let mut l = CoreLink {
            host: "h".into(),
            user: "u".into(),
            port: 2222,
            identity_file: "/k".into(),
            ssh_args: "-o BatchMode=no -J jump".into(),
            ..CoreLink::default()
        };
        let mut a = l.ssh_options(false);
        a.extend(l.destination_args());
        a.push("cmd".into());
        // User arguments come first, so ssh keeps their values.
        assert_eq!(&a[..4], ["-o", "BatchMode=no", "-J", "jump"]);
        assert!(a.contains(&"PasswordAuthentication=no".to_string()));
        assert!(a.windows(2).any(|w| w == ["-i", "/k"]));
        assert_eq!(&a[a.len() - 5..], ["-l", "u", "--", "h", "cmd"]);
        assert!(l.validate().is_ok());
        for (h, u) in [
            ("-oProxyCommand=x", ""),
            ("h", "-x"),
            ("a b", ""),
            ("", ""),
            ("h\nx", ""),
        ] {
            let bad = CoreLink {
                host: h.into(),
                user: u.into(),
                ..CoreLink::default()
            };
            assert!(bad.validate().is_err(), "{h:?} {u:?}");
        }
        assert!(CoreLink {
            host: "::1".into(),
            ..CoreLink::default()
        }
        .validate()
        .is_ok());
        assert_eq!(l.target(), "u@h:2222");
        l.auth = CoreAuth::Password;
        let a = l.ssh_options(true);
        assert!(a.contains(&"PubkeyAuthentication=no".to_string()));
        assert!(!a.contains(&"-i".to_string()));
        // Old configs without the new keys still load.
        let old: CoreLink = toml::from_str("host = \"x\"\nport = 22").unwrap();
        assert_eq!(old.auth, CoreAuth::Key);
        assert!(!old.save_password);
    }

    #[test]
    fn preset_list_is_sane() {
        let p = preset_networks();
        let mut names: Vec<_> = p.iter().map(|n| n.name.to_lowercase()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), p.len(), "preset names are unique");
        for n in &p {
            assert!(!n.servers.is_empty(), "{} has servers", n.name);
            assert!(n.servers.iter().all(|s| !s.host.is_empty() && s.port != 0));
            assert!(
                n.autojoin.iter().all(|c| c.starts_with('#')),
                "{}: autojoin entries are channels",
                n.name
            );
        }
        // Presets survive a trip through the config file unchanged.
        let cfg = Config {
            networks: p,
            ..Config::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(cfg.networks, back.networks);
    }

    #[test]
    fn adding_a_preset_twice_does_not_duplicate() {
        let mut c = Config {
            networks: vec![],
            ..Config::default()
        };
        assert_eq!(c.add_preset("EFnet"), Some(0));
        assert_eq!(c.add_preset("efnet"), Some(0));
        assert_eq!(c.add_preset("DALnet"), Some(1));
        assert_eq!(c.add_preset("DALnet"), Some(1));
        assert_eq!(c.networks.len(), 2);
        // The added network is a copy: editing it leaves the preset alone.
        c.networks[0].autojoin.clear();
        assert!(!preset_networks()[1].autojoin.is_empty());
    }

    #[test]
    fn old_configs_get_the_identd_defaults() {
        // A config from before the built-in identd has no [identd] table.
        let c: Config = toml::from_str("[identity]\nnick = \"x\"\n").unwrap();
        assert_eq!(c.identd, Identd::default());
        assert!(c.identd.enabled == !cfg!(windows) && c.identd.port == 113);
        let c: Config = toml::from_str("[identd]\nenabled = false\n").unwrap();
        assert!(!c.identd.enabled && c.identd.port == 113);
    }

    #[test]
    fn default_roundtrips_through_toml() {
        let cfg = Config::default();
        let s = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn network_overrides_fall_back_to_global() {
        let mut cfg = Config::default();
        cfg.identity.nick = "global".into();
        cfg.behavior.show_quits = true;
        cfg.networks[0].nick = Some("local".into());
        cfg.networks[0].behavior.show_quits = Some(false);
        let n0 = cfg.networks[0].clone();
        let n1 = cfg.networks[1].clone();
        assert_eq!(cfg.identity_for(&n0).nick, "local");
        assert_eq!(cfg.identity_for(&n1).nick, "global");
        assert!(!cfg.behavior_for(&n0.name).show_quits);
        assert!(cfg.behavior_for(&n1.name).show_quits);
        // Unset override fields are omitted from the saved file.
        let s = toml::to_string_pretty(&cfg).unwrap();
        assert!(!s.contains("realname = \"\"") || s.contains("[identity]"));
        assert_eq!(
            cfg.network("irc.swepipe.se").map(|n| n.name.as_str()),
            Some("EFnet")
        );
    }

    #[test]
    fn old_default_link_menu_gains_open_in_browser() {
        let old = "[[menus.url]]\nlabel = \"Open Link\"\ncommand = \"/openurl %u\"\n\
                   [[menus.url]]\nlabel = \"Copy Link\"\ncommand = \"/copy %u\"\n";
        let mut cfg: Config = toml::from_str(old).unwrap();
        cfg.menus.migrate_url_menu();
        assert_eq!(cfg.menus.url, Menus::default().url);
        assert_eq!(cfg.menus.url[1].command, "/openurl -browser %u");
        // A menu the user changed is left alone.
        let custom = "[[menus.url]]\nlabel = \"Open Link\"\ncommand = \"/openurl %u\"\n";
        let mut cfg: Config = toml::from_str(custom).unwrap();
        cfg.menus.migrate_url_menu();
        assert_eq!(cfg.menus.url.len(), 1);
    }

    #[test]
    fn old_nick_menus_get_dcc() {
        let mut m = Menus::default();
        m.nick.retain(|i| !i.command.starts_with("/dcc "));
        m.migrate_nick_menu();
        assert_eq!(m.nick, Menus::default().nick);
        // A changed menu is left alone.
        let mut m = Menus::default();
        m.nick.truncate(2);
        m.migrate_nick_menu();
        assert_eq!(m.nick.len(), 2);
    }

    #[test]
    fn link_handlers_round_trip() {
        let mut cfg = Config::default();
        cfg.behavior.link_handlers.push(LinkHandler {
            pattern: "youtube.com".into(),
            command: "mpv {url}".into(),
            enabled: true,
        });
        let text = toml::to_string(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.behavior.link_handlers, cfg.behavior.link_handlers);
        // Older configs without the field load with none.
        let old: Config = toml::from_str("[behavior]\nautoconnect = true\n").unwrap();
        assert!(old.behavior.link_handlers.is_empty());
    }

    #[test]
    fn legacy_colors_migrate_to_theme() {
        let text = "[appearance]\ntheme = \"dark\"\n[appearance.colors]\ntimestamp = \"#7f8490\"\nlink = \"#123456\"\n";
        let mut cfg: Config = toml::from_str(text).unwrap();
        assert!(cfg.appearance.theme_name.is_empty());
        cfg.appearance.migrate_to_themes();
        assert_eq!(cfg.appearance.theme_name, "zchat-dark");
        assert!(cfg.appearance.colors.timestamp.is_empty());
        assert_eq!(cfg.appearance.colors.link, "#123456");
        // Already-migrated configs keep their overrides.
        cfg.appearance.colors.timestamp = "#7f8490".into();
        cfg.appearance.migrate_to_themes();
        assert_eq!(cfg.appearance.colors.timestamp, "#7f8490");
    }

    #[cfg(feature = "gui")]
    #[test]
    fn colors_overlay() {
        let base = Colors {
            link: "#111".into(),
            nicks: vec!["#a".into()],
            ..Default::default()
        };
        let over = Colors {
            link: " #222 ".into(),
            ..Default::default()
        };
        let out = over.over(&base);
        assert_eq!(out.link, "#222");
        assert_eq!(out.nicks, vec!["#a".to_string()]);
        assert!(Colors::KEYS.contains(&"bar_dim"));
    }

    #[test]
    fn partial_config_fills_defaults() {
        let cfg: Config = toml::from_str("[identity]\nnick = \"zed\"\n").unwrap();
        assert_eq!(cfg.identity.nick, "zed");
        assert_eq!(cfg.appearance.theme, ThemeMode::Dark);
        assert!(!cfg.networks.is_empty());
    }
}
