//! The CSS `image-rendering` of an element reaches the images it places.

use hayate_kumihan::display::{ImagePlacement, ImageRendering};
use hayate_kumihan::{Book, Chapter, DisplayItem, Engine, LayoutSettings};
use image::{ImageEncoder, RgbImage};

fn png() -> Vec<u8> {
    let picture = RgbImage::new(8, 8);
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&picture, 8, 8, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

/// The images a chapter with `body` places.
fn placed(body: &str) -> Vec<ImagePlacement> {
    let mut book = Book::default();
    book.insert_image("OEBPS/a.png".to_string(), png());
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
            DisplayItem::Image(img) => Some(img.clone()),
            _ => None,
        })
        .collect()
}

fn renderings(body: &str) -> Vec<ImageRendering> {
    placed(body)
        .iter()
        .map(ImagePlacement::image_rendering)
        .collect()
}

#[test]
fn every_value_of_image_rendering() {
    use ImageRendering::{Auto, Pixelated};
    for (value, expected) in [
        ("auto", Auto),
        ("smooth", Auto),
        ("high-quality", Auto),
        ("-webkit-optimize-contrast", Auto),
        ("pixelated", Pixelated),
        ("crisp-edges", Pixelated),
        ("-moz-crisp-edges", Pixelated),
        // An unknown value drops the declaration, so the one before stands.
        ("sharpest", Pixelated),
    ] {
        let body = format!(
            "<img src=\"a.png\" style=\"image-rendering:pixelated;image-rendering:{value}\"/>"
        );
        assert_eq!(renderings(&body), [expected], "{value}");
    }
}

#[test]
fn image_rendering_is_inherited() {
    use ImageRendering::{Auto, Pixelated};
    let body = "<img src=\"a.png\"/>\
                <div style=\"image-rendering:pixelated\"><img src=\"a.png\"/>\
                <img src=\"a.png\" style=\"image-rendering:auto\"/>\
                <p>a<img src=\"a.png\" style=\"width:1em\"/></p></div>";
    assert_eq!(renderings(body), [Auto, Pixelated, Auto, Pixelated]);
}

#[test]
fn a_background_follows_the_element_that_shows_it() {
    let body = "<div style=\"image-rendering:pixelated;background-image:url(a.png);\
                width:40px;height:40px\">a</div>";
    let renderings = renderings(body);
    assert!(!renderings.is_empty());
    assert!(renderings.iter().all(|r| *r == ImageRendering::Pixelated));
}

#[cfg(feature = "svg")]
#[test]
fn a_picture_inside_an_svg_element_follows_it() {
    let body = "<svg style='image-rendering:pixelated' width='8' height='8' viewBox='0 0 8 8'>\
                <image href='a.png' width='8' height='8'/></svg>";
    assert_eq!(renderings(body), [ImageRendering::Pixelated]);
}

#[test]
fn a_list_marker_image_follows_the_list() {
    let body = "<ul style=\"image-rendering:pixelated\">\
                <li style=\"list-style-image:url(a.png)\">a</li></ul>";
    assert_eq!(renderings(body), [ImageRendering::Pixelated]);
}
