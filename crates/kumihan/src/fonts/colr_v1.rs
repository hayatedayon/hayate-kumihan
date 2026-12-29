//! `COLR` の版 1 の塗りの木を、手順にする。
//!
//! 塗りの木は `skrifa` に辿らせる。辿る量と深さの上限は、先に同じ表を下見して確かめる。

use std::collections::{HashMap, VecDeque};

use skrifa::color::{Brush, ColorPainter, CompositeMode, Extend};
use skrifa::raw::tables::colr::{Colr, Paint};
use skrifa::raw::types::BoundingBox;
use skrifa::raw::ReadError;
use skrifa::raw::TableProvider as _;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};
use swash::scale::outline::Outline;
use swash::scale::Scaler;
use swash::zeno::{Command, PathData as _, Vector};

use super::outline_cost::{Cost, Gate};
use super::paint::{
    MAX_PAINT_COMMANDS, MAX_PAINT_STEPS, MAX_PAINT_STOPS, MAX_PAINT_STOPS_PER_GRADIENT,
    MAX_PAINT_VISITS,
};
use super::{fake_italic, GlyphOutline};
use crate::display::{BlendMode, Point, Rect, Transform};
use crate::glyph_paint::{
    ColorStop, GlyphBrush, GlyphComposite, GlyphPaint, GlyphPaintFeatures, GlyphPaintStep,
    GradientSpread, LinearBrush, PaintColor, PorterDuff, RadialBrush, SweepBrush,
};
use crate::Color;

/// 塗りの木を入れ子にできる深さ。`skrifa` の辿りと同じ。
const MAX_DEPTH: u32 = 64;
/// 同時に開ける層の数。
const MAX_LAYERS: u32 = 16;
/// 放射の勾配の半径が負になるとき、周期をずらす数の上限。
const MAX_SHIFT: f32 = 4096.0;
/// 切り抜きの道を 1 つ組み立てる手間を、返る命令の数に足して数える数。可変の字体は、命令が
/// 少なくても組み立てが重いことがある。
const BUILD_COST: usize = 64;

#[cfg(test)]
thread_local! {
    /// 切り抜きの道を組み立てた回数と、数えた手間。
    pub(super) static BUILDS: std::cell::Cell<(usize, usize)> =
        const { std::cell::Cell::new((0, 0)) };
}

/// 手順にできなかった理由。どれも、単色の輪郭に落とす。
pub(super) struct Refused;

// ---- 下見 ----

/// 節の下に何があるか。字形の切り抜きの下の形を見分ける。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Below {
    /// 変形を重ねた先に、塗りが 1 つ。
    OneFill,
    /// 塗りは、字形の切り抜きか合成の下にだけある。
    Enclosed,
    /// 切り抜きに包まれていない塗りと、ほかの物が並ぶ。
    Loose,
}

#[derive(Clone, Copy)]
struct Shape {
    visits: u64,
    height: u32,
    layers: u32,
    stops: u64,
    below: Below,
}

/// 塗りの表を、節ごとに 1 回だけ数える。
struct Survey<'a> {
    colr: Colr<'a>,
    /// 数えた節。`None` は、数えている途中（また来たら、木が輪になっている）。
    seen: HashMap<usize, Option<Shape>>,
    /// 止まりが全部同じ位置にある pad の勾配があるか。
    stacked: bool,
}

/// 節を見分ける鍵。表の中の位置。
fn place(paint: &Paint<'_>) -> usize {
    paint.offset_data().as_bytes().as_ptr() as usize
}

impl<'a> Survey<'a> {
    fn shape(&mut self, paint: &Paint<'a>, depth: u32) -> Result<Shape, Refused> {
        if depth >= MAX_DEPTH {
            return Err(Refused);
        }
        let key = place(paint);
        match self.seen.get(&key) {
            Some(Some(shape)) => {
                return if depth + shape.height > MAX_DEPTH {
                    Err(Refused)
                } else {
                    Ok(*shape)
                };
            }
            Some(None) => return Err(Refused),
            None => {}
        }
        if self.seen.len() as u64 >= MAX_PAINT_VISITS {
            return Err(Refused);
        }
        self.seen.insert(key, None);
        let shape = self.measure(paint, depth)?;
        if shape.visits > MAX_PAINT_VISITS
            || shape.layers > MAX_LAYERS
            || shape.stops > MAX_PAINT_STOPS
        {
            return Err(Refused);
        }
        self.seen.insert(key, Some(shape));
        Ok(shape)
    }

    fn measure(&mut self, paint: &Paint<'a>, depth: u32) -> Result<Shape, Refused> {
        let fill = Shape {
            visits: 1,
            height: 1,
            layers: 0,
            stops: 0,
            below: Below::OneFill,
        };
        Ok(match paint {
            Paint::Solid(_) | Paint::VarSolid(_) => fill,
            Paint::LinearGradient(p) => {
                let line = p.color_line().map_err(|_| Refused)?;
                self.note(line.color_stops().iter().map(|s| s.stop_offset().to_f32()));
                gradient(fill, line.num_stops())?
            }
            Paint::RadialGradient(p) => {
                let line = p.color_line().map_err(|_| Refused)?;
                self.note(line.color_stops().iter().map(|s| s.stop_offset().to_f32()));
                gradient(fill, line.num_stops())?
            }
            Paint::SweepGradient(p) => {
                let line = p.color_line().map_err(|_| Refused)?;
                self.note(line.color_stops().iter().map(|s| s.stop_offset().to_f32()));
                gradient(fill, line.num_stops())?
            }
            Paint::VarLinearGradient(p) => {
                let line = p.color_line().map_err(|_| Refused)?;
                let offsets = line.color_stops().iter().map(|s| s.stop_offset().to_f32());
                Self::refuse_stacked(offsets, line.extend())?;
                gradient(fill, line.num_stops())?
            }
            Paint::VarRadialGradient(p) => {
                let line = p.color_line().map_err(|_| Refused)?;
                let offsets = line.color_stops().iter().map(|s| s.stop_offset().to_f32());
                Self::refuse_stacked(offsets, line.extend())?;
                gradient(fill, line.num_stops())?
            }
            Paint::VarSweepGradient(p) => {
                let line = p.color_line().map_err(|_| Refused)?;
                let offsets = line.color_stops().iter().map(|s| s.stop_offset().to_f32());
                Self::refuse_stacked(offsets, line.extend())?;
                gradient(fill, line.num_stops())?
            }
            Paint::ColrLayers(p) => {
                let mut all = Shape {
                    below: Below::Enclosed,
                    ..fill
                };
                let first = p.first_layer_index() as usize;
                let count = usize::from(p.num_layers());
                for index in first..first.saturating_add(count) {
                    let (layer, _) = self.colr.v1_layer(index).map_err(|_| Refused)?;
                    let child = self.shape(&layer, depth + 1)?;
                    all.visits = all.visits.saturating_add(child.visits);
                    all.height = all.height.max(child.height + 1);
                    all.layers = all.layers.max(child.layers);
                    all.stops = all.stops.saturating_add(child.stops);
                    if count == 1 {
                        all.below = child.below;
                    } else if child.below != Below::Enclosed {
                        all.below = Below::Loose;
                    }
                    if all.visits > MAX_PAINT_VISITS {
                        return Err(Refused);
                    }
                }
                all
            }
            Paint::Glyph(p) => {
                let child = p.paint().map_err(|_| Refused)?;
                let child = self.shape(&child, depth + 1)?;
                // 切り抜きに包まれていない塗りがほかと並ぶ形は、辿りが塗りを正しく渡せない。
                if child.below == Below::Loose {
                    return Err(Refused);
                }
                // `skrifa` が辿る量を数える。`skrifa` を上げるときは、2 倍の数え方を外す
                // （0.50 は同じ節を 2 回辿らない）。
                let times = if child.below == Below::Enclosed { 2 } else { 1 };
                Shape {
                    visits: child.visits.saturating_mul(times).saturating_add(1),
                    height: child.height + 1,
                    below: Below::Enclosed,
                    ..child
                }
            }
            Paint::ColrGlyph(p) => {
                let id = GlyphId::from(p.glyph_id());
                let (base, _) = self
                    .colr
                    .v1_base_glyph(id)
                    .map_err(|_| Refused)?
                    .ok_or(Refused)?;
                let child = self.shape(&base, depth + 1)?;
                let boxed = has_clip_box(&self.colr, id)?;
                Shape {
                    visits: child.visits.saturating_add(1),
                    height: child.height + 1,
                    below: if boxed { Below::Enclosed } else { child.below },
                    ..child
                }
            }
            Paint::Composite(p) => {
                let below = p.backdrop_paint().map_err(|_| Refused)?;
                let above = p.source_paint().map_err(|_| Refused)?;
                let below = self.shape(&below, depth + 1)?;
                let above = self.shape(&above, depth + 1)?;
                Shape {
                    visits: below.visits.saturating_add(above.visits).saturating_add(1),
                    height: below.height.max(above.height) + 1,
                    layers: (below.layers + 1).max(above.layers + 2),
                    stops: below.stops.saturating_add(above.stops),
                    below: Below::Enclosed,
                }
            }
            other => {
                let child = transformed(other).ok_or(Refused)??;
                let child = self.shape(&child, depth + 1)?;
                Shape {
                    visits: child.visits.saturating_add(1),
                    height: child.height + 1,
                    ..child
                }
            }
        })
    }

    /// 可変の勾配の元の形は集めないので、全部の止まりが同じ位置の pad は断る。見るのは変化量を
    /// 足す前の位置で、今の太さでだけそろう勾配は、最後の色 1 色で塗られる。
    fn refuse_stacked(offsets: impl Iterator<Item = f32>, extend: Extend) -> Result<(), Refused> {
        let mut offsets = offsets;
        match offsets.next() {
            Some(first) if extend == Extend::Pad && offsets.all(|offset| offset == first) => {
                Err(Refused)
            }
            _ => Ok(()),
        }
    }

    fn note(&mut self, offsets: impl Iterator<Item = f32>) {
        let mut offsets = offsets;
        if let Some(first) = offsets.next() {
            self.stacked |= offsets.all(|offset| offset == first);
        }
    }
}

fn gradient(fill: Shape, stops: u16) -> Result<Shape, Refused> {
    if usize::from(stops) > MAX_PAINT_STOPS_PER_GRADIENT {
        return Err(Refused);
    }
    Ok(Shape {
        stops: u64::from(stops),
        ..fill
    })
}

/// 変形の節の下の節。変形でなければ `None`。
fn transformed<'a>(paint: &Paint<'a>) -> Option<Result<Paint<'a>, Refused>> {
    let child = match paint {
        Paint::Transform(p) => p.paint(),
        Paint::VarTransform(p) => p.paint(),
        Paint::Translate(p) => p.paint(),
        Paint::VarTranslate(p) => p.paint(),
        Paint::Scale(p) => p.paint(),
        Paint::VarScale(p) => p.paint(),
        Paint::ScaleAroundCenter(p) => p.paint(),
        Paint::VarScaleAroundCenter(p) => p.paint(),
        Paint::ScaleUniform(p) => p.paint(),
        Paint::VarScaleUniform(p) => p.paint(),
        Paint::ScaleUniformAroundCenter(p) => p.paint(),
        Paint::VarScaleUniformAroundCenter(p) => p.paint(),
        Paint::Rotate(p) => p.paint(),
        Paint::VarRotate(p) => p.paint(),
        Paint::RotateAroundCenter(p) => p.paint(),
        Paint::VarRotateAroundCenter(p) => p.paint(),
        Paint::Skew(p) => p.paint(),
        Paint::VarSkew(p) => p.paint(),
        Paint::SkewAroundCenter(p) => p.paint(),
        Paint::VarSkewAroundCenter(p) => p.paint(),
        _ => return None,
    };
    Some(child.map_err(|_| Refused))
}

// ---- 全部の止まりが同じ位置の pad ----

/// 辿りが軸を 1 点に潰して渡した、止まりが全部同じ位置の pad の、終わりの色。辿りはそろった
/// 止まりを 0 にして終わりの色を 1 にもう 1 つ足し、扇は順を逆にして位置を 1 から引く。
fn last_of_stacked(brush: &Brush<'_>) -> Option<(u16, f32)> {
    let (stops, extend, reversed) = match brush {
        Brush::LinearGradient {
            color_stops,
            extend,
            ..
        }
        | Brush::RadialGradient {
            color_stops,
            extend,
            ..
        } => (color_stops, extend, false),
        Brush::SweepGradient {
            color_stops,
            extend,
            ..
        } => (color_stops, extend, true),
        Brush::Solid { .. } => return None,
    };
    let (end, rest) = if reversed {
        let (first, rest) = stops.split_first()?;
        (first, rest)
    } else {
        let (last, rest) = stops.split_last()?;
        (last, rest)
    };
    let (mine, others) = if reversed { (0.0, 1.0) } else { (1.0, 0.0) };
    // 足した終わりの色は、そろった中の端の色と同じ。
    let near = if reversed {
        rest.first()?
    } else {
        rest.last()?
    };
    (*extend == Extend::Pad
        && rest.len() >= 2
        && end.offset == mine
        && rest.iter().all(|stop| stop.offset == others)
        && near.palette_index == end.palette_index
        && near.alpha == end.alpha)
        .then_some((end.palette_index, end.alpha))
}

/// 止まりが全部同じ位置にある pad の勾配。辿りは軸を 1 点に潰すので、表の元の形を持っておく。
struct Stacked {
    /// 止まりの位置。
    at: f32,
    first: (u16, f32),
    last: (u16, f32),
    axis: Axis,
}

impl Stacked {
    /// `brush` が、この勾配を辿りが渡した物か。辿りは同じ位置の止まりを 0 にし、終わりの色を
    /// 1 にもう 1 つ足して渡す。
    fn matches(&self, brush: &Brush<'_>) -> bool {
        let (stops, same_kind) = match brush {
            Brush::LinearGradient { color_stops, .. } => {
                (color_stops, matches!(self.axis, Axis::Linear { .. }))
            }
            Brush::RadialGradient { color_stops, .. } => {
                (color_stops, matches!(self.axis, Axis::Radial { .. }))
            }
            Brush::SweepGradient { color_stops, .. } => {
                (color_stops, matches!(self.axis, Axis::Sweep { .. }))
            }
            Brush::Solid { .. } => return false,
        };
        // 扇は、角度が同じだと止まりを逆順にし、位置を 1 から引いて渡す。
        let reversed = matches!(brush, Brush::SweepGradient { .. });
        let count = stops.len();
        let at = |index: usize| {
            let stop = &stops[if reversed { count - 1 - index } else { index }];
            let offset = if reversed {
                1.0 - stop.offset
            } else {
                stop.offset
            };
            (offset, (stop.palette_index, stop.alpha))
        };
        if count < 2 {
            return false;
        }
        same_kind
            && (0..count - 1).all(|index| at(index).0 == 0.0)
            && at(count - 1) == (1.0, self.last)
            && at(0).1 == self.first
            && at(count - 2).1 == self.last
    }
}

enum Axis {
    Linear {
        p0: [f32; 2],
        p3: [f32; 2],
    },
    Radial {
        c0: [f32; 2],
        r0: f32,
        c1: [f32; 2],
        r1: f32,
    },
    Sweep {
        center: [f32; 2],
        start: f32,
        end: f32,
    },
}

/// 辿りが塗りを渡す順に、[`Stacked`] を集める。下見が済んだ木だけを歩く。
fn collect_stacked<'a>(colr: &Colr<'a>, paint: &Paint<'a>, found: &mut VecDeque<Stacked>) {
    let stacked = |offsets: &[skrifa::raw::tables::colr::ColorStop], extend: Extend| {
        let (first, last) = (offsets.first()?, offsets.last()?);
        let at = first.stop_offset().to_f32();
        (extend == Extend::Pad && offsets.iter().all(|s| s.stop_offset().to_f32() == at)).then(
            || {
                let of = |s: &skrifa::raw::tables::colr::ColorStop| {
                    (s.palette_index(), s.alpha().to_f32())
                };
                (at, of(first), of(last))
            },
        )
    };
    let push = |found: &mut VecDeque<Stacked>, (at, first, last), axis| {
        found.push_back(Stacked {
            at,
            first,
            last,
            axis,
        });
    };
    let units = |v: skrifa::raw::types::FWord| f32::from(v.to_i16());
    let radius = |v: skrifa::raw::types::UfWord| f32::from(v.to_u16());
    match paint {
        Paint::LinearGradient(p) => {
            let Ok(line) = p.color_line() else { return };
            let Some(stops) = stacked(line.color_stops(), line.extend()) else {
                return;
            };
            let p0 = [units(p.x0()), units(p.y0())];
            let d1 = [units(p.x1()) - p0[0], units(p.y1()) - p0[1]];
            let d2 = [units(p.x2()) - p0[0], units(p.y2()) - p0[1]];
            // 退化した軸は、辿りが単色にする。
            if d1 == [0.0; 2] || d2 == [0.0; 2] || d1[0] * d2[1] - d1[1] * d2[0] == 0.0 {
                return;
            }
            let n = [d2[1], -d2[0]];
            let k = (d1[0] * n[0] + d1[1] * n[1]) / (n[0] * n[0] + n[1] * n[1]);
            let p3 = [p0[0] + n[0] * k, p0[1] + n[1] * k];
            push(found, stops, Axis::Linear { p0, p3 });
        }
        Paint::RadialGradient(p) => {
            let Ok(line) = p.color_line() else { return };
            if let Some(stops) = stacked(line.color_stops(), line.extend()) {
                let axis = Axis::Radial {
                    c0: [units(p.x0()), units(p.y0())],
                    r0: radius(p.radius0()),
                    c1: [units(p.x1()), units(p.y1())],
                    r1: radius(p.radius1()),
                };
                push(found, stops, axis);
            }
        }
        Paint::SweepGradient(p) => {
            let Ok(line) = p.color_line() else { return };
            if let Some(stops) = stacked(line.color_stops(), line.extend()) {
                let degrees = |angle: f32| angle * 180.0 + 180.0;
                let axis = Axis::Sweep {
                    center: [units(p.center_x()), units(p.center_y())],
                    start: degrees(p.start_angle().to_f32()),
                    end: degrees(p.end_angle().to_f32()),
                };
                push(found, stops, axis);
            }
        }
        Paint::ColrLayers(p) => {
            let first = p.first_layer_index() as usize;
            for index in first..first.saturating_add(usize::from(p.num_layers())) {
                if let Ok((layer, _)) = colr.v1_layer(index) {
                    collect_stacked(colr, &layer, found);
                }
            }
        }
        Paint::Glyph(p) => {
            if let Ok(child) = p.paint() {
                collect_stacked(colr, &child, found);
            }
        }
        Paint::ColrGlyph(p) => {
            if let Ok(Some((base, _))) = colr.v1_base_glyph(GlyphId::from(p.glyph_id())) {
                collect_stacked(colr, &base, found);
            }
        }
        Paint::Composite(p) => {
            if let (Ok(below), Ok(above)) = (p.backdrop_paint(), p.source_paint()) {
                collect_stacked(colr, &below, found);
                collect_stacked(colr, &above, found);
            }
        }
        other => {
            if let Some(Ok(child)) = transformed(other) {
                collect_stacked(colr, &child, found);
            }
        }
    }
}

// ---- 手順作り ----

struct Builder<'a, 'b, 'g> {
    scaler: Scaler<'a>,
    gate: &'b mut Gate<'g>,
    /// 組み立てる字形をたどる手間の合計。
    total: Cost,
    buffer: &'a mut Outline,
    em: f32,
    /// 合成の斜体。字体の単位（上が正）。
    lean: Transform,
    palette: Option<&'b [skrifa::raw::tables::cpal::ColorRecord]>,
    /// 今の変形。字体の単位で、斜体は含まない。
    stack: Vec<Transform>,
    /// 開いている切り抜きと層。`false` は、手順に出さなかった物。
    clips: Vec<bool>,
    /// 何も通さない切り抜きの中にいる深さ。
    dead: usize,
    layers: Vec<bool>,
    steps: Vec<GlyphPaintStep>,
    commands: usize,
    features: GlyphPaintFeatures,
    /// 切り抜きの道を合わせた範囲。
    extent: Option<[f32; 4]>,
    /// 一番外の切り抜きの箱。
    boxed: Option<[f32; 4]>,
    /// 根の字形に箱があるか。
    root_box: bool,
    /// 範囲の決まらない塗りがあった。
    unbounded: bool,
    stacked: VecDeque<Stacked>,
    /// 組み立てた道（字体の単位）。同じ字形は 1 回だけ組み立てる。描く物の無い字形は空。
    /// 覚える命令の合計は、`spent` の上限に収まる。
    built: HashMap<u16, Vec<Command>>,
    /// 組み立てた道の手間の合計。描かない切り抜きの道も数える。
    spent: usize,
    refused: bool,
}

fn union(all: Option<[f32; 4]>, r: Rect) -> Option<[f32; 4]> {
    let ink = [r.x, r.y, r.x + r.width, r.y + r.height];
    Some(all.map_or(ink, |all| {
        [
            all[0].min(ink[0]),
            all[1].min(ink[1]),
            all[2].max(ink[2]),
            all[3].max(ink[3]),
        ]
    }))
}

impl Builder<'_, '_, '_> {
    fn current(&self) -> Transform {
        self.stack
            .last()
            .copied()
            .unwrap_or_else(Transform::identity)
    }

    fn step(&mut self, step: GlyphPaintStep) {
        if self.steps.len() >= MAX_PAINT_STEPS {
            self.refused = true;
        }
        if !self.refused {
            self.steps.push(step);
        }
    }

    /// 切り抜きを 1 つ開く。道が無ければ、閉じるまで何も出さない。
    fn clip(&mut self, outline: Result<Option<GlyphOutline>, ()>) {
        let outline = match outline {
            Ok(outline) => outline,
            Err(()) => {
                self.refused = true;
                None
            }
        };
        match outline {
            Some(outline) if self.dead == 0 => {
                self.commands += outline.commands().len();
                if self.commands > MAX_PAINT_COMMANDS {
                    self.refused = true;
                }
                self.extent = union(self.extent, outline.bounds());
                self.clips.push(true);
                self.step(GlyphPaintStep::PushClip(outline));
            }
            _ => {
                self.clips.push(false);
                self.dead += 1;
            }
        }
    }

    /// 字体の単位の道を、今の変形を掛けて em の道にする。
    fn outline(&self, commands: impl Iterator<Item = Command>) -> Result<Option<GlyphOutline>, ()> {
        let transform = self.lean.then(self.current());
        let at = |v: Vector| {
            let p = transform.apply((v.x, v.y));
            Vector::new(p.x, p.y)
        };
        let moved = commands.map(|command| match command {
            Command::MoveTo(a) => Command::MoveTo(at(a)),
            Command::LineTo(a) => Command::LineTo(at(a)),
            Command::QuadTo(a, b) => Command::QuadTo(at(a), at(b)),
            Command::CurveTo(a, b, c) => Command::CurveTo(at(a), at(b), at(c)),
            Command::Close => Command::Close,
        });
        GlyphOutline::from_commands(moved, self.em).map_err(|_| ())
    }

    /// 字形の道を組み立てて覚える。手間が上限を超えたら、字形ごと断る。
    fn build(&mut self, glyph: u16) {
        if self.built.contains_key(&glyph) {
            return;
        }
        // たどる手間は、足して 1 字形の上限に収める。
        let within = match self.gate.glyph(glyph).map(|cost| self.total.add(cost)) {
            Ok(Some(total)) => {
                self.total = total;
                true
            }
            _ => {
                self.refused = true;
                false
            }
        };
        let commands: Vec<Command> = if within && self.scaler.scale_outline_into(glyph, self.buffer)
        {
            self.buffer.path().commands().collect()
        } else {
            Vec::new()
        };
        let cost = commands.len() + BUILD_COST;
        self.spent += cost;
        #[cfg(test)]
        BUILDS.with(|b| {
            let (count, spent) = b.get();
            b.set((count + 1, spent + cost));
        });
        if self.spent > MAX_PAINT_COMMANDS {
            self.refused = true;
        }
        self.built.insert(glyph, commands);
    }

    fn color(&mut self, index: u16, alpha: f32) -> PaintColor {
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // 色の番号 0xFFFF は字の色。パレットの外の番号も字の色にする。
        match self.palette.and_then(|p| p.get(usize::from(index))) {
            Some(c) => {
                let a = (f32::from(c.alpha) * alpha).round() as u8;
                PaintColor::Color(Color::rgba(c.red, c.green, c.blue, a))
            }
            None => {
                self.features.insert(GlyphPaintFeatures::FOREGROUND);
                PaintColor::Foreground { alpha }
            }
        }
    }

    /// 止まりを手順の形にする。同じ位置の止まりは、最初と最後だけ残す。
    fn stops(&mut self, from: &[skrifa::color::ColorStop]) -> Vec<ColorStop> {
        let mut stops: Vec<ColorStop> = Vec::with_capacity(from.len());
        for stop in from {
            if !stop.offset.is_finite() {
                continue;
            }
            let offset = stop.offset.clamp(0.0, 1.0);
            let color = self.color(stop.palette_index, stop.alpha);
            let n = stops.len();
            if n >= 2 && stops[n - 1].offset == offset && stops[n - 2].offset == offset {
                stops[n - 1].color = color;
            } else {
                stops.push(ColorStop { offset, color });
            }
        }
        stops
    }

    /// 勾配の手順を出す。`transform` は、em の筆の座標を字形の座標にする。
    fn fill_with(&mut self, brush: GlyphBrush) {
        let transform = match brush {
            GlyphBrush::Solid(_) => Transform::identity(),
            _ => {
                let to_em = Transform([1.0 / self.em, 0.0, 0.0, -1.0 / self.em, 0.0, 0.0]);
                let from_em = Transform([self.em, 0.0, 0.0, -self.em, 0.0, 0.0]);
                let t = to_em.then(self.lean.then(self.current())).then(from_em);
                let [a, b, c, d, ..] = t.0;
                let det = a * d - b * c;
                // 逆にできない変形は、何も塗らない。
                if !t.0.iter().all(|v| v.is_finite()) || det == 0.0 || !det.is_finite() {
                    return;
                }
                t
            }
        };
        if self.clips.is_empty() {
            self.unbounded = true;
        }
        self.step(GlyphPaintStep::Fill { brush, transform });
    }

    fn point(&self, x: f32, y: f32) -> Point {
        Point {
            x: x / self.em,
            y: -y / self.em,
        }
    }

    /// 勾配の欄を手順にする。止まりが 1 つなら単色。
    fn gradient(
        &mut self,
        stops: Vec<ColorStop>,
        extend: Extend,
        brush: impl FnOnce(&Self, Vec<ColorStop>, GradientSpread) -> Option<GlyphBrush>,
    ) {
        match stops.as_slice() {
            [] => return,
            [one] => {
                let color = one.color;
                return self.fill_with(GlyphBrush::Solid(color));
            }
            _ => {}
        }
        let spread = match extend {
            Extend::Repeat => GradientSpread::Repeat,
            Extend::Reflect => GradientSpread::Reflect,
            _ => GradientSpread::Pad,
        };
        let alpha = |c: &PaintColor| match c {
            PaintColor::Foreground { alpha } => (alpha * 255.0).round() as u8,
            PaintColor::Color(c) => c.to_array()[3],
        };
        let uneven = stops
            .windows(2)
            .any(|w| alpha(&w[0].color) != alpha(&w[1].color));
        let Some(brush) = brush(self, stops, spread) else {
            return;
        };
        self.features.insert(GlyphPaintFeatures::GRADIENT);
        if matches!(brush, GlyphBrush::Sweep(_)) {
            self.features.insert(GlyphPaintFeatures::SWEEP);
        }
        if uneven {
            self.features.insert(GlyphPaintFeatures::GRADIENT_ALPHA);
        }
        if spread != GradientSpread::Pad {
            self.features.insert(GlyphPaintFeatures::SPREAD_REPEAT);
        }
        self.fill_with(brush);
    }

    fn radial(
        &mut self,
        c0: [f32; 2],
        r0: f32,
        c1: [f32; 2],
        r1: f32,
        stops: Vec<ColorStop>,
        extend: Extend,
    ) {
        let finite = [c0[0], c0[1], c1[0], c1[1], r0, r1]
            .iter()
            .all(|v| v.is_finite());
        // 同じ円の 2 つと、半径が 0 の 2 つは、何も塗らない。
        if !finite || (c0 == c1 && r0 == r1) || (r0 == 0.0 && r1 == 0.0) {
            return;
        }
        let mut circles = Circles { c0, r0, c1, r1 };
        let mut stops = stops;
        if stops.len() > 1 && (r0 < 0.0 || r1 < 0.0) {
            let Some(fixed) =
                circles.without_negative(stops, extend == Extend::Pad, extend == Extend::Reflect)
            else {
                return;
            };
            (circles, stops) = fixed;
        }
        self.gradient(stops, extend, |b, stops, spread| {
            Some(GlyphBrush::Radial(RadialBrush {
                c0: b.point(circles.c0[0], circles.c0[1]),
                r0: circles.r0 / b.em,
                c1: b.point(circles.c1[0], circles.c1[1]),
                r1: circles.r1 / b.em,
                stops,
                spread,
            }))
        });
    }

    fn linear(&mut self, p0: [f32; 2], p1: [f32; 2], stops: Vec<ColorStop>, extend: Extend) {
        if p0 == p1 || ![p0[0], p0[1], p1[0], p1[1]].iter().all(|v| v.is_finite()) {
            return;
        }
        self.gradient(stops, extend, |b, stops, spread| {
            Some(GlyphBrush::Linear(LinearBrush {
                p0: b.point(p0[0], p0[1]),
                p1: b.point(p1[0], p1[1]),
                stops,
                spread,
            }))
        });
    }

    fn sweep(
        &mut self,
        center: [f32; 2],
        start: f32,
        end: f32,
        stops: Vec<ColorStop>,
        extend: Extend,
    ) {
        if ![center[0], center[1], start, end]
            .iter()
            .all(|v| v.is_finite())
        {
            return;
        }
        self.gradient(stops, extend, |b, stops, spread| {
            Some(GlyphBrush::Sweep(SweepBrush {
                center: b.point(center[0], center[1]),
                start_deg: start,
                end_deg: end,
                stops,
                spread,
            }))
        });
    }

    /// 全部の止まりが同じ位置の pad を、2 色の段にする。
    fn step_gradient(&mut self, stacked: &Stacked) {
        let first = self.color(stacked.first.0, stacked.first.1);
        let last = self.color(stacked.last.0, stacked.last.1);
        let stops = [(0.0, first), (0.5, first), (0.5, last), (1.0, last)]
            .map(|(offset, color)| ColorStop { offset, color })
            .to_vec();
        // 軸は、段が真ん中に来るように、長さ 1 だけ取る。
        let (from, to) = (stacked.at - 0.5, stacked.at + 0.5);
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let along = |a: [f32; 2], b: [f32; 2], t: f32| [mix(a[0], b[0], t), mix(a[1], b[1], t)];
        match stacked.axis {
            Axis::Linear { p0, p3 } => {
                self.linear(along(p0, p3, from), along(p0, p3, to), stops, Extend::Pad)
            }
            Axis::Radial { c0, r0, c1, r1 } => self.radial(
                along(c0, c1, from),
                mix(r0, r1, from),
                along(c0, c1, to),
                mix(r0, r1, to),
                stops,
                Extend::Pad,
            ),
            Axis::Sweep { center, start, end } => {
                // 字体の角度は反時計回りなので、手順の時計回りに直す。
                let (a, b) = (360.0 - mix(start, end, from), 360.0 - mix(start, end, to));
                let mut stops = stops;
                if a > b {
                    stops.reverse();
                    for stop in &mut stops {
                        stop.offset = 1.0 - stop.offset;
                    }
                }
                self.sweep(center, a.min(b), a.max(b), stops, Extend::Pad);
            }
        }
    }
}

/// 放射の勾配の 2 つの円。
#[derive(Clone, Copy)]
struct Circles {
    c0: [f32; 2],
    r0: f32,
    c1: [f32; 2],
    r1: f32,
}

impl Circles {
    fn at(&self, t: f32) -> ([f32; 2], f32) {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        (
            [mix(self.c0[0], self.c1[0]), mix(self.c0[1], self.c1[1])],
            mix(self.r0, self.r1),
        )
    }

    fn between(&self, from: f32, to: f32) -> Self {
        let ((c0, r0), (c1, r1)) = (self.at(from), self.at(to));
        Self {
            c0,
            r0: r0.max(0.0),
            c1,
            r1: r1.max(0.0),
        }
    }

    /// 半径が負になる所を除いた、同じ絵の 2 つの円と止まり。何も塗らなければ `None`。
    fn without_negative(
        &self,
        stops: Vec<ColorStop>,
        pad: bool,
        reflect: bool,
    ) -> Option<(Self, Vec<ColorStop>)> {
        let slope = self.r1 - self.r0;
        if slope == 0.0 {
            return None;
        }
        // 半径が 0 になる位置。
        let zero = -self.r0 / slope;
        if !pad {
            // 周期の整数倍だけずらせば、色は変わらない。
            let period = if reflect { 2.0 } else { 1.0 };
            let shift = if slope > 0.0 {
                (zero / period).ceil() * period
            } else {
                ((zero - 1.0) / period).floor() * period
            };
            if !shift.is_finite() || shift.abs() > MAX_SHIFT {
                return None;
            }
            return Some((self.between(shift, shift + 1.0), stops));
        }
        let (from, to) = if slope > 0.0 {
            (zero.max(0.0), 1.0)
        } else {
            (0.0, zero.min(1.0))
        };
        let solid = |color: PaintColor| {
            vec![
                ColorStop { offset: 0.0, color },
                ColorStop { offset: 1.0, color },
            ]
        };
        if from >= to {
            // 止まりの範囲がまるごと負の側。残る円は、端の色だけで塗る。
            return if slope > 0.0 {
                let color = stops.last()?.color;
                Some((self.between(zero, zero + 1.0), solid(color)))
            } else {
                let color = stops.first()?.color;
                Some((self.between(zero - 1.0, zero), solid(color)))
            };
        }
        let cut = |t: f32| (t - from) / (to - from);
        let mut kept = vec![ColorStop {
            offset: 0.0,
            color: color_at(&stops, from)?,
        }];
        kept.extend(
            stops
                .iter()
                .filter(|s| s.offset > from && s.offset < to)
                .map(|s| ColorStop {
                    offset: cut(s.offset),
                    color: s.color,
                }),
        );
        kept.push(ColorStop {
            offset: 1.0,
            color: color_at(&stops, to)?,
        });
        Some((self.between(from, to), kept))
    }
}

/// 止まりの列の、位置 `t` の色。字の色と字体の色の間は、近い方にする。
fn color_at(stops: &[ColorStop], t: f32) -> Option<PaintColor> {
    let after = stops.iter().position(|s| s.offset >= t);
    let Some(after) = after else {
        return stops.last().map(|s| s.color);
    };
    if after == 0 {
        return stops.first().map(|s| s.color);
    }
    let (a, b) = (stops[after - 1], stops[after]);
    let part = (t - a.offset) / (b.offset - a.offset);
    let mix = |x: f32, y: f32| x + (y - x) * part;
    Some(match (a.color, b.color) {
        (PaintColor::Foreground { alpha: x }, PaintColor::Foreground { alpha: y }) => {
            PaintColor::Foreground { alpha: mix(x, y) }
        }
        (PaintColor::Color(x), PaintColor::Color(y)) => {
            let (x, y) = (x.to_array(), y.to_array());
            let c = [0, 1, 2, 3].map(|i| mix(f32::from(x[i]), f32::from(y[i])).round() as u8);
            PaintColor::Color(Color::rgba(c[0], c[1], c[2], c[3]))
        }
        (x, y) => {
            if part < 0.5 {
                x
            } else {
                y
            }
        }
    })
}

impl ColorPainter for Builder<'_, '_, '_> {
    fn push_transform(&mut self, t: skrifa::color::Transform) {
        let next = self
            .current()
            .then(Transform([t.xx, t.yx, t.xy, t.yy, t.dx, t.dy]));
        self.stack.push(next);
    }

    fn pop_transform(&mut self) {
        self.stack.pop();
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let outline = match u16::try_from(glyph_id.to_u32()) {
            // 閉じるまで何も出さない切り抜きの中では、道を作らない。
            Ok(glyph) if self.dead == 0 && !self.refused => {
                self.build(glyph);
                match self.built.get(&glyph) {
                    Some(commands) if !commands.is_empty() && !self.refused => {
                        self.outline(commands.iter().copied())
                    }
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        };
        self.clip(outline);
    }

    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        let outline = self.outline(
            [
                Command::MoveTo(Vector::new(b.x_min, b.y_min)),
                Command::LineTo(Vector::new(b.x_max, b.y_min)),
                Command::LineTo(Vector::new(b.x_max, b.y_max)),
                Command::LineTo(Vector::new(b.x_min, b.y_max)),
                Command::Close,
            ]
            .into_iter(),
        );
        // 根の字形の箱は、最初に渡る。根に箱が無ければ、中の字形の箱は全体の範囲ではない。
        if self.root_box && self.steps.is_empty() && self.clips.is_empty() {
            if let Ok(Some(outline)) = &outline {
                self.boxed = union(None, outline.bounds());
            }
        }
        self.clip(outline);
    }

    fn pop_clip(&mut self) {
        match self.clips.pop() {
            Some(true) => self.step(GlyphPaintStep::PopClip),
            Some(false) => self.dead = self.dead.saturating_sub(1),
            None => {}
        }
    }

    fn fill(&mut self, brush: Brush<'_>) {
        // 段に直す勾配は、軸が 1 点に潰れて渡る。扇は、始めと終わりが同じ角度の字体の物も
        // あるので、止まりの形と色も照らす。
        let collapsed = match &brush {
            Brush::LinearGradient { p0, p1, .. } => p0 == p1,
            Brush::RadialGradient { c0, r0, c1, r1, .. } => c0 == c1 && r0 == r1,
            Brush::SweepGradient {
                start_angle,
                end_angle,
                ..
            } => start_angle == end_angle,
            Brush::Solid { .. } => false,
        };
        let stacked = if collapsed {
            self.stacked
                .iter()
                .position(|stacked| stacked.matches(&brush))
                .and_then(|at| self.stacked.remove(at))
        } else {
            None
        };
        if self.dead > 0 || self.refused {
            return;
        }
        if let Some(stacked) = stacked {
            return self.step_gradient(&stacked);
        }
        // 可変の勾配が今の太さでだけそろうと、元の形を集めていないので、ここへ来る。
        if let Some((palette_index, alpha)) = collapsed.then(|| last_of_stacked(&brush)).flatten() {
            let color = self.color(palette_index, alpha);
            return self.fill_with(GlyphBrush::Solid(color));
        }
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                let color = self.color(palette_index, alpha);
                self.fill_with(GlyphBrush::Solid(color));
            }
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => {
                let stops = self.stops(color_stops);
                self.linear([p0.x, p0.y], [p1.x, p1.y], stops, extend);
            }
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => {
                let stops = self.stops(color_stops);
                self.radial([c0.x, c0.y], r0, [c1.x, c1.y], r1, stops, extend);
            }
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => {
                let stops = self.stops(color_stops);
                self.sweep([c0.x, c0.y], start_angle, end_angle, stops, extend);
            }
        }
    }

    fn push_layer(&mut self, _: CompositeMode) {
        let shown = self.dead == 0;
        self.layers.push(shown);
        if shown {
            self.features.insert(GlyphPaintFeatures::LAYER);
            self.step(GlyphPaintStep::PushLayer);
        }
    }

    fn pop_layer_with_mode(&mut self, mode: CompositeMode) {
        if self.layers.pop() != Some(true) {
            return;
        }
        let composite = composite_of(mode);
        match composite {
            GlyphComposite::Blend(_) => self.features.insert(GlyphPaintFeatures::BLEND),
            GlyphComposite::PorterDuff(_) => {
                self.features.insert(GlyphPaintFeatures::PORTER_DUFF);
            }
            GlyphComposite::Over => {}
        }
        self.step(GlyphPaintStep::PopLayer(composite));
    }
}

fn composite_of(mode: CompositeMode) -> GlyphComposite {
    use GlyphComposite::{Blend, Over, PorterDuff as Duff};
    match mode {
        CompositeMode::Clear => Duff(PorterDuff::Clear),
        CompositeMode::Src => Duff(PorterDuff::Src),
        CompositeMode::Dest => Duff(PorterDuff::Dest),
        CompositeMode::DestOver => Duff(PorterDuff::DestOver),
        CompositeMode::SrcIn => Duff(PorterDuff::SrcIn),
        CompositeMode::DestIn => Duff(PorterDuff::DestIn),
        CompositeMode::SrcOut => Duff(PorterDuff::SrcOut),
        CompositeMode::DestOut => Duff(PorterDuff::DestOut),
        CompositeMode::SrcAtop => Duff(PorterDuff::SrcAtop),
        CompositeMode::DestAtop => Duff(PorterDuff::DestAtop),
        CompositeMode::Xor => Duff(PorterDuff::Xor),
        CompositeMode::Plus => Duff(PorterDuff::Plus),
        CompositeMode::Screen => Blend(BlendMode::Screen),
        CompositeMode::Overlay => Blend(BlendMode::Overlay),
        CompositeMode::Darken => Blend(BlendMode::Darken),
        CompositeMode::Lighten => Blend(BlendMode::Lighten),
        CompositeMode::ColorDodge => Blend(BlendMode::ColorDodge),
        CompositeMode::ColorBurn => Blend(BlendMode::ColorBurn),
        CompositeMode::HardLight => Blend(BlendMode::HardLight),
        CompositeMode::SoftLight => Blend(BlendMode::SoftLight),
        CompositeMode::Difference => Blend(BlendMode::Difference),
        CompositeMode::Exclusion => Blend(BlendMode::Exclusion),
        CompositeMode::Multiply => Blend(BlendMode::Multiply),
        CompositeMode::HslHue => Blend(BlendMode::Hue),
        CompositeMode::HslSaturation => Blend(BlendMode::Saturation),
        CompositeMode::HslColor => Blend(BlendMode::Color),
        CompositeMode::HslLuminosity => Blend(BlendMode::Luminosity),
        // 知らない合成は、普通に重ねる。
        _ => Over,
    }
}

/// この字形の版 1 の塗りがあるか。
pub(super) fn has_paint(face: &FontRef<'_>, glyph_id: u16) -> bool {
    face.colr().is_ok_and(|colr| {
        matches!(
            colr.v1_base_glyph(GlyphId::new(u32::from(glyph_id))),
            Ok(Some(_))
        )
    })
}

/// `id` の切り抜きの箱があるか。箱の一覧 (ClipList) は無くてよく、その字体は読み取りが
/// 「位置が空」の誤りになるので、箱が無いのと同じに扱う。
fn has_clip_box(colr: &Colr<'_>, id: GlyphId) -> Result<bool, Refused> {
    match colr.v1_clip_box(id) {
        Ok(found) => Ok(found.is_some()),
        Err(ReadError::NullOffset) => Ok(false),
        Err(_) => Err(Refused),
    }
}

/// 版 1 の塗りの木を手順にする。`Ok(None)` は、何も描かない木。
///
/// `scaler` は 1 em が `em` の大きさで、ヒンティング無し。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint(
    face: &FontRef<'_>,
    glyph_id: u16,
    weight: u16,
    italic: bool,
    em: f32,
    scaler: Scaler<'_>,
    buffer: &mut Outline,
    gate: &mut Gate<'_>,
) -> Result<Option<GlyphPaint>, Refused> {
    let id = GlyphId::new(u32::from(glyph_id));
    let colr = face.colr().map_err(|_| Refused)?;
    let (root, _) = colr
        .v1_base_glyph(id)
        .map_err(|_| Refused)?
        .ok_or(Refused)?;
    let mut survey = Survey {
        colr: colr.clone(),
        seen: HashMap::new(),
        stacked: false,
    };
    survey.shape(&root, 0)?;
    let mut stacked = VecDeque::new();
    if survey.stacked {
        collect_stacked(&colr, &root, &mut stacked);
    }

    let palettes = face.color_palettes();
    let palette = palettes.get(0);
    let lean = if italic {
        let lean = fake_italic();
        Transform([lean.xx, lean.xy, lean.yx, lean.yy, lean.x, lean.y])
    } else {
        Transform::identity()
    };
    let mut builder = Builder {
        scaler,
        gate,
        total: Cost::default(),
        buffer,
        em,
        lean,
        palette: palette.as_ref().map(|p| p.colors()),
        stack: Vec::new(),
        clips: Vec::new(),
        dead: 0,
        layers: Vec::new(),
        steps: Vec::new(),
        commands: 0,
        features: GlyphPaintFeatures::empty(),
        extent: None,
        boxed: None,
        root_box: has_clip_box(&colr, id)?,
        unbounded: false,
        stacked,
        built: HashMap::new(),
        spent: 0,
        refused: false,
    };
    // 可変の字体は、今の太さの位置で読む。`weight` が 0 なら太さの軸が無い。
    let weights = [("wght", f32::from(weight))];
    let location = face.axes().location(if weight == 0 {
        &weights[..0]
    } else {
        &weights[..]
    });
    let color = face
        .color_glyphs()
        .get_with_format(id, skrifa::color::ColorGlyphFormat::ColrV1)
        .ok_or(Refused)?;
    color.paint(&location, &mut builder).map_err(|_| Refused)?;
    if builder.refused || (builder.unbounded && builder.boxed.is_none()) {
        return Err(Refused);
    }
    let fills = builder
        .steps
        .iter()
        .any(|s| matches!(s, GlyphPaintStep::Fill { .. }));
    let Some([left, top, right, bottom]) = builder.boxed.or(builder.extent) else {
        return Ok(None);
    };
    if !fills {
        return Ok(None);
    }
    Ok(Some(GlyphPaint::new(
        builder.steps,
        Rect::new(left, top, right - left, bottom - top),
        builder.features,
    )))
}
