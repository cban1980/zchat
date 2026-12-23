//! mIRC-style text formatting parser (pure logic, no GUI types).

/// A text color: either an mIRC palette index or a direct RGB value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// mIRC color code, `0..=98` (99 means "default").
    Mirc(u8),
    Rgb(u8, u8, u8),
}

/// Formatting state attached to a span of text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub monospace: bool,
    pub reverse: bool,
    pub fg: Option<Color>,
    pub bg: Option<Color>,
}

/// A run of text with uniform style, optionally a hyperlink.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub url: Option<String>,
}

/// Extended mIRC colors for codes 16..=98.
#[cfg(feature = "gui")]
const EXTENDED: [&str; 83] = [
    "470000", "472100", "474700", "324700", "004700", "00472c", "004747", "002747", "000047",
    "2e0047", "470047", "47002a", "740000", "743a00", "747400", "517400", "007400", "007449",
    "007474", "004074", "000074", "4b0074", "740074", "740045", "b50000", "b56300", "b5b500",
    "7db500", "00b500", "00b571", "00b5b5", "0063b5", "0000b5", "7d00b5", "b500b5", "b5006b",
    "ff0000", "ff8c00", "ffff00", "b2ff00", "00ff00", "00ffa0", "00ffff", "008cff", "0000ff",
    "a500ff", "ff00ff", "ff0098", "ff5959", "ffb459", "ffff71", "cfff60", "6fff6f", "65ffc9",
    "6dffff", "59b4ff", "5959ff", "c459ff", "ff66ff", "ff59bc", "ff9c9c", "ffd39c", "ffff9c",
    "e2ff9c", "9cff9c", "9cffdb", "9cffff", "9cd3ff", "9c9cff", "dc9cff", "ff9cff", "ff94d3",
    "000000", "131313", "282828", "363636", "4d4d4d", "656565", "818181", "9f9f9f", "bcbcbc",
    "e2e2e2", "ffffff",
];

/// Convert a color to a CSS color string. `palette16` supplies codes 0–15.
/// Returns `None` for code 99 (default), out-of-range codes, or a missing palette entry.
#[cfg(feature = "gui")]
pub fn color_css(c: Color, palette16: &[String]) -> Option<String> {
    match c {
        Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
        Color::Mirc(n) if n < 16 => palette16.get(n as usize).cloned(),
        Color::Mirc(n) if n <= 98 => Some(format!("#{}", EXTENDED[n as usize - 16])),
        Color::Mirc(_) => None,
    }
}

fn take_digits(chars: &[char], i: &mut usize) -> Option<u8> {
    let mut n: Option<u8> = None;
    for _ in 0..2 {
        match chars.get(*i).and_then(|c| c.to_digit(10)) {
            Some(d) => {
                n = Some(n.unwrap_or(0) * 10 + d as u8);
                *i += 1;
            }
            None => break,
        }
    }
    n
}

fn take_hex(chars: &[char], i: &mut usize) -> Option<Color> {
    let digits = chars.get(*i..*i + 6)?;
    let mut v = [0u8; 6];
    for (slot, c) in v.iter_mut().zip(digits) {
        *slot = c.to_digit(16)? as u8;
    }
    *i += 6;
    Some(Color::Rgb(
        v[0] << 4 | v[1],
        v[2] << 4 | v[3],
        v[4] << 4 | v[5],
    ))
}

fn flush(buf: &mut String, style: &Style, out: &mut Vec<Span>) {
    if buf.is_empty() {
        return;
    }
    let text = std::mem::take(buf);
    match out.last_mut() {
        Some(last) if last.style == *style => last.text.push_str(&text),
        _ => out.push(Span {
            text,
            style: style.clone(),
            url: None,
        }),
    }
}

/// Parse mIRC formatting into spans. Adjacent text with identical style merges.
/// URLs are split into their own spans with `url: Some(..)`, keeping the style.
pub fn parse(input: &str) -> Vec<Span> {
    let chars: Vec<char> = input.chars().collect();
    let mut merged: Vec<Span> = Vec::new();
    let mut style = Style::default();
    let mut buf = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        i += 1;
        let is_code = matches!(
            ch,
            '\x02' | '\x1d' | '\x1f' | '\x1e' | '\x11' | '\x16' | '\x0f' | '\x03' | '\x04'
        );
        if !is_code {
            buf.push(ch);
            continue;
        }
        flush(&mut buf, &style, &mut merged);
        match ch {
            '\x02' => style.bold = !style.bold,
            '\x1d' => style.italic = !style.italic,
            '\x1f' => style.underline = !style.underline,
            '\x1e' => style.strike = !style.strike,
            '\x11' => style.monospace = !style.monospace,
            '\x16' => style.reverse = !style.reverse,
            '\x0f' => style = Style::default(),
            '\x03' => match take_digits(&chars, &mut i) {
                None => {
                    style.fg = None;
                    style.bg = None;
                }
                Some(fg) => {
                    style.fg = Some(Color::Mirc(fg));
                    if chars.get(i) == Some(&',')
                        && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit())
                    {
                        i += 1;
                        if let Some(bg) = take_digits(&chars, &mut i) {
                            style.bg = Some(Color::Mirc(bg));
                        }
                    }
                }
            },
            '\x04' => match take_hex(&chars, &mut i) {
                None => {
                    style.fg = None;
                    style.bg = None;
                }
                Some(fg) => {
                    style.fg = Some(fg);
                    if chars.get(i) == Some(&',') {
                        let mut j = i + 1;
                        if let Some(bg) = take_hex(&chars, &mut j) {
                            style.bg = Some(bg);
                            i = j;
                        }
                    }
                }
            },
            _ => unreachable!(),
        }
    }
    flush(&mut buf, &style, &mut merged);

    let mut out = Vec::new();
    for span in merged {
        let mut pos = 0;
        for (s, e) in find_urls(&span.text) {
            if s > pos {
                out.push(Span {
                    text: span.text[pos..s].to_string(),
                    style: span.style.clone(),
                    url: None,
                });
            }
            let t = span.text[s..e].to_string();
            out.push(Span {
                url: Some(t.clone()),
                text: t,
                style: span.style.clone(),
            });
            pos = e;
        }
        if pos < span.text.len() {
            out.push(Span {
                text: span.text[pos..].to_string(),
                style: span.style,
                url: None,
            });
        }
    }
    out
}

/// Remove all formatting codes, returning plain text.
pub fn strip(input: &str) -> String {
    parse(input).into_iter().map(|s| s.text).collect()
}

const PREFIXES: [&str; 6] = ["https://", "http://", "ftp://", "ircs://", "irc://", "www."];

/// Find URLs (http, https, ftp, irc, ircs, and `www.`-prefixed). Returns byte ranges.
/// The link in `text` that covers character `at` (the chat view's link
/// tag spans the link's text; this picks the right one should two touch).
pub fn url_at_char(text: &str, at: usize) -> Option<String> {
    let at_byte = text.char_indices().nth(at).map_or(text.len(), |(b, _)| b);
    find_urls(text)
        .into_iter()
        .find(|&(s, e)| s <= at_byte && at_byte < e)
        .map(|(s, e)| text[s..e].to_string())
}

pub fn find_urls(text: &str) -> Vec<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let mut res = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        // Earliest prefix occurrence at/after pos that starts at a word boundary.
        let mut best: Option<(usize, usize)> = None; // (start, prefix_len)
        for p in PREFIXES {
            let mut from = pos;
            while let Some(off) = lower[from..].find(p) {
                let s = from + off;
                let boundary = text[..s]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric());
                if boundary {
                    if best.is_none_or(|(bs, _)| s < bs) {
                        best = Some((s, p.len()));
                    }
                    break;
                }
                from = s + 1;
            }
        }
        let Some((start, plen)) = best else { break };
        let mut end = start
            + text[start..]
                .find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"')
                .unwrap_or(text.len() - start);
        // Trim trailing punctuation.
        loop {
            let url = &text[start..end];
            let Some(last) = url.chars().next_back() else {
                break;
            };
            let trim = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' => true,
                ')' => url.matches(')').count() > url.matches('(').count(),
                ']' => url.matches(']').count() > url.matches('[').count(),
                '}' => url.matches('}').count() > url.matches('{').count(),
                _ => false,
            };
            if !trim {
                break;
            }
            end -= last.len_utf8();
        }
        if end > start + plen {
            res.push((start, end));
            pos = end;
        } else {
            pos = start + plen;
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(t: &str) -> Span {
        Span {
            text: t.into(),
            style: Style::default(),
            url: None,
        }
    }

    #[test]
    fn plain_text() {
        assert_eq!(parse("hello"), vec![plain("hello")]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn bold_toggle() {
        let s = parse("a\x02b\x02c");
        assert_eq!(s.len(), 3);
        assert!(!s[0].style.bold);
        assert!(s[1].style.bold);
        assert_eq!(s[1].text, "b");
        assert!(!s[2].style.bold);
    }

    #[test]
    fn other_toggles() {
        let s = parse("\x1dA\x1fB\x1eC\x11D\x16E");
        assert!(s[0].style.italic);
        assert!(s[1].style.italic && s[1].style.underline);
        assert!(s[2].style.strike);
        assert!(s[3].style.monospace);
        assert!(s[4].style.reverse);
    }

    #[test]
    fn color_fg_only() {
        let s = parse("\x034red");
        assert_eq!(s[0].style.fg, Some(Color::Mirc(4)));
        assert_eq!(s[0].style.bg, None);
        assert_eq!(s[0].text, "red");
    }

    #[test]
    fn color_fg_bg_two_digits() {
        let s = parse("\x0304,12hi");
        assert_eq!(s[0].style.fg, Some(Color::Mirc(4)));
        assert_eq!(s[0].style.bg, Some(Color::Mirc(12)));
        assert_eq!(s[0].text, "hi");
    }

    #[test]
    fn color_digits_limited_to_two() {
        let s = parse("\x03123");
        assert_eq!(s[0].style.fg, Some(Color::Mirc(12)));
        assert_eq!(s[0].text, "3");
    }

    #[test]
    fn comma_not_followed_by_digit() {
        let s = parse("\x034,hi");
        assert_eq!(s[0].style.fg, Some(Color::Mirc(4)));
        assert_eq!(s[0].style.bg, None);
        assert_eq!(s[0].text, ",hi");
    }

    #[test]
    fn bare_color_resets() {
        let s = parse("\x034,5a\x03b");
        assert_eq!(s[0].style.fg, Some(Color::Mirc(4)));
        assert_eq!(s[1].style.fg, None);
        assert_eq!(s[1].style.bg, None);
        assert_eq!(s[1].text, "b");
    }

    #[test]
    fn reset_all() {
        let s = parse("\x02\x1d\x034a\x0fb");
        assert!(s[0].style.bold && s[0].style.italic);
        assert_eq!(s[1].style, Style::default());
        assert_eq!(s[1].text, "b");
    }

    #[test]
    fn hex_colors() {
        let s = parse("\x04ff8000,00ff00x\x04y");
        assert_eq!(s[0].style.fg, Some(Color::Rgb(255, 128, 0)));
        assert_eq!(s[0].style.bg, Some(Color::Rgb(0, 255, 0)));
        assert_eq!(s[1].style.fg, None);
        assert_eq!(s[1].style.bg, None);
        assert_eq!(s[1].text, "y");
    }

    #[test]
    fn hex_fg_only_and_invalid() {
        let s = parse("\x04AABBCC,zz");
        assert_eq!(s[0].style.fg, Some(Color::Rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(s[0].style.bg, None);
        assert_eq!(s[0].text, ",zz");
        let s = parse("\x04xyz");
        assert_eq!(s[0].style.fg, None);
        assert_eq!(s[0].text, "xyz");
    }

    #[test]
    fn span_merging() {
        let s = parse("a\x02\x02b\x0fc");
        assert_eq!(s, vec![plain("abc")]);
    }

    #[test]
    fn strip_removes_codes() {
        assert_eq!(
            strip("\x02bold\x0f \x0304,12col\x03 \x04ff0000hex\x04!"),
            "bold col hex!"
        );
        assert_eq!(strip("plain"), "plain");
        assert_eq!(strip("see https://a.com/x."), "see https://a.com/x.");
    }

    #[test]
    fn url_span_split_keeps_style() {
        let s = parse("\x02go https://example.com/a now");
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].text, "go ");
        assert_eq!(s[1].url.as_deref(), Some("https://example.com/a"));
        assert!(s[1].style.bold);
        assert_eq!(s[2].text, " now");
        assert_eq!(s[2].url, None);
    }

    #[test]
    fn urls_trailing_punct() {
        let t = "visit http://example.com/foo, or www.example.org!";
        let u = find_urls(t);
        assert_eq!(u.len(), 2);
        assert_eq!(&t[u[0].0..u[0].1], "http://example.com/foo");
        assert_eq!(&t[u[1].0..u[1].1], "www.example.org");
    }

    #[test]
    fn urls_in_parens_and_quotes() {
        let t = "(see https://example.com/a) and \"ftp://h/f\"?";
        let u = find_urls(t);
        assert_eq!(&t[u[0].0..u[0].1], "https://example.com/a");
        assert_eq!(&t[u[1].0..u[1].1], "ftp://h/f");
    }

    #[test]
    fn urls_balanced_parens() {
        let t = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
        assert_eq!(find_urls(t), vec![(0, t.len())]);
        let t2 = "x https://en.wikipedia.org/wiki/Rust_(programming_language). ok";
        let u = find_urls(t2);
        assert_eq!(
            &t2[u[0].0..u[0].1],
            "https://en.wikipedia.org/wiki/Rust_(programming_language)"
        );
    }

    #[test]
    fn urls_irc_schemes_and_case() {
        let t = "irc://a/b ircs://c:6697/#d HTTP://X.ORG";
        let u = find_urls(t);
        assert_eq!(u.len(), 3);
        assert_eq!(&t[u[1].0..u[1].1], "ircs://c:6697/#d");
        assert_eq!(&t[u[2].0..u[2].1], "HTTP://X.ORG");
    }

    #[test]
    fn url_at_char_picks_the_link_under_the_pointer() {
        let t = "https://a.example/x";
        assert_eq!(url_at_char(t, 0).as_deref(), Some(t));
        assert_eq!(url_at_char(t, 18).as_deref(), Some(t));
        assert_eq!(url_at_char(t, 19), None);
        // Non-ASCII before the pointer: offsets are characters, not bytes.
        let t = "https://räksmörgås.example/å";
        assert_eq!(url_at_char(t, 27).as_deref(), Some(t));
        // Two links that touch (one tagged range): each half finds its own.
        let t = "https://a.example/ https://b.example/";
        assert_eq!(url_at_char(t, 2).as_deref(), Some("https://a.example/"));
        assert_eq!(url_at_char(t, 25).as_deref(), Some("https://b.example/"));
        assert_eq!(url_at_char(t, 18), None);
    }

    #[test]
    fn urls_none() {
        assert!(find_urls("no links here, http:// alone, www. nope").is_empty());
        assert!(find_urls("awww.example.com").is_empty());
    }

    #[cfg(feature = "gui")]
    #[test]
    fn color_css_palette_and_extended() {
        let pal: Vec<String> = (0..16).map(|i| format!("#p{i}")).collect();
        assert_eq!(color_css(Color::Mirc(3), &pal).as_deref(), Some("#p3"));
        assert_eq!(color_css(Color::Mirc(16), &pal).as_deref(), Some("#470000"));
        assert_eq!(color_css(Color::Mirc(52), &pal).as_deref(), Some("#ff0000"));
        assert_eq!(color_css(Color::Mirc(98), &pal).as_deref(), Some("#ffffff"));
        assert_eq!(color_css(Color::Mirc(99), &pal), None);
        assert_eq!(color_css(Color::Mirc(5), &[]), None);
        assert_eq!(
            color_css(Color::Rgb(1, 2, 255), &pal).as_deref(),
            Some("#0102ff")
        );
    }
}
