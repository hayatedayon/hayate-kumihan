//! The line of `-webkit-text-stroke` as the reference renderer draws it.

use hayate_kumihan::{Book, Engine, LayoutSettings, Page, WritingMode};
use hayate_kumihan_render_tiny_skia::{PixelRect, RenderOptions, Rendered, Renderer};

const SERIF: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestSerif.ttf");
const STROKE: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestStroke.ttf");
const BITMAP: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestBitmap.ttf");

fn page(font: &[u8], css: &str, body: &str, mode: WritingMode) -> Page {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(font)
        .expect("test font")
        .families
        .remove(0);
    let html = format!("<html><head><style>{css}</style></head><body>{body}</body></html>");
    let book = Book::from_html(&html, "t").expect("book");
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    settings.font_size = 40.0;
    settings.page_width = 400.0;
    settings.page_height = 300.0;
    settings.margin = Some(20.0);
    settings.writing_mode = Some(mode);
    let mut pages = engine
        .session(book)
        .expect("session")
        .layout(&settings)
        .expect("layout")
        .pages;
    pages.swap_remove(0)
}

fn draw(css: &str, body: &str) -> Rendered {
    let page = page(SERIF, css, body, WritingMode::Horizontal);
    render(&page, 1.0)
}

fn render(page: &Page, scale: f32) -> Rendered {
    Renderer::new()
        .render(page, &RenderOptions::new(scale))
        .expect("render")
}

/// How many pixels are nearly this colour.
fn pixels_of(drawn: &Rendered, [r, g, b]: [u8; 3]) -> usize {
    let near = |a: u8, b: u8| a.abs_diff(b) < 40;
    drawn
        .rgba_premultiplied()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| near(p[0], r) && near(p[1], g) && near(p[2], b))
        .count()
}

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const BLACK: [u8; 3] = [0, 0, 0];

#[test]
fn a_line_is_drawn_around_a_clear_fill() {
    let drawn = draw(
        "p { color: transparent; -webkit-text-stroke: 2px red }",
        "<p>永あ</p>",
    );
    assert!(pixels_of(&drawn, RED) > 50);
    assert_eq!(pixels_of(&drawn, BLACK), 0);
    assert!(drawn.report().is_clean());
}

#[test]
fn the_order_decides_which_is_on_top() {
    let css = |order: &str| {
        format!("p {{ color: blue; -webkit-text-stroke: 8px red; paint-order: {order} }}")
    };
    let above = draw(&css("normal"), "<p>永</p>");
    let below = draw(&css("stroke"), "<p>永</p>");
    assert!(pixels_of(&below, BLUE) > pixels_of(&above, BLUE) * 2);
    assert!(pixels_of(&above, RED) > pixels_of(&below, RED));
}

/// A thick line under the fill, on characters that touch: no line may cover the
/// fill of the glyph before it.
#[test]
fn the_line_of_a_glyph_does_not_cover_its_neighbour() {
    let css =
        "p { color: blue; -webkit-text-stroke: 16px red; paint-order: stroke; letter-spacing: -6px }";
    let together = draw(css, "<p>永永</p>");
    // Two runs that cannot be joined: the background is an item between the glyphs.
    let apart = draw(
        css,
        r#"<p>永<span style="background: rgba(0,0,0,0.01)">永</span></p>"#,
    );
    assert!(pixels_of(&together, BLUE) > pixels_of(&apart, BLUE));
}

#[test]
fn a_scaled_page_draws_a_scaled_line() {
    let page = page(
        SERIF,
        "p { color: transparent; -webkit-text-stroke: 4px red }",
        "<p>永</p>",
        WritingMode::Horizontal,
    );
    let (one, two) = (render(&page, 1.0), render(&page, 2.0));
    let (one, two) = (pixels_of(&one, RED) as f32, pixels_of(&two, RED) as f32);
    assert!((3.0..6.0).contains(&(two / one)), "{one} {two}");
}

#[test]
fn a_line_is_drawn_in_vertical_text_and_on_turned_letters() {
    let page = page(
        SERIF,
        "p { color: transparent; -webkit-text-stroke: 2px red }",
        "<p>永AV</p>",
        WritingMode::Vertical,
    );
    let drawn = render(&page, 1.0);
    assert!(pixels_of(&drawn, RED) > 50);
    assert!(drawn.report().is_clean());
}

#[test]
fn a_shadow_and_a_line_are_both_drawn() {
    let drawn = draw(
        "p { -webkit-text-stroke: 2px red; text-shadow: 30px 30px 0 blue }",
        "<p>永</p>",
    );
    assert!(pixels_of(&drawn, RED) > 20);
    assert!(pixels_of(&drawn, BLUE) > 20);
}

/// A shadow draws the glyph on a layer of its own, which has to be wide enough
/// for the thickest line at a high scale.
#[test]
fn a_thick_line_is_not_cut_at_the_edge_of_a_layer() {
    let red = |shadow: &str| {
        let page = page(
            SERIF,
            &format!("p {{ color: blue; -webkit-text-stroke: 40px red; {shadow} }}"),
            "<p>永</p>",
            WritingMode::Horizontal,
        );
        pixels_of(&render(&page, 8.0), RED) as f32
    };
    let (plain, layered) = (red(""), red("text-shadow: 0 0 0 transparent"));
    assert!(plain > 1000.0);
    assert!((layered / plain - 1.0).abs() < 0.01, "{plain} {layered}");
}

/// A bitmap glyph has no outline to draw a line along: it is painted in the
/// colour of the line when its fill is clear, and is reported.
#[test]
fn a_glyph_without_an_outline_does_not_vanish() {
    let page = page(
        BITMAP,
        "p { color: transparent; -webkit-text-stroke: 2px red }",
        "<p>\u{1F600}</p>",
        WritingMode::Horizontal,
    );
    let drawn = render(&page, 1.0);
    assert_eq!(drawn.report().strokes_dropped(), 1);
}

#[test]
fn a_line_over_a_limit_is_dropped_and_the_fill_is_still_drawn() {
    // 線の手間が上限を超え、塗りの手間は超えない、縦の辺の多い字。
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(STROKE)
        .expect("test font")
        .families
        .remove(0);
    let html = "<p style=\"color: black; -webkit-text-stroke: 512px red\">\u{2605}</p>";
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    settings.font_size = 2048.0;
    settings.page_width = 4096.0;
    settings.page_height = 4096.0;
    let page = engine
        .session(Book::from_html(html, "t").expect("book"))
        .expect("session")
        .layout(&settings)
        .expect("layout")
        .pages
        .swap_remove(0);
    let drawn = render(&page, 1.0);
    assert_eq!(drawn.report().strokes_dropped(), 1);
    assert_eq!(drawn.report().glyphs_not_drawn(), 0);
    assert!(pixels_of(&drawn, BLACK) > 500);
    assert_eq!(pixels_of(&drawn, RED), 0);
}

#[test]
fn a_clear_fill_shows_in_the_line_colour_when_the_line_is_too_thin_to_draw() {
    let drawn = draw(
        "p { color: transparent; -webkit-text-stroke: 0.05px red }",
        "<p>永あ</p>",
    );
    assert!(pixels_of(&drawn, RED) > 50);
    assert_eq!(drawn.report().strokes_dropped(), 0);
}

#[test]
fn a_glyph_outside_the_window_is_counted_once_with_or_without_a_line() {
    let skipped = |css: &str| {
        let page = page(SERIF, css, "<p>永あ</p>", WritingMode::Horizontal);
        let options = RenderOptions::new(1.0).with_window(PixelRect::new(390, 290, 10, 10));
        Renderer::new()
            .render(&page, &options)
            .expect("render")
            .report()
            .items_skipped()
    };
    assert_eq!(skipped("p { -webkit-text-stroke: 1px red }"), skipped(""));
}
