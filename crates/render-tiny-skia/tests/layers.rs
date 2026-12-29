//! A layer is drawn by itself and put on the page with its effects.

use hayate_kumihan::{CancelToken, ClipPath};
use hayate_kumihan::{Color, ErrorKind, FilterFn, GroupEffects, Page, Rect, RectPlacement};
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
    let mut page = Page::new(100.0, 100.0);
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
