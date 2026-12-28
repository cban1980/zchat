//! Previews from sites that scripts describe (`Zchat.preview_site`).
//!
//! A script only says which links are posts, where to ask about one and which
//! domains the pictures come from. The asking is done here, with the same
//! rules as every other preview (see the parent module), and nothing a site
//! answers can lead outside those domains.

use std::sync::{Arc, RwLock};

use anyhow::{bail, Context, Result};
use serde_json::Value;

use super::{clean, get, Fetched, Url, MAX_IMAGE};
use crate::config::Network;

/// Pages are big; what is wanted can be anywhere in them.
const MAX_PAGE: usize = 2 * 1024 * 1024;
/// Characters shown of a post.
const MAX_TEXT: usize = 280;

static SITES: RwLock<Vec<Arc<Site>>> = RwLock::new(Vec::new());

/// Use `sites`, a script's descriptions, from now on. Returns what is wrong
/// with those left out.
pub fn set(sites: &Value) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut good = Vec::new();
    for v in sites.as_array().into_iter().flatten() {
        match Site::new(v) {
            Ok(s) => good.push(Arc::new(s)),
            Err(e) => wrong.push(format!(
                "preview_site {}: {e:#}",
                v["name"].as_str().unwrap_or("?")
            )),
        }
    }
    *SITES.write().unwrap_or_else(|e| e.into_inner()) = good;
    wrong
}

#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    name: String,
    links: Vec<Pattern>,
    /// Where to ask: an address with `{link}`, `{1}`, … in it. Empty: the
    /// link itself.
    ask: String,
    /// Don't ask; `picture` is all there is.
    silent: bool,
    /// The JSON starts after this text in the answer.
    after: String,
    /// Paths into the JSON ("author.name", "pics.0.url"), first match wins.
    title: Vec<String>,
    author: Vec<String>,
    /// The same, or an address with `{1}` in it.
    picture: Vec<String>,
    /// Domains its pictures come from.
    pictures: Vec<String>,
    video: bool,
}

/// A link of a site, and what its pattern's wildcards stood for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    site: Arc<Site>,
    link: String,
    parts: Vec<String>,
}

/// "x.com/*/status/#": "*" is any segment, "#" a number, and more may follow.
/// "*.example.org/…" is any name under example.org; "…/watch?v=*" a parameter.
#[derive(Debug, PartialEq, Eq)]
struct Pattern {
    host: String,
    path: Vec<String>,
    /// Ends in "/$": nothing may follow.
    whole: bool,
    query: Option<(String, String)>,
}

impl Pattern {
    fn new(s: &str) -> Result<Pattern> {
        let (s, query) = match s.split_once('?') {
            Some((s, q)) => (s, Some(q.split_once('=').context("bad parameter")?)),
            None => (s, None),
        };
        let (host, path) = s.split_once('/').unwrap_or((s, ""));
        // A pattern for every site would be a way around "off by default".
        if host
            .trim_start_matches("*.")
            .split('.')
            .filter(|p| !p.is_empty())
            .count()
            < 2
            || host.trim_start_matches("*.").contains('*')
        {
            bail!("{s} names no site");
        }
        let (path, whole) = match path.strip_suffix('$') {
            Some(path) => (path, true),
            None => (path, false),
        };
        Ok(Pattern {
            whole,
            host: host.to_ascii_lowercase(),
            path: path
                .split('/')
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect(),
            query: query.map(|(k, v)| (k.to_string(), v.to_string())),
        })
    }

    /// The link without what only tracks people, and the wildcards' values.
    fn fit(&self, u: &Url) -> Option<(String, Vec<String>)> {
        let host = u.host.trim_end_matches('.');
        let mut parts = Vec::new();
        if let Some(domain) = self.host.strip_prefix("*.") {
            parts.push(host.strip_suffix(domain)?.strip_suffix('.')?.to_string());
        } else {
            let bare = ["", "www.", "m.", "mobile."]
                .iter()
                .filter_map(|p| host.strip_prefix(p));
            if !bare.into_iter().any(|h| h == self.host) {
                return None;
            }
        }
        let (path, query) = u.path.split_once('?').unwrap_or((&u.path, ""));
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if segments.len() < self.path.len() || (self.whole && segments.len() > self.path.len()) {
            return None;
        }
        let mut matches = |want: &str, is: &str| match want {
            "*" | "#" => {
                let ok = !is.is_empty() && (want == "*" || is.bytes().all(|b| b.is_ascii_digit()));
                parts.push(is.to_string());
                ok
            }
            // "v*": starts with v.
            w => match w.strip_suffix('*') {
                Some(start) => {
                    parts.push(is.to_string());
                    is.starts_with(start)
                }
                None => w == is,
            },
        };
        if !self.path.iter().zip(&segments).all(|(w, s)| matches(w, s)) {
            return None;
        }
        let mut link = format!("https://{host}/{}", segments.join("/"));
        if path.ends_with('/') && !segments.is_empty() {
            link.push('/'); // some insist on it
        }
        if let Some((key, want)) = &self.query {
            let is = query
                .split('&')
                .find_map(|q| q.strip_prefix(key.as_str())?.strip_prefix('='))?;
            if !matches(want, is) {
                return None;
            }
            link.push_str(&format!("?{key}={is}"));
        }
        Some((link, parts))
    }
}

/// The post `u` leads to, if a script described its site.
pub(super) fn find(u: &Url) -> Option<Post> {
    if u.port != 443 {
        return None;
    }
    let sites = SITES.read().unwrap_or_else(|e| e.into_inner());
    sites.iter().find_map(|site| {
        let (link, parts) = site.links.iter().find_map(|p| p.fit(u))?;
        Some(Post {
            site: site.clone(),
            link,
            parts,
        })
    })
}

/// What a site said about a post.
#[derive(Debug, Default, PartialEq)]
struct Said {
    title: String,
    author: String,
    picture: Option<String>,
}

impl Post {
    pub(super) async fn fetch(&self, net: &Network) -> Result<Fetched> {
        let site = &self.site;
        let mut said = Said::default();
        if !site.silent {
            // (Asked for JSON too, some answer with that instead of the page.)
            let answer = if site.ask.is_empty() {
                get(&self.link, net, "text/html", MAX_PAGE).await?
            } else {
                get(&self.fill(&site.ask), net, "", MAX_PAGE).await?
            };
            said = site.read(&String::from_utf8_lossy(&answer));
        }
        if said.picture.is_none() {
            let made = site.picture.iter().find(|p| p.contains("://"));
            said.picture = made.map(|p| self.fill(p));
        }
        let title = site.caption(&said);
        let image = match said.picture.filter(|p| site.is_picture(p, &self.link)) {
            // The words alone are still a preview.
            Some(p) => match get(&p, net, "image/", MAX_IMAGE).await {
                Ok(i) => Some(i),
                Err(e) if title.is_none() => return Err(e),
                Err(_) => None,
            },
            None => None,
        };
        if image.is_none() && title.is_none() {
            bail!("{} shows nothing without logging in", site.name);
        }
        Ok(Fetched {
            image,
            title: Some(title.unwrap_or_else(|| site.name.clone())),
            video: site.video,
        })
    }

    /// `{link}` and `{1}`, `{2}`, … in an address, percent-encoded.
    fn fill(&self, address: &str) -> String {
        let mut out = address.replace("{link}", &encode(&self.link));
        for (i, p) in self.parts.iter().enumerate() {
            out = out.replace(&format!("{{{}}}", i + 1), &encode(p));
        }
        out
    }
}

impl Site {
    fn new(v: &Value) -> Result<Site> {
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let list = |k: &str| -> Vec<String> {
            match &v[k] {
                Value::Array(a) => a.iter().filter_map(|s| Some(s.as_str()?.into())).collect(),
                Value::String(s) => vec![s.clone()],
                _ => vec![],
            }
        };
        let site = Site {
            name: clean(&text("name"), 30),
            links: list("links")
                .iter()
                .map(|l| Pattern::new(l))
                .collect::<Result<_>>()?,
            ask: text("ask"),
            silent: v["ask"] == Value::Bool(false),
            after: text("after"),
            title: list("title"),
            author: list("author"),
            picture: list("picture"),
            pictures: list("pictures"),
            video: v["video"] == Value::Bool(true),
        };
        if site.name.is_empty() || site.links.is_empty() {
            bail!("needs a name and links");
        }
        Ok(site)
    }

    fn read(&self, answer: &str) -> Said {
        let json = if self.after.is_empty() {
            Some(answer.trim_start()).filter(|a| a.starts_with(['{', '[']))
        } else {
            answer.split_once(self.after.as_str()).map(|(_, rest)| rest)
        };
        let Some(json) = json else {
            return self.page_tags(answer);
        };
        // One value; what follows it is the rest of the page.
        let Some(Ok(v)) = serde_json::Deserializer::from_str(json)
            .into_iter::<Value>()
            .next()
        else {
            return Said::default();
        };
        let pick = |paths: &[String], default: &[&str]| {
            let default = default.iter().copied();
            let paths = paths
                .iter()
                .map(String::as_str)
                .filter(|p| !p.contains("://"));
            let found = if paths.clone().next().is_none() {
                default.filter_map(|p| at(&v, p)).next()
            } else {
                paths.filter_map(|p| at(&v, p)).next()
            };
            found.unwrap_or_default().to_string()
        };
        let mut title = pick(&self.title, &["title"]);
        if title.is_empty() {
            // Posts without a title: oEmbed has the text in its HTML.
            title = first_paragraph(at(&v, "html").unwrap_or_default());
        }
        let photo = v["type"] == "photo";
        let default: &[&str] = if photo {
            &["url", "thumbnail_url"]
        } else {
            &["thumbnail_url"]
        };
        Said {
            title: unescape(&without_tags(&title)),
            author: unescape(&pick(&self.author, &["author_name"])),
            picture: picture(&pick(&self.picture, default)),
        }
    }

    /// The `og:` (or `twitter:`) tags of a page. `title` and `author` say
    /// which of "title" and "description" to use.
    fn page_tags(&self, page: &str) -> Said {
        let (mut title, mut about, mut image) = (String::new(), String::new(), None);
        for tag in page.split("<meta").skip(1) {
            let attrs = attributes(tag);
            let attr = |names: &[&str]| {
                attrs
                    .iter()
                    .find(|(k, _)| names.iter().any(|n| k.eq_ignore_ascii_case(n)))
                    .map(|(_, v)| *v)
            };
            let (Some(key), Some(value)) = (attr(&["property", "name"]), attr(&["content"])) else {
                continue;
            };
            let value = unescape(value);
            match key.strip_prefix("og:").or(key.strip_prefix("twitter:")) {
                Some("title") if title.is_empty() => title = value,
                Some("description") if about.is_empty() => about = value,
                Some("image") if image.is_none() => image = picture(&value),
                _ => {}
            }
        }
        let pick = |paths: &[String], default: &str| match paths.first().map(String::as_str) {
            Some("title") => title.clone(),
            Some("description") => about.clone(),
            Some(_) => String::new(),
            None => default.to_string(),
        };
        let mut said = Said {
            title: pick(&self.title, &title),
            author: pick(&self.author, ""),
            picture: image,
        };
        if said.title.is_empty() && said.author.is_empty() {
            said.title = if title.is_empty() { about } else { title };
        }
        said
    }

    fn is_picture(&self, url: &str, link: &str) -> bool {
        let under = |host: &str, domain: &str| {
            host.strip_suffix(domain)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        };
        let (Ok(u), Ok(link)) = (Url::parse(url), Url::parse(link)) else {
            return false;
        };
        under(&u.host, link.host.trim_start_matches("www."))
            || self.pictures.iter().any(|d| under(&u.host, d))
    }

    /// "text — author (Site)"; `None` if the site said neither.
    fn caption(&self, said: &Said) -> Option<String> {
        let title = clean(&said.title, MAX_TEXT);
        let author = clean(&said.author, 60);
        // Some answer with their own name when they mean "log in first".
        let named = |s: &str| s.eq_ignore_ascii_case(&self.name);
        let what = match (
            title.is_empty() || named(&title),
            author.is_empty() || named(&author) || title.contains(&author),
        ) {
            (true, true) => return None,
            (true, false) => author,
            (false, true) => title,
            (false, false) => format!("{title} — {author}"),
        };
        // "Cat - Wikipedia" says it already. (Not "X", that is just a letter.)
        let said = self.name.len() > 2 && what.to_lowercase().contains(&self.name.to_lowercase());
        Some(if said {
            what
        } else {
            format!("{what} ({})", self.name)
        })
    }
}

/// The text at `path` ("a.b.0") in `v`.
fn at<'a>(v: &'a Value, path: &str) -> Option<&'a str> {
    let found = path.split('.').try_fold(v, |v, key| match v {
        Value::Array(a) => a.get(key.parse::<usize>().ok()?),
        _ => v.get(key),
    });
    found?.as_str().filter(|s| !s.is_empty())
}

fn first_paragraph(html: &str) -> String {
    html.split_once("<p")
        .and_then(|(_, r)| r.split_once('>'))
        .and_then(|(_, r)| r.split_once("</p>"))
        .map_or(String::new(), |(p, _)| p.to_string())
}

/// `s` as the value of a query parameter.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn picture(url: &str) -> Option<String> {
    let url = url.trim();
    match url.strip_prefix("//") {
        Some(rest) => Some(format!("https://{rest}")),
        None => (!url.is_empty()).then(|| url.to_string()),
    }
}

fn without_tags(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some((text, tag)) = rest.split_once('<') {
        out.push_str(text);
        if tag.starts_with("br") {
            out.push(' ');
        }
        rest = tag.split_once('>').map_or("", |(_, r)| r);
    }
    out + rest
}

/// The attributes at the start of `tag`, up to its ">".
fn attributes(tag: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = tag.trim_start();
    // A tag has a handful; a page can't make this take long.
    while out.len() < 12 && !rest.is_empty() && !rest.starts_with(['>', '/']) {
        let Some(end) = rest.find(|c: char| c == '=' || c == '>' || c.is_whitespace()) else {
            break;
        };
        let name = &rest[..end];
        rest = rest[end..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            if rest.starts_with('>') || name.is_empty() {
                break;
            }
            continue;
        };
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (value, after) = match quote {
            Some(q) => match value[1..].split_once(q) {
                Some(v) => v,
                None => break,
            },
            None => value.split_at(
                value
                    .find(|c: char| c == '>' || c.is_whitespace())
                    .unwrap_or(value.len()),
            ),
        };
        out.push((name, value));
        rest = after.trim_start();
    }
    out
}

/// HTML's `&…;` as characters.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let known = rest[1..]
            .find(';')
            .filter(|n| *n <= 8)
            .and_then(|n| Some((character(&rest[1..=n])?, n + 2)));
        let (c, len) = known.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out + rest
}

fn character(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let code = match n.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => n.parse(),
        };
        return char::from_u32(code.ok()?);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "bull" => '•',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn site(v: Value) -> Site {
        Site::new(&v).unwrap()
    }

    fn fit(pattern: &str, link: &str) -> Option<(String, Vec<String>)> {
        Pattern::new(pattern)
            .unwrap()
            .fit(&Url::parse(link).unwrap())
    }

    #[test]
    fn links_fit_patterns() {
        let x = "x.com/*/status/#";
        let (link, parts) = fit(x, "https://www.x.com/jack/status/20/photo/1?s=46").unwrap();
        assert_eq!(link, "https://www.x.com/jack/status/20/photo/1");
        assert_eq!(parts, ["jack", "20"]);
        assert!(fit(x, "https://mobile.x.com/jack/status/20").is_some());
        for link in [
            "https://x.com/jack",
            "https://x.com/jack/status/20a",
            "https://x.com.evil.example/jack/status/20",
            "https://notx.com/jack/status/20",
            "https://evil.x.com/jack/status/20",
        ] {
            assert_eq!(fit(x, link), None, "{link}");
        }
        let blog = "*.tumblr.com/post/#";
        assert_eq!(
            fit(blog, "https://a.tumblr.com/post/1/x").unwrap().1,
            ["a", "1"]
        );
        assert_eq!(fit(blog, "https://tumblr.com/post/1"), None);
        assert_eq!(fit(blog, "https://eviltumblr.com/post/1"), None);
        let watch = "facebook.com/watch?v=#";
        assert_eq!(
            fit(watch, "https://facebook.com/watch/?t=1&v=12&x=y").unwrap(),
            (
                "https://facebook.com/watch/?v=12".into(),
                vec!["12".to_string()]
            )
        );
        assert_eq!(fit(watch, "https://facebook.com/watch"), None);
        assert!(fit("rumble.com/v*", "https://rumble.com/v1ab-x.html").is_some());
        assert_eq!(fit("rumble.com/v*", "https://rumble.com/about"), None);
        assert!(fit("imgur.com/*/$", "https://imgur.com/lWsnD/?x=1").is_some());
        assert_eq!(fit("imgur.com/*/$", "https://imgur.com/a/lWsnD"), None);
        for bad in [
            "*/a.png",
            "*.com/x",
            "*.*/x",
            "localhost/x",
            "a.example/x?v",
        ] {
            assert!(Pattern::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn addresses_are_filled_in_safely() {
        let post = Post {
            site: Arc::new(site(json!({"name": "S", "links": ["s.example/*"]}))),
            link: "https://s.example/a?b".into(),
            parts: vec!["../x?y".into()],
        };
        assert_eq!(
            post.fill("https://o.example/{1}?u={link}"),
            "https://o.example/..%2Fx%3Fy?u=https%3A%2F%2Fs.example%2Fa%3Fb"
        );
    }

    #[test]
    fn pictures_only_from_the_site() {
        let ig = site(
            json!({"name": "I", "links": ["instagram.com/p/*"], "pictures": ["cdninstagram.com"]}),
        );
        let ok = |u: &str| ig.is_picture(u, "https://www.instagram.com/p/x");
        assert!(ok("https://scontent.cdninstagram.com/v/x.jpg?a=1"));
        assert!(ok("https://static.instagram.com/x.jpg"));
        assert!(!ok("https://cdninstagram.com.evil.example/x.jpg"));
        assert!(!ok("https://evilcdninstagram.com/x.jpg"));
        assert!(!ok("https://192.168.0.1/x.jpg"));
    }

    #[test]
    fn answers() {
        let plain = site(json!({"name": "X", "links": ["x.com/*"]}));
        let said = plain.read(r#"{"author_name":"Elon","html":"<blockquote><p lang=\"en\">the bird<br>is &lt;b&gt; <a href=\"x\">free</a></p>&mdash; Elon</blockquote>"}"#);
        assert_eq!(said.title, "the bird is <b> free");
        assert_eq!(
            plain.caption(&said).unwrap(),
            "the bird is <b> free — Elon (X)"
        );
        let said = plain.read(r#"{"title":"T","thumbnail_url":"//s.example/x"}"#);
        assert_eq!(said.picture.unwrap(), "https://s.example/x");
        assert_eq!(plain.read("{broken"), Said::default());

        let tiktok = site(
            json!({"name": "T", "links": ["t.example/*"], "after": "\"item\":",
            "title": "desc", "author": "author.nick", "picture": ["no.such", "pics.1.url"]}),
        );
        let said = tiktok.read(r#"<script>{"a":{"item":{"desc":"Summer","author":{"nick":"leah"},"pics":[0,{"url":"https:\u002F\u002Fp.example\u002Fx"}]},"z":1}}</script>"#);
        assert_eq!((&*said.title, &*said.author), ("Summer", "leah"));
        assert_eq!(said.picture.unwrap(), "https://p.example/x");
    }

    #[test]
    fn page_tags_in_any_order_and_quotes() {
        let page = r#"<head><meta charset=utf-8><meta content='What &quot;I&quot; said &#x1F44B;' property="og:description">
            <meta name="twitter:title" content="Some > One"/><meta property=og:image content=https://cdn.bsky.app/a?b&amp;c>
            <meta property="og:image" content="https://second.example/">"#;
        let want = Said {
            title: "What \"I\" said 👋".into(),
            author: "Some > One".into(),
            picture: Some("https://cdn.bsky.app/a?b&c".into()),
        };
        let post = site(json!({"name": "S", "links": ["s.example/*"],
            "title": "description", "author": "title"}));
        assert_eq!(post.read(page), want);
        let plain = site(json!({"name": "S", "links": ["s.example/*"]}));
        assert_eq!(plain.read(page).title, "Some > One");
        assert_eq!(plain.read(page).author, "");
        for broken in [
            "<meta",
            "<meta property=\"og:title\" content=\"x",
            "<meta =",
            "<meta a=\"é",
        ] {
            assert_eq!(plain.read(broken), Said::default(), "{broken}");
        }
    }

    #[test]
    fn captions() {
        let s = site(json!({"name": "X", "links": ["x.com/*"]}));
        let c = |title: &str, author: &str| {
            s.caption(&Said {
                title: title.into(),
                author: author.into(),
                picture: None,
            })
        };
        assert_eq!(c("", ""), None);
        assert_eq!(c("x", ""), None);
        assert_eq!(c("", "bob").unwrap(), "bob (X)");
        assert_eq!(c("hi", "").unwrap(), "hi (X)");
        assert_eq!(c("bob on X: hi", "bob").unwrap(), "bob on X: hi (X)");
    }

    #[test]
    fn captions_name_the_site_once() {
        let s = site(json!({"name": "Wikipedia", "links": ["*.wikipedia.org/wiki/*"]}));
        let said = s.read(r#"<meta property="og:title" content="Cat - Wikipedia">"#);
        assert_eq!(s.caption(&said).unwrap(), "Cat - Wikipedia");
    }

    #[test]
    fn entities() {
        assert_eq!(
            unescape("a &amp;amp; b &nope; &#39;&#xD800;&"),
            "a &amp; b &nope; '&#xD800;&"
        );
        assert_eq!(unescape("&ååååå;"), "&ååååå;");
    }

    /// Asks real sites. ZCHAT_SITES: a JSON file with what scripts describe;
    /// ZCHAT_LINKS: a file with links, one on each line.
    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn live_sites() {
        let file = |k: &str| std::fs::read_to_string(std::env::var(k).expect(k)).unwrap();
        assert_eq!(
            set(&serde_json::from_str(&file("ZCHAT_SITES")).unwrap()),
            [""; 0]
        );
        let ask = |link: String| async move {
            let Some(target) = super::super::target(&link) else {
                return format!("NONE {link}");
            };
            match super::super::fetch(&target, &Network::default()).await {
                Ok(f) => {
                    let kind = f.image.as_ref().and_then(|i| super::super::image_type(i));
                    let mark = if kind.is_some() { "ok  " } else { "TEXT" };
                    format!("{mark} {link}\n       {}", f.title.unwrap_or_default())
                }
                Err(e) => format!("FAIL {link}\n       {e:#}"),
            }
        };
        let jobs: Vec<_> = file("ZCHAT_LINKS")
            .lines()
            .map(|l| tokio::spawn(ask(l.to_string())))
            .collect();
        for j in jobs {
            println!("{}", j.await.unwrap());
        }
    }
}
