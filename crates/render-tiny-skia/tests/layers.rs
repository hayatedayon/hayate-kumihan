//! A layer is drawn by itself and put on the page with its effects.

use hayate_kumihan::display::{DisplayEffects, Gradient};
use hayate_kumihan::ClipCoord;
use hayate_kumihan::{BlendMode, BookBuilder, CancelToken, ClipPath, Engine, LayoutSettings};
use hayate_kumihan::{
    Color, ErrorKind, FilterFn, GroupEffects, Page, Rect, RectPlacement, Shadow, Transform,
};
use hayate_kumihan::{DecodedImage, ImageHandle};
use hayate_kumihan_render_tiny_skia::{PixelRect, RenderOptions, Rendered, Renderer};

const RED: Color = Color {
    r: 255,
    g: 0,
    b: 0,
    a: 255,
};
const BLUE: Color = Color {
    r: 0,
    g: 0,
    b: 255,
    a: 255,
};

fn rect(page: &mut Page, x: f32, y: f32, w: f32, h: f32, color: Color) {
    page.push_rect(RectPlacement::new(Rect::new(x, y, w, h), color));
}

/// Two squares that overlap, in one layer over the whole page.
fn overlapping(effects: GroupEffects) -> Page {
    let mut page = Page::new((100.0, 100.0));
    rect(&mut page, 10.0, 10.0, 40.0, 40.0, RED);
    rect(&mut page, 30.0, 30.0, 40.0, 40.0, BLUE);
    page.layer_for_tests(0..2, Rect::new(0.0, 0.0, 100.0, 100.0), None, effects)
        .unwrap();
    page
}

fn faded(opacity: f32) -> GroupEffects {
    let mut effects = GroupEffects::default();
    effects.opacity = opacity;
    effects
}

fn draw(page: &Page, options: RenderOptions) -> Rendered {
    Renderer::new().render(page, &options).expect("drawn")
}

fn at(drawn: &Rendered, x: u32, y: u32) -> [u8; 4] {
    let p = drawn.pixmap().pixel(x, y).unwrap();
    [p.red(), p.green(), p.blue(), p.alpha()]
}

#[track_caller]
fn near(got: [u8; 4], want: [u8; 4]) {
    assert!(
        got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2),
        "{got:?} {want:?}"
    );
}

#[test]
fn opacity_is_applied_to_the_group_as_a_whole() {
    let drawn = draw(&overlapping(faded(0.5)), RenderOptions::new(1.0));
    // Where the squares overlap only the upper one shows through.
    near(at(&drawn, 40, 40), [127, 127, 255, 255]);
    near(at(&drawn, 15, 15), [255, 127, 127, 255]);
    near(at(&drawn, 5, 5), [255, 255, 255, 255]);
    assert_eq!(drawn.report().effects_dropped(), 0);
}

#[test]
fn a_window_has_the_pixels_of_the_whole_page() {
    let mut effects = faded(0.7);
    effects.filter.push(FilterFn::Blur(6.0));
    let page = overlapping(effects);
    for scale in [1.0f32, 3.0] {
        let whole = draw(&page, RenderOptions::new(scale));
        let side = (100.0 * scale) as u32;
        for x in [0, side / 3, side / 2] {
            for y in [0, side / 3, side / 2] {
                let window = PixelRect::new(x, y, side / 4, side / 4);
                let part = draw(&page, RenderOptions::new(scale).with_window(window));
                for py in 0..side / 4 {
                    for px in 0..side / 4 {
                        assert_eq!(
                            at(&part, px, py),
                            at(&whole, x + px, y + py),
                            "{scale} {x} {y} {px} {py}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_fifth_layer_inside_four_is_not_made() {
    let mut page = overlapping(faded(0.9));
    for _ in 0..4 {
        page.layer_for_tests(0..2, Rect::new(0.0, 0.0, 100.0, 100.0), None, faded(0.9))
            .unwrap();
    }
    let drawn = draw(&page, RenderOptions::new(1.0));
    assert_eq!(drawn.report().effects_dropped(), 1);
}

#[test]
fn past_the_limit_the_opacity_is_carried_to_the_items() {
    let options = RenderOptions::new(1.0).with_effect_budget(0);
    let drawn = draw(&overlapping(faded(0.5)), options);
    assert_eq!(drawn.report().effects_dropped(), 1);
    // Each square is faded on its own.
    near(at(&drawn, 40, 40), [127, 63, 191, 255]);
    near(at(&drawn, 15, 15), [255, 127, 127, 255]);
}

#[test]
fn a_square_clip_needs_no_layer_and_holds_past_the_limit() {
    let mut effects = GroupEffects::default();
    effects.clip = Some(ClipPath::PageRect {
        x: 0.0,
        y: 0.0,
        w: 40.0,
        h: 40.0,
    });
    let page = overlapping(effects);
    for options in [
        RenderOptions::new(1.0),
        RenderOptions::new(1.0).with_effect_budget(0),
    ] {
        let drawn = draw(&page, options);
        near(at(&drawn, 20, 20), [255, 0, 0, 255]);
        near(at(&drawn, 45, 20), [255, 255, 255, 255]);
        near(at(&drawn, 60, 60), [255, 255, 255, 255]);
        assert_eq!(drawn.report().effects_dropped(), 0);
        assert_eq!(drawn.report().effect_budget_used(), 0);
    }
}

#[test]
fn a_cancelled_drawing_with_layers_gives_no_picture() {
    let mut effects = faded(0.5);
    effects.filter.push(FilterFn::Blur(4.0));
    let page = overlapping(effects);
    let token = CancelToken::new();
    token.cancel();
    let result = Renderer::new().render(&page, &RenderOptions::new(1.0).with_cancel_token(token));
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
}

/// A blend mode in a layer mixes with what that layer holds: over nothing the
/// colour stays.
#[test]
fn a_blend_mode_over_nothing_in_a_layer_keeps_its_colour() {
    let mut page = Page::new((100.0, 100.0));
    rect(&mut page, 10.0, 10.0, 40.0, 40.0, BLUE);
    let mut multiply = GroupEffects::default();
    multiply.blend_mode = Some(BlendMode::Multiply);
    for effects in [faded(0.5), multiply] {
        page.layer_for_tests(0..1, Rect::new(0.0, 0.0, 100.0, 100.0), None, effects)
            .unwrap();
    }
    let drawn = draw(&page, RenderOptions::new(1.0));
    near(at(&drawn, 20, 20), [127, 127, 255, 255]);
}

/// Items with effects of their own, in a layer that changes nothing, are drawn
/// as they are without the layer: the layer keeps what is see-through in them.
#[test]
fn items_with_effects_in_a_plain_layer_look_as_without_it() {
    let mut engine = Engine::new();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    settings.page_width = 300.0;
    settings.page_height = 300.0;
    let boxes: String = [
        "box-shadow:8px 8px 12px #000",
        "filter:blur(3px)",
        "transform:rotate(12deg)",
        "clip-path:circle(45%)",
        "mix-blend-mode:multiply",
    ]
    .iter()
    .map(|css| {
        format!(
            "<div style=\"margin:12px 30px;padding:6px;background:rgba(200,120,40,0.6);{css}\">\
             <p style=\"margin:0\">本の字</p></div>"
        )
    })
    .collect();
    let book = BookBuilder::new()
        .chapter_html("chap1.xhtml", format!("<html><body>{boxes}</body></html>"))
        .build()
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let mut page = session.layout(&settings).unwrap().pages.remove(0);
    let plain = draw(&page, RenderOptions::new(1.0));

    let mut isolated = GroupEffects::default();
    isolated.isolate = true;
    let count = page.items().count();
    let outside = Rect::new(0.0, 0.0, 300.0, 300.0);
    page.layer_for_tests(0..count, outside, None, isolated)
        .unwrap();
    let layered = draw(&page, RenderOptions::new(1.0));
    assert_eq!(layered.report().effects_dropped(), 0);
    for y in 0..plain.pixmap().height() {
        for x in 0..plain.pixmap().width() {
            let (a, b) = (at(&layered, x, y), at(&plain, x, y));
            assert!(
                a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3),
                "{x} {y}: {a:?} {b:?}"
            );
        }
    }
}

fn px(value: f32) -> ClipCoord {
    ClipCoord {
        value,
        percent: false,
    }
}

/// Past the limit a clip that is not a rectangle still cuts to the rectangle
/// around it.
#[test]
fn past_the_limit_a_shaped_clip_cuts_to_the_rectangle_around_it() {
    let circle = ClipPath::Circle {
        radius: px(20.0),
        cx: px(50.0),
        cy: px(50.0),
    };
    let diamond = ClipPath::Polygon(vec![
        (px(50.0), px(30.0)),
        (px(70.0), px(50.0)),
        (px(50.0), px(70.0)),
        (px(30.0), px(50.0)),
    ]);
    for clip in [circle, diamond] {
        let mut page = Page::new((100.0, 100.0));
        rect(&mut page, 0.0, 0.0, 100.0, 100.0, BLUE);
        let mut effects = GroupEffects::default();
        effects.clip = Some(clip);
        page.layer_for_tests(0..1, Rect::new(0.0, 0.0, 100.0, 100.0), None, effects)
            .unwrap();
        let drawn = draw(&page, RenderOptions::new(1.0).with_effect_budget(0));
        assert_eq!(drawn.report().effects_dropped(), 1);
        near(at(&drawn, 50, 50), [0, 0, 255, 255]);
        near(at(&drawn, 10, 10), [255, 255, 255, 255]);
        near(at(&drawn, 50, 85), [255, 255, 255, 255]);
    }
}

/// Layers over text and boxes, one inside another, drawn a tile at a time:
/// every tile has the pixels of the whole page.
#[test]
fn tiles_of_nested_layers_have_the_pixels_of_the_whole_page() {
    let mut engine = Engine::new();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    settings.page_width = 240.0;
    settings.page_height = 240.0;
    let body: String = [
        "box-shadow:8px 8px 12px #000",
        "backdrop-filter:blur(5px);margin-top:-30px",
        "transform:rotate(12deg)",
        "filter:drop-shadow(4px 5px 3px red)",
        "border-radius:14px",
    ]
    .iter()
    .map(|css| {
        format!(
            "<div style=\"margin:12px 30px;padding:6px;background:rgba(200,120,40,0.6);{css}\">\
             <p style=\"margin:0\">本の字の行。</p></div>"
        )
    })
    .collect();
    let book = BookBuilder::new()
        .chapter_html("chap1.xhtml", format!("<html><body>{body}</body></html>"))
        .build()
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let mut page = session.layout(&settings).unwrap().pages.remove(0);
    let count = page.items().count();
    let outside = Rect::new(0.0, 0.0, 240.0, 240.0);

    let mut outer = GroupEffects::default();
    outer.filter.push(FilterFn::Blur(3.0));
    outer.filter.push(FilterFn::DropShadow(Shadow {
        dx: -7.0,
        dy: 9.0,
        blur: 6.0,
        spread: 0.0,
        color: RED,
        inset: false,
    }));
    outer.clip = Some(ClipPath::Circle {
        radius: px(130.0),
        cx: px(120.0),
        cy: px(120.0),
    });
    page.layer_for_tests(0..count, outside, None, outer)
        .unwrap();
    let mut inner = faded(0.8);
    inner.filter.push(FilterFn::Blur(1.5));
    page.layer_for_tests(
        1..count - 1,
        outside,
        Some(Transform([1.0, 0.1, 0.0, 1.0, 0.0, -8.0])),
        inner,
    )
    .unwrap();

    for scale in [1.0f32, 1.5] {
        let mut renderer = Renderer::new();
        let whole = renderer.render(&page, &RenderOptions::new(scale)).unwrap();
        assert_eq!(whole.report().effects_dropped(), 0);
        let side = whole.pixmap().width();
        for tile in [37, 91] {
            for x in (0..side).step_by(tile) {
                for y in (0..side).step_by(tile) {
                    let (w, h) = ((side - x).min(tile as u32), (side - y).min(tile as u32));
                    let options = RenderOptions::new(scale).with_window(PixelRect::new(x, y, w, h));
                    let part = renderer.render(&page, &options).unwrap();
                    for py in 0..h {
                        for px in 0..w {
                            assert_eq!(
                                at(&part, px, py),
                                at(&whole, x + px, y + py),
                                "{scale} tile {tile} at {x},{y}: {px},{py}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// A page of `side` x `side` with `layers` layers, each over all of it.
fn deep(side: f32, layers: usize) -> Page {
    let mut page = Page::new((side, side));
    rect(&mut page, 0.0, 0.0, side, side, RED);
    for _ in 0..layers {
        page.layer_for_tests(0..1, Rect::new(0.0, 0.0, side, side), None, faded(0.9))
            .unwrap();
    }
    page
}

#[test]
fn a_layer_of_more_than_16_megapixels_is_not_made() {
    let options = RenderOptions::new(1.0);
    let fits = draw(&deep(4096.0, 1), options.clone());
    assert_eq!(fits.report().effects_dropped(), 0);
    let past = draw(&deep(4097.0, 1), options);
    assert_eq!(past.report().effects_dropped(), 1);
    // The opacity still reaches the item.
    near(at(&past, 2000, 2000), at(&fits, 2000, 2000));
}

#[test]
fn layers_alive_at_once_hold_at_most_32_megapixels() {
    let options = RenderOptions::new(1.0);
    // 3400 x 3400 is under the limit of one layer; three of them are past the
    // limit of the layers that are open together.
    let two = draw(&deep(3400.0, 2), options.clone());
    assert_eq!(two.report().effects_dropped(), 0);
    let three = draw(&deep(3400.0, 3), options);
    assert_eq!(three.report().effects_dropped(), 1);
}

/// The mask gradient of a box laid out from a style sheet.
fn gradient_mask() -> Gradient {
    let mut engine = Engine::builder().system_fonts(false).build();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    let css = "width:100px;height:100px;background:#000;\
               mask-image:linear-gradient(90deg, rgba(200,40,40,0.3), rgba(40,200,200,0.9))";
    let book = BookBuilder::new()
        .chapter_html(
            "chap1.xhtml",
            format!("<html><body><div style=\"{css}\"><p>\u{672c}</p></div></body></html>"),
        )
        .build()
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let page = session.layout(&settings).unwrap().pages.remove(0);
    let mask = page.items().find_map(|item| item.effects().mask.clone());
    mask.expect("a box with a mask")
}

/// The same effect on one rectangle and on a layer that holds only it, over
/// the same box, gives the same pixels.
#[track_caller]
fn as_on_an_item(on_item: impl Fn(&mut DisplayEffects), on_layer: GroupEffects) -> Rendered {
    let frame = Rect::new(10.0, 10.0, 64.0, 48.0);
    let color = Color::rgb(200, 120, 40);
    let mut alone = Page::new((100.0, 100.0));
    let mut placement = RectPlacement::new(frame, color);
    on_item(placement.effects_mut());
    alone.push_rect(placement);
    let mut layered = Page::new((100.0, 100.0));
    layered.push_rect(RectPlacement::new(frame, color));
    layered
        .layer_for_tests(0..1, frame, None, on_layer)
        .unwrap();
    for scale in [1.0f32, 2.5] {
        let item = draw(&alone, RenderOptions::new(scale));
        let layer = draw(&layered, RenderOptions::new(scale));
        let side = (100.0 * scale) as u32;
        for y in 0..side {
            for x in 0..side {
                assert_eq!(at(&layer, x, y), at(&item, x, y), "{scale} {x} {y}");
            }
        }
    }
    draw(&layered, RenderOptions::new(1.0))
}

#[test]
fn a_mask_of_a_layer_hides_as_the_mask_of_an_item() {
    let gradient = gradient_mask();
    // Four columns: white, white at half alpha, red and nothing.
    let columns = [
        [255, 255, 255, 255],
        [128, 128, 128, 128],
        [255, 0, 0, 255],
        [0, 0, 0, 0],
    ];
    let pixels: Vec<u8> = (0..48).flat_map(|i| columns[i % 16 / 4]).collect();
    let image = ImageHandle::from_decoded(DecodedImage::new(16, 3, pixels).unwrap());
    for luminance in [false, true] {
        let mut effects = GroupEffects::default();
        effects.mask = Some(gradient.clone());
        effects.mask_luminance = luminance;
        as_on_an_item(
            |e| {
                e.mask = Some(gradient.clone());
                e.mask_luminance = luminance;
            },
            effects,
        );
        let mut effects = GroupEffects::default();
        effects.mask_image = Some(image.clone());
        effects.mask_luminance = luminance;
        let drawn = as_on_an_item(
            |e| {
                e.mask_image = Some(image.clone());
                e.mask_luminance = luminance;
            },
            effects,
        );
        // Each column of the mask covers 16 of the 64 units. White hides by
        // its alpha once either way; red hides more by its brightness.
        near(at(&drawn, 18, 30), [200, 120, 40, 255]);
        near(at(&drawn, 34, 30), [227, 187, 147, 255]);
        let red = if luminance {
            [239, 215, 191, 255]
        } else {
            [200, 120, 40, 255]
        };
        near(at(&drawn, 50, 30), red);
        near(at(&drawn, 66, 30), [255, 255, 255, 255]);
    }
}

#[test]
fn a_rounded_clip_of_a_layer_has_the_edges_of_an_item() {
    let clip = ClipPath::Inset {
        top: px(2.0),
        right: px(3.0),
        bottom: px(4.0),
        left: px(5.0),
        radius: 15.0,
    };
    let mut effects = GroupEffects::default();
    effects.clip = Some(clip.clone());
    as_on_an_item(|e| e.clip = Some(clip.clone()), effects);
}

#[test]
fn the_edges_of_a_turned_clip_are_smoothed() {
    let inset = |radius| ClipPath::Inset {
        top: px(20.0),
        right: px(20.0),
        bottom: px(20.0),
        left: px(20.0),
        radius,
    };
    let diamond = ClipPath::Polygon(vec![
        (px(50.0), px(20.0)),
        (px(80.0), px(50.0)),
        (px(50.0), px(80.0)),
        (px(20.0), px(50.0)),
    ]);
    let (sin, cos) = 0.3f32.sin_cos();
    let turn = Transform([cos, sin, -sin, cos, 20.0, -10.0]);
    for clip in [inset(0.0), inset(8.0), diamond] {
        let mut page = Page::new((100.0, 100.0));
        rect(&mut page, 0.0, 0.0, 100.0, 100.0, BLUE);
        let mut effects = GroupEffects::default();
        effects.clip = Some(clip);
        page.layer_for_tests(0..1, Rect::new(0.0, 0.0, 100.0, 100.0), Some(turn), effects)
            .unwrap();
        let whole = draw(&page, RenderOptions::new(1.0));
        let partly = (0..100 * 100)
            .filter(|i| {
                let red = at(&whole, i % 100, i / 100)[0];
                red > 0 && red < 255
            })
            .count();
        assert!(partly > 60, "{partly}");
        let window = PixelRect::new(30, 20, 40, 40);
        let part = draw(&page, RenderOptions::new(1.0).with_window(window));
        for y in 0..40 {
            for x in 0..40 {
                assert_eq!(at(&part, x, y), at(&whole, x + 30, y + 20), "{x} {y}");
            }
        }
    }
}

#[test]
fn layers_out_of_a_window_are_counted_as_on_the_page() {
    let mut page = Page::new((200.0, 200.0));
    rect(&mut page, 10.0, 10.0, 40.0, 40.0, RED);
    rect(&mut page, 120.0, 120.0, 40.0, 40.0, BLUE);
    let mut deepest = GroupEffects::default();
    deepest.filter.push(FilterFn::Blur(3.0));
    let frame = Rect::new(0.0, 0.0, 200.0, 200.0);
    page.layer_for_tests(0..1, frame, None, deepest).unwrap();
    for _ in 0..4 {
        page.layer_for_tests(0..1, frame, None, faded(0.9)).unwrap();
    }
    let whole = draw(&page, RenderOptions::new(1.0));
    assert_eq!(whole.report().effects_dropped(), 1);
    let window = PixelRect::new(110, 110, 80, 80);
    let part = draw(&page, RenderOptions::new(1.0).with_window(window));
    assert_eq!(part.report().effects_dropped(), 1);
    assert_eq!(
        part.report().effect_budget_used(),
        whole.report().effect_budget_used()
    );
}

#[test]
fn past_the_limit_an_opacity_filter_still_hides() {
    let mut effects = GroupEffects::default();
    effects.filter.push(FilterFn::Opacity(0.0));
    let drawn = draw(
        &overlapping(effects),
        RenderOptions::new(1.0).with_effect_budget(0),
    );
    assert_eq!(drawn.report().effects_dropped(), 1);
    near(at(&drawn, 40, 40), [255, 255, 255, 255]);
    near(at(&drawn, 15, 15), [255, 255, 255, 255]);
}
