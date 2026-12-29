//! 段組みの段の間の線（`column-rule`）。

use crate::book::ChapterPart;
use crate::book::Inner;
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 章を組んで、指定の色で塗る矩形の (幅, 高さ) を返す。
fn red_rects(body: &str, css: &str, vertical: bool) -> Vec<(f32, f32)> {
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
        page_width: 400.0,
        page_height: 400.0,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    let pages = session.layout_chapter(0, &settings).unwrap().pages;
    pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Rect(r) if r.color.to_array() == [255, 0, 0, 255] => {
                Some((r.rect.width, r.rect.height))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_column_rule_is_drawn_for_a_box_with_nothing_else_to_draw() {
    let text = "abc def ghi jkl mno pqr ".repeat(8);
    let body = format!("<div class=\"c\"><p>{text}</p><p>{text}</p></div>");
    for vertical in [false, true] {
        for rule in ["2px solid red", "2px solid"] {
            let css = format!(
                ".c {{ column-count: 2; color: red; column-rule: {rule} }} p {{ color: black }}"
            );
            let rects = red_rects(&body, &css, vertical);
            assert!(!rects.is_empty(), "{vertical} {rule}");
            for (w, h) in rects {
                let (thick, long) = if vertical { (h, w) } else { (w, h) };
                assert!((thick - 2.0).abs() < 0.01 && long > 20.0, "{w}x{h}");
            }
        }
    }
}
