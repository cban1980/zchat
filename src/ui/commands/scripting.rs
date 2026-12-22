//! Ruby: evaluating, loading and reloading scripts; aliases.

use crate::ui::window::{
    print, set_script_context, sys, sys_err, Engine, Part, Shared, GLOBAL, STATUS,
};

use super::*;

pub(in crate::ui) fn reload_scripts(state: &Shared, engine: &Engine) {
    // MRI can't be re-initialised in-process: unload every script (running
    // their on_unload hooks) and load the directory again.
    let (dir, disabled) = {
        let st = state.borrow();
        (
            st.config.scripts_dir(),
            st.config.scripting.disabled.clone(),
        )
    };
    let mut guard = engine.borrow_mut();
    let Some(eng) = guard.as_mut() else {
        sys_err(state, GLOBAL, STATUS, "Ruby scripting is disabled");
        return;
    };
    eng.unload_all();
    let n = eng.load_dir(&dir, &disabled);
    drop(guard);
    sys(
        state,
        GLOBAL,
        STATUS,
        &format!("Reloaded {n} script(s) from {}", dir.display()),
    );
}

pub(super) fn alias(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    crate::ui::input::alias_command(state, engine, ctx, false, args);
}

pub(super) fn unalias(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    crate::ui::input::alias_command(state, engine, ctx, true, args);
}

pub(super) fn rb(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let out = match engine.borrow().as_ref() {
        Some(eng) => {
            set_script_context(state, eng, net, &cur);
            eng.eval(args)
        }
        None => "Ruby scripting is disabled".into(),
    };
    print(
        state,
        net,
        &cur,
        &[
            Part::T("rb»", "script"),
            Part::Tab,
            Part::T(args, ""),
            Part::T("  ⇒ ", "script"),
            Part::T(&out, "script"),
        ],
        false,
    );
}

pub(super) fn load(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let path = std::path::PathBuf::from(zchat::util::expand_tilde(args));
    let res = match engine.borrow_mut().as_mut() {
        Some(e) => e.load_file(&path),
        None => Err("Ruby scripting is disabled".into()),
    };
    match res {
        Ok(()) => sys(state, net, &cur, &format!("Loaded {}", path.display())),
        Err(e) => sys_err(
            state,
            net,
            &cur,
            &format!(
                "Could not load {}: {}",
                path.display(),
                e.lines().next().unwrap_or("")
            ),
        ),
    }
}

pub(super) fn scripts(r: &Run) {
    let Run { state, engine, .. } = *r;
    crate::ui::scripts_ui::present(state, engine);
}

pub(super) fn script(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    crate::ui::scripts_ui::command(state, engine, ctx, args);
}

pub(super) fn reload(r: &Run) {
    let Run { state, engine, .. } = *r;
    reload_scripts(state, engine);
}
