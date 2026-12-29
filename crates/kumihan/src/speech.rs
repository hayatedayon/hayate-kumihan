//! Read-aloud text: a chapter split into sentences, each with the range of
//! the chapter text it came from, and SSML built from those sentences.
//!
//! The ranges are counted in the chapter's plain text, the same text a
//! search hit, a page and a bookmark are counted in. A host that speaks a
//! sentence can therefore highlight it by passing its range to
//! `Page::rects_for_range`.
//!
//! ```
//! use hayate_kumihan::speech::{SpeechOptions, SsmlOptions};
//! use hayate_kumihan::Book;
//!
//! let book = Book::from_html("<p><ruby>漢字<rt>かんじ</rt></ruby>を書く。</p>", "c.xhtml").unwrap();
//! let chapter = book.chapter(0).expect("a chapter");
//! let segments = chapter.speech_segments(&SpeechOptions::default())?.segments;
//! assert_eq!(segments[0].text, "漢字を書く。");
//! assert_eq!(segments[0].spoken, "かんじを書く。");
//! let ssml = chapter.ssml(&SsmlOptions::default())?;
//! assert!(ssml.text.contains("<sub alias=\"かんじ\">漢字</sub>"));
//! assert_eq!(ssml.marks[0].range, segments[0].range);
//! # Ok::<(), hayate_kumihan::Error>(())
//! ```

use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;

use crate::assist::ruby_reading_of;
use crate::book::{Book, NonLinear};
use crate::css::own_lang_attr;
use crate::html::{
    parse_chapter_numbered_for_speech, parse_chapter_to_report, Block, ElemId, ParsedChapter,
};
use crate::{
    BookPosition, CancelToken, ChapterRange, CharOffset, LayoutControl, Result, TextRange,
};

/// How the readings of ruby are used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RubyHandling {
    /// Read the reading (`rt`) in place of the base text, so a ruby such as
    /// `本気《マジ》` is read as written in the ruby. A ruby without a reading
    /// is read as its base text. This is the default.
    #[default]
    Reading,
    /// Read the base text and leave the readings out.
    Base,
}

/// What to read aloud and how to split it; see the fields.
/// [`Default::default()`] reads the readings of ruby, splits a sentence
/// that runs past 120 characters at a comma, and reads every sentence of the
/// chapters in the reading flow.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpeechOptions {
    /// How the readings of ruby are used. Default
    /// [`RubyHandling::Reading`].
    pub ruby: RubyHandling,
    /// The longest sentence handed to a speech engine before it is split at
    /// the next comma. 0 uses the built-in value (120).
    pub max_segment_chars: usize,
    /// Where to start reading: the sentence that holds this position is the
    /// first one, so reading from the start of a page that begins in the
    /// middle of a sentence starts at the beginning of that sentence. `None`
    /// reads from the start of the book.
    pub from: Option<BookPosition>,
    /// Where to stop: sentences that start before this position are read,
    /// and the sentence that holds it is read to its end. `None` reads to the
    /// end of the book.
    pub to: Option<BookPosition>,
    /// Which chapters [`Book::ssml`] reads. The default,
    /// [`NonLinear::OutOfFlow`], skips chapters outside the reading flow.
    /// Only [`Book::ssml`] looks at it: a chapter named by its index to
    /// [`Chapter::speech_segments`](crate::book::Chapter::speech_segments) or [`Chapter::ssml`](crate::book::Chapter::ssml) is read whatever its flow.
    pub non_linear: NonLinear,
    /// Also read the text that a layout does not show (`display: none`, the
    /// `hidden` attribute, `visibility: hidden` or replaced by `content`).
    /// Default false. Only [`BookSession`](crate::BookSession) reading leaves
    /// that text out; the book-only functions read all the text.
    ///
    /// Text left out does not end a sentence: what is before and after it is
    /// read as one, with nothing put in between. The range of a sentence is
    /// still a range of the chapter's plain text, from its first to its last
    /// shown character, so its [`text`](SpeechSegment::text) is that slice
    /// without the hidden characters.
    pub include_hidden: bool,
    /// Also read the content under `aria-hidden="true"`. Default false: it is
    /// not read, as screen readers do. It is left out as hidden text is: it does
    /// not end a sentence. This applies to the book-only functions and to the
    /// ones of [`BookSession`](crate::BookSession).
    pub include_aria_hidden: bool,
}

impl SpeechOptions {
    /// These options with [`from`](SpeechOptions::from) set.
    #[must_use]
    pub fn with_from(mut self, value: impl Into<Option<BookPosition>>) -> Self {
        self.from = value.into();
        self
    }

    /// These options with [`to`](SpeechOptions::to) set.
    #[must_use]
    pub fn with_to(mut self, value: impl Into<Option<BookPosition>>) -> Self {
        self.to = value.into();
        self
    }
}

impl Default for SpeechOptions {
    fn default() -> Self {
        Self {
            ruby: RubyHandling::Reading,
            max_segment_chars: 0,
            from: None,
            to: None,
            non_linear: NonLinear::OutOfFlow,
            include_hidden: false,
            include_aria_hidden: false,
        }
    }
}

/// One sentence of a chapter for text-to-speech.
///
/// `range` is where the sentence is in the chapter's plain text, so a host
/// can highlight it while it is spoken. It goes from the first to the last
/// character spoken, and can hold hidden text between them that `text` leaves
/// out.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SpeechSegment {
    /// The sentence's place in the chapter's plain text.
    pub range: ChapterRange,
    /// The chapter's plain text in `range`, without readings of ruby and
    /// without the hidden text that
    /// [`BookSession::speech_segments`](crate::BookSession::speech_segments)
    /// leaves out. When nothing was left out it has `range.len()` characters.
    pub text: String,
    /// What to speak. With [`RubyHandling::Reading`] the base text of each
    /// ruby that has a reading is replaced by the reading; otherwise it is
    /// the same as `text`.
    pub spoken: String,
    /// The language of the sentence, as the book writes it: the `xml:lang` (or
    /// `lang`) of the element that holds its first character or of the nearest
    /// element around it that has one, and otherwise the language of the book.
    /// `None` when neither says, or when the element says the language is not
    /// known with an empty value.
    pub language: Option<String>,
}

/// SSML options; see the fields.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SsmlOptions {
    /// What to read and how to split it.
    pub speech: SpeechOptions,
    /// Whether to put a `<mark>` before each sentence. Default true.
    pub marks: bool,
    /// The pause after each sentence, in milliseconds. Default 300. 0 puts
    /// no `<break>` in the document.
    pub sentence_break_ms: u32,
    /// The `xml:lang` of the document, to correct the language of the book.
    /// `None` uses the language of the book, or `ja` when the book has none.
    ///
    /// A given language stands for the language of the book and for the one
    /// written on the root of a chapter (its `html` or `body` element), in
    /// every chapter, also when the roots of the chapters differ. Without one,
    /// the language of a root holds in its chapter.
    ///
    /// A sentence whose element writes another language than the document's is
    /// wrapped in `<lang>`; `en` and `en-US` count as the same. A sentence
    /// takes the language of its first character, so a change of language
    /// inside a sentence is not marked.
    pub language: Option<String>,
}

impl SsmlOptions {
    /// These options with [`language`](SsmlOptions::language) set.
    ///
    /// Takes the text (see [`OptionalText`](crate::OptionalText)) or `None`.
    #[must_use]
    pub fn with_language(mut self, value: impl crate::OptionalText<String>) -> Self {
        self.language = value.into_option();
        self
    }
}

impl Default for SsmlOptions {
    fn default() -> Self {
        Self {
            speech: SpeechOptions::default(),
            marks: true,
            sentence_break_ms: 300,
            language: None,
        }
    }
}

/// An SSML document, and where each of its sentences came from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Ssml {
    /// The SSML 1.1 document. It is empty when the chapter does not exist.
    pub text: String,
    /// One entry per sentence, in reading order.
    pub marks: Vec<SsmlMark>,
    /// Whether the document stops before the end of what was asked for,
    /// because a call gives at most 200,000 sentences
    /// of a chapter and 1,000,000 of a book. To read on, ask
    /// again with [`SpeechOptions::from`] set to the end of the last sentence
    /// ([`SsmlMark::range`]).
    pub truncated: bool,
}

/// The sentences of a chapter, as [`Chapter::speech_segments`](crate::book::Chapter::speech_segments)
/// gives them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SpeechSegments {
    /// The sentences in reading order.
    pub segments: Vec<SpeechSegment>,
    /// Whether the list stops before the end of what was asked for, because
    /// a call gives at most 200,000 sentences. To read on, call again with
    /// [`SpeechOptions::from`] set to the end of the last sentence
    /// ([`SpeechSegment::range`]), which starts at the next one.
    pub truncated: bool,
}

/// One sentence of an [`Ssml`] document.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SsmlMark {
    /// The `name` of the `<mark>` before the sentence (only in a document
    /// made with [`SsmlOptions::marks`]): the chapter's index, a colon and
    /// the offset of the sentence's first character, such as `3:128`. A
    /// speech engine reports it when it reaches the sentence.
    pub name: String,
    /// The sentence's place in the chapter's plain text
    /// ([`SpeechSegment::range`], which can hold hidden text the sentence does
    /// not say).
    pub range: ChapterRange,
    /// The byte range of the sentence's `<s>…</s>` element in [`Ssml::text`].
    /// The offsets count the UTF-8 bytes of the string, not characters, so
    /// `&ssml.text[mark.ssml_bytes.clone()]` cuts out one sentence, for
    /// example to hand it to a speech engine on its own.
    pub ssml_bytes: Range<usize>,
}

/// 長すぎる文を読点で切る既定の上限。
const DEFAULT_MAX_SEGMENT_CHARS: usize = 120;
/// 1 回の呼び出しが 1 章から返す文の上限。長い小説の章は数千文なので、約 800 万字の章まで入る。
/// 2 文字の文を並べた章で、何百万もの文を持たないための上限。
pub(crate) const MAX_SENTENCES_PER_CHAPTER: usize = 200_000;
/// The most sentences one [`Book::ssml`] call gives from the whole book (about
/// forty million characters of sentences, more than any real book).
const MAX_SENTENCES_PER_BOOK: usize = 1_000_000;
/// 対にして数える括弧。文の中の括弧を数えるときも、文末の記号のあとに閉じ括弧を文へ含めるときも、
/// この表だけを見る。半角の `"` と `'` は開きか閉じかが決まらないので入れない。
const BRACKETS: [(char, char); 11] = [
    ('「', '」'),
    ('『', '』'),
    ('（', '）'),
    ('(', ')'),
    ('【', '】'),
    ('〈', '〉'),
    ('《', '》'),
    ('〔', '〕'),
    ('［', '］'),
    ('“', '”'),
    ('‘', '’'),
];

/// 傍点の記号。ルビの読みとして書かれても、読み上げる字にはしない。
/// 字として扱われるもの（ヽ・ヾ・丶）のほかに、記号の字も並べておく。
const EMPHASIS_MARKS: [char; 14] = [
    '・', '﹅', '﹆', 'ヽ', 'ヾ', '丶', '●', '○', '◎', '◦', '•', '▲', '△', '◉',
];

fn is_open_bracket(c: char) -> bool {
    BRACKETS.iter().any(|&(open, _)| open == c)
}

fn is_close_bracket(c: char) -> bool {
    BRACKETS.iter().any(|&(_, close)| close == c)
}

fn is_end_mark(c: char) -> bool {
    matches!(c, '。' | '！' | '？' | '!' | '?')
}

/// 文を 1 つ受け取る関数（本文、文の始まりと終わり、ルビの読み）。
/// 文ごとに呼ぶ。字の並びは読む字だけで、`[start, end)` はその中の位置、続く範囲は章の本文の中の位置。
type EachSentence<'a> = dyn FnMut(&[char], usize, usize, Range<usize>, &mut Readings) + 'a;

/// [`EachSentence`] に、文の最初の字の要素が示す言語を足したもの。示さなければ `None`。
type EachOfChapter<'a> =
    dyn FnMut(&[char], usize, usize, Range<usize>, &mut Readings, Option<&Language>) + 'a;

/// 要素が示す言語。
#[derive(Clone, PartialEq)]
struct Language {
    /// 空の値で示さないと言っていれば空。
    tag: Arc<str>,
    /// 章の根（`html` と `body`）に書いた言語。本の言語の側と数える。
    root: bool,
}

/// 本文の範囲と、そこの要素が示す言語。範囲は前から順で、重ならない。
struct Languages(Vec<(usize, usize, Language)>);

impl Languages {
    fn of(parsed: &ParsedChapter) -> Self {
        let mut found: HashMap<ElemId, Option<Language>> = HashMap::new();
        let mut spans: Vec<(usize, usize, Language)> = Vec::new();
        for (inline, range) in parsed.blocks.iter().flat_map(Block::inline_ranges) {
            if range.is_empty() {
                continue;
            }
            let elem = inline.elem();
            let language = match found.get(&elem) {
                Some(language) => language.clone(),
                None => {
                    // 祖先をたどった道の要素にも、同じ答えを控える（深い入れ子で二乗にしない）。
                    let mut path = Vec::new();
                    let mut at = Some(elem);
                    let mut language = None;
                    while let Some(id) = at {
                        if let Some(known) = found.get(&id) {
                            language = known.clone();
                            break;
                        }
                        path.push(id);
                        let element = parsed.elems.get(id);
                        if let Some(value) = own_lang_attr(element) {
                            language = Some(Language {
                                tag: Arc::from(value.trim()),
                                root: matches!(element.tag.as_str(), "html" | "body"),
                            });
                            break;
                        }
                        at = parsed.elems.parent(id);
                    }
                    for id in path {
                        found.insert(id, language.clone());
                    }
                    language
                }
            };
            let Some(language) = language else { continue };
            let (start, end) = (range.start().get(), range.end().get());
            match spans.last_mut() {
                Some(last) if last.1 == start && last.2 == language => last.1 = end,
                _ => spans.push((start, end, language)),
            }
        }
        Self(spans)
    }

    fn at(&self, offset: usize) -> Option<&Language> {
        let after = self.0.partition_point(|&(_, end, _)| end <= offset);
        self.0
            .get(after)
            .filter(|&&(start, ..)| start <= offset)
            .map(|(.., language)| language)
    }
}

/// 文の中の 1 かたまり。ルビの読みを使うときは、基底の字をまとめて置き換える。
enum PartRef<'a> {
    Text(&'a [char]),
    Ruby { base: &'a [char], reading: &'a str },
}

/// The sentence of the chapter at `position`, with the characters of `hidden`
/// not read. A position past the end of the chapter is its last character.
pub(crate) fn sentence_in_chapter(
    book: &Book,
    position: BookPosition,
    hidden: &[TextRange],
) -> Result<Option<ChapterRange>> {
    let Some(chapter) = book.chapter(position.chapter_index) else {
        return Ok(None);
    };
    let chars: Vec<char> = parse_chapter_to_report(&chapter.shared_xhtml()?, chapter.href())
        .plain_text
        .chars()
        .collect();
    let mut at = position.char_offset.get();
    if at >= chars.len() {
        // The last character that is read and is not a space or a line break.
        let last = (0..chars.len()).rev().find(|&index| {
            !chars[index].is_whitespace()
                && !hidden
                    .iter()
                    .any(|range| range.contains(CharOffset::new(index)))
        });
        let Some(last) = last else {
            return Ok(None);
        };
        at = last;
    }
    let mut found = None;
    each_sentence(
        &chars,
        hidden,
        Vec::new(),
        DEFAULT_MAX_SEGMENT_CHARS,
        (Some(at), None),
        1,
        &mut |_, _, _, range, _| {
            if range.start <= at {
                found = Some(chapter_range(
                    position.chapter_index,
                    range.start,
                    range.end,
                ));
            }
        },
    );
    Ok(found)
}

impl Book {
    /// The sentence that holds `position`, split as [`Chapter::speech_segments`](crate::book::Chapter::speech_segments) splits
    /// it with the default options. A position past the end of the chapter is
    /// taken as its last character. `None` between sentences and when the
    /// chapter is empty or does not exist. A book alone does not know which
    /// text a layout hides, so hidden text is part of its sentences;
    /// [`BookSession::sentence_range_at`](crate::BookSession::sentence_range_at)
    /// leaves it out.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn sentence_range_at(&self, position: BookPosition) -> Result<Option<ChapterRange>> {
        crate::book::guard(|| sentence_in_chapter(self, position, &[]))
    }

    /// SSML for the chapters of the book (the ones in the reading flow, unless
    /// [`SpeechOptions::non_linear`] says otherwise), one `<p>` per chapter,
    /// with the sentences of
    /// [`Chapter::speech_segments`](crate::book::Chapter::speech_segments). A
    /// chapter without a sentence to read, such as one before
    /// [`SpeechOptions::from`], has no `<p>`. A call gives at most 1,000,000
    /// sentences, and at most 200,000 of each chapter; it stops at the first
    /// chapter that goes past either limit, and [`Ssml::truncated`] is then
    /// true.
    ///
    /// # Errors
    ///
    /// When a chapter cannot be read;
    /// [`Error::chapter_index`](crate::Error::chapter_index) says which one.
    pub fn ssml(&self, options: &SsmlOptions) -> Result<Ssml> {
        ssml_of(self, options, LayoutControl::new())
    }

    /// Like [`Book::ssml`], stopping when `cancel` is cancelled. The call then
    /// returns [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled). It looks
    /// at the token before each chapter, so the chapter being read is
    /// finished first.
    ///
    /// # Errors
    ///
    /// Those of [`Book::ssml`], and `Cancelled`.
    pub fn ssml_with(&self, options: &SsmlOptions, cancel: &CancelToken) -> Result<Ssml> {
        ssml_of(self, options, LayoutControl::new().cancel_token(cancel))
    }
}

fn ssml_of(book: &Book, options: &SsmlOptions, mut control: LayoutControl<'_>) -> Result<Ssml> {
    crate::book::guard(|| {
        book_ssml_without(book, options, &mut control, &mut |_| Ok(Arc::default()))
    })
}

/// `speech_segments` と同じ。`hidden`（章の本文の範囲、前から順）の字は読まない。
pub(crate) fn segments_without(
    book: &Book,
    chapter_index: usize,
    options: &SpeechOptions,
    hidden: &[TextRange],
) -> Result<SpeechSegments> {
    let mut segments = Vec::new();
    let truncated = read_chapter(
        book,
        chapter_index,
        options,
        hidden,
        MAX_SENTENCES_PER_CHAPTER,
        &mut |chars, start, end, range, readings, language| {
            let language = language
                .map(|language| &*language.tag)
                .or(book.language())
                .filter(|language| !language.is_empty())
                .map(str::to_string);
            let text: String = chars[start..end].iter().collect();
            let mut spoken = String::new();
            readings.visit(chars, start, end, &mut |part| match part {
                PartRef::Text(text) => spoken.extend(text),
                PartRef::Ruby { reading, .. } => spoken.push_str(reading),
            });
            segments.push(SpeechSegment {
                range: chapter_range(chapter_index, range.start, range.end),
                text,
                spoken,
                language,
            });
        },
    )?;
    Ok(SpeechSegments {
        segments,
        truncated,
    })
}

pub(crate) fn chapter_ssml(
    book: &Book,
    chapter_index: usize,
    options: &SsmlOptions,
) -> Result<Ssml> {
    crate::book::guard(|| chapter_ssml_without(book, chapter_index, options, &[]))
}

/// `chapter_ssml` と同じ。`hidden` の字は読まない。
pub(crate) fn chapter_ssml_without(
    book: &Book,
    chapter_index: usize,
    options: &SsmlOptions,
    hidden: &[TextRange],
) -> Result<Ssml> {
    if chapter_index >= book.chapters.len() {
        return Ok(Ssml::default());
    }
    let mut writer = SsmlWriter::new(book, options);
    writer.chapter(book, chapter_index, hidden, MAX_SENTENCES_PER_CHAPTER)?;
    Ok(writer.finish())
}

/// `Book::ssml` の中身。読む章の番号を `hidden_of` に渡し、返った範囲の字は読まない。章の前で
/// `control` の取り消しを見て、1 章書くたびに知らせる。
pub(crate) fn book_ssml_without(
    book: &Book,
    options: &SsmlOptions,
    control: &mut LayoutControl<'_>,
    hidden_of: &mut dyn FnMut(usize) -> Result<Arc<Vec<TextRange>>>,
) -> Result<Ssml> {
    control.check()?;
    let mut writer = SsmlWriter::new(book, options);
    let read = || {
        book.chapters
            .iter()
            .enumerate()
            .filter(|(index, chapter)| {
                options.speech.non_linear.includes_linear(chapter.linear)
                    && in_window(&options.speech, *index)
            })
            .map(|(index, _)| index)
    };
    let total = read().count();
    for (done, index) in read().enumerate() {
        control.check()?;
        let room = MAX_SENTENCES_PER_BOOK.saturating_sub(writer.marks.len());
        // この章の中で落ちても、どの章かが分かる形で返す。
        crate::book::guard(|| {
            let hidden = hidden_of(index)?;
            writer.chapter(book, index, &hidden, room.min(MAX_SENTENCES_PER_CHAPTER))
        })
        .map_err(|error| error.in_chapter(index))?;
        control.report(done + 1, total, index);
        if writer.truncated {
            break;
        }
    }
    control.check()?;
    Ok(writer.finish())
}

/// ルビの読みを読み上げる形。傍点の記号だけの読み（「・」「﹅」「ヽ」など）は読み上げられないので
/// `None` にして、基底の字を読む。属性に入れても `spoken` に入れても同じ文字列になるよう、前後の
/// 空白を落とし、空白の連なりを 1 字の空白にそろえる。
pub(crate) fn spoken_reading(reading: &str) -> Option<String> {
    reading
        .chars()
        .any(|c| c.is_alphanumeric() && !EMPHASIS_MARKS.contains(&c))
        .then(|| reading.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// `aria-hidden="true"` の要素の下にある字の範囲（前から順）。
fn aria_hidden_ranges(parsed: &ParsedChapter) -> Vec<TextRange> {
    let mut ranges: Vec<TextRange> = Vec::new();
    // 要素ごとに決まった答え。深い入れ子で祖先を何度もたどらない。
    let mut known: HashMap<ElemId, bool> = HashMap::new();
    for (inline, range) in parsed.blocks.iter().flat_map(Block::inline_ranges) {
        for piece in inline.pieces(range) {
            let Some(ctx) = piece.ctx else { continue };
            if piece.range.is_empty() {
                continue;
            }
            let mut path = Vec::new();
            let mut at = Some(ctx.elem);
            let mut hidden = false;
            while let Some(id) = at {
                if let Some(&answer) = known.get(&id) {
                    hidden = answer;
                    break;
                }
                path.push(id);
                at = parsed.elems.parent(id);
            }
            for &id in path.iter().rev() {
                hidden |= parsed
                    .elems
                    .get(id)
                    .attr("aria-hidden")
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
                known.insert(id, hidden);
            }
            if hidden {
                match ranges.last_mut() {
                    Some(last) if piece.range.start() <= last.end() => {
                        *last = TextRange::new(last.start(), last.end().max(piece.range.end()));
                    }
                    _ => ranges.push(piece.range),
                }
            }
        }
    }
    ranges
}

/// 2 つの範囲の並び（それぞれ前から順）を、重なりをつないだ 1 つの並びにする。
fn merge_ranges(a: &[TextRange], b: &[TextRange]) -> Vec<TextRange> {
    let mut all: Vec<TextRange> = a.iter().chain(b).copied().collect();
    all.sort_by_key(|r| r.start());
    let mut out: Vec<TextRange> = Vec::with_capacity(all.len());
    for range in all {
        match out.last_mut() {
            Some(last) if range.start() <= last.end() => {
                *last = TextRange::new(last.start(), last.end().max(range.end()));
            }
            _ => out.push(range),
        }
    }
    out
}

/// 章が `from`・`to` の中にあるか。
pub(crate) fn in_window(options: &SpeechOptions, chapter_index: usize) -> bool {
    !(options
        .from
        .is_some_and(|from| from.chapter_index > chapter_index)
        || options
            .to
            .is_some_and(|to| to.chapter_index < chapter_index))
}

struct SsmlWriter<'a> {
    out: String,
    /// The `xml:lang` of the document.
    language: String,
    marks: Vec<SsmlMark>,
    options: &'a SsmlOptions,
    truncated: bool,
}

impl<'a> SsmlWriter<'a> {
    fn new(book: &Book, options: &'a SsmlOptions) -> Self {
        let lang = options
            .language
            .as_deref()
            .or(book.language())
            .unwrap_or("ja");
        let language = lang.to_string();
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(
            "<speak version=\"1.1\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"",
        );
        push_escaped(&mut out, lang.chars());
        out.push_str("\">\n");
        Self {
            language,
            out,
            marks: Vec::new(),
            options,
            truncated: false,
        }
    }

    /// 章の文を、文ごとの確保をせずに、本文から直に書き出す。
    fn chapter(
        &mut self,
        book: &Book,
        chapter_index: usize,
        hidden: &[TextRange],
        limit: usize,
    ) -> Result<()> {
        let options = self.options;
        let document = self.language.as_str();
        let mut open = false;
        let cut = {
            let out = &mut self.out;
            let marks = &mut self.marks;
            read_chapter(
                book,
                chapter_index,
                &options.speech,
                hidden,
                limit,
                &mut |chars, start, end, range, readings, language| {
                    if !open {
                        out.push_str("<p>\n");
                        open = true;
                    }
                    let name = format!("{}:{}", chapter_index, range.start);
                    if options.marks {
                        out.push_str("<mark name=\"");
                        out.push_str(&name);
                        out.push_str("\"/>");
                    }
                    let begin = out.len();
                    out.push_str("<s>");
                    // A language given to the call stands for the book's and
                    // the roots'; only the elements inside them differ.
                    let other = language
                        .filter(|language| options.language.is_none() || !language.root)
                        .map(|language| &*language.tag)
                        .filter(|tag| !tag.is_empty() && !same_language(tag, document));
                    if let Some(other) = other {
                        out.push_str("<lang xml:lang=\"");
                        push_escaped(out, other.chars());
                        out.push_str("\">");
                    }
                    readings.visit(chars, start, end, &mut |part| match part {
                        PartRef::Text(text) => push_escaped(out, text.iter().copied()),
                        PartRef::Ruby { base, reading } => {
                            out.push_str("<sub alias=\"");
                            push_escaped(out, reading.chars());
                            out.push_str("\">");
                            push_escaped(out, base.iter().copied());
                            out.push_str("</sub>");
                        }
                    });
                    if other.is_some() {
                        out.push_str("</lang>");
                    }
                    out.push_str("</s>");
                    marks.push(SsmlMark {
                        name,
                        range: chapter_range(chapter_index, range.start, range.end),
                        ssml_bytes: begin..out.len(),
                    });
                    if options.sentence_break_ms > 0 {
                        let _ = write!(out, "<break time=\"{}ms\"/>", options.sentence_break_ms);
                    }
                    out.push('\n');
                },
            )?
        };
        if open {
            self.out.push_str("</p>\n");
        }
        self.truncated |= cut;
        Ok(())
    }

    fn finish(mut self) -> Ssml {
        self.out.push_str("</speak>\n");
        Ssml {
            text: self.out,
            marks: self.marks,
            truncated: self.truncated,
        }
    }
}

/// Whether one of the two language tags is the other or a more exact form of
/// it, as `en-US` is of `en`.
fn same_language(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    long.get(..short.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(short))
        && matches!(long.as_bytes().get(short.len()), None | Some(b'-'))
}

fn chapter_range(chapter_index: usize, start: usize, end: usize) -> ChapterRange {
    ChapterRange::new(
        chapter_index,
        TextRange::new(CharOffset::new(start), CharOffset::new(end)),
    )
}

/// 章の本文を 1 回だけ解析し、文ごとに `each` を呼ぶ。文は 1 つずつ作って渡し、
/// 文の一覧は作らない。`limit` 文を渡したあとにまだ文があれば、止めて `true` を返す。
fn read_chapter(
    book: &Book,
    chapter_index: usize,
    options: &SpeechOptions,
    hidden: &[TextRange],
    limit: usize,
    each: &mut EachOfChapter,
) -> Result<bool> {
    let Some(chapter) = book.chapter(chapter_index) else {
        return Ok(false);
    };
    // 範囲の外の章は解析せずに空にする。
    if !in_window(options, chapter_index) {
        return Ok(false);
    }
    let (xhtml, href) = (chapter.shared_xhtml()?, chapter.href());
    // `aria-hidden` を読まないときだけ、要素の属性も残る読み方をする。
    let xhtml = &*xhtml;
    let skips_aria = !options.include_aria_hidden && xhtml.contains("aria-hidden");
    let parsed = if skips_aria {
        parse_chapter_numbered_for_speech(xhtml, href)
    } else {
        parse_chapter_to_report(xhtml, href)
    };
    let merged;
    let hidden = if skips_aria {
        merged = merge_ranges(hidden, &aria_hidden_ranges(&parsed));
        &merged[..]
    } else {
        hidden
    };
    let chars: Vec<char> = parsed.plain_text.chars().collect();
    let max = if options.max_segment_chars == 0 {
        DEFAULT_MAX_SEGMENT_CHARS
    } else {
        options.max_segment_chars
    };
    // この章の中での、読み始めの位置（含む）と読み終わりの位置（含まない）。
    let first_end_after = options
        .from
        .filter(|from| from.chapter_index == chapter_index)
        .map(|from| from.char_offset.get());
    let last_start_before = options
        .to
        .filter(|to| to.chapter_index == chapter_index)
        .map(|to| to.char_offset.get());
    let readings: Vec<(usize, usize, String)> = if options.ruby == RubyHandling::Reading {
        parsed
            .blocks
            .iter()
            .flat_map(Block::inline_ranges)
            .filter_map(|(inline, range)| ruby_reading_of(inline, chapter_index, range))
            .filter_map(|ruby| {
                let reading = spoken_reading(&ruby.reading)?;
                Some((
                    ruby.range.range().start().get(),
                    ruby.range.range().end().get(),
                    reading,
                ))
            })
            .collect()
    } else {
        Vec::new()
    };
    let languages = Languages::of(&parsed);
    // 解析の結果は、文を切る前に手放す（文字の並びと読みと言語だけを持つ）。
    drop(parsed);
    Ok(each_sentence(
        &chars,
        hidden,
        readings,
        max,
        (first_end_after, last_start_before),
        limit,
        &mut |chars, start, end, range, readings| {
            let language = languages.at(range.start);
            each(chars, start, end, range, readings, language);
        },
    ))
}

/// 文に切り、`first_end_after` より後に終わる文から、`last_start_before` より前に始まる文までを、
/// 最大 `limit` 個、順に `each` へ渡す。`limit` を超える文があれば、止めて `true` を返す。
fn each_sentence(
    chars: &[char],
    hidden: &[TextRange],
    readings: Vec<(usize, usize, String)>,
    max: usize,
    (first_end_after, last_start_before): (Option<usize>, Option<usize>),
    limit: usize,
    each: &mut EachSentence,
) -> bool {
    let mut count = 0usize;
    let mut truncated = false;
    // 隠れた字は抜いて前後をつなぎ、残った字で文を切る。`origin` は残った字の、章の本文の中の位置。
    let shown = (!hidden.is_empty()).then(|| {
        let mut ranges = hidden.iter().peekable();
        let (mut text, mut origin) = (Vec::new(), Vec::new());
        for (at, &c) in chars.iter().enumerate() {
            while ranges.next_if(|range| range.end().get() <= at).is_some() {}
            if ranges.peek().is_none_or(|range| at < range.start().get()) {
                text.push(c);
                origin.push(at);
            }
        }
        (text, origin)
    });
    let readings = match &shown {
        None => readings,
        Some((text, origin)) => readings
            .into_iter()
            .filter_map(|(start, end, reading)| {
                let length = end - start;
                let start = origin.partition_point(|&at| at < start);
                let end = origin.partition_point(|&at| at < end);
                // 親の字が抜けて空白と改行だけが残ったルビは、読みも読まない。
                (start < end
                    && (end - start == length
                        || text[start..end].iter().any(|c| !c.is_whitespace())))
                .then_some((start, end, reading))
            })
            .collect(),
    };
    let chars = shown.as_ref().map_or(chars, |(text, _)| text);
    let origin = |at: usize| shown.as_ref().map_or(at, |(_, origin)| origin[at]);
    let mut readings = Readings::new(readings);
    split_sentences(chars, max, &mut |start, end| {
        let range = origin(start)..origin(end - 1) + 1;
        if first_end_after.is_some_and(|from| range.end <= from) {
            return true;
        }
        // 文は始まりの順に出るので、ここより後ろに読む文は無い。
        if last_start_before.is_some_and(|to| range.start >= to) {
            return false;
        }
        if count >= limit {
            truncated = true;
            return false;
        }
        count += 1;
        each(chars, start, end, range, &mut readings);
        true
    });
    truncated
}

/// ルビの読み（開始位置、終了位置、読み）を、開始位置の順に持つ。
/// 文を進めるたびに、見終えた先頭から前へ進める。
struct Readings {
    items: Vec<(usize, usize, String)>,
    next: usize,
}

impl Readings {
    fn new(mut items: Vec<(usize, usize, String)>) -> Self {
        items.sort_by_key(|&(start, end, _)| (start, end));
        Self { items, next: 0 }
    }

    /// 文 `[start, end)` を、字とルビに分けて `visit` に渡す。文にまるごと入るルビだけを読みに置き換え、
    /// 文の切れ目をまたぐルビは基底の字のままにする。
    fn visit(
        &mut self,
        chars: &[char],
        start: usize,
        end: usize,
        visit: &mut dyn FnMut(PartRef<'_>),
    ) {
        let mut cursor = start;
        // この文より前に始まるルビは、前の文までで使ったか、切れ目をまたいでいる。
        while self.next < self.items.len() && self.items[self.next].0 < start {
            self.next += 1;
        }
        while self.next < self.items.len() && self.items[self.next].0 < end {
            let (ruby_start, ruby_end, reading) = &self.items[self.next];
            self.next += 1;
            if *ruby_start < cursor || *ruby_end > end || *ruby_start >= *ruby_end {
                continue;
            }
            if cursor < *ruby_start {
                visit(PartRef::Text(&chars[cursor..*ruby_start]));
            }
            visit(PartRef::Ruby {
                base: &chars[*ruby_start..*ruby_end],
                reading,
            });
            cursor = *ruby_end;
        }
        if cursor < end {
            visit(PartRef::Text(&chars[cursor..end]));
        }
    }
}

/// 文の切れ目を集める。字も数字もない切れ（記号やダッシュ、括弧だけ）は、そのままでは文にしない。
/// 同じ段落に前の文があればそれに付け、段落の頭にあれば次の文の頭に付け、
/// 段落にほかの文が無ければ、その切れだけで 1 つの文にする（強調する範囲が本文を覆うように）。
/// 文は 1 つ遅らせて渡す（あとに続く字の無い切れが、前の文に付くことがあるため）。
struct Spans<'a, 'f> {
    chars: &'a [char],
    emit: &'f mut dyn FnMut(usize, usize) -> bool,
    /// まだ渡していない、段落の中の最後の文。
    pending: Option<(usize, usize)>,
    /// 今の段落で、文をもう積んだか。前の文との間に改行があるかを、なめて調べない。
    in_paragraph: bool,
    /// 今の段落の頭にある、字の無い切れ。次の文が来たら、その頭に付ける。
    head: Option<(usize, usize)>,
    /// `emit` が止めるよう答えたか。
    stopped: bool,
}

impl Spans<'_, '_> {
    fn give(&mut self, span: (usize, usize)) {
        if !self.stopped && !(self.emit)(span.0, span.1) {
            self.stopped = true;
        }
    }

    fn push(&mut self, from: usize, to: usize) {
        let mut from = from;
        let mut to = to;
        // 前後の空白と、見えない字を除く。
        while from < to && is_blank(self.chars[from]) {
            from += 1;
        }
        while to > from && is_blank(self.chars[to - 1]) {
            to -= 1;
        }
        if from >= to {
            return;
        }
        if !self.chars[from..to].iter().any(|c| c.is_alphanumeric()) {
            if self.in_paragraph {
                if let Some(last) = self.pending.as_mut() {
                    last.1 = to;
                }
            } else {
                let head = self.head.get_or_insert((from, to));
                head.1 = to;
            }
            return;
        }
        if let Some((head_from, _)) = self.head.take() {
            from = head_from;
        }
        if let Some(previous) = self.pending.replace((from, to)) {
            self.give(previous);
        }
        self.in_paragraph = true;
    }

    /// 段落が終わる。頭の字の無い切れが次の文に付かなかったときは、それだけで 1 つの文にする。
    fn end_paragraph(&mut self) {
        if let Some(last) = self.pending.take() {
            self.give(last);
        }
        if let Some(head) = self.head.take() {
            self.give(head);
        }
        self.in_paragraph = false;
    }
}

/// 文の前後から除く字か。空白と、Unicode の Default_Ignorable_Code_Point を持つ字
/// （幅の無い空白、方向の制御、異体字セレクタ、結合書記素結合子など）。
fn is_blank(c: char) -> bool {
    c.is_whitespace() || is_default_ignorable(c)
}

/// Unicode の Default_Ignorable_Code_Point を持つ字か（DerivedCoreProperties.txt の範囲）。
pub(crate) fn is_default_ignorable(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{34F}'
            | '\u{61C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFF8}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// 文の終わりの記号か（`。！？!?` と、小数点と点の連なりを除く `.`）。
fn is_sentence_end(chars: &[char], i: usize) -> bool {
    match chars[i] {
        '。' | '！' | '？' | '!' | '?' => true,
        '.' => {
            let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
            let next_digit = chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
            let next_dot = chars.get(i + 1) == Some(&'.');
            !(prev_digit && next_digit) && !next_dot
        }
        _ => false,
    }
}

/// 位置 `i` の字が括弧として数える開きか。
fn opens_at(chars: &[char], i: usize) -> bool {
    is_open_bracket(chars[i]) && !is_apostrophe(chars, i)
}

/// 位置 `i` の字が括弧として数える閉じか。
fn closes_at(chars: &[char], i: usize) -> bool {
    is_close_bracket(chars[i]) && !is_apostrophe(chars, i)
}

/// 前後がどちらも ASCII の英数字の `’`、`‘` は、英文のアポストロフィで括弧ではない。
/// 仮名や漢字にはさまれた `’` は、日本語の引用の閉じなので括弧のままにする。
fn is_apostrophe(chars: &[char], i: usize) -> bool {
    matches!(chars[i], '’' | '‘')
        && i > 0
        && chars[i - 1].is_ascii_alphanumeric()
        && chars.get(i + 1).is_some_and(|c| c.is_ascii_alphanumeric())
}

/// 本文を文に切り、空白を除いた `[開始, 終了)` の字の位置を返す。
///
/// 文末の記号で切るのは、括弧の外にいるときだけにする。括弧は段落ごとに先に見て、
/// その段落のうちに閉じない開き括弧は数えない（閉じ忘れが、あとの文をまとめてしまわないように）。
/// どの字も 1 回ずつ見るので、長さに比例した時間で終わる。文は 1 つずつ `emit` に渡し
/// （文の一覧は作らない）、`emit` が `false` を返したら、そこで止める。
fn split_sentences(chars: &[char], max_chars: usize, emit: &mut dyn FnMut(usize, usize) -> bool) {
    let counted = counted_open_brackets(chars);
    let mut spans = Spans {
        chars,
        emit,
        pending: None,
        in_paragraph: false,
        head: None,
        stopped: false,
    };
    let mut start = 0usize;
    let mut i = 0usize;
    let mut depth = 0usize;
    // 閉じ括弧の並びを飛ばして、その手前の字が文末の記号か。
    let mut after_end_mark = false;
    while i < chars.len() && !spans.stopped {
        let c = chars[i];
        if c == '\n' {
            spans.push(start, i);
            spans.end_paragraph();
            start = i + 1;
            i += 1;
            depth = 0;
            after_end_mark = false;
            continue;
        }
        if counted[i] {
            depth += 1;
        } else if closes_at(chars, i) {
            if depth > 0 {
                depth -= 1;
                // 括弧の中の文末の記号では切らず、括弧を閉じたところで切る。
                // 「『はい。』」のように括弧が続くときも、手前の字は 1 回ずつ引き継いでいる。
                if depth == 0 && after_end_mark {
                    let end = absorb(chars, i + 1);
                    spans.push(start, end);
                    start = end;
                    i = end;
                    after_end_mark = false;
                    continue;
                }
            }
            // 閉じ括弧は手前の字の判定を変えない。
            i += 1;
            continue;
        }
        if depth == 0 && is_sentence_end(chars, i) {
            let end = absorb(chars, i + 1);
            spans.push(start, end);
            start = end;
            i = end;
            after_end_mark = false;
            continue;
        }
        after_end_mark = is_sentence_end(chars, i);
        // 長すぎる文は、上限を超えたあとの最初の読点で切る。
        if i - start >= max_chars && matches!(c, '、' | '，' | ',' | '；' | ';') {
            spans.push(start, i + 1);
            start = i + 1;
            after_end_mark = false;
        }
        i += 1;
    }
    if !spans.stopped {
        spans.push(start, chars.len());
        spans.end_paragraph();
    }
}

/// 数える開き括弧の位置。段落の終わりまでに閉じない開き括弧は数えない。
/// 段落を後ろからなめ、閉じ括弧の数だけ手前の開き括弧を数える。前からスタックで対を取るのと同じ対で、
/// 括弧の数に比例するメモリは使わない。閉じ括弧は、開きと種類が違っても対にする。
fn counted_open_brackets(chars: &[char]) -> Vec<bool> {
    let mut counted = vec![false; chars.len()];
    let mut closers = 0usize;
    for i in (0..chars.len()).rev() {
        if chars[i] == '\n' {
            // ここから前は前の段落。あとの段落の閉じ括弧は持ち越さない。
            closers = 0;
        } else if closes_at(chars, i) {
            closers += 1;
        } else if opens_at(chars, i) && closers > 0 {
            counted[i] = true;
            closers -= 1;
        }
    }
    counted
}

/// 文末の記号のあとに続く、閉じ括弧や重ねた記号を文に含めた終わりの位置。
/// 半角の引用符は、続くのが空白か段落の終わりか閉じる記号のときだけ含め、
/// 次の文を始める引用符を取り込まない。
fn absorb(chars: &[char], mut end: usize) -> usize {
    while end < chars.len() {
        let c = chars[end];
        let takes = closes_at(chars, end)
            || is_end_mark(c)
            || (matches!(c, '"' | '\'')
                && chars.get(end + 1).is_none_or(|&next| {
                    next.is_whitespace()
                        || is_close_bracket(next)
                        || is_end_mark(next)
                        || matches!(next, '"' | '\'')
                }));
        if !takes {
            break;
        }
        end += 1;
    }
    end
}

/// XML 1.0 の `Char` に入る字だけを残して、マークアップの記号を実体にして `out` に足す。
fn push_escaped(out: &mut String, chars: impl Iterator<Item = char>) {
    for c in chars {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' | '\t' => out.push(c),
            '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}' => {
                out.push(c)
            }
            _ => {}
        }
    }
}

impl<'a> crate::book::Chapter<'a> {
    /// Splits the chapter into sentences to read aloud.
    ///
    /// Sentences end at `。！？` and their ASCII forms, and at a paragraph break;
    /// closing quotes and brackets stay with their sentence, a decimal point
    /// and a run of dots do not end one, and a sentence inside `「」『』（）` is not
    /// split at a full stop inside it, so `「はい。いいえ。」と彼は言った。` gives
    /// `「はい。いいえ。」` and `と彼は言った。`. A sentence longer than
    /// [`SpeechOptions::max_segment_chars`] is split at the next comma.
    ///
    /// A stretch with no letter or digit in it (a paragraph of only dashes or
    /// asterisks, say, or `「……」`) is not a sentence of its own when a sentence
    /// can take it: it is added to the sentence before it in the same paragraph,
    /// or else to the head of the next sentence of the paragraph. A paragraph
    /// with nothing else gives that stretch alone as one sentence, so that its
    /// range still covers the text and can be highlighted. A stretch of only
    /// spaces and invisible characters (such as U+200B) gives nothing.
    ///
    /// `options.from` and `options.to` limit the sentences: a chapter wholly
    /// before `from` or after `to` gives none, and a position in an earlier or
    /// later chapter does not cut this one. Within the chapter the sentences
    /// from the one that holds `from` to the last one that starts before `to`
    /// are read, so `from == to` gives the sentence that holds that position
    /// (nothing when it is the first position of a sentence, which starts at
    /// `to`).
    ///
    /// A call gives a limited number of sentences, and
    /// [`SpeechSegments::truncated`] says when the chapter has more.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn speech_segments(self, options: &SpeechOptions) -> Result<SpeechSegments> {
        crate::book::guard(|| segments_without(self.book, self.index, options, &[]))
    }
}

impl<'a> crate::book::Chapter<'a> {
    /// SSML 1.1 for the chapter. Each sentence is an `<s>` in the chapter's
    /// `<p>`, with a pause after it and (by default) a `<mark>` before it. With
    /// [`RubyHandling::Reading`] a ruby is written as `<sub alias="reading">base
    /// text</sub>`.
    ///
    /// A chapter without a sentence to read gives a document without a `<p>`, and
    /// [`Ssml::marks`] is then empty. A call gives a limited number of sentences, and
    /// [`Ssml::truncated`] says when the chapter has more.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn ssml(self, options: &SsmlOptions) -> Result<Ssml> {
        chapter_ssml(self.book, self.index, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};
    use crate::html::parse_chapter_without_relations;

    fn chapter(href: &str, xhtml: &str, linear: bool) -> ChapterPart {
        ChapterPart {
            href: href.to_string(),
            xhtml: xhtml.to_string().into(),
            linear,
            ..Default::default()
        }
    }

    fn book_of(xhtml: &str) -> Book {
        BookParts {
            chapters: vec![chapter("OEBPS/chap1.xhtml", xhtml, true)],
            ..Default::default()
        }
        .into_book()
    }

    #[test]
    fn sentences_carry_their_language_and_are_found_by_position() {
        let mut book = book_of(
            "<html><body><p lang=\"en\">Hello. World.</p><p>日本語です。<span lang=\"\">不明。</span></p>\
             <p xml:lang=\"fr\">Bonjour.</p></body></html>",
        );
        book.metadata.language = Some("ja".to_string());
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        let languages: Vec<_> = segments.iter().map(|s| s.language.as_deref()).collect();
        assert_eq!(
            languages,
            [Some("en"), Some("en"), Some("ja"), None, Some("fr")]
        );
        let length = crate::book::chapter_plain_text(&book.chapters[0])
            .chars()
            .count();
        for at in 0..=length + 1 {
            let found = book
                .sentence_range_at(BookPosition::new(0, CharOffset::new(at)))
                .unwrap();
            let taken = CharOffset::new(at.min(length - 1));
            let held = segments
                .iter()
                .map(|s| s.range)
                .find(|r| r.range().contains(taken));
            assert_eq!(found, held, "{at}");
        }
        assert_eq!(
            book.sentence_range_at(BookPosition::new(1, CharOffset::new(0)))
                .unwrap(),
            None
        );

        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(
            ssml.text
                .contains("<s><lang xml:lang=\"en\">Hello.</lang></s>"),
            "{}",
            ssml.text
        );
        assert!(ssml.text.contains("<s>日本語です。</s>"), "{}", ssml.text);
        assert!(ssml.text.contains("<s>不明。</s>"), "{}", ssml.text);
        let options = SsmlOptions {
            language: Some("EN".to_string()),
            ..SsmlOptions::default()
        };
        let ssml = chapter_ssml(&book, 0, &options).unwrap();
        assert!(ssml.text.contains("<s>Hello.</s>"), "{}", ssml.text);
        assert!(ssml.text.contains("<s>日本語です。</s>"), "{}", ssml.text);
        assert!(
            ssml.text
                .contains("<s><lang xml:lang=\"fr\">Bonjour.</lang></s>"),
            "{}",
            ssml.text
        );
    }

    #[test]
    fn a_given_language_stands_for_the_book_and_the_roots_of_chapters() {
        let japanese = "<html lang=\"ja\"><body><p>本の言語。</p>\
            <p lang=\"fr\">Bonjour.</p></body></html>";
        let german = "<html><body xml:lang=\"de\"><p>Hallo.</p></body></html>";
        let book = BookParts {
            chapters: vec![
                chapter("a.xhtml", japanese, true),
                chapter("b.xhtml", german, true),
            ],
            ..Default::default()
        }
        .into_book();
        let english = SsmlOptions {
            language: Some("en".to_string()),
            ..SsmlOptions::default()
        };
        let ssml = book.ssml(&english).unwrap().text;
        assert!(ssml.contains("<s>本の言語。</s>"), "{ssml}");
        assert!(ssml.contains("<s>Hallo.</s>"), "{ssml}");
        assert!(
            ssml.contains("<lang xml:lang=\"fr\">Bonjour.</lang>"),
            "{ssml}"
        );

        // Without one, each root holds in its chapter.
        let ssml = book.ssml(&SsmlOptions::default()).unwrap().text;
        assert!(ssml.contains("<s>本の言語。</s>"), "{ssml}");
        assert!(
            ssml.contains("<lang xml:lang=\"de\">Hallo.</lang>"),
            "{ssml}"
        );
        let german = book
            .chapter(1)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(german[0].language.as_deref(), Some("de"));
    }

    #[test]
    fn ssml_wraps_only_a_language_that_is_another_one() {
        let mut book = book_of(
            "<html><body><p>本の言語。</p><p lang=\"en\">English.</p>\
             <p lang=\"a&quot;&lt;&amp;\">Odd.</p></body></html>",
        );
        book.metadata.language = Some("ja".to_string());
        let ssml = |language: &str| {
            let options = SsmlOptions {
                language: Some(language.to_string()),
                ..SsmlOptions::default()
            };
            chapter_ssml(&book, 0, &options).unwrap().text
        };
        // A given language corrects the book's: text without its own takes it.
        assert!(ssml("fr").contains("<s>本の言語。</s>"));
        assert!(ssml("fr").contains("<lang xml:lang=\"en\">English.</lang>"));
        assert!(ssml("en-US").contains("<s>English.</s>"));
        assert!(ssml("eng").contains("<lang xml:lang=\"en\">"));
        assert!(ssml("ja").contains("<lang xml:lang=\"a&quot;&lt;&amp;\">Odd.</lang>"));

        book.metadata.language = Some(String::new());
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(segments[0].language, None);
        assert_eq!(segments[1].language.as_deref(), Some("en"));
    }

    fn texts(segments: &[SpeechSegment]) -> Vec<&str> {
        segments.iter().map(|s| s.text.as_str()).collect()
    }

    /// The sentence spans of `chars`, as the splitter gives them.
    fn spans_of(chars: &[char], max: usize) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        split_sentences(chars, max, &mut |a, b| {
            spans.push((a, b));
            true
        });
        spans
    }

    fn split(plain: &str) -> Vec<String> {
        let chars: Vec<char> = plain.chars().collect();
        spans_of(&chars, DEFAULT_MAX_SEGMENT_CHARS)
            .into_iter()
            .map(|(a, b)| chars[a..b].iter().collect())
            .collect()
    }

    /// The `spoken` strings of the sentences of `chars` with `readings`
    /// handed in, the way `speech_segments` makes them, and whether the
    /// `limit` stopped the reading.
    fn spoken_in(
        chars: &[char],
        readings: Vec<(usize, usize, String)>,
        from: Option<usize>,
        limit: usize,
    ) -> (Vec<String>, bool) {
        let mut spoken = Vec::new();
        let truncated = each_sentence(
            chars,
            &[],
            readings,
            120,
            (from, None),
            limit,
            &mut |chars, a, b, _, r| {
                let mut one = String::new();
                r.visit(chars, a, b, &mut |part| match part {
                    PartRef::Text(text) => one.extend(text),
                    PartRef::Ruby { reading, .. } => one.push_str(reading),
                });
                spoken.push(one);
            },
        );
        (spoken, truncated)
    }

    #[test]
    fn speech_sentence_splitting() {
        assert_eq!(
            split("海が見えた。「行こう！」と彼は言った。値は3.5倍である。次は…まだ続く。\n新しい段落です"),
            vec![
                "海が見えた。",
                "「行こう！」",
                "と彼は言った。",
                "値は3.5倍である。",
                "次は…まだ続く。",
                "新しい段落です",
            ]
        );
        let segments = book_of("<p>海が見えた。「行こう！」と彼は言った。</p>")
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        // Offsets map back to the plain text.
        assert_eq!(segments[1].range.range().start(), CharOffset::new(6));
        assert_eq!(segments[1].range.chapter_index(), 0);
        for segment in &segments {
            assert_eq!(segment.range.len(), segment.text.chars().count());
        }
    }

    #[test]
    fn brackets_are_not_split_inside_and_close_a_sentence_after_an_end_mark() {
        assert_eq!(
            split("「はい。いいえ。」と彼は言った。"),
            vec!["「はい。いいえ。」", "と彼は言った。"]
        );
        // A bracket that does not end in a mark continues the sentence.
        assert_eq!(
            split("彼は（来た。行った）と書いた。"),
            vec!["彼は（来た。行った）と書いた。"]
        );
        assert_eq!(
            split("「彼は『はい。』と言った」と聞いた。"),
            vec!["「彼は『はい。』と言った」と聞いた。"]
        );
        // The inner bracket closes in the middle of the outer one.
        assert_eq!(
            split("「『はい。』」と言った。"),
            vec!["「『はい。』」", "と言った。"]
        );
        // A bracket that never closes does not swallow the next paragraph.
        assert_eq!(split("「はい。\n次です。"), vec!["「はい。", "次です。"]);
        // Closing brackets with nothing open are only absorbed.
        assert_eq!(split("言った。」次。"), vec!["言った。」", "次。"]);
    }

    #[test]
    fn a_long_sentence_is_split_at_a_comma_even_inside_brackets() {
        let long = format!("「{}、{}。」", "あ".repeat(130), "い".repeat(5));
        let parts = split(&long);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts[0].ends_with('、'));
        let options = SpeechOptions {
            max_segment_chars: 3,
            ..SpeechOptions::default()
        };
        let segments = book_of("<p>あいうえ、おかき、くけこ。</p>")
            .chapter(0)
            .unwrap()
            .speech_segments(&options)
            .unwrap()
            .segments;
        assert_eq!(texts(&segments), vec!["あいうえ、", "おかき、", "くけこ。"]);
    }

    #[test]
    fn ruby_is_read_by_its_reading_unless_the_base_is_asked_for() {
        let book = book_of(
            "<html><body><p>朝が来た。鳥が鳴く！</p><p><ruby>漢字<rt>かんじ</rt></ruby>を書く。本<ruby>気<rt>マジ</rt></ruby>だ。</p></body></html>",
        );
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(
            texts(&segments),
            vec!["朝が来た。", "鳥が鳴く！", "漢字を書く。", "本気だ。"]
        );
        let spoken: Vec<&str> = segments.iter().map(|s| s.spoken.as_str()).collect();
        assert_eq!(
            spoken,
            vec!["朝が来た。", "鳥が鳴く！", "かんじを書く。", "本マジだ。"]
        );
        let base = SpeechOptions {
            ruby: RubyHandling::Base,
            ..SpeechOptions::default()
        };
        for segment in book
            .chapter(0)
            .unwrap()
            .speech_segments(&base)
            .unwrap()
            .segments
        {
            assert_eq!(segment.spoken, segment.text);
        }
    }

    #[test]
    fn a_ruby_without_a_reading_is_read_as_its_base() {
        let book = book_of("<p><ruby>漢字<rt></rt></ruby>を<ruby>書<rt> </rt></ruby>く。</p>");
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(segments[0].spoken, "漢字を書く。");
    }

    #[test]
    fn ssml_wraps_each_sentence_and_puts_the_reading_in_a_sub_alias() {
        let book = book_of(
            "<html><body><p>朝が来た。鳥が鳴く！</p><p><ruby>漢字<rt>かんじ</rt></ruby>を書く。</p></body></html>",
        );
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(ssml.text.contains("xml:lang=\"ja\""));
        assert!(ssml.text.contains("<s>朝が来た。</s>"));
        assert!(ssml.text.contains("<s>鳥が鳴く！</s>"));
        assert!(
            ssml.text
                .contains("<s><sub alias=\"かんじ\">漢字</sub>を書く。</s><break time=\"300ms\"/>"),
            "{}",
            ssml.text
        );
        assert!(!ssml.text.contains("<s>漢字を書く。"));
        let whole = book.ssml(&SsmlOptions::default()).unwrap();
        assert!(whole.text.contains("<p>"));
        assert!(whole.text.contains("<s>朝が来た。</s>"));
        let base = SsmlOptions {
            speech: SpeechOptions {
                ruby: RubyHandling::Base,
                ..SpeechOptions::default()
            },
            ..SsmlOptions::default()
        };
        let plain = chapter_ssml(&book, 0, &base).unwrap();
        assert!(plain.text.contains("<s>漢字を書く。</s>"), "{}", plain.text);
        assert!(!plain.text.contains("かんじ"));
        let missing = chapter_ssml(&book, 9, &SsmlOptions::default()).unwrap();
        assert_eq!(missing, Ssml::default());
        assert!(missing.text.is_empty() && missing.marks.is_empty());
    }

    #[test]
    fn the_alias_and_the_text_are_escaped_including_quotes() {
        let book = book_of("<p><ruby>甲<rt>a\"b'c&lt;d</rt></ruby>＆&lt;乙&gt;。</p>");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(
            ssml.text
                .contains("<sub alias=\"a&quot;b&apos;c&lt;d\">甲</sub>＆&lt;乙&gt;。"),
            "{}",
            ssml.text
        );
        // The whole document is well-formed XML for a parser that only
        // knows the five predefined entities.
        assert_well_formed(&ssml.text);
        assert_eq!(ssml.text.matches("<sub ").count(), 1);
    }

    #[test]
    fn ssml_escapes_markup_and_skips_chapters_outside_the_reading_flow() {
        let mut book = book_of("<html><body><p>A &amp; B &lt;c&gt;。</p></body></html>");
        book.metadata.language = Some("en\"x".to_string());
        book.chapters.push(chapter(
            "OEBPS/chap2.xhtml",
            "<html><body><p>除く章。</p></body></html>",
            false,
        ));
        let whole = book.ssml(&SsmlOptions::default()).unwrap();
        assert!(
            whole.text.contains("<s>A &amp; B &lt;c&gt;。</s>"),
            "{}",
            whole.text
        );
        assert!(
            whole.text.contains("xml:lang=\"en&quot;x\""),
            "{}",
            whole.text
        );
        assert!(!whole.text.contains("除く章"));
        let mut options = SsmlOptions::default();
        options.speech.non_linear = NonLinear::InFlow;
        assert!(book.ssml(&options).unwrap().text.contains("除く章"));
        // A chapter named on its own is read whatever its flow.
        assert!(chapter_ssml(&book, 1, &SsmlOptions::default())
            .unwrap()
            .text
            .contains("除く章"));
        options.language = Some("en".to_string());
        assert!(book
            .ssml(&options)
            .unwrap()
            .text
            .contains("xml:lang=\"en\""));
    }

    #[test]
    fn a_cancelled_ssml_is_an_error() {
        let book = book_of("<p>一つ。</p>");
        let cancel = CancelToken::new();
        let options = SsmlOptions::default();
        assert_eq!(
            book.ssml_with(&options, &cancel).unwrap(),
            book.ssml(&options).unwrap()
        );
        cancel.cancel();
        let error = book.ssml_with(&options, &cancel).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::Cancelled);
    }

    #[test]
    fn marks_name_each_sentence_and_locate_it_in_the_text_and_the_ssml() {
        let mut book = book_of("<p>一つ。<ruby>二<rt>に</rt></ruby>つ。</p><p>三つ。</p>");
        book.chapters
            .push(chapter("c2.xhtml", "<p>四つ。</p>", true));
        let ssml = book.ssml(&SsmlOptions::default()).unwrap();
        let names: Vec<&str> = ssml.marks.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["0:0", "0:3", "0:7", "1:0"]);
        for mark in &ssml.marks {
            assert!(
                ssml.text
                    .contains(&format!("<mark name=\"{}\"/>", mark.name)),
                "{}",
                ssml.text
            );
            let element = &ssml.text[mark.ssml_bytes.clone()];
            assert!(
                element.starts_with("<s>") && element.ends_with("</s>"),
                "{element}"
            );
        }
        assert!(ssml.text[ssml.marks[1].ssml_bytes.clone()].contains("<sub alias=\"に\">二</sub>"));
        assert_eq!(ssml.marks[2].range.range().start(), CharOffset::new(7));
        // The marks are the same sentences as the segments.
        let segments: Vec<_> = (0..2)
            .flat_map(|i| {
                book.chapter(i)
                    .unwrap()
                    .speech_segments(&SpeechOptions::default())
                    .unwrap()
                    .segments
            })
            .collect();
        let ranges: Vec<_> = ssml.marks.iter().map(|m| m.range).collect();
        assert_eq!(ranges, segments.iter().map(|s| s.range).collect::<Vec<_>>());
        // Without marks or breaks the document has neither, and the byte
        // ranges still point at the sentences.
        let bare = SsmlOptions {
            marks: false,
            sentence_break_ms: 0,
            ..SsmlOptions::default()
        };
        let bare = book.ssml(&bare).unwrap();
        assert!(!bare.text.contains("<mark") && !bare.text.contains("<break"));
        assert_eq!(bare.marks.len(), 4);
        assert!(bare.text[bare.marks[3].ssml_bytes.clone()].contains("四つ。"));
    }

    #[test]
    fn from_and_to_choose_the_sentences_and_the_chapters() {
        let mut book = book_of("<p>一つ。二つ。三つ。</p>");
        book.chapters
            .push(chapter("c2.xhtml", "<p>四つ。五つ。</p>", true));
        let at = |chapter, offset| Some(BookPosition::new(chapter, CharOffset::new(offset)));
        let read = |chapter, from, to| {
            let options = SpeechOptions {
                from,
                to,
                ..SpeechOptions::default()
            };
            book.chapter(chapter)
                .unwrap()
                .speech_segments(&options)
                .unwrap()
                .segments
                .iter()
                .map(|s| s.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(read(0, None, None), vec!["一つ。", "二つ。", "三つ。"]);
        // The sentence that holds `from` is the first one.
        assert_eq!(read(0, at(0, 4), None), vec!["二つ。", "三つ。"]);
        assert_eq!(read(0, at(0, 3), None), vec!["二つ。", "三つ。"]);
        assert_eq!(read(0, at(0, 2), None), vec!["一つ。", "二つ。", "三つ。"]);
        // Sentences that start before `to` are read to their end.
        assert_eq!(read(0, None, at(0, 4)), vec!["一つ。", "二つ。"]);
        assert_eq!(read(0, None, at(0, 3)), vec!["一つ。"]);
        assert_eq!(read(0, at(0, 4), at(0, 5)), vec!["二つ。"]);
        // `from` after this chapter, or `to` before it: nothing.
        assert!(read(0, at(1, 0), None).is_empty());
        assert!(read(1, None, at(0, 99)).is_empty());
        // `from` before this chapter, `to` after it: to the chapter's edges.
        assert_eq!(read(1, at(0, 4), at(2, 0)), vec!["四つ。", "五つ。"]);
        assert_eq!(read(1, at(1, 0), None), vec!["四つ。", "五つ。"]);
        // The same holds for SSML: chapters outside get no `<p>`.
        let options = SsmlOptions {
            speech: SpeechOptions {
                from: at(1, 3),
                ..SpeechOptions::default()
            },
            ..SsmlOptions::default()
        };
        let ssml = book.ssml(&options).unwrap();
        assert_eq!(ssml.text.matches("<p>").count(), 1);
        assert!(!ssml.text.contains("一つ") && ssml.text.contains("五つ。"));
        assert!(!ssml.text.contains("四つ。"), "{}", ssml.text);
        assert_eq!(chapter_ssml(&book, 0, &options).unwrap().marks.len(), 0);
    }

    #[test]
    fn an_empty_or_broken_chapter_gives_no_sentences() {
        let book = book_of("");
        assert!(book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments
            .is_empty());
        assert!(book.chapter(3).is_none());
        // No sentence means no `<p>`, the same for one chapter and the book.
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(!ssml.text.contains("<p>") && ssml.marks.is_empty());
        assert_well_formed(&ssml.text);
        assert_eq!(
            ssml.text,
            book.ssml(&SsmlOptions::default()).unwrap().text,
            "{}",
            ssml.text
        );
        // Markup that is not a document at all does not panic either.
        for broken in ["<p>あ<ruby>い", "<<>><p", "&&&;;;", "\u{0}\u{1}"] {
            let book = book_of(broken);
            let _ = book
                .chapter(0)
                .unwrap()
                .speech_segments(&SpeechOptions::default())
                .unwrap()
                .segments;
            assert_well_formed(
                &chapter_ssml(&book, 0, &SsmlOptions::default())
                    .unwrap()
                    .text,
            );
        }
    }

    /// A small check that a document is well-formed XML 1.0: every character
    /// is allowed, `&` starts one of the five predefined entities, `<` only
    /// opens a tag, attribute values are quoted, and the tags nest.
    fn assert_well_formed(xml: &str) {
        for c in xml.chars() {
            let allowed = matches!(c, '\t' | '\n' | '\r')
                || ('\u{20}'..='\u{D7FF}').contains(&c)
                || ('\u{E000}'..='\u{FFFD}').contains(&c)
                || c >= '\u{10000}';
            assert!(allowed, "{:?} is not an XML character", c);
        }
        let mut stack: Vec<String> = Vec::new();
        let mut rest = xml;
        while let Some(at) = rest.find(['<', '&']) {
            let (before, after) = rest.split_at(at);
            assert!(!before.contains('>') || stack.is_empty(), "{before:?}");
            if let Some(entity) = after.strip_prefix('&') {
                assert!(
                    ["amp;", "lt;", "gt;", "quot;", "apos;"]
                        .iter()
                        .any(|e| entity.starts_with(e)),
                    "{after:.20}"
                );
                rest = entity;
                continue;
            }
            let end = after.find('>').unwrap_or_else(|| panic!("{after:.20}"));
            let tag = &after[1..end];
            // A `>` inside an attribute value would end the tag early; values are escaped.
            assert!(!tag.contains('<'), "{tag}");
            assert_eq!(tag.matches('"').count() % 2, 0, "{tag}");
            // Attribute values hold only the predefined entities too.
            for (at, _) in tag.match_indices('&') {
                assert!(
                    ["&amp;", "&lt;", "&gt;", "&quot;", "&apos;"]
                        .iter()
                        .any(|e| tag[at..].starts_with(e)),
                    "{tag}"
                );
            }
            if tag.starts_with('?') {
                assert!(tag.ends_with('?'), "{tag}");
            } else if let Some(name) = tag.strip_prefix('/') {
                assert_eq!(stack.pop().as_deref(), Some(name), "{tag}");
            } else {
                let name: String = tag.chars().take_while(|c| !" /".contains(*c)).collect();
                assert!(!name.is_empty(), "{tag}");
                if !tag.ends_with('/') {
                    stack.push(name);
                }
            }
            rest = &after[end + 1..];
        }
        assert!(stack.is_empty(), "{stack:?}");
    }

    #[test]
    fn broken_input_still_gives_a_well_formed_document() {
        let bad_chars = "\u{FFFE}\u{FFFF}\u{1}\u{8}\u{B}\u{C}\u{1F}";
        let html = format!(
            "<p>a{bad_chars}b &amp; <c> \"q\" 'r' &lt;x&gt;。<ruby>甲<rt>\"{bad_chars}<z>&amp;\n\t'</rt></ruby>乙。</p>"
        );
        let mut book = book_of(&html);
        book.metadata.language = Some(format!("j\"a<{bad_chars}&"));
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert_well_formed(&ssml.text);
        assert!(!ssml.text.contains('\u{FFFE}') && !ssml.text.contains('\u{FFFF}'));
        assert_well_formed(&book.ssml(&SsmlOptions::default()).unwrap().text);
        let mut escaped = String::new();
        push_escaped(
            &mut escaped,
            "a\u{FFFE}b\u{FFFF}c\u{1}d\u{10FFFF}e\u{D7FF}".chars(),
        );
        assert_eq!(escaped, "abcd\u{10FFFF}e\u{D7FF}");
        // The checker itself refuses what it should.
        for bad in [
            "<a>",
            "<a></b>",
            "x & y",
            "<a b=\"c></a>",
            "a\u{FFFF}",
            "<a b=\"x&y\"></a>",
            "<a b=\"&#1;\"></a>",
        ] {
            assert!(
                std::panic::catch_unwind(|| assert_well_formed(bad)).is_err(),
                "{bad}"
            );
        }
    }

    /// Fails when the time of `work` grows like the square of the size of
    /// its input. `input` builds an input of the given size, which `work`
    /// reads; `largest` is the size of the larger of the two inputs timed,
    /// and each timing runs `work` `times` times so that it is long enough
    /// to compare.
    fn in_linear_time<I>(
        label: &str,
        largest: usize,
        times: usize,
        input: impl Fn(usize) -> I,
        mut work: impl FnMut(&I, usize),
    ) {
        use crate::test_scaling::{assert_not_quadratic, repeat_timed, Stopwatch, SIZE_FACTOR};
        assert_not_quadratic(label, largest / SIZE_FACTOR, |n| {
            let input = input(n);
            repeat_timed(times, || {
                let begin = Stopwatch::start();
                work(&input, n);
                begin.elapsed()
            })
        });
    }

    #[test]
    fn a_long_run_of_closing_brackets_is_split_in_linear_time() {
        let shapes: [fn(usize) -> String; 6] = [
            |n| "」".repeat(n),
            |n| format!("あ。{}", "」".repeat(n)),
            |n| format!("「「は。{}い", "』".repeat(n)),
            |n| format!("{}い。{}う。", "「".repeat(n), "」".repeat(n)),
            |n| format!("{}い。", "（".repeat(n)),
            |n| format!("{}\n{}", "「は。".repeat(n / 3), "」".repeat(n)),
        ];
        for (at, shape) in shapes.into_iter().enumerate() {
            in_linear_time(
                &format!("closing brackets {at}"),
                200_000,
                8,
                |n| shape(n).chars().collect::<Vec<char>>(),
                |chars, _| {
                    for (a, b) in spans_of(chars, 120) {
                        assert!(a < b && b <= chars.len());
                    }
                },
            );
        }
        // 17 levels deep and more still close at the outermost bracket.
        let deep = format!("{}はい。{}と言う。", "「".repeat(40), "」".repeat(40));
        assert_eq!(
            split(&deep),
            vec![
                format!("{}はい。{}", "「".repeat(40), "」".repeat(40)),
                "と言う。".to_string()
            ]
        );
    }

    #[test]
    fn stretches_without_letters_after_a_long_space_are_split_in_linear_time() {
        // A long run of blanks, then many paragraphs of marks only: each
        // mark used to be looked for again from the end of the last
        // sentence.
        // The first is the shape that took the longest: half a million blanks
        // and half a million paragraphs of a mark.
        type Shape = (usize, fn(usize, String) -> String);
        let shapes: [Shape; 5] = [
            (500_000, |n, spaces| {
                format!("あ。{spaces}{}", "\n＊".repeat(n))
            }),
            (100_000, |n, spaces| {
                format!("あ。{spaces}{}", "\n＊\n".repeat(n / 2))
            }),
            (100_000, |n, spaces| {
                format!("あ。{spaces}{}", "＊\n".repeat(n))
            }),
            (100_000, |n, spaces| format!("{spaces}{}", "＊　".repeat(n))),
            (100_000, |n, _| format!("あ。{}", "＊".repeat(n))),
        ];
        for (at, (largest, shape)) in shapes.into_iter().enumerate() {
            in_linear_time(
                &format!("marks after blanks {at}"),
                largest,
                4,
                |n| shape(n, "　".repeat(n)).chars().collect::<Vec<char>>(),
                |chars, _| {
                    let spans = spans_of(chars, 120);
                    assert!(!spans.is_empty());
                    for &(a, b) in &spans {
                        assert!(a < b && b <= chars.len());
                    }
                },
            );
        }
        // The same shape through the public function, with `<br/>`.
        in_linear_time(
            "marks on lines of their own",
            10_000,
            4,
            |n| {
                book_of(&format!(
                    "<p>あ。{}{}</p>",
                    "&#160;".repeat(n),
                    "<br/>＊".repeat(n)
                ))
            },
            |book, n| {
                let segments = book
                    .chapter(0)
                    .unwrap()
                    .speech_segments(&SpeechOptions::default())
                    .unwrap()
                    .segments;
                assert_eq!(segments.len(), n + 1);
            },
        );
    }

    #[test]
    fn sentences_are_matched_to_readings_in_one_pass_over_a_chapter() {
        // The step from the parsed text to the sentences, with the readings
        // handed in, so that the time of parsing the HTML is not in the bound
        // and a search for readings that starts over for each sentence is.
        let input = |n: usize| {
            let chars: Vec<char> = "漢字。".repeat(n).chars().collect();
            let readings: Vec<(usize, usize, String)> = (0..n)
                .map(|i| (i * 3, i * 3 + 2, "かんじ".to_string()))
                .collect();
            (chars, readings)
        };
        in_linear_time("readings", 200_000, 1, input, |(chars, readings), n| {
            let (sentences, truncated) = spoken_in(chars, readings.clone(), None, n);
            assert!(!truncated);
            assert_eq!(sentences.len(), n);
            assert!(sentences.iter().all(|s| s == "かんじ。"));
        });
        // Reading only from the middle of the chapter finds the readings there.
        in_linear_time(
            "readings from the end",
            200_000,
            1,
            input,
            |(chars, readings), n| {
                let from = Some(3 * (n - 5));
                let (tail, _) = spoken_in(chars, readings.clone(), from, n);
                assert_eq!(tail.len(), 5);
                assert!(tail.iter().all(|s| s == "かんじ。"));
            },
        );
    }

    #[test]
    fn speech_segments_reads_many_sentences_with_ruby() {
        // Through the public function, which also parses the HTML; the
        // growth of the work itself is in the test above.
        in_linear_time(
            "sentences with ruby",
            // 小さいと、大きさによらない手間の割合が大きく、線形でも比が 4 に届かない。
            40_000,
            1,
            |n| {
                book_of(&format!(
                    "<p>{}</p>",
                    "<ruby>漢<rt>かん</rt></ruby>字。".repeat(n)
                ))
            },
            |book, n| {
                let segments = book
                    .chapter(0)
                    .unwrap()
                    .speech_segments(&SpeechOptions::default())
                    .unwrap()
                    .segments;
                assert_eq!(segments.len(), n);
                assert!(segments.iter().all(|s| s.spoken == "かん字。"));
            },
        );
        let ssml = chapter_ssml(
            &book_of(&format!(
                "<p>{}</p>",
                "<ruby>漢<rt>かん</rt></ruby>字。".repeat(2_000)
            )),
            0,
            &SsmlOptions::default(),
        )
        .unwrap();
        assert_eq!(ssml.marks.len(), 2_000);
        assert_eq!(
            ssml.text.matches("<sub alias=\"かん\">漢</sub>").count(),
            2_000
        );
    }

    #[test]
    fn the_brackets_to_count_are_the_ones_a_stack_would_pair() {
        // The backward pass pairs brackets as a stack from the front would,
        // paragraph by paragraph.
        fn by_stack(chars: &[char]) -> Vec<bool> {
            let mut counted = vec![false; chars.len()];
            let mut open: Vec<usize> = Vec::new();
            for i in 0..chars.len() {
                if chars[i] == '\n' {
                    open.clear();
                } else if opens_at(chars, i) {
                    open.push(i);
                } else if closes_at(chars, i) {
                    if let Some(opening) = open.pop() {
                        counted[opening] = true;
                    }
                }
            }
            counted
        }
        let alphabet: Vec<char> = "「」『』（）()“”‘’a。\n \"".chars().collect();
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..2_000 {
            let len = {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                (state >> 33) as usize % 40
            };
            let chars: Vec<char> = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    alphabet[(state >> 33) as usize % alphabet.len()]
                })
                .collect();
            assert_eq!(counted_open_brackets(&chars), by_stack(&chars), "{chars:?}");
        }
    }

    #[test]
    fn a_reading_with_no_letter_is_read_as_the_base() {
        // Emphasis dots are written as a ruby whose reading is a dot.
        let book = book_of(
            "<p><ruby>大事<rt>・・</rt></ruby>な<ruby>点<rt>　</rt></ruby>。<ruby>本<rt>ほん</rt></ruby>と<ruby>九<rt>９</rt></ruby>。</p>",
        );
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(texts(&segments), vec!["大事な点。", "本と九。"]);
        assert_eq!(segments[0].spoken, "大事な点。");
        // A digit is a reading; the dots are not.
        assert_eq!(segments[1].spoken, "ほんと９。");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(ssml.text.contains("<s>大事な点。</s>"), "{}", ssml.text);
        assert!(!ssml.text.contains("・"));
    }

    #[test]
    fn a_reading_is_spoken_and_written_with_its_spaces_tidied() {
        let book = book_of("<p><ruby>甲乙<rt> こう \t\t おつ </rt></ruby>だ。</p>");
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(segments[0].spoken, "こう おつだ。");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(
            ssml.text
                .contains("<sub alias=\"こう おつ\">甲乙</sub>だ。"),
            "{}",
            ssml.text
        );
    }

    #[test]
    fn every_bracket_of_the_table_holds_a_sentence_together() {
        for &(open, close) in &BRACKETS {
            let text = format!("{open}はい。いいえ。{close}と言った。次です。");
            assert_eq!(
                split(&text),
                vec![
                    format!("{open}はい。いいえ。{close}"),
                    "と言った。".to_string(),
                    "次です。".to_string()
                ],
                "{open}{close}"
            );
            // The closing bracket after an end mark stays with the sentence.
            assert_eq!(
                split(&format!("彼は言った。{close}次。")),
                vec![format!("彼は言った。{close}"), "次。".to_string()]
            );
        }
        // Half-width quotes are not counted: their direction is unknown.
        assert_eq!(
            split("\"はい。いいえ。\"と言った。"),
            vec!["\"はい。", "いいえ。", "\"と言った。"]
        );
        // A half-width quote that begins the next sentence is not taken in.
        assert_eq!(
            split("彼は言った。\"次です。\""),
            vec!["彼は言った。", "\"次です。\""]
        );
        assert_eq!(
            split("彼は言った。'次です。'"),
            vec!["彼は言った。", "'次です。'"]
        );
        assert_eq!(
            split("彼は言った。\" 次です。"),
            vec!["彼は言った。\"", "次です。"]
        );
        // An opening bracket that begins the next sentence is not taken in.
        assert_eq!(
            split("言った。「次です。」「その次。」"),
            vec!["言った。", "「次です。」", "「その次。」"]
        );
        assert_eq!(split("言った。“次です。”"), vec!["言った。", "“次です。”"]);
        assert_eq!(
            split("言った。（次です。）"),
            vec!["言った。", "（次です。）"]
        );
    }

    #[test]
    fn an_opening_bracket_that_never_closes_does_not_hold_the_paragraph() {
        // Without its closing bracket the quote does not hide the marks after it.
        assert_eq!(
            split("「はい。いいえ。\n次です。"),
            vec!["「はい。", "いいえ。", "次です。"]
        );
        // The paragraph after the unclosed one is not touched either.
        assert_eq!(
            split("（注。\n「引用。」と言う。"),
            vec!["（注。", "「引用。」", "と言う。"]
        );
        // A pair inside an unclosed bracket still holds its own marks.
        assert_eq!(
            split("「あ『はい。いいえ。』う。い。"),
            vec!["「あ『はい。いいえ。』", "う。", "い。"]
        );
        // Closing brackets with nothing open, in any number, change nothing.
        assert_eq!(split("言った」」。あ。"), vec!["言った」」。", "あ。"]);
        // Brackets at the very end.
        assert_eq!(split("あ。「"), vec!["あ。「"]);
    }

    #[test]
    fn a_stretch_without_letters_joins_a_sentence_or_stands_alone() {
        // After a sentence of the paragraph it joins that sentence.
        assert_eq!(split("あ。……。い。"), vec!["あ。……。", "い。"]);
        assert_eq!(split("あ。！？"), vec!["あ。！？"]);
        // At the head of a paragraph it joins the next sentence of it.
        assert_eq!(
            split("「……」と言った。次。\n「！？」と叫んだ。"),
            vec!["「……」と言った。", "次。", "「！？」と叫んだ。"]
        );
        assert_eq!(split("＊　あ。"), vec!["＊　あ。"]);
        // With nothing else in the paragraph it is a sentence of its own,
        // and the stretch does not run over a paragraph break.
        assert_eq!(
            split("あ。\n――\n＊\n」\nい。"),
            vec!["あ。", "――", "＊", "」", "い。"]
        );
        assert_eq!(split("……"), vec!["……"]);
        let book = book_of("<p>あ。</p><p>――</p><p>「……」</p><p>い。 ＊ </p>");
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(texts(&segments), vec!["あ。", "――", "「……」", "い。 ＊"]);
        for segment in &segments {
            assert_eq!(segment.range.len(), segment.text.chars().count());
        }
    }

    #[test]
    fn an_ellipsis_at_the_end_of_a_paragraph_ends_the_sentence() {
        assert_eq!(
            split("だが…\n次…\nさらに…"),
            vec!["だが…", "次…", "さらに…"]
        );
        // In the middle of a paragraph it does not.
        assert_eq!(split("だが…そう思う。"), vec!["だが…そう思う。"]);
    }

    #[test]
    fn the_marks_of_emphasis_are_not_read_as_readings() {
        let book = book_of(
            "<p><ruby>大<rt>ヽ</rt></ruby><ruby>事<rt>丶</rt></ruby><ruby>な<rt>ヾ</rt></ruby><ruby>点<rt>﹅</rt></ruby><ruby>だ<rt>●○◎</rt></ruby>。<ruby>本<rt>ヽほん</rt></ruby>。</p>",
        );
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(texts(&segments), vec!["大事な点だ。", "本。"]);
        assert_eq!(segments[0].spoken, "大事な点だ。");
        // A reading that has a letter besides the mark is a reading.
        assert_eq!(segments[1].spoken, "ヽほん。");
    }

    #[test]
    fn an_apostrophe_between_letters_is_not_a_bracket() {
        assert_eq!(
            split("“I don’t know. Maybe.” Then he left."),
            vec!["“I don’t know. Maybe.”", "Then he left."]
        );
        assert_eq!(
            split("(I don’t know. Maybe.) Then."),
            vec!["(I don’t know. Maybe.)", "Then."]
        );
        // Used as a closing quote it still is one.
        assert_eq!(
            split("‘Yes. No.’ Then he left."),
            vec!["‘Yes. No.’", "Then he left."]
        );
    }

    #[test]
    fn a_full_stop_before_a_closing_bracket_ends_the_sentence() {
        assert_eq!(
            split("“Yes. No.” Then he left. Next one."),
            vec!["“Yes. No.”", "Then he left.", "Next one."]
        );
        // A decimal point and a run of dots do not.
        assert_eq!(split("(値は3.5)倍だ。"), vec!["(値は3.5)倍だ。"]);
        assert_eq!(split("“あ...” い。"), vec!["“あ...”", "い。"]);
    }

    #[test]
    fn only_an_ascii_letter_on_both_sides_makes_an_apostrophe() {
        // 日本語の引用の閉じ: 前後が仮名・漢字なら、括弧の対のまま。
        assert_eq!(
            split("彼は‘はい。いいえ’と言った。次。"),
            vec!["彼は‘はい。いいえ’と言った。", "次。"]
        );
        assert_eq!(
            split("彼は‘重要’という。次。"),
            vec!["彼は‘重要’という。", "次。"]
        );
        // 英文のアポストロフィは、前後が ASCII の英数字。
        assert_eq!(
            split("“I don’t know. Maybe.” Then he left."),
            vec!["“I don’t know. Maybe.”", "Then he left."]
        );
        assert!(!is_apostrophe(&['あ', '’', 'い'], 1));
        assert!(!is_apostrophe(&['a', '’', 'い'], 1));
        assert!(is_apostrophe(&['a', '’', '1'], 1));
    }

    #[test]
    fn a_stretch_of_only_spaces_and_invisible_characters_gives_no_sentence() {
        let segments =
            book_of("<p>&#8203;</p><p>\u{FEFF}\u{2060} </p><p>あ。\u{200B}</p><p>&#173;</p>")
                .chapter(0)
                .unwrap()
                .speech_segments(&SpeechOptions::default())
                .unwrap()
                .segments;
        assert_eq!(texts(&segments), vec!["あ。"]);
        let ssml = chapter_ssml(&book_of("<p>&#8203;</p>"), 0, &SsmlOptions::default()).unwrap();
        assert!(ssml.marks.is_empty());
        assert!(!ssml.text.contains("<p>"));
        // A mark with an invisible character after it is still a stretch
        // with something to read.
        assert_eq!(split("＊\u{200B}\n\u{200B}\nあ。"), vec!["＊", "あ。"]);
    }

    #[test]
    fn every_default_ignorable_character_counts_as_invisible() {
        // 異体字セレクタ、結合書記素結合子、ハングルの充填、タグ文字など、
        // 表に無かった字だけの段落も文にならない。
        for c in [
            '\u{34F}',
            '\u{115F}',
            '\u{1160}',
            '\u{17B4}',
            '\u{180B}',
            '\u{180F}',
            '\u{FE00}',
            '\u{FE0F}',
            '\u{FFA0}',
            '\u{FFF0}',
            '\u{1BCA0}',
            '\u{1D173}',
            '\u{E0001}',
            '\u{E0100}',
            '\u{E0FFF}',
        ] {
            assert!(is_blank(c), "U+{:04X}", c as u32);
            let html = format!("<p>{c}</p><p>あ。{c}</p>");
            let segments = book_of(&html)
                .chapter(0)
                .unwrap()
                .speech_segments(&SpeechOptions::default())
                .unwrap()
                .segments;
            assert_eq!(texts(&segments), vec!["あ。"], "U+{:04X}", c as u32);
        }
        // 字の隣にある場合は、文の前後からだけ除く。
        assert_eq!(split("\u{FE0F}あ。\u{34F}"), vec!["あ。"]);
        // 見えない字ではない字は、表に入れない。
        for c in ['a', 'あ', '。', '\u{300}', '\u{FE10}', '\u{E1000}'] {
            assert!(!is_blank(c), "U+{:04X}", c as u32);
        }
    }

    fn many_sentences(n: usize) -> String {
        format!("<p>{}</p>", "あ。".repeat(n))
    }

    #[test]
    fn a_call_gives_at_most_the_limit_and_the_rest_is_read_from_the_last_end() {
        let n = MAX_SENTENCES_PER_CHAPTER;
        let book = book_of(&many_sentences(n + 5));
        let options = SpeechOptions::default();
        let first = book
            .chapter(0)
            .unwrap()
            .speech_segments(&options)
            .unwrap()
            .segments;
        assert_eq!(first.len(), n);
        assert!(segments_without(&book, 0, &options, &[]).unwrap().truncated);
        let end = first[n - 1].range.range().end();
        // The last sentence's end, as a start, gives the sentences left.
        let next = SpeechOptions {
            from: Some(BookPosition::new(0, end)),
            ..SpeechOptions::default()
        };
        let rest = book
            .chapter(0)
            .unwrap()
            .speech_segments(&next)
            .unwrap()
            .segments;
        assert_eq!(rest.len(), 5);
        assert!(!segments_without(&book, 0, &next, &[]).unwrap().truncated);
        assert_eq!(rest[0].range.range().start(), end);
        assert_eq!(rest[4].range.range().end(), CharOffset::new(2 * (n + 5)));

        // The SSML says that it stopped, and goes on the same way.
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert_eq!(ssml.marks.len(), n);
        assert!(ssml.truncated);
        assert_well_formed(&ssml.text);
        let more = SsmlOptions {
            speech: SpeechOptions {
                from: Some(BookPosition::new(0, ssml.marks[n - 1].range.range().end())),
                ..SpeechOptions::default()
            },
            ..SsmlOptions::default()
        };
        let tail = chapter_ssml(&book, 0, &more).unwrap();
        assert_eq!(tail.marks.len(), 5);
        assert!(!tail.truncated);

        // Exactly the limit is not a stop.
        let exact = book_of(&many_sentences(n));
        assert_eq!(
            exact
                .chapter(0)
                .unwrap()
                .speech_segments(&options)
                .unwrap()
                .segments
                .len(),
            n
        );
        assert!(
            !chapter_ssml(&exact, 0, &SsmlOptions::default())
                .unwrap()
                .truncated
        );
        // A chapter of few sentences is not.
        assert!(
            !chapter_ssml(&book_of("<p>あ。い。</p>"), 0, &SsmlOptions::default())
                .unwrap()
                .truncated
        );
    }

    #[test]
    fn a_book_gives_at_most_the_limit_over_its_chapters_and_stops_at_the_first_cut() {
        let n = MAX_SENTENCES_PER_CHAPTER;
        let chapters = MAX_SENTENCES_PER_BOOK / n;
        let mut book = BookParts::default();
        for i in 0..chapters {
            book.chapters
                .push(chapter(&format!("c{i}.xhtml"), &many_sentences(n), true));
        }
        let options = SsmlOptions::default();
        let mut longer = book.clone();
        let book = book.into_book();
        let whole = book.ssml(&options).unwrap();
        assert_eq!(whole.marks.len(), MAX_SENTENCES_PER_BOOK);
        assert!(!whole.truncated);
        // One more chapter with a sentence is past the limit.
        longer
            .chapters
            .push(chapter("last.xhtml", "<p>あ。い。</p>", true));
        let book = longer.into_book();
        let cut = book.ssml(&options).unwrap();
        assert_eq!(cut.marks.len(), MAX_SENTENCES_PER_BOOK);
        assert!(cut.truncated);
        let last = cut.marks.last().unwrap().range;
        // Reading on from the last sentence's end gives the last chapter.
        let more = SsmlOptions {
            speech: SpeechOptions {
                from: Some(BookPosition::new(last.chapter_index(), last.range().end())),
                ..SpeechOptions::default()
            },
            ..SsmlOptions::default()
        };
        let rest = book.ssml(&more).unwrap();
        assert_eq!(rest.marks.len(), 2);
        assert!(!rest.truncated);
        assert_eq!(rest.marks[0].range.chapter_index(), chapters);
    }

    #[test]
    fn from_and_to_at_the_edges() {
        let book = book_of("<p>一つ。二つ。三つ。</p>");
        let at = |offset| Some(BookPosition::new(0, CharOffset::new(offset)));
        let read = |from, to| {
            let options = SpeechOptions {
                from,
                to,
                ..SpeechOptions::default()
            };
            texts(
                &book
                    .chapter(0)
                    .unwrap()
                    .speech_segments(&options)
                    .unwrap()
                    .segments,
            )
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
        };
        // The chapter has 9 characters.
        assert!(read(at(9), None).is_empty());
        assert!(read(at(100), None).is_empty());
        assert!(read(at(usize::MAX), None).is_empty());
        assert_eq!(read(at(8), None), vec!["三つ。"]);
        assert_eq!(read(None, at(usize::MAX)).len(), 3);
        assert!(read(None, at(0)).is_empty());
        assert_eq!(read(None, at(1)), vec!["一つ。"]);
        // `from` after `to` gives nothing; `from == to` gives the sentence
        // that holds it, and nothing at the first character of a sentence.
        assert!(read(at(5), at(2)).is_empty());
        assert_eq!(read(at(4), at(4)), vec!["二つ。"]);
        assert!(read(at(3), at(3)).is_empty());
        let ssml = chapter_ssml(
            &book,
            0,
            &SsmlOptions {
                speech: SpeechOptions {
                    from: at(100),
                    ..SpeechOptions::default()
                },
                ..SsmlOptions::default()
            },
        )
        .unwrap();
        assert!(ssml.marks.is_empty() && !ssml.text.contains("<p>"));
    }

    #[test]
    fn the_range_is_the_text_for_every_sentence() {
        let book = book_of(
            "<p> 空白の前。<ruby>漢字<rt>かんじ</rt></ruby>の後。 </p><p>「<ruby>本<rt>ほん</rt></ruby>当」と言った。　次の文。</p><table><tr><td><ruby>表<rt>ひょう</rt></ruby>の中。</td><td>隣。</td></tr></table>",
        );
        let parsed =
            parse_chapter_without_relations(&book.chapters[0].xhtml, &book.chapters[0].href);
        let chars: Vec<char> = parsed.plain_text.chars().collect();
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert!(segments.len() >= 5, "{:?}", texts(&segments));
        for segment in &segments {
            let range = segment.range.range();
            let from_text: String = chars[range.start().get()..range.end().get()]
                .iter()
                .collect();
            assert_eq!(from_text, segment.text);
            assert_eq!(segment.range.len(), segment.text.chars().count());
            assert_eq!(segment.text, segment.text.trim());
        }
        assert!(
            texts(&segments).contains(&"表の中。"),
            "{:?}",
            texts(&segments)
        );
        let table = segments
            .iter()
            .find(|s| s.text.contains("中"))
            .expect("a sentence in the table");
        assert_eq!(table.spoken, "ひょうの中。");
    }

    #[test]
    fn a_ruby_across_a_sentence_boundary_is_read_as_its_base() {
        // The ruby covers 。 (a reading for a stretch that holds a sentence end).
        let book = book_of("<p>前。<ruby>あ。い<rt>よみ</rt></ruby>後。終わり。</p>");
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(texts(&segments), vec!["前。", "あ。", "い後。", "終わり。"]);
        let spoken: Vec<&str> = segments.iter().map(|s| s.spoken.as_str()).collect();
        assert_eq!(spoken, texts(&segments));
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(!ssml.text.contains("よみ"), "{}", ssml.text);
        assert_well_formed(&ssml.text);
    }

    #[test]
    fn the_ssml_range_cuts_out_one_sentence_by_utf8_bytes() {
        let book = book_of("<p>あ。<ruby>漢<rt>かん</rt></ruby>字。😀終わり。</p>");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert_eq!(ssml.marks.len(), 3);
        assert_eq!(ssml.text[ssml.marks[0].ssml_bytes.clone()], *"<s>あ。</s>");
        assert_eq!(
            ssml.text[ssml.marks[2].ssml_bytes.clone()],
            *"<s>😀終わり。</s>"
        );
    }
}
