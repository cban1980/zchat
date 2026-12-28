//! The input line: history, nick completion, plain messages and `/commands`.

use super::window::{
    print, send_to, set_script_context, sys_err, BufKind, Engine, Part, Shared, STATUS,
};
use crate::event::{ClientCommand, NetId};
use adw::prelude::*;

mod buffers;
mod channel;
mod entry;
mod messaging;
mod moderation;
mod network;
pub(in crate::ui) mod oper;
mod scripting;
mod server;
mod settings;

pub(super) use entry::{apply_entry_settings, multiline_safe, wire};
pub(super) use scripting::reload_scripts;

/// Where a command runs: which network, and which buffer of it.
#[derive(Clone, Debug)]
pub(super) struct Ctx {
    pub net: NetId,
    pub buffer: String,
}

/// A built-in command: its names (canonical first, then aliases), its
/// `/help` lines (usage, description) and what it runs.
pub(super) struct Cmd {
    pub names: &'static [&'static str],
    pub help: &'static [(&'static str, &'static str)],
    pub run: fn(&Run),
}

/// One invocation of a built-in command.
pub(super) struct Run<'a> {
    pub state: &'a Shared,
    pub engine: &'a Engine,
    pub ctx: &'a Ctx,
    /// The name it was invoked as (lowercase).
    pub cmd: &'a str,
    pub args: &'a str,
}

/// The built-in command called `name` (lowercase), if any.
pub(super) fn lookup(name: &str) -> Option<&'static Cmd> {
    COMMANDS.iter().find(|c| c.names.contains(&name))
}

/// Every built-in command, in `/help` order.
pub(super) const COMMANDS: &[Cmd] = &[
    Cmd {
        names: &["server", "newserver"],
        help: &[
            (
                "/server <name|host> [port] [-tls] [nick]",
                "connect to a configured network or any host",
            ),
            (
                "/newserver <name|host> [port] [-tls]",
                "open an additional network connection",
            ),
        ],
        run: network::server,
    },
    Cmd {
        names: &["connect"],
        help: &[
            (
                "/connect [network]",
                "connect to a configured network (default if omitted)",
            ),
        ],
        run: network::connect,
    },
    Cmd {
        names: &["networks"],
        help: &[
            (
                "/networks",
                "list configured networks",
            ),
        ],
        run: network::networks,
    },
    Cmd {
        names: &["reconnect"],
        help: &[
            (
                "/reconnect",
                "reconnect to the current network",
            ),
        ],
        run: network::reconnect,
    },
    Cmd {
        names: &["disconnect"],
        help: &[
            (
                "/disconnect",
                "disconnect this network (and cancel auto-reconnect)",
            ),
        ],
        run: network::disconnect,
    },
    Cmd {
        names: &["trustcert"],
        help: &[
            (
                "/trustcert [fingerprint]",
                "pin the last rejected (or given) TLS certificate",
            ),
        ],
        run: network::trustcert,
    },
    Cmd {
        names: &["certfp"],
        help: &[
            (
                "/certfp",
                "show your client certificate's fingerprint (for NickServ CERT ADD)",
            ),
        ],
        run: network::certfp,
    },
    Cmd {
        names: &["join", "j"],
        help: &[
            (
                "/join #chan [key]  (/j)",
                "join a channel",
            ),
        ],
        run: channel::join,
    },
    Cmd {
        names: &["part", "leave"],
        help: &[
            (
                "/part [#chan] [reason]  (/leave)",
                "leave a channel",
            ),
        ],
        run: channel::part,
    },
    Cmd {
        names: &["cycle", "rejoin"],
        help: &[
            (
                "/cycle [#chan]",
                "part and rejoin a channel",
            ),
        ],
        run: channel::cycle,
    },
    Cmd {
        names: &["msg", "privmsg"],
        help: &[
            (
                "/msg <target> <text>",
                "send a message",
            ),
        ],
        run: messaging::msg,
    },
    Cmd {
        names: &["query"],
        help: &[
            (
                "/query <nick> [text]",
                "open a private buffer",
            ),
        ],
        run: messaging::query,
    },
    Cmd {
        names: &["me", "action"],
        help: &[
            (
                "/me <action>",
                "send an action",
            ),
        ],
        run: messaging::me,
    },
    Cmd {
        names: &["notice"],
        help: &[
            (
                "/notice <target> <text>",
                "send a notice",
            ),
        ],
        run: messaging::notice,
    },
    Cmd {
        names: &["ctcp"],
        help: &[
            (
                "/ctcp <nick> <cmd> [args]",
                "send a CTCP request (VERSION, PING, TIME…)",
            ),
        ],
        run: messaging::ctcp,
    },
    Cmd {
        names: &["dcc"],
        help: crate::ui::dcc::HELP,
        run: |r| crate::ui::dcc::command(r.state, r.ctx.net, &r.ctx.buffer, r.args),
    },
    Cmd {
        names: &["nick"],
        help: &[
            (
                "/nick <newnick>",
                "change nickname",
            ),
        ],
        run: messaging::nick,
    },
    Cmd {
        names: &["away"],
        help: &[
            (
                "/away [message]  /back",
                "set or clear away status",
            ),
        ],
        run: messaging::away,
    },
    Cmd {
        names: &["back"],
        help: &[],
        run: messaging::back,
    },
    Cmd {
        names: &["topic"],
        help: &[
            (
                "/topic [#chan] [text]",
                "show or set the topic (of another channel: shown here)",
            ),
        ],
        run: channel::topic,
    },
    Cmd {
        names: &["mode"],
        help: &[
            (
                "/mode [target] <modes>",
                "set channel or user modes",
            ),
        ],
        run: moderation::mode,
    },
    Cmd {
        names: &["umode"],
        help: &[
            (
                "/umode <modes>",
                "set your own user modes",
            ),
        ],
        run: moderation::umode,
    },
    Cmd {
        names: &["op"],
        help: &[
            (
                "/op /deop /voice /devoice /hop /dehop <nicks…>",
                "change member status",
            ),
        ],
        run: moderation::op,
    },
    Cmd {
        names: &["dehop"],
        help: &[],
        run: moderation::dehop,
    },
    Cmd {
        names: &["hop"],
        help: &[],
        run: moderation::hop,
    },
    Cmd {
        names: &["devoice"],
        help: &[],
        run: moderation::devoice,
    },
    Cmd {
        names: &["voice"],
        help: &[],
        run: moderation::voice,
    },
    Cmd {
        names: &["deop"],
        help: &[],
        run: moderation::deop,
    },
    Cmd {
        names: &["kick", "k"],
        help: &[
            (
                "/kick <nick> [reason]",
                "kick from the current channel",
            ),
        ],
        run: moderation::kick,
    },
    Cmd {
        names: &["ban", "b"],
        help: &[
            (
                "/ban <nick|mask> [type]  /unban <mask>",
                "ban (*!*@host; type: host user domain nick full) or unban",
            ),
        ],
        run: moderation::ban,
    },
    Cmd {
        names: &["unban"],
        help: &[],
        run: moderation::unban,
    },
    Cmd {
        names: &["kickban", "kb"],
        help: &[
            (
                "/kickban <nick> [type] [reason]  (/kb)",
                "ban *!*@host and kick",
            ),
        ],
        run: moderation::kickban,
    },
    Cmd {
        names: &["quiet"],
        help: &[
            (
                "/quiet <nick|mask> [type]  /unquiet <nick|mask>",
                "quiet (+q, or the mute extban) or unquiet",
            ),
        ],
        run: moderation::quiet,
    },
    Cmd {
        names: &["unquiet"],
        help: &[],
        run: moderation::unquiet,
    },
    Cmd {
        names: &["invite"],
        help: &[
            (
                "/invite <nick> [#chan]",
                "invite someone",
            ),
        ],
        run: channel::invite,
    },
    Cmd {
        names: &["whois", "wi"],
        help: &[
            (
                "/whois <nick>  /whowas <nick>  /who <mask>",
                "look someone up",
            ),
        ],
        run: moderation::whois,
    },
    Cmd {
        names: &["who"],
        help: &[],
        run: moderation::who,
    },
    Cmd {
        names: &["whowas"],
        help: &[],
        run: moderation::whowas,
    },
    Cmd {
        names: &["names"],
        help: &[
            (
                "/names [#chan]",
                "list a channel's members (also of channels you're not in)",
            ),
        ],
        run: channel::names,
    },
    Cmd {
        names: &["list"],
        help: &[
            (
                "/list [args]",
                "browse the server's channel list",
            ),
        ],
        run: channel::list,
    },
    Cmd {
        names: &["notify"],
        help: &[(
            "/notify [list|add|del] [nick…]",
            "the notify list: get told when nicks come online (MONITOR)",
        )],
        run: network::notify,
    },
    Cmd {
        names: &["ignore"],
        help: &[
            (
                "/ignore [mask]  /unignore <mask>",
                "manage the ignore list (nick or nick!user@host globs)",
            ),
        ],
        run: moderation::ignore,
    },
    Cmd {
        names: &["unignore"],
        help: &[],
        run: moderation::unignore,
    },
    Cmd {
        names: &["quit"],
        help: &[
            (
                "/quit [reason]",
                "quit IRC",
            ),
        ],
        run: network::quit,
    },
    Cmd {
        names: &["links"],
        help: &[
            (
                "/links [mask]",
                "list the servers of this network (IRC LINKS)",
            ),
        ],
        run: server::links,
    },
    Cmd {
        names: &["motd"],
        help: &[
            (
                "/motd [server]",
                "show the server's message of the day (in the status buffer)",
            ),
        ],
        run: server::motd,
    },
    Cmd {
        names: &["lusers"],
        help: &[
            (
                "/lusers",
                "network user and server counts (in the status buffer)",
            ),
        ],
        run: server::lusers,
    },
    Cmd {
        names: &["time"],
        help: &[
            (
                "/time [server]",
                "the server's local time",
            ),
        ],
        run: server::time,
    },
    Cmd {
        names: &["version"],
        help: &[
            (
                "/version [server]",
                "the server's software version",
            ),
        ],
        run: server::version,
    },
    Cmd {
        names: &["admin"],
        help: &[
            (
                "/admin [server]",
                "who runs the server",
            ),
        ],
        run: server::admin,
    },
    Cmd {
        names: &["info"],
        help: &[
            (
                "/info [server]",
                "information about the server software",
            ),
        ],
        run: server::info,
    },
    Cmd {
        names: &["stats"],
        help: &[
            (
                "/stats <letter> [server]",
                "server statistics (u: uptime, o: operators, …)",
            ),
        ],
        run: server::stats,
    },
    Cmd {
        names: &["map"],
        help: &[
            (
                "/map",
                "the network's server tree (where the server offers it)",
            ),
        ],
        run: server::map,
    },
    Cmd {
        names: &["knock"],
        help: &[
            (
                "/knock <#chan> [message]",
                "ask the operators of an invite-only channel to let you in",
            ),
        ],
        run: server::knock,
    },
    Cmd {
        names: &["setname"],
        help: &[
            (
                "/setname <real name>",
                "change your real name (servers with the setname capability)",
            ),
        ],
        run: server::setname,
    },
    Cmd {
        names: &["ison"],
        help: &[
            (
                "/ison <nick…>",
                "which of these nicks are online",
            ),
        ],
        run: server::ison,
    },
    Cmd {
        names: &["userhost"],
        help: &[
            (
                "/userhost <nick…>",
                "user@host of up to 5 nicks",
            ),
        ],
        run: server::userhost,
    },
    Cmd {
        names: &["monitor"],
        help: &[
            (
                "/monitor <+|-> <nick,…> | L | S | C",
                "raw MONITOR list (prefer /notify: zchat keeps that one across reconnects)",
            ),
        ],
        run: server::monitor,
    },
    Cmd {
        names: &["silence"],
        help: &[
            (
                "/silence [+mask|-mask]",
                "server-side ignore list (no mask: show it)",
            ),
        ],
        run: server::silence,
    },
    Cmd {
        names: &["accept"],
        help: &[
            (
                "/accept [nick|-nick,…]",
                "who may message you while you are +g/caller-id (no nick: list)",
            ),
        ],
        run: server::accept,
    },
    Cmd {
        names: &["oper"],
        help: &[
            (
                "/oper <name> <password>",
                "become an IRC operator",
            ),
        ],
        run: server::oper,
    },
    Cmd {
        names: &["kill"],
        help: &[
            (
                "/kill <nick> [reason]",
                "disconnect a user from the network (IRC operators)",
            ),
        ],
        run: server::kill,
    },
    Cmd {
        names: &["wallops"],
        help: &[
            (
                "/wallops <text>",
                "message every user with +w (IRC operators)",
            ),
        ],
        run: server::wallops,
    },
    Cmd {
        names: &["kline", "unkline"],
        help: &[
            (
                "/kline [duration] <nick|user@host> [reason]",
                "ban from this server (IRC operators); a nick bans *@its host; 1d, 2h30m or minutes",
            ),
            ("/unkline <nick|user@host>", "remove a K-line"),
        ],
        run: oper::ban,
    },
    Cmd {
        names: &["gline", "ungline"],
        help: &[
            (
                "/gline [duration] <nick|user@host> [reason]  /ungline",
                "network-wide ban (hybrid, UnrealIRCd, InspIRCd)",
            ),
        ],
        run: oper::ban,
    },
    Cmd {
        names: &["zline", "unzline", "dline", "undline"],
        help: &[
            (
                "/zline [duration] <nick|ip[/cidr]> [reason]  /unzline",
                "IP ban; sent as DLINE on Solanum/charybdis/hybrid, ZLINE on Unreal/InspIRCd (also /dline /undline)",
            ),
        ],
        run: oper::ban,
    },
    Cmd {
        names: &["shun", "unshun"],
        help: &[
            (
                "/shun [duration] <nick|user@host> [reason]  /unshun",
                "let a user stay but do nothing (UnrealIRCd, InspIRCd)",
            ),
        ],
        run: oper::ban,
    },
    Cmd {
        names: &["testline", "testmask"],
        help: &[(
            "/testline <mask>  /testmask <mask>",
            "which ban matches a mask / how many users match it (Solanum, charybdis)",
        )],
        run: oper::testline,
    },
    Cmd {
        names: &["rehash"],
        help: &[("/rehash [what]", "reload the server's configuration")],
        run: oper::rehash,
    },
    Cmd {
        names: &["squit"],
        help: &[("/squit <server> [reason]", "unlink a server from the network")],
        run: oper::squit,
    },
    Cmd {
        names: &["sconnect"],
        help: &[(
            "/sconnect <server> [port] [remote]",
            "link a server (IRC CONNECT; /connect is zchat's own)",
        )],
        run: oper::sconnect,
    },
    Cmd {
        names: &["samode"],
        help: &[("/samode <target> <modes> [args]", "set modes as the server")],
        run: oper::samode,
    },
    Cmd {
        names: &["sajoin"],
        help: &[("/sajoin <nick> <#chan>  /sapart <nick> <#chan> [reason]", "force a user into / out of a channel")],
        run: oper::sajoin,
    },
    Cmd {
        names: &["sapart"],
        help: &[],
        run: oper::sapart,
    },
    Cmd {
        names: &["sanick"],
        help: &[("/sanick <nick> <new nick>", "change someone's nick")],
        run: oper::sanick,
    },
    Cmd {
        names: &["chghost", "chgident", "chgname"],
        help: &[(
            "/chghost /chgident /chgname <nick> <value>",
            "change a user's host, ident or real name (UnrealIRCd, InspIRCd)",
        )],
        run: oper::chg,
    },
    Cmd {
        names: &["locops", "globops", "operwall"],
        help: &[(
            "/locops /globops /operwall <text>",
            "message the operators of this server / of the network",
        )],
        run: oper::locops,
    },
    Cmd {
        names: &["trace", "etrace"],
        help: &[("/trace [target]  /etrace [args]", "the route to a server or user / users on this server")],
        run: oper::trace,
    },
    Cmd {
        names: &["opermotd"],
        help: &[("/opermotd", "the operators' message of the day")],
        run: oper::opermotd,
    },
    Cmd {
        names: &["die", "restart"],
        help: &[(
            "/die -yes [args]  /restart -yes [args]",
            "shut down / restart the server (-yes is required)",
        )],
        run: oper::die,
    },
    Cmd {
        names: &["snfilter"],
        help: &[(
            "/snfilter [list|add|del|up|down]",
            "server notice rules: add <hide|buffer|highlight|status> [category=X] [regex=…] [target=…] [network=…]",
        )],
        run: oper::snfilter,
    },
    Cmd {
        names: &["raw", "quote"],
        help: &[
            (
                "/raw <line>  (/quote)",
                "send a raw IRC line",
            ),
        ],
        run: network::raw,
    },
    Cmd {
        names: &["close"],
        help: &[
            (
                "/close",
                "close the current buffer (on a network's status: close the network)",
            ),
        ],
        run: buffers::close,
    },
    Cmd {
        names: &["say"],
        help: &[
            (
                "/say <text>",
                "send text as a message, even if it starts with /",
            ),
        ],
        run: messaging::say_text,
    },
    Cmd {
        names: &["copy"],
        help: &[
            (
                "/copy <text>  /openurl <url>",
                "copy to clipboard / open a link",
            ),
        ],
        run: buffers::copy,
    },
    Cmd {
        names: &["openurl", "url"],
        help: &[(
            "/openurl [-browser] <url>",
            "open a link (with its link handler's app; -browser: in the browser)",
        )],
        run: buffers::openurl,
    },
    Cmd {
        names: &["clear"],
        help: &[
            (
                "/clear",
                "clear the current buffer",
            ),
        ],
        run: buffers::clear,
    },
    Cmd {
        names: &["buffer", "buf"],
        help: &[
            (
                "/buffer <n|name>",
                "jump to a buffer by number or name (alias /buf)",
            ),
            (
                "/buffer move <n>",
                "move the current buffer to position n",
            ),
            (
                "/buffer notify [all|highlights|mute]",
                "this buffer's notification level  (/mute, /unmute)",
            ),
        ],
        run: buffers::buffer,
    },
    Cmd {
        names: &["filter"],
        help: &[
            (
                "/filter [on|off|default]",
                "smart filter: hide joins/parts/quits of people who haven't spoken recently, in this buffer",
            ),
        ],
        run: buffers::filter,
    },
    Cmd {
        names: &["find", "search"],
        help: &[
            (
                "/find [text]  (/search)",
                "find in this buffer (Ctrl+F)",
            ),
        ],
        run: buffers::find,
    },
    Cmd {
        names: &["lastlog"],
        help: &[
            (
                "/lastlog <text>",
                "print the lines of this buffer that contain text",
            ),
        ],
        run: buffers::lastlog,
    },
    Cmd {
        names: &["urls"],
        help: &[
            (
                "/urls",
                "list the links posted in this buffer",
            ),
        ],
        run: buffers::urls,
    },
    Cmd {
        names: &["preview"],
        help: &[(
            "/preview",
            "show or hide the newest link preview in this buffer (Preferences → Behavior → Link Previews)",
        )],
        run: buffers::preview,
    },
    Cmd {
        names: &["allread"],
        help: &[
            (
                "/allread",
                "mark every buffer as read",
            ),
        ],
        run: buffers::allread,
    },
    Cmd {
        names: &["alias"],
        help: &[
            (
                "/alias [name [expansion]]  /unalias <name>",
                "define a command: $1…$9, $2- (rest), $*, $nick, $chan, $network; ; separates commands",
            ),
        ],
        run: scripting::alias,
    },
    Cmd {
        names: &["unalias"],
        help: &[],
        run: scripting::unalias,
    },
    Cmd {
        names: &["prefs", "preferences", "settings"],
        help: &[
            (
                "/prefs",
                "open Preferences",
            ),
        ],
        run: settings::prefs,
    },
    Cmd {
        names: &["theme"],
        help: &[
            (
                "/theme [name|list|reload]",
                "show, switch or reload color themes",
            ),
        ],
        run: settings::theme,
    },
    Cmd {
        names: &["core", "bouncer"],
        help: &[
            (
                "/core",
                "bouncer core settings and server setup",
            ),
        ],
        run: settings::core,
    },
    Cmd {
        names: &["autoop", "aop"],
        help: &[
            (
                "/autoop [list|add|del] [#chan]",
                "per-channel auto-op/voice list (current channel by default)",
            ),
        ],
        run: channel::autoop,
    },
    Cmd {
        names: &["chanset", "channelsettings", "cs"],
        help: &[
            (
                "/chanset [#chan] [members|autoop|bans]",
                "channel settings window: modes, topic, members with hosts, auto-op list, bans",
            ),
        ],
        run: channel::chanset,
    },
    Cmd {
        names: &["detach"],
        help: &[
            (
                "/detach",
                "close zchat, leaving the core connected (bouncer mode)",
            ),
        ],
        run: network::detach,
    },
    Cmd {
        names: &["editnet", "netsettings"],
        help: &[
            (
                "/editnet [network]",
                "edit a network's servers and overrides",
            ),
        ],
        run: settings::editnet,
    },
    Cmd {
        names: &["rb", "ruby"],
        help: &[
            (
                "/rb <ruby code>",
                "evaluate Ruby (in the script console's context)",
            ),
        ],
        run: scripting::rb,
    },
    Cmd {
        names: &["load"],
        help: &[
            (
                "/load <file.rb>",
                "load (or reload) a Ruby script",
            ),
        ],
        run: scripting::load,
    },
    Cmd {
        names: &["scripts"],
        help: &[
            (
                "/scripts",
                "open the Script Manager",
            ),
        ],
        run: scripting::scripts,
    },
    Cmd {
        names: &["script"],
        help: &[
            (
                "/script [list|load|unload|reload|enable|disable|install|edit] [name]",
                "manage scripts from the input line; install adds a bundled example",
            ),
        ],
        run: scripting::script,
    },
    Cmd {
        names: &["reload"],
        help: &[
            (
                "/reload",
                "reload all scripts",
            ),
        ],
        run: scripting::reload,
    },
    Cmd {
        names: &["help"],
        help: &[],
        run: settings::help,
    },
    Cmd {
        names: &["mute"],
        help: &[],
        run: buffers::mute,
    },
    Cmd {
        names: &["unmute"],
        help: &[],
        run: buffers::unmute,
    },
];

pub(super) fn handle_input(state: &Shared, engine: &Engine, ctx: &Ctx, line: &str) {
    // "//text" sends a literal line starting with "/".
    if let Some(rest) = line.strip_prefix('/') {
        if !rest.starts_with('/') {
            let (cmd, args) = rest.split_once(' ').unwrap_or((rest, ""));
            run_command(state, engine, ctx, &cmd.to_lowercase(), args.trim());
            return;
        }
        say(state, engine, ctx, rest);
        return;
    }
    say(state, engine, ctx, line);
}

/// Send a message to the context buffer.
fn say(state: &Shared, engine: &Engine, ctx: &Ctx, text: &str) {
    let (kind, nick, connected) = {
        let st = state.borrow();
        (
            st.buffer(ctx.net, &ctx.buffer).map(|b| b.kind),
            st.nick(ctx.net),
            st.connected(ctx.net),
        )
    };

    // Scripts may intercept outgoing input.
    if let Some(eng) = engine.borrow().as_ref() {
        set_script_context(state, eng, ctx.net, &ctx.buffer);
        if eng.dispatch(
            "input",
            &[("text", text.to_string()), ("buffer", ctx.buffer.clone())],
        ) {
            return;
        }
    }
    // A script-owned buffer takes its own input.
    if crate::scripting::buffer_input(ctx.net, &ctx.buffer, text) {
        return;
    }
    // DCC chats don't go over IRC.
    if crate::ui::dcc::is_chat_buffer(&ctx.buffer) {
        return crate::ui::dcc::chat_say(state, ctx.net, &ctx.buffer, text, false);
    }

    if kind == Some(BufKind::Status) || kind.is_none() {
        sys_err(
            state,
            ctx.net,
            STATUS,
            "Not a channel or query. Use /join #channel or /msg nick text.",
        );
        return;
    }
    if crate::snotice::is_notice_buffer(&ctx.buffer) {
        sys_err(
            state,
            ctx.net,
            &ctx.buffer,
            "This buffer shows server notices and can't be messaged. Use /msg, /wallops or /quote.",
        );
        return;
    }
    if !connected {
        sys_err(state, ctx.net, &ctx.buffer, "Not connected.");
        return;
    }
    let replaced;
    let text = if state.borrow().behavior(ctx.net).replace_emoji_shortcodes {
        replaced = super::emoji::replace_shortcodes(text);
        replaced.as_str()
    } else {
        text
    };
    send_to(
        state,
        ctx.net,
        ClientCommand::Privmsg {
            target: ctx.buffer.clone(),
            text: text.to_string(),
        },
    );
    print(
        state,
        ctx.net,
        &ctx.buffer,
        &[Part::Nick(&nick), Part::Tab, Part::Body(text, "self")],
        false,
    );
}

fn usage(state: &Shared, ctx: &Ctx, u: &str) {
    sys_err(state, ctx.net, &ctx.buffer, &format!("usage: {u}"));
}

pub(super) fn run_command(state: &Shared, engine: &Engine, ctx: &Ctx, cmd: &str, args: &str) {
    if super::input::run_alias(state, engine, ctx, cmd, args) {
        return;
    }
    if let Some(c) = lookup(cmd) {
        return (c.run)(&Run {
            state,
            engine,
            ctx,
            cmd,
            args,
        });
    }
    // Script-defined command?
    let handled = match engine.borrow().as_ref() {
        Some(eng) => {
            set_script_context(state, eng, ctx.net, &ctx.buffer);
            eng.run_command(cmd, args)
        }
        None => false,
    };
    if !handled {
        // HexChat behaviour: unknown commands are sent raw.
        let line = if args.is_empty() {
            cmd.to_uppercase()
        } else {
            format!("{} {args}", cmd.to_uppercase())
        };
        send_to(state, ctx.net, ClientCommand::Raw(line));
    }
}

/// Identity for a network slot (global settings + that network's overrides).
fn identity(state: &Shared, net: NetId) -> crate::config::Identity {
    let st = state.borrow();
    let name = st.net_name(net);
    match st.config.network(&name) {
        Some(n) => st.config.identity_for(n),
        None => st.config.identity.clone(),
    }
}

/// Allocate a new network slot id.
fn new_slot(state: &Shared) -> Option<NetId> {
    let mut st = state.borrow_mut();
    let id = st.next_net;
    st.next_net += 1;
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_table() {
        // Every name the old match dispatched still resolves.
        for n in [
            "help",
            "server",
            "newserver",
            "connect",
            "networks",
            "reconnect",
            "trustcert",
            "certfp",
            "disconnect",
            "join",
            "j",
            "part",
            "leave",
            "cycle",
            "rejoin",
            "msg",
            "privmsg",
            "query",
            "me",
            "action",
            "notice",
            "ctcp",
            "nick",
            "away",
            "back",
            "topic",
            "mode",
            "umode",
            "op",
            "deop",
            "voice",
            "devoice",
            "hop",
            "dehop",
            "kick",
            "k",
            "ban",
            "b",
            "unban",
            "kickban",
            "kb",
            "quiet",
            "unquiet",
            "invite",
            "whois",
            "wi",
            "whowas",
            "who",
            "names",
            "list",
            "lastlog",
            "find",
            "search",
            "urls",
            "preview",
            "links",
            "motd",
            "lusers",
            "time",
            "version",
            "admin",
            "info",
            "stats",
            "map",
            "knock",
            "setname",
            "ison",
            "userhost",
            "monitor",
            "silence",
            "accept",
            "oper",
            "kill",
            "wallops",
            "kline",
            "unkline",
            "gline",
            "ungline",
            "zline",
            "unzline",
            "dline",
            "undline",
            "shun",
            "unshun",
            "testline",
            "testmask",
            "rehash",
            "squit",
            "sconnect",
            "samode",
            "sajoin",
            "sapart",
            "sanick",
            "chghost",
            "chgident",
            "chgname",
            "locops",
            "globops",
            "operwall",
            "trace",
            "etrace",
            "opermotd",
            "die",
            "restart",
            "snfilter",
            "allread",
            "alias",
            "unalias",
            "mute",
            "unmute",
            "filter",
            "ignore",
            "unignore",
            "quit",
            "autoop",
            "aop",
            "chanset",
            "channelsettings",
            "cs",
            "detach",
            "core",
            "bouncer",
            "raw",
            "quote",
            "close",
            "buffer",
            "buf",
            "clear",
            "say",
            "copy",
            "openurl",
            "url",
            "theme",
            "prefs",
            "preferences",
            "settings",
            "editnet",
            "netsettings",
            "rb",
            "ruby",
            "load",
            "scripts",
            "script",
            "reload",
        ] {
            assert!(lookup(n).is_some(), "/{n}");
        }
        // Names are unique, lowercase; every help line starts with a known command.
        let mut seen = std::collections::HashSet::new();
        for c in COMMANDS {
            for n in c.names {
                assert!(seen.insert(*n), "duplicate /{n}");
                assert_eq!(*n, n.to_lowercase());
            }
            for (usage, _) in c.help {
                let first = usage.split_whitespace().next().unwrap();
                assert!(lookup(&first[1..]).is_some(), "{usage}");
            }
        }
    }
}
