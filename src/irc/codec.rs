//! Text encoding for the wire (UTF-8 with a legacy fallback, or any WHATWG
//! encoding), message splitting that respects grapheme clusters, and base64.

/// Per-connection text codec. UTF-8 by default; any WHATWG encoding label
/// works. With UTF-8, invalid lines are decoded with the fallback encoding
/// (CP1252 by default), so legacy clients' text still shows up correctly.
pub struct Codec {
    enc: &'static encoding_rs::Encoding,
    fallback: &'static encoding_rs::Encoding,
}

impl Codec {
    pub fn new(label: &str, fallback: &str) -> Codec {
        let get = |l: &str, d| encoding_rs::Encoding::for_label(l.trim().as_bytes()).unwrap_or(d);
        Codec {
            enc: get(label, encoding_rs::UTF_8),
            fallback: get(fallback, encoding_rs::WINDOWS_1252),
        }
    }

    pub fn is_utf8(&self) -> bool {
        self.enc == encoding_rs::UTF_8
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        let trimmed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        if self.enc == encoding_rs::UTF_8 {
            if let Ok(s) = std::str::from_utf8(trimmed) {
                return s.to_string();
            }
            return self
                .fallback
                .decode_without_bom_handling(trimmed)
                .0
                .into_owned();
        }
        self.enc.decode_without_bom_handling(trimmed).0.into_owned()
    }

    /// Encode for the wire; characters the encoding can't represent become '?'.
    pub fn encode(&self, s: &str) -> Vec<u8> {
        if self.enc == encoding_rs::UTF_8 {
            return s.as_bytes().to_vec();
        }
        let mut encoder = self.enc.new_encoder();
        let mut out = Vec::with_capacity(s.len() * 2);
        let mut rest = s;
        loop {
            let need = encoder
                .max_buffer_length_from_utf8_without_replacement(rest.len())
                .unwrap_or(rest.len() * 4)
                + 8;
            let start = out.len();
            out.resize(start + need, 0);
            let (res, read, written) =
                encoder.encode_from_utf8_without_replacement(rest, &mut out[start..], true);
            out.truncate(start + written);
            rest = &rest[read..];
            match res {
                encoding_rs::EncoderResult::InputEmpty => break,
                encoding_rs::EncoderResult::OutputFull => continue,
                encoding_rs::EncoderResult::Unmappable(_) => out.push(b'?'),
            }
        }
        out
    }

    /// Encoded byte length of `s`.
    fn encoded_len(&self, s: &str) -> usize {
        if self.enc == encoding_rs::UTF_8 {
            s.len()
        } else {
            self.encode(s).len()
        }
    }
}

/// Chars that must stay attached to the previous char (emoji sequences,
/// combining marks), so a split never lands just before them.
fn joins_previous(c: char) -> bool {
    matches!(c as u32,
        0x200D            // zero-width joiner
        | 0xFE00..=0xFE0F // variation selectors (emoji presentation)
        | 0x1F3FB..=0x1F3FF // skin tones
        | 0x20E3          // combining keycap
        | 0xE0020..=0xE007F // tag sequences (subdivision flags)
        | 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF // combining marks
    )
}

/// Split `text` into pieces whose encoded size is at most `budget` bytes,
/// never inside a character, emoji ZWJ sequence, flag pair or combining
/// sequence; prefers breaking at spaces near the end.
pub fn split_text(text: &str, budget: usize, codec: &Codec) -> Vec<String> {
    let budget = budget.max(16);
    if codec.encoded_len(text) <= budget {
        return vec![text.to_string()];
    }
    // Cluster boundaries (approximation of extended grapheme clusters).
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut bounds = vec![0usize];
    let mut prev_zwj = false;
    let mut ri_run = 0; // regional indicators pair up into flags
    for (i, &(off, c)) in chars.iter().enumerate().skip(1) {
        let is_ri = (0x1F1E6..=0x1F1FF).contains(&(c as u32));
        let prev_ri = (0x1F1E6..=0x1F1FF).contains(&(chars[i - 1].1 as u32));
        ri_run = if prev_ri { ri_run + 1 } else { 0 };
        let glue = joins_previous(c) || prev_zwj || (is_ri && prev_ri && ri_run % 2 == 1);
        if !glue {
            bounds.push(off);
        }
        prev_zwj = c == '\u{200D}';
    }
    bounds.push(text.len());

    let mut out = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        // Furthest cluster boundary that fits.
        let mut best = None;
        let mut best_space = None;
        for &b in bounds.iter().filter(|&&b| b > start) {
            if codec.encoded_len(&text[start..b]) > budget {
                break;
            }
            best = Some(b);
            if text[..b].ends_with(' ') {
                best_space = Some(b);
            }
        }
        let end = match (best, best_space) {
            (Some(b), Some(sp)) if sp > start && (sp - start) * 10 >= (b - start) * 7 => sp,
            (Some(b), _) => b,
            // A single cluster bigger than the budget: send it whole.
            (None, _) => *bounds.iter().find(|&&b| b > start).unwrap_or(&text.len()),
        };
        let piece = text[start..end].trim_end_matches(' ');
        if !piece.is_empty() {
            out.push(piece.to_string());
        }
        start = end;
    }
    out
}

pub fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Decode standard base64 (padding optional, no whitespace); None if invalid.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let s = input.trim_end_matches('=').as_bytes();
    if s.len() % 4 == 1 || input.len() - s.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(
            base64(b"jilles\0jilles\0sesame"),
            "amlsbGVzAGppbGxlcwBzZXNhbWU="
        );
        for t in [&b""[..], b"f", b"fo", b"foo", b"foob", b"\0\xff\x10zchat"] {
            assert_eq!(base64_decode(&base64(t)).as_deref(), Some(t));
        }
        assert_eq!(base64_decode("Zm9v").as_deref(), Some(&b"foo"[..]));
        assert!(base64_decode("Zm9v!").is_none() && base64_decode("Z").is_none());
    }

    #[test]
    fn codec_utf8_with_fallback() {
        let c = Codec::new("UTF-8", "windows-1252");
        assert_eq!(c.decode(b"hej \xf0\x9f\x98\x80\r\n"), "hej 😀");
        assert_eq!(c.decode(b"r\xe4ksm\xf6rg\xe5s \x80\r\n"), "räksmörgås €");
    }

    #[test]
    fn codec_legacy_encodings() {
        let c = Codec::new("KOI8-R", "");
        let bytes = c.encode("привет");
        assert_eq!(c.decode(&bytes), "привет");
        let l1 = Codec::new("ISO-8859-1", "");
        assert_eq!(l1.encode("å😀"), vec![0xe5, b'?']);
        let sj = Codec::new("Shift_JIS", "");
        assert_eq!(sj.decode(&sj.encode("こんにちは")), "こんにちは");
    }

    #[test]
    fn split_never_breaks_emoji_sequences() {
        let c = Codec::new("UTF-8", "");
        let family = "👨\u{200D}👩\u{200D}👧"; // 18 bytes
        let flag = "🇸🇪"; // 8 bytes
        let text = format!("{family}{flag}{family}{flag}👍🏽 hello wörld");
        for budget in 16..40 {
            let parts = split_text(&text, budget, &c);
            assert_eq!(
                parts.concat().replace(' ', ""),
                text.replace(' ', ""),
                "budget {budget}"
            );
            for p in &parts {
                assert!(
                    !p.starts_with('\u{200D}') && !p.starts_with('\u{1F3FD}'),
                    "bad split {p:?}"
                );
                assert_eq!(
                    p.chars()
                        .filter(|c| (0x1F1E6..=0x1F1FF).contains(&(*c as u32)))
                        .count()
                        % 2,
                    0,
                    "split flag {p:?}"
                );
            }
        }
    }
}
