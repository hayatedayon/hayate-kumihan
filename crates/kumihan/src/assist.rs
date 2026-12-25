//! Host-assistance APIs: accessibility tree, dictionary word
//! boundaries, search-hit highlights/context, page prerender
//! planning.

use crate::book::Book;
use crate::html::{parse_chapter_without_relations, Block, Inline};
use crate::location::{BookPosition, ChapterRange, CharOffset, TextRange};
use crate::search::SearchHit;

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
    /// The characters, in the chapter's plain text.
    pub range: ChapterRange,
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
    /// The characters of the base text, in the chapter's plain text.
    pub range: ChapterRange,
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
/// let range = readings[0].range.range();
/// assert_eq!((range.start().get(), range.end().get()), (1, 2));
/// ```
pub fn ruby_readings(book: &Book, chapter_index: usize) -> Vec<RubyReading> {
    crate::book::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return Vec::new();
        };
        let parsed = parse_chapter_without_relations(&chapter.xhtml, &chapter.href);
        parsed
            .blocks
            .iter()
            .flat_map(Block::inline_ranges)
            .filter_map(|(inline, range)| ruby_reading_of(inline, chapter_index, range))
            .collect()
    })
}

/// The reading an inline carries, when it is a ruby with a reading. Both
/// [`ruby_readings`] and [`accessibility_tree`] take readings from here, so
/// they cannot disagree.
pub(crate) fn ruby_reading_of(
    inline: &Inline,
    chapter_index: usize,
    range: TextRange,
) -> Option<RubyReading> {
    let Inline::Ruby { base, rt, .. } = inline else {
        return None;
    };
    if rt.is_empty() {
        return None;
    }
    Some(RubyReading {
        range: ChapterRange::new(chapter_index, range),
        base: base.clone(),
        reading: rt.clone(),
    })
}

/// Structured reading order for one chapter, for screen readers
/// and other assistive hosts. Offsets use the same counting as
/// search/selection (ruby readings excluded).
pub fn accessibility_tree(book: &Book, chapter_index: usize) -> Vec<A11yNode> {
    crate::book::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return Vec::new();
        };
        let parsed = parse_chapter_without_relations(&chapter.xhtml, &chapter.href);
        let mut nodes = Vec::new();
        for block in &parsed.blocks {
            let mut text = String::new();
            let mut char_start: Option<usize> = None;
            let mut char_end = 0usize;
            let mut images: Vec<(String, usize)> = Vec::new();
            for (inline, range) in block.inline_ranges() {
                match inline {
                    Inline::Text {
                        text: t,
                        char_offset,
                        ..
                    } => {
                        text.push_str(t);
                        char_start.get_or_insert(*char_offset);
                        char_end = char_end.max(range.end().get());
                    }
                    Inline::Ruby {
                        base, char_offset, ..
                    } => {
                        text.push_str(base);
                        if let Some(ruby) = ruby_reading_of(inline, chapter_index, range) {
                            text.push_str(&format!("（{}）", ruby.reading));
                        }
                        char_start.get_or_insert(*char_offset);
                        char_end = char_end.max(range.end().get());
                    }
                    Inline::Image { alt, .. } => {
                        images.push((alt.clone(), char_start.unwrap_or(char_end)));
                    }
                    _ => {}
                }
            }
            let epub_types: Vec<String> = block
                .epub_type(&parsed.elems)
                .map(|t| t.split_whitespace().map(|s| s.to_string()).collect())
                .unwrap_or_default();
            let in_list = parsed.elems.chain(block.elem).any(|e| e.tag == "li");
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
                    range: ChapterRange::new(
                        chapter_index,
                        TextRange::new(
                            CharOffset::new(char_start.unwrap_or(0)),
                            CharOffset::new(char_end),
                        ),
                    ),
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
                    range: ChapterRange::new(
                        chapter_index,
                        TextRange::empty_at(CharOffset::new(at)),
                    ),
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
    /// The characters, in the chapter's plain text.
    pub range: ChapterRange,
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
    position: BookPosition,
    context_chars: usize,
) -> Option<DictionaryLookup> {
    crate::book::guarded_default(|| {
        let (chapter_index, char_offset) = (position.chapter_index, position.char_offset);
        let chapter = book.chapters.get(chapter_index)?;
        let plain: Vec<char> = crate::book::chapter_plain_text(chapter).chars().collect();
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
            range: ChapterRange::new(
                chapter_index,
                TextRange::new(CharOffset::new(start), CharOffset::new(end)),
            ),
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

/// (before, matched, after) context for one hit, for result
/// lists that style the match separately.
pub fn hit_context(
    book: &Book,
    hit: &SearchHit,
    context_chars: usize,
) -> Option<(String, String, String)> {
    crate::book::guarded_default(|| {
        let chapter = book.chapters.get(hit.range.chapter_index())?;
        let plain: Vec<char> = crate::book::chapter_plain_text(chapter).chars().collect();
        let start = hit.range.range().start().get().min(plain.len());
        let end = hit.range.range().end().get().min(plain.len());
        let after_end = end.saturating_add(context_chars).min(plain.len());
        let before: String = plain[start.saturating_sub(context_chars)..start]
            .iter()
            .collect();
        let matched: String = plain[start..end].iter().collect();
        let after: String = plain[end..after_end].iter().collect();
        Some((before, matched, after))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    fn book(xhtml: &str) -> Book {
        BookParts {
            title: "作例".to_string(),
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: xhtml.to_string(),
                linear: true,
                spine_index: 0,
                idref: None,
                semantic_types: Vec::new(),
                continued: false,
                itemref_id: None,
            }],
            ..BookParts::default()
        }
        .into_book()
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
            (nodes[1].range.range().start(), nodes[1].range.range().end()),
            (CharOffset::new(2), CharOffset::new(2))
        );
        assert_eq!(nodes[2].range.range().start(), CharOffset::new(2));
    }

    #[test]
    fn ruby_readings_point_at_the_base_in_the_plain_text() {
        let book = book(
            "<html><body><p>これは<ruby>漢字<rt>かんじ</rt></ruby>と<ruby>本気<rt>マジ</rt></ruby>。</p>\
             <p><ruby>無<rt></rt></ruby>い。</p><p>終わり<ruby>海<rt>うみ</rt></ruby></p></body></html>",
        );
        let plain = crate::book::chapter_plain_text(&book.chapters[0]);
        let readings = ruby_readings(&book, 0);
        assert_eq!(readings.len(), 3, "the ruby without a reading is left out");
        for ruby in &readings {
            let found: String = plain
                .chars()
                .skip(ruby.range.range().start().get())
                .take(ruby.range.len())
                .collect();
            assert_eq!(found, ruby.base, "the range holds the base text");
        }
        assert_eq!(readings[0].reading, "かんじ");
        assert_eq!(
            readings[0].range.range(),
            TextRange::new(CharOffset::new(3), CharOffset::new(5))
        );
        assert_eq!(readings[1].reading, "マジ");
        assert_eq!(
            readings[1].range.range(),
            TextRange::new(CharOffset::new(6), CharOffset::new(8))
        );
        assert_eq!(readings[2].base, "海");
        assert!(readings
            .windows(2)
            .all(|w| w[0].range.end() <= w[1].range.start()));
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
        let plain = crate::book::chapter_plain_text(&book.chapters[0]);
        let at = plain.chars().position(|c| c == '読').unwrap();
        let lookup =
            dictionary_lookup(&book, BookPosition::new(0, CharOffset::new(at)), 4).unwrap();
        assert_eq!(lookup.word, "読んだ");
        assert!(lookup.lemma_candidates.contains(&"読む".to_string()));
        let at = plain.chars().position(|c| c == 'R').unwrap();
        let lookup =
            dictionary_lookup(&book, BookPosition::new(0, CharOffset::new(at)), 4).unwrap();
        assert_eq!(lookup.word, "Running");
        assert!(lookup.lemma_candidates.contains(&"run".to_string()));
    }

    #[test]
    fn hit_context_survives_offsets_and_lengths_at_the_limits() {
        let book = book("<html><body><p>あいうえお</p></body></html>");
        let hit = |offset: usize, len: usize| SearchHit {
            range: ChapterRange::new(
                0,
                TextRange::new(
                    CharOffset::new(offset),
                    CharOffset::new(offset.saturating_add(len)),
                ),
            ),
            snippet: String::new(),
            in_reading: false,
            visibility: crate::HitVisibility::NotChecked,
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
}
