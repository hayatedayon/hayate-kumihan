//! The data model of an opened book.
//!
//! [`Book`] and the types it holds. The most used ones are also at the
//! crate root; the rest are here. These types are the same whichever format
//! the book was opened from.
#![cfg_attr(not(feature = "epub"), allow(dead_code))]

use crate::chapter_cache::{Admit, ChapterCache};
use crate::control::{stop_if_cancelled, CancelToken};
use crate::location::AnchoredPosition;
use crate::WritingMode;
use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::display::{LinkTarget, Size};
pub(crate) use crate::error::{Error, Result};
pub use crate::html::SemanticEntry;
pub(crate) use crate::html::{chapter_plain_text, try_chapter_plain_text};
use crate::image::{guess_image_media_type, image_dimensions, svg_dimensions};
use crate::location::{AnchorMatch, BookPosition, BookRange, ChapterRange, CharOffset};
use crate::search::UnreadChapter;
use crate::sheet_cache::{CssText, SheetCache, SheetTotals};
use crate::ErrorKind;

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

/// panic を捕まえて別の値で続ける所で通す。試験のビルドでは、そのまま落とし直す。続けると、
/// 中身の欠けを見ない試験が通ってしまう。落とす仕掛け（`book::fault`）の panic は、製品と同じに扱う。
pub(crate) fn reraise_in_tests(
    payload: Box<dyn std::any::Any + Send>,
) -> Box<dyn std::any::Any + Send> {
    #[cfg(any(test, all(feature = "test-strict-panics", debug_assertions)))]
    if !panic_message(payload.as_ref()).starts_with("injected fault") {
        std::panic::resume_unwind(payload);
    }
    payload
}

/// 戻り値が `Result` でない公開関数を守る。パニックしたら、`fallback` が作る
/// 「何も見つからなかった」ときの値を返す。`guard` と同じ理由で
/// `AssertUnwindSafe` は問題ない（引数は借りるだけで、途中の値は捨てる）。
pub(crate) fn guarded<T>(fallback: impl FnOnce() -> T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|payload| {
        reraise_in_tests(payload);
        fallback()
    })
}

/// [`guarded`] の、空の値（`Default`）を返す形。
pub(crate) fn guarded_default<T: Default>(f: impl FnOnce() -> T) -> T {
    guarded(T::default, f)
}

/// Test-only fault injection: makes a chosen entry point panic, to
/// check that the guard turns it into an error.
#[cfg(test)]
pub(crate) mod fault;

mod builder;
pub(crate) mod prepare;
pub use builder::{BookBuilder, ChapterSpec, TocItem};

/// How chapters whose spine `linear` attribute is `"no"`
/// (notes, answers, ...) take part in the reading flow.
///
/// The EPUB specification keeps them out of the main flow, which
/// is the default. Hayate Reader instead reads every spine item in
/// spine order, so it picks [`NonLinear::InFlow`]. The same value
/// is accepted by [`crate::LayoutSettings`] (pages),
/// [`crate::SearchOptions`] (search) and
/// [`Book::reading_progress`] (progress), and must
/// be the same in all three for a book to be counted one way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[allow(
    clippy::exhaustive_enums,
    reason = "a chapter is either in the reading flow or out of it"
)]
pub enum NonLinear {
    /// Non-linear chapters are left out of whole-book layout,
    /// search and the reading-progress totals, but stay reachable
    /// by index (links, [`crate::BookSession::layout_chapter`]).
    #[default]
    OutOfFlow,
    /// Non-linear chapters are treated like any other chapter, in
    /// spine order.
    InFlow,
}

impl NonLinear {
    /// 章の `linear` の値の章が、この設定で本文の流れに入るか。
    pub(crate) fn includes_linear(self, linear: bool) -> bool {
        linear || self == NonLinear::InFlow
    }
}

/// 章の中身。外へは [`Chapter`] を通して見せる。
#[derive(Debug, Clone, Default)]
pub(crate) struct ChapterPart {
    /// 章の文書の、アーカイブの中のパス。
    pub(crate) href: String,
    /// 章の XHTML。[`Chapter::xhtml`] と CFI の対応は、これを分け合う。`Arc<str>` にしないのは、
    /// 作る時に本文を写すぶん、開く時の確保の山が章 1 つ分増えるため。
    pub(crate) xhtml: Arc<String>,
    /// spine の `linear`。
    pub(crate) linear: bool,
    /// 項目の無い `itemref` を除いた spine の中の番号（0 から）。CFI の spine の段はこれから作る。
    pub(crate) spine_index: usize,
    /// spine の `itemref` が指す manifest の id。
    pub(crate) idref: Option<String>,
    /// spine の `itemref` の `id`。
    pub(crate) itemref_id: Option<String>,
    /// 章の中で言っている `epub:type` の値（重なりなし、文書の順）。
    pub(crate) semantic_types: Vec<String>,
    /// このライブラリが 1 つの文書を複数の章に分けたときの、2 つ目より後の章。
    pub(crate) continued: bool,
    /// どう作った章か。ほとんどの章は既定のまま。
    pub(crate) marks: ChapterMarks,
}

/// spine に直に置いた絵を章にした版の番号。
pub(crate) const PICTURE_CHAPTERS_SINCE: u32 = 2;

/// 本文を読めない章も章の列に残すようにした版の番号。
pub(crate) const UNREADABLE_CHAPTERS_SINCE: u32 = 2;

/// 章の作られ方と出どころの印。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ChapterMarks {
    /// 中の `svg` の字を本文に数える章（固定レイアウトの章と、根が `svg` の文書の章）。
    pub(crate) svg_text: bool,
    /// 絵を 1 枚置くだけの、ライブラリが作った章。章の文書は本に無い。
    pub(crate) picture: bool,
    /// この章が章の列に加わった版の番号。前からある章は 0。
    pub(crate) added_in: u32,
    /// 章の本文を収めた ZIP の項目の、索引の CRC と申告の大きさ。EPUB の章にだけあり、ページ割りの
    /// 保存の鍵が、本文の代わりに使う。
    pub(crate) entry_stamp: Option<(u32, u64)>,
    /// 本文を読めない章の、失敗の種類。章の番号がどの開き方でも同じになるように、章は列に残し、
    /// 本文を読む時にこの失敗を返す。
    pub(crate) unreadable: Option<ErrorKind>,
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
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

    /// The direction implied by a writing mode: vertical text reads right to
    /// left, horizontal text left to right. This does not look at the language
    /// of a book; for a book, use
    /// [`Book::effective_page_progression`].
    pub fn for_writing_mode(mode: WritingMode) -> Self {
        match mode {
            WritingMode::Vertical => Self::Rtl,
            WritingMode::Horizontal => Self::Ltr,
        }
    }
}

/// 章ごとの本文の字数。数えるには章の解析が要るので、1 度数えたら覚える。本の章は作った後に
/// 変わらないので、章の番号だけで引く。写した本（`Clone`）は覚えを持たず、数え直す。
#[derive(Default)]
pub(crate) struct TextLengths(Mutex<HashMap<usize, usize>>);

impl Clone for TextLengths {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Inner {
    /// もう一度作れる覚えを手放す。本の中身（章、CSS、画像、字体）と、章の字数のような小さい値は
    /// 残す。本が持つ覚えを足すときは、ここにも足す。
    ///
    /// `data:` の画像の展開した中身は残す。展開すると URL を捨てるので、手放すと同じ名前で画像を
    /// 引けなくなる。
    fn release_caches(&self) {
        self.chapter_cache.release();
        self.sheets.release();
        self.paper_sheets.release();
        self.anchors.release();
    }
}

impl Book {
    /// Give back what the book remembers to make later work faster: the text of
    /// chapters that was read for searching and for locations, the maps behind
    /// EPUB CFIs, the places of the `id`s that links and media overlays name and
    /// the parsed style sheets. They are made again when needed,
    /// and results do not change. The chapters, style sheets, images and fonts of
    /// the book stay, so the book is as usable as before. So does the file that a
    /// book with sound or video keeps (see [`Book::resource`]).
    ///
    /// Copies of a book share what they remember, so this releases it for all of
    /// them. It can be called at any time, from any thread.
    ///
    /// A [`BookSession`](crate::BookSession) remembers more: see
    /// [`BookSession::release_memory`](crate::BookSession::release_memory).
    pub fn release_memory(&self) {
        self.inner.release_caches();
    }
}

impl std::fmt::Debug for TextLengths {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TextLengths")
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static CHAPTERS_COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What [`Book::position_at_fraction`] found.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FractionPosition {
    /// The position.
    pub position: BookPosition,
    /// The chapters that could not be read, in reading order. Their
    /// characters are not counted.
    pub unread: Vec<UnreadChapter>,
}

/// A book that has been opened: its chapters, metadata, table of contents and resources.
///
/// Open one with [`open`](crate::open), [`open_bytes`](crate::open_bytes) or the
/// same methods of [`OpenOptions`]. The resources (images, fonts, style
/// sheets) are private; read them through the accessors such as
/// [`Book::image`] and [`Book::cover_bytes`].
///
/// The methods that only return what the book holds since it was opened (the
/// title, the table of contents, the warnings and the like), and the ones that
/// copy the book with another language, do not return a [`Result`].
#[derive(Clone)]
pub struct Book {
    /// 本の中身。写しは分け合う。
    inner: Arc<Inner>,
    /// [`Book::with_language`]・[`Book::without_language`] が本の言語の代わりに使う値。
    /// `None` は代わりが無いこと、`Some(None)` は言語を無いものにすること。
    pub(crate) language_override: Option<Option<Arc<str>>>,
}

/// What a [`Book`] holds. It has nothing to read from outside the crate.
#[doc(hidden)]
#[derive(Clone)]
pub struct Inner {
    /// 開くときに指定した、本の字体のファイルの合計の上限。
    pub(crate) font_byte_limit: Option<usize>,
    /// What making the book left out. See [`Book::warnings`].
    pub(crate) warnings: Vec<BookWarning>,
    pub(crate) title: String,
    pub(crate) chapters: Vec<ChapterPart>,
    pub(crate) vertical: bool,
    pub(crate) page_progression: PageProgressionDirection,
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
    pub(crate) chapter_css: Vec<Option<Arc<CssText>>>,
    /// 解析した CSS の控え。鍵は中身なので、本の写しは分け合う。
    pub(crate) sheets: Arc<SheetCache>,
    /// [`BookBuilder`] で組み立てた本。章の CSS（`chapter_css`）は章の分だけで、本全体の CSS の上に
    /// 重ねて解析する。
    pub(crate) layered_css: bool,
    /// `@font-face` の宣言の並び。
    pub(crate) font_orders: crate::chapter_fonts::FontOrders,
    /// 章の CSS の本数と大きさの見積もり。全部の章を組むときに、本の表に入りきるかを見る。
    pub(crate) sheet_totals: SheetTotals,
    /// 紙の版面のシート（UA の既定が違う）の控え。
    pub(crate) paper_sheets: Arc<SheetCache>,
    /// Font resources keyed by archive path: TTF/OTF/TTC bytes, or WOFF/WOFF2
    /// bytes, which are unpacked when the font is registered for layout.
    /// Obfuscated (IDPF/Adobe) fonts are restored when the book is opened,
    /// when the book names the identifier that the key comes from.
    pub(crate) fonts: HashMap<String, Arc<Vec<u8>>>,
    /// Image resources keyed by archive path (e.g. `OEBPS/img/a.png`).
    /// Encoded bytes. Not public: a caller
    /// reads them through [`Book::image`] so the book stays free to load
    /// them lazily.
    pub(crate) images: HashMap<String, Arc<[u8]>>,
    /// Images written as `data:` URLs, decoded as they are asked for.
    pub(crate) data_images: crate::data_url::DataImages,
    pub(crate) toc: Vec<TocEntry>,
    pub(crate) metadata: Metadata,
    pub(crate) cover: Option<Cover>,
    pub(crate) fixed_layout: bool,
    pub(crate) landmarks: Vec<TocEntry>,
    pub(crate) page_list: Vec<TocEntry>,
    pub(crate) guide: Vec<GuideEntry>,
    pub(crate) rendition: Rendition,
    pub(crate) media_overlays: Vec<MediaOverlay>,
    /// 録音を上限で切った。
    pub(crate) overlays_cut: bool,
    pub(crate) spine_cfi_step: usize,
    pub(crate) fixed_layout_pages: Vec<FixedLayoutPage>,
    pub(crate) renditions: Vec<PublicationRendition>,
    pub(crate) selected_rendition: usize,
    pub(crate) content_features: Vec<String>,
    /// The format the book was opened as; `None` for a book built by hand.
    pub(crate) format: Option<crate::formats::Format>,
    /// What keeps parts of the book from being read.
    pub(crate) protection: crate::info::Protection,
    /// 章ごとの本文の字数の覚え。
    pub(crate) text_lengths: TextLengths,
    /// 章の本文と CFI の対応の覚え。
    pub(crate) chapter_cache: ChapterCache,
    /// 章ごとの、その章を指す最初の目次の項目の番号（無ければ `u32::MAX`）。[`Chapter::title`] が
    /// 初めて呼ばれたときに 1 回だけ作る。
    pub(crate) title_entries: std::sync::OnceLock<Box<[u32]>>,
    /// 章ごとの `id` の位置の覚え。
    pub(crate) anchors: Arc<crate::anchor_table::AnchorTable>,
    /// メモリに無い資源を読む元。EPUB と Web Publication だけが持つ。
    pub(crate) source: Option<Arc<crate::resource::Source>>,
}

// クレートの中は欄を `book.欄` で読む。
#[doc(hidden)]
impl std::ops::Deref for Book {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.inner
    }
}

#[cfg(test)]
impl std::ops::DerefMut for Book {
    fn deref_mut(&mut self) -> &mut Inner {
        let inner = Arc::make_mut(&mut self.inner);
        // 書き換える前に覚えた章の読みを残さない。
        inner.chapter_cache = ChapterCache::default();
        inner.anchors = Default::default();
        inner.sheets = Default::default();
        inner.paper_sheets = Default::default();
        inner.title_entries = Default::default();
        inner.text_lengths = Default::default();
        inner
    }
}

impl std::fmt::Debug for Book {
    /// Leaves the contents out.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Book")
            .field("title", &self.title)
            .field("chapters", &self.chapters.len())
            .field("language", &self.language())
            .finish_non_exhaustive()
    }
}

// 本・本の情報・開き方は、スレッドの間で渡せて分け合える。
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<Book>();
    shared::<crate::info::BookInfo>();
    shared::<OpenOptions>();
};

#[cfg(test)]
impl Inner {
    /// テストが欄を書いて作った中身を本にする。
    pub(crate) fn into_test_book(self) -> Book {
        Book {
            inner: Arc::new(self),
            language_override: None,
        }
    }
}

#[cfg(test)]
impl Default for Inner {
    fn default() -> Self {
        let book = BookParts::default().into_book();
        Arc::unwrap_or_clone(book.inner)
    }
}

/// クレートの中のテストが、要る欄だけを書いて本を作る。
#[cfg(test)]
impl Default for Book {
    fn default() -> Self {
        BookParts::default().into_book()
    }
}

/// 形式ごとの読み手とクレートの中のテストが作る、本の材料。欄は [`Book`] と同じで、
/// [`BookParts::into_book`] が移すだけで検査はしない（読み手が上限を守る）。
#[derive(Debug, Clone, Default)]
pub(crate) struct BookParts {
    pub(crate) warnings: Vec<BookWarning>,
    pub(crate) title: String,
    pub(crate) chapters: Vec<ChapterPart>,
    pub(crate) vertical: bool,
    pub(crate) page_progression: PageProgressionDirection,
    pub(crate) css: String,
    pub(crate) css_files: Vec<(String, String)>,
    pub(crate) chapter_css: Vec<Option<Arc<str>>>,
    /// [`BookBuilder`] で組み立てた本。章の CSS は章の分だけを持ち、本全体の CSS の上に重ねて解析する。
    pub(crate) layered_css: bool,
    /// 章ごとの `@font-face` の宣言の並び。本全体の並びは [`BookParts::into_book`] が足す。
    pub(crate) font_orders: crate::chapter_fonts::FontOrders,
    pub(crate) fonts: HashMap<String, Arc<Vec<u8>>>,
    pub(crate) images: HashMap<String, Arc<[u8]>>,
    pub(crate) toc: Vec<TocEntry>,
    pub(crate) metadata: Metadata,
    pub(crate) cover: Option<Cover>,
    pub(crate) fixed_layout: bool,
    pub(crate) landmarks: Vec<TocEntry>,
    pub(crate) page_list: Vec<TocEntry>,
    pub(crate) guide: Vec<GuideEntry>,
    pub(crate) rendition: Rendition,
    pub(crate) media_overlays: Vec<MediaOverlay>,
    /// 録音を上限で切った。
    pub(crate) overlays_cut: bool,
    pub(crate) spine_cfi_step: usize,
    pub(crate) fixed_layout_pages: Vec<FixedLayoutPage>,
    pub(crate) renditions: Vec<PublicationRendition>,
    pub(crate) selected_rendition: usize,
    pub(crate) content_features: Vec<String>,
    pub(crate) format: Option<crate::formats::Format>,
    pub(crate) protection: crate::info::Protection,
    /// 音声か動画の項目を挙げている。読み手から開いた本が、読み手を持つかを決める。
    pub(crate) media: bool,
}

/// `list` を `max` 件までにする。切ったら `true`。
fn cut<T>(list: &mut Vec<T>, max: usize) -> bool {
    let over = list.len() > max;
    list.truncate(max);
    over
}

/// 書誌の並びを上限までにする。どれかを切ったら `true`。形式ごとの読み手は上限より 1 件多く
/// 持ち、切ったことをここで見分ける。
pub(crate) fn cap_metadata(
    metadata: &mut Metadata,
    renditions: &mut Vec<PublicationRendition>,
) -> bool {
    let max = MAX_METADATA_VALUES;
    let accessibility = &mut metadata.accessibility;
    let mut over = cut(renditions, MAX_RENDITIONS)
        | cut(&mut metadata.creators, max)
        | cut(&mut metadata.creator_details, max)
        | cut(&mut metadata.contributors, max)
        | cut(&mut metadata.contributor_details, max)
        | cut(&mut metadata.subjects, max)
        | cut(&mut metadata.titles, max)
        | cut(&mut metadata.languages, max)
        | cut(&mut metadata.identifiers, max)
        | cut(&mut metadata.meta_properties, max)
        | cut(&mut accessibility.access_modes, max)
        | cut(&mut accessibility.access_mode_sufficient, max)
        | cut(&mut accessibility.features, max)
        | cut(&mut accessibility.hazards, max)
        | cut(&mut accessibility.conforms_to, max);
    for set in &mut accessibility.access_mode_sufficient {
        over |= cut(set, max);
    }
    for rendition in renditions {
        over |= cut(&mut rendition.access_modes, max);
    }
    over
}

/// 目次の類の並びを上限の件数と段までにする。件数を切ったか、深い項目の段を浅くしたら `true`。
pub(crate) fn cap_contents(
    toc: &mut Vec<TocEntry>,
    landmarks: &mut Vec<TocEntry>,
    page_list: &mut Vec<TocEntry>,
    guide: &mut Vec<GuideEntry>,
) -> bool {
    let mut flattened = false;
    for entry in toc.iter_mut().chain(&mut *landmarks).chain(&mut *page_list) {
        flattened |= entry.level > MAX_TOC_LEVEL;
        entry.level = entry.level.min(MAX_TOC_LEVEL);
    }
    flattened
        | cut(toc, MAX_TOC_ENTRIES)
        | cut(landmarks, MAX_TOC_ENTRIES)
        | cut(page_list, MAX_TOC_ENTRIES)
        | cut(guide, MAX_TOC_ENTRIES)
}

impl BookParts {
    /// [`Book::warn`] の、材料の側。
    #[allow(dead_code)] // 形式の feature がどれも無いと、呼ぶ所が無い
    pub(crate) fn warn(&mut self, kind: BookWarningKind, href: Option<&str>) {
        let mut warnings = Warnings(std::mem::take(&mut self.warnings));
        warnings.push(kind, href);
        self.warnings = warnings.0;
    }

    /// 画像を `href` に足す。同じ名前があれば置き換える。
    #[cfg(any(test, feature = "kfx"))]
    pub(crate) fn insert_image(&mut self, href: impl Into<String>, bytes: impl Into<Arc<[u8]>>) {
        self.images.insert(href.into(), bytes.into());
    }

    /// 全部を読み済みの本にする。
    pub(crate) fn into_book(self) -> Book {
        let mut parts = self;
        if cap_metadata(&mut parts.metadata, &mut parts.renditions) {
            parts.warn(
                BookWarningKind::LimitReached(crate::Limit::MetadataEntries),
                None,
            );
        }
        if cap_contents(
            &mut parts.toc,
            &mut parts.landmarks,
            &mut parts.page_list,
            &mut parts.guide,
        ) {
            parts.warn(
                BookWarningKind::LimitReached(crate::Limit::TocEntries),
                None,
            );
        }
        let Self {
            warnings,
            title,
            chapters,
            vertical,
            page_progression,
            css,
            css_files,
            chapter_css,
            layered_css,
            mut font_orders,
            fonts,
            images,
            toc,
            metadata,
            cover,
            fixed_layout,
            landmarks,
            page_list,
            guide,
            rendition,
            media_overlays,
            overlays_cut,
            spine_cfi_step,
            fixed_layout_pages,
            renditions,
            selected_rendition,
            content_features,
            format,
            protection,
            media: _,
        } = parts;
        // 本全体の順は、自分の CSS を持たない章と、章が宣言しない family の面が競うときに使う。
        if font_orders.unlinked
            || font_orders.declarations.competing()
            || chapters
                .iter()
                .any(|chapter| !font_orders.chapters.contains_key(&chapter.href))
        {
            font_orders.book = prepare::book_font_order(
                &css_files,
                &chapters,
                &font_orders.skipped,
                &mut font_orders.declarations,
            );
        }
        if layered_css {
            font_orders.put_common_first(&css_files);
        }
        let under = if layered_css { css.as_str() } else { "" };
        let chapter_css = CssText::shared_over(chapter_css, under);
        let sheet_totals = SheetTotals::of(&chapter_css, &css);
        let inner = Inner {
            font_byte_limit: None,
            text_lengths: TextLengths::default(),
            sheets: Default::default(),
            chapter_cache: ChapterCache::default(),
            title_entries: Default::default(),
            anchors: Default::default(),
            source: None,
            sheet_totals,
            paper_sheets: Default::default(),
            font_orders,
            warnings,
            title,
            chapters,
            vertical,
            page_progression,
            css,
            css_files,
            chapter_css,
            layered_css,
            fonts,
            images,
            data_images: Default::default(),
            toc,
            metadata,
            cover,
            fixed_layout,
            landmarks,
            page_list,
            guide,
            rendition,
            media_overlays,
            overlays_cut,
            spine_cfi_step,
            fixed_layout_pages,
            renditions,
            selected_rendition,
            content_features,
            format,
            protection,
        };
        Book {
            inner: Arc::new(inner),
            language_override: None,
        }
    }
}

/// Which side of a spread a fixed-layout page belongs on
/// (`page-spread-left/right/center`, with or without the
/// `rendition:` prefix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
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
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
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
    /// 画像の上の字の位置。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) text_map: Option<Arc<crate::text_map::PageTextMap>>,
    /// 本文に、1 枚の画像だけでは表せない中身（字や 2 枚目の画像）がある。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) has_more_than_image: bool,
    /// 混在の本で、流し込みと指定した項目。紙の版面に組まない。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) reflowable: bool,
    /// ページの画像の描き方。初めて要るときに調べる。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) stretched: Memo,
}

/// 読む配色ごとに 1 度だけ調べた答え。ページの中身ではないので、比べるときは数えない。
#[derive(Debug, Clone, Default)]
pub(crate) struct Memo {
    /// 字の位置の行が、章の本文の段落と合うか。
    pub(crate) positions: std::sync::OnceLock<bool>,
    /// 画像を紙いっぱいに引き伸ばすか。
    pub(crate) stretched: [std::sync::OnceLock<bool>; 2],
    /// 画像の `image-rendering`。
    pub(crate) rendering: [std::sync::OnceLock<crate::display::ImageRendering>; 2],
}

impl PartialEq for Memo {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl FixedLayoutPage {
    /// Whether the book knows where the text of this page lies on its picture.
    ///
    /// Only a PDF page whose picture is drawn by the page, over which the
    /// page shows text, has positions; a scanned page with an invisible OCR
    /// layer is the usual case. The book of such a PDF is not
    /// [fixed layout](Book::is_fixed_layout): it opens as text to reflow, and the
    /// pictures and their positions are in
    /// [`fixed_layout_pages`](Book::fixed_layout_pages) for an app that shows
    /// the scans. Opening with
    /// [`OpenOptions::with_page_text_positions`] set to `false` makes none.
    ///
    /// The pages of [`fixed_layout_spread_pages`](Book::fixed_layout_spread_pages)
    /// and of
    /// [`BookSession::fixed_layout_spread_page_typeset`](crate::BookSession::fixed_layout_spread_page_typeset)
    /// answer from these positions: the point and range calls of
    /// [`Page`](crate::Page), such as
    /// [`position_at_point`](crate::Page::position_at_point) and
    /// [`rects_for_range`](crate::Page::rects_for_range), and its
    /// [`lines`](crate::Page::lines). Nothing is added to what the page draws.
    /// A spread that also holds a page to typeset has no positions.
    /// A page whose positions do not match its text has none either, which
    /// [`LayoutWarningKind::ResourceFailed`](crate::LayoutWarningKind::ResourceFailed)
    /// reports.
    ///
    /// ```no_run
    /// # fn show(bytes: &[u8]) -> hayate_kumihan::Result<()> {
    /// let book = hayate_kumihan::open_bytes(bytes, hayate_kumihan::Format::Pdf)?;
    /// let hits = book.search("word", &Default::default())?.hits;
    /// let size = hayate_kumihan::Size::new(1200.0, 800.0);
    /// for spread in book.fixed_layout_spread_pages(size, &Default::default())? {
    ///     for hit in &hits {
    ///         // Empty when the hit is not on this spread.
    ///         let marks = spread.page.rects_for_range(hit.range);
    /// #       let _ = marks;
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The places are approximate where the PDF does not give the widths of
    /// its characters, as with many fonts of Japanese PDFs that are not
    /// encoded by glyph number: a line that mixes half-width and full-width
    /// characters can drift.
    #[must_use]
    pub fn has_text_positions(&self) -> bool {
        self.text_map.is_some()
    }

    /// Whether the spine declares this item as reflowable inside a
    /// fixed-layout book. Such an item is a chapter, not one sheet: lay
    /// [`chapter_index`](Self::chapter_index) out with
    /// [`BookSession::layout_chapter`](crate::BookSession::layout_chapter) to
    /// show all of it. The typeset fixed-layout calls show only its first page.
    pub fn is_reflowable(&self) -> bool {
        self.reflowable
    }

    /// Whether the page only shows its picture: the typeset fixed-layout calls
    /// place the image and set no text. A page with text, with more than one
    /// image or without a page image answers `false`.
    ///
    /// # Errors
    ///
    /// When the document of the page could not be read, so what it shows is
    /// not known.
    pub fn is_image_only(&self) -> crate::Result<bool> {
        if self.chapter_index.is_none() && self.image.is_none() {
            return Err(crate::Error::new(
                crate::ErrorKind::Corrupt,
                "the document of the fixed-layout page could not be read",
            ));
        }
        Ok(!self.is_typeset())
    }

    /// 紙の大きさ。宣言が無い辺は決まった大きさにする。
    pub(crate) fn sheet_size(&self) -> (f32, f32) {
        let side = |declared: Option<u32>, fallback: u32| {
            declared.filter(|&v| v > 0).unwrap_or(fallback) as f32
        };
        (side(self.width, 1000), side(self.height, 1400))
    }

    /// 字を組む口（[`crate::BookSession::fixed_layout_spread_page_typeset`]）が、画像を置くだけでなく
    /// 本文を組むページか。
    pub(crate) fn is_typeset(&self) -> bool {
        self.chapter_index.is_some() && (self.image.is_none() || self.has_more_than_image)
    }
}

/// The image backing a fixed-layout page.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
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
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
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

/// The most warnings a book keeps from its opening, not counting the one that
/// says there were more.
const MAX_BOOK_WARNINGS: usize = 256;
/// 持つ知らせの数の上限。上の数と、ほかにもあったことを知らせる 1 件。
pub(crate) const MAX_KEPT_WARNINGS: usize = MAX_BOOK_WARNINGS + 1;

/// The most chars of a path a warning keeps.
const MAX_WARNING_HREF_CHARS: usize = 1_024;

/// 本から来た文字列を知らせに入れる形にする。改行などの制御文字は逃がし、
/// [`MAX_WARNING_HREF_CHARS`] 字を超える分は切る。
pub(crate) fn warning_text(text: &str) -> String {
    let mut out = String::new();
    let mut length = 0;
    for c in text.chars() {
        // 行の区切りのほか、幅の無い字と、後ろの文の向きを変える字も逃がす。
        let escaped = c.is_control()
            || matches!(
                c,
                '\u{200B}'..='\u{200F}'
                    | '\u{2028}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            );
        let width = if escaped { c.escape_default().len() } else { 1 };
        if length + width > MAX_WARNING_HREF_CHARS {
            break;
        }
        length += width;
        if escaped {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Something that making a book left out or could not read. The book is made
/// all the same, without it. See [`Book::warnings`].
///
/// `Display` gives a message for logs, in English.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BookWarning {
    /// What the warning is about.
    pub kind: BookWarningKind,
    /// The path inside the book of what was left out or could not be read, or
    /// another name it goes by there, when the warning is about one thing: for
    /// a PDF the number of the page, and for
    /// [`BookWarningKind::AnnotationIgnored`] the annotation. It is cut at
    /// 1,024 chars.
    ///
    /// The book chooses this text. It can hold control characters and the
    /// ones that change the direction of writing, so make it safe before
    /// showing or logging it, and a log or a report sent elsewhere carries
    /// pieces of the book with it. The message holds it too.
    pub href: Option<String>,
}

impl std::fmt::Display for BookWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::Limit;
        f.write_str(match self.kind {
            BookWarningKind::LimitReached(Limit::FontBytes) => {
                "font left out at the size limit of fonts"
            }
            BookWarningKind::LimitReached(Limit::BaseReferences) => {
                "references left unresolved against a base past the limit"
            }
            BookWarningKind::LimitReached(Limit::DataFonts) => {
                "font left out at the limit on the number of fonts written as data: URLs"
            }
            BookWarningKind::LimitReached(Limit::CssBytes) => {
                "style sheets left out at the size limit of style sheets"
            }
            BookWarningKind::LimitReached(Limit::ImageBytes) => {
                "picture left out at the size limit of pictures"
            }
            BookWarningKind::LimitReached(Limit::EntryBytes) => {
                "left out, being larger than one file of a book may be"
            }
            BookWarningKind::LimitReached(Limit::TextPositions) => {
                "text positions of pictures left out at the limit"
            }
            BookWarningKind::LimitReached(Limit::Chapters) => {
                "chapters left out at the limit of chapters"
            }
            BookWarningKind::LimitReached(Limit::MediaOverlays) => {
                "read-aloud left out at the limit"
            }
            BookWarningKind::LimitReached(Limit::StyleSheets) => {
                "style sheets left out at the limit of their number or depth"
            }
            BookWarningKind::LimitReached(Limit::TocEntries) => {
                "entries of the table of contents left out at the limit"
            }
            BookWarningKind::LimitReached(Limit::MetadataEntries) => {
                "entries of the metadata left out at the limit"
            }
            BookWarningKind::LimitReached(Limit::InfoBytes) => {
                "left out at the limit of reading the facts of a book alone"
            }
            BookWarningKind::LimitReached(_) => "left out at a limit",
            BookWarningKind::ChapterMissing => "chapter is not in the book",
            BookWarningKind::ResourceMissing => "resource is not in the book",
            BookWarningKind::ResourceUnreadable => "resource could not be read",
            BookWarningKind::ResourceUnsupported => "resource of a kind that is not read",
            BookWarningKind::StyleSheetSkipped => "style sheet could not be read",
            BookWarningKind::TocUnreadable => "table of contents could not be read",
            BookWarningKind::TocTargetMissing => "entry of the contents leads nowhere",
            BookWarningKind::AnnotationIgnored => "annotation not understood",
            BookWarningKind::UnusedResource => "resource that nothing uses",
            BookWarningKind::MoreWarnings => "there were more warnings than are kept",
        })?;
        match &self.href {
            Some(href) => write!(f, ": {href}"),
            None => Ok(()),
        }
    }
}

/// What a [`BookWarning`] is about.
///
/// New kinds may be added in a minor release, so a `match` needs a wildcard
/// arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
pub enum BookWarningKind {
    /// Something that the book can be read without was left out at a limit.
    /// The [`Limit`](crate::Limit) says which one.
    LimitReached(crate::Limit),
    /// The reading order names a chapter that the book does not hold. It is
    /// left out of the chapters.
    ChapterMissing,
    /// The book names an image, a font or a style sheet that it does not hold.
    ResourceMissing,
    /// A chapter, an image, a font or another part of the book could not be
    /// read, and is left out.
    ResourceUnreadable,
    /// A part of the book is of a kind this library does not read, such as a
    /// picture format it does not know, and is left out. A chapter of an EPUB
    /// that declares a font with `@font-face` inside its `body` says this too:
    /// the chapter is laid out, but that font is not loaded.
    ResourceUnsupported,
    /// A style sheet that a chapter links or imports could not be read, so the
    /// chapter is typeset without it.
    StyleSheetSkipped,
    /// The table of contents is declared, but could not be read, so the book
    /// has none.
    TocUnreadable,
    /// An entry of the table of contents or of another list of links leads to
    /// no chapter. The entry is kept. An entry of the contents that names a
    /// document outside the reading order counts too.
    TocTargetMissing,
    /// An annotation of an Aozora Bunko text was not understood, and has no
    /// effect.
    AnnotationIgnored,
    /// A font given to [`BookBuilder::font`] that no `@font-face` rule names,
    /// or a style sheet given to [`BookBuilder::stylesheet`] that no chapter
    /// reads.
    UnusedResource,
    /// More was left out than the list holds. It is the last warning.
    MoreWarnings,
}

/// The warnings of a book being made: at most 256, each said once, and one
/// more that says there were others.
#[derive(Default)]
pub(crate) struct Warnings(pub(crate) Vec<BookWarning>);

impl Book {
    /// 作った本の中身を書き換える。写しがあれば、そちらは変えない。
    #[allow(dead_code)] // 形式の feature がどれも無いと、呼ぶ所が無い
    /// ほどいた後の本の字体の合計の上限。ファイルの合計の上限の 2 倍。
    pub(crate) fn expanded_font_limit(&self) -> usize {
        self.inner
            .font_byte_limit
            .unwrap_or(MAX_TOTAL_FONT_BYTES)
            .saturating_mul(2)
    }

    pub(crate) fn inner_mut(&mut self) -> &mut Inner {
        Arc::make_mut(&mut self.inner)
    }

    /// Adds a warning to a book that is already made.
    #[allow(dead_code)] // 形式の feature がどれも無いと、呼ぶ所が無い
    pub(crate) fn warn(&mut self, kind: BookWarningKind, href: Option<&str>) {
        let inner = self.inner_mut();
        let mut warnings = Warnings(std::mem::take(&mut inner.warnings));
        warnings.push(kind, href);
        inner.warnings = warnings.0;
    }
}

impl Warnings {
    pub(crate) fn push(&mut self, kind: BookWarningKind, href: Option<&str>) {
        if self.0.len() > MAX_BOOK_WARNINGS {
            return;
        }
        let href = href.map(warning_text);
        let href = href.as_deref();
        if self
            .0
            .iter()
            .any(|w| w.kind == kind && w.href.as_deref() == href)
        {
            return;
        }
        if self.0.len() == MAX_BOOK_WARNINGS {
            self.0.push(BookWarning {
                kind: BookWarningKind::MoreWarnings,
                href: None,
            });
            return;
        }
        self.0.push(BookWarning {
            kind,
            href: href.map(str::to_string),
        });
    }
}

/// Options for opening a book and for reading its facts: which rendition to
/// open, limits on what a book may hold and how large a cover to read.
#[derive(Clone, Default)]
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
    /// Viewport in px for evaluating
    /// `rendition:media` queries during selection. When set,
    /// a rendition whose media query matches is preferred
    /// and one whose query does not match is deprioritised.
    pub viewport: Option<Size>,
    /// The largest book written as a single text file (Aozora Bunko text,
    /// HTML, Markdown, FB2 and the lightweight markups) to open, in bytes.
    /// A larger book is refused with [`ErrorKind::LimitExceeded`], before it is
    /// read when it is opened by path.
    ///
    /// `None` (the default) keeps the fixed limit of 32 MiB. A value can lower
    /// the limit but never raise it: a larger value is rounded down to the
    /// fixed limit. It does not apply to the other formats, which have limits
    /// of their own.
    pub max_text_bytes: Option<u64>,
    /// The largest number of bytes the images of a book may hold in all. A book
    /// with more is refused with [`ErrorKind::LimitExceeded`].
    ///
    /// Like the other limits below, `None` (the default) keeps the fixed limit
    /// of the format, and a value can lower it but never raise it.
    pub max_total_image_bytes: Option<u64>,
    /// The largest number of chapters, or of pages of a comic.
    pub max_chapters: Option<usize>,
    /// The largest number of bytes the chapter documents may hold in all.
    pub max_total_chapter_bytes: Option<u64>,
    /// The largest number of bytes the fonts embedded in a book may hold in all.
    /// Unlike the other limits it does not refuse the book: a font that would
    /// go past it is not used, and the book says so in
    /// [`Book::warnings`]. An EPUB counts its fonts in the order of its
    /// manifest, every other format in the order of their names.
    ///
    /// The fonts a book's CSS names are counted a second time, by the size they
    /// expand to as their headers state it, in the order they are registered.
    /// Their total may reach twice the lowered cap, or 256 MiB where this is
    /// not lowered.
    pub max_total_font_bytes: Option<u64>,
    /// The largest cover image [`open_info`](OpenOptions::open_info) reads, at
    /// most 16 MiB, which is what `None` (the default) keeps. A larger cover is
    /// still named in the facts, with its media type but without its bytes and
    /// size, and 0 reads the bytes of no cover.
    pub max_cover_bytes: Option<u64>,
    /// Stops the opening when it is cancelled from another thread: the call
    /// then returns [`ErrorKind::Cancelled`]
    /// instead of a book or its facts.
    ///
    /// The token is looked at as the book is read: at least once for every
    /// 64 KiB read of a file or of an archive entry, and between the records,
    /// entries, chapters and pages that the format is made of, and between the
    /// lines of a text. Some steps are not stopped part way, so a cancellation
    /// takes effect after them: the reading of the object structure of a PDF,
    /// and a single pass over one document, such as the decoding of its
    /// characters or the cleaning of the HTML of a file or of a page of a web
    /// archive. The size limit of each format bounds how long these take.
    pub cancel_token: Option<crate::CancelToken>,
    /// The password of an encrypted PDF, tried when the empty password does
    /// not open it. No other format takes a password. A PDF that needs one and
    /// is given none or a wrong one fails with
    /// [`ErrorKind::PasswordRequired`],
    /// and [`open_info`](OpenOptions::open_info) says
    /// [`Protection::PasswordRequired`](crate::Protection::PasswordRequired)
    /// of it. It is not kept in the book, and the `Debug` output of these
    /// options does not show it. The copies of it made while the file is read
    /// are freed, not wiped.
    pub password: Option<String>,
    /// `with_page_text_positions(false)` を指定した。
    pub(crate) skip_page_text_positions: bool,
    /// `with_navigation(true)` を指定した。
    pub(crate) navigation: bool,
}

impl std::fmt::Debug for OpenOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Every field is named here, so that a new one is not left out.
        let Self {
            rendition_index,
            prefer_layout,
            prefer_language,
            prefer_access_mode,
            viewport,
            max_text_bytes,
            max_total_image_bytes,
            max_chapters,
            max_total_chapter_bytes,
            max_total_font_bytes,
            max_cover_bytes,
            cancel_token,
            password,
            skip_page_text_positions,
            navigation,
        } = self;
        f.debug_struct("OpenOptions")
            .field("rendition_index", rendition_index)
            .field("prefer_layout", prefer_layout)
            .field("prefer_language", prefer_language)
            .field("prefer_access_mode", prefer_access_mode)
            .field("viewport", viewport)
            .field("max_text_bytes", max_text_bytes)
            .field("max_total_image_bytes", max_total_image_bytes)
            .field("max_chapters", max_chapters)
            .field("max_total_chapter_bytes", max_total_chapter_bytes)
            .field("max_total_font_bytes", max_total_font_bytes)
            .field("max_cover_bytes", max_cover_bytes)
            .field("cancel_token", cancel_token)
            .field("password", &password.as_ref().map(|_| "(hidden)"))
            .field("page_text_positions", &!skip_page_text_positions)
            .field("navigation", navigation)
            .finish()
    }
}

/// The limit a caller asked for, when it is lower than the fixed one.
fn lowered(asked: Option<u64>, fixed: usize) -> usize {
    asked.map_or(fixed, |asked| {
        usize::try_from(asked).map_or(fixed, |asked| asked.min(fixed))
    })
}

impl OpenOptions {
    /// Set [`rendition_index`](OpenOptions::rendition_index).
    #[must_use]
    pub fn with_rendition_index(mut self, index: impl Into<Option<usize>>) -> Self {
        self.rendition_index = index.into();
        self
    }

    /// Set [`prefer_layout`](OpenOptions::prefer_layout).
    ///
    /// Takes the text (see [`OptionalText`](crate::OptionalText)) or `None`.
    #[must_use]
    pub fn with_prefer_layout(mut self, layout: impl crate::OptionalText<String>) -> Self {
        self.prefer_layout = layout.into_option();
        self
    }

    /// Set [`prefer_language`](OpenOptions::prefer_language).
    ///
    /// Takes the text (see [`OptionalText`](crate::OptionalText)) or `None`.
    #[must_use]
    pub fn with_prefer_language(mut self, language: impl crate::OptionalText<String>) -> Self {
        self.prefer_language = language.into_option();
        self
    }

    /// Set [`prefer_access_mode`](OpenOptions::prefer_access_mode).
    ///
    /// Takes the text (see [`OptionalText`](crate::OptionalText)) or `None`.
    #[must_use]
    pub fn with_prefer_access_mode(mut self, mode: impl crate::OptionalText<String>) -> Self {
        self.prefer_access_mode = mode.into_option();
        self
    }

    /// Set [`viewport`](OpenOptions::viewport).
    #[must_use]
    pub fn with_viewport(mut self, viewport: impl Into<Option<Size>>) -> Self {
        self.viewport = viewport.into();
        self
    }

    /// Whether to find where the text of a page lies on its picture
    /// ([`FixedLayoutPage::has_text_positions`]). It applies to PDF, including
    /// the PDF inside a KFX Print Replica; no other format has positions yet.
    /// They are found by default; an app that shows these books only as
    /// reflowed text can turn it off to open them with less time and memory.
    /// The text of the book is the same either way.
    #[must_use]
    pub fn with_page_text_positions(mut self, on: bool) -> Self {
        self.skip_page_text_positions = !on;
        self
    }

    /// Only [`open_info`](OpenOptions::open_info) and
    /// [`open_info_reader`](OpenOptions::open_info_reader) look at this; the
    /// openings of a book do not.
    ///
    /// `true` makes them read the contents too, which
    /// [`BookInfo::navigation`](crate::BookInfo::navigation) then gives. Off by
    /// default: a list of books does not need them.
    ///
    /// For an EPUB, a comic zip, a PDF, a KF8 and a KFX book only what holds the
    /// contents is read besides what is read anyway. Every other format is opened; see
    /// [`BookNavigation`](crate::BookNavigation).
    #[must_use]
    pub fn with_navigation(mut self, on: bool) -> Self {
        self.navigation = on;
        self
    }

    /// Set [`max_text_bytes`](OpenOptions::max_text_bytes).
    #[must_use]
    pub fn with_max_text_bytes(mut self, bytes: impl Into<Option<u64>>) -> Self {
        self.max_text_bytes = bytes.into();
        self
    }

    /// Set [`max_total_image_bytes`](OpenOptions::max_total_image_bytes).
    #[must_use]
    pub fn with_max_total_image_bytes(mut self, bytes: impl Into<Option<u64>>) -> Self {
        self.max_total_image_bytes = bytes.into();
        self
    }

    /// Set [`max_chapters`](OpenOptions::max_chapters).
    #[must_use]
    pub fn with_max_chapters(mut self, chapters: impl Into<Option<usize>>) -> Self {
        self.max_chapters = chapters.into();
        self
    }

    /// Set [`max_total_chapter_bytes`](OpenOptions::max_total_chapter_bytes).
    #[must_use]
    pub fn with_max_total_chapter_bytes(mut self, bytes: impl Into<Option<u64>>) -> Self {
        self.max_total_chapter_bytes = bytes.into();
        self
    }

    /// Set [`max_total_font_bytes`](OpenOptions::max_total_font_bytes).
    #[must_use]
    pub fn with_max_total_font_bytes(mut self, bytes: impl Into<Option<u64>>) -> Self {
        self.max_total_font_bytes = bytes.into();
        self
    }

    /// Set [`max_cover_bytes`](OpenOptions::max_cover_bytes).
    #[must_use]
    pub fn with_max_cover_bytes(mut self, bytes: impl Into<Option<u64>>) -> Self {
        self.max_cover_bytes = bytes.into();
        self
    }

    /// Set [`password`](OpenOptions::password).
    ///
    /// Takes the text (see [`OptionalText`](crate::OptionalText)) or `None`.
    #[must_use]
    pub fn with_password(mut self, password: impl crate::OptionalText<String>) -> Self {
        self.password = password.into_option();
        self
    }

    /// Set [`cancel_token`](OpenOptions::cancel_token).
    #[must_use]
    pub fn with_cancel_token(mut self, token: impl Into<Option<crate::CancelToken>>) -> Self {
        self.cancel_token = token.into();
        self
    }

    pub(crate) fn chapter_limit(&self) -> usize {
        self.max_chapters
            .map_or(MAX_CHAPTERS, |asked| asked.min(MAX_CHAPTERS))
    }

    pub(crate) fn chapter_byte_limit(&self) -> usize {
        lowered(self.max_total_chapter_bytes, MAX_TOTAL_CHAPTER_BYTES)
    }

    pub(crate) fn font_byte_limit(&self) -> usize {
        lowered(self.max_total_font_bytes, MAX_TOTAL_FONT_BYTES)
    }

    pub(crate) fn image_byte_limit(&self) -> usize {
        lowered(self.max_total_image_bytes, MAX_TOTAL_IMAGE_BYTES)
    }

    /// [`open_info`](crate::open_info) with these options: the facts of the
    /// book at `path`, read without opening it where the format allows.
    ///
    /// The options choose the rendition of an EPUB that has several, and set
    /// [`max_cover_bytes`](OpenOptions::max_cover_bytes) and
    /// [`max_chapters`](OpenOptions::max_chapters). The limits on what a book
    /// holds apply to the formats that are opened in full to read their facts.
    /// The number of chapters of a MOBI, AZW3 or KFX book is not known without
    /// reading the book, so their facts are returned without checking
    /// `max_chapters`. The `max_chapters` of a PDF read in part is checked
    /// against its pages, and [`password`](OpenOptions::password) is tried on
    /// an encrypted one.
    ///
    /// EPUB, comic zip, MOBI, AZW3 and most KFX and PDF books are read without
    /// opening them; the other formats, text files and documents among them,
    /// are opened in full. See [`open_info`](crate::open_info) for what a PDF
    /// does not give. To list many books, read the facts first with
    /// `with_max_cover_bytes(Some(0))`, and read a cover when it is shown.
    pub fn open_info(&self, path: impl AsRef<Path>) -> Result<crate::BookInfo> {
        crate::book::guard(|| crate::info::info_of_path(path.as_ref(), self))
    }

    /// [`open_info`](OpenOptions::open_info) for a book that can be read and
    /// sought, of the given format.
    pub fn open_info_reader<R: std::io::Read + std::io::Seek>(
        &self,
        reader: R,
        format: crate::formats::Format,
    ) -> Result<crate::BookInfo> {
        crate::book::guard(|| crate::info::info_of_reader(reader, format, self))
    }

    /// Open a book from a file. The format is chosen by the extension of
    /// `path` ([`Format::from_path`](crate::formats::Format::from_path)); an
    /// extension that is not known is an [`ErrorKind::Unsupported`] error.
    /// A zip is told apart by what it holds, so an EPUB renamed `.zip` still
    /// opens as an EPUB.
    ///
    /// The options choose a rendition when an EPUB has several (the default is
    /// the first rootfile in `container.xml`) and set
    /// [`max_text_bytes`](OpenOptions::max_text_bytes). A malformed book never
    /// panics: the failure is an [`Error`].
    pub fn open(&self, path: impl AsRef<Path>) -> Result<Book> {
        crate::book::guard(|| crate::formats::open_with_options(path.as_ref(), self))
    }

    /// Open a book held in memory, for hosts that get the bytes from somewhere
    /// other than a file (a download, an archive, a test). The caller names the
    /// [`Format`](crate::formats::Format), because bytes have no extension to
    /// read it from.
    ///
    /// Text formats are read as UTF-8 when the bytes are valid UTF-8, and
    /// otherwise as one of the encodings
    /// [`decode_text_bytes`](crate::formats::decode_text_bytes) knows. Fonts
    /// embedded in the book are registered by the [`Engine`](crate::Engine)
    /// when it typesets the book.
    pub fn open_bytes(&self, bytes: &[u8], format: crate::formats::Format) -> Result<Book> {
        crate::book::guard(|| crate::formats::open_bytes_with(bytes, format, self))
    }

    /// Open a book from a reader, such as a file the caller opened or one kept
    /// by a storage service. The book is read from its beginning, wherever the
    /// reader is, and the result is that of
    /// [`open_bytes`](OpenOptions::open_bytes) on its bytes.
    ///
    /// EPUB, CBZ and CB7 are read by seeking within the reader. Every other
    /// format is read into memory whole before it is opened, up to the file
    /// size limit of its format, and 1 GiB where it has none. A read or a seek
    /// of the reader that fails makes the opening fail with [`ErrorKind::Io`],
    /// rather than give a book with parts left out.
    ///
    /// An EPUB or a Web Publication that lists an audio or video file, or has a
    /// media overlay, keeps the reader, and
    /// [`Book::resource`] and [`Book::open_resource`] read from it for as long
    /// as the book or a copy of it lives. A `Cursor` over the whole file stays
    /// in memory with it. Every other book has dropped the reader when this
    /// returns. Files are told apart by the media type the book declares, so a
    /// book that lists its audio as something else, and has no media overlay,
    /// does not keep the reader. A kept reader is taken to give the same bytes every time: a
    /// change is noticed only when the check value of an entry differs.
    pub fn open_reader<R: std::io::Read + std::io::Seek + Send + 'static>(
        &self,
        reader: R,
        format: crate::formats::Format,
    ) -> Result<Book> {
        crate::book::guard(|| crate::formats::open_reader_with(reader, format, self))
    }
}

/// One EPUB 2 `<guide><reference>` entry.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
}

/// When a book asks for two pages side by side, as its `rendition:spread` says.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RenditionSpread {
    /// `none`: never.
    None,
    /// `landscape`: in a landscape window.
    Landscape,
    /// `portrait`: in a portrait window. EPUB 3.3 deprecates this value,
    /// and says reading systems should treat it as `both`.
    Portrait,
    /// `both`: in either.
    Both,
    /// `auto`: the reading system chooses.
    Auto,
    /// Any other value, as the book writes it.
    Other(String),
}

impl RenditionSpread {
    /// The value as `rendition:spread` writes it.
    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "none",
            Self::Landscape => "landscape",
            Self::Portrait => "portrait",
            Self::Both => "both",
            Self::Auto => "auto",
            Self::Other(value) => value,
        }
    }
}

/// Reads a `rendition:spread` value. A value with no variant of its own is kept
/// as [`RenditionSpread::Other`].
impl From<&str> for RenditionSpread {
    fn from(value: &str) -> Self {
        match value {
            "none" => Self::None,
            "landscape" => Self::Landscape,
            "portrait" => Self::Portrait,
            "both" => Self::Both,
            "auto" => Self::Auto,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// Rendition properties from OPF metadata / spine itemrefs.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Rendition {
    /// `rendition:layout`: `reflowable` / `pre-paginated`.
    pub layout: Option<String>,
    /// `rendition:orientation`: `portrait` / `landscape` / `auto`.
    pub orientation: Option<String>,
    /// `rendition:spread`.
    pub spread: Option<RenditionSpread>,
    /// `rendition:flow`: `paginated` / `scrolled-continuous` /
    /// `scrolled-doc` / `auto`.
    pub flow: Option<String>,
    /// `rendition:viewport`, when parseable.
    pub viewport: Option<Size<u32>>,
}

/// One media overlay document (SMIL) and its synchronisation
/// clips in document order.
///
/// What the package says about the narration as a whole, such as
/// `media:narrator`, `media:active-class` and `media:playback-active-class`,
/// is in [`Metadata::meta_properties`].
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
    /// 区切り。同じ SMIL を指す overlay は分け合う。
    pub(crate) data: Arc<crate::overlay_data::OverlayData>,
    /// [`Book::media_overlays`] の中の番号。
    pub(crate) index: usize,
}

/// One synchronised text/audio clip (`<par>` in SMIL).
///
/// The clips of [`MediaOverlay::clips`] say what the overlay says. A clip
/// that a lookup of [`Book`] gives, such as
/// [`Book::overlay_clip_at_time`] or [`Book::next_overlay_clip`], also has its
/// place in the text, [`range`](OverlayClip::range) and
/// [`anchor`](OverlayClip::anchor).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct OverlayClip {
    /// Fragment id in the content document.
    pub fragment: Option<String>,
    /// Archive path of the audio resource. Clips of the same file share the
    /// name.
    #[cfg_attr(feature = "serde", serde(serialize_with = "serialize_name"))]
    pub audio_href: Arc<str>,
    /// Start of the clip in the audio file, in milliseconds.
    pub clip_begin_ms: u64,
    /// End of the clip in the audio file, in milliseconds. `None` plays to
    /// the end of the audio: the book says no end, or one that is not after
    /// the start. The library does not read how long the audio is.
    pub clip_end_ms: Option<u64>,
    /// Chapter of the text the clip reads: the one its `text` names, or else
    /// that of the overlay, [`MediaOverlay::chapter_index`]. `None` when the
    /// `text` names a file that is not a chapter.
    pub chapter_index: Option<usize>,
    /// Index of the overlay in [`Book::media_overlays`].
    pub overlay_index: usize,
    /// Which of the [`MediaOverlay::clips`] this is, from 0.
    pub clip_index: usize,
    /// The structures the clip is in, from the outermost: the `epub:type` of
    /// the `body` and of each `seq` around the `par`, and of the `par`
    /// itself. A reading system uses them to skip footnotes or page numbers,
    /// or to leave a table or a list.
    pub structures: Vec<OverlayStructure>,
    /// The characters of the element the clip names, all of them. Empty, at
    /// the place of the element, when it has no text; the whole chapter when
    /// the clip names no element. `None` in [`MediaOverlay::clips`] and for an
    /// overlay without a chapter.
    pub range: Option<ChapterRange>,
    /// Whether the element the clip names was found, and if not, why. `None`
    /// where [`range`](OverlayClip::range) is.
    pub anchor: Option<AnchorMatch>,
}

#[cfg(feature = "serde")]
fn serialize_name<S: serde::Serializer>(
    name: &Arc<str>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(name)
}

impl OverlayClip {
    /// Whether the clip is in a structure with the `epub:type` term `term`,
    /// such as `footnote`, `pagebreak` or `table`.
    pub fn is_in(&self, term: &str) -> bool {
        self.structures.iter().any(|s| s.has_type(term))
    }
}

/// One element of a media overlay that has an `epub:type` and holds a clip.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct OverlayStructure {
    /// The `epub:type` as written: terms separated by spaces.
    pub epub_type: String,
    /// Tells the elements of one overlay apart: clips in the same element have
    /// the same number. To leave a structure, go on until a clip no longer
    /// has this number (or is in another overlay).
    pub element: u32,
}

impl OverlayStructure {
    /// Whether [`epub_type`](OverlayStructure::epub_type) holds `term`.
    pub fn has_type(&self, term: &str) -> bool {
        self.epub_type.split_ascii_whitespace().any(|t| t == term)
    }
}

/// Source-image facts for zoom display, without decoding.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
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
    /// Build a book from one HTML document, with no feature needed. The
    /// `<title>` names the book; `title_hint` names it when the document has
    /// none. `<style>` content becomes the book stylesheet, and scripts are
    /// never run. A panic while building is an
    /// [`ErrorKind::Panicked`] error.
    ///
    /// A document longer than 32 MiB, the limit for an HTML file that is
    /// opened, is an
    /// [`ErrorKind::LimitExceeded`] error.
    pub fn from_html(html: &str, title_hint: &str) -> Result<Book> {
        crate::book::guard(|| {
            crate::formats::check_text_length(html)?;
            Ok(crate::formats::html_into_book(html, title_hint))
        })
    }

    /// Build a book from plain text, with no feature needed. Neither markup
    /// nor Aozora Bunko notation in the text is read. `title_hint`
    /// names the book, which has one chapter. A line break (`\n`, `\r\n` or
    /// `\r`) starts a new line, and an empty line takes the height of a line.
    /// Lines are not indented. A panic while building is an
    /// [`ErrorKind::Panicked`] error.
    ///
    /// The plain text of the chapter, in which character positions are counted,
    /// is the given text with its line breaks as `\n`: `\r\n` and a lone
    /// `\r` each count as one character. Tabs are kept.
    /// Spaces and tabs at the start of a line are drawn, and a tab advances to
    /// the next tab stop, eight spaces apart.
    ///
    /// A text longer than 32 MiB, the limit for a text file that is opened, is
    /// an [`ErrorKind::LimitExceeded`] error.
    pub fn from_text(text: &str, title_hint: &str) -> Result<Book> {
        crate::book::guard(|| {
            crate::formats::check_text_length(text)?;
            Ok(crate::formats::text_book(text, title_hint))
        })
    }

    /// What making the book left out or could not read, in the order it was
    /// met. The list does not change afterwards. It holds at most 256
    /// warnings, each said once, followed by one of kind
    /// [`BookWarningKind::MoreWarnings`] when there were others.
    ///
    /// The book chooses the names in the warnings. See
    /// [`BookWarning::href`] before showing, logging or sending them.
    pub fn warnings(&self) -> &[BookWarning] {
        &self.warnings
    }

    /// The bibliographic facts of the book, the same [`BookInfo`](crate::BookInfo)
    /// that [`open_info`](crate::open_info) gets without opening it. It is made from
    /// the book's fields as they are now. The cover carries the image bytes.
    pub fn info(&self) -> crate::info::BookInfo {
        crate::info::BookInfo::of_book(self)
    }

    /// Plain text of a range, for copying a selection made with
    /// [`Page::position_at_point`](crate::Page::position_at_point).
    /// It takes a [`ChapterRange`] or a [`BookRange`]; the text of the
    /// chapters of a range that crosses them is joined with nothing in
    /// between. The two ends of a range are put in order when the range is
    /// made. Ends past the end of a chapter are clamped, and chapters the
    /// book does not have give no text.
    ///
    /// # Errors
    ///
    /// When a chapter of the range cannot be read.
    /// [`Error::chapter_index`](crate::Error::chapter_index) says which one.
    pub fn text_in(&self, range: impl Into<BookRange>) -> Result<String> {
        let range = range.into();
        crate::book::guard(|| {
            let (start, end) = (range.start(), range.end());
            let mut out = String::new();
            let last = end.chapter_index.min(self.chapters.len().saturating_sub(1));
            for index in start.chapter_index..=last {
                let from = if index == start.chapter_index {
                    start.char_offset.get()
                } else {
                    0
                };
                let to = if index == end.chapter_index {
                    end.char_offset.get()
                } else {
                    usize::MAX
                };
                if from < to {
                    let text = crate::book::guard(|| self.cached_text(index, Admit::IfRoom))
                        .map_err(|error| error.in_chapter(index))?;
                    let Some(text) = text else {
                        continue;
                    };
                    out.extend(text.chars().skip(from).take(to - from));
                }
            }
            Ok(out)
        })
    }

    fn title_entries(&self) -> &[u32] {
        self.title_entries.get_or_init(|| {
            let mut entries = vec![u32::MAX; self.chapters.len()].into_boxed_slice();
            for (entry, toc) in (0..u32::MAX).zip(&self.toc) {
                if let Some(first) = toc.chapter_index.and_then(|index| entries.get_mut(index)) {
                    if *first == u32::MAX {
                        *first = entry;
                    }
                }
            }
            entries
        })
    }

    pub(crate) fn chapter_cache(&self) -> &ChapterCache {
        &self.chapter_cache
    }

    fn lengths(&self) -> MutexGuard<'_, HashMap<usize, usize>> {
        self.text_lengths
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of characters of a chapter's plain text, counted once. 0 for
    /// a chapter the book does not have.
    pub(crate) fn chapter_chars(&self, chapter_index: usize) -> Result<usize> {
        if chapter_index >= self.chapters.len() {
            return Ok(0);
        }
        if let Some(&chars) = self.lengths().get(&chapter_index) {
            return Ok(chars);
        }
        // 数える間は鍵を持たない（パニックで毒にしない）。
        #[cfg(test)]
        CHAPTERS_COUNTED.with(|c| c.set(c.get() + 1));
        // 読めなかった章は 0 字にせず、覚えもしない。
        let text = guard(|| {
            let Some(handle) = self.chapter(chapter_index) else {
                return Ok(String::new());
            };
            try_chapter_plain_text(&handle.shared_xhtml()?, handle.href())
        })
        .map_err(|error| error.in_chapter(chapter_index))?;
        let chars = text.chars().count();
        self.lengths().insert(chapter_index, chars);
        Ok(chars)
    }

    /// ほかの所で章の本文を読んだ時に、字数を覚える。
    pub(crate) fn note_chapter_chars(&self, chapter_index: usize, chars: usize) {
        self.lengths().insert(chapter_index, chars);
    }

    /// [`Book::chapter_chars`] と同じ。ただし、読み直しても読めない章は 0 字とし、`unread` に
    /// 足す。読み直せば読めるかもしれない失敗はエラー。
    pub(crate) fn chapter_chars_or_note(
        &self,
        chapter_index: usize,
        unread: &mut Vec<UnreadChapter>,
    ) -> Result<usize> {
        match self.chapter_chars(chapter_index) {
            Err(error) if !is_retryable_read(&error) => {
                unread.push(UnreadChapter::new(chapter_index, error));
                Ok(0)
            }
            counted => counted,
        }
    }

    /// The position at a fraction of the book's characters, for a progress
    /// bar that the reader drags: the reverse of
    /// [`ReadingProgress::book_fraction`](crate::reading::ReadingProgress::book_fraction)
    /// from [`Book::reading_progress`].
    ///
    /// A fraction of 0 or less, or NaN, gives the start of the book, and 1 or
    /// more gives its end. Where one chapter ends and the next begins, the
    /// fraction is the same for both, and the start of the later one is given:
    /// the position after the last character of a chapter does not come back.
    /// Chapters without text are passed over.
    ///
    /// The first call, like the first call of
    /// [`Book::reading_progress`], reads every
    /// chapter to count its characters; the counts are then remembered. When
    /// the text of a chapter is edited, make the book again: an edit that
    /// keeps the length in place is not noticed.
    ///
    /// `non_linear` says how `linear="no"` chapters are counted: this is the
    /// reverse of
    /// [`Book::reading_progress`] with
    /// the same `non_linear`. A position in a chapter that is not counted
    /// comes back as the start of the next one that is. Pass the value of
    /// [`LayoutSettings::non_linear`](crate::LayoutSettings::non_linear) when
    /// the book is also laid out.
    ///
    /// # Errors
    ///
    /// When reading a chapter that has to be counted fails in a way that may
    /// succeed if tried again ([`ErrorKind::Io`]);
    /// [`Error::chapter_index`](crate::Error::chapter_index) says which. A
    /// chapter that is broken counts as empty and is listed in
    /// [`FractionPosition::unread`].
    pub fn position_at_fraction(
        &self,
        fraction: f32,
        non_linear: NonLinear,
    ) -> Result<FractionPosition> {
        self.position_at_fraction_inner(fraction, non_linear, None)
    }

    /// [`Book::position_at_fraction`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::position_at_fraction`], and
    /// [`ErrorKind::Cancelled`].
    pub fn position_at_fraction_with(
        &self,
        fraction: f32,
        non_linear: NonLinear,
        cancel: &CancelToken,
    ) -> Result<FractionPosition> {
        self.position_at_fraction_inner(fraction, non_linear, Some(cancel))
    }

    fn position_at_fraction_inner(
        &self,
        fraction: f32,
        non_linear: NonLinear,
        cancel: Option<&CancelToken>,
    ) -> Result<FractionPosition> {
        guard(|| {
            let flow = || {
                self.chapters
                    .iter()
                    .enumerate()
                    .filter(|(_, chapter)| non_linear.includes_linear(chapter.linear))
            };
            // 鍵は 1 度だけ取って読む。まだ数えていない章があるときだけ、外して数える。
            stop_if_cancelled(cancel)?;
            let mut unread = Vec::new();
            let mut lengths = self.lengths();
            for (i, _) in flow() {
                if !lengths.contains_key(&i) {
                    drop(lengths);
                    stop_if_cancelled(cancel)?;
                    self.chapter_chars_or_note(i, &mut unread)?;
                    lengths = self.lengths();
                }
            }
            let len = |i| lengths.get(&i).copied().unwrap_or(0);
            let total: usize = flow().map(|(i, _)| len(i)).sum();
            let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
            let start = at(flow().next().map_or(0, |(i, _)| i), 0);
            let found = |position| Ok(FractionPosition { position, unread });
            if fraction.is_nan() || fraction <= 0.0 {
                return found(start);
            }
            // `f32` の割合を `f64` で掛けて、長い本でも近い字に戻す。
            let mut left = (f64::from(fraction.min(1.0)) * total as f64).round() as usize;
            let mut end = start;
            for (i, _) in flow() {
                let len = len(i);
                if left < len {
                    return found(at(i, left));
                }
                left -= len;
                end = at(i, len);
            }
            found(end)
        })
    }

    /// Facts about one source image, for zoom display from the
    /// original bytes (see [`Book::image`]).
    ///
    /// Not a `Result`: it only looks up a picture the book already holds; a
    /// size that cannot be read is `None`.
    pub fn image_info(&self, href: &str) -> Option<ImageInfo> {
        crate::book::guarded_default(|| {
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

    /// Facts about every image in the book, sorted by path. For where the
    /// chapters show images, see [`Book::chapter_images`].
    ///
    /// Not a `Result`: it only looks up a picture the book already holds.
    pub fn image_infos(&self) -> Vec<ImageInfo> {
        crate::book::guarded_default(|| {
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
    ///
    /// Not a `Result`: it only looks up a picture the book already holds.
    pub fn cover_bytes(&self) -> Option<Arc<[u8]>> {
        self.cover
            .as_ref()
            .and_then(|cover| self.images.get(&cover.href))
            .cloned()
    }

    /// The encoded bytes of the image stored under `href` (an archive
    /// path such as `OEBPS/img/a.png`). Cloning is cheap: the bytes are
    /// shared with the book.
    ///
    /// Not a `Result`: it only looks up a picture the book already holds.
    pub fn image(&self, href: &str) -> Option<Arc<[u8]>> {
        if crate::data_url::is_name(href) {
            if let Some(bytes) = self.data_images.get(href) {
                return Some(bytes);
            }
        }
        self.images.get(href).cloned()
    }

    /// `<img>` の行き先のうち、本の画像として読む名前。`data-src` が本の画像を指せばそれ、
    /// `data:` の URL ならそれに付けた名前。どちらでもなければ `None`（書かれた行き先のまま）。
    pub(crate) fn shown_image(
        &self,
        src: &str,
        outside: bool,
        deferred: Option<&str>,
    ) -> Option<String> {
        if let Some(name) = deferred.filter(|name| self.images.contains_key(*name)) {
            return Some(name.to_string());
        }
        (outside && is_data_url(src)).then(|| self.data_images.add(src))
    }

    /// Title of the book.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The chapters in reading order.
    pub fn chapters(
        &self,
    ) -> impl ExactSizeIterator<Item = Chapter<'_>> + DoubleEndedIterator + Clone {
        (0..self.chapters.len()).map(|index| Chapter { book: self, index })
    }

    /// The chapter at `index` in the reading order, `None` past the last one.
    pub fn chapter(&self, index: usize) -> Option<Chapter<'_>> {
        (index < self.chapters.len()).then_some(Chapter { book: self, index })
    }

    /// Whether the two books hold the same content in memory, as a book and
    /// its clones do. A change of language by [`Book::with_language`] does not
    /// count. `false` does not mean the contents differ: the same file opened
    /// twice gives two books that do not share. Use it to check that what was
    /// taken from one value, such as a chapter number, holds for another.
    pub fn shares_content_with(&self, other: &Book) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// How the book is set. Vertical when CSS declares a vertical
    /// `writing-mode`, or the OPF (or WebPub manifest) declares
    /// right-to-left progression and the book's language is not one written
    /// right to left. [`Book::with_language`] does not change it.
    ///
    /// In an EPUB, a `<style>` or `<link>` inside the `body` of a chapter
    /// styles that chapter only: it does not decide how the book is set, and
    /// a font it declares is loaded only when the manifest lists the sheet
    /// that declares it. A `<base>` inside the `body` does not move what the
    /// `head` links to.
    pub fn writing_mode(&self) -> WritingMode {
        if self.vertical {
            WritingMode::Vertical
        } else {
            WritingMode::Horizontal
        }
    }

    /// Declared page progression (`page-progression-direction`,
    /// ComicInfo `Manga=RightToLeft`, or Rtl for Aozora text).
    /// Separate from [`Book::writing_mode`]: a horizontal book can still be
    /// right-bound, and hosts need this for page-turn keys,
    /// spread pairing and progress bars.
    pub fn page_progression(&self) -> PageProgressionDirection {
        self.page_progression
    }

    /// The place that a chapter path and the `id` of an element in that
    /// chapter name, such as [`GuideEntry::href`] with
    /// [`GuideEntry::fragment`].
    ///
    /// `None` when `href` names no chapter. Without a `fragment`, the place is
    /// the start of the chapter and nothing is read. It is the start of the
    /// chapter too when the chapter has no element with that `id`, or is broken.
    ///
    /// Only the named chapter is read, once for each book.
    ///
    /// # Errors
    ///
    /// When reading the chapter fails in a way that may succeed if tried again
    /// ([`ErrorKind::Io`]). [`Error::chapter_index`] gives the chapter.
    pub fn position_for_href(
        &self,
        href: &str,
        fragment: Option<&str>,
    ) -> crate::Result<Option<AnchoredPosition>> {
        guard(|| {
            let Some(chapter) = self.anchors.chapter(self, href) else {
                return Ok(None);
            };
            self.place(chapter, fragment).map(Some)
        })
    }

    /// Where an entry of the contents, the landmarks or the page list leads.
    ///
    /// `None` when the entry names no chapter. The start of the chapter stands
    /// in as in [`Book::position_for_href`].
    ///
    /// # Errors
    ///
    /// As [`Book::position_for_href`].
    pub fn toc_position(&self, entry: &TocEntry) -> crate::Result<Option<AnchoredPosition>> {
        let Some(chapter) = entry.chapter_index.filter(|&c| c < self.chapters.len()) else {
            return Ok(None);
        };
        match entry.at {
            Some(at) => Ok(Some(AnchoredPosition {
                position: BookPosition::new(chapter, at),
                anchor: crate::AnchorMatch::Matched,
            })),
            None => guard(|| self.place(chapter, entry.fragment.as_deref()).map(Some)),
        }
    }

    /// Makes ready what [`Book::link_action`] needs: the list of the notes of
    /// the book and the places its links can lead to. It reads every chapter,
    /// so call it away from the thread that draws the screen. `cancel` is
    /// looked at between chapters. Once the list is kept, this returns without
    /// reading anything.
    ///
    /// The result tells which chapters could not be read and whether the list
    /// of notes is cut short.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Cancelled`] once `cancel` is cancelled, and when reading a
    /// chapter fails in a way that may succeed if tried again
    /// ([`ErrorKind::Io`]). Nothing is kept then. A failure to make the list
    /// that would happen again is kept, and later calls return it.
    pub fn prepare_links(
        &self,
        cancel: &crate::CancelToken,
    ) -> crate::Result<crate::notes::PreparedLinks> {
        crate::notes::prepare_links(self, cancel)
    }

    /// Where a link of a laid out page leads inside the book.
    ///
    /// `None` for an external link. The start of the chapter stands in as in
    /// [`Book::position_for_href`].
    ///
    /// # Errors
    ///
    /// As [`Book::position_for_href`].
    pub fn link_position(&self, target: &LinkTarget) -> crate::Result<Option<AnchoredPosition>> {
        match target {
            LinkTarget::Internal {
                href,
                chapter_index,
            } if *chapter_index < self.chapters.len() => {
                let fragment = href.split_once('#').map(|(_, fragment)| fragment);
                guard(|| self.place(*chapter_index, fragment).map(Some))
            }
            _ => Ok(None),
        }
    }

    /// What to do when a link is followed: show a note, jump to a place or
    /// leave the book.
    ///
    /// Only a link with a `#` part is told apart as a note; a link to a whole
    /// chapter jumps. The notes are those that
    /// [`Book::footnote_for_href`] finds, except
    /// that a broken chapter counts as one without notes, so that the notes of
    /// the other chapters are still shown.
    ///
    /// The first call for a link with a `#` part reads every chapter, so do not
    /// make it on the thread that draws the screen;
    /// [`Book::prepare_links`] does that reading ahead of time and can be
    /// stopped. The book keeps the list of notes until
    /// [`Book::release_memory`], and later calls read only the chapter the link
    /// leads to.
    ///
    /// # Errors
    ///
    /// When a chapter it needs fails in a way that may succeed if tried again
    /// ([`ErrorKind::Io`]).
    pub fn link_action<'a>(&self, target: &'a LinkTarget) -> crate::Result<LinkAction<'a>> {
        let href = match target {
            LinkTarget::External { href } => return Ok(LinkAction::External(href)),
            LinkTarget::Internal { href, .. } => href,
        };
        if href.contains('#') {
            match crate::notes::note_for_link(self, href) {
                Ok(Some(note)) => return Ok(LinkAction::Note(Box::new(note))),
                Err(error) if is_retryable_read(&error) || error.kind() == ErrorKind::Cancelled => {
                    return Err(error)
                }
                // 注を調べられない本でも、行き先へは進める。
                Ok(None) | Err(_) => {}
            }
        }
        Ok(self
            .link_position(target)?
            .map_or(LinkAction::Unknown, LinkAction::Jump))
    }

    pub(crate) fn place(
        &self,
        chapter: usize,
        fragment: Option<&str>,
    ) -> crate::Result<AnchoredPosition> {
        // 章の初めを指す行き先は、章を読まずに決まる。
        let anchors = match fragment.filter(|fragment| !fragment.is_empty()) {
            Some(_) => self.readable_anchors(chapter)?,
            None => None,
        };
        Ok(AnchoredPosition::in_chapter(
            chapter,
            anchors.as_deref(),
            fragment,
        ))
    }

    /// 章 `chapter` の `id` が指す字の位置。壊れた章と、無い `id` は `None`。
    #[cfg(test)]
    pub(crate) fn anchor_offset(
        &self,
        chapter: usize,
        fragment: &str,
    ) -> crate::Result<Option<CharOffset>> {
        let anchors = self.readable_anchors(chapter)?;
        Ok(anchors.and_then(|anchors| anchors.get(fragment).copied().map(CharOffset::new)))
    }

    /// 章 `chapter` の `id` の表。壊れた章は `None`。読み直せる失敗と取り消しは `Err`。
    pub(crate) fn readable_anchors(
        &self,
        chapter: usize,
    ) -> crate::Result<Option<crate::anchor_table::Anchors>> {
        match self.chapter_anchors(chapter) {
            Ok(anchors) => Ok(Some(anchors)),
            Err(error) if is_retryable_read(&error) || error.kind() == ErrorKind::Cancelled => {
                Err(error)
            }
            Err(_) => Ok(None),
        }
    }

    /// 章の `id` の表。章の番号は本の中の物を渡す。
    pub(crate) fn chapter_anchors(
        &self,
        chapter: usize,
    ) -> crate::Result<crate::anchor_table::Anchors> {
        self.anchors.anchors(chapter, || {
            let chapter = self
                .chapter(chapter)
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "chapter index out of range"))?;
            Ok((chapter.shared_xhtml()?, chapter.href()))
        })
    }

    /// Table of contents from the EPUB 3 nav document, falling back to
    /// the EPUB 2 NCX. Empty when the book declares neither.
    pub fn toc(&self) -> &[TocEntry] {
        &self.toc
    }

    /// Dublin Core metadata of the book, as the book says it.
    /// [`Book::with_language`] does not change it; [`Book::language`] is the
    /// language in effect.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// Cover image, when declared (`properties="cover-image"` or
    /// the EPUB 2 `<meta name="cover">`). Bytes are in
    /// the book's images under `cover.href` ([`Book::image`]), or via
    /// [`Book::cover_bytes`]. A declared image that the book does not
    /// hold is no cover, and is warned about.
    pub fn cover(&self) -> Option<&Cover> {
        self.cover.as_ref()
    }

    /// True when the book declares fixed layout
    /// (`rendition:layout` = `pre-paginated`, globally or on a
    /// spine item). This core typesets reflowable text only;
    /// fixed-layout page images reach the renderer as a display
    /// list via [`fixed_layout_spread_pages`](Book::fixed_layout_spread_pages).
    pub fn is_fixed_layout(&self) -> bool {
        self.fixed_layout
    }

    /// EPUB 3 nav landmarks (`epub:type="landmarks"`), separate
    /// from the table of contents.
    pub fn landmarks(&self) -> &[TocEntry] {
        &self.landmarks
    }

    /// EPUB 3 nav page list (`epub:type="page-list"`): print
    /// page-break targets in order.
    pub fn page_list(&self) -> &[TocEntry] {
        &self.page_list
    }

    /// EPUB 2 `<guide>` references.
    pub fn guide(&self) -> &[GuideEntry] {
        &self.guide
    }

    /// Rendition properties (`rendition:layout/orientation/spread/flow`,
    /// viewport) as declared. A book made by [`BookBuilder`] declares no
    /// spread.
    pub fn rendition(&self) -> &Rendition {
        &self.rendition
    }

    /// Media overlays (SMIL synchronisation), parsed for the
    /// host application to play; this core does not play audio.
    pub fn media_overlays(&self) -> &[MediaOverlay] {
        &self.media_overlays
    }

    /// CFI step that addresses the `spine` element inside the package
    /// document (normally 6: metadata, manifest, spine). Zero means the
    /// usual 6.
    pub fn spine_cfi_step(&self) -> usize {
        self.spine_cfi_step
    }

    /// Fixed-layout (pre-paginated) pages in spine order: page
    /// dimensions and the page image, for hosts that display
    /// fixed-layout books as images. Empty for reflowable books.
    /// This core does not typeset these pages; their images are
    /// placed into a display list by
    /// [`fixed_layout_spread_page`](Book::fixed_layout_spread_page) (pages without a
    /// decodable image become empty pages there).
    pub fn fixed_layout_pages(&self) -> &[FixedLayoutPage] {
        &self.fixed_layout_pages
    }

    /// Index into [`Book::fixed_layout_pages`] of the page that shows the
    /// chapter of `position`. `None` when no page does, as for a book without
    /// fixed-layout pages.
    ///
    /// Only the chapter of `position` is looked at, not its offset. A page
    /// that is not a chapter (a page of a comic archive, say) is never the
    /// answer.
    pub fn fixed_layout_page_at(&self, position: crate::BookPosition) -> Option<usize> {
        self.fixed_pages()
            .iter()
            .position(|page| page.chapter_index == Some(position.chapter_index))
    }

    /// All renditions declared in container.xml (multiple
    /// renditions). The opened rendition is
    /// `renditions[selected_rendition]`; a single-rendition book
    /// has one entry.
    pub fn renditions(&self) -> &[PublicationRendition] {
        &self.renditions
    }

    /// Index into `renditions` of the rendition that was opened.
    pub fn selected_rendition(&self) -> usize {
        self.selected_rendition
    }

    /// Manifest `properties` values declared anywhere in the
    /// package (`nav`, `cover-image`, `scripted`, `mathml`,
    /// `svg`, `remote-resources`, `media-overlay` targets...),
    /// sorted and deduplicated. Hosts use this to warn about
    /// scripted or remote-resource books; this core never runs
    /// scripts or fetches remote resources, and scripted
    /// chapters still typeset their static text.
    pub fn content_features(&self) -> &[String] {
        &self.content_features
    }

    /// The language of the book: the one given to [`Book::with_language`],
    /// or else `language` of [`Book::metadata`]. `None` after
    /// [`Book::without_language`].
    pub fn language(&self) -> Option<&str> {
        match &self.language_override {
            Some(language) => language.as_deref(),
            None => self.metadata.language.as_deref(),
        }
    }

    /// The same book in the language `language`, which stands for both
    /// `language` and `languages` of [`Book::metadata`]: the forms of Han
    /// characters, hyphenation, the body font of a Latin book, the language
    /// of speech and the key of saved pages follow it. This book is not
    /// changed. Call it before making a session, since a session keeps the
    /// book it was made with.
    ///
    /// ```
    /// use hayate_kumihan::BookBuilder;
    ///
    /// let book = BookBuilder::new().language("ja").build()?;
    /// let korean = book.with_language("ko");
    /// assert_eq!(korean.language(), Some("ko"));
    /// assert_eq!(book.language(), Some("ja"));
    /// # Ok::<(), hayate_kumihan::Error>(())
    /// ```
    pub fn with_language(&self, language: impl Into<String>) -> Book {
        let language: String = language.into();
        let mut book = self.clone();
        book.language_override = Some(Some(language.into()));
        book
    }

    /// The same book treated as one that names no language, as
    /// [`Book::with_language`] does for another language.
    pub fn without_language(&self) -> Book {
        let mut book = self.clone();
        book.language_override = Some(None);
        book
    }

    /// 本の言語の札。[`Book::with_language`] で言った言語があれば、それだけ。
    fn language_tags(&self) -> impl Iterator<Item = &str> {
        let (given, said) = match &self.language_override {
            Some(language) => (language.as_deref(), None),
            None => (self.metadata.language.as_deref(), Some(&self.metadata)),
        };
        given.into_iter().chain(
            said.into_iter()
                .flat_map(|metadata| metadata.languages.iter().take(MAX_LANGUAGES_READ))
                .map(String::as_str),
        )
    }

    /// The form of Han characters the book's language asks for: the first of
    /// the language tags of the book that decides one. One place reads the
    /// book's language, so layout and the cache key agree. A book may list far
    /// more languages than [`MAX_LANGUAGES_READ`] (a KFX book adds every one it
    /// finds); reading is bounded because it is repeated for every chapter laid
    /// out.
    pub(crate) fn han_form(&self) -> Option<crate::font_order::HanForm> {
        self.language_tags()
            .find_map(crate::font_order::HanForm::of_language)
    }

    /// 本の言語が決める、語を分ける辞書の選び方。漢字の地域を決める言語を持つ本は
    /// （[`Book::han_form`] と同じく）日本語などの本とし、ほかは言語を示す最初の札を使う。
    pub(crate) fn word_lang(&self) -> Option<crate::layout::hyphenate::WordLang> {
        if self.han_form().is_some() {
            return Some(crate::layout::hyphenate::WordLang::CJK);
        }
        self.language_tags()
            .find_map(crate::layout::hyphenate::WordLang::of_tag)
    }

    /// What the book's language says about whether the book is a Latin book
    /// (a language other than Japanese, Korean and Chinese): `Some(false)` when it
    /// decides a form of Han characters,
    /// `Some(true)` when it names another language, `None` when it says nothing.
    /// Reads the same tags as [`Book::han_form`].
    pub(crate) fn latin_by_language(&self) -> Option<bool> {
        if self.han_form().is_some() {
            return Some(false);
        }
        self.language_tags()
            .any(crate::font_order::HanForm::names_other_language)
            .then_some(true)
    }

    /// テストが、開いた本の形に画像を足す。
    #[cfg(test)]
    pub(crate) fn insert_image(&mut self, href: impl Into<String>, bytes: impl Into<Arc<[u8]>>) {
        self.images.insert(href.into(), bytes.into());
    }

    /// The archive paths of the book's images, sorted.
    ///
    /// Not a `Result`: it only looks up a picture the book already holds.
    pub fn image_hrefs(&self) -> impl Iterator<Item = &str> {
        let mut hrefs: Vec<&str> = self.images.keys().map(String::as_str).collect();
        hrefs.sort_unstable();
        hrefs.into_iter()
    }
}

/// 読み直せば読めるかもしれない失敗か。この種類だけを名前で並べ、呼び出し全体の失敗にして、結果にも
/// キャッシュにも残さない。ほかの失敗は中身が原因で読み直しても同じなので、読めた分で組んで知らせる。
pub(crate) fn is_retryable_read(error: &Error) -> bool {
    matches!(error.kind(), ErrorKind::Io)
}

/// 章の本文のほかの読み取り（画像・字体・リンク先）で起きた失敗の控え。組版は途中で返れないので
/// ここに控え、組み終わりに呼んだ側が見る。
#[derive(Debug, Default)]
pub(crate) struct ReadNotes {
    /// 読み直せば読めるかもしれない失敗の最初の 1 件。あれば呼び出し全体を失敗にする。
    pub(crate) retry: Option<Error>,
    /// 中身が原因で読めない物があった。無い物として組み、知らせる。
    pub(crate) broken: bool,
    /// 重ねた背景の層が上限を超える箱を描いた。
    pub(crate) background_layers_left_out: bool,
    /// 中身はあるのに画像にできなかったか、一部を描かないものの名前。
    pub(crate) unreadable_images: std::collections::BTreeSet<(ImageProblem, String)>,
    /// 字の位置が本文と合わず、載せなかったページの章。
    pub(crate) unmatched_text: std::collections::BTreeSet<usize>,
}

/// 画像の何を描かないか。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ImageProblem {
    /// 画像にできない。
    Unreadable,
    /// SVG が上限を超えるので、描かない。
    OverLimit,
    /// SVG の字が上限を超えるので、字を描かない。
    TextLeftOut,
    /// SVG の字に使う字体の写しが上限を超えるので、使わない面がある。
    FacesLeftOut,
}

/// 1 回の組版で控える、画像にできなかったものの数の上限。
const MAX_UNREADABLE_IMAGES: usize = 16;

impl ReadNotes {
    /// 読めた値を返す。読めなければ控えて、無いときの値（`T::default`）を返す。
    pub(crate) fn take<T: Default>(&mut self, read: Result<T>) -> T {
        read.unwrap_or_else(|error| {
            if !is_retryable_read(&error) {
                self.broken = true;
            } else if self.retry.is_none() {
                self.retry = Some(error);
            }
            T::default()
        })
    }

    /// 画像にできなかったものの名前を控える。
    pub(crate) fn unreadable_image(&mut self, name: &str) {
        self.note_image(ImageProblem::Unreadable, name.to_string());
    }

    fn note_image(&mut self, problem: ImageProblem, name: String) {
        if self.unreadable_images.len() < MAX_UNREADABLE_IMAGES {
            self.unreadable_images
                .insert((problem, warning_text(&name)));
        }
    }

    /// `name` の画像を作った結果に、描かない物があれば控える。
    pub(crate) fn image(
        &mut self,
        made: &std::result::Result<crate::display::ImageHandle, crate::layout::Refused>,
        name: &str,
    ) {
        match made {
            Err(crate::layout::Refused::Unreadable) => self.unreadable_image(name),
            Err(crate::layout::Refused::OverLimit) => {
                self.note_image(ImageProblem::OverLimit, name.to_string());
            }
            Ok(image) => {
                if image.lacks_an_image() {
                    self.unreadable_inside(name, image);
                }
                if image.text_left_out() {
                    self.note_image(ImageProblem::TextLeftOut, name.to_string());
                }
                // 章に 1 回だけ知らせるので、絵の名前は控えない。
                if image.faces_left_out() {
                    self.note_image(ImageProblem::FacesLeftOut, String::new());
                }
            }
        }
    }

    /// `svg` の名前の SVG に描けない中の画像があることを控える。
    fn unreadable_inside(&mut self, svg: &str, image: &crate::display::ImageHandle) {
        let names = image.refused_names();
        if names.is_empty() {
            self.unreadable_image(&format!("an image inside {svg}"));
        } else {
            let names = names.join(", ");
            self.unreadable_image(&format!("an image inside {svg} ({names})"));
        }
    }

    /// 別の控えを合わせる。
    pub(crate) fn merge(&mut self, other: Self) {
        self.broken |= other.broken;
        for (problem, name) in other.unreadable_images {
            self.note_image(problem, name);
        }
        self.unmatched_text.extend(other.unmatched_text);
        if self.retry.is_none() {
            self.retry = other.retry;
        }
    }
}

/// テストで、章の読み取りに失敗させる口。並列に組むスレッドからも見えるように、章の `href` で
/// 全体に 1 つの表を引く。並んで走るほかのテストの本を読めなくしないように、仕込めるのはファイル名が
/// `fault-` で始まる `href` だけで、テストごとに違う名前にする。ふつうの見本の本には `fault-` を使わない。
#[cfg(test)]
pub(crate) mod read_fault {
    use super::ErrorKind;
    use std::sync::{Mutex, PoisonError};

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Part {
        Xhtml,
        Css,
        Image,
        Font,
    }

    /// (`href`, 読む物, 失敗の種類, 失敗する前に成功させる回数)。
    static FAULTS: Mutex<Vec<(String, Part, ErrorKind, usize)>> = Mutex::new(Vec::new());

    /// 手放すまで、`href` の章の読み取りを失敗させる。
    pub(crate) struct Armed(String);

    impl Drop for Armed {
        fn drop(&mut self) {
            let mut faults = FAULTS.lock().unwrap_or_else(PoisonError::into_inner);
            faults.retain(|(href, ..)| *href != self.0);
        }
    }

    pub(crate) fn arm(href: &str, part: Part, kind: ErrorKind) -> Armed {
        arm_after(href, part, kind, 0)
    }

    /// [`arm`] と同じ。ただし、初めの `successes` 回は読める。
    pub(crate) fn arm_after(href: &str, part: Part, kind: ErrorKind, successes: usize) -> Armed {
        assert!(
            href.rsplit('/')
                .next()
                .unwrap_or(href)
                .starts_with("fault-"),
            "失敗を仕込む href のファイル名は fault- で始める: {href}"
        );
        let mut faults = FAULTS.lock().unwrap_or_else(PoisonError::into_inner);
        faults.push((href.to_string(), part, kind, successes));
        Armed(href.to_string())
    }

    pub(super) fn check(href: &str, part: Part) -> crate::Result<()> {
        let mut faults = FAULTS.lock().unwrap_or_else(PoisonError::into_inner);
        match faults.iter_mut().find(|(h, p, ..)| h == href && *p == part) {
            Some((.., successes)) if *successes > 0 => {
                *successes -= 1;
                Ok(())
            }
            Some(&mut (_, _, kind, _)) => Err(crate::Error::new(kind, "injected read failure")),
            None => Ok(()),
        }
    }
}

/// 本の読み取り口。組版・描画の準備・鍵の計算は、本の欄でなくここを通して読む。
/// 本を遅れて読むようになっても、読む側を直さなくて済むようにする。
///
/// `Err` は、読めなかったことを表す。中身に原因があるもの（`ErrorKind::Corrupt` など）は毎回同じに返し、
/// 読み直せば読めるかもしれないもの（`Io`）と分ける。今は全部読んでから開くので `Err` は返さない。
impl Book {
    pub(crate) fn chapter_len(&self) -> usize {
        self.chapters.len()
    }

    /// 本全体の CSS。
    pub(crate) fn book_css(&self) -> &str {
        &self.css
    }

    pub(crate) fn css_files(&self) -> &[(String, String)] {
        &self.css_files
    }

    /// `Ok(None)` は、その名前の字体が無いこと。画像（`Arc<[u8]>`）と型が違うのは、字体のデータベースが
    /// この `Arc<Vec<u8>>` を写さずに共有するため。
    pub(crate) fn font_bytes(&self, href: &str) -> Result<Option<Arc<Vec<u8>>>> {
        #[cfg(test)]
        read_fault::check(href, read_fault::Part::Font)?;
        Ok(self.fonts.get(href).cloned())
    }

    /// 字体の名前。順は決まっていない。
    pub(crate) fn font_hrefs(&self) -> impl Iterator<Item = &str> {
        self.fonts.keys().map(String::as_str)
    }

    /// `Ok(None)` は画像が無いこと、`Err` は読めなかったこと。
    pub(crate) fn image_bytes(&self, href: &str) -> Result<Option<Arc<[u8]>>> {
        #[cfg(test)]
        read_fault::check(href, read_fault::Part::Image)?;
        Ok(self.image(href))
    }

    /// 画像の名前。順は決まっていない（並べた名前は公開の [`Book::image_hrefs`]）。
    pub(crate) fn image_names(&self) -> impl Iterator<Item = &str> {
        self.images.keys().map(String::as_str)
    }

    pub(crate) fn is_vertical(&self) -> bool {
        self.vertical
    }

    pub(crate) fn fixed_pages(&self) -> &[FixedLayoutPage] {
        &self.fixed_layout_pages
    }
}

/// One document of the reading order (a spine item) of a [`Book`]: an XHTML
/// page the layout turns into pages. Get one with [`Book::chapter`] or
/// [`Book::chapters`]. It borrows the book and is cheap to copy.
///
/// The text is XHTML whatever the source format was: other formats are
/// converted into it when the book is opened, so layout, search and CFI
/// work the same for all of them.
///
/// A [`BookSession`](crate::BookSession) takes the chapter's
/// [`index`](Self::index), because the chapter borrows the session's book.
/// To read a chapter on another thread, send a clone of the [`Book`] and the
/// index.
///
/// ```
/// use hayate_kumihan::BookBuilder;
///
/// let book = BookBuilder::new()
///     .chapter_html("1.xhtml", "<html><body><p>朝</p></body></html>")
///     .chapter_html("2.xhtml", "<html><body><p>夕</p></body></html>")
///     .build()?;
/// let mut text = String::new();
/// for chapter in book.chapters() {
///     text.push_str(&chapter.plain_text()?);
/// }
/// assert_eq!(text, "朝夕");
/// # Ok::<(), hayate_kumihan::Error>(())
/// ```
///
/// The methods that only return what the book declares about the chapter (its
/// address, place in the reading order and title) do not return a [`Result`];
/// those that read its content do.
#[derive(Clone, Copy)]
pub struct Chapter<'a> {
    pub(crate) book: &'a Book,
    pub(crate) index: usize,
}

impl std::fmt::Debug for Chapter<'_> {
    /// Leaves the contents out.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chapter")
            .field("index", &self.index)
            .field("href", &self.href())
            .finish_non_exhaustive()
    }
}

impl<'a> Chapter<'a> {
    pub(crate) fn part(self) -> &'a ChapterPart {
        // `Chapter` は本にある番号からだけ作る。
        &self.book.chapters[self.index]
    }

    /// The number of the chapter in the reading order, counted from 0.
    pub fn index(self) -> usize {
        self.index
    }

    /// Archive path of the document, the key other items refer to.
    pub fn href(self) -> &'a str {
        &self.part().href
    }

    /// The `linear` attribute of the spine. Chapters that are not linear
    /// (notes, answers, ...) are left out of the main reading flow
    /// ([`crate::BookSession::layout`]) unless [`NonLinear::InFlow`] puts
    /// them back, and stay reachable by index for links and
    /// [`crate::BookSession::layout_chapter`].
    pub fn linear(self) -> bool {
        self.part().linear
    }

    /// Whether the chapter is in the reading flow under `non_linear`.
    pub fn in_flow(self, non_linear: NonLinear) -> bool {
        non_linear.includes_linear(self.part().linear)
    }

    /// Zero-based position in the spine once `itemref`s that name no
    /// manifest item are left out (Hayate Reader numbers the spine the
    /// same way). For a book with no such `itemref`, this is the position
    /// in the OPF `<spine>`. It differs from [`Chapter::index`] when the
    /// spine also holds items that are not chapters (raster images, ...).
    /// The spine step of an EPUB CFI is built from this value.
    pub fn spine_index(self) -> usize {
        self.part().spine_index
    }

    /// Manifest id referenced by the spine `itemref`.
    pub fn idref(self) -> Option<&'a str> {
        self.part().idref.as_deref()
    }

    /// `id` of the spine `itemref` itself, used as the CFI ID assertion when
    /// present.
    pub fn itemref_id(self) -> Option<&'a str> {
        self.part().itemref_id.as_deref()
    }

    /// `epub:type` values declared in the chapter (each once, in document
    /// order): `chapter`, `footnote`, `cover`, `toc`, ... Empty when none
    /// are declared.
    pub fn semantic_types(
        self,
    ) -> impl ExactSizeIterator<Item = &'a str> + DoubleEndedIterator + Clone {
        self.part().semantic_types.iter().map(String::as_str)
    }

    /// The label of the first entry of the table of contents that leads to
    /// this chapter, `None` when no entry does. Entries that lead into the
    /// middle of the chapter count too, and nested entries are taken in the
    /// order of the list.
    pub fn title(self) -> Option<&'a str> {
        let entry = *self.book.title_entries().get(self.index)?;
        let entry = self.book.toc.get(usize::try_from(entry).ok()?)?;
        Some(entry.label.as_str())
    }

    /// The XHTML text of the chapter, shared with the book: the result does
    /// not borrow the book, and calls do not copy the text. It is read as a
    /// `&str`.
    ///
    /// A picture that the book puts directly in its reading order (an image
    /// item in an EPUB spine or in a Web Publication) is a chapter too. It has
    /// no document in the book, so this is one the library wrote to show the
    /// picture.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn xhtml(self) -> Result<Arc<String>> {
        crate::book::guard(|| self.shared_xhtml())
    }

    /// The plain text of the chapter, for search and position anchoring.
    ///
    /// Character positions everywhere in this crate count the characters of
    /// this text. Its white space is what `white-space: normal` shows,
    /// whatever the CSS of the book or of the reader says: a run of spaces,
    /// tabs and line breaks that shows as a gap is one space, and one that
    /// shows as nothing (at the start or end of a line, or between two wide
    /// characters) is not in the text. Blocks and `<br>` are separated by one
    /// `\n`. Inside `pre`, `listing` and `textarea` elements the text is as
    /// written, with its line breaks and tabs; each line break, CR LF
    /// included, is one `\n`. Text that only CSS makes
    /// preformatted therefore copies with one space where the source had a
    /// line break.
    ///
    /// The book keeps the text of chapters read lately, up to a limit, so
    /// another call is often cheap. When the texts kept already fill that
    /// limit, each call for another chapter reads it again.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn plain_text(self) -> Result<Arc<str>> {
        crate::book::guard(|| {
            self.book
                .cached_text(self.index, Admit::IfRoom)?
                .ok_or_else(|| Error::invalid_input("the chapter does not exist"))
        })
    }

    /// 章が文書の初めから始まるか。
    pub(crate) fn starts_document(self) -> bool {
        !self.part().continued
    }

    /// 本文の大きさ（バイト）の見当。本文を読まずに得るので、仕事の割り振りにだけ使う。
    pub(crate) fn size_hint(self) -> usize {
        self.part().xhtml.len()
    }

    /// 章の本文を読む。クレートの中で本文を得る口はこれだけにする。本を借りずに共有で返すので、
    /// 本が本文を手放す形にしても、呼ぶ側は持っている間読める。
    pub(crate) fn shared_xhtml(self) -> Result<Arc<String>> {
        #[cfg(test)]
        read_fault::check(self.href(), read_fault::Part::Xhtml)?;
        if let Some(kind) = self.part().marks.unreadable {
            return Err(Error::new(kind, "the chapter of the book cannot be read"));
        }
        Ok(Arc::clone(&self.part().xhtml))
    }

    /// 章が自分で読むシートをつないだもの。`None` は本全体の CSS で組む。
    pub(crate) fn css(self) -> Result<Option<&'a Arc<CssText>>> {
        #[cfg(test)]
        read_fault::check(self.href(), read_fault::Part::Css)?;
        Ok(self
            .book
            .chapter_css
            .get(self.index)
            .and_then(Option::as_ref))
    }
}

/// Dublin Core metadata from the OPF package document.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct Metadata {
    /// `dc:creator` values in document order (all roles; the
    /// common case is authors only).
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub creators: Vec<String>,
    /// `dc:creator` entries with role (`opf:role` or a refining
    /// `role` meta, MARC relator codes such as `aut`/`ill`/`trl`)
    /// and sort name (`opf:file-as` / refining `file-as` meta).
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub creator_details: Vec<Creator>,
    /// First `dc:language` (e.g. `ja`), when present.
    pub language: Option<String>,
    /// First `dc:identifier` (often a URN/ISBN), when present.
    pub identifier: Option<String>,
    /// Publisher (`dc:publisher`).
    pub publisher: Option<String>,
    /// Description (`dc:description`).
    pub description: Option<String>,
    /// First `dc:date` as written (ISO 8601 in well-formed books). From a
    /// comic's ComicInfo, `Year`, `Month` and `Day` as `YYYY`, `YYYY-MM` or
    /// `YYYY-MM-DD`, as far as they are given and are a day of the calendar.
    pub date: Option<String>,
    /// `dc:subject` values in document order.
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub subjects: Vec<String>,
    /// `dc:contributor` values in document order.
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub contributors: Vec<String>,
    /// `dc:contributor` entries with role and sort name, like
    /// [`Metadata::creator_details`].
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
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
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub titles: Vec<String>,
    /// All `dc:language` values.
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub languages: Vec<String>,
    /// All `dc:identifier` values.
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub identifiers: Vec<String>,
    /// `dcterms:modified` (EPUB 3 last-modified timestamp).
    pub modified: Option<String>,
    /// The series: the `belongs-to-collection` name, or else calibre's
    /// `calibre:series` (of a comic, ComicInfo's `Series`).
    pub series: Option<String>,
    /// The place in the series, as written: `group-position`, or
    /// `calibre:series_index` with a `calibre:series`.
    pub series_index: Option<String>,
    /// Every other OPF `meta property` as (property, value)
    /// pairs, so nothing the package declares is silently
    /// dropped (rendition/media/schema/a11y values that have
    /// typed fields above are not repeated here).
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub meta_properties: Vec<(String, String)>,
}

/// How many entries of [`Metadata::languages`] are read to decide the form of Han characters.
pub(crate) const MAX_LANGUAGES_READ: usize = 16;

/// One `dc:creator` / `dc:contributor` entry with its role.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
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
pub(crate) fn normalize_role(role: &str) -> Option<String> {
    let role = role.trim().to_ascii_lowercase();
    if !role.is_empty() && role.len() <= 8 && role.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(role)
    } else {
        None
    }
}

/// Accessibility metadata from OPF `meta` properties.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct AccessibilityMetadata {
    /// `schema:accessMode` values (`textual`, `visual`,
    /// `auditory`, `tactile`).
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub access_modes: Vec<String>,
    /// `schema:accessModeSufficient` value sets, each a list of
    /// modes that together suffice (e.g. `["textual"]`).
    #[cfg_attr(
        feature = "serde",
        serde(deserialize_with = "crate::serde_shapes::sets_at_most")
    )]
    pub access_mode_sufficient: Vec<Vec<String>>,
    /// `schema:accessibilityFeature` values (`alternativeText`,
    /// `readingOrder`, `structuralNavigation`, ...).
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub features: Vec<String>,
    /// `schema:accessibilityHazard` values (`none`,
    /// `flashing`, ...).
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub hazards: Vec<String>,
    /// `schema:accessibilitySummary`.
    pub summary: Option<String>,
    /// `dcterms:conformsTo` conformance claims.
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>"
        )
    )]
    pub conforms_to: Vec<String>,
    /// `a11y:certifiedBy`.
    pub certified_by: Option<String>,
    /// `a11y:certifierCredential`.
    pub certifier_credential: Option<String>,
    /// `a11y:certifierReport`.
    pub certifier_report: Option<String>,
}

/// A declared cover image.
///
/// [`Book::cover`](crate::Book::cover) names the image; [`BookInfo::cover`](crate::BookInfo::cover)
/// also carries its bytes and size, so that a shelf of books can be drawn
/// without opening them.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Cover {
    pub(crate) href: String,
    pub(crate) media_type: String,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) bytes: Option<Arc<[u8]>>,
    /// The image is encrypted, so its bytes are no picture.
    pub(crate) encrypted: bool,
}

impl Cover {
    /// A cover that names an image of a book. It carries no bytes and no size.
    pub fn new(href: impl Into<String>, media_type: impl Into<String>) -> Self {
        Self {
            href: href.into(),
            media_type: media_type.into(),
            width: None,
            height: None,
            bytes: None,
            encrypted: false,
        }
    }

    /// Archive path of the image, the key for [`Book::image`]. From
    /// [`opf_info`](crate::opf_info), a path from the folder of the document.
    pub fn href(&self) -> &str {
        &self.href
    }

    /// Media type of the image.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// Width of the image in its own pixels, when the bytes were read and say it.
    pub fn width(&self) -> Option<u32> {
        self.width
    }

    /// Height of the image in its own pixels, when the bytes were read and say it.
    pub fn height(&self) -> Option<u32> {
        self.height
    }

    /// The encoded image, when it was read: present on the cover of a
    /// [`BookInfo`](crate::BookInfo) for an image within the cover limit
    /// (16 MiB) that is not encrypted. Cloning is cheap.
    pub fn bytes(&self) -> Option<&Arc<[u8]>> {
        self.bytes.as_ref()
    }
}

/// One table-of-contents entry, in document order.
///
/// With the `serde` feature, the position that [`TocItem::at`] points at is
/// not written: an entry read back has the chapter and the fragment only.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
    /// [`TocItem::at`] で指した字の位置。あれば `fragment` より先。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) at: Option<CharOffset>,
    /// `epub:type` on the nav link, when declared (landmarks
    /// carry values like `bodymatter`, `toc`, `cover`).
    pub epub_type: Option<String>,
}

/// Per-entry decompression cap: a crafted EPUB (zip bomb) must
/// not exhaust memory. Legitimate chapters/CSS are far below this.
pub(crate) const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_RESOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// Aggregate caps. Per-entry caps alone do not stop a book with
/// ten thousand 64 MiB images, or a spine repeating one 32 MiB
/// chapter ten thousand times (amplification). The whole book is
/// held in memory, so totals are bounded; values sit far above
/// legitimate books (including image-heavy manga EPUBs).
pub(crate) const MAX_ZIP_ENTRIES: usize = 10_000;
pub(crate) const MAX_MANIFEST_ITEMS: usize = 10_000;
pub(crate) const MAX_SPINE_ITEMS: usize = 5_000;
pub(crate) const MAX_CHAPTERS: usize = 5_000;
pub(crate) const MAX_TOTAL_CHAPTER_BYTES: usize = 256 * 1024 * 1024;
pub(crate) const MAX_TOTAL_CSS_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_TOTAL_FONT_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
/// 章ごとに持つ CSS（`<link>` と `<style>` をつないだもの）の合計と、章が読む CSS ファイルの
/// 合計の上限。章は最大 5000 あり、1 つの CSS（最大 16 MiB）を全章から読めるので、
/// 上限が無いと章の数 × 16 MiB を確保する。
pub(crate) const MAX_TOTAL_CHAPTER_CSS_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_TOC_ENTRIES: usize = 10_000;

/// 目次の類の段（[`TocEntry::level`]）の上限。これより深い項目は、この段に並べる。
pub(crate) const MAX_TOC_LEVEL: usize = 32;
pub(crate) const MAX_METADATA_VALUES: usize = 256;
pub(crate) const MAX_RENDITIONS: usize = 64;
pub(crate) const MAX_METADATA_VALUE_BYTES: usize = 64 * 1024;
cfg_zip! {

pub(crate) fn read_entry<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<String> {
    let buf = read_entry_vec(zip, name)?;
    String::from_utf8(buf).map_err(|_| not_text())
}

/// [`read_entry`] for an XML document of a package, in whichever encoding it
/// is written (see [`crate::text_decode::decode_xml_bytes`]).
pub(crate) fn read_xml_entry<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<String> {
    let buf = read_entry_vec(zip, name)?;
    crate::text_decode::decode_xml_bytes(buf).ok_or_else(not_text)
}

fn not_text() -> Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "stream did not contain valid UTF-8",
    )
    .into()
}

fn read_entry_vec<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<Vec<u8>> {
    let file = zip.by_name(name).map_err(Error::zip)?;
    // Reject on the declared size before spending decompression
    // CPU; the take() cap below still guards a lying header.
    if file.size() > MAX_ENTRY_BYTES {
        return Err(Error::limit_exceeded("entry size"));
    }
    // 小さい項目に大きいバッファを取らず、大きい項目を伸ばし直さないように、
    // 書かれた大きさを先に取る。大きさは偽れるので、先に取る量は抑える。
    let mut buf = Vec::with_capacity(file.size().min(1 << 20) as usize);
    crate::cancel::Stoppable(file)
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_ENTRY_BYTES {
        return Err(Error::limit_exceeded("entry size"));
    }
    Ok(buf)
}
}
cfg_zip! {

/// Why the entry `name` could not be read, when the most that is read of it is
/// `cap` bytes.
pub(crate) fn unread_kind<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    cap: u64,
) -> BookWarningKind {
    if zip.index_for_name(name).is_none() {
        BookWarningKind::ResourceMissing
    } else if zip.by_name(name).is_ok_and(|file| file.size() > cap) {
        BookWarningKind::LimitReached(crate::Limit::EntryBytes)
    } else {
        BookWarningKind::ResourceUnreadable
    }
}
}

cfg_zip! {

/// The entry `name`, in the shape [`Book`] keeps images in, or `None` if it cannot be read
/// or holds more than [`MAX_RESOURCE_BYTES`]. `holds` is the length of the archive.
/// What may still be reserved from the stated sizes is `reserve`.
pub(crate) fn read_resource_shared<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    holds: u64,
    reserve: &mut u64,
) -> Option<Arc<[u8]>> {
    let file = zip.by_name(name).ok()?;
    let size = file.size();
    if size > MAX_RESOURCE_BYTES {
        return None;
    }
    let mut source = crate::cancel::Stoppable(file).take(MAX_RESOURCE_BYTES + 1);
    // 書かれた大きさは偽れるので、書庫の長さから見て大きすぎる分と、先に取った合計が
    // `reserve` を超える分は、読んだだけ伸ばす。1 度でも読めた長さと違えば、後も先に取らない。
    if size <= holds.saturating_mul(2).max(1 << 16) && size <= *reserve {
        *reserve -= size;
        let read = read_sized(source, size as usize, MAX_RESOURCE_BYTES)?;
        if read.len() as u64 != size {
            *reserve = 0;
        }
        return Some(read);
    }
    let mut buf = Vec::new();
    source.read_to_end(&mut buf).ok()?;
    (buf.len() as u64 <= MAX_RESOURCE_BYTES).then(|| buf.into())
}

/// `source` の全部を、長さが `size` と分かっているものとして読む。そのとおりなら、確保は 1 回で
/// 写しを作らない。`size` が違っていたら読めた長さで返し、`cap` を超えれば `None`。
pub(crate) fn read_sized(mut source: impl Read, size: usize, cap: u64) -> Option<Arc<[u8]>> {
    let mut bytes: Arc<[u8]> = std::iter::repeat_n(0, size).collect();
    let buffer = Arc::get_mut(&mut bytes)?;
    let mut read = 0;
    while read < size {
        match source.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let mut rest = Vec::new();
    source.read_to_end(&mut rest).ok()?;
    if read == size && rest.is_empty() {
        return Some(bytes);
    }
    let mut all = bytes[..read].to_vec();
    all.append(&mut rest);
    (all.len() as u64 <= cap).then(|| all.into())
}
}

/// Resolve `href` relative to the directory of `base` inside the archive.
/// Resolve `href` relative to the archive path `base` (fragment stripped).
pub(crate) fn resolve_href(base: &str, href: &str) -> String {
    resolve(base, href)
}

pub(crate) fn resolve(base: &str, href: &str) -> String {
    let href = href.split('#').next().unwrap_or(href);
    let href = href.split('?').next().unwrap_or(href);
    let mut decoded = percent_decode(href);
    if decoded.contains('\\') {
        decoded = decoded.replace('\\', "/");
    }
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

/// `data:` の URL か。スキームは、大文字でも、途中にタブや改行があっても同じに読む。
pub(crate) fn is_data_url(url: &str) -> bool {
    url_scheme(url).is_some_and(|scheme| scheme == "data")
}

/// 本の外を指す URL か（`data:` を含む）。`a:b.png` のようなコロンを持つ画像の名前は、
/// 知っているスキームでなく `//` も続かないので、本の中の名前として扱う。
pub(crate) fn is_outside_url(url: &str) -> bool {
    let url = url.trim();
    if url.starts_with("//") {
        return true;
    }
    url_scheme(url).is_some_and(|scheme| {
        matches!(
            scheme.as_str(),
            "http"
                | "https"
                | "ftp"
                | "file"
                | "data"
                | "javascript"
                | "vbscript"
                | "blob"
                | "mailto"
                | "tel"
                | "about"
                | "cid"
        ) || url.split_once(':').is_some_and(|x| x.1.starts_with("//"))
    })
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

pub(crate) fn normalize_str(path: &str) -> String {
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
pub(crate) fn url_scheme(href: &str) -> Option<String> {
    // `:` までだけを読む。`data:` の URL は長いので、全体を写さない。
    let mut chars = href
        .trim_start_matches(|c: char| (c as u32) <= 0x20)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'));
    let first = chars.next().filter(char::is_ascii_alphabetic)?;
    // 本の中への相対の参照では文字列を作らないように、`:` があると分かってから写す。
    let rest = chars.clone();
    let length = chars
        .by_ref()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | ':'))
        .position(|c| c == ':')?;
    let mut scheme = String::with_capacity(length + 1);
    scheme.push(first.to_ascii_lowercase());
    scheme.extend(rest.take(length).map(|c| c.to_ascii_lowercase()));
    Some(scheme)
}

/// Schemes a link may carry out of the book. Everything else
/// (`javascript:`, `data:`, `file:`, `vbscript:`, `blob:`, ...)
/// is dropped so a crafted book cannot hand the host application
/// a dangerous URL to open.
pub(crate) fn scheme_allowed(scheme: &str) -> bool {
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

pub(crate) fn percent_decode(s: &str) -> String {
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
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}
cfg_xml! {

pub(crate) fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    let [value] = attrs(e, [name]);
    value
}

/// `names` の属性の値を、属性の並びを 1 回だけ読んで返す。同じ名前は、先の物が効く。
pub(crate) fn attrs<const N: usize>(
    e: &quick_xml::events::BytesStart<'_>,
    names: [&str; N],
) -> [Option<String>; N] {
    let mut values = [const { None }; N];
    // 重複の確かめは、属性ごとに前の属性の全部と比べる。先の物を使うので要らない。
    for a in e.attributes().with_checks(false).flatten() {
        if let Some(at) = names.iter().position(|name| a.key.as_ref() == *name) {
            if values[at].is_none() {
                values[at] = Some(a.value.into_owned());
            }
        }
    }
    values
}
}

/// (label, `href#fragment`, depth, `epub:type`) of a table-of-contents
/// entry before its target is resolved.
pub(crate) type RawTocEntry = (String, String, usize, Option<String>);

/// Resolve raw entries against the chapters' archive paths.
pub(crate) fn resolve_toc(
    mut raw: Vec<RawTocEntry>,
    base_path: &str,
    chapter_hrefs: &[&str],
) -> Vec<TocEntry> {
    raw.truncate(MAX_TOC_ENTRIES);
    // 項目ごとに章の列を探すと、章の多い本で「項目 × 章」になる。同じ名前の章は先の物を指す。
    let mut chapter_indices = HashMap::new();
    if !raw.is_empty() {
        chapter_indices.reserve(chapter_hrefs.len());
        for (index, href) in chapter_hrefs.iter().enumerate() {
            chapter_indices.entry(*href).or_insert(index);
        }
    }
    raw.into_iter()
        .map(|(label, href, level, epub_type)| {
            let (path_part, fragment) = match href.split_once('#') {
                Some((p, f)) => (p, Some(percent_decode(f))),
                None => (href.as_str(), None),
            };
            let resolved = match url_scheme(path_part) {
                // Allowed external schemes pass through raw;
                // dangerous ones (javascript:, file:, data:, ...)
                // are dropped to an empty href.
                Some(scheme) if scheme_allowed(&scheme) => path_part.to_string(),
                Some(_) => String::new(),
                None if path_part.is_empty() => base_path.to_string(),
                None => resolve(base_path, path_part),
            };
            let chapter_index = chapter_indices.get(resolved.as_str()).copied();
            TocEntry {
                label,
                href: resolved,
                fragment,
                level,
                chapter_index,
                at: None,
                epub_type,
            }
        })
        .collect()
}

/// Table-of-contents entries for a converter that builds its own
/// chapters (Aozora text): raw (label, `href#fragment`, depth, type)
/// tuples resolved against `chapters`.
/// What following a link does. See [`Book::link_action`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum LinkAction<'a> {
    /// The link leads to a note, to be shown where the reader is.
    Note(Box<crate::notes::Footnote>),
    /// The link leads to another place in the book.
    Jump(AnchoredPosition),
    /// The link leads out of the book.
    External(&'a str),
    /// The link leads nowhere in the book.
    Unknown,
}

pub(crate) fn resolve_toc_entries(
    raw: Vec<(String, String, usize, Option<String>)>,
    chapters: &[ChapterPart],
) -> Vec<TocEntry> {
    resolve_entries(raw, "", chapters)
}

/// Resolve raw (label, href, level) entries against chapters.
pub(crate) fn resolve_entries(
    raw: Vec<RawTocEntry>,
    base_path: &str,
    chapters: &[ChapterPart],
) -> Vec<TocEntry> {
    let hrefs: Vec<&str> = chapters.iter().map(|c| c.href.as_str()).collect();
    resolve_toc(raw, base_path, &hrefs)
}

#[cfg(test)]
mod read_seam_tests {
    /// 章と資源をここ以外の置き方にできるように、組版の芯は本の欄をじかに読まない。
    ///
    /// 欄を非公開にするまでの仮の守りで、下の 7 ファイルで `book.欄` と書いた読み方だけを見つける。
    /// ほかの名前の受け手（`b.chapters` など）と、ほかのファイルは見ない。
    #[test]
    fn core_files_read_the_book_only_through_the_read_methods() {
        const FIELDS: [&str; 12] = [
            "chapters",
            "css",
            "images",
            "fonts",
            "chapter_css",
            "css_files",
            "vertical",
            "fixed_layout_pages",
            "title",
            "metadata",
            "page_progression",
            "rendition",
        ];
        let files = [
            ("layout.rs", include_str!("layout.rs")),
            ("layout/svg.rs", include_str!("layout/svg.rs")),
            ("session.rs", include_str!("session.rs")),
            ("fixed_layout.rs", include_str!("fixed_layout.rs")),
            ("cover.rs", include_str!("cover.rs")),
            ("cache.rs", include_str!("cache.rs")),
            ("latin_book.rs", include_str!("latin_book.rs")),
        ];
        let mut found = Vec::new();
        for (name, text) in files {
            // テストの欄の読み書きは見ない。
            let end = text
                .match_indices("#[cfg(test)]\nmod ")
                .find(|&(at, _)| {
                    text[at..]
                        .lines()
                        .nth(1)
                        .is_some_and(|line| line.ends_with('{'))
                })
                .map_or(text.len(), |(at, _)| at);
            // 行をまたぐ `book\n    .chapters` も見つかるように、コメントと空白を除いて詰める。
            let code: String = text[..end]
                .lines()
                .map(str::trim)
                .filter(|line| !line.starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n")
                .replace("\n.", ".");
            for (at, matched) in code.match_indices("book.") {
                let rest = &code[at + matched.len()..];
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if FIELDS.contains(&word.as_str()) && !rest[word.len()..].starts_with('(') {
                    found.push(format!("{name}: book.{word}"));
                }
            }
        }
        assert!(found.is_empty(), "本の欄をじかに読んでいる: {found:#?}");
    }
}

#[cfg(test)]
mod toc_resolution_tests {
    #[test]
    fn a_link_to_an_href_two_chapters_share_names_the_first() {
        let raw = ["b.xhtml", "a.xhtml", "none.xhtml"]
            .map(|href| (String::new(), href.to_string(), 0, None));
        let hrefs = ["a.xhtml", "b.xhtml", "a.xhtml", "b.xhtml"];
        let entries = super::resolve_toc(raw.to_vec(), "", &hrefs);
        let found: Vec<_> = entries.iter().map(|e| e.chapter_index).collect();
        assert_eq!(found, [Some(1), Some(0), None]);
    }

    #[test]
    fn hrefs_resolve_to_the_same_path_and_fragment() {
        let cases = [
            ("a.xhtml", "OEBPS/a.xhtml", None),
            ("a.xhtml#s%E3%81%82", "OEBPS/a.xhtml", Some("sあ")),
            ("#top", "OEBPS/nav.xhtml", Some("top")),
            ("", "OEBPS/nav.xhtml", None),
            (
                "https://example.com/x#y",
                "https://example.com/x",
                Some("y"),
            ),
            ("javascript:alert(1)", "", None),
            ("a.xhtml#%ff", "OEBPS/a.xhtml", Some("\u{fffd}")),
        ];
        let raw = cases
            .map(|(href, _, _)| (String::new(), href.to_string(), 0, None))
            .to_vec();
        let entries = super::resolve_toc(raw, "OEBPS/nav.xhtml", &[]);
        for (entry, (href, path, fragment)) in entries.iter().zip(cases) {
            assert_eq!(entry.href, path, "{href}");
            assert_eq!(entry.fragment.as_deref(), fragment, "{href}");
        }
    }
}

#[cfg(test)]
mod fixed_page_tests {
    use super::*;

    /// 本文が読めず画像も無いページは、画像だけかどうかが分からないのでエラーにする。
    #[test]
    fn a_page_whose_document_was_not_read_cannot_tell_what_it_shows() {
        let page = FixedLayoutPage {
            spine_index: 0,
            chapter_index: None,
            href: "c0.xhtml".to_string(),
            idref: None,
            linear: true,
            width: None,
            height: None,
            image: None,
            page_spread: None,
            text_map: None,
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
        };
        assert_eq!(page.is_image_only().unwrap_err().kind(), ErrorKind::Corrupt);
    }
}
