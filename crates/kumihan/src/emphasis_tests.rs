//! 圏点（傍点）の付く字のテスト。横倒しの字（欧文の語・数字）にも付き、約物（句読点・かっこ）には付かない。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

fn lay(body: &str, vertical: bool) -> Page {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(50.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 圏点の字形の数（注記の字形で、ルビは使わない本）。
fn marks(page: &Page) -> usize {
    page.items
        .iter()
        .filter(|item| matches!(item, DisplayItem::Glyph(g) if g.annotation()))
        .count()
}

const SESAME: &str = r#"<span style="text-emphasis-style: filled sesame">"#;

#[test]
fn a_sideways_word_gets_a_mark_on_every_letter() {
    for vertical in [true, false] {
        let page = lay(&format!("<p>{SESAME}Hello</span></p>"), vertical);
        assert_eq!(marks(&page), 5, "vertical: {vertical}");
    }
}

#[test]
fn a_run_of_digits_gets_a_mark_on_every_digit() {
    for vertical in [true, false] {
        let page = lay(&format!("<p>{SESAME}20261221</span></p>"), vertical);
        assert_eq!(marks(&page), 8, "vertical: {vertical}");
    }
}

#[test]
fn punctuation_and_brackets_get_no_mark() {
    for vertical in [true, false] {
        let page = lay(
            &format!("<p>{SESAME}「あ」、い。（う）…</span></p>"),
            vertical,
        );
        assert_eq!(marks(&page), 3, "vertical: {vertical}");
    }
}

#[test]
fn latin_punctuation_gets_no_mark_either() {
    for vertical in [true, false] {
        let page = lay(&format!("<p>{SESAME}a, b. (c)!</span></p>"), vertical);
        assert_eq!(marks(&page), 3, "vertical: {vertical}");
    }
}
