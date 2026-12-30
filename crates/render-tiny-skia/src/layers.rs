//! Layers: the items between `PushLayer` and `PopLayer` are drawn on a pixmap
//! of their own, which then takes the effects of the group as a whole.
//!
//! Whether a layer is made is decided from its size on the whole page, so that
//! a window drops the same effects as the whole page.

use super::{
    blur_reach, box_blur, filter_blur_radius, layer_pixels, mask_share, over_straight,
    polygon_coverage, premultiplied_mask_share, put_over, rounded_coverage, sample, scale_effects,
    stopped, Area, FaceReach, Piece, Renderer, Step, MAX_LAYER_PIXELS,
};
use hayate_kumihan::{
    ClipPath, DisplayEffects, ErrorKind, FilterFn, Fonts, Layer, Point, Rect, Transform,
};
use std::iter::Peekable;

/// No page gets more layers than this.
const MAX_LAYERS_PER_PAGE: u32 = 1024;
/// How deep layers can be inside one another; deeper ones are not made.
const MAX_LIVE_LAYERS: u32 = 4;
/// The most pixels the layers that are alive at once may have.
const MAX_LIVE_PIXELS: u64 = 32 * 1024 * 1024;
/// Effects on the finished layer are applied this many rows at a time between
/// looks at the cancel token.
const BAND: usize = 64;

/// What layers around the items being drawn ask of them.
#[derive(Clone, Copy)]
pub(super) struct Around {
    /// The size of the whole page in device pixels.
    page: (u32, u32),
    /// Layers made so far on this page.
    made: u32,
    /// Layers alive around the items.
    depth: u32,
    /// Pixels of the layers alive around the items.
    live: u64,
    /// Pixels outside this rectangle of the page are not to be changed
    /// (a clip that is drawn without a layer).
    pub(super) clip: Option<Area>,
    /// What is drawn is put on with this share of its alpha (a layer that
    /// could not be made).
    pub(super) alpha: f32,
}

impl Around {
    pub(super) fn new(page: (u32, u32)) -> Self {
        Self {
            page,
            made: 0,
            depth: 0,
            live: 0,
            clip: None,
            alpha: 1.0,
        }
    }

    pub(super) fn page_size(&self) -> (u32, u32) {
        self.page
    }

    pub(super) fn restricts(&self) -> bool {
        self.clip.is_some() || self.alpha < 1.0
    }
}

/// The rectangle of page units in device pixels, cut to the page.
fn device(rect: Rect, scale: f32, page: (u32, u32)) -> Area {
    Area::around(
        rect.x * scale,
        rect.y * scale,
        (rect.x + rect.width) * scale,
        (rect.y + rect.height) * scale,
    )
    .intersection(Area::sized(0, 0, page.0, page.1))
}

/// The pixels whose corner the clip takes in, for the clips that are just a
/// rectangle with square corners.
fn square_clip(layer: &Layer<'_>, scale: f32) -> Option<(f32, f32, f32, f32)> {
    if layer.transform().is_some() {
        return None;
    }
    let frame = layer.frame();
    let (x0, y0, x1, y1) = match layer.effects().clip.as_ref()? {
        ClipPath::PageRect { x, y, w, h } => (*x, *y, x + w, y + h),
        ClipPath::Inset {
            top,
            right,
            bottom,
            left,
            radius,
        } if *radius <= 0.0 => (
            frame.x + left.resolve(frame.width),
            frame.y + top.resolve(frame.height),
            frame.x + frame.width - right.resolve(frame.width),
            frame.y + frame.height - bottom.resolve(frame.height),
        ),
        _ => return None,
    };
    Some((x0 * scale, y0 * scale, x1 * scale, y1 * scale))
}

/// The pixels of [`square_clip`]: those with `x0 <= x <= x1`, as
/// [`ClipPath::contains`] takes them.
fn square_area((x0, y0, x1, y1): (f32, f32, f32, f32)) -> Area {
    Area {
        x0: x0.ceil() as i64,
        y0: y0.ceil() as i64,
        x1: (x1.floor() as i64).saturating_add(1),
        y1: (y1.floor() as i64).saturating_add(1),
    }
}

/// The pixels inside the rectangle around the clip of `layer`, and around its
/// frame when it has a mask: what a layer that could not be made is still cut
/// to, so that what it hides stays hidden past these edges. `None` when
/// nothing cuts it.
fn outer_bounds(layer: &Layer<'_>, scale: f32, page: (u32, u32)) -> Option<Area> {
    let effects = layer.effects();
    let frame = layer.frame();
    let (x, y, w, h) = (frame.x, frame.y, frame.width, frame.height);
    let edges = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    };
    let around = |cx: f32, cy: f32, rx: f32, ry: f32| {
        edges(x + cx - rx, y + cy - ry, x + cx + rx, y + cy + ry)
    };
    let clip = effects.clip.as_ref().and_then(|clip| match clip {
        ClipPath::Inset {
            top,
            right,
            bottom,
            left,
            ..
        } => Some(edges(
            x + left.resolve(w),
            y + top.resolve(h),
            x + w - right.resolve(w),
            y + h - bottom.resolve(h),
        )),
        ClipPath::Circle { radius, cx, cy } => {
            let r = radius
                .resolve((w * w + h * h).sqrt() / std::f32::consts::SQRT_2)
                .abs();
            Some(around(cx.resolve(w), cy.resolve(h), r, r))
        }
        ClipPath::Ellipse { rx, ry, cx, cy } => Some(around(
            cx.resolve(w),
            cy.resolve(h),
            rx.resolve(w).max(0.01),
            ry.resolve(h).max(0.01),
        )),
        // Fewer than three points cut nothing.
        ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points) if points.len() >= 3 => {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for (px, py) in points {
                let (px, py) = (x + px.resolve(w), y + py.resolve(h));
                (x0, y0, x1, y1) = (x0.min(px), y0.min(py), x1.max(px), y1.max(py));
            }
            Some(edges(x0, y0, x1, y1))
        }
        ClipPath::PageRect { x, y, w, h } => Some(Rect::new(*x, *y, *w, *h)),
        _ => None,
    });
    let masked = effects.mask.is_some() || effects.mask_image.is_some();
    [clip, masked.then_some(frame)]
        .into_iter()
        .flatten()
        .map(|rect| {
            let rect = match layer.transform() {
                Some(m) => {
                    let corners = [
                        m.apply((rect.x, rect.y)),
                        m.apply((rect.x + rect.width, rect.y)),
                        m.apply((rect.x, rect.y + rect.height)),
                        m.apply((rect.x + rect.width, rect.y + rect.height)),
                    ];
                    let x0 = corners.iter().map(|c| c.x).fold(f32::MAX, f32::min);
                    let y0 = corners.iter().map(|c| c.y).fold(f32::MAX, f32::min);
                    let x1 = corners.iter().map(|c| c.x).fold(f32::MIN, f32::max);
                    let y1 = corners.iter().map(|c| c.y).fold(f32::MIN, f32::max);
                    edges(x0, y0, x1, y1)
                }
                None => rect,
            };
            device(rect, scale, page)
        })
        .reduce(|a, b| a.intersection(b))
}

/// Where a layer with effects is made: its size on the page, what the effects
/// read around a pixel, and what it costs of the effect budget.
struct Plan {
    area: Area,
    reach: (i64, i64),
    cost: u64,
}

fn plan(layer: &Layer<'_>, scale: f32, page: (u32, u32)) -> Plan {
    let area = device(layer.bounds(), scale, page);
    let (mut reach_x, mut reach_y, mut passes) = (0i64, 0i64, 1u64);
    for filter in &layer.effects().filter {
        match filter {
            FilterFn::Blur(radius) => {
                let reach = blur_reach(filter_blur_radius(radius * scale));
                reach_x = reach_x.saturating_add(reach);
                reach_y = reach_y.saturating_add(reach);
                passes += 1;
            }
            FilterFn::DropShadow(shadow) => {
                let blur = if shadow.blur * scale > 0.5 {
                    blur_reach((shadow.blur * scale / 2.0).round().max(1.0) as usize)
                } else {
                    0
                };
                reach_x = reach_x.saturating_add((shadow.dx * scale).abs().ceil() as i64 + blur);
                reach_y = reach_y.saturating_add((shadow.dy * scale).abs().ceil() as i64 + blur);
                passes += 1;
            }
            _ => {}
        }
    }
    let cost = area.pixels().saturating_mul(passes);
    Plan {
        area,
        reach: (reach_x, reach_y),
        cost,
    }
}

impl Renderer {
    /// Draw the items of `layer`, which has just been taken from `pieces`, up
    /// to and including its end.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_layer<'a>(
        &mut self,
        fonts: Option<&Fonts>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        layer: Layer<'a>,
        pieces: &mut Peekable<impl Iterator<Item = Step<'a>>>,
        scale: f32,
        origin: (i64, i64),
        drawn: Option<Area>,
        around: &mut Around,
    ) {
        let effects = layer.effects();
        around.made += 1;
        let only_square = effects.filter.is_empty()
            && effects.mask.is_none()
            && effects.mask_image.is_none()
            && effects.blend_mode.is_none()
            && effects.opacity >= 1.0
            && !effects.isolate;
        let square = square_clip(&layer, scale).map(square_area);
        let changes = !effects.filter.is_empty()
            || effects.clip.is_some()
            || effects.mask.is_some()
            || effects.mask_image.is_some()
            || effects.blend_mode.is_some()
            || effects.opacity < 1.0
            || effects.isolate;
        // A clip that is a rectangle needs no layer, and holds even when the
        // page is past its limits.
        if !changes || (only_square && square.is_some()) {
            let outer = around.clip;
            if let Some(square) = square {
                around.clip = Some(outer.map_or(square, |c| c.intersection(square)));
            }
            self.draw_pieces(fonts, pixmap, pieces, scale, origin, drawn, around);
            around.clip = outer;
            return;
        }
        let plan = plan(&layer, scale, around.page);
        // Nothing of the group shows: it draws nothing, but the items in it
        // count toward the limit of the page as in any window.
        let nothing = Some(Area::sized(0, 0, 0, 0));
        let fits = around.made <= MAX_LAYERS_PER_PAGE
            && around.depth < MAX_LIVE_LAYERS
            && plan.area.pixels() <= MAX_LAYER_PIXELS
            && around.live.saturating_add(plan.area.pixels()) <= MAX_LIVE_PIXELS
            && self.effect_pixels.saturating_add(plan.cost) <= self.effect_limit;
        if !fits {
            if !plan.area.is_empty() {
                self.report.effects_dropped += 1;
            }
            let (clip, alpha) = (around.clip, around.alpha);
            around.alpha *= effects.opacity.clamp(0.0, 1.0);
            for filter in &effects.filter {
                if let FilterFn::Opacity(share) = filter {
                    around.alpha *= share.clamp(0.0, 1.0);
                }
            }
            // A rectangle is cut as it is; other shapes and masks are cut to
            // the rectangle around them.
            let bounds = match square {
                Some(square) if effects.mask.is_none() && effects.mask_image.is_none() => {
                    Some(square)
                }
                _ => outer_bounds(&layer, scale, around.page),
            };
            if let Some(bounds) = bounds {
                around.clip = Some(clip.map_or(bounds, |c| c.intersection(bounds)));
            }
            self.draw_pieces(fonts, pixmap, pieces, scale, origin, drawn, around);
            (around.clip, around.alpha) = (clip, alpha);
            return;
        }
        self.effect_pixels += plan.cost;

        // The pixmap starts at the corner of the group on the whole page, so
        // that the same group gives the same pixels in every window. In a
        // window it ends where what the effects read ends, and only that part
        // of it is drawn and worked on.
        let area = plan.area;
        let wanted = drawn.map(|d| Area {
            x0: d.x0 + origin.0,
            y0: d.y0 + origin.1,
            x1: d.x1 + origin.0,
            y1: d.y1 + origin.1,
        });
        let shown = wanted.map_or(area, |w| w.intersection(area));
        let mut size = area;
        if let Some(w) = wanted {
            size.x1 = size.x1.min(w.x1.saturating_add(plan.reach.0));
            size.y1 = size.y1.min(w.y1.saturating_add(plan.reach.1));
        }
        let sheet = (!shown.is_empty())
            .then(|| {
                let width = u32::try_from(size.x1 - size.x0).ok()?;
                let height = u32::try_from(size.y1 - size.y0).ok()?;
                tiny_skia::Pixmap::new(width, height)
            })
            .flatten();
        let Some(mut sheet) = sheet else {
            if !shown.is_empty() {
                self.report.effects_dropped += 1;
            }
            // The layers inside are counted under this one, as on the page.
            let (depth, live) = (around.depth, around.live);
            around.depth += 1;
            around.live = around.live.saturating_add(area.pixels());
            self.draw_pieces(fonts, pixmap, pieces, scale, origin, nothing, around);
            (around.depth, around.live) = (depth, live);
            return;
        };
        // A mask image is laid from the corner of what it is applied to, so it
        // keeps the whole pixmap.
        let cut = effects.mask_image.is_none();
        let mut read = size;
        if let (Some(w), true) = (wanted, cut) {
            read.x0 = read.x0.max(w.x0.saturating_sub(plan.reach.0));
            read.y0 = read.y0.max(w.y0.saturating_sub(plan.reach.1));
        }
        let read = Area {
            x0: read.x0 - size.x0,
            y0: read.y0 - size.y0,
            x1: read.x1 - size.x0,
            y1: read.y1 - size.y0,
        };
        let outer = *around;
        around.depth += 1;
        around.live = around.live.saturating_add(area.pixels());
        around.clip = None;
        around.alpha = 1.0;
        self.draw_pieces(
            fonts,
            &mut sheet.as_mut(),
            pieces,
            scale,
            (size.x0, size.y0),
            wanted.map(|_| read),
            around,
        );
        around.depth = outer.depth;
        around.live = outer.live;
        around.clip = outer.clip;
        around.alpha = outer.alpha;
        if stopped(self.images.cancel.as_ref()) {
            return;
        }
        self.put_layer(
            &sheet,
            read,
            &layer,
            pixmap,
            scale,
            (size.x0 + read.x0, size.y0 + read.y0),
            area,
            origin,
            drawn,
            around,
        );
    }

    /// Apply the effects of `layer` to the part `read` of `sheet`, whose corner
    /// is `at` on the page, and put it on `pixmap`, whose corner is `origin`.
    #[allow(clippy::too_many_arguments)]
    fn put_layer(
        &mut self,
        sheet: &tiny_skia::Pixmap,
        read: Area,
        layer: &Layer<'_>,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        scale: f32,
        at: (i64, i64),
        area: Area,
        origin: (i64, i64),
        drawn: Option<Area>,
        around: &Around,
    ) {
        let effects = layer.effects();
        let (w, h) = ((read.x1 - read.x0) as usize, (read.y1 - read.y0) as usize);
        let mut pixels = layer_pixels(sheet, read);
        for filter in &effects.filter {
            if stopped(self.images.cancel.as_ref()) {
                return;
            }
            match filter {
                FilterFn::Blur(radius) => box_blur(
                    &mut pixels,
                    w,
                    h,
                    filter_blur_radius(radius * scale),
                    self.images.cancel.as_ref(),
                ),
                FilterFn::DropShadow(shadow) => {
                    let (dx, dy) = (
                        (shadow.dx * scale).round() as i64,
                        (shadow.dy * scale).round() as i64,
                    );
                    let mut under = vec![[0u8; 4]; w * h];
                    for y in 0..h {
                        if y % BAND == 0 && stopped(self.images.cancel.as_ref()) {
                            return;
                        }
                        for x in 0..w {
                            let (sx, sy) = (x as i64 - dx, y as i64 - dy);
                            if sx < 0 || sy < 0 || sx >= w as i64 || sy >= h as i64 {
                                continue;
                            }
                            let a = pixels[sy as usize * w + sx as usize][3];
                            if a > 0 {
                                under[y * w + x] = [
                                    shadow.color.r,
                                    shadow.color.g,
                                    shadow.color.b,
                                    (u32::from(a) * u32::from(shadow.color.a) / 255) as u8,
                                ];
                            }
                        }
                    }
                    if shadow.blur * scale > 0.5 {
                        box_blur(
                            &mut under,
                            w,
                            h,
                            (shadow.blur * scale / 2.0).round().max(1.0) as usize,
                            self.images.cancel.as_ref(),
                        );
                    }
                    for (dst, src) in under.iter_mut().zip(pixels.iter()) {
                        over_straight(dst, *src);
                    }
                    pixels = under;
                }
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
        self.cut_layer(&mut pixels, (w, h), layer, scale, at, area);
        if stopped(self.images.cancel.as_ref()) {
            return;
        }

        // Put it on, within what is drawn and what the layers around allow.
        let mut written = Area {
            x0: at.0,
            y0: at.1,
            x1: at.0 + w as i64,
            y1: at.1 + h as i64,
        };
        if let Some(clip) = around.clip {
            written = written.intersection(clip);
        }
        let mut written = Area {
            x0: (written.x0 - origin.0).max(0),
            y0: (written.y0 - origin.1).max(0),
            x1: (written.x1 - origin.0).min(i64::from(pixmap.width())),
            y1: (written.y1 - origin.1).min(i64::from(pixmap.height())),
        };
        if let Some(drawn) = drawn {
            written = written.intersection(drawn);
        }
        if written.is_empty() {
            return;
        }
        let alpha = (effects.opacity.clamp(0.0, 1.0) * around.alpha * 255.0).round() as u32;
        let blend = effects.blend_mode;
        let stride = pixmap.width() as usize;
        let dest = pixmap.pixels_mut();
        for py in written.y0..written.y1 {
            if py % BAND as i64 == 0 && stopped(self.images.cancel.as_ref()) {
                return;
            }
            for px in written.x0..written.x1 {
                let (x, y) = (px + origin.0 - at.0, py + origin.1 - at.1);
                let src = pixels[y as usize * w + x as usize];
                let a = u32::from(src[3]) * alpha / 255;
                if a == 0 {
                    continue;
                }
                let index = py as usize * stride + px as usize;
                dest[index] = put_over(dest[index], src, a, blend);
            }
        }
    }

    /// The clip and the masks of `layer`, resolved against its frame and
    /// followed through its transform.
    fn cut_layer(
        &mut self,
        pixels: &mut [[u8; 4]],
        (w, h): (usize, usize),
        layer: &Layer<'_>,
        scale: f32,
        at: (i64, i64),
        area: Area,
    ) {
        let effects = layer.effects();
        if effects.clip.is_none() && effects.mask.is_none() && effects.mask_image.is_none() {
            return;
        }
        let frame = layer.frame();
        let (bx, by, bw, bh) = (
            frame.x * scale,
            frame.y * scale,
            frame.width * scale,
            frame.height * scale,
        );
        // Where on the untransformed page a pixel of the layer looks.
        let inverse = layer.transform().and_then(|Transform(m)| {
            let [a, b, c, d, e, f] = m;
            let (e, f) = (e * scale, f * scale);
            let det = a * d - b * c;
            (det.abs() >= 1e-9).then_some(Transform([
                d / det,
                -b / det,
                -c / det,
                a / det,
                (c * f - d * e) / det,
                (b * e - a * f) / det,
            ]))
        });
        let place = |x: usize, y: usize| {
            let (px, py) = ((at.0 + x as i64) as f32, (at.1 + y as i64) as f32);
            match inverse {
                Some(inverse) => {
                    let p = inverse.apply((px, py));
                    (p.x, p.y)
                }
                None => (px, py),
            }
        };
        let clip = effects.clip.as_ref().and_then(|clip| {
            let mut unscaled = DisplayEffects::default();
            unscaled.clip = Some(clip.clone());
            scale_effects(&unscaled, scale).clip
        });
        // Polygons and round corners have their edges smoothed, as on an item;
        // through a transform, so is a rectangle.
        let forward =
            layer
                .transform()
                .filter(|_| inverse.is_some())
                .map(|Transform([a, b, c, d, e, f])| {
                    tiny_skia::Transform::from_row(
                        a,
                        b,
                        c,
                        d,
                        e * scale - area.x0 as f32,
                        f * scale - area.y0 as f32,
                    )
                });
        // The shape is made over the whole layer, whatever part is worked on,
        // so that every window has the same edges. It is built in the pixels
        // of the layer, or on the page when the transform takes it there.
        let corner = match forward {
            Some(_) => (0.0, 0.0),
            None => (area.x0 as f32, area.y0 as f32),
        };
        let whole = ((area.x1 - area.x0) as usize, (area.y1 - area.y0) as usize);
        let turned = forward.is_some();
        let forward = forward.unwrap_or_else(tiny_skia::Transform::identity);
        let coverage = match &clip {
            Some(clip @ (ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points))) => {
                polygon_coverage(
                    points,
                    match clip {
                        ClipPath::EvenOddPolygon(_) => tiny_skia::FillRule::EvenOdd,
                        _ => tiny_skia::FillRule::Winding,
                    },
                    (bx, by, bw, bh),
                    corner,
                    forward,
                    whole,
                )
            }
            Some(ClipPath::Inset {
                top,
                right,
                bottom,
                left,
                radius,
            }) if *radius > 0.0 || turned => {
                let (l, t) = (left.resolve(bw), top.resolve(bh));
                rounded_coverage(
                    (
                        bx + l - corner.0,
                        by + t - corner.1,
                        bw - l - right.resolve(bw),
                        bh - t - bottom.resolve(bh),
                    ),
                    radius.max(0.0),
                    forward,
                    whole,
                )
            }
            _ => None,
        };
        let mask_image =
            effects
                .mask_image
                .as_ref()
                .and_then(|mask| match self.images.get(mask, None) {
                    Ok(decoded) => {
                        if decoded.width() < mask.width() || decoded.height() < mask.height() {
                            self.images.shrunk += 1;
                        }
                        Some(decoded)
                    }
                    Err(kind) => {
                        self.report.image_failed(mask.id(), mask.href(), kind);
                        None
                    }
                });
        let stretched = mask_image.as_ref().and_then(|mask| {
            let start = (at.0 as f32 - bx, at.1 as f32 - by);
            sample::stretched(
                mask,
                (bw, bh),
                start,
                (w, h),
                false,
                self.images.cancel.as_ref(),
            )
        });
        if let (None, Some(source)) = (&stretched, &effects.mask_image) {
            // 画素の形が分からないマスクは、項目のマスクと同じく描けなかったと知らせる。
            if mask_image.is_some() {
                self.report
                    .image_failed(source.id(), source.href(), ErrorKind::InvalidInput);
            }
        }
        let luminance = effects.mask_luminance;
        for y in 0..h {
            if y % BAND == 0 && stopped(self.images.cancel.as_ref()) {
                return;
            }
            for x in 0..w {
                let index = y * w + x;
                if pixels[index][3] == 0 {
                    continue;
                }
                let (px, py) = place(x, y);
                let mut alpha = u32::from(pixels[index][3]);
                match (&coverage, &clip) {
                    (Some(coverage), _) => {
                        let cx = (at.0 - area.x0) as usize + x;
                        let cy = (at.1 - area.y0) as usize + y;
                        alpha = alpha * u32::from(coverage.data()[cy * whole.0 + cx]) / 255;
                    }
                    (None, Some(clip))
                        if !clip.contains(Rect::new(bx, by, bw, bh), Point::new(px, py)) =>
                    {
                        alpha = 0
                    }
                    _ => {}
                }
                if let Some(mask) = &effects.mask {
                    let m =
                        mask.sample(Point::new((px - bx) / bw.max(1.0), (py - by) / bh.max(1.0)));
                    alpha = alpha * mask_share(luminance, [m.r, m.g, m.b, m.a]) / 255;
                }
                if let Some((mask, (left, top))) = &stretched {
                    // 箱の外の画素は、箱の端の値を使う。
                    let inside = |v: f32, from: u32, length: u32| {
                        let v = (v + 1e-3).floor().max(0.0) as u32;
                        v.saturating_sub(from).min(length - 1) as usize
                    };
                    let mx = inside(px - bx, *left, mask.width());
                    let my = inside(py - by, *top, mask.height());
                    let i = (my * mask.width() as usize + mx) * 4;
                    if let Some(&[r, g, b, a]) = mask.data().get(i..i + 4) {
                        alpha = alpha * premultiplied_mask_share(luminance, [r, g, b, a]) / 255;
                    }
                }
                pixels[index][3] = alpha as u8;
            }
        }
    }

    /// Draw one item (or one run of lined glyphs) under `around`: pixels
    /// outside its clip stay, and the rest change by its share of alpha.
    pub(super) fn restricted(
        &mut self,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        area: Area,
        origin: (i64, i64),
        around: Around,
        draw: impl FnOnce(&mut Self, &mut tiny_skia::PixmapMut<'_>),
    ) {
        let area = Area {
            x0: (area.x0 - origin.0).max(0),
            y0: (area.y0 - origin.1).max(0),
            x1: (area.x1 - origin.0).min(i64::from(pixmap.width())),
            y1: (area.y1 - origin.1).min(i64::from(pixmap.height())),
        };
        if area.is_empty() {
            draw(self, pixmap);
            return;
        }
        let stride = pixmap.width() as usize;
        let row = (area.x1 - area.x0) as usize;
        let mut before = Vec::with_capacity(row * (area.y1 - area.y0) as usize);
        for y in area.y0..area.y1 {
            let from = y as usize * stride + area.x0 as usize;
            before.extend_from_slice(&pixmap.pixels_mut()[from..from + row]);
        }
        draw(self, pixmap);
        let share = (around.alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        let pixels = pixmap.pixels_mut();
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let index = y as usize * stride + x as usize;
                let old = before[(y - area.y0) as usize * row + (x - area.x0) as usize];
                let (px, py) = (x + origin.0, y + origin.1);
                let kept = around
                    .clip
                    .is_some_and(|c| px < c.x0 || px >= c.x1 || py < c.y0 || py >= c.y1);
                if kept {
                    pixels[index] = old;
                } else if share < 255 {
                    let new = pixels[index];
                    let mix = |a: u8, b: u8| {
                        ((u32::from(a) * (255 - share) + u32::from(b) * share + 127) / 255) as u8
                    };
                    let alpha = mix(old.alpha(), new.alpha());
                    if let Some(pixel) = tiny_skia::PremultipliedColorU8::from_rgba(
                        mix(old.red(), new.red()).min(alpha),
                        mix(old.green(), new.green()).min(alpha),
                        mix(old.blue(), new.blue()).min(alpha),
                        alpha,
                    ) {
                        pixels[index] = pixel;
                    }
                }
            }
        }
    }
}

/// The part of the page a piece can change, in device pixels.
pub(super) fn reach_of(
    piece: &Piece<'_>,
    face: Option<FaceReach>,
    scale: f32,
    page: (u32, u32),
) -> Area {
    let rect = match piece {
        Piece::Glyph(glyph, _) => {
            // The paint bounds take an em past the cell; a face may go further.
            let past = face.map_or(0.0, |face| {
                (face.past_cell(glyph) - glyph.font_size()).max(0.0)
            });
            let r = glyph.paint_bounds();
            Rect::new(
                r.x - past,
                r.y - past,
                r.width + 2.0 * past,
                r.height + 2.0 * past,
            )
        }
        Piece::Rect(rect) => rect.paint_bounds(),
        Piece::Image(image) => image.paint_bounds(),
    };
    device(rect, scale, page)
}

#[cfg(test)]
mod tests {
    use crate::cancel_tests::UNTIL_CANCEL;
    use crate::{RenderOptions, Renderer};
    use hayate_kumihan::{
        CancelToken, Color, ErrorKind, FilterFn, GroupEffects, Page, Rect, RectPlacement,
    };

    #[test]
    fn a_drawing_is_given_up_inside_a_layer() {
        let mut page = Page::new((64.0, 256.0));
        for y in [0.0, 100.0] {
            page.push_rect(RectPlacement::new(
                Rect::new(0.0, y, 64.0, 90.0),
                Color::from([0, 0, 0, 255]),
            ));
        }
        let mut effects = GroupEffects::default();
        effects.filter.push(FilterFn::Blur(4.0));
        page.layer_for_tests(0..2, Rect::new(0.0, 0.0, 64.0, 256.0), None, effects)
            .unwrap();
        let mut places = 0;
        loop {
            let token = CancelToken::new();
            let options = RenderOptions::new(1.0).with_cancel_token(token);
            UNTIL_CANCEL.with(|left| left.set(Some(places)));
            let outcome = Renderer::new().render(&page, &options);
            UNTIL_CANCEL.with(|left| left.set(None));
            match outcome {
                Err(error) => assert_eq!(error.kind(), ErrorKind::Cancelled, "{places}"),
                Ok(_) => break,
            }
            places += 1;
        }
        // 項目の間だけでなく、ぼかしと重ねの途中でも止まる。
        assert!(places >= 6, "{places}");
    }
}
