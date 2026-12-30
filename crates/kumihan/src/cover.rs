//! Cover images and thumbnails: the declared cover of a book, and PNG
//! thumbnails of a cover, a fixed-layout page or any image bytes.

use crate::book::Book;
use crate::error::{Error, ErrorKind, Result};
use crate::info::BookInfo;
use crate::Size;
use std::sync::Arc;

/// Cover image with its facts, for library grids.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CoverImage {
    /// Archive path of the image.
    pub href: String,
    /// Media type of the image.
    pub media_type: String,
    /// Pixel width, when known.
    pub width: Option<u32>,
    /// Pixel height, when known.
    pub height: Option<u32>,
    /// The encoded image, shared with the book.
    pub bytes: Arc<[u8]>,
}

impl Book {
    /// Extract the declared cover (bytes + media type + size).
    /// `None` when the book declares no cover or its bytes are
    /// absent; hosts can fall back to the first fixed-layout page
    /// via [`page_thumbnail_png`](Book::page_thumbnail_png).
    ///
    /// Not a `Result`: it only looks up a picture the book already holds.
    pub fn cover_image(&self) -> Option<CoverImage> {
        crate::book::guarded_default(|| {
            let cover = self.cover.as_ref()?;
            let bytes = self.image(&cover.href)?;
            let info = self.image_info(&cover.href);
            Some(CoverImage {
                href: cover.href.clone(),
                media_type: cover.media_type.clone(),
                width: info.as_ref().and_then(|i| i.width),
                height: info.as_ref().and_then(|i| i.height),
                bytes,
            })
        })
    }
}

impl Book {
    /// PNG thumbnail of the cover, scaled to fit inside `max`
    /// (never upscaled). Decoding uses the same path
    /// and caps as layout (PNG/JPEG/WebP/GIF first frame/BMP/SVG;
    /// AVIF is not decoded).
    ///
    /// `Ok(None)` when the book declares no cover or its image is absent,
    /// or when a side of `max` is 0.
    ///
    /// A shelf of books that are not open reads them with
    /// [`open_info`](crate::open_info) and calls
    /// [`BookInfo::cover_thumbnail_png`](crate::BookInfo::cover_thumbnail_png).
    ///
    /// # Errors
    ///
    /// The cover cannot be read, or cannot be decoded, as
    /// [`image_thumbnail_png`] fails.
    pub fn cover_thumbnail_png(&self, max: Size<u32>) -> Result<Option<Vec<u8>>> {
        crate::book::guard(|| {
            let Some(cover) = self.cover.as_ref() else {
                return Ok(None);
            };
            let Some(bytes) = self.image_bytes(&cover.href)? else {
                return Ok(None);
            };
            image_thumbnail_png(&bytes, max)
        })
    }
}

impl BookInfo {
    /// [`Book::cover_thumbnail_png`] for the facts of a book: `Ok(None)` also
    /// when the cover was not read (see [`Cover::bytes`](crate::book::Cover::bytes)).
    ///
    /// # Errors
    ///
    /// The cover cannot be decoded, as [`image_thumbnail_png`] fails.
    pub fn cover_thumbnail_png(&self, max: Size<u32>) -> Result<Option<Vec<u8>>> {
        crate::book::guard(|| {
            let Some(bytes) = self.cover().and_then(|cover| cover.bytes()) else {
                return Ok(None);
            };
            image_thumbnail_png(bytes, max)
        })
    }
}

impl Book {
    /// PNG thumbnail of one fixed-layout page image (comic/PDF/
    /// KFX page), for page grids.
    ///
    /// `Ok(None)` when the page is not an image (a fixed-layout page of text) or
    /// its image is absent, or when a side of `max` is 0.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a `page_index` past the fixed pages.
    /// Otherwise the image of the page cannot be read, or cannot be decoded, as
    /// [`image_thumbnail_png`] fails.
    pub fn page_thumbnail_png(&self, page_index: usize, max: Size<u32>) -> Result<Option<Vec<u8>>> {
        crate::book::guard(|| {
            let Some(page) = self.fixed_pages().get(page_index) else {
                return Err(Error::invalid_input(crate::fixed_layout::PAGE_OUT_OF_RANGE));
            };
            let Some(image) = page.image.as_ref() else {
                return Ok(None);
            };
            let Some(bytes) = self.image_bytes(&image.href)? else {
                return Ok(None);
            };
            image_thumbnail_png(&bytes, max)
        })
    }
}

/// PNG thumbnail of arbitrary image bytes, fit inside the box
/// with a box-average downscale. Alpha is composited on white.
///
/// The image is never enlarged: a box larger than the image gives the image
/// at its own size. `Ok(None)` when a side of `max` is 0.
///
/// # Errors
///
/// [`ErrorKind::LimitExceeded`] for an image over the decoding limits,
/// [`ErrorKind::Unsupported`] for a format that is not decoded, and
/// [`ErrorKind::Corrupt`] for bytes that are damaged.
pub fn image_thumbnail_png(bytes: &[u8], max: Size<u32>) -> Result<Option<Vec<u8>>> {
    crate::book::guard(|| {
        let (max_width, max_height) = (max.width, max.height);
        if max_width == 0 || max_height == 0 {
            return Ok(None);
        }
        // 透明の無い絵は読んだ形のまま縮める。全部の大きさの RGBA を作らない。
        let narrow = narrow_pixels(bytes).transpose()?;
        let whole = match narrow {
            Some(_) => None,
            None => Some(crate::layout::decode_pixels(bytes, None)?),
        };
        let (w, h, channels, data): (u32, u32, usize, &[u8]) = match (&narrow, &whole) {
            (Some(n), _) => (n.width, n.height, n.channels, &n.data),
            (None, Some(d)) => {
                let channels = match d.format {
                    crate::display::PixelFormat::Rgba8Premultiplied => 4,
                    crate::display::PixelFormat::Gray8 => 1,
                };
                (d.width, d.height, channels, &d.data)
            }
            (None, None) => return Ok(None),
        };
        if w == 0 || h == 0 {
            return Ok(None);
        }
        let scale = (f64::from(max_width) / f64::from(w))
            .min(f64::from(max_height) / f64::from(h))
            .min(1.0);
        let out_w = ((f64::from(w) * scale).round() as u32).max(1);
        let out_h = ((f64::from(h) * scale).round() as u32).max(1);
        let mut rgb = vec![0u8; (out_w as usize) * (out_h as usize) * 3];
        for oy in 0..out_h {
            let y0 = (u64::from(oy) * u64::from(h) / u64::from(out_h)) as u32;
            let y1 = (((u64::from(oy) + 1) * u64::from(h) / u64::from(out_h)) as u32)
                .max(y0 + 1)
                .min(h);
            for ox in 0..out_w {
                let x0 = (u64::from(ox) * u64::from(w) / u64::from(out_w)) as u32;
                let x1 = (((u64::from(ox) + 1) * u64::from(w) / u64::from(out_w)) as u32)
                    .max(x0 + 1)
                    .min(w);
                let mut sum = [0u64; 3];
                let mut count = 0u64;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let at = ((y as usize) * (w as usize) + x as usize) * channels;
                        let px = &data[at..at + channels];
                        // 透明は白の上に重ねる。
                        let (colour, a) = match *px {
                            [l] => ([l, l, l], 255),
                            [r, g, b] => ([r, g, b], 255),
                            [r, g, b, a] => ([r, g, b], a),
                            _ => continue,
                        };
                        for (i, c) in colour.iter().enumerate() {
                            sum[i] += u64::from(*c) + 255 - u64::from(a);
                        }
                        count += 1;
                    }
                }
                let at = ((oy as usize) * (out_w as usize) + ox as usize) * 3;
                for i in 0..3 {
                    rgb[at + i] = (sum[i] / count.max(1)).min(255) as u8;
                }
            }
        }
        let unwritable = || Error::new(ErrorKind::Corrupt, "the thumbnail cannot be written");
        let img = image::RgbImage::from_raw(out_w, out_h, rgb).ok_or_else(unwritable)?;
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|_| unwritable())?;
        Ok(Some(png))
    })
}

/// [`crate::layout::decode_narrow`] の道で読める画像。SVG と、向きのある絵と、透明のある絵は
/// `None`。ラスターを SVG より先に試すが、SVG は [`crate::layout::raster_size`] がすぐ断るので、
/// 結果は変わらない。
fn narrow_pixels(bytes: &[u8]) -> Option<Result<crate::layout::Narrow>> {
    let (_, _, orientation) = crate::layout::raster_size(bytes, true).ok()?;
    crate::layout::decode_narrow(bytes, orientation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};
    use crate::book::{Cover, FixedLayoutImage, FixedLayoutPage, Metadata};

    /// 2x2 red PNG generated in-test.
    fn red_png() -> Vec<u8> {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([255, 0, 0])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn book_with_cover() -> Book {
        let mut book = BookParts {
            title: "自前の本".to_string(),
            metadata: Metadata::default(),
            chapters: vec![ChapterPart {
                href: "c1.xhtml".to_string(),
                xhtml: "<html><body><p>朝が来た。</p></body></html>"
                    .to_string()
                    .into(),
                linear: true,
                ..ChapterPart::default()
            }],
            ..BookParts::default()
        };
        book.insert_image("cover.png".to_string(), red_png());
        book.cover = Some(Cover::new("cover.png", "image/png"));
        book.into_book()
    }

    #[test]
    fn the_declared_cover_is_returned_with_its_size_and_a_thumbnail() {
        let book = book_with_cover();
        let cover = book.cover_image().unwrap();
        assert_eq!(cover.href, "cover.png");
        assert_eq!(cover.media_type, "image/png");
        assert_eq!(cover.width, Some(2));
        assert_eq!(cover.height, Some(2));
        let thumb = book.cover_thumbnail_png(Size::new(1, 1)).unwrap().unwrap();
        assert!(thumb.starts_with(b"\x89PNG"));
        // The facts of the book give the same picture, without the book.
        assert_eq!(
            book.info().cover_thumbnail_png(Size::new(1, 1)).unwrap(),
            Some(thumb)
        );
        let without = BookParts::default().into_book();
        assert!(without.cover_image().is_none());
        assert_eq!(without.cover_thumbnail_png(Size::new(1, 1)).unwrap(), None);
        assert_eq!(
            without.info().cover_thumbnail_png(Size::new(1, 1)).unwrap(),
            None
        );
    }

    #[test]
    fn a_fixed_layout_page_has_a_thumbnail() {
        let mut comic_book = BookParts {
            title: "漫画".to_string(),
            fixed_layout: true,
            fixed_layout_pages: vec![FixedLayoutPage {
                has_more_than_image: false,
                reflowable: false,
                stretched: Default::default(),
                spine_index: 0,
                chapter_index: None,
                href: "p1.png".to_string(),
                idref: None,
                linear: true,
                width: Some(2),
                height: Some(2),
                image: Some(FixedLayoutImage {
                    href: "p1.png".to_string(),
                    media_type: "image/png".to_string(),
                    width: Some(2),
                    height: Some(2),
                }),
                page_spread: None,
                text_map: None,
            }],
            ..BookParts::default()
        };
        comic_book.insert_image("p1.png".to_string(), red_png());
        let comic_book = comic_book.into_book();
        let page_thumb = comic_book
            .page_thumbnail_png(0, Size::new(1, 1))
            .unwrap()
            .unwrap();
        assert!(page_thumb.starts_with(b"\x89PNG"));
        let past = comic_book.page_thumbnail_png(1, Size::new(1, 1));
        assert_eq!(
            past.err().map(|error| error.kind()),
            Some(crate::ErrorKind::InvalidInput)
        );
    }

    /// 9000x1 の PNG。幅が、復号する画像の幅の上限を超える。
    fn png_too_wide_to_decode() -> Vec<u8> {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(9000, 1))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    #[test]
    fn image_thumbnails_report_why_an_image_cannot_be_read() {
        let kind = |bytes: &[u8]| {
            image_thumbnail_png(bytes, Size::new(10, 10))
                .unwrap_err()
                .kind()
        };
        assert_eq!(kind(b"not an image"), ErrorKind::Unsupported);
        assert_eq!(kind(&red_png()[..20]), ErrorKind::Corrupt);
        assert_eq!(kind(&png_too_wide_to_decode()), ErrorKind::LimitExceeded);
        // 大きさが 0 の箱は、誤りではなく絵が無い。
        assert_eq!(
            image_thumbnail_png(&red_png(), Size::new(0, 10)).unwrap(),
            None
        );
        assert_eq!(
            image_thumbnail_png(&red_png(), Size::new(10, 0)).unwrap(),
            None
        );
    }

    #[test]
    fn a_large_box_gives_the_image_at_its_own_size() {
        let thumb = image_thumbnail_png(&red_png(), Size::new(u32::MAX, u32::MAX))
            .unwrap()
            .unwrap();
        let shown = image::load_from_memory(&thumb).unwrap();
        assert_eq!((shown.width(), shown.height()), (2, 2));
    }

    #[test]
    fn an_image_that_cannot_be_read_is_an_error_for_its_page_and_cover() {
        use crate::book::read_fault::{arm, Part};
        let mut book = book_with_cover();
        book.insert_image("fault-cover.png".to_string(), red_png());
        book.cover = Some(Cover::new("fault-cover.png", "image/png"));
        let _fault = arm("fault-cover.png", Part::Image, ErrorKind::Io);
        assert_eq!(
            book.cover_thumbnail_png(Size::new(1, 1))
                .unwrap_err()
                .kind(),
            ErrorKind::Io
        );
    }
}
