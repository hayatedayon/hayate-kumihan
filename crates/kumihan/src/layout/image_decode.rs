//! 画像の復号と、復号した画素の合計の上限（章ごと・組版 1 回ごと）。

use super::svg::{decode_svg, SvgBookImages, SvgFontDb};
use crate::display::{DecodedImage, ImageHandle, ImageId};
use std::sync::Arc;

/// Decoded-image caps. EPUBs are untrusted input: a small
/// compressed file must not expand into a gigapixel bitmap
/// (decompression bomb). 8192px sides and a 128 MiB allocation
/// ceiling are far above any page illustration.
pub(crate) const MAX_IMAGE_DIMENSION: u32 = 8192;
pub(crate) const MAX_IMAGE_ALLOC: u64 = 128 * 1024 * 1024;
/// 1 回の組版（1 章分）で復号する画像の画素データ（RGBA）の合計の上限。
/// 1 枚ごとの上限（128 MiB）だけでは、小さい PNG を多数並べた章で合計が数 GB になる。
/// 超える画像は、復号せずに捨てる（その画像だけが出ず、章と本は組める）。
/// RGBA は 1 画素 4 バイトなので、512 MiB は 1600×1200 画素の画像で約 70 枚分。
pub(crate) const MAX_DECODED_IMAGE_BYTES: usize = 512 * 1024 * 1024;
/// 本 1 冊を 1 回の `layout` で組むときの、復号した画素データの合計の上限。章ごとの上限だけでは、
/// 章の数だけ上限まで使えるので、章をまたぐ合計にも上限を置く（超えた後の章の画像は描かない）。
pub(crate) const MAX_DECODED_IMAGE_BYTES_PER_LAYOUT: usize = 1024 * 1024 * 1024;

thread_local! {
    /// 今のスレッドで、今の章が復号できる残りのバイト数。`None` は上限なし（1 枚ごとの上限だけ）。
    pub(super) static DECODE_BUDGET: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// 1 回の `layout`（複数のスレッドで章を組むときも）で共有する、復号できる残りのバイト数。
    static SHARED_DECODE_BUDGET: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicUsize>>> =
        const { std::cell::RefCell::new(None) };
    /// 今のスレッドで、復号した合計の上限のために画像を断ったか（`DecodeBudgetGuard` を置いた後）。
    /// 画像が壊れていて復号できなかったときは立てない。
    static DECODE_REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// テストで、章ごとと 1 回の組版ごとの上限を小さくする。
    pub(crate) static TEST_DECODE_LIMITS: std::cell::Cell<Option<(usize, usize)>> =
        const { std::cell::Cell::new(None) };
}

fn decode_limits() -> (usize, usize) {
    #[cfg(test)]
    if let Some(limits) = TEST_DECODE_LIMITS.with(|c| c.get()) {
        return limits;
    }
    (MAX_DECODED_IMAGE_BYTES, MAX_DECODED_IMAGE_BYTES_PER_LAYOUT)
}

/// 復号した画像の合計を数える間、スレッドごとの残りを持つ。入れ子で使うと、
/// 内側は外側の残りをそのまま使う。
pub(crate) struct DecodeBudgetGuard(bool);

impl DecodeBudgetGuard {
    /// 章ごとの上限（1 章の組版の間だけ効く）。
    pub(crate) fn per_chapter() -> Self {
        let limit = decode_limits().0;
        let installed = DECODE_BUDGET.with(|b| {
            if b.get().is_none() {
                b.set(Some(limit));
                true
            } else {
                false
            }
        });
        if installed {
            DECODE_REFUSED.with(|r| r.set(false));
        }
        DecodeBudgetGuard(installed)
    }
}

/// 今の `DecodeBudgetGuard` を置いてから、復号した合計の上限のために画像を断ったか。
/// 断った画像は描かれないので、呼び出し側が黙って空にせず、上限に当たったと知らせるために使う。
pub(crate) fn decode_budget_refused() -> bool {
    DECODE_REFUSED.with(|r| r.get())
}

impl Drop for DecodeBudgetGuard {
    fn drop(&mut self) {
        if self.0 {
            DECODE_BUDGET.with(|b| b.set(None));
        }
    }
}

/// 1 回の `layout` で共有する残りを、この間だけスレッドに結ぶ。
pub(crate) struct SharedDecodeGuard(bool);

/// 共有する残り（1 回の `layout` ごとに 1 つ作り、組む各スレッドに渡す）。
pub(crate) fn new_shared_decode_budget() -> Arc<std::sync::atomic::AtomicUsize> {
    Arc::new(std::sync::atomic::AtomicUsize::new(decode_limits().1))
}

impl SharedDecodeGuard {
    pub(crate) fn install(budget: Arc<std::sync::atomic::AtomicUsize>) -> Self {
        let installed = SHARED_DECODE_BUDGET.with(|s| {
            let mut s = s.borrow_mut();
            if s.is_none() {
                *s = Some(budget);
                true
            } else {
                false
            }
        });
        SharedDecodeGuard(installed)
    }
}

impl Drop for SharedDecodeGuard {
    fn drop(&mut self) {
        if self.0 {
            SHARED_DECODE_BUDGET.with(|s| *s.borrow_mut() = None);
        }
    }
}

/// `bytes` の画素データを持てるか（数えない）。
fn decoded_bytes_fit(bytes: usize) -> bool {
    let fits = DECODE_BUDGET.with(|b| b.get().is_none_or(|remaining| bytes <= remaining))
        && SHARED_DECODE_BUDGET.with(|s| {
            s.borrow()
                .as_ref()
                .is_none_or(|a| bytes <= a.load(std::sync::atomic::Ordering::Relaxed))
        });
    if !fits {
        DECODE_REFUSED.with(|r| r.set(true));
    }
    fits
}

/// 復号した画像の `bytes` を残りから引く。足りなければ引かずに `false`。
pub(super) fn charge_decoded_bytes(bytes: usize) -> bool {
    if !decoded_bytes_fit(bytes) {
        return false;
    }
    let shared_ok = SHARED_DECODE_BUDGET.with(|s| match s.borrow().as_ref() {
        None => true,
        Some(a) => {
            use std::sync::atomic::Ordering::Relaxed;
            // 比べて入れ替える（`fetch_update` は新しい版で名前が変わるので使わない）。
            let mut current = a.load(Relaxed);
            loop {
                let Some(next) = current.checked_sub(bytes) else {
                    break false;
                };
                match a.compare_exchange_weak(current, next, Relaxed, Relaxed) {
                    Ok(_) => break true,
                    Err(seen) => current = seen,
                }
            }
        }
    });
    if !shared_ok {
        DECODE_REFUSED.with(|r| r.set(true));
        return false;
    }
    DECODE_BUDGET.with(|b| {
        if let Some(remaining) = b.get() {
            b.set(Some(remaining - bytes));
        }
    });
    true
}

/// Shared image decoding for reflow layout and fixed-layout
/// display lists (`fixed_layout::fixed_layout_spread_page`): one
/// path, so both inherit the same format support (raster, SVG/
/// SVGZ) and the same security caps above. AVIF と HEIF は画素を
/// 復号せず `None` を返す（縦横だけは `image::image_dimensions` が
/// 読む）。失敗のときは `None` で、呼び出し側は画像だけを捨て、
/// ページも本も捨てない。
pub(crate) fn decode_image(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<ImageHandle> {
    decode_pixels(bytes, svg_fonts)
        .map(|pixels| ImageHandle::from_decoded(ImageId::of_bytes(bytes), pixels))
}

/// 章の本文に書かれた `<svg>` を画像にする。`decode_image` と同じだが、`<svg>` の中の
/// `<image>` は、`book_images` に載っている本の中のラスタ画像だけを引ける。
pub(crate) fn decode_inline_svg(
    markup: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: &SvgBookImages<'_>,
) -> Option<ImageHandle> {
    let decoded = decode_svg(markup, svg_fonts, Some(book_images))?;
    // 復号した合計の上限（`DecodeBudgetGuard` の間だけ効く）。
    charge_decoded_bytes(decoded.rgba.len()).then_some(())?;
    Some(ImageHandle::from_decoded(
        ImageId::of_bytes(markup),
        decoded,
    ))
}

/// The pixels of [`decode_image`], before they get an id.
pub(crate) fn decode_pixels(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<Arc<DecodedImage>> {
    let decoded = decode_image_unmetered(bytes, svg_fonts)?;
    // 復号した合計の上限（`DecodeBudgetGuard` の間だけ効く）。
    charge_decoded_bytes(decoded.rgba.len()).then_some(decoded)
}

fn decode_image_unmetered(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<Arc<DecodedImage>> {
    if let Some(svg) = decode_svg(bytes, svg_fonts, None) {
        return Some(svg);
    }
    // 残りに収まらない大きさの画像は、画素を作る前に（寸法だけ読んで）断る。
    if let Ok((w, h)) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
    {
        if !decoded_bytes_fit((w as usize).saturating_mul(h as usize).saturating_mul(4)) {
            return None;
        }
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    let img = reader.decode().ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(DecodedImage {
        width,
        height,
        rgba: premultiply(img.into_raw()),
    }))
}

/// Decodes a PNG that a font carries (a colour bitmap glyph) to straight (not premultiplied)
/// RGBA, under the caps of [`decode_image`]: sides up to 8192 pixels and an allocation up to
/// 128 MiB, and the size the header gives is asked first, so a PNG that claims more is refused
/// before anything is allocated. It is not counted in the budget of a layout: a glyph is not
/// an image of a chapter.
pub(crate) fn decode_font_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let reader =
        || image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let (w, h) = reader().into_dimensions().ok()?;
    if w == 0
        || h == 0
        || w > MAX_IMAGE_DIMENSION
        || h > MAX_IMAGE_DIMENSION
        || u64::from(w) * u64::from(h) * 4 > MAX_IMAGE_ALLOC
    {
        return None;
    }
    let mut reader = reader();
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    let img = reader.decode().ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some((width, height, img.into_raw()))
}

/// Premultiply alpha: display-list consumers (tiny-skia) expect it.
fn premultiply(mut rgba: Vec<u8>) -> Vec<u8> {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        px[0] = (px[0] as u32 * a / 255) as u8;
        px[1] = (px[1] as u32 * a / 255) as u8;
        px[2] = (px[2] as u32 * a / 255) as u8;
    }
    rgba
}
