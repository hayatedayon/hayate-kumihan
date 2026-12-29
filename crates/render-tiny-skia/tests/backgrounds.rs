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
