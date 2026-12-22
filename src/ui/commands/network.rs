//! Network commands: connecting, certificates, quitting, the bouncer.

use crate::config::Network;
use crate::event::{ClientCommand, ConnectParams};
use crate::ui::window::{
    connect_network, send_to, start_connect, sys, sys_err, trust_cert, GLOBAL,
};

use super::*;

pub(super) fn server(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        cmd,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let Some(host) = words.next() else {
        return usage(
            state,
            ctx,
            &format!("/{cmd} <name|host> [port] [-tls] [nick]"),
        );
    };
    // /server reuses this buffer's network slot; /newserver opens another.
    let slot = if cmd == "server" && net != GLOBAL {
        Some(net)
    } else {
        None
    };
    let mut cfg = state.borrow().config.clone();
    let rest: Vec<&str> = words.collect();
    // A configured network (by name or server host) with no extra args.
    if rest.is_empty() && cfg.network(host).is_some() {
        let mut params = ConnectParams::new(&cfg, cfg.network(host).unwrap());
        if let Some(i) = params
            .network
            .servers
            .iter()
            .position(|s| s.host.eq_ignore_ascii_case(host))
        {
            params.server_index = i;
        }
        start_connect(state, slot.or_else(|| new_slot(state)), params);
        return;
    }
    let mut addr = crate::config::ServerAddr::new(host, 6667, false);
    let mut port: Option<u16> = None;
    let mut nick: Option<String> = None;
    for w in &rest {
        if *w == "-tls" || *w == "-ssl" {
            addr.tls = true;
        } else if *w == "-notls" {
            addr.tls = false;
        } else if let Some(p) = w.strip_prefix('+').and_then(|p| p.parse().ok()) {
            port = Some(p);
            addr.tls = true;
        } else if let Ok(p) = w.parse() {
            port = Some(p);
        } else {
            nick = Some(w.to_string());
        }
    }
    addr.port = port.unwrap_or(if addr.tls { 6697 } else { 6667 });
    let mut netcfg = match cfg.network_by_host(host) {
        Some(n) => n.clone(),
        None => {
            let n = Network {
                name: host.to_string(),
                servers: vec![addr.clone()],
                autojoin: vec![],
                ..Network::default()
            };
            if cfg.behavior.save_adhoc_servers {
                cfg.networks.push(n.clone());
                crate::ui::window::apply_config(state, engine, cfg.clone());
                sys(
                    state,
                    net,
                    &cur,
                    &format!(
                        "Saved {} to your network list (Preferences → Networks to edit).",
                        addr.label()
                    ),
                );
            }
            n
        }
    };
    // Use exactly the requested address first.
    netcfg
        .servers
        .retain(|s| !s.host.eq_ignore_ascii_case(host));
    netcfg.servers.insert(0, addr);
    if nick.is_some() {
        netcfg.nick = nick;
    }
    let params = ConnectParams::new(&cfg, &netcfg);
    start_connect(state, slot.or_else(|| new_slot(state)), params);
}

pub(super) fn connect(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let name = match words.next() {
        Some(n) => Some(n.to_string()),
        None => state
            .borrow()
            .config
            .default_network()
            .map(|n| n.name.clone()),
    };
    match name {
        Some(n) if connect_network(state, &n, false) => {}
        Some(n) => sys_err(
            state,
            net,
            &cur,
            &format!("No network named {n}. /networks lists them."),
        ),
        None => sys_err(
            state,
            net,
            &cur,
            "No networks configured — add one in Preferences.",
        ),
    }
}

pub(super) fn networks(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let (nets, open) = {
        let st = state.borrow();
        (
            st.config.networks.clone(),
            st.nets
                .values()
                .filter(|n| n.connected)
                .map(|n| n.name.to_lowercase())
                .collect::<Vec<_>>(),
        )
    };
    for n in nets {
        let mark = if open.contains(&n.name.to_lowercase()) {
            "●"
        } else {
            " "
        };
        let servers = n
            .servers
            .iter()
            .map(|s| s.label())
            .collect::<Vec<_>>()
            .join(", ");
        sys(
            state,
            net,
            &cur,
            &format!(
                "{mark} {}  {servers}{}",
                n.name,
                if n.autoconnect { "  [autoconnect]" } else { "" }
            ),
        );
    }
}

pub(super) fn reconnect(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let params = state.borrow().nets.get(&net).and_then(|n| n.params.clone());
    match params {
        Some(p) => {
            // Prefer fresh settings if the network is configured.
            let cfg = state.borrow().config.clone();
            let p = cfg
                .network(&p.network.name)
                .map(|n| ConnectParams::new(&cfg, n))
                .unwrap_or(p);
            start_connect(state, Some(net), p);
        }
        None => sys_err(state, net, &cur, "No network to reconnect to here."),
    }
}

pub(super) fn trustcert(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let mut words = args.split_whitespace();
    trust_cert(state, engine, net, words.next());
}

pub(super) fn certfp(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let name = state.borrow().net_name(net);
    let path = state
        .borrow()
        .config
        .network(&name)
        .map(|n| n.tls_client_cert.clone())
        .unwrap_or_default();
    if path.trim().is_empty() {
        return sys_err(
            state,
            net,
            &cur,
            "No client certificate configured for this network (Preferences → Networks → TLS).",
        );
    }
    match crate::irc::tls::client_cert_fingerprint(&path) {
        Ok(fp) => sys(
            state,
            net,
            &cur,
            &format!(
                "Client certificate SHA-256 (CertFP): {fp} — e.g. /msg NickServ CERT ADD {fp}"
            ),
        ),
        Err(e) => sys_err(state, net, &cur, &format!("{e:#}")),
    }
}

pub(super) fn disconnect(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    send_to(state, net, ClientCommand::Disconnect);
}

pub(super) fn quit(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let reason = if args.is_empty() {
        identity(state, net).quit_message
    } else {
        args.into()
    };
    send_to(state, net, ClientCommand::Quit(Some(reason)));
}

pub(super) fn detach(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    if state.borrow().remote {
        let app = state.borrow().app.clone();
        app.quit();
    } else {
        sys_err(
            state,
            net,
            &cur,
            "/detach only applies when attached to a zchat core (bouncer mode).",
        );
    }
}

pub(super) fn raw(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    raw(args.into());
}

/// `/notify [list]`, `/notify [add] <nick…>`, `/notify del <nick…>`: this
/// network's notify list (MONITOR, or ISON where the server lacks it).
pub(super) fn notify(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let (net, cur) = (ctx.net, ctx.buffer.as_str());
    let name = state.borrow().net_name(net);
    let mut cfg = state.borrow().config.clone();
    let Some(network) = cfg.network_mut(&name) else {
        return sys_err(
            state,
            net,
            cur,
            "The notify list belongs to a configured network — run /notify in one.",
        );
    };
    let mut words = args.split_whitespace();
    let (op, nicks): (&str, Vec<String>) = match words.clone().next() {
        None | Some("list") => ("list", Vec::new()),
        Some(w @ ("add" | "del" | "remove" | "rm")) => {
            words.next();
            (
                if w == "add" { "add" } else { "del" },
                words.map(String::from).collect(),
            )
        }
        Some(_) => ("add", words.map(String::from).collect()),
    };
    if op == "list" {
        let list = network.notify.clone();
        if list.is_empty() {
            return sys(state, net, cur, "Notify list is empty. /notify add <nick>");
        }
        let st = state.borrow();
        let info = st.nets.get(&net).map(|n| &n.info);
        for n in list {
            let mark = match info {
                Some(i) if i.is_online(&n) => "online",
                _ => "offline",
            };
            sys(state, net, cur, &format!("  {n} ({mark})"));
        }
        return;
    }
    if nicks.is_empty() {
        return usage(state, ctx, "/notify [list] | /notify [add|del] <nick…>");
    }
    let has = |list: &[String], n: &str| list.iter().any(|o| o.eq_ignore_ascii_case(n));
    let (add, remove): (Vec<String>, Vec<String>) = if op == "add" {
        let add: Vec<String> = nicks
            .into_iter()
            .filter(|n| !has(&network.notify, n))
            .collect();
        network.notify.extend(add.iter().cloned());
        (add, Vec::new())
    } else {
        let remove: Vec<String> = nicks
            .into_iter()
            .filter(|n| has(&network.notify, n))
            .collect();
        network.notify.retain(|o| !has(&remove, o));
        (Vec::new(), remove)
    };
    if add.is_empty() && remove.is_empty() {
        return sys(state, net, cur, "Notify list unchanged.");
    }
    let msg = if add.is_empty() {
        format!("Removed from the notify list: {}", remove.join(", "))
    } else {
        format!("Added to the notify list: {}", add.join(", "))
    };
    crate::ui::window::apply_config(state, engine, cfg);
    if state.borrow().connected(net) {
        send_to(state, net, ClientCommand::Monitor { add, remove });
    }
    sys(state, net, cur, &msg);
}
