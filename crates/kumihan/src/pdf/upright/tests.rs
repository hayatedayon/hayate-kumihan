//! JPEG の向きのテスト。画像は 16 × 8 で、ページ（200 × 400）の全面に置く。

use std::path::Path;

use image::metadata::Orientation;

use super::super::parse_pdf_book;
use super::super::tests::assemble;
use super::upright;
use crate::layout::raster_size;

fn plain_jpeg() -> Vec<u8> {
    let pixels = image::RgbImage::from_fn(16, 8, |x, _| image::Rgb([(x * 16) as u8; 3]));
    let mut jpeg = Vec::new();
    pixels
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    jpeg
}

/// 向きだけを持つ Exif の区画を、JPEG の先頭に足す。
fn with_orientation(jpeg: &[u8], value: u8, little: bool) -> Vec<u8> {
    let tiff: &[u8] = &if little {
        [
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, value, 0, 0, 0, 0, 0,
            0, 0,
        ]
    } else {
        [
            b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 1, 0x12, 0, 3, 0, 0, 0, 1, 0, value, 0, 0, 0, 0,
            0, 0,
        ]
    };
    let mut out = jpeg[..2].to_vec();
    out.extend_from_slice(&[0xff, 0xe1, 0, 2 + 6 + tiff.len() as u8]);
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(tiff);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// `jpeg` を全面に置き、`(20, 300)` に字を 1 つ置いた 1 ページの PDF。
fn page(jpeg: &[u8]) -> Vec<u8> {
    let content = "q 200 0 0 400 0 0 cm /Im Do Q BT /F1 10 Tf 3 Tr 20 300 Td (A) Tj ET";
    let mut image = format!(
        "<< /Type /XObject /Subtype /Image /Width 16 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
        jpeg.len()
    )
    .into_bytes();
    image.extend_from_slice(jpeg);
    image.extend_from_slice(b"\nendstream");
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()).into_bytes(),
        image,
    ];
    assemble(&objects, "/Root 1 0 R")
}

/// 向きの値が 6（右へ 90 度回す）の JPEG を持つ PDF。
pub(crate) fn turned_pdf() -> Vec<u8> {
    page(&with_orientation(&plain_jpeg(), 6, false))
}

#[test]
fn the_picture_is_not_turned_by_its_exif() {
    for little in [false, true] {
        let source = with_orientation(&plain_jpeg(), 6, little);
        assert_eq!(
            raster_size(&source, true).unwrap(),
            (8, 16, Orientation::Rotate90)
        );
        let parts = parse_pdf_book(&page(&source), Path::new("o.pdf"), None, true).unwrap();
        let book = parts.into_book();
        let href = book.fixed_layout_pages[0]
            .image
            .as_ref()
            .unwrap()
            .href
            .clone();
        let stored = book.image(&href).unwrap();
        // 向きの値のほかは、元の JPEG と同じ。
        assert_eq!(stored[..], with_orientation(&plain_jpeg(), 1, little)[..]);
        assert_eq!(
            raster_size(&stored, true).unwrap(),
            (16, 8, Orientation::NoTransforms)
        );
        // 字の場所は、向きの無い画像の時と同じで、左から 20 / 200 の所。
        let map = book.fixed_layout_pages[0].text_map.as_deref().unwrap();
        let plain = parse_pdf_book(&page(&plain_jpeg()), Path::new("p.pdf"), None, true)
            .unwrap()
            .into_book();
        assert_eq!(Some(map), plain.fixed_layout_pages[0].text_map.as_deref());
        assert_eq!(map.runs[0].x, (20.0_f64 / 200.0 * 65535.0).round() as u16);
    }
}

#[test]
fn a_jpeg_without_a_usable_orientation_is_kept_as_it_is() {
    let plain = plain_jpeg();
    let mut far = with_orientation(&plain, 6, false);
    // 区画の外を指すオフセット。
    far[16..20].copy_from_slice(&[0xff; 4]);
    let unknown = with_orientation(&plain, 9, false);
    for source in [
        plain.clone(),
        with_orientation(&plain, 1, true),
        unknown,
        far,
        b"not a jpeg".to_vec(),
    ] {
        let mut jpeg = source.clone();
        upright(&mut jpeg);
        assert_eq!(jpeg, source);
    }
}

#[test]
fn a_cut_off_jpeg_is_read_to_its_end_without_failing() {
    let source = with_orientation(&plain_jpeg(), 6, true);
    for end in 0..=source.len().min(64) {
        upright(&mut source[..end].to_vec());
    }
}
