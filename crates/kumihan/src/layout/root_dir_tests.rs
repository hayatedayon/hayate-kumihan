//! 根の要素（`html`）の `dir`。

use crate::book::{Chapter, Inner};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

#[test]
fn the_dir_of_the_root_element_sets_the_direction() {
    // 本文の行も右に寄る。
    let text = |dir: &str| {
        let book = Inner {
            chapters: vec![Chapter {
                href: "c.xhtml".into(),
                xhtml: format!("<html{dir}><body><p>x</p></body></html>"),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
            .unwrap()
            .families[0]
            .clone();
        let settings = LayoutSettings {
            font_family: family,
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).unwrap();
        session
            .layout_chapter(0, &settings)
            .unwrap()
            .pages
            .remove(0)
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.x),
                _ => None,
            })
            .expect("字がある")
    };
    assert!(text(" dir=\"rtl\"") > text("") + 100.0);
}
