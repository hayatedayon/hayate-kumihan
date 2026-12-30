//! 字形を描く手順を作る。単色の字形と、`COLR` の色の層（版 0 と版 1）。版 1 は [`super::colr_v1`] で作る。

use std::collections::{HashMap, HashSet, VecDeque};

use skrifa::color::{Brush, ColorGlyph, ColorGlyphFormat, ColorPainter, CompositeMode};
use skrifa::raw::types::BoundingBox;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};
use swash::scale::outline::Outline;
use swash::scale::ScaleContext;
use swash::zeno::PathData as _;

use super::outline_cost::{Cost, Gate};
use super::{
    color_bitmap, colr_v1, drawn_weight, fake_italic, has_nothing_to_draw, render_font,
    scale_glyph, scaler, FontState, Fonts, GlyphError, GlyphKey, GlyphOutline, RenderFont, Scaled,
};
use crate::display::{EffectsRef, Glyph, GlyphPlacement, Rect, Transform};
use crate::glyph_paint::{GlyphBrush, GlyphPaint, GlyphPaintFeatures, GlyphPaintStep, PaintColor};
use crate::{Color, GlyphFlags};

// 字形 1 つの上限。
/// 版 0 の色の層の数。
pub(super) const MAX_COLOR_LAYERS: usize = 1024;
/// 手順の数。
pub(super) const MAX_PAINT_STEPS: usize = 32_768;
/// 手順の道の命令の合計。
pub(super) const MAX_PAINT_COMMANDS: usize = 262_144;
/// 版 1 の塗りの木を辿る節の数。
pub(super) const MAX_PAINT_VISITS: u64 = 16_384;
/// 版 1 の 1 つの勾配の止まりの数。
pub(super) const MAX_PAINT_STOPS_PER_GRADIENT: usize = 256;
/// 版 1 の字形の止まりの合計。
pub(super) const MAX_PAINT_STOPS: u64 = 4096;
/// 描くときに同時に生きる層と切り抜きの画素のバイト数。
#[cfg(feature = "color-glyphs")]
pub(super) const MAX_LIVE_BYTES: u64 = 256 * 1024 * 1024;
/// 描くときに触る画素の合計は、字形の箱の画素（字の大きさで頭打ちにした箱）のこの倍まで。小さい箱は
/// 下の下限まで通し、どの箱も [`MAX_PAINTED_PIXELS`] を超えない。
#[cfg(feature = "color-glyphs")]
pub(super) const MAX_PAINT_OVERDRAW: u64 = 512;
/// ごく小さい字では、上の倍で足りないことがあるので、箱の画素のこの倍（[`PAINT_FLOOR`] 以上、
/// [`MIN_PAINT_BUDGET`] 以下）までは通す。
#[cfg(feature = "color-glyphs")]
pub(super) const SMALL_PAINT_OVERDRAW: u64 = 1024;
/// 描くときに触ってよい画素の合計の下限。
#[cfg(feature = "color-glyphs")]
pub(super) const MIN_PAINT_BUDGET: u64 = 4_000_000;
/// 箱が何画素でも、これだけは触れる。
#[cfg(feature = "color-glyphs")]
pub(super) const PAINT_FLOOR: u64 = 65_536;
/// 描くときに触る画素の合計。
#[cfg(feature = "color-glyphs")]
pub(super) const MAX_PAINTED_PIXELS: u64 = 1 << 32;
/// 扇形の勾配を 1 周に並べ直したあとの止まりの数。
#[cfg(feature = "color-glyphs")]
pub(super) const MAX_SWEEP_STOPS: usize = 4096;

/// 覚える手順の数の上限。超えたら全部忘れる。
const MAX_PAINT_ENTRIES: usize = 1024;
/// 覚える手順の数と道の命令の合計の上限。超えたら全部忘れる。1 つで超える字形は、それだけを覚える。
const MAX_PAINT_CACHE_COMMANDS: usize = 262_144;

/// 手順の覚えの鍵。大きさと字の色に依らない。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PaintKey {
    pub(super) font_id: fontdb::ID,
    pub(super) glyph_id: u16,
    pub(super) weight: u16,
    pub(super) flags: GlyphFlags,
}

impl PaintKey {
    #[cfg_attr(not(feature = "color-glyphs"), allow(dead_code))]
    pub(super) fn of(key: &GlyphKey) -> Self {
        Self::new(key.font_id, key.glyph_id, key.weight, key.flags)
    }

    /// 手順は em で作るので、ヒンティングの印では分けない。
    pub(super) fn new(font_id: fontdb::ID, glyph_id: u16, weight: u16, flags: GlyphFlags) -> Self {
        Self {
            font_id,
            glyph_id,
            weight,
            flags: GlyphFlags::from_bits_truncate(
                flags.bits() & !GlyphFlags::DISABLE_HINTING.bits(),
            ),
        }
    }
}

type Painted = Result<Option<GlyphPaint>, GlyphError>;

/// 色の字形の手順の覚えと、落とした数。
#[derive(Default)]
pub(super) struct PaintCache {
    paints: HashMap<PaintKey, Painted>,
    /// 覚えた順。あふれたら、古い物から忘れる。
    order: VecDeque<PaintKey>,
    commands: usize,
    /// 字の色で絵が変わる字形。普通の本では空なので、字形の画像を引くときの手間が増えない。
    pub(super) foreground: HashSet<PaintKey>,
    /// 上限を超えて単色にした数。
    pub(super) reduced: usize,
    /// 上限を超えて、単色でも出せなかった数。
    pub(super) refused: usize,
}

impl PaintCache {
    pub(super) fn clear(&mut self) {
        self.paints.clear();
        self.order.clear();
        self.commands = 0;
        self.foreground.clear();
    }

    /// 手順を、覚えの場所ごと手放して、空にする。落とした数は残す。
    pub(super) fn release(&mut self) -> Self {
        let kept = Self {
            reduced: self.reduced,
            refused: self.refused,
            ..Self::default()
        };
        std::mem::replace(self, kept)
    }

    pub(super) fn forget_fonts(&mut self, gone: &[fontdb::ID]) {
        self.paints.retain(|key, _| !gone.contains(&key.font_id));
        self.foreground.retain(|key| !gone.contains(&key.font_id));
        self.order.retain(|key| !gone.contains(&key.font_id));
        self.commands = self.paints.values().map(commands_of).sum();
    }

    fn insert(&mut self, key: PaintKey, painted: Painted) {
        let commands = commands_of(&painted);
        // 1 つで合計を超える手順は、ほかを全部忘れて、それだけを覚える。作り直す手間の方が重い。
        while self.paints.len() >= MAX_PAINT_ENTRIES
            || self.commands + commands > MAX_PAINT_CACHE_COMMANDS
        {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(gone) = self.paints.remove(&old) {
                self.commands -= commands_of(&gone);
            }
        }
        self.commands += commands;
        self.order.push_back(key);
        if let Some(replaced) = self.paints.insert(key, painted) {
            self.commands -= commands_of(&replaced);
        }
    }
}

fn stops_of(brush: &GlyphBrush) -> usize {
    match brush {
        GlyphBrush::Solid(_) => 0,
        GlyphBrush::Linear(brush) => brush.stops.len(),
        GlyphBrush::Radial(brush) => brush.stops.len(),
        GlyphBrush::Sweep(brush) => brush.stops.len(),
    }
}

/// 覚えの重さ。手順の数、道の命令の数、勾配の止まりの数の合計。
fn commands_of(painted: &Painted) -> usize {
    let Ok(Some(paint)) = painted else {
        return 0;
    };
    paint
        .steps()
        .iter()
        .map(|step| match step {
            GlyphPaintStep::PushClip(outline) => outline.commands().len(),
            GlyphPaintStep::Fill { brush, .. } => 1 + stops_of(brush),
            _ => 1,
        })
        .sum()
}

/// この字形の色の層。無ければ `None`。
fn color_layers(font: &RenderFont, glyph_id: u16) -> Option<(FontRef<'_>, ColorGlyph<'_>)> {
    if !font.colr {
        return None;
    }
    let face = FontRef::from_index(font.font.data(), font.index).ok()?;
    let glyph = GlyphId::new(u32::from(glyph_id));
    let color = face
        .color_glyphs()
        .get_with_format(glyph, ColorGlyphFormat::ColrV0)?;
    Some((face, color))
}

/// この字形を色の層で描くか。
pub(super) fn has_color_layers(font: &RenderFont, glyph_id: u16) -> bool {
    font.colr
        && (FontRef::from_index(font.font.data(), font.index)
            .is_ok_and(|face| colr_v1::has_paint(&face, glyph_id))
            || color_layers(font, glyph_id).is_some())
}

/// この字形に版 0 の色の層があるか。
pub(super) fn has_layers_v0(font: &RenderFont, glyph_id: u16) -> bool {
    color_layers(font, glyph_id).is_some()
}

/// 色の層の字形の手順。覚えてあれば、それを返す。
pub(super) fn color_paint(
    context: &mut ScaleContext,
    outline: &mut Outline,
    cache: &mut PaintCache,
    font: &RenderFont,
    key: PaintKey,
    gate: &mut Gate<'_>,
) -> Painted {
    if let Some(painted) = cache.paints.get(&key) {
        return painted.clone();
    }
    // 版 1 があれば、版 0 より先に使う。
    let built = match painted_v1(context, outline, font, key, gate) {
        // 版 1 を断ったら、版 0 の色の層があるか見る。
        Some(Layered::OverLimit) => match layered(context, outline, font, key, gate) {
            older @ Layered::Paint(_) => older,
            _ => Layered::OverLimit,
        },
        Some(built) => built,
        None => layered(context, outline, font, key, gate),
    };
    let painted = match built {
        Layered::Paint(paint) => Ok(paint),
        // 層が読めない・何も描かない字形は、自分の輪郭があれば単色にする。上限ではないので数えない。
        Layered::Failed => match plain(context, outline, font, key, gate) {
            Ok(Some(paint)) => Ok(Some(reduced(&paint))),
            // 輪郭が上限を超える字形は、理由を分けて返す。
            Err(GlyphError::TooLarge) => Err(GlyphError::TooLarge),
            _ => Err(GlyphError::Failed),
        },
        Layered::OverLimit => match plain(context, outline, font, key, gate) {
            Ok(Some(paint)) => {
                cache.reduced += 1;
                Ok(Some(reduced(&paint)))
            }
            _ => {
                cache.refused += 1;
                Err(GlyphError::TooLarge)
            }
        },
    };
    // 途中でやめた字形は、覚えない。
    if gate.stopped() {
        return Err(GlyphError::Cancelled);
    }
    cache.insert(key, painted.clone());
    painted
}

/// 版 1 の手順が描く手間の上限を超えた字形の、版 0 の色の層。版 1 の無い字形は、
/// [`color_paint`] が版 0 を返しているので `None`。
pub(super) fn older_layers(
    context: &mut ScaleContext,
    outline: &mut Outline,
    font: &RenderFont,
    key: PaintKey,
    gate: &mut Gate<'_>,
) -> Option<GlyphPaint> {
    let face = FontRef::from_index(font.font.data(), font.index).ok()?;
    if !colr_v1::has_paint(&face, key.glyph_id) {
        return None;
    }
    match layered(context, outline, font, key, gate) {
        Layered::Paint(paint) => paint,
        _ => None,
    }
}

/// 色を出せなかった印を立てた手順。
fn reduced(paint: &GlyphPaint) -> GlyphPaint {
    let mut features = paint.features();
    features.insert(GlyphPaintFeatures::REDUCED);
    GlyphPaint::new(paint.steps().to_vec(), paint.bounds(), features)
}

enum Layered {
    Paint(Option<GlyphPaint>),
    OverLimit,
    Failed,
}

/// 版 0 の色の層の、字形の番号と色の番号を集める。
#[derive(Default)]
struct Layers {
    found: Vec<(u16, u16)>,
    over: bool,
}

impl ColorPainter for Layers {
    fn fill_glyph(
        &mut self,
        glyph_id: GlyphId,
        _brush_transform: Option<skrifa::color::Transform>,
        brush: Brush<'_>,
    ) {
        let (Ok(glyph), Brush::Solid { palette_index, .. }) =
            (u16::try_from(glyph_id.to_u32()), brush)
        else {
            return;
        };
        if self.found.len() < MAX_COLOR_LAYERS {
            self.found.push((glyph, palette_index));
        } else {
            self.over = true;
        }
    }

    fn push_transform(&mut self, _: skrifa::color::Transform) {}
    fn pop_transform(&mut self) {}
    fn push_clip_glyph(&mut self, _: GlyphId) {}
    fn push_clip_box(&mut self, _: BoundingBox<f32>) {}
    fn pop_clip(&mut self) {}
    fn fill(&mut self, _: Brush<'_>) {}
    fn push_layer(&mut self, _: CompositeMode) {}
}

/// 版 1 の塗りを手順にする。版 1 が無ければ `None`。
fn painted_v1(
    context: &mut ScaleContext,
    buffer: &mut Outline,
    font: &RenderFont,
    key: PaintKey,
    gate: &mut Gate<'_>,
) -> Option<Layered> {
    let face = FontRef::from_index(font.font.data(), font.index).ok()?;
    if !colr_v1::has_paint(&face, key.glyph_id) {
        return None;
    }
    let em = em_of(font)?;
    let glyph_key = em_key(key, em);
    let scaler = scaler(context, font.font_ref(), &glyph_key);
    let italic = key.flags.contains(GlyphFlags::FAKE_ITALIC);
    Some(
        match colr_v1::paint(
            &face,
            key.glyph_id,
            key.weight,
            italic,
            em,
            scaler,
            buffer,
            gate,
        ) {
            Ok(Some(paint)) => Layered::Paint(Some(paint)),
            // 塗りがあるのに何も描かない字形は、空白ではなく失敗。
            Ok(None) => Layered::Failed,
            Err(colr_v1::Refused) => Layered::OverLimit,
        },
    )
}

/// 版 0 の色の層を、層ごとの 3 つの手順にする。
fn layered(
    context: &mut ScaleContext,
    buffer: &mut Outline,
    font: &RenderFont,
    key: PaintKey,
    gate: &mut Gate<'_>,
) -> Layered {
    let Some((face, color)) = color_layers(font, key.glyph_id) else {
        return Layered::Failed;
    };
    let mut layers = Layers::default();
    if color
        .paint(skrifa::instance::LocationRef::default(), &mut layers)
        .is_err()
    {
        return Layered::Failed;
    }
    if layers.over {
        return Layered::OverLimit;
    }
    let Some(em) = em_of(font) else {
        return Layered::Failed;
    };
    let palettes = face.color_palettes();
    let palette = palettes.get(0);
    let mut steps = Vec::with_capacity(layers.found.len() * 3);
    let mut features = GlyphPaintFeatures::empty();
    let mut extent: Option<[f32; 4]> = None;
    let mut commands = 0;
    let glyph_key = em_key(key, em);
    let mut scaler = scaler(context, font.font_ref(), &glyph_key);
    // 層の字形をたどる手間は、足して 1 字形の上限に収める。
    let mut total = Cost::default();
    for (glyph, palette_index) in layers.found {
        total = match gate.glyph(glyph).map(|cost| total.add(cost)) {
            Ok(Some(total)) => total,
            Ok(None) | Err(GlyphError::TooLarge) => return Layered::OverLimit,
            Err(_) => return Layered::Failed,
        };
        if !scaler.scale_outline_into(glyph, buffer) {
            continue;
        }
        if key.flags.contains(GlyphFlags::FAKE_ITALIC) {
            buffer.transform(&fake_italic());
        }
        let outline = match GlyphOutline::from_commands(buffer.path().commands(), em) {
            Ok(Some(outline)) => outline,
            Ok(None) => continue,
            Err(GlyphError::TooLarge) => return Layered::OverLimit,
            Err(_) => return Layered::Failed,
        };
        commands += outline.commands().len();
        if commands > MAX_PAINT_COMMANDS {
            return Layered::OverLimit;
        }
        let ink = outline.bounds();
        let ink = [ink.x, ink.y, ink.x + ink.width, ink.y + ink.height];
        extent = Some(extent.map_or(ink, |all| {
            [
                all[0].min(ink[0]),
                all[1].min(ink[1]),
                all[2].max(ink[2]),
                all[3].max(ink[3]),
            ]
        }));
        // 色の番号 0xFFFF は字の色。パレットの外の番号も字の色にする。
        let color = palette
            .as_ref()
            .and_then(|p| p.colors().get(usize::from(palette_index)))
            .map(|c| PaintColor::Color(Color::rgba(c.red, c.green, c.blue, c.alpha)));
        let color = color.unwrap_or_else(|| {
            features.insert(GlyphPaintFeatures::FOREGROUND);
            PaintColor::Foreground { alpha: 1.0 }
        });
        steps.push(GlyphPaintStep::PushClip(outline));
        steps.push(GlyphPaintStep::Fill {
            brush: GlyphBrush::Solid(color),
            transform: Transform::identity(),
        });
        steps.push(GlyphPaintStep::PopClip);
    }
    // 層があるのにどの層も何も描かない字形は、空白ではなく失敗。
    let Some([left, top, right, bottom]) = extent else {
        return Layered::Failed;
    };
    Layered::Paint(Some(GlyphPaint::new(
        steps,
        Rect::new(left, top, right - left, bottom - top),
        features,
    )))
}

/// 1 em の字体の単位の数。この大きさで輪郭を作ると、丸めの無い座標が取れる。
pub(super) fn em_of(font: &RenderFont) -> Option<f32> {
    let em = f32::from(font.font_ref().metrics(&[]).units_per_em);
    (em > 0.0).then_some(em)
}

/// 丸めの無い輪郭を作るための鍵。
pub(super) fn em_key(key: PaintKey, em: f32) -> GlyphKey {
    GlyphKey {
        font_id: key.font_id,
        glyph_id: key.glyph_id,
        size_bits: em.to_bits(),
        weight: key.weight,
        flags: GlyphFlags::from_bits_truncate(
            key.flags.bits() | GlyphFlags::DISABLE_HINTING.bits(),
        ),
        foreground: None,
        stroke: 0,
    }
}

/// 単色の字形の輪郭。色のビットマップや色の層の輪郭しか無い字形は `NoOutline`。
pub(super) fn plain_outline(
    context: &mut ScaleContext,
    buffer: &mut Outline,
    font: &RenderFont,
    key: PaintKey,
    gate: &mut Gate<'_>,
) -> Result<Option<GlyphOutline>, GlyphError> {
    let Some(em) = em_of(font) else {
        return Err(GlyphError::Failed);
    };
    let key = em_key(key, em);
    if color_bitmap::has_bitmap(font.font.data(), font.index, key.glyph_id) {
        return Err(GlyphError::NoOutline);
    }
    match scale_glyph(context, buffer, font, &key, gate)? {
        // 描く命令が無いだけなら、空白のような字形。
        Some(Scaled::Plain) => GlyphOutline::from_commands(buffer.path().commands(), em),
        Some(Scaled::Layers) => Err(GlyphError::NoOutline),
        None if has_nothing_to_draw(font, &key) => Ok(None),
        None => Err(GlyphError::Failed),
    }
}

/// 単色の字形の 3 つの手順。色のビットマップは見ない（色の層を持つ字形の落とし先にも使う）。
fn plain(
    context: &mut ScaleContext,
    buffer: &mut Outline,
    font: &RenderFont,
    key: PaintKey,
    gate: &mut Gate<'_>,
) -> Painted {
    let Some(em) = em_of(font) else {
        return Err(GlyphError::Failed);
    };
    let glyph_key = em_key(key, em);
    let outline = match scale_glyph(context, buffer, font, &glyph_key, gate)? {
        Some(Scaled::Plain) => GlyphOutline::from_commands(buffer.path().commands(), em)?,
        Some(Scaled::Layers) => return Err(GlyphError::NoOutline),
        None if has_nothing_to_draw(font, &glyph_key) => None,
        None => return Err(GlyphError::Failed),
    };
    Ok(outline.map(one_color))
}

fn one_color(outline: GlyphOutline) -> GlyphPaint {
    let bounds = outline.bounds();
    let mut features = GlyphPaintFeatures::empty();
    features.insert(GlyphPaintFeatures::FOREGROUND);
    GlyphPaint::new(
        vec![
            GlyphPaintStep::PushClip(outline),
            GlyphPaintStep::Fill {
                brush: GlyphBrush::Solid(PaintColor::Foreground { alpha: 1.0 }),
                transform: Transform::identity(),
            },
            GlyphPaintStep::PopClip,
        ],
        bounds,
        features,
    )
}

impl Fonts {
    /// How a glyph is painted, as clips and fills in ems, for a renderer that
    /// draws vectors. Put it on the page with
    /// [`Glyph::paint_transform`]. The [module](crate::glyph_paint)
    /// says how to draw the steps.
    ///
    /// Every glyph that has an outline or colour layers gives steps: a
    /// one-colour glyph gives three. The colour layers are those of the `COLR`
    /// table (versions 0 and 1), in the first palette of the font.
    ///
    /// Returns `Ok(None)` when there is nothing to draw (a space).
    ///
    /// A glyph whose colour layers are over a limit (1,024 layers of version
    /// 0, 32,768 steps, 262,144 commands of paths, or a paint graph that is
    /// too deep or too large) gives the steps of its layers of version 0 when it
    /// is a glyph of version 1 that has them too and they are within the limits,
    /// and otherwise those of its one-colour outline, with
    /// [`GlyphPaintFeatures::REDUCED`] set. So does a glyph whose colour layers
    /// cannot be read or draw nothing, when it has an outline of its own.
    ///
    /// # Errors
    ///
    /// [`GlyphError::NoOutline`] for a glyph drawn from a bitmap: draw it with
    /// [`Fonts::glyph_image`] instead. [`GlyphError::UnknownFont`] when the
    /// font is not in these `Fonts`, [`GlyphError::TooLarge`] when the glyph
    /// is over a limit and has no one-colour outline, and
    /// [`GlyphError::Failed`] when the font could not give the glyph.
    ///
    /// [`GlyphPaintFeatures::REDUCED`]: crate::glyph_paint::GlyphPaintFeatures::REDUCED
    pub fn glyph_paint(&self, glyph: Glyph<'_>) -> Result<Option<GlyphPaint>, GlyphError> {
        let glyph = glyph.placement();
        // 本が選んだ字形の番号と太さを字体のコードに渡すので、パニックは字形の失敗にする。
        crate::book::guarded(
            || Err(GlyphError::Failed),
            || self.glyph_paint_unguarded(glyph),
        )
    }

    fn glyph_paint_unguarded<E: EffectsRef>(
        &self,
        glyph: &GlyphPlacement<E>,
    ) -> Result<Option<GlyphPaint>, GlyphError> {
        // 持ち手は、ロックより後に落ちるように先に置く（落ちるときに同じロックを取る）。
        let held;
        let mut state = self.lock();
        held = state.held(glyph.font_id.0);
        let FontState {
            system,
            scaling,
            render_fonts,
            paints,
            ..
        } = &mut *state;
        #[cfg(test)]
        crate::book::fault::check("glyph_paint");
        let Some(font) = render_font(system, render_fonts, held.as_deref(), glyph.font_id.0)?
        else {
            return Err(GlyphError::Failed);
        };
        // 手順は、字形の画像と同じ太さで覚える。
        let weight = drawn_weight(Some(font), glyph);
        let key = PaintKey::new(glyph.font_id.0, glyph.glyph_id, weight, glyph.flags());
        let never = || false;
        let mut gate = Gate::new(&mut scaling.costs, font, key.font_id, weight, &never);
        if has_color_layers(font, key.glyph_id) {
            return color_paint(
                &mut scaling.context,
                &mut scaling.outline,
                paints,
                font,
                key,
                &mut gate,
            );
        }
        let outline = plain_outline(
            &mut scaling.context,
            &mut scaling.outline,
            font,
            key,
            &mut gate,
        )?;
        Ok(outline.map(one_color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::DisplayItem;
    use crate::{Book, Engine, FontId, GlyphImageKind, LayoutSettings};

    const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
    const COLOR: &[u8] = include_bytes!("../../tests/fonts/HayateTestColor.ttf");
    const LAYERS: &[u8] = include_bytes!("../../tests/fonts/HayateTestColorLayers.ttf");
    const BITMAP: &[u8] = include_bytes!("../../tests/fonts/HayateTestBitmapPng.ttf");
    const PAINT: &[u8] = include_bytes!("../../tests/fonts/HayateTestColorPaint.ttf");
    #[cfg(feature = "color-glyphs")]
    const VARIED: &[u8] = include_bytes!("../../tests/fonts/HayateTestColorVar.ttf");

    fn glyphs(font: &[u8], html: &str) -> (Engine, Vec<GlyphPlacement>) {
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(font)
            .unwrap()
            .families
            .remove(0);
        let settings = LayoutSettings {
            font_family: family,
            font_size: 40.0,
            ..LayoutSettings::default()
        };
        let book = Book::from_html(html, "t").unwrap();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let glyphs = pages
            .iter()
            .flat_map(|page| page.items.iter())
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.clone()),
                _ => None,
            })
            .collect();
        (engine, glyphs)
    }

    fn one(font: &[u8], ch: char) -> (Engine, GlyphPlacement) {
        let (engine, glyphs) = glyphs(font, &format!("<p>{ch}</p>"));
        (engine, glyphs[0].clone())
    }

    fn colors(paint: &GlyphPaint) -> Vec<PaintColor> {
        paint
            .steps()
            .iter()
            .filter_map(|step| match step {
                GlyphPaintStep::Fill {
                    brush: GlyphBrush::Solid(color),
                    ..
                } => Some(*color),
                _ => None,
            })
            .collect()
    }

    /// 手順の列の約束。開け閉めが釣り合い、墨が `bounds` に収まる。
    fn assert_well_formed(paint: &GlyphPaint) {
        let (mut clips, mut layers) = (0i32, 0i32);
        let bounds = paint.bounds();
        for step in paint.steps() {
            match step {
                GlyphPaintStep::PushClip(outline) => {
                    // 中の切り抜きは、外の切り抜き（字体の箱）からはみ出してよい。
                    if clips == 0 {
                        let ink = outline.bounds();
                        assert!(ink.x >= bounds.x - 1e-4 && ink.y >= bounds.y - 1e-4);
                        assert!(ink.x + ink.width <= bounds.x + bounds.width + 1e-4);
                        assert!(ink.y + ink.height <= bounds.y + bounds.height + 1e-4);
                    }
                    clips += 1;
                }
                GlyphPaintStep::PopClip => clips -= 1,
                GlyphPaintStep::PushLayer => layers += 1,
                GlyphPaintStep::PopLayer(_) => layers -= 1,
                GlyphPaintStep::Fill { .. } => {}
            }
            assert!(clips >= 0 && layers >= 0);
        }
        assert_eq!((clips, layers), (0, 0));
    }

    #[test]
    fn a_one_colour_glyph_is_three_steps_around_its_outline() {
        let (engine, glyph) = one(SERIF, '永');
        let fonts = engine.fonts();
        let paint = fonts
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        let outline = fonts
            .glyph_outline(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert_eq!(paint.steps().len(), 3);
        assert_eq!(paint.steps()[0], GlyphPaintStep::PushClip(outline.clone()));
        assert_eq!(colors(&paint), [PaintColor::Foreground { alpha: 1.0 }]);
        assert!(paint.uses_foreground());
        assert_eq!(paint.bounds(), outline.bounds());
        assert_eq!(
            glyph.paint_transform(&paint),
            glyph.outline_transform(&outline)
        );
        assert_well_formed(&paint);
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn colour_layers_are_a_clip_and_a_fill_each_in_the_colours_of_the_font() {
        let (engine, glyph) = one(COLOR, '\u{1F600}');
        let fonts = engine.fonts();
        let paint = fonts
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert_eq!(paint.steps().len(), 6);
        assert_eq!(
            colors(&paint),
            [
                PaintColor::Color(Color::rgba(230, 51, 26, 255)),
                PaintColor::Color(Color::rgba(26, 76, 230, 204)),
            ]
        );
        assert!(!paint.uses_foreground());
        assert_well_formed(&paint);
        // 大きさに依らない。
        let mut large = glyph.clone();
        large.font_size = 4000.0;
        assert_eq!(
            fonts
                .glyph_paint(crate::Glyph::new(&large))
                .unwrap()
                .unwrap(),
            paint
        );
        assert_eq!(
            fonts.glyph_outline(crate::Glyph::new(&glyph)),
            Err(GlyphError::NoOutline)
        );
        let image = fonts
            .glyph_image(crate::Glyph::new(&glyph), 2.0)
            .unwrap()
            .unwrap();
        assert_eq!(image.kind, GlyphImageKind::Color);
        // 透明度を掛けていない: 星だけの半透明の画素も、星の色のまま。
        assert!(image.data().as_chunks::<4>().0.iter().any(|p| p
            .iter()
            .zip([26, 76, 230, 204])
            .all(|(a, b)| a.abs_diff(b) <= 1)));
    }

    /// 色の層の縁の濃さは、同じ輪郭を、ふだんの字と同じ道具（zeno）で塗った濃さになる。
    #[cfg(feature = "color-glyphs")]
    #[test]
    fn the_edge_of_a_layer_is_as_dense_as_zeno_fills_the_same_outline() {
        use crate::fonts::PathCommand;
        use swash::zeno::{Command, Mask, Vector};

        let (engine, glyph) = one(LAYERS, '\u{1F608}');
        let (_, plain) = one(LAYERS, '\u{25CB}');
        let mut plain_glyph = glyph.clone();
        plain_glyph.glyph_id = plain.glyph_id;
        let fonts = engine.fonts();
        let outline = fonts
            .glyph_outline(crate::Glyph::new(&plain_glyph))
            .unwrap()
            .unwrap();
        for scale in [0.2, 0.33, 1.0, 2.5, 10.0] {
            let image = fonts
                .glyph_image(crate::Glyph::new(&glyph), scale)
                .unwrap()
                .unwrap();
            let size = 40.0 * scale;
            let at = |p: crate::Point| {
                Vector::new(
                    p.x * size - image.left as f32,
                    p.y * size + image.top as f32,
                )
            };
            let path: Vec<Command> = outline
                .commands()
                .iter()
                .map(|command| match *command {
                    PathCommand::MoveTo(a) => Command::MoveTo(at(a)),
                    PathCommand::LineTo(a) => Command::LineTo(at(a)),
                    PathCommand::QuadTo(a, b) => Command::QuadTo(at(a), at(b)),
                    PathCommand::CurveTo(a, b, c) => Command::CurveTo(at(a), at(b), at(c)),
                    PathCommand::Close => Command::Close,
                })
                .collect();
            let mut coverage = vec![0; (image.width * image.height) as usize];
            Mask::new(&path[..])
                .size(image.width, image.height)
                .render_into(&mut coverage, None);
            let alphas = image.data().as_chunks::<4>().0.iter().map(|p| p[3]);
            let most = alphas.zip(&coverage).map(|(a, &b)| a.abs_diff(b)).max();
            assert!(coverage.iter().any(|&c| c > 64), "{scale}");
            assert!(most.is_some_and(|most| most <= 1), "{scale}: {most:?}");
        }
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_layer_in_the_colour_of_the_text_follows_it_and_others_are_drawn_once() {
        let (engine, glyph) = one(LAYERS, '\u{1F600}');
        let fonts = engine.fonts();
        let paint = fonts
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert!(paint.uses_foreground());
        assert_eq!(colors(&paint)[0], PaintColor::Foreground { alpha: 1.0 });
        let in_color = |color: Color| {
            let mut glyph = glyph.clone();
            glyph.color = color;
            fonts
                .glyph_image(crate::Glyph::new(&glyph), 1.0)
                .unwrap()
                .unwrap()
        };
        let green = in_color(Color::rgb(0, 200, 0));
        let black = in_color(Color::BLACK);
        assert_ne!(green.data(), black.data());
        assert!(green.data().as_chunks::<4>().0.contains(&[0, 200, 0, 255]));
        assert_eq!(in_color(Color::rgb(0, 200, 0)).data(), green.data());
        let set = GlyphPaintFeatures::FOREGROUND | GlyphPaintFeatures::GRADIENT;
        assert!(set.contains(GlyphPaintFeatures::GRADIENT) && !set.is_empty());
        assert!(GlyphPaintFeatures::empty().is_empty());
        // 字の色を使わない色の字形は、色が違っても同じ 1 つの絵。
        let (engine, glyph) = one(COLOR, '\u{1F600}');
        let fonts = engine.fonts();
        for red in 0..8 {
            let mut glyph = glyph.clone();
            glyph.color = Color::rgb(red, 0, 0);
            fonts
                .glyph_image(crate::Glyph::new(&glyph), 1.0)
                .unwrap()
                .unwrap();
        }
        assert_eq!(engine.stats().glyph_cache_images, 1);
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_glyph_over_a_limit_is_drawn_in_one_colour() {
        // 層の数の上限ちょうどは色の手順。
        let (engine, glyph) = one(LAYERS, '\u{1F605}');
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert_eq!(paint.steps().len(), 3 * MAX_COLOR_LAYERS);
        assert!(!paint.features().contains(GlyphPaintFeatures::REDUCED));
        // 1 つ超えると、単色の 3 手順。
        let (engine, glyph) = one(LAYERS, '\u{1F601}');
        let fonts = engine.fonts();
        let paint = fonts
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert_eq!(paint.steps().len(), 3);
        assert!(paint.features().contains(GlyphPaintFeatures::REDUCED));
        let image = fonts
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .unwrap()
            .unwrap();
        assert_eq!(image.kind, GlyphImageKind::Mask);
        assert_eq!(engine.stats().reduced_color_glyphs, 1);
        // 塗る画素の上限を超える大きさでは、単色の絵。手順は色のまま。小さい字は色で描く。
        let (engine, glyph) = one(LAYERS, '\u{1F604}');
        let fonts = engine.fonts();
        assert_eq!(
            fonts
                .glyph_paint(crate::Glyph::new(&glyph))
                .unwrap()
                .unwrap()
                .steps()
                .len(),
            1800
        );
        let image = fonts
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .unwrap()
            .unwrap();
        assert_eq!(image.kind, GlyphImageKind::Color);
        let image = fonts
            .glyph_image(crate::Glyph::new(&glyph), 20.0)
            .unwrap()
            .unwrap();
        assert_eq!(image.kind, GlyphImageKind::Mask);
        assert_eq!(engine.stats().reduced_color_glyphs, 1);
        assert_eq!(engine.stats().refused_color_glyphs, 0);
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn layers_that_are_blank_or_unreadable_give_way_to_the_glyphs_own_outline() {
        for ch in ['\u{1F606}', '\u{1F607}'] {
            let (engine, glyph) = one(LAYERS, ch);
            let fonts = engine.fonts();
            let paint = fonts
                .glyph_paint(crate::Glyph::new(&glyph))
                .unwrap()
                .unwrap();
            assert_eq!(paint.steps().len(), 3, "{ch}");
            assert!(paint.features().contains(GlyphPaintFeatures::REDUCED));
            let image = fonts
                .glyph_image(crate::Glyph::new(&glyph), 1.0)
                .unwrap()
                .unwrap();
            assert_eq!(image.kind, GlyphImageKind::Mask);
            // 上限ではないので、数えない。
            assert_eq!(engine.stats().reduced_color_glyphs, 0);
        }
    }

    /// 太さの軸の端で止まりが 1 か所に集まる pad の勾配も、色の絵で描ける。
    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_gradient_whose_stops_meet_at_another_weight_is_still_drawn() {
        let drawn = |weight: u32| {
            let html = format!("<p style=\"font-weight:{weight}\">\u{1F600}</p>");
            let (engine, found) = glyphs(VARIED, &html);
            let image = engine
                .fonts()
                .glyph_image(crate::Glyph::new(&found[0]), 1.0)
                .unwrap()
                .unwrap();
            assert_eq!(image.kind, GlyphImageKind::Color, "{weight}");
            assert_eq!(engine.stats().reduced_color_glyphs, 0, "{weight}");
            image.data().to_vec()
        };
        assert_ne!(drawn(400), drawn(900));
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_line_follows_whether_the_fill_is_one_colour() {
        let lined = |ch: char| {
            let html = format!("<p style=\"-webkit-text-stroke:1px red\">{ch}</p>");
            let (engine, found) = glyphs(LAYERS, &html);
            (engine, found[0].clone())
        };
        // 色の絵で塗る字形には引かない。
        let (engine, glyph) = lined('\u{1F600}');
        assert_eq!(
            engine
                .fonts()
                .glyph_stroke_image(crate::Glyph::new(&glyph), 1.0),
            Err(GlyphError::NoOutline)
        );
        // 層があっても、単色の絵になる字形には引く。上限を超えて単色になる大きさも同じ。
        for (ch, scale) in [('\u{1F606}', 1.0), ('\u{1F604}', 20.0)] {
            let (engine, glyph) = lined(ch);
            let line = engine
                .fonts()
                .glyph_stroke_image(crate::Glyph::new(&glyph), scale);
            assert!(matches!(line, Ok(Some(_))), "{ch}: {line:?}");
            // 数は塗りを描くときにだけ増える。
            assert_eq!(engine.stats().reduced_color_glyphs, 0);
            assert_eq!(engine.stats().refused_color_glyphs, 0);
        }
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_glyph_over_a_limit_without_an_outline_and_a_blank_one_fail() {
        let (engine, glyph) = one(LAYERS, '\u{1F602}');
        let fonts = engine.fonts();
        assert_eq!(
            fonts.glyph_paint(crate::Glyph::new(&glyph)),
            Err(GlyphError::TooLarge)
        );
        assert_eq!(
            fonts.glyph_image(crate::Glyph::new(&glyph), 1.0),
            Err(GlyphError::TooLarge)
        );
        assert_eq!(engine.stats().refused_color_glyphs, 1);
        let (engine, glyph) = one(LAYERS, '\u{1F603}');
        let fonts = engine.fonts();
        assert_eq!(
            fonts.glyph_paint(crate::Glyph::new(&glyph)),
            Err(GlyphError::Failed)
        );
        assert_eq!(
            fonts.glyph_image(crate::Glyph::new(&glyph), 1.0),
            Err(GlyphError::Failed)
        );
    }

    fn gradient_stops(paint: &GlyphPaint) -> Vec<&[crate::glyph_paint::ColorStop]> {
        paint
            .steps()
            .iter()
            .filter_map(|step| match step {
                GlyphPaintStep::Fill { brush, .. } => match brush {
                    GlyphBrush::Solid(_) => None,
                    GlyphBrush::Linear(b) => Some(&b.stops[..]),
                    GlyphBrush::Radial(b) => Some(&b.stops[..]),
                    GlyphBrush::Sweep(b) => Some(&b.stops[..]),
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn version_1_graphs_become_steps_whose_stops_start_at_0_and_end_at_1() {
        for (ch, gradients) in ('\u{1F600}'..='\u{1F607}').zip([1, 1, 1, 0, 1, 1, 1, 1]) {
            let (engine, glyph) = one(PAINT, ch);
            let fonts = engine.fonts();
            let paint = fonts
                .glyph_paint(crate::Glyph::new(&glyph))
                .unwrap()
                .unwrap();
            assert_well_formed(&paint);
            assert!(
                !paint.features().contains(GlyphPaintFeatures::REDUCED),
                "{ch:?}"
            );
            let found = gradient_stops(&paint);
            assert_eq!(found.len(), gradients, "{ch:?}");
            for stops in found {
                assert_eq!(stops.first().map(|s| s.offset), Some(0.0), "{ch:?}");
                assert_eq!(stops.last().map(|s| s.offset), Some(1.0), "{ch:?}");
            }
            assert!(
                fonts
                    .glyph_image(crate::Glyph::new(&glyph), 1.0)
                    .unwrap()
                    .is_some(),
                "{ch:?}"
            );
        }
    }

    #[test]
    fn a_path_used_as_a_clip_many_times_is_built_once() {
        use crate::fonts::colr_v1::BUILDS;
        // 線にならない字形を 200 回切り抜きにしてから、丸を 1 回描く。
        let (engine, glyph) = one(PAINT, '\u{1F60E}');
        BUILDS.with(|b| b.set((0, 0)));
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert!(!paint.features().contains(GlyphPaintFeatures::REDUCED));
        assert_eq!(paint.steps().len(), 3);
        let (count, spent) = BUILDS.with(std::cell::Cell::get);
        assert_eq!(count, 2);
        // 描かない道の命令も数える。
        assert!(spent > 2 * 64);
    }

    #[test]
    fn a_refused_version_1_glyph_is_drawn_from_its_version_0_layers() {
        // 辿る手間で断る字形は、手順も版 0。
        let (engine, glyph) = one(PAINT, '\u{1F60F}');
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert!(!paint.features().contains(GlyphPaintFeatures::REDUCED));
        assert_eq!(paint.steps().len(), 3);
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_version_1_glyph_too_slow_to_fill_is_drawn_from_its_version_0_layers() {
        // 描く手間で断る字形は、画像を版 0 から作る。
        let (engine, glyph) = one(PAINT, '\u{1F610}');
        for _ in 0..2 {
            let image = engine
                .fonts()
                .glyph_image(crate::Glyph::new(&glyph), 5.0)
                .unwrap()
                .unwrap();
            assert_eq!(image.kind, GlyphImageKind::Color);
        }
        assert_eq!(engine.stats().reduced_color_glyphs, 0);
        assert_eq!(engine.stats().refused_color_glyphs, 0);
    }

    #[test]
    fn a_sweep_of_no_width_does_not_take_the_shape_of_a_later_gradient() {
        let (engine, glyph) = one(PAINT, '\u{1F612}');
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        let sweeps: Vec<(f32, f32, usize)> = paint
            .steps()
            .iter()
            .filter_map(|step| match step {
                GlyphPaintStep::Fill {
                    brush: GlyphBrush::Sweep(sweep),
                    ..
                } => Some((sweep.start_deg, sweep.end_deg, sweep.stops.len())),
                _ => None,
            })
            .collect();
        // 1 つ目は幅の無い扇のまま、2 つ目は 2 色の段（止まり 4 つ）。
        assert_eq!(sweeps.len(), 2, "{sweeps:?}");
        assert!(sweeps[0].0 == sweeps[0].1, "{sweeps:?}");
        assert!(sweeps[1].0 < sweeps[1].1 && sweeps[1].2 == 4, "{sweeps:?}");
    }

    #[test]
    fn the_box_of_an_inner_glyph_does_not_bound_the_whole_glyph() {
        let (engine, glyph) = one(PAINT, '\u{1F613}');
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        // 中の箱は 2,048 の em の 100 の幅。後ろの層の星は、その外にも描く。
        assert!(paint.bounds().width > 0.2, "{:?}", paint.bounds());
    }

    #[test]
    fn the_work_a_glyph_may_cost_grows_with_its_size() {
        // 往復する辺が 800 本の字形。
        let (engine, glyph) = one(PAINT, '\u{1F611}');
        let fonts = engine.fonts();
        assert!(fonts
            .glyph_image(crate::Glyph::new(&glyph), 0.25)
            .unwrap()
            .is_some());
        for _ in 0..2 {
            assert_eq!(
                fonts.glyph_image(crate::Glyph::new(&glyph), 4.0),
                Err(GlyphError::TooLarge)
            );
        }
        assert_eq!(engine.stats().refused_glyphs, 1);
    }

    /// 同じ節を何度も指す木は、辿ると指す回数が段ごとに倍になる。下見は節を 1 回だけ数えるので、
    /// すぐ終わる。
    #[test]
    fn graphs_that_are_too_much_to_walk_are_drawn_in_one_colour() {
        for ch in '\u{1F608}'..='\u{1F60C}' {
            let (engine, glyph) = one(PAINT, ch);
            let paint = engine
                .fonts()
                .glyph_paint(crate::Glyph::new(&glyph))
                .unwrap()
                .unwrap();
            assert!(
                paint.features().contains(GlyphPaintFeatures::REDUCED),
                "{ch:?}"
            );
            assert_eq!(paint.steps().len(), 3, "{ch:?}");
            assert_eq!(engine.stats().reduced_color_glyphs, 1, "{ch:?}");
        }
        let (engine, glyph) = one(PAINT, '\u{1F60D}');
        assert_eq!(
            engine.fonts().glyph_paint(crate::Glyph::new(&glyph)),
            Err(GlyphError::TooLarge)
        );
        assert_eq!(engine.stats().refused_color_glyphs, 1);
    }

    /// 字体の切り抜きの箱は、中の切り抜きがすべて収まれば、描くときに省ける形で出る。
    #[cfg(feature = "color-glyphs")]
    #[test]
    fn the_clip_box_of_a_font_costs_no_mask_when_the_clips_are_inside_it() {
        let (engine, glyph) = one(PAINT, '\u{1F600}');
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert_eq!(paint.steps().len(), 5);
        assert_eq!(crate::fonts::draw::without_box(paint.steps()).len(), 3);
        // 中の形を削る箱は残る。
        let (engine, glyph) = one(PAINT, '\u{1F601}');
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert_eq!(paint.steps().len(), 5);
        assert_eq!(crate::fonts::draw::without_box(paint.steps()).len(), 5);
    }

    #[test]
    fn the_paint_cache_forgets_the_oldest_first_and_keeps_one_that_is_over_alone() {
        let key = |glyph| PaintKey::new(fontdb::ID::dummy(), glyph, 400, GlyphFlags::empty());
        let (engine, glyph) = one(COLOR, '\u{1F600}');
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap();
        let weight = commands_of(&Ok(paint.clone()));
        assert!(weight > 0);
        let mut cache = PaintCache::default();
        for id in 0..MAX_PAINT_ENTRIES as u16 + 2 {
            cache.insert(key(id), Ok(None));
        }
        assert_eq!(cache.paints.len(), MAX_PAINT_ENTRIES);
        assert!(!cache.paints.contains_key(&key(1)) && cache.paints.contains_key(&key(2)));
        cache.clear();
        cache.commands = MAX_PAINT_CACHE_COMMANDS;
        cache.insert(key(0), Ok(paint));
        // 数だけが残っていて落とす物が無くても、新しい 1 つは覚える。
        assert_eq!(cache.paints.len(), 1);
        assert_eq!(cache.commands, MAX_PAINT_CACHE_COMMANDS + weight);
    }

    #[cfg(not(feature = "color-glyphs"))]
    #[test]
    fn without_the_feature_a_colour_glyph_is_drawn_from_its_outline() {
        let (engine, glyph) = one(LAYERS, '\u{1F600}');
        let fonts = engine.fonts();
        let image = fonts
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .unwrap()
            .unwrap();
        assert_eq!(image.kind, GlyphImageKind::Mask);
        // 手順は feature に依らない。
        let paint = fonts
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap()
            .unwrap();
        assert_eq!(colors(&paint).len(), 2);
        let (engine, glyph) = one(COLOR, '\u{1F600}');
        assert_eq!(
            engine.fonts().glyph_image(crate::Glyph::new(&glyph), 1.0),
            Err(GlyphError::Failed)
        );
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_colour_glyph_of_a_removed_user_font_is_drawn_while_its_page_is_left() {
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(LAYERS)
            .unwrap()
            .families
            .remove(0);
        let settings = LayoutSettings {
            font_family: family.clone(),
            font_size: 40.0,
            ..LayoutSettings::default()
        };
        let book = Book::from_html("<p>\u{1F600}</p>", "t").unwrap();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let glyph = pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(glyph) => Some(glyph.clone()),
                _ => None,
            })
            .unwrap();
        let paint = engine
            .fonts()
            .glyph_paint(crate::Glyph::new(&glyph))
            .unwrap();
        let image = engine
            .fonts()
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .unwrap()
            .unwrap();
        assert_eq!(image.kind, GlyphImageKind::Color);

        assert!(engine.remove_user_font(&family));
        assert_eq!(
            engine
                .fonts()
                .glyph_paint(crate::Glyph::new(&glyph))
                .unwrap(),
            paint
        );
        let after = engine
            .fonts()
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .unwrap()
            .unwrap();
        assert_eq!(after.data, image.data);
        assert!(matches!(
            engine.fonts().glyph_outline(crate::Glyph::new(&glyph)),
            Err(GlyphError::NoOutline)
        ));

        drop(pages);
        assert!(matches!(
            engine.fonts().glyph_paint(crate::Glyph::new(&glyph)),
            Err(GlyphError::UnknownFont)
        ));
        assert!(matches!(
            engine.fonts().glyph_image(crate::Glyph::new(&glyph), 1.0),
            Err(GlyphError::UnknownFont)
        ));
    }

    #[test]
    fn a_bitmap_a_space_and_an_unknown_font() {
        let (engine, glyph) = one(BITMAP, '\u{1F600}');
        assert_eq!(
            engine.fonts().glyph_paint(crate::Glyph::new(&glyph)),
            Err(GlyphError::NoOutline)
        );
        let (engine, glyphs) = glyphs(SERIF, "<p>a b</p>");
        let fonts = engine.fonts();
        let space = glyphs.iter().find(|g| g.ch == ' ').expect("a space");
        assert_eq!(fonts.glyph_paint(crate::Glyph::new(space)), Ok(None));
        let mut unknown = glyphs[0].clone();
        unknown.font_id = FontId(fontdb::ID::dummy());
        assert_eq!(
            fonts.glyph_paint(crate::Glyph::new(&unknown)),
            Err(GlyphError::UnknownFont)
        );
        crate::book::fault::arm("glyph_paint");
        let failed = fonts.glyph_paint(crate::Glyph::new(&glyphs[0]));
        crate::book::fault::disarm();
        assert_eq!(failed, Err(GlyphError::Failed));
        assert!(fonts
            .glyph_paint(crate::Glyph::new(&glyphs[0]))
            .unwrap()
            .is_some());
    }

    /// 途中でやめた字は覚えに入れず、落とした数にも断った数にも入れない。
    #[cfg(feature = "color-glyphs")]
    #[test]
    fn a_cancelled_colour_glyph_is_not_remembered() {
        let token = crate::CancelToken::new();
        token.cancel();
        for (font, ch) in [(PAINT, '\u{1F600}'), (LAYERS, '\u{1F600}')] {
            let (engine, glyph) = one(font, ch);
            let expected = engine.fonts().glyph_image(crate::Glyph::new(&glyph), 2.0);
            assert!(matches!(expected, Ok(Some(_))), "{ch}");

            let (engine, glyph) = one(font, ch);
            let fonts = engine.fonts();
            // 入口の確かめを通り越して、描いている途中でやめた形。
            let stopped = fonts.glyph_image_unguarded(&glyph, 2.0, 0, Some(&token));
            assert_eq!(stopped, Err(GlyphError::Cancelled), "{ch}");
            assert_eq!(
                fonts.glyph_image_with_cancel(crate::Glyph::new(&glyph), 2.0, &token),
                Err(GlyphError::Cancelled)
            );
            assert_eq!(
                fonts.glyph_image(crate::Glyph::new(&glyph), 2.0),
                expected,
                "{ch}"
            );
            assert_eq!(
                fonts.glyph_stroke_image_with_cancel(crate::Glyph::new(&glyph), 2.0, &token),
                Err(GlyphError::Cancelled)
            );
        }
        assert_eq!(token, token.clone());
        assert_ne!(token, crate::CancelToken::new());
    }
}
