//! 画像の `max-width` と `max-height` のテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 1 ページ目の画像の大きさ。版面は 200×200px、画像は 40×20px。
fn sizes(css: &str, body: &str) -> Vec<(f32, f32)> {
    let mut book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("p {{ margin: 0; text-indent: 0 }} {css}"),
        ..Default::default()
    };
    let mut png = Vec::new();
    image::RgbImage::new(40, 20)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    book.images.insert("OEBPS/a.png".to_string(), png.into());
    let settings = LayoutSettings {
        page_width: 300.0,
        page_height: 300.0,
        margin: Some(50.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let page = Engine::new()
        .session(book.into_book())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some((i.rect.width.round(), i.rect.height.round())),
            _ => None,
        })
        .collect()
}

#[test]
fn an_image_is_cut_at_its_maximum_size() {
    let block = "<p><img src=\"a.png\"/></p>";
    let in_text = "<p>あ<img src=\"a.png\"/></p>";
    for body in [block, in_text] {
        for (css, expected) in [
            ("img { max-width: 10px }", (10.0, 5.0)),
            ("img { max-height: 10px }", (20.0, 10.0)),
            ("img { width: 100px; max-width: 30px }", (30.0, 15.0)),
            ("img { height: 100px; max-height: 30px }", (60.0, 30.0)),
            ("img { width: 30px; max-height: 5px }", (30.0, 5.0)),
            (
                "img { width: 30px; height: 30px; max-width: 10px }",
                (10.0, 30.0),
            ),
            ("img { max-width: 500px }", (40.0, 20.0)),
        ] {
            assert_eq!(sizes(css, body), [expected], "{css} {body}");
        }
        // HTML の属性の大きさは、比を保って縮める。
        let body = body.replace("<img ", "<img width=\"40\" height=\"20\" ");
        assert_eq!(
            sizes("img { max-width: 10px }", &body),
            [(10.0, 5.0)],
            "{body}"
        );
    }
}

#[test]
fn a_maximum_width_percentage_is_taken_from_the_containing_box() {
    let body = "<div class=\"o\"><p><img src=\"a.png\"/></p></div>";
    let css = ".o { margin: 0 80px } img { max-width: 50% }";
    assert_eq!(sizes(css, body), [(20.0, 10.0)]);
}
