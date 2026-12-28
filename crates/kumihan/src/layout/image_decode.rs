//! 画像の復号と、復号した画素の合計の上限（章ごと・組版 1 回ごと）。

use super::svg::{open_svg, Refused, SvgBookImages, SvgFontDb};
use crate::display::{DecodedImage, ImageHandle, ImageId};
use std::sync::Arc;

use image::metadata::Orientation;

/// Decoded-image caps. EPUBs are untrusted input: a small
/// compressed file must not expand into a gigapixel bitmap
/// (decompression bomb). 8192px sides and a 128 MiB allocation
/// ceiling are far above any page illustration.
pub(crate) const MAX_IMAGE_DIMENSION: u32 = 8192;
pub(crate) const MAX_IMAGE_ALLOC: u64 = 128 * 1024 * 1024;

/// Image handles for reflow layout and fixed-layout display lists
/// (`fixed_layout::fixed_layout_spread_page`): one path, so both inherit the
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
    match open_svg(&bytes, 0, svg_fonts, None) {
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
) -> Result<ImageHandle, Refused> {
    let markup = markup.into();
    let svg = open_svg(&markup, markup.len(), svg_fonts, Some(book_images))?;
    Ok(ImageHandle::svg(ImageId::of_bytes(&markup), svg, None))
}

/// 画像の画素（表紙のように、画素そのものを返す呼び出しのためのもの）。
pub(crate) fn decode_pixels(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> crate::Result<Arc<DecodedImage>> {
    match open_svg(&bytes.into(), 0, svg_fonts, None) {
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

#[cfg(test)]
mod tests {
    use super::super::svg::svg_has_text;
    use super::*;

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
