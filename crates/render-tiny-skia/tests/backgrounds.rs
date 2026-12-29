//! Each layer of a background is drawn, the first one written on top.

use hayate_kumihan::{BookBuilder, Engine, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

/// A red square of 10px and a blue one of 20px.
const RED: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAIAAAACUFjqAAAAEklEQVR42mP4z8CABzGMSmNDALfKY53W1e90AAAAAElFTkSuQmCC";
const BLUE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABQAAAAUCAIAAAAC64paAAAAGUlEQVR42mNgYPhPARrVPKp5VPOo5gHVDAAUwI6AwA6ITgAAAABJRU5ErkJggg==";

/// The colours at `points` of a box with `background`. A negative place is
/// counted from the far edge.
fn colors(background: &str, points: &[(i32, i32)]) -> Vec<[u8; 3]> {
    let mut engine = Engine::builder().system_fonts(false).build();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    let css = format!("color:transparent;background:{background}");
    let book = BookBuilder::new()
        .chapter_html(
            "chap1.xhtml",
            format!("<html><body><div style=\"{css}\"><p>\u{672c}</p><p>\u{672c}</p><p>\u{672c}</p></div></body></html>"),
        )
        .build()
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let page = session.layout(&settings).unwrap().pages.remove(0);
    let corner = page.items().next().expect("a painted box").bounds();
    let drawn = Renderer::new()
        .render(&page, &RenderOptions::new(1.0))
        .expect("drawn");
    points
        .iter()
        .map(|&(x, y)| {
            let place = |at: i32, start: f32, size: f32| {
                let from = if at < 0 { start + size } else { start };
                (from as i32 + at) as u32
            };
            let pixel = drawn
                .pixmap()
                .pixel(
                    place(x, corner.x, corner.width),
                    place(y, corner.y, corner.height),
                )
                .expect("inside the page");
            [pixel.red(), pixel.green(), pixel.blue()]
        })
        .collect()
}

#[test]
fn a_gradient_lies_over_the_background_colour() {
    let got = colors(
        "linear-gradient(transparent, transparent), #00ff00",
        &[(50, 50)],
    );
    assert_eq!(got, [[0, 255, 0]]);
}

#[test]
fn pictures_are_stacked_in_the_order_written() {
    let background =
        format!("url({RED}) no-repeat left top, url({BLUE}) no-repeat left top, #00ff00");
    let got = colors(&background, &[(5, 5), (15, 15), (50, 50)]);
    assert_eq!(got, [[255, 0, 0], [0, 0, 255], [0, 255, 0]]);
}

#[test]
fn each_layer_has_its_own_place_and_tiling() {
    let background = format!(
        "linear-gradient(red, red) , url({BLUE}) repeat-x left bottom, \
         url({RED}) no-repeat right top #ffffff"
    );
    let got = colors(&background, &[(50, 50)]);
    assert_eq!(got, [[255, 0, 0]]);
    let background =
        format!("url({BLUE}) repeat-x left bottom, url({RED}) no-repeat right top #ffffff");
    let got = colors(&background, &[(5, -5), (-5, -5), (-5, 5), (50, 50)]);
    assert_eq!(
        got,
        [[0, 0, 255], [0, 0, 255], [255, 0, 0], [255, 255, 255]]
    );
}

#[test]
fn a_border_picture_takes_its_own_width_and_outset() {
    let items = |declarations: &str| {
        let mut engine = Engine::builder().system_fonts(false).build();
        let mut settings = LayoutSettings::default();
        settings.font_family = engine
            .load_user_font_bytes(include_bytes!(
                "../../kumihan/tests/fonts/HayateTestSerif.ttf"
            ))
            .expect("test font")
            .families
            .remove(0);
        let css = format!("border:4px solid;border-image-source:url({RED});{declarations}");
        let book = BookBuilder::new()
            .chapter_html(
                "chap1.xhtml",
                format!("<html><body><div style=\"{css}\"><p>\u{672c}</p></div></body></html>"),
            )
            .build()
            .unwrap();
        let mut session = engine.session(book).unwrap();
        let page = session.layout(&settings).unwrap().pages.remove(0);
        let pictures: Vec<_> = page.images().map(|image| image.rect()).collect();
        let left = pictures.iter().map(|r| r.x).fold(f32::MAX, f32::min);
        let top = pictures.iter().map(|r| r.y).fold(f32::MAX, f32::min);
        let corner = pictures[0];
        (left, top, corner.width, corner.height)
    };
    // Without them the picture lies on the border itself.
    let (left, top, width, height) = items("");
    assert_eq!((width, height), (4.0, 4.0));
    let wide = items("border-image-width:3 10px");
    assert_eq!(wide, (left, top, 10.0, 12.0));
    let out = items("border-image-outset:2px 2");
    assert_eq!(out, (left - 8.0, top - 2.0, 4.0, 4.0));
    let short = items(&format!("border-image:url({RED}) 30% / 6px / 1px"));
    assert_eq!(short, (left - 1.0, top - 1.0, 6.0, 6.0));
}

#[test]
fn a_gradient_layer_takes_its_size_place_and_tiling() {
    // A stripe 2px high along the bottom leaves the rest of the box alone.
    let got = colors(
        "linear-gradient(red, red) left bottom / 100% 2px no-repeat, #00ff00",
        &[(50, -1), (50, -5), (50, 5)],
    );
    assert_eq!(got, [[255, 0, 0], [0, 255, 0], [0, 255, 0]]);
    // Tiles of 10px by 4px, repeated across the top edge only.
    let got = colors(
        "linear-gradient(90deg, red 50%, blue 50%) 0 0 / 10px 4px repeat-x, #00ff00",
        &[(2, 2), (7, 2), (12, 2), (2, 6)],
    );
    assert_eq!(got, [[255, 0, 0], [0, 0, 255], [255, 0, 0], [0, 255, 0]]);
}

#[test]
fn a_shorthand_leaves_the_blend_mode_of_an_earlier_declaration() {
    let background = format!("url({RED}) no-repeat left top, #0000ff");
    let plain = colors(&background, &[(5, 5)]);
    let mixed = colors(
        &format!("none; background-blend-mode: multiply; background: {background}"),
        &[(5, 5)],
    );
    assert_eq!(plain, [[255, 0, 0]]);
    assert_eq!(mixed, [[0, 0, 0]]);
}
