//! Helpers the format readers share: titles, XHTML wrapping, headings, entities.

use super::*;
use crate::html::{attr_value, attributes, local_of, prepare, Gathered, Node, Nodes};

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
    wrap_xhtml_with_language(title, body, "", "")
}

/// `wrap_xhtml` で、`<html>` と `<body>` に言語の属性（`language_attrs` が返す文字列）を付ける。
pub(crate) fn wrap_xhtml_with_language(
    title: &str,
    body: &str,
    html_language: &str,
    body_language: &str,
) -> String {
    format!(
"<html xmlns=\"http://www.w3.org/1999/xhtml\"{html_language}><head><title>{}</title></head><body{body_language}>{}</body></html>",
escape_html(title),
body
)
}

/// 文書の中の最初の `<tag ...>`（`tag` は小文字）が持つ言語の属性（`xml:lang`・`lang`）を、
/// 書き出す形（先頭に空白を置く）にして返す。無ければ空の文字列。タグは本文の読みと同じ字句解析で
/// 区切るので、コメント・CDATA・`script`・`style` の中のタグは読まない。同じ名前の属性は最初の 1 つ
/// だけを返す（読む側が使うのも最初の 1 つ）。
pub(crate) fn language_attrs(html: &str, tag: &str) -> String {
    let found = Nodes::new(html).find_map(|node| match node {
        Node::Open(open) if open.name == tag => Some(open.tag),
        _ => None,
    });
    let mut seen: Vec<String> = Vec::new();
    let mut out = String::new();
    for attr in found.into_iter().flat_map(attributes) {
        // 引用符が閉じていない値は読まない。
        if !attr.usable && !attr.value.is_empty() {
            continue;
        }
        let name = attr.name.to_ascii_lowercase();
        if (name == "xml:lang" || name == "lang") && !seen.contains(&name) {
            let value = attr_value(attr.value);
            out.push_str(&format!(" {name}=\"{}\"", escape_html(&value)));
            seen.push(name);
        }
    }
    out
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
    // 本文と同じ下ごしらえと区切り方で読む。
    let cleaned = prepare(&chapter.xhtml);
    let mut nodes = Nodes::new(&cleaned);
    // 前の見出しを閉じた開きタグ。次の見出しとして読み直す。
    let mut next = None;
    while toc.len() < 10_000 {
        let Some(node) = next.take().or_else(|| nodes.next()) else {
            break;
        };
        let Node::Open(open) = node else {
            continue;
        };
        let Some(level) = heading_level(open.local()).filter(|level| *level < 3) else {
            continue;
        };
        if open.self_closing {
            continue;
        }
        let mut heading = Gathered::default();
        // HTML では、見出しはどの見出しの閉じタグでも閉じ、次の見出しの開きタグでも閉じる。
        // 文書の終わりでも閉じる。
        let mut own_close = false;
        for node in nodes.by_ref() {
            match &node {
                Node::Close(name) if heading_level(local_of(name)).is_some() => {
                    own_close = local_of(name) == open.local();
                    break;
                }
                Node::Open(open) if heading_level(open.local()).is_some() => {
                    next = Some(node);
                    break;
                }
                _ => heading.feed(&node),
            }
        }
        // 自分の閉じタグで閉じない見出しは、後ろの本文を取り込まないように、最初のブロックまで。
        if !own_close {
            heading.cut_at_first_block();
        }
        let mut label = heading.label();
        if label.is_empty() {
            continue;
        }
        truncate_chars(&mut label, MAX_HEADING_CHARS);
        // 画像だけの見出しは、本文に探す字が無い。
        let mut key = heading.search_key().to_string();
        truncate_chars(&mut key, MAX_HEADING_CHARS);
        let offset = (!key.is_empty()).then(|| finder.find(&key)).flatten();
        toc.push(TocEntry {
            label,
            href: href.to_string(),
            fragment: None,
            level,
            chapter_index: Some(0),
            char_offset: offset.map(CharOffset::new),
            epub_type: None,
        });
    }
    toc
}

/// 見出し 1 つに集める字数の上限。閉じない見出しは、後ろの本文を字にするので、ここで切る。
const MAX_HEADING_CHARS: usize = 1_000;

/// `h1`〜`h6` の段（0 から）。
fn heading_level(name: &str) -> Option<usize> {
    match name {
        "h1" => Some(0),
        "h2" => Some(1),
        "h3" => Some(2),
        "h4" => Some(3),
        "h5" => Some(4),
        "h6" => Some(5),
        _ => None,
    }
}

fn truncate_chars(text: &mut String, max: usize) {
    if let Some((end, _)) = text.char_indices().nth(max) {
        text.truncate(end);
    }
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

#[cfg(test)]
mod language_attrs_tests {
    use super::*;

    fn attrs(html: &str, tag: &str) -> String {
        language_attrs(html, tag)
    }

    /// 出た文字列を属性として読み戻す。
    fn read_back(out: &str) -> Vec<(String, String)> {
        crate::html::parse_attrs(&format!("x{out}"))
    }

    /// 引用符・`<`・`&`・`'` を含む値は逃がして出し、読み戻すと属性は 1 つで、値は元のまま。
    /// 別の属性（`style` など）や要素を差し込めない。
    #[test]
    fn values_are_escaped_and_cannot_add_attributes_or_elements() {
        for value in [
            "a\" style=\"color:red",
            "a<script>x</script>",
            "a&b",
            "it's",
            "a\"><img src=x>",
            "&lt;&amp;&quot;",
        ] {
            let html = format!(
                "<html lang=\"{}\"><body></body></html>",
                value
                    .replace('&', "&amp;")
                    .replace('"', "&quot;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            );
            let out = attrs(&html, "html");
            assert!(!out.contains("<script") && !out.contains("<img"), "{out}");
            let back = read_back(&out);
            assert_eq!(back, vec![("lang".to_string(), value.to_string())], "{out}");
        }
    }

    #[test]
    fn only_the_first_of_a_repeated_attribute_is_kept() {
        let out = attrs(
            "<body lang=\"ko\" lang=\"ja\" xml:lang=\"zh-TW\" xml:lang=\"en\">",
            "body",
        );
        assert_eq!(
            read_back(&out),
            vec![
                ("lang".to_string(), "ko".to_string()),
                ("xml:lang".to_string(), "zh-TW".to_string())
            ]
        );
    }

    #[test]
    fn a_quoted_greater_than_does_not_end_the_tag() {
        let out = attrs("<body data-x=\"a>b\" lang=\"ko\"><p>", "body");
        assert_eq!(
            read_back(&out),
            vec![("lang".to_string(), "ko".to_string())]
        );
        // 閉じない引用符は、タグが終わらないので何も読まない。
        assert_eq!(attrs("<body lang=\"ko>", "body"), "");
    }

    #[test]
    fn a_tag_inside_a_comment_is_not_read() {
        let out = attrs("<!-- <body lang=\"ja\"> --><body lang=\"ko\">", "body");
        assert_eq!(
            read_back(&out),
            vec![("lang".to_string(), "ko".to_string())]
        );
        assert_eq!(attrs("<!-- <body lang=\"ja\">", "body"), "");
        // 名前の違う要素は読まない。
        assert_eq!(attrs("<bodyx lang=\"ja\">", "body"), "");
    }

    /// 引用符で囲まない値の中の `'` は引用の始まりではない。壊れた HTML でも、後ろの要素の `lang` を
    /// `<body>` のものとして読まない。値の始まりの引用符（`=` と空白の後）は、中の `>` ごと読む。
    #[test]
    fn a_quote_inside_an_unquoted_value_does_not_start_a_quoted_value() {
        let html = "<body class=it's><p lang=\"ko\">don't</p></body>";
        assert_eq!(attrs(html, "body"), "");
        let out = attrs("<body class = 'a>b' lang=\"ko\">", "body");
        assert_eq!(
            read_back(&out),
            vec![("lang".to_string(), "ko".to_string())]
        );
    }
}
