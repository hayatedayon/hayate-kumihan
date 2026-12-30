//! Host-assistance APIs: accessibility tree, dictionary word
//! boundaries, search-hit highlights/context, page prerender
//! planning.

mod tree;
pub(crate) use tree::{svg_name, tree_for_screen};

#[cfg(test)]
pub(crate) use tree::accessibility_tree;

pub use tree::{
    A11yCell, A11yDirection, A11yLineRun, A11yMediaSource, A11yNode, A11yNodeId, A11yOptions,
    A11yRole, A11ySetPosition, A11yStyles, A11yTable, A11yText, A11yTextUnit, A11yTree,
};

use crate::book::Book;
use crate::chapter_cache::Admit;
use crate::html::{parse_chapter_to_report, Block, ElemId, Inline, RubyRuns};
use crate::location::{BookPosition, ChapterRange, CharOffset, TextRange};
use crate::search::{words, SearchHit};
use crate::whitespace::PlainMask;

/// The reading of one ruby annotation in a chapter, with the text it sits
/// over.
///
/// The plain text of a chapter ([`Chapter::plain_text`](crate::book::Chapter::plain_text))
/// keeps the base and leaves the reading out, so a reading is found by its
/// position in that text, not in the text itself.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct RubyReading {
    /// The characters of the base text, in the chapter's plain text.
    pub range: ChapterRange,
    /// The text the reading sits over (the characters in `range`).
    pub base: String,
    /// The reading itself, as written in the `rt` element.
    pub reading: String,
}

pub(crate) fn ruby_readings(book: &Book, chapter_index: usize) -> crate::Result<Vec<RubyReading>> {
    crate::book::guard(|| {
        let Some(chapter) = book.chapter(chapter_index) else {
            return Ok(Vec::new());
        };
        let parsed = parse_chapter_to_report(&chapter.shared_xhtml()?, chapter.href());
        Ok(parsed
            .blocks
            .iter()
            .flat_map(Block::inline_ranges)
            .filter_map(|(inline, range)| ruby_reading_of(inline, chapter_index, range))
            .collect())
    })
}

/// ルビの親の字の中の `br` が、親の字のうち本文の字で何字目かと、その要素。
pub(crate) fn break_offsets(
    base: &str,
    plain: &PlainMask,
    runs: &RubyRuns,
) -> Vec<(usize, ElemId)> {
    let mut counted = plain.counted(base);
    let (mut passed, mut at) = (0, 0);
    runs.breaks()
        .iter()
        .map(|&(index, elem)| {
            // `br` は増える順なので、親の字は 1 回だけたどる。
            let before = counted.by_ref().take(index - passed);
            at += before.filter(|&counted| counted).count();
            passed = index;
            (at, elem)
        })
        .collect()
}

/// The reading an inline carries, when it is a ruby with a reading. Both
/// [`ruby_readings`] and [`accessibility_tree`] take readings from here, so
/// they cannot disagree.
pub(crate) fn ruby_reading_of(
    inline: &Inline,
    chapter_index: usize,
    range: TextRange,
) -> Option<RubyReading> {
    let Inline::Ruby {
        base,
        rt,
        plain: mask,
        runs,
        ..
    } = inline
    else {
        return None;
    };
    if rt.is_empty() {
        return None;
    }
    // 親の字の頭と終わりの空白・改行（ソースの字下げ）は、読みの付く字にしない。範囲は平文で
    // 数えるので、平文に数えない改行とタブは先に除く。
    let mut plain = String::new();
    mask.push_plain(base, &mut plain);
    // `br` の字は本文では改行。空白にまとめる前の字ではないので、ここで改行に戻す。
    let breaks = break_offsets(base, mask, runs);
    if !breaks.is_empty() {
        let mut breaks = breaks.iter().map(|b| b.0).peekable();
        plain = plain
            .chars()
            .enumerate()
            .map(|(i, c)| match breaks.next_if_eq(&i) {
                Some(_) => '\n',
                None => c,
            })
            .collect();
    }
    let lead = plain.len() - plain.trim_start_matches(' ').len();
    let base = plain.trim_matches(' ');
    if base.trim_matches([' ', '\n']).is_empty() {
        return None;
    }
    let start = range.start().get() + lead;
    let range = TextRange::new(
        CharOffset::new(start),
        CharOffset::new(start + base.chars().count()),
    );
    Some(RubyReading {
        range: ChapterRange::new(chapter_index, range),
        base: base.to_string(),
        reading: rt.to_string(),
    })
}

// ---------- dictionary ----------

/// The word at a position with the text around it; see
/// [`Book::dictionary_lookup`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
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

/// The text around one search hit; see [`Book::hit_context`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct HitContext {
    /// Text just before the hit (within the context window).
    pub before: String,
    /// The text of the hit.
    pub selected: String,
    /// Text just after the hit (within the context window).
    pub after: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Script {
    Kanji,
    Hiragana,
    Katakana,
    /// Everything else, split by UAX #29.
    Other,
}

fn script_of(c: char) -> Script {
    match c {
        '\u{4e00}'..='\u{9fff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{3ffff}'
        | '々'
        | 'ヶ' => Script::Kanji,
        '\u{3040}'..='\u{309f}' => Script::Hiragana,
        '\u{30a0}'..='\u{30ff}' | '\u{ff66}'..='\u{ff9f}' => Script::Katakana,
        _ => Script::Other,
    }
}

/// The inflection endings after which a kanji word takes no more hiragana.
const ENDINGS: [&str; 14] = [
    "んだ",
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
];

/// The most hiragana after kanji that is searched for an inflection ending:
/// べさせられる is one of the longest.
const MAX_OKURIGANA: usize = 6;

/// The end of the Japanese word that starts at `start`: the run of the same
/// kind of character. Kanji take the hiragana after them up to a common
/// inflection ending (読んだ, 高かった) and none when no ending is near, and a
/// long run of hiragana gives up the particles at its end.
fn japanese_word_end(line: &[char], boundaries: &[bool], start: usize) -> usize {
    let script = script_of(line[start]);
    // A variation selector or another mark stays with the character before it.
    let attached = |end: usize| !boundaries[end] && words::is_attached(line[end]);
    let mut end = start + 1;
    while end < line.len() && (script_of(line[end]) == script || attached(end)) {
        end += 1;
    }
    if script == Script::Kanji {
        let mut at = end;
        let mut hiragana = 0;
        while at < line.len() && hiragana < MAX_OKURIGANA {
            if script_of(line[at]) == Script::Hiragana {
                hiragana += 1;
            } else if !attached(at) {
                break;
            }
            at += 1;
            if ENDINGS
                .iter()
                .any(|ending| ends_with(&line[end..at], ending))
            {
                while at < line.len() && attached(at) {
                    at += 1;
                }
                return at;
            }
        }
    }
    if script == Script::Hiragana && end - start > 6 {
        while end - start > 2
            && matches!(
                line[end - 1],
                'は' | 'が' | 'を' | 'に' | 'へ' | 'と' | 'の' | 'も'
            )
        {
            end -= 1;
        }
    }
    end
}

fn ends_with(text: &[char], ending: &str) -> bool {
    let mut text = text.iter().rev();
    ending.chars().rev().all(|c| text.next() == Some(&c))
}

/// The end of the word of another script that starts at `start`: the next word
/// boundary of UAX #29, and past a hyphen between two letters.
fn other_word_end(line: &[char], boundaries: &[bool], start: usize) -> usize {
    let next = |mut end: usize| {
        while end < line.len() && !boundaries[end] {
            end += 1;
        }
        end
    };
    let mut end = next(start + 1);
    while end + 1 < line.len()
        && line[end] == '-'
        && line[end - 1].is_alphabetic()
        && line[end + 1].is_alphabetic()
        && script_of(line[end + 1]) == Script::Other
    {
        end = next(end + 2);
    }
    end
}

/// The words of one line of text, as ranges of its characters, in order.
/// Spaces and punctuation are in none of them. No morphological analysis is
/// done.
fn words_of(line: &[char]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let boundaries = words::word_boundaries(line);
    let mut start = 0;
    std::iter::from_fn(move || {
        while start < line.len() {
            let end = if script_of(line[start]) == Script::Other {
                other_word_end(line, &boundaries, start)
            } else {
                japanese_word_end(line, &boundaries, start)
            };
            let from = std::mem::replace(&mut start, end);
            if line[from..end].iter().any(|c| c.is_alphanumeric()) {
                return Some((from, end));
            }
        }
        None
    })
}

/// 字の番号 `at`（小さい順）のそれぞれの、バイトの位置と、本文の長さで切った番号。本文を
/// `Vec<char>` に写さずに切り出すためのもので、読むのは最後の番号までになる。
pub(crate) fn char_cuts<const N: usize>(text: &str, at: [usize; N]) -> [(usize, usize); N] {
    debug_assert!(at.windows(2).all(|w| w[0] <= w[1]));
    // 字の先頭のバイト（続きのバイトでない物）を数える。まとまりごとなら 1 字ずつより速い。
    const BLOCK: usize = 128;
    let heads = |byte: &u8| u8::from((*byte as i8) >= -0x40);
    let bytes = text.as_bytes();
    // `index` は `byte` より前にある字の数。
    let (mut byte, mut index) = (0, 0);
    at.map(|target| {
        while let Some(block) = bytes.get(byte..byte + BLOCK) {
            let inside = usize::from(block.iter().map(heads).sum::<u8>());
            if index + inside > target {
                break;
            }
            (byte, index) = (byte + BLOCK, index + inside);
        }
        while let Some(next) = bytes.get(byte) {
            if heads(next) == 1 {
                if index == target {
                    break;
                }
                index += 1;
            }
            byte += 1;
        }
        (byte, index)
    })
}

/// The lines of `text`, each with the offset of its first character and its
/// length in characters.
fn lines_of(text: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let mut next = 0;
    text.split('\n').map(move |line| {
        let (start, len) = (next, line.chars().count());
        next += len + 1;
        (start, len, line)
    })
}

/// The word of `text` that holds the character at `at`, or else the one that
/// holds the character before it (a caret just after a word).
fn word_at(text: &str, at: usize) -> Option<(usize, usize)> {
    let holding = |at: usize| {
        let (start, _, line) = lines_of(text).find(|&(start, len, _)| at < start + len)?;
        let at = at.checked_sub(start)?;
        let line: Vec<char> = line.chars().collect();
        word_in_line(&line, at).map(|(from, to)| (start + from, start + to))
    };
    holding(at).or_else(|| at.checked_sub(1).and_then(holding))
}

/// The word of one line that holds the character at `at`.
fn word_in_line(line: &[char], at: usize) -> Option<(usize, usize)> {
    words_of(line)
        .take_while(|&(from, _)| from <= at)
        .find(|&(_, to)| at < to)
}

/// One line of the text shown once the characters of `hidden` are left out:
/// the line of the last shown character at or before `at`, or of the first
/// shown one when there is none.
struct ShownLine {
    chars: Vec<char>,
    /// Where in the chapter each of `chars` is.
    origin: Vec<usize>,
    /// Where in `chars` that character is. `chars.len()` when it is the break
    /// that ends the line.
    at: usize,
}

/// Reads `text` up to the end of that line, and keeps no more than one line.
fn shown_line(text: &str, hidden: &[TextRange], at: usize) -> ShownLine {
    let mut line = ShownLine {
        chars: Vec::new(),
        origin: Vec::new(),
        at: 0,
    };
    let mut ranges = hidden.iter().peekable();
    // Whether a character was taken, and whether the last one ended the line.
    let (mut found, mut ended) = (false, false);
    for (index, c) in text.chars().enumerate() {
        while ranges.next_if(|range| range.end().get() <= index).is_some() {}
        if ranges
            .peek()
            .is_some_and(|range| index >= range.start().get())
        {
            continue;
        }
        // Up to `at` every shown character takes over from the one before it.
        if index <= at || !found {
            if ended {
                line.chars.clear();
                line.origin.clear();
            }
            line.at = line.chars.len();
            found = true;
            ended = c == '\n';
        } else if ended || c == '\n' {
            break;
        }
        if c != '\n' {
            line.chars.push(c);
            line.origin.push(index);
        }
    }
    line
}

/// [`word_at`] in the text of a chapter as `position` takes it: a position
/// past the end is the last character, and the characters of `hidden` are left
/// out, with what is around them joined. A position in hidden text is the last
/// shown character before it.
pub(crate) fn word_in_chapter(
    book: &Book,
    position: BookPosition,
    hidden: &[TextRange],
) -> crate::Result<Option<ChapterRange>> {
    let Some(plain) = book.cached_text(position.chapter_index, Admit::Evict)? else {
        return Ok(None);
    };
    Ok(word_in_text(&plain, position, hidden))
}

fn word_in_text(plain: &str, position: BookPosition, hidden: &[TextRange]) -> Option<ChapterRange> {
    let len = plain.chars().count();
    let at = position.char_offset.get().min(len.checked_sub(1)?);
    let (start, end) = if hidden.is_empty() {
        word_at(plain, at)?
    } else {
        let line = shown_line(plain, hidden, at);
        let (start, end) = word_in_line(&line.chars, line.at)
            .or_else(|| word_in_line(&line.chars, line.at.checked_sub(1)?))?;
        (line.origin[start], line.origin[end - 1] + 1)
    };
    Some(ChapterRange::new(
        position.chapter_index,
        text_range(start, end),
    ))
}

fn text_range(start: usize, end: usize) -> TextRange {
    TextRange::new(CharOffset::new(start), CharOffset::new(end))
}

impl Book {
    /// The word at `position`, or the word that ends just before it. `None`
    /// when there is neither, or the chapter does not exist. A position past
    /// the end of the chapter is taken as its last character. A book alone
    /// does not know which text a layout hides, so hidden text has its words;
    /// [`BookSession::word_range_at`](crate::BookSession::word_range_at)
    /// leaves it out.
    ///
    /// Words are the ones [`Book::dictionary_lookup`] looks up. Japanese is split where the kind of character changes; kanji
    /// keep the hiragana that follows them up to a common inflection ending,
    /// and none of it when there is no such ending near. No ending more than
    /// six hiragana away is looked for, so a longer inflection leaves the
    /// kanji as one word and the hiragana after them as the next. Chinese is
    /// not split into words: a run of its characters is one word. Other writing is split
    /// at the word boundaries of UAX #29, with hyphenated words kept whole. No
    /// morphological analysis is done. Thai and other writing without spaces
    /// between words is split into groups of characters.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn word_range_at(&self, position: BookPosition) -> crate::Result<Option<ChapterRange>> {
        crate::book::guard(|| word_in_chapter(self, position, &[]))
    }

    /// The words of a chapter in order, split as for
    /// [`word_range_at`](Self::word_range_at). Spaces and punctuation are in
    /// none of them. Empty when the chapter does not exist.
    pub(crate) fn word_ranges(&self, chapter_index: usize) -> crate::Result<Vec<TextRange>> {
        let all = text_range(0, usize::MAX);
        self.words_in(ChapterRange::new(chapter_index, all))
    }

    /// The words of [`Chapter::word_ranges`](crate::book::Chapter::word_ranges) that share a character
    /// with `range`, such as the words of a page. A word that only starts or
    /// ends inside `range` is given whole.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn word_ranges_in(&self, range: ChapterRange) -> crate::Result<Vec<TextRange>> {
        crate::book::guard(|| self.words_in(range))
    }

    /// Expands a caret position to the word there, split as
    /// [`Book::word_range_at`] splits it, and proposes forms to look up, with
    /// up to `context_chars` characters on each side of the word. A position
    /// past the end of the chapter is taken as its last character. `None` when
    /// there is no word there, or the chapter does not exist.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn dictionary_lookup(
        &self,
        position: BookPosition,
        context_chars: usize,
    ) -> crate::Result<Option<DictionaryLookup>> {
        crate::book::guard(|| {
            let (chapter_index, char_offset) = (position.chapter_index, position.char_offset);
            let Some(plain) = self.cached_text(chapter_index, Admit::Evict)? else {
                return Ok(None);
            };
            Ok(lookup_in_text(
                &plain,
                chapter_index,
                char_offset,
                context_chars,
            ))
        })
    }

    /// The text before, at and after one search hit, with up to
    /// `context_chars` characters on each side, read from the book with its
    /// line ends. A result list that is content with the hit's own one-line
    /// [`snippet`](SearchHit::snippet) and
    /// [`snippet_match`](SearchHit::snippet_match) does not need it. `None`
    /// when the chapter does not exist, or the range of the hit ends before it
    /// starts.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn hit_context(
        &self,
        hit: &SearchHit,
        context_chars: usize,
    ) -> crate::Result<Option<HitContext>> {
        crate::book::guard(|| {
            let Some(text) = self.cached_text(hit.range.chapter_index(), Admit::Evict)? else {
                return Ok(None);
            };
            Ok(context_in_text(&text, hit, context_chars))
        })
    }

    fn words_in(&self, range: ChapterRange) -> crate::Result<Vec<TextRange>> {
        let mut ranges = Vec::new();
        let (from, to) = (range.range().start().get(), range.range().end().get());
        if from >= to {
            return Ok(ranges);
        }
        let Some(plain) = self.cached_text(range.chapter_index(), Admit::Evict)? else {
            return Ok(ranges);
        };
        for (start, len, line) in lines_of(&plain) {
            if start >= to {
                break;
            }
            if start + len <= from {
                continue;
            }
            let line: Vec<char> = line.chars().collect();
            ranges.extend(
                words_of(&line)
                    .map(|(first, after)| (start + first, start + after))
                    .skip_while(|&(_, after)| after <= from)
                    .take_while(|&(first, _)| first < to)
                    .map(|(first, after)| text_range(first, after)),
            );
        }
        Ok(ranges)
    }
}

fn lookup_in_text(
    plain: &str,
    chapter_index: usize,
    char_offset: CharOffset,
    context_chars: usize,
) -> Option<DictionaryLookup> {
    let at = char_offset.get().min(plain.chars().count().checked_sub(1)?);
    let (start, end) = word_at(plain, at)?;
    let slice =
        |from: usize, len: usize| -> String { plain.chars().skip(from).take(len).collect() };
    let word = slice(start, end - start);
    let before_start = start.saturating_sub(context_chars);
    Some(DictionaryLookup {
        range: ChapterRange::new(
            chapter_index,
            TextRange::new(CharOffset::new(start), CharOffset::new(end)),
        ),
        lemma_candidates: lemma_candidates(&word),
        word,
        before: slice(before_start, start - before_start),
        after: slice(end, context_chars),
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

fn context_in_text(text: &str, hit: &SearchHit, context_chars: usize) -> Option<HitContext> {
    let range = hit.range.range();
    let (start, end) = (range.start().get(), range.end().get());
    if start > end {
        return None;
    }
    let [(_, start), (_, end)] = char_cuts(text, [start, end]);
    let [before, matched, after, rest] = char_cuts(
        text,
        [
            start.saturating_sub(context_chars),
            start,
            end,
            end.saturating_add(context_chars),
        ],
    )
    .map(|(byte, _)| byte);
    Some(HitContext {
        before: text[before..matched].to_string(),
        selected: text[matched..after].to_string(),
        after: text[after..rest].to_string(),
    })
}

impl<'a> crate::book::Chapter<'a> {
    /// Builds the tree of the chapter from the book alone.
    ///
    /// Style sheets are not read, so elements hidden by CSS are nodes too. Each
    /// call parses the chapter again, so build the tree once for a chapter and
    /// keep it.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read, and when a chapter a link leads into
    /// fails to be read in a way that may succeed if tried again
    /// ([`ErrorKind::Io`](crate::ErrorKind::Io); [`Error::chapter_index`](crate::Error::chapter_index)
    /// gives which). A broken one is named by [`A11yTree::unread`].
    pub fn accessibility_tree(self) -> crate::Result<A11yTree> {
        crate::book::guard(|| tree::chapter_tree(self.book, self.index))
    }
}

impl<'a> crate::book::Chapter<'a> {
    /// The ruby readings of one chapter, in reading order.
    ///
    /// Positions are those of the chapter's plain text, so `range` can be
    /// compared with the offsets of a search hit, a page or a bookmark. A ruby
    /// without a reading is left out, because there is nothing to read in its
    /// place.
    ///
    /// A ruby whose base holds only white space or line breaks (`br`) has no
    /// characters to report a reading over and is left out, even though a layout
    /// draws the reading of a base that is only a `br`.
    ///
    /// ```
    /// use hayate_kumihan::BookBuilder;
    ///
    /// let xhtml = "<html><body><p>本<ruby>気<rt>マジ</rt></ruby>だ。</p></body></html>";
    /// let book = BookBuilder::new().chapter_html("c.xhtml", xhtml).build()?;
    ///
    /// let readings = book.chapter(0).expect("a chapter").ruby_readings()?;
    /// assert_eq!(readings.len(), 1);
    /// assert_eq!(readings[0].base, "気");
    /// assert_eq!(readings[0].reading, "マジ");
    /// let range = readings[0].range.range();
    /// assert_eq!((range.start().get(), range.end().get()), (1, 2));
    /// # Ok::<(), hayate_kumihan::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn ruby_readings(self) -> crate::Result<Vec<RubyReading>> {
        ruby_readings(self.book, self.index)
    }
}

impl<'a> crate::book::Chapter<'a> {
    /// The words of the chapter in order, split as for
    /// [`Book::word_range_at`]. Spaces and punctuation are in none of them.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn word_ranges(self) -> crate::Result<Vec<TextRange>> {
        crate::book::guard(|| self.book.word_ranges(self.index))
    }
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
                xhtml: xhtml.to_string().into(),
                linear: true,
                spine_index: 0,
                idref: None,
                semantic_types: Vec::new(),
                continued: false,
                itemref_id: None,
                marks: Default::default(),
            }],
            ..BookParts::default()
        }
        .into_book()
    }

    #[test]
    fn a_word_beside_hidden_text_is_the_one_of_the_shown_text() {
        let book = book(
            "<html><body><p>alpha beta-gamma delta</p><p>漢字を読む。ひらがなカタカナ</p><p>x</p>\
             <p>one<br/>two three</p><p>終わりの語 last</p></body></html>",
        );
        let plain: Vec<char> = book
            .cached_text(0, Admit::Evict)
            .unwrap()
            .unwrap()
            .chars()
            .collect();
        // 決まった種の擬似乱数で、隠す範囲（改行をまたぐ物を含む）を作る。
        let mut seed = 7u64;
        let mut next = |bound: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % bound
        };
        for round in 0..400 {
            let mut hidden = Vec::new();
            let mut from = next(plain.len());
            while round > 0 && from < plain.len() {
                let to = from + 1 + next(1 + round % 12);
                hidden.push(text_range(from, to.min(plain.len())));
                from = to + 1 + next(20);
            }
            let origin: Vec<usize> = (0..plain.len())
                .filter(|&i| {
                    !hidden
                        .iter()
                        .any(|r| (r.start().get()..r.end().get()).contains(&i))
                })
                .collect();
            let shown: String = origin.iter().map(|&i| plain[i]).collect();
            for at in 0..=plain.len() + 1 {
                let clamped = at.min(plain.len() - 1);
                let near = origin.partition_point(|&i| i <= clamped).saturating_sub(1);
                let expected = word_at(&shown, near)
                    .map(|(start, end)| text_range(origin[start], origin[end - 1] + 1));
                let position = BookPosition::new(0, CharOffset::new(at));
                let found = word_in_chapter(&book, position, &hidden)
                    .unwrap()
                    .map(|r| r.range());
                assert_eq!(found, expected, "{at} {hidden:?}");
            }
        }
    }

    #[test]
    fn accessibility_roles_and_ruby() {
        let book = book(
            "<html><body><h1>見出し</h1><p><ruby>漢字<rt>かんじ</rt></ruby>の本文。</p>\
             <ul><li>項目</li></ul><p><img src=\"a.png\" alt=\"図の説明\"/></p></body></html>",
        );
        let tree = accessibility_tree(&book, 0).expect("chapter 0");
        let heading = tree.root().children().next().expect("heading");
        assert_eq!(heading.role(), A11yRole::Heading);
        assert_eq!(heading.heading_level(), Some(1));
        let ruby = tree.nodes().find(|n| n.role() == A11yRole::Ruby).unwrap();
        assert_eq!((ruby.text(), ruby.reading()), ("漢字", Some("かんじ")));
        assert!(tree.nodes().any(|n| n.role() == A11yRole::ListItem));
        assert!(tree
            .nodes()
            .any(|n| n.role() == A11yRole::Image && n.label() == Some("図の説明")));
    }

    #[test]
    fn an_hr_is_a_separator_node_that_holds_no_text() {
        let book = book("<html><body><p>前</p><hr/><p>後</p></body></html>");
        let tree = accessibility_tree(&book, 0).expect("chapter 0");
        let nodes: Vec<_> = tree.root().children().collect();
        let roles: Vec<A11yRole> = nodes.iter().map(|n| n.role()).collect();
        assert_eq!(
            roles,
            [
                A11yRole::Paragraph,
                A11yRole::Separator,
                A11yRole::Paragraph
            ]
        );
        // 罫線は字を持たない。位置は、その後ろの本文が始まる所にある。
        assert_eq!(nodes[1].text(), "");
        let range = nodes[1].range().range();
        assert_eq!(
            (range.start(), range.end()),
            (CharOffset::new(2), CharOffset::new(2))
        );
        assert_eq!(nodes[2].range().range().start(), CharOffset::new(2));
    }

    #[test]
    fn ruby_readings_point_at_the_base_in_the_plain_text() {
        let book = book(
            "<html><body><p>これは<ruby>漢字<rt>かんじ</rt></ruby>と<ruby>本気<rt>マジ</rt></ruby>。</p>\
             <p><ruby>無<rt></rt></ruby>い。</p><p>終わり<ruby>海<rt>うみ</rt></ruby></p></body></html>",
        );
        let plain = crate::book::chapter_plain_text(&book.chapters[0]);
        let readings = ruby_readings(&book, 0).unwrap();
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
        assert!(ruby_readings(&book, 0).unwrap().is_empty());
        assert!(ruby_readings(&book, 7).unwrap().is_empty());
    }

    #[test]
    fn the_accessibility_tree_and_ruby_readings_agree() {
        let book =
            book("<html><body><p>これは<ruby>漢字<rt>かんじ</rt></ruby>だ。</p></body></html>");
        let ruby = &ruby_readings(&book, 0).unwrap()[0];
        let tree = accessibility_tree(&book, 0).expect("chapter 0");
        let node = tree.nodes().find(|n| n.role() == A11yRole::Ruby).unwrap();
        assert_eq!(node.text(), ruby.base);
        assert_eq!(node.reading(), Some(ruby.reading.as_str()));
        assert_eq!(node.range(), ruby.range);
    }

    #[test]
    fn dictionary_word_and_lemmas() {
        let book = book("<html><body><p>彼は本を読んだ。Running quickly.</p></body></html>");
        let plain = crate::book::chapter_plain_text(&book.chapters[0]);
        let at = plain.chars().position(|c| c == '読').unwrap();
        let lookup = book
            .dictionary_lookup(BookPosition::new(0, CharOffset::new(at)), 4)
            .unwrap()
            .unwrap();
        assert_eq!(lookup.word, "読んだ");
        assert!(lookup.lemma_candidates.contains(&"読む".to_string()));
        let at = plain.chars().position(|c| c == 'R').unwrap();
        let lookup = book
            .dictionary_lookup(BookPosition::new(0, CharOffset::new(at)), 4)
            .unwrap()
            .unwrap();
        assert_eq!(lookup.word, "Running");
        assert!(lookup.lemma_candidates.contains(&"run".to_string()));
    }

    #[test]
    fn char_cuts_give_the_same_pieces_as_a_copy_of_the_characters() {
        // 長いほうは、まとめて数える所の境を、どのバイト数の字もまたぐ。
        let short = "aあ\n𠮷 é b";
        for text in [short.to_string(), short.repeat(30)] {
            let chars: Vec<char> = text.chars().collect();
            for from in 0..chars.len() + 3 {
                for to in from..chars.len() + 3 {
                    let [a, b] = char_cuts(&text, [from, to]);
                    let (from, to) = (from.min(chars.len()), to.min(chars.len()));
                    assert_eq!((a.1, b.1), (from, to));
                    assert_eq!(&text[a.0..b.0], chars[from..to].iter().collect::<String>());
                }
            }
        }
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
            snippet_match: 0..0,
            in_reading: false,
            visibility: crate::HitVisibility::NotChecked,
        };
        let plain = ("いう".to_string(), "えお".to_string());
        let found = book.hit_context(&hit(1, 2), 2).unwrap().unwrap();
        assert_eq!(
            (found.before, found.selected, found.after),
            ("あ".to_string(), plain.0.clone(), plain.1.clone())
        );
        // 足し算があふれる長さでも、パニックせず、章の終わりで切る。
        let found = book
            .hit_context(&hit(1, usize::MAX), usize::MAX)
            .unwrap()
            .unwrap();
        assert_eq!(found.selected, "いうえお");
        assert_eq!(found.after, "");
        let found = book
            .hit_context(&hit(usize::MAX, usize::MAX), usize::MAX)
            .unwrap()
            .unwrap();
        assert_eq!(found.selected, "");
        assert_eq!(found.before, "あいうえお");
        assert!(book.hit_context(&hit(0, 1), 1).unwrap().is_some());
    }

    #[test]
    fn words_are_the_ones_the_lookup_finds() {
        let book = book(
            "<html><body><p>彼は“don't stop”と読んだ。</p>\
             <p>café 3.14 A4 well-known コンピュータ・ワールド ไทย</p></body></html>",
        );
        let text: Vec<char> = crate::book::chapter_plain_text(&book.chapters[0])
            .chars()
            .collect();
        let slice = |range: TextRange| -> String {
            text[range.start().get()..range.end().get()]
                .iter()
                .collect()
        };
        let ranges = book.word_ranges(0).unwrap();
        let words: Vec<String> = ranges.iter().map(|&range| slice(range)).collect();
        assert_eq!(
            words[..11],
            [
                "彼",
                "は",
                "don't",
                "stop",
                "と",
                "読んだ",
                "café",
                "3.14",
                "A4",
                "well-known",
                "コンピュータ・ワールド"
            ]
        );
        for range in &ranges {
            let found = book
                .word_range_at(BookPosition::new(0, range.start()))
                .unwrap()
                .unwrap();
            assert_eq!(found.range(), *range);
        }
        // Every position answers the same word as the lookup, one of the list.
        for at in 0..=text.len() {
            let position = BookPosition::new(0, CharOffset::new(at));
            let found = book
                .word_range_at(position)
                .unwrap()
                .map(|found| found.range());
            let looked = book.dictionary_lookup(position, 0).unwrap();
            assert_eq!(found, looked.map(|looked| looked.range.range()), "{at}");
            if let Some(found) = found {
                assert!(ranges.contains(&found), "{at}: {}", slice(found));
            }
        }
        assert!(book.word_ranges(1).unwrap().is_empty());
        assert_eq!(
            book.word_range_at(BookPosition::new(1, CharOffset::new(0)))
                .unwrap(),
            None
        );
    }

    /// The words of a chapter as strings.
    fn words(xhtml: &str) -> Vec<String> {
        let book = book(xhtml);
        let text: Vec<char> = crate::book::chapter_plain_text(&book.chapters[0])
            .chars()
            .collect();
        book.word_ranges(0)
            .unwrap()
            .iter()
            .map(|range| {
                text[range.start().get()..range.end().get()]
                    .iter()
                    .collect()
            })
            .collect()
    }

    #[test]
    fn kanji_take_hiragana_only_up_to_a_near_ending() {
        for (text, expected) in [
            (
                "彼はとてもうれしかった",
                &["彼", "はとてもうれしかった"][..],
            ),
            ("私が読んだ本", &["私", "が", "読んだ", "本"]),
            ("行かせていただきます", &["行", "かせていただきます"]),
            (
                "高かったら食べさせられる",
                &["高かった", "ら", "食べさせられる"],
            ),
            ("時々、人々", &["時々", "人々"]),
            ("コーヒーﾃﾞｰﾀ", &["コーヒーﾃﾞｰﾀ"]),
            (
                "漢\u{e0100}字のか\u{3099}",
                &["漢\u{e0100}字", "のか\u{3099}"],
            ),
            ("読\u{e0100}んだ", &["読\u{e0100}んだ"]),
            ("春眠不覚暁。处处闻啼鸟。", &["春眠不覚暁", "处处闻啼鸟"]),
        ] {
            assert_eq!(words(&format!("<p>{text}</p>")), expected, "{text}");
        }
    }

    #[test]
    fn hyphens_and_apostrophes_join_only_between_letters() {
        for (text, expected) in [
            ("a- -a", &["a", "a"][..]),
            ("a--b", &["a", "b"]),
            ("a-あ", &["a", "あ"]),
            ("isn’t it", &["isn’t", "it"]),
        ] {
            assert_eq!(words(&format!("<p>{text}</p>")), expected, "{text}");
        }
    }

    #[test]
    fn words_stop_at_lines_cells_and_ruby_readings() {
        let xhtml = "<p>前<br/>後</p><table><tr><td>上</td><td>下</td></tr></table>\
                     <p><ruby>漢字<rt>かんじ</rt></ruby></p>";
        assert_eq!(words(xhtml), ["前", "後", "上", "下", "漢字"]);

        let book = book(xhtml);
        let length = crate::book::chapter_plain_text(&book.chapters[0])
            .chars()
            .count();
        // A position at a line end takes the word before it, and one past the
        // end of the chapter takes the last word.
        for at in [length, length + 100] {
            let found = book
                .word_range_at(BookPosition::new(0, CharOffset::new(at)))
                .unwrap();
            assert_eq!(
                found.map(|found| found.range()),
                book.word_ranges(0).unwrap().last().copied()
            );
        }

        let empty = self::book("<p></p>");
        let first = BookPosition::new(0, CharOffset::new(0));
        assert_eq!(empty.word_range_at(first).unwrap(), None);
        assert_eq!(empty.sentence_range_at(first).unwrap(), None);
        assert!(empty.word_ranges(0).unwrap().is_empty());
    }

    #[test]
    fn words_in_a_range_are_those_that_share_a_character_with_it() {
        let book = book("<p>one two three</p><p>four five</p>");
        let all = book.word_ranges(0).unwrap();
        let length = crate::book::chapter_plain_text(&book.chapters[0])
            .chars()
            .count();
        for from in 0..=length {
            for to in from..=length {
                let range = ChapterRange::new(0, text_range(from, to));
                let shared: Vec<TextRange> = all
                    .iter()
                    .copied()
                    .filter(|word| from < to && word.start().get() < to && word.end().get() > from)
                    .collect();
                assert_eq!(book.word_ranges_in(range).unwrap(), shared, "{from}..{to}");
            }
        }
        let other = ChapterRange::new(1, text_range(0, 1));
        assert!(book.word_ranges_in(other).unwrap().is_empty());
    }

    #[test]
    fn finding_words_takes_time_in_proportion_to_the_chapter() {
        use crate::test_scaling::{assert_not_quadratic, repeat_timed, Stopwatch};

        for (label, unit, n) in [
            ("kana after a kanji", "あ", 100_000),
            ("a long line of letters", "a-", 50_000),
            ("kanji and kana without a line break", "彼はとても", 20_000),
        ] {
            let chapter = |n: usize| book(&format!("<p>漢{}</p>", unit.repeat(n)));
            assert_not_quadratic(&format!("word_ranges: {label}"), n, |n| {
                let book = chapter(n);
                repeat_timed(3, || {
                    let begin = Stopwatch::start();
                    drop(book.word_ranges(0).unwrap());
                    begin.elapsed()
                })
            });
            assert_not_quadratic(&format!("word_range_at: {label}"), n, |n| {
                let book = chapter(n);
                let middle = BookPosition::new(0, CharOffset::new(n / 2));
                repeat_timed(3, || {
                    let begin = Stopwatch::start();
                    std::hint::black_box(book.word_range_at(middle).unwrap());
                    begin.elapsed()
                })
            });
        }
    }
}
