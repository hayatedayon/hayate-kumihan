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
//!
//! The query and the text are both searched in their composed form (NFC), so
//! the result is the same however a letter is written: `é` and `e\u{301}`, `が`
//! and `か\u{3099}`, with its marks in any equivalent order. `e` does not find
//! `é` in either form, unless marks are ignored. A hit covers whole letters,
//! with all their marks. A query of a combining mark alone finds the mark
//! where Unicode has no single character for it and its letter, and does not
//! find a part of a letter that has one. Likewise a letter alone finds a letter
//! with marks that Unicode has no single character for (`q` finds `q̃`, and
//! Arabic, Hebrew and Thai letters are found without their marks), and the hit
//! takes the marks with it.
//!
//! [`SearchOptions::fold_diacritics`] matches a letter with a mark like the
//! letter without it, and [`SearchOptions::whole_words`] keeps only the hits
//! that begin and end at a word boundary.

pub(crate) mod words;

use crate::control::{CancelToken, LayoutControl};
use std::sync::Arc;

use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::{is_nfc_quick, IsNormalized, UnicodeNormalization};

use crate::book::{Book, NonLinear};
use crate::chapter_cache::Admit;
use crate::error::{Error, Result};
use crate::html;
use crate::location::{BookPosition, ChapterRange, CharOffset, TextRange};

/// What a search found.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct SearchResults {
    /// The hits, in reading order.
    pub hits: Vec<SearchHit>,
    /// The chapters that could not be searched, in reading order. They give no
    /// hits, so an empty [`hits`](Self::hits) does not mean the book has no
    /// match unless this is empty too.
    pub unread: Vec<UnreadChapter>,
    /// The search stopped at [`SearchOptions::max_hits`], or at 10,000 hits,
    /// the most that one search gives. There may or may not be more hits, and
    /// `unread` covers only the chapters searched until then.
    ///
    /// To go on, search again with [`SearchOptions::after`] set to the range of
    /// the last hit.
    pub stopped: bool,
}

/// What a search that handed its hits to a function did.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct SearchSummary {
    /// The number of hits handed over.
    pub hits: usize,
    /// The chapters that could not be searched, in reading order.
    pub unread: Vec<UnreadChapter>,
    /// The search stopped at [`SearchOptions::max_hits`], at 10,000 hits (the
    /// most that one search hands over), or because the function returned
    /// `false`. There may or may not be more hits, and `unread` covers only the
    /// chapters searched until then.
    ///
    /// To go on, search again with [`SearchOptions::after`] set to the range of
    /// the last hit.
    pub stopped: bool,
}

/// A chapter that could not be read, so that what a function answers leaves it
/// out.
///
/// Two are equal when they name the same chapter and their errors have the same
/// [`Error::kind`]; the messages and the underlying errors are not compared.
///
/// With the `serde` feature the error is written as its `kind` and its
/// `message`. Act on `kind`; `message` is for people to read, and its words
/// change between versions.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct UnreadChapter {
    /// The chapter's index in the reading order.
    pub chapter_index: usize,
    /// Why it was not read. [`Error::chapter_index`] gives the chapter too.
    /// A message longer than 512 bytes is cut to fit and ends in `…`.
    #[cfg_attr(
        feature = "serde",
        serde(serialize_with = "crate::serde_shapes::error")
    )]
    pub error: Error,
}

impl UnreadChapter {
    /// 章の番号を付け、長い文は切る。
    pub(crate) fn new(chapter_index: usize, error: Error) -> Self {
        Self {
            chapter_index,
            error: error
                .in_chapter(chapter_index)
                .shortened(MAX_UNREAD_MESSAGE_BYTES),
        }
    }
}

impl PartialEq for UnreadChapter {
    fn eq(&self, other: &Self) -> bool {
        self.chapter_index == other.chapter_index && self.error.kind() == other.error.kind()
    }
}

impl Eq for UnreadChapter {}

/// One search hit, positioned by chapter + char offset.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SearchHit {
    /// The characters of the hit, in the chapter's plain text.
    pub range: ChapterRange,
    /// Surrounding plain text (about 20 chars each side), in one line: the
    /// line ends of the plain text (between blocks, at `br`), and any other
    /// control character, are spaces here. A hit longer than 100 chars is cut
    /// there: the snippet then ends with the hit's first 100 chars, while the
    /// hit's range stays whole.
    ///
    /// For a result list this and [`snippet_match`](SearchHit::snippet_match)
    /// are enough. [`Book::hit_context`](crate::book::Book::hit_context) reads
    /// the book again, and gives as much context as you ask for, with its line
    /// ends.
    pub snippet: String,
    /// Where the hit stands in [`snippet`](SearchHit::snippet), in bytes:
    /// `&hit.snippet[hit.snippet_match.clone()]` is the text to set apart. For
    /// a hit cut at 100 chars it runs to the end of the snippet.
    pub snippet_match: std::ops::Range<usize>,
    /// Whether the hit was found through a ruby reading, so the text in its
    /// range need not contain the query. The range is then the whole base,
    /// which may be longer or shorter than the query, and a small kana in the
    /// query may have matched a full-size one in the reading. Always false
    /// unless [`SearchOptions::readings`] is on.
    pub in_reading: bool,
    /// Whether a layout shows the hit. Only
    /// [`BookSession::search`](crate::BookSession::search) and
    /// [`BookSession::search_each`](crate::BookSession::search_each) look at
    /// the styles; the book-only functions give
    /// [`HitVisibility::NotChecked`].
    pub visibility: HitVisibility,
}

/// Whether a layout shows a search hit; see [`SearchHit::visibility`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum HitVisibility {
    /// The styles were not looked at.
    #[default]
    NotChecked,
    /// At least one character of the hit is shown. A hit found through a ruby
    /// reading is judged by its base.
    Visible,
    /// The whole hit is text that is not shown (`display: none`, the `hidden`
    /// attribute, `visibility: hidden` or `content` in place of the element's
    /// own text).
    Hidden,
}

impl SearchHit {
    /// Where the hit starts.
    pub fn position(&self) -> BookPosition {
        self.range.start()
    }
}

/// What to search for and how; see the fields. [`Default::default()`] is a case-sensitive plain-text search of the reading flow.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct SearchOptions {
    /// Default true (historical behaviour).
    pub case_sensitive: bool,
    /// Fold fullwidth ASCII to ASCII, ideographic space to
    /// space, and halfwidth katakana to fullwidth (composing
    /// dakuten/handakuten marks), in both query and text.
    pub normalize_width: bool,
    /// Treat the query as a regular expression.
    ///
    /// The text is searched in its composed form, so write letters composed in
    /// a pattern: `é`, not a class or group followed by a mark, and a Hangul
    /// syllable, not its jamo. A letter typed with its mark is composed like
    /// the text, but code points written as `\u{...}` are taken as written.
    pub regex: bool,
    /// First chapter to search (streaming/resume support).
    pub chapter_start: usize,
    /// Chapter to stop before; `None` searches to the end.
    pub chapter_end: Option<usize>,
    /// Give only the hits after this range, to go on from the last hit of an
    /// earlier search with the same query and options.
    ///
    /// Hits are ordered by chapter, then by where they start, then by where
    /// they end. Only those that come later in this order are given, so a hit
    /// that overlaps the range but starts later is given too. The range need
    /// not be that of a hit, and offsets past the end of the chapter leave
    /// nothing of that chapter. Chapters before the chapter of the range are
    /// not read, so they are not listed as unread again. With
    /// [`chapter_start`](SearchOptions::chapter_start) both apply.
    ///
    /// Going on within a chapter searches the whole chapter again: with `h`
    /// hits in one chapter and `m` hits a call, the chapter is searched about
    /// `h / m` times.
    pub after: Option<ChapterRange>,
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
    /// Match a letter with a mark like the letter without it (`e` finds `é`,
    /// `n` finds `ñ`), and Arabic and Hebrew with or without their vowel marks
    /// and other points. Default false.
    ///
    /// The Japanese voicing marks stay (`か` does not find `が`), and so do the
    /// marks that make Cyrillic `й`, `ў` and `ї` letters of their own.
    ///
    /// Nothing else is folded. Letters that Unicode does not decompose, such
    /// as `ø` and `ł`, only match themselves. `ß` does not match `ss`, and a
    /// ligature such as `ﬁ` does not match its letters. The Arabic tatweel
    /// (U+0640) is a character of the text. Marks of other scripts, such as
    /// Indic vowel signs, are not ignored.
    ///
    /// The marks written in a regular expression are dropped from it too, so
    /// a pattern that looks for marks themselves, such as `\p{M}`, is of no use
    /// with this option.
    pub fold_diacritics: bool,
    /// Keep only hits that begin and end at a word boundary of UAX #29, so
    /// `cat` is not found in `catalog`. Default false.
    ///
    /// Text written without spaces is split as UAX #29 splits it without a
    /// dictionary: every Han character and every hiragana is a word of its
    /// own, so they are found as before, while a run of katakana is one word.
    /// Thai, Lao, Khmer and Burmese are also split at every character (with
    /// its marks). So in Japanese and Chinese text this option leaves most
    /// hits as they are, but it is not the same for the two kana: `カタ` is not
    /// found in `カタカナ`, while `かた` is found in `かたかな`. Readings are checked in the text with readings in place of
    /// their bases. A regular expression finds its match first and the match
    /// is then checked, so a shorter or longer alternative at the same place
    /// is not tried; write `\b` in the pattern to have the engine look for
    /// boundaries itself.
    pub whole_words: bool,
    /// Leave out the hits that would be [`HitVisibility::Hidden`]. Default
    /// false. They do not count towards [`SearchOptions::max_hits`]. Only the
    /// [`BookSession`](crate::BookSession) searches can do this; call those.
    /// [`Book::search`] and [`Book::search_each`] give
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) for it.
    pub skip_hidden: bool,
}

impl SearchOptions {
    /// These options with [`chapter_end`](SearchOptions::chapter_end) set.
    #[must_use]
    pub fn with_chapter_end(mut self, value: impl Into<Option<usize>>) -> Self {
        self.chapter_end = value.into();
        self
    }
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            case_sensitive: true,
            normalize_width: false,
            regex: false,
            chapter_start: 0,
            chapter_end: None,
            after: None,
            max_hits: 0,
            non_linear: NonLinear::OutOfFlow,
            readings: false,
            fold_kana: false,
            fold_diacritics: false,
            whole_words: false,
            skip_hidden: false,
        }
    }
}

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
/// 読めなかった章の知らせに残す文の上限。章の数だけ持つので切る。
const MAX_UNREAD_MESSAGE_BYTES: usize = 512;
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

/// A mark that `fold_diacritics` ignores: the combining diacritical marks of
/// Latin, Greek and Cyrillic, and the points and vowel marks of Hebrew and
/// Arabic. The kana voicing marks are not among them.
fn is_diacritic(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036f}'
            | '\u{0483}'..='\u{0489}'
            | '\u{0591}'..='\u{05bd}'
            | '\u{05bf}'
            | '\u{05c1}'
            | '\u{05c2}'
            | '\u{05c4}'
            | '\u{05c5}'
            | '\u{05c7}'
            | '\u{0610}'..='\u{061a}'
            | '\u{064b}'..='\u{065f}'
            | '\u{0670}'
            | '\u{06d6}'..='\u{06dc}'
            | '\u{06df}'..='\u{06e4}'
            | '\u{06e7}'
            | '\u{06e8}'
            | '\u{06ea}'..='\u{06ed}'
            | '\u{0897}'..='\u{089f}'
            | '\u{08ca}'..='\u{08e1}'
            | '\u{08e3}'..='\u{08ff}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{fb1e}'
            | '\u{fe20}'..='\u{fe2f}'
    )
}

/// Whether a mark written after `base` is ignored. `и` and `у` with a breve
/// are `й` and `ў`, and `і` with a diaeresis is `ї`: letters of their own.
fn drops_mark(base: Option<&char>, mark: char) -> bool {
    base.is_some_and(|&base| {
        base.is_alphabetic()
            && !matches!(
                (base, mark),
                ('и' | 'И' | 'у' | 'У', '\u{0306}') | ('і' | 'І', '\u{0308}')
            )
    })
}

/// Whether composing may change `c` or join it to what precedes it: it is a
/// combining mark, or NFC does not leave it as it is. The long runs of
/// characters that are neither, of which Japanese, Russian and Greek text is
/// made, are told apart without a table, so that such a text is not composed.
fn may_combine(c: char) -> bool {
    c >= '\u{300}'
        && !matches!(
            c,
            '\u{388}'..='\u{482}'
                | '\u{48a}'..='\u{52f}'
                | '\u{3000}'..='\u{3029}'
                | '\u{3030}'..='\u{3098}'
                | '\u{309b}'..='\u{9fff}'
                | '\u{ac00}'..='\u{d7a3}'
                | '\u{ff00}'..='\u{ffef}'
        )
        && (canonical_combining_class(c) != 0
            || !matches!(is_nfc_quick(std::iter::once(c)), IsNormalized::Yes))
}

/// Whether `c` belongs to the letter before it, as far as composing goes: a
/// combining mark, or one of the parts that are written apart and compose with
/// what precedes them, such as Hangul vowels and the second half of some Indic
/// vowel signs.
fn joins_letter(c: char) -> bool {
    may_combine(c)
        && (canonical_combining_class(c) != 0
            || matches!(is_nfc_quick(std::iter::once(c)), IsNormalized::Maybe))
}

/// A stream put into NFC, letter by letter.
struct Composed {
    /// The characters, each with the place in the stream it came from.
    chars: Vec<(char, usize)>,
    /// The places that composing gathered into a character placed before them.
    absorbed: Vec<bool>,
}

/// `input` in NFC, keeping the places. `None` when that changes nothing.
/// `width` also reads halfwidth forms as their fullwidth ones, so that a mark
/// written after a halfwidth kana composes with it.
fn composed(input: &[(char, usize)], width: bool) -> Option<Composed> {
    let mut out: Option<Composed> = None;
    let mut start = 0;
    while start < input.len() {
        let mut end = start + 1;
        while input.get(end).is_some_and(|&(c, _)| joins_letter(c)) {
            end += 1;
        }
        let letter = &input[start..end];
        let first = letter[0].0;
        // A single character is in NFC already unless it has a canonical form
        // of its own.
        let changed = (letter.len() > 1
            || (may_combine(first)
                && matches!(is_nfc_quick(std::iter::once(first)), IsNormalized::No)))
        .then(|| {
            letter
                .iter()
                .enumerate()
                .map(|(i, &(c, _))| {
                    if width && i == 0 {
                        normalize_width_char(c)
                    } else {
                        c
                    }
                })
                .nfc()
                .collect::<Vec<char>>()
        })
        .filter(|nfc| !nfc.iter().copied().eq(letter.iter().map(|&(c, _)| c)));
        if let Some(nfc) = changed {
            let out = out.get_or_insert_with(|| Composed {
                chars: input[..start].to_vec(),
                absorbed: vec![false; input.len()],
            });
            let place = letter[0].1;
            out.chars.extend(nfc.into_iter().map(|c| (c, place)));
            out.absorbed[start + 1..end].fill(true);
        } else if let Some(out) = &mut out {
            out.chars.extend_from_slice(letter);
        }
        start = end;
    }
    out
}

/// A precomposed letter without its marks.
fn without_diacritics(c: char) -> char {
    if c.is_ascii() {
        return c;
    }
    let mut parts = std::iter::once(c).nfd();
    let Some(base) = parts.next() else {
        return c;
    };
    let mut marks = 0;
    let only_marks = parts.all(|mark| {
        marks += 1;
        is_diacritic(mark) && drops_mark(Some(&base), mark)
    });
    if marks > 0 && only_marks {
        base
    } else {
        c
    }
}

/// A regular expression with its letters folded as the text is. Kana and
/// precomposed letters are never regex syntax, so this can be done on the
/// pattern as text.
#[cfg(feature = "regex")]
fn fold_pattern(pattern: &str, options: &SearchOptions) -> String {
    let mut folded: Vec<char> = Vec::with_capacity(pattern.len());
    for c in pattern.chars() {
        let mut c = c;
        if options.fold_diacritics {
            if is_diacritic(c) && drops_mark(folded.last(), c) {
                continue;
            }
            c = without_diacritics(c);
        }
        if options.fold_kana {
            c = hiragana_to_katakana(c);
        }
        folded.push(c);
    }
    folded.into_iter().collect()
}

/// A stretch of places that all pass a test, kept from one hit to the next: the
/// hits of a letter with very many marks would otherwise each walk all of them.
#[derive(Default)]
struct Run {
    /// The stretch walked last: its first and last place. `None` before the
    /// first walk.
    walked: Option<(usize, usize)>,
}

impl Run {
    /// The first place from `at` that fails `passes`; `len` when none does.
    fn end(&mut self, at: usize, len: usize, passes: impl Fn(usize) -> bool) -> usize {
        match self.walked {
            Some((from, to)) if (from..=to).contains(&at) => to,
            _ => {
                let mut to = at;
                while to < len && passes(to) {
                    count_step();
                    to += 1;
                }
                self.walked = Some((at, to));
                to
            }
        }
    }

    /// The last place up to `at` that fails `passes`, or 0.
    fn start(&mut self, at: usize, passes: impl Fn(usize) -> bool) -> usize {
        if let Some((from, to)) = self.walked {
            if (from..=to).contains(&at) {
                return from;
            }
        }
        let mut i = at;
        while i > 0 && passes(i) {
            if let Some((from, _)) = self.walked.filter(|&(_, to)| to == i) {
                // What is left has been walked.
                i = from;
                break;
            }
            count_step();
            i -= 1;
        }
        self.walked = Some((i, at));
        i
    }
}

/// The walks of [`matched_range`] over one stream.
#[derive(Default)]
struct Walks {
    head: Run,
    absorbed: Run,
    ignored: Run,
    format: Run,
    tail: Run,
}

#[cfg(test)]
thread_local! {
    /// The places walked over to find the ranges of hits.
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_step() {
    #[cfg(test)]
    STEPS.with(|steps| steps.set(steps.get() + 1));
}

/// The places of `input` that a match of `start..end` in its normalized form
/// stands for, or `None` when the options refuse the match. `absorbed` marks
/// the places that composing gathered into an earlier one; it is empty when
/// composing changed nothing.
fn matched_range(
    input: &[(char, usize)],
    map: &[usize],
    absorbed: &[bool],
    boundaries: Option<&[bool]>,
    options: &SearchOptions,
    (start, end): (usize, usize),
    walks: &mut Walks,
) -> Option<(usize, usize)> {
    let len = input.len();
    let mut after = walks
        .absorbed
        .end(map[end - 1] + 1, absorbed.len(), |i| absorbed[i]);
    // A match that begins at a mark takes the whole letter.
    let first = walks.head.start(map[start], |i| joins_letter(input[i].0));
    // Words are judged after the marks that the options ignore or compose.
    let ignored = |c: char| {
        (options.fold_diacritics && is_diacritic(c))
            || (options.normalize_width && matches!(c, 'ﾞ' | 'ﾟ'))
    };
    if let Some(boundaries) = boundaries {
        let next = walks.ignored.end(after, len, |i| ignored(input[i].0));
        let next = walks
            .format
            .end(next, len, |i| words::is_format(input[i].0));
        if !(boundaries[first] && boundaries[next]) {
            return None;
        }
    }
    // The marks of the last letter belong to the hit, so that its range does
    // not cut a letter in two.
    after = walks.tail.end(after, len, |i| {
        ignored(input[i].0) || joins_letter(input[i].0)
    });
    Some((first, after))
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
        .filter_map(|(inline, range)| crate::assist::ruby_reading_of(inline, 0, range))
        .filter_map(|ruby| {
            let reading = html::shown_text_of(&ruby.reading);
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
                (ruby.range.range(), reading)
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
        let (start, end) = (range.start().get(), range.end().get());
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
    // The loop is compiled twice, so that a search that does not ignore marks
    // pays nothing for them.
    if options.fold_diacritics {
        normalize_chars::<true>(input, options, collapse_whitespace)
    } else {
        normalize_chars::<false>(input, options, collapse_whitespace)
    }
}

fn normalize_chars<const FOLD_DIACRITICS: bool>(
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
        let c = if FOLD_DIACRITICS {
            if is_diacritic(c) && drops_mark(out.last(), c) {
                continue;
            }
            without_diacritics(c)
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
    let mut snippet = String::new();
    let (mut match_start, mut match_end) = (0, 0);
    for (at, &c) in (snip_lo..).zip(&plain[snip_lo..snip_hi]) {
        if at == orig_start {
            match_start = snippet.len();
        }
        snippet.push(if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            ' '
        } else {
            c
        });
        if at < orig_end {
            match_end = snippet.len();
        }
    }
    // 幅の無い当たりが本文の終わりにあると、上の繰り返しはその位置を通らない。
    if orig_start >= snip_hi {
        match_start = snippet.len();
    }
    SearchHit {
        range: ChapterRange::new(
            chapter_index,
            TextRange::new(CharOffset::new(orig_start), CharOffset::new(orig_end)),
        ),
        snippet,
        snippet_match: match_start..match_end,
        in_reading,
        visibility: HitVisibility::NotChecked,
    }
}

/// `[start, end)` の字が全部 `ranges` の中にあるか。`ranges` は前から順で、隣り合いはつないである。
fn is_covered(ranges: &[TextRange], start: usize, end: usize) -> bool {
    let after = ranges.partition_point(|range| range.start().get() <= start);
    after > 0 && end <= ranges[after - 1].end().get()
}

impl Book {
    /// Search the book for `query` and collect the hits, in reading order. Use [`Book::search_each`] to stream them.
    ///
    /// A regular expression that does not compile is an
    /// [`ErrorKind::InvalidRegex`](crate::ErrorKind::InvalidRegex); a query that is
    /// too long, or an option this function cannot follow, is an
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput).
    ///
    /// A chapter that cannot be read gives no hits and is listed in
    /// [`SearchResults::unread`]; the other chapters are searched. `Err` is for
    /// what keeps the whole search from running.
    pub fn search(&self, query: &str, options: &SearchOptions) -> Result<SearchResults> {
        crate::book::guard(|| collect_hits(|on_hit| self.search_each(query, options, on_hit)))
    }

    /// Streaming search: each hit is handed to `on_hit` as soon as
    /// it is found, chapter by chapter, so hosts can show results
    /// incrementally or stop early. Return `false` from `on_hit`
    /// to stop. Combine with `chapter_start`/`chapter_end`/`after`/`max_hits` in
    /// [`SearchOptions`] to page through a large book.
    ///
    /// A chapter that cannot be read is listed in [`SearchSummary::unread`] and the
    /// other chapters are searched. A chapter may fail after some of its hits were
    /// handed over: those hits are good, are counted in [`SearchSummary::hits`],
    /// and the chapter is listed as unread all the same. A panic of `on_hit`
    /// reaches the caller as it is.
    pub fn search_each(
        &self,
        query: &str,
        options: &SearchOptions,
        on_hit: &mut dyn FnMut(SearchHit) -> bool,
    ) -> Result<SearchSummary> {
        if options.skip_hidden {
            return Err(Error::invalid_input(
                "skip_hidden needs the styles: search with BookSession::search",
            ));
        }
        search_each_hidden(
            self,
            query,
            options,
            None,
            on_hit,
            &mut LayoutControl::new(),
        )
    }

    /// [`Book::search`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter and after each hit, so the chapter being read
    /// is finished first.
    ///
    /// # Errors
    ///
    /// Those of [`Book::search`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled); the hits found
    /// before are not returned.
    pub fn search_with(
        &self,
        query: &str,
        options: &SearchOptions,
        cancel: &CancelToken,
    ) -> Result<SearchResults> {
        crate::book::guard(|| {
            collect_hits(|on_hit| self.search_each_with(query, options, on_hit, cancel))
        })
    }

    /// [`Book::search_each`] that stops when `cancel` is cancelled, which
    /// `on_hit` may do. It looks at the token before each chapter and after
    /// each hit.
    ///
    /// Stopping by returning `false` from `on_hit` gives `Ok` with
    /// [`SearchSummary::stopped`] set. Cancelling gives `Err`, also when
    /// `on_hit` cancels and returns `false`; the hits already handed over stay
    /// good.
    ///
    /// # Errors
    ///
    /// Those of [`Book::search_each`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn search_each_with(
        &self,
        query: &str,
        options: &SearchOptions,
        on_hit: &mut dyn FnMut(SearchHit) -> bool,
        cancel: &CancelToken,
    ) -> Result<SearchSummary> {
        if options.skip_hidden {
            return Err(Error::invalid_input(
                "skip_hidden needs the styles: search with BookSession::search",
            ));
        }
        search_each_hidden(
            self,
            query,
            options,
            None,
            on_hit,
            &mut LayoutControl::from(cancel),
        )
    }
}

/// `each` が渡す当たりを集める。読めなかった章の当たりは、渡った分も除く。
pub(crate) fn collect_hits(
    each: impl FnOnce(&mut dyn FnMut(SearchHit) -> bool) -> Result<SearchSummary>,
) -> Result<SearchResults> {
    let mut hits: Vec<SearchHit> = Vec::new();
    let summary = each(&mut |hit| {
        hits.push(hit);
        true
    })?;
    // `unread` は章の番号の順。
    hits.retain(|hit| {
        summary
            .unread
            .binary_search_by_key(&hit.range.chapter_index(), |unread| unread.chapter_index)
            .is_err()
    });
    Ok(SearchResults {
        hits,
        unread: summary.unread,
        stopped: summary.stopped,
    })
}

/// [`Book::search_each`] と同じ。`hidden_of` があれば、当たりのある章の番号を渡し、返った範囲の字
/// だけの当たりを隠れたものとする（`skip_hidden` なら渡さない）。無ければ調べない。
pub(crate) fn search_each_hidden(
    book: &Book,
    query: &str,
    options: &SearchOptions,
    hidden_of: Option<&mut dyn FnMut(usize) -> Result<Arc<Vec<TextRange>>>>,
    on_hit: &mut dyn FnMut(SearchHit) -> bool,
    control: &mut LayoutControl<'_>,
) -> Result<SearchSummary> {
    // ライブラリの側の panic は `Err` にし、`on_hit` の panic はそのまま呼ぶ側へ返す。
    let mut host_panic = None;
    let token = control.token().cloned();
    let result = crate::book::guard(|| {
        control.check()?;
        search_chapters(book, query, options, hidden_of, control, &mut |hit| {
            let more = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| on_hit(hit)))
                .unwrap_or_else(|payload| {
                    host_panic = Some(payload);
                    false
                });
            // `on_hit` が取り消したら、次の当たりを渡さない。
            more && !token.as_ref().is_some_and(CancelToken::is_cancelled)
        })
    });
    if let Some(payload) = host_panic {
        std::panic::resume_unwind(payload);
    }
    control.check()?;
    result
}

fn search_chapters(
    book: &Book,
    query: &str,
    options: &SearchOptions,
    mut hidden_of: Option<&mut dyn FnMut(usize) -> Result<Arc<Vec<TextRange>>>>,
    control: &mut LayoutControl<'_>,
    on_hit: &mut dyn FnMut(SearchHit) -> bool,
) -> Result<SearchSummary> {
    #[cfg(test)]
    crate::book::fault::check("query");
    let query_chars = query.chars().count();
    if options.regex {
        if query_chars > MAX_REGEX_QUERY_CHARS {
            return Err(Error::invalid_input("search query too long"));
        }
        if query.trim().is_empty() {
            return Ok(SearchSummary::default());
        }
    } else if query_chars > MAX_PLAIN_QUERY_CHARS * 4 {
        // Raw cap before normalization; the normalized cap is
        // checked below. (Whitespace-heavy queries shrink.)
        return Err(Error::invalid_input("search query too long"));
    }

    // The query is searched in its composed form, as the text is.
    let query_chars: Vec<(char, usize)> = query.chars().enumerate().map(|(i, c)| (c, i)).collect();
    let composed_query =
        composed(&query_chars, options.normalize_width).map(|composed| composed.chars);
    let query_chars = composed_query.unwrap_or(query_chars);

    #[cfg(feature = "regex")]
    let compiled = if options.regex {
        let pattern: String = query_chars.iter().map(|&(c, _)| c).collect();
        Some(
            regex::RegexBuilder::new(&fold_pattern(&pattern, options))
                .case_insensitive(!options.case_sensitive)
                .size_limit(1 << 20)
                .dfa_size_limit(1 << 20)
                .build()
                .map_err(Error::regex)?,
        )
    } else {
        None
    };
    // Without the `regex` feature a regular-expression search is refused, so the
    // caller learns the feature is off instead of getting no hits.
    #[cfg(not(feature = "regex"))]
    if options.regex {
        return Err(Error::regex_off());
    }
    #[cfg(not(feature = "regex"))]
    let compiled: Option<NoRegex> = None;

    let plain_query: Vec<char> = if options.regex {
        Vec::new()
    } else {
        let (mut q, _) = normalize_stream(&query_chars, options, true);
        if q.last() == Some(&' ') {
            q.pop();
        }
        q
    };
    if plain_query.len() > MAX_PLAIN_QUERY_CHARS {
        return Err(Error::invalid_input("search query too long"));
    }
    if !options.regex && plain_query.is_empty() {
        return Ok(SearchSummary::default());
    }

    let cap = if options.max_hits == 0 {
        MAX_SEARCH_HITS
    } else {
        options.max_hits.min(MAX_SEARCH_HITS)
    };
    let mut delivered = 0usize;
    let mut unread = Vec::new();
    let mut stopped = false;
    let chapter_end = options
        .chapter_end
        .unwrap_or(book.chapters.len())
        .min(book.chapters.len());
    let first_chapter = options.after.map_or(options.chapter_start, |after| {
        options.chapter_start.max(after.chapter_index())
    });
    // Auxiliary (linear="no") chapters are not part of the main text search
    // unless the caller puts them in flow.
    let searched = |ci: usize, linear: bool| {
        ci >= first_chapter && ci < chapter_end && options.non_linear.includes_linear(linear)
    };
    let total = book
        .chapters
        .iter()
        .enumerate()
        .filter(|&(ci, chapter)| searched(ci, chapter.linear))
        .count();
    let mut done = 0;
    for (ci, chapter) in book.chapters.iter().enumerate() {
        control.check()?;
        if !searched(ci, chapter.linear) {
            continue;
        }
        let mut hidden_failed = None;
        let more = crate::book::guard(|| {
            let Some(handle) = book.chapter(ci) else {
                return Ok(true);
            };
            // 読めなければ、ここで章の失敗にする。
            let xhtml = handle.shared_xhtml()?;
            let (plain, readings) = if options.readings {
                let (plain, blocks) = html::plain_text_and_blocks(&xhtml, handle.href());
                (
                    plain.chars().collect::<Vec<char>>(),
                    searchable_readings(&blocks),
                )
            } else {
                // 本の全部の章をなめるので、空きがあるときだけ覚える。
                let text = book.cached_text(ci, Admit::IfRoom)?.unwrap_or_default();
                (text.chars().collect::<Vec<char>>(), Vec::new())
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
            // 隠れた字の範囲は、当たりのある章だけで求める。
            let mut ranges: Option<Arc<Vec<TextRange>>> = None;
            // この章の中で、ここより後の当たりだけを渡す。当たりは始まり、終わりの順に来る。
            let after = options
                .after
                .filter(|after| after.chapter_index() == ci)
                .map(|after| (after.range().start().get(), after.range().end().get()));
            let mut deliver = |start: usize, end: usize, in_reading: bool| {
                if after.is_some_and(|after| (start, end) <= after) {
                    return true;
                }
                let visibility = match hidden_of.as_mut() {
                    None => HitVisibility::NotChecked,
                    Some(hidden_of) => {
                        if ranges.is_none() {
                            match hidden_of(ci) {
                                Ok(found) => ranges = Some(found),
                                Err(error) => {
                                    hidden_failed = Some(error);
                                    return false;
                                }
                            }
                        }
                        if ranges
                            .as_ref()
                            .is_some_and(|ranges| is_covered(ranges, start, end))
                        {
                            HitVisibility::Hidden
                        } else {
                            HitVisibility::Visible
                        }
                    }
                };
                if visibility == HitVisibility::Hidden && options.skip_hidden {
                    return true;
                }
                #[cfg(test)]
                crate::book::fault::check("hit");
                let mut hit = make_hit(ci, &plain, start, end, in_reading);
                hit.visibility = visibility;
                let more = on_hit(hit);
                delivered += 1;
                more && delivered < cap
            };

            // The buffers of the search of the text itself are freed before the
            // text with readings is built.
            let mut text_hits: Vec<(usize, usize)> = Vec::new();
            {
                // Whether composing may have anything to do is noted on the way.
                let mut marks = false;
                let input: Vec<(char, usize)> = plain
                    .iter()
                    .enumerate()
                    .map(|(i, &c)| {
                        marks |= may_combine(c);
                        (c, i)
                    })
                    .collect();
                let composed_text = marks
                    .then(|| composed(&input, options.normalize_width))
                    .flatten();
                let (stream, absorbed) = match &composed_text {
                    Some(composed) => (&composed.chars, &composed.absorbed[..]),
                    None => (&input, &[][..]),
                };
                let (norm, map) = normalize_stream(stream, &text_options, true);
                let in_text = |start: usize| norm[start..start + q.len()] == q[..];
                let boundaries = options.whole_words.then(|| words::word_boundaries(&plain));
                // Two matches within one letter give the same hit once.
                let mut reached = 0;
                let mut walks = Walks::default();
                let mut text_range = |start: usize, end: usize| {
                    if map[end - 1] < reached {
                        return None;
                    }
                    let range = matched_range(
                        &input,
                        &map,
                        absorbed,
                        boundaries.as_deref(),
                        options,
                        (start, end),
                        &mut walks,
                    )
                    .filter(|range| range.1 > reached)?;
                    reached = range.1;
                    Some(range)
                };
                if readings.is_empty() {
                    let more = for_each_match(
                        &norm,
                        compiled.as_ref(),
                        q.len(),
                        in_text,
                        &mut |start, end| match text_range(start, end) {
                            Some((start, end)) => deliver(start, end, false),
                            None => true,
                        },
                    );
                    if !more {
                        return Ok(false);
                    }
                    return Ok(true);
                }
                for_each_match(
                    &norm,
                    compiled.as_ref(),
                    q.len(),
                    in_text,
                    &mut |start, end| {
                        text_hits.extend(text_range(start, end));
                        true
                    },
                );
            }

            let (input, spans) = with_readings(&plain, &readings);
            let composed_text = composed(&input, options.normalize_width);
            let (stream, absorbed) = match &composed_text {
                Some(composed) => (&composed.chars, &composed.absorbed[..]),
                None => (&input, &[][..]),
            };
            let (norm, map) = normalize_stream(stream, &text_options, true);
            let boundaries = options.whole_words.then(|| {
                let chars: Vec<char> = input.iter().map(|&(c, _)| c).collect();
                words::word_boundaries(&chars)
            });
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
            let mut reached = 0;
            let mut walks = Walks::default();
            for_each_match(
                &norm,
                compiled.as_ref(),
                q.len(),
                in_reading,
                &mut |start, end| {
                    // Matches that touch no reading are the text matches again.
                    if !(start..end).any(from_reading) || map[end - 1] < reached {
                        return true;
                    }
                    let matched = matched_range(
                        &input,
                        &map,
                        absorbed,
                        boundaries.as_deref(),
                        options,
                        (start, end),
                        &mut walks,
                    );
                    if let Some((first, after)) = matched {
                        reached = after;
                        let range = (spans[first].start as usize, spans[after - 1].end as usize);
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
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        });
        let more = match hidden_failed {
            Some(error) => Err(error),
            None => more,
        };
        match more {
            Ok(true) => {}
            Ok(false) => {
                stopped = true;
                break;
            }
            Err(error) => unread.push(UnreadChapter::new(ci, error)),
        }
        done += 1;
        control.report(done, total, ci);
    }
    Ok(SearchSummary {
        hits: delivered,
        unread,
        stopped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let hits = book.search(query, options).unwrap().hits;
        hits.iter()
            .map(|hit| {
                let plain = html::chapter_plain_text(&book.chapters[hit.position().chapter_index]);
                let text = plain
                    .chars()
                    .skip(hit.position().char_offset.get())
                    .take(hit.range.len())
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

    /// (章, 始まり, 終わり, 読みの当たりか)。
    type Place = (usize, usize, usize, bool);

    fn place(hit: &SearchHit) -> Place {
        let range = hit.range.range();
        let (start, end) = (range.start().get(), range.end().get());
        (hit.range.chapter_index(), start, end, hit.in_reading)
    }

    fn unsplit(book: &Book, query: &str, options: &SearchOptions) -> Vec<Place> {
        let results = book.search(query, options).unwrap();
        results.hits.iter().map(place).collect()
    }

    /// `max_hits` 件ずつ、前の最後の当たりの後から探し直して、全部を集める。
    fn paged(book: &Book, query: &str, options: &SearchOptions, max_hits: usize) -> Vec<Place> {
        let mut options = SearchOptions {
            max_hits,
            ..options.clone()
        };
        let mut found = Vec::new();
        loop {
            let results = book.search(query, &options).unwrap();
            found.extend(results.hits.iter().map(place));
            if !results.stopped {
                return found;
            }
            options.after = Some(results.hits.last().unwrap().range);
        }
    }

    /// 始まりが同じで終わりの違う当たりは、間で区切っても後の 1 つが抜けない。
    #[test]
    #[cfg(feature = "regex")]
    fn two_hits_that_start_at_one_place_are_both_kept_when_the_search_goes_on() {
        // 印から始まる当たりは、字の頭まで広がる。
        let marks = book("<p>a\u{308}\u{308}x</p>");
        let regex = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let both = vec![(0, 0, 3, false), (0, 0, 4, false)];
        assert_eq!(unsplit(&marks, "\u{e4}|\u{308}x", &regex), both);
        assert_eq!(paged(&marks, "\u{e4}|\u{308}x", &regex, 1), both);
        // 読みの当たりは、親字 1 つの中と、2 つにまたがる所とで、同じ所から始まる。
        let ruby = book("<p><ruby>鳥<rt>ああ</rt></ruby><ruby>花<rt>あ</rt></ruby></p>");
        let both = vec![(0, 0, 1, true), (0, 0, 2, true)];
        assert_eq!(unsplit(&ruby, "ああ", &readings_on()), both);
        assert_eq!(paged(&ruby, "ああ", &readings_on(), 1), both);
    }

    /// 本文の当たりと読みの当たりが混じっても、1 件ずつ続けた物は一度に探した物と同じで、
    /// 順は始まり、終わりの順。
    #[test]
    fn going_on_one_hit_at_a_time_gives_the_hits_of_one_search() {
        let book = book(concat!(
            "<p>ああ<ruby>鳥<rt>ああ</rt></ruby>あ<ruby>花<rt>あ</rt></ruby>ああ</p>",
            "<p><ruby>朝<rt>あ</rt></ruby><ruby>日<rt>あ</rt></ruby>あ\u{3099}ああ",
            "<ruby>ああ<rt>ああああ</rt></ruby>ｶﾞｶﾞ ga GA İİ</p>",
        ));
        let mut loose = readings_on();
        loose.normalize_width = true;
        loose.case_sensitive = false;
        loose.fold_diacritics = true;
        let mut queries = vec![("あ", readings_on()), ("ああ", readings_on())];
        queries.extend([("ああ", loose.clone()), ("ガ", loose.clone()), ("i", loose)]);
        #[cfg(feature = "regex")]
        {
            let mut regex = readings_on();
            regex.regex = true;
            queries.push(("あ+|.あ", regex));
        }
        for (query, options) in queries {
            let all = unsplit(&book, query, &options);
            let mut ordered = all.clone();
            ordered.sort_by_key(|&(chapter, start, end, _)| (chapter, start, end));
            ordered.dedup_by_key(|&mut (chapter, start, end, _)| (chapter, start, end));
            assert_eq!(all, ordered, "{query}");
            assert_eq!(paged(&book, query, &options, 1), all, "{query}");
        }
    }

    /// 1 章の当たりが 1 回の上限を超えても、続けて全部を取れる。
    #[test]
    fn more_hits_of_one_chapter_than_one_search_gives_are_all_reached() {
        const COUNT: usize = 12_000;
        let every = |step: usize, start: usize, len: usize, reading: bool| -> Vec<Place> {
            (0..COUNT)
                .map(|i| (0, i * step + start, i * step + start + len, reading))
                .collect()
        };
        let check = |body: String, query: &str, options: &SearchOptions, expected: Vec<Place>| {
            let book = book(&format!("<p>{body}</p>"));
            for max_hits in [0, 4999] {
                assert_eq!(paged(&book, query, options, max_hits), expected, "{query}");
            }
        };
        let plain = SearchOptions::default();
        check("鳥。".repeat(COUNT), "鳥", &plain, every(2, 0, 1, false));
        let words = SearchOptions {
            whole_words: true,
            ..SearchOptions::default()
        };
        check(
            "cat cats ".repeat(COUNT),
            "cat",
            &words,
            every(9, 0, 3, false),
        );
        #[cfg(feature = "regex")]
        {
            let regex = SearchOptions {
                regex: true,
                ..SearchOptions::default()
            };
            check("鳥。".repeat(COUNT), "鳥.", &regex, every(2, 0, 2, false));
        }
        // 読みの当たりと本文の当たりが交互に来る。
        let body = "<ruby>鳥<rt>とり</rt></ruby>とり。".repeat(COUNT / 2);
        let expected = (0..COUNT / 2)
            .flat_map(|i| {
                [
                    (0, 4 * i, 4 * i + 1, true),
                    (0, 4 * i + 1, 4 * i + 3, false),
                ]
            })
            .collect();
        check(body, "とり", &readings_on(), expected);
    }

    /// `after` は章の始まりの指定と合わせて効き、前の章は読まない。
    #[test]
    fn going_on_skips_the_earlier_chapters_and_the_ends_of_chapters() {
        use crate::book::read_fault::{arm, Part};
        let book = crate::BookBuilder::new()
            .chapter_html("fault-after.xhtml", "<html><body><p>鳥</p></body></html>")
            .chapter_html("b.xhtml", "<html><body><p>鳥と鳥</p></body></html>")
            .chapter_html("c.xhtml", "<html><body><p>鳥</p></body></html>")
            .build()
            .unwrap();
        let _armed = arm("fault-after.xhtml", Part::Xhtml, crate::ErrorKind::Io);
        let after = |chapter, start, end| SearchOptions {
            after: Some(ChapterRange::new(
                chapter,
                TextRange::new(CharOffset::new(start), CharOffset::new(end)),
            )),
            ..SearchOptions::default()
        };
        let results = book.search("鳥", &after(1, 0, 1)).unwrap();
        assert!(results.unread.is_empty());
        let places: Vec<Place> = results.hits.iter().map(place).collect();
        assert_eq!(places, [(1, 2, 3, false), (2, 0, 1, false)]);
        assert_eq!(unsplit(&book, "鳥", &after(1, 99, 99)), [(2, 0, 1, false)]);
        assert_eq!(unsplit(&book, "鳥", &after(9, 0, 0)), []);
        let later = SearchOptions {
            chapter_start: 2,
            ..after(1, 0, 0)
        };
        assert_eq!(unsplit(&book, "鳥", &later), [(2, 0, 1, false)]);
    }

    /// 抜き出しは 1 行で、当たった字の範囲を持つ。
    #[test]
    fn a_snippet_is_one_line_and_says_where_the_hit_is() {
        let book = Book::from_html("<p>朝の鳥。</p><p>夕の鳥。</p>", "c.xhtml").unwrap();
        let hits = book.search("鳥", &SearchOptions::default()).unwrap().hits;
        let marked: Vec<_> = hits
            .iter()
            .map(|hit| {
                assert!(
                    !hit.snippet.contains(['\n', '\r', '\t']),
                    "{:?}",
                    hit.snippet
                );
                (
                    hit.snippet_match.start,
                    &hit.snippet[hit.snippet_match.clone()],
                )
            })
            .collect();
        assert_eq!(marked, [(6, "鳥"), (19, "鳥")]);
        assert_eq!(hits[0].snippet, "朝の鳥。 夕の鳥。");

        // 100 字で切った当たりの範囲は、抜き出しの終わりまで。
        let long = Book::from_html(&format!("<p>前{}後</p>", "a".repeat(150)), "c.xhtml").unwrap();
        let hits = long
            .search(&"a".repeat(150), &SearchOptions::default())
            .unwrap()
            .hits;
        assert_eq!(hits[0].snippet_match, 3..hits[0].snippet.len());
        assert_eq!(hits[0].snippet.len(), 3 + 100);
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
        let hit = &book.search("かんじ", &on).unwrap().hits[0];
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
        let delivered = book
            .search_each("うみ", &readings_on(), &mut |_| {
                seen += 1;
                false
            })
            .unwrap();
        assert_eq!((delivered.hits, seen), (1, 1));
    }

    #[test]
    fn an_empty_hit_at_the_end_of_the_text_sets_nothing_apart() {
        let plain: Vec<char> = "朝の鳥".chars().collect();
        let hit = make_hit(0, &plain, 3, 3, true);
        assert_eq!(hit.snippet_match, hit.snippet.len()..hit.snippet.len());
    }

    #[test]
    fn control_characters_do_not_break_a_snippet_into_lines() {
        let plain: Vec<char> = "a\u{2028}b\u{2029}c\u{85}d\u{b}e\u{c}鳥".chars().collect();
        let hit = make_hit(0, &plain, plain.len() - 1, plain.len(), false);
        assert_eq!(hit.snippet, "a b c d e 鳥");
        assert_eq!(&hit.snippet[hit.snippet_match.clone()], "鳥");
    }

    #[test]
    fn a_long_hit_does_not_make_a_long_snippet() {
        let base = "字".repeat(5_000);
        let body = format!("<ruby>{base}<rt>a</rt></ruby>aaaaaaaaaa").repeat(4);
        let book = book(&format!("<p>{body}</p>"));
        let hits = book.search("aaaaaaaaaa", &readings_on()).unwrap().hits;
        assert!(hits
            .iter()
            .any(|hit| hit.in_reading && hit.range.len() > 5_000));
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
            let without = book.search(query, &SearchOptions::default()).unwrap().hits;
            let with: Vec<SearchHit> = book
                .search(query, &readings_on())
                .unwrap()
                .hits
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

    #[test]
    fn marks_on_letters_can_be_ignored() {
        let text = book("<p>Café cafe\u{301}s piñata Ångström йод ёж が ≠ \u{5e9}\u{5c1}\u{5b8}\u{5dc} \u{623}\u{64e}\u{628}</p>");
        let on = SearchOptions {
            fold_diacritics: true,
            ..SearchOptions::default()
        };
        assert!(found(&text, "cafe", &SearchOptions::default()).is_empty());
        let mut loose = on.clone();
        loose.case_sensitive = false;
        assert_eq!(
            found(&text, "cafe", &loose),
            in_text(&["Café", "cafe\u{301}"])
        );
        assert_eq!(found(&text, "café", &on), in_text(&["cafe\u{301}"]));
        assert_eq!(found(&text, "pinata", &on), in_text(&["piñata"]));
        assert_eq!(found(&text, "angstrom", &loose), in_text(&["Ångström"]));
        assert!(found(&text, "иод", &on).is_empty());
        assert_eq!(found(&text, "еж", &on), in_text(&["ёж"]));
        assert!(found(&text, "か", &on).is_empty());
        assert!(found(&text, "=", &on).is_empty());
        assert_eq!(
            found(&text, "\u{5e9}\u{5dc}", &on),
            in_text(&["\u{5e9}\u{5c1}\u{5b8}\u{5dc}"])
        );
        assert_eq!(
            found(&text, "\u{627}\u{628}", &on),
            in_text(&["\u{623}\u{64e}\u{628}"])
        );
        assert!(found(&text, "\u{301}", &on).is_empty());
    }

    #[test]
    fn composed_and_decomposed_letters_give_the_same_results() {
        let plain = SearchOptions::default();
        let text = book("<p>\u{e9}-e\u{301} \u{304c}-\u{304b}\u{3099} \u{d55c}-\u{1112}\u{1161}\u{11ab} \u{212b}</p>");
        for query in ["\u{e9}", "e\u{301}"] {
            assert_eq!(
                found(&text, query, &plain),
                in_text(&["\u{e9}", "e\u{301}"])
            );
        }
        for query in ["\u{304c}", "\u{304b}\u{3099}"] {
            assert_eq!(
                found(&text, query, &plain),
                in_text(&["\u{304c}", "\u{304b}\u{3099}"])
            );
        }
        for query in ["\u{d55c}", "\u{1112}\u{1161}\u{11ab}"] {
            assert_eq!(
                found(&text, query, &plain),
                in_text(&["\u{d55c}", "\u{1112}\u{1161}\u{11ab}"])
            );
        }
        assert_eq!(found(&text, "\u{c5}", &plain), in_text(&["\u{212b}"]));
        // A letter is not found as a part of itself, in either form.
        for query in ["e", "\u{304b}", "\u{301}", "\u{3099}", "\u{1112}"] {
            assert!(found(&text, query, &plain).is_empty(), "{query:?}");
        }
        let halfwidth = book("<p>ｶﾞﾗｽ ｶ\u{3099}</p>");
        let width = SearchOptions {
            normalize_width: true,
            ..plain
        };
        assert_eq!(
            found(&halfwidth, "ガ", &width),
            in_text(&["ｶﾞ", "ｶ\u{3099}"])
        );
        assert_eq!(
            found(&halfwidth, "カ\u{3099}", &width),
            in_text(&["ｶﾞ", "ｶ\u{3099}"])
        );
        assert!(found(&halfwidth, "カ", &width).is_empty());
    }

    #[test]
    fn marks_in_any_equivalent_order_and_two_part_vowels_compose() {
        let plain = SearchOptions::default();
        // A mark that composes with nothing stands between the letter and the
        // one that does; two marks in the order that is not canonical; and a
        // Bengali vowel written in its two parts.
        let text = book("<p>e\u{331}\u{301} x e\u{301}\u{323} y \u{995}\u{9c7}\u{9be}</p>");
        assert_eq!(
            found(&text, "\u{e9}\u{331}", &plain),
            in_text(&["e\u{331}\u{301}"])
        );
        assert_eq!(
            found(&text, "\u{1eb9}\u{301}", &plain),
            in_text(&["e\u{301}\u{323}"])
        );
        assert_eq!(
            found(&text, "\u{995}\u{9cb}", &plain),
            in_text(&["\u{995}\u{9c7}\u{9be}"])
        );
        // A mark with no character of its own is found, with its letter.
        assert_eq!(
            found(&text, "\u{331}", &plain),
            in_text(&["e\u{331}\u{301}"])
        );
    }

    #[test]
    fn overlapping_forms_give_each_hit_once() {
        // Composed, the text is `ééa`; only one place holds `ée`.
        let text = book("<p>e\u{301}e\u{301}e</p>");
        assert_eq!(
            found(&text, "e\u{301}e", &SearchOptions::default()),
            in_text(&["e\u{301}e"])
        );
    }

    #[test]
    fn the_walks_over_a_long_run_of_marks_are_done_once() {
        // One letter with thousands of marks that no letter composes with, and
        // one with thousands of format characters after it.
        let marks = "\u{35f}".repeat(3_000);
        let joiners = "\u{200d}".repeat(3_000);
        let ruby = format!("<ruby>a<rt>x{marks}</rt></ruby>");
        let book = book(&format!("<p>q{marks} q{joiners} {ruby}</p>"));
        let chars = 4 * 3_000;
        for (query, regex) in [(".", true), ("\u{35f}", false), ("\u{200d}", false)] {
            if regex && !cfg!(feature = "regex") {
                continue;
            }
            for (whole_words, readings) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let options = SearchOptions {
                    regex,
                    whole_words,
                    readings,
                    ..Default::default()
                };
                STEPS.with(|steps| steps.set(0));
                book.search(query, &options).unwrap();
                let steps = STEPS.with(|steps| steps.get());
                assert!(
                    steps <= 6 * chars,
                    "{query:?} {whole_words} {readings}: {steps}"
                );
            }
        }
    }

    #[test]
    fn hits_are_handed_over_as_they_are_found_in_a_chapter_with_marks() {
        let text = book(&format!("<p>{}</p>", "e\u{301} ".repeat(100)));
        let two = SearchOptions {
            max_hits: 2,
            ..SearchOptions::default()
        };
        assert_eq!(text.search("\u{e9}", &two).unwrap().hits.len(), 2);
    }

    #[test]
    fn every_character_composing_changes_is_let_through() {
        for c in (0..=0x10_ffff).filter_map(char::from_u32) {
            if may_combine(c) {
                continue;
            }
            assert_eq!(canonical_combining_class(c), 0, "{c:?}");
            assert!(
                matches!(is_nfc_quick(std::iter::once(c)), IsNormalized::Yes),
                "{c:?}"
            );
        }
    }

    #[cfg(feature = "regex")]
    #[test]
    fn a_regular_expression_finds_composed_and_decomposed_letters() {
        let text = book("<p>\u{e9} e\u{301}</p>");
        let regex = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        for pattern in ["[\u{e9}]", "e\u{301}", "."] {
            let found = found(&text, pattern, &regex);
            assert_eq!(
                found.iter().filter(|hit| hit.0 != " ").count(),
                2,
                "{pattern}: {found:?}"
            );
        }
        assert!(found(&text, "e", &regex).is_empty());
    }

    #[test]
    fn composed_letters_are_found_through_readings() {
        let ruby = book("<p><ruby>雅<rt>\u{304b}\u{3099}</rt></ruby></p>");
        assert_eq!(
            found(&ruby, "\u{304c}", &readings_on()),
            by_reading(&["雅"])
        );
    }

    #[test]
    fn a_dotted_capital_i_and_letters_of_their_own() {
        let loose = SearchOptions {
            fold_diacritics: true,
            case_sensitive: false,
            ..SearchOptions::default()
        };
        let text = book("<p>\u{130}stanbul \u{45e} \u{457}</p>");
        assert_eq!(
            found(&text, "istanbul", &loose),
            in_text(&["\u{130}stanbul"])
        );
        assert!(found(&text, "\u{443}", &loose).is_empty());
        assert!(found(&text, "\u{456}", &loose).is_empty());
    }

    #[test]
    fn whole_words_stop_at_uax29_boundaries() {
        let on = SearchOptions {
            whole_words: true,
            ..SearchOptions::default()
        };
        let text = book("<p>cat catalog bobcat cat\u{ad}. cat\u{301} カメラとカメ。日本語の本</p>");
        assert_eq!(found(&text, "cat", &on), in_text(&["cat", "cat"]));
        assert_eq!(found(&text, "カメ", &on), in_text(&["カメ"]));
        assert_eq!(found(&text, "本", &on), in_text(&["本", "本"]));
        assert_eq!(found(&text, "の", &on), in_text(&["の"]));
        let folded = SearchOptions {
            fold_diacritics: true,
            ..on
        };
        assert_eq!(found(&text, "cat", &folded).len(), 3);
        assert_eq!(found(&text, "cat", &folded)[2].0, "cat\u{301}");
        let width = SearchOptions {
            normalize_width: true,
            ..on
        };
        let halfwidth = book("<p>ｶﾞﾗｽの</p>");
        assert_eq!(found(&halfwidth, "ガラス", &width), in_text(&["ｶﾞﾗｽ"]));
        assert!(found(&halfwidth, "カ", &width).is_empty());
    }

    #[test]
    fn folding_and_whole_words_apply_to_readings() {
        let ruby =
            book("<p><ruby>東京<rt>トーキョー</rt></ruby>と<ruby>喫茶<rt>Café</rt></ruby></p>");
        let on = SearchOptions {
            whole_words: true,
            fold_diacritics: true,
            fold_kana: true,
            normalize_width: true,
            case_sensitive: false,
            ..readings_on()
        };
        assert_eq!(found(&ruby, "とーきょー", &on), by_reading(&["東京"]));
        assert!(found(&ruby, "トー", &on).is_empty());
        assert_eq!(found(&ruby, "ｃａｆｅ", &on), by_reading(&["喫茶"]));
        assert!(found(&ruby, "caf", &on).is_empty());
    }

    #[cfg(feature = "regex")]
    #[test]
    fn a_regular_expression_is_folded_and_checked_for_words() {
        let text = book("<p>Café cafés</p>");
        let on = SearchOptions {
            regex: true,
            fold_diacritics: true,
            whole_words: true,
            case_sensitive: false,
            ..SearchOptions::default()
        };
        assert_eq!(found(&text, "caf[é]", &on), in_text(&["Café"]));
        assert_eq!(found(&text, "cafés?", &on), in_text(&["Café", "cafés"]));
    }
}
