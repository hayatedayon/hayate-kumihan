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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// [`NonLinear::OutOfFlow`], skips chapters outside the reading flow.
    /// Only [`book_ssml`] looks at it: a chapter named by its index to
    /// [`speech_segments`] or [`chapter_ssml`] is read whatever its flow.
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// The byte range of the sentence's `<s>…</s>` element in [`Ssml::text`].
    /// The offsets count the UTF-8 bytes of the string, not characters, so
    /// `&ssml.text[mark.ssml_bytes.clone()]` cuts out one sentence, for
    /// example to hand it to a speech engine on its own.
    pub ssml_bytes: Range<usize>,
}

/// 長すぎる文を読点で切る既定の上限。
const DEFAULT_MAX_SEGMENT_CHARS: usize = 120;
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
/// A stretch with no letter or digit in it (a paragraph of only dashes or
/// asterisks, say, or `「……」`) is not a sentence of its own when a sentence
/// can take it: it is added to the sentence before it in the same paragraph,
/// or else to the head of the next sentence of the paragraph. A paragraph
/// with nothing else gives that stretch alone as one sentence, so that its
/// range still covers the text and can be highlighted.
///
/// `options.from` and `options.to` limit the sentences: a chapter wholly
/// before `from` or after `to` gives none, and a position in an earlier or
/// later chapter does not cut this one. Within the chapter the sentences
/// from the one that holds `from` to the last one that starts before `to`
/// are read, so `from == to` gives the sentence that holds that position
/// (nothing when it is the first position of a sentence, which starts at
/// `to`). A chapter that does not exist gives an empty list.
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
/// A chapter that does not exist gives an empty document, and a chapter
/// without a sentence to read gives a document without a `<p>`; either way
/// [`Ssml::marks`] is empty, which is how to tell that there is nothing to
/// speak.
pub fn chapter_ssml(book: &Book, chapter_index: usize, options: &SsmlOptions) -> Ssml {
    crate::book::guarded_default(|| {
        if chapter_index >= book.chapters.len() {
            return Ssml::default();
        }
        let mut writer = SsmlWriter::new(book, options);
        let sentences = sentences_of(book, chapter_index, &options.speech);
        if !sentences.is_empty() {
            writer.open_paragraph();
            writer.sentences(sentences);
            writer.close_paragraph();
        }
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
                        xml_escape(reading),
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
            // 傍点の記号だけの読み（「・」「﹅」「ヽ」など）は読み上げられないので、基底の字を読む。
            .filter(|ruby| {
                ruby.reading
                    .chars()
                    .any(|c| c.is_alphanumeric() && !EMPHASIS_MARKS.contains(&c))
            })
            .map(|ruby| {
                // 属性に入れても `spoken` に入れても同じ文字列になるよう、前後の空白を落とし、
                // 空白の連なりを 1 字の空白にそろえる。
                let reading = ruby
                    .reading
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                (ruby.range.start.get(), ruby.range.end.get(), reading)
            })
            .collect()
    } else {
        Vec::new()
    };
    sentences_in(
        chapter_index,
        &chars,
        readings,
        max,
        first_end_after,
        last_start_before,
    )
}

/// 解析した本文 `chars` を文に切り、`readings`（開始位置、終了位置、読み）をあてはめる。
/// `first_end_after` より後に終わる文から、`last_start_before` より前に始まる文までを返す。
fn sentences_in(
    chapter_index: usize,
    chars: &[char],
    mut readings: Vec<(usize, usize, String)>,
    max: usize,
    first_end_after: Option<usize>,
    last_start_before: Option<usize>,
) -> Vec<Sentence> {
    readings.sort_by_key(|&(start, end, _)| (start, end));
    // 読みの並びは文の順に進めるので、文ごとに先頭から探し直さない。
    let mut next_reading = 0usize;
    split_sentences(chars, max)
        .into_iter()
        .filter(|&(start, end)| {
            first_end_after.is_none_or(|from| end > from)
                && last_start_before.is_none_or(|to| start < to)
        })
        .map(|(start, end)| {
            let parts = parts_of(chars, start, end, &mut readings, &mut next_reading);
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
/// 文の切れ目をまたぐルビは基底の字のままにする。`readings` は開始位置の順で、
/// `next` は前の文までに見終えた先頭を指し、文を進めるたびに前へ進む。
fn parts_of(
    chars: &[char],
    start: usize,
    end: usize,
    readings: &mut [(usize, usize, String)],
    next: &mut usize,
) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut cursor = start;
    let flush = |parts: &mut Vec<Part>, from: usize, to: usize| {
        if from < to {
            parts.push(Part::Text(chars[from..to].iter().collect()));
        }
    };
    // この文より前に始まるルビは、前の文までで使ったか、切れ目をまたいでいる。
    while *next < readings.len() && readings[*next].0 < start {
        *next += 1;
    }
    while *next < readings.len() && readings[*next].0 < end {
        let (ruby_start, ruby_end, reading) = &mut readings[*next];
        *next += 1;
        if *ruby_start < cursor || *ruby_end > end || *ruby_start >= *ruby_end {
            continue;
        }
        flush(&mut parts, cursor, *ruby_start);
        parts.push(Part::Ruby {
            base: chars[*ruby_start..*ruby_end].iter().collect(),
            reading: std::mem::take(reading),
        });
        cursor = *ruby_end;
    }
    flush(&mut parts, cursor, end);
    parts
}

/// 文の切れ目を集める。字も数字もない切れ（記号やダッシュ、括弧だけ）は、そのままでは文にしない。
/// 同じ段落に前の文があればそれに付け、段落の頭にあれば次の文の頭に付け、
/// 段落にほかの文が無ければ、その切れだけで 1 つの文にする（強調する範囲が本文を覆うように）。
struct Spans<'a> {
    chars: &'a [char],
    spans: Vec<(usize, usize)>,
    /// 今の段落で、文をもう積んだか。前の文との間に改行があるかを、なめて調べない。
    in_paragraph: bool,
    /// 今の段落の頭にある、字の無い切れ。次の文が来たら、その頭に付ける。
    head: Option<(usize, usize)>,
}

impl<'a> Spans<'a> {
    fn push(&mut self, from: usize, to: usize) {
        let mut from = from;
        let mut to = to;
        // 前後の空白を除く。
        while from < to && self.chars[from].is_whitespace() {
            from += 1;
        }
        while to > from && self.chars[to - 1].is_whitespace() {
            to -= 1;
        }
        if from >= to {
            return;
        }
        if !self.chars[from..to].iter().any(|c| c.is_alphanumeric()) {
            if self.in_paragraph {
                if let Some(last) = self.spans.last_mut() {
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
        self.spans.push((from, to));
        self.in_paragraph = true;
    }

    /// 段落が終わる。頭の字の無い切れが次の文に付かなかったときは、それだけで 1 つの文にする。
    fn end_paragraph(&mut self) {
        if let Some(head) = self.head.take() {
            self.spans.push(head);
        }
        self.in_paragraph = false;
    }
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

/// 前後がどちらも字や数字の `’`、`‘` は、英文のアポストロフィで括弧ではない。
fn is_apostrophe(chars: &[char], i: usize) -> bool {
    matches!(chars[i], '’' | '‘')
        && i > 0
        && chars[i - 1].is_alphanumeric()
        && chars.get(i + 1).is_some_and(|c| c.is_alphanumeric())
}

/// 本文を文に切り、空白を除いた `[開始, 終了)` の字の位置を返す。
///
/// 文末の記号で切るのは、括弧の外にいるときだけにする。括弧は段落ごとに先に見て、
/// その段落のうちに閉じない開き括弧は数えない（閉じ忘れが、あとの文をまとめてしまわないように）。
/// どの字も 1 回ずつ見るので、長さに比例した時間で終わる。
fn split_sentences(chars: &[char], max_chars: usize) -> Vec<(usize, usize)> {
    let counted = counted_open_brackets(chars);
    let mut spans = Spans {
        chars,
        spans: Vec::new(),
        in_paragraph: false,
        head: None,
    };
    let mut start = 0usize;
    let mut i = 0usize;
    let mut depth = 0usize;
    // 閉じ括弧の並びを飛ばして、その手前の字が文末の記号か。
    let mut after_end_mark = false;
    while i < chars.len() {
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
    spans.push(start, chars.len());
    spans.end_paragraph();
    spans.spans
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

/// XML 1.0 の `Char` に入る字だけを残して、マークアップの記号を実体にする。
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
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
        // No sentence means no `<p>`, the same for one chapter and the book.
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
        assert!(!ssml.text.contains("<p>") && ssml.marks.is_empty());
        assert_well_formed(&ssml.text);
        assert_eq!(
            ssml.text,
            book_ssml(&book, &SsmlOptions::default()).text,
            "{}",
            ssml.text
        );
        // Markup that is not a document at all does not panic either.
        for broken in ["<p>あ<ruby>い", "<<>><p", "&&&;;;", "\u{0}\u{1}"] {
            let book = book_of(broken);
            let _ = speech_segments(&book, 0, &SpeechOptions::default());
            assert_well_formed(&chapter_ssml(&book, 0, &SsmlOptions::default()).text);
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
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
        assert_well_formed(&ssml.text);
        assert!(!ssml.text.contains('\u{FFFE}') && !ssml.text.contains('\u{FFFF}'));
        assert_well_formed(&book_ssml(&book, &SsmlOptions::default()).text);
        assert_eq!(
            xml_escape("a\u{FFFE}b\u{FFFF}c\u{1}d\u{10FFFF}e\u{D7FF}"),
            "abcd\u{10FFFF}e\u{D7FF}"
        );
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

    /// Runs `work` and fails when it takes far longer than a linear pass
    /// would. The sizes of the callers are chosen so that a pass that is
    /// quadratic in them takes tens of seconds even in a release build,
    /// while a linear one takes well under a second in a debug build; the
    /// bound is loose so that a slow machine does not trip it.
    fn in_linear_time<T>(work: impl FnOnce() -> T) -> T {
        let begin = std::time::Instant::now();
        let out = work();
        assert!(
            begin.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            begin.elapsed()
        );
        out
    }

    #[test]
    fn a_long_run_of_closing_brackets_is_split_in_linear_time() {
        let n = 400_000;
        for text in [
            "」".repeat(n),
            format!("あ。{}", "」".repeat(n)),
            format!("「「は。{}い", "』".repeat(n)),
            format!("{}い。{}う。", "「".repeat(n), "」".repeat(n)),
            format!("{}い。", "（".repeat(n)),
            format!("{}\n{}", "「は。".repeat(n / 3), "」".repeat(n)),
        ] {
            let chars: Vec<char> = text.chars().collect();
            let spans = in_linear_time(|| split_sentences(&chars, 120));
            for &(a, b) in &spans {
                assert!(a < b && b <= chars.len());
            }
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
        // The first is the shape that took the longest: a million blanks
        // and a million paragraphs of a mark (a quadratic pass over them
        // takes about ten times the bound even in a release build).
        let n = 1_000_000;
        let spaces = "　".repeat(n);
        let big = format!("あ。{spaces}{}", "\n＊".repeat(n));
        let n = 200_000;
        let spaces = "　".repeat(n);
        for text in [
            big,
            format!("あ。{spaces}{}", "\n＊\n".repeat(n / 2)),
            format!("あ。{spaces}{}", "＊\n".repeat(n)),
            format!("{spaces}{}", "＊　".repeat(n)),
            format!("あ。{}", "＊".repeat(n)),
        ] {
            let chars: Vec<char> = text.chars().collect();
            let spans = in_linear_time(|| split_sentences(&chars, 120));
            assert!(!spans.is_empty());
            for &(a, b) in &spans {
                assert!(a < b && b <= chars.len());
            }
        }
        // The same shape through the public function, with `<br/>`.
        let html = format!(
            "<p>あ。{}{}</p>",
            "&#160;".repeat(20_000),
            "<br/>＊".repeat(20_000)
        );
        let book = book_of(&html);
        let segments = in_linear_time(|| speech_segments(&book, 0, &SpeechOptions::default()));
        assert_eq!(segments.len(), 20_001);
    }

    #[test]
    fn sentences_are_matched_to_readings_in_one_pass_over_a_chapter() {
        // The step from the parsed text to the sentences, with the readings
        // handed in, so that the time of parsing the HTML is not in the bound
        // and a search for readings that starts over for each sentence is.
        let n = 200_000;
        let chars: Vec<char> = "漢字。".repeat(n).chars().collect();
        let readings: Vec<(usize, usize, String)> = (0..n)
            .map(|i| (i * 3, i * 3 + 2, "かんじ".to_string()))
            .collect();
        let sentences = in_linear_time(|| sentences_in(0, &chars, readings, 120, None, None));
        assert_eq!(sentences.len(), n);
        assert!(sentences.iter().all(|s| s.segment.spoken == "かんじ。"));
        // Reading only from the middle of the chapter finds the readings there.
        let readings: Vec<(usize, usize, String)> = (0..n)
            .map(|i| (i * 3, i * 3 + 2, "かんじ".to_string()))
            .collect();
        let from = Some(3 * (n - 5));
        let tail = in_linear_time(|| sentences_in(0, &chars, readings, 120, from, None));
        assert_eq!(tail.len(), 5);
        assert!(tail.iter().all(|s| s.segment.spoken == "かんじ。"));
    }

    #[test]
    fn speech_segments_reads_many_sentences_with_ruby() {
        // Through the public function, which also parses the HTML; the
        // growth of the work itself is in the test above.
        let n = 10_000;
        let html = format!("<p>{}</p>", "<ruby>漢<rt>かん</rt></ruby>字。".repeat(n));
        let book = book_of(&html);
        let segments = in_linear_time(|| speech_segments(&book, 0, &SpeechOptions::default()));
        assert_eq!(segments.len(), n);
        assert!(segments.iter().all(|s| s.spoken == "かん字。"));
        let ssml = chapter_ssml(
            &book_of(&format!(
                "<p>{}</p>",
                "<ruby>漢<rt>かん</rt></ruby>字。".repeat(2_000)
            )),
            0,
            &SsmlOptions::default(),
        );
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
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
        assert_eq!(texts(&segments), vec!["大事な点。", "本と九。"]);
        assert_eq!(segments[0].spoken, "大事な点。");
        // A digit is a reading; the dots are not.
        assert_eq!(segments[1].spoken, "ほんと９。");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
        assert!(ssml.text.contains("<s>大事な点。</s>"), "{}", ssml.text);
        assert!(!ssml.text.contains("・"));
    }

    #[test]
    fn a_reading_is_spoken_and_written_with_its_spaces_tidied() {
        let book = book_of("<p><ruby>甲乙<rt> こう\n\t おつ </rt></ruby>だ。</p>");
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
        assert_eq!(segments[0].spoken, "こう おつだ。");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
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
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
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
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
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
    fn from_and_to_at_the_edges() {
        let book = book_of("<p>一つ。二つ。三つ。</p>");
        let at = |offset| Some(BookPosition::new(0, CharOffset::new(offset)));
        let read = |from, to| {
            let options = SpeechOptions {
                from,
                to,
                ..SpeechOptions::default()
            };
            texts(&speech_segments(&book, 0, &options))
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
        );
        assert!(ssml.marks.is_empty() && !ssml.text.contains("<p>"));
    }

    #[test]
    fn the_range_is_the_text_for_every_sentence() {
        let book = book_of(
            "<p> 空白の前。<ruby>漢字<rt>かんじ</rt></ruby>の後。 </p><p>「<ruby>本<rt>ほん</rt></ruby>当」と言った。　次の文。</p><table><tr><td><ruby>表<rt>ひょう</rt></ruby>の中。</td><td>隣。</td></tr></table>",
        );
        let parsed = parse_chapter(&book.chapters[0].xhtml, &book.chapters[0].href);
        let chars: Vec<char> = parsed.plain_text.chars().collect();
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
        assert!(segments.len() >= 5, "{:?}", texts(&segments));
        for segment in &segments {
            let range = segment.range.range();
            let from_text: String = chars[range.start.get()..range.end.get()].iter().collect();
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
        let segments = speech_segments(&book, 0, &SpeechOptions::default());
        assert_eq!(texts(&segments), vec!["前。", "あ。", "い後。", "終わり。"]);
        let spoken: Vec<&str> = segments.iter().map(|s| s.spoken.as_str()).collect();
        assert_eq!(spoken, texts(&segments));
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
        assert!(!ssml.text.contains("よみ"), "{}", ssml.text);
        assert_well_formed(&ssml.text);
    }

    #[test]
    fn the_ssml_range_cuts_out_one_sentence_by_utf8_bytes() {
        let book = book_of("<p>あ。<ruby>漢<rt>かん</rt></ruby>字。😀終わり。</p>");
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default());
        assert_eq!(ssml.marks.len(), 3);
        assert_eq!(ssml.text[ssml.marks[0].ssml_bytes.clone()], *"<s>あ。</s>");
        assert_eq!(
            ssml.text[ssml.marks[2].ssml_bytes.clone()],
            *"<s>😀終わり。</s>"
        );
    }
}
