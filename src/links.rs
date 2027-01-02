//! Opening links with specific apps: `youtube.com` → `mpv {url}`, …
//!
//! A handler's `pattern` is a host, optionally with a path prefix:
//! `youtube.com` matches youtube.com and its subdomains (www., m., music.),
//! `*.example.org` only the subdomains, `open.spotify.com/track` only links
//! whose path starts with /track. `images` matches picture files on any site. The `command` is split like a shell would
//! split it (quotes, backslashes), but never run through a shell: the link
//! is one argument, wherever `{url}` stands (or appended when no
//! placeholder is used), so nothing in a link can become a command.

use crate::config::LinkHandler;

/// The parts of an http(s) link a pattern is matched against.
struct Parsed<'a> {
    host: String,
    path: &'a str,
}

fn parse(url: &str) -> Option<Parsed<'_>> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let tail = &rest[end..];
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    Some(Parsed {
        host,
        path: &tail[..path_end],
    })
}

/// The pattern for links to picture files, whatever the site.
pub const IMAGES: &str = "images";

const IMAGE_ENDINGS: [&str; 8] = [
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".tif", ".tiff",
];

/// Does `pattern` match `url`? Only http(s) links ever match.
pub fn matches(pattern: &str, url: &str) -> bool {
    let Some(p) = parse(url) else { return false };
    let pattern = pattern.trim();
    if pattern.eq_ignore_ascii_case(IMAGES) {
        let path = p.path.to_ascii_lowercase();
        return IMAGE_ENDINGS.iter().any(|e| path.ends_with(e));
    }
    let pattern = pattern.split_once("://").map_or(pattern, |(_, rest)| rest);
    let (host_pat, path_pat) = match pattern.find('/') {
        Some(i) => (&pattern[..i], &pattern[i..]),
        None => (pattern, ""),
    };
    let host_pat = host_pat.trim_end_matches('.').to_ascii_lowercase();
    if host_pat.is_empty() {
        return false;
    }
    let host_ok = if let Some(base) = host_pat.strip_prefix("*.") {
        p.host.len() > base.len() + 1 && p.host.ends_with(&format!(".{base}"))
    } else {
        p.host == host_pat || p.host.ends_with(&format!(".{host_pat}"))
    };
    if !host_ok {
        return false;
    }
    let path_pat = path_pat.trim_end_matches('/');
    if path_pat.is_empty() {
        return true;
    }
    // "/track" matches /track and /track/…, not /tracks.
    p.path == path_pat
        || p.path
            .strip_prefix(path_pat)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The first enabled handler whose pattern matches `url`.
pub fn find<'a>(handlers: &'a [LinkHandler], url: &str) -> Option<&'a LinkHandler> {
    handlers
        .iter()
        .find(|h| h.enabled && !h.command.trim().is_empty() && matches(&h.pattern, url))
}

/// `https://open.spotify.com/intl-de/track/ID?si=…` → `spotify:track:ID`;
/// other links unchanged.
pub fn spotify_uri(url: &str) -> String {
    let Some(p) = parse(url) else {
        return url.to_string();
    };
    if p.host != "open.spotify.com" {
        return url.to_string();
    }
    let mut parts = p.path.split('/').filter(|s| !s.is_empty()).peekable();
    if parts.peek().is_some_and(|s| s.starts_with("intl-")) {
        parts.next();
    }
    let items: Vec<&str> = parts.collect();
    if items.len() >= 2 && items.len().is_multiple_of(2) {
        format!("spotify:{}", items.join(":"))
    } else {
        url.to_string()
    }
}

/// Does a backslash before `rest` stand for itself?
fn literal_backslash(rest: &std::str::Chars) -> bool {
    cfg!(windows) && !rest.as_str().starts_with(['"', '\''])
}

/// Split a command line into words: whitespace separates, '…' and "…"
/// quote, a backslash escapes the next character (not inside '…'). On
/// Windows a backslash only escapes a quote, so paths need no doubling.
pub fn split_words(s: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => cur.push(ch),
                        None => return Err("unclosed ' quote".into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') if !literal_backslash(&chars) => match chars.next() {
                            Some(ch) => cur.push(ch),
                            None => return Err("unclosed \" quote".into()),
                        },
                        Some(ch) => cur.push(ch),
                        None => return Err("unclosed \" quote".into()),
                    }
                }
            }
            '\\' if !literal_backslash(&chars) => {
                in_word = true;
                if let Some(ch) = chars.next() {
                    cur.push(ch);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    Ok(words)
}

/// The program and arguments to run for `url`. `{url}` and `{spotify_uri}`
/// are replaced inside words; with neither, the link is appended.
pub fn argv(command: &str, url: &str) -> Result<Vec<String>, String> {
    let words = split_words(command)?;
    if words.is_empty() {
        return Err("empty command".into());
    }
    let used = words
        .iter()
        .any(|w| w.contains("{url}") || w.contains("{spotify_uri}"));
    let mut out: Vec<String> = words
        .into_iter()
        .map(|w| {
            if w.contains("{spotify_uri}") {
                w.replace("{spotify_uri}", &spotify_uri(url))
            } else {
                w.replace("{url}", url)
            }
        })
        .collect();
    if !used {
        out.push(url.to_string());
    }
    Ok(out)
}

/// Ready-made handlers offered in Preferences.
pub fn presets() -> Vec<(&'static str, LinkHandler)> {
    let h = |pattern: &str, command: &str| LinkHandler {
        pattern: pattern.into(),
        command: command.into(),
        enabled: true,
    };
    vec![
        ("YouTube → mpv", h("youtube.com", "mpv {url}")),
        ("youtu.be → mpv", h("youtu.be", "mpv {url}")),
        ("Twitch → mpv", h("twitch.tv", "mpv {url}")),
        (
            "Images from any site → mpv",
            h(IMAGES, "mpv --image-display-duration=inf {url}"),
        ),
        (
            "Spotify → Spotify app",
            h("open.spotify.com", "spotify --uri={spotify_uri}"),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pattern: &str, command: &str) -> LinkHandler {
        LinkHandler {
            pattern: pattern.into(),
            command: command.into(),
            enabled: true,
        }
    }

    #[test]
    fn host_patterns_match_the_host_and_its_subdomains() {
        let y = "youtube.com";
        assert!(matches(y, "https://youtube.com/watch?v=x"));
        assert!(matches(y, "https://www.youtube.com/watch?v=x"));
        assert!(matches(y, "http://m.YouTube.com./watch?v=x"));
        assert!(matches(y, "https://user@music.youtube.com:443/x"));
        assert!(!matches(y, "https://notyoutube.com/watch"));
        assert!(!matches(y, "https://youtube.com.evil.example/watch"));
        assert!(!matches(y, "https://evil.example/?u=https://youtube.com/"));
        assert!(!matches(y, "ftp://youtube.com/x"));
        assert!(!matches(y, "javascript:youtube.com"));
        assert!(matches("*.example.org", "https://a.example.org/"));
        assert!(!matches("*.example.org", "https://example.org/"));
        assert!(matches("https://youtu.be", "https://youtu.be/abc"));
        assert!(!matches("", "https://youtu.be/abc"));
    }

    #[test]
    fn path_patterns_match_whole_segments() {
        let p = "open.spotify.com/track";
        assert!(matches(p, "https://open.spotify.com/track/123?si=a"));
        assert!(matches(p, "https://open.spotify.com/track"));
        assert!(!matches(p, "https://open.spotify.com/tracks/1"));
        assert!(!matches(p, "https://open.spotify.com/album/1"));
        assert!(matches(
            "open.spotify.com/track/",
            "https://open.spotify.com/track/1"
        ));
    }

    #[test]
    fn images_match_picture_files_on_any_site() {
        assert!(matches("images", "https://a.example/x/Photo.JPG?w=1#top"));
        assert!(matches(" Images ", "http://b.example:8080/a.webp"));
        assert!(!matches("images", "https://a.example/?f=a.png"));
        assert!(!matches("images", "https://a.example/a.png/page"));
        assert!(!matches("images", "https://images/"));
        assert!(!matches("images", "ftp://a.example/a.png"));
    }

    #[test]
    fn the_first_enabled_matching_handler_wins() {
        let mut off = h("youtube.com", "vlc");
        off.enabled = false;
        let hs = vec![
            off,
            h("youtube.com", "mpv {url}"),
            h("youtube.com", "other"),
        ];
        assert_eq!(
            find(&hs, "https://youtube.com/x").unwrap().command,
            "mpv {url}"
        );
        assert!(find(&hs, "https://example.com/").is_none());
        assert!(find(&[h("youtube.com", "  ")], "https://youtube.com/").is_none());
    }

    #[test]
    fn the_link_is_always_one_argument() {
        let url = "https://youtube.com/watch?v=a b;rm -rf ~&x=$(id)'\"";
        assert_eq!(argv("mpv {url}", url).unwrap(), vec!["mpv", url]);
        assert_eq!(argv("mpv", url).unwrap(), vec!["mpv", url]);
        assert_eq!(
            argv(
                "mpv --ytdl-format='best[height<=1080]' --title=\"zchat: {url}\"",
                url
            )
            .unwrap(),
            vec![
                "mpv".to_string(),
                "--ytdl-format=best[height<=1080]".into(),
                format!("--title=zchat: {url}"),
            ]
        );
        assert!(argv("   ", url).is_err());
        assert!(argv("mpv 'oops", url).is_err());
    }

    #[test]
    fn spotify_links_become_spotify_uris() {
        assert_eq!(
            spotify_uri("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC?si=abc"),
            "spotify:track:4uLU6hMCjMI75M1A2tKUQC"
        );
        assert_eq!(
            spotify_uri("https://open.spotify.com/intl-sv/album/1A2B"),
            "spotify:album:1A2B"
        );
        assert_eq!(
            spotify_uri("https://open.spotify.com/user/bob/playlist/9"),
            "spotify:user:bob:playlist:9"
        );
        assert_eq!(
            spotify_uri("https://open.spotify.com/"),
            "https://open.spotify.com/"
        );
        assert_eq!(
            spotify_uri("https://example.com/track/1"),
            "https://example.com/track/1"
        );
        assert_eq!(
            argv(
                "spotify --uri={spotify_uri}",
                "https://open.spotify.com/track/X"
            )
            .unwrap(),
            vec!["spotify", "--uri=spotify:track:X"]
        );
    }

    #[test]
    fn presets_match_their_sites() {
        let hs: Vec<LinkHandler> = presets().into_iter().map(|(_, h)| h).collect();
        assert_eq!(
            find(&hs, "https://www.youtube.com/watch?v=1")
                .unwrap()
                .command,
            "mpv {url}"
        );
        assert_eq!(
            find(&hs, "https://youtu.be/1").unwrap().command,
            "mpv {url}"
        );
        assert!(find(&hs, "https://open.spotify.com/track/1")
            .unwrap()
            .command
            .starts_with("spotify"));
    }
}
