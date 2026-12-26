//! Cover images and thumbnails: the declared cover of a book, and PNG
//! thumbnails of a cover, a fixed-layout page or any image bytes.

use crate::book::Book;
use crate::info::BookInfo;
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

/// Extract the declared cover (bytes + media type + size).
/// `None` when the book declares no cover or its bytes are
/// absent; hosts can fall back to the first fixed-layout page
/// via [`page_thumbnail_png`].
pub fn cover_image(book: &Book) -> Option<CoverImage> {
    crate::book::guarded_default(|| {
        let cover = book.cover.as_ref()?;
        let bytes = book.image(&cover.href)?;
        let info = book.image_info(&cover.href);
        Some(CoverImage {
            href: cover.href.clone(),
            media_type: cover.media_type.clone(),
            width: info.as_ref().and_then(|i| i.width),
            height: info.as_ref().and_then(|i| i.height),
            bytes,
        })
    })
}

impl Book {
    /// PNG thumbnail of the cover, scaled to fit `max_width` x
    /// `max_height` (never upscaled). Decoding uses the same path
    /// and caps as layout (PNG/JPEG/WebP/GIF first frame/BMP/SVG;
    /// AVIF is not decoded); `None` when there is no cover or it does not decode.
    ///
    /// A shelf of books that are not open reads them with
    /// [`open_info`](crate::open_info) and calls
    /// [`BookInfo::cover_thumbnail_png`](crate::BookInfo::cover_thumbnail_png).
    pub fn cover_thumbnail_png(&self, max_width: u32, max_height: u32) -> Option<Vec<u8>> {
        crate::book::guarded_default(|| {
            image_thumbnail_png(&cover_image(self)?.bytes, max_width, max_height)
        })
    }
}

impl BookInfo {
    /// [`Book::cover_thumbnail_png`] for the facts of a book: `None` also
    /// when the cover was not read (see [`Cover::bytes`](crate::book::Cover::bytes)).
    pub fn cover_thumbnail_png(&self, max_width: u32, max_height: u32) -> Option<Vec<u8>> {
        crate::book::guarded_default(|| {
            image_thumbnail_png(self.cover()?.bytes()?, max_width, max_height)
        })
    }
}

/// PNG thumbnail of one fixed-layout page image (comic/PDF/
/// KFX page), for page grids.
pub fn page_thumbnail_png(
    book: &Book,
    page_index: usize,
    max_width: u32,
    max_height: u32,
) -> Option<Vec<u8>> {
    crate::book::guarded_default(|| {
        let page = book.fixed_pages().get(page_index)?;
        let image = page.image.as_ref()?;
        let bytes = book.image_bytes(&image.href).ok()??;
        image_thumbnail_png(&bytes, max_width, max_height)
    })
}

/// PNG thumbnail of arbitrary image bytes, fit inside the box
/// with a box-average downscale. Alpha is composited on white.
pub fn image_thumbnail_png(bytes: &[u8], max_width: u32, max_height: u32) -> Option<Vec<u8>> {
    crate::book::guarded_default(|| {
        if max_width == 0 || max_height == 0 || max_width > 8192 || max_height > 8192 {
            return None;
        }
        let decoded = crate::layout::decode_pixels(bytes, None)?;
        let (w, h) = (decoded.width, decoded.height);
        if w == 0 || h == 0 {
            return None;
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
                        let at = ((y as usize) * (w as usize) + x as usize) * 4;
                        let px = &decoded.rgba[at..at + 4];
                        let a = u64::from(px[3]);
                        for (i, c) in px[..3].iter().enumerate() {
                            sum[i] += u64::from(*c) + 255 - a;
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
        let img = image::RgbImage::from_raw(out_w, out_h, rgb)?;
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some(png)
    })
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
                xhtml: "<html><body><p>朝が来た。</p></body></html>".to_string(),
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
        let cover = cover_image(&book).unwrap();
        assert_eq!(cover.href, "cover.png");
        assert_eq!(cover.media_type, "image/png");
        assert_eq!(cover.width, Some(2));
        assert_eq!(cover.height, Some(2));
        let thumb = book.cover_thumbnail_png(1, 1).unwrap();
        assert!(thumb.starts_with(b"\x89PNG"));
        // The facts of the book give the same picture, without the book.
        assert_eq!(book.info().cover_thumbnail_png(1, 1), Some(thumb));
        let without = BookParts::default().into_book();
        assert!(cover_image(&without).is_none());
        assert!(without.cover_thumbnail_png(1, 1).is_none());
        assert!(without.info().cover_thumbnail_png(1, 1).is_none());
    }

    #[test]
    fn a_fixed_layout_page_has_a_thumbnail() {
        let mut comic_book = BookParts {
            title: "漫画".to_string(),
            fixed_layout: true,
            fixed_layout_pages: vec![FixedLayoutPage {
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
        let page_thumb = page_thumbnail_png(&comic_book, 0, 1, 1).unwrap();
        assert!(page_thumb.starts_with(b"\x89PNG"));
        assert!(page_thumbnail_png(&comic_book, 1, 1, 1).is_none());
    }

    #[test]
    fn image_thumbnails_refuse_bytes_that_are_not_an_image_and_empty_boxes() {
        assert!(image_thumbnail_png(b"not an image", 10, 10).is_none());
        assert!(image_thumbnail_png(&red_png(), 0, 10).is_none());
        assert!(image_thumbnail_png(&red_png(), 10, 9000).is_none());
        let wide = image_thumbnail_png(&red_png(), 10, 10).unwrap();
        assert!(wide.starts_with(b"\x89PNG"));
    }
}
