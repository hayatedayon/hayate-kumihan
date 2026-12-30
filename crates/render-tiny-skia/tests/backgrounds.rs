//! Each layer of a background is drawn, the first one written on top.

use hayate_kumihan::display::{Item, Transform};
use hayate_kumihan::{
    BookBuilder, Color, Engine, LayoutSettings, LayoutWarningKind, Limit, Page, Rect, RectPlacement,
};
use hayate_kumihan_render_tiny_skia::{PixelRect, RenderOptions, Renderer};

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
    // Numbers of the outset count the border, and there is none here.
    let none = items("border-width:0;border-image-width:6px");
    let counted = items("border-width:0;border-image-width:6px;border-image-outset:2");
    assert_eq!(none, counted);
    assert_eq!((none.2, none.3), (6.0, 6.0));
}

#[test]
fn a_slice_without_a_unit_counts_picture_pixels() {
    let pieces = |slice: &str| {
        let mut engine = Engine::builder().system_fonts(false).build();
        let mut settings = LayoutSettings::default();
        settings.font_family = engine
            .load_user_font_bytes(include_bytes!(
                "../../kumihan/tests/fonts/HayateTestSerif.ttf"
            ))
            .expect("test font")
            .families
            .remove(0);
        let css = format!("border:8px solid;border-image:url({BLUE}) {slice}");
        let book = BookBuilder::new()
            .chapter_html(
                "chap1.xhtml",
                format!("<html><body><div style=\"{css}\"><p>\u{672c}</p></div></body></html>"),
            )
            .build()
            .unwrap();
        let mut session = engine.session(book).unwrap();
        let page = session.layout(&settings).unwrap().pages.remove(0);
        page.images()
            .map(|image| (image.rect(), image.crop()))
            .collect::<Vec<_>>()
    };
    assert!(!pieces("5").is_empty());
    assert_eq!(pieces("5"), pieces("25%"));
    assert_ne!(pieces("5"), pieces("50%"));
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

#[test]
fn a_gradient_frames_the_border_in_nine_pieces() {
    let background = "#00ff00;border:6px solid;\
                      border-image:linear-gradient(90deg, red 50%, blue 50%) 1";
    let got = colors(background, &[(2, 2), (-3, 2), (2, 20), (-3, 20), (30, 20)]);
    assert_eq!(
        got,
        [
            [255, 0, 0],
            [0, 0, 255],
            [255, 0, 0],
            [0, 0, 255],
            [0, 255, 0]
        ]
    );
    // Its own width is what is painted, not that of the border.
    let got = colors(
        "#00ff00;border:6px solid;\
         border-image:linear-gradient(red, red) 1 / 2px",
        &[(1, 20), (4, 20)],
    );
    assert_eq!(got, [[255, 0, 0], [0, 255, 0]]);
}

/// The page and drawing at `scale` of a box 300px wide with `declarations`,
/// and the box in the drawing (left, top, right, bottom).
fn tiled(declarations: &str, scale: f32) -> (Vec<[u8; 3]>, usize, usize) {
    let mut engine = Engine::builder().system_fonts(false).build();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    let css = format!("color:transparent;background-color:#010101;{declarations}");
    let book = BookBuilder::new()
        .chapter_html(
            "chap1.xhtml",
            format!("<html><body><div style=\"{css}\"><p>\u{672c}</p><p>\u{672c}</p><p>\u{672c}</p><p>\u{672c}</p></div></body></html>"),
        )
        .build()
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let page = session.layout(&settings).unwrap().pages.remove(0);
    let bounds = page.items().next().expect("the box").bounds();
    let drawn = Renderer::new()
        .render(&page, &RenderOptions::new(scale))
        .expect("drawn");
    let edge = |v: f32| (v * scale).round() as u32;
    let (left, right) = (edge(bounds.x) + 1, edge(bounds.x + bounds.width) - 1);
    let (top, bottom) = (edge(bounds.y) + 1, edge(bounds.y + bounds.height) - 1);
    let mut pixels = Vec::new();
    for y in top..bottom {
        for x in left..right {
            let p = drawn.pixmap().pixel(x, y).expect("inside the page");
            pixels.push([p.red(), p.green(), p.blue()]);
        }
    }
    (pixels, (right - left) as usize, (bottom - top) as usize)
}

#[test]
fn tiles_of_a_broken_size_leave_no_line_and_no_drift() {
    for scale in [1.0, 1.5] {
        for background in [
            format!("background-image:url({RED});background-size:7.3px 5.7px"),
            "background-image:linear-gradient(red, red);background-size:7.3px 5.7px".to_owned(),
        ] {
            let (pixels, ..) = tiled(&background, scale);
            assert!(
                pixels.iter().all(|&p| p == [255, 0, 0]),
                "{background} at {scale}"
            );
        }
        // One pixel of each tile is blue: the far side of the box holds as
        // many of them as the near side.
        let (pixels, width, height) = tiled(
            "background-image:linear-gradient(90deg, blue 40%, red 40%);\
             background-size:2.5px 100%",
            scale,
        );
        let row = &pixels[width * (height / 2)..][..width];
        let blue = |part: &[[u8; 3]]| part.iter().filter(|p| **p == [0, 0, 255]).count() as i32;
        let (near, far) = (blue(&row[..width / 3]), blue(&row[width - width / 3..]));
        assert!((near - far).abs() <= 2, "{near} {far} at {scale}");
    }
}

#[test]
fn spaced_and_rounded_tiles_fill_the_box_from_edge_to_edge() {
    for scale in [1.0, 1.5] {
        for repeat in ["space", "round"] {
            let (pixels, width, height) = tiled(
                &format!("background-image:url({RED});background-repeat:{repeat}"),
                scale,
            );
            let row = &pixels[..width];
            assert_eq!(row[0], [255, 0, 0], "{repeat} at {scale}");
            assert_eq!(row[width - 1], [255, 0, 0], "{repeat} at {scale}");
            let gap = [1, 1, 1];
            let gaps = pixels.iter().filter(|p| **p == gap).count();
            assert_eq!(gaps > 0, repeat == "space", "{repeat} at {scale}");
            assert!(height > 10);
        }
    }
}

#[test]
fn a_tile_smaller_than_the_pixels_is_one_item() {
    let (pixels, ..) = tiled(
        "background-image:url(data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAIAAAACUFjqAAAAEklEQVR42mP4z8CABzGMSmNDALfKY53W1e90AAAAAElFTkSuQmCC);background-size:0.01px 0.01px",
        1.0,
    );
    assert!(pixels.iter().all(|&p| p == [255, 0, 0]));
}

#[test]
fn a_background_is_placed_and_cut_by_its_boxes() {
    // A 10px border and 10px of padding around the text, drawn clear.
    let styled =
        |boxes: &str| format!("#00ff00;border:10px solid transparent;padding:10px;{boxes}");
    let points = [(5, 20), (15, 20), (25, 20)];
    let green = [0, 255, 0];
    let white = [255, 255, 255];
    let got = colors(&styled("background-clip:border-box"), &points);
    assert_eq!(got, [green, green, green]);
    let got = colors(&styled("background-clip:padding-box"), &points);
    assert_eq!(got, [white, green, green]);
    let got = colors(&styled("background-clip:content-box"), &points);
    assert_eq!(got, [white, white, green]);
    // A picture that does not repeat stands at the corner of its box.
    for (origin, at) in [("border-box", 5), ("padding-box", 15), ("content-box", 25)] {
        let got = colors(
            &styled(&format!(
                "background:url({RED}) no-repeat left top #00ff00;background-origin:{origin}"
            )),
            &[(at, at)],
        );
        assert_eq!(got, [[255, 0, 0]], "{origin}");
    }
}

#[test]
fn a_declaration_that_is_not_read_leaves_the_one_before() {
    for wrong in [
        "background: bogus",
        "background: #ff0000 url(x.png), #0000ff",
        "background: url(x.png) url(y.png)",
        "background: element(#mark) #ff0000",
        "background: url(x.png) 5 5 #ff0000",
        "background: url(x.png) repeat-x repeat #ff0000",
        "background-image: red",
        "background-image: -webkit-gradient(linear, left top, left bottom, from(red), to(red))",
        "background-size: -2px",
        "background-size: nan%",
    ] {
        let got = colors(&format!("#00ff00;{wrong}"), &[(50, 20)]);
        assert_eq!(got, [[0, 255, 0]], "{wrong}");
    }
}

#[test]
fn each_direction_of_a_two_word_repeat_is_read() {
    let points = [(5, 5), (25, 5), (5, 25), (25, 25)];
    let (red, white) = ([255, 0, 0], [255, 255, 255]);
    for (repeat, want) in [
        ("repeat no-repeat", [red, red, white, white]),
        ("no-repeat repeat", [red, white, red, white]),
        ("repeat repeat", [red, red, red, red]),
    ] {
        let got = colors(&format!("#ffffff url({RED}) {repeat}"), &points);
        assert_eq!(got, want, "{repeat}");
    }
}

/// A red pixel beside a blue one.
const TWO: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAIAAAB7QOjdAAAADUlEQVR42mP4zwAE/wEHAAH/PX2MSQAAAABJRU5ErkJggg==";

#[test]
fn a_pixelated_background_keeps_hard_edges() {
    let got = colors(
        &format!("url({TWO}) 0 0 / 20px 10px; image-rendering: pixelated"),
        &[(9, 5), (10, 5), (29, 5), (30, 5)],
    );
    let (red, blue) = ([255, 0, 0], [0, 0, 255]);
    assert_eq!(got, [red, blue, red, blue]);
}

#[test]
fn a_clip_path_is_laid_over_the_border_box_of_a_cut_background() {
    let got = colors(
        "linear-gradient(red, red) content-box; padding: 20px; clip-path: inset(0 0 0 30px)",
        &[(5, 30), (15, 30)],
    );
    let (red, white) = ([255, 0, 0], [255, 255, 255]);
    assert_eq!(got, [white, red]);
}

#[test]
fn a_picture_cut_by_the_padding_keeps_the_round_of_each_corner() {
    let got = colors(
        &format!("url({RED}); border-radius: 30px 0 0 0"),
        &[(2, 2), (-3, -3), (-3, 2)],
    );
    let (red, white) = ([255, 0, 0], [255, 255, 255]);
    assert_eq!(got, [white, red, red]);
}

#[test]
fn corners_of_a_picture_stay_round_with_a_clip_path_and_a_mask() {
    let (red, white) = ([255, 0, 0], [255, 255, 255]);
    let got = colors(
        &format!("url({RED}); border-radius: 30px 0 0 0; clip-path: inset(0)"),
        &[(2, 2), (-3, -3), (-3, 2)],
    );
    assert_eq!(got, [white, red, red]);
    // The corner of the content box, with a mask laid over the border box.
    // The corner there is 20px, the 30px of the border less the padding.
    let got = colors(
        &format!(
            "url({RED}) content-box; padding: 10px; border-radius: 30px 0 0 0; \
             mask-image: linear-gradient(black, black)"
        ),
        &[(2, 2), (40, 40), (-13, 12)],
    );
    assert_eq!(got, [white, red, red]);
}

#[test]
fn the_prefixed_background_clip_is_the_same_as_the_plain_one() {
    let (red, lime) = ([255, 0, 0], [0, 255, 0]);
    // A lime layer over the border box, under a red one that is cut.
    let layers = "linear-gradient(red, red), linear-gradient(lime, lime); padding: 20px; \
                  -webkit-background-clip: content-box, border-box";
    let got = colors(layers, &[(5, 30), (25, 30)]);
    assert_eq!(got, [lime, red]);
    // The one written later wins.
    let got = colors(
        &format!("{layers}; background-clip: border-box"),
        &[(5, 30)],
    );
    assert_eq!(got, [red]);
}

#[test]
fn a_box_cut_by_columns_places_percentages_in_the_whole_box() {
    let css = "div { column-count: 2; color: transparent; \
               background-image: linear-gradient(red, blue); background-size: 100% 100% }";
    let body = format!("<div>{}</div>", "<br/>\u{672c}".repeat(150));
    let pieces: Vec<_> = pages_of(css, &body)
        .iter()
        .map(|page| {
            page.items()
                .find_map(|item| match item {
                    Item::Rect(r) if r.effects().gradient.is_some() => {
                        let tile = r.effects().tile.map(|t| (t.rect.y, t.rect.height));
                        Some((r.rect().height, tile))
                    }
                    _ => None,
                })
                .expect("the box")
        })
        .collect();
    assert!(pieces.len() >= 2, "one page");
    let whole: f32 = pieces.iter().map(|piece| piece.0).sum();
    let mut before = 0.0;
    for (length, tile) in &pieces {
        let (y, height) = tile.expect("tiled");
        assert!((height - whole).abs() < 0.1, "{pieces:?}");
        assert!((y + before).abs() < 0.1, "{pieces:?}");
        before += length;
    }
}

#[test]
fn a_box_cut_in_vertical_writing_goes_on_with_its_pattern() {
    let css = "body { writing-mode: vertical-rl } div { color: transparent; \
               background-image: linear-gradient(to left, red, blue); \
               background-size: 70px 100% }";
    let body = format!("<div>{}</div>", "<br/>\u{672c}".repeat(80));
    let boxes: Vec<_> = pages_of(css, &body)
        .iter()
        .map(|page| {
            page.items()
                .find_map(|item| match item {
                    Item::Rect(r) if r.effects().gradient.is_some() => {
                        let at = r.effects().tile.map_or(0.0, |t| t.rect.x);
                        Some((r.rect().width, at))
                    }
                    _ => None,
                })
                .expect("the box")
        })
        .collect();
    assert!(boxes.len() >= 2, "one page");
    // The first piece is on the right: the pattern of the second one starts
    // as far to the right of its own box as the first piece is wide.
    let step = |width: f32, at: f32| (width - at).rem_euclid(70.0);
    let (first, second) = (boxes[0], boxes[1]);
    let gone = step(first.0, first.1) - first.0;
    assert!(
        (step(second.0, second.1) - gone.rem_euclid(70.0)).abs() < 0.1,
        "{boxes:?}"
    );
}

#[test]
fn colour_stops_past_the_cap_are_left_out_with_a_warning() {
    let stops: String = (0..1500)
        .map(|at| if at % 2 == 0 { "red," } else { "blue," })
        .collect();
    let body = format!(
        "<div style=\"width:600px;height:800px;color:transparent;\
         background-image:linear-gradient({stops}lime)\">x</div>"
    );
    let mut engine = Engine::builder().system_fonts(false).build();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    let book = BookBuilder::new()
        .chapter_html("chap1.xhtml", format!("<html><body>{body}</body></html>"))
        .build()
        .unwrap();
    let chapter = engine.session(book).unwrap().layout(&settings).unwrap();
    assert!(chapter.warnings.iter().any(|warning| matches!(
        warning.kind,
        LayoutWarningKind::LimitReached(Limit::GradientStops)
    )));
    let kept = chapter
        .pages
        .iter()
        .flat_map(|page| page.items())
        .find_map(|item| match item {
            Item::Rect(r) => r.effects().gradient.clone(),
            _ => None,
        })
        .expect("the gradient")
        .stops;
    assert_eq!(kept.len(), 1024);
    assert_eq!(kept[1023], (1.0, Color::rgb(0, 255, 0)));
}

#[test]
fn a_turned_box_turns_its_tiles() {
    let pattern = "background-image:linear-gradient(90deg,#ff0000 50%,#0000ff 50%);\
                   background-size:13px 100%;background-position:3px 0";
    let (upright, width, height) = tiled(pattern, 1.0);
    let (turned, ..) = tiled(&format!("{pattern};transform:rotate(180deg)"), 1.0);
    let mut differing = 0;
    for y in 0..height {
        for x in 0..width {
            if turned[y * width + x] != upright[(height - 1 - y) * width + (width - 1 - x)] {
                differing += 1;
            }
        }
    }
    // The edges of the stripes may be rounded to the other side.
    assert!(differing <= height * (width / 13 + 1) * 2, "{differing}");
}

#[test]
fn small_tiles_copied_from_one_repeat_exactly() {
    for pattern in [
        "background-image:conic-gradient(#ff0000,#00ff00,#0000ff);background-size:16px 12px"
            .to_owned(),
        format!("background-image:url({TWO});background-size:16px 12px"),
    ] {
        let (pixels, width, height) = tiled(&pattern, 1.0);
        for y in 0..height {
            for x in 0..width {
                let first = pixels[(y % 12) * width + x % 16];
                assert_eq!(pixels[y * width + x], first, "{pattern} at {x},{y}");
            }
        }
        assert!(pixels.iter().any(|p| *p != pixels[0]), "{pattern}");
    }
}

/// The `y` of the tile of each page of a tall box of stripes, and the height
/// of the box on the first page.
fn phases(extra: &str) -> (Vec<f32>, f32) {
    let css = format!(
        "div {{ color: transparent; background-image: linear-gradient(red, blue); \
         background-size: 100% 70px; {extra} }}"
    );
    let body = format!("<div>{}</div>", "<br/>\u{672c}".repeat(80));
    let pages = pages_of(&css, &body);
    let boxes: Vec<_> = pages
        .iter()
        .map(|page| {
            page.items()
                .find_map(|item| match item {
                    hayate_kumihan::Item::Rect(r) => {
                        Some((r.rect().height, r.effects().tile.map_or(0.0, |t| t.rect.y)))
                    }
                    _ => None,
                })
                .expect("the box")
        })
        .collect();
    (boxes.iter().map(|b| b.1).collect(), boxes[0].0)
}

#[test]
fn a_box_cut_by_pages_goes_on_with_its_pattern() {
    let (phase, first) = phases("");
    assert!(phase.len() >= 2, "one page");
    assert_eq!(phase[0], 0.0);
    assert!((phase[1] + first).abs() < 0.01, "{phase:?} {first}");
    let (phase, _) = phases("box-decoration-break: clone");
    assert!(phase.iter().all(|y| *y == 0.0), "{phase:?}");
}

#[test]
fn layers_past_the_pages_they_may_cover_are_left_out() {
    // A rectangle over the whole page filled with a gradient of one colour.
    let layer = |colour: &str| {
        let body = format!(
            "<div style=\"width:600px;height:800px;background-image:\
             linear-gradient({colour},{colour});color:transparent\">x</div>"
        );
        pages_of("body{margin:0}", &body)[0]
            .items()
            .find_map(|item| match item {
                Item::Rect(rect) => rect.effects().gradient.clone().map(Some),
                _ => None,
            })
            .expect("the gradient")
    };
    let mut page = Page::new((600.0, 800.0));
    let mut fill = |gradient| {
        let mut rect = RectPlacement::new(Rect::new(0.0, 0.0, 600.0, 800.0), Color::BLACK);
        rect.effects_mut().gradient = gradient;
        page.push_rect(rect);
    };
    let red = layer("#ff0000");
    for _ in 0..90 {
        fill(red.clone());
    }
    fill(layer("#0000ff"));
    let drawn = Renderer::new()
        .render(&page, &RenderOptions::new(1.0))
        .expect("drawn");
    let pixel = drawn.pixmap().pixel(300, 400).expect("inside the page");
    assert_eq!([pixel.red(), pixel.blue()], [255, 0]);
    assert_eq!(drawn.report().effects_dropped(), 1);
    // A window leaves out the layers that the whole drawing does.
    let options = RenderOptions::new(1.0).with_window(PixelRect::new(300, 400, 10, 10));
    let part = Renderer::new().render(&page, &options).expect("drawn");
    let pixel = part.pixmap().pixel(0, 0).expect("inside the window");
    assert_eq!([pixel.red(), pixel.blue()], [255, 0]);
    assert_eq!(part.report().effects_dropped(), 1);
}

/// The pages of `body` with `css`, 600 by 800.
fn pages_of(css: &str, body: &str) -> Vec<hayate_kumihan::Page> {
    let mut engine = Engine::builder().system_fonts(false).build();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    settings.page_width = 600.0;
    settings.page_height = 800.0;
    let html = format!("<html><head><style>{css}</style></head><body>{body}</body></html>");
    let book = BookBuilder::new()
        .chapter_html("chap1.xhtml", html)
        .build()
        .unwrap();
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages.clone()
}

/// The rectangles of the pictures of the first page.
fn pictures(css: &str, body: &str) -> Vec<(f32, f32, f32, f32)> {
    pages_of(css, body)[0]
        .images()
        .map(|image| {
            let r = image.rect();
            (r.x, r.y, r.width, r.height)
        })
        .collect()
}

#[test]
fn border_picture_widths_follow_percentages_slices_and_the_box() {
    let body = "<div><p>\u{672c}</p></div>";
    let of = |rules: &str| {
        pictures(
            &format!("div{{border:4px solid;border-image-source:url({BLUE});{rules}}}"),
            body,
        )
    };
    // Widths that cross each other are shrunk to meet.
    let crossed = of("border-image-width:1000px;border-image-slice:25%");
    let plain = of("");
    let span = plain.iter().map(|r| r.0 + r.2).fold(f32::MIN, f32::max)
        - plain.iter().map(|r| r.0).fold(f32::MAX, f32::min);
    let corner = crossed[0];
    assert!(
        corner.2 > 4.0 && corner.2 * 2.0 <= span + 0.01,
        "{crossed:?}"
    );
    // `auto` is the size of the slice, a percentage a share of the area.
    let auto = of("border-image-width:auto;border-image-slice:5");
    assert_eq!((auto[0].2, auto[0].3), (5.0, 5.0));
    let share = of("border-image-width:10%;border-image-slice:25%");
    assert!((share[0].2 - span * 0.1).abs() < 0.01, "{share:?} {span}");
    // A border that is not drawn counts as none.
    assert_eq!(of("border-style:none"), of("border-width:0"));
}

#[test]
fn layers_are_drawn_in_vertical_writing_across_pages_and_on_the_paper() {
    let layers =
        format!("linear-gradient(red, red) left top / 10px 10px no-repeat, url({BLUE}) #00ff00");
    let filled = |pages: &[hayate_kumihan::Page]| {
        pages
            .iter()
            .all(|page| page.images().next().is_some() && page.items().count() > 1)
    };
    let tall = "<p>\u{672c}</p>".repeat(60);
    let pages = pages_of(
        &format!("div{{background:{layers}}}"),
        &format!("<div>{tall}</div>"),
    );
    assert!(pages.len() > 1 && filled(&pages));
    let pages = pages_of(
        &format!("html{{writing-mode:vertical-rl}}div{{background:{layers}}}"),
        &format!("<div>{tall}</div>"),
    );
    assert!(filled(&pages));
    // The ground of the paper takes the layers too.
    let pages = pages_of(&format!("body{{background:{layers}}}"), &tall);
    assert!(pages[0].images().next().is_some());
}

#[test]
fn a_box_cut_by_columns_turns_and_clips_each_piece_by_its_own_place() {
    // The shadow gives each piece an item of the whole box to compare with.
    let css = "div { column-count: 2; color: transparent; padding: 10px; \
               border-radius: 20px; clip-path: inset(0); transform: rotate(3deg); \
               box-shadow: 0 0 1px black; background-image: linear-gradient(red, blue); \
               background-origin: content-box; background-clip: content-box; \
               background-size: 100% 50% }";
    let body = format!("<div>{}</div>", "<br/>\u{672c}".repeat(150));
    // In vertical writing the pieces go on to the left, so solving the box
    // again moves the painted rectangle, not only its length.
    for writing in ["horizontal-tb", "vertical-rl"] {
        let css = format!("body {{ writing-mode: {writing} }} {css}");
        each_piece_goes_by_its_own_place(&css, &body);
    }
}

fn each_piece_goes_by_its_own_place(css: &str, body: &str) {
    let mut checked = 0;
    for page in pages_of(css, body) {
        let mut outer = None;
        for item in page.items() {
            let Item::Rect(rect) = item else {
                continue;
            };
            let (at, effects) = (rect.rect(), rect.effects());
            // The same turn, seen from the corner of the page.
            let on_page = effects.transform.map(|turn| {
                Transform::translate(at.x, at.y)
                    .then(turn)
                    .then(Transform::translate(-at.x, -at.y))
            });
            if !effects.shadow.is_empty() {
                outer = Some((at, on_page.expect("turned")));
                continue;
            }
            if effects.gradient.is_none() {
                continue;
            }
            let (whole, turn) = outer.expect("the box under its picture");
            let based = effects.reference_box.expect("based on the border box");
            for (got, want) in [
                (at.x + based.x, whole.x),
                (at.y + based.y, whole.y),
                (based.width, whole.width),
                (based.height, whole.height),
            ] {
                assert!((got - want).abs() < 0.01, "{based:?} {at:?} {whole:?}");
            }
            let on_page = on_page.expect("turned");
            for (got, want) in on_page.0.iter().zip(turn.0) {
                assert!((got - want).abs() < 0.01, "{on_page:?} {turn:?}");
            }
            checked += 1;
        }
    }
    assert!(checked >= 2, "one piece");
}

#[test]
fn a_gradient_in_a_box_with_radii_past_its_sides_keeps_round_ends() {
    let (red, white) = ([255, 0, 0], [255, 255, 255]);
    // 40px high with 999px corners: both ends are half circles.
    let got = colors(
        "linear-gradient(red, red); border-radius: 999px; height: 40px; overflow: hidden",
        &[(20, 20), (300, 2), (-21, 20), (2, 2), (-3, -3)],
    );
    assert_eq!(got, [red, red, red, white, white]);
}
