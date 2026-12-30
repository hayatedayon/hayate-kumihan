//! What [`Renderer::render`](crate::Renderer::render) takes and gives.
//!
//! The fields are private, so that a field can be added without breaking the
//! code that uses them.

use hayate_kumihan::display::ImageId;
use hayate_kumihan::CancelToken;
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
    cancel: Option<CancelToken>,
}

impl RenderOptions {
    /// The largest [effect budget](RenderOptions::with_effect_budget), and
    /// the one [`RenderOptions::new`] gives: 64 Mpx.
    pub const MAX_EFFECT_BUDGET: u64 = 64 * 1024 * 1024;

    /// The smallest scale a page is drawn at, 1/64. A drawing at a smaller one
    /// is refused with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput).
    pub const MIN_SCALE: f32 = hayate_kumihan::Fonts::MIN_GLYPH_SCALE;

    /// The largest scale a page is drawn at, 64. A page can be too large to
    /// draw whole well below it.
    pub const MAX_SCALE: f32 = hayate_kumihan::Fonts::MAX_GLYPH_SCALE;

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
            cancel: None,
        }
    }

    /// Give up the drawing when `token` is cancelled, from another thread for
    /// example: [`Renderer::render`](crate::Renderer::render),
    /// [`Renderer::render_into`](crate::Renderer::render_into) and
    /// [`Renderer::preload`](crate::Renderer::preload) then return
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled). A token cannot be
    /// reset, so make a new one for the next drawing. The renderer stays
    /// usable, and what it keeps (glyph images, image pixels) is only what was
    /// made whole: the next drawing gives the same pixels as if nothing had
    /// been cancelled.
    ///
    /// The token is looked at between items, between the glyphs, between the
    /// layers of a colour glyph, between the steps of an effect and between
    /// bands of rows of the longer loops. Two things are finished first: the
    /// image file being decoded, and the one outline or line being painted.
    /// These can take a while: decoding a PNG of 4000 by 4000 pixels took
    /// about 0.13 s in a measurement, and one line close to the limit of what
    /// is painted, the longest case measured, took about 2.3 s. While a glyph
    /// is being drawn, the fonts are locked, so other threads that use the
    /// same [`Fonts`](hayate_kumihan::Fonts) wait for it.
    ///
    /// What [`render_into`](crate::Renderer::render_into) leaves in the buffer
    /// after `Cancelled` is not something to rely on, with a window or
    /// without: it can be untouched, transparent, or a part of the page.
    ///
    /// Options that hold different tokens compare unequal.
    pub fn with_cancel_token(mut self, token: impl Into<Option<CancelToken>>) -> Self {
        self.cancel = token.into();
        self
    }

    /// The token set with
    /// [`with_cancel_token`](RenderOptions::with_cancel_token).
    pub fn cancel_token(&self) -> Option<&CancelToken> {
        self.cancel.as_ref()
    }

    /// Spend at most this much on the effects of one drawing, to bound the
    /// work a crafted book can ask for. A value above
    /// [`MAX_EFFECT_BUDGET`](Self::MAX_EFFECT_BUDGET) is taken as that, and
    /// `0` drops every effect.
    ///
    /// The budget also bounds the memory of the layers of groups of items:
    /// those of one page take at most about 16 bytes for each pixel of it.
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
    ///
    /// Glyphs well away from the window are passed over without asking the
    /// fonts for them, as far as the box their font states for its glyphs
    /// ([`Fonts::font_bounds`](hayate_kumihan::Fonts::font_bounds)) lets
    /// them reach. A glyph that goes outside that box can be left out of a
    /// window far from it.
    pub fn with_window(mut self, window: impl Into<Option<PixelRect>>) -> Self {
        self.window = window.into();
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
#[derive(Clone, Debug, PartialEq)]
pub struct RendererOptions {
    kept_buffer: u64,
    image_cache: u64,
    decode_budget: u64,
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
    /// 64 MiB (16 Mpx) is kept, [images](RendererOptions::with_image_cache) up
    /// to 128 MiB of pixels, and one drawing [decodes](RendererOptions::with_decode_budget)
    /// at most 512 MiB.
    pub fn new() -> Self {
        Self {
            kept_buffer: 64 * 1024 * 1024,
            image_cache: 128 * 1024 * 1024,
            decode_budget: 512 * 1024 * 1024,
        }
    }

    /// Keep the pixels of the images that were drawn, up to this many bytes
    /// (4 per pixel), and drop the ones drawn longest ago first. An SVG is kept
    /// once for each size it was drawn at.
    /// An image larger than this is held, one at a time, until a drawing does
    /// not use it; with `0` that is every image. A value large enough for the
    /// images of the page being read and of the one
    /// [preloaded](crate::Renderer::preload) keeps the first from being
    /// dropped for the second.
    ///
    /// An image shown at half of its size or less is kept shrunk: at a half, a
    /// quarter or an eighth of each side, the smallest of these that is not
    /// smaller than what is shown. So it takes less of the cache, and it is
    /// decoded again when it is drawn at a size that needs another step.
    pub fn with_image_cache(mut self, max_bytes: u64) -> Self {
        self.image_cache = max_bytes;
        self
    }

    /// The pixels of images kept, in bytes.
    pub fn image_cache(&self) -> u64 {
        self.image_cache
    }

    /// Decode at most this many bytes of pixels (4 per pixel of the image, or
    /// of the size at which an SVG is drawn) in
    /// one [`render`](crate::Renderer::render) or
    /// [`preload`](crate::Renderer::preload). An SVG takes its
    /// [`decode_cost`](hayate_kumihan::display::ImageHandle::decode_cost).
    /// Images that are already kept cost nothing. An image that takes more than
    /// the whole budget is made when it is the first of a drawing. Any other
    /// image past the budget is left out, is made by a later drawing, and is
    /// counted in [`RenderReport::images_not_drawn`], with
    /// [`ErrorKind::LimitExceeded`](hayate_kumihan::ErrorKind::LimitExceeded).
    ///
    /// An image that cannot be decoded takes nothing from this budget, so that
    /// damaged images do not push out sound ones. It takes from a second
    /// allowance of the same size; once an image does not fit in what is left
    /// of that, it is left out without being tried. A large value takes away
    /// the bound on the time and memory of one drawing.
    pub fn with_decode_budget(mut self, max_bytes: u64) -> Self {
        self.decode_budget = max_bytes;
        self
    }

    /// The bytes of pixels one drawing may decode.
    pub fn decode_budget(&self) -> u64 {
        self.decode_budget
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

    /// The width in pixels.
    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    /// The height in pixels.
    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    /// The pixels as bytes, four per pixel (R, G, B, A) from the top left,
    /// row by row, with no padding: a row is `width() * 4` bytes. The colour
    /// is multiplied by the alpha. Where a pixel is opaque that changes
    /// nothing, so opaque pixels can be handed on as plain RGBA; elsewhere,
    /// divide the colour by the alpha first if plain RGBA is wanted.
    pub fn rgba_premultiplied(&self) -> &[u8] {
        self.pixmap.data()
    }

    /// The bytes of [`rgba_premultiplied`](Rendered::rgba_premultiplied),
    /// without copying them.
    pub fn into_rgba_premultiplied(self) -> Vec<u8> {
        self.pixmap.take()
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
    pub(crate) strokes_dropped: usize,
    pub(crate) images_shrunk: usize,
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

    /// The images that could not be drawn. An image inside an SVG that cannot
    /// be decoded counts once for a drawing, while the rest of the SVG is
    /// drawn; it is listed with the [`ImageId`] of its own bytes and the path
    /// of the SVG.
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

    /// The items and layers drawn without some of their effects, because a
    /// limit on effects was reached (see [`Renderer`](crate::Renderer)). A
    /// layer that is not made keeps its opacity, item by item, and its
    /// clip: a plain rectangle as it is, another shape or a mask as the
    /// rectangle around it.
    ///
    /// The gradients and repeated backgrounds left out past 64 times the page
    /// count as one, however many there are. The layout gives no warning for
    /// them: this report is where they show.
    pub fn effects_dropped(&self) -> usize {
        self.effects_dropped
    }

    /// The glyphs drawn without their stroke: those of colour layers or a
    /// bitmap, and those whose outline has too many steps. Glyphs with a clear
    /// fill are painted in the colour of the stroke instead.
    pub fn strokes_dropped(&self) -> usize {
        self.strokes_dropped
    }

    /// How many times an SVG was drawn smaller than shown and stretched,
    /// because of the limits on an image or on the work of drawing it.
    pub fn images_shrunk(&self) -> usize {
        self.images_shrunk
    }

    /// Whether nothing was left out or made smaller: no image, glyph or
    /// effect. Items outside the window do not count.
    pub fn is_clean(&self) -> bool {
        self.images_not_drawn == 0
            && self.glyphs_not_drawn == 0
            && self.effects_dropped == 0
            && self.strokes_dropped == 0
            && self.images_shrunk == 0
    }

    pub(crate) fn image_failed(&mut self, id: ImageId, href: Option<&str>, kind: ErrorKind) {
        self.images_not_drawn += 1;
        if self.image_failures.len() < MAX_IMAGE_FAILURES {
            self.image_failures.push(ImageFailure {
                id,
                href: href.map(str::to_string),
                kind,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RenderReport, Rendered};

    #[test]
    fn the_pixels_can_be_read_without_the_pixmap_type() {
        let mut pixmap = tiny_skia::Pixmap::new(3, 2).expect("pixmap");
        pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let rendered = Rendered::new(pixmap, RenderReport::default());
        assert_eq!((rendered.width(), rendered.height()), (3, 2));
        assert_eq!(rendered.rgba_premultiplied().len(), 3 * 2 * 4);
        assert_eq!(rendered.into_rgba_premultiplied()[..4], [255, 0, 0, 255]);
    }

    #[test]
    fn the_colour_of_a_see_through_pixel_is_multiplied_by_its_alpha() {
        let mut pixmap = tiny_skia::Pixmap::new(1, 1).expect("pixmap");
        pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 128));
        let rendered = Rendered::new(pixmap, RenderReport::default());
        assert_eq!(rendered.rgba_premultiplied(), [128, 0, 0, 128]);
    }
}
