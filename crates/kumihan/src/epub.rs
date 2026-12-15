//! Minimal EPUB parser.
//!
//! Scope: zip -> META-INF/container.xml -> OPF -> spine XHTML documents,
//! plus the book's CSS text and image resources. CSS interpretation
//! lives in [`crate::css`]; this module only extracts raw material.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::Arc;

pub use crate::error::{Error, Result};
use crate::location::CharOffset;

/// Image bytes of a loader, in the shape [`Book`] keeps them.
pub(crate) fn shared_images(images: HashMap<String, Vec<u8>>) -> HashMap<String, Arc<[u8]>> {
    images.into_iter().map(|(k, v)| (k, v.into())).collect()
}

/// Text of a panic payload (`&str` or `String`), for error
/// messages.
pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// Run an open/parse operation and turn a panic inside it into
/// [`Error::Panicked`]. Every public function that opens or parses
/// untrusted book data goes through this, so a panic in an external
/// parser (lopdf, sevenz-rust2, ...)
/// or in our own code reaches the host as an ordinary error.
///
/// `AssertUnwindSafe` is sound here: the closure only borrows its
/// arguments immutably or owns the data it builds (paths, byte
/// slices, a fresh `Book`), and on a panic the half-built value is
/// dropped without being returned, so no caller can observe state
/// that was left inconsistent. Locks are not held across the call.
pub(crate) fn guard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(payload) => Err(Error::panicked(panic_message(payload.as_ref()))),
    }
}

/// 戻り値が `Result` でない公開関数を守る。パニックしたら、`fallback` が作る
/// 「何も見つからなかった」ときの値を返す。`guard` と同じ理由で
/// `AssertUnwindSafe` は問題ない（引数は借りるだけで、途中の値は捨てる）。
pub(crate) fn guarded<T>(fallback: impl FnOnce() -> T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| fallback())
}

/// [`guarded`] の、空の値（`Default`）を返す形。
pub(crate) fn guarded_default<T: Default>(f: impl FnOnce() -> T) -> T {
    guarded(T::default, f)
}

/// 失敗を文字列で返す内部の処理（`export`・`calibre` など）を `guard` で守り、
/// 失敗は `Error::from_text` で種類をつけて返す。パニックは `ErrorKind::Panicked` になる。
pub(crate) fn guard_text<T>(f: impl FnOnce() -> std::result::Result<T, String>) -> Result<T> {
    guard(|| f().map_err(Error::from_text))
}

/// Test-only fault injection: makes a chosen entry point panic, to
/// check that the guard turns it into an error.
#[cfg(test)]
pub(crate) mod fault {
    use std::cell::Cell;
    thread_local! {
        static SITE: Cell<Option<&'static str>> = const { Cell::new(None) };
        static ONCE: Cell<bool> = const { Cell::new(false) };
    }
    pub(crate) fn arm(site: &'static str) {
        SITE.with(|c| c.set(Some(site)));
        ONCE.with(|c| c.set(false));
    }
    /// Like [`arm`], but only the first call to `check(site)` panics.
    pub(crate) fn arm_once(site: &'static str) {
        SITE.with(|c| c.set(Some(site)));
        ONCE.with(|c| c.set(true));
    }
    pub(crate) fn disarm() {
        SITE.with(|c| c.set(None));
        ONCE.with(|c| c.set(false));
    }
    /// Panics when `site` is the armed one.
    pub(crate) fn check(site: &'static str) {
        if SITE.with(|c| c.get()) == Some(site) {
            if ONCE.with(|c| c.get()) {
                SITE.with(|c| c.set(None));
            }
            panic!("injected fault at {site}");
        }
    }
}

/// How chapters whose spine `linear` attribute is `"no"`
/// (notes, answers, ...) take part in the reading flow.
///
/// The EPUB specification keeps them out of the main flow, which
/// is the default. Hayate Reader instead reads every spine item in
/// spine order, so it picks [`NonLinear::InFlow`]. The same value
/// is accepted by [`crate::LayoutSettings`] (pages),
/// [`crate::SearchOptions`] (search) and
/// [`crate::reading::reading_progress_with`] (progress), and must
/// be the same in all three for a book to be counted one way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[allow(
    clippy::exhaustive_enums,
    reason = "a chapter is either in the reading flow or out of it"
)]
pub enum NonLinear {
    /// Non-linear chapters are left out of whole-book layout,
    /// search and the reading-progress totals, but stay reachable
    /// by index (links, [`crate::Engine::layout_chapter`]).
    #[default]
    OutOfFlow,
    /// Non-linear chapters are treated like any other chapter, in
    /// spine order.
    InFlow,
}

impl NonLinear {
    /// True when `chapter` belongs to the reading flow under
    /// this setting.
    pub fn includes(self, chapter: &Chapter) -> bool {
        chapter.linear || self == NonLinear::InFlow
    }
}

/// One document of the reading order (a spine item): an XHTML page the layout turns into pages.
///
/// The text is XHTML whatever the source format was: other formats are
/// converted into it when the book is opened, so layout, search and CFI
/// work the same for all of them.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Chapter {
    /// Archive path of the document, the key other items refer to.
    pub href: String,
    /// The XHTML text of the chapter.
    pub xhtml: String,
    /// Spine `linear` attribute. Non-linear chapters (notes,
    /// answers, ...) are excluded from the main reading flow
    /// ([`crate::Engine::layout`]) by default but stay
    /// addressable by index for links and explicit
    /// [`crate::Engine::layout_chapter`]. [`NonLinear::InFlow`]
    /// in the settings puts them back into the flow.
    pub linear: bool,
    /// Zero-based position in the spine once `itemref`s that name no
    /// manifest item are left out (Hayate Reader numbers the spine the
    /// same way). For a book with no such `itemref`, this is the position
    /// in the OPF `<spine>`. It differs from the chapter index when the
    /// spine also holds items that are not chapters (raster images, ...).
    /// The spine step of an EPUB CFI is built from this value, not from
    /// the chapter index.
    pub spine_index: usize,
    /// Manifest id referenced by the spine `itemref`, used as the
    /// CFI ID assertion when present.
    pub idref: Option<String>,
    /// `epub:type` semantic values declared in this chapter
    /// (deduplicated, document order): `chapter`, `footnote`,
    /// `cover`, `toc`, ... Empty when none are declared.
    pub semantic_types: Vec<String>,
}

/// Spine `page-progression-direction`: which way pages turn.
/// `Rtl` is the usual Japanese vertical / manga binding (first
/// page on the right, advance leftward); `Ltr` is the EPUB
/// default when the attribute is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(
    clippy::exhaustive_enums,
    reason = "a page progresses left to right or right to left (or not declared)"
)]
pub enum PageProgressionDirection {
    /// Pages go from left to right (the default when not declared).
    #[default]
    Ltr,
    /// Pages go from right to left.
    Rtl,
}

impl PageProgressionDirection {
    /// Whether this is [`PageProgressionDirection::Rtl`].
    pub fn is_rtl(self) -> bool {
        self == Self::Rtl
    }
}

/// A book that has been opened: its chapters, metadata, table of contents and resources.
///
/// Open one with [`Engine::open_book`](crate::Engine::open_book) or a function
/// of [`formats`](crate::formats). The resources (images, fonts, style
/// sheets) are private; read them through the accessors such as
/// [`Book::image`] and [`Book::cover_bytes`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Book {
    /// Title of the book.
    pub title: String,
    /// The chapters in reading order.
    pub chapters: Vec<Chapter>,
    /// True when CSS or OPF declares vertical writing / rtl progression.
    pub vertical: bool,
    /// Declared page progression (`page-progression-direction`,
    /// ComicInfo `Manga=RightToLeft`, or Rtl for Aozora text).
    /// Separate from `vertical`: a horizontal book can still be
    /// right-bound, and hosts need this for page-turn keys,
    /// spread pairing and progress bars.
    pub page_progression: PageProgressionDirection,
    /// Concatenated text of all `text/css` resources in the manifest.
    pub(crate) css: String,
    /// CSS resources as (archive path, text) pairs, so `@font-face`
    /// `src` URLs can be resolved relative to their stylesheet.
    pub(crate) css_files: Vec<(String, String)>,
    /// Per-chapter stylesheet text (linked sheets and `<style>`
    /// elements in document order, internal `@import` expanded),
    /// parallel to `chapters`. `None` (or a short vector) means
    /// the chapter declared no stylesheet of its own and the
    /// book-wide `css` applies; `Some("")` means it declared
    /// stylesheets that resolved to nothing. Without this, a
    /// chapter-specific sheet leaked into every chapter.
    pub(crate) chapter_css: Vec<Option<String>>,
    /// Font resources keyed by archive path (TTF/OTF/TTC bytes).
    /// Obfuscated (IDPF/XOR) and WOFF/WOFF2 fonts are collected too
    /// but cannot be loaded; see README.
    pub(crate) fonts: HashMap<String, Vec<u8>>,
    /// Image resources keyed by archive path (e.g. `OEBPS/img/a.png`).
    /// Encoded bytes. Not public: a caller
    /// reads them through [`Book::image`] so the book stays free to load
    /// them lazily.
    pub(crate) images: HashMap<String, Arc<[u8]>>,
    /// Table of contents from the EPUB 3 nav document, falling back to
    /// the EPUB 2 NCX. Empty when the book declares neither.
    pub toc: Vec<TocEntry>,
    /// Dublin Core metadata from the OPF.
    pub metadata: Metadata,
    /// Cover image, when declared (`properties="cover-image"` or
    /// the EPUB 2 `<meta name="cover">`). Bytes are in
    /// the book's images under `cover.href` ([`Book::image`]), or via
    /// [`Book::cover_bytes`].
    pub cover: Option<Cover>,
    /// True when the book declares fixed layout
    /// (`rendition:layout` = `pre-paginated`, globally or on a
    /// spine item). This core typesets reflowable text only;
    /// fixed-layout page images reach the renderer as a display
    /// list via `catalog::fixed_layout_spread_pages`.
    pub fixed_layout: bool,
    /// EPUB 3 nav landmarks (`epub:type="landmarks"`), separate
    /// from the table of contents.
    pub landmarks: Vec<TocEntry>,
    /// EPUB 3 nav page list (`epub:type="page-list"`): print
    /// page-break targets in order.
    pub page_list: Vec<TocEntry>,
    /// EPUB 2 `<guide>` references.
    pub guide: Vec<GuideEntry>,
    /// Rendition properties (`rendition:layout/orientation/
    /// spread/flow`, viewport) as declared.
    pub rendition: Rendition,
    /// Media overlays (SMIL synchronisation), parsed for the
    /// host application to play; this core does not play audio.
    pub media_overlays: Vec<MediaOverlay>,
    /// CFI step that addresses the `spine` element inside the
    /// package document (normally 6: metadata, manifest, spine).
    /// Zero in a hand-built `Book` means the usual 6.
    pub spine_cfi_step: usize,
    /// Fixed-layout (pre-paginated) pages in spine order: page
    /// dimensions and the page image, for hosts that display
    /// fixed-layout books as images. Empty for reflowable books.
    /// This core does not typeset these pages; their images are
    /// placed into a display list by
    /// `catalog::fixed_layout_spread_page` (pages without a
    /// decodable image become empty pages there).
    pub fixed_layout_pages: Vec<FixedLayoutPage>,
    /// All renditions declared in container.xml (multiple
    /// renditions). The opened rendition is
    /// `renditions[selected_rendition]`; a single-rendition book
    /// has one entry.
    pub renditions: Vec<PublicationRendition>,
    /// Index into `renditions` of the rendition that was opened.
    pub selected_rendition: usize,
    /// Aozora annotations the converter did not recognise
    /// (deduplicated, capped). The Aozora converter drops
    /// unknown annotations without recording them, so this is
    /// always empty for now.
    pub unknown_annotations: Vec<String>,
    /// Manifest `properties` values declared anywhere in the
    /// package (`nav`, `cover-image`, `scripted`, `mathml`,
    /// `svg`, `remote-resources`, `media-overlay` targets...),
    /// sorted and deduplicated. Hosts use this to warn about
    /// scripted or remote-resource books; this core never runs
    /// scripts or fetches remote resources, and scripted
    /// chapters still typeset their static text.
    pub content_features: Vec<String>,
}

/// Which side of a spread a fixed-layout page belongs on
/// (`page-spread-left/right/center`, with or without the
/// `rendition:` prefix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageSpreadSide {
    /// Shown on the left.
    Left,
    /// Shown on the right.
    Right,
    /// Shown alone, in the middle.
    Center,
}

/// One pre-paginated page of a fixed-layout book.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FixedLayoutPage {
    /// Position in the OPF spine.
    pub spine_index: usize,
    /// Index into [`Book::chapters`] when the page is also a
    /// text chapter; `None` for image-only spine items.
    pub chapter_index: Option<usize>,
    /// Archive path of the page document (XHTML/SVG/image).
    pub href: String,
    /// Manifest id from the spine itemref.
    pub idref: Option<String>,
    /// Whether the page is in the main reading flow (spine `linear`).
    pub linear: bool,
    /// Declared page width (viewport meta / SVG size /
    /// rendition viewport / image header, in that order).
    pub width: Option<u32>,
    /// Declared page height; see `width`.
    pub height: Option<u32>,
    /// The page image, when the page is or contains one.
    /// Bytes are in the book's images under `image.href` ([`Book::image`]).
    pub image: Option<FixedLayoutImage>,
    /// Which side of a spread the page belongs on, when declared.
    pub page_spread: Option<PageSpreadSide>,
}

/// The image backing a fixed-layout page.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FixedLayoutImage {
    /// Archive path of the image.
    pub href: String,
    /// Media type of the image.
    pub media_type: String,
    /// Pixel dimensions from the image header, when parseable.
    pub width: Option<u32>,
    /// Pixel height; see `width`.
    pub height: Option<u32>,
}

/// One rendition of a multiple-rendition publication, from a
/// `rootfile` element in container.xml plus OPF metadata.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct PublicationRendition {
    /// Position of the rendition among the rootfiles, counted from 0.
    pub index: usize,
    /// Archive path of the package document (OPF).
    pub package_href: String,
    /// Media type of the package document.
    pub media_type: String,
    /// `rendition:layout` (container attribute or OPF meta).
    pub layout: Option<String>,
    /// `rendition:language` / `dc:language`.
    pub language: Option<String>,
    /// `rendition:accessMode` values.
    pub access_modes: Vec<String>,
    /// `rendition:label`.
    pub label: Option<String>,
    /// `rendition:media` query.
    pub media: Option<String>,
    /// `dc:title` of this rendition's package document.
    pub title: Option<String>,
    /// True for the rendition that was opened.
    pub selected: bool,
}

/// Options for opening a book, mainly rendition selection.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct OpenOptions {
    /// Open exactly this rendition index (error when out of
    /// range). Takes precedence over preferences.
    pub rendition_index: Option<usize>,
    /// Prefer a rendition with this layout
    /// (`pre-paginated` / `reflowable`).
    pub prefer_layout: Option<String>,
    /// Prefer a rendition in this language (prefix match, so
    /// `ja` matches `ja-JP`).
    pub prefer_language: Option<String>,
    /// Prefer a rendition declaring this access mode
    /// (e.g. `textual`, `visual`, `auditory`).
    pub prefer_access_mode: Option<String>,
    /// Viewport (width, height) in px for evaluating
    /// `rendition:media` queries during selection. When set,
    /// a rendition whose media query matches is preferred
    /// and one whose query does not match is deprioritised.
    pub viewport: Option<(f32, f32)>,
}

/// One EPUB 2 `<guide><reference>` entry.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct GuideEntry {
    /// Reference type (`toc`, `cover`, `text`, `notes`, ...).
    pub kind: String,
    /// Title of the entry.
    pub title: String,
    /// Archive path of the target (fragment in `fragment`).
    pub href: String,
    /// Fragment (`#...`) of the target, if any.
    pub fragment: Option<String>,
    /// Chapter of the target, when it could be resolved.
    pub chapter_index: Option<usize>,
    /// Character offset of the target in the chapter's plain text, when it could be resolved.
    pub char_offset: Option<CharOffset>,
}

/// Rendition properties from OPF metadata / spine itemrefs.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Rendition {
    /// `rendition:layout`: `reflowable` / `pre-paginated`.
    pub layout: Option<String>,
    /// `rendition:orientation`: `portrait` / `landscape` / `auto`.
    pub orientation: Option<String>,
    /// `rendition:spread`: `none` / `landscape` / `portrait` /
    /// `both` / `auto`.
    pub spread: Option<String>,
    /// `rendition:flow`: `paginated` / `scrolled-continuous` /
    /// `scrolled-doc` / `auto`.
    pub flow: Option<String>,
    /// `rendition:viewport` as (width, height) when parseable.
    pub viewport: Option<(u32, u32)>,
}

/// One media overlay document (SMIL) and its synchronisation
/// clips in document order.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MediaOverlay {
    /// Index into [`Book::chapters`] of the content document the
    /// overlay is attached to, when resolvable.
    pub chapter_index: Option<usize>,
    /// Archive path of the SMIL document.
    pub smil_href: String,
    /// Total duration from `media:duration`, milliseconds.
    pub duration_ms: Option<u64>,
    /// The clips in document order.
    pub clips: Vec<OverlayClip>,
}

/// One synchronised text/audio clip (`<par>` in SMIL).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OverlayClip {
    /// Fragment id in the content document.
    pub fragment: Option<String>,
    /// Char offset of the fragment anchor in the chapter plain
    /// text, when resolvable.
    pub char_offset: Option<CharOffset>,
    /// Archive path of the audio resource.
    pub audio_href: String,
    /// Start of the audio clip, in milliseconds.
    pub clip_begin_ms: u64,
    /// End of the audio clip in milliseconds; `None` plays to the end of the audio.
    pub clip_end_ms: Option<u64>,
}

/// Source-image facts for zoom display, without decoding.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ImageInfo {
    /// Archive path of the image, the key for [`Book::image`].
    pub href: String,
    /// Media type guessed from the extension / magic bytes
    /// (`image/png`, `image/jpeg`, `image/svg+xml`, ...).
    pub media_type: String,
    /// Encoded byte length of the source image.
    pub byte_len: usize,
    /// Intrinsic pixel dimensions from the header (SVG:
    /// `width`/`height` attributes or `viewBox`), when parseable.
    pub width: Option<u32>,
    /// Pixel height; see `width`.
    pub height: Option<u32>,
}

impl Book {
    /// Plain text of a char range in one chapter, for copying a
    /// selection made with [`Page::caret_offset_at_point`](crate::Page::caret_offset_at_point).
    /// Out-of-range ends are clamped, and the ends may be given in either
    /// order. An unknown chapter gives an empty string.
    pub fn text_range(&self, chapter_index: usize, start: CharOffset, end: CharOffset) -> String {
        let Some(chapter) = self.chapters.get(chapter_index) else {
            return String::new();
        };
        let plain: Vec<char> = chapter_plain_text(chapter).chars().collect();
        let (lo, hi) = (
            start.min(end).get().min(plain.len()),
            start.max(end).get().min(plain.len()),
        );
        plain[lo..hi].iter().collect()
    }

    /// Facts about one source image, for zoom display from the
    /// original bytes (see [`Book::image`]).
    pub fn image_info(&self, href: &str) -> Option<ImageInfo> {
        crate::epub::guarded_default(|| {
            let bytes = self.images.get(href)?;
            let (width, height) = match image_dimensions(bytes) {
                Some((w, h)) => (Some(w), Some(h)),
                None => match svg_dimensions(bytes) {
                    Some((w, h)) => (Some(w), Some(h)),
                    None => (None, None),
                },
            };
            Some(ImageInfo {
                href: href.to_string(),
                media_type: guess_image_media_type(href, bytes),
                byte_len: bytes.len(),
                width,
                height,
            })
        })
    }

    /// Facts about every image in the book, sorted by path.
    pub fn image_infos(&self) -> Vec<ImageInfo> {
        crate::epub::guarded_default(|| {
            let mut hrefs: Vec<&String> = self.images.keys().collect();
            hrefs.sort();
            hrefs
                .into_iter()
                .filter_map(|href| self.image_info(href))
                .collect()
        })
    }

    /// Cover image bytes (encoded, as stored in the book), when a cover is
    /// declared and present.
    pub fn cover_bytes(&self) -> Option<Arc<[u8]>> {
        self.cover
            .as_ref()
            .and_then(|cover| self.images.get(&cover.href))
            .cloned()
    }

    /// The encoded bytes of the image stored under `href` (an archive
    /// path such as `OEBPS/img/a.png`). Cloning is cheap: the bytes are
    /// shared with the book.
    pub fn image(&self, href: &str) -> Option<Arc<[u8]>> {
        self.images.get(href).cloned()
    }

    /// The archive paths of the book's images, sorted.
    pub fn image_hrefs(&self) -> impl Iterator<Item = &str> {
        let mut hrefs: Vec<&str> = self.images.keys().map(String::as_str).collect();
        hrefs.sort_unstable();
        hrefs.into_iter()
    }

    /// Store an image under `href`, replacing one that is already there.
    /// For building a `Book` by hand.
    pub fn insert_image(&mut self, href: impl Into<String>, bytes: impl Into<Arc<[u8]>>) {
        self.images.insert(href.into(), bytes.into());
    }
}

/// Dublin Core metadata from the OPF package document.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Metadata {
    /// `dc:creator` values in document order (all roles; the
    /// common case is authors only).
    pub creators: Vec<String>,
    /// `dc:creator` entries with role (`opf:role` or a refining
    /// `role` meta, MARC relator codes such as `aut`/`ill`/`trl`)
    /// and sort name (`opf:file-as` / refining `file-as` meta).
    pub creator_details: Vec<Creator>,
    /// First `dc:language` (e.g. `ja`), when present.
    pub language: Option<String>,
    /// First `dc:identifier` (often a URN/ISBN), when present.
    pub identifier: Option<String>,
    /// Publisher (`dc:publisher`).
    pub publisher: Option<String>,
    /// Description (`dc:description`).
    pub description: Option<String>,
    /// First `dc:date` as written (ISO 8601 in well-formed books).
    pub date: Option<String>,
    /// `dc:subject` values in document order.
    pub subjects: Vec<String>,
    /// `dc:contributor` values in document order.
    pub contributors: Vec<String>,
    /// `dc:contributor` entries with role and sort name, like
    /// [`Metadata::creator_details`].
    pub contributor_details: Vec<Creator>,
    /// First `dc:type`.
    pub dc_type: Option<String>,
    /// First `dc:format`.
    pub format: Option<String>,
    /// First `dc:source`.
    pub source: Option<String>,
    /// First `dc:relation`.
    pub relation: Option<String>,
    /// First `dc:coverage`.
    pub coverage: Option<String>,
    /// First `dc:rights`.
    pub rights: Option<String>,
    /// Accessibility metadata (`schema:accessMode` and friends).
    pub accessibility: AccessibilityMetadata,
    /// All `dc:title` values (main title first as declared).
    pub titles: Vec<String>,
    /// All `dc:language` values.
    pub languages: Vec<String>,
    /// All `dc:identifier` values.
    pub identifiers: Vec<String>,
    /// `dcterms:modified` (EPUB 3 last-modified timestamp).
    pub modified: Option<String>,
    /// `belongs-to-collection` name (series), when declared.
    pub series: Option<String>,
    /// `group-position` within the series, as written.
    pub series_index: Option<String>,
    /// Every other OPF `meta property` as (property, value)
    /// pairs, so nothing the package declares is silently
    /// dropped (rendition/media/schema/a11y values that have
    /// typed fields above are not repeated here).
    pub meta_properties: Vec<(String, String)>,
}

/// One `dc:creator` / `dc:contributor` entry with its role.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Creator {
    /// Name of the person or body.
    pub name: String,
    /// MARC relator code (`aut`, `ill`, `trl`, `edt`, ...) from
    /// `opf:role` or a refining `role` meta, when declared.
    pub role: Option<String>,
    /// Sort name from `opf:file-as` or a refining `file-as` meta.
    pub file_as: Option<String>,
    /// OPF element `id`, when declared (refines target).
    pub id: Option<String>,
}

/// Normalise a MARC relator code the same way as Hayate Reader and
/// Hayate Library (shared-format vectors/creators.json), so the
/// same code gives the same role in all of them: trim, lowercase,
/// and keep only 1-8 ASCII letters; anything else is no role.
pub fn normalize_role(role: &str) -> Option<String> {
    let role = role.trim().to_ascii_lowercase();
    if !role.is_empty() && role.len() <= 8 && role.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(role)
    } else {
        None
    }
}

/// Display string for a creator list, following the shared
/// rule: document order joined with ", ", with a role word
/// appended only for translator/illustrator/editor, and never
/// repeated when the name already ends with that word.
/// `language` starting with "ja" selects Japanese role words;
/// anything else uses English.
pub fn authors_display(creators: &[Creator], language: &str) -> String {
    let japanese = language.starts_with("ja");
    creators
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .map(|c| {
            let label = match (c.role.as_deref(), japanese) {
                (Some("trl"), true) => Some("訳"),
                (Some("ill"), true) => Some("絵"),
                (Some("edt"), true) => Some("編"),
                (Some("trl"), false) => Some("translator"),
                (Some("ill"), false) => Some("illustrator"),
                (Some("edt"), false) => Some("editor"),
                _ => None,
            };
            match label {
                Some(label) if !c.name.ends_with(label) => {
                    if japanese {
                        format!("{}（{label}）", c.name)
                    } else {
                        format!("{} ({label})", c.name)
                    }
                }
                _ => c.name.clone(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Accessibility metadata from OPF `meta` properties.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct AccessibilityMetadata {
    /// `schema:accessMode` values (`textual`, `visual`,
    /// `auditory`, `tactile`).
    pub access_modes: Vec<String>,
    /// `schema:accessModeSufficient` value sets, each a list of
    /// modes that together suffice (e.g. `["textual"]`).
    pub access_mode_sufficient: Vec<Vec<String>>,
    /// `schema:accessibilityFeature` values (`alternativeText`,
    /// `readingOrder`, `structuralNavigation`, ...).
    pub features: Vec<String>,
    /// `schema:accessibilityHazard` values (`none`,
    /// `flashing`, ...).
    pub hazards: Vec<String>,
    /// `schema:accessibilitySummary`.
    pub summary: Option<String>,
    /// `dcterms:conformsTo` conformance claims.
    pub conforms_to: Vec<String>,
    /// `a11y:certifiedBy`.
    pub certified_by: Option<String>,
    /// `a11y:certifierCredential`.
    pub certifier_credential: Option<String>,
    /// `a11y:certifierReport`.
    pub certifier_report: Option<String>,
}

/// A declared cover image.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Cover {
    /// Archive path of the image, the key for [`Book::image`].
    pub href: String,
    /// Media type of the image.
    pub media_type: String,
}

/// One table-of-contents entry, in document order.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct TocEntry {
    /// Text of the entry.
    pub label: String,
    /// Archive path of the target document (fragment stripped), or the
    /// raw href for external targets.
    pub href: String,
    /// Fragment (`#...`) inside the target document, if any.
    pub fragment: Option<String>,
    /// Nesting depth, 0 for top-level entries.
    pub level: usize,
    /// Index into [`Book::chapters`] when the target is a spine chapter.
    pub chapter_index: Option<usize>,
    /// Character offset of the fragment anchor inside the chapter's
    /// plain text (see [`chapter_plain_text`]), when resolvable.
    pub char_offset: Option<CharOffset>,
    /// `epub:type` on the nav link, when declared (landmarks
    /// carry values like `bodymatter`, `toc`, `cover`).
    pub epub_type: Option<String>,
}

/// Per-entry decompression cap: a crafted EPUB (zip bomb) must
/// not exhaust memory. Legitimate chapters/CSS are far below this.
const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RESOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// Aggregate caps. Per-entry caps alone do not stop a book with
/// ten thousand 64 MiB images, or a spine repeating one 32 MiB
/// chapter ten thousand times (amplification). The whole book is
/// held in memory, so totals are bounded; values sit far above
/// legitimate books (including image-heavy manga EPUBs).
const MAX_ZIP_ENTRIES: usize = 10_000;
const MAX_MANIFEST_ITEMS: usize = 10_000;
const MAX_SPINE_ITEMS: usize = 5_000;
const MAX_CHAPTERS: usize = 5_000;
const MAX_TOTAL_CHAPTER_BYTES: usize = 256 * 1024 * 1024;
const MAX_TOTAL_CSS_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_FONT_BYTES: usize = 128 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
/// 章ごとに持つ CSS（`<link>` と `<style>` をつないだもの）の合計と、章が読む CSS ファイルの
/// 合計の上限。章は最大 5000 あり、1 つの CSS（最大 16 MiB）を全章から読めるので、
/// 上限が無いと章の数 × 16 MiB を確保する。手元の見本 12 冊では、章ごとの CSS の合計が
/// 最大 1.6 MB だった。
const MAX_TOTAL_CHAPTER_CSS_BYTES: usize = 64 * 1024 * 1024;
/// CB7（7z）の展開器が使うメモリ（辞書・モデル・ヘッダーの buffer）の上限（KiB）。
/// 7-Zip の既定から最大圧縮までの LZMA2 の辞書は 16〜64 MiB なので、256 MiB に十分収まる。
#[cfg(feature = "cb7")]
const MAX_CB7_DECODER_MEMORY_KIB: usize = 256 * 1024;
pub(crate) const MAX_TOC_ENTRIES: usize = 10_000;
const MAX_METADATA_VALUES: usize = 256;
const MAX_METADATA_VALUE_BYTES: usize = 64 * 1024;

fn read_entry<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Result<String> {
    let file = zip.by_name(name).map_err(Error::zip)?;
    // Reject on the declared size before spending decompression
    // CPU; the take() cap below still guards a lying header.
    if file.size() > MAX_ENTRY_BYTES {
        return Err(Error::limit_exceeded("entry size"));
    }
    let mut buf = String::new();
    file.take(MAX_ENTRY_BYTES + 1).read_to_string(&mut buf)?;
    if buf.len() as u64 > MAX_ENTRY_BYTES {
        return Err(Error::limit_exceeded("entry size"));
    }
    Ok(buf)
}

fn read_resource<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Option<Vec<u8>> {
    let file = zip.by_name(name).ok()?;
    if file.size() > MAX_RESOURCE_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_RESOURCE_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_RESOURCE_BYTES {
        return None;
    }
    Some(buf)
}

/// 章が読む CSS を、同じファイルは 1 度だけ読んで返す。読んだ量の合計が
/// `MAX_TOTAL_CHAPTER_CSS_BYTES` を超えるファイルは、無いものとして扱う。
fn load_linked_sheet<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    raw_cache: &mut HashMap<String, Option<String>>,
    css_files: &mut Vec<(String, String)>,
    linked_bytes: &mut usize,
    href: &str,
) -> Option<String> {
    if let Some(cached) = raw_cache.get(href) {
        return cached.clone();
    }
    let loaded = read_entry(zip, href).ok().filter(|css| {
        if linked_bytes.saturating_add(css.len()) > MAX_TOTAL_CHAPTER_CSS_BYTES {
            return false;
        }
        *linked_bytes += css.len();
        true
    });
    if let Some(css) = &loaded {
        if !css_files.iter().any(|(h, _)| h == href) {
            css_files.push((href.to_string(), css.clone()));
        }
    }
    raw_cache.insert(href.to_string(), loaded.clone());
    loaded
}

/// Resolve `href` relative to the directory of `base` inside the archive.
/// Resolve `href` relative to the archive path `base` (fragment stripped).
pub fn resolve_href(base: &str, href: &str) -> String {
    resolve(base, href)
}

fn resolve(base: &str, href: &str) -> String {
    let href = href.split('#').next().unwrap_or(href);
    let href = href.split('?').next().unwrap_or(href);
    let decoded = percent_decode(href).replace('\\', "/");
    // Archive-absolute hrefs resolve from the archive root, never
    // from the host filesystem: entries are only ever looked up
    // by name inside the zip, and `..` is clamped at the root.
    if let Some(rooted) = decoded.strip_prefix('/') {
        return normalize_str(rooted);
    }
    match base.rfind('/') {
        Some(pos) => normalize_str(&format!("{}/{}", &base[..pos], decoded)),
        None => normalize_str(&decoded),
    }
}

/// 本の中の名前を引くための `resolve`。スキームを持つ参照（`file:`・`http:` など）と、
/// アーカイブの根より上へ出る `..` は、本の外を指すので `None` にする（`resolve` は
/// `..` を根で止めるが、こちらは断る）。`#` 以降と `?` 以降は落とす。
pub(crate) fn resolve_inside_book(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with("//") || url_scheme(href).is_some() {
        return None;
    }
    let href = href.split('#').next().unwrap_or(href);
    let href = href.split('?').next().unwrap_or(href);
    let decoded = percent_decode(href).replace('\\', "/");
    // 復号した後にスキームや `//` が現れる形（`%66ile:` など）も断る。
    if decoded.starts_with("//") || url_scheme(&decoded).is_some() {
        return None;
    }
    let joined = match decoded.strip_prefix('/') {
        Some(rooted) => rooted.to_string(),
        None => match base.rfind('/') {
            Some(pos) => format!("{}/{}", &base[..pos], decoded),
            None => decoded,
        },
    };
    let mut parts: Vec<&str> = Vec::new();
    for comp in joined.split('/') {
        match comp {
            ".." => {
                parts.pop()?;
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn normalize_str(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The URL scheme of `href`, normalised the way browsers do
/// before scheme dispatch: leading C0 controls/space stripped,
/// tab/newline/carriage-return removed anywhere, lowercased.
/// `None` for relative references.
fn url_scheme(href: &str) -> Option<String> {
    let stripped: String = href
        .trim_start_matches(|c: char| (c as u32) <= 0x20)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let colon = stripped.find(':')?;
    let scheme = &stripped[..colon];
    if scheme.is_empty()
        || !scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    // A colon after a path separator is not a scheme.
    if stripped[..colon].contains(['/', '?', '#']) {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

/// Schemes a link may carry out of the book. Everything else
/// (`javascript:`, `data:`, `file:`, `vbscript:`, `blob:`, ...)
/// is dropped so a crafted book cannot hand the host application
/// a dangerous URL to open.
fn scheme_allowed(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "mailto" | "tel")
}

/// `s` を `max` バイト以下に、文字の境界で切り詰める。
/// `String::truncate` は境界でない位置を渡すと panic するので、入力の長さを
/// 抑えるときは必ずこちらを使う。
pub(crate) fn truncate_to_char_boundary(s: &mut String, max: usize) {
    if s.len() > max {
        s.truncate(s.floor_char_boundary(max));
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            // 2 バイトが文字の途中で切れていても panic しないよう、バイト列のまま読む。
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        if a.key.as_ref() == name {
            Some(a.value.clone().into_owned())
        } else {
            None
        }
    })
}

const MAX_RENDITIONS: usize = 64;

fn push_capped(list: &mut Vec<String>, value: String) {
    if list.len() < MAX_METADATA_VALUES && !list.contains(&value) {
        list.push(value);
    }
}

/// All `epub:type` values in a document, deduplicated in
/// document order (capped). A lightweight attribute scan; the
/// full parse keeps per-element types in `ElemRef`.
fn scan_epub_types(xhtml: &str) -> Vec<String> {
    let mut types: Vec<String> = Vec::new();
    let mut rest = xhtml;
    while let Some(pos) = rest.find("epub:type") {
        rest = &rest[pos + "epub:type".len()..];
        let trimmed = rest.trim_start();
        let Some(after_eq) = trimmed.strip_prefix('=') else {
            continue;
        };
        let after_eq = after_eq.trim_start();
        let Some(quote) = after_eq.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let Some(end) = after_eq[1..].find(quote) else {
            break;
        };
        for value in after_eq[1..1 + end].split_whitespace() {
            if types.len() >= 256 {
                return types;
            }
            if value.len() <= 128 && !types.iter().any(|t| t == value) {
                types.push(value.to_string());
            }
        }
        rest = &after_eq[1 + end..];
    }
    types
}

/// Parse container.xml rootfiles into rendition descriptors.
/// Attribute values are length-capped like other metadata.
fn parse_container(container: &str) -> Vec<PublicationRendition> {
    let cap = |v: Option<String>| {
        v.map(|mut s| {
            truncate_to_char_boundary(&mut s, 4096);
            decode_entities(&s)
        })
    };
    let mut renditions = Vec::new();
    let mut reader = quick_xml::Reader::from_str(container);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e))
                if e.name().as_ref() == "rootfile" =>
            {
                if renditions.len() >= MAX_RENDITIONS {
                    break;
                }
                let Some(package_href) = cap(attr(&e, "full-path")) else {
                    continue;
                };
                renditions.push(PublicationRendition {
                    index: renditions.len(),
                    package_href,
                    media_type: cap(attr(&e, "media-type")).unwrap_or_default(),
                    layout: cap(attr(&e, "rendition:layout")),
                    language: cap(attr(&e, "rendition:language")),
                    access_modes: cap(attr(&e, "rendition:accessMode"))
                        .map(|v| {
                            v.split_whitespace()
                                .take(32)
                                .map(|s| s.to_string())
                                .collect()
                        })
                        .unwrap_or_default(),
                    label: cap(attr(&e, "rendition:label")),
                    media: cap(attr(&e, "rendition:media")),
                    title: None,
                    selected: false,
                });
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    renditions
}

/// Fill rendition descriptors from each package document's
/// metadata (title/language/layout/access modes) when the
/// container attributes did not declare them. Unreadable
/// renditions keep their container-level data.
fn enrich_renditions<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    renditions: &mut [PublicationRendition],
) {
    for rendition in renditions.iter_mut() {
        let Ok(opf) = read_entry(zip, &rendition.package_href) else {
            continue;
        };
        let mut reader = quick_xml::Reader::from_str(&opf);
        let mut capture: Option<String> = None;
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(e)) => {
                    let name = e.name();
                    match name.as_ref() {
                        "dc:title" | "dc:language" => {
                            capture = Some(name.as_ref().to_string());
                        }
                        "meta" => {
                            if let Some(prop) = attr(&e, "property") {
                                if matches!(prop.as_str(), "rendition:layout" | "schema:accessMode")
                                {
                                    capture = Some(prop);
                                }
                            }
                        }
                        // Metadata is over; stop scanning.
                        "manifest" | "spine" => break,
                        _ => {}
                    }
                }
                Ok(quick_xml::events::Event::Text(t)) => {
                    if let Some(name) = &capture {
                        let value = decode_entities(&t).trim().to_string();
                        if !value.is_empty() && value.len() <= MAX_METADATA_VALUE_BYTES {
                            match name.as_str() {
                                "dc:title" => {
                                    rendition.title.get_or_insert(value);
                                }
                                "dc:language" => {
                                    rendition.language.get_or_insert(value);
                                }
                                "rendition:layout" => {
                                    rendition.layout.get_or_insert(value);
                                }
                                "schema:accessMode"
                                    if rendition.access_modes.len() < 32
                                        && !rendition.access_modes.contains(&value) =>
                                {
                                    rendition.access_modes.push(value);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Ok(quick_xml::events::Event::End(_)) => capture = None,
                Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }
}

/// Choose a rendition: explicit index (validated), else the
/// best preference score, else the first rootfile.
fn select_rendition(renditions: &[PublicationRendition], options: &OpenOptions) -> Result<usize> {
    if renditions.is_empty() {
        return Err(Error::missing("rootfile"));
    }
    if let Some(index) = options.rendition_index {
        if index >= renditions.len() {
            return Err(Error::missing("rendition index out of range"));
        }
        return Ok(index);
    }
    let mut best = 0usize;
    let mut best_score = i64::MIN;
    for (i, rendition) in renditions.iter().enumerate() {
        let mut score = 0i64;
        if let Some(layout) = &options.prefer_layout {
            if rendition.layout.as_deref() == Some(layout.as_str()) {
                score += 4;
            }
        }
        if let Some(language) = &options.prefer_language {
            if let Some(declared) = &rendition.language {
                let declared = declared.to_ascii_lowercase();
                let wanted = language.to_ascii_lowercase();
                if declared == wanted || declared.starts_with(&format!("{wanted}-")) {
                    score += 2;
                }
            }
        }
        if let Some(mode) = &options.prefer_access_mode {
            if rendition.access_modes.iter().any(|m| m == mode) {
                score += 1;
            }
        }
        if let (Some((w, h)), Some(media)) = (options.viewport, &rendition.media) {
            if crate::css::eval_media_query(media, w, h) {
                score += 8;
            } else {
                score -= 8;
            }
        }
        if score > best_score {
            best_score = score;
            best = i;
        }
    }
    Ok(best)
}

/// List the renditions of an EPUB without opening one.
/// Aozora text files have a single implicit rendition and
/// return an empty list.
pub fn list_renditions(path: &Path) -> Result<Vec<PublicationRendition>> {
    crate::epub::guard(|| list_renditions_unguarded(path))
}

fn list_renditions_unguarded(path: &Path) -> Result<Vec<PublicationRendition>> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("text"))
    {
        return Ok(Vec::new());
    }
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let container = read_entry(&mut zip, "META-INF/container.xml")?;
    let mut renditions = parse_container(&container);
    enrich_renditions(&mut zip, &mut renditions);
    Ok(renditions)
}

/// Pixel dimensions from an image header (PNG/JPEG/GIF/WebP/
/// BMP), without decoding the image. `None` when unrecognised
/// or implausible.
fn guess_image_media_type(href: &str, bytes: &[u8]) -> String {
    let lower = href.to_ascii_lowercase();
    let by_ext = if lower.ends_with(".png") {
        Some("image/png")
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        Some("image/jpeg")
    } else if lower.ends_with(".gif") {
        Some("image/gif")
    } else if lower.ends_with(".webp") {
        Some("image/webp")
    } else if lower.ends_with(".svg") || lower.ends_with(".svgz") {
        Some("image/svg+xml")
    } else if lower.ends_with(".bmp") {
        Some("image/bmp")
    } else if lower.ends_with(".avif") {
        Some("image/avif")
    } else {
        None
    };
    if let Some(media_type) = by_ext {
        return media_type.to_string();
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png".to_string()
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg".to_string()
    } else if bytes.starts_with(b"GIF8") {
        "image/gif".to_string()
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp".to_string()
    } else if String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).contains("<svg") {
        "image/svg+xml".to_string()
    } else {
        "application/octet-stream".to_string()
    }
}

/// SVG intrinsic size from `width`/`height` attributes on the
/// root element, falling back to the `viewBox` size. Only the
/// document head is scanned; values are plausibility-capped.
fn svg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let svg_at = head.find("<svg")?;
    let tag_end = head[svg_at..].find('>')? + svg_at;
    let tag = &head[svg_at..tag_end];
    let plausible = |w: f32, h: f32| {
        (w > 0.0 && h > 0.0 && w <= 100_000.0 && h <= 100_000.0)
            .then_some((w.round() as u32, h.round() as u32))
    };
    let attr = |name: &str| -> Option<String> {
        // Require a space before the name so `stroke-width` does
        // not answer for `width`.
        let pat = format!(" {name}=\"");
        let pos = tag.find(&pat)?;
        let rest = &tag[pos + pat.len()..];
        let end = rest.find('"')?;
        Some(rest[..end].to_string())
    };
    let attr_num = |name: &str| -> Option<f32> {
        let value = attr(name)?;
        let digits: String = value
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        digits.parse().ok()
    };
    if let (Some(w), Some(h)) = (attr_num("width"), attr_num("height")) {
        if let Some(size) = plausible(w, h) {
            return Some(size);
        }
    }
    let view_box = attr("viewBox")?;
    let parts: Vec<f32> = view_box
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    if parts.len() == 4 {
        return plausible(parts[2], parts[3]);
    }
    None
}

pub(crate) fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let plausible =
        |(w, h): (u32, u32)| (w > 0 && h > 0 && w <= 100_000 && h <= 100_000).then_some((w, h));
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return plausible((w, h));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
        let h = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
        return plausible((w, h));
    }
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let w = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
        let h = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
        return plausible((w.unsigned_abs(), h.unsigned_abs()));
    }
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        // VP8X carries canvas size minus one as 24-bit LE.
        if &bytes[12..16] == b"VP8X" {
            let w = 1 + (bytes[24] as u32 | (bytes[25] as u32) << 8 | (bytes[26] as u32) << 16);
            let h = 1 + (bytes[27] as u32 | (bytes[28] as u32) << 8 | (bytes[29] as u32) << 16);
            return plausible((w, h));
        }
        if &bytes[12..16] == b"VP8 " && bytes.len() >= 30 {
            // Lossy keyframe: 14-bit width/height after the
            // frame tag and start code.
            let w = u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3fff;
            let h = u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3fff;
            return plausible((w as u32, h as u32));
        }
        if &bytes[12..16] == b"VP8L" && bytes.len() >= 25 {
            // Lossless: 14-bit (width-1, height-1) packed after
            // the 0x2f signature byte.
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let w = (bits & 0x3fff) + 1;
            let h = ((bits >> 14) & 0x3fff) + 1;
            return plausible((w, h));
        }
        return None;
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        // AVIF/HEIF: 縦横は ispe の箱にある。画素は復号しない
        // （AVIF も HEIF も縦横を読むだけで、描かない）。
        if let Some(pos) = bytes.windows(4).position(|w| w == b"ispe") {
            let at = pos + 4 + 4; // version/flags
            if at + 8 <= bytes.len() {
                let w = u32::from_be_bytes(bytes[at..at + 4].try_into().ok()?);
                let h = u32::from_be_bytes(bytes[at + 4..at + 8].try_into().ok()?);
                return plausible((w, h));
            }
        }
        return None;
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0xFF, 0xD8]) {
        // Walk JPEG segments to a start-of-frame marker.
        let mut pos = 2usize;
        while pos + 9 < bytes.len() {
            if bytes[pos] != 0xFF {
                return None;
            }
            let marker = bytes[pos + 1];
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                let h = u16::from_be_bytes(bytes[pos + 5..pos + 7].try_into().ok()?) as u32;
                let w = u16::from_be_bytes(bytes[pos + 7..pos + 9].try_into().ok()?) as u32;
                return plausible((w, h));
            }
            let len = u16::from_be_bytes(bytes[pos + 2..pos + 4].try_into().ok()?) as usize;
            if len < 2 {
                return None;
            }
            pos += 2 + len;
        }
    }
    None
}

/// Page size declared by an XHTML viewport meta or an SVG
/// viewBox/width/height, when present.
fn xhtml_page_size(xhtml: &str) -> Option<(u32, u32)> {
    let mut reader = quick_xml::Reader::from_str(xhtml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                match e.name().as_ref() {
                    "meta" if attr(&e, "name").as_deref() == Some("viewport") => {
                        if let Some(content) = attr(&e, "content") {
                            if let Some(size) = parse_viewport(&content) {
                                return Some(size);
                            }
                        }
                    }
                    "svg" => {
                        if let Some(view_box) = attr(&e, "viewBox") {
                            let parts: Vec<f32> = view_box
                                .split(|c: char| c.is_whitespace() || c == ',')
                                .filter(|p| !p.is_empty())
                                .filter_map(|p| p.parse().ok())
                                .collect();
                            if parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0 {
                                return Some((parts[2].round() as u32, parts[3].round() as u32));
                            }
                        }
                        let parse_dim = |v: Option<String>| {
                            v.and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
                                .filter(|v| *v > 0.0)
                                .map(|v| v.round() as u32)
                        };
                        if let (Some(w), Some(h)) =
                            (parse_dim(attr(&e, "width")), parse_dim(attr(&e, "height")))
                        {
                            return Some((w, h));
                        }
                    }
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// First image reference (`<img src>` / SVG `<image href>`) in a
/// page document, resolved against the page href. External and
/// data: references are skipped.
fn first_page_image_href(xhtml: &str, page_href: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_str(xhtml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                let reference = match e.name().as_ref() {
                    "img" => attr(&e, "src"),
                    "image" => attr(&e, "href").or_else(|| attr(&e, "xlink:href")),
                    _ => None,
                };
                if let Some(reference) = reference {
                    let reference = decode_entities(&reference);
                    let lower = reference.to_ascii_lowercase();
                    if !lower.starts_with("data:")
                        && !lower.contains("://")
                        && !reference.trim().is_empty()
                    {
                        return Some(resolve(page_href, &reference));
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// Natural-order sort key: digit runs compare numerically, so
/// `page2.jpg` sorts before `page10.jpg`.
fn natural_key(name: &str) -> Vec<(bool, u64, String)> {
    let mut key = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut num = c.to_digit(10).unwrap() as u64;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                num = num.saturating_mul(10).saturating_add(d as u64);
                chars.next();
            }
            key.push((true, num, String::new()));
        } else {
            let mut text = c.to_lowercase().collect::<String>();
            while let Some(&c) = chars.peek() {
                if c.is_ascii_digit() {
                    break;
                }
                text.extend(c.to_lowercase());
                chars.next();
            }
            key.push((false, 0, text));
        }
    }
    key
}

fn is_cbz_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".avif", ".svg", ".svgz",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// Assemble a comic book (CBZ/CB7) from image entries and an
/// optional ComicInfo.xml text. Entries are sorted in natural
/// filename order; the first page is the cover.
pub(crate) fn comic_book(
    path: &Path,
    media_type: &str,
    mut entries: Vec<(String, Vec<u8>)>,
    comic_info: Option<String>,
) -> Result<Book> {
    entries.retain(|(name, _)| is_cbz_image(name));
    if entries.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    if entries.len() > MAX_SPINE_ITEMS {
        return Err(Error::limit_exceeded("comic page count"));
    }
    entries.sort_by(|a, b| {
        natural_key(&a.0)
            .cmp(&natural_key(&b.0))
            .then(a.0.cmp(&b.0))
    });

    let mut title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Comics open right-to-left by default, as in Hayate Reader;
    // ComicInfo `<Manga>No</Manga>` switches to left-to-right.
    let mut vertical = true;
    let mut metadata = Metadata::default();
    if let Some(info) = comic_info {
        let mut reader = quick_xml::Reader::from_str(&info);
        let mut capture: Option<String> = None;
        let mut series = String::new();
        let mut number = String::new();
        let mut info_title = String::new();
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(e)) => {
                    capture = Some(e.name().as_ref().to_string());
                }
                Ok(quick_xml::events::Event::Text(t)) => {
                    let value = decode_entities(&t).trim().to_string();
                    if value.is_empty() {
                        continue;
                    }
                    match capture.as_deref() {
                        Some("Title") if info_title.is_empty() => info_title = value,
                        Some("Series") if series.is_empty() => series = value,
                        Some("Number") if number.is_empty() => number = value,
                        Some("Manga") => {
                            vertical = value != "No";
                        }
                        Some(
                            "Writer" | "Penciller" | "Inker" | "Colorist" | "Letterer"
                            | "CoverArtist" | "Editor",
                        ) => {
                            for name in value.split(',') {
                                let name = name.trim();
                                if !name.is_empty()
                                    && metadata.creators.len() < 256
                                    && !metadata.creators.iter().any(|c| c == name)
                                {
                                    metadata.creators.push(name.to_string());
                                }
                            }
                        }
                        Some("LanguageISO") if metadata.language.is_none() => {
                            metadata.language = Some(value)
                        }
                        Some("Publisher") if metadata.publisher.is_none() => {
                            metadata.publisher = Some(value)
                        }
                        Some("Summary") if metadata.description.is_none() => {
                            metadata.description = Some(value)
                        }
                        Some("Year") if metadata.date.is_none() => metadata.date = Some(value),
                        Some("Genre") => {
                            for genre in value.split(',') {
                                let genre = genre.trim();
                                if !genre.is_empty() && metadata.subjects.len() < 256 {
                                    metadata.subjects.push(genre.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        if !info_title.is_empty() {
            title = info_title;
        } else if !series.is_empty() {
            title = if number.is_empty() {
                series.clone()
            } else {
                format!("{series} {number}")
            };
        }
        metadata.titles = vec![title.clone()];
        if !series.is_empty() {
            metadata.series = Some(series);
            if !number.is_empty() {
                metadata.series_index = Some(number);
            }
        }
    }

    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    let mut pages: Vec<FixedLayoutPage> = Vec::new();
    for (index, (name, bytes)) in entries.into_iter().enumerate() {
        total_image_bytes = total_image_bytes.saturating_add(bytes.len());
        if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
            return Err(Error::limit_exceeded("total image bytes"));
        }
        let (width, height) = match image_dimensions(&bytes) {
            Some((w, h)) => (Some(w), Some(h)),
            None => match svg_dimensions(&bytes) {
                Some((w, h)) => (Some(w), Some(h)),
                None => (None, None),
            },
        };
        let page_media_type = guess_image_media_type(&name, &bytes);
        images.insert(name.clone(), bytes);
        pages.push(FixedLayoutPage {
            spine_index: index,
            chapter_index: None,
            href: name.clone(),
            idref: None,
            linear: true,
            width,
            height,
            image: Some(FixedLayoutImage {
                href: name,
                media_type: page_media_type,
                width,
                height,
            }),
            page_spread: None,
        });
    }
    if pages.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    let cover = pages.first().and_then(|page| {
        page.image.as_ref().map(|image| Cover {
            href: image.href.clone(),
            media_type: image.media_type.clone(),
        })
    });
    Ok(Book {
        title,
        vertical,
        page_progression: if vertical {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        },
        images: shared_images(images),
        cover,
        fixed_layout: true,
        rendition: Rendition {
            layout: Some("pre-paginated".to_string()),
            spread: Some("auto".to_string()),
            ..Rendition::default()
        },
        fixed_layout_pages: pages,
        metadata,
        renditions: vec![PublicationRendition {
            index: 0,
            media_type: media_type.to_string(),
            layout: Some("pre-paginated".to_string()),
            selected: true,
            ..PublicationRendition::default()
        }],
        ..Book::default()
    })
}

fn comic_entry_wanted(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    !name.starts_with("__MACOSX/") && !base.starts_with('.') && !name.ends_with('/')
}

/// Open a CBZ (comic zip): image entries in natural filename
/// order become fixed-layout pages, the same public shape as a
/// pre-paginated EPUB. The same entry/size caps as EPUB apply.
/// `ComicInfo.xml`, when present, supplies title and reading
/// direction; the first page is the cover.
pub(crate) fn open_cbz(path: &Path) -> Result<Book> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut names: Vec<String> = Vec::new();
    let mut comic_info: Option<String> = None;
    // 申告された大きさの合計。読み始める前に、ページ数と画像の合計の上限で断る
    // （すべて読んでから調べると、上限を超える量をメモリに持ってしまう）。
    let mut declared_total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(Error::zip)?;
        let name = entry.name().map_err(Error::zip)?.replace('\\', "/");
        if !comic_entry_wanted(&name) {
            continue;
        }
        let base = name.rsplit('/').next().unwrap_or(&name);
        if base.eq_ignore_ascii_case("comicinfo.xml") {
            comic_info = Some(name);
        } else if is_cbz_image(&name) {
            if names.len() >= MAX_SPINE_ITEMS {
                return Err(Error::limit_exceeded("comic page count"));
            }
            // `read_resource` が読まない大きすぎる項目は、合計に入れない。
            if entry.size() <= MAX_RESOURCE_BYTES {
                declared_total = declared_total.saturating_add(entry.size());
            }
            if declared_total > MAX_TOTAL_IMAGE_BYTES as u64 {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            names.push(name);
        }
    }
    let comic_info = comic_info.and_then(|name| read_entry(&mut zip, &name).ok());
    let mut entries = Vec::new();
    // 申告を信用しないので、実際に読んだ量でも合計を数え、超えたらその場でやめる。
    let mut total = 0usize;
    for name in names {
        if let Some(bytes) = read_resource(&mut zip, &name) {
            total = total.saturating_add(bytes.len());
            if total > MAX_TOTAL_IMAGE_BYTES {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            entries.push((name, bytes));
        }
    }
    comic_book(path, "application/x-cbz", entries, comic_info)
}

/// Open a CB7 (comic 7z) with sevenz-rust2 (Apache-2.0, pure
/// Rust; LZMA/LZMA2/Copy coders). Same page assembly and caps
/// as CBZ. Declared entry sizes are not trusted: each entry is
/// read through a bounded reader and the running total is
/// capped. Encrypted archives error out (no password support).
#[cfg(not(feature = "cb7"))]
pub(crate) fn open_cb7(_path: &Path) -> Result<Book> {
    Err(Error::unsupported("cb7 (feature `cb7` is disabled)"))
}

#[cfg(feature = "cb7")]
pub(crate) fn open_cb7(path: &Path) -> Result<Book> {
    use std::io::Read as _;
    // 辞書（LZMA2）・モデル（PPMd）の確保量を、ヘッダーが申告した値のまま
    // 受けると 4 GiB ほどを確保しようとする。上限を渡して、確保の前に断る。
    let file = std::fs::File::open(path)?;
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
        file,
        sevenz_rust2::Password::empty(),
        MAX_CB7_DECODER_MEMORY_KIB,
    )
    .map_err(|e| match e {
        sevenz_rust2::Error::MaxMemLimited { .. } => Error::limit_exceeded("cb7 decoder memory"),
        _ => Error::unsupported("cb7 archive"),
    })?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut comic_info: Option<String> = None;
    let mut total = 0usize;
    let mut count = 0usize;
    let mut failure: Option<Error> = None;
    let result = reader.for_each_entries(|entry, data| {
        count += 1;
        if count > MAX_ZIP_ENTRIES {
            failure = Some(Error::limit_exceeded("cb7 entry count"));
            return Ok(false);
        }
        let name = entry.name.replace('\\', "/");
        if entry.is_directory || !comic_entry_wanted(&name) {
            return Ok(true);
        }
        let base = name.rsplit('/').next().unwrap_or(&name);
        let is_info = base.eq_ignore_ascii_case("comicinfo.xml");
        if !is_info && !is_cbz_image(&name) {
            return Ok(true);
        }
        if entries.len() > MAX_SPINE_ITEMS {
            failure = Some(Error::limit_exceeded("comic page count"));
            return Ok(false);
        }
        // 1 項目で読める量は、合計の残りまで。
        let cap = if is_info {
            4 * 1024 * 1024
        } else {
            MAX_TOTAL_IMAGE_BYTES.saturating_sub(total)
        };
        let mut bytes = Vec::new();
        std::io::Read::take(&mut *data, cap as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > cap {
            failure = Some(Error::limit_exceeded("cb7 entry bytes"));
            return Ok(false);
        }
        total = total.saturating_add(bytes.len());
        if total > MAX_TOTAL_IMAGE_BYTES + 4 * 1024 * 1024 {
            failure = Some(Error::limit_exceeded("total image bytes"));
            return Ok(false);
        }
        if is_info {
            comic_info = Some(String::from_utf8_lossy(&bytes).into_owned());
        } else {
            entries.push((name, bytes));
        }
        Ok(true)
    });
    if let Some(err) = failure {
        return Err(err);
    }
    result.map_err(|_| Error::unsupported("cb7 archive"))?;
    comic_book(path, "application/x-cb7", entries, comic_info)
}

pub fn open(path: &Path) -> Result<Book> {
    open_with_options(path, &OpenOptions::default())
}

/// Open a book choosing a rendition (multiple renditions).
/// The default is the first rootfile in container.xml.
pub fn open_with_options(path: &Path, options: &OpenOptions) -> Result<Book> {
    crate::epub::guard(|| open_with_options_unguarded(path, options))
}

fn open_with_options_unguarded(path: &Path, options: &OpenOptions) -> Result<Book> {
    #[cfg(test)]
    fault::check("open");
    // Aozora-format plain text is dispatched by extension; a
    // broken .epub still errors as a zip, never as text.
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("text"))
    {
        return crate::aozora::open_aozora(path);
    }
    if path.file_name().is_some_and(|n| {
        n.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".warc.gz")
    }) {
        return crate::formats::open_warc(path);
    }
    if path.file_name().is_some_and(|n| {
        let name = n.to_string_lossy().to_ascii_lowercase();
        name.ends_with(".cbt.gz") || name.ends_with(".tar.gz")
    }) {
        return crate::formats::open_cbt(path);
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
    {
        return open_cbz(path);
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cb7") || e.eq_ignore_ascii_case("7z"))
    {
        return open_cb7(path);
    }
    // Single HTML / Markdown / FB2, dispatched by extension.
    match path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm" | "xhtml") => return crate::formats::open_html(path),
        Some("mhtml" | "mht") => return crate::formats::open_mhtml(path),
        Some("warc") => return crate::formats::open_warc(path),
        Some("md" | "markdown") => return crate::formats::open_markdown(path),
        Some("fb2") => return crate::formats::open_fb2(path),
        Some("mobi" | "azw" | "azw3" | "prc") => return crate::mobi::open_mobi(path),
        Some("pdb") => return crate::formats::open_pdb(path),
        Some("pdf") => return crate::pdf::open_pdf(path),
        Some("djvu" | "djv") => {
            // DjVu は、解析器の保守の状況から対応を外した。
            // 壊れた zip として失敗させず、対応していない形式として返す。
            return Err(Error::unsupported("djvu format"));
        }
        Some("cbr" | "rar") => {
            // CBR（RAR の漫画）は、解析器の保守の状況と上限の問題から対応を外した。
            return Err(Error::unsupported("cbr format"));
        }
        Some("rtf") => return crate::documents::open_rtf(path),
        Some("docx") => return crate::documents::open_docx(path),
        Some("odt") => return crate::documents::open_odt(path),
        Some("xps" | "oxps") => return crate::documents::open_xps(path),
        Some("chm") => {
            // Microsoft Compiled HTML Help: ITSF container with
            // LZX-compressed HTML. The MIT-labelled libchm has
            // unclear provenance (formerly vendored LGPL chmlib
            // C sources), so CHM is reported unsupported
            // explicitly; see docs/epub-coverage.md.
            return Err(Error::unsupported("chm format"));
        }
        Some("lit") => {
            // Microsoft Reader LIT: not supported by policy.
            // Reported unsupported explicitly instead of
            // failing as a broken zip.
            return Err(Error::unsupported("lit format"));
        }
        Some("kfx" | "azw8" | "kfx-zip") => return crate::kfx::open_kfx(path),
        Some("cbt" | "tar") => return crate::formats::open_cbt(path),
        Some("fbz") => return crate::formats::open_fbz(path),
        Some("webpub") => return crate::formats::open_webpub(path),
        Some("rst") => {
            return crate::formats::open_markup(path, crate::formats::MarkupKind::RestructuredText)
        }
        Some("org") => return crate::formats::open_markup(path, crate::formats::MarkupKind::Org),
        Some("adoc" | "asciidoc") => {
            return crate::formats::open_markup(path, crate::formats::MarkupKind::AsciiDoc)
        }
        Some("tex" | "latex") => {
            return crate::formats::open_markup(path, crate::formats::MarkupKind::Tex)
        }
        Some("iba") => {
            // iBooks Author project: proprietary index.xml
            // layout document, not a reading format. The
            // exported .ibooks package is EPUB-shaped and opens
            // through the EPUB path below.
            return Err(Error::unsupported("iba format"));
        }
        Some("azw4" | "azw1" | "tpz" | "topaz" | "acsm" | "lrf" | "cba" | "cbc") => {
            // DRM wrappers / proprietary containers with no
            // DRM-free reading path in this core.
            return Err(Error::unsupported("drm or proprietary ebook format"));
        }
        Some("zip") => {
            // An EPUB renamed .zip still opens as EPUB; anything
            // else follows the plain-ZIP rules in formats.rs (the
            // same discrimination as Hayate Reader's).
            let is_epub = std::fs::File::open(path)
                .and_then(|f| zip::ZipArchive::new(f).map_err(std::io::Error::other))
                .map(|mut z| z.by_name("META-INF/container.xml").is_ok())
                .unwrap_or(false);
            if !is_epub {
                return crate::formats::open_zip_book(path);
            }
        }
        _ => {}
    }
    let file = std::fs::File::open(path)?;
    open_epub_archive(file, options)
}

/// Open an EPUB held in memory, with the same checks as a file.
pub fn open_epub_bytes(bytes: &[u8], options: &OpenOptions) -> Result<Book> {
    crate::epub::guard(|| open_epub_archive(std::io::Cursor::new(bytes), options))
}

/// The EPUB reader proper: the same for a file and for bytes in memory.
fn open_epub_archive<R: Read + Seek>(source: R, options: &OpenOptions) -> Result<Book> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }

    // container.xml -> renditions -> selected OPF path
    let container = read_entry(&mut zip, "META-INF/container.xml")?;
    let mut renditions = parse_container(&container);
    if renditions.is_empty() {
        return Err(Error::missing("rootfile"));
    }
    enrich_renditions(&mut zip, &mut renditions);
    let selected_rendition = select_rendition(&renditions, options)?;
    renditions[selected_rendition].selected = true;
    let opf_path = renditions[selected_rendition].package_href.clone();
    let opf = read_entry(&mut zip, &opf_path)?;

    // OPF: manifest, spine, title, progression direction
    let mut reader = quick_xml::Reader::from_str(&opf);
    let mut manifest = Manifest::default();
    // (idref, linear, itemref properties)
    let mut spine: Vec<(String, bool, String)> = Vec::new();
    let mut spine_toc: Option<String> = None;
    // CFI step of the spine element among package children.
    let mut spine_cfi_step = 6usize;
    let mut package_depth = 0usize;
    let mut package_children = 0usize;
    let mut title = String::new();
    let mut metadata = Metadata::default();
    let mut cover_id: Option<String> = None;
    let mut fixed_layout = false;
    let mut vertical = false;
    let mut page_progression = PageProgressionDirection::Ltr;
    let mut rendition = Rendition::default();
    let mut guide_raw: Vec<(String, String, String)> = Vec::new();
    let mut unique_identifier_id: Option<String> = None;
    let mut identifiers: Vec<(Option<String>, String)> = Vec::new();
    let mut overlay_durations: HashMap<String, u64> = HashMap::new();
    // Element whose text is being captured, plus its `property`
    // attribute for <meta property="rendition:layout"> and its
    // `id` for dc:identifier selection.
    // (element, property, id, opf:role, opf:file-as)
    #[allow(clippy::type_complexity)]
    let mut capture: Option<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = None;
    // Refining role/file-as metas, applied after the parse.
    let mut refinements: Vec<(String, String, String)> = Vec::new();
    loop {
        let event = reader.read_event().map_err(Error::xml)?;
        let is_empty = matches!(event, quick_xml::events::Event::Empty(_));
        match event {
            quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) => {
                // Track direct package children so the CFI spine
                // step is right even with extra package elements.
                if e.name().as_ref() == "package" {
                    package_depth = 1;
                } else if package_depth == 1 {
                    package_children += 1;
                    if e.name().as_ref() == "spine" {
                        spine_cfi_step = package_children * 2;
                    }
                    if !is_empty {
                        package_depth = 2;
                    }
                } else if package_depth > 1 && !is_empty {
                    package_depth += 1;
                }
                match e.name().as_ref() {
                    "package" => {
                        unique_identifier_id = attr(&e, "unique-identifier");
                    }
                    "reference" => {
                        if guide_raw.len() < MAX_TOC_ENTRIES {
                            if let Some(href) = attr(&e, "href") {
                                guide_raw.push((
                                    attr(&e, "type").unwrap_or_default(),
                                    attr(&e, "title").unwrap_or_default(),
                                    decode_entities(&href),
                                ));
                            }
                        }
                    }
                    "item" => {
                        if manifest.len() >= MAX_MANIFEST_ITEMS {
                            return Err(Error::limit_exceeded("manifest item count"));
                        }
                        if let (Some(id), Some(href)) = (attr(&e, "id"), attr(&e, "href")) {
                            manifest.insert(
                                id,
                                ManifestItem {
                                    href: decode_entities(&href),
                                    media: attr(&e, "media-type").unwrap_or_default(),
                                    properties: attr(&e, "properties").unwrap_or_default(),
                                    fallback: attr(&e, "fallback"),
                                    media_overlay: attr(&e, "media-overlay"),
                                },
                            );
                        }
                    }
                    "itemref" => {
                        let itemref_properties = attr(&e, "properties").unwrap_or_default();
                        {
                            for prop in itemref_properties.split_whitespace() {
                                match prop {
                                    "rendition:layout-pre-paginated" => {
                                        fixed_layout = true;
                                        rendition
                                            .layout
                                            .get_or_insert_with(|| "pre-paginated".to_string());
                                    }
                                    _ => {
                                        if let Some(v) = prop.strip_prefix("rendition:orientation-")
                                        {
                                            rendition
                                                .orientation
                                                .get_or_insert_with(|| v.to_string());
                                        } else if let Some(v) =
                                            prop.strip_prefix("rendition:spread-")
                                        {
                                            rendition.spread.get_or_insert_with(|| v.to_string());
                                        } else if let Some(v) = prop.strip_prefix("rendition:flow-")
                                        {
                                            rendition.flow.get_or_insert_with(|| v.to_string());
                                        }
                                    }
                                }
                            }
                        }
                        if spine.len() >= MAX_SPINE_ITEMS {
                            return Err(Error::limit_exceeded("spine item count"));
                        }
                        if let Some(idref) = attr(&e, "idref") {
                            let linear = attr(&e, "linear").as_deref() != Some("no");
                            spine.push((idref, linear, itemref_properties));
                        }
                    }
                    "spine" => {
                        match attr(&e, "page-progression-direction").as_deref() {
                            Some("rtl") => {
                                vertical = true;
                                page_progression = PageProgressionDirection::Rtl;
                            }
                            Some("ltr") => {
                                page_progression = PageProgressionDirection::Ltr;
                            }
                            _ => {}
                        }
                        spine_toc = attr(&e, "toc");
                    }
                    "meta" => {
                        if attr(&e, "name").as_deref() == Some("cover") {
                            cover_id = attr(&e, "content");
                        }
                        if let Some(prop) = attr(&e, "property") {
                            let refines =
                                attr(&e, "refines").map(|r| r.trim_start_matches('#').to_string());
                            capture = Some(("meta".to_string(), Some(prop), refines, None, None));
                        }
                    }
                    name if name.starts_with("dc:") => {
                        capture = Some((
                            name.to_string(),
                            None,
                            attr(&e, "id"),
                            attr(&e, "opf:role"),
                            attr(&e, "opf:file-as"),
                        ));
                    }
                    _ => {}
                }
            }
            quick_xml::events::Event::Text(t) => {
                if let Some((name, prop, elem_id, elem_role, elem_file_as)) = &capture {
                    let mut value = decode_entities(&t).trim().to_string();
                    truncate_to_char_boundary(&mut value, MAX_METADATA_VALUE_BYTES);
                    if !value.is_empty() {
                        match (name.as_str(), prop.as_deref()) {
                            ("dc:title", _) => {
                                if metadata.titles.len() < MAX_METADATA_VALUES {
                                    metadata.titles.push(value.clone());
                                }
                                if title.is_empty() {
                                    title = value;
                                }
                            }
                            ("dc:creator", _) => {
                                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                                if metadata.creators.len() < MAX_METADATA_VALUES {
                                    metadata.creators.push(value.clone());
                                    metadata.creator_details.push(Creator {
                                        name: value,
                                        role: elem_role.as_deref().and_then(normalize_role),
                                        file_as: elem_file_as.clone(),
                                        id: elem_id.clone(),
                                    });
                                }
                            }
                            ("dc:language", _) => {
                                if metadata.languages.len() < MAX_METADATA_VALUES {
                                    metadata.languages.push(value.clone());
                                }
                                metadata.language.get_or_insert(value);
                            }
                            ("dc:identifier", _) => {
                                if identifiers.len() < MAX_METADATA_VALUES {
                                    identifiers.push((elem_id.clone(), value.clone()));
                                }
                                if metadata.identifiers.len() < MAX_METADATA_VALUES {
                                    metadata.identifiers.push(value.clone());
                                }
                                metadata.identifier.get_or_insert(value);
                            }
                            ("dc:subject", _) => {
                                if metadata.subjects.len() < MAX_METADATA_VALUES {
                                    metadata.subjects.push(value)
                                }
                            }
                            ("dc:contributor", _) => {
                                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                                if metadata.contributors.len() < MAX_METADATA_VALUES {
                                    metadata.contributors.push(value.clone());
                                    metadata.contributor_details.push(Creator {
                                        name: value,
                                        role: elem_role.as_deref().and_then(normalize_role),
                                        file_as: elem_file_as.clone(),
                                        id: elem_id.clone(),
                                    });
                                }
                            }
                            ("dc:type", _) => {
                                metadata.dc_type.get_or_insert(value);
                            }
                            ("dc:format", _) => {
                                metadata.format.get_or_insert(value);
                            }
                            ("dc:source", _) => {
                                metadata.source.get_or_insert(value);
                            }
                            ("dc:relation", _) => {
                                metadata.relation.get_or_insert(value);
                            }
                            ("dc:coverage", _) => {
                                metadata.coverage.get_or_insert(value);
                            }
                            ("dc:rights", _) => {
                                metadata.rights.get_or_insert(value);
                            }
                            ("dc:publisher", _) => {
                                metadata.publisher.get_or_insert(value);
                            }
                            ("dc:description", _) => {
                                metadata.description.get_or_insert(value);
                            }
                            ("dc:date", _) => {
                                metadata.date.get_or_insert(value);
                            }
                            ("meta", Some("rendition:layout")) => {
                                if value == "pre-paginated" {
                                    fixed_layout = true;
                                }
                                rendition.layout.get_or_insert(value);
                            }
                            ("meta", Some("rendition:orientation")) => {
                                rendition.orientation.get_or_insert(value);
                            }
                            ("meta", Some("rendition:spread")) => {
                                rendition.spread.get_or_insert(value);
                            }
                            ("meta", Some("rendition:flow")) => {
                                rendition.flow.get_or_insert(value);
                            }
                            ("meta", Some("media:duration")) => {
                                if let (Some(id), Some(ms)) =
                                    (elem_id.clone(), parse_clock_ms(&value))
                                {
                                    overlay_durations.insert(id, ms);
                                }
                            }
                            ("meta", Some("schema:accessMode")) => {
                                push_capped(&mut metadata.accessibility.access_modes, value);
                            }
                            ("meta", Some("schema:accessModeSufficient")) => {
                                if metadata.accessibility.access_mode_sufficient.len()
                                    < MAX_METADATA_VALUES
                                {
                                    metadata.accessibility.access_mode_sufficient.push(
                                        value
                                            .split(',')
                                            .map(|v| v.trim().to_string())
                                            .filter(|v| !v.is_empty())
                                            .collect(),
                                    );
                                }
                            }
                            ("meta", Some("schema:accessibilityFeature")) => {
                                push_capped(&mut metadata.accessibility.features, value);
                            }
                            ("meta", Some("schema:accessibilityHazard")) => {
                                push_capped(&mut metadata.accessibility.hazards, value);
                            }
                            ("meta", Some("schema:accessibilitySummary")) => {
                                metadata.accessibility.summary.get_or_insert(value);
                            }
                            ("meta", Some("dcterms:conformsTo")) => {
                                push_capped(&mut metadata.accessibility.conforms_to, value);
                            }
                            ("meta", Some("a11y:certifiedBy")) => {
                                metadata.accessibility.certified_by.get_or_insert(value);
                            }
                            ("meta", Some("a11y:certifierCredential")) => {
                                metadata
                                    .accessibility
                                    .certifier_credential
                                    .get_or_insert(value);
                            }
                            ("meta", Some("a11y:certifierReport")) => {
                                metadata.accessibility.certifier_report.get_or_insert(value);
                            }
                            ("meta", Some("rendition:viewport"))
                                if rendition.viewport.is_none() =>
                            {
                                rendition.viewport = parse_viewport(&value);
                            }
                            ("meta", Some(prop @ ("role" | "file-as"))) => {
                                if let Some(target) = elem_id {
                                    if refinements.len() < MAX_METADATA_VALUES {
                                        refinements.push((target.clone(), prop.to_string(), value));
                                    }
                                }
                            }
                            ("meta", Some(prop)) => match prop {
                                "dcterms:modified" => {
                                    metadata.modified.get_or_insert(value);
                                }
                                "belongs-to-collection" => {
                                    metadata.series.get_or_insert(value);
                                }
                                "group-position" => {
                                    metadata.series_index.get_or_insert(value);
                                }
                                _ => {
                                    if metadata.meta_properties.len() < MAX_METADATA_VALUES {
                                        metadata.meta_properties.push((prop.to_string(), value));
                                    }
                                }
                            },
                            _ => {}
                        }
                    }
                }
            }
            quick_xml::events::Event::End(e) => {
                package_depth = package_depth.saturating_sub(1);
                if capture
                    .as_ref()
                    .map(|(name, _, _, _, _)| name.as_str() == e.name().as_ref())
                    .unwrap_or(false)
                {
                    capture = None;
                }
            }
            quick_xml::events::Event::Eof => break,
            _ => {}
        }
    }

    // An itemref whose idref names no manifest item is not part of the
    // reading order: Hayate Reader drops it before numbering the spine, and
    // `spine_index` (and so the chapter numbers and CFI steps built on it)
    // must count the same items.
    spine.retain(|(idref, _, _)| manifest.contains_key(idref));

    for (target, prop, value) in refinements {
        for creator in metadata
            .creator_details
            .iter_mut()
            .chain(metadata.contributor_details.iter_mut())
        {
            if creator.id.as_deref() == Some(target.as_str()) {
                match prop.as_str() {
                    // A refining role wins over opf:role, the
                    // last one wins, and a value that is not a
                    // role code removes the role.
                    "role" => creator.role = normalize_role(&value),
                    _ => creator.file_as = Some(value.clone()),
                }
            }
        }
    }

    // Unique identifier for font deobfuscation: the dc:identifier
    // named by package/@unique-identifier, else the first one.
    let unique_id: Option<String> = unique_identifier_id
        .as_ref()
        .and_then(|id| {
            identifiers
                .iter()
                .find(|(elem_id, _)| elem_id.as_deref() == Some(id.as_str()))
                .map(|(_, value)| value.clone())
        })
        .or_else(|| identifiers.first().map(|(_, value)| value.clone()));
    let obfuscated = read_entry(&mut zip, "META-INF/encryption.xml")
        .map(|xml| parse_encryption(&xml, &opf_path))
        .unwrap_or_default();

    // Collect CSS text; scan it for writing-mode. manifest に書かれた順に
    // 集める（CSS は後に書いたものが勝つので、順が表示を決める）。
    let css_hrefs: Vec<String> = manifest
        .values()
        .map(|item| effective_item(&manifest, item))
        .filter(|item| item.media == "text/css")
        .map(|item| resolve(&opf_path, &item.href))
        .collect();
    let mut css_all = String::new();
    let mut css_files: Vec<(String, String)> = Vec::new();
    let mut seen_css: std::collections::HashSet<String> = Default::default();
    for href in css_hrefs {
        if !seen_css.insert(href.clone()) {
            continue;
        }
        if let Ok(css) = read_entry(&mut zip, &href) {
            if css_all.len() + css.len() > MAX_TOTAL_CSS_BYTES {
                return Err(Error::limit_exceeded("total CSS size"));
            }
            let squashed: String = css.chars().filter(|c| !c.is_whitespace()).collect();
            if squashed.contains("writing-mode:vertical")
                || squashed.contains("-epub-writing-mode:vertical")
            {
                vertical = true;
            }
            css_all.push_str(&css);
            css_all.push('\n');
            css_files.push((href, css));
        }
    }

    // Collect font resources.
    let mut fonts: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_font_bytes = 0usize;
    for item in manifest.values() {
        let item = effective_item(&manifest, item);
        let m = item.media.as_str();
        if m.starts_with("font/")
            || m.starts_with("application/font")
            || m.starts_with("application/x-font")
            || m == "application/vnd.ms-opentype"
        {
            let full = resolve(&opf_path, &item.href);
            if fonts.contains_key(&full) {
                continue;
            }
            if let Some(mut buf) = read_resource(&mut zip, &full) {
                total_font_bytes += buf.len();
                if total_font_bytes > MAX_TOTAL_FONT_BYTES {
                    return Err(Error::limit_exceeded("total font size"));
                }
                if let (Some(algo), Some(uid)) = (obfuscated.get(&full), unique_id.as_deref()) {
                    deobfuscate_font(&mut buf, *algo, uid);
                }
                fonts.insert(full, buf);
            }
        }
    }

    // Collect image resources.
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    for item in manifest.values() {
        let item = effective_item(&manifest, item);
        if item.media.starts_with("image/") {
            let full = resolve(&opf_path, &item.href);
            if images.contains_key(&full) {
                continue;
            }
            if let Some(buf) = read_resource(&mut zip, &full) {
                total_image_bytes += buf.len();
                if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                    return Err(Error::limit_exceeded("total image size"));
                }
                images.insert(full, buf);
            }
        }
    }

    let mut chapters = Vec::new();
    let mut total_chapter_bytes = 0usize;
    for entry in spine_chapter_entries(
        &opf_path,
        &manifest,
        spine
            .iter()
            .map(|(idref, linear, _properties)| (idref.as_str(), *linear)),
    ) {
        if chapters.len() >= MAX_CHAPTERS {
            return Err(Error::limit_exceeded("chapter count"));
        }
        if let Ok(xhtml) = read_entry(&mut zip, &entry.href) {
            total_chapter_bytes += xhtml.len();
            if total_chapter_bytes > MAX_TOTAL_CHAPTER_BYTES {
                return Err(Error::limit_exceeded("total chapter size"));
            }
            let semantic_types = scan_epub_types(&xhtml);
            chapters.push(Chapter {
                href: entry.href,
                xhtml,
                semantic_types,
                linear: entry.linear,
                spine_index: entry.spine_index,
                idref: Some(entry.idref),
            });
        }
    }

    // Per-chapter stylesheets: linked sheets and <style>
    // elements in document order, internal @import expanded.
    // A chapter that declares none falls back to the book-wide
    // CSS (None). Sheets pulled in here join css_files so
    // @font-face resolution sees them too.
    let mut chapter_css: Vec<Option<String>> = Vec::with_capacity(chapters.len());
    {
        let mut raw_cache: HashMap<String, Option<String>> = css_files
            .iter()
            .map(|(href, css)| (href.clone(), Some(css.clone())))
            .collect();
        // 章が読む CSS の合計（異なるファイルごとに 1 回数える）と、章ごとにつないだ
        // CSS の合計。どちらも上限を超えたら、それ以降の章は本全体の CSS だけで組む。
        let mut linked_css_bytes = 0usize;
        let mut chapter_css_bytes = 0usize;
        for chapter in &chapters {
            let refs = chapter_style_refs(&chapter.xhtml);
            if refs.is_empty() || chapter_css_bytes >= MAX_TOTAL_CHAPTER_CSS_BYTES {
                chapter_css.push(None);
                continue;
            }
            let mut joined = String::new();
            for style_ref in refs {
                let (css_text, base_href, media) = match style_ref {
                    ChapterStyleRef::Inline(css) => (css, chapter.href.clone(), None),
                    ChapterStyleRef::Link { href, media } => {
                        if href.contains("://") {
                            continue;
                        }
                        let full = resolve(&chapter.href, &href);
                        let text = load_linked_sheet(
                            &mut zip,
                            &mut raw_cache,
                            &mut css_files,
                            &mut linked_css_bytes,
                            &full,
                        );
                        match text {
                            Some(css) => (css, full, media),
                            None => continue,
                        }
                    }
                };
                let mut load = |href: &str| -> Option<String> {
                    load_linked_sheet(
                        &mut zip,
                        &mut raw_cache,
                        &mut css_files,
                        &mut linked_css_bytes,
                        href,
                    )
                };
                let mut visited = vec![base_href.clone()];
                let expanded =
                    expand_css_imports(&css_text, &base_href, 0, &mut visited, &mut load);
                match media {
                    Some(media) if !media.trim().is_empty() => {
                        joined.push_str(&format!("@media {} {{\n{}\n}}\n", media.trim(), expanded));
                    }
                    _ => {
                        joined.push_str(&expanded);
                        joined.push('\n');
                    }
                }
                if joined.len() > MAX_TOTAL_CSS_BYTES {
                    truncate_to_char_boundary(&mut joined, MAX_TOTAL_CSS_BYTES);
                    break;
                }
            }
            let squashed: String = joined.chars().filter(|c| !c.is_whitespace()).collect();
            if squashed.contains("writing-mode:vertical")
                || squashed.contains("-epub-writing-mode:vertical")
            {
                vertical = true;
            }
            // 章ごとの写しは章の数だけ持つので、合計が上限を超える章は持たない。
            if chapter_css_bytes.saturating_add(joined.len()) > MAX_TOTAL_CHAPTER_CSS_BYTES {
                chapter_css.push(None);
                continue;
            }
            chapter_css_bytes += joined.len();
            chapter_css.push(Some(joined));
        }
    }

    let cover = manifest.cover_item(cover_id.as_deref()).map(|item| {
        let item = cover_effective_item(&manifest, item);
        Cover {
            href: resolve(&opf_path, &item.href),
            media_type: item.media.clone(),
        }
    });

    let (toc, landmarks, page_list) = load_toc(
        &mut zip,
        &opf_path,
        &manifest,
        spine_toc.as_deref(),
        &chapters,
    );
    let guide = resolve_guide(guide_raw, &opf_path, &chapters);
    let media_overlays = load_media_overlays(
        &mut zip,
        &opf_path,
        &manifest,
        &chapters,
        &overlay_durations,
    );

    // Fixed-layout pages: dimensions + page image per spine
    // item, for hosts that show pre-paginated books as images.
    let fixed_layout_pages: Vec<FixedLayoutPage> = if fixed_layout {
        let media_by_href: HashMap<String, String> = manifest
            .values()
            .map(|item| {
                let item = effective_item(&manifest, item);
                (resolve(&opf_path, &item.href), item.media.clone())
            })
            .collect();
        spine
            .iter()
            .enumerate()
            .filter_map(|(spine_index, (idref, linear, properties))| {
                let item = effective_item(&manifest, manifest.get(idref)?);
                let href = resolve(&opf_path, &item.href);
                let chapter_index = chapters.iter().position(|c| c.spine_index == spine_index);
                let page_spread = properties.split_whitespace().find_map(|prop| match prop {
                    "page-spread-left" | "rendition:page-spread-left" => Some(PageSpreadSide::Left),
                    "page-spread-right" | "rendition:page-spread-right" => {
                        Some(PageSpreadSide::Right)
                    }
                    "page-spread-center" | "rendition:page-spread-center" => {
                        Some(PageSpreadSide::Center)
                    }
                    _ => None,
                });
                let image_href = if item.media.starts_with("image/") {
                    Some(href.clone())
                } else {
                    chapter_index.and_then(|ci| first_page_image_href(&chapters[ci].xhtml, &href))
                };
                let image = image_href.map(|image_href| {
                    let dims = images
                        .get(&image_href)
                        .and_then(|bytes| image_dimensions(bytes));
                    FixedLayoutImage {
                        media_type: media_by_href.get(&image_href).cloned().unwrap_or_default(),
                        width: dims.map(|d| d.0),
                        height: dims.map(|d| d.1),
                        href: image_href,
                    }
                });
                let declared = chapter_index
                    .and_then(|ci| xhtml_page_size(&chapters[ci].xhtml))
                    .or(rendition.viewport)
                    .or_else(|| {
                        image
                            .as_ref()
                            .and_then(|img| Some((img.width?, img.height?)))
                    });
                Some(FixedLayoutPage {
                    spine_index,
                    chapter_index,
                    href,
                    idref: Some(idref.clone()),
                    linear: *linear,
                    width: declared.map(|d| d.0),
                    height: declared.map(|d| d.1),
                    image,
                    page_spread,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    // Publication identifier from META-INF/metadata.xml fills
    // in when the package document declares none.
    if metadata.identifier.is_none() {
        if let Ok(xml) = read_entry(&mut zip, "META-INF/metadata.xml") {
            let mut reader = quick_xml::Reader::from_str(&xml);
            let mut in_identifier = false;
            loop {
                match reader.read_event() {
                    Ok(quick_xml::events::Event::Start(e)) => {
                        in_identifier = e.name().as_ref().ends_with("identifier");
                    }
                    Ok(quick_xml::events::Event::Text(t)) if in_identifier => {
                        let value = decode_entities(&t).trim().to_string();
                        if !value.is_empty() && value.len() <= MAX_METADATA_VALUE_BYTES {
                            metadata.identifier = Some(value);
                            break;
                        }
                    }
                    Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                    _ => {}
                }
            }
        }
    }

    let mut content_features: Vec<String> = manifest
        .values()
        .flat_map(|item| item.properties.split_whitespace().map(str::to_string))
        .collect();
    content_features.sort();
    content_features.dedup();
    Ok(Book {
        title,
        chapters,
        vertical,
        page_progression,
        css: css_all,
        css_files,
        chapter_css,
        fonts,
        images: shared_images(images),
        toc,
        metadata,
        cover,
        fixed_layout,
        landmarks,
        page_list,
        guide,
        rendition,
        media_overlays,
        spine_cfi_step,
        fixed_layout_pages,
        renditions,
        selected_rendition,
        unknown_annotations: Vec::new(),
        content_features,
    })
}

#[derive(Clone)]
pub(crate) struct ManifestItem {
    pub(crate) href: String,
    pub(crate) media: String,
    pub(crate) properties: String,
    pub(crate) fallback: Option<String>,
    pub(crate) media_overlay: Option<String>,
}

/// OPF の manifest。項目を id で引けて、`values()` は
/// manifest に書かれた順（文書の順）に回る。
///
/// `HashMap` で持つと並びが実行ごとに変わり、CSS を集める順（後に書いた
/// ものが勝つ）や、同じ性質の項目が複数あるときにどれを選ぶかが実行ごとに
/// 変わる。同じ id が 2 回書かれたときは、項目の中身は後のもので置き換え、
/// 位置は最初に書かれた所のままにする（`get` が返す中身は `HashMap` のときと同じ）。
#[derive(Default)]
pub(crate) struct Manifest {
    /// 書かれた順の項目。
    items: Vec<ManifestItem>,
    /// id から `items` の位置への索引。id の文字列はここだけに持つ。
    index: HashMap<String, usize>,
}

impl Manifest {
    /// 異なる id の数。
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// 項目を足す。同じ id があれば、位置を保ったまま中身を置き換える。
    pub(crate) fn insert(&mut self, id: String, item: ManifestItem) {
        match self.index.get(&id) {
            Some(&position) => self.items[position] = item,
            None => {
                self.index.insert(id, self.items.len());
                self.items.push(item);
            }
        }
    }

    pub(crate) fn get(&self, id: &str) -> Option<&ManifestItem> {
        self.index.get(id).map(|&position| &self.items[position])
    }

    pub(crate) fn contains_key(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }

    /// 表紙の項目。`cover-image` を持つ項目のうち書かれた順の最初のもの。
    /// 無ければ、`<meta name="cover" content="id">` が指す項目。
    /// `epub::open` と `lazy::epub_info` が同じ規則で選ぶための入口。
    pub(crate) fn cover_item(&self, cover_meta_id: Option<&str>) -> Option<&ManifestItem> {
        self.values()
            .find(|item| {
                item.properties
                    .split_whitespace()
                    .any(|p| p == "cover-image")
            })
            .or_else(|| cover_meta_id.and_then(|id| self.get(id)))
    }

    /// 目次の文書（`nav` を持つ項目のうち書かれた順の最初のもの）。
    pub(crate) fn nav_item(&self) -> Option<&ManifestItem> {
        self.values()
            .find(|item| item.properties.split_whitespace().any(|p| p == "nav"))
    }

    /// 書かれた順の項目。
    pub(crate) fn values(&self) -> impl Iterator<Item = &ManifestItem> {
        self.items.iter()
    }
}

impl std::ops::Index<&str> for Manifest {
    type Output = ManifestItem;

    fn index(&self, id: &str) -> &ManifestItem {
        // 呼ぶ側は `contains_key` で確かめてから引く（`HashMap` の添字と同じ約束）。
        &self.items[self.index[id]]
    }
}

/// One spine item that is a chapter.
pub(crate) struct SpineChapterEntry {
    /// Archive path of the chapter document.
    pub(crate) href: String,
    pub(crate) idref: String,
    pub(crate) linear: bool,
    /// Position in the spine without the `itemref`s that name no manifest
    /// item (see [`Chapter::spine_index`]).
    pub(crate) spine_index: usize,
}

/// The chapters of a spine, with the rules both [`open`] and the lazy
/// opening share: an `itemref` that names no manifest item is not part of
/// the reading order and is not counted in `spine_index`; the item's
/// fallback chain picks the document actually read; XHTML, DTBook, legacy
/// HTML and SVG documents are chapters, other items (raster images, ...)
/// are not.
pub(crate) fn spine_chapter_entries<'a>(
    opf_path: &str,
    manifest: &Manifest,
    spine: impl Iterator<Item = (&'a str, bool)>,
) -> Vec<SpineChapterEntry> {
    let mut out = Vec::new();
    let known = spine.filter(|(idref, _)| manifest.contains_key(idref));
    for (spine_index, (idref, linear)) in known.enumerate() {
        let item = effective_item(manifest, &manifest[idref]);
        if matches!(
            item.media.as_str(),
            "application/xhtml+xml"
                | "application/x-dtbook+xml"
                | "text/html"
                | "text/x-oeb1-document"
                // An SVG document in the spine is a chapter of its own
                // (Hayate Reader reads it as one); its `<svg>` becomes
                // one inline image.
                | "image/svg+xml"
        ) {
            out.push(SpineChapterEntry {
                href: resolve(opf_path, &item.href),
                idref: idref.to_string(),
                linear,
                spine_index,
            });
        }
    }
    out
}

/// Media types this core can consume directly. Manifest items of
/// other types are followed through their `fallback` chain.
fn media_supported(media: &str) -> bool {
    matches!(
        media,
        "application/xhtml+xml"
            | "application/x-dtbook+xml"
            | "text/html"
            | "text/x-oeb1-document"
            | "text/css"
            | "application/x-dtbncx+xml"
            | "application/smil+xml"
            | "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/svg+xml"
    ) || media.starts_with("font/")
        || media.starts_with("application/font")
        || media.starts_with("application/x-font")
        || media == "application/vnd.ms-opentype"
}

/// 項目から `fallback` をたどった鎖（先頭は項目自身）。たどるのは最大 16 回で、
/// 循環と、manifest に無い id で止まる。
fn fallback_chain<'a>(manifest: &'a Manifest, item: &'a ManifestItem) -> Vec<&'a ManifestItem> {
    let mut chain: Vec<&ManifestItem> = vec![item];
    let mut seen: Vec<&str> = Vec::new();
    let mut current = item;
    for _ in 0..16 {
        let Some(next_id) = current.fallback.as_deref() else {
            break;
        };
        if seen.contains(&next_id) {
            break;
        }
        seen.push(next_id);
        match manifest.get(next_id) {
            Some(next) => {
                chain.push(next);
                current = next;
            }
            None => break,
        }
    }
    chain
}

/// Follow a manifest item's fallback chain to the first item
/// whose media type is supported. Cycle-safe, depth-capped.
pub(crate) fn effective_item<'a>(
    manifest: &'a Manifest,
    item: &'a ManifestItem,
) -> &'a ManifestItem {
    // Walk the fallback chain once, collecting candidates.
    let chain = fallback_chain(manifest, item);
    // XHTML is richer than DTBook/OEB text: when a DTBook (or
    // legacy HTML) item falls back to XHTML, prefer the XHTML.
    if item.media != "application/xhtml+xml" {
        if let Some(xhtml) = chain
            .iter()
            .find(|candidate| candidate.media == "application/xhtml+xml")
        {
            return xhtml;
        }
    }
    chain
        .into_iter()
        .find(|candidate| media_supported(&candidate.media))
        .unwrap_or(item)
}

/// 表紙の項目の、実際に使う項目。表紙は画像そのものが目的なので、
/// `effective_item` の「XHTML の代替を優先する」規則（spine の文書向け）は当てず、
/// 項目自身から `fallback` をたどって最初の対応する画像を返す。
/// 鎖に画像が無ければ `effective_item` と同じ項目を返す。
pub(crate) fn cover_effective_item<'a>(
    manifest: &'a Manifest,
    item: &'a ManifestItem,
) -> &'a ManifestItem {
    fallback_chain(manifest, item)
        .into_iter()
        .find(|candidate| {
            matches!(
                candidate.media.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml"
            )
        })
        .unwrap_or_else(|| effective_item(manifest, item))
}

/// Parse `rendition:viewport` content (`width=1200, height=1600`).
fn parse_viewport(value: &str) -> Option<(u32, u32)> {
    let mut width = None;
    let mut height = None;
    for part in value.split(',') {
        let (k, v) = part.split_once('=')?;
        match k.trim() {
            "width" => width = v.trim().parse().ok(),
            "height" => height = v.trim().parse().ok(),
            _ => {}
        }
    }
    Some((width?, height?))
}

/// SHA-1 (FIPS 180-1), implemented locally to avoid a new
/// dependency for one 20-byte key derivation.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// Font obfuscation algorithms from META-INF/encryption.xml.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Obfuscation {
    /// IDPF: XOR first 1040 bytes with SHA-1(unique identifier).
    Idfp,
    /// Adobe: XOR first 1024 bytes with the UUID bytes.
    Adobe,
}

/// Parse META-INF/encryption.xml into archive-path -> algorithm.
/// Only font obfuscation algorithms are recognised; real DRM
/// encryption is left untouched (and will fail to load as a font).
fn parse_encryption(xml: &str, opf_path: &str) -> HashMap<String, Obfuscation> {
    let mut map = HashMap::new();
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut algorithm: Option<Obfuscation> = None;
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                let name = e.name();
                let local = name.as_ref().rsplit(':').next().unwrap_or("");
                match local {
                    "EncryptionMethod" => {
                        algorithm = match attr(&e, "Algorithm").as_deref() {
                            Some("http://www.idpf.org/2008/embedding") => Some(Obfuscation::Idfp),
                            Some("http://ns.adobe.com/pdf/enc#RC") => Some(Obfuscation::Adobe),
                            _ => None,
                        };
                    }
                    "CipherReference" => {
                        if let (Some(algo), Some(uri)) = (algorithm, attr(&e, "URI")) {
                            let uri = decode_entities(&uri);
                            map.insert(resolve(opf_path, &uri), algo);
                            map.insert(normalize_str(&percent_decode(&uri)), algo);
                        }
                    }
                    "EncryptedData" => algorithm = None,
                    _ => {}
                }
                if map.len() > MAX_MANIFEST_ITEMS {
                    break;
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

/// Undo font obfuscation in place, per EPUB 3.3 § Font
/// Obfuscation. `unique_id` is the package unique identifier.
fn deobfuscate_font(bytes: &mut [u8], algo: Obfuscation, unique_id: &str) {
    let (key, count): (Vec<u8>, usize) = match algo {
        Obfuscation::Idfp => {
            let uid: String = unique_id.chars().filter(|c| !c.is_whitespace()).collect();
            (sha1(uid.as_bytes()).to_vec(), 1040)
        }
        Obfuscation::Adobe => {
            let cleaned: String = unique_id
                .trim()
                .strip_prefix("urn:uuid:")
                .or_else(|| unique_id.trim().strip_prefix("URN:UUID:"))
                .unwrap_or(unique_id.trim())
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .collect();
            if !cleaned.len().is_multiple_of(2) || !cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
                return;
            }
            let key: Vec<u8> = (0..cleaned.len())
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&cleaned[i..i + 2], 16).ok())
                .collect();
            if key.is_empty() {
                return;
            }
            (key, 1024)
        }
    };
    for (i, byte) in bytes.iter_mut().take(count).enumerate() {
        *byte ^= key[i % key.len()];
    }
}

/// Load the table of contents (EPUB 3 nav first, NCX fallback),
/// plus landmarks and page-list from the nav document.
fn load_toc<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
    spine_toc: Option<&str>,
    chapters: &[Chapter],
) -> (Vec<TocEntry>, Vec<TocEntry>, Vec<TocEntry>) {
    let mut raw: Vec<(String, String, usize, Option<String>)> = Vec::new();
    let mut landmarks_raw: Vec<(String, String, usize, Option<String>)> = Vec::new();
    let mut page_list_raw: Vec<(String, String, usize, Option<String>)> = Vec::new();
    let mut base_path = String::new();
    let mut nav_base = String::new();

    if let Some(item) = manifest.nav_item() {
        let item = effective_item(manifest, item);
        base_path = resolve(opf_path, &item.href);
        nav_base = base_path.clone();
        if let Ok(nav) = read_entry(zip, &base_path) {
            raw = parse_nav(&nav);
            landmarks_raw = parse_nav_typed(&nav, "landmarks");
            page_list_raw = parse_nav_typed(&nav, "page-list");
        }
    }
    if raw.is_empty() {
        let ncx_item = spine_toc.and_then(|id| manifest.get(id)).or_else(|| {
            manifest
                .values()
                .find(|i| i.media == "application/x-dtbncx+xml")
        });
        if let Some(item) = ncx_item {
            let item = effective_item(manifest, item);
            base_path = resolve(opf_path, &item.href);
            if let Ok(ncx) = read_entry(zip, &base_path) {
                raw = parse_ncx(&ncx);
            }
        }
    }

    (
        resolve_entries(raw, &base_path, chapters),
        resolve_entries(landmarks_raw, &nav_base, chapters),
        resolve_entries(page_list_raw, &nav_base, chapters),
    )
}

/// Table-of-contents entries for a converter that builds its own
/// chapters (Aozora text): raw (label, `href#fragment`, depth, type)
/// tuples resolved against `chapters` with fragment char offsets.
pub(crate) fn resolve_toc_entries(
    raw: Vec<(String, String, usize, Option<String>)>,
    chapters: &[Chapter],
) -> Vec<TocEntry> {
    resolve_entries(raw, "", chapters)
}

/// Resolve raw (label, href, level) entries against chapters,
/// computing fragment char offsets.
fn resolve_entries(
    mut raw: Vec<(String, String, usize, Option<String>)>,
    base_path: &str,
    chapters: &[Chapter],
) -> Vec<TocEntry> {
    raw.truncate(MAX_TOC_ENTRIES);
    // Anchor offsets per chapter, computed lazily only for chapters the
    // entries actually point into with a fragment.
    let mut anchors_cache: HashMap<usize, HashMap<String, usize>> = HashMap::new();
    raw.into_iter()
        .map(|(label, href, level, epub_type)| {
            let (path_part, fragment) = match href.split_once('#') {
                Some((p, f)) => (p.to_string(), Some(percent_decode(f))),
                None => (href.clone(), None),
            };
            let resolved = match url_scheme(&path_part) {
                // Allowed external schemes pass through raw;
                // dangerous ones (javascript:, file:, data:, ...)
                // are dropped to an empty href.
                Some(scheme) if scheme_allowed(&scheme) => path_part,
                Some(_) => String::new(),
                None if path_part.is_empty() => base_path.to_string(),
                None => resolve(base_path, &path_part),
            };
            let chapter_index = chapters.iter().position(|c| c.href == resolved);
            let char_offset = match (chapter_index, &fragment) {
                (Some(ci), Some(frag)) => anchors_cache
                    .entry(ci)
                    .or_insert_with(|| {
                        // 行き先に要るのは id の文字位置だけなので、本文や意味情報を作らない軽い解析を使う。
                        parse_chapter_anchors(&chapters[ci].xhtml, &chapters[ci].href)
                    })
                    .get(frag)
                    .copied(),
                (Some(_), None) => Some(0),
                _ => None,
            };
            TocEntry {
                label,
                href: resolved,
                fragment,
                level,
                chapter_index,
                char_offset: char_offset.map(CharOffset),
                epub_type,
            }
        })
        .collect()
}

/// Resolve EPUB 2 guide references against chapters.
fn resolve_guide(
    raw: Vec<(String, String, String)>,
    opf_path: &str,
    chapters: &[Chapter],
) -> Vec<GuideEntry> {
    raw.into_iter()
        .map(|(kind, title, href)| {
            let entries = resolve_entries(vec![(title.clone(), href, 0, None)], opf_path, chapters);
            let entry = entries.into_iter().next();
            GuideEntry {
                kind,
                title,
                href: entry.as_ref().map(|e| e.href.clone()).unwrap_or_default(),
                fragment: entry.as_ref().and_then(|e| e.fragment.clone()),
                chapter_index: entry.as_ref().and_then(|e| e.chapter_index),
                char_offset: entry.and_then(|e| e.char_offset),
            }
        })
        .collect()
}

/// Parse a SMIL clock value (`1:02:03.5`, `02:03.5`, `12.5s`,
/// `500ms`, `2min`, `1h`) into milliseconds.
fn parse_clock_ms(value: &str) -> Option<u64> {
    let v = value.trim();
    if let Some(n) = v.strip_suffix("ms") {
        return n.trim().parse::<f64>().ok().map(|n| n.max(0.0) as u64);
    }
    if let Some(n) = v.strip_suffix("min") {
        return n
            .trim()
            .parse::<f64>()
            .ok()
            .map(|n| (n.max(0.0) * 60_000.0) as u64);
    }
    if let Some(n) = v.strip_suffix('s') {
        return n
            .trim()
            .parse::<f64>()
            .ok()
            .map(|n| (n.max(0.0) * 1000.0) as u64);
    }
    if let Some(n) = v.strip_suffix('h') {
        return n
            .trim()
            .parse::<f64>()
            .ok()
            .map(|n| (n.max(0.0) * 3_600_000.0) as u64);
    }
    let parts: Vec<&str> = v.split(':').collect();
    let secs: f64 = match parts.len() {
        1 => parts[0].parse().ok()?,
        2 => parts[0].parse::<f64>().ok()? * 60.0 + parts[1].parse::<f64>().ok()?,
        3 => {
            parts[0].parse::<f64>().ok()? * 3600.0
                + parts[1].parse::<f64>().ok()? * 60.0
                + parts[2].parse::<f64>().ok()?
        }
        _ => return None,
    };
    if secs.is_finite() && secs >= 0.0 {
        Some((secs * 1000.0) as u64)
    } else {
        None
    }
}

/// Load media overlays: for each manifest item with a
/// `media-overlay` attribute, parse the SMIL document's clips.
/// Playback is the host application's job.
fn load_media_overlays<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
    chapters: &[Chapter],
    durations: &HashMap<String, u64>,
) -> Vec<MediaOverlay> {
    const MAX_OVERLAYS: usize = 1_000;
    const MAX_CLIPS: usize = 100_000;
    let mut overlays = Vec::new();
    // 決まった順: 本文の href の順。同じ href の項目は manifest に書かれた順
    // （`sort_by` は安定なので、`values()` の順が保たれる）。
    let mut items: Vec<&ManifestItem> = manifest
        .values()
        .filter(|i| i.media_overlay.is_some())
        .collect();
    items.sort_by(|a, b| a.href.cmp(&b.href));
    for item in items {
        if overlays.len() >= MAX_OVERLAYS {
            break;
        }
        let Some(smil_item) = item.media_overlay.as_ref().and_then(|id| manifest.get(id)) else {
            continue;
        };
        let smil_item = effective_item(manifest, smil_item);
        let smil_href = resolve(opf_path, &smil_item.href);
        let Ok(smil) = read_entry(zip, &smil_href) else {
            continue;
        };
        let content_href = resolve(opf_path, &effective_item(manifest, item).href);
        let chapter_index = chapters.iter().position(|c| c.href == content_href);
        // クリップの行き先に要るのは id の文字位置だけなので、軽い解析を使う。
        let anchors =
            chapter_index.map(|ci| parse_chapter_anchors(&chapters[ci].xhtml, &chapters[ci].href));
        let mut clips = Vec::new();
        let mut reader = quick_xml::Reader::from_str(&smil);
        let mut text_src: Option<String> = None;
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                    let name = e.name();
                    let local = name.as_ref().rsplit(':').next().unwrap_or("");
                    match local {
                        "text" => text_src = attr(&e, "src").map(|s| decode_entities(&s)),
                        "audio" => {
                            if clips.len() >= MAX_CLIPS {
                                break;
                            }
                            let fragment = text_src
                                .as_deref()
                                .and_then(|s| s.split_once('#'))
                                .map(|(_, f)| percent_decode(f));
                            let char_offset = match (&anchors, &fragment) {
                                (Some(map), Some(frag)) => map.get(frag).copied(),
                                _ => None,
                            };
                            clips.push(OverlayClip {
                                fragment,
                                char_offset: char_offset.map(CharOffset),
                                audio_href: attr(&e, "src")
                                    .map(|s| resolve(&smil_href, &decode_entities(&s)))
                                    .unwrap_or_default(),
                                clip_begin_ms: attr(&e, "clipBegin")
                                    .and_then(|v| parse_clock_ms(&v))
                                    .unwrap_or(0),
                                clip_end_ms: attr(&e, "clipEnd").and_then(|v| parse_clock_ms(&v)),
                            });
                        }
                        _ => {}
                    }
                }
                Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        overlays.push(MediaOverlay {
            chapter_index,
            smil_href,
            duration_ms: item
                .media_overlay
                .as_ref()
                .and_then(|id| durations.get(id).copied()),
            clips,
        });
    }
    overlays
}

/// One stylesheet reference inside a content document, in
/// document order.
enum ChapterStyleRef {
    Link { href: String, media: Option<String> },
    Inline(String),
}

/// Stylesheets a chapter declares for itself: `<link
/// rel="stylesheet">` (alternate sheets are not applied) and
/// `<style>` elements, in document order.
fn chapter_style_refs(xhtml: &str) -> Vec<ChapterStyleRef> {
    let mut refs = Vec::new();
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else { break };
        let tag = &tail[1..gt];
        let name = tag_local_name(tag);
        let closing = tag.starts_with('/');
        rest = &tail[gt + 1..];
        if closing {
            continue;
        }
        match name.as_str() {
            "link" => {
                let rel = tag_attr(tag, "rel")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let rels: Vec<&str> = rel.split_whitespace().collect();
                if rels.contains(&"stylesheet") && !rels.contains(&"alternate") {
                    if let Some(href) = tag_attr(tag, "href") {
                        if refs.len() < 64 {
                            refs.push(ChapterStyleRef::Link {
                                href: decode_entities(&href),
                                media: tag_attr(tag, "media"),
                            });
                        }
                    }
                }
            }
            "style" => {
                // 閉じるタグが無ければ、残りはすべて CSS の本文で、後ろにタグは無い。
                // 以前は `rest` を進めずに次の `<style` を探したので、閉じない `<style` の
                // 繰り返しで探す量が二次になった。
                let Some(end) = find_ascii_ci(rest, "</style") else {
                    break;
                };
                let mut css = rest[..end].trim().to_string();
                if let Some(inner) = css
                    .strip_prefix("<![CDATA[")
                    .and_then(|c| c.strip_suffix("]]>"))
                {
                    css = inner.to_string();
                }
                if refs.len() < 64 && css.len() <= MAX_ENTRY_BYTES as usize {
                    refs.push(ChapterStyleRef::Inline(css));
                }
                rest = &rest[end..];
            }
            _ => {}
        }
    }
    refs
}

/// Expand internal `@import` statements in a stylesheet.
/// External imports are dropped (no network); cycles and
/// depth are capped; a media query on the import wraps the
/// expanded sheet in `@media`. `load` fetches a sheet by
/// archive path.
fn expand_css_imports(
    css: &str,
    base_href: &str,
    depth: usize,
    visited: &mut Vec<String>,
    load: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    if depth > 8 || !css.contains("@import") {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(pos) = rest.find("@import") {
        out.push_str(&rest[..pos]);
        let stmt = &rest[pos..];
        let Some(semi) = stmt.find(';') else {
            out.push_str(stmt);
            return out;
        };
        let statement = &stmt[..semi];
        rest = &stmt[semi + 1..];
        // Target: url(...) or a quoted string.
        let target = extract_css_url(statement).or_else(|| {
            let q = statement.find(['"', '\''])?;
            let quote = statement.as_bytes()[q] as char;
            let tail = &statement[q + 1..];
            let end = tail.find(quote)?;
            Some(tail[..end].to_string())
        });
        let Some(target) = target else { continue };
        if target.contains("://") || target.starts_with("data:") {
            continue;
        }
        let href = resolve(base_href, &target);
        if visited.contains(&href) {
            continue;
        }
        let Some(sheet) = load(&href) else { continue };
        visited.push(href.clone());
        let expanded = expand_css_imports(&sheet, &href, depth + 1, visited, load);
        visited.pop();
        // Trailing conditions: drop `layer [name]` and
        // `supports(...)`; what remains is a media query.
        let after = statement
            .split_once(')')
            .map(|(_, a)| a)
            .unwrap_or("")
            .trim();
        let mut media = after.to_string();
        if let Some(stripped) = media.strip_prefix("layer") {
            media = stripped
                .trim()
                .split_once(char::is_whitespace)
                .map(|(_, m)| m.trim().to_string())
                .unwrap_or_default();
        }
        if media.is_empty() {
            out.push_str(&expanded);
        } else {
            out.push_str(&format!("@media {media} {{\n{expanded}\n}}"));
        }
        out.push('\n');
        if out.len() > MAX_TOTAL_CSS_BYTES {
            break;
        }
    }
    out.push_str(rest);
    out
}

fn extract_css_url(statement: &str) -> Option<String> {
    let start = statement.find("url(")? + 4;
    let rest = &statement[start..];
    let end = rest.find(')')?;
    let url = rest[..end].trim().trim_matches(['"', '\'']);
    if url.is_empty() {
        None
    } else {
        Some(url.to_string())
    }
}

/// Parse an EPUB 3 nav document: the `epub:type="toc"` nav (or the
/// first nav), nested `ol`/`li`/`a`. Returns (label, href, level).
fn parse_nav(xhtml: &str) -> Vec<(String, String, usize, Option<String>)> {
    // Pick the toc nav region when several navs exist.
    let region = nav_region(xhtml).unwrap_or(xhtml);
    parse_nav_entries(region)
}

fn parse_nav_entries(region: &str) -> Vec<(String, String, usize, Option<String>)> {
    let mut entries = Vec::new();
    let mut ol_depth = 0usize;
    let mut link: Option<(String, String, Option<String>)> = None; // (href, label, epub:type)
    let mut rest = region;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if let Some((_, label, _)) = &mut link {
            label.push_str(&decode_entities(text));
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            "ol" | "ul" => {
                if closing {
                    ol_depth = ol_depth.saturating_sub(1);
                } else if !tag.ends_with('/') {
                    ol_depth += 1;
                }
            }
            "a" => {
                if closing {
                    if let Some((href, label, epub_type)) = link.take() {
                        let label = collapse_ws(&label);
                        if !href.is_empty() && !label.is_empty() && entries.len() < MAX_TOC_ENTRIES
                        {
                            entries.push((label, href, ol_depth.saturating_sub(1), epub_type));
                        }
                    }
                } else if let Some(href) = tag_attr(tag, "href") {
                    link = Some((
                        decode_entities(&href),
                        String::new(),
                        tag_attr(tag, "epub:type"),
                    ));
                }
            }
            _ => {}
        }
    }
    entries
}

/// Slice out the `<nav epub:type="toc">...</nav>` region if present.
fn nav_region(xhtml: &str) -> Option<&str> {
    nav_region_typed(xhtml, "toc").or_else(|| {
        // Fall back to the first nav of any type.
        let start = xhtml.find("<nav")?;
        let end = xhtml[start..]
            .find("</nav>")
            .map(|e| start + e + "</nav>".len())
            .unwrap_or(xhtml.len());
        Some(&xhtml[start..end])
    })
}

/// Slice out the nav region whose `epub:type` contains `kind`
/// (`toc`, `landmarks`, `page-list`).
fn nav_region_typed<'a>(xhtml: &'a str, kind: &str) -> Option<&'a str> {
    let mut search_from = 0;
    while let Some(pos) = xhtml[search_from..].find("<nav") {
        let start = search_from + pos;
        let Some(gt) = xhtml[start..].find('>') else {
            break;
        };
        let open_tag = &xhtml[start..start + gt];
        let end = xhtml[start..]
            .find("</nav>")
            .map(|e| start + e + "</nav>".len())
            .unwrap_or(xhtml.len());
        if tag_attr(open_tag, "epub:type")
            .map(|t| t.split_whitespace().any(|x| x == kind))
            .unwrap_or(false)
        {
            return Some(&xhtml[start..end]);
        }
        search_from = end;
    }
    None
}

/// Parse a typed nav (`landmarks` / `page-list`); empty when the
/// nav document has no such section.
fn parse_nav_typed(xhtml: &str, kind: &str) -> Vec<(String, String, usize, Option<String>)> {
    match nav_region_typed(xhtml, kind) {
        Some(region) => parse_nav_entries(region),
        None => Vec::new(),
    }
}

/// Parse an EPUB 2 NCX: nested `navPoint` under `navMap`.
fn parse_ncx(ncx: &str) -> Vec<(String, String, usize, Option<String>)> {
    // Stack of open navPoints: (open sequence, label, href, level).
    // Entries close child-first, so sort by open sequence at the end
    // to restore document order.
    let mut stack: Vec<(usize, Option<String>, Option<String>, usize)> = Vec::new();
    let mut done: Vec<(usize, String, String, usize)> = Vec::new();
    let mut seq = 0usize;
    let mut in_text = false;
    let mut rest = ncx;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if in_text {
            if let Some((_, label, _, _)) = stack.last_mut() {
                let decoded = decode_entities(text);
                match label {
                    Some(l) => l.push_str(&decoded),
                    None => *label = Some(decoded),
                }
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            "navpoint" => {
                if closing {
                    if let Some((seq, label, href, level)) = stack.pop() {
                        if let (Some(label), Some(href)) = (label, href) {
                            let label = collapse_ws(&label);
                            if !label.is_empty() && !href.is_empty() {
                                done.push((seq, label, href, level));
                            }
                        }
                    }
                } else if !tag.ends_with('/') && stack.len() < MAX_ELEMENT_DEPTH {
                    let level = stack.len();
                    stack.push((seq, None, None, level));
                    seq += 1;
                }
            }
            "text" => in_text = !closing,
            "content" if !closing => {
                if let (Some(src), Some((_, _, href, _))) = (tag_attr(tag, "src"), stack.last_mut())
                {
                    *href = Some(decode_entities(&src));
                }
            }
            _ => {}
        }
    }
    done.sort_by_key(|(seq, _, _, _)| *seq);
    done.into_iter()
        .map(|(_, label, href, level)| (label, href, level, None))
        .collect()
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One element on the ancestor chain of a block or inline, kept for
/// CSS selector matching (descendant/child combinators, inheritance).
/// Flat summary of a related element (sibling/child/descendant),
/// kept for `:has()`, sibling combinators and structural
/// pseudo-classes without retaining the whole DOM.
#[derive(Debug, Clone, Eq, Default)]
#[non_exhaustive]
pub struct ElemSummary {
    pub tag: String,
    /// Namespace URI of the element (`None` = no namespace),
    /// resolved from in-scope `xmlns` declarations. CSS
    /// namespace selectors (`ns|tag`) match against this.
    pub namespace: Option<String>,
    /// Prefixed attributes as (qualified name, namespace URI),
    /// for CSS attribute namespace selectors (`[ns|attr]`).
    /// Unprefixed attributes are in no namespace and absent here.
    pub attr_namespaces: Vec<(String, String)>,
    /// Parent element summary, for `:has()` complex selectors
    /// (the intermediate ancestors between the `:has` element
    /// and a candidate descendant). `None` at the root.
    pub parent: Option<Arc<ElemSummary>>,
    /// Depth in the element tree (root element = 0).
    pub depth: usize,
    /// Previous element siblings (capped, shared), so sibling
    /// combinators work for `:has()` candidates too.
    pub prev_siblings: Arc<[Arc<ElemSummary>]>,
    pub class: Option<String>,
    pub id: Option<String>,
    pub attrs: Vec<(String, String)>,
    pub sibling_index: usize,
    pub sibling_count: usize,
    pub type_index: usize,
    pub type_count: usize,
    pub is_empty: bool,
}

impl Drop for ElemSummary {
    fn drop(&mut self) {
        // Parent and previous-sibling chains must not drop
        // recursively: a crafted document with thousands of
        // siblings (or deep nesting) would overflow the stack
        // when the last reference to the chain head goes away.
        // Unwind iteratively while uniquely owned; shared
        // summaries are left to their other owners.
        let mut work: Vec<Arc<ElemSummary>> = Vec::new();
        if let Some(parent) = self.parent.take() {
            work.push(parent);
        }
        let prev = std::mem::replace(&mut self.prev_siblings, Arc::from([]));
        work.extend(prev.iter().cloned());
        drop(prev);
        while let Some(arc) = work.pop() {
            if let Ok(mut node) = Arc::try_unwrap(arc) {
                if let Some(parent) = node.parent.take() {
                    work.push(parent);
                }
                let prev = std::mem::replace(&mut node.prev_siblings, Arc::from([]));
                work.extend(prev.iter().cloned());
                drop(prev);
                // `node` drops here with both chains detached.
            }
        }
    }
}

impl PartialEq for ElemSummary {
    fn eq(&self, other: &Self) -> bool {
        // Shallow comparison plus identity of the shared
        // parent / previous-sibling summaries. Deep comparison
        // would recurse through the whole tree for every style
        // cache lookup; identity is exact within one chapter
        // parse, where summaries are shared Arcs.
        self.tag == other.tag
            && self.namespace == other.namespace
            && self.attr_namespaces == other.attr_namespaces
            && self.depth == other.depth
            && self.class == other.class
            && self.id == other.id
            && self.attrs == other.attrs
            && self.sibling_index == other.sibling_index
            && self.sibling_count == other.sibling_count
            && self.type_index == other.type_index
            && self.type_count == other.type_count
            && self.is_empty == other.is_empty
            && match (&self.parent, &other.parent) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
            && (Arc::ptr_eq(&self.prev_siblings, &other.prev_siblings)
                || (self.prev_siblings.len() == other.prev_siblings.len()
                    && self
                        .prev_siblings
                        .iter()
                        .zip(other.prev_siblings.iter())
                        .all(|(a, b)| Arc::ptr_eq(a, b))))
    }
}

impl std::hash::Hash for ElemSummary {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // `parent` is excluded: hashing it would walk the whole
        // ancestor chain for every summary in a sibling /
        // descendant list. Equal summaries still hash equally
        // (the hashed fields are a subset of the compared ones).
        self.tag.hash(state);
        self.namespace.hash(state);
        self.attr_namespaces.hash(state);
        self.depth.hash(state);
        self.class.hash(state);
        self.id.hash(state);
        self.attrs.hash(state);
        self.sibling_index.hash(state);
        self.sibling_count.hash(state);
        self.type_index.hash(state);
        self.type_count.hash(state);
        self.is_empty.hash(state);
    }
}

#[derive(Debug, Clone, Eq, Default)]
#[non_exhaustive]
pub struct ElemRef {
    pub tag: String,
    /// Namespace URI of the element (`None` = no namespace).
    pub namespace: Option<String>,
    /// Prefixed attributes as (qualified name, namespace URI).
    pub attr_namespaces: Vec<(String, String)>,
    /// Depth in the element tree (root element = 0).
    pub depth: usize,
    pub class: Option<String>,
    pub id: Option<String>,
    /// Raw `style` attribute, if any.
    pub style: Option<String>,
    /// Raw `href` attribute (`a` elements only).
    pub href: Option<String>,
    /// `colspan` attribute (`td`/`th` only, default 1).
    pub colspan: usize,
    /// `rowspan` attribute (`td`/`th` only, default 1).
    pub rowspan: usize,
    /// `epub:type` semantic values, space-separated as declared
    /// (`chapter`, `footnote`, `noteref`, ...).
    pub epub_type: Option<String>,
    /// All attributes (lower-cased names, capped count/length),
    /// for attribute selectors and `attr()` in generated content.
    pub attrs: Vec<(String, String)>,
    /// 1-based position among element siblings (0 = unknown).
    pub sibling_index: usize,
    pub sibling_count: usize,
    /// 1-based position among same-tag siblings.
    pub type_index: usize,
    pub type_count: usize,
    /// No element children and no text (`:empty`).
    pub is_empty: bool,
    /// Previous / next element siblings (capped), for `+` / `~`
    /// combinators and `:has(+ ...)` / `:has(~ ...)`.
    pub prev_siblings: Arc<[Arc<ElemSummary>]>,
    pub next_siblings: Arc<[Arc<ElemSummary>]>,
    /// Direct element children (capped), for `:has(> ...)`.
    pub children: Arc<[Arc<ElemSummary>]>,
    /// All descendants in document order (capped), for `:has(...)`.
    pub descendants: Arc<[Arc<ElemSummary>]>,
    /// Following siblings and their descendants in document
    /// order (capped), for `:has(~ ...)` / `:has(+ ...)` with
    /// complex selectors.
    pub following: Arc<[Arc<ElemSummary>]>,
}

fn summary_slice_eq(a: &Arc<[Arc<ElemSummary>]>, b: &Arc<[Arc<ElemSummary>]>) -> bool {
    Arc::ptr_eq(a, b)
        || (a.len() == b.len()
            && a.iter()
                .zip(b.iter())
                .all(|(x, y)| Arc::ptr_eq(x, y) || x == y))
}

impl PartialEq for ElemRef {
    fn eq(&self, other: &Self) -> bool {
        // 同一章の要素は関係スライスの Arc を共有するため、ポインタ比較で O(1) に判定する。
        self.sibling_index == other.sibling_index
            && self.depth == other.depth
            && self.tag == other.tag
            && self.type_index == other.type_index
            && self.sibling_count == other.sibling_count
            && self.type_count == other.type_count
            && self.is_empty == other.is_empty
            && self.colspan == other.colspan
            && self.rowspan == other.rowspan
            && self.class == other.class
            && self.id == other.id
            && self.style == other.style
            && self.href == other.href
            && self.epub_type == other.epub_type
            && self.namespace == other.namespace
            && self.attrs == other.attrs
            && self.attr_namespaces == other.attr_namespaces
            && summary_slice_eq(&self.prev_siblings, &other.prev_siblings)
            && summary_slice_eq(&self.next_siblings, &other.next_siblings)
            && summary_slice_eq(&self.children, &other.children)
            && summary_slice_eq(&self.descendants, &other.descendants)
            && summary_slice_eq(&self.following, &other.following)
    }
}

impl std::hash::Hash for ElemRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // 兄弟・子孫の要約リスト本体はハッシュに含めず長さだけを使う。
        // 同一の要素どうしは同じハッシュ値になり、1 回の照会で数百要素を走査しない。
        self.tag.hash(state);
        self.namespace.hash(state);
        self.attr_namespaces.hash(state);
        self.depth.hash(state);
        self.class.hash(state);
        self.id.hash(state);
        self.style.hash(state);
        self.href.hash(state);
        self.colspan.hash(state);
        self.rowspan.hash(state);
        self.epub_type.hash(state);
        self.attrs.hash(state);
        self.sibling_index.hash(state);
        self.sibling_count.hash(state);
        self.type_index.hash(state);
        self.type_count.hash(state);
        self.is_empty.hash(state);
        self.prev_siblings.len().hash(state);
        self.next_siblings.len().hash(state);
        self.children.len().hash(state);
        self.descendants.len().hash(state);
        self.following.len().hash(state);
    }
}

impl ElemRef {
    fn new(tag: &str) -> Self {
        Self {
            tag: tag.to_string(),
            colspan: 1,
            rowspan: 1,
            sibling_index: 1,
            sibling_count: 1,
            type_index: 1,
            type_count: 1,
            ..Self::default()
        }
    }
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    /// This element as a flat summary.
    /// True when `epub:type` contains `value`.
    pub fn has_epub_type(&self, value: &str) -> bool {
        self.epub_type
            .as_deref()
            .map(|t| t.split_whitespace().any(|x| x == value))
            .unwrap_or(false)
    }
    pub fn has_class(&self, class: &str) -> bool {
        self.class
            .as_deref()
            .map(|c| c.split_whitespace().any(|x| x == class))
            .unwrap_or(false)
    }
}

/// Style/link context of an inline: the ancestor chain from `body`
/// down to the inline element itself, plus the enclosing link target.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct InlineContext {
    pub path: Vec<ElemRef>,
    /// Enclosing `<a href>`, resolved to an archive path (+ `#fragment`)
    /// for in-book targets, raw for external ones.
    pub link: Option<String>,
}

impl InlineContext {
    /// True when any element on the path carries `class`.
    pub fn has_class(&self, class: &str) -> bool {
        self.path.iter().any(|e| e.has_class(class))
    }

    /// True when any element on the path declares the
    /// `epub:type` value (e.g. `footnote`, `noteref`).
    pub fn has_epub_type(&self, value: &str) -> bool {
        self.path.iter().any(|e| e.has_epub_type(value))
    }
}

/// Inline content extracted from XHTML.
///
/// `char_offset` is the offset in the chapter's plain text
/// ([`chapter_plain_text`]) where this inline starts. Plain text
/// excludes ruby readings (`rt`/`rp`), image alt text and markup;
/// blocks are separated by one `\n`, `<br>` counts as one `\n`, and
/// `\n`/`\r`/`\t` inside text are dropped.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Inline {
    Text {
        text: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    Ruby {
        base: String,
        rt: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// `<img>`; `src` is resolved to an archive path keying
    /// [`Book::images`].
    Image {
        src: String,
        alt: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// Inline MathML. `markup` is the raw `<math>` element for
    /// typesetting; `text` is the flattened approximation that
    /// plain text, search and offsets are based on (unchanged
    /// from the text-only handling). When the author supplied
    /// `alttext`, that text is used as a plain Text inline
    /// instead and no Math inline is produced.
    Math {
        markup: String,
        text: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// Inline `<svg>` element; `markup` is the raw SVG document.
    Svg {
        markup: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    Break {
        char_offset: usize,
    },
    /// End of a table cell (`</td>`/`</th>`). Counts as one
    /// full-width space in plain text, like the separator it
    /// replaces, so offsets are unchanged.
    CellEnd {
        ctx: InlineContext,
        char_offset: usize,
    },
}

impl Inline {
    pub fn char_offset(&self) -> usize {
        match self {
            Inline::Text { char_offset, .. }
            | Inline::Ruby { char_offset, .. }
            | Inline::Image { char_offset, .. }
            | Inline::Math { char_offset, .. }
            | Inline::Svg { char_offset, .. }
            | Inline::Break { char_offset }
            | Inline::CellEnd { char_offset, .. } => *char_offset,
        }
    }

    /// Number of plain-text characters this inline contributes.
    pub fn char_len(&self) -> usize {
        match self {
            Inline::Text { text, .. } | Inline::Math { text, .. } => plain_char_count(text),
            Inline::Ruby { base, .. } => plain_char_count(base),
            Inline::Image { .. } | Inline::Svg { .. } => 0,
            Inline::Break { .. } | Inline::CellEnd { .. } => 1,
        }
    }
}

/// The empty text an `<hr>` leaves in its block (see `parse_chapter`).
pub(crate) fn is_rule_mark(inline: &Inline) -> bool {
    matches!(inline, Inline::Text { text, ctx, .. }
        if text.is_empty() && ctx.path.last().is_some_and(|e| e.tag == "hr"))
}

fn is_blank_text(inline: &Inline) -> bool {
    matches!(inline, Inline::Text { text, .. } if text.trim().is_empty())
}

/// Characters counted in plain text: everything except `\n`/`\r`/`\t`.
pub fn plain_char_count(s: &str) -> usize {
    s.chars()
        .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
        .count()
}

fn plain_text_of(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
        .collect()
}

/// A block (paragraph-ish unit) of inline content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Block {
    /// Lower-cased tag name (`p`, `h1`, `div`, ...; `body` for loose text).
    /// `hr` is a thematic break between blocks: its one inline is an empty
    /// text, so the block adds no character to the chapter text.
    pub tag: String,
    pub class: Option<String>,
    /// Ancestor chain including this block element (last entry), for
    /// CSS matching and inheritance.
    pub path: Vec<ElemRef>,
    pub inlines: Vec<Inline>,
}

impl Block {
    /// `epub:type` declared on the block element itself.
    pub fn epub_type(&self) -> Option<&str> {
        self.path.last().and_then(|e| e.epub_type.as_deref())
    }

    pub fn is_heading(&self) -> bool {
        matches!(
            self.tag.as_str(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "doctitle" | "covertitle" | "bridgehead"
        )
    }
}

pub(crate) fn decode_entities(s: &str) -> String {
    // Only the five predefined entities and numeric references
    // are expanded; unknown entities (including any defined by a
    // DOCTYPE internal subset) stay literal, so entity-expansion
    // attacks (billion laughs) and XXE have no foothold. The
    // ';' search is windowed: an unbounded scan per '&' would be
    // quadratic on crafted text like "&&&&...&;".
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let mut window = tail.len().min(34);
        while !tail.is_char_boundary(window) {
            window -= 1;
        }
        let Some(end) = tail[..window].find(';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "nbsp" => out.push('\u{00a0}'),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()));
                match code.and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => out.push_str(&tail[..=end]),
                }
            }
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Parse a `colspan`/`rowspan` attribute (1 when absent/invalid).
fn span_attr(tag: &str, name: &str) -> usize {
    tag_attr(tag, name)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1)
        .min(64)
}

pub(crate) const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "blockquote",
    "section",
    "article",
    // Footnote bodies live in <aside epub:type="footnote">; treating
    // it as a block keeps its anchor on its own content.
    "aside",
    "tr",
    "dt",
    "dd",
    "figcaption",
    "pre",
    // DAISY DTBook structure.
    "level1",
    "level2",
    "level3",
    "level4",
    "level5",
    "level6",
    "sidebar",
    "note",
    "epigraph",
    "poem",
    "linegroup",
    "line",
    "list",
    "annotation",
    "author",
    "byline",
    "dateline",
    "docauthor",
    "doctitle",
    "covertitle",
    "bridgehead",
    "caption",
    "figure",
    "details",
    "summary",
    "header",
    "footer",
    "main",
    "nav",
    "address",
    "fieldset",
    "form",
    "hgroup",
    "search",
    "dl",
    "ol",
    "ul",
    "table",
    "prodnote",
    "imggroup",
];
const SKIP_TAGS: &[&str] = &["head", "style", "script", "title"];

/// Attribute values longer than this are truncated (a crafted
/// 30 MiB `style`/`class` attribute must not be copied into every
/// inline's context or re-parsed per element).
const MAX_ATTR_VALUE_BYTES: usize = 8192;
/// Element nesting deeper than this is flattened: the ancestor
/// path is cloned into every inline, so unbounded depth is a
/// quadratic memory/CPU amplifier.
const MAX_ELEMENT_DEPTH: usize = 256;
/// 1 章の解析で、ブロックと行内の文脈が写す祖先の経路の要素の数の上限。
const MAX_PATH_ELEMENTS_PER_CHAPTER: usize = 1 << 21;
/// 上限を超えたあとに写す、経路の末尾の要素の数。
const PATH_ELEMENTS_KEPT_OVER_BUDGET: usize = 2;
/// Blocks + inlines per chapter. A chapter of nothing but
/// `<br>` would otherwise mint millions of layout items/pages.
const MAX_CHAPTER_NODES: usize = 1_000_000;
const MAX_ANCHORS: usize = 10_000;

/// Read an attribute value out of a raw tag body like `img src="a.png"`.
fn tag_attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{name}={quote}");
        if let Some(pos) = tag.find(&pat) {
            let rest = &tag[pos + pat.len()..];
            if let Some(end) = rest.find(quote) {
                let mut value = &rest[..end];
                if value.len() > MAX_ATTR_VALUE_BYTES {
                    value = &value[..value.floor_char_boundary(MAX_ATTR_VALUE_BYTES)];
                }
                return Some(decode_entities(value));
            }
        }
    }
    None
}

/// Split a raw tag body into (prefix, local name), lowercased.
/// `epub:switch` -> (`Some("epub")`, `"switch"`); hyphenated
/// custom-element names keep their hyphens.
pub(crate) fn tag_qname(tag: &str) -> (Option<String>, String) {
    let qname: String = tag
        .trim_start_matches('/')
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect::<String>()
        .to_ascii_lowercase();
    match qname.split_once(':') {
        Some((prefix, local)) => (Some(prefix.to_string()), local.to_string()),
        None => (None, qname),
    }
}

/// Local name of a raw tag body (see [`tag_qname`]).
pub(crate) fn tag_local_name(tag: &str) -> String {
    tag_qname(tag).1
}

const EPUB_OPS_NS: &str = "http://www.idpf.org/2007/ops";
/// Namespaces whose content this core can render, for
/// `epub:case required-namespace` selection.
const SUPPORTED_SWITCH_NS: &[&str] = &[
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1998/math/mathml",
    EPUB_OPS_NS,
];

/// Byte index of the `>` ending the tag that starts at
/// `tail[0] == '<'`, honouring quoted attribute values.
fn tag_end(tail: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in tail.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '>' => return Some(i),
                _ => {}
            },
        }
    }
    None
}

/// Elements whose start tag is followed by a newline that the HTML
/// parser drops (HTML Standard, "tree construction": `pre`,
/// `listing` and `textarea`).
pub(crate) fn starts_preformatted(name: &str) -> bool {
    matches!(name, "pre" | "listing" | "textarea")
}

/// `text` without one leading newline (`\r\n`, `\n` or `\r`), the
/// one a browser drops right after a `pre` start tag.
pub(crate) fn without_leading_newline(text: String) -> String {
    let skip = if text.starts_with("\r\n") {
        2
    } else if text.starts_with(['\n', '\r']) {
        1
    } else {
        0
    };
    if skip == 0 {
        text
    } else {
        text[skip..].to_string()
    }
}

/// Byte length of the HTML comment that starts at `tail[0]`
/// (`<!--` ...), or `None` when `tail` does not start a comment.
/// The end follows the HTML tokenizer: the first `-->` or `--!>`,
/// and `<!-->` / `<!--->` close at once. A comment that is never
/// closed runs to the end of `tail`, as it does in a browser. A
/// `>` inside the comment does not end it, so text like
/// `<!-- a > b -->` must not be read as a tag.
pub(crate) fn html_comment_len(tail: &str) -> Option<usize> {
    let body = tail.strip_prefix("<!--")?;
    if body.starts_with('>') {
        return Some(5);
    }
    if body.starts_with("->") {
        return Some(6);
    }
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while let Some(dash) = body[i..].find("--") {
        let at = i + dash;
        match bytes.get(at + 2) {
            Some(b'>') => return Some(4 + at + 3),
            Some(b'!') if bytes.get(at + 3) == Some(&b'>') => return Some(4 + at + 4),
            // `--->`: the second and third dashes close the comment.
            Some(b'-') => i = at + 1,
            _ => i = at + 2,
        }
    }
    Some(tail.len())
}

/// Byte index of the first `needle` in `haystack`, ignoring ASCII
/// case. `needle` must be lowercase ASCII.
pub(crate) fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// Drop HTML comments so that a `>` inside one cannot end a
/// "tag" early and leak the rest of the comment into the text.
/// Text inside `script` / `style` and CDATA sections is left as
/// it is, because `<!--` there is not a comment start for the
/// scanners that skip them.
fn strip_html_comments(xhtml: &str) -> std::borrow::Cow<'_, str> {
    if !xhtml.contains("<!--") {
        return std::borrow::Cow::Borrowed(xhtml);
    }
    let mut out = String::with_capacity(xhtml.len());
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        if let Some(len) = html_comment_len(tail) {
            rest = &tail[len..];
            continue;
        }
        if tail.starts_with("<![CDATA[") {
            let end = tail.find("]]>").map_or(tail.len(), |e| e + 3);
            out.push_str(&tail[..end]);
            rest = &tail[end..];
            continue;
        }
        let starts_tag = tail[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        if !starts_tag {
            out.push('<');
            rest = &tail[1..];
            continue;
        }
        let Some(gt) = tag_end(tail) else {
            out.push_str(tail);
            return std::borrow::Cow::Owned(out);
        };
        out.push_str(&tail[..=gt]);
        rest = &tail[gt + 1..];
        let tag = &tail[1..gt];
        let raw = ["script", "style"].into_iter().find(|name| {
            !tag.ends_with('/')
                && tag.len() >= name.len()
                && tag.as_bytes()[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                && tag[name.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_ascii_whitespace())
        });
        if let Some(name) = raw {
            let end = find_ascii_ci(rest, &format!("</{name}")).unwrap_or(rest.len());
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// Span (start, end) of the element whose opening tag is at
/// `tail[0]`, counting nested elements with the same qualified
/// name. `None` when unbalanced or deeper than the cap.
fn qname_element_span(tail: &str, qname: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0usize;
    while let Some(lt) = tail[pos..].find('<') {
        let lt = pos + lt;
        let gt = lt + tag_end(&tail[lt..])?;
        let tag = &tail[lt + 1..gt];
        let closing = tag.starts_with('/');
        let self_closing = tag.trim_end().ends_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            .collect::<String>()
            .to_ascii_lowercase();
        if name == qname {
            if closing {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(gt + 1);
                }
            } else if !self_closing {
                depth += 1;
                if depth > MAX_ELEMENT_DEPTH {
                    return None;
                }
            }
        }
        pos = gt + 1;
    }
    None
}

/// Inner content of the element spanning `markup` (opening tag
/// through its matching close tag).
fn element_inner(markup: &str) -> &str {
    let Some(gt) = tag_end(markup) else {
        return "";
    };
    let inner = &markup[gt + 1..];
    match inner.rfind("</") {
        Some(pos) => &inner[..pos],
        None => inner,
    }
}

/// Choose the branch of an `epub:switch`: the first
/// `epub:case` whose `required-namespace` this core supports,
/// else the `epub:default` content, else nothing. Returns the
/// chosen inner markup (the case/default wrapper is dropped).
fn switch_branch(markup: &str) -> String {
    let inner = element_inner(markup);
    let mut default: Option<String> = None;
    let mut rest = inner;
    while let Some(lt) = rest.find('<') {
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else { break };
        let tag = &tail[1..gt];
        let (prefix, local) = tag_qname(tag);
        let is_epub = prefix.as_deref() == Some("epub");
        if is_epub && (local == "case" || local == "default") && !tag.starts_with('/') {
            let qname = format!("epub:{local}");
            let Some(span) = qname_element_span(tail, &qname) else {
                break;
            };
            let branch = &tail[..span];
            if local == "default" {
                if default.is_none() {
                    default = Some(element_inner(branch).to_string());
                }
            } else {
                let required = tag_attr(tag, "required-namespace")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if SUPPORTED_SWITCH_NS.contains(&required.trim()) {
                    return element_inner(branch).to_string();
                }
            }
            rest = &tail[span..];
        } else {
            rest = &tail[gt + 1..];
        }
    }
    default.unwrap_or_default()
}

/// Remove inert / conditional markup before parsing, so the
/// metadata pre-scan and the main parser see the same tree:
/// `epub:switch` is replaced by its chosen branch,
/// `epub:trigger` (deprecated media control; playback is out
/// of scope) and `<template>` contents are dropped. Nested
/// switches inside a chosen branch are resolved recursively.
fn strip_inert_markup(xhtml: &str, depth: usize) -> String {
    if depth > 8
        || (!xhtml.contains("switch") && !xhtml.contains("template") && !xhtml.contains("trigger"))
    {
        return xhtml.to_string();
    }
    let mut out = String::with_capacity(xhtml.len());
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else {
            out.push_str(tail);
            return out;
        };
        let tag = &tail[1..gt];
        let (prefix, local) = tag_qname(tag);
        let closing = tag.starts_with('/');
        let self_closing = tag.trim_end().ends_with('/');
        let epub = prefix.as_deref() == Some("epub");
        if !closing && !self_closing && ((epub && local == "switch") || local == "template") {
            let qname = if epub {
                format!("epub:{local}")
            } else {
                local.clone()
            };
            if let Some(span) = qname_element_span(tail, &qname) {
                if epub {
                    let branch = switch_branch(&tail[..span]);
                    out.push_str(&strip_inert_markup(&branch, depth + 1));
                }
                // <template> content is inert: dropped whole.
                rest = &tail[span..];
                continue;
            }
        }
        if epub && local == "trigger" {
            if !closing && !self_closing {
                if let Some(span) = qname_element_span(tail, "epub:trigger") {
                    rest = &tail[span..];
                    continue;
                }
            }
            rest = &tail[gt + 1..];
            continue;
        }
        out.push_str(&tail[..=gt]);
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);
    out
}

/// Pick an image URL from a `srcset` value: the widest `w`
/// candidate, else the densest `x` candidate (capped at 2x so
/// a 4x asset does not crowd out the page), else the first.
/// Data URIs (which contain commas) are kept whole.
pub(crate) fn srcset_pick(srcset: &str) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    let mut rest = srcset.trim();
    while !rest.is_empty() {
        // URL: up to whitespace. A trailing comma on a bare URL
        // (no descriptors) is the candidate separator.
        let url_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let mut url = &rest[..url_end];
        let mut after = &rest[url_end..];
        let mut score = 1.0f64;
        if let Some(stripped) = url.strip_suffix(',') {
            if !url.starts_with("data:") {
                url = stripped;
            }
        } else {
            // Descriptors up to the next comma.
            let desc_end = after.find(',').unwrap_or(after.len());
            for token in after[..desc_end].split_whitespace() {
                if let Some(w) = token.strip_suffix('w') {
                    if let Ok(w) = w.parse::<f64>() {
                        score = w;
                    }
                } else if let Some(x) = token.strip_suffix('x') {
                    if let Ok(x) = x.parse::<f64>() {
                        score = x.min(2.0) * 1000.0;
                    }
                }
            }
            after = &after[desc_end..];
        }
        if !url.is_empty() && best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, url.to_string()));
        }
        rest = after.trim_start_matches([',', ' ', '\t', '\n', '\r']);
    }
    best.map(|(_, url)| url)
}

/// Byte index just past the closing tag matching the element
/// that starts at `tail[0]` (`<name ...>`), counting nested
/// elements of the same name. Nested `<svg>` (a badge inside a
/// figure) and `<math>` inside annotation-xml used to end the
/// capture at the inner close tag, truncating the markup and
/// leaking the remainder into the body text. Depth is capped;
/// unbalanced markup returns None.
fn element_end(tail: &str, name: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0usize;
    while let Some(lt) = tail[pos..].find('<') {
        let lt = pos + lt;
        let gt = tail[lt..].find('>')? + lt;
        let tag = &tail[lt + 1..gt];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        if tag_local_name(tag) == name {
            if closing {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(gt + 1);
                }
            } else if !self_closing {
                depth += 1;
                if depth > MAX_ELEMENT_DEPTH {
                    return None;
                }
            }
        }
        pos = gt + 1;
    }
    None
}

/// A parsed chapter: blocks plus derived plain text and anchors.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ParsedChapter {
    pub blocks: Vec<Block>,
    /// Plain text of the chapter (see [`Inline`] for the counting
    /// rules). Inline `char_offset`s index into this string by char.
    pub plain_text: String,
    /// Element `id` -> char offset in `plain_text`.
    pub anchors: HashMap<String, usize>,
    /// Elements carrying `epub:type`, in document order.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "only the tests read it since the module became private"
        )
    )]
    pub semantics: Vec<SemanticEntry>,
}

/// One `epub:type`-annotated element in a chapter.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SemanticEntry {
    /// The `epub:type` values (`chapter`, `footnote`, ...).
    pub types: Vec<String>,
    /// Tag name of the element (`section`, `aside`, ...).
    pub tag: String,
    /// The `id` attribute, if any.
    pub id: Option<String>,
    /// Char offset where the element starts in the plain text.
    pub char_offset: CharOffset,
}

/// Flatten MathML to a text approximation so formulae are not
/// dropped: `alttext` wins when present; otherwise text nodes in
/// document order with `/` for fractions, `^`/`_` for super/
/// subscripts and `√` for roots. This is deliberately not a
/// math typesetter (see README).
pub(crate) fn mathml_to_text(markup: &str) -> String {
    if let Some(alt) = tag_attr(markup, "alttext") {
        if !alt.trim().is_empty() {
            return alt;
        }
    }
    let mut out = String::new();
    // (tag, element children seen)
    let mut stack: Vec<(String, usize, String)> = Vec::new();
    // Inside mphantom / annotation / annotation-xml the content
    // is not rendered (phantom reserves space only; annotations
    // duplicate the presentation), so it must not enter the
    // plain text either.
    let mut hidden_depth = 0usize;
    let mut rest = markup;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if hidden_depth == 0 {
            let text = decode_entities(text);
            if !text.trim().is_empty() {
                out.push_str(text.trim());
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag_local_name(tag);
        if closing {
            if matches!(name.as_str(), "mphantom" | "annotation" | "annotation-xml")
                && hidden_depth > 0
            {
                hidden_depth -= 1;
            }
            let close_text = stack
                .iter()
                .rposition(|(t, _, _)| *t == name)
                .map(|pos| stack[pos].2.clone());
            if let Some(pos) = stack.iter().rposition(|(t, _, _)| *t == name) {
                stack.truncate(pos);
            }
            if hidden_depth == 0 {
                match name.as_str() {
                    "msqrt" | "mroot" => out.push(')'),
                    "mfenced" => out.push_str(close_text.as_deref().unwrap_or(")")),
                    "mtable" => out.push(']'),
                    "mtr" | "mlabeledtr" => out.push(';'),
                    _ => {}
                }
            }
            continue;
        }
        if matches!(name.as_str(), "mphantom" | "annotation" | "annotation-xml") && !self_closing {
            hidden_depth += 1;
        }
        if hidden_depth > 0 {
            if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
                stack.push((name, 0, String::new()));
            }
            continue;
        }
        // Separators before the 2nd/3rd element child of the
        // script/fraction/table constructs, so the flattened
        // text keeps the structure searchable: a/b, x^2, x_i,
        // x_i^2, sum_(i=0)^(n), matrix cells a,b;c,d.
        if let Some((parent, count, _)) = stack.last_mut() {
            if *count >= 1 {
                match (parent.as_str(), *count) {
                    ("mfrac", 1) => out.push('/'),
                    ("msup" | "mover", 1) => out.push('^'),
                    ("msub" | "munder", 1) => out.push('_'),
                    ("msubsup" | "munderover", 1) => out.push('_'),
                    ("msubsup" | "munderover", 2) => out.push('^'),
                    ("mroot", 1) => out.push_str(")^("),
                    ("mtd", _) => {}
                    ("mtr" | "mlabeledtr", _) => out.push(','),
                    _ => {}
                }
            }
            *count += 1;
        }
        let mut close_text = String::new();
        match name.as_str() {
            "msqrt" | "mroot" => out.push_str("√("),
            "mfenced" => {
                let open = tag_attr(tag, "open").unwrap_or_else(|| "(".to_string());
                close_text = tag_attr(tag, "close").unwrap_or_else(|| match open.as_str() {
                    "[" => "]".to_string(),
                    "{" => "}".to_string(),
                    _ => ")".to_string(),
                });
                out.push_str(&open);
            }
            "mtable" => out.push('['),
            "mspace" => out.push(' '),
            _ => {}
        }
        if name == "mfenced" && self_closing {
            out.push_str(&close_text);
        }
        if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
            stack.push((name, 0, close_text));
        }
        if out.len() > 64 * 1024 {
            break;
        }
    }
    out
}

/// Plain text of one chapter, for search and position anchoring.
pub fn chapter_plain_text(chapter: &Chapter) -> String {
    crate::epub::guarded_default(|| {
        #[cfg(test)]
        fault::check("content");
        parse_chapter(&chapter.xhtml, &chapter.href).plain_text
    })
}

/// Extract blocks of inline content (text, ruby, images) from an XHTML
/// document. `chapter_href` is the archive path of the document, used to
/// resolve relative image sources. Deliberately minimal: no nested-block
/// layout; block tags simply delimit blocks and carry tag/class for CSS.
pub fn parse_blocks(xhtml: &str, chapter_href: &str) -> Vec<Block> {
    crate::epub::guarded_default(|| parse_chapter(xhtml, chapter_href).blocks)
}

/// Parse all attributes out of a raw tag body (capped).
fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    // Skip the tag name.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < bytes.len() && attrs.len() < 32 {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let name = tag[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = tag[vstart..i.min(tag.len())].to_string();
                i = (i + 1).min(bytes.len());
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                    i += 1;
                }
                value = tag[vstart..i].to_string();
            }
        }
        truncate_to_char_boundary(&mut value, MAX_ATTR_VALUE_BYTES);
        attrs.push((name, decode_entities(&value)));
    }
    attrs
}

struct MetaNode {
    tag: String,
    namespace: Option<String>,
    attr_namespaces: Vec<(String, String)>,
    depth: usize,
    attrs: Vec<(String, String)>,
    parent: Option<usize>,
    children: Vec<usize>,
    has_text: bool,
}

/// `xmlns` / `xmlns:prefix` declarations in an attribute list
/// as (prefix, URI) pairs; the default namespace has prefix "".
fn xmlns_decls(attrs: &[(String, String)]) -> Vec<(String, String)> {
    attrs
        .iter()
        .filter_map(|(k, v)| {
            if k == "xmlns" {
                Some((String::new(), v.clone()))
            } else {
                k.strip_prefix("xmlns:")
                    .map(|pre| (pre.to_string(), v.clone()))
            }
        })
        .take(32)
        .collect()
}

/// Pre-scan the chapter building just enough tree structure to
/// answer structural pseudo-classes, sibling combinators and
/// `:has()`. Returns one metadata record per opening tag, in
/// the same order `parse_chapter` encounters opening elements
/// (skip-tag contents and math/svg interiors excluded, matching
/// the main parser). All collections are capped: crafted books
/// must not turn selector matching quadratic.
fn element_metadata(xhtml: &str, rel: crate::css::SelectorRelations) -> Vec<ElemRef> {
    const MAX_META_NODES: usize = 200_000;
    let mut nodes: Vec<MetaNode> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    // Namespace declaration frames parallel to `stack`, plus
    // the declarations on the (skipped) <html> element.
    let mut ns_frames: Vec<Vec<(String, String)>> = Vec::new();
    let mut root_decls: Vec<(String, String)> = Vec::new();
    let mut skip_depth = 0usize;
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if skip_depth == 0 && !text.is_empty() {
            if let Some(&top) = stack.last() {
                nodes[top].has_text = true;
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let (prefix, name) = tag_qname(tag);
        if name.is_empty() {
            continue;
        }
        if name == "html" {
            if !closing {
                root_decls = xmlns_decls(&parse_attrs(tag));
            }
            continue;
        }
        if SKIP_TAGS.contains(&name.as_str()) {
            if closing {
                skip_depth = skip_depth.saturating_sub(1);
            } else if !self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 {
            continue;
        }
        if closing {
            if let Some(pos) = stack.iter().rposition(|&i| nodes[i].tag == name) {
                stack.truncate(pos);
                ns_frames.truncate(pos);
            }
            continue;
        }
        if nodes.len() >= MAX_META_NODES {
            break;
        }
        let idx = nodes.len();
        let parent = stack.last().copied();
        let attrs = parse_attrs(tag);
        let decls = xmlns_decls(&attrs);
        let resolve_ns = |pre: &str| -> Option<String> {
            match pre {
                "xml" => return Some("http://www.w3.org/XML/1998/namespace".to_string()),
                "xmlns" => return Some("http://www.w3.org/2000/xmlns/".to_string()),
                _ => {}
            }
            decls
                .iter()
                .rev()
                .chain(ns_frames.iter().rev().flatten())
                .chain(root_decls.iter().rev())
                .find(|(p, _)| p == pre)
                .map(|(_, uri)| uri.clone())
                .filter(|uri| !uri.is_empty())
        };
        let namespace = resolve_ns(prefix.as_deref().unwrap_or(""));
        let attr_namespaces: Vec<(String, String)> = attrs
            .iter()
            .filter_map(|(k, _)| {
                let (pre, _) = k.split_once(':')?;
                if pre == "xmlns" {
                    return None;
                }
                resolve_ns(pre).map(|uri| (k.clone(), uri))
            })
            .take(32)
            .collect();
        nodes.push(MetaNode {
            tag: name.clone(),
            namespace,
            attr_namespaces,
            depth: stack.len(),
            attrs,
            parent,
            children: Vec::new(),
            has_text: false,
        });
        if let Some(p) = parent {
            nodes[p].children.push(idx);
        }
        // Math/SVG interiors are consumed whole by the main parser.
        if (name == "math" || name == "svg") && !self_closing {
            if let Some(end) = element_end(tail, &name) {
                // Interior text counts as content for :empty.
                nodes[idx].has_text = end > gt + 2;
                rest = &tail[end..];
                continue;
            }
        }
        const VOID_TAGS: &[&str] = &[
            "br", "img", "image", "hr", "meta", "link", "input", "source", "col", "wbr", "track",
            "area", "base",
        ];
        if !VOID_TAGS.contains(&name.as_str()) && !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
            stack.push(idx);
            ns_frames.push(decls);
        }
    }
    let roots: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent.is_none())
        .map(|(i, _)| i)
        .collect();
    // Sibling positions precomputed once (a chapter with tens of
    // thousands of siblings must not make this quadratic).
    let mut pos_of = vec![0usize; nodes.len()];
    let mut tpos_of = vec![0usize; nodes.len()];
    let mut tcount_of = vec![0usize; nodes.len()];
    {
        let mut lists: Vec<&[usize]> = vec![&roots];
        for n in &nodes {
            if !n.children.is_empty() {
                lists.push(&n.children);
            }
        }
        for list in lists {
            let mut type_counts: std::collections::HashMap<&str, usize> =
                std::collections::HashMap::new();
            for (pos, &i) in list.iter().enumerate() {
                pos_of[i] = pos;
                let c = type_counts.entry(nodes[i].tag.as_str()).or_insert(0);
                tpos_of[i] = *c;
                *c += 1;
            }
            for &i in list {
                tcount_of[i] = type_counts[nodes[i].tag.as_str()];
            }
        }
    }
    // スタイルシートが兄弟・子孫関係を参照しないときは要約リストの構築を省く。
    if !rel.prev_siblings && !rel.next_siblings && !rel.has_tree {
        let empty: Arc<[Arc<ElemSummary>]> = Arc::from([]);
        let mut out = Vec::with_capacity(nodes.len());
        for (i, n) in nodes.iter().enumerate() {
            let siblings_len = match n.parent {
                Some(p) => nodes[p].children.len(),
                None => roots.len(),
            };
            out.push(ElemRef {
                tag: n.tag.clone(),
                namespace: n.namespace.clone(),
                attr_namespaces: n.attr_namespaces.clone(),
                depth: n.depth,
                attrs: n.attrs.clone(),
                sibling_index: pos_of[i] + 1,
                sibling_count: siblings_len,
                type_index: tpos_of[i] + 1,
                type_count: tcount_of[i],
                is_empty: n.children.is_empty() && !n.has_text,
                prev_siblings: empty.clone(),
                next_siblings: empty.clone(),
                children: empty.clone(),
                descendants: empty.clone(),
                following: empty.clone(),
                ..ElemRef::default()
            });
        }
        return out;
    }
    let empty: Arc<[Arc<ElemSummary>]> = Arc::from([]);
    let need_prev = rel.prev_siblings || rel.has_tree;
    let need_next = rel.next_siblings || rel.has_tree;
    // One shared summary per node: sibling/child/descendant
    // lists hold Arc pointers to these instead of deep copies.
    // Deep copies made a 60k-char chapter allocate ~150 MiB
    // (every paragraph carried up to 256 cloned summaries,
    // cloned again into every block/inline path).
    // Parents are created before children, so each summary can
    // point at its parent summary (the `:has()` ancestor chain).
    let mut summaries: Vec<Arc<ElemSummary>> = Vec::with_capacity(nodes.len());
    for i in 0..nodes.len() {
        let summary = {
            let n = &nodes[i];
            let siblings_len = match n.parent {
                Some(p) => nodes[p].children.len(),
                None => roots.len(),
            };
            let get = |k: &str| n.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
            Arc::new(ElemSummary {
                tag: n.tag.clone(),
                namespace: n.namespace.clone(),
                attr_namespaces: n.attr_namespaces.clone(),
                parent: if rel.has_tree {
                    n.parent.map(|p| summaries[p].clone())
                } else {
                    None
                },
                depth: n.depth,
                prev_siblings: if need_prev {
                    let siblings: &[usize] = match n.parent {
                        Some(p) => &nodes[p].children,
                        None => &roots,
                    };
                    siblings[..pos_of[i]]
                        .iter()
                        .rev()
                        .take(64)
                        .rev()
                        .map(|&x| summaries[x].clone())
                        .collect()
                } else {
                    empty.clone()
                },
                class: get("class"),
                id: get("id"),
                attrs: n.attrs.clone(),
                sibling_index: pos_of[i] + 1,
                sibling_count: siblings_len,
                type_index: tpos_of[i] + 1,
                type_count: tcount_of[i],
                is_empty: n.children.is_empty() && !n.has_text,
            })
        };
        summaries.push(summary);
    }
    let mut out = Vec::with_capacity(nodes.len());
    for i in 0..nodes.len() {
        let siblings: &[usize] = match nodes[i].parent {
            Some(p) => &nodes[p].children,
            None => &roots,
        };
        let pos = pos_of[i];
        let me = &summaries[i];
        let prev: Arc<[Arc<ElemSummary>]> = if need_prev {
            siblings[..pos]
                .iter()
                .rev()
                .take(64)
                .rev()
                .map(|&x| summaries[x].clone())
                .collect()
        } else {
            empty.clone()
        };
        let next: Arc<[Arc<ElemSummary>]> = if need_next {
            siblings[pos + 1..]
                .iter()
                .take(64)
                .map(|&x| summaries[x].clone())
                .collect()
        } else {
            empty.clone()
        };
        let (children, descendants, following) = if rel.has_tree {
            let children: Arc<[Arc<ElemSummary>]> = nodes[i]
                .children
                .iter()
                .take(64)
                .map(|&x| summaries[x].clone())
                .collect();
            // Descendants, document order, capped.
            let mut descendants = Vec::new();
            let mut stack: Vec<usize> = nodes[i].children.iter().rev().copied().collect();
            while let Some(d) = stack.pop() {
                if descendants.len() >= 128 {
                    break;
                }
                descendants.push(summaries[d].clone());
                if stack.len() < 256 {
                    stack.extend(nodes[d].children.iter().rev().copied());
                }
            }
            // Following siblings + their descendants, capped.
            let mut following = Vec::new();
            for &sib in &siblings[pos + 1..] {
                if following.len() >= 128 {
                    break;
                }
                following.push(summaries[sib].clone());
                let mut stack: Vec<usize> = nodes[sib].children.iter().rev().copied().collect();
                while let Some(d) = stack.pop() {
                    if following.len() >= 128 {
                        break;
                    }
                    following.push(summaries[d].clone());
                    if stack.len() < 256 {
                        stack.extend(nodes[d].children.iter().rev().copied());
                    }
                }
            }
            (children, descendants.into(), following.into())
        } else {
            (empty.clone(), empty.clone(), empty.clone())
        };
        out.push(ElemRef {
            tag: nodes[i].tag.clone(),
            namespace: nodes[i].namespace.clone(),
            attr_namespaces: nodes[i].attr_namespaces.clone(),
            depth: nodes[i].depth,
            attrs: nodes[i].attrs.clone(),
            sibling_index: me.sibling_index,
            sibling_count: me.sibling_count,
            type_index: me.type_index,
            type_count: me.type_count,
            is_empty: me.is_empty,
            prev_siblings: prev,
            next_siblings: next,
            children,
            descendants,
            following,
            ..ElemRef::default()
        });
    }
    out
}

#[derive(Clone, Copy)]
struct ParseChapterOpts {
    relations: Option<crate::css::SelectorRelations>,
    build_plain_text: bool,
    build_semantics: bool,
    build_blocks: bool,
}

/// 組版用にブロックと章内アンカーだけを抽出する。
/// スタイルシートが要求する要素関係だけを構築し、本文文字列や意味情報の生成を省く。
pub(crate) fn parse_blocks_for_layout(
    xhtml: &str,
    chapter_href: &str,
    relations: crate::css::SelectorRelations,
) -> (Vec<Block>, HashMap<String, usize>) {
    let parsed = parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: Some(relations),
            build_plain_text: false,
            build_semantics: false,
            build_blocks: true,
        },
    );
    (parsed.blocks, parsed.anchors)
}

/// 章内の `id -> 文字位置` 対応だけを抽出する。
/// 要素の親子・兄弟メタデータやインライン経路の複製を省き、リンク先の解決
/// （組版の章内リンク、本を開くときの目次とメディアオーバーレイ）を高速化する。
/// 返す文字位置は `parse_chapter` の `anchors` と同じ。
pub(crate) fn parse_chapter_anchors(xhtml: &str, chapter_href: &str) -> HashMap<String, usize> {
    parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: None,
            build_plain_text: false,
            build_semantics: false,
            build_blocks: false,
        },
    )
    .anchors
}

/// Like [`parse_blocks`], plus plain text and `id` anchors.
pub fn parse_chapter(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    crate::epub::guarded(
        || ParsedChapter {
            blocks: Vec::new(),
            plain_text: String::new(),
            anchors: HashMap::new(),
            semantics: Vec::new(),
        },
        || {
            parse_chapter_inner(
                xhtml,
                chapter_href,
                ParseChapterOpts {
                    relations: Some(crate::css::SelectorRelations::all()),
                    build_plain_text: true,
                    build_semantics: true,
                    build_blocks: true,
                },
            )
        },
    )
}

fn parse_chapter_inner(xhtml: &str, chapter_href: &str, opts: ParseChapterOpts) -> ParsedChapter {
    #[cfg(test)]
    fault::check("content");
    // epub:switch branch selection, epub:trigger and
    // <template> removal happen before both passes so their
    // element sequences stay aligned.
    let uncommented = strip_html_comments(xhtml);
    let cleaned = strip_inert_markup(&uncommented, 0);
    let xhtml = cleaned.as_str();
    let mut blocks: Vec<Block> = Vec::new();
    // <picture><source srcset> candidate for the next <img>.
    let mut picture_source: Option<String> = None;
    let mut cur_tag = "body".to_string();
    let mut cur_class: Option<String> = None;
    let mut cur_path: Vec<ElemRef> = vec![ElemRef::new("body")];
    let mut current: Vec<Inline> = Vec::new();
    let mut skip_depth = 0usize;
    // Open `<ruby>` elements, innermost last: (base, rt, in_rt, ctx at
    // <ruby>). The converter for Aozora Bunko emits nested `<ruby>` when
    // readings follow one another, so this is a stack.
    let mut ruby: Vec<(String, String, bool, InlineContext)> = Vec::new();
    let mut rp_depth = 0usize;
    // Open elements from <body> down (html/head excluded).
    let mut stack: Vec<ElemRef> = Vec::new();
    // ブロックと行内の文脈ごとに、祖先の経路（`stack` の写し）を持つ。入れ子の深い章では
    // 写しの要素の数が「ブロックの数 × 深さ」で増えるので、章全体で写す要素の数に
    // 上限を置き、超えたら経路の先頭側（遠い祖先）を落として末尾の数要素だけ写す。
    let path_budget = std::cell::Cell::new(MAX_PATH_ELEMENTS_PER_CHAPTER);
    let copy_path = |path: &[ElemRef]| -> Vec<ElemRef> {
        let left = path_budget.get();
        let take = if path.len() <= left {
            path.len()
        } else {
            path.len().min(PATH_ELEMENTS_KEPT_OVER_BUDGET)
        };
        path_budget.set(left.saturating_sub(take));
        path[path.len() - take..].to_vec()
    };
    // Anchors as (block index, inline index) at encounter time; resolved
    // to char offsets after offsets are assigned.
    let mut anchor_marks: Vec<(String, usize, usize)> = Vec::new();
    // (types, tag, id, block index, inline index)
    type SemanticMark = (Vec<String>, String, Option<String>, usize, usize);
    let mut semantic_marks: Vec<SemanticMark> = Vec::new();
    // Blocks that hold only an `<hr>` mark, in order.
    let mut rule_blocks: Vec<usize> = Vec::new();

    let flush = |blocks: &mut Vec<Block>,
                 tag: &str,
                 class: &Option<String>,
                 path: &[ElemRef],
                 current: &mut Vec<Inline>| {
        if !current.is_empty() {
            blocks.push(Block {
                tag: if opts.build_blocks {
                    tag.to_string()
                } else {
                    String::new()
                },
                class: if opts.build_blocks {
                    class.clone()
                } else {
                    None
                },
                path: if opts.build_blocks {
                    copy_path(path)
                } else {
                    Vec::new()
                },
                inlines: std::mem::take(current),
            });
        }
    };

    let context = |stack: &[ElemRef], chapter_href: &str| -> InlineContext {
        if !opts.build_blocks {
            return InlineContext::default();
        }
        let path = if stack.is_empty() {
            vec![ElemRef::new("body")]
        } else {
            copy_path(stack)
        };
        let link = stack.iter().rev().find_map(|e| {
            if e.tag == "a" {
                e.href
                    .as_ref()
                    .map(|href| resolve_link(chapter_href, href))
                    .filter(|href| !href.is_empty())
            } else {
                None
            }
        });
        InlineContext { path, link }
    };

    let metas = match opts.relations {
        Some(rel) => element_metadata(xhtml, rel),
        None => Vec::new(),
    };
    let mut elem_seq = 0usize;
    // The tag just read opens `pre` / `textarea` / `listing`: a browser
    // drops one newline that comes right after it.
    let mut after_pre_start = false;
    let mut rest = xhtml;
    let mut node_count = 0usize;
    while let Some(lt) = rest.find('<') {
        node_count += 1;
        if node_count > MAX_CHAPTER_NODES {
            break;
        }
        let (text, tail) = rest.split_at(lt);
        let after_pre = std::mem::take(&mut after_pre_start);
        if skip_depth == 0 && rp_depth == 0 {
            let mut text = decode_entities(text);
            if after_pre {
                text = without_leading_newline(text);
            }
            if !text.is_empty() {
                if let Some((base, rt, in_rt, _)) = ruby.last_mut() {
                    if *in_rt {
                        rt.push_str(&text);
                    } else {
                        base.push_str(&text);
                    }
                } else {
                    current.push(Inline::Text {
                        text,
                        ctx: context(&stack, chapter_href),
                        char_offset: 0,
                    });
                }
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];

        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag_local_name(tag);
        if name.is_empty() || name == "html" {
            continue;
        }
        if SKIP_TAGS.contains(&name.as_str()) {
            if closing {
                skip_depth = skip_depth.saturating_sub(1);
            } else if !self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 {
            continue;
        }
        after_pre_start = !closing && !self_closing && starts_preformatted(name.as_str());
        let cur_seq = if closing {
            None
        } else {
            let s = elem_seq;
            elem_seq += 1;
            Some(s)
        };
        if opts.build_semantics && !closing && semantic_marks.len() < MAX_ANCHORS {
            if let Some(epub_type) = tag_attr(tag, "epub:type") {
                let types: Vec<String> = epub_type
                    .split_whitespace()
                    .take(16)
                    .map(|t| t.to_string())
                    .collect();
                if !types.is_empty() {
                    let (block_idx, inline_idx) = if BLOCK_TAGS.contains(&name.as_str()) {
                        (blocks.len() + usize::from(!current.is_empty()), 0)
                    } else {
                        (blocks.len(), current.len())
                    };
                    semantic_marks.push((
                        types,
                        name.clone(),
                        tag_attr(tag, "id"),
                        block_idx,
                        inline_idx,
                    ));
                }
            }
        }
        if !closing && anchor_marks.len() < MAX_ANCHORS {
            if let Some(id) = tag_attr(tag, "id") {
                if BLOCK_TAGS.contains(&name.as_str()) {
                    // The id is on the block being opened; the pending
                    // inlines still belong to the previous block, which
                    // flushes first when non-empty.
                    let block_idx = blocks.len() + usize::from(!current.is_empty());
                    anchor_marks.push((id, block_idx, 0));
                } else {
                    anchor_marks.push((id, blocks.len(), current.len()));
                }
            }
        }

        // MathML: keep the markup for typesetting, with the
        // flattened text approximation as the plain-text form.
        // Author-supplied alttext stays plain text.
        if name == "math" && !closing && !self_closing {
            if let Some(end) = element_end(tail, "math") {
                let markup = &tail[..end];
                rest = &tail[end..];
                let text = mathml_to_text(markup);
                if !text.is_empty() {
                    let ctx = context(&stack, chapter_href);
                    if tag_attr(tag, "alttext").is_some_and(|a| !a.trim().is_empty()) {
                        current.push(Inline::Text {
                            text,
                            ctx,
                            char_offset: 0,
                        });
                    } else if markup.len() <= 256 * 1024 {
                        current.push(Inline::Math {
                            markup: markup.to_string(),
                            text,
                            ctx,
                            char_offset: 0,
                        });
                    } else {
                        current.push(Inline::Text {
                            text,
                            ctx,
                            char_offset: 0,
                        });
                    }
                }
                continue;
            }
        }

        // Inline SVG: capture the raw markup as one inline and
        // skip its children (their text is SVG text, not body text).
        if name == "svg" && !closing && !self_closing {
            if let Some(end) = element_end(tail, "svg") {
                if end > 8 * 1024 * 1024 {
                    // Oversized inline SVG: skip it entirely
                    // (decode_svg enforces the same cap).
                    rest = &tail[end..];
                    continue;
                }
                let markup = if opts.build_blocks {
                    tail[..end].to_string()
                } else {
                    String::new()
                };
                rest = &tail[end..];
                let mut ctx = context(&stack, chapter_href);
                if opts.build_blocks {
                    let meta = cur_seq
                        .and_then(|s| metas.get(s))
                        .cloned()
                        .unwrap_or_default();
                    ctx.path.push(ElemRef {
                        tag: "svg".to_string(),
                        class: tag_attr(tag, "class"),
                        id: tag_attr(tag, "id"),
                        style: tag_attr(tag, "style"),
                        href: None,
                        colspan: 1,
                        rowspan: 1,
                        epub_type: tag_attr(tag, "epub:type"),
                        ..meta
                    });
                }
                current.push(Inline::Svg {
                    markup,
                    ctx,
                    char_offset: 0,
                });
                continue;
            }
        }

        let elem = if opts.build_blocks {
            ElemRef {
                tag: name.clone(),
                class: tag_attr(tag, "class"),
                id: tag_attr(tag, "id"),
                style: tag_attr(tag, "style"),
                href: if name == "a" {
                    tag_attr(tag, "href").map(|h| decode_entities(&h))
                } else {
                    None
                },
                colspan: span_attr(tag, "colspan"),
                rowspan: span_attr(tag, "rowspan"),
                epub_type: tag_attr(tag, "epub:type"),
                ..cur_seq
                    .and_then(|s| metas.get(s))
                    .cloned()
                    .unwrap_or_default()
            }
        } else {
            ElemRef {
                tag: name.clone(),
                ..ElemRef::default()
            }
        };
        const VOID_TAGS: &[&str] = &[
            "br", "img", "image", "hr", "meta", "link", "input", "source", "col", "wbr", "track",
            "area", "base",
        ];
        let is_void = VOID_TAGS.contains(&name.as_str()) || self_closing;

        let popped = if closing && opts.build_blocks {
            stack.iter().rev().find(|e| e.tag == name).cloned()
        } else {
            None
        };
        if closing {
            // Pop up to and including the matching open element.
            if let Some(pos) = stack.iter().rposition(|e| e.tag == name) {
                stack.truncate(pos);
            }
        } else if !is_void && stack.len() < MAX_ELEMENT_DEPTH {
            stack.push(elem.clone());
        }

        match name.as_str() {
            "ruby" => {
                if closing {
                    if let Some((base, rt, _, ctx)) = ruby.pop() {
                        if rt.is_empty() {
                            current.push(Inline::Text {
                                text: base,
                                ctx,
                                char_offset: 0,
                            });
                        } else {
                            current.push(Inline::Ruby {
                                base,
                                rt,
                                ctx,
                                char_offset: 0,
                            });
                        }
                    }
                } else if ruby.len() < MAX_ELEMENT_DEPTH {
                    // A ruby opened inside another one: the text the outer
                    // one collected so far stays in front of it, as plain
                    // text, so the reading order is kept and the outer
                    // reading only covers the text after the inner ruby.
                    if let Some((base, _, false, ctx)) = ruby.last_mut() {
                        if !base.is_empty() {
                            current.push(Inline::Text {
                                text: std::mem::take(base),
                                ctx: ctx.clone(),
                                char_offset: 0,
                            });
                        }
                    }
                    ruby.push((
                        String::new(),
                        String::new(),
                        false,
                        context(&stack, chapter_href),
                    ));
                }
            }
            "rt" => {
                if let Some((_, _, in_rt, _)) = ruby.last_mut() {
                    *in_rt = !closing;
                }
            }
            "rp" | "rtc" => {
                // rp: fallback parentheses. rtc: a second ruby
                // annotation (e.g. romaji) — the core renders
                // one reading, and the extra annotation must
                // not pollute the base text / plain text.
                if closing {
                    rp_depth = rp_depth.saturating_sub(1);
                } else {
                    rp_depth += 1;
                }
            }
            "picture" => {
                if closing {
                    picture_source = None;
                }
            }
            "source" => {
                // <picture><source srcset type>: pick the first
                // source whose type this core can decode and
                // which carries no media condition (the img
                // fallback covers conditional sources).
                if !closing && picture_source.is_none() && stack.iter().any(|e| e.tag == "picture")
                {
                    let media_ok = tag_attr(tag, "media").is_none();
                    let type_ok = tag_attr(tag, "type").is_none_or(|t| {
                        matches!(
                            t.trim().to_ascii_lowercase().as_str(),
                            "image/png"
                                | "image/jpeg"
                                | "image/gif"
                                | "image/webp"
                                | "image/svg+xml"
                                | "image/avif"
                                | "image/bmp"
                        )
                    });
                    if media_ok && type_ok {
                        picture_source = tag_attr(tag, "srcset")
                            .and_then(|set| srcset_pick(&set))
                            .or_else(|| tag_attr(tag, "src"));
                    }
                }
            }
            "img" | "image" => {
                if !closing {
                    if let Some(src) = picture_source
                        .take()
                        .or_else(|| tag_attr(tag, "srcset").and_then(|set| srcset_pick(&set)))
                        .or_else(|| tag_attr(tag, "src"))
                        .or_else(|| tag_attr(tag, "xlink:href"))
                        .or_else(|| tag_attr(tag, "href"))
                    {
                        let mut ctx = context(&stack, chapter_href);
                        if opts.build_blocks {
                            ctx.path.push(elem.clone());
                        }
                        current.push(Inline::Image {
                            src: if opts.build_blocks {
                                resolve(chapter_href, &src)
                            } else {
                                String::new()
                            },
                            alt: if opts.build_blocks {
                                tag_attr(tag, "alt").unwrap_or_default()
                            } else {
                                String::new()
                            },
                            ctx,
                            char_offset: 0,
                        });
                    }
                }
            }
            "br" => current.push(Inline::Break { char_offset: 0 }),
            "hr" => {
                // Thematic break. The inline is an empty text that marks the
                // place: the layout draws the rule from the element's style,
                // and it adds no character (not even a block separator) to
                // the chapter text, so offsets are the same with or without
                // it. Between blocks the mark gets a block of its own, so the
                // rule takes the element's margins; inside running text it
                // stays in the block, so the text around it is not split.
                let alone = current.iter().all(is_blank_text);
                if alone {
                    flush(&mut blocks, &cur_tag, &cur_class, &cur_path, &mut current);
                }
                let mut ctx = context(&stack, chapter_href);
                if opts.build_blocks {
                    ctx.path.push(elem.clone());
                }
                let rule_path = ctx.path.clone();
                current.push(Inline::Text {
                    text: String::new(),
                    ctx,
                    char_offset: 0,
                });
                if alone {
                    // The element's own `id` points at its block, not at the
                    // blank text before it.
                    if let (Some(id), Some(mark)) = (tag_attr(tag, "id"), anchor_marks.last_mut()) {
                        if mark.0 == id {
                            *mark = (id, blocks.len(), 0);
                        }
                    }
                    rule_blocks.push(blocks.len());
                    flush(
                        &mut blocks,
                        "hr",
                        &tag_attr(tag, "class"),
                        &rule_path,
                        &mut current,
                    );
                }
            }
            "wbr" => {
                // Break opportunity: zero-width space, which the
                // line breaker may split at without painting.
                let mut ctx = context(&stack, chapter_href);
                if opts.build_blocks {
                    ctx.path.push(elem.clone());
                }
                current.push(Inline::Text {
                    text: "\u{200b}".to_string(),
                    ctx,
                    char_offset: 0,
                });
            }
            "q" => {
                // Inline quotation: paint the quote marks the
                // element implies (CSS `quotes` customisation is
                // approximated with Japanese corner brackets in
                // vertical text via vert glyphs, curly otherwise
                // is not distinguished here).
                let mut ctx = context(&stack, chapter_href);
                if opts.build_blocks {
                    ctx.path.push(elem.clone());
                }
                current.push(Inline::Text {
                    text: if closing { "」" } else { "「" }.to_string(),
                    ctx,
                    char_offset: 0,
                });
            }
            "video" if !closing => {
                // No playback in this core; the poster frame is
                // the readable stand-in, fallback text follows
                // as normal inlines.
                if let Some(poster) = tag_attr(tag, "poster") {
                    let mut ctx = context(&stack, chapter_href);
                    if opts.build_blocks {
                        ctx.path.push(elem.clone());
                    }
                    current.push(Inline::Image {
                        src: if opts.build_blocks {
                            resolve(chapter_href, &poster)
                        } else {
                            String::new()
                        },
                        alt: if opts.build_blocks {
                            tag_attr(tag, "aria-label").unwrap_or_default()
                        } else {
                            String::new()
                        },
                        ctx,
                        char_offset: 0,
                    });
                }
            }
            "input" if !closing => {
                // Form controls are not interactive here; show
                // the value/placeholder so the text is not lost.
                // Hidden inputs carry no reader-visible text.
                let hidden =
                    tag_attr(tag, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"));
                if !hidden {
                    if let Some(value) =
                        tag_attr(tag, "value").or_else(|| tag_attr(tag, "placeholder"))
                    {
                        if !value.is_empty() {
                            let mut ctx = context(&stack, chapter_href);
                            if opts.build_blocks {
                                ctx.path.push(elem.clone());
                            }
                            current.push(Inline::Text {
                                text: value,
                                ctx,
                                char_offset: 0,
                            });
                        }
                    }
                }
            }
            // Table cells: separate with a full-width space so cell
            // text does not run together (rows are blocks).
            "td" | "th" if closing => {
                // Cell context must include the cell element itself
                // for its border/background; the stack has already
                // popped it, so append it back.
                let mut ctx = context(&stack, chapter_href);
                if opts.build_blocks {
                    // The closing tag carries no attributes; use the
                    // opening element so colspan/rowspan survive.
                    ctx.path
                        .push(popped.clone().unwrap_or_else(|| elem.clone()));
                }
                current.push(Inline::CellEnd {
                    ctx,
                    char_offset: 0,
                });
            }
            _ if BLOCK_TAGS.contains(&name.as_str()) => {
                flush(&mut blocks, &cur_tag, &cur_class, &cur_path, &mut current);
                if opts.build_blocks {
                    if closing {
                        cur_tag = "body".to_string();
                        cur_class = None;
                        cur_path = if stack.is_empty() {
                            vec![ElemRef::new("body")]
                        } else {
                            copy_path(&stack)
                        };
                    } else {
                        cur_tag = name.clone();
                        cur_class = tag_attr(tag, "class");
                        cur_path = copy_path(&stack);
                    }
                }
            }
            _ => {}
        }
    }
    flush(&mut blocks, &cur_tag, &cur_class, &cur_path, &mut current);

    // Assign char offsets and build plain text. Blocks without
    // countable content (whitespace-only) neither emit a separator nor
    // advance the offset; they are dropped afterwards.
    let has_content = |b: &Block| {
        b.inlines.iter().any(|i| match i {
            Inline::Text { text, .. } => !text.trim().is_empty(),
            Inline::Ruby { .. }
            | Inline::Break { .. }
            | Inline::Image { .. }
            | Inline::Math { .. }
            | Inline::Svg { .. }
            | Inline::CellEnd { .. } => true,
        })
    };
    let mut plain_text = String::new();
    let mut pos = 0usize;
    let mut first = true;
    // pos_at[block][inline] = char offset; extra slot for end-of-block.
    let mut pos_at: Vec<Vec<usize>> = Vec::with_capacity(blocks.len());
    for block in &mut blocks {
        let mut positions = Vec::with_capacity(block.inlines.len() + 1);
        if has_content(block) {
            if !first {
                if opts.build_plain_text {
                    plain_text.push('\n');
                }
                pos += 1;
            }
            first = false;
            for inline in &mut block.inlines {
                positions.push(pos);
                match inline {
                    Inline::Text {
                        text, char_offset, ..
                    } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push_str(&plain_text_of(text));
                        }
                        pos += plain_char_count(text);
                    }
                    Inline::Ruby {
                        base, char_offset, ..
                    } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push_str(&plain_text_of(base));
                        }
                        pos += plain_char_count(base);
                    }
                    Inline::Math {
                        text, char_offset, ..
                    } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push_str(&plain_text_of(text));
                        }
                        pos += plain_char_count(text);
                    }
                    Inline::Image { char_offset, .. } | Inline::Svg { char_offset, .. } => {
                        *char_offset = pos
                    }
                    Inline::Break { char_offset } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push('\n');
                        }
                        pos += 1;
                    }
                    Inline::CellEnd { char_offset, .. } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push('\u{3000}');
                        }
                        pos += 1;
                    }
                }
            }
        } else {
            for inline in &mut block.inlines {
                positions.push(pos);
                match inline {
                    Inline::Text { char_offset, .. }
                    | Inline::Ruby { char_offset, .. }
                    | Inline::Image { char_offset, .. }
                    | Inline::Math { char_offset, .. }
                    | Inline::Svg { char_offset, .. }
                    | Inline::Break { char_offset }
                    | Inline::CellEnd { char_offset, .. } => *char_offset = pos,
                }
            }
        }
        positions.push(pos);
        pos_at.push(positions);
    }

    // A rule between blocks has no character of its own: a position on it
    // is where the text after it starts, as for the rule's own place on the
    // page. (With nothing after it, it stays at the end.)
    {
        let mut pending = rule_blocks.iter().rev().peekable();
        let mut next_start: Option<usize> = None;
        for idx in (0..blocks.len()).rev() {
            if has_content(&blocks[idx]) {
                next_start = pos_at[idx].first().copied();
            } else if pending.peek().is_some_and(|&&b| b == idx) {
                pending.next();
                if let Some(start) = next_start {
                    pos_at[idx].iter_mut().for_each(|p| *p = start);
                    for inline in &mut blocks[idx].inlines {
                        if let Inline::Text { char_offset, .. } = inline {
                            *char_offset = start;
                        }
                    }
                }
            }
        }
    }

    let mut anchors = HashMap::new();
    for (id, block_idx, inline_idx) in anchor_marks {
        let offset = pos_at
            .get(block_idx)
            .and_then(|positions| {
                positions
                    .get(inline_idx)
                    .copied()
                    .or_else(|| positions.last().copied())
            })
            .unwrap_or(pos);
        anchors.entry(id).or_insert(offset);
    }

    let semantics = if opts.build_semantics {
        semantic_marks
            .into_iter()
            .map(|(types, tag, id, block_idx, inline_idx)| {
                let char_offset = pos_at
                    .get(block_idx)
                    .and_then(|positions| {
                        positions
                            .get(inline_idx)
                            .copied()
                            .or_else(|| positions.last().copied())
                    })
                    .unwrap_or(pos);
                // A mark on a container element can land on the
                // block separator before its first content; step
                // over it so the offset points at the content.
                let char_offset = if plain_text.chars().nth(char_offset) == Some('\n') {
                    char_offset + 1
                } else {
                    char_offset
                };
                SemanticEntry {
                    types,
                    tag,
                    id,
                    char_offset: CharOffset(char_offset),
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    if opts.build_blocks {
        blocks.retain(|b| has_content(b) || b.inlines.iter().any(is_rule_mark));
    } else {
        blocks.clear();
    }
    ParsedChapter {
        blocks,
        plain_text,
        anchors,
        semantics,
    }
}

/// Resolve an `<a href>` against the chapter: in-book targets become
/// archive paths with the fragment kept; allowed external URLs
/// (http/https/mailto/tel) stay raw. Dangerous schemes
/// (`javascript:`, `data:`, `file:`, `vbscript:`, obfuscated
/// variants included) resolve to an empty string, which callers
/// treat as "no link".
pub fn resolve_link(chapter_href: &str, href: &str) -> String {
    let href = href.trim();
    match url_scheme(href) {
        Some(scheme) if scheme_allowed(&scheme) => return href.to_string(),
        Some(_) => return String::new(),
        None => {}
    }
    match href.split_once('#') {
        Some((path, frag)) if !path.is_empty() => {
            format!("{}#{}", resolve(chapter_href, path), percent_decode(frag))
        }
        Some((_, frag)) => format!("{}#{}", chapter_href, percent_decode(frag)),
        None => resolve(chapter_href, href),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn find_ascii_ci_matches_the_lowercased_search() {
        for hay in [
            "x</STYLE>y",
            "あ</Style",
            "</style",
            "a",
            "",
            "<//style</sTyle",
        ] {
            assert_eq!(
                super::find_ascii_ci(hay, "</style"),
                hay.to_ascii_lowercase().find("</style"),
                "{hay}"
            );
        }
    }

    #[test]
    fn truncate_to_char_boundary_never_splits_a_char() {
        for max in 0..12 {
            let mut s = "aあい𠮷".to_string();
            super::truncate_to_char_boundary(&mut s, max);
            assert!(s.len() <= max, "{max}");
            assert!("aあい𠮷".starts_with(&s));
        }
        let mut short = "abc".to_string();
        super::truncate_to_char_boundary(&mut short, 10);
        assert_eq!(short, "abc");
    }

    #[test]
    fn percent_decode_survives_multibyte_after_the_sign() {
        assert_eq!(super::percent_decode("a%aé"), "a%aé");
        assert_eq!(super::percent_decode("%é9"), "%é9");
        assert_eq!(super::percent_decode("x%e3%81%82"), "xあ");
        assert_eq!(crate::formats::percent_decode("a%aé"), "a%aé",);
    }

    #[test]
    fn container_attributes_over_the_cap_are_cut_at_a_char_boundary() {
        let label = "あ".repeat(2_000);
        let xml = format!(
            r#"<container><rootfiles><rootfile full-path="a.opf" media-type="x{label}" rendition:label="b{label}"/></rootfiles></container>"#
        );
        let renditions = super::parse_container(&xml);
        assert_eq!(renditions.len(), 1);
        assert!(renditions[0].media_type.len() <= 4096);
    }

    use super::*;

    #[test]
    fn nested_svg_captured_whole() {
        let xhtml = r#"<html><body><p>前</p><p><svg width="340" height="160"><rect width="10" height="10"/><svg x="10" y="10" width="70" height="44"><circle r="5"/><text>内</text></svg><text>外</text></svg></p><p>後</p></body></html>"#;
        let parsed = parse_chapter(xhtml, "OEBPS/chap1.xhtml");
        let svgs: Vec<&str> = parsed
            .blocks
            .iter()
            .flat_map(|b| b.inlines.iter())
            .filter_map(|i| match i {
                Inline::Svg { markup, .. } => Some(markup.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(svgs.len(), 1);
        assert!(
            svgs[0].contains("内") && svgs[0].contains("外"),
            "{}",
            svgs[0]
        );
        assert!(svgs[0].ends_with("</svg>"));
        // SVG text must not leak into the body plain text.
        assert_eq!(parsed.plain_text.replace('\n', ""), "前後");
    }

    #[test]
    fn parse_blocks_extracts_ruby_image_and_class() {
        let xhtml = r#"<html><head><title>t</title></head><body>
            <h1>見出し</h1>
            <p class="lead">本文<ruby>漢字<rt>かんじ</rt></ruby>と<span class="tcy">AB</span></p>
            <p><img src="img/a.png" alt="絵"/></p>
            </body></html>"#;
        let blocks = parse_blocks(xhtml, "OEBPS/chap1.xhtml");
        assert_eq!(blocks.len(), 3);
        assert!(blocks[0].is_heading());
        assert_eq!(blocks[1].class.as_deref(), Some("lead"));
        assert!(blocks[1]
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Ruby { .. })));
        assert!(blocks[1].inlines.iter().any(|i| matches!(
            i,
            Inline::Text { ctx, .. } if ctx.has_class("tcy")
        )));
        assert!(blocks[2]
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Image { src, .. } if src == "OEBPS/img/a.png")));
    }

    #[test]
    fn comment_containing_gt_does_not_leak_into_text() {
        // A `>` inside a comment must not end it: the rest of the
        // comment used to be read as body text.
        let xhtml = r#"<html><body><p>前<!--note </span> tag ">" and more-->後</p></body></html>"#;
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "前後");
    }

    #[test]
    fn comment_ends_like_the_html_tokenizer() {
        // `--!>` closes a comment, `<!-->` and `<!--->` are empty
        // comments, and an unclosed comment runs to the end.
        let xhtml = "<html><body><p>あ<!-- x > y --!>い<!-->う<!--->え</p><!-- お > か";
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "あいうえ");
        assert_eq!(html_comment_len("<!-- a -- b --> c"), Some(15));
        assert_eq!(html_comment_len("<!--- -->x"), Some(9));
        assert_eq!(html_comment_len("<!---->x"), Some(7));
        assert_eq!(html_comment_len("<!DOCTYPE html>"), None);
    }

    #[test]
    fn comment_start_inside_script_or_attribute_is_not_a_comment() {
        let xhtml = r#"<html><body><p title="<!--">あ</p><p>い</p></body></html>"#;
        assert_eq!(strip_html_comments(xhtml), xhtml);
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "あ\nい");
        // `script` and `style` text is raw: `<!--` there starts nothing.
        let raw =
            "<style>a<!--b</style><p>う</p><SCRIPT type=\"x\">if (a<!--b) {}</SCRIPT><p>え</p>";
        assert_eq!(strip_html_comments(raw), raw);
        assert_eq!(strip_html_comments("<p>お<!--x--></p>"), "<p>お</p>");
    }

    #[test]
    fn newline_right_after_pre_start_tag_is_dropped() {
        // As in a browser: only the first newline, and only right after
        // the start tag.
        let texts = |xhtml: &str| -> Vec<String> {
            parse_blocks(xhtml, "chap.xhtml")
                .iter()
                .flat_map(|b| b.inlines.iter())
                .filter_map(|i| match i {
                    Inline::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            texts("<html><body><pre>\nA\nB</pre></body></html>"),
            ["A\nB"]
        );
        assert_eq!(texts("<html><body><pre>\n\nA</pre></body></html>"), ["\nA"]);
        assert_eq!(
            texts("<html><body><pre><b>x</b>\nA</pre></body></html>"),
            ["x", "\nA"]
        );
        assert_eq!(texts("<html><body><p>\nA</p></body></html>"), ["\nA"]);
    }

    #[test]
    fn nested_ruby_keeps_readings_out_of_the_text() {
        // The Aozora Bunko converter nests `<ruby>` when readings follow one
        // another (aozora-wagahai: 実名《じつみょう》立町老梅《たちまちろうばい》).
        // The inner readings used to fall out of the ruby and into the text.
        let xhtml = "<html><body><p>前<ruby><ruby><ruby>天道<rt>てんどう</rt></ruby>実名<rt>じつみょう</rt></ruby>立町<rt>たちまち</rt></ruby>後</p></body></html>";
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "前天道実名立町後");
        let rubies: Vec<(&str, &str)> = parsed.blocks[0]
            .inlines
            .iter()
            .filter_map(|i| match i {
                Inline::Ruby { base, rt, .. } => Some((base.as_str(), rt.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            rubies,
            [
                ("天道", "てんどう"),
                ("実名", "じつみょう"),
                ("立町", "たちまち")
            ]
        );
        // Text of the outer ruby that comes before the inner one keeps its
        // place.
        let xhtml =
            "<html><body><p><ruby>あ<ruby>い<rt>i</rt></ruby>う<rt>x</rt></ruby></p></body></html>";
        assert_eq!(parse_chapter(xhtml, "chap.xhtml").plain_text, "あいう");
    }

    #[test]
    fn plain_text_and_anchors_exclude_ruby_readings() {
        let xhtml = r#"<html><body>
            <h1>見出し</h1>
            <p>本文<ruby>漢字<rt>かんじ</rt></ruby>です。</p>
            <p id="sea">海が見えた。</p>
            </body></html>"#;
        let parsed = parse_chapter(xhtml, "OEBPS/chap1.xhtml");
        assert_eq!(parsed.plain_text, "見出し\n本文漢字です。\n海が見えた。");
        assert_eq!(parsed.anchors.get("sea"), Some(&12));
        // Inline offsets index into plain_text by char.
        let ruby = parsed.blocks[1]
            .inlines
            .iter()
            .find(|i| matches!(i, Inline::Ruby { .. }))
            .unwrap();
        assert_eq!(ruby.char_offset(), 6);
        assert_eq!(ruby.char_len(), 2);
    }

    #[test]
    fn hr_adds_no_characters_and_its_anchor_is_where_the_text_after_it_starts() {
        let xhtml =
            "<html><body><p>前</p>\n<hr id=\"a\"/>\n<p id=\"b\">後</p><hr id=\"c\"/></body></html>";
        let parsed = parse_chapter(xhtml, "c.xhtml");
        assert_eq!(parsed.plain_text, "前\n後");
        // 罫線の前の字は 0、後ろの字は 2（段落の区切りの改行 1 つ分だけ）。
        assert_eq!(parsed.anchors.get("a"), Some(&2));
        assert_eq!(parsed.anchors.get("b"), Some(&2));
        // 後ろに本文が無い罫線は、本文の終わりを指す。
        assert_eq!(parsed.anchors.get("c"), Some(&3));
        let tags: Vec<&str> = parsed.blocks.iter().map(|b| b.tag.as_str()).collect();
        assert_eq!(tags, ["p", "hr", "p", "hr"]);
        let rule = &parsed.blocks[1];
        assert_eq!(rule.inlines.len(), 1);
        assert!(is_rule_mark(&rule.inlines[0]));
        assert_eq!(rule.inlines[0].char_len(), 0);
        assert_eq!(rule.path.last().map(|e| e.tag.as_str()), Some("hr"));
        assert_eq!(parse_chapter_anchors(xhtml, "c.xhtml"), parsed.anchors);
        // 段落の中の罫線は、段落を分けず、字も足さない。
        let inner = parse_chapter(
            "<html><body><p id=\"p\">前<hr id=\"h\"/>後</p></body></html>",
            "c.xhtml",
        );
        assert_eq!(inner.plain_text, "前後");
        assert_eq!(inner.anchors.get("h"), Some(&1));
        assert_eq!(inner.blocks.len(), 1);
    }

    #[test]
    fn switch_template_trigger_and_rtc_are_resolved() {
        let xhtml = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <p>前<epub:switch><epub:case required-namespace="http://www.w3.org/2002/07/owl#">OWL</epub:case><epub:default>既定</epub:default></epub:switch>後</p>
            <p><epub:switch><epub:case required-namespace="http://www.w3.org/1998/Math/MathML"><math><mi>x</mi></math></epub:case><epub:default>数式なし</epub:default></epub:switch></p>
            <template><p>雛形</p></template>
            <p><epub:trigger ref="a1" ev:event="click" action="play"/>本文<ruby><rb>漢</rb><rt>かん</rt><rtc>kan</rtc></ruby></p>
            <p><picture><source srcset="img/small.png 400w, img/large.png 1200w" type="image/png"/><img src="img/fallback.png" alt="絵"/></picture></p>
            <p><img srcset="img/a.png 1x, img/b.png 2x" alt=""/></p>
            </body></html>"#;
        let parsed = parse_chapter(xhtml, "OEBPS/chap1.xhtml");
        assert!(
            parsed.plain_text.contains("前既定後"),
            "{}",
            parsed.plain_text
        );
        assert!(!parsed.plain_text.contains("OWL"));
        assert!(!parsed.plain_text.contains("雛形"));
        assert!(!parsed.plain_text.contains("数式なし"));
        assert!(parsed.plain_text.contains('x'));
        assert!(!parsed.plain_text.contains("kan"), "{}", parsed.plain_text);
        let images: Vec<&str> = parsed
            .blocks
            .iter()
            .flat_map(|b| b.inlines.iter())
            .filter_map(|i| match i {
                Inline::Image { src, .. } => Some(src.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(images, ["OEBPS/img/large.png", "OEBPS/img/b.png"]);
    }

    #[test]
    fn mathml_text_keeps_structure_and_hides_phantom() {
        let text = mathml_to_text(
            "<math><msubsup><mi>x</mi><mi>i</mi><mn>2</mn></msubsup><mo>+</mo><mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr><mtr><mtd><mn>3</mn></mtd><mtd><mn>4</mn></mtd></mtr></mtable><mphantom><mi>ghost</mi></mphantom><mfenced open=\"[\" close=\"]\"><mi>y</mi></mfenced></math>",
        );
        assert_eq!(text, "x_i^2+[1,2;3,4;][y]");
    }

    #[test]
    fn parse_nav_toc_with_nesting() {
        let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <nav epub:type="landmarks"><ol><li><a href="chap1.xhtml">本文</a></li></ol></nav>
            <nav epub:type="toc"><ol>
            <li><a href="chap1.xhtml">第一章</a></li>
            <li><a href="chap2.xhtml">第二章</a><ol>
            <li><a href="chap2.xhtml#sea">海</a></li>
            </ol></li>
            </ol></nav>
            </body></html>"#;
        let entries = parse_nav(nav);
        assert_eq!(
            entries,
            vec![
                ("第一章".to_string(), "chap1.xhtml".to_string(), 0, None),
                ("第二章".to_string(), "chap2.xhtml".to_string(), 0, None),
                ("海".to_string(), "chap2.xhtml#sea".to_string(), 1, None),
            ]
        );
    }

    #[test]
    fn parse_ncx_toc_document_order() {
        let ncx = r#"<ncx><navMap>
            <navPoint id="n1"><navLabel><text>第一章</text></navLabel>
            <content src="chap1.xhtml"/></navPoint>
            <navPoint id="n2"><navLabel><text>第二章</text></navLabel>
            <content src="chap2.xhtml"/>
            <navPoint id="n3"><navLabel><text>海</text></navLabel>
            <content src="chap2.xhtml#sea"/></navPoint>
            </navPoint>
            </navMap></ncx>"#;
        let entries = parse_ncx(ncx);
        assert_eq!(
            entries,
            vec![
                ("第一章".to_string(), "chap1.xhtml".to_string(), 0, None),
                ("第二章".to_string(), "chap2.xhtml".to_string(), 0, None),
                ("海".to_string(), "chap2.xhtml#sea".to_string(), 1, None),
            ]
        );
    }
}

#[cfg(test)]
mod manifest_order_tests {
    use super::*;
    use std::io::Write;

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    /// manifest の項目を `items`（OPF にそのまま書く `<item>`）の順で書いた本を開く。
    fn open_with(name: &str, items: &[String], files: &[(String, String)]) -> Book {
        let opf = format!(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>順の本</dc:title></metadata>
<manifest>
<item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/>
{}
</manifest>
<spine><itemref idref="c"/></spine>
</package>"#,
            items.join("\n")
        );
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            let mut put = |file_name: &str, data: &str| {
                zip.start_file(file_name, opts).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            };
            put("META-INF/container.xml", CONTAINER);
            put("content.opf", &opf);
            put(
                "chap.xhtml",
                r#"<html><body><p class="x">表示の確認</p></body></html>"#,
            );
            for (file_name, data) in files {
                put(file_name, data);
            }
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        book
    }

    fn css_item(id: &str, href: &str) -> String {
        format!(r#"<item id="{id}" href="{href}" media-type="text/css"/>"#)
    }

    fn visible(book: &Book) -> bool {
        let mut engine = crate::Engine::new();
        let pages = engine
            .layout(book, &crate::LayoutSettings::default())
            .unwrap();
        let text: String = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                crate::DisplayItem::Glyph(g) if !g.annotation => Some(g.ch),
                _ => None,
            })
            .collect();
        text.contains("表示の確認")
    }

    #[test]
    fn manifest_iterates_in_written_order_and_keeps_first_position_of_a_repeated_id() {
        let item = |href: &str| ManifestItem {
            href: href.to_string(),
            media: String::new(),
            properties: String::new(),
            fallback: None,
            media_overlay: None,
        };
        let mut manifest = Manifest::default();
        let ids: Vec<String> = (0..200).map(|i| format!("id{}", (i * 37) % 200)).collect();
        for id in &ids {
            manifest.insert(id.clone(), item(&format!("{id}.css")));
        }
        manifest.insert(ids[3].clone(), item("replaced.css"));
        assert_eq!(manifest.len(), 200);
        let hrefs: Vec<&str> = manifest.values().map(|i| i.href.as_str()).collect();
        for (position, id) in ids.iter().enumerate() {
            let expected = if position == 3 {
                "replaced.css".to_string()
            } else {
                format!("{id}.css")
            };
            assert_eq!(hrefs[position], expected);
        }
        assert_eq!(manifest.get(&ids[3]).unwrap().href, "replaced.css");
        assert_eq!(manifest[ids[5].as_str()].href, format!("{}.css", ids[5]));
        assert!(manifest.contains_key("id0") && !manifest.contains_key("none"));
    }

    #[test]
    fn css_and_css_files_follow_the_manifest_order_not_a_hash_order() {
        // 並びを HashMap に頼っていると、項目の数が多いほど、どちらの本も
        // 書かれた順と一致する見込みは無い（30 個で 30! 分の 1）。
        let names: Vec<String> = (0..30)
            .map(|i| format!("css/s{:02}.css", (i * 7) % 30))
            .collect();
        let files: Vec<(String, String)> = names
            .iter()
            .map(|n| (n.clone(), format!("/* {n} */")))
            .collect();
        let forward: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, n)| css_item(&format!("s{i}"), n))
            .collect();
        let mut backward = forward.clone();
        backward.reverse();
        let mut backward_names = names.clone();
        backward_names.reverse();

        for (label, items, expected) in [
            ("forward", &forward, &names),
            ("backward", &backward, &backward_names),
        ] {
            let book = open_with(&format!("css-order-{label}.epub"), items, &files);
            let hrefs: Vec<&str> = book.css_files.iter().map(|(h, _)| h.as_str()).collect();
            let expected_hrefs: Vec<&str> = expected.iter().map(String::as_str).collect();
            assert_eq!(hrefs, expected_hrefs, "{label}: css_files の順");
            let joined: String = expected.iter().map(|n| format!("/* {n} */\n")).collect();
            assert_eq!(book.css, joined, "{label}: css の連結の順");
        }
    }

    #[test]
    fn the_stylesheet_written_later_in_the_manifest_wins() {
        let files = vec![
            ("a.css".to_string(), ".x{display:none}".to_string()),
            ("b.css".to_string(), ".x{display:block}".to_string()),
        ];
        // 字面の順（a, b）と id の順（b が先）を食い違わせ、manifest の順だけが効くようにする。
        let a_then_b = [css_item("z1", "a.css"), css_item("y1", "b.css")];
        let b_then_a = [css_item("y1", "b.css"), css_item("z1", "a.css")];
        let book = open_with("css-wins-ab.epub", &a_then_b, &files);
        assert!(visible(&book), "後の b.css（block）が勝つので見える");
        let book = open_with("css-wins-ba.epub", &b_then_a, &files);
        assert!(!visible(&book), "後の a.css（none）が勝つので見えない");
    }

    #[test]
    fn same_stylesheet_listed_twice_keeps_its_first_position() {
        let files = vec![
            ("a.css".to_string(), "/* a */".to_string()),
            ("b.css".to_string(), "/* b */".to_string()),
        ];
        let items = [
            css_item("a1", "a.css"),
            css_item("b1", "b.css"),
            css_item("a2", "a.css"),
        ];
        let book = open_with("css-twice.epub", &items, &files);
        let hrefs: Vec<&str> = book.css_files.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(hrefs, ["a.css", "b.css"]);
        assert_eq!(book.css, "/* a */\n/* b */\n");
    }

    #[test]
    fn first_cover_image_in_the_manifest_is_the_cover() {
        let png = |id: &str, href: &str| {
            format!(
                r#"<item id="{id}" href="{href}" media-type="image/png" properties="cover-image"/>"#
            )
        };
        let files = vec![
            ("one.png".to_string(), "1".to_string()),
            ("two.png".to_string(), "2".to_string()),
        ];
        let book = open_with(
            "cover-12.epub",
            &[png("k1", "one.png"), png("k2", "two.png")],
            &files,
        );
        assert_eq!(book.cover.unwrap().href, "one.png");
        let book = open_with(
            "cover-21.epub",
            &[png("k2", "two.png"), png("k1", "one.png")],
            &files,
        );
        assert_eq!(book.cover.unwrap().href, "two.png");
    }
}

#[cfg(test)]
mod open_error_tests {
    use super::*;
    use std::io::Write;

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn zip_with(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for (name, data) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        buf
    }

    #[test]
    fn cbz_pages_natural_order_and_comic_info() {
        // Minimal PNG header (dimensions only; bytes are not
        // decoded by the opener).
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&1200u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for name in ["page10.png", "page2.png", "__MACOSX/page1.png", "page1.png"] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(&png).unwrap();
            }
            zip.start_file("ComicInfo.xml", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(
                b"<ComicInfo><Series>Test Series</Series><Number>3</Number><Writer>Author A, Author B</Writer><LanguageISO>ja</LanguageISO><Manga>YesAndRightToLeft</Manga></ComicInfo>",
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let path = temp_file("comic.cbz", &buf);
        let book = open(&path).unwrap();
        assert_eq!(book.title, "Test Series 3");
        assert_eq!(book.metadata.creators, ["Author A", "Author B"]);
        assert_eq!(book.metadata.language.as_deref(), Some("ja"));
        assert_eq!(book.metadata.series.as_deref(), Some("Test Series"));
        assert_eq!(book.metadata.series_index.as_deref(), Some("3"));
        assert!(book.fixed_layout);
        assert!(book.vertical);
        let hrefs: Vec<&str> = book
            .fixed_layout_pages
            .iter()
            .map(|p| p.href.as_str())
            .collect();
        assert_eq!(hrefs, ["page1.png", "page2.png", "page10.png"]);
        assert_eq!(book.fixed_layout_pages[0].width, Some(800));
        assert_eq!(book.cover.as_ref().unwrap().href, "page1.png");
        assert!(book.cover_bytes().is_some());
    }

    #[cfg(feature = "cb7")]
    #[test]
    fn cb7_pages_and_comic_info() {
        // Self-generated fixture (py7zr): two PNG pages and a
        // ComicInfo.xml with a right-to-left declaration.
        let bytes = include_bytes!("../tests/fixtures/sample.cb7");
        let path = temp_file("comic.cb7", bytes);
        let book = open(&path).unwrap();
        assert_eq!(book.title, "自前CB7");
        assert!(book.fixed_layout);
        assert!(book.vertical);
        let hrefs: Vec<&str> = book
            .fixed_layout_pages
            .iter()
            .map(|p| p.href.as_str())
            .collect();
        assert_eq!(hrefs, ["001.png", "002.png"]);
        assert_eq!(book.fixed_layout_pages[0].width, Some(10));
        assert_eq!(book.cover.as_ref().unwrap().href, "001.png");
        // Garbage .cb7 errors, never panics.
        let bad = temp_file("bad.cb7", b"not a 7z archive at all");
        assert!(open(&bad).is_err());
    }

    #[cfg(not(feature = "cb7"))]
    #[test]
    fn cb7_without_the_feature_is_unsupported() {
        let bytes = include_bytes!("../tests/fixtures/sample.cb7");
        let path = temp_file("comic-off.cb7", bytes);
        let err = open(&path).unwrap_err();
        assert_eq!(err.kind(), crate::ErrorKind::Unsupported);
    }

    #[test]
    fn dropped_formats_are_unsupported_not_panic() {
        // 対応を外した形式は、拡張子の大小や中身（本物らしい先頭、壊れた中身、空）に
        // かかわらず「対応していない形式」の誤りで返り、落ちない。
        let rar5 = b"Rar!\x1a\x07\x01\x00garbage".to_vec();
        let rar4 = b"Rar!\x1a\x07\x00garbage".to_vec();
        let djvu = b"AT&TFORM\x00\x00\x00\x10DJVUgarbage".to_vec();
        let cases: [(&str, &[u8], &str); 8] = [
            ("dropped.cbr", &rar5, "cbr format"),
            ("dropped.CBR", &rar4, "cbr format"),
            ("dropped.rar", &rar5, "cbr format"),
            ("empty.cbr", b"", "cbr format"),
            ("dropped.djvu", &djvu, "djvu format"),
            ("dropped.DjVu", &djvu, "djvu format"),
            ("dropped.djv", &djvu, "djvu format"),
            ("empty.djvu", b"", "djvu format"),
        ];
        for (name, bytes, what) in cases {
            let path = temp_file(name, bytes);
            match open(&path) {
                Err(e) if e.kind() == crate::ErrorKind::Unsupported => {
                    assert_eq!(e.to_string(), format!("unsupported: {what}"), "{name}")
                }
                other => panic!("{name}: expected Unsupported({what}), got {other:?}"),
            }
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn broken_zip_is_error_not_panic() {
        let path = temp_file("broken.epub", b"this is not a zip file at all");
        assert!(open(&path).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_file_is_error() {
        assert!(open(Path::new("/nonexistent/book.epub")).is_err());
    }

    #[test]
    fn zip_without_container_is_error() {
        let path = temp_file("nocontainer.epub", &zip_with(&[("hello.txt", "hi")]));
        assert!(open(&path).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn container_pointing_at_missing_opf_is_error() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/missing.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let path = temp_file(
            "noopf.epub",
            &zip_with(&[("META-INF/container.xml", container)]),
        );
        assert!(open(&path).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn opf_without_spine_items_opens_empty() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>空の本</dc:title></metadata>
<manifest/><spine/>
</package>"#;
        let path = temp_file(
            "empty.epub",
            &zip_with(&[("META-INF/container.xml", container), ("content.opf", opf)]),
        );
        let book = open(&path).expect("empty book opens");
        assert_eq!(book.title, "空の本");
        assert!(book.chapters.is_empty());
        assert!(book.toc.is_empty());
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use std::io::Write;

    fn epub_with_opf(name: &str, opf: &str) -> std::path::PathBuf {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("META-INF/container.xml", opts).unwrap();
            zip.write_all(container.as_bytes()).unwrap();
            zip.start_file("content.opf", opts).unwrap();
            zip.write_all(opf.as_bytes()).unwrap();
            zip.start_file("chap1.xhtml", opts).unwrap();
            zip.write_all(b"<html><body><p>text</p></body></html>")
                .unwrap();
            zip.start_file("cover.png", opts).unwrap();
            zip.write_all(b"\x89PNG").unwrap();
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        path
    }

    #[test]
    fn metadata_cover_and_fixed_layout() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>固定の本</dc:title>
<dc:creator>著者一</dc:creator><dc:creator>著者二</dc:creator>
<dc:language>ja</dc:language>
<dc:identifier>urn:isbn:0000000000</dc:identifier>
<dc:publisher>出版社</dc:publisher>
<meta property="rendition:layout">pre-paginated</meta>
</metadata>
<manifest>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="cov" href="cover.png" media-type="image/png" properties="cover-image"/>
</manifest>
<spine><itemref idref="c"/></spine>
</package>"#;
        let path = epub_with_opf("fixed.epub", opf);
        let book = open(&path).expect("opens");
        assert!(book.fixed_layout);
        assert_eq!(book.metadata.creators, vec!["著者一", "著者二"]);
        assert_eq!(book.metadata.language.as_deref(), Some("ja"));
        assert_eq!(
            book.metadata.identifier.as_deref(),
            Some("urn:isbn:0000000000")
        );
        assert_eq!(
            book.cover.as_ref().map(|c| c.href.as_str()),
            Some("cover.png")
        );
        assert_eq!(book.cover_bytes().as_deref(), Some(b"\x89PNG".as_slice()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn itemref_without_manifest_item_is_not_counted_in_the_spine() {
        // Hayate Reader drops an itemref that names no manifest item before
        // it numbers the spine; the chapter after it keeps the same number.
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>幽霊の本</dc:title></metadata>
<manifest>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="cov" href="cover.png" media-type="image/png"/>
</manifest>
<spine><itemref idref="ghost"/><itemref idref="cov"/><itemref idref="ghost2"/><itemref idref="c"/></spine>
</package>"#;
        let path = epub_with_opf("ghost-itemref.epub", opf);
        let book = open(&path).expect("opens");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].spine_index, 1);
        assert_eq!(book.chapters[0].idref.as_deref(), Some("c"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn creator_roles_follow_shared_rule() {
        // Shared-format creators rule: opf:role, refining role
        // wins (last one, invalid removes), name whitespace
        // collapsed, display appends only trl/ill/edt.
        let opf = r##"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>役割の本</dc:title>
<dc:creator id="c1" opf:role="AUT" opf:file-as="Doe, John">John   Doe</dc:creator>
<dc:creator id="c2" opf:role="aut">神西清</dc:creator>
<meta refines="#c2" property="role">ill</meta>
<meta refines="#c2" property="role">TRL</meta>
<dc:creator id="c3" opf:role="edt">Sixth</dc:creator>
<meta refines="#c3" property="role">not a role!</meta>
<dc:contributor opf:role="pbl">Publisher Person</dc:contributor>
</metadata>
<manifest><item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine>
</package>"##;
        let path = epub_with_opf("roles.epub", opf);
        let book = open(&path).expect("opens");
        let details = &book.metadata.creator_details;
        assert_eq!(details.len(), 3);
        assert_eq!(details[0].name, "John Doe");
        assert_eq!(details[0].role.as_deref(), Some("aut"));
        assert_eq!(details[0].file_as.as_deref(), Some("Doe, John"));
        assert_eq!(details[1].role.as_deref(), Some("trl"));
        assert_eq!(details[2].role, None);
        assert_eq!(
            authors_display(details, "ja"),
            "John Doe, 神西清（訳）, Sixth"
        );
        assert_eq!(
            authors_display(details, "en"),
            "John Doe, 神西清 (translator), Sixth"
        );
        assert_eq!(
            book.metadata.contributor_details[0].role.as_deref(),
            Some("pbl")
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn epub2_cover_meta_and_itemref_fixed_layout() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>旧形式</dc:title>
<meta name="cover" content="cov"/>
</metadata>
<manifest>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="cov" href="cover.png" media-type="image/png"/>
</manifest>
<spine><itemref idref="c" properties="rendition:layout-pre-paginated"/></spine>
</package>"#;
        let path = epub_with_opf("epub2.epub", opf);
        let book = open(&path).expect("opens");
        assert!(book.fixed_layout);
        assert_eq!(
            book.cover.as_ref().map(|c| c.href.as_str()),
            Some("cover.png")
        );
        let _ = std::fs::remove_file(path);
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        buf.extend_from_slice(&13u32.to_be_bytes());
        buf.extend_from_slice(b"IHDR");
        buf.extend_from_slice(&width.to_be_bytes());
        buf.extend_from_slice(&height.to_be_bytes());
        buf.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        buf
    }

    #[test]
    fn fixed_layout_pages_carry_size_image_and_spread() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>漫画</dc:title><dc:language>ja</dc:language>
<meta property="rendition:layout">pre-paginated</meta>
<meta property="rendition:viewport">width=1200, height=1600</meta>
</metadata>
<manifest>
<item id="p1" href="p1.xhtml" media-type="application/xhtml+xml"/>
<item id="p2" href="img/p2.png" media-type="image/png"/>
<item id="i1" href="img/p1.png" media-type="image/png"/>
</manifest>
<spine page-progression-direction="rtl">
<itemref idref="p1" properties="rendition:page-spread-right"/>
<itemref idref="p2" properties="rendition:page-spread-left"/>
</spine>
</package>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in [
                ("META-INF/container.xml", container.as_bytes().to_vec()),
                ("content.opf", opf.as_bytes().to_vec()),
                (
                    "p1.xhtml",
                    br#"<html><head><meta name="viewport" content="width=800, height=1200"/></head><body><img src="img/p1.png"/></body></html>"#
                        .to_vec(),
                ),
                ("img/p1.png", png_header(800, 1200)),
                ("img/p2.png", png_header(1024, 1536)),
            ] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(&data).unwrap();
            }
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!(
            "hayate-native-test-{}-fxl.epub",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        assert!(book.fixed_layout);
        assert_eq!(book.fixed_layout_pages.len(), 2);
        let first = &book.fixed_layout_pages[0];
        assert_eq!(first.chapter_index, Some(0));
        assert_eq!((first.width, first.height), (Some(800), Some(1200)));
        assert_eq!(first.page_spread, Some(PageSpreadSide::Right));
        let image = first.image.as_ref().expect("page image");
        assert_eq!(image.href, "img/p1.png");
        assert_eq!(image.media_type, "image/png");
        assert_eq!((image.width, image.height), (Some(800), Some(1200)));
        assert!(book.images.contains_key(&image.href));
        // Image-only spine item: no chapter, size from viewport
        // fallback, image dimensions from the PNG header.
        let second = &book.fixed_layout_pages[1];
        assert_eq!(second.chapter_index, None);
        assert_eq!(second.page_spread, Some(PageSpreadSide::Left));
        assert_eq!((second.width, second.height), (Some(1200), Some(1600)));
        let image2 = second.image.as_ref().expect("image page");
        assert_eq!((image2.width, image2.height), (Some(1024), Some(1536)));
    }

    #[test]
    fn fixed_layout_spread_side_is_read_with_or_without_the_rendition_prefix() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>漫画</dc:title><dc:language>ja</dc:language>
<meta property="rendition:layout">pre-paginated</meta>
<meta property="rendition:viewport">width=1200, height=1600</meta>
</metadata>
<manifest>
<item id="a" href="a.png" media-type="image/png"/>
<item id="b" href="b.png" media-type="image/png"/>
<item id="c" href="c.png" media-type="image/png"/>
<item id="d" href="d.png" media-type="image/png"/>
<item id="e" href="e.png" media-type="image/png"/>
<item id="f" href="f.png" media-type="image/png"/>
</manifest>
<spine page-progression-direction="rtl">
<itemref idref="a" properties="page-spread-right"/>
<itemref idref="b" properties="page-spread-left"/>
<itemref idref="c" properties="page-spread-center"/>
<itemref idref="d" properties="rendition:layout-pre-paginated page-spread-left"/>
<itemref idref="e" properties="page-spread-rightish"/>
<itemref idref="f"/>
</spine>
</package>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            let mut files = vec![
                ("META-INF/container.xml", container.as_bytes().to_vec()),
                ("content.opf", opf.as_bytes().to_vec()),
            ];
            for name in ["a.png", "b.png", "c.png", "d.png", "e.png", "f.png"] {
                files.push((name, png_header(800, 1200)));
            }
            for (name, data) in files {
                zip.start_file(name, opts).unwrap();
                zip.write_all(&data).unwrap();
            }
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!(
            "hayate-native-test-{}-fxl-unprefixed.epub",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        let sides: Vec<_> = book
            .fixed_layout_pages
            .iter()
            .map(|page| page.page_spread)
            .collect();
        assert_eq!(
            sides,
            [
                Some(PageSpreadSide::Right),
                Some(PageSpreadSide::Left),
                Some(PageSpreadSide::Center),
                Some(PageSpreadSide::Left),
                None,
                None,
            ]
        );
    }

    #[test]
    fn multiple_renditions_list_and_select() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"
 xmlns:rendition="http://www.idpf.org/2013/rendition">
<rootfiles>
<rootfile full-path="reflow/content.opf" media-type="application/oebps-package+xml"
 rendition:layout="reflowable" rendition:language="ja" rendition:accessMode="textual"/>
<rootfile full-path="fixed/content.opf" media-type="application/oebps-package+xml"
 rendition:layout="pre-paginated" rendition:language="en" rendition:label="Fixed"/>
</rootfiles>
</container>"#;
        let opf = |title: &str, layout: &str| {
            format!(
                r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>{title}</dc:title>
<meta property="rendition:layout">{layout}</meta>
</metadata>
<manifest><item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine>
</package>"#
            )
        };
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in [
                ("META-INF/container.xml", container.to_string()),
                ("reflow/content.opf", opf("リフロー版", "reflowable")),
                ("fixed/content.opf", opf("固定版", "pre-paginated")),
                (
                    "reflow/chap.xhtml",
                    "<html><body><p>本文</p></body></html>".to_string(),
                ),
                (
                    "fixed/chap.xhtml",
                    "<html><body><p>page</p></body></html>".to_string(),
                ),
            ] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!(
            "hayate-native-test-{}-multi.epub",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();

        let renditions = list_renditions(&path).expect("list");
        assert_eq!(renditions.len(), 2);
        assert_eq!(renditions[0].layout.as_deref(), Some("reflowable"));
        assert_eq!(renditions[0].language.as_deref(), Some("ja"));
        assert_eq!(renditions[0].access_modes, vec!["textual"]);
        assert_eq!(renditions[0].title.as_deref(), Some("リフロー版"));
        assert_eq!(renditions[1].label.as_deref(), Some("Fixed"));

        // Default: first rootfile.
        let book = open(&path).expect("default opens");
        assert_eq!(book.title, "リフロー版");
        assert_eq!(book.selected_rendition, 0);
        assert_eq!(book.renditions.len(), 2);
        assert!(book.renditions[0].selected);

        // Preference picks the fixed rendition.
        let book = open_with_options(
            &path,
            &OpenOptions {
                prefer_layout: Some("pre-paginated".to_string()),
                ..Default::default()
            },
        )
        .expect("preferred opens");
        assert_eq!(book.title, "固定版");
        assert_eq!(book.selected_rendition, 1);
        assert!(book.fixed_layout);

        // Explicit index, and out-of-range is an error.
        let book = open_with_options(
            &path,
            &OpenOptions {
                rendition_index: Some(1),
                ..Default::default()
            },
        )
        .expect("indexed opens");
        assert_eq!(book.selected_rendition, 1);
        assert!(open_with_options(
            &path,
            &OpenOptions {
                rendition_index: Some(9),
                ..Default::default()
            },
        )
        .is_err());
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn resolve_clamps_traversal_and_roots_absolute() {
        assert_eq!(
            resolve("OEBPS/chap.xhtml", "../../etc/passwd"),
            "etc/passwd"
        );
        assert_eq!(resolve("OEBPS/chap.xhtml", "/etc/passwd"), "etc/passwd");
        assert_eq!(
            resolve("OEBPS/chap.xhtml", "..\\..\\secret.txt"),
            "secret.txt"
        );
        assert_eq!(
            resolve("OEBPS/text/chap.xhtml", "../img/a.png"),
            "OEBPS/img/a.png"
        );
        assert_eq!(
            resolve("OEBPS/chap.xhtml", "%2e%2e/%2e%2e/etc/passwd"),
            "etc/passwd"
        );
    }

    #[test]
    fn dangerous_link_schemes_are_dropped() {
        for href in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "  javascript:alert(1)",
            "\u{1}javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "vbscript:msgbox(1)",
            "blob:https://example.com/x",
        ] {
            assert_eq!(
                resolve_link("OEBPS/chap.xhtml", href),
                "",
                "href {href:?} must be dropped"
            );
        }
        assert_eq!(
            resolve_link("OEBPS/chap.xhtml", "https://example.com/x"),
            "https://example.com/x"
        );
        assert_eq!(
            resolve_link("OEBPS/chap.xhtml", "chap2.xhtml#sea"),
            "OEBPS/chap2.xhtml#sea"
        );
        // A colon in a relative path is not a scheme.
        assert_eq!(
            resolve_link("OEBPS/chap.xhtml", "a/b:c.xhtml"),
            "OEBPS/a/b:c.xhtml"
        );
    }

    #[test]
    fn entities_are_not_expanded() {
        // Billion-laughs style definitions stay literal: only the
        // five predefined entities and numeric refs expand.
        assert_eq!(decode_entities("&lol9;"), "&lol9;");
        assert_eq!(decode_entities("&xxe;"), "&xxe;");
        assert_eq!(decode_entities("a &amp; b &#65; &#x42;"), "a & b A B");
        // Windowed ';' search: long runs of '&' stay linear.
        let bomb = "&".repeat(100_000) + ";";
        assert_eq!(decode_entities(&bomb).len(), 100_001);
    }

    #[test]
    fn deep_nesting_is_flattened() {
        let xhtml = format!(
            "<html><body>{}text{}</body></html>",
            "<div>".repeat(10_000),
            "</div>".repeat(10_000)
        );
        let parsed = parse_chapter(&xhtml, "chap.xhtml");
        assert!(parsed.plain_text.contains("text"));
        for block in &parsed.blocks {
            assert!(block.path.len() <= MAX_ELEMENT_DEPTH);
            for inline in &block.inlines {
                if let Inline::Text { ctx, .. } = inline {
                    assert!(ctx.path.len() <= MAX_ELEMENT_DEPTH);
                }
            }
        }
    }

    #[test]
    fn node_flood_is_truncated() {
        let xhtml = format!("<html><body>{}</body></html>", "<br/>".repeat(2_000_000));
        let parsed = parse_chapter(&xhtml, "chap.xhtml");
        let inlines: usize = parsed.blocks.iter().map(|b| b.inlines.len()).sum();
        assert!(inlines <= MAX_CHAPTER_NODES);
    }

    fn epub_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for (name, data) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        buf
    }

    fn open_bytes(name: &str, bytes: &[u8]) -> Result<Book> {
        let path =
            std::env::temp_dir().join(format!("hayate-native-sec-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let result = open(&path);
        let _ = std::fs::remove_file(path);
        result
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    #[test]
    fn an_epub_in_memory_opens_like_the_same_file() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>メモリ</dc:title></metadata>
<manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine>
</package>"#;
        let bytes = epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
            ("content.opf", opf.as_bytes().to_vec()),
            (
                "c.xhtml",
                b"<html><body><p>\xe6\x9c\xac\xe6\x96\x87</p></body></html>".to_vec(),
            ),
        ]);
        let from_file = open_bytes("memory.epub", &bytes).unwrap();
        let from_memory = open_epub_bytes(&bytes, &OpenOptions::default()).unwrap();
        assert_eq!(from_memory.title, "メモリ");
        assert_eq!(from_memory.title, from_file.title);
        assert_eq!(from_memory.chapters.len(), from_file.chapters.len());
        assert_eq!(from_memory.chapters[0].xhtml, from_file.chapters[0].xhtml);
        // Bytes that are not a zip are an error, not a panic.
        let err = open_epub_bytes(b"not a zip", &OpenOptions::default()).unwrap_err();
        assert_eq!(err.kind(), crate::ErrorKind::Corrupt);
    }

    #[test]
    fn xxe_in_opf_does_not_read_files() {
        let opf = r#"<?xml version="1.0"?>
<!DOCTYPE package [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>&xxe;</dc:title></metadata>
<manifest/><spine/>
</package>"#;
        let bytes = epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
            ("content.opf", opf.as_bytes().to_vec()),
        ]);
        if let Ok(book) = open_bytes("xxe.epub", &bytes) {
            assert!(!book.title.contains("root:"));
        }
    }

    #[test]
    fn zip_entry_flood_is_rejected() {
        let entries: Vec<(String, Vec<u8>)> = (0..MAX_ZIP_ENTRIES + 1)
            .map(|i| (format!("f{i}.txt"), Vec::new()))
            .collect();
        let refs: Vec<(&str, Vec<u8>)> = entries
            .iter()
            .map(|(n, d)| (n.as_str(), d.clone()))
            .collect();
        let bytes = epub_bytes(&refs);
        assert!(matches!(
            open_bytes("flood.epub", &bytes),
            Err(e) if e.kind() == crate::ErrorKind::LimitExceeded
        ));
    }

    #[test]
    fn spine_repetition_amplification_is_capped() {
        let mut opf = String::from(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata>
<manifest><item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine>"#,
        );
        for _ in 0..MAX_CHAPTERS + 1 {
            opf.push_str(r#"<itemref idref="c"/>"#);
        }
        opf.push_str("</spine></package>");
        let bytes = epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
            ("content.opf", opf.into_bytes()),
            (
                "chap.xhtml",
                b"<html><body><p>text</p></body></html>".to_vec(),
            ),
        ]);
        assert!(matches!(
            open_bytes("spine.epub", &bytes),
            Err(e) if e.kind() == crate::ErrorKind::LimitExceeded
        ));
    }
}

#[cfg(test)]
mod epub_feature_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn sha1_known_vectors() {
        let hex = |b: [u8; 20]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(sha1(&vec![b'a'; 1_000_000])),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
    }

    #[test]
    fn deobfuscation_roundtrip_both_algorithms() {
        let original: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
        for (algo, uid) in [
            (
                Obfuscation::Idfp,
                "urn:uuid:12345678-1234-1234-1234-123456789abc",
            ),
            (
                Obfuscation::Adobe,
                "urn:uuid:12345678-1234-1234-1234-123456789abc",
            ),
        ] {
            let mut obfuscated = original.clone();
            deobfuscate_font(&mut obfuscated, algo, uid);
            assert_ne!(obfuscated, original);
            // XOR is its own inverse.
            deobfuscate_font(&mut obfuscated, algo, uid);
            assert_eq!(obfuscated, original);
        }
        // Adobe with a non-UUID identifier leaves bytes untouched.
        let mut bytes = original.clone();
        deobfuscate_font(&mut bytes, Obfuscation::Adobe, "not-a-uuid!");
        assert_eq!(bytes, original);
    }

    #[test]
    fn clock_values_parse() {
        assert_eq!(parse_clock_ms("1:02:03.5"), Some(3_723_500));
        assert_eq!(parse_clock_ms("02:03.5"), Some(123_500));
        assert_eq!(parse_clock_ms("12.5s"), Some(12_500));
        assert_eq!(parse_clock_ms("500ms"), Some(500));
        assert_eq!(parse_clock_ms("2min"), Some(120_000));
        assert_eq!(parse_clock_ms("nonsense"), None);
    }

    #[test]
    fn mathml_flattens_to_text() {
        let xhtml = r#"<html><body><p>式は <math xmlns="http://www.w3.org/1998/Math/MathML"><mfrac><mi>a</mi><mi>b</mi></mfrac><mo>+</mo><msup><mi>x</mi><mn>2</mn></msup></math> です</p>
        <p><math alttext="y = 3"><mi>y</mi></math></p></body></html>"#;
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert!(
            parsed.plain_text.contains("a/b+x^2"),
            "{}",
            parsed.plain_text
        );
        assert!(parsed.plain_text.contains("y = 3"), "{}", parsed.plain_text);
    }

    fn epub_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for (name, data) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        buf
    }

    #[test]
    fn full_feature_book_opens() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let uid = "urn:uuid:12345678-1234-1234-1234-123456789abc";
        let opf = format!(
            r##"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>機能の本</dc:title>
<dc:identifier id="uid">{uid}</dc:identifier>
<dc:subject>小説</dc:subject><dc:subject>港</dc:subject>
<dc:contributor>編集者</dc:contributor>
<dc:rights>MIT</dc:rights>
<meta property="rendition:layout">reflowable</meta>
<meta property="rendition:orientation">portrait</meta>
<meta property="rendition:spread">both</meta>
<meta property="rendition:flow">paginated</meta>
<meta property="rendition:viewport">width=1200, height=1600</meta>
<meta property="media:duration" refines="#smil1">0:01:30</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml" media-overlay="smil1"/>
<item id="notes" href="notes.xhtml" media-type="application/xhtml+xml"/>
<item id="weird" href="chap2.dtbook" media-type="application/x-dtbook+xml" fallback="c2"/>
<item id="c2" href="chap2.xhtml" media-type="application/xhtml+xml"/>
<item id="smil1" href="chap1.smil" media-type="application/smil+xml"/>
<item id="font1" href="fonts/obf.ttf" media-type="font/ttf"/>
</manifest>
<spine>
<itemref idref="c1"/>
<itemref idref="notes" linear="no"/>
<itemref idref="weird"/>
</spine>
<guide>
<reference type="text" title="本文" href="chap1.xhtml"/>
<reference type="notes" title="注" href="notes.xhtml#n1"/>
</guide>
</package>"##
        );
        let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol><li><a href="chap1.xhtml">第一章</a></li></ol></nav>
<nav epub:type="landmarks"><ol><li><a epub:type="bodymatter" href="chap1.xhtml">本文開始</a></li></ol></nav>
<nav epub:type="page-list"><ol><li><a href="chap1.xhtml#p1">1</a></li><li><a href="chap2.xhtml#p2">2</a></li></ol></nav>
</body></html>"#;
        let chap1 = r#"<html><body><p id="p1">本文です。</p><p id="s1">文一。</p><p id="s2">文二。</p></body></html>"#;
        let notes = r#"<html><body><p id="n1">注釈です。</p></body></html>"#;
        let chap2 = r#"<html><body><p id="p2">第二章。</p></body></html>"#;
        let smil = r#"<?xml version="1.0"?>
<smil xmlns="http://www.w3.org/ns/SMIL"><body><seq>
<par><text src="chap1.xhtml#s1"/><audio src="audio/a.mp3" clipBegin="0s" clipEnd="2.5s"/></par>
<par><text src="chap1.xhtml#s2"/><audio src="audio/a.mp3" clipBegin="2.5s" clipEnd="0:00:05"/></par>
</seq></body></smil>"#;
        let encryption = r#"<?xml version="1.0"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>
<enc:CipherData><enc:CipherReference URI="fonts/obf.ttf"/></enc:CipherData></enc:EncryptedData>
</encryption>"#;
        // Obfuscated font: plain bytes XORed with the IDPF key.
        let plain_font: Vec<u8> = (0..2000u32).map(|i| (i % 253) as u8).collect();
        let mut obf_font = plain_font.clone();
        deobfuscate_font(&mut obf_font, Obfuscation::Idfp, uid);

        let bytes = epub_bytes(&[
            ("META-INF/container.xml", container.as_bytes().to_vec()),
            ("META-INF/encryption.xml", encryption.as_bytes().to_vec()),
            ("OEBPS/content.opf", opf.into_bytes()),
            ("OEBPS/nav.xhtml", nav.as_bytes().to_vec()),
            ("OEBPS/chap1.xhtml", chap1.as_bytes().to_vec()),
            ("OEBPS/notes.xhtml", notes.as_bytes().to_vec()),
            ("OEBPS/chap2.xhtml", chap2.as_bytes().to_vec()),
            ("OEBPS/chap1.smil", smil.as_bytes().to_vec()),
            ("OEBPS/fonts/obf.ttf", obf_font),
        ]);
        let path =
            std::env::temp_dir().join(format!("hayate-native-feat-{}.epub", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);

        // Chapters: fallback resolved chap2, notes non-linear.
        assert_eq!(book.chapters.len(), 3);
        assert!(book.chapters[0].linear);
        assert!(!book.chapters[1].linear);
        assert_eq!(book.chapters[2].href, "OEBPS/chap2.xhtml");
        // Metadata / rendition.
        assert_eq!(book.metadata.subjects, vec!["小説", "港"]);
        assert_eq!(book.metadata.contributors, vec!["編集者"]);
        assert_eq!(book.metadata.rights.as_deref(), Some("MIT"));
        assert_eq!(book.rendition.orientation.as_deref(), Some("portrait"));
        assert_eq!(book.rendition.spread.as_deref(), Some("both"));
        assert_eq!(book.rendition.flow.as_deref(), Some("paginated"));
        assert_eq!(book.rendition.viewport, Some((1200, 1600)));
        assert!(!book.fixed_layout);
        // Nav sections.
        assert_eq!(book.toc.len(), 1);
        assert_eq!(book.landmarks.len(), 1);
        assert_eq!(book.landmarks[0].label, "本文開始");
        assert_eq!(book.page_list.len(), 2);
        assert_eq!(book.page_list[1].chapter_index, Some(2));
        // Guide.
        assert_eq!(book.guide.len(), 2);
        assert_eq!(book.guide[1].kind, "notes");
        assert_eq!(book.guide[1].chapter_index, Some(1));
        // Media overlay.
        assert_eq!(book.media_overlays.len(), 1);
        let overlay = &book.media_overlays[0];
        assert_eq!(overlay.chapter_index, Some(0));
        assert_eq!(overlay.duration_ms, Some(90_000));
        assert_eq!(overlay.clips.len(), 2);
        assert_eq!(overlay.clips[0].clip_end_ms, Some(2500));
        assert_eq!(overlay.clips[1].clip_begin_ms, 2500);
        assert_eq!(overlay.clips[1].clip_end_ms, Some(5000));
        assert!(overlay.clips[0].char_offset.is_some());
        // Deobfuscated font restored.
        assert_eq!(book.fonts.get("OEBPS/fonts/obf.ttf"), Some(&plain_font));
    }

    /// 目次・ランドマーク・ページ一覧・ガイド・メディアオーバーレイの行き先の文字位置が、
    /// 章を丸ごと解析した `parse_chapter` の `anchors` と同じになる。
    /// 保存した読書位置と同じ数え方なので、軽い解析に替えても 1 つも変わってはいけない。
    #[test]
    fn toc_and_overlay_offsets_match_full_parse() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>目次の確認</dc:title>
<dc:identifier id="uid">urn:uuid:12345678-1234-1234-1234-123456789abc</dc:identifier>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml" media-overlay="smil1"/>
<item id="c2" href="chap2.xhtml" media-type="application/xhtml+xml" media-overlay="smil2"/>
<item id="smil1" href="chap1.smil" media-type="application/smil+xml"/>
<item id="smil2" href="chap2.smil" media-type="application/smil+xml"/>
</manifest>
<spine><itemref idref="c1"/><itemref idref="c2"/></spine>
<guide>
<reference type="text" title="本文" href="chap1.xhtml#p1"/>
<reference type="notes" title="注" href="chap2.xhtml#a2"/>
</guide>
</package>"#;
        // 断片は、ブロックの先頭・インライン要素・ルビ・画像・表・整形済み・改行・
        // 数式・コメントの中・template の中・重複・空要素・百分率符号化など、
        // 位置の数え方が分かれる場所に置く。
        let chap1 = r#"<html><head><title>x</title></head><body>
<!-- <p id="ghost">x</p> -->
<section id="s0"><h1 id="h1">見出し</h1>
<p id="p1">本文<span id="sp1">強調</span><ruby id="rb1">漢字<rt>かんじ</rt></ruby>と<br id="br1"/>改行</p>
<p id="p2"><img id="im1" src="a.png" alt="図"/><svg id="sv1"><rect/></svg>後</p>
<hr id="hr1"/>
<table id="t1"><tr id="tr1"><td id="td1">セル1</td><td id="td2">セル2</td></tr></table>
<pre id="pre1">
line1
line2</pre>
<p id="p&#x3042;">日本語の id</p>
<p id="dup">一</p><p id="dup">二</p>
<ul id="ul1"><li id="li1">項目1</li><li id="li2">項目2<ul><li id="li3">入れ子</li></ul></li></ul>
<p>数式<math id="m1"><mi>x</mi><mo>=</mo><mn>1</mn></math>後</p>
<p><q id="q1">引用</q><wbr id="w1"/>続き<input id="in1" type="text" value="値"/></p>
<template><p id="tpl1">tpl</p></template>
<ruby id="rb2">漢<rt>かん</rt>字<rt>じ</rt></ruby>
<p id="last">おわり</p>
<div id="empty"></div>
</section></body></html>"#;
        let chap2 = r#"<html><body><p id="a1">二章の最初</p><div><div id="nest"><p>入れ子の中</p></div></div><p id="a2">後</p></body></html>"#;
        let ids1 = [
            "h1",
            "sp1",
            "rb1",
            "br1",
            "im1",
            "sv1",
            "hr1",
            "td2",
            "pre1",
            "p%E3%81%82",
            "dup",
            "li3",
            "m1",
            "q1",
            "in1",
            "tpl1",
            "rb2",
            "last",
            "empty",
            "ghost",
            "nothing",
        ];
        let nav_items: String = ids1
            .iter()
            .map(|id| format!(r##"<li><a href="chap1.xhtml#{id}">{id}</a></li>"##))
            .collect();
        let nav = format!(
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol>
<li><a href="chap1.xhtml">第一章</a><ol>{nav_items}</ol></li>
<li><a href="chap2.xhtml#nest">第二章</a></li>
</ol></nav>
<nav epub:type="landmarks"><ol><li><a epub:type="bodymatter" href="chap1.xhtml#p1">本文開始</a></li></ol></nav>
<nav epub:type="page-list"><ol><li><a href="chap1.xhtml#p2">1</a></li><li><a href="chap2.xhtml#a2">2</a></li></ol></nav>
</body></html>"##
        );
        let pars = |doc: &str, ids: &[&str]| -> String {
            let body: String = ids
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    format!(
                        r##"<par><text src="{doc}#{id}"/><audio src="audio/a.mp3" clipBegin="{i}s" clipEnd="{}s"/></par>"##,
                        i + 1
                    )
                })
                .collect();
            format!(
                r#"<?xml version="1.0"?><smil xmlns="http://www.w3.org/ns/SMIL"><body><seq>{body}</seq></body></smil>"#
            )
        };
        let smil1 = pars("chap1.xhtml", &ids1);
        let smil2 = pars("chap2.xhtml", &["a1", "nest", "a2", "nothing"]);

        let bytes = epub_bytes(&[
            ("META-INF/container.xml", container.as_bytes().to_vec()),
            ("OEBPS/content.opf", opf.as_bytes().to_vec()),
            ("OEBPS/nav.xhtml", nav.into_bytes()),
            ("OEBPS/chap1.xhtml", chap1.as_bytes().to_vec()),
            ("OEBPS/chap2.xhtml", chap2.as_bytes().to_vec()),
            ("OEBPS/chap1.smil", smil1.into_bytes()),
            ("OEBPS/chap2.smil", smil2.into_bytes()),
        ]);
        let path =
            std::env::temp_dir().join(format!("hayate-toc-anchors-{}.epub", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);

        let full: Vec<HashMap<String, usize>> = book
            .chapters
            .iter()
            .map(|c| parse_chapter(&c.xhtml, &c.href).anchors)
            .collect();
        let expected = |chapter: Option<usize>, fragment: &Option<String>| match (chapter, fragment)
        {
            (Some(ci), Some(frag)) => full[ci].get(frag).copied().map(CharOffset),
            (Some(_), None) => Some(CharOffset(0)),
            _ => None,
        };

        let mut resolved = 0;
        for entry in book
            .toc
            .iter()
            .chain(&book.landmarks)
            .chain(&book.page_list)
        {
            assert_eq!(
                entry.char_offset,
                expected(entry.chapter_index, &entry.fragment),
                "目次の項目 {:?} の位置",
                entry.label
            );
            resolved += usize::from(entry.char_offset.is_some());
        }
        assert!(book.toc.len() > ids1.len(), "目次の項目が足りない");
        assert!(resolved >= 20, "位置が決まった項目が少ない: {resolved}");
        for guide in &book.guide {
            assert_eq!(
                guide.char_offset,
                expected(guide.chapter_index, &guide.fragment),
                "ガイド {:?} の位置",
                guide.title
            );
        }
        assert_eq!(book.guide.len(), 2);
        assert!(book.guide.iter().all(|g| g.char_offset.is_some()));

        assert_eq!(book.media_overlays.len(), 2);
        let mut clips = 0;
        for overlay in &book.media_overlays {
            for clip in &overlay.clips {
                assert_eq!(
                    clip.char_offset,
                    expected(overlay.chapter_index, &clip.fragment),
                    "クリップ {:?} の位置",
                    clip.fragment
                );
                clips += usize::from(clip.char_offset.is_some());
            }
        }
        assert!(clips >= 20, "位置が決まったクリップが少ない: {clips}");
        // 見つからない id と、コメントの中の id は位置を持たない。
        let nothing = book.media_overlays[0]
            .clips
            .iter()
            .find(|c| c.fragment.as_deref() == Some("nothing"))
            .unwrap();
        assert_eq!(nothing.char_offset, None);
        let ghost = book
            .toc
            .iter()
            .find(|e| e.fragment.as_deref() == Some("ghost"))
            .unwrap();
        assert_eq!(ghost.char_offset, None);
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::*;
    use std::io::Write;

    fn epub_with_files(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (file_name, data) in files {
                zip.start_file(*file_name, opts).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        path
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    #[test]
    fn svg_document_in_the_spine_is_a_chapter() {
        // Hayate Reader counts an SVG spine item as a chapter; so does the
        // chapter number built from `spine_index`.
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>SVG の本</dc:title></metadata>
<manifest>
<item id="p1" href="p1.svg" media-type="image/svg+xml"/>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="p2" href="p2.svg" media-type="image/svg+xml"/>
</manifest>
<spine><itemref idref="p1"/><itemref idref="c"/><itemref idref="p2"/></spine>
</package>"#;
        let svg = r##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><rect width="100" height="100" fill="#ccc"/></svg>"##;
        let path = epub_with_files(
            "svg-spine.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("p1.svg", svg),
                ("chap1.xhtml", "<html><body><p>本文</p></body></html>"),
                ("p2.svg", svg),
            ],
        );
        let book = open(&path).expect("opens");
        let spine: Vec<_> = book.chapters.iter().map(|c| c.spine_index).collect();
        assert_eq!(spine, [0, 1, 2]);
        let blocks = parse_blocks(&book.chapters[0].xhtml, &book.chapters[0].href);
        assert!(blocks
            .iter()
            .flat_map(|b| b.inlines.iter())
            .any(|i| matches!(i, Inline::Svg { .. })));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn epub2_opf_ncx_only_opens() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="BookID">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
<dc:title>旧形式の本</dc:title>
<dc:creator opf:role="aut">著者</dc:creator>
<dc:language>ja</dc:language>
<dc:identifier id="BookID">urn:uuid:00000000-0000-0000-0000-000000000001</dc:identifier>
</metadata>
<manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="c1" href="chap1.html" media-type="application/xhtml+xml"/>
</manifest>
<spine toc="ncx"><itemref idref="c1"/></spine>
</package>"#;
        let ncx = r#"<?xml version="1.0"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head/><docTitle><text>旧形式の本</text></docTitle>
<navMap><navPoint id="n1" playOrder="1">
<navLabel><text>第一章</text></navLabel><content src="chap1.html"/>
</navPoint></navMap></ncx>"#;
        let path = epub_with_files(
            "epub2-ncx.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("toc.ncx", ncx),
                (
                    "chap1.html",
                    "<html><body><h1>第一章</h1><p>本文である。</p></body></html>",
                ),
            ],
        );
        let book = open(&path).expect("EPUB2 opens");
        let _ = std::fs::remove_file(path);
        assert_eq!(book.title, "旧形式の本");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.toc.len(), 1);
        assert_eq!(book.toc[0].label, "第一章");
        assert_eq!(book.toc[0].chapter_index, Some(0));
        assert!(chapter_plain_text(&book.chapters[0]).contains("本文である"));
    }

    #[test]
    fn guide_only_book_opens() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>ガイドのみ</dc:title><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="c1" href="chap1.html" media-type="application/xhtml+xml"/>
</manifest>
<spine><itemref idref="c1"/></spine>
<guide>
<reference type="text" title="本文" href="chap1.html"/>
<reference type="toc" title="目次" href="chap1.html#toc"/>
</guide>
</package>"#;
        let path = epub_with_files(
            "guide-only.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                (
                    "chap1.html",
                    "<html><body><h1 id=\"toc\">目次</h1><p>本文である。</p></body></html>",
                ),
            ],
        );
        let book = open(&path).expect("guide-only opens");
        let _ = std::fs::remove_file(path);
        assert_eq!(book.chapters.len(), 1);
        assert!(book.toc.is_empty());
        assert_eq!(book.guide.len(), 2);
        assert_eq!(book.guide[0].kind, "text");
        assert_eq!(book.guide[0].chapter_index, Some(0));
        assert_eq!(book.guide[1].fragment.as_deref(), Some("toc"));
    }

    #[test]
    fn daisy_dtbook_opens_as_chapter() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>DAISYの本</dc:title><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="dtb" href="book.xml" media-type="application/x-dtbook+xml"/>
</manifest>
<spine toc="ncx"><itemref idref="dtb"/></spine>
</package>"#;
        let dtbook = r#"<?xml version="1.0"?>
<dtbook xmlns="http://www.daisy.org/z3986/2005/dtbook/" version="2005-3">
<book><frontmatter><doctitle>DAISYの本</doctitle></frontmatter>
<bodymatter><level1><h1>第一章</h1>
<p>本文の段落である。</p>
<sidebar><p>傍注である。</p></sidebar>
<note id="n1"><p>注釈である。</p></note>
</level1></bodymatter></book></dtbook>"#;
        let ncx = r#"<?xml version="1.0"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head/><docTitle><text>DAISYの本</text></docTitle>
<navMap><navPoint id="n1" playOrder="1">
<navLabel><text>第一章</text></navLabel><content src="book.xml"/>
</navPoint></navMap></ncx>"#;
        let path = epub_with_files(
            "daisy.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("toc.ncx", ncx),
                ("book.xml", dtbook),
            ],
        );
        let book = open(&path).expect("DAISY opens");
        let _ = std::fs::remove_file(path);
        assert_eq!(book.chapters.len(), 1);
        let plain = chapter_plain_text(&book.chapters[0]);
        assert!(plain.contains("第一章"), "{plain}");
        assert!(plain.contains("本文の段落である"), "{plain}");
        assert!(plain.contains("傍注である"), "{plain}");
        assert!(plain.contains("注釈である"), "{plain}");
        let parsed = parse_chapter(&book.chapters[0].xhtml, &book.chapters[0].href);
        assert!(
            parsed.blocks.iter().any(|b| b.is_heading()),
            "doctitle/h1 heading block present"
        );
    }

    #[test]
    fn epub_type_semantics_and_accessibility_metadata() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>意味情報の本</dc:title><dc:language>ja</dc:language>
<meta property="schema:accessMode">textual</meta>
<meta property="schema:accessMode">visual</meta>
<meta property="schema:accessModeSufficient">textual</meta>
<meta property="schema:accessibilityFeature">alternativeText</meta>
<meta property="schema:accessibilityFeature">readingOrder</meta>
<meta property="schema:accessibilityHazard">none</meta>
<meta property="schema:accessibilitySummary">読み上げに対応している。</meta>
<meta property="dcterms:conformsTo">EPUB Accessibility 1.1 - WCAG 2.1 Level AA</meta>
<meta property="a11y:certifiedBy">作例認証</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine><itemref idref="c1"/></spine>
</package>"#;
        let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="landmarks"><ol>
<li><a epub:type="bodymatter" href="chap1.xhtml">本文</a></li>
</ol></nav>
<nav epub:type="toc"><ol><li><a href="chap1.xhtml">第一章</a></li></ol></nav>
</body></html>"#;
        let chap = r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<section epub:type="chapter" id="ch1"><h1>第一章</h1>
<p>本文<a epub:type="noteref" href="#fn1">*1</a>である。</p>
<aside epub:type="footnote" id="fn1"><p>脚注の内容。</p></aside>
</section></body></html>"##;
        let path = epub_with_files(
            "semantics.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("nav.xhtml", nav),
                ("chap1.xhtml", chap),
            ],
        );
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        // Chapter-level semantic types.
        assert_eq!(
            book.chapters[0].semantic_types,
            vec!["chapter", "noteref", "footnote"]
        );
        // Landmark epub:type preserved.
        assert_eq!(book.landmarks.len(), 1);
        assert_eq!(book.landmarks[0].epub_type.as_deref(), Some("bodymatter"));
        // Per-element semantics with offsets.
        let parsed = parse_chapter(&book.chapters[0].xhtml, &book.chapters[0].href);
        let footnote = parsed
            .semantics
            .iter()
            .find(|s| s.types.iter().any(|t| t == "footnote"))
            .expect("footnote semantic");
        assert_eq!(footnote.id.as_deref(), Some("fn1"));
        let plain: Vec<char> = parsed.plain_text.chars().collect();
        let at: String = plain[footnote.char_offset.get()..].iter().take(5).collect();
        assert!(at.starts_with("脚注の内容"), "{at}");
        // Accessibility metadata.
        let a11y = &book.metadata.accessibility;
        assert_eq!(a11y.access_modes, vec!["textual", "visual"]);
        assert_eq!(a11y.access_mode_sufficient, vec![vec!["textual"]]);
        assert_eq!(a11y.features, vec!["alternativeText", "readingOrder"]);
        assert_eq!(a11y.hazards, vec!["none"]);
        assert_eq!(a11y.summary.as_deref(), Some("読み上げに対応している。"));
        assert_eq!(a11y.conforms_to.len(), 1);
        assert_eq!(a11y.certified_by.as_deref(), Some("作例認証"));
    }

    #[test]
    fn elem_ref_eq_and_hash_consistent() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let hash_of = |e: &ElemRef| {
            let mut h = DefaultHasher::new();
            e.hash(&mut h);
            h.finish()
        };

        let xhtml = "<html><body><div><p id=\"a\" class=\"x\">1</p><p class=\"y\">2</p></div></body></html>";
        let p1 = parse_chapter(xhtml, "c.xhtml");

        // 同じ解析から複製された経路と、ブロック・インライン間の同一経路で等価かつ同じハッシュになる。
        let e1 = &p1.blocks[1].path;
        let e1_clone = e1.clone();
        let Inline::Text { ctx, .. } = &p1.blocks[1].inlines[0] else {
            panic!("text inline expected");
        };
        assert_eq!(e1, &e1_clone);
        assert_eq!(e1, &ctx.path);
        for (a, b) in e1.iter().zip(ctx.path.iter()) {
            assert_eq!(hash_of(a), hash_of(b));
        }

        // 別々に構築した同値の ElemRef も等価かつ同じハッシュになる。
        let make_summary = || {
            let mut s = ElemSummary::default();
            s.tag = "h1".to_string();
            Arc::new(s)
        };
        let mut manual_a = ElemRef::new("p");
        manual_a.prev_siblings = Arc::from([make_summary()]);
        let mut manual_b = ElemRef::new("p");
        manual_b.prev_siblings = Arc::from([make_summary()]);
        assert_eq!(manual_a, manual_b);
        assert_eq!(hash_of(&manual_a), hash_of(&manual_b));

        // 兄弟の要約リストが異なる要素は非等価。
        let mut diff = p1.blocks[1].path.last().unwrap().clone();
        diff.prev_siblings = Arc::from([]);
        assert_ne!(p1.blocks[1].path.last().unwrap(), &diff);
    }

    #[test]
    fn fast_chapter_anchors_matches_full_parse() {
        let xhtml = r#"<html><body>
            <!-- ignored <p id="ghost">x</p> -->
            <section id="s1">
                <h1 id="h1">見出し</h1>
                <p id="p1">本文<span id="sp1">強調</span><ruby id="rb1">漢字<rt>かんじ</rt></ruby>と<br id="br1"/>改行</p>
                <p id="p2"><img id="im1" src="a.png" alt="図"/><svg id="sv1"><rect/></svg></p>
                <table id="t1"><tr id="tr1"><td id="td1">セル1</td><td id="td2">セル2</td></tr></table>
                <pre id="pre1">
line1</pre>
            </section>
        </body></html>"#;
        let full = parse_chapter(xhtml, "OEBPS/ch1.xhtml");
        let fast = parse_chapter_anchors(xhtml, "OEBPS/ch1.xhtml");
        assert_eq!(fast, full.anchors);

        let (blocks, layout_anchors) = parse_blocks_for_layout(
            xhtml,
            "OEBPS/ch1.xhtml",
            crate::css::SelectorRelations::default(),
        );
        assert_eq!(layout_anchors, full.anchors);
        assert_eq!(blocks.len(), full.blocks.len());
    }
}

#[cfg(test)]
mod chapter_css_tests {
    use super::*;
    use std::io::Write;

    /// 全部の章が同じ CSS を `<link>` する EPUB を、一時のファイルに作る。
    fn epub_where_every_chapter_links_one_sheet(
        name: &str,
        chapters: usize,
        sheet: Vec<u8>,
    ) -> std::path::PathBuf {
        let manifest: String = (0..chapters)
            .map(|i| {
                format!(r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#)
            })
            .collect();
        let spine: String = (0..chapters)
            .map(|i| format!(r#"<itemref idref="c{i}"/>"#))
            .collect();
        let opf = format!(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest>{manifest}<item id="s" href="s.css" media-type="text/css"/></manifest><spine>{spine}</spine></package>"#
        );
        let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            let mut add = |name: &str, data: &[u8]| {
                zip.start_file(name, opts).unwrap();
                zip.write_all(data).unwrap();
            };
            add("META-INF/container.xml", container.as_bytes());
            add("content.opf", opf.as_bytes());
            add("s.css", &sheet);
            for i in 0..chapters {
                let xhtml = format!(
                    r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title><link rel="stylesheet" type="text/css" href="s.css"/></head><body><p>章 {i}</p></body></html>"#
                );
                add(&format!("c{i}.xhtml"), xhtml.as_bytes());
            }
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        path
    }

    #[test]
    fn chapter_css_copies_are_capped_when_every_chapter_links_a_huge_sheet() {
        // 15 MiB の空白だけの CSS を、30 の章がすべて `<link>` する。章ごとに写しを持つので、
        // 以前は章の数 × 15 MiB を確保した（章は 5000 まで許される）。
        let path = epub_where_every_chapter_links_one_sheet(
            "chapter-css-huge.epub",
            30,
            vec![b' '; 15 * 1024 * 1024],
        );
        let book = open(&path).expect("開ける");
        std::fs::remove_file(&path).ok();
        assert_eq!(book.chapters.len(), 30);
        let copies = book.chapter_css.iter().filter(|c| c.is_some()).count();
        let bytes: usize = book.chapter_css.iter().flatten().map(|c| c.len()).sum();
        assert!(copies >= 1, "上限の内側の章は、自分の CSS を持つ");
        assert!(
            bytes <= 64 * 1024 * 1024 + 16,
            "{bytes} バイトの写しを持った"
        );
    }

    #[test]
    fn ordinary_shared_stylesheet_is_kept_for_every_chapter() {
        let path = epub_where_every_chapter_links_one_sheet(
            "chapter-css-ok.epub",
            40,
            b"p { color: red; }".to_vec(),
        );
        let book = open(&path).expect("開ける");
        std::fs::remove_file(&path).ok();
        assert_eq!(book.chapter_css.len(), 40);
        assert!(book
            .chapter_css
            .iter()
            .all(|c| c.as_deref().is_some_and(|c| c.contains("color: red"))));
    }
}

#[cfg(test)]
mod ancestor_path_tests {
    use super::*;

    /// 入れ子の深い章でも、ブロックと行内の文脈が写す祖先の経路の要素の数は、
    /// ブロックの数 × 深さにならず、1 章で上限（約 210 万）までに収まる。
    #[test]
    fn ancestor_paths_copied_for_a_deeply_nested_chapter_stay_bounded() {
        let (open, close, depth) = ("<dl><dt>x</dt><dd>", "</dd></dl>", 13_000usize);
        let xhtml = format!(
            "<html><body>{}x{}</body></html>",
            open.repeat(depth),
            close.repeat(depth)
        );
        let blocks = parse_chapter(&xhtml, "c.xhtml").blocks;
        assert!(blocks.len() > 10_000, "{}", blocks.len());
        let copied: usize = blocks
            .iter()
            .map(|b| {
                b.path.len()
                    + b.inlines
                        .iter()
                        .map(|i| match i {
                            Inline::Text { ctx, .. } => ctx.path.len(),
                            _ => 0,
                        })
                        .sum::<usize>()
            })
            .sum();
        assert!(
            copied < 2_500_000,
            "経路の写しが {copied} 要素ある（ブロック {}）",
            blocks.len()
        );
    }
}
