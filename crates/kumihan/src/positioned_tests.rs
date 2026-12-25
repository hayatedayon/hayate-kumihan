//! 流れから外して置く箱の、組む量の確かめ。

use crate::book::{BookParts, ChapterPart};
use crate::{Engine, LayoutSettings};

/// 章を丸ごと包む絶対位置の箱で、箱として置こうとして行に分ける数。
fn lines_broken_for_a_box(paragraphs: usize, vertical: bool) -> usize {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!(
                "<html><body><div style=\"position:absolute;top:0;left:0\">{}</div></body></html>",
                "<p>あいうえお</p>".repeat(paragraphs)
            ),
            linear: true,
            ..Default::default()
        }],
        vertical,
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    // 別の糸で組むと数えられないので、呼んだ糸で組む。
    let engine = Engine::builder().max_layout_threads(1).build();
    crate::layout::OUT_OF_FLOW_LINES.with(|w| w.set(0));
    let pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    assert!(pages.len() > 1);
    crate::layout::OUT_OF_FLOW_LINES.with(|w| w.get())
}

/// ページより長い箱は、ページの長さを超えた所でやめるので、章が長くなっても行は増えない。
#[test]
fn a_box_longer_than_the_page_is_given_up_after_a_page_of_lines() {
    for vertical in [false, true] {
        let short = lines_broken_for_a_box(100, vertical);
        let long = lines_broken_for_a_box(2000, vertical);
        assert!(short > 0 && short < 40, "vertical={vertical}: {short}");
        assert_eq!(short, long, "vertical={vertical}");
    }
}

/// 見出しと次の段落の間の絶対位置の箱は、高さに数えず、見出しは次の段落と同じページに置く。
#[test]
fn a_heading_stays_with_the_block_after_an_absolute_box() {
    use crate::display::{DisplayItem, Page};
    let page_of = |pages: &[Page], ch: char| {
        pages.iter().position(|p| {
            p.items
                .iter()
                .any(|i| matches!(i, DisplayItem::Glyph(g) if g.ch == ch))
        })
    };
    for n in 1..=40 {
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!(
                    "<html><body>{}<p style=\"break-after:avoid\">見出し</p>\
                     <div style=\"position:absolute;top:0;left:0\">注</div><p>本文</p></body></html>",
                    "<p>あ</p>".repeat(n)
                ),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }.into_book();
        let settings = LayoutSettings {
            page_width: 400.0,
            page_height: 400.0,
            margin: Some(40.0),
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        let pages = Engine::new()
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(page_of(&pages, '見'), page_of(&pages, '本'), "n={n}");
    }
}
