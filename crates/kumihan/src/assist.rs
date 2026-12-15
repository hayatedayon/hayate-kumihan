//! Host-assistance APIs: accessibility tree, dictionary word
//! boundaries, search-hit highlights/context, page prerender
//! planning, and device-sync merge rules for reading position
//! and annotations.

use crate::annotations::AnnotationSet;
use crate::epub::{parse_chapter, Book, Inline};
use crate::location::{CharOffset, TextRange};
use crate::search::SearchHit;
use crate::{Color, Highlight};
use std::collections::HashMap;

// ---------- accessibility tree ----------

/// The role of an [`A11yNode`], as a screen reader announces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum A11yRole {
    /// A heading (`h1` to `h6`).
    Heading,
    /// A paragraph of text.
    Paragraph,
    /// A list item.
    ListItem,
    /// A block quotation.
    BlockQuote,
    /// A table data cell.
    TableCell,
    /// A table header cell.
    TableHeader,
    /// A figure (`figure`).
    Figure,
    /// An image.
    Image,
    /// A caption (`figcaption`, `caption`).
    Caption,
    /// A note (`aside`).
    Note,
    /// A separator (`hr`).
    Separator,
}

/// One block of a chapter in the order a screen reader reads it; see [`accessibility_tree`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct A11yNode {
    /// What kind of block it is.
    pub role: A11yRole,
    /// Heading level (1-6) for headings, 0 otherwise.
    pub level: usize,
    /// Spoken text: ruby readings follow their base in
    /// parentheses, images speak their alt text.
    pub text: String,
    /// Chapter of the block.
    pub chapter_index: usize,
    /// Offset of the first character of the block.
    pub char_start: CharOffset,
    /// Offset after the last character of the block.
    pub char_end: CharOffset,
    /// `epub:type` values on the block, when declared.
    pub epub_types: Vec<String>,
}

/// The reading of one ruby annotation in a chapter, with the text it sits
/// over.
///
/// The plain text of a chapter ([`chapter_plain_text`](crate::chapter_plain_text))
/// keeps the base and leaves the reading out, so a reading is found by its
/// position in that text, not in the text itself.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RubyReading {
    /// Where the base text is, counted in the chapter's plain text.
    pub range: TextRange,
    /// The text the reading sits over (the characters in `range`).
    pub base: String,
    /// The reading itself, as written in the `rt` element.
    pub reading: String,
}

/// The ruby readings of one chapter, in reading order.
///
/// Positions are those of the chapter's plain text, so `range` can be
/// compared with the offsets of a search hit, a page or a bookmark. A ruby
/// without a reading is left out, because there is nothing to read in its
/// place. An unknown chapter gives an empty list.
///
/// ```
/// use hayate_kumihan::assist::ruby_readings;
/// use hayate_kumihan::{Book, Chapter};
///
/// let mut chapter = Chapter::default();
/// chapter.xhtml =
///     "<html><body><p>本<ruby>気<rt>マジ</rt></ruby>だ。</p></body></html>".to_string();
/// let mut book = Book::default();
/// book.chapters.push(chapter);
///
/// let readings = ruby_readings(&book, 0);
/// assert_eq!(readings.len(), 1);
/// assert_eq!(readings[0].base, "気");
/// assert_eq!(readings[0].reading, "マジ");
/// assert_eq!((readings[0].range.start.get(), readings[0].range.end.get()), (1, 2));
/// ```
pub fn ruby_readings(book: &Book, chapter_index: usize) -> Vec<RubyReading> {
    crate::epub::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return Vec::new();
        };
        let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
        parsed
            .blocks
            .iter()
            .flat_map(|block| &block.inlines)
            .filter_map(ruby_reading_of)
            .collect()
    })
}

/// The reading an inline carries, when it is a ruby with a reading. Both
/// [`ruby_readings`] and [`accessibility_tree`] take readings from here, so
/// they cannot disagree.
fn ruby_reading_of(inline: &Inline) -> Option<RubyReading> {
    let Inline::Ruby { base, rt, .. } = inline else {
        return None;
    };
    if rt.is_empty() {
        return None;
    }
    let start = CharOffset(inline.char_offset());
    Some(RubyReading {
        range: TextRange::new(start, start + inline.char_len()),
        base: base.clone(),
        reading: rt.clone(),
    })
}

/// Structured reading order for one chapter, for screen readers
/// and other assistive hosts. Offsets use the same counting as
/// search/selection (ruby readings excluded).
pub fn accessibility_tree(book: &Book, chapter_index: usize) -> Vec<A11yNode> {
    crate::epub::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return Vec::new();
        };
        let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
        let mut nodes = Vec::new();
        for block in &parsed.blocks {
            let mut text = String::new();
            let mut char_start: Option<usize> = None;
            let mut char_end = 0usize;
            let mut images: Vec<(String, usize)> = Vec::new();
            for inline in &block.inlines {
                match inline {
                    Inline::Text {
                        text: t,
                        char_offset,
                        ..
                    } => {
                        text.push_str(t);
                        char_start.get_or_insert(*char_offset);
                        char_end = char_end.max(char_offset + t.chars().count());
                    }
                    Inline::Ruby {
                        base, char_offset, ..
                    } => {
                        text.push_str(base);
                        if let Some(ruby) = ruby_reading_of(inline) {
                            text.push_str(&format!("（{}）", ruby.reading));
                        }
                        char_start.get_or_insert(*char_offset);
                        char_end = char_end.max(char_offset + base.chars().count());
                    }
                    Inline::Image { alt, .. } => {
                        images.push((alt.clone(), char_start.unwrap_or(char_end)));
                    }
                    _ => {}
                }
            }
            let epub_types: Vec<String> = block
                .epub_type()
                .map(|t| t.split_whitespace().map(|s| s.to_string()).collect())
                .unwrap_or_default();
            let in_list = block.path.iter().any(|e| e.tag == "li");
            let (role, level) = if block.is_heading() {
                let level = block
                    .tag
                    .chars()
                    .last()
                    .and_then(|c| c.to_digit(10))
                    .unwrap_or(2) as usize;
                (A11yRole::Heading, level)
            } else {
                let role = match block.tag.as_str() {
                    "li" => A11yRole::ListItem,
                    "blockquote" => A11yRole::BlockQuote,
                    "td" => A11yRole::TableCell,
                    "th" => A11yRole::TableHeader,
                    "figcaption" | "caption" => A11yRole::Caption,
                    "figure" => A11yRole::Figure,
                    "hr" => A11yRole::Separator,
                    "aside" => A11yRole::Note,
                    _ if in_list => A11yRole::ListItem,
                    _ => A11yRole::Paragraph,
                };
                (role, 0)
            };
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() || role == A11yRole::Separator {
                nodes.push(A11yNode {
                    role,
                    level,
                    text: trimmed,
                    chapter_index,
                    char_start: CharOffset(char_start.unwrap_or(0)),
                    char_end: CharOffset(char_end),
                    epub_types: epub_types.clone(),
                });
            }
            for (alt, at) in images {
                nodes.push(A11yNode {
                    role: A11yRole::Image,
                    level: 0,
                    text: if alt.trim().is_empty() {
                        "画像".to_string()
                    } else {
                        alt
                    },
                    chapter_index,
                    char_start: CharOffset(at),
                    char_end: CharOffset(at),
                    epub_types: epub_types.clone(),
                });
            }
        }
        nodes
    })
}

// ---------- dictionary ----------

/// The word at a position with the text around it; see [`dictionary_lookup`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DictionaryLookup {
    /// Chapter of the word.
    pub chapter_index: usize,
    /// Offset of the first character of the word.
    pub char_start: CharOffset,
    /// Offset after the last character of the word.
    pub char_end: CharOffset,
    /// The word at the caret, expanded to script boundaries.
    pub word: String,
    /// Lemma candidates, most likely first (the word itself is
    /// always included). Heuristic: English suffix stripping and
    /// common Japanese verb/adjective endings. A real
    /// morphological analyser belongs in the host.
    pub lemma_candidates: Vec<String>,
    /// Text just before the word (a window of the size asked for).
    pub before: String,
    /// Text just after the word (a window of the size asked for).
    pub after: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Script {
    Kanji,
    Hiragana,
    Katakana,
    Latin,
    Digit,
    Other,
}

fn script_of(c: char) -> Script {
    match c {
        '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '々' | 'ヶ' => Script::Kanji,
        '\u{3040}'..='\u{309f}' => Script::Hiragana,
        '\u{30a0}'..='\u{30ff}' | '\u{ff66}'..='\u{ff9f}' => Script::Katakana,
        c if c.is_ascii_alphabetic() || c == '\'' || c == '-' => Script::Latin,
        c if c.is_ascii_digit() => Script::Digit,
        _ => Script::Other,
    }
}

/// Expand a caret position to a word and propose lemma
/// candidates for dictionary lookup.
pub fn dictionary_lookup(
    book: &Book,
    chapter_index: usize,
    char_offset: CharOffset,
    context_chars: usize,
) -> Option<DictionaryLookup> {
    crate::epub::guarded_default(|| {
        let chapter = book.chapters.get(chapter_index)?;
        let plain: Vec<char> = crate::epub::chapter_plain_text(chapter).chars().collect();
        if plain.is_empty() {
            return None;
        }
        let mut at = char_offset.get().min(plain.len() - 1);
        if script_of(plain[at]) == Script::Other && at > 0 {
            at -= 1;
        }
        let script = script_of(plain[at]);
        if script == Script::Other {
            return None;
        }
        // Kanji compounds absorb following okurigana for verbs and
        // adjectives (読んだ, 高かった); pure kana runs stay whole
        // but stop before particles when the run is long.
        let mut start = at;
        while start > 0 && script_of(plain[start - 1]) == script {
            start -= 1;
        }
        let mut end = at + 1;
        while end < plain.len() && script_of(plain[end]) == script {
            end += 1;
        }
        if script == Script::Kanji {
            while end < plain.len() && script_of(plain[end]) == Script::Hiragana {
                end += 1;
                // Stop after common inflection endings.
                let tail: String = plain[start..end].iter().collect();
                if [
                    "んだ",
                    "んだ。",
                    "った",
                    "いて",
                    "いで",
                    "して",
                    "くない",
                    "かった",
                    "ます",
                    "ました",
                    "たい",
                    "れる",
                    "られる",
                    "せる",
                    "させる",
                ]
                .iter()
                .any(|e| tail.ends_with(e))
                {
                    break;
                }
            }
        }
        if script == Script::Hiragana && end - start > 6 {
            // Long kana runs are usually phrases; trim trailing
            // particles from the lookup span.
            while end - start > 2
                && matches!(
                    plain[end - 1],
                    'は' | 'が' | 'を' | 'に' | 'へ' | 'と' | 'の' | 'も'
                )
            {
                end -= 1;
            }
        }
        let word: String = plain[start..end].iter().collect();
        let before: String = plain[start.saturating_sub(context_chars)..start]
            .iter()
            .collect();
        let after: String = plain[end..(end + context_chars).min(plain.len())]
            .iter()
            .collect();
        Some(DictionaryLookup {
            chapter_index,
            char_start: CharOffset(start),
            char_end: CharOffset(end),
            lemma_candidates: lemma_candidates(&word),
            word,
            before,
            after,
        })
    })
}

fn lemma_candidates(word: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |candidate: String| {
        if !candidate.is_empty() && !out.contains(&candidate) && out.len() < 8 {
            out.push(candidate);
        }
    };
    // Japanese inflection heuristics, longest endings first.
    const JP: &[(&str, &[&str])] = &[
        ("しなかった", &["する"]),
        ("しました", &["する"]),
        ("している", &["する"]),
        ("された", &["する", "される"]),
        ("かった", &["い"]),
        ("くない", &["い"]),
        ("ました", &["る", "ます"]),
        ("ません", &["る"]),
        ("ている", &["る"]),
        ("ていた", &["る"]),
        ("られる", &["る"]),
        ("させる", &["る"]),
        ("ました", &["る"]),
        ("んだ", &["む", "ぶ", "ぬ"]),
        ("いた", &["く"]),
        ("いだ", &["ぐ"]),
        ("した", &["す", "する"]),
        ("った", &["う", "つ", "る"]),
        ("いて", &["く"]),
        ("いで", &["ぐ"]),
        ("して", &["す", "する"]),
        ("ない", &["る", "い"]),
        ("たい", &["る"]),
        ("ます", &["る"]),
        ("れる", &["る"]),
        ("せる", &["る"]),
        ("た", &["る"]),
        ("て", &["る"]),
    ];
    for (ending, replacements) in JP {
        if let Some(stem) = word.strip_suffix(ending) {
            if !stem.is_empty() {
                for replacement in *replacements {
                    push(format!("{stem}{replacement}"));
                }
            }
        }
    }
    // English suffix stripping.
    let lower = word.to_ascii_lowercase();
    if lower.chars().all(|c| c.is_ascii_alphabetic() || c == '\'') {
        for (ending, replacements) in [
            ("ies", &["y"][..]),
            ("ied", &["y"][..]),
            ("ing", &["", "e"][..]),
            ("edly", &["", "e"][..]),
            ("ed", &["", "e"][..]),
            ("es", &["", "e"][..]),
            ("ly", &[""][..]),
            ("er", &["", "e"][..]),
            ("est", &["", "e"][..]),
            ("s", &[""][..]),
        ] {
            if let Some(stem) = lower.strip_suffix(ending) {
                if stem.len() >= 2 {
                    // Undouble a final consonant (running -> run).
                    let mut stem = stem.to_string();
                    let chars: Vec<char> = stem.chars().collect();
                    if chars.len() >= 2
                        && chars[chars.len() - 1] == chars[chars.len() - 2]
                        && !"aeiou".contains(chars[chars.len() - 1])
                    {
                        stem.pop();
                    }
                    for replacement in replacements {
                        push(format!("{stem}{replacement}"));
                    }
                }
            }
        }
        push(lower);
    }
    push(word.to_string());
    out
}

// ---------- search assistance ----------

/// All search hits as layout highlights in one colour, for
/// `LayoutSettings::highlights`.
pub fn search_highlights(hits: &[SearchHit], color: Color) -> Vec<Highlight> {
    hits.iter()
        .map(|hit| Highlight {
            chapter_index: hit.chapter_index,
            char_start: hit.char_offset,
            char_end: hit.char_offset + hit.char_len,
            color,
        })
        .collect()
}

/// (before, matched, after) context for one hit, for result
/// lists that style the match separately.
pub fn hit_context(
    book: &Book,
    hit: &SearchHit,
    context_chars: usize,
) -> Option<(String, String, String)> {
    crate::epub::guarded_default(|| {
        let chapter = book.chapters.get(hit.chapter_index)?;
        let plain: Vec<char> = crate::epub::chapter_plain_text(chapter).chars().collect();
        let start = hit.char_offset.get().min(plain.len());
        let end = hit
            .char_offset
            .get()
            .saturating_add(hit.char_len)
            .min(plain.len());
        let after_end = end.saturating_add(context_chars).min(plain.len());
        let before: String = plain[start.saturating_sub(context_chars)..start]
            .iter()
            .collect();
        let matched: String = plain[start..end].iter().collect();
        let after: String = plain[end..after_end].iter().collect();
        Some((before, matched, after))
    })
}

// ---------- prerender planning ----------

/// Page indices to render ahead, in priority order: the
/// current page (and its spread partner), then forward pages,
/// then backward. `spread` renders facing pairs together.
pub fn prerender_plan(
    page_count: usize,
    current: usize,
    ahead: usize,
    behind: usize,
    spread: bool,
) -> Vec<usize> {
    if page_count == 0 {
        return Vec::new();
    }
    let current = current.min(page_count - 1);
    let mut plan: Vec<usize> = Vec::new();
    let push = |plan: &mut Vec<usize>, index: usize| {
        if index < page_count && !plan.contains(&index) {
            plan.push(index);
        }
    };
    push(&mut plan, current);
    if spread {
        push(&mut plan, current ^ 1);
    }
    for step in 1..=ahead {
        push(&mut plan, current + step);
        if spread {
            push(&mut plan, (current + step) ^ 1);
        }
    }
    for step in 1..=behind {
        if current >= step {
            push(&mut plan, current - step);
            if spread {
                push(&mut plan, (current - step) ^ 1);
            }
        }
    }
    plan
}

// ---------- sync ----------

/// Reading position as exchanged between devices. CFI is the
/// durable anchor; chapter/offset and progress are conveniences
/// for hosts that have not opened the book yet.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ReadingPositionSync {
    /// Identifier of the book, host-assigned.
    pub book_id: Option<String>,
    /// EPUB CFI of the position.
    pub cfi: String,
    /// Chapter of the position.
    pub chapter_index: usize,
    /// Character offset of the position in the chapter.
    pub char_offset: CharOffset,
    /// 0.0-1.0 through the book.
    pub progress: f64,
    /// RFC 3339 timestamp, host-assigned.
    pub updated_at: String,
    /// Identifier of the device that wrote the position.
    pub device_id: String,
}

impl ReadingPositionSync {
    /// A position to hand to another device. `progress` is 0.0-1.0
    /// through the book; `updated_at` is an RFC 3339 timestamp.
    pub fn new(
        book_id: Option<String>,
        cfi: impl Into<String>,
        chapter_index: usize,
        char_offset: CharOffset,
        progress: f64,
        updated_at: impl Into<String>,
        device_id: impl Into<String>,
    ) -> Self {
        Self {
            book_id,
            cfi: cfi.into(),
            chapter_index,
            char_offset,
            progress,
            updated_at: updated_at.into(),
            device_id: device_id.into(),
        }
    }

    /// The position as a JSON object.
    pub fn to_json(&self) -> String {
        fn esc(s: &str) -> String {
            let mut out = String::new();
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out
        }
        let book_id = match &self.book_id {
            Some(id) => format!("\"{}\"", esc(id)),
            None => "null".to_string(),
        };
        format!(
            "{{\"version\":1,\"book_id\":{book_id},\"cfi\":\"{}\",\"chapter_index\":{},\"char_offset\":{},\"progress\":{},\"updated_at\":\"{}\",\"device_id\":\"{}\"}}",
            esc(&self.cfi),
            self.chapter_index,
            self.char_offset,
            if self.progress.is_finite() {
                self.progress.clamp(0.0, 1.0)
            } else {
                0.0
            },
            esc(&self.updated_at),
            esc(&self.device_id),
        )
    }
}

/// Which position wins a sync conflict: the later update, with
/// further progress breaking ties (a device that read further
/// at the same timestamp is the one to resume from).
pub fn merge_positions<'a>(
    a: &'a ReadingPositionSync,
    b: &'a ReadingPositionSync,
) -> &'a ReadingPositionSync {
    match a.updated_at.cmp(&b.updated_at) {
        std::cmp::Ordering::Greater => a,
        std::cmp::Ordering::Less => b,
        std::cmp::Ordering::Equal => {
            if b.progress > a.progress {
                b
            } else {
                a
            }
        }
    }
}

/// Merge two annotation sets for sync: union by id, the later
/// `created_at` wins per id, and ids in either tombstone list
/// are removed. Order is by id for stable output.
pub fn merge_annotation_sets(
    a: &AnnotationSet,
    b: &AnnotationSet,
    deleted_bookmark_ids: &[String],
    deleted_marker_ids: &[String],
) -> AnnotationSet {
    let mut bookmarks: HashMap<&str, &crate::annotations::Bookmark> = HashMap::new();
    for bookmark in a.bookmarks.iter().chain(b.bookmarks.iter()) {
        match bookmarks.get(bookmark.id.as_str()) {
            Some(existing) if existing.created_at >= bookmark.created_at => {}
            _ => {
                bookmarks.insert(bookmark.id.as_str(), bookmark);
            }
        }
    }
    let mut markers: HashMap<&str, &crate::annotations::Marker> = HashMap::new();
    for marker in a.markers.iter().chain(b.markers.iter()) {
        match markers.get(marker.id.as_str()) {
            Some(existing) if existing.created_at >= marker.created_at => {}
            _ => {
                markers.insert(marker.id.as_str(), marker);
            }
        }
    }
    let mut bookmark_list: Vec<_> = bookmarks
        .into_values()
        .filter(|b| !deleted_bookmark_ids.contains(&b.id))
        .cloned()
        .collect();
    let mut marker_list: Vec<_> = markers
        .into_values()
        .filter(|m| !deleted_marker_ids.contains(&m.id))
        .cloned()
        .collect();
    bookmark_list.sort_by(|x, y| x.id.cmp(&y.id));
    marker_list.sort_by(|x, y| x.id.cmp(&y.id));
    AnnotationSet {
        version: a.version.max(b.version),
        book_id: a.book_id.clone().or_else(|| b.book_id.clone()),
        bookmarks: bookmark_list,
        markers: marker_list,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::Chapter;

    fn book(xhtml: &str) -> Book {
        Book {
            title: "作例".to_string(),
            chapters: vec![Chapter {
                href: "c.xhtml".to_string(),
                xhtml: xhtml.to_string(),
                linear: true,
                spine_index: 0,
                idref: None,
                semantic_types: Vec::new(),
            }],
            ..Book::default()
        }
    }

    #[test]
    fn accessibility_roles_and_ruby() {
        let book = book(
            "<html><body><h1>見出し</h1><p><ruby>漢字<rt>かんじ</rt></ruby>の本文。</p>\
             <ul><li>項目</li></ul><p><img src=\"a.png\" alt=\"図の説明\"/></p></body></html>",
        );
        let nodes = accessibility_tree(&book, 0);
        assert_eq!(nodes[0].role, A11yRole::Heading);
        assert_eq!(nodes[0].level, 1);
        assert!(nodes[1].text.contains("漢字（かんじ）"));
        assert!(nodes.iter().any(|n| n.role == A11yRole::ListItem));
        assert!(nodes
            .iter()
            .any(|n| n.role == A11yRole::Image && n.text == "図の説明"));
    }

    #[test]
    fn an_hr_is_a_separator_node_that_holds_no_text() {
        let book = book("<html><body><p>前</p><hr/><p>後</p></body></html>");
        let nodes = accessibility_tree(&book, 0);
        let roles: Vec<A11yRole> = nodes.iter().map(|n| n.role).collect();
        assert_eq!(
            roles,
            [
                A11yRole::Paragraph,
                A11yRole::Separator,
                A11yRole::Paragraph
            ]
        );
        // 罫線は字を持たない。位置は、その後ろの本文が始まる所にある。
        assert_eq!(nodes[1].text, "");
        assert_eq!(
            (nodes[1].char_start, nodes[1].char_end),
            (CharOffset(2), CharOffset(2))
        );
        assert_eq!(nodes[2].char_start, CharOffset(2));
    }

    #[test]
    fn ruby_readings_point_at_the_base_in_the_plain_text() {
        let book = book(
            "<html><body><p>これは<ruby>漢字<rt>かんじ</rt></ruby>と<ruby>本気<rt>マジ</rt></ruby>。</p>\
             <p><ruby>無<rt></rt></ruby>い。</p><p>終わり<ruby>海<rt>うみ</rt></ruby></p></body></html>",
        );
        let plain = crate::epub::chapter_plain_text(&book.chapters[0]);
        let readings = ruby_readings(&book, 0);
        assert_eq!(readings.len(), 3, "the ruby without a reading is left out");
        for ruby in &readings {
            let found: String = plain
                .chars()
                .skip(ruby.range.start.get())
                .take(ruby.range.len())
                .collect();
            assert_eq!(found, ruby.base, "the range holds the base text");
        }
        assert_eq!(readings[0].reading, "かんじ");
        assert_eq!(
            readings[0].range,
            TextRange::new(CharOffset(3), CharOffset(5))
        );
        assert_eq!(readings[1].reading, "マジ");
        assert_eq!(
            readings[1].range,
            TextRange::new(CharOffset(6), CharOffset(8))
        );
        assert_eq!(readings[2].base, "海");
        assert!(readings
            .windows(2)
            .all(|w| w[0].range.end <= w[1].range.start));
    }

    #[test]
    fn ruby_readings_of_an_unknown_chapter_or_a_chapter_without_ruby_are_empty() {
        let book = book("<html><body><p>ルビの無い本文。</p></body></html>");
        assert!(ruby_readings(&book, 0).is_empty());
        assert!(ruby_readings(&book, 7).is_empty());
    }

    #[test]
    fn the_accessibility_tree_and_ruby_readings_agree() {
        let book =
            book("<html><body><p>これは<ruby>漢字<rt>かんじ</rt></ruby>だ。</p></body></html>");
        let ruby = &ruby_readings(&book, 0)[0];
        let nodes = accessibility_tree(&book, 0);
        let spoken = format!("{}（{}）", ruby.base, ruby.reading);
        assert!(nodes[0].text.contains(&spoken), "{:?}", nodes[0].text);
    }

    #[test]
    fn dictionary_word_and_lemmas() {
        let book = book("<html><body><p>彼は本を読んだ。Running quickly.</p></body></html>");
        let plain = crate::epub::chapter_plain_text(&book.chapters[0]);
        let at = plain.chars().position(|c| c == '読').unwrap();
        let lookup = dictionary_lookup(&book, 0, CharOffset(at), 4).unwrap();
        assert_eq!(lookup.word, "読んだ");
        assert!(lookup.lemma_candidates.contains(&"読む".to_string()));
        let at = plain.chars().position(|c| c == 'R').unwrap();
        let lookup = dictionary_lookup(&book, 0, CharOffset(at), 4).unwrap();
        assert_eq!(lookup.word, "Running");
        assert!(lookup.lemma_candidates.contains(&"run".to_string()));
    }

    #[test]
    fn prerender_and_search_helpers() {
        assert_eq!(prerender_plan(10, 4, 2, 1, false), vec![4, 5, 6, 3]);
        assert_eq!(prerender_plan(10, 4, 1, 0, true), vec![4, 5]);
        assert!(prerender_plan(0, 0, 2, 2, false).is_empty());
        let hits = vec![SearchHit {
            chapter_index: 0,
            char_offset: CharOffset(3),
            char_len: 2,
            snippet: String::new(),
        }];
        let highlights = search_highlights(&hits, Color::rgba(255, 255, 0, 128));
        assert_eq!(highlights[0].char_start, CharOffset(3));
        assert_eq!(highlights[0].char_end, CharOffset(5));
    }

    #[test]
    fn sync_merge_rules() {
        let older = ReadingPositionSync {
            book_id: None,
            cfi: "epubcfi(/6/2)".to_string(),
            chapter_index: 0,
            char_offset: CharOffset(0),
            progress: 0.9,
            updated_at: "2026-12-08T10:00:00+09:00".to_string(),
            device_id: "a".to_string(),
        };
        let newer = ReadingPositionSync {
            progress: 0.1,
            updated_at: "2026-12-08T11:00:00+09:00".to_string(),
            device_id: "b".to_string(),
            ..older.clone()
        };
        assert_eq!(merge_positions(&older, &newer).device_id, "b");
        assert!(newer.to_json().contains("\"device_id\":\"b\""));
    }

    #[test]
    fn hit_context_survives_offsets_and_lengths_at_the_limits() {
        let book = book("<html><body><p>あいうえお</p></body></html>");
        let hit = |offset: usize, len: usize| SearchHit {
            chapter_index: 0,
            char_offset: CharOffset(offset),
            char_len: len,
            snippet: String::new(),
        };
        let plain = (String::new(), "いう".to_string(), "えお".to_string());
        let found = hit_context(&book, &hit(1, 2), 2).unwrap();
        assert_eq!(found, ("あ".to_string(), plain.1.clone(), plain.2.clone()));
        // 足し算があふれる長さでも、パニックせず、章の終わりで切る。
        let found = hit_context(&book, &hit(1, usize::MAX), usize::MAX).unwrap();
        assert_eq!(found.1, "いうえお");
        assert_eq!(found.2, "");
        let found = hit_context(&book, &hit(usize::MAX, usize::MAX), usize::MAX).unwrap();
        assert_eq!(found.1, "");
        assert_eq!(found.0, "あいうえお");
        assert!(hit_context(&book, &hit(0, 1), 1).is_some());
    }

    #[test]
    fn a_position_that_is_not_a_number_is_written_as_zero_progress() {
        let position = |progress: f64| ReadingPositionSync {
            book_id: None,
            cfi: "epubcfi(/6/2)".to_string(),
            chapter_index: 0,
            char_offset: CharOffset(0),
            progress,
            updated_at: "2026-12-08T10:00:00+09:00".to_string(),
            device_id: "a".to_string(),
        };
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let json = position(bad).to_json();
            assert!(json.contains("\"progress\":0,"), "{json}");
        }
        assert!(position(0.5).to_json().contains("\"progress\":0.5,"));
        assert!(position(7.0).to_json().contains("\"progress\":1,"));
    }
}
