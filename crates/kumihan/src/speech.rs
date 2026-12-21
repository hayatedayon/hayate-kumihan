//! Read-aloud text: a chapter split into sentences, each with the range of
//! the chapter text it came from, and SSML built from those sentences.
//!
//! The ranges are counted in the chapter's plain text, the same text a
//! search hit, a page and a bookmark are counted in. A host that speaks a
//! sentence can therefore highlight it by passing its range to
//! `Page::rects_for_range`.
//!
//! ```
//! use hayate_kumihan::speech::{chapter_ssml, speech_segments, SpeechOptions, SsmlOptions};
//! use hayate_kumihan::Book;
//!
//! let book = Book::from_html("<p><ruby>漢字<rt>かんじ</rt></ruby>を書く。</p>", "c.xhtml").unwrap();
//! let segments = speech_segments(&book, 0, &SpeechOptions::default());
//! assert_eq!(segments[0].text, "漢字を書く。");
//! assert_eq!(segments[0].spoken, "かんじを書く。");
//! let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
//! assert!(ssml.text.contains("<sub alias=\"かんじ\">漢字</sub>"));
//! assert_eq!(ssml.marks[0].range, segments[0].range);
//! ```

use std::ops::Range;

use crate::assist::ruby_reading_of;
use crate::book::{Book, NonLinear};
use crate::html::parse_chapter;
use crate::{BookPosition, ChapterRange, CharOffset, TextRange};

/// How the readings of ruby are used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RubyHandling {
    /// Read the reading (`rt`) in place of the base text, so a ruby such as
    /// 本気《マジ》 is read as written in the ruby. A ruby without a reading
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// Which chapters [`book_ssml`] reads. The default,
    /// [`NonLinear::OutOfFlow`], skips chapters outside the reading flow. A
    /// chapter named to [`speech_segments`] or [`chapter_ssml`] is read
    /// whatever its flow.
    pub non_linear: NonLinear,
}

impl Default for SpeechOptions {
    fn default() -> Self {
        Self {
            ruby: RubyHandling::Reading,
            max_segment_chars: 0,
            from: None,
            to: None,
            non_linear: NonLinear::OutOfFlow,
        }
    }
}

/// One sentence of a chapter for text-to-speech.
///
/// `range` is where the sentence is in the chapter's plain text, so a host
/// can highlight it while it is spoken.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpeechSegment {
    /// The sentence's place in the chapter's plain text.
    pub range: ChapterRange,
    /// The chapter's plain text in `range`, without readings of ruby. It
    /// has `range.len()` characters.
    pub text: String,
    /// What to speak. With [`RubyHandling::Reading`] the base text of each
    /// ruby that has a reading is replaced by the reading; otherwise it is
    /// the same as `text`.
    pub spoken: String,
}

/// SSML options; see the fields.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SsmlOptions {
    /// What to read and how to split it.
    pub speech: SpeechOptions,
    /// Whether to put a `<mark>` before each sentence. Default true.
    pub marks: bool,
    /// The pause after each sentence, in milliseconds. Default 300. 0 puts
    /// no `<break>` in the document.
    pub sentence_break_ms: u32,
    /// The `xml:lang` of the document. `None` uses the language of the book,
    /// or `ja` when the book has none.
    pub language: Option<String>,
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
pub struct Ssml {
    /// The SSML 1.1 document. It is empty when the chapter does not exist.
    pub text: String,
    /// One entry per sentence, in reading order.
    pub marks: Vec<SsmlMark>,
}

/// One sentence of an [`Ssml`] document.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SsmlMark {
    /// The `name` of the `<mark>` before the sentence (only in a document
    /// made with [`SsmlOptions::marks`]): the chapter's index, a colon and
    /// the offset of the sentence's first character, such as `3:128`. A
    /// speech engine reports it when it reaches the sentence.
    pub name: String,
    /// The sentence's place in the chapter's plain text
    /// ([`SpeechSegment::range`]).
    pub range: ChapterRange,
    /// The bytes of the sentence's `<s>…</s>` element in [`Ssml::text`].
    pub ssml_bytes: Range<usize>,
}

/// 長すぎる文を読点で切る既定の上限。
const DEFAULT_MAX_SEGMENT_CHARS: usize = 120;
/// 括弧の入れ子を数える深さの上限。閉じない括弧が続く本で数が増え続けないようにする。
const MAX_BRACKET_DEPTH: usize = 16;

/// 文の中の 1 かたまり。ルビの読みを使うときは、基底の字をまとめて置き換える。
enum Part {
    Text(String),
    Ruby { base: String, reading: String },
}

/// 文と、SSML にするための分けた中身。
struct Sentence {
    segment: SpeechSegment,
    parts: Vec<Part>,
}

/// Split one chapter into sentences to read aloud.
///
/// Sentences end at 。！？ and their ASCII forms, and at a paragraph break;
/// closing quotes and brackets stay with their sentence, a decimal point
/// and a run of dots do not end one, and a sentence inside 「」『』（） is not
/// split at a mark inside it, so 「はい。いいえ。」と彼は言った。 gives
/// 「はい。いいえ。」 and と彼は言った。. A sentence longer than
/// [`SpeechOptions::max_segment_chars`] is split at the next comma.
///
/// `options.from` and `options.to` limit the sentences: a chapter wholly
/// before `from` or after `to` gives none, and a position in an earlier or
/// later chapter does not cut this one. A chapter that does not exist gives
/// an empty list.
pub fn speech_segments(
    book: &Book,
    chapter_index: usize,
    options: &SpeechOptions,
) -> Vec<SpeechSegment> {
    crate::book::guarded_default(|| {
        sentences_of(book, chapter_index, options)
            .into_iter()
            .map(|sentence| sentence.segment)
            .collect()
    })
}

/// SSML 1.1 for one chapter. Each sentence is an `<s>` in the chapter's
/// `<p>`, with a pause after it and (by default) a `<mark>` before it. With
/// [`RubyHandling::Reading`] a ruby is written as `<sub alias="reading">base
/// text</sub>`.
///
/// A chapter that does not exist gives an empty document.
pub fn chapter_ssml(book: &Book, chapter_index: usize, options: &SsmlOptions) -> Ssml {
    crate::book::guarded_default(|| {
        if chapter_index >= book.chapters.len() {
            return Ssml::default();
        }
        let mut writer = SsmlWriter::new(book, options);
        writer.open_paragraph();
        writer.sentences(sentences_of(book, chapter_index, &options.speech));
        writer.close_paragraph();
        writer.finish()
    })
}

/// SSML for the chapters of the book (the ones in the reading flow, unless
/// [`SpeechOptions::non_linear`] says otherwise), one `<p>` per chapter.
/// A chapter without a sentence to read, such as one before
/// [`SpeechOptions::from`], has no `<p>`.
pub fn book_ssml(book: &Book, options: &SsmlOptions) -> Ssml {
    crate::book::guarded_default(|| {
        let mut writer = SsmlWriter::new(book, options);
        for (index, chapter) in book.chapters.iter().enumerate() {
            if !options.speech.non_linear.includes(chapter) {
                continue;
            }
            let sentences = sentences_of(book, index, &options.speech);
            if sentences.is_empty() {
                continue;
            }
            writer.open_paragraph();
            writer.sentences(sentences);
            writer.close_paragraph();
        }
        writer.finish()
    })
}

struct SsmlWriter<'a> {
    out: String,
    marks: Vec<SsmlMark>,
    options: &'a SsmlOptions,
}

impl<'a> SsmlWriter<'a> {
    fn new(book: &Book, options: &'a SsmlOptions) -> Self {
        let lang = options
            .language
            .as_deref()
            .or(book.metadata.language.as_deref())
            .unwrap_or("ja");
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
            "<speak version=\"1.1\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"{}\">\n",
            xml_escape(lang)
        ));
        Self {
            out,
            marks: Vec::new(),
            options,
        }
    }

    fn open_paragraph(&mut self) {
        self.out.push_str("<p>\n");
    }

    fn close_paragraph(&mut self) {
        self.out.push_str("</p>\n");
    }

    fn sentences(&mut self, sentences: Vec<Sentence>) {
        for sentence in sentences {
            let range = sentence.segment.range;
            let name = format!("{}:{}", range.chapter_index(), range.range().start.get());
            if self.options.marks {
                self.out
                    .push_str(&format!("<mark name=\"{}\"/>", xml_escape(&name)));
            }
            let begin = self.out.len();
            self.out.push_str("<s>");
            for part in &sentence.parts {
                match part {
                    Part::Text(text) => self.out.push_str(&xml_escape(text)),
                    Part::Ruby { base, reading } => self.out.push_str(&format!(
                        "<sub alias=\"{}\">{}</sub>",
                        xml_escape(&reading.replace(['\n', '\t'], " ")),
                        xml_escape(base)
                    )),
                }
            }
            self.out.push_str("</s>");
            self.marks.push(SsmlMark {
                name,
                range,
                ssml_bytes: begin..self.out.len(),
            });
            if self.options.sentence_break_ms > 0 {
                self.out.push_str(&format!(
                    "<break time=\"{}ms\"/>",
                    self.options.sentence_break_ms
                ));
            }
            self.out.push('\n');
        }
    }

    fn finish(mut self) -> Ssml {
        self.out.push_str("</speak>\n");
        Ssml {
            text: self.out,
            marks: self.marks,
        }
    }
}

/// 章の本文を 1 回だけ解析して、文と、その文のルビの読みを作る。
fn sentences_of(book: &Book, chapter_index: usize, options: &SpeechOptions) -> Vec<Sentence> {
    let Some(chapter) = book.chapters.get(chapter_index) else {
        return Vec::new();
    };
    // 範囲の外の章は解析せずに空にする。
    if options
        .from
        .is_some_and(|from| from.chapter_index > chapter_index)
        || options
            .to
            .is_some_and(|to| to.chapter_index < chapter_index)
    {
        return Vec::new();
    }
    let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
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
            .flat_map(|block| &block.inlines)
            .filter_map(ruby_reading_of)
            .filter(|ruby| !ruby.reading.trim().is_empty())
            .map(|ruby| (ruby.range.start.get(), ruby.range.end.get(), ruby.reading))
            .collect()
    } else {
        Vec::new()
    };
    split_sentences(&chars, max)
        .into_iter()
        .filter(|&(start, end)| {
            first_end_after.is_none_or(|from| end > from)
                && last_start_before.is_none_or(|to| start < to)
        })
        .map(|(start, end)| {
            let parts = parts_of(&chars, start, end, &readings);
            let text: String = chars[start..end].iter().collect();
            let spoken = parts
                .iter()
                .map(|part| match part {
                    Part::Text(text) => text.as_str(),
                    Part::Ruby { reading, .. } => reading.as_str(),
                })
                .collect();
            let range = ChapterRange::new(
                chapter_index,
                TextRange::new(CharOffset::new(start), CharOffset::new(end)),
            );
            Sentence {
                segment: SpeechSegment {
                    range,
                    text,
                    spoken,
                },
                parts,
            }
        })
        .collect()
}

/// 文 `[start, end)` を、字とルビに分ける。文にまるごと入るルビだけを読みに置き換え、
/// 文の切れ目をまたぐルビは基底の字のままにする。
fn parts_of(
    chars: &[char],
    start: usize,
    end: usize,
    readings: &[(usize, usize, String)],
) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut cursor = start;
    let flush = |parts: &mut Vec<Part>, from: usize, to: usize| {
        if from < to {
            parts.push(Part::Text(chars[from..to].iter().collect()));
        }
    };
    for (ruby_start, ruby_end, reading) in readings {
        if *ruby_start < cursor || *ruby_end > end || ruby_start >= ruby_end {
            continue;
        }
        flush(&mut parts, cursor, *ruby_start);
        parts.push(Part::Ruby {
            base: chars[*ruby_start..*ruby_end].iter().collect(),
            reading: reading.clone(),
        });
        cursor = *ruby_end;
    }
    flush(&mut parts, cursor, end);
    parts
}

/// 本文を文に切り、空白を除いた `[開始, 終了)` の字の位置を返す。
fn split_sentences(chars: &[char], max_chars: usize) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut depth = 0usize;
    let push = |spans: &mut Vec<(usize, usize)>, from: usize, to: usize| {
        // 前後の空白を除く。
        let mut from = from;
        let mut to = to;
        while from < to && chars[from].is_whitespace() {
            from += 1;
        }
        while to > from && chars[to - 1].is_whitespace() {
            to -= 1;
        }
        if from < to {
            spans.push((from, to));
        }
    };
    let is_end_mark = |c: char| matches!(c, '。' | '！' | '？' | '!' | '?');
    // 文の終わりの記号のあとに続く、閉じ括弧や重ねた記号を文に含める。
    let absorb = |mut end: usize| {
        while end < chars.len()
            && matches!(
                chars[end],
                '」' | '』' | '）' | ')' | '】' | '"' | '\'' | '！' | '？' | '!' | '?'
            )
        {
            end += 1;
        }
        end
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            push(&mut spans, start, i);
            start = i + 1;
            i += 1;
            depth = 0;
            continue;
        }
        match c {
            '「' | '『' | '（' => {
                depth = (depth + 1).min(MAX_BRACKET_DEPTH);
            }
            '」' | '』' | '）' => {
                depth = depth.saturating_sub(1);
                // 括弧の中の文末の記号では切らず、括弧を閉じたところで切る。
                // 『はい。』」のように括弧が続くときは、続く括弧の前の字を見る。
                let mut before = i;
                while before > start && matches!(chars[before - 1], '」' | '』' | '）') {
                    before -= 1;
                }
                if depth == 0 && before > start && is_end_mark(chars[before - 1]) {
                    let end = absorb(i + 1);
                    push(&mut spans, start, end);
                    start = end;
                    i = end;
                    continue;
                }
            }
            _ => {}
        }
        let sentence_end = depth == 0
            && match c {
                '。' | '！' | '？' | '!' | '?' => true,
                '.' => {
                    // 小数点と、点の連なりは文末にしない。
                    let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
                    let next_digit = chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
                    let next_dot = chars.get(i + 1) == Some(&'.');
                    !(prev_digit && next_digit) && !next_dot
                }
                '…' => {
                    // 省略記号は、段落の終わりか、閉じ括弧のあとの段落の終わりのときだけ文末にする。
                    matches!(chars.get(i + 1), None | Some('\n'))
                }
                _ => false,
            };
        if sentence_end {
            let end = absorb(i + 1);
            push(&mut spans, start, end);
            start = end;
            i = end;
            continue;
        }
        // 長すぎる文は、上限を超えたあとの最初の読点で切る。
        if i - start >= max_chars && matches!(c, '、' | '，' | ',' | '；' | ';') {
            push(&mut spans, start, i + 1);
            start = i + 1;
        }
        i += 1;
    }
    push(&mut spans, start, chars.len());
    spans
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Chapter;

    fn chapter(href: &str, xhtml: &str, linear: bool) -> Chapter {
        Chapter {
            href: href.to_string(),
            xhtml: xhtml.to_string(),
            linear,
            ..Default::default()
        }
    }

    fn book_of(xhtml: &str) -> Book {
        Book {
            chapters: vec![chapter("OEBPS/chap1.xhtml", xhtml, true)],
            ..Default::default()
        }
    }

    fn texts(segments: &[SpeechSegment]) -> Vec<&str> {
        segments.iter().map(|s| s.text.as_str()).collect()
    }

    fn split(plain: &str) -> Vec<String> {
        let chars: Vec<char> = plain.chars().collect();
        split_sentences(&chars, DEFAULT_MAX_SEGMENT_CHARS)
            .into_iter()
            .map(|(a, b)| chars[a..b].iter().collect())
            .collect()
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
        let segments = speech_segments(
            &book_of("<p>海が見えた。「行こう！」と彼は言った。</p>"),
            0,
            &SpeechOptions::default(),
        );
        // Offsets map back to the plain text.
        assert_eq!(segments[1].range.range().start, CharOffset::new(6));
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
        let segments = speech_segments(&book_of("<p>あいうえ、おかき、くけこ。</p>"), 0, &options);
        assert_eq!(texts(&segments), vec!["あいうえ、", "おかき、", "くけこ。"]);
    }

    #[test]
    fn ruby_is_read_by_its_reading_unless_the_base_is_asked_for() {
        let book = book_of(
            "<html><body><p>朝が来た。鳥が鳴く！</p><p><ruby>漢字<rt>かんじ</rt></ruby>を書く。本<ruby>気<rt>マジ</rt></ruby>だ。</p></body></html>",
        );
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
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
        for segment in speech_segments(&book, 0, &base) {
            assert_eq!(segment.spoken, segment.text);
        }
    }

    #[test]
    fn a_ruby_without_a_reading_is_read_as_its_base() {
        let book = book_of("<p><ruby>漢字<rt></rt></ruby>を<ruby>書<rt> </rt></ruby>く。</p>");
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
        assert_eq!(segments[0].spoken, "漢字を書く。");
    }

    #[test]
    fn ssml_wraps_each_sentence_and_puts_the_reading_in_a_sub_alias() {
        let book = book_of(
            "<html><body><p>朝が来た。鳥が鳴く！</p><p><ruby>漢字<rt>かんじ</rt></ruby>を書く。</p></body></html>",
        );
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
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
        let whole = book_ssml(&book, &SsmlOptions::default());
        assert!(whole.text.contains("<p>"));
        assert!(whole.text.contains("<s>朝が来た。</s>"));
        let base = SsmlOptions {
            speech: SpeechOptions {
                ruby: RubyHandling::Base,
                ..SpeechOptions::default()
            },
            ..SsmlOptions::default()
        };
        let plain = chapter_ssml(&book, 0, &base);
        assert!(plain.text.contains("<s>漢字を書く。</s>"), "{}", plain.text);
        assert!(!plain.text.contains("かんじ"));
        let missing = chapter_ssml(&book, 9, &SsmlOptions::default());
        assert_eq!(missing, Ssml::default());
        assert!(missing.text.is_empty() && missing.marks.is_empty());
    }

    #[test]
    fn the_alias_and_the_text_are_escaped_including_quotes() {
        let book = book_of("<p><ruby>甲<rt>a\"b'c&lt;d</rt></ruby>＆&lt;乙&gt;。</p>");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
        assert!(
            ssml.text
                .contains("<sub alias=\"a&quot;b&apos;c&lt;d\">甲</sub>＆&lt;乙&gt;。"),
            "{}",
            ssml.text
        );
        // The whole document is well-formed XML for a parser that only
        // knows the five predefined entities.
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
        let whole = book_ssml(&book, &SsmlOptions::default());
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
        assert!(book_ssml(&book, &options).text.contains("除く章"));
        // A chapter named on its own is read whatever its flow.
        assert!(chapter_ssml(&book, 1, &SsmlOptions::default())
            .text
            .contains("除く章"));
        options.language = Some("en".to_string());
        assert!(book_ssml(&book, &options).text.contains("xml:lang=\"en\""));
    }

    #[test]
    fn marks_name_each_sentence_and_locate_it_in_the_text_and_the_ssml() {
        let mut book = book_of("<p>一つ。<ruby>二<rt>に</rt></ruby>つ。</p><p>三つ。</p>");
        book.chapters
            .push(chapter("c2.xhtml", "<p>四つ。</p>", true));
        let ssml = book_ssml(&book, &SsmlOptions::default());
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
        assert_eq!(ssml.marks[2].range.range().start, CharOffset::new(7));
        // The marks are the same sentences as the segments.
        let segments: Vec<_> = (0..2)
            .flat_map(|i| speech_segments(&book, i, &SpeechOptions::default()))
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
        let bare = book_ssml(&book, &bare);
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
            speech_segments(&book, chapter, &options)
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
        let ssml = book_ssml(&book, &options);
        assert_eq!(ssml.text.matches("<p>").count(), 1);
        assert!(!ssml.text.contains("一つ") && ssml.text.contains("五つ。"));
        assert!(!ssml.text.contains("四つ。"), "{}", ssml.text);
        assert_eq!(chapter_ssml(&book, 0, &options).marks.len(), 0);
    }

    #[test]
    fn an_empty_or_broken_chapter_gives_no_sentences() {
        let book = book_of("");
        assert!(speech_segments(&book, 0, &SpeechOptions::default()).is_empty());
        assert!(speech_segments(&book, 3, &SpeechOptions::default()).is_empty());
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
        assert!(ssml.text.contains("<p>") && ssml.marks.is_empty());
    }
}
