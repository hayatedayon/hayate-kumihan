//! 画像の復号と、復号した画素の合計の上限（章ごと・組版 1 回ごと）。

use super::svg::{decode_svg, SvgBookImages, SvgFontDb};
use crate::display::{DecodedImage, ImageHandle, ImageId};
use std::sync::Arc;

use image::metadata::Orientation;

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

/// Image handles for reflow layout and fixed-layout display lists
/// (`fixed_layout::fixed_layout_spread_page`): one path, so both inherit the
/// same format support and the same security caps above. ラスター画像はヘッダー
/// だけを読んで画素は描くときに作る。SVG/SVGZ は組むときに画素にする。AVIF と
/// HEIF は読めないので `None` を返す。失敗のときは `None` で、呼び出し側は
/// 画像だけを捨てて知らせを出し、ページも本も捨てない。`href` は本の中の画像の名前。
pub(crate) fn image_handle(
    bytes: Arc<[u8]>,
    href: Option<&str>,
    // ファイルの向きの情報（EXIF）のとおりに向ける（`image-orientation: from-image`）。
    from_image: bool,
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<ImageHandle> {
    if let Some(svg) = decode_svg(&bytes, svg_fonts, None) {
        // 復号した合計の上限（`DecodeBudgetGuard` の間だけ効く）。
        return charge_decoded_bytes(svg.rgba.len())
            .then(|| ImageHandle::rasterized(ImageId::of_bytes(&bytes), svg, href));
    }
    ImageHandle::encoded(bytes, href, from_image).ok()
}

/// SVG's decoded pixels for an `<svg>` written in a chapter, with its
/// `<image>` references taken from the book.
/// テストで画像を作る口。組版の道は [`image_handle`]。
#[cfg(test)]
pub(crate) fn decode_image(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<ImageHandle> {
    image_handle(bytes.into(), None, true, svg_fonts)
}

/// 章の本文に書かれた `<svg>` を画像にする。[`image_handle`] の SVG と同じだが、`<svg>` の中の
/// `<image>` は、`book_images` に載っている本の中のラスタ画像だけを引ける。
pub(crate) fn decode_inline_svg(
    markup: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: &SvgBookImages<'_>,
) -> Option<ImageHandle> {
    let decoded = decode_svg(markup, svg_fonts, Some(book_images))?;
    // 復号した合計の上限（`DecodeBudgetGuard` の間だけ効く）。
    charge_decoded_bytes(decoded.rgba.len()).then_some(())?;
    Some(ImageHandle::rasterized(
        ImageId::of_bytes(markup),
        decoded,
        None,
    ))
}

/// 画像の画素（表紙のように、画素そのものを返す呼び出しのためのもの）。
pub(crate) fn decode_pixels(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<Arc<DecodedImage>> {
    let decoded = decode_svg(bytes, svg_fonts, None).or_else(|| {
        let (_, _, orientation) = raster_size(bytes, true).ok()?;
        decode_raster(bytes, orientation).ok()
    })?;
    // 復号した合計の上限（`DecodeBudgetGuard` の間だけ効く）。
    charge_decoded_bytes(decoded.rgba.len()).then_some(decoded)
}

/// ラスター画像を読む器に、1 枚の上限（辺と、復号が確保する量）を付ける。
fn raster_reader(bytes: &[u8]) -> crate::Result<image::ImageReader<std::io::Cursor<&[u8]>>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| crate::Error::new(crate::ErrorKind::Corrupt, "the image cannot be read"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    Ok(reader)
}

fn raster_error(error: &image::ImageError) -> crate::Error {
    let kind = match error {
        image::ImageError::Limits(_) => crate::ErrorKind::LimitExceeded,
        image::ImageError::Unsupported(_) => crate::ErrorKind::Unsupported,
        _ => crate::ErrorKind::Corrupt,
    };
    crate::Error::new(kind, format!("the image cannot be decoded: {error}"))
}

/// ヘッダーだけを読んで、ラスター画像の幅と高さと、掛ける向きを返す。`from_image` なら
/// ファイルの向きの情報（EXIF）を読み、幅と高さは向けた後のもの。[`decode_raster`] が
/// 上限で断る大きさは、ここで断る。
pub(crate) fn raster_size(
    bytes: &[u8],
    from_image: bool,
) -> crate::Result<(u32, u32, Orientation)> {
    use image::metadata::Orientation;
    use image::ImageDecoder as _;
    let decoder = raster_reader(bytes)?
        .into_decoder()
        .map_err(|error| raster_error(&error))?;
    let (width, height) = decoder.dimensions();
    if decoder.total_bytes() > MAX_IMAGE_ALLOC {
        return Err(crate::Error::new(
            crate::ErrorKind::LimitExceeded,
            format!("the image is too large ({width}x{height} pixels)"),
        ));
    }
    if width == 0 || height == 0 {
        return Err(crate::Error::new(
            crate::ErrorKind::Corrupt,
            "the image has no pixels",
        ));
    }
    let orientation = if from_image {
        exif_orientation(bytes)
    } else {
        Orientation::NoTransforms
    };
    let (width, height) = if crate::image::swaps_axes(orientation) {
        (height, width)
    } else {
        (width, height)
    };
    Ok((width, height, orientation))
}

/// ファイルの向きの情報（EXIF）。大きさを読む道と画素にする道は、どちらもこれで読む。
/// JPEG・PNG・WebP のほかと、読めないときは、向けない。
pub(crate) fn exif_orientation(bytes: &[u8]) -> Orientation {
    use image::ImageDecoder as _;
    // 器を作ると JPEG は全部を写すので、向きの情報を持たないファイルは先に外す。
    if !may_hold_orientation(bytes) {
        return Orientation::NoTransforms;
    }
    let read = || {
        raster_reader(bytes)
            .ok()?
            .into_decoder()
            .ok()?
            .orientation()
            .ok()
    };
    std::panic::catch_unwind(read)
        .ok()
        .flatten()
        .unwrap_or(Orientation::NoTransforms)
}

/// JPEG の Exif の区切り、PNG の `eXIf`、WebP の `EXIF` があるかを、区切りの見出しだけで見る。
/// JPEG の並びが崩れているときは、復号器に任せる（`true`）。
fn may_hold_orientation(bytes: &[u8]) -> bool {
    let at = |from: usize, length: usize| bytes.get(from..from.checked_add(length)?);
    let number = |from: usize| at(from, 4).and_then(|b| <[u8; 4]>::try_from(b).ok());
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut i = 2usize;
        while let Some(&[fill, marker]) = at(i, 2) {
            if fill != 0xff {
                return true;
            }
            match marker {
                0xff => i += 1,
                0xd9 | 0xda => return false,
                0x01 | 0xd0..=0xd8 => i += 2,
                _ => {
                    if marker == 0xe1 && at(i + 4, 6) == Some(b"Exif\0\0") {
                        return true;
                    }
                    let Some(&[high, low]) = at(i + 2, 2) else {
                        return false;
                    };
                    i += 2 + usize::from(u16::from_be_bytes([high, low]));
                }
            }
        }
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut i = 8usize;
        while let (Some(length), Some(kind)) = (number(i), at(i + 4, 4)) {
            match kind {
                b"eXIf" => return true,
                b"IEND" => return false,
                _ => i = i.saturating_add(12 + u32::from_be_bytes(length) as usize),
            }
        }
    } else if bytes.starts_with(b"RIFF") && at(8, 4) == Some(b"WEBP") {
        let mut i = 12usize;
        while let (Some(kind), Some(length)) = (at(i, 4), number(i + 4)) {
            if kind == b"EXIF" {
                return true;
            }
            let length = u32::from_le_bytes(length) as usize;
            i = i.saturating_add(8 + length + length % 2);
        }
    }
    false
}

/// ラスター画像を、描画器が描く形（乗算済みの RGBA）の画素にする。
pub(crate) fn decode_raster(
    bytes: &[u8],
    orientation: Orientation,
) -> crate::Result<Arc<DecodedImage>> {
    let mut img = raster_reader(bytes)?
        .decode()
        .map_err(|error| raster_error(&error))?;
    img.apply_orientation(orientation);
    let img = img.into_rgba8();
    let (width, height) = img.dimensions();
    DecodedImage::new(width, height, premultiply(img.into_raw())).map(Arc::new)
}

/// Decodes a PNG that a font carries (a colour bitmap glyph) to straight (not premultiplied)
/// RGBA, under the caps of [`decode_raster`]: sides up to 8192 pixels and an allocation up to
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
