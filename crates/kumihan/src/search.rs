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
    /// Surrounding plain text (about 20 chars each side).
    pub snippet: String,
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

fn make_hit(chapter_index: usize, plain: &[char], orig_start: usize, orig_end: usize) -> SearchHit {
    let snip_lo = orig_start.saturating_sub(20);
    let snip_hi = (orig_end + 20).min(plain.len());
    SearchHit {
        position: BookPosition::new(chapter_index, CharOffset::new(orig_start)),
        char_len: orig_end.saturating_sub(orig_start),
        snippet: plain[snip_lo..snip_hi].iter().collect(),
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
        Some(
            regex::RegexBuilder::new(query)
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
        let plain: Vec<char> = html::chapter_plain_text(chapter).chars().collect();
        let input: Vec<(char, usize)> = plain
            .iter()
            .copied()
            .enumerate()
            .map(|(i, c)| (c, i))
            .collect();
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
        let (norm, map) = normalize_stream(&input, &text_options, true);

        if let Some(re) = &compiled {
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
                if start >= end || end > map.len() {
                    continue;
                }
                let orig_start = map[start];
                let orig_end = map[end - 1] + 1;
                delivered += 1;
                if !on_hit(make_hit(ci, &plain, orig_start, orig_end)) || delivered >= cap {
                    return Ok(delivered);
                }
            }
        } else {
            let q = &plain_query;
            if norm.len() < q.len() {
                continue;
            }
            for start in 0..=norm.len() - q.len() {
                if norm[start..start + q.len()] == q[..] {
                    let orig_start = map[start];
                    let orig_end = map[start + q.len() - 1] + 1;
                    delivered += 1;
                    if !on_hit(make_hit(ci, &plain, orig_start, orig_end)) || delivered >= cap {
                        return Ok(delivered);
                    }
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
}
