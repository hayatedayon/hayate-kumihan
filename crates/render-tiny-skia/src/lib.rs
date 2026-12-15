//! tiny-skia renderer for `hayate-kumihan` display lists.
//!
//! This is a reference backend: it rasterises a [`Page`] into a
//! [`tiny_skia::Pixmap`]. Other backends (Slint, wgpu, ...) can consume
//! the same display list instead.

#![warn(missing_docs)]

use hayate_kumihan::{
    DisplayItem, Error, ErrorKind, Fonts, GlyphImageKind, GlyphPlacement, Page, Result,
};

/// The `tiny-skia` this renderer draws with, re-exported so callers use the
/// same version for the [`Pixmap`](tiny_skia::Pixmap) that `render` returns.
pub use tiny_skia;

/// Largest page pixmap `render` allocates, in pixels (256 MiB RGBA).
const MAX_PAGE_PIXELS: u64 = 64 * 1024 * 1024;
/// 箱の上端から基線までの長さの、font_size に対する比（cosmic-text が対象のフォントで使う ascent の比）。
const BASELINE_RATIO: f32 = 0.88;
/// Largest temporary layer for effects, in pixels (64 MiB RGBA).
const MAX_LAYER_PIXELS: u64 = 16 * 1024 * 1024;
/// Most shadows drawn for one item: `box-shadow`s and `drop-shadow()`
/// filters together, in the order they are listed. The rest are not drawn.
const MAX_SHADOWS_PER_ITEM: usize = 8;
/// Most effect work on one page, in layer pixels: each item with effects
/// adds `layer width x layer height x (1 + shadows + blur filters)`, and
/// each `backdrop-filter` adds its region's pixels x its filters. An item
/// that would go past this is drawn without its effects.
const MAX_PAGE_EFFECT_PIXELS: u64 = 64 * 1024 * 1024;

/// Run a drawing closure, turning a panic into an error.
///
/// `AssertUnwindSafe` is sound here: the closure borrows the fonts
/// (whose glyph cache is only a cache, and whose lock ignores
/// poisoning), and a half-drawn pixmap is either dropped with the unwind or
/// handed back to the caller as "partly drawn" (`render_into`).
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
/// # Limits on effects
///
/// Shadows, filters, blends, masks, `border-radius` on images and
/// `backdrop-filter` are drawn in temporary layers, and a crafted book can
/// ask for far more of them than a page needs. The renderer bounds the work
/// and, past a bound, draws the item **without the effect that went past it**
/// (the item itself is still drawn). It does not return an error or a warning
/// for this: [`Renderer::render`] and [`Renderer::render_into`] return `Ok` as
/// before.
///
/// - At most 8 shadows are drawn for one item (`box-shadow`s and `drop-shadow()`
///   filters together, in the order they are listed); the rest are not drawn.
/// - One effect layer is at most 16 Mpx (the item's box plus the margin that
///   its shadows and blurs need, up to 512 px on each side).
/// - The effects on one page together are at most 64 Mpx of layer pixels. Each
///   item with effects adds its layer's width x height x (1 + the number of
///   shadows + the number of `blur()` filters), and each `backdrop-filter`
///   adds its region's pixels x its number of filters. An item that would go
///   past the total is drawn without its effects. The total starts again from
///   zero for every page.
///
/// A page of ordinary text, pictures and a few shadows never reaches these
/// bounds.
#[derive(Debug)]
pub struct Renderer {
    /// Effect work spent on the page being drawn (see `MAX_PAGE_EFFECT_PIXELS`).
    effect_pixels: u64,
    /// The most `effect_pixels` may reach: `MAX_PAGE_EFFECT_PIXELS`, lower in tests.
    effect_limit: u64,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer {
    /// A renderer. It holds no state between pages yet; make one and reuse it.
    pub fn new() -> Self {
        Self {
            effect_pixels: 0,
            effect_limit: MAX_PAGE_EFFECT_PIXELS,
        }
    }

    /// Render one page onto its background colour (white when unset).
    ///
    /// `fonts` must be the fonts the page was laid out with (for example
    /// `engine.fonts()`): glyphs are looked up there.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LimitExceeded`] when the page is too large to
    /// allocate, and [`ErrorKind::Panicked`] when drawing panicked (a
    /// glyph rasteriser or tiny-skia bug on odd input); the panic is
    /// caught and the renderer stays usable.
    pub fn render(&mut self, page: &Page, fonts: &Fonts) -> Result<tiny_skia::Pixmap> {
        catch_render(|| self.render_unguarded(fonts, page))
    }

    fn render_unguarded(&mut self, fonts: &Fonts, page: &Page) -> Result<tiny_skia::Pixmap> {
        let w = (page.width as u32).clamp(1, 16384);
        let h = (page.height as u32).clamp(1, 16384);
        // A page can be at most 64 Mpx (256 MiB of RGBA). Larger pages
        // and failed allocations are errors, not a placeholder image.
        let too_big = u64::from(w) * u64::from(h) > MAX_PAGE_PIXELS;
        let pixmap = if too_big {
            None
        } else {
            tiny_skia::Pixmap::new(w, h)
        };
        let Some(mut pixmap) = pixmap else {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                format!("page of {w}x{h} pixels is too large to render"),
            ));
        };
        self.draw_page(fonts, &mut pixmap.as_mut(), page);
        Ok(pixmap)
    }

    /// Background colour, then the items in z order.
    fn draw_page(&mut self, fonts: &Fonts, pixmap: &mut tiny_skia::PixmapMut<'_>, page: &Page) {
        pixmap.fill(match page.background {
            Some(c) => tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a),
            None => tiny_skia::Color::WHITE,
        });
        self.effect_pixels = 0;
        let mut order: Vec<usize> = (0..page.items.len()).collect();
        order.sort_by_key(|&i| page.items[i].z_index());
        for i in order {
            self.draw_item(fonts, pixmap, &page.items[i]);
        }
    }

    /// Render one page into a pixmap you provide, instead of allocating a
    /// new one: a reader that shows many pages can reuse one buffer (a
    /// page of 1000x1500 pixels is 6 MB).
    ///
    /// The buffer is filled with the page's background and the page is
    /// drawn from its top-left corner. It should be the size of the page
    /// (`page.width` x `page.height`); a smaller buffer shows the top-left
    /// part and a larger one is left with background around the page.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Panicked`] when drawing panicked; the panic is caught,
    /// the renderer stays usable, and the buffer is left partly drawn.
    pub fn render_into(
        &mut self,
        page: &Page,
        fonts: &Fonts,
        target: &mut tiny_skia::PixmapMut<'_>,
    ) -> Result<()> {
        catch_render(|| {
            self.draw_page(fonts, target, page);
            Ok(())
        })
    }

    fn draw_glyph(
        &mut self,
        fonts: &Fonts,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        g: &GlyphPlacement,
    ) {
        let Some(image) = fonts.glyph_image(g) else {
            return;
        };
        // Colour glyphs (CBDT/COLR emoji) arrive as RGBA images;
        // monochrome glyphs as alpha masks.
        let is_color = image.kind == GlyphImageKind::Color;
        let (ox, oy) = if g.rotate_cw {
            // 横に倒した字は、em の箱（一辺が font_size）を枠の幅の中央に置き、
            // その中の基線（箱の上端から 0.88em）に字の基線をそろえる。
            // 倒すと箱の上端が右に来るので、基線は箱の右端から 0.88em 左になる。
            // 字の画像の大きさで中央に置くと、大文字は基線より下に、小文字は上に浮く。
            let baseline_x = g.x + (g.cell_w + g.font_size) / 2.0 - g.font_size * BASELINE_RATIO;
            (
                baseline_x + image.top as f32 - image.height as f32,
                g.y + (g.cell_h - image.width as f32) / 2.0,
            )
        } else {
            let baseline = g.y + g.font_size * BASELINE_RATIO;
            (g.x + image.left as f32, baseline - image.top as f32)
        };
        if is_color {
            blit_color(
                pixmap,
                image.data(),
                image.width,
                image.height,
                ox.round() as i32,
                oy.round() as i32,
                g.rotate_cw,
            );
        } else {
            blit_mask(
                pixmap,
                image.data(),
                image.width,
                image.height,
                ox.round() as i32,
                oy.round() as i32,
                g.rotate_cw,
                g.color.to_array(),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_mask(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    mask: &[u8],
    w: u32,
    h: u32,
    ox: i32,
    oy: i32,
    rotate: bool,
    color: [u8; 4],
) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let pixels = pixmap.pixels_mut();
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let a = mask[(y as u32 * w + x as u32) as usize] as u32 * color[3] as u32 / 255;
            if a == 0 {
                continue;
            }
            let (dx, dy) = if rotate {
                (h as i32 - 1 - y, x)
            } else {
                (x, y)
            };
            let px = ox + dx;
            let py = oy + dy;
            if px < 0 || py < 0 || px >= pw || py >= ph {
                continue;
            }
            let idx = (py * pw + px) as usize;
            let p = pixels[idx];
            let inv = 255 - a;
            let r = ((p.red() as u32 * inv + color[0] as u32 * a) / 255) as u8;
            let g = ((p.green() as u32 * inv + color[1] as u32 * a) / 255) as u8;
            let b = ((p.blue() as u32 * inv + color[2] as u32 * a) / 255) as u8;
            let out_a = (a + p.alpha() as u32 * inv / 255) as u8;
            pixels[idx] = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, out_a)
                .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
    }
}

fn draw_image(pixmap: &mut tiny_skia::PixmapMut<'_>, img: &hayate_kumihan::ImagePlacement) {
    let Ok(src) = img.image.decode() else {
        return;
    };
    // object-fit crop: draw only the crop rectangle of the
    // source, scaled to the placement box.
    let (cx, cy, cw, ch) = match img.crop() {
        Some(c) => (c.x, c.y, c.w, c.h),
        None => (0.0, 0.0, src.width as f32, src.height as f32),
    };
    if cw <= 0.0 || ch <= 0.0 {
        return;
    }
    let Some(src_pixmap) = tiny_skia::PixmapRef::from_bytes(&src.rgba, src.width, src.height)
    else {
        return;
    };
    let scale_x = img.w / cw;
    let scale_y = img.h / ch;
    let transform = tiny_skia::Transform::from_scale(scale_x, scale_y)
        .post_translate(img.x - cx * scale_x, img.y - cy * scale_y);
    // Clip to the placement box so the cropped-out parts of the
    // source do not spill over neighbouring text.
    let mut mask = tiny_skia::Mask::new(pixmap.width(), pixmap.height());
    if let Some(mask) = &mut mask {
        if let Some(rect) = tiny_skia::Rect::from_xywh(img.x, img.y, img.w, img.h) {
            let mut pb = tiny_skia::PathBuilder::new();
            pb.push_rect(rect);
            if let Some(path) = pb.finish() {
                mask.fill_path(
                    &path,
                    tiny_skia::FillRule::Winding,
                    true,
                    tiny_skia::Transform::identity(),
                );
            }
        }
    }
    pixmap.draw_pixmap(
        0,
        0,
        src_pixmap,
        &tiny_skia::PixmapPaint::default(),
        transform,
        mask.as_ref(),
    );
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
    rotate: bool,
) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let pixels = pixmap.pixels_mut();
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let src = ((y as u32 * w + x as u32) * 4) as usize;
            let Some(px) = rgba.get(src..src + 4) else {
                continue;
            };
            let a = px[3] as u32;
            if a == 0 {
                continue;
            }
            let (dx, dy) = if rotate {
                (h as i32 - 1 - y, x)
            } else {
                (x, y)
            };
            let (px_x, px_y) = (ox + dx, oy + dy);
            if px_x < 0 || px_y < 0 || px_x >= pw || px_y >= ph {
                continue;
            }
            let idx = (px_y * pw + px_x) as usize;
            let p = pixels[idx];
            let inv = 255 - a;
            let r = ((p.red() as u32 * inv + px[0] as u32 * a) / 255) as u8;
            let g = ((p.green() as u32 * inv + px[1] as u32 * a) / 255) as u8;
            let b = ((p.blue() as u32 * inv + px[2] as u32 * a) / 255) as u8;
            let out_a = (a + p.alpha() as u32 * inv / 255) as u8;
            pixels[idx] = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, out_a)
                .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
    }
}

// ---------- Effects: shadow / filter / clip / transform / blend ----------
//
// Items carrying effects are rasterised into a cropped
// offscreen layer, processed there, and composited onto the
// page. This keeps the base painters simple and gives every
// effect the same semantics for glyphs, rects and images.

use hayate_kumihan::display::{ClipPath, FilterFn, Shadow, Transform};

fn item_box(item: &DisplayItem) -> (f32, f32, f32, f32) {
    match item {
        DisplayItem::Glyph(g) => (
            g.x,
            g.y,
            g.cell_w.max(g.font_size),
            g.cell_h.max(g.font_size),
        ),
        DisplayItem::Rect(r) => (r.x, r.y, r.w, r.h),
        DisplayItem::Image(img) => (img.x, img.y, img.w, img.h),
        // An item kind this renderer does not know has no box to draw.
        _ => (0.0, 0.0, 0.0, 0.0),
    }
}

type ItemEffects = (
    Vec<Shadow>,
    Option<Transform>,
    Option<ClipPath>,
    Vec<FilterFn>,
    Option<String>,
    Option<hayate_kumihan::display::Gradient>,
    Option<std::sync::Arc<hayate_kumihan::display::DecodedImage>>,
);

fn item_effects(item: &DisplayItem) -> ItemEffects {
    match item {
        DisplayItem::Glyph(g) => (
            g.text_shadow().to_vec(),
            g.transform(),
            g.clip().cloned(),
            g.filter().to_vec(),
            None,
            g.mask().cloned(),
            g.mask_image().and_then(|m| m.decode().ok()),
        ),
        DisplayItem::Rect(r) => (
            r.shadow().to_vec(),
            r.transform(),
            r.clip().cloned(),
            r.filter().to_vec(),
            r.blend_mode().map(str::to_owned),
            r.mask().cloned(),
            r.mask_image().and_then(|m| m.decode().ok()),
        ),
        DisplayItem::Image(img) => (
            img.shadow().to_vec(),
            img.transform(),
            img.clip().cloned(),
            img.filter().to_vec(),
            img.blend_mode().map(str::to_owned),
            img.mask().cloned(),
            img.mask_image().and_then(|m| m.decode().ok()),
        ),
        _ => (Vec::new(), None, None, Vec::new(), None, None, None),
    }
}

fn shift_item(item: &DisplayItem, dx: f32, dy: f32) -> DisplayItem {
    let mut item = item.clone();
    match &mut item {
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
        _ => {}
    }
    item
}

fn layer_pixels(pixmap: &tiny_skia::Pixmap) -> Vec<[u8; 4]> {
    pixmap
        .pixels()
        .iter()
        .map(|p| {
            let a = p.alpha();
            if a == 0 {
                [0, 0, 0, 0]
            } else {
                // Un-premultiply.
                let f = |c: u8| ((u32::from(c) * 255) / u32::from(a)).min(255) as u8;
                [f(p.red()), f(p.green()), f(p.blue()), a]
            }
        })
        .collect()
}

/// Blur `pixels` (straight RGBA, `w` × `h`) with two box passes in each
/// direction, which approximates a Gaussian well enough for shadows and
/// `filter: blur()`.
///
/// The cost is `w × h`, whatever the radius: every window is the previous one
/// with one pixel added and one taken away, and the sums are integers, so the
/// result is the same as adding up each window afresh. A radius of `max(w, h)`
/// or more already averages whole lines, so it is not read any larger.
fn box_blur(pixels: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 || pixels.len() < w * h {
        return;
    }
    let mut src = vec![[0u8; 4]; w.max(h)];
    let mut out = vec![[0u8; 4]; w.max(h)];
    // Two separable passes.
    for _ in 0..2 {
        for row in pixels.chunks_exact_mut(w).take(h) {
            src[..w].copy_from_slice(row);
            blur_line(&src[..w], &mut out[..w], radius);
            row.copy_from_slice(&out[..w]);
        }
        for x in 0..w {
            for y in 0..h {
                src[y] = pixels[y * w + x];
            }
            blur_line(&src[..h], &mut out[..h], radius);
            for y in 0..h {
                pixels[y * w + x] = out[y];
            }
        }
    }
}

/// One box pass over one line: `out[i]` is the average of `src` over
/// `i - radius ..= i + radius` (cut at the ends of the line). Colour is
/// averaged premultiplied by alpha, so transparent pixels do not bleed colour.
fn blur_line(src: &[[u8; 4]], out: &mut [[u8; 4]], radius: usize) {
    let len = src.len();
    let radius = radius.min(len);
    let term = |p: [u8; 4]| -> [u32; 4] {
        let a = u32::from(p[3]);
        [
            u32::from(p[0]) * a / 255,
            u32::from(p[1]) * a / 255,
            u32::from(p[2]) * a / 255,
            a,
        ]
    };
    let mut sum = [0u32; 4];
    // The window of pixel 0 is `0 ..= radius`.
    for p in src.iter().take(radius + 1) {
        let t = term(*p);
        for c in 0..4 {
            sum[c] += t[c];
        }
    }
    for i in 0..len {
        if i > 0 {
            if i + radius < len {
                let t = term(src[i + radius]);
                for c in 0..4 {
                    sum[c] += t[c];
                }
            }
            if i > radius {
                let t = term(src[i - radius - 1]);
                for c in 0..4 {
                    sum[c] -= t[c];
                }
            }
        }
        let count = (i + radius).min(len - 1) - i.saturating_sub(radius) + 1;
        let count = count as u32;
        let a = sum[3] / count;
        let mut px = [0u8; 4];
        for c in 0..3 {
            px[c] = ((sum[c] / count) * 255)
                .checked_div(a)
                .map_or(0, |v| v.min(255) as u8);
        }
        px[3] = a as u8;
        out[i] = px;
    }
}

fn blend_channel(mode: &str, dst: f32, src: f32) -> f32 {
    match mode {
        "multiply" => dst * src,
        "screen" => 1.0 - (1.0 - dst) * (1.0 - src),
        "overlay" => {
            if dst < 0.5 {
                2.0 * dst * src
            } else {
                1.0 - 2.0 * (1.0 - dst) * (1.0 - src)
            }
        }
        "darken" => dst.min(src),
        "lighten" => dst.max(src),
        "color-dodge" => {
            if src >= 1.0 {
                1.0
            } else {
                (dst / (1.0 - src)).min(1.0)
            }
        }
        "color-burn" => {
            if src <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - dst) / src).min(1.0)
            }
        }
        "hard-light" => {
            if src < 0.5 {
                2.0 * dst * src
            } else {
                1.0 - 2.0 * (1.0 - dst) * (1.0 - src)
            }
        }
        "soft-light" => (1.0 - 2.0 * src) * dst * dst + 2.0 * src * dst,
        "difference" => (dst - src).abs(),
        "exclusion" => dst + src - 2.0 * dst * src,
        _ => src,
    }
}

impl Renderer {
    fn draw_item(
        &mut self,
        fonts: &Fonts,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        item: &DisplayItem,
    ) {
        let (shadows, transform, clip, filters, blend, mask_gradient, mask_image) =
            item_effects(item);
        let has_effects = !shadows.is_empty()
            || transform.is_some()
            || clip.is_some()
            || !filters.is_empty()
            || blend.is_some()
            || mask_gradient.is_some()
            || mask_image.is_some()
            || matches!(item, DisplayItem::Image(img) if img.radius > 0.5);
        if let DisplayItem::Rect(r) = item {
            if !r.backdrop_filter().is_empty() {
                apply_backdrop_filter(pixmap, r, &mut self.effect_pixels, self.effect_limit);
            }
        }
        if !has_effects {
            self.draw_item_base(fonts, pixmap, item);
            return;
        }
        let (bx, by, bw, bh) = item_box(item);
        // Shadows (under the item; inset shadows over it): the `box-shadow`s,
        // then the `drop-shadow()` filters, at most `MAX_SHADOWS_PER_ITEM`.
        let mut all_shadows: Vec<Shadow> = shadows.clone();
        for filter in &filters {
            if let FilterFn::DropShadow(s) = filter {
                all_shadows.push(*s);
            }
        }
        all_shadows.truncate(MAX_SHADOWS_PER_ITEM);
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
        let margin = margin.min(512.0);
        let ox = bx - margin;
        let oy = by - margin;
        let lw = ((bw + margin * 2.0).ceil() as u32).clamp(1, 8192);
        let lh = ((bh + margin * 2.0).ceil() as u32).clamp(1, 8192);
        // Effect layers (shadow, filter, blend) are capped at 16 Mpx;
        // an item that needs more is drawn without the effect.
        // The page as a whole is capped too: see `MAX_PAGE_EFFECT_PIXELS`.
        let blur_filters = filters
            .iter()
            .filter(|f| matches!(f, FilterFn::Blur(_)))
            .count() as u64;
        let layer_area = u64::from(lw) * u64::from(lh);
        let cost = layer_area * (1 + all_shadows.len() as u64 + blur_filters);
        let layer = if layer_area > MAX_LAYER_PIXELS
            || self.effect_pixels.saturating_add(cost) > self.effect_limit
        {
            None
        } else {
            self.effect_pixels += cost;
            tiny_skia::Pixmap::new(lw, lh)
        };
        let Some(mut layer) = layer else {
            self.draw_item_base(fonts, pixmap, item);
            return;
        };
        let shifted = shift_item(item, -ox, -oy);
        self.draw_item_base(fonts, &mut layer.as_mut(), &shifted);
        let (lw_us, lh_us) = (lw as usize, lh as usize);
        let mut pixels = layer_pixels(&layer);
        // Image border-radius clip.
        if let DisplayItem::Image(img) = item {
            if img.radius > 0.5 {
                let r = img.radius.min(bw / 2.0).min(bh / 2.0);
                for y in 0..lh_us {
                    for x in 0..lw_us {
                        let px = x as f32 + ox;
                        let py = y as f32 + oy;
                        let cx = px.clamp(bx + r, bx + bw - r);
                        let cy = py.clamp(by + r, by + bh - r);
                        if (px - cx).powi(2) + (py - cy).powi(2) > r * r
                            || px < bx
                            || px > bx + bw
                            || py < by
                            || py > by + bh
                        {
                            pixels[y * lw_us + x][3] = 0;
                        }
                    }
                }
            }
        }
        let mut shadow_layer = vec![[0u8; 4]; lw_us * lh_us];
        for shadow in all_shadows.iter().rev() {
            let mut silhouette = vec![[0u8; 4]; lw_us * lh_us];
            for y in 0..lh_us {
                for x in 0..lw_us {
                    let sx = x as i32 - shadow.dx.round() as i32;
                    let sy = y as i32 - shadow.dy.round() as i32;
                    if sx >= 0 && sy >= 0 && (sx as usize) < lw_us && (sy as usize) < lh_us {
                        let a = pixels[sy as usize * lw_us + sx as usize][3];
                        if a > 0 {
                            silhouette[y * lw_us + x] = [
                                shadow.color.r,
                                shadow.color.g,
                                shadow.color.b,
                                (u32::from(a) * u32::from(shadow.color.a) / 255) as u8,
                            ];
                        }
                    }
                }
            }
            if shadow.spread > 0.5 {
                // Spread dilates the silhouette (box blur of the
                // alpha, thresholded back up).
                let mut spread_layer = silhouette.clone();
                box_blur(
                    &mut spread_layer,
                    lw_us,
                    lh_us,
                    shadow.spread.round() as usize,
                );
                for (dst, src) in silhouette.iter_mut().zip(spread_layer.iter()) {
                    if src[3] > dst[3] {
                        *dst = *src;
                    }
                }
            }
            if shadow.blur > 0.5 {
                box_blur(
                    &mut silhouette,
                    lw_us,
                    lh_us,
                    (shadow.blur / 2.0).round().max(1.0) as usize,
                );
            }
            if shadow.inset {
                // Inset: shadow falls inside the box, strongest
                // at the edges: alpha is the inverse of the
                // (offset, blurred) silhouette inside the box.
                for y in 0..lh_us {
                    for x in 0..lw_us {
                        let px = x as f32 + ox;
                        let py = y as f32 + oy;
                        if px < bx || px > bx + bw || py < by || py > by + bh {
                            continue;
                        }
                        let idx = y * lw_us + x;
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
                    let a = u32::from(src[3]);
                    if a > 0 {
                        let inv = 255 - a;
                        for c in 0..3 {
                            dst[c] =
                                ((u32::from(dst[c]) * inv + u32::from(src[c]) * a) / 255) as u8;
                        }
                        dst[3] = (u32::from(dst[3]) + a * (255 - u32::from(dst[3])) / 255) as u8;
                    }
                }
            }
        }
        // Colour filters + blur on the item itself.
        for filter in &filters {
            match filter {
                FilterFn::Blur(r) => {
                    box_blur(
                        &mut pixels,
                        lw_us,
                        lh_us,
                        (r / 2.0).round().max(1.0) as usize,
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
        // Clip-path.
        if let Some(clip) = &clip {
            for y in 0..lh_us {
                for x in 0..lw_us {
                    if !clip.contains(bx, by, bw, bh, x as f32 + ox, y as f32 + oy) {
                        pixels[y * lw_us + x][3] = 0;
                        shadow_layer[y * lw_us + x][3] = 0;
                    }
                }
            }
        }
        // Mask gradient: alpha scaled by mask luminance/alpha.
        if let Some(mask) = &mask_gradient {
            for y in 0..lh_us {
                for x in 0..lw_us {
                    let fx = (x as f32 + ox - bx) / bw.max(1.0);
                    let fy = (y as f32 + oy - by) / bh.max(1.0);
                    let m = mask.sample(fx, fy);
                    let lum =
                        (u32::from(m.r) * 299 + u32::from(m.g) * 587 + u32::from(m.b) * 114) / 1000;
                    let factor = lum * u32::from(m.a) / 255;
                    let idx = y * lw_us + x;
                    pixels[idx][3] = (u32::from(pixels[idx][3]) * factor / 255) as u8;
                    shadow_layer[idx][3] = (u32::from(shadow_layer[idx][3]) * factor / 255) as u8;
                }
            }
        }
        // Mask image: stretched over the item box, alpha
        // scaled by luminance x alpha (mask-mode: match-source
        // approximated as luminance for raster images).
        if let Some(mask) = &mask_image {
            if mask.width > 0 && mask.height > 0 {
                for y in 0..lh_us {
                    for x in 0..lw_us {
                        let fx = ((x as f32 + ox - bx) / bw.max(1.0)).clamp(0.0, 0.999);
                        let fy = ((y as f32 + oy - by) / bh.max(1.0)).clamp(0.0, 0.999);
                        let mx = (fx * mask.width as f32) as usize;
                        let my = (fy * mask.height as f32) as usize;
                        let i = (my * mask.width as usize + mx) * 4;
                        if i + 3 < mask.rgba.len() {
                            let lum = (u32::from(mask.rgba[i]) * 299
                                + u32::from(mask.rgba[i + 1]) * 587
                                + u32::from(mask.rgba[i + 2]) * 114)
                                / 1000;
                            let factor = lum * u32::from(mask.rgba[i + 3]) / 255;
                            let idx = y * lw_us + x;
                            pixels[idx][3] = (u32::from(pixels[idx][3]) * factor / 255) as u8;
                            shadow_layer[idx][3] =
                                (u32::from(shadow_layer[idx][3]) * factor / 255) as u8;
                        }
                    }
                }
            }
        }
        // Composite shadow under item.
        for (dst, src) in shadow_layer.iter_mut().zip(pixels.iter()) {
            let a = u32::from(src[3]);
            if a > 0 {
                let inv = 255 - a;
                for c in 0..3 {
                    dst[c] = ((u32::from(dst[c]) * inv + u32::from(src[c]) * a) / 255) as u8;
                }
                dst[3] = (u32::from(dst[3]) + a * (255 - u32::from(dst[3])) / 255) as u8;
            }
        }
        let composed = shadow_layer;
        // Transform: matrix is local to the item box; conjugate
        // into page space. Sample inverse per destination pixel.
        let page_matrix = transform.map(|m| {
            Transform::translate(bx, by)
                .then(m)
                .then(Transform::translate(-bx, -by))
        });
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
        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        // Destination bounds: layer box, transformed corners.
        let (mut dx0, mut dy0, mut dx1, mut dy1) = (ox, oy, ox + lw as f32, oy + lh as f32);
        if let Some(m) = page_matrix {
            let corners = [
                m.apply(ox, oy),
                m.apply(ox + lw as f32, oy),
                m.apply(ox, oy + lh as f32),
                m.apply(ox + lw as f32, oy + lh as f32),
            ];
            dx0 = corners.iter().map(|c| c.0).fold(f32::MAX, f32::min);
            dy0 = corners.iter().map(|c| c.1).fold(f32::MAX, f32::min);
            dx1 = corners.iter().map(|c| c.0).fold(f32::MIN, f32::max);
            dy1 = corners.iter().map(|c| c.1).fold(f32::MIN, f32::max);
        }
        let x_start = (dx0.floor() as i32).max(0);
        let y_start = (dy0.floor() as i32).max(0);
        let x_end = (dx1.ceil() as i32).min(pw);
        let y_end = (dy1.ceil() as i32).min(ph);
        let dest = pixmap.pixels_mut();
        for py in y_start..y_end {
            for px in x_start..x_end {
                let (sx, sy) = match inverse {
                    Some(inv) => inv.apply(px as f32 + 0.5, py as f32 + 0.5),
                    None => (px as f32 + 0.5, py as f32 + 0.5),
                };
                let lx = (sx - ox).floor() as i32;
                let ly = (sy - oy).floor() as i32;
                if lx < 0 || ly < 0 || lx as usize >= lw_us || ly as usize >= lh_us {
                    continue;
                }
                let src = composed[ly as usize * lw_us + lx as usize];
                let a = u32::from(src[3]);
                if a == 0 {
                    continue;
                }
                let idx = (py * pw + px) as usize;
                let dst = dest[idx];
                let mut out = [0u8; 4];
                for c in 0..3 {
                    let dst_c = [dst.red(), dst.green(), dst.blue()][c];
                    let blended = match &blend {
                        Some(mode) => (blend_channel(
                            mode,
                            f32::from(dst_c) / 255.0,
                            f32::from(src[c]) / 255.0,
                        ) * 255.0)
                            .round()
                            .clamp(0.0, 255.0) as u8,
                        None => src[c],
                    };
                    out[c] = ((u32::from(dst_c) * (255 - a) + u32::from(blended) * a) / 255) as u8;
                }
                out[3] = 255;
                dest[idx] = tiny_skia::PremultipliedColorU8::from_rgba(out[0], out[1], out[2], 255)
                    .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
            }
        }
    }

    fn draw_item_base(
        &mut self,
        fonts: &Fonts,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        item: &DisplayItem,
    ) {
        match item {
            DisplayItem::Glyph(g) => self.draw_glyph(fonts, pixmap, g),
            DisplayItem::Rect(r) => draw_rect(pixmap, r),
            DisplayItem::Image(img) => draw_image(pixmap, img),
            _ => {}
        }
    }
}

fn draw_rect(pixmap: &mut tiny_skia::PixmapMut<'_>, r: &hayate_kumihan::RectPlacement) {
    if r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    if let Some(gradient) = r.gradient() {
        // Per-pixel gradient sampling (boxes are page-bounded).
        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        let radii = effective_radii(r);
        let pixels = pixmap.pixels_mut();
        let x0 = r.x.floor() as i32;
        let y0 = r.y.floor() as i32;
        let x1 = (r.x + r.w).ceil() as i32;
        let y1 = (r.y + r.h).ceil() as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                if px < 0 || py < 0 || px >= pw || py >= ph {
                    continue;
                }
                if !inside_rounded(r.x, r.y, r.w, r.h, radii, px as f32 + 0.5, py as f32 + 0.5) {
                    continue;
                }
                let fx = (px as f32 + 0.5 - r.x) / r.w;
                let fy = (py as f32 + 0.5 - r.y) / r.h;
                let color = gradient.sample(fx, fy);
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
    paint.set_color_rgba8(r.color.r, r.color.g, r.color.b, r.color.a);
    paint.anti_alias = true;
    let radii = effective_radii(r);
    if radii.iter().any(|rad| *rad > 0.5) {
        let path = rounded_rect_path(r.x, r.y, r.w, r.h, radii);
        if let Some(path) = path {
            pixmap.fill_path(
                &path,
                &paint,
                tiny_skia::FillRule::Winding,
                tiny_skia::Transform::identity(),
                None,
            );
        }
    } else if let Some(rect) = tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h) {
        pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
    }
}

fn effective_radii(r: &hayate_kumihan::RectPlacement) -> [f32; 4] {
    if r.radii.iter().any(|rad| *rad > 0.0) {
        r.radii
    } else {
        [r.radius; 4]
    }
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

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radii: [f32; 4]) -> Option<tiny_skia::Path> {
    let max_r = (w / 2.0).min(h / 2.0);
    let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, max_r));
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x + tl, y);
    pb.line_to(x + w - tr, y);
    pb.quad_to(x + w, y, x + w, y + tr);
    pb.line_to(x + w, y + h - br);
    pb.quad_to(x + w, y + h, x + w - br, y + h);
    pb.line_to(x + bl, y + h);
    pb.quad_to(x, y + h, x, y + h - bl);
    pb.line_to(x, y + tl);
    pb.quad_to(x, y, x + tl, y);
    pb.close();
    pb.finish()
}

fn apply_backdrop_filter(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    r: &hayate_kumihan::RectPlacement,
    effect_pixels: &mut u64,
    effect_limit: u64,
) {
    let pw = pixmap.width() as usize;
    let ph = pixmap.height() as usize;
    let x0 = (r.x.floor() as i32).max(0) as usize;
    let y0 = (r.y.floor() as i32).max(0) as usize;
    let x1 = ((r.x + r.w).ceil() as i32).clamp(0, pw as i32) as usize;
    let y1 = ((r.y + r.h).ceil() as i32).clamp(0, ph as i32) as usize;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    // The page's effect budget: a backdrop filter past it is not applied.
    let cost = (w as u64) * (h as u64) * (r.backdrop_filter().len() as u64).max(1);
    if effect_pixels.saturating_add(cost) > effect_limit {
        return;
    }
    *effect_pixels += cost;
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
    for filter in r.backdrop_filter() {
        match filter {
            FilterFn::Blur(radius) => {
                box_blur(&mut region, w, h, (radius / 2.0).round().max(1.0) as usize);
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
}

#[cfg(test)]
mod tests {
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
            box_blur(&mut got, w, h, radius);
            assert_eq!(got, expected, "{w}x{h} radius {radius}");
        }
    }

    #[test]
    fn a_huge_radius_costs_no_more_than_a_small_one() {
        // 2000 × 2000 with a radius of 1000: 4 Mpx × 1000 steps if every window were added up again
        let (w, h) = (2000usize, 2000usize);
        let mut image = vec![[0u8, 0, 0, 255]; w * h];
        image[w * h / 2] = [255, 255, 255, 255];
        let start = std::time::Instant::now();
        box_blur(&mut image, w, h, 1000);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(20),
            "{:?}",
            start.elapsed()
        );
        // the picture is opaque, and stays so
        assert!(image.iter().all(|p| p[3] == 255));
    }

    /// 縦書きの本の 1 章を、テスト用のフォントだけで組む。
    fn vertical_page(body: &str) -> (hayate_kumihan::Engine, Page) {
        use hayate_kumihan::{Book, Chapter, Engine, LayoutSettings};
        let mut engine = Engine::builder().max_layout_threads(1).build();
        let family = engine
            .load_user_font_bytes(include_bytes!(
                "../../kumihan/tests/fonts/HayateTestSerif.ttf"
            ))
            .expect("test font")
            .families
            .remove(0);
        let mut chapter = Chapter::default();
        chapter.href = "OEBPS/chap1.xhtml".to_string();
        chapter.xhtml = format!("<html><body><p>{body}</p></body></html>");
        chapter.linear = true;
        let mut book = Book::default();
        book.chapters = vec![chapter];
        book.vertical = true;
        let mut settings = LayoutSettings::default();
        settings.page_width = 400.0;
        settings.page_height = 600.0;
        settings.margin = 40.0;
        settings.font_size = 40.0;
        settings.font_family = family;
        let page = engine.layout(&book, &settings).expect("layout").remove(0);
        (engine, page)
    }

    /// 影のある四角を 1 つだけ組んだページ。`shadow_css` が `box-shadow` の値。
    fn page_with_shadows(shadow_css: &str) -> (hayate_kumihan::Engine, Page) {
        vertical_page(&format!(
            "あ</p><div style=\"width:240px;height:240px;background:#ccc;box-shadow:{shadow_css}\">い</div><p>う"
        ))
    }

    fn effect_rect(page: &Page) -> DisplayItem {
        page.items
            .iter()
            .find(|i| matches!(i, DisplayItem::Rect(r) if !r.shadow().is_empty()))
            .expect("a rectangle with a shadow")
            .clone()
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
            let (engine, page) = page_with_shadows(css);
            let pixmap = Renderer::new().render(&page, engine.fonts()).unwrap();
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
        let (engine, mut page) = page_with_shadows("6px 6px 4px 0 rgba(0,0,0,0.5)");
        let item = effect_rect(&page);
        let mut renderer = Renderer::new();
        renderer.render(&page, engine.fonts()).unwrap();
        let once = renderer.effect_pixels;
        assert!(once > 0, "an item with a shadow spends nothing");
        assert!(once * 100 < MAX_PAGE_EFFECT_PIXELS, "{once}");
        // a budget of 5 items, and 20 items to draw
        let mut renderer = Renderer::new();
        renderer.effect_limit = once * 5 + once / 2;
        page.items = vec![item; 20];
        renderer.render(&page, engine.fonts()).unwrap();
        assert_eq!(renderer.effect_pixels, once * 5);
        // the budget is the page's: the next page starts again from zero
        renderer.render(&page, engine.fonts()).unwrap();
        assert_eq!(renderer.effect_pixels, once * 5);
        // the limit itself is 64 Mpx
        assert_eq!(Renderer::new().effect_limit, 64 * 1024 * 1024);
    }

    #[test]
    fn a_backdrop_filter_spends_from_the_same_budget() {
        let (engine, page) = vertical_page(
            "あ</p><div style=\"width:240px;height:240px;background:rgba(255,255,255,0.5);backdrop-filter:blur(8px)\">い</div><p>う",
        );
        assert!(page
            .items
            .iter()
            .any(|i| matches!(i, DisplayItem::Rect(r) if !r.backdrop_filter().is_empty())));
        let mut renderer = Renderer::new();
        renderer.render(&page, engine.fonts()).unwrap();
        assert!(
            renderer.effect_pixels >= 10_000,
            "{}",
            renderer.effect_pixels
        );
        let mut renderer = Renderer::new();
        renderer.effect_limit = 1000;
        renderer.render(&page, engine.fonts()).unwrap();
        assert_eq!(renderer.effect_pixels, 0);
    }

    /// 1 つの字だけを描いたときの、墨のある列の範囲（x の最小と最大。墨がなければ `None`）。
    fn ink_columns(
        engine: &mut hayate_kumihan::Engine,
        page: &Page,
        item: &DisplayItem,
    ) -> Option<(u32, u32)> {
        let mut alone = page.clone();
        alone.items = vec![item.clone()];
        let pixmap = Renderer::new()
            .render(&alone, engine.fonts())
            .expect("render");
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

    #[test]
    fn sideways_latin_letters_share_one_baseline() {
        let (mut engine, page) = vertical_page("Hayate Kumihan");
        let glyphs: Vec<&GlyphPlacement> = page
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if g.rotate_cw => Some(g),
                _ => None,
            })
            .collect();
        assert_eq!(
            glyphs.iter().map(|g| g.ch).collect::<String>(),
            "HayateKumihan"
        );
        // 倒した字の左の端が基線の側。基線に平らに乗る字（H K i m h n u）は、
        // 字の画像の大きさにかかわらず同じ列から墨が始まる。
        let mut flat = Vec::new();
        for g in &glyphs {
            if "HKimhnu".contains(g.ch) {
                let item = DisplayItem::Glyph((*g).clone());
                let (left, _) = ink_columns(&mut engine, &page, &item).expect("ink");
                flat.push((g.ch, left));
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
            if "ate".contains(g.ch) {
                let item = DisplayItem::Glyph((*g).clone());
                let (left, _) = ink_columns(&mut engine, &page, &item).expect("ink");
                assert!(
                    (left as i32 - base).abs() <= 2,
                    "{} の基線側の端 x={left} が基線 x={base} から離れている",
                    g.ch
                );
            }
        }
        // 基線は枠の中の 0.88em の位置（font_size 40 で枠の左端から 4.8px）にある。
        let g = glyphs[0];
        let expected = g.x + (g.cell_w + g.font_size) / 2.0 - g.font_size * 0.88;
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
        let fonts = hayate_kumihan::Engine::new().fonts().clone();
        let page = Page::new(16384.0, 16384.0);
        let error = renderer.render(&page, &fonts).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn a_small_page_renders_on_its_background() {
        let mut renderer = Renderer::new();
        let fonts = hayate_kumihan::Engine::new().fonts().clone();
        let page = Page::new(8.0, 4.0);
        let pixmap = renderer.render(&page, &fonts).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (8, 4));
    }

    #[test]
    fn render_into_draws_the_same_pixels_as_render() {
        use hayate_kumihan::{formats::parse_markdown_book, Engine, LayoutSettings};
        let mut engine = Engine::new();
        let book = parse_markdown_book("# 見出し\n\n本文のページです。", "t").unwrap();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let page = &pages[0];
        let fonts = engine.fonts();
        let mut renderer = Renderer::new();
        let expected = renderer.render(page, fonts).unwrap();
        // A reused buffer that holds an older page is overdrawn fully.
        let mut buffer = tiny_skia::Pixmap::new(expected.width(), expected.height()).unwrap();
        buffer.fill(tiny_skia::Color::BLACK);
        renderer
            .render_into(page, fonts, &mut buffer.as_mut())
            .unwrap();
        assert_eq!(buffer.data(), expected.data());
    }
}
