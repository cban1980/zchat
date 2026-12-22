//! Channel member lists, shared by the desktop client and the bouncer core:
//! lowercase nick → nick with its highest prefix symbol ("@alice").

use std::collections::BTreeMap;

use super::Isupport;

/// lowercase nick → nick with its highest prefix ("@alice").
pub type Members = BTreeMap<String, String>;

/// The usual prefix symbols, highest first, for code that has no ISUPPORT
/// at hand (the client's member lists, sorting, stripping). The core uses
/// `Isupport::prefix_symbols()`.
#[cfg(any(feature = "gui", test))]
pub const DEFAULT_PREFIXES: &str = "~&@%+";

/// Sort rank of a member entry by its prefix: 0 = `~` … 4 = `+`, 5 = none.
#[cfg(feature = "gui")]
pub fn rank(entry: &str) -> u8 {
    entry
        .chars()
        .next()
        .and_then(|c| DEFAULT_PREFIXES.find(c))
        .map_or(5, |i| i as u8)
}

/// The nick without prefix symbols ("@alice" → "alice").
#[cfg(feature = "gui")]
pub fn strip_prefix(entry: &str) -> &str {
    entry.trim_start_matches(|c| DEFAULT_PREFIXES.contains(c))
}

/// The prefix symbols of an entry ("@alice" → "@").
#[cfg(feature = "gui")]
pub fn prefix(entry: &str) -> &str {
    &entry[..entry.len() - strip_prefix(entry).len()]
}

/// Split "@+alice" into ("@+", "alice") given the prefix symbols `syms`.
fn split<'a>(syms: &str, entry: &'a str) -> (&'a str, &'a str) {
    let bare = entry.trim_start_matches(|c| syms.contains(c));
    entry.split_at(entry.len() - bare.len())
}

/// Add a NAMES reply ("@+alice" keeps only its highest prefix). `syms`:
/// the prefix symbols, highest first.
pub fn add_names(syms: &str, users: &mut Members, names: &[String]) {
    for n in names {
        let (prefixes, bare) = split(syms, n);
        let best: String = prefixes.chars().take(1).collect();
        users.insert(bare.to_lowercase(), format!("{best}{bare}"));
    }
}

/// Rename a member, keeping their prefix. False if `old` wasn't a member.
pub fn rename(syms: &str, users: &mut Members, old: &str, new: &str) -> bool {
    let Some(prev) = users.remove(&old.to_lowercase()) else {
        return false;
    };
    let p = split(syms, &prev).0;
    users.insert(new.to_lowercase(), format!("{p}{new}"));
    true
}

/// Track op/voice/etc. changes from a channel MODE; members keep their
/// highest prefix only.
pub fn apply_modes(isup: &Isupport, users: &mut Members, modes: &str) {
    for m in isup.parse_modes(modes) {
        let (Some(sym), Some(nick)) = (isup.prefix_symbol(m.mode), m.arg) else {
            continue;
        };
        let k = nick.to_lowercase();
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
        assert_eq!(rank("~a"), 0);
        assert_eq!(rank("+a"), 4);
        assert_eq!(rank("a"), 5);
        assert_eq!(strip_prefix("@+alice"), "alice");
        assert_eq!(prefix("@+alice"), "@+");
        assert_eq!(prefix("alice"), "");
    }

    #[test]
    fn names_renames_and_modes() {
        let isup = Isupport::default();
        let mut m = Members::new();
        add_names(DEFAULT_PREFIXES, &mut m, &["@+Alice".into(), "bob".into()]);
        assert_eq!(m["alice"], "@Alice");
        assert!(rename(DEFAULT_PREFIXES, &mut m, "ALICE", "ally"));
        assert_eq!(m["ally"], "@ally");
        assert!(!rename(DEFAULT_PREFIXES, &mut m, "nobody", "x"));
        apply_modes(&isup, &mut m, "+v-o bob ally");
        assert_eq!(m["bob"], "+bob");
        assert_eq!(m["ally"], "ally");
        apply_modes(&isup, &mut m, "+o bob");
        assert_eq!(m["bob"], "@bob");
        apply_modes(&isup, &mut m, "+v bob");
        assert_eq!(m["bob"], "@bob");
    }
}
