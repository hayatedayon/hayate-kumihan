//! 根の要素（`html`）の `dir`。

use crate::book::{ChapterPart, Inner};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

#[test]
fn the_dir_of_the_root_element_sets_the_direction() {
    // 本文の行も右に寄る。
    let text = |dir: &str| {
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html{dir}><body><p>x</p></body></html>").into(),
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

#[test]
fn a_vertical_book_reads_top_to_bottom_whatever_the_root_dir_is() {
    let items = |dir: &str| {
        let mut book = Inner {
            vertical: true,
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!(
                    "<html{dir}><body><p>x<img src='a.png'/></p><img src='a.png'/><p>yz</p></body></html>"
                ).into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(8, 8)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        book.insert_image("a.png", png.into_inner());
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
            .map(|item| match item {
                DisplayItem::Glyph(g) => (g.ch, g.x, g.y),
                DisplayItem::Image(i) => ('*', i.rect.x, i.rect.y),
                DisplayItem::Rect(r) => ('-', r.rect.x, r.rect.y),
            })
            .collect::<Vec<_>>()
    };
    let without = items("");
    assert!(without.iter().any(|item| item.0 == '*'));
    assert_eq!(items(" dir=\"rtl\""), without);
}
