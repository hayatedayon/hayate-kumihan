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
}

impl RenderOptions {
    /// The whole page at `scale` device pixels for one page unit (one CSS
    /// pixel): `1.0` makes a pixmap as many pixels wide as the page is wide,
    /// `2.0` one twice as wide, and a screen with a device pixel ratio of 1.5
    /// passes `1.5`. A page is laid out once, in page units, whatever the
    /// scale.
    pub fn new(scale: f32) -> Self {
        Self {
            scale,
            window: None,
        }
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
}

impl RenderReport {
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
