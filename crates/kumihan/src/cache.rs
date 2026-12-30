//! Persistent pagination cache.
//!
//! Full display lists cannot be persisted portably (glyph
//! placements reference font-database ids of a live
//! [`crate::Engine`]), but page boundaries can: chapter index
//! plus char range per page, keyed by a fingerprint of the
//! book and the layout settings. A host that restores this
//! cache knows the page count, progress and the page holding
//! any position immediately after restart, and only typesets
//! chapters as they are displayed
//! ([`crate::BookSession::layout_chapter`]).
//!
//! The boundaries also depend on the fonts, so the cache keeps the
//! [`LayoutEnvironmentKey`] of the layout they came from, and
//! [`PaginationCache::check`] fails once the fonts are not the same. The
//! key tells different fonts apart; it does not protect against a cache file
//! that was edited.
//!
//! A cache is made from the [`Pagination`] of a layout of the whole book
//! ([`PaginationCache::from_pagination`]), or chapter by chapter with
//! [`PaginationCache::builder`].
//!
//! The serialised form is a small line-based text format with
//! bounded parsing, because cache files may come from sync or
//! import and are untrusted input.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::book::Book;
#[cfg(test)]
use crate::display::Page;
use crate::fonts::LayoutEnvironmentKey;
use crate::layout::hyphenate::{Tag, WordLang};
use crate::location::{
    moved_page, resume_point, resume_points, BookPosition, CharOffset, MovedText, PageBounds,
    ResumePoint,
};
use crate::pagination::{ChapterSpans, PageSpan, Pagination};
use crate::reading::{self, PageLabel, PageProgress};
use crate::{
    ChapterRange, Color, Error, ErrorKind, GenericFamily, Hyphenation, LayoutSettings,
    LinePitchMode, NonLinear, TextRange, WritingMode,
};

/// `en` でない欧文の言語の札を鍵に書く。
fn hash_word_tag(lang: WordLang, h: &mut KeyWriter) {
    let Some(tag) = lang.tag() else {
        return;
    };
    if tag != Tag::EN && tag != Tag::default() {
        h.str("word-language");
        h.str(&tag.text());
    }
}

/// FNV-1a over 64 bits, fed through explicit methods.
///
/// The cache keys are saved to disk, so they must not depend on the Rust
/// version, the platform's byte order or its pointer width. That rules out
/// `std::hash::Hash`, whose output is not promised to stay the same, so
/// every value is written here as bytes of a fixed layout: integers
/// little-endian, strings with their length in front, `Option`s with a
/// one-byte tag.
pub(crate) struct KeyWriter(u64);

impl KeyWriter {
    pub(crate) fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub(crate) fn finish(&self) -> u64 {
        self.0
    }

    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    pub(crate) fn u8(&mut self, value: u8) {
        self.bytes(&[value]);
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    pub(crate) fn usize(&mut self, value: usize) {
        self.u64(value as u64);
    }

    fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    fn f32(&mut self, value: f32) {
        self.bytes(&value.to_bits().to_le_bytes());
    }

    pub(crate) fn str(&mut self, value: &str) {
        self.usize(value.len());
        self.bytes(value.as_bytes());
    }

    fn color(&mut self, value: Color) {
        self.bytes(&value.to_array());
    }

    fn option<T>(&mut self, value: Option<T>, write: impl FnOnce(&mut Self, T)) {
        match value {
            None => self.u8(0),
            Some(value) => {
                self.u8(1);
                write(self, value);
            }
        }
    }
}

const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHED_PAGES: usize = 200_000;

/// 保存する 1 ページの境。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CachedPage {
    chapter_index: usize,
    char_start: CharOffset,
    char_end: CharOffset,
    has_text: bool,
    vertical: bool,
}

impl CachedPage {
    fn new(chapter_index: usize, span: PageSpan) -> Self {
        Self {
            chapter_index,
            char_start: span.start,
            char_end: span.end,
            has_text: span.has_text,
            vertical: span.vertical,
        }
    }

    fn bounds(&self) -> PageBounds {
        PageBounds {
            chapter_index: self.chapter_index,
            start: self.char_start,
            end: self.char_end,
            has_text: self.has_text,
        }
    }
}

/// Where the pages of a whole book begin and end, for one set of settings and
/// one font environment: the [`LayoutEnvironmentKey`] of the layout the pages
/// came from. Save it with [`to_text`](PaginationCache::to_text) and read it
/// back with [`from_text`](PaginationCache::from_text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaginationCache {
    book_key: u64,
    settings_key: u64,
    environment_key: LayoutEnvironmentKey,
    pages: Vec<CachedPage>,
    /// 移して置いた字の範囲（[`MovedText`]）。ページの番号の順。
    moved: Vec<MovedText>,
    /// 始まりの位置で引き直すと戻れないページ（[`resume_points`]）。ページと `moved` から作る。
    resume: Vec<(usize, Option<ResumePoint>)>,
    /// ページが章の順、章の中は位置の順に並んでいる。そのときは二分探索で引く。
    /// 読み込んだテキストは並んでいないことがあり、そのときは頭から引く。
    ordered: bool,
}

/// Makes a [`PaginationCache`] from layouts of single chapters (or of the whole
/// book), so that the pages of the book never have to be held at once. From
/// [`PaginationCache::builder`].
#[derive(Debug)]
pub struct PaginationCacheBuilder {
    book_key: u64,
    settings_key: u64,
    environment_key: LayoutEnvironmentKey,
    /// 本の流れの章の番号。
    flow: Vec<usize>,
    chapters: BTreeMap<usize, ChapterSpans>,
    pages: usize,
}

/// Which of the three things a [`PaginationCache`] was made for is not the one
/// given now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StaleReason {
    /// The book.
    Book,
    /// The layout settings.
    Settings,
    /// The fonts and limits ([`LayoutEnvironmentKey`]).
    Environment,
}

/// Why a [`PaginationCache`] could not be made, read or used.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CacheError {
    /// Malformed text or a violation of the format.
    Invalid(String),
    /// A cache version this build does not understand.
    UnsupportedVersion(u32),
    /// The cache, or a layout given to the builder, was made for another book,
    /// other settings or other fonts.
    Stale(StaleReason),
    /// A chapter given to the builder is not in the reading flow of the book.
    ChapterOutOfRange(usize),
    /// A chapter given to the builder twice has different pages.
    ChapterConflict(usize),
    /// The pages are not those of the whole book: a layout of one chapter was
    /// given where the whole book is needed, or chapters of the reading flow
    /// were not added to the builder.
    Incomplete,
    /// More than 200,000 pages.
    TooManyPages,
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CacheError::Invalid(m) => write!(f, "invalid pagination cache: {m}"),
            CacheError::UnsupportedVersion(v) => {
                write!(f, "unsupported pagination cache version {v}")
            }
            CacheError::Stale(reason) => {
                let what = match reason {
                    StaleReason::Book => "book",
                    StaleReason::Settings => "settings",
                    StaleReason::Environment => "fonts and limits",
                };
                write!(f, "pagination cache was made for other {what}")
            }
            CacheError::ChapterOutOfRange(i) => {
                write!(f, "chapter {i} is not in the reading flow of the book")
            }
            CacheError::ChapterConflict(i) => {
                write!(f, "chapter {i} was given twice with different pages")
            }
            CacheError::Incomplete => write!(f, "the pages are not those of the whole book"),
            CacheError::TooManyPages => {
                write!(f, "more than {MAX_CACHED_PAGES} pages")
            }
        }
    }
}

impl std::error::Error for CacheError {}

/// [`ErrorKind::LimitExceeded`] for [`CacheError::TooManyPages`] and
/// [`ErrorKind::InvalidInput`] for the others, with the [`CacheError`] as the
/// [`source`](std::error::Error::source).
impl From<CacheError> for Error {
    fn from(error: CacheError) -> Self {
        let kind = match error {
            CacheError::TooManyPages => ErrorKind::LimitExceeded,
            _ => ErrorKind::InvalidInput,
        };
        Error::cache(kind, error)
    }
}

// テスト用：`book_cache_key` が本の中身を全部なめた回数（スレッドごと）。
#[cfg(test)]
thread_local! {
    pub(crate) static FINGERPRINT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Key of the book identity and chapter shape. Two
/// different editions of a book (different chapter lengths)
/// must not share a cache.
///
/// The same book gives the same key on every run, Rust version and
/// platform, so a key saved in a [`PaginationCache`] can be compared with
/// one computed later. It is made from an opened [`Book`] and only says
/// whether a saved page layout still fits.
pub(crate) fn book_cache_key(book: &Book) -> u64 {
    keyed_book(book).0
}

/// [`book_cache_key`] と、読み直せば読めるかもしれない章の失敗の最初の 1 件。あれば、その鍵は
/// 覚えない。
pub(crate) fn keyed_book(book: &Book) -> (u64, Option<crate::Error>) {
    let mut retry = None;
    #[cfg(test)]
    FINGERPRINT_CALLS.with(|c| c.set(c.get() + 1));
    let mut h = KeyWriter::new();
    h.str(book.title());
    h.option(book.metadata().identifier.as_deref(), KeyWriter::str);
    h.usize(book.chapter_len());
    for chapter in book.chapters() {
        h.str(chapter.href());
        // Two different books (or editions) with equal-length
        // chapters must not share cached pages, so the content
        // goes in, not just its length. An EPUB chapter is told
        // by the CRC and size of its entry, which the ZIP index
        // has without reading the chapter; the CRC is checked
        // whenever the chapter is read.
        if let Some((crc, size)) = chapter.part().marks.entry_stamp {
            // 本文の長さとしてありえない値。本文を書いた鍵とも、読めない章とも違う。
            h.usize(usize::MAX - 1);
            h.u64(u64::from(crc));
            h.u64(size);
            h.bool(chapter.linear());
            continue;
        }
        match chapter.shared_xhtml() {
            Ok(xhtml) => h.str(&xhtml),
            // 読めない章は、本文の長さとしてありえない値だけを書く。空の章とも、読めた回とも、
            // 同じ鍵にしない。
            Err(error) => {
                if retry.is_none() && crate::book::is_retryable_read(&error) {
                    retry = Some(error.in_chapter(chapter.index()));
                }
                h.usize(usize::MAX);
            }
        }
        h.bool(chapter.linear());
    }
    h.str(book.book_css());
    // 組み立てた本の章のシートは、本全体の CSS にも章の本文にも入らないので、ここで書く。
    if book.layered_css {
        h.str("built-book");
        for (href, css) in book.css_files() {
            h.str(href);
            h.str(css);
        }
    }
    h.bool(book.is_vertical());
    // 本の言語が決める漢字の字体の地域。言語の札そのものでなく決めた地域を書くので、同じ地域に
    // なる札どうしは鍵が同じになる。決められない本（言語なしを含む）は何も書かず、前の鍵のまま。
    if let Some(han) = book.han_form() {
        h.str("han-form");
        h.u8(han.code());
    }
    // 欧文の本は本文の家族が変わる。本の言語がそう言うときだけ書く。本文の見本は章の中身で決まり、
    // 章は上で書いている。
    // 英語の本は語を辞書で分ける。ほかの欧文の本と組みが違う。
    // 辞書は札の地域まで見て選ぶので、`en` と違う札の本は札も書く。
    if let Some(lang) = book.word_lang() {
        if lang.is_english() {
            h.str("english-book");
        }
        hash_word_tag(lang, &mut h);
    }
    if book.latin_by_language() == Some(true) {
        h.str("latin-book");
    }
    // Walk the images by href: a `HashMap` has no stable order.
    let hrefs: Vec<&str> = book.image_hrefs().collect();
    h.usize(hrefs.len());
    for href in hrefs {
        h.str(href);
        h.usize(book.image(href).map_or(0, |bytes| bytes.len()));
    }
    // 字体を差し替えると行の折り返しが変わる。字体の無い本の鍵には何も足さない。
    let mut fonts: Vec<&str> = book.font_hrefs().collect();
    fonts.sort_unstable();
    for href in fonts {
        h.str("font");
        h.str(href);
        // 読めない字体は、長さとしてありえない値を書く。
        let Ok(Some(bytes)) = book.font_bytes(href) else {
            h.usize(usize::MAX);
            continue;
        };
        h.usize(bytes.len());
        // 組み立てた本は同じ名前と長さで字体を差し替えられる。初めと終わりの 64 KiB ずつを読む。
        // 字体の表の一覧は初めにあり、表ごとの検査値を持つ。
        if book.layered_css {
            h.str(&crate::BookFingerprint::of_bytes(&bytes).to_string());
        }
    }
    (h.finish(), retry)
}

impl LayoutSettings {
    /// Key of every setting that moves page boundaries. The colours
    /// ([`text_color`](LayoutSettings::text_color),
    /// [`background_color`](LayoutSettings::background_color) and
    /// [`override_css_color`](LayoutSettings::override_css_color)) are not in
    /// it; [`color_scheme`](LayoutSettings::color_scheme) is, since the style
    /// sheet of a book may lay out differently in the dark.
    ///
    /// The key is made from the values layout uses, after the ranges of
    /// [`LayoutSettings::validate`] are applied, so two settings that lay out
    /// the same share a key. It is the same on every run, Rust version and
    /// platform, and a [`PaginationCache`] saves it.
    pub fn pagination_key(&self) -> u64 {
        settings_cache_key(self)
    }
}

/// [`LayoutSettings::pagination_key`] の中身。
pub(crate) fn settings_cache_key(settings: &LayoutSettings) -> u64 {
    // 組版は範囲に丸めた値で行うので、鍵も丸めた値で作る（範囲の中の値は変わらない）。
    let rounded = settings.normalized();
    // 欄を 1 つ足すと、ここがコンパイルエラーになるように、`..` を付けずに
    // すべての欄を取り出す。鍵に入れる欄は、ここで決める。
    let LayoutSettings {
        page_width,
        page_height,
        margin,
        margin_top,
        margin_right,
        margin_bottom,
        margin_left,
        first_page_side,
        max_line_length,
        font_size,
        font_family,
        override_css_font_family,
        latin_font_family,
        generic_families,
        line_pitch,
        line_pitch_mode,
        ruby_scale,
        ruby_visible,
        letter_spacing,
        writing_mode,
        text_color: _,
        background_color: _,
        override_css_color: _,
        non_linear,
        color_scheme,
        user_css,
        default_language: _,
        hyphenation,
    } = &rounded;
    let mut h = KeyWriter::new();
    for v in [page_width, page_height] {
        h.f32(*v);
    }
    h.option(*margin, KeyWriter::f32);
    for v in [font_size, ruby_scale, letter_spacing] {
        h.f32(*v);
    }
    h.str(font_family);
    // 名前のある並びがあるときだけ書き、前の設定の鍵は変えない。引くときと同じく前後の空白は除き、
    // 空の名前は数えない。大文字・小文字は綴りのまま書く（綴りがちょうど同じ家族を先に引くため）。
    for (generic, names) in generic_families {
        let names: Vec<&str> = names
            .iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .collect();
        if names.is_empty() {
            continue;
        }
        h.str("generic-family");
        // 列挙の番号は保存されるので、ここで固定する。
        h.u8(match generic {
            GenericFamily::Serif => 0,
            GenericFamily::SansSerif => 1,
            GenericFamily::Monospace => 2,
            GenericFamily::Cursive => 3,
            GenericFamily::Fantasy => 4,
            GenericFamily::Math => 5,
        });
        h.u64(names.len() as u64);
        for name in names {
            h.str(name);
        }
    }
    // 既定の値は書かず、前の設定の鍵を変えない。
    if *override_css_font_family {
        h.str("override-css-font-family");
    }
    if let Some(latin) = latin_font_family
        .as_deref()
        .filter(|latin| !latin.is_empty())
    {
        h.str("latin-font-family");
        h.str(latin);
    }
    h.option(*line_pitch, KeyWriter::f32);
    // `line_pitch` があるときだけ組み方が変わる。既定の値では書かず、前の設定の鍵を変えない。
    if line_pitch.is_some() && *line_pitch_mode == LinePitchMode::Base {
        h.str("line-pitch-base");
    }
    if let Some(css) = user_css.as_deref().filter(|css| !css.is_empty()) {
        h.str("user-css");
        h.str(css);
    }
    // 指定が無いときは書かず、前の設定の鍵を変えない。
    if let Some(side) = first_page_side {
        h.str("first-page-side");
        h.u8(match side {
            crate::PageSide::Left => 0,
            crate::PageSide::Right => 1,
        });
    }
    // 列挙の番号は保存されるので、並び順に頼らず、ここで固定する。
    h.option(*writing_mode, |h, mode| {
        h.u8(match mode {
            WritingMode::Vertical => 0,
            WritingMode::Horizontal => 1,
        });
    });
    for v in [
        margin_top,
        margin_right,
        margin_bottom,
        margin_left,
        max_line_length,
    ] {
        h.option(*v, KeyWriter::f32);
    }
    h.bool(*ruby_visible);
    // 色はページの切れ目を変えないので、鍵に入れない。固定した鍵の値を変えないように、
    // 色を指定していないときと同じ値を書く。
    h.option(None::<Color>, KeyWriter::color);
    h.option(None::<Color>, KeyWriter::color);
    h.bool(false);
    // 既定の明るい配色は書かず、前の設定の鍵を変えない。
    match color_scheme {
        crate::ColorScheme::Light => {}
        crate::ColorScheme::Dark => h.str("color-scheme-dark"),
    }
    // Written only for `InFlow`, so a cache made under the default
    // stays valid and the two values never share one.
    if *non_linear == NonLinear::InFlow {
        h.str("non-linear-in-flow");
    }
    // Written only when the language decides a form of Han characters, so a cache made
    // without it stays valid and two tags of one form share a key.
    if let Some(han) = rounded.default_han() {
        h.str("default-han-form");
        h.u8(han.code());
    }
    // 言語を書いていない本を欧文の本にする既定の言語。言語の名前は書かない（`en` と `fr` は同じ組み）。
    if rounded.default_latin() {
        h.str("default-latin");
    }
    if let Some(lang) = rounded.default_word_lang() {
        if lang.is_english() {
            h.str("default-english");
        }
        hash_word_tag(lang, &mut h);
    }
    // 既定の値では書かず、前の設定の鍵を変えない。列挙の番号は保存されるので固定する。
    if *hyphenation != Hyphenation::Auto {
        h.str("hyphenation");
        h.u8(match hyphenation {
            Hyphenation::Auto => 0,
            Hyphenation::FollowCss => 1,
            Hyphenation::Off => 2,
        });
    }
    h.finish()
}

impl PaginationCache {
    /// Version of the serialised form, of the keys it holds and of the pages
    /// a layout produces.
    ///
    /// Raised whenever a saved cache could no longer be trusted: to 2 and 3
    /// when a fix changed where pages break (vertical text-combine, then Latin
    /// word grouping and quotation marks), and to 4 when the keys became stable.
    /// The keys used the standard library's `DefaultHasher` (whose algorithm is
    /// not promised) and walked the images in a `HashMap`'s order, so one book
    /// could give different keys. To 5 when a rule (`<hr>`), a small image in a
    /// line and the choice of a later `font-family` entry changed where pages
    /// break and what they hold. To 6 when a floated block of text began to sit
    /// beside the box after it, which changes line widths and where pages break.
    /// To 7 when a page with no text began to have a range of its own (empty, at its
    /// image or where the previous page ended) and the cache began to tell whether
    /// a page has text. To 8 when the default `LayoutSettings` became 600 x 800 with
    /// a font size of 21 and a margin of 45 (half of each length), so that a cache
    /// saved for the earlier default is not read and every cache is made again for
    /// the new one. To 9 when the cache began to keep the key of the fonts its pages
    /// were laid out with ([`LayoutEnvironmentKey`]), and a `fonts` line was added to
    /// the serialised form. To 10 when page boundaries moved:
    /// a font size the book writes in `px` or `pt` (and a line pitch, an indent or a
    /// letter space written the same way) follows the font size of the settings, the
    /// size keywords and `<big>` take effect, long `pre` lines and words wrap,
    /// justified text is the default, long ruby no longer overlaps its neighbours,
    /// headings stay with what follows them, and declarations with a value that is
    /// not valid are dropped instead of resetting the earlier one. To 11 when the
    /// fonts that stand in for Han characters a font lacks began to follow the main
    /// part of the language of the system (`ja-JP` now gets the Japanese forms), and
    /// to be the Japanese forms when no language is known, and to follow the
    /// language of the book and [`LayoutSettings::default_language`] before that of
    /// the system, so that pages made with other fonts are not read. To 12 when
    /// white space in the text of a book began to be counted as the white space
    /// shown on screen, which moves the character offsets after it, and when the
    /// record began to be made from the page boundaries of a layout, with a
    /// settings key that no longer holds the colours. To 13 when the line breaks
    /// and the tabs of preformatted text began to be characters of the text,
    /// which moves the character offsets after them, and when a `line-height`
    /// written as a length or a percentage began to be inherited as the pixels
    /// of the element that declares it, and lengths in `lh` and `rlh` to follow
    /// it, which moves where pages break,
    /// when warichu began to be set in two lines that break across lines,
    /// when flex boxes with `auto` or `scroll` overflow began to grow to their content and
    /// blocks of the other direction began to wrap,
    /// when a direction set against that of the book began to set every element in it,
    /// when logical properties of a vertical book began to take its sides and `sideways-rl`
    /// and `sideways-lr` began to be read as vertical,
    /// when inline elements began to show their `::before` and `::after` content,
    /// when the styles of elements inside some rubies began to be kept,
    /// when the styles and links of elements inside the base of a ruby with a reading
    /// began to apply to its letters,
    /// when the styles of `rt` and of the elements inside it began to apply to the
    /// reading,
    /// when a `br` inside the base of a ruby began to break the line where it is
    /// written,
    /// when `display: none`, `vertical-align` and `text-emphasis` began to apply
    /// to the base of a ruby with a reading, and punctuation there began to be
    /// trimmed across elements,
    /// when the readings of a `ruby` with several `rt` began to be set pair by pair
    /// (`ruby-merge`), and white space between the parts of a `ruby` stopped
    /// counting as one of its bases,
    /// when a long reading over one character began to start in the middle of a line,
    /// when the split reading of one character stopped leaving one letter on a line,
    /// when the side of a reading began to come from the style of the reading, and a
    /// reading over nothing but a `br` began to be shown,
    /// when the height of a line began to count how far the base of a ruby is raised
    /// and the emphasis marks outside its reading,
    /// when the white space directly inside tables stopped being text and the
    /// white space at the end of a table cell stopped counting towards the width of
    /// its column,
    /// when formulas with an `alttext` began to be typeset as formulas and rows with a tall
    /// formula began to be made taller, which moves page boundaries, when the glyphs of a
    /// formula began to carry the offsets of the characters they come from, which moves the
    /// ranges of pages that hold formulas,
    /// when Latin words began to be split with the bundled dictionary of American English,
    /// when Latin words in vertical text stopped being cut between letters,
    /// when hanging punctuation in table cells and columns stopped going past the space
    /// beside them,
    /// when shorthands began to reset what they leave out, lists began to be numbered one
    /// by one with a space after the marker, pictures began to follow `text-align`, only
    /// paragraphs began to take the default first-line indent, and HTML attributes such as
    /// `align` and the size of an image began to be read,
    /// when the space a float takes began to be a range of positions that ends with its
    /// page,
    /// when a heading stopped being left alone at the end of a page,
    /// when formulas longer than a line began to be split into lines at their operators,
    /// which moves where pages break,
    /// when the `line-height` of each element began to set the height of its lines,
    /// when letters sticking out of those lines began to be kept inside the page, and
    /// columns to be filled by the heights of the lines, which moves where pages break,
    /// when formulas began to be typeset with the font that has a `MATH` table and to take
    /// their sizes from it, and the accents above and below to stretch to the width of
    /// their base, which moves where pages break,
    /// when the fonts of a book entered the book key,
    /// when fonts declared in `<style>` elements or written as `data:` URLs
    /// began to be used, and a book that declares one family with several fonts to
    /// take the one of the chapter,
    /// when a ruby with more than one `rt` began to be split, at a line end or a
    /// `br`, between its pairs of base and reading,
    /// when a ruby longer than a line began to be split wherever it starts,
    /// when a reading longer than a line began to go on in lines of its own,
    /// when `ruby-align` began to spread the shorter of a ruby base and its
    /// reading, with `space-around` where a book says nothing,
    /// when text that `::before` or `::after` adds to an empty `rb` became the base of
    /// that `rb`'s pair, and an `rb` with no text began to count as a base,
    /// when a ruby whose base letters differ in size or `vertical-align` began to put its
    /// reading and its emphasis marks outside the one that reaches farthest,
    /// when `text-indent` percentages began to follow the line length, `first` alone
    /// stopped hanging punctuation at the line end, and `text-underline-offset` and
    /// `-position` began to move underlines,
    /// and when the borders of tables began to take space, with 2px between the cells of a table by
    /// default, which moves the page boundaries of tables, and when the rows of a table written before
    /// or after the body they are placed around stopped being part of the range of the page they are on,
    /// when a `rowspan` began to end at its row group and to reach past 64 rows,
    /// when a bottom caption in a box stopped taking the space at the start of the box,
    /// when a book that declares one family with several fonts began to take, where a
    /// chapter declares none of them, the one declared later,
    /// when a table row taller than a page began to be split between the lines of its
    /// cells, which moves page boundaries, and the text of the cells other than the longest
    /// one in such a row stopped being part of the ranges of its pages,
    /// when the book key of an EPUB began to take the CRC and size of each chapter's
    /// entry instead of its text,
    /// when rows joined by a chain of `rowspan`s began to move to the next page together,
    /// and to be split between pages when they do not fit an empty page, where only a set
    /// of cells that share no row stays part of the ranges of the pages,
    /// when a `data:` URL longer than 8 KiB in an attribute that names a picture stopped
    /// being cut, so that the picture shows,
    /// and when elements with a table `display`, such as `display: table-cell`, began to
    /// be laid out as tables.
    pub const FORMAT: u32 = 13;

    /// The cache of a layout of the whole book, from its
    /// [`Pagination`]: from
    /// [`BookSession::paginate`](crate::BookSession::paginate) or from
    /// [`Layout::pagination`](crate::Layout::pagination).
    ///
    /// ```no_run
    /// # use hayate_kumihan::{cache::PaginationCache, Engine, LayoutControl, LayoutSettings};
    /// # fn example(engine: Engine, book: hayate_kumihan::Book) -> hayate_kumihan::Result<()> {
    /// let settings = LayoutSettings::default();
    /// let mut session = engine.session(&book)?;
    /// let paginated = session.paginate(&settings)?;
    /// let cache = PaginationCache::from_pagination(&paginated.pagination)?;
    /// cache.check(&book, &settings, session.layout_environment_key())?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`CacheError::Incomplete`] for a layout of one chapter (give those to a
    /// [`builder`](PaginationCache::builder)), and [`CacheError::TooManyPages`].
    pub fn from_pagination(pagination: &Pagination) -> Result<Self, CacheError> {
        if !pagination.is_whole_book() {
            return Err(CacheError::Incomplete);
        }
        if pagination.page_count() > MAX_CACHED_PAGES {
            return Err(CacheError::TooManyPages);
        }
        let pages = pagination
            .chapter_spans()
            .flat_map(|(chapter, spans, _)| {
                spans
                    .iter()
                    .map(move |span| CachedPage::new(chapter, *span))
            })
            .collect();
        Ok(Self::assemble(
            pagination.book_key(),
            pagination.settings_key(),
            pagination.layout_environment_key(),
            pages,
            pagination.moved_text().to_vec(),
        ))
    }

    /// A builder for the cache of `book` under `settings`, with the fonts of
    /// `font_key`
    /// ([`BookSession::layout_environment_key`](crate::BookSession::layout_environment_key)).
    ///
    /// ```no_run
    /// # use hayate_kumihan::{cache::PaginationCache, Engine, LayoutSettings};
    /// # fn example(engine: Engine, book: hayate_kumihan::Book) -> hayate_kumihan::Result<()> {
    /// let settings = LayoutSettings::default();
    /// let mut session = engine.session(&book)?;
    /// let mut builder =
    ///     PaginationCache::builder(&book, &settings, session.layout_environment_key())?;
    /// for chapter in 0..book.chapters().len() {
    ///     if book.chapter(chapter).is_some_and(|c| c.in_flow(settings.non_linear)) {
    ///         let layout = session.layout_chapter(chapter, &settings)?;
    ///         builder.push(&layout.pagination())?;
    ///     }
    /// }
    /// let cache = builder.finish()?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// When reading a chapter fails in a way that may succeed if tried again
    /// ([`ErrorKind::Io`]): a cache made then would not
    /// match the book once it can be read. A broken chapter gets a key of its
    /// own.
    pub fn builder(
        book: &Book,
        settings: &LayoutSettings,
        font_key: LayoutEnvironmentKey,
    ) -> crate::Result<PaginationCacheBuilder> {
        let (book_key, retry) = keyed_book(book);
        if let Some(error) = retry {
            return Err(error);
        }
        Ok(PaginationCacheBuilder {
            book_key,
            settings_key: settings.pagination_key(),
            environment_key: font_key,
            flow: book
                .chapters()
                .filter(|chapter| settings.non_linear.includes_linear(chapter.linear()))
                .map(|chapter| chapter.index())
                .collect(),
            chapters: BTreeMap::new(),
            pages: 0,
        })
    }

    fn assemble(
        book_key: u64,
        settings_key: u64,
        environment_key: LayoutEnvironmentKey,
        pages: Vec<CachedPage>,
        moved: Vec<MovedText>,
    ) -> Self {
        let ordered = pages.windows(2).all(|pair| {
            let (a, b) = (&pair[0], &pair[1]);
            a.chapter_index < b.chapter_index
                || (a.chapter_index == b.chapter_index
                    && a.char_start <= b.char_start
                    && (!a.has_text || a.char_end <= b.char_start))
        });
        let bounds: Vec<_> = pages.iter().map(CachedPage::bounds).collect();
        Self {
            book_key,
            settings_key,
            environment_key,
            resume: resume_points(&bounds, &moved),
            pages,
            moved,
            ordered,
        }
    }

    /// 組んだページの列から作る。組んだ結果でない並びを引く検査で使う。
    #[cfg(test)]
    pub(crate) fn from_pages(
        book: &Book,
        settings: &LayoutSettings,
        font_key: LayoutEnvironmentKey,
        pages: &[Page],
    ) -> Self {
        let moved = ChapterSpans::of(pages).moved;
        let pages = pages
            .iter()
            .map(|page| CachedPage::new(page.chapter_index, PageSpan::of(page)))
            .collect();
        Self::assemble(
            book_cache_key(book),
            settings.pagination_key(),
            font_key,
            pages,
            moved,
        )
    }

    /// Whether the cache can be used for `book` under `settings` with the fonts
    /// of `font_key`, the key of the fonts now
    /// ([`BookSession::layout_environment_key`](crate::BookSession::layout_environment_key)).
    ///
    /// # Errors
    ///
    /// [`CacheError::Stale`], saying which of the three is not the same.
    pub fn check(
        &self,
        book: &Book,
        settings: &LayoutSettings,
        font_key: LayoutEnvironmentKey,
    ) -> Result<(), CacheError> {
        check_keys(
            (self.book_key, self.settings_key, self.environment_key),
            (book_cache_key(book), settings.pagination_key(), font_key),
        )
    }

    /// The number of pages.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// The range of the text on the page at `page_index`, the
    /// [`Page::range`](crate::Page::range) of that page. `None` when there is no
    /// such page.
    pub fn page_range(&self, page_index: usize) -> Option<ChapterRange> {
        let page = self.pages.get(page_index)?;
        Some(ChapterRange::new(
            page.chapter_index,
            TextRange::new(page.char_start, page.char_end),
        ))
    }

    /// A position to save for the page at `page_index`, the answer
    /// [`Page::resume_position`](crate::Page::resume_position) gives for the
    /// pages of the same layout: [`page_for_position`](Self::page_for_position)
    /// returns that page for it. `None` when there is no such page, and for the
    /// pages no position leads back to.
    pub fn position_of_page(&self, page_index: usize) -> Option<BookPosition> {
        let page = self.pages.get(page_index)?;
        resume_point(&self.resume, page_index, page.char_start)
            .map(|point| BookPosition::new(page.chapter_index, point.offset))
    }

    /// 章 `chapter_index` のページの番号の範囲。`ordered` のときだけ使う。
    fn chapter_pages(&self, chapter_index: usize) -> Range<usize> {
        let start = self
            .pages
            .partition_point(|page| page.chapter_index < chapter_index);
        let len = self.pages[start..].partition_point(|page| page.chapter_index == chapter_index);
        start..start + len
    }

    /// Page index holding a position, from boundaries alone. It gives the same
    /// answer as [`BookPosition::page_in`] does for the pages these boundaries
    /// were made from.
    pub fn page_for_position(&self, position: BookPosition) -> Option<usize> {
        if let Some(page) = self.moved_page_of(position.chapter_index, position.char_offset) {
            return Some(page);
        }
        if !self.ordered {
            return position.page_among(self.pages.iter().map(CachedPage::bounds));
        }
        let chapter = self.chapter_pages(position.chapter_index);
        let pages = &self.pages[chapter.clone()];
        // 位置より前の字のあるページは、位置のすぐ前の 1 枚だけが答えになりうる。そこから引く。
        let after = pages.partition_point(|page| page.char_start < position.char_offset);
        let from = pages[..after]
            .iter()
            .rposition(|page| page.has_text)
            .unwrap_or(0);
        position
            .page_among(pages[from..].iter().map(CachedPage::bounds))
            .map(|i| chapter.start + from + i)
    }

    /// 章 `chapter_index` の `offset` の字を、書いた順と違う所へ移して置いたページ。
    fn moved_page_of(&self, chapter_index: usize, offset: CharOffset) -> Option<usize> {
        if self.ordered {
            return moved_page(&self.moved, self.chapter_pages(chapter_index), offset);
        }
        self.moved
            .iter()
            .find(|m| {
                self.pages[m.page].chapter_index == chapter_index
                    && m.start <= offset
                    && offset < m.end
            })
            .map(|m| m.page)
    }

    /// The page numbers of `position`, the same as
    /// [`BookPosition::page_progress_in`] gives for the pages these boundaries
    /// were made from. `None` when the cache has no page of the chapter.
    pub fn page_progress(&self, position: BookPosition) -> Option<PageProgress> {
        let page_index = self.page_for_position(position)?;
        let chapter = position.chapter_index;
        let (chapter_page_index, chapter_remaining_pages) = if self.ordered {
            let pages = self.chapter_pages(chapter);
            (page_index - pages.start, pages.end - 1 - page_index)
        } else {
            let count = |pages: &[CachedPage]| {
                pages
                    .iter()
                    .filter(|page| page.chapter_index == chapter)
                    .count()
            };
            (
                count(&self.pages[..page_index]),
                count(&self.pages[page_index + 1..]),
            )
        };
        Some(PageProgress {
            page_index,
            total_pages: self.pages.len(),
            remaining_pages: self.pages.len() - 1 - page_index,
            chapter_page_index,
            chapter_total_pages: chapter_page_index + 1 + chapter_remaining_pages,
            chapter_remaining_pages,
        })
    }

    /// Labels for the pages, the same as
    /// [`Book::page_labels`] gives for the pages
    /// these boundaries were made from. `book` is the book of the cache.
    ///
    /// # Errors
    ///
    /// As [`Book::page_labels`].
    pub fn page_labels(&self, book: &Book) -> crate::Result<Vec<PageLabel>> {
        reading::labels_of(
            book,
            self.pages.iter().map(CachedPage::bounds),
            |chapter, offset| self.moved_page_of(chapter, offset),
        )
    }

    /// Serialise to the line-based cache format.
    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(64 + self.pages.len() * 24);
        out.push_str(&format!(
            "hayate-pagination-cache {}\nbook {:016x}\nsettings {:016x}\nfonts {:016x}\npages {}\n",
            Self::FORMAT,
            self.book_key,
            self.settings_key,
            self.environment_key.0,
            self.pages.len()
        ));
        for p in &self.pages {
            out.push_str(&format!(
                "{} {} {} {} {}\n",
                p.chapter_index,
                p.char_start,
                p.char_end,
                u8::from(p.has_text),
                u8::from(p.vertical)
            ));
        }
        // 表の行を移した本だけに付く。無い本の記録は、この節を持たない。
        if !self.moved.is_empty() {
            out.push_str(&format!("moved {}\n", self.moved.len()));
            for m in &self.moved {
                out.push_str(&format!("{} {} {}\n", m.page, m.start, m.end));
            }
        }
        out
    }

    /// Parse the cache format with bounds on size and counts.
    ///
    /// # Errors
    ///
    /// [`CacheError::UnsupportedVersion`], [`CacheError::TooManyPages`] for a
    /// text of more than 200,000 pages, and [`CacheError::Invalid`].
    pub fn from_text(text: &str) -> Result<Self, CacheError> {
        if text.len() > MAX_CACHE_BYTES {
            return Err(CacheError::Invalid("input too large".into()));
        }
        let mut lines = text.lines();
        let header = lines
            .next()
            .ok_or_else(|| CacheError::Invalid("empty".into()))?;
        let version: u32 = header
            .strip_prefix("hayate-pagination-cache ")
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| CacheError::Invalid("bad header".into()))?;
        if version != Self::FORMAT {
            return Err(CacheError::UnsupportedVersion(version));
        }
        let parse_hex = |line: Option<&str>, key: &str| -> Result<u64, CacheError> {
            line.and_then(|l| l.strip_prefix(key))
                .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
                .ok_or_else(|| CacheError::Invalid(format!("bad {key} line")))
        };
        let book_key = parse_hex(lines.next(), "book ")?;
        let settings_key = parse_hex(lines.next(), "settings ")?;
        let environment_key = LayoutEnvironmentKey(parse_hex(lines.next(), "fonts ")?);
        let count: usize = lines
            .next()
            .and_then(|l| l.strip_prefix("pages "))
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| CacheError::Invalid("bad pages line".into()))?;
        if count > MAX_CACHED_PAGES {
            return Err(CacheError::TooManyPages);
        }
        let mut pages = Vec::with_capacity(count);
        for _ in 0..count {
            let line = lines
                .next()
                .ok_or_else(|| CacheError::Invalid("truncated".into()))?;
            let mut parts = line.split_whitespace();
            let mut next_usize = || -> Result<usize, CacheError> {
                parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| CacheError::Invalid("bad page line".into()))
            };
            let chapter_index = next_usize()?;
            let char_start = next_usize()?;
            let char_end = next_usize()?;
            let has_text = next_usize()? != 0;
            let vertical = next_usize()? != 0;
            if char_end < char_start {
                return Err(CacheError::Invalid("inverted char range".into()));
            }
            pages.push(CachedPage {
                chapter_index,
                char_start: CharOffset::new(char_start),
                char_end: CharOffset::new(char_end),
                has_text,
                vertical,
            });
        }
        let mut moved = Vec::new();
        if let Some(count) = lines.next().and_then(|l| l.strip_prefix("moved ")) {
            let count: usize = count
                .trim()
                .parse()
                .ok()
                .ok_or_else(|| CacheError::Invalid("bad moved line".into()))?;
            // 数は信じて確保せず、行を読むたびに足す。数だけの行は、足りない行で断る。
            for _ in 0..count {
                let line = lines
                    .next()
                    .ok_or_else(|| CacheError::Invalid("truncated".into()))?;
                let mut parts = line.split_whitespace();
                let mut next_usize = || -> Result<usize, CacheError> {
                    parts
                        .next()
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| CacheError::Invalid("bad moved line".into()))
                };
                let page = next_usize()?;
                let start = next_usize()?;
                let end = next_usize()?;
                // 章はページの順に並び、章の中の範囲は始まりの順で重ならない。
                let after_last = page < pages.len()
                    && moved.last().is_none_or(|m: &MovedText| {
                        if pages[m.page].chapter_index == pages[page].chapter_index {
                            m.end.get() <= start
                        } else {
                            m.page < page
                        }
                    });
                if end < start || !after_last {
                    return Err(CacheError::Invalid("bad moved line".into()));
                }
                moved.push(MovedText {
                    page,
                    start: CharOffset::new(start),
                    end: CharOffset::new(end),
                });
            }
        }
        Ok(Self::assemble(
            book_key,
            settings_key,
            environment_key,
            pages,
            moved,
        ))
    }
}

/// 作ったときの鍵（本・設定・字体）と、今の鍵を比べる。
fn check_keys(
    made: (u64, u64, LayoutEnvironmentKey),
    now: (u64, u64, LayoutEnvironmentKey),
) -> Result<(), CacheError> {
    let reason = if made.0 != now.0 {
        StaleReason::Book
    } else if made.1 != now.1 {
        StaleReason::Settings
    } else if made.2 != now.2 {
        StaleReason::Environment
    } else {
        return Ok(());
    };
    Err(CacheError::Stale(reason))
}

impl PaginationCacheBuilder {
    /// Add the chapters of a layout, in any order:
    /// [`Layout::pagination`](crate::Layout::pagination) of
    /// [`BookSession::layout_chapter`](crate::BookSession::layout_chapter). A
    /// chapter that could not be typeset has the one page that says so, and is
    /// added like any other. When an error is returned nothing was added.
    ///
    /// # Errors
    ///
    /// [`CacheError::Stale`] when the pages were made for another book, other
    /// settings or other fonts, [`CacheError::ChapterOutOfRange`],
    /// [`CacheError::ChapterConflict`] and [`CacheError::TooManyPages`].
    pub fn push(&mut self, pagination: &Pagination) -> Result<(), CacheError> {
        check_keys(
            (
                pagination.book_key(),
                pagination.settings_key(),
                pagination.layout_environment_key(),
            ),
            (self.book_key, self.settings_key, self.environment_key),
        )?;
        let mut pages = self.pages;
        for (chapter, spans, moved) in pagination.chapter_spans() {
            if self.flow.binary_search(&chapter).is_err() {
                return Err(CacheError::ChapterOutOfRange(chapter));
            }
            match self.chapters.get(&chapter) {
                Some(added) if added.pages[..] != *spans || added.moved != moved => {
                    return Err(CacheError::ChapterConflict(chapter));
                }
                Some(_) => {}
                None => pages = pages.saturating_add(spans.len()),
            }
        }
        if pages > MAX_CACHED_PAGES {
            return Err(CacheError::TooManyPages);
        }
        for (chapter, spans, moved) in pagination.chapter_spans() {
            self.chapters
                .entry(chapter)
                .or_insert_with(|| ChapterSpans {
                    pages: spans.to_vec(),
                    moved,
                });
        }
        self.pages = pages;
        Ok(())
    }

    /// The cache of the chapters added, in the order of the book.
    ///
    /// # Errors
    ///
    /// [`CacheError::Incomplete`] when a chapter of the reading flow was not
    /// added.
    pub fn finish(self) -> Result<PaginationCache, CacheError> {
        if self
            .flow
            .iter()
            .any(|chapter| !self.chapters.contains_key(chapter))
        {
            return Err(CacheError::Incomplete);
        }
        let mut pages = Vec::with_capacity(self.pages);
        let mut moved = Vec::new();
        for (chapter, spans) in &self.chapters {
            let first = pages.len();
            moved.extend(spans.moved.iter().map(|m| MovedText {
                page: m.page + first,
                ..*m
            }));
            pages.extend(
                spans
                    .pages
                    .iter()
                    .map(|span| CachedPage::new(*chapter, *span)),
            );
        }
        Ok(PaginationCache::assemble(
            self.book_key,
            self.settings_key,
            self.environment_key,
            pages,
            moved,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    fn book_with_images(count: usize) -> Book {
        let mut book = BookParts {
            title: "t".into(),
            ..BookParts::default()
        };
        for i in 0..count {
            book.insert_image(format!("images/{i:02}.png"), vec![i as u8; i + 1]);
        }
        book.into_book()
    }

    #[test]
    fn the_book_key_does_not_depend_on_the_order_images_were_added() {
        // Every `HashMap` has its own random order, so building the same
        // book many times would give different keys if the key followed it.
        let first = book_cache_key(&book_with_images(16));
        for _ in 0..20 {
            assert_eq!(book_cache_key(&book_with_images(16)), first);
        }
        let mut reversed = BookParts {
            title: "t".into(),
            ..BookParts::default()
        };
        for i in (0..16).rev() {
            reversed.insert_image(format!("images/{i:02}.png"), vec![i as u8; i + 1]);
        }
        let reversed = reversed.into_book();
        assert_eq!(book_cache_key(&reversed), first);
        assert_ne!(book_cache_key(&book_with_images(15)), first);
    }

    /// The settings that were the default when the fixed keys below were taken
    /// (a page of 1200 x 1600, a font size of 42, a margin of 90 and the
    /// family `Noto Serif CJK JP`).
    fn earlier_default_settings() -> LayoutSettings {
        LayoutSettings {
            page_width: 1200.0,
            page_height: 1600.0,
            margin: Some(90.0),
            font_size: 42.0,
            font_family: "Noto Serif CJK JP".to_string(),
            ..LayoutSettings::default()
        }
    }

    #[test]
    fn the_keys_are_fixed_numbers() {
        // The keys are saved to disk, so these values must not change with
        // the Rust version or the platform. Change them only together with
        // `PaginationCache::FORMAT`.
        assert_eq!(
            book_cache_key(&BookParts::default().into_book()),
            BOOK_KEY_OF_AN_EMPTY_BOOK
        );
        assert_eq!(
            settings_cache_key(&earlier_default_settings()),
            SETTINGS_KEY_OF_THE_EARLIER_DEFAULTS
        );
        assert_eq!(
            settings_cache_key(&LayoutSettings::default()),
            SETTINGS_KEY_OF_THE_DEFAULTS
        );
    }

    /// The settings with one field changed from the defaults, each with the
    /// key it must give. The keys are saved to disk, so they were taken once
    /// from the code that read the fields one by one, before the key was
    /// written as a destructuring of every field, and must not change.
    fn one_field_changed() -> Vec<(&'static str, LayoutSettings, u64)> {
        // From the settings that were the default when the keys were taken: the
        // keys do not follow a change of the default.
        let base = earlier_default_settings;
        let mut cases = Vec::new();
        let mut add = |name: &'static str, change: &dyn Fn(&mut LayoutSettings), key: u64| {
            let mut settings = base();
            change(&mut settings);
            cases.push((name, settings, key));
        };
        add(
            "page_width",
            &|s| s.page_width = 1000.0,
            16_783_356_896_818_368_148,
        );
        add(
            "page_height",
            &|s| s.page_height = 1500.0,
            7_752_816_545_019_060_217,
        );
        add(
            "margin",
            &|s| s.margin = Some(80.0),
            16_229_896_512_171_988_332,
        );
        add(
            "margin_top",
            &|s| s.margin_top = Some(11.0),
            9_502_816_402_729_431_568,
        );
        add(
            "margin_right",
            &|s| s.margin_right = Some(12.0),
            4_465_377_723_912_258_944,
        );
        add(
            "margin_bottom",
            &|s| s.margin_bottom = Some(13.0),
            7_709_688_047_953_808_848,
        );
        add(
            "margin_left",
            &|s| s.margin_left = Some(14.0),
            1_773_620_991_005_013_216,
        );
        add(
            "max_line_length",
            &|s| s.max_line_length = Some(700.0),
            3_800_734_702_860_690_628,
        );
        add(
            "font_size",
            &|s| s.font_size = 40.0,
            12_051_352_726_590_197_432,
        );
        add(
            "font_family",
            &|s| s.font_family = "Other Serif".to_string(),
            1_119_737_900_608_834_400,
        );
        add(
            "line_pitch",
            &|s| s.line_pitch = Some(60.0),
            7_651_942_324_463_852_433,
        );
        add(
            "ruby_scale",
            &|s| s.ruby_scale = 0.4,
            2_442_257_866_124_928_142,
        );
        add(
            "ruby_visible",
            &|s| s.ruby_visible = false,
            7_980_175_097_220_624_273,
        );
        add(
            "letter_spacing",
            &|s| s.letter_spacing = 2.0,
            13_424_252_253_619_810_240,
        );
        add(
            "writing_mode_vertical",
            &|s| s.writing_mode = Some(WritingMode::Vertical),
            16_084_169_645_789_187_561,
        );
        add(
            "writing_mode_horizontal",
            &|s| s.writing_mode = Some(WritingMode::Horizontal),
            13_251_344_950_509_385_488,
        );
        add(
            "color_scheme_dark",
            &|s| s.color_scheme = crate::ColorScheme::Dark,
            10_297_533_624_127_056_559,
        );
        add(
            "non_linear_in_flow",
            &|s| s.non_linear = NonLinear::InFlow,
            13_099_188_306_902_777_398,
        );
        add(
            "default_language",
            &|s| s.default_language = Some("ko-KR".to_string()),
            2_931_457_425_311_056_246,
        );
        add(
            "every_field",
            &|s| {
                s.page_width = 1000.0;
                s.page_height = 1500.0;
                s.margin = Some(80.0);
                s.margin_top = Some(11.0);
                s.margin_right = Some(12.0);
                s.margin_bottom = Some(13.0);
                s.margin_left = Some(14.0);
                s.max_line_length = Some(700.0);
                s.font_size = 40.0;
                s.font_family = "Other Serif".to_string();
                s.line_pitch = Some(60.0);
                s.ruby_scale = 0.4;
                s.ruby_visible = false;
                s.letter_spacing = 2.0;
                s.writing_mode = Some(WritingMode::Vertical);
                s.text_color = Some(Color::rgb(1, 2, 3));
                s.background_color = Some(Color::rgba(4, 5, 6, 7));
                s.override_css_color = true;
                s.non_linear = NonLinear::InFlow;
                s.default_language = Some("ko".to_string());
            },
            6_485_373_912_421_701_714,
        );
        cases
    }

    /// The key holds the form of Han characters a language decides, not the tag: tags of one form
    /// share a key, and a tag that decides none is the same as no tag.
    #[test]
    fn the_default_language_is_in_the_key_as_the_form_it_decides() {
        let key = |tag: Option<&str>| {
            let mut s = earlier_default_settings();
            s.default_language = tag.map(str::to_string);
            settings_cache_key(&s)
        };
        assert_eq!(key(Some("ko")), key(Some("ko-KR")));
        assert_eq!(key(Some("zh-CN")), key(Some("zh-Hans")));
        assert_eq!(key(Some("zh_TW.Big5")), key(Some("zh-Hant")));
        assert_ne!(key(Some("ja")), key(Some("ko")));
        assert_ne!(key(Some("zh-TW")), key(Some("zh-HK")));
        assert_ne!(key(Some("ja")), key(None));
        // No tag, an unknown language and text that is not a tag leave the key as it was.
        for tag in ["", "\u{0}", "not a tag"] {
            assert_eq!(key(Some(tag)), key(None), "{tag:?}");
        }
        // A language other than Japanese, Korean and Chinese makes books without a language Latin books.
        assert_ne!(key(Some("fr")), key(None));
        // Dictionaries are picked by the tag, so each of these languages has its own key.
        assert_ne!(key(Some("fr")), key(Some("de")));
        assert_ne!(key(Some("en-US")), key(Some("ja")));
        // English words are split with the English patterns, so English has its own key.
        assert_eq!(key(Some("en-US")), key(Some("en")));
        assert_ne!(key(Some("en-US")), key(Some("fr")));
    }

    /// The language of the book is in the key as the form it decides, read by the one function
    /// layout uses: `language`, then each of `languages`, the first that decides.
    #[test]
    fn the_language_of_the_book_is_in_the_key_as_the_form_it_decides() {
        let key = |language: Option<&str>, languages: &[&str]| {
            let mut book = BookParts::default();
            book.metadata.language = language.map(str::to_string);
            book.metadata.languages = languages.iter().map(|s| (*s).to_string()).collect();
            let book = book.into_book();
            book_cache_key(&book)
        };
        let none = key(None, &[]);
        assert_eq!(none, BOOK_KEY_OF_AN_EMPTY_BOOK);
        for (a, b) in [
            (key(Some("ko"), &[]), key(Some("ko-KR"), &[])),
            (key(Some("en"), &["en", "ko"]), key(Some("ko"), &[])),
            (key(None, &["ja"]), key(Some("ja-JP"), &[])),
        ] {
            assert_eq!(a, b);
            assert_ne!(a, none);
        }
        assert_ne!(key(Some("ja"), &[]), key(Some("ko"), &[]));
        // The first that decides wins: `ja` before `ko`.
        assert_eq!(key(Some("ja"), &["ko"]), key(Some("ja"), &[]));
        for tag in ["", "und"] {
            assert_eq!(key(Some(tag), &[]), none, "{tag:?}");
        }
        // A language other than Japanese, Korean and Chinese: a Latin book. Dictionaries are picked
        // by the tag, so the key holds it.
        assert_ne!(key(Some("fr"), &[]), none);
        assert_ne!(key(Some("fr"), &[]), key(Some("de"), &[]));
        assert_eq!(key(Some("en-US"), &[]), key(Some("en"), &[]));
        assert_ne!(key(Some("en-US"), &[]), key(Some("fr"), &[]));
    }

    /// A `lang` inside a chapter changes how the chapter looks, and the chapter text is in the key of
    /// the book, so the key changes with it (the version of the cache does not have to).
    #[test]
    fn a_language_inside_a_chapter_changes_the_key_of_the_book() {
        let book = |xhtml: &str| {
            let mut book = BookParts::default();
            book.chapters.push(ChapterPart {
                href: "c.xhtml".into(),
                xhtml: xhtml.to_string().into(),
                ..Default::default()
            });
            let book = book.into_book();
            book_cache_key(&book)
        };
        let plain = book("<html><body><p>字</p></body></html>");
        for xhtml in [
            "<html lang=\"ko\"><body><p>字</p></body></html>",
            "<html><body lang=\"ko\"><p>字</p></body></html>",
            "<html><body><p lang=\"ko\">字</p></body></html>",
            "<html><body><p><span xml:lang=\"zh-TW\">字</span></p></body></html>",
        ] {
            assert_ne!(book(xhtml), plain, "{xhtml}");
        }
        assert_ne!(
            book("<html><body><p lang=\"ko\">字</p></body></html>"),
            book("<html><body><p lang=\"ja\">字</p></body></html>")
        );
    }

    #[test]
    fn hyphenation_is_in_the_key_when_it_is_not_the_default() {
        let key = |hyphenation| {
            settings_cache_key(&LayoutSettings {
                hyphenation,
                ..LayoutSettings::default()
            })
        };
        assert_eq!(key(Hyphenation::Auto), SETTINGS_KEY_OF_THE_DEFAULTS);
        assert_ne!(key(Hyphenation::FollowCss), SETTINGS_KEY_OF_THE_DEFAULTS);
        assert_ne!(key(Hyphenation::Off), SETTINGS_KEY_OF_THE_DEFAULTS);
        assert_ne!(key(Hyphenation::FollowCss), key(Hyphenation::Off));
    }

    /// Names of the generic families are in the key as they are looked up (surrounding blanks
    /// removed, letter case kept); empty lists and blank names are not in it.
    #[test]
    fn the_generic_families_are_in_the_key_when_they_have_a_name() {
        use crate::GenericFamily::{Monospace, Serif};
        let key = |families: &[(crate::GenericFamily, &[&str])]| {
            settings_cache_key(&LayoutSettings {
                generic_families: families
                    .iter()
                    .map(|(generic, names)| {
                        (*generic, names.iter().map(|n| n.to_string()).collect())
                    })
                    .collect(),
                ..LayoutSettings::default()
            })
        };
        let none = settings_cache_key(&LayoutSettings::default());
        assert_eq!(key(&[(Serif, &[])]), none);
        assert_eq!(key(&[(Serif, &["", "  "])]), none);
        assert_eq!(key(&[(Serif, &[" A "])]), key(&[(Serif, &["A"])]));
        assert_ne!(key(&[(Serif, &["A"])]), key(&[(Serif, &["a"])]));
        let mut seen = vec![none];
        for families in [
            &[(Serif, &["A"][..])][..],
            &[(Serif, &["B"])],
            &[(Serif, &["A", "B"])],
            &[(Serif, &["B", "A"])],
            &[(Monospace, &["A"])],
            &[(Serif, &["A"]), (Monospace, &["B"])],
        ] {
            let k = key(families);
            assert!(!seen.contains(&k), "{families:?} shares a key");
            seen.push(k);
        }
    }

    /// The five forms of Han characters give five keys, all different from each other and from
    /// the key of a language that decides none, for the settings and for the book alike.
    #[test]
    fn each_of_the_five_forms_has_its_own_key() {
        let tags = ["ja", "ko", "zh-CN", "zh-TW", "zh-HK"];
        let settings_key = |tag: Option<&str>| {
            let mut s = earlier_default_settings();
            s.default_language = tag.map(str::to_string);
            settings_cache_key(&s)
        };
        let book_key = |tag: Option<&str>| {
            let mut book = BookParts::default();
            book.metadata.language = tag.map(str::to_string);
            let book = book.into_book();
            book_cache_key(&book)
        };
        for key in [&settings_key as &dyn Fn(Option<&str>) -> u64, &book_key] {
            let mut seen = vec![key(None)];
            for tag in tags {
                let k = key(Some(tag));
                assert!(!seen.contains(&k), "{tag} shares a key");
                seen.push(k);
            }
        }
    }

    #[test]
    fn one_changed_field_gives_its_own_fixed_key() {
        let defaults = settings_cache_key(&earlier_default_settings());
        for (name, settings, key) in one_field_changed() {
            assert_eq!(settings_cache_key(&settings), key, "{name}");
            assert_ne!(key, defaults, "{name} must change the key");
        }
    }

    /// FNV-1a over the bytes described on [`KeyWriter`], worked out by hand
    /// in a separate script, not by this code.
    const BOOK_KEY_OF_AN_EMPTY_BOOK: u64 = 13_055_558_309_906_261_613;
    const SETTINGS_KEY_OF_THE_EARLIER_DEFAULTS: u64 = 14_899_203_822_915_891_968;
    const SETTINGS_KEY_OF_THE_DEFAULTS: u64 = 5_503_184_503_834_792_668;

    #[test]
    fn cache_round_trip_and_match() {
        let book = BookParts {
            title: "t".into(),
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: "<html><body><p>本文</p></body></html>".to_string().into(),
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
        .into_book();
        let settings = LayoutSettings::default();
        let pages = vec![Page {
            width: 1200.0,
            height: 1600.0,
            content: crate::Rect::new(0.0, 0.0, 1200.0, 1600.0),
            items: Vec::new().into(),
            links: Vec::new(),
            lines: Vec::new(),
            ligatures: None,
            groups: None,
            spread_pages: Vec::new(),
            text_layers: Vec::new(),
            chapter_index: 0,
            char_start: CharOffset::new(0),
            char_end: CharOffset::new(2),
            moved: Box::default(),
            resume: None,
            vertical: true,
            lines_reversed: false,
            inline_reversed: false,
            background: None,
            lease: None,
            user_fonts: None,
            flow_used: 0.0,
        }];
        let key = LayoutEnvironmentKey(0x0123_4567_89ab_cdef);
        let cache = PaginationCache::from_pages(&book, &settings, key, &pages);
        let restored = PaginationCache::from_text(&cache.to_text()).unwrap();
        assert_eq!(restored, cache);
        assert!(cache.to_text().contains("\nfonts 0123456789abcdef\n"));
        assert_eq!(restored.check(&book, &settings, key), Ok(()));
        assert_eq!(
            restored.page_for_position(BookPosition::new(0, CharOffset::new(1))),
            Some(0)
        );
        let other = LayoutSettings {
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        assert_eq!(
            restored.check(&book, &other, key),
            Err(CacheError::Stale(StaleReason::Settings))
        );
        assert!(PaginationCache::from_text("garbage").is_err());
    }

    /// ページの区切りが変わる直しのたびに版を上げてきた。今の版（13）より前の記録は、読まずに断る。
    #[test]
    fn a_cache_from_a_previous_version_is_not_reused() {
        for old in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12] {
            let text = format!(
                "hayate-pagination-cache {old}\nbook 0000000000000000\nsettings 0000000000000000\npages 0\n"
            );
            assert_eq!(
                PaginationCache::from_text(&text),
                Err(CacheError::UnsupportedVersion(old))
            );
        }
        assert_eq!(PaginationCache::FORMAT, 13);
    }

    /// 今の版で保存した記録の見本。この形のまま読めて、同じ文字列に書き戻せる。
    #[test]
    fn a_saved_cache_of_this_version_is_read_and_written_back_as_it_is() {
        let text = "hayate-pagination-cache 13\nbook 00000000000000aa\nsettings 00000000000000bb\nfonts 00000000000000cc\npages 2\n0 0 10 1 1\n1 10 10 0 1\n";
        let cache = PaginationCache::from_text(text).unwrap();
        assert_eq!(cache.book_key, 0xaa);
        assert_eq!(cache.settings_key, 0xbb);
        assert_eq!(cache.environment_key, LayoutEnvironmentKey(0xcc));
        assert_eq!(cache.pages.len(), 2);
        assert_eq!(cache.to_text(), text);
    }

    /// 今の版の記録は、字体の鍵の行が無ければ読めない。
    #[test]
    fn a_cache_without_the_fonts_line_is_invalid() {
        let text = "hayate-pagination-cache 13\nbook 0000000000000000\nsettings 0000000000000000\npages 0\n";
        assert!(matches!(
            PaginationCache::from_text(text),
            Err(CacheError::Invalid(_))
        ));
        let text = "hayate-pagination-cache 13\nbook 0000000000000000\nsettings 0000000000000000\nfonts zz\npages 0\n";
        assert!(matches!(
            PaginationCache::from_text(text),
            Err(CacheError::Invalid(_))
        ));
    }

    /// ページが章と位置の順に並んでいない記録も読め、頭から引いた答えになる。
    #[test]
    fn a_cache_whose_pages_are_not_in_order_is_searched_from_the_start() {
        let text = "hayate-pagination-cache 13\nbook 0\nsettings 0\nfonts 0\npages 3\n1 0 10 1 0\n0 10 20 1 0\n0 0 10 1 0\n";
        let cache = PaginationCache::from_text(text).unwrap();
        let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
        assert_eq!(cache.page_for_position(at(0, 5)), Some(1));
        assert_eq!(cache.page_for_position(at(1, 5)), Some(0));
        let progress = cache.page_progress(at(0, 15)).unwrap();
        assert_eq!((progress.page_index, progress.chapter_total_pages), (1, 2));
    }
}
