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
//! [`PaginationCache::matches`] is false once the fonts are not the same. The
//! key tells different fonts apart; it does not protect against a cache file
//! that was edited.
//!
//! The serialised form is a small line-based text format with
//! bounded parsing, because cache files may come from sync or
//! import and are untrusted input.

use crate::book::Book;
use crate::display::Page;
use crate::fonts::LayoutEnvironmentKey;
use crate::location::{BookPosition, CharOffset, PageBounds};
use crate::{Color, GenericFamily, Hyphenation, LayoutSettings, NonLinear, WritingMode};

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

/// One cached page boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CachedPage {
    /// Chapter of the page.
    pub chapter_index: usize,
    /// Offset of the first character on the page.
    pub char_start: CharOffset,
    /// Offset after the last character on the page. A page with no text has
    /// an empty range; see [`Page::range`].
    pub char_end: CharOffset,
    /// Whether the page draws text (see [`Page::has_text`]). The range does
    /// not tell: a page of images has an empty range too.
    pub has_text: bool,
    /// Whether the page is laid out vertically.
    pub vertical: bool,
}

/// Page boundaries for one book, one set of settings and one font
/// environment: the [`LayoutEnvironmentKey`] of the layout the pages came from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PaginationCache {
    /// Version of the cache format; a cache of another version does not match.
    pub version: u32,
    /// [`book_cache_key`] of the book the cache was made for.
    pub book_cache_key: u64,
    /// [`settings_cache_key`] of the settings the cache was made for.
    pub settings_cache_key: u64,
    /// The key of the fonts the pages were laid out with: the
    /// [`Layout::layout_environment_key`](crate::Layout::layout_environment_key) of
    /// the layout they came from.
    pub layout_environment_key: LayoutEnvironmentKey,
    /// The page boundaries in reading order.
    pub pages: Vec<CachedPage>,
}

/// Why a [`PaginationCache`] could not be read or used.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CacheError {
    /// Malformed text or a violation of the format.
    Invalid(String),
    /// A cache version this build does not understand.
    UnsupportedVersion(u32),
    /// Cache belongs to another book, other settings or other fonts.
    Mismatch,
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CacheError::Invalid(m) => write!(f, "invalid pagination cache: {m}"),
            CacheError::UnsupportedVersion(v) => {
                write!(f, "unsupported pagination cache version {v}")
            }
            CacheError::Mismatch => write!(f, "pagination cache does not match book/settings"),
        }
    }
}

impl std::error::Error for CacheError {}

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
pub fn book_cache_key(book: &Book) -> u64 {
    #[cfg(test)]
    FINGERPRINT_CALLS.with(|c| c.set(c.get() + 1));
    let mut h = KeyWriter::new();
    h.str(book.title());
    h.option(book.metadata().identifier.as_deref(), KeyWriter::str);
    h.usize(book.chapter_len());
    for chapter in book.chapter_refs() {
        h.str(chapter.href());
        // Hash the content itself, not just its length: two
        // different books (or editions) with equal-length
        // chapters must not share cached pages.
        match chapter.xhtml() {
            Ok(xhtml) => h.str(xhtml),
            // 読めない章は、本文の長さとしてありえない値だけを書く。空の章とも、読めた回とも、
            // 同じ鍵にしない。
            Err(_) => h.usize(usize::MAX),
        }
        h.bool(chapter.linear());
    }
    h.str(book.book_css());
    h.bool(book.is_vertical());
    // 本の言語が決める漢字の字体の地域。言語の札そのものでなく決めた地域を書くので、同じ地域に
    // なる札どうしは鍵が同じになる。決められない本（言語なしを含む）は何も書かず、前の鍵のまま。
    if let Some(han) = book.metadata().han_form() {
        h.str("han-form");
        h.u8(han.code());
    }
    // 欧文の本は本文の家族が変わる。本の言語がそう言うときだけ書く。本文の見本は章の中身で決まり、
    // 章は上で書いている。
    if book.metadata().latin_by_language() == Some(true) {
        h.str("latin-book");
    }
    // Walk the images by href: a `HashMap` has no stable order.
    let hrefs: Vec<&str> = book.image_hrefs().collect();
    h.usize(hrefs.len());
    for href in hrefs {
        h.str(href);
        h.usize(book.image(href).map_or(0, |bytes| bytes.len()));
    }
    h.finish()
}

/// Key of every layout-affecting setting. Highlight
/// ranges are excluded: they do not move page boundaries.
///
/// The key is made from the values layout uses, after the ranges of
/// [`LayoutSettings::validate`] are applied, so two settings that lay out the
/// same share a key. A value inside its range is not changed.
///
/// Stable in the same way as [`book_cache_key`].
pub fn settings_cache_key(settings: &LayoutSettings) -> u64 {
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
        ruby_scale,
        ruby_visible,
        letter_spacing,
        writing_mode,
        text_color,
        background_color,
        override_css_color,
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
    h.option(*text_color, KeyWriter::color);
    h.option(*background_color, KeyWriter::color);
    h.bool(*override_css_color);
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
    /// the system, so that pages made with other fonts are not read.
    pub const FORMAT: u32 = 11;

    /// Capture page boundaries from a completed layout.
    ///
    /// `font_key` is the key the layout was made with, from
    /// [`Layout::layout_environment_key`](crate::Layout::layout_environment_key)
    /// (not the key of the session now: a font may have been added since, and
    /// the pages were not laid out with it). A reader that lays out one chapter
    /// at a time and drops the pages can join the chapters into one cache, as
    /// long as the keys of the chapters are equal:
    ///
    /// ```no_run
    /// # use hayate_kumihan::{cache::PaginationCache, Engine, LayoutSettings};
    /// # fn example(engine: Engine, book: hayate_kumihan::Book) -> hayate_kumihan::Result<()> {
    /// let settings = LayoutSettings::default();
    /// let chapters = book.chapters.len();
    /// let mut session = engine.session(book.clone())?;
    /// let mut pages = Vec::new();
    /// let mut key = None;
    /// for chapter in 0..chapters {
    ///     let laid_out = session.layout_chapter(chapter, &settings)?;
    ///     // A font added in between makes the chapters different: start again.
    ///     if key.is_some_and(|key| key != laid_out.layout_environment_key()) {
    ///         return Ok(());
    ///     }
    ///     key = Some(laid_out.layout_environment_key());
    ///     pages.extend(laid_out.pages);
    /// }
    /// if let Some(key) = key {
    ///     let cache = PaginationCache::from_pages(&book, &settings, key, &pages);
    ///     assert!(cache.matches(&book, &settings, session.layout_environment_key()));
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_pages(
        book: &Book,
        settings: &LayoutSettings,
        font_key: LayoutEnvironmentKey,
        pages: &[Page],
    ) -> Self {
        Self {
            version: Self::FORMAT,
            book_cache_key: book_cache_key(book),
            settings_cache_key: settings_cache_key(settings),
            layout_environment_key: font_key,
            pages: pages
                .iter()
                .take(MAX_CACHED_PAGES)
                .map(|p| CachedPage {
                    chapter_index: p.chapter_index,
                    char_start: CharOffset::new(p.char_start.get()),
                    char_end: CharOffset::new(p.char_end.get()),
                    has_text: p.char_start < p.char_end || p.has_text(),
                    vertical: p.vertical,
                })
                .collect(),
        }
    }

    /// True when this cache was made for exactly this book, these settings and
    /// these fonts: `font_key` is the key of the fonts now
    /// ([`BookSession::layout_environment_key`](crate::BookSession::layout_environment_key)).
    pub fn matches(
        &self,
        book: &Book,
        settings: &LayoutSettings,
        font_key: LayoutEnvironmentKey,
    ) -> bool {
        self.version == Self::FORMAT
            && self.book_cache_key == book_cache_key(book)
            && self.settings_cache_key == settings_cache_key(settings)
            && self.layout_environment_key == font_key
    }

    /// Whether the cache can be used for `book` under `settings` with the fonts
    /// of `font_key`, as an error that says why not.
    pub fn check(
        &self,
        book: &Book,
        settings: &LayoutSettings,
        font_key: LayoutEnvironmentKey,
    ) -> Result<(), CacheError> {
        if self.version != Self::FORMAT {
            return Err(CacheError::UnsupportedVersion(self.version));
        }
        if self.matches(book, settings, font_key) {
            Ok(())
        } else {
            Err(CacheError::Mismatch)
        }
    }

    /// Page index holding a position, from boundaries alone. It gives the same
    /// answer as [`BookPosition::page_in`] does for the pages these boundaries
    /// were made from.
    pub fn page_for_position(&self, position: BookPosition) -> Option<usize> {
        position.page_among(self.pages.iter().map(|p| PageBounds {
            chapter_index: p.chapter_index,
            start: p.char_start,
            end: p.char_end,
            has_text: p.has_text,
        }))
    }

    /// Serialise to the line-based cache format.
    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(64 + self.pages.len() * 24);
        out.push_str(&format!(
            "hayate-pagination-cache {}\nbook {:016x}\nsettings {:016x}\nfonts {:016x}\npages {}\n",
            self.version,
            self.book_cache_key,
            self.settings_cache_key,
            self.layout_environment_key.0,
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
        out
    }

    /// Parse the cache format with bounds on size and counts.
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
        let book_cache_key = parse_hex(lines.next(), "book ")?;
        let settings_cache_key = parse_hex(lines.next(), "settings ")?;
        let layout_environment_key = LayoutEnvironmentKey(parse_hex(lines.next(), "fonts ")?);
        let count: usize = lines
            .next()
            .and_then(|l| l.strip_prefix("pages "))
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| CacheError::Invalid("bad pages line".into()))?;
        if count > MAX_CACHED_PAGES {
            return Err(CacheError::Invalid("too many pages".into()));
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
        Ok(Self {
            version,
            book_cache_key,
            settings_cache_key,
            layout_environment_key,
            pages,
        })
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
            "text_color",
            &|s| s.text_color = Some(Color::rgb(1, 2, 3)),
            5_491_022_866_465_475_014,
        );
        add(
            "background_color",
            &|s| s.background_color = Some(Color::rgba(4, 5, 6, 7)),
            15_317_891_107_411_936_621,
        );
        add(
            "override_css_color",
            &|s| s.override_css_color = true,
            14_899_204_922_427_520_179,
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
            16_330_160_978_076_832_774,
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
        assert_ne!(key(Some("en-US")), key(None));
        assert_eq!(key(Some("en-US")), key(Some("fr")));
        assert_ne!(key(Some("en-US")), key(Some("ja")));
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
        // A language other than Japanese, Korean and Chinese: a Latin book, the same key for all of them.
        assert_ne!(key(Some("en-US"), &[]), none);
        assert_eq!(key(Some("en-US"), &[]), key(Some("fr"), &[]));
    }

    /// A `lang` inside a chapter changes how the chapter looks, and the chapter text is in the key of
    /// the book, so the key changes with it (the version of the cache does not have to).
    #[test]
    fn a_language_inside_a_chapter_changes_the_key_of_the_book() {
        let book = |xhtml: &str| {
            let mut book = BookParts::default();
            book.chapters.push(ChapterPart {
                href: "c.xhtml".into(),
                xhtml: xhtml.into(),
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
                xhtml: "<html><body><p>本文</p></body></html>".into(),
                linear: true,
                spine_index: 0,
                idref: None,
                semantic_types: Vec::new(),
                continued: false,
                itemref_id: None,
            }],
            ..BookParts::default()
        }
        .into_book();
        let settings = LayoutSettings::default();
        let pages = vec![Page {
            width: 1200.0,
            height: 1600.0,
            content: crate::Rect::new(0.0, 0.0, 1200.0, 1600.0),
            items: Vec::new(),
            links: Vec::new(),
            lines: Vec::new(),
            chapter_index: 0,
            char_start: CharOffset::new(0),
            char_end: CharOffset::new(2),
            vertical: true,
            background: None,
            lease: None,
            flow_used: 0.0,
        }];
        let key = LayoutEnvironmentKey(0x0123_4567_89ab_cdef);
        let cache = PaginationCache::from_pages(&book, &settings, key, &pages);
        let restored = PaginationCache::from_text(&cache.to_text()).unwrap();
        assert_eq!(restored, cache);
        assert!(cache.to_text().contains("\nfonts 0123456789abcdef\n"));
        assert!(restored.matches(&book, &settings, key));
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
            Err(CacheError::Mismatch)
        );
        assert!(PaginationCache::from_text("garbage").is_err());
    }

    /// ページの区切りが変わる直しのたびに版を上げてきた。今の版（11）より前の記録は、読まずに断る。
    #[test]
    fn a_cache_from_a_previous_version_is_not_reused() {
        for old in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] {
            let text = format!(
                "hayate-pagination-cache {old}\nbook 0000000000000000\nsettings 0000000000000000\npages 0\n"
            );
            assert_eq!(
                PaginationCache::from_text(&text),
                Err(CacheError::UnsupportedVersion(old))
            );
        }
        assert_eq!(PaginationCache::FORMAT, 11);
    }

    /// 版 11 で保存した記録の見本。この形のまま読めて、同じ文字列に書き戻せる。
    #[test]
    fn a_saved_cache_of_version_eleven_is_read_and_written_back_as_it_is() {
        let text = "hayate-pagination-cache 11\nbook 00000000000000aa\nsettings 00000000000000bb\nfonts 00000000000000cc\npages 2\n0 0 10 1 1\n1 10 10 0 1\n";
        let cache = PaginationCache::from_text(text).unwrap();
        assert_eq!(cache.version, 11);
        assert_eq!(cache.book_cache_key, 0xaa);
        assert_eq!(cache.settings_cache_key, 0xbb);
        assert_eq!(cache.layout_environment_key, LayoutEnvironmentKey(0xcc));
        assert_eq!(cache.pages.len(), 2);
        assert_eq!(cache.to_text(), text);
    }

    /// 版 11 の記録は、字体の鍵の行が無ければ読めない。
    #[test]
    fn a_cache_without_the_fonts_line_is_invalid() {
        let text = "hayate-pagination-cache 11\nbook 0000000000000000\nsettings 0000000000000000\npages 0\n";
        assert!(matches!(
            PaginationCache::from_text(text),
            Err(CacheError::Invalid(_))
        ));
        let text = "hayate-pagination-cache 11\nbook 0000000000000000\nsettings 0000000000000000\nfonts zz\npages 0\n";
        assert!(matches!(
            PaginationCache::from_text(text),
            Err(CacheError::Invalid(_))
        ));
    }
}
