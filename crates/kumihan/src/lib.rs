//! hayate-kumihan: Japanese typesetting for e-books and documents, without a WebView.
//!
//! Open a book, lay it out into pages of display-list items, and hand
//! the pages to any renderer (see the `hayate-kumihan-render-tiny-skia` crate
//! for a reference renderer). The library owns no window and no CLI.
//!
//! # The way through the crate
//!
//! 1. **Open** a book with [`Engine::open_book`] (a file) or
//!    [`Engine::open_bytes`] (bytes in memory and a [`Format`]). The
//!    functions of [`formats`] open a book without an engine.
//! 2. **Lay it out** with [`Engine::layout`] (the whole book) or
//!    [`Engine::layout_chapter`] (one chapter, for a lazy reader). Both
//!    return [`Page`]s, whose [`DisplayItem`]s are glyphs, rectangles and
//!    images at positions on the page.
//! 3. **Draw** the pages. This crate does not draw; the
//!    `hayate-kumihan-render-tiny-skia` crate is a reference renderer. A
//!    renderer of your own turns each glyph into an image with
//!    [`Fonts::glyph_image`] (or reads the font file with
//!    [`Fonts::font_data`]) using the [`Fonts`] of [`Engine::fonts`].
//!    The lengths of a page are CSS pixels, whatever the screen is: a screen
//!    with more pixels draws the same page at a **scale**
//!    (`Renderer::render(page, fonts, scale)`, [`Fonts::glyph_image`]). The
//!    scale is applied when the page is drawn and nowhere else: do not
//!    multiply the lengths of [`LayoutSettings`] by it, and divide a point of
//!    the screen by it before you ask the page what is there.
//! 4. **Remember where the reader is** with a [`BookPosition`], which does
//!    not depend on the page size or the font size, and save it as an EPUB CFI
//!    ([`cfi`]).
//!
//! ```no_run
//! use hayate_kumihan::{Engine, LayoutSettings};
//!
//! let mut engine = Engine::new();
//! let book = engine.open_book("book.epub").unwrap();
//! println!("{} ({} chapters)", book.title, book.chapters.len());
//! let settings = LayoutSettings::default();
//! let pages = engine.layout(&book, &settings).unwrap();
//! println!("{} pages", pages.len());
//! ```
//!
//! # Errors
//!
//! Every fallible call returns [`Result`], whose error is [`Error`]: a
//! [`kind`](Error::kind) to branch on and a message for people. A call
//! fails only when it has nothing to return (a book that cannot be read,
//! no font to lay out with, a panic that was caught). When it returns a
//! result that is not complete (part of a chapter left out at a safety limit),
//! the engine records a [`LayoutWarning`], which
//! [`Engine::take_layout_warnings`] hands over. A malformed book, or a
//! bug in this crate, does not unwind into your program.
//!
//! A renderer outside this crate that wants to report failure in the same
//! way builds an [`Error`] with [`Error::new`].
//!
//! # Features
//!
//! Each format has a Cargo feature that puts its parser in the build. The
//! default is `epub`, `aozora` (Aozora Bunko and plain text, and the kind of a
//! `.zip`), `comic` (CBZ and CBT), `svg` and `regex`. The rest are off until you
//! ask for them, and `full` turns on all of them:
//!
//! - `cb7`: comic archives in 7z (the `sevenz-rust2` crate); it turns on `comic`.
//! - `pdf`: PDF (the `lopdf` crate).
//! - `mobi`: MOBI, AZW, PRC and PDB.
//! - `kfx`: KFX.
//! - `fb2`: FB2 and FBZ.
//! - `documents`: DOCX, ODT, RTF and XPS.
//! - `web`: HTML files, MHTML, WARC and WebPub.
//! - `markup`: Markdown, reStructuredText, Org, AsciiDoc and TeX.
//!
//! `svg` draws SVG images and the SVG in a chapter (the `resvg` crate), and
//! `regex` searches with regular expressions (the `regex` crate). The modules `cfi`, `notes` and
//! `media_overlay` work without `epub`, so a build with `aozora` and without `epub`
//! still has EPUB CFI. The module `lazy` works only with `epub`; without it, its
//! functions return [`ErrorKind::Unsupported`].
//!
//! With a feature off, `Format` still has its variant and the functions still
//! exist: opening such a file is an [`ErrorKind::Unsupported`] error that names
//! the feature, drawing an SVG leaves it out, and a regular-expression search
//! returns [`SearchError::InvalidRegex`].
//!
//! # Threads
//!
//! Everything public is `Send + Sync`. [`Engine`] lays out with `&mut self`,
//! so one thread uses it at a time; [`Fonts`] is a shared handle (clone it),
//! so a renderer can draw pages on another thread while the engine lays out
//! the next chapter. Drawing and laying out take the same lock for a glyph
//! at a time, so they overlap only partly.

#![warn(missing_docs)]
#![warn(clippy::exhaustive_structs, clippy::exhaustive_enums)]
// 形式や機能の feature を一部だけ有効にしたビルドでは、無効な feature の形式だけが使う部品は
// 使われないまま残る。使われない部品の検査は、全部を有効にした（`full`）ビルドで行う。
#![cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]

// Items that need the `zip` crate, which only the formats kept in a ZIP bring in.
macro_rules! cfg_zip {
    ($($item:item)*) => {
        $(
            #[cfg(any(
                feature = "epub",
                feature = "comic",
                feature = "aozora",
                feature = "kfx",
                feature = "fb2",
                feature = "documents",
                feature = "web"
            ))]
            $item
        )*
    };
}

// Items that need the `quick-xml` crate, which only the formats written in XML bring in.
macro_rules! cfg_xml {
    ($($item:item)*) => {
        $(
            #[cfg(any(
                feature = "epub",
                feature = "comic",
                feature = "aozora",
                feature = "fb2",
                feature = "documents"
            ))]
            $item
        )*
    };
}

#[cfg(feature = "aozora")]
mod aozora;
pub mod assist;
pub mod book;
pub mod cache;
pub mod cfi;
mod color;
#[cfg(feature = "comic")]
mod comic;
pub mod contents;
pub mod cover;
mod css;
pub mod display;
#[cfg(feature = "documents")]
mod documents;
#[cfg(feature = "epub")]
mod epub;
mod error;
pub mod fixed_layout;
pub mod fonts;
pub mod formats;
mod html;
mod image;
#[cfg(feature = "kfx")]
mod kfx;
mod layout;
pub mod lazy;
mod limits;
mod location;
pub mod media_overlay;
#[cfg(feature = "mobi")]
mod mobi;
pub mod notes;
#[cfg(feature = "epub")]
mod package;
#[cfg(feature = "pdf")]
mod pdf;
pub mod reading;
pub mod search;
pub mod speech;
#[cfg(test)]
mod test_scaling;
#[cfg(test)]
mod test_scaling_check {
    use std::time::Duration;

    /// 道具の判定を確かめるテストなので、実際の時間は測らず、大きさ `n` に対して `n * n` ナノ秒かかったことにする（2 乗の処理）。
    /// 実時間で測ると、小さい方の測定が 1 回邪魔されただけで、線形の処理が落ちたり、2 乗の処理が通ったりする。
    fn quadratic(n: usize) -> Duration {
        Duration::from_nanos((n * n) as u64)
    }

    /// 大きさ `n` に対して `n * 400` ナノ秒かかったことにする（線形の処理）。
    fn linear(n: usize) -> Duration {
        Duration::from_nanos(n as u64 * 400)
    }

    #[test]
    #[should_panic(expected = "2 乗に近い増え方をしている")]
    fn a_quadratic_function_fails() {
        crate::test_scaling::assert_not_quadratic("2 乗の処理", 600, quadratic);
    }

    #[test]
    fn a_linear_function_passes() {
        crate::test_scaling::assert_not_quadratic("線形の処理", 20_000, linear);
    }
}
#[cfg(test)]
mod test_vectors;
mod text_decode;
#[cfg(test)]
mod text_float_tests;
mod whitespace;

// The names a program needs first. Everything else is reached through its
// module (`hayate_kumihan::reading::spread_layout`, `display::Gradient`, ...).
pub use book::{Book, Chapter, Metadata, NonLinear, OpenOptions, TocEntry};
pub use color::Color;
pub use display::{
    DisplayItem, GlyphPlacement, ImageHandle, ImagePlacement, LinkArea, Page, Rect, RectPlacement,
};
pub use error::{Error, ErrorKind, Result};
pub use fonts::{
    FontData, FontId, FontWeight, Fonts, GlyphFlags, GlyphImage, GlyphImageKind, MAX_SCALE,
    MIN_SCALE,
};
pub use formats::Format;

/// Open a book from a file. The format is chosen by the extension of `path`
/// ([`Format::from_path`]); an extension that is not known is an
/// [`ErrorKind::Unsupported`] error. A zip is told apart by what it holds, so
/// an EPUB renamed `.zip` still opens as an EPUB.
///
/// The failure of a malformed book is an [`Error`]; it never panics. To choose a
/// rendition of an EPUB or lower the limit on a single-text-file book, use
/// [`OpenOptions::open`].
pub fn open(path: impl AsRef<Path>) -> Result<Book> {
    OpenOptions::default().open(path)
}

/// Open a book held in memory, for hosts that get the bytes from somewhere
/// other than a file (a download, an archive, a test). The caller names the
/// [`Format`], because bytes have no extension to read it from.
///
/// The size limit for a book written as a single text file (Aozora Bunko text,
/// HTML, Markdown and the like) is 32 MiB; [`OpenOptions::max_text_bytes`] can
/// lower it. See [`OpenOptions::open_bytes`].
pub fn open_bytes(bytes: &[u8], format: Format) -> Result<Book> {
    OpenOptions::default().open_bytes(bytes, format)
}
pub use limits::{EngineStats, Limits};
pub use location::{BookPosition, CharOffset, TextRange, Utf16Offset};
pub use search::{SearchHit, SearchOptions};

// Names the crate's own modules reach as `crate::Name`.
#[allow(unused_imports)]
use notes::{Footnote, NoteKind, NoteReference};
#[allow(unused_imports)]
use {
    book::{
        AccessibilityMetadata, Cover, Creator, FixedLayoutImage, FixedLayoutPage, GuideEntry,
        ImageInfo, MediaOverlay, OverlayClip, PageProgressionDirection, PageSpreadSide,
        PublicationRendition, Rendition,
    },
    cache::{book_cache_key, settings_cache_key},
    contents::effective_page_progression,
    css::{
        AlignItems, Clear, ComputedStyle, Display, FlexDirection, Float, FontFace, JustifyContent,
        ResolveContext, StyleSheet, TextAlign, TrackSize,
    },
    display::{
        ClipCoord, ClipPath, DecodedImage, DisplayEffects, FilterFn, Gradient, GradientKind,
        ImageId, ImageMeta, Shadow, Transform,
    },
    fixed_layout::{
        fixed_layout_single_page, fixed_layout_spread_page, fixed_layout_spread_pages,
        FixedPagePlacement, FixedSpread, FixedSpreadOptions,
    },
    formats::list_renditions,
    html::{
        chapter_plain_text, parse_chapter, Block, ElemRef, ElemSummary, Inline, InlineContext,
        ParsedChapter, SemanticEntry,
    },
    search::{search_book, search_book_each, SearchError},
    text_decode::decode_text_bytes,
};

use std::path::Path;

/// Writing direction. `None` in [`LayoutSettings`] follows the book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::exhaustive_enums,
    reason = "there are only two writing directions"
)]
pub enum WritingMode {
    /// Vertical writing: lines run top to bottom, from right to left.
    Vertical,
    /// Horizontal writing: lines run left to right, from top to bottom.
    Horizontal,
}

/// Which side of a spread a page sits on, for gutter
/// (binding-side) margin placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(
    clippy::exhaustive_enums,
    reason = "a page is on the left, the right or alone"
)]
pub enum PageSide {
    /// Single-page display: the gutter is split evenly
    /// between the left and right margins.
    #[default]
    Single,
    /// Left page of a spread: gutter half goes on the right.
    Left,
    /// Right page of a spread: gutter half goes on the left.
    Right,
}

/// How [`Engine::layout_chapter_scroll`] arranges a
/// chapter for scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ScrollMode {
    /// One continuous strip along the flow axis: vertical
    /// writing grows leftward (scroll horizontally), horizontal
    /// writing grows downward.
    #[default]
    Flow,
    /// Page-sized bands stacked downward in reading order, so
    /// even vertical writing scrolls vertically. Each band is
    /// one normal page; the seam between bands is a page break.
    Stacked,
}

/// Layout parameters.
///
/// A length is in page units, and one page unit is one CSS pixel: a font size
/// of 21 is what `font-size: 21px` means in a book's style sheet, and the
/// default page, 600 x 800, is the size of a small e-reader screen. The
/// settings describe the page, not the screen it is shown on. A screen that
/// has more pixels than that **does not change these numbers**: the page is
/// laid out once, and the renderer multiplies it by a scale when it draws (see
/// `Renderer::render` in `hayate-kumihan-render-tiny-skia`, and
/// [`Fonts::glyph_image`]). Do not multiply a length here by the scale as
/// well; the page would be laid out for a larger screen and then drawn larger
/// again, and the page breaks would change with the screen.
///
/// The default is a page of 600 x 800 with a font size of 21 and a margin of
/// 45: half of each length of the earlier default (1200 x 1600, 42 and 90), so
/// the proportions of the page and the number of characters in a line stay the
/// same.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LayoutSettings {
    /// Page width in page units (CSS pixels). The default is 600.
    pub page_width: f32,
    /// Page height in page units (CSS pixels). The default is 800.
    pub page_height: f32,
    /// Margin on every side in page units, unless a per-side override is set.
    /// The default is 45.
    pub margin: f32,
    /// Per-side margin overrides; `None` uses `margin`.
    pub margin_top: Option<f32>,
    /// Right margin override.
    pub margin_right: Option<f32>,
    /// Bottom margin override.
    pub margin_bottom: Option<f32>,
    /// Left margin override.
    pub margin_left: Option<f32>,
    /// Central (binding) margin of a spread, in px. Half of it
    /// is added to the inner margin selected by `page_side`
    /// (split evenly for single-page display).
    pub gutter: f32,
    /// Which side of a spread the page is on.
    pub page_side: PageSide,
    /// Cap on line length (inline axis) in px. When the text
    /// area is longer, the excess is added evenly to both
    /// inline-axis margins, centring the text block.
    pub max_line_length: Option<f32>,
    /// Base font size in page units; CSS `font-size` in em/% resolves against
    /// this. The default is 21.
    pub font_size: f32,
    /// Font family name. The default is `Noto Serif CJK JP`; where no font of the name is installed, the engine falls back to another font, and the page breaks then differ from a machine that has it.
    pub font_family: String,
    /// Column pitch (vertical) / line height (horizontal).
    /// `None` derives it from CSS `line-height` or a default ratio.
    pub line_pitch: Option<f32>,
    /// Ruby font size as a fraction of the base size.
    pub ruby_scale: f32,
    /// Show ruby readings. False hides them (base text only),
    /// for readers who do not want furigana.
    pub ruby_visible: bool,
    /// Extra letter spacing in px, added to the book's CSS
    /// `letter-spacing`. Zero keeps the book's spacing.
    pub letter_spacing: f32,
    /// Writing direction. `None` follows the book.
    pub writing_mode: Option<WritingMode>,
    /// Theme text colour (RGBA). `None` keeps the book's CSS.
    pub text_color: Option<Color>,
    /// Theme page background colour (RGBA), carried on each
    /// [`Page`] for the renderer. `None` keeps CSS/white.
    pub background_color: Option<Color>,
    /// When true, `text_color` overrides every CSS `color`
    /// (including link colour). When false, it only replaces the
    /// default colour where the book sets none.
    pub override_css_color: bool,
    /// Whether chapters with spine `linear="no"` are laid out by
    /// [`Engine::layout`]. The default, [`NonLinear::OutOfFlow`],
    /// leaves them out. [`NonLinear::InFlow`] lays out every
    /// chapter in spine order, like Hayate Reader. It is part of
    /// the cache key, so changing it never reuses pages laid out
    /// under the other value.
    pub non_linear: NonLinear,
    /// The page size a font size is capped by, when it is not the page itself.
    /// A scroll lays out on a strip 2M px long on one axis; without this, the
    /// cap would be 2M px and a single glyph could ask for gigabytes.
    font_size_cap: Option<f32>,
}

/// What a [`LayoutWarning`] is about.
///
/// New kinds may be added in a minor release, so a `match` needs a
/// wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LayoutWarningKind {
    /// Part of a chapter was left out at a safety limit. Which part
    /// depends on the limit: at the cap on display items or on pages,
    /// the chapter stops before the end and its pages are the ones
    /// laid out so far; at the cap on the items one block can make,
    /// only that block's text is cut short and the rest of the
    /// chapter is laid out. [`LayoutWarning::message`] says which.
    ///
    /// A chapter that is returned from the layout cache is noted
    /// again, so a notice is not lost when an earlier call has
    /// already handed it over.
    LimitReached,
    /// A chapter could not be typeset (the typesetter panicked on
    /// it), so its place holds a single page that says so and the
    /// other chapters are laid out as usual.
    ///
    /// The replacement page is kept in the layout cache like any other
    /// chapter, and a later call that returns it from the cache notes it
    /// again, so a notice is not lost when an earlier call has already handed
    /// it over (the same as [`LimitReached`](Self::LimitReached)). A notice
    /// that has not been taken yet is not added twice. Changing a setting that
    /// is part of the cache key typesets the chapter again.
    ///
    /// [`LayoutWarning::message`] of this kind is the text of the panic. It
    /// can hold a piece of the book's content, so do not show it to the user
    /// or send it anywhere as it is.
    ChapterFailed,
}

/// A notice about a layout result that was returned but is not
/// complete. Read them with [`Engine::take_layout_warnings`].
///
/// The engine keeps at most 256 notices that have not been taken; past that,
/// the oldest are dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayoutWarning {
    /// What the notice is about.
    pub kind: LayoutWarningKind,
    /// The chapter the notice is about, when it is about one.
    pub chapter_index: Option<usize>,
    /// A message for logs, in English.
    pub message: String,
}

impl std::fmt::Display for LayoutWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A font loaded with [`Engine::load_user_font_bytes`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoadedFont {
    /// The family names the font provides. Set one as
    /// [`LayoutSettings::font_family`] to typeset with it.
    pub families: Vec<String>,
}

/// A highlighted char range in one chapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Highlight {
    /// Chapter of the range.
    pub chapter_index: usize,
    /// The highlighted characters of that chapter.
    pub range: TextRange,
    /// RGBA; alpha below 255 blends over the page background.
    pub color: Color,
}

impl Highlight {
    /// A highlight over `range` of one chapter, drawn in `color` (RGBA).
    pub fn new(chapter_index: usize, range: TextRange, color: Color) -> Self {
        Self {
            chapter_index,
            range,
            color,
        }
    }
}

impl Default for LayoutSettings {
    fn default() -> Self {
        Self {
            page_width: 600.0,
            page_height: 800.0,
            margin: 45.0,
            margin_top: None,
            margin_right: None,
            margin_bottom: None,
            margin_left: None,
            gutter: 0.0,
            page_side: PageSide::Single,
            max_line_length: None,
            font_size: 21.0,
            font_family: "Noto Serif CJK JP".to_string(),
            line_pitch: None,
            ruby_scale: 0.5,
            ruby_visible: true,
            letter_spacing: 0.0,
            writing_mode: None,
            text_color: None,
            background_color: None,
            override_css_color: false,
            non_linear: NonLinear::OutOfFlow,
            font_size_cap: None,
        }
    }
}

impl LayoutSettings {
    /// The largest font size and line pitch a style may ask for: the larger
    /// side of the page, or of the page a scroll's strip stands for.
    pub(crate) fn font_size_cap(&self) -> f32 {
        self.font_size_cap
            .unwrap_or_else(|| self.page_width.max(self.page_height))
            .max(1.0)
    }
}

/// One loaded `@font-face` face: the CSS family it answers to, the
/// weight/style its descriptors declare, and the family name the
/// font file itself reports. Several faces may share one CSS
/// family (regular/bold/italic); layout picks the closest match
/// for the run's weight and slant.
#[derive(Debug, Clone)]
pub(crate) struct FontAlias {
    pub family: String, // lowercased CSS family
    pub weight: u16,
    pub weight_max: u16,
    pub italic: bool,
    pub actual: String,
    /// `unicode-range` of the face; empty = all codepoints.
    pub unicode_ranges: Vec<(u32, u32)>,
}

/// キャッシュに入れる章。上限で途中までになった章は、どの上限かも一緒に持ち、
/// 組版が落ちて代わりの表示になった章は、その知らせの文面を持ち、
/// キャッシュから返すときにも、組んだときと同じ知らせを出せるようにする。
struct CachedChapter {
    pages: std::sync::Arc<Vec<Page>>,
    cut: Option<layout::LayoutCeiling>,
    /// 組版が落ちたときの `ChapterFailed` の知らせの文面。
    failure: Option<String>,
}

/// `Engine` が持つ知らせの個数の上限。取り出されないまま超えたら、古いものから捨てる。
const MAX_LAYOUT_WARNINGS: usize = 256;

/// ページが持つ復号済みの画像の画素データの合計（同じ画像は 1 回だけ数える）。
fn cached_image_bytes_of(pages: &[Page]) -> usize {
    let mut seen = std::collections::HashSet::new();
    let mut total = 0usize;
    for page in pages {
        for item in &page.items {
            if let DisplayItem::Image(placement) = item {
                if seen.insert(std::sync::Arc::as_ptr(placement.image.pixels_arc())) {
                    total = total.saturating_add(placement.image.pixels_arc().rgba.len());
                }
            }
        }
    }
    total
}

/// The typesetting engine: opens books, lays them out into pages of
/// display-list items, and owns the fonts ([`Fonts`]) the glyphs of
/// those pages refer to.
///
/// Glyph placements stay valid as long as the engine (or a clone of
/// [`Engine::fonts`]) lives; a renderer borrows [`Engine::fonts`] to
/// rasterise glyphs. An engine is `Send + Sync`; laying out takes
/// `&mut self`, so share one between threads behind a lock of your own.
pub struct Engine {
    fonts: Fonts,
    /// Upper bound on layout worker threads; `0` is automatic.
    max_layout_threads: usize,
    limits: Limits,
    /// `@font-face` faces loaded from books opened so far.
    font_aliases: Vec<FontAlias>,
    /// Embedded font payload hash -> (actual family, weight,
    /// italic) of its first face, so opening the same book twice
    /// does not register duplicate faces while aliases for every
    /// descriptor still resolve.
    loaded_fonts: std::collections::HashMap<u64, (String, u16, bool)>,
    /// Books whose embedded fonts are registered (see
    /// `cache::book_fonts_key`), so a book opened by any route is
    /// registered once, at its first layout at the latest.
    fonts_registered_for: std::collections::HashSet<u64>,
    /// Incremental layout cache: (book, settings, chapter) ->
    /// pages. A settings change re-typesets only chapters as
    /// they are requested again; unchanged chapters under the
    /// same settings are reused. Bounded (see layout_chapter).
    chapter_cache: std::collections::HashMap<(u64, u64, usize), CachedChapter>,
    cached_page_total: usize,
    /// キャッシュのページが持つ、復号した画像の画素データの合計（同じ画像は 1 回だけ数える）。
    cached_image_bytes: usize,
    /// Worker font systems for parallel whole-book layout,
    /// kept between calls so their font-matching and glyph
    /// caches stay warm (a cold worker re-matches against
    /// every system face and is slower than serial layout).
    /// Dropped whenever the font database grows (new embedded
    /// or user fonts), since their cloned databases would be
    /// stale. The signature is (face count, loaded fonts).
    layout_workers: Vec<cosmic_text::FontSystem>,
    layout_workers_signature: (usize, usize),
    /// Notices about results that were returned but are not
    /// complete, since the last [`Engine::take_layout_warnings`].
    layout_warnings: Vec<LayoutWarning>,
}

/// Worker count for whole-book layout: automatic mode caps
/// at 4 (cold-worker cost and per-worker font caches grow
/// with the count), an explicit cap is honoured up to 8, and
/// never more workers than chapters waiting.
fn layout_thread_count(max_layout_threads: usize, chapters: usize) -> usize {
    let available = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let cap = if max_layout_threads == 0 {
        available.min(4)
    } else {
        max_layout_threads.min(8)
    };
    cap.min(chapters.max(1))
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("fonts", &self.fonts)
            .field("max_layout_threads", &self.max_layout_threads)
            .field("cached_chapters", &self.chapter_cache.len())
            .field("cached_pages", &self.cached_page_total)
            .finish_non_exhaustive()
    }
}

/// Settings that are chosen once, when an [`Engine`] is built.
///
/// Get one from [`Engine::builder`]. These settings do not change the
/// pages an engine lays out (the same book and [`LayoutSettings`] give the
/// same pages for any value), so they are not part of [`LayoutSettings`].
///
/// ```
/// use hayate_kumihan::Engine;
///
/// let engine = Engine::builder().max_layout_threads(2).build();
/// # let _ = engine;
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct EngineBuilder {
    system_fonts: bool,
    max_layout_threads: usize,
    limits: Limits,
}

impl Default for EngineBuilder {
    fn default() -> Self {
        Self {
            system_fonts: true,
            max_layout_threads: 0,
            limits: Limits::default(),
        }
    }
}

impl EngineBuilder {
    /// Whether to load the fonts installed on this machine (default
    /// `true`). Turn it off for layout that does not depend on the
    /// machine, such as a server or a test: only fonts you load with
    /// [`Engine::load_user_font_bytes`] and the fonts embedded in books
    /// are then available.
    pub fn system_fonts(mut self, enabled: bool) -> Self {
        self.system_fonts = enabled;
        self
    }

    /// Upper bound on worker threads for whole-book layout
    /// ([`Engine::layout`]). `0` (default) is automatic: up to
    /// 4 workers, but only once the worker pool is warm or the
    /// book is large, because a cold worker's first shaping
    /// (font matching over every system face) costs more than
    /// serial layout saves on small books. An explicit value
    /// above 1 always parallelises (capped at 8); `1` forces
    /// serial layout. The output is identical either way.
    pub fn max_layout_threads(mut self, threads: usize) -> Self {
        self.max_layout_threads = threads;
        self
    }

    /// The limits the engine keeps to (see [`Limits`]). Limits can only be
    /// made stricter than the defaults.
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Build the engine.
    pub fn build(self) -> Engine {
        let system = if self.system_fonts {
            cosmic_text::FontSystem::new()
        } else {
            cosmic_text::FontSystem::new_with_locale_and_db(
                "en-US".to_string(),
                cosmic_text::fontdb::Database::new(),
            )
        };
        // `mut` is only needed by the test-font registration below.
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut engine = Engine {
            fonts: Fonts::new(system),
            max_layout_threads: self.max_layout_threads,
            limits: self.limits,
            font_aliases: Vec::new(),
            loaded_fonts: std::collections::HashMap::new(),
            fonts_registered_for: std::collections::HashSet::new(),
            chapter_cache: std::collections::HashMap::new(),
            cached_page_total: 0,
            cached_image_bytes: 0,
            layout_workers: Vec::new(),
            layout_workers_signature: (0, 0),
            layout_warnings: Vec::new(),
        };
        // Tests must not depend on the machine's fonts: they always
        // register the small subset font kept in `tests/fonts`
        // (OFL, see its README). `HAYATE_TEST_FONT` names an extra
        // font file (any TTF/OTF/TTC) to register as well.
        #[cfg(test)]
        {
            engine
                .fonts
                .lock()
                .system
                .db_mut()
                .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
            if let Some(path) = std::env::var_os("HAYATE_TEST_FONT") {
                let _ = engine.load_user_font_file(path);
            }
        }
        engine
    }
}

impl Engine {
    /// An engine with the default settings: the machine's fonts are
    /// loaded and the number of layout threads is automatic. Same as
    /// `Engine::builder().build()`.
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// Start building an engine with non-default settings.
    pub fn builder() -> EngineBuilder {
        EngineBuilder::default()
    }

    /// True when the font database holds at least one face.
    fn has_fonts(&self) -> bool {
        self.fonts.lock().system.db().faces().next().is_some()
    }

    /// Run a layout entry point and turn a panic inside it into
    /// [`ErrorKind::Panicked`].
    ///
    /// `AssertUnwindSafe` is sound here: the engine's mutable state
    /// is caches (shaped runs, per-chapter pages, worker font
    /// systems) that can be rebuilt, and the font database only
    /// grows. After a panic the chapter cache and the worker pool
    /// are dropped, so nothing built by the interrupted call is
    /// reused, and the call returns the error instead of a result.
    fn catch_panic<T>(
        &mut self,
        site: &'static str,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))) {
            Ok(value) => value,
            Err(payload) => {
                self.chapter_cache.clear();
                self.cached_page_total = 0;
                self.cached_image_bytes = 0;
                self.layout_workers.clear();
                Err(Error::panicked(format!(
                    "{site}: {}",
                    book::panic_message(payload.as_ref())
                )))
            }
        }
    }

    /// Notices about results that a layout call returned but could
    /// not complete (for example a chapter that stopped at a safety
    /// limit), oldest first. Clears the list.
    ///
    /// Failures that return nothing are not here: they are the
    /// [`Error`] of the call.
    pub fn take_layout_warnings(&mut self) -> Vec<LayoutWarning> {
        std::mem::take(&mut self.layout_warnings)
    }

    fn load_embedded_fonts_guarded(&mut self, book: &Book) -> book::Result<()> {
        book::guard(|| {
            self.ensure_book_fonts(book);
            Ok(())
        })
    }

    /// Register the fonts a book embeds, unless that was done already.
    /// Called when a book is opened through the engine and again at every
    /// layout, so a book opened by a free function in [`formats`] (or by
    /// another engine) is typeset with its own fonts all the same.
    fn ensure_book_fonts(&mut self, book: &Book) {
        if book.fonts.is_empty() {
            return;
        }
        // The set only holds numbers; resetting it at worst repeats a
        // registration, which `loaded_fonts` makes a no-op.
        if self.fonts_registered_for.len() >= 1024 {
            self.fonts_registered_for.clear();
        }
        if self
            .fonts_registered_for
            .insert(cache::book_fonts_key(book))
        {
            self.load_embedded_fonts(book);
        }
    }

    /// The options of an open call, with the single-text-file limit of this
    /// engine ([`Limits::max_text_bytes`]) applied on top of the caller's.
    fn open_options_within_limits(&self, options: &OpenOptions) -> OpenOptions {
        let mut options = options.clone();
        let engine_limit = self.limits.max_text_bytes();
        options.max_text_bytes = Some(
            options
                .max_text_bytes
                .map_or(engine_limit, |l| l.min(engine_limit)),
        );
        options
    }

    /// Open a book from a file, and register the fonts it embeds. The format is chosen by the extension of `path` ([`Format::from_path`]); an extension that is not known is an [`ErrorKind::Unsupported`] error. Errors are [`Error`]s; a malformed book never panics.
    pub fn open_book(&mut self, path: impl AsRef<Path>) -> book::Result<Book> {
        self.open_book_with_options(path, &OpenOptions::default())
    }

    /// Open a book held in memory, for hosts that get the bytes from
    /// somewhere other than a file (a download, an archive, a test). The
    /// caller names the [`Format`], because bytes have no
    /// extension to read it from. Embedded fonts are registered, as with
    /// [`Engine::open_book`].
    ///
    /// The size limit for a single-text-file book is [`Limits::max_text_bytes`].
    /// [`open_bytes`] opens the same bytes with a fixed 32 MiB limit.
    /// A book opened either way gets its embedded fonts registered when the engine
    /// typesets it.
    pub fn open_bytes(&mut self, bytes: &[u8], format: formats::Format) -> Result<Book> {
        let options = self.open_options_within_limits(&OpenOptions::default());
        let book = options.open_bytes(bytes, format)?;
        self.load_embedded_fonts_guarded(&book)?;
        Ok(book)
    }

    /// Open a book choosing a rendition (multiple renditions).
    pub fn open_book_with_options(
        &mut self,
        path: impl AsRef<Path>,
        options: &OpenOptions,
    ) -> book::Result<Book> {
        let book = self.open_options_within_limits(options).open(path)?;
        self.load_embedded_fonts_guarded(&book)?;
        Ok(book)
    }

    /// Load a user-chosen font (e.g. a reading UD font the host
    /// bundles or the user picked from disk) into the font
    /// system. Accepts TTF/OTF/TTC and WOFF/WOFF2 bytes.
    /// Returns the family names the font provides; set one as
    /// [`LayoutSettings::font_family`] to typeset with it.
    /// Oversized or unparseable input is an error, never a
    /// panic. The same bytes loaded twice register once.
    pub fn load_user_font_bytes(&mut self, bytes: &[u8]) -> Result<LoadedFont> {
        // 外部の字体の解析器（WOFF2 の展開など）が落ちても、呼ぶ側へ出さない。
        crate::book::guard(|| {
            use std::hash::{Hash, Hasher};
            const MAX_USER_FONT_BYTES: usize = 64 * 1024 * 1024;
            if bytes.is_empty() || bytes.len() > MAX_USER_FONT_BYTES {
                return Err(Error::new(
                    ErrorKind::LimitExceeded,
                    "font size out of range",
                ));
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut hasher);
            let hash = hasher.finish();
            if let Some((family, _, _)) = self.loaded_fonts.get(&hash) {
                return Ok(LoadedFont {
                    families: vec![family.clone()],
                });
            }
            let sfnt = if bytes.starts_with(b"wOFF") {
                decode_woff(bytes).ok_or_else(|| Error::corrupt("invalid WOFF font"))?
            } else if bytes.starts_with(b"wOF2") {
                decode_woff2(bytes).ok_or_else(|| Error::corrupt("invalid WOFF2 font"))?
            } else {
                bytes.to_vec()
            };
            let ids = self.fonts.lock().system.db_mut().load_font_source(
                cosmic_text::fontdb::Source::Binary(std::sync::Arc::new(sfnt)),
            );
            let mut families: Vec<String> = Vec::new();
            for id in &ids {
                if let Some(face) = self.fonts.lock().system.db().face(*id) {
                    for (family, _) in &face.families {
                        if !families.contains(family) {
                            families.push(family.clone());
                        }
                    }
                }
            }
            if families.is_empty() {
                return Err(Error::corrupt("no usable font face in input"));
            }
            // A new face can change fallback shaping under the
            // same settings; cached pages may be stale.
            self.clear_layout_cache();
            let first = ids.first().and_then(|id| {
                self.fonts.lock().system.db().face(*id).map(|face| {
                    (
                        face.weight.0,
                        face.style != cosmic_text::fontdb::Style::Normal,
                    )
                })
            });
            if let Some((weight, italic)) = first {
                self.loaded_fonts
                    .insert(hash, (families[0].clone(), weight, italic));
            }
            Ok(LoadedFont { families })
        })
    }

    /// [`Engine::load_user_font_bytes`] from a file path.
    pub fn load_user_font_file(&mut self, path: impl AsRef<Path>) -> Result<LoadedFont> {
        let bytes = std::fs::read(path.as_ref())?;
        self.load_user_font_bytes(&bytes)
    }

    /// Family names currently available to typesetting
    /// (system fonts plus everything loaded so far), sorted.
    /// Hosts use this for a font picker.
    pub fn available_font_families(&self) -> Vec<String> {
        let mut families: Vec<String> = Vec::new();
        for face in self.fonts.lock().system.db().faces() {
            for (family, _) in &face.families {
                if !families.contains(family) {
                    families.push(family.clone());
                }
            }
        }
        families.sort();
        families
    }

    /// Load `@font-face` fonts embedded in the book into the font
    /// system and remember CSS family -> actual family aliases.
    /// WOFF (v1) and WOFF2 are decompressed to sfnt first. Faces
    /// that fail to parse (IDPF/XOR-obfuscated, corrupt) are
    /// skipped silently; text falls back to system fonts.
    fn load_embedded_fonts(&mut self, book: &Book) {
        use std::hash::{Hash, Hasher};
        for (css_href, css_text) in &book.css_files {
            let sheet = css::StyleSheet::parse(css_text);
            for face in &sheet.font_faces {
                if face.src.starts_with("data:") || face.src.contains("://") {
                    continue;
                }
                let path = book::resolve_href(css_href, &face.src);
                let Some(bytes) = book.fonts.get(&path) else {
                    continue;
                };
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                bytes.hash(&mut hasher);
                let hash = hasher.finish();
                let known = match self.loaded_fonts.get(&hash) {
                    Some(info) => Some(info.clone()),
                    None => {
                        let sfnt = if bytes.starts_with(b"wOFF") {
                            match decode_woff(bytes) {
                                Some(decoded) => decoded,
                                None => continue,
                            }
                        } else if bytes.starts_with(b"wOF2") {
                            match decode_woff2(bytes) {
                                Some(decoded) => decoded,
                                None => continue,
                            }
                        } else {
                            bytes.clone()
                        };
                        let ids = self.fonts.lock().system.db_mut().load_font_source(
                            cosmic_text::fontdb::Source::Binary(std::sync::Arc::new(sfnt)),
                        );
                        let info = ids.first().and_then(|id| {
                            self.fonts.lock().system.db().face(*id).and_then(|face| {
                                face.families.first().map(|(actual, _)| {
                                    (
                                        actual.clone(),
                                        face.weight.0,
                                        face.style != cosmic_text::fontdb::Style::Normal,
                                    )
                                })
                            })
                        });
                        if let Some(info) = &info {
                            self.loaded_fonts.insert(hash, info.clone());
                        }
                        info
                    }
                };
                if let Some((actual, face_weight, face_italic)) = known {
                    // Descriptors win over the file's own metadata:
                    // CSS font matching is defined on descriptors.
                    let weight = face.weight.unwrap_or(face_weight);
                    let alias = FontAlias {
                        family: face.family.to_ascii_lowercase(),
                        weight,
                        weight_max: face.weight_max.unwrap_or(weight),
                        italic: face.italic.unwrap_or(face_italic),
                        actual,
                        unicode_ranges: face.unicode_ranges.clone(),
                    };
                    if !self.font_aliases.iter().any(|a| {
                        a.family == alias.family
                            && a.weight == alias.weight
                            && a.weight_max == alias.weight_max
                            && a.italic == alias.italic
                            && a.actual == alias.actual
                            && a.unicode_ranges == alias.unicode_ranges
                    }) {
                        self.font_aliases.push(alias);
                    }
                }
            }
        }
    }

    /// Lay out the whole book into pages of display-list items.
    /// Each chapter starts on a new page. Chapters with spine
    /// `linear="no"` are skipped unless
    /// [`LayoutSettings::non_linear`] is [`NonLinear::InFlow`].
    ///
    /// Chapters not already in the incremental cache are
    /// typeset in parallel across worker threads when the book
    /// is large enough to amortise them (see
    /// [`EngineBuilder::max_layout_threads`]). Each worker
    /// gets its own font system built on a clone of the font
    /// database, so glyph font IDs match the engine's exactly
    /// and the result is identical to serial layout. A worker
    /// failure falls back to serial layout for that chapter.
    ///
    /// Fails with [`ErrorKind::NoFonts`] when no font is available,
    /// and with [`ErrorKind::Panicked`] when a panic inside the
    /// layout was caught; both return no pages at all.
    pub fn layout(&mut self, book: &Book, settings: &LayoutSettings) -> Result<Vec<Page>> {
        self.catch_panic(stringify!(layout), |engine| {
            engine.layout_unguarded(book, settings)
        })
    }

    fn layout_unguarded(&mut self, book: &Book, settings: &LayoutSettings) -> Result<Vec<Page>> {
        // 本の字体を登録した後で数える。字体を埋め込んだ本は、システムの字体が無くても組める。
        self.ensure_book_fonts(book);
        if !self.has_fonts() {
            return Err(Error::no_fonts());
        }
        // Whole-book layout goes through the per-chapter cache
        // so repeat layouts (and settings round-trips) reuse
        // chapters instead of re-shaping the whole book.
        let linear: Vec<usize> = book
            .chapters
            .iter()
            .enumerate()
            .filter(|(_, chapter)| settings.non_linear.includes(chapter))
            .map(|(i, _)| i)
            .collect();
        let book_fp = book_cache_key(book);
        let misses: Vec<usize> = linear
            .iter()
            .copied()
            .filter(|&i| {
                !self
                    .chapter_cache
                    .contains_key(&self.chapter_cache_key(book_fp, settings, i))
            })
            .collect();
        // 本全体で、復号する画像の合計に上限を置く（並列に組む各スレッドも同じ残りを使う）。
        let shared_budget = layout::new_shared_decode_budget();
        let _shared = layout::SharedDecodeGuard::install(shared_budget.clone());
        let threads = layout_thread_count(self.max_layout_threads, misses.len());
        let work_bytes: usize = misses.iter().map(|&i| book.chapters[i].xhtml.len()).sum();
        // Automatic mode is conservative: a cold worker pool
        // costs ~0.25s per worker in first-shaping font
        // matching (measured), which only pays off on large
        // books or once the pool is warm. An explicit thread
        // count always parallelises.
        let pool_warm = !self.layout_workers.is_empty()
            && self.layout_workers_signature
                == (
                    self.fonts.lock().system.db().faces().count(),
                    self.loaded_fonts.len(),
                );
        let worth_parallel = self.max_layout_threads > 1 || pool_warm || work_bytes >= 1024 * 1024;
        if threads > 1 && misses.len() > 1 && work_bytes >= 16 * 1024 && worth_parallel {
            let results =
                self.layout_chapters_parallel(book, settings, &misses, threads, &shared_budget);
            for (chapter_index, outcome) in misses.iter().zip(results) {
                if let Some(outcome) = outcome {
                    self.note_cut(*chapter_index, outcome.cut);
                    self.insert_cached_chapter(book_fp, settings, *chapter_index, outcome, None);
                }
            }
        }
        let mut pages = Vec::new();
        for i in linear {
            pages.extend(self.layout_chapter_keyed(book, book_fp, i, settings)?);
        }
        Ok(pages)
    }

    /// Typeset `chapters` on `threads` workers. Returns one
    /// slot per requested chapter; `None` means that chapter
    /// failed on a worker and the caller should redo it
    /// serially.
    fn layout_chapters_parallel(
        &mut self,
        book: &Book,
        settings: &LayoutSettings,
        chapters: &[usize],
        threads: usize,
        shared_budget: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Vec<Option<layout::LayoutOutcome>> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        // Reuse pooled workers while the font database is
        // unchanged; rebuild when it grows.
        let signature = (
            self.fonts.lock().system.db().faces().count(),
            self.loaded_fonts.len(),
        );
        if signature != self.layout_workers_signature {
            self.layout_workers.clear();
            self.layout_workers_signature = signature;
        }
        let locale = self.fonts.lock().system.locale().to_string();
        let mut workers = std::mem::take(&mut self.layout_workers);
        while workers.len() < threads {
            // Clone the database per worker: slotmap keys
            // (font IDs) survive the clone, embedded font
            // payloads are Arc-shared, and system faces are
            // file references, so this is far cheaper than
            // rescanning system fonts.
            workers.push(cosmic_text::FontSystem::new_with_locale_and_db(
                locale.clone(),
                self.fonts.lock().system.db().clone(),
            ));
        }
        workers.truncate(threads);
        let font_aliases = &self.font_aliases;
        #[cfg(test)]
        let test_ceilings = layout::test_ceilings();
        let next = AtomicUsize::new(0);
        let results: Vec<std::sync::Mutex<Option<layout::LayoutOutcome>>> = chapters
            .iter()
            .map(|_| std::sync::Mutex::new(None))
            .collect();
        let returned: Vec<cosmic_text::FontSystem> = std::thread::scope(|scope| {
            let handles: Vec<_> = workers
                .into_iter()
                .map(|mut fs| {
                    let next = &next;
                    let results = &results;
                    scope.spawn(move || {
                        let _shared = layout::SharedDecodeGuard::install(shared_budget.clone());
                        #[cfg(test)]
                        layout::set_test_ceilings(test_ceilings);
                        loop {
                            let slot = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&chapter_index) = chapters.get(slot) else {
                                break;
                            };
                            // A panic in one chapter must not
                            // take down the whole layout; the
                            // caller redoes failed chapters
                            // serially.
                            let outcome =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    layout::layout_chapter(
                                        &mut fs,
                                        book,
                                        chapter_index,
                                        settings,
                                        font_aliases,
                                    )
                                }));
                            if let Ok(outcome) = outcome {
                                if let Ok(mut cell) = results[slot].lock() {
                                    *cell = Some(outcome);
                                }
                            }
                        }
                        fs
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .collect()
        });
        self.layout_workers = returned;
        results
            .into_iter()
            .map(|cell| cell.into_inner().unwrap_or(None))
            .collect()
    }

    /// `book_key` は本の中身を全部なめるので、呼ぶ側が 1 回の操作につき 1 回だけ
    /// 計算して渡す（章ごとに計算すると、章の数 × 本の大きさの時間がかかる）。
    fn chapter_cache_key(
        &self,
        book_key: u64,
        settings: &LayoutSettings,
        chapter_index: usize,
    ) -> (u64, u64, usize) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        settings_cache_key(settings).hash(&mut h);
        self.font_aliases.len().hash(&mut h);
        (book_key, h.finish(), chapter_index)
    }

    fn insert_cached_chapter(
        &mut self,
        book_key: u64,
        settings: &LayoutSettings,
        chapter_index: usize,
        outcome: layout::LayoutOutcome,
        failure: Option<String>,
    ) {
        let layout::LayoutOutcome { pages, cut } = outcome;
        // Bound the cache: a long reading session across many
        // books/settings must not retain unbounded pages.
        let max_chapters = self.limits.max_cached_chapters();
        let max_pages = self.limits.max_cached_pages();
        // 復号した画像も、章の数・ページ数の上限とは別に、キャッシュ全体で数える。
        const MAX_CACHED_IMAGE_BYTES: usize = layout::MAX_DECODED_IMAGE_BYTES_PER_LAYOUT;
        let image_bytes = cached_image_bytes_of(&pages);
        if self.chapter_cache.len() >= max_chapters
            || self.cached_page_total + pages.len() > max_pages
            || self.cached_image_bytes + image_bytes > MAX_CACHED_IMAGE_BYTES
        {
            self.clear_layout_cache();
        }
        if max_chapters > 0 && pages.len() <= max_pages && image_bytes <= MAX_CACHED_IMAGE_BYTES {
            self.cached_page_total += pages.len();
            self.cached_image_bytes += image_bytes;
            let key = self.chapter_cache_key(book_key, settings, chapter_index);
            self.chapter_cache.insert(
                key,
                CachedChapter {
                    pages: std::sync::Arc::new(pages),
                    cut,
                    failure,
                },
            );
        }
    }

    /// The limits this engine keeps to.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// What the engine holds right now: the layout cache, the
    /// registered embedded fonts and the glyph images that renderers drew.
    pub fn stats(&self) -> EngineStats {
        let (glyph_cache_images, glyph_cache_bytes) = self.fonts.glyph_cache_size();
        EngineStats {
            cached_chapters: self.chapter_cache.len(),
            cached_pages: self.cached_page_total,
            embedded_fonts: self.loaded_fonts.len(),
            glyph_cache_images,
            glyph_cache_bytes,
        }
    }

    /// Number of chapters currently held in the incremental
    /// layout cache (for hosts/tests observing reuse).
    pub fn cached_chapter_count(&self) -> usize {
        self.chapter_cache.len()
    }

    /// Drop the incremental layout cache (e.g. after loading a
    /// user font that changes shaping under the same settings).
    pub fn clear_layout_cache(&mut self) {
        self.chapter_cache.clear();
        self.cached_page_total = 0;
        self.cached_image_bytes = 0;
    }

    /// Lay out one chapter only, for lazy/cached display of large
    /// books: opening a book and showing the first chapter does
    /// not shape the rest. Pages carry `chapter_index` set to the
    /// requested chapter, and concatenating every chapter's pages
    /// in order equals [`Engine::layout`]. Out-of-range chapters
    /// yield `Ok` with no pages. Errors are the same as
    /// [`Engine::layout`].
    pub fn layout_chapter(
        &mut self,
        book: &Book,
        chapter_index: usize,
        settings: &LayoutSettings,
    ) -> Result<Vec<Page>> {
        self.catch_panic(stringify!(layout_chapter), |engine| {
            engine.layout_chapter_unguarded(book, chapter_index, settings)
        })
    }

    fn layout_chapter_unguarded(
        &mut self,
        book: &Book,
        chapter_index: usize,
        settings: &LayoutSettings,
    ) -> Result<Vec<Page>> {
        if chapter_index >= book.chapters.len() {
            // 範囲外の章の空の結果（と、フォントが無いときの `Err`）は、`layout_chapter_keyed` が返す。
            return self.layout_chapter_keyed(book, 0, chapter_index, settings);
        }
        // 本の字体を登録した後で数える。
        self.ensure_book_fonts(book);
        if !self.has_fonts() {
            return Err(Error::no_fonts());
        }
        self.layout_chapter_keyed(book, book_cache_key(book), chapter_index, settings)
    }

    /// 1 章を組む（キャッシュに無ければ）。章の組版が落ちても、その章を代わりの表示にして
    /// 返す。`book_key` は呼ぶ側が計算して渡す。
    fn layout_chapter_keyed(
        &mut self,
        book: &Book,
        book_key: u64,
        chapter_index: usize,
        settings: &LayoutSettings,
    ) -> Result<Vec<Page>> {
        // 本の字体を登録した後で数える。
        self.ensure_book_fonts(book);
        if !self.has_fonts() {
            return Err(Error::no_fonts());
        }
        if chapter_index >= book.chapters.len() {
            return Ok(Vec::new());
        }
        let key = self.chapter_cache_key(book_key, settings, chapter_index);
        if let Some(cached) = self.chapter_cache.get(&key) {
            let (pages, cut, failure) =
                ((*cached.pages).clone(), cached.cut, cached.failure.clone());
            // キャッシュから返すときも、組んだときと同じ知らせを出す。
            self.note_cut(chapter_index, cut);
            self.note_failure(chapter_index, failure);
            return Ok(pages);
        }
        // 1 つの章の組版が落ちても、本全体を 0 ページにしない。落ちた章は
        // 「表示できません」の代わりの表示にして、残りの章は組む。
        let laid_out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            layout::layout_chapter(
                &mut self.fonts.lock().system,
                book,
                chapter_index,
                settings,
                &self.font_aliases,
            )
        }));
        let (outcome, failure) = match laid_out {
            Ok(outcome) => {
                self.note_cut(chapter_index, outcome.cut);
                (outcome, None)
            }
            Err(payload) => {
                let message = format!(
                    "layout_chapter {chapter_index}: {}",
                    book::panic_message(payload.as_ref())
                );
                self.note_failure(chapter_index, Some(message.clone()));
                let outcome = layout::LayoutOutcome {
                    pages: self.unavailable_chapter_pages(book, chapter_index, settings),
                    cut: None,
                };
                (outcome, Some(message))
            }
        };
        let pages = outcome.pages.clone();
        self.insert_cached_chapter(book_key, settings, chapter_index, outcome, failure);
        Ok(pages)
    }

    /// 章が上限で途中までになったことを、`take_layout_warnings` で取れる知らせに入れる。
    /// まだ取り出されていない同じ知らせは重ねない（キャッシュから返し続けても増えない）。
    fn note_cut(&mut self, chapter_index: usize, cut: Option<layout::LayoutCeiling>) {
        let Some(cut) = cut else {
            return;
        };
        let message = match cut {
            layout::LayoutCeiling::DisplayItems(n) => format!(
                "chapter {chapter_index} was cut at the display item limit ({n} items): \
                 the rest of the chapter is dropped"
            ),
            layout::LayoutCeiling::Pages(n) => format!(
                "chapter {chapter_index} was cut at the page limit ({n} pages): \
                 the rest of the chapter is dropped"
            ),
            layout::LayoutCeiling::BlockItems(n) => format!(
                "chapter {chapter_index} had a block cut at the limit on the items one block \
                 can make ({n} items): the rest of that block is dropped, and the rest of \
                 the chapter is laid out"
            ),
        };
        let warning = LayoutWarning {
            kind: LayoutWarningKind::LimitReached,
            chapter_index: Some(chapter_index),
            message,
        };
        self.push_warning(warning);
    }

    /// 章の組版が落ちて代わりの表示になったことを、`take_layout_warnings` で取れる知らせに入れる。
    /// `note_cut` と同じく、まだ取り出されていない同じ知らせは重ねない。
    fn note_failure(&mut self, chapter_index: usize, message: Option<String>) {
        let Some(message) = message else {
            return;
        };
        self.push_warning(LayoutWarning {
            kind: LayoutWarningKind::ChapterFailed,
            chapter_index: Some(chapter_index),
            message,
        });
    }

    /// 知らせを足す。同じ知らせが取り出されずに残っていれば足さず、
    /// 個数が `MAX_LAYOUT_WARNINGS` を超えたら古いものから捨てる。
    fn push_warning(&mut self, warning: LayoutWarning) {
        if self.layout_warnings.contains(&warning) {
            return;
        }
        self.layout_warnings.push(warning);
        if self.layout_warnings.len() > MAX_LAYOUT_WARNINGS {
            let excess = self.layout_warnings.len() - MAX_LAYOUT_WARNINGS;
            self.layout_warnings.drain(..excess);
        }
    }

    /// 組版が落ちた章の代わりに出す、「この章は表示できません」の 1 ページ。
    /// 代わりの組版も落ちたときは、章の番号だけを持つ空白のページにする。
    fn unavailable_chapter_pages(
        &mut self,
        book: &Book,
        chapter_index: usize,
        settings: &LayoutSettings,
    ) -> Vec<Page> {
        let notice = Book {
            vertical: book.vertical,
            page_progression: book.page_progression,
            chapters: vec![Chapter {
                href: "unavailable.xhtml".to_string(),
                xhtml: "<html><body><p>この章は表示できません。</p></body></html>".to_string(),
                linear: true,
                ..Default::default()
            }],
            ..Book::default()
        };
        let laid_out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            layout::layout_chapter(
                &mut self.fonts.lock().system,
                &notice,
                0,
                settings,
                &self.font_aliases,
            )
        }));
        let mut pages = laid_out.map(|outcome| outcome.pages).unwrap_or_default();
        if pages.is_empty() {
            pages.push(Page::new(settings.page_width, settings.page_height));
        }
        for page in &mut pages {
            page.chapter_index = chapter_index;
        }
        pages
    }

    /// Fixed-layout spread as a display list, typesetting
    /// text-only pages (no page image) instead of leaving
    /// them empty. Image pages behave exactly like
    /// [`fixed_layout_spread_page`]; a text page is typeset
    /// at its declared page size with `settings` (margin
    /// scaled to that size) and the resulting first page is
    /// scaled into its placement, links included. Content
    /// beyond one declared page is not shown, matching the
    /// fixed-layout contract. Errors are the same as
    /// [`Engine::layout`].
    pub fn fixed_layout_spread_page_typeset(
        &mut self,
        book: &Book,
        spread: &FixedSpread,
        viewport_width: f32,
        viewport_height: f32,
        settings: &LayoutSettings,
    ) -> Result<Page> {
        self.catch_panic(stringify!(fixed_layout_spread_page_typeset), |engine| {
            engine.fixed_layout_spread_page_typeset_unguarded(
                book,
                spread,
                viewport_width,
                viewport_height,
                settings,
            )
        })
    }

    fn fixed_layout_spread_page_typeset_unguarded(
        &mut self,
        book: &Book,
        spread: &FixedSpread,
        viewport_width: f32,
        viewport_height: f32,
        settings: &LayoutSettings,
    ) -> Result<Page> {
        let mut page = fixed_layout_spread_page(book, spread, viewport_width, viewport_height);
        for placement in &spread.placements {
            let Some(fixed) = book.fixed_layout_pages.get(placement.page_index) else {
                continue;
            };
            if fixed.image.is_some() {
                continue;
            }
            let Some(chapter_index) = fixed.chapter_index else {
                continue;
            };
            if !placement.width.is_finite()
                || !placement.height.is_finite()
                || placement.width <= 0.0
                || placement.height <= 0.0
            {
                continue;
            }
            let declared_w = fixed.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
            let declared_h = fixed.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
            let mut page_settings = settings.clone();
            page_settings.page_width = declared_w;
            page_settings.page_height = declared_h;
            let margin_scale = if settings.page_width > 0.0 {
                declared_w / settings.page_width
            } else {
                1.0
            };
            page_settings.margin *= margin_scale;
            page_settings.margin_top = page_settings.margin_top.map(|v| v * margin_scale);
            page_settings.margin_right = page_settings.margin_right.map(|v| v * margin_scale);
            page_settings.margin_bottom = page_settings.margin_bottom.map(|v| v * margin_scale);
            page_settings.margin_left = page_settings.margin_left.map(|v| v * margin_scale);
            page_settings.gutter = 0.0;
            page_settings.max_line_length = None;
            page_settings.font_size *= margin_scale;
            if let Some(pitch) = page_settings.line_pitch {
                page_settings.line_pitch = Some(pitch * margin_scale);
            }
            let pages = self.layout_chapter(book, chapter_index, &page_settings)?;
            let Some(mut first) = pages.into_iter().next() else {
                continue;
            };
            let scale = (placement.width / declared_w).min(placement.height / declared_h);
            first.scale_translate(scale, placement.x, placement.y);
            page.items.extend(first.items);
            page.links.extend(first.links);
            if page.background.is_none() {
                page.background = first.background;
            }
        }
        // The images and the typeset pages are composed: order them as one.
        page.sort_by_paint_order();
        Ok(page)
    }

    /// Single fixed-layout page, typesetting text-only pages;
    /// see [`Engine::fixed_layout_spread_page_typeset`]. `Ok(None)`
    /// when the page does not exist or the viewport is empty.
    pub fn fixed_layout_single_page_typeset(
        &mut self,
        book: &Book,
        page_index: usize,
        viewport_width: f32,
        viewport_height: f32,
        settings: &LayoutSettings,
    ) -> Result<Option<Page>> {
        self.catch_panic(stringify!(fixed_layout_single_page_typeset), |engine| {
            engine.fixed_layout_single_page_typeset_unguarded(
                book,
                page_index,
                viewport_width,
                viewport_height,
                settings,
            )
        })
    }

    fn fixed_layout_single_page_typeset_unguarded(
        &mut self,
        book: &Book,
        page_index: usize,
        viewport_width: f32,
        viewport_height: f32,
        settings: &LayoutSettings,
    ) -> Result<Option<Page>> {
        let Some(fixed) = book.fixed_layout_pages.get(page_index) else {
            return Ok(None);
        };
        if !(viewport_width.is_finite() && viewport_width > 0.0)
            || !(viewport_height.is_finite() && viewport_height > 0.0)
        {
            return Ok(None);
        }
        let pw = fixed.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
        let ph = fixed.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
        let scale = (viewport_width / pw).min(viewport_height / ph);
        let (w, h) = (pw * scale, ph * scale);
        let spread = FixedSpread {
            placements: vec![FixedPagePlacement {
                page_index,
                x: (viewport_width - w) / 2.0,
                y: (viewport_height - h) / 2.0,
                width: w,
                height: h,
                scale,
            }],
        };
        self.fixed_layout_spread_page_typeset(
            book,
            &spread,
            viewport_width,
            viewport_height,
            settings,
        )
        .map(Some)
    }

    /// Lay out one chapter as a single continuous display list
    /// for scroll display, without page splitting. Horizontal
    /// writing grows downward (scroll vertically); vertical
    /// writing grows leftward from the first column (scroll
    /// horizontally, first column at the right). The returned
    /// page is trimmed to the content plus margins. Chapters too
    /// long for one strip are stitched from page bands.
    ///
    /// With [`ScrollMode::Stacked`], normal pages are laid out and stacked
    /// downward, which is how most vertical-writing readers offer vertical
    /// scrolling. Errors are the same as [`Engine::layout`].
    pub fn layout_chapter_scroll(
        &mut self,
        book: &Book,
        chapter_index: usize,
        settings: &LayoutSettings,
        mode: ScrollMode,
    ) -> Result<Page> {
        self.catch_panic(stringify!(layout_chapter_scroll), |engine| {
            engine.layout_chapter_scroll_unguarded(book, chapter_index, settings, mode)
        })
    }

    fn layout_chapter_scroll_unguarded(
        &mut self,
        book: &Book,
        chapter_index: usize,
        settings: &LayoutSettings,
        mode: ScrollMode,
    ) -> Result<Page> {
        let vertical = match settings.writing_mode {
            Some(WritingMode::Vertical) => true,
            Some(WritingMode::Horizontal) => false,
            None => book.vertical,
        };
        if mode == ScrollMode::Stacked {
            let pages = self.layout_chapter(book, chapter_index, settings)?;
            return Ok(merge_scroll_pages(
                pages,
                chapter_index,
                settings,
                vertical,
                true,
            ));
        }
        let mut strip = settings.clone();
        strip.font_size_cap = Some(settings.font_size_cap());
        // One very long strip along the flow axis. 2M px keeps
        // f32 coordinate precision sub-pixel while covering
        // chapters far beyond typical size.
        if vertical {
            strip.page_width = 2_000_000.0;
        } else {
            strip.page_height = 2_000_000.0;
        }
        let pages = self.layout_chapter(book, chapter_index, &strip)?;
        Ok(merge_scroll_pages(
            pages,
            chapter_index,
            settings,
            vertical,
            false,
        ))
    }

    /// The engine's fonts, to hand to a renderer
    /// (`Renderer::render(page, engine.fonts(), 1.0)`). Clone the result
    /// to give it to another thread.
    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }
}

/// Decompress a WOFF2 font to sfnt via the `wuff` crate (pure
/// Rust, MIT). Wrapped in catch_unwind so a malformed embedded
/// font can never panic the reader; failures fall back to system
/// fonts.
/// Decompressed-font ceiling. Embedded fonts are untrusted;
/// expansion must be bounded before allocation, not after.
const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;

fn decode_woff2(data: &[u8]) -> Option<Vec<u8>> {
    // WOFF2 header: totalSfntSize at offset 16. Reject fonts
    // whose declared decompressed size exceeds the cap before
    // handing bytes to the decompressor.
    let declared = data
        .get(16..20)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)?;
    if declared > MAX_FONT_BYTES {
        return None;
    }
    let out = std::panic::catch_unwind(|| wuff::decompress_woff2(data).ok())
        .ok()
        .flatten()?;
    if out.len() > MAX_FONT_BYTES {
        return None;
    }
    Some(out)
}

/// Decompress a WOFF (v1) font to a plain sfnt (TTF/OTF) byte
/// stream: zlib-decompress each table and rebuild the offset table
/// and checksums.
fn decode_woff(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    if data.len() < 44 || !data.starts_with(b"wOFF") {
        return None;
    }
    let u16_at = |off: usize| -> Option<u16> {
        data.get(off..off + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    };
    let u32_at = |off: usize| -> Option<u32> {
        data.get(off..off + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let flavor = u32_at(4)?;
    let num_tables = u16_at(12)? as usize;
    if num_tables == 0 || data.len() < 44 + num_tables * 20 {
        return None;
    }
    struct Table {
        tag: [u8; 4],
        data: Vec<u8>,
        checksum: u32,
    }
    let mut tables: Vec<Table> = Vec::with_capacity(num_tables);
    let mut total_orig = 0usize;
    for i in 0..num_tables {
        let dir = 44 + i * 20;
        let tag: [u8; 4] = data[dir..dir + 4].try_into().ok()?;
        let offset = u32_at(dir + 4)? as usize;
        let comp_len = u32_at(dir + 8)? as usize;
        let orig_len = u32_at(dir + 12)? as usize;
        let checksum = u32_at(dir + 16)?;
        // Bound expansion from the directory before allocating:
        // orig_len is attacker-controlled.
        total_orig = total_orig.checked_add(orig_len)?;
        if total_orig > MAX_FONT_BYTES {
            return None;
        }
        let raw = data.get(offset..offset.checked_add(comp_len)?)?;
        let table_data = if comp_len == orig_len {
            raw.to_vec()
        } else {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(raw)
                .take(orig_len as u64 + 1)
                .read_to_end(&mut out)
                .ok()?;
            if out.len() != orig_len {
                return None;
            }
            out
        };
        tables.push(Table {
            tag,
            data: table_data,
            checksum,
        });
    }
    // Rebuild sfnt: offset table + directory + 4-aligned tables.
    let header_len = 12 + num_tables * 16;
    let mut offsets = Vec::with_capacity(num_tables);
    let mut pos = header_len;
    for table in &tables {
        pos = pos.div_ceil(4) * 4;
        offsets.push(pos);
        pos += table.data.len();
    }
    let mut out = vec![0u8; pos];
    let entry_selector = (usize::BITS - num_tables.leading_zeros() - 1) as u16;
    let search_range = (16u32 << entry_selector) as u16;
    out[0..4].copy_from_slice(&flavor.to_be_bytes());
    out[4..6].copy_from_slice(&(num_tables as u16).to_be_bytes());
    out[6..8].copy_from_slice(&search_range.to_be_bytes());
    out[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    // 表が 4096 以上だと 16 倍が u16 に収まらない（そういう sfnt は規格の外）。u32 で計算して
    // 下位 16 ビットを入れる（`u16` のまま掛けると、デバッグビルドで桁あふれで落ちる）。
    let range_shift = (16 * num_tables as u32 - (16u32 << entry_selector)) as u16;
    out[10..12].copy_from_slice(&range_shift.to_be_bytes());
    for (i, table) in tables.iter().enumerate() {
        let dir = 12 + i * 16;
        out[dir..dir + 4].copy_from_slice(&table.tag);
        out[dir + 4..dir + 8].copy_from_slice(&table.checksum.to_be_bytes());
        out[dir + 8..dir + 12].copy_from_slice(&(offsets[i] as u32).to_be_bytes());
        out[dir + 12..dir + 16].copy_from_slice(&(table.data.len() as u32).to_be_bytes());
        out[offsets[i]..offsets[i] + table.data.len()].copy_from_slice(&table.data);
    }
    // head.checkSumAdjustment: zero it, checksum the whole font,
    // store 0xB1B0AFBA - sum.
    if let Some(i) = tables.iter().position(|t| &t.tag == b"head") {
        let adj = offsets[i] + 8;
        if adj + 4 <= out.len() {
            out[adj..adj + 4].copy_from_slice(&[0, 0, 0, 0]);
            let sum = sfnt_checksum(&out);
            let adjustment = 0xB1B0_AFBAu32.wrapping_sub(sum);
            out[adj..adj + 4].copy_from_slice(&adjustment.to_be_bytes());
        }
    }
    Some(out)
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(word));
    }
    sum
}

/// Merge strip pages into one trimmed continuous page.
fn merge_scroll_pages(
    pages: Vec<Page>,
    chapter_index: usize,
    settings: &LayoutSettings,
    vertical: bool,
    stacked: bool,
) -> Page {
    let mut merged = Page {
        width: settings.page_width,
        height: settings.page_height,
        items: Vec::new(),
        links: Vec::new(),
        chapter_index,
        char_start: CharOffset::new(0),
        char_end: CharOffset::new(0),
        vertical,
        background: settings.background_color,
    };
    if pages.is_empty() {
        return merged;
    }
    merged.background = pages[0].background.or(settings.background_color);
    merged.char_start = pages
        .first()
        .map(|p| p.char_start)
        .unwrap_or(CharOffset::new(0));
    merged.char_end = pages
        .last()
        .map(|p| p.char_end)
        .unwrap_or(CharOffset::new(0));
    let band = if vertical && !stacked {
        settings.page_width
    } else {
        settings.page_height
    };
    let count = pages.len();
    for (i, page) in pages.into_iter().enumerate() {
        // Vertical flow strips run right-to-left: the first band
        // is rightmost. Stacked bands and horizontal strips
        // stack downward in reading order.
        let (dx, dy) = if vertical && !stacked {
            ((count - 1 - i) as f32 * band, 0.0)
        } else {
            (0.0, i as f32 * band)
        };
        for mut item in page.items {
            match &mut item {
                DisplayItem::Glyph(g) => {
                    g.x += dx;
                    g.y += dy;
                }
                DisplayItem::Rect(r) => {
                    r.rect.x += dx;
                    r.rect.y += dy;
                }
                DisplayItem::Image(img) => {
                    img.rect.x += dx;
                    img.rect.y += dy;
                }
            }
            merged.items.push(item);
        }
        for mut link in page.links {
            link.rect.x += dx;
            link.rect.y += dy;
            merged.links.push(link);
        }
    }
    // Trim to content bounds plus margin. Vertical content is
    // anchored at the right of the huge strip, so shift it to
    // the left edge first.
    let bounds = merged.items.iter().fold(
        (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ),
        |(min_x, min_y, max_x, max_y), item| {
            let Rect {
                x,
                y,
                width: w,
                height: h,
            } = item.bounds();
            (
                min_x.min(x),
                min_y.min(y),
                max_x.max(x + w),
                max_y.max(y + h),
            )
        },
    );
    if bounds.0.is_finite() {
        if stacked {
            merged.width = settings.page_width;
            merged.height = bounds.3 + settings.margin;
        } else if vertical {
            let shift = settings.margin - bounds.0;
            for item in &mut merged.items {
                match item {
                    DisplayItem::Glyph(g) => g.x += shift,
                    DisplayItem::Rect(r) => r.rect.x += shift,
                    DisplayItem::Image(img) => img.rect.x += shift,
                }
            }
            for link in &mut merged.links {
                link.rect.x += shift;
            }
            merged.width = (bounds.2 - bounds.0) + settings.margin * 2.0;
            merged.height = settings.page_height;
        } else {
            merged.width = settings.page_width;
            merged.height = bounds.3 + settings.margin;
        }
    }
    // The bands are composed: order the whole page, not each band.
    merged.sort_by_paint_order();
    merged
}

/// The settings that were the default before the default became the size of
/// CSS pixels (a page of 1200 x 1600, a font size of 42 and a margin of 90).
/// A test that checks a position by its number in that page keeps them.
#[cfg(test)]
fn earlier_default_settings() -> LayoutSettings {
    LayoutSettings {
        page_width: 1200.0,
        page_height: 1600.0,
        margin: 90.0,
        font_size: 42.0,
        ..LayoutSettings::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book_with(xhtml: &str) -> Book {
        Book {
            title: String::new(),
            chapters: vec![Chapter {
                href: "OEBPS/chap1.xhtml".to_string(),
                xhtml: xhtml.to_string(),
                linear: true,
                ..Default::default()
            }],
            vertical: true,
            css: String::new(),
            css_files: Vec::new(),
            fonts: Default::default(),
            images: Default::default(),
            toc: Vec::new(),
            metadata: Default::default(),
            cover: None,
            fixed_layout: false,
            ..Default::default()
        }
    }

    #[test]
    fn woff_decodes_to_sfnt_with_valid_checksum() {
        use std::io::Write;
        // Build a minimal WOFF: head (54 bytes) + name table,
        // zlib-compressed.
        let head = vec![0u8; 54];
        let name = b"test-name-table".to_vec();
        let compress = |data: &[u8]| {
            let mut enc =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(data).unwrap();
            enc.finish().unwrap()
        };
        let tables: [(&[u8; 4], Vec<u8>); 2] = [(b"head", head), (b"name", name)];
        let mut woff = Vec::new();
        woff.extend_from_slice(b"wOFF");
        woff.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // flavor
        woff.extend_from_slice(&0u32.to_be_bytes()); // length (patched below)
        woff.extend_from_slice(&2u16.to_be_bytes()); // numTables
        woff.extend_from_slice(&0u16.to_be_bytes()); // reserved
        woff.extend_from_slice(&0u32.to_be_bytes()); // totalSfntSize
        woff.extend_from_slice(&[0u8; 24]); // version + meta/priv
        let dir_len = 44 + 2 * 20;
        let mut offset = dir_len;
        let mut blobs = Vec::new();
        for (tag, data) in &tables {
            let comp = compress(data);
            woff.extend_from_slice(*tag);
            woff.extend_from_slice(&(offset as u32).to_be_bytes());
            woff.extend_from_slice(&(comp.len() as u32).to_be_bytes());
            woff.extend_from_slice(&(data.len() as u32).to_be_bytes());
            woff.extend_from_slice(&sfnt_checksum(data).to_be_bytes());
            offset += comp.len();
            blobs.push(comp);
        }
        for blob in blobs {
            woff.extend_from_slice(&blob);
        }
        let total = woff.len() as u32;
        woff[8..12].copy_from_slice(&total.to_be_bytes());

        let sfnt = decode_woff(&woff).expect("woff decodes");
        assert_eq!(&sfnt[0..4], &0x0001_0000u32.to_be_bytes());
        assert_eq!(u16::from_be_bytes([sfnt[4], sfnt[5]]), 2);
        // Whole-font checksum including adjustment is the magic.
        assert_eq!(sfnt_checksum(&sfnt), 0xB1B0_AFBA);
        assert!(decode_woff(b"wOF2....").is_none());
        assert!(decode_woff2(b"wOF2....").is_none());
        assert!(decode_woff2(b"not a font").is_none());
        assert!(decode_woff(b"not a font").is_none());
    }

    #[test]
    fn search_ignores_ruby_readings_and_whitespace() {
        let book = book_with(
            "<html><body><p>彼は<ruby>漢字<rt>かんじ</rt></ruby>を書いた。             次の行 へ続く。</p></body></html>",
        );
        assert_eq!(
            search_book(&book, "かんじ", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            0
        );
        let hits = search_book(&book, "漢字", &SearchOptions::default()).unwrap_or_default();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].position.char_offset, CharOffset::new(2));
        // Query whitespace matches a whitespace run in the text.
        assert_eq!(
            search_book(&book, "行 へ", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            1
        );
        assert_eq!(
            search_book(&book, "  ", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            0
        );
    }

    #[test]
    fn fixed_layout_text_page_is_typeset() {
        let mut engine = Engine::new();
        let mut book = book_with("<html><body><p>固定の本文です。</p></body></html>");
        book.fixed_layout = true;
        book.fixed_layout_pages = vec![crate::book::FixedLayoutPage {
            spine_index: 0,
            chapter_index: Some(0),
            href: "OEBPS/chap1.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(800),
            image: None,
            page_spread: None,
        }];
        // Image-only path leaves it empty; typeset path fills it.
        let empty = fixed_layout_single_page(&book, 0, 1200.0, 1600.0).unwrap();
        assert!(empty.items.is_empty());
        let page = engine
            .fixed_layout_single_page_typeset(&book, 0, 1200.0, 1600.0, &LayoutSettings::default())
            .unwrap()
            .unwrap();
        let glyphs: Vec<_> = page
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        assert!(!glyphs.is_empty());
        assert!(glyphs
            .iter()
            .all(|g| g.x >= 0.0 && g.x < 1200.0 && g.y >= 0.0 && g.y < 1600.0));
    }

    #[test]
    fn per_side_margins_gutter_and_max_line_length() {
        let mut engine = Engine::new();
        let book = book_with("<html><body><p>海が見えた。山も見えた。</p></body></html>");
        let glyph_bounds = |pages: &[Page]| {
            let mut bounds = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for page in pages {
                for item in &page.items {
                    if let DisplayItem::Glyph(g) = item {
                        bounds.0 = bounds.0.min(g.x);
                        bounds.1 = bounds.1.min(g.y);
                        bounds.2 = bounds.2.max(g.x + g.cell_w);
                        bounds.3 = bounds.3.max(g.y + g.cell_h);
                    }
                }
            }
            bounds
        };
        // Horizontal, wide left margin: text starts further right.
        let settings = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            margin: 50.0,
            margin_left: Some(300.0),
            ..earlier_default_settings()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        assert_eq!(pages[0].width, settings.page_width);
        assert!(
            glyph_bounds(&pages).0 >= 299.0,
            "{:?}",
            glyph_bounds(&pages)
        );
        // Max line length centres the text block.
        let settings = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            margin: 50.0,
            max_line_length: Some(400.0),
            ..earlier_default_settings()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        let bounds = glyph_bounds(&pages);
        assert!(bounds.0 >= 399.0, "{bounds:?}");
        assert!(bounds.2 <= 801.0, "{bounds:?}");
        // Gutter on the right page adds to the left margin.
        let settings = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            margin: 50.0,
            gutter: 200.0,
            page_side: PageSide::Right,
            ..earlier_default_settings()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        assert!(
            glyph_bounds(&pages).0 >= 149.0,
            "{:?}",
            glyph_bounds(&pages)
        );
    }

    #[test]
    fn search_streams_and_stops_early() {
        let book = book_with("<html><body><p>海と海と海。</p></body></html>");
        let mut seen = Vec::new();
        let delivered = search_book_each(&book, "海", &SearchOptions::default(), &mut |hit| {
            seen.push(hit.position.char_offset);
            seen.len() < 2
        })
        .unwrap();
        assert_eq!(delivered, 2);
        assert_eq!(seen, vec![CharOffset::new(0), CharOffset::new(2)]);
        let opts = SearchOptions {
            max_hits: 1,
            ..Default::default()
        };
        assert_eq!(search_book(&book, "海", &opts).unwrap().len(), 1);
        let opts = SearchOptions {
            chapter_start: 1,
            ..Default::default()
        };
        assert_eq!(search_book(&book, "海", &opts).unwrap().len(), 0);
    }

    #[test]
    fn search_options_case_and_width() {
        let book = book_with(
            "<html><body><p>ＡＢＣとabcとｶﾞﾝﾊﾞﾙとガンバル。第3章と第12章。</p></body></html>",
        );
        // Default: case/width sensitive.
        assert_eq!(
            search_book(&book, "abc", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            1
        );
        assert_eq!(
            search_book(&book, "ABC", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            0
        );
        // Case-insensitive only: fullwidth still distinct.
        let opts = SearchOptions {
            case_sensitive: false,
            ..Default::default()
        };
        assert_eq!(search_book(&book, "ABC", &opts).unwrap().len(), 1);
        // Width normalization: both directions, kana dakuten.
        let opts = SearchOptions {
            normalize_width: true,
            ..Default::default()
        };
        assert_eq!(search_book(&book, "ABC", &opts).unwrap().len(), 1);
        assert_eq!(search_book(&book, "ガンバル", &opts).unwrap().len(), 2);
        assert_eq!(search_book(&book, "ｶﾞﾝﾊﾞﾙ", &opts).unwrap().len(), 2);
        // Both: fullwidth uppercase found by lowercase query.
        let opts = SearchOptions {
            case_sensitive: false,
            normalize_width: true,
            regex: false,
            ..Default::default()
        };
        let hits = search_book(&book, "abc", &opts).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].position.char_offset, CharOffset::new(0));
        assert_eq!(hits[0].char_len, 3);
    }

    #[cfg(feature = "regex")]
    #[test]
    fn search_options_regex() {
        let book = book_with(
            "<html><body><p>ＡＢＣとabcとｶﾞﾝﾊﾞﾙとガンバル。第3章と第12章。</p></body></html>",
        );
        // Regex.
        let opts = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let hits = search_book(&book, "第[0-9]+章", &opts).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].char_len, 4);
        // Invalid regex is an error, not a panic or empty result.
        assert!(matches!(
            search_book(&book, "(", &opts),
            Err(SearchError::InvalidRegex(_))
        ));
        // Empty regex matches are skipped.
        assert_eq!(search_book(&book, "x*", &opts).unwrap().len(), 0);
    }

    #[cfg(not(feature = "regex"))]
    #[test]
    fn a_regex_search_without_the_feature_is_refused() {
        let book = book_with(
            "<html><body><p>ＡＢＣとabcとｶﾞﾝﾊﾞﾙとガンバル。第3章と第12章。</p></body></html>",
        );
        let opts = SearchOptions {
            regex: true,
            ..Default::default()
        };
        match search_book(&book, "第[0-9]+章", &opts) {
            Err(SearchError::InvalidRegex(message)) => assert!(message.contains("`regex`")),
            other => panic!("expected the feature to be named, got {other:?}"),
        }
    }

    #[test]
    fn page_in_maps_into_chapter_pages() {
        let mk = |chapter_index, char_start, char_end| Page {
            width: 0.0,
            height: 0.0,
            items: Vec::new(),
            links: Vec::new(),
            chapter_index,
            char_start: CharOffset::new(char_start),
            char_end: CharOffset::new(char_end),
            vertical: true,
            background: None,
        };
        let pages = vec![mk(0, 0, 100), mk(0, 100, 200), mk(1, 0, 50)];
        assert_eq!(
            BookPosition::new(0, CharOffset::new(0)).page_in(&pages),
            Some(0)
        );
        assert_eq!(
            BookPosition::new(0, CharOffset::new(150)).page_in(&pages),
            Some(1)
        );
        assert_eq!(
            BookPosition::new(0, CharOffset::new(999)).page_in(&pages),
            Some(1)
        );
        assert_eq!(
            BookPosition::new(1, CharOffset::new(10)).page_in(&pages),
            Some(2)
        );
        assert_eq!(
            BookPosition::new(2, CharOffset::new(0)).page_in(&pages),
            None
        );
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    fn book(chapters: Vec<&str>, vertical: bool) -> Book {
        Book {
            title: String::new(),
            chapters: chapters
                .into_iter()
                .enumerate()
                .map(|(i, xhtml)| Chapter {
                    href: format!("OEBPS/chap{}.xhtml", i + 1),
                    xhtml: xhtml.to_string(),
                    linear: true,
                    spine_index: i,
                    ..Default::default()
                })
                .collect(),
            vertical,
            css: String::new(),
            css_files: Vec::new(),
            fonts: Default::default(),
            images: Default::default(),
            toc: Vec::new(),
            metadata: Default::default(),
            cover: None,
            fixed_layout: false,
            ..Default::default()
        }
    }

    fn glyphs(page: &Page) -> Vec<&GlyphPlacement> {
        page.items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect()
    }

    fn small_settings() -> LayoutSettings {
        LayoutSettings {
            page_width: 600.0,
            page_height: 800.0,
            margin: 50.0,
            font_size: 40.0,
            ..LayoutSettings::default()
        }
    }

    /// Every position of the book, from before the first chapter to past the
    /// last one, found through both routes: the pages themselves and the
    /// pagination cache made from them.
    fn assert_both_routes_agree(book: &Book, pages: &[Page], settings: &LayoutSettings) {
        let cache = crate::cache::PaginationCache::from_pages(book, settings, pages);
        let chapters = pages.iter().map(|p| p.chapter_index).max().unwrap_or(0) + 2;
        let longest = pages.iter().map(|p| p.char_end.get()).max().unwrap_or(0) + 3;
        for chapter in 0..chapters {
            for offset in 0..=longest {
                let position = BookPosition::new(chapter, CharOffset::new(offset));
                assert_eq!(
                    position.page_in(pages),
                    cache.page_for_position(position),
                    "chapter {chapter}, offset {offset}"
                );
            }
        }
    }

    #[test]
    fn the_pages_and_the_cache_find_the_same_page_for_every_position() {
        let settings = small_settings();
        let paragraphs: String = (0..40)
            .map(|i| {
                format!("<p>これは{i}番目の段落で、折り返しが起きるくらいの長さがあります。</p>")
            })
            .collect();
        let html = format!(
            "<html><body><h1>見出し</h1>{paragraphs}<img src=\"a.png\"/><p>画像の次の段落。</p></body></html>"
        );
        let mut book = Book::from_html(&html, "t").unwrap();
        let href = book.chapters[0].href.clone();
        let image_href = href
            .rsplit_once('/')
            .map_or("a.png".to_string(), |(dir, _)| format!("{dir}/a.png"));
        book.insert_image(image_href, dot_png());
        for vertical in [false, true] {
            let settings = LayoutSettings {
                writing_mode: Some(if vertical {
                    WritingMode::Vertical
                } else {
                    WritingMode::Horizontal
                }),
                ..settings.clone()
            };
            let pages = Engine::new().layout(&book, &settings).unwrap();
            assert!(pages.len() >= 3, "{} pages", pages.len());
            assert!(
                pages
                    .iter()
                    .any(|p| p.items.iter().any(|i| matches!(i, DisplayItem::Image(_)))),
                "the book has a picture"
            );
            assert_both_routes_agree(&book, &pages, &settings);
        }
    }

    #[test]
    fn the_pages_and_the_cache_agree_on_chapter_ends_empty_pages_and_gaps() {
        let settings = small_settings();
        let book = Book::from_html("<html><body><p>あ</p></body></html>", "t").unwrap();
        let page = |chapter_index: usize, start: usize, end: usize| {
            let mut page = Page::new(100.0, 100.0);
            page.chapter_index = chapter_index;
            page.char_start = CharOffset::new(start);
            page.char_end = CharOffset::new(end);
            page
        };
        // A page whose range is empty and that draws no text, as a picture or a
        // rule does.
        let pages = vec![
            // a chapter whose first page has no text
            page(0, 0, 0),
            page(0, 0, 10),
            // a page with no text between two pages, and a gap before the next
            page(0, 10, 10),
            page(0, 12, 20),
            // a page with no text where the chapter ends
            page(0, 20, 20),
            // a page with no text that no page with text starts after
            page(0, 20, 20),
            // a chapter that has only a page with no text
            page(1, 0, 0),
            // a chapter with one page
            page(2, 0, 5),
        ];
        assert_both_routes_agree(&book, &pages, &settings);
        let found =
            |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset)).page_in(&pages);
        // The page with text that starts at the same offset wins.
        assert_eq!(found(0, 0), Some(1));
        assert_eq!(found(0, 9), Some(1));
        // Where no page with text starts, the page with no text holds its own offset.
        assert_eq!(found(0, 10), Some(2));
        assert_eq!(found(0, 11), Some(3));
        assert_eq!(found(0, 20), Some(4));
        // Past the end of the chapter, the last page with text.
        assert_eq!(found(0, 999), Some(3));
        assert_eq!(found(1, 3), Some(6));
        assert_eq!(found(3, 0), None);
    }

    #[test]
    fn a_page_with_text_beats_a_page_without_one_that_starts_at_the_same_offset() {
        let settings = small_settings();
        let book = Book::from_html("<html><body><p>あ</p></body></html>", "t").unwrap();
        let blank = |start: usize| {
            let mut page = Page::new(100.0, 100.0);
            page.char_start = CharOffset::new(start);
            page.char_end = CharOffset::new(start);
            page
        };
        let text = |start: usize, end: usize| {
            let mut page = blank(start);
            page.char_end = CharOffset::new(end);
            page
        };
        // Pages with no text, one after another, and a page with text at the
        // same offset after them.
        let pages = vec![text(0, 4), blank(4), blank(4), text(4, 9), blank(9)];
        assert_both_routes_agree(&book, &pages, &settings);
        let found = |offset| BookPosition::new(0, CharOffset::new(offset)).page_in(&pages);
        assert_eq!(found(4), Some(3));
        assert_eq!(found(3), Some(0));
        assert_eq!(found(9), Some(4));
        // A page with text that has an empty range (a hyphen alone, say) still
        // counts as one that has text.
        let mut hyphen = blank(4);
        hyphen.items.push(DisplayItem::Glyph(
            Engine::new()
                .layout(&book, &settings)
                .unwrap()
                .iter()
                .find_map(|p| {
                    p.items.iter().find_map(|i| match i {
                        DisplayItem::Glyph(g) => Some(g.clone()),
                        _ => None,
                    })
                })
                .unwrap(),
        ));
        assert!(hyphen.has_text());
        assert!(!blank(4).has_text());
        let pages = vec![blank(4), hyphen];
        assert_both_routes_agree(&book, &pages, &settings);
        assert_eq!(found_in(&pages, 4), Some(1));
    }

    fn found_in(pages: &[Page], offset: usize) -> Option<usize> {
        BookPosition::new(0, CharOffset::new(offset)).page_in(pages)
    }

    #[test]
    fn a_page_of_a_picture_sits_at_the_picture_and_the_position_finds_the_text() {
        let settings = small_settings();
        let paragraphs: String = (0..12)
            .map(|i| {
                format!("<p>これは{i}番目の段落で、ページをまたぐくらいの長さがあります。</p>")
            })
            .collect();
        let picture = "<img src=\"a.png\" style=\"width:500px;height:700px\"/>";
        let html = format!(
            "<html><body>{picture}{paragraphs}{picture}<p>画像の次の段落。</p>{picture}</body></html>"
        );
        let mut book = Book::from_html(&html, "t").unwrap();
        let href = book.chapters[0].href.clone();
        let image_href = href
            .rsplit_once('/')
            .map_or("a.png".to_string(), |(dir, _)| format!("{dir}/a.png"));
        book.insert_image(image_href, dot_png());
        for vertical in [false, true] {
            let settings = LayoutSettings {
                writing_mode: Some(if vertical {
                    WritingMode::Vertical
                } else {
                    WritingMode::Horizontal
                }),
                ..settings.clone()
            };
            let pages = Engine::new().layout(&book, &settings).unwrap();
            assert_both_routes_agree(&book, &pages, &settings);
            let pictures: Vec<usize> = (0..pages.len()).filter(|&i| !pages[i].has_text()).collect();
            assert_eq!(pictures.len(), 3, "{vertical}: {pictures:?}");
            // The chapter's range never goes backwards, and a page with no text
            // has an empty one.
            for window in pages.windows(2) {
                assert!(window[0].char_start <= window[1].char_start);
                assert!(window[0].char_end <= window[1].char_end);
            }
            for &i in &pictures {
                assert_eq!(pages[i].char_start, pages[i].char_end, "page {i}");
            }
            // The first page is a picture at the start of the chapter.
            assert_eq!(pictures[0], 0);
            assert_eq!(pages[0].char_start, CharOffset::new(0));
            // The picture after the paragraphs sits between the end of the text
            // before it and the start of the text after it (the break between
            // blocks is a character of its own, so the ends need not be equal).
            let after_text = pictures[1];
            assert!(pages[after_text].char_start >= pages[after_text - 1].char_end);
            assert!(pages[after_text].char_start <= pages[after_text + 1].char_start);
            // The last picture sits at the end of the chapter's text.
            let last = pictures[2];
            assert_eq!(last, pages.len() - 1);
            assert!(pages[last].char_start >= pages[last - 1].char_end);
            // Asking for a position finds the page with text, whichever of the
            // two starts there, and the pages with text come back from their own start.
            for (i, page) in pages.iter().enumerate() {
                let position = BookPosition::at_page(&pages, i).unwrap();
                let found = position.page_in(&pages).unwrap();
                if page.has_text() {
                    assert_eq!(found, i, "page {i}");
                } else if i + 1 < pages.len() && pages[i + 1].char_start == page.char_start {
                    assert_eq!(found, i + 1, "page {i}");
                    assert!(pages[found].has_text());
                } else {
                    // No page with text starts at the picture, so the picture
                    // holds its own offset.
                    assert_eq!(found, i, "page {i}");
                }
            }
        }
    }

    fn rects(page: &Page) -> Vec<RectPlacement> {
        page.items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn hr_is_drawn_as_a_rule_across_the_line_in_horizontal_text() {
        let mut engine = Engine::new();
        let html = "<html><body><p>前の段落</p><hr/><p>後の段落</p></body></html>";
        let book = book(vec![html], false);
        let settings = small_settings();
        let pages = engine.layout(&book, &settings).unwrap();
        let text: String = glyphs(&pages[0]).iter().map(|g| g.ch).collect();
        assert_eq!(text, "前の段落後の段落");
        let rules = rects(&pages[0]);
        assert_eq!(rules.len(), 1, "{rules:?}");
        let rule = &rules[0];
        assert_eq!(rule.rect.height, 1.0);
        assert_eq!(rule.rect.x, settings.margin);
        assert_eq!(rule.rect.width, settings.page_width - 2.0 * settings.margin);
        let before = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '前')
            .unwrap();
        let after = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '後')
            .unwrap();
        assert!(before.y < rule.rect.y && rule.rect.y < after.y, "{rule:?}");
    }

    #[test]
    fn hr_is_drawn_as_a_vertical_rule_in_vertical_text() {
        let mut engine = Engine::new();
        let html = "<html><body><p>前の段落</p><hr/><p>後の段落</p></body></html>";
        let book = book(vec![html], true);
        let settings = small_settings();
        let pages = engine.layout(&book, &settings).unwrap();
        let text: String = glyphs(&pages[0]).iter().map(|g| g.ch).collect();
        assert_eq!(text, "前の段落後の段落");
        let rules = rects(&pages[0]);
        assert_eq!(rules.len(), 1, "{rules:?}");
        let rule = &rules[0];
        assert_eq!(rule.rect.width, 1.0);
        assert_eq!(rule.rect.y, settings.margin);
        assert_eq!(
            rule.rect.height,
            settings.page_height - 2.0 * settings.margin
        );
        let before = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '前')
            .unwrap();
        let after = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '後')
            .unwrap();
        assert!(before.x > rule.rect.x && rule.rect.x > after.x, "{rule:?}");
    }

    #[test]
    fn hr_adds_no_character_to_text_positions_search_or_page_ranges() {
        for vertical in [false, true] {
            let html = "<html><body><p>前の段落</p><hr/><hr/><p>後の段落</p></body></html>";
            let book = book(vec![html], vertical);
            // 区切りの改行 1 つだけが段落の間に入り、罫線は文字を足さない。
            assert_eq!(
                html::chapter_plain_text(&book.chapters[0]),
                "前の段落\n後の段落"
            );
            let pages = Engine::new().layout(&book, &small_settings()).unwrap();
            let after = glyphs(&pages[0])
                .into_iter()
                .find(|g| g.ch == '後')
                .unwrap();
            assert_eq!(after.char_offset, 5, "vertical={vertical}");
            let hits = search_book(&book, "後の", &SearchOptions::default()).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].position.char_offset, CharOffset::new(5));
            assert_eq!(
                hits[0].position.page_in(&pages),
                Some(0),
                "vertical={vertical}"
            );
            // 罫線は 2 本。ページの範囲は字から決まり、罫線は広げない。
            assert_eq!(rects(&pages[0]).len(), 2, "vertical={vertical}");
            assert_eq!(
                (pages[0].char_start, pages[0].char_end),
                (CharOffset::new(0), CharOffset::new(9))
            );
        }
    }

    #[test]
    fn a_page_that_starts_with_an_hr_starts_at_the_next_character() {
        let html =
            "<html><body><p>前</p><hr style=\"page-break-before:always\"/><p>後</p></body></html>";
        let book = book(vec![html], false);
        let pages = Engine::new().layout(&book, &small_settings()).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(
            (pages[0].char_start, pages[0].char_end),
            (CharOffset::new(0), CharOffset::new(1))
        );
        assert_eq!(rects(&pages[0]).len(), 0);
        // 2 ページ目は罫線から始まり、字は「後」だけ（区切りの改行の次）。
        assert_eq!(rects(&pages[1]).len(), 1);
        assert_eq!(
            (pages[1].char_start, pages[1].char_end),
            (CharOffset::new(2), CharOffset::new(3))
        );
        assert_eq!(
            BookPosition::new(0, CharOffset::new(2)).page_in(&pages),
            Some(1)
        );
    }

    #[test]
    fn a_page_with_only_an_hr_has_no_characters() {
        let html = "<html><body><p>前</p><hr style=\"page-break-before:always;page-break-after:always\"/><p>後</p></body></html>";
        let book = book(vec![html], false);
        let pages = Engine::new().layout(&book, &small_settings()).unwrap();
        assert_eq!(pages.len(), 3);
        assert_eq!(rects(&pages[1]).len(), 1);
        assert!(glyphs(&pages[1]).is_empty());
        assert_eq!(pages[1].char_start, pages[1].char_end);
        // 字を探す位置は、罫線だけのページを飛ばして字のあるページに着く。
        assert_eq!(
            BookPosition::new(0, CharOffset::new(2)).page_in(&pages),
            Some(2)
        );
        assert_eq!(
            (pages[2].char_start, pages[2].char_end),
            (CharOffset::new(2), CharOffset::new(3))
        );
    }

    #[test]
    fn an_hr_inside_a_paragraph_does_not_split_the_text() {
        let html = "<html><body><p>前の<hr/>後</p></body></html>";
        let book = book(vec![html], false);
        assert_eq!(html::chapter_plain_text(&book.chapters[0]), "前の後");
        let pages = Engine::new().layout(&book, &small_settings()).unwrap();
        assert_eq!(rects(&pages[0]).len(), 1);
        let after = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '後')
            .unwrap();
        assert_eq!(after.char_offset, 2);
    }

    #[test]
    fn hr_follows_the_book_css() {
        let settings = small_settings();
        let layout = |css: &str, hr: &str, settings: &LayoutSettings| {
            let html = format!(
                "<html><head><style>{css}</style></head><body><p>前</p>{hr}<p>後</p></body></html>"
            );
            let mut b = book(vec![html.as_str()], false);
            b.css = css.to_string();
            let pages = Engine::new().layout(&b, settings).unwrap();
            rects(&pages[0])
        };
        // 何も指定しないときは、本文の色の細い線。
        let plain = layout("", "<hr/>", &settings);
        assert_eq!((plain.len(), plain[0].rect.height), (1, 1.0));
        assert_eq!(plain[0].color, Color::rgba(0, 0, 0, 255));
        // 太さと色は、本の CSS の罫線に従う。
        let styled = layout(
            "hr{border:0;border-bottom:3px solid #336699}",
            "<hr/>",
            &settings,
        );
        assert_eq!((styled.len(), styled[0].rect.height), (1, 3.0));
        assert_eq!(styled[0].color, Color::rgba(0x33, 0x66, 0x99, 255));
        // 罫線の色が無ければ、本文の色（`color`）を使う。
        let colored = layout("hr{color:#cc0000}", "<hr/>", &settings);
        assert_eq!(colored[0].color, Color::rgba(0xcc, 0, 0, 255));
        // `border: 0` に高さと背景色を足した形は、その高さと色の線になる。
        let bg = layout(
            "hr{border:0;height:2px;background-color:#00aa00}",
            "<hr/>",
            &settings,
        );
        assert_eq!(
            (bg.len(), bg[0].rect.height, bg[0].color),
            (1, 2.0, Color::rgba(0, 0xaa, 0, 255))
        );
        // 幅を決めると、その長さで中央に置く。
        let narrow = layout("hr{width:100px}", "<hr/>", &settings);
        assert_eq!(narrow[0].rect.width, 100.0);
        assert_eq!(
            narrow[0].rect.x,
            settings.margin + (settings.page_width - 2.0 * settings.margin - 100.0) / 2.0
        );
        // 描かないもの。
        for (css, hr) in [
            ("", "<hr hidden=\"hidden\"/>"),
            ("hr{display:none}", "<hr/>"),
            ("hr{border:none}", "<hr/>"),
            ("hr{border:0}", "<hr/>"),
            ("hr{border:0;height:2px}", "<hr/>"),
        ] {
            assert!(layout(css, hr, &settings).is_empty(), "{css} {hr}");
        }
        // 読み手の色が本の色に勝つときは、罫線もその色になる。
        let theme = LayoutSettings {
            text_color: Some(Color::rgba(10, 20, 30, 255)),
            override_css_color: true,
            ..settings.clone()
        };
        let themed = layout("hr{border:0;border-top:3px solid #336699}", "<hr/>", &theme);
        assert_eq!(themed[0].color, Color::rgba(10, 20, 30, 255));
        let themed_bg = layout(
            "hr{border:0;height:2px;background:#00aa00}",
            "<hr/>",
            &theme,
        );
        assert_eq!(themed_bg[0].color, Color::rgba(10, 20, 30, 255));
    }

    #[test]
    fn hr_in_vertical_text_is_a_vertical_rule_that_follows_the_css() {
        let settings = small_settings();
        let html = "<html><body><p>前</p><hr/><p>後</p></body></html>";
        let mut b = book(vec![html], true);
        b.css = "hr{border:0;border-left:4px solid #336699;height:200px}".to_string();
        let pages = Engine::new().layout(&b, &settings).unwrap();
        let rules = rects(&pages[0]);
        assert_eq!(rules.len(), 1);
        assert_eq!((rules[0].rect.width, rules[0].rect.height), (4.0, 200.0));
        assert_eq!(rules[0].color, Color::rgba(0x33, 0x66, 0x99, 255));
    }

    /// 1 x 1 の透明な PNG（自前のバイト列）。大きさは CSS で決める。
    fn dot_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ]
    }

    fn images(page: &Page) -> Vec<&ImagePlacement> {
        page.items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Image(im) => Some(im),
                _ => None,
            })
            .collect()
    }

    fn laid_out_with_image(body: &str, css: &str, vertical: bool) -> Vec<Page> {
        let html = format!("<html><body>{body}</body></html>");
        let mut b = book(vec![html.as_str()], vertical);
        b.css = css.to_string();
        b.insert_image("OEBPS/img/a.png".to_string(), dot_png());
        Engine::new().layout(&b, &small_settings()).unwrap()
    }

    /// 矩形の色（描く順を見るための目印）。
    fn rect_index(page: &Page, color: Color) -> usize {
        page.items
            .iter()
            .position(|i| matches!(i, DisplayItem::Rect(r) if r.color == color))
            .unwrap_or_else(|| panic!("{color:?} の矩形がある"))
    }

    #[test]
    fn items_come_out_in_painting_order() {
        let (red, blue, green) = (
            Color::rgba(255, 0, 0, 255),
            Color::rgba(0, 0, 255, 255),
            Color::rgba(0, 255, 0, 255),
        );
        let pages = laid_out_with_image(
            "<p class=\"r\">赤</p><p class=\"b\">青</p><p class=\"g\">緑</p><p class=\"g2\">緑 2</p>",
            ".r{position:relative;z-index:2;background:#f00}.b{position:relative;z-index:1;background:#00f}.g{background:#0f0}.g2{background:#0f0;position:relative;z-index:1}",
            false,
        );
        // 文書の順は 赤（2）・青（1）・緑（0）。描く順は値の小さい順で、同じ値は文書の順。
        let page = &pages[0];
        assert!(rect_index(page, green) < rect_index(page, blue));
        assert!(rect_index(page, blue) < rect_index(page, red));
        let rects: Vec<Color> = page
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.color),
                _ => None,
            })
            .collect();
        // 青（1）と 2 つ目の緑（1）は同じ値なので、文書の順（青が先）のまま。
        assert_eq!(rects, vec![green, blue, green, red]);
    }

    #[test]
    fn a_scrolled_page_orders_items_across_bands() {
        // 帯をつなげた後に全体で並べる。1 枚目の帯の赤（5）は、後の帯の青（0）より後に描く。
        let filler = "<p>行です。</p>".repeat(40);
        let html = format!(
            "<html><body><p style=\"position:relative;z-index:5;background:#f00\">赤</p>{filler}<p style=\"position:relative;background:#00f\">青</p></body></html>"
        );
        let book = book(vec![html.as_str()], false);
        let mut settings = small_settings();
        settings.page_height = 200.0;
        let mut engine = Engine::new();
        assert!(engine.layout(&book, &settings).unwrap().len() >= 2);
        for mode in [ScrollMode::Stacked, ScrollMode::Flow] {
            let page = engine
                .layout_chapter_scroll(&book, 0, &settings, mode)
                .unwrap();
            let (red, blue) = (
                rect_index(&page, Color::rgba(255, 0, 0, 255)),
                rect_index(&page, Color::rgba(0, 0, 255, 255)),
            );
            assert!(blue < red, "{mode:?}: 青 {blue}、赤 {red}");
        }
    }

    #[test]
    fn a_fixed_layout_spread_orders_images_and_typeset_text_together() {
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><div style=\"position:relative;z-index:-1;background:#00f\">うしろ</div><p>本文</p></body></html>"],
            false,
        );
        book.fixed_layout = true;
        book.insert_image("OEBPS/img/a.png".to_string(), dot_png());
        let page_of = |chapter_index, image| crate::book::FixedLayoutPage {
            spine_index: 0,
            chapter_index,
            href: "OEBPS/chap1.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(800),
            image,
            page_spread: None,
        };
        book.fixed_layout_pages = vec![
            // 画像のページ（z は 0）が先、文字のページ（-1 の箱）が後に組まれる。
            page_of(
                None,
                Some(crate::book::FixedLayoutImage {
                    href: "OEBPS/img/a.png".to_string(),
                    media_type: "image/png".to_string(),
                    width: Some(1),
                    height: Some(1),
                }),
            ),
            page_of(Some(0), None),
        ];
        let spreads = crate::fixed_layout::fixed_layout_spreads(&book, 1200.0, 800.0, false);
        let page = engine
            .fixed_layout_spread_page_typeset(
                &book,
                &spreads[0],
                1200.0,
                800.0,
                &LayoutSettings::default(),
            )
            .unwrap();
        let image = page
            .items
            .iter()
            .position(|i| matches!(i, DisplayItem::Image(_)))
            .expect("画像がある");
        let back = rect_index(&page, Color::rgba(0, 0, 255, 255));
        assert!(back < image, "うしろの箱 {back}、画像 {image}");
    }

    #[test]
    fn a_small_image_in_a_paragraph_sits_in_the_line_in_horizontal_text() {
        let css = ".i{width:1em;height:1em;vertical-align:text-bottom}";
        let pages = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\" alt=\"印\"/>後</p>",
            css,
            false,
        );
        assert_eq!(pages.len(), 1);
        let gs = glyphs(&pages[0]);
        let (before, after) = (gs[0], gs[1]);
        assert_eq!((before.ch, after.ch), ('前', '後'));
        // 画像は行の中の字と字の間にあり、同じ行に残る。
        let im = images(&pages[0]);
        assert_eq!(im.len(), 1);
        assert!(
            before.x + before.cell_w <= im[0].rect.x + 0.01
                && im[0].rect.x + im[0].rect.width <= after.x + 0.01
        );
        assert_eq!(before.y, after.y);
        // 下の端は字の基線に載り、大きさは CSS の 1em。
        assert_eq!((im[0].rect.width, im[0].rect.height), (40.0, 40.0));
        assert!(
            (im[0].rect.y + im[0].rect.height - (before.y + before.font_size)).abs() < 0.01,
            "{:?}",
            im[0].rect.y
        );
        // 画像は字の位置を取らず、zoom 用の元の画像と alt を持つ。
        assert_eq!((before.char_offset, after.char_offset), (0, 1));
        let meta = im[0].meta.as_deref().expect("meta");
        assert_eq!(meta.href.as_deref(), Some("OEBPS/img/a.png"));
        assert_eq!(meta.alt, "印");
    }

    #[test]
    fn a_small_image_in_a_paragraph_sits_in_the_column_in_vertical_text() {
        let css = ".i{width:1em;height:1em;vertical-align:text-bottom}";
        let pages = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\" alt=\"印\"/>後</p>",
            css,
            true,
        );
        assert_eq!(pages.len(), 1);
        let gs = glyphs(&pages[0]);
        let (before, after) = (gs[0], gs[1]);
        let im = images(&pages[0]);
        assert_eq!(im.len(), 1);
        // 同じ列で、「前」の下、「後」の上。字と同じ中心に立てて置く。
        assert_eq!(before.x, after.x);
        assert!(
            before.y + before.cell_h <= im[0].rect.y + 0.01
                && im[0].rect.y + im[0].rect.height <= after.y + 0.01
        );
        assert!(
            (im[0].rect.x + im[0].rect.width / 2.0 - (before.x + before.cell_w / 2.0)).abs() < 0.01
        );
        assert_eq!((before.char_offset, after.char_offset), (0, 1));
    }

    #[test]
    fn an_image_that_does_not_fit_a_line_or_has_no_text_keeps_its_own_block() {
        // 行より高い画像は、段落の中でも別の行に置く。
        let tall = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\"/>後</p>",
            ".i{width:300px;height:300px}",
            false,
        );
        let gs = glyphs(&tall[0]);
        let im = images(&tall[0]);
        assert_eq!(im.len(), 1);
        assert!(
            gs[0].y + gs[0].cell_h <= im[0].rect.y + 0.01,
            "前の下に画像"
        );
        assert!(
            im[0].rect.y + im[0].rect.height <= gs[1].y + 0.01,
            "画像の下に後"
        );
        // 文字の無い段落の画像は、1em でも別の行のまま（大きさは CSS のまま、余白の左端に置く）。
        let alone = laid_out_with_image(
            "<p><img class=\"i\" src=\"img/a.png\"/></p>",
            ".i{width:1em;height:1em}",
            false,
        );
        let im = images(&alone[0]);
        assert_eq!(im.len(), 1);
        assert_eq!(im[0].rect.x, small_settings().margin);
        // 回り込む画像は、文字があっても別のまま。
        let floated = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\"/>後</p>",
            ".i{width:1em;height:1em;float:right}",
            false,
        );
        let im = images(&floated[0]);
        assert_eq!(im.len(), 1);
        assert!(
            im[0].rect.x + im[0].rect.width
                > small_settings().page_width - small_settings().margin - 1.0
        );
    }

    #[test]
    fn a_one_em_image_does_not_make_its_line_taller() {
        let css = ".i{width:1em;height:1em;vertical-align:text-bottom}";
        let with_image = laid_out_with_image(
            "<p>一行目の本文<img class=\"i\" src=\"img/a.png\"/>の続き</p><p>次</p>",
            css,
            false,
        );
        let with_text = laid_out_with_image("<p>一行目の本文印の続き</p><p>次</p>", css, false);
        let next = |pages: &[Page]| {
            glyphs(&pages[0])
                .into_iter()
                .find(|g| g.ch == '次')
                .unwrap()
                .y
        };
        assert_eq!(next(&with_image), next(&with_text));
        // 縦組みでも、次の段落の列の位置は変わらない。
        let with_image = laid_out_with_image(
            "<p>一行目の本文<img class=\"i\" src=\"img/a.png\"/>の続き</p><p>次</p>",
            css,
            true,
        );
        let with_text = laid_out_with_image("<p>一行目の本文印の続き</p><p>次</p>", css, true);
        let next_x = |pages: &[Page]| {
            glyphs(&pages[0])
                .into_iter()
                .find(|g| g.ch == '次')
                .unwrap()
                .x
        };
        assert_eq!(next_x(&with_image), next_x(&with_text));
    }

    #[test]
    fn an_image_in_a_link_keeps_its_alt_in_the_accessibility_tree() {
        let html = "<html><body><p>前<a href=\"x.xhtml\"><img src=\"img/a.png\" alt=\"押す\" style=\"width:1em;height:1em\"/></a>後</p></body></html>";
        let mut b = book(vec![html], false);
        b.insert_image("OEBPS/img/a.png".to_string(), dot_png());
        let nodes = assist::accessibility_tree(&b, 0);
        assert!(nodes
            .iter()
            .any(|n| n.role == assist::A11yRole::Image && n.text == "押す"));
        let pages = Engine::new().layout(&b, &small_settings()).unwrap();
        let im = images(&pages[0]);
        assert_eq!(im.len(), 1);
        assert_eq!(im[0].meta.as_deref().map(|m| m.alt.as_str()), Some("押す"));
    }

    /// 横組みの 1 段落を組み、字（空白を除く）ごとの基線の高さを、
    /// 字と大きさと一緒に返す。基線の高さは `y + font_size` で、字の大きさによらない。
    fn horizontal_baselines(html_body: &str) -> Vec<(char, f32, f32)> {
        let mut engine = Engine::new();
        let html = format!("<html><body>{html_body}</body></html>");
        let book = book(vec![html.as_str()], false);
        let settings = LayoutSettings {
            page_width: 800.0,
            page_height: 600.0,
            margin: 20.0,
            font_size: 24.0,
            ..LayoutSettings::default()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        assert_eq!(pages.len(), 1, "text must fit on one page");
        glyphs(&pages[0])
            .into_iter()
            .filter(|g| g.ch != ' ')
            .map(|g| (g.ch, g.y + g.font_size, g.font_size))
            .collect()
    }

    /// `<sup>` / `<sub>` の中の字がすべて、まわりの字から `shift`（字の大きさの比）だけ
    /// 上（正）か下（負）にずれ、まわりの字は動かないことを確かめる。
    fn assert_baseline_shift(outside: &str, inside: &str, tag: &str, shift: f32) {
        let body = format!("<p>ab<{tag}>{inside}</{tag}>cd</p>");
        let got = horizontal_baselines(&body);
        let reference = got
            .iter()
            .find(|(c, ..)| *c == 'a')
            .map(|g| g.1)
            .expect("outside letter");
        let mut n_inside = 0;
        for (ch, base, size) in &got {
            if outside.contains(*ch) {
                assert!(
                    (base - reference).abs() < 0.01,
                    "{body}: {ch:?} outside <{tag}> moved: {base} vs {reference}"
                );
            } else {
                n_inside += 1;
                let expected = reference - shift * size;
                assert!(
                    (base - expected).abs() < 0.01,
                    "{body}: {ch:?} in <{tag}> baseline {base}, expected {expected} (shift {shift})"
                );
            }
        }
        assert_eq!(n_inside, inside.chars().count(), "{body}: {got:?}");
    }

    #[test]
    fn superscript_and_subscript_shift_ascii_words() {
        assert_baseline_shift("abcd", "2", "sup", 0.35);
        assert_baseline_shift("abcd", "xyz", "sup", 0.35);
        assert_baseline_shift("abcd", "2", "sub", -0.2);
        assert_baseline_shift("abcd", "xyz", "sub", -0.2);
    }

    #[test]
    fn superscript_and_subscript_shift_accented_cyrillic_and_greek_words() {
        assert_baseline_shift("abcd", "\u{e9}", "sup", 0.35);
        assert_baseline_shift("abcd", "t\u{ea}te", "sup", 0.35);
        assert_baseline_shift("abcd", "\u{43f}\u{440}\u{438}\u{432}", "sup", 0.35);
        assert_baseline_shift("abcd", "\u{3b1}\u{3b2}", "sub", -0.2);
    }

    #[test]
    fn superscript_keeps_the_word_with_quotes_around_it_together() {
        assert_baseline_shift("abcd", "\u{201c}x\u{201d}", "sup", 0.35);
    }

    /// 1 つの段落を組み、行（縦書きは列）ごとの字を、行の中の並びで返す。
    /// 1 ページに収まるよう、行の長さだけを `line_len` にして、もう一方は十分に大きくする。
    fn paragraph_lines(text: &str, line_len: f32, vertical: bool) -> Vec<Vec<(char, u32)>> {
        let mut engine = Engine::new();
        let html = format!(
            r#"<html><body><p style="text-indent: 0; text-align: left; hyphens: none">{text}</p></body></html>"#
        );
        let book = book(vec![html.as_str()], vertical);
        let margin = 20.0;
        let settings = if vertical {
            LayoutSettings {
                page_width: 6000.0,
                page_height: line_len + margin * 2.0,
                margin,
                font_size: 24.0,
                ..LayoutSettings::default()
            }
        } else {
            LayoutSettings {
                page_width: line_len + margin * 2.0,
                page_height: 6000.0,
                margin,
                font_size: 24.0,
                ..LayoutSettings::default()
            }
        };
        let pages = engine.layout(&book, &settings).unwrap();
        assert_eq!(pages.len(), 1, "text must fit on one page");
        let mut lines: std::collections::BTreeMap<i32, Vec<(f32, char, u32)>> =
            std::collections::BTreeMap::new();
        for g in glyphs(&pages[0]) {
            let (across, along) = if vertical { (g.x, g.y) } else { (g.y, g.x) };
            lines
                .entry(across.round() as i32)
                .or_default()
                .push((along, g.ch, g.char_offset));
        }
        // 横書きは上から下、縦書きは右から左へ読む。
        let mut ordered: Vec<Vec<(f32, char, u32)>> = lines.into_values().collect();
        if vertical {
            ordered.reverse();
        }
        ordered
            .into_iter()
            .map(|mut v| {
                v.sort_by(|a, b| a.0.total_cmp(&b.0));
                v.into_iter().map(|(_, c, o)| (c, o)).collect()
            })
            .collect()
    }

    /// 行の先頭の字の、1 つ前の字（段落の中での並びで）。段落の先頭の行は `None`。
    fn char_before_line(text: &str, line: &[(char, u32)]) -> Option<char> {
        let first = line.iter().find(|(c, _)| *c != ' ')?;
        let at = usize::try_from(first.1).ok()?.checked_sub(1)?;
        text.chars().nth(at)
    }

    /// 行の長さを変えながら組み、行が切れるのは空白のところだけであることを確かめる。
    /// 字の幅（システムのフォントの有無）に頼らず、行の先頭の 1 つ前の字が空白かだけを見る。
    fn assert_breaks_only_at_spaces(text: &str) {
        let mut broke = 0;
        for len in (120..=640).step_by(8) {
            let lines = paragraph_lines(text, len as f32, false);
            for line in lines.iter().skip(1) {
                let before = char_before_line(text, line);
                assert_eq!(
                    before,
                    Some(' '),
                    "width {len}: a line starts mid-word at {:?} in {text:?}",
                    line.iter().map(|(c, _)| *c).collect::<String>()
                );
                broke += 1;
            }
        }
        assert!(
            broke > 20,
            "the widths must make lines break ({broke} breaks)"
        );
    }

    #[test]
    fn latin_words_with_accents_are_not_split() {
        // ドイツ語・フランス語・ポーランド語の字（アクセント付きのラテン文字）。
        assert_breaks_only_at_spaces(
            "Mädchen Mädchen Müßiggänger Übergrößenträger Schönheitsköniginnen Mädchen Mädchen",
        );
        assert_breaks_only_at_spaces(
            "café déjà vu où français garçon naïveté Être forêt café déjà vu où français",
        );
        assert_breaks_only_at_spaces("Łódź zażółć gęślą jaźń Łódź zażółć gęślą jaźń Łódź zażółć");
        // 結合文字で書いたもの（a + U+0308 など）も、基底の字から切り離さない。
        assert_breaks_only_at_spaces(
            "Ma\u{308}dchen Ma\u{308}dchen cafe\u{301} de\u{301}ja\u{300} Ma\u{308}dchen cafe\u{301} de\u{301}ja\u{300}",
        );
    }

    #[test]
    fn cyrillic_and_greek_words_are_not_split() {
        assert_breaks_only_at_spaces(
            "Привет мир привет мир Здравствуйте, товарищи! Привет мир привет мир",
        );
        assert_breaks_only_at_spaces(
            "Καλημέρα κόσμε ελληνικά γράμματα Καλημέρα κόσμε ελληνικά γράμματα",
        );
    }

    #[test]
    fn apostrophes_and_quotation_marks_stay_with_their_word() {
        assert_breaks_only_at_spaces(
            "I don\u{2019}t know, don\u{2019}t ask; don\u{2019}t tell, don\u{2019}t go, don\u{2019}t stay, they\u{2019}re here",
        );
        // 『不思議の国のアリス』の 1 段落目。
        assert_breaks_only_at_spaces(
            "Alice was beginning to get very tired of sitting by her sister on the bank, \
             and of having nothing to do: once or twice she had peeped into the book her \
             sister was reading, but it had no pictures or conversations in it, \u{201c}and \
             what is the use of a book,\u{201d} thought Alice \u{201c}without pictures or \
             conversations?\u{201d}",
        );
        // ドイツ語の „…“ と »…«、フランス語の « … »、スウェーデン語の ”…”。
        assert_breaks_only_at_spaces(
            "Er sagte \u{201e}Hallo\u{201c} und sie sagte \u{201e}Guten Tag\u{201c} und er \u{bb}Ja\u{ab} sagte",
        );
        assert_breaks_only_at_spaces(
            "Il dit \u{ab}\u{a0}bonjour\u{a0}\u{bb} et elle dit \u{ab} merci \u{bb} puis il partit",
        );
        assert_breaks_only_at_spaces(
            "Hon sa \u{201d}hej\u{201d} och han sa \u{201d}tack\u{201d} medan \u{2019}tis noon",
        );
    }

    #[test]
    fn curly_quotes_around_a_word_keep_its_hyphenation_points() {
        // 引用符で囲んだ語も、囲まない語と同じところでハイフンを入れて切れる。
        let hyphenated = |text: &str| {
            let mut count = 0;
            for len in (100..=300).step_by(4) {
                let mut engine = Engine::new();
                let html = format!(
                    r#"<html><body><p style="text-indent: 0; text-align: left">{text}</p></body></html>"#
                );
                let book = book(vec![html.as_str()], false);
                let settings = LayoutSettings {
                    page_width: len as f32 + 40.0,
                    page_height: 6000.0,
                    margin: 20.0,
                    font_size: 24.0,
                    ..LayoutSettings::default()
                };
                let pages = engine.layout(&book, &settings).unwrap();
                count += glyphs(&pages[0])
                    .iter()
                    .filter(|g| g.annotation && g.ch == '-')
                    .count();
            }
            count
        };
        let plain = hyphenated("so the internationalization of everything went on");
        let quoted =
            hyphenated("so the \u{201c}internationalization\u{201d} of everything went on");
        assert!(plain > 0, "the plain word must hyphenate ({plain})");
        assert!(quoted > 0, "the quoted word must hyphenate ({quoted})");
    }

    /// 行（縦書きは列）の先頭の字と末尾の字（空白を除く）を、行の長さごとに集めて調べる。
    fn assert_quotes_follow_kinsoku(text: &str, vertical: bool) {
        const CLOSING: [char; 4] = ['\u{2019}', '\u{201d}', '\u{bb}', '\u{203a}'];
        const OPENING: [char; 4] = ['\u{2018}', '\u{201c}', '\u{ab}', '\u{2039}'];
        let mut breaks = 0;
        for len in (120..=640).step_by(4) {
            let lines = paragraph_lines(text, len as f32, vertical);
            for (i, line) in lines.iter().enumerate() {
                let chars: Vec<char> = line.iter().map(|(c, _)| *c).filter(|c| *c != ' ').collect();
                let shown: String = chars.iter().collect();
                if i > 0 {
                    breaks += 1;
                    assert!(
                        !CLOSING.contains(&chars[0]),
                        "length {len}: a closing quotation mark heads the line {shown:?}"
                    );
                }
                if i + 1 < lines.len() {
                    assert!(
                        !OPENING.contains(chars.last().unwrap()),
                        "length {len}: an opening quotation mark ends the line {shown:?}"
                    );
                }
            }
        }
        assert!(
            breaks > 40,
            "the lengths must make lines break ({breaks} breaks)"
        );
    }

    #[test]
    fn quotation_marks_between_japanese_characters_follow_the_kinsoku_table() {
        let text = "彼は\u{201c}こんにちは\u{201d}と言い、\u{2018}さようなら\u{2019}と答えた。\
                    \u{201c}ありがとう\u{201d}\u{201c}どういたしまして\u{201d}と二人は笑い、\
                    \u{ab}はい\u{bb}\u{2039}いいえ\u{203a}と言った。"
            .repeat(3);
        assert_quotes_follow_kinsoku(&text, false);
        assert_quotes_follow_kinsoku(&text, true);
    }

    #[test]
    fn quotation_marks_in_the_first_paragraph_of_alice_follow_the_line_rules() {
        let text = "Alice was beginning to get very tired of sitting by her sister on the bank, \
             and of having nothing to do: once or twice she had peeped into the book her \
             sister was reading, but it had no pictures or conversations in it, \u{201c}and \
             what is the use of a book,\u{201d} thought Alice \u{201c}without pictures or \
             conversations?\u{201d}";
        assert_quotes_follow_kinsoku(text, false);
        // 「” thought Alice」が行頭に来ない。
        for len in (120..=640).step_by(4) {
            for line in paragraph_lines(text, len as f32, false) {
                let shown: String = line.iter().map(|(c, _)| *c).collect();
                assert!(
                    !shown.trim_start().starts_with("\u{201d} thought"),
                    "{len}: {shown:?}"
                );
            }
        }
    }

    #[test]
    fn a_word_that_starts_with_an_apostrophe_may_head_a_line() {
        // `’tis` の ’ は語の字に付いている。行頭禁則の対象にして、前の語を次の行へ送ったり、
        // 行の長さを超えてぶら下げたりしてはならない。
        let text = "\u{2019}tis the season, \u{2019}tis the reason, \u{2019}tis the rhyme, \
                    \u{2019}tis the time, \u{2019}tis here, \u{2019}tis there, \u{2019}tis all";
        for len in (120..=640).step_by(4) {
            let mut engine = Engine::new();
            let html = format!(
                r#"<html><body><p style="text-indent: 0; text-align: left; hyphens: none">{text}</p></body></html>"#
            );
            let book = book(vec![html.as_str()], false);
            let settings = LayoutSettings {
                page_width: len as f32 + 40.0,
                page_height: 6000.0,
                margin: 20.0,
                font_size: 24.0,
                ..LayoutSettings::default()
            };
            let pages = engine.layout(&book, &settings).unwrap();
            for g in glyphs(&pages[0]) {
                assert!(
                    g.x + g.cell_w <= 20.0 + len as f32 + 0.01,
                    "length {len}: {:?} hangs past the line end ({})",
                    g.ch,
                    g.x + g.cell_w
                );
            }
        }
    }

    #[test]
    fn chapters_start_on_new_pages() {
        let mut engine = Engine::new();
        let book = book(
            vec![
                "<html><body><p>第一章の本文。</p></body></html>",
                "<html><body><p>第二章の本文。</p></body></html>",
            ],
            true,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].chapter_index, 0);
        assert_eq!(pages[1].chapter_index, 1);
        assert_eq!(pages[1].char_start, CharOffset::new(0));
    }

    #[test]
    fn kinsoku_keeps_punctuation_off_line_head() {
        // Column length fits exactly 4 chars at 40px in 160px of
        // text height; the 5th char is 。 which must not head a
        // column, so it overflows into the first column instead.
        let mut engine = Engine::new();
        let book = book(
            vec![r#"<html><body><p style="text-indent: 0">あいうえ。かきくけこ</p></body></html>"#],
            true,
        );
        let settings = LayoutSettings {
            page_height: 260.0, // text height 160 = 4 cells
            ..small_settings()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        let first_col_x = glyphs(&pages[0])
            .iter()
            .map(|g| g.x)
            .fold(f32::MIN, f32::max);
        let punct = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '。')
            .expect("punctuation placed");
        assert!(
            (punct.x - first_col_x).abs() < 1.0,
            "。 should overflow in first column, x={} first={} glyphs={:?}",
            punct.x,
            first_col_x,
            glyphs(&pages[0])
                .iter()
                .map(|g| (g.ch, g.x, g.y))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn kinsoku_pushes_out_small_kana_and_hangs_punctuation_run() {
        // 4 cells per column. Small っ must not head a column
        // and is not hanging punctuation, so え is pushed out
        // to the next column together with it （追い出し）.
        let mut engine = Engine::new();
        let book1 = book(
            vec![r#"<html><body><p style="text-indent: 0">あいうえっかきくけ</p></body></html>"#],
            true,
        );
        let settings = LayoutSettings {
            page_height: 260.0,
            ..small_settings()
        };
        let pages = engine.layout(&book1, &settings).unwrap();
        let gs = glyphs(&pages[0]);
        let first_col_x = gs.iter().map(|g| g.x).fold(f32::MIN, f32::max);
        let e = gs.iter().find(|g| g.ch == 'え').unwrap();
        let small = gs.iter().find(|g| g.ch == 'っ').unwrap();
        assert!(e.x < first_col_x - 1.0, "え pushed to next column");
        assert!((small.x - e.x).abs() < 1.0, "っ follows え");

        // Consecutive sentence punctuation hangs together.
        let book2 = book(
            vec![r#"<html><body><p style="text-indent: 0">あいうえ。。かきく</p></body></html>"#],
            true,
        );
        let pages = engine.layout(&book2, &settings).unwrap();
        let gs = glyphs(&pages[0]);
        let first_col_x = gs.iter().map(|g| g.x).fold(f32::MIN, f32::max);
        let puncts: Vec<_> = gs.iter().filter(|g| g.ch == '。').collect();
        assert_eq!(puncts.len(), 2);
        assert!(
            puncts.iter().all(|g| (g.x - first_col_x).abs() < 1.0),
            "both 。 hang in the first column"
        );
    }

    #[test]
    fn ruby_splits_across_columns_and_yakumono_tightens() {
        let mut engine = Engine::new();
        // 4 cells per column; a 6-char ruby base starting after
        // 2 chars must split 2/4 across columns.
        let book1 = book(
            vec!["<html><body><p style=\"text-indent: 0\">あい<ruby>漢字漢字漢字<rt>かんじかんじかんじ</rt></ruby>う</p></body></html>"],
            true,
        );
        let settings = LayoutSettings {
            page_height: 260.0,
            ..small_settings()
        };
        let pages = engine.layout(&book1, &settings).unwrap();
        let gs = glyphs(&pages[0]);
        let base_cols: std::collections::HashSet<i32> = gs
            .iter()
            .filter(|g| g.ch == '漢' || g.ch == '字')
            .map(|g| g.x as i32)
            .collect();
        assert!(
            base_cols.len() >= 2,
            "ruby base split across columns: {base_cols:?}"
        );

        // 。」 pair: the 。 advance halves (約物の詰め).
        let book2 = book(vec!["<html><body><p>「あい。」う</p></body></html>"], false);
        let pages = engine.layout(&book2, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let punct = gs.iter().find(|g| g.ch == '。').unwrap();
        let close = gs.iter().find(|g| g.ch == '」').unwrap();
        assert!(
            close.x - punct.x < punct.font_size * 0.75,
            "yakumono pair tightened: gap={}",
            close.x - punct.x
        );
    }

    #[test]
    fn long_form_typesetting_invariants_hold() {
        // A long self-written chapter mixing ruby, brackets,
        // numbers, small kana, and sentence punctuation. Both
        // writing modes must keep glyphs on the page (hanging
        // punctuation may pass the text edge, never the page),
        // keep character offsets ordered, and never head a
        // line/column with closing punctuation or small kana.
        let sentence = "「<ruby>図書館<rt>としょかん</rt></ruby>の窓から、12羽の鳥が飛び立った。ちょっと待って！」と彼女は言った。";
        let chapter = format!(
            "<html><body>{}</body></html>",
            format!("<p>{}</p>", sentence.repeat(12)).repeat(10)
        );
        for vertical in [true, false] {
            let mut engine = Engine::builder().max_layout_threads(1).build();
            let book = book(vec![&chapter], vertical);
            let settings = LayoutSettings {
                page_width: 720.0,
                page_height: 960.0,
                margin: 60.0,
                font_size: 32.0,
                ..LayoutSettings::default()
            };
            let pages = engine.layout(&book, &settings).unwrap();
            assert!(pages.len() > 3, "vertical={vertical} pages={}", pages.len());
            let mut previous_offset = 0u32;
            for page in &pages {
                let gs = glyphs(page);
                assert!(!gs.is_empty());
                for g in &gs {
                    assert!(
                        g.x >= -g.font_size
                            && g.x <= settings.page_width + g.font_size
                            && g.y >= -g.font_size
                            && g.y <= settings.page_height + g.font_size,
                        "glyph off page: vertical={vertical} {:?}",
                        (g.ch, g.x, g.y)
                    );
                    assert!(g.char_offset >= previous_offset || g.annotation);
                    if !g.annotation {
                        previous_offset = g.char_offset;
                    }
                }
                // Line/column heads: group by the line axis
                // coordinate, take the first glyph in reading
                // order of each group.
                let mut heads: std::collections::HashMap<i32, &GlyphPlacement> =
                    std::collections::HashMap::new();
                for g in gs.iter().filter(|g| !g.annotation) {
                    let key = if vertical {
                        (g.x / 4.0).round() as i32
                    } else {
                        (g.y / 4.0).round() as i32
                    };
                    heads.entry(key).or_insert(g);
                }
                for head in heads.values() {
                    assert!(
                        !"、。！？」』）ゃゅょっぁぃぅぇぉ".contains(head.ch),
                        "kinsoku violation at line head: vertical={vertical} {:?}",
                        head.ch
                    );
                }
            }
        }
    }

    #[test]
    fn layout_cache_reuses_chapters_until_settings_change() {
        let mut engine = Engine::new();
        let book1 = book(
            vec![
                "<html><body><p>第一章の本文です。</p></body></html>",
                "<html><body><p>第二章の本文です。</p></body></html>",
            ],
            true,
        );
        let settings = small_settings();
        let first = engine.layout(&book1, &settings).unwrap();
        assert_eq!(engine.cached_chapter_count(), 2);
        let second = engine.layout(&book1, &settings).unwrap();
        assert_eq!(first.len(), second.len());
        assert_eq!(engine.cached_chapter_count(), 2, "reuse, no new entries");
        let bigger = LayoutSettings {
            font_size: 48.0,
            ..small_settings()
        };
        let _ = engine.layout(&book1, &bigger).unwrap();
        assert_eq!(
            engine.cached_chapter_count(),
            4,
            "new settings typeset anew"
        );
        engine.clear_layout_cache();
        assert_eq!(engine.cached_chapter_count(), 0);
    }

    #[test]
    fn returned_pages_carry_no_spare_capacity() {
        // 複数ページにまたがる本文とリンクを組み、返すページの配列に
        // 余りの容量が残らないことを確かめる。
        let mut engine = Engine::new();
        let body = "<p>これは詰めた後の容量を確かめる本文です。<a href=\"https://example.com/\">リンク</a>を含みます。</p>"
            .repeat(60);
        let book = book(vec![&format!("<html><body>{body}</body></html>")], true);
        let pages = engine.layout(&book, &small_settings()).unwrap();
        assert!(pages.len() > 1, "本文が複数ページにまたがる");
        assert!(pages.iter().any(|p| !p.links.is_empty()));
        for page in &pages {
            assert_eq!(page.items.capacity(), page.items.len());
            assert_eq!(page.links.capacity(), page.links.len());
        }
        let cached = engine.layout_chapter(&book, 0, &small_settings()).unwrap();
        for page in &cached {
            assert_eq!(page.items.capacity(), page.items.len());
        }
    }

    #[test]
    fn ruby_reading_is_smaller_and_offset() {
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><p><ruby>漢字<rt>かんじ</rt></ruby>の本</p></body></html>"],
            true,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let base = gs.iter().find(|g| g.ch == '漢').unwrap();
        let rt = gs.iter().find(|g| g.ch == 'か').unwrap();
        assert!(rt.font_size < base.font_size);
        assert!(rt.x > base.x, "ruby sits right of base in vertical");
        assert_eq!(rt.char_offset, base.char_offset);
    }

    #[test]
    fn tcy_digits_share_one_cell() {
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><p>第12章と2026年</p></body></html>"],
            true,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let one = gs.iter().find(|g| g.ch == '1').unwrap();
        let two = gs.iter().find(|g| g.ch == '2').unwrap();
        assert!(
            (one.y - two.y).abs() < 1.0,
            "12 set horizontally in one cell"
        );
        assert!(!one.rotate_cw && !two.rotate_cw);
        // Long digit run is sideways.
        let long = gs.iter().find(|g| g.ch == '0').unwrap();
        assert!(long.rotate_cw);
    }

    /// 縦書きの章で、CSS `css` を当てた `body` の中の 1 つの `<span class="t">` の数字が
    /// 1 マスに組まれる（縦中横）なら true、横に倒される（回転）なら false を返す。
    fn digits_are_upright_combined(css: &str, digits: &str) -> bool {
        let mut engine = Engine::new();
        let mut book = book(
            vec![&format!(
                "<html><body><p>本文<span class=\"t\">{digits}</span>終わり</p></body></html>"
            )],
            true,
        );
        book.css = css.to_string();
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let first = gs
            .iter()
            .find(|g| g.ch == digits.chars().next().unwrap())
            .unwrap();
        let tcy = digits.chars().all(|c| {
            gs.iter()
                .any(|g| g.ch == c && !g.rotate_cw && (g.y - first.y).abs() < 1.0)
        });
        let sideways = gs
            .iter()
            .filter(|g| digits.contains(g.ch) && g.rotate_cw)
            .count();
        // どちらでもない（桁がばらばらに立つなど）組み方は、テストの前提が崩れている。
        assert!(
            tcy != (sideways > 0),
            "縦中横でも横倒しでもない: tcy={tcy} sideways={sideways}"
        );
        tcy
    }

    #[test]
    fn tcy_epub_text_combine_horizontal_combines_and_none_does_not() {
        // 4 桁は、CSS がなければ横に倒れる（自動で組まれるのは 2 桁まで）。
        assert!(!digits_are_upright_combined("", "2026"));
        for css in [
            ".t { text-combine-upright: all; }",
            ".t { -epub-text-combine: horizontal; }",
            ".t { -webkit-text-combine: horizontal; }",
            // 電書協の CSS の形：標準と EPUB 3.0 の書き方を同じ規則に並べる。
            ".t { text-combine-upright: all; -epub-text-combine: horizontal; }",
            ".t { -epub-text-combine: horizontal; text-combine-upright: all; }",
            ".t { -webkit-text-combine: horizontal; -epub-text-combine: horizontal; }",
            // EPUB 3.0 の `horizontal 整数` も組む。整数は今は `all` と同じに扱う（桁数を絞らない）。
            ".t { -epub-text-combine: horizontal 2; }",
            ".t { -webkit-text-combine: horizontal 4; }",
        ] {
            assert!(digits_are_upright_combined(css, "2026"), "{css}");
            assert!(digits_are_upright_combined(css, "123"), "{css}");
        }
        for css in [
            ".t { -epub-text-combine: none; }",
            ".t { text-combine-upright: all; -epub-text-combine: none; }",
            ".t { -webkit-text-combine: none; }",
            // `horizontal` は、接頭辞のない `text-combine-upright` では読まない。
            ".t { text-combine-upright: horizontal; }",
            ".t { text-combine-upright: horizontal 2; }",
            // 整数でない値は読めない。
            ".t { -epub-text-combine: horizontal x; }",
        ] {
            assert!(!digits_are_upright_combined(css, "2026"), "{css}");
        }
    }

    #[test]
    fn tcy_digits_n_combines_only_up_to_n_digits() {
        let digits_2 = ".t { text-combine-upright: digits 2; }";
        assert!(digits_are_upright_combined(digits_2, "12"));
        assert!(!digits_are_upright_combined(digits_2, "123"));
        assert!(!digits_are_upright_combined(digits_2, "2026"));
        let digits_3 = ".t { -epub-text-combine: horizontal; text-combine-upright: digits 3; }";
        assert!(digits_are_upright_combined(digits_3, "123"));
        assert!(!digits_are_upright_combined(digits_3, "2026"));
        let digits_4 = ".t { text-combine-upright: digits 4; }";
        assert!(digits_are_upright_combined(digits_4, "2026"));
        // N を省くと 2。
        assert!(!digits_are_upright_combined(
            ".t { text-combine-upright: digits; }",
            "123"
        ));
    }

    #[test]
    fn horizontal_layout_rows_top_to_bottom() {
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><p>横書きの本文です。次の文も続きます。</p></body></html>"],
            false,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        assert!(gs.len() > 5);
        assert!(gs.iter().all(|g| !g.rotate_cw));
        // First glyph left of second glyph on the same row.
        assert!(gs[1].x > gs[0].x);
    }

    #[test]
    fn heading_column_does_not_overlap_body() {
        // h1 is 1.5em by UA sheet (60px at base 40) while the body
        // pitch is 40*1.9=76; the heading column must widen so its
        // glyph cells clear the first body column.
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><h1>見出し</h1><p>本文の列です。</p></body></html>"],
            true,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let heading_right = gs
            .iter()
            .filter(|g| g.font_size > 40.0)
            .map(|g| g.x)
            .fold(f32::MAX, f32::min);
        let body_right = gs
            .iter()
            .filter(|g| g.font_size <= 40.0)
            .map(|g| g.x + g.cell_w)
            .fold(f32::MIN, f32::max);
        assert!(
            body_right <= heading_right,
            "body column right edge {body_right} overlaps heading left edge {heading_right}"
        );
    }

    #[test]
    fn selection_caret_rects_and_text() {
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><p>あいうえおかきくけこ</p></body></html>"],
            true,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let page = &pages[0];
        let gs = glyphs(page);
        let third = gs.iter().find(|g| g.ch == 'う').unwrap();
        // Point in the top half of the cell: caret before the glyph;
        // bottom half: after it (vertical flow runs downwards).
        assert_eq!(
            page.caret_offset_at_point(third.x + 1.0, third.y + 1.0),
            Some(CharOffset::new(third.char_offset as usize))
        );
        assert_eq!(
            page.caret_offset_at_point(third.x + 1.0, third.y + third.cell_h - 1.0),
            Some(CharOffset::new(third.char_offset as usize + 1))
        );
        // Rects for a 3-char range in one column merge into one.
        let rects = page.rects_for_range(TextRange::new(CharOffset::new(1), CharOffset::new(4)));
        assert_eq!(rects.len(), 1);
        assert!(rects[0].height >= third.cell_h * 2.5);
        assert_eq!(
            page.rects_for_range(TextRange::new(CharOffset::new(4), CharOffset::new(4)))
                .len(),
            0
        );
        assert_eq!(
            book.text_range(0, TextRange::new(CharOffset::new(1), CharOffset::new(4))),
            "いうえ"
        );
        assert_eq!(
            book.text_range(0, TextRange::new(CharOffset::new(4), CharOffset::new(1))),
            "いうえ"
        );
        assert_eq!(
            book.text_range(9, TextRange::new(CharOffset::new(0), CharOffset::new(3))),
            ""
        );
    }

    #[test]
    fn highlights_become_background_rects() {
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><p>海が見えた。海が見えた。</p></body></html>"],
            true,
        );
        let hits = search_book(&book, "海が見えた", &SearchOptions::default()).unwrap_or_default();
        assert_eq!(hits.len(), 2);
        let highlights: Vec<Highlight> = hits
            .iter()
            .map(|h| {
                Highlight::new(
                    h.position.chapter_index,
                    TextRange::new(h.position.char_offset, h.position.char_offset + h.char_len),
                    Color::rgba(255, 235, 120, 255),
                )
            })
            .collect();
        let settings = small_settings();
        let mut pages = engine.layout(&book, &settings).unwrap();
        let laid_out_items = pages[0].items.len();
        pages[0].apply_highlights(&highlights);
        assert_eq!(pages[0].items.len(), laid_out_items + 2);
        // Each highlight rect sits right before the first glyph it covers.
        for hit in &hits {
            let at = pages[0]
                .items
                .iter()
                .position(|i| matches!(i, DisplayItem::Glyph(g) if g.char_offset as usize == hit.position.char_offset.get()))
                .unwrap();
            assert!(
                matches!(&pages[0].items[at - 1], DisplayItem::Rect(r) if r.color == Color::rgba(255, 235, 120, 255)),
                "ハイライトの矩形は {} 文字目の字の直前",
                hit.position.char_offset
            );
        }
        let rects = pages[0]
            .items
            .iter()
            .filter(|i| matches!(i, DisplayItem::Rect(_)))
            .count();
        assert_eq!(rects, 2);
    }

    #[test]
    fn highlights_paint_over_paragraph_backgrounds_and_under_the_text() {
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p class=\"a\">最初の段落。</p><p class=\"b\">次の段落の本文。</p></body></html>"],
            false,
        );
        book.css = ".a{background:#ccf}.b{background:#cfc}".to_string();
        let settings = small_settings();
        let mut page = engine.layout(&book, &settings).unwrap().remove(0);
        let laid_out = page.items.clone();
        let (blue, green, yellow) = (
            Color::rgba(0xcc, 0xcc, 0xff, 255),
            Color::rgba(0xcc, 0xff, 0xcc, 255),
            Color::rgba(255, 235, 120, 255),
        );
        let background = |items: &[DisplayItem], color: Color| {
            items
                .iter()
                .position(|i| matches!(i, DisplayItem::Rect(r) if r.color == color))
                .unwrap_or_else(|| panic!("{color:?} の背景がある"))
        };
        // 1 つ目の段落（背景あり）の「最初」と、2 つ目の段落（背景あり）の「本文」。
        let plain = "最初の段落。次の段落の本文。";
        let first = plain.chars().position(|c| c == '最').unwrap();
        let second = plain.chars().position(|c| c == '本').unwrap();
        page.apply_highlights(&[
            Highlight::new(
                0,
                TextRange::new(CharOffset::new(first), CharOffset::new(first + 2)),
                yellow,
            ),
            Highlight::new(
                0,
                TextRange::new(CharOffset::new(second), CharOffset::new(second + 2)),
                yellow,
            ),
        ]);
        let yellow_at: Vec<usize> = page
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| matches!(i, DisplayItem::Rect(r) if r.color == yellow))
            .map(|(n, _)| n)
            .collect();
        assert_eq!(yellow_at.len(), 2);
        for (&at, background_color) in yellow_at.iter().zip([blue, green]) {
            // 自分の段落の背景より後（背景の上）、字より前（字の下）。
            assert!(background(&page.items, background_color) < at);
            assert!(matches!(&page.items[at + 1], DisplayItem::Glyph(_)));
        }
        // 2 つ目のハイライトは、1 つ目の段落の字の後ろ（2 つ目の段落の背景の上）にある。
        assert!(yellow_at[0] < background(&page.items, green));
        assert!(background(&page.items, green) < yellow_at[1]);
        // ハイライトを除くと、もとの並びのまま。
        let without: Vec<&DisplayItem> = page
            .items
            .iter()
            .filter(|i| !matches!(i, DisplayItem::Rect(r) if r.color == yellow))
            .collect();
        assert_eq!(without.len(), laid_out.len());
        for (a, b) in without.iter().zip(&laid_out) {
            assert_eq!(a.bounds(), b.bounds());
        }
    }

    #[test]
    fn applying_no_highlight_leaves_the_items_alone() {
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><p style=\"background:#fcc\">本文です。</p></body></html>"],
            false,
        );
        let mut page = engine.layout(&book, &small_settings()).unwrap().remove(0);
        let before: Vec<Rect> = page.items.iter().map(DisplayItem::bounds).collect();
        page.apply_highlights(&[]);
        // 別の章のハイライトも使わない。
        page.apply_highlights(&[Highlight::new(
            3,
            TextRange::new(CharOffset::new(0), CharOffset::new(2)),
            Color::rgba(1, 2, 3, 255),
        )]);
        page.insert_behind_text(Vec::new());
        let after: Vec<Rect> = page.items.iter().map(DisplayItem::bounds).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn theme_color_override_modes() {
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p>本文と<span class=\"red\">赤字</span>と<a href=\"chap1.xhtml\">リンク</a></p></body></html>"],
            true,
        );
        book.css = ".red { color: #ff0000; }".to_string();
        let theme = [10, 20, 30, 255];
        // Non-override: only the unset default is replaced.
        let settings = LayoutSettings {
            text_color: Some(theme.into()),
            background_color: Some(Color::rgba(1, 2, 3, 255)),
            ..small_settings()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        assert_eq!(pages[0].background, Some(Color::rgba(1, 2, 3, 255)));
        let gs = glyphs(&pages[0]);
        let body = gs.iter().find(|g| g.ch == '本').unwrap();
        let red = gs.iter().find(|g| g.ch == '赤').unwrap();
        let link = gs.iter().find(|g| g.ch == 'リ').unwrap();
        assert_eq!(body.color, theme.into());
        assert_eq!(red.color, Color::rgba(255, 0, 0, 255));
        assert_ne!(link.color, theme.into());
        // Override: everything takes the theme colour.
        let settings = LayoutSettings {
            override_css_color: true,
            ..settings
        };
        let pages = engine.layout(&book, &settings).unwrap();
        assert!(glyphs(&pages[0]).iter().all(|g| g.color == theme.into()));
    }

    #[test]
    fn decorations_background_and_block_border() {
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p><span class=\"u\">傍線</span>と<span class=\"bg\">背景</span></p><blockquote><p>引用文です。</p></blockquote></body></html>"],
            true,
        );
        book.css = ".u { text-decoration: underline; } .bg { background-color: #fff3b0; } blockquote { background-color: #f5f0e6; border: 2px solid #b58900; }".to_string();
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let rects: Vec<&RectPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(r),
                _ => None,
            })
            .collect();
        // Underline rects (thin, vertical), inline bg, block bg, border.
        assert!(
            rects
                .iter()
                .any(|r| r.rect.width < 4.0 && r.rect.height > 20.0),
            "underline"
        );
        assert!(
            rects
                .iter()
                .any(|r| r.color == Color::rgba(255, 243, 176, 255)),
            "inline bg"
        );
        assert!(
            rects
                .iter()
                .any(|r| r.color == Color::rgba(245, 240, 230, 255)),
            "block bg"
        );
        assert!(
            rects
                .iter()
                .any(|r| r.color == Color::rgba(181, 137, 0, 255)),
            "border"
        );
    }

    #[test]
    fn table_grid_borders_and_cell_positions() {
        for vertical in [true, false] {
            let mut engine = Engine::new();
            let mut book = book(
                vec!["<html><body><table><tr><th>時刻</th><th>行き先</th></tr><tr><td>7時</td><td>島行き</td></tr></table><p>表の後。</p></body></html>"],
                vertical,
            );
            book.css = "th, td { border: 1px solid #999999; padding: 4px; } th { background-color: #eeeeee; }".to_string();
            let pages = engine.layout(&book, &small_settings()).unwrap();
            let rects: Vec<&RectPlacement> = pages[0]
                .items
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Rect(r) => Some(r),
                    _ => None,
                })
                .collect();
            assert!(
                rects
                    .iter()
                    .any(|r| r.color == Color::rgba(153, 153, 153, 255)),
                "cell borders vertical={vertical}"
            );
            assert!(
                rects
                    .iter()
                    .any(|r| r.color == Color::rgba(238, 238, 238, 255)),
                "header background vertical={vertical}"
            );
            // Header and body cells occupy different columns/rows.
            let gs = glyphs(&pages[0]);
            let head = gs.iter().find(|g| g.ch == '時').unwrap();
            let body_cell = gs.iter().find(|g| g.ch == '7').unwrap();
            if vertical {
                assert!(body_cell.x < head.x, "rows go right to left");
            } else {
                assert!(body_cell.y > head.y, "rows go top to bottom");
            }
            // Plain-text offsets unchanged by the cell separator.
            assert_eq!(
                book.text_range(0, TextRange::new(CharOffset::new(0), CharOffset::new(3))),
                "時刻\u{3000}"
            );
        }
    }

    #[test]
    fn block_background_and_border_cross_pages() {
        // A long blockquote that cannot fit on one small page must
        // carry its background and border on every page it touches.
        let mut engine = Engine::new();
        let long = "海の近くに住む人は天気の変わり目を匂いで知るという。".repeat(12);
        let mut book = book(
            vec![&format!(
                "<html><body><p>前置き。</p><blockquote><p>{long}</p></blockquote><p>後書き。</p></body></html>"
            )],
            true,
        );
        book.css =
            "blockquote { background-color: #f5f0e6; border: 2px solid #b58900; }".to_string();
        let pages = engine.layout(&book, &small_settings()).unwrap();
        assert!(pages.len() >= 2, "blockquote spans pages: {}", pages.len());
        let boxed_pages = pages
            .iter()
            .filter(|page| {
                page.items.iter().any(|i| {
                    matches!(i, DisplayItem::Rect(r) if r.color == Color::rgba(245, 240, 230, 255) && r.rect.width > 50.0)
                }) && page.items.iter().any(|i| {
                    matches!(i, DisplayItem::Rect(r) if r.color == Color::rgba(181, 137, 0, 255))
                })
            })
            .count();
        assert!(
            boxed_pages >= 2,
            "background+border on {boxed_pages} pages, want >= 2"
        );
        // Rects sit behind glyphs: on each boxed page the first
        // background rect precedes the quote glyphs it backs.
        for page in &pages {
            if let Some(bg) = page.items.iter().position(|i| {
                matches!(i, DisplayItem::Rect(r) if r.color == Color::rgba(245, 240, 230, 255) && r.rect.width > 50.0)
            }) {
                assert!(
                    page.items[bg..]
                        .iter()
                        .any(|i| matches!(i, DisplayItem::Glyph(_))),
                    "glyphs after background"
                );
            }
        }
    }

    #[test]
    fn table_colspan_rowspan_grid() {
        for vertical in [true, false] {
            let mut engine = Engine::new();
            let mut book = book(
                vec!["<html><body><table><tr><th colspan=\"2\">船の便</th><th>備考</th></tr><tr><td rowspan=\"2\">島行き</td><td>7時</td><td>朝</td></tr><tr><td>17時</td><td>夕</td></tr></table></body></html>"],
                vertical,
            );
            book.css = "th, td { border: 1px solid #999999; padding: 4px; } th { background-color: #eeeeee; }".to_string();
            let pages = engine.layout(&book, &small_settings()).unwrap();
            let gs = glyphs(&pages[0]);
            let head = gs.iter().find(|g| g.ch == '船').unwrap();
            let note = gs.iter().find(|g| g.ch == '備').unwrap();
            let island = gs.iter().find(|g| g.ch == '島').unwrap();
            let seven = gs.iter().find(|g| g.ch == '7').unwrap();
            let evening = gs.iter().find(|g| g.ch == '夕').unwrap();
            if vertical {
                // Transposed: colspan spans down the column, so the
                // header occupies the first two cell slots and 備考
                // sits below it; rowspan spans row-columns, so the
                // third row's cells skip the 島行き slot.
                assert!(note.y > head.y, "colspan header above note cell");
                assert!(
                    island.x > evening.x,
                    "rowspan cell right of third row-column"
                );
                assert!((island.x - seven.x).abs() < 40.0, "same row-column");
                assert!(
                    (evening.y - note.y).abs() < 1.0,
                    "third row aligns under 備考 slot: evening.y={} note.y={}",
                    evening.y,
                    note.y
                );
            } else {
                assert!(note.x > head.x, "colspan header left of note cell");
                assert!(island.y > head.y);
                assert!(
                    (evening.x - note.x).abs() < 1.0,
                    "third row aligns under 備考 column"
                );
                assert!(seven.x > island.x, "7時 right of rowspan cell");
            }
            // Header background spans two columns: wider/taller than
            // a single cell.
            let bg: Vec<&RectPlacement> = pages[0]
                .items
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Rect(r)
                        if r.color == Color::rgba(238, 238, 238, 255)
                            && r.rect.width > 50.0
                            && r.rect.height > 50.0 =>
                    {
                        Some(r)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(bg.len(), 2, "two header cells vertical={vertical}");
            let span_rect = bg
                .iter()
                .max_by(|a, b| {
                    (a.rect.width * a.rect.height)
                        .partial_cmp(&(b.rect.width * b.rect.height))
                        .unwrap()
                })
                .unwrap();
            let single = bg
                .iter()
                .min_by(|a, b| {
                    (a.rect.width * a.rect.height)
                        .partial_cmp(&(b.rect.width * b.rect.height))
                        .unwrap()
                })
                .unwrap();
            if vertical {
                assert!(
                    span_rect.rect.height > single.rect.height * 1.4,
                    "colspan taller"
                );
            } else {
                assert!(
                    span_rect.rect.width > single.rect.width * 1.4,
                    "colspan wider"
                );
            }
        }
    }

    #[test]
    fn image_placement_carries_source_for_zoom() {
        let mut engine = Engine::new();
        let mut book = book(
            vec![
                r#"<html><body><p><img src="img/a.png" alt="山の絵"/></p><p>本文。</p></body></html>"#,
            ],
            true,
        );
        // 1x1 PNG (same self-made bytes as the float test).
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        book.insert_image("OEBPS/img/a.png".to_string(), png);
        book.insert_image(
            "OEBPS/img/b.svg".to_string(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="220" viewBox="0 0 340 220"></svg>"#
                .to_vec(),
        );
        // Source facts without decoding.
        let info = book.image_info("OEBPS/img/a.png").expect("png info");
        assert_eq!(info.media_type, "image/png");
        assert_eq!((info.width, info.height), (Some(1), Some(1)));
        let svg = book.image_info("OEBPS/img/b.svg").expect("svg info");
        assert_eq!(svg.media_type, "image/svg+xml");
        assert_eq!((svg.width, svg.height), (Some(340), Some(220)));
        assert_eq!(book.image_infos().len(), 2);
        assert!(book.image_info("OEBPS/img/none.png").is_none());

        let pages = engine.layout(&book, &small_settings()).unwrap();
        let page = &pages[0];
        let placed: Vec<&ImagePlacement> = page.images().collect();
        assert_eq!(placed.len(), 1);
        let img = placed[0];
        assert_eq!(img.href(), Some("OEBPS/img/a.png"));
        assert_eq!(img.alt(), "山の絵");
        assert_eq!((img.intrinsic_width, img.intrinsic_height), (1, 1));
        // Tap-to-zoom hit test.
        let hit = page
            .image_at_point(
                img.rect.x + img.rect.width / 2.0,
                img.rect.y + img.rect.height / 2.0,
            )
            .expect("image hit");
        assert_eq!(hit.href(), img.href());
        assert!(page.image_at_point(1.0, 1.0).is_none());
        assert_eq!(img.fit_size(100.0, 50.0), (50.0, 50.0));
    }

    #[test]
    fn avif_image_is_not_drawn_but_its_size_and_the_page_remain() {
        // AVIF の画素は復号しない。本の画像としては縦横と種類が分かり、
        // 組版は画像だけを捨てて、本文のページは作る（落ちない）。
        let mut engine = Engine::new();
        let mut book = book(
            vec![
                r#"<html><body><p><img src="img/a.avif" alt="絵"/></p><p>本文。</p></body></html>"#,
            ],
            true,
        );
        book.insert_image(
            "OEBPS/img/a.avif".to_string(),
            include_bytes!("../tests/fixtures/sample.avif").to_vec(),
        );
        let info = book.image_info("OEBPS/img/a.avif").expect("avif info");
        assert_eq!(info.media_type, "image/avif");
        assert_eq!((info.width, info.height), (Some(64), Some(48)));
        let pages = engine.layout(&book, &small_settings()).unwrap();
        assert!(!pages.is_empty());
        assert_eq!(pages.iter().flat_map(|p| p.images()).count(), 0);
        assert!(engine.take_layout_warnings().is_empty());
    }

    #[test]
    fn vertical_multicol_stacks_tiers() {
        // column-count in vertical writing: two tiers (上段・下段),
        // each reading right to left, upper tier first.
        let mut engine = Engine::new();
        let text = "港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。洗濯物が風に揺れ、どこかで味噌汁の匂いがした。彼女は地図を閉じて、気の向くままに歩くことにした。";
        let mut book = book(
            vec![&format!(
                "<html><body><div class=\"cols\"><p>{text}</p><p>{text}</p></div></body></html>"
            )],
            true,
        );
        book.css = ".cols { column-count: 2; column-gap: 48px; } p { text-indent: 0; }".to_string();
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        assert!(gs.len() > 40, "glyphs placed: {}", gs.len());
        // Tier height: text_h=700, gap 48 -> (700-48)/2 = 326.
        // Upper-tier glyphs end by margin+326, lower start after.
        let upper = gs.iter().filter(|g| g.y < 50.0 + 326.0).count();
        let lower = gs.iter().filter(|g| g.y >= 50.0 + 326.0 + 48.0).count();
        assert!(upper > 10, "upper tier glyphs: {upper}");
        assert!(lower > 10, "lower tier glyphs: {lower}");
        // No glyph sits in the gap band between tiers.
        assert!(
            gs.iter()
                .all(|g| g.y < 50.0 + 326.0 || g.y >= 50.0 + 326.0 + 48.0 - 1.0),
            "glyph in tier gap"
        );
        // Reading order: the first glyph is in the upper tier at
        // the right; later text reaches the lower tier.
        let first = gs.iter().min_by_key(|g| g.char_offset).unwrap();
        assert!(first.y < 50.0 + 326.0);
        assert!(first.x > 300.0, "first column near right: {}", first.x);
    }

    #[test]
    fn table_css_width_and_min_content() {
        // A long unbreakable word sets its column floor; a CSS
        // width on another cell is honoured. Horizontal layout,
        // 500px text width.
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><table><tr><td class=\"w\">短い</td><td>international</td><td>説明の文章が長く続くセルです。折り返して表示されます。</td></tr></table></body></html>"],
            false,
        );
        book.css =
            "td { border: 1px solid #999999; padding: 4px; } .w { width: 160px; }".to_string();
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let short = gs.iter().find(|g| g.ch == '短').unwrap();
        let word = gs.iter().find(|g| g.ch == 'i').unwrap();
        let desc = gs.iter().find(|g| g.ch == '説').unwrap();
        // First column is the CSS width (160 + padding inside).
        assert!(
            word.x - short.x > 140.0,
            "css width column: short.x={} word.x={}",
            short.x,
            word.x
        );
        // The long word column is at least the word's width, so
        // the description starts after the whole word.
        let word_end = gs
            .iter()
            .filter(|g| g.ch.is_ascii_lowercase())
            .map(|g| g.x + g.cell_w)
            .fold(0.0, f32::max);
        assert!(
            desc.x >= word_end - 1.0,
            "desc.x={} word_end={word_end}",
            desc.x
        );
        // Everything fits the text width.
        assert!(gs.iter().all(|g| g.x + g.cell_w <= 550.0 + 1.0));
    }

    #[test]
    fn mathml_typeset_fraction_and_scripts() {
        // Fraction stacks numerator above denominator with a
        // rule; superscript shrinks and rises. Plain text keeps
        // the flattened form.
        let mut engine = Engine::new();
        let book = book(
            vec![
                r#"<html><body><p>式 <math><mfrac><mi>a</mi><mi>b</mi></mfrac><mo>+</mo><msup><mi>x</mi><mn>2</mn></msup><mo>+</mo><msqrt><mi>y</mi></msqrt></math> 終</p></body></html>"#,
            ],
            false,
        );
        assert_eq!(
            html::chapter_plain_text(&book.chapters[0]),
            "式 a/b+x^2+√(y) 終"
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let a = gs.iter().find(|g| g.ch == 'a').unwrap();
        let b = gs.iter().find(|g| g.ch == 'b').unwrap();
        assert!(a.y < b.y - 10.0, "numerator above: a.y={} b.y={}", a.y, b.y);
        assert!((a.x - b.x).abs() < 30.0, "fraction centred");
        // Fraction rule rect between them.
        let rules: Vec<_> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                crate::display::DisplayItem::Rect(r)
                    if r.rect.height < 4.0 && r.rect.width > 20.0 =>
                {
                    Some(r)
                }
                _ => None,
            })
            .collect();
        assert!(
            rules.len() >= 2,
            "fraction rule + sqrt overline: {}",
            rules.len()
        );
        let x = gs.iter().find(|g| g.ch == 'x').unwrap();
        let two = gs.iter().find(|g| g.ch == '2').unwrap();
        assert!(two.y < x.y - 5.0, "superscript raised");
        assert!(two.font_size < x.font_size, "superscript smaller");
        let root = gs.iter().find(|g| g.ch == '√').unwrap();
        let y = gs.iter().find(|g| g.ch == 'y').unwrap();
        assert!(root.x < y.x, "radical before radicand");
    }

    #[test]
    fn multiple_floats_do_not_overlap() {
        // Two floated images in a row: the second queues after the
        // first instead of replacing it, so their rectangles are
        // disjoint and text flows below both.
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p><img class=\"f\" src=\"img/a.png\"/><img class=\"f\" src=\"img/a.png\"/>回り込みの本文が続く。列車は海岸沿いを走り続け、窓の外では波が寄せては返していた。彼女は文庫本を開いたまま眺めていた。</p></body></html>"],
            true,
        );
        book.css = ".f { float: right; width: 200px; }".to_string();
        // 200x140 PNG, self-made bytes via the image crate would be
        // circular; use a 1x1 PNG and CSS width instead.
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        book.insert_image("OEBPS/img/a.png".to_string(), png);
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let imgs: Vec<&ImagePlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Image(im) => Some(im),
                _ => None,
            })
            .collect();
        assert_eq!(
            imgs.len(),
            2,
            "pages={} items={:?}",
            pages.len(),
            pages.iter().map(|p| p.items.len()).collect::<Vec<_>>()
        );
        let (a, b) = (imgs[0], imgs[1]);
        assert!(
            b.rect.x + b.rect.width <= a.rect.x + 0.5,
            "second float queues left of first: a.x={} b.x={} b.w={}",
            a.rect.x,
            b.rect.x,
            b.rect.width
        );
    }

    #[test]
    fn clear_starts_below_float() {
        // Horizontal: a right float, a short paragraph beside it,
        // then a clear:both paragraph that must start below the
        // image instead of beside it.
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p><img class=\"f\" src=\"img/a.png\"/>短い段落。</p><p class=\"c\">回り込みを終えた段落は画像の下から始まるはずだ。</p></body></html>"],
            false,
        );
        book.css =
            ".f { float: right; width: 200px; height: 300px; } .c { clear: both; }".to_string();
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        book.insert_image("OEBPS/img/a.png".to_string(), png);
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let img = pages[0]
            .items
            .iter()
            .find_map(|i| match i {
                DisplayItem::Image(im) => Some(im),
                _ => None,
            })
            .expect("float image placed");
        let gs = glyphs(&pages[0]);
        let beside = gs.iter().find(|g| g.ch == '短').unwrap();
        let cleared = gs.iter().find(|g| g.ch == '回').unwrap();
        assert!(
            beside.y < img.rect.y + img.rect.height,
            "first paragraph beside float"
        );
        assert!(
            cleared.y >= img.rect.y + img.rect.height - 1.0,
            "clear paragraph below float: cleared.y={} img bottom={}",
            cleared.y,
            img.rect.y + img.rect.height
        );
    }

    #[test]
    fn float_intrudes_into_multicol_first_column() {
        // A float before a multi-column block shortens the
        // first column's lines instead of being overlapped or
        // cleared away, in both writing modes.
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let text = "港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。洗濯物が風に揺れ、どこかで味噌汁の匂いがした。".repeat(3);
        for vertical in [false, true] {
            let mut engine = Engine::new();
            let mut book = book(
                vec![&format!(
                    "<html><body><p><img class=\"f\" src=\"img/a.png\"/></p><div class=\"cols\"><p>{text}</p></div></body></html>"
                )],
                vertical,
            );
            book.css =
                ".f { float: left; width: 150px; height: 200px; } .cols { column-count: 2; }"
                    .to_string();
            book.insert_image("OEBPS/img/a.png".to_string(), png.clone());
            let pages = engine.layout(&book, &small_settings()).unwrap();
            let img = pages[0]
                .items
                .iter()
                .find_map(|i| match i {
                    DisplayItem::Image(im) => Some(im),
                    _ => None,
                })
                .expect("float image placed");
            let gs = glyphs(&pages[0]);
            assert!(!gs.is_empty(), "vertical={vertical}");
            for g in &gs {
                let overlap = g.x < img.rect.x + img.rect.width - 1.0
                    && g.x + g.cell_w > img.rect.x + 1.0
                    && g.y < img.rect.y + img.rect.height - 1.0
                    && g.y + g.cell_h > img.rect.y + 1.0;
                assert!(
                    !overlap,
                    "vertical={vertical} glyph {} at ({},{}) overlaps float ({},{} {}x{})",
                    g.ch, g.x, g.y, img.rect.x, img.rect.y, img.rect.width, img.rect.height
                );
            }
            // Some text sits beside the float (not cleared below).
            let beside = if vertical {
                gs.iter()
                    .any(|g| g.x >= img.rect.x && g.x < img.rect.x + img.rect.width)
            } else {
                gs.iter()
                    .any(|g| g.y >= img.rect.y && g.y < img.rect.y + img.rect.height)
            };
            assert!(beside, "vertical={vertical} text beside float");
        }
    }

    #[test]
    fn block_margins_and_heading_grid_snap() {
        // Horizontal: margin-top/bottom are cross-axis space
        // between blocks. Vertical: margin-right/left are.
        for vertical in [false, true] {
            let mut engine = Engine::new();
            let mut book = book(
                vec!["<html><body><p>前の段落。</p><p class=\"m\">余白の段落。</p><p>後の段落。</p></body></html>"],
                vertical,
            );
            book.css = ".m { margin: 60px; }".to_string();
            let pages = engine.layout(&book, &small_settings()).unwrap();
            let gs = glyphs(&pages[0]);
            let pos = |ch: char| {
                let g = gs.iter().find(|g| g.ch == ch).unwrap();
                if vertical {
                    -g.x
                } else {
                    g.y
                }
            };
            // Cross-axis distance from previous block's first
            // glyph to the margin block's, and on to the next:
            // each includes the 60px margin on top of one pitch.
            let pitch = small_settings().font_size * 1.8;
            assert!(
                pos('余') - pos('前') >= pitch + 55.0,
                "vertical={vertical} before gap {}",
                pos('余') - pos('前')
            );
            assert!(
                pos('後') - pos('余') >= pitch + 55.0,
                "vertical={vertical} after gap {}",
                pos('後') - pos('余')
            );
        }
        // Heading advance snaps to a pitch multiple: the body
        // column after a heading sits on the pitch grid.
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><h1>見出し</h1><p>本文の段落である。</p></body></html>"],
            true,
        );
        let settings = small_settings();
        let pages = engine.layout(&book, &settings).unwrap();
        let gs = glyphs(&pages[0]);
        let body = gs.iter().find(|g| g.ch == '本').unwrap();
        let pitch = settings.font_size * 1.9;
        // Body column centre sits on the pitch grid measured
        // from the right margin.
        let body_center = body.x + body.cell_w / 2.0;
        let grid0 = settings.page_width - settings.margin - pitch / 2.0;
        let columns = (grid0 - body_center) / pitch;
        assert!(
            (columns - columns.round()).abs() < 0.05 && columns >= 1.0,
            "body column grid position {columns}"
        );
    }

    #[test]
    fn letter_spacing_widens_advance() {
        let mut engine = Engine::new();
        let book1 = book(vec!["<html><body><p>港町の朝</p></body></html>"], true);
        let base = engine.layout(&book1, &small_settings()).unwrap();
        let spaced_settings = LayoutSettings {
            letter_spacing: 10.0,
            ..small_settings()
        };
        let spaced = engine.layout(&book1, &spaced_settings).unwrap();
        let y_of =
            |pages: &[Page], ch: char| glyphs(&pages[0]).iter().find(|g| g.ch == ch).unwrap().y;
        // Second glyph sits one spacing lower than without.
        let diff = y_of(&spaced, '町') - y_of(&base, '町');
        assert!((diff - 10.0).abs() < 1.0, "diff {diff}");
    }

    #[test]
    fn multi_column_balances_lines() {
        // Horizontal column-count: 2 splits a long block into two
        // balanced columns; glyphs appear on both halves and the
        // block takes about half the height of single-column.
        let text = "港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。".repeat(2);
        let html = format!(
            "<html><body><div class=\"cols\"><p>{text}</p></div><p>段組みの後。</p></body></html>"
        );
        let mut engine = Engine::new();
        let mut book = book(vec![&html], false);
        book.css = ".cols { column-count: 2; column-gap: 40px; }".to_string();
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        let mid = small_settings().page_width / 2.0;
        assert!(
            gs.iter().any(|g| g.ch == '港' && g.x < mid),
            "left column has text"
        );
        assert!(gs.iter().any(|g| g.x > mid), "right column has text");
        // Following paragraph starts below both columns.
        let after = gs.iter().find(|g| g.ch == '段').unwrap();
        let col_bottom = gs
            .iter()
            .filter(|g| g.char_offset < after.char_offset)
            .map(|g| g.y)
            .fold(0.0, f32::max);
        assert!(after.y > col_bottom, "after paragraph below columns");
        // column-width alone also yields columns.
        book.css = ".cols { column-width: 200px; }".to_string();
        let pages = engine.layout(&book, &small_settings()).unwrap();
        assert!(glyphs(&pages[0]).iter().any(|g| g.x > mid));
        // Vertical layout ignores multi-column (documented).
        let mut vbook = self::layout_tests::book(vec![&html], true);
        vbook.css = ".cols { column-count: 2; }".to_string();
        let pages = engine.layout(&vbook, &small_settings()).unwrap();
        assert!(!pages.is_empty());
    }

    #[test]
    fn english_justify_widens_spaces_not_letters() {
        // Justified Latin text: lines break at spaces, slack goes
        // into word spaces, and letters inside a word keep their
        // natural spacing.
        let mut engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p class=\"j\">The harbour town woke before dawn, and the market voices carried across the quiet water while fishing boats slipped out with the tide toward the island.</p></body></html>"],
            false,
        );
        book.css = ".j { text-align: justify; text-indent: 0; }".to_string();
        let settings = small_settings();
        let pages = engine.layout(&book, &settings).unwrap();
        let gs = glyphs(&pages[0]);
        // No word is split across rows: consecutive letters of
        // "harbour" share a y.
        let word: Vec<&&GlyphPlacement> = gs
            .iter()
            .filter(|g| (4..11).contains(&g.char_offset))
            .collect();
        assert_eq!(word.len(), 7);
        assert!(word.iter().all(|g| (g.y - word[0].y).abs() < 1.0));
        // Letters inside the word are not stretched: each step is
        // about one glyph advance (well under a full em).
        for pair in word.windows(2) {
            assert!(
                pair[1].x - pair[0].x < settings.font_size * 0.9,
                "letter spacing stretched: {} -> {}",
                pair[0].x,
                pair[1].x
            );
        }
        // First (justified) row reaches near the right margin.
        let first_y = gs[0].y;
        let right = gs
            .iter()
            .filter(|g| (g.y - first_y).abs() < 1.0)
            .map(|g| g.x + g.cell_w)
            .fold(0.0, f32::max);
        let text_right = settings.page_width - settings.margin;
        assert!(
            right > text_right - settings.font_size,
            "justified row right edge {right}, text right {text_right}"
        );
    }

    #[test]
    fn missing_glyphs_become_replacement_not_blank() {
        // Symbols/emoji fall back to system fonts via cosmic-text;
        // characters no font has (here a noncharacter) must not
        // become blank .notdef gaps.
        let mut engine = Engine::new();
        let book = book(
            vec!["<html><body><p>記号★🚢🎉🐱😀と不足\u{10fffe}の確認。</p></body></html>"],
            false,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        let gs = glyphs(&pages[0]);
        assert!(
            gs.iter()
                .filter(|g| !g.ch.is_whitespace())
                .all(|g| g.glyph_id != 0),
            "no .notdef glyphs: {:?}",
            gs.iter().map(|g| (g.ch, g.glyph_id)).collect::<Vec<_>>()
        );
        // The star comes from a fallback font or the base font,
        // either way it has a real glyph.
        assert!(gs.iter().any(|g| g.ch == '★' && g.glyph_id != 0));
    }

    /// 巻物の帯は長い軸が 200 万 px だが、字の大きさの上限は、頼まれた設定のページの大きさで決まる。
    #[test]
    fn a_scroll_caps_the_font_size_by_the_page_not_the_strip() {
        let mut book = book(
            vec!["<html><body><p>あいうえお</p><h1>かきくけこ</h1></body></html>"],
            false,
        );
        book.css = "p { font-size: 30000px } h1 { font: 90000px/2 serif }".to_string();
        let settings = LayoutSettings {
            page_width: 600.0,
            page_height: 800.0,
            ..LayoutSettings::default()
        };
        let mut engine = Engine::new();
        for (mode, writing_mode) in [
            (ScrollMode::Flow, WritingMode::Horizontal),
            (ScrollMode::Flow, WritingMode::Vertical),
            (ScrollMode::Stacked, WritingMode::Horizontal),
        ] {
            let settings = LayoutSettings {
                writing_mode: Some(writing_mode),
                ..settings.clone()
            };
            let page = engine
                .layout_chapter_scroll(&book, 0, &settings, mode)
                .unwrap();
            let largest = glyphs(&page)
                .iter()
                .map(|g| g.font_size)
                .fold(0.0, f32::max);
            assert!(
                largest > 0.0 && largest <= 800.0,
                "{mode:?} {writing_mode:?}: {largest}"
            );
        }
        // The pages of the same book come out at the same cap.
        let pages = engine.layout_chapter(&book, 0, &settings).unwrap();
        let paged_largest = pages
            .iter()
            .flat_map(glyphs)
            .map(|g| g.font_size)
            .fold(0.0, f32::max);
        assert_eq!(paged_largest, 800.0);
    }

    #[test]
    fn scroll_layout_is_one_continuous_page() {
        let text = "海が見えた。船はゆっくりと岸を離れ、波の音が近づいてくる。".repeat(30);
        let book = Book {
            title: "作例".to_string(),
            vertical: true,
            chapters: vec![Chapter {
                href: "chap.xhtml".to_string(),
                xhtml: format!("<html><body><p>{text}</p></body></html>"),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut engine = Engine::new();
        let settings = LayoutSettings::default();
        let paged = engine.layout_chapter(&book, 0, &settings).unwrap();
        assert!(paged.len() > 1, "chapter spans pages when paged");
        let scroll = engine
            .layout_chapter_scroll(&book, 0, &settings, ScrollMode::Flow)
            .unwrap();
        assert!(scroll.vertical);
        assert_eq!(scroll.char_start, CharOffset::new(0));
        assert!(scroll.char_end >= paged.last().unwrap().char_end);
        // Continuous strip: wider than one page, glyphs inside.
        assert!(scroll.width > settings.page_width, "{}", scroll.width);
        assert_eq!(scroll.height, settings.page_height);
        assert!(scroll.items.iter().all(|item| match item {
            DisplayItem::Glyph(g) => g.x >= 0.0 && g.x + g.cell_w <= scroll.width + 1.0,
            _ => true,
        }));
        // Horizontal scroll grows downward.
        let horizontal = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            ..LayoutSettings::default()
        };
        let scroll_h = engine
            .layout_chapter_scroll(&book, 0, &horizontal, ScrollMode::Flow)
            .unwrap();
        assert!(!scroll_h.vertical);
        assert!(
            scroll_h.height > settings.page_height,
            "{}",
            scroll_h.height
        );
        assert_eq!(scroll_h.width, settings.page_width);
        // Stacked vertical scroll: page width, grows downward,
        // later text below earlier text.
        let stacked = engine
            .layout_chapter_scroll(&book, 0, &settings, ScrollMode::Stacked)
            .unwrap();
        assert!(stacked.vertical);
        assert_eq!(stacked.width, settings.page_width);
        assert!(stacked.height > settings.page_height, "{}", stacked.height);
        assert!(stacked.items.iter().all(|item| match item {
            DisplayItem::Glyph(g) => g.x >= 0.0 && g.x + g.cell_w <= stacked.width + 1.0,
            _ => true,
        }));
        let first_y = stacked.items.iter().find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.y),
            _ => None,
        });
        let last_y = stacked.items.iter().rev().find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.y),
            _ => None,
        });
        assert!(last_y > first_y, "{first_y:?} -> {last_y:?}");
    }

    #[test]
    fn left_ruby_and_hanging_indent_positions() {
        // Left ruby sits left of its base in vertical writing.
        let book1 = book(
            vec!["<html><body><p>港<ruby style=\"ruby-position: under\">町<rt>まち</rt></ruby>の朝</p></body></html>"],
            true,
        );
        let mut engine = Engine::new();
        let settings = earlier_default_settings();
        let pages = engine.layout_chapter(&book1, 0, &settings).unwrap();
        let glyphs: Vec<&GlyphPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        let base = glyphs.iter().find(|g| g.ch == '町').unwrap();
        let rt = glyphs.iter().find(|g| g.annotation).unwrap();
        assert!(rt.x < base.x, "left ruby {} vs base {}", rt.x, base.x);

        // Hanging indent: first column starts at 2em, wrapped
        // columns at 4em (margin 90, font 42).
        let text = "港の朝は早い。".repeat(30);
        let book2 = book(
            vec![&format!(
                "<html><body><p style=\"margin-inline-start: 4em; text-indent: -2em\">{text}</p></body></html>"
            )],
            true,
        );
        let pages = engine.layout_chapter(&book2, 0, &settings).unwrap();
        let mut glyphs: Vec<&GlyphPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if !g.annotation => Some(g),
                _ => None,
            })
            .collect();
        glyphs.sort_by_key(|g| g.char_offset);
        let first = glyphs[0];
        assert!((first.y - 174.0).abs() < 2.0, "first y {}", first.y);
        let wrapped_min_y = glyphs
            .iter()
            .filter(|g| g.x < first.x - 10.0)
            .map(|g| g.y)
            .fold(f32::INFINITY, f32::min);
        assert!(
            (wrapped_min_y - 258.0).abs() < 2.0,
            "wrapped y {wrapped_min_y}"
        );
    }

    #[test]
    fn parallel_layout_matches_serial() {
        // Whole-book layout on worker threads (cloned font
        // database per worker) must produce the identical
        // display list, font IDs included, as serial layout.
        let para = "港町の路地を歩く場面を重ねていく。朝の光が窓から差し込んでいた。";
        let chapters: Vec<String> = (0..6)
            .map(|i| {
                format!(
                    "<html><body><h1>第{}章</h1><p>{}</p></body></html>",
                    i + 1,
                    para.repeat(60)
                )
            })
            .collect();
        let refs: Vec<&str> = chapters.iter().map(|c| c.as_str()).collect();
        let book = book(refs, true);

        let serial_settings = small_settings();
        let mut engine = Engine::builder().max_layout_threads(1).build();
        let serial = engine.layout(&book, &serial_settings).unwrap();

        let parallel_settings = small_settings();
        let mut engine = Engine::builder().max_layout_threads(4).build();
        let parallel = engine.layout(&book, &parallel_settings).unwrap();
        // Second run comes from the chapter cache.
        let parallel_cached = engine.layout(&book, &parallel_settings).unwrap();

        let fingerprint = |pages: &[Page]| {
            pages
                .iter()
                .map(|page| {
                    (
                        page.chapter_index,
                        page.char_start,
                        page.char_end,
                        page.items
                            .iter()
                            .map(|item| match item {
                                DisplayItem::Glyph(g) => format!(
                                    "g{:?}/{}/{}/{:.2}/{:.2}",
                                    g.font_id, g.glyph_id, g.ch, g.x, g.y
                                ),
                                DisplayItem::Rect(r) => {
                                    format!(
                                        "r{:.2}/{:.2}/{:.2}/{:.2}",
                                        r.rect.x, r.rect.y, r.rect.width, r.rect.height
                                    )
                                }
                                DisplayItem::Image(img) => {
                                    format!("i{:.2}/{:.2}", img.rect.x, img.rect.y)
                                }
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(fingerprint(&serial), fingerprint(&parallel));
        assert_eq!(fingerprint(&parallel), fingerprint(&parallel_cached));
        assert!(serial.len() > 6, "pages {}", serial.len());
    }

    #[test]
    fn layout_chapter_matches_whole_book() {
        // Per-chapter layout concatenated equals whole-book layout,
        // so callers can cache chapters independently.
        let mut engine = Engine::new();
        let long = "港町の路地を歩く場面を重ねていく。".repeat(10);
        let book = book(
            vec![
                "<html><body><p>第一章の本文。</p></body></html>",
                &format!("<html><body><p>{long}</p></body></html>"),
                "<html><body><p>第三章の本文。</p></body></html>",
            ],
            true,
        );
        let settings = small_settings();
        let whole = engine.layout(&book, &settings).unwrap();
        let mut joined: Vec<Page> = Vec::new();
        for i in 0..book.chapters.len() {
            joined.extend(engine.layout_chapter(&book, i, &settings).unwrap());
        }
        assert_eq!(joined.len(), whole.len());
        for (a, b) in joined.iter().zip(&whole) {
            assert_eq!(a.chapter_index, b.chapter_index);
            assert_eq!(a.char_start, b.char_start);
            assert_eq!(a.char_end, b.char_end);
            assert_eq!(a.items.len(), b.items.len());
        }
        assert!(engine
            .layout_chapter(&book, 99, &settings)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn empty_and_broken_chapters_do_not_panic() {
        let mut engine = Engine::new();
        let book = book(
            vec![
                "<html><body></body></html>",
                "not xml at all <<<",
                "<html><body><p>未閉鎖の段落",
            ],
            true,
        );
        let pages = engine.layout(&book, &small_settings()).unwrap();
        assert!(!pages.is_empty());
    }
}

#[cfg(test)]
mod fuzz_tests {
    use super::*;

    /// Deterministic xorshift64* so failures reproduce.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    fn mutate(rng: &mut Rng, data: &mut Vec<u8>) {
        for _ in 0..1 + rng.below(24) {
            if data.is_empty() {
                break;
            }
            match rng.below(4) {
                0 => {
                    let i = rng.below(data.len());
                    data[i] = rng.next() as u8;
                }
                1 => {
                    let i = rng.below(data.len());
                    data.insert(i, rng.next() as u8);
                }
                2 => {
                    let i = rng.below(data.len());
                    data.remove(i);
                }
                _ => {
                    let keep = rng.below(data.len());
                    data.truncate(keep);
                }
            }
        }
    }

    const XHTML: &str = r#"<html><head><title>t</title></head><body>
        <h1 id="top">見出し</h1>
        <p class="lead">本文<ruby>漢字<rt>かんじ</rt></ruby>と<a href="chap2.xhtml#sea">リンク</a>。</p>
        <table><tr><th colspan="2">便</th></tr><tr><td rowspan="2">島</td><td>7時</td></tr></table>
        <p><img src="img/a.png" alt="絵"/><svg width="10" height="10"><text>字</text></svg></p>
        <ul><li>項目</li></ul><blockquote><p>引用&amp;注釈&#x6d77;</p></blockquote>
        </body></html>"#;
    const CSS: &str = r#"
        html { writing-mode: vertical-rl; }
        p.lead { text-indent: 2em; color: #123456; }
        div > p span.x { font-size: 0.9em; float: right; column-count: 2; }
        @font-face { font-family: "F"; src: url(fonts/f.ttf); font-weight: 100 900; }
        @media print { p { margin: 1em; } }
    "#;

    #[cfg(feature = "aozora")]
    #[test]
    fn stricter_limits_bound_the_cache_and_text_books() {
        let chapter = |n: usize| Chapter {
            href: format!("c{n}.xhtml"),
            xhtml: format!("<html><body><p>本文{n}</p></body></html>"),
            linear: true,
            ..Default::default()
        };
        let book = Book {
            chapters: vec![chapter(0), chapter(1), chapter(2)],
            ..Default::default()
        };
        let mut engine = Engine::builder()
            .limits(
                Limits::default()
                    .with_max_cached_chapters(1)
                    .with_max_text_bytes(8),
            )
            .build();
        let settings = LayoutSettings::default();
        for chapter in 0..book.chapters.len() {
            engine.layout_chapter(&book, chapter, &settings).unwrap();
            assert!(engine.stats().cached_chapters <= 1);
        }
        assert!(book.chapters.len() >= 2);
        assert_eq!(engine.limits().max_cached_chapters(), 1);
        // a text book above the limit is refused, one below it is not
        let err = engine
            .open_bytes(b"# 0123456789", Format::Aozora)
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::LimitExceeded);
        assert!(engine.open_bytes(b"# a", Format::Aozora).is_ok());
        // the same limit holds when the book is opened by path
        let dir = std::env::temp_dir().join(format!("hayate-text-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (big, small) = (dir.join("big.txt"), dir.join("small.txt"));
        std::fs::write(&big, "# 0123456789").unwrap();
        std::fs::write(&small, "# a").unwrap();
        type Opener = fn(&mut Engine, &std::path::Path) -> Result<Book>;
        let openers: [Opener; 2] = [
            |engine, path| engine.open_book(path),
            |engine, path| engine.open_book_with_options(path, &OpenOptions::default()),
        ];
        for open in openers {
            assert_eq!(
                open(&mut engine, &big).unwrap_err().kind(),
                ErrorKind::LimitExceeded
            );
            assert!(open(&mut engine, &small).is_ok());
            assert!(open(&mut Engine::new(), &big).is_ok());
        }
        std::fs::remove_file(&big).ok();
        std::fs::remove_file(&small).ok();
        std::fs::remove_dir(&dir).ok();
        // PDF and PDB bytes get the size limit the path side has
        // (without the `mobi` feature a PDB is `Unsupported` whatever its size)
        #[cfg(feature = "mobi")]
        {
            let too_big_pdb = vec![0u8; 128 * 1024 * 1024 + 1];
            assert_eq!(
                engine
                    .open_bytes(&too_big_pdb, Format::Pdb)
                    .unwrap_err()
                    .kind(),
                ErrorKind::LimitExceeded
            );
        }
        // (without the `pdf` feature a PDF is `Unsupported` whatever its size)
        #[cfg(feature = "pdf")]
        {
            let too_big_pdf = vec![0u8; 512 * 1024 * 1024 + 1];
            assert_eq!(
                engine
                    .open_bytes(&too_big_pdf, Format::Pdf)
                    .unwrap_err()
                    .kind(),
                ErrorKind::LimitExceeded
            );
        }
        let fresh = Engine::new();
        assert_eq!(fresh.stats(), EngineStats::default());
        assert_eq!(fresh.limits(), &Limits::default());
    }

    #[test]
    fn a_book_opened_elsewhere_gets_its_embedded_fonts_at_layout() {
        let font = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/HayateTestSerif.ttf"
        ))
        .unwrap();
        let mut book = Book {
            title: "f".to_string(),
            chapters: vec![Chapter {
                href: "c.xhtml".to_string(),
                xhtml: "<html><body><p class=\"e\">あい</p></body></html>".to_string(),
                linear: true,
                ..Default::default()
            }],
            css_files: vec![(
                "s.css".to_string(),
                "@font-face { font-family: \"Emb\"; src: url(f.ttf); } p.e { font-family: Emb; }"
                    .to_string(),
            )],
            ..Default::default()
        };
        book.fonts.insert("f.ttf".to_string(), font);
        // `Book` fields are private to the crate, so a test here builds
        // the book directly instead of opening a file; the engine never
        // saw it through `open_book`.
        let mut engine = Engine::new();
        assert!(engine.font_aliases.is_empty());
        engine.layout(&book, &LayoutSettings::default()).unwrap();
        assert_eq!(engine.font_aliases.len(), 1);
        assert_eq!(engine.fonts_registered_for.len(), 1);
        // Later layouts and chapters do not register it again.
        engine.layout(&book, &LayoutSettings::default()).unwrap();
        engine
            .layout_chapter(&book, 0, &LayoutSettings::default())
            .unwrap();
        assert_eq!(engine.font_aliases.len(), 1);
        assert_eq!(engine.fonts_registered_for.len(), 1);
    }

    /// 字体を 1 つも持たない `Engine`。テストでは `build` が必ず小さな字体を登録するので、外す。
    fn engine_without_fonts() -> Engine {
        let engine = Engine::builder().system_fonts(false).build();
        let ids: Vec<_> = engine
            .fonts
            .lock()
            .system
            .db()
            .faces()
            .map(|f| f.id)
            .collect();
        for id in ids {
            engine.fonts.lock().system.db_mut().remove_face(id);
        }
        engine
    }

    /// 字体を埋め込んだ本を、`Book` を直接作って返す（`Book` の欄はこのクレートの外から作れない）。
    fn book_with_embedded_font() -> Book {
        let font = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/HayateTestSerif.ttf"
        ))
        .unwrap();
        let mut book = Book {
            title: "f".to_string(),
            chapters: vec![Chapter {
                href: "c.xhtml".to_string(),
                xhtml: "<html><body><p class=\"e\">あいうえお</p></body></html>".to_string(),
                linear: true,
                ..Default::default()
            }],
            css_files: vec![(
                "s.css".to_string(),
                "@font-face { font-family: \"Emb\"; src: url(f.ttf); } p.e { font-family: Emb; }"
                    .to_string(),
            )],
            ..Default::default()
        };
        book.fonts.insert("f.ttf".to_string(), font);
        book
    }

    #[test]
    fn a_book_with_its_own_fonts_is_typeset_on_an_engine_without_system_fonts() {
        let book = book_with_embedded_font();
        let settings = LayoutSettings::default();

        // 字体の無い `Engine` は、本の字体を登録してから字体を数えるので、組める。
        let mut engine = engine_without_fonts();
        assert!(!engine.has_fonts());
        let whole = engine.layout(&book, &settings).expect("本の字体で組める");
        assert!(!whole.is_empty());
        assert!(engine.has_fonts());

        // 章ごとに組む道も同じ（別の `Engine` で、最初の呼び出しが章ごとの組版）。
        let mut by_chapter = engine_without_fonts();
        let chapter = by_chapter
            .layout_chapter(&book, 0, &settings)
            .expect("本の字体で組める");
        assert_eq!(format!("{chapter:?}"), format!("{whole:?}"));

        // 先に字体を登録しておいた `Engine`（`Engine::open_bytes` が本を開くときの状態）と、同じページ列になる。
        let mut registered = engine_without_fonts();
        registered.ensure_book_fonts(&book);
        let pages = registered.layout(&book, &settings).unwrap();
        assert_eq!(format!("{pages:?}"), format!("{whole:?}"));

        // 範囲外の章は、字体を登録した後で数えるので、空の結果になる。
        let mut out_of_range = engine_without_fonts();
        assert!(out_of_range
            .layout_chapter(&book, 9, &settings)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_book_without_fonts_still_fails_with_no_fonts_on_an_engine_without_system_fonts() {
        let mut book = book_with_embedded_font();
        book.fonts.clear();
        let mut engine = engine_without_fonts();
        let settings = LayoutSettings::default();
        assert_eq!(
            engine.layout(&book, &settings).unwrap_err().kind(),
            ErrorKind::NoFonts
        );
        assert_eq!(
            engine
                .layout_chapter(&book, 0, &settings)
                .unwrap_err()
                .kind(),
            ErrorKind::NoFonts
        );
    }

    #[test]
    fn mutated_xhtml_and_css_never_panic() {
        let mut rng = Rng(0x0123_4567_89ab_cdef);
        let mut engine = Engine::new();
        for _ in 0..300 {
            let mut xhtml = XHTML.as_bytes().to_vec();
            mutate(&mut rng, &mut xhtml);
            let xhtml = String::from_utf8_lossy(&xhtml).into_owned();
            let parsed = html::parse_chapter(&xhtml, "OEBPS/chap1.xhtml");
            let _ = parsed.plain_text.chars().count();

            let mut css = CSS.as_bytes().to_vec();
            mutate(&mut rng, &mut css);
            let css = String::from_utf8_lossy(&css).into_owned();
            let sheet = css::StyleSheet::parse(&css);
            let ctx = css::ResolveContext {
                root_font_size: 42.0,
                page_width: 1200.0,
                page_height: 1600.0,
                font_size_cap: 1600.0,
                line_height: 1.8,
                root_line_height: 1.8,
            };
            for block in &parsed.blocks {
                let _ = sheet.resolve_path(&block.path, &ctx);
            }

            // Layout the mutated pair: must terminate without panic.
            let book = Book {
                title: String::new(),
                chapters: vec![Chapter {
                    href: "OEBPS/chap1.xhtml".to_string(),
                    xhtml,
                    linear: true,
                    ..Default::default()
                }],
                vertical: rng.below(2) == 0,
                css,
                css_files: Vec::new(),
                fonts: Default::default(),
                images: Default::default(),
                toc: Vec::new(),
                metadata: Default::default(),
                cover: None,
                fixed_layout: false,
                ..Default::default()
            };
            let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
            assert!(!pages.is_empty());
            let _ = search_book(&book, "漢字", &SearchOptions::default()).unwrap_or_default();
        }
    }

    #[test]
    fn mutated_epub_bytes_never_panic() {
        use std::io::Write;
        // A minimal valid EPUB to mutate.
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("META-INF/container.xml", opts).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
            zip.start_file("content.opf", opts).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#).unwrap();
            zip.start_file("chap1.xhtml", opts).unwrap();
            zip.write_all(XHTML.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!("hayate-fuzz-{}.epub", std::process::id()));
        let mut rng = Rng(0xfedc_ba98_7654_3210);
        let mut engine = Engine::new();
        for _ in 0..200 {
            let mut data = buf.clone();
            mutate(&mut rng, &mut data);
            std::fs::write(&path, &data).unwrap();
            // Ok or Err are both fine; panic/hang is not.
            if let Ok(book) = engine.open_book(&path) {
                let _ = engine.layout(&book, &LayoutSettings::default()).unwrap();
            }
        }
        // Pure random bytes too.
        for _ in 0..50 {
            let data: Vec<u8> = (0..rng.below(4096)).map(|_| rng.next() as u8).collect();
            std::fs::write(&path, &data).unwrap();
            let _ = engine.open_book(&path);
        }
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn mutated_book_formats_never_panic() {
        // Every container/format parser gets mutated and
        // truncated self-generated seeds. Opening may fail;
        // panicking, hanging, or producing an unbounded book
        // may not. Layout uses a small page so a book that
        // does open is also typeset.
        let seeds: Vec<(&str, Vec<u8>)> = vec![
            (
                "mobi",
                include_bytes!("../tests/fixtures/sample.mobi").to_vec(),
            ),
            (
                "azw3",
                include_bytes!("../tests/fixtures/sample.azw3").to_vec(),
            ),
            (
                "azw3",
                include_bytes!("../tests/fixtures/sample-dual.azw3").to_vec(),
            ),
            (
                // HUFF/CDIC で圧縮した MOBI 6 と KF8（FDST の流れの表、EXTH 121）。
                "mobi",
                include_bytes!("../tests/fixtures/sample-huff.mobi").to_vec(),
            ),
            (
                "azw3",
                include_bytes!("../tests/fixtures/sample-huff-kf8.azw3").to_vec(),
            ),
            (
                "cb7",
                include_bytes!("../tests/fixtures/sample.cb7").to_vec(),
            ),
            (
                // LZMA2 の辞書を 4 GiB 近くと申告する 7z（展開の前に断る）。
                "cb7",
                include_bytes!("../tests/fixtures/dict-bomb.cb7").to_vec(),
            ),
            (
                // TeX の入れ子の命令（深さと作業量の上限）。
                "tex",
                format!(
                    "\\section{{x}}\n\n{}x{}\n\n\\textbf{{a}} \\emph{{b}} \\foo{{c}} *d* **e**\n",
                    "\\textbf{{".repeat(40),
                    "}}".repeat(40)
                )
                .into_bytes(),
            ),
            (
                "html",
                b"<html><head><title>t</title><style>p{color:red}</style></head><body><h1>x</h1><p>body</p></body></html>".to_vec(),
            ),
            (
                // 入れ子の深さが上限（16 段）を超える `:not(`・`:has(`。
                "html",
                format!(
                    "<html><head><style>p{}a{} {{color:red}}</style></head><body><p>x</p></body></html>",
                    ":not(:has(".repeat(20),
                    "))".repeat(20)
                )
                .into_bytes(),
            ),
            (
                // `%` の直後が多バイト文字のリンクと、上限をまたぐ長さの多バイト文字の属性。
                "html",
                format!(
                    "<html><head><title>{0}</title></head><body><p title=\"{0}\"><a href=\"%aé\">x</a></p></body></html>",
                    "あ".repeat(3000)
                )
                .into_bytes(),
            ),
            (
                // 閉じない `<style>` の繰り返しと、閉じた `<script>`・`<style>`。
                "html",
                format!(
                    "<html><head>{}</head><body><script></script><style></style><p>x</p>{}",
                    "<style>".repeat(64),
                    "<STYLE>".repeat(8)
                )
                .into_bytes(),
            ),
            (
                "md",
                "# Title\n\n[x](%aé)\n\n- item\n\n| a | b |\n|---|---|\n| 1 | 2 |\n".as_bytes().to_vec(),
            ),
            (
                "fb2",
                "<?xml version=\"1.0\"?><FictionBook><description><title-info><book-title>t</book-title></title-info></description><body><section><p>body</p></section></body></FictionBook>".as_bytes().to_vec(),
            ),
            (
                "txt",
                "題名\n著者\n\n本文《よみ》です。［＃改ページ］\n次の章。".as_bytes().to_vec(),
            ),
            (
                "pdf",
                b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 31 >>\nstream\nBT 72 720 Td (Hello) Tj ET\nendstream\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n".to_vec(),
            ),
            (
                // 目次の項目が自分を指す循環。
                "pdf",
                b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 31 >>\nstream\nBT 72 720 Td (Hello) Tj ET\nendstream\nendobj\n7 0 obj\n<< /Type /Outlines /First 8 0 R >>\nendobj\n8 0 obj\n<< /First 8 0 R /Next 8 0 R >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n".to_vec(),
            ),
            ("kfx", b"CONT\x00\x00\x00\x00garbage".to_vec()),
            ("cbz", b"PK\x03\x04garbage".to_vec()),
            (
                // 画像の名前だけを持つ小さな CBZ（ページ数・合計の数え方を通す）。
                "cbz",
                {
                    use std::io::Write as _;
                    let mut buf = Vec::new();
                    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
                    let opts = zip::write::SimpleFileOptions::default();
                    for name in ["ComicInfo.xml", "1.png", "2.png", "10.jpg"] {
                        zip.start_file(name, opts).unwrap();
                        zip.write_all(b"<ComicInfo><Title>t</Title></ComicInfo>")
                            .unwrap();
                    }
                    zip.finish().unwrap();
                    buf
                },
            ),
            ("pdb", b"garbage".to_vec()),
            ("lit", b"ITOLITLSgarbage".to_vec()),
            (
                "rtf",
                r"{\rtf1\ansi {\info{\title t}}\pard body\par\trowd\cellx3000\cellx6000\intbl a\cell b\cell\row {\pict\pngblip 89504e47}\par}".as_bytes().to_vec(),
            ),
            ("docx", b"PK\x03\x04garbage".to_vec()),
            ("odt", b"PK\x03\x04garbage".to_vec()),
            ("xps", b"PK\x03\x04garbage".to_vec()),
            (
                "mhtml",
                b"MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/html\r\n\r\n<html><body><p>body</p></body></html>\r\n--B--\r\n".to_vec(),
            ),
            (
                "warc",
                b"WARC/1.0\r\nWARC-Type: response\r\nContent-Type: application/http\r\nContent-Length: 60\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<html><body>x</body></html>\r\n\r\n".to_vec(),
            ),
            ("chm", b"ITSFgarbage".to_vec()),
        ];
        let settings = LayoutSettings {
            page_width: 400.0,
            page_height: 600.0,
            margin: 40.0,
            font_size: 28.0,
            ..LayoutSettings::default()
        };
        let mut engine = Engine::builder().max_layout_threads(1).build();
        let mut rng = Rng(0x5eed_5eed_5eed_5eed);
        for (index, (ext, seed)) in seeds.iter().enumerate() {
            let path = std::env::temp_dir()
                .join(format!("hayate-fuzz-{}-{index}.{ext}", std::process::id()));
            // Truncations at a spread of lengths.
            for keep in (0..=seed.len()).step_by((seed.len() / 16).max(1)) {
                std::fs::write(&path, &seed[..keep]).unwrap();
                if let Ok(book) = engine.open_book(&path) {
                    assert!(book.chapters.len() <= 5_000);
                    let _ = engine.layout(&book, &settings).unwrap();
                }
            }
            for _ in 0..80 {
                let mut data = seed.clone();
                mutate(&mut rng, &mut data);
                std::fs::write(&path, &data).unwrap();
                match engine.open_book(&path) {
                    Ok(book) => {
                        assert!(book.chapters.len() <= 5_000);
                        let pages = engine.layout(&book, &settings).unwrap();
                        assert!(pages.len() <= 100_000);
                        // 公開の入口は panic を戻り値や知らせにして返すので、
                        // 見逃さないように、章が落ちた知らせが無いことを調べる。
                        let failed: Vec<_> = engine
                            .take_layout_warnings()
                            .into_iter()
                            .filter(|w| w.kind == LayoutWarningKind::ChapterFailed)
                            .collect();
                        assert!(failed.is_empty(), "{ext} #{index}: {failed:?}");
                    }
                    Err(e) if e.kind() == ErrorKind::Panicked => {
                        panic!("{ext} #{index}: 開く処理で panic した: {e}")
                    }
                    Err(_) => {}
                }
            }
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn woff_expansion_bomb_is_rejected_from_directory() {
        // One table declaring a 1 GiB original length.
        let mut data = vec![0u8; 44 + 20];
        data[0..4].copy_from_slice(b"wOFF");
        data[12..14].copy_from_slice(&1u16.to_be_bytes());
        let dir = 44;
        data[dir..dir + 4].copy_from_slice(b"glyf");
        data[dir + 4..dir + 8].copy_from_slice(&64u32.to_be_bytes());
        data[dir + 8..dir + 12].copy_from_slice(&4u32.to_be_bytes());
        data[dir + 12..dir + 16].copy_from_slice(&(1024 * 1024 * 1024u32).to_be_bytes());
        assert!(decode_woff(&data).is_none());
    }

    #[test]
    fn woff_with_thousands_of_tables_is_decoded_without_overflow() {
        for num_tables in [4095usize, 4096, 8192, 65_535] {
            let mut data = vec![0u8; 44 + num_tables * 20];
            data[0..4].copy_from_slice(b"wOFF");
            data[12..14].copy_from_slice(&(num_tables as u16).to_be_bytes());
            for i in 0..num_tables {
                let dir = 44 + i * 20;
                data[dir..dir + 4].copy_from_slice(&(i as u32).to_be_bytes());
                data[dir + 4..dir + 8].copy_from_slice(&64u32.to_be_bytes());
            }
            // 空の表だけなので、組み直せる（桁あふれで落ちないことを確かめる）。
            assert!(decode_woff(&data).is_some(), "{num_tables} tables");
        }
    }

    #[test]
    fn woff2_declared_size_bomb_is_rejected() {
        let mut data = vec![0u8; 48];
        data[0..4].copy_from_slice(b"wOF2");
        data[16..20].copy_from_slice(&(1024 * 1024 * 1024u32).to_be_bytes());
        assert!(decode_woff2(&data).is_none());
    }

    #[test]
    fn search_hits_are_capped() {
        let book = Book {
            title: String::new(),
            chapters: vec![Chapter {
                href: "chap.xhtml".to_string(),
                xhtml: format!("<html><body><p>{}</p></body></html>", "あ".repeat(50_000)),
                linear: true,
                ..Default::default()
            }],
            vertical: false,
            css: String::new(),
            css_files: Vec::new(),
            fonts: Default::default(),
            images: Default::default(),
            toc: Vec::new(),
            metadata: Default::default(),
            cover: None,
            fixed_layout: false,
            ..Default::default()
        };
        assert_eq!(
            search_book(&book, "あ", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            10_000
        );
    }
}

#[cfg(test)]
mod linear_tests {
    use super::*;

    #[test]
    fn non_linear_chapters_are_out_of_flow_but_reachable() {
        let chapter = |href: &str, text: &str, linear: bool| Chapter {
            href: href.to_string(),
            xhtml: format!("<html><body><p>{text}</p></body></html>"),
            linear,
            ..Default::default()
        };
        let book = Book {
            chapters: vec![
                chapter("c1.xhtml", "本文です", true),
                chapter("notes.xhtml", "注釈です", false),
                chapter("c2.xhtml", "続きです", true),
            ],
            ..Default::default()
        };
        let mut engine = Engine::new();
        let settings = LayoutSettings::default();
        let pages = engine.layout(&book, &settings).unwrap();
        let indices: Vec<usize> = pages.iter().map(|p| p.chapter_index).collect();
        assert!(indices.contains(&0) && indices.contains(&2));
        assert!(!indices.contains(&1));
        // Explicit layout of the auxiliary chapter still works.
        let notes = engine.layout_chapter(&book, 1, &settings).unwrap();
        assert!(!notes.is_empty());
        assert!(notes.iter().all(|p| p.chapter_index == 1));
        // Search covers the main flow only.
        assert!(search_book(&book, "注釈", &SearchOptions::default())
            .unwrap_or_default()
            .is_empty());
        assert_eq!(
            search_book(&book, "本文", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            1
        );
    }

    fn chapter(href: &str, text: &str, linear: bool) -> Chapter {
        Chapter {
            href: href.to_string(),
            xhtml: format!("<html><body><p>{text}</p></body></html>"),
            linear,
            ..Default::default()
        }
    }

    /// Chapter 1 is non-linear. Every chapter holds enough text
    /// for several pages at `small()`.
    fn flow_book() -> Book {
        let body = |c: &str| c.repeat(60);
        Book {
            chapters: vec![
                chapter("c1.xhtml", &body("本文です。"), true),
                chapter("notes.xhtml", &body("注釈です。"), false),
                chapter("c2.xhtml", &body("続きです。"), true),
                chapter("c3.xhtml", &body("終わりです。"), true),
            ],
            ..Default::default()
        }
    }

    fn small() -> LayoutSettings {
        LayoutSettings {
            page_width: 400.0,
            page_height: 400.0,
            margin: 40.0,
            font_size: 40.0,
            ..LayoutSettings::default()
        }
    }

    fn in_flow(settings: LayoutSettings) -> LayoutSettings {
        LayoutSettings {
            non_linear: NonLinear::InFlow,
            ..settings
        }
    }

    fn pages_per_chapter(pages: &[Page], chapters: usize) -> Vec<Option<usize>> {
        (0..chapters)
            .map(|i| {
                let n = pages.iter().filter(|p| p.chapter_index == i).count();
                (n > 0).then_some(n)
            })
            .collect()
    }

    #[test]
    fn default_is_out_of_flow_and_matches_explicit() {
        assert_eq!(LayoutSettings::default().non_linear, NonLinear::OutOfFlow);
        assert_eq!(SearchOptions::default().non_linear, NonLinear::OutOfFlow);
        let book = flow_book();
        let mut engine = Engine::new();
        let default_pages = engine.layout(&book, &small()).unwrap();
        let explicit = LayoutSettings {
            non_linear: NonLinear::OutOfFlow,
            ..small()
        };
        let explicit_pages = engine.layout(&book, &explicit).unwrap();
        let key = |pages: &[Page]| -> Vec<(usize, CharOffset, CharOffset)> {
            pages
                .iter()
                .map(|p| (p.chapter_index, p.char_start, p.char_end))
                .collect()
        };
        assert_eq!(key(&default_pages), key(&explicit_pages));
        assert!(default_pages.iter().all(|p| p.chapter_index != 1));
    }

    #[test]
    fn in_flow_lays_out_every_chapter_in_spine_order() {
        let book = flow_book();
        let mut engine = Engine::new();
        let out = engine.layout(&book, &small()).unwrap();
        let inside = engine.layout(&book, &in_flow(small())).unwrap();
        // Chapter order follows the spine and each chapter is contiguous.
        let order: Vec<usize> = inside.iter().map(|p| p.chapter_index).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
        let counts = pages_per_chapter(&inside, 4);
        assert!(
            counts.iter().all(|c| c.is_some_and(|n| n > 1)),
            "{counts:?}"
        );
        // The other chapters are laid out exactly as before; only
        // the non-linear chapter's pages are added.
        let notes = counts[1].unwrap();
        assert_eq!(inside.len(), out.len() + notes);
        let without_notes: Vec<_> = inside.iter().filter(|p| p.chapter_index != 1).collect();
        assert_eq!(without_notes.len(), out.len());
        for (a, b) in without_notes.iter().zip(&out) {
            assert_eq!(
                (a.chapter_index, a.char_start, a.char_end),
                (b.chapter_index, b.char_start, b.char_end)
            );
        }
    }

    #[test]
    fn in_flow_search_covers_every_chapter() {
        let book = flow_book();
        let in_flow = SearchOptions {
            non_linear: NonLinear::InFlow,
            ..SearchOptions::default()
        };
        assert!(search_book(&book, "注釈", &SearchOptions::default())
            .unwrap_or_default()
            .is_empty());
        let hits = search_book(&book, "注釈", &in_flow).unwrap();
        assert_eq!(hits.len(), 60);
        assert!(hits.iter().all(|h| h.position.chapter_index == 1));
        // Hits come in spine order across the whole book.
        let all = search_book(&book, "です", &in_flow).unwrap();
        let chapters: Vec<usize> = all.iter().map(|h| h.position.chapter_index).collect();
        assert!(chapters.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(all.len(), 240);
        assert_eq!(
            search_book(&book, "です", &SearchOptions::default())
                .unwrap_or_default()
                .len(),
            180
        );
        // A chapter window still applies.
        let window = SearchOptions {
            chapter_start: 1,
            chapter_end: Some(2),
            ..in_flow
        };
        assert_eq!(search_book(&book, "です", &window).unwrap().len(), 60);
    }

    #[test]
    fn in_flow_progress_counts_the_non_linear_chapter() {
        let book = flow_book();
        let mut engine = Engine::new();
        let settings = in_flow(small());
        let pages = engine.layout(&book, &settings).unwrap();
        let total = pages.len();
        for (page_index, page) in pages.iter().enumerate() {
            let progress = reading::reading_progress_with(
                &book,
                BookPosition::new(page.chapter_index, page.char_start),
                Some(&pages),
                NonLinear::InFlow,
            );
            assert_eq!(progress.page_index, Some(page_index));
            assert_eq!(progress.total_pages, Some(total));
            assert_eq!(progress.remaining_pages, Some(total - 1 - page_index));
        }
        // Character totals count the non-linear chapter too.
        let chars = |i: usize| html::chapter_plain_text(&book.chapters[i]).chars().count();
        let all: usize = (0..4).map(chars).sum();
        let at_notes = reading::reading_progress_with(
            &book,
            BookPosition::new(1, CharOffset::new(10)),
            Some(&pages),
            NonLinear::InFlow,
        );
        assert_eq!(at_notes.total_chars, all);
        assert_eq!(at_notes.chars_before, chars(0) + 10);
        let last = reading::reading_progress_with(
            &book,
            BookPosition::new(3, CharOffset::new(0)),
            Some(&pages),
            NonLinear::InFlow,
        );
        assert_eq!(last.chars_before, chars(0) + chars(1) + chars(2));
        // The default counts the main flow only, and
        // `reading_progress` keeps doing so.
        let default =
            reading::reading_progress(&book, BookPosition::new(3, CharOffset::new(0)), None);
        assert_eq!(default.total_chars, all - chars(1));
        assert_eq!(default.chars_before, chars(0) + chars(2));
        let notes_default =
            reading::reading_progress(&book, BookPosition::new(1, CharOffset::new(10)), None);
        assert_eq!(notes_default.chars_before, chars(0));
    }

    #[test]
    fn page_labels_count_across_the_non_linear_chapter_in_flow() {
        let book = flow_book();
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &in_flow(small())).unwrap();
        let labels = reading::page_labels(&book, &pages);
        let numbers: Vec<String> = labels.iter().map(|l| l.label.clone()).collect();
        let expected: Vec<String> = (1..=pages.len()).map(|n| n.to_string()).collect();
        assert_eq!(numbers, expected);
    }

    #[test]
    fn changing_non_linear_never_reuses_layouts() {
        let book = flow_book();
        let mut engine = Engine::new();
        let out = small();
        let inside = in_flow(small());
        assert_ne!(
            cache::settings_cache_key(&out),
            cache::settings_cache_key(&inside)
        );
        // Persisted page boundaries made under one value are
        // refused under the other.
        let out_pages = engine.layout(&book, &out).unwrap();
        let saved = cache::PaginationCache::from_pages(&book, &out, &out_pages);
        assert!(saved.matches(&book, &out));
        assert!(!saved.matches(&book, &inside));
        assert_eq!(
            saved.check(&book, &inside),
            Err(cache::CacheError::Mismatch)
        );
        // The in-memory per-chapter cache is split as well.
        let before = engine.cached_chapter_count();
        let in_pages = engine.layout(&book, &inside).unwrap();
        assert!(engine.cached_chapter_count() > before);
        assert!(in_pages.len() > out_pages.len());
        let restored = cache::PaginationCache::from_pages(&book, &inside, &in_pages);
        assert!(restored.matches(&book, &inside));
        assert!(!restored.matches(&book, &out));
    }

    #[test]
    fn out_of_flow_key_is_the_default_and_in_flow_differs() {
        // `OutOfFlow` is written into the key as nothing at all, so the
        // value for the default settings does not depend on the setting
        // (its fixed value is pinned in `cache::tests`).
        let default = LayoutSettings::default();
        let mut explicit = default.clone();
        explicit.non_linear = NonLinear::OutOfFlow;
        assert_eq!(
            cache::settings_cache_key(&default),
            cache::settings_cache_key(&explicit)
        );
        explicit.non_linear = NonLinear::InFlow;
        assert_ne!(
            cache::settings_cache_key(&default),
            cache::settings_cache_key(&explicit)
        );
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    fn book_with(body: &str, css: &str) -> Book {
        Book {
            chapters: vec![Chapter {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>"),
                linear: true,
                ..Default::default()
            }],
            css: css.to_string(),
            css_files: vec![("s.css".to_string(), css.to_string())],
            ..Book::default()
        }
    }

    fn page_text(pages: &[Page]) -> String {
        pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if !g.annotation => Some(g.ch),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn scripted_book_text_still_readable() {
        // Scripting is out of scope by design (no WebView), but
        // a scripted book's static text must typeset and the
        // script body must not leak into the page.
        let book = book_with(
            "<p>本文です</p><script>alert('x'); document.write('注入')</script><p>続きです</p>",
            "",
        );
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let text = page_text(&pages);
        assert!(text.contains("本文です"), "{text}");
        assert!(text.contains("続きです"), "{text}");
        assert!(!text.contains("alert"), "{text}");
        assert!(!text.contains("注入"), "{text}");
    }

    #[test]
    fn css_display_none_and_transform_and_page_break() {
        let book = book_with(
            "<p>見える</p><p class=\"gone\">消える</p><p class=\"up\">abc</p><p class=\"pb\">次ページ</p>",
            ".gone{display:none} .up{text-transform:uppercase} .pb{page-break-before:always}",
        );
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let text = page_text(&pages);
        assert!(text.contains("見える"), "{text}");
        assert!(!text.contains("消える"), "{text}");
        assert!(text.contains("ABC"), "{text}");
        assert!(pages.len() >= 2, "page-break-before must split");
        assert!(page_text(&pages[pages.len() - 1..]).contains("次ページ"));
    }

    #[test]
    fn xhtml_elements_fallbacks() {
        let book = book_with(
            "<figure><figcaption>図の説明</figcaption></figure><details><summary>概要</summary><p>詳細</p></details><p><q>引用</q>と<mark>印</mark></p><hr/><p>後</p>",
            "",
        );
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let text = page_text(&pages);
        for expected in ["図の説明", "概要", "詳細", "「引用」", "印", "後"] {
            assert!(text.contains(expected), "{expected} in {text}");
        }
        // `<hr/>` は字ではなく罫線（細い長方形）で描く。
        assert!(!text.contains('＊'), "{text}");
        let rules = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter(|i| matches!(i, DisplayItem::Rect(r) if r.rect.height <= 1.0))
            .count();
        assert_eq!(rules, 1);
    }
    #[test]
    fn flex_row_and_grid_place_items_side_by_side() {
        let book = book_with(
            "<div class=\"row\"><p>左の箱</p><p>右の箱</p></div>\
             <div class=\"grid\"><p>一</p><p>二</p><p>三</p></div>",
            ".row{display:flex;gap:20px} .grid{display:grid;grid-template-columns:1fr 1fr 1fr;gap:10px}",
        );
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let gs: Vec<&GlyphPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        let left = gs.iter().find(|g| g.ch == '左').unwrap();
        let right = gs.iter().find(|g| g.ch == '右').unwrap();
        assert!(right.x > left.x + 50.0, "flex items side by side");
        assert!((right.y - left.y).abs() < 5.0, "same flex line");
        let one = gs.iter().find(|g| g.ch == '一').unwrap();
        let two = gs.iter().find(|g| g.ch == '二').unwrap();
        let three = gs.iter().find(|g| g.ch == '三').unwrap();
        assert!(two.x > one.x && three.x > two.x, "grid columns advance");
        assert!(one.y > left.y, "grid below flex");
    }

    /// Regression: the flex/grid container key used to be built with
    /// `{:?}` on the element path. `ElemSummary`'s derived `Debug`
    /// follows `prev_siblings` recursively and each sibling lists all
    /// of its own previous siblings, so the text doubled with every
    /// item (a 5-item grid reached ~400 MB, 8 items several GB).
    /// A 40-item flex row and a 40-item grid must lay out at once.
    #[test]
    fn many_item_flex_and_grid_do_not_blow_up() {
        let items: String = (0..40).map(|i| format!("<p>項目{i}</p>")).collect();
        let book = book_with(
            &format!("<div class=\"row\">{items}</div><div class=\"grid\">{items}</div>"),
            ".row{display:flex;flex-wrap:wrap} .grid{display:grid;grid-template-columns:1fr 1fr 1fr}",
        );
        let started = std::time::Instant::now();
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        assert!(!pages.is_empty());
        let elements: usize = pages.iter().map(|p| p.items.len()).sum();
        assert!(elements < 20_000, "display list stays small: {elements}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "layout took {:?}",
            started.elapsed()
        );
    }

    /// Output that would exceed the display-item ceiling is cut off
    /// (pages built so far are kept) instead of growing without bound.
    #[test]
    fn display_item_ceiling_truncates_the_chapter() {
        let body: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&body, "");
        let mut engine = Engine::new();
        let full = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let full_items: usize = full.iter().map(|p| p.items.len()).sum();
        assert!(full.len() > 2 && full_items > 1000);

        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(500)));
        let mut engine = Engine::new();
        let cut = engine.layout(&book, &LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        let cut_items: usize = cut.iter().map(|p| p.items.len()).sum();
        assert!(!cut.is_empty(), "pages built before the cut are kept");
        assert!(cut_items < full_items / 2, "{cut_items} vs {full_items}");
        assert!(
            cut_items < 500 + 1500,
            "stops near the ceiling: {cut_items}"
        );
    }

    /// 上限で章が途中までになったことは、`take_layout_warnings` で取れる。
    #[test]
    fn a_chapter_cut_at_the_display_item_limit_is_reported() {
        let body: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&body, "");

        // 上限に届かないときは、知らせは無い。
        let mut engine = Engine::new();
        engine.layout(&book, &LayoutSettings::default()).unwrap();
        assert!(engine.take_layout_warnings().is_empty());

        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(500)));
        let mut engine = Engine::new();
        engine.layout(&book, &LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        let warnings = engine.take_layout_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].kind, LayoutWarningKind::LimitReached);
        assert_eq!(warnings[0].chapter_index, Some(0));
        assert!(
            warnings[0]
                .message
                .contains("display item limit (500 items)"),
            "{}",
            warnings[0].message
        );
        assert!(
            engine.take_layout_warnings().is_empty(),
            "取り出すと空になる"
        );

        // キャッシュから返すときも、組んだときと同じ知らせが出る。
        engine
            .layout_chapter(&book, 0, &LayoutSettings::default())
            .unwrap();
        let again = engine.take_layout_warnings();
        assert_eq!(again, warnings);
        // 取り出さずにキャッシュから返し続けても、知らせは増えない。
        for _ in 0..3 {
            engine
                .layout_chapter(&book, 0, &LayoutSettings::default())
                .unwrap();
        }
        assert_eq!(engine.take_layout_warnings().len(), 1);
    }

    /// 1 つの段落の中で切れたときも知らせる。
    #[test]
    fn a_cut_inside_one_paragraph_is_reported() {
        let long_text = "あ".repeat(20_000);
        let book = book_with(&format!("<p>{long_text}</p>"), "");
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
        let mut engine = Engine::new();
        engine.layout(&book, &LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        let warnings = engine.take_layout_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].kind, LayoutWarningKind::LimitReached);
        // 章の残りを組まなかったのではなく、1 つのブロックの本文を切ったと伝える。
        assert!(
            warnings[0].message.contains("a block cut at the limit")
                && warnings[0]
                    .message
                    .contains("the rest of that block is dropped")
                && !warnings[0]
                    .message
                    .contains("the rest of the chapter is dropped"),
            "{}",
            warnings[0].message
        );
    }

    /// 1 つのブロックの上限で本文を切っても、章の残りは組む。知らせも、章の残りを
    /// 落としたとは言わない。
    #[test]
    fn a_cut_block_leaves_the_rest_of_the_chapter_laid_out() {
        let long_text = "あ".repeat(20_000);
        let book = book_with(&format!("<p>{long_text}</p><p>あとの段落</p>"), "");
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert!(
            page_text(&pages).contains("あとの段落"),
            "章の残りは組まれる"
        );
        let warnings = engine.take_layout_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].message.contains(
                "the rest of that block is dropped, and the rest of the chapter is laid out"
            ),
            "{}",
            warnings[0].message
        );
    }

    /// 1 つのブロックを切ったあとに、章全体の上限でも章の残りを組まなかったときは、
    /// 章の残りを落としたことを伝える（ブロックだけを切ったと伝えると、実際より軽い）。
    #[test]
    fn a_chapter_stopped_after_a_cut_block_says_the_chapter_was_cut() {
        let long_text = "あ".repeat(20_000);
        let rest: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&format!("<p>{long_text}</p>{rest}"), "");
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert!(
            !page_text(&pages).contains("段落399の本文"),
            "章の残りは組まれない"
        );
        let warnings = engine.take_layout_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0]
                .message
                .contains("display item limit (1000 items): the rest of the chapter is dropped"),
            "{}",
            warnings[0].message
        );
    }

    /// ページ数の上限で止まったときは、ページ数の上限を知らせる。
    #[test]
    fn a_chapter_cut_at_the_page_limit_is_reported() {
        let body: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&body, "");
        layout::TEST_PAGE_CEILING.with(|c| c.set(Some(2)));
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        layout::TEST_PAGE_CEILING.with(|c| c.set(None));
        assert!(!pages.is_empty() && pages.len() <= 3, "{}", pages.len());
        let warnings = engine.take_layout_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].kind, LayoutWarningKind::LimitReached);
        assert!(
            warnings[0].message.contains("page limit (2 pages)"),
            "{}",
            warnings[0].message
        );
    }

    /// 並列に組んだ章でも、止まった章の番号が知らせに入る。
    #[test]
    fn chapters_cut_on_worker_threads_are_reported_in_order() {
        let paragraph = "これは並列に組む章の本文です。".repeat(40);
        let chapters: Vec<String> = (0..6)
            .map(|i| {
                if i % 2 == 0 {
                    let body: String = (0..200).map(|_| format!("<p>{paragraph}</p>")).collect();
                    format!("<html><body>{body}</body></html>")
                } else {
                    "<html><body><p>短い章。</p></body></html>".to_string()
                }
            })
            .collect();
        let mut book = Book::default();
        for (i, xhtml) in chapters.into_iter().enumerate() {
            book.chapters.push(Chapter {
                href: format!("c{i}.xhtml"),
                xhtml,
                linear: true,
                ..Default::default()
            });
        }
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(3000)));
        let mut engine = Engine::builder().max_layout_threads(3).build();
        engine.layout(&book, &LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert!(
            !engine.layout_workers.is_empty(),
            "並列用のスレッドが使われた"
        );
        // 並べ替えずに比べる。スレッドの終わった順ではなく、章の順に入る。
        let cut: Vec<usize> = engine
            .take_layout_warnings()
            .iter()
            .filter(|w| w.kind == LayoutWarningKind::LimitReached)
            .filter_map(|w| w.chapter_index)
            .collect();
        assert_eq!(cut, vec![0, 2, 4]);
    }

    /// 1 つの段落の中でも、表示項目の上限が効く（上限は、以前はブロックの間でしか調べなかった）。
    #[test]
    fn display_item_ceiling_applies_inside_one_paragraph() {
        let spans: String = (0..3000).map(|i| format!("<span>語{i}</span>")).collect();
        let long_text = "あ".repeat(20_000);
        for body in [format!("<p>{spans}</p>"), format!("<p>{long_text}</p>")] {
            let book = book_with(&body, "");
            let mut engine = Engine::new();
            let full = engine.layout(&book, &LayoutSettings::default()).unwrap();
            let full_items: usize = full.iter().map(|p| p.items.len()).sum();
            assert!(full_items > 10_000, "{full_items}");

            layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
            let mut engine = Engine::new();
            let cut = engine.layout(&book, &LayoutSettings::default()).unwrap();
            layout::TEST_ITEM_CEILING.with(|c| c.set(None));
            let cut_items: usize = cut.iter().map(|p| p.items.len()).sum();
            assert!(!cut.is_empty());
            assert!(cut_items < 3000, "{cut_items} vs {full_items}");
        }
    }

    /// 1 つの 1 ビット PNG（全面が黒）。ファイルは小さいが、復号すると 4 バイト/画素になる。
    fn tiny_png(width: u32, height: u32) -> Vec<u8> {
        use std::io::Write;
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(data);
            out.extend_from_slice(&crc.sum().to_be_bytes());
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[1, 0, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        let row = vec![0u8; 1 + (width as usize).div_ceil(8)];
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        for _ in 0..height {
            enc.write_all(&row).unwrap();
        }
        chunk(&mut out, b"IDAT", &enc.finish().unwrap());
        chunk(&mut out, b"IEND", &[]);
        out
    }

    /// 復号した画像の合計は、章ごとだけでなく、本 1 冊を 1 回組む間（並列に組むときも）
    /// と、組んだ章をキャッシュに持つ間も、上限を超えない。
    #[test]
    fn decoded_images_are_capped_across_chapters_and_in_the_cache() {
        let png = tiny_png(1000, 1000); // 復号後は 4,000,000 バイト
        let mut book = Book {
            vertical: false,
            ..Book::default()
        };
        for c in 0..6 {
            let imgs: String = (0..2)
                .map(|i| format!("<p><img src=\"i{c}_{i}.png\" alt=\"図\"/></p>"))
                .collect();
            let filler = "本文です。".repeat(800);
            book.chapters.push(Chapter {
                href: format!("c{c}.xhtml"),
                xhtml: format!("<html><body>{imgs}<p>{filler}</p></body></html>"),
                linear: true,
                ..Default::default()
            });
            for i in 0..2 {
                book.images
                    .insert(format!("i{c}_{i}.png"), png.clone().into());
            }
        }
        let drawn = |pages: &[Page]| {
            pages
                .iter()
                .flat_map(|p| &p.items)
                .filter(|i| matches!(i, DisplayItem::Image(_)))
                .count()
        };
        for threads in [1usize, 4] {
            // 章ごとは 100 MB、1 回の組版は 20 MB（4 MB の画像 5 枚）まで。
            layout::TEST_DECODE_LIMITS.with(|c| c.set(Some((100_000_000, 20_000_000))));
            let mut engine = Engine::builder().max_layout_threads(threads).build();
            let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
            layout::TEST_DECODE_LIMITS.with(|c| c.set(None));
            assert_eq!(
                drawn(&pages),
                5,
                "threads={threads}: 12 枚のうち、合計の上限の内側の 5 枚だけが描かれる"
            );
            assert!(
                engine.cached_image_bytes <= layout::MAX_DECODED_IMAGE_BYTES_PER_LAYOUT,
                "{}",
                engine.cached_image_bytes
            );
        }
        // 上限が普通なら、12 枚とも描かれる。
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        assert_eq!(drawn(&pages), 12);
    }

    /// The four ways to open a book (`open`, `open_bytes`, `OpenOptions::open`,
    /// `OpenOptions::open_bytes`) turn a panic into an error.
    #[cfg(feature = "aozora")]
    #[test]
    fn panics_at_the_open_entry_points_become_errors() {
        let dir = std::env::temp_dir().join(format!("hayate-open-panic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.txt");
        std::fs::write(&path, "本文です。").unwrap();
        let options = OpenOptions::default();
        let bytes = "本文です。".as_bytes();
        type Opened = Result<Book>;
        let by_path: [(&str, &dyn Fn() -> Opened); 2] = [
            ("open", &|| open(&path)),
            ("OpenOptions::open", &|| options.open(&path)),
        ];
        let by_bytes: [(&str, &dyn Fn() -> Opened); 2] = [
            ("open_bytes", &|| open_bytes(bytes, Format::Aozora)),
            ("OpenOptions::open_bytes", &|| {
                options.open_bytes(bytes, Format::Aozora)
            }),
        ];
        for (site, entries) in [("open", by_path), ("open_bytes", by_bytes)] {
            for (name, entry) in entries {
                book::fault::arm(site);
                let opened = entry();
                book::fault::disarm();
                match opened {
                    Err(e) if e.kind() == ErrorKind::Panicked => {
                        assert!(e.to_string().contains(site), "{name}: {e}")
                    }
                    other => panic!("{name}: expected Panicked, got {other:?}"),
                }
                assert!(entry().is_ok(), "{name} opens once disarmed");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A panic inside an open or layout entry point becomes an error
    /// (open) or an empty result plus a message (layout), not an
    /// unwind into the host.
    #[cfg(feature = "aozora")]
    #[test]
    fn panics_at_entry_points_become_errors() {
        let dir = std::env::temp_dir().join(format!("hayate-panic-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.txt");
        std::fs::write(&path, "本文です。").unwrap();

        let mut engine = Engine::new();
        book::fault::arm("open");
        let opened = engine.open_book(&path);
        book::fault::disarm();
        match opened {
            Err(e) if e.kind() == ErrorKind::Panicked => {
                assert!(e.to_string().contains("injected fault at open"))
            }
            other => panic!("expected Panicked, got {other:?}"),
        }
        let shown = format!("{}", book::Error::panicked("boom"));
        assert!(shown.contains("boom"));

        let book = engine.open_book(&path).expect("opens once disarmed");
        book::fault::arm("layout");
        let failed = engine.layout(&book, &LayoutSettings::default());
        book::fault::disarm();
        // 章の組版が落ちても、その章は 1 ページの代わりの表示になる（本全体は 0 ページにならない）。
        let pages = failed.expect("a chapter that panics is replaced, not returned as an error");
        assert_eq!(pages.len(), 1);
        assert!(pages[0].items.is_empty(), "代わりの表示も落ちたときは空白");
        let warnings = engine.take_layout_warnings();
        assert!(!warnings.is_empty(), "the caught panic is reported");
        assert!(warnings.iter().all(|w| {
            w.kind == LayoutWarningKind::ChapterFailed
                && w.message.contains("injected fault at layout")
        }));
        assert!(engine.take_layout_warnings().is_empty());
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        assert!(!pages.is_empty(), "engine is usable after a caught panic");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    /// 1 つの章の組版が落ちても、その章だけが「表示できません」の代わりの表示になり、
    /// ほかの章は組まれる（以前は本全体が 0 ページになった）。
    #[test]
    fn a_chapter_that_cannot_be_laid_out_is_replaced_and_the_rest_is_kept() {
        let mut book = book_with("<p>最初の章です。</p>", "");
        for text in ["二つ目の章です。", "三つ目の章です。"] {
            book.chapters.push(Chapter {
                href: format!("{text}.xhtml"),
                xhtml: format!("<html><body><p>{text}</p></body></html>"),
                linear: true,
                ..Default::default()
            });
        }
        let settings = LayoutSettings::default();
        let mut engine = Engine::builder().max_layout_threads(1).build();
        book::fault::arm_once("layout");
        let pages = engine.layout(&book, &settings).unwrap();
        book::fault::disarm();
        let warnings = engine.take_layout_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].kind, LayoutWarningKind::ChapterFailed);
        assert_eq!(warnings[0].chapter_index, Some(0));
        assert!(
            warnings[0].message.contains("layout_chapter 0"),
            "{warnings:?}"
        );
        let chapters: Vec<usize> = pages.iter().map(|p| p.chapter_index).collect();
        assert_eq!(chapters, vec![0, 1, 2], "章ごとに 1 ページ");
        assert!(page_text(&pages[..1]).contains("この章は表示できません"));
        assert!(page_text(&pages[1..2]).contains("二つ目"));
        assert!(page_text(&pages[2..]).contains("三つ目"));
        // 同じ設定で組み直しても、代わりの表示は変わらない（キャッシュされる）。
        // 先に取り出した知らせも、キャッシュから返すときにもう一度出る。
        let again = engine.layout(&book, &settings).unwrap();
        assert_eq!(again.len(), 3);
        assert_eq!(engine.take_layout_warnings(), warnings);
        assert!(engine.take_layout_warnings().is_empty());
        // 取り出さずに返し続けても、同じ知らせは重ならない。
        for _ in 0..3 {
            engine.layout(&book, &settings).unwrap();
            engine.layout_chapter(&book, 0, &settings).unwrap();
        }
        assert_eq!(engine.take_layout_warnings(), warnings);
    }

    /// 取り出されない知らせは 256 個までで、超えたら古いものから捨てる。
    #[test]
    fn layout_warnings_keep_the_newest_256() {
        let mut engine = Engine::new();
        for i in 0..300 {
            engine.note_failure(i, Some(format!("layout_chapter {i}: boom")));
        }
        // 同じ知らせは重ならない
        engine.note_failure(299, Some("layout_chapter 299: boom".to_string()));
        let warnings = engine.take_layout_warnings();
        assert_eq!(warnings.len(), MAX_LAYOUT_WARNINGS);
        assert_eq!(warnings[0].chapter_index, Some(44));
        assert_eq!(warnings[255].chapter_index, Some(299));
        assert!(engine.take_layout_warnings().is_empty());
    }

    /// 本の中身を解析する公開関数は、中で落ちても呼ぶ側へ panic を出さず、
    /// 空の結果（または `Err`）を返す。解析の入口で落ちるように仕掛けて、全部を通す。
    #[test]
    fn public_functions_that_read_a_book_return_instead_of_panicking() {
        use crate::assist::{accessibility_tree, dictionary_lookup, ruby_readings};
        use crate::cfi::{cfi_for_position, cfi_for_position_with_text_assertion, CfiRange};
        use crate::contents::{
            book_images, book_links, book_stats, external_links, image_only_chapters,
            is_image_only_chapter,
        };
        use crate::notes::{footnote_for_href, footnotes, note_references};
        use crate::reading::{bookmark_heading, dictionary_context, page_excerpt, page_labels};
        use crate::speech::{book_ssml, chapter_ssml, speech_segments};
        let book = book_with("<p>本文です。</p><p><a href=\"#a\">注</a></p>", "");
        let settings = LayoutSettings::default();
        let options = SearchOptions::default();
        let regex = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let chapter = &book.chapters[0];
        book::fault::arm("content");
        let _ = html::chapter_plain_text(chapter);
        let _ = html::parse_blocks(&chapter.xhtml, &chapter.href);
        let _ = html::parse_chapter(&chapter.xhtml, &chapter.href);
        let _ = search_book(&book, "本文", &options);
        let _ = search_book(&book, "本.", &regex);
        {
            let _ = footnotes(&book);
            let _ = note_references(&book);
            let _ = footnote_for_href(&book, "c.xhtml#a");
        }
        let _ = book_stats(&book);
        let _ = book_links(&book);
        let _ = external_links(&book);
        let _ = book_images(&book);
        let _ = is_image_only_chapter(&book, 0);
        let _ = image_only_chapters(&book);
        {
            let _ = cfi_for_position(&book, BookPosition::new(0, CharOffset::new(1)));
            let _ = cfi_for_position_with_text_assertion(
                &book,
                BookPosition::new(0, CharOffset::new(1)),
                3,
            );
            let _ = CfiRange {
                start: BookPosition {
                    chapter_index: 0,
                    char_offset: CharOffset::new(0),
                },
                end: BookPosition {
                    chapter_index: 0,
                    char_offset: CharOffset::new(2),
                },
            }
            .chapter_ranges(&book);
        }
        let _ = accessibility_tree(&book, 0);
        let _ = ruby_readings(&book, 0);
        let _ = speech_segments(&book, 0);
        let _ = page_excerpt(&book, BookPosition::new(0, CharOffset::new(0)));
        let _ = bookmark_heading(&book, BookPosition::new(0, CharOffset::new(0)));
        let _ = dictionary_context(
            &book,
            0,
            TextRange::new(CharOffset::new(0), CharOffset::new(2)),
            3,
        );
        let _ = dictionary_lookup(&book, BookPosition::new(0, CharOffset::new(0)), 3);
        let _ = book_ssml(&book);
        let _ = chapter_ssml(&book, 0);
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &settings).unwrap();
        let _ = page_labels(&book, &pages);
        book::fault::disarm();
    }

    /// 本の中身を読む公開関数の本体が、守りの入口（`guard*`）から始まっていること。
    /// 公開関数を足したら、ここに加えて同じ入口を通す。
    #[test]
    fn functions_that_read_a_book_start_inside_a_guard() {
        let sources: [(&str, &str); 20] = [
            ("book.rs", include_str!("book.rs")),
            ("html.rs", include_str!("html.rs")),
            ("search.rs", include_str!("search.rs")),
            ("notes.rs", include_str!("notes.rs")),
            ("contents.rs", include_str!("contents.rs")),
            ("fixed_layout.rs", include_str!("fixed_layout.rs")),
            ("media_overlay.rs", include_str!("media_overlay.rs")),
            ("cfi.rs", include_str!("cfi.rs")),
            ("assist.rs", include_str!("assist.rs")),
            ("reading.rs", include_str!("reading.rs")),
            ("cover.rs", include_str!("cover.rs")),
            (
                "formats/single_html.rs",
                include_str!("formats/single_html.rs"),
            ),
            ("formats/markdown.rs", include_str!("formats/markdown.rs")),
            ("formats/fb2.rs", include_str!("formats/fb2.rs")),
            ("formats/markup.rs", include_str!("formats/markup.rs")),
            ("aozora/mod.rs", include_str!("aozora/mod.rs")),
            ("aozora/text.rs", include_str!("aozora/text.rs")),
            ("text_decode.rs", include_str!("text_decode.rs")),
            ("lazy.rs", include_str!("lazy.rs")),
            ("speech.rs", include_str!("speech.rs")),
        ];
        let guarded: &[(&str, &str)] = &[
            ("html.rs", "chapter_plain_text"),
            ("html.rs", "parse_blocks"),
            ("html.rs", "parse_chapter"),
            ("book.rs", "image_info"),
            ("book.rs", "image_infos"),
            ("search.rs", "search_book"),
            ("notes.rs", "footnotes"),
            ("notes.rs", "note_references"),
            ("notes.rs", "footnote_for_href"),
            ("contents.rs", "book_stats_at_speed"),
            ("contents.rs", "book_links"),
            ("contents.rs", "external_links"),
            ("contents.rs", "book_images"),
            ("contents.rs", "is_image_only_chapter"),
            ("contents.rs", "image_only_chapters"),
            ("fixed_layout.rs", "fixed_layout_spread_page"),
            ("fixed_layout.rs", "fixed_layout_spread_pages"),
            ("fixed_layout.rs", "fixed_layout_single_page"),
            ("cfi.rs", "cfi_for_position"),
            ("cfi.rs", "cfi_for_position_with_text_assertion"),
            ("cfi.rs", "cfi_for_range"),
            ("cfi.rs", "resolve_cfi"),
            ("cfi.rs", "resolve_cfi_range"),
            ("cfi.rs", "chapter_ranges"),
            ("assist.rs", "accessibility_tree"),
            ("assist.rs", "ruby_readings"),
            ("assist.rs", "dictionary_lookup"),
            ("assist.rs", "hit_context"),
            ("speech.rs", "speech_segments"),
            ("speech.rs", "speech_segments_text"),
            ("reading.rs", "page_excerpt"),
            ("reading.rs", "bookmark_heading"),
            ("reading.rs", "dictionary_context"),
            ("reading.rs", "page_labels"),
            ("speech.rs", "chapter_ssml"),
            ("speech.rs", "book_ssml"),
            ("cover.rs", "cover_image"),
            ("cover.rs", "cover_thumbnail_png"),
            ("cover.rs", "page_thumbnail_png"),
            ("cover.rs", "image_thumbnail_png"),
            ("book.rs", "from_html"),
            ("book.rs", "open"),
            ("book.rs", "open_bytes"),
            ("formats/single_html.rs", "parse_html_book"),
            ("formats/markdown.rs", "parse_markdown_book"),
            ("formats/fb2.rs", "parse_fb2_book"),
            ("formats/markup.rs", "parse_markup_book"),
            ("aozora/mod.rs", "parse_aozora_text"),
            ("text_decode.rs", "decode_text_bytes"),
            ("lazy.rs", "load_chapter_xhtml"),
        ];
        for (file, name) in guarded {
            let source = sources.iter().find(|(f, _)| f == file).expect(file).1;
            let head = format!("fn {name}(");
            let at = source
                .find(&head)
                .unwrap_or_else(|| panic!("{file}: {name} がない"));
            // 引数の並びが終わって本体の `{` が来るまでを飛ばし、本体の最初の行を見る。
            let body = &source[at..];
            let open = body.find(" {\n").expect(name);
            let after = body[open..].lines().nth(1).unwrap_or("");
            assert!(
                after.trim_start().starts_with("crate::book::guard"),
                "{file}: {name} の本体が守りの入口から始まっていない: {after:?}"
            );
        }
    }

    /// 本全体の組版は、章の数に関わらず、本の中身を全部なめる指紋の計算を一定の回数に抑える
    /// （章ごとに計算すると、章の数 × 本の大きさの時間がかかる）。
    #[test]
    fn whole_book_layout_hashes_the_book_a_constant_number_of_times() {
        let mut book = book_with("<p>最初の章です。</p>", "");
        for i in 0..60 {
            book.chapters.push(Chapter {
                href: format!("c{i}.xhtml"),
                xhtml: format!("<html><body><p>{i} 番目の章です。</p></body></html>"),
                linear: true,
                ..Default::default()
            });
        }
        let settings = LayoutSettings::default();
        let mut engine = Engine::builder().max_layout_threads(1).build();
        cache::FINGERPRINT_CALLS.with(|c| c.set(0));
        let pages = engine.layout(&book, &settings).unwrap();
        let calls = cache::FINGERPRINT_CALLS.with(|c| c.get());
        assert!(pages.len() >= 61, "{}", pages.len());
        assert_eq!(calls, 1, "指紋を {calls} 回計算した（章は 61）");
    }

    /// Glyph ranges from the shaper can end inside a multi-byte
    /// character (seen with curly quotes in Project Gutenberg's
    /// "Alice's Adventures in Wonderland"). That used to panic in the
    /// shaper, `layout_chapter` swallowed it, and the chapter had no pages.
    #[test]
    fn curly_quotes_do_not_panic_the_shaper() {
        let text = "Alice’s Right Foot, Esq.,\n       Hearthrug,\n         near the Fender,\n\
                    “Fury said to a\n         mouse, That he\n     ‘Let us\n      both go to\n       law: ";
        let book = book_with(&format!("<pre>{text}</pre><p>{text}</p>"), "");
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let warnings = engine.take_layout_warnings();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!pages.is_empty());
    }

    /// Glyph offsets count from the start of the run, not from the start
    /// of the line the shaper cut it into: a glyph after a newline used to
    /// restart from 0 and point at an earlier character.
    #[test]
    fn glyph_offsets_keep_growing_across_a_newline() {
        let book = book_with("<pre>ab\ncd\nef</pre>", "");
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        assert!(engine.take_layout_warnings().is_empty());
        let offsets: Vec<u32> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch.is_alphabetic() => Some(g.char_offset),
                _ => None,
            })
            .collect();
        assert_eq!(offsets.len(), 6);
        assert!(offsets.windows(2).all(|w| w[0] < w[1]), "{offsets:?}");
    }

    /// With no font at all, layout returns an error and no pages
    /// (cosmic-text itself panics with "no default font found").
    #[test]
    fn no_fonts_is_an_error_not_a_panic() {
        let book = book_with("<p>本文</p>", "");
        let mut engine = Engine::new();
        let ids: Vec<_> = engine
            .fonts
            .lock()
            .system
            .db()
            .faces()
            .map(|f| f.id)
            .collect();
        for id in ids {
            engine.fonts.lock().system.db_mut().remove_face(id);
        }
        assert!(!engine.has_fonts());
        let settings = LayoutSettings::default();
        for failed in [
            engine.layout(&book, &settings).map(|_| ()),
            engine.layout_chapter(&book, 0, &settings).map(|_| ()),
            engine
                .layout_chapter_scroll(&book, 0, &settings, ScrollMode::Flow)
                .map(|_| ()),
        ] {
            let error = failed.expect_err("no fonts is an error");
            assert_eq!(error.kind(), ErrorKind::NoFonts);
            assert!(error.to_string().contains("no fonts available"));
        }
        assert!(engine.take_layout_warnings().is_empty());
    }

    #[test]
    fn writing_mode_box_and_visibility_and_small_caps() {
        let mut book = book_with(
            "<p>本文</p><div class=\"vbox\"><p>縦の箱</p></div>\
             <p>前<span class=\"hid\">隠</span>後</p>\
             <p class=\"sc\">Small Caps</p>",
            ".vbox{writing-mode:vertical-rl} .hid{visibility:hidden} \
             .sc{font-variant:small-caps}",
        );
        book.vertical = false;
        let mut engine = Engine::new();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let gs: Vec<&GlyphPlacement> = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        // Vertical box: glyphs stack downward (same x, y grows).
        let tate = gs.iter().find(|g| g.ch == '縦').unwrap();
        let hako = gs.iter().find(|g| g.ch == '箱').unwrap();
        assert!((tate.x - hako.x).abs() < 5.0, "vertical box column");
        assert!(hako.y > tate.y + 10.0, "vertical box stacks down");
        // visibility:hidden keeps its space but paints nothing.
        let hidden = gs.iter().find(|g| g.ch == '隠').unwrap();
        assert_eq!(hidden.color.a, 0);
        let mae = gs.iter().find(|g| g.ch == '前').unwrap();
        let ato = gs.iter().find(|g| g.ch == '後').unwrap();
        assert!(ato.x > mae.x + hidden.cell_w, "hidden keeps space");
        // Small caps: lowercase becomes smaller capitals.
        let s = gs.iter().find(|g| g.ch == 'S').unwrap();
        let m = gs.iter().find(|g| g.ch == 'M').unwrap();
        assert!(m.font_size < s.font_size, "small capital shrinks");
    }

    #[test]
    fn ruby_can_be_hidden() {
        let book = book_with("<p><ruby>漢字<rt>かんじ</rt></ruby></p>", "");
        let mut engine = Engine::new();
        let settings = LayoutSettings {
            ruby_visible: false,
            ..LayoutSettings::default()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        assert!(!page_text(&pages).contains('か'));
        assert!(page_text(&pages).contains('漢'));
    }
    #[test]
    fn css_padding_counter_and_quotes() {
        // Flex item padding: glyphs stay inside the border box.
        let book = book_with(
            "<div class=\"row\"><p>一つ目の箱</p><p>二つ目</p></div>",
            ".row { display: flex; gap: 20px; }              .row p { background: #eef; border: 2px solid #000; padding: 30px; text-indent: 0; }",
        );
        let mut engine = Engine::new();
        let settings = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            ..LayoutSettings::default()
        };
        let pages = engine.layout(&book, &settings).unwrap();
        let rects: Vec<&RectPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) if r.rect.width > 50.0 && r.rect.height > 50.0 => Some(r),
                _ => None,
            })
            .collect();
        assert!(!rects.is_empty(), "flex box painted");
        let first = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if g.ch == '一' => Some(g),
                _ => None,
            })
            .next()
            .expect("glyph");
        assert!(
            first.x >= rects[0].rect.x + 25.0,
            "padding insets glyph: glyph x {} box x {}",
            first.x,
            rects[0].rect.x
        );

        // Counters + ::before and nested <q> quotes.
        let book = book_with(
            "<div class=\"c\"><p>項目</p><p>項目</p></div>             <p><q>外<q>内</q>後</q></p>",
            ".c { counter-reset: item; }              .c p { counter-increment: item; text-indent: 0; }              .c p::before { content: counter(item) \". \"; }              q { quotes: \"「\" \"」\" \"『\" \"』\"; }",
        );
        let pages = engine.layout(&book, &settings).unwrap();
        let text: String = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g.ch),
                _ => None,
            })
            .collect();
        assert!(text.contains("1. 項目"), "counter 1: {text}");
        assert!(text.contains("2. 項目"), "counter 2: {text}");
        assert!(text.contains("「外『内』後」"), "nested quotes: {text}");
    }
}

#[cfg(test)]
mod segment_break_tests {
    use super::*;

    /// 字形を `文字@位置+字数` の並びにする（注釈の字は除く）。
    fn glyphs(body: &str, vertical: bool) -> Vec<(char, usize, usize)> {
        let book = Book {
            chapters: vec![Chapter {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>"),
                linear: true,
                ..Default::default()
            }],
            ..Book::default()
        };
        let settings = LayoutSettings {
            writing_mode: Some(if vertical {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            }),
            ..LayoutSettings::default()
        };
        let mut engine = Engine::new();
        engine
            .layout(&book, &settings)
            .unwrap()
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if !g.annotation => {
                    Some((g.ch, g.char_offset as usize, g.char_len as usize))
                }
                _ => None,
            })
            .collect()
    }

    fn text(g: &[(char, usize, usize)]) -> String {
        g.iter().map(|x| x.0).collect()
    }

    #[test]
    fn english_line_break_is_set_as_a_space() {
        let g = glyphs("<p>confess one\nthing and\n  more</p>", false);
        assert_eq!(text(&g), "confess one thing and more");
    }

    #[test]
    fn break_between_japanese_characters_adds_no_space() {
        let g = glyphs("<p>日本\n語の\n  本文</p>", false);
        assert_eq!(text(&g), "日本語の本文");
    }

    #[test]
    fn break_between_japanese_and_latin_is_a_space() {
        let g = glyphs("<p>日本\nabc\n日本</p>", false);
        assert_eq!(text(&g), "日本 abc 日本");
    }

    #[test]
    fn break_between_inline_elements_is_a_space() {
        let g = glyphs("<p><em>one</em>\n<em>two</em> three</p>", false);
        assert_eq!(text(&g), "one two three");
    }

    #[test]
    fn indentation_and_line_end_leave_no_stray_spaces() {
        let g = glyphs("<p>\n    one\n    two\n</p><p>   a    b</p>", false);
        assert_eq!(text(&g), "one twoa b");
    }

    #[test]
    fn pre_is_unchanged() {
        let g = glyphs("<pre>a  b\tc\nd</pre>", false);
        assert_eq!(text(&g), "a  b        cd");
    }

    #[test]
    fn pre_line_keeps_breaks_but_collapses_spaces() {
        let g = glyphs("<p style=\"white-space:pre-line\">a   b \n  c</p>", false);
        assert_eq!(text(&g), "a bc");
        let one_line = glyphs("<p style=\"white-space:pre-line\">a\nb</p>", false);
        assert_eq!(text(&one_line), "ab");
    }

    #[test]
    fn nowrap_turns_breaks_into_no_break_spaces() {
        let g = glyphs("<p style=\"white-space:nowrap\">one\nthing</p>", false);
        assert_eq!(text(&g), "one\u{a0}thing");
    }

    #[test]
    fn char_positions_do_not_move() {
        // 改行と、通常の組みのタブは位置を数えない。字形の位置は、以前と同じく
        // この字を除いた本文の位置になり、足した空白は位置を持たない。
        let body = "one\ntwo  three\t four\n日本\n語 end\n";
        let plain: Vec<char> = body.chars().filter(|c| !matches!(c, '\n' | '\t')).collect();
        let g = glyphs(&format!("<p>{body}</p>"), false);
        assert_eq!(text(&g), "one two three four 日本語 end");
        let mut synth = 0;
        for (ch, offset, len) in g {
            if len == 0 {
                synth += 1;
                assert_eq!(ch, ' ');
            } else if ch != ' ' {
                assert_eq!(plain[offset], ch, "offset {offset}");
            }
        }
        assert_eq!(synth, 2);
    }
}
