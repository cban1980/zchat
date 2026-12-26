//! The protocol state machine of one IRC connection, kept free of I/O so it
//! can be unit-tested: feed it parsed lines, commands and clock ticks; it
//! fills `out_now` (written immediately), `out_queue`/`out_background`
//! (flood-controlled), `events` (for the UI) and possibly `end`.
//!
//! Handles CAP negotiation (+ SASL PLAIN/EXTERNAL, STS), nick fallback,
//! connect commands, autojoin and rejoin after reconnect, ISUPPORT,
//! server-time, batches (netsplit, chathistory/playback), echo-message,
//! CHATHISTORY on join, MONITOR / ISON notify, lag measurement, away
//! tracking via WHO on join, and standard replies (FAIL/WARN/NOTE).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use super::codec::{base64, split_text, Codec};
use super::isupport::Isupport;
use super::message::{format_server_time, IrcMessage};
use crate::config::SaslMechanism;
use crate::event::{AppEvent, ClientCommand, ConnectParams};

/// Why a session ended.
pub enum Ended {
    /// The user asked to quit/disconnect: don't reconnect.
    ByUser,
    /// A new Connect arrived (or STS asked for TLS): switch to it.
    Switch(Box<ConnectParams>),
    /// The connection was lost; may reconnect.
    Lost(String),
}

/// Capabilities zchat implements and requests whenever they're offered
/// (unless the network's cap list has a `-name` entry).
const BUILTIN_CAPS: &[&str] = &[
    "batch",
    "server-time",
    "message-tags",
    "echo-message",
    "cap-notify",
];
/// PING interval for lag measurement (also the keepalive).
const LAG_INTERVAL: Duration = Duration::from_secs(30);
/// NickServ: the least time between two IDENTIFYs we weren't asked to force.
const NS_IDENTIFY_GAP: Duration = Duration::from_secs(20);
/// NickServ: after taking the nick back, the least time between IDENTIFYs.
const NS_NICK_IDENTIFY_GAP: Duration = Duration::from_secs(5);
/// NickServ: how long to wait for GHOST/RELEASE before sending NICK anyway.
const NS_RECLAIM_WAIT: Duration = Duration::from_secs(3);
/// Poll interval for the ISON notify fallback.
const ISON_INTERVAL: Duration = Duration::from_secs(60);
/// Give up waiting for CAP/SASL replies and finish registration after this.
const CAP_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a plaintext connection waits for CAP LS before registering anyway.
const REG_WAIT: Duration = Duration::from_secs(4);
/// CTCP replies allowed per window (more are dropped).
const CTCP_REPLIES: usize = 5;
const CTCP_WINDOW: Duration = Duration::from_secs(10);
/// Background lines queued at most (automatic traffic is dropped past this).
pub const BACKGROUND_CAP: usize = 2000;
/// Fallback for autojoin when the server never ends its MOTD.
const READY_FALLBACK: Duration = Duration::from_secs(10);
/// Channels with more members than this get no WHO for away tracking.
const WHO_MAX_MEMBERS: usize = 500;
/// Messages older than this (by server-time) count as playback.
const PLAYBACK_AGE_SECS: i64 = 120;
/// Own messages remembered for echo-message de-duplication.
const ECHO_CAP: usize = 64;
const ECHO_TTL: Duration = Duration::from_secs(60);
/// Open batches tracked at once (a broken server can't grow this forever).
const BATCH_CAP: usize = 64;
/// WHOX query token for our own away-tracking WHOs.
const WHOX_TOKEN: &str = "152";
/// Line length budget for lines we assemble ourselves (JOIN, CAP REQ, …).
const LINE_BUDGET: usize = 400;
/// Wait before rejoining a channel we were kicked from.
const REJOIN_DELAY: Duration = Duration::from_secs(3);

/// What a network session remembers across reconnects (and `/reconnect`).
#[derive(Debug, Default)]
pub struct Memory {
    /// Channels we're in, with their keys, in join order.
    pub channels: Vec<(String, Option<String>)>,
    /// Autojoin channels the user left this session (lowercase).
    pub parted: HashSet<String>,
    /// Keys used to join channels (lowercase name → key).
    pub keys: HashMap<String, String>,
    /// Newest message time seen per channel (lowercase), unix ms.
    pub last_seen: HashMap<String, i64>,
    /// The notify list, once changed at runtime (else the network's).
    pub notify: Option<Vec<String>>,
    /// The last connection got as far as registering.
    pub registered: bool,
    /// We switched to TLS because of a plaintext STS advertisement; the
    /// policy is persisted once a TLS connection confirms it.
    pub sts_upgraded: bool,
}

impl Memory {
    fn forget_channel(&mut self, chan: &str) {
        self.channels.retain(|(c, _)| !c.eq_ignore_ascii_case(chan));
    }
}

struct Batch {
    kind: String,
    params: Vec<String>,
    /// Contents are history (chathistory / bouncer playback).
    replay: bool,
    /// Nicks that quit in a netsplit batch.
    nicks: Vec<String>,
}

struct Echo {
    at: Instant,
    target: String,
    text: String,
}

pub struct Session {
    pub params: ConnectParams,
    pub nick: String,
    pub registered: bool,
    pub isupport: Isupport,
    /// Enabled capabilities.
    pub caps: Vec<String>,
    /// When to autojoin / start the notify list.
    pub ready_at: Option<Instant>,
    /// Last time anything was received (for the ping timeout).
    pub last_rx: Instant,
    /// The server's ERROR message, used as the disconnect reason.
    pub error: Option<String>,

    alt_index: usize,
    nick_tries: u32,
    started: Instant,
    cap_open: bool,
    cap_ls: Vec<String>,
    pending_req: usize,
    sasl_busy: bool,
    /// We sent `CAP REQ sasl` ourselves (and the connection allows it); an
    /// ACK for sasl we never asked for must not start authentication.
    sasl_requested: bool,
    ready_done: bool,
    batches: HashMap<String, Batch>,
    echoes: VecDeque<Echo>,
    lag_ping: Option<(String, Instant)>,
    last_lag_ping: Option<Instant>,
    lag_seq: u64,
    /// Local clock minus the server's (seconds), from server-time on numerics.
    clock_skew: i64,
    /// NICK/USER (and PASS) were sent. On plaintext they wait for the CAP
    /// LS reply, so a server password never goes out before an STS upgrade.
    reg_sent: bool,
    /// Recent CTCP replies (rate limit).
    ctcp_replies: VecDeque<Instant>,
    /// This connection is the result of an STS upgrade (from `Memory`).
    sts_upgraded: bool,
    /// We already answered the server's `AUTHENTICATE +`.
    sasl_answered: bool,
    /// NickServ: when we last sent IDENTIFY, whether it was accepted, and
    /// when to send NICK after a GHOST/RELEASE.
    ns_last_identify: Option<Instant>,
    ns_identified: bool,
    ns_reclaim_at: Option<Instant>,
    /// Our JOINs whose NAMES we're counting (casefolded → members).
    joining: HashMap<String, usize>,
    /// Channels with our own WHO in flight (casefolded).
    who_pending: VecDeque<String>,
    /// The notify list (deduplicated).
    notify: Vec<String>,
    ison_pending: u32,
    ison_online: Option<HashSet<String>>,
    last_ison: Option<Instant>,
    /// Kicked with rejoin_on_kick: when to rejoin which channel (with key).
    rejoin_at: Vec<(Instant, String, Option<String>)>,

    // ---- Outputs, drained by the I/O loop ----
    /// Lines to write right away (protocol replies, registration).
    pub out_now: Vec<String>,
    /// Lines to send through flood control (user commands).
    pub out_queue: Vec<String>,
    /// Low-priority automatic lines (WHO, CHATHISTORY, ISON …).
    pub out_background: Vec<String>,
    pub events: Vec<AppEvent>,
    pub end: Option<Ended>,
}

impl Session {
    pub fn new(params: ConnectParams, mem: &Memory) -> Session {
        let now = Instant::now();
        let notify = dedupe_nicks(mem.notify.as_ref().unwrap_or(&params.network.notify));
        Session {
            notify,
            nick: params.nick.clone(),
            params,
            registered: false,
            isupport: Isupport::default(),
            caps: Vec::new(),
            ready_at: None,
            last_rx: now,
            error: None,
            alt_index: 0,
            nick_tries: 0,
            started: now,
            cap_open: true,
            cap_ls: Vec::new(),
            pending_req: 0,
            sasl_busy: false,
            sasl_requested: false,
            ready_done: false,
            batches: HashMap::new(),
            echoes: VecDeque::new(),
            lag_ping: None,
            last_lag_ping: None,
            lag_seq: 0,
            clock_skew: 0,
            reg_sent: false,
            ctcp_replies: VecDeque::new(),
            sts_upgraded: mem.sts_upgraded,
            sasl_answered: false,
            ns_last_identify: None,
            ns_identified: false,
            ns_reclaim_at: None,
            joining: HashMap::new(),
            who_pending: VecDeque::new(),
            ison_pending: 0,
            ison_online: None,
            last_ison: None,
            rejoin_at: Vec::new(),
            out_now: Vec::new(),
            out_queue: Vec::new(),
            out_background: Vec::new(),
            events: Vec::new(),
            end: None,
        }
    }

    /// The registration burst (CAP negotiation first; servers without CAP
    /// ignore it). On plaintext, NICK/USER/PASS wait for the CAP LS reply
    /// (or a timeout) so an STS upgrade happens before any secret is sent.
    pub fn start(&mut self) {
        self.out_now.push("CAP LS 302".into());
        if self.params.server().tls {
            self.send_registration();
        }
    }

    fn send_registration(&mut self) {
        if self.reg_sent {
            return;
        }
        self.reg_sent = true;
        let srv = self.params.server();
        if let Some(pass) = srv.password.as_deref().filter(|p| !p.is_empty()) {
            self.out_now.push(format!("PASS {pass}"));
        }
        self.out_now.push(format!("NICK {}", self.nick));
        self.out_now.push(format!(
            "USER {} 0 * :{}",
            self.params.username, self.params.realname
        ));
    }

    pub fn has_cap(&self, cap: &str) -> bool {
        self.caps.iter().any(|c| c.eq_ignore_ascii_case(cap))
    }

    fn is_me(&self, nick: &str) -> bool {
        self.isupport.casefold(nick) == self.isupport.casefold(&self.nick)
    }

    fn fold(&self, s: &str) -> String {
        self.isupport.casefold(s)
    }

    // =====================================================================
    // Clock
    // =====================================================================

    /// Called every few seconds: ping timeout, lag pings, CAP timeout, ISON.
    pub fn on_tick(&mut self, now: Instant) {
        let net = &self.params.network;
        let timeout = Duration::from_secs(net.ping_timeout_secs.max(30));
        if now.duration_since(self.last_rx) > timeout {
            self.end = Some(Ended::Lost(format!(
                "ping timeout ({}s)",
                timeout.as_secs()
            )));
            return;
        }
        if !self.registered {
            if !self.reg_sent && now.duration_since(self.started) > REG_WAIT {
                self.send_registration();
            }
            if self.cap_open && now.duration_since(self.started) > CAP_TIMEOUT {
                self.sasl_busy = false;
                self.pending_req = 0;
                self.end_cap();
            }
            return;
        }
        if self.rejoin_at.iter().any(|(t, ..)| now >= *t) {
            let (due, later) = std::mem::take(&mut self.rejoin_at)
                .into_iter()
                .partition(|(t, ..)| now >= *t);
            self.rejoin_at = later;
            let due: Vec<(String, Option<String>)> =
                due.into_iter().map(|(_, c, k)| (c, k)).collect();
            self.out_queue.extend(join_lines(&due, 0));
        }
        if self.ns_reclaim_at.is_some_and(|t| now >= t) {
            self.ns_reclaim_at = None;
            let want = self.ns_nick();
            if !self.is_me(&want) {
                self.out_queue.push(format!("NICK {want}"));
            }
        }
        match &self.lag_ping {
            Some((_, sent)) => {
                let waited = now.duration_since(*sent);
                if waited > Duration::from_secs(5) {
                    self.events.push(AppEvent::Lag {
                        ms: waited.as_millis().min(u32::MAX as u128) as u32,
                    });
                }
            }
            None => {
                let interval = LAG_INTERVAL.min(timeout / 2);
                if self
                    .last_lag_ping
                    .is_none_or(|t| now.duration_since(t) >= interval)
                {
                    self.lag_seq += 1;
                    let token = format!("zchat-lag-{}", self.lag_seq);
                    self.out_now.push(format!("PING :{token}"));
                    self.lag_ping = Some((token, now));
                    self.last_lag_ping = Some(now);
                }
            }
        }
        if self.ready_done
            && self.isupport.monitor.is_none()
            && self.ison_pending == 0
            && self
                .last_ison
                .is_none_or(|t| now.duration_since(t) >= ISON_INTERVAL)
        {
            self.send_ison(now);
        }
    }

    /// Registration settled (end of MOTD, or the fallback timer): join
    /// channels and start the notify list.
    pub fn on_ready(&mut self, mem: &mut Memory) {
        if self.ready_done {
            return;
        }
        self.ready_done = true;
        self.ready_at = None;
        let mut chans: Vec<(String, Option<String>)> = Vec::new();
        let add = |c: &str, k: Option<String>, chans: &mut Vec<(String, Option<String>)>| {
            if !c.is_empty() && !chans.iter().any(|(x, _)| x.eq_ignore_ascii_case(c)) {
                chans.push((c.to_string(), k));
            }
        };
        for entry in &self.params.network.autojoin {
            for (c, k) in parse_join(entry) {
                if !mem.parted.contains(&self.isupport.casefold(&c)) {
                    add(&c, k, &mut chans);
                }
            }
        }
        // Rejoin what we were in before a reconnect.
        for (c, k) in &mem.channels {
            add(c, k.clone(), &mut chans);
        }
        for (c, k) in &chans {
            if let Some(k) = k {
                mem.keys.insert(self.isupport.casefold(c), k.clone());
            }
        }
        self.out_queue
            .extend(join_lines(&chans, self.isupport.max_join_targets));
        self.start_notify();
    }

    // =====================================================================
    // Commands from the UI / scripts
    // =====================================================================

    pub fn on_command(&mut self, cmd: ClientCommand, codec: &Codec, mem: &mut Memory) {
        let quit = |s: &mut Session, reason: &str, end: Ended| {
            s.out_now.push(format!("QUIT :{reason}"));
            s.end = Some(end);
        };
        match cmd {
            ClientCommand::Connect(p) => {
                let r = self.params.quit_message.clone();
                quit(self, &r, Ended::Switch(Box::new(p)));
            }
            ClientCommand::Disconnect => {
                let r = self.params.quit_message.clone();
                quit(self, &r, Ended::ByUser);
            }
            ClientCommand::Quit(reason) => {
                let r = reason.unwrap_or_else(|| self.params.quit_message.clone());
                quit(self, &r, Ended::ByUser);
            }
            ClientCommand::Monitor { add, remove } => self.change_notify(mem, add, remove),
            ClientCommand::CoreSync { .. } => {}
            ClientCommand::Privmsg { target, text } => {
                self.send_message("PRIVMSG", &target, &text, codec)
            }
            ClientCommand::Notice { target, text } => {
                self.send_message("NOTICE", &target, &text, codec)
            }
            other => {
                if let Some(line) = other.to_line() {
                    remember_join_keys(&self.isupport, &line, mem);
                    // A raw PRIVMSG/NOTICE (scripts' Zchat.raw, /quote) is
                    // ours too: don't show the server's echo of it, which
                    // would open a query with whatever it said (a script
                    // identifying to NickServ@services.dal.net, say).
                    if self.has_cap("echo-message") {
                        if let Some(m) = IrcMessage::parse(&line) {
                            let verb = m.command.to_ascii_uppercase();
                            if (verb == "PRIVMSG" || verb == "NOTICE") && m.params.len() >= 2 {
                                self.remember_echo(&m.params[0], &m.params[1]);
                            }
                        }
                    }
                    self.out_queue.push(line);
                }
            }
        }
    }

    /// Queue a PRIVMSG/NOTICE, split into lines that fit, and remember it
    /// so the server's echo (echo-message) isn't shown twice.
    fn send_message(&mut self, verb: &str, target: &str, text: &str, codec: &Codec) {
        let echo = self.has_cap("echo-message");
        // CTCP replies (NOTICE \x01…): rate-limited.
        let ctcp_reply = verb == "NOTICE" && text.starts_with('\x01');
        if ctcp_reply {
            let now = Instant::now();
            self.ctcp_replies
                .retain(|t| now.duration_since(*t) < CTCP_WINDOW);
            if self.ctcp_replies.len() >= CTCP_REPLIES {
                log::info!("dropping CTCP reply to {target} (rate limit)");
                return;
            }
            self.ctcp_replies.push_back(now);
        }
        for (line, body) in message_lines(verb, target, text, codec) {
            if echo {
                self.remember_echo(target, &body);
            }
            // CTCP replies are already rate-limited above; they go with the
            // user's lines so a PING reply isn't held behind WHO/CHATHISTORY.
            self.out_queue.push(line);
        }
    }

    // ---- NickServ ---------------------------------------------------------

    fn ns_password(&self) -> Option<String> {
        self.params
            .network
            .nickserv_password
            .clone()
            .filter(|p| !p.trim().is_empty())
    }

    /// The registered nick: `nickserv_nick`, else the nick we were given.
    fn ns_nick(&self) -> String {
        let n = self.params.network.nickserv_nick.trim();
        if n.is_empty() {
            self.params.nick.clone()
        } else {
            n.to_string()
        }
    }

    /// Where IDENTIFY goes. On DALnet a plain "NickServ" becomes the full
    /// services address, which only the real services receive.
    fn ns_service(&self) -> String {
        let s = self.params.network.nickserv_service.trim();
        let s = if s.is_empty() { "NickServ" } else { s };
        let dalnet = self.params.network.name.eq_ignore_ascii_case("DALnet")
            || self
                .params
                .server()
                .host
                .to_ascii_lowercase()
                .ends_with("dal.net");
        if dalnet && s.eq_ignore_ascii_case("NickServ") {
            "NickServ@services.dal.net".into()
        } else {
            s.to_string()
        }
    }

    /// Is `nick` the NickServ we talk to (its nick, without any @server)?
    fn ns_is_service(&self, nick: &str) -> bool {
        let s = self.ns_service();
        let name = s.split('@').next().unwrap_or("");
        !name.is_empty() && self.isupport.casefold(nick) == self.isupport.casefold(name)
    }

    fn ns_send(&mut self, text: String) {
        let target = self.ns_service();
        if self.has_cap("echo-message") {
            self.remember_echo(&target, &text);
        }
        self.out_queue.push(format!("PRIVMSG {target} :{text}"));
    }

    /// Send IDENTIFY, at most every 20 s unless `force`.
    fn ns_identify(&mut self, force: bool) {
        let Some(pw) = self.ns_password() else { return };
        let now = Instant::now();
        if !force
            && self
                .ns_last_identify
                .is_some_and(|t| now.duration_since(t) < NS_IDENTIFY_GAP)
        {
            return;
        }
        self.ns_last_identify = Some(now);
        let nick = self.ns_nick();
        self.ns_send(format!("IDENTIFY {nick} {pw}"));
    }

    /// Take the registered nick back: GHOST (or RELEASE), then NICK.
    fn ns_reclaim(&mut self, held: bool) {
        let Some(pw) = self.ns_password() else { return };
        let want = self.ns_nick();
        if !self.params.network.nickserv_reclaim || self.is_me(&want) {
            return;
        }
        let verb = if held { "RELEASE" } else { "GHOST" };
        self.ns_send(format!("{verb} {want} {pw}"));
        self.ns_reclaim_at = Some(Instant::now() + NS_RECLAIM_WAIT);
    }

    fn ns_registered(&mut self) {
        if self.ns_password().is_none() {
            return;
        }
        if self.is_me(&self.ns_nick()) {
            self.ns_identify(true);
        } else {
            self.ns_reclaim(false);
        }
    }

    fn ns_nick_changed(&mut self) {
        if self.ns_password().is_some() && self.is_me(&self.ns_nick()) && !self.ns_identified {
            self.ns_reclaim_at = None;
            // Several NICKs can be in flight (reclaim, keep-nick): one IDENTIFY.
            let recent = self
                .ns_last_identify
                .is_some_and(|t| t.elapsed() < NS_NICK_IDENTIFY_GAP);
            if !recent {
                self.ns_identify(true);
            }
        }
    }

    /// React to what NickServ tells us. Faked notices are harmless: replies
    /// only go to `ns_service`.
    fn ns_notice(&mut self, from: &str, text: &str) {
        if self.ns_password().is_none() || !self.ns_is_service(from) {
            return;
        }
        let t = crate::format::strip(text).to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
        if has(&[
            "password accepted",
            "you are now identified",
            "you are now recognized",
            "you have identified",
            "you are now logged in",
        ]) {
            self.ns_identified = true;
            self.ns_reclaim_at = None;
        } else if has(&[
            "incorrect password",
            "invalid password",
            "password incorrect",
            "wrong password",
        ]) {
            self.ns_identified = false;
        } else if has(&["held by a services enforcer", "is being held"]) {
            self.ns_reclaim(true);
        } else if has(&[
            "has been ghosted",
            "ghost with your nick",
            "has been killed",
            "has been released",
            "nick released",
        ]) {
            let want = self.ns_nick();
            if !self.is_me(&want) {
                self.ns_reclaim_at = None;
                self.out_queue.push(format!("NICK {want}"));
            }
        } else if has(&[
            "owned by someone else",
            "registered and protected",
            "is a registered nick",
            "please identify",
            "if this is your nick",
            "identify yourself",
            "please choose a different nick",
        ]) && self.is_me(&self.ns_nick())
        {
            // Asked even though it accepted us before: services restarted or
            // split and forgot us. Answer again (rate-limited).
            self.ns_identified = false;
            self.ns_identify(false);
        }
    }

    /// Remember a message we sent so the server's echo of it is dropped.
    fn remember_echo(&mut self, target: &str, text: &str) {
        if self.echoes.len() >= ECHO_CAP {
            self.echoes.pop_front();
        }
        let target = self.fold(target);
        self.echoes.push_back(Echo {
            at: Instant::now(),
            target,
            text: text.to_string(),
        });
    }

    /// Is this own message the echo of one we sent (then drop it)?
    fn take_echo(&mut self, target: &str, text: &str) -> bool {
        let now = Instant::now();
        self.echoes.retain(|e| now.duration_since(e.at) < ECHO_TTL);
        let t = self.fold(target);
        match self
            .echoes
            .iter()
            .position(|e| e.target == t && e.text == text)
        {
            Some(i) => {
                // Echoes arrive in order: anything older was never echoed.
                self.echoes.drain(..=i);
                true
            }
            None => false,
        }
    }

    // =====================================================================
    // Inbound
    // =====================================================================

    pub fn on_message(&mut self, msg: &IrcMessage, mem: &mut Memory) {
        self.last_rx = Instant::now();
        // Numerics are always live: learn the server clock's offset.
        if msg.command.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(t) = msg.server_time() {
                self.clock_skew = chrono::Utc::now().timestamp() - t;
            }
        }
        // A server that ignores CAP: register on its first reply.
        if !self.reg_sent && msg.command != "CAP" {
            self.send_registration();
        }
        if self.protocol(msg, mem) {
            return;
        }
        let Some(ev) = self.translate(msg) else {
            return;
        };
        self.deliver(msg, ev, mem);
    }

    /// Reactions that belong in the core. Returns true if the message was
    /// fully consumed (no AppEvent).
    fn protocol(&mut self, msg: &IrcMessage, mem: &mut Memory) -> bool {
        let p = |i: usize| msg.param(i).unwrap_or("");
        match msg.command.as_str() {
            "PING" => {
                self.out_now
                    .push(format!("PONG :{}", msg.last_param().unwrap_or("")));
                return true;
            }
            "PONG" => {
                if let Some((token, sent)) = &self.lag_ping {
                    if msg.last_param() == Some(token.as_str()) {
                        let ms = sent.elapsed().as_millis().min(u32::MAX as u128) as u32;
                        self.lag_ping = None;
                        self.events.push(AppEvent::Lag { ms });
                    }
                }
                return true;
            }
            "CAP" => {
                self.on_cap(msg, mem);
                return true;
            }
            "AUTHENTICATE" => {
                // Only answer once, and only after we started SASL.
                if p(0) == "+" && self.sasl_busy && !self.sasl_answered {
                    self.sasl_answered = true;
                    self.authenticate();
                }
                return true;
            }
            "900" | "901" => return true,
            "903" => {
                self.events.push(AppEvent::Sasl {
                    ok: true,
                    message: "SASL authentication successful".into(),
                });
                self.sasl_done();
                return true;
            }
            "902" | "904" | "905" | "906" | "908" => {
                if self.sasl_busy {
                    self.events.push(AppEvent::Sasl {
                        ok: false,
                        message: msg.last_param().unwrap_or("SASL failed").to_string(),
                    });
                }
                self.sasl_done();
                return true;
            }
            "433" | "432" | "436" | "437" if !self.registered => {
                self.next_nick();
                return true;
            }
            "001" => {
                self.registered = true;
                mem.registered = true;
                if !p(0).is_empty() {
                    self.nick = p(0).to_string();
                }
                self.cap_open = false;
                self.events.push(AppEvent::Caps(self.caps.clone()));
                let net = &self.params.network;
                let modes = net.user_modes.trim();
                if !modes.is_empty() {
                    self.out_queue.push(format!("MODE {} {modes}", self.nick));
                }
                for c in net
                    .connect_commands
                    .iter()
                    .map(|c| c.trim())
                    .filter(|c| !c.is_empty())
                {
                    if let Some(cmd) = c.strip_prefix('/') {
                        self.events.push(AppEvent::RunCommand(cmd.to_string()));
                    } else {
                        self.out_queue.push(c.to_string());
                    }
                }
                let delay = Duration::from_secs(net.autojoin_delay_secs);
                self.ready_at = Some(Instant::now() + delay.max(READY_FALLBACK));
                self.ns_registered();
            }
            "005" => {
                let n = msg.params.len();
                if n > 2 {
                    self.isupport
                        .apply(msg.params[1..n - 1].iter().map(String::as_str));
                    self.events
                        .push(AppEvent::Isupport(Box::new(self.isupport.clone())));
                }
            }
            "376" | "422" if !self.ready_done => {
                let delay = Duration::from_secs(self.params.network.autojoin_delay_secs);
                self.ready_at = Some(Instant::now() + delay);
            }
            "ERROR" => {
                self.error = Some(msg.last_param().unwrap_or("closing link").to_string());
                return true;
            }
            "NICK" => {
                if msg.source_nick().is_some_and(|n| self.is_me(n)) && !p(0).is_empty() {
                    let changed = !self.is_me(p(0));
                    self.nick = p(0).to_string();
                    if changed {
                        self.ns_nick_changed();
                    }
                }
            }
            "NOTICE" if self.registered && self.is_me(p(0)) => {
                if let Some(from) = msg.source_nick() {
                    let text = msg.last_param().unwrap_or("").to_string();
                    self.ns_notice(from, &text);
                }
            }
            "JOIN" => {
                if msg.source_nick().is_some_and(|n| self.is_me(n)) {
                    self.on_own_join(p(0), msg, mem);
                }
            }
            "PART" => {
                if msg.source_nick().is_some_and(|n| self.is_me(n)) {
                    mem.forget_channel(p(0));
                    mem.parted.insert(self.isupport.casefold(p(0)));
                }
            }
            "KICK" => {
                if self.is_me(p(1)) {
                    let chan = p(0).to_string();
                    if self.params.network.rejoin_on_kick {
                        // Not instantly: that looks like a bot, and often
                        // gets an instant ban.
                        let key = mem.keys.get(&self.isupport.casefold(&chan)).cloned();
                        self.rejoin_at
                            .push((Instant::now() + REJOIN_DELAY, chan, key));
                    } else {
                        mem.forget_channel(&chan);
                    }
                }
            }
            "353" => {
                let n = msg.params.len();
                let chan = self.fold(msg.param(n.saturating_sub(2)).unwrap_or(""));
                if let Some(count) = self.joining.get_mut(&chan) {
                    *count += msg.last_param().unwrap_or("").split_whitespace().count();
                }
            }
            "366" => {
                let chan = p(1).to_string();
                let key = self.fold(&chan);
                if let Some(count) = self.joining.remove(&key) {
                    if self.has_cap("away-notify") && count <= WHO_MAX_MEMBERS {
                        self.who_pending.push_back(self.fold(&chan));
                        self.out_background.push(if self.isupport.whox {
                            format!("WHO {chan} %tcuhnfa,{WHOX_TOKEN}")
                        } else {
                            format!("WHO {chan}")
                        });
                    }
                }
            }
            "352" if self.who_pending.contains(&self.fold(p(1))) => {
                // "<me> <chan> <user> <host> <server> <nick> <flags> :<hops> <real>"
                self.events.push(AppEvent::UserState {
                    nick: p(5).to_string(),
                    userhost: Some(format!("{}@{}", p(2), p(3))),
                    away: Some(p(6).starts_with('G')),
                    account: None,
                });
                return true;
            }
            "354" if p(1) == WHOX_TOKEN => {
                // "<me> 152 <chan> <user> <host> <nick> <flags> <account>"
                let account = match p(7) {
                    "0" | "*" => String::new(),
                    a => a.to_string(),
                };
                self.events.push(AppEvent::UserState {
                    nick: p(5).to_string(),
                    userhost: Some(format!("{}@{}", p(3), p(4))),
                    away: Some(p(6).starts_with('G')),
                    account: Some(account),
                });
                return true;
            }
            "315" => {
                let chan = self.fold(p(1));
                if let Some(i) = self.who_pending.iter().position(|c| *c == chan) {
                    self.who_pending.remove(i);
                    return true;
                }
            }
            "730" | "731" => {
                let online = msg.command == "730";
                for t in msg.last_param().unwrap_or("").split(',') {
                    let nick = t.split('!').next().unwrap_or("").trim();
                    if !nick.is_empty() {
                        self.events.push(AppEvent::Monitor {
                            nick: nick.to_string(),
                            online,
                        });
                    }
                }
                return true;
            }
            "303" if self.ison_pending > 0 => {
                self.ison_pending -= 1;
                self.on_ison_reply(msg.last_param().unwrap_or(""));
                return true;
            }
            "BATCH" => {
                self.on_batch(msg);
                return true;
            }
            "FAIL" | "WARN" | "NOTE" => {
                let desc = msg.last_param().unwrap_or("");
                let text = format!("{} {}: {desc}", p(0), p(1));
                self.events.push(if msg.command == "FAIL" {
                    AppEvent::Error(text)
                } else {
                    AppEvent::ServerText(format!("{}: {text}", msg.command))
                });
                return true;
            }
            _ => {}
        }
        false
    }

    fn on_own_join(&mut self, chan: &str, msg: &IrcMessage, mem: &mut Memory) {
        let lower = self.isupport.casefold(chan);
        mem.parted.remove(&lower);
        if !mem
            .channels
            .iter()
            .any(|(c, _)| c.eq_ignore_ascii_case(chan))
        {
            mem.channels
                .push((chan.to_string(), mem.keys.get(&lower).cloned()));
        }
        // History from inside a replay batch is not a live join.
        if self.in_replay(msg) {
            return;
        }
        self.joining.insert(self.fold(chan), 0);
        let net = &self.params.network;
        let supported = self.has_cap("draft/chathistory") || self.isupport.chathistory.is_some();
        if net.chathistory && net.chathistory_lines > 0 && supported && self.has_cap("batch") {
            let server_max = self.isupport.chathistory.unwrap_or(0);
            let mut limit = net.chathistory_lines as usize;
            if server_max > 0 {
                limit = limit.min(server_max);
            }
            let since = match mem.last_seen.get(&lower) {
                Some(ms) => format!("timestamp={}", format_server_time(*ms)),
                None => "*".into(),
            };
            self.out_background
                .push(format!("CHATHISTORY LATEST {chan} {since} {limit}"));
        }
    }

    // ---- CAP / SASL -------------------------------------------------------

    fn wanted_caps(&self) -> Vec<String> {
        let net = &self.params.network;
        let mut want: Vec<String> = Vec::new();
        let mut deny: Vec<String> = Vec::new();
        let extra = net.chathistory.then_some("draft/chathistory").into_iter();
        for c in net
            .ircv3_caps
            .iter()
            .map(|c| c.trim())
            .chain(BUILTIN_CAPS.iter().copied())
            .chain(extra)
        {
            match c.strip_prefix('-') {
                Some(d) => deny.push(d.to_ascii_lowercase()),
                None if !c.is_empty() => want.push(c.to_ascii_lowercase()),
                None => {}
            }
        }
        want.retain(|c| !deny.contains(c));
        want
    }

    fn on_cap(&mut self, msg: &IrcMessage, mem: &mut Memory) {
        let sub = msg.param(1).unwrap_or("").to_ascii_uppercase();
        let list = msg.last_param().unwrap_or("");
        let want_sasl = self.params.network.sasl != SaslMechanism::None;
        match sub.as_str() {
            "LS" | "NEW" => {
                self.cap_ls
                    .extend(list.split_whitespace().map(String::from));
                // "CAP * LS * :…" means more lines follow.
                if sub == "LS" && msg.params.len() >= 4 && msg.param(2) == Some("*") {
                    return;
                }
                let offered = std::mem::take(&mut self.cap_ls);
                if self.sts_upgrade(&offered, mem) {
                    return;
                }
                self.send_registration();
                let name = |c: &str| c.split('=').next().unwrap_or(c).to_ascii_lowercase();
                let wanted = self.wanted_caps();
                let mut req: Vec<String> = offered
                    .iter()
                    .map(|c| name(c))
                    .filter(|c| wanted.contains(c) && !self.has_cap(c))
                    .collect();
                req.dedup();
                let sasl_offered = offered.iter().any(|c| name(c) == "sasl");
                let net = &self.params.network;
                let cleartext = !self.params.server().tls
                    && net.sasl == SaslMechanism::Plain
                    && !net.allow_plaintext_sasl;
                if cleartext {
                    // Never ask for sasl over plaintext, even via ircv3_caps.
                    req.retain(|c| c != "sasl");
                } else if req.iter().any(|c| c == "sasl") {
                    self.sasl_requested = true;
                }
                if want_sasl && cleartext {
                    // Any subcommand (LS, NEW…): never over plaintext.
                    if sub == "LS" {
                        self.events.push(AppEvent::Sasl {
                            ok: false,
                            message:
                                "not sending the SASL password over an unencrypted connection \
                                      (use TLS, or set allow_plaintext_sasl for this network)"
                                    .into(),
                        });
                    }
                } else if want_sasl && !self.registered && sasl_offered && !self.has_cap("sasl") {
                    req.push("sasl".into());
                    self.sasl_requested = true;
                } else if want_sasl && sub == "LS" && !sasl_offered {
                    self.events.push(AppEvent::Sasl {
                        ok: false,
                        message: "server does not offer SASL".into(),
                    });
                }
                for line in pack(&req, " ", LINE_BUDGET) {
                    self.out_now.push(format!("CAP REQ :{line}"));
                    self.pending_req += 1;
                }
                if sub == "LS" {
                    self.maybe_end_cap();
                }
            }
            "ACK" => {
                self.pending_req = self.pending_req.saturating_sub(1);
                let mut start_sasl = false;
                for c in list.split_whitespace() {
                    let c = c.trim_start_matches(['~', '=']);
                    if let Some(off) = c.strip_prefix('-') {
                        self.caps.retain(|x| !x.eq_ignore_ascii_case(off));
                        continue;
                    }
                    if !self.has_cap(c) {
                        self.caps.push(c.to_string());
                    }
                    if c.eq_ignore_ascii_case("sasl")
                        && want_sasl
                        && self.sasl_requested
                        && !self.registered
                    {
                        start_sasl = true;
                    }
                }
                // Second guard: SASL PLAIN never starts on plaintext.
                let net = &self.params.network;
                if start_sasl
                    && !self.params.server().tls
                    && net.sasl == SaslMechanism::Plain
                    && !net.allow_plaintext_sasl
                {
                    start_sasl = false;
                }
                if start_sasl {
                    self.sasl_busy = true;
                    let mech = match self.params.network.sasl {
                        SaslMechanism::External => "EXTERNAL",
                        _ => "PLAIN",
                    };
                    self.out_now.push(format!("AUTHENTICATE {mech}"));
                }
                if self.registered {
                    self.events.push(AppEvent::Caps(self.caps.clone()));
                } else {
                    self.maybe_end_cap();
                }
            }
            "NAK" => {
                self.pending_req = self.pending_req.saturating_sub(1);
                // A request is all-or-nothing: one cap the server won't
                // give must not cost the others. Ask for them one by one.
                let caps: Vec<&str> = list.split_whitespace().collect();
                if caps.len() > 1 {
                    for c in caps {
                        self.out_now.push(format!("CAP REQ :{c}"));
                        self.pending_req += 1;
                    }
                    return;
                }
                if caps.first().is_some_and(|c| c.eq_ignore_ascii_case("sasl")) {
                    self.sasl_requested = false;
                }
                self.maybe_end_cap();
            }
            "DEL" => {
                let gone: Vec<&str> = list.split_whitespace().collect();
                self.caps
                    .retain(|c| !gone.iter().any(|g| g.eq_ignore_ascii_case(c)));
                if self.registered {
                    self.events.push(AppEvent::Caps(self.caps.clone()));
                }
            }
            _ => {}
        }
    }

    /// STS: a plaintext server advertising a TLS port → reconnect with TLS.
    /// STS (IRCv3): on plaintext, an advertised port means "reconnect with
    /// TLS" — for this session only, since a plaintext advertisement can be
    /// forged. Once a TLS connection advertises a policy (`duration`), the
    /// upgrade is persisted with [`AppEvent::StsUpgrade`].
    fn sts_upgrade(&mut self, offered: &[String], mem: &mut Memory) -> bool {
        let srv = self.params.server();
        if !self.params.network.sts {
            return false;
        }
        if srv.tls {
            let policy = offered.iter().find_map(|c| sts_duration(c));
            if self.sts_upgraded && policy.is_some_and(|d| d > 0) {
                self.sts_upgraded = false;
                mem.sts_upgraded = false;
                self.events.push(AppEvent::StsUpgrade {
                    network: self.params.network.name.clone(),
                    host: srv.host.clone(),
                    port: srv.port,
                });
            }
            return false;
        }
        let Some(port) = offered.iter().find_map(|c| sts_port(c)) else {
            return false;
        };
        self.events.push(AppEvent::ServerText(format!(
            "STS: {} asks for TLS — reconnecting on port {port}",
            srv.host
        )));
        self.out_now.push("QUIT :STS upgrade".into());
        mem.sts_upgraded = true;
        let mut p = self.params.clone();
        let i = p.server_index % p.network.servers.len().max(1);
        if let Some(s) = p.network.servers.get_mut(i) {
            s.tls = true;
            s.port = port;
        }
        self.end = Some(Ended::Switch(Box::new(p)));
        true
    }

    fn authenticate(&mut self) {
        let net = &self.params.network;
        if net.sasl != SaslMechanism::Plain {
            self.out_now.push("AUTHENTICATE +".into());
            return;
        }
        let account = if net.sasl_account.is_empty() {
            &self.params.nick
        } else {
            &net.sasl_account
        };
        let pw = net.sasl_password.clone().unwrap_or_default();
        let payload = base64(format!("{account}\0{account}\0{pw}").as_bytes());
        // AUTHENTICATE payloads are chunked at 400 bytes; an exact multiple
        // ends with an empty "+".
        for chunk in payload.as_bytes().chunks(400) {
            self.out_now.push(format!(
                "AUTHENTICATE {}",
                std::str::from_utf8(chunk).unwrap_or("")
            ));
        }
        if payload.len() % 400 == 0 {
            self.out_now.push("AUTHENTICATE +".into());
        }
    }

    fn sasl_done(&mut self) {
        self.sasl_busy = false;
        self.maybe_end_cap();
    }

    fn maybe_end_cap(&mut self) {
        if self.pending_req == 0 && !self.sasl_busy {
            self.end_cap();
        }
    }

    fn end_cap(&mut self) {
        if self.cap_open {
            self.cap_open = false;
            self.out_now.push("CAP END".into());
        }
    }

    /// Our nick is taken/invalid during registration: try the next one.
    fn next_nick(&mut self) {
        let tried = self.nick.clone();
        let alts = &self.params.alt_nicks;
        while self.alt_index < alts.len() && alts[self.alt_index].trim().is_empty() {
            self.alt_index += 1;
        }
        let next = if let Some(n) = alts.get(self.alt_index) {
            self.alt_index += 1;
            n.trim().to_string()
        } else {
            self.nick_tries += 1;
            if self.nick_tries > 8 {
                self.end = Some(Ended::Lost(format!(
                    "no usable nick (last tried {tried}) — set another nick or alternatives"
                )));
                return;
            }
            fallback_nick(&self.params.nick, self.nick_tries)
        };
        self.nick = next.clone();
        self.out_now.push(format!("NICK {next}"));
        self.events.push(AppEvent::NickInUse { tried, next });
    }

    // ---- Batches & delivery ---------------------------------------------

    fn on_batch(&mut self, msg: &IrcMessage) {
        let Some(id) = msg.param(0) else { return };
        if let Some(id) = id.strip_prefix('+') {
            let parent_replay = self.in_replay(msg);
            let kind = msg.param(1).unwrap_or("").to_ascii_lowercase();
            let replay = parent_replay || kind == "chathistory" || kind == "znc.in/playback";
            if self.batches.len() >= BATCH_CAP {
                self.batches.clear();
            }
            self.batches.insert(
                id.to_string(),
                Batch {
                    kind,
                    params: msg.params.iter().skip(2).cloned().collect(),
                    replay,
                    nicks: Vec::new(),
                },
            );
        } else if let Some(id) = id.strip_prefix('-') {
            if let Some(b) = self.batches.remove(id) {
                if b.kind == "netsplit" && !b.nicks.is_empty() {
                    self.events.push(AppEvent::Netsplit {
                        servers: b.params.join(" "),
                        nicks: b.nicks,
                    });
                }
            }
        }
    }

    fn batch_of(&self, msg: &IrcMessage) -> Option<&Batch> {
        msg.tag("batch").and_then(|id| self.batches.get(id))
    }

    fn in_replay(&self, msg: &IrcMessage) -> bool {
        self.batch_of(msg).is_some_and(|b| b.replay)
    }

    fn deliver(&mut self, msg: &IrcMessage, ev: AppEvent, mem: &mut Memory) {
        let time_ms = msg
            .tag("time")
            .and_then(super::message::parse_server_time_ms);
        let message_target = match &ev {
            AppEvent::Privmsg { target, .. } | AppEvent::Notice { target, .. } => {
                Some(target.clone())
            }
            _ => None,
        };
        if let Some(target) = &message_target {
            if let Some(chan) = self.isupport.target_channel(target) {
                let ms = time_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                let e = mem
                    .last_seen
                    .entry(self.isupport.casefold(chan))
                    .or_insert(ms);
                *e = (*e).max(ms);
            }
        }

        // Netsplit batch: collect the quits into one event.
        if let (AppEvent::Quit { who, .. }, Some(id)) = (&ev, msg.tag("batch")) {
            if let Some(b) = self.batches.get_mut(id).filter(|b| b.kind == "netsplit") {
                b.nicks.push(who.clone());
                return;
            }
        }

        let replay = self.in_replay(msg);
        if replay && message_target.is_none() {
            // Only messages are replayed; history joins/parts would corrupt
            // the member lists.
            return;
        }
        let now_s = chrono::Utc::now().timestamp() - self.clock_skew;
        let ts = time_ms.map(|ms| ms.div_euclid(1000));
        let old = ts.is_some_and(|t| now_s - t > PLAYBACK_AGE_SECS);
        if replay || (old && message_target.is_some()) {
            self.events.push(AppEvent::Replay {
                ts: ts.unwrap_or(now_s),
                ev: Box::new(ev),
            });
            return;
        }

        // echo-message: drop the echo of what this client just sent (the UI
        // printed it already); echoes of other clients' messages pass.
        if let AppEvent::Privmsg {
            from, target, text, ..
        }
        | AppEvent::Notice {
            from, target, text, ..
        } = &ev
        {
            if self.has_cap("echo-message") && self.is_me(from) && self.take_echo(target, text) {
                return;
            }
        }

        let extra = match (&ev, msg.command.as_str()) {
            // extended-join: "JOIN #chan account :realname".
            (AppEvent::Join { who, .. }, "JOIN") if msg.params.len() >= 3 => {
                let acc = msg.param(1).unwrap_or("*");
                (acc != "*").then(|| AppEvent::UserState {
                    nick: who.clone(),
                    userhost: None,
                    away: None,
                    account: Some(acc.to_string()),
                })
            }
            _ => None,
        };
        self.events.push(ev);
        self.events.extend(extra);
    }

    /// Map an inbound message to the AppEvent the UI sees.
    fn translate(&self, msg: &IrcMessage) -> Option<AppEvent> {
        let nick = msg.source_nick().unwrap_or("").to_string();
        let p = |i: usize| msg.param(i).unwrap_or("").to_string();
        let opt = |i: usize| msg.param(i).map(String::from);
        let mask = || msg.prefix.clone().unwrap_or_default();
        Some(match msg.command.as_str() {
            "PRIVMSG" => AppEvent::Privmsg {
                from: nick,
                mask: mask(),
                target: p(0),
                text: p(1),
            },
            "NOTICE" => AppEvent::Notice {
                from: nick,
                mask: mask(),
                target: p(0),
                text: p(1),
            },
            "JOIN" => AppEvent::Join {
                who: nick,
                channel: p(0),
                mask: mask(),
            },
            "PART" => AppEvent::Part {
                who: nick,
                channel: p(0),
                reason: opt(1),
            },
            "QUIT" => AppEvent::Quit {
                who: nick,
                reason: opt(0),
            },
            "NICK" => AppEvent::NickChange {
                old: nick,
                new: p(0),
            },
            "ACCOUNT" => AppEvent::UserState {
                nick,
                userhost: None,
                away: None,
                account: Some(if p(0) == "*" { String::new() } else { p(0) }),
            },
            "CHGHOST" => AppEvent::UserState {
                nick,
                userhost: Some(format!("{}@{}", p(0), p(1))),
                away: None,
                account: None,
            },
            "SETNAME" | "TAGMSG" => return None,
            "AWAY" => AppEvent::Away {
                who: nick,
                message: opt(0),
            },
            "INVITE" => {
                let (target, channel) = (p(0), msg.last_param().unwrap_or("").to_string());
                // invite-notify also tells us about invites of others.
                if msg.params.len() >= 2 && !self.is_me(&target) {
                    AppEvent::ServerText(format!("{nick} invited {target} to {channel}"))
                } else {
                    AppEvent::Invite {
                        from: nick,
                        channel,
                    }
                }
            }
            "KICK" => AppEvent::Kick {
                channel: p(0),
                who: p(1),
                by: nick,
                reason: opt(2),
            },
            "MODE" => AppEvent::Mode {
                target: p(0),
                by: if nick.is_empty() { mask() } else { nick },
                modes: msg.params_from(1),
            },
            "TOPIC" => AppEvent::Topic {
                channel: p(0),
                topic: p(1),
                by: Some(if nick.is_empty() { mask() } else { nick }),
            },
            "332" => AppEvent::Topic {
                channel: p(1),
                topic: p(2),
                by: None,
            },
            "WALLOPS" => {
                let from = if nick.is_empty() { mask() } else { nick };
                AppEvent::ServerText(format!("!{from}! {}", msg.last_param().unwrap_or("")))
            }
            "353" => {
                // "<me> <symbol> <chan> :names" (symbol missing on some servers).
                let n = msg.params.len();
                AppEvent::Names {
                    channel: msg
                        .params
                        .get(n.saturating_sub(2))
                        .cloned()
                        .unwrap_or_default(),
                    // userhost-in-names sends nick!user@host; keep just the
                    // (prefixed) nick. A PREFIX symbol may be '!' itself.
                    names: msg
                        .last_param()
                        .unwrap_or("")
                        .split_whitespace()
                        .map(|n| {
                            let (pfx, rest) = self.isupport.split_prefixes(n);
                            format!("{pfx}{}", rest.split('!').next().unwrap_or(rest))
                        })
                        .collect(),
                }
            }
            "001" => AppEvent::Registered {
                server: self.params.server().host,
                nick: p(0),
            },
            other => match other.parse::<u16>() {
                Ok(code) => AppEvent::Numeric {
                    code,
                    text: msg.params_from(1),
                },
                Err(_) => AppEvent::ServerText(render_raw(msg)),
            },
        })
    }

    // ---- Notify list (MONITOR / ISON) -----------------------------------

    fn start_notify(&mut self) {
        if self.notify.is_empty() {
            return;
        }
        match self.isupport.monitor {
            Some(limit) => {
                let n = self.notify.len();
                let take = if limit == 0 { n } else { limit.min(n) };
                if take < n {
                    self.events.push(AppEvent::Error(format!(
                        "Notify list: the server watches at most {limit} nicks; {} ignored",
                        n - take
                    )));
                }
                for l in pack(&self.notify[..take], ",", LINE_BUDGET) {
                    self.out_background.push(format!("MONITOR + {l}"));
                }
            }
            None => self.send_ison(Instant::now()),
        }
    }

    fn send_ison(&mut self, now: Instant) {
        self.last_ison = Some(now);
        // One line is plenty for a notify list (servers cap replies anyway).
        if let Some(line) = pack(&self.notify, " ", LINE_BUDGET).into_iter().next() {
            self.out_background.push(format!("ISON {line}"));
            self.ison_pending += 1;
        }
    }

    fn on_ison_reply(&mut self, reply: &str) {
        let online: HashMap<String, String> = reply
            .split_whitespace()
            .map(|n| (self.fold(n), n.to_string()))
            .collect();
        let prev = self.ison_online.take();
        for n in self.notify.clone() {
            let k = self.fold(&n);
            let now_on = online.contains_key(&k);
            if prev.as_ref().is_none_or(|p| p.contains(&k) != now_on) {
                self.events.push(AppEvent::Monitor {
                    nick: online.get(&k).cloned().unwrap_or(n),
                    online: now_on,
                });
            }
        }
        self.ison_online = Some(online.into_keys().collect());
    }

    fn change_notify(&mut self, mem: &mut Memory, add: Vec<String>, remove: Vec<String>) {
        let mut list = self.notify.clone();
        let add: Vec<String> = add
            .into_iter()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty() && !list.iter().any(|o| self.fold(o) == self.fold(n)))
            .collect();
        let remove: Vec<String> = remove
            .into_iter()
            .map(|n| n.trim().to_string())
            .filter(|n| list.iter().any(|o| self.fold(o) == self.fold(n)))
            .collect();
        list.extend(add.iter().cloned());
        list.retain(|o| !remove.iter().any(|r| self.fold(r) == self.fold(o)));
        self.notify = list.clone();
        mem.notify = Some(list);
        if !self.ready_done {
            return;
        }
        if self.isupport.monitor.is_some() {
            for l in pack(&remove, ",", LINE_BUDGET) {
                self.out_queue.push(format!("MONITOR - {l}"));
            }
            for l in pack(&add, ",", LINE_BUDGET) {
                self.out_queue.push(format!("MONITOR + {l}"));
            }
        } else {
            if let Some(set) = &mut self.ison_online {
                for r in &remove {
                    set.remove(&self.isupport.casefold(r));
                }
            }
            if !add.is_empty() {
                self.send_ison(Instant::now());
            }
        }
        for r in remove {
            self.events.push(AppEvent::Monitor {
                nick: r,
                online: false,
            });
        }
    }
}

/// Trimmed, non-empty nicks without (ASCII case-insensitive) duplicates.
fn dedupe_nicks(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in list.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(n)) {
            out.push(n.to_string());
        }
    }
    out
}

/// The `duration=` of an STS capability value, in seconds.
fn sts_duration(cap: &str) -> Option<u64> {
    cap.strip_prefix("sts=")?
        .split(',')
        .find_map(|kv| kv.strip_prefix("duration="))
        .and_then(|d| d.parse().ok())
}

/// Parse an STS capability value (`sts=port=6697,duration=…`) into its port.
fn sts_port(cap: &str) -> Option<u16> {
    let value = cap.strip_prefix("sts=")?;
    value
        .split(',')
        .find_map(|kv| kv.strip_prefix("port="))
        .and_then(|p| p.parse().ok())
}

/// A fallback nick for attempt `n` (1-based) once the alternatives ran out:
/// `nick_`, then the nick shortened to fit 9 chars plus digits.
fn fallback_nick(nick: &str, n: u32) -> String {
    if n == 1 {
        return format!("{nick}_");
    }
    let base: String = nick.chars().take(6).collect();
    let salt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{base}{:03}", (salt / 1000 + n * 37) % 1000)
}

/// Split an autojoin entry ("#a,#b key1" or "#chan key") into channels
/// with their keys.
fn parse_join(entry: &str) -> Vec<(String, Option<String>)> {
    let mut words = entry.split_whitespace();
    let chans = words.next().unwrap_or("");
    let keys: Vec<&str> = words
        .next()
        .map(|k| k.split(',').collect())
        .unwrap_or_default();
    chans
        .split(',')
        .filter(|c| !c.is_empty())
        .enumerate()
        .map(|(i, c)| {
            (
                c.to_string(),
                keys.get(i).filter(|k| !k.is_empty()).map(|k| k.to_string()),
            )
        })
        .collect()
}

/// Remember channel keys from an outgoing JOIN line so rejoins can use them.
fn remember_join_keys(isup: &Isupport, line: &str, mem: &mut Memory) {
    let Some(rest) = line
        .get(..5)
        .filter(|v| v.eq_ignore_ascii_case("JOIN "))
        .map(|_| &line[5..])
    else {
        return;
    };
    for (c, k) in parse_join(rest) {
        if let Some(k) = k {
            mem.keys.insert(isup.casefold(&c), k);
        }
    }
}

/// Pack items into `sep`-joined groups of at most `budget` bytes.
fn pack(items: &[String], sep: &str, budget: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for it in items {
        if !cur.is_empty() && cur.len() + sep.len() + it.len() > budget {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str(sep);
        }
        cur.push_str(it);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Combine channels into as few JOIN lines as fit (keyed channels first, as
/// keys pair up positionally), honouring the server's JOIN target limit.
fn join_lines(chans: &[(String, Option<String>)], max_targets: usize) -> Vec<String> {
    let mut sorted: Vec<&(String, Option<String>)> = chans.iter().collect();
    sorted.sort_by_key(|(_, k)| k.is_none());
    let max = if max_targets == 0 {
        usize::MAX
    } else {
        max_targets
    };
    let mut out = Vec::new();
    let (mut names, mut keys): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    let flush = |names: &mut Vec<&str>, keys: &mut Vec<&str>, out: &mut Vec<String>| {
        if names.is_empty() {
            return;
        }
        let mut l = format!("JOIN {}", names.join(","));
        if !keys.is_empty() {
            l.push(' ');
            l.push_str(&keys.join(","));
        }
        out.push(l);
        names.clear();
        keys.clear();
    };
    for (c, k) in sorted {
        let len = 5 + names
            .iter()
            .chain(keys.iter())
            .map(|s| s.len() + 1)
            .sum::<usize>();
        let add = c.len() + 1 + k.as_ref().map_or(0, |k| k.len() + 1);
        if !names.is_empty() && (len + add > LINE_BUDGET || names.len() >= max) {
            flush(&mut names, &mut keys, &mut out);
        }
        names.push(c);
        if let Some(k) = k {
            keys.push(k);
        }
    }
    flush(&mut names, &mut keys, &mut out);
    out
}

/// PRIVMSG/NOTICE lines for `text` (split on newlines and to fit the 512-byte
/// limit), each with the text it carries (for echo matching).
pub fn message_lines(verb: &str, target: &str, text: &str, codec: &Codec) -> Vec<(String, String)> {
    // ":nick!user@host " can be up to ~100 bytes when relayed.
    const RELAY_PREFIX: usize = 100;
    let pieces = |body: &str, wrap: (&str, &str)| -> Vec<(String, String)> {
        let overhead = verb.len() + 1 + target.len() + 2 + wrap.0.len() + wrap.1.len();
        let budget = 510usize.saturating_sub(RELAY_PREFIX + overhead);
        split_text(body, budget, codec)
            .into_iter()
            .map(|t| {
                let body = format!("{}{t}{}", wrap.0, wrap.1);
                (format!("{verb} {target} :{body}"), body)
            })
            .collect()
    };
    if let Some(action) = text
        .strip_prefix("\x01ACTION ")
        .and_then(|t| t.strip_suffix('\x01'))
    {
        return action
            .split(['\r', '\n'])
            .filter(|l| !l.is_empty())
            .flat_map(|l| pieces(l, ("\x01ACTION ", "\x01")))
            .collect();
    }
    if text.starts_with('\x01') {
        let t: String = text.chars().filter(|c| *c != '\r' && *c != '\n').collect();
        return vec![(format!("{verb} {target} :{t}"), t)];
    }
    text.split(['\r', '\n'])
        .filter(|l| !l.is_empty())
        .flat_map(|l| pieces(l, ("", "")))
        .collect()
}

fn render_raw(msg: &IrcMessage) -> String {
    let mut s = String::new();
    if let Some(p) = &msg.prefix {
        s.push(':');
        s.push_str(p);
        s.push(' ');
    }
    s.push_str(&msg.command);
    let n = msg.params.len();
    for (i, p) in msg.params.iter().enumerate() {
        s.push(' ');
        if i + 1 == n && (p.is_empty() || p.contains(' ') || p.starts_with(':')) {
            s.push(':');
        }
        s.push_str(p);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Network};

    fn session(net: Network) -> (Session, Memory) {
        let cfg = Config::default();
        let mut p = ConnectParams::new(&cfg, &net);
        p.nick = "me".into();
        p.alt_nicks = vec!["me2".into()];
        let m = Memory::default();
        (Session::new(p, &m), m)
    }

    fn feed(s: &mut Session, m: &mut Memory, lines: &[&str]) {
        for l in lines {
            s.on_message(&IrcMessage::parse(l).expect(l), m);
        }
    }

    fn registered(net: Network, caps: &str) -> (Session, Memory) {
        let (mut s, mut m) = session(net);
        s.start();
        feed(
            &mut s,
            &mut m,
            &[
                &format!(":srv CAP * LS :{caps}"),
                &format!(":srv CAP me ACK :{caps}"),
                ":srv 001 me :Welcome",
                ":srv 005 me PREFIX=(ov)@+ CHANTYPES=# MONITOR=100 WHOX :are supported",
                ":srv 376 me :End of MOTD",
            ],
        );
        s.out_now.clear();
        s.out_queue.clear();
        s.out_background.clear();
        s.events.clear();
        (s, m)
    }

    #[test]
    fn cap_negotiation_with_sasl() {
        let net = Network {
            sasl: SaslMechanism::Plain,
            sasl_account: "acc".into(),
            sasl_password: Some("pw".into()),
            ircv3_caps: vec!["away-notify".into(), "-echo-message".into()],
            ..Network::default()
        };
        let (mut s, mut m) = session(net);
        s.start();
        assert_eq!(s.out_now[0], "CAP LS 302");
        s.out_now.clear();
        feed(
            &mut s,
            &mut m,
            &[":srv CAP * LS * :away-notify sasl=PLAIN,EXTERNAL echo-message"],
        );
        assert!(s.out_now.is_empty(), "waits for the last LS line");
        feed(&mut s, &mut m, &[":srv CAP * LS :batch server-time"]);
        assert_eq!(
            s.out_now,
            vec!["CAP REQ :away-notify batch server-time sasl"]
        );
        s.out_now.clear();
        feed(
            &mut s,
            &mut m,
            &[":srv CAP me ACK :away-notify batch server-time sasl"],
        );
        assert_eq!(s.out_now, vec!["AUTHENTICATE PLAIN"]);
        s.out_now.clear();
        feed(&mut s, &mut m, &["AUTHENTICATE +"]);
        assert_eq!(
            s.out_now,
            vec![format!("AUTHENTICATE {}", base64(b"acc\0acc\0pw"))]
        );
        s.out_now.clear();
        feed(&mut s, &mut m, &[":srv 903 me :SASL successful"]);
        assert_eq!(s.out_now, vec!["CAP END"]);
        assert!(s.has_cap("away-notify") && !s.has_cap("echo-message"));
        feed(&mut s, &mut m, &[":srv CAP me ACK :-away-notify"]);
        assert!(!s.has_cap("away-notify"));
    }

    #[test]
    fn cap_new_sasl_on_plaintext_never_sends_the_password() {
        let mut net = Network {
            sasl: SaslMechanism::Plain,
            sasl_password: Some("hunter2".into()),
            sts: false,
            ..Network::default()
        };
        net.servers[0].tls = false;
        let (mut s, mut m) = session(net);
        s.start();
        feed(
            &mut s,
            &mut m,
            &[
                ":srv CAP * LS :server-time",
                ":srv CAP * NEW :sasl",
                ":srv CAP * ACK :sasl",
                "AUTHENTICATE +",
            ],
        );
        let all: Vec<String> = s
            .out_now
            .iter()
            .chain(s.out_queue.iter())
            .chain(s.out_background.iter())
            .cloned()
            .collect();
        assert!(
            all.iter()
                .all(|l| !l.starts_with("AUTHENTICATE") && !l.contains("sasl")),
            "{all:?}"
        );
    }

    #[test]
    fn plaintext_waits_refuses_sasl_and_upgrades_sts() {
        let mut net = Network {
            sasl: SaslMechanism::Plain,
            sasl_password: Some("pw".into()),
            ..Network::default()
        };
        net.servers[0].tls = false;
        net.servers[0].password = Some("serverpw".into());
        let (mut s, mut m) = session(net.clone());
        s.start();
        assert_eq!(
            s.out_now,
            vec!["CAP LS 302"],
            "nothing secret before CAP LS"
        );
        feed(&mut s, &mut m, &[":srv CAP * LS :sasl sts=port=6697"]);
        assert!(s.out_now.iter().all(|l| !l.starts_with("PASS")));
        assert!(
            matches!(s.end, Some(Ended::Switch(ref p)) if p.server().tls && p.server().port == 6697)
        );
        assert!(m.sts_upgraded);
        assert!(!s
            .events
            .iter()
            .any(|e| matches!(e, AppEvent::StsUpgrade { .. })));
        // The TLS connection that confirms the policy persists it.
        let Some(Ended::Switch(p)) = s.end.take() else {
            unreachable!()
        };
        let mut t = Session::new(*p, &m);
        t.start();
        feed(&mut t, &mut m, &[":srv CAP * LS :sts=duration=86400"]);
        assert!(t
            .events
            .iter()
            .any(|e| matches!(e, AppEvent::StsUpgrade { port: 6697, .. })));
        // Without STS: registration goes out, SASL PLAIN is refused.
        net.sts = false;
        let (mut s, mut m) = session(net);
        s.start();
        feed(&mut s, &mut m, &[":srv CAP * LS :sasl", "AUTHENTICATE +"]);
        assert!(s.out_now.contains(&"PASS serverpw".to_string()));
        assert!(!s
            .out_now
            .iter()
            .any(|l| l.starts_with("AUTHENTICATE") || l.contains("sasl")));
        assert!(matches!(&s.events[0], AppEvent::Sasl { ok: false, .. }));
    }

    #[test]
    fn ctcp_replies_are_rate_limited() {
        let (mut s, mut m) = registered(Network::default(), "");
        let c = Codec::new("UTF-8", "");
        for _ in 0..10 {
            s.on_command(
                ClientCommand::Notice {
                    target: "x".into(),
                    text: "\x01VERSION zchat\x01".into(),
                },
                &c,
                &mut m,
            );
        }
        assert_eq!(s.out_queue.len(), CTCP_REPLIES);
        assert!(s.out_background.is_empty());
    }

    #[test]
    fn nick_fallback_terminates() {
        let (mut s, mut m) = session(Network::default());
        for _ in 0..20 {
            if s.end.is_some() {
                break;
            }
            feed(
                &mut s,
                &mut m,
                &[":srv 433 * x :Nickname is already in use"],
            );
        }
        assert!(matches!(s.end, Some(Ended::Lost(_))));
        assert!(s.out_now.contains(&"NICK me2".to_string()));
        assert!(s.out_now.contains(&"NICK me_".to_string()));
        assert!(s
            .out_now
            .iter()
            .filter(|l| l.starts_with("NICK"))
            .all(|l| l.len() <= 5 + 9));
    }

    #[test]
    fn autojoin_and_rejoin() {
        let net = Network {
            autojoin: vec!["#a".into(), "#k secret".into(), "#b,#c".into()],
            ..Network::default()
        };
        let (mut s, mut m) = registered(net.clone(), "");
        s.on_ready(&mut m);
        assert_eq!(s.out_queue, vec!["JOIN #k,#a,#b,#c secret"]);
        feed(
            &mut s,
            &mut m,
            &[":me!u@h JOIN #k", ":me!u@h JOIN #extra", ":me!u@h PART #a"],
        );
        // Reconnect: rejoins what we were in, not what we parted.
        let mut s2 = Session::new(s.params.clone(), &m);
        s2.on_ready(&mut m);
        assert_eq!(s2.out_queue, vec!["JOIN #k,#b,#c,#extra secret"]);
        assert_eq!(
            join_lines(&[("#a".into(), None), ("#b".into(), None)], 1).len(),
            2
        );
    }

    #[test]
    fn echo_message_dedupes_own_lines() {
        let (mut s, mut m) = registered(Network::default(), "echo-message");
        let c = Codec::new("UTF-8", "");
        s.on_command(
            ClientCommand::Privmsg {
                target: "#Chan".into(),
                text: "hi\nthere".into(),
            },
            &c,
            &mut m,
        );
        assert_eq!(
            s.out_queue,
            vec!["PRIVMSG #Chan :hi", "PRIVMSG #Chan :there"]
        );
        feed(
            &mut s,
            &mut m,
            &[
                ":me!u@h PRIVMSG #chan :hi",
                ":me!u@h PRIVMSG #chan :from my phone",
                ":me!u@h PRIVMSG #chan :there",
            ],
        );
        assert_eq!(s.events.len(), 1);
        assert!(matches!(&s.events[0], AppEvent::Privmsg { text, .. } if text == "from my phone"));
    }

    fn ns_net(name: &str) -> Network {
        Network {
            name: name.into(),
            nickserv_password: Some("pw".into()),
            ..Network::default()
        }
    }

    fn sent(s: &Session) -> Vec<String> {
        s.out_now.iter().chain(&s.out_queue).cloned().collect()
    }

    #[test]
    fn nickserv_identify_after_registering_goes_to_the_full_dalnet_address() {
        let (mut s, mut m) = session(ns_net("DALnet"));
        s.start();
        feed(&mut s, &mut m, &[":srv CAP * LS :", ":srv 001 me :Welcome"]);
        assert!(
            sent(&s).contains(&"PRIVMSG NickServ@services.dal.net :IDENTIFY me pw".to_string()),
            "{:?}",
            sent(&s)
        );
    }

    #[test]
    fn nickserv_identify_when_asked_once_and_only_by_nickserv() {
        let (mut s, mut m) = registered(ns_net("Libera"), "");
        s.ns_last_identify = None;
        let ask = ":NickServ!s@services. NOTICE me :This nickname is registered and protected.";
        feed(
            &mut s,
            &mut m,
            &[":NickSenv!x@y NOTICE me :This nickname is registered and protected."],
        );
        assert!(sent(&s).is_empty(), "{:?}", sent(&s));
        feed(&mut s, &mut m, &[ask, ask]);
        assert_eq!(sent(&s), vec!["PRIVMSG NickServ :IDENTIFY me pw"]);
        // Accepted, then services restart (or split) and ask again: within
        // 20 s of the last IDENTIFY nothing is sent, after that it is.
        s.out_queue.clear();
        feed(
            &mut s,
            &mut m,
            &[
                ":NickServ!s@services. NOTICE me :Password accepted - you are now recognized.",
                ask,
            ],
        );
        assert!(sent(&s).is_empty(), "{:?}", sent(&s));
        s.ns_last_identify = Some(Instant::now() - NS_IDENTIFY_GAP - Duration::from_secs(1));
        feed(&mut s, &mut m, &[ask]);
        assert_eq!(sent(&s), vec!["PRIVMSG NickServ :IDENTIFY me pw"]);
        // The notice still reaches the UI.
        assert!(s
            .events
            .iter()
            .any(|e| matches!(e, AppEvent::Notice { .. })));
    }

    #[test]
    fn nickserv_without_password_does_nothing() {
        let (mut s, mut m) = registered(Network::default(), "");
        feed(
            &mut s,
            &mut m,
            &[":NickServ!s@services. NOTICE me :This nickname is registered and protected."],
        );
        assert!(sent(&s).is_empty());
    }

    #[test]
    fn nickserv_reclaims_the_nick_then_identifies() {
        let (mut s, mut m) = session(ns_net("Libera"));
        s.start();
        feed(
            &mut s,
            &mut m,
            &[
                ":srv CAP * LS :",
                ":srv 433 * me :Nickname is already in use",
                ":srv 001 me2 :Welcome",
            ],
        );
        assert!(
            sent(&s).contains(&"PRIVMSG NickServ :GHOST me pw".to_string()),
            "{:?}",
            sent(&s)
        );
        s.out_now.clear();
        s.out_queue.clear();
        feed(
            &mut s,
            &mut m,
            &[":NickServ!s@services. NOTICE me2 :Ghost with your nick has been killed."],
        );
        assert_eq!(sent(&s), vec!["NICK me"]);
        s.out_queue.clear();
        feed(&mut s, &mut m, &[":me2!u@h NICK :me"]);
        assert_eq!(sent(&s), vec!["PRIVMSG NickServ :IDENTIFY me pw"]);
    }

    #[test]
    fn nickserv_reclaim_falls_back_to_nick_after_a_wait() {
        let (mut s, mut m) = session(ns_net("Libera"));
        s.start();
        feed(
            &mut s,
            &mut m,
            &[
                ":srv CAP * LS :",
                ":srv 433 * me :Nickname is already in use",
                ":srv 001 me2 :Welcome",
            ],
        );
        s.out_queue.clear();
        s.on_tick(Instant::now() + NS_RECLAIM_WAIT + Duration::from_millis(10));
        assert!(
            s.out_queue.contains(&"NICK me".to_string()),
            "{:?}",
            s.out_queue
        );
    }

    #[test]
    fn echo_of_a_raw_message_is_not_shown() {
        let (mut s, mut m) = registered(Network::default(), "echo-message");
        let c = Codec::new("UTF-8", "");
        s.on_command(
            ClientCommand::Raw("PRIVMSG NickServ@services.dal.net :IDENTIFY me secret".into()),
            &c,
            &mut m,
        );
        assert_eq!(
            s.out_queue,
            vec!["PRIVMSG NickServ@services.dal.net :IDENTIFY me secret"]
        );
        feed(
            &mut s,
            &mut m,
            &[":me!u@h PRIVMSG NickServ@services.dal.net :IDENTIFY me secret"],
        );
        assert!(s.events.is_empty(), "{:?}", s.events);
    }

    #[test]
    fn names_with_userhosts_and_custom_prefixes() {
        let (mut s, mut m) = registered(Network::default(), "userhost-in-names multi-prefix");
        feed(
            &mut s,
            &mut m,
            &[
                ":srv 005 me PREFIX=(Yov)!@+ :are supported",
                ":srv 353 me = #rust :!@yuri!y@h.test +bob!b@h me",
            ],
        );
        let names = s.events.iter().find_map(|e| match e {
            AppEvent::Names { names, .. } => Some(names.clone()),
            _ => None,
        });
        assert_eq!(
            names,
            Some(vec!["!@yuri".to_string(), "+bob".into(), "me".into()])
        );
    }

    #[test]
    fn chathistory_on_join_and_replay() {
        let (mut s, mut m) = registered(
            Network {
                chathistory_lines: 50,
                ..Network::default()
            },
            "batch server-time draft/chathistory away-notify",
        );
        feed(&mut s, &mut m, &[":me!u@h JOIN #rust"]);
        assert_eq!(s.out_background, vec!["CHATHISTORY LATEST #rust * 50"]);
        s.events.clear();
        s.out_background.clear();
        feed(
            &mut s,
            &mut m,
            &[
                ":srv BATCH +h1 chathistory #rust",
                "@batch=h1;time=2020-01-01T00:00:00.000Z :bob!b@h PRIVMSG #rust :old",
                "@batch=h1;time=2020-01-01T00:00:01.000Z :bob!b@h JOIN #rust",
                ":srv BATCH -h1",
                ":srv 353 me = #rust :@me bob",
                ":srv 366 me #rust :End",
            ],
        );
        assert_eq!(s.events.len(), 3, "{:?}", s.events);
        assert!(matches!(
            &s.events[0],
            AppEvent::Replay {
                ts: 1_577_836_800,
                ..
            }
        ));
        assert_eq!(s.out_background, vec!["WHO #rust %tcuhnfa,152"]);
        // WHO replies become UserState and are swallowed.
        s.events.clear();
        feed(
            &mut s,
            &mut m,
            &[
                ":srv 354 me 152 #rust bob host bob G* acct",
                ":srv 315 me #rust :End of WHO",
                ":srv 315 me #other :End of WHO",
            ],
        );
        assert!(
            matches!(&s.events[0], AppEvent::UserState { away: Some(true), account: Some(a), .. } if a == "acct")
        );
        assert!(matches!(&s.events[1], AppEvent::Numeric { code: 315, .. }));
        // Rejoin asks only for what came after the newest line seen.
        s.out_background.clear();
        feed(&mut s, &mut m, &[":me!u@h JOIN #rust"]);
        assert_eq!(
            s.out_background,
            vec!["CHATHISTORY LATEST #rust timestamp=2020-01-01T00:00:00.000Z 50"]
        );
    }

    #[test]
    fn netsplit_batch_is_one_event() {
        let (mut s, mut m) = registered(Network::default(), "batch");
        feed(
            &mut s,
            &mut m,
            &[
                ":srv BATCH +ns netsplit a.example b.example",
                "@batch=ns :x!u@h QUIT :a.example b.example",
                "@batch=ns :y!u@h QUIT :a.example b.example",
                ":srv BATCH -ns",
            ],
        );
        assert!(
            matches!(&s.events[..], [AppEvent::Netsplit { servers, nicks }] if servers == "a.example b.example" && nicks.len() == 2)
        );
    }

    #[test]
    fn monitor_and_lag() {
        let net = Network {
            notify: vec!["alice".into(), "Bob".into(), "alice".into()],
            ..Network::default()
        };
        let (mut s, mut m) = registered(net, "");
        s.on_ready(&mut m);
        assert_eq!(s.out_background, vec!["MONITOR + alice,Bob"]);
        feed(
            &mut s,
            &mut m,
            &[":srv 730 me :alice!a@h", ":srv 731 me :Bob"],
        );
        assert!(matches!(
            &s.events[..],
            [
                AppEvent::Monitor { online: true, .. },
                AppEvent::Monitor { online: false, .. }
            ]
        ));
        s.events.clear();
        s.on_tick(Instant::now());
        let ping = s.out_now.pop().unwrap();
        let token = ping.strip_prefix("PING :").unwrap().to_string();
        feed(&mut s, &mut m, &[&format!(":srv PONG srv :{token}")]);
        assert!(matches!(s.events[..], [AppEvent::Lag { .. }]));
    }

    #[test]
    fn ison_fallback() {
        let net = Network {
            notify: vec!["alice".into(), "bob".into()],
            ..Network::default()
        };
        let (mut s, mut m) = registered(net, "");
        s.isupport.monitor = None;
        s.on_ready(&mut m);
        assert_eq!(s.out_background, vec!["ISON alice bob"]);
        feed(&mut s, &mut m, &[":srv 303 me :Alice"]);
        assert_eq!(s.events.len(), 2);
        s.events.clear();
        // Unchanged: nothing new. A 303 nobody asked for passes through.
        s.ison_pending = 1;
        feed(&mut s, &mut m, &[":srv 303 me :alice", ":srv 303 me :x"]);
        assert!(matches!(
            &s.events[..],
            [AppEvent::Numeric { code: 303, .. }]
        ));
    }

    #[test]
    fn translation_edge_cases() {
        let (mut s, mut m) = registered(Network::default(), "");
        feed(
            &mut s,
            &mut m,
            &[
                ":a!b@c PART :#chan",
                ":a!b@c TOPIC #chan oneword",
                ":a!b@c INVITE other #chan",
                ":a!b@c INVITE me :#chan",
                ":srv FAIL CHATHISTORY INVALID_TARGET #x :No such channel",
                ":srv ERROR :Closing link",
            ],
        );
        assert!(
            matches!(&s.events[0], AppEvent::Part { channel, reason: None, .. } if channel == "#chan")
        );
        assert!(matches!(&s.events[1], AppEvent::Topic { topic, .. } if topic == "oneword"));
        assert!(matches!(&s.events[2], AppEvent::ServerText(_)));
        assert!(matches!(&s.events[3], AppEvent::Invite { channel, .. } if channel == "#chan"));
        assert!(matches!(&s.events[4], AppEvent::Error(_)));
        assert_eq!(s.error.as_deref(), Some("Closing link"));
        // Playback with an old server-time is replayed, not live.
        s.events.clear();
        feed(
            &mut s,
            &mut m,
            &["@time=2001-01-01T00:00:00Z :bob!b@h PRIVMSG me :hey"],
        );
        assert!(matches!(&s.events[..], [AppEvent::Replay { .. }]));
    }

    #[test]
    fn topic_setter_wallops_and_collision() {
        let (mut s, mut m) = registered(Network::default(), "");
        feed(
            &mut s,
            &mut m,
            &[
                ":bob!b@h TOPIC #chan :new topic",
                ":srv 332 me #chan :old topic",
                ":oper!o@h WALLOPS :network maintenance at 10",
                ":irc.srv WALLOPS :server notice",
            ],
        );
        assert!(matches!(&s.events[0],
            AppEvent::Topic { topic, by: Some(by), .. } if topic == "new topic" && by == "bob"));
        assert!(matches!(&s.events[1], AppEvent::Topic { by: None, .. }));
        assert!(
            matches!(&s.events[2], AppEvent::ServerText(t) if t == "!oper! network maintenance at 10")
        );
        assert!(matches!(&s.events[3], AppEvent::ServerText(t) if t == "!irc.srv! server notice"));
        // 436 (nick collision) during registration moves on to the next nick.
        let (mut s, mut m) = session(Network::default());
        s.start();
        feed(&mut s, &mut m, &[":srv 436 * me :Nickname collision KILL"]);
        assert!(s.out_now.contains(&"NICK me2".to_string()));
    }

    #[test]
    fn cap_nak_retries_caps_one_by_one() {
        let (mut s, mut m) = session(Network::default());
        s.start();
        feed(
            &mut s,
            &mut m,
            &[":srv CAP * LS :away-notify server-time multi-prefix"],
        );
        let req: Vec<&String> = s
            .out_now
            .iter()
            .filter(|l| l.starts_with("CAP REQ"))
            .collect();
        assert_eq!(req.len(), 1, "{:?}", s.out_now);
        s.out_now.clear();
        feed(
            &mut s,
            &mut m,
            &[":srv CAP * NAK :away-notify server-time multi-prefix"],
        );
        assert_eq!(
            s.out_now,
            [
                "CAP REQ :away-notify",
                "CAP REQ :server-time",
                "CAP REQ :multi-prefix"
            ]
        );
        s.out_now.clear();
        feed(
            &mut s,
            &mut m,
            &[
                ":srv CAP * ACK :away-notify",
                ":srv CAP * NAK :server-time",
                ":srv CAP * ACK :multi-prefix",
            ],
        );
        // A single rejected cap is given up; negotiation then ends.
        assert_eq!(s.out_now, ["CAP END"]);
        assert!(s.has_cap("away-notify") && s.has_cap("multi-prefix"));
        assert!(!s.has_cap("server-time"));
    }

    #[test]
    fn rejoin_after_kick_waits() {
        let net = Network {
            rejoin_on_kick: true,
            ..Network::default()
        };
        let (mut s, mut m) = registered(net, "");
        feed(&mut s, &mut m, &[":op!o@h KICK #chan me :out"]);
        assert!(s.out_queue.is_empty());
        let now = Instant::now();
        s.on_tick(now);
        assert!(s.out_queue.iter().all(|l| !l.starts_with("JOIN")));
        s.last_rx = now + REJOIN_DELAY;
        s.on_tick(now + REJOIN_DELAY + Duration::from_millis(1));
        assert!(
            s.out_queue.contains(&"JOIN #chan".to_string()),
            "{:?}",
            s.out_queue
        );
        // Only once.
        s.out_queue.clear();
        s.on_tick(now + REJOIN_DELAY * 2);
        assert!(s.out_queue.iter().all(|l| !l.starts_with("JOIN")));
    }

    #[test]
    fn long_messages_are_split_under_the_limit() {
        let c = Codec::new("UTF-8", "");
        let text = "ä".repeat(600);
        let lines = message_lines("PRIVMSG", "#chan", &text, &c);
        assert!(lines.len() > 1);
        for (l, _) in &lines {
            assert!(l.len() + 100 + 2 <= 512, "{}", l.len());
        }
        let action = message_lines("PRIVMSG", "#c", &format!("\x01ACTION {text}\x01"), &c);
        assert!(action
            .iter()
            .all(|(l, _)| l.contains("\x01ACTION ") && l.ends_with('\x01')));
        assert!(message_lines("PRIVMSG", "#c", "\n\n", &c).is_empty());
    }
}
