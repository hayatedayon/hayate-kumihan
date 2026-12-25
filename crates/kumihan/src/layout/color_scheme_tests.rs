//! 配色の設定（`LayoutSettings::color_scheme`）。`@media (prefers-color-scheme)` の評価に使う。

use crate::book::{Book, Chapter};
use crate::display::{DisplayItem, Page};
use crate::{cache, ColorScheme, Engine, LayoutSettings};

const BOOK_CSS: &str = "body { background-color: #fff } p { color: #111111 } \
    @media (prefers-color-scheme: dark) { body { background-color: #000 } p { color: #eeeeee } } \
    @media (prefers-color-scheme: light) { p.l { color: #0000ff } }";

fn first_page(body: &str, settings: impl FnOnce(&mut LayoutSettings)) -> Page {
    let book = Book {
        chapters: vec![Chapter {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            ..Default::default()
        }],
        css: BOOK_CSS.to_string(),
        ..Default::default()
    };
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let mut s = LayoutSettings {
        font_family: family,
        ..LayoutSettings::default()
    };
    settings(&mut s);
    let mut session = engine.session(book).unwrap();
    session.layout_chapter(0, &s).unwrap().pages.remove(0)
}

fn colors(page: &Page) -> Vec<[u8; 4]> {
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.color.to_array()),
            _ => None,
        })
        .collect()
}

fn background(page: &Page) -> Option<[u8; 4]> {
    page.background.map(|c| c.to_array())
}

#[test]
fn light_is_the_default_and_reads_the_light_rules() {
    let page = first_page("<p>あ</p><p class=\"l\">い</p>", |_| {});
    assert_eq!(colors(&page), [[17, 17, 17, 255], [0, 0, 255, 255]]);
    assert_eq!(background(&page), Some([255, 255, 255, 255]));
}

#[test]
fn dark_reads_the_dark_rules_of_the_book() {
    let page = first_page("<p>あ</p><p class=\"l\">い</p>", |s| {
        s.color_scheme = ColorScheme::Dark;
    });
    assert_eq!(colors(&page), [[238, 238, 238, 255]; 2]);
    assert_eq!(background(&page), Some([0, 0, 0, 255]));
}

#[test]
fn dark_reads_the_dark_rules_of_the_reader_sheet() {
    let page = first_page("<p>あ</p>", |s| {
        s.color_scheme = ColorScheme::Dark;
        s.user_css =
            Some("@media (prefers-color-scheme: dark) { p { color: #00ff00 !important } }".into());
    });
    assert_eq!(colors(&page), [[0, 255, 0, 255]]);
}

#[test]
fn the_colours_of_the_settings_win_over_the_dark_rules() {
    let page = first_page("<p>あ</p>", |s| {
        s.color_scheme = ColorScheme::Dark;
        s.text_color = Some(crate::Color::rgb(1, 2, 3));
        s.override_css_color = true;
        s.background_color = Some(crate::Color::rgb(4, 5, 6));
    });
    assert_eq!(colors(&page), [[1, 2, 3, 255]]);
    assert_eq!(background(&page), Some([4, 5, 6, 255]));
}

#[test]
fn the_cache_key_separates_the_schemes_and_keeps_the_key_of_light() {
    let light = LayoutSettings::default();
    let dark = LayoutSettings {
        color_scheme: ColorScheme::Dark,
        ..LayoutSettings::default()
    };
    assert_ne!(
        cache::settings_cache_key(&light),
        cache::settings_cache_key(&dark)
    );
}
