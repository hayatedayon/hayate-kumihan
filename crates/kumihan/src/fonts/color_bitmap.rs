//! 色のビットマップの字形（`sbix`、`CBLC`/`CBDT`）を、ここで読んで描く。
//!
//! swash もこれを描くが、字体を自分の流儀で読み、拡大したビットマップを確保する前に大きさを
//! 尋ねる手段がない。字体は、運ぶときは小さく（1 ppem の strike）拡大すると大きいビットマップを
//! 持てるし、swash が読む大きさ（PNG のヘッダー）は、ほかの読み手が返す大きさと同じとは限らない。
//! そこで、字形を見つけて、大きさを決めて、大きすぎれば断るところまでを、1 バイトも確保する前に、
//! 描くのに使うのと同じ値で行う。
//!
//! 1. [`locate`]: swash が選ぶ strike から、字形の PNG を見つける。
//! 2. [`plan`]: PNG のヘッダーが言う大きさと、描く大きさを求め、字形の PNG の上限（1 辺 2048px・
//!    400 万画素）や字形の画像の上限を超えるもの、PNG の長さに収まらない大きさを言うものを断る。
//! 3. 断らなかったものだけを、本の画像と同じ道（`decode_font_png`）で復号して拡大する。同じ PNG
//!    （同じ面の同じ位置）は、復号した結果を [`PngCache`] に少しだけ残し、使い回す（`dupe` で
//!    1 つの PNG を多くの字形が指す字体で、字形ごとに復号しないため）。
//!
//! 正直な字体では、swash 0.2.10 が描いたのと同じ画素になるようにしてある。strike の選び方
//! （サイズ以上の最初の strike、無ければその字形を持つ最後の strike。`sbix` があればそれだけ、
//! 無ければ `CBDT`）、拡大の濾波、置き場所の計算を合わせた。PNG でないビットマップ（生の BGRA、
//! 白黒の mask）は描かず、字形に輪郭があれば輪郭を描く。`CBLC`/`CBDT` の索引は [`cblc`] で、表のバイト列から
//! 直接読む（read-fonts は索引の形式 4 の最後の字形を見つけられず、swash は形式 4 を読み誤る）。
//!
//! [`resize`] は swash 0.2.10 の Mitchell の濾波（`swash::scale::bitmap`。外から使えない）の写しで、
//! 拡大した画素が同じになるように、式をそのまま残す。swash は MIT OR Apache-2.0（Copyright Chad
//! Brokaw）で、このクレートは MIT。

use skrifa::raw::types::{GlyphId, Tag};
use skrifa::raw::TableProvider as _;
use skrifa::FontRef;

use std::collections::VecDeque;
use std::sync::Arc;

use super::cblc;
use crate::layout::decode_font_png;

/// 描いた色のビットマップの字形。乗算済みでない RGBA と、置き場所（`left` と `top` は字形の原点から。
/// `top` は上向き。swash が返すのと同じ）。
pub(super) struct ColorBitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 色のビットマップを描いた結果。
pub(super) enum Drawn {
    /// 読める色のビットマップがない。次の描き方（輪郭）を試す。
    Unusable,
    /// 色のビットマップはあるが、しまわれた大きさか拡大した大きさが大きすぎる。字形は描かず、
    /// 代わりに輪郭を描くこともしない。
    Refused,
    Image(ColorBitmap),
}

/// strike から見つけた字形の PNG。
struct Located<'a> {
    png: &'a [u8],
    /// strike の大きさ（1 em の画素数）。
    ppem: u16,
    left: i32,
    /// 基準線からビットマップの上端までの上向きの値（`sbix` は高さを足す前）。
    top: i32,
    sbix: bool,
}

/// 描けると分かった字形の大きさと置き場所。
struct Plan {
    width: u32,
    height: u32,
    scaled_width: u32,
    scaled_height: u32,
    left: i32,
    top: i32,
    scaled: bool,
}

/// `size` 画素の字に対する `glyph` の色のビットマップを描く。`face` は `data` を持つ面（復号した
/// PNG を覚えるときの鍵の一部）。
pub(super) fn render(
    face_id: cosmic_text::fontdb::ID,
    data: &[u8],
    index: u32,
    glyph: u16,
    size: f32,
    cache: &mut PngCache,
) -> Drawn {
    let Ok(face) = FontRef::from_index(data, index) else {
        return Drawn::Unusable;
    };
    let Some(located) = locate(&face, glyph, size) else {
        return Drawn::Unusable;
    };
    let plan = match plan(&located, size) {
        Ok(plan) => plan,
        Err(Skip::Unusable) => return Drawn::Unusable,
        Err(Skip::Refused) => return Drawn::Refused,
    };
    let key = PngKey {
        face: face_id,
        offset: (located.png.as_ptr() as usize).wrapping_sub(data.as_ptr() as usize),
        len: located.png.len(),
    };
    draw(&located, &plan, key, cache).map_or(Drawn::Unusable, Drawn::Image)
}

fn draw(
    located: &Located<'_>,
    plan: &Plan,
    key: PngKey,
    cache: &mut PngCache,
) -> Option<ColorBitmap> {
    if plan.scaled_width == 0 || plan.scaled_height == 0 {
        // 拡大して何も残らない。空の画像で、呼び出し側は描かない。
        return Some(ColorBitmap {
            left: plan.left,
            top: plan.top,
            width: plan.scaled_width,
            height: plan.scaled_height,
            rgba: Vec::new(),
        });
    }
    let decoded = match cache.get(&key) {
        Some(decoded) => decoded,
        None => {
            #[cfg(test)]
            tests::DECODED.with(|n| n.set(n.get() + 1));
            // 復号できなかったことも覚える（壊れた PNG を、字形ごとに何度も復号しない）。
            let decoded = decode_font_png(located.png).map(|(width, height, rgba)| {
                Arc::new(Decoded {
                    width,
                    height,
                    rgba,
                })
            });
            cache.insert(key, decoded.clone());
            decoded
        }
    }?;
    if (decoded.width, decoded.height) != (plan.width, plan.height) {
        return None;
    }
    if !plan.scaled {
        return Some(ColorBitmap {
            left: plan.left,
            top: plan.top,
            width: decoded.width,
            height: decoded.height,
            rgba: decoded.rgba.clone(),
        });
    }
    let mut scaled = vec![0u8; plan.scaled_width as usize * plan.scaled_height as usize * 4];
    resize(
        &decoded.rgba,
        decoded.width,
        decoded.height,
        &mut scaled,
        plan.scaled_width,
        plan.scaled_height,
    );
    Some(ColorBitmap {
        left: plan.left,
        top: plan.top,
        width: plan.scaled_width,
        height: plan.scaled_height,
        rgba: scaled,
    })
}

/// 復号した PNG（乗算済みでない RGBA）。
struct Decoded {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// 復号した PNG を見分ける鍵。同じ面の字体データの同じ位置・同じ長さは、同じ PNG。
#[derive(Clone, Copy, PartialEq, Eq)]
struct PngKey {
    face: cosmic_text::fontdb::ID,
    offset: usize,
    len: usize,
}

/// 復号した PNG の、少しだけの覚え。古いものから捨てる。
///
/// 多くの字形が 1 つの PNG を指す字体（`sbix` の `dupe`）で、字形ごとに同じ PNG を復号しないための
/// もの。字形の画像の覚え（`GlyphCache`）とは別に、数と大きさの上限を持つ。
pub(super) struct PngCache {
    /// `None` は、復号できなかった PNG。
    entries: VecDeque<(PngKey, Option<Arc<Decoded>>)>,
    bytes: usize,
}

fn png_cost(decoded: &Option<Arc<Decoded>>) -> usize {
    decoded.as_ref().map_or(0, |d| d.rgba.len())
}

/// 覚える PNG の数の上限。
const PNG_CACHE_ENTRIES: usize = 8;
/// 覚える PNG の画素の大きさの合計の上限（字形の PNG の上限は 400 万画素 = 16 MB）。
const PNG_CACHE_BYTES: usize = 32 * 1024 * 1024;

impl PngCache {
    pub(super) fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
        }
    }

    fn get(&self, key: &PngKey) -> Option<Option<Arc<Decoded>>> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, decoded)| decoded.clone())
    }

    fn insert(&mut self, key: PngKey, decoded: Option<Arc<Decoded>>) {
        let cost = png_cost(&decoded);
        if cost > PNG_CACHE_BYTES {
            return;
        }
        while !self.entries.is_empty()
            && (self.bytes + cost > PNG_CACHE_BYTES || self.entries.len() >= PNG_CACHE_ENTRIES)
        {
            if let Some((_, gone)) = self.entries.pop_front() {
                self.bytes -= png_cost(&gone);
            }
        }
        self.bytes += cost;
        self.entries.push_back((key, decoded));
    }

    /// 外した面の PNG だけを捨てる。
    pub(super) fn forget_fonts(&mut self, gone: &[cosmic_text::fontdb::ID]) {
        self.entries.retain(|(key, _)| !gone.contains(&key.face));
        self.bytes = self.entries.iter().map(|(_, d)| png_cost(d)).sum();
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    /// 覚えている PNG の数とバイト数。
    #[cfg(test)]
    pub(super) fn size(&self) -> (usize, usize) {
        (self.entries.len(), self.bytes)
    }
}

/// PNG を復号せずに、字形を描く大きさを返す。色のビットマップが無ければ `None`、断るなら `Err`。
#[cfg(test)]
pub(super) fn drawn_size(
    data: &[u8],
    index: u32,
    glyph: u16,
    size: f32,
) -> Option<Result<(u32, u32), Skip>> {
    let face = FontRef::from_index(data, index).ok()?;
    let located = locate(&face, glyph, size)?;
    Some(plan(&located, size).map(|plan| (plan.scaled_width, plan.scaled_height)))
}

/// 面がその字形の色のビットマップを（大きさによらず）持つか。断るかどうかは見ない。
#[cfg(test)]
pub(super) fn has_bitmap(data: &[u8], index: u32, glyph: u16) -> bool {
    let Ok(face) = FontRef::from_index(data, index) else {
        return false;
    };
    locate(&face, glyph, 16.0).is_some()
}

/// swash が `size` に選ぶ strike にある `glyph` の PNG。その字形を持ち `size` ppem 以上の最初の
/// strike、無ければその字形を持つ最後の strike。`sbix` の表がある面は `sbix` だけを使い、無ければ
/// `CBLC`/`CBDT` を使う。
fn locate<'a>(face: &FontRef<'a>, glyph: u16, size: f32) -> Option<Located<'a>> {
    // swash は大きさ 0 ではビットマップを描かず、比べる値は `size as u16`。
    if size == 0.0 || !size.is_finite() {
        return None;
    }
    let wanted = size as u16;
    let id = GlyphId::new(u32::from(glyph));
    let found = if face.sbix().is_ok() {
        locate_sbix(face, id, wanted)?
    } else {
        locate_cbdt(face, id, wanted)?
    };
    if found.ppem == 0 {
        return None;
    }
    Some(found)
}

fn locate_sbix<'a>(face: &FontRef<'a>, glyph: GlyphId, wanted: u16) -> Option<Located<'a>> {
    let sbix = face.sbix().ok()?;
    let strikes = sbix.strikes();
    let mut chosen = None;
    for i in 0..strikes.len() {
        let Ok(strike) = strikes.get(i) else {
            continue;
        };
        let Some((png, origin)) = sbix_png(&strike, glyph) else {
            continue;
        };
        chosen = Some((strike.ppem(), png, origin));
        if strike.ppem() >= wanted {
            break;
        }
    }
    let (ppem, png, (x, y)) = chosen?;
    // swash と同じに、16 ビットの数でなく 1 バイトの数として読む。
    let left = i32::from(x as i8);
    let mut top = i32::from(y as i8);
    if top == 0 && is_apple_color_emoji(face) {
        let upem = face.head().map_or(1, |head| head.units_per_em()).max(1);
        top = (-100.0 * (f32::from(ppem) / f32::from(upem))).round() as i32;
    }
    Some(Located {
        png,
        ppem,
        left,
        top,
        sbix: true,
    })
}

/// `sbix` の strike にある字形の PNG と、原点のずれ。`dupe` の字形は指す先の PNG を使う（1 段だけ。
/// `dupe` の先がまた `dupe` なら PNG は無い）。
fn sbix_png<'a>(
    strike: &skrifa::raw::tables::sbix::Strike<'a>,
    glyph: GlyphId,
) -> Option<(&'a [u8], (i16, i16))> {
    let data = strike.glyph_data(glyph).ok()??;
    if data.graphic_type() == Tag::new(b"png ") {
        return Some((
            data.data(),
            (data.origin_offset_x(), data.origin_offset_y()),
        ));
    }
    if data.graphic_type() != Tag::new(b"dupe") {
        return None;
    }
    let target = u16::from_be_bytes(data.data().get(..2)?.try_into().ok()?);
    let data = strike.glyph_data(GlyphId::new(u32::from(target))).ok()??;
    (data.graphic_type() == Tag::new(b"png ")).then(|| {
        (
            data.data(),
            (data.origin_offset_x(), data.origin_offset_y()),
        )
    })
}

fn locate_cbdt<'a>(face: &FontRef<'a>, glyph: GlyphId, wanted: u16) -> Option<Located<'a>> {
    let cblc = face.data_for_tag(Tag::new(b"CBLC"))?.as_bytes();
    let cbdt = face.data_for_tag(Tag::new(b"CBDT"))?.as_bytes();
    let glyph = u16::try_from(glyph.to_u32()).ok()?;
    let (ppem, found) = cblc::locate(cblc, cbdt, glyph, wanted)?;
    Some(Located {
        png: found.png,
        ppem,
        left: found.left,
        top: found.top,
        sbix: false,
    })
}

fn is_apple_color_emoji(face: &FontRef<'_>) -> bool {
    use skrifa::string::StringId;
    use skrifa::MetadataProvider as _;
    face.localized_strings(StringId::FAMILY_NAME)
        .next()
        .is_some_and(|name| name.chars().eq("Apple Color Emoji".chars()))
}

/// 字形の PNG の 1 辺の上限。色の絵文字の字体の strike は、大きくても数百 px で、本の画像の上限
/// （1 辺 8192px）より小さく抑える。
const MAX_PNG_SIDE: u32 = 2048;
/// 字形の PNG の画素数の上限（400 万画素。復号した RGBA は 16 MB）。
const MAX_PNG_PIXELS: u64 = 4_000_000;

/// 色のビットマップを描かない理由。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Skip {
    /// 読めない（PNG でない、ヘッダーが PNG のものでない）。
    Unusable,
    /// 大きすぎる。
    Refused,
}

/// しまわれた大きさと描く大きさを求め、大きすぎれば PNG を復号する前に断る。
fn plan(located: &Located<'_>, size: f32) -> Result<Plan, Skip> {
    let (width, height) = png_size(located.png)?;
    let scale = size / f32::from(located.ppem);
    let scaled = scale != 1.0;
    let (scaled_width, scaled_height, left, top_base) = if scaled {
        (
            (width as f32 * scale) as u32,
            (height as f32 * scale) as u32,
            (located.left as f32 * scale) as i32,
            scale,
        )
    } else {
        (width, height, located.left, 1.0)
    };
    let top = if located.sbix {
        located.top.saturating_add(height as i32)
    } else {
        located.top
    };
    let top = if scaled {
        (top as f32 * top_base) as i32
    } else {
        top
    };
    // 描く画素は、輪郭と同じ上限を超えない。縦横 2 回に分けて拡大する間に持つ帯も、同じ上限に入れる。
    let pixels = u64::from(scaled_width) * u64::from(scaled_height);
    let between = u64::from(scaled_width) * u64::from(height);
    if pixels > super::MAX_GLYPH_PIXELS || (scaled && between > super::MAX_GLYPH_PIXELS) {
        return Err(Skip::Refused);
    }
    Ok(Plan {
        width,
        height,
        scaled_width,
        scaled_height,
        left,
        top,
        scaled,
    })
}

/// PNG がヘッダー（`IHDR`）で言う大きさ。字形の PNG の上限（1 辺 2048px・400 万画素）に収まり、
/// その画素数を持てる長さが PNG にあるときだけ返す。deflate は 1 バイトに 1032 バイトより多くは詰められないので、大きな
/// 画像を言いながら数バイトしかない PNG は、画像を確保せずに断る。
fn png_size(png: &[u8]) -> Result<(u32, u32), Skip> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if png.len() < 33
        || png[..8] != SIGNATURE
        || png[8..12] != 13u32.to_be_bytes()
        || &png[12..16] != b"IHDR"
    {
        return Err(Skip::Unusable);
    }
    let be = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    let (width, height) = (be(16), be(20));
    if width == 0 || height == 0 {
        return Err(Skip::Unusable);
    }
    if width > MAX_PNG_SIDE
        || height > MAX_PNG_SIDE
        || u64::from(width) * u64::from(height) > MAX_PNG_PIXELS
    {
        return Err(Skip::Refused);
    }
    let channels = match png[25] {
        0 | 3 => 1u64,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err(Skip::Unusable),
    };
    let row_bytes = (u64::from(width) * channels * u64::from(png[24])).div_ceil(8) + 1;
    let raw = row_bytes * u64::from(height);
    if raw > (png.len() as u64) * 1032 + 4096 {
        return Err(Skip::Refused);
    }
    Ok((width, height))
}

/// 乗算済みでない RGBA（`image` は `width` × `height`）を、`target_width` × `target_height` に
/// Mitchell の濾波で拡大する。swash 0.2.10 と同じに、横、縦の順に行う。
fn resize(
    image: &[u8],
    width: u32,
    height: u32,
    target: &mut [u8],
    target_width: u32,
    target_height: u32,
) {
    const CHANNELS: usize = 4;
    let tmp_width = target_width;
    let tmp_height = height;
    let s = 1. / 255.;
    let mut scratch = vec![0u8; tmp_width as usize * height as usize * CHANNELS];
    sample_dir(
        &|x, y| {
            let row = (y * width) as usize * CHANNELS + x as usize * CHANNELS;
            [
                f32::from(image[row]) * s,
                f32::from(image[row + 1]) * s,
                f32::from(image[row + 2]) * s,
                f32::from(image[row + 3]) * s,
            ]
        },
        width,
        height,
        target_width,
        &mut |x, y, p| {
            let row = (y * tmp_width) as usize * CHANNELS + x as usize * CHANNELS;
            scratch[row] = (p[0] * 255.) as u8;
            scratch[row + 1] = (p[1] * 255.) as u8;
            scratch[row + 2] = (p[2] * 255.) as u8;
            scratch[row + 3] = (p[3] * 255.) as u8;
        },
    );
    sample_dir(
        &|y, x| {
            let row = (y * tmp_width) as usize * CHANNELS + x as usize * CHANNELS;
            [
                f32::from(scratch[row]) * s,
                f32::from(scratch[row + 1]) * s,
                f32::from(scratch[row + 2]) * s,
                f32::from(scratch[row + 3]) * s,
            ]
        },
        tmp_height,
        tmp_width,
        target_height,
        &mut |y, x, p| {
            let row = (y * target_width) as usize * CHANNELS + x as usize * CHANNELS;
            target[row] = (p[0] * 255.) as u8;
            target[row + 1] = (p[1] * 255.) as u8;
            target[row + 2] = (p[2] * 255.) as u8;
            target[row + 3] = (p[3] * 255.) as u8;
        },
    );
}

fn sample_dir<Input, Output>(
    input: &Input,
    width: u32,
    height: u32,
    new_width: u32,
    output: &mut Output,
) where
    Input: Fn(u32, u32) -> [f32; 4],
    Output: FnMut(u32, u32, &[f32; 4]),
{
    const MAX_WEIGHTS: usize = 64;
    const SUPPORT: f32 = 2.;
    let mut weights = [0f32; MAX_WEIGHTS];
    let ratio = width as f32 / new_width as f32;
    let sratio = ratio.max(1.);
    let src_support = SUPPORT * sratio;
    let isratio = 1. / sratio;
    for outx in 0..new_width {
        let inx = (outx as f32 + 0.5) * ratio;
        let left = (inx - src_support).floor() as i32;
        let mut left = left.max(0).min(width as i32 - 1) as usize;
        let right = (inx + src_support).ceil() as i32;
        let mut right = right.max(left as i32 + 1).min(width as i32) as usize;
        let inx = inx - 0.5;
        while right - left > MAX_WEIGHTS {
            right -= 1;
            left += 1;
        }
        let mut num_weights = 0;
        let mut sum = 0.;
        for i in left..right {
            let w = mitchell((i as f32 - inx) * isratio);
            weights[num_weights] = w;
            num_weights += 1;
            sum += w;
        }
        let isum = 1. / sum;
        let weights = &weights[..num_weights];
        for y in 0..height {
            let mut accum = [0f32; 4];
            for (i, w) in weights.iter().enumerate() {
                let p = input((left + i) as u32, y);
                let a = p[3];
                accum[0] += p[0] * w * a;
                accum[1] += p[1] * w * a;
                accum[2] += p[2] * w * a;
                accum[3] += p[3] * w;
            }
            if accum[3] != 0. {
                let a = 1. / accum[3];
                accum[0] *= a;
                accum[1] *= a;
                accum[2] *= a;
                accum[3] *= isum;
            }
            output(outx, y, &accum);
        }
    }
}

fn mitchell(x: f32) -> f32 {
    let x = x.abs();
    if x < 1. {
        ((16. + x * x * (21. * x - 36.)) / 18.).abs()
    } else if x < 2. {
        ((32. + x * (-60. + x * (36. - 7. * x))) / 18.).abs()
    } else {
        0.
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::Cell;
    use std::sync::Arc;

    use super::{Decoded, PngCache, PngKey, PNG_CACHE_BYTES, PNG_CACHE_ENTRIES};

    thread_local! {
        /// このスレッドで復号した PNG の数（断ったビットマップは復号しない）。
        pub(in crate::fonts) static DECODED: Cell<u32> = const { Cell::new(0) };
    }

    fn key(face: cosmic_text::fontdb::ID, offset: usize) -> PngKey {
        PngKey {
            face,
            offset,
            len: 100,
        }
    }

    fn png_of(bytes: usize) -> Option<Arc<Decoded>> {
        Some(Arc::new(Decoded {
            width: 1,
            height: 1,
            rgba: vec![0; bytes],
        }))
    }

    #[test]
    fn the_decoded_pngs_kept_are_few_and_the_oldest_go_first() {
        let face = cosmic_text::fontdb::ID::dummy();
        let mut cache = PngCache::new();
        for n in 0..PNG_CACHE_ENTRIES + 3 {
            cache.insert(key(face, n), png_of(1000));
        }
        assert_eq!(cache.size(), (PNG_CACHE_ENTRIES, PNG_CACHE_ENTRIES * 1000));
        assert!(cache.get(&key(face, 0)).is_none(), "the oldest went");
        assert!(cache.get(&key(face, 10)).is_some(), "the newest stays");
        // A PNG that does not decode is remembered too, and costs nothing.
        cache.insert(key(face, 99), None);
        assert!(matches!(cache.get(&key(face, 99)), Some(None)));
        assert_eq!(cache.size().1, (PNG_CACHE_ENTRIES - 1) * 1000);
    }

    #[test]
    fn the_decoded_pngs_kept_take_a_bounded_number_of_bytes() {
        let face = cosmic_text::fontdb::ID::dummy();
        let mut cache = PngCache::new();
        let third = PNG_CACHE_BYTES / 3 + 1;
        for n in 0..5 {
            cache.insert(key(face, n), png_of(third));
            assert!(cache.size().1 <= PNG_CACHE_BYTES);
        }
        assert_eq!(cache.size().0, 2);
        // One that is larger than the whole budget is not kept.
        cache.insert(key(face, 50), png_of(PNG_CACHE_BYTES + 1));
        assert!(cache.get(&key(face, 50)).is_none());
        cache.clear();
        assert_eq!(cache.size(), (0, 0));
    }
}
