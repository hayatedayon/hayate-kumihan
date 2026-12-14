//! Display list: the backend-neutral output of layout.
//!
//! Coordinates are in page space, origin at the top-left, unit is the
//! same abstract pixel used by [`crate::LayoutSettings`]. A renderer
//! (tiny-skia, Slint, wgpu, ...) consumes a [`Page`] plus the
//! fonts ([`crate::Fonts`]) owned by [`crate::Engine`] and rasterises glyphs.

use std::sync::Arc;

use crate::color::Color;
use crate::fonts::{FontId, FontWeight, GlyphFlags};
use crate::location::CharOffset;

/// One laid-out page.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Page {
    /// Width of the page in page units.
    pub width: f32,
    /// Height of the page in page units.
    pub height: f32,
    /// What to draw, in painting order (see [`DisplayItem::z_index`] for stacking).
    pub items: Vec<DisplayItem>,
    /// Link hit rectangles on this page (one per line segment of a
    /// link; a link wrapping across columns/rows yields several).
    pub links: Vec<LinkRect>,
    /// Chapter this page belongs to (chapters start on a new page,
    /// so a page never spans two chapters).
    pub chapter_index: usize,
    /// Char offset range [start, end) of this page's text inside the
    /// chapter plain text. Both 0 for image-only pages.
    pub char_start: CharOffset,
    /// End of the range (exclusive); see `char_start`.
    pub char_end: CharOffset,
    /// True for vertical writing (columns right to left), false for
    /// horizontal rows. Selection/hit-testing needs the flow axis.
    pub vertical: bool,
    /// Page background colour from the theme or CSS, when set.
    /// Renderers fill with this instead of white.
    pub background: Option<Color>,
}

/// Axis-aligned rectangle in page coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a rectangle is always x, y, width and height"
)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Page {
    /// An empty horizontal page of the given size, with no items,
    /// no links and no background colour. Fill it in by assigning
    /// the public fields.
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            items: Vec::new(),
            links: Vec::new(),
            chapter_index: 0,
            char_start: CharOffset(0),
            char_end: CharOffset(0),
            vertical: false,
            background: None,
        }
    }

    /// Move every item and link rectangle by (`dx`, `dy`).
    pub fn translate(&mut self, dx: f32, dy: f32) {
        for item in &mut self.items {
            match item {
                DisplayItem::Glyph(g) => {
                    g.x += dx;
                    g.y += dy;
                }
                DisplayItem::Rect(r) => {
                    r.x += dx;
                    r.y += dy;
                }
                DisplayItem::Image(img) => {
                    img.x += dx;
                    img.y += dy;
                }
            }
        }
        for link in &mut self.links {
            link.x += dx;
            link.y += dy;
        }
    }

    /// Uniformly scale every item and link rectangle about the
    /// origin, then translate by (`dx`, `dy`). Glyph font sizes
    /// and shadow offsets scale too; `transform` effects are
    /// about each item's centre and need no change.
    pub fn scale_translate(&mut self, scale: f32, dx: f32, dy: f32) {
        fn scale_effects(effects: &mut Option<Arc<DisplayEffects>>, scale: f32) {
            if let Some(effects) = effects {
                let effects = Arc::make_mut(effects);
                for shadow in &mut effects.shadow {
                    shadow.dx *= scale;
                    shadow.dy *= scale;
                    shadow.blur *= scale;
                    shadow.spread *= scale;
                }
            }
        }
        for item in &mut self.items {
            match item {
                DisplayItem::Glyph(g) => {
                    g.x = g.x * scale + dx;
                    g.y = g.y * scale + dy;
                    g.cell_w *= scale;
                    g.cell_h *= scale;
                    g.font_size *= scale;
                    scale_effects(&mut g.effects, scale);
                }
                DisplayItem::Rect(r) => {
                    r.x = r.x * scale + dx;
                    r.y = r.y * scale + dy;
                    r.w *= scale;
                    r.h *= scale;
                    r.radius *= scale;
                    for radius in &mut r.radii {
                        *radius *= scale;
                    }
                    scale_effects(&mut r.effects, scale);
                }
                DisplayItem::Image(img) => {
                    img.x = img.x * scale + dx;
                    img.y = img.y * scale + dy;
                    img.w *= scale;
                    img.h *= scale;
                    img.radius *= scale;
                    scale_effects(&mut img.effects, scale);
                }
            }
        }
        for link in &mut self.links {
            link.x = link.x * scale + dx;
            link.y = link.y * scale + dy;
            link.w *= scale;
            link.h *= scale;
        }
    }

    fn base_glyphs(&self) -> impl Iterator<Item = &GlyphPlacement> {
        self.items.iter().filter_map(|item| match item {
            DisplayItem::Glyph(g) if !g.annotation => Some(g),
            _ => None,
        })
    }

    /// Caret char offset nearest to a point on the page, for text
    /// selection: the glyph cell containing the point (or the
    /// nearest cell when the point falls in a gap), resolved to the
    /// offset before or after that glyph by which half of the cell
    /// along the flow axis the point is in. `None` on pages with no
    /// base text.
    pub fn caret_offset_at_point(&self, x: f32, y: f32) -> Option<CharOffset> {
        let mut best: Option<(&GlyphPlacement, f32)> = None;
        for g in self.base_glyphs() {
            let dx = (g.x - x).max(x - (g.x + g.cell_w)).max(0.0);
            let dy = (g.y - y).max(y - (g.y + g.cell_h)).max(0.0);
            let dist = dx * dx + dy * dy;
            if best.is_none_or(|(_, d)| dist < d) {
                best = Some((g, dist));
            }
        }
        let (g, _) = best?;
        let after = if self.vertical {
            y > g.y + g.cell_h / 2.0
        } else {
            x > g.x + g.cell_w / 2.0
        };
        Some(CharOffset(if after {
            g.char_offset as usize + g.char_len as usize
        } else {
            g.char_offset as usize
        }))
    }

    /// Rectangles covering the char range `[start, end)` on this
    /// page, merged per column/row segment. Used for selection and
    /// marker/highlight backgrounds. Ranges are clamped to the
    /// page; an empty or off-page range yields no rectangles.
    pub fn rects_for_range(&self, start: CharOffset, end: CharOffset) -> Vec<Rect> {
        if start >= end {
            return Vec::new();
        }
        let mut rects: Vec<Rect> = Vec::new();
        for g in self.base_glyphs() {
            if g.char_offset as usize + g.char_len as usize <= start.get()
                || g.char_offset as usize >= end.get()
            {
                continue;
            }
            let r = Rect {
                x: g.x,
                y: g.y,
                w: g.cell_w,
                h: g.cell_h,
            };
            // Merge with the previous rectangle when it is the same
            // column (vertical) or row (horizontal) and contiguous.
            let merged = rects.last_mut().is_some_and(|last: &mut Rect| {
                let same_line = if self.vertical {
                    (last.x - r.x).abs() < 1.0 && (last.w - r.w).abs() < 1.0
                } else {
                    (last.y - r.y).abs() < 1.0 && (last.h - r.h).abs() < 1.0
                };
                let contiguous = if self.vertical {
                    (r.y - (last.y + last.h)).abs() < 2.0
                } else {
                    (r.x - (last.x + last.w)).abs() < 2.0
                };
                if same_line && contiguous {
                    if self.vertical {
                        last.h = r.y + r.h - last.y;
                    } else {
                        last.w = r.x + r.w - last.x;
                    }
                    true
                } else {
                    false
                }
            });
            if !merged {
                rects.push(r);
            }
        }
        rects
    }

    /// Background rectangles for a highlight/marker over the char
    /// range, ready to insert at the front of `items` (behind the
    /// glyphs) or to draw as an overlay.
    pub fn highlight_rects(
        &self,
        start: CharOffset,
        end: CharOffset,
        color: Color,
    ) -> Vec<RectPlacement> {
        self.rects_for_range(start, end)
            .into_iter()
            .map(|r| RectPlacement::new(r.x, r.y, r.w, r.h, color))
            .collect()
    }

    /// Draw highlights (search hits, markers) as background rectangles
    /// behind the glyphs of this page. Only the highlights of this page's
    /// chapter are used. Call it on a page you got from the engine; the
    /// page boundaries do not change.
    pub fn apply_highlights(&mut self, highlights: &[crate::Highlight]) {
        let mut rects: Vec<DisplayItem> = Vec::new();
        for highlight in highlights {
            if highlight.chapter_index == self.chapter_index {
                rects.extend(
                    self.highlight_rects(highlight.char_start, highlight.char_end, highlight.color)
                        .into_iter()
                        .map(DisplayItem::Rect),
                );
            }
        }
        if !rects.is_empty() {
            rects.append(&mut self.items);
            self.items = rects;
        }
    }

    /// Images placed on this page, in drawing order.
    pub fn images(&self) -> impl Iterator<Item = &ImagePlacement> {
        self.items.iter().filter_map(|item| match item {
            DisplayItem::Image(img) => Some(img),
            _ => None,
        })
    }

    /// Topmost image whose rectangle contains the point, for
    /// tap-to-zoom. `None` when the point is not on an image.
    pub fn image_at_point(&self, x: f32, y: f32) -> Option<&ImagePlacement> {
        self.items.iter().rev().find_map(|item| match item {
            DisplayItem::Image(img) if img.contains(x, y) => Some(img),
            _ => None,
        })
    }
}

/// A tappable/clickable link area in page coordinates.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct LinkRect {
    /// Left edge of the area.
    pub x: f32,
    /// Top edge of the area.
    pub y: f32,
    /// Width of the area.
    pub w: f32,
    /// Height of the area.
    pub h: f32,
    /// Resolved target: archive path (+ `#fragment`) for in-book
    /// links, raw URL for external ones.
    pub href: String,
    /// Target chapter index for in-book links.
    pub chapter_index: Option<usize>,
    /// Target char offset inside the target chapter's plain text.
    pub char_offset: Option<CharOffset>,
}

/// One drawable element on a page.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum DisplayItem {
    /// A glyph (one character of text, a ruby character, a marker).
    Glyph(GlyphPlacement),
    /// A filled rectangle (a background, a border, a rule).
    Rect(RectPlacement),
    /// A raster image.
    Image(ImagePlacement),
}

/// A single glyph placed in a cell.
///
/// `x`/`y` are the cell's top-left corner; `cell_w`/`cell_h` its size.
/// The glyph mask is drawn upright with its baseline at
/// `y + font_size * 0.88` (matching cosmic-text's ascent ratio for the
/// fonts we target), unless `rotate_cw` is set (sideways Latin text in
/// vertical writing). Then the mask is rotated 90 degrees clockwise
/// about its baseline: the em box (`font_size` square) is centred across
/// the cell's width, so the baseline lies `font_size * 0.88` left of the
/// box's right edge, and every glyph of a run shares it whatever its
/// bitmap size. Along the line the mask is centred in `cell_h`.
///
/// Rare decorations (shadow/transform/clip/filter/mask) live in the
/// shared [`DisplayEffects`] behind `effects`, so the common glyph
/// stays small: this struct is 64 bytes, and a whole page of glyphs
/// is the dominant allocation of a laid-out book.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct GlyphPlacement {
    /// The font of the glyph. To draw it, pass the whole placement to
    /// [`crate::Fonts::glyph_image`].
    pub font_id: FontId,
    /// Shared decorations; `None` for undecorated glyphs (the
    /// overwhelmingly common case). Glyphs shaped from one run
    /// share a single allocation.
    pub effects: Option<Arc<DisplayEffects>>,
    /// Left edge of the glyph's cell.
    pub x: f32,
    /// Top edge of the glyph's cell.
    pub y: f32,
    /// Width of the cell.
    pub cell_w: f32,
    /// Height of the cell.
    pub cell_h: f32,
    /// Font size in page units.
    pub font_size: f32,
    /// Char offset in the chapter plain text; ruby readings and
    /// emphasis marks carry their base character's offset.
    /// Chapters are capped far below `u32::MAX` chars.
    pub char_offset: u32,
    /// `z-index` stacking order within the page (stable).
    pub z_index: i32,
    /// Text color, RGBA 0..=255 per channel.
    pub color: Color,
    /// Source character, kept for debugging / text extraction.
    pub ch: char,
    /// Flags that change how the glyph is drawn (synthetic italic, hinting
    /// off, and so on).
    pub flags: GlyphFlags,
    /// Index of the glyph in its font. It means something only together with `font_id`.
    pub glyph_id: u16,
    /// The weight to draw with (the `wght` axis of a variable font).
    pub weight: FontWeight,
    /// Chars covered by this glyph (ligatures cover several),
    /// saturating at `u16::MAX`.
    pub char_len: u16,
    /// Whether the glyph mask is rotated 90 degrees clockwise inside its cell (see the type's description).
    pub rotate_cw: bool,
    /// Annotation glyph (ruby reading, emphasis mark, list marker):
    /// not base text, excluded from selection and page char ranges.
    pub annotation: bool,
}

impl GlyphPlacement {
    /// `text-shadow` layers (first painted on top).
    pub fn text_shadow(&self) -> &[Shadow] {
        self.effects.as_deref().map_or(&[], |e| &e.shadow)
    }
    /// Affine `transform` about the cell centre, when set.
    pub fn transform(&self) -> Option<Transform> {
        self.effects.as_deref().and_then(|e| e.transform)
    }
    /// `clip-path`, resolved against the cell box.
    pub fn clip(&self) -> Option<&ClipPath> {
        self.effects.as_deref().and_then(|e| e.clip.as_ref())
    }
    /// `filter` functions, applied in order.
    pub fn filter(&self) -> &[FilterFn] {
        self.effects.as_deref().map_or(&[], |e| &e.filter)
    }
    /// `mask` gradient, when set.
    pub fn mask(&self) -> Option<&Gradient> {
        self.effects.as_deref().and_then(|e| e.mask.as_ref())
    }
    /// `mask-image` of the glyph, when set.
    pub fn mask_image(&self) -> Option<&ImageHandle> {
        self.effects.as_deref().and_then(|e| e.mask_image.as_ref())
    }

    /// Mutable decorations, allocating (or unsharing) on first
    /// use. Hosts use this to add e.g. a transform after layout.
    pub fn effects_mut(&mut self) -> &mut DisplayEffects {
        Arc::make_mut(
            self.effects
                .get_or_insert_with(|| Arc::new(DisplayEffects::default())),
        )
    }
}

/// Decorations that only a minority of display items carry:
/// shadows, transforms, clipping, filters, masks, gradient fills
/// and blending. Keeping them behind one shared allocation keeps
/// [`GlyphPlacement`] / [`RectPlacement`] / [`ImagePlacement`]
/// (and therefore every page's item vector) small, while items
/// from one styled run share a single `Arc`.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct DisplayEffects {
    /// `box-shadow` / `text-shadow` layers (first painted on top).
    pub shadow: Vec<Shadow>,
    /// Affine `transform` about the item centre, when set.
    pub transform: Option<Transform>,
    /// `clip-path`, resolved against the item box.
    pub clip: Option<ClipPath>,
    /// `filter` functions, applied in order.
    pub filter: Vec<FilterFn>,
    /// `mask` gradient, when set.
    pub mask: Option<Gradient>,
    /// `mask-image: url(...)` decoded image, stretched over
    /// the item box; alpha scales by luminance x alpha.
    pub mask_image: Option<ImageHandle>,
    /// Gradient fill (rectangles); replaces the flat colour.
    pub gradient: Option<Gradient>,
    /// `mix-blend-mode` keyword when not `normal`.
    pub blend_mode: Option<String>,
    /// `backdrop-filter` functions (rectangles/images).
    pub backdrop_filter: Vec<FilterFn>,
}

impl DisplayEffects {
    /// Whether no decoration is set.
    pub fn is_empty(&self) -> bool {
        self.shadow.is_empty()
            && self.transform.is_none()
            && self.clip.is_none()
            && self.filter.is_empty()
            && self.mask.is_none()
            && self.mask_image.is_none()
            && self.gradient.is_none()
            && self.blend_mode.is_none()
            && self.backdrop_filter.is_empty()
    }

    /// Wrap in the shared allocation, or `None` when empty so
    /// undecorated items pay nothing.
    pub fn into_arc(self) -> Option<Arc<Self>> {
        if self.is_empty() {
            None
        } else {
            Some(Arc::new(self))
        }
    }
}

/// A filled rectangle: a background, a border, a rule or a table cell.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RectPlacement {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
    /// RGBA, 0..=255 per channel.
    pub color: Color,
    /// Corner radius in px (`border-radius`); 0 = square.
    /// Renderers that ignore it still draw a correct box.
    pub radius: f32,
    /// Per-corner radii (TL, TR, BR, BL); overrides `radius`
    /// when any entry is non-zero.
    pub radii: [f32; 4],
    /// Shared decorations (gradient/shadow/transform/clip/
    /// filter/blend/mask/backdrop); `None` for a plain box.
    pub effects: Option<Arc<DisplayEffects>>,
    /// `z-index` stacking order within the page (stable).
    pub z_index: i32,
}

impl RectPlacement {
    /// Gradient fill; when set it replaces the flat `color`.
    pub fn gradient(&self) -> Option<&Gradient> {
        self.effects.as_deref().and_then(|e| e.gradient.as_ref())
    }
    /// `box-shadow` layers (first painted on top).
    pub fn shadow(&self) -> &[Shadow] {
        self.effects.as_deref().map_or(&[], |e| &e.shadow)
    }
    /// Affine `transform` about the rectangle centre, when set.
    pub fn transform(&self) -> Option<Transform> {
        self.effects.as_deref().and_then(|e| e.transform)
    }
    /// `clip-path`, resolved against the rectangle, when set.
    pub fn clip(&self) -> Option<&ClipPath> {
        self.effects.as_deref().and_then(|e| e.clip.as_ref())
    }
    /// `filter` functions, applied in order.
    pub fn filter(&self) -> &[FilterFn] {
        self.effects.as_deref().map_or(&[], |e| &e.filter)
    }
    /// `mix-blend-mode` keyword when not `normal`.
    pub fn blend_mode(&self) -> Option<&str> {
        self.effects
            .as_deref()
            .and_then(|e| e.blend_mode.as_deref())
    }
    /// `mask` gradient, when set.
    pub fn mask(&self) -> Option<&Gradient> {
        self.effects.as_deref().and_then(|e| e.mask.as_ref())
    }
    /// `mask-image` decoded image, when set.
    pub fn mask_image(&self) -> Option<&ImageHandle> {
        self.effects.as_deref().and_then(|e| e.mask_image.as_ref())
    }
    /// `backdrop-filter` functions, applied to what is behind the rectangle.
    pub fn backdrop_filter(&self) -> &[FilterFn] {
        self.effects.as_deref().map_or(&[], |e| &e.backdrop_filter)
    }

    /// Mutable decorations, allocating (or unsharing) on first
    /// use. Hosts use this to add e.g. a transform after layout.
    pub fn effects_mut(&mut self) -> &mut DisplayEffects {
        Arc::make_mut(
            self.effects
                .get_or_insert_with(|| Arc::new(DisplayEffects::default())),
        )
    }
}

impl RectPlacement {
    /// A square, flat-coloured rectangle with no decorations.
    pub fn new(x: f32, y: f32, w: f32, h: f32, color: Color) -> Self {
        Self {
            x,
            y,
            w,
            h,
            color,
            radius: 0.0,
            radii: [0.0; 4],
            effects: None,
            z_index: 0,
        }
    }
    /// This rectangle with rounded corners of `radius` page units (negative values count as 0).
    pub fn rounded(mut self, radius: f32) -> Self {
        self.radius = radius.max(0.0);
        self
    }
}

/// A decoded raster image placed on the page (scaled to `w` x `h`).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ImagePlacement {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width the image is scaled to.
    pub w: f32,
    /// Height the image is scaled to.
    pub h: f32,
    /// The decoded pixels, shared with every other placement of the same image.
    pub image: ImageHandle,
    /// Source reference / alt text / crop, boxed so the common
    /// display-item vector stays small; see [`ImagePlacement::href`].
    pub meta: Option<Box<ImageMeta>>,
    /// Intrinsic pixel size of the source image (for SVG, the
    /// rasterised size, capped at 1600px on the long side).
    pub intrinsic_width: u32,
    /// Intrinsic pixel height; see `intrinsic_width`.
    pub intrinsic_height: u32,
    /// `border-radius` in px for the placed image.
    pub radius: f32,
    /// Shared decorations (shadow/transform/clip/filter/blend/
    /// mask/backdrop); `None` for a plain image.
    pub effects: Option<Arc<DisplayEffects>>,
    /// `z-index` stacking order within the page (stable).
    pub z_index: i32,
}

/// Boxed per-image metadata (see [`ImagePlacement::meta`]).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ImageMeta {
    /// Archive path of the source image (`Book::images` key), for
    /// zoom display from the original bytes. `None` for inline
    /// SVG markup, which has no archive entry.
    pub href: Option<String>,
    /// `alt` text as written (empty when absent).
    pub alt: String,
    /// Source crop rectangle in intrinsic pixels
    /// (`object-fit: cover` / `none` with `object-position`).
    /// `None` draws the whole image into `w` x `h`.
    pub crop: Option<Rect>,
}

impl ImagePlacement {
    /// Archive path of the source image, when it has one.
    pub fn href(&self) -> Option<&str> {
        self.meta.as_deref().and_then(|m| m.href.as_deref())
    }
    /// `alt` text as written (empty when absent).
    pub fn alt(&self) -> &str {
        self.meta.as_deref().map_or("", |m| &m.alt)
    }
    /// Source crop rectangle in intrinsic pixels, when cropped.
    pub fn crop(&self) -> Option<Rect> {
        self.meta.as_deref().and_then(|m| m.crop)
    }
    /// `box-shadow` layers (first painted on top).
    pub fn shadow(&self) -> &[Shadow] {
        self.effects.as_deref().map_or(&[], |e| &e.shadow)
    }
    /// Affine `transform` about the image centre, when set.
    pub fn transform(&self) -> Option<Transform> {
        self.effects.as_deref().and_then(|e| e.transform)
    }
    /// `clip-path`, resolved against the image box, when set.
    pub fn clip(&self) -> Option<&ClipPath> {
        self.effects.as_deref().and_then(|e| e.clip.as_ref())
    }
    /// `filter` functions, applied in order.
    pub fn filter(&self) -> &[FilterFn] {
        self.effects.as_deref().map_or(&[], |e| &e.filter)
    }
    /// `mix-blend-mode` keyword when not `normal`.
    pub fn blend_mode(&self) -> Option<&str> {
        self.effects
            .as_deref()
            .and_then(|e| e.blend_mode.as_deref())
    }
    /// `mask` gradient, when set.
    pub fn mask(&self) -> Option<&Gradient> {
        self.effects.as_deref().and_then(|e| e.mask.as_ref())
    }
    /// `mask-image` decoded image, when set.
    pub fn mask_image(&self) -> Option<&ImageHandle> {
        self.effects.as_deref().and_then(|e| e.mask_image.as_ref())
    }
    /// `backdrop-filter` functions, applied to what is behind the image.
    pub fn backdrop_filter(&self) -> &[FilterFn] {
        self.effects.as_deref().map_or(&[], |e| &e.backdrop_filter)
    }
    /// Mutable decorations, allocating (or unsharing) on first use.
    pub fn effects_mut(&mut self) -> &mut DisplayEffects {
        Arc::make_mut(
            self.effects
                .get_or_insert_with(|| Arc::new(DisplayEffects::default())),
        )
    }
    /// Page-space rectangle the image occupies.
    pub fn rect(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    /// True when the point is inside the placed rectangle.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    /// Width / height of the intrinsic image.
    pub fn aspect_ratio(&self) -> f32 {
        if self.intrinsic_height == 0 {
            1.0
        } else {
            self.intrinsic_width as f32 / self.intrinsic_height as f32
        }
    }

    /// True when the page shows the image larger than its
    /// intrinsic size (zooming further only softens it).
    pub fn is_upscaled(&self) -> bool {
        self.w > self.intrinsic_width as f32 || self.h > self.intrinsic_height as f32
    }

    /// Scale factor that fits the intrinsic image inside a
    /// `max_w` x `max_h` viewport (zoom-to-fit). Above 1.0 the
    /// image would be upscaled; hosts that avoid that clamp to
    /// 1.0 themselves.
    pub fn fit_scale(&self, max_w: f32, max_h: f32) -> f32 {
        if self.intrinsic_width == 0 || self.intrinsic_height == 0 {
            return 1.0;
        }
        (max_w / self.intrinsic_width as f32).min(max_h / self.intrinsic_height as f32)
    }

    /// Display size when zoomed to fit a viewport, keeping the
    /// aspect ratio.
    pub fn fit_size(&self, max_w: f32, max_h: f32) -> (f32, f32) {
        let scale = self.fit_scale(max_w, max_h);
        (
            self.intrinsic_width as f32 * scale,
            self.intrinsic_height as f32 * scale,
        )
    }
}

/// Decoded image pixels: row-major RGBA8, `width * height * 4` bytes, with
/// **premultiplied** alpha (each colour channel is already multiplied by
/// alpha, the form tiny-skia and most GPU pipelines blend with).
#[derive(Debug)]
#[non_exhaustive]
pub struct DecodedImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major RGBA8, `width * height * 4` bytes, premultiplied.
    pub rgba: Vec<u8>,
}

impl DecodedImage {
    /// Pixels from a premultiplied RGBA8 buffer of `width * height * 4`
    /// bytes. A buffer of another length is truncated or padded with zeros.
    pub fn new(width: u32, height: u32, mut rgba: Vec<u8>) -> Self {
        let len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        rgba.resize(len, 0);
        Self {
            width,
            height,
            rgba,
        }
    }
}

/// Identifies the source image behind an [`ImageHandle`]: the same image
/// has the same id on every page and in every chapter. A renderer can key a
/// texture or decoded-pixel cache on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageId(u64);

impl ImageId {
    /// The id of an image from its encoded bytes (FNV-1a over the bytes, so
    /// it does not depend on the Rust version).
    pub(crate) fn of_bytes(bytes: &[u8]) -> Self {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Self(hash)
    }

    /// The id as a number, for logs and keys of your own.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// An image placed on a page: its size and a way to get the pixels.
///
/// Cloning is cheap. Get the pixels with [`ImageHandle::decode`]; the
/// handle is opaque, so how the pixels are kept (decoded when the chapter
/// was laid out, or later on demand) can change without changing this API.
/// The handle keeps the image alive, also after the book is closed.
#[derive(Clone)]
pub struct ImageHandle {
    // One pointer, so that an `ImagePlacement` stays small.
    inner: Arc<ImageSource>,
}

struct ImageSource {
    id: ImageId,
    width: u32,
    height: u32,
    pixels: Arc<DecodedImage>,
}

impl ImageHandle {
    /// A handle for an image whose pixels are already decoded.
    pub(crate) fn from_decoded(id: ImageId, pixels: Arc<DecodedImage>) -> Self {
        Self {
            inner: Arc::new(ImageSource {
                id,
                width: pixels.width,
                height: pixels.height,
                pixels,
            }),
        }
    }

    /// Width of the decoded image in pixels (an SVG is rasterised at its
    /// intrinsic size, capped at 1600 px on the long side).
    pub fn width(&self) -> u32 {
        self.inner.width
    }

    /// Height of the decoded image in pixels.
    pub fn height(&self) -> u32 {
        self.inner.height
    }

    /// Identifies the source image; see [`ImageId`].
    pub fn id(&self) -> ImageId {
        self.inner.id
    }

    /// The decoded pixels, shared (to count and compare what a page holds).
    pub(crate) fn pixels_arc(&self) -> &Arc<DecodedImage> {
        &self.inner.pixels
    }

    /// The decoded pixels. Cloning the result is cheap.
    ///
    /// Fails with [`ErrorKind::Corrupt`](crate::ErrorKind::Corrupt),
    /// [`LimitExceeded`](crate::ErrorKind::LimitExceeded) or
    /// [`Unsupported`](crate::ErrorKind::Unsupported) when the image
    /// cannot be decoded within the safety limits.
    pub fn decode(&self) -> crate::Result<Arc<DecodedImage>> {
        Ok(Arc::clone(&self.inner.pixels))
    }
}

impl std::fmt::Debug for ImageHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageHandle")
            .field("id", &self.inner.id)
            .field("width", &self.inner.width)
            .field("height", &self.inner.height)
            .finish_non_exhaustive()
    }
}

/// Affine transform matrix `[a, b, c, d, e, f]` mapping
/// `(x, y)` to `(a*x + c*y + e, b*x + d*y + f)`, in page
/// coordinates. Layout resolves `transform` about the element
/// box centre (or `transform-origin`) into this form.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a 2D affine transform is always six numbers"
)]
pub struct Transform(pub [f32; 6]);

impl Transform {
    /// The transform that changes nothing.
    pub fn identity() -> Self {
        Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }
    /// A move by `dx` and `dy`.
    pub fn translate(dx: f32, dy: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, dx, dy])
    }
    /// `self ∘ other` (apply `other` first, then `self`).
    pub fn then(self, other: Transform) -> Transform {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = other.0;
        Transform([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }
    /// Where the point `(x, y)` goes.
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
    /// Whether this is the transform that changes nothing.
    pub fn is_identity(&self) -> bool {
        self.0 == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    }
}

/// One `box-shadow` / `text-shadow` layer.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a shadow is fixed by the CSS box-shadow shape"
)]
pub struct Shadow {
    /// Horizontal offset of the shadow.
    pub dx: f32,
    /// Vertical offset of the shadow.
    pub dy: f32,
    /// Blur radius.
    pub blur: f32,
    /// Spread radius (positive grows the shadow).
    pub spread: f32,
    /// Colour of the shadow.
    pub color: Color,
    /// Whether the shadow is drawn inside the box (`inset`) instead of outside.
    pub inset: bool,
}

/// Gradient fill for a rectangle.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Gradient {
    /// The shape of the gradient.
    pub kind: GradientKind,
    /// Colour stops as (position, colour). Positions are fractions along the gradient line, in ascending order.
    pub stops: Vec<(f32, Color)>,
    /// Whether the gradient repeats (`repeating-*-gradient`).
    pub repeating: bool,
}

/// The shape of a [`Gradient`]. Positions are fractions of the box (0.0 to 1.0).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum GradientKind {
    /// `linear-gradient`.
    Linear {
        /// The CSS angle in degrees (0 is towards the top, 90 towards the right).
        angle_deg: f32,
    },
    /// `radial-gradient`.
    Radial {
        /// Horizontal centre.
        cx: f32,
        /// Vertical centre.
        cy: f32,
        /// Radius of the 100% stop.
        radius: f32,
    },
    /// `conic-gradient`.
    Conic {
        /// Horizontal centre.
        cx: f32,
        /// Vertical centre.
        cy: f32,
        /// Angle in degrees where the first stop starts.
        from_deg: f32,
    },
}

impl Gradient {
    /// The colour at the point `(fx, fy)`, given as fractions of the box (0.0 to 1.0 on both axes).
    pub fn sample(&self, fx: f32, fy: f32) -> Color {
        if self.stops.is_empty() {
            return Color::TRANSPARENT;
        }
        let t = match self.kind {
            GradientKind::Linear { angle_deg } => {
                let rad = angle_deg.to_radians();
                let (dx, dy) = (rad.sin(), -rad.cos());
                0.5 + (fx - 0.5) * dx + (fy - 0.5) * dy
            }
            GradientKind::Radial { cx, cy, radius } => {
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                if radius > 0.0 {
                    d / radius
                } else {
                    1.0
                }
            }
            GradientKind::Conic { cx, cy, from_deg } => {
                let ang = (fx - cx).atan2(-(fy - cy)).to_degrees();
                (ang - from_deg).rem_euclid(360.0) / 360.0
            }
        };
        let t = if self.repeating {
            let first = self.stops.first().map(|s| s.0).unwrap_or(0.0);
            let last = self.stops.last().map(|s| s.0).unwrap_or(1.0);
            let span = (last - first).max(1e-6);
            first + (t - first).rem_euclid(span)
        } else {
            t.clamp(0.0, 1.0)
        };
        let stops = &self.stops;
        if t <= stops[0].0 {
            return stops[0].1;
        }
        for pair in stops.windows(2) {
            let (p0, c0) = (pair[0].0, pair[0].1.to_array());
            let (p1, c1) = (pair[1].0, pair[1].1.to_array());
            if t <= p1 {
                let f = if p1 > p0 { (t - p0) / (p1 - p0) } else { 0.0 };
                let mut out = [0u8; 4];
                for i in 0..4 {
                    out[i] = (f32::from(c0[i]) + (f32::from(c1[i]) - f32::from(c0[i])) * f)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
                return Color::from(out);
            }
        }
        stops[stops.len() - 1].1
    }
}

/// A length that may be a percentage of the reference box.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a clip coordinate is either a length or a percentage of the box"
)]
pub struct ClipCoord {
    /// The number: pixels, or percent when `percent` is set.
    pub value: f32,
    /// Whether `value` is a percentage of the box side.
    pub percent: bool,
}
impl ClipCoord {
    /// The length in pixels, given the box side `base` that a percentage refers to.
    pub fn resolve(&self, base: f32) -> f32 {
        if self.percent {
            self.value / 100.0 * base
        } else {
            self.value
        }
    }
}

/// `clip-path` basic shapes, resolved against the element box.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClipPath {
    /// `inset()`: the box shrunk by the four distances.
    Inset {
        /// Distance from the top edge.
        top: ClipCoord,
        /// Distance from the right edge.
        right: ClipCoord,
        /// Distance from the bottom edge.
        bottom: ClipCoord,
        /// Distance from the left edge.
        left: ClipCoord,
        /// Corner radius in page units.
        radius: f32,
    },
    /// `circle()`.
    Circle {
        /// Radius.
        radius: ClipCoord,
        /// Horizontal centre.
        cx: ClipCoord,
        /// Vertical centre.
        cy: ClipCoord,
    },
    /// `ellipse()`.
    Ellipse {
        /// Horizontal radius.
        rx: ClipCoord,
        /// Vertical radius.
        ry: ClipCoord,
        /// Horizontal centre.
        cx: ClipCoord,
        /// Vertical centre.
        cy: ClipCoord,
    },
    /// `polygon()`: the corner points, in order.
    Polygon(Vec<(ClipCoord, ClipCoord)>),
    /// Absolute page-space rectangle (overflow clipping).
    PageRect {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        w: f32,
        /// Height.
        h: f32,
    },
}
impl ClipPath {
    /// Whether the point `(px, py)` is inside the shape, for an element box at `(x, y)` of size `w` x `h`.
    pub fn contains(&self, x: f32, y: f32, w: f32, h: f32, px: f32, py: f32) -> bool {
        match self {
            ClipPath::Inset {
                top,
                right,
                bottom,
                left,
                ..
            } => {
                px >= x + left.resolve(w)
                    && px <= x + w - right.resolve(w)
                    && py >= y + top.resolve(h)
                    && py <= y + h - bottom.resolve(h)
            }
            ClipPath::Circle { radius, cx, cy } => {
                let r = radius.resolve((w * w + h * h).sqrt() / std::f32::consts::SQRT_2);
                let (cx, cy) = (x + cx.resolve(w), y + cy.resolve(h));
                (px - cx).powi(2) + (py - cy).powi(2) <= r * r
            }
            ClipPath::Ellipse { rx, ry, cx, cy } => {
                let (rx, ry) = (rx.resolve(w).max(0.01), ry.resolve(h).max(0.01));
                let (cx, cy) = (x + cx.resolve(w), y + cy.resolve(h));
                ((px - cx) / rx).powi(2) + ((py - cy) / ry).powi(2) <= 1.0
            }
            ClipPath::PageRect { x, y, w, h } => px >= *x && px <= x + w && py >= *y && py <= y + h,
            ClipPath::Polygon(points) => {
                if points.len() < 3 {
                    return true;
                }
                let pts: Vec<(f32, f32)> = points
                    .iter()
                    .map(|(a, b)| (x + a.resolve(w), y + b.resolve(h)))
                    .collect();
                let mut inside = false;
                let mut j = pts.len() - 1;
                for i in 0..pts.len() {
                    let (xi, yi) = pts[i];
                    let (xj, yj) = pts[j];
                    if (yi > py) != (yj > py) {
                        let x_at = xi + (py - yi) / (yj - yi) * (xj - xi);
                        if px < x_at {
                            inside = !inside;
                        }
                    }
                    j = i;
                }
                inside
            }
        }
    }
}

/// One `filter` function.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum FilterFn {
    /// `blur()`: blur radius.
    Blur(f32),
    /// `brightness()`: 1.0 is unchanged.
    Brightness(f32),
    /// `contrast()`: 1.0 is unchanged.
    Contrast(f32),
    /// `grayscale()`: 0.0 is unchanged, 1.0 is fully grey.
    Grayscale(f32),
    /// `sepia()`: 0.0 is unchanged, 1.0 is fully sepia.
    Sepia(f32),
    /// `saturate()`: 1.0 is unchanged.
    Saturate(f32),
    /// `hue-rotate()`: the angle in degrees.
    HueRotate(f32),
    /// `invert()`: 0.0 is unchanged, 1.0 is fully inverted.
    Invert(f32),
    /// `opacity()`: 1.0 is unchanged.
    Opacity(f32),
    /// `drop-shadow()`.
    DropShadow(Shadow),
}
impl FilterFn {
    /// The result of this function on one straight-alpha RGBA pixel. `Blur` and `DropShadow` need neighbouring pixels and return the pixel unchanged.
    pub fn apply_pixel(&self, px: [u8; 4]) -> [u8; 4] {
        let [r, g, b, a] = px;
        let (r, g, b) = (f32::from(r), f32::from(g), f32::from(b));
        let clamp = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        match *self {
            FilterFn::Brightness(f) => [clamp(r * f), clamp(g * f), clamp(b * f), a],
            FilterFn::Contrast(f) => [
                clamp((r - 127.5) * f + 127.5),
                clamp((g - 127.5) * f + 127.5),
                clamp((b - 127.5) * f + 127.5),
                a,
            ],
            FilterFn::Grayscale(f) => {
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                [
                    clamp(r + (lum - r) * f),
                    clamp(g + (lum - g) * f),
                    clamp(b + (lum - b) * f),
                    a,
                ]
            }
            FilterFn::Sepia(f) => {
                let (sr, sg, sb) = (
                    0.393 * r + 0.769 * g + 0.189 * b,
                    0.349 * r + 0.686 * g + 0.168 * b,
                    0.272 * r + 0.534 * g + 0.131 * b,
                );
                [
                    clamp(r + (sr - r) * f),
                    clamp(g + (sg - g) * f),
                    clamp(b + (sb - b) * f),
                    a,
                ]
            }
            FilterFn::Saturate(f) => {
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                [
                    clamp(lum + (r - lum) * f),
                    clamp(lum + (g - lum) * f),
                    clamp(lum + (b - lum) * f),
                    a,
                ]
            }
            FilterFn::HueRotate(deg) => {
                let rad = deg.to_radians();
                let (cos, sin) = (rad.cos(), rad.sin());
                let m = [
                    [
                        0.213 + cos * 0.787 - sin * 0.213,
                        0.715 - cos * 0.715 - sin * 0.715,
                        0.072 - cos * 0.072 + sin * 0.928,
                    ],
                    [
                        0.213 - cos * 0.213 + sin * 0.143,
                        0.715 + cos * 0.285 + sin * 0.140,
                        0.072 - cos * 0.072 - sin * 0.283,
                    ],
                    [
                        0.213 - cos * 0.213 - sin * 0.787,
                        0.715 - cos * 0.715 + sin * 0.715,
                        0.072 + cos * 0.928 + sin * 0.072,
                    ],
                ];
                [
                    clamp(m[0][0] * r + m[0][1] * g + m[0][2] * b),
                    clamp(m[1][0] * r + m[1][1] * g + m[1][2] * b),
                    clamp(m[2][0] * r + m[2][1] * g + m[2][2] * b),
                    a,
                ]
            }
            FilterFn::Invert(f) => [
                clamp(r + (255.0 - 2.0 * r) * f),
                clamp(g + (255.0 - 2.0 * g) * f),
                clamp(b + (255.0 - 2.0 * b) * f),
                a,
            ],
            FilterFn::Opacity(f) => [px[0], px[1], px[2], clamp(f32::from(a) * f)],
            FilterFn::Blur(_) | FilterFn::DropShadow(_) => px,
        }
    }
}

impl DisplayItem {
    /// `z-index` stacking order of the item within the page.
    pub fn z_index(&self) -> i32 {
        match self {
            DisplayItem::Glyph(g) => g.z_index,
            DisplayItem::Rect(r) => r.z_index,
            DisplayItem::Image(img) => img.z_index,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The display list is the dominant allocation of a laid-out
    /// book (one item per glyph), so its element size is pinned:
    /// decorations live behind `effects`, not inline.
    #[test]
    fn display_item_stays_small() {
        assert_eq!(std::mem::size_of::<GlyphPlacement>(), 64);
        assert!(std::mem::size_of::<RectPlacement>() <= 64);
        assert!(std::mem::size_of::<ImagePlacement>() <= 64);
        assert!(std::mem::size_of::<DisplayItem>() <= 72);
    }
}
