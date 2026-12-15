//! Character-position compatibility with Hayate Reader.
//!
//! The core counts positions as Unicode scalar offsets into
//! [`chapter_plain_text`]: ruby readings excluded, a `\n`
//! between blocks and for `<br>`, source `\n`/`\r`/`\t` dropped.
//!
//! Hayate Reader's saved positions (bookmarks, markers) use a
//! different, frozen definition (shared-format/README.md,
//! `src/reader/textPosition.ts`): every text node under
//! `#epub-content-wrapper` (else `body`) concatenated in
//! document order, counted in UTF-16 code units, excluding
//! `rt`/`rp`/`script`/`style`/`title`. Element boundaries add
//! nothing; whitespace text nodes between elements count;
//! `display:none` text counts; generated content does not
//! exist in the DOM and does not count.
//!
//! [`TextPositionMap`] converts between the two so existing
//! Hayate Reader records land on the same character in core
//! layout and vice versa. The Reader definition is frozen, so
//! records it already saved keep pointing at the same characters. Alignment is greedy with lookahead: equal
//! characters advance together, core-inserted `\n`/U+3000 map
//! to the current Reader position, and Reader-only whitespace
//! is skipped. Text the core rewrites (MathML approximation,
//! generated content) aligns to the nearest following match.

use crate::epub::{chapter_plain_text, decode_entities, Chapter};
use crate::location::{CharOffset, Utf16Offset};

const HIDDEN: [&str; 5] = ["rt", "rp", "script", "style", "title"];
const LOOKAHEAD: usize = 128;

/// Chapter text under Hayate Reader's position definition.
pub fn reader_chapter_text(chapter: &Chapter) -> String {
    crate::epub::guarded_default(|| reader_text_of_xhtml(&chapter.xhtml))
}

/// [`reader_chapter_text`] for raw XHTML.
pub fn reader_text_of_xhtml(xhtml: &str) -> String {
    crate::epub::guarded_default(|| {
        let has_wrapper = xhtml.contains("epub-content-wrapper");
        let has_body = xhtml.to_ascii_lowercase().contains("<body");
        let mut out = String::new();
        let mut stack: Vec<String> = Vec::new();
        // The tag just read opens `pre` / `textarea` / `listing`: the parser
        // drops one newline that follows it.
        let mut drop_newline = false;
        // After `</body>`: whether text that follows still lands inside the
        // wrapper Hayate Reader puts around the body (see `wrapper_open_at`).
        let mut after_body: Option<bool> = None;
        let mut rest = xhtml;
        while !rest.is_empty() {
            let drop = std::mem::take(&mut drop_newline);
            if let Some(lt) = rest.find('<') {
                if lt > 0 {
                    if after_body != Some(false) {
                        push_text(
                            &mut out,
                            &rest[..lt],
                            &stack,
                            has_wrapper,
                            has_body,
                            Some(drop),
                        );
                    }
                    rest = &rest[lt..];
                    continue;
                }
                if let Some(cdata) = rest.strip_prefix("<![CDATA[") {
                    match cdata.find("]]>") {
                        Some(end) => {
                            push_text(&mut out, &cdata[..end], &stack, has_wrapper, has_body, None);
                            rest = &cdata[end + 3..];
                        }
                        None => break,
                    }
                    continue;
                }
                if let Some(len) = crate::epub::html_comment_len(rest) {
                    rest = &rest[len..];
                    continue;
                }
                // Tag: scan to '>' respecting quoted attributes.
                let mut quote: Option<u8> = None;
                let mut end = None;
                for (i, b) in rest.bytes().enumerate().skip(1) {
                    match quote {
                        Some(q) if b == q => quote = None,
                        Some(_) => {}
                        None if b == b'"' || b == b'\'' => quote = Some(b),
                        None if b == b'>' => {
                            end = Some(i);
                            break;
                        }
                        None => {}
                    }
                }
                let Some(end) = end else { break };
                let tag = &rest[1..end];
                rest = &rest[end + 1..];
                let tag = tag.trim();
                if tag.starts_with('!') || tag.starts_with('?') {
                    continue;
                }
                if let Some(name) = tag.strip_prefix('/') {
                    let name = name
                        .split(|c: char| c.is_whitespace() || c == '/')
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if has_body && !has_wrapper && after_body.is_none() && name == "body" {
                        // The parser keeps `body` open after `</body>`; Hayate
                        // Reader's own `</div>` closes the nearest open `div`.
                        after_body = Some(wrapper_open_at(&stack));
                        continue;
                    }
                    if after_body.is_some() && (name == "body" || name == "html") {
                        continue;
                    }
                    if let Some(pos) = stack
                        .iter()
                        .rposition(|t| t == &name || t.starts_with(&format!("{name}#")))
                    {
                        stack.truncate(pos);
                    }
                    continue;
                }
                let name = tag
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if name.is_empty() {
                    continue;
                }
                // HTML ignores the `/` of `<div/>`: only void elements, and
                // elements inside `svg` / `math`, end at once.
                let self_closing = tag.ends_with('/')
                    && (is_void_element(&name) || stack.iter().any(|t| t == "svg" || t == "math"));
                // Mark the wrapper element so its subtree can be
                // recognised on the stack.
                let marker = if tag.contains("epub-content-wrapper") {
                    format!("{name}#epub-content-wrapper")
                } else {
                    name.clone()
                };
                if !self_closing {
                    // Raw-text elements: skip to the close tag so
                    // '<' inside script/style cannot confuse us.
                    if name == "script" || name == "style" {
                        let close = format!("</{name}");
                        match crate::epub::find_ascii_ci(rest, &close) {
                            Some(pos) => {
                                rest = &rest[pos..];
                                continue;
                            }
                            None => break,
                        }
                    }
                    if stack.len() < 512 {
                        stack.push(marker);
                    }
                    drop_newline = crate::epub::starts_preformatted(&name);
                }
            } else {
                if after_body != Some(false) {
                    push_text(&mut out, rest, &stack, has_wrapper, has_body, Some(drop));
                }
                break;
            }
        }
        out
    })
}

fn push_text(
    out: &mut String,
    text: &str,
    stack: &[String],
    has_wrapper: bool,
    has_body: bool,
    // `Some(drop)`: decode entities, and drop one leading newline when
    // `drop` is set. `None`: CDATA text, kept as it is.
    decode: Option<bool>,
) {
    if has_wrapper {
        if !stack.iter().any(|t| t.ends_with("#epub-content-wrapper")) {
            return;
        }
    } else if has_body && !stack.iter().any(|t| t == "body") {
        return;
    }
    if stack.iter().any(|t| HIDDEN.contains(&t.as_str())) {
        return;
    }
    match decode {
        Some(drop) => {
            let text = decode_entities(text);
            if drop {
                out.push_str(&crate::epub::without_leading_newline(text));
            } else {
                out.push_str(&text);
            }
        }
        None => out.push_str(text),
    }
}

/// HTML void elements: no content, and `<br/>` and `<br>` mean the same.
fn is_void_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Whether Hayate Reader's wrapper `div` is still open once the parser
/// reaches `</body>`. Reader wraps the body content in a `div` and closes
/// it just before `</body>`; if the markup left another `div` open (an
/// XHTML `<div/>` is one, because HTML ignores the `/`), that `</div>`
/// closes the inner one and text after `</body>` falls inside the wrapper.
fn wrapper_open_at(stack: &[String]) -> bool {
    match stack.iter().rposition(|t| t == "body") {
        Some(pos) => stack[pos + 1..].iter().any(|t| t == "div"),
        None => false,
    }
}

/// Bidirectional map between core char offsets and Hayate
/// Reader UTF-16 offsets for one chapter.
#[derive(Debug, Clone)]
pub struct TextPositionMap {
    core_text: String,
    reader_text: String,
    /// core char boundary -> Reader UTF-16 offset.
    core_to_reader: Vec<usize>,
    /// Reader char boundary -> core char offset.
    reader_char_to_core: Vec<usize>,
    /// Reader char boundary -> UTF-16 offset.
    reader_char_utf16: Vec<usize>,
}

impl TextPositionMap {
    /// The map for one chapter, built from its XHTML.
    pub fn new(chapter: &Chapter) -> Self {
        crate::epub::guarded(
            || Self::from_texts(String::new(), String::new()),
            || Self::from_texts(chapter_plain_text(chapter), reader_chapter_text(chapter)),
        )
    }

    /// The map from the two texts of a chapter, as the core and Hayate Reader count them.
    pub fn from_texts(core_text: String, reader_text: String) -> Self {
        let core: Vec<char> = core_text.chars().collect();
        let reader: Vec<char> = reader_text.chars().collect();
        let mut reader_char_utf16 = Vec::with_capacity(reader.len() + 1);
        let mut utf16 = 0usize;
        for c in &reader {
            reader_char_utf16.push(utf16);
            utf16 += c.len_utf16();
        }
        reader_char_utf16.push(utf16);

        let mut core_to_reader_char = vec![reader.len(); core.len() + 1];
        let mut reader_char_to_core = vec![core.len(); reader.len() + 1];
        let (mut i, mut j) = (0usize, 0usize);
        while i < core.len() || j < reader.len() {
            if i < core.len() && j < reader.len() && core[i] == reader[j] {
                core_to_reader_char[i] = j;
                reader_char_to_core[j] = i;
                i += 1;
                j += 1;
            } else if i < core.len() && matches!(core[i], '\n' | '\u{3000}') {
                // Core-inserted separator: no Reader character.
                core_to_reader_char[i] = j;
                i += 1;
            } else if j < reader.len() && reader[j].is_whitespace() {
                // Reader-only whitespace text node.
                reader_char_to_core[j] = i;
                j += 1;
            } else if i >= core.len() {
                reader_char_to_core[j] = i;
                j += 1;
            } else if j >= reader.len() {
                core_to_reader_char[i] = j;
                i += 1;
            } else {
                // Mismatch (rewritten text): resynchronise at
                // the nearest following equal character.
                let mut best: Option<(usize, usize)> = None;
                for di in 0..=LOOKAHEAD.min(core.len() - i) {
                    for dj in 0..=LOOKAHEAD.min(reader.len() - j) {
                        if di == 0 && dj == 0 {
                            continue;
                        }
                        if i + di < core.len()
                            && j + dj < reader.len()
                            && core[i + di] == reader[j + dj]
                            && best.is_none_or(|(bi, bj)| di + dj < bi + bj)
                        {
                            best = Some((di, dj));
                        }
                    }
                }
                let (di, dj) = best.unwrap_or((core.len() - i, reader.len() - j));
                for k in 0..di {
                    core_to_reader_char[i + k] = j;
                }
                for k in 0..dj {
                    reader_char_to_core[j + k] = i;
                }
                i += di;
                j += dj;
            }
        }
        core_to_reader_char[core.len()] = reader.len();
        reader_char_to_core[reader.len()] = core.len();
        let core_to_reader = core_to_reader_char
            .iter()
            .map(|&rj| reader_char_utf16[rj])
            .collect();
        Self {
            core_text,
            reader_text,
            core_to_reader,
            reader_char_to_core,
            reader_char_utf16,
        }
    }

    /// The plain text of the chapter as this crate counts it.
    pub fn core_text(&self) -> &str {
        &self.core_text
    }

    /// The plain text of the chapter as Hayate Reader counts it.
    pub fn reader_text(&self) -> &str {
        &self.reader_text
    }

    /// Core char offset -> Reader UTF-16 offset (clamped).
    pub fn core_to_reader(&self, core_offset: CharOffset) -> Utf16Offset {
        Utf16Offset(self.core_to_reader[core_offset.get().min(self.core_to_reader.len() - 1)])
    }

    /// Reader UTF-16 offset -> core char offset (clamped; an
    /// offset inside a surrogate pair maps to that character).
    pub fn reader_to_core(&self, reader_utf16: Utf16Offset) -> CharOffset {
        let idx = match self.reader_char_utf16.binary_search(&reader_utf16.get()) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        CharOffset(self.reader_char_to_core[idx.min(self.reader_char_to_core.len() - 1)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(xhtml: &str) -> Chapter {
        Chapter {
            href: "chap1.xhtml".to_string(),
            xhtml: xhtml.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn positions_across_an_hr_map_to_the_same_reader_offsets() {
        // Reader の文字列には `<hr>` の字が無い。core の文字列にも、罫線は字を足さない。
        // 字ごとの Reader の位置（UTF-16）は、罫線の前後で手で数えた値と一致する。
        type Case<'a> = (&'a str, &'a str, &'a [(char, usize, usize)]);
        let cases: [Case; 4] = [
            // (本文, core の文字列, [(字, core の位置, Reader の位置)])
            (
                "<p>あいう</p><hr/><p>えおか</p>",
                "あいう\nえおか",
                &[('う', 2, 2), ('え', 4, 3), ('か', 6, 5)],
            ),
            (
                "<hr/><p>きくけ</p>",
                "きくけ",
                &[('き', 0, 0), ('け', 2, 2)],
            ),
            (
                "<p>すせそ</p><hr/><hr/><p>たちつ</p>",
                "すせそ\nたちつ",
                &[('そ', 2, 2), ('た', 4, 3), ('つ', 6, 5)],
            ),
            (
                "<p>のは<hr/>ひふ</p>",
                "のはひふ",
                &[('は', 1, 1), ('ひ', 2, 2), ('ふ', 3, 3)],
            ),
        ];
        for (body, core, chars) in cases {
            let ch = chapter(&format!("<html><body>{body}</body></html>"));
            let map = TextPositionMap::new(&ch);
            assert_eq!(map.core_text(), core, "{body}");
            for &(c, core_at, reader_at) in chars {
                assert_eq!(map.core_text().chars().nth(core_at), Some(c), "{body}");
                assert_eq!(
                    map.core_to_reader(CharOffset(core_at)),
                    Utf16Offset(reader_at),
                    "{body} {c}"
                );
                assert_eq!(
                    map.reader_to_core(Utf16Offset(reader_at)),
                    CharOffset(core_at),
                    "{body} {c}"
                );
            }
        }
    }

    #[test]
    fn reader_text_follows_frozen_definition() {
        let ch = chapter(
            "<html><head><title>題</title><style>p{}</style></head><body>\n<p>本文<ruby>漢字<rt>かんじ</rt><rp>(</rp></ruby>です。</p>\n<p>海𐮷が見えた。</p>\n</body></html>",
        );
        // Whitespace text nodes count, ruby readings do not.
        assert_eq!(
            reader_chapter_text(&ch),
            "\n本文漢字です。\n海𐮷が見えた。\n"
        );
        let map = TextPositionMap::new(&ch);
        assert_eq!(map.core_text(), "本文漢字です。\n海𐮷が見えた。");
        // Core offset of 海 (after the inserted newline) maps
        // past the Reader whitespace; 𐮷 is 2 UTF-16 units.
        let core_sea = map.core_text().chars().position(|c| c == '海').unwrap();
        assert_eq!(map.core_to_reader(CharOffset(core_sea)), Utf16Offset(9));
        assert_eq!(map.reader_to_core(Utf16Offset(9)), CharOffset(core_sea));
        let core_after = core_sea + 2; // 海𐮷
        assert_eq!(map.core_to_reader(CharOffset(core_after)), Utf16Offset(12));
        assert_eq!(
            map.reader_to_core(Utf16Offset(11)),
            CharOffset(core_sea + 1)
        ); // inside surrogate pair
        assert_eq!(map.reader_to_core(Utf16Offset(12)), CharOffset(core_after));
    }

    #[test]
    fn comment_containing_gt_keeps_positions_aligned() {
        // 草枕の一.xhtml の形: コメントの中の `>` で、コメントの残りが本文に混ざっていた。
        let ch =
            chapter("<html><body><p>前<!--note </span> tag \">\" and more-->後</p></body></html>");
        assert_eq!(reader_chapter_text(&ch), "前後");
        let map = TextPositionMap::new(&ch);
        assert_eq!(map.core_text(), "前後");
        // 「後」はコメントの後ろ。Reader の位置 1 が core の文字 1 に当たる。
        assert_eq!(map.reader_to_core(Utf16Offset(1)), CharOffset(1));
        assert_eq!(map.core_to_reader(CharOffset(1)), Utf16Offset(1));
    }

    #[test]
    fn comment_ends_at_the_first_closing_sequence() {
        let ch = chapter("<html><body><p>あ<!-- x > y --!>い<!-->う<!--->え</p></body></html>");
        assert_eq!(reader_chapter_text(&ch), "あいうえ");
    }

    #[test]
    fn newline_after_pre_start_tag_is_dropped_like_a_browser() {
        // HTML Standard: one newline right after `<pre>`, `<listing>` and
        // `<textarea>` is ignored; the next one stays.
        let ch = chapter(
            "<html><body><pre>\nA\n</pre><pre>\n\nB</pre><textarea>\nC</textarea></body></html>",
        );
        assert_eq!(reader_chapter_text(&ch), "A\n\nBC");
        let ch = chapter(
            "<html><body><pre>\r\nA</pre><pre>&#10;B</pre><pre><b>\n</b>C</pre></body></html>",
        );
        assert_eq!(reader_chapter_text(&ch), "AB\nC");
    }

    #[test]
    fn newline_after_pre_keeps_positions_aligned() {
        let ch = chapter("<html><body><pre>\nA\nB</pre></body></html>");
        let map = TextPositionMap::new(&ch);
        assert_eq!(map.reader_text(), "A\nB");
        // Core text keeps no newlines inside `pre`: Reader offset 2 is `B`.
        assert_eq!(map.core_text(), "AB");
        assert_eq!(map.reader_to_core(Utf16Offset(2)), CharOffset(1));
    }

    #[test]
    fn text_after_body_counts_only_while_the_wrapper_is_open() {
        // Hayate Reader wraps the body content in a `div` and closes it
        // before `</body>`. A closed document leaves the trailing newlines
        // outside the wrapper.
        let ch = chapter("<html><body><p>a</p></body>\n</html>\n");
        assert_eq!(reader_chapter_text(&ch), "a");
        // `<div/>` stays open in HTML, so Reader's `</div>` closes it
        // instead of the wrapper and the newlines land inside the wrapper.
        let ch = chapter("<html><body><div x=\"1\"/><p>a</p></body>\n</html>\n");
        assert_eq!(reader_chapter_text(&ch), "a\n\n");
        // A `</div>` of its own closes it; only the wrapper is left to close.
        let ch = chapter("<html><body><div x=\"1\"/><p>a</p></div></body>\n</html>\n");
        assert_eq!(reader_chapter_text(&ch), "a");
        // A non-void element such as `<span/>` does not hold the wrapper open.
        let ch = chapter("<html><body><span/><p>a</p></body>\n</html>\n");
        assert_eq!(reader_chapter_text(&ch), "a");
        // Inside `svg` the `/` still closes the element.
        let ch = chapter("<html><body><svg><g/><text>q</text></svg><p>a</p></body>\n</html>\n");
        assert_eq!(reader_chapter_text(&ch), "qa");
    }

    #[test]
    fn wrapper_and_hidden_elements() {
        let ch = chapter(
            "<html><body>外<div id=\"epub-content-wrapper\"><p>中<script>var x=1;</script>身</p></div>外</body></html>",
        );
        assert_eq!(reader_chapter_text(&ch), "中身");
    }
}
