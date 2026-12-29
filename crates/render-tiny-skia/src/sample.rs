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
    weight: [u32; MAX_TAPS],
}

/// 箱の長さ `boxed` のうち `from..to` の画素の [`Taps`]。`size` は元の画素の数。
fn taps(span: Span, size: u32, boxed: f64, from: u32, to: u32, pixelated: bool) -> Vec<Taps> {
    let (start, length) = (f64::from(span.start), f64::from(span.length));
    // 切り抜きに掛かる画素だけを読む。
    let last = ((start + length - 1e-3).ceil() - 1.0).clamp(0.0, f64::from(size - 1)) as u32;
    let first = (start + 1e-3).floor().clamp(0.0, f64::from(last)) as u32;
    let inside = |p: f64| p.clamp(f64::from(first), f64::from(last)) as u32;
    let step = length / boxed;
    (from..to)
        .map(|i| {
            let mut taps = Taps {
                count: 0,
                at: [0; MAX_TAPS],
                weight: [0; MAX_TAPS],
            };
            let mut add = |at: u32, weight: u32| {
                if weight > 0 {
                    taps.at[taps.count] = at;
                    taps.weight[taps.count] = weight;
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
        })
        .collect()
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

/// 元の 1 行を横に混ぜる（8 ビットの小数を付けた値）。`C` は 1 画素のバイト数。`N` はどの列の画素の
/// 数よりも小さくない数で、余る分は重みが 0。回る数を型で決めると、列ごとの分岐が無くなる。
fn across<const C: usize, const N: usize>(row: &[u8], columns: &[Taps], out: &mut [u16]) {
    for (taps, out) in columns.iter().zip(out.as_chunks_mut::<C>().0) {
        let mut sum = [ONE >> 7; C];
        for (&at, &weight) in taps.at.iter().zip(&taps.weight).take(N) {
            let pixel = row
                .get(at as usize * C..)
                .and_then(<[u8]>::first_chunk::<C>);
            if let Some(pixel) = pixel {
                for (sum, &value) in sum.iter_mut().zip(pixel) {
                    // 重みは 16 ビットに収まる。16 ビット同士の掛け算にすると、まとめて計算できる。
                    *sum += u32::from(u16::from(value)) * u32::from(weight as u16);
                }
            }
        }
        for (out, sum) in out.iter_mut().zip(sum) {
            *out = (sum >> 6) as u16;
        }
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
    if ![left, top, width, height].iter().all(|v| v.is_finite()) {
        return;
    }
    // 切り抜きの無い元の大きさの画像は、混ぜずにそのまま置く。
    let whole = |span: Span, size: u32, boxed: f32| {
        span.start == 0.0 && span.length == size as f32 && boxed == size as f32
    };
    if whole(crop_x, source.width(), width) && whole(crop_y, source.height(), height) {
        match source {
            Source::Rgba(source) => pixmap.draw_pixmap(
                left as i32,
                top as i32,
                source,
                &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::identity(),
                None,
            ),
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
    let at = (left as i64 + i64::from(x0), top as i64 + i64::from(y0));
    let most = columns.iter().map(|taps| taps.count).max().unwrap_or(0);
    match source {
        Source::Rgba(pixels) => {
            let across = across_of::<4>(most);
            mix::<4>(
                pixels.data(),
                source.width(),
                &columns,
                &rows,
                across,
                cancel,
                |band, first| {
                    put_rgba(pixmap, band, columns.len(), (at.0, at.1 + first));
                },
            );
        }
        Source::Gray { data, .. } => {
            let across = across_of::<1>(most);
            mix::<1>(
                data,
                source.width(),
                &columns,
                &rows,
                across,
                cancel,
                |band, first| {
                    copy_gray_rows(pixmap, band, columns.len(), (at.0, at.1 + first));
                },
            );
        }
    }
}

/// [`across`] の、列が混ぜる画素の数の上限 `most` に合う版。
fn across_of<const C: usize>(most: usize) -> Across {
    match most {
        0..=2 => across::<C, 2>,
        3 => across::<C, 3>,
        _ => across::<C, MAX_TAPS>,
    }
}

type Across = fn(&[u8], &[Taps], &mut [u16]);

/// 元の画素 `data`（幅 `source_width`、1 画素 `C` バイト）を、`columns` と `rows` のとおりに混ぜる。
/// できた行は [`BAND`] 行ずつ、始めの行の番号と一緒に `put` に渡す。
fn mix<const C: usize>(
    data: &[u8],
    source_width: u32,
    columns: &[Taps],
    rows: &[Taps],
    across: Across,
    cancel: Option<&CancelToken>,
    mut put: impl FnMut(&[u8], i64),
) {
    let across_width = columns.len() * C;
    let stride = source_width as usize * C;
    // 横に混ぜた行。隣の行は同じ元の行を使うので、少しだけ覚える。
    let mut kept: Vec<(u32, Vec<u16>)> = Vec::new();
    let mut next = 0;
    let mut sum = vec![0_u32; across_width];
    let mut band = Vec::new();
    for (start, rows) in (0..).step_by(BAND as usize).zip(rows.chunks(BAND as usize)) {
        if stopped(cancel) {
            return;
        }
        band.clear();
        for taps in rows {
            sum.fill(ONE >> 1 << 8);
            for n in 0..taps.count {
                let at = taps.at[n];
                let found = kept.iter().position(|(row, _)| *row == at);
                let found = found.unwrap_or_else(|| {
                    let slot = if kept.len() <= MAX_TAPS {
                        kept.push((at, vec![0; across_width]));
                        kept.len() - 1
                    } else {
                        next = (next + 1) % kept.len();
                        kept[next].0 = at;
                        next
                    };
                    let from = at as usize * stride;
                    let row = data.get(from..from + stride).unwrap_or_default();
                    across(row, columns, &mut kept[slot].1);
                    slot
                });
                let weight = u32::from(taps.weight[n] as u16);
                for (sum, &value) in sum.iter_mut().zip(&kept[found].1) {
                    *sum += u32::from(value) * weight;
                }
            }
            band.extend(sum.iter().map(|&v| (v >> 22) as u8));
        }
        put(&band, start);
    }
}

/// 混ぜた RGBA の行の並びを、左上を `at` にして置く。
fn put_rgba(pixmap: &mut tiny_skia::PixmapMut<'_>, band: &[u8], columns: usize, at: (i64, i64)) {
    // 不透明な画素を重ねた結果は、その画素そのもの。行ごとに写す。
    if band.iter().skip(3).step_by(4).fold(u8::MAX, |a, &b| a & b) == u8::MAX {
        copy_rows(pixmap, band, columns, at);
        return;
    }
    let rows = band.len() / (columns * 4);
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
    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    let skipped = |at: i64| usize::try_from(-at).unwrap_or(0);
    let kept = |at: i64| usize::try_from(at).unwrap_or(0);
    let length = columns
        .saturating_sub(skipped(x))
        .min(width.saturating_sub(kept(x)))
        * 4;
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
    let skipped = |at: i64| usize::try_from(-at).unwrap_or(0);
    let kept = |at: i64| usize::try_from(at).unwrap_or(0);
    let length = columns
        .saturating_sub(skipped(x))
        .min(width.saturating_sub(kept(x)));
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
            for (to, &l) in to.as_chunks_mut::<4>().0.iter_mut().zip(from) {
                *to = [l, l, l, 255];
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
        let mut page = Page::new(size.0, size.1);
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
            let mut page = Page::new(width, width);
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
            [v, v, v, 255]
        });
        // 半分に縮めた市松は、どこも半分の濃さ。
        for pixel in masked(checker, 8.0).pixels() {
            assert!(pixel.green().abs_diff(128) <= 2, "{}", pixel.green());
        }
        // 引き伸ばした黒と白の間は、間の濃さになる。
        let two = image(2, 1, |x, _| {
            let v = if x == 0 { 0 } else { 255 };
            [v, v, v, 255]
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
}
