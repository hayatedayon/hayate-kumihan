//! 一覧の印の番号（`ol`・`li` の属性、`list-style-type`、`list-item` の counter）。

use crate::book::ChapterPart;
use crate::book::Inner;
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 章を横と縦で組み、印の字（注記の字形）を並べた文字列が同じであることを確かめて返す。
fn markers(body: &str, css: &str) -> String {
    let [horizontal, vertical] = [false, true].map(|vertical| {
        let book = Inner {
            vertical,
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css: css.to_string(),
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
        let pages = session.layout_chapter(0, &settings).unwrap().pages;
        pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.annotation() => Some(g.ch),
                _ => None,
            })
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    });
    assert_eq!(horizontal, vertical, "横と縦で印が違う");
    horizontal
}

#[test]
fn each_ordered_list_counts_from_one() {
    let body = "<ol><li>a</li><li>b</li></ol><ol><li>c</li></ol>";
    assert_eq!(markers(body, ""), "1.2.1.");
}

#[test]
fn a_list_goes_on_after_a_nested_list() {
    let body = "<ol><li>a</li><li>b<ol><li>c</li><li>d</li></ol></li><li>e</li></ol>";
    assert_eq!(markers(body, ""), "1.2.1.2.3.");
    // 中身が入れ子だけの項目も 1 つに数える。
    let body = "<ol><li><ol><li>c</li></ol></li><li>e</li></ol>";
    assert_eq!(markers(body, ""), "1.2.");
    let body = "<ol><li>a<ul><li>b</li></ul></li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "1.・2.");
}

#[test]
fn start_reversed_and_value_set_the_numbers() {
    let body = "<ol start=\"5\"><li>a</li><li>b</li></ol>";
    assert_eq!(markers(body, ""), "5.6.");
    let body = "<ol reversed><li>a</li><li>b</li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "3.2.1.");
    let body = "<ol reversed start=\"10\"><li>a</li><li>b</li></ol>";
    assert_eq!(markers(body, ""), "10.9.");
    let body = "<ol><li>a</li><li value=\"10\">b</li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "1.10.11.");
    // 読めない値は無いものとする。
    let body = "<ol start=\"x\"><li value=\"\">a</li></ol>";
    assert_eq!(markers(body, ""), "1.");
}

#[test]
fn an_empty_item_takes_a_number_and_a_hidden_one_does_not() {
    let body = "<ol><li>a</li><li></li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "1.3.");
    let body = "<ol><li>a</li><li class=\"h\">b</li><li>c</li></ol>";
    assert_eq!(markers(body, ".h { display: none }"), "1.2.");
}

#[test]
fn the_type_attribute_chooses_the_numbering() {
    for (kind, expected) in [
        ("1", "1.2."),
        ("a", "a.b."),
        ("A", "A.B."),
        ("i", "i.ii."),
        ("I", "I.II."),
    ] {
        let body = format!("<ol type=\"{kind}\"><li>x</li><li>y</li></ol>");
        assert_eq!(markers(&body, ""), expected, "type={kind}");
    }
    let body = "<ol type=\"a\"><li>x</li><li type=\"I\">y</li><li>z</li></ol>";
    assert_eq!(markers(body, ""), "a.II.c.");
    let body = "<ul type=\"square\"><li>x</li></ul>";
    assert_eq!(markers(body, ""), "■");
}

#[test]
fn the_list_style_type_of_the_book_wins_over_the_type_attribute() {
    let body = "<ol type=\"a\"><li>x</li><li>y</li></ol>";
    assert_eq!(
        markers(body, "ol { list-style-type: upper-roman }"),
        "I.II."
    );
    assert_eq!(markers(body, "li { list-style-type: decimal }"), "1.2.");
}

#[test]
fn the_list_item_counter_follows_the_stylesheet() {
    let body = "<ol><li>a</li><li>b</li></ol>";
    assert_eq!(markers(body, "ol { counter-reset: list-item 4 }"), "5.6.");
    assert_eq!(
        markers(body, "li { counter-increment: list-item 2 }"),
        "2.4."
    );
    assert_eq!(
        markers(body, "li + li { counter-set: list-item 9 }"),
        "1.9."
    );
    let body = "<ol><li>a<ol><li>b</li></ol></li></ol>";
    let css = "li { list-style: none } li::before { content: counters(list-item, '-') ')' }";
    // `::before` の字は本文の字ではなく、注記の字形になる。
    assert_eq!(markers(body, css), "1)1-1)");
}

#[test]
fn an_empty_item_with_a_value_sets_the_number() {
    let body = "<ol><li>a</li><li value=\"7\"></li><li></li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "1.9.");
}

#[test]
fn lists_inside_lists_and_items_inside_wrappers_are_counted() {
    let body = "<ol><li>a<ul><li>b<ol><li>c</li></ol></li></ul></li><li>d</li></ol>";
    assert_eq!(markers(body, ""), "1.・1.2.");
    let body = "<ol><div><li>a</li></div><li>b</li></ol>";
    assert_eq!(markers(body, ""), "1.2.");
    // 項目の中に段落が 2 つあっても、番号は 1 つしか進まない（段落だけの項目の印は出ない）。
    let body = "<ol><li><p>a</p><p>b</p></li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "2.");
}

#[test]
fn reversed_lists_follow_value_and_counter_reset() {
    let body = "<ol reversed><li>a</li><li value=\"10\">b</li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "3.10.9.");
    let body = "<ol reversed><li>a</li><li>b</li></ol>";
    assert_eq!(markers(body, "ol { counter-reset: list-item 10 }"), "9.8.");
}

#[test]
fn numbers_at_the_ends_of_the_ranges_are_written_in_digits_or_cycled() {
    let body = "<ol start=\"99999999999\"><li>a</li><li>b</li></ol>";
    assert_eq!(markers(body, ""), "2147483647.2147483648.");
    let body = "<ol start=\"-1\" type=\"i\"><li>a</li><li>b</li><li>c</li></ol>";
    assert_eq!(markers(body, ""), "-1.0.i.");
    let body = "<ol start=\"-1\"><li>a</li><li>b</li><li>c</li></ol>";
    assert_eq!(
        markers(body, "li { list-style-type: hiragana }"),
        "を、ん、あ、"
    );
}

/// 絵の表示項目の数。
fn pictures(body: &str, css: &str, vertical: bool, size: (u32, u32)) -> Vec<(f32, f32)> {
    let mut book = Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(size.0, size.1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    book.insert_image("m.png", png.into_inner());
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
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Image(image) => Some((image.rect.width, image.rect.height)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_marker_picture_is_inherited_and_can_be_cancelled_inside() {
    let body = "<ul class=\"m\"><li>a</li><li>b<ul class=\"n\"><li>c</li></ul></li></ul>";
    let image = ".m { list-style-image: url(m.png) }";
    for vertical in [false, true] {
        assert_eq!(pictures(body, image, vertical, (10, 10)).len(), 3, "継ぐ");
        for cancel in [
            ".n { list-style-image: none }",
            ".n { list-style-image: initial }",
            ".n { list-style: none }",
            ".n li { list-style: none }",
            ".n { list-style: square }",
        ] {
            let css = format!("{image} {cancel}");
            assert_eq!(
                pictures(body, &css, vertical, (10, 10)).len(),
                2,
                "{cancel}"
            );
        }
        for keep in [
            ".n { list-style-image: inherit }",
            ".n { list-style-image: unset }",
        ] {
            let css = format!("{image} {keep}");
            assert_eq!(pictures(body, &css, vertical, (10, 10)).len(), 3, "{keep}");
        }
        let shorthand = ".m { list-style: url(m.png) inside }";
        assert_eq!(
            pictures(body, shorthand, vertical, (10, 10)).len(),
            3,
            "一括指定"
        );
    }
}

#[test]
fn a_marker_picture_keeps_its_ratio() {
    let em = LayoutSettings::default().font_size;
    let body = "<ul><li>a</li></ul>";
    let css = "li { list-style-image: url(m.png) }";
    for vertical in [false, true] {
        for (width, height) in [(10, 10), (20, 10), (10, 20), (100, 10)] {
            let [(w, h)] = pictures(body, css, vertical, (width, height))[..] else {
                panic!("印の絵が 1 つある");
            };
            let ratio = width as f32 / height as f32;
            assert!((w / h - ratio).abs() < 0.01, "{vertical} {ratio} {w} {h}");
            assert!(h <= em && w <= 2.0 * em + 0.01, "{vertical} {w} {h}");
        }
    }
}

#[test]
fn an_unreadable_marker_picture_falls_back_to_the_marker_of_the_type() {
    let image = "li { list-style-image: url(none.png) }";
    let ordered = "<ol><li>a</li><li>b</li></ol>";
    assert_eq!(markers(ordered, image), "1.2.");
    let plain = "<ul><li>a</li></ul>";
    for kind in ["", "square", "lower-alpha", "none"] {
        let css = if kind.is_empty() {
            String::new()
        } else {
            format!("li {{ list-style-type: {kind} }}")
        };
        assert_eq!(
            markers(plain, &format!("{css} {image}")),
            markers(plain, &css),
            "{kind}"
        );
    }
}

#[test]
fn justification_does_not_widen_the_space_after_a_marker() {
    // 印の後ろの端と本文の 1 字目の間。
    let gap = |align: &str, vertical: bool| {
        let book = Inner {
            vertical,
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!(
                    "<html><body><ol><li>{}</li></ol></body></html>",
                    "aaa bbbbb cc ".repeat(20)
                )
                .into(),
                linear: true,
                ..Default::default()
            }],
            css: format!("li {{ text-align: {align}; text-indent: 1em }}"),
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
            page_width: 320.0,
            page_height: 320.0,
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).unwrap();
        let pages = session.layout_chapter(0, &settings).unwrap().pages;
        let glyphs: Vec<_> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if !g.ch.is_whitespace() => Some(g),
                _ => None,
            })
            .collect();
        let along = |g: &crate::display::GlyphPlacement| if vertical { g.y } else { g.x };
        let last_marker = glyphs
            .iter()
            .rposition(|g| g.annotation())
            .expect("印がある");
        along(glyphs[last_marker + 1]) - along(glyphs[last_marker])
    };
    for vertical in [false, true] {
        let (justified, start) = (gap("justify", vertical), gap("start", vertical));
        assert!(
            (justified - start).abs() < 0.01,
            "{vertical} {justified} {start}"
        );
    }
}

#[test]
fn only_a_value_on_an_item_asks_for_the_previous_items() {
    use super::list_numbers::needs_siblings;
    assert!(needs_siblings("<ol><li value=\"3\">a</li></ol>"));
    assert!(needs_siblings(
        "<ol><li class=\"a\"\nvalue = '3'>a</li></ol>"
    ));
    assert!(!needs_siblings("<ol><li>a</li></ol><input value=\"3\"/>"));
    assert!(!needs_siblings(
        "<ul><li><data value=\"3\">a</data></li></ul>"
    ));
}

#[test]
fn justification_does_not_widen_the_space_after_a_marker_picture() {
    let em = LayoutSettings::default().font_size;
    for vertical in [false, true] {
        let body = format!("<ul><li>{}</li></ul>", "ああああ、いい。".repeat(8));
        let css = "li { list-style-image: url(m.png); text-align: justify; text-indent: 1em }";
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(10, 10)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let mut book = Inner {
            vertical,
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css: css.to_string(),
            ..Default::default()
        }
        .into_test_book();
        book.insert_image("m.png", png.into_inner());
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
            .unwrap()
            .families[0]
            .clone();
        let settings = LayoutSettings {
            font_family: family,
            page_width: 330.0,
            page_height: 330.0,
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).unwrap();
        let pages = session.layout_chapter(0, &settings).unwrap().pages;
        let picture = pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Image(image) if vertical => Some(image.rect.y + image.rect.height),
                DisplayItem::Image(image) => Some(image.rect.x + image.rect.width),
                _ => None,
            })
            .expect("印の絵がある");
        let first = pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if vertical => Some(g.y),
                DisplayItem::Glyph(g) => Some(g.x),
                _ => None,
            })
            .expect("本文の字がある");
        assert!(
            first - picture < 0.2 * em + 0.01,
            "{vertical} {picture} {first}"
        );
    }
}
