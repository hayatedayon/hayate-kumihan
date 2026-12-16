//! Helpers the format readers share: titles, XHTML wrapping, headings, entities.

use super::*;

pub(crate) fn title_hint(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "無題".to_string())
}

pub(crate) fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn chapter(href: &str, xhtml: String, spine_index: usize) -> Chapter {
    Chapter {
        href: href.to_string(),
        xhtml,
        linear: true,
        spine_index,
        idref: None,
        semantic_types: Vec::new(),
    }
}

pub(crate) fn wrap_xhtml(title: &str, body: &str) -> String {
    format!(
"<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{}</title></head><body>{}</body></html>",
escape_html(title),
body
)
}

/// The most bytes of chapter text that looking up heading offsets may read
/// over a whole chapter. Looking up one heading reads up to its text, or all
/// the rest of the chapter when the text is not there (a heading with ruby
/// reads differently from the plain text), so many headings that are not found
/// add up to the headings × the chapter. After this many bytes, headings that
/// come later get no offset (256 MiB: a book of 100,000 characters with 1,000 such
/// headings reads 100 MB of it).
pub(crate) const MAX_HEADING_SCAN_BYTES: usize = 1 << 28;

/// Finds the headings of one chapter in its plain text, one after the other:
/// each heading is searched for from the end of the one found before.
pub(crate) struct HeadingFinder<'a> {
    plain: &'a str,
    /// Where the next search starts, in bytes and in characters.
    from_byte: usize,
    from_char: usize,
    /// What may still be read.
    budget: usize,
}

impl<'a> HeadingFinder<'a> {
    pub(crate) fn new(plain: &'a str) -> Self {
        Self::with_budget(plain, MAX_HEADING_SCAN_BYTES)
    }

    pub(crate) fn with_budget(plain: &'a str, budget: usize) -> Self {
        Self {
            plain,
            from_byte: 0,
            from_char: 0,
            budget,
        }
    }

    /// The character offset of the first `label` at or after the end of the
    /// previous one found, or `None`. A heading that is not found does not move
    /// the start.
    pub(crate) fn find(&mut self, label: &str) -> Option<usize> {
        let rest = &self.plain[self.from_byte..];
        // Read no more than what is left of the budget.
        let mut window = rest.len().min(self.budget);
        while !rest.is_char_boundary(window) {
            window -= 1;
        }
        let hit = rest[..window].find(label);
        // `find` has read the text up to the match, or all of the window.
        let read = hit.map_or(window, |at| at + label.len());
        self.budget -= read.min(self.budget);
        if hit.is_none() && window < rest.len() {
            // The budget ran out before the end: nothing is searched any more.
            self.budget = 0;
        }
        let at = hit?;
        // Both sides are UTF-8, so a match always starts on a character boundary.
        let offset = self.from_char + rest[..at].chars().count();
        self.from_byte += at + label.len();
        self.from_char = offset + label.chars().count();
        Some(offset)
    }
}

/// TOC from h1-h3 headings in one chapter, offsets resolved
/// sequentially against the chapter plain text.
pub(crate) fn heading_toc(book: &Book, href: &str) -> Vec<TocEntry> {
    let mut toc = Vec::new();
    let Some(chapter) = book.chapters.first() else {
        return toc;
    };
    let plain = crate::book::chapter_plain_text(chapter);
    let mut finder = HeadingFinder::new(&plain);
    let lower = chapter.xhtml.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < lower.len() && toc.len() < 10_000 {
        let Some(rel) = lower[pos..].find("<h") else {
            break;
        };
        let at = pos + rel;
        let level = lower[at + 2..].chars().next().and_then(|c| c.to_digit(10));
        let Some(level) = level.filter(|l| (1..=3).contains(l)) else {
            pos = at + 2;
            continue;
        };
        let Some(tag_end) = chapter.xhtml[at..].find('>') else {
            break;
        };
        let inner_start = at + tag_end + 1;
        let close = format!("</h{level}>");
        let Some(close_at) = lower[inner_start..].find(&close) else {
            break;
        };
        let inner = &chapter.xhtml[inner_start..inner_start + close_at];
        let label = strip_tags(inner).trim().to_string();
        pos = inner_start + close_at + close.len();
        if label.is_empty() {
            continue;
        }
        let offset = finder.find(&label);
        toc.push(TocEntry {
            label,
            href: href.to_string(),
            fragment: None,
            level: (level - 1) as usize,
            chapter_index: Some(0),
            char_offset: offset.map(CharOffset::new),
            epub_type: None,
        });
    }
    toc
}

pub(crate) fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out)
}

pub(crate) fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(end) = after.find(';').filter(|e| *e <= 12) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let entity = &after[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{00a0}'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&after[..=end]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let hex = if bytes[i] == b'%' && i + 2 < bytes.len() {
            // 2 バイトが文字の途中で切れていても panic しないよう、バイト列のまま読む。
            std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        } else {
            None
        };
        if let Some(v) = hex {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn is_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".avif", ".svg", ".svgz",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

pub(crate) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut table = [255u8; 256];
    for (i, c) in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
        .iter()
        .enumerate()
    {
        table[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for &b in text.as_bytes() {
        if b == b'=' {
            break;
        }
        let value = table[b as usize];
        if value == 255 {
            continue;
        }
        acc = (acc << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}
