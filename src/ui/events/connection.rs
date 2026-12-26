//! Connection lifecycle: connecting, TLS, registration, disconnects.

use crate::event::AppEvent;
use crate::irc::tls::{normalize_fp, pretty_fp};

use super::*;

pub(super) fn connecting(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Connecting {
        server,
        port,
        tls,
        index,
        total,
    } = ev
    else {
        return;
    };
    let of = if total > 1 {
        format!(" (server {} of {total})", index + 1)
    } else {
        String::new()
    };
    sys(
        state,
        net,
        STATUS,
        &format!(
            "Connecting to {server}:{port}{}{of}…",
            if tls { " with TLS" } else { "" }
        ),
    )
}

pub(super) fn connected(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Connected { server, addr } = ev else {
        return;
    };
    if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
        n.connected = true;
    }
    update_dot(state, net);
    sys(
        state,
        net,
        STATUS,
        &format!("Connected to {server} [{addr}], registering…"),
    );
    rebuild_networks_menu(state);
}

pub(super) fn tls_info(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::TlsInfo {
        summary,
        fingerprint,
    } = ev
    else {
        return;
    };
    sys(state, net, STATUS, &format!("TLS: {summary}"));
    sys(
        state,
        net,
        STATUS,
        &format!("Server certificate SHA-256: {}", pretty_fp(&fingerprint)),
    );
}

pub(super) fn cert_rejected(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::CertRejected {
        network,
        fingerprint,
        reason,
    } = ev
    else {
        return;
    };
    if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
        n.rejected_fp = Some(fingerprint.clone());
    }
    sys_err(state, net, STATUS, &format!("{network}: {reason}"));
    sys_err(
        state,
        net,
        STATUS,
        &format!("Certificate SHA-256: {}", pretty_fp(&fingerprint)),
    );
    sys(state, net, STATUS, "If you trust this certificate, type /trustcert to pin it for this network, then /reconnect.");
}

pub(super) fn cert_trusted(cx: &Cx, ev: AppEvent) {
    let Cx {
        state, engine, net, ..
    } = *cx;
    let AppEvent::CertTrusted {
        network,
        fingerprint,
    } = ev
    else {
        return;
    };
    let mut c = state.borrow().config.clone();
    if let Some(n) = c.network_mut(&network) {
        // Trust on *first* use only: a network that already has pins
        // never gets another one added behind the user's back.
        if n.tls_fingerprints
            .iter()
            .any(|f| !normalize_fp(f).is_empty())
        {
            if !n
                .tls_fingerprints
                .iter()
                .any(|f| normalize_fp(f) == fingerprint)
            {
                sys_err(
                    state,
                    net,
                    STATUS,
                    &format!(
                        "{network} presented an unpinned certificate {} — not trusted. /trustcert only if you know it changed.",
                        pretty_fp(&fingerprint)
                    ),
                );
            }
            return;
        }
        n.tls_fingerprints.push(pretty_fp(&fingerprint));
        apply_config(state, engine, c);
        sys(
            state,
            net,
            STATUS,
            &format!(
                "Trust on first use: pinned {} for {network}",
                pretty_fp(&fingerprint)
            ),
        );
    }
}

pub(super) fn sts_upgrade(cx: &Cx, ev: AppEvent) {
    let Cx {
        state, engine, net, ..
    } = *cx;
    let AppEvent::StsUpgrade {
        network,
        host,
        port,
    } = ev
    else {
        return;
    };
    sys(
        state,
        net,
        STATUS,
        &format!("Server requires TLS (STS) — reconnecting to {host}:{port} with TLS"),
    );
    let mut c = state.borrow().config.clone();
    if let Some(n) = c.network_mut(&network) {
        for s in n
            .servers
            .iter_mut()
            .filter(|s| s.host.eq_ignore_ascii_case(&host))
        {
            s.tls = true;
            s.port = port;
        }
        apply_config(state, engine, c);
    }
}

pub(super) fn registered(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Registered { server, nick } = ev else {
        return;
    };
    if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
        n.nick = nick.clone();
    }
    update_nick_button(state);
    sys(
        state,
        net,
        STATUS,
        &format!("Registered on {server} as {nick}"),
    );
    let key = state.borrow().current.clone();
    switch_to_key(state, &key);
}

pub(super) fn disconnected(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Disconnected { reason } = ev else {
        return;
    };
    let names: Vec<String> = {
        let mut st = state.borrow_mut();
        let was_connected = st.connected(net);
        if let Some(n) = st.nets.get_mut(&net) {
            n.connected = false;
            n.auto_away = false;
            // Hosts and modes are refreshed on the next connection.
            n.hosts.clear();
            n.usermodes.clear();
            n.away = false;
        }
        st.act.forget_net(net);
        crate::ui::typing::forget_net(&mut st, net);
        for b in st.buffers.values_mut().filter(|b| b.net == net) {
            b.users.clear();
            if b.kind == BufKind::Channel {
                b.joined = false;
            }
        }
        // A failed connection attempt only concerns the status buffer.
        st.buffers
            .values()
            .filter(|b| b.net == net && (was_connected || b.kind == BufKind::Status))
            .map(|b| b.name.clone())
            .collect()
    };
    for n in names {
        sys_err(state, net, &n, &format!("Disconnected: {reason}"));
    }
    update_dot(state, net);
    refresh_users(state);
    rebuild_networks_menu(state);
}

pub(super) fn reconnecting(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Reconnecting {
        attempt,
        delay_secs,
    } = ev
    else {
        return;
    };
    sys(
        state,
        net,
        STATUS,
        &format!("Reconnecting in {delay_secs}s (attempt {attempt})… /disconnect to cancel"),
    );
}

pub(super) fn nick_in_use(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::NickInUse { tried, next } = ev else {
        return;
    };
    sys_err(
        state,
        net,
        STATUS,
        &format!("Nick {tried} is in use, trying {next}"),
    );
}

pub(super) fn sasl(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Sasl { ok, message } = ev else {
        return;
    };
    if ok {
        sys(state, net, STATUS, &message)
    } else {
        sys_err(state, net, STATUS, &format!("SASL: {message}"))
    }
}

pub(super) fn server_text(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::ServerText(line) = ev else {
        return;
    };
    if let Some((from, text)) = crate::ui::snotices::wallops(&line) {
        return crate::ui::snotices::show(state, net, &cx.bh, from, text, true, STATUS);
    }
    print(state, net, STATUS, &[Part::T(&line, "sys")], false);
}

pub(super) fn lag(cx: &Cx, ev: AppEvent) {
    let Cx { state, .. } = *cx;
    let AppEvent::Lag { .. } = ev else {
        return;
    };
    crate::ui::layout::schedule(state);
}

pub(super) fn error(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Error(e) = ev else {
        return;
    };
    sys_err(state, net, STATUS, &e);
}
