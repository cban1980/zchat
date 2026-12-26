//! Server notices and WALLOPS in the client: each goes to the status buffer
//! (as before), the network's "*snotices*" buffer, or where the first
//! matching `[[snotice_filters]]` rule says, tagged with its category
//! ("[connect]", "[kill]"…). The core only stores and relays them, so this
//! works the same in bouncer mode. See [`crate::snotice`].

use std::cell::RefCell;
use std::collections::HashMap;

use gtk::glib;

use crate::config::Behavior;
use crate::event::NetId;
use crate::snotice::{self, Action, Category, SnoticeFilter, SNOTICE_BUFFER};

use super::window::{notify, print, save_config_quiet, sys, sys_err, Part, Shared, GLOBAL, STATUS};

thread_local! {
    /// Compiled filter regexes by pattern; `None` for one that doesn't
    /// compile (reported once).
    static REGEXES: RefCell<HashMap<String, Option<glib::Regex>>> = RefCell::new(HashMap::new());
}

fn compile(pattern: &str) -> Result<Option<glib::Regex>, String> {
    glib::Regex::new(
        pattern,
        glib::RegexCompileFlags::CASELESS | glib::RegexCompileFlags::OPTIMIZE,
        glib::RegexMatchFlags::empty(),
    )
    .map_err(|e| e.message().to_string())
}

/// Why `pattern` isn't a valid regex, if it isn't.
pub(in crate::ui) fn regex_error(pattern: &str) -> Option<String> {
    let p = pattern.trim();
    if p.is_empty() {
        return None;
    }
    compile(p).err()
}

/// `pattern` (compiled once, then cached) matches `text`. An invalid
/// pattern never matches; the first time it is seen, the status buffer
/// says why.
fn regex_match(state: &Shared, pattern: &str, text: &str) -> bool {
    let cached = REGEXES.with(|c| c.borrow().get(pattern).cloned());
    let re = match cached {
        Some(re) => re,
        None => {
            let re = match compile(pattern) {
                Ok(re) => re,
                Err(e) => {
                    sys_err(
                        state,
                        GLOBAL,
                        STATUS,
                        &format!("Server notice filter {pattern:?} is not a valid regex: {e}"),
                    );
                    None
                }
            };
            REGEXES.with(|c| {
                let mut c = c.borrow_mut();
                if c.len() > 256 {
                    c.clear();
                }
                c.insert(pattern.to_string(), re.clone());
            });
            re
        }
    };
    re.is_some_and(|re| regex_is_match(&re, &crate::format::strip(text)))
}

/// Whether `re` matches somewhere in `text`. (Not `Regex::match_`: glib-rs
/// 0.20 returns `Some` for a non-match too, and debug builds trip its
/// assertion that a failed match has an error.)
pub(in crate::ui) fn regex_is_match(re: &glib::Regex, text: &str) -> bool {
    use glib::translate::ToGlibPtr;
    let Ok(s) = std::ffi::CString::new(text.replace('\0', "")) else {
        return false;
    };
    // SAFETY: a valid GRegex and a NUL-terminated string that outlive the
    // call; no match info is asked for.
    unsafe {
        glib::ffi::g_regex_match(re.to_glib_none().0, s.as_ptr(), 0, std::ptr::null_mut())
            != glib::ffi::GFALSE
    }
}

/// A NOTICE from a server to us that is an oper-style server notice: not
/// the "*** Looking up your hostname" ones sent before registration (to
/// "*" or "AUTH"), which stay where they always were.
pub(in crate::ui) fn is_snotice(from: &str, target: &str) -> bool {
    (from.is_empty() || from.contains('.'))
        && !target.is_empty()
        && target != "*"
        && !target.eq_ignore_ascii_case("AUTH")
        && !crate::irc::is_channel(target)
}

/// A WALLOPS line as the core reports it ("!from! text").
pub(in crate::ui) fn wallops(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix('!')?;
    let (from, text) = rest.split_once("! ")?;
    (!from.is_empty() && !from.contains(' ')).then_some((from, text))
}

/// Show a server notice (or a WALLOPS, `wallops`). `fallback` is where it
/// goes when neither the server-notices buffer nor a rule moves it.
pub(in crate::ui) fn show(
    state: &Shared,
    net: NetId,
    bh: &Behavior,
    from: &str,
    text: &str,
    wallops: bool,
    fallback: &str,
) {
    let cat = if wallops {
        Category::Wallops
    } else {
        snotice::classify(text)
    };
    let (network, rules) = {
        let st = state.borrow();
        (st.net_name(net), st.config.snotice_filters.clone())
    };
    let hit = snotice::first_match(&rules, &network, cat, text, |p, t| regex_match(state, p, t));
    let default = if bh.server_notices_buffer {
        SNOTICE_BUFFER.to_string()
    } else {
        fallback.to_string()
    };
    let (buf, hl) = match hit {
        Some((_, _, Action::Hide)) => return,
        Some((_, r, Action::Buffer)) => (snotice::buffer_name(&r.target), false),
        Some((_, _, Action::Highlight)) => (default, true),
        Some((_, _, Action::Status)) => (STATUS.to_string(), false),
        None => (default, false),
    };
    let body = if wallops {
        format!("!{from}! {text}")
    } else {
        text.to_string()
    };
    if bh.server_notices_buffer || hit.is_some() {
        // The tag says what "*** Notice --" did.
        let body = body.strip_prefix("*** Notice -- ").unwrap_or(&body);
        let tag = format!("\x02\x03{:02}[{}]\x0f", cat.color(), cat.name());
        print(
            state,
            net,
            &buf,
            &[
                // Low activity in the hotlist (unless a highlight).
                Part::T("", "event"),
                Part::Body(&tag, ""),
                Part::Tab,
                Part::Body(body, if wallops { "notice" } else { "" }),
            ],
            hl,
        );
    } else if wallops {
        print(state, net, &buf, &[Part::T(&body, "sys")], false);
    } else {
        let who = if from.is_empty() {
            "server".to_string()
        } else {
            format!("-{from}-")
        };
        print(
            state,
            net,
            &buf,
            &[Part::T(&who, "notice"), Part::Tab, Part::Body(text, "")],
            false,
        );
    }
    if hl {
        notify(
            state,
            bh,
            (net, &buf),
            &format!("Server notice [{}] ({network})", cat.name()),
            &body,
            false,
        );
    }
}

/// `/snfilter list | add <action> [category=…] [regex=…] [target=…]
/// [network=…] | del <n> | up <n> | down <n>`.
pub(in crate::ui) fn command(state: &Shared, net: NetId, buffer: &str, args: &str) {
    let (sub, rest) = args.trim().split_once(' ').unwrap_or((args.trim(), ""));
    let say = |t: &str| sys(state, net, buffer, t);
    let fail = |t: &str| sys_err(state, net, buffer, t);
    let index = |rest: &str, len: usize| -> Option<usize> {
        rest.trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=len).contains(n))
            .map(|n| n - 1)
    };
    let len = state.borrow().config.snotice_filters.len();
    match sub.to_ascii_lowercase().as_str() {
        "" | "list" => {
            let (rules, on) = {
                let st = state.borrow();
                (
                    st.config.snotice_filters.clone(),
                    st.behavior(net).server_notices_buffer,
                )
            };
            say(&format!(
                "Server notices buffer {} here ({SNOTICE_BUFFER}). Filter rules (first match wins):",
                if on { "on" } else { "off" }
            ));
            if rules.is_empty() {
                say("  (none)");
            }
            for (i, r) in rules.iter().enumerate() {
                say(&format!("  {}. {}", i + 1, describe(r)));
            }
        }
        "add" => match snotice::parse_rule(rest) {
            Ok(rule) => {
                if let Some(e) = regex_error(&rule.regex) {
                    return fail(&format!("Invalid regex {:?}: {e}", rule.regex));
                }
                let d = describe(&rule);
                state.borrow_mut().config.snotice_filters.push(rule);
                save_config_quiet(state);
                say(&format!("Added rule {}: {d}", len + 1));
            }
            Err(e) => fail(&format!(
                "{e}. usage: /snfilter add <hide|buffer|highlight|status> [category=X] [regex=…] [target=*buf*] [network=…]"
            )),
        },
        "del" | "rm" | "delete" | "remove" => match index(rest, len) {
            Some(i) => {
                let r = state.borrow_mut().config.snotice_filters.remove(i);
                save_config_quiet(state);
                say(&format!("Removed rule {}: {}", i + 1, describe(&r)));
            }
            None => fail(&format!("usage: /snfilter del <1–{len}>")),
        },
        dir @ ("up" | "down") => match index(rest, len) {
            Some(i) => {
                let j = if dir == "up" {
                    i.checked_sub(1)
                } else {
                    Some(i + 1).filter(|j| *j < len)
                };
                if let Some(j) = j {
                    state.borrow_mut().config.snotice_filters.swap(i, j);
                    save_config_quiet(state);
                }
                let k = j.unwrap_or(i);
                say(&format!("Rule {} is now number {}", i + 1, k + 1));
            }
            None => fail(&format!("usage: /snfilter {dir} <1–{len}>")),
        },
        _ => fail(
            "usage: /snfilter [list] | add <action> [category=X] [regex=…] [target=…] [network=…] | del <n> | up <n> | down <n>",
        ),
    }
}

fn describe(r: &SnoticeFilter) -> String {
    let mut s = r.describe();
    if regex_error(&r.regex).is_some() {
        s.push_str("  (invalid regex: never matches)");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallops_lines() {
        assert_eq!(wallops("!oper! hello all"), Some(("oper", "hello all")));
        assert_eq!(
            wallops("!irc.srv! OPERWALL - x"),
            Some(("irc.srv", "OPERWALL - x"))
        );
        assert_eq!(wallops("PRIVMSG x"), None);
        assert_eq!(wallops("! x"), None);
    }

    #[test]
    fn which_notices() {
        assert!(is_snotice("irc.example", "me"));
        assert!(is_snotice("", "me"));
        assert!(!is_snotice("irc.example", "*"));
        assert!(!is_snotice("irc.example", "AUTH"));
        assert!(!is_snotice("NickServ", "me"));
        assert!(!is_snotice("irc.example", "#chan"));
    }

    #[test]
    fn regexes() {
        let re = compile("spam.*bot").unwrap().unwrap();
        assert!(regex_is_match(&re, "a SPAM from a bot"));
        assert!(!regex_is_match(&re, "a bot spam"));
        assert!(regex_error("spam.*bot").is_none());
        assert!(regex_error("([").is_some());
        assert!(regex_error("").is_none());
    }
}
