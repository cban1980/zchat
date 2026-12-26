//! `[interface]` settings: how the client looks and behaves on screen —
//! chat view density and zoom, event filtering, input
//! helpers, notifications, the window, per-buffer preferences and command
//! aliases. Only the desktop client uses these; the core ignores them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How much activity a buffer reports (hotlist, badges, notifications).
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NotifyLevel {
    /// Every message counts (the default).
    #[default]
    All,
    /// Only highlights count and notify; other messages are low activity.
    Highlights,
    /// Nothing counts, nothing notifies.
    Mute,
}

impl NotifyLevel {
    #[cfg(feature = "gui")]
    pub const ALL: [NotifyLevel; 3] =
        [NotifyLevel::All, NotifyLevel::Highlights, NotifyLevel::Mute];
    #[cfg(feature = "gui")]
    pub fn label(self) -> &'static str {
        match self {
            NotifyLevel::All => "All messages",
            NotifyLevel::Highlights => "Highlights only",
            NotifyLevel::Mute => "Muted",
        }
    }
    #[cfg(feature = "gui")]
    pub fn name(self) -> &'static str {
        match self {
            NotifyLevel::All => "all",
            NotifyLevel::Highlights => "highlights",
            NotifyLevel::Mute => "mute",
        }
    }
    #[cfg(feature = "gui")]
    pub fn parse(s: &str) -> Option<NotifyLevel> {
        match s.trim().to_ascii_lowercase().as_str() {
            "all" | "on" | "default" => Some(NotifyLevel::All),
            "highlights" | "highlight" | "hl" | "mentions" => Some(NotifyLevel::Highlights),
            "mute" | "muted" | "none" | "off" => Some(NotifyLevel::Mute),
            _ => None,
        }
    }
}

/// Settings of one buffer, keyed by `"network/buffer"` (lowercase).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct BufferPrefs {
    pub notify: NotifyLevel,
    /// Smart join/part/quit filter for this buffer; unset = the global setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smart_filter: Option<bool>,
}

impl BufferPrefs {
    #[cfg(feature = "gui")]
    pub fn is_default(&self) -> bool {
        *self == BufferPrefs::default()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Interface {
    // ---- chat view ----
    /// Tighter margins, rows and line spacing everywhere.
    pub compact: bool,
    /// Chat text zoom in percent (Ctrl+Plus / Ctrl+Minus / Ctrl+0).
    pub zoom_percent: u32,
    /// Emoji in messages are drawn this much larger than the text (percent).
    pub emoji_size_percent: u32,
    /// Right-align nicks in the nick column (off: left-aligned).
    pub nick_align_right: bool,

    // ---- events ----
    /// Hide joins, parts and quits of people who haven't spoken recently.
    pub smart_filter: bool,
    /// "Recently" for the smart filter, in minutes.
    pub smart_filter_minutes: u32,
    /// Collapse netsplit quits and netjoins into one line per channel.
    pub collapse_netsplits: bool,
    /// Show "bob is typing…" (IRCv3 typing notifications) in the status bar.
    pub show_typing: bool,
    /// Send our own typing notifications (needs the server's message-tags).
    pub send_typing: bool,

    // ---- highlights & notifications ----
    /// Extra highlight patterns (GLib/PCRE regular expressions, case-insensitive).
    pub highlight_regex: Vec<String>,
    /// Play a sound on highlights and private messages.
    pub sound: bool,
    /// Sound file to play; empty = the desktop's "message-new-instant" sound.
    pub sound_file: String,
    /// Also notify while the zchat window is focused (but not on the buffer you are reading).
    pub notify_when_focused: bool,
    /// Show the message text in desktop notifications.
    pub notify_show_text: bool,
    /// Prefix the window title with the unread highlight count.
    pub title_unread_count: bool,

    // ---- input ----
    /// Ask before sending a paste with at least this many lines (0 = never ask).
    pub paste_confirm_lines: u32,
    /// Up/Down recall what was typed in the current buffer (Ctrl+Up/Down: all buffers).
    pub history_per_buffer: bool,
    /// Keep unsent text per buffer when switching.
    pub keep_drafts: bool,

    // ---- window ----
    /// Start hidden in the tray (needs the tray icon).
    pub start_hidden: bool,
    /// Restore the window size and maximized state.
    pub remember_window_size: bool,
    pub window_width: i32,
    pub window_height: i32,
    pub window_maximized: bool,

    // ---- per buffer / aliases ----
    /// Per-buffer settings, keyed by "network/buffer" (lowercase).
    pub buffers: BTreeMap<String, BufferPrefs>,
    /// `/alias` commands: name → expansion ($1…$9, $1-, $*, $nick, $chan, $network; ";" separates commands).
    pub aliases: BTreeMap<String, String>,
}

impl Default for Interface {
    fn default() -> Self {
        Interface {
            compact: false,
            zoom_percent: 100,
            emoji_size_percent: 120,
            nick_align_right: true,
            smart_filter: false,
            smart_filter_minutes: 10,
            collapse_netsplits: true,
            show_typing: true,
            send_typing: true,
            highlight_regex: Vec::new(),
            sound: false,
            sound_file: String::new(),
            notify_when_focused: false,
            notify_show_text: true,
            title_unread_count: true,
            paste_confirm_lines: 3,
            history_per_buffer: true,
            keep_drafts: true,
            start_hidden: false,
            remember_window_size: true,
            window_width: 1200,
            window_height: 760,
            window_maximized: false,
            buffers: BTreeMap::new(),
            aliases: BTreeMap::new(),
        }
    }
}

impl Interface {
    /// Key for [`Interface::buffers`].
    #[cfg(feature = "gui")]
    fn buffer_key(network: &str, buffer: &str) -> String {
        format!("{}/{}", network.to_lowercase(), buffer.to_lowercase())
    }

    #[cfg(feature = "gui")]
    pub fn buffer(&self, network: &str, buffer: &str) -> BufferPrefs {
        self.buffers
            .get(&Self::buffer_key(network, buffer))
            .cloned()
            .unwrap_or_default()
    }

    /// Change one buffer's settings; entries back at the defaults are dropped.
    #[cfg(feature = "gui")]
    pub fn update_buffer(&mut self, network: &str, buffer: &str, f: impl FnOnce(&mut BufferPrefs)) {
        let key = Self::buffer_key(network, buffer);
        let mut p = self.buffers.get(&key).cloned().unwrap_or_default();
        f(&mut p);
        if p.is_default() {
            self.buffers.remove(&key);
        } else {
            self.buffers.insert(key, p);
        }
    }

    #[cfg(feature = "gui")]
    pub fn smart_filter_for(&self, network: &str, buffer: &str) -> bool {
        self.buffer(network, buffer)
            .smart_filter
            .unwrap_or(self.smart_filter)
    }
}

/// Expand an alias body. `$1`…`$9` are words of `args`, `$N-` is word N to
/// the end, `$*` all of `args`; `$nick`, `$chan`, `$network` come from
/// `vars`; `$$` is a literal `$`. Commands are separated by `;` (`\;` for a
/// literal semicolon). Lines that don't start with `/` are sent as text.
#[cfg(feature = "gui")]
pub fn expand_alias(body: &str, args: &str, vars: &[(&str, &str)]) -> Vec<String> {
    // Split the *body* into commands before filling in anything, so a `;`
    // inside an argument, channel name or nick can never start a new
    // command (e.g. `$*` = "x; /rb …").
    let mut pieces = vec![String::new()];
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&';') => {
                chars.next();
                pieces.last_mut().unwrap().push(';');
            }
            ';' => pieces.push(String::new()),
            c => pieces.last_mut().unwrap().push(c),
        }
    }
    let mut used_args = false;
    let mut lines: Vec<String> = pieces
        .iter()
        .map(|p| fill_alias(p, args, vars, &mut used_args).trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    // No placeholders at all: append the arguments (like `/alias j /join`).
    if !used_args && !args.trim().is_empty() {
        if let Some(last) = lines.last_mut() {
            last.push(' ');
            last.push_str(args.trim());
        }
    }
    lines
}

/// Fills `$…` placeholders in one command of an alias body.
#[cfg(feature = "gui")]
fn fill_alias(body: &str, args: &str, vars: &[(&str, &str)], used_args: &mut bool) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut out = String::new();
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '$' {
            out.push(c);
            i += 1;
            continue;
        }
        match chars.get(i + 1).copied() {
            Some('$') => {
                out.push('$');
                i += 2;
            }
            Some('*') => {
                out.push_str(args.trim());
                *used_args = true;
                i += 2;
            }
            Some(d) if d.is_ascii_digit() && d != '0' => {
                let n = d.to_digit(10).unwrap_or(1) as usize;
                if chars.get(i + 2) == Some(&'-') {
                    out.push_str(&words.get(n - 1..).map(|w| w.join(" ")).unwrap_or_default());
                    i += 3;
                } else {
                    out.push_str(words.get(n - 1).copied().unwrap_or(""));
                    i += 2;
                }
                *used_args = true;
            }
            Some(a) if a.is_ascii_alphabetic() => {
                let name: String = chars[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect();
                match vars.iter().find(|(k, _)| *k == name) {
                    Some((_, v)) => out.push_str(v),
                    None => {
                        out.push('$');
                        out.push_str(&name);
                    }
                }
                i += 1 + name.chars().count();
            }
            _ => {
                out.push('$');
                i += 1;
            }
        }
    }
    // Filled-in values never add lines either.
    out.replace(['\r', '\n'], " ")
}

#[cfg(all(test, feature = "gui"))]
mod tests {
    use super::*;

    #[test]
    fn alias_arguments_cannot_inject_commands() {
        let vars = [("chan", "#a;/quit")];
        assert_eq!(
            expand_alias("/openurl https://x/?q=$*", "look; /rb system('id')", &vars),
            vec!["/openurl https://x/?q=look; /rb system('id')"]
        );
        assert_eq!(
            expand_alias("/msg $chan hello", "", &vars),
            vec!["/msg #a;/quit hello"]
        );
        assert_eq!(
            expand_alias("/say $*", "a\n/quit", &vars),
            vec!["/say a /quit"]
        );
    }

    #[test]
    fn alias_expansion() {
        let vars = [("nick", "zed"), ("chan", "#rust")];
        assert_eq!(expand_alias("/join $1", "#a key", &vars), vec!["/join #a"]);
        assert_eq!(
            expand_alias("/msg $1 $2-", "bob hi there", &vars),
            vec!["/msg bob hi there"]
        );
        assert_eq!(expand_alias("/j", "#x", &vars), vec!["/j #x"]);
        assert_eq!(
            expand_alias("/me waves at $*; /msg $chan hi from $nick", "all", &vars),
            vec!["/me waves at all", "/msg #rust hi from zed"]
        );
        assert_eq!(
            expand_alias("cost $$5 \\; ok $foo", "", &vars),
            vec!["cost $5 ; ok $foo"]
        );
        assert_eq!(expand_alias("/say $3", "a", &vars), vec!["/say"]);
    }

    #[test]
    fn buffer_prefs_drop_defaults() {
        let mut i = Interface::default();
        i.update_buffer("Libera", "#Rust", |p| p.notify = NotifyLevel::Mute);
        assert_eq!(i.buffer("libera", "#rust").notify, NotifyLevel::Mute);
        i.update_buffer("libera", "#rust", |p| p.notify = NotifyLevel::All);
        assert!(i.buffers.is_empty());
        i.smart_filter = true;
        i.update_buffer("libera", "#x", |p| p.smart_filter = Some(false));
        assert!(!i.smart_filter_for("Libera", "#X"));
        assert!(i.smart_filter_for("Libera", "#y"));
    }

    #[test]
    fn notify_level_names() {
        for l in NotifyLevel::ALL {
            assert_eq!(NotifyLevel::parse(l.name()), Some(l));
        }
        assert_eq!(NotifyLevel::parse("nope"), None);
    }
}
