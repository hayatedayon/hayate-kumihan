//! リンクの下線と `text-decoration`。

use crate::book::ChapterPart;
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// リンクのある段落の、下線などの線の数と、リンクの数。
fn lines_and_links(body: &str, css: &str, vertical: bool) -> (usize, usize) {
    let book = crate::book::Inner {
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
    let lines = pages[0]
        .items
        .iter()
        .filter(|item| matches!(item, DisplayItem::Rect(_)))
        .count();
    (lines, pages[0].links.len())
}

const LINK: &str = "<p>a <a href=\"#x\">link</a> b</p>";

#[test]
fn a_link_is_underlined_unless_the_book_takes_the_line_off() {
    for vertical in [false, true] {
        assert_eq!(lines_and_links(LINK, "", vertical), (1, 1), "{vertical}");
        for css in [
            "a { text-decoration: none }",
            "a:link { text-decoration-line: none }",
            "* { text-decoration: none }",
        ] {
            assert_eq!(lines_and_links(LINK, css, vertical), (0, 1), "{css}");
        }
        // 祖先の `none` は、リンクの下線を消さない。
        assert_eq!(
            lines_and_links(LINK, "p { text-decoration: none }", vertical),
            (1, 1),
            "{vertical}"
        );
    }
}

#[test]
fn a_plain_link_keeps_the_lines_around_and_inside_it() {
    let inside = "<p><a href=\"#x\">a <span>b</span></a></p>";
    for vertical in [false, true] {
        assert_eq!(
            lines_and_links(inside, "a { text-decoration: none }", vertical),
            (0, 1),
            "{vertical}"
        );
        let (lines, _) = lines_and_links(
            inside,
            "a { text-decoration: none } span { text-decoration: underline }",
            vertical,
        );
        assert!(lines > 0, "{vertical}");
        let (lines, _) = lines_and_links(
            LINK,
            "p { text-decoration: underline } a { text-decoration: none }",
            vertical,
        );
        assert!(lines > 0, "{vertical}");
    }
}
