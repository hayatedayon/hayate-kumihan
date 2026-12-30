//! What a host UI shows about a book without typesetting it: the current
//! table-of-contents entry, the default page progression, reading
//! statistics, and link and image inventories (including image-only
//! chapter detection).
//!
//! Everything here is derived from the parsed [`Book`] without typesetting,
//! so hosts can populate sidebars and menus before (or without) laying the
//! book out.

use crate::assist::svg_name;
use crate::book::{is_retryable_read, Book, PageProgressionDirection, TocEntry};
use crate::control::{stop_if_cancelled, CancelToken};
use crate::html::{is_blank_line_block, ElemId, Inline};
use crate::html::{parse_chapter_to_report, ParsedChapter};
use crate::location::{BookPosition, CharOffset, TextRange};
use crate::search::UnreadChapter;
use crate::WritingMode;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

const MAX_CATALOG_ITEMS: usize = 100_000;

#[cfg(test)]
thread_local! {
    /// リンクと注の一覧を作る仕事の回数。表に入れた章、引いた回数、解析や写しの長さを足す。
    pub(crate) static LINK_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`LINK_WORK`] に足す。
#[cfg(test)]
pub(crate) fn count_work(n: usize) {
    LINK_WORK.with(|w| w.set(w.get() + n));
}

/// 章の path から番号を引く表。同じ path の章が複数あるときは、最初の章。
pub(crate) fn chapter_indexes(book: &Book) -> HashMap<&str, usize> {
    let mut indexes = HashMap::with_capacity(book.chapters.len());
    for (index, chapter) in book.chapters.iter().enumerate() {
        #[cfg(test)]
        count_work(1);
        indexes.entry(chapter.href.as_str()).or_insert(index);
    }
    indexes
}

/// 章を読んで解析する。読めないか解析が落ちたら、空の章にせずエラーにする。
pub(crate) fn parse_book_chapter(
    book: &Book,
    chapter_index: usize,
) -> crate::Result<ParsedChapter> {
    crate::book::guard(|| {
        let chapter = book
            .chapter(chapter_index)
            .ok_or_else(|| crate::Error::invalid_input("the book has no such chapter"))?;
        Ok(parse_chapter_to_report(
            &chapter.shared_xhtml()?,
            chapter.href(),
        ))
    })
}

/// [`parse_book_chapter`] と同じ。本の章をめぐる関数が使い、エラーに章の番号を付ける。
pub(crate) fn read_chapter(book: &Book, chapter_index: usize) -> crate::Result<ParsedChapter> {
    parse_book_chapter(book, chapter_index).map_err(|error| error.in_chapter(chapter_index))
}

// ---------------------------------------------------------------- progression

impl Book {
    /// Effective progression for page-turn keys, for a book laid out with
    /// [`LayoutSettings::writing_mode`](crate::LayoutSettings::writing_mode) set
    /// to `writing_mode`.
    ///
    /// With the book's own direction, this is the declared direction, with
    /// vertical books treated as right-to-left even when the attribute is absent
    /// (the common Japanese EPUB shape). When the setting overrides the book's
    /// direction, pages turn the way the laid-out text reads: right to left for
    /// vertical text, and for horizontal text left to right unless the book's
    /// language is written right to left. Fixed-layout books ignore the setting.
    ///
    /// Not a `Result`: it only reads what the book declares.
    pub fn effective_page_progression(
        &self,
        writing_mode: Option<WritingMode>,
    ) -> PageProgressionDirection {
        let vertical = match writing_mode {
            Some(WritingMode::Vertical) => true,
            Some(WritingMode::Horizontal) => false,
            None => self.vertical,
        };
        let rtl = if vertical == self.vertical || !self.fixed_layout_pages.is_empty() {
            self.page_progression.is_rtl() || self.vertical
        } else {
            vertical
                || self
                    .metadata
                    .language
                    .as_deref()
                    .is_some_and(crate::direction::is_rtl_language)
        };
        if rtl {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        }
    }
}

// ---------------------------------------------------------------- toc position

impl Book {
    /// Index into [`Book::toc`] of the entry governing a reading
    /// position: the last entry at or before `position` in reading order. `None` before the first
    /// entry or when the book has no table of contents. This is the
    /// "highlight the current chapter in the sidebar" lookup.
    ///
    /// # Errors
    ///
    /// When reading the chapter of `position` fails in a way that may succeed if
    /// tried again. A broken chapter is taken at its start.
    pub fn toc_entry_index_at(&self, position: BookPosition) -> crate::Result<Option<usize>> {
        let mut best: Option<usize> = None;
        for (i, entry) in self.toc.iter().enumerate() {
            let Some(entry_chapter) = entry.chapter_index else {
                continue;
            };
            // ほかの章の項目は章の番号で比べ、その位置の章の `id` だけを引く。
            let reached = if entry_chapter == position.chapter_index {
                self.toc_position(entry)?
                    .is_some_and(|at| at.position <= position.text())
            } else {
                entry_chapter < position.chapter_index
            };
            if reached {
                best = Some(i);
            }
        }
        Ok(best)
    }
}

impl Book {
    /// The governing TOC entry itself; see [`Book::toc_entry_index_at`].
    ///
    /// # Errors
    ///
    /// As [`Book::toc_entry_index_at`].
    pub fn toc_entry_at(&self, position: BookPosition) -> crate::Result<Option<&TocEntry>> {
        Ok(self.toc_entry_index_at(position)?.map(|i| &self.toc[i]))
    }
}

impl Book {
    /// Breadcrumb of TOC entries from the top level down to the
    /// governing entry (e.g. part > chapter > section), for headers
    /// that show where the reader currently is.
    ///
    /// # Errors
    ///
    /// As [`Book::toc_entry_index_at`].
    pub fn toc_path_at(&self, position: BookPosition) -> crate::Result<Vec<&TocEntry>> {
        let Some(mut index) = self.toc_entry_index_at(position)? else {
            return Ok(Vec::new());
        };
        let mut path = vec![&self.toc[index]];
        let mut level = self.toc[index].level;
        while level > 0 && index > 0 {
            index -= 1;
            if self.toc[index].level < level {
                level = self.toc[index].level;
                path.push(&self.toc[index]);
            }
        }
        path.reverse();
        Ok(path)
    }
}

// ---------------------------------------------------------------- statistics

/// Per-chapter character counts.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ChapterStats {
    /// Index of the chapter in the book.
    pub chapter_index: usize,
    /// Archive path of the chapter.
    pub href: String,
    /// Whether the chapter is in the main reading flow.
    pub linear: bool,
    /// Plain-text characters (ruby readings excluded).
    pub chars: usize,
    /// Images in the chapter.
    pub images: usize,
    /// Links in the chapter.
    pub links: usize,
}

/// Whole-book statistics for library / progress displays.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct BookStats {
    /// Counts for each chapter.
    pub chapters: Vec<ChapterStats>,
    /// Characters in linear chapters (the reading flow).
    ///
    /// For an estimated reading time, divide by a reading speed: Japanese prose
    /// is read at roughly 400 to 600 characters per minute.
    pub total_chars: usize,
    /// Characters in all chapters including non-linear ones.
    pub total_chars_all: usize,
    /// Images in all chapters.
    pub total_images: usize,
    /// Links in all chapters.
    pub total_links: usize,
    /// Entries in the table of contents.
    pub toc_entries: usize,
    /// The chapters that could not be read, in reading order. Their entries in
    /// [`chapters`](BookStats::chapters) count nothing.
    pub unread: Vec<UnreadChapter>,
}

impl Book {
    /// Statistics of the book.
    ///
    /// # Errors
    ///
    /// When reading a chapter fails in a way that may succeed if tried again
    /// ([`ErrorKind::Io`](crate::ErrorKind::Io));
    /// [`Error::chapter_index`](crate::Error::chapter_index) says which. A chapter
    /// that is broken counts nothing and is listed in [`BookStats::unread`].
    pub fn stats(&self) -> crate::Result<BookStats> {
        self.stats_inner(None)
    }

    /// [`Book::stats`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::stats`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn stats_with(&self, cancel: &CancelToken) -> crate::Result<BookStats> {
        self.stats_inner(Some(cancel))
    }

    fn stats_inner(&self, cancel: Option<&CancelToken>) -> crate::Result<BookStats> {
        crate::book::guard(|| {
            let mut chapters = Vec::with_capacity(self.chapters.len());
            let mut total_chars = 0usize;
            let mut total_chars_all = 0usize;
            let mut total_images = 0usize;
            let mut total_links = 0usize;
            let mut unread = Vec::new();
            stop_if_cancelled(cancel)?;
            for (i, chapter) in self.chapters.iter().enumerate() {
                stop_if_cancelled(cancel)?;
                let parsed = match read_chapter(self, i) {
                    Ok(parsed) => parsed,
                    Err(error) if !is_retryable_read(&error) => {
                        unread.push(UnreadChapter::new(i, error));
                        chapters.push(ChapterStats {
                            chapter_index: i,
                            href: chapter.href.clone(),
                            linear: chapter.linear,
                            chars: 0,
                            images: 0,
                            links: 0,
                        });
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let chars = parsed.plain_text.chars().count();
                let mut images = 0usize;
                let mut links = 0usize;
                let mut prev_link: Option<&str> = None;
                for block in &parsed.blocks {
                    for inline in &block.inlines {
                        match inline {
                            Inline::Image { .. } | Inline::Svg { .. } => images += 1,
                            _ => {}
                        }
                        let at = CharOffset::new(inline.char_offset());
                        for piece in inline.pieces(TextRange::new(at, at)) {
                            let link = piece.ctx.and_then(|ctx| ctx.link.as_deref());
                            if link.is_some() && link != prev_link {
                                links += 1;
                            }
                            prev_link = link;
                        }
                    }
                }
                total_chars_all += chars;
                if chapter.linear {
                    total_chars += chars;
                }
                total_images += images;
                total_links += links;
                chapters.push(ChapterStats {
                    chapter_index: i,
                    href: chapter.href.clone(),
                    linear: chapter.linear,
                    chars,
                    images,
                    links,
                });
            }
            Ok(BookStats {
                chapters,
                total_chars,
                total_chars_all,
                total_images,
                total_links,
                toc_entries: self.toc.len(),
                unread,
            })
        })
    }
}

/// 一覧の項目の、いちばん後の行内。
#[derive(Clone, Copy)]
struct LinkEnd {
    index: usize,
    /// その行内の後ろの、本文の位置。
    end: usize,
    /// その行内を包む `<a>`。
    element: Option<ElemId>,
}

// ---------------------------------------------------------------- links

/// Whether a link stays inside the book or leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum LinkKind {
    /// The target is inside the book.
    Internal,
    /// The target is outside the book (a URL).
    External,
}

/// One link occurrence in reading order.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct BookLink {
    /// Where the link starts.
    pub at: BookPosition,
    /// Where an internal link leads: the start of the chapter when it has no
    /// fragment or the fragment is not found. `None` for a link that names no
    /// chapter of the book, and where targets were not resolved.
    pub target: Option<BookPosition>,
    /// Link text as written (may be empty for image links).
    pub text: String,
    /// Resolved archive path (+fragment) for internal links,
    /// raw URL for external ones.
    #[cfg_attr(
        feature = "serde",
        serde(serialize_with = "crate::serde_shapes::arc_str")
    )]
    pub href: Arc<str>,
    /// Whether the link stays in the book.
    pub kind: LinkKind,
}

/// Classify a resolved href: external when it carries an
/// allowed scheme (http/https/mailto/tel — dangerous schemes
/// were already dropped at parse time).
fn link_kind(href: &str) -> LinkKind {
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
    {
        LinkKind::External
    } else {
        LinkKind::Internal
    }
}

impl Book {
    /// Every link in the book, in reading order, with consecutive
    /// inlines of one anchor merged into a single entry. To follow a link
    /// tapped on a laid out page, use [`Book::link_position`].
    ///
    /// # Errors
    ///
    /// When a chapter cannot be read; [`Error::chapter_index`](crate::Error::chapter_index)
    /// says which.
    pub fn links(&self) -> crate::Result<Vec<BookLink>> {
        self.links_inner(None)
    }

    /// [`Book::links`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::links`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn links_with(&self, cancel: &CancelToken) -> crate::Result<Vec<BookLink>> {
        self.links_inner(Some(cancel))
    }

    fn links_inner(&self, cancel: Option<&CancelToken>) -> crate::Result<Vec<BookLink>> {
        crate::book::guard(|| collect_links(self, true, cancel))
    }
}

impl Book {
    /// Only the external links (for a "links in this book" list or
    /// a privacy check that the book points outside).
    ///
    /// # Errors
    ///
    /// When a chapter cannot be read, so that an empty list means the book has no
    /// external link; [`Error::chapter_index`](crate::Error::chapter_index) says
    /// which.
    pub fn external_links(&self) -> crate::Result<Vec<BookLink>> {
        self.external_links_inner(None)
    }

    /// [`Book::external_links`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::external_links`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn external_links_with(&self, cancel: &CancelToken) -> crate::Result<Vec<BookLink>> {
        self.external_links_inner(Some(cancel))
    }

    fn external_links_inner(&self, cancel: Option<&CancelToken>) -> crate::Result<Vec<BookLink>> {
        crate::book::guard(|| {
            let mut links = collect_links(self, false, cancel)?;
            links.retain(|link| link.kind == LinkKind::External);
            Ok(links)
        })
    }
}

/// 本のリンクを読む順に集める。`resolve` なら、本の中のリンクの行き先も埋める。
fn collect_links(
    book: &Book,
    resolve: bool,
    cancel: Option<&CancelToken>,
) -> crate::Result<Vec<BookLink>> {
    stop_if_cancelled(cancel)?;
    let chapters = chapter_indexes(book);
    let mut out: Vec<BookLink> = Vec::new();
    // ほかの章の断片を指す項目の番号を、行き先の章ごとに分ける。
    let mut pending: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    // 次のリンクをつなげるかを決める、直前の項目。字のある段落のものと、空白だけの段落のもの。
    let mut last_text: Option<LinkEnd> = None;
    let mut last_blank: Option<LinkEnd> = None;
    'chapters: for chapter_index in 0..book.chapters.len() {
        stop_if_cancelled(cancel)?;
        #[cfg(test)]
        count_work(book.chapters[chapter_index].xhtml.len());
        let parsed = read_chapter(book, chapter_index)?;
        for block in &parsed.blocks {
            // 空白だけの段落は本文に字を出さず、位置は次の字を指す。そのリンクは一覧に残すが、
            // 字のあるリンクとはつなげない（つなげると、位置と字がずれる）。
            let blank = is_blank_line_block(&block.inlines);
            let pieces = block
                .inline_ranges()
                .flat_map(|(inline, range)| inline.pieces(range));
            for piece in pieces {
                let Some(ctx) = piece.ctx else { continue };
                let Some(href) = ctx.link.as_ref() else {
                    continue;
                };
                let offset = piece.char_offset;
                let element = parsed.elems.chain(ctx.elem).nearest(|e| e.tag == "a");
                let end = piece.range.end().get();
                let previous = if blank {
                    // 間に字のある項目が無いときだけ。
                    last_blank.filter(|p| p.index + 1 == out.len())
                } else {
                    last_text
                };
                // 本文の位置が続いているか、同じ `<a>` の中のときだけつなげる。
                let joined = previous.filter(|p| {
                    let last = &out[p.index];
                    last.at.chapter_index == chapter_index
                        && *last.href == **href
                        && (p.end == offset || (element.is_some() && p.element == element))
                });
                if let Some(previous) = joined {
                    let text = piece.text;
                    let last = &mut out[previous.index];
                    if last.text.len() + text.len() <= 4096 {
                        last.text.push_str(text);
                    }
                    let now = Some(LinkEnd {
                        end,
                        element,
                        ..previous
                    });
                    if blank {
                        last_blank = now;
                    } else {
                        last_text = now;
                    }
                    continue;
                }
                if out.len() >= MAX_CATALOG_ITEMS {
                    break 'chapters;
                }
                let kind = link_kind(href);
                let mut target = None;
                if resolve && kind == LinkKind::Internal {
                    let (path, fragment) = match href.split_once('#') {
                        Some((p, f)) => (p, Some(f)),
                        None => (&**href, None),
                    };
                    #[cfg(test)]
                    count_work(1);
                    target = chapters
                        .get(path)
                        .map(|&chapter| BookPosition::new(chapter, CharOffset::new(0)));
                    if let (Some(target), Some(fragment)) = (target.as_mut(), fragment) {
                        if target.chapter_index == chapter_index {
                            if let Some(offset) = anchor_offset(&parsed.anchors, fragment) {
                                target.char_offset = offset;
                            }
                        } else {
                            pending
                                .entry(target.chapter_index)
                                .or_default()
                                .push(out.len());
                        }
                    }
                }
                out.push(BookLink {
                    at: BookPosition::new(chapter_index, CharOffset::new(offset)),
                    text: piece.text.chars().take(1024).collect(),
                    href: Arc::clone(href),
                    kind,
                    target,
                });
                let now = Some(LinkEnd {
                    index: out.len() - 1,
                    end,
                    element,
                });
                if blank {
                    last_blank = now;
                } else {
                    last_text = now;
                }
            }
        }
    }
    // 行き先の章は 1 つずつ解析し、要る位置を写したら手放す。
    for (target, links) in pending {
        #[cfg(test)]
        count_work(book.chapters[target].xhtml.len());
        stop_if_cancelled(cancel)?;
        let anchors = read_chapter(book, target)?.anchors;
        for link in links {
            let link = &mut out[link];
            let found = link
                .href
                .split_once('#')
                .and_then(|(_, fragment)| anchor_offset(&anchors, fragment));
            if let (Some(target), Some(offset)) = (link.target.as_mut(), found) {
                target.char_offset = offset;
            }
        }
    }
    Ok(out)
}

fn anchor_offset(anchors: &HashMap<String, usize>, fragment: &str) -> Option<CharOffset> {
    #[cfg(test)]
    count_work(1);
    anchors.get(fragment).copied().map(CharOffset::new)
}

// ---------------------------------------------------------------- images

/// One image occurrence with its alternative text, for
/// accessibility listings and image galleries.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ChapterImage {
    /// Where the image stands.
    pub at: BookPosition,
    /// Where the image comes from.
    pub source: ImageSource,
    /// The `alt` of an `img` as written, or the name of SVG written in the
    /// chapter, as [`ImagePlacement::alt`](crate::ImagePlacement::alt) gives it
    /// (empty when absent — itself an accessibility signal hosts may surface).
    pub alt: String,
    /// この章の画像と `<svg>` の中で何番目か。中身を引くときに使う。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) nth: usize,
}

impl ChapterImage {
    /// The bytes of the image, as `book` has them: the file of
    /// [`ImageSource::Book`], the decoded content of a `data:` URL, or the
    /// markup of an SVG written in the chapter, as the book has it (without
    /// what layout adds from the text around it, such as the font size and the
    /// color). `book` must be the one the
    /// list was made from. `None` for a URL outside the book, which is never
    /// fetched, and when there is nothing to read. The bytes may not be a
    /// usable image.
    ///
    /// # Errors
    ///
    /// When the chapter that holds a `data:` URL or an SVG cannot be read.
    pub fn bytes(&self, book: &Book) -> crate::Result<Option<Arc<[u8]>>> {
        crate::book::guard(|| match &self.source {
            ImageSource::Book(name) => Ok(book.image(name)),
            ImageSource::External(_) => Ok(None),
            ImageSource::Data | ImageSource::InlineSvg => {
                if book.chapter(self.at.chapter_index).is_none() {
                    return Ok(None);
                }
                let parsed = parse_book_chapter(book, self.at.chapter_index)?;
                let found = parsed
                    .blocks
                    .iter()
                    .flat_map(|block| &block.inlines)
                    .filter(|inline| matches!(inline, Inline::Image { .. } | Inline::Svg { .. }))
                    .nth(self.nth);
                Ok(match found {
                    Some(Inline::Image { src, .. }) => {
                        let url = parsed.elems.data_urls.get(src).map_or(&**src, |url| &**url);
                        crate::data_url::decode(url).map(Arc::from)
                    }
                    Some(Inline::Svg { markup, .. }) => Some(Arc::from(markup.as_bytes())),
                    _ => None,
                })
            }
        })
    }
}

/// Where an image of a chapter comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum ImageSource {
    /// A file of the book, by its archive path (see [`Book::image`](crate::Book::image)).
    Book(String),
    /// A URL that points outside the book, as written. It is never fetched.
    External(String),
    /// A `data:` URL. [`ChapterImage::bytes`] gives what it holds.
    Data,
    /// SVG written in the chapter itself.
    InlineSvg,
}

impl Book {
    /// Every image in reading order, with alt text.
    ///
    /// The `media` attribute of a `source` in a `picture` is not evaluated here, so
    /// a source that has one is not listed. The images a page shows are in the
    /// items of its [`Page`](crate::Page). For the image files of the book,
    /// wherever they are used, see [`Book::image_infos`].
    ///
    /// # Errors
    ///
    /// When a chapter cannot be read; [`Error::chapter_index`](crate::Error::chapter_index)
    /// says which.
    pub fn chapter_images(&self) -> crate::Result<Vec<ChapterImage>> {
        self.chapter_images_inner(None)
    }

    /// [`Book::chapter_images`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::chapter_images`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn chapter_images_with(&self, cancel: &CancelToken) -> crate::Result<Vec<ChapterImage>> {
        self.chapter_images_inner(Some(cancel))
    }

    fn chapter_images_inner(
        &self,
        cancel: Option<&CancelToken>,
    ) -> crate::Result<Vec<ChapterImage>> {
        crate::book::guard(|| {
            stop_if_cancelled(cancel)?;
            let mut out = Vec::new();
            for chapter_index in 0..self.chapters.len() {
                stop_if_cancelled(cancel)?;
                let parsed = read_chapter(self, chapter_index)?;
                let mut nth = 0;
                for block in &parsed.blocks {
                    for inline in &block.inlines {
                        match inline {
                            Inline::Image {
                                src,
                                outside,
                                deferred,
                                alt,
                                char_offset,
                                ..
                            } => out.push(ChapterImage {
                                at: BookPosition::new(chapter_index, CharOffset::new(*char_offset)),
                                source: if let Some(name) = deferred
                                    .as_deref()
                                    .filter(|name| self.images.contains_key(*name))
                                {
                                    ImageSource::Book(name.to_string())
                                } else if !*outside {
                                    ImageSource::Book(src.clone())
                                } else if crate::book::is_data_url(src) {
                                    ImageSource::Data
                                } else {
                                    ImageSource::External(src.clone())
                                },
                                alt: alt.clone(),
                                nth,
                            }),
                            Inline::Svg {
                                char_offset,
                                markup,
                                ctx,
                            } => out.push(ChapterImage {
                                at: BookPosition::new(chapter_index, CharOffset::new(*char_offset)),
                                source: ImageSource::InlineSvg,
                                // ページの絵の代わりの文と同じ。
                                alt: svg_name(
                                    parsed.elems.get(ctx.elem).attr("aria-label"),
                                    markup,
                                )
                                .map(String::from)
                                .unwrap_or_default(),
                                nth,
                            }),
                            _ => {}
                        }
                        if matches!(inline, Inline::Image { .. } | Inline::Svg { .. }) {
                            nth += 1;
                        }
                        if out.len() >= MAX_CATALOG_ITEMS {
                            return Ok(out);
                        }
                    }
                }
            }
            Ok(out)
        })
    }
}

pub(crate) fn is_image_only_chapter(book: &Book, chapter_index: usize) -> crate::Result<bool> {
    crate::book::guard(|| {
        let Some(chapter) = book.chapter(chapter_index) else {
            return Ok(false);
        };
        let parsed = parse_chapter_to_report(&chapter.shared_xhtml()?, chapter.href());
        if !parsed.plain_text.trim().is_empty() {
            return Ok(false);
        }
        Ok(parsed.blocks.iter().any(|block| {
            block
                .inlines
                .iter()
                .any(|i| matches!(i, Inline::Image { .. } | Inline::Svg { .. }))
        }))
    })
}

impl<'a> crate::book::Chapter<'a> {
    /// True when the chapter carries no readable text (only images, SVG or
    /// white space): illustration pages, cover chapters and the like. Hosts use
    /// this to leave out progress footers and text selection on such pages.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn is_image_only(self) -> crate::Result<bool> {
        is_image_only_chapter(self.book, self.index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    fn chapter(href: &str, body: &str) -> ChapterPart {
        ChapterPart {
            href: href.to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            spine_index: 0,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
            marks: Default::default(),
        }
    }

    fn sample_book() -> Book {
        BookParts {
            title: "t".to_string(),
            chapters: vec![
                chapter(
                    "c1.xhtml",
                    "<h1 id=\"a\">一章</h1><p>本文<a href=\"c2.xhtml#x\">次へ</a>と<a href=\"https://example.com/\">外</a></p><p><img src=\"i.png\" alt=\"挿絵\"/></p>",
                ),
                chapter("c2.xhtml", "<h1 id=\"x\">二章</h1><p>続き</p>"),
                chapter("c3.xhtml", "<p><img src=\"only.png\" alt=\"\"/></p>"),
            ],
            toc: vec![
                TocEntry {
                    label: "一章".into(),
                    chapter_index: Some(0),
                    at: None,
                    level: 0,
                    ..Default::default()
                },
                TocEntry {
                    label: "二章".into(),
                    chapter_index: Some(1),
                    at: None,
                    level: 0,
                    ..Default::default()
                },
            ],
            ..BookParts::default()
        }.into_book()
    }

    #[test]
    fn toc_position_and_path() {
        let book = sample_book();
        assert_eq!(
            book.toc_entry_index_at(BookPosition::new(0, CharOffset::new(0)))
                .unwrap(),
            Some(0)
        );
        assert_eq!(
            book.toc_entry_index_at(BookPosition::new(1, CharOffset::new(5)))
                .unwrap(),
            Some(1)
        );
        assert_eq!(
            book.toc_entry_at(BookPosition::new(2, CharOffset::new(0)))
                .unwrap()
                .unwrap()
                .label,
            "二章"
        );
        assert_eq!(
            book.toc_path_at(BookPosition::new(1, CharOffset::new(0)))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn stats_links_images() {
        let book = sample_book();
        let stats = book.stats().unwrap();
        assert_eq!(stats.chapters.len(), 3);
        assert!(stats.total_chars > 0);
        assert_eq!(stats.total_images, 2);
        let links = book.links().unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].kind, LinkKind::Internal);
        assert_eq!(links[0].target.map(|t| t.chapter_index), Some(1));
        assert_eq!(book.external_links().unwrap().len(), 1);
        let images = book.chapter_images().unwrap();
        assert_eq!(images[0].alt, "挿絵");
        assert!(is_image_only_chapter(&book, 2).unwrap());
        assert!(!is_image_only_chapter(&book, 0).unwrap());
        let only_images: Vec<usize> = (0..book.chapter_len())
            .filter(|&i| is_image_only_chapter(&book, i).unwrap())
            .collect();
        assert_eq!(only_images, [2]);
    }

    #[test]
    fn an_image_says_where_it_comes_from() {
        let mut book = sample_book();
        book.chapters.truncate(1);
        book.chapters[0].href = "OEBPS/c.xhtml".to_string();
        book.chapters[0].xhtml = "<html><body><p>\
            <img src=\"a.png\"/><img src=\"img:1.png\"/>\
            <img src=\"https://example.com/a.png?x#y\"/><img src=\"//host/a.png\"/>\
            <img src=\"file:/a.png\"/><img src=\" DATA:image/png;base64,//8=\"/>\
            <svg width=\"1\" height=\"1\"></svg></p></body></html>"
            .to_string()
            .into();
        let sources: Vec<_> = book
            .chapter_images()
            .unwrap()
            .into_iter()
            .map(|i| i.source)
            .collect();
        let external = |url: &str| ImageSource::External(url.to_string());
        assert_eq!(
            sources,
            [
                ImageSource::Book("OEBPS/a.png".to_string()),
                ImageSource::Book("OEBPS/img:1.png".to_string()),
                external("https://example.com/a.png?x#y"),
                external("//host/a.png"),
                external("file:/a.png"),
                ImageSource::Data,
                ImageSource::InlineSvg,
            ]
        );
    }

    #[test]
    fn a_file_of_the_book_named_like_a_url_is_of_the_book() {
        let mut book = sample_book();
        book.chapters.truncate(1);
        book.chapters[0].href = "c.xhtml".to_string();
        book.chapters[0].xhtml = "<html><body><p><img src=\"./data:1.png\"/></p></body></html>"
            .to_string()
            .into();
        book.insert_image("data:1.png", vec![0u8; 4]);
        let sources: Vec<_> = book
            .chapter_images()
            .unwrap()
            .into_iter()
            .map(|i| i.source)
            .collect();
        assert_eq!(sources, [ImageSource::Book("data:1.png".to_string())]);
    }

    #[test]
    fn progression_defaults() {
        let mut book = sample_book();
        assert_eq!(
            book.effective_page_progression(None),
            PageProgressionDirection::Ltr
        );
        book.vertical = true;
        assert_eq!(
            book.effective_page_progression(None),
            PageProgressionDirection::Rtl
        );
    }
}
