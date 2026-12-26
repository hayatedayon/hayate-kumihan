//! 透明の字にも、字の形の影が落ちる。

use hayate_kumihan::display::Page;
use hayate_kumihan::{Book, Engine, LayoutSettings, WritingMode};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

const SERIF: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestSerif.ttf");

fn page(css: &str) -> Page {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .expect("test font")
        .families
        .remove(0);
    let html = format!("<html><head><style>{css}</style></head><body><p>永</p></body></html>");
    let book = Book::from_html(&html, "t").expect("book");
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    settings.font_size = 40.0;
    settings.page_width = 400.0;
    settings.page_height = 300.0;
    settings.margin = Some(20.0);
    settings.writing_mode = Some(WritingMode::Horizontal);
    let mut pages = engine
        .session(book)
        .expect("session")
        .layout(&settings)
        .expect("layout")
        .pages;
    pages.swap_remove(0)
}

/// How many pixels are mostly of this channel.
fn pixels_of(css: &str, channel: usize) -> usize {
    let drawn = Renderer::new()
        .render(&page(css), &RenderOptions::new(1.0))
        .expect("render");
    drawn
        .rgba_premultiplied()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[channel] > 100 && (0..3).all(|c| c == channel || p[c] < 80))
        .count()
}

const RED: usize = 0;
const BLUE: usize = 2;

#[test]
fn clear_text_casts_the_shadow_of_its_shape() {
    let css = "p { color: transparent; text-shadow: 60px 60px 0 blue }";
    let solid = "p { color: white; text-shadow: 60px 60px 0 blue }";
    assert_eq!(pixels_of(css, BLUE), pixels_of(solid, BLUE));
    assert!(pixels_of(css, BLUE) > 50);
}

#[test]
fn a_half_clear_colour_casts_the_whole_shadow() {
    let css = "p { color: rgba(255,0,0,0.3); text-shadow: 60px 60px 0 blue }";
    let solid = "p { color: white; text-shadow: 60px 60px 0 blue }";
    assert_eq!(pixels_of(css, BLUE), pixels_of(solid, BLUE));
}

#[test]
fn hidden_by_opacity_casts_no_shadow() {
    let css = "p { opacity: 0; text-shadow: 60px 60px 0 blue }";
    assert_eq!(pixels_of(css, BLUE), 0);
}

#[test]
fn the_text_itself_stays_clear() {
    let css = "p { color: transparent; text-shadow: 60px 60px 0 blue }";
    assert_eq!(pixels_of(css, RED), 0);
}
