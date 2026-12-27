//! Inbound events from the IRC core (or the bouncer core) and from
//! scripts: one handler per area, behind [`handle_event`].

use adw::prelude::*;
use gtk::glib;

use crate::config::Behavior;
use crate::event::{AppEvent, NetId};
use crate::irc::members;
use crate::ui::commands::Ctx;

use crate::ui::window::*;

mod bouncer;
mod connection;
mod membership;
mod messages;
mod modes;
mod numerics;
mod readable;
mod script;

use bouncer::*;
use script::*;

/// What every handler gets: the event's network, the user's nick and
/// effective behaviour there, and whether a script ate the event or it is
/// backlog being replayed.
struct Cx<'a> {
    state: &'a Shared,
    engine: &'a Engine,
    net: NetId,
    me: String,
    bh: Behavior,
    eaten: bool,
    replaying: bool,
    /// A member's away state changed (NetInfo was updated).
    away_changed: bool,
}

impl Cx<'_> {
    /// This network's buffer on screen, or its status buffer.
    fn current_name(&self) -> String {
        let st = self.state.borrow();
        st.cur()
            .filter(|b| b.net == self.net)
            .map(|b| b.name.clone())
            .unwrap_or_else(|| STATUS.into())
    }
}

pub(in crate::ui) fn handle_event(state: &Shared, engine: &Engine, net: NetId, ev: AppEvent) {
    // Bouncer-mode control events.
    let ev = match ev {
        AppEvent::Replay { ts, ev } => {
            {
                let mut st = state.borrow_mut();
                st.replay_ts = Some(ts);
                st.core_ts = st.core_ts.max(ts);
            }
            handle_event(state, engine, net, *ev);
            state.borrow_mut().replay_ts = None;
            return;
        }
        AppEvent::Live { ts, ev } => {
            {
                let mut st = state.borrow_mut();
                st.live_ts = ev.is_stored().then_some(ts);
                st.core_ts = st.core_ts.max(ts);
            }
            handle_event(state, engine, net, *ev);
            state.borrow_mut().live_ts = None;
            return;
        }
        AppEvent::CoreStatus { connected, message } => {
            if !connected {
                state.borrow_mut().core_revision = None;
            }
            crate::ui::core_setup::on_status(state, connected, &message);
            if connected {
                sys(state, GLOBAL, STATUS, &message);
            } else {
                sys_err(state, GLOBAL, STATUS, &message);
            }
            let st = state.borrow();
            if st.cur().map(|b| b.net) == Some(GLOBAL) {
                st.w.title.set_subtitle(if connected {
                    "attached to core"
                } else {
                    "core: not attached"
                });
            }
            return;
        }
        AppEvent::CoreWelcome(w) => {
            crate::ui::core_setup::on_welcome(state, &w);
            return core_welcome(state, *w);
        }
        AppEvent::ReplayDone => {
            backlog_done(state, engine);
            return core_replay_done(state);
        }
        other => other,
    };
    let replaying = state.borrow().replay_ts.is_some();
    if replaying {
        backlog_to_scripts(state, engine, net, &ev);
    }
    // Lag, ISUPPORT, away and notify state; true if a member's away state changed.
    let away_changed = net != GLOBAL
        && state
            .borrow_mut()
            .nets
            .get_mut(&net)
            .is_some_and(|n| n.info.apply(&ev));
    if let AppEvent::Isupport(i) = &ev {
        if net != GLOBAL {
            update_net_isupport(state, net, i);
        }
    }
    // Own messages echoed by the core (sent from another client, or replayed).
    if messages::echo_own(state, net, &ev) {
        return;
    }
    // Scripts know quits, not netsplits: each nick that split is a :quit.
    if let (AppEvent::Netsplit { servers, nicks }, false) = (&ev, replaying) {
        if let Some(eng) = engine.borrow().as_ref() {
            let network = state.borrow().net_name(net);
            for who in nicks {
                let q = AppEvent::Quit {
                    who: who.clone(),
                    reason: Some(servers.clone()),
                };
                if let Some((name, mut fields)) = script_view(&q) {
                    fields.push(("network", network.clone()));
                    set_script_context(state, eng, net, STATUS);
                    eng.dispatch(name, &fields);
                }
            }
        }
    }
    let eaten = if replaying {
        false
    } else if let Some((name, mut fields)) = script_view(&ev) {
        let buffer = script_buffer_for(net, &ev).unwrap_or_else(|| STATUS.into());
        fields.push(("network", state.borrow().net_name(net)));
        match engine.borrow().as_ref() {
            Some(eng) => {
                set_script_context(state, eng, net, &buffer);
                eng.dispatch(name, &fields)
            }
            None => false,
        }
    } else {
        false
    };

    // Scripts may rewrite or drop incoming messages before they are shown.
    let ev = if eaten || replaying {
        ev
    } else {
        match display_modifier(state, net, ev) {
            Some(ev) => ev,
            None => return,
        }
    };

    let cx = Cx {
        state,
        engine,
        net,
        me: state.borrow().nick(net),
        bh: state.borrow().behavior(net),
        eaten,
        replaying,
        away_changed,
    };
    match ev {
        ev @ AppEvent::Connecting { .. } => connection::connecting(&cx, ev),
        ev @ AppEvent::Connected { .. } => connection::connected(&cx, ev),
        ev @ AppEvent::TlsInfo { .. } => connection::tls_info(&cx, ev),
        ev @ AppEvent::CertRejected { .. } => connection::cert_rejected(&cx, ev),
        ev @ AppEvent::CertTrusted { .. } => connection::cert_trusted(&cx, ev),
        ev @ AppEvent::StsUpgrade { .. } => connection::sts_upgrade(&cx, ev),
        ev @ AppEvent::Registered { .. } => connection::registered(&cx, ev),
        ev @ AppEvent::Disconnected { .. } => connection::disconnected(&cx, ev),
        ev @ AppEvent::Reconnecting { .. } => connection::reconnecting(&cx, ev),
        ev @ AppEvent::NickInUse { .. } => connection::nick_in_use(&cx, ev),
        ev @ AppEvent::Sasl { .. } => connection::sasl(&cx, ev),
        ev @ AppEvent::RunCommand(_) => script::run_command(&cx, ev),
        ev @ AppEvent::Privmsg { .. } => messages::privmsg(&cx, ev),
        ev @ AppEvent::Notice { .. } => messages::notice(&cx, ev),
        ev @ AppEvent::Join { .. } => membership::join(&cx, ev),
        ev @ AppEvent::Part { .. } => membership::part(&cx, ev),
        ev @ AppEvent::Kick { .. } => membership::kick(&cx, ev),
        ev @ AppEvent::Mode { .. } => modes::mode(&cx, ev),
        ev @ AppEvent::Quit { .. } => membership::quit(&cx, ev),
        ev @ AppEvent::NickChange { .. } => membership::nick_change(&cx, ev),
        ev @ AppEvent::Topic { .. } => membership::topic(&cx, ev),
        ev @ AppEvent::Names { .. } => membership::names(&cx, ev),
        ev @ AppEvent::Invite { .. } => messages::invite(&cx, ev),
        ev @ AppEvent::Away { .. } => messages::away(&cx, ev),
        ev @ AppEvent::Numeric { .. } => numerics::numeric(&cx, ev),
        ev @ AppEvent::ServerText(_) => connection::server_text(&cx, ev),
        ev @ AppEvent::Lag { .. } => connection::lag(&cx, ev),
        AppEvent::Isupport(_) | AppEvent::Caps(_) => {}
        ev @ AppEvent::UserState { .. } => membership::user_state(&cx, ev),
        ev @ AppEvent::Monitor { .. } => messages::monitor(&cx, ev),
        ev @ AppEvent::Netsplit { .. } => membership::netsplit(&cx, ev),
        ev @ AppEvent::Typing { .. } => messages::typing(&cx, ev),
        ev @ AppEvent::React { .. } => messages::react(&cx, ev),
        ev @ AppEvent::Realname { .. } => membership::realname(&cx, ev),
        ev @ AppEvent::Script { .. } => script::script(&cx, ev),
        ev @ AppEvent::ScriptCommand { .. } => script::script_command(&cx, ev),
        ev @ AppEvent::Error(_) => connection::error(&cx, ev),
        AppEvent::Replay { .. }
        | AppEvent::CoreStatus { .. }
        | AppEvent::CoreWelcome(_)
        | AppEvent::Live { .. }
        | AppEvent::ReplayDone => {}
    }
}

/// Hand a replayed event to scripts as `:backlog` (its usual fields plus
/// `type` and `ts`). Scripts' live handlers never see backlog, so old joins
/// and messages don't trigger them; this is the one way scripts can read it.
fn backlog_to_scripts(state: &Shared, engine: &Engine, net: NetId, ev: &AppEvent) {
    let Some((name, mut fields)) = script_view(ev) else {
        return;
    };
    let eng = engine.borrow();
    let Some(eng) = eng.as_ref() else { return };
    let wanted = *state
        .borrow_mut()
        .replay_scripts
        .get_or_insert_with(|| eng.has_handlers("backlog"));
    if !wanted {
        return;
    }
    let ts = state.borrow().replay_ts.unwrap_or_default();
    let buffer = script_buffer_for(net, ev).unwrap_or_else(|| STATUS.into());
    fields.push(("type", name.to_string()));
    fields.push(("ts", ts.to_string()));
    fields.push(("network", state.borrow().net_name(net)));
    set_script_context(state, eng, net, &buffer);
    eng.dispatch("backlog", &fields);
    state.borrow_mut().replay_lines += 1;
}

/// The backlog replay finished: tell scripts (`:backlog_done`, with `lines`
/// = how many `:backlog` events they got) and reset for the next replay.
fn backlog_done(state: &Shared, engine: &Engine) {
    let lines = {
        let mut st = state.borrow_mut();
        st.replay_scripts = None;
        std::mem::take(&mut st.replay_lines)
    };
    if let Some(eng) = engine.borrow().as_ref() {
        set_script_context(state, eng, GLOBAL, STATUS);
        eng.dispatch("backlog_done", &[("lines", lines.to_string())]);
    }
}
