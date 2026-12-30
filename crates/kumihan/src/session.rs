//! A book that is open for laying out: [`BookSession`].
//!
//! A session holds one [`Book`] and the state that laying it out needs (the
//! worker font systems of a whole-book layout). Every call that typesets
//! returns its warnings next to its result, so nothing is kept between calls
//! for the caller to take later.

use crate::book::{BookParts, ChapterPart};
use crate::chapter_fonts::FontTable;
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::Arc;

use crate::assist::word_in_chapter;
use crate::book::{PageProgressionDirection, PageSpreadSide};
use crate::cache::{settings_cache_key, KeyWriter};
use crate::control::{CancelToken, LayoutControl};
use crate::css::StyleSheet;
use crate::display::LinkTarget;
use crate::display::{
    ClipCoord, ClipPath, DisplayItem, FilterFn, Page, Point, RectPlacement, Transform,
};
use crate::explain::{ExplainOptions, ExplainTarget, StyleExplanation};
use crate::fixed_layout::sheet_warnings;
use crate::fixed_layout::{spread_page, FixedSpread};
use crate::fonts::{
    can_wait, expand, expanded_limit, font_key, BookFont, FontKey, FontLease, LayoutEnvironmentKey,
    UserFontHold, WorkerPool,
};
use crate::location::{AnchoredPosition, CharOffset, TextRange};
use crate::pagination::{BookKey, ChapterSpans, Pagination, PaginationSource, Spans};
use crate::reading::PagePlacement;
use crate::search::{search_each_hidden, SearchHit, SearchOptions};
use crate::speech::{
    book_ssml_without, chapter_ssml_without, in_window, segments_without, sentence_in_chapter,
    SpeechOptions, SpeechSegments, Ssml, SsmlOptions,
};
use crate::Size;
use crate::{
    book::{self, ImageProblem},
    layout, merge_scroll_pages, Book, BookPosition, ChapterRange, Engine, Error, ErrorKind,
    FontAlias, Fonts, LayoutSettings, LayoutWarning, LayoutWarningKind, Limit, Rect, Result,
    ScrollMode, WritingMode,
};

/// The pages of a whole book or of one chapter, with the warnings of the call
/// that laid them out.
///
/// An empty [`warnings`](Layout::warnings) means the book was laid out
/// as written. A warning means part of it was not: the call still returned its
/// pages, and the warning says what was left out.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Layout {
    /// The pages, in reading order. Each carries the index of its chapter.
    pub pages: Vec<Page>,
    /// What this call could not lay out completely (a chapter that stopped at
    /// a safety limit, a chapter that could not be typeset). Only this call's:
    /// laying out the same chapter again gives the same warnings again.
    pub warnings: Vec<LayoutWarning>,
    /// The key of the fonts and limits this call laid out with. See [`Layout::layout_environment_key`].
    layout_environment_key: LayoutEnvironmentKey,
    /// [`Layout::pagination`] の元。組んだときの境を持つ。
    pagination: PaginationSource,
}

/// The result of [`BookSession::paginate`]: where the pages of the book begin
/// and end, and the warnings of the call.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Paginated {
    /// The page boundaries.
    pub pagination: Pagination,
    /// What the call could not lay out completely. See [`Layout::warnings`].
    pub warnings: Vec<LayoutWarning>,
}

impl Layout {
    /// Where the pages of this layout begin and end, without their content.
    /// These are the boundaries of the layout as it was made: changing
    /// [`pages`](Layout::pages) afterwards does not change them.
    ///
    /// The first call for a book reads all of its chapters, to make the key of
    /// the book. A `Layout` keeps its book in memory for this, also after the
    /// session is dropped.
    pub fn pagination(&self) -> Pagination {
        self.pagination.pagination(self.layout_environment_key)
    }

    /// The key of the fonts and limits this layout was made with: the key
    /// [`BookSession::layout_environment_key`] had during the whole call. A
    /// [`PaginationCache`](crate::cache::PaginationCache) made from
    /// [`pagination`](Layout::pagination) says it was made for these fonts even
    /// if a font was added after the layout, and chapters laid out one at a time
    /// can be joined into one cache when their keys are equal.
    ///
    /// If a font was added while the call was running, the pages may be a mix of
    /// the fonts before and after, so the key is a value no set of fonts has: a
    /// cache made with it matches no later key, and the layout must be made again.
    pub fn layout_environment_key(&self) -> LayoutEnvironmentKey {
        self.layout_environment_key
    }
}

/// One page, with the warnings of the call that laid it out. The result of
/// [`BookSession::layout_chapter_scroll`] and of the fixed-layout calls.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PageLayout {
    /// The page.
    pub page: Page,
    /// What this call could not lay out completely. See [`Layout::warnings`].
    pub warnings: Vec<LayoutWarning>,
    /// The key of the fonts and limits this call laid out with. See [`PageLayout::layout_environment_key`].
    layout_environment_key: LayoutEnvironmentKey,
    /// 本を持たないページの、文書の `id` の表。`#` つきのリンクがあるときだけ持つ。
    anchors: Option<crate::anchor_table::Anchors>,
}

impl PageLayout {
    /// Where a link of a page of [`Engine::layout_html`] leads inside the
    /// document; the chapter index of the result is
    /// [`ChapterRange::DETACHED`](crate::ChapterRange::DETACHED), as that of the
    /// page. Nothing is read, and `anchor` is as in
    /// [`AnchoredPosition`](crate::AnchoredPosition).
    ///
    /// `None` for an external link, and for the links of a page of a session,
    /// which are asked of [`Book::link_position`].
    pub fn link_position(&self, target: &LinkTarget) -> Option<AnchoredPosition> {
        let LinkTarget::Internal {
            href,
            chapter_index: crate::ChapterRange::DETACHED,
        } = target
        else {
            return None;
        };
        Some(AnchoredPosition::in_chapter(
            crate::ChapterRange::DETACHED,
            self.anchors.as_deref(),
            href.split_once('#').map(|(_, fragment)| fragment),
        ))
    }

    /// The key of the fonts and limits this page was laid out with. See [`Layout::layout_environment_key`].
    pub fn layout_environment_key(&self) -> LayoutEnvironmentKey {
        self.layout_environment_key
    }
}

/// The key of a layout that began with the fonts of `before` and ended with
/// those of `after`. When they differ, some pages may have been laid out with
/// the old fonts and some with the new, so no key of a real set of fonts is
/// right: the result is a value that no later key equals.
fn settled_key(before: LayoutEnvironmentKey, after: LayoutEnvironmentKey) -> LayoutEnvironmentKey {
    if before == after {
        return before;
    }
    let mut h = KeyWriter::new();
    h.str("font-environment-changed-during-layout");
    h.u64(before.0);
    h.u64(after.0);
    LayoutEnvironmentKey(h.finish())
}

mod chapter_pages;
pub use chapter_pages::ChapterPages;

#[cfg(test)]
fn check_chapter_fault(book: &Book, chapter_index: usize) {
    if let Some(chapter) = book.chapter(chapter_index) {
        crate::book::fault::check_chapter(chapter.href());
    }
}

/// The pages of a layout before the key and the borrowed fonts are put on them.
struct Laid {
    pages: Vec<Page>,
    warnings: Vec<LayoutWarning>,
}

/// One page of a layout before the key and the borrowed fonts are put on it.
struct LaidPage {
    page: Page,
    warnings: Vec<LayoutWarning>,
}

impl Laid {
    /// ページに、その字が使う利用者の字体の持ち手を持たせる。`fonts` は組む前に取ったもの。
    fn keeping(mut self, fonts: &[Arc<UserFontHold>]) -> Self {
        for page in &mut self.pages {
            hand_out(page, fonts);
        }
        self
    }
}

impl LaidPage {
    fn keeping(mut self, fonts: &[Arc<UserFontHold>]) -> Self {
        hand_out(&mut self.page, fonts);
        self
    }
}

/// worker が組んだ章の結果と、ページを捨てたときの境。
type ReadyChapter = (layout::LayoutOutcome, ChapterSpans);

/// An open book that can be laid out: a [`Book`] and the state a layout of it
/// needs. Make one with [`Engine::session`].
///
/// The session lays out with the fonts of the engine that made it. It does not
/// borrow the engine: both can be used (and sent to other threads) on their
/// own, and the [`Fonts`] of [`BookSession::fonts`] draw its pages.
///
/// Laying out takes `&mut self`, so one thread uses a session at a time. The
/// font systems of the worker threads of a whole-book layout are kept in the
/// engine's [`Fonts`], not in the session, so a whole-book layout that starts
/// later (of another book, or in another session of the same engine) starts
/// warm.
///
/// The methods that only return what the session holds, such as
/// [`BookSession::book`] and [`BookSession::fonts`], or what the book said when
/// it was opened, read no chapter and so return no `Result`.
pub struct BookSession {
    /// この session だけの印。`ChapterPages` が、作った session かを比べる。
    identity: Arc<()>,
    /// 本文の見本に漢字・かな・ハングルが多いか。本は変わらないので、1 度だけ調べる。
    mostly_cjk: std::sync::OnceLock<bool>,
    book: Book,
    /// ページ割りの記録に使う本の鍵。
    book_key: BookKey,
    fonts: Fonts,
    /// The book's CSS family names, and the names its fonts have in the
    /// database. Made when the session is, from this book only.
    font_aliases: FontTable,
    /// The fonts this book borrows from the engine, given to every page laid
    /// out. `None` for a book that brings no font.
    lease: Arc<FontLease>,
    /// Upper bound on layout worker threads; `0` is automatic.
    max_layout_threads: usize,
    /// エンジンが下げた、組むときの上限。
    ceilings: layout::Ceilings,
    /// 本の字体に、中身が原因で読めない物があった。結果のたびに知らせる。
    broken_font: bool,
    /// `@font-face` の宣言か範囲を、数の上限で落とした。
    faces_cut: Option<String>,
    /// ほどいた後の合計の上限で字体を落とした。
    fonts_over: Option<String>,
    /// 本全体の CSS の解析結果。`hidden_key` の利用者の CSS を重ねてある。
    hidden_sheet: Option<Arc<StyleSheet>>,
    /// 章ごとの隠れた字の範囲。`hidden_key` の設定で求めた値。
    hidden: HashMap<usize, Arc<Vec<TextRange>>>,
    hidden_key: Option<HiddenKey>,
}

/// 隠れた字の範囲を左右する設定の値（ページの幅と高さと字の大きさ、配色、利用者の CSS）。
type HiddenKey = ([u32; 3], crate::ColorScheme, Option<String>);

/// 組み終えたページを、外へ渡す形にする。
fn hand_out(page: &mut Page, fonts: &[Arc<UserFontHold>]) {
    keep_user_fonts(page, fonts);
    // 合成（見開きや帯）が終わった後で、項目を詰める。
    page.items.pack(page.vertical);
}

/// 本を通して組む時は、章が組み終わるたびに詰めて、全部のページを開いた形で持たない。
/// 章の後に項目を書き換える合成は無い。
fn pack_chapter(pages: &mut [Page]) {
    for page in pages {
        page.items.pack(page.vertical);
    }
}

/// ページの字が使う利用者の字体の持ち手を、ページに持たせる。
fn keep_user_fonts(page: &mut Page, fonts: &[Arc<UserFontHold>]) {
    if fonts.is_empty() {
        return;
    }
    // 使っていないページでは、何も確保しない。
    let mut kept: Vec<Arc<UserFontHold>> = Vec::new();
    let mut last = None;
    for item in page.items() {
        let crate::Item::Glyphs(run) = item else {
            continue;
        };
        let id = run.font().0;
        if last == Some(id) {
            continue;
        }
        last = Some(id);
        if let Some(font) = fonts.iter().find(|font| font.ids.contains(&id)) {
            if !kept.iter().any(|known| Arc::ptr_eq(known, font)) {
                kept.push(Arc::clone(font));
            }
        }
    }
    page.user_fonts = (!kept.is_empty()).then(|| kept.into());
}

impl std::fmt::Debug for BookSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BookSession")
            .field("title", &self.book.title())
            .field("chapters", &self.book.chapter_len())
            .field("max_layout_threads", &self.max_layout_threads)
            .finish_non_exhaustive()
    }
}

/// 「この章は表示できません」を載せた、1 章だけの本。文が日本語なので、言語は日本語にする。
/// 言語を持たないと、設定の既定の言語や OS の言語（韓国語の OS なら韓国語の字体）で組まれる。
fn unavailable_notice(book: &Book) -> Book {
    let mut notice = BookParts {
        vertical: book.is_vertical(),
        page_progression: book.page_progression(),
        chapters: vec![ChapterPart {
            href: "unavailable.xhtml".to_string(),
            xhtml: "<html><body><p>この章は表示できません。</p></body></html>"
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        ..BookParts::default()
    };
    notice.metadata.language = Some("ja".to_string());
    notice.into_book()
}

/// Worker count for whole-book layout: automatic mode caps
/// at 4 (cold-worker cost and per-worker font caches grow
/// with the count), an explicit cap is honoured up to 8, and
/// never more workers than chapters waiting. A wasm target that cannot start
/// threads always gets one.
fn layout_thread_count(max_layout_threads: usize, chapters: usize) -> usize {
    let available = match std::thread::available_parallelism() {
        Ok(n) => n.get(),
        // wasm はスレッドの数を聞けず、起こすこともできない（起こそうとすると止まる）ので、
        // 指定があっても呼んだスレッドで組む。
        Err(_) if cfg!(target_family = "wasm") => return 1,
        Err(_) => 1,
    };
    let cap = if max_layout_threads == 0 {
        available.min(4)
    } else {
        max_layout_threads.min(8)
    };
    cap.min(chapters.max(1))
}

impl Engine {
    /// Open `book` for laying out: a [`BookSession`] that lays it out with this
    /// engine's fonts.
    ///
    /// The fonts the book embeds are registered here, so a book opened by
    /// [`open`](crate::open) or [`OpenOptions::open`](crate::OpenOptions::open)
    /// is typeset with its own fonts. An engine with no font at all can still
    /// make a session (the book may bring its own fonts); laying out without
    /// any font is an [`ErrorKind::NoFonts`] error.
    ///
    /// The session and the pages it returns borrow these fonts, and they stay
    /// registered until the last of them is dropped. When a font cannot be taken
    /// out of the book because of an I/O failure, this call fails with
    /// [`ErrorKind::Io`]. A font that cannot be taken out because it is damaged
    /// or not supported is skipped, and layouts tell it with
    /// [`LayoutWarningKind::ResourceFailed`]. A file that cannot be used as a
    /// font, such as a WOFF that fails to unpack, and the `@font-face` rules
    /// past 128 are skipped without a notice. The book's fonts are used for the
    /// text that names them; a glyph they lack is taken from the system and user
    /// fonts, not from the fonts of another open book.
    ///
    /// `book` is a [`Book`], a `&Book` or an `Arc<Book>`. Copies of a book
    /// share its contents, so sessions made from one book do not copy it.
    pub fn session(&self, book: impl std::borrow::Borrow<Book>) -> Result<BookSession> {
        crate::book::guard(|| {
            let book: &Book = book.borrow();
            // The lease is made first, so a failure in the middle of the
            // registration gives back what was registered so far.
            let mut lease = FontLease::new(&self.fonts);
            let BookAliases {
                aliases,
                broken,
                cut,
                over,
            } = register_book_fonts(&self.fonts, book, &mut lease)?;
            Ok(BookSession::new(
                book.clone(),
                self.fonts.clone(),
                aliases,
                Arc::new(lease),
                self.max_layout_threads,
                self.ceilings,
                (broken, cut, over),
            ))
        })
    }
}

impl Engine {
    /// Lay out one HTML document as a single continuous page, to draw a card,
    /// a caption or the like without keeping a book or a session. The page is
    /// that of [`Book::from_html`] laid out by
    /// [`BookSession::layout_chapter_scroll`] with [`ScrollMode::Flow`].
    ///
    /// * In horizontal writing
    ///   [`page_width`](LayoutSettings::page_width) is the width of the page,
    ///   and the height follows the content: the page is trimmed to the content
    ///   plus margins. In vertical writing
    ///   [`page_height`](LayoutSettings::page_height) is the length of a
    ///   column, the width follows the content, and the first column is at the
    ///   right. A document with nothing to place gives a page of the size in
    ///   the settings.
    /// * The setting for the side that grows still counts: `@media` queries,
    ///   `vh` and `vw` lengths and the largest size of an image come from the
    ///   page of the settings.
    /// * The page has margins unless
    ///   [`margin`](LayoutSettings::margin) is `Some(0.0)`.
    ///
    /// The document comes without other files, so put its images in it as
    /// `data:` URLs. To use image files, open a book that holds them.
    ///
    /// The `html_card` example of `hayate-kumihan-render-tiny-skia` draws such
    /// a page, cut to what it holds.
    ///
    /// To know how wide a text is on one line, lay it out with a wide page
    /// (10 000 to 100 000; far larger pages lose precision) and read
    /// [`Page::ink_bounds`].
    ///
    /// The page belongs to no book: its chapter index, and that of the targets
    /// of its links into the document, is [`ChapterRange::DETACHED`](crate::ChapterRange::DETACHED). To
    /// select text or to get it back from a position, keep the book and the
    /// session instead:
    ///
    /// ```no_run
    /// # use hayate_kumihan::{Book, Engine, LayoutSettings, ScrollMode};
    /// # fn main() -> hayate_kumihan::Result<()> {
    /// # let (engine, settings, html) = (Engine::new(), LayoutSettings::default(), "<p>a</p>");
    /// let book = Book::from_html(html, "")?;
    /// let mut session = engine.session(&book)?;
    /// let page = session.layout_chapter_scroll(0, &settings, ScrollMode::Flow)?.page;
    /// # let _ = page;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Each call makes a book and a session, reads the document and resolves its
    /// styles, so a caller that lays out many documents in a row does that work
    /// each time. Most of the work is the layout itself: for a line of a dozen
    /// characters it is under 2,000 memory allocations, and about as many as
    /// laying the line out again in a session that is kept. A document longer
    /// than 32 MiB is refused. Errors are those of
    /// [`Book::from_html`], [`Engine::session`] and
    /// [`BookSession::layout_chapter_scroll`]. To be able to cancel the call,
    /// use [`Engine::layout_html_with`].
    pub fn layout_html(&self, html: &str, settings: &LayoutSettings) -> Result<PageLayout> {
        self.layout_html_with(html, settings, LayoutControl::new())
    }

    /// [`Engine::layout_html`] that can be cancelled and reports progress; see
    /// [`LayoutControl`]. The document is the only chapter reported. A call that
    /// is already cancelled does not read the document; reading it is not
    /// stopped half way.
    pub fn layout_html_with(
        &self,
        html: &str,
        settings: &LayoutSettings,
        control: LayoutControl<'_>,
    ) -> Result<PageLayout> {
        control.check()?;
        self.layout_detached(Book::from_html(html, "")?, settings, control)
    }

    /// Lay out plain text as a single continuous page. It is
    /// [`Engine::layout_html`] for the book of [`Book::from_text`]: no markup in
    /// the text is read, and the sizes, the chapter index and the errors are as
    /// described there. The writing direction is that of
    /// [`LayoutSettings::writing_mode`], horizontal when it is `None`.
    pub fn layout_text(&self, text: &str, settings: &LayoutSettings) -> Result<PageLayout> {
        self.layout_text_with(text, settings, LayoutControl::new())
    }

    /// [`Engine::layout_text`] that can be cancelled and reports progress, as
    /// [`Engine::layout_html_with`] does.
    pub fn layout_text_with(
        &self,
        text: &str,
        settings: &LayoutSettings,
        control: LayoutControl<'_>,
    ) -> Result<PageLayout> {
        control.check()?;
        self.layout_detached(Book::from_text(text, "")?, settings, control)
    }

    fn layout_detached(
        &self,
        book: Book,
        settings: &LayoutSettings,
        control: LayoutControl<'_>,
    ) -> Result<PageLayout> {
        let mut laid_out = self.session(book.clone())?.layout_chapter_scroll_with(
            0,
            settings,
            ScrollMode::Flow,
            control,
        )?;
        let asks_an_id = laid_out.page.links.iter().any(
            |link| matches!(&link.target, LinkTarget::Internal { href, .. } if href.contains('#')),
        );
        if asks_an_id {
            laid_out.anchors = book.chapter_anchors(0).ok();
        }
        laid_out.page.detach();
        Ok(laid_out)
    }
}

/// 項目が描く範囲。影とぼかしのはみ出しを足し、`transform` があれば動いた先を返す。
/// `DisplayItem::paint_bounds` は変形の前の矩形と丸めの余白も含むので、紙の端の判定には使わない。
fn drawn_area(item: &DisplayItem) -> Rect {
    let base = item.bounds();
    let effects = item.effects();
    let dropped = effects.filter.iter().filter_map(|filter| match filter {
        FilterFn::DropShadow(shadow) => Some(shadow),
        _ => None,
    });
    let mut spread = 0.0f32;
    for shadow in effects.shadow.iter().chain(dropped) {
        let offset = shadow.dx.abs().max(shadow.dy.abs());
        spread = spread.max(offset + 2.0 * (shadow.blur.abs() + shadow.spread.abs()));
    }
    for filter in &effects.filter {
        if let FilterFn::Blur(radius) = filter {
            spread = spread.max(2.0 * radius.abs());
        }
    }
    let ink = Rect::new(
        base.x - spread,
        base.y - spread,
        base.width + spread * 2.0,
        base.height + spread * 2.0,
    );
    let Some(matrix) = effects.transform else {
        return ink;
    };
    // 変形は、項目の矩形の左上を原点にした行列。
    let matrix = Transform::translate(base.x, base.y)
        .then(matrix)
        .then(Transform::translate(-base.x, -base.y));
    let (right, bottom) = (ink.x + ink.width, ink.y + ink.height);
    let corners = [
        (ink.x, ink.y),
        (right, ink.y),
        (ink.x, bottom),
        (right, bottom),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        let Point { x, y } = matrix.apply((x, y));
        (x0, y0) = (x0.min(x), y0.min(y));
        (x1, y1) = (x1.max(x), y1.max(y));
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// `item` を紙の中に収める切り抜き。元から持つ切り抜きとの重なりにする。何も残らなければ `None`。
///
/// 描く側は切り抜きを `transform` の前の座標で掛けるので、紙の矩形を変形の逆で写して使う。
fn paper_clip(item: &DisplayItem, paper: Rect) -> Option<ClipPath> {
    let base = item.bounds();
    let effects = item.effects();
    let mut quad = corners(paper);
    let mut upright = true;
    if let Some(matrix) = effects.transform {
        // 変形は、項目の矩形の左上を原点にした行列。
        let matrix = Transform::translate(base.x, base.y)
            .then(matrix)
            .then(Transform::translate(-base.x, -base.y));
        let back = crate::display::inverse(matrix)?;
        quad = quad.map(|at| {
            let Point { x, y } = back.apply(at);
            (x, y)
        });
        let Transform([_, b, c, ..]) = matrix;
        upright = b == 0.0 && c == 0.0;
    }
    let at = |(x, y): &(ClipCoord, ClipCoord)| {
        (
            base.x + x.resolve(base.width),
            base.y + y.resolve(base.height),
        )
    };
    let mut even_odd = false;
    let shape: Vec<(f32, f32)> = match &effects.clip {
        None if upright => return page_rect(&quad, None),
        Some(ClipPath::PageRect { x, y, w, h }) => {
            let own = Rect::new(*x, *y, *w, *h);
            if upright {
                return page_rect(&quad, Some(own));
            }
            corners(own).to_vec()
        }
        None => quad.to_vec(),
        Some(ClipPath::Polygon(points)) if points.len() >= 3 => points.iter().map(at).collect(),
        Some(ClipPath::EvenOddPolygon(points)) if points.len() >= 3 => {
            even_odd = true;
            points.iter().map(at).collect()
        }
        Some(ClipPath::Inset {
            top,
            right,
            bottom,
            left,
            radius,
        }) => {
            let (x, y) = (left.resolve(base.width), top.resolve(base.height));
            let w = base.width - x - right.resolve(base.width);
            let h = base.height - y - bottom.resolve(base.height);
            let inner = Rect::new(base.x + x, base.y + y, w.max(0.0), h.max(0.0));
            rounded_shape(inner, *radius)
        }
        Some(ClipPath::Circle { radius, cx, cy }) => {
            let r = radius.resolve(base.width.hypot(base.height) / std::f32::consts::SQRT_2);
            round_shape(at(&(*cx, *cy)), r, r)
        }
        Some(ClipPath::Ellipse { rx, ry, cx, cy }) => round_shape(
            at(&(*cx, *cy)),
            rx.resolve(base.width),
            ry.resolve(base.height),
        ),
        Some(_) => quad.to_vec(),
    };
    let cut = cut_by_quad(shape, &quad);
    if cut.len() < 3 {
        return None;
    }
    let length = |value| ClipCoord {
        value,
        percent: false,
    };
    let points = cut
        .into_iter()
        .map(|(x, y)| (length(x - base.x), length(y - base.y)))
        .collect();
    Some(if even_odd {
        ClipPath::EvenOddPolygon(points)
    } else {
        ClipPath::Polygon(points)
    })
}

fn corners(r: Rect) -> [(f32, f32); 4] {
    let (right, bottom) = (r.x + r.width, r.y + r.height);
    [(r.x, r.y), (right, r.y), (right, bottom), (r.x, bottom)]
}

/// 軸に沿った `quad` と `own` の重なりの矩形。
fn page_rect(quad: &[(f32, f32); 4], own: Option<Rect>) -> Option<ClipPath> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in quad {
        (x0, y0) = (x0.min(x), y0.min(y));
        (x1, y1) = (x1.max(x), y1.max(y));
    }
    if let Some(own) = own {
        (x0, y0) = (x0.max(own.x), y0.max(own.y));
        (x1, y1) = (x1.min(own.x + own.width), y1.min(own.y + own.height));
    }
    (x1 > x0 && y1 > y0).then_some(ClipPath::PageRect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    })
}

/// 円と楕円を、重なりを取るための多角形にする。
fn round_shape((cx, cy): (f32, f32), rx: f32, ry: f32) -> Vec<(f32, f32)> {
    let count = circle_points(rx.max(ry));
    (0..count)
        .map(|i| {
            let (sin, cos) = (i as f32 / count as f32 * std::f32::consts::TAU).sin_cos();
            (cx + rx * cos, cy + ry * sin)
        })
        .collect()
}

/// 半径 `radius` の円を多角形にするときの点の数。辺と弧の隙間を 0.05px までにする（4 倍に拡大して
/// 描いても 0.2px）。
fn circle_points(radius: f32) -> usize {
    const GAP: f32 = 0.05;
    let half = (1.0 - GAP / radius.max(GAP)).clamp(-1.0, 1.0).acos();
    ((std::f32::consts::PI / half).ceil() as usize).clamp(64, 1024)
}

/// 角を丸めた矩形を、重なりを取るための多角形にする。
fn rounded_shape(r: Rect, radius: f32) -> Vec<(f32, f32)> {
    let radius = radius.min(r.width / 2.0).min(r.height / 2.0);
    if radius <= 0.0 {
        return corners(r).to_vec();
    }
    let (left, top) = (r.x + radius, r.y + radius);
    let (right, bottom) = (r.x + r.width - radius, r.y + r.height - radius);
    let steps = circle_points(radius).div_ceil(4);
    // 右上の角から時計回りに、角ごとに 4 分の 1 の円をたどる。
    [(right, top), (right, bottom), (left, bottom), (left, top)]
        .into_iter()
        .enumerate()
        .flat_map(|(corner, (cx, cy))| {
            (0..=steps).map(move |i| {
                let turn =
                    (corner as f32 - 1.0 + i as f32 / steps as f32) * std::f32::consts::FRAC_PI_2;
                let (sin, cos) = turn.sin_cos();
                (cx + radius * cos, cy + radius * sin)
            })
        })
        .collect()
}

/// `shape` のうち、凸の四角形 `quad` の中の部分。
fn cut_by_quad(mut shape: Vec<(f32, f32)>, quad: &[(f32, f32); 4]) -> Vec<(f32, f32)> {
    // 裏返す変形では角の回る向きが逆になる。
    let turn: f32 = (0..4)
        .map(|i| {
            let ((ax, ay), (bx, by)) = (quad[i], quad[(i + 1) % 4]);
            ax * by - bx * ay
        })
        .sum();
    for i in 0..4 {
        let ((ax, ay), (bx, by)) = (quad[i], quad[(i + 1) % 4]);
        let side = |(x, y): (f32, f32)| ((bx - ax) * (y - ay) - (by - ay) * (x - ax)) * turn;
        let mut kept = Vec::with_capacity(shape.len() + 4);
        for (j, &to) in shape.iter().enumerate() {
            let from = shape[(j + shape.len() - 1) % shape.len()];
            let (s, t) = (side(from), side(to));
            if (s >= 0.0) != (t >= 0.0) {
                let part = s / (s - t);
                kept.push((
                    from.0 + (to.0 - from.0) * part,
                    from.1 + (to.1 - from.1) * part,
                ));
            }
            if t >= 0.0 {
                kept.push(to);
            }
        }
        shape = kept;
    }
    shape
}

/// 紙からはみ出す項目とリンクを、紙の矩形で切る。紙の中に収まる項目は変えない。
/// 元から持つ `clip-path` は、紙との重なりの形にする。
fn clip_to_paper(page: &mut Page, paper: Rect) {
    // 端の丸めの分は、はみ出しに数えない。
    const SLACK: f32 = 0.5;
    let right = paper.x + paper.width;
    let bottom = paper.y + paper.height;
    page.retain_items_mut(|item| {
        let r = drawn_area(item);
        // 全部が紙の外に描かれる項目は、見えないので落とす（選択と検索の矩形もこの項目から作る）。
        if !(r.x < right && r.y < bottom && r.x + r.width > paper.x && r.y + r.height > paper.y) {
            return false;
        }
        if r.x >= paper.x - SLACK
            && r.y >= paper.y - SLACK
            && r.x + r.width <= right + SLACK
            && r.y + r.height <= bottom + SLACK
        {
            return true;
        }
        let Some(clip) = paper_clip(item, paper) else {
            return false;
        };
        let effects = match item {
            DisplayItem::Glyph(g) => g.effects_mut(),
            DisplayItem::Rect(r) => r.effects_mut(),
            DisplayItem::Image(i) => i.effects_mut(),
        };
        effects.clip = Some(clip);
        true
    });
    page.links.retain_mut(|link| {
        let r = link.rect;
        let (left, top) = (r.x.max(paper.x), r.y.max(paper.y));
        link.rect = Rect::new(
            left,
            top,
            (r.x + r.width).min(right) - left,
            (r.y + r.height).min(bottom) - top,
        );
        link.rect.width > 0.0 && link.rect.height > 0.0
    });
    // 行も描いた物と同じく紙で切る。位置の当たりとキャレットがこの箱を使う。
    page.lines.retain_mut(|line| line.clip_to(paper));
}

impl BookSession {
    fn new(
        book: Book,
        fonts: Fonts,
        font_aliases: Vec<FontAlias>,
        lease: Arc<FontLease>,
        max_layout_threads: usize,
        ceilings: layout::Ceilings,
        (broken_font, faces_cut, fonts_over): (bool, Option<String>, Option<String>),
    ) -> Self {
        Self {
            identity: Arc::default(),
            broken_font,
            faces_cut,
            fonts_over,
            hidden: HashMap::new(),
            hidden_key: None,
            hidden_sheet: None,
            book_key: BookKey::new(book.clone()),
            book,
            fonts,
            font_aliases: FontTable::new(font_aliases),
            lease,
            max_layout_threads,
            ceilings,
            mostly_cjk: std::sync::OnceLock::new(),
        }
    }

    /// Whether worker font systems from a parallel layout are waiting in the
    /// engine's fonts.
    #[cfg(test)]
    pub(crate) fn has_workers(&self) -> bool {
        self.fonts
            .lock()
            .layout_workers
            .as_ref()
            .is_some_and(|pool| !pool.workers.is_empty())
    }

    /// Give back what this session and its book remember to make later work
    /// faster: what [`Book::release_memory`] releases, the ranges of hidden
    /// text and the fonts chosen for the style sheets of chapters. They are made again when
    /// needed, and results do not change.
    ///
    /// What the engine remembers, such as glyph images and loaded faces, stays:
    /// see [`Engine::release_memory`](crate::Engine::release_memory).
    pub fn release_memory(&mut self) {
        self.hidden = HashMap::new();
        self.hidden_key = None;
        self.hidden_sheet = None;
        self.font_aliases.forget_orders();
        self.book.release_memory();
    }

    /// 控えている、章の順ごとの字体の一覧の数。
    #[cfg(test)]
    pub(crate) fn kept_font_orders(&self) -> usize {
        self.font_aliases.kept_orders()
    }

    /// The book of this session.
    pub fn book(&self) -> &Book {
        &self.book
    }

    /// Which way page-turn keys move for pages laid out with `settings`. See
    /// [`Book::effective_page_progression`].
    pub fn page_progression(&self, settings: &LayoutSettings) -> PageProgressionDirection {
        self.book.effective_page_progression(settings.writing_mode)
    }

    /// The key of the fonts and limits this book is laid out with now: the fonts of the
    /// system, the fonts added with
    /// [`Engine::load_user_font_bytes`](crate::Engine::load_user_font_bytes) and
    /// the fonts this book embeds. Opening or closing other books does not change
    /// it. See [`LayoutEnvironmentKey`].
    pub fn layout_environment_key(&self) -> LayoutEnvironmentKey {
        let books = self.lease.keys();
        self.ceilings.keyed(self.fonts.environment_key_with(books))
    }

    /// The fonts the pages of this session refer to. A renderer can also take
    /// them from the page it draws ([`Page::fonts`](crate::Page::fonts)).
    /// Clone the result to give it to another thread.
    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }

    /// Give the pages of a result the fonts of this book to keep.
    fn lent(
        &self,
        laid_out: Laid,
        spans: Spans,
        settings_key: u64,
        key: LayoutEnvironmentKey,
    ) -> Layout {
        let mut pages = laid_out.pages;
        for page in &mut pages {
            page.lease = Some(Arc::clone(&self.lease));
        }
        let mut warnings = laid_out.warnings;
        warnings.extend(self.font_warnings());
        Layout {
            pages,
            warnings,
            layout_environment_key: key,
            pagination: PaginationSource {
                book_key: self.book_key.clone(),
                settings_key,
                spans: Arc::new(spans),
            },
        }
    }

    fn lent_page(&self, laid_out: LaidPage, key: LayoutEnvironmentKey) -> PageLayout {
        let mut page = laid_out.page;
        page.lease = Some(Arc::clone(&self.lease));
        let mut warnings = laid_out.warnings;
        warnings.extend(self.font_warnings());
        PageLayout {
            anchors: None,
            page,
            warnings,
            layout_environment_key: key,
        }
    }

    /// 本の字体について、どの組版にも添える知らせ。
    fn font_warnings(&self) -> impl Iterator<Item = LayoutWarning> {
        let warning = |kind, message: String| LayoutWarning {
            kind,
            chapter_index: None,
            message,
        };
        let broken = self.broken_font.then(|| {
            warning(
                LayoutWarningKind::ResourceFailed,
                "a font of the book could not be read".to_string(),
            )
        });
        let cut = self.faces_cut.as_ref().map(|sheet| {
            warning(
                LayoutWarningKind::LimitReached(Limit::FontFaces),
                format!(
                    "some @font-face rules or ranges of {sheet} were left out \
                     at the limit on their number"
                ),
            )
        });
        let over = self.fonts_over.as_ref().map(|sheet| {
            warning(
                LayoutWarningKind::LimitReached(Limit::FontBytes),
                format!("some fonts of {sheet} were left out at the limit on their expanded size"),
            )
        });
        broken.into_iter().chain(cut).chain(over)
    }

    /// Run a layout entry point and turn a panic inside it into
    /// [`ErrorKind::Panicked`].
    ///
    /// `AssertUnwindSafe` is sound here: the session has no mutable state of its
    /// own, and the font database changes only when a face is added or when
    /// fonts are released, which does its changes last. The workers a call took from the
    /// engine's pool are local to it and are dropped when the panic unwinds, so
    /// nothing built by the interrupted call is reused, and the call returns
    /// the error instead of a result. The fonts the book registered stay,
    /// because the book is still open.
    ///
    /// The result comes with the key of the fonts. The key is taken before the
    /// call and again after it; if they differ (a font was added while it ran),
    /// the key is one no set of fonts has (see [`Layout::layout_environment_key`]).
    fn catch_panic<T>(
        &mut self,
        site: &'static str,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(LayoutEnvironmentKey, T)> {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let before = self.layout_environment_key();
            f(self).map(|value| {
                let after = self.layout_environment_key();
                (settled_key(before, after), value)
            })
        }));
        match outcome {
            Ok(value) => value,
            Err(payload) => Err(Error::panicked(format!(
                "{site}: {}",
                book::panic_message(payload.as_ref())
            ))),
        }
    }

    /// Lay out the whole book into pages of display-list items.
    /// Each chapter starts on a new page. Chapters with spine
    /// `linear="no"` are skipped unless
    /// [`LayoutSettings::non_linear`] is [`NonLinear::InFlow`](crate::NonLinear::InFlow).
    ///
    /// The chapters are typeset in parallel across worker threads when the book
    /// is large enough to amortise them (see
    /// [`EngineBuilder::max_layout_threads`](crate::EngineBuilder::max_layout_threads)).
    /// Each worker gets its own font system built on a clone of the font
    /// database, so glyph font IDs match the engine's exactly and the result is
    /// identical to serial layout. A worker failure falls back to serial layout
    /// for that chapter.
    ///
    /// The session keeps no laid-out chapters. Laying out the same book
    /// again typesets every chapter again, and the call takes as long as
    /// the first one did; keep the pages if you need them twice.
    ///
    /// Fails with [`ErrorKind::InvalidInput`]
    /// when `settings` do not pass [`LayoutSettings::validate`] and when the
    /// book has no chapters, with [`ErrorKind::NoFonts`]
    /// when no font is available, and with
    /// [`ErrorKind::Panicked`] when a panic inside
    /// the layout was caught; all of them return no pages at all. Values of
    /// `settings` outside their range are laid out as the nearest value in the
    /// range; the pages carry the size they were laid out with.
    pub fn layout(&mut self, settings: &LayoutSettings) -> Result<Layout> {
        self.layout_with(settings, LayoutControl::new())
    }

    /// Like [`Book::search`], for the text as `settings`
    /// shows it: each hit says whether it is in hidden text
    /// ([`SearchHit::visibility`]), and [`SearchOptions::skip_hidden`] leaves those
    /// hits out. The styles are those of the book, the chapter and
    /// [`LayoutSettings::user_css`], with the `@media` conditions of the page
    /// size in `settings`.
    ///
    /// Text moved off the page, set in size 0, clipped or painted in the colour
    /// of the background is not treated as hidden, nor is `aria-hidden` or
    /// generated text. Only the base text of a ruby is looked at.
    ///
    /// A chapter that cannot be read, its style sheet included, is listed as
    /// unread. Where the selectors of a chapter used up the work allowed for
    /// matching them, text counts as shown where that left it unknown.
    ///
    /// The session keeps the hidden ranges of the chapters it has looked at
    /// until those settings change.
    ///
    /// The query and the options are refused as
    /// [`Book::search`] refuses them, except that
    /// [`SearchOptions::skip_hidden`] is followed here.
    pub fn search(
        &mut self,
        query: &str,
        settings: &LayoutSettings,
        options: &SearchOptions,
    ) -> Result<crate::search::SearchResults> {
        book::guard(|| {
            crate::search::collect_hits(|on_hit| self.search_each(query, settings, options, on_hit))
        })
    }

    /// [`BookSession::search`] that hands each hit to `on_hit` as it is found,
    /// like [`Book::search_each`], with the same word on
    /// chapters that cannot be read.
    pub fn search_each(
        &mut self,
        query: &str,
        settings: &LayoutSettings,
        options: &SearchOptions,
        on_hit: &mut dyn FnMut(SearchHit) -> bool,
    ) -> Result<crate::search::SearchSummary> {
        self.search_each_with(query, settings, options, on_hit, LayoutControl::new())
    }

    /// [`BookSession::search`] that can be cancelled and reports progress; see
    /// [`LayoutControl`]. A [`CancelToken`](crate::CancelToken) alone can be
    /// given as `&token`. Progress counts the chapters this call searches.
    /// Cancellation is looked at before each chapter and after each hit.
    ///
    /// # Errors
    ///
    /// Those of [`BookSession::search`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled); the hits found
    /// before are not returned.
    pub fn search_with<'c>(
        &mut self,
        query: &str,
        settings: &LayoutSettings,
        options: &SearchOptions,
        control: impl Into<LayoutControl<'c>>,
    ) -> Result<crate::search::SearchResults> {
        book::guard(|| {
            crate::search::collect_hits(|on_hit| {
                self.search_each_with(query, settings, options, on_hit, control)
            })
        })
    }

    /// [`BookSession::search_each`] that can be cancelled, also by `on_hit`,
    /// and reports progress; see [`LayoutControl`]. Progress counts the chapters
    /// this call searches; a call that `on_hit` or
    /// [`SearchOptions::max_hits`] stops does not report the chapter it stops
    /// in, nor those after it.
    ///
    /// # Errors
    ///
    /// Those of [`BookSession::search_each`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled); the hits already
    /// handed over stay good.
    pub fn search_each_with<'c>(
        &mut self,
        query: &str,
        settings: &LayoutSettings,
        options: &SearchOptions,
        on_hit: &mut dyn FnMut(SearchHit) -> bool,
        control: impl Into<LayoutControl<'c>>,
    ) -> Result<crate::search::SearchSummary> {
        // 中で守る。ここで守ると `on_hit` の panic まで `Err` になる。
        let settings = book::guard(|| settings.checked())?;
        let book = self.book.clone();
        search_each_hidden(
            &book,
            query,
            options,
            Some(&mut |chapter| self.hidden_ranges(chapter, &settings)),
            on_hit,
            &mut control.into(),
        )
    }

    /// Like [`Chapter::speech_segments`](crate::book::Chapter::speech_segments), leaving out the hidden
    /// text of [`BookSession::search`] unless
    /// [`SpeechOptions::include_hidden`] is set.
    ///
    /// It takes no token: it reads one chapter without typesetting it, which is
    /// much lighter than [`BookSession::layout_chapter`].
    ///
    /// # Errors
    ///
    /// Fails with [`ErrorKind::InvalidInput`] when `chapter_index` is out of
    /// range, and with the error of the read when the chapter cannot be read.
    pub fn speech_segments(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        options: &SpeechOptions,
    ) -> Result<SpeechSegments> {
        book::guard(|| {
            let settings = settings.checked()?;
            self.check_chapter_index(chapter_index)?;
            let hidden = self.unspoken_ranges(chapter_index, &settings, options)?;
            segments_without(&self.book, chapter_index, options, &hidden)
        })
    }

    /// Like [`Chapter::ssml`](crate::book::Chapter::ssml), leaving out hidden text as
    /// [`BookSession::speech_segments`] does.
    ///
    /// It takes no token: it reads one chapter without typesetting it, which is
    /// much lighter than [`BookSession::layout_chapter`].
    ///
    /// # Errors
    ///
    /// Those of [`BookSession::speech_segments`].
    pub fn chapter_ssml(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        options: &SsmlOptions,
    ) -> Result<Ssml> {
        book::guard(|| {
            let settings = settings.checked()?;
            self.check_chapter_index(chapter_index)?;
            let hidden = self.unspoken_ranges(chapter_index, &settings, &options.speech)?;
            chapter_ssml_without(&self.book, chapter_index, options, &hidden)
        })
    }

    /// Like [`Book::ssml`], leaving out hidden text as
    /// [`BookSession::speech_segments`] does.
    ///
    /// # Errors
    ///
    /// Those of [`Book::ssml`], and [`ErrorKind::InvalidInput`] when
    /// `settings` do not pass [`LayoutSettings::validate`].
    pub fn ssml(&mut self, settings: &LayoutSettings, options: &SsmlOptions) -> Result<Ssml> {
        self.ssml_with(settings, options, LayoutControl::new())
    }

    /// [`BookSession::ssml`] that can be cancelled and reports progress; see
    /// [`LayoutControl`]. Progress counts the chapters this call reads. A call
    /// that a limit on sentences stops does not report the chapters after it.
    /// Cancellation is looked at before each chapter.
    ///
    /// # Errors
    ///
    /// Those of [`BookSession::ssml`], and [`ErrorKind::Cancelled`].
    pub fn ssml_with<'c>(
        &mut self,
        settings: &LayoutSettings,
        options: &SsmlOptions,
        control: impl Into<LayoutControl<'c>>,
    ) -> Result<Ssml> {
        let mut control = control.into();
        book::guard(|| {
            control.check()?;
            let settings = settings.checked()?;
            let book = self.book.clone();
            book_ssml_without(&book, options, &mut control, &mut |chapter| {
                self.unspoken_ranges(chapter, &settings, &options.speech)
            })
        })
    }

    /// Like [`Book::sentence_range_at`], split as
    /// [`BookSession::speech_segments`] splits the text that is shown: hidden
    /// text ends no sentence and begins none.
    ///
    /// It takes no token: it reads one chapter without typesetting it, which is
    /// much lighter than [`BookSession::layout_chapter`].
    pub fn sentence_range_at(
        &mut self,
        position: BookPosition,
        settings: &LayoutSettings,
    ) -> Result<Option<ChapterRange>> {
        book::guard(|| {
            let hidden = self.hidden_at(settings, position)?;
            sentence_in_chapter(&self.book, position, &hidden)
        })
    }

    /// Like [`Book::word_range_at`], leaving out hidden text as
    /// [`BookSession::speech_segments`] does. A position in hidden text is
    /// taken as the last shown character before it.
    ///
    /// It takes no token: it reads one chapter without typesetting it, which is
    /// much lighter than [`BookSession::layout_chapter`].
    pub fn word_range_at(
        &mut self,
        position: BookPosition,
        settings: &LayoutSettings,
    ) -> Result<Option<ChapterRange>> {
        book::guard(|| {
            let hidden = self.hidden_at(settings, position)?;
            word_in_chapter(&self.book, position, &hidden)
        })
    }

    /// `position` の章の隠れた字の範囲。章が無ければ空。
    fn hidden_at(
        &mut self,
        settings: &LayoutSettings,
        position: BookPosition,
    ) -> Result<Arc<Vec<TextRange>>> {
        let settings = settings.checked()?;
        Ok(if position.chapter_index < self.book.chapter_len() {
            self.hidden_ranges(position.chapter_index, &settings)?
        } else {
            Arc::default()
        })
    }

    /// 読み上げで読まない範囲。
    fn unspoken_ranges(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        options: &SpeechOptions,
    ) -> Result<Arc<Vec<TextRange>>> {
        if options.include_hidden || !in_window(options, chapter_index) {
            return Ok(Arc::default());
        }
        self.hidden_ranges(chapter_index, settings)
    }

    /// The accessibility tree of a chapter as the settings show it.
    ///
    /// Elements that the layout does not show (`display: none`,
    /// `visibility: hidden` and `collapse`, `content-visibility: hidden`, the
    /// `hidden` attribute, contents replaced by `content`) and those under
    /// `aria-hidden="true"` are not in the tree unless
    /// [`A11yOptions`](crate::assist::A11yOptions) asks for them. A table cell
    /// with `visibility: hidden` stays, empty, so that columns keep their
    /// numbers. The `hidden` attribute is read as the style sheets resolve it,
    /// so an element that a sheet shows again stays. Where a limit of the style
    /// sheets is reached,
    /// [`limits_reached`](crate::assist::A11yTree::limits_reached) says so.
    ///
    /// Text that the screen shows but that is not part of the chapter text is in the tree too:
    /// `::before`, `::after`, CSS quotation marks and the text of `content` are
    /// [`GeneratedText`](crate::assist::A11yRole::GeneratedText) nodes with an empty range, and a
    /// list item has its [`marker`](crate::assist::A11yNode::marker). Pseudo-elements inside the
    /// base of a ruby are placed at their positions inside the ruby node, and those inside its
    /// reading are not included. The text that the style sheets add is capped at the number of
    /// items that one chapter may put on its pages (see
    /// [`EngineBuilder::max_display_items`](crate::EngineBuilder::max_display_items)): each
    /// character counts, and one more for each piece. At the cap the rest is left out and
    /// [`limits_reached`](crate::assist::A11yTree::limits_reached) says so; list items after it
    /// keep the numbers that the screen shows but have no marker. Trees made this way also read
    /// the pictures of the book that `content` and `list-style-image` name, because what the
    /// screen draws depends on whether a picture can be read; one that cannot is told as its
    /// alternative text, and reading pictures takes part of the time of the call.
    ///
    /// Each call parses the chapter again, so build the tree once for a chapter
    /// and make it again when the [`LayoutSettings`] change: they decide what is hidden and what
    /// the style sheets add, such as through `@media` (the page size, `font_size` for `em`, the
    /// colour scheme), the reader's own style sheet, whether the book's styles are used, whether
    /// ruby readings are shown (quotation marks and counters inside them change later text) and
    /// whether pictures are drawn. Unlike
    /// [`Chapter::accessibility_tree`](crate::book::Chapter::accessibility_tree), this
    /// reads the style sheets.
    ///
    /// Fails with [`ErrorKind::InvalidInput`] when `chapter_index` is out of
    /// range, and with the error of the read when the chapter or its style sheet
    /// cannot be read. Fails too when a chapter a link leads into fails to be
    /// read in a way that may succeed if tried again; a broken one is named by
    /// [`A11yTree::unread`](crate::assist::A11yTree::unread).
    pub fn accessibility_tree(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        options: &crate::assist::A11yOptions,
    ) -> Result<crate::assist::A11yTree> {
        book::guard(|| {
            let settings = settings.checked()?;
            self.check_chapter_index(chapter_index)?;
            let shared = self.hidden_shared(&settings);
            crate::assist::tree_for_screen(&self.book, chapter_index, &settings, &shared, options)
        })
    }

    /// リンクの行き先を引くために章を解析した回数。
    #[cfg(test)]
    pub(crate) fn anchor_parses(&self) -> usize {
        self.book
            .anchors
            .parses
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 隠れの判定に使う、本全体の CSS を持った呼び出しの共有物。左右する設定が変わったら、
    /// 控えを捨てる。
    fn hidden_shared(&mut self, settings: &LayoutSettings) -> layout::RunShared {
        self.refresh_hidden_key(settings);
        let shared = layout::RunShared::for_call(None, self.fonts.dictionaries())
            .with_ceilings(self.ceilings);
        let sheet = self
            .hidden_sheet
            .get_or_insert_with(|| shared.book_sheet(&self.book, settings));
        let sheet = Arc::clone(sheet);
        shared.with_stylesheet(sheet)
    }

    /// 隠れの控えが、今の設定のものでなければ捨てる。
    fn refresh_hidden_key(&mut self, settings: &LayoutSettings) {
        let size = [
            settings.page_width.to_bits(),
            settings.page_height.to_bits(),
            settings.font_size.to_bits(),
        ];
        let same = self
            .hidden_key
            .as_ref()
            .is_some_and(|(kept, scheme, user_css)| {
                *kept == size
                    && *scheme == settings.color_scheme
                    && user_css.as_deref() == settings.user_css.as_deref()
            });
        if !same {
            self.hidden.clear();
            self.hidden_sheet = None;
            let user_css = settings.user_css.as_deref().map(str::to_string);
            self.hidden_key = Some((size, settings.color_scheme, user_css));
        }
    }

    /// 章の隠れた字の範囲。求めた値は、左右する設定が変わるまで持つ。読めなかった章の分は持たない。
    fn hidden_ranges(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
    ) -> Result<Arc<Vec<TextRange>>> {
        self.refresh_hidden_key(settings);
        if let Some(known) = self.hidden.get(&chapter_index) {
            return Ok(Arc::clone(known));
        }
        let ceilings = self.ceilings;
        let dictionaries = self.fonts.dictionaries();
        let book = &self.book;
        let shared = layout::RunShared::for_call(None, dictionaries).with_ceilings(ceilings);
        let sheet = self
            .hidden_sheet
            .get_or_insert_with(|| shared.book_sheet(book, settings));
        let shared = shared.with_stylesheet(Arc::clone(sheet));
        let ranges = Arc::new(layout::hidden_ranges_of(
            book,
            chapter_index,
            settings,
            &shared,
        )?);
        self.hidden.insert(chapter_index, Arc::clone(&ranges));
        Ok(ranges)
    }

    fn check_chapter_index(&self, chapter_index: usize) -> Result<()> {
        if chapter_index >= self.book.chapter_len() {
            return Err(chapter_out_of_range(chapter_index, self.book.chapter_len()));
        }
        Ok(())
    }

    /// [`BookSession::layout`] that can be cancelled and reports progress; see
    /// [`LayoutControl`]. Progress counts the chapters this call lays out.
    pub fn layout_with(
        &mut self,
        settings: &LayoutSettings,
        mut control: LayoutControl<'_>,
    ) -> Result<Layout> {
        self.catch_panic(stringify!(layout), |session| {
            let settings = settings.checked()?;
            let held = session.fonts.user_font_holds();
            let (laid_out, spans) = session.layout_unguarded(&settings, &mut control, true)?;
            Ok((
                laid_out.keeping(&held),
                spans,
                settings_cache_key(&settings),
            ))
        })
        .map(|(key, (laid_out, spans, settings_key))| self.lent(laid_out, spans, settings_key, key))
    }

    /// Count the pages of the whole book: where each begins and ends, without
    /// keeping their content. The chapters are those of
    /// [`BookSession::layout`], and they are typeset in the same way, so the
    /// ranges are the [`Page::range`](crate::Page::range) of the pages that
    /// `layout` gives for the same settings, and the warnings are the same. The
    /// errors are those of [`BookSession::layout`].
    ///
    /// The pages of a chapter are dropped as soon as the chapter is typeset, so
    /// the pages of the whole book are never in memory at once: the peak is set by
    /// the largest chapter (one for each layout thread).
    pub fn paginate(&mut self, settings: &LayoutSettings) -> Result<Paginated> {
        self.paginate_with(settings, LayoutControl::new())
    }

    /// [`BookSession::paginate`] that can be cancelled and reports progress;
    /// see [`LayoutControl`]. The use of `control` is that of
    /// [`BookSession::layout_with`].
    pub fn paginate_with(
        &mut self,
        settings: &LayoutSettings,
        mut control: LayoutControl<'_>,
    ) -> Result<Paginated> {
        self.catch_panic(stringify!(paginate), |session| {
            let settings = settings.checked()?;
            let (laid_out, spans) = session.layout_unguarded(&settings, &mut control, false)?;
            Ok((laid_out.warnings, spans, settings_cache_key(&settings)))
        })
        .map(|(key, (mut warnings, spans, settings_key))| {
            warnings.extend(self.font_warnings());
            let source = PaginationSource {
                book_key: self.book_key.clone(),
                settings_key,
                spans: Arc::new(spans),
            };
            Paginated {
                pagination: source.pagination(key),
                warnings,
            }
        })
    }

    fn layout_unguarded(
        &mut self,
        settings: &LayoutSettings,
        control: &mut LayoutControl<'_>,
        // false なら、章を組むたびにページを捨て、境だけを返す。
        keep_pages: bool,
    ) -> Result<(Laid, Spans)> {
        #[cfg(test)]
        crate::book::fault::check("session_layout");
        if self.book.chapter_len() == 0 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the book has no chapters to lay out",
            ));
        }
        if !self.fonts.has_fonts(self.lease.has_book_fonts()) {
            return Err(Error::no_fonts());
        }
        control.check()?;
        let book = self.book.clone();
        let linear: Vec<usize> = book
            .chapters()
            .filter(|chapter| settings.non_linear.includes_linear(chapter.linear()))
            .map(|chapter| chapter.index())
            .collect();
        let shared = &layout::RunShared::for_call(control.token(), self.fonts.dictionaries())
            .with_ceilings(self.ceilings)
            .whole_book();
        let threads = layout_thread_count(self.max_layout_threads, linear.len());
        let work_bytes: usize = linear
            .iter()
            .filter_map(|&i| book.chapter(i))
            .map(|chapter| chapter.size_hint())
            .sum();
        // Automatic mode is conservative: a cold worker pool
        // costs ~0.25s per worker in first-shaping font
        // matching (measured), which only pays off on large
        // books or once the pool is warm. An explicit thread
        // count always parallelises.
        let pool_warm = {
            let state = self.fonts.lock();
            state
                .layout_workers
                .as_ref()
                .is_some_and(|pool| pool.generation == state.generation)
        };
        let worth_parallel = self.max_layout_threads > 1 || pool_warm || work_bytes >= 1024 * 1024;
        // 並列に組んだ結果は、そのまま章の順に使う。組み直すのは、worker で落ちた章だけ。
        let mut done = 0usize;
        let mut laid_out =
            if threads > 1 && linear.len() > 1 && work_bytes >= 16 * 1024 && worth_parallel {
                let total = linear.len();
                self.layout_chapters_parallel(
                    &book,
                    settings,
                    shared,
                    &linear,
                    threads,
                    keep_pages,
                    |chapter_index| {
                        done += 1;
                        control.report(done, total, chapter_index);
                    },
                )?
            } else {
                Vec::new()
            };
        control.check()?;
        laid_out.resize_with(linear.len(), || None);
        let mut result = Laid {
            pages: Vec::new(),
            warnings: Vec::new(),
        };
        let mut spans = Spans::default();
        for (slot, &chapter_index) in linear.iter().enumerate() {
            let ready = laid_out[slot].take();
            // 組んだスレッドで済んだ章は、そのときに知らせている。
            let reported = ready.is_some();
            // worker がページを捨てた章は、境を先に受け取っている。
            let (ready, counted) = match ready {
                Some((outcome, counted)) => (Some(outcome), counted),
                None => (None, ChapterSpans::default()),
            };
            // 読めない章の結果はページを持たず、代わりのページに置き換わる。worker の境は使わない。
            let mut counted = counted;
            if ready.as_ref().is_some_and(|o| o.unreadable.is_some()) {
                debug_assert!(counted.pages.is_empty());
                counted = ChapterSpans::default();
            }
            let chapter = self.typeset_chapter(chapter_index, settings, shared, ready)?;
            control.check()?;
            counted.extend(&chapter.pages);
            spans.push_chapter(chapter_index, counted);
            if keep_pages {
                let mut pages = chapter.pages;
                pack_chapter(&mut pages);
                result.pages.extend(pages);
            }
            result.warnings.extend(chapter.warnings);
            if !reported {
                done += 1;
                control.report(done, linear.len(), chapter_index);
            }
        }
        // 最後の章を知らせたときに取り消されても、ページは返さない。
        control.check()?;
        spans.mark_whole_book();
        spans.shrink_to_fit();
        Ok((result, spans))
    }

    /// Typeset `chapters` on `threads` workers. Returns one
    /// slot per requested chapter; `None` means that chapter
    /// failed on a worker and the caller should redo it
    /// serially.
    /// 欧文の本か（`latin_book`）。本の見本の答えは 1 度だけ求めて覚える。見本を読めなかったときは
    /// 覚えず、次の呼び出しで読み直す。
    fn is_latin(&self, settings: &LayoutSettings) -> Result<bool> {
        if !crate::latin_book::names_latin(&self.book, settings) {
            return Ok(false);
        }
        let mostly_cjk = match self.mostly_cjk.get() {
            Some(&known) => known,
            None => {
                let read = crate::latin_book::mostly_cjk(&self.book)?;
                *self.mostly_cjk.get_or_init(|| read)
            }
        };
        Ok(!mostly_cjk)
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_chapters_parallel(
        &mut self,
        book: &Book,
        settings: &LayoutSettings,
        shared: &layout::RunShared,
        chapters: &[usize],
        threads: usize,
        // false なら、worker が章を組むたびにページを境に置き換える。
        keep_pages: bool,
        // 組み終えた章の番号を、呼んだスレッドで受け取る。
        mut finished: impl FnMut(usize),
    ) -> Result<Vec<Option<ReadyChapter>>> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let latin = self.is_latin(settings)?;
        // ここからの用意は時間がかかる。取り消されていれば始めない（呼んだ側が確かめて返す）。
        if shared.cancelled() {
            return Ok(Vec::new());
        }
        // One lock takes what the pool holds, the generation of the database
        // it was made from, and one copy of the database to build more
        // workers from, so that the workers made here and their generation
        // agree even when another thread registers a font meanwhile. A pool
        // that is out of date is dropped after the lock is released.
        let mut stale = Vec::new();
        let (mut workers, generation, releases, han, font_aliases, db) = {
            let mut state = self.fonts.lock();
            let generation = state.generation;
            let mut workers = Vec::new();
            if let Some(pool) = state.layout_workers.take() {
                if pool.generation == generation {
                    let mut all = pool.workers;
                    let keep = all.len().saturating_sub(threads);
                    workers = all.split_off(keep);
                    if !all.is_empty() {
                        state.layout_workers = Some(WorkerPool {
                            generation,
                            workers: all,
                        });
                    }
                } else {
                    stale = pool.workers;
                }
            }
            let db = (workers.len() < threads).then(|| state.system.db().clone());
            (
                workers,
                generation,
                state.releases,
                state.system.han(),
                self.font_aliases.clone(),
                db,
            )
        };
        drop(stale);
        #[cfg(test)]
        crate::book::fault::check("session_workers");
        while workers.len() < threads && !shared.cancelled() {
            // Clone the database per worker: slotmap keys
            // (font IDs) survive the clone, embedded font
            // payloads are Arc-shared, and system faces are
            // file references, so this is far cheaper than
            // rescanning system fonts.
            let Some(db) = db.as_ref() else { break };
            workers.push(crate::fonts::new_font_system_with_han(han, db.clone()));
        }
        let font_aliases = &font_aliases;
        let (send, receive) = std::sync::mpsc::channel::<usize>();
        let next = AtomicUsize::new(0);
        let results: Vec<std::sync::Mutex<Option<ReadyChapter>>> = chapters
            .iter()
            .map(|_| std::sync::Mutex::new(None))
            .collect();
        let (returned, panicked) = std::thread::scope(|scope| {
            let handles: Vec<_> = workers
                .into_iter()
                .map(|mut fs| {
                    let next = &next;
                    let results = &results;
                    let send = send.clone();
                    scope.spawn(move || {
                        // A font system that was inside a chapter that panicked
                        // is not put back: it may hold half-built state.
                        let mut panicked = false;
                        loop {
                            if shared.cancelled() {
                                break;
                            }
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
                                    #[cfg(test)]
                                    check_chapter_fault(book, chapter_index);
                                    layout::layout_chapter_of(
                                        &mut fs,
                                        book,
                                        chapter_index,
                                        settings,
                                        font_aliases,
                                        latin,
                                        shared,
                                    )
                                }));
                            match outcome {
                                Ok(mut outcome) => {
                                    // 読み直せる読み取りの失敗は、呼び出し全体の失敗になるので、
                                    // ほかのスレッドも止める。途中で抜けた章は組み終えた章に数えない。
                                    if outcome
                                        .unreadable
                                        .as_ref()
                                        .is_some_and(book::is_retryable_read)
                                    {
                                        shared.stop();
                                    }
                                    let counted = if keep_pages {
                                        pack_chapter(&mut outcome.pages);
                                        ChapterSpans::default()
                                    } else {
                                        ChapterSpans::of(&std::mem::take(&mut outcome.pages))
                                    };
                                    if let Ok(mut cell) = results[slot].lock() {
                                        *cell = Some((outcome, counted));
                                        if !shared.cancelled() {
                                            let _ = send.send(chapter_index);
                                        }
                                    }
                                }
                                Err(payload) => {
                                    book::reraise_in_tests(payload);
                                    panicked = true;
                                }
                            }
                        }
                        (fs, panicked)
                    })
                })
                .collect();
            // 全部の送り手が終わると、受け取りが終わる。
            drop(send);
            let mut panicked = None;
            for chapter_index in receive {
                if panicked.is_some() {
                    continue;
                }
                let call = std::panic::AssertUnwindSafe(|| finished(chapter_index));
                if let Err(payload) = std::panic::catch_unwind(call) {
                    shared.stop();
                    panicked = Some(payload);
                }
            }
            let returned: Vec<(crate::fonts::FontSystem, bool)> = handles
                .into_iter()
                .filter_map(|handle| handle.join().map_err(book::reraise_in_tests).ok())
                .collect();
            (returned, panicked)
        });
        // Put the workers back, only if the database is still the one they
        // were cloned from. When another layout put its own back meanwhile,
        // keep the larger set (at most 8, the most threads ever used).
        let returned: Vec<_> = returned
            .into_iter()
            .filter_map(|(fs, panicked)| (!panicked).then_some(fs))
            .collect();
        let mut spare = Vec::new();
        {
            let mut state = self.fonts.lock();
            // 借りている間に覚えを手放す呼び出しがあれば、戻さずに捨てる。
            if state.generation == generation && state.releases == releases {
                let mut all = returned;
                match state.layout_workers.take() {
                    Some(pool) if pool.generation == generation => {
                        all.extend(pool.workers);
                        spare = all.split_off(all.len().min(8));
                    }
                    Some(pool) => spare = pool.workers,
                    None => {}
                }
                state.layout_workers = Some(WorkerPool {
                    generation,
                    workers: all,
                });
            } else {
                spare = returned;
            }
        }
        drop(spare);
        // 字体の用意を戻してから、受け取る関数の panic を伝える。
        if let Some(payload) = panicked {
            std::panic::resume_unwind(payload);
        }
        let mut outcomes: Vec<Option<ReadyChapter>> = results
            .into_iter()
            .map(|cell| cell.into_inner().unwrap_or(None))
            .collect();
        // 呼び出しを止めたときは、ほかの章は途中で抜けているので、1 つも返さない。
        let failed = outcomes.iter_mut().flatten().find_map(|(outcome, _)| {
            outcome
                .unreadable
                .take_if(|error| book::is_retryable_read(error))
        });
        match failed {
            Some(error) => Err(error),
            None => Ok(outcomes),
        }
    }

    /// Lay out one chapter only, for lazy display of large
    /// books: opening a book and showing the first chapter does
    /// not shape the rest. Pages carry `chapter_index` set to the
    /// requested chapter, and concatenating every chapter's pages
    /// in order equals [`BookSession::layout`]. A `chapter_index` that is
    /// not a chapter of the book is an
    /// [`ErrorKind::InvalidInput`] error.
    /// The other errors are the same as [`BookSession::layout`].
    ///
    /// The session keeps no laid-out chapters: asking for the same
    /// chapter again typesets it again, in the same time. The time to
    /// typeset one chapter does not depend on how many chapters the book has.
    pub fn layout_chapter(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
    ) -> Result<Layout> {
        self.layout_chapter_with(chapter_index, settings, LayoutControl::new())
    }

    /// The style of the element at `target`, and which declarations decided
    /// it. The chapter is read and styled with `settings` as for
    /// [`BookSession::layout_chapter`], but no pages are made.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput): the
    ///   chapter or the offset is out of range, the chapter has nothing to
    ///   explain, or more than 64 properties.
    /// - [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported): a PDF or a
    ///   fixed-layout book.
    /// - [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded): the
    ///   chapter needs more selector matching than allowed.
    /// - [`ErrorKind::Corrupt`](crate::ErrorKind::Corrupt): the chapter cannot
    ///   be read.
    /// - [`ErrorKind::Panicked`](crate::ErrorKind::Panicked): the chapter could
    ///   not be typeset.
    pub fn explain_style(
        &mut self,
        target: impl Into<ExplainTarget>,
        settings: &LayoutSettings,
        options: &ExplainOptions,
    ) -> Result<StyleExplanation> {
        self.explain_style_with(target, settings, options, LayoutControl::new())
    }

    /// [`BookSession::explain_style`] that can be cancelled and reports
    /// progress; see [`LayoutControl`].
    pub fn explain_style_with<'c>(
        &mut self,
        target: impl Into<ExplainTarget>,
        settings: &LayoutSettings,
        options: &ExplainOptions,
        control: impl Into<LayoutControl<'c>>,
    ) -> Result<StyleExplanation> {
        let target = target.into();
        let mut control = control.into();
        self.catch_panic(stringify!(explain_style), |session| {
            session.explain_style_unguarded(&target, settings, options, &mut control)
        })
        .map(|(_, explanation)| explanation)
    }

    fn explain_style_unguarded(
        &mut self,
        target: &ExplainTarget,
        settings: &LayoutSettings,
        options: &ExplainOptions,
        control: &mut LayoutControl<'_>,
    ) -> Result<StyleExplanation> {
        let settings = settings.checked()?;
        if options.properties.len() > ExplainOptions::MAX_PROPERTIES {
            return Err(Error::invalid_input("too many properties to explain"));
        }
        let ExplainTarget::Position(position) = target;
        if self.book.is_fixed_layout() || self.book.format == Some(crate::Format::Pdf) {
            return Err(Error::unsupported(
                "explaining the style of a PDF or fixed-layout book",
            ));
        }
        let chapter_index = position.chapter_index;
        let request = layout::explain::TraceRequest::new(
            chapter_index,
            position.char_offset.get(),
            position.object_index,
            options,
        );
        let shared = layout::RunShared::for_call(control.token(), self.fonts.dictionaries())
            .with_ceilings(self.ceilings)
            .tracing(Arc::clone(&request));
        let outcome = self.trace_chapter(chapter_index, &settings, &shared)?;
        control.report(1, 1, chapter_index);
        control.check()?;
        // 組版は途中で照合を止めて、当てていない規則を残すので、跡は組んだ姿と合わない。
        if outcome.match_work_spent {
            return Err(Error::limit_exceeded("selector matching of the chapter"));
        }
        match request.take() {
            Some(layout::explain::Traced::Found(mut folded)) => {
                self.attach_rule_texts(&mut folded, chapter_index, &settings, &|| {
                    control.check().is_err()
                })?;
                control.check()?;
                Ok(folded.explanation(options))
            }
            Some(layout::explain::Traced::OutOfRange) => Err(Error::invalid_input(
                "the position is past the chapter's text",
            )),
            Some(layout::explain::Traced::NoObject) => {
                Err(Error::invalid_input("there is no object at the position"))
            }
            Some(layout::explain::Traced::Exhausted) => Err(Error::limit_exceeded(
                "selector matching to explain a style",
            )),
            // 章が組まれなかったときは、ここまでで `Err` になっている。
            None => Err(Error::invalid_input(
                "the chapter has no content to explain",
            )),
        }
    }

    /// 章を、跡を取る所まで組む。ページは作らないので、結果は控えにも残さない。
    fn trace_chapter(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        shared: &layout::RunShared,
    ) -> Result<layout::LayoutOutcome> {
        if !self.fonts.has_fonts(self.lease.has_book_fonts()) {
            return Err(Error::no_fonts());
        }
        if chapter_index >= self.book.chapter_len() {
            return Err(chapter_out_of_range(chapter_index, self.book.chapter_len()));
        }
        if shared.cancelled() {
            return Err(Error::cancelled());
        }
        let latin = self.is_latin(settings)?;
        let mut outcome = {
            let mut state = self.fonts.lock();
            layout::layout_chapter_of(
                &mut state.system,
                &self.book,
                chapter_index,
                settings,
                &self.font_aliases,
                latin,
                shared,
            )
        };
        if shared.cancelled() {
            return Err(Error::cancelled());
        }
        match outcome.unreadable.take() {
            Some(error) => Err(error),
            None => Ok(outcome),
        }
    }

    /// [`BookSession::layout_chapter`] that can be cancelled and reports
    /// progress; see [`LayoutControl`]. The chapter is the only one reported.
    pub fn layout_chapter_with(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        mut control: LayoutControl<'_>,
    ) -> Result<Layout> {
        self.catch_panic(stringify!(layout_chapter), |session| {
            let settings = settings.checked()?;
            let shared =
                &layout::RunShared::for_call(control.token(), session.fonts.dictionaries())
                    .with_ceilings(session.ceilings);
            let held = session.fonts.user_font_holds();
            let laid_out = session.layout_chapter_unguarded(chapter_index, &settings, shared)?;
            control.report(1, 1, chapter_index);
            control.check()?;
            Ok((laid_out.keeping(&held), settings_cache_key(&settings)))
        })
        .map(|(key, (laid_out, settings_key))| {
            let mut spans = Spans::default();
            spans.push_chapter(chapter_index, ChapterSpans::of(&laid_out.pages));
            self.lent(laid_out, spans, settings_key, key)
        })
    }

    /// 跡の宣言に、章の組版が使ったシートの文を付ける。
    fn attach_rule_texts(
        &self,
        folded: &mut crate::explain::Folded,
        chapter_index: usize,
        settings: &LayoutSettings,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<()> {
        let Some(chapter) = self.book.chapter(chapter_index) else {
            return Ok(());
        };
        let own = chapter.css()?;
        let user = settings.user_css.as_deref().filter(|user| !user.is_empty());
        let xhtml = chapter.shared_xhtml()?;
        layout::explain::attach_texts(
            folded,
            &layout::explain::ChapterSheets {
                href: chapter.href(),
                xhtml: &xhtml,
                css_files: self.book.css_files(),
                load: &|href| {
                    let bytes = self.book.resource(href, &crate::CancelToken::new()).ok()?;
                    String::from_utf8(bytes.to_vec()).ok()
                },
                book_css: self.book.book_css(),
                chapter_css: own.map(|css| -> &str { css }),
                layered: self.book.layered_css,
                user_css: user,
            },
            cancelled,
        );
        Ok(())
    }

    fn layout_chapter_unguarded(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        shared: &layout::RunShared,
    ) -> Result<Laid> {
        if !self.fonts.has_fonts(self.lease.has_book_fonts()) {
            return Err(Error::no_fonts());
        }
        if chapter_index >= self.book.chapter_len() {
            return Err(chapter_out_of_range(chapter_index, self.book.chapter_len()));
        }
        let cancelled = || {
            if shared.cancelled() {
                Err(Error::cancelled())
            } else {
                Ok(())
            }
        };
        cancelled()?;
        let laid_out = self.typeset_chapter(chapter_index, settings, shared, None)?;
        // 取り消された組版は途中で抜けているので、ページは返さない。
        cancelled()?;
        Ok(laid_out)
    }

    /// 1 章のページを返す。`ready` は worker が先に組んだ結果で、あればそのまま使う。
    /// 無ければここで組む。章の組版が落ちても、その章を代わりの表示にして返す。読み直せば読めるかも
    /// しれない読み取りの失敗は `Err` で返す。
    fn typeset_chapter(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        shared: &layout::RunShared,
        ready: Option<layout::LayoutOutcome>,
    ) -> Result<Laid> {
        if let Some(outcome) = ready {
            return self.finish_chapter(chapter_index, settings, shared, outcome);
        }
        // 1 つの章の組版が落ちても、本全体を 0 ページにしない。落ちた章は
        // 「表示できません」の代わりの表示にして、残りの章は組む。
        let book = self.book.clone();
        let laid_out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_> {
            #[cfg(test)]
            check_chapter_fault(&book, chapter_index);
            let latin = self.is_latin(settings)?;
            let mut state = self.fonts.lock();
            let state = &mut *state;
            Ok(layout::layout_chapter_of(
                &mut state.system,
                &book,
                chapter_index,
                settings,
                &self.font_aliases,
                latin,
                shared,
            ))
        }));
        match laid_out {
            Ok(outcome) => self.finish_chapter(chapter_index, settings, shared, outcome?),
            Err(payload) => {
                let payload = book::reraise_in_tests(payload);
                let message = format!(
                    "layout_chapter {chapter_index}: {}",
                    book::warning_text(&book::panic_message(payload.as_ref()))
                );
                Ok(self.failed_chapter(&book, chapter_index, settings, shared, message))
            }
        }
    }

    fn failed_chapter(
        &mut self,
        book: &Book,
        chapter_index: usize,
        settings: &LayoutSettings,
        shared: &layout::RunShared,
        message: String,
    ) -> Laid {
        let warning = LayoutWarning {
            kind: LayoutWarningKind::ChapterFailed,
            chapter_index: Some(chapter_index),
            message,
        };
        Laid {
            pages: self.unavailable_chapter_pages(book, chapter_index, settings, shared),
            warnings: vec![warning],
        }
    }

    /// 組んだ章の結果を `Layout` にする。上限で切れていれば知らせを付ける。章の中身が壊れていて
    /// 読めなかったときは、組版が落ちた章と同じく代わりの表示にする。ほかの読み取りの失敗は `Err` にする。
    fn finish_chapter(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        shared: &layout::RunShared,
        outcome: layout::LayoutOutcome,
    ) -> Result<Laid> {
        if let Some(error) = outcome.unreadable {
            if book::is_retryable_read(&error) {
                return Err(error);
            }
            let message = format!(
                "layout_chapter {chapter_index}: {}",
                book::warning_text(&error.to_string())
            );
            let book = self.book.clone();
            return Ok(self.failed_chapter(&book, chapter_index, settings, shared, message));
        }
        let resource = outcome
            .broken_resource
            .then(|| resource_warning(chapter_index));
        Ok(Laid {
            pages: outcome.pages,
            warnings: cut_warning(chapter_index, outcome.cut)
                .into_iter()
                .chain(
                    outcome
                        .chapter_cut_off
                        .then(|| chapter_cut_off_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .match_work_spent
                        .then(|| match_work_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .rules_left_out
                        .then(|| left_out_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .counter_names_left_out
                        .then(|| counter_names_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .base_left_out
                        .then(|| base_left_out_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .background_layers_left_out
                        .then(|| background_layers_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .gradient_stops_left_out
                        .then(|| gradient_stops_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .table_over_slots
                        .then(|| table_slots_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .table_over_columns
                        .then(|| table_columns_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .math_glyphs_left_out
                        .then(|| math_glyphs_warning(chapter_index)),
                )
                .chain(
                    outcome
                        .glyph_bounds_left_out
                        .then(|| glyph_bounds_warning(chapter_index)),
                )
                .chain(resource)
                .chain(
                    outcome
                        .broken_font_face
                        .then(|| broken_face_warning(chapter_index)),
                )
                .chain(glyphs_warning(chapter_index, &outcome.missing_chars))
                .chain(image_warnings(chapter_index, &outcome.unreadable_images))
                .collect(),
        })
    }

    /// 組版が落ちた章の代わりに出す、「この章は表示できません」の 1 ページ。
    /// 代わりの組版も落ちたときは、章の番号だけを持つ空白のページにする。
    fn unavailable_chapter_pages(
        &mut self,
        book: &Book,
        chapter_index: usize,
        settings: &LayoutSettings,
        shared: &layout::RunShared,
    ) -> Vec<Page> {
        let notice = unavailable_notice(book);
        let laid_out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // 知らせのページも、組めた章と同じ余白にする。
            let vertical = match settings.writing_mode {
                Some(WritingMode::Vertical) => true,
                Some(WritingMode::Horizontal) => false,
                None => book.is_vertical(),
            };
            let (screen, _) = layout::screen_geometry(book, settings, vertical, shared);
            let notice_shared = shared.for_notice(screen);
            let mut state = self.fonts.lock();
            let state = &mut *state;
            // 知らせは日本語の文なので、欧文の本にしない。
            layout::layout_chapter_of(
                &mut state.system,
                &notice,
                0,
                settings,
                &self.font_aliases,
                false,
                &notice_shared,
            )
        }));
        let mut pages = laid_out
            .map_err(book::reraise_in_tests)
            .map(|outcome| outcome.pages)
            .unwrap_or_default();
        if pages.is_empty() {
            // 本の CSS を読み直さない（組版が落ちた原因かもしれない）ので、設定の余白だけにする。
            let mut blank = Page::new((settings.page_width, settings.page_height));
            blank.content = layout::content_rect_of_settings(settings, book.is_vertical());
            pages.push(blank);
        }
        for page in &mut pages {
            page.chapter_index = chapter_index;
        }
        pages
    }

    /// Fixed-layout spread as a display list, typesetting
    /// the pages that are not a single picture: pages with
    /// text, with more than one image, or without a page
    /// image. A page that only shows one image behaves
    /// exactly like
    /// [`Book::fixed_layout_spread_page`](crate::Book::fixed_layout_spread_page).
    ///
    /// A typeset page is one sheet of its declared size,
    /// measured from its top left corner, and is scaled into
    /// its placement, links included. What leaves the sheet
    /// is clipped. The book decides the layout, so the
    /// margins, font size, colors, writing mode, letter and
    /// line spacing and hyphenation of `settings` are not
    /// used; the font names, ruby settings and default
    /// language are. The background color of the book becomes
    /// a rectangle under the sheet, not the page background.
    /// Errors are the same as [`BookSession::layout`].
    ///
    /// The page [`range`](Page::range) is the whole text of the chapter
    /// of its first page. To select or highlight text, take each page on
    /// its own paper with [`BookSession::fixed_layout_page_typeset`].
    ///
    /// An item the book declares reflowable
    /// ([`FixedLayoutPage::is_reflowable`](crate::FixedLayoutPage::is_reflowable))
    /// is not a sheet: only its first page is shown, with the margins,
    /// font size and letter and line spacing of `settings` scaled to the
    /// declared width. Lay it out with
    /// [`BookSession::layout_chapter`] to show all of it.
    pub fn fixed_layout_spread_page_typeset(
        &mut self,
        spread: &FixedSpread,
        viewport: Size,
        settings: &LayoutSettings,
    ) -> Result<PageLayout> {
        self.fixed_layout_spread_page_typeset_with(spread, viewport, settings, LayoutControl::new())
    }

    /// [`BookSession::fixed_layout_spread_page_typeset`] that can be cancelled
    /// and reports progress; see [`LayoutControl`]. Progress counts the text
    /// pages of the spread that are typeset, so it is not called for a spread of
    /// images only.
    pub fn fixed_layout_spread_page_typeset_with(
        &mut self,
        spread: &FixedSpread,
        viewport: Size,
        settings: &LayoutSettings,
        mut control: LayoutControl<'_>,
    ) -> Result<PageLayout> {
        self.catch_panic(stringify!(fixed_layout_spread_page_typeset), |session| {
            let (viewport_width, viewport_height) = (viewport.width, viewport.height);
            let settings = settings.checked()?;
            let held = session.fonts.user_font_holds();
            let laid_out = session.fixed_layout_spread_page_typeset_unguarded(
                spread,
                viewport_width,
                viewport_height,
                &settings,
                &mut control,
            )?;
            Ok(laid_out.keeping(&held))
        })
        .map(|(key, laid_out)| self.lent_page(laid_out, key))
    }

    fn fixed_layout_spread_page_typeset_unguarded(
        &mut self,
        spread: &FixedSpread,
        viewport_width: f32,
        viewport_height: f32,
        settings: &LayoutSettings,
        control: &mut LayoutControl<'_>,
    ) -> Result<LaidPage> {
        control.check()?;
        let book = self.book.clone();
        // 絵の上のリンクを拾う段でも、取り消しを見る。
        let (mut page, reads) = {
            let _watch = crate::cancel::watch(control.token());
            spread_page(
                &book,
                spread,
                (viewport_width, viewport_height),
                true,
                settings.color_scheme,
            )?
        };
        let mut warnings = sheet_warnings(page.chapter_index, reads)?;
        let texts: Vec<_> = spread
            .placements
            .iter()
            .filter_map(|placement| {
                let fixed = book.fixed_pages().get(placement.page_index)?;
                if !fixed.is_typeset() {
                    return None;
                }
                let chapter_index = fixed.chapter_index?;
                let visible = placement.rect.width.is_finite()
                    && placement.rect.height.is_finite()
                    && placement.rect.width > 0.0
                    && placement.rect.height > 0.0;
                visible.then_some((placement, fixed, chapter_index))
            })
            .collect();
        let total = texts.len();
        // 字のページの章が 1 つなら、位置はその章の平文の全体にする。章の違うページを合わせた
        // 見開きは、範囲を空のままにする（点や範囲は、字ごとの章で答える）。
        if let Some(&(_, _, first)) = texts.first() {
            if texts.iter().all(|&(_, _, chapter)| chapter == first) {
                // 字数は本が章ごとに 1 度だけ数えて覚える。ページを出すたびに章を解析しない。
                match book.chapter_chars(first) {
                    Ok(chars) => {
                        let range = ChapterRange::new(
                            first,
                            TextRange::new(CharOffset::new(0), CharOffset::new(chars)),
                        );
                        page = page.with_range(range);
                    }
                    Err(error) if crate::book::is_retryable_read(&error) => return Err(error),
                    // 中身の壊れた章は、範囲を空のままにして知らせる。
                    Err(_) => warnings.push(resource_warning(first)),
                }
            }
        }
        // 章の違うページを合わせるときは、字ごとにどのページのものかを控える。
        let mixed = texts.windows(2).any(|w| w[0].2 != w[1].2);
        for (done, (placement, fixed, chapter_index)) in texts.into_iter().enumerate() {
            let declared_w = fixed.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
            let declared_h = fixed.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
            let mut page_settings = settings.clone();
            page_settings.page_width = declared_w;
            page_settings.page_height = declared_h;
            page_settings.max_line_length = None;
            // 固定レイアウトの字は、宣言の大きさの中で CSS の `medium`（16px）を基準に組む。
            // 設定の字の大きさと行送りは、ページを縮めて置く前の宣言の大きさとは別の物差しなので使わない。
            page_settings.font_size = 16.0;
            page_settings.line_pitch = None;
            if fixed.reflowable {
                // 流し込みと指定した項目は章なので、紙に切らず、流し込みの 1 ページ目を置く。
                let margin_scale = if settings.page_width > 0.0 {
                    declared_w / settings.page_width
                } else {
                    1.0
                };
                let margin = settings.margin.unwrap_or(crate::DEFAULT_MARGIN);
                page_settings.margin = Some(margin * margin_scale);
                page_settings.margin_top = settings.margin_top.map(|v| v * margin_scale);
                page_settings.margin_right = settings.margin_right.map(|v| v * margin_scale);
                page_settings.margin_bottom = settings.margin_bottom.map(|v| v * margin_scale);
                page_settings.margin_left = settings.margin_left.map(|v| v * margin_scale);
                // 版面を縮めて置くので、字の大きさと行送り、字の間隔も同じ縮尺にする。
                page_settings.font_size = settings.font_size * margin_scale;
                page_settings.line_pitch = settings.line_pitch.map(|v| v * margin_scale);
                page_settings.letter_spacing = settings.letter_spacing * margin_scale;
                let shared =
                    &layout::RunShared::for_call(control.token(), self.fonts.dictionaries())
                        .with_ceilings(self.ceilings)
                        .first_page_only();
                let chapter = self.layout_chapter_unguarded(
                    chapter_index,
                    &page_settings.checked()?,
                    shared,
                )?;
                warnings.extend(chapter.warnings);
                control.report(done + 1, total, chapter_index);
                if let Some(mut first) = chapter.pages.into_iter().next() {
                    let scale =
                        (placement.rect.width / declared_w).min(placement.rect.height / declared_h);
                    first.scale_translate(scale, placement.rect.x, placement.rect.y);
                    if page.background.is_none() {
                        page.background = first.background;
                    }
                    if mixed {
                        // 行は持たせず、項目にどのページの物かの印だけを付けて合わせる。
                        first.lines.clear();
                        first.ligatures = None;
                        page.append_spread_page(first);
                    } else {
                        page.append_items(first);
                    }
                }
                continue;
            }
            // 紙の版面として、宣言の大きさの左上を原点に組む。余白と行の長さの上限は、
            // 本が指定した位置からずれるので使わない。
            page_settings.margin = Some(0.0);
            page_settings.margin_top = None;
            page_settings.margin_right = None;
            page_settings.margin_bottom = None;
            page_settings.margin_left = None;
            page_settings.letter_spacing = 0.0;
            // 版面は本が決めるので、流し込みで読むための色と組み方の設定は使わない。
            page_settings.text_color = None;
            page_settings.background_color = None;
            page_settings.override_css_color = false;
            page_settings.writing_mode = None;
            page_settings.hyphenation = LayoutSettings::default().hyphenation;
            // 公開の `layout_chapter` を呼ぶと、本の字体の知らせがページごとに重なる。
            let shared = &layout::RunShared::for_call(control.token(), self.fonts.dictionaries())
                .with_ceilings(self.ceilings)
                .on_paper();
            let chapter =
                self.layout_chapter_unguarded(chapter_index, &page_settings.checked()?, shared)?;
            warnings.extend(chapter.warnings);
            control.report(done + 1, total, chapter_index);
            let Some(mut first) = chapter.pages.into_iter().next() else {
                continue;
            };
            let scale = (placement.rect.width / declared_w).min(placement.rect.height / declared_h);
            first.scale_translate(scale, placement.rect.x, placement.rect.y);
            // 左右は別々の章の別々の組版なので、合字の分け方の表を混ぜない。見開きの字は分けない。
            first.ligatures = None;
            let paper = Rect::new(
                placement.rect.x,
                placement.rect.y,
                declared_w * scale,
                declared_h * scale,
            );
            // 紙の地は、ページ全体の背景でなく、紙の大きさの矩形にする（見開きの片方の色が
            // もう片方に及ばないように）。本が色を書かなければ、ブラウザーの紙と同じく白にする。
            let color = first.background.unwrap_or(crate::Color::WHITE);
            let mut ground = RectPlacement::new(paper, color);
            // 描く順の鍵は 2 倍して比べるので、あふれない最小の値にする。
            ground.z_index = i32::MIN / 2;
            clip_to_paper(&mut first, paper);
            // 地もこのページの物なので、ページの項目の先頭に置いてから合わせる。
            first.lay_under(DisplayItem::Rect(ground));
            // 合成したページの向きは、最初の字のページの向き。字の向きは行の箱が持つ。
            if done == 0 {
                page.vertical = first.vertical;
            }
            if mixed {
                page.append_spread_page(first);
            } else {
                page.append(first);
            }
        }
        control.check()?;
        // The images and the typeset pages are composed: order them as one.
        page.sort_by_paint_order();
        Ok(LaidPage { page, warnings })
    }

    /// One fixed-layout page on its own paper: the page has the declared size of
    /// the sheet, positions are measured from its top left corner, and
    /// [`range`](Page::range) is the whole text of its chapter. A page that
    /// only shows its picture comes in the same shape. A page with neither a
    /// chapter nor a picture comes back blank. A `page_index` past the fixed
    /// pages is [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput).
    ///
    /// Use it to select and highlight text, two pages of a spread each on its
    /// own, and lay the result over the drawn spread with the
    /// [`PagePlacement`] of the page: scale by its `scale` and move to its
    /// `rect`. The fitted calls,
    /// [`BookSession::fixed_layout_single_page_typeset`] and
    /// [`BookSession::fixed_layout_spread_page_typeset`], draw the same sheet
    /// scaled into the viewport. The same settings are used as there, and
    /// errors are the same as [`BookSession::layout`].
    pub fn fixed_layout_page_typeset(
        &mut self,
        page_index: usize,
        settings: &LayoutSettings,
    ) -> Result<PageLayout> {
        self.fixed_layout_page_typeset_with(page_index, settings, LayoutControl::new())
    }

    /// [`BookSession::fixed_layout_page_typeset`] that can be cancelled and
    /// reports progress; see [`LayoutControl`].
    pub fn fixed_layout_page_typeset_with(
        &mut self,
        page_index: usize,
        settings: &LayoutSettings,
        mut control: LayoutControl<'_>,
    ) -> Result<PageLayout> {
        self.catch_panic(stringify!(fixed_layout_page_typeset), |session| {
            let settings = settings.checked()?;
            let held = session.fonts.user_font_holds();
            let Some((width, height)) = session
                .book
                .fixed_pages()
                .get(page_index)
                .map(crate::book::FixedLayoutPage::sheet_size)
            else {
                return Err(Error::invalid_input(crate::fixed_layout::PAGE_OUT_OF_RANGE));
            };
            // 画面を紙の大きさにすると、倍率は 1 で左上が原点になる。
            let laid_out = session.fixed_layout_single_page_typeset_unguarded(
                page_index,
                width,
                height,
                &settings,
                &mut control,
            )?;
            Ok(laid_out.keeping(&held))
        })
        .map(|(key, laid_out)| self.lent_page(laid_out, key))
    }

    /// Single fixed-layout page, typesetting text-only pages;
    /// see [`BookSession::fixed_layout_spread_page_typeset`]. A `page_index`
    /// past the fixed pages, or a viewport that is not positive, is
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput).
    pub fn fixed_layout_single_page_typeset(
        &mut self,
        page_index: usize,
        viewport: Size,
        settings: &LayoutSettings,
    ) -> Result<PageLayout> {
        self.fixed_layout_single_page_typeset_with(
            page_index,
            viewport,
            settings,
            LayoutControl::new(),
        )
    }

    /// [`BookSession::fixed_layout_single_page_typeset`] that can be cancelled
    /// and reports progress; see [`LayoutControl`].
    pub fn fixed_layout_single_page_typeset_with(
        &mut self,
        page_index: usize,
        viewport: Size,
        settings: &LayoutSettings,
        mut control: LayoutControl<'_>,
    ) -> Result<PageLayout> {
        self.catch_panic(stringify!(fixed_layout_single_page_typeset), |session| {
            let (viewport_width, viewport_height) = (viewport.width, viewport.height);
            let settings = settings.checked()?;
            let held = session.fonts.user_font_holds();
            let laid_out = session.fixed_layout_single_page_typeset_unguarded(
                page_index,
                viewport_width,
                viewport_height,
                &settings,
                &mut control,
            )?;
            Ok(laid_out.keeping(&held))
        })
        .map(|(key, laid_out)| self.lent_page(laid_out, key))
    }

    fn fixed_layout_single_page_typeset_unguarded(
        &mut self,
        page_index: usize,
        viewport_width: f32,
        viewport_height: f32,
        settings: &LayoutSettings,
        control: &mut LayoutControl<'_>,
    ) -> Result<LaidPage> {
        control.check()?;
        let book = self.book.clone();
        let Some(fixed) = book.fixed_pages().get(page_index) else {
            return Err(Error::invalid_input(crate::fixed_layout::PAGE_OUT_OF_RANGE));
        };
        if !(viewport_width.is_finite() && viewport_width > 0.0)
            || !(viewport_height.is_finite() && viewport_height > 0.0)
        {
            return Err(Error::invalid_input(crate::fixed_layout::EMPTY_VIEWPORT));
        }
        let (pw, ph) = fixed.sheet_size();
        let scale = (viewport_width / pw).min(viewport_height / ph);
        let (w, h) = (pw * scale, ph * scale);
        let spread = FixedSpread {
            placements: vec![PagePlacement {
                page_index,
                rect: Rect::new(
                    (viewport_width - w) / 2.0,
                    (viewport_height - h) / 2.0,
                    w,
                    h,
                ),
                side: PageSpreadSide::Center,
                scale,
            }],
        };
        self.fixed_layout_spread_page_typeset_unguarded(
            &spread,
            viewport_width,
            viewport_height,
            settings,
            control,
        )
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
    /// scrolling. Errors are the same as [`BookSession::layout`].
    pub fn layout_chapter_scroll(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        mode: ScrollMode,
    ) -> Result<PageLayout> {
        self.layout_chapter_scroll_with(chapter_index, settings, mode, LayoutControl::new())
    }

    /// [`BookSession::layout_chapter_scroll`] that can be cancelled and reports
    /// progress; see [`LayoutControl`]. The chapter is the only one reported.
    pub fn layout_chapter_scroll_with(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        mode: ScrollMode,
        mut control: LayoutControl<'_>,
    ) -> Result<PageLayout> {
        self.catch_panic(stringify!(layout_chapter_scroll), |session| {
            let settings = settings.checked()?;
            let held = session.fonts.user_font_holds();
            let laid_out = session.layout_chapter_scroll_unguarded(
                chapter_index,
                &settings,
                mode,
                control.token(),
            )?;
            control.report(1, 1, chapter_index);
            control.check()?;
            Ok(laid_out.keeping(&held))
        })
        .map(|(key, laid_out)| self.lent_page(laid_out, key))
    }

    fn layout_chapter_scroll_unguarded(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
        mode: ScrollMode,
        cancel: Option<&CancelToken>,
    ) -> Result<LaidPage> {
        let dictionaries = self.fonts.dictionaries();
        let shared = &layout::RunShared::for_call(cancel, Arc::clone(&dictionaries))
            .with_ceilings(self.ceilings);
        let vertical = match settings.writing_mode {
            Some(WritingMode::Vertical) => true,
            Some(WritingMode::Horizontal) => false,
            None => self.book.is_vertical(),
        };
        let (screen, sheet) = layout::screen_geometry(&self.book, settings, vertical, shared);
        if mode == ScrollMode::Stacked {
            let shared = &layout::RunShared::for_call(cancel, Arc::clone(&dictionaries))
                .with_ceilings(self.ceilings)
                .with_stylesheet(sheet)
                .continuous();
            let chapter = self.layout_chapter_unguarded(chapter_index, settings, shared)?;
            return Ok(LaidPage {
                page: merge_scroll_pages(
                    chapter.pages,
                    chapter_index,
                    settings,
                    screen,
                    vertical,
                    true,
                ),
                warnings: chapter.warnings,
            });
        }
        let mut strip = settings.clone();
        // One very long strip along the flow axis. 2M px keeps
        // f32 coordinate precision sub-pixel while covering
        // chapters far beyond typical size.
        if vertical {
            strip.page_width = 2_000_000.0;
        } else {
            strip.page_height = 2_000_000.0;
        }
        // 本の CSS が指定できる字の大きさは、帯でなく元のページで決める。
        let shared = &layout::RunShared::for_call(cancel, dictionaries)
            .with_ceilings(self.ceilings)
            .with_font_size_cap(settings.page_width.max(settings.page_height))
            .with_geometry(screen)
            .with_viewport(settings.page_width, settings.page_height)
            .with_stylesheet(sheet)
            .continuous();
        let chapter = self.layout_chapter_unguarded(chapter_index, &strip, shared)?;
        Ok(LaidPage {
            page: merge_scroll_pages(
                chapter.pages,
                chapter_index,
                settings,
                screen,
                vertical,
                false,
            ),
            warnings: chapter.warnings,
        })
    }
}

/// 範囲の外の章の番号を頼まれたときの誤り。空のページを返さない。
fn chapter_out_of_range(chapter_index: usize, chapters: usize) -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        format!("chapter index {chapter_index} is out of range (the book has {chapters} chapters)"),
    )
}

/// 画像にできなかったものの知らせ。
pub(crate) fn image_warnings(
    chapter_index: usize,
    names: &std::collections::BTreeSet<(ImageProblem, String)>,
) -> impl Iterator<Item = LayoutWarning> + '_ {
    names.iter().map(move |(problem, name)| {
        let (kind, message) = match problem {
            ImageProblem::Unreadable => (
                LayoutWarningKind::ImageUnreadable,
                format!("chapter {chapter_index}: {name} cannot be used as an image"),
            ),
            ImageProblem::OverLimit => (
                LayoutWarningKind::LimitReached(Limit::Svg),
                format!("chapter {chapter_index}: {name} is over a limit for an SVG and is not drawn"),
            ),
            ImageProblem::TextLeftOut => (
                LayoutWarningKind::LimitReached(Limit::SvgText),
                format!("chapter {chapter_index}: the text of {name} is not drawn, as it is over the limit for an SVG"),
            ),
            ImageProblem::FacesLeftOut => (
                LayoutWarningKind::LimitReached(Limit::SvgText),
                format!("chapter {chapter_index}: some fonts of the book are not used for the text of SVG images, as their copies are over the limit"),
            ),
        };
        LayoutWarning {
            kind,
            chapter_index: Some(chapter_index),
            message,
        }
    })
}

/// 章が上限で途中までになったときの知らせ。
pub(crate) fn resource_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::ResourceFailed,
        chapter_index: Some(chapter_index),
        message: format!("chapter {chapter_index}: a part of the book it uses could not be read"),
    }
}

/// どの字体にも無い字があった章の知らせ。文字体系ごとの字の種類の数を書く。
fn glyphs_warning(
    chapter_index: usize,
    missing: &std::collections::BTreeSet<char>,
) -> Option<LayoutWarning> {
    use unicode_script::{Script, UnicodeScript as _};
    if missing.is_empty() {
        return None;
    }
    let mut scripts = std::collections::BTreeMap::<&str, usize>::new();
    for c in missing {
        let name = match c.script() {
            Script::Common => "symbols, emoji and punctuation",
            Script::Inherited => "combining marks",
            Script::Unknown => "private use and unassigned",
            script => script.full_name(),
        };
        *scripts.entry(name).or_default() += 1;
    }
    let list = scripts
        .iter()
        .map(|(name, n)| format!("{name}: {n}"))
        .collect::<Vec<_>>()
        .join("; ");
    Some(LayoutWarning {
        kind: LayoutWarningKind::GlyphsMissing,
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index}: no font has some of its characters \
             (number of different characters by script: {list})"
        ),
    })
}

fn match_work_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::SelectorMatching),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index} used up the work allowed for matching CSS selectors \
             ({} steps): the rules that were not matched yet do not apply",
            crate::css::MAX_MATCH_WORK_PER_CHAPTER
        ),
    }
}

fn left_out_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::StyleRules),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index} has style rules past a limit of reading CSS: \
             they do not apply"
        ),
    }
}

fn chapter_cut_off_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::DisplayItems),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index} has more than {} elements and pieces of text: \
             the rest of the chapter is not read",
            crate::html::MAX_CHAPTER_NODES
        ),
    }
}

fn base_left_out_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::BaseReferences),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index} has a <base> past a limit: its references are \
             resolved from the chapter itself"
        ),
    }
}

fn background_layers_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::BackgroundLayers),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index}: a box has more than {} background layers: \
             the ones past the limit are not drawn",
            crate::css::MAX_BACKGROUND_LAYERS
        ),
    }
}

fn gradient_stops_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::GradientStops),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index}: a gradient has more than {} colour stops: \
             the ones in the middle past the limit are left out",
            crate::css::MAX_GRADIENT_STOPS
        ),
    }
}

fn counter_names_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::CounterNames),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index} uses more counter names than are kept: \
             the ones past the limit are not made and read as 0"
        ),
    }
}

fn table_slots_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::TableSlots),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index}: a table has more than {} grid slots: its borders are \
             drawn cell by cell and cells may overlap",
            layout::MAX_TABLE_SLOTS
        ),
    }
}

fn table_columns_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::TableColumns),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index}: a table row has more than {} columns: the cells past \
             them go on in another row",
            crate::html::MAX_COLUMNS
        ),
    }
}

fn math_glyphs_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::MathGlyphs),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index} reached a limit on the parts and lines of MathML: formulas \
             are drawn more plainly, and the text is laid out in full"
        ),
    }
}

fn glyph_bounds_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::LimitReached(Limit::GlyphBounds),
        chapter_index: Some(chapter_index),
        message: format!(
            "chapter {chapter_index} reached the limit on the work of measuring the outlines of \
             a CFF font: formulas are set as with a font that has no math table, punctuation of \
             the book's fonts is spaced by the language and that of other fonts is narrowed, and \
             the text is laid out in full"
        ),
    }
}

/// 章が引いた本の字体の面を、読めなかった。
fn broken_face_warning(chapter_index: usize) -> LayoutWarning {
    LayoutWarning {
        kind: LayoutWarningKind::ResourceFailed,
        chapter_index: Some(chapter_index),
        message: format!("a font of the book could not be read in chapter {chapter_index}"),
    }
}

fn cut_warning(chapter_index: usize, cut: Option<layout::LayoutCeiling>) -> Option<LayoutWarning> {
    let cut = cut?;
    let (limit, message) = match cut {
        layout::LayoutCeiling::DisplayItems(n) => (
            Limit::DisplayItems,
            format!(
                "chapter {chapter_index} was cut at the display item limit ({n} items): \
             the rest of the chapter is dropped"
            ),
        ),
        layout::LayoutCeiling::Pages(n) => (
            Limit::Pages,
            format!(
                "chapter {chapter_index} was cut at the page limit ({n} pages): \
             the rest of the chapter is dropped"
            ),
        ),
        layout::LayoutCeiling::BlockItems(n) => (
            Limit::BlockItems,
            format!(
                "chapter {chapter_index} had a block cut at the limit on the items one block \
             can make ({n} items): the rest of that block is dropped, and the rest of \
             the chapter is laid out"
            ),
        ),
        layout::LayoutCeiling::PositionedBoxes(n) => (
            Limit::PositionedBoxes,
            format!(
                "chapter {chapter_index} reached the limit on the positioned boxes of one sheet \
             ({n} boxes): the boxes after that stay in the flow of the text"
            ),
        ),
        layout::LayoutCeiling::GlyphAllowance(n) => (
            Limit::GlyphAllowance,
            format!(
                "chapter {chapter_index} used up the allowance for glyphs that a font makes beyond \
             one per character ({n} glyphs): a font that makes more was set aside for the words \
             that came after, and the text is laid out in full"
            ),
        ),
    };
    Some(LayoutWarning {
        kind: LayoutWarningKind::LimitReached(limit),
        chapter_index: Some(chapter_index),
        message,
    })
}

/// Register the fonts a book embeds and make the aliases that turn its CSS
/// family names into the names the font database knows them by. Called when a
/// session is made, so a book opened by [`open`](crate::open) or
/// [`OpenOptions::open`](crate::OpenOptions::open) (or for another engine) is
/// typeset with its own fonts.
///
/// Every font is registered under a name of its own, made from its bytes: two
/// books that embed different fonts under the same family name do not share a
/// face, and a family the user loaded does not stand in for a book's font.
/// 1 冊が持てる字体の面の数の上限。
const MAX_BOOK_FACES: usize = 4096;

/// 1 冊の面の範囲の数の合計の上限。
const MAX_BOOK_RANGES: usize = 262_144;

/// 本の字体を登録した結果。
pub(crate) struct BookAliases {
    pub(crate) aliases: Vec<FontAlias>,
    /// 読み直せば読めるかもしれない読み方でなく、壊れていて読めなかった字体がある。
    pub(crate) broken: bool,
    /// `@font-face` の宣言か範囲を数の上限で落とした、最初のシートの名前。
    pub(crate) cut: Option<String>,
    /// ほどいた後の合計の上限で字体を落とした、最初のシートの名前。
    pub(crate) over: Option<String>,
}

pub(crate) fn register_book_fonts(
    fonts: &Fonts,
    book: &Book,
    lease: &mut FontLease,
) -> Result<BookAliases> {
    let mut aliases: Vec<FontAlias> = Vec::new();
    let mut cut: Option<String> = None;
    let mut ranges = 0usize;
    let mut over: Option<String> = None;
    // ほどいた後の合計は、登録の順に頭の値を足して数える。組む順で結果が変わらない。
    let limit = book.expanded_font_limit();
    let mut expanded = 0usize;
    let mut fits: HashMap<FontKey, bool> = HashMap::new();
    let mut reads = book::ReadNotes::default();
    let mut broken = false;
    if book.font_hrefs().next().is_none() {
        return Ok(BookAliases {
            aliases,
            broken: false,
            cut,
            over: None,
        });
    }
    // Fonts that could not be read: tried once for this book.
    let mut unreadable = std::collections::HashSet::new();
    // The key reads every byte of a font, so it is made once per font file of the book.
    let mut keys: std::collections::HashMap<String, FontKey> = std::collections::HashMap::new();
    // 同じ面の宣言は 1 つにまとめる。鍵は面の中身で、値は `aliases` の番号。
    let mut known: HashMap<AliasKey, usize> = HashMap::new();
    for (css_href, css_text) in book.css_files() {
        if book.font_orders.skipped.contains(css_href.as_str()) {
            continue;
        }
        let (faces, faces_cut) = StyleSheet::font_faces_and_cut(css_text);
        if faces_cut {
            cut.get_or_insert_with(|| css_href.clone());
        }
        for face in &faces {
            // `src` は書かれた順に試し、読めない物と無い物は次へ進む。
            let mut registered = None;
            let mut failed = false;
            for src in std::iter::once(&face.src).chain(&face.other_srcs) {
                // 読み込みで名前に置き換えた `data:` の字体は、名前で本の字体を引く。
                let path = if crate::data_url::is_name(src) {
                    src.clone()
                } else if crate::book::is_data_url(src) || src.contains("://") {
                    continue;
                } else {
                    book::resolve_href(css_href, src)
                };
                let Some(bytes) = reads.take(book.font_bytes(&path)) else {
                    if let Some(error) = reads.retry.take() {
                        return Err(error);
                    }
                    continue;
                };
                let key = *keys.entry(path).or_insert_with_key(|_| font_key(&bytes));
                if unreadable.contains(&key) {
                    failed = true;
                    continue;
                }
                let fit = *fits.entry(key).or_insert_with(|| {
                    let total = expanded.saturating_add(expanded_limit(&bytes));
                    let fit = total <= limit;
                    if fit {
                        expanded = total;
                    }
                    fit
                });
                if !fit {
                    over.get_or_insert_with(|| css_href.clone());
                    continue;
                }
                // 範囲を持ち、太さと傾きも書いた面は、読む前に選び分けられる。
                let declared = match (face.weight, face.italic) {
                    (Some(weight), Some(italic))
                        if !face.weight_auto
                            && !face.unicode_ranges.is_empty()
                            && face.other_srcs.is_empty() =>
                    {
                        Some((weight, italic))
                    }
                    _ => None,
                };
                match register_book_font(fonts, key, &bytes, lease, declared) {
                    Some(font) => {
                        registered = Some(font);
                        break;
                    }
                    None => {
                        failed = true;
                        unreadable.insert(key);
                    }
                }
            }
            let Some(font) = registered else {
                // どの `src` でも面ができず、読めない字体があった宣言は、知らせる。
                broken |= failed;
                continue;
            };
            // Descriptors win over the file's own metadata:
            // CSS font matching is defined on descriptors.
            let declared = face.weight.unwrap_or(font.weight);
            // 太さを宣言していない（`auto`、`normal` を含む）可変の字体は、軸の範囲を宣言として扱う。
            let axis = if face.weight_auto {
                fonts.weight_axis(&font)
            } else {
                None
            };
            let (weight, weight_max) = match axis {
                Some((lo, hi)) if lo <= hi => (lo, hi),
                _ => (declared, face.weight_max.unwrap_or(declared)),
            };
            let alias = FontAlias {
                family: face.family.to_ascii_lowercase(),
                weight,
                weight_max,
                italic: face.italic.unwrap_or(font.italic),
                actual: font.internal,
                lazy: font.lazy.is_some(),
                // 空の並びは、面ごとに確保しない。
                unicode_ranges: match face.unicode_ranges.as_slice() {
                    [] => Arc::default(),
                    ranges => ranges.into(),
                },
                declared: Vec::new(),
            };
            // 番号の無い宣言は、どの順にも無い。
            let declared = book.font_orders.declarations.get(css_href, face);
            let at = match known.entry(AliasKey::of(&alias)) {
                Entry::Occupied(known) => *known.get(),
                Entry::Vacant(_)
                    if aliases.len() >= MAX_BOOK_FACES
                        || ranges + alias.unicode_ranges.len() > MAX_BOOK_RANGES =>
                {
                    cut.get_or_insert_with(|| css_href.clone());
                    continue;
                }
                Entry::Vacant(new) => {
                    ranges += alias.unicode_ranges.len();
                    aliases.push(alias);
                    *new.insert(aliases.len() - 1)
                }
            };
            if let Some(declared) = declared {
                if !aliases[at].declared.contains(&declared) {
                    aliases[at].declared.push(declared);
                }
            }
        }
    }
    crate::chapter_fonts::put_later_first(&mut aliases, &book.font_orders.book);
    Ok(BookAliases {
        aliases,
        broken: broken || reads.broken,
        cut,
        over,
    })
}

/// [`FontAlias`] の、宣言の控えを除いた中身。
#[derive(PartialEq, Eq, Hash)]
struct AliasKey(String, u16, u16, bool, String, Arc<[(u32, u32)]>);

impl AliasKey {
    fn of(alias: &FontAlias) -> Self {
        Self(
            alias.family.clone(),
            alias.weight,
            alias.weight_max,
            alias.italic,
            alias.actual.clone(),
            alias.unicode_ranges.clone(),
        )
    }
}

/// One font of a book in the database: the registration that exists, or a new
/// one. The lease borrows it once, however many `@font-face` rules name it. A
/// font that cannot be read (IDPF/XOR-obfuscated, corrupt, a WOFF that does
/// not expand) is skipped silently and the text falls back to the other fonts.
fn register_book_font(
    fonts: &Fonts,
    key: FontKey,
    bytes: &Arc<Vec<u8>>,
    lease: &mut FontLease,
    declared: Option<(u16, bool)>,
) -> Option<BookFont> {
    let mut font = if lease.holds(&key) {
        fonts.book_font(key)?
    } else {
        let font = match (fonts.acquire_book_font(key), declared) {
            (Some(known), _) => known,
            (None, Some((weight, italic))) if can_wait(bytes) => {
                fonts.add_lazy_book_font(key, Arc::clone(bytes), weight, italic)
            }
            (None, _) => {
                // A plain font is shared with the book, not copied; a WOFF file is
                // kept compressed in the book and expanded here.
                let sfnt = if bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2") {
                    Arc::new(expand(bytes)?)
                } else {
                    Arc::clone(bytes)
                };
                fonts.add_book_font(key, sfnt)?
            }
        };
        lease.add(key);
        #[cfg(test)]
        crate::book::fault::check("font_registered");
        font
    };
    // 宣言に無い指定は字体から読むので、遅らせた字体はここでほどく。
    if let (None, Some(lazy)) = (declared, &font.lazy) {
        (font.weight, font.italic) = lazy.metadata()?;
    }
    Some(font)
}

#[cfg(test)]
mod tests {
    use crate::book::{BookParts, ChapterPart};
    /// 表示できない章の知らせは、日本語の文なので、設定の既定の言語や OS の言語に関わらず日本語の字体で組む。
    #[test]
    fn the_unavailable_notice_is_laid_out_in_japanese() {
        use crate::font_order::{HanForm, Os};
        use crate::layout::book_language_tests::{expected_family, first_han_family};
        let notice = unavailable_notice(&BookParts::default().into_book());
        for os in [Os::Unix, Os::Windows, Os::Macos] {
            for (locale, default) in [
                ("ko", Some("ko")),
                ("zh-CN", Some("zh-TW")),
                ("zh-CN", None),
            ] {
                assert_eq!(
                    first_han_family(&notice, os, locale, default),
                    expected_family(os, HanForm::Ja),
                    "{os:?} {locale} {default:?}"
                );
            }
        }
    }

    use super::*;
    use crate::book::fault;
    use crate::fuzz_tests::engine_without_fonts;
    use crate::ErrorKind;

    const TEST_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
    /// `the_key_is_a_fixed_number` が求める値。
    #[cfg(all(feature = "hyphenation-en", not(feature = "complex-scripts")))]
    const FIXED_KEY: u64 = 0x510e_be7e_7661_fe2e;
    /// 同梱の英語の型を切ったときの値。
    #[cfg(all(not(feature = "hyphenation-en"), not(feature = "complex-scripts")))]
    const FIXED_KEY: u64 = 0xe07c_548e_ba1a_d04b;
    #[cfg(all(feature = "hyphenation-en", feature = "complex-scripts"))]
    const FIXED_KEY: u64 = 0xfe29_37f6_3813_56a4;
    #[cfg(all(not(feature = "hyphenation-en"), feature = "complex-scripts"))]
    const FIXED_KEY: u64 = 0x189d_88f6_fa74_1e37;

    /// テスト用の字体を、字の幅を `percent` % にし、家族名を `family`（15 文字）に変えて作る。
    /// 同じ家族名で幅の違う 2 つの字体は、家族名だけで引くと取り違える。
    fn font_with_widths(family: &str, percent: u32) -> Vec<u8> {
        assert_eq!(family.len(), "HayateTestSerif".len());
        let mut font = TEST_FONT.to_vec();
        let old = "HayateTestSerif";
        let utf16 =
            |name: &str| -> Vec<u8> { name.encode_utf16().flat_map(u16::to_be_bytes).collect() };
        for (from, to) in [
            (old.as_bytes().to_vec(), family.as_bytes().to_vec()),
            (utf16(old), utf16(family)),
        ] {
            let mut at = 0;
            while let Some(found) = font[at..].windows(from.len()).position(|w| w == from) {
                font[at + found..at + found + from.len()].copy_from_slice(&to);
                at += found + from.len();
            }
        }
        // `hmtx` の前進幅（4 バイトずつの組の先頭の 2 バイト）を変える。
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        let (offset, length) = (0..tables)
            .find_map(|i| {
                let record = &font[12 + 16 * i..28 + 16 * i];
                (&record[..4] == b"hmtx").then(|| {
                    let word = |at: usize| {
                        u32::from_be_bytes([
                            record[at],
                            record[at + 1],
                            record[at + 2],
                            record[at + 3],
                        ]) as usize
                    };
                    (word(8), word(12))
                })
            })
            .expect("hmtx");
        for metric in font[offset..offset + length].as_chunks_mut::<4>().0 {
            let advance = u32::from(u16::from_be_bytes([metric[0], metric[1]]));
            let scaled = (advance * percent / 100).min(u32::from(u16::MAX)) as u16;
            metric[..2].copy_from_slice(&scaled.to_be_bytes());
        }
        font
    }

    /// 本に字体を埋め込む。CSS の家族名は `css_family`。
    fn book_with_font(css_family: &str, font: Vec<u8>, text: &str) -> Book {
        let mut book = BookParts {
            title: "t".to_string(),
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body><p class=\"e\">{text}</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css: format!("p.e {{ font-family: {css_family}; }}"),
            css_files: vec![(
                "s.css".to_string(),
                format!(
                    "@font-face {{ font-family: \"{css_family}\"; src: url(f.ttf); }} \
                     p.e {{ font-family: {css_family}; }}"
                ),
            )],
            ..Default::default()
        };
        book.fonts.insert("f.ttf".to_string(), Arc::new(font));
        book.into_book()
    }

    /// [`book_with_font`] の字体の名前を `name` にする。読み取りの失敗は名前で仕込むので、仕込む
    /// テストは、ほかのテストの本と違う名前を使う。
    fn rename_book_font(book: &mut Book, name: &str) -> String {
        let font = book.fonts.remove("f.ttf").unwrap();
        book.fonts.insert(name.to_string(), font);
        for (_, css) in &mut book.css_files {
            *css = css.replace("url(f.ttf)", &format!("url({name})"));
        }
        name.to_string()
    }

    fn settings() -> LayoutSettings {
        LayoutSettings {
            page_width: 600.0,
            page_height: 800.0,
            margin: Some(50.0),
            font_size: 40.0,
            ..LayoutSettings::default()
        }
    }

    fn many_chapters(count: usize) -> Book {
        let mut book = BookParts::default();
        for i in 0..count {
            book.chapters.push(ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: format!(
                    "<html><body><p>{i} 回目の章の本文です。{}</p></body></html>",
                    "章を次に組む。".repeat(120)
                )
                .into(),
                linear: true,
                ..Default::default()
            });
        }
        book.into_book()
    }

    /// 組んだページと、その字の画像。
    fn laid_and_drawn(engine: &Engine, book: &Book) -> (String, Vec<Vec<u8>>) {
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings())
            .unwrap()
            .pages;
        let images = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) => engine
                    .fonts()
                    .glyph_image(crate::Glyph::new(glyph), 1.0)
                    .unwrap()
                    .map(|image| image.data().to_vec()),
                _ => None,
            })
            .collect();
        (format!("{pages:?}"), images)
    }

    /// リポジトリの字体だけを持つ本。システムの字体を使わないので、どの機械でも同じ結果になる。
    fn release_book() -> (usize, Book) {
        const SERIF: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        (
            12,
            many_chapters_with_font(12, "HayateTestSerif", SERIF.to_vec()),
        )
    }

    fn release_engine(threads: usize) -> Engine {
        Engine::builder()
            .system_fonts(false)
            .max_layout_threads(threads)
            .build()
    }

    #[test]
    fn releasing_memory_empties_the_caches_and_keeps_the_results() {
        for threads in [1, 3] {
            let engine = release_engine(threads);
            let (_, book) = release_book();
            // 本の字体は、開いている間は同じ番号で、覚えも残る。
            let _open = engine.session(book.clone()).unwrap();
            let before = laid_and_drawn(&engine, &book);
            assert!(!before.1.is_empty());
            let held = engine.stats();
            assert!(held.glyph_cache_images > 0);
            // 1 スレッドでは主の字体の仕組みが面を読み、並列では働き手が読んで休む。
            if threads == 1 {
                assert!(engine.fonts.lock().system.face_count() > 0);
            } else {
                assert!(held.layout_workers > 0);
            }

            engine.release_memory();
            let held = engine.stats();
            assert_eq!(
                (
                    held.glyph_cache_images,
                    held.glyph_cache_bytes,
                    held.layout_workers
                ),
                (0, 0, 0)
            );
            assert_eq!(engine.fonts.lock().system.face_count(), 0);
            assert_eq!(laid_and_drawn(&engine, &book), before, "{threads} threads");
        }
    }

    /// 組版の進みの知らせの中からも、ほかのスレッドが組んで描いている間も呼べる。
    #[test]
    fn releasing_memory_while_laying_out_and_drawing_is_safe() {
        for threads in [1, 3] {
            let engine = release_engine(threads);
            let (chapters, book) = release_book();
            let _open = engine.session(book.clone()).unwrap();
            let want = laid_and_drawn(&engine, &book);
            let mut released = 0;
            let control = LayoutControl::new().on_progress(|_| {
                engine.release_memory();
                released += 1;
            });
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout_with(&settings(), control)
                .unwrap()
                .pages;
            assert_eq!(released, chapters, "{threads} threads");
            // 借りている間に手放したので、働き手は戻さない。
            assert_eq!(engine.stats().layout_workers, 0, "{threads} threads");
            assert_eq!(format!("{pages:?}"), want.0, "{threads} threads");

            let done = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !done.load(std::sync::atomic::Ordering::Relaxed) {
                        engine.release_memory();
                        std::thread::yield_now();
                    }
                });
                let results: Vec<_> = (0..3).map(|_| laid_and_drawn(&engine, &book)).collect();
                done.store(true, std::sync::atomic::Ordering::Relaxed);
                assert!(results.iter().all(|got| *got == want), "{threads} threads");
            });
        }
    }

    /// 外した利用者の字体で組んだページは、手放した後も同じ字で描ける。
    #[test]
    fn a_page_of_a_removed_font_draws_after_releasing_memory() {
        const SERIF: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        let mut engine = release_engine(1);
        let family = engine
            .load_user_font_bytes(SERIF)
            .unwrap()
            .families
            .remove(0);
        let pages = engine
            .session(many_chapters(1))
            .unwrap()
            .layout(&settings())
            .unwrap()
            .pages;
        let fonts = engine.fonts().clone();
        let draw = || -> Vec<Vec<u8>> {
            pages[0]
                .items
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(glyph) => fonts
                        .glyph_image(crate::Glyph::new(glyph), 1.0)
                        .unwrap()
                        .map(|image| image.data().to_vec()),
                    _ => None,
                })
                .collect()
        };
        let before = draw();
        assert!(!before.is_empty());
        assert!(engine.remove_user_font(&family));
        fonts.release_memory();
        assert_eq!(engine.stats().glyph_cache_images, 0);
        assert_eq!(draw(), before);
    }

    /// 章ごとに違う CSS を持つ、`count` 章の本。
    fn distinct_css_book(count: usize) -> Book {
        let mut book = BookParts::default();
        for i in 0..count {
            book.chapters.push(ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: format!("<html><body><p class=\"a{i}\">{i}</p></body></html>").into(),
                linear: true,
                ..Default::default()
            });
            book.chapter_css
                .push(Some(format!(".a{i} {{ color: red }}").into()));
        }
        book.into_book()
    }

    fn sized(font_size: f32) -> LayoutSettings {
        LayoutSettings {
            font_size,
            ..settings()
        }
    }

    #[test]
    fn a_whole_book_layout_keeps_single_use_sheets_only_when_they_all_fit() {
        let mut session = Engine::new().session(distinct_css_book(40)).unwrap();
        session.layout(&settings()).unwrap();
        let sheets = |session: &BookSession| {
            let sheets = &session.book().sheets;
            (sheets.len(), sheets.parsed())
        };
        let (kept, parsed) = sheets(&session);
        assert!(kept <= 2, "{kept}");
        session.layout_chapter(3, &sized(30.0)).unwrap();
        session.layout_chapter(3, &sized(31.0)).unwrap();
        assert_eq!(sheets(&session), (kept + 1, parsed + 1));

        let mut session = Engine::new().session(distinct_css_book(8)).unwrap();
        session.layout(&settings()).unwrap();
        let first = sheets(&session);
        session.layout(&sized(30.0)).unwrap();
        assert_eq!(sheets(&session), first);
    }

    /// 本の字体は複製しても共有され、字体のデータベースもそのバイト列を共有する（コピーしない）。
    #[test]
    fn a_book_font_is_shared_by_clones_and_by_the_font_database() {
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "abc");
        let copy = book.clone();
        let original = &book.fonts["f.ttf"];
        assert!(Arc::ptr_eq(original, &copy.fonts["f.ttf"]));
        assert_eq!(format!("{:?}", book.fonts), format!("{:?}", copy.fonts));
        assert_eq!(**original, *copy.fonts["f.ttf"]);

        let engine = Engine::new();
        let before = Arc::strong_count(original);
        let session = engine.session(copy).unwrap();
        // 字体のデータベースが、同じバイト列を持っている。
        assert!(
            Arc::strong_count(original) > before,
            "the database copied the font"
        );
        drop(session);
    }

    /// 組んだページを、字体の番号（`Engine` ごとに違う）の代わりに、字体につけた家族名で書いた文字列にする。
    fn with_family_names(fonts: &Fonts, pages: &[Page]) -> String {
        let mut pages = pages.to_vec();
        let mut families = Vec::new();
        let state = fonts.lock();
        for page in &mut pages {
            for item in &mut page.items {
                if let DisplayItem::Glyph(glyph) = item {
                    let family = state
                        .system
                        .db()
                        .face(glyph.font_id.0)
                        .map(|face| face.families[0].0.clone())
                        .expect("the face of a placed glyph is in the database");
                    families.push(family);
                    glyph.font_id = crate::FontId(fontdb::ID::dummy());
                }
            }
        }
        format!("{pages:?}{families:?}")
    }

    /// 字体の幅だけが違う同じ家族名の本を、同じ `Engine` で続けて開く。
    /// 2 冊目は、新しい `Engine` で組んだ結果と同じになる。
    #[test]
    fn a_second_book_is_laid_out_as_on_a_new_engine() {
        let text = "the quick brown fox jumps over the lazy dog. ".repeat(40);
        let first = book_with_font("EmbA", font_with_widths("HayateSwapFont_", 60), &text);
        let second = book_with_font("EmbB", font_with_widths("HayateSwapFont_", 140), &text);
        let alone_engine = Engine::new();
        let alone = alone_engine
            .session(second.clone())
            .unwrap()
            .layout(&settings())
            .unwrap();
        let engine = Engine::new();
        let before = engine.session(first).unwrap().layout(&settings()).unwrap();
        let after = engine.session(second).unwrap().layout(&settings()).unwrap();
        assert_ne!(
            before.pages.len(),
            alone.pages.len(),
            "the two fonts differ"
        );
        assert_eq!(after.pages.len(), alone.pages.len());
        assert_eq!(
            with_family_names(engine.fonts(), &after.pages),
            with_family_names(alone_engine.fonts(), &alone.pages)
        );
    }

    /// 利用者が足した字体と同じ家族名を本が埋め込んでも、本は自分の字体で組まれる。
    #[test]
    fn a_book_font_wins_over_a_user_font_of_the_same_family() {
        let text = "the quick brown fox jumps over the lazy dog. ".repeat(40);
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 140), &text);
        let alone_engine = Engine::new();
        let alone = alone_engine
            .session(book.clone())
            .unwrap()
            .layout(&settings())
            .unwrap();
        let mut engine = Engine::new();
        let user = engine
            .load_user_font_bytes(&font_with_widths("HayateSwapFont_", 60))
            .unwrap();
        assert_eq!(user.families, ["HayateSwapFont_"]);
        let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
        assert_eq!(
            with_family_names(engine.fonts(), &laid.pages),
            with_family_names(alone_engine.fonts(), &alone.pages)
        );
    }

    /// 本の字体の内部の名前は、利用者に見せる家族名の一覧に出ない。利用者の字体は出る。
    #[test]
    fn the_internal_names_of_book_fonts_are_not_listed() {
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "abc");
        let mut engine = Engine::new();
        let before = engine.available_font_families();
        let _session = engine.session(book).unwrap();
        assert_eq!(engine.available_font_families(), before);
        assert!(engine
            .fonts
            .lock()
            .system
            .db()
            .faces()
            .any(|face| face.families[0]
                .0
                .starts_with(crate::fonts::BOOK_FAMILY_PREFIX)));
        engine
            .load_user_font_bytes(&font_with_widths("HayateUserFont_", 100))
            .unwrap();
        assert!(engine
            .available_font_families()
            .contains(&"HayateUserFont_".to_string()));
        assert!(engine
            .available_font_families()
            .iter()
            .all(|name| !name.starts_with(crate::fonts::BOOK_FAMILY_PREFIX)));
    }

    /// 同じ中身の字体は、何冊の本が使っても面を 1 つだけ登録する。読めない字体は登録しない。
    #[test]
    fn a_font_is_registered_once_and_an_unreadable_one_not_at_all() {
        let engine = Engine::new();
        let font = font_with_widths("HayateSwapFont_", 100);
        let faces = |engine: &Engine| engine.fonts.lock().system.db().faces().count();
        let before = faces(&engine);
        let _a = engine
            .session(book_with_font("A", font.clone(), "abc"))
            .unwrap();
        let after_first = faces(&engine);
        assert!(after_first > before);
        let _b = engine.session(book_with_font("B", font, "abc")).unwrap();
        assert_eq!(faces(&engine), after_first, "the same font twice");
        let _c = engine
            .session(book_with_font("C", b"this is not a font".to_vec(), "abc"))
            .unwrap();
        assert_eq!(faces(&engine), after_first, "an unreadable font");
        assert_eq!(engine.fonts.lock().book_fonts.len(), 1);
    }

    /// SVG の `<text>` は、本の字体を `@font-face` の family の名前で引く。字体のファイルが持つ家族名
    /// では引かない。
    #[cfg(feature = "svg")]
    #[test]
    fn svg_text_finds_the_font_of_the_book_by_the_name_of_its_font_face() {
        let svg = |family: &str| {
            format!(
                "<html><body><svg width=\"300\" height=\"80\" xmlns=\"http://www.w3.org/2000/svg\">\
                 <text x=\"10\" y=\"50\" font-size=\"40\" font-family=\"{family}\">wide</text></svg></body></html>"
            )
        };
        // SVG は画像に描かれるので、画素を取り出して比べる。
        let render = |engine: &Engine, family: &str, font: Vec<u8>| {
            let mut book = book_with_font("Emb", font, "x");
            book.chapters[0].xhtml = svg(family).into();
            let pages = engine
                .session(book)
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages;
            pages
                .iter()
                .flat_map(|page| &page.items)
                .find_map(|item| match item {
                    DisplayItem::Image(image) => Some(image.image.decode().unwrap().data.clone()),
                    _ => None,
                })
                .expect("the SVG is an image")
        };
        let font = |width| font_with_widths("HayateSwapFont_", width);
        // 幅の違う 2 つの字体は、SVG の字を違う幅で描く。引けていれば、結果が分かれる。
        let wide = render(&Engine::new(), "Emb", font(200));
        let narrow = render(&Engine::new(), "Emb", font(50));
        assert_ne!(
            wide, narrow,
            "the SVG text did not use the font of the book"
        );
        // 大文字と小文字は分けない。
        assert_eq!(render(&Engine::new(), "'eMB'", font(200)), wide);
        // 字体のファイルの家族名では引けない（名前の無い家族と同じ）。
        assert_eq!(
            render(&Engine::new(), "HayateSwapFont_", font(200)),
            render(&Engine::new(), "NoSuchFamily", font(200))
        );
        assert_ne!(render(&Engine::new(), "NoSuchFamily", font(200)), wide);
        // SVG そのものの章でも同じく引く。
        let alone = |family: &str| {
            let mut book = book_with_font("Emb", font(200), "x");
            book.chapters[0].xhtml = format!(
                "<svg width=\"300\" height=\"80\" xmlns=\"http://www.w3.org/2000/svg\">\
                 <text x=\"10\" y=\"50\" font-size=\"40\" font-family=\"{family}\">wide</text></svg>"
            )
            .into();
            let pages = Engine::new()
                .session(book)
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages;
            pages
                .iter()
                .flat_map(|page| &page.items)
                .find_map(|item| match item {
                    DisplayItem::Image(image) => Some(image.image.decode().unwrap().data.clone()),
                    _ => None,
                })
                .expect("the SVG is an image")
        };
        assert_ne!(alone("Emb"), alone("NoSuchFamily"));
        // 固定レイアウトのページでも同じく引く。
        let fixed = |family: &str| {
            let mut book = book_with_font("Emb", font(200), "x");
            book.chapters[0].xhtml = svg(family).into();
            book.fixed_layout = true;
            let pages = Engine::new()
                .session(book)
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages;
            pages
                .iter()
                .flat_map(|page| &page.items)
                .find_map(|item| match item {
                    DisplayItem::Image(image) => Some(image.image.decode().unwrap().data.clone()),
                    _ => None,
                })
                .expect("the SVG is an image")
        };
        assert_ne!(fixed("Emb"), fixed("NoSuchFamily"));
    }

    /// `img` が指す SVG の字は、ブラウザーと同じく、本の字体を `@font-face` の family で引かない。
    #[cfg(feature = "svg")]
    #[test]
    fn an_svg_of_an_img_does_not_find_the_font_of_the_book_by_family() {
        let render = |family: &str| {
            let font = font_with_widths("HayateSwapFont_", 200);
            let mut book = book_with_font("Emb", font, "x");
            book.chapters[0].xhtml = "<html><body><img src=\"a.svg\"/></body></html>"
                .to_string()
                .into();
            let svg = format!(
                "<svg width=\"300\" height=\"80\" xmlns=\"http://www.w3.org/2000/svg\">\
                 <text x=\"10\" y=\"50\" font-size=\"40\" font-family=\"{family}\">wide</text></svg>"
            );
            book.images
                .insert("a.svg".to_string(), svg.into_bytes().into());
            let engine = Engine::new();
            let pages = engine
                .session(book)
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages;
            pages
                .iter()
                .flat_map(|page| &page.items)
                .find_map(|item| match item {
                    DisplayItem::Image(image) => Some(image.image.decode().unwrap().data.clone()),
                    _ => None,
                })
                .expect("the SVG is an image")
        };
        assert_eq!(render("Emb"), render("NoSuchFamily"));
    }

    /// SVG の字は、同じ family の面を `unicode-range` で字ごとに選ぶ。
    #[cfg(feature = "svg")]
    #[test]
    fn svg_text_takes_the_face_of_the_range_of_each_character() {
        // `faces` は宣言の順で、幅と範囲。
        let render = |faces: &[(u32, &str)], text: &str| {
            let css: String = faces
                .iter()
                .enumerate()
                .map(|(i, (_, range))| {
                    format!(
                        "@font-face {{ font-family: Two; src: url(f{i}.ttf); \
                         font-weight: 400; font-style: normal; unicode-range: {range}; }} "
                    )
                })
                .collect();
            let mut book = BookParts {
                title: "t".to_string(),
                chapters: vec![ChapterPart {
                    href: "c.xhtml".to_string(),
                    xhtml: format!(
                        "<html><body><svg width=\"300\" height=\"80\" \
                         xmlns=\"http://www.w3.org/2000/svg\"><text x=\"10\" y=\"50\" \
                         font-size=\"40\" {text}>wide</text></svg></body></html>"
                    )
                    .into(),
                    linear: true,
                    ..Default::default()
                }],
                css: "svg { font-family: Two }".to_string(),
                css_files: vec![(
                    "s.css".to_string(),
                    format!("{css}svg {{ font-family: Two }}"),
                )],
                ..Default::default()
            };
            for (i, &(width, _)) in faces.iter().enumerate() {
                book.fonts.insert(
                    format!("f{i}.ttf"),
                    Arc::new(font_with_widths("HayateSwapFont_", width)),
                );
            }
            let engine = Engine::new();
            let pages = engine
                .session(book.into_book())
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages;
            pages
                .iter()
                .flat_map(|page| &page.items)
                .find_map(|item| match item {
                    DisplayItem::Image(image) => Some(image.image.decode().unwrap().data.clone()),
                    _ => None,
                })
                .expect("the SVG is an image")
        };
        const ALL: &str = "U+0-10FFFF";
        // 名指しした時も、本文の家族を継ぐ時も同じ。
        for attr in ["font-family=\"Two\"", ""] {
            let wide = render(&[(200, ALL)], attr);
            let narrow = render(&[(50, ALL)], attr);
            let mixed = render(&[(200, ALL), (50, "U+77")], attr);
            assert_ne!(wide, narrow, "{attr:?}");
            assert_ne!(mixed, wide, "{attr:?}");
            assert_ne!(mixed, narrow, "{attr:?}");
            // 範囲の字が無い面は、何も変えない。
            assert_eq!(
                render(&[(200, ALL), (50, "U+4E00")], attr),
                wide,
                "{attr:?}"
            );
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn fonts_left_out_of_svg_text_are_told_once_for_a_chapter() {
        let font = Arc::new(font_with_widths("HayateSwapFont_", 100));
        let svg = "<svg width=\"300\" height=\"80\" xmlns=\"http://www.w3.org/2000/svg\">\
                   <text x=\"10\" y=\"50\" font-family=\"Two\">wide</text></svg>";
        let mut book = BookParts {
            title: "t".to_string(),
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{svg}<p>a</p>{svg}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css_files: vec![(
                "s.css".to_string(),
                "@font-face { font-family: Two; src: url(f.ttf); unicode-range: U+61-7a; }"
                    .to_string(),
            )],
            ..Default::default()
        };
        book.fonts.insert("f.ttf".to_string(), font);
        let engine = Engine::new();
        let mut session = engine.session(book.into_book()).unwrap();
        crate::layout::RANGED_LIMIT.set(Some(0));
        let laid = session.layout(&settings()).unwrap();
        crate::layout::RANGED_LIMIT.set(None);
        let told = laid
            .warnings
            .iter()
            .filter(|w| w.kind == LayoutWarningKind::LimitReached(Limit::SvgText))
            .count();
        assert_eq!(told, 1, "{:?}", laid.warnings);
    }

    /// `svg` の字のための一覧が持つ範囲の数は、範囲で分けた面の数に比例する（先の面の範囲を面ごとに
    /// 写して持たない）。
    #[cfg(feature = "svg")]
    #[test]
    fn the_svg_font_list_holds_ranges_in_proportion_to_the_faces() {
        let font = Arc::new(font_with_widths("HayateSwapFont_", 100));
        for faces in [32usize, 128] {
            let css: String = (0..faces)
                .map(|face| {
                    let ranges: Vec<String> = (0..48)
                        .map(|at| format!("U+{:x}", 0x20000 + (face * 48 + at) * 2))
                        .collect();
                    format!(
                        "@font-face {{ font-family: Two; src: url(f.ttf); \
                         unicode-range: U+77, {}; }} ",
                        ranges.join(",")
                    )
                })
                .collect();
            let mut book = BookParts {
                title: "t".to_string(),
                chapters: vec![ChapterPart {
                    href: "c.xhtml".to_string(),
                    xhtml: "<html><body><svg width=\"300\" height=\"80\" \
                            xmlns=\"http://www.w3.org/2000/svg\"><text x=\"10\" y=\"50\" \
                            font-family=\"Two\">wide</text></svg></body></html>"
                        .to_string()
                        .into(),
                    linear: true,
                    ..Default::default()
                }],
                css_files: vec![("s.css".to_string(), css)],
                ..Default::default()
            };
            book.fonts.insert("f.ttf".to_string(), Arc::clone(&font));
            let engine = Engine::new();
            let mut session = engine.session(book.into_book()).unwrap();
            crate::layout::RANGES_HELD.set(0);
            session.layout(&settings()).unwrap();
            let (held, declared) = (crate::layout::RANGES_HELD.get(), faces * 49);
            assert!(
                (declared..=declared * 3).contains(&held),
                "faces={faces} declared={declared} held={held}"
            );
        }
    }

    /// 字体を持ち、並列に組める大きさの本。
    fn many_chapters_with_font(count: usize, family: &str, font: Vec<u8>) -> Book {
        let mut book = book_with_font(family, font, "x");
        book.chapters = (0..count)
            .map(|i| ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: format!(
                    "<html><body><p class=\"e\">chapter {i} {}</p></body></html>",
                    "lorem ipsum dolor sit amet. ".repeat(250)
                )
                .into(),
                linear: true,
                ..Default::default()
            })
            .collect();
        book
    }

    fn generation(engine: &Engine) -> u64 {
        engine.fonts.lock().generation
    }

    /// 世代は、字体のデータベースに面を足したときだけ増える。
    #[test]
    fn the_generation_changes_only_when_a_face_is_added() {
        let mut engine = Engine::builder().max_layout_threads(2).build();
        let start = generation(&engine);

        // 字体を持たない本は、何冊開いても、組んでも変わらない。
        for _ in 0..3 {
            engine
                .session(many_chapters(4))
                .unwrap()
                .layout(&settings())
                .unwrap();
        }
        assert_eq!(generation(&engine), start);

        // 字体を持つ本は 1 回だけ。同じ字体の本をもう一度開いても、別の名前の本でも変わらない。
        let font = font_with_widths("HayateSwapFont_", 100);
        let _a = engine
            .session(book_with_font("A", font.clone(), "abc"))
            .unwrap();
        assert_eq!(generation(&engine), start + 1);
        let _b = engine
            .session(book_with_font("B", font.clone(), "def"))
            .unwrap();
        assert_eq!(generation(&engine), start + 1, "the same font again");

        // 読めない字体と、展開できない WOFF は面を足さない。
        let _c = engine
            .session(book_with_font("C", b"this is not a font".to_vec(), "abc"))
            .unwrap();
        let _d = engine
            .session(book_with_font("D", b"wOFFnot really".to_vec(), "abc"))
            .unwrap();
        assert_eq!(generation(&engine), start + 1, "unreadable fonts");

        // 別の字体は面を足す。
        let _e = engine
            .session(book_with_font(
                "E",
                font_with_widths("HayateSwapFont_", 140),
                "abc",
            ))
            .unwrap();
        assert_eq!(generation(&engine), start + 2);

        // 利用者の字体も、足したときだけ。同じ字体をもう一度足しても、読めない字体でも変わらない。
        let user = font_with_widths("HayateUserFont_", 100);
        engine.load_user_font_bytes(&user).unwrap();
        assert_eq!(generation(&engine), start + 3);
        engine.load_user_font_bytes(&user).unwrap();
        assert!(engine.load_user_font_bytes(b"not a font").is_err());
        assert_eq!(generation(&engine), start + 3);
    }

    /// 作業者を作ったあとに字体が足されたら、次の並列の組版は作業者を作り直し、結果は新しい `Engine` で組んだものと同じになる。
    #[test]
    fn workers_made_before_a_font_was_added_are_not_reused() {
        let font_b = font_with_widths("HayateSwapFont_", 120);
        let book_b = Arc::new(many_chapters_with_font(12, "EmbB", font_b));
        let alone_engine = Engine::builder().max_layout_threads(3).build();
        let alone = alone_engine
            .session(book_b.clone())
            .unwrap()
            .layout(&settings())
            .unwrap();

        let engine = Engine::builder().max_layout_threads(3).build();
        let mut b = engine.session(book_b.clone()).unwrap();
        b.layout(&settings()).unwrap();
        let warm = engine.fonts.lock();
        let pool = warm.layout_workers.as_ref().expect("a warm pool");
        assert_eq!(pool.generation, warm.generation);
        drop(warm);

        // 別の本の字体が足される。
        let _c = engine
            .session(many_chapters_with_font(
                2,
                "EmbC",
                font_with_widths("HayateSwapFont_", 60),
            ))
            .unwrap();
        let state = engine.fonts.lock();
        assert_ne!(
            state.layout_workers.as_ref().unwrap().generation,
            state.generation
        );
        drop(state);

        let again = b.layout(&settings()).unwrap();
        assert_eq!(
            with_family_names(engine.fonts(), &again.pages),
            with_family_names(alone_engine.fonts(), &alone.pages)
        );
        let state = engine.fonts.lock();
        let pool = state.layout_workers.as_ref().expect("a pool again");
        assert_eq!(
            pool.generation, state.generation,
            "a pool of the new generation"
        );
    }

    fn book_font_count(engine: &Engine) -> usize {
        engine.fonts.lock().book_fonts.len()
    }

    /// 組んだページの字（空白でない字）のうち、画像を取れるものの数。
    fn drawable_glyphs(fonts: &Fonts, pages: &[Page]) -> usize {
        pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) => Some(glyph),
                _ => None,
            })
            .filter(|glyph| {
                fonts
                    .glyph_image(crate::Glyph::new(glyph), 1.0)
                    .ok()
                    .flatten()
                    .is_some()
            })
            .count()
    }

    /// 本の字で、本の字体を使う字の数と、すべての字の数。
    fn book_font_glyphs(engine: &Engine, book: Book) -> (usize, usize) {
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings())
            .unwrap()
            .pages;
        let state = engine.fonts.lock();
        let glyphs: Vec<bool> = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) => Some(glyph),
                _ => None,
            })
            .map(|glyph| {
                let face = state.system.db().face(glyph.font_id.0).unwrap();
                crate::fonts::is_book_face(face)
            })
            .collect();
        (glyphs.iter().filter(|&&own| own).count(), glyphs.len())
    }

    const OTHER_GENERICS: [&str; 8] = [
        "FangSong",
        "ui-serif",
        "system-ui",
        "ui-sans-serif",
        "ui-rounded",
        "ui-monospace",
        "math",
        "emoji",
    ];

    /// 本が総称の別の語と同じ名前の字体を持てば、引用符が無くてもその字体で組む。
    #[test]
    fn a_book_font_named_like_a_generic_family_is_used() {
        let engine = engine_without_fonts();
        engine
            .fonts
            .lock()
            .system
            .db_mut()
            .load_font_data(TEST_FONT.to_vec());
        for name in OTHER_GENERICS {
            let book = book_with_font(name, font_with_widths("HayateTestSerif", 100), "abc");
            let (own, all) = book_font_glyphs(&engine, book);
            assert!(all > 0 && own == all, "{name}: {own} of {all}");
        }
    }

    /// 本に同じ名前の字体が無いか読めなければ、総称として読む（並びの後ろの名前へは進まない）。
    #[test]
    fn a_generic_family_word_without_a_usable_book_font_is_the_generic_family() {
        let mut engine = engine_without_fonts();
        engine
            .fonts
            .lock()
            .system
            .db_mut()
            .load_font_data(TEST_FONT.to_vec());
        engine
            .load_user_font_bytes(&font_with_widths("HayateUserSerif", 150))
            .unwrap();
        let used = |book: Book| {
            let pages = engine
                .session(book)
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages;
            with_family_names(engine.fonts(), &pages).contains("HayateUserSerif")
        };
        let named = |css_family: &str, font: Option<Vec<u8>>| {
            let mut book = BookParts {
                chapters: vec![ChapterPart {
                    href: "c.xhtml".to_string(),
                    xhtml: "<html><body><p class=\"e\">abc</p></body></html>"
                        .to_string()
                        .into(),
                    linear: true,
                    ..Default::default()
                }],
                css: format!("p.e {{ font-family: {css_family}, HayateUserSerif; }}"),
                ..Default::default()
            };
            if let Some(font) = font {
                book.css_files = vec![(
                    "s.css".to_string(),
                    format!(
                        "@font-face {{ font-family: \"{css_family}\"; src: url(f.ttf); }} \
                         p.e {{ font-family: {css_family}, HayateUserSerif; }}"
                    ),
                )];
                book.fonts.insert("f.ttf".to_string(), Arc::new(font));
            }
            book.into_book()
        };
        for name in ["FangSong", "system-ui", "ui-monospace"] {
            assert!(!used(named(name, None)), "{name}: no book font");
            assert!(
                !used(named(name, Some(b"not a font".to_vec()))),
                "{name}: a book font that cannot be read"
            );
        }
        // 行き先の無い語は飛ばす。引用符で囲めば、ただの名前。
        for name in ["math", "emoji", "\"FangSong\""] {
            assert!(used(named(name, None)), "{name}");
        }
    }

    const USER_FAMILY: &str = "HayateUserSerif";

    /// 利用者の字体を足した、字体がほかに 1 つ（テスト用の字体）だけの Engine。
    fn engine_with_user_font() -> (Engine, Vec<u8>) {
        let mut engine = engine_without_fonts();
        engine.load_user_font_bytes(TEST_FONT).unwrap();
        let font = font_with_widths(USER_FAMILY, 150);
        engine.load_user_font_bytes(&font).unwrap();
        (engine, font)
    }

    fn user_settings() -> LayoutSettings {
        LayoutSettings {
            font_family: format!("\"{USER_FAMILY}\""),
            ..settings()
        }
    }

    fn pages_of(engine: &Engine) -> Vec<Page> {
        let mut session = engine.session(many_chapters(1)).unwrap();
        session.layout(&user_settings()).unwrap().pages
    }

    fn first_font(pages: &[Page]) -> crate::FontId {
        pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(glyph) => Some(glyph.font_id),
                _ => None,
            })
            .expect("a glyph")
    }

    fn family_of(engine: &Engine, id: crate::FontId) -> Option<String> {
        let state = engine.fonts.lock();
        let face = state.system.db().face(id.0)?;
        Some(face.families[0].0.clone())
    }

    #[test]
    fn a_removed_user_font_is_not_used_by_new_layouts() {
        let (mut engine, _) = engine_with_user_font();
        let before = pages_of(&engine);
        assert_eq!(
            family_of(&engine, first_font(&before)).as_deref(),
            Some(USER_FAMILY)
        );
        let generation_before = generation(&engine);

        assert!(!engine.remove_user_font("Nosuch"));
        assert_eq!(generation(&engine), generation_before);
        // 設定の名前を引くときと同じく、大文字と小文字は区別しない。
        assert!(engine.remove_user_font(&USER_FAMILY.to_ascii_uppercase()));
        assert!(!engine.remove_user_font(USER_FAMILY), "already removed");
        assert!(generation(&engine) > generation_before);
        assert!(!engine
            .available_font_families()
            .contains(&USER_FAMILY.to_string()));
        assert_eq!(engine.stats().user_fonts, 1);

        let after = pages_of(&engine);
        assert_ne!(first_font(&after), first_font(&before));
        assert_ne!(
            family_of(&engine, first_font(&after)).as_deref(),
            Some(USER_FAMILY)
        );
    }

    #[test]
    fn pages_keep_drawing_a_removed_user_font_until_the_last_one_is_dropped() {
        let (mut engine, _) = engine_with_user_font();
        let pages = pages_of(&engine);
        let drawn = drawable_glyphs(engine.fonts(), &pages);
        assert!(drawn > 0);
        let id = first_font(&pages);

        assert!(engine.remove_user_font(USER_FAMILY));
        assert_eq!(drawable_glyphs(engine.fonts(), &pages), drawn);
        assert!(engine.fonts().font_data(id).is_some());

        let copy = pages.clone();
        drop(pages);
        assert_eq!(drawable_glyphs(engine.fonts(), &copy), drawn);
        let glyph = copy[0]
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(glyph) => Some(glyph.clone()),
                _ => None,
            })
            .unwrap();
        drop(copy);
        assert!(engine.fonts().font_data(id).is_none());
        assert!(matches!(
            engine.fonts().glyph_image(crate::Glyph::new(&glyph), 1.0),
            Err(crate::GlyphError::UnknownFont)
        ));
        assert_eq!(engine.stats().glyph_cache_images, 0);
        assert_eq!(engine.stats().glyph_cache_bytes, 0);
        assert!(engine.fonts.lock().retired.is_empty());
    }

    #[test]
    fn a_removed_user_font_gives_the_same_outline_while_a_page_is_left() {
        let (mut engine, _) = engine_with_user_font();
        let pages = pages_of(&engine);
        let glyph = pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(glyph) => Some(glyph.clone()),
                _ => None,
            })
            .expect("a glyph");
        let before = engine
            .fonts()
            .glyph_outline(crate::Glyph::new(&glyph))
            .unwrap();
        assert!(before.is_some());

        assert!(engine.remove_user_font(USER_FAMILY));
        assert_eq!(
            engine
                .fonts()
                .glyph_outline(crate::Glyph::new(&glyph))
                .unwrap(),
            before
        );
        drop(pages);
        assert!(matches!(
            engine.fonts().glyph_outline(crate::Glyph::new(&glyph)),
            Err(crate::GlyphError::UnknownFont)
        ));
    }

    /// ページを返すどの口のページも、そのページだけが残っていても、外した利用者の字体で描ける。
    #[test]
    fn every_way_to_get_a_page_keeps_a_removed_user_font() {
        use crate::{CharOffset, LayoutControl as Control, ScrollMode};
        type Way = fn(&mut BookSession, &LayoutSettings) -> Page;
        let ways: [(&str, Way); 4] = [
            ("chapter_pages", |session, settings| {
                let mut chapter = session.chapter_pages(0, settings).unwrap();
                chapter.next_page(session, Control::new()).unwrap().unwrap()
            }),
            ("chapter_pages after skip_to", |session, settings| {
                let mut chapter = session.chapter_pages(0, settings).unwrap();
                chapter
                    .skip_to(session, CharOffset::new(0), Control::new())
                    .unwrap();
                chapter.next_page(session, Control::new()).unwrap().unwrap()
            }),
            ("layout_chapter", |session, settings| {
                session.layout_chapter(0, settings).unwrap().pages.remove(0)
            }),
            ("layout_chapter_scroll", |session, settings| {
                session
                    .layout_chapter_scroll(0, settings, ScrollMode::Flow)
                    .unwrap()
                    .page
            }),
        ];
        for (way, get) in ways {
            let (mut engine, _) = engine_with_user_font();
            let mut session = engine.session(many_chapters(1)).unwrap();
            let pages = [get(&mut session, &user_settings())];
            drop(session);
            let drawn = drawable_glyphs(engine.fonts(), &pages);
            assert!(drawn > 0, "{way}");
            assert!(engine.remove_user_font(USER_FAMILY));
            assert_eq!(drawable_glyphs(engine.fonts(), &pages), drawn, "{way}");
        }
    }

    #[test]
    fn a_session_that_laid_out_no_page_does_not_keep_a_removed_user_font() {
        let (mut engine, _) = engine_with_user_font();
        let mut session = engine.session(many_chapters(1)).unwrap();
        session.paginate(&user_settings()).unwrap();
        assert!(engine.remove_user_font(USER_FAMILY));
        assert!(engine
            .fonts
            .lock()
            .retired
            .values()
            .all(|hold| hold.strong_count() == 0));
    }

    #[test]
    fn loading_a_removed_font_again_does_not_mix_old_and_new_pages() {
        let (mut engine, font) = engine_with_user_font();
        let old = pages_of(&engine);
        let drawn = drawable_glyphs(engine.fonts(), &old);
        assert!(engine.remove_user_font(USER_FAMILY));
        engine.load_user_font_bytes(&font).unwrap();
        let new = pages_of(&engine);
        assert_ne!(first_font(&new), first_font(&old));
        assert_eq!(drawable_glyphs(engine.fonts(), &old), drawn);
        assert_eq!(drawable_glyphs(engine.fonts(), &new), drawn);
        drop(old);
        assert_eq!(drawable_glyphs(engine.fonts(), &new), drawn);
    }

    #[test]
    fn a_font_removed_before_any_page_was_laid_out_is_gone_at_once() {
        let (mut engine, _) = engine_with_user_font();
        assert!(engine.remove_user_font(USER_FAMILY));
        assert!(engine
            .fonts
            .lock()
            .retired
            .values()
            .all(|hold| hold.strong_count() == 0));
    }

    #[test]
    fn removing_a_user_font_gives_back_the_key_and_the_generic_families() {
        let mut engine = engine_without_fonts();
        engine.load_user_font_bytes(TEST_FONT).unwrap();
        let key = engine.layout_environment_key();
        let serif = |engine: &Engine| {
            let state = engine.fonts.lock();
            state
                .system
                .db()
                .family_name(&fontdb::Family::Serif)
                .to_string()
        };
        let generic = serif(&engine);
        engine
            .load_user_font_bytes(&font_with_widths(USER_FAMILY, 150))
            .unwrap();
        assert_ne!(engine.layout_environment_key(), key);
        engine
            .fonts
            .lock()
            .system
            .db_mut()
            .set_serif_family(USER_FAMILY);
        assert!(engine.remove_user_font(USER_FAMILY));
        assert_eq!(serif(&engine), generic);
        assert_eq!(engine.layout_environment_key(), key);
    }

    /// 本を開かずに組むページも、外した利用者の字体を持っている。
    #[test]
    fn a_page_laid_out_from_text_keeps_a_removed_user_font() {
        let (mut engine, _) = engine_with_user_font();
        let page = engine
            .layout_text("abc def", &user_settings())
            .unwrap()
            .page;
        let pages = [page];
        let drawn = drawable_glyphs(engine.fonts(), &pages);
        assert!(drawn > 0);
        assert!(engine.remove_user_font(USER_FAMILY));
        assert_eq!(drawable_glyphs(engine.fonts(), &pages), drawn);
    }

    /// ページは、session を落としたあとも、本の字体を持っている。最後のページを落とすと、字体とその字の画像が `Engine` から消える。
    #[test]
    fn pages_keep_the_fonts_of_their_book_until_the_last_one_is_dropped() {
        let engine = engine_without_fonts();
        let start = book_font_count(&engine);
        let generation_before = generation(&engine);
        let pages = {
            let mut session = engine
                .session(book_with_font(
                    "Emb",
                    font_with_widths("HayateSwapFont_", 100),
                    "abc def ghi",
                ))
                .unwrap();
            assert_eq!(book_font_count(&engine), start + 1);
            session.layout(&settings()).unwrap().pages
        };
        // session は落ちたが、ページが字体を持っている。
        assert_eq!(book_font_count(&engine), start + 1);
        let drawn = drawable_glyphs(engine.fonts(), &pages);
        assert!(drawn > 0);
        let cached = engine.stats().glyph_cache_images;
        assert!(cached > 0);

        // 複製したページも字体を持つ。
        let copy = pages.clone();
        drop(pages);
        assert_eq!(book_font_count(&engine), start + 1);
        assert_eq!(drawable_glyphs(engine.fonts(), &copy), drawn);

        drop(copy);
        assert_eq!(book_font_count(&engine), start);
        let stats = engine.stats();
        assert_eq!(stats.book_fonts, start);
        assert_eq!(stats.glyph_cache_images, 0, "the images of the font");
        assert_eq!(stats.glyph_cache_bytes, 0);
        assert!(generation(&engine) > generation_before);
    }

    /// 同じ字体の本を 2 冊開いて 1 冊を閉じても、字体は残る。最後の 1 冊を閉じると字体は消えるが、等幅でなければ世代は変わらない。
    #[test]
    fn a_font_shared_by_two_books_stays_until_both_are_closed() {
        let engine = engine_without_fonts();
        let font = font_with_widths("HayateSwapFont_", 100);
        let mut a = engine
            .session(book_with_font("A", font.clone(), "abc"))
            .unwrap();
        let pages_a = a.layout(&settings()).unwrap().pages;
        let start = generation(&engine);
        let b = engine
            .session(book_with_font("B", font.clone(), "def"))
            .unwrap();
        assert_eq!(generation(&engine), start, "the same font again");
        assert_eq!(book_font_count(&engine), 1);
        drop(a);
        drop(pages_a);
        assert_eq!(book_font_count(&engine), 1);
        assert_eq!(generation(&engine), start, "one book still has it");
        drop(b);
        assert_eq!(book_font_count(&engine), 0);
        assert_eq!(
            generation(&engine),
            start,
            "a font that is not monospaced leaves the workers valid"
        );
    }

    /// 本を閉じても、システムの字体と、利用者の字体は残る。本のあとに足した利用者の字体も、本を閉じたあとに使える。
    #[test]
    fn closing_a_book_keeps_system_and_user_fonts() {
        let mut engine = Engine::builder().system_fonts(false).build();
        let faces = |e: &Engine| e.fonts.lock().system.db().faces().count();
        let before = faces(&engine);
        let session = engine
            .session(book_with_font(
                "Emb",
                font_with_widths("HayateSwapFont_", 100),
                "abc",
            ))
            .unwrap();
        let user = font_with_widths("HayateUserFont_", 100);
        engine.load_user_font_bytes(&user).unwrap();
        assert_eq!(faces(&engine), before + 2);
        drop(session);
        assert_eq!(faces(&engine), before + 1, "only the user font is left");
        assert_eq!(engine.stats().user_fonts, 1);
        assert_eq!(engine.stats().book_fonts, 0);
        let page = engine
            .session(
                Book::from_html("<p style=\"font-family: HayateUserFont_\">abc</p>", "t").unwrap(),
            )
            .unwrap()
            .layout(&settings())
            .unwrap()
            .pages;
        assert!(drawable_glyphs(engine.fonts(), &page) > 0);
    }

    /// 閉じる途中で失敗しても、字体は残り、本は使える。登録の途中で失敗したら、そこまでの登録は取り消される。
    #[test]
    fn a_failure_while_releasing_or_registering_leaves_a_consistent_state() {
        use crate::book::fault;
        let engine = engine_without_fonts();
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "abc");

        // 閉じるときの失敗: 字体は残る（漏れるだけで、壊れない）。
        let session = engine.session(book.clone()).unwrap();
        fault::arm("font_release");
        drop(session);
        fault::disarm();
        assert_eq!(book_font_count(&engine), 1, "the font is still there");
        // 失敗した閉じ方の参照は戻らないので、字体は残り続けるが、本は開けて組める。
        let mut again = engine.session(book.clone()).unwrap();
        assert!(!again.layout(&settings()).unwrap().pages.is_empty());
        drop(again);
        assert_eq!(book_font_count(&engine), 1, "the leaked reference remains");

        // 登録の途中の失敗: その本が登録した字体は取り消される（上で残った字体は別の本のもの）。
        let other = book_with_font("Other", font_with_widths("HayateSwapFont_", 140), "abc");
        fault::arm_once("font_registered");
        let failed = engine.session(other.clone());
        fault::disarm();
        assert!(failed.is_err());
        assert_eq!(book_font_count(&engine), 1);
        assert!(engine.session(other).is_ok());
    }

    /// panic で巻き戻っている最中に session を落としても、字体は閉じられる。
    #[test]
    fn dropping_a_session_while_unwinding_releases_its_fonts() {
        let engine = engine_without_fonts();
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "abc");
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _session = engine.session(book.clone()).unwrap();
            panic!("unwinding");
        }));
        assert!(result.is_err());
        assert_eq!(book_font_count(&engine), 0);
    }

    /// 別のスレッドが組んでいる間にページを落としても、行き詰まらない。
    #[test]
    fn dropping_pages_while_another_thread_lays_out_does_not_deadlock() {
        let engine = Engine::builder().max_layout_threads(3).build();
        let mut busy = engine
            .session(many_chapters_with_font(
                12,
                "EmbB",
                font_with_widths("HayateSwapFont_", 120),
            ))
            .unwrap();
        for round in 0..6 {
            let pages = engine
                .session(book_with_font(
                    "A",
                    font_with_widths("HayateSwapFont_", 60 + round),
                    "abc",
                ))
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages;
            std::thread::scope(|scope| {
                let layout = scope.spawn(|| busy.layout(&settings()).unwrap().pages.len());
                drop(pages);
                assert!(layout.join().unwrap() > 0);
            });
        }
    }

    /// A を開き、B を並列に組み、A を閉じて C を開き、B と C を並列に組む。どれも、新しい `Engine` で組んだものと同じになる。
    #[test]
    fn workers_stay_correct_while_books_open_and_close() {
        let fresh = |book: &Book| {
            let engine = Engine::builder().max_layout_threads(3).build();
            let laid = engine
                .session(book.clone())
                .unwrap()
                .layout(&settings())
                .unwrap();
            with_family_names(engine.fonts(), &laid.pages)
        };
        let book_a = Arc::new(many_chapters_with_font(
            3,
            "EmbA",
            font_with_widths("HayateSwapFont_", 80),
        ));
        let book_b = Arc::new(many_chapters_with_font(
            12,
            "EmbB",
            font_with_widths("HayateSwapFont_", 120),
        ));
        let book_c = Arc::new(many_chapters_with_font(
            12,
            "EmbC",
            font_with_widths("HayateSwapFont_", 160),
        ));
        let (want_b, want_c) = (fresh(&book_b), fresh(&book_c));

        let engine = Engine::builder().max_layout_threads(3).build();
        let a = engine.session(book_a.clone()).unwrap();
        let mut b = engine.session(book_b.clone()).unwrap();
        let laid_b = b.layout(&settings()).unwrap();
        assert_eq!(with_family_names(engine.fonts(), &laid_b.pages), want_b);
        drop(laid_b);
        drop(a);
        let mut c = engine.session(book_c.clone()).unwrap();
        let (got_b, got_c) = std::thread::scope(|scope| {
            let b = scope.spawn(|| b.layout(&settings()).unwrap().pages);
            let c = scope.spawn(|| c.layout(&settings()).unwrap().pages);
            (b.join().unwrap(), c.join().unwrap())
        });
        assert_eq!(with_family_names(engine.fonts(), &got_b), want_b);
        assert_eq!(with_family_names(engine.fonts(), &got_c), want_c);
    }

    /// `post` 表の固定幅の印を立てて、等幅の字体にしたテスト用の字体。
    fn monospaced(mut font: Vec<u8>) -> Vec<u8> {
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        let post = (0..tables)
            .find_map(|i| {
                let record = &font[12 + 16 * i..28 + 16 * i];
                (&record[..4] == b"post").then(|| {
                    u32::from_be_bytes([record[8], record[9], record[10], record[11]]) as usize
                })
            })
            .expect("a post table");
        font[post + 12..post + 16].copy_from_slice(&1u32.to_be_bytes());
        font
    }

    /// 等幅でない字体の本を閉じても、世代は変わらず、置き場の作業者は残り、次の組版はそのまま使える。
    #[test]
    fn closing_a_book_keeps_the_workers_when_no_monospaced_face_goes() {
        let engine = Engine::builder().max_layout_threads(3).build();
        let book_b = Arc::new(many_chapters_with_font(
            12,
            "EmbB",
            font_with_widths("HayateSwapFont_", 120),
        ));
        let fresh = Engine::builder().max_layout_threads(3).build();
        let want = with_family_names(
            fresh.fonts(),
            &fresh
                .session(book_b.clone())
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages,
        );
        let a = engine
            .session(book_with_font(
                "EmbA",
                font_with_widths("HayateSwapFont_", 80),
                "abc",
            ))
            .unwrap();
        let mut b = engine.session(book_b).unwrap();
        b.layout(&settings()).unwrap();
        let before = generation(&engine);
        let held = engine
            .fonts
            .lock()
            .layout_workers
            .as_ref()
            .map(|p| p.workers.len())
            .expect("a warm pool");
        drop(a);
        assert_eq!(generation(&engine), before);
        let state = engine.fonts.lock();
        let pool = state.layout_workers.as_ref().expect("the pool stays");
        assert_eq!(pool.workers.len(), held);
        drop(state);
        let again = b.layout(&settings()).unwrap();
        assert_eq!(with_family_names(engine.fonts(), &again.pages), want);
    }

    /// 作業者を取り出している間に、等幅の字体を持つ本を閉じて世代が変わったら、返ってきた作業者は置き場に戻らず、捨てられる。
    #[test]
    fn workers_that_were_taken_before_a_close_are_discarded_on_return() {
        let engine = Engine::builder().max_layout_threads(3).build();
        let a = engine
            .session(book_with_font(
                "EmbA",
                monospaced(font_with_widths("HayateSwapFont_", 80)),
                "abc",
            ))
            .unwrap();
        let mut b = engine
            .session(many_chapters_with_font(
                12,
                "EmbB",
                font_with_widths("HayateSwapFont_", 120),
            ))
            .unwrap();
        // 今の世代の作業者が置き場にある。
        b.layout(&settings()).unwrap();
        {
            let state = engine.fonts.lock();
            let pool = state.layout_workers.as_ref().expect("a warm pool");
            assert_eq!(pool.generation, state.generation);
        }
        // 作業者を取り出した直後に、A を閉じる。
        let before = generation(&engine);
        crate::book::fault::hook("session_workers", move || drop(a));
        let laid = b.layout(&settings()).unwrap();
        assert!(!laid.pages.is_empty());
        let state = engine.fonts.lock();
        assert!(state.generation > before, "A was closed during the layout");
        assert!(
            state.layout_workers.is_none(),
            "the workers of the closed generation were put back"
        );
    }

    /// 字 `~` の字形を持たない版のテスト用字体（cmap の最初の区間の終わりを 1 つ手前にする）。
    fn font_without_tilde(family: &str, percent: u32) -> Vec<u8> {
        let mut font = font_with_widths(family, percent);
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        let cmap = (0..tables)
            .find_map(|i| {
                let record = &font[12 + 16 * i..28 + 16 * i];
                (&record[..4] == b"cmap").then(|| {
                    u32::from_be_bytes([record[8], record[9], record[10], record[11]]) as usize
                })
            })
            .expect("a cmap table");
        // cmap の見出し 4 バイトのあと、符号化の記録（8 バイト）が 1 つ。形式 4 の表の先頭は +12 の位置の
        // 値が指す。このテスト字体では +20 から表が始まり、`endCode[0]` は表の先頭から 14 バイト目。
        let end = cmap + 20 + 14;
        assert_eq!(u16::from_be_bytes([font[end], font[end + 1]]), 0x7e);
        font[end..end + 2].copy_from_slice(&0x7du16.to_be_bytes());
        font
    }

    /// 本の字体は、その本が名指ししたときしか使われない。字がない字体の本は、ほかの開いている本の字体を
    /// 代わりに使わず、組んだ結果は、その本だけを開いた `Engine` と同じになる。本を閉じても、ページが指す字体は残る。
    #[test]
    fn a_book_does_not_use_the_font_of_another_open_book() {
        let text = "a~b ~ a~b";
        let alone_engine = engine_without_fonts();
        let alone = alone_engine
            .session(book_with_font(
                "EmbB",
                font_without_tilde("HayateSwapFont_", 140),
                text,
            ))
            .unwrap()
            .layout(&settings())
            .unwrap();
        let want = with_family_names(alone_engine.fonts(), &alone.pages);

        let engine = engine_without_fonts();
        let a = engine
            .session(book_with_font(
                "EmbA",
                font_with_widths("HayateSwapFont_", 100),
                "a~b",
            ))
            .unwrap();
        let mut b = engine
            .session(book_with_font(
                "EmbB",
                font_without_tilde("HayateSwapFont_", 140),
                text,
            ))
            .unwrap();
        let pages = b.layout(&settings()).unwrap().pages;
        assert_eq!(with_family_names(engine.fonts(), &pages), want);
        let tildes: Vec<_> = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) if glyph.ch == '~' => Some(glyph.clone()),
                _ => None,
            })
            .collect();
        assert!(!tildes.is_empty());
        let drawn = |fonts: &Fonts| {
            pages
                .iter()
                .flat_map(|page| &page.items)
                .filter_map(|item| match item {
                    DisplayItem::Glyph(glyph) => Some(
                        fonts
                            .glyph_image(crate::Glyph::new(glyph), 1.0)
                            .ok()
                            .flatten()
                            .is_some(),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let before = drawn(engine.fonts());
        drop(a);
        assert_eq!(drawn(engine.fonts()), before, "closing A changed B's page");
    }

    /// 自分の字体を持たない本は、ほかの本の字体だけがある `Engine` では組めない（`NoFonts`）。
    #[test]
    fn a_book_without_fonts_does_not_borrow_the_fonts_of_another_book() {
        let engine = engine_without_fonts();
        let _a = engine
            .session(book_with_font(
                "EmbA",
                font_with_widths("HayateSwapFont_", 100),
                "abc",
            ))
            .unwrap();
        let err = engine
            .session(many_chapters(1))
            .unwrap()
            .layout(&settings())
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NoFonts);
    }

    /// 字体を持つ本は、システムや利用者の字体が無い `Engine` でも、太字や総称の `serif` でも組める。
    #[test]
    fn a_book_font_sets_bold_and_generic_text_on_an_engine_without_other_fonts() {
        let engine = engine_without_fonts();
        let mut book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "plain");
        book.chapters[0].xhtml = "<html><body><p class=\"e\">plain <b>bold</b> \
             <i>italic</i> <code>code</code></p><p style=\"font-family: serif\">serif</p>\
             <p style=\"font-family: NoSuchFamily\">none</p></body></html>"
            .to_string()
            .into();
        let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
        assert!(laid.warnings.is_empty(), "{:?}", laid.warnings);
        let pages = laid.pages;
        assert!(drawable_glyphs(engine.fonts(), &pages) > 0);
        let state = engine.fonts.lock();
        let families: std::collections::HashSet<_> = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) => state
                    .system
                    .db()
                    .face(glyph.font_id.0)
                    .map(|face| face.families[0].0.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(families.len(), 1, "every glyph is set in the one book font");
    }

    /// 字体の表（4 文字の名前の表）の、ファイルの中の位置と長さ。
    fn table_range(font: &[u8], tag: &[u8; 4]) -> Option<(usize, usize)> {
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        (0..tables).find_map(|i| {
            let record = &font[12 + 16 * i..28 + 16 * i];
            (&record[..4] == tag).then(|| {
                let word = |at: usize| {
                    u32::from_be_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]])
                        as usize
                };
                (word(8), word(12))
            })
        })
    }

    /// 字体が持つ太さ（`OS/2` の `usWeightClass`）が `class` で、家族名が `family` の字体。
    fn static_font(family: &str, class: u16) -> Vec<u8> {
        let mut font = font_with_widths(family, 100);
        set_weight_class(&mut font, class);
        font
    }

    fn set_weight_class(font: &mut [u8], class: u16) {
        let (offset, _) = table_range(font, b"OS/2").expect("OS/2");
        font[offset + 4..offset + 6].copy_from_slice(&class.to_be_bytes());
    }

    /// 利用者の字体が、太さ 700 の 1 つだけの `Engine`。400 だけの本の字体の太字は、この字体に任せる。
    fn engine_with_bold_user_font() -> Engine {
        let mut engine = engine_without_fonts();
        engine
            .load_user_font_bytes(&static_font("HayateUserFont_", 700))
            .unwrap();
        engine
    }

    /// `wght` 軸が `lo` から `hi` までの可変の字体（軸の表だけを足す）。
    fn variable_font(family: &str, lo: u16, hi: u16) -> Vec<u8> {
        let font = static_font(family, lo);
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        let fixed = |v: u16| (u32::from(v) << 16).to_be_bytes();
        let mut fvar = Vec::new();
        fvar.extend_from_slice(&[0, 1, 0, 0, 0, 16, 0, 2, 0, 1, 0, 20, 0, 0, 0, 4]);
        fvar.extend_from_slice(b"wght");
        fvar.extend_from_slice(&fixed(lo));
        fvar.extend_from_slice(&fixed(lo));
        fvar.extend_from_slice(&fixed(hi));
        fvar.extend_from_slice(&[0, 0, 1, 0]);
        // 表の並びを足したあとの位置に直して、`fvar` を最後に足す。
        let mut out = font[..12].to_vec();
        out[4..6].copy_from_slice(&((tables + 1) as u16).to_be_bytes());
        let mut records: Vec<[u8; 16]> = (0..tables)
            .map(|i| {
                let mut record = [0u8; 16];
                record.copy_from_slice(&font[12 + 16 * i..28 + 16 * i]);
                let offset = u32::from_be_bytes([record[8], record[9], record[10], record[11]]);
                record[8..12].copy_from_slice(&(offset + 16).to_be_bytes());
                record
            })
            .collect();
        let mut at = font.len() + 16;
        at += (4 - at % 4) % 4;
        let mut record = [0u8; 16];
        record[..4].copy_from_slice(b"fvar");
        record[8..12].copy_from_slice(&(at as u32).to_be_bytes());
        record[12..16].copy_from_slice(&(fvar.len() as u32).to_be_bytes());
        records.push(record);
        records.sort_by_key(|r| [r[0], r[1], r[2], r[3]]);
        for record in &records {
            out.extend_from_slice(record);
        }
        out.extend_from_slice(&font[12 + 16 * tables..]);
        out.resize(at, 0);
        out.extend_from_slice(&fvar);
        out
    }

    /// `variable_font` が作る字体は、字体を読む側から `wght` 軸を持つ字体として見える。
    #[test]
    fn the_test_variable_font_has_a_weight_axis() {
        let mut db = fontdb::Database::new();
        let ids = db.load_font_source(fontdb::Source::Binary(Arc::new(variable_font(
            "HayateSwapFont_",
            200,
            800,
        ))));
        let mut fs = crate::fonts::FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        let font = fs.get_font(ids[0]).unwrap();
        let axes: Vec<_> = swash::FontRef::from_index(font.data(), font.index() as usize)
            .unwrap()
            .variations()
            .map(|axis| (axis.tag(), axis.min_value(), axis.max_value()))
            .collect();
        assert_eq!(axes, vec![(u32::from_be_bytes(*b"wght"), 200.0, 800.0)]);
    }

    /// 利用者の字体が 1 つだけの `Engine` で、400 だけの本の字体の太字を、利用者の字体で組むとき、利用者の字体に
    /// 無い字（`~`）は、代わりの字（置き換えの印）にならず、本の字体の字で組む。
    #[test]
    fn a_glyph_the_user_font_lacks_is_set_in_the_book_font() {
        for weight in [400, 700] {
            let mut engine = engine_without_fonts();
            let mut user = font_without_tilde("HayateUserFont_", 100);
            set_weight_class(&mut user, 700);
            engine.load_user_font_bytes(&user).unwrap();
            let book = book_with_faces(
                vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))],
                &format!("<p class=\"e\" style=\"font-weight: {weight}\">a~b</p>"),
            );
            let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
            let state = engine.fonts.lock();
            let mut seen = std::collections::HashMap::new();
            for item in laid.pages.iter().flat_map(|p| &p.items) {
                if let DisplayItem::Glyph(g) = item {
                    let face = state.system.db().face(g.font_id.0).unwrap();
                    let book_face = face.families[0]
                        .0
                        .starts_with(crate::fonts::BOOK_FAMILY_PREFIX);
                    seen.insert(g.ch, (book_face, g.glyph_id));
                }
            }
            // 400 は、すべて本の字体。700 は、利用者の字体にある字は利用者の字体、無い `~` だけ本の字体。
            assert!(seen[&'~'].0, "weight {weight}");
            assert_eq!(seen[&'a'].0, weight == 400, "weight {weight}");
            // 本の字体の `~` の字（置き換えの印の字ではない）。
            assert_eq!(seen[&'~'].1, 95, "weight {weight}");
        }
    }

    /// 太字を任せた先の字体にも太字が無い（利用者の字体が 400 の 1 つだけ）ときは、本の字体を残す。
    #[test]
    fn bold_text_stays_in_the_book_font_when_the_user_font_has_no_bold() {
        let engine = Engine::builder().system_fonts(false).build();
        let faces = vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))];
        let got = faces_by_weight(&engine, &faces);
        expect_faces(&got, [BOOK; 9]);
    }

    /// 太さを宣言していない（`normal` を含む）可変の本の字体は、軸の範囲を宣言として扱うので、どの太さでも
    /// 本の字体。明示の 400 は宣言どおりで、600 以上は太字を任せる。
    #[test]
    fn a_variable_book_font_without_a_weight_declaration_answers_for_its_axis() {
        let engine = engine_with_bold_user_font();
        for declared in ["", "normal", "auto"] {
            let faces = vec![(
                "v.ttf",
                declared,
                variable_font("HayateSwapFont_", 100, 900),
            )];
            let got = faces_by_weight(&engine, &faces);
            expect_faces(&got, [BOOK; 9]);
        }
        let faces = vec![("v.ttf", "400", variable_font("HayateSwapFont_", 100, 900))];
        let got = faces_by_weight(&engine, &faces);
        expect_faces(&got, [BOOK, BOOK, BOOK, BOOK, BOOK, None, None, None, None]);
    }

    /// 太字を任せて引き直すとき、基底の字と結合文字のまとまりの 2 つ目以降の字形（`d` に U+0301、`か` に
    /// U+309A）は、基底の字に置き換えない。
    #[test]
    fn redrawing_does_not_replace_a_combining_mark_with_its_base() {
        let engine = Engine::builder().system_fonts(false).build();
        for (base, mark) in [('d', '\u{301}'), ('\u{304b}', '\u{309a}')] {
            let book = book_with_faces(
                vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))],
                &format!("<p class=\"e\" style=\"font-weight: 700\">{base}{mark}</p>"),
            );
            let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
            let ids: Vec<u16> = laid
                .pages
                .iter()
                .flat_map(|p| &p.items)
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) => Some(g.glyph_id),
                    _ => None,
                })
                .collect();
            // 先頭は基底の字。同じ字形が 2 度並んだら、結合文字が基底の字に置き換わっている。
            assert_eq!(
                ids.iter().filter(|&&id| id == ids[0]).count(),
                1,
                "{base:?} {ids:?}"
            );
        }
    }

    /// 太字を任せるときは、要求が 600〜900 のどれでも 700 で引くので、欧文もかなも、太さ 700 のときと同じ字体になる
    /// （利用者の字体が、太さ 700 と 900 の 2 つあっても、900 の面を選ばない）。
    #[test]
    fn bold_text_left_to_the_system_is_always_drawn_at_700() {
        let mut engine = engine_without_fonts();
        engine
            .load_user_font_bytes(&static_font("HayateUserFont_", 700))
            .unwrap();
        engine
            .load_user_font_bytes(&static_font("HayateUserFontB", 900))
            .unwrap();
        let mut families = Vec::new();
        for weight in [600, 700, 800, 900] {
            let book = book_with_faces(
                vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))],
                &format!("<p class=\"e\" style=\"font-weight: {weight}\">abc \u{3042}\u{3044}</p>"),
            );
            let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
            let found = glyph_families(engine.fonts(), &laid.pages);
            assert!(!found.is_empty());
            assert!(found.iter().all(|f| *f == found[0]), "{weight}: {found:?}");
            families.push(found[0].clone());
        }
        assert!(
            families.iter().all(|f| f == "HayateUserFont_"),
            "{families:?}"
        );
    }

    /// 太字を任せた先の字体がすべて太字の無い面（利用者の字体が 400 だけ）で、本の字体に組み直すときも、圏点は
    /// 付く。太字と圏点の段落は、400 のときと同じ数の字形（字と圏点）になる。
    #[test]
    fn emphasis_marks_stay_when_bold_text_is_redrawn_in_the_book_font() {
        let engine = Engine::builder().system_fonts(false).build();
        let count = |weight: u16| {
            let body = format!(
                "<p class=\"e\" style=\"font-weight: {weight}; text-emphasis-style: filled dot\">\u{3042}\u{3044}\u{3046}</p>"
            );
            let book = book_with_faces(
                vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))],
                &body,
            );
            let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
            let faces = glyph_faces(engine.fonts(), &laid.pages);
            assert!(faces.iter().all(|f| f.0), "{weight}: {faces:?}");
            faces.len()
        };
        assert_eq!(count(400), 6);
        assert_eq!(count(700), 6);
    }

    /// 太字を出せる可変のシステムや利用者の字体（軸が 700 を含む）は、既定の太さが 400 でも、太字の無い面とは
    /// 見なさない。太字を任せた字は、その字体で組む。
    #[test]
    fn a_variable_user_font_that_reaches_bold_keeps_the_bold_text() {
        let mut engine = engine_without_fonts();
        engine
            .load_user_font_bytes(&variable_font("HayateUserFont_", 100, 900))
            .unwrap();
        let faces = vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))];
        let got = faces_by_weight(&engine, &faces);
        expect_faces(&got, [BOOK, BOOK, BOOK, BOOK, BOOK, None, None, None, None]);
    }

    /// 本の字体に無い字が 1 つでも混ざって、一続きの組み直しが通らないときも、基底の字と結合文字のまとまりの
    /// 先頭（`d`）は、任せた先の字体のまま残さず、本の字体で引き直す。
    #[test]
    fn the_head_of_a_cluster_is_redrawn_in_the_book_font() {
        let mut engine = engine_without_fonts();
        engine
            .load_user_font_bytes(&static_font("HayateUserFont_", 500))
            .unwrap();
        let book = book_with_faces(
            vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))],
            "<p class=\"e\" style=\"font-weight: 700\">d\u{301}e</p>",
        );
        let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
        let faces = glyph_faces(engine.fonts(), &laid.pages);
        assert!(faces.len() >= 3, "{faces:?}");
        assert!(faces[0].0, "the head of the cluster: {faces:?}");
        assert!(faces[faces.len() - 1].0, "{faces:?}");
    }

    /// 本の字体の内部の家族名は、大文字にしても CSS や設定から名指しできない（名指しできると、ほかに
    /// 開いている本の字体で組まれる）。全本共通の印と、本ごとの名前の 2 通り。
    #[test]
    fn an_internal_name_of_a_book_font_in_capitals_does_not_reach_another_book() {
        let mut engine = engine_without_fonts();
        engine
            .load_user_font_bytes(&static_font("HayateUserFont_", 400))
            .unwrap();
        let other = book_with_faces(
            vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))],
            "<p class=\"e\">abc</p>",
        );
        let mut other = engine.session(other).unwrap();
        let laid = other.layout(&settings()).unwrap();
        assert!(glyph_faces(engine.fonts(), &laid.pages)[0].0);
        let internal = engine
            .fonts()
            .lock()
            .system
            .db()
            .faces()
            .map(|face| face.families[0].0.clone())
            .find(|name| name.starts_with(crate::fonts::BOOK_FAMILY_PREFIX))
            .expect("本の面がある");
        for name in [crate::fonts::BOOK_FAMILY_MARKER, &internal] {
            let name = name.to_ascii_uppercase();
            let list = format!("\"{name}\", HayateUserFont_");
            // CSS ファイル、style 属性、設定の font_family の 3 通り。
            let mut in_file = book_with_faces(Vec::new(), "<p class=\"e\">abc</p>");
            in_file.css_files[0].1 = format!("p.e {{ font-family: {list}; }}");
            in_file.css = in_file.css_files[0].1.clone();
            let attribute = format!("<p style='font-family: {list}'>abc</p>");
            let in_attribute = book_with_faces(Vec::new(), &attribute);
            let plain = book_with_faces(Vec::new(), "<p>abc</p>");
            let by_setting = LayoutSettings {
                font_family: list.clone(),
                ..settings()
            };
            for (from, book, settings) in [
                ("css file", in_file, settings()),
                ("attribute", in_attribute, settings()),
                ("setting", plain, by_setting),
            ] {
                let laid = engine.session(book).unwrap().layout(&settings).unwrap();
                let faces = glyph_faces(engine.fonts(), &laid.pages);
                assert!(!faces.is_empty(), "{name:?} {from}");
                assert!(faces.iter().all(|f| !f.0), "{name:?} {from}: {faces:?}");
            }
        }
    }

    /// 家族 `Emb` の `@font-face` を面ごとに持つ本。`faces` は (字体のファイル, `font-weight` の宣言, 字体)。
    fn book_with_faces(faces: Vec<(&str, &str, Vec<u8>)>, body: &str) -> Book {
        let mut book = book_with_font("Emb", Vec::new(), "x");
        book.fonts.clear();
        let mut css = String::new();
        for (file, weight, font) in faces {
            let weight = if weight.is_empty() {
                String::new()
            } else {
                format!("font-weight: {weight}; ")
            };
            css.push_str(&format!(
                "@font-face {{ font-family: \"Emb\"; {weight}src: url({file}); }} "
            ));
            book.fonts.insert(file.to_string(), Arc::new(font));
        }
        css.push_str("p.e { font-family: Emb; }");
        book.css_files[0].1 = css;
        // 本を開いた後にシートを差し替えたので、開いたときの宣言の順は使わない。
        book.font_orders = Default::default();
        book.chapters[0].xhtml = format!("<html><body>{body}</body></html>").into();
        book
    }

    /// 組んだページの字ごとの、(本の字体か、字体が持つ太さ)。
    fn glyph_faces(fonts: &Fonts, pages: &[Page]) -> Vec<(bool, u16)> {
        let state = fonts.lock();
        pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) => state.system.db().face(glyph.font_id.0).map(|face| {
                    (
                        face.families[0]
                            .0
                            .starts_with(crate::fonts::BOOK_FAMILY_PREFIX),
                        face.weight.0,
                    )
                }),
                _ => None,
            })
            .collect()
    }

    /// 100〜900 の太さで、欧文とかなの段落を `Emb` で組んだときの字体。`None` はシステムや利用者の字体、
    /// `Some(n)` は字体が持つ太さ `n` の本の字体。字ごとに同じ字体になることも確かめる。
    fn faces_by_weight(engine: &Engine, faces: &[(&str, &str, Vec<u8>)]) -> Vec<Option<u16>> {
        (1..=9)
            .map(|step| {
                let body = format!(
                    "<p class=\"e\" style=\"font-weight: {}\">abc \u{3042}\u{3044}</p>",
                    step * 100
                );
                let book = book_with_faces(faces.to_vec(), &body);
                let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
                assert!(laid.warnings.is_empty(), "{:?}", laid.warnings);
                let found = glyph_faces(engine.fonts(), &laid.pages);
                assert!(!found.is_empty());
                assert!(
                    found.iter().all(|f| *f == found[0]),
                    "weight {}: {found:?}",
                    step * 100
                );
                found[0].0.then_some(found[0].1)
            })
            .collect()
    }

    const BOOK: Option<u16> = Some(0);

    /// 本の字体 (`Some(太さ)`) か、システムや利用者の字体 (`None`) か。太さは、本の字体のときだけ比べる。
    fn expect_faces(got: &[Option<u16>], want: [Option<u16>; 9]) {
        assert_eq!(got.len(), 9);
        for (step, (got, want)) in got.iter().zip(want).enumerate() {
            let weight = (step + 1) * 100;
            match (got, want) {
                (None, None) => {}
                (Some(got), Some(want)) if want == 0 || *got == want => {}
                _ => panic!("font-weight {weight}: got {got:?}, want {want:?}"),
            }
        }
    }

    /// 本の字体を名指しした段落の太さが 100〜900 のとき、どの字体で組まれるか。400 だけの本の字体は、
    /// 要求が 600 以上（太字）のときだけシステムや利用者の字体、ほかは本の字体。
    #[test]
    fn a_regular_only_book_font_is_used_up_to_weight_500() {
        let engine = engine_with_bold_user_font();
        let faces = vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))];
        let got = faces_by_weight(&engine, &faces);
        expect_faces(&got, [BOOK, BOOK, BOOK, BOOK, BOOK, None, None, None, None]);
    }

    /// 400 と 700 の本の字体は、CSS の font-weight の照合で選ばれる。400 以上 500 以下の要求は 500 までの重い方、
    /// 軽い方、500 より重い方の順、500 より大きければ重い方、軽い方の順、400 未満なら軽い方、重い方の順。
    #[test]
    fn a_book_font_with_regular_and_bold_follows_css_font_matching() {
        let engine = engine_with_bold_user_font();
        let faces = vec![
            ("r.ttf", "400", static_font("HayateSwapFont_", 400)),
            ("b.ttf", "700", static_font("HayateSwapFontB", 700)),
        ];
        let got = faces_by_weight(&engine, &faces);
        let (r, b) = (Some(400), Some(700));
        expect_faces(&got, [r, r, r, r, r, b, b, b, b]);
        // 300 と 500 だけの本の字体では、400 は 500、600 以上は 500 までしか無いのでシステムの字体。
        let faces = vec![
            ("l.ttf", "300", static_font("HayateSwapFont_", 300)),
            ("m.ttf", "500", static_font("HayateSwapFontB", 500)),
        ];
        let got = faces_by_weight(&engine, &faces);
        let (l, m) = (Some(300), Some(500));
        expect_faces(&got, [l, l, l, m, m, None, None, None, None]);
    }

    /// 可変の本の字体は、軸の範囲に要求が入れば本の字体で組む。範囲の上端が 600 未満なら、太字は
    /// システムや利用者の字体。
    #[test]
    fn a_variable_book_font_is_used_inside_its_axis_range() {
        let engine = engine_with_bold_user_font();
        let faces = vec![(
            "v.ttf",
            "100 900",
            variable_font("HayateSwapFont_", 100, 900),
        )];
        let got = faces_by_weight(&engine, &faces);
        expect_faces(&got, [BOOK; 9]);
        let faces = vec![(
            "v.ttf",
            "100 500",
            variable_font("HayateSwapFont_", 100, 500),
        )];
        let got = faces_by_weight(&engine, &faces);
        expect_faces(&got, [BOOK, BOOK, BOOK, BOOK, BOOK, None, None, None, None]);
    }

    /// システムや利用者の字体が無い `Engine` では、どの太さでも、選んだ本の字体で組む。名指しの無い太字も、
    /// 本の 700 の面があればそれで組む。
    #[test]
    fn without_other_fonts_the_chosen_book_face_is_always_used() {
        let engine = engine_without_fonts();
        let faces = vec![("r.ttf", "400", static_font("HayateSwapFont_", 400))];
        let got = faces_by_weight(&engine, &faces);
        expect_faces(&got, [BOOK; 9]);
        let faces = vec![
            ("r.ttf", "400", static_font("HayateSwapFont_", 400)),
            ("b.ttf", "700", static_font("HayateSwapFontB", 700)),
        ];
        let got = faces_by_weight(&engine, &faces);
        let (r, b) = (Some(400), Some(700));
        expect_faces(&got, [r, r, r, r, r, b, b, b, b]);
        let got = faces_by_weight(
            &engine,
            &[(
                "v.ttf",
                "100 900",
                variable_font("HayateSwapFont_", 100, 900),
            )],
        );
        expect_faces(&got, [BOOK; 9]);
        // 名指しの無い太字（見出し）は、本の 700 の面で組む。
        let book = book_with_faces(faces, "<h1>heading</h1>");
        let laid = engine.session(book).unwrap().layout(&settings()).unwrap();
        assert!(laid.warnings.is_empty(), "{:?}", laid.warnings);
        let found = glyph_faces(engine.fonts(), &laid.pages);
        assert!(!found.is_empty());
        assert!(found.iter().all(|f| *f == (true, 700)), "{found:?}");
    }

    /// 組んだページの字の、字体の家族名（`Fonts` の中の最初の名前）。
    fn glyph_families(fonts: &Fonts, pages: &[Page]) -> Vec<String> {
        let state = fonts.lock();
        pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) => state
                    .system
                    .db()
                    .face(glyph.font_id.0)
                    .map(|face| face.families[0].0.clone()),
                _ => None,
            })
            .collect()
    }

    /// システムや利用者の字体が無い `Engine` では、本の字体を、字体が持つ太さで引いて組む。太さが要求と
    /// 合わなくても、名指しの有無、総称、見つからない名前、太さの範囲の宣言、`wght` の指定によらず、
    /// どれも本の字体で組めて、panic しない。
    #[test]
    fn a_book_font_sets_every_weight_form_on_an_engine_without_other_fonts() {
        let font = || font_with_widths("HayateSwapFont_", 100);
        let range_css =
            "@font-face { font-family: \"Emb\"; font-weight: 100 900; src: url(f.ttf); } \
                         p.e { font-family: Emb; }";
        let forms: [(&str, Option<&str>, &str); 5] = [
            (
                "unnamed heading",
                None,
                "<h1>heading</h1><p class=\"e\">x</p>",
            ),
            (
                "generic family",
                None,
                "<p style=\"font-family: serif\"><b>bold</b></p><p class=\"e\">x</p>",
            ),
            (
                "range on a static font",
                Some(range_css),
                "<p class=\"e\"><b>bold</b></p>",
            ),
            (
                "wght setting",
                None,
                "<p style=\"font-variation-settings: 'wght' 650\">weight</p><p class=\"e\">x</p>",
            ),
            (
                "unknown first family",
                None,
                "<p style=\"font-family: Nope, Emb\"><b>bold</b></p>",
            ),
        ];
        for (what, css, body) in forms {
            let engine = engine_without_fonts();
            let mut book = book_with_font("Emb", font(), "x");
            if let Some(css) = css {
                book.css_files[0].1 = css.to_string();
                // 本を開いた後にシートを差し替えたので、開いたときの宣言の順は使わない。
                book.font_orders = Default::default();
            }
            book.chapters[0].xhtml = format!("<html><body>{body}</body></html>").into();
            let laid = engine
                .session(book)
                .unwrap()
                .layout(&settings())
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(laid.warnings.is_empty(), "{what}: {:?}", laid.warnings);
            let pages = laid.pages;
            let families = glyph_families(engine.fonts(), &pages);
            assert!(!families.is_empty(), "{what}");
            let book_font = families
                .iter()
                .all(|f| f.starts_with(crate::fonts::BOOK_FAMILY_PREFIX));
            assert!(book_font, "{what}: a glyph was not set in the book font");
            assert!(drawable_glyphs(engine.fonts(), &pages) > 0, "{what}");
        }
    }

    /// システムや利用者の字体がある `Engine` で、400 だけの本の字体を名指しした段落の太字は、本の字体に
    /// 要求の太さが無いので、本の字体でなく、システムや利用者の要求の太さの字体で組まれる。
    #[test]
    fn bold_text_in_a_regular_only_book_font_uses_the_system_font() {
        let engine = engine_with_bold_user_font();
        let mut book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "x");
        book.chapters[0].xhtml = "<html><body><p class=\"e\"><b>bold</b></p></body></html>"
            .to_string()
            .into();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings())
            .unwrap()
            .pages;
        let families = glyph_families(engine.fonts(), &pages);
        assert!(!families.is_empty());
        assert!(
            families
                .iter()
                .all(|f| !f.starts_with(crate::fonts::BOOK_FAMILY_PREFIX)),
            "{families:?}"
        );
    }

    /// 本の字体の内部の家族名は、style sheet からは名指しできない。名指しても、無い名前として扱う。
    #[test]
    fn a_style_sheet_cannot_name_the_internal_family_of_a_book_font() {
        let engine = Engine::new();
        let _a = engine
            .session(book_with_font(
                "EmbA",
                font_with_widths("HayateSwapFont_", 100),
                "abc",
            ))
            .unwrap();
        let internal = engine
            .fonts
            .lock()
            .book_fonts
            .values()
            .next()
            .unwrap()
            .internal
            .clone();
        let mut other = many_chapters(1);
        other.chapters[0].xhtml = format!(
            "<html><body><p style=\"font-family: '{internal}'\">naming another book</p></body></html>"
        ).into();
        let pages = engine
            .session(other)
            .unwrap()
            .layout(&settings())
            .unwrap()
            .pages;
        let families = glyph_families(engine.fonts(), &pages);
        assert!(!families.is_empty());
        assert!(families
            .iter()
            .all(|f| !f.starts_with(crate::fonts::BOOK_FAMILY_PREFIX)));
    }

    /// SVG の `<text>` も、ほかの開いている本の字体を使わない。A を閉じたあとに並列で組んだ SVG の画素が、
    /// 新しい `Engine` で組んだものと同じになる。
    #[cfg(feature = "svg")]
    #[test]
    fn svg_text_does_not_use_the_fonts_of_other_open_books() {
        let svg_book = |width: u32| {
            let mut book = many_chapters_with_font(
                4,
                "HayateSwapFont_",
                font_with_widths("HayateSwapFont_", width),
            );
            for chapter in &mut book.chapters {
                chapter.xhtml = "<html><body><svg width=\"300\" height=\"80\" \
                     xmlns=\"http://www.w3.org/2000/svg\"><text x=\"10\" y=\"50\" \
                     font-size=\"40\" font-family=\"HayateSwapFont_\">wide</text></svg></body></html>"
                    .to_string().into();
            }
            book
        };
        let pixels = |pages: &[Page]| -> Vec<Vec<u8>> {
            pages
                .iter()
                .flat_map(|page| &page.items)
                .filter_map(|item| match item {
                    DisplayItem::Image(image) => Some(image.image.decode().unwrap().data.clone()),
                    _ => None,
                })
                .collect()
        };
        let fresh = Engine::builder().max_layout_threads(2).build();
        let want = pixels(
            &fresh
                .session(svg_book(50))
                .unwrap()
                .layout(&settings())
                .unwrap()
                .pages,
        );
        assert!(!want.is_empty());
        let engine = Engine::builder().max_layout_threads(2).build();
        let a = engine.session(svg_book(200)).unwrap();
        let mut b = engine.session(svg_book(50)).unwrap();
        drop(a);
        let got = pixels(&b.layout(&settings()).unwrap().pages);
        assert_eq!(got, want);
        let a_open = engine.session(svg_book(200)).unwrap();
        let again = pixels(&b.layout(&settings()).unwrap().pages);
        assert_eq!(again, want, "with another book open");
        drop(a_open);
    }

    /// 作業者を取り出している間に panic したら、取り出した作業者は置き場に戻らない。本の字体は残り、次の組版は動く。
    #[test]
    fn a_panic_while_workers_are_taken_does_not_put_them_back() {
        let mut book = many_chapters(12);
        book.fonts.insert(
            "f.ttf".to_string(),
            Arc::new(font_with_widths("HayateSwapFont_", 100)),
        );
        book.css_files.push((
            "s.css".to_string(),
            "@font-face { font-family: \"Emb\"; src: url(f.ttf); }".to_string(),
        ));
        let engine = Engine::builder().max_layout_threads(3).build();
        let mut session = engine.session(book).unwrap();
        let whole = session.layout(&settings()).unwrap();
        assert!(session.has_workers(), "the parallel path was taken");
        let registered = engine.fonts.lock().book_fonts.len();
        assert_eq!(registered, 1);

        // 取り出す前に落ちたときは、置き場にそのまま残る。
        fault::arm("session_layout");
        let failed = session.layout(&settings());
        fault::disarm();
        assert_eq!(
            failed.expect_err("a panic outside a chapter").kind(),
            ErrorKind::Panicked
        );
        assert!(session.has_workers(), "nothing was taken yet");

        // 取り出したあとに落ちたときは、戻らない。
        fault::arm("session_workers");
        let failed = session.layout(&settings());
        fault::disarm();
        let error = failed.expect_err("a panic while the workers are taken");
        assert_eq!(error.kind(), ErrorKind::Panicked);
        assert!(error
            .to_string()
            .contains("injected fault at session_workers"));
        assert!(!session.has_workers(), "the taken workers are not put back");
        assert_eq!(engine.fonts.lock().book_fonts.len(), registered);

        let again = session.layout(&settings()).unwrap();
        assert_eq!(format!("{:?}", again.pages), format!("{:?}", whole.pages));
        assert!(session.has_workers());
    }

    /// 作業者は Engine 側にあるので、本を替えても使い回され、結果は新しい `Engine` で組んだものと同じになる。
    #[test]
    fn workers_are_reused_for_the_next_book_and_the_result_is_the_same() {
        let engine = Engine::builder().max_layout_threads(3).build();
        let first = many_chapters(12);
        let mut second = many_chapters(9);
        second.title = "B".to_string();
        let mut a = engine.session(first).unwrap();
        a.layout(&settings()).unwrap();
        assert!(a.has_workers());
        drop(a);
        let mut b = engine.session(second.clone()).unwrap();
        let on_shared = b.layout(&settings()).unwrap();
        assert!(b.has_workers(), "the workers went back for the next one");

        let fresh = Engine::builder().max_layout_threads(3).build();
        let alone = fresh.session(second).unwrap().layout(&settings()).unwrap();
        assert_eq!(
            format!("{:?}", on_shared.pages),
            format!("{:?}", alone.pages)
        );
    }

    /// 同じ `Engine` の 2 つの session が同時に並列で組んでも、結果は 1 つずつ組んだものと同じで、置き場は壊れない。
    #[test]
    fn two_sessions_of_one_engine_can_lay_out_in_parallel_at_once() {
        let engine = Engine::builder().max_layout_threads(3).build();
        let book_a = Arc::new(many_chapters(12));
        let book_b = Arc::new(many_chapters(10));
        let reference = |book: &Book| {
            let fresh = Engine::builder().max_layout_threads(3).build();
            let laid = fresh
                .session(book.clone())
                .unwrap()
                .layout(&settings())
                .unwrap();
            format!("{:?}", laid.pages)
        };
        let (want_a, want_b) = (reference(&book_a), reference(&book_b));
        for _ in 0..3 {
            let mut sa = engine.session(book_a.clone()).unwrap();
            let mut sb = engine.session(book_b.clone()).unwrap();
            let (got_a, got_b) = std::thread::scope(|scope| {
                let a = scope.spawn(|| format!("{:?}", sa.layout(&settings()).unwrap().pages));
                let b = scope.spawn(|| format!("{:?}", sb.layout(&settings()).unwrap().pages));
                (a.join().unwrap(), b.join().unwrap())
            });
            assert_eq!(got_a, want_a);
            assert_eq!(got_b, want_b);
        }
        let pool = engine.fonts.lock();
        let held = pool.layout_workers.as_ref().map_or(0, |p| p.workers.len());
        assert!(held <= 8, "{held} workers are kept");
    }

    /// session は `Engine` を借りない。`Engine` を先に落としても、組めて、描ける字体も残る。
    #[test]
    fn a_session_does_not_borrow_its_engine() {
        let book = book_with_font(
            "Emb",
            font_with_widths("HayateSwapFont_", 100),
            "あいうえお",
        );
        let mut session = {
            let engine = Engine::new();
            engine.session(book).unwrap()
        };
        let pages = session.layout(&settings()).unwrap().pages;
        let glyph = pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .expect("a glyph");
        assert!(session
            .fonts()
            .glyph_image(crate::Glyph::new(glyph), 1.0)
            .ok()
            .flatten()
            .is_some());
    }

    /// 同じ本から作った session は、本の中身を分け合う。
    #[test]
    fn a_session_shares_the_book_it_is_given() {
        let book = Arc::new(many_chapters(2));
        let engine = Engine::new();
        let first = engine.session(Arc::clone(&book)).unwrap();
        let second = engine.session(Arc::clone(&book)).unwrap();
        assert!(std::ptr::eq(&first.book().chapters, &book.chapters));
        assert!(std::ptr::eq(&second.book().chapters, &book.chapters));
    }

    /// 字体が 1 つも無い `Engine` でも session は作れ、組むときに `NoFonts` を返す。
    #[test]
    fn a_session_can_be_made_without_any_font() {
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
        let mut session = engine.session(many_chapters(1)).expect("a session");
        let error = session.layout(&settings()).expect_err("no font");
        assert_eq!(error.kind(), ErrorKind::NoFonts);
    }

    /// 組む 5 つの入口は、守りの入口（`catch_panic`）から始まる。`_with` の無い入口は、
    /// `_with` の付く入口へそのまま渡す。
    #[test]
    fn the_layout_entry_points_start_inside_the_panic_guard() {
        let source = include_str!("session.rs");
        let production = &source[..source.find("#[cfg(test)]\nmod tests").unwrap()];
        let first_line = |name: &str| {
            let head = format!("pub fn {name}(");
            let at = production
                .find(&head)
                .unwrap_or_else(|| panic!("{name} がない"));
            let body = &production[at..];
            let open = body.find(" {\n").expect(name);
            body[open..].lines().nth(1).unwrap_or("").trim_start()
        };
        for name in [
            "layout",
            "layout_chapter",
            "layout_chapter_scroll",
            "fixed_layout_spread_page_typeset",
            "fixed_layout_single_page_typeset",
        ] {
            let plain = first_line(name);
            assert!(
                plain.starts_with(&format!("self.{name}_with(")),
                "{name} が {name}_with を呼んでいない: {plain:?}"
            );
            let guarded = first_line(&format!("{name}_with"));
            assert!(
                guarded.starts_with(&format!("self.catch_panic(stringify!({name})")),
                "{name}_with の本体が守りの入口から始まっていない: {guarded:?}"
            );
        }
    }

    /// システムの字体の面を、直接足す（鍵を作り直す）。
    fn add_system_face(engine: &Engine, font: Vec<u8>) -> Vec<fontdb::ID> {
        let mut state = engine.fonts.lock();
        let ids = state
            .system
            .db_mut()
            .load_font_source(fontdb::Source::Binary(Arc::new(font)))
            .to_vec();
        state.refresh_environment_key();
        ids
    }

    fn remove_system_faces(engine: &Engine, ids: &[fontdb::ID]) {
        let mut state = engine.fonts.lock();
        for id in ids {
            state.system.db_mut().remove_face(*id);
        }
        state.refresh_environment_key();
    }

    fn engine_with_font(bytes: &[u8]) -> Engine {
        let mut engine = Engine::builder().system_fonts(false).build();
        engine.load_user_font_bytes(bytes).unwrap();
        engine
    }

    #[test]
    fn the_same_fonts_give_the_same_key() {
        let a = Engine::builder().system_fonts(false).build();
        let b = Engine::builder().system_fonts(false).build();
        assert_eq!(a.layout_environment_key(), b.layout_environment_key());
        let a = Engine::new();
        let b = Engine::new();
        assert_eq!(a.layout_environment_key(), b.layout_environment_key());
        assert_eq!(a.layout_environment_key(), a.layout_environment_key());
    }

    #[test]
    fn a_user_font_changes_the_key_and_the_same_font_again_does_not() {
        let mut engine = Engine::builder().system_fonts(false).build();
        let empty = engine.layout_environment_key();
        engine
            .load_user_font_bytes(&font_with_widths("HayateSwapFont_", 100))
            .unwrap();
        let one = engine.layout_environment_key();
        assert_ne!(one, empty);
        engine
            .load_user_font_bytes(&font_with_widths("HayateSwapFont_", 100))
            .unwrap();
        assert_eq!(engine.layout_environment_key(), one);
        engine
            .load_user_font_bytes(&font_with_widths("HayateOtherFnt_", 100))
            .unwrap();
        assert_ne!(engine.layout_environment_key(), one);
    }

    /// 長さが同じで中身が違う字体は、別の鍵になる（家族名も同じにしてある）。
    #[test]
    fn user_fonts_of_the_same_length_and_name_give_other_keys() {
        let narrow = font_with_widths("HayateSwapFont_", 80);
        let wide = font_with_widths("HayateSwapFont_", 120);
        assert_eq!(narrow.len(), wide.len());
        assert_ne!(narrow, wide);
        assert_ne!(
            engine_with_font(&narrow).layout_environment_key(),
            engine_with_font(&wide).layout_environment_key()
        );
        assert_eq!(
            engine_with_font(&narrow).layout_environment_key(),
            engine_with_font(&narrow).layout_environment_key()
        );
    }

    /// 利用者の字体は足した順（面の番号の順）に鍵へ入る。同じ点数の字体は番号の小さいほうが選ばれるので、
    /// 順が違えば組みが変わりうる。同じ順なら同じ鍵になる。
    #[test]
    fn the_key_depends_on_the_order_user_fonts_were_loaded() {
        let a = font_with_widths("HayateSwapFont_", 100);
        let b = font_with_widths("HayateOtherFnt_", 90);
        let keyed = |order: [&Vec<u8>; 2]| {
            let mut engine = Engine::builder().system_fonts(false).build();
            engine.load_user_font_bytes(order[0]).unwrap();
            engine.load_user_font_bytes(order[1]).unwrap();
            engine.layout_environment_key()
        };
        assert_eq!(keyed([&a, &b]), keyed([&a, &b]));
        assert_eq!(keyed([&b, &a]), keyed([&b, &a]));
        assert_ne!(keyed([&a, &b]), keyed([&b, &a]));
    }

    /// システムの字体の集まりが変わると変わる。名前・太さ・傾きのどれが変わっても。
    #[test]
    fn a_change_in_the_fonts_of_the_system_changes_the_key() {
        let engine = Engine::builder().system_fonts(false).build();
        let before = engine.layout_environment_key();
        let regular = add_system_face(&engine, static_font("HayateWeightFnt", 400));
        let with_regular = engine.layout_environment_key();
        assert_ne!(with_regular, before);
        let bold = add_system_face(&engine, static_font("HayateWeightFnt", 700));
        let with_both = engine.layout_environment_key();
        assert_ne!(with_both, with_regular);
        remove_system_faces(&engine, &bold);
        assert_eq!(engine.layout_environment_key(), with_regular);
        // 同じ名前で太さだけが違う面は、別の鍵。
        remove_system_faces(&engine, &regular);
        assert_eq!(engine.layout_environment_key(), before);
        add_system_face(&engine, static_font("HayateWeightFnt", 700));
        assert_ne!(engine.layout_environment_key(), with_regular);
        // 同じ面を足しても、並べ替えても同じ鍵になる（面の番号ではなく、面の情報から作る）。
        let other = Engine::builder().system_fonts(false).build();
        add_system_face(&other, static_font("HayateWeightFnt", 700));
        assert_eq!(
            other.layout_environment_key(),
            engine.layout_environment_key()
        );
    }

    /// 家族名の地域（ロケール）が違うと、代わりの字体の選び方が変わるので、鍵も変わる。
    #[test]
    fn the_locale_of_the_font_system_changes_the_key() {
        let key = |locale: &str| {
            let system = crate::fonts::new_font_system(locale.to_string(), fontdb::Database::new());
            Fonts::new(system).environment_key()
        };
        assert_eq!(key("ja-JP"), key("ja-JP"));
        assert_ne!(key("ja-JP"), key("zh-CN"));
        // 鍵に入るのは地域なので、同じ地域になる文字列は同じ鍵になる（言語が決まらないものは日本）。
        assert_eq!(key("ja-JP"), key("ja"));
        assert_eq!(key("ja-JP"), key("en-US"));
        assert_ne!(key("ja-JP"), key("ko"));
        assert_ne!(key("zh-TW"), key("zh-HK"));
    }

    /// 鍵は、標準ライブラリの `Hash` に依らず、字体の中身は、利用者の字体と本の字体で同じ計算
    /// （`font_key`）で見分ける。
    #[test]
    fn the_key_does_not_use_the_standard_hasher() {
        let source = include_str!("fonts.rs");
        let production = &source[..source.find("#[cfg(test)]\nmod tests").unwrap()];
        for word in [
            ["Default", "Hasher"].concat(),
            ["std::hash", "::Hash"].concat(),
        ] {
            assert!(!production.contains(&word), "{word}");
        }
        let lib = include_str!("lib.rs");
        let load = &lib[lib.find("pub fn load_user_font_bytes").unwrap()..];
        let load = &load[..load.find("pub fn load_user_font_file").unwrap()];
        assert!(load.contains("fonts::font_key(bytes)"));
        assert!(!load.contains("fnv1a64"));
    }

    /// 本の字体は `Engine` の鍵に入らない。本を開いても閉じても、`Engine` の鍵は開く前と同じ。
    #[test]
    fn the_key_of_the_engine_comes_back_after_a_book_is_closed() {
        let engine = Engine::new();
        let before = engine.layout_environment_key();
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "abc");
        let mut session = engine.session(book).unwrap();
        assert_eq!(book_font_count(&engine), 1);
        assert_eq!(engine.layout_environment_key(), before);
        let laid_out = session.layout(&settings()).unwrap();
        assert_eq!(engine.layout_environment_key(), before);
        drop(session);
        assert_eq!(engine.layout_environment_key(), before);
        assert_eq!(book_font_count(&engine), 1, "the pages still hold it");
        drop(laid_out);
        assert_eq!(book_font_count(&engine), 0);
        assert_eq!(engine.layout_environment_key(), before);
        // 世代の番号は鍵と別で、字体を足す・外すだけでは鍵は変わらない。
        assert_eq!(Engine::new().layout_environment_key(), before);
    }

    #[test]
    fn the_key_of_a_session_adds_the_fonts_of_its_own_book() {
        let engine = Engine::builder().system_fonts(false).build();
        let plain = engine.session(BookParts::default().into_book()).unwrap();
        assert_eq!(
            plain.layout_environment_key(),
            engine.layout_environment_key()
        );

        let narrow = book_with_font("Emb", font_with_widths("HayateSwapFont_", 80), "abc");
        let wide = book_with_font("Emb", font_with_widths("HayateSwapFont_", 120), "abc");
        let a = engine.session(narrow.clone()).unwrap();
        let b = engine.session(wide).unwrap();
        assert_ne!(a.layout_environment_key(), engine.layout_environment_key());
        assert_ne!(a.layout_environment_key(), b.layout_environment_key());

        // 同じ字体の本は、別の session でも、別の `Engine` でも同じ鍵。
        let again = engine.session(narrow.clone()).unwrap();
        assert_eq!(again.layout_environment_key(), a.layout_environment_key());
        let elsewhere = Engine::builder().system_fonts(false).build();
        assert_eq!(
            elsewhere
                .session(narrow.clone())
                .unwrap()
                .layout_environment_key(),
            a.layout_environment_key()
        );
    }

    /// ほかの本の字体は、この本の字体に使われないので、鍵に入らない。ほかの本を開いても閉じても変わらない。
    #[test]
    fn opening_and_closing_other_books_does_not_change_the_key_of_a_session() {
        let engine = Engine::builder().system_fonts(false).build();
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "abc");
        let session = engine.session(book).unwrap();
        let key = session.layout_environment_key();
        let engine_key = engine.layout_environment_key();
        for percent in [80, 90, 110] {
            let other = engine
                .session(book_with_font(
                    "Emb",
                    font_with_widths("HayateSwapFont_", percent),
                    "abc",
                ))
                .unwrap();
            assert_eq!(session.layout_environment_key(), key);
            assert_eq!(engine.layout_environment_key(), engine_key);
            drop(other);
            assert_eq!(session.layout_environment_key(), key);
        }
        assert_eq!(book_font_count(&engine), 1);
    }

    /// 組んだ結果は、組み始めたときの鍵を持つ。あとで字体を足しても、組んだ結果の鍵は変わらない。
    #[test]
    fn a_layout_keeps_the_key_it_was_made_with() {
        let mut engine = Engine::new();
        let book = book_with_font("Emb", font_with_widths("HayateSwapFont_", 100), "abc");
        let mut session = engine.session(book).unwrap();
        let before = session.layout_environment_key();
        let whole = session.layout(&settings()).unwrap();
        let chapter = session.layout_chapter(0, &settings()).unwrap();
        let scroll = session
            .layout_chapter_scroll(0, &settings(), ScrollMode::Flow)
            .unwrap();
        for key in [
            whole.layout_environment_key(),
            chapter.layout_environment_key(),
            scroll.layout_environment_key(),
        ] {
            assert_eq!(key, before);
        }
        engine
            .load_user_font_bytes(&font_with_widths("HayateOtherFnt_", 100))
            .unwrap();
        let after = session.layout_environment_key();
        assert_ne!(after, before);
        assert_eq!(whole.layout_environment_key(), before);
        assert_eq!(scroll.layout_environment_key(), before);
        let again = session.layout_chapter(0, &settings()).unwrap();
        assert_eq!(again.layout_environment_key(), after);
    }

    /// 総称（serif など）の行き先を、直接変える（鍵を作り直す）。
    fn set_generic_families(engine: &Engine, names: [&str; 5]) {
        let mut state = engine.fonts.lock();
        let db = state.system.db_mut();
        db.set_serif_family(names[0]);
        db.set_sans_serif_family(names[1]);
        db.set_monospace_family(names[2]);
        db.set_cursive_family(names[3]);
        db.set_fantasy_family(names[4]);
        state.refresh_environment_key();
    }

    /// 鍵は保存した記録に入るので、実行・Rust の版・環境が変わっても、同じ字体には同じ値になる。この値は、
    /// 計算の手順（家族名・太さ・傾き・幅・面の番号・等幅か・PostScript 名を面ごとに混ぜ、整列し、
    /// 漢字の字体の地域の番号・総称の行き先と並べる）を、このコードと別の短い書き方（Python）で確かめて決めた。
    /// 総称の行き先は既定が環境で違うので、テストの中で決めている。変えるときは、版も上げる。
    // 組み込んだ辞書の機能は鍵に入るので、機能の組み合わせごとに値を持つ。
    #[test]
    fn the_key_is_a_fixed_number() {
        if std::env::var_os("HAYATE_TEST_FONT").is_some() {
            return;
        }
        let engine = Engine::builder().system_fonts(false).build();
        set_generic_families(
            &engine,
            [
                "FixedSerif",
                "FixedSans",
                "FixedMono",
                "FixedCursive",
                "FixedFantasy",
            ],
        );
        assert_eq!(engine.layout_environment_key().0, FIXED_KEY);
    }

    /// 面が同じで、総称の行き先だけが違う `Engine` は、別の鍵になる。5 つのどれでも。
    #[test]
    fn where_the_generic_families_point_changes_the_key() {
        let same = ["FamA", "FamB", "FamC", "FamD", "FamE"];
        let key = |names: [&str; 5]| {
            let engine = Engine::builder().system_fonts(false).build();
            set_generic_families(&engine, names);
            engine.layout_environment_key()
        };
        assert_eq!(key(same), key(same));
        for i in 0..5 {
            let mut other = same;
            other[i] = "FamOther";
            assert_ne!(key(same), key(other), "generic family {i}");
        }
    }

    /// 面の等幅の印と PostScript 名も鍵に入る（同じ家族名・太さ・傾き・幅でも）。
    #[test]
    fn the_monospaced_flag_and_the_postscript_name_change_the_key() {
        let key = |font: Vec<u8>| {
            let engine = Engine::builder().system_fonts(false).build();
            add_system_face(&engine, font);
            engine.layout_environment_key()
        };
        let plain = static_font("HayateWeightFnt", 400);
        assert_eq!(key(plain.clone()), key(plain.clone()));
        assert_ne!(key(plain.clone()), key(monospaced(plain.clone())));
        // PostScript 名（"…-Regular"）だけを変える。名前表には 1 バイトの綴りと UTF-16 の綴りがある。
        let mut renamed = plain.clone();
        let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
        for (from, to) in [
            (b"-Regular".to_vec(), b"-Special".to_vec()),
            (utf16("-Regular"), utf16("-Special")),
        ] {
            let mut at = 0;
            while let Some(i) = renamed[at..].windows(from.len()).position(|w| w == from) {
                renamed[at + i..at + i + from.len()].copy_from_slice(&to);
                at += i + from.len();
            }
        }
        assert_ne!(renamed, plain);
        assert_ne!(key(plain), key(renamed));
    }

    /// 組んでいる途中に字体が足されたら、結果の鍵は、組み始めの鍵でも組み終わりの鍵でもなく、
    /// どの字体の集まりにも合わない値になる。足す時機は、組みの途中の決まった場所（試験用の
    /// 引っかけ）で決めるので、時間には頼らない。
    fn font_added_while_laying_out(engine: &Engine, hook: &'static str) {
        let fonts = engine.fonts.clone();
        crate::book::fault::hook(hook, move || {
            let mut state = fonts.lock();
            state
                .system
                .db_mut()
                .load_font_source(fontdb::Source::Binary(Arc::new(static_font(
                    "HayateMidLayout",
                    400,
                ))));
            state.refresh_environment_key();
        });
    }

    fn assert_mixed_key(
        key: LayoutEnvironmentKey,
        before: LayoutEnvironmentKey,
        after: LayoutEnvironmentKey,
    ) {
        assert_ne!(before, after);
        assert_ne!(key, before);
        assert_ne!(key, after);
        assert_eq!(key, settled_key(before, after));
    }

    #[test]
    fn a_font_added_during_a_serial_layout_gives_a_key_that_matches_nothing() {
        let engine = Engine::builder().system_fonts(false).build();
        let book = Arc::new(book_with_font(
            "Emb",
            font_with_widths("HayateSwapFont_", 100),
            "abc",
        ));
        let mut session = engine.session(book.clone()).unwrap();
        let before = session.layout_environment_key();
        // 何も足さなければ、組み始めの鍵のまま。
        let quiet = session.layout(&settings()).unwrap();
        assert_eq!(quiet.layout_environment_key(), before);
        font_added_while_laying_out(&engine, "session_layout");
        let mixed = session.layout(&settings()).unwrap();
        let after = session.layout_environment_key();
        assert_mixed_key(mixed.layout_environment_key(), before, after);
        // この鍵で作った記録は、足す前の鍵にも足したあとの鍵にも合わない。
        let cache = crate::cache::PaginationCache::from_pages(
            &book,
            &settings(),
            mixed.layout_environment_key(),
            &mixed.pages,
        );
        assert!(cache.check(&book, &settings(), before).is_err());
        assert!(cache.check(&book, &settings(), after).is_err());
        // 組み直せば、足したあとの鍵になる。
        let again = session.layout(&settings()).unwrap();
        assert_eq!(again.layout_environment_key(), after);
    }

    #[test]
    fn a_font_added_during_a_parallel_layout_gives_a_key_that_matches_nothing() {
        let engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(3)
            .build();
        let mut session = engine
            .session(many_chapters_with_font(
                12,
                "EmbB",
                font_with_widths("HayateSwapFont_", 120),
            ))
            .unwrap();
        let before = session.layout_environment_key();
        font_added_while_laying_out(&engine, "session_workers");
        let mixed = session.layout(&settings()).unwrap();
        let after = session.layout_environment_key();
        assert_mixed_key(mixed.layout_environment_key(), before, after);
    }

    #[test]
    fn a_font_added_during_a_chapter_layout_gives_a_key_that_matches_nothing() {
        let engine = Engine::builder().system_fonts(false).build();
        let mut session = engine
            .session(book_with_font(
                "Emb",
                font_with_widths("HayateSwapFont_", 100),
                "abc",
            ))
            .unwrap();
        let before = session.layout_environment_key();
        font_added_while_laying_out(&engine, "session_layout");
        // 章ごとの入口は `session_layout` の引っかけを通らないので、守りの入口に直接つなぐ。
        let result = session.catch_panic("probe", |session| {
            crate::book::fault::check("session_layout");
            let shared = &layout::RunShared::for_call(None, Default::default());
            session.layout_chapter_unguarded(0, &settings(), shared)
        });
        let (key, _) = result.unwrap();
        assert_mixed_key(key, before, session.layout_environment_key());
    }

    /// 組んだあとで字体を足しても、記録に組んだときの鍵が付いていれば、足したあとの鍵では合わない
    /// （古い境に新しい鍵が付かない）。
    #[test]
    fn a_cache_made_before_a_font_was_added_does_not_match_after() {
        use crate::cache::{CacheError, PaginationCache, StaleReason};
        let mut engine = Engine::builder().system_fonts(false).build();
        let book = many_chapters(3);
        let mut session = engine.session(book.clone()).unwrap();
        let laid_out = session.layout(&settings()).unwrap();
        let cache = PaginationCache::from_pages(
            &book,
            &settings(),
            laid_out.layout_environment_key(),
            &laid_out.pages,
        );
        assert!(cache
            .check(&book, &settings(), session.layout_environment_key())
            .is_ok());
        engine
            .load_user_font_bytes(&font_with_widths("HayateSwapFont_", 100))
            .unwrap();
        let after = session.layout_environment_key();
        assert_eq!(
            cache.check(&book, &settings(), after),
            Err(CacheError::Stale(StaleReason::Environment))
        );
        // 今の鍵を渡して作った記録は、今の鍵に合う（組んだ時の鍵とは別）。
        let remade = PaginationCache::from_pages(&book, &settings(), after, &laid_out.pages);
        assert!(remade.check(&book, &settings(), after).is_ok());
        assert_ne!(remade, cache);
    }

    /// 章を 1 つずつ組んでページを捨てる使い方でも、章ごとの鍵が同じなら、1 つの記録にまとめられ、
    /// 本全体を組んだ記録と同じになる。
    #[test]
    fn chapters_laid_out_one_at_a_time_join_into_one_cache() {
        use crate::cache::PaginationCache;
        let engine = Engine::builder().system_fonts(false).build();
        let book = many_chapters(4);
        let mut session = engine.session(book.clone()).unwrap();
        let whole = session.layout(&settings()).unwrap();
        let from_whole = PaginationCache::from_pages(
            &book,
            &settings(),
            whole.layout_environment_key(),
            &whole.pages,
        );
        let mut pages = Vec::new();
        let mut keys = Vec::new();
        for chapter in 0..book.chapters.len() {
            let laid_out = session.layout_chapter(chapter, &settings()).unwrap();
            keys.push(laid_out.layout_environment_key());
            pages.extend(laid_out.pages);
        }
        assert!(keys.windows(2).all(|pair| pair[0] == pair[1]));
        assert_eq!(keys[0], whole.layout_environment_key());
        let joined = PaginationCache::from_pages(&book, &settings(), keys[0], &pages);
        assert_eq!(joined, from_whole);
        assert_eq!(
            PaginationCache::from_text(&joined.to_text()).unwrap(),
            joined
        );
    }

    /// `fault-{name}` で始まる `href` を持つ、12 章の本。`name` はテストごとに違う名前にする。
    fn faulty_chapters(name: &str) -> Book {
        let mut book = many_chapters(12);
        for (i, chapter) in book.chapters.iter_mut().enumerate() {
            chapter.href = format!("fault-{name}-{i}.xhtml");
        }
        book
    }

    /// 1 章ずつ組む Engine と、並列に組む Engine。
    fn serial_and_parallel() -> [Engine; 2] {
        [1, 3].map(|threads| Engine::builder().max_layout_threads(threads).build())
    }

    fn chapter_texts(layout: &Layout, chapter_index: usize) -> Vec<String> {
        layout
            .pages
            .iter()
            .filter(|page| page.chapter_index == chapter_index)
            .map(|page| format!("{page:?}"))
            .collect()
    }

    /// 組版が落ちる章と読めない章も、`paginate` の境と警告とエラーは `layout` と同じ。
    #[test]
    fn paginate_agrees_with_layout_when_chapters_fail() {
        use crate::book::fault::arm_chapter;
        use crate::book::read_fault::{arm, Part};

        fn both(session: &mut BookSession) -> [Result<(Vec<ChapterRange>, Vec<LayoutWarning>)>; 2] {
            let laid_out = session.layout(&settings()).map(|layout| {
                let ranges = layout.pages.iter().map(|p| p.range()).collect();
                (ranges, layout.warnings)
            });
            let counted = session.paginate(&settings()).map(|paginated| {
                let pagination = paginated.pagination;
                let ranges = (0..pagination.page_count())
                    .filter_map(|i| pagination.page_range(i))
                    .collect();
                (ranges, paginated.warnings)
            });
            [laid_out, counted]
        }

        fn same(session: &mut BookSession, failed: usize, what: &str) {
            let [laid_out, counted] = both(session);
            let (laid_out, counted) = (laid_out.unwrap(), counted.unwrap());
            assert_eq!(counted, laid_out, "{what}");
            assert_eq!(counted.1.len(), failed, "{what}");
        }

        for (n, engine) in serial_and_parallel().into_iter().enumerate() {
            let name = format!("paged-{n}");
            let href = format!("fault-{name}-1.xhtml");
            let mut session = engine.session(faulty_chapters(&name)).unwrap();
            same(&mut session, 0, "clean");
            // 1 度だけ落ちる章。並列では呼んだスレッドで組み直して読める。
            // 1 スレッドでは代わりのページになる。
            {
                let once = usize::from(n == 0);
                let armed = arm_chapter(&href, 1);
                let [laid_out, _] = both(&mut session);
                drop(armed);
                assert_eq!(laid_out.unwrap().1.len(), once, "once");
                let armed = arm_chapter(&href, 1);
                let laid_out = session.layout(&settings()).unwrap();
                drop(armed);
                let armed = arm_chapter(&href, 1);
                let counted = session.paginate(&settings()).unwrap();
                drop(armed);
                assert_eq!(counted.warnings, laid_out.warnings, "once {n}");
                assert_eq!(counted.pagination, laid_out.pagination(), "once {n}");
            }
            let armed = arm_chapter(&href, usize::MAX);
            same(&mut session, 1, "every time");
            drop(armed);
            let armed = arm(&href, Part::Xhtml, ErrorKind::Corrupt);
            same(&mut session, 1, "unreadable");
            drop(armed);
            let armed = arm(&href, Part::Xhtml, ErrorKind::Io);
            for result in both(&mut session) {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::Io);
            }
            drop(armed);
        }
    }

    /// 読めない章の知らせのページは、ほかの章と同じ本の余白で組む。
    #[test]
    fn the_notice_page_has_the_margins_of_the_other_pages() {
        use crate::book::read_fault::{arm, Part};
        let engine = serial_and_parallel().into_iter().next().unwrap();
        let mut book = faulty_chapters("notice-margins");
        book.css.push_str("@page { margin: 10px 20px 30px 40px }");
        let mut session = engine.session(book).unwrap();
        let armed = arm(
            "fault-notice-margins-1.xhtml",
            Part::Xhtml,
            ErrorKind::Corrupt,
        );
        let mut settings = settings();
        settings.margin = None;
        let normal = session.layout_chapter(0, &settings).unwrap();
        let broken = session.layout_chapter(1, &settings).unwrap();
        drop(armed);
        assert_eq!(broken.warnings.len(), 1);
        assert_eq!(
            broken.pages[0].content_rect(),
            normal.pages[0].content_rect()
        );
    }

    #[test]
    fn a_broken_chapter_becomes_one_notice_page_and_leaves_the_others() {
        use crate::book::read_fault::{arm, Part};
        for (n, engine) in serial_and_parallel().into_iter().enumerate() {
            for (part, part_name) in [(Part::Xhtml, "xhtml"), (Part::Css, "css")] {
                let name = format!("broken-{part_name}-{n}");
                let book = faulty_chapters(&name);
                let mut session = engine.session(book).unwrap();
                let clean = session.layout(&settings()).unwrap();
                // 読み直せる種類でない失敗は、どれも章だけの失敗にする。
                let kind = if part == Part::Css {
                    ErrorKind::Unsupported
                } else {
                    ErrorKind::Corrupt
                };
                let armed = arm(&format!("fault-{name}-1.xhtml"), part, kind);
                let whole = session.layout(&settings()).unwrap();
                let one = session.layout_chapter(1, &settings()).unwrap();
                drop(armed);
                for layout in [&whole, &one] {
                    assert_eq!(layout.warnings.len(), 1);
                    let warning = &layout.warnings[0];
                    assert_eq!(warning.kind, LayoutWarningKind::ChapterFailed);
                    assert_eq!(warning.chapter_index, Some(1));
                    assert!(warning.message.starts_with("layout_chapter 1: "));
                    assert_eq!(chapter_texts(layout, 1).len(), 1);
                }
                assert_eq!(chapter_texts(&whole, 1), chapter_texts(&one, 1));
                for chapter in (0..12).filter(|&c| c != 1) {
                    assert_eq!(
                        chapter_texts(&whole, chapter),
                        chapter_texts(&clean, chapter)
                    );
                }
                let order: Vec<_> = whole.pages.iter().map(|p| p.chapter_index).collect();
                assert!(order.windows(2).all(|w| w[0] <= w[1]));
            }
        }
    }

    #[test]
    fn a_read_that_may_succeed_later_fails_the_whole_call() {
        use crate::book::read_fault::{arm, Part};
        for (n, engine) in serial_and_parallel().into_iter().enumerate() {
            let name = format!("unread-{n}");
            let mut session = engine.session(faulty_chapters(&name)).unwrap();
            let clean = format!("{:?}", session.layout(&settings()).unwrap().pages);
            let armed = arm(&format!("fault-{name}-5.xhtml"), Part::Xhtml, ErrorKind::Io);
            let whole = session.layout(&settings()).map(drop);
            let one = session.layout_chapter(5, &settings()).map(drop);
            let scroll = session
                .layout_chapter_scroll(5, &settings(), ScrollMode::Flow)
                .map(drop);
            drop(armed);
            for result in [whole, one, scroll] {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::Io);
            }
            let again = session.layout(&settings()).unwrap();
            assert!(again.warnings.is_empty());
            assert_eq!(format!("{:?}", again.pages), clean);
        }
    }

    /// 章の本文と CSS は 1 度しか読まないので、2 度目の読み取りが失敗する本でも、中身の欠けた章にならない。
    #[test]
    fn a_chapter_is_read_once_in_a_layout() {
        use crate::book::read_fault::{arm_after, Part};
        for (part, part_name) in [(Part::Xhtml, "xhtml"), (Part::Css, "css")] {
            let name = format!("once-{part_name}");
            let engine = Engine::new();
            let mut session = engine.session(faulty_chapters(&name)).unwrap();
            let clean = format!(
                "{:?}",
                session.layout_chapter(2, &settings()).unwrap().pages
            );
            let armed = arm_after(&format!("fault-{name}-2.xhtml"), part, ErrorKind::Io, 1);
            let layout = session.layout_chapter(2, &settings()).unwrap();
            let next = session.layout_chapter(2, &settings()).map(drop);
            drop(armed);
            assert_eq!(format!("{:?}", layout.pages), clean);
            assert_eq!(next.unwrap_err().kind(), ErrorKind::Io);
        }
    }

    /// 欧文の本かの見本を読めなかったときは、答えを覚えない。組む章が読めても、本文の字体が
    /// 決まらないので、その呼び出しは失敗にする。
    #[test]
    fn a_failed_sample_of_the_book_is_not_remembered() {
        use crate::book::read_fault::{arm, Part};
        let mut book = faulty_chapters("sample");
        book.metadata.language = Some("en".to_string());
        let engine = Engine::new();
        let mut session = engine.session(book).unwrap();
        let armed = arm("fault-sample-0.xhtml", Part::Xhtml, ErrorKind::Io);
        let error = session.layout_chapter(3, &settings()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Io);
        assert_eq!(session.mostly_cjk.get(), None);
        drop(armed);
        session.layout_chapter(3, &settings()).unwrap();
        assert_eq!(session.mostly_cjk.get(), Some(&true));
    }

    #[test]
    fn an_unreadable_chapter_does_not_share_the_key_of_an_empty_one() {
        use crate::book::read_fault::{arm, Part};
        let book = faulty_chapters("keyed");
        let mut emptied = book.clone();
        emptied.chapters[2].xhtml = String::new().into();
        let readable = crate::cache::book_cache_key(&book);
        let armed = arm("fault-keyed-2.xhtml", Part::Xhtml, ErrorKind::Io);
        let unreadable = crate::cache::book_cache_key(&book);
        drop(armed);
        assert_ne!(unreadable, readable);
        assert_ne!(unreadable, crate::cache::book_cache_key(&emptied));
        assert_eq!(crate::cache::book_cache_key(&book), readable);
    }

    /// `fault-{name}` を名前に入れた画像・字体・リンク先を使う本。章 0 が章 1 へリンクし、章 0 に `body` を置く。
    fn book_with_resources(name: &str, body: &str, css: &str) -> Book {
        let mut book = faulty_chapters(name);
        let file = format!("fault-{name}");
        book.chapters[0].xhtml = format!(
            "<html><body><p><a href=\"{file}-1.xhtml#to\">次へ</a></p>{body}</body></html>"
        )
        .into();
        book.chapters[1].xhtml = "<html><body><p id=\"to\">先の章</p></body></html>"
            .to_string()
            .into();
        book.css = css.to_string();
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        book.images.insert(format!("{file}.png"), png.into());
        book
    }

    #[cfg(feature = "svg")]
    #[test]
    fn copies_of_svg_past_the_limit_of_a_layout_are_told_and_left_out() {
        let svg = "<svg width=\"40\" height=\"40\"><rect width=\"40\" height=\"40\"/></svg>";
        let other = "<svg width=\"30\" height=\"30\"><rect width=\"30\" height=\"30\"/></svg>";
        let mut book = book_with_resources("copies", &format!("{svg}<p>本文</p>{other}"), "");
        book.images.clear();
        let engine = Engine::new();
        let mut session = engine.session(book).unwrap();
        let images = |warnings: &[LayoutWarning], pages: &[crate::display::Page]| {
            let kinds: Vec<_> = warnings.iter().map(|w| w.kind).collect();
            let images = pages
                .iter()
                .flat_map(|page| &page.items)
                .filter(|item| matches!(item, crate::display::DisplayItem::Image(_)))
                .count();
            (kinds, images)
        };
        let all = session.layout_chapter(0, &settings()).unwrap();
        assert_eq!(images(&all.warnings, &all.pages), (vec![], 2));

        // 1 つ分しか残らないので、後の 1 つは置かずに知らせる。
        layout::TEST_COPY_BYTES.set(Some(svg.len() + 40));
        let limited = session.layout_chapter(0, &settings()).unwrap();
        layout::TEST_COPY_BYTES.set(None);
        assert_eq!(
            images(&limited.warnings, &limited.pages),
            (vec![LayoutWarningKind::ImageUnreadable], 1)
        );
    }

    #[test]
    fn an_img_that_the_book_does_not_hold_is_told_by_its_name() {
        let html = "<p>本文</p><img src=\"nowhere.png\" alt=\"無い絵\">\
            <img src=\"nowhere.png\"><img src=\"https://example.com/a.png\">\
            <img src=\"data:image/png;base64,//8=\">\
            <img src=\"DaTa:image/png;base64,//9=\">\
            <img src=\"da&#9;ta:image/png;base64,//7=\"><p>本文</p>";
        let book = book_with_resources("missing-img", html, "");
        let layout = Engine::new()
            .session(book)
            .unwrap()
            .layout_chapter(0, &settings())
            .unwrap();
        let told: Vec<_> = layout
            .warnings
            .iter()
            .map(|w| {
                assert_eq!(w.kind, LayoutWarningKind::ImageUnreadable);
                w.message.clone()
            })
            .collect();
        // 同じ名前は 1 回。名前の順。
        assert_eq!(told.len(), 3, "{told:?}");
        assert!(told[0].contains("a data: image"), "{told:?}");
        assert!(told[1].contains("https://example.com/a.png"), "{told:?}");
        assert!(told[2].contains("nowhere.png"), "{told:?}");
    }

    #[cfg(feature = "svg")]
    #[test]
    fn a_data_image_is_drawn_wherever_a_file_is() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([10, 10, 10, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        // base64 を作る代わりに、全部の byte を `%` で書く。
        let percent: String = png.iter().map(|b| format!("%{b:02X}")).collect();
        let raster = format!("data:image/png,{percent}");
        let wrong_type = format!("data:text/plain,{percent}");
        let svg = "data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='8' \
            height='8'><rect width='8' height='8' transform='scale(1)'/></svg>";
        let box_ = "width:40px;height:40px";
        let cases = [
            ("img", format!("<img src=\"{raster}\">"), String::new()),
            (
                "wrong type",
                format!("<img src=\"{wrong_type}\">"),
                String::new(),
            ),
            (
                "srcset",
                format!("<img srcset=\"{raster} 1x\">"),
                String::new(),
            ),
            (
                "picture",
                format!("<picture><source srcset=\"{raster}\"><img src=\"\"></picture>"),
                String::new(),
            ),
            (
                "svg img",
                format!("<img src=\"{}\">", svg.replace('<', "&lt;")),
                String::new(),
            ),
            (
                "svg image",
                format!(
                    "<svg width=\"40\" height=\"40\"><image href=\"{raster}\" width=\"40\" \
                     height=\"40\"/></svg>"
                ),
                String::new(),
            ),
            (
                "background",
                "<div class=\"b\">背景</div>".to_string(),
                format!(".b {{ {box_}; background-image: url({raster}) }}"),
            ),
            (
                "svg background",
                "<div class=\"b\">背景</div>".to_string(),
                format!(".b {{ {box_}; background: url(\"{svg}\") no-repeat }}"),
            ),
            (
                "inline style",
                format!("<div style=\"{box_};background-image:url({raster})\">背景</div>"),
                String::new(),
            ),
            (
                "custom property",
                "<div class=\"b\">背景</div>".to_string(),
                format!(".b {{ {box_}; --a: url({raster}); background-image: var(--a) }}"),
            ),
            (
                "image-set",
                "<div class=\"b\">背景</div>".to_string(),
                format!(".b {{ {box_}; background-image: image-set(\"{raster}\" 1x) }}"),
            ),
            (
                "content",
                "<div class=\"b\">項目</div>".to_string(),
                format!(".b::before {{ content: -webkit-image-set(url({raster}) 2x) }}"),
            ),
            (
                "border",
                "<div class=\"b\">線</div>".to_string(),
                format!(".b {{ border: 8px solid; border-image: url({raster}) 2 }}"),
            ),
            (
                "list",
                "<ul class=\"b\"><li>項目</li></ul>".to_string(),
                format!(".b li {{ list-style-image: url({raster}) }}"),
            ),
        ];
        for (name, body, css) in cases {
            let mut book = faulty_chapters(name);
            book.chapters[0].xhtml = format!("<html><body>{body}</body></html>").into();
            book.css = css;
            let layout = Engine::new()
                .session(book)
                .unwrap()
                .layout_chapter(0, &settings())
                .unwrap();
            assert!(layout.warnings.is_empty(), "{name}: {:?}", layout.warnings);
            let images: Vec<_> = layout
                .pages
                .iter()
                .flat_map(|page| page.items.iter())
                .filter_map(|item| match item {
                    crate::display::DisplayItem::Image(image) => Some(image),
                    _ => None,
                })
                .collect();
            assert!(!images.is_empty(), "{name}");
            for image in images {
                let href = image.href().unwrap_or("");
                assert!(href.len() < 60, "{name}: {}", href.len());
            }
        }
    }

    #[test]
    fn data_src_is_used_over_a_data_placeholder_when_the_book_has_it() {
        for (name, html, warned) in [
            (
                "later",
                "<img src=\"data:,x\" data-src=\"fault-later.png\">",
                0,
            ),
            (
                "absent",
                "<img src=\"data:,x\" data-src=\"nowhere.png\">",
                1,
            ),
            (
                "outside",
                "<img src=\"data:,x\" data-src=\"https://example.com/a.png\">",
                1,
            ),
        ] {
            let book = book_with_resources(name, html, "");
            let sources: Vec<_> = book
                .chapter_images()
                .unwrap()
                .into_iter()
                .map(|image| image.source)
                .collect();
            let expected = if warned == 0 {
                crate::contents::ImageSource::Book(format!("fault-{name}.png"))
            } else {
                crate::contents::ImageSource::Data
            };
            assert_eq!(sources, [expected], "{name}");
            let layout = Engine::new()
                .session(book)
                .unwrap()
                .layout_chapter(0, &settings())
                .unwrap();
            assert_eq!(
                layout.warnings.len(),
                warned,
                "{name}: {:?}",
                layout.warnings
            );
        }
    }

    #[test]
    fn the_content_of_a_data_image_and_of_a_chapter_svg_can_be_taken_out() {
        let book = book_with_resources(
            "data-bytes",
            "<p><img src=\"data:image/gif,GIF89a%00\"><img src=\"https://example.com/a.png\">\
             <svg width=\"1\" height=\"1\"></svg><img src=\"DATA:;base64,aGVsbG8=\"></p>",
            "",
        );
        let found: Vec<_> = book
            .chapter_images()
            .unwrap()
            .iter()
            .map(|image| image.bytes(&book).unwrap().map(|bytes| bytes.to_vec()))
            .collect();
        assert_eq!(found.len(), 4, "{found:?}");
        assert_eq!(found[0].as_deref(), Some(&b"GIF89a\0"[..]));
        assert_eq!(found[1], None);
        assert!(found[2]
            .as_ref()
            .is_some_and(|svg| svg.starts_with(b"<svg")));
        assert_eq!(found[3].as_deref(), Some(&b"hello"[..]));
    }

    #[test]
    fn a_data_image_that_cannot_be_read_is_told_once_without_its_content() {
        let book = book_with_resources(
            "data-broken",
            "<p><img src=\"data:image/png;base64,!!!SECRET\"><img src=\"data:,SECRET\">\
             <img src=\"data:,SECRET2\"></p>",
            "",
        );
        let layout = Engine::new()
            .session(book)
            .unwrap()
            .layout_chapter(0, &settings())
            .unwrap();
        assert_eq!(layout.warnings.len(), 1, "{:?}", layout.warnings);
        let message = &layout.warnings[0].message;
        assert!(message.contains("a data: image"), "{message}");
        assert!(
            !message.contains("SECRET") && !message.contains("sha1"),
            "{message}"
        );

        let book = book_with_resources(
            "data-broken-css",
            "<div class=\"b\">背景</div>",
            ".b { background-image: url(data:image/png;base64,!!!SECRET) }",
        );
        let layout = Engine::new()
            .session(book)
            .unwrap()
            .layout_chapter(0, &settings())
            .unwrap();
        let told: Vec<_> = layout.warnings.iter().map(|w| w.message.as_str()).collect();
        assert_eq!(
            told,
            ["chapter 0: a data: image cannot be used as an image"]
        );
    }

    #[test]
    fn an_outside_url_is_not_read_from_a_file_of_the_book_of_that_name() {
        for (name, chapter, file) in [
            ("tel-root", "c.xhtml", "tel:1.png"),
            ("tel-folder", "OEBPS/c.xhtml", "OEBPS/tel:1.png"),
            ("tel-top", "OEBPS/c.xhtml", "tel:1.png"),
        ] {
            let mut book = book_with_resources(name, "<p><img src=\"tel:1.png\">本文</p>", "");
            let png = book.images.values().next().unwrap().clone();
            book.images.insert(file.to_string(), png);
            book.chapters[0].href = chapter.to_string();
            let sources: Vec<_> = book
                .chapter_images()
                .unwrap()
                .into_iter()
                .map(|image| image.source)
                .collect();
            let outside = crate::contents::ImageSource::External("tel:1.png".to_string());
            assert_eq!(sources, [outside], "{name}");
            let layout = Engine::new()
                .session(book)
                .unwrap()
                .layout_chapter(0, &settings())
                .unwrap();
            let drawn = layout
                .pages
                .iter()
                .flat_map(|page| page.items.iter())
                .any(|item| matches!(item, crate::display::DisplayItem::Image(_)));
            assert!(!drawn, "{name}");
            assert_eq!(layout.warnings.len(), 1, "{name}: {:?}", layout.warnings);
        }
    }

    /// 番号はファイルを全部読むので、聞かれるまで作らない。
    #[test]
    fn laying_out_does_not_make_the_id_of_an_image() {
        let body = "<p><img src=\"fault-lazy-id.png\" alt=\"図\"/></p>\
                    <p class=\"b\">背景</p>";
        let css = ".b { background-image: url(fault-lazy-id.png) }";
        let book = book_with_resources("lazy-id", body, css);
        let layout = Engine::new()
            .session(book)
            .unwrap()
            .layout_chapter(0, &settings())
            .unwrap();
        let images: Vec<_> = layout
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                crate::display::DisplayItem::Image(placed) => Some(&placed.image),
                _ => None,
            })
            .collect();
        assert!(!images.is_empty());
        assert!(images.iter().all(|image| !image.has_made_its_id()));
    }

    #[test]
    fn an_image_without_a_source_is_not_warned_about() {
        // SVG を描く機能が無ければ、章の中の SVG は使えない画像として知らせる。
        let svg = if cfg!(feature = "svg") {
            "<svg width=\"8\" height=\"8\"><image href=\"\"/><image href=\"#\"/>\
                <image href=\"./\"/></svg>"
        } else {
            ""
        };
        let html = format!(
            "<p><img src=\"\"><img src=\" \"><img src=\"#\"><img src=\"?x\">\
            <img><picture><source srcset=\"#\"><img src=\"\"></picture><video poster=\"\"></video>\
            <img src=\".\"><img src=\"./\"><img src=\"./#x\">{svg}本文</p>"
        );
        for (name, chapter) in [
            ("no-src-root", "c.xhtml"),
            ("no-src-folder", "OEBPS/c.xhtml"),
        ] {
            let mut book = book_with_resources(name, &html, "");
            book.chapters[0].href = chapter.to_string();
            let layout = Engine::new()
                .session(book)
                .unwrap()
                .layout_chapter(0, &settings())
                .unwrap();
            assert!(
                layout.warnings.is_empty(),
                "{chapter}: {:?}",
                layout.warnings
            );
        }
    }

    #[test]
    fn a_name_from_the_book_is_cut_and_escaped_in_a_warning() {
        let long = "a".repeat(5_000);
        let html = format!(
            "<img src=\"https://example.com/{long}\">\
             <img src=\"no&#10;where&#8232;&#8238;&#8203;.png\">"
        );
        let book = book_with_resources("long-name", &html, "");
        let layout = Engine::new()
            .session(book)
            .unwrap()
            .layout_chapter(0, &settings())
            .unwrap();
        assert_eq!(layout.warnings.len(), 2, "{:?}", layout.warnings);
        for warning in &layout.warnings {
            let message = &warning.message;
            assert!(message.len() < 1_100, "{}", message.len());
            assert!(
                !message.contains(['\n', '\u{2028}', '\u{202E}', '\u{200B}']),
                "{message:?}"
            );
        }
        assert!(
            layout.warnings[1].message.contains("no\\nwhere"),
            "{:?}",
            layout.warnings
        );
    }

    #[test]
    fn an_image_that_cannot_be_read_is_told_or_fails_the_call() {
        use crate::book::read_fault::{arm, Part};
        let cases = [
            ("img", "<p><img src=\"{}.png\" alt=\"図\"/></p>", ""),
            ("background", "<p class=\"b\">背景</p>", ".b { background-image: url({}.png) }"),
            (
                "svg",
                "<svg width=\"40\" height=\"40\"><image href=\"{}.png\" width=\"40\" height=\"40\"/></svg>",
                "",
            ),
        ];
        for (kind, body, css) in cases {
            // SVG を読めないビルドでは、`<svg>` は画像にならず、壊れた所が無くても知らせる。
            if kind == "svg" && !cfg!(feature = "svg") {
                continue;
            }
            let name = format!("resource-{kind}");
            let file = format!("fault-{name}");
            let book =
                book_with_resources(&name, &body.replace("{}", &file), &css.replace("{}", &file));
            let engine = Engine::new();
            let mut session = engine.session(book).unwrap();
            let clean = session.layout_chapter(0, &settings()).unwrap();
            assert!(clean.warnings.is_empty(), "{kind}: {:?}", clean.warnings);
            let (href, part) = (format!("{file}.png"), Part::Image);

            let armed = arm(&href, part, ErrorKind::Io);
            let error = session.layout_chapter(0, &settings()).map(drop);
            drop(armed);
            assert_eq!(error.unwrap_err().kind(), ErrorKind::Io, "{kind}");

            let armed = arm(&href, part, ErrorKind::Corrupt);
            let broken = session.layout_chapter(0, &settings()).unwrap();
            drop(armed);
            let kinds: Vec<_> = broken.warnings.iter().map(|w| w.kind).collect();
            assert_eq!(kinds, [LayoutWarningKind::ResourceFailed], "{kind}");
            assert_eq!(broken.warnings[0].chapter_index, Some(0));
        }
    }

    /// 本文のページを 2 枚組む固定レイアウトでも、本の字体の知らせは 1 つ。
    #[test]
    fn a_typeset_spread_tells_a_broken_book_font_once() {
        use crate::book::read_fault::{arm, Part};
        let mut book = book_with_font("Emb", font_with_widths("HayateSpreadBad", 100), "abc");
        book.fixed_layout_pages = (0..2)
            .map(|spine_index| crate::book::FixedLayoutPage {
                has_more_than_image: false,
                reflowable: false,
                stretched: Default::default(),
                spine_index,
                chapter_index: Some(0),
                href: "c.xhtml".to_string(),
                idref: None,
                linear: true,
                width: Some(600),
                height: Some(800),
                image: None,
                page_spread: None,
                text_map: None,
            })
            .collect();
        let path = rename_book_font(&mut book, "fault-spread.ttf");
        let spread = crate::fixed_layout::FixedSpread {
            placements: (0..2)
                .map(|page_index| crate::reading::PagePlacement {
                    page_index,
                    rect: crate::display::Rect::new(600.0 * page_index as f32, 0.0, 600.0, 800.0),
                    side: crate::book::PageSpreadSide::Center,
                    scale: 1.0,
                })
                .collect(),
        };
        let armed = arm(&path, Part::Font, ErrorKind::Corrupt);
        let mut session = Engine::new().session(book).unwrap();
        drop(armed);
        let layout = session
            .fixed_layout_spread_page_typeset(&spread, Size::new(1200.0, 800.0), &settings())
            .unwrap();
        let fonts = layout
            .warnings
            .iter()
            .filter(|w| w.chapter_index.is_none())
            .count();
        assert_eq!(fonts, 1, "{:?}", layout.warnings);
    }

    #[test]
    fn a_book_font_that_cannot_be_read_is_told_or_fails_the_session() {
        use crate::book::read_fault::{arm, Part};
        let mut book = book_with_font("Emb", font_with_widths("HayateFaultFont", 100), "abc");
        let path = rename_book_font(&mut book, "fault-font.ttf");
        let book = Arc::new(book);
        let engine = Engine::new();
        let armed = arm(&path, Part::Font, ErrorKind::Io);
        let error = engine.session(Arc::clone(&book)).map(drop);
        drop(armed);
        assert_eq!(error.unwrap_err().kind(), ErrorKind::Io);

        let armed = arm(&path, Part::Font, ErrorKind::Corrupt);
        let mut session = engine.session(Arc::clone(&book)).unwrap();
        drop(armed);
        let layout = session.layout(&settings()).unwrap();
        assert_eq!(layout.warnings.len(), 1);
        assert_eq!(layout.warnings[0].kind, LayoutWarningKind::ResourceFailed);
        assert_eq!(layout.warnings[0].chapter_index, None);
    }

    /// 並列に組む本と、1 章ずつ組む本の Engine。
    fn engines() -> [Engine; 2] {
        [1, 3].map(|threads| Engine::builder().max_layout_threads(threads).build())
    }

    fn pages_text(layout: &Layout) -> String {
        format!("{:?}", layout.pages)
    }

    fn fresh_pages(book: &Book) -> String {
        let engine = Engine::builder().max_layout_threads(3).build();
        let mut session = engine.session(book.clone()).unwrap();
        pages_text(&session.layout(&settings()).unwrap())
    }

    #[test]
    fn a_cancelled_token_stops_every_entry_point_and_the_session_stays_usable() {
        let book = many_chapters(4);
        let want = fresh_pages(&book);
        let engine = Engine::new();
        let mut session = engine.session(book).unwrap();
        let token = CancelToken::new();
        token.cancel();
        let control = || LayoutControl::new().cancel_token(&token);
        let spread = FixedSpread {
            placements: Vec::new(),
        };
        let kinds = [
            session.layout_with(&settings(), control()).map(drop),
            session
                .layout_chapter_with(0, &settings(), control())
                .map(drop),
            session
                .layout_chapter_scroll_with(0, &settings(), ScrollMode::Flow, control())
                .map(drop),
            session
                .layout_chapter_scroll_with(0, &settings(), ScrollMode::Stacked, control())
                .map(drop),
            session
                .fixed_layout_spread_page_typeset_with(
                    &spread,
                    Size::new(600.0, 800.0),
                    &settings(),
                    control(),
                )
                .map(drop),
            session
                .fixed_layout_single_page_typeset_with(
                    0,
                    Size::new(600.0, 800.0),
                    &settings(),
                    control(),
                )
                .map(drop),
        ];
        for result in kinds {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
        }
        assert_eq!(pages_text(&session.layout(&settings()).unwrap()), want);
    }

    #[test]
    fn progress_counts_the_chapters_one_at_a_time() {
        let book = many_chapters(12);
        for engine in engines() {
            let mut session = engine.session(book.clone()).unwrap();
            let mut seen = Vec::new();
            let caller = std::thread::current().id();
            let control = LayoutControl::new().on_progress(|p| {
                assert_eq!(std::thread::current().id(), caller);
                assert_eq!(p.total, 12);
                seen.push((p.done, p.chapter_index));
            });
            session.layout_with(&settings(), control).unwrap();
            let done: Vec<_> = seen.iter().map(|&(done, _)| done).collect();
            assert_eq!(done, (1..=12).collect::<Vec<_>>());
            let mut chapters: Vec<_> = seen.iter().map(|&(_, chapter)| chapter).collect();
            chapters.sort_unstable();
            assert_eq!(chapters, (0..12).collect::<Vec<_>>());
        }
    }

    #[test]
    fn cancelling_between_chapters_returns_no_pages_and_leaves_nothing_behind() {
        let book = many_chapters(12);
        let want = fresh_pages(&book);
        for engine in engines() {
            let mut session = engine.session(book.clone()).unwrap();
            let token = CancelToken::new();
            let mut calls = 0;
            let control = LayoutControl::new().cancel_token(&token).on_progress(|_| {
                calls += 1;
                token.cancel();
            });
            let error = session.layout_with(&settings(), control).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Cancelled);
            assert_eq!(calls, 1, "取り消した後は知らせない");
            assert_eq!(pages_text(&session.layout(&settings()).unwrap()), want);
        }
    }

    #[test]
    fn cancelling_at_the_last_chapter_returns_no_pages() {
        let engine = Engine::new();
        let mut session = engine.session(many_chapters(1)).unwrap();
        let token = CancelToken::new();
        let control = LayoutControl::new()
            .cancel_token(&token)
            .on_progress(|_| token.cancel());
        let error = session
            .layout_chapter_with(0, &settings(), control)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn a_panic_in_the_progress_function_leaves_the_session_usable() {
        let book = many_chapters(12);
        let want = fresh_pages(&book);
        for engine in engines() {
            let mut session = engine.session(book.clone()).unwrap();
            let control = LayoutControl::new().on_progress(|_| panic!("the reporter failed"));
            let error = session.layout_with(&settings(), control).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Panicked);
            assert!(error.to_string().contains("the reporter failed"));
            assert_eq!(pages_text(&session.layout(&settings()).unwrap()), want);
        }
    }

    /// 長い 1 章の中でも、取り消しの後はページを作り足さずに抜ける。
    #[test]
    fn a_cancelled_layout_leaves_a_long_chapter_at_once() {
        let mut book = many_chapters(1);
        book.chapters[0].xhtml = format!(
            "<html><body>{}</body></html>",
            "<p>章を順に組む。</p>".repeat(200)
        )
        .into();
        let engine = Engine::new();
        let session = engine.session(book).unwrap();
        let token = CancelToken::new();
        token.cancel();
        let shared = layout::RunShared::for_call(Some(&token), Default::default());
        let mut state = session.fonts.lock();
        let outcome = layout::layout_chapter_of(
            &mut state.system,
            &session.book,
            0,
            &settings(),
            &session.font_aliases,
            false,
            &shared,
        );
        assert!(outcome.pages.iter().all(|page| page.items.is_empty()));
    }

    fn png(width: u32, height: u32) -> std::sync::Arc<[u8]> {
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
        let mut bytes = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        bytes.into()
    }

    /// 1 章が長い段落 1 つ、大きい表、画像の多い章、ほかの章へのリンクの多い目次。
    fn books_that_take_long_in_one_place() -> Vec<(&'static str, Book)> {
        let page = |body: String| format!("<html><body>{body}</body></html>");
        let one = |body: String| {
            let mut book = many_chapters(1);
            book.chapters[0].xhtml = page(body).into();
            book
        };
        let paragraph = one(format!("<p>{}</p>", "章を順に組む。".repeat(500)));
        let table = one(format!(
            "<table>{}</table>",
            "<tr><td>甲の欄</td><td>乙の欄</td><td>丙の欄</td></tr>".repeat(80)
        ));
        let mut images = one("<p>前</p><p><img src=\"big.png\"/></p><p>後</p>".repeat(15));
        images.images.insert("big.png".into(), png(1200, 1600));
        let mut contents = many_chapters(12);
        contents.chapters[0].xhtml = page(
            (1..12)
                .map(|i| format!("<p><a href=\"c{i}.xhtml#top\">{i} 章</a></p>").repeat(4))
                .collect(),
        )
        .into();
        vec![
            ("paragraph", paragraph),
            ("table", table),
            ("images", images),
            ("contents", contents),
        ]
    }

    /// どの確かめで取り消しに気づいても、ページは返らず、その後の確かめは入力の大きさに
    /// よらない数で抜け、次の組版は取り消さないときと同じになる。
    #[test]
    fn cancelling_at_any_check_leaves_soon_and_keeps_nothing() {
        for (name, book) in books_that_take_long_in_one_place() {
            let want = fresh_pages(&book);
            for engine in engines() {
                let mut session = engine.session(book.clone()).unwrap();
                let mut run = |at: usize| {
                    let trip = std::sync::Arc::new(layout::CancelTrip {
                        at,
                        checks: Default::default(),
                    });
                    layout::set_test_cancel_trip(Some(trip.clone()));
                    let token = CancelToken::new();
                    let control = LayoutControl::new().cancel_token(&token);
                    let result = session.layout_with(&settings(), control);
                    layout::set_test_cancel_trip(None);
                    (
                        result,
                        trip.checks.load(std::sync::atomic::Ordering::Relaxed),
                    )
                };
                let (result, all) = run(usize::MAX);
                assert_eq!(pages_text(&result.unwrap()), want, "{name}");
                let points = (0..=8).map(|k| (all * k / 8).max(1)).chain([2, 3]);
                let mut tripped = 0;
                for at in points {
                    let (result, checks) = run(at);
                    // 並列に組むと確かめの回数が少し変わり、`at` に届かないことがある。
                    if checks < at {
                        continue;
                    }
                    tripped += 1;
                    let error = result.expect_err(name);
                    assert_eq!(error.kind(), ErrorKind::Cancelled, "{name} {at}/{all}");
                    assert!(
                        checks - at <= 64,
                        "{name}: {} checks after the trip at {at}/{all}",
                        checks - at
                    );
                }
                assert!(
                    tripped >= 8,
                    "{name}: only {tripped} points of {all} checks"
                );
                assert_eq!(
                    pages_text(&session.layout(&settings()).unwrap()),
                    want,
                    "{name}"
                );
            }
        }
    }

    /// 1 章の読み直せる読み取りの失敗は呼び出し全体の失敗になり、途中で抜けた章は残らない。
    #[test]
    fn a_retryable_failure_stops_the_other_threads_and_returns_no_pages() {
        let mut book = many_chapters(12);
        for (i, chapter) in book.chapters.iter_mut().enumerate() {
            chapter.href = format!("fault-stop{i}.xhtml");
        }
        let want = fresh_pages(&book);
        for engine in engines() {
            let mut session = engine.session(book.clone()).unwrap();
            let fault = book::read_fault::arm(
                "fault-stop5.xhtml",
                book::read_fault::Part::Xhtml,
                ErrorKind::Io,
            );
            let token = CancelToken::new();
            let control = LayoutControl::new().cancel_token(&token);
            let error = session.layout_with(&settings(), control).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Io);
            assert!(!token.is_cancelled());
            drop(fault);
            assert_eq!(pages_text(&session.layout(&settings()).unwrap()), want);
        }
    }
}

#[cfg(test)]
mod hidden_text_tests {
    use super::*;
    use crate::search::HitVisibility;
    use crate::{CharOffset, WritingMode};

    fn book(style: &str, body: &str) -> Book {
        let html = format!("<html><head><style>{style}</style></head><body>{body}</body></html>");
        Book::from_html(&html, "t").unwrap()
    }

    fn session(style: &str, body: &str) -> BookSession {
        Engine::new().session(book(style, body)).unwrap()
    }

    #[test]
    fn ssml_reports_each_chapter_and_stops_when_cancelled() {
        let mut built = book("", "<p>一つ。</p>");
        let chapter = built.chapters[0].clone();
        built.chapters.extend([chapter.clone(), chapter]);
        let mut session = Engine::new().session(built).unwrap();
        let settings = LayoutSettings::default();
        let options = crate::speech::SsmlOptions::default();
        let mut seen = Vec::new();
        let control = LayoutControl::new().on_progress(|progress| {
            seen.push((progress.done, progress.total, progress.chapter_index));
        });
        let told = session.ssml_with(&settings, &options, control).unwrap();
        assert_eq!(seen, [(1, 3, 0), (2, 3, 1), (3, 3, 2)]);
        assert_eq!(told, session.ssml(&settings, &options).unwrap());

        let cancel = CancelToken::new();
        let mut seen = 0;
        let control = LayoutControl::new().cancel_token(&cancel).on_progress(|_| {
            seen += 1;
            cancel.cancel();
        });
        let error = session.ssml_with(&settings, &options, control).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::Cancelled);
        assert_eq!(seen, 1);
    }

    /// 当たりごとの、本文の中の始まりと隠れた印。
    fn found(
        session: &mut BookSession,
        settings: &LayoutSettings,
        query: &str,
        options: &SearchOptions,
    ) -> Vec<(usize, bool)> {
        session
            .search(query, settings, options)
            .unwrap()
            .hits
            .iter()
            .map(|hit| {
                let hidden = hit.visibility == HitVisibility::Hidden;
                (hit.position().char_offset.get(), hidden)
            })
            .collect()
    }

    fn texts(session: &mut BookSession, options: &SpeechOptions) -> Vec<String> {
        session
            .speech_segments(0, &LayoutSettings::default(), options)
            .unwrap()
            .segments
            .into_iter()
            .map(|segment| segment.text)
            .collect()
    }

    const BODY: &str = "<p>猫<span style=\"display:none\">猫</span>猫</p>\
        <p hidden=\"\">猫</p>\
        <div class=\"v\">猫<span class=\"shown\">猫</span></div>";
    const STYLE: &str = ".v { visibility: hidden } .shown { visibility: visible }";

    #[test]
    fn a_hit_in_hidden_text_is_marked_and_can_be_left_out() {
        let mut session = session(STYLE, BODY);
        let settings = LayoutSettings::default();
        let options = SearchOptions::default();
        let hits = found(&mut session, &settings, "猫", &options);
        assert_eq!(
            hits.iter().map(|hit| hit.1).collect::<Vec<_>>(),
            [false, true, false, true, true, false]
        );
        // 本だけを受ける検索は印を付けず、当たりは変わらない。
        let plain = session.book().search("猫", &options).unwrap().hits;
        assert_eq!(plain.len(), hits.len());
        assert!(plain
            .iter()
            .all(|hit| hit.visibility == HitVisibility::NotChecked));

        let skip = SearchOptions {
            skip_hidden: true,
            max_hits: 3,
            ..SearchOptions::default()
        };
        let shown = found(&mut session, &settings, "猫", &skip);
        assert_eq!(shown, [hits[0], hits[2], hits[5]]);
        // 本だけの検索は黙って全部返さない。
        let error = session.book().search("猫", &skip).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn words_and_sentences_at_a_position_leave_hidden_text_out() {
        let mut session = session(
            "",
            "<p>読<span hidden=\"\">。秘密。</span>んだ。<span hidden=\"\">尻。</span></p>",
        );
        let settings = LayoutSettings::default();
        let spoken = session
            .speech_segments(0, &settings, &SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(spoken.len(), 1);
        for at in [0, 2, 5, 7] {
            let position = BookPosition::new(0, CharOffset::new(at));
            let sentence = session.sentence_range_at(position, &settings).unwrap();
            assert_eq!(sentence, Some(spoken[0].range), "{at}");
            let word = session.word_range_at(position, &settings).unwrap().unwrap();
            assert_eq!(
                (word.range().start().get(), word.range().end().get()),
                (0, 7),
                "{at}"
            );
        }
        // Past the end is the last character that is shown.
        let past = BookPosition::new(0, CharOffset::new(99));
        let sentence = session.sentence_range_at(past, &settings).unwrap();
        assert_eq!(sentence, Some(spoken[0].range));
        assert!(session
            .word_range_at(past, &settings)
            .unwrap()
            .is_some_and(|word| word.range().end().get() == 7));
        // In hidden text after the last sentence there is no sentence.
        let tail = BookPosition::new(0, CharOffset::new(9));
        assert_eq!(session.sentence_range_at(tail, &settings).unwrap(), None);
        // A book alone reads the hidden text.
        let alone = session
            .book()
            .sentence_range_at(BookPosition::new(0, CharOffset::new(0)))
            .unwrap();
        assert_ne!(alone, Some(spoken[0].range));
        let other = BookPosition::new(1, CharOffset::new(0));
        assert_eq!(session.sentence_range_at(other, &settings).unwrap(), None);
        assert_eq!(session.word_range_at(other, &settings).unwrap(), None);
    }

    #[test]
    fn a_hit_shown_in_part_is_not_hidden() {
        let mut session = session("", "<p>白<span style=\"display: NONE\">黒</span>猫</p>");
        let settings = LayoutSettings::default();
        let options = SearchOptions::default();
        assert_eq!(
            found(&mut session, &settings, "白黒", &options),
            [(0, false)]
        );
        assert_eq!(found(&mut session, &settings, "黒", &options), [(1, true)]);
    }

    #[test]
    fn a_reading_is_judged_by_its_base() {
        let mut session = session(
            ".n { display: none }",
            "<p><ruby class=\"n\">秘密<rt>ひみつ</rt></ruby><ruby>内緒<rt>ないしょ</rt></ruby></p>",
        );
        let settings = LayoutSettings::default();
        let options = SearchOptions {
            readings: true,
            ..SearchOptions::default()
        };
        assert_eq!(
            found(&mut session, &settings, "ひみつ", &options),
            [(0, true)]
        );
        assert_eq!(
            found(&mut session, &settings, "ないしょ", &options),
            [(2, false)]
        );
    }

    #[test]
    fn speech_leaves_hidden_text_out_and_joins_what_is_around_it() {
        // 紙のページ番号の印、語の途中、段落ごと。
        let body = "<p>これは<span hidden=\"\">12</span>本で<span hidden=\"\">秘密</span>す。</p>\
            <p style=\"visibility: hidden\">見えない文。</p><p>終わり</p>\
            <p><span hidden=\"\">頭。</span><ruby>次<rt>つぎ</rt></ruby>だ。<span hidden=\"\">尻</span></p>";
        let mut session = session("", body);
        let settings = LayoutSettings::default();
        let options = SpeechOptions::default();
        assert_eq!(
            texts(&mut session, &options),
            ["これは本です。", "終わり", "次だ。"]
        );

        let all = SpeechOptions {
            include_hidden: true,
            ..SpeechOptions::default()
        };
        assert_eq!(
            texts(&mut session, &all),
            [
                "これは12本で秘密す。",
                "見えない文。",
                "終わり",
                "頭。",
                "次だ。",
                "尻"
            ]
        );
        let plain: Vec<String> = session
            .book()
            .chapter(0)
            .unwrap()
            .speech_segments(&options)
            .unwrap()
            .segments
            .into_iter()
            .map(|segment| segment.text)
            .collect();
        assert_eq!(plain, texts(&mut session, &all));

        // 範囲は、最初の見える字から最後の見える字まで。
        let segments = session
            .speech_segments(0, &settings, &options)
            .unwrap()
            .segments;
        let chapter: Vec<char> = crate::html::chapter_plain_text(&session.book().chapters[0])
            .chars()
            .collect();
        let slices: Vec<String> = segments
            .iter()
            .map(|segment| {
                let range = segment.range.range();
                chapter[range.start().get()..range.end().get()]
                    .iter()
                    .collect()
            })
            .collect();
        assert_eq!(slices, ["これは12本で秘密す。", "終わり", "次だ。"]);
        assert_eq!(segments[2].spoken, "つぎだ。");

        let ssml_options = SsmlOptions::default();
        for ssml in [
            session.chapter_ssml(0, &settings, &ssml_options).unwrap(),
            session.ssml(&settings, &ssml_options).unwrap(),
        ] {
            let marks: Vec<_> = ssml.marks.iter().map(|mark| mark.range).collect();
            let ranges: Vec<_> = segments.iter().map(|segment| segment.range).collect();
            assert_eq!(marks, ranges);
            for mark in &ssml.marks {
                let start = mark.range.range().start().get();
                assert_eq!(mark.name, format!("0:{start}"));
            }
            assert!(ssml.text.contains("<s>これは本です。</s>"), "{}", ssml.text);
            assert!(ssml.text.contains("<sub alias=\"つぎ\">次</sub>だ。"));
            assert!(!ssml.text.contains("秘密") && !ssml.text.contains("見えない"));
        }
        assert!(session
            .book()
            .ssml(&ssml_options)
            .unwrap()
            .text
            .contains("秘密"));
    }

    #[test]
    fn a_refused_search_has_the_same_kind_from_a_book_and_a_session() {
        let mut session = session("", "<p>猫</p>");
        let regex = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let long = "猫".repeat(100_000);
        for (query, options, kind) in [
            (
                long.as_str(),
                SearchOptions::default(),
                ErrorKind::InvalidInput,
            ),
            (long.as_str(), regex.clone(), ErrorKind::InvalidInput),
            ("(", regex, ErrorKind::InvalidRegex),
        ] {
            let from_book = session.book().search(query, &options).unwrap_err();
            let from_session = session
                .search(query, &LayoutSettings::default(), &options)
                .unwrap_err();
            assert_eq!(from_book.kind(), kind);
            assert_eq!(from_session.kind(), kind);
        }
    }

    /// ページに塗られる字形が置かれた本文の位置。見えない字は、場所を取る透明な字形になる。
    fn laid(pages: &[crate::display::Page]) -> std::collections::BTreeSet<usize> {
        pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                crate::DisplayItem::Glyph(glyph) if !glyph.annotation() && glyph.color.a != 0 => {
                    Some(glyph)
                }
                _ => None,
            })
            .flat_map(|glyph| {
                let start = glyph.char_offset as usize;
                start..start + usize::from(glyph.char_len)
            })
            .collect()
    }

    #[test]
    fn the_hidden_text_is_what_the_layout_leaves_out() {
        const CSS: &str = ".n { display: none } .v { visibility: hidden } \
            .s { visibility: visible } .k { display: contents } .r { content: \"代\" } \
            .e { content: \"\" } @media (min-width: 500px) { .w { display: none } }";
        const INLINE: [&str; 18] = [
            "<span>{}</span>",
            "<span class=\"n\">{}</span>",
            "<span class=\"v\">{}<span class=\"s\">見</span></span>",
            "<span hidden=\"\">{}</span>",
            "<template><span>{}</span></template>",
            "<span class=\"k v\">{}</span>",
            "<span class=\"r\">{}</span>",
            "<span class=\"w\">{}</span>",
            "<ruby class=\"n\">{}<rt>よみ</rt></ruby>",
            "<span style=\"display: none\">{}</span><br/>",
            "<span class=\"u\">{}</span><rp>（</rp>",
            "<math><mi>{}</mi></math>",
            "<math class=\"n\"><mi>{}</mi></math>",
            "<math class=\"v\"><mi>{}</mi></math>",
            "<math display=\"block\" style=\"display: none\"><mi>{}</mi></math>",
            "<math class=\"v\" alttext=\"{}\"><mi>x</mi></math>",
            "<math display=\"block\" class=\"n\" alttext=\"{}\"><mi>x</mi></math>",
            "<math class=\"n\" alttext=\"{}\"><mi>x</mi></math>",
        ];
        const BLOCK: [&str; 8] = [
            "<p>{}</p>",
            "<p class=\"n\">{}</p>",
            "<div class=\"v\"><p class=\"s\">{}</p><p>{}</p></div>",
            "<p class=\"r\">{}</p>",
            "<p class=\"e\">{}</p>",
            "<p class=\"w\">{}</p>",
            "<table><tr><td>{}</td><td class=\"v\">{}</td></tr></table>",
            "<p hidden=\"\">{}</p>",
        ];
        let mut seed = 7u64;
        let mut next = |bound: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % bound
        };
        let settings = LayoutSettings {
            user_css: Some(".u { visibility: hidden }".into()),
            ..LayoutSettings::default()
        };
        assert!(settings.page_width >= 500.0);
        let engine = Engine::new();
        let shared = || layout::RunShared::for_call(None, Default::default());
        for round in 0..150 {
            let mut body = String::new();
            for _ in 0..1 + next(4) {
                let mut block = BLOCK[next(BLOCK.len())].to_string();
                while block.contains("{}") {
                    let mut text = String::new();
                    for _ in 0..1 + next(4) {
                        let letter = ["あ", "い", "う", "え"][next(4)];
                        text += &INLINE[next(INLINE.len())].replace("{}", letter);
                    }
                    block = block.replacen("{}", &text, 1);
                }
                body += &block;
            }
            let book = book(CSS, &body);
            let chars: Vec<char> = crate::html::chapter_plain_text(&book.chapters[0])
                .chars()
                .collect();
            let hidden = layout::hidden_ranges_of(&book, 0, &settings, &shared()).unwrap();
            let pages = engine
                .session(book)
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            let laid = laid(&pages);
            for (at, c) in chars.iter().enumerate() {
                if c.is_whitespace() {
                    continue;
                }
                let shown = !hidden
                    .iter()
                    .any(|range| (range.start().get()..range.end().get()).contains(&at));
                assert_eq!(shown, laid.contains(&at), "{round}: {at} {c} {body}");
            }
        }
    }

    #[test]
    fn the_pages_the_scroll_the_search_and_the_reading_agree_on_screen_conditions() {
        for (writing_mode, width, height, side) in [
            (WritingMode::Horizontal, 800.0, 600.0, "height"),
            (WritingMode::Vertical, 600.0, 800.0, "width"),
        ] {
            let shape = if width > height {
                "landscape"
            } else {
                "portrait"
            };
            let style = format!(
                "@media (max-{side}: 1000px) {{ .a {{ display: none }} }} \
                 @media (orientation: {shape}) {{ .b {{ display: none }} }}"
            );
            let body = "<p class=\"a\">猫</p><p class=\"b\">犬</p><p>鳥</p>";
            let settings = LayoutSettings {
                page_width: width,
                page_height: height,
                writing_mode: Some(writing_mode),
                ..LayoutSettings::default()
            };
            let mut session = session(&style, body);
            let text = crate::html::chapter_plain_text(&session.book().chapters[0]);
            let bird = text.chars().position(|c| c == '鳥').unwrap();
            let only_the_bird = std::collections::BTreeSet::from([bird]);
            let pages = session.layout(&settings).unwrap().pages;
            assert_eq!(laid(&pages), only_the_bird, "{writing_mode:?}");
            for mode in [crate::ScrollMode::Flow, crate::ScrollMode::Stacked] {
                let page = session
                    .layout_chapter_scroll(0, &settings, mode)
                    .unwrap()
                    .page;
                assert_eq!(laid(&[page]), only_the_bird, "{writing_mode:?} {mode:?}");
            }
            let skip = SearchOptions {
                skip_hidden: true,
                ..SearchOptions::default()
            };
            for (query, count) in [("猫", 0), ("犬", 0), ("鳥", 1)] {
                let hits = session.search(query, &settings, &skip).unwrap().hits;
                assert_eq!(hits.len(), count, "{writing_mode:?} {query}");
            }
            let spoken: Vec<String> = session
                .speech_segments(0, &settings, &SpeechOptions::default())
                .unwrap()
                .segments
                .into_iter()
                .map(|segment| segment.text)
                .collect();
            assert_eq!(spoken, ["鳥"], "{writing_mode:?}");
        }
    }

    #[test]
    fn the_hidden_ranges_follow_the_settings() {
        let style = "@media (min-width: 500px) { .wide { display: none } }";
        let mut session = session(style, "<p class=\"wide\">猫</p><p class=\"user\">犬</p>");
        let options = SearchOptions::default();
        let narrow = LayoutSettings {
            page_width: 400.0,
            ..LayoutSettings::default()
        };
        let wide = LayoutSettings {
            page_width: 600.0,
            ..LayoutSettings::default()
        };
        assert_eq!(found(&mut session, &narrow, "猫", &options), [(0, false)]);
        assert_eq!(found(&mut session, &wide, "猫", &options), [(0, true)]);
        assert_eq!(found(&mut session, &narrow, "猫", &options), [(0, false)]);

        let dog = found(&mut session, &narrow, "犬", &options);
        assert!(!dog[0].1);
        let user = LayoutSettings {
            user_css: Some(".user { visibility: hidden }".into()),
            ..narrow.clone()
        };
        assert!(found(&mut session, &user, "犬", &options)[0].1);
    }

    #[test]
    fn the_hidden_ranges_follow_the_colour_scheme() {
        let style = "@media (prefers-color-scheme: dark) { .light { display: none } }";
        let mut session = session(style, "<p class=\"light\">猫</p><p>犬</p>");
        let options = SearchOptions::default();
        let light = LayoutSettings::default();
        let dark = LayoutSettings {
            color_scheme: crate::ColorScheme::Dark,
            ..LayoutSettings::default()
        };
        assert_eq!(found(&mut session, &light, "猫", &options), [(0, false)]);
        assert_eq!(found(&mut session, &dark, "猫", &options), [(0, true)]);
        assert_eq!(found(&mut session, &light, "猫", &options), [(0, false)]);
    }

    #[test]
    fn light_dark_does_not_reach_visibility_through_a_variable() {
        // `light-dark()` は色の関数なので、色を書けない性質では宣言ごと捨てる。
        let style = ".d { color-scheme: dark } \
            p { --v: light-dark(visible, hidden); visibility: var(--v) }";
        let mut session = session(style, "<p class=\"d\">猫</p><p>犬</p>");
        let options = SearchOptions::default();
        for color_scheme in [crate::ColorScheme::Light, crate::ColorScheme::Dark] {
            let settings = LayoutSettings {
                color_scheme,
                ..LayoutSettings::default()
            };
            assert_eq!(found(&mut session, &settings, "猫", &options), [(0, false)]);
            assert_eq!(found(&mut session, &settings, "犬", &options), [(2, false)]);
        }
    }

    #[test]
    fn a_picture_with_media_does_not_move_the_positions_of_the_text() {
        let body = "<p><picture><source srcset=\"b.svg\" media=\"(min-width: 1px)\"/>\
            <img alt=\"\"/></picture></p><p class=\"h\">猫</p><p>犬</p>";
        let mut session = session(".h { display: none }", body);
        let settings = LayoutSettings::default();
        let text = crate::html::chapter_plain_text(&session.book().chapters[0]);
        let dog = text.chars().position(|c| c == '犬').unwrap();
        let pages = session.layout(&settings).unwrap().pages;
        assert_eq!(laid(&pages), std::collections::BTreeSet::from([dog]));
        let options = SearchOptions::default();
        assert_eq!(found(&mut session, &settings, "猫", &options), [(0, true)]);
        assert_eq!(
            found(&mut session, &settings, "犬", &options),
            [(dog, false)]
        );
    }

    #[test]
    fn a_chapter_that_cannot_hide_text_has_no_hidden_ranges() {
        let shared = layout::RunShared::for_call(None, Default::default());
        let settings = LayoutSettings::default();
        let plain = book(
            "p { display: block; border: none }",
            "<p style=\"color: red\">猫</p>",
        );
        assert!(layout::hidden_ranges_of(&plain, 0, &settings, &shared)
            .unwrap()
            .is_empty());
        let template = book("", "<p>猫</p><template><p>犬</p></template>");
        let ranges = layout::hidden_ranges_of(&template, 0, &settings, &shared).unwrap();
        let text = crate::html::chapter_plain_text(&template.chapters[0]);
        assert_eq!(
            ranges.iter().map(|r| r.len()).sum::<usize>(),
            text.matches('犬').count(),
            "{text:?}"
        );
    }
}
