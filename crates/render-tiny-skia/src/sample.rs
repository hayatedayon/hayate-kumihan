//! 画像の画素を、描く大きさに合わせて取り出す。縮む軸は面積の平均、広がる軸は双線形
//! （`image-rendering: pixelated` では最近傍）。切り抜きの外の画素は読まない。
//!
//! 画素は乗算済みなので、そのまま重みを付けて混ぜても透明な縁は黒ずまない。

use hayate_kumihan::display::{DecodedImage, PixelFormat};
use hayate_kumihan::CancelToken;

use crate::stopped;

/// 1 つの軸で、描く画素 1 つに混ぜる画素の数の上限。これより大きく縮めるときは間を空けて
/// 読むので、描く手間は描く画素の数で抑えられる。
const MAX_TAPS: usize = 8;

/// 重みの合計。
const ONE: u32 = 1 << 14;

/// 1 回に作る行の数。作った画素を持つ量を抑える。
const BAND: u32 = 64;

/// 軸の上の、切り抜く範囲（元の画素）。
#[derive(Clone, Copy)]
pub(crate) struct Span {
    pub(crate) start: f32,
    pub(crate) length: f32,
}

/// 描く画素 1 つの、混ぜる画素と重み。
#[derive(Clone, Copy)]
struct Taps {
    count: usize,
    at: [u32; MAX_TAPS],
    weight: [u16; MAX_TAPS],
}

/// 隣り合う 2 画素を混ぜる列の組。
#[derive(Clone, Copy)]
struct Tap2 {
    start: u32,
    w: [u16; 2],
}

/// 隣り合う 3 画素を混ぜる列の組。
#[derive(Clone, Copy)]
struct Tap3 {
    start: u32,
    w: [u16; 3],
}

/// 箱の長さ `boxed` のうち `from..to` の画素の [`Taps`]。`size` は元の画素の数。
fn taps(span: Span, size: u32, boxed: f64, from: u32, to: u32, pixelated: bool) -> Vec<Taps> {
    (from..to)
        .map(taps_at(span, size, boxed, pixelated))
        .collect()
}

/// [`taps`] の 1 画素分。
fn taps_at(span: Span, size: u32, boxed: f64, pixelated: bool) -> impl Fn(u32) -> Taps {
    let (start, length) = (f64::from(span.start), f64::from(span.length));
    // 切り抜きに掛かる画素だけを読む。
    let last = ((start + length - 1e-3).ceil() - 1.0).clamp(0.0, f64::from(size - 1)) as u32;
    let first = (start + 1e-3).floor().clamp(0.0, f64::from(last)) as u32;
    let inside = move |p: f64| p.clamp(f64::from(first), f64::from(last)) as u32;
    let step = length / boxed;
    move |i| {
        let mut taps = Taps {
            count: 0,
            at: [0; MAX_TAPS],
            weight: [0; MAX_TAPS],
        };
        let mut add = |at: u32, weight: u32| {
            if weight > 0 {
                taps.at[taps.count] = at;
                taps.weight[taps.count] = weight as u16;
                taps.count += 1;
            }
        };
        if step > 1.0 + 1e-6 {
            let a = start + f64::from(i) * step;
            let b = a + step;
            let covered = (b.ceil() - a.floor()) as usize;
            if covered <= MAX_TAPS {
                // 端の画素は重なりの分だけ。丸めの余りは最後の画素が取る。
                let mut left = ONE;
                let mut p = a.floor();
                for n in 0..covered {
                    let overlap = (b.min(p + 1.0) - a.max(p)).max(0.0);
                    let weight = if n + 1 == covered {
                        left
                    } else {
                        ((overlap / step * f64::from(ONE)).round() as u32).min(left)
                    };
                    left -= weight;
                    add(inside(p), weight);
                    p += 1.0;
                }
            } else {
                for n in 0..MAX_TAPS {
                    let at = a + (n as f64 + 0.5) * step / MAX_TAPS as f64;
                    add(inside(at.floor()), ONE / MAX_TAPS as u32);
                }
            }
        } else if pixelated {
            add(inside((start + (f64::from(i) + 0.5) * step).floor()), ONE);
        } else {
            let at = start + (f64::from(i) + 0.5) * step - 0.5;
            let low = at.floor();
            let high = (((at - low) * f64::from(ONE)).round() as u32).min(ONE);
            add(inside(low), ONE - high);
            add(inside(low + 1.0), high);
        }
        taps
    }
}

/// 描く元の画素。
#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    /// 乗算済みの RGBA。
    Rgba(tiny_skia::PixmapRef<'a>),
    /// 不透明の灰。1 画素 1 バイト。
    Gray {
        data: &'a [u8],
        width: u32,
        height: u32,
    },
}

impl<'a> Source<'a> {
    /// `image` の画素。大きさと画素の量が合わないときと、知らない形は `None`。
    pub(crate) fn of(image: &'a DecodedImage) -> Option<Self> {
        let (width, height) = (image.width(), image.height());
        match image.format() {
            PixelFormat::Rgba8Premultiplied => {
                tiny_skia::PixmapRef::from_bytes(image.pixels(), width, height).map(Source::Rgba)
            }
            PixelFormat::Gray8 => Some(Source::Gray {
                data: image.pixels(),
                width,
                height,
            }),
            _ => None,
        }
    }

    fn width(&self) -> u32 {
        match self {
            Source::Rgba(pixels) => pixels.width(),
            Source::Gray { width, .. } => *width,
        }
    }

    fn height(&self) -> u32 {
        match self {
            Source::Rgba(pixels) => pixels.height(),
            Source::Gray { height, .. } => *height,
        }
    }
}

/// 列の全部の [`Taps`] を、混ぜる画素の並び方に合わせて詰めた物。
enum ColTaps {
    /// どの列も、続く 2 画素を半分ずつ混ぜる（2 分の 1 の縮小）。
    Half {
        start: usize,
        len: usize,
    },
    /// どの列も、隣り合う 2 画素までを混ぜる。
    N2(Vec<Tap2>),
    /// どの列も、隣り合う 3 画素までを混ぜる。
    N3(Vec<Tap3>),
    Many(Vec<Taps>),
}

/// どの列も隣り合う 2 画素に収まれば、詰めて返す。`start + 1` は `size` より小さい。
fn try_pack_n2(columns: &[Taps], size: u32) -> Option<Vec<Tap2>> {
    if size < 2 {
        return None;
    }
    let mut out = Vec::with_capacity(columns.len());
    for t in columns {
        if t.count == 0 {
            out.push(Tap2 {
                start: 0,
                w: [0; 2],
            });
            continue;
        }
        let (mut lo, mut hi) = (u32::MAX, 0u32);
        for &a in &t.at[..t.count] {
            lo = lo.min(a);
            hi = hi.max(a);
        }
        if hi - lo > 1 {
            return None;
        }
        let start = lo.min(size - 2);
        let mut w = [0u16; 2];
        for (&a, &wt) in t.at[..t.count].iter().zip(&t.weight[..t.count]) {
            w[(a - start) as usize] += wt;
        }
        out.push(Tap2 { start, w });
    }
    Some(out)
}

/// どの列も隣り合う 3 画素に収まれば、詰めて返す。`start + 2` は `size` より小さい。
fn try_pack_n3(columns: &[Taps], size: u32) -> Option<Vec<Tap3>> {
    if size < 3 {
        return None;
    }
    let mut out = Vec::with_capacity(columns.len());
    for t in columns {
        if t.count == 0 {
            out.push(Tap3 {
                start: 0,
                w: [0; 3],
            });
            continue;
        }
        let (mut lo, mut hi) = (u32::MAX, 0u32);
        for &a in &t.at[..t.count] {
            lo = lo.min(a);
            hi = hi.max(a);
        }
        if hi - lo > 2 {
            return None;
        }
        let start = lo.min(size - 3);
        let mut w = [0u16; 3];
        for (&a, &wt) in t.at[..t.count].iter().zip(&t.weight[..t.count]) {
            w[(a - start) as usize] += wt;
        }
        out.push(Tap3 { start, w });
    }
    Some(out)
}

impl ColTaps {
    fn from_taps(columns: Vec<Taps>, size: u32) -> Self {
        if let Some(v) = try_pack_n2(&columns, size) {
            let half = (ONE / 2) as u16;
            if let Some(first) = v.first() {
                let s0 = first.start as usize;
                let ok = v
                    .iter()
                    .enumerate()
                    .all(|(i, t)| t.start as usize == s0 + i * 2 && t.w == [half, half]);
                let end = v.len().checked_mul(2).and_then(|n| s0.checked_add(n));
                if ok && end.is_some_and(|e| e <= size as usize) {
                    return ColTaps::Half {
                        start: s0,
                        len: v.len(),
                    };
                }
            }
            return ColTaps::N2(v);
        }
        if let Some(v) = try_pack_n3(&columns, size) {
            return ColTaps::N3(v);
        }
        ColTaps::Many(columns)
    }
    fn len(&self) -> usize {
        match self {
            ColTaps::Half { len, .. } => *len,
            ColTaps::N2(v) => v.len(),
            ColTaps::N3(v) => v.len(),
            ColTaps::Many(v) => v.len(),
        }
    }
}

/// 8 つの値を、重みを付けて 2 つずつ混ぜる。重みは [`ONE`] までなので `i16` に収まる。
#[inline]
fn mix2_x8(a0: [i16; 8], a1: [i16; 8], w0: [i16; 8], w1: [i16; 8], dst: &mut [u16]) {
    for i in 0..8 {
        let s = (ONE as i32 >> 7)
            + i32::from(a0[i]) * i32::from(w0[i])
            + i32::from(a1[i]) * i32::from(w1[i]);
        dst[i] = (s >> 6) as u16;
    }
}

/// 8 つの値を、重みを付けて 3 つずつ混ぜる。
#[inline]
fn mix3_x8(
    a0: [i16; 8],
    a1: [i16; 8],
    a2: [i16; 8],
    w0: [i16; 8],
    w1: [i16; 8],
    w2: [i16; 8],
    dst: &mut [u16],
) {
    for i in 0..8 {
        let s = (ONE as i32 >> 7)
            + i32::from(a0[i]) * i32::from(w0[i])
            + i32::from(a1[i]) * i32::from(w1[i])
            + i32::from(a2[i]) * i32::from(w2[i]);
        dst[i] = (s >> 6) as u16;
    }
}

/// 隣り合う 2 画素を 1:1 で混ぜる（2 分の 1 縮小）。
/// `((ONE >> 7) + p0 * (ONE / 2) + p1 * (ONE / 2)) >> 6 == ((p0 + p1) << 7) + 2`。
// `as_chunks_mut::<8>()` は自動ベクトル化を妨げて命令数が増えるため `chunks_exact_mut` を使う。
#[allow(clippy::chunks_exact_to_as_chunks)]
fn across_half<const C: usize>(row: &[u8], start: usize, len: usize, out: &mut [u16]) {
    let pixels = row.as_chunks::<C>().0;
    let Some(slice) = len
        .checked_mul(2)
        .and_then(|n| start.checked_add(n))
        .and_then(|e| pixels.get(start..e))
    else {
        for (i, dst) in out.as_chunks_mut::<C>().0.iter_mut().take(len).enumerate() {
            let p0 = pixels.get(start + i * 2).copied().unwrap_or([0; C]);
            let p1 = pixels.get(start + i * 2 + 1).copied().unwrap_or([0; C]);
            for c in 0..C {
                dst[c] = ((u16::from(p0[c]) + u16::from(p1[c])) << 7) + 2;
            }
        }
        return;
    };
    let pairs = slice.as_chunks::<2>().0;
    let mut p_it = pairs.chunks_exact(8 / C);
    let mut o_it = out.chunks_exact_mut(8);
    for (pc, dst8) in p_it.by_ref().zip(o_it.by_ref()) {
        let (mut a0, mut a1) = ([0u16; 8], [0u16; 8]);
        for (k, pair) in pc.iter().enumerate() {
            for c in 0..C {
                a0[k * C + c] = u16::from(pair[0][c]);
                a1[k * C + c] = u16::from(pair[1][c]);
            }
        }
        for i in 0..8 {
            dst8[i] = ((a0[i] + a1[i]) << 7) + 2;
        }
    }
    for (pair, dst) in p_it
        .remainder()
        .iter()
        .zip(o_it.into_remainder().chunks_exact_mut(C))
    {
        for c in 0..C {
            dst[c] = ((u16::from(pair[0][c]) + u16::from(pair[1][c])) << 7) + 2;
        }
    }
}

#[allow(clippy::chunks_exact_to_as_chunks)]
fn across_n2<const C: usize>(row: &[u8], cols: &[Tap2], size: usize, out: &mut [u16]) {
    let pixels = row.as_chunks::<C>().0;
    if pixels.len() < size {
        for (t, dst) in cols.iter().zip(out.as_chunks_mut::<C>().0) {
            let p0 = pixels.get(t.start as usize).copied().unwrap_or([0; C]);
            let p1 = pixels.get(t.start as usize + 1).copied().unwrap_or([0; C]);
            for c in 0..C {
                let s = (ONE >> 7)
                    + u32::from(p0[c]) * u32::from(t.w[0])
                    + u32::from(p1[c]) * u32::from(t.w[1]);
                dst[c] = (s >> 6) as u16;
            }
        }
        return;
    }
    let mut col_it = cols.chunks_exact(8 / C);
    let mut o_it = out.chunks_exact_mut(8);
    for (tc, dst8) in col_it.by_ref().zip(o_it.by_ref()) {
        let (mut a0, mut a1, mut w0, mut w1) = ([0i16; 8], [0i16; 8], [0i16; 8], [0i16; 8]);
        for (k, t) in tc.iter().enumerate() {
            let pair = &pixels[t.start as usize..t.start as usize + 2];
            for c in 0..C {
                a0[k * C + c] = i16::from(pair[0][c]);
                a1[k * C + c] = i16::from(pair[1][c]);
                w0[k * C + c] = t.w[0] as i16;
                w1[k * C + c] = t.w[1] as i16;
            }
        }
        mix2_x8(a0, a1, w0, w1, dst8);
    }
    for (t, dst) in col_it
        .remainder()
        .iter()
        .zip(o_it.into_remainder().chunks_exact_mut(C))
    {
        let pair = &pixels[t.start as usize..t.start as usize + 2];
        for c in 0..C {
            let v = (ONE >> 7)
                + u32::from(pair[0][c]) * u32::from(t.w[0])
                + u32::from(pair[1][c]) * u32::from(t.w[1]);
            dst[c] = (v >> 6) as u16;
        }
    }
}

#[allow(clippy::chunks_exact_to_as_chunks)]
fn across_n3<const C: usize>(row: &[u8], cols: &[Tap3], size: usize, out: &mut [u16]) {
    let pixels = row.as_chunks::<C>().0;
    if pixels.len() < size {
        for (t, dst) in cols.iter().zip(out.as_chunks_mut::<C>().0) {
            let mut s = [ONE >> 7; C];
            for k in 0..3 {
                if let Some(p) = pixels.get(t.start as usize + k) {
                    for c in 0..C {
                        s[c] += u32::from(p[c]) * u32::from(t.w[k]);
                    }
                }
            }
            for c in 0..C {
                dst[c] = (s[c] >> 6) as u16;
            }
        }
        return;
    }
    let mut col_it = cols.chunks_exact(8 / C);
    let mut o_it = out.chunks_exact_mut(8);
    for (tc, dst8) in col_it.by_ref().zip(o_it.by_ref()) {
        let (mut a0, mut a1, mut a2) = ([0i16; 8], [0i16; 8], [0i16; 8]);
        let (mut w0, mut w1, mut w2) = ([0i16; 8], [0i16; 8], [0i16; 8]);
        for (k, t) in tc.iter().enumerate() {
            let tri = &pixels[t.start as usize..t.start as usize + 3];
            for c in 0..C {
                a0[k * C + c] = i16::from(tri[0][c]);
                a1[k * C + c] = i16::from(tri[1][c]);
                a2[k * C + c] = i16::from(tri[2][c]);
                w0[k * C + c] = t.w[0] as i16;
                w1[k * C + c] = t.w[1] as i16;
                w2[k * C + c] = t.w[2] as i16;
            }
        }
        mix3_x8(a0, a1, a2, w0, w1, w2, dst8);
    }
    for (t, dst) in col_it
        .remainder()
        .iter()
        .zip(o_it.into_remainder().chunks_exact_mut(C))
    {
        let tri = &pixels[t.start as usize..t.start as usize + 3];
        for c in 0..C {
            let v = (ONE >> 7)
                + u32::from(tri[0][c]) * u32::from(t.w[0])
                + u32::from(tri[1][c]) * u32::from(t.w[1])
                + u32::from(tri[2][c]) * u32::from(t.w[2]);
            dst[c] = (v >> 6) as u16;
        }
    }
}

fn across_col<const C: usize>(row: &[u8], cols: &ColTaps, size: usize, out: &mut [u16]) {
    match cols {
        ColTaps::Half { start, len } => across_half::<C>(row, *start, *len, out),
        ColTaps::N2(c) => across_n2::<C>(row, c, size, out),
        ColTaps::N3(c) => across_n3::<C>(row, c, size, out),
        ColTaps::Many(c) => across::<C>(row, c, out),
    }
}

/// 元の 1 行を横に混ぜる（8 ビットの小数を付けた値）。`C` は 1 画素のバイト数。混ぜる画素が
/// [`MAX_TAPS`] より少ない列は、余る分の重みが 0。
fn across<const C: usize>(row: &[u8], columns: &[Taps], out: &mut [u16]) {
    for (taps, out) in columns.iter().zip(out.as_chunks_mut::<C>().0) {
        let mut sum = [ONE >> 7; C];
        for (&at, &weight) in taps.at.iter().zip(&taps.weight) {
            let pixel = row
                .get(at as usize * C..)
                .and_then(<[u8]>::first_chunk::<C>);
            if let Some(pixel) = pixel {
                for (sum, &value) in sum.iter_mut().zip(pixel) {
                    // 重みは 16 ビットに収まる。16 ビット同士の掛け算にすると、まとめて計算できる。
                    *sum += u32::from(u16::from(value)) * u32::from(weight);
                }
            }
        }
        for (out, sum) in out.iter_mut().zip(sum) {
            *out = (sum >> 6) as u16;
        }
    }
}

/// Where the tiles of a repeating picture lie, in the pixels of the pixmap.
#[derive(Clone, Copy)]
pub(crate) struct Tile {
    /// The corner of one tile.
    pub(crate) start: (f32, f32),
    pub(crate) size: (f32, f32),
    /// The distance to the next tile; `None`: one tile.
    pub(crate) step: (Option<f32>, Option<f32>),
}

/// The pixels of `from..to` along one axis that a tile covers, each with how
/// far into its tile it is and how many pixels that tile takes. The edges of
/// every tile are rounded to whole pixels, as the edges of a single picture
/// are, so the work goes with the pixels and not with the number of tiles.
fn covered(
    (from, to): (i64, i64),
    start: f32,
    size: f32,
    step: Option<f32>,
) -> Vec<(i64, u32, u32)> {
    let (start, size) = (f64::from(start), f64::from(size));
    let step = step.map(f64::from).filter(|step| *step > 0.0);
    let edges = |nth: f64| {
        let at = start + nth * step.unwrap_or(0.0);
        let low = (at + 0.5).floor() as i64;
        // すき間なく並ぶときは、次の 1 枚の始まりと同じ式で終わりを出す。
        let end = match step {
            Some(step) if step == size => start + (nth + 1.0) * step,
            _ => at + size,
        };
        (low, ((end + 0.5).floor() as i64).max(low + 1))
    };
    (from..to)
        .filter_map(|pixel| {
            let nth = step.map_or(0.0, |step| ((pixel as f64 + 0.5 - start) / step).floor());
            let (mut low, mut high) = edges(nth);
            if pixel < low && step.is_some() {
                (low, high) = edges(nth - 1.0);
            }
            (low <= pixel && pixel < high)
                .then(|| (pixel, (pixel - low) as u32, (high - low) as u32))
        })
        .collect()
}

/// [`draw`] for a picture laid in tiles over `area`: only the pixels of the
/// area are written, each from the tile it falls on.
pub(crate) fn draw_tiled(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    source: Source<'_>,
    (left, top, width, height): (f32, f32, f32, f32),
    tile: Tile,
    (crop_x, crop_y): (Span, Span),
    pixelated: bool,
    cancel: Option<&CancelToken>,
) {
    let numbers = [
        left,
        top,
        width,
        height,
        tile.start.0,
        tile.start.1,
        tile.size.0,
        tile.size.1,
    ];
    if !numbers.iter().all(|v| v.is_finite()) || source.width() == 0 || source.height() == 0 {
        return;
    }
    let within = |start: f32, length: f32, limit: u32| {
        let clamp = |v: f32| (v as i64).clamp(0, i64::from(limit));
        (clamp(start), clamp(start + length))
    };
    let across = covered(
        within(left, width, pixmap.width()),
        tile.start.0,
        tile.size.0,
        tile.step.0,
    );
    let down = covered(
        within(top, height, pixmap.height()),
        tile.start.1,
        tile.size.1,
        tile.step.1,
    );
    let (Some(&(first, ..)), Some(&(last, ..))) = (across.first(), across.last()) else {
        return;
    };
    let span = (last - first + 1) as usize;
    // 小さい 1 枚の並びが画素の上で繰り返せば、1 周分だけ混ぜて写す。
    let kept = match (kept_period(tile.step.0), kept_period(tile.step.1)) {
        (Some(x), Some(y)) => Some((Period::of(&across, x), Period::of(&down, y))),
        _ => None,
    };
    let tapped = |crop: Span, size: u32, pixels: &[(i64, u32, u32)]| {
        pixels
            .iter()
            .map(|&(_, into, length)| taps_at(crop, size, f64::from(length), pixelated)(into))
            .collect::<Vec<_>>()
    };
    let (mixed_across, mixed_down) = match &kept {
        Some((x, y)) => (&across[..x.count], &down[..y.count]),
        None => (&across[..], &down[..]),
    };
    let columns = tapped(crop_x, source.width(), mixed_across);
    let rows = tapped(crop_y, source.height(), mixed_down);
    if rows.is_empty() {
        return;
    }
    let count = columns.len();
    let columns = ColTaps::from_taps(columns, source.width());
    // 混ぜた帯を、すき間を透明にした帯に写して置く。行にすき間があれば、そこで帯を分ける。
    let mut spread = Vec::new();
    let mut cell = Vec::new();
    let mut put = |band: &[u8], at: i64, channels: usize| {
        if kept.is_some() {
            cell.extend_from_slice(band);
            return;
        }
        let lines = &down[at as usize..][..band.len() / (count * channels)];
        let mut from = 0;
        for run in lines.chunk_by(|a, b| a.0 + 1 == b.0) {
            spread.clear();
            spread.resize(run.len() * span * 4, 0);
            for row in spread.chunks_exact_mut(span * 4) {
                for &(x, ..) in &across {
                    let to = &mut row[(x - first) as usize * 4..][..4];
                    put_pixel(to, &band[from..from + channels]);
                    from += channels;
                }
            }
            put_rgba(pixmap, &spread, span, (first, run[0].0));
        }
    };
    let channels = match source {
        Source::Rgba(pixels) => {
            mix::<4>(
                pixels.data(),
                source.width(),
                &columns,
                &rows,
                cancel,
                |band, at| put(band, at, 4),
            );
            4
        }
        Source::Gray { data, .. } => {
            mix::<1>(data, source.width(), &columns, &rows, cancel, |band, at| {
                put(band, at, 1)
            });
            1
        }
    };
    let Some((x, y)) = kept else {
        return;
    };
    // 取りやめて帯がそろわないときは写さない。
    if cell.len() != x.count * y.count * channels {
        return;
    }
    for &(line, ..) in &down {
        if stopped(cancel) {
            return;
        }
        let from = y.at(line) * x.count * channels;
        spread.clear();
        spread.resize(span * 4, 0);
        for &(column, ..) in &across {
            let to = &mut spread[(column - first) as usize * 4..][..4];
            put_pixel(to, &cell[from + x.at(column) * channels..][..channels]);
        }
        put_rgba(pixmap, &spread, span, (first, line));
    }
}

/// 灰か RGBA の 1 画素を RGBA で置く。
#[inline]
fn put_pixel(to: &mut [u8], pixel: &[u8]) {
    match *pixel {
        [gray] => to.copy_from_slice(&[gray, gray, gray, 255]),
        _ => to.copy_from_slice(pixel),
    }
}

/// 混ぜた物を覚えて写す、1 周の上限（画素）。
const KEPT_STEP: f32 = 64.0;

/// 覆う画素の並びが繰り返す長さ。間隔が半画素や 4 分の 1 画素の端数を持つときは、
/// 2 枚か 4 枚で 1 周になる（1.25 倍や 1.5 倍の拡大で出る）。
fn kept_period(step: Option<f32>) -> Option<i64> {
    let step = step.filter(|step| *step >= 1.0)?;
    [1.0, 2.0, 4.0]
        .iter()
        .map(|tiles| step * tiles)
        .find(|period| period.fract() == 0.0)
        .filter(|period| *period <= KEPT_STEP)
        .map(|period| period as i64)
}

/// 1 つの向きで繰り返す、覆う画素の並びの 1 周分。
struct Period {
    first: i64,
    length: i64,
    /// 1 周の中の覆う画素の数。
    count: usize,
    /// 1 周の中の場所ごとの、覆う画素の番号。
    places: Vec<usize>,
}

impl Period {
    /// `pixels` は [`covered`] の出力で、空でない。
    fn of(pixels: &[(i64, u32, u32)], length: i64) -> Self {
        let first = pixels.first().map_or(0, |p| p.0);
        let mut places = vec![0; length as usize];
        let mut count = 0;
        for &(pixel, ..) in pixels.iter().take_while(|p| p.0 < first + length) {
            places[(pixel - first) as usize] = count;
            count += 1;
        }
        Self {
            first,
            length,
            count,
            places,
        }
    }

    /// `pixel` に写す、1 周の中の画素の番号。
    fn at(&self, pixel: i64) -> usize {
        self.places[((pixel - self.first) % self.length) as usize]
    }
}

/// `source` の `crop` を、左上が `(left, top)` で大きさが `(width, height)` の箱（画素の境に
/// 合わせた物）に描く。
pub(crate) fn draw(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    source: Source<'_>,
    (left, top, width, height): (f32, f32, f32, f32),
    (crop_x, crop_y): (Span, Span),
    pixelated: bool,
    cancel: Option<&CancelToken>,
) {
    if ![left, top, width, height].iter().all(|v| v.is_finite())
        || source.width() == 0
        || source.height() == 0
    {
        return;
    }
    // 切り抜きの無い元の大きさの画像は、混ぜずにそのまま置く。
    let whole = |span: Span, size: u32, boxed: f32| {
        span.start == 0.0 && span.length == size as f32 && boxed == size as f32
    };
    if whole(crop_x, source.width(), width) && whole(crop_y, source.height(), height) {
        match source {
            Source::Rgba(source) => {
                let at = (i64::from(left as i32), i64::from(top as i32));
                put_rgba(pixmap, source.data(), source.width() as usize, at);
            }
            // 不透明な画素を重ねた結果は、その画素そのもの。
            Source::Gray { data, width, .. } => {
                let at = (i64::from(left as i32), i64::from(top as i32));
                copy_gray_rows(pixmap, data, width as usize, at);
            }
        }
        return;
    }
    // 箱のうち、描く先に入る所（箱の中の位置）。
    let visible = |start: f32, length: f32, limit: u32| {
        let from = (-start).max(0.0).min(length);
        let to = (limit as f32 - start).max(0.0).min(length);
        (from as u32, to as u32)
    };
    let (x0, x1) = visible(left, width, pixmap.width());
    let (y0, y1) = visible(top, height, pixmap.height());
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let columns = taps(crop_x, source.width(), f64::from(width), x0, x1, pixelated);
    let rows = taps(
        crop_y,
        source.height(),
        f64::from(height),
        y0,
        y1,
        pixelated,
    );
    let at = (
        (left as i64).saturating_add(i64::from(x0)),
        (top as i64).saturating_add(i64::from(y0)),
    );
    let col_len = columns.len();
    let columns = ColTaps::from_taps(columns, source.width());
    match source {
        Source::Rgba(pixels) => {
            mix::<4>(
                pixels.data(),
                source.width(),
                &columns,
                &rows,
                cancel,
                |band, first| {
                    put_rgba(pixmap, band, col_len, (at.0, at.1.saturating_add(first)));
                },
            );
        }
        Source::Gray { data, .. } => {
            mix::<1>(
                data,
                source.width(),
                &columns,
                &rows,
                cancel,
                |band, first| {
                    copy_gray_rows(pixmap, band, col_len, (at.0, at.1.saturating_add(first)));
                },
            );
        }
    }
}

/// 元の画素 `data`（幅 `source_width`、1 画素 `C` バイト）を、`columns` と `rows` のとおりに混ぜる。
/// できた行は [`BAND`] 行ずつ、始めの行の番号と一緒に `put` に渡す。
fn mix<const C: usize>(
    data: &[u8],
    source_width: u32,
    columns: &ColTaps,
    rows: &[Taps],
    cancel: Option<&CancelToken>,
    mut put: impl FnMut(&[u8], i64),
) {
    let across_width = columns.len() * C;
    if across_width == 0 {
        return;
    }
    let stride = (source_width as usize).saturating_mul(C);
    // 横に混ぜた行。隣の行は同じ元の行を使うので、少しだけ覚える。
    let mut kept: Vec<(u32, Vec<u16>)> = Vec::new();
    let mut next = 0;
    let mut sum = Vec::new();
    let mut band = vec![0u8; rows.len().min(BAND as usize) * across_width];
    for (start, rows) in (0..).step_by(BAND as usize).zip(rows.chunks(BAND as usize)) {
        if stopped(cancel) {
            return;
        }
        let band_slice = &mut band[..rows.len() * across_width];
        for (taps, out_row) in rows.iter().zip(band_slice.chunks_exact_mut(across_width)) {
            let mut slots = [0usize; MAX_TAPS];
            let needed = &taps.at[..taps.count];
            for (slot_out, &at) in slots.iter_mut().zip(needed) {
                let (s, fresh) = slot_for(&mut kept, &mut next, needed, at, across_width);
                if fresh {
                    let row = (at as usize)
                        .checked_mul(stride)
                        .and_then(|f| data.get(f..f.checked_add(stride)?))
                        .unwrap_or_default();
                    across_col::<C>(row, columns, source_width as usize, &mut kept[s].1);
                }
                *slot_out = s;
            }
            blend_row(
                &kept,
                &slots[..taps.count],
                &taps.weight[..taps.count],
                &mut sum,
                out_row,
            );
        }
        put(&band[..rows.len() * across_width], start);
    }
}

/// 横に混ぜた行の控えから `at` を探し、無ければ `needed` に含まれない枠を空けて返す。
fn slot_for(
    kept: &mut Vec<(u32, Vec<u16>)>,
    next: &mut usize,
    needed: &[u32],
    at: u32,
    width: usize,
) -> (usize, bool) {
    if let Some(pos) = kept.iter().position(|(r, _)| *r == at) {
        return (pos, false);
    }
    if kept.len() <= MAX_TAPS {
        kept.push((at, vec![0; width]));
        return (kept.len() - 1, true);
    }
    loop {
        *next = (*next + 1) % kept.len();
        if !needed.contains(&kept[*next].0) {
            kept[*next].0 = at;
            return (*next, true);
        }
    }
}

/// 横に混ぜた行 `slots` を縦に混ぜ、1 行の画素にする。2 行を混ぜるときが一番多い。
fn blend_row(
    kept: &[(u32, Vec<u16>)],
    slots: &[usize],
    weights: &[u16],
    sum: &mut Vec<u32>,
    out: &mut [u8],
) {
    let base = ONE >> 1 << 8;
    if slots.len() == 2 {
        let (w0, w1) = (u32::from(weights[0]), u32::from(weights[1]));
        let (r0, r1) = (&kept[slots[0]].1, &kept[slots[1]].1);
        if w0 == ONE / 2 && w1 == ONE / 2 {
            for ((d, &v0), &v1) in out.iter_mut().zip(r0).zip(r1) {
                *d = ((u32::from(v0) + u32::from(v1) + 256) >> 9) as u8;
            }
        } else {
            for ((d, &v0), &v1) in out.iter_mut().zip(r0).zip(r1) {
                *d = ((base + u32::from(v0) * w0 + u32::from(v1) * w1) >> 22) as u8;
            }
        }
        return;
    }
    blend_row_more(kept, slots, weights, sum, out);
}

/// [`blend_row`] の、2 行でないとき。
fn blend_row_more(
    kept: &[(u32, Vec<u16>)],
    slots: &[usize],
    weights: &[u16],
    sum: &mut Vec<u32>,
    out: &mut [u8],
) {
    let base = ONE >> 1 << 8;
    if slots.len() == 3 {
        let (w0, w1, w2) = (
            u32::from(weights[0]),
            u32::from(weights[1]),
            u32::from(weights[2]),
        );
        let (r0, r1, r2) = (&kept[slots[0]].1, &kept[slots[1]].1, &kept[slots[2]].1);
        for (((d, &v0), &v1), &v2) in out.iter_mut().zip(r0).zip(r1).zip(r2) {
            *d =
                ((base + u32::from(v0) * w0 + u32::from(v1) * w1 + u32::from(v2) * w2) >> 22) as u8;
        }
        return;
    }
    sum.resize(out.len(), 0);
    sum.fill(base);
    for (&s, &w) in slots.iter().zip(weights) {
        let w = u32::from(w);
        for (acc, &v) in sum.iter_mut().zip(&kept[s].1) {
            *acc += u32::from(v) * w;
        }
    }
    for (d, &v) in out.iter_mut().zip(sum.iter()) {
        *d = (v >> 22) as u8;
    }
}

/// 混ぜた RGBA の行の並びを、左上を `at` にして置く。
fn put_rgba(pixmap: &mut tiny_skia::PixmapMut<'_>, band: &[u8], columns: usize, at: (i64, i64)) {
    let rows = band.len() / (columns * 4).max(1);
    // 描く先に重ならない物は置かない。`draw_pixmap` は、幅か高さが 1 の絵がちょうど外側に
    // 隣り合うときに、端の画素へ描くことがある。
    let apart = |at: i64, length: usize, limit: u32| {
        at >= i64::from(limit) || at.saturating_add(length as i64) <= 0
    };
    if apart(at.0, columns, pixmap.width()) || apart(at.1, rows, pixmap.height()) {
        return;
    }
    // 不透明な画素を重ねた結果は、その画素そのもの。行ごとに写す。
    let opaque = band.as_chunks::<4>().0.chunks(64).all(|chunk| {
        let mut and_all = u32::MAX;
        for &p in chunk {
            and_all &= u32::from_ne_bytes(p);
        }
        and_all.to_ne_bytes()[3] == u8::MAX
    });
    if opaque {
        copy_rows(pixmap, band, columns, at);
        return;
    }
    let Some(made) = tiny_skia::PixmapRef::from_bytes(band, columns as u32, rows as u32) else {
        return;
    };
    pixmap.draw_pixmap(
        at.0 as i32,
        at.1 as i32,
        made,
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        None,
    );
}

/// 幅 `columns` の画素の行の並び `made` を、左上を `(x, y)` にして `pixmap` に写す。はみ出る所は
/// 写さない。
fn copy_rows(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    made: &[u8],
    columns: usize,
    (x, y): (i64, i64),
) {
    if columns == 0 {
        return;
    }
    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    let skipped = |at: i64| {
        if at < 0 {
            usize::try_from(at.unsigned_abs()).unwrap_or(usize::MAX)
        } else {
            0
        }
    };
    let kept = |at: i64| usize::try_from(at).unwrap_or(0);
    let length = columns
        .saturating_sub(skipped(x))
        .min(width.saturating_sub(kept(x)))
        * 4;
    // 横に重ならない物は写さない。ここを過ぎれば、下の掛け算はあふれない。
    if length == 0 {
        return;
    }
    let data = pixmap.data_mut();
    for (row, to) in made
        .chunks_exact(columns * 4)
        .skip(skipped(y))
        .zip(kept(y)..height)
    {
        let from = skipped(x) * 4;
        let to = (to * width + kept(x)) * 4;
        if let (Some(from), Some(to)) =
            (row.get(from..from + length), data.get_mut(to..to + length))
        {
            to.copy_from_slice(from);
        }
    }
}

/// 幅 `columns` の灰の行の並び `made` を、左上を `(x, y)` にして、不透明の画素にして `pixmap` に
/// 書く。はみ出る所は書かない。
fn copy_gray_rows(
    pixmap: &mut tiny_skia::PixmapMut<'_>,
    made: &[u8],
    columns: usize,
    (x, y): (i64, i64),
) {
    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    let skipped = |at: i64| {
        if at < 0 {
            usize::try_from(at.unsigned_abs()).unwrap_or(usize::MAX)
        } else {
            0
        }
    };
    let kept = |at: i64| usize::try_from(at).unwrap_or(0);
    let length = columns
        .saturating_sub(skipped(x))
        .min(width.saturating_sub(kept(x)));
    // 横に重ならない物は写さない。ここを過ぎれば、下の掛け算はあふれない。
    if length == 0 {
        return;
    }
    let data = pixmap.data_mut();
    for (row, to) in made
        .chunks_exact(columns.max(1))
        .skip(skipped(y))
        .zip(kept(y)..height)
    {
        let from = skipped(x);
        let to = (to * width + kept(x)) * 4;
        if let (Some(from), Some(to)) = (
            row.get(from..from + length),
            data.get_mut(to..to + length * 4),
        ) {
            let (dst4, dst_rem) = to.as_chunks_mut::<4>().0.as_chunks_mut::<4>();
            let (src4, src_rem) = from.as_chunks::<4>();
            for (d, &s) in dst4.iter_mut().zip(src4) {
                d[0] = [s[0], s[0], s[0], 255];
                d[1] = [s[1], s[1], s[1], 255];
                d[2] = [s[2], s[2], s[2], 255];
                d[3] = [s[3], s[3], s[3], 255];
            }
            for (d, &l) in dst_rem.iter_mut().zip(src_rem) {
                *d = [l, l, l, 255];
            }
        }
    }
}

/// `mask` を `boxed` の大きさに引き伸ばした絵のうち、層の範囲 `size`（左上は箱の中の `at`）に
/// 掛かる所。画像と同じ混ぜ方で作る。返すのは絵と、箱の中の左上。
pub(crate) fn stretched(
    mask: &DecodedImage,
    boxed: (f32, f32),
    at: (f32, f32),
    size: (usize, usize),
    pixelated: bool,
    cancel: Option<&CancelToken>,
) -> Option<(tiny_skia::Pixmap, (u32, u32))> {
    let source = Source::of(mask)?;
    let whole = |length: f32| length.round().max(1.0).min(i32::MAX as f32) as u32;
    let (width, height) = (whole(boxed.0), whole(boxed.1));
    // 範囲が箱の外だけなら、箱の端の 1 画素を作る。
    let part = |at: f32, length: usize, all: u32| {
        let from = (at.floor().max(0.0) as u32).min(all - 1);
        let to = ((at + length as f32).ceil().max(0.0) as u32).clamp(from + 1, all);
        (from, to - from)
    };
    let (left, columns) = part(at.0, size.0, width);
    let (top, rows) = part(at.1, size.1, height);
    let mut pixmap = tiny_skia::Pixmap::new(columns, rows)?;
    let span = |length: u32| Span {
        start: 0.0,
        length: length as f32,
    };
    draw(
        &mut pixmap.as_mut(),
        source,
        (-(left as f32), -(top as f32), width as f32, height as f32),
        (span(mask.width()), span(mask.height())),
        pixelated,
        cancel,
    );
    Some((pixmap, (left, top)))
}

/// 層の `(x, y)`（画素の中心は 0.5 ずれた所）のまわりの 4 画素を混ぜる。層の画素は色に
/// 透明度を掛けていない値なので、掛けて混ぜてから戻す。範囲の外は透明。
pub(crate) fn between(
    pixels: &[[u8; 4]],
    (width, height): (usize, usize),
    (x, y): (f32, f32),
) -> [u8; 4] {
    // 画素の中心を単位にした位置を、1/256 画素の整数にする。
    // `round` と同じ丸め（0.5 は 0 から遠い方）を、関数の呼び出し無しで行う。
    let fixed = |v: f32| {
        let v = (v - 0.5) * 256.0;
        (v + 0.499_999_97_f32.copysign(v)) as i64
    };
    let (x, y) = (fixed(x), fixed(y));
    let (left, top) = (x >> 8, y >> 8);
    let (fx, fy) = ((x & 255) as u32, (y & 255) as u32);
    let weights = [
        (256 - fx) * (256 - fy),
        fx * (256 - fy),
        (256 - fx) * fy,
        fx * fy,
    ];
    let at = |dx: i64, dy: i64| {
        let (x, y) = (left.saturating_add(dx), top.saturating_add(dy));
        if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
            return [0; 4];
        }
        let index = y as usize * width + x as usize;
        pixels.get(index).copied().unwrap_or_default()
    };
    let four = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
    // 4 画素とも不透明なら、透明度を掛けずに混ぜる。ページの画像のほとんどがこれ。
    if four.iter().all(|pixel| pixel[3] == 255) {
        let mut out = [255; 4];
        for (c, out) in out.iter_mut().take(3).enumerate() {
            let sum: u32 = (0..4).map(|i| u32::from(four[i][c]) * weights[i]).sum();
            *out = ((sum + (1 << 15)) >> 16) as u8;
        }
        return out;
    }
    let shares: [u32; 4] = std::array::from_fn(|i| weights[i] * u32::from(four[i][3]));
    let alpha: u32 = shares.iter().sum();
    if alpha < 1 << 15 {
        return [0; 4];
    }
    let mut out = [((alpha + (1 << 15)) >> 16) as u8; 4];
    for (c, out) in out.iter_mut().take(3).enumerate() {
        let sum: u64 = (0..4)
            .map(|i| u64::from(four[i][c]) * u64::from(shares[i]))
            .sum();
        *out = ((sum + u64::from(alpha / 2)) / u64::from(alpha)) as u8;
    }
    out
}

#[cfg(test)]
mod tests {

    use crate::{RenderOptions, Renderer};
    use hayate_kumihan::display::{
        DecodedImage, ImageHandle, ImagePlacement, ImageRendering, Rect,
    };
    use hayate_kumihan::Page;

    /// 画素ごとに `color` の色（乗算済み）の画像。
    fn image(w: u32, h: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> ImageHandle {
        let rgba = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| color(x, y))
            .collect();
        ImageHandle::from_decoded(DecodedImage::new(w, h, rgba).unwrap())
    }

    fn noise(x: u32, y: u32) -> [u8; 4] {
        let v = (x * 37 + y * 101 + x * y * 7) % 251;
        [v as u8, (v * 3 % 256) as u8, (255 - v) as u8, 255]
    }

    fn render(size: (f32, f32), placed: Vec<ImagePlacement>) -> tiny_skia::Pixmap {
        let mut page = Page::new((size.0, size.1));
        for image in placed {
            page.push_image(image);
        }
        let rendered = Renderer::new().render(&page, &RenderOptions::new(1.0));
        rendered.unwrap().into_pixmap()
    }

    fn colors(pixmap: &tiny_skia::Pixmap) -> std::collections::BTreeSet<[u8; 4]> {
        let pixels = pixmap.pixels().iter();
        pixels
            .map(|p| [p.red(), p.green(), p.blue(), p.alpha()])
            .collect()
    }

    #[test]
    fn an_image_at_its_own_size_keeps_its_pixels() {
        let shown = render(
            (40.0, 30.0),
            vec![ImagePlacement::new(
                Rect::new(5.0, 4.0, 31.0, 23.0),
                image(31, 23, noise),
            )],
        );
        for y in 0..23 {
            for x in 0..31 {
                let p = shown.pixel(x + 5, y + 4).unwrap();
                assert_eq!([p.red(), p.green(), p.blue(), 255], noise(x, y));
            }
        }
    }

    #[test]
    fn a_transparent_edge_does_not_darken() {
        // 左半分は白、右半分は透明（乗算済みなので 0）。
        let half = |x: u32, _| if x < 4 { [255; 4] } else { [0; 4] };
        for width in [5.0, 29.0] {
            let placed = ImagePlacement::new(Rect::new(0.0, 0.0, width, width), image(8, 8, half));
            let shown = render((width, width), vec![placed]);
            assert_eq!(colors(&shown), [[255; 4]].into(), "width {width}");
        }
    }

    #[test]
    fn pixelated_enlarges_by_the_nearest_pixel_and_shrinks_as_usual() {
        let checker = |x: u32, y: u32| {
            let v = if (x + y) % 2 == 0 { 0 } else { 255 };
            [v, v, v, 255]
        };
        let shown = |width: f32, rendering| {
            let placed =
                ImagePlacement::new(Rect::new(0.0, 0.0, width, width), image(8, 8, checker))
                    .with_image_rendering(rendering);
            colors(&render((width, width), vec![placed]))
        };
        assert_eq!(shown(29.0, ImageRendering::Pixelated).len(), 2);
        assert!(shown(29.0, ImageRendering::Auto).len() > 2);
        assert_eq!(
            shown(5.0, ImageRendering::Pixelated),
            shown(5.0, ImageRendering::Auto)
        );
    }

    #[test]
    fn a_part_of_a_picture_is_the_same_as_that_part_of_the_whole() {
        let source = tiny_skia::PixmapRef::from_bytes;
        let picture = image(90, 140, noise);
        let pixels = picture.decode().unwrap();
        let source = source(pixels.pixels(), 90, 140).unwrap();
        let span = |length| super::Span { start: 0.0, length };
        for (width, height) in [(61.0, 97.0), (233.0, 301.0)] {
            let draw = |size: (u32, u32), at: (f32, f32)| {
                let mut pixmap = tiny_skia::Pixmap::new(size.0, size.1).unwrap();
                super::draw(
                    &mut pixmap.as_mut(),
                    super::Source::Rgba(source),
                    (at.0, at.1, width, height),
                    (span(90.0), span(140.0)),
                    false,
                    None,
                );
                pixmap
            };
            let whole = draw((width as u32, height as u32), (0.0, 0.0));
            let part = draw((40, 80), (-13.0, -7.0));
            for y in 0..80 {
                for x in 0..40 {
                    assert_eq!(part.pixel(x, y), whole.pixel(x + 13, y + 7), "{x} {y}");
                }
            }
        }
    }

    #[test]
    fn tiles_copied_at_a_fraction_of_a_pixel_are_the_same_as_tiles_drawn_one_by_one() {
        let picture = image(10, 10, noise);
        let pixels = picture.decode().unwrap();
        let source = tiny_skia::PixmapRef::from_bytes(pixels.pixels(), 10, 10).unwrap();
        let span = super::Span {
            start: 0.0,
            length: 10.0,
        };
        // 1.25 倍と 1.5 倍の拡大で出る大きさと、4 分の 1 画素の端数。
        for (tile, start) in [(12.5, 0.0), (16.5, -7.25), (10.25, 3.5)] {
            let draw = |pixmap: &mut tiny_skia::Pixmap, at: (f32, f32), step| {
                super::draw_tiled(
                    &mut pixmap.as_mut(),
                    super::Source::Rgba(source),
                    (0.0, 0.0, 120.0, 90.0),
                    super::Tile {
                        start: at,
                        size: (tile, tile),
                        step,
                    },
                    (span, span),
                    false,
                    None,
                );
            };
            let mut copied = tiny_skia::Pixmap::new(120, 90).unwrap();
            draw(&mut copied, (start, start), (Some(tile), Some(tile)));
            // 間隔の無い 1 枚は写さないので、画素ごとに混ぜる。
            let mut one_by_one = tiny_skia::Pixmap::new(120, 90).unwrap();
            for across in -2..14 {
                for down in -2..11 {
                    let at = (start + across as f32 * tile, start + down as f32 * tile);
                    draw(&mut one_by_one, at, (None, None));
                }
            }
            assert!(copied.data() == one_by_one.data(), "{tile}");
        }
    }

    #[test]
    fn neither_side_of_a_crop_takes_pixels_from_the_other() {
        // 左半分は黒、右半分は白の絵を、2 枚に切って隣り合わせに置く。
        let picture = image(90, 20, |x, _| {
            let v = if x < 45 { 0 } else { 255 };
            [v, v, v, 255]
        });
        let pixels = picture.decode().unwrap();
        let source = tiny_skia::PixmapRef::from_bytes(pixels.pixels(), 90, 20).unwrap();
        // 面積の平均、双線形、最近傍のそれぞれ。
        for (half, pixelated) in [(31_u32, false), (58, false), (58, true)] {
            let mut pixmap = tiny_skia::Pixmap::new(half * 2, 15).unwrap();
            pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
            for (left, start) in [(0, 0.0), (half, 45.0)] {
                super::draw(
                    &mut pixmap.as_mut(),
                    super::Source::Rgba(source),
                    (left as f32, 0.0, half as f32, 15.0),
                    (
                        super::Span {
                            start,
                            length: 45.0,
                        },
                        super::Span {
                            start: 0.0,
                            length: 20.0,
                        },
                    ),
                    pixelated,
                    None,
                );
            }
            for x in 0..half * 2 {
                let v = if x < half { 0 } else { 255 };
                let p = pixmap.pixel(x, 7).unwrap();
                assert_eq!([p.red(), p.green(), p.blue()], [v; 3], "{half} {x}");
            }
        }
    }

    #[test]
    fn sampling_between_pixels_does_not_darken_a_transparent_edge() {
        // 白と透明が並ぶ所の間は、色は白のままで薄くなる。
        let pixels = [[255, 255, 255, 255], [0, 0, 0, 0]];
        let at = |x| super::between(&pixels, (2, 1), (x, 0.5));
        assert_eq!(at(0.5), [255; 4]);
        assert_eq!(at(1.0), [255, 255, 255, 128]);
        assert_eq!(at(1.5), [0; 4]);
    }

    #[test]
    fn sampling_opaque_pixels_is_the_weighted_mean_of_the_four_around_the_point() {
        let (width, height) = (5_usize, 4_usize);
        let pixels: Vec<[u8; 4]> = (0..height as u32)
            .flat_map(|y| (0..width as u32).map(move |x| noise(x, y)))
            .collect();
        // 層の端の外まで含めて、半端な位置を順に見る。
        for step_y in -40..=200 {
            for step_x in -40..=240 {
                let (x, y) = (step_x as f32 * 0.0273, step_y as f32 * 0.0273);
                let fixed = |v: f32| ((v - 0.5) * 256.0).round() as i64;
                let (fixed_x, fixed_y) = (fixed(x), fixed(y));
                let (fx, fy) = ((fixed_x & 255) as u32, (fixed_y & 255) as u32);
                let mut sum = [0_u32; 4];
                for (dx, dy, weight) in [
                    (0, 0, (256 - fx) * (256 - fy)),
                    (1, 0, fx * (256 - fy)),
                    (0, 1, (256 - fx) * fy),
                    (1, 1, fx * fy),
                ] {
                    let (px, py) = ((fixed_x >> 8) + dx, (fixed_y >> 8) + dy);
                    let inside =
                        (0..width as i64).contains(&px) && (0..height as i64).contains(&py);
                    let pixel = if inside {
                        pixels[py as usize * width + px as usize]
                    } else {
                        [0; 4]
                    };
                    // 画素は不透明か、層の外の透明。色は透明度の重みで混ぜる。
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(value) * weight;
                    }
                }
                // `sum[3]` は透明度の重み付きの和、`opaque` は層の中の画素の重みの和。
                let (alpha, opaque) = (sum[3], sum[3] / 255);
                let expected = if alpha < 1 << 15 {
                    [0; 4]
                } else {
                    let color = |c: usize| ((sum[c] + opaque / 2) / opaque) as u8;
                    let shown = ((alpha + (1 << 15)) >> 16) as u8;
                    [color(0), color(1), color(2), shown]
                };
                let got = super::between(&pixels, (width, height), (x, y));
                assert_eq!(got, expected, "({x}, {y})");
            }
        }
    }

    #[test]
    fn a_mask_drawn_at_another_size_is_mixed_like_an_image() {
        let masked = |mask: ImageHandle, width: f32| {
            let mut page = Page::new((width, width));
            let mut rect = hayate_kumihan::RectPlacement::new(
                Rect::new(0.0, 0.0, width, width),
                hayate_kumihan::Color::rgb(255, 0, 0),
            );
            rect.effects_mut().mask_image = Some(mask);
            page.push_rect(rect);
            let rendered = Renderer::new().render(&page, &RenderOptions::new(1.0));
            rendered.unwrap().into_pixmap()
        };
        let checker = image(16, 16, |x, y| {
            let v = if (x + y) % 2 == 0 { 0 } else { 255 };
            [0, 0, 0, v]
        });
        // 半分に縮めた市松は、どこも半分の濃さ。
        for pixel in masked(checker, 8.0).pixels() {
            assert!(pixel.green().abs_diff(128) <= 2, "{}", pixel.green());
        }
        // 引き伸ばした黒と白の間は、間の濃さになる。
        let two = image(2, 1, |x, _| {
            let v = if x == 0 { 0 } else { 255 };
            [0, 0, 0, v]
        });
        let shown = masked(two, 16.0);
        let greens: Vec<u8> = (0..16)
            .map(|x| shown.pixel(x, 8).unwrap().green())
            .collect();
        assert!(greens.windows(2).all(|w| w[0] >= w[1]), "{greens:?}");
        assert!(greens.iter().filter(|&&g| g > 16 && g < 240).count() >= 4);
    }

    #[test]
    fn a_cancelled_drawing_writes_nothing_for_either_form() {
        let colour = image(90, 140, noise).decode().unwrap();
        let gray = DecodedImage::new_gray(90, 140, vec![200; 90 * 140]).unwrap();
        let token = hayate_kumihan::CancelToken::new();
        token.cancel();
        let span = |length| super::Span { start: 0.0, length };
        for picture in [&*colour, &gray] {
            let mut pixmap = tiny_skia::Pixmap::new(200, 200).unwrap();
            super::draw(
                &mut pixmap.as_mut(),
                super::Source::of(picture).unwrap(),
                (0.0, 0.0, 61.0, 97.0),
                (span(90.0), span(140.0)),
                false,
                Some(&token),
            );
            assert!(pixmap.data().iter().all(|&byte| byte == 0));
        }
    }

    fn across_reference<const C: usize>(row: &[u8], columns: &[super::Taps], out: &mut [u16]) {
        for (taps, out) in columns.iter().zip(out.as_chunks_mut::<C>().0) {
            let mut sum = [super::ONE >> 7; C];
            for (&at, &w) in taps.at.iter().zip(&taps.weight).take(taps.count) {
                if let Some(px) = row
                    .get(at as usize * C..)
                    .and_then(<[u8]>::first_chunk::<C>)
                {
                    for (s, &v) in sum.iter_mut().zip(px) {
                        *s += u32::from(v) * u32::from(w);
                    }
                }
            }
            for (o, s) in out.iter_mut().zip(sum) {
                *o = (s >> 6) as u16;
            }
        }
    }

    fn mix_reference<const C: usize>(
        data: &[u8],
        sw: u32,
        cols: &[super::Taps],
        rows: &[super::Taps],
    ) -> Vec<u8> {
        let (aw, stride) = (cols.len() * C, sw as usize * C);
        let (mut out, mut tmp, mut sum) = (
            Vec::with_capacity(rows.len() * aw),
            vec![0u16; aw],
            vec![0u32; aw],
        );
        for taps in rows {
            sum.fill(super::ONE >> 1 << 8);
            for n in 0..taps.count {
                let from = taps.at[n] as usize * stride;
                let row = data.get(from..from + stride).unwrap_or_default();
                across_reference::<C>(row, cols, &mut tmp);
                let w = u32::from(taps.weight[n]);
                for (s, &v) in sum.iter_mut().zip(&tmp) {
                    *s += u32::from(v) * w;
                }
            }
            out.extend(sum.iter().map(|&v| (v >> 22) as u8));
        }
        out
    }

    fn draw_reference(
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        source: super::Source<'_>,
        (left, top, width, height): (f32, f32, f32, f32),
        (crop_x, crop_y): (super::Span, super::Span),
        pixelated: bool,
    ) {
        let whole = |s: super::Span, sz: u32, b: f32| {
            s.start == 0.0 && s.length == sz as f32 && b == sz as f32
        };
        if whole(crop_x, source.width(), width) && whole(crop_y, source.height(), height) {
            match source {
                super::Source::Rgba(s) => pixmap.draw_pixmap(
                    left as i32,
                    top as i32,
                    s,
                    &tiny_skia::PixmapPaint::default(),
                    tiny_skia::Transform::identity(),
                    None,
                ),
                super::Source::Gray { data, width, .. } => {
                    super::copy_gray_rows(
                        pixmap,
                        data,
                        width as usize,
                        (i64::from(left as i32), i64::from(top as i32)),
                    );
                }
            }
            return;
        }
        let vis = |s: f32, l: f32, lim: u32| {
            (
                ((-s).max(0.0).min(l)) as u32,
                ((lim as f32 - s).max(0.0).min(l)) as u32,
            )
        };
        let ((x0, x1), (y0, y1)) = (
            vis(left, width, pixmap.width()),
            vis(top, height, pixmap.height()),
        );
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let cols = super::taps(crop_x, source.width(), f64::from(width), x0, x1, pixelated);
        let rows = super::taps(
            crop_y,
            source.height(),
            f64::from(height),
            y0,
            y1,
            pixelated,
        );
        let (ax, ay) = (left as i32 + x0 as i32, top as i32 + y0 as i32);
        match source {
            super::Source::Rgba(p) => {
                let made = mix_reference::<4>(p.data(), source.width(), &cols, &rows);
                if let Some(m) =
                    tiny_skia::PixmapRef::from_bytes(&made, cols.len() as u32, rows.len() as u32)
                {
                    pixmap.draw_pixmap(
                        ax,
                        ay,
                        m,
                        &tiny_skia::PixmapPaint::default(),
                        tiny_skia::Transform::identity(),
                        None,
                    );
                }
            }
            super::Source::Gray { data, .. } => {
                let made = mix_reference::<1>(data, source.width(), &cols, &rows);
                let (pw, ph) = (pixmap.width() as i32, pixmap.height() as i32);
                for (ry, row) in made.chunks_exact(cols.len()).enumerate() {
                    let dy = ay + ry as i32;
                    if dy < 0 || dy >= ph {
                        continue;
                    }
                    for (rx, &l) in row.iter().enumerate() {
                        let dx = ax + rx as i32;
                        if dx >= 0 && dx < pw {
                            let i = (dy as usize * pw as usize + dx as usize) * 4;
                            pixmap.data_mut()[i..i + 4].copy_from_slice(&[l, l, l, 255]);
                        }
                    }
                }
            }
        }
    }

    fn random_sources(
        w: u32,
        h: u32,
        seed: &mut u64,
    ) -> (tiny_skia::Pixmap, tiny_skia::Pixmap, Vec<u8>) {
        let mut next = || {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed
        };
        let mut op = tiny_skia::Pixmap::new(w, h).unwrap();
        let mut al = tiny_skia::Pixmap::new(w, h).unwrap();
        for (o, a) in op
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(al.data_mut().as_chunks_mut::<4>().0)
        {
            let v = next();
            o.copy_from_slice(&[(v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8, 255]);
            let alpha = match v % 5 {
                0 => 0u8,
                1 => 255u8,
                _ => ((v >> 32) as u8).clamp(1, 254),
            };
            let a32 = u32::from(alpha);
            a.copy_from_slice(&[
                (u32::from(o[0]) * a32 / 255) as u8,
                (u32::from(o[1]) * a32 / 255) as u8,
                (u32::from(o[2]) * a32 / 255) as u8,
                alpha,
            ]);
        }
        let gray = (0..w as usize * h as usize)
            .map(|_| (next() >> 8) as u8)
            .collect();
        (op, al, gray)
    }

    #[test]
    fn draw_matches_reference_across_formats_and_shapes() {
        let mut seed = 0x5A17_BEEF_9E37_79B9u64;
        let check = |label: &str,
                     src: super::Source<'_>,
                     dst_wh: (u32, u32),
                     rect: (f32, f32, f32, f32),
                     crop: (super::Span, super::Span),
                     pix: bool| {
            let mut got = tiny_skia::Pixmap::new(dst_wh.0, dst_wh.1).unwrap();
            got.fill(tiny_skia::Color::from_rgba8(240, 230, 210, 255));
            let mut exp = got.clone();
            super::draw(&mut got.as_mut(), src, rect, crop, pix, None);
            draw_reference(&mut exp.as_mut(), src, rect, crop, pix);
            assert_eq!(got.data(), exp.data(), "{label}");
        };
        let span = |s, l| super::Span {
            start: s,
            length: l,
        };
        let (op, al, gray) = random_sources(36, 28, &mut seed);
        let full = (span(0.0, 36.0), span(0.0, 28.0));
        let cases = [
            ("half", (40, 40), (0.0, 0.0, 18.0, 14.0), full, false),
            ("0.7", (40, 40), (2.0, 3.0, 25.0, 20.0), full, false),
            ("1.5", (64, 50), (0.0, 0.0, 54.0, 42.0), full, false),
            ("same", (40, 40), (1.0, 2.0, 36.0, 28.0), full, false),
            ("aniso", (60, 40), (0.0, 0.0, 51.0, 11.0), full, false),
            ("heavy", (20, 20), (0.0, 0.0, 3.0, 3.0), full, false),
            ("pixel", (64, 50), (0.0, 0.0, 55.0, 43.0), full, true),
            (
                "crop",
                (40, 40),
                (3.0, 2.0, 27.0, 19.0),
                (span(5.0, 21.0), span(4.0, 15.0)),
                false,
            ),
            ("over_tl", (30, 30), (-9.0, -7.0, 25.0, 21.0), full, false),
            ("over_br", (30, 30), (15.0, 13.0, 25.0, 21.0), full, false),
            ("window", (12, 10), (-11.0, -9.0, 36.0, 28.0), full, false),
        ];
        let sources = [
            ("op", super::Source::Rgba(op.as_ref())),
            ("al", super::Source::Rgba(al.as_ref())),
            (
                "gr",
                super::Source::Gray {
                    data: &gray,
                    width: 36,
                    height: 28,
                },
            ),
        ];
        for (tag, src) in sources {
            for &(name, dwh, rect, crop, pix) in &cases {
                check(&format!("{tag}/{name}"), src, dwh, rect, crop, pix);
            }
            check(
                &format!("{tag}/box1"),
                src,
                (5, 5),
                (2.0, 2.0, 1.0, 1.0),
                full,
                false,
            );
        }
        let (o1, a1, g1) = random_sources(1, 1, &mut seed);
        let one = (span(0.0, 1.0), span(0.0, 1.0));
        for (tag, src) in [
            ("op1", super::Source::Rgba(o1.as_ref())),
            ("al1", super::Source::Rgba(a1.as_ref())),
            (
                "gr1",
                super::Source::Gray {
                    data: &g1,
                    width: 1,
                    height: 1,
                },
            ),
        ] {
            check(tag, src, (9, 7), (1.0, 1.0, 5.0, 4.0), one, false);
            check(
                &format!("{tag}/same"),
                src,
                (4, 4),
                (1.0, 1.0, 1.0, 1.0),
                one,
                false,
            );
        }
    }

    /// 描く先のちょうど外側に隣り合う絵は、端の画素も変えない。
    #[test]
    fn a_picture_beside_the_canvas_draws_nothing() {
        let all = |length| super::Span { start: 0.0, length };
        for alpha in [255, 128] {
            for (w, h) in [(1, 6), (6, 1), (3, 6), (6, 3)] {
                let mut picture = tiny_skia::Pixmap::new(w, h).unwrap();
                picture.fill(tiny_skia::Color::from_rgba8(0, 0, 0, alpha));
                let mut canvas = tiny_skia::Pixmap::new(4, 4).unwrap();
                canvas.fill(tiny_skia::Color::WHITE);
                let (across, down) = (w as f32, h as f32);
                for (left, top) in [(-across, 0.0), (4.0, 0.0), (0.0, -down), (0.0, 4.0)] {
                    let mut drawn = canvas.clone();
                    super::draw(
                        &mut drawn.as_mut(),
                        super::Source::Rgba(picture.as_ref()),
                        (left, top, across, down),
                        (all(across), all(down)),
                        false,
                        None,
                    );
                    assert_eq!(drawn.data(), canvas.data(), "{alpha} {w}x{h} {left} {top}");
                }
            }
        }
    }

    /// とても遠い位置へ写しても、位置の計算があふれない。
    #[test]
    fn copying_far_away_does_not_overflow() {
        let mut canvas = tiny_skia::Pixmap::new(5, 5).unwrap();
        let made = [200; 3 * 3 * 4];
        let far = [i64::MIN, i64::MIN + 1, -4, 5, i64::MAX];
        for x in far {
            for y in far.into_iter().chain([0]) {
                super::copy_rows(&mut canvas.as_mut(), &made, 3, (x, y));
                super::copy_gray_rows(&mut canvas.as_mut(), &made[..9], 3, (x, y));
                super::put_rgba(&mut canvas.as_mut(), &made, 3, (x, y));
            }
        }
        assert!(canvas.data().iter().all(|&value| value == 0));
    }

    #[test]
    fn extreme_positions_and_sizes_do_not_overflow() {
        let mut seed = 1u64;
        let (op, _, gray) = random_sources(4, 4, &mut seed);
        let span = |s, l| super::Span {
            start: s,
            length: l,
        };
        let mut dst = tiny_skia::Pixmap::new(8, 8).unwrap();
        for src in [
            super::Source::Rgba(op.as_ref()),
            super::Source::Gray {
                data: &gray,
                width: 4,
                height: 4,
            },
            super::Source::Gray {
                data: &gray[..2],
                width: 4,
                height: 4,
            },
        ] {
            for rect in [
                (f32::MIN, f32::MIN, f32::MAX, f32::MAX),
                (f32::MAX, f32::MAX, 10.0, 10.0),
                (-1e30, -1e30, 2e30, 2e30),
                (0.0, 0.0, 0.0, 0.0),
                (f32::NAN, 0.0, 4.0, 4.0),
            ] {
                for crop in [
                    (span(0.0, 4.0), span(0.0, 4.0)),
                    (span(-1e20, 1e30), span(1e20, -5.0)),
                ] {
                    super::draw(&mut dst.as_mut(), src, rect, crop, false, None);
                }
            }
        }
        super::copy_rows(&mut dst.as_mut(), op.data(), 4, (i64::MIN, i64::MIN));
        super::copy_gray_rows(&mut dst.as_mut(), &gray, 4, (i64::MIN, i64::MIN));
        super::copy_rows(&mut dst.as_mut(), &[], 0, (0, 0));
    }
}
