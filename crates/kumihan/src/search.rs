//! Full-text search over chapter plain text.
//!
//! Plain search collapses whitespace runs in both query and
//! text, as Hayate Reader's search does so that results agree. Options add case folding,
//! full/half-width normalization (fullwidth ASCII, halfwidth
//! katakana including dakuten composition), and regular
//! expressions via the `regex` crate (linear-time matching, so
//! a hostile pattern cannot backtrack exponentially; compiled
//! size is capped as well).
//!
//! Regex patterns match against the same whitespace-collapsed,
//! normalized text as plain search. The pattern itself is not
//! width-normalized: write it against normalized text (e.g.
//! halfwidth `ABC` matches fullwidth `ＡＢＣ` when
//! `normalize_width` is on).
//!
//! Soft hyphens (U+00AD), which only mark where a word may be
//! broken, are ignored in the text and in a plain query, so
//! `regularly` finds `regu\u{ad}larly`. A hit that spans one
//! includes it in its range. A regular expression is matched against
//! the text without them, so a soft hyphen written in the pattern
//! never matches.
//!
//! [`SearchOptions::readings`] also searches ruby readings. Each
//! chapter is searched a second time with every annotated base
//! replaced by its reading, so a query can run from a reading into
//! the text around it (`たべる` finds `食べる` with `た` over `食`).
//! A hit found this way covers the whole base of every reading it
//! touches, so its range can be passed to
//! [`Page::rects_for_range`](crate::Page::rects_for_range).

use crate::book::{Book, NonLinear};
use crate::html;
use crate::location::{BookPosition, CharOffset, TextRange};
use crate::{Color, Highlight};

/// One search hit, positioned by chapter + char offset.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SearchHit {
    /// Where the hit starts: its chapter and the offset of its first character.
    pub position: BookPosition,
    /// Length of the hit in characters.
    pub char_len: usize,
    /// Surrounding plain text (about 20 chars each side). A hit longer than
    /// 100 chars is cut there: the snippet then ends with the hit's first 100
    /// chars, while the hit's range stays whole.
    pub snippet: String,
    /// Whether the hit was found through a ruby reading, so the text in its
    /// range need not contain the query. The range is then the whole base,
    /// which may be longer or shorter than the query, and a small kana in the
    /// query may have matched a full-size one in the reading. Always false
    /// unless [`SearchOptions::readings`] is on.
    pub in_reading: bool,
}

/// What to search for and how; see the fields. [`Default::default()`] is a case-sensitive plain-text search of the reading flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchOptions {
    /// Default true (historical behaviour).
    pub case_sensitive: bool,
    /// Fold fullwidth ASCII to ASCII, ideographic space to
    /// space, and halfwidth katakana to fullwidth (composing
    /// dakuten/handakuten marks), in both query and text.
    pub normalize_width: bool,
    /// Treat the query as a regular expression.
    pub regex: bool,
    /// First chapter to search (streaming/resume support).
    pub chapter_start: usize,
    /// Chapter to stop before; `None` searches to the end.
    pub chapter_end: Option<usize>,
    /// Hit cap for this call; 0 uses the built-in cap
    /// (10,000). Larger values are clamped to the built-in cap.
    pub max_hits: usize,
    /// Whether chapters with spine `linear="no"` are searched.
    /// The default, [`NonLinear::OutOfFlow`], searches the main
    /// flow only; [`NonLinear::InFlow`] searches every chapter,
    /// like Hayate Reader.
    pub non_linear: NonLinear,
    /// Also search ruby readings. Default false.
    ///
    /// A match that needs both the base of one ruby and the reading of
    /// another is not found. A spot matched both in the text and through a
    /// reading is reported once, as a text match. Readings made only of dots
    /// (used as emphasis marks) are not searched, nor is a second annotation
    /// in `rtc`. When a ruby opens inside another one, the outer reading
    /// covers only the outer base after the inner ruby.
    ///
    /// Ruby often writes small kana at full size (`きよう` for `きょう`), so in
    /// a plain search a small kana in the query also matches the full-size one
    /// in a reading. Spaces inside a reading written only in kana are ignored.
    ///
    /// Regular expressions match readings as written. They take matches that
    /// do not overlap from the text with readings, so a match that touches no
    /// reading can use up the characters a reading match would need.
    pub readings: bool,
    /// Treat hiragana and katakana as the same, in query, text and readings.
    /// Default false. In a regular expression the hiragana written in the
    /// pattern is read as katakana, so `\p{Hiragana}` finds nothing, nor does
    /// hiragana written as a code point such as `\x{3042}`.
    /// Halfwidth katakana also needs `normalize_width`.
    pub fold_kana: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            case_sensitive: true,
            normalize_width: false,
            regex: false,
            chapter_start: 0,
            chapter_end: None,
            max_hits: 0,
            non_linear: NonLinear::OutOfFlow,
            readings: false,
            fold_kana: false,
        }
    }
}

/// Why a search could not be run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SearchError {
    /// The regex did not compile (message from the regex crate).
    InvalidRegex(String),
    /// Query exceeds the length cap for its mode.
    QueryTooLong,
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::InvalidRegex(msg) => write!(f, "invalid regular expression: {msg}"),
            SearchError::QueryTooLong => write!(f, "search query too long"),
        }
    }
}

impl std::error::Error for SearchError {}

/// Stands in for a compiled regular expression when the `regex` feature is off. It is
/// never built (a regular-expression search is refused first), and it finds nothing.
#[cfg(not(feature = "regex"))]
struct NoRegex;
#[cfg(not(feature = "regex"))]
struct NoMatch;
#[cfg(not(feature = "regex"))]
impl NoMatch {
    fn start(&self) -> usize {
        0
    }
    fn end(&self) -> usize {
        0
    }
}
#[cfg(feature = "regex")]
type Matcher = regex::Regex;
#[cfg(not(feature = "regex"))]
type Matcher = NoRegex;

#[cfg(not(feature = "regex"))]
impl NoRegex {
    fn find_iter(&self, _text: &str) -> std::iter::Empty<NoMatch> {
        std::iter::empty()
    }
}

const MAX_SEARCH_HITS: usize = 10_000;
const MAX_PLAIN_QUERY_CHARS: usize = 256;
const MAX_REGEX_QUERY_CHARS: usize = 1024;

const HALFWIDTH_KANA: &str = "ｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜﾝｧｨｩｪｫｯｬｭｮｦｰ｡｢｣､･";
const FULLWIDTH_KANA: &str = "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワンァィゥェォッャュョヲー。「」、・";

fn voiced(c: char, handakuten: bool) -> Option<char> {
    let (from, to) = if handakuten {
        ("ハヒフヘホ", "パピプペポ")
    } else {
        (
            "カキクケコサシスセソタチツテトハヒフヘホウ",
            "ガギグゲゴザジズゼゾダヂヅデドバビブベボヴ",
        )
    };
    from.chars()
        .position(|f| f == c)
        .and_then(|i| to.chars().nth(i))
}

/// Width-normalize one char (dakuten marks are handled by the
/// stream normalizer, which can see the previous char).
fn normalize_width_char(c: char) -> char {
    match c {
        '！'..='～' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        '　' => ' ',
        _ => {
            if let Some(i) = HALFWIDTH_KANA.chars().position(|h| h == c) {
                FULLWIDTH_KANA.chars().nth(i).unwrap_or(c)
            } else {
                c
            }
        }
    }
}

/// Hiragana (and the hiragana iteration marks) to the katakana at the same
/// place in its block.
fn hiragana_to_katakana(c: char) -> char {
    match c {
        '\u{3041}'..='\u{3096}' | 'ゝ' | 'ゞ' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
        _ => c,
    }
}

/// The full-size kana a small kana stands for.
fn full_size_kana(c: char) -> Option<char> {
    const SMALL: &str = "ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ";
    const FULL: &str = "あいうえおつやゆよわかけアイウエオツヤユヨワカケ";
    let i = SMALL.chars().position(|small| small == c)?;
    FULL.chars().nth(i)
}

/// The most chars of a hit a snippet holds.
const MAX_SNIPPET_HIT_CHARS: usize = 100;

/// Whether a reading is only dots, which stand in for emphasis marks.
fn is_dot_mark(c: char) -> bool {
    matches!(
        c,
        '・' | '･'
            | '·'
            | '•'
            | '‧'
            | '∙'
            | '⋅'
            | '.'
            | '．'
            | '、'
            | '丶'
            | '﹅'
            | '﹆'
            | '●'
            | '○'
            | '◦'
            | '◎'
            | '◉'
            | '▲'
            | '△'
    )
}

/// The ruby readings that can be searched, in reading order: the range of the
/// base in the plain text and the reading.
fn searchable_readings(blocks: &[html::Block]) -> Vec<(TextRange, String)> {
    blocks
        .iter()
        .flat_map(html::Block::inline_ranges)
        .filter_map(|(inline, range)| crate::assist::ruby_reading_of(inline, range))
        .filter_map(|ruby| {
            let reading = html::plain_text_of(&ruby.reading);
            let reading = reading.trim();
            let words = reading
                .chars()
                .any(|c| !c.is_whitespace() && !is_dot_mark(c));
            let kana = reading.chars().all(|c| c.is_whitespace() || is_kana(c));
            (words && !ruby.range.is_empty()).then(|| {
                let reading = if kana {
                    reading.chars().filter(|c| !c.is_whitespace()).collect()
                } else {
                    reading.to_string()
                };
                (ruby.range, reading)
            })
        })
        .collect()
}

/// Hiragana, katakana and their halfwidth forms, with the prolonged sound mark
/// and the middle dot.
fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff65}'..='\u{ff9f}')
}

/// Where one char of the text with readings stands in the plain text. A
/// chapter's offsets fit in 32 bits.
struct Span {
    start: u32,
    end: u32,
    from_reading: bool,
}

/// The chapter text with every annotated base replaced by its reading, each
/// char paired with its index in the second list.
fn with_readings(
    plain: &[char],
    readings: &[(TextRange, String)],
) -> (Vec<(char, usize)>, Vec<Span>) {
    let mut text = Vec::with_capacity(plain.len());
    let mut spans = Vec::with_capacity(plain.len());
    let mut push = |c: char, start: usize, end: usize, from_reading: bool| {
        text.push((c, spans.len()));
        spans.push(Span {
            start: u32::try_from(start).unwrap_or(u32::MAX),
            end: u32::try_from(end).unwrap_or(u32::MAX),
            from_reading,
        });
    };
    let mut at = 0;
    for (range, reading) in readings {
        let (start, end) = (range.start.get(), range.end.get());
        if start < at || end > plain.len() {
            continue;
        }
        for (i, &c) in (at..).zip(&plain[at..start]) {
            push(c, i, i + 1, false);
        }
        for c in reading.chars() {
            push(c, start, end, true);
        }
        at = end;
    }
    for (i, &c) in (at..).zip(&plain[at..]) {
        push(c, i, i + 1, false);
    }
    (text, spans)
}

/// Whether one of `hits` (ordered by start and by end) lies within `range`, or
/// holds it.
fn same_spot(hits: &[(usize, usize)], range: (usize, usize)) -> bool {
    let first_inside = hits.partition_point(|hit| hit.0 < range.0);
    let starting_before = hits.partition_point(|hit| hit.0 <= range.0);
    hits.get(first_inside).is_some_and(|hit| hit.1 <= range.1)
        || starting_before
            .checked_sub(1)
            .is_some_and(|last| hits[last].1 >= range.1)
}

/// Call `on_match` with each match as a range of `norm`, in order, until it
/// returns false. Returns false when it did. `plain_at` says whether a plain
/// query of `plain_len` chars starts at a place.
fn for_each_match(
    norm: &[char],
    compiled: Option<&Matcher>,
    plain_len: usize,
    plain_at: impl Fn(usize) -> bool,
    on_match: &mut dyn FnMut(usize, usize) -> bool,
) -> bool {
    let Some(re) = compiled else {
        if norm.len() < plain_len {
            return true;
        }
        return (0..=norm.len() - plain_len)
            .filter(|&start| plain_at(start))
            .all(|start| on_match(start, start + plain_len));
    };
    let norm_string: String = norm.iter().collect();
    // Byte offset -> char index in `norm`.
    let mut byte_to_char: Vec<usize> = Vec::with_capacity(norm_string.len() + 1);
    for (char_idx, (byte_idx, _)) in norm_string.char_indices().enumerate() {
        while byte_to_char.len() < byte_idx {
            byte_to_char.push(char_idx);
        }
        byte_to_char.push(char_idx);
    }
    while byte_to_char.len() <= norm_string.len() {
        byte_to_char.push(norm.len());
    }
    for m in re.find_iter(&norm_string) {
        if m.start() == m.end() {
            continue; // empty matches are not hits
        }
        let start = byte_to_char[m.start()];
        let end = byte_to_char[m.end()];
        if start >= end || end > norm.len() {
            continue;
        }
        if !on_match(start, end) {
            return false;
        }
    }
    true
}

/// Normalize a char stream, keeping a map from each output char
/// to its original char index. Whitespace runs collapse to one
/// space (leading runs dropped), matching plain search. Soft
/// hyphens (U+00AD) are dropped; a hit that spans one covers it,
/// because the map keeps the original indices.
fn normalize_stream(
    input: &[(char, usize)],
    options: &SearchOptions,
    collapse_whitespace: bool,
) -> (Vec<char>, Vec<usize>) {
    let mut out: Vec<char> = Vec::new();
    let mut map: Vec<usize> = Vec::new();
    for &(c, orig) in input {
        if c == '\u{00ad}' {
            continue;
        }
        // Dakuten composition for halfwidth kana: ｶ + ﾞ -> ガ.
        if options.normalize_width && (c == 'ﾞ' || c == 'ﾟ') {
            if let Some(last) = out.last_mut() {
                if let Some(v) = voiced(*last, c == 'ﾟ') {
                    *last = v;
                    continue;
                }
            }
            continue;
        }
        let c = if options.normalize_width {
            normalize_width_char(c)
        } else {
            c
        };
        let c = if options.fold_kana {
            hiragana_to_katakana(c)
        } else {
            c
        };
        if collapse_whitespace && c.is_whitespace() {
            if !out.is_empty() && out.last() != Some(&' ') {
                out.push(' ');
                map.push(orig);
            }
            continue;
        }
        if options.case_sensitive {
            out.push(c);
            map.push(orig);
        } else {
            for folded in c.to_lowercase() {
                out.push(folded);
                map.push(orig);
            }
        }
    }
    (out, map)
}

fn make_hit(
    chapter_index: usize,
    plain: &[char],
    orig_start: usize,
    orig_end: usize,
    in_reading: bool,
) -> SearchHit {
    let snip_lo = orig_start.saturating_sub(20);
    let snip_hi = if orig_end - orig_start > MAX_SNIPPET_HIT_CHARS {
        orig_start + MAX_SNIPPET_HIT_CHARS
    } else {
        (orig_end + 20).min(plain.len())
    };
    SearchHit {
        position: BookPosition::new(chapter_index, CharOffset::new(orig_start)),
        char_len: orig_end.saturating_sub(orig_start),
        snippet: plain[snip_lo..snip_hi].iter().collect(),
        in_reading,
    }
}

/// All search hits as highlights in one colour, ready for
/// [`Page::apply_highlights`](crate::Page::apply_highlights).
pub fn search_highlights(hits: &[SearchHit], color: Color) -> Vec<Highlight> {
    hits.iter()
        .map(|hit| Highlight {
            chapter_index: hit.position.chapter_index,
            range: TextRange::new(
                hit.position.char_offset,
                hit.position.char_offset + hit.char_len,
            ),
            color,
        })
        .collect()
}

/// Search the book for `query` and collect the hits, in reading order. Use [`search_book_each`] to stream them.
pub fn search_book(
    book: &Book,
    query: &str,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, SearchError> {
    crate::book::guarded(
        || Ok(Vec::new()),
        || {
            let mut hits = Vec::new();
            search_book_each(book, query, options, &mut |hit| {
                hits.push(hit);
                true
            })?;
            Ok(hits)
        },
    )
}

/// Streaming search: each hit is handed to `on_hit` as soon as
/// it is found, chapter by chapter, so hosts can show results
/// incrementally or stop early. Return `false` from `on_hit`
/// to stop; the number of hits delivered is returned. Combine
/// with `chapter_start`/`chapter_end`/`max_hits` in
/// [`SearchOptions`] to page through a large book.
pub fn search_book_each(
    book: &Book,
    query: &str,
    options: &SearchOptions,
    on_hit: &mut dyn FnMut(SearchHit) -> bool,
) -> Result<usize, SearchError> {
    let query_chars = query.chars().count();
    if options.regex {
        if query_chars > MAX_REGEX_QUERY_CHARS {
            return Err(SearchError::QueryTooLong);
        }
        if query.trim().is_empty() {
            return Ok(0);
        }
    } else if query_chars > MAX_PLAIN_QUERY_CHARS * 4 {
        // Raw cap before normalization; the normalized cap is
        // checked below. (Whitespace-heavy queries shrink.)
        return Err(SearchError::QueryTooLong);
    }

    #[cfg(feature = "regex")]
    let compiled = if options.regex {
        // Hiragana is never regex syntax, so the pattern can be folded as text.
        let pattern: String = if options.fold_kana {
            query.chars().map(hiragana_to_katakana).collect()
        } else {
            query.to_string()
        };
        Some(
            regex::RegexBuilder::new(&pattern)
                .case_insensitive(!options.case_sensitive)
                .size_limit(1 << 20)
                .dfa_size_limit(1 << 20)
                .build()
                .map_err(|e| SearchError::InvalidRegex(e.to_string()))?,
        )
    } else {
        None
    };
    // Without the `regex` feature a regular-expression search is refused, so the
    // caller learns the feature is off instead of getting no hits.
    #[cfg(not(feature = "regex"))]
    if options.regex {
        return Err(SearchError::InvalidRegex(
            "regular expressions (feature `regex` is disabled)".to_string(),
        ));
    }
    #[cfg(not(feature = "regex"))]
    let compiled: Option<NoRegex> = None;

    let plain_query: Vec<char> = if options.regex {
        Vec::new()
    } else {
        let input: Vec<(char, usize)> = query.chars().enumerate().map(|(i, c)| (c, i)).collect();
        let (mut q, _) = normalize_stream(&input, options, true);
        if q.last() == Some(&' ') {
            q.pop();
        }
        if q.len() > MAX_PLAIN_QUERY_CHARS {
            return Err(SearchError::QueryTooLong);
        }
        q
    };
    if !options.regex && plain_query.is_empty() {
        return Ok(0);
    }

    let cap = if options.max_hits == 0 {
        MAX_SEARCH_HITS
    } else {
        options.max_hits.min(MAX_SEARCH_HITS)
    };
    let mut delivered = 0usize;
    let chapter_end = options
        .chapter_end
        .unwrap_or(book.chapters.len())
        .min(book.chapters.len());
    for (ci, chapter) in book.chapters.iter().enumerate() {
        if ci < options.chapter_start || ci >= chapter_end {
            continue;
        }
        // Auxiliary (linear="no") chapters are not part of the
        // main text search unless the caller puts them in flow.
        if !options.non_linear.includes(chapter) {
            continue;
        }
        let (plain, readings) = if options.readings {
            let (plain, blocks) = html::plain_text_and_blocks(&chapter.xhtml, &chapter.href);
            (plain.chars().collect(), searchable_readings(&blocks))
        } else {
            let plain: Vec<char> = html::chapter_plain_text(chapter).chars().collect();
            (plain, Vec::new())
        };
        // In regex mode, case folding is the regex engine's job;
        // normalizing here too would break escapes/classes.
        let text_options = SearchOptions {
            case_sensitive: if options.regex {
                true
            } else {
                options.case_sensitive
            },
            ..*options
        };
        let q = &plain_query;
        let mut deliver = |start: usize, end: usize, in_reading: bool| {
            delivered += 1;
            on_hit(make_hit(ci, &plain, start, end, in_reading)) && delivered < cap
        };

        // The buffers of the search of the text itself are freed before the
        // text with readings is built.
        let mut text_hits: Vec<(usize, usize)> = Vec::new();
        {
            let input: Vec<(char, usize)> = plain
                .iter()
                .copied()
                .enumerate()
                .map(|(i, c)| (c, i))
                .collect();
            let (norm, map) = normalize_stream(&input, &text_options, true);
            let in_text = |start: usize| norm[start..start + q.len()] == q[..];
            if readings.is_empty() {
                let more = for_each_match(
                    &norm,
                    compiled.as_ref(),
                    q.len(),
                    in_text,
                    &mut |start, end| deliver(map[start], map[end - 1] + 1, false),
                );
                if !more {
                    return Ok(delivered);
                }
                continue;
            }
            for_each_match(
                &norm,
                compiled.as_ref(),
                q.len(),
                in_text,
                &mut |start, end| {
                    text_hits.push((map[start], map[end - 1] + 1));
                    true
                },
            );
        }

        let (input, spans) = with_readings(&plain, &readings);
        let (norm, map) = normalize_stream(&input, &text_options, true);
        let from_reading = |i: usize| spans[map[i]].from_reading;
        let full: Vec<Option<char>> = q.iter().map(|&c| full_size_kana(c)).collect();
        let in_reading = |start: usize| {
            q.iter().enumerate().all(|(k, &wanted)| {
                let found = norm[start + k];
                found == wanted || (full[k] == Some(found) && from_reading(start + k))
            })
        };
        let mut reading_hits: Vec<(usize, usize)> = Vec::new();
        let mut last = None;
        for_each_match(
            &norm,
            compiled.as_ref(),
            q.len(),
            in_reading,
            &mut |start, end| {
                // Matches that touch no reading are the text matches again.
                if (start..end).any(from_reading) {
                    let range = (
                        spans[map[start]].start as usize,
                        spans[map[end - 1]].end as usize,
                    );
                    // Two matches inside one reading cover the same base.
                    if last != Some(range) && !same_spot(&text_hits, range) {
                        reading_hits.push(range);
                    }
                    last = Some(range);
                }
                true
            },
        );

        let mut text_hits = text_hits.into_iter().peekable();
        let mut reading_hits = reading_hits.into_iter().peekable();
        loop {
            let from_text = match (text_hits.peek(), reading_hits.peek()) {
                (Some(text), Some(reading)) => text.0 <= reading.0,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            let next = if from_text {
                text_hits.next()
            } else {
                reading_hits.next()
            };
            if let Some((start, end)) = next {
                if !deliver(start, end, !from_text) {
                    return Ok(delivered);
                }
            }
        }
    }
    Ok(delivered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_highlights_cover_each_hit_in_one_colour() {
        let hit = |chapter_index, offset, len| SearchHit {
            position: BookPosition::new(chapter_index, CharOffset::new(offset)),
            char_len: len,
            snippet: String::new(),
            in_reading: false,
        };
        let color = Color::rgba(255, 255, 0, 128);
        let highlights = search_highlights(&[hit(0, 3, 2), hit(2, 0, 4)], color);
        assert_eq!(highlights.len(), 2);
        assert_eq!(highlights[0].chapter_index, 0);
        assert_eq!(
            highlights[0].range,
            TextRange::new(CharOffset::new(3), CharOffset::new(5))
        );
        assert_eq!(highlights[1].chapter_index, 2);
        assert_eq!(highlights[1].range.end, CharOffset::new(4));
        assert!(highlights.iter().all(|h| h.color == color));
        assert!(search_highlights(&[], color).is_empty());
    }

    fn book(body: &str) -> Book {
        Book::from_html(&format!("<html><body>{body}</body></html>"), "t").unwrap()
    }

    fn readings_on() -> SearchOptions {
        SearchOptions {
            readings: true,
            ..SearchOptions::default()
        }
    }

    /// Each hit as the text of its range and whether it came from a reading.
    fn found(book: &Book, query: &str, options: &SearchOptions) -> Vec<(String, bool)> {
        let hits = search_book(book, query, options).unwrap();
        hits.iter()
            .map(|hit| {
                let plain = html::chapter_plain_text(&book.chapters[hit.position.chapter_index]);
                let text = plain
                    .chars()
                    .skip(hit.position.char_offset.get())
                    .take(hit.char_len)
                    .collect();
                (text, hit.in_reading)
            })
            .collect()
    }

    fn by_reading(texts: &[&str]) -> Vec<(String, bool)> {
        texts.iter().map(|t| (t.to_string(), true)).collect()
    }

    fn in_text(texts: &[&str]) -> Vec<(String, bool)> {
        texts.iter().map(|t| (t.to_string(), false)).collect()
    }

    #[test]
    fn a_reading_is_searched_only_when_asked_and_a_hit_covers_the_base() {
        let book = book("<p>この<ruby>漢字<rt>かんじ</rt></ruby>は。</p>");
        let on = readings_on();
        assert!(found(&book, "かんじ", &SearchOptions::default()).is_empty());
        assert_eq!(found(&book, "かんじ", &on), by_reading(&["漢字"]));
        assert_eq!(found(&book, "ん", &on), by_reading(&["漢字"]));
        assert_eq!(found(&book, "のかん", &on), by_reading(&["の漢字"]));
        assert_eq!(found(&book, "じは", &on), by_reading(&["漢字は"]));
        assert_eq!(found(&book, "漢字", &on), in_text(&["漢字"]));
        let hit = &search_book(&book, "かんじ", &on).unwrap()[0];
        assert_eq!(hit.snippet, "この漢字は。");
    }

    #[test]
    fn readings_run_into_okurigana_and_across_rubies() {
        let on = readings_on();
        let eat = book("<p><ruby>食<rt>た</rt></ruby>べる</p>");
        assert_eq!(found(&eat, "たべる", &on), by_reading(&["食べる"]));
        // One ruby to a character, in separate elements and in one.
        let apart = book("<p><ruby>漢<rt>かん</rt></ruby><ruby>字<rt>じ</rt></ruby></p>");
        assert_eq!(found(&apart, "かんじ", &on), by_reading(&["漢字"]));
        assert_eq!(found(&apart, "かん", &on), by_reading(&["漢"]));
        let joined = book("<p><ruby>漢<rp>(</rp><rt>かん</rt>\n字<rt>じ</rt></ruby></p>");
        assert_eq!(found(&joined, "かんじ", &on), by_reading(&["漢字"]));
        assert_eq!(found(&joined, "かん", &on), by_reading(&["漢字"]));
    }

    #[test]
    fn one_spot_is_reported_once() {
        let on = readings_on();
        let same = book("<p><ruby>かな<rt>かな</rt></ruby></p>");
        assert_eq!(found(&same, "かな", &on), in_text(&["かな"]));
        assert_eq!(found(&same, "な", &on), in_text(&["な"]));
        let twice = book("<p><ruby>感心<rt>かんしん</rt></ruby></p>");
        assert_eq!(found(&twice, "ん", &on), by_reading(&["感心"]));
        // A text match next to a reading match is another spot.
        let next = book("<p>ああ<ruby>亜<rt>あ</rt></ruby></p>");
        let mut expected = in_text(&["ああ"]);
        expected.extend(by_reading(&["あ亜"]));
        assert_eq!(found(&next, "ああ", &on), expected);
    }

    #[test]
    fn dots_and_annotations_that_are_not_readings_are_not_searched() {
        let on = readings_on();
        for dots in ["・・", "﹅﹅", "丶 丶", "●"] {
            let book = book(&format!("<p>だ<ruby>大事<rt>{dots}</rt></ruby>な</p>"));
            assert_eq!(found(&book, "だ大事な", &on), in_text(&["だ大事な"]));
            assert!(found(&book, dots, &on).is_empty(), "{dots}");
        }
        let empty = book("<p><ruby>無<rt> </rt></ruby>い</p>");
        assert_eq!(found(&empty, "無い", &on), in_text(&["無い"]));
        let second = book("<p><ruby><rb>東</rb><rt>ひがし</rt><rtc><rt>east</rt></rtc></ruby></p>");
        assert_eq!(found(&second, "ひがし", &on), by_reading(&["東"]));
        assert!(found(&second, "east", &on).is_empty());
        let nested = book("<p><ruby>超<ruby>電磁<rt>でんじ</rt></ruby>砲<rt>ほう</rt></ruby></p>");
        assert_eq!(
            found(&nested, "超でんじほう", &on),
            by_reading(&["超電磁砲"])
        );
    }

    #[test]
    fn small_kana_match_the_full_size_ones_ruby_writes() {
        let on = readings_on();
        let full = book("<p><ruby>今日<rt>きよう</rt></ruby>。きよう</p>");
        assert_eq!(found(&full, "きょう", &on), by_reading(&["今日"]));
        let small = book("<p><ruby>今日<rt>きょう</rt></ruby></p>");
        assert!(found(&small, "きよう", &on).is_empty());
    }

    #[test]
    fn kana_width_case_and_soft_hyphens_apply_to_readings() {
        let ruby =
            book("<p><ruby>本気<rt>マジ</rt></ruby>と<ruby>頁<rt>Pa\u{ad}ge</rt></ruby>とひら</p>");
        let kana = SearchOptions {
            fold_kana: true,
            ..readings_on()
        };
        assert!(found(&ruby, "まじ", &readings_on()).is_empty());
        assert_eq!(found(&ruby, "まじ", &kana), by_reading(&["本気"]));
        assert_eq!(found(&ruby, "ヒラ", &kana), in_text(&["ひら"]));
        let loose = SearchOptions {
            case_sensitive: false,
            normalize_width: true,
            ..kana
        };
        assert_eq!(found(&ruby, "ﾏｼﾞ", &loose), by_reading(&["本気"]));
        assert_eq!(found(&ruby, "ｐａｇｅ", &loose), by_reading(&["頁"]));
    }

    #[cfg(feature = "regex")]
    #[test]
    fn a_regular_expression_runs_over_readings() {
        let ruby = book("<p><ruby>食<rt>た</rt></ruby>べた。<ruby>本気<rt>マジ</rt></ruby></p>");
        let regex = SearchOptions {
            regex: true,
            fold_kana: true,
            ..readings_on()
        };
        assert_eq!(found(&ruby, "た[べぺ]", &regex), by_reading(&["食べ"]));
        assert_eq!(found(&ruby, "ま.", &regex), by_reading(&["本気"]));
    }

    #[test]
    fn hits_from_text_and_readings_come_in_order_and_stop_at_the_cap() {
        let book = book("<p>うみ<ruby>海<rt>うみ</rt></ruby>うみ</p>");
        let mut expected = in_text(&["うみ"]);
        expected.extend(by_reading(&["海"]));
        expected.extend(in_text(&["うみ"]));
        assert_eq!(found(&book, "うみ", &readings_on()), expected);
        let two = SearchOptions {
            max_hits: 2,
            ..readings_on()
        };
        assert_eq!(found(&book, "うみ", &two), expected[..2]);
        let mut seen = 0;
        let delivered = search_book_each(&book, "うみ", &readings_on(), &mut |_| {
            seen += 1;
            false
        })
        .unwrap();
        assert_eq!((delivered, seen), (1, 1));
    }

    #[test]
    fn a_long_hit_does_not_make_a_long_snippet() {
        let base = "字".repeat(5_000);
        let body = format!("<ruby>{base}<rt>a</rt></ruby>aaaaaaaaaa").repeat(4);
        let book = book(&format!("<p>{body}</p>"));
        let hits = search_book(&book, "aaaaaaaaaa", &readings_on()).unwrap();
        assert!(hits
            .iter()
            .any(|hit| hit.in_reading && hit.char_len > 5_000));
        for hit in &hits {
            assert!(hit.snippet.chars().count() <= 20 + MAX_SNIPPET_HIT_CHARS);
        }
    }

    #[test]
    fn hits_in_the_text_are_the_same_with_and_without_readings() {
        let book = book(
            "<h1>見出し</h1><p> </p><table><tr><td><ruby>海<rt>うみ</rt></ruby>の</td>\
             <td>海</td></tr></table><p>\u{3000}</p><hr/><p>海<br/><ruby>空<rt>そら</rt></ruby>と海</p>",
        );
        for query in ["海", "の", "と海"] {
            let without = search_book(&book, query, &SearchOptions::default()).unwrap();
            let with: Vec<SearchHit> = search_book(&book, query, &readings_on())
                .unwrap()
                .into_iter()
                .filter(|hit| !hit.in_reading)
                .collect();
            assert!(!without.is_empty());
            assert_eq!(with, without, "{query}");
        }
    }

    #[test]
    fn spaces_in_a_kana_reading_and_dots_beside_letters() {
        let on = readings_on();
        let spaced = book(
            "<p><ruby>東京<rt>とう きょう</rt></ruby><ruby>人工<rt>artificial life</rt></ruby>\
             <ruby>他<rt>・ほか</rt></ruby></p>",
        );
        assert_eq!(found(&spaced, "とうきょう", &on), by_reading(&["東京"]));
        assert_eq!(
            found(&spaced, "artificial life", &on),
            by_reading(&["人工"])
        );
        assert!(found(&spaced, "artificiallife", &on).is_empty());
        assert_eq!(found(&spaced, "ほか", &on), by_reading(&["他"]));
    }
}
