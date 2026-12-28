//! Fixed-layout books: spread placement, view modes, scroll placement and
//! the display lists of placed page images.
//!
//! [`fixed_layout_spread_page`] and friends decode the placed page images
//! into a display list, so fixed-layout books reach the renderer through the
//! same [`Page`] shape as reflowable ones.

use std::collections::{HashMap, HashSet};

use crate::anchor_table::AnchorTable;
use crate::book::ReadNotes;
use crate::book::{Book, FixedLayoutPage, PageProgressionDirection, PageSpreadSide};
use crate::contents::effective_page_progression;
#[cfg(feature = "epub")]
use crate::css::{ComputedStyle, ObjectFit, ResolveContext, StyleSheet};
use crate::display::{
    DisplayItem, ImageHandle, ImageMeta, ImagePlacement, ImageRendering, LinkArea, LinkTarget,
    Page, Rect,
};
use crate::error::Result;
use crate::html::{parse_chapter_to_report, Inline};
use crate::layout::image_handle;
use crate::location::CharOffset;
use crate::reading::PagePlacement;
use crate::session::{image_warnings, resource_warning};
use crate::LayoutWarning;

// ---------------------------------------------------------------- fixed layout spreads

/// A spread of fixed-layout pages fitted into a viewport.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FixedSpread {
    /// The pages of the spread.
    pub placements: Vec<PagePlacement>,
}

/// Options for [`fixed_layout_spreads_with_options`]: the
/// per-book choices a reading app can offer for comics and
/// fixed-layout books (spread shifted by one page, page-turn
/// direction reversed against the book's declaration).
#[derive(Debug, Clone, PartialEq)]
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
    pub direction: Option<PageProgressionDirection>,
}

impl FixedSpreadOptions {
    /// These options with [`direction`](FixedSpreadOptions::direction) set.
    #[must_use]
    pub fn with_direction(mut self, value: impl Into<Option<PageProgressionDirection>>) -> Self {
        self.direction = value.into();
        self
    }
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
///
/// Not a `Result`: it only reads the page list and declarations of the book,
/// never a chapter or an image.
pub fn can_shift_fixed_spread(book: &Book) -> bool {
    book.fixed_pages().len() >= 2
        && book
            .fixed_pages()
            .iter()
            .all(|page| page.page_spread.is_none())
}

/// Whether the fixed-layout display modes (fit / width /
/// vertical scroll) may be offered for this book: every
/// chapter is a fixed-layout page, so the display does not
/// change shape mid-book. Comics (no text chapters) qualify.
///
/// Not a `Result`: it only reads the page list and declarations of the book,
/// never a chapter or an image.
pub fn can_choose_fixed_view(book: &Book) -> bool {
    if book.fixed_pages().is_empty() {
        return false;
    }
    book.chapters().all(|chapter| {
        book.fixed_pages()
            .iter()
            .any(|page| page.chapter_index == Some(chapter.index()))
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
///
/// Not a `Result`: it only reads the page list and declarations of the book,
/// never a chapter or an image.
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
    match book.rendition().spread.as_deref() {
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
///
/// Not a `Result`: it only computes rectangles from the sizes the book
/// declares; no chapter or image is read.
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
///
/// Not a `Result`: it only computes rectangles from the sizes the book
/// declares; no chapter or image is read.
pub fn fixed_layout_spreads_with_options(
    book: &Book,
    viewport_width: f32,
    viewport_height: f32,
    options: &FixedSpreadOptions,
) -> Vec<FixedSpread> {
    let pages = book.fixed_pages();
    if pages.is_empty()
        || !viewport_width.is_finite()
        || !viewport_height.is_finite()
        || viewport_width <= 0.0
        || viewport_height <= 0.0
    {
        return Vec::new();
    }
    let book_direction = effective_page_progression(book, None);
    let direction = options.direction.unwrap_or(book_direction);
    let rtl = direction.is_rtl();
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
                    PagePlacement {
                        page_index,
                        rect: Rect::new(slot_x, (viewport_height - h) / 2.0, w, h),
                        side: if alone {
                            PageSpreadSide::Center
                        } else if (slot == 0) == rtl {
                            PageSpreadSide::Right
                        } else {
                            PageSpreadSide::Left
                        },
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
///
/// Not a `Result`: it only computes rectangles from the sizes the book
/// declares; no chapter or image is read.
pub fn fixed_layout_width_placement(
    book: &Book,
    page_index: usize,
    viewport_width: f32,
    zoom: f32,
) -> Option<PagePlacement> {
    let page = book.fixed_pages().get(page_index)?;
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
    Some(PagePlacement {
        page_index,
        rect: Rect::new((viewport_width - width) / 2.0, 0.0, width, ph * scale),
        side: PageSpreadSide::Center,
        scale,
    })
}

/// Every fixed-layout page stacked vertically at viewport
/// width, `y` accumulating down the strip, for the scroll
/// display mode. Hosts mount only the pages near the scroll
/// offset; see [`fixed_page_at_scroll_offset`].
///
/// Not a `Result`: it only computes rectangles from the sizes the book
/// declares; no chapter or image is read.
pub fn fixed_layout_scroll_placements(
    book: &Book,
    viewport_width: f32,
    zoom: f32,
) -> Vec<PagePlacement> {
    let mut y = 0.0f32;
    (0..book.fixed_pages().len())
        .filter_map(|index| {
            let mut placement = fixed_layout_width_placement(book, index, viewport_width, zoom)?;
            placement.rect.y = y;
            y += placement.rect.height;
            Some(placement)
        })
        .collect()
}

/// The page a scroll offset counts as current: the page at
/// the viewport's centre line, except at the very top (first
/// page) and bottom (last page) of the strip.
pub fn fixed_page_at_scroll_offset(
    placements: &[PagePlacement],
    scroll_top: f32,
    viewport_height: f32,
) -> Option<usize> {
    let first = placements.first()?;
    if !scroll_top.is_finite() || scroll_top <= 0.0 {
        return Some(first.page_index);
    }
    let last = placements.last()?;
    let total = last.rect.y + last.rect.height;
    if viewport_height.is_finite() && scroll_top + viewport_height >= total {
        return Some(last.page_index);
    }
    let centre = scroll_top + viewport_height.max(0.0) / 2.0;
    placements
        .iter()
        .find(|placement| centre < placement.rect.y + placement.rect.height)
        .map(|placement| placement.page_index)
        .or(Some(last.page_index))
}

/// 固定レイアウトのページを作るときに読めなかった物。読み直せば読める失敗はエラーに、
/// ほかは知らせにする。
pub(crate) fn sheet_warnings(chapter_index: usize, reads: ReadNotes) -> Result<Vec<LayoutWarning>> {
    if let Some(error) = reads.retry {
        return Err(error);
    }
    let mut warnings = Vec::new();
    if reads.broken {
        warnings.push(resource_warning(chapter_index));
    }
    warnings.extend(image_warnings(chapter_index, &reads.unreadable_images));
    Ok(warnings)
}

/// A page of placed page images built without fonts, and what could not be
/// drawn on it.
///
/// This is not a [`PageLayout`](crate::PageLayout): no font is used, so there
/// is no layout environment key to report.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FixedPageLayout {
    /// The page.
    pub page: Page,
    /// What could not be drawn, of the same kinds as
    /// [`BookSession::fixed_layout_spread_page_typeset`](crate::BookSession::fixed_layout_spread_page_typeset)
    /// reports. Empty when the page is whole.
    pub warnings: Vec<LayoutWarning>,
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
/// empty and the other side still shows. What is broken is
/// listed in [`FixedPageLayout::warnings`]. Fixed-layout text is
/// not typeset here — hosts that need it route such pages
/// elsewhere.
///
/// The chapter of the page's [`range`](Page::range) is the first placed
/// page's chapter (0 when no placed page is a chapter, e.g. CBZ); a spread
/// may span two chapters, unlike reflowable pages.
/// The range holds no text (0 to 0).
///
/// [`links`](Page::links) holds the links of the pictures: an `<a>`
/// around the image (or around the `<svg>` that shows it), and each
/// SVG `<a>` inside that `<svg>` or inside an SVG page image, as the
/// rectangle around its shapes. Text inside a link does not extend
/// the rectangle.
///
/// A link to a `#fragment` of a chapter needs that chapter's text to
/// find the place, so each call parses every chapter its links name.
/// An app that shows pages repeatedly should use
/// [`BookSession::fixed_layout_spread_page_typeset`](crate::BookSession::fixed_layout_spread_page_typeset),
/// which keeps what it has parsed for the life of the session.
/// Decoding happens on every call, so hosts should cache the
/// returned page rather than rebuilding it per frame.
///
/// # Errors
///
/// When reading a page image or a chapter fails in a way that
/// may succeed if tried again ([`ErrorKind::Io`](crate::ErrorKind::Io)).
/// Nothing is remembered from such a call.
pub fn fixed_layout_spread_page(
    book: &Book,
    spread: &FixedSpread,
    viewport_width: f32,
    viewport_height: f32,
) -> Result<FixedPageLayout> {
    crate::book::guard(|| {
        // セッションが無いので、リンクの行き先の章の表は、この呼び出しの間だけ持つ。
        let table = AnchorTable::default();
        let size = (viewport_width, viewport_height);
        bare_spread_page(book, spread, size, &mut LinkIds::new(&table))
    })
}

/// [`fixed_layout_spread_page`] の本体。`ids` は、呼び出し 1 回の間の章の `id` の控え。
fn bare_spread_page(
    book: &Book,
    spread: &FixedSpread,
    (width, height): (f32, f32),
    ids: &mut LinkIds<'_>,
) -> Result<FixedPageLayout> {
    crate::book::guard(|| {
        let scheme = crate::ColorScheme::Light;
        let (page, reads) = spread_page(book, spread, (width, height), false, scheme, ids)?;
        let warnings = sheet_warnings(page.chapter_index, reads)?;
        Ok(FixedPageLayout { page, warnings })
    })
}

/// [`fixed_layout_spread_page`] と、そのとき読めなかった物の控え。
pub(crate) fn spread_page(
    book: &Book,
    spread: &FixedSpread,
    (viewport_width, viewport_height): (f32, f32),
    typeset_text: bool,
    scheme: crate::ColorScheme,
    ids: &mut LinkIds<'_>,
) -> Result<(Page, ReadNotes)> {
    crate::book::guard(|| {
        let mut reads = ReadNotes::default();
        let mut items = Vec::with_capacity(spread.placements.len());
        // The same image can back both sides of a spread (or be
        // repeated by a hand-built placement list); decode once.
        let mut decoded: HashMap<&str, Option<ImageHandle>> = HashMap::new();
        // 置くページの章が違えば、画像にもそのページの章を付ける。
        let mut chapters = spread
            .placements
            .iter()
            .filter(|p| p.rect.width > 0.0 && p.rect.height > 0.0)
            .filter_map(|p| book.fixed_pages().get(p.page_index)?.chapter_index);
        let first = chapters.next();
        let mut links = Vec::new();
        let mixed = chapters.any(|chapter| Some(chapter) != first);
        for (order, placement) in spread.placements.iter().enumerate() {
            if !placement.rect.x.is_finite()
                || !placement.rect.y.is_finite()
                || !placement.rect.width.is_finite()
                || !placement.rect.height.is_finite()
                || placement.rect.width <= 0.0
                || placement.rect.height <= 0.0
            {
                continue;
            }
            let Some(page) = book.fixed_pages().get(placement.page_index) else {
                continue;
            };
            let Some(image) = &page.image else {
                continue;
            };
            // 組むページの画像は、本文の中の位置に置くので、ここでは置かない。
            if typeset_text && page.is_typeset() {
                continue;
            }
            let decoded_image = decoded
                .entry(image.href.as_str())
                .or_insert_with(|| {
                    let read = book.image_bytes(&image.href);
                    if matches!(read, Ok(None)) {
                        reads.unreadable_image(&image.href);
                    }
                    let bytes = reads.take(read)?;
                    let handle = image_handle(bytes, Some(&image.href), true, None);
                    reads.image(&handle, &image.href);
                    handle.ok()
                })
                .clone();
            let Some(decoded_image) = decoded_image else {
                continue;
            };
            let whole = Rect {
                x: placement.rect.x,
                y: placement.rect.y,
                width: placement.rect.width,
                height: placement.rect.height,
            };
            let rect = contain(whole, decoded_image.width(), decoded_image.height());
            // 引き伸ばしと `image-rendering` の判定は、画像のスタイルを分け合う。
            let style = std::cell::OnceCell::new();
            // 本が `preserveAspectRatio="none"` で引き伸ばすと決めているページは、そのまま。
            let rect = if rect != whole
                && remembered(
                    &page.stretched.stretched[scheme as usize],
                    &mut reads,
                    || stretches_image(book, page, scheme, &style),
                ) {
                whole
            } else {
                rect
            };
            let rendering = remembered(
                &page.stretched.rendering[scheme as usize],
                &mut reads,
                || image_rendering_of(book, page, scheme, &style),
            );
            let size = (decoded_image.width(), decoded_image.height());
            let picture = page_picture(book, page, &image.href, size, &mut reads);
            for link in picture.links {
                let [left, top, right, bottom] = link.area;
                let (x, y) = (rect.x + left * rect.width, rect.y + top * rect.height);
                let (right, bottom) = (rect.x + right * rect.width, rect.y + bottom * rect.height);
                links.push(LinkArea {
                    rect: Rect::new(x, y, right - x, bottom - y),
                    target: ids.target(book, link.href, &mut reads),
                    glyphs: 0..0,
                    z_index: order as i32,
                });
            }
            items.push(DisplayItem::Image(ImagePlacement {
                rect,
                intrinsic_width: decoded_image.width(),
                intrinsic_height: decoded_image.height(),
                image: decoded_image,
                meta: Some(Box::new(ImageMeta {
                    href: Some(image.href.clone()),
                    alt: picture.alt,
                    crop: None,
                    link: None,
                    rendering,
                    chapter: page.chapter_index.filter(|_| mixed),
                })),
                corner_radius: 0.0,
                effects: None,
                z_index: order as i32,
            }));
        }
        let chapter_index = spread
            .placements
            .iter()
            .filter_map(|p| book.fixed_pages().get(p.page_index))
            .find_map(|page| page.chapter_index)
            .unwrap_or(0);
        let (width, height) = (
            sane_viewport(viewport_width),
            sane_viewport(viewport_height),
        );
        let page = Page {
            width,
            height,
            content: crate::Rect::new(0.0, 0.0, width, height),
            items,
            links,
            lines: Vec::new(),
            ligatures: None,
            spread_pages: Vec::new(),
            chapter_index,
            char_start: CharOffset::new(0),
            char_end: CharOffset::new(0),
            moved: Box::default(),
            resume: None,
            vertical: book.is_vertical(),
            lines_reversed: false,
            inline_reversed: false,
            background: None,
            lease: None,
            user_fonts: None,
            flow_used: 0.0,
        };
        Ok((page, reads))
    })
}

/// 画像の縦横比を保って `whole` に収め、中央に置く（CSS の `contain` と SVG の `meet`）。
/// 比が同じ（差が半画素以内の）ときは `whole` のまま返す。
fn contain(whole: Rect, width: u32, height: u32) -> Rect {
    if width == 0 || height == 0 {
        return whole;
    }
    let scale = (whole.width / width as f32).min(whole.height / height as f32);
    let (w, h) = (width as f32 * scale, height as f32 * scale);
    if (whole.width - w).abs() <= 0.5 && (whole.height - h).abs() <= 0.5 {
        return whole;
    }
    Rect {
        x: whole.x + (whole.width - w) / 2.0,
        y: whole.y + (whole.height - h) / 2.0,
        width: w,
        height: h,
    }
}

/// ページに覚えた答えがあればそれ、無ければ作って覚える。作れなかった回は覚えず、`reads` に
/// 控えて既定の値にする。
fn remembered<T: Copy + Default>(
    memo: &std::sync::OnceLock<T>,
    reads: &mut ReadNotes,
    make: impl FnOnce() -> Result<T>,
) -> T {
    if let Some(&value) = memo.get() {
        return value;
    }
    let made = make();
    if let Ok(value) = made {
        // 別のスレッドが先に覚えていても、同じ答え。
        let _ = memo.set(value);
    }
    reads.take(made)
}

/// ページの文書が、画像を縦横比を保たずに引き伸ばすと決めているか。SVG の画像は、その `svg` か
/// `image` の `preserveAspectRatio="none"`、`img` は、幅と高さの両方の指定（属性か CSS）があって
/// `object-fit` が `fill` のとき（CSS の初期値）。比が違うページだけで呼ぶので、ふつうの漫画は
/// 文書もシートも解かない。
#[cfg(feature = "epub")]
fn stretches_image(
    book: &Book,
    page: &FixedLayoutPage,
    scheme: crate::ColorScheme,
    style: &std::cell::OnceCell<Option<ComputedStyle>>,
) -> Result<bool> {
    #[cfg(test)]
    STRETCH_CHECKS.with(|n| n.set(n.get() + 1));
    let Some(chapter) = page.chapter_index.and_then(|i| book.chapter(i)) else {
        return Ok(false);
    };
    let xhtml = chapter.xhtml_str()?;
    Ok(match crate::epub::page_image_element(xhtml) {
        None => false,
        Some(crate::epub::PageImageElement::Svg { stretched }) => stretched,
        Some(crate::epub::PageImageElement::Img { width, height }) => {
            let css = chapter.css()?;
            let css: Option<&str> = css.map(|css| -> &str { css });
            let css = css.unwrap_or(book.book_css());
            let style = style.get_or_init(|| image_style(css, xhtml, chapter.href(), page, scheme));
            let width = width || style.as_ref().is_some_and(|s| s.width.is_some());
            let height = height || style.as_ref().is_some_and(|s| s.height.is_some());
            let fill = style
                .as_ref()
                .and_then(|s| s.object_fit)
                .is_none_or(|fit| fit == ObjectFit::Fill);
            width && height && fill
        }
    })
}

#[cfg(not(feature = "epub"))]
fn stretches_image(
    _: &Book,
    _: &FixedLayoutPage,
    _: crate::ColorScheme,
    _: &std::cell::OnceCell<Option<crate::css::ComputedStyle>>,
) -> Result<bool> {
    Ok(false)
}

/// ページの画像に当たる `image-rendering`。書いていない本は、文書もシートも解かない。
#[cfg(feature = "epub")]
fn image_rendering_of(
    book: &Book,
    page: &FixedLayoutPage,
    scheme: crate::ColorScheme,
    style: &std::cell::OnceCell<Option<ComputedStyle>>,
) -> Result<ImageRendering> {
    let Some(chapter) = page.chapter_index.and_then(|i| book.chapter(i)) else {
        return Ok(ImageRendering::Auto);
    };
    let xhtml = chapter.xhtml_str()?;
    let css = chapter.css()?;
    let css: Option<&str> = css.map(|css| -> &str { css });
    let css = css.unwrap_or(book.book_css());
    if !names_image_rendering(xhtml) && !names_image_rendering(css) {
        return Ok(ImageRendering::Auto);
    }
    Ok(style
        .get_or_init(|| image_style(css, xhtml, chapter.href(), page, scheme))
        .as_ref()
        .map_or(ImageRendering::Auto, |s| s.images.rendering()))
}

#[cfg(not(feature = "epub"))]
fn image_rendering_of(
    _: &Book,
    _: &FixedLayoutPage,
    _: crate::ColorScheme,
    _: &std::cell::OnceCell<Option<crate::css::ComputedStyle>>,
) -> Result<ImageRendering> {
    Ok(ImageRendering::Auto)
}

/// CSS の性質の名前は大文字と小文字を区別しない。
#[cfg(feature = "epub")]
fn names_image_rendering(text: &str) -> bool {
    const NAME: &[u8] = b"image-rendering";
    text.as_bytes()
        .windows(NAME.len())
        .any(|w| w.eq_ignore_ascii_case(NAME))
}

/// 文書の最初の `img`（無ければ最初の `svg`）に当たるスタイル。
#[cfg(feature = "epub")]
fn image_style(
    css: &str,
    xhtml: &str,
    href: &str,
    page: &FixedLayoutPage,
    scheme: crate::ColorScheme,
) -> Option<ComputedStyle> {
    let page_width = page.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
    let page_height = page.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
    #[cfg(test)]
    STYLE_READS.with(|n| n.set(n.get() + 1));
    let sheet = StyleSheet::parse(css);
    let media = crate::html::MediaTarget {
        width: page_width,
        height: page_height,
        color_scheme: scheme,
    };
    let (blocks, elems, _) = crate::html::parse_blocks_for_screen(
        xhtml,
        href,
        sheet.selector_relations(),
        Some(media),
        false,
    );
    // SVG で包んだページの画像は、本文の解析では `svg` が 1 つのまとまりなので、その要素に当てる。
    let inlines = || blocks.iter().flat_map(|b| &b.inlines);
    let ctx = inlines()
        .find_map(|inline| match inline {
            Inline::Image { ctx, .. } => Some(ctx),
            _ => None,
        })
        .or_else(|| {
            inlines().find_map(|inline| match inline {
                Inline::Svg { ctx, .. } => Some(ctx),
                _ => None,
            })
        })?;
    let match_work = std::cell::Cell::new(crate::css::MAX_MATCH_WORK_PER_CHAPTER);
    let resolve = ResolveContext {
        root_font_size: 16.0,
        rem_font_size: 16.0,
        page_width,
        page_height,
        font_size_cap: 1000.0,
        line_height: 1.2,
        root_line_height: 1.2,
        abs_scale: 1.0,
        match_work: Some(&match_work),
        color_scheme: scheme,
        media_answers: None,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    };
    Some(sheet.resolve_path_refs(&elems.chain(ctx.elem).refs(), &resolve))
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
///
/// One call parses each chapter that the links name once. See
/// [`fixed_layout_spread_page`] for what a repeated call costs.
pub fn fixed_layout_spread_pages(
    book: &Book,
    viewport_width: f32,
    viewport_height: f32,
    cover_alone: bool,
) -> Result<Vec<FixedPageLayout>> {
    crate::book::guard(|| {
        let spreads = fixed_layout_spreads(book, viewport_width, viewport_height, cover_alone);
        let mut pages = Vec::with_capacity(spreads.len());
        let mut copied = 0usize;
        let table = AnchorTable::default();
        let mut ids = LinkIds::new(&table);
        for spread in &spreads {
            let size = (viewport_width, viewport_height);
            let sheet = bare_spread_page(book, spread, size, &mut ids)?;
            // 同じ見開きの中の同じ画像は 1 つの写しを分け合う。
            let mut seen = Vec::new();
            for item in &sheet.page.items {
                if let DisplayItem::Image(placed) = item {
                    // 写しを持たない画像は、番号を作らずに済ませる。
                    let bytes = placed.image.copied_bytes();
                    if bytes > 0 && !seen.contains(&placed.image.id()) {
                        seen.push(placed.image.id());
                        copied = copied.saturating_add(bytes);
                    }
                }
            }
            if copied > crate::layout::MAX_COPY_BYTES {
                return Err(crate::Error::new(
                    crate::ErrorKind::LimitExceeded,
                    "the SVG images of the book are too large to keep all at once",
                ));
            }
            pages.push(sheet);
        }
        Ok(pages)
    })
}

/// One fixed-layout page alone in the viewport (single-page
/// mode), fitted preserving aspect ratio and centred, as a
/// display-list [`Page`]. `None` when `page_index` is out of
/// range or the viewport is not positive.
///
/// Like [`fixed_layout_spread_page`], each call parses every chapter that a
/// link with a `#fragment` names. An app that shows pages repeatedly should use
/// [`BookSession::fixed_layout_single_page_typeset`](crate::BookSession::fixed_layout_single_page_typeset).
///
/// # Errors
///
/// As [`fixed_layout_spread_page`].
pub fn fixed_layout_single_page(
    book: &Book,
    page_index: usize,
    viewport_width: f32,
    viewport_height: f32,
) -> Result<Option<FixedPageLayout>> {
    crate::book::guard(|| {
        let Some(page) = book.fixed_pages().get(page_index) else {
            return Ok(None);
        };
        if sane_viewport(viewport_width) <= 0.0 || sane_viewport(viewport_height) <= 0.0 {
            return Ok(None);
        }
        // Same declared-size fallbacks as `fixed_layout_spreads`.
        let pw = page.width.filter(|&w| w > 0).unwrap_or(1000) as f32;
        let ph = page.height.filter(|&h| h > 0).unwrap_or(1400) as f32;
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
        fixed_layout_spread_page(book, &spread, viewport_width, viewport_height).map(Some)
    })
}

fn sane_viewport(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// ページの絵の上のリンク 1 つ。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PictureLink {
    /// 左・上・右・下。絵の幅と高さに対する割合。
    pub(crate) area: [f32; 4],
    /// 行き先。本の中なら書庫の中の場所（`#` の先も付く）。
    pub(crate) href: String,
}

/// 章がページの絵に付けている物。
#[derive(Default)]
struct PagePicture {
    /// `alt` の文。画像の spine の項目と CBZ・PDF・KFX のページには元が無いので空。
    alt: String,
    links: Vec<PictureLink>,
}

/// ページを章に持つ本の、`href` の絵の代わりの文とリンク。`size` は絵の画素数。
fn page_picture(
    book: &Book,
    page: &FixedLayoutPage,
    href: &str,
    size: (u32, u32),
    reads: &mut ReadNotes,
) -> PagePicture {
    let mut picture = PagePicture::default();
    #[cfg(feature = "epub")]
    if href.to_ascii_lowercase().ends_with(".svg") {
        let bytes = reads.take(book.image_bytes(href));
        if let Some(svg) = bytes.as_deref().and_then(|b| std::str::from_utf8(b).ok()) {
            let whole = crate::fixed_links::Picture::Whole;
            picture.links =
                crate::fixed_links::svg_links(svg, href, None, whole).unwrap_or_default();
        }
    }
    #[cfg(not(feature = "epub"))]
    let _ = size;
    let Some(chapter) = page.chapter_index.and_then(|index| book.chapter(index)) else {
        return picture;
    };
    // 読めない章は、代わりの文もリンクも持たない。
    let Some(xhtml) = reads.take(chapter.xhtml_str().map(Some)) else {
        return picture;
    };
    let Some(parsed) = reads.take(crate::book::guard(|| {
        Ok(Some(parse_chapter_to_report(xhtml, chapter.href())))
    })) else {
        return picture;
    };
    let around = |link: &Option<std::sync::Arc<str>>| {
        link.as_deref().map(|href| PictureLink {
            area: [0.0, 0.0, 1.0, 1.0],
            href: href.to_string(),
        })
    };
    for inline in parsed.blocks.iter().flat_map(|block| &block.inlines) {
        match inline {
            Inline::Image { src, alt, ctx, .. } if src == href => {
                picture.alt = alt.clone();
                picture.links.extend(around(&ctx.link));
                break;
            }
            #[cfg(feature = "epub")]
            Inline::Svg { markup, ctx, .. } => {
                let image = crate::fixed_links::Picture::Image {
                    href,
                    width: size.0,
                    height: size.1,
                };
                let base = parsed.elems.base.as_deref();
                if let Some(links) =
                    crate::fixed_links::svg_links(markup, chapter.href(), base, image)
                {
                    picture.links.extend(around(&ctx.link));
                    picture.links.extend(links);
                    break;
                }
            }
            _ => {}
        }
    }
    picture
}

/// リンクの行き先を解くための、章の `id` の控え。1 回の呼び出しの中で、章は 1 度だけ読む。
pub(crate) struct LinkIds<'a> {
    table: &'a AnchorTable,
    /// 読めなかった章。表は残さないので、同じ呼び出しで読み直さないように控える。
    unread: HashSet<usize>,
}

impl<'a> LinkIds<'a> {
    pub(crate) fn new(table: &'a AnchorTable) -> Self {
        Self {
            table,
            unread: HashSet::new(),
        }
    }

    /// 解いたリンク先を、本の中なら章と字の位置にする。
    fn target(&mut self, book: &Book, href: String, reads: &mut ReadNotes) -> LinkTarget {
        let (path, fragment) = match href.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (href.as_str(), None),
        };
        let Some(index) = self.table.chapter(book, path) else {
            return LinkTarget::External { href: href.into() };
        };
        let char_offset = match fragment {
            None => Some(0),
            // この呼び出しで読めなかった章は読み直さず、このページの知らせにも入れる。
            Some(_) if self.unread.contains(&index) => {
                reads.broken = true;
                None
            }
            // 取り消した組版の結果は捨てられるので、章は読まない。
            Some(_) if crate::cancel::is_cancelled() => None,
            Some(fragment) => {
                let ids = self.table.anchors(index, || {
                    #[cfg(test)]
                    LINK_CHAPTER_READS.with(|count| count.set(count.get() + 1));
                    let chapter = book.chapter(index)?;
                    Some((reads.take(chapter.xhtml_str().map(Some))?, chapter.href()))
                });
                if ids.is_none() {
                    self.unread.insert(index);
                }
                ids.and_then(|ids| ids.get(fragment).copied())
            }
        };
        LinkTarget::Internal {
            chapter_index: index,
            char_offset: char_offset.map(CharOffset::new),
            href: href.into(),
        }
    }
}

#[cfg(test)]
thread_local! {
    static STRETCH_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static STYLE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LINK_CHAPTER_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};
    use crate::book::{FixedLayoutImage, PageProgressionDirection, PageSpreadSide};

    fn chapter(href: &str, body: &str) -> ChapterPart {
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

    fn reflow_book() -> Book {
        BookParts {
            title: "t".to_string(),
            chapters: vec![chapter("c1.xhtml", "<p>本文</p>")],
            ..BookParts::default()
        }
        .into_book()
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
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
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
            text_map: None,
        }
    }

    /// Right-to-left fixed-layout book: a chapter page whose
    /// PNG is smaller than its declared page size, an SVG page,
    /// and a text-only page with no image. All artwork is
    /// generated here; nothing third-party is bundled.
    fn fixed_book() -> Book {
        let mut book = BookParts {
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
            ..BookParts::default()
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
        book.into_book()
    }

    /// 違う章へのリンクが並ぶ絵のページを何度出しても、章の解析は章ごとに 1 度で済む。
    #[test]
    fn the_anchors_of_a_linked_chapter_are_read_once_in_a_session() {
        let linked = |to: &str| format!("<a href=\"{to}\"><img src=\"img/p0.png\"/></a>");
        let mut book = BookParts {
            chapters: vec![
                chapter("p0.xhtml", &linked("c1.xhtml#a")),
                chapter("p1.xhtml", &linked("c1.xhtml#a")),
                chapter("c1.xhtml", "<p>あ<b id=\"a\">い</b></p>"),
            ],
            fixed_layout: true,
            fixed_layout_pages: (0..2)
                .map(|i| fixed_page(i, Some(i), Some(("img/p0.png", 100, 140))))
                .collect(),
            ..BookParts::default()
        };
        book.insert_image("img/p0.png".to_string(), png_bytes(10, 14, [0, 0, 0, 255]));
        let engine = crate::Engine::builder().system_fonts(false).build();
        let mut session = engine.session(book.into_book()).unwrap();
        for page in [0, 1, 0] {
            let layout = session
                .fixed_layout_page_typeset(page, &crate::LayoutSettings::default())
                .unwrap()
                .expect("the page");
            let offsets: Vec<_> = layout
                .page
                .links()
                .iter()
                .map(|link| match link.target() {
                    LinkTarget::Internal { char_offset, .. } => *char_offset,
                    LinkTarget::External { .. } => None,
                })
                .collect();
            assert_eq!(offsets, [Some(CharOffset::new(1))]);
        }
        assert_eq!(session.anchor_parses(), 1);
    }

    /// 全部の見開きを作る 1 回の呼び出しでは、読めない章も、`id` の無い章も 1 度だけ読む。
    #[test]
    fn a_call_reads_a_linked_chapter_once_even_when_it_gives_no_id() {
        let fault = crate::book::read_fault::arm(
            "fault-linked.xhtml",
            crate::book::read_fault::Part::Xhtml,
            crate::ErrorKind::Corrupt,
        );
        for target in ["fault-linked.xhtml#a", "c1.xhtml#a"] {
            let linked = format!("<a href=\"{target}\"><img src=\"img/p0.png\"/></a>");
            let mut book = BookParts {
                chapters: vec![
                    chapter("p0.xhtml", &linked),
                    chapter("p1.xhtml", &linked),
                    chapter("fault-linked.xhtml", "<p>読めない</p>"),
                    chapter("c1.xhtml", "<p>id が無い</p>"),
                ],
                fixed_layout: true,
                fixed_layout_pages: (0..2)
                    .map(|i| fixed_page(i, Some(i), Some(("img/p0.png", 100, 140))))
                    .collect(),
                ..BookParts::default()
            };
            book.insert_image("img/p0.png".to_string(), png_bytes(10, 14, [0, 0, 0, 255]));
            LINK_CHAPTER_READS.with(|count| count.set(0));
            let pages = fixed_layout_spread_pages(&book.into_book(), 100.0, 140.0, false).unwrap();
            let links: usize = pages.iter().map(|page| page.page.links.len()).sum();
            assert_eq!(links, 2, "{target}");
            // 読めない章へのリンクがある見開きは、2 つとも知らせる。
            let warned = usize::from(target.starts_with("fault-"));
            assert!(
                pages.iter().all(|sheet| sheet.warnings.len() == warned),
                "{target}"
            );
            assert_eq!(LINK_CHAPTER_READS.with(std::cell::Cell::get), 1, "{target}");
        }
        drop(fault);
    }

    /// 読み直せば読める失敗は呼び出しの失敗にし、その回の答えは覚えない。
    #[test]
    fn a_linked_chapter_that_may_be_read_again_fails_the_call() {
        use crate::book::read_fault::{arm, Part};
        let linked = "<a href=\"fault-retry.xhtml#a\"><img src=\"img/p0.png\"/></a>";
        let mut book = BookParts {
            chapters: vec![
                chapter("p0.xhtml", linked),
                chapter("fault-retry.xhtml", "<p>あ<b id=\"a\">い</b></p>"),
            ],
            fixed_layout: true,
            fixed_layout_pages: vec![fixed_page(0, Some(0), Some(("img/p0.png", 100, 140)))],
            ..BookParts::default()
        };
        book.insert_image("img/p0.png".to_string(), png_bytes(10, 14, [0, 0, 0, 255]));
        let engine = crate::Engine::builder().system_fonts(false).build();
        let mut session = engine.session(book.into_book()).unwrap();
        let settings = crate::LayoutSettings::default();
        let fault = arm("fault-retry.xhtml", Part::Xhtml, crate::ErrorKind::Io);
        let failed = session.fixed_layout_page_typeset(0, &settings);
        assert_eq!(failed.unwrap_err().kind(), crate::ErrorKind::Io);
        let failed = fixed_layout_single_page(session.book(), 0, 100.0, 140.0);
        assert_eq!(failed.unwrap_err().kind(), crate::ErrorKind::Io);
        drop(fault);
        let layout = session
            .fixed_layout_page_typeset(0, &settings)
            .unwrap()
            .expect("the page");
        assert!(layout.warnings.is_empty());
        assert!(matches!(
            layout.page.links()[0].target(),
            LinkTarget::Internal { char_offset: Some(offset), .. } if *offset == CharOffset::new(1)
        ));
    }

    /// SVG のページ画像では、リンクの矩形は、描いた絵の中で図形の色がある所と重なる。
    #[test]
    #[cfg(all(feature = "epub", feature = "svg"))]
    fn the_link_of_an_svg_page_is_where_its_shape_is_drawn() {
        for ratio in ["", "preserveAspectRatio=\"xMinYMax meet\""] {
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"140\" \
                 viewBox=\"0 0 100 100\" {ratio}><a href=\"c1.xhtml\"><rect x=\"10\" y=\"20\" \
                 width=\"30\" height=\"40\" fill=\"red\"/></a></svg>"
            );
            let mut book = BookParts {
                chapters: vec![chapter("c1.xhtml", "<p>次</p>")],
                fixed_layout: true,
                fixed_layout_pages: vec![fixed_page(0, None, Some(("p.svg", 100, 140)))],
                ..BookParts::default()
            };
            book.insert_image("p.svg".to_string(), svg.into_bytes());
            let page = fixed_layout_single_page(&book.into_book(), 0, 100.0, 140.0)
                .unwrap()
                .unwrap()
                .page;
            let DisplayItem::Image(placed) = &page.items[0] else {
                panic!("the picture");
            };
            let drawn = placed.image.decode().unwrap();
            let pixels = drawn.to_rgba();
            let red: Vec<(u32, u32)> = (0..drawn.width * drawn.height)
                .filter(|&i| pixels[i as usize * 4..][..4] == [255, 0, 0, 255])
                .map(|i| (i % drawn.width, i / drawn.width))
                .collect();
            let left = red.iter().map(|p| p.0).min().unwrap() as f32;
            let top = red.iter().map(|p| p.1).min().unwrap() as f32;
            let right = red.iter().map(|p| p.0).max().unwrap() as f32 + 1.0;
            let bottom = red.iter().map(|p| p.1).max().unwrap() as f32 + 1.0;
            let rect = page.links[0].rect;
            let gaps = [
                rect.x - left,
                rect.y - top,
                rect.x + rect.width - right,
                rect.y + rect.height - bottom,
            ];
            assert!(gaps.iter().all(|gap| gap.abs() < 0.01), "{ratio}: {gaps:?}");
        }
    }

    #[test]
    #[cfg(feature = "svg")]
    fn fixed_spread_page_places_decoded_images() {
        let book = fixed_book();
        let spreads = fixed_layout_spreads(&book, 800.0, 600.0, false);
        assert_eq!(spreads.len(), 2);
        let page = fixed_layout_spread_page(&book, &spreads[0], 800.0, 600.0)
            .unwrap()
            .page;
        assert_eq!((page.width, page.height), (800.0, 600.0));
        assert_eq!(page.chapter_index, 0);
        assert_eq!(
            (page.char_start, page.char_end),
            (CharOffset::new(0), CharOffset::new(0))
        );
        assert!(page.links.is_empty());
        let images: Vec<&ImagePlacement> = page.images().collect();
        assert_eq!(images.len(), 2);
        // Right-to-left: first page on the right half, second
        // hugging the gutter on the left; geometry is exactly
        // the placement `fixed_layout_spreads` computed.
        for (image, placement) in images.iter().zip(&spreads[0].placements) {
            assert_eq!(
                (
                    image.rect.x,
                    image.rect.y,
                    image.rect.width,
                    image.rect.height
                ),
                (
                    placement.rect.x,
                    placement.rect.y,
                    placement.rect.width,
                    placement.rect.height
                )
            );
        }
        assert!(images[0].rect.x >= 400.0);
        assert!(images[1].rect.x + images[1].rect.width <= 400.0);
        // href / alt / intrinsic size survive; intrinsic is the
        // decoded size (50x70), not the declared page size.
        assert_eq!(images[0].href(), Some("img/p0.png"));
        assert_eq!(images[0].alt(), "1ページ目");
        assert_eq!(
            (images[0].intrinsic_width, images[0].intrinsic_height),
            (50, 70)
        );
        assert_eq!(
            images[0].image.decode().unwrap().data[..4],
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
        let last = fixed_layout_spread_page(&book, &spreads[1], 800.0, 600.0)
            .unwrap()
            .page;
        assert!(last.items.is_empty());
        assert_eq!((last.width, last.height), (800.0, 600.0));
    }

    #[test]
    #[cfg(feature = "svg")]
    fn fixed_spread_pages_and_single_page() {
        let book = fixed_book();
        // Cover alone: [0], [1, 2]; the second spread keeps the
        // SVG and leaves the imageless side empty.
        let pages = fixed_layout_spread_pages(&book, 800.0, 600.0, true).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].page.images().count(), 1);
        assert_eq!(pages[1].page.images().count(), 1);
        assert!(fixed_layout_spread_pages(&book, 0.0, 600.0, true)
            .unwrap()
            .is_empty());
        assert!(
            fixed_layout_spread_pages(&reflow_book(), 800.0, 600.0, true)
                .unwrap()
                .is_empty()
        );

        let single = fixed_layout_single_page(&book, 1, 800.0, 600.0)
            .unwrap()
            .unwrap();
        let image = single.page.images().next().unwrap();
        // 100x140 fitted into 800x600 and centred.
        assert!((image.rect.height - 600.0).abs() < 0.01);
        assert!((image.rect.x - (800.0 - image.rect.width) / 2.0).abs() < 0.01);
        assert_eq!(image.rect.y, 0.0);
        // Imageless page: empty page, still `Some`.
        let empty = fixed_layout_single_page(&book, 2, 800.0, 600.0)
            .unwrap()
            .unwrap();
        assert!(empty.page.items.is_empty());
        assert!(fixed_layout_single_page(&book, 3, 800.0, 600.0)
            .unwrap()
            .is_none());
        assert!(fixed_layout_single_page(&book, 0, f32::NAN, 600.0)
            .unwrap()
            .is_none());
    }

    /// 章かシートを読めなかった回の答えは覚えないので、読めた回は、失敗の無い本と同じになる。
    #[test]
    #[cfg(feature = "epub")]
    fn a_failed_read_is_not_remembered_as_the_style_of_a_page_image() {
        use crate::book::read_fault::{arm, Part};
        let style = "width:100%;height:100%;image-rendering:pixelated";
        let parts = |href: &str| {
            let mut book = BookParts {
                title: "固定".to_string(),
                chapters: vec![chapter(
                    href,
                    &format!("<p><img src=\"p.png\" style=\"{style}\"/></p>"),
                )],
                fixed_layout: true,
                fixed_layout_pages: vec![fixed_page(0, Some(0), Some(("p.png", 100, 100)))],
                ..BookParts::default()
            }
            .into_book();
            book.images.insert(
                "p.png".to_string(),
                png_bytes(100, 100, [0, 0, 0, 255]).into(),
            );
            book
        };
        let drawn = |book: &Book| {
            let sheet = fixed_layout_single_page(book, 0, 800.0, 600.0)
                .unwrap()
                .unwrap();
            let image = sheet.page.images().next().unwrap();
            (image.rect, image.image_rendering())
        };
        let expected = drawn(&parts("whole.xhtml"));
        assert_eq!(expected.0.height, 600.0, "the page image is stretched");
        for (href, part) in [
            ("fault-style-text.xhtml", Part::Xhtml),
            ("fault-style-sheet.xhtml", Part::Css),
        ] {
            let book = parts(href);
            let armed = arm(href, part, crate::ErrorKind::Io);
            let failed = fixed_layout_single_page(&book, 0, 800.0, 600.0);
            assert_eq!(failed.unwrap_err().kind(), crate::ErrorKind::Io, "{href}");
            drop(armed);
            assert_eq!(drawn(&book), expected, "{href}");
        }
    }

    #[test]
    #[cfg(feature = "epub")]
    fn a_page_is_checked_for_stretching_only_once() {
        let mut book = BookParts {
            title: "固定".to_string(),
            chapters: vec![chapter("p0.xhtml", "<p><img src=\"p.png\"/></p>")],
            fixed_layout: true,
            fixed_layout_pages: vec![fixed_page(0, Some(0), Some(("p.png", 100, 100)))],
            ..BookParts::default()
        }
        .into_book();
        book.images.insert(
            "p.png".to_string(),
            png_bytes(100, 100, [0, 0, 0, 255]).into(),
        );
        STRETCH_CHECKS.with(|n| n.set(0));
        for _ in 0..3 {
            fixed_layout_single_page(&book, 0, 800.0, 600.0)
                .unwrap()
                .unwrap();
        }
        assert_eq!(STRETCH_CHECKS.with(std::cell::Cell::get), 1);
    }

    #[test]
    #[cfg(feature = "epub")]
    fn stretching_and_image_rendering_read_the_style_of_an_image_once() {
        let mut book = BookParts {
            title: "固定".to_string(),
            chapters: vec![chapter(
                "p0.xhtml",
                "<p><img src=\"p.png\" style=\"image-rendering:pixelated\"/></p>",
            )],
            fixed_layout: true,
            fixed_layout_pages: vec![fixed_page(0, Some(0), Some(("p.png", 100, 100)))],
            ..BookParts::default()
        }
        .into_book();
        book.images.insert(
            "p.png".to_string(),
            png_bytes(100, 100, [0, 0, 0, 255]).into(),
        );
        STYLE_READS.with(|n| n.set(0));
        fixed_layout_single_page(&book, 0, 800.0, 600.0)
            .unwrap()
            .unwrap();
        assert_eq!(STYLE_READS.with(std::cell::Cell::get), 1);
    }

    #[test]
    #[cfg(feature = "svg")]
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
        let hrefs: Vec<Option<&str>> = pages[0].page.images().map(|i| i.href()).collect();
        assert_eq!(hrefs, vec![Some("img/p1.svg")]);
        assert!(pages[1].page.items.is_empty());
        // Each side that could not be drawn is reported.
        assert!(pages.iter().all(|sheet| !sheet.warnings.is_empty()));

        // A centre page stands alone and still renders.
        book.fixed_layout_pages[1].page_spread = Some(PageSpreadSide::Center);
        let pages = fixed_layout_spread_pages(&book, 800.0, 600.0, false).unwrap();
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[1].page.images().count(), 1);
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
                direction: Some(PageProgressionDirection::Ltr),
                ..FixedSpreadOptions::default()
            },
        );
        let first_of_pair = &ltr[1].placements[0];
        assert_eq!(first_of_pair.page_index, 1);
        assert!(first_of_pair.rect.x < 400.0);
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
                direction: Some(PageProgressionDirection::Ltr),
                ..FixedSpreadOptions::default()
            },
        );
        assert_eq!(reversed[0].placements.len(), 2);
        assert!(reversed[0].placements[0].rect.x < 400.0);
    }

    #[test]
    fn fixed_view_modes_and_spread_choice() {
        let mut book = fixed_book();
        book.chapters.clear();
        book.fixed_layout_pages = (0..3).map(|i| fixed_page(i, None, None)).collect();
        assert!(can_choose_fixed_view(&book));
        // 100x140 pages at viewport width 800: height 1120.
        let placement = fixed_layout_width_placement(&book, 1, 800.0, 1.0).unwrap();
        assert_eq!(
            (placement.rect.width, placement.rect.height),
            (800.0, 1120.0)
        );
        // Zoom clamps to 4 and centres (negative x to pan).
        let zoomed = fixed_layout_width_placement(&book, 1, 800.0, 9.0).unwrap();
        assert_eq!(zoomed.rect.width, 3200.0);
        assert_eq!(zoomed.rect.x, -1200.0);
        assert!(fixed_layout_width_placement(&book, 9, 800.0, 1.0).is_none());
        let strip = fixed_layout_scroll_placements(&book, 800.0, 1.0);
        assert_eq!(strip[2].rect.y, 2240.0);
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
