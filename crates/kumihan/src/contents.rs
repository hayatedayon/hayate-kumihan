//! What a host UI shows about a book without typesetting it: the current
//! table-of-contents entry, the default page progression, reading
//! statistics, and link and image inventories (including image-only
//! chapter detection).
//!
//! Everything here is derived from the parsed [`Book`] without typesetting,
//! so hosts can populate sidebars and menus before (or without) laying the
//! book out.

use crate::book::{Book, PageProgressionDirection, TocEntry};
use crate::html::parse_chapter_without_relations;
use crate::html::{is_blank_line_block, ElemId, ElemTable, Inline};
use crate::location::{BookPosition, CharOffset};
use crate::reading::SpreadDirection;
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

// ---------------------------------------------------------------- progression

/// Spread direction implied by the book's declared page
/// progression, falling back to the writing mode when the book
/// declares the EPUB default but is vertical (Japanese books
/// often omit the attribute and rely on `writing-mode`).
pub fn spread_direction_for_book(book: &Book) -> SpreadDirection {
    if book.page_progression.is_rtl() || book.vertical {
        SpreadDirection::RightToLeft
    } else {
        SpreadDirection::LeftToRight
    }
}

/// Effective progression for page-turn keys: declared direction,
/// with vertical books treated as right-to-left even when the
/// attribute is absent (the common Japanese EPUB shape).
pub fn effective_page_progression(book: &Book) -> PageProgressionDirection {
    if book.page_progression.is_rtl() || book.vertical {
        PageProgressionDirection::Rtl
    } else {
        PageProgressionDirection::Ltr
    }
}

// ---------------------------------------------------------------- toc position

/// Index into `book.toc` of the entry governing a reading
/// position: the last entry at or before `position` in reading order. `None` before the first
/// entry or when the book has no table of contents. This is the
/// "highlight the current chapter in the sidebar" lookup.
pub fn toc_entry_index_at(book: &Book, position: BookPosition) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, entry) in book.toc.iter().enumerate() {
        let Some(entry_chapter) = entry.chapter_index else {
            continue;
        };
        let entry_offset = entry.char_offset.unwrap_or(CharOffset::new(0));
        if BookPosition::new(entry_chapter, entry_offset) <= position {
            best = Some(i);
        }
    }
    best
}

/// The governing TOC entry itself; see [`toc_entry_index_at`].
pub fn toc_entry_at(book: &Book, position: BookPosition) -> Option<&TocEntry> {
    toc_entry_index_at(book, position).map(|i| &book.toc[i])
}

/// Breadcrumb of TOC entries from the top level down to the
/// governing entry (e.g. part > chapter > section), for headers
/// that show where the reader currently is.
pub fn toc_path_at(book: &Book, position: BookPosition) -> Vec<&TocEntry> {
    let Some(mut index) = toc_entry_index_at(book, position) else {
        return Vec::new();
    };
    let mut path = vec![&book.toc[index]];
    let mut level = book.toc[index].level;
    while level > 0 && index > 0 {
        index -= 1;
        if book.toc[index].level < level {
            level = book.toc[index].level;
            path.push(&book.toc[index]);
        }
    }
    path.reverse();
    path
}

// ---------------------------------------------------------------- statistics

/// Per-chapter character counts.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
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
pub struct BookStats {
    /// Counts for each chapter.
    pub chapters: Vec<ChapterStats>,
    /// Characters in linear chapters (the reading flow).
    pub total_chars: usize,
    /// Characters in all chapters including non-linear ones.
    pub total_chars_all: usize,
    /// Images in all chapters.
    pub total_images: usize,
    /// Links in all chapters.
    pub total_links: usize,
    /// Entries in the table of contents.
    pub toc_entries: usize,
    /// Estimated reading time for the linear flow at the given
    /// speed. Japanese prose averages roughly 400-600
    /// characters per minute for most readers.
    pub estimated_minutes: f32,
}

/// Default reading speed assumption, characters per minute.
pub const DEFAULT_CHARS_PER_MINUTE: f32 = 500.0;

/// Statistics of the book, with the estimated reading time at [`DEFAULT_CHARS_PER_MINUTE`].
pub fn book_stats(book: &Book) -> BookStats {
    book_stats_at_speed(book, DEFAULT_CHARS_PER_MINUTE)
}

/// Statistics of the book, with the estimated reading time at `chars_per_minute`.
pub fn book_stats_at_speed(book: &Book, chars_per_minute: f32) -> BookStats {
    crate::book::guarded(
        || BookStats {
            chapters: Vec::new(),
            total_chars: 0,
            total_chars_all: 0,
            total_images: 0,
            total_links: 0,
            toc_entries: 0,
            estimated_minutes: 0.0,
        },
        || {
            let mut chapters = Vec::with_capacity(book.chapters.len());
            let mut total_chars = 0usize;
            let mut total_chars_all = 0usize;
            let mut total_images = 0usize;
            let mut total_links = 0usize;
            for (i, chapter) in book.chapters.iter().enumerate() {
                let parsed = parse_chapter_without_relations(&chapter.xhtml, &chapter.href);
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
                        let link = inline_link(inline);
                        if link.is_some() && link != prev_link {
                            links += 1;
                        }
                        prev_link = link;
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
            let speed = if chars_per_minute.is_finite() && chars_per_minute > 0.0 {
                chars_per_minute
            } else {
                DEFAULT_CHARS_PER_MINUTE
            };
            BookStats {
                chapters,
                total_chars,
                total_chars_all,
                total_images,
                total_links,
                toc_entries: book.toc.len(),
                estimated_minutes: total_chars as f32 / speed,
            }
        },
    )
}

/// Estimated minutes to read `chars` characters at `speed`
/// characters per minute (invalid speeds use the default).
pub fn estimated_reading_minutes(chars: usize, chars_per_minute: f32) -> f32 {
    let speed = if chars_per_minute.is_finite() && chars_per_minute > 0.0 {
        chars_per_minute
    } else {
        DEFAULT_CHARS_PER_MINUTE
    };
    chars as f32 / speed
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

fn link_element(elems: &ElemTable, inline: &Inline) -> Option<ElemId> {
    let elem = match inline {
        Inline::Text { ctx, .. }
        | Inline::Ruby { ctx, .. }
        | Inline::Image { ctx, .. }
        | Inline::Math { ctx, .. }
        | Inline::Svg { ctx, .. }
        | Inline::CellEnd { ctx, .. } => ctx.elem,
        Inline::Break { .. } => return None,
    };
    elems.chain(elem).nearest(|e| e.tag == "a")
}

fn inline_link(inline: &Inline) -> Option<&str> {
    match inline {
        Inline::Text { ctx, .. }
        | Inline::Ruby { ctx, .. }
        | Inline::Image { ctx, .. }
        | Inline::Math { ctx, .. }
        | Inline::Svg { ctx, .. }
        | Inline::CellEnd { ctx, .. } => ctx.link.as_deref(),
        Inline::Break { .. } => None,
    }
}

fn inline_text(inline: &Inline) -> &str {
    match inline {
        Inline::Text { text, .. } | Inline::Math { text, .. } => text,
        Inline::Ruby { base, .. } => base,
        Inline::Image { alt, .. } => alt,
        _ => "",
    }
}

// ---------------------------------------------------------------- links

/// Whether a link stays inside the book or leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkKind {
    /// The target is inside the book.
    Internal,
    /// The target is outside the book (a URL).
    External,
}

/// One link occurrence in reading order.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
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
    pub href: String,
    /// Whether the link stays in the book.
    pub kind: LinkKind,
}

/// Classify a resolved href: external when it carries an
/// allowed scheme (http/https/mailto/tel — dangerous schemes
/// were already dropped at parse time).
pub fn link_kind(href: &str) -> LinkKind {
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

/// Every link in the book, in reading order, with consecutive
/// inlines of one anchor merged into a single entry.
pub fn book_links(book: &Book) -> Vec<BookLink> {
    crate::book::guarded_default(|| collect_links(book, true))
}

/// Only the external links (for a "links in this book" list or
/// a privacy check that the book points outside).
pub fn external_links(book: &Book) -> Vec<BookLink> {
    crate::book::guarded_default(|| {
        collect_links(book, false)
            .into_iter()
            .filter(|l| l.kind == LinkKind::External)
            .collect()
    })
}

/// 本のリンクを読む順に集める。`resolve` なら、本の中のリンクの行き先も埋める。
fn collect_links(book: &Book, resolve: bool) -> Vec<BookLink> {
    let chapters = chapter_indexes(book);
    let mut out: Vec<BookLink> = Vec::new();
    // ほかの章の断片を指す項目の番号を、行き先の章ごとに分ける。
    let mut pending: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    // 次のリンクをつなげるかを決める、直前の項目。字のある段落のものと、空白だけの段落のもの。
    let mut last_text: Option<LinkEnd> = None;
    let mut last_blank: Option<LinkEnd> = None;
    'chapters: for (chapter_index, chapter) in book.chapters.iter().enumerate() {
        #[cfg(test)]
        count_work(chapter.xhtml.len());
        let parsed = parse_chapter_without_relations(&chapter.xhtml, &chapter.href);
        for block in &parsed.blocks {
            // 空白だけの段落は本文に字を出さず、位置は次の字を指す。そのリンクは一覧に残すが、
            // 字のあるリンクとはつなげない（つなげると、位置と字がずれる）。
            let blank = is_blank_line_block(&block.inlines);
            for (inline, range) in block.inline_ranges() {
                let Some(href) = inline_link(inline) else {
                    continue;
                };
                let offset = inline.char_offset();
                let element = link_element(&parsed.elems, inline);
                let end = range.end().get();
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
                        && last.href == href
                        && (p.end == offset || (element.is_some() && p.element == element))
                });
                if let Some(previous) = joined {
                    let text = inline_text(inline);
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
                        None => (href, None),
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
                    text: inline_text(inline).chars().take(1024).collect(),
                    href: href.to_string(),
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
        let chapter = &book.chapters[target];
        #[cfg(test)]
        count_work(chapter.xhtml.len());
        let anchors = parse_chapter_without_relations(&chapter.xhtml, &chapter.href).anchors;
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
    out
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
pub struct ChapterImage {
    /// Where the image stands.
    pub at: BookPosition,
    /// Where the image comes from.
    pub source: ImageSource,
    /// `alt` text as written (empty when absent — itself an
    /// accessibility signal hosts may surface).
    pub alt: String,
    /// この章の画像と `<svg>` の中で何番目か。中身を引くときに使う。
    nth: usize,
}

impl ChapterImage {
    /// The bytes of the image, as `book` has them: the file of
    /// [`ImageSource::Book`], the decoded content of a `data:` URL, or the
    /// markup of an SVG written in the chapter. `book` must be the one the
    /// list was made from. `None` for a URL outside the book, which is never
    /// fetched, and when there is nothing to read. The bytes may not be a
    /// usable image.
    pub fn bytes(&self, book: &Book) -> Option<Arc<[u8]>> {
        crate::book::guarded_default(|| match &self.source {
            ImageSource::Book(name) => book.image(name),
            ImageSource::External(_) => None,
            ImageSource::Data | ImageSource::InlineSvg => {
                let chapter = book.chapters.get(self.at.chapter_index)?;
                let parsed = parse_chapter_without_relations(&chapter.xhtml, &chapter.href);
                let inline = parsed
                    .blocks
                    .iter()
                    .flat_map(|block| &block.inlines)
                    .filter(|inline| matches!(inline, Inline::Image { .. } | Inline::Svg { .. }))
                    .nth(self.nth)?;
                match inline {
                    Inline::Image { src, .. } => crate::data_url::decode(src).map(Arc::from),
                    Inline::Svg { markup, .. } => Some(Arc::from(markup.as_bytes())),
                    _ => None,
                }
            }
        })
    }
}

/// Where an image of a chapter comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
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

/// Every image in reading order, with alt text.
///
/// The `media` attribute of a `source` in a `picture` is not evaluated here, so
/// a source that has one is not listed. The images a page shows are in the
/// items of its [`Page`](crate::Page).
pub fn book_images(book: &Book) -> Vec<ChapterImage> {
    crate::book::guarded_default(|| {
        let mut out = Vec::new();
        for (chapter_index, chapter) in book.chapters.iter().enumerate() {
            let parsed = parse_chapter_without_relations(&chapter.xhtml, &chapter.href);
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
                                .filter(|name| book.images.contains_key(*name))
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
                        Inline::Svg { char_offset, .. } => out.push(ChapterImage {
                            at: BookPosition::new(chapter_index, CharOffset::new(*char_offset)),
                            source: ImageSource::InlineSvg,
                            alt: String::new(),
                            nth,
                        }),
                        _ => {}
                    }
                    if matches!(inline, Inline::Image { .. } | Inline::Svg { .. }) {
                        nth += 1;
                    }
                    if out.len() >= MAX_CATALOG_ITEMS {
                        return out;
                    }
                }
            }
        }
        out
    })
}

/// True when a chapter carries no readable text (only images /
/// SVG / whitespace): illustration pages, cover chapters and
/// the like. Hosts use this to suppress progress footers and
/// text-selection affordances on such pages.
pub fn is_image_only_chapter(book: &Book, chapter_index: usize) -> bool {
    crate::book::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return false;
        };
        let parsed = parse_chapter_without_relations(&chapter.xhtml, &chapter.href);
        if !parsed.plain_text.trim().is_empty() {
            return false;
        }
        parsed.blocks.iter().any(|block| {
            block
                .inlines
                .iter()
                .any(|i| matches!(i, Inline::Image { .. } | Inline::Svg { .. }))
        })
    })
}

/// Indices of all image-only chapters.
pub fn image_only_chapters(book: &Book) -> Vec<usize> {
    crate::book::guarded_default(|| {
        (0..book.chapters.len())
            .filter(|&i| is_image_only_chapter(book, i))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Chapter;
    use crate::book::{BookParts, ChapterPart};

    fn chapter(href: &str, body: &str) -> Chapter {
        ChapterPart {
            href: href.to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            spine_index: 0,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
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
                    char_offset: Some(CharOffset::new(0)),
                    level: 0,
                    ..Default::default()
                },
                TocEntry {
                    label: "二章".into(),
                    chapter_index: Some(1),
                    char_offset: Some(CharOffset::new(0)),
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
            toc_entry_index_at(&book, BookPosition::new(0, CharOffset::new(0))),
            Some(0)
        );
        assert_eq!(
            toc_entry_index_at(&book, BookPosition::new(1, CharOffset::new(5))),
            Some(1)
        );
        assert_eq!(
            toc_entry_at(&book, BookPosition::new(2, CharOffset::new(0)))
                .unwrap()
                .label,
            "二章"
        );
        assert_eq!(
            toc_path_at(&book, BookPosition::new(1, CharOffset::new(0))).len(),
            1
        );
    }

    #[test]
    fn stats_links_images() {
        let book = sample_book();
        let stats = book_stats(&book);
        assert_eq!(stats.chapters.len(), 3);
        assert!(stats.total_chars > 0);
        assert_eq!(stats.total_images, 2);
        let links = book_links(&book);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].kind, LinkKind::Internal);
        assert_eq!(links[0].target.map(|t| t.chapter_index), Some(1));
        assert_eq!(external_links(&book).len(), 1);
        let images = book_images(&book);
        assert_eq!(images[0].alt, "挿絵");
        assert!(is_image_only_chapter(&book, 2));
        assert!(!is_image_only_chapter(&book, 0));
        assert_eq!(image_only_chapters(&book), vec![2]);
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
            .to_string();
        let sources: Vec<_> = book_images(&book).into_iter().map(|i| i.source).collect();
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
        book.chapters[0].xhtml =
            "<html><body><p><img src=\"./data:1.png\"/></p></body></html>".to_string();
        book.insert_image("data:1.png", vec![0u8; 4]);
        let sources: Vec<_> = book_images(&book).into_iter().map(|i| i.source).collect();
        assert_eq!(sources, [ImageSource::Book("data:1.png".to_string())]);
    }

    #[test]
    fn progression_defaults() {
        let mut book = sample_book();
        assert_eq!(
            effective_page_progression(&book),
            PageProgressionDirection::Ltr
        );
        book.vertical = true;
        assert_eq!(
            effective_page_progression(&book),
            PageProgressionDirection::Rtl
        );
        assert_eq!(
            spread_direction_for_book(&book),
            SpreadDirection::RightToLeft
        );
    }
}
