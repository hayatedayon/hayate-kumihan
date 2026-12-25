//! 箱の枠。辺のまっすぐな部分は四角で、丸い角だけを外の弧と内の弧に挟まれた帯の多角形で塗る。
//! 角は隣の辺と半分（45 度）ずつ受け持ち、隣の辺に幅が無ければ角の全部を受け持つ。両方の辺の
//! 色と線の種類が同じなら、角を 1 つの多角形にする（継ぎ目が出ない）。
//!
//! 破線と点線は、角の丸みでつながる辺を 1 本の道のりにして、その長さに区切りを合わせる
//! （端数の片を出さない）。半透明の角の丸い辺も、同じ道のりの 1 つの多角形で塗る。
//! 直角の角で隣の辺と色が違うなどの辺は、角を 45 度で分けた台形にする。
//! 幅が 2px 以上の点線は丸い点で描く。

use super::line_parts;
use crate::css::LineStyle;

type Point = (f32, f32);

/// 帯の 1 か所。外の縁の点と内の縁の点。
type Rung = (Point, Point);

/// 向かい合う角の半径の和が辺より長いとき、同じ割合で縮める（左上・右上・右下・左下）。
fn fit_radii(w: f32, h: f32, radii: [f32; 4]) -> [f32; 4] {
    let r = radii.map(|r| r.max(0.0));
    let scale = [
        (w, r[0] + r[1]),
        (h, r[1] + r[2]),
        (w, r[2] + r[3]),
        (h, r[3] + r[0]),
    ]
    .iter()
    .filter(|(_, sum)| *sum > 0.0)
    .fold(1.0f32, |scale, (len, sum)| scale.min(len / sum));
    r.map(|r| r * scale)
}

/// 枠を塗る 1 片。座標は箱の左上が原点。
pub(super) enum Piece {
    /// 塗る四角（x、y、幅、高さ）。
    Rect((f32, f32, f32, f32)),
    /// 塗る多角形。
    Polygon(Vec<Point>),
    /// 塗る丸い点（外接する正方形の x、y、直径）。
    Dot((f32, f32, f32)),
}

/// 辺ごとの線の種類と、外側の半分と内側の半分の色。
type Sides = [Option<(LineStyle, [[u8; 4]; 2])>; 4];

/// 辺 `side`（上・右・下・左）の線の、外側の半分と内側の半分の色。`inset`・`outset`・
/// `groove`・`ridge` は、光が左上から当たるように明暗を付ける。
pub(super) fn shades(style: LineStyle, side: usize, color: [u8; 4]) -> [[u8; 4]; 2] {
    let [r, g, b, a] = color;
    let value = f32::from(r.max(g).max(b)) / 255.0;
    // 暗い色は明るい側を明るくし、そうでなければ暗い側を暗くする。
    let (dark, light) = if value < 0.33 {
        let lift = |c: u8| (f32::from(c) + 0.33 * 255.0).round() as u8;
        (color, [lift(r), lift(g), lift(b), a])
    } else {
        let scale = |c: u8| (f32::from(c) * (value - 0.33) / value).round() as u8;
        ([scale(r), scale(g), scale(b), a], color)
    };
    let top_left = side == 0 || side == 3;
    let (inset, outset) = if top_left {
        (dark, light)
    } else {
        (light, dark)
    };
    match style {
        LineStyle::Inset => [inset, inset],
        LineStyle::Outset => [outset, outset],
        LineStyle::Groove => [inset, outset],
        LineStyle::Ridge => [outset, inset],
        _ => [color, color],
    }
}

/// 丸い点で描く点線か。1px の点線は四角のまま。
pub(super) fn is_round_dotted(style: LineStyle, width: f32) -> bool {
    style == LineStyle::Dotted && width >= 2.0
}

/// 幅の中に 2 本の帯を持つ種類。
fn is_two_band(style: LineStyle) -> bool {
    matches!(
        style,
        LineStyle::Double | LineStyle::Groove | LineStyle::Ridge
    )
}

/// 辺は上・右・下・左の順、角は左上から時計回り。
pub(super) struct Ring {
    pub(super) size: (f32, f32),
    pub(super) widths: [f32; 4],
    pub(super) radii: [f32; 4],
    /// 線を引かない辺は `None`。
    pub(super) sides: [Option<(LineStyle, [u8; 4])>; 4],
    /// 半透明の枠を 1 つの多角形にまとめてよいか。`clip-path` のある箱は、そちらを保つので偽。
    pub(super) may_clip: bool,
}

fn is_dashed(style: LineStyle) -> bool {
    matches!(style, LineStyle::Dashed | LineStyle::Dotted)
}

/// `len` の道のりに置く、破線・点線の区切り（始まりと終わり）。端数の片が出ないように、
/// 間隔を伸び縮みさせる。`closed` は道のりが輪で、終わりが始めにつながる。そうでなければ
/// 両端は区切りで終わる。区切りの数は 4096 までで、超える長さでは間隔だけが広がる。
pub(super) fn dash_spans(len: f32, width: f32, style: LineStyle, closed: bool) -> Vec<(f32, f32)> {
    // 区切りの数の上限。
    const MAX: usize = 4096;
    if len.is_nan() || len <= 0.0 {
        return Vec::new();
    }
    // 1px より細い線は、区切りの数が増えないように 1px の区切りにする。
    let unit = width.max(1.0);
    let dash = if style == LineStyle::Dotted {
        unit
    } else {
        unit * 3.0
    };
    // 丸い点は、点と同じ幅の間隔を基準にする。
    let gap = if is_round_dotted(style, width) {
        unit
    } else {
        unit * 2.0
    };
    let extra = if closed { 0.0 } else { gap };
    let mut n = (((len + extra) / (dash + gap)).round() as usize).clamp(1, MAX);
    // 間隔が指定の半分より詰まるなら、区切りを減らす。
    let gap_of = |n: usize| {
        let gaps = if closed { n } else { n - 1 };
        (len - n as f32 * dash) / gaps.max(1) as f32
    };
    while n > 1 && gap_of(n) < gap * 0.5 {
        n -= 1;
    }
    if n == 1 {
        let end = if closed { dash.min(len) } else { len };
        return vec![(0.0, end)];
    }
    let step = dash + gap_of(n);
    (0..n)
        .map(|i| {
            let from = i as f32 * step;
            (from, (from + dash).min(len))
        })
        .collect()
}

impl Ring {
    /// 枠を片に分ける。丸い角が無ければ、辺ごとの四角だけになる。
    pub(super) fn pieces(&self) -> Vec<(Piece, [u8; 4])> {
        let (w, h) = self.size;
        let radii = fit_radii(w, h, self.radii);
        let widths: [f32; 4] = std::array::from_fn(|side| {
            if self.sides[side].is_some() {
                self.widths[side].max(0.0)
            } else {
                0.0
            }
        });
        // 角 `c` で、辺 `side` のまっすぐな部分が角から離れて始まる長さ。
        let cut = |side: usize, c: usize| {
            let other = if side == c { (c + 3) % 4 } else { c };
            if radii[c] > 0.0 {
                radii[c].max(widths[other])
            } else if side % 2 == 1
                && self.sides[side].is_some_and(|(style, _)| style == LineStyle::Dashed)
            {
                // 直角の角の四角は上と下の辺が持つ（破線の角を二重に塗らない）。
                widths[other]
            } else {
                0.0
            }
        };
        let sides: Sides = std::array::from_fn(|side| {
            self.sides[side].map(|(style, color)| (style, shades(style, side, color)))
        });
        if let Some(one) = self.translucent_ring(&sides, radii, widths) {
            return vec![one];
        }
        let mut out = Vec::new();
        for side in 0..4 {
            let Some((style, colors)) = sides[side] else {
                continue;
            };
            let width = widths[side];
            if width <= 0.0 || self.pathed(&sides, side, radii, widths) {
                continue;
            }
            // この辺の始めの角と終わりの角（時計回り）。
            let (first, last) = (side, (side + 1) % 4);
            let (from, to) = (cut(side, first), cut(side, last));
            // 上と下は左から、右と左は上から測る。
            let (near, far) = if side < 2 { (from, to) } else { (to, from) };
            let rect = match side {
                0 => (near, 0.0, w - near - far, width),
                1 => (w - width, near, width, h - near - far),
                2 => (near, h - width, w - near - far, width),
                _ => (0.0, near, width, h - near - far),
            };
            if rect.2 > 0.0 && rect.3 > 0.0 {
                // 下と右の辺は、外側が座標の大きい方。
                let outer_last = side == 1 || side == 2;
                out.extend(line_parts(
                    rect,
                    side % 2 == 0,
                    width,
                    style,
                    colors,
                    outer_last,
                ));
            }
        }
        if self.overlaid(&sides, radii) {
            self.miter_overlays(&sides, widths, &mut out);
        }
        for (c, &radius) in radii.iter().enumerate() {
            if radius <= 0.0 {
                continue;
            }
            self.corner(&sides, c, radius, radii, widths, &cut, &mut out);
        }
        self.runs(&sides, radii, widths, &cut, &mut out);
        out
    }

    /// 4 辺が同じ半透明の実線なら、枠全体を外の輪と内の輪の 1 つの多角形にする
    /// （片に分けると、継ぎ目が薄くなるか二重に塗られる）。
    fn translucent_ring(
        &self,
        sides: &Sides,
        radii: [f32; 4],
        widths: [f32; 4],
    ) -> Option<(Piece, [u8; 4])> {
        let (style, [color, _]) = sides[0]?;
        let same = sides.iter().all(|side| *side == sides[0]);
        if !self.may_clip
            || !same
            || color[3] == 255
            || style != LineStyle::Solid
            || widths.iter().any(|w| *w <= 0.0)
        {
            return None;
        }
        let (w, h) = self.size;
        let mut rungs: Vec<Rung> = Vec::new();
        for (c, &radius) in radii.iter().enumerate() {
            if radius > 0.0 {
                let start = 180.0 + 90.0 * c as f32;
                let steps = arc_steps(radius) * 2;
                rungs.extend(arc(
                    self.size,
                    widths,
                    radius,
                    c,
                    (start, start + 90.0),
                    steps,
                ));
            } else {
                let outer = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)][c];
                let inner = [
                    (widths[3], widths[0]),
                    (w - widths[1], widths[0]),
                    (w - widths[1], h - widths[2]),
                    (widths[3], h - widths[2]),
                ][c];
                rungs.push((outer, inner));
            }
        }
        let first = *rungs.first()?;
        let mut points: Vec<Point> = rungs.iter().map(|r| r.0).collect();
        points.push(first.0);
        points.push(first.1);
        points.extend(rungs.iter().rev().map(|r| r.1));
        Some((Piece::Polygon(points), color))
    }

    /// 辺 `side` のまっすぐな部分の、角 `c` の側の端の段。角から `at` 離れる。
    fn end_rung(&self, side: usize, c: usize, at: f32, width: f32) -> Rung {
        let (w, h) = self.size;
        // 角が左か上の端にあるか。
        let near_start = match side {
            0 | 2 => c == 0 || c == 3,
            _ => c == 0 || c == 1,
        };
        let along = |len: f32| if near_start { at } else { len - at };
        match side {
            0 => ((along(w), 0.0), (along(w), width)),
            1 => ((w, along(h)), (w - width, along(h))),
            2 => ((along(w), h), (along(w), h - width)),
            _ => ((0.0, along(h)), (width, along(h))),
        }
    }

    /// 直角の角 `c` の段。外の角と内の角を結ぶ（45 度の境）。
    fn corner_rung(&self, c: usize, widths: [f32; 4]) -> Rung {
        let (w, h) = self.size;
        let outer = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)][c];
        let inner = [
            (widths[3], widths[0]),
            (w - widths[1], widths[0]),
            (w - widths[1], h - widths[2]),
            (widths[3], h - widths[2]),
        ][c];
        (outer, inner)
    }

    /// 角が直角で、どの辺も不透明な 1 本の帯（実線・`inset`・`outset`）か。このときは辺を四角の
    /// まま引き、色の違う角だけに三角を重ねる。辺の直線が多角形の切り抜きの縁で薄くならない。
    fn overlaid(&self, sides: &Sides, radii: [f32; 4]) -> bool {
        self.may_clip
            && radii.iter().all(|r| *r <= 0.0)
            && sides.iter().flatten().all(|&(style, colors)| {
                !is_dashed(style) && !is_two_band(style) && colors[0][3] == 255
            })
    }

    /// [`Ring::overlaid`] の枠の色の違う角。角の四角は後に引く辺の色なので、もう一方の辺の半分を
    /// 三角で重ねる。
    fn miter_overlays(&self, sides: &Sides, widths: [f32; 4], out: &mut Vec<(Piece, [u8; 4])>) {
        // 左上・右上・右下・左下の角で、下になる辺。
        for (c, under) in [0, 0, 1, 2].into_iter().enumerate() {
            let other = if under == c { (c + 3) % 4 } else { c };
            let (Some((_, [color, _])), Some((_, [top, _]))) = (sides[under], sides[other]) else {
                continue;
            };
            if color == top || widths[under] <= 0.0 || widths[other] <= 0.0 {
                continue;
            }
            let (outer, inner) = self.corner_rung(c, widths);
            let third = if under % 2 == 0 {
                (inner.0, outer.1)
            } else {
                (outer.0, inner.1)
            };
            out.push((Piece::Polygon(vec![outer, third, inner]), color));
        }
    }

    /// 上か下の辺 `side` の端で、隣の左か右の辺 `other` が破線か。破線の縦の辺は角の四角の
    /// 外から始まるので、角の四角は上と下の辺が端まで引く。
    fn holds_corner(sides: &Sides, side: usize, other: usize) -> bool {
        side % 2 == 0 && sides[other].is_some_and(|(style, _)| style == LineStyle::Dashed)
    }

    /// 直角の角で、隣の辺と 45 度に分ける必要があるか。隣と色か種類が違うとき、2 本の帯を持つ
    /// とき、半透明のときは、四角を重ねると角の見た目が違う。
    fn mitred(&self, sides: &Sides, side: usize, radii: [f32; 4], widths: [f32; 4]) -> bool {
        let Some((style, colors)) = sides[side] else {
            return false;
        };
        if !self.may_clip || widths[side] <= 0.0 || is_dashed(style) || self.overlaid(sides, radii)
        {
            return false;
        }
        [(side, (side + 3) % 4), ((side + 1) % 4, (side + 1) % 4)]
            .into_iter()
            .any(|(c, other)| {
                radii[c] <= 0.0
                    && widths[other] > 0.0
                    && !Self::holds_corner(sides, side, other)
                    && (sides[other] != sides[side] || is_two_band(style) || colors[0][3] < 255)
            })
    }

    /// 辺を角の半分ずつと合わせて、1 本の道のりで塗るか。破線と点線は区切りを道のりに
    /// 合わせる。半透明の角の丸い辺は、角と直線を分けると継ぎ目に下地が見える。直角の角を
    /// 45 度で分ける辺もこの道を通る。
    fn pathed(&self, sides: &Sides, side: usize, radii: [f32; 4], widths: [f32; 4]) -> bool {
        sides[side].is_some_and(|(style, colors)| {
            is_dashed(style)
                || (self.may_clip
                    && colors[0][3] < 255
                    && (radii[side] > 0.0 || radii[(side + 1) % 4] > 0.0))
                || self.mitred(sides, side, radii, widths)
        })
    }

    /// [`Ring::pathed`] の辺。丸い角を挟んで同じ指定の辺は、1 本の道のりにする。
    fn runs(
        &self,
        sides_of: &Sides,
        radii: [f32; 4],
        widths: [f32; 4],
        cut: &dyn Fn(usize, usize) -> f32,
        out: &mut Vec<(Piece, [u8; 4])>,
    ) {
        let pathed = |side: usize| widths[side] > 0.0 && self.pathed(sides_of, side, radii, widths);
        // 角 `c` で、前の辺と後の辺が 1 本の道のりにつながるか。
        let joins: [bool; 4] = std::array::from_fn(|c| {
            let before = (c + 3) % 4;
            let dashed = sides_of[c].is_some_and(|(style, _)| is_dashed(style));
            (radii[c] > 0.0 || !dashed)
                && pathed(before)
                && pathed(c)
                && sides_of[before] == sides_of[c]
                && widths[before] == widths[c]
        });
        // 点線の角で重なる点は、1 つにする。
        let mut dots: std::collections::HashSet<(i32, i32)> = Default::default();
        let closed = joins.iter().all(|join| *join);
        let starts: Vec<usize> = if closed {
            vec![0]
        } else {
            (0..4).filter(|&s| pathed(s) && !joins[s]).collect()
        };
        for first in starts {
            let Some((style, colors)) = sides_of[first] else {
                continue;
            };
            let mut sides = vec![first];
            while sides.len() < 4 && joins[(sides[sides.len() - 1] + 1) % 4] {
                sides.push((sides[sides.len() - 1] + 1) % 4);
            }
            // 角の弧。`from`・`to` は角の始まりからの度。
            let corner = |c: usize, from: f32, to: f32| {
                let start = 180.0 + 90.0 * c as f32;
                let steps = arc_steps(radii[c]) * ((to - from) / 45.0).round() as usize;
                arc(
                    self.size,
                    widths,
                    radii[c],
                    c,
                    (start + from, start + to),
                    steps,
                )
            };
            let mut rungs: Vec<Rung> = Vec::new();
            for (i, &side) in sides.iter().enumerate() {
                let (c0, c1) = (side, (side + 1) % 4);
                let end = |c: usize| {
                    let other = if side == c { (c + 3) % 4 } else { c };
                    if radii[c] <= 0.0
                        && !is_dashed(style)
                        && !Self::holds_corner(sides_of, side, other)
                    {
                        self.corner_rung(c, widths)
                    } else {
                        self.end_rung(side, c, cut(side, c), widths[side])
                    }
                };
                if radii[c0] > 0.0 {
                    let split = !closed && i == 0 && widths[(side + 3) % 4] > 0.0;
                    rungs.extend(corner(c0, if split { 45.0 } else { 0.0 }, 90.0));
                }
                rungs.push(end(c0));
                rungs.push(end(c1));
                if i + 1 == sides.len() && !closed && radii[c1] > 0.0 {
                    let split = widths[(side + 1) % 4] > 0.0;
                    rungs.extend(corner(c1, 0.0, if split { 45.0 } else { 90.0 }));
                }
            }
            if closed {
                rungs.extend(rungs.first().copied());
            }
            let width = widths[first];
            if !is_dashed(style) {
                out.extend(
                    bands(&rungs, width, style, colors)
                        .into_iter()
                        .map(|(p, color)| (Piece::Polygon(p), color)),
                );
                continue;
            }
            let color = colors[0];
            if is_round_dotted(style, width) {
                // 点は、帯の中ほどの道のりに並べる。
                let middle: Vec<Rung> = rungs
                    .iter()
                    .map(|&(o, i)| (mix(o, i, 0.5), mix(o, i, 0.5)))
                    .collect();
                let at = lengths(&middle);
                let len = at.last().copied().unwrap_or(0.0);
                for (from, to) in dash_spans(len, width, style, closed) {
                    let (x, y) = point_at(&middle, &at, (from + to) / 2.0);
                    let (x, y) = (x - width / 2.0, y - width / 2.0);
                    if dots.insert(((x * 2.0).round() as i32, (y * 2.0).round() as i32)) {
                        out.push((Piece::Dot((x, y, width)), color));
                    }
                }
                continue;
            }
            let at = lengths(&rungs);
            let len = at.last().copied().unwrap_or(0.0);
            // 曲がった区切りは、角ごとに 1 つの多角形にまとめる（描く層の数を抑える）。
            let mut curved: [Vec<Vec<Point>>; 4] = Default::default();
            for span in dash_spans(len, widths[first], style, closed) {
                let points = band(&rungs, &at, span, (0.0, 1.0));
                match as_rect(&points) {
                    Some(rect) => {
                        // 1px の点線は、角の四角の点を 1 つにする。
                        let key = ((rect.0 * 2.0).round() as i32, (rect.1 * 2.0).round() as i32);
                        if style != LineStyle::Dotted || dots.insert(key) {
                            out.push((Piece::Rect(rect), color));
                        }
                    }
                    None => {
                        let (x, y) = points[0];
                        let corner = match (x < self.size.0 / 2.0, y < self.size.1 / 2.0) {
                            (true, true) => 0,
                            (false, true) => 1,
                            (false, false) => 2,
                            (true, false) => 3,
                        };
                        curved[corner].push(points);
                    }
                }
            }
            for group in curved {
                if !group.is_empty() {
                    out.push((Piece::Polygon(bridged(group)), color));
                }
            }
        }
    }

    /// 角 `c` を塗る多角形。
    #[allow(clippy::too_many_arguments)]
    fn corner(
        &self,
        sides: &Sides,
        c: usize,
        radius: f32,
        radii: [f32; 4],
        widths: [f32; 4],
        cut: &dyn Fn(usize, usize) -> f32,
        out: &mut Vec<(Piece, [u8; 4])>,
    ) {
        // 弧の始めに接する辺と、終わりに接する辺。
        let (before, after) = ((c + 3) % 4, c);
        let start = 180.0 + 90.0 * c as f32;
        let present = |side: usize| widths[side] > 0.0;
        // 辺のまっすぐな部分とつなぐ段。同じ色が不透明なら重ねて、継ぎ目を埋める。重ねるのは
        // まっすぐな部分の長さまで（両端の丸い箱で、隣の角の弧の外へ出さない）。
        let join = |side: usize| -> Rung {
            let (w, h) = self.size;
            let opaque = sides[side].is_some_and(|(_, colors)| colors[0][3] == 255);
            let len = if side % 2 == 0 { w } else { h };
            let straight = len - cut(side, side) - cut(side, (side + 1) % 4);
            let overlap = if opaque {
                straight.clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.end_rung(side, c, cut(side, c) + overlap, widths[side])
        };
        let pathed = |side: usize| self.pathed(sides, side, radii, widths);
        let merged = match (sides[before], sides[after]) {
            (Some(a), Some(b)) => {
                a == b
                    && present(before)
                    && present(after)
                    && !pathed(before)
                    && (!is_two_band(a.0) || widths[before] == widths[after])
            }
            _ => false,
        };
        let steps = arc_steps(radius);
        let arc = |from: f32, to: f32| {
            arc(
                self.size,
                widths,
                radius,
                c,
                (start + from, start + to),
                (steps as f32 * (to - from) / 45.0).round() as usize,
            )
        };
        let mut parts: Vec<(usize, Vec<Rung>)> = Vec::new();
        if merged {
            let mut rungs = vec![join(before)];
            rungs.extend(arc(0.0, 90.0));
            rungs.push(join(after));
            parts.push((before, rungs));
        } else {
            // 色の違う角は、後の辺の下へ 1px ほど潜り込ませる（継ぎ目に下地を見せない）。
            let opaque = |side: usize| sides[side].is_some_and(|(_, colors)| colors[0][3] == 255);
            let under = if present(before)
                && present(after)
                && !pathed(after)
                && opaque(before)
                && opaque(after)
            {
                (1.0 / radius).to_degrees().min(20.0)
            } else {
                0.0
            };
            if present(before) && !pathed(before) {
                let mut rungs = vec![join(before)];
                rungs.extend(arc(0.0, if present(after) { 45.0 + under } else { 90.0 }));
                parts.push((before, rungs));
            }
            if present(after) && !pathed(after) {
                let mut rungs = arc(if present(before) { 45.0 } else { 0.0 }, 90.0);
                rungs.push(join(after));
                parts.push((after, rungs));
            }
        }
        for (side, rungs) in parts {
            if let Some((style, colors)) = sides[side] {
                out.extend(
                    bands(&rungs, widths[side], style, colors)
                        .into_iter()
                        .map(|(p, color)| (Piece::Polygon(p), color)),
                );
            }
        }
    }
}

/// 45 度の弧を分ける数。
fn arc_steps(radius: f32) -> usize {
    (radius.sqrt().ceil() as usize).clamp(8, 64)
}

/// 各段までの、外の縁に沿う長さ。
fn lengths(rungs: &[Rung]) -> Vec<f32> {
    let mut at = Vec::with_capacity(rungs.len());
    let mut len = 0.0;
    for (i, rung) in rungs.iter().enumerate() {
        if i > 0 {
            let p = rungs[i - 1].0;
            let (dx, dy) = (rung.0 .0 - p.0, rung.0 .1 - p.1);
            // `hypot` も OS ごとに末尾の桁が違いうる。`sqrt` は違わない。
            len += (dx * dx + dy * dy).sqrt();
        }
        at.push(len);
    }
    at
}

/// 辺が水平と垂直だけの四角形なら、その四角。
fn as_rect(points: &[Point]) -> Option<(f32, f32, f32, f32)> {
    let same = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in points {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    let on_corners = points
        .iter()
        .all(|&(x, y)| (same(x, x0) || same(x, x1)) && (same(y, y0) || same(y, y1)));
    (on_corners && x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// 離れた多角形を、行って戻る幅の無い橋でつないで 1 つにする。
fn bridged(parts: Vec<Vec<Point>>) -> Vec<Point> {
    let mut out = Vec::new();
    let mut starts = Vec::with_capacity(parts.len());
    for part in parts {
        let Some(&start) = part.first() else {
            continue;
        };
        out.extend(part);
        out.push(start);
        starts.push(start);
    }
    out.extend(starts.into_iter().rev().skip(1));
    out
}

/// `corner` の弧の `from` 度から `to` 度までを、`steps` に分けた帯の段。
fn arc(
    (w, h): (f32, f32),
    widths: [f32; 4],
    r: f32,
    corner: usize,
    (from, to): (f32, f32),
    steps: usize,
) -> Vec<Rung> {
    // 角の向き（左なら -1、上なら -1）と、角で接する横の辺・縦の辺。
    let (sx, sy, horizontal, vertical) = match corner {
        0 => (-1.0, -1.0, 0, 3),
        1 => (1.0, -1.0, 0, 1),
        2 => (1.0, 1.0, 2, 1),
        _ => (-1.0, 1.0, 2, 3),
    };
    let cx = if sx < 0.0 { r } else { w - r };
    let cy = if sy < 0.0 { r } else { h - r };
    // 内の縁の半径。負なら、内の角は直角で、縁の位置がそのまま点になる。
    let (rx, ry) = (r - widths[vertical], r - widths[horizontal]);
    (0..=steps)
        .map(|i| {
            let angle = from + (to - from) * i as f32 / steps.max(1) as f32;
            // f32 の三角関数は OS ごとに末尾の桁が違うので、f64 で求めてから丸める。
            let (sin, cos) = f64::from(angle).to_radians().sin_cos();
            let (sin, cos) = (sin as f32, cos as f32);
            let inner_x = cx + sx * if rx > 0.0 { rx * cos.abs() } else { rx };
            let inner_y = cy + sy * if ry > 0.0 { ry * sin.abs() } else { ry };
            ((cx + r * cos, cy + r * sin), (inner_x, inner_y))
        })
        .collect()
}

fn mix(a: Point, b: Point, t: f32) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// `from` から `to`（辺に沿う長さ）までの帯の多角形。`depth` は幅の中の範囲（外が 0、内が 1）。
fn band(rungs: &[Rung], at: &[f32], (from, to): (f32, f32), depth: (f32, f32)) -> Vec<Point> {
    let rung_at = |len: f32| -> Rung {
        let i = at.partition_point(|&a| a < len).clamp(1, at.len() - 1);
        let span = at[i] - at[i - 1];
        let t = if span > 0.0 {
            ((len - at[i - 1]) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (a, b) = (rungs[i - 1], rungs[i]);
        (mix(a.0, b.0, t), mix(a.1, b.1, t))
    };
    let mut cut = vec![rung_at(from)];
    cut.extend(
        rungs
            .iter()
            .zip(at)
            .filter(|(_, &a)| a > from && a < to)
            .map(|(r, _)| *r),
    );
    cut.push(rung_at(to));
    cut.iter()
        .map(|&(o, i)| mix(o, i, depth.0))
        .chain(cut.iter().rev().map(|&(o, i)| mix(o, i, depth.1)))
        .collect()
}

/// 道のりの長さ `len` の所の外の縁の点。
fn point_at(rungs: &[Rung], at: &[f32], len: f32) -> Point {
    let i = at.partition_point(|&a| a < len).clamp(1, at.len() - 1);
    let span = at[i] - at[i - 1];
    let t = if span > 0.0 {
        ((len - at[i - 1]) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    mix(rungs[i - 1].0, rungs[i].0, t)
}

/// 破線でも点線でもない帯を、色ごとの多角形にする。
fn bands(
    rungs: &[Rung],
    width: f32,
    style: LineStyle,
    [outer, inner]: [[u8; 4]; 2],
) -> Vec<(Vec<Point>, [u8; 4])> {
    let at = lengths(rungs);
    let all = (0.0, at.last().copied().unwrap_or(0.0));
    match style {
        LineStyle::None | LineStyle::Hidden => Vec::new(),
        LineStyle::Double if width >= 3.0 => {
            let line = (width / 3.0).max(1.0) / width;
            vec![
                (band(rungs, &at, all, (0.0, line)), outer),
                (band(rungs, &at, all, (1.0 - line, 1.0)), outer),
            ]
        }
        LineStyle::Groove | LineStyle::Ridge if width >= 2.0 => vec![
            (band(rungs, &at, all, (0.0, 0.5)), outer),
            (band(rungs, &at, all, (0.5, 1.0)), inner),
        ],
        _ => vec![(band(rungs, &at, all, (0.0, 1.0)), outer)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 区切りは端数の片を出さない（両端は区切りで終わり、間隔は指定の半分より詰まらない）。
    #[test]
    fn dashes_are_fitted_to_the_length() {
        for style in [LineStyle::Dashed, LineStyle::Dotted] {
            for closed in [false, true] {
                for tenths in 30..2000 {
                    let len = tenths as f32 * 0.1;
                    let spans = dash_spans(len, 2.0, style, closed);
                    let dash = if style == LineStyle::Dotted { 2.0 } else { 6.0 };
                    let min_gap = if style == LineStyle::Dotted {
                        0.99
                    } else {
                        1.99
                    };
                    assert_eq!(spans[0].0, 0.0);
                    if spans.len() == 1 {
                        continue;
                    }
                    for span in &spans {
                        assert!((span.1 - span.0 - dash).abs() < 0.01, "{len}: {spans:?}");
                    }
                    for pair in spans.windows(2) {
                        assert!(pair[1].0 - pair[0].1 >= min_gap, "{len}: {spans:?}");
                    }
                    let end = spans[spans.len() - 1].1;
                    let gap = spans[1].0 - spans[0].1;
                    let want = if closed { len - gap } else { len };
                    assert!((end - want).abs() < 0.01, "{len}: {end} {want}");
                }
            }
        }
    }
}
