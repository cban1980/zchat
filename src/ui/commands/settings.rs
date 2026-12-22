//! Help, Preferences, themes and the bouncer setup.

use crate::ui::window::{open_preferences, sys};

use super::*;

pub(super) fn help(r: &Run) {
    let Run {
        state, engine, ctx, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    sys(state, net, &cur, "Built-in commands:");
    for &(u, d) in COMMANDS.iter().flat_map(|c| c.help) {
        sys(state, net, &cur, &format!("  {u:<46} {d}"));
    }
    if let Some(eng) = engine.borrow().as_ref() {
        let cmds = eng.commands();
        if !cmds.is_empty() {
            sys(state, net, &cur, "Script commands:");
            for (name, help) in cmds {
                sys(
                    state,
                    net,
                    &cur,
                    &format!("  /{name:<45} {}", help.unwrap_or_default()),
                );
            }
        }
    }
    if let Some(aliases) =
        Some(state.borrow().config.interface.aliases.clone()).filter(|a| !a.is_empty())
    {
        sys(state, net, &cur, "Aliases:");
        for (n, b) in aliases {
            sys(state, net, &cur, &format!("  /{n:<45} {b}"));
        }
    }
    sys(state, net, &cur, "Keys: Tab completes nicks/#channels//commands, Up/Down history (Ctrl: all buffers), Alt+1…9 / Alt+←→ / Ctrl+PgUp/PgDn switch buffers, Alt+A next activity, Ctrl+F find, PgUp/PgDn scroll, Shift+Enter new line, Ctrl+B/K/I/U/R/O formatting, Ctrl+±/0 zoom.");
}

pub(super) fn core(r: &Run) {
    let Run { state, engine, .. } = *r;
    crate::ui::core_setup::present(state, engine);
}

pub(super) fn theme(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    crate::ui::theme::command(state, engine, ctx.net, &ctx.buffer, args);
}

pub(super) fn prefs(r: &Run) {
    let Run {
        state,
        engine,
        args,
        ..
    } = *r;
    match args.split_whitespace().next() {
        Some(page) => crate::ui::window::open_preferences_page(state, engine, page),
        None => open_preferences(state, engine),
    };
}

pub(super) fn editnet(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let name = if args.is_empty() {
        state.borrow().net_name(net)
    } else {
        args.to_string()
    };
    let (window, cfg) = {
        let st = state.borrow();
        (st.w.window.clone(), st.config.clone())
    };
    let (st2, eng2, opened) = (state.clone(), engine.clone(), cfg.clone());
    crate::ui::prefs::present_network(&window, &cfg, &name, move |c| {
        let c = crate::ui::window::keep_runtime_changes(c, &opened, &st2.borrow().config);
        crate::ui::window::apply_config(&st2, &eng2, c)
    });
}
