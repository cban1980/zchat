//! Channel member lists, shared by the desktop client and the bouncer core:
//! lowercase nick → nick with its highest prefix symbol ("@alice").

use std::collections::BTreeMap;

use super::Isupport;

/// case-folded nick (per CASEMAPPING) → nick with its highest prefix ("@alice").
pub type Members = BTreeMap<String, String>;

/// Sort rank of a member entry by its prefix: 0 = highest of `syms` (the
/// network's prefix symbols, highest first), `syms.len()` = none.
#[cfg(feature = "gui")]
pub fn rank(syms: &str, entry: &str) -> u8 {
    let n = syms.chars().count();
    entry
        .chars()
        .next()
        .and_then(|c| syms.chars().position(|s| s == c))
        .unwrap_or(n)
        .min(u8::MAX as usize) as u8
}

/// The nick without prefix symbols ("@alice" → "alice").
#[cfg(feature = "gui")]
pub fn strip_prefix<'a>(syms: &str, entry: &'a str) -> &'a str {
    split(syms, entry).1
}

/// The prefix symbols of an entry ("@alice" → "@").
#[cfg(feature = "gui")]
pub fn prefix<'a>(syms: &str, entry: &'a str) -> &'a str {
    split(syms, entry).0
}

/// Member list section of an entry per the network's PREFIX: 0 = operators
/// (`o` and everything above it: `~` `&` …), 1 = half-ops, 2 = voiced,
/// 3 = no prefix. Unknown symbols between `o` and `v` count as half-ops.
#[cfg(feature = "gui")]
pub fn group(isup: &Isupport, entry: &str) -> usize {
    let syms = isup.prefix_symbols();
    let Some(sym) = entry.chars().next().filter(|c| syms.contains(*c)) else {
        return 3;
    };
    let r = isup.rank(Some(sym));
    let rank_of = |m: char| isup.prefix_symbol(m).map(|s| isup.rank(Some(s)));
    if r <= rank_of('o').unwrap_or(0) {
        0
    } else if isup.prefix_symbol('v') == Some(sym) {
        2
    } else if rank_of('v').is_none_or(|v| r < v) {
        1
    } else {
        2
    }
}

/// Split "@+alice" into ("@+", "alice") given the prefix symbols `syms`.
fn split<'a>(syms: &str, entry: &'a str) -> (&'a str, &'a str) {
    let bare = entry.trim_start_matches(|c| syms.contains(c));
    entry.split_at(entry.len() - bare.len())
}

/// Add a NAMES reply ("@+alice" keeps only its highest prefix).
pub fn add_names(isup: &Isupport, users: &mut Members, names: &[String]) {
    let syms = isup.prefix_symbols();
    for n in names {
        let (prefixes, bare) = split(&syms, n);
        let best: String = prefixes.chars().take(1).collect();
        users.insert(isup.casefold(bare), format!("{best}{bare}"));
    }
}

/// Rename a member, keeping their prefix. False if `old` wasn't a member.
pub fn rename(isup: &Isupport, users: &mut Members, old: &str, new: &str) -> bool {
    let Some(prev) = users.remove(&isup.casefold(old)) else {
        return false;
    };
    let p = split(&isup.prefix_symbols(), &prev).0;
    users.insert(isup.casefold(new), format!("{p}{new}"));
    true
}

/// Re-key a member map after the casemapping changed.
pub fn refold(isup: &Isupport, users: &mut Members) {
    let syms = isup.prefix_symbols();
    let old = std::mem::take(users);
    for v in old.into_values() {
        users.insert(isup.casefold(split(&syms, &v).1), v);
    }
}

/// Track op/voice/etc. changes from a channel MODE; members keep their
/// highest prefix only.
pub fn apply_modes(isup: &Isupport, users: &mut Members, modes: &str) {
    for m in isup.parse_modes(modes) {
        let (Some(sym), Some(nick)) = (isup.prefix_symbol(m.mode), m.arg) else {
            continue;
        };
        let k = isup.casefold(&nick);
        let Some(cur) = users.get(&k).cloned() else {
            continue;
        };
        let (prefixes, bare) = isup.split_prefixes(&cur);
        let have = prefixes.chars().next();
        let updated = if m.adding {
            if isup.rank(Some(sym)) < isup.rank(have) {
                format!("{sym}{bare}")
            } else {
                cur
            }
        } else if have == Some(sym) {
            bare.to_string()
        } else {
            cur
        };
        users.insert(k, updated);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "gui")]
    #[test]
    fn prefixes() {
        let d = "~&@%+";
        assert_eq!(rank(d, "~a"), 0);
        assert_eq!(rank(d, "+a"), 4);
        assert_eq!(rank(d, "a"), 5);
        assert_eq!(strip_prefix(d, "@+alice"), "alice");
        assert_eq!(prefix(d, "@+alice"), "@+");
        assert_eq!(prefix(d, "alice"), "");
        // A network's own symbols: '!' ranks first, '~' is part of a nick.
        assert_eq!(rank("!@+", "!a"), 0);
        assert_eq!(rank("!@+", "~a"), 3);
        assert_eq!(strip_prefix("!@+", "!~a"), "~a");
        let mut i = Isupport::default();
        i.apply(["PREFIX=(Yqaohv)!~&@%+"]);
        let g: Vec<usize> = ["!a", "~a", "@a", "%a", "+a", "a"]
            .iter()
            .map(|e| group(&i, e))
            .collect();
        assert_eq!(g, [0, 0, 0, 1, 2, 3]);
    }

    #[test]
    fn names_renames_and_modes() {
        let isup = Isupport::default();
        let mut m = Members::new();
        add_names(&isup, &mut m, &["@+Alice".into(), "bob".into()]);
        assert_eq!(m["alice"], "@Alice");
        assert!(rename(&isup, &mut m, "ALICE", "ally"));
        assert_eq!(m["ally"], "@ally");
        assert!(!rename(&isup, &mut m, "nobody", "x"));
        apply_modes(&isup, &mut m, "+v-o bob ally");
        assert_eq!(m["bob"], "+bob");
        assert_eq!(m["ally"], "ally");
        apply_modes(&isup, &mut m, "+o bob");
        assert_eq!(m["bob"], "@bob");
        apply_modes(&isup, &mut m, "+v bob");
        assert_eq!(m["bob"], "@bob");
    }

    #[test]
    fn casemapping_and_custom_prefixes() {
        let mut isup = Isupport::default();
        isup.apply(["PREFIX=(Yov)!@+"]);
        let mut m = Members::new();
        add_names(&isup, &mut m, &["!@[Nick]".into(), "~tilde".into()]);
        // rfc1459: [nick] and {nick} are the same person; '~' is no prefix.
        assert_eq!(m["{nick}"], "![Nick]");
        assert_eq!(m["^tilde"], "~tilde");
        apply_modes(&isup, &mut m, "-Y {NICK}");
        assert_eq!(m["{nick}"], "[Nick]");
        assert!(rename(&isup, &mut m, "{nick}", "x"));
        isup.apply(["CASEMAPPING=ascii"]);
        refold(&isup, &mut m);
        assert_eq!(m["~tilde"], "~tilde");
    }
}
