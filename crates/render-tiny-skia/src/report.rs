//! What [`Renderer::render`](crate::Renderer::render) takes and gives.
//!
//! The fields are private, so that a field can be added without breaking the
//! code that uses them.

use hayate_kumihan::display::{ImageId, ImagePlacement};
use hayate_kumihan::ErrorKind;

/// The most image failures a report lists.
const MAX_IMAGE_FAILURES: usize = 16;

/// A rectangle of device pixels, counted from the top-left corner of the page
/// at (0, 0): the part of a page to draw.
///
/// It cannot start left of or above the page. Cut such a window to the page
/// before drawing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a rectangle is always x, y, width and height"
)]
pub struct PixelRect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl PixelRect {
    /// The rectangle with its top-left corner at (`x`, `y`) and the given size.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// How to draw a page.
///
/// ```
/// use hayate_kumihan_render_tiny_skia::{PixelRect, RenderOptions};
///
/// let whole = RenderOptions::new(2.0);
/// let part = RenderOptions::new(2.0).with_window(PixelRect::new(0, 800, 1200, 600));
/// assert_eq!((whole.scale(), whole.window()), (2.0, None));
/// assert_eq!(part.window().map(|w| w.height), Some(600));
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct RenderOptions {
    scale: f32,
    window: Option<PixelRect>,
    effect_budget: u64,
}

impl RenderOptions {
    /// The largest [effect budget](RenderOptions::with_effect_budget), and
    /// the one [`RenderOptions::new`] gives: 64 Mpx.
    pub const MAX_EFFECT_BUDGET: u64 = 64 * 1024 * 1024;

    /// The whole page at `scale` device pixels for one page unit (one CSS
    /// pixel): `1.0` makes a pixmap as many pixels wide as the page is wide,
    /// `2.0` one twice as wide, and a screen with a device pixel ratio of 1.5
    /// passes `1.5`. A page is laid out once, in page units, whatever the
    /// scale.
    pub fn new(scale: f32) -> Self {
        Self {
            scale,
            window: None,
            effect_budget: Self::MAX_EFFECT_BUDGET,
        }
    }

    /// Spend at most this much on the effects of one drawing, to bound the
    /// work a crafted book can ask for. A value above
    /// [`MAX_EFFECT_BUDGET`](Self::MAX_EFFECT_BUDGET) is taken as that, and
    /// `0` drops every effect.
    ///
    /// The unit is layer pixels times passes, as
    /// [the renderer counts them](crate::Renderer#limits-on-effects). An item
    /// that would go past the budget is drawn without its effects and counted
    /// in [`RenderReport::effects_dropped`].
    ///
    /// Effects are not only shadows, filters and blurs: clipping, transforms,
    /// masks, blending and the rounded corners of an image are dropped with
    /// them. With a small budget, text that a clip should cut off shows
    /// outside it.
    ///
    /// How effects are counted can change between versions. In one version,
    /// a window and the whole page drawn with the same options drop the same
    /// effects.
    pub fn with_effect_budget(mut self, pixels: u64) -> Self {
        self.effect_budget = pixels.min(Self::MAX_EFFECT_BUDGET);
        self
    }

    /// Draw only this part of the page, into a pixmap of its size. Where the
    /// window reaches past the page, the pixmap is transparent.
    pub fn with_window(mut self, window: PixelRect) -> Self {
        self.window = Some(window);
        self
    }

    /// Device pixels for one page unit.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The part of the page to draw, or `None` for the whole page.
    pub fn window(&self) -> Option<PixelRect> {
        self.window
    }

    /// The most the effects of one drawing may cost (see
    /// [`with_effect_budget`](Self::with_effect_budget)).
    pub fn effect_budget(&self) -> u64 {
        self.effect_budget
    }
}

/// What a [`Renderer`](crate::Renderer) keeps between drawings, for
/// [`Renderer::with_options`](crate::Renderer::with_options). No value here
/// changes a pixel or a report.
///
/// ```
/// use hayate_kumihan_render_tiny_skia::{Renderer, RendererOptions};
///
/// // Keep nothing between drawings.
/// let options = RendererOptions::new().with_kept_buffer(0);
/// let renderer = Renderer::with_options(options);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RendererOptions {
    kept_buffer: u64,
}

impl Default for RendererOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl RendererOptions {
    /// The largest [buffer to keep](RendererOptions::with_kept_buffer):
    /// 256 MiB, the size of the largest pixmap of a page.
    pub const MAX_KEPT_BUFFER: u64 = 256 * 1024 * 1024;

    /// What [`Renderer::new`](crate::Renderer::new) uses: a buffer of at most
    /// 64 MiB (16 Mpx) is kept.
    pub fn new() -> Self {
        Self {
            kept_buffer: 64 * 1024 * 1024,
        }
    }

    /// Keep the buffer that windows are drawn on for the next drawing only
    /// when it is at most this many bytes (4 per pixel). `0` keeps none. A
    /// value above [`MAX_KEPT_BUFFER`](Self::MAX_KEPT_BUFFER) is taken as
    /// that.
    ///
    /// The buffer is as large as the whole page at the drawing's scale, so
    /// a large screen needs more than the default to draw window after window
    /// without allocating; a program with little memory can lower it.
    pub fn with_kept_buffer(mut self, max_bytes: u64) -> Self {
        self.kept_buffer = max_bytes.min(Self::MAX_KEPT_BUFFER);
        self
    }

    /// The largest buffer kept, in bytes.
    pub fn kept_buffer(&self) -> u64 {
        self.kept_buffer
    }
}

/// A drawn page and what was left out of it, from
/// [`Renderer::render`](crate::Renderer::render).
#[derive(Debug)]
pub struct Rendered {
    pixmap: tiny_skia::Pixmap,
    report: RenderReport,
}

impl Rendered {
    pub(crate) fn new(pixmap: tiny_skia::Pixmap, report: RenderReport) -> Self {
        Self { pixmap, report }
    }

    /// The pixels.
    pub fn pixmap(&self) -> &tiny_skia::Pixmap {
        &self.pixmap
    }

    /// What was drawn and what could not be.
    pub fn report(&self) -> &RenderReport {
        &self.report
    }

    /// The pixels, without copying them.
    pub fn into_pixmap(self) -> tiny_skia::Pixmap {
        self.pixmap
    }

    /// The pixels and the report, without copying either.
    pub fn into_parts(self) -> (tiny_skia::Pixmap, RenderReport) {
        (self.pixmap, self.report)
    }
}

/// An image that could not be drawn.
#[derive(Clone, Debug)]
pub struct ImageFailure {
    id: ImageId,
    href: Option<String>,
    kind: ErrorKind,
}

impl ImageFailure {
    /// The image, as [`ImageHandle::id`](hayate_kumihan::display::ImageHandle::id)
    /// gives it.
    pub fn id(&self) -> ImageId {
        self.id
    }

    /// The path of the image in the book, when it has one.
    pub fn href(&self) -> Option<&str> {
        self.href.as_deref()
    }

    /// Why it could not be drawn.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

/// What one drawing did: how many items it drew and what it left out. An item
/// that cannot be drawn does not make the drawing fail; it is counted here.
///
/// With a window, the counts are of the items that reach into it (or into the
/// area a `backdrop-filter` in it reads).
#[derive(Clone, Debug, Default)]
pub struct RenderReport {
    pub(crate) items_drawn: usize,
    pub(crate) items_skipped: usize,
    pub(crate) images_not_drawn: usize,
    pub(crate) image_failures: Vec<ImageFailure>,
    pub(crate) glyphs_not_drawn: usize,
    pub(crate) effects_dropped: usize,
    pub(crate) effect_budget_used: u64,
}

impl RenderReport {
    /// What the effects of the drawing cost, in the unit of
    /// [`RenderOptions::with_effect_budget`]. The effects of items outside a
    /// window are counted too (a window that lies wholly off the page counts
    /// nothing). Drawing a page in tiles costs up to this much for each tile.
    pub fn effect_budget_used(&self) -> u64 {
        self.effect_budget_used
    }

    /// The items drawn.
    pub fn items_drawn(&self) -> usize {
        self.items_drawn
    }

    /// The items left out because they are outside the window. This is not a
    /// failure.
    pub fn items_skipped(&self) -> usize {
        self.items_skipped
    }

    /// The images that could not be drawn.
    pub fn images_not_drawn(&self) -> usize {
        self.images_not_drawn
    }

    /// The first 16 of the images that could not be drawn.
    pub fn image_failures(&self) -> &[ImageFailure] {
        &self.image_failures
    }

    /// The glyphs that could not be drawn: those of a page without fonts
    /// (one that was not laid out by a session), and those for which
    /// [`Fonts::glyph_image`](hayate_kumihan::Fonts::glyph_image) is an error.
    pub fn glyphs_not_drawn(&self) -> usize {
        self.glyphs_not_drawn
    }

    /// The items drawn without some of their effects, because a limit on
    /// effects was reached (see [`Renderer`](crate::Renderer)).
    pub fn effects_dropped(&self) -> usize {
        self.effects_dropped
    }

    /// Whether nothing was left out: no image, glyph or effect. Items outside
    /// the window do not count.
    pub fn is_clean(&self) -> bool {
        self.images_not_drawn == 0 && self.glyphs_not_drawn == 0 && self.effects_dropped == 0
    }

    pub(crate) fn image_failed(&mut self, image: &ImagePlacement, kind: ErrorKind) {
        self.images_not_drawn += 1;
        if self.image_failures.len() < MAX_IMAGE_FAILURES {
            self.image_failures.push(ImageFailure {
                id: image.image().id(),
                href: image.href().map(str::to_string),
                kind,
            });
        }
    }
}
