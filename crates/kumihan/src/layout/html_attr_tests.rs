//! HTML の見た目の属性（`align`・`bgcolor`・`<font color face>`・`<center>`・`img` の寸法）。

use crate::book::ChapterPart;
use crate::book::Inner;
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

const RED: [u8; 4] = [255, 0, 0, 255];

fn page(body: &str, css: &str, vertical: bool) -> Page {
    page_with(body, css, vertical, |_| {})
}

fn page_with(body: &str, css: &str, vertical: bool, set: impl Fn(&mut LayoutSettings)) -> Page {
    let mut book = Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html>{body}</html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(10, 10)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    book.insert_image("a.png", png.into_inner());
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let mut settings = LayoutSettings {
        font_family: family,
        ..LayoutSettings::default()
    };
    set(&mut settings);
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 最初の字の (色, 行の向きの位置)。
fn first_glyph(body: &str, css: &str, vertical: bool) -> ([u8; 4], f32) {
    page(body, css, vertical)
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) => Some((g.color.to_array(), if vertical { g.y } else { g.x })),
            _ => None,
        })
        .expect("字がある")
}

#[test]
fn the_align_attribute_and_the_center_element_align_the_text() {
    for vertical in [false, true] {
        let at = |body: &str, css: &str| first_glyph(body, css, vertical).1;
        let start = at("<body><p>あ</p></body>", "");
        let middle = at("<body><p>あ</p></body>", "p { text-align: center }");
        let end = at("<body><p>あ</p></body>", "p { text-align: right }");
        assert!(start < middle && middle < end);
        for tag in ["p", "div", "h2"] {
            let body = format!("<body><{tag} align=\"center\">あ</{tag}></body>");
            let written = format!("<body><{tag}>あ</{tag}></body>");
            let css = format!("{tag} {{ text-align: center }}");
            assert_eq!(at(&body, ""), at(&written, &css), "{body}");
        }
        assert_eq!(at("<body><p align=\"RIGHT\">あ</p></body>", ""), end);
        assert_eq!(at("<body><center><p>あ</p></center></body>", ""), middle);
        // 本の CSS の指定が勝つ。
        assert_eq!(
            at(
                "<body><p align=\"right\">あ</p></body>",
                "p { text-align: left }"
            ),
            start
        );
    }
}

#[test]
fn the_colour_attributes_of_old_books_are_read() {
    for vertical in [false, true] {
        for body in [
            "<body><p><font color=\"red\">あ</font></p></body>",
            "<body><p><font color=\"ff0000\">あ</font></p></body>",
            "<body text=\"#ff0000\"><p>あ</p></body>",
        ] {
            assert_eq!(first_glyph(body, "", vertical).0, RED, "{body}");
        }
        let body = "<body><p><font color=\"red\">あ</font></p></body>";
        assert_eq!(
            first_glyph(body, "font { color: black }", vertical).0,
            [0, 0, 0, 255]
        );
        assert_eq!(
            page("<body bgcolor=\"#ff0000\"><p>あ</p></body>", "", vertical)
                .background
                .map(|c| c.to_array()),
            Some(RED)
        );
    }
}

#[test]
fn the_size_attributes_of_an_image_are_read() {
    for vertical in [false, true] {
        let width = |body: &str, css: &str| {
            page(body, css, vertical)
                .items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Image(image) => Some((image.rect.width, image.rect.height)),
                    _ => None,
                })
                .expect("絵がある")
        };
        let written = width(
            "<body><p><img src=\"a.png\"/></p></body>",
            "img { width: 40px }",
        );
        assert_eq!(
            width("<body><p><img src=\"a.png\" width=\"40\"/></p></body>", ""),
            written
        );
        assert_eq!(
            width(
                "<body><p><img src=\"a.png\" width=\"400\"/></p></body>",
                "img { width: 40px }"
            ),
            written
        );
    }
}

/// 400 × 600 のページに組んだ、100 × 50 の絵の (幅, 高さ)。
fn wide_picture(attributes: &str, css: &str, vertical: bool) -> (f32, f32) {
    let mut book = Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body><p><img src=\"w.png\" {attributes}/></p></body></html>")
                .into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(100, 50)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    book.insert_image("w.png", png.into_inner());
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
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            DisplayItem::Image(image) => Some((image.rect.width, image.rect.height)),
            _ => None,
        })
        .expect("絵がある")
}

#[test]
fn the_size_attributes_of_an_image_keep_its_ratio() {
    for vertical in [false, true] {
        for (attributes, css) in [
            // ページより大きい属性。
            ("width=\"1600\" height=\"800\"", ""),
            // CSS が片方だけを上書きする。
            ("width=\"1600\" height=\"800\"", "img { width: 100% }"),
            ("width=\"1600\" height=\"800\"", "img { height: 40px }"),
            ("width=\"40\" height=\"20\"", "img { width: 100% }"),
            (
                "width=\"1600\" height=\"800\"",
                "img { max-width: 100%; height: auto }",
            ),
            ("width=\"1600\" height=\"800\"", "img { max-width: 100% }"),
            // 論理の寸法も、片方を決めれば、もう片方の属性は使わない。
            ("width=\"1600\" height=\"800\"", "img { inline-size: 50% }"),
            ("width=\"1600\" height=\"800\"", "img { block-size: 40px }"),
            // 割合の `height` 属性は読まず、比から出す。
            ("width=\"100\" height=\"50%\"", ""),
            // 属性が片方だけ。
            ("width=\"1600\"", ""),
            ("height=\"800\"", ""),
        ] {
            let (w, h) = wide_picture(attributes, css, vertical);
            assert!(
                (w / h - 2.0).abs() < 0.01,
                "{vertical} {attributes} {css} {w} {h}"
            );
            assert!(w <= 400.5 && h <= 600.5, "{attributes} {css} {w} {h}");
        }
        // CSS が両方を決めたら、属性がないのと同じ。
        for css in [
            "img { width: 100%; height: 100% }",
            "img { inline-size: 100%; block-size: 100% }",
        ] {
            assert_eq!(
                wide_picture("width=\"1600\" height=\"800\"", css, vertical),
                wide_picture("", css, vertical),
                "{vertical} {css}"
            );
        }
        // 収まる大きさの属性は、書いたとおり。
        assert_eq!(
            wide_picture("width=\"40\" height=\"40\"", "", vertical),
            (40.0, 40.0)
        );
    }
}

#[test]
fn an_attribute_loses_to_the_book_and_beats_a_normal_user_declaration() {
    for vertical in [false, true] {
        let body = "<body><p align=\"center\">あ</p></body>";
        let along = |page: Page| {
            page.items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) => Some(if vertical { g.y } else { g.x }),
                    _ => None,
                })
                .expect("字がある")
        };
        let left = along(page(
            "<body><p>あ</p></body>",
            "p { text-align: left }",
            vertical,
        ));
        let center = along(page(
            "<body><p>あ</p></body>",
            "p { text-align: center }",
            vertical,
        ));
        assert_eq!(along(page(body, "p { text-align: left }", vertical)), left);
        let style = "<body><p align=\"center\" style=\"text-align: left\">あ</p></body>";
        assert_eq!(along(page(style, "", vertical)), left);
        // 書き手の宣言を取り消すと、属性も取り消される。
        assert_eq!(
            along(page(body, "p { text-align: revert }", vertical)),
            left
        );
        let user = |css: &str| {
            let css: std::sync::Arc<str> = css.into();
            along(page_with(body, "", vertical, |settings| {
                settings.user_css = Some(css.clone());
            }))
        };
        assert_eq!(user("p { text-align: left }"), center);
        assert_eq!(user("p { text-align: left !important }"), left);
    }
}

#[test]
fn the_background_attribute_is_kept_in_the_dark_colour_scheme() {
    let page = page_with(
        "<body bgcolor=\"#ff0000\" text=\"#ff0000\"><p>あ</p></body>",
        "",
        false,
        |s| {
            s.color_scheme = crate::ColorScheme::Dark;
        },
    );
    assert_eq!(page.background.map(|c| c.to_array()), Some(RED));
    let text = page.items.iter().find_map(|item| match item {
        DisplayItem::Glyph(g) => Some(g.color.to_array()),
        _ => None,
    });
    assert_eq!(text, Some(RED));
}
