//! 画像の寄せ、一覧の印の後の空き、既定の字下げを付ける箱。

use crate::book::{Book, Chapter};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

fn page(body: &str, css: &str, vertical: bool) -> Page {
    let mut book = Book {
        vertical,
        chapters: vec![Chapter {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    };
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(100, 100)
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
        page_width: 400.0,
        page_height: 600.0,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 字を順に並べた、行の向きの位置。
fn positions(body: &str, css: &str, vertical: bool) -> Vec<(char, f32, f32)> {
    page(body, css, vertical)
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some((
                g.ch,
                if vertical { g.y } else { g.x },
                if vertical { g.cell_h } else { g.cell_w },
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn a_gap_follows_the_marker_of_a_horizontal_list() {
    for (body, css) in [
        ("<ol><li>あ</li></ol>", ""),
        ("<ul><li>あ</li></ul>", "ul { list-style-type: disc }"),
    ] {
        let mut shown = positions(body, css, false);
        shown.retain(|(ch, ..)| *ch != ' ');
        let [.., marker, text] = shown.as_slice() else {
            panic!("{shown:?}");
        };
        assert!(text.1 - (marker.1 + marker.2) > 3.0, "{shown:?}");
    }
    // 縦組みは今の見え方のまま。
    let shown = positions("<ul><li>あ</li></ul>", "ul { list-style-type: disc }", true);
    let [marker, text] = shown.as_slice() else {
        panic!("{shown:?}");
    };
    assert!((text.1 - (marker.1 + marker.2)).abs() < 1.0, "{shown:?}");
}
