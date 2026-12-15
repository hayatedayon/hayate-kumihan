//! Book-level cataloguing helpers for host UIs: current table of
//! contents entry, reading statistics, link and image inventories,
//! image-only chapter detection, fixed-layout spread placement and
//! media-overlay synchronisation lookups.
//!
//! Everything here is derived from the parsed [`Book`] without
//! typesetting, so hosts can populate sidebars and menus before
//! (or without) laying the book out. The one exception is
//! [`fixed_layout_spread_page`] and friends, which decode the
//! placed page images into a display list so fixed-layout books
//! reach the renderer through the same [`Page`] shape as
//! reflowable ones.

use std::collections::HashMap;

use crate::display::{DisplayItem, ImageHandle, ImageMeta, ImagePlacement, Page};
use crate::epub::{
    parse_chapter, Book, FixedLayoutPage, Inline, PageProgressionDirection, TocEntry,
};
use crate::error::{Error, Result};
use crate::layout::decode_image;
use crate::location::CharOffset;
use crate::reading::SpreadDirection;

const MAX_CATALOG_ITEMS: usize = 100_000;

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
/// position: the last entry at or before (`chapter_index`,
/// `char_offset`) in reading order. `None` before the first
/// entry or when the book has no table of contents. This is the
/// "highlight the current chapter in the sidebar" lookup.
pub fn toc_entry_index_at(
    book: &Book,
    chapter_index: usize,
    char_offset: CharOffset,
) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, entry) in book.toc.iter().enumerate() {
        let Some(entry_chapter) = entry.chapter_index else {
            continue;
        };
        let entry_offset = entry.char_offset.unwrap_or(CharOffset(0));
        if entry_chapter < chapter_index
            || (entry_chapter == chapter_index && entry_offset <= char_offset)
        {
            best = Some(i);
        }
    }
    best
}

/// The governing TOC entry itself; see [`toc_entry_index_at`].
pub fn toc_entry_at(
    book: &Book,
    chapter_index: usize,
    char_offset: CharOffset,
) -> Option<&TocEntry> {
    toc_entry_index_at(book, chapter_index, char_offset).map(|i| &book.toc[i])
}

/// Breadcrumb of TOC entries from the top level down to the
/// governing entry (e.g. part > chapter > section), for headers
/// that show where the reader currently is.
pub fn toc_path_at(book: &Book, chapter_index: usize, char_offset: CharOffset) -> Vec<&TocEntry> {
    let Some(mut index) = toc_entry_index_at(book, chapter_index, char_offset) else {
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
    crate::epub::guarded(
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
                let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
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
    /// Chapter holding the link.
    pub chapter_index: usize,
    /// Character offset of the link in the chapter.
    pub char_offset: CharOffset,
    /// Link text as written (may be empty for image links).
    pub text: String,
    /// Resolved archive path (+fragment) for internal links,
    /// raw URL for external ones.
    pub href: String,
    /// Whether the link stays in the book.
    pub kind: LinkKind,
    /// Target chapter for internal links, when resolvable.
    pub target_chapter: Option<usize>,
    /// Target char offset for internal links, when resolvable.
    pub target_offset: Option<CharOffset>,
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
    crate::epub::guarded_default(|| {
        let mut out: Vec<BookLink> = Vec::new();
        for (chapter_index, chapter) in book.chapters.iter().enumerate() {
            let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
            for block in &parsed.blocks {
                for inline in &block.inlines {
                    let Some(href) = inline_link(inline) else {
                        continue;
                    };
                    let offset = inline.char_offset();
                    if let Some(last) = out.last_mut() {
                        if last.chapter_index == chapter_index && last.href == href {
                            // Same anchor continuing: extend its text.
                            let text = inline_text(inline);
                            if last.text.len() + text.len() <= 4096 {
                                last.text.push_str(text);
                            }
                            continue;
                        }
                    }
                    if out.len() >= MAX_CATALOG_ITEMS {
                        return out;
                    }
                    let kind = link_kind(href);
                    let (target_chapter, target_offset) = if kind == LinkKind::Internal {
                        resolve_internal_target(book, href)
                    } else {
                        (None, None)
                    };
                    out.push(BookLink {
                        chapter_index,
                        char_offset: CharOffset(offset),
                        text: inline_text(inline).chars().take(1024).collect(),
                        href: href.to_string(),
                        kind,
                        target_chapter,
                        target_offset,
                    });
                }
            }
        }
        out
    })
}

/// Only the external links (for a "links in this book" list or
/// a privacy check that the book points outside).
pub fn external_links(book: &Book) -> Vec<BookLink> {
    crate::epub::guarded_default(|| {
        book_links(book)
            .into_iter()
            .filter(|l| l.kind == LinkKind::External)
            .collect()
    })
}

fn resolve_internal_target(book: &Book, href: &str) -> (Option<usize>, Option<CharOffset>) {
    let (path, fragment) = match href.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (href, None),
    };
    let Some(chapter_index) = book.chapters.iter().position(|c| c.href == path) else {
        return (None, None);
    };
    let offset = fragment.and_then(|frag| {
        let chapter = &book.chapters[chapter_index];
        parse_chapter(&chapter.xhtml, &chapter.href)
            .anchors
            .get(frag)
            .copied()
            .map(CharOffset)
    });
    (Some(chapter_index), offset)
}

// ---------------------------------------------------------------- images

/// One image occurrence with its alternative text, for
/// accessibility listings and image galleries.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ChapterImage {
    /// Chapter holding the image.
    pub chapter_index: usize,
    /// Character offset of the image in the chapter.
    pub char_offset: CharOffset,
    /// Archive path of the image (see [`Book::image`](crate::Book::image)); empty for inline SVG.
    pub href: String,
    /// `alt` text as written (empty when absent — itself an
    /// accessibility signal hosts may surface).
    pub alt: String,
    /// Whether the image is inline SVG markup instead of a file.
    pub inline_svg: bool,
}

/// Every image in reading order, with alt text.
pub fn book_images(book: &Book) -> Vec<ChapterImage> {
    crate::epub::guarded_default(|| {
        let mut out = Vec::new();
        for (chapter_index, chapter) in book.chapters.iter().enumerate() {
            let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
            for block in &parsed.blocks {
                for inline in &block.inlines {
                    match inline {
                        Inline::Image {
                            src,
                            alt,
                            char_offset,
                            ..
                        } => out.push(ChapterImage {
                            chapter_index,
                            char_offset: CharOffset(*char_offset),
                            href: src.clone(),
                            alt: alt.clone(),
                            inline_svg: false,
                        }),
                        Inline::Svg { char_offset, .. } => out.push(ChapterImage {
                            chapter_index,
                            char_offset: CharOffset(*char_offset),
                            href: String::new(),
                            alt: String::new(),
                            inline_svg: true,
                        }),
                        _ => {}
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
    crate::epub::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return false;
        };
        let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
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
    crate::epub::guarded_default(|| {
        (0..book.chapters.len())
            .filter(|&i| is_image_only_chapter(book, i))
            .collect()
    })
}

// ---------------------------------------------------------------- fixed layout spreads

/// One fixed-layout page placed inside a spread viewport.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FixedPagePlacement {
    /// Index into `Book::fixed_layout_pages`.
    pub page_index: usize,
    /// Top-left corner in viewport coordinates.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
    /// Scale from the page's declared size to the placement.
    pub scale: f32,
}

/// A spread of fixed-layout pages fitted into a viewport.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FixedSpread {
    /// The pages of the spread.
    pub placements: Vec<FixedPagePlacement>,
}

/// Options for [`fixed_layout_spreads_with_options`]: the
/// per-book choices a reading app can offer for comics and
/// fixed-layout books (spread shifted by one page, page-turn
/// direction reversed against the book's declaration).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FixedSpreadOptions {
    /// First page (cover) stands alone before pairing starts.
    pub cover_alone: bool,
    /// Pair from the first page instead: (0,1), (2,3), ... in
    /// place of cover-alone then (1,2), (3,4), ... Only
    /// meaningful when no page declares its spread side; see
    /// [`can_shift_fixed_spread`]. Wins over `cover_alone`.
    pub shifted: bool,
    /// Page-turn direction override (`None` follows the book).
    /// Declared `page-spread-left/right` sides flip with it,
    /// matching the host's reversed-direction behaviour.
    pub direction: Option<SpreadDirection>,
}

impl Default for FixedSpreadOptions {
    fn default() -> Self {
        Self {
            cover_alone: true,
            shifted: false,
            direction: None,
        }
    }
}

/// Whether the spread pairing of this fixed-layout book may be
/// shifted by one page: no page declares its own spread side
/// (the book's own pairing wins then) and at least one pair
/// exists to re-pair.
pub fn can_shift_fixed_spread(book: &Book) -> bool {
    book.fixed_layout_pages.len() >= 2
        && book
            .fixed_layout_pages
            .iter()
            .all(|page| page.page_spread.is_none())
}

/// Whether the fixed-layout display modes (fit / width /
/// vertical scroll) may be offered for this book: every
/// chapter is a fixed-layout page, so the display does not
/// change shape mid-book. Comics (no text chapters) qualify.
pub fn can_choose_fixed_view(book: &Book) -> bool {
    if book.fixed_layout_pages.is_empty() {
        return false;
    }
    book.chapters.iter().enumerate().all(|(index, _)| {
        book.fixed_layout_pages
            .iter()
            .any(|page| page.chapter_index == Some(index))
    })
}

/// The container widths [`should_show_spread`] compares against, in the
/// host's display units. [`Default`] gives 600, 900 and 600.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SpreadThresholds {
    /// A book that declares `rendition:spread` as `both` spreads in a
    /// container wider than this.
    pub both: f32,
    /// `landscape`, and a book that declares nothing, spread in a
    /// landscape container wider than this.
    pub landscape: f32,
    /// `portrait` spreads in a portrait container wider than this.
    pub portrait: f32,
}

impl SpreadThresholds {
    /// Thresholds for `both`, `landscape` and `portrait` containers.
    pub fn new(both: f32, landscape: f32, portrait: f32) -> Self {
        Self {
            both,
            landscape,
            portrait,
        }
    }
}

impl Default for SpreadThresholds {
    fn default() -> Self {
        Self::new(600.0, 900.0, 600.0)
    }
}

/// Whether two pages should be shown side by side, from the
/// book's `rendition:spread` declaration, the reader's spread
/// preference and the container shape. With the default
/// [`SpreadThresholds`], `both` needs a container wider than
/// 600, `landscape` (and a book that declares nothing) a
/// landscape container wider than 900, `portrait` a portrait
/// container wider than 600, and `none` never spreads.
pub fn should_show_spread(
    book: &Book,
    user_spread: bool,
    container_width: f32,
    landscape: bool,
    thresholds: &SpreadThresholds,
) -> bool {
    if !user_spread {
        return false;
    }
    match book.rendition.spread.as_deref() {
        Some("none") => false,
        Some("both") => container_width > thresholds.both,
        Some("landscape") => landscape && container_width > thresholds.landscape,
        Some("portrait") => !landscape && container_width > thresholds.portrait,
        _ => landscape && container_width > thresholds.landscape,
    }
}

/// Assemble fixed-layout pages (pre-paginated EPUB / CBZ) into
/// spreads fitted to a viewport: pairing follows the book's
/// page progression, `page-spread-center` pages stand alone,
/// and each page is scaled to fit its half (or the whole
/// viewport when alone) preserving aspect ratio, centred
/// vertically and against the gutter horizontally.
///
/// `cover_alone` puts the first page on its own spread, the
/// usual book shape. Pages without declared dimensions are
/// treated as viewport-sized.
pub fn fixed_layout_spreads(
    book: &Book,
    viewport_width: f32,
    viewport_height: f32,
    cover_alone: bool,
) -> Vec<FixedSpread> {
    fixed_layout_spreads_with_options(
        book,
        viewport_width,
        viewport_height,
        &FixedSpreadOptions {
            cover_alone,
            ..FixedSpreadOptions::default()
        },
    )
}

/// [`fixed_layout_spreads`] with the per-book choices of
/// [`FixedSpreadOptions`]. A declared `page-spread-left/right` pair wins over the
/// cover/shift parity, a centre page stands alone, and
/// undeclared pages pair only with undeclared neighbours
/// (cover alone, then (1,2), (3,4), ...; shifted pairs
/// (0,1), (2,3), ...).
pub fn fixed_layout_spreads_with_options(
    book: &Book,
    viewport_width: f32,
    viewport_height: f32,
    options: &FixedSpreadOptions,
) -> Vec<FixedSpread> {
    use crate::epub::PageSpreadSide;
    let pages = &book.fixed_layout_pages;
    if pages.is_empty()
        || !viewport_width.is_finite()
        || !viewport_height.is_finite()
        || viewport_width <= 0.0
        || viewport_height <= 0.0
    {
        return Vec::new();
    }
    let book_direction = spread_direction_for_book(book);
    let direction = options.direction.unwrap_or(book_direction);
    let rtl = direction == SpreadDirection::RightToLeft;
    // Reversing the page-turn direction flips declared sides.
    let flip = direction != book_direction;
    let side_of = |index: usize| -> Option<PageSpreadSide> {
        pages
            .get(index)
            .and_then(|page| page.page_spread)
            .map(|side| {
                if flip {
                    match side {
                        PageSpreadSide::Left => PageSpreadSide::Right,
                        PageSpreadSide::Right => PageSpreadSide::Left,
                        PageSpreadSide::Center => PageSpreadSide::Center,
                    }
                } else {
                    side
                }
            })
    };
    let first_side = if rtl {
        PageSpreadSide::Right
    } else {
        PageSpreadSide::Left
    };
    let second_side = if rtl {
        PageSpreadSide::Left
    } else {
        PageSpreadSide::Right
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut index = 0usize;
    while index < pages.len() {
        let pair = match side_of(index) {
            Some(PageSpreadSide::Center) => false,
            Some(side) if side == first_side => side_of(index + 1) == Some(second_side),
            Some(_) => false,
            None => {
                if index == 0 && !options.shifted && options.cover_alone {
                    false
                } else if index % 2 == usize::from(!options.shifted && options.cover_alone) {
                    // First page of a parity pair: pair only with
                    // an undeclared neighbour.
                    index + 1 < pages.len() && side_of(index + 1).is_none()
                } else {
                    false
                }
            }
        };
        if pair {
            groups.push(vec![index, index + 1]);
            index += 2;
        } else {
            groups.push(vec![index]);
            index += 1;
        }
    }
    let half = viewport_width / 2.0;
    groups
        .into_iter()
        .map(|group| {
            let alone = group.len() == 1;
            let placements = group
                .iter()
                .enumerate()
                .map(|(slot, &page_index)| {
                    let page = &pages[page_index];
                    let pw = page.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
                    let ph = page.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
                    let slot_w = if alone { viewport_width } else { half };
                    let scale = (slot_w / pw).min(viewport_height / ph);
                    let w = pw * scale;
                    let h = ph * scale;
                    // Slot 0 is the first page in reading order: on
                    // the right for rtl books, left for ltr.
                    let slot_x = if alone {
                        (viewport_width - w) / 2.0
                    } else if (slot == 0) == rtl {
                        // Right half, hugging the gutter.
                        half
                    } else {
                        half - w
                    };
                    FixedPagePlacement {
                        page_index,
                        x: slot_x,
                        y: (viewport_height - h) / 2.0,
                        width: w,
                        height: h,
                        scale,
                    }
                })
                .collect();
            FixedSpread { placements }
        })
        .collect()
}

/// How a fixed-layout book fills the viewport, as a reading app
/// can offer it per book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FixedViewMode {
    /// Whole page (or spread) fitted inside the viewport:
    /// [`fixed_layout_spreads_with_options`].
    Fit,
    /// One page at viewport width, scrolled vertically.
    Width,
    /// Every page at viewport width, stacked vertically and
    /// scrolled as one strip (vertical-reading comics).
    Scroll,
}

/// Placement of one fixed-layout page at viewport width
/// (the width/scroll display modes). `zoom` is the width
/// multiplier, clamped to 1..=4 as in the host's scroll
/// display; the page is centred horizontally, so a zoomed
/// page starts at a negative `x` for the host to pan.
/// `y` is 0; scroll stacking adds its own offsets.
pub fn fixed_layout_width_placement(
    book: &Book,
    page_index: usize,
    viewport_width: f32,
    zoom: f32,
) -> Option<FixedPagePlacement> {
    let page = book.fixed_layout_pages.get(page_index)?;
    if !viewport_width.is_finite() || viewport_width <= 0.0 {
        return None;
    }
    let zoom = if zoom.is_finite() {
        zoom.clamp(1.0, 4.0)
    } else {
        1.0
    };
    let pw = page.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
    let ph = page.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
    let width = viewport_width * zoom;
    let scale = width / pw;
    Some(FixedPagePlacement {
        page_index,
        x: (viewport_width - width) / 2.0,
        y: 0.0,
        width,
        height: ph * scale,
        scale,
    })
}

/// Every fixed-layout page stacked vertically at viewport
/// width, `y` accumulating down the strip, for the scroll
/// display mode. Hosts mount only the pages near the scroll
/// offset; see [`fixed_page_at_scroll_offset`].
pub fn fixed_layout_scroll_placements(
    book: &Book,
    viewport_width: f32,
    zoom: f32,
) -> Vec<FixedPagePlacement> {
    let mut y = 0.0f32;
    (0..book.fixed_layout_pages.len())
        .filter_map(|index| {
            let mut placement = fixed_layout_width_placement(book, index, viewport_width, zoom)?;
            placement.y = y;
            y += placement.height;
            Some(placement)
        })
        .collect()
}

/// The page a scroll offset counts as current: the page at
/// the viewport's centre line, except at the very top (first
/// page) and bottom (last page) of the strip.
pub fn fixed_page_at_scroll_offset(
    placements: &[FixedPagePlacement],
    scroll_top: f32,
    viewport_height: f32,
) -> Option<usize> {
    let first = placements.first()?;
    if !scroll_top.is_finite() || scroll_top <= 0.0 {
        return Some(first.page_index);
    }
    let last = placements.last()?;
    let total = last.y + last.height;
    if viewport_height.is_finite() && scroll_top + viewport_height >= total {
        return Some(last.page_index);
    }
    let centre = scroll_top + viewport_height.max(0.0) / 2.0;
    placements
        .iter()
        .find(|placement| centre < placement.y + placement.height)
        .map(|placement| placement.page_index)
        .or(Some(last.page_index))
}

/// Build the display list for one fixed-layout spread: the
/// same [`Page`] shape reflowable layout produces, with one
/// [`ImagePlacement`] per placed page image, so hosts render
/// fixed-layout and reflowable books through one path.
///
/// Placements come from [`fixed_layout_spreads`] (or are built
/// by hand); `viewport_width` / `viewport_height` are the size
/// that placement was computed for and become the page size.
/// Each page image's bytes are taken from `Book::images` under
/// its `href` and decoded through the same path reflow layout
/// uses — raster formats and SVG/SVGZ (AVIF is not decoded), under the same
/// security caps (dimension / allocation / SVG size limits are
/// not relaxed for page images). The placement keeps the
/// image `href`, the `alt` text when the page's chapter carries
/// the image as an `<img>`, and the decoded intrinsic size.
///
/// A page with no image (a text-only fixed-layout chapter, an
/// inline-SVG-only page), a page whose image bytes are missing
/// from `Book::images`, and a page whose image fails to decode
/// all contribute no item: that side of the spread is simply
/// empty, the other side still shows, and the call never
/// fails. Fixed-layout text is not typeset here — hosts that
/// need it route such pages elsewhere.
///
/// `Page::chapter_index` is the first placed page's chapter
/// (0 when no placed page is a chapter, e.g. CBZ); a spread
/// may span two chapters, unlike reflowable pages.
/// `char_start` / `char_end` are 0 and there are no links.
/// Decoding happens on every call, so hosts should cache the
/// returned page rather than rebuilding it per frame.
pub fn fixed_layout_spread_page(
    book: &Book,
    spread: &FixedSpread,
    viewport_width: f32,
    viewport_height: f32,
) -> Page {
    crate::epub::guarded(
        || Page::new(viewport_width, viewport_height),
        || {
            let mut items = Vec::with_capacity(spread.placements.len());
            // The same image can back both sides of a spread (or be
            // repeated by a hand-built placement list); decode once.
            let mut decoded: HashMap<&str, Option<ImageHandle>> = HashMap::new();
            for (order, placement) in spread.placements.iter().enumerate() {
                if !placement.x.is_finite()
                    || !placement.y.is_finite()
                    || !placement.width.is_finite()
                    || !placement.height.is_finite()
                    || placement.width <= 0.0
                    || placement.height <= 0.0
                {
                    continue;
                }
                let Some(page) = book.fixed_layout_pages.get(placement.page_index) else {
                    continue;
                };
                let Some(image) = &page.image else {
                    continue;
                };
                let decoded_image = decoded
                    .entry(image.href.as_str())
                    .or_insert_with(|| {
                        book.image(&image.href)
                            .and_then(|bytes| decode_image(&bytes, None))
                    })
                    .clone();
                let Some(decoded_image) = decoded_image else {
                    continue;
                };
                items.push(DisplayItem::Image(ImagePlacement {
                    x: placement.x,
                    y: placement.y,
                    w: placement.width,
                    h: placement.height,
                    intrinsic_width: decoded_image.width(),
                    intrinsic_height: decoded_image.height(),
                    image: decoded_image,
                    meta: Some(Box::new(ImageMeta {
                        href: Some(image.href.clone()),
                        alt: fixed_page_image_alt(book, page, &image.href),
                        crop: None,
                    })),
                    radius: 0.0,
                    effects: None,
                    z_index: order as i32,
                }));
            }
            let chapter_index = spread
                .placements
                .iter()
                .filter_map(|p| book.fixed_layout_pages.get(p.page_index))
                .find_map(|page| page.chapter_index)
                .unwrap_or(0);
            Page {
                width: sane_viewport(viewport_width),
                height: sane_viewport(viewport_height),
                items,
                links: Vec::new(),
                chapter_index,
                char_start: CharOffset(0),
                char_end: CharOffset(0),
                vertical: book.vertical,
                background: None,
            }
        },
    )
}

/// Every fixed-layout spread of the book as a display-list
/// [`Page`], in reading order: [`fixed_layout_spreads`] plus
/// [`fixed_layout_spread_page`] for each. Empty when the book
/// has no fixed-layout pages or the viewport is not positive.
/// See [`fixed_layout_spread_page`] for empty-page and
/// decode-failure behaviour.
///
/// Every returned page keeps its decoded images, so the total
/// size of the decoded pixels of the whole book is limited
/// (512 MiB). When the images of the book would need more, the
/// call fails with [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded)
/// instead of returning empty spreads for the rest of the book.
/// Large comics should be built one spread at a time with
/// [`fixed_layout_spreads`] and [`fixed_layout_spread_page`],
/// which keeps only the spreads the caller holds.
pub fn fixed_layout_spread_pages(
    book: &Book,
    viewport_width: f32,
    viewport_height: f32,
    cover_alone: bool,
) -> Result<Vec<Page>> {
    crate::epub::guard(|| {
        // 全ページの画像を持ち続けるので、復号した合計に上限を置く。
        // 超えたら、後ろの見開きを黙って空にせず、そこで打ち切って知らせる。
        let _budget = crate::layout::DecodeBudgetGuard::per_chapter();
        let _shared =
            crate::layout::SharedDecodeGuard::install(crate::layout::new_shared_decode_budget());
        let spreads = fixed_layout_spreads(book, viewport_width, viewport_height, cover_alone);
        let mut pages = Vec::with_capacity(spreads.len());
        for spread in &spreads {
            pages.push(fixed_layout_spread_page(
                book,
                spread,
                viewport_width,
                viewport_height,
            ));
            if crate::layout::decode_budget_refused() {
                return Err(Error::limit_exceeded(
                    "decoded image bytes of the fixed-layout pages",
                ));
            }
        }
        Ok(pages)
    })
}

/// One fixed-layout page alone in the viewport (single-page
/// mode), fitted preserving aspect ratio and centred, as a
/// display-list [`Page`]. `None` when `page_index` is out of
/// range or the viewport is not positive. A page with no
/// decodable image yields an empty page, not `None`; see
/// [`fixed_layout_spread_page`].
pub fn fixed_layout_single_page(
    book: &Book,
    page_index: usize,
    viewport_width: f32,
    viewport_height: f32,
) -> Option<Page> {
    crate::epub::guarded_default(|| {
        let page = book.fixed_layout_pages.get(page_index)?;
        if sane_viewport(viewport_width) <= 0.0 || sane_viewport(viewport_height) <= 0.0 {
            return None;
        }
        // Same declared-size fallbacks as `fixed_layout_spreads`.
        let pw = page.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
        let ph = page.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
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
        Some(fixed_layout_spread_page(
            book,
            &spread,
            viewport_width,
            viewport_height,
        ))
    })
}

fn sane_viewport(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// `alt` text of the page image when the page is also a
/// chapter carrying it as an `<img>`; empty otherwise (image
/// spine items, CBZ/PDF/KFX pages have no alt source).
fn fixed_page_image_alt(book: &Book, page: &FixedLayoutPage, href: &str) -> String {
    let Some(chapter) = page
        .chapter_index
        .and_then(|index| book.chapters.get(index))
    else {
        return String::new();
    };
    let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
    for block in &parsed.blocks {
        for inline in &block.inlines {
            if let Inline::Image { src, alt, .. } = inline {
                if src == href {
                    return alt.clone();
                }
            }
        }
    }
    String::new()
}

// ---------------------------------------------------------------- media overlay sync

/// Playback position inside a media overlay at a given time.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OverlayPosition {
    /// Chapter of the active clip.
    pub chapter_index: usize,
    /// Index of the active clip inside its overlay.
    pub clip_index: usize,
    /// Char offset of the active clip's text anchor.
    pub char_offset: Option<CharOffset>,
    /// Archive path of the audio resource.
    pub audio_href: String,
    /// Milliseconds into the active clip.
    pub clip_elapsed_ms: u64,
}

/// Where playback is at `time_ms` in the overlay attached to
/// `chapter_index`: the clip whose [begin, end) contains the
/// time (a clip without an explicit end runs to the next
/// clip's begin or the overlay duration). Times before the
/// first clip resolve to the first clip; times past the end
/// resolve to the last clip. `None` when the chapter has no
/// overlay or the overlay has no clips.
pub fn overlay_position_at(
    book: &Book,
    chapter_index: usize,
    time_ms: u64,
) -> Option<OverlayPosition> {
    let overlay = book
        .media_overlays
        .iter()
        .find(|o| o.chapter_index == Some(chapter_index))?;
    if overlay.clips.is_empty() {
        return None;
    }
    let mut chosen = overlay.clips.len() - 1;
    for (i, clip) in overlay.clips.iter().enumerate() {
        let end = clip
            .clip_end_ms
            .or_else(|| overlay.clips.get(i + 1).map(|c| c.clip_begin_ms))
            .or(overlay.duration_ms)
            .unwrap_or(u64::MAX);
        if time_ms < clip.clip_begin_ms {
            chosen = i;
            break;
        }
        if time_ms < end {
            chosen = i;
            break;
        }
    }
    let clip = &overlay.clips[chosen];
    Some(OverlayPosition {
        chapter_index,
        clip_index: chosen,
        char_offset: clip.char_offset,
        audio_href: clip.audio_href.clone(),
        clip_elapsed_ms: time_ms.saturating_sub(clip.clip_begin_ms),
    })
}

/// Inverse lookup for tap-to-play: the overlay time at which
/// the text at (`chapter_index`, `char_offset`) starts being
/// spoken. The last clip anchored at or before the offset
/// wins; `None` when no clip covers it.
pub fn overlay_time_for_offset(
    book: &Book,
    chapter_index: usize,
    char_offset: CharOffset,
) -> Option<u64> {
    let overlay = book
        .media_overlays
        .iter()
        .find(|o| o.chapter_index == Some(chapter_index))?;
    let mut best: Option<u64> = None;
    for clip in &overlay.clips {
        if let Some(offset) = clip.char_offset {
            if offset <= char_offset {
                best = Some(clip.clip_begin_ms);
            }
        }
    }
    best
}

/// Total overlay duration across the book, milliseconds
/// (sum of declared `media:duration`, falling back to the
/// last clip end per overlay).
pub fn overlay_total_duration_ms(book: &Book) -> u64 {
    book.media_overlays
        .iter()
        .map(|o| {
            o.duration_ms.unwrap_or_else(|| {
                o.clips
                    .iter()
                    .filter_map(|c| c.clip_end_ms)
                    .max()
                    .unwrap_or(0)
            })
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::{
        Chapter, FixedLayoutImage, MediaOverlay, OverlayClip, PageSpreadSide, TocEntry,
    };

    fn chapter(href: &str, body: &str) -> Chapter {
        Chapter {
            href: href.to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            spine_index: 0,
            idref: None,
            semantic_types: Vec::new(),
        }
    }

    fn sample_book() -> Book {
        let mut book = Book {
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
                    char_offset: Some(CharOffset(0)),
                    level: 0,
                    ..Default::default()
                },
                TocEntry {
                    label: "二章".into(),
                    chapter_index: Some(1),
                    char_offset: Some(CharOffset(0)),
                    level: 0,
                    ..Default::default()
                },
            ],
            ..Book::default()
        };
        book.media_overlays.push(MediaOverlay {
            chapter_index: Some(0),
            smil_href: "o.smil".into(),
            duration_ms: Some(10_000),
            clips: vec![
                OverlayClip {
                    fragment: Some("a".into()),
                    char_offset: Some(CharOffset(0)),
                    audio_href: "a.mp3".into(),
                    clip_begin_ms: 0,
                    clip_end_ms: Some(4_000),
                },
                OverlayClip {
                    fragment: None,
                    char_offset: Some(CharOffset(10)),
                    audio_href: "a.mp3".into(),
                    clip_begin_ms: 4_000,
                    clip_end_ms: None,
                },
            ],
        });
        book
    }

    #[test]
    fn toc_position_and_path() {
        let book = sample_book();
        assert_eq!(toc_entry_index_at(&book, 0, CharOffset(0)), Some(0));
        assert_eq!(toc_entry_index_at(&book, 1, CharOffset(5)), Some(1));
        assert_eq!(toc_entry_at(&book, 2, CharOffset(0)).unwrap().label, "二章");
        assert_eq!(toc_path_at(&book, 1, CharOffset(0)).len(), 1);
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
        assert_eq!(links[0].target_chapter, Some(1));
        assert_eq!(external_links(&book).len(), 1);
        let images = book_images(&book);
        assert_eq!(images[0].alt, "挿絵");
        assert!(is_image_only_chapter(&book, 2));
        assert!(!is_image_only_chapter(&book, 0));
        assert_eq!(image_only_chapters(&book), vec![2]);
    }

    #[test]
    fn overlay_sync_both_ways() {
        let book = sample_book();
        let pos = overlay_position_at(&book, 0, 5_000).unwrap();
        assert_eq!(pos.clip_index, 1);
        assert_eq!(pos.clip_elapsed_ms, 1_000);
        assert_eq!(overlay_position_at(&book, 0, 0).unwrap().clip_index, 0);
        assert_eq!(
            overlay_time_for_offset(&book, 0, CharOffset(12)),
            Some(4_000)
        );
        assert_eq!(overlay_total_duration_ms(&book), 10_000);
        assert!(overlay_position_at(&book, 1, 0).is_none());
    }

    fn png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
        let mut bytes = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        bytes
    }

    fn fixed_page(
        spine_index: usize,
        chapter_index: Option<usize>,
        image: Option<(&str, u32, u32)>,
    ) -> FixedLayoutPage {
        FixedLayoutPage {
            spine_index,
            chapter_index,
            href: format!("p{spine_index}.xhtml"),
            idref: None,
            linear: true,
            width: Some(100),
            height: Some(140),
            image: image.map(|(href, width, height)| FixedLayoutImage {
                href: href.to_string(),
                media_type: String::new(),
                width: Some(width),
                height: Some(height),
            }),
            page_spread: None,
        }
    }

    /// Right-to-left fixed-layout book: a chapter page whose
    /// PNG is smaller than its declared page size, an SVG page,
    /// and a text-only page with no image. All artwork is
    /// generated here; nothing third-party is bundled.
    fn fixed_book() -> Book {
        let mut book = Book {
            title: "固定".to_string(),
            chapters: vec![chapter(
                "p0.xhtml",
                "<p><img src=\"img/p0.png\" alt=\"1ページ目\"/></p>",
            )],
            vertical: true,
            page_progression: PageProgressionDirection::Rtl,
            fixed_layout: true,
            fixed_layout_pages: vec![
                fixed_page(0, Some(0), Some(("img/p0.png", 100, 140))),
                fixed_page(1, None, Some(("img/p1.svg", 100, 140))),
                fixed_page(2, None, None),
            ],
            ..Book::default()
        };
        book.insert_image(
            "img/p0.png".to_string(),
            png_bytes(50, 70, [200, 40, 40, 255]),
        );
        book.insert_image(
            "img/p1.svg".to_string(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="140"><rect width="100" height="140" fill="blue"/></svg>"#
                .to_vec(),
        );
        book
    }

    #[test]
    fn fixed_spread_page_places_decoded_images() {
        let book = fixed_book();
        let spreads = fixed_layout_spreads(&book, 800.0, 600.0, false);
        assert_eq!(spreads.len(), 2);
        let page = fixed_layout_spread_page(&book, &spreads[0], 800.0, 600.0);
        assert_eq!((page.width, page.height), (800.0, 600.0));
        assert_eq!(page.chapter_index, 0);
        assert_eq!(
            (page.char_start, page.char_end),
            (CharOffset(0), CharOffset(0))
        );
        assert!(page.links.is_empty());
        let images: Vec<&ImagePlacement> = page.images().collect();
        assert_eq!(images.len(), 2);
        // Right-to-left: first page on the right half, second
        // hugging the gutter on the left; geometry is exactly
        // the placement `fixed_layout_spreads` computed.
        for (image, placement) in images.iter().zip(&spreads[0].placements) {
            assert_eq!(
                (image.x, image.y, image.w, image.h),
                (placement.x, placement.y, placement.width, placement.height)
            );
        }
        assert!(images[0].x >= 400.0);
        assert!(images[1].x + images[1].w <= 400.0);
        // href / alt / intrinsic size survive; intrinsic is the
        // decoded size (50x70), not the declared page size.
        assert_eq!(images[0].href(), Some("img/p0.png"));
        assert_eq!(images[0].alt(), "1ページ目");
        assert_eq!(
            (images[0].intrinsic_width, images[0].intrinsic_height),
            (50, 70)
        );
        assert_eq!(
            images[0].image.decode().unwrap().rgba[..4],
            [200, 40, 40, 255]
        );
        // SVG page images rasterise through the same path.
        assert_eq!(images[1].href(), Some("img/p1.svg"));
        assert_eq!(images[1].alt(), "");
        assert_eq!(
            (images[1].intrinsic_width, images[1].intrinsic_height),
            (100, 140)
        );
        // The text-only third page is an empty page, not an error.
        let last = fixed_layout_spread_page(&book, &spreads[1], 800.0, 600.0);
        assert!(last.items.is_empty());
        assert_eq!((last.width, last.height), (800.0, 600.0));
    }

    #[test]
    fn fixed_spread_pages_and_single_page() {
        let book = fixed_book();
        // Cover alone: [0], [1, 2]; the second spread keeps the
        // SVG and leaves the imageless side empty.
        let pages = fixed_layout_spread_pages(&book, 800.0, 600.0, true).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].images().count(), 1);
        assert_eq!(pages[1].images().count(), 1);
        assert!(fixed_layout_spread_pages(&book, 0.0, 600.0, true)
            .unwrap()
            .is_empty());
        assert!(
            fixed_layout_spread_pages(&sample_book(), 800.0, 600.0, true)
                .unwrap()
                .is_empty()
        );

        let single = fixed_layout_single_page(&book, 1, 800.0, 600.0).unwrap();
        let image = single.images().next().unwrap();
        // 100x140 fitted into 800x600 and centred.
        assert!((image.h - 600.0).abs() < 0.01);
        assert!((image.x - (800.0 - image.w) / 2.0).abs() < 0.01);
        assert_eq!(image.y, 0.0);
        // Imageless page: empty page, still `Some`.
        let empty = fixed_layout_single_page(&book, 2, 800.0, 600.0).unwrap();
        assert!(empty.items.is_empty());
        assert!(fixed_layout_single_page(&book, 3, 800.0, 600.0).is_none());
        assert!(fixed_layout_single_page(&book, 0, f32::NAN, 600.0).is_none());
    }

    #[test]
    fn fixed_page_decode_failure_empties_only_that_side() {
        let mut book = fixed_book();
        // Corrupt bytes and a missing archive entry: neither
        // fails the spread nor hides the healthy side.
        book.insert_image("img/p0.png".to_string(), b"not a png".to_vec());
        book.fixed_layout_pages[2].image = Some(FixedLayoutImage {
            href: "img/missing.png".to_string(),
            media_type: String::new(),
            width: None,
            height: None,
        });
        let pages = fixed_layout_spread_pages(&book, 800.0, 600.0, false).unwrap();
        assert_eq!(pages.len(), 2);
        let hrefs: Vec<Option<&str>> = pages[0].images().map(|i| i.href()).collect();
        assert_eq!(hrefs, vec![Some("img/p1.svg")]);
        assert!(pages[1].items.is_empty());

        // A centre page stands alone and still renders.
        book.fixed_layout_pages[1].page_spread = Some(PageSpreadSide::Center);
        let pages = fixed_layout_spread_pages(&book, 800.0, 600.0, false).unwrap();
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[1].images().count(), 1);
    }

    #[test]
    fn fixed_spread_pages_fail_when_the_decoded_images_reach_the_limit() {
        use crate::layout::TEST_DECODE_LIMITS;
        // 4 ページ（見開き 2 つ）。画素は、1 つ目の見開きが PNG の 14,000 バイトと
        // SVG の 56,000 バイト、2 つ目が PNG の 14,000 バイト（2 ページ目は画像なし）。
        let mut book = fixed_book();
        book.fixed_layout_pages
            .push(fixed_page(3, None, Some(("img/p3.png", 100, 140))));
        book.insert_image(
            "img/p3.png".to_string(),
            png_bytes(50, 70, [40, 40, 200, 255]),
        );
        // 1 つ目の見開き（70,000 バイト）が収まり、2 つ目の見開きで尽きる残り:
        // 黙って空の見開きを返さず、`LimitExceeded` の `Err` にする。
        TEST_DECODE_LIMITS.with(|c| c.set(Some((75_000, 1_000_000))));
        let tight = fixed_layout_spread_pages(&book, 800.0, 600.0, false);
        // 十分な残りなら、全部が描かれる。
        TEST_DECODE_LIMITS.with(|c| c.set(Some((1_000_000, 1_000_000))));
        let roomy = fixed_layout_spread_pages(&book, 800.0, 600.0, false);
        // 壊れた画像は上限のせいではないので、`Err` にならず、その側が空になる。
        TEST_DECODE_LIMITS.with(|c| c.set(Some((75_000, 1_000_000))));
        book.insert_image("img/p3.png".to_string(), b"not a png".to_vec());
        let broken = fixed_layout_spread_pages(&book, 800.0, 600.0, false);
        TEST_DECODE_LIMITS.with(|c| c.set(None));
        assert_eq!(
            tight.expect_err("limit").kind(),
            crate::ErrorKind::LimitExceeded
        );
        let roomy = roomy.unwrap();
        assert_eq!(roomy.len(), 2);
        assert_eq!(roomy[0].images().count(), 2);
        assert_eq!(roomy[1].images().count(), 1);
        let broken = broken.unwrap();
        assert_eq!(broken.len(), 2);
        assert_eq!(broken[1].images().count(), 0);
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

    #[test]
    fn fixed_spread_shift_direction_and_declared_sides() {
        let mut book = fixed_book();
        // Five undeclared pages, right-to-left.
        book.fixed_layout_pages = (0..5).map(|i| fixed_page(i, None, None)).collect();
        let groups = |book: &Book, options: &FixedSpreadOptions| -> Vec<Vec<usize>> {
            fixed_layout_spreads_with_options(book, 800.0, 600.0, options)
                .iter()
                .map(|spread| {
                    spread
                        .placements
                        .iter()
                        .map(|placement| placement.page_index)
                        .collect()
                })
                .collect()
        };
        assert!(can_shift_fixed_spread(&book));
        assert_eq!(
            groups(&book, &FixedSpreadOptions::default()),
            vec![vec![0], vec![1, 2], vec![3, 4]]
        );
        assert_eq!(
            groups(
                &book,
                &FixedSpreadOptions {
                    shifted: true,
                    ..FixedSpreadOptions::default()
                }
            ),
            vec![vec![0, 1], vec![2, 3], vec![4]]
        );
        // Direction override puts the first page of a pair left.
        let ltr = fixed_layout_spreads_with_options(
            &book,
            800.0,
            600.0,
            &FixedSpreadOptions {
                direction: Some(SpreadDirection::LeftToRight),
                ..FixedSpreadOptions::default()
            },
        );
        let first_of_pair = &ltr[1].placements[0];
        assert_eq!(first_of_pair.page_index, 1);
        assert!(first_of_pair.x < 400.0);
        // Declared sides win over parity and block shifting.
        book.fixed_layout_pages[0].page_spread = Some(PageSpreadSide::Right);
        book.fixed_layout_pages[1].page_spread = Some(PageSpreadSide::Left);
        book.fixed_layout_pages[2].page_spread = Some(PageSpreadSide::Center);
        assert!(!can_shift_fixed_spread(&book));
        assert_eq!(
            groups(&book, &FixedSpreadOptions::default()),
            vec![vec![0, 1], vec![2], vec![3, 4]]
        );
        // Reversed direction flips declared sides: the pair
        // still forms, first page now on the left.
        let reversed = fixed_layout_spreads_with_options(
            &book,
            800.0,
            600.0,
            &FixedSpreadOptions {
                direction: Some(SpreadDirection::LeftToRight),
                ..FixedSpreadOptions::default()
            },
        );
        assert_eq!(reversed[0].placements.len(), 2);
        assert!(reversed[0].placements[0].x < 400.0);
    }

    #[test]
    fn fixed_view_modes_and_spread_choice() {
        let mut book = fixed_book();
        book.chapters.clear();
        book.fixed_layout_pages = (0..3).map(|i| fixed_page(i, None, None)).collect();
        assert!(can_choose_fixed_view(&book));
        // 100x140 pages at viewport width 800: height 1120.
        let placement = fixed_layout_width_placement(&book, 1, 800.0, 1.0).unwrap();
        assert_eq!((placement.width, placement.height), (800.0, 1120.0));
        // Zoom clamps to 4 and centres (negative x to pan).
        let zoomed = fixed_layout_width_placement(&book, 1, 800.0, 9.0).unwrap();
        assert_eq!(zoomed.width, 3200.0);
        assert_eq!(zoomed.x, -1200.0);
        assert!(fixed_layout_width_placement(&book, 9, 800.0, 1.0).is_none());
        let strip = fixed_layout_scroll_placements(&book, 800.0, 1.0);
        assert_eq!(strip[2].y, 2240.0);
        assert_eq!(fixed_page_at_scroll_offset(&strip, 0.0, 600.0), Some(0));
        // Centre line inside page 1.
        assert_eq!(fixed_page_at_scroll_offset(&strip, 900.0, 600.0), Some(1));
        // Bottom of the strip counts as the last page.
        assert_eq!(fixed_page_at_scroll_offset(&strip, 2760.0, 600.0), Some(2));
        // rendition:spread thresholds.
        let defaults = SpreadThresholds::default();
        assert_eq!(defaults, SpreadThresholds::new(600.0, 900.0, 600.0));
        book.rendition.spread = Some("none".to_string());
        assert!(!should_show_spread(&book, true, 2000.0, true, &defaults));
        book.rendition.spread = Some("both".to_string());
        assert!(should_show_spread(&book, true, 601.0, false, &defaults));
        assert!(!should_show_spread(&book, true, 600.0, false, &defaults));
        assert!(!should_show_spread(&book, false, 2000.0, true, &defaults));
        book.rendition.spread = Some("landscape".to_string());
        assert!(should_show_spread(&book, true, 901.0, true, &defaults));
        assert!(!should_show_spread(&book, true, 901.0, false, &defaults));
        book.rendition.spread = Some("portrait".to_string());
        assert!(should_show_spread(&book, true, 601.0, false, &defaults));
        assert!(!should_show_spread(&book, true, 601.0, true, &defaults));
        book.rendition.spread = None;
        assert!(!should_show_spread(&book, true, 800.0, true, &defaults));
        // The widths come from the thresholds that are passed in.
        let narrow = SpreadThresholds::new(300.0, 500.0, 400.0);
        assert!(should_show_spread(&book, true, 501.0, true, &narrow));
        book.rendition.spread = Some("both".to_string());
        assert!(should_show_spread(&book, true, 301.0, false, &narrow));
        book.rendition.spread = Some("portrait".to_string());
        assert!(should_show_spread(&book, true, 401.0, false, &narrow));
        assert!(!should_show_spread(&book, true, 400.0, false, &narrow));
    }
}
