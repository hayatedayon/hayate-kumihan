//! 字形を描く手順を、tiny-skia で画素にする。
//!
//! 止まりの色は sRGB の値のまま、透明度を掛けずに混ぜる。混ぜ方を決めるのは [`stops_of`] と
//! tiny-skia の勾配だけ。

use crate::CancelToken;
use swash::zeno::{Command, Mask as ZenoMask, Scratch, Vector};
use tiny_skia::{
    BlendMode as Mode, GradientStop, LinearGradient, Mask, Paint, Pixmap, PixmapPaint,
    PremultipliedColorU8, RadialGradient, Rect as SkRect, Shader, SpreadMode, SweepGradient,
    Transform as Ts,
};

use super::paint::{
    MAX_LIVE_BYTES, MAX_PAINTED_PIXELS, MAX_PAINT_OVERDRAW, MAX_SWEEP_STOPS, MIN_PAINT_BUDGET,
    PAINT_FLOOR, SMALL_PAINT_OVERDRAW,
};
use super::{
    capped, color_work_limit, GlyphOutline, PathCommand, RowWork, COLOR_BOX_EMS, MAX_GLYPH_PIXELS,
    MAX_ROW_WORK,
};
use crate::display::{BlendMode, Point, Rect, Transform};
use crate::glyph_paint::{
    ColorStop, GlyphBrush, GlyphComposite, GlyphPaint, GlyphPaintStep, GradientSpread, PaintColor,
    PorterDuff, SweepBrush,
};
use crate::Color;

/// 描いた字形。`left` と `top` は [`super::GlyphImage`] と同じ意味。
pub(super) struct Drawn {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) width: u32,
    pub(super) height: u32,
    /// 透明度を掛けていない RGBA。
    pub(super) data: Vec<u8>,
}

/// 画素の上限を超えるので描かない。
#[derive(Debug, PartialEq, Eq)]
pub(super) struct OverLimit;

/// 手順を `size` 画素の em で描く。塗る所の無い字形は `None`。
pub(super) fn render(
    paint: &GlyphPaint,
    size: f32,
    foreground: Color,
    cancel: Option<&CancelToken>,
) -> Result<Option<Drawn>, OverLimit> {
    let bounds = paint.bounds();
    let edges = [
        (bounds.x * size).floor(),
        (bounds.y * size).floor(),
        ((bounds.x + bounds.width) * size).ceil(),
        ((bounds.y + bounds.height) * size).ceil(),
    ];
    if edges.iter().any(|edge| !edge.is_finite()) {
        return Err(OverLimit);
    }
    let [x0, y0, x1, y1] = edges;
    let (width, height) = (x1 - x0, y1 - y0);
    if width < 1.0 || height < 1.0 {
        return Ok(None);
    }
    if f64::from(width) * f64::from(height) > MAX_GLYPH_PIXELS as f64 {
        return Err(OverLimit);
    }
    let (width, height) = (width as u32, height as u32);
    let device = Ts::from_row(size, 0.0, 0.0, size, -x0, -y0);
    let steps = without_box(paint.steps());
    check_cost(
        steps,
        device,
        width,
        height,
        size,
        color_work_limit(width, height, size),
    )?;
    let Some(mut canvas) = draw(steps, device, width, height, foreground, cancel)? else {
        return Ok(None);
    };
    // 掛けた値を、面の中でその場で戻す。写しを作らない。
    let (pixels, _) = canvas.data_mut().as_chunks_mut::<4>();
    for pixel in pixels {
        let [r, g, b, a] = *pixel;
        if let Some(c) = PremultipliedColorU8::from_rgba(r, g, b, a) {
            let c = c.demultiply();
            *pixel = [c.red(), c.green(), c.blue(), c.alpha()];
        }
    }
    let data = canvas.take();
    Ok(Some(Drawn {
        left: x0 as i32,
        top: -(y0 as i32),
        width,
        height,
        data,
    }))
}

/// 先頭の切り抜きの箱が何も削らないときは、それを省いた手順。
///
/// 面は手順の範囲（箱があれば箱）の大きさなので、中の塗りがすべて箱に収まる切り抜きの
/// 下にあれば、箱の分のマスクを作らなくても同じ絵になる。傾いた箱と、切り抜きの無い
/// 塗りがある手順は、そのまま返す。
pub(super) fn without_box(steps: &[GlyphPaintStep]) -> &[GlyphPaintStep] {
    let [GlyphPaintStep::PushClip(outline), inner @ .., GlyphPaintStep::PopClip] = steps else {
        return steps;
    };
    if !is_upright_box(outline) {
        return steps;
    }
    let around = outline.bounds();
    let inside = |ink: Rect| {
        const SLACK: f32 = 1.0e-4;
        ink.x >= around.x - SLACK
            && ink.y >= around.y - SLACK
            && ink.x + ink.width <= around.x + around.width + SLACK
            && ink.y + ink.height <= around.y + around.height + SLACK
    };
    let mut depth = 0u32;
    // 箱の直下の切り抜きが、どれも箱に収まるか。
    let mut enclosed = true;
    for step in inner {
        match step {
            GlyphPaintStep::PushClip(clip) => {
                enclosed &= depth > 0 || inside(clip.bounds());
                depth += 1;
            }
            // 先頭の切り抜きが途中で閉じる手順は、全体を包む箱ではない。
            GlyphPaintStep::PopClip => match depth.checked_sub(1) {
                Some(less) => depth = less,
                None => return steps,
            },
            GlyphPaintStep::Fill { .. } => enclosed &= depth > 0,
            GlyphPaintStep::PushLayer | GlyphPaintStep::PopLayer(_) => {}
        }
    }
    if enclosed {
        inner
    } else {
        steps
    }
}

/// 辺が縦と横の矩形の道か。
fn is_upright_box(outline: &GlyphOutline) -> bool {
    let [PathCommand::MoveTo(a), PathCommand::LineTo(b), PathCommand::LineTo(c), PathCommand::LineTo(d), PathCommand::Close] =
        outline.commands()
    else {
        return false;
    };
    let level = |p: &Point, q: &Point| p.x == q.x || p.y == q.y;
    level(a, b) && level(b, c) && level(c, d) && level(d, a)
}

/// 勾配の塗りと層の合成は、1 画素の手間が単色の塗りの数倍なので、予算で重く数える。
const SLOW_PIXEL: u64 = 4;

fn weight_of(brush: &GlyphBrush) -> u64 {
    match brush {
        GlyphBrush::Solid(_) => 1,
        _ => SLOW_PIXEL,
    }
}

/// 道を、面の画素の座標に移して塗る手間を見積もる。
fn work_of(rows: &mut RowWork, outline: &GlyphOutline, device: Ts, width: u32, height: u32) -> u64 {
    let at = |p: Point| Vector::new(p.x * device.sx + device.tx, p.y * device.sy + device.ty);
    let commands = outline.commands().iter().map(|command| match *command {
        PathCommand::MoveTo(a) => Command::MoveTo(at(a)),
        PathCommand::LineTo(a) => Command::LineTo(at(a)),
        PathCommand::QuadTo(a, b) => Command::QuadTo(at(a), at(b)),
        PathCommand::CurveTo(a, b, c) => Command::CurveTo(at(a), at(b), at(c)),
        PathCommand::Close => Command::Close,
    });
    rows.of(commands, width, height)
}

/// 道の箱の、面の中の画素の数。
fn path_pixels(outline: &GlyphOutline, device: Ts, width: u32, height: u32) -> u64 {
    let ink = outline.bounds();
    let span = |low: f32, length: f32, scale: f32, offset: f32, max: u32| {
        let from = (low * scale + offset).floor().max(0.0);
        let to = ((low + length) * scale + offset).ceil().min(max as f32);
        (to - from).max(0.0) as u64
    };
    span(ink.x, ink.width, device.sx, device.tx, width)
        * span(ink.y, ink.height, device.sy, device.ty, height)
}

/// 「切り抜き、塗り、戻す」の 3 手順。
type ClippedFill<'a> = (&'a GlyphOutline, &'a GlyphBrush, Transform);

/// この 3 手順なら、切り抜きの画素を作らずに道をそのまま塗れる。
fn clipped_fill(steps: &[GlyphPaintStep]) -> Option<ClippedFill<'_>> {
    match steps {
        [GlyphPaintStep::PushClip(outline), GlyphPaintStep::Fill { brush, transform }, GlyphPaintStep::PopClip, ..] => {
            Some((outline, brush, *transform))
        }
        _ => None,
    }
}

/// 描く前に、触る画素と同時に生きる画素を勘定する。
fn check_cost(
    steps: &[GlyphPaintStep],
    device: Ts,
    width: u32,
    height: u32,
    size: f32,
    limit: u64,
) -> Result<(), OverLimit> {
    // 触る画素の予算は、字の大きさで頭打ちにした箱で決める。メモリは実際の大きさで数える。
    let area = u64::from(width) * u64::from(height);
    let counted = u64::from(capped(width, size, COLOR_BOX_EMS))
        * u64::from(capped(height, size, COLOR_BOX_EMS));
    // 小さい字では、箱の倍で数えると手間が僅かでも超えるので、下限を置く。
    let budget = counted.saturating_mul(MAX_PAINT_OVERDRAW).clamp(
        counted
            .saturating_mul(SMALL_PAINT_OVERDRAW)
            .clamp(PAINT_FLOOR, MIN_PAINT_BUDGET),
        MAX_PAINTED_PIXELS,
    );
    let (mut painted, mut layers, mut masks) = (0u64, 1u64, 0u64);
    let (mut work, mut rows) = (0u64, RowWork::default());
    let mut at = 0;
    while let Some(step) = steps.get(at) {
        if let GlyphPaintStep::PushClip(outline) = step {
            let one = work_of(&mut rows, outline, device, width, height);
            work = work.saturating_add(one);
            // 道 1 本を塗る呼び出しは途中で止められないので、合計とは別に抑える。
            if one > MAX_ROW_WORK || work > limit {
                return Err(OverLimit);
            }
        }
        if let Some((outline, brush, _)) = clipped_fill(&steps[at..]) {
            let pixels = path_pixels(outline, device, width, height);
            painted = painted.saturating_add(pixels.saturating_mul(weight_of(brush)));
            at += 3;
        } else {
            match step {
                GlyphPaintStep::PushClip(_) => {
                    masks += 1;
                    painted = painted.saturating_add(area);
                }
                GlyphPaintStep::PopClip => masks = masks.saturating_sub(1),
                GlyphPaintStep::Fill { brush, .. } => {
                    painted = painted.saturating_add(area.saturating_mul(weight_of(brush)));
                }
                GlyphPaintStep::PopLayer(_) => {
                    painted = painted.saturating_add(area.saturating_mul(SLOW_PIXEL));
                    layers = layers.saturating_sub(1);
                }
                GlyphPaintStep::PushLayer => {
                    layers += 1;
                    painted = painted.saturating_add(area);
                }
            }
            at += 1;
        }
        // 層は 1 画素 4 バイト、切り抜きは 1 バイト。使い回すマスクと道の濃さ（面の 1 枚分ずつまで）は
        // 数に入れず、実際の上限はその 2 バイト分だけ多い。
        if painted > budget || (layers * 4 + masks).saturating_mul(area) > MAX_LIVE_BYTES {
            return Err(OverLimit);
        }
    }
    Ok(())
}

fn draw(
    steps: &[GlyphPaintStep],
    device: Ts,
    width: u32,
    height: u32,
    foreground: Color,
    cancel: Option<&CancelToken>,
) -> Result<Option<Pixmap>, OverLimit> {
    let Some(base) = Pixmap::new(width, height) else {
        return Err(OverLimit);
    };
    let Some(whole) = SkRect::from_xywh(0.0, 0.0, width as f32, height as f32) else {
        return Ok(None);
    };
    let mut layers = vec![base];
    let mut raster = Raster::new(width, height).ok_or(OverLimit)?;
    // 重ねた切り抜き。`None` は、何も通さない切り抜き。
    let mut clips: Vec<Option<Mask>> = Vec::new();
    let mut at = 0;
    while let Some(step) = steps.get(at) {
        // やめるときも `OverLimit` で戻り、呼ぶ側が印を見て区別する。
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(OverLimit);
        }
        let mask = match clips.last() {
            None => None,
            Some(Some(mask)) => Some(mask),
            Some(None) => {
                // 中は何も塗られないが、開け閉めは数える。
                match step {
                    GlyphPaintStep::PushClip(_) => clips.push(None),
                    GlyphPaintStep::PopClip => {
                        clips.pop();
                    }
                    // 層は切り抜きをまたがないので、ここで開く層は中で閉じる。何も描かれないので
                    // 作らない。
                    GlyphPaintStep::PushLayer
                    | GlyphPaintStep::PopLayer(_)
                    | GlyphPaintStep::Fill { .. } => {}
                }
                at += 1;
                continue;
            }
        };
        if let Some((outline, brush, transform)) = clipped_fill(&steps[at..]) {
            let shader = shader_of(
                brush,
                device.pre_concat(sk_transform(transform)),
                foreground,
            )?;
            if let (Some(shader), Some(top)) = (shader, layers.last_mut()) {
                if let Some(area) = raster.cover(outline, device)? {
                    raster.mask_with(area, mask);
                    let paint = Paint {
                        shader,
                        anti_alias: false,
                        ..Paint::default()
                    };
                    if let Some(rect) = area.rect() {
                        top.fill_rect(rect, &paint, Ts::identity(), Some(&raster.mask));
                    }
                }
            }
            at += 3;
            continue;
        }
        match step {
            GlyphPaintStep::PushClip(outline) => {
                let next = match raster.cover(outline, device)? {
                    Some(area) => {
                        let mut next = Mask::new(width, height).ok_or(OverLimit)?;
                        raster.write(&mut next, area, mask);
                        Some(next)
                    }
                    None => None,
                };
                clips.push(next);
            }
            GlyphPaintStep::PopClip => {
                clips.pop();
            }
            GlyphPaintStep::Fill { brush, transform } => {
                let shader = shader_of(
                    brush,
                    device.pre_concat(sk_transform(*transform)),
                    foreground,
                )?;
                if let (Some(shader), Some(top)) = (shader, layers.last_mut()) {
                    let paint = Paint {
                        shader,
                        anti_alias: false,
                        ..Paint::default()
                    };
                    top.fill_rect(whole, &paint, Ts::identity(), mask);
                }
            }
            GlyphPaintStep::PushLayer => {
                let Some(layer) = Pixmap::new(width, height) else {
                    return Err(OverLimit);
                };
                layers.push(layer);
            }
            GlyphPaintStep::PopLayer(composite) => {
                if layers.len() > 1 {
                    if let Some(layer) = layers.pop() {
                        if let Some(below) = layers.last_mut() {
                            let paint = PixmapPaint {
                                blend_mode: blend_of(*composite),
                                ..PixmapPaint::default()
                            };
                            below.draw_pixmap(0, 0, layer.as_ref(), &paint, Ts::identity(), mask);
                        }
                    }
                }
            }
        }
        at += 1;
    }
    Ok(layers.into_iter().next())
}

/// 面の中の画素の矩形。
#[derive(Clone, Copy)]
struct Area {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Area {
    fn rect(self) -> Option<SkRect> {
        SkRect::from_xywh(
            self.left as f32,
            self.top as f32,
            self.width as f32,
            self.height as f32,
        )
    }
}

/// 道の濃さ（画素を覆う面積）を作る。字と同じ zeno で塗るので、縁はいつもの字と同じになる。
struct Raster {
    width: u32,
    height: u32,
    scratch: Scratch,
    commands: Vec<Command>,
    /// 切り抜きと重ねる前の道の濃さ。矩形の分だけ。
    coverage: Vec<u8>,
    /// 道を塗るときに使い回すマスク。矩形の外の中身は使わない。
    mask: Mask,
}

impl Raster {
    fn new(width: u32, height: u32) -> Option<Self> {
        Some(Self {
            width,
            height,
            scratch: Scratch::default(),
            commands: Vec::new(),
            coverage: Vec::new(),
            mask: Mask::new(width, height)?,
        })
    }

    /// 道を `commands` に写し、塗る矩形を返す。面に掛からなければ `None`。
    fn cover(&mut self, outline: &GlyphOutline, device: Ts) -> Result<Option<Area>, OverLimit> {
        let ink = outline.bounds();
        let (width, height) = (self.width as f32, self.height as f32);
        let left = (ink.x * device.sx + device.tx).floor();
        let top = (ink.y * device.sy + device.ty).floor();
        let right = ((ink.x + ink.width) * device.sx + device.tx).ceil();
        let bottom = ((ink.y + ink.height) * device.sy + device.ty).ceil();
        // 面の 1 枚分より遠くまで伸びる道は、塗る手間が面の大きさで抑えられないので断る。
        let far = left < -width - 64.0
            || top < -height - 64.0
            || right > 2.0 * width + 64.0
            || bottom > 2.0 * height + 64.0;
        if far || ![left, top, right, bottom].iter().all(|v| v.is_finite()) {
            return Err(OverLimit);
        }
        let (left, top) = (left.max(0.0), top.max(0.0));
        let (right, bottom) = (right.min(width), bottom.min(height));
        if left >= right || top >= bottom {
            return Ok(None);
        }
        let area = Area {
            left: left as u32,
            top: top as u32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        let at = |p: Point| {
            Vector::new(
                p.x * device.sx + device.tx - left,
                p.y * device.sy + device.ty - top,
            )
        };
        self.commands.clear();
        self.commands
            .extend(outline.commands().iter().map(|command| match *command {
                PathCommand::MoveTo(a) => Command::MoveTo(at(a)),
                PathCommand::LineTo(a) => Command::LineTo(at(a)),
                PathCommand::QuadTo(a, b) => Command::QuadTo(at(a), at(b)),
                PathCommand::CurveTo(a, b, c) => Command::CurveTo(at(a), at(b), at(c)),
                PathCommand::Close => Command::Close,
            }));
        Ok(Some(area))
    }

    /// 直前に [`Self::cover`] した道の濃さを `coverage` に作る。
    fn render_coverage(&mut self, area: Area) {
        self.coverage.clear();
        self.coverage
            .resize(area.width as usize * area.height as usize, 0);
        ZenoMask::with_scratch(&self.commands[..], &mut self.scratch)
            .size(area.width, area.height)
            .render_into(&mut self.coverage, None);
    }

    /// 直前に [`Self::cover`] した道の濃さを、`clip` と重ねて `mask` の矩形に書く。
    fn write(&mut self, mask: &mut Mask, area: Area, clip: Option<&Mask>) {
        self.render_coverage(area);
        write_coverage(&self.coverage, self.width, mask, area, clip);
    }

    /// 直前に [`Self::cover`] した道の濃さを、`clip` と重ねて、使い回すマスクに書く。
    fn mask_with(&mut self, area: Area, clip: Option<&Mask>) {
        if clip.is_some() {
            self.render_coverage(area);
            write_coverage(&self.coverage, self.width, &mut self.mask, area, clip);
            return;
        }
        // 重ねる物が無ければ、矩形を空にして、そこへ直に作る。
        let (stride, width) = (self.width as usize, area.width as usize);
        let from = area.top as usize * stride + area.left as usize;
        let target = self.mask.data_mut();
        for row in 0..area.height as usize {
            let at = from + row * stride;
            if let Some(row) = target.get_mut(at..at + width) {
                row.fill(0);
            }
        }
        if let Some(target) = target.get_mut(from..) {
            ZenoMask::with_scratch(&self.commands[..], &mut self.scratch)
                .size(area.width, area.height)
                .render_into(target, Some(stride));
        }
    }
}

fn write_coverage(coverage: &[u8], stride: u32, mask: &mut Mask, area: Area, clip: Option<&Mask>) {
    let (stride, width) = (stride as usize, area.width as usize);
    let target = mask.data_mut();
    for (row, from) in coverage.chunks_exact(width.max(1)).enumerate() {
        let at = (area.top as usize + row) * stride + area.left as usize;
        let Some(to) = target.get_mut(at..at + width) else {
            return;
        };
        match clip.and_then(|clip| clip.data().get(at..at + width)) {
            Some(clip) => {
                for ((to, from), clip) in to.iter_mut().zip(from).zip(clip) {
                    *to = ((u16::from(*from) * u16::from(*clip) + 127) / 255) as u8;
                }
            }
            None => to.copy_from_slice(from),
        }
    }
}

fn sk_transform(Transform([a, b, c, d, e, f]): Transform) -> Ts {
    Ts::from_row(a, b, c, d, e, f)
}

fn rgba_of(color: PaintColor, foreground: Color) -> Color {
    match color {
        PaintColor::Color(color) => color,
        PaintColor::Foreground { alpha } => Color {
            a: (f32::from(foreground.a) * alpha.clamp(0.0, 1.0)).round() as u8,
            ..foreground
        },
    }
}

fn sk_color(color: PaintColor, foreground: Color) -> tiny_skia::Color {
    let c = rgba_of(color, foreground);
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn stops_of(stops: &[ColorStop], foreground: Color) -> Vec<GradientStop> {
    stops
        .iter()
        .map(|stop| GradientStop::new(stop.offset, sk_color(stop.color, foreground)))
        .collect()
}

fn spread_of(spread: GradientSpread) -> SpreadMode {
    match spread {
        GradientSpread::Pad => SpreadMode::Pad,
        GradientSpread::Repeat => SpreadMode::Repeat,
        GradientSpread::Reflect => SpreadMode::Reflect,
    }
}

/// 塗りの shader。`None` は何も塗らない。
fn shader_of(
    brush: &GlyphBrush,
    transform: Ts,
    foreground: Color,
) -> Result<Option<Shader<'static>>, OverLimit> {
    let point = |p: Point| tiny_skia::Point::from_xy(p.x, p.y);
    Ok(match brush {
        GlyphBrush::Solid(color) => Some(Shader::SolidColor(sk_color(*color, foreground))),
        GlyphBrush::Linear(linear) => LinearGradient::new(
            point(linear.p0),
            point(linear.p1),
            stops_of(&linear.stops, foreground),
            spread_of(linear.spread),
            transform,
        ),
        // 中心も半径も同じ 2 円は、どの広げ方でも何も塗らない。
        GlyphBrush::Radial(radial) if radial.c0 == radial.c1 && radial.r0 == radial.r1 => None,
        GlyphBrush::Radial(radial) => RadialGradient::new(
            point(radial.c0),
            radial.r0,
            point(radial.c1),
            radial.r1,
            stops_of(&radial.stops, foreground),
            spread_of(radial.spread),
            transform,
        ),
        GlyphBrush::Sweep(sweep) => sweep_shader(sweep, transform, foreground)?,
    })
}

/// 扇形の勾配。
///
/// 止まりを 0〜360 度の 1 周に並べ直し、いつも 0〜360 度の pad で渡す。
fn sweep_shader(
    sweep: &SweepBrush,
    transform: Ts,
    foreground: Color,
) -> Result<Option<Shader<'static>>, OverLimit> {
    let (start, range) = (sweep.start_deg, sweep.end_deg - sweep.start_deg);
    let (Some(first), Some(last)) = (sweep.stops.first(), sweep.stops.last()) else {
        return Ok(None);
    };
    if !start.is_finite() || !range.is_finite() || range < 0.0 {
        return Ok(None);
    }
    if range == 0.0 {
        return Ok((sweep.spread == GradientSpread::Pad)
            .then(|| Shader::SolidColor(sk_color(last.color, foreground))));
    }
    let channels = |stop: &ColorStop| {
        let c = rgba_of(stop.color, foreground);
        [c.r, c.g, c.b, c.a].map(f32::from)
    };
    // 1 周の両端の、止まりの軸の上の位置。
    let (from, to) = (-start / range, (360.0 - start) / range);
    let mut ring = Ring {
        stops: Vec::new(),
        from,
        to,
        start,
        range,
        last: None,
    };
    if sweep.spread == GradientSpread::Pad {
        let (low, high) = (channels(first), channels(last));
        ring.segment(from.min(first.offset), first.offset, low, low);
        for pair in sweep.stops.windows(2) {
            ring.segment(
                pair[0].offset,
                pair[1].offset,
                channels(&pair[0]),
                channels(&pair[1]),
            );
        }
        ring.segment(last.offset, to.max(last.offset), high, high);
    } else {
        let periods = f64::from(to.ceil()) - f64::from(from.floor());
        if !periods.is_finite() || periods * sweep.stops.len() as f64 > MAX_SWEEP_STOPS as f64 {
            return Err(OverLimit);
        }
        let mut period = from.floor() as i64;
        while (period as f32) < to {
            let base = period as f32;
            if sweep.spread == GradientSpread::Reflect && period.rem_euclid(2) == 1 {
                for pair in sweep.stops.windows(2).rev() {
                    ring.segment(
                        base + 1.0 - pair[1].offset,
                        base + 1.0 - pair[0].offset,
                        channels(&pair[1]),
                        channels(&pair[0]),
                    );
                }
            } else {
                for pair in sweep.stops.windows(2) {
                    ring.segment(
                        base + pair[0].offset,
                        base + pair[1].offset,
                        channels(&pair[0]),
                        channels(&pair[1]),
                    );
                }
            }
            period += 1;
        }
    }
    if ring.stops.len() > MAX_SWEEP_STOPS {
        return Err(OverLimit);
    }
    Ok(SweepGradient::new(
        tiny_skia::Point::from_xy(sweep.center.x, sweep.center.y),
        0.0,
        360.0,
        ring.stops,
        SpreadMode::Pad,
        transform,
    ))
}

/// 1 周に並べ直している止まり。
struct Ring {
    stops: Vec<GradientStop>,
    from: f32,
    to: f32,
    start: f32,
    range: f32,
    last: Option<(f32, [f32; 4])>,
}

impl Ring {
    /// 軸の上の `low` から `high` まで色が `a` から `b` へ変わる区間の、1 周に入る部分を足す。
    fn segment(&mut self, low: f32, high: f32, a: [f32; 4], b: [f32; 4]) {
        let (cut_low, cut_high) = (low.max(self.from), high.min(self.to));
        if cut_high <= cut_low || high <= low {
            return;
        }
        let at = |u: f32| {
            let t = (u - low) / (high - low);
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
        };
        self.push(cut_low, at(cut_low));
        self.push(cut_high, at(cut_high));
    }

    fn push(&mut self, u: f32, color: [f32; 4]) {
        let position = ((self.start + u * self.range) / 360.0).clamp(0.0, 1.0);
        if self.last == Some((position, color)) || self.stops.len() > MAX_SWEEP_STOPS {
            return;
        }
        self.last = Some((position, color));
        let [r, g, b, a] = color.map(|c| c.round().clamp(0.0, 255.0) as u8);
        self.stops.push(GradientStop::new(
            position,
            tiny_skia::Color::from_rgba8(r, g, b, a),
        ));
    }
}

fn blend_of(composite: GlyphComposite) -> Mode {
    match composite {
        GlyphComposite::Over => Mode::SourceOver,
        GlyphComposite::PorterDuff(operator) => match operator {
            PorterDuff::Clear => Mode::Clear,
            PorterDuff::Src => Mode::Source,
            PorterDuff::Dest => Mode::Destination,
            PorterDuff::DestOver => Mode::DestinationOver,
            PorterDuff::SrcIn => Mode::SourceIn,
            PorterDuff::DestIn => Mode::DestinationIn,
            PorterDuff::SrcOut => Mode::SourceOut,
            PorterDuff::DestOut => Mode::DestinationOut,
            PorterDuff::SrcAtop => Mode::SourceAtop,
            PorterDuff::DestAtop => Mode::DestinationAtop,
            PorterDuff::Xor => Mode::Xor,
            PorterDuff::Plus => Mode::Plus,
        },
        GlyphComposite::Blend(blend) => match blend {
            BlendMode::Multiply => Mode::Multiply,
            BlendMode::Screen => Mode::Screen,
            BlendMode::Overlay => Mode::Overlay,
            BlendMode::Darken => Mode::Darken,
            BlendMode::Lighten => Mode::Lighten,
            BlendMode::ColorDodge => Mode::ColorDodge,
            BlendMode::ColorBurn => Mode::ColorBurn,
            BlendMode::HardLight => Mode::HardLight,
            BlendMode::SoftLight => Mode::SoftLight,
            BlendMode::Difference => Mode::Difference,
            BlendMode::Exclusion => Mode::Exclusion,
            BlendMode::Hue => Mode::Hue,
            BlendMode::Saturation => Mode::Saturation,
            BlendMode::Color => Mode::Color,
            BlendMode::Luminosity => Mode::Luminosity,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_ROW_WORK;
    use super::*;
    use crate::display::Rect;
    use crate::glyph_paint::{GlyphPaintFeatures, LinearBrush, RadialBrush};

    const SIZE: f32 = 100.0;
    const RED: Color = Color::rgb(255, 0, 0);
    const BLUE: Color = Color::rgb(0, 0, 255);

    /// 下が正の em の座標の長方形。
    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> GlyphOutline {
        let at = |x: f32, y: f32| Vector::new(x, -y);
        GlyphOutline::from_commands(
            [
                Command::MoveTo(at(x0, y0)),
                Command::LineTo(at(x1, y0)),
                Command::LineTo(at(x1, y1)),
                Command::LineTo(at(x0, y1)),
                Command::Close,
            ],
            1.0,
        )
        .unwrap()
        .unwrap()
    }

    fn fill(brush: GlyphBrush) -> GlyphPaintStep {
        GlyphPaintStep::Fill {
            brush,
            transform: Transform::identity(),
        }
    }

    #[test]
    fn a_clip_box_is_left_out_only_when_every_fill_is_clipped_inside_it() {
        let side = 1000;
        let device = Ts::from_scale(side as f32, side as f32);
        let boxed = |extra: Option<GlyphPaintStep>| {
            let mut steps = vec![GlyphPaintStep::PushClip(rect(0.0, 0.0, 1.0, 1.0))];
            for _ in 0..MAX_PAINT_OVERDRAW {
                steps.extend(solid(rect(0.0, 0.0, 1.0, 1.0), RED));
            }
            steps.extend(extra);
            steps.push(GlyphPaintStep::PopClip);
            steps
        };
        // 予算ちょうどの枚数の、箱いっぱいの塗りは、箱のマスクを作らなければ予算に収まる。
        let steps = boxed(None);
        assert_eq!(
            check_cost(
                without_box(&steps),
                device,
                side,
                side,
                side as f32,
                MAX_ROW_WORK
            ),
            Ok(())
        );
        assert_eq!(
            check_cost(&steps, device, side, side, side as f32, MAX_ROW_WORK),
            Err(OverLimit)
        );
        // 切り抜きの無い塗りがあれば、箱は省けず、同じ層の数でも上限を超える。
        let steps = boxed(Some(fill(GlyphBrush::Solid(PaintColor::Color(BLUE)))));
        assert_eq!(without_box(&steps).len(), steps.len());
        assert_eq!(
            check_cost(
                without_box(&steps),
                device,
                side,
                side,
                side as f32,
                MAX_ROW_WORK
            ),
            Err(OverLimit)
        );
        // 箱からはみ出す切り抜きがあれば、省かない。
        let mut steps = vec![GlyphPaintStep::PushClip(rect(0.0, 0.0, 0.5, 0.5))];
        steps.extend(solid(rect(0.0, 0.0, 1.0, 1.0), RED));
        steps.push(GlyphPaintStep::PopClip);
        assert_eq!(without_box(&steps).len(), steps.len());
    }

    fn solid(outline: GlyphOutline, color: Color) -> [GlyphPaintStep; 3] {
        [
            GlyphPaintStep::PushClip(outline),
            fill(GlyphBrush::Solid(PaintColor::Color(color))),
            GlyphPaintStep::PopClip,
        ]
    }

    fn square(steps: Vec<GlyphPaintStep>) -> GlyphPaint {
        GlyphPaint::new(
            steps,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            GlyphPaintFeatures::empty(),
        )
    }

    fn pixel(drawn: &Drawn, x: f32, y: f32) -> [u8; 4] {
        let (x, y) = ((x * SIZE) as usize, (y * SIZE) as usize);
        let at = (y * drawn.width as usize + x) * 4;
        drawn.data[at..at + 4].try_into().unwrap()
    }

    fn draw(steps: Vec<GlyphPaintStep>) -> Drawn {
        render(&square(steps), SIZE, Color::BLACK, None)
            .unwrap()
            .unwrap()
    }

    fn near(a: [u8; 4], b: [u8; 4], by: u8) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= by)
    }

    fn stop(offset: f32, color: Color) -> ColorStop {
        ColorStop {
            offset,
            color: PaintColor::Color(color),
        }
    }

    #[test]
    fn a_fill_stays_inside_the_clips() {
        let drawn = draw(vec![
            GlyphPaintStep::PushClip(rect(0.0, 0.0, 0.6, 0.6)),
            GlyphPaintStep::PushClip(rect(0.3, 0.3, 1.0, 1.0)),
            fill(GlyphBrush::Solid(PaintColor::Color(RED))),
            GlyphPaintStep::PopClip,
            GlyphPaintStep::PopClip,
        ]);
        assert_eq!(pixel(&drawn, 0.45, 0.45), [255, 0, 0, 255]);
        assert_eq!(pixel(&drawn, 0.15, 0.45), [0; 4]);
        assert_eq!(pixel(&drawn, 0.45, 0.75), [0; 4]);
        assert_eq!(pixel(&drawn, 0.75, 0.75), [0; 4]);
    }

    #[test]
    fn the_colour_of_the_text_takes_its_alpha() {
        let paint = square(vec![
            GlyphPaintStep::PushClip(rect(0.0, 0.0, 1.0, 1.0)),
            fill(GlyphBrush::Solid(PaintColor::Foreground { alpha: 0.5 })),
            GlyphPaintStep::PopClip,
        ]);
        let drawn = render(&paint, SIZE, Color::rgba(10, 200, 30, 200), None)
            .unwrap()
            .unwrap();
        assert!(near(pixel(&drawn, 0.5, 0.5), [10, 200, 30, 100], 2));
    }

    /// 扇形の勾配の、仕様の式から求めた色。
    fn swept(angle: f32, start: f32, end: f32, spread: GradientSpread) -> [u8; 4] {
        let u = (angle - start) / (end - start);
        let t = match spread {
            GradientSpread::Pad => u.clamp(0.0, 1.0),
            GradientSpread::Repeat => u.rem_euclid(1.0),
            GradientSpread::Reflect => {
                let v = u.rem_euclid(2.0);
                if v > 1.0 {
                    2.0 - v
                } else {
                    v
                }
            }
        };
        [
            (255.0 * (1.0 - t)).round() as u8,
            0,
            (255.0 * t).round() as u8,
            255,
        ]
    }

    #[test]
    fn a_sweep_is_painted_at_the_angles_of_the_font() {
        let spreads = [
            GradientSpread::Pad,
            GradientSpread::Repeat,
            GradientSpread::Reflect,
        ];
        let ranges = [
            (0.0, 360.0),
            (0.0, 90.0),
            (0.0, 180.0),
            (90.0, 450.0),
            (90.0, 270.0),
            (45.0, 135.0),
            (-90.0, 90.0),
            (300.0, 420.0),
        ];
        for spread in spreads {
            for (start, end) in ranges {
                let drawn = draw(vec![fill(GlyphBrush::Sweep(SweepBrush {
                    center: Point { x: 0.5, y: 0.5 },
                    start_deg: start,
                    end_deg: end,
                    stops: vec![stop(0.0, RED), stop(1.0, BLUE)],
                    spread,
                }))]);
                for k in 0..8 {
                    let angle = 22.5 + 45.0 * k as f32;
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let got = pixel(&drawn, 0.5 + 0.3 * cos, 0.5 + 0.3 * sin);
                    let want = swept(angle, start, end, spread);
                    assert!(
                        near(got, want, 6),
                        "{spread:?} {start}..{end} at {angle}: {got:?} {want:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_sweep_of_no_angle_paints_only_when_it_pads() {
        let sweep = |spread| {
            draw(vec![fill(GlyphBrush::Sweep(SweepBrush {
                center: Point { x: 0.5, y: 0.5 },
                start_deg: 90.0,
                end_deg: 90.0,
                stops: vec![stop(0.0, RED), stop(1.0, BLUE)],
                spread,
            }))])
        };
        assert_eq!(
            pixel(&sweep(GradientSpread::Pad), 0.2, 0.2),
            [0, 0, 255, 255]
        );
        assert_eq!(pixel(&sweep(GradientSpread::Repeat), 0.2, 0.2), [0; 4]);
    }

    #[test]
    fn a_narrow_repeating_sweep_is_refused() {
        let paint = square(vec![fill(GlyphBrush::Sweep(SweepBrush {
            center: Point { x: 0.5, y: 0.5 },
            start_deg: 0.0,
            end_deg: 0.001,
            stops: vec![stop(0.0, RED), stop(1.0, BLUE)],
            spread: GradientSpread::Repeat,
        }))]);
        assert!(render(&paint, SIZE, Color::BLACK, None).is_err());
    }

    #[test]
    fn a_gradient_follows_its_transform_and_mixes_without_multiplying_by_alpha() {
        // 塗りの x 軸を、下向きにする変換。
        let drawn = draw(vec![GlyphPaintStep::Fill {
            brush: GlyphBrush::Linear(LinearBrush {
                p0: Point { x: 0.0, y: 0.0 },
                p1: Point { x: 1.0, y: 0.0 },
                stops: vec![stop(0.0, RED), stop(1.0, Color::rgba(0, 0, 255, 0))],
                spread: GradientSpread::Pad,
            }),
            transform: Transform([0.0, 1.0, -1.0, 0.0, 1.0, 0.0]),
        }]);
        assert!(near(pixel(&drawn, 0.2, 0.005), [253, 0, 2, 253], 3));
        // 真ん中は、sRGB の値のまま、透明度を掛けずに混ぜた色。
        assert!(near(pixel(&drawn, 0.2, 0.5), [127, 0, 128, 127], 4));
    }

    #[test]
    fn a_gradient_inside_one_clip_is_painted_on_the_path() {
        let linear = GlyphBrush::Linear(LinearBrush {
            p0: Point { x: 0.0, y: 0.0 },
            p1: Point { x: 1.0, y: 0.0 },
            stops: vec![stop(0.0, RED), stop(1.0, BLUE)],
            spread: GradientSpread::Pad,
        });
        let drawn = draw(vec![
            GlyphPaintStep::PushClip(rect(0.5, 0.0, 1.0, 1.0)),
            fill(linear),
            GlyphPaintStep::PopClip,
        ]);
        assert_eq!(pixel(&drawn, 0.2, 0.5), [0; 4]);
        assert!(near(pixel(&drawn, 0.75, 0.5), [63, 0, 192, 255], 4));
    }

    #[test]
    fn two_circles_that_are_the_same_paint_nothing() {
        for spread in [GradientSpread::Pad, GradientSpread::Repeat] {
            let drawn = draw(vec![fill(GlyphBrush::Radial(RadialBrush {
                c0: Point { x: 0.5, y: 0.5 },
                r0: 0.2,
                c1: Point { x: 0.5, y: 0.5 },
                r1: 0.2,
                stops: vec![stop(0.0, RED), stop(1.0, BLUE)],
                spread,
            }))]);
            assert!(drawn.data.iter().all(|&byte| byte == 0), "{spread:?}");
        }
    }

    /// W3C の Compositing and Blending の式。`d` が下、`s` が上で、どちらも不透明。
    fn blended(mode: BlendMode, d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
        let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
        let set_lum = |c: [f32; 3], l: f32| {
            let c = c.map(|v| v + l - lum(c));
            let l = lum(c);
            let low = c.into_iter().fold(f32::INFINITY, f32::min);
            let high = c.into_iter().fold(f32::NEG_INFINITY, f32::max);
            let c = if low < 0.0 {
                c.map(|v| l + (v - l) * l / (l - low))
            } else {
                c
            };
            if high > 1.0 {
                c.map(|v| l + (v - l) * (1.0 - l) / (high - l))
            } else {
                c
            }
        };
        let sat = |c: [f32; 3]| {
            c.into_iter().fold(f32::NEG_INFINITY, f32::max)
                - c.into_iter().fold(f32::INFINITY, f32::min)
        };
        let set_sat = |c: [f32; 3], to: f32| {
            let low = c.into_iter().fold(f32::INFINITY, f32::min);
            let range = sat(c);
            c.map(|v| {
                if range > 0.0 {
                    (v - low) * to / range
                } else {
                    0.0
                }
            })
        };
        let hard = |d: f32, s: f32| {
            if s <= 0.5 {
                d * 2.0 * s
            } else {
                d + (2.0 * s - 1.0) - d * (2.0 * s - 1.0)
            }
        };
        let each = |f: &dyn Fn(f32, f32) -> f32| [f(d[0], s[0]), f(d[1], s[1]), f(d[2], s[2])];
        match mode {
            BlendMode::Multiply => each(&|d, s| d * s),
            BlendMode::Screen => each(&|d, s| d + s - d * s),
            BlendMode::Overlay => each(&|d, s| hard(s, d)),
            BlendMode::Darken => each(&|d, s| d.min(s)),
            BlendMode::Lighten => each(&|d, s| d.max(s)),
            BlendMode::ColorDodge => each(&|d, s| {
                if d == 0.0 {
                    0.0
                } else if s == 1.0 {
                    1.0
                } else {
                    (d / (1.0 - s)).min(1.0)
                }
            }),
            BlendMode::ColorBurn => each(&|d, s| {
                if d == 1.0 {
                    1.0
                } else if s == 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - d) / s).min(1.0)
                }
            }),
            BlendMode::HardLight => each(&hard),
            BlendMode::SoftLight => each(&|d, s| {
                let g = if d <= 0.25 {
                    ((16.0 * d - 12.0) * d + 4.0) * d
                } else {
                    d.sqrt()
                };
                if s <= 0.5 {
                    d - (1.0 - 2.0 * s) * d * (1.0 - d)
                } else {
                    d + (2.0 * s - 1.0) * (g - d)
                }
            }),
            BlendMode::Difference => each(&|d, s| (d - s).abs()),
            BlendMode::Exclusion => each(&|d, s| d + s - 2.0 * d * s),
            BlendMode::Hue => set_lum(set_sat(s, sat(d)), lum(d)),
            BlendMode::Saturation => set_lum(set_sat(d, sat(s)), lum(d)),
            BlendMode::Color => set_lum(s, lum(d)),
            BlendMode::Luminosity => set_lum(d, lum(s)),
        }
    }

    #[test]
    fn each_composite_puts_the_layer_where_it_says() {
        const D: [u8; 4] = [200, 100, 50, 255];
        const S: [u8; 4] = [50, 150, 250, 255];
        const T: [u8; 4] = [0; 4];
        // 下だけ・上だけ・重なりの 3 か所の色。
        let check = |composite: GlyphComposite, want: [[u8; 4]; 3]| {
            let mut steps = vec![GlyphPaintStep::PushLayer];
            steps.extend(solid(rect(0.0, 0.0, 0.6, 1.0), Color::from(D)));
            steps.push(GlyphPaintStep::PushLayer);
            steps.extend(solid(rect(0.4, 0.0, 1.0, 1.0), Color::from(S)));
            steps.push(GlyphPaintStep::PopLayer(composite));
            steps.push(GlyphPaintStep::PopLayer(GlyphComposite::Over));
            let drawn = draw(steps);
            for (x, want) in [0.2, 0.8, 0.5].into_iter().zip(want) {
                let got = pixel(&drawn, x, 0.5);
                assert!(near(got, want, 3), "{composite:?} at {x}: {got:?} {want:?}");
            }
        };
        check(GlyphComposite::Over, [D, S, S]);
        let sum = [250, 250, 255, 255];
        for (operator, want) in [
            (PorterDuff::Clear, [T, T, T]),
            (PorterDuff::Src, [T, S, S]),
            (PorterDuff::Dest, [D, T, D]),
            (PorterDuff::DestOver, [D, S, D]),
            (PorterDuff::SrcIn, [T, T, S]),
            (PorterDuff::DestIn, [T, T, D]),
            (PorterDuff::SrcOut, [T, S, T]),
            (PorterDuff::DestOut, [D, T, T]),
            (PorterDuff::SrcAtop, [D, T, S]),
            (PorterDuff::DestAtop, [T, S, D]),
            (PorterDuff::Xor, [D, S, T]),
            (PorterDuff::Plus, [D, S, sum]),
        ] {
            check(GlyphComposite::PorterDuff(operator), want);
        }
        for mode in [
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Overlay,
            BlendMode::Darken,
            BlendMode::Lighten,
            BlendMode::ColorDodge,
            BlendMode::ColorBurn,
            BlendMode::HardLight,
            BlendMode::SoftLight,
            BlendMode::Difference,
            BlendMode::Exclusion,
            BlendMode::Hue,
            BlendMode::Saturation,
            BlendMode::Color,
            BlendMode::Luminosity,
        ] {
            let unit = |c: [u8; 4]| [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0);
            let [r, g, b] = blended(mode, unit(D), unit(S)).map(|v| (v * 255.0).round() as u8);
            check(GlyphComposite::Blend(mode), [D, S, [r, g, b, 255]]);
        }
    }

    #[test]
    fn what_is_painted_stays_within_the_budget() {
        let device = Ts::from_scale(SIZE, SIZE);
        let layers = |n: usize| -> Vec<GlyphPaintStep> {
            std::iter::repeat_with(|| solid(rect(0.0, 0.0, 1.0, 1.0), RED))
                .take(n)
                .flatten()
                .collect()
        };
        // 小さい面は下限まで、中ほどは面の倍まで、大きい面は上限まで。
        for (side, most) in [
            (4, (PAINT_FLOOR / 16) as usize),
            (20, SMALL_PAINT_OVERDRAW as usize),
            (80, (MIN_PAINT_BUDGET / 6400) as usize),
            (1000, MAX_PAINT_OVERDRAW as usize),
            (4000, (MAX_PAINTED_PIXELS / 16_000_000) as usize),
        ] {
            let device = Ts::from_scale(side as f32, side as f32);
            assert_eq!(
                check_cost(&layers(most), device, side, side, side as f32, MAX_ROW_WORK),
                Ok(())
            );
            assert_eq!(
                check_cost(
                    &layers(most + 1),
                    device,
                    side,
                    side,
                    side as f32,
                    MAX_ROW_WORK
                ),
                Err(OverLimit)
            );
        }
        // 生きている層の画素。
        let deep = |n: usize| vec![GlyphPaintStep::PushLayer; n];
        assert_eq!(
            check_cost(&deep(3), device, 4096, 4096, 4096.0, MAX_ROW_WORK),
            Ok(())
        );
        assert_eq!(
            check_cost(&deep(4), device, 4096, 4096, 4096.0, MAX_ROW_WORK),
            Err(OverLimit)
        );
    }

    #[test]
    fn a_box_that_is_empty_or_too_large_is_not_drawn() {
        let paint = |bounds| GlyphPaint::new(Vec::new(), bounds, GlyphPaintFeatures::empty());
        let empty = paint(Rect::new(0.0, 0.0, 0.0, 1.0));
        assert!(matches!(render(&empty, SIZE, Color::BLACK, None), Ok(None)));
        let large = paint(Rect::new(0.0, 0.0, 100.0, 100.0));
        assert!(render(&large, SIZE, Color::BLACK, None).is_err());
        let endless = paint(Rect::new(0.0, 0.0, f32::INFINITY, 1.0));
        assert!(render(&endless, SIZE, Color::BLACK, None).is_err());
    }
}
