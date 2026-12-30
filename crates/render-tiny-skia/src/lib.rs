//! tiny-skia renderer for `hayate-kumihan` display lists.
//!
//! This is a reference backend: it rasterises a [`Page`] into a
//! [`tiny_skia::Pixmap`]. Other backends (Slint, wgpu, ...) can consume
//! the same display list instead.

#![warn(missing_docs)]

mod images;
mod layers;
mod preload;
mod report;
mod sample;

use images::ImageCache;
use std::borrow::Cow;

pub use preload::{PreloadPlan, Preloaded};

pub use report::{ImageFailure, PixelRect, RenderOptions, RenderReport, Rendered, RendererOptions};

use hayate_kumihan::{
    CancelToken, Color, Error, ErrorKind, FontId, Fonts, Glyph, GlyphFlags, GlyphImage,
    GlyphImageKind, ImagePlacement, ImageRendering, Item, Layer, Page, RectPlacement, Result,
};

use hayate_kumihan::display::{
    BlendMode, ClipCoord, DisplayEffects, GlyphOrientation, ImageHandle, Rect, Shadow, StrokeOrder,
};

/// The `tiny-skia` this renderer draws with, re-exported so callers use the
/// same version for the [`Pixmap`](tiny_skia::Pixmap) that `render` returns.
/// A new major version of it is a breaking change of this crate. To stay clear
/// of it, read the pixels with [`Rendered::rgba_premultiplied`].
pub use tiny_skia;

/// Largest page pixmap `render` allocates, in pixels (256 MiB RGBA).
const MAX_PAGE_PIXELS: u64 = 64 * 1024 * 1024;
/// Largest temporary layer for effects, in pixels (64 MiB RGBA).
const MAX_LAYER_PIXELS: u64 = 16 * 1024 * 1024;
/// Most shadows drawn for one item: `box-shadow`s and `drop-shadow()`
/// filters together, in the order they are listed. The rest are not drawn.
const MAX_SHADOWS_PER_ITEM: usize = 8;

/// The scale must be a number a glyph can be drawn at (see `Fonts::MIN_GLYPH_SCALE`).
fn check_scale(scale: f32) -> Result<()> {
    if (RenderOptions::MIN_SCALE..=RenderOptions::MAX_SCALE).contains(&scale) {
        Ok(())
    } else {
        Err(Error::new(
            ErrorKind::InvalidInput,
            format!(
                "drawing scale {scale} is not a number from {} to {}",
                RenderOptions::MIN_SCALE,
                RenderOptions::MAX_SCALE
            ),
        ))
    }
}

/// The longest side of a pixmap, and of a window.
const MAX_SIDE: u32 = 16384;
/// The longest side of a page that is drawn a window at a time, in device
/// pixels. Past this, page coordinates in `f32` are not exact to a pixel.
const MAX_WINDOWED_PAGE_SIDE: u32 = 1 << 24;

/// How many device pixels a length of `len` page units takes at `scale`: the
/// product rounded up, at least 1.
///
/// `len` and `scale` are `f32`, so a product that should be a whole number
/// (`600 x 1.1`) can come out a hair above it, and rounding that up would add
/// a column of pixels. The product is made in `f64` and an excess of a
/// thousandth of a pixel is not counted.
fn device_length(len: f32, scale: f32) -> Result<u32> {
    let product = f64::from(len) * f64::from(scale);
    if product.is_nan() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "the size of the page is not a number",
        ));
    }
    let pixels = (product - 0.001).ceil().max(1.0);
    if pixels > f64::from(MAX_WINDOWED_PAGE_SIDE) {
        return Err(Error::new(
            ErrorKind::LimitExceeded,
            format!("a page side of {pixels} pixels is too long to render"),
        ));
    }
    Ok(pixels as u32)
}

fn too_large(width: u32, height: u32) -> Error {
    Error::new(
        ErrorKind::LimitExceeded,
        format!("{width}x{height} pixels are too large to render"),
    )
}

/// Whether one pixmap can hold `width` x `height` pixels.
fn fits_in_pixmap(width: u32, height: u32) -> bool {
    width <= MAX_SIDE
        && height <= MAX_SIDE
        && u64::from(width) * u64::from(height) <= MAX_PAGE_PIXELS
}

/// A rectangle of whole device pixels: the edges `x0`, `y0` are in it and
/// `x1`, `y1` are not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Area {
    fn sized(x: i64, y: i64, width: u32, height: u32) -> Self {
        Self {
            x0: x,
            y0: y,
            x1: x.saturating_add(i64::from(width)),
            y1: y.saturating_add(i64::from(height)),
        }
    }

    /// The pixels a box with these edges can touch.
    fn around(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        // `as` saturates, and NaN is 0.
        Self {
            x0: (left.floor() as i64).saturating_sub(1),
            y0: (top.floor() as i64).saturating_sub(1),
            x1: (right.ceil() as i64).saturating_add(1),
            y1: (bottom.ceil() as i64).saturating_add(1),
        }
    }

    fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    fn intersection(&self, other: Area) -> Area {
        Area {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    fn grown(&self, x: i64, y: i64) -> Area {
        Area {
            x0: self.x0.saturating_sub(x),
            y0: self.y0.saturating_sub(y),
            x1: self.x1.saturating_add(x),
            y1: self.y1.saturating_add(y),
        }
    }

    fn union(&self, other: Area) -> Area {
        Area {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn meets(&self, other: Area) -> bool {
        !self.intersection(other).is_empty()
    }

    fn pixels(&self) -> u64 {
        if self.is_empty() {
            0
        } else {
            (self.x1 - self.x0) as u64 * (self.y1 - self.y0) as u64
        }
    }
}

/// Run a drawing closure, turning a panic into an error.
///
/// `AssertUnwindSafe` is sound here: the closure borrows the fonts
/// (whose glyph cache is only a cache, and whose lock ignores
/// poisoning), and a half-drawn pixmap is either dropped with the unwind or
/// handed back to the caller as "partly drawn" (`render_into`).
/// 止める印が立っているか。
fn stopped(cancel: Option<&CancelToken>) -> bool {
    #[cfg(test)]
    if let Some(token) = cancel {
        cancel_tests::count_down(token);
    }
    cancel.is_some_and(CancelToken::is_cancelled)
}

fn cancelled() -> Error {
    Error::new(ErrorKind::Cancelled, "the drawing was cancelled")
}

fn catch_render<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            Err(Error::new(
                ErrorKind::Panicked,
                format!("internal error (panic caught): render: {message}"),
            ))
        }
    }
}

/// Rasterises display-list pages with `tiny-skia`.
///
/// # Threads
///
/// A renderer is `Send`: it can be moved to another thread with what it keeps.
/// It draws with `&mut self`, so one thread uses it at a time.
///
/// # What could not be drawn
///
/// An image that cannot be decoded, a glyph that has no image and an effect
/// past a limit do not make the drawing fail: everything else is drawn, and
/// the [`RenderReport`] says what was left out.
///
/// # Limits on effects
///
/// Shadows, filters, blends, masks, `border-radius` on images and
/// `backdrop-filter` are drawn in temporary layers, and a crafted book can
/// ask for far more of them than a page needs. The renderer bounds the work
/// and, past a bound, draws the item **without the effect that went past it**
/// (the item itself is still drawn), and counts it in
/// [`RenderReport::effects_dropped`].
///
/// - At most 8 shadows are drawn for one item (`box-shadow`s and `drop-shadow()`
///   filters together, in the order they are listed); the rest are not drawn.
/// - One effect layer is at most 16 Mpx (the item's box plus the margin that
///   its shadows and blurs need, up to 512 px on each side).
/// - The effects on one page together are at most 64 Mpx of layer pixels, or
///   the smaller [effect budget](RenderOptions::with_effect_budget). Each
///   item with effects adds its layer's width x height x (1 + the number of
///   shadows + the number of `blur()` filters), and each `backdrop-filter`
///   adds its region's pixels x its number of filters. An item that would go
///   past the total is drawn without its effects. The total starts again from
///   zero for every drawing, and a window counts the whole page, so a window
///   drops the same effects as the whole page does.
/// - A [layer](hayate_kumihan::Layer) of a group of items is at most 16 Mpx,
///   at most 4 layers are alive inside one another and together at most
///   32 Mpx, and a page gets at most 1024 of them. A layer adds its pixels x
///   (1 + the number of `drop-shadow()` and `blur()` filters) to the total.
///   One that would go past a bound is not made: its items are drawn straight
///   on the page with its opacity (that of `opacity()` filters too), cut to
///   its clip when that is a plain rectangle and to the rectangle around its
///   clip or masks otherwise, and without its other filters, the masks
///   themselves and blending. A clip that is a plain rectangle needs no layer.
///
/// A page drawn in tiles therefore costs up to the number of tiles times the
/// budget: a window works out only what it shows and what that reads, but an
/// effect whose reach covers its whole layer (a very large blur) is worked
/// out in full for each window.
///
/// Gradients and repeated backgrounds are worked out pixel by pixel: once
/// those of one page cover 64 times the page, the rest
/// of them are left out, and [`RenderReport::effects_dropped`] counts one.
///
/// A page of ordinary text, pictures and a few shadows never reaches these
/// bounds.
#[derive(Debug)]
pub struct Renderer {
    /// Effect work spent on the page being drawn (see `RenderOptions::with_effect_budget`).
    effect_pixels: u64,
    /// The most `effect_pixels` may reach: the drawing's effect budget.
    effect_limit: u64,
    /// The pixels that gradients and tiles may still cover on the page being
    /// drawn, and whether a layer was left out for want of them.
    layer_pixels: u64,
    layers_cut: bool,
    /// The page being drawn, in device pixels.
    page_size: (u32, u32),
    /// The largest `sheet` that is kept, in bytes.
    max_kept_bytes: u64,
    /// What the drawing in progress has left out.
    report: RenderReport,
    /// The sheet the last window was drawn on. Its pixels are stale: a
    /// drawing fills the part it uses.
    sheet: Option<tiny_skia::Pixmap>,
    images: ImageCache,
    /// What the faces of the drawing in progress state about the reach of
    /// their glyphs. Emptied for each drawing: the ids of one engine say
    /// nothing about another.
    reaches: Vec<(FontId, Option<FaceReach>)>,
    /// Where in `reaches` the face of the last glyph asked about is.
    reach_at: usize,
    // 届く範囲が分からないと分かった面。この面の字は、調べずに描く。
    no_box: Option<FontId>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Where the pixels of one drawing go.
struct Placing {
    /// The size of the whole page in device pixels.
    page_width: u32,
    page_height: u32,
    window: Option<PixelRect>,
}

impl Placing {
    fn new(page: &Page, options: &RenderOptions) -> Result<Self> {
        check_scale(options.scale())?;
        let page_width = device_length(page.width(), options.scale())?;
        let page_height = device_length(page.height(), options.scale())?;
        let window = options.window();
        match window {
            None => {
                if page_width > MAX_SIDE || page_height > MAX_SIDE {
                    return Err(too_large(page_width, page_height));
                }
            }
            Some(w) => {
                if w.width == 0 || w.height == 0 {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "the window has no pixels",
                    ));
                }
                if !fits_in_pixmap(w.width, w.height) {
                    return Err(too_large(w.width, w.height));
                }
            }
        }
        Ok(Self {
            page_width,
            page_height,
            window,
        })
    }

    /// The size of the pixmap the caller gets.
    fn output(&self) -> (u32, u32) {
        self.window
            .map_or((self.page_width, self.page_height), |w| (w.width, w.height))
    }
}

impl Renderer {
    /// A renderer. Make one and reuse it: to draw the windows of a page it
    /// keeps a buffer as large as the whole page (at most 64 MiB), so that
    /// the next window does not allocate it again. Dropping the renderer
    /// frees it, and so does [`release_buffer`](Renderer::release_buffer).
    ///
    /// By default, a page of more than 16 Mpx that one pixmap can still hold
    /// (64 Mpx) is not kept: each window of it allocates a buffer of the size of the
    /// page, 64 to 256 MiB, and frees it when the window is drawn.
    ///
    /// The pixels of the images it draws are kept too (at most 128 MiB, and one
    /// image larger than that while drawings use it), so
    /// that drawing a page again does not decode them again. A raster image
    /// that cannot be decoded is tried once and counted in the report of every
    /// drawing that wants it.
    ///
    /// [`Renderer::with_options`] changes what is kept.
    pub fn new() -> Self {
        Self::with_options(RendererOptions::new())
    }

    /// A renderer that keeps what `options` say.
    pub fn with_options(options: RendererOptions) -> Self {
        Self {
            effect_pixels: 0,
            effect_limit: RenderOptions::MAX_EFFECT_BUDGET,
            layer_pixels: 0,
            layers_cut: false,
            page_size: (0, 0),
            max_kept_bytes: options.kept_buffer(),
            report: RenderReport::default(),
            sheet: None,
            reaches: Vec::new(),
            reach_at: 0,
            no_box: None,
            images: ImageCache::new(options.image_cache(), options.decode_budget()),
        }
    }

    /// 覚えが控えた、縮めた数と SVG の中の描けない画像を、報告に移す。
    fn take_image_notes(&mut self) {
        self.report.images_shrunk += self.images.shrunk;
        for (id, href) in std::mem::take(&mut self.images.left_out) {
            self.report
                .image_failed(id, href.as_deref(), ErrorKind::Corrupt);
        }
    }

    /// Forget the decoded images, and which images could not be decoded. Call
    /// it when a book is closed: the images of the book are kept until then or
    /// until others take their place. So are the files of those images and of
    /// the ones that could not be decoded.
    ///
    /// The engine and the books keep caches of their own: see
    /// `Engine::release_memory` of `hayate-kumihan`.
    pub fn clear_image_cache(&mut self) {
        self.images.clear();
    }

    /// Free the buffer kept from the last drawing, if any. The next window
    /// allocates it again.
    pub fn release_buffer(&mut self) {
        self.sheet = None;
    }

    /// Give back what the renderer remembers: the decoded images and the kept
    /// buffer, as [`Renderer::clear_image_cache`] and
    /// [`Renderer::release_buffer`] do. Call it with `Engine::release_memory`
    /// and `BookSession::release_memory` of `hayate-kumihan` when the
    /// application goes to the background.
    pub fn release_memory(&mut self) {
        self.clear_image_cache();
        self.release_buffer();
    }

    /// Render one page onto its background colour (white when unset).
    ///
    /// The fonts are the page's own ([`Page::fonts`]), so the page can be
    /// drawn after its session and engine are dropped. The glyphs of a page
    /// without fonts are not drawn.
    ///
    /// The pixmap is `ceil(page width x scale)` by `ceil(page height x scale)`
    /// pixels (a product that is a whole number up to rounding is not rounded
    /// up), at least 1 on a side; with a
    /// [window](RenderOptions::with_window) it has the size of the window.
    /// Glyphs are drawn at the scaled size, not stretched from a smaller
    /// drawing, and every length of an item (rectangles, shadow offsets, blur
    /// radii, corner radii, clip shapes) is multiplied by the scale.
    ///
    /// When the whole page fits in one pixmap (at most 16384 pixels on a side
    /// and 64 Mpx) and [`RenderReport::is_clean`] holds, a window has the same
    /// pixels as that part of the whole page. A page larger than that can
    /// only be drawn a window at a time.
    ///
    /// A point on the pixmap (a click) is a point on the page after the
    /// window's corner is added and the sum is divided by `scale`; use that
    /// point with the display list's own functions, such as
    /// [`Page::image_at_point`].
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the scale is not a number from
    /// [`hayate_kumihan::Fonts::MIN_GLYPH_SCALE`] (1/64) to [`hayate_kumihan::Fonts::MAX_GLYPH_SCALE`]
    /// (64), when a size of the page is not a number, or when the window has
    /// no pixels. [`ErrorKind::LimitExceeded`] when the pixmap is more than
    /// 16384 pixels on a side or 64 Mpx, or cannot be allocated: a page that
    /// fits at `1.0` can be too large at a larger scale, and is then drawn a
    /// window at a time. [`ErrorKind::Panicked`] when drawing panicked (a
    /// glyph rasteriser or tiny-skia bug on odd input); the panic is caught
    /// and the renderer stays usable.
    ///
    /// A glyph that [`hayate_kumihan::Fonts::glyph_image`] refuses, for
    /// example as too large or too slow to draw, is not an error: it is left
    /// out and counted in [`RenderReport::glyphs_not_drawn`].
    pub fn render(&mut self, page: &Page, options: &RenderOptions) -> Result<Rendered> {
        let placing = Placing::new(page, options)?;
        let (width, height) = placing.output();
        if stopped(options.cancel_token()) {
            return Err(cancelled());
        }
        if !fits_in_pixmap(width, height) {
            return Err(too_large(width, height));
        }
        let mut pixmap =
            tiny_skia::Pixmap::new(width, height).ok_or_else(|| too_large(width, height))?;
        catch_render(|| self.draw(page, options, &placing, &mut pixmap.as_mut()))?;
        Ok(Rendered::new(pixmap, std::mem::take(&mut self.report)))
    }

    /// Render into a pixmap you provide, instead of allocating a new one: a
    /// reader that shows many pages can reuse one buffer (a page of 1000x1500
    /// pixels is 6 MB).
    ///
    /// The buffer has the size [`Renderer::render`] would give the pixmap: the
    /// size of the page at this scale, or of the window. The buffer is yours,
    /// so the 64 Mpx bound of `render` is not applied to it; the bounds on
    /// effects hold.
    ///
    /// # Errors
    ///
    /// As [`Renderer::render`], and [`ErrorKind::InvalidInput`] when the
    /// buffer does not have that size. The buffer is not touched by these
    /// errors. After [`ErrorKind::Panicked`] it is left partly drawn.
    pub fn render_into(
        &mut self,
        page: &Page,
        target: &mut tiny_skia::PixmapMut<'_>,
        options: &RenderOptions,
    ) -> Result<RenderReport> {
        let placing = Placing::new(page, options)?;
        let (width, height) = placing.output();
        if (target.width(), target.height()) != (width, height) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "the buffer is {}x{} pixels, and the drawing is {width}x{height}",
                    target.width(),
                    target.height()
                ),
            ));
        }
        if stopped(options.cancel_token()) {
            return Err(cancelled());
        }
        catch_render(|| self.draw(page, options, &placing, target))?;
        Ok(std::mem::take(&mut self.report))
    }

    fn draw(
        &mut self,
        page: &Page,
        options: &RenderOptions,
        placing: &Placing,
        target: &mut tiny_skia::PixmapMut<'_>,
    ) -> Result<()> {
        self.effect_pixels = 0;
        self.reaches.clear();
        self.no_box = None;
        self.effect_limit = options.effect_budget();
        self.page_size = (placing.page_width, placing.page_height);
        self.layer_pixels = u64::from(placing.page_width)
            .saturating_mul(u64::from(placing.page_height))
            .saturating_mul(LAYER_COVER);
        self.layers_cut = false;
        self.report = RenderReport::default();
        self.images.cancel = options.cancel_token().cloned();
        self.images.begin();
        let drawn = self.draw_page(page, options.scale(), placing, target);
        self.images.end();
        let cancel = self.images.cancel.take();
        if stopped(cancel.as_ref()) {
            // 途中の数は返さない。
            self.take_image_notes();
            self.report = RenderReport::default();
            return Err(cancelled());
        }
        self.report.effect_budget_used = self.effect_pixels;
        self.report.effects_dropped += usize::from(self.layers_cut);
        self.take_image_notes();
        drawn
    }

    fn draw_page(
        &mut self,
        page: &Page,
        scale: f32,
        placing: &Placing,
        target: &mut tiny_skia::PixmapMut<'_>,
    ) -> Result<()> {
        let background = match page.background() {
            Some(c) => tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a),
            None => tiny_skia::Color::WHITE,
        };
        let Some(window) = placing.window else {
            target.fill(background);
            // `page.items()` is already in painting order.
            let size = (placing.page_width, placing.page_height);
            if page.has_layers() {
                let steps = steps(page);
                self.draw_layered(page.fonts(), target, steps, scale, (0, 0), None, size);
            } else {
                let pieces = pieces(page);
                self.draw_items(page.fonts(), target, pieces, scale, (0, 0), None);
            }
            return Ok(());
        };

        // A window is drawn on a sheet of its own and copied out. The sheet
        // has the coordinates of the page when a pixmap can hold the page
        // (only the part that is drawn on takes memory), because tiny-skia
        // does not give the same pixels for a shape that is moved. For a
        // larger page there is no whole drawing to agree with, and the sheet
        // starts at the corner of what is drawn.
        target.fill(tiny_skia::Color::TRANSPARENT);
        let page_area = Area::sized(0, 0, placing.page_width, placing.page_height);
        let shown = Area::sized(
            i64::from(window.x),
            i64::from(window.y),
            window.width,
            window.height,
        )
        .intersection(page_area);
        if shown.is_empty() {
            // `pieces` has one user, the drawing loop, so that it is compiled
            // into that loop.
            self.report.items_skipped = steps(page)
                .filter(|step| matches!(step, Step::Piece(_)))
                .count();
            return Ok(());
        }
        let needed = self.backdrop_reach(page, scale, shown, page_area);
        let whole = fits_in_pixmap(placing.page_width, placing.page_height);
        let (origin, sheet_width, sheet_height) = if whole {
            ((0, 0), placing.page_width, placing.page_height)
        } else {
            (
                (needed.x0, needed.y0),
                (needed.x1 - needed.x0) as u32,
                (needed.y1 - needed.y0) as u32,
            )
        };
        let mut sheet = match self.sheet.take() {
            Some(sheet) if (sheet.width(), sheet.height()) == (sheet_width, sheet_height) => sheet,
            _ => tiny_skia::Pixmap::new(sheet_width, sheet_height)
                .ok_or_else(|| too_large(sheet_width, sheet_height))?,
        };
        // What is drawn on, in the coordinates of the sheet.
        let drawn = Area {
            x0: needed.x0 - origin.0,
            y0: needed.y0 - origin.1,
            x1: needed.x1 - origin.0,
            y1: needed.y1 - origin.1,
        };
        fill_area(&mut sheet.as_mut(), drawn, background);
        if page.has_layers() {
            let size = (placing.page_width, placing.page_height);
            self.draw_layered(
                page.fonts(),
                &mut sheet.as_mut(),
                steps(page),
                scale,
                origin,
                Some(drawn),
                size,
            );
        } else {
            self.draw_items(
                page.fonts(),
                &mut sheet.as_mut(),
                pieces(page),
                scale,
                origin,
                Some(drawn),
            );
        }

        // 途中でやめた紙は、覚えに残さない。
        if stopped(self.images.cancel.as_ref()) {
            return Ok(());
        }
        let stride = sheet_width as usize;
        let (left, top) = (i64::from(window.x), i64::from(window.y));
        let out_stride = window.width as usize;
        let row = (shown.x1 - shown.x0) as usize;
        for y in shown.y0..shown.y1 {
            let from = (y - origin.1) as usize * stride + (shown.x0 - origin.0) as usize;
            let to = (y - top) as usize * out_stride + (shown.x0 - left) as usize;
            target.pixels_mut()[to..to + row].copy_from_slice(&sheet.pixels()[from..from + row]);
        }
        if u64::from(sheet_width) * u64::from(sheet_height) * 4 <= self.max_kept_bytes {
            self.sheet = Some(sheet);
        }
        Ok(())
    }

    /// `shown`, grown by what the `backdrop-filter`s that reach into it read:
    /// a blur reads pixels around the ones it writes, and what is under them
    /// has to be drawn too.
    fn backdrop_reach(&mut self, page: &Page, scale: f32, shown: Area, page_area: Area) -> Area {
        let mut needed = shown;
        if !page.has_backdrop_filters() {
            return needed;
        }
        for item in page.items().rev() {
            let Item::Rect(r) = item else {
                continue;
            };
            let filters = &r.effects().backdrop_filter;
            if filters.is_empty() {
                continue;
            }
            let rect = r.rect();
            let (x, y) = (rect.x * scale, rect.y * scale);
            let region = Area {
                x0: x.floor() as i64,
                y0: y.floor() as i64,
                x1: (x + rect.width * scale).ceil() as i64,
                y1: (y + rect.height * scale).ceil() as i64,
            }
            .intersection(page_area);
            if !region.meets(needed) {
                continue;
            }
            let reach: i64 = filters
                .iter()
                .filter_map(|filter| match filter {
                    FilterFn::Blur(radius) => Some(blur_reach(filter_blur_radius(radius * scale))),
                    _ => None,
                })
                .fold(0i64, i64::saturating_add);
            let both = region.intersection(needed);
            let grown = Area {
                x0: both.x0.saturating_sub(reach),
                y0: both.y0.saturating_sub(reach),
                x1: both.x1.saturating_add(reach),
                y1: both.y1.saturating_add(reach),
            }
            .intersection(region);
            let union = needed.union(grown);
            if union.pixels() > MAX_PAGE_PIXELS {
                self.report.effects_dropped += 1;
            } else {
                needed = union;
            }
        }
        needed
    }

    /// Draw a glyph whose image is `image`.
    fn draw_glyph(
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        g: Glyph<'_>,
        image: &GlyphImage,
        color: Color,
    ) {
        // Colour glyphs (CBDT/COLR emoji) arrive as RGBA images;
        // monochrome glyphs as alpha masks.
        let is_color = image.kind == GlyphImageKind::Color;
        let rotated = Quarter::of(g);
        let pos = g.image_position(image);
        let (ox, oy) = (pos.x, pos.y);
        if is_color {
            blit_color(
                pixmap,
                image.data(),
                image.width,
                image.height,
                ox.round() as i32,
                oy.round() as i32,
                rotated,
            );
        } else {
            blit_mask(
                pixmap,
                image.data(),
                image.width,
                image.height,
                ox.round() as i32,
                oy.round() as i32,
                rotated,
                color.to_array(),
            );
        }
    }
}

/// How a glyph image is turned when it is drawn.
#[derive(Clone, Copy)]
enum Quarter {
    None,
    Clockwise,
    Counterclockwise,
}

impl Quarter {
    fn of(g: Glyph<'_>) -> Self {
        match g.orientation() {
            GlyphOrientation::Sideways | GlyphOrientation::TurnedRight => Quarter::Clockwise,
            GlyphOrientation::TurnedLeft => Quarter::Counterclockwise,
            _ => Quarter::None,
        }
    }
}

/// Fill the pixels of `area` with `color`, as [`tiny_skia::PixmapMut::fill`]
/// fills all of them.
fn fill_area(pixmap: &mut tiny_skia::PixmapMut<'_>, area: Area, color: tiny_skia::Color) {
    let Some(mut one) = tiny_skia::Pixmap::new(1, 1) else {
        return;
    };
    one.fill(color);
    let pixel = one.pixels()[0];
    let stride = pixmap.width() as usize;
    let area = area.intersection(Area::sized(0, 0, pixmap.width(), pixmap.height()));
    if area.is_empty() {
        return;
    }
    let pixels = pixmap.pixels_mut();
    for y in area.y0 as usize..area.y1 as usize {
        pixels[y * stride + area.x0 as usize..y * stride + area.x1 as usize].fill(pixel);
    }
}

/// The pixels of a turned glyph image that fall inside the pixmap, found once
/// before the pixels are walked.
struct Overlap {
    /// Columns and rows of the turned image that are inside the pixmap.
    x: std::ops::Range<usize>,
    y: std::ops::Range<usize>,
    /// Pixmap index of the first pixel of the first row.
    at: usize,
    /// Pixmap width.
    stride: usize,
    /// Image width and height before turning.
    w: usize,
    h: usize,
    rotate: Quarter,
}

impl Overlap {
    /// `None` when nothing of the image is inside the pixmap.
    fn of(
        pixmap: (u32, u32),
        size: (u32, u32),
        origin: (i32, i32),
        rotate: Quarter,
    ) -> Option<Self> {
        let (w, h) = (size.0 as usize, size.1 as usize);
        let (across, down) = match rotate {
            Quarter::None => (size.0, size.1),
            Quarter::Clockwise | Quarter::Counterclockwise => (size.1, size.0),
        };
        let inside = |origin: i32, length: u32, limit: u32| {
            let origin = i64::from(origin);
            let start = (-origin).max(0);
            let end = (i64::from(limit) - origin).min(i64::from(length));
            (start < end).then_some(start as usize..end as usize)
        };
        let x = inside(origin.0, across, pixmap.0)?;
        let y = inside(origin.1, down, pixmap.1)?;
        let stride = pixmap.0 as usize;
        // Both are inside the pixmap, so neither is negative.
        let top = (i64::from(origin.1) + y.start as i64) as usize;
        let left = (i64::from(origin.0) + x.start as i64) as usize;
        Some(Self {
            x,
            y,
            at: top * stride + left,
            stride,
            w,
            h,
            rotate,
        })
    }

    /// Calls `row` for each row inside the pixmap, with the pixmap pixels of
    /// that row, the image pixel that goes to the first of them, and the step
    /// in the image from one pixel to the next.
    #[inline(always)]
    fn rows(
        &self,
        pixels: &mut [tiny_skia::PremultipliedColorU8],
        mut row: impl FnMut(&mut [tiny_skia::PremultipliedColorU8], usize, isize),
    ) {
        let mut at = self.at;
        for y in self.y.clone() {
            let (from, step) = match self.rotate {
                Quarter::None => (y * self.w + self.x.start, 1),
                Quarter::Clockwise => {
                    ((self.h - 1 - self.x.start) * self.w + y, -(self.w as isize))
                }
                Quarter::Counterclockwise => {
                    (self.x.start * self.w + (self.w - 1 - y), self.w as isize)
                }
            };
            row(&mut pixels[at..at + self.x.len()], from, step);
            at += self.stride;
        }
    }
}

/// Composite `color` with alpha `a` over `p`.
#[inline(always)]
fn over(p: &mut tiny_skia::PremultipliedColorU8, color: [u8; 3], a: u32) {
    let inv = 255 - a;
    let r = ((p.red() as u32 * inv + color[0] as u32 * a) / 255) as u8;
    let g = ((p.green() as u32 * inv + color[1] as u32 * a) / 255) as u8;
    let b = ((p.blue() as u32 * inv + color[2] as u32 * a) / 255) as u8;
    let out_a = (a + p.alpha() as u32 * inv / 255) as u8;
    *p = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, out_a)
        .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
}

#[allow(clippy::too_many_arguments)]
fn blit_mask(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    mask: &[u8],
    w: u32,
    h: u32,
    ox: i32,
    oy: i32,
    rotate: Quarter,
    color: [u8; 4],
) {
    let size = (pixmap.width(), pixmap.height());
    let Some(part) = Overlap::of(size, (w, h), (ox, oy), rotate) else {
        return;
    };
    let rgb = [color[0], color[1], color[2]];
    let opacity = u32::from(color[3]);
    let paint = |p: &mut tiny_skia::PremultipliedColorU8, m: u8| {
        let a = u32::from(m) * opacity / 255;
        if a != 0 {
            over(p, rgb, a);
        }
    };
    part.rows(pixmap.pixels_mut(), |row, from, step| {
        if step == 1 {
            let image = &mask[from..from + row.len()];
            for (p, &m) in row.iter_mut().zip(image) {
                paint(p, m);
            }
        } else {
            let mut at = from;
            for p in row {
                paint(p, mask[at]);
                at = at.wrapping_add_signed(step);
            }
        }
    });
}

/// The size at which an SVG placed by `img` is drawn: the whole picture at the
/// scale of the box over the crop, with the box in page units times `scale`.
/// `None` when the crop has no area.
fn svg_size(img: &ImagePlacement, scale: f32) -> Option<(u32, u32)> {
    let (iw, ih) = (img.image().width() as f32, img.image().height() as f32);
    let (cw, ch) = img.crop().map_or((iw, ih), |c| (c.width, c.height));
    if cw <= 0.0 || ch <= 0.0 {
        return None;
    }
    let whole = |shown: f32, all: f32, cut: f32| (shown * all / cut).round().max(1.0) as u32;
    // 置く位置の端数で大きさが変わらないように、丸める前の箱から決める。敷き詰めは 1 枚の大きさ。
    let placed = img.effects().tile.map_or(img.rect(), |tile| tile.rect);
    Some((
        whole(placed.width * scale, iw, cw),
        whole(placed.height * scale, ih, ch),
    ))
}

/// 覚えに持つ画素の大きさ。SVG は描く大きさ（[`svg_size`]）。ほかの画像は、描く大きさ以上の
/// 一番小さい段（元の 1/2・1/4・1/8）で、`None` は元の大きさ。段にするのは、拡大率が変わる
/// たびに展開し直さないため。描画と先読みで同じ値になる。
fn cache_size(img: &ImagePlacement, scale: f32) -> Option<(u32, u32)> {
    let image = img.image();
    let need = svg_size(img, scale)?;
    if image.is_scalable() {
        return Some(need);
    }
    (1..=images::SMALLEST_STEP)
        .rev()
        .map(|step| images::step_size(image, step))
        .find(|&(width, height)| width >= need.0 && height >= need.1)
}

fn draw_image(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    img: &ImagePlacement,
    images: &mut ImageCache,
) -> std::result::Result<(), ErrorKind> {
    // object-fit crop: draw only the crop rectangle of the
    // source, scaled to the placement box.
    let (iw, ih) = (img.image().width() as f32, img.image().height() as f32);
    let (cx, cy, cw, ch) = match img.crop() {
        Some(c) => (c.x, c.y, c.width, c.height),
        None => (0.0, 0.0, iw, ih),
    };
    if cw <= 0.0 || ch <= 0.0 {
        return Ok(());
    }
    // Round the four edges to whole device pixels first. Two images that meet at
    // a fractional position (a spread cut in the middle of a pixel) would
    // otherwise both be half transparent along the shared edge, and the
    // background would show through as a line. A box thinner than a pixel
    // keeps one pixel.
    let left = img.rect().x.round();
    let top = img.rect().y.round();
    let right = (img.rect().x + img.rect().width).round().max(left + 1.0);
    let bottom = (img.rect().y + img.rect().height).round().max(top + 1.0);
    let (width, height) = (right - left, bottom - top);
    let tile = img.effects().tile.map(|tile| sample::Tile {
        start: (img.rect().x + tile.rect.x, img.rect().y + tile.rect.y),
        size: (tile.rect.width, tile.rect.height),
        step: (tile.step_x, tile.step_y),
    });
    let size = cache_size(img, 1.0);
    let src = images.get(img.image(), size)?;
    let asked = size.filter(|_| img.image().is_scalable());
    if asked.is_some_and(|(w, h)| src.width() < w || src.height() < h) {
        images.shrunk += 1;
    }
    let Some(source) = sample::Source::of(&src) else {
        return Err(ErrorKind::InvalidInput);
    };
    // The crop is in pixels of the image at its own size. A step of a raster
    // image is exactly a half, a quarter or an eighth of it, the last pixel of
    // an odd side covering less.
    let (fx, fy) = match images::step_of(img.image(), &src) {
        Some(step) => (step, step),
        None => (src.width() as f32 / iw, src.height() as f32 / ih),
    };
    let span = |start: f32, length: f32, factor: f32| sample::Span {
        start: start * factor,
        length: length * factor,
    };
    let crop = (span(cx, cw, fx), span(cy, ch, fy));
    let pixelated = img.image_rendering() == ImageRendering::Pixelated;
    let cancel = images.cancel.as_ref();
    match tile {
        Some(tile) => sample::draw_tiled(
            pixmap,
            source,
            (left, top, width, height),
            tile,
            crop,
            pixelated,
            cancel,
        ),
        None => sample::draw(
            pixmap,
            source,
            (left, top, width, height),
            crop,
            pixelated,
            cancel,
        ),
    }
    Ok(())
}

/// Composite an RGBA colour glyph (emoji) over the pixmap.
#[allow(clippy::too_many_arguments)]
fn blit_color(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    rgba: &[u8],
    w: u32,
    h: u32,
    ox: i32,
    oy: i32,
    rotate: Quarter,
) {
    let size = (pixmap.width(), pixmap.height());
    let Some(part) = Overlap::of(size, (w, h), (ox, oy), rotate) else {
        return;
    };
    part.rows(pixmap.pixels_mut(), |row, from, step| {
        let mut at = from;
        for p in row {
            // Pixels past the end of a short image are not drawn.
            if let Some(px) = rgba.get(at * 4..at * 4 + 4) {
                let a = u32::from(px[3]);
                if a != 0 {
                    over(p, [px[0], px[1], px[2]], a);
                }
            }
            at = at.wrapping_add_signed(step);
        }
    });
}

// ---------- Effects: shadow / filter / clip / transform / blend ----------
//
// Items carrying effects are rasterised into a cropped
// offscreen layer, processed there, and composited onto the
// page. This keeps the base painters simple and gives every
// effect the same semantics for glyphs, rects and images.

use hayate_kumihan::display::{ClipPath, FilterFn, Gradient, GradientKind, Transform};

/// The box of a piece in device pixels. A glyph still has its place in page
/// units (see [`scaled_piece`]), so its box is multiplied here.
fn item_box(piece: &Piece<'_>, scale: f32) -> (f32, f32, f32, f32) {
    match piece {
        Piece::Glyph(g, _) => {
            let b = g.cell();
            let em = g.font_size();
            let (width, height) = (b.width.max(em), b.height.max(em));
            // 回した字は、まっすぐな字の箱をマスごと回した箱。マスより広げる側も一緒に回る。
            let (x, y) = match g.orientation() {
                GlyphOrientation::TurnedRight => (b.x + b.width - width, b.y),
                GlyphOrientation::TurnedLeft => (b.x, b.y + b.height - height),
                _ => (b.x, b.y),
            };
            (x * scale, y * scale, width * scale, height * scale)
        }
        Piece::Rect(r) => {
            let b = r.rect();
            (b.x, b.y, b.width, b.height)
        }
        Piece::Image(img) => {
            let b = img.rect();
            (b.x, b.y, b.width, b.height)
        }
    }
}

fn scale_shadow(shadow: &mut Shadow, scale: f32) {
    shadow.dx *= scale;
    shadow.dy *= scale;
    shadow.blur *= scale;
    shadow.spread *= scale;
}

fn scale_clip_coord(coord: &mut ClipCoord, scale: f32) {
    if !coord.percent {
        coord.value *= scale;
    }
}

/// The decorations in device pixels: every length is multiplied by `scale`
/// (offsets, blur and spread radii, the translation of a `transform`, the
/// lengths of a clip shape). Gradients and masks are laid over the item box
/// as fractions, and the colour filters have no length, so they stay.
fn scale_effects(effects: &DisplayEffects, scale: f32) -> DisplayEffects {
    let mut out = effects.clone();
    for shadow in &mut out.shadow {
        scale_shadow(shadow, scale);
    }
    let scaled = |r: Rect| Rect::new(r.x * scale, r.y * scale, r.width * scale, r.height * scale);
    out.reference_box = out.reference_box.map(scaled);
    if let Some(tile) = &mut out.tile {
        tile.rect = scaled(tile.rect);
        tile.step_x = tile.step_x.map(|step| step * scale);
        tile.step_y = tile.step_y.map(|step| step * scale);
    }
    if let Some(transform) = &mut out.transform {
        transform.0[4] *= scale;
        transform.0[5] *= scale;
    }
    if let Some(clip) = &mut out.clip {
        match clip {
            ClipPath::Inset {
                top,
                right,
                bottom,
                left,
                radius,
            } => {
                for coord in [top, right, bottom, left] {
                    scale_clip_coord(coord, scale);
                }
                *radius *= scale;
            }
            ClipPath::Circle { radius, cx, cy } => {
                for coord in [radius, cx, cy] {
                    scale_clip_coord(coord, scale);
                }
            }
            ClipPath::Ellipse { rx, ry, cx, cy } => {
                for coord in [rx, ry, cx, cy] {
                    scale_clip_coord(coord, scale);
                }
            }
            ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points) => {
                for (x, y) in points {
                    scale_clip_coord(x, scale);
                    scale_clip_coord(y, scale);
                }
            }
            ClipPath::PageRect { x, y, w, h } => {
                for v in [x, y, w, h] {
                    *v *= scale;
                }
            }
            _ => {}
        }
    }
    for filter in out.filter.iter_mut().chain(out.backdrop_filter.iter_mut()) {
        match filter {
            FilterFn::Blur(radius) => *radius *= scale,
            FilterFn::DropShadow(shadow) => scale_shadow(shadow, scale),
            _ => {}
        }
    }
    out
}

/// How many times the page the gradients and tiles of one page may cover.
const LAYER_COVER: u64 = 64;

/// The most pixels of one tile of a gradient that are kept to be copied.
const KEPT_TILE: usize = 64 * 64;

/// What the renderer draws at a time: one glyph, a rectangle or an image.
/// A copy of the decorations or of the item is made only when the scale or the
/// place of the sheet changes what is in it.
enum Piece<'a> {
    Glyph(Glyph<'a>, Option<Box<DisplayEffects>>),
    Rect(RectPlacement),
    Image(Cow<'a, ImagePlacement>),
}

/// A step through a page with layers. The markers are kept apart from
/// [`Piece`] so that the drawing of a page without layers knows nothing of
/// them.
enum Step<'a> {
    Piece(Piece<'a>),
    /// The start of a layer; see `layers.rs`.
    Push(Layer<'a>),
    /// The end of the innermost layer.
    Pop,
}

impl Piece<'_> {
    fn effects(&self) -> &DisplayEffects {
        match self {
            Piece::Glyph(g, own) => own.as_deref().unwrap_or(g.effects()),
            Piece::Rect(r) => r.effects(),
            Piece::Image(img) => img.effects(),
        }
    }
}

/// The pieces of a page without layers, in painting order. Written out as one
/// loop rather than with `flat_map`, which costs more for every glyph.
fn pieces(page: &Page) -> impl Iterator<Item = Piece<'_>> + Clone {
    let mut items = page.items();
    let mut glyphs = None;
    std::iter::from_fn(move || loop {
        if let Some(glyph) = glyphs.as_mut().and_then(Iterator::next) {
            return Some(Piece::Glyph(glyph, None));
        }
        match items.next()? {
            Item::Glyphs(run) => glyphs = Some(run.glyphs()),
            Item::Rect(r) => return Some(Piece::Rect(r.to_placement())),
            Item::Image(img) => return Some(Piece::Image(Cow::Borrowed(img))),
            // A kind of item this renderer does not know is not drawn.
            _ => {}
        }
    })
}

/// The pieces of a page with layers, with where each layer starts and ends.
fn steps(page: &Page) -> impl Iterator<Item = Step<'_>> {
    let mut items = page.items();
    let mut glyphs = None;
    std::iter::from_fn(move || loop {
        if let Some(glyph) = glyphs.as_mut().and_then(Iterator::next) {
            return Some(Step::Piece(Piece::Glyph(glyph, None)));
        }
        let piece = match items.next()? {
            Item::Glyphs(run) => {
                glyphs = Some(run.glyphs());
                continue;
            }
            Item::Rect(r) => Piece::Rect(r.to_placement()),
            Item::Image(img) => Piece::Image(Cow::Borrowed(img)),
            Item::PushLayer(layer) => return Some(Step::Push(layer)),
            Item::PopLayer => return Some(Step::Pop),
            // A kind of item this renderer does not know is not drawn.
            _ => continue,
        };
        return Some(Step::Piece(piece));
    })
}

/// The piece in device pixels, for a scale other than 1.
///
/// A rectangle and an image have their rectangle, corner radii and effects
/// multiplied by `scale`. A glyph is **not** moved: its place stays in page
/// units, because the glyph's image and its position come from
/// `Fonts::glyph_image(glyph, scale)` and `Glyph::image_position`, which apply
/// the scale themselves. Only its effects are multiplied.
fn scaled_piece(piece: Piece<'_>, scale: f32) -> Piece<'_> {
    let scaled_rect =
        |r: Rect| Rect::new(r.x * scale, r.y * scale, r.width * scale, r.height * scale);
    match piece {
        Piece::Glyph(g, _) => {
            // 線だけの字は写さない（線の太さは `glyph_stroke_image` が倍率を掛ける）。
            let e = g.effects();
            let has_lengths = !e.shadow.is_empty()
                || e.transform.is_some()
                || e.clip.is_some()
                || !e.filter.is_empty()
                || !e.backdrop_filter.is_empty();
            let own = has_lengths.then(|| Box::new(scale_effects(e, scale)));
            Piece::Glyph(g, own)
        }
        Piece::Rect(r) => {
            let radii = r.corner_radii().map(|radius| radius * scale);
            let rect = scaled_rect(r.rect());
            let mut r = r.with_rect(rect).with_corner_radii(radii);
            if !r.effects().is_empty() {
                let effects = scale_effects(r.effects(), scale);
                *r.effects_mut() = effects;
            }
            Piece::Rect(r)
        }
        Piece::Image(img) => {
            let rect = scaled_rect(img.rect());
            let radii = img.corner_radii().map(|radius| radius * scale);
            let mut img = img.into_owned().with_rect(rect).with_corner_radii(radii);
            if !img.effects().is_empty() {
                let effects = scale_effects(img.effects(), scale);
                *img.effects_mut() = effects;
            }
            Piece::Image(Cow::Owned(img))
        }
    }
}

/// The piece in the pixels of a pixmap whose top-left corner is `origin`.
fn placed_piece(piece: Piece<'_>, scale: f32, origin: (i64, i64)) -> Piece<'_> {
    let piece = if scale == 1.0 {
        piece
    } else {
        scaled_piece(piece, scale)
    };
    if origin == (0, 0) {
        piece
    } else {
        move_piece(piece, -(origin.0 as f32), -(origin.1 as f32), scale)
    }
}

/// 点がすべて箱に対する割合の多角形の切り抜きか。
fn has_share_polygon(clip: &Option<ClipPath>) -> bool {
    matches!(
        clip,
        Some(ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points))
            if points.iter().all(|(x, y)| x.percent && y.percent)
    )
}

/// 多角形の中を塗った、`(cw, ch)` の大きさの覆い。左上は紙面の `origin`。`box` は多角形の
/// 割合の点が指す箱（x、y、幅、高さ）。点が足りないか、覆いを作れなければ `None`。
fn polygon_coverage(
    points: &[(ClipCoord, ClipCoord)],
    rule: tiny_skia::FillRule,
    (bx, by, bw, bh): (f32, f32, f32, f32),
    origin: (f32, f32),
    transform: tiny_skia::Transform,
    (cw, ch): (usize, usize),
) -> Option<tiny_skia::Mask> {
    if points.len() < 3 {
        return None;
    }
    let mut path = tiny_skia::PathBuilder::new();
    for (i, (a, b)) in points.iter().enumerate() {
        let (x, y) = (bx + a.resolve(bw) - origin.0, by + b.resolve(bh) - origin.1);
        if i == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
    path.close();
    let mut mask = tiny_skia::Mask::new(u32::try_from(cw).ok()?, u32::try_from(ch).ok()?)?;
    mask.fill_path(&path.finish()?, rule, true, transform);
    Some(mask)
}

/// 角の丸い長方形（x、y、幅、高さは覆いの中の位置）の中を塗った、`(cw, ch)` の大きさの覆い。
/// 幅か高さが無いか、覆いを作れなければ `None`。
fn rounded_coverage(
    (x, y, w, h): (f32, f32, f32, f32),
    radius: f32,
    transform: tiny_skia::Transform,
    (cw, ch): (usize, usize),
) -> Option<tiny_skia::Mask> {
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let path = rounded_rect_path(x, y, w, h, [radius; 4])?;
    let mut mask = tiny_skia::Mask::new(u32::try_from(cw).ok()?, u32::try_from(ch).ok()?)?;
    mask.fill_path(&path, tiny_skia::FillRule::Winding, true, transform);
    Some(mask)
}

/// How much of 255 a mask pixel leaves: its alpha, and with
/// `mask-mode: luminance` its brightness times its alpha. `rgb` is not
/// multiplied by the alpha.
fn mask_share(luminance: bool, [r, g, b, a]: [u8; 4]) -> u32 {
    if luminance {
        brightness([r, g, b]) * u32::from(a) / 255
    } else {
        u32::from(a)
    }
}

/// [`mask_share`] for a pixel of a stretched mask image, whose colors are
/// multiplied by the alpha already.
fn premultiplied_mask_share(luminance: bool, [r, g, b, a]: [u8; 4]) -> u32 {
    if luminance {
        brightness([r, g, b])
    } else {
        u32::from(a)
    }
}

fn brightness([r, g, b]: [u8; 3]) -> u32 {
    (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000
}

type ItemEffects = (
    Vec<Shadow>,
    Option<Transform>,
    Option<ClipPath>,
    Vec<FilterFn>,
    Option<BlendMode>,
    Option<hayate_kumihan::display::Gradient>,
    Option<ImageHandle>,
);

/// The stroke of a glyph that has no other effect (so that it can be drawn in
/// two passes with its neighbours).
fn line_only(piece: &Piece<'_>) -> Option<hayate_kumihan::display::TextStroke> {
    let Piece::Glyph(..) = piece else {
        return None;
    };
    let e = piece.effects();
    let plain = e.shadow.is_empty()
        && e.transform.is_none()
        && e.clip.is_none()
        && e.filter.is_empty()
        && e.mask.is_none()
        && e.mask_image.is_none();
    e.stroke.filter(|_| plain)
}

/// The least a glyph is taken to reach past its cell, in ems.
const GLYPH_REACH_EMS: f32 = 3.0;

/// The slant of [`GlyphFlags::FAKE_ITALIC`](hayate_kumihan::GlyphFlags), rounded
/// up.
const ITALIC_SHEAR: f32 = 0.25;

/// How far the glyphs of a face can reach, from what the face states.
#[derive(Clone, Copy, Debug)]
struct FaceReach {
    /// Past the cell to any side, in ems.
    ems: f32,
    /// What the slant adds to it, in ems.
    italic: f32,
}

impl FaceReach {
    /// From the box of [`Fonts::font_bounds`]: the farthest of its sides from
    /// the origin, and one em for the place of the origin in the cell.
    fn of(bounds: Rect) -> Self {
        let up_down = bounds.y.abs().max((bounds.y + bounds.height).abs());
        let across = bounds.x.abs().max((bounds.x + bounds.width).abs());
        Self {
            ems: (across.max(up_down) + 1.0).max(GLYPH_REACH_EMS),
            italic: ITALIC_SHEAR * up_down,
        }
    }

    /// How far `g` can go past each side of its cell, in page units.
    #[inline]
    fn past_cell(&self, g: &Glyph<'_>) -> f32 {
        let italic = if g.flags().contains(GlyphFlags::FAKE_ITALIC) {
            self.italic
        } else {
            0.0
        };
        let line = g.effects().stroke.map_or(0.0, |line| line.width / 2.0);
        let offset = g.offset();
        (self.ems + italic) * g.font_size() + line + offset.x.abs().max(offset.y.abs())
    }
}

/// What [`Renderer::far_glyph`] counts on: the image of a glyph lies within its
/// reach. Looked at in the tests of this crate, which draw the test fonts.
#[cfg(test)]
fn assert_within_reach(fonts: Option<&Fonts>, piece: &Piece<'_>, scale: f32, image: Area) {
    let (Piece::Glyph(g, _), Some(fonts)) = (piece, fonts) else {
        return;
    };
    let Some(face) = fonts.font_bounds(g.font()).map(FaceReach::of) else {
        return;
    };
    if image.is_empty() {
        return;
    }
    let reach = face.past_cell(g);
    let cell = g.cell();
    // One more pixel than `far_glyph` takes: an area is widened by one.
    let held = Area::around(
        (cell.x - reach) * scale - 2.0,
        (cell.y - reach) * scale - 2.0,
        (cell.x + cell.width + reach) * scale + 2.0,
        (cell.y + cell.height + reach) * scale + 2.0,
    );
    assert_eq!(
        image.intersection(held),
        image,
        "a glyph goes past its reach: {cell:?} {reach}"
    );
}

impl Renderer {
    /// The reach of the face of a glyph.
    fn face_of(&mut self, fonts: Option<&Fonts>, piece: &Piece<'_>) -> Option<FaceReach> {
        match (piece, fonts) {
            (Piece::Glyph(g, _), Some(fonts)) => self.face_reach(fonts, g.font()),
            _ => None,
        }
    }

    /// How far the glyphs of the face `id` can reach, if the face says.
    #[inline]
    fn face_reach(&mut self, fonts: &Fonts, id: FontId) -> Option<FaceReach> {
        // A face is asked once in a drawing. The glyph before is most often of
        // the same face.
        match self.reaches.get(self.reach_at) {
            Some(known) if known.0 == id => known.1,
            _ => match self.reaches.iter().position(|known| known.0 == id) {
                Some(at) => {
                    self.reach_at = at;
                    self.reaches[at].1
                }
                None => {
                    let face = fonts.font_bounds(id).map(FaceReach::of);
                    self.reach_at = self.reaches.len();
                    self.reaches.push((id, face));
                    face
                }
            },
        }
    }

    /// Whether `piece` is a glyph so far from the wanted part of the sheet that
    /// its image need not be looked up. The piece is placed already.
    #[inline]
    fn far_glyph(
        &mut self,
        fonts: Option<&Fonts>,
        piece: &Piece<'_>,
        scale: f32,
        drawn: Option<Area>,
    ) -> bool {
        let (Piece::Glyph(g, _), Some(drawn), Some(fonts)) = (piece, drawn, fonts) else {
            return false;
        };
        let id = g.font();
        self.no_box != Some(id) && self.far_from(fonts, g, id, scale, drawn)
    }

    /// [`Renderer::far_glyph`] of a glyph of a face that may give a box.
    #[inline(never)]
    fn far_from(
        &mut self,
        fonts: &Fonts,
        g: &Glyph<'_>,
        id: FontId,
        scale: f32,
        drawn: Area,
    ) -> bool {
        let Some(face) = self.face_reach(fonts, id) else {
            self.no_box = Some(id);
            return false;
        };
        let reach = face.past_cell(g);
        let cell = g.cell();
        // Two device pixels for hinting, rounding and the smoothing of edges,
        // which do not shrink with the size of the text.
        (cell.x - reach) * scale - 2.0 >= drawn.x1 as f32
            || (cell.x + cell.width + reach) * scale + 2.0 <= drawn.x0 as f32
            || (cell.y - reach) * scale - 2.0 >= drawn.y1 as f32
            || (cell.y + cell.height + reach) * scale + 2.0 <= drawn.y0 as f32
    }
}

/// The two passes of a run of lined glyphs, in order.
fn stroke_parts(stroke: hayate_kumihan::display::TextStroke) -> [Part; 2] {
    if stroke.order == StrokeOrder::BelowFill {
        [Part::Line, Part::Fill]
    } else {
        [Part::Fill, Part::Line]
    }
}

fn item_effects(piece: &Piece<'_>) -> ItemEffects {
    let e = piece.effects();
    // Only rectangles and images carry a blend mode on the page.
    let blend = match piece {
        Piece::Glyph(..) => None,
        _ => e.blend_mode,
    };
    (
        e.shadow.clone(),
        e.transform,
        e.clip.clone(),
        e.filter.clone(),
        blend,
        e.mask.clone(),
        e.mask_image.clone(),
    )
}

/// Move a piece by `dx` and `dy` device pixels, to draw it (a glyph's place is
/// in page units, so it moves by those divided by `scale`). A clip shape given
/// in page coordinates stays: drawing the piece does not read it.
fn shift_piece<'a>(piece: &'a Piece<'_>, dx: f32, dy: f32, scale: f32) -> Piece<'a> {
    let moved = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.width, r.height);
    match piece {
        Piece::Glyph(g, own) => Piece::Glyph(g.translated(dx / scale, dy / scale), own.clone()),
        Piece::Rect(r) => {
            let rect = moved(r.rect());
            Piece::Rect(r.clone().with_rect(rect))
        }
        Piece::Image(img) => {
            let rect = moved(img.rect());
            Piece::Image(Cow::Owned(img.as_ref().clone().with_rect(rect)))
        }
    }
}

/// Move the corner of a page-space clip rectangle.
fn move_clip(clip: &mut Option<ClipPath>, dx: f32, dy: f32) {
    if let Some(ClipPath::PageRect { x, y, .. }) = clip {
        *x += dx;
        *y += dy;
    }
}

/// [`shift_piece`], for a piece that is then drawn with its effects: a clip
/// shape given in page coordinates moves with it. A glyph moves in page units
/// while its clip is in device pixels (see `scaled_piece`), so the clip takes
/// the move in two steps.
fn move_piece(piece: Piece<'_>, dx: f32, dy: f32, scale: f32) -> Piece<'_> {
    let page_clip = matches!(piece.effects().clip, Some(ClipPath::PageRect { .. }));
    let moved = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.width, r.height);
    match piece {
        Piece::Glyph(g, mut own) => {
            if page_clip {
                let effects = own.get_or_insert_with(|| Box::new(g.effects().clone()));
                move_clip(&mut effects.clip, dx / scale, dy / scale);
                move_clip(&mut effects.clip, dx - dx / scale, dy - dy / scale);
            }
            Piece::Glyph(g.translated(dx / scale, dy / scale), own)
        }
        Piece::Rect(r) => {
            let rect = moved(r.rect());
            let mut r = r.with_rect(rect);
            if page_clip {
                move_clip(&mut r.effects_mut().clip, dx, dy);
            }
            Piece::Rect(r)
        }
        Piece::Image(img) => {
            let rect = moved(img.rect());
            let mut img = img.into_owned().with_rect(rect);
            if page_clip {
                move_clip(&mut img.effects_mut().clip, dx, dy);
            }
            Piece::Image(Cow::Owned(img))
        }
    }
}

/// The pixels of `area` of a layer (which holds it), in straight RGBA.
fn layer_pixels(pixmap: &tiny_skia::Pixmap, area: Area) -> Vec<[u8; 4]> {
    let stride = pixmap.width() as usize;
    let (x0, x1) = (area.x0 as usize, area.x1 as usize);
    let mut pixels = Vec::with_capacity((x1 - x0) * (area.y1 - area.y0) as usize);
    for y in area.y0 as usize..area.y1 as usize {
        let row = &pixmap.pixels()[y * stride + x0..y * stride + x1];
        pixels.extend(row.iter().map(|p| {
            let a = p.alpha();
            if a == 0 {
                [0, 0, 0, 0]
            } else {
                // Un-premultiply.
                let f = |c: u8| ((u32::from(c) * 255) / u32::from(a)).min(255) as u8;
                [f(p.red()), f(p.green()), f(p.blue()), a]
            }
        }));
    }
    pixels
}

/// Put `src` over `dst`, both in straight RGBA. The colour is weighted by what
/// each of them covers, so a half transparent `src` over nothing keeps its colour.
fn over_straight(dst: &mut [u8; 4], src: [u8; 4]) {
    let a = u32::from(src[3]);
    if a == 0 {
        return;
    }
    let under = u32::from(dst[3]) * (255 - a);
    let out = a * 255 + under;
    for c in 0..3 {
        dst[c] = ((u32::from(src[c]) * a * 255 + u32::from(dst[c]) * under) / out) as u8;
    }
    dst[3] = (out / 255) as u8;
}

/// The box radius that spreads a shadow, or 0.
fn spread_radius(shadow: &Shadow) -> usize {
    if shadow.spread > 0.5 {
        shadow.spread.round() as usize
    } else {
        0
    }
}

/// The box radius that blurs a shadow, or 0.
fn shadow_blur_radius(shadow: &Shadow) -> usize {
    if shadow.blur > 0.5 {
        (shadow.blur / 2.0).round().max(1.0) as usize
    } else {
        0
    }
}

/// The box radius of `filter: blur()`.
fn filter_blur_radius(blur: f32) -> usize {
    (blur / 2.0).round().max(1.0) as usize
}

/// No layer is longer than this, so no reach past it says anything more.
const MAX_REACH: i64 = 8192;

/// How far to each side [`box_blur`] reads: it makes two passes each way.
fn blur_reach(radius: usize) -> i64 {
    2 * i64::try_from(radius).unwrap_or(MAX_REACH).min(MAX_REACH)
}

/// How far, across and down, a pixel of the finished layer reads from the
/// pixels of the item: the shifts and blurs of the shadows, then the blurs
/// of the item. An inset shadow changes the item that the shadows after it
/// read, so those add up. The item's blur comes after the shadows and reads
/// only the item, so adding it too asks for more than is read, never less.
fn effect_reach(shadows: &[Shadow], filters: &[FilterFn]) -> (i64, i64) {
    let item: i64 = filters
        .iter()
        .filter_map(|filter| match filter {
            FilterFn::Blur(radius) => Some(blur_reach(filter_blur_radius(*radius))),
            _ => None,
        })
        .sum();
    let (mut inset, mut outset) = ((0, 0), (0, 0));
    for shadow in shadows {
        let blurs = blur_reach(spread_radius(shadow)) + blur_reach(shadow_blur_radius(shadow));
        let shift = |d: f32| i64::from((d.round() as i32).unsigned_abs()).min(MAX_REACH);
        let (x, y) = (shift(shadow.dx) + blurs, shift(shadow.dy) + blurs);
        if shadow.inset {
            inset = (inset.0 + x, inset.1 + y);
        } else {
            outset = (x.max(outset.0), y.max(outset.1));
        }
    }
    (
        (item + inset.0 + outset.0).min(MAX_REACH),
        (item + inset.1 + outset.1).min(MAX_REACH),
    )
}

/// Blur `pixels` (straight RGBA, `w` × `h`) with two box passes in each
/// direction, which approximates a Gaussian well enough for shadows and
/// `filter: blur()`.
///
/// The cost is `w × h`, whatever the radius: every window is the previous one
/// with one pixel added and one taken away, and the sums are integers, so the
/// result is the same as adding up each window afresh. A radius of `max(w, h)`
/// or more already averages whole lines, so it is not read any larger.
/// 止める印が立ったら、途中でやめる（中身は使わない）。
fn box_blur(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    radius: usize,
    cancel: Option<&CancelToken>,
) {
    if radius == 0 || w == 0 || h == 0 || pixels.len() < w * h {
        return;
    }
    let stride = w.max(h);
    // これより大きい半径は同じ結果になる。下の足し算と掛け算があふれないように切る。
    let radius = radius.min(stride);
    let mut buf = vec![[0u8; 4]; 2 * stride];
    let h_recips = BlurRecips::new(w, radius);
    let v_recips = BlurRecips::new(h, radius);
    // 透明な行・列を飛ばせる条件:
    // 1 行または 1 列のすべての画素で alpha == 0 のとき、乗算済みの和はすべての窓で
    // [0, 0, 0, 0] になり、出力はすべての画素が [0, 0, 0, 0] になる。
    // 元の画素がすでにすべて [0, 0, 0, 0] なら、書き込みも計算もせずに飛ばしても結果が同じ。
    // alpha == 0 でも RGB に 0 以外が残る画素がある行だけは 1 回目の横パスで [0, 0, 0, 0] に
    // そろえる。これにより 1 回目の横パス以降は、画像全体で alpha == 0 の画素が必ず
    // [0, 0, 0, 0] になるため、縦パスと 2 回目のパスでは alpha == 0 だけの行・列や、
    // 非ゼロの行から半径を超えて離れた行をそのまま飛ばしても結果が一致する。
    let mut active_rows = 0..h;
    // Two separable passes.
    for _ in 0..2 {
        let mut row_min = h;
        let mut row_max = 0usize;
        for y in active_rows.clone() {
            if y % 64 == 0 && stopped(cancel) {
                return;
            }
            let row = &mut pixels[y * w..(y + 1) * w];
            let (or_all, and_all) = scan_line_alpha(row);
            if or_all == 0 {
                continue;
            }
            if or_all.to_ne_bytes()[3] == 0 {
                row.fill([0, 0, 0, 0]);
                continue;
            }
            row_min = row_min.min(y);
            row_max = row_max.max(y + 1);
            if and_all.to_ne_bytes()[3] == 255 && w <= BLUR_MAX_RECIP_COUNT as usize {
                buf[..w].copy_from_slice(row);
                blur_line_opaque(&buf[..w], row, radius, &h_recips);
            } else {
                premul_slice(row, &mut buf[..w]);
                blur_line_premul(&buf[..w], row, radius, &h_recips);
            }
        }
        if row_min >= row_max {
            return;
        }
        let v_lo = row_min.saturating_sub(radius);
        let v_hi = (row_max + radius).min(h);
        if !blur_vertical_pass(
            pixels,
            w,
            h,
            radius,
            row_min..row_max,
            v_lo..v_hi,
            &v_recips,
            &mut buf,
            cancel,
        ) {
            return;
        }
        active_rows = v_lo..v_hi;
    }
}

/// 縦パスでまとめて処理する列数。キャッシュライン（64 B = 16 画素）の半分ずつ読む。
const V_BATCH: usize = 8;

#[allow(clippy::too_many_arguments)]
fn blur_vertical_pass(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    radius: usize,
    row_range: std::ops::Range<usize>,
    v_range: std::ops::Range<usize>,
    recips: &BlurRecips,
    buf: &mut [[u8; 4]],
    cancel: Option<&CancelToken>,
) -> bool {
    let full_rows = row_range.start == 0 && row_range.end == h;
    let can_batch =
        2 * radius < h && h <= BLUR_MAX_RECIP_COUNT as usize && V_BATCH * (radius + 1) <= buf.len();
    let mut x = 0usize;
    if can_batch {
        while x + V_BATCH <= w {
            if x % 64 == 0 && stopped(cancel) {
                return false;
            }
            let (or_all, and_all) = scan_strip_alpha(pixels, w, x, row_range.clone(), full_rows);
            if or_all != 0 {
                if and_all.to_ne_bytes()[3] == 255 {
                    blur_v_strip_opaque(pixels, w, h, x, radius, recips, buf);
                } else {
                    blur_v_strip_alpha(
                        pixels,
                        w,
                        h,
                        x,
                        radius,
                        row_range.clone(),
                        v_range.clone(),
                        recips,
                        buf,
                    );
                }
            }
            x += V_BATCH;
        }
    }
    blur_vertical_tail(
        pixels, w, h, x, radius, row_range, v_range, recips, buf, cancel,
    )
}

fn scan_strip_alpha(
    pixels: &[[u8; 4]],
    w: usize,
    x: usize,
    rows: std::ops::Range<usize>,
    full_rows: bool,
) -> (u32, u32) {
    let mut or_all = 0u32;
    let mut and_all = if full_rows { u32::MAX } else { 0u32 };
    for y in rows {
        for &p in &pixels[y * w + x..y * w + x + V_BATCH] {
            let v = u32::from_ne_bytes(p);
            or_all |= v;
            and_all &= v;
        }
    }
    (or_all, and_all)
}

#[allow(clippy::too_many_arguments)]
fn blur_vertical_tail(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    start_x: usize,
    radius: usize,
    row_range: std::ops::Range<usize>,
    v_range: std::ops::Range<usize>,
    recips: &BlurRecips,
    buf: &mut [[u8; 4]],
    cancel: Option<&CancelToken>,
) -> bool {
    let (src, rest) = buf.split_at_mut(h);
    let out = &mut rest[..h];
    let full_rows = row_range.start == 0 && row_range.end == h;
    for x in start_x..w {
        if x % 64 == 0 && stopped(cancel) {
            return false;
        }
        let mut or_all = 0u32;
        let mut and_all = if full_rows { u32::MAX } else { 0u32 };
        for y in row_range.clone() {
            let p = pixels[y * w + x];
            let v = u32::from_ne_bytes(p);
            or_all |= v;
            and_all &= v;
            src[y] = p;
        }
        if or_all == 0 {
            continue;
        }
        if and_all.to_ne_bytes()[3] == 255 && h <= BLUR_MAX_RECIP_COUNT as usize {
            blur_line_opaque(src, out, radius, recips);
            for (y, &p) in out.iter().enumerate() {
                pixels[y * w + x] = p;
            }
        } else {
            src[..row_range.start].fill([0, 0, 0, 0]);
            src[row_range.end..h].fill([0, 0, 0, 0]);
            for p in &mut src[row_range.clone()] {
                *p = blur_premul(*p);
            }
            blur_line_premul(src, out, radius, recips);
            for y in v_range.clone() {
                pixels[y * w + x] = out[y];
            }
        }
    }
    true
}

fn blur_v_strip_opaque(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    x: usize,
    radius: usize,
    recips: &BlurRecips,
    ring: &mut [[u8; 4]],
) {
    const B: usize = V_BATCH;
    let ring_len = radius + 1;
    let mut sums = [[0u32; 3]; B];
    for y in 0..=radius {
        for (s, &p) in sums.iter_mut().zip(&pixels[y * w + x..y * w + x + B]) {
            s[0] += u32::from(p[0]);
            s[1] += u32::from(p[1]);
            s[2] += u32::from(p[2]);
        }
    }
    let r0 = recips.get((radius + 1) as u32);
    for (dst, &s) in ring[..B].iter_mut().zip(&sums) {
        *dst = blur_finish_opaque(s, r0);
    }
    for y in 1..=radius {
        let enter = &pixels[(y + radius) * w + x..(y + radius) * w + x + B];
        let r = recips.get((y + radius + 1) as u32);
        let dst = &mut ring[y * B..(y + 1) * B];
        for ((s, &e), d) in sums.iter_mut().zip(enter).zip(dst) {
            s[0] += u32::from(e[0]);
            s[1] += u32::from(e[1]);
            s[2] += u32::from(e[2]);
            *d = blur_finish_opaque(*s, r);
        }
    }
    let full_recip = recips.max_recip;
    let mut slot = 0usize;
    for y in (radius + 1)..(h - radius) {
        let leave_y = y - radius - 1;
        let mut leave_px = [[0u8; 4]; B];
        leave_px.copy_from_slice(&pixels[leave_y * w + x..leave_y * w + x + B]);
        pixels[leave_y * w + x..leave_y * w + x + B]
            .copy_from_slice(&ring[slot * B..(slot + 1) * B]);
        let enter = &pixels[(y + radius) * w + x..(y + radius) * w + x + B];
        let dst = &mut ring[slot * B..(slot + 1) * B];
        for (((s, &e), &l), d) in sums.iter_mut().zip(enter).zip(&leave_px).zip(dst) {
            s[0] = s[0] + u32::from(e[0]) - u32::from(l[0]);
            s[1] = s[1] + u32::from(e[1]) - u32::from(l[1]);
            s[2] = s[2] + u32::from(e[2]) - u32::from(l[2]);
            *d = blur_finish_opaque(*s, full_recip);
        }
        slot = if slot + 1 == ring_len { 0 } else { slot + 1 };
    }
    for y in (h - radius)..h {
        let leave_y = y - radius - 1;
        let mut leave_px = [[0u8; 4]; B];
        leave_px.copy_from_slice(&pixels[leave_y * w + x..leave_y * w + x + B]);
        pixels[leave_y * w + x..leave_y * w + x + B]
            .copy_from_slice(&ring[slot * B..(slot + 1) * B]);
        let r = recips.get((h - y + radius) as u32);
        let dst = &mut ring[slot * B..(slot + 1) * B];
        for ((s, &l), d) in sums.iter_mut().zip(&leave_px).zip(dst) {
            s[0] -= u32::from(l[0]);
            s[1] -= u32::from(l[1]);
            s[2] -= u32::from(l[2]);
            *d = blur_finish_opaque(*s, r);
        }
        slot = if slot + 1 == ring_len { 0 } else { slot + 1 };
    }
    for y in (h - ring_len)..h {
        pixels[y * w + x..y * w + x + B].copy_from_slice(&ring[slot * B..(slot + 1) * B]);
        slot = if slot + 1 == ring_len { 0 } else { slot + 1 };
    }
}

#[allow(clippy::too_many_arguments)]
fn blur_v_strip_alpha(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    x: usize,
    radius: usize,
    row_range: std::ops::Range<usize>,
    v_range: std::ops::Range<usize>,
    recips: &BlurRecips,
    ring: &mut [[u8; 4]],
) {
    const B: usize = V_BATCH;
    let (v_lo, v_hi) = (v_range.start, v_range.end);
    let ring_len = (radius + 1).min(v_hi - v_lo);
    let mut sums = [[0u32; 4]; B];
    let init_hi = (v_lo + radius + 1).min(row_range.end);
    for y in row_range.start..init_hi {
        for (s, &p) in sums.iter_mut().zip(&pixels[y * w + x..y * w + x + B]) {
            let pm = blur_premul(p);
            for c in 0..4 {
                s[c] += u32::from(pm[c]);
            }
        }
    }
    let mut slot = 0usize;
    for y in v_lo..v_hi {
        if y > v_lo {
            if y >= v_lo + ring_len {
                let write_y = y - ring_len;
                let mut leave_px = [[0u8; 4]; B];
                let need_sub = write_y >= row_range.start && write_y < row_range.end;
                if need_sub {
                    leave_px.copy_from_slice(&pixels[write_y * w + x..write_y * w + x + B]);
                }
                pixels[write_y * w + x..write_y * w + x + B]
                    .copy_from_slice(&ring[slot * B..(slot + 1) * B]);
                if need_sub {
                    for (s, &l) in sums.iter_mut().zip(&leave_px) {
                        if l[3] != 0 {
                            let pm = blur_premul(l);
                            for c in 0..4 {
                                s[c] -= u32::from(pm[c]);
                            }
                        }
                    }
                }
            }
            if y + radius < row_range.end {
                for (s, &e) in sums
                    .iter_mut()
                    .zip(&pixels[(y + radius) * w + x..(y + radius) * w + x + B])
                {
                    if e[3] != 0 {
                        let pm = blur_premul(e);
                        for c in 0..4 {
                            s[c] += u32::from(pm[c]);
                        }
                    }
                }
            }
        }
        let count = ((y + radius).min(h - 1) - y.saturating_sub(radius) + 1) as u32;
        let recip = recips.get(count);
        for (d, &s) in ring[slot * B..(slot + 1) * B].iter_mut().zip(&sums) {
            *d = blur_finish_recip(s, recip);
        }
        slot = if slot + 1 == ring_len { 0 } else { slot + 1 };
    }
    for y in (v_hi - ring_len)..v_hi {
        pixels[y * w + x..y * w + x + B].copy_from_slice(&ring[slot * B..(slot + 1) * B]);
        slot = if slot + 1 == ring_len { 0 } else { slot + 1 };
    }
}

/// 1 行の画素のビット単位 OR と AND を返す。
/// `or_all == 0` なら全画素 `[0, 0, 0, 0]`、`or_all.to_ne_bytes()[3] == 0` なら全画素透明、
/// `and_all.to_ne_bytes()[3] == 255` なら全画素不透明。
#[inline]
fn scan_line_alpha(line: &[[u8; 4]]) -> (u32, u32) {
    let mut or_all = 0u32;
    let mut and_all = u32::MAX;
    for &p in line {
        let v = u32::from_ne_bytes(p);
        or_all |= v;
        and_all &= v;
    }
    (or_all, and_all)
}

/// 窓の幅での割り算を掛け算とシフトに替えるときのシフト量。
///
/// 割り算 `sum / count` と掛け算シフト `((sum as u64) * recip) >> S` が
/// 一致する条件（`S = BLUR_RECIP_SHIFT = 48`、`d = count`）:
/// - `recip = ceil(2^S / d) = (2^S + e) / d` とおくと `0 <= e <= d - 1`。
/// - `sum = q * d + r`（`0 <= r <= d - 1`、`0 <= q <= 255`）とおくと、
///   `(sum * recip) / 2^S = q + (r * 2^S + sum * e) / (d * 2^S)`。
/// - 切り捨てが `q` と一致する条件は `r * 2^S + sum * e < d * 2^S`。
///   - `q = 255` のとき 1 画素の最大値が 255 なので `sum = 255 * d`・`r = 0`。
///     条件は `255 * e < 2^S` となり `d <= BLUR_MAX_RECIP_COUNT` で余裕をもって成り立つ。
///   - `q <= 254` のとき `r <= d - 1` なので、`sum * e < 2^S` なら
///     `r * 2^S + sum * e < (d - 1) * 2^S + 2^S = d * 2^S` が成り立つ。
///     `sum * e <= (255 * d - 1) * (d - 1) < 255 * d^2` であり、
///     `d <= 16384` では `255 * 16384^2 = 68_451_041_280 < 2^48 = 281_474_976_710_656`。
/// - また `sum * recip <= 255 * (2^48 + d - 1) < 2^56 < u64::MAX` なのであふれない。
const BLUR_RECIP_SHIFT: u32 = 48;

/// 逆数の掛け算とシフトを使う窓の幅の上限。
const BLUR_MAX_RECIP_COUNT: u32 = MAX_SIDE;

/// 乗算済みアルファの平均 `q`（`0 <= q <= a <= 255`）から `(q * 255) / a` を
/// 掛け算とシフトで求める表。
///
/// `inv = ceil(255 * 2^16 / a) = (255 * 2^16 + e) / a`（`0 <= e <= a - 1`）とおくと、
/// `255 * q = m * a + r`（`0 <= r <= a - 1`）に対して
/// `(q * inv) / 2^16 = m + (r * 2^16 + q * e) / (a * 2^16)`。
/// `q * e <= 255 * 254 = 64_770 < 2^16 = 65_536` なので誤差は常に `1 / a` 未満になり、
/// `(q * inv) >> 16 == (q * 255) / a` が成り立つ。`a = 0` では `q = 0` なので 0 を返す。
const BLUR_UNPREMUL: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut a = 1u32;
    while a < 256 {
        table[a as usize] = (255u32 << 16).div_ceil(a);
        a += 1;
    }
    table
};

/// 窓の幅 `count` の逆数（`ceil(2^BLUR_RECIP_SHIFT / count)`）。
#[inline]
fn blur_recip(count: u32) -> u64 {
    let d = u64::from(count);
    (1u64 << BLUR_RECIP_SHIFT).div_ceil(d)
}

/// `sum / count` を逆数の掛け算とシフトで求める。
#[inline]
fn blur_div_recip(sum: u32, recip: u64) -> u32 {
    ((u64::from(sum) * recip) >> BLUR_RECIP_SHIFT) as u32
}

/// 端の窓の幅の逆数を 1 回だけ計算して持つ表。
struct BlurRecips {
    min_count: u32,
    max_count: u32,
    max_recip: u64,
    table: [u64; 256],
}

impl BlurRecips {
    fn new(len: usize, radius: usize) -> Self {
        let mut table = [0u64; 256];
        if len == 0 || len > BLUR_MAX_RECIP_COUNT as usize {
            return Self {
                min_count: 1,
                max_count: 1,
                max_recip: 0,
                table,
            };
        }
        let r = radius.min(len);
        let max_count = (2 * r + 1).min(len) as u32;
        let min_count = if r + 1 >= len {
            len as u32
        } else {
            (r + 1) as u32
        };
        let max_recip = blur_recip(max_count);
        let span = (max_count - min_count) as usize;
        for (k, slot) in table.iter_mut().take(span.min(256)).enumerate() {
            *slot = blur_recip(min_count + k as u32);
        }
        Self {
            min_count,
            max_count,
            max_recip,
            table,
        }
    }

    #[inline]
    fn get(&self, count: u32) -> u64 {
        if count == self.max_count {
            self.max_recip
        } else {
            let k = (count - self.min_count) as usize;
            if k < 256 {
                self.table[k]
            } else {
                blur_recip(count)
            }
        }
    }
}

#[inline]
fn blur_premul(p: [u8; 4]) -> [u8; 4] {
    let a = u32::from(p[3]);
    [
        (u32::from(p[0]) * a / 255) as u8,
        (u32::from(p[1]) * a / 255) as u8,
        (u32::from(p[2]) * a / 255) as u8,
        p[3],
    ]
}

fn premul_slice(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    for (d, &p) in dst.iter_mut().zip(src) {
        *d = blur_premul(p);
    }
}

#[inline]
fn blur_finish_recip(sum: [u32; 4], recip: u64) -> [u8; 4] {
    if sum[3] == 0 {
        return [0, 0, 0, 0];
    }
    let a = blur_div_recip(sum[3], recip) as u8;
    let inv = BLUR_UNPREMUL[usize::from(a)];
    [
        ((blur_div_recip(sum[0], recip) * inv) >> 16) as u8,
        ((blur_div_recip(sum[1], recip) * inv) >> 16) as u8,
        ((blur_div_recip(sum[2], recip) * inv) >> 16) as u8,
        a,
    ]
}

#[inline]
fn blur_finish_opaque(sum: [u32; 3], recip: u64) -> [u8; 4] {
    [
        blur_div_recip(sum[0], recip) as u8,
        blur_div_recip(sum[1], recip) as u8,
        blur_div_recip(sum[2], recip) as u8,
        255,
    ]
}

/// 全画素不透明（`alpha == 255`）の 1 行 `src` をぼかして `out` に書く。
fn blur_line_opaque(src: &[[u8; 4]], out: &mut [[u8; 4]], radius: usize, recips: &BlurRecips) {
    let len = src.len();
    let radius = radius.min(len);
    let mut sum = [0u32; 3];
    for p in src.iter().take(radius + 1) {
        sum[0] += u32::from(p[0]);
        sum[1] += u32::from(p[1]);
        sum[2] += u32::from(p[2]);
    }
    if 2 * radius < len {
        out[0] = blur_finish_opaque(sum, recips.get((radius + 1) as u32));
        for i in 1..=radius {
            let p = src[i + radius];
            sum[0] += u32::from(p[0]);
            sum[1] += u32::from(p[1]);
            sum[2] += u32::from(p[2]);
            out[i] = blur_finish_opaque(sum, recips.get((i + radius + 1) as u32));
        }
        let full_recip = recips.max_recip;
        let enter = &src[2 * radius + 1..len];
        let leave = &src[..len - 2 * radius - 1];
        let dst = &mut out[radius + 1..len - radius];
        for ((d, &e), &l) in dst.iter_mut().zip(enter).zip(leave) {
            sum[0] = sum[0] + u32::from(e[0]) - u32::from(l[0]);
            sum[1] = sum[1] + u32::from(e[1]) - u32::from(l[1]);
            sum[2] = sum[2] + u32::from(e[2]) - u32::from(l[2]);
            *d = blur_finish_opaque(sum, full_recip);
        }
        for i in (len - radius)..len {
            let p = src[i - radius - 1];
            sum[0] -= u32::from(p[0]);
            sum[1] -= u32::from(p[1]);
            sum[2] -= u32::from(p[2]);
            out[i] = blur_finish_opaque(sum, recips.get((len - i + radius) as u32));
        }
    } else {
        for (i, dst) in out.iter_mut().enumerate().take(len) {
            if i > 0 {
                if i + radius < len {
                    let p = src[i + radius];
                    sum[0] += u32::from(p[0]);
                    sum[1] += u32::from(p[1]);
                    sum[2] += u32::from(p[2]);
                }
                if i > radius {
                    let p = src[i - radius - 1];
                    sum[0] -= u32::from(p[0]);
                    sum[1] -= u32::from(p[1]);
                    sum[2] -= u32::from(p[2]);
                }
            }
            let count = ((i + radius).min(len - 1) - i.saturating_sub(radius) + 1) as u32;
            *dst = blur_finish_opaque(sum, recips.get(count));
        }
    }
}

/// 乗算済みの 1 行 `src` をぼかして `out` に書く。
fn blur_line_premul(src: &[[u8; 4]], out: &mut [[u8; 4]], radius: usize, recips: &BlurRecips) {
    let len = src.len();
    let radius = radius.min(len);
    if len > BLUR_MAX_RECIP_COUNT as usize {
        blur_line_fallback(src, out, radius);
        return;
    }
    let mut sum = [0u32; 4];
    for p in src.iter().take(radius + 1) {
        for c in 0..4 {
            sum[c] += u32::from(p[c]);
        }
    }
    if 2 * radius < len {
        out[0] = blur_finish_recip(sum, recips.get((radius + 1) as u32));
        for i in 1..=radius {
            let p = src[i + radius];
            for c in 0..4 {
                sum[c] += u32::from(p[c]);
            }
            out[i] = blur_finish_recip(sum, recips.get((i + radius + 1) as u32));
        }
        let full_recip = recips.max_recip;
        let enter = &src[2 * radius + 1..len];
        let leave = &src[..len - 2 * radius - 1];
        let dst = &mut out[radius + 1..len - radius];
        for ((d, &e), &l) in dst.iter_mut().zip(enter).zip(leave) {
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(e[c]) - u32::from(l[c]);
            }
            *d = blur_finish_recip(sum, full_recip);
        }
        for i in (len - radius)..len {
            let p = src[i - radius - 1];
            for c in 0..4 {
                sum[c] -= u32::from(p[c]);
            }
            out[i] = blur_finish_recip(sum, recips.get((len - i + radius) as u32));
        }
    } else {
        for (i, dst) in out.iter_mut().enumerate().take(len) {
            if i > 0 {
                if i + radius < len {
                    let p = src[i + radius];
                    for c in 0..4 {
                        sum[c] += u32::from(p[c]);
                    }
                }
                if i > radius {
                    let p = src[i - radius - 1];
                    for c in 0..4 {
                        sum[c] -= u32::from(p[c]);
                    }
                }
            }
            let count = ((i + radius).min(len - 1) - i.saturating_sub(radius) + 1) as u32;
            *dst = blur_finish_recip(sum, recips.get(count));
        }
    }
}

fn blur_line_fallback(src: &[[u8; 4]], out: &mut [[u8; 4]], radius: usize) {
    let len = src.len();
    let mut sum = [0u32; 4];
    for p in src.iter().take(radius + 1) {
        for c in 0..4 {
            sum[c] += u32::from(p[c]);
        }
    }
    for (i, dst) in out.iter_mut().enumerate().take(len) {
        if i > 0 {
            if i + radius < len {
                let p = src[i + radius];
                for c in 0..4 {
                    sum[c] += u32::from(p[c]);
                }
            }
            if i > radius {
                let p = src[i - radius - 1];
                for c in 0..4 {
                    sum[c] -= u32::from(p[c]);
                }
            }
        }
        let count = ((i + radius).min(len - 1) - i.saturating_sub(radius) + 1) as u32;
        let a = (sum[3] / count) as u8;
        let inv = BLUR_UNPREMUL[usize::from(a)];
        *dst = [
            (((sum[0] / count) * inv) >> 16) as u8,
            (((sum[1] / count) * inv) >> 16) as u8,
            (((sum[2] / count) * inv) >> 16) as u8,
            a,
        ];
    }
}

/// The pixel `dst` with the straight colour `src` put over it, covering `a`
/// of 255. A blend mode mixes `src` with the colour that is there only as far
/// as `dst` covers: over nothing, `src` keeps its colour.
#[inline]
fn put_over(
    dst: tiny_skia::PremultipliedColorU8,
    src: [u8; 4],
    a: u32,
    blend: Option<BlendMode>,
) -> tiny_skia::PremultipliedColorU8 {
    let under_alpha = u32::from(dst.alpha());
    let alpha = (a + under_alpha * (255 - a) / 255).min(255);
    let mut out = [0u8; 3];
    for (c, under) in [dst.red(), dst.green(), dst.blue()].into_iter().enumerate() {
        let top = match blend {
            Some(mode) if under_alpha > 0 => {
                // `dst` is premultiplied: the colour there is it over its alpha.
                let there = (f32::from(under) * 255.0 / under_alpha as f32).min(255.0);
                let mixed = (blend_channel(mode, there / 255.0, f32::from(src[c]) / 255.0) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u32;
                (u32::from(src[c]) * (255 - under_alpha) + mixed * under_alpha + 127) / 255
            }
            _ => u32::from(src[c]),
        };
        out[c] = ((u32::from(under) * (255 - a) + top * a) / 255).min(alpha) as u8;
    }
    tiny_skia::PremultipliedColorU8::from_rgba(out[0], out[1], out[2], alpha as u8)
        .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT)
}

fn blend_channel(mode: BlendMode, dst: f32, src: f32) -> f32 {
    match mode {
        BlendMode::Multiply => dst * src,
        BlendMode::Screen => 1.0 - (1.0 - dst) * (1.0 - src),
        BlendMode::Overlay => {
            if dst < 0.5 {
                2.0 * dst * src
            } else {
                1.0 - 2.0 * (1.0 - dst) * (1.0 - src)
            }
        }
        BlendMode::Darken => dst.min(src),
        BlendMode::Lighten => dst.max(src),
        BlendMode::ColorDodge => {
            if src >= 1.0 {
                1.0
            } else {
                (dst / (1.0 - src)).min(1.0)
            }
        }
        BlendMode::ColorBurn => {
            if src <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - dst) / src).min(1.0)
            }
        }
        BlendMode::HardLight => {
            if src < 0.5 {
                2.0 * dst * src
            } else {
                1.0 - 2.0 * (1.0 - dst) * (1.0 - src)
            }
        }
        BlendMode::SoftLight => (1.0 - 2.0 * src) * dst * dst + 2.0 * src * dst,
        BlendMode::Difference => (dst - src).abs(),
        BlendMode::Exclusion => dst + src - 2.0 * dst * src,
        _ => src,
    }
}

/// Why an item was not drawn.
enum Miss {
    Glyph,
    Image(ErrorKind),
}

/// What an item without effects covers, and for a glyph its image (so that it
/// is asked for once).
struct Plain {
    area: Area,
    glyph: Option<std::result::Result<Option<GlyphImage>, ()>>,
    /// 字の線の画像。線の無い字は `Ok(None)`。
    line: std::result::Result<Option<GlyphImage>, ()>,
}

/// 線のある字の、どちらを描くか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Both,
    Fill,
    Line,
    /// 影の形。塗りと線を不透明にして描く。
    Shape,
}

impl Plain {
    fn new(
        fonts: Option<&Fonts>,
        piece: &Piece<'_>,
        scale: f32,
        cancel: Option<&CancelToken>,
    ) -> Self {
        match piece {
            Piece::Glyph(g, _) => {
                let g = *g;
                let glyph = match fonts {
                    Some(fonts) => match cancel {
                        Some(cancel) => fonts.glyph_image_with_cancel(g, scale, cancel),
                        None => fonts.glyph_image(g, scale),
                    }
                    .map_err(|_| ()),
                    None => Err(()),
                };
                let area = match &glyph {
                    Ok(Some(image)) => image_area(g, image),
                    // No image: the cell and one em around it says where it
                    // would have been.
                    _ => {
                        let cell = g.cell();
                        let em = g.font_size();
                        Area::around(
                            (cell.x - em) * scale,
                            (cell.y - em) * scale,
                            (cell.x + cell.width + em) * scale,
                            (cell.y + cell.height + em) * scale,
                        )
                    }
                };
                let line = match fonts {
                    Some(fonts) => match cancel {
                        Some(cancel) => fonts.glyph_stroke_image_with_cancel(g, scale, cancel),
                        None => fonts.glyph_stroke_image(g, scale),
                    }
                    .map_err(|_| ()),
                    None => Ok(None),
                };
                let area = match &line {
                    Ok(Some(image)) => area.union(image_area(g, image)),
                    _ => area,
                };
                Self {
                    area,
                    glyph: Some(glyph),
                    line,
                }
            }
            Piece::Rect(r) => {
                let r = r.rect();
                Self {
                    area: Area::around(r.x, r.y, r.x + r.width, r.y + r.height),
                    glyph: None,
                    line: Ok(None),
                }
            }
            Piece::Image(img) => {
                let r = img.rect();
                let (left, top) = (r.x.round(), r.y.round());
                Self {
                    area: Area::around(
                        left,
                        top,
                        (r.x + r.width).round().max(left + 1.0),
                        (r.y + r.height).round().max(top + 1.0),
                    ),
                    glyph: None,
                    line: Ok(None),
                }
            }
        }
    }

    fn draw(
        &self,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        piece: &Piece<'_>,
        images: &mut ImageCache,
        part: Part,
    ) -> std::result::Result<(), Miss> {
        match (piece, &self.glyph) {
            (Piece::Glyph(g, _), Some(Ok(Some(image)))) => {
                self.draw_parts(pixmap, *g, piece.effects().stroke, image, part)
            }
            // A blank glyph has nothing to draw.
            (Piece::Glyph(..), Some(Ok(None))) => {}
            (Piece::Glyph(..), _) => return Err(Miss::Glyph),
            (Piece::Rect(r), _) => draw_rect(pixmap, r, images),
            (Piece::Image(img), _) => draw_image(pixmap, img, images).map_err(Miss::Image)?,
        }
        Ok(())
    }

    /// 字の塗りと線を、`part` の分だけ `paint-order` の順に描く。
    fn draw_parts(
        &self,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        g: Glyph<'_>,
        stroke: Option<hayate_kumihan::display::TextStroke>,
        fill: &GlyphImage,
        part: Part,
    ) {
        // 形の層では、塗りも線も不透明にする。
        let seen = |color: Color| match part {
            Part::Shape => Color { a: 255, ..color },
            _ => color,
        };
        let Some(stroke) = stroke else {
            Renderer::draw_glyph(pixmap, g, fill, seen(g.color()));
            return;
        };
        // 線を描かない字（描けないか、細すぎる）の塗りが透明なら、字が消えないように線の色で塗る。
        let fill_color = match self.line {
            Err(()) | Ok(None) if g.color().a == 0 => stroke.color,
            _ => g.color(),
        };
        let fill_first = stroke.order != StrokeOrder::BelowFill;
        for draws_fill in [fill_first, !fill_first] {
            if draws_fill && part != Part::Line {
                Renderer::draw_glyph(pixmap, g, fill, seen(fill_color));
            } else if !draws_fill && part != Part::Fill {
                if let Ok(Some(line)) = &self.line {
                    Renderer::draw_glyph(pixmap, g, line, seen(stroke.color));
                }
            }
        }
    }
}

/// 塗りか線の色が透けるか。
fn is_see_through(g: Glyph<'_>, effects: &DisplayEffects) -> bool {
    g.color().a < 255 || effects.stroke.is_some_and(|line| line.color.a < 255)
}

/// 字形の画像を置く画素の範囲。
fn image_area(g: Glyph<'_>, image: &GlyphImage) -> Area {
    let at = g.image_position(image);
    let (width, height) = match Quarter::of(g) {
        Quarter::None => (image.width, image.height),
        _ => (image.height, image.width),
    };
    let (x, y) = (at.x.round(), at.y.round());
    Area::around(x, y, x + width as f32, y + height as f32)
}

impl Renderer {
    /// Count an item that reaches into what is drawn.
    fn count(&mut self, piece: &Piece<'_>, outcome: std::result::Result<(), Miss>) {
        match outcome {
            Ok(()) => self.report.items_drawn += 1,
            Err(Miss::Glyph) => self.report.glyphs_not_drawn += 1,
            Err(Miss::Image(kind)) => {
                if let Piece::Image(img) = piece {
                    self.report.image_failed(img.image().id(), img.href(), kind);
                }
            }
        }
    }

    /// Draw the items in their order. Consecutive glyphs with the same stroke
    /// and nothing else are drawn in two passes, all fills and then all lines
    /// (or the other way round), so that no glyph covers the line or the fill
    /// of its neighbour.
    #[allow(clippy::too_many_arguments)]
    fn draw_items<'a>(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        pieces: impl Iterator<Item = Piece<'a>>,
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
    ) {
        let mut pieces = pieces.peekable();
        while !stopped(self.images.cancel.as_ref()) {
            let Some(first) = pieces.next() else {
                break;
            };
            let Some(stroke) = line_only(&first) else {
                if self.layer_fits(&first, scale) {
                    self.draw_item(fonts, pixmap, first, scale, origin, drawn);
                }
                continue;
            };
            let parts = stroke_parts(stroke);
            let rest =
                std::iter::from_fn(|| pieces.next_if(|piece| line_only(piece) == Some(stroke)));
            let run = std::iter::once(first).chain(rest);
            self.draw_lined_run(fonts, pixmap, run, parts, scale, origin, drawn);
        }
    }

    /// Whether `piece` may still be drawn. An item whose colour is looked up
    /// pixel by pixel (a gradient, or tiles) is charged the part of the page it
    /// covers; once the sum is over [`LAYER_COVER`] pages, it and those after
    /// it are left out. Items are counted whether or not a window shows them,
    /// so that a window is a part of the whole drawing.
    ///
    /// The rectangle is the one before any `transform`. A transformed item is
    /// drawn through a layer of its own, which the effect budget bounds.
    fn layer_fits(&mut self, piece: &Piece<'_>, scale: f32) -> bool {
        let (effects, rect) = match piece {
            Piece::Rect(r) => (r.effects(), r.rect()),
            Piece::Image(img) => (img.effects(), img.rect()),
            Piece::Glyph(..) => return true,
        };
        if effects.gradient.is_none() && effects.tile.is_none() {
            return true;
        }
        let (width, height) = self.page_size;
        // `as` saturates, and NaN is 0.
        let side = |from: f32, length: f32, limit: u32| {
            let limit = limit as f32;
            let (low, high) = (from * scale, (from + length) * scale);
            (high.clamp(0.0, limit) - low.clamp(0.0, limit)).ceil() as u64
        };
        let cost = side(rect.x, rect.width, width) * side(rect.y, rect.height, height);
        match self.layer_pixels.checked_sub(cost) {
            Some(left) if !self.layers_cut => {
                self.layer_pixels = left;
                true
            }
            _ => {
                self.layers_cut = true;
                false
            }
        }
    }

    /// Draw the pieces of a page with layers. A page without them is drawn by
    /// [`Renderer::draw_items`], which knows nothing of layers and is faster.
    #[allow(clippy::too_many_arguments)]
    fn draw_layered<'a>(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        steps: impl Iterator<Item = Step<'a>>,
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
        page: (u32, u32),
    ) {
        let mut pieces = steps.peekable();
        let mut around = layers::Around::new(page);
        self.draw_pieces(
            fonts,
            pixmap,
            &mut pieces,
            scale,
            origin,
            drawn,
            &mut around,
        );
    }

    /// Draw the pieces up to the end of the layer they are in, or to the end.
    #[allow(clippy::too_many_arguments)]
    fn draw_pieces<'a>(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        pieces: &mut std::iter::Peekable<impl Iterator<Item = Step<'a>>>,
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
        around: &mut layers::Around,
    ) {
        while !stopped(self.images.cancel.as_ref()) {
            let Some(first) = pieces.next() else {
                break;
            };
            let first = match first {
                Step::Push(layer) => {
                    self.draw_layer(fonts, pixmap, layer, pieces, scale, origin, drawn, around);
                    continue;
                }
                Step::Pop => break,
                Step::Piece(first) => first,
            };
            let Some(stroke) = line_only(&first) else {
                if !self.layer_fits(&first, scale) {
                    continue;
                }
                if around.restricts() {
                    self.draw_item_under(fonts, pixmap, first, scale, origin, drawn, *around);
                } else {
                    self.draw_item(fonts, pixmap, first, scale, origin, drawn);
                }
                continue;
            };
            let parts = stroke_parts(stroke);
            let rest = std::iter::from_fn(|| {
                let same = |step: &Step<'_>| matches!(step, Step::Piece(piece) if line_only(piece) == Some(stroke));
                match pieces.next_if(same)? {
                    Step::Piece(piece) => Some(piece),
                    _ => None,
                }
            });
            let run = std::iter::once(first).chain(rest);
            if around.restricts() {
                let run: Vec<_> = run.collect();
                self.draw_run_under(fonts, pixmap, run, parts, scale, origin, drawn, *around);
            } else {
                self.draw_lined_run(fonts, pixmap, run, parts, scale, origin, drawn);
            }
        }
    }

    /// [`Renderer::draw_item`] under a clip or a share of alpha.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn draw_item_under(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        piece: Piece<'_>,
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
        around: layers::Around,
    ) {
        let face = self.face_of(fonts, &piece);
        let area = layers::reach_of(&piece, face, scale, around.page_size());
        self.restricted(pixmap, area, origin, around, |renderer, pixmap| {
            renderer.draw_item(fonts, pixmap, piece, scale, origin, drawn);
        });
    }

    /// [`Renderer::draw_lined_run`] under a clip or a share of alpha.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn draw_run_under(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        run: Vec<Piece<'_>>,
        parts: [Part; 2],
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
        around: layers::Around,
    ) {
        let area = run
            .iter()
            .map(|piece| {
                let face = self.face_of(fonts, piece);
                layers::reach_of(piece, face, scale, around.page_size())
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or(Area::sized(0, 0, 0, 0));
        self.restricted(pixmap, area, origin, around, |renderer, pixmap| {
            let run = run.into_iter();
            renderer.draw_lined_run(fonts, pixmap, run, parts, scale, origin, drawn);
        });
    }

    /// Draw glyphs that have only a stroke in the two passes of `parts`. Each
    /// glyph is moved and asked of the fonts once, and counted once.
    #[allow(clippy::too_many_arguments)]
    fn draw_lined_run<'a>(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        run: impl Iterator<Item = Piece<'a>>,
        parts: [Part; 2],
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
    ) {
        let mut made = Vec::new();
        for piece in run {
            if stopped(self.images.cancel.as_ref()) {
                break;
            }
            let piece = placed_piece(piece, scale, origin);
            if drawn.is_some() && self.far_glyph(fonts, &piece, scale, drawn) {
                self.report.items_skipped += 1;
                continue;
            }
            let plain = Plain::new(fonts, &piece, scale, self.images.cancel.as_ref());
            #[cfg(test)]
            assert_within_reach(fonts, &piece, scale, plain.area);
            made.push((piece, plain));
        }
        for part in parts {
            for (item, plain) in &made {
                if stopped(self.images.cancel.as_ref()) {
                    return;
                }
                let wanted = drawn.is_none_or(|drawn| drawn.meets(plain.area));
                if !wanted {
                    if part == Part::Fill {
                        self.report.items_skipped += 1;
                    }
                    continue;
                }
                let outcome = plain.draw(pixmap, item, &mut self.images, part);
                // 2 回に分けて描くので、塗りの回で 1 度だけ数える。
                if part == Part::Fill {
                    if plain.line.is_err() {
                        self.report.strokes_dropped += 1;
                    }
                    self.count(item, outcome);
                }
            }
        }
    }

    /// Draw `item` on `pixmap`, whose top-left corner is `origin` on the page.
    /// With `drawn`, the part of the pixmap that is wanted, an item that does
    /// not reach into it is not drawn; its effects still count toward the
    /// limit of the page.
    #[allow(clippy::too_many_arguments)]
    fn draw_item(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        piece: Piece<'_>,
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
    ) {
        // From here on the item is in device pixels (a glyph apart: see `scaled_piece`).
        let item = &placed_piece(piece, scale, origin);
        let meets = |area: Area| drawn.is_none_or(|drawn| drawn.meets(area));
        let (shadows, transform, clip, filters, blend, mask_gradient, mask_image) =
            item_effects(item);
        let has_effects = !shadows.is_empty()
            || transform.is_some()
            || clip.is_some()
            || !filters.is_empty()
            || blend.is_some()
            || mask_gradient.is_some()
            || mask_image.is_some()
            || matches!(item, Piece::Image(img) if img.corner_radii().iter().any(|r| *r > 0.5));
        let mut dropped = false;
        let mut backdrop = false;
        if let Piece::Rect(r) = item {
            if !r.effects().backdrop_filter.is_empty() {
                backdrop = meets(Plain::new(fonts, item, scale, self.images.cancel.as_ref()).area);
                // Counted toward the limit whether or not it is wanted here.
                let applied = apply_backdrop_filter(
                    pixmap,
                    r,
                    backdrop,
                    drawn,
                    &mut self.effect_pixels,
                    self.effect_limit,
                    self.images.cancel.as_ref(),
                );
                dropped = backdrop && !applied;
            }
        }
        if !has_effects {
            if drawn.is_some() && self.far_glyph(fonts, item, scale, drawn) {
                self.report.items_skipped += 1;
                return;
            }
            let plain = Plain::new(fonts, item, scale, self.images.cancel.as_ref());
            #[cfg(test)]
            assert_within_reach(fonts, item, scale, plain.area);
            if meets(plain.area) || backdrop {
                let outcome = plain.draw(pixmap, item, &mut self.images, Part::Both);
                if plain.line.is_err() {
                    self.report.strokes_dropped += 1;
                }
                self.count(item, outcome);
                if dropped {
                    self.report.effects_dropped += 1;
                }
            } else {
                self.report.items_skipped += 1;
            }
            return;
        }
        let (bx, by, bw, bh) = item_box(item, scale);
        // Shadows (under the item; inset shadows over it): the `box-shadow`s,
        // then the `drop-shadow()` filters, at most `MAX_SHADOWS_PER_ITEM`.
        let mut all_shadows: Vec<Shadow> = shadows.clone();
        for filter in &filters {
            if let FilterFn::DropShadow(s) = filter {
                all_shadows.push(*s);
            }
        }
        let shadows_cut = all_shadows.len() > MAX_SHADOWS_PER_ITEM;
        all_shadows.truncate(MAX_SHADOWS_PER_ITEM);
        // 文字の影（`text-shadow`）は字の形から作り、塗りと線の色の透け具合によらない。
        // `drop-shadow()` は描いた絵から作るので、ここに入れない。色が透けた字だけ、形の層を
        // もう 1 枚作る。
        let text_shadows = match item {
            Piece::Glyph(g, _) if is_see_through(*g, item.effects()) => {
                shadows.len().min(all_shadows.len())
            }
            _ => 0,
        };
        // Layer margin covers shadow offset/blur/spread and
        // filter blur.
        let mut margin = 4.0f32;
        for shadow in &all_shadows {
            margin = margin.max(shadow.dx.abs() + shadow.blur + shadow.spread.abs() + 4.0);
            margin = margin.max(shadow.dy.abs() + shadow.blur + shadow.spread.abs() + 4.0);
        }
        for filter in &filters {
            if let FilterFn::Blur(r) = filter {
                margin = margin.max(r * 2.0 + 4.0);
            }
        }
        if let Some(stroke) = item.effects().stroke {
            margin = margin.max(stroke.width * scale / 2.0 + 4.0);
        }
        let margin = margin.min(512.0);
        let ox = bx - margin;
        let oy = by - margin;
        let lw = ((bw + margin * 2.0).ceil() as u32).clamp(1, 8192);
        let lh = ((bh + margin * 2.0).ceil() as u32).clamp(1, 8192);
        // Effect layers (shadow, filter, blend) are capped at 16 Mpx;
        // an item that needs more is drawn without the effect.
        // The page as a whole is capped too: see the effect budget.
        let blur_filters = filters
            .iter()
            .filter(|f| matches!(f, FilterFn::Blur(_)))
            .count() as u64;
        let layer_area = u64::from(lw) * u64::from(lh);
        let shape_layers = u64::from(text_shadows > 0);
        let cost = layer_area * (1 + all_shadows.len() as u64 + blur_filters + shape_layers);
        // Where the layer lands: its box, or the box of its corners after
        // the transform, which is conjugated into page space (the matrix is
        // local to the item box).
        let page_matrix = transform.map(|m| {
            // 原点は項目の箱の左上。字はマスの左上（回した字の描く箱はマスより先に始まることがある）。
            let (ax, ay) = match item {
                Piece::Glyph(g, _) => (g.cell().x * scale, g.cell().y * scale),
                _ => (bx, by),
            };
            Transform::translate(ax, ay)
                .then(m)
                .then(Transform::translate(-ax, -ay))
        });
        let (mut dx0, mut dy0, mut dx1, mut dy1) = (ox, oy, ox + lw as f32, oy + lh as f32);
        if let Some(m) = page_matrix {
            let corners = [
                m.apply((ox, oy)),
                m.apply((ox + lw as f32, oy)),
                m.apply((ox, oy + lh as f32)),
                m.apply((ox + lw as f32, oy + lh as f32)),
            ];
            dx0 = corners.iter().map(|c| c.x).fold(f32::MAX, f32::min);
            dy0 = corners.iter().map(|c| c.y).fold(f32::MAX, f32::min);
            dx1 = corners.iter().map(|c| c.x).fold(f32::MIN, f32::max);
            dy1 = corners.iter().map(|c| c.y).fold(f32::MIN, f32::max);
        }
        let fits = layer_area <= MAX_LAYER_PIXELS
            && self.effect_pixels.saturating_add(cost) <= self.effect_limit;
        if fits {
            self.effect_pixels += cost;
        }
        // The cost is counted above for every item, so that a window drops
        // the same effects as the whole page.
        let visible = meets(Area::around(dx0, dy0, dx1, dy1));
        if fits && !visible && !backdrop {
            self.report.items_skipped += 1;
            return;
        }
        let layer = if fits {
            tiny_skia::Pixmap::new(lw, lh)
        } else {
            None
        };
        let Some(mut layer) = layer else {
            // 割合の点の多角形で切り抜く四角（角の丸い枠の角など）は、切り抜けないなら描かない。
            // 外の四角で塗ると、角に線の色の四角が出る。
            if matches!(item, Piece::Rect(_)) && has_share_polygon(&item.effects().clip) {
                self.report.items_skipped += 1;
                return;
            }
            let plain = Plain::new(fonts, item, scale, self.images.cancel.as_ref());
            if meets(plain.area) || backdrop || (visible && !fits) {
                let outcome = plain.draw(pixmap, item, &mut self.images, Part::Both);
                self.count(item, outcome);
                self.report.effects_dropped += 1;
            } else {
                self.report.items_skipped += 1;
            }
            return;
        };
        let shifted = shift_piece(item, -ox, -oy, scale);
        let plain = Plain::new(fonts, &shifted, scale, self.images.cancel.as_ref());
        if plain.line.is_err() {
            self.report.strokes_dropped += 1;
        }
        let outcome = plain.draw(&mut layer.as_mut(), &shifted, &mut self.images, Part::Both);
        self.count(item, outcome);
        if dropped || shadows_cut {
            self.report.effects_dropped += 1;
        }
        let shape_layer = if text_shadows > 0 {
            tiny_skia::Pixmap::new(lw, lh).map(|mut shape| {
                // 描けなかった字は、上の層で数えてある。
                let _ = plain.draw(&mut shape.as_mut(), &shifted, &mut self.images, Part::Shape);
                shape
            })
        } else {
            None
        };
        // Transform: sample the inverse per destination pixel.
        let inverse = page_matrix.and_then(|m| {
            let [a, b, c, d, e, f] = m.0;
            let det = a * d - b * c;
            if det.abs() < 1e-9 {
                None
            } else {
                Some(Transform([
                    d / det,
                    -b / det,
                    -c / det,
                    a / det,
                    (c * f - d * e) / det,
                    (b * e - a * f) / det,
                ]))
            }
        });
        // A turned or scaled layer is sampled between its pixels; a plain one,
        // and pixel art, pixel by pixel.
        let smooth = inverse.is_some_and(|m| m.0[..4] != [1.0, 0.0, 0.0, 1.0])
            && !matches!(item, Piece::Image(img)
                if img.image_rendering() == ImageRendering::Pixelated);
        // Where in the layer a pixel of the pixmap looks, and the pixel there.
        let place = |px: i32, py: i32| {
            let (sx, sy) = match inverse {
                Some(inv) => {
                    let p = inv.apply((px as f32 + 0.5, py as f32 + 0.5));
                    (p.x, p.y)
                }
                None => (px as f32 + 0.5, py as f32 + 0.5),
            };
            (sx - ox, sy - oy)
        };
        let source = |px: i32, py: i32| {
            let (x, y) = place(px, py);
            (x.floor() as i32, y.floor() as i32)
        };
        // The pixels that are written: where the layer lands, on the pixmap
        // and in what is drawn.
        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        let mut written = Area {
            x0: i64::from((dx0.floor() as i32).max(0)),
            y0: i64::from((dy0.floor() as i32).max(0)),
            x1: i64::from((dx1.ceil() as i32).min(pw)),
            y1: i64::from((dy1.ceil() as i32).min(ph)),
        };
        if let Some(drawn) = drawn {
            written = written.intersection(drawn);
        }
        if written.is_empty() {
            return;
        }
        // The effects are worked out only on the part of the layer that those
        // pixels show, and as far around it as the shadows and blurs read.
        // Along one axis of the pixmap the source moves one way only, so the
        // four corners bound it.
        let (left, top) = (written.x0 as i32, written.y0 as i32);
        let (right, bottom) = (written.x1 as i32 - 1, written.y1 as i32 - 1);
        let corners = [
            source(left, top),
            source(right, top),
            source(left, bottom),
            source(right, bottom),
        ];
        let whole_layer = Area::sized(0, 0, lw, lh);
        let shown = Area {
            x0: i64::from(corners.iter().fold(i32::MAX, |v, c| v.min(c.0))),
            y0: i64::from(corners.iter().fold(i32::MAX, |v, c| v.min(c.1))),
            x1: i64::from(corners.iter().fold(i32::MIN, |v, c| v.max(c.0))) + 1,
            y1: i64::from(corners.iter().fold(i32::MIN, |v, c| v.max(c.1))) + 1,
        }
        .grown(i64::from(smooth), i64::from(smooth))
        .intersection(whole_layer);
        if shown.is_empty() {
            return;
        }
        let (reach_x, reach_y) = effect_reach(&all_shadows, &filters);
        let part = shown.grown(reach_x, reach_y).intersection(whole_layer);
        // The part in the layer: `cx`, `cy` is its corner.
        let (cx, cy) = (part.x0 as usize, part.y0 as usize);
        let (cw, ch) = ((part.x1 - part.x0) as usize, (part.y1 - part.y0) as usize);
        let mut pixels = layer_pixels(&layer, part);
        // Image border-radius clip.
        if let Piece::Image(img) = item {
            let radii = img.corner_radii();
            if radii.iter().any(|r| *r > 0.5) {
                let inside = rounded_box((bx, by, bw, bh), radii);
                for y in 0..ch {
                    for x in 0..cw {
                        if !inside((cx + x) as f32 + ox, (cy + y) as f32 + oy) {
                            pixels[y * cw + x][3] = 0;
                        }
                    }
                }
            }
        }
        let shape = shape_layer.map(|layer| layer_pixels(&layer, part));
        let mut shadow_layer = vec![[0u8; 4]; cw * ch];
        for (index, shadow) in all_shadows.iter().enumerate().rev() {
            if stopped(self.images.cancel.as_ref()) {
                return;
            }
            let mut silhouette = vec![[0u8; 4]; cw * ch];
            for y in 0..ch {
                for x in 0..cw {
                    let sx = (x as i32).saturating_sub(shadow.dx.round() as i32);
                    let sy = (y as i32).saturating_sub(shadow.dy.round() as i32);
                    if sx >= 0 && sy >= 0 && (sx as usize) < cw && (sy as usize) < ch {
                        let from = match &shape {
                            Some(shape) if index < text_shadows => shape,
                            _ => &pixels,
                        };
                        let a = from[sy as usize * cw + sx as usize][3];
                        if a > 0 {
                            silhouette[y * cw + x] = [
                                shadow.color.r,
                                shadow.color.g,
                                shadow.color.b,
                                (u32::from(a) * u32::from(shadow.color.a) / 255) as u8,
                            ];
                        }
                    }
                }
            }
            if spread_radius(shadow) > 0 {
                // Spread dilates the silhouette (box blur of the
                // alpha, thresholded back up).
                let mut spread_layer = silhouette.clone();
                box_blur(
                    &mut spread_layer,
                    cw,
                    ch,
                    spread_radius(shadow),
                    self.images.cancel.as_ref(),
                );
                for (dst, src) in silhouette.iter_mut().zip(spread_layer.iter()) {
                    if src[3] > dst[3] {
                        *dst = *src;
                    }
                }
            }
            if shadow_blur_radius(shadow) > 0 {
                box_blur(
                    &mut silhouette,
                    cw,
                    ch,
                    shadow_blur_radius(shadow),
                    self.images.cancel.as_ref(),
                );
            }
            if shadow.inset {
                // Inset: shadow falls inside the box, strongest
                // at the edges: alpha is the inverse of the
                // (offset, blurred) silhouette inside the box.
                for y in 0..ch {
                    for x in 0..cw {
                        let px = (cx + x) as f32 + ox;
                        let py = (cy + y) as f32 + oy;
                        if px < bx || px > bx + bw || py < by || py > by + bh {
                            continue;
                        }
                        let idx = y * cw + x;
                        let a = ((255 - u32::from(silhouette[idx][3])) * u32::from(shadow.color.a)
                            / 255) as u8;
                        if a > 0 {
                            let dst = &mut pixels[idx];
                            let inv = 255 - u32::from(a);
                            for (d, s) in dst.iter_mut().zip(shadow.color.to_array()).take(3) {
                                *d = ((u32::from(*d) * inv + u32::from(s) * u32::from(a)) / 255)
                                    as u8;
                            }
                            dst[3] = dst[3].max(a);
                        }
                    }
                }
            } else {
                for (dst, src) in shadow_layer.iter_mut().zip(silhouette.iter()) {
                    over_straight(dst, *src);
                }
            }
        }
        // Colour filters + blur on the item itself.
        for filter in &filters {
            if stopped(self.images.cancel.as_ref()) {
                return;
            }
            match filter {
                FilterFn::Blur(r) => {
                    box_blur(
                        &mut pixels,
                        cw,
                        ch,
                        filter_blur_radius(*r),
                        self.images.cancel.as_ref(),
                    );
                }
                FilterFn::DropShadow(_) => {}
                other => {
                    for px in pixels.iter_mut() {
                        if px[3] > 0 {
                            *px = other.apply_pixel(*px);
                        }
                    }
                }
            }
        }
        if stopped(self.images.cancel.as_ref()) {
            return;
        }
        // 切り抜きとマスクは、基準の箱があればそれで解く。
        let (bx, by, bw, bh) = match item.effects().reference_box {
            Some(r) => (bx + r.x, by + r.y, r.width, r.height),
            None => (bx, by, bw, bh),
        };
        // Clip-path.
        if let Some(clip) = &clip {
            // 多角形と丸い角は縁をぼかす（画素の内か外かだけだと、弧がぎざぎざになる）。
            let coverage = match clip {
                ClipPath::Inset {
                    top,
                    right,
                    bottom,
                    left,
                    radius,
                } if *radius > 0.0 => {
                    let (l, t) = (left.resolve(bw), top.resolve(bh));
                    rounded_coverage(
                        (
                            bx + l - (cx as f32 + ox),
                            by + t - (cy as f32 + oy),
                            bw - l - right.resolve(bw),
                            bh - t - bottom.resolve(bh),
                        ),
                        *radius,
                        tiny_skia::Transform::identity(),
                        (cw, ch),
                    )
                }
                ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points) => polygon_coverage(
                    points,
                    match clip {
                        ClipPath::EvenOddPolygon(_) => tiny_skia::FillRule::EvenOdd,
                        _ => tiny_skia::FillRule::Winding,
                    },
                    (bx, by, bw, bh),
                    (cx as f32 + ox, cy as f32 + oy),
                    tiny_skia::Transform::identity(),
                    (cw, ch),
                ),
                _ => None,
            };
            if let Some(mask) = &coverage {
                for (i, &share) in mask.data().iter().enumerate() {
                    let part = |a: u8| (u32::from(a) * u32::from(share) / 255) as u8;
                    pixels[i][3] = part(pixels[i][3]);
                    shadow_layer[i][3] = part(shadow_layer[i][3]);
                }
            }
            for y in 0..if coverage.is_some() { 0 } else { ch } {
                for x in 0..cw {
                    if !clip.contains(bx, by, bw, bh, (cx + x) as f32 + ox, (cy + y) as f32 + oy) {
                        pixels[y * cw + x][3] = 0;
                        shadow_layer[y * cw + x][3] = 0;
                    }
                }
            }
        }
        // `mask-mode`: 画像とグラデーションは不透明度で隠し、`luminance` は明るさも掛ける。
        let luminance = item.effects().mask_luminance;
        // Mask gradient: alpha scaled by the mask.
        if let Some(mask) = &mask_gradient {
            for y in 0..ch {
                for x in 0..cw {
                    let fx = ((cx + x) as f32 + ox - bx) / bw.max(1.0);
                    let fy = ((cy + y) as f32 + oy - by) / bh.max(1.0);
                    let m = mask.sample(fx, fy);
                    let factor = mask_share(luminance, [m.r, m.g, m.b, m.a]);
                    let idx = y * cw + x;
                    pixels[idx][3] = (u32::from(pixels[idx][3]) * factor / 255) as u8;
                    shadow_layer[idx][3] = (u32::from(shadow_layer[idx][3]) * factor / 255) as u8;
                }
            }
        }
        // Mask image: stretched over the item box.
        let mask_source = mask_image.clone();
        let mask_image = mask_image.and_then(|mask| match self.images.get(&mask, None) {
            Ok(pixels) => {
                if pixels.width() < mask.width() || pixels.height() < mask.height() {
                    self.images.shrunk += 1;
                }
                Some(pixels)
            }
            Err(kind) => {
                self.report.image_failed(mask.id(), mask.href(), kind);
                None
            }
        });
        if let Some(mask) = &mask_image {
            let pixelated = matches!(item, Piece::Image(img)
                if img.image_rendering() == ImageRendering::Pixelated);
            let at = ((cx as f32 + ox - bx), (cy as f32 + oy - by));
            let stretched = sample::stretched(
                mask,
                (bw, bh),
                at,
                (cw, ch),
                pixelated,
                self.images.cancel.as_ref(),
            );
            if let (None, Some(image)) = (&stretched, &mask_source) {
                // 画素の形が分からないマスクは、画像と同じく描けなかったと知らせる。
                self.report
                    .image_failed(image.id(), image.href(), ErrorKind::InvalidInput);
            }
            if let Some((mask, (left, top))) = stretched {
                // 箱の外の画素は、箱の端の値を使う。
                let inside = |v: f32, from: u32, length: u32| {
                    let v = (v + 1e-3).floor().max(0.0) as u32;
                    v.saturating_sub(from).min(length - 1) as usize
                };
                for y in 0..ch {
                    for x in 0..cw {
                        let mx = inside(at.0 + x as f32, left, mask.width());
                        let my = inside(at.1 + y as f32, top, mask.height());
                        let i = (my * mask.width() as usize + mx) * 4;
                        if let Some(&[r, g, b, a]) = mask.data().get(i..i + 4) {
                            let factor = premultiplied_mask_share(luminance, [r, g, b, a]);
                            let idx = y * cw + x;
                            pixels[idx][3] = (u32::from(pixels[idx][3]) * factor / 255) as u8;
                            shadow_layer[idx][3] =
                                (u32::from(shadow_layer[idx][3]) * factor / 255) as u8;
                        }
                    }
                }
            }
        }
        // Composite shadow under item. With no shadow the layer under it is
        // empty, and an item put on an empty layer is the item.
        let composed = if all_shadows.iter().all(|shadow| shadow.inset) {
            pixels
        } else {
            for (dst, src) in shadow_layer.iter_mut().zip(pixels.iter()) {
                over_straight(dst, *src);
            }
            shadow_layer
        };
        let dest = pixmap.pixels_mut();
        // Ranges without their end: an inclusive one is checked on every step.
        for py in top..bottom + 1 {
            if stopped(self.images.cancel.as_ref()) {
                return;
            }
            for px in left..right + 1 {
                // Outside the layer: outside the part that was worked out.
                let src = if smooth {
                    let (x, y) = place(px, py);
                    let at = (x - part.x0 as f32, y - part.y0 as f32);
                    sample::between(&composed, (cw, ch), at)
                } else {
                    let (lx, ly) = source(px, py);
                    let (x, y) = (i64::from(lx) - part.x0, i64::from(ly) - part.y0);
                    if x < 0 || y < 0 || x as usize >= cw || y as usize >= ch {
                        continue;
                    }
                    composed[y as usize * cw + x as usize]
                };
                let a = u32::from(src[3]);
                if a == 0 {
                    continue;
                }
                let idx = (py * pw + px) as usize;
                dest[idx] = put_over(dest[idx], src, a, blend);
            }
        }
    }
}

fn draw_rect(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    r: &hayate_kumihan::RectPlacement,
    images: &mut ImageCache,
) {
    let cancel = images.cancel.as_ref();
    let (columns, by_column) = &mut images.gradient_columns;
    if r.rect().width <= 0.0 || r.rect().height <= 0.0 {
        return;
    }
    if let Some(gradient) = r.effects().gradient.as_ref() {
        // Per-pixel gradient sampling (boxes are page-bounded).
        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        let radii = r.corner_radii();
        let pixels = pixmap.pixels_mut();
        let x0 = r.rect().x.floor() as i32;
        let y0 = r.rect().y.floor() as i32;
        let x1 = (r.rect().x + r.rect().width).ceil() as i32;
        let y1 = (r.rect().y + r.rect().height).ceil() as i32;
        // 敷き詰めは、列ごとの位置を 1 度だけ求める。
        let tile = r.effects().tile;
        let box_width = r.rect().width;
        let box_height = r.rect().height;
        // 1 枚の中の位置（割合）。敷き詰めが無ければ、箱の中の位置。
        let across = |px: i32| {
            let at = px as f32 + 0.5 - r.rect().x;
            match tile {
                Some(tile) => in_tile(at, tile.rect.x, tile.rect.width, tile.step_x),
                None => Some(at / box_width),
            }
        };
        let down = |py: i32| {
            let at = py as f32 + 0.5 - r.rect().y;
            match tile {
                Some(tile) => in_tile(at, tile.rect.y, tile.rect.height, tile.step_y),
                None => Some(at / box_height),
            }
        };
        let (left, right) = (x0.max(0), x1.min(pw).max(x0.max(0)));
        columns.clear();
        columns.extend((left..right).map(across));
        // 角の丸くない箱は、内外を列と行で 1 度ずつ見れば足りる。
        let square = radii.iter().all(|radius| *radius <= 0.0);
        let spans = |from: f32, length: f32, pixel: i32| {
            (from..=from + length).contains(&(pixel as f32 + 0.5))
        };
        if square {
            for (px, fx) in (left..right).zip(columns.iter_mut()) {
                if !spans(r.rect().x, box_width, px) {
                    *fx = None;
                }
            }
        }
        // 軸に沿った線形グラデーションは、列か行ごとに 1 色。
        let along = axis_of(gradient);
        by_column.clear();
        if let Some(Axis::Across) = along {
            by_column.extend(
                columns
                    .iter()
                    .map(|fx| fx.map_or(Color::TRANSPARENT, |fx| gradient.sample(fx, 0.5))),
            );
        }
        // 画素の輪では、作業場を長さの決まった並びとして読む。
        let (columns, by_column) = (columns.as_slice(), by_column.as_slice());
        // 小さい 1 枚が画素の整数倍の間隔で並べば、色は繰り返すので、1 度出した色を使う。
        let period = tile
            .filter(|_| along.is_none())
            .and_then(|tile| Some((whole_step(tile.step_x)?, whole_step(tile.step_y)?)))
            .filter(|&(w, h)| w.saturating_mul(h) <= KEPT_TILE);
        let mut kept: Vec<Option<Color>> = period.map_or_else(Vec::new, |(w, h)| vec![None; w * h]);
        for py in y0.max(0)..y1.min(ph) {
            if stopped(cancel) {
                return;
            }
            let Some(fy) = down(py) else {
                continue;
            };
            if square && !spans(r.rect().y, box_height, py) {
                continue;
            }
            let row = match along {
                Some(Axis::Down) => gradient.sample(0.5, fy),
                _ => Color::TRANSPARENT,
            };
            for px in left..right {
                let column = (px - left) as usize;
                let Some(fx) = columns[column] else {
                    continue;
                };
                if !square
                    && !inside_rounded(
                        r.rect().x,
                        r.rect().y,
                        r.rect().width,
                        r.rect().height,
                        radii,
                        px as f32 + 0.5,
                        py as f32 + 0.5,
                    )
                {
                    continue;
                }
                let color = match (along, period) {
                    (Some(Axis::Across), _) => by_column[column],
                    (Some(Axis::Down), _) => row,
                    (None, Some((w, h))) => {
                        let at = (py - y0.max(0)) as usize % h * w + column % w;
                        *kept[at].get_or_insert_with(|| gradient.sample(fx, fy))
                    }
                    (None, None) => gradient.sample(fx, fy),
                };
                let a = u32::from(color.a);
                if a == 0 {
                    continue;
                }
                let idx = (py * pw + px) as usize;
                let dst = pixels[idx];
                let inv = 255 - a;
                let out = [
                    ((u32::from(dst.red()) * inv + u32::from(color.r) * a) / 255) as u8,
                    ((u32::from(dst.green()) * inv + u32::from(color.g) * a) / 255) as u8,
                    ((u32::from(dst.blue()) * inv + u32::from(color.b) * a) / 255) as u8,
                ];
                let out_a = (a + u32::from(dst.alpha()) * inv / 255) as u8;
                pixels[idx] =
                    tiny_skia::PremultipliedColorU8::from_rgba(out[0], out[1], out[2], out_a)
                        .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
            }
        }
        return;
    }
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(r.color().r, r.color().g, r.color().b, r.color().a);
    paint.anti_alias = true;
    let radii = r.corner_radii();
    if radii.iter().any(|rad| *rad > 0.5) {
        let path = rounded_rect_path(
            r.rect().x,
            r.rect().y,
            r.rect().width,
            r.rect().height,
            radii,
        );
        if let Some(path) = path {
            pixmap.fill_path(
                &path,
                &paint,
                tiny_skia::FillRule::Winding,
                tiny_skia::Transform::identity(),
                None,
            );
        }
    } else if let Some(rect) =
        tiny_skia::Rect::from_xywh(r.rect().x, r.rect().y, r.rect().width, r.rect().height)
    {
        pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
    }
}

/// The direction a linear gradient changes in, when it is one of the axes.
#[derive(Clone, Copy)]
enum Axis {
    Across,
    Down,
}

fn axis_of(gradient: &Gradient) -> Option<Axis> {
    let GradientKind::Linear { angle_deg } = gradient.kind else {
        return None;
    };
    if angle_deg.rem_euclid(180.0) == 90.0 {
        Some(Axis::Across)
    } else if angle_deg.rem_euclid(180.0) == 0.0 {
        Some(Axis::Down)
    } else {
        None
    }
}

/// A step of whole pixels: the tiles then lie the same way on the pixels.
fn whole_step(step: Option<f32>) -> Option<usize> {
    step.filter(|step| *step >= 1.0 && step.fract() == 0.0 && *step <= KEPT_TILE as f32)
        .map(|step| step as usize)
}

/// How far `at`, from the edge of an item, lies into the tile it falls on, as
/// a share of the tile; `None` between the tiles and outside a single one.
fn in_tile(at: f32, start: f32, size: f32, step: Option<f32>) -> Option<f32> {
    let into = f64::from(at) - f64::from(start);
    let into = match step {
        Some(step) if step > 0.0 => into.rem_euclid(f64::from(step)),
        _ => into,
    };
    let share = into / f64::from(size);
    (0.0..1.0).contains(&share).then_some(share as f32)
}

fn inside_rounded(x: f32, y: f32, w: f32, h: f32, radii: [f32; 4], px: f32, py: f32) -> bool {
    if px < x || px > x + w || py < y || py > y + h {
        return false;
    }
    // Corner checks (TL, TR, BR, BL).
    let corners = [
        (
            radii[0],
            x + radii[0],
            y + radii[0],
            px < x + radii[0] && py < y + radii[0],
        ),
        (
            radii[1],
            x + w - radii[1],
            y + radii[1],
            px > x + w - radii[1] && py < y + radii[1],
        ),
        (
            radii[2],
            x + w - radii[2],
            y + h - radii[2],
            px > x + w - radii[2] && py > y + h - radii[2],
        ),
        (
            radii[3],
            x + radii[3],
            y + h - radii[3],
            px < x + radii[3] && py > y + h - radii[3],
        ),
    ];
    for (rad, cx, cy, in_corner) in corners {
        if in_corner && rad > 0.0 && (px - cx).powi(2) + (py - cy).powi(2) > rad * rad {
            return false;
        }
    }
    true
}

/// 角ごとに半径を持つ矩形の中の点かを返す。半径は、辺の長さを超える分を CSS と同じく一律に縮める。
fn rounded_box((x, y, w, h): (f32, f32, f32, f32), radii: [f32; 4]) -> impl Fn(f32, f32) -> bool {
    let [tl, tr, br, bl] = radii.map(|r| r.max(0.0));
    let fit = |length: f32, sum: f32| if sum > length { length / sum } else { 1.0 };
    let scale = fit(w, tl + tr)
        .min(fit(w, bl + br))
        .min(fit(h, tl + bl))
        .min(fit(h, tr + br));
    // 左上、右上、右下、左下の角の、中心と半径。
    let corners = [
        (tl * scale, false, false),
        (tr * scale, true, false),
        (br * scale, true, true),
        (bl * scale, false, true),
    ]
    .map(|(r, right, bottom)| {
        let cx = if right { x + w - r } else { x + r };
        let cy = if bottom { y + h - r } else { y + r };
        (cx, cy, r, right, bottom)
    });
    move |px, py| {
        if px < x || px > x + w || py < y || py > y + h {
            return false;
        }
        corners.iter().all(|&(cx, cy, r, right, bottom)| {
            let beyond_x = if right { px > cx } else { px < cx };
            let beyond_y = if bottom { py > cy } else { py < cy };
            !(beyond_x && beyond_y) || (px - cx).powi(2) + (py - cy).powi(2) <= r * r
        })
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radii: [f32; 4]) -> Option<tiny_skia::Path> {
    let max_r = (w / 2.0).min(h / 2.0);
    let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, max_r));
    let mut pb = tiny_skia::PathBuilder::new();
    // 四分円を 3 次ベジェで近似する (2 次では角が円より外へ膨らみ、枠の弧とそろわない)。
    // `K` は端点から制御点までの長さと半径の比。
    const K: f32 = 0.552_284_8;
    pb.move_to(x + tl, y);
    pb.line_to(x + w - tr, y);
    let (right, bottom) = (x + w, y + h);
    pb.cubic_to(
        right - tr + tr * K,
        y,
        right,
        y + tr - tr * K,
        right,
        y + tr,
    );
    pb.line_to(right, bottom - br);
    pb.cubic_to(
        right,
        bottom - br + br * K,
        right - br + br * K,
        bottom,
        right - br,
        bottom,
    );
    pb.line_to(x + bl, bottom);
    pb.cubic_to(
        x + bl - bl * K,
        bottom,
        x,
        bottom - bl + bl * K,
        x,
        bottom - bl,
    );
    pb.line_to(x, y + tl);
    pb.cubic_to(x, y + tl - tl * K, x + tl - tl * K, y, x + tl, y);
    pb.close();
    pb.finish()
}

fn apply_backdrop_filter(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    r: &hayate_kumihan::RectPlacement,
    wanted: bool,
    drawn: Option<Area>,
    effect_pixels: &mut u64,
    effect_limit: u64,
    cancel: Option<&CancelToken>,
) -> bool {
    let pw = pixmap.width() as usize;
    let ph = pixmap.height() as usize;
    let x0 = (r.rect().x.floor() as i32).max(0) as usize;
    let y0 = (r.rect().y.floor() as i32).max(0) as usize;
    let x1 = ((r.rect().x + r.rect().width).ceil() as i32).clamp(0, pw as i32) as usize;
    let y1 = ((r.rect().y + r.rect().height).ceil() as i32).clamp(0, ph as i32) as usize;
    if x1 <= x0 || y1 <= y0 {
        return true;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    // The page's effect budget: a backdrop filter past it is not applied.
    let cost = (w as u64) * (h as u64) * (r.effects().backdrop_filter.len() as u64).max(1);
    if effect_pixels.saturating_add(cost) > effect_limit {
        return false;
    }
    *effect_pixels += cost;
    if !wanted {
        return true;
    }
    // Only the part of the region that is drawn is worked out. What is drawn
    // already reaches as far past what is shown as the blurs read (see
    // `Renderer::backdrop_reach`).
    let (x0, y0, w, h) = match drawn {
        None => (x0, y0, w, h),
        Some(drawn) => {
            let part = Area::sized(x0 as i64, y0 as i64, w as u32, h as u32).intersection(drawn);
            if part.is_empty() {
                return true;
            }
            (
                part.x0 as usize,
                part.y0 as usize,
                (part.x1 - part.x0) as usize,
                (part.y1 - part.y0) as usize,
            )
        }
    };
    let (x1, y1) = (x0 + w, y0 + h);
    let mut region: Vec<[u8; 4]> = Vec::with_capacity(w * h);
    {
        let pixels = pixmap.as_ref().pixels();
        for y in y0..y1 {
            for x in x0..x1 {
                let p = pixels[y * pw + x];
                region.push([p.red(), p.green(), p.blue(), 255]);
            }
        }
    }
    for filter in &r.effects().backdrop_filter {
        if stopped(cancel) {
            return true;
        }
        match filter {
            FilterFn::Blur(radius) => {
                box_blur(&mut region, w, h, filter_blur_radius(*radius), cancel);
            }
            FilterFn::DropShadow(_) => {}
            other => {
                for px in region.iter_mut() {
                    *px = other.apply_pixel(*px);
                }
            }
        }
    }
    let pixels = pixmap.pixels_mut();
    for (i, px) in region.iter().enumerate() {
        let x = x0 + i % w;
        let y = y0 + i / w;
        pixels[y * pw + x] = tiny_skia::PremultipliedColorU8::from_rgba(px[0], px[1], px[2], 255)
            .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
    }
    true
}

// 時間を比で確かめる道具は、kumihan の単体テストと同じファイルを使う。
#[cfg(test)]
#[path = "../../kumihan/src/test_scaling.rs"]
mod test_scaling;

/// [`Renderer`] を別のスレッドへ渡せなくする変更は、ここでコンパイルに失敗する。
const _: () = {
    const fn send<T: Send>() {}
    send::<Renderer>();
};

#[cfg(test)]
mod tests {
    /// The image drawn pixel by pixel, each one turned and checked on its own.
    fn draw_one_by_one(
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        rgba: &[[u8; 4]],
        (w, h): (u32, u32),
        (ox, oy): (i32, i32),
        rotate: Quarter,
    ) {
        let (pw, ph) = (i64::from(pixmap.width()), i64::from(pixmap.height()));
        for y in 0..i64::from(h) {
            for x in 0..i64::from(w) {
                let color = rgba[(y * i64::from(w) + x) as usize];
                let (dx, dy) = match rotate {
                    Quarter::None => (x, y),
                    Quarter::Clockwise => (i64::from(h) - 1 - y, x),
                    Quarter::Counterclockwise => (y, i64::from(w) - 1 - x),
                };
                let (px, py) = (i64::from(ox) + dx, i64::from(oy) + dy);
                if color[3] != 0 && (0..pw).contains(&px) && (0..ph).contains(&py) {
                    let at = (py * pw + px) as usize;
                    over(
                        &mut pixmap.pixels_mut()[at],
                        [color[0], color[1], color[2]],
                        u32::from(color[3]),
                    );
                }
            }
        }
    }

    #[test]
    fn glyph_images_partly_outside_the_page_are_cut_at_its_edges() {
        let (w, h) = (5u32, 3u32);
        let mask: Vec<u8> = (0..w * h).map(|i| (i * 17) as u8).collect();
        let rgba: Vec<u8> = mask.iter().flat_map(|&a| [a / 2, a / 3, a, a]).collect();
        let ink = [40, 80, 120, 200];
        let as_colors = |alpha: &dyn Fn(u8) -> [u8; 4]| -> Vec<[u8; 4]> {
            mask.iter().map(|&m| alpha(m)).collect()
        };
        let from_mask = as_colors(&|m| [ink[0], ink[1], ink[2], (u32::from(m) * 200 / 255) as u8]);
        let from_rgba = as_colors(&|a| [a / 2, a / 3, a, a]);
        let blank = || {
            let mut page = tiny_skia::Pixmap::new(7, 6).unwrap();
            page.fill(tiny_skia::Color::from_rgba8(10, 200, 30, 128));
            page
        };
        let places = (-7..=8).chain([i32::MIN, i32::MAX]);
        for rotate in [Quarter::None, Quarter::Clockwise, Quarter::Counterclockwise] {
            for ox in places.clone() {
                for oy in places.clone() {
                    let (mut drawn, mut expected) = (blank(), blank());
                    blit_mask(&mut drawn.as_mut(), &mask, w, h, ox, oy, rotate, ink);
                    draw_one_by_one(&mut expected.as_mut(), &from_mask, (w, h), (ox, oy), rotate);
                    assert_eq!(drawn.data(), expected.data(), "mask {ox} {oy}");

                    let (mut drawn, mut expected) = (blank(), blank());
                    blit_color(&mut drawn.as_mut(), &rgba, w, h, ox, oy, rotate);
                    draw_one_by_one(&mut expected.as_mut(), &from_rgba, (w, h), (ox, oy), rotate);
                    assert_eq!(drawn.data(), expected.data(), "color {ox} {oy}");
                }
            }
        }
        // An image cut short draws the pixels it has.
        let mut page = blank();
        blit_color(&mut page.as_mut(), &rgba[..10], w, h, 0, 0, Quarter::None);
        assert_ne!(page.data(), blank().data());
    }

    use super::*;

    /// The blur as it was written before the sliding window: every window
    /// is added up again, so the cost is `w × h × radius`.
    fn box_blur_reference(pixels: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
        if radius == 0 || w == 0 || h == 0 {
            return;
        }
        // Two separable passes approximate a Gaussian well enough
        // for shadows and filter: blur().
        for _ in 0..2 {
            let src = pixels.to_vec();
            for y in 0..h {
                for x in 0..w {
                    let mut sum = [0u32; 4];
                    let mut count = 0u32;
                    for dx in -(radius as i32)..=(radius as i32) {
                        let sx = x as i32 + dx;
                        if sx >= 0 && (sx as usize) < w {
                            let p = src[y * w + sx as usize];
                            // Premultiply by alpha so transparent
                            // pixels do not bleed colour.
                            for c in 0..3 {
                                sum[c] += u32::from(p[c]) * u32::from(p[3]) / 255;
                            }
                            sum[3] += u32::from(p[3]);
                            count += 1;
                        }
                    }
                    let a = sum[3] / count.max(1);
                    let mut out = [0u8; 4];
                    for c in 0..3 {
                        out[c] = if a > 0 {
                            ((sum[c] / count.max(1)) * 255 / a.max(1)).min(255) as u8
                        } else {
                            0
                        };
                    }
                    out[3] = a as u8;
                    pixels[y * w + x] = out;
                }
            }
            let src = pixels.to_vec();
            for y in 0..h {
                for x in 0..w {
                    let mut sum = [0u32; 4];
                    let mut count = 0u32;
                    for dy in -(radius as i32)..=(radius as i32) {
                        let sy = y as i32 + dy;
                        if sy >= 0 && (sy as usize) < h {
                            let p = src[sy as usize * w + x];
                            for c in 0..3 {
                                sum[c] += u32::from(p[c]) * u32::from(p[3]) / 255;
                            }
                            sum[3] += u32::from(p[3]);
                            count += 1;
                        }
                    }
                    let a = sum[3] / count.max(1);
                    let mut out = [0u8; 4];
                    for c in 0..3 {
                        out[c] = if a > 0 {
                            ((sum[c] / count.max(1)) * 255 / a.max(1)).min(255) as u8
                        } else {
                            0
                        };
                    }
                    out[3] = a as u8;
                    pixels[y * w + x] = out;
                }
            }
        }
    }

    #[test]
    fn the_sliding_blur_is_the_same_as_adding_up_every_window() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..300 {
            let w = 1 + (next() % 23) as usize;
            let h = 1 + (next() % 23) as usize;
            // radii from 1 to a few times the image, and 0 (nothing to do)
            let radius = (next() % 70) as usize;
            let mut image: Vec<[u8; 4]> = (0..w * h)
                .map(|_| {
                    let v = next();
                    // a third of the pixels are fully transparent, the rest anything
                    if v % 3 == 0 {
                        [0, 0, 0, 0]
                    } else {
                        [
                            (v >> 8) as u8,
                            (v >> 16) as u8,
                            (v >> 24) as u8,
                            (v >> 32) as u8,
                        ]
                    }
                })
                .collect();
            if round % 5 == 0 {
                // opaque, so alpha is 255 everywhere
                for p in image.iter_mut() {
                    p[3] = 255;
                }
            }
            let mut expected = image.clone();
            box_blur_reference(&mut expected, w, h, radius);
            let mut got = image.clone();
            box_blur(&mut got, w, h, radius, None);
            assert_eq!(got, expected, "{w}x{h} radius {radius}");
        }
    }

    #[test]
    fn blur_reciprocal_matches_integer_division_up_to_limit() {
        for count in 1..=BLUR_MAX_RECIP_COUNT {
            let recip = blur_recip(count);
            for q in 0u32..=255 {
                let exact = q * count;
                assert_eq!(blur_div_recip(exact, recip), q, "count={count} sum={exact}");
                if q > 0 {
                    let below = exact - 1;
                    assert_eq!(
                        blur_div_recip(below, recip),
                        q - 1,
                        "count={count} sum={below}"
                    );
                }
            }
        }
        assert_eq!(BLUR_UNPREMUL[0], 0);
        for a in 1u32..=255 {
            let inv = BLUR_UNPREMUL[a as usize];
            for q in 0..=a {
                assert_eq!((q * inv) >> 16, (q * 255) / a, "a={a} q={q}");
            }
        }
    }

    #[test]
    fn box_blur_matches_reference_on_edge_and_batched_cases() {
        let check = |label: &str, w: usize, h: usize, radius: usize, img: &[[u8; 4]]| {
            let mut expected = img.to_vec();
            box_blur_reference(&mut expected, w, h, radius);
            let mut got = img.to_vec();
            box_blur(&mut got, w, h, radius, None);
            assert_eq!(got, expected, "{label} {w}x{h} r={radius}");
        };
        for &(w, h) in &[
            (1, 1),
            (17, 1),
            (1, 17),
            (3, 20),
            (20, 3),
            (16, 20),
            (25, 20),
        ] {
            for &r in &[0, 1, 4, 8, 12, 30] {
                let clear = vec![[0u8; 4]; w * h];
                check("all-clear", w, h, r, &clear);
                let dirty = vec![[123u8, 45, 67, 0]; w * h];
                check("dirty-clear", w, h, r, &dirty);
            }
        }
        let mut seed = 0xD1B5_4A32_D192_ED03u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for &(w, h) in &[
            (1, 1),
            (17, 1),
            (1, 17),
            (5, 5),
            (8, 20),
            (16, 25),
            (25, 19),
        ] {
            for &r in &[0, 1, 2, 4, 8, 12, 32] {
                let opaque: Vec<[u8; 4]> = (0..w * h)
                    .map(|_| {
                        let v = next();
                        [(v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8, 255]
                    })
                    .collect();
                check("opaque", w, h, r, &opaque);
                let mut sparse = vec![[99u8, 88, 77, 0]; w * h];
                sparse[(h / 2) * w + (w / 2)] = [200, 100, 50, 180];
                check("sparse-dirty", w, h, r, &sparse);
            }
        }
        let (w, h) = (33usize, 25usize);
        let mut mixed = vec![[0u8; 4]; w * h];
        for y in 0..h {
            for x in 8..16 {
                let v = next();
                mixed[y * w + x] = [(v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8, 255];
            }
            for x in 20..28 {
                let v = next();
                mixed[y * w + x] = [
                    (v >> 8) as u8,
                    (v >> 16) as u8,
                    (v >> 24) as u8,
                    (v >> 32) as u8,
                ];
            }
        }
        for &r in &[0, 1, 4, 16, 64] {
            check("mixed-strips", w, h, r, &mixed);
        }
    }

    #[test]
    fn a_radius_without_bounds_blurs_like_one_of_the_longest_side() {
        let (w, h) = (20usize, 24usize);
        let mut image = vec![[0u8; 4]; w * h];
        for y in 5..15 {
            for x in 3..12 {
                image[y * w + x] = [200, (x * 9) as u8, (y * 7) as u8, 128 + y as u8];
            }
        }
        let mut expected = image.clone();
        box_blur_reference(&mut expected, w, h, w.max(h));
        for radius in [h, usize::MAX / 2, usize::MAX] {
            let mut got = image.clone();
            box_blur(&mut got, w, h, radius, None);
            assert_eq!(got, expected, "{radius}");
        }
    }

    #[test]
    fn a_huge_radius_costs_no_more_than_a_small_one() {
        // 2000 × 2000 with a radius of 1000: 4 Mpx × 1000 steps if every window were added up again.
        // 決まった秒数ではなく、同じ画像を半径 10 でぼかした時間との比で確かめる。
        let (w, h) = (2000usize, 2000usize);
        let blur = |radius: usize| {
            let mut image = vec![[0u8, 0, 0, 255]; w * h];
            image[w * h / 2] = [255, 255, 255, 255];
            let start = crate::test_scaling::Stopwatch::start();
            box_blur(&mut image, w, h, radius, None);
            let took = start.elapsed();
            // the picture is opaque, and stays so
            assert!(image.iter().all(|p| p[3] == 255));
            took
        };
        crate::test_scaling::assert_within_factor(
            "radius 1000 against radius 10",
            4.0,
            || blur(1000),
            || blur(10),
        );
    }

    /// 縦書きの本の 1 章を、テスト用のフォントだけで組む。
    fn vertical_page(body: &str) -> (hayate_kumihan::Engine, Page) {
        vertical_page_with(
            include_bytes!("../../kumihan/tests/fonts/HayateTestSerif.ttf"),
            body,
        )
    }

    fn vertical_page_with(font: &[u8], body: &str) -> (hayate_kumihan::Engine, Page) {
        use hayate_kumihan::{BookBuilder, Engine, LayoutSettings, WritingMode};
        let mut engine = Engine::builder().max_layout_threads(1).build();
        let family = engine
            .load_user_font_bytes(font)
            .expect("test font")
            .families
            .remove(0);
        let book = BookBuilder::new()
            .writing_mode(WritingMode::Vertical)
            .chapter_html(
                "OEBPS/chap1.xhtml",
                format!("<html><body><p>{body}</p></body></html>"),
            )
            .build()
            .unwrap();
        let mut settings = LayoutSettings::default();
        settings.page_width = 400.0;
        settings.page_height = 600.0;
        settings.margin = Some(40.0);
        settings.font_size = 40.0;
        settings.font_family = family;
        let page = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .expect("layout")
            .pages
            .remove(0);
        (engine, page)
    }

    /// 影のある四角を 1 つだけ組んだページ。`shadow_css` が `box-shadow` の値。
    fn page_with_shadows(shadow_css: &str) -> (hayate_kumihan::Engine, Page) {
        vertical_page(&format!(
            "あ</p><div style=\"width:240px;height:240px;background:#ccc;box-shadow:{shadow_css}\">い</div><p>う"
        ))
    }

    fn effect_rect(page: &Page) -> RectPlacement {
        page.items()
            .find_map(|i| match i {
                Item::Rect(r) if !r.effects().shadow.is_empty() => Some(r.to_placement()),
                _ => None,
            })
            .expect("a rectangle with a shadow")
    }

    fn glyphs_of(page: &Page) -> impl Iterator<Item = Glyph<'_>> {
        page.items()
            .filter_map(|item| match item {
                Item::Glyphs(run) => Some(run),
                _ => None,
            })
            .flat_map(|run| run.glyphs())
    }

    #[test]
    fn shadows_past_the_eighth_are_not_drawn() {
        let shadows = |n: usize| {
            (0..n)
                .map(|k| format!("{}px 0 0 0 rgb(255,0,0)", 10 + 4 * k))
                .collect::<Vec<_>>()
                .join(",")
        };
        let render = |css: &str| {
            let (_engine, page) = page_with_shadows(css);
            let pixmap = Renderer::new()
                .render(&page, &RenderOptions::new(1.0))
                .unwrap()
                .into_pixmap();
            pixmap.data().to_vec()
        };
        let eight = render(&shadows(8));
        let nine = render(&shadows(9));
        let twenty = render(&shadows(20));
        let seven = render(&shadows(7));
        assert_eq!(eight, nine, "the ninth shadow was drawn");
        assert_eq!(eight, twenty, "a shadow past the eighth was drawn");
        assert_ne!(eight, seven, "the eighth shadow was not drawn");
    }

    #[test]
    fn a_page_spends_at_most_its_effect_budget() {
        let (_engine, mut page) = page_with_shadows("6px 6px 4px 0 rgba(0,0,0,0.5)");
        let shadowed = effect_rect(&page);
        let mut renderer = Renderer::new();
        renderer
            .render(&page, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        let once = renderer.effect_pixels;
        assert!(once > 0, "an item with a shadow spends nothing");
        assert!(once * 100 < RenderOptions::MAX_EFFECT_BUDGET, "{once}");
        // a budget of 5 items, and 20 items to draw
        let options = RenderOptions::new(1.0).with_effect_budget(once * 5 + once / 2);
        let mut renderer = Renderer::new();
        page.retain_items(|_| false);
        for _ in 0..20 {
            page.push_rect(shadowed.clone());
        }
        let drawn = renderer.render(&page, &options).unwrap();
        assert_eq!(drawn.report().effect_budget_used(), once * 5);
        assert_eq!(drawn.report().effects_dropped(), 15);
        // the budget is the page's: the next page starts again from zero
        let drawn = renderer.render(&page, &options).unwrap();
        assert_eq!(drawn.report().effect_budget_used(), once * 5);
        // no budget drops every effect
        let none = RenderOptions::new(1.0).with_effect_budget(0);
        let drawn = renderer.render(&page, &none).unwrap();
        assert_eq!(drawn.report().effect_budget_used(), 0);
        assert_eq!(drawn.report().effects_dropped(), 20);
        // a budget past the largest is the largest, which is the default
        let large = RenderOptions::new(1.0).with_effect_budget(u64::MAX);
        assert_eq!(large.effect_budget(), 64 * 1024 * 1024);
        assert_eq!(large, RenderOptions::new(1.0));
    }

    #[test]
    fn the_buffer_is_kept_only_within_its_bytes() {
        let (_engine, page) = vertical_page("あ");
        let window = RenderOptions::new(1.0).with_window(PixelRect::new(0, 0, 8, 8));
        let whole = Renderer::new()
            .render(&page, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        let bytes = whole.data().len() as u64;
        let kept = |max: u64| {
            let mut renderer = Renderer::with_options(RendererOptions::new().with_kept_buffer(max));
            renderer.render(&page, &window).unwrap();
            let kept = renderer.sheet.is_some();
            renderer.release_buffer();
            assert!(renderer.sheet.is_none());
            kept
        };
        assert!(kept(bytes));
        assert!(!kept(bytes - 1));
        assert!(!kept(0));
        let large = RendererOptions::new().with_kept_buffer(u64::MAX);
        assert_eq!(large.kept_buffer(), 256 * 1024 * 1024);
        assert_eq!(RendererOptions::default().kept_buffer(), 64 * 1024 * 1024);
    }

    #[test]
    fn a_backdrop_filter_spends_from_the_same_budget() {
        let (_engine, page) = vertical_page(
            "あ</p><div style=\"width:240px;height:240px;background:rgba(255,255,255,0.5);backdrop-filter:blur(8px)\">い</div><p>う",
        );
        assert!(page
            .items()
            .any(|i| matches!(i, Item::Rect(r) if !r.effects().backdrop_filter.is_empty())));
        let mut renderer = Renderer::new();
        renderer
            .render(&page, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        assert!(
            renderer.effect_pixels >= 10_000,
            "{}",
            renderer.effect_pixels
        );
        let mut renderer = Renderer::new();
        renderer
            .render(&page, &RenderOptions::new(1.0).with_effect_budget(1000))
            .unwrap()
            .into_pixmap();
        assert_eq!(renderer.effect_pixels, 0);
    }

    /// 1 つの字だけを描いたときの、墨のある列の範囲（x の最小と最大。墨がなければ `None`）。
    fn ink_columns(
        _engine: &mut hayate_kumihan::Engine,
        page: &Page,
        glyph: Glyph<'_>,
    ) -> Option<(u32, u32)> {
        let mut alone = page.clone();
        // 同じ字だけを残す。
        alone.retain_items(|other| {
            matches!(other, Item::Glyphs(run) if run
                .glyphs()
                .all(|other| other.cell() == glyph.cell() && other.glyph_id() == glyph.glyph_id()))
        });
        let pixmap = Renderer::new()
            .render(&alone, &RenderOptions::new(1.0))
            .expect("render")
            .into_pixmap();
        let width = pixmap.width();
        let mut range: Option<(u32, u32)> = None;
        for (i, p) in pixmap.pixels().iter().enumerate() {
            // 背景は白。少しでも暗ければ墨とみなす。
            if p.red() < 128 {
                let x = i as u32 % width;
                range = Some(range.map_or((x, x), |(lo, hi)| (lo.min(x), hi.max(x))));
            }
        }
        range
    }

    /// その場で足した飾りと、替えた色・位置が、描いた画素に出る。項目の数と順は変わらない。
    #[test]
    fn items_changed_in_place_are_drawn_as_changed() {
        use hayate_kumihan::display::ItemMut;
        use hayate_kumihan::{Color, RectPlacement};

        let (mut engine, mut page) = vertical_page("一");
        page.push_rect(RectPlacement::new(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Color::rgb(0, 0, 0),
        ));
        fn glyph_of(page: &Page) -> Glyph<'_> {
            glyphs_of(page).next().expect("a glyph")
        }
        fn kinds(page: &Page) -> Vec<(std::mem::Discriminant<Item<'_>>, usize)> {
            page.items()
                .map(|item| {
                    let glyphs = match &item {
                        Item::Glyphs(run) => run.glyphs().len(),
                        _ => 1,
                    };
                    (std::mem::discriminant(&item), glyphs)
                })
                .collect()
        }
        let before = page.clone();
        let before_kinds = kinds(&before);
        let (before_left, _) =
            ink_columns(&mut engine, &page, glyph_of(&page)).expect("ink before");

        page.for_each_item_mut(|item| match item {
            ItemMut::Glyph(mut glyph) => {
                glyph.effects_mut().transform = Some(Transform::translate(-40.0, 0.0));
            }
            ItemMut::Rect(rect) => {
                *rect = rect
                    .clone()
                    .with_rect(Rect::new(20.0, 30.0, 10.0, 10.0))
                    .with_color(Color::rgb(255, 0, 0));
            }
            _ => {}
        });

        assert_eq!(kinds(&page), before_kinds);
        let (after_left, _) = ink_columns(&mut engine, &page, glyph_of(&page)).expect("ink after");
        assert_eq!(before_left - after_left, 40, "the glyph did not move");
        let pixmap = Renderer::new()
            .render(&page, &RenderOptions::new(1.0))
            .expect("render")
            .into_pixmap();
        let at = |x, y| {
            let pixel = pixmap.pixel(x, y).expect("inside the page");
            (pixel.red(), pixel.green(), pixel.blue())
        };
        assert_eq!(at(25, 35), (255, 0, 0));
        assert_eq!(at(5, 5), (255, 255, 255));
    }

    /// 線を低い位置に持つ字体でも、回したダッシュの墨は列の中央に来る。
    #[test]
    fn a_turned_dash_is_centred_on_its_column() {
        let (mut engine, page) = vertical_page_with(
            include_bytes!("../../kumihan/tests/fonts/HayateTestDash.ttf"),
            "\u{3042}\u{2014}\u{2014}\u{3044}",
        );
        let dash = glyphs_of(&page)
            .find(|g| g.source_char() == '\u{2014}')
            .expect("a dash");
        assert_eq!(dash.orientation(), GlyphOrientation::Sideways);
        let cell = dash.cell();
        let (left, right) = ink_columns(&mut engine, &page, dash).expect("ink");
        let ink = (left + right + 1) as f32 / 2.0;
        let column = cell.x + cell.width / 2.0;
        assert!((ink - column).abs() <= 1.5, "ink {ink}, column {column}");
    }

    #[test]
    fn sideways_latin_letters_share_one_baseline() {
        let (mut engine, page) = vertical_page("Hayate Kumihan");
        let glyphs: Vec<Glyph<'_>> = glyphs_of(&page)
            .filter(|g| g.orientation() == GlyphOrientation::Sideways)
            .collect();
        assert_eq!(
            glyphs.iter().map(|g| g.source_char()).collect::<String>(),
            "HayateKumihan"
        );
        // 倒した字の左の端が基線の側。基線に平らに乗る字（H K i m h n u）は、
        // 字の画像の大きさにかかわらず同じ列から墨が始まる。
        let mut flat = Vec::new();
        for g in &glyphs {
            if "HKimhnu".contains(g.source_char()) {
                let (left, _) = ink_columns(&mut engine, &page, *g).expect("ink");
                flat.push((g.source_char(), left));
            }
        }
        assert_eq!(flat.len(), 7, "H K u m i h n の 7 字: {flat:?}");
        let base = flat[0].1 as i32;
        for (ch, left) in &flat {
            assert!(
                (*left as i32 - base).abs() <= 1,
                "{ch} の基線側の端 x={left} が H の x={base} からずれている: {flat:?}"
            );
        }
        // 丸い字（a t e）は基線をわずかに越えるだけで、基線から 2px 以内に収まる。
        for g in &glyphs {
            if "ate".contains(g.source_char()) {
                let (left, _) = ink_columns(&mut engine, &page, *g).expect("ink");
                assert!(
                    (left as i32 - base).abs() <= 2,
                    "{} の基線側の端 x={left} が基線 x={base} から離れている",
                    g.source_char()
                );
            }
        }
        // 基線は枠の中の 0.88em の位置（font_size 40 で枠の左端から 4.8px）にある。
        let g = glyphs[0];
        let cell = g.cell();
        let expected = cell.x + (cell.width + g.font_size()) / 2.0 - g.font_size() * 0.88;
        assert!(
            (base as f32 - expected).abs() <= 1.5,
            "基線 x={base} が式の値 {expected} と合わない"
        );
    }

    #[test]
    fn a_panic_while_drawing_is_an_error() {
        let error = catch_render::<()>(|| panic!("injected render fault")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Panicked);
        assert!(error.to_string().contains("injected render fault"));
    }

    #[test]
    fn a_page_that_is_too_large_is_an_error() {
        let mut renderer = Renderer::new();
        let page = Page::new(16384.0, 16384.0);
        let error = renderer
            .render(&page, &RenderOptions::new(1.0))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn a_small_page_renders_on_its_background() {
        let mut renderer = Renderer::new();
        let page = Page::new(8.0, 4.0);
        let pixmap = renderer
            .render(&page, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        assert_eq!((pixmap.width(), pixmap.height()), (8, 4));
    }

    /// An engine that has the test font, and settings that use it, so that a
    /// test does not depend on the fonts of the machine.
    fn engine_and_settings() -> (hayate_kumihan::Engine, hayate_kumihan::LayoutSettings) {
        let mut engine = hayate_kumihan::Engine::new();
        let mut settings = hayate_kumihan::LayoutSettings::default();
        settings.font_family = engine
            .load_user_font_bytes(include_bytes!(
                "../../kumihan/tests/fonts/HayateTestSerif.ttf"
            ))
            .expect("test font")
            .families
            .remove(0);
        (engine, settings)
    }

    #[test]
    fn render_into_draws_the_same_pixels_as_render() {
        use hayate_kumihan::Book;
        let (engine, settings) = engine_and_settings();
        let book = Book::from_html("<h1>見出し</h1><p>本文のページです。</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let page = &pages[0];
        let mut renderer = Renderer::new();
        let expected = renderer
            .render(page, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        // A reused buffer that holds an older page is overdrawn fully.
        let mut buffer = tiny_skia::Pixmap::new(expected.width(), expected.height()).unwrap();
        buffer.fill(tiny_skia::Color::BLACK);
        renderer
            .render_into(page, &mut buffer.as_mut(), &RenderOptions::new(1.0))
            .unwrap();
        assert_eq!(buffer.data(), expected.data());
    }

    /// `factor` 倍の大きさの縦書きのページ。ページの大きさ・字の大きさ・余白と、本文の CSS の
    /// 長さ（`css` の `{}` に `factor` 倍の px を入れる）を同じ倍にして、倍率 `factor` で描いた絵と
    /// 比べる相手を作る。
    fn page_scaled_by(body: &str, factor: f32) -> (hayate_kumihan::Engine, Page) {
        use hayate_kumihan::{BookBuilder, Engine, LayoutSettings, WritingMode};
        let mut engine = Engine::builder().max_layout_threads(1).build();
        let family = engine
            .load_user_font_bytes(include_bytes!(
                "../../kumihan/tests/fonts/HayateTestSerif.ttf"
            ))
            .expect("test font")
            .families
            .remove(0);
        let book = BookBuilder::new()
            .writing_mode(WritingMode::Vertical)
            .chapter_html(
                "OEBPS/chap1.xhtml",
                format!("<html><body>{body}</body></html>"),
            )
            .build()
            .unwrap();
        let mut settings = LayoutSettings::default();
        settings.page_width = 400.0 * factor;
        settings.page_height = 600.0 * factor;
        settings.margin = Some(40.0 * factor);
        settings.font_size = 40.0 * factor;
        settings.font_family = family;
        let page = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .expect("layout")
            .pages
            .remove(0);
        (engine, page)
    }

    /// 四角と影・角の丸み・ぼかしだけのページ（字は除く）。
    fn boxes_only(page: &mut Page) {
        page.retain_items(|item| matches!(item, Item::Rect(_) | Item::Image(_)));
    }

    #[test]
    fn the_pixmap_is_the_page_times_the_scale_rounded_up() {
        let size = |w: f32, h: f32, scale: f32| {
            let pixmap = Renderer::new()
                .render(&Page::new(w, h), &RenderOptions::new(scale))
                .unwrap()
                .into_pixmap();
            (pixmap.width(), pixmap.height())
        };
        assert_eq!(size(600.0, 800.0, 1.0), (600, 800));
        assert_eq!(size(600.0, 800.0, 1.25), (750, 1000));
        assert_eq!(size(600.0, 800.0, 1.5), (900, 1200));
        assert_eq!(size(600.0, 800.0, 2.0), (1200, 1600));
        assert_eq!(size(600.0, 800.0, 3.0), (1800, 2400));
        // A page that is not a whole number of device pixels has the next one.
        assert_eq!(size(600.5, 800.0, 2.0), (1201, 1600));
        assert_eq!(size(10.2, 10.0, 1.0), (11, 10));
        // A product that is a whole number up to `f32` rounding does not get
        // a column of pixels more: 1.1 and 0.1 are not exact in `f32`, and
        // `1000 x 1.1` is 1100.00002 there.
        assert_eq!(size(1000.0, 3000.0, 1.1), (1100, 3300));
        assert_eq!(size(30.0, 3.0, 0.1), (3, 1));
        assert_eq!(size(3.0, 3.0, 1.0 / 3.0), (1, 1));
        // 1/3 of 600 is 200 whatever the rounding of the scale.
        for scale in [1.0f32 / 3.0, 1.0 / 7.0, 0.7, 1.15, 1.35, 2.2, 2.75] {
            let expected = (f64::from(600.0f32) * f64::from(scale) - 0.001).ceil() as u32;
            assert_eq!(size(600.0, 4.0, scale).0, expected, "{scale}");
        }
    }

    #[test]
    fn a_scale_that_is_not_a_number_to_draw_at_is_an_error() {
        let page = Page::new(8.0, 4.0);
        let mut renderer = Renderer::new();
        for scale in [
            0.0,
            -1.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            hayate_kumihan::Fonts::MAX_GLYPH_SCALE * 1.01,
            hayate_kumihan::Fonts::MIN_GLYPH_SCALE * 0.99,
            f32::MAX,
        ] {
            let error = renderer
                .render(&page, &RenderOptions::new(scale))
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput, "{scale}");
            let mut buffer = tiny_skia::Pixmap::new(8, 4).unwrap();
            buffer.fill(tiny_skia::Color::BLACK);
            let error = renderer
                .render_into(&page, &mut buffer.as_mut(), &RenderOptions::new(scale))
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput, "{scale}");
            assert!(
                buffer
                    .pixels()
                    .iter()
                    .all(|p| p.red() == 0 && p.alpha() == 255),
                "the buffer was drawn on at {scale}"
            );
        }
        // the ends of the range are scales
        for scale in [hayate_kumihan::Fonts::MIN_GLYPH_SCALE, 1.0, 16.0] {
            renderer
                .render(&Page::new(8.0, 4.0), &RenderOptions::new(scale))
                .unwrap()
                .into_pixmap();
        }
    }

    #[test]
    fn a_page_that_is_too_large_only_after_the_scale_is_a_limit_error() {
        let mut renderer = Renderer::new();
        // 4000 x 4000 is 16 Mpx; at 3 it is 144 Mpx (and 12000 on a side), past the 64 Mpx.
        let page = Page::new(4000.0, 4000.0);
        let error = renderer
            .render(&page, &RenderOptions::new(3.0))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
        assert!(error.to_string().contains("12000x12000"), "{error}");
        // The limit is 64 Mpi (8192 x 8192): a page of one pixel more is past it,
        // at a scale of 1 and when it is made so by the scale.
        let error = renderer
            .render(&Page::new(8193.0, 8192.0), &RenderOptions::new(1.0))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
        let error = renderer
            .render(&Page::new(4097.0, 4096.0), &RenderOptions::new(2.0))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    /// 四角・影・ぼかし・角の丸みは、ページを `factor` 倍に組んだものを倍率 1 で描いた絵と、
    /// ページを 1 倍に組んで倍率 `factor` で描いた絵が、1 画素も違わない。
    #[test]
    fn boxes_and_shadows_scale_like_a_page_laid_out_larger() {
        let css = |f: u32| {
            format!(
                "<div style=\"width:{}px;height:{}px;background:#ccc;border-radius:{}px;\
                 box-shadow:{}px {}px {}px {}px rgba(0,0,0,0.5)\">い</div>",
                120 * f,
                80 * f,
                10 * f,
                6 * f,
                4 * f,
                8 * f,
                2 * f
            )
        };
        for factor in [2u32, 3] {
            let (_engine1, mut small) = page_scaled_by(&css(1), 1.0);
            let (_engine2, mut large) = page_scaled_by(&css(factor), factor as f32);
            boxes_only(&mut small);
            boxes_only(&mut large);
            assert!(
                small
                    .items()
                    .any(|i| matches!(i, Item::Rect(r) if !r.effects().shadow.is_empty())),
                "no rectangle with a shadow"
            );
            let drawn_larger = Renderer::new()
                .render(&small, &RenderOptions::new(factor as f32))
                .unwrap()
                .into_pixmap();
            let laid_larger = Renderer::new()
                .render(&large, &RenderOptions::new(1.0))
                .unwrap()
                .into_pixmap();
            assert_eq!(
                (drawn_larger.width(), drawn_larger.height()),
                (laid_larger.width(), laid_larger.height())
            );
            assert!(
                drawn_larger.data() == laid_larger.data(),
                "factor {factor}: a box drawn at a scale differs from one laid out that large"
            );
        }
    }

    /// 影以外の飾り（ぼかしの `filter`・`transform` の移動・`clip-path` の長さ）も倍率を掛ける。
    #[test]
    fn filters_transforms_and_clips_scale_with_the_page() {
        let css = |f: u32| {
            format!(
                "<div style=\"width:{}px;height:{}px;background:#369;filter:blur({}px);\
                 transform:translate({}px,{}px)\">い</div>\
                 <div style=\"width:{}px;height:{}px;background:#936;\
                 clip-path:inset({}px {}px {}px {}px)\">う</div>",
                100 * f,
                60 * f,
                4 * f,
                8 * f,
                6 * f,
                100 * f,
                60 * f,
                5 * f,
                7 * f,
                9 * f,
                11 * f
            )
        };
        let (_engine1, mut small) = page_scaled_by(&css(1), 1.0);
        let (_engine2, mut large) = page_scaled_by(&css(2), 2.0);
        boxes_only(&mut small);
        boxes_only(&mut large);
        let has =
            |page: &Page, f: &dyn Fn(&DisplayEffects) -> bool| page.items().any(|i| f(i.effects()));
        assert!(has(&small, &|e| !e.filter.is_empty()), "no blur filter");
        assert!(has(&small, &|e| e.transform.is_some()), "no transform");
        assert!(has(&small, &|e| e.clip.is_some()), "no clip path");
        let drawn_larger = Renderer::new()
            .render(&small, &RenderOptions::new(2.0))
            .unwrap()
            .into_pixmap();
        let laid_larger = Renderer::new()
            .render(&large, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        assert!(
            drawn_larger.data() == laid_larger.data(),
            "a blur, a transform or a clip drawn at a scale differs from one laid out that large"
        );
    }

    /// `clip-path: inset(... round r)` の角は丸く切り抜く。判定の `contains` も同じ形。
    #[test]
    fn a_rounded_inset_clip_cuts_the_corners_it_reports() {
        let (_engine, mut page) = page_scaled_by(
            "<div style=\"width:200px;height:100px;background:#000;\
             clip-path:inset(10px round 30px)\">う</div>",
            1.0,
        );
        boxes_only(&mut page);
        let (bounds, clip) = page
            .items()
            .find_map(|i| match i {
                Item::Rect(r) => r.effects().clip.clone().map(|c| (r.rect(), c)),
                _ => None,
            })
            .expect("a clipped box");
        let pixmap = Renderer::new()
            .render(&page, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        let dark = |dx: f32, dy: f32| {
            let at = (bounds.y + dy) as u32 * pixmap.width() + (bounds.x + dx) as u32;
            pixmap.pixels()[at as usize].red() < 128
        };
        let has = |dx: f32, dy: f32| {
            clip.contains(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                bounds.x + dx,
                bounds.y + dy,
            )
        };
        let (w, h) = (bounds.width, bounds.height);
        for (dx, dy) in [
            (13.0, 13.0),
            (w - 14.0, 13.0),
            (13.0, h - 14.0),
            (w - 14.0, h - 14.0),
        ] {
            assert!(!dark(dx, dy), "a corner is filled at {dx},{dy}");
            assert!(!has(dx, dy), "a corner is inside at {dx},{dy}");
        }
        for (dx, dy) in [
            (w / 2.0, 11.0),
            (11.0, h / 2.0),
            (w / 2.0, h / 2.0),
            (22.0, 22.0),
        ] {
            assert!(dark(dx, dy), "not filled at {dx},{dy}");
            assert!(has(dx, dy), "not inside at {dx},{dy}");
        }
    }

    /// マスクは既定で不透明度だけで隠す。明るさで隠すのは `mask-mode: luminance` のとき。
    #[test]
    fn a_mask_hides_by_opacity_unless_luminance_is_asked() {
        let shown = |css: &str| {
            let (_engine, mut page) = page_scaled_by(
                &format!("<div style=\"width:200px;height:100px;background:#000;{css}\">う</div>"),
                1.0,
            );
            boxes_only(&mut page);
            let bounds = page
                .items()
                .find_map(|i| match i {
                    Item::Rect(r) => Some(r.rect()),
                    _ => None,
                })
                .expect("a box");
            let pixmap = Renderer::new()
                .render(&page, &RenderOptions::new(1.0))
                .unwrap()
                .into_pixmap();
            let at = (bounds.y + bounds.height / 2.0) as u32 * pixmap.width()
                + (bounds.x + bounds.width / 2.0) as u32;
            pixmap.pixels()[at as usize].red() < 128
        };
        // 不透明な黒の一色は、不透明度では全部見せ、明るさでは全部隠す。
        let black = "mask-image:linear-gradient(#000,#000);";
        assert!(shown(black));
        assert!(shown(&format!("{black}mask-mode:alpha;")));
        assert!(shown(&format!("{black}mask-mode:match-source;")));
        assert!(!shown(&format!("{black}mask-mode:luminance;")));
        assert!(!shown("mask:linear-gradient(#000,#000) luminance;"));
        // 一括指定は、書いていない `mask-mode` を初期値に戻す。
        assert!(shown(
            "mask-mode:luminance;mask:linear-gradient(#000,#000);"
        ));
        assert!(!shown(
            "mask:linear-gradient(#000,#000);mask-mode:luminance;"
        ));
        assert!(!shown(
            "mask-image:linear-gradient(transparent,transparent);"
        ));
        assert!(shown(
            "mask-image:linear-gradient(transparent,transparent);mask:none;"
        ));
    }

    fn first_glyph_of(page: &Page) -> Glyph<'_> {
        glyphs_of(page)
            .find(|g| g.role() == hayate_kumihan::display::GlyphRole::Base)
            .expect("a glyph")
    }

    /// 字の画像は拡大した画像ではなく、倍率を掛けた大きさで描いた画像。
    /// 字の大きさ 20 を倍率 2 で描いた画像は、字の大きさ 40 を倍率 1 で描いた画像と同じ。
    #[test]
    fn a_glyph_is_drawn_at_the_scaled_size() {
        let (engine20, page20) = page_scaled_by("<p>あHい</p>", 0.5);
        let (engine40, page40) = page_scaled_by("<p>あHい</p>", 1.0);
        let small: Vec<Glyph<'_>> = glyphs_of(&page20).collect();
        let large: Vec<Glyph<'_>> = glyphs_of(&page40).collect();
        assert_eq!(small.len(), large.len());
        assert!(small.len() >= 3);
        for (&a, &b) in small.iter().zip(&large) {
            let drawn = engine20.fonts().glyph_image(a, 2.0).ok().flatten();
            let direct = engine40.fonts().glyph_image(b, 1.0).ok().flatten();
            assert_eq!(drawn.is_some(), direct.is_some(), "{:?}", a.source_char());
            let (Some(drawn), Some(direct)) = (drawn, direct) else {
                continue;
            };
            assert_eq!(drawn.scale(), 2.0);
            assert_eq!(direct.scale(), 1.0);
            assert_eq!(
                (
                    drawn.left,
                    drawn.top,
                    drawn.width,
                    drawn.height,
                    drawn.data()
                ),
                (
                    direct.left,
                    direct.top,
                    direct.width,
                    direct.height,
                    direct.data()
                ),
                "{:?}",
                a.source_char()
            );
        }
    }

    /// 倍率 1.25・1.5・2 で、字の画像と置く点の組が、倍率 1 の絵を倍にした所にある。
    #[test]
    fn the_image_and_its_position_go_together_at_every_scale() {
        let (engine, page) = page_scaled_by("<p>あHい</p><p>Hello</p>", 1.0);
        let fonts = engine.fonts();
        let mut checked = 0;
        for g in glyphs_of(&page) {
            let Some(one) = fonts.glyph_image(g, 1.0).ok().flatten() else {
                continue;
            };
            let centre = |image: &hayate_kumihan::GlyphImage| {
                let pos = g.image_position(image);
                let (w, h) = if g.orientation() == GlyphOrientation::Sideways {
                    (image.height as f32, image.width as f32)
                } else {
                    (image.width as f32, image.height as f32)
                };
                (pos.x + w / 2.0, pos.y + h / 2.0)
            };
            let (cx1, cy1) = centre(&one);
            for scale in [1.25f32, 1.5, 2.0] {
                let image = fonts
                    .glyph_image(g, scale)
                    .ok()
                    .flatten()
                    .expect("an image at the scale");
                assert_eq!(image.scale(), scale);
                let (cx, cy) = centre(&image);
                // The centre of the image is where it was, times the scale, up to
                // the rounding of the outline to pixels (a pixel or two).
                assert!(
                    (cx - cx1 * scale).abs() <= 2.0 && (cy - cy1 * scale).abs() <= 2.0,
                    "{:?} at {scale}: ({cx}, {cy}) against ({}, {})",
                    g.source_char(),
                    cx1 * scale,
                    cy1 * scale
                );
                // And the image is about `scale` times as large.
                let ratio = image.width as f32 / one.width as f32;
                assert!(
                    (ratio - scale).abs() < 0.35,
                    "{:?} at {scale}: width {} against {}",
                    g.source_char(),
                    image.width,
                    one.width
                );
            }
            checked += 1;
        }
        assert!(checked >= 6, "{checked}");
    }

    /// 当たり判定の座標は倍率で割ると、倍率 1 のときの座標に戻る。
    #[test]
    fn a_point_on_the_pixmap_divided_by_the_scale_finds_the_same_glyph() {
        let (engine, page) = page_scaled_by("<p>あいうえおかきくけこ</p>", 1.0);
        let fonts = engine.fonts();
        for scale in [1.25f32, 1.5, 2.0] {
            let mut checked = 0;
            for g in glyphs_of(&page) {
                let Some(image) = fonts.glyph_image(g, scale).ok().flatten() else {
                    continue;
                };
                // The middle of the glyph's image on the pixmap, as a click.
                let pos = g.image_position(&image);
                let (px, py) = (
                    pos.x + image.width as f32 / 2.0,
                    pos.y + image.height as f32 / 2.0,
                );
                let offset = page
                    .position_at_point(px / scale, py / scale)
                    .expect("a caret")
                    .char_offset;
                let range = g.text_range();
                assert!(
                    offset >= range.start() && offset <= range.end(),
                    "{:?} at {scale}: {offset:?} not in {range:?}",
                    g.source_char()
                );
                // The page's own answer is the same for the unscaled point of the cell.
                let cell = g.cell();
                let at_one = page
                    .position_at_point(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0)
                    .expect("a caret")
                    .char_offset;
                assert!(at_one >= range.start() && at_one <= range.end());
                checked += 1;
            }
            assert!(checked >= 8, "{checked}");
        }
    }

    /// 倍率 2 で描くと、ページの大きさを倍にして組んだものを倍率 1 で描いた絵に近い
    /// （字の位置が 1 画素か 2 画素ずれる程度で、墨のある所は同じ）。
    #[test]
    fn a_page_drawn_at_two_is_close_to_one_laid_out_twice_as_large() {
        let (engine1, small) = page_scaled_by("<p>東京の朝は早い。</p><p>Hello, world.</p>", 1.0);
        let (engine2, large) = page_scaled_by("<p>東京の朝は早い。</p><p>Hello, world.</p>", 2.0);
        let drawn = Renderer::new()
            .render(&small, &RenderOptions::new(2.0))
            .unwrap()
            .into_pixmap();
        let laid = Renderer::new()
            .render(&large, &RenderOptions::new(1.0))
            .unwrap()
            .into_pixmap();
        assert_eq!(
            (drawn.width(), drawn.height()),
            (laid.width(), laid.height())
        );
        let ink = |p: &tiny_skia::Pixmap| p.pixels().iter().filter(|p| p.red() < 128).count();
        let (a, b) = (ink(&drawn) as f32, ink(&laid) as f32);
        assert!(
            a > 1000.0 && (a - b).abs() / b < 0.03,
            "ink {a} against {b}"
        );
        // The same glyphs are placed at the same places: the first glyph's image
        // is at the doubled position, to a pixel.
        let (g1, g2) = (first_glyph_of(&small), first_glyph_of(&large));
        let one = engine1.fonts().glyph_image(g1, 2.0).ok().flatten().unwrap();
        let two = engine2.fonts().glyph_image(g2, 1.0).ok().flatten().unwrap();
        let (p1, p2) = (g1.image_position(&one), g2.image_position(&two));
        assert!(
            (p1.x - p2.x).abs() <= 1.0 && (p1.y - p2.y).abs() <= 1.0,
            "{p1:?} {p2:?}"
        );
    }

    /// 黒 1 色の画像を 1 つ組み、その配置（`ImagePlacement`）を取り出す。
    fn black_image_placement() -> hayate_kumihan::ImagePlacement {
        use hayate_kumihan::BookBuilder;
        let mut pixmap = tiny_skia::Pixmap::new(8, 8).unwrap();
        pixmap.fill(tiny_skia::Color::BLACK);
        let book = BookBuilder::new()
            .image("OEBPS/black.png", pixmap.encode_png().unwrap())
            .chapter_html(
                "OEBPS/chap1.xhtml",
                "<html><body><p><img src=\"black.png\" style=\"width:40px;height:40px\"/></p></body></html>",
            )
            .build()
            .unwrap();
        let (engine, mut settings) = engine_and_settings();
        settings.page_width = 400.0;
        settings.page_height = 600.0;
        let page = engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .expect("layout")
            .pages
            .remove(0);
        page.items()
            .find_map(|item| match item {
                Item::Image(img) => Some(img.clone()),
                _ => None,
            })
            .expect("an image")
    }

    /// 角の半径が箱の半分以上の画像は、位置の丸めで左右（上下）の端が入れ違っても描ける。
    #[test]
    fn an_image_rounded_to_a_circle_is_drawn() {
        let image = black_image_placement();
        for step in 0..200 {
            let at = 27.0 + step as f32 * 0.1;
            let mut page = Page::new(100.0, 100.0);
            page.push_image(
                image
                    .clone()
                    .with_rect(hayate_kumihan::Rect::new(at, at, 40.0, 40.0))
                    .with_corner_radius(100.0),
            );
            Renderer::new()
                .render(&page, &RenderOptions::new(1.0))
                .unwrap_or_else(|e| panic!("at {at}: {e}"));
        }
    }

    /// 描けなかった画像は、数を全部と、先頭の 16 件を載せる。
    #[test]
    fn image_failures_are_counted_and_the_first_sixteen_listed() {
        let image = black_image_placement();
        let mut report = RenderReport::default();
        for _ in 0..20 {
            report.image_failed(image.image().id(), image.href(), ErrorKind::InvalidInput);
        }
        assert_eq!(report.images_not_drawn(), 20);
        assert_eq!(report.image_failures().len(), 16);
        assert_eq!(report.image_failures()[0].href(), Some("OEBPS/black.png"));
        assert_eq!(report.image_failures()[0].id(), image.image().id());
        assert!(!report.is_clean());
    }

    /// 幅 `width` のページを、黒い画像 2 枚で左右半分ずつ隠し、倍率 `scale` で描く。
    /// 継ぎ目の列（`seam_x` の前後）に、背景の白が少しでも出ていれば、その画素の数を返す。
    fn white_pixels_along_the_seam(width: f32, scale: f32) -> usize {
        let proto = black_image_placement();
        let height = 20.0;
        let mut page = Page::new(width, height);
        let seam = width / 2.0;
        for (x, w) in [(0.0, seam), (seam, width - seam)] {
            page.push_image(proto.clone().with_rect(hayate_kumihan::Rect {
                x,
                y: 0.0,
                width: w,
                height,
            }));
        }
        let pixmap = Renderer::new()
            .render(&page, &RenderOptions::new(scale))
            .unwrap()
            .into_pixmap();
        let seam_px = (seam * scale) as i32;
        let mut bad = 0;
        for y in 0..pixmap.height() as i32 {
            for x in (seam_px - 3)..=(seam_px + 3) {
                let p = pixmap.pixel(x as u32, y as u32).unwrap();
                // 黒で不透明なら、赤・緑・青が 0 で、透明度が 255。
                if p.red() != 0 || p.green() != 0 || p.blue() != 0 || p.alpha() != 255 {
                    bad += 1;
                }
            }
        }
        bad
    }

    #[test]
    fn two_images_that_meet_at_a_fractional_pixel_leave_no_line() {
        // 幅 1000 の 1.333 倍と、幅 1001 の 1・1.25・1.5 倍で、継ぎ目が画素の途中に来る。
        for (width, scale) in [
            (1000.0, 4.0 / 3.0),
            (1001.0, 1.0),
            (1001.0, 1.25),
            (1001.0, 1.5),
        ] {
            assert_eq!(
                white_pixels_along_the_seam(width, scale),
                0,
                "width {width} at {scale}"
            );
        }
    }
    /// 切り抜きや影のある層に描いても、半透明の色は変わらない。
    #[test]
    fn a_translucent_colour_keeps_its_colour_in_a_clipped_layer() {
        use hayate_kumihan::display::ClipCoord;
        use hayate_kumihan::{Color, RectPlacement};

        let (_, mut page) = vertical_page("一");
        let red = Color::rgba(200, 0, 0, 128);
        page.push_rect(RectPlacement::new(Rect::new(0.0, 0.0, 10.0, 10.0), red));
        page.push_rect(RectPlacement::new(Rect::new(20.0, 0.0, 10.0, 10.0), red));
        let share = |value| ClipCoord {
            value,
            percent: true,
        };
        let mut at_rect = 0;
        page.for_each_item_mut(|item| {
            if let hayate_kumihan::display::ItemMut::Rect(rect) = item {
                if at_rect == 1 {
                    rect.effects_mut().clip = Some(ClipPath::Polygon(vec![
                        (share(0.0), share(0.0)),
                        (share(100.0), share(0.0)),
                        (share(100.0), share(100.0)),
                        (share(0.0), share(100.0)),
                    ]));
                }
                at_rect += 1;
            }
        });
        let pixmap = Renderer::new()
            .render(&page, &RenderOptions::new(1.0))
            .expect("render")
            .into_pixmap();
        let at = |x, y| {
            let pixel = pixmap.pixel(x, y).expect("inside the page");
            (pixel.red(), pixel.green(), pixel.blue())
        };
        let (plain, clipped) = (at(5, 5), at(25, 5));
        for (a, b) in [
            (plain.0, clipped.0),
            (plain.1, clipped.1),
            (plain.2, clipped.2),
        ] {
            assert!(a.abs_diff(b) <= 1, "{plain:?} {clipped:?}");
        }
    }
}

#[cfg(test)]
mod scaled_cache_tests {
    use super::*;
    use hayate_kumihan::display::{ImagePlacement, Rect};

    /// 画像を幅 `width`・高さ 1.5 倍の箱に置いたページ。
    fn page_of(image: &ImageHandle, width: f32) -> Page {
        let mut page = Page::new(width, width * 1.5);
        let rect = Rect::new(0.0, 0.0, width, width * 1.5);
        page.push_image(ImagePlacement::new(rect, image.clone()));
        page
    }

    /// 幅 80・高さ 120 の黒い PNG。
    fn file() -> Vec<u8> {
        let mut pixmap = tiny_skia::Pixmap::new(80, 120).unwrap();
        pixmap.fill(tiny_skia::Color::BLACK);
        pixmap.encode_png().unwrap()
    }

    fn png() -> ImageHandle {
        ImageHandle::from_encoded(file()).unwrap()
    }

    /// 覚えにある画素の幅。
    fn held(renderer: &mut Renderer, image: &ImageHandle, size: Option<(u32, u32)>) -> Option<u32> {
        let key = renderer.images.key(image, size);
        let found = renderer.images.lookup(key, image);
        found.map(|pixels| pixels.unwrap().width())
    }

    #[test]
    fn the_cache_size_is_the_smallest_step_that_covers_the_shown_size() {
        let image = png();
        let size = |width: f32, scale: f32| {
            let page = page_of(&image, width);
            let Some(Item::Image(placed)) = page.items().next() else {
                unreachable!()
            };
            cache_size(placed, scale)
        };
        assert_eq!(size(80.0, 1.0), None);
        assert_eq!(size(41.0, 1.0), None);
        assert_eq!(size(40.0, 1.0), Some((40, 60)));
        assert_eq!(size(21.0, 1.0), Some((40, 60)));
        assert_eq!(size(20.0, 1.0), Some((20, 30)));
        assert_eq!(size(20.0, 2.0), Some((40, 60)));
        // 1/8 より小さい段は作らない。
        assert_eq!(size(2.0, 1.0), Some((10, 15)));
    }

    #[test]
    fn a_small_drawing_keeps_the_shrunk_pixels_and_a_full_one_the_whole() {
        let image = png();
        let mut renderer = Renderer::new();
        let options = RenderOptions::new(1.0);
        let empty = renderer.images.room_after(0);
        let rendered = renderer.render(&page_of(&image, 20.0), &options).unwrap();
        // 覚えの量は段の画素の分。
        assert_eq!(empty - renderer.images.room_after(0), 20 * 30 * 4);
        assert!(rendered.report().is_clean(), "{:?}", rendered.report());
        assert_eq!(rendered.pixmap().pixel(10, 10).unwrap().red(), 0);
        assert_eq!(held(&mut renderer, &image, Some((20, 30))), Some(20));
        assert_eq!(held(&mut renderer, &image, None), None);

        renderer.render(&page_of(&image, 80.0), &options).unwrap();
        assert_eq!(held(&mut renderer, &image, None), Some(80));
    }

    #[test]
    fn a_preload_makes_the_step_that_the_drawing_uses() {
        let image = png();
        let page = page_of(&image, 40.0);
        let options = RenderOptions::new(0.5);
        let mut renderer = Renderer::new();
        let report = renderer.preload(&page, &options).unwrap();
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(held(&mut renderer, &image, Some((20, 30))), Some(20));
        renderer.render(&page, &options).unwrap();
        assert_eq!(held(&mut renderer, &image, None), None);
    }

    #[test]
    fn a_damaged_image_is_not_decoded_again_at_another_size() {
        // 見出しは残して、画素の中身を壊す。
        let mut file = file();
        file.truncate(file.len() / 2);
        let image = ImageHandle::from_encoded(file).unwrap();
        let mut renderer = Renderer::new();
        let options = RenderOptions::new(1.0);
        for width in [20.0, 80.0, 40.0] {
            let rendered = renderer.render(&page_of(&image, width), &options).unwrap();
            assert_eq!(rendered.report().images_not_drawn(), 1);
        }
        assert_eq!(renderer.images.failures(), 1);
    }
}

#[cfg(test)]
mod cancel_tests {
    use super::*;

    thread_local! {
        /// あと何回 [`stopped`] を通ったら印を立てるか。テストが、止まる場所を 1 つずつ選ぶ。
        pub(crate) static UNTIL_CANCEL: std::cell::Cell<Option<u32>> =
            const { std::cell::Cell::new(None) };
    }

    pub(crate) fn count_down(token: &CancelToken) {
        UNTIL_CANCEL.with(|left| match left.get() {
            Some(0) => token.cancel(),
            Some(n) => left.set(Some(n - 1)),
            None => {}
        });
    }

    /// 8 bit で透明の無い絵は、最初の半分をファイルから読む所で作る。その道でも、どの段の
    /// 間でも止まれて、止めたことは画像の失敗として覚えない。
    #[test]
    fn an_opaque_file_is_given_up_between_the_steps_of_shrinking_it() {
        use hayate_kumihan::display::ImageHandle;

        let rgb = image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([x as u8, y as u8, 0]));
        let mut file = std::io::Cursor::new(Vec::new());
        rgb.write_to(&mut file, image::ImageFormat::Jpeg).unwrap();
        let file = ImageHandle::from_encoded(file.into_inner()).unwrap();
        // 64 の絵を 8 にする。最初の段は読む所で、残りの 2 段は描画器で作る。
        let mut places = 0;
        loop {
            let token = CancelToken::new();
            let mut cache = images::ImageCache::new(1 << 20, 1 << 20);
            cache.begin();
            cache.cancel = Some(token);
            UNTIL_CANCEL.with(|left| left.set(Some(places)));
            let stopped = cache.get(&file, Some((8, 8)));
            UNTIL_CANCEL.with(|left| left.set(None));
            match stopped {
                Err(kind) => assert_eq!(kind, ErrorKind::Cancelled, "{places}"),
                Ok(pixels) => {
                    assert_eq!((pixels.width(), pixels.height()), (8, 8));
                    break;
                }
            }
            cache.cancel = None;
            assert!(cache.get(&file, Some((8, 8))).is_ok(), "{places}");
            places += 1;
        }
        // 覚えを引く前後、読む前と後、描画器の 2 段。
        assert!(places >= 5, "{places}");
    }

    /// 先読みは、1 枚の画像を縮めている途中でも止まる。
    #[test]
    fn a_preload_is_given_up_while_it_shrinks_an_image() {
        let (_engine, page) = everything_page();
        let mut places = 0;
        loop {
            let token = CancelToken::new();
            let options = RenderOptions::new(1.0).with_cancel_token(token);
            let mut renderer = Renderer::new();
            UNTIL_CANCEL.with(|left| left.set(Some(places)));
            let outcome = renderer.preload(&page, &options);
            UNTIL_CANCEL.with(|left| left.set(None));
            match outcome {
                Err(error) => assert_eq!(error.kind(), ErrorKind::Cancelled, "{places}"),
                Ok(_) => break,
            }
            places += 1;
        }
        // 画像 1 枚の前後の 2 か所だけでなく、読む前後と、縮める段の間でも止まる。
        assert!(places >= 5, "{places}");
    }

    /// 色の字・縁・影・ぼかし・重ねのまとまり・縮める画像を 1 ページに持つ。
    fn everything_page() -> (hayate_kumihan::Engine, Page) {
        use hayate_kumihan::{BookBuilder, Engine, LayoutSettings, WritingMode};
        let mut engine = Engine::builder().max_layout_threads(1).build();
        let mut load = |bytes: &[u8]| {
            engine
                .load_user_font_bytes(bytes)
                .expect("test font")
                .families
                .remove(0)
        };
        let serif = load(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ));
        let color = load(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestColorPaint.ttf"
        ));
        let mut picture = tiny_skia::Pixmap::new(300, 300).unwrap();
        for (i, p) in picture
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            *p = [(i % 251) as u8, (i % 241) as u8, (i % 239) as u8, 255];
        }
        let faces = "\u{1F600}\u{1F601}\u{1F602}";
        let body = format!(
            "<p><span style=\"font-family:'{color}'\">{faces}</span>\
             <span style=\"-webkit-text-stroke:2px #c00\">縁のある字</span></p>\
             <div style=\"opacity:0.6;filter:blur(2px);box-shadow:4px 4px 6px #000;width:120px\">\
             <p style=\"text-shadow:2px 2px 3px #00f\">影の字</p></div>\
             <p><img src=\"a.png\" style=\"width:60px;height:60px\"/></p>"
        );
        let book = BookBuilder::new()
            .writing_mode(WritingMode::Vertical)
            .image("OEBPS/a.png", picture.encode_png().unwrap())
            .chapter_html(
                "OEBPS/chap1.xhtml",
                format!("<html><body>{body}</body></html>"),
            )
            .build()
            .unwrap();
        let mut settings = LayoutSettings::default();
        settings.page_width = 400.0;
        settings.page_height = 600.0;
        settings.margin = Some(20.0);
        settings.font_size = 32.0;
        settings.font_family = serif;
        let page = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .expect("layout")
            .pages
            .remove(0);
        (engine, page)
    }

    #[test]
    fn a_cancelled_drawing_leaves_nothing_behind() {
        let plain = |renderer: &mut Renderer, page: &Page| {
            let options = RenderOptions::new(1.0);
            renderer.render(page, &options).unwrap().into_pixmap()
        };
        let (_engine, page) = everything_page();
        let expected = plain(&mut Renderer::new(), &page);

        // 止めない札を渡しても同じ絵になる。その間に、止まれる場所の数を数える。
        let token = CancelToken::new();
        let (_engine, page) = everything_page();
        UNTIL_CANCEL.with(|left| left.set(Some(u32::MAX)));
        let options = RenderOptions::new(1.0).with_cancel_token(token);
        let got = Renderer::new()
            .render(&page, &options)
            .unwrap()
            .into_pixmap();
        let places = u32::MAX - UNTIL_CANCEL.with(|left| left.take()).unwrap();
        assert_eq!(got.data(), expected.data());
        assert!(places > 20, "{places}");

        // 止める場所は、最初と最後を含めて 40 ほどを選ぶ（全部試すと長い）。
        let stride = (places / 40).max(1) as usize;
        for after in (0..places).step_by(stride).chain([places - 1]) {
            // 覚えが空の状態から、`after` 番目の場所で止める。
            let (_engine, page) = everything_page();
            let mut renderer = Renderer::new();
            let options = RenderOptions::new(1.0).with_cancel_token(CancelToken::new());
            UNTIL_CANCEL.with(|left| left.set(Some(after)));
            let drawn = renderer.render(&page, &options);
            UNTIL_CANCEL.with(|left| left.set(None));
            let error = drawn
                .err()
                .unwrap_or_else(|| panic!("not stopped at {after}"));
            assert_eq!(error.kind(), ErrorKind::Cancelled, "{after}");
            let again = plain(&mut renderer, &page);
            assert!(again.data() == expected.data(), "stopped at {after}");
        }
    }
}

#[cfg(test)]
mod scale_range_tests {
    use super::{check_scale, RenderOptions};

    #[test]
    fn the_scale_range_is_what_the_constants_say() {
        for inside in [RenderOptions::MIN_SCALE, 1.0, RenderOptions::MAX_SCALE] {
            assert!(check_scale(inside).is_ok(), "{inside}");
        }
        for outside in [
            RenderOptions::MIN_SCALE * 0.99,
            RenderOptions::MAX_SCALE * 1.01,
            0.0,
            f32::NAN,
        ] {
            assert!(check_scale(outside).is_err(), "{outside}");
        }
    }
}

#[cfg(test)]
mod reach_tests {
    use super::{RenderOptions, Renderer};
    use hayate_kumihan::{BookBuilder, Engine, LayoutSettings, WritingMode};

    /// Drawing checks each glyph image against the reach of its glyph
    /// (`assert_within_reach`): upright, slanted, lined and turned glyphs, small
    /// and large, of the test fonts.
    #[test]
    fn the_images_of_the_test_glyphs_lie_within_their_reach() {
        let fonts: [&[u8]; 2] = [
            include_bytes!("../../kumihan/tests/fonts/HayateTestReach.ttf"),
            include_bytes!("../../kumihan/tests/fonts/HayateTestSerif.ttf"),
        ];
        let body = "<p>ああ\u{222b}\u{222e}\u{2231}永Agyjf、。「」…―</p>\
                    <p style=\"font-style:italic\">ああ\u{222e}永Agyjf</p>\
                    <p style=\"-webkit-text-stroke:4px red\">ああ\u{222b}永Agyjf</p>\
                    <p style=\"text-orientation:sideways\">ああ\u{222b}永Agyjf</p>\
                    <p style=\"text-orientation:upright\">\u{222b}Agyjf</p>";
        for bytes in fonts {
            for writing in [WritingMode::Horizontal, WritingMode::Vertical] {
                let mut engine = Engine::new();
                let mut settings = LayoutSettings::default();
                settings.font_family = engine
                    .load_user_font_bytes(bytes)
                    .expect("test font")
                    .families
                    .remove(0);
                settings.writing_mode = Some(writing);
                let book = BookBuilder::new()
                    .chapter_html("chap1.xhtml", format!("<html><body>{body}</body></html>"))
                    .build()
                    .unwrap();
                let mut session = engine.session(book).unwrap();
                let pages = session.layout(&settings).unwrap().pages;
                let mut renderer = Renderer::new();
                for page in &pages {
                    for scale in [0.25f32, 1.0, 3.0] {
                        let drawn = renderer.render(page, &RenderOptions::new(scale));
                        assert!(drawn.is_ok(), "{scale}: {:?}", drawn.err());
                    }
                }
            }
        }
    }
}
