//! Previews of linked images, YouTube videos and Spotify music, under the
//! message.
//!
//! A preview is a block of text lines right after the message's line: a
//! button, "Loading…", or a picture with a caption. The picture is a
//! paintable in the text buffer (not a child widget, which would belong to
//! the one view all buffers share). The tag "pv:<link>" covers the whole
//! block and says what it previews; "pv-btn" covers its button. Fetching and
//! its safety rules are in [`crate::preview`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf, glib, graphene, gsk};

use super::window::{lazy_tag, open_url, set_fg, Shared, STATUS};
use crate::config::{LinkPreviews, Network};
use crate::event::NetId;
use crate::preview::{fetch, has_too_many_scans, image_size, image_type, target, Target};

/// The box a picture is scaled down to fit, in logical pixels.
const MAX_W: i32 = 320;
const MAX_H: i32 = 240;
/// Pictures with more pixels than this aren't decoded.
const MAX_PIXELS: i64 = 50_000_000;
/// Previews per message.
const PER_MESSAGE: usize = 3;
/// At most this many automatic previews in [`AUTO_WINDOW`]; past that
/// (someone flooding links) they get a button.
const AUTO_MAX: usize = 10;
const AUTO_WINDOW: Duration = Duration::from_secs(60);

const DECODE_TIMEOUT: Duration = Duration::from_secs(30);

const SHOW: &str = "Show preview";
const HIDE: &str = "Hide";

/// Pictures kept in memory, in all buffers together; the oldest turn back
/// into buttons.
const MAX_PICTURES: usize = 60;

/// A picture on show: its buffer, the mark its block starts at, its link.
type Shown = (glib::WeakRef<gtk::TextBuffer>, gtk::TextMark, String);

thread_local! {
    static SHOWN: RefCell<VecDeque<Shown>> = const { RefCell::new(VecDeque::new()) };
    static AUTO: RefCell<VecDeque<Instant>> = const { RefCell::new(VecDeque::new()) };
}

/// May another preview be fetched automatically now?
fn auto_allowed(recent: &mut VecDeque<Instant>, now: Instant) -> bool {
    while recent
        .front()
        .is_some_and(|t| now.duration_since(*t) >= AUTO_WINDOW)
    {
        recent.pop_front();
    }
    let ok = recent.len() < AUTO_MAX;
    if ok {
        recent.push_back(now);
    }
    ok
}

/// What a block shows.
enum Content {
    Button,
    Loading,
    Failed(String),
    Picture {
        paintable: gdk::Paintable,
        caption: String,
    },
    /// A post without a picture, or whose picture can't be had.
    Words(String),
}

/// `body` was just printed as the last line of `buffer`: add previews of its
/// links below it, if they are on.
pub(super) fn offer(state: &Shared, net: NetId, buffer: &str, body: &str) {
    let (mode, replay) = {
        let st = state.borrow();
        (st.config.behavior.link_previews, st.replay_ts.is_some())
    };
    if mode == LinkPreviews::Off || buffer == STATUS {
        return;
    }
    let plain = crate::format::strip(body);
    let mut urls: Vec<&str> = Vec::new();
    for (s, e) in crate::format::find_urls(&plain) {
        let u = &plain[s..e];
        if !urls.contains(&u) && target(u).is_some() {
            urls.push(u);
        }
    }
    for url in urls.into_iter().take(PER_MESSAGE) {
        let auto = mode == LinkPreviews::Auto
            && !replay
            && AUTO.with_borrow_mut(|r| auto_allowed(r, Instant::now()));
        let mark = {
            let st = state.borrow();
            let Some(b) = st.buffer(net, buffer) else {
                return;
            };
            let mark = b.text.create_mark(None, &b.text.end_iter(), true);
            let aligned = st.config.appearance.align_nicks;
            write_block(&b.text, &mark, url, &Content::Button, aligned);
            mark
        };
        if auto {
            load(state, net, &mark, url);
        } else {
            follow(state, &mark);
            delete_mark(&mark);
        }
    }
}

fn delete_mark(mark: &gtk::TextMark) {
    if let Some(b) = mark.buffer() {
        b.delete_mark(mark);
    }
}

/// Keep the chat at its newest line if it was there.
fn follow(state: &Shared, mark: &gtk::TextMark) {
    let st = state.borrow();
    let Some(text) = mark.buffer() else { return };
    if st.w.follow.get() && st.w.view.buffer() == text {
        if let Some(b) = st.buffers.get(&st.current) {
            st.w.view.scroll_to_mark(&b.end_mark, 0.0, true, 0.0, 1.0);
        }
    }
}

/// Put a block at `mark`; returns where it ends.
fn write_block(
    text: &gtk::TextBuffer,
    mark: &gtk::TextMark,
    url: &str,
    content: &Content,
    aligned: bool,
) -> gtk::TextIter {
    let line = if aligned { "\n\t\t" } else { "\n" };
    let mut it = text.iter_at_mark(mark);
    let button = lazy_tag(text, "pv-btn", |t| {
        set_fg(t, &super::theme::colors().link);
    });
    text.insert(&mut it, line);
    match content {
        Content::Button => text.insert_with_tags(&mut it, SHOW, &[&button]),
        Content::Loading => text.insert_with_tags_by_name(&mut it, "Loading preview…", &["ts"]),
        Content::Failed(why) => {
            text.insert_with_tags_by_name(&mut it, &format!("No preview: {why}  "), &["ts"]);
            text.insert_with_tags(&mut it, "Try again", &[&button]);
        }
        Content::Words(words) => {
            text.insert_with_tags_by_name(&mut it, &format!("{words}  "), &["ts"]);
            text.insert_with_tags(&mut it, HIDE, &[&button]);
        }
        Content::Picture { paintable, caption } => {
            text.insert_paintable(&mut it, paintable);
            text.insert(&mut it, line);
            text.insert_with_tags_by_name(&mut it, &format!("{caption}  "), &["ts"]);
            text.insert_with_tags(&mut it, HIDE, &[&button]);
        }
    }
    let whole = lazy_tag(text, &format!("pv:{url}"), |_| {});
    text.apply_tag(&whole, &text.iter_at_mark(mark), &it);
    it
}

/// Replace the block for `url` that starts at `mark`. False if it is gone
/// (cleared or trimmed with its line).
fn replace_block(state: &Shared, mark: &gtk::TextMark, url: &str, content: &Content) -> bool {
    let Some(text) = mark.buffer() else {
        return false;
    };
    let start = text.iter_at_mark(mark);
    let Some(tag) = text.tag_table().lookup(&format!("pv:{url}")) else {
        return false;
    };
    if !start.starts_tag(Some(&tag)) {
        return false;
    }
    let mut end = start;
    end.forward_to_tag_toggle(Some(&tag));
    let old_len = end.offset() - start.offset();
    let aligned = state.borrow().config.appearance.align_nicks;
    // The new block first, then the old one out: deleting first would leave
    // the mark of a block right after this one in front of the new text.
    let mut from = write_block(&text, mark, url, content, aligned);
    let mut to = text.iter_at_offset(from.offset() + old_len);
    text.delete(&mut from, &mut to);
    follow(state, mark);
    true
}

fn block_at(iter: &gtk::TextIter) -> Option<(gtk::TextTag, String)> {
    iter.tags().into_iter().find_map(|t| {
        let url = t.name()?.strip_prefix("pv:")?.to_string();
        Some((t, url))
    })
}

/// The text of a buffer without its previews: what people said, not what
/// linked sites are called.
pub(super) fn text_without_previews(text: &gtk::TextBuffer) -> String {
    let mut out = String::new();
    let mut start = text.start_iter();
    loop {
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        // An empty line has no tags of its own; previews have none.
        if start == end || block_at(&start).is_none() {
            out.push_str(&text.text(&start, &end, false));
            out.push('\n');
        }
        if !start.forward_line() {
            return out;
        }
    }
}

fn on_button(iter: &gtk::TextIter) -> bool {
    iter.buffer()
        .tag_table()
        .lookup("pv-btn")
        .is_some_and(|t| iter.has_tag(&t))
}

/// Is the pointer position `iter` on a preview's picture? GTK gives the
/// position after the picture for its right half.
fn on_picture(iter: &gtk::TextIter) -> bool {
    let mut before = *iter;
    block_at(iter).is_some()
        && (iter.paintable().is_some()
            || (iter.ends_line() && before.backward_char() && before.paintable().is_some()))
}

pub(super) fn is_clickable(iter: &gtk::TextIter) -> bool {
    on_button(iter) || on_picture(iter)
}

/// A click in the chat: the button shows or hides a preview, the picture
/// opens the link. False if there was neither at `iter`.
pub(super) fn click(state: &Shared, iter: &gtk::TextIter) -> bool {
    let Some((tag, url)) = block_at(iter) else {
        return false;
    };
    if !on_button(iter) {
        if on_picture(iter) {
            open_url(state, &url);
            return true;
        }
        return false;
    }
    let mut start = *iter;
    if !start.starts_tag(Some(&tag)) {
        start.backward_to_tag_toggle(Some(&tag));
    }
    let mut end = *iter;
    end.forward_to_tag_toggle(Some(&tag));
    let shown = start.text(&end).ends_with(HIDE);
    let mark = iter.buffer().create_mark(None, &start, true);
    if shown {
        replace_block(state, &mark, &url, &Content::Button);
        delete_mark(&mark);
    } else {
        let net = state.borrow().current_ctx().net;
        load(state, net, &mark, &url);
    }
    true
}

/// `/preview`: press the button of the newest preview in the current buffer.
pub(super) fn toggle_newest(state: &Shared) -> bool {
    let Some(text) = state.borrow().cur().map(|b| b.text.clone()) else {
        return false;
    };
    let Some(button) = text.tag_table().lookup("pv-btn") else {
        return false;
    };
    let mut it = text.end_iter();
    // To the end of the last button, then its start.
    if !it.ends_tag(Some(&button)) && !it.backward_to_tag_toggle(Some(&button)) {
        return false;
    }
    it.backward_to_tag_toggle(Some(&button)) && click(state, &it)
}

fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            // Decoding: a flood of links must not take every CPU.
            .max_blocking_threads(4)
            .thread_name("zchat-preview")
            .enable_all()
            .build()
            .map_err(|e| log::warn!("link previews: {e}"))
            .ok()
    })
    .as_ref()
}

/// The settings of the network a link was posted on. `Err` if they aren't
/// known, as it may have a proxy.
fn network(state: &Shared, net: NetId) -> Result<Network, String> {
    let st = state.borrow();
    let mut network = st
        .nets
        .get(&net)
        .and_then(|n| n.params.as_ref().map(|p| p.network.clone()))
        .or_else(|| st.config.network(&st.net_name(net)).cloned())
        .ok_or_else(|| "unknown network".to_string())?;
    if st.remote {
        // The bouncer's own address; this computer doesn't have it.
        network.bind_host.clear();
    }
    Ok(network)
}

/// Fetch the preview of `url` into the block at `mark`; deletes the mark.
fn load(state: &Shared, net: NetId, mark: &gtk::TextMark, url: &str) {
    let ready = target(url)
        .ok_or_else(|| "not a link with a preview".to_string())
        .and_then(|t| Ok((t, network(state, net)?)))
        .and_then(|j| Ok((j, runtime().ok_or("can't start")?)));
    let ((target, network), rt) = match ready {
        Ok(r) => r,
        Err(why) => {
            replace_block(state, mark, url, &Content::Failed(why));
            return delete_mark(mark);
        }
    };
    replace_block(state, mark, url, &Content::Loading);
    let scale = state.borrow().w.view.scale_factor().clamp(1, 2);
    let job = {
        let target = target.clone();
        rt.spawn(async move {
            let got = fetch(&target, &network).await?;
            let Some(image) = got.image else {
                return Ok((None, got.title, got.video));
            };
            // One at a time: a decoded picture can take 200 MB for a moment.
            // The permit goes along, so giving up on a slow one doesn't start
            // another next to it.
            static DECODING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
            let decoded = async {
                let permit = DECODING.acquire().await?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    decode(&image, scale)
                })
                .await?
            };
            let pic = tokio::time::timeout(DECODE_TIMEOUT, decoded)
                .await
                .map_err(|_| anyhow::anyhow!("decoding took too long"))??;
            Ok::<_, anyhow::Error>((Some(pic), got.title, got.video))
        })
    };
    let (state, mark, url) = (state.clone(), mark.clone(), url.to_string());
    glib::spawn_future_local(async move {
        let content = match job.await {
            Ok(Ok((None, title, _))) => Content::Words(title.unwrap_or_default()),
            Ok(Ok((Some(pic), title, video))) => {
                let caption = title.unwrap_or_else(|| {
                    if matches!(target, Target::YouTube(_)) {
                        "YouTube".into()
                    } else {
                        format!("{}×{}", pic.full.0, pic.full.1)
                    }
                });
                match pic.paintable(scale, video) {
                    Some(paintable) => Content::Picture { paintable, caption },
                    None => Content::Failed("can't show it".into()),
                }
            }
            Ok(Err(e)) => {
                log::debug!("no preview: {e:#}");
                Content::Failed(e.to_string())
            }
            Err(_) => Content::Failed("can't read the image".into()),
        };
        let picture = matches!(content, Content::Picture { .. });
        if replace_block(&state, &mark, &url, &content) && picture {
            remember(&state, mark, url);
        } else {
            delete_mark(&mark);
        }
    });
}

/// Does a picture for `url` still start at `mark`?
fn has_picture(text: &gtk::TextBuffer, mark: &gtk::TextMark, url: &str) -> bool {
    let mut it = text.iter_at_mark(mark);
    let tag = text.tag_table().lookup(&format!("pv:{url}"));
    if !tag.is_some_and(|t| it.starts_tag(Some(&t))) {
        return false;
    }
    // On the block's first line, after its line break.
    it.forward_char();
    while !it.ends_line() {
        if it.paintable().is_some() {
            return true;
        }
        it.forward_char();
    }
    false
}

/// Note a new picture, and drop the oldest if there are too many.
fn remember(state: &Shared, mark: gtk::TextMark, url: String) {
    let Some(text) = mark.buffer() else { return };
    let old = SHOWN.with_borrow_mut(|s| {
        // Hidden, cleared or trimmed since, or the buffer was closed.
        s.retain(|(text, mark, url)| {
            let Some(text) = text.upgrade() else {
                return false;
            };
            let there = !mark.is_deleted() && has_picture(&text, mark, url);
            if !there {
                delete_mark(mark);
            }
            there
        });
        s.push_back((text.downgrade(), mark, url));
        (s.len() > MAX_PICTURES).then(|| s.pop_front()).flatten()
    });
    if let Some((_, mark, url)) = old {
        replace_block(state, &mark, &url, &Content::Button);
        delete_mark(&mark);
    }
}

/// A decoded picture, scaled to fit.
struct Picture {
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    stride: usize,
    alpha: bool,
    /// Its size before scaling.
    full: (i32, i32),
}

/// `w`×`h` scaled down (never up) to fit the preview box times `scale`.
fn fit(w: i32, h: i32, scale: i32) -> (i32, i32) {
    let k = (f64::from(MAX_W * scale) / f64::from(w))
        .min(f64::from(MAX_H * scale) / f64::from(h))
        .min(1.0);
    let f = |v: i32| ((f64::from(v) * k).round() as i32).max(1);
    (f(w), f(h))
}

/// Decode (off the main thread). Animations show their first frame.
fn decode(bytes: &[u8], scale: i32) -> anyhow::Result<Picture> {
    use std::sync::{Arc, Mutex};
    let too_large = |w: i64, h: i64| w * h > MAX_PIXELS;
    let (w, h) = image_size(bytes).ok_or_else(|| anyhow::anyhow!("not a supported image"))?;
    if too_large(w.into(), h.into()) || has_too_many_scans(bytes) {
        anyhow::bail!("the image is too large");
    }
    // Name the loader: left to itself gdk-pixbuf picks any installed one.
    let mime = image_type(bytes).ok_or_else(|| anyhow::anyhow!("not a supported image"))?;
    let full = Arc::new(Mutex::new((0, 0)));
    let loader = gdk_pixbuf::PixbufLoader::with_mime_type(mime)
        .map_err(|_| anyhow::anyhow!("no support for {mime} installed"))?;
    {
        let full = full.clone();
        loader.connect_size_prepared(move |l, w, h| {
            if let Ok(mut f) = full.lock() {
                *f = (w, h);
            }
            if w > 0 && h > 0 {
                let (w, h) = fit(w, h, scale);
                l.set_size(w, h);
            }
        });
    }
    // Again with what the decoder makes of the header, where it says so
    // before decoding: in pieces, to stop once the header has been read.
    let too_large = || {
        let (w, h) = full.lock().map(|f| *f).unwrap_or_default();
        too_large(w.into(), h.into())
    };
    for part in bytes.chunks(4096) {
        if let Err(e) = loader.write(part) {
            let _ = loader.close();
            anyhow::bail!("can't read the image: {}", e.message());
        }
        if too_large() {
            let _ = loader.close();
            anyhow::bail!("the image has too many pixels");
        }
    }
    loader
        .close()
        .map_err(|e| anyhow::anyhow!("can't read the image: {}", e.message()))?;
    if too_large() {
        anyhow::bail!("the image has too many pixels");
    }
    let pb = loader
        .pixbuf()
        .ok_or_else(|| anyhow::anyhow!("can't read the image"))?;
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    // Loaders may ignore the size they were given.
    let (w, h) = fit(pb.width(), pb.height(), scale);
    let pb = if (w, h) == (pb.width(), pb.height()) {
        pb
    } else {
        pb.scale_simple(w, h, gdk_pixbuf::InterpType::Bilinear)
            .ok_or_else(|| anyhow::anyhow!("can't scale the image"))?
    };
    let full = full.lock().map(|f| *f).unwrap_or_default();
    Ok(Picture {
        pixels: pb.read_pixel_bytes().to_vec(),
        width: pb.width(),
        height: pb.height(),
        stride: pb.rowstride() as usize,
        alpha: pb.has_alpha(),
        full: if full.0 > 0 { full } else { (w, h) },
    })
}

impl Picture {
    fn paintable(self, scale: i32, video: bool) -> Option<gdk::Paintable> {
        let format = if self.alpha {
            gdk::MemoryFormat::R8g8b8a8
        } else {
            gdk::MemoryFormat::R8g8b8
        };
        let texture = gdk::MemoryTexture::new(
            self.width,
            self.height,
            format,
            &glib::Bytes::from_owned(self.pixels),
            self.stride,
        );
        let (w, h) = (
            (self.width as f32 / scale as f32).max(1.0),
            (self.height as f32 / scale as f32).max(1.0),
        );
        let snap = gtk::Snapshot::new();
        let area = graphene::Rect::new(0.0, 0.0, w, h);
        snap.push_rounded_clip(&gsk::RoundedRect::from_rect(area, 6.0));
        snap.append_texture(&texture, &area);
        snap.pop();
        if video {
            // A play button.
            let cr = snap.append_cairo(&area);
            let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.65);
            cr.arc(cx, cy, 24.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.move_to(cx - 7.0, cy - 11.0);
            cr.line_to(cx + 12.0, cy);
            cr.line_to(cx - 7.0, cy + 11.0);
            cr.close_path();
            let _ = cr.fill();
        }
        snap.to_paintable(Some(&graphene::Size::new(w, h)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_the_box_and_are_never_enlarged() {
        assert_eq!(fit(100, 50, 1), (100, 50));
        assert_eq!(fit(640, 480, 1), (320, 240));
        assert_eq!(fit(640, 480, 2), (640, 480));
        assert_eq!(fit(4000, 1000, 1), (320, 80));
        assert_eq!(fit(1, 100_000, 1), (1, 240));
    }

    #[test]
    fn a_flood_of_links_is_not_fetched() {
        let mut recent = VecDeque::new();
        let t = Instant::now();
        let allowed = (0..50).filter(|_| auto_allowed(&mut recent, t)).count();
        assert_eq!(allowed, AUTO_MAX);
        assert!(auto_allowed(&mut recent, t + AUTO_WINDOW));
    }

    #[test]
    fn decoding() {
        let pb = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 800, 400).unwrap();
        pb.fill(0xff00_00ff);
        let png = pb.save_to_bufferv("png", &[]).unwrap();
        let p = decode(&png, 1).unwrap();
        assert_eq!((p.width, p.height, p.full), (320, 160, (800, 400)));
        assert_eq!(p.pixels[..3], [255, 0, 0]);
        // Cut short: an error, or what there is of it (older gdk-pixbuf).
        let _ = decode(&png[..60], 1);
        assert!(decode(b"<svg/>", 1).is_err());
        // A header that promises 100000×100000 pixels: refused by its size,
        // before a decoder sees it.
        let mut bomb = png.clone();
        bomb[16..24].copy_from_slice(&[0, 1, 0x86, 0xa0, 0, 1, 0x86, 0xa0]);
        let why = decode(&bomb, 1).err().unwrap().to_string();
        assert_eq!(why, "the image is too large");
        let jpg = pb.save_to_bufferv("jpeg", &[]).unwrap();
        assert_eq!(image_size(&jpg), Some((800, 400)));
        assert_eq!(decode(&jpg, 1).unwrap().full, (800, 400));
    }
}
