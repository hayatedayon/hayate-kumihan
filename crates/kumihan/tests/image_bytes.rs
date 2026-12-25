//! The file behind an image handle, and pixels shrunk to a size.

use hayate_kumihan::display::{DecodedImage, ImageHandle};
use hayate_kumihan::ErrorKind;
#[cfg(feature = "svg")]
use hayate_kumihan::{Book, Chapter, DisplayItem, Engine, LayoutSettings};
use image::{ImageEncoder, Rgb, RgbImage};

fn png(width: u32, height: u32) -> Vec<u8> {
    let picture = RgbImage::from_pixel(width, height, Rgb([200, 100, 50]));
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&picture, width, height, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

/// A JPEG of 8 by 4 whose EXIF orientation asks for a quarter turn.
fn turned_jpeg() -> Vec<u8> {
    let picture = RgbImage::from_pixel(8, 4, Rgb([255, 0, 0]));
    let exif = vec![
        b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut out);
    encoder.set_exif_metadata(exif).unwrap();
    encoder
        .write_image(&picture, 8, 4, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

/// The handles of the images a chapter with `body` places, in a book that
/// holds `files`.
#[cfg(feature = "svg")]
fn placed(files: &[(&str, &[u8])], body: &str) -> Vec<ImageHandle> {
    let mut book = Book::default();
    for (name, bytes) in files {
        book.insert_image(format!("OEBPS/{name}"), bytes.to_vec());
    }
    let mut chapter = Chapter::default();
    chapter.href = "OEBPS/chap1.xhtml".to_string();
    chapter.xhtml = format!("<html><body>{body}</body></html>");
    chapter.linear = true;
    book.chapters = vec![chapter];
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages;
    pages
        .iter()
        .flat_map(|page| page.items())
        .filter_map(|item| match item {
            DisplayItem::Image(image) => Some(image.image().clone()),
            _ => None,
        })
        .collect()
}

fn size(pixels: &DecodedImage) -> (u32, u32) {
    (pixels.width(), pixels.height())
}

#[test]
fn a_raster_image_gives_its_file_and_shrinks_with_its_ratio() {
    let file = png(40, 20);
    let image = ImageHandle::from_encoded(file.clone()).unwrap();
    let encoded = image.encoded().unwrap().unwrap();
    assert_eq!(&*encoded.bytes, &file[..]);
    assert_eq!(encoded.media_type, "image/png");
    assert_eq!(encoded.exif_orientation, 1);

    let small = image.decode_scaled(10, 10).unwrap();
    assert_eq!(size(&small), (10, 5));
    assert_eq!(&small.rgba()[..4], [200, 100, 50, 255]);
    assert_eq!(size(&image.decode_scaled(100, 4).unwrap()), (8, 4));
    // An image that fits is not enlarged, and a side never goes to 0.
    assert_eq!(size(&image.decode_scaled(100, 100).unwrap()), (40, 20));
    assert_eq!(size(&image.decode_scaled(1, 100).unwrap()), (1, 1));
    for (width, height) in [(0, 5), (5, 0)] {
        let error = image.decode_scaled(width, height).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        let error = image.decode_at(width, height).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
}

#[test]
fn a_turned_file_says_how_it_is_turned() {
    let image = ImageHandle::from_encoded(turned_jpeg()).unwrap();
    assert_eq!((image.width(), image.height()), (4, 8));
    let encoded = image.encoded().unwrap().unwrap();
    assert_eq!(encoded.media_type, "image/jpeg");
    assert_eq!(encoded.exif_orientation, 6);
    assert_eq!(size(&image.decode_scaled(4, 4).unwrap()), (2, 4));
}

#[test]
fn a_handle_made_from_pixels_has_no_file_but_shrinks() {
    // Half transparent pixels stay premultiplied.
    let pixels = DecodedImage::new(4, 4, [60, 40, 20, 128].repeat(16)).unwrap();
    let image = ImageHandle::from_decoded(pixels);
    assert!(image.encoded().unwrap().is_none());
    let small = image.decode_scaled(2, 2).unwrap();
    assert_eq!(size(&small), (2, 2));
    assert_eq!(&small.rgba()[..4], [60, 40, 20, 128]);
}

#[cfg(feature = "svg")]
#[test]
fn an_svg_gives_its_text_and_is_drawn_at_the_smaller_size() {
    let file = "<svg xmlns='http://www.w3.org/2000/svg' width='80' height='40'>\
                <rect width='80' height='40' fill='red'/></svg>";
    let inline = "<svg width='30' height='30'><circle cx='15' cy='15' r='9'/></svg>";
    let images = placed(
        &[("a.svg", file.as_bytes())],
        &format!("<p><img src=\"a.svg\"/></p><p>{inline}</p>"),
    );
    assert_eq!(images.len(), 2);
    let encoded = images[0].encoded().unwrap().unwrap();
    assert_eq!(&*encoded.bytes, file.as_bytes());
    assert_eq!(encoded.media_type, "image/svg+xml");
    let small = images[0].decode_scaled(20, 20).unwrap();
    assert_eq!(size(&small), (20, 10));
    assert_eq!(&small.rgba()[..4], [255, 0, 0, 255]);

    let cut = images[1].encoded().unwrap().unwrap();
    assert_eq!(cut.media_type, "image/svg+xml");
    let text = std::str::from_utf8(&cut.bytes).unwrap();
    assert!(text.contains("<circle"), "{text}");
}
