//! 画像の復号と、復号した画素の合計の上限（章ごと・組版 1 回ごと）。

use super::svg::{open_svg, Refused, SvgBookImages, SvgDrawn, SvgFontDb, SvgPicture};
use crate::display::{DecodedImage, ImageHandle, ImageId, PixelFormat};
use std::sync::Arc;

use image::metadata::Orientation;

/// Decoded-image caps. EPUBs are untrusted input: a small
/// compressed file must not expand into a gigapixel bitmap
/// (decompression bomb). 8192px sides and a 128 MiB allocation
/// ceiling are far above any page illustration.
pub(crate) const MAX_IMAGE_DIMENSION: u32 = 8192;
pub(crate) const MAX_IMAGE_ALLOC: u64 = 128 * 1024 * 1024;

/// Image handles for reflow layout and fixed-layout display lists
/// (`Book::fixed_layout_spread_page`): one path, so both inherit the
/// same format support and the same security caps above. 画素は描くときに作り、ここでは
/// ラスター画像のヘッダーを読み、SVG/SVGZ を解析して検査するだけにする。AVIF と
/// HEIF は読めないので `None` を返す。失敗のときは `None` で、呼び出し側は画像だけを
/// 捨てて知らせを出し、ページも本も捨てない。`href` は本の中の画像の名前。
pub(crate) fn image_handle(
    bytes: Arc<[u8]>,
    href: Option<&str>,
    // ファイルの向きの情報（EXIF）のとおりに向ける（`image-orientation: from-image`）。
    from_image: bool,
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Result<ImageHandle, Refused> {
    match open_svg(&bytes, 0, svg_fonts, None, None, None) {
        Ok(svg) => Ok(ImageHandle::svg(ImageId::of_bytes(&bytes), svg, href)),
        Err(Refused::OverLimit) => Err(Refused::OverLimit),
        Err(Refused::Unreadable) => {
            ImageHandle::from_file(bytes, href, from_image).map_err(|_| Refused::Unreadable)
        }
    }
}

/// SVG's decoded pixels for an `<svg>` written in a chapter, with its
/// `<image>` references taken from the book.
/// テストで画像を作る口。組版の道は [`image_handle`]。
#[cfg(test)]
pub(crate) fn decode_image(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<ImageHandle> {
    image_handle(bytes.into(), None, true, svg_fonts).ok()
}

/// 章の本文に書かれた `<svg>` を画像にする。[`image_handle`] の SVG と同じだが、`<svg>` の中の
/// `<image>` は、`book_images` に載っている本の中のラスタ画像だけを引ける。
pub(crate) fn decode_inline_svg(
    markup: impl Into<Arc<[u8]>>,
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: &SvgBookImages<'_>,
    pictures: Option<&mut Option<Vec<SvgPicture>>>,
    // 中のリンクの矩形に要る、絵の大きさと字の矩形を入れる先。
    drawn: Option<&mut SvgDrawn>,
) -> Result<ImageHandle, Refused> {
    let markup = markup.into();
    let svg = open_svg(
        &markup,
        markup.len(),
        svg_fonts,
        Some(book_images),
        pictures,
        drawn,
    )?;
    Ok(ImageHandle::svg(ImageId::of_bytes(&markup), svg, None))
}

/// 画像の画素（表紙のように、画素そのものを返す呼び出しのためのもの）。
pub(crate) fn decode_pixels(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> crate::Result<Arc<DecodedImage>> {
    match open_svg(&bytes.into(), 0, svg_fonts, None, None, None) {
        Ok(svg) => svg
            .render(None)
            .ok_or_else(|| crate::Error::new(crate::ErrorKind::Corrupt, "the SVG cannot be drawn")),
        Err(Refused::OverLimit) => Err(crate::Error::limit_exceeded("SVG image")),
        Err(Refused::Unreadable) => {
            let (_, _, orientation) = raster_size(bytes, true)?;
            decode_raster(bytes, orientation)
        }
    }
}

/// 向きを掛けない色かグレーの絵を、読んだ形（1 画素 1 か 3 バイト）のまま持つ。
pub(crate) struct Narrow {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// 1 画素のバイト数。1 はグレー、3 は赤・緑・青。
    pub(crate) channels: usize,
    pub(crate) data: Vec<u8>,
}

/// [`opaque_decoder`] が読める絵を、読んだ形のまま返す。ほかは `None`。
pub(crate) fn decode_narrow(
    bytes: &[u8],
    orientation: Orientation,
) -> Option<crate::Result<Narrow>> {
    use image::ImageDecoder as _;
    let decoder = opaque_decoder(bytes, orientation)?;
    let (width, height) = decoder.dimensions();
    let channels = usize::from(decoder.color_type().channel_count());
    let mut data = vec![0u8; decoder.total_bytes() as usize];
    Some(
        decoder
            .read_image(&mut data)
            .map_err(|error| raster_error(&error))
            .map(|()| Narrow {
                width,
                height,
                channels,
                data,
            }),
    )
}

/// [`decode_narrow`] の絵。大きさがヘッダーの `own` と違えば、壊れた絵とする。
fn narrow_of(
    bytes: &[u8],
    orientation: Orientation,
    own: (u32, u32),
) -> Option<crate::Result<Narrow>> {
    let narrow = decode_narrow(bytes, orientation)?;
    Some(narrow.and_then(|narrow| {
        // ページは、ヘッダーの大きさで組んでいる。
        if (narrow.width, narrow.height) != own {
            return Err(crate::Error::new(
                crate::ErrorKind::Corrupt,
                "the image does not have the size its header gives",
            ));
        }
        Ok(narrow)
    }))
}

/// [`decode_narrow`] の絵を読んだ形のまま `width` × `height` へ縮める。灰は灰のまま、色は
/// RGBA にする。全部の大きさの RGBA を作らない。画素は、全部を RGBA にしてから縮めた物と同じ。
pub(crate) fn decode_shrunk(
    bytes: &[u8],
    orientation: Orientation,
    own: (u32, u32),
    (width, height): (u32, u32),
) -> Option<crate::Result<Arc<DecodedImage>>> {
    let narrow = match narrow_of(bytes, orientation, own)? {
        Ok(narrow) => narrow,
        Err(error) => return Some(Err(error)),
    };
    if narrow.channels == 1 {
        let small = shrink_gray(&narrow.data, (narrow.width, narrow.height), (width, height));
        return Some(
            small.and_then(|small| DecodedImage::new_gray(width, height, small).map(Arc::new)),
        );
    }
    // 縮める計算は RGBA の絵と同じにする（画素も手間も変えない）ので、読んだ形を RGBA に
    // 見せて渡す。
    let rgba = |[r, g, b]: [u8; 3]| [r, g, b, 255];
    let small = shrink(&Widened(&narrow, rgba), width, height);
    Some(DecodedImage::new(width, height, small).map(Arc::new))
}

/// 読んだ形（1 画素 `N` バイト）の絵を、RGBA の絵に見せる。
struct Widened<'a, const N: usize, F: Fn([u8; N]) -> [u8; 4]>(&'a Narrow, F);

impl<const N: usize, F: Fn([u8; N]) -> [u8; 4]> image::GenericImageView for Widened<'_, N, F> {
    type Pixel = image::Rgba<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> image::Rgba<u8> {
        let at = (y as usize * self.0.width as usize + x as usize) * N;
        let mut pixel = [0; N];
        pixel.copy_from_slice(&self.0.data[at..at + N]);
        image::Rgba((self.1)(pixel))
    }
}

/// 灰の画素を縮める。色ごとの平均は色ごとに独立なので、RGBA で縮めた物の 1 色と同じになる。
pub(crate) fn shrink_gray(
    from: &[u8],
    (from_width, from_height): (u32, u32),
    (width, height): (u32, u32),
) -> crate::Result<Vec<u8>> {
    let view =
        image::ImageBuffer::<image::Luma<u8>, &[u8]>::from_raw(from_width, from_height, from)
            .ok_or_else(|| crate::Error::new(crate::ErrorKind::Corrupt, "the pixels do not fit"))?;
    Ok(image::imageops::thumbnail(&view, width, height).into_raw())
}

fn shrink<I>(view: &I, width: u32, height: u32) -> Vec<u8>
where
    I: image::GenericImageView<Pixel = image::Rgba<u8>>,
{
    image::imageops::thumbnail(view, width, height).into_raw()
}

/// [`decode_narrow`] の絵を、`max` に収まるまで半分にする（少なくとも 1 回）。1 回目を読んだ形
/// から作るので、全部の大きさの画素を広げない。画素は [`DecodedImage::halved`] を重ねた物と同じ。
pub(crate) fn decode_halved(
    bytes: &[u8],
    orientation: Orientation,
    own: (u32, u32),
    max: (u32, u32),
) -> Option<crate::Result<Arc<DecodedImage>>> {
    let narrow = match narrow_of(bytes, orientation, own)? {
        Ok(narrow) => narrow,
        Err(error) => return Some(Err(error)),
    };
    let (w, h) = (narrow.width as usize, narrow.height as usize);
    let (width, height) = (w.div_ceil(2) as u32, h.div_ceil(2) as u32);
    let made = if narrow.channels == 1 {
        let gray = halve(&narrow.data, w, h, |pixel: [u8; 1]| pixel);
        drop(narrow);
        DecodedImage::new_gray(width, height, gray)
    } else {
        let rgba = halve(&narrow.data, w, h, |[r, g, b]: [u8; 3]| [r, g, b, 255]);
        drop(narrow);
        DecodedImage::new(width, height, rgba)
    }
    .map(Arc::new);
    Some(made.and_then(|pixels| crate::display::halved_until(pixels, max)))
}

/// 2 × 2 の画素の平均で縦横を半分にする（端の数が奇数なら切り上げ）。1 画素 `N` バイトの
/// `width` × `height` の絵を読み、1 画素 `M` バイトの絵を作る。
pub(crate) fn halve<const N: usize, const M: usize>(
    from: &[u8],
    width: usize,
    height: usize,
    convert: impl Fn([u8; N]) -> [u8; M],
) -> Vec<u8> {
    let mut made = Vec::with_capacity(width.div_ceil(2) * height.div_ceil(2) * M);
    let row = |y: usize| &from[y * width * N..(y + 1) * width * N];
    for y in (0..height).step_by(2) {
        let (upper, lower) = (row(y), row((y + 1).min(height - 1)));
        for x in (0..width).step_by(2) {
            let (a, b) = (x * N, (x + 1).min(width - 1) * N);
            let pixel = std::array::from_fn(|c| {
                let sum = u16::from(upper[a + c])
                    + u16::from(upper[b + c])
                    + u16::from(lower[a + c])
                    + u16::from(lower[b + c]);
                ((sum + 2) / 4) as u8
            });
            made.extend_from_slice(&convert(pixel));
        }
    }
    made
}

/// ラスター画像を読む器に、1 枚の上限（辺と、復号が確保する量）を付ける。
fn raster_reader(bytes: &[u8]) -> crate::Result<image::ImageReader<std::io::Cursor<&[u8]>>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| crate::Error::new(crate::ErrorKind::Corrupt, "the image cannot be read"))?;
    reader.limits(raster_limits());
    Ok(reader)
}

fn raster_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    limits
}

/// 画素を読む器。[`image::ImageReader::decode`] と同じく、出来上がりの分を先に上限から引いて、
/// 読み手の中で使える量を残りにする。
fn limited_decoder(bytes: &[u8]) -> crate::Result<impl image::ImageDecoder + '_> {
    use image::ImageDecoder as _;
    let mut decoder = raster_reader(bytes)?
        .into_decoder()
        .map_err(|error| raster_error(&error))?;
    let mut limits = raster_limits();
    limits
        .reserve(decoder.total_bytes())
        .and_then(|()| decoder.set_limits(limits))
        .map_err(|error| raster_error(&error))?;
    Ok(decoder)
}

/// 透明の無い 8 bit の色かグレーの絵。読んだ形から RGBA を作れる。
fn is_opaque(color: image::ColorType) -> bool {
    matches!(color, image::ColorType::Rgb8 | image::ColorType::L8)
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
    let (width, height, orientation, _) = raster_header(bytes, from_image)?;
    Ok((width, height, orientation))
}

/// [`raster_size`] と、[`decode_raster`] が作る画素の形。
pub(crate) fn raster_header(
    bytes: &[u8],
    from_image: bool,
) -> crate::Result<(u32, u32, Orientation, PixelFormat)> {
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
    let format = if is_gray(decoder.color_type()) {
        PixelFormat::Gray8
    } else {
        PixelFormat::Rgba8Premultiplied
    };
    Ok((width, height, orientation, format))
}

/// 透明の無い灰の絵。1 画素 1 バイトで持つ。
fn is_gray(color: image::ColorType) -> bool {
    matches!(color, image::ColorType::L8 | image::ColorType::L16)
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
    // ここで呼ぶのは依存クレート（`image`）の読みだけで、壊れた入力で落ちるのを受けるのは
    // 製品の動きなので、試験でも落とし直さない（`book::reraise_in_tests` を通さない）。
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

/// ラスター画像を、描画器が描く形（透明の無い灰は灰、ほかは乗算済みの RGBA）の画素にする。
pub(crate) fn decode_raster(
    bytes: &[u8],
    orientation: Orientation,
) -> crate::Result<Arc<DecodedImage>> {
    use image::ImageDecoder as _;
    let decoder = limited_decoder(bytes)?;
    if orientation == Orientation::NoTransforms && is_opaque(decoder.color_type()) {
        return decode_opaque(decoder);
    }
    let gray = is_gray(decoder.color_type());
    let mut img =
        image::DynamicImage::from_decoder(decoder).map_err(|error| raster_error(&error))?;
    img.apply_orientation(orientation);
    if gray {
        let img = img.into_luma8();
        let (width, height) = img.dimensions();
        return DecodedImage::new_gray(width, height, img.into_raw()).map(Arc::new);
    }
    let img = img.into_rgba8();
    let (width, height) = img.dimensions();
    DecodedImage::new(width, height, premultiply(img.into_raw())).map(Arc::new)
}

/// 向きを掛けない、透明の無い 8 bit の絵（色かグレー）の読み手。ほかの絵と、読めないファイルは
/// `None` で、呼び出し側は全部を読む道へ回る。失敗はその道が知らせる。
fn opaque_decoder(bytes: &[u8], orientation: Orientation) -> Option<impl image::ImageDecoder + '_> {
    use image::ImageDecoder as _;
    if orientation != Orientation::NoTransforms {
        return None;
    }
    let decoder = limited_decoder(bytes).ok()?;
    is_opaque(decoder.color_type()).then_some(decoder)
}

/// 灰は置き場にそのまま読む。色は RGBA の置き場を 1 つだけ取り、その後ろの端にファイルの画素を
/// 読んで、前から RGBA に広げる。読んだ画素と RGBA の 2 枚を同時に持たない。
fn decode_opaque(decoder: impl image::ImageDecoder) -> crate::Result<Arc<DecodedImage>> {
    let (width, height) = decoder.dimensions();
    let read = decoder.total_bytes() as usize;
    if decoder.color_type() == image::ColorType::L8 {
        let mut gray = vec![0u8; read];
        decoder
            .read_image(&mut gray)
            .map_err(|error| raster_error(&error))?;
        return DecodedImage::new_gray(width, height, gray).map(Arc::new);
    }
    let pixels = (width as usize) * (height as usize);
    let mut rgba = vec![0u8; pixels * 4];
    let from = rgba.len() - read;
    decoder
        .read_image(&mut rgba[from..])
        .map_err(|error| raster_error(&error))?;
    widen::<3>(&mut rgba, |[r, g, b]| [r, g, b, 255]);
    DecodedImage::new(width, height, rgba).map(Arc::new)
}

/// `buffer` の後ろの端にある 1 画素 `N` バイトの絵を、前から 1 画素 4 バイトに広げる。
/// `buffer` の長さは画素の数の 4 倍。
fn widen<const N: usize>(buffer: &mut [u8], to_rgba: impl Fn([u8; N]) -> [u8; 4]) {
    let pixels = buffer.len() / 4;
    let start = pixels * (4 - N);
    let mut done = 0;
    loop {
        // 書く所が、まだ読んでいない所に届かない画素の数。
        let run = (pixels - done) * (4 - N) / 4;
        if run == 0 {
            break;
        }
        let (written, unread) = buffer.split_at_mut(start + done * N);
        let out = written[done * 4..(done + run) * 4].as_chunks_mut::<4>().0;
        for (out, pixel) in out.iter_mut().zip(unread.as_chunks::<N>().0) {
            *out = to_rgba(*pixel);
        }
        done += run;
    }
    // 残り（読む所と書く所が重なる数画素）。
    for i in done..pixels {
        let mut pixel = [0; N];
        pixel.copy_from_slice(&buffer[start + i * N..start + (i + 1) * N]);
        buffer[i * 4..(i + 1) * 4].copy_from_slice(&to_rgba(pixel));
    }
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

#[cfg(test)]
mod tests {
    use super::super::svg::svg_has_text;
    use super::*;
    use crate::display::PixelFormat;

    /// 全部を読んでから RGBA に直す道の画素。
    fn whole(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let image = raster_reader(bytes)
            .expect("reader")
            .decode()
            .expect("decode")
            .into_rgba8();
        let (width, height) = image.dimensions();
        (width, height, premultiply(image.into_raw()))
    }

    fn file(image: &image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).expect("encode");
        bytes.into_inner()
    }

    #[test]
    fn a_decoded_file_has_the_same_pixels_in_every_colour_form() {
        use image::{DynamicImage, ImageFormat};
        for (width, height) in [(1, 1), (2, 1), (1, 3), (5, 3), (17, 16), (64, 33)] {
            let rgba =
                DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| {
                    let n = x * 37 + y * 91;
                    image::Rgba([n as u8, (n / 2) as u8, (n * 3) as u8, (n % 251) as u8])
                }));
            let opaque = DynamicImage::ImageRgb8(rgba.to_rgb8());
            let gray = DynamicImage::ImageLuma8(rgba.to_luma8());
            let files = [
                file(&opaque, ImageFormat::Jpeg),
                file(&gray, ImageFormat::Jpeg),
                file(&opaque, ImageFormat::Png),
                file(&gray, ImageFormat::Png),
                file(&rgba, ImageFormat::Png),
                file(
                    &DynamicImage::ImageLumaA8(rgba.to_luma_alpha8()),
                    ImageFormat::Png,
                ),
                file(&DynamicImage::ImageRgb16(rgba.to_rgb16()), ImageFormat::Png),
                file(
                    &DynamicImage::ImageLuma16(rgba.to_luma16()),
                    ImageFormat::Png,
                ),
                file(&opaque, ImageFormat::Bmp),
                file(&opaque, ImageFormat::WebP),
                file(&rgba, ImageFormat::WebP),
                file(&rgba, ImageFormat::Gif),
                palette_png(width, height, false),
                palette_png(width, height, true),
            ];
            for (at, bytes) in files.iter().enumerate() {
                let decoded = decode_raster(bytes, Orientation::NoTransforms).expect("decoded");
                let (w, h, pixels) = whole(bytes);
                assert_eq!(
                    (decoded.width, decoded.height),
                    (w, h),
                    "{at} {width}x{height}"
                );
                assert_eq!(decoded.to_rgba(), pixels, "{at} {width}x{height}");
            }
        }
    }

    /// 書き出しの器を使わずに作った小さい見本（19 × 11）。
    const SAMPLE_FILES: [(&str, &[u8]); 7] = [
        (
            "progressive",
            include_bytes!("../../tests/images/progressive.jpg"),
        ),
        (
            "progressive gray",
            include_bytes!("../../tests/images/progressive-gray.jpg"),
        ),
        ("cmyk", include_bytes!("../../tests/images/cmyk.jpg")),
        (
            "oriented",
            include_bytes!("../../tests/images/oriented.jpg"),
        ),
        (
            "animated",
            include_bytes!("../../tests/images/animated.webp"),
        ),
        (
            "trns rgb",
            include_bytes!("../../tests/images/trns-rgb.png"),
        ),
        (
            "trns gray",
            include_bytes!("../../tests/images/trns-gray.png"),
        ),
    ];

    /// 全部の大きさの RGBA を作る道（`image` の `decode` のあと、向きと乗算済みを掛ける）。
    fn reference(bytes: &[u8], orientation: Orientation) -> crate::Result<(u32, u32, Vec<u8>)> {
        let mut image = raster_reader(bytes)?
            .decode()
            .map_err(|error| raster_error(&error))?;
        image.apply_orientation(orientation);
        let image = image.into_rgba8();
        let (width, height) = image.dimensions();
        Ok((width, height, premultiply(image.into_raw())))
    }

    fn assert_same_as_reference(bytes: &[u8], orientation: Orientation, name: &str) {
        match (
            decode_raster(bytes, orientation),
            reference(bytes, orientation),
        ) {
            (Ok(ours), Ok((width, height, pixels))) => {
                assert_eq!((ours.width, ours.height), (width, height), "{name}");
                assert!(*ours.to_rgba() == *pixels, "{name}");
            }
            (Err(ours), Err(theirs)) => assert_eq!(ours.kind(), theirs.kind(), "{name}"),
            (ours, theirs) => panic!("{name}: {} {}", ours.is_ok(), theirs.is_ok()),
        }
    }

    #[test]
    fn sample_files_decode_to_the_pixels_of_the_whole_image() {
        for (name, bytes) in SAMPLE_FILES {
            assert_same_as_reference(bytes, Orientation::NoTransforms, name);
            let (width, height, _) = raster_size(bytes, true).expect(name);
            let (.., orientation) = raster_size(bytes, true).expect(name);
            assert_same_as_reference(bytes, orientation, name);
            let handle = ImageHandle::from_encoded(bytes.to_vec()).expect(name);
            let whole = handle.decode().expect(name);
            assert_eq!((whole.width, whole.height), (width, height), "{name}");
            let held = ImageHandle::from_decoded(copy_of(&whole));
            for max in [(1, 1), (5, 4), (width, height)] {
                let scaled = handle.decode_scaled((max.0, max.1)).expect(name);
                let expected = held.decode_scaled((max.0, max.1)).expect(name);
                assert!(scaled.data == expected.data, "scaled {name} {max:?}");
                let halved = handle.decode_halved((max.0, max.1)).expect(name);
                let expected = held.decode_halved((max.0, max.1)).expect(name);
                assert!(halved.data == expected.data, "halved {name} {max:?}");
            }
        }
    }

    #[test]
    fn an_image_that_turns_is_not_read_in_its_own_form() {
        let bytes = include_bytes!("../../tests/images/oriented.jpg");
        let (.., orientation) = raster_size(bytes, true).expect("size");
        assert_ne!(orientation, Orientation::NoTransforms);
        assert!(opaque_decoder(bytes, orientation).is_none());
    }

    #[test]
    fn a_file_cut_short_gives_the_same_answer_as_the_whole_image_path() {
        let cases = SAMPLE_FILES
            .iter()
            .map(|(name, bytes)| (*name, bytes.to_vec()))
            .chain(
                samples(33, 17)
                    .into_iter()
                    .map(|bytes| ("generated", bytes)),
            );
        for (name, bytes) in cases {
            for length in [bytes.len() / 4, bytes.len() / 2, bytes.len() - 3] {
                assert_same_as_reference(&bytes[..length], Orientation::NoTransforms, name);
            }
        }
    }

    /// 透明の無い絵と、透明のある形の絵（全部の大きさの RGBA を作る道）。
    fn samples(width: u32, height: u32) -> Vec<Vec<u8>> {
        use image::{DynamicImage, ImageFormat};
        let rgba = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| {
            let n = x * 37 + y * 91;
            image::Rgba([n as u8, (n / 2) as u8, (n * 3) as u8, (n % 251) as u8])
        }));
        let opaque = DynamicImage::ImageRgb8(rgba.to_rgb8());
        let gray = DynamicImage::ImageLuma8(rgba.to_luma8());
        vec![
            file(&opaque, ImageFormat::Jpeg),
            file(&gray, ImageFormat::Jpeg),
            file(&opaque, ImageFormat::Png),
            file(&gray, ImageFormat::Png),
            file(&rgba, ImageFormat::Png),
            palette_png(width, height, false),
            palette_png(width, height, true),
        ]
    }

    /// パレットの PNG（`image` の書き出しは作れない）。`transparent` は一部の色に透明度を付ける。
    fn palette_png(width: u32, height: u32, transparent: bool) -> Vec<u8> {
        use std::io::Write;
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(data);
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            out.extend_from_slice(&crc.sum().to_be_bytes());
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
        header.extend_from_slice(&[8, 3, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &header);
        let palette: Vec<u8> = (0..=255u8)
            .flat_map(|n| [n, n.wrapping_mul(5), 255 - n])
            .collect();
        chunk(&mut out, b"PLTE", &palette);
        if transparent {
            let alpha: Vec<u8> = (0..=255u8).map(|n| n.wrapping_mul(7)).collect();
            chunk(&mut out, b"tRNS", &alpha);
        }
        let mut rows = Vec::new();
        for y in 0..height {
            rows.push(0);
            rows.extend((0..width).map(|x| (x * 37 + y * 91) as u8));
        }
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        zlib.write_all(&rows).expect("rows");
        chunk(&mut out, b"IDAT", &zlib.finish().expect("zlib"));
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn shrinking_and_halving_from_the_file_give_the_pixels_made_from_the_whole_image() {
        for (width, height) in [(2, 2), (5, 3), (17, 16), (64, 33), (33, 130)] {
            for (at, bytes) in samples(width, height).into_iter().enumerate() {
                let handle = ImageHandle::from_encoded(bytes).expect("handle");
                let whole = handle.decode().expect("decoded");
                let held = ImageHandle::from_decoded(copy_of(&whole));
                for max in [(1, 1), (2, 3), (4, 4), (8, 9), (16, 100), (width, height)] {
                    assert_eq!(
                        handle.decode_scaled((max.0, max.1)).expect("scaled").data,
                        held.decode_scaled((max.0, max.1)).expect("scaled").data,
                        "scaled {at} {width}x{height} {max:?}"
                    );
                    let halved = handle.decode_halved((max.0, max.1)).expect("halved");
                    let mut expected = Arc::clone(&whole);
                    while expected.width > max.0 || expected.height > max.1 {
                        expected = Arc::new(expected.halved().expect("half"));
                    }
                    assert_eq!(
                        (halved.width, halved.height, &halved.data),
                        (expected.width, expected.height, &expected.data),
                        "halved {at} {width}x{height} {max:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_thumbnail_of_an_opaque_file_matches_that_of_the_same_pixels_with_an_alpha() {
        use image::{DynamicImage, ImageFormat};
        let rgb = DynamicImage::ImageRgb8(image::RgbImage::from_fn(31, 47, |x, y| {
            image::Rgb([(x * 8) as u8, (y * 5) as u8, (x * y) as u8])
        }));
        let gray = DynamicImage::ImageLuma8(rgb.to_luma8());
        for (narrow, wide) in [
            (&rgb, DynamicImage::ImageRgba8(rgb.to_rgba8())),
            (&gray, DynamicImage::ImageLumaA8(gray.to_luma_alpha8())),
        ] {
            let thumb = |image: &DynamicImage| {
                crate::cover::image_thumbnail_png(
                    &file(image, ImageFormat::Png),
                    crate::Size::new(10, 10),
                )
                .expect("thumbnail")
                .expect("made")
            };
            assert_eq!(thumb(narrow), thumb(&wide));
        }
    }

    fn copy_of(pixels: &DecodedImage) -> DecodedImage {
        let data = pixels.data.clone();
        match pixels.format {
            PixelFormat::Gray8 => DecodedImage::new_gray(pixels.width, pixels.height, data),
            PixelFormat::Rgba8Premultiplied => DecodedImage::new(pixels.width, pixels.height, data),
        }
        .expect("pixels")
    }

    fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        zlib.write_all(data).expect("rows");
        zlib.finish().expect("zlib")
    }

    /// 灰の PNG。`depth` は 1 画素のビット数（8 まで）、`extra` は画素の前に置く区切り。
    fn gray_png(
        (width, height): (u32, u32),
        depth: u8,
        interlaced: bool,
        extra: &[(&[u8; 4], Vec<u8>)],
    ) -> Vec<u8> {
        // Adam7 の各回の、始まりと間隔（x, y, dx, dy）。
        const PASSES: [(u32, u32, u32, u32); 7] = [
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ];
        let passes: &[_] = if interlaced { &PASSES } else { &[(0, 0, 1, 1)] };
        let mut rows = Vec::new();
        for &(left, top, dx, dy) in passes {
            if left >= width {
                continue;
            }
            for y in (top..height).step_by(dy as usize) {
                rows.push(0);
                let (mut byte, mut filled) = (0u8, 0u8);
                for x in (left..width).step_by(dx as usize) {
                    let value = (x * 37 + y * 91) as u8 >> (8 - depth);
                    byte |= value << (8 - depth - filled);
                    filled += depth;
                    if filled == 8 {
                        rows.push(byte);
                        (byte, filled) = (0, 0);
                    }
                }
                if filled > 0 {
                    rows.push(byte);
                }
            }
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
        header.extend_from_slice(&[depth, 0, 0, 0, u8::from(interlaced)]);
        png_chunk(&mut out, b"IHDR", &header);
        for (kind, data) in extra {
            png_chunk(&mut out, kind, data);
        }
        png_chunk(&mut out, b"IDAT", &zlib(&rows));
        png_chunk(&mut out, b"IEND", &[]);
        out
    }

    /// 灰の絵の見本。名前と、ファイルと、向き。
    fn gray_files() -> Vec<(String, Vec<u8>, Orientation)> {
        use image::{DynamicImage, ImageEncoder as _, ImageFormat};
        let small = DynamicImage::ImageLuma8(image::GrayImage::from_fn(19, 11, |x, y| {
            image::Luma([(x * 13 + y * 7) as u8])
        }));
        // 16 bit と 8 bit の、全部の値。
        let deep = DynamicImage::ImageLuma16(image::ImageBuffer::from_fn(256, 256, |x, y| {
            image::Luma([(y * 256 + x) as u16])
        }));
        let every: Vec<u8> = (0..=255).collect();
        let mut jpeg_with_profile = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut jpeg_with_profile);
        encoder.set_icc_profile(vec![7; 128]).expect("profile");
        encoder
            .write_image(small.as_bytes(), 19, 11, image::ExtendedColorType::L8)
            .expect("jpeg");
        let as_is = Orientation::NoTransforms;
        let mut files = vec![
            ("png".into(), file(&small, ImageFormat::Png), as_is),
            ("jpeg".into(), file(&small, ImageFormat::Jpeg), as_is),
            ("jpeg with a profile".into(), jpeg_with_profile, as_is),
            (
                "progressive jpeg".into(),
                include_bytes!("../../tests/images/progressive-gray.jpg").to_vec(),
                as_is,
            ),
            ("16 bits".into(), file(&deep, ImageFormat::Png), as_is),
            ("interlaced".into(), gray_png((19, 11), 8, true, &[]), as_is),
            (
                "gamma".into(),
                gray_png(
                    (19, 11),
                    8,
                    false,
                    &[(b"gAMA", 100_000u32.to_be_bytes().to_vec())],
                ),
                as_is,
            ),
            (
                "srgb".into(),
                gray_png((19, 11), 8, false, &[(b"sRGB", vec![0])]),
                as_is,
            ),
            (
                "profile".into(),
                gray_png(
                    (19, 11),
                    8,
                    false,
                    &[(b"iCCP", [b"p\0\0".as_slice(), &zlib(&[7; 128])].concat())],
                ),
                as_is,
            ),
        ];
        // Adobe の印（APP14、色の変換なし）を付けた 1 成分の JPEG。
        let mut adobe = file(&small, ImageFormat::Jpeg);
        let marker = *b"\xff\xee\x00\x0eAdobe\x00\x64\x80\x00\x00\x00\x00";
        adobe.splice(2..2, marker);
        files.push(("jpeg with an Adobe marker".into(), adobe, as_is));
        for depth in [1, 2, 4] {
            files.push((
                format!("{depth} bits"),
                gray_png((19, 11), depth, false, &[]),
                as_is,
            ));
        }
        for turn in 1..=8u8 {
            // TIFF の見出しと 1 つの項目（向き 0x0112、short）。
            let exif = vec![
                b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, turn, 0, 0, 0, 0,
                0, 0, 0,
            ];
            let mut bytes = Vec::new();
            let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
            encoder.set_exif_metadata(exif).expect("exif");
            encoder
                .write_image(&every, 32, 8, image::ExtendedColorType::L8)
                .expect("png");
            let orientation = Orientation::from_exif(turn).expect("orientation");
            files.push((format!("turned {turn}"), bytes, orientation));
        }
        files
    }

    #[test]
    fn a_gray_image_is_held_as_one_byte_a_pixel_with_the_same_picture() {
        for (name, bytes, orientation) in gray_files() {
            assert_eq!(
                raster_size(&bytes, true).expect(&name).2,
                orientation,
                "{name}"
            );
            assert_same_as_reference(&bytes, orientation, &name);
            let handle = ImageHandle::from_encoded(bytes).expect(&name);
            let whole = handle.decode().expect(&name);
            assert_eq!(handle.pixel_format(), PixelFormat::Gray8, "{name}");
            assert_eq!(whole.format(), PixelFormat::Gray8, "{name}");
            let count = whole.width as usize * whole.height as usize;
            assert_eq!(whole.data.len(), count, "{name}");
            // 画素から作った RGBA の絵を縮めた物と、同じ見え方。
            let rgba = DecodedImage::new(whole.width, whole.height, whole.to_rgba().into_owned());
            let held = ImageHandle::from_decoded(rgba.expect("pixels"));
            for max in [(1, 1), (5, 4), (16, 9), (100, 100)] {
                let scaled = handle.decode_scaled((max.0, max.1)).expect(&name);
                let expected = held.decode_scaled((max.0, max.1)).expect(&name);
                assert!(scaled.format == PixelFormat::Gray8, "scaled {name} {max:?}");
                assert!(*scaled.to_rgba() == expected.data, "scaled {name} {max:?}");
                let halved = handle.decode_halved((max.0, max.1)).expect(&name);
                let expected = held.decode_halved((max.0, max.1)).expect(&name);
                assert!(halved.format == PixelFormat::Gray8, "halved {name} {max:?}");
                assert!(*halved.to_rgba() == expected.data, "halved {name} {max:?}");
            }
        }
    }

    #[test]
    fn the_header_tells_the_form_the_pixels_come_in() {
        let files = SAMPLE_FILES
            .iter()
            .map(|(_, bytes)| bytes.to_vec())
            .chain(samples(5, 3))
            .chain(gray_files().into_iter().map(|(_, bytes, _)| bytes));
        for (at, bytes) in files.enumerate() {
            let handle = ImageHandle::from_encoded(bytes).expect("handle");
            let pixels = handle.decode().expect("decoded");
            assert_eq!(handle.pixel_format(), pixels.format(), "{at}");
        }
    }

    #[test]
    fn gray_files_with_a_transparent_colour_or_a_colour_table_stay_rgba() {
        // BMP の灰は色の表を持つ形で、復号器は色の絵として読む。
        let gray = image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(19, 11, |x, y| {
            image::Luma([(x * 13 + y * 7) as u8])
        }));
        for (name, bytes) in [
            (
                "trns",
                include_bytes!("../../tests/images/trns-gray.png").to_vec(),
            ),
            ("bmp", file(&gray, image::ImageFormat::Bmp)),
            (
                "cmyk jpeg",
                include_bytes!("../../tests/images/cmyk.jpg").to_vec(),
            ),
        ] {
            let handle = ImageHandle::from_encoded(bytes).expect(name);
            let form = PixelFormat::Rgba8Premultiplied;
            assert_eq!(handle.pixel_format(), form, "{name}");
            assert_eq!(handle.decode().expect(name).format(), form, "{name}");
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn a_turned_gray_picture_is_kept_for_an_svg_no_larger_than_in_colour() {
        use image::{ExtendedColorType, ImageEncoder as _};
        let gray: Vec<u8> = (0..512 * 512u32)
            .map(|at| ((at % 512 / 16 + at / 512 / 24) % 256 + at % 23) as u8)
            .collect();
        let rgb: Vec<u8> = gray.iter().flat_map(|&l| [l; 3]).collect();
        let turned = |data: &[u8], form| {
            // 向き 6 の Exif。
            let exif = vec![
                b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0,
                0, 0,
            ];
            let mut bytes = Vec::new();
            let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
            encoder.set_exif_metadata(exif).expect("exif");
            encoder.write_image(data, 512, 512, form).expect("png");
            super::super::svg::turned_png(&bytes).expect("turned")
        };
        let in_gray = turned(&gray, ExtendedColorType::L8);
        let in_colour = turned(&rgb, ExtendedColorType::Rgb8);
        assert!(
            in_gray.capacity() <= in_colour.len(),
            "{} {}",
            in_gray.capacity(),
            in_colour.len()
        );
    }

    #[test]
    fn widening_in_place_keeps_every_pixel_for_every_count() {
        for count in 0..70usize {
            let narrow: Vec<u8> = (0..count * 3).map(|i| (i * 7 + 1) as u8).collect();
            let mut buffer = vec![0u8; count * 4];
            buffer[count..].copy_from_slice(&narrow);
            widen::<3>(&mut buffer, |[r, g, b]| [r, g, b, 255]);
            let expected: Vec<u8> = narrow
                .chunks(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect();
            assert_eq!(buffer, expected, "3 {count}");

            let narrow: Vec<u8> = (0..count).map(|i| (i * 7 + 1) as u8).collect();
            let mut buffer = vec![0u8; count * 4];
            buffer[count * 3..].copy_from_slice(&narrow);
            widen::<1>(&mut buffer, |[l]| [l, l, l, 255]);
            let expected: Vec<u8> = narrow.iter().flat_map(|&l| [l, l, l, 255]).collect();
            assert_eq!(buffer, expected, "1 {count}");
        }
    }

    #[test]
    fn a_raster_holding_the_words_of_an_svg_is_not_taken_for_one() {
        let starts: [&[u8]; 5] = [
            b"\x89PNG\r\n\x1a\n",
            b"\xff\xd8\xff\xe0",
            b"GIF89a",
            b"RIFF\0\0\0\0WEBP",
            b"BM",
        ];
        for start in starts {
            let mut bytes = start.to_vec();
            bytes.extend_from_slice(
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"><text>a</text></svg>",
            );
            assert!(!svg_has_text(&bytes), "{start:?}");
            assert!(matches!(
                image_handle(bytes.into(), None, true, None),
                Err(Refused::Unreadable)
            ));
        }
    }

    #[test]
    fn an_svg_with_text_is_found_after_its_preamble() {
        let svg = b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- a --><svg><text>a</text></svg>";
        assert!(svg_has_text(svg));
        assert!(!svg_has_text(b"<svg><rect/></svg>"));
    }

    #[test]
    fn the_id_of_a_file_is_made_from_all_its_bytes_when_first_asked() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 1, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("png");
        let png = png.into_inner();
        let handle = decode_image(&png, None).expect("handle");
        assert!(!handle.has_made_its_id(), "made while opening");
        assert_eq!(handle.id(), ImageId::of_bytes(&png));
        assert_eq!(handle.cache_key(), ImageId::of_bytes(&png));
    }
}
