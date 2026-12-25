//! A photograph with an EXIF orientation shows turned as the orientation says,
//! unless `image-orientation: none` asks for the pixels as they are stored.

use hayate_kumihan::display::ImageHandle;
use hayate_kumihan::{Book, Chapter, DisplayItem, Engine, LayoutSettings};
use image::{ExtendedColorType, ImageEncoder, Rgb, RgbImage};

/// An 8 x 4 picture, red on the left and blue on the right, whose EXIF
/// orientation asks for a quarter turn clockwise: it shows 4 x 8 with red on
/// top.
fn turned(encode: impl FnOnce(&RgbImage, Vec<u8>) -> Vec<u8>) -> Vec<u8> {
    let picture = RgbImage::from_fn(8, 4, |x, _| {
        if x < 4 {
            Rgb([255, 0, 0])
        } else {
            Rgb([0, 0, 255])
        }
    });
    // A TIFF header and one entry: orientation (0x0112), a short, 6.
    let exif = vec![
        b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ];
    encode(&picture, exif)
}

fn write(encoder: impl ImageEncoder, picture: &RgbImage) {
    encoder
        .write_image(picture, 8, 4, ExtendedColorType::Rgb8)
        .unwrap();
}

fn jpeg() -> Vec<u8> {
    turned(|picture, exif| {
        let mut out = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 100);
        encoder.set_exif_metadata(exif).unwrap();
        write(encoder, picture);
        out
    })
}

fn png() -> Vec<u8> {
    turned(|picture, exif| {
        let mut out = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut out);
        encoder.set_exif_metadata(exif).unwrap();
        write(encoder, picture);
        out
    })
}

fn webp() -> Vec<u8> {
    turned(|picture, exif| {
        let mut out = Vec::new();
        let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
        encoder.set_exif_metadata(exif).unwrap();
        write(encoder, picture);
        out
    })
}

/// The handles of the images a chapter with `body` places.
fn placed(name: &str, bytes: &[u8], body: &str) -> Vec<ImageHandle> {
    let mut book = Book::default();
    book.insert_image(format!("OEBPS/{name}"), bytes.to_vec());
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
            DisplayItem::Image(img) => Some(img.image().clone()),
            _ => None,
        })
        .collect()
}

/// The size, and whether the top left pixel is red and the bottom left one.
fn shape(image: &ImageHandle) -> (u32, u32, bool, bool) {
    let pixels = image.decode().unwrap();
    let red = |row: u32| {
        let at = (row * pixels.width() * 4) as usize;
        pixels.rgba()[at] > 200 && pixels.rgba()[at + 2] < 80
    };
    assert_eq!(
        (image.width(), image.height()),
        (pixels.width(), pixels.height())
    );
    (
        pixels.width(),
        pixels.height(),
        red(0),
        red(pixels.height() - 1),
    )
}

const SHOWN: (u32, u32, bool, bool) = (4, 8, true, false);
const STORED: (u32, u32, bool, bool) = (8, 4, true, true);

#[test]
fn every_format_with_an_orientation_is_turned() {
    for (name, bytes) in [("a.jpg", jpeg()), ("a.png", png()), ("a.webp", webp())] {
        let images = placed(name, &bytes, &format!("<img src=\"{name}\"/>"));
        assert_eq!(images.len(), 1, "{name}");
        assert_eq!(shape(&images[0]), SHOWN, "{name}");
        let handle = ImageHandle::from_encoded(bytes).unwrap();
        assert_eq!(shape(&handle), SHOWN, "{name}");
    }
}

#[test]
fn image_orientation_none_keeps_the_pixels_as_stored() {
    let bytes = jpeg();
    let body = "<img src=\"a.jpg\"/>\
                <div style=\"image-orientation:none\"><img src=\"a.jpg\"/>\
                <img src=\"a.jpg\" style=\"image-orientation:from-image\"/></div>";
    let images = placed("a.jpg", &bytes, body);
    let shapes: Vec<_> = images.iter().map(shape).collect();
    assert_eq!(shapes, [SHOWN, STORED, SHOWN]);
    assert_eq!(images[0].id(), images[2].id());
    assert_ne!(images[0].id(), images[1].id());
    assert!(!images[0].same_image(&images[1]));
}

#[test]
fn a_background_is_turned_the_same_way() {
    for (style, expected) in [("", SHOWN), ("image-orientation:none;", STORED)] {
        let body = format!(
            "<div style=\"{style}background-image:url(a.jpg);width:40px;height:40px\">a</div>"
        );
        let shapes: Vec<_> = placed("a.jpg", &jpeg(), &body).iter().map(shape).collect();
        assert_eq!(shapes.first(), Some(&expected), "{style}");
    }
}

#[test]
fn the_size_of_an_image_of_a_book_is_the_size_it_shows() {
    let mut book = Book::default();
    book.insert_image("OEBPS/a.jpg".to_string(), jpeg());
    let info = book.image_info("OEBPS/a.jpg").unwrap();
    assert_eq!((info.width, info.height), (Some(4), Some(8)));
}

#[cfg(feature = "svg")]
#[test]
fn a_photograph_inside_an_svg_is_turned() {
    let body = "<svg width='4' height='8' viewBox='0 0 4 8'><image href='a.jpg' width='4' height='8'/></svg>";
    let images = placed("a.jpg", &jpeg(), body);
    assert_eq!(shape(&images[0]), SHOWN);
}
