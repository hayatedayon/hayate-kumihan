//! ページが持つ合字の分け方の表。`Debug` に出ないので、ここで中身を比べる。
use std::sync::Arc;

use crate::book::{BookParts, ChapterPart, FixedLayoutPage};
use crate::fixed_layout::{fixed_layout_spreads_with_options, FixedSpreadOptions};
use crate::{Book, DisplayItem, Engine, LayoutControl, LayoutSettings, Page, ScrollMode};

const FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestLigatures.ttf");

fn sizes(page: &Page) -> (usize, usize) {
    page.ligatures
        .as_ref()
        .map_or((0, 0), |table| table.sizes())
}

fn shared(a: &Page, b: &Page) -> bool {
    matches!((&a.ligatures, &b.ligatures), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
}

#[test]
fn pages_of_a_chapter_share_one_table_however_they_are_made() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(FONT).unwrap();
    let settings = LayoutSettings {
        font_family: font.families[0].clone(),
        ..LayoutSettings::default()
    };
    let book = Book::from_html(
        "<p>fi ffi</p><p style=\"break-before: page\">fi</p><p style=\"break-before: page\">a</p>",
        "t",
    )
    .unwrap();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout_chapter(0, &settings).unwrap().pages;
    assert_eq!(pages.len(), 3);
    for page in &pages {
        assert_eq!(sizes(page), (2, 2));
        assert!(shared(page, &pages[0]));
    }
    let mut one_by_one = session.chapter_pages(0, &settings).unwrap();
    for page in &pages {
        let other = one_by_one
            .next_page(&mut session, LayoutControl::new())
            .unwrap()
            .unwrap();
        assert_eq!(page.ligatures, other.ligatures);
    }
    for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
        let joined = session
            .layout_chapter_scroll(0, &settings, mode)
            .unwrap()
            .page;
        assert_eq!(joined.ligatures, pages[0].ligatures, "{mode:?}");
    }
}

#[test]
fn splits_that_differ_by_place_are_stored_once_each() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(FONT).unwrap();
    let settings = LayoutSettings {
        font_family: font.families[0].clone(),
        ..LayoutSettings::default()
    };
    let words = "\u{644}\u{64e}\u{627} \u{644}\u{627}\u{64e} ".repeat(8);
    let book = Book::from_html(&format!("<p>{words}</p>"), "t").unwrap();
    let mut session = engine.session(book).unwrap();
    let page = session.layout(&settings).unwrap().pages.remove(0);
    assert_eq!(sizes(&page), (16, 2));
}

/// 見開きの左右は別々の章の別々の組版で、同じ字形の分け方が違うことがある。混ぜると片方が誤るので、
/// 見開きの字は分けない。
#[test]
fn a_spread_of_typeset_pages_does_not_split_by_the_other_page() {
    // 同じ字形にまとまる 2 つの並び。母音の印が lam に付くものと alef に付くもの。
    let chapter = |word: &str| ChapterPart {
        href: "OEBPS/chap.xhtml".to_string(),
        xhtml: format!("<html><body><p>{word}</p></body></html>").into(),
        linear: true,
        ..Default::default()
    };
    let mut book = BookParts {
        title: String::new(),
        chapters: vec![
            chapter("\u{644}\u{64e}\u{627}"),
            chapter("\u{644}\u{627}\u{64e}"),
        ],
        ..BookParts::default()
    }
    .into_book();
    book.fixed_layout = true;
    book.fixed_layout_pages = (0..2)
        .map(|chapter| FixedLayoutPage {
            spine_index: chapter,
            chapter_index: Some(chapter),
            href: "OEBPS/chap.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(800),
            image: None,
            page_spread: None,
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
            text_map: None,
        })
        .collect();
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(FONT).unwrap();
    let settings = LayoutSettings {
        font_family: font.families[0].clone(),
        ..LayoutSettings::default()
    };
    // 表紙を 1 枚にせず、初めの 2 ページを見開きにする。
    let options = FixedSpreadOptions {
        shifted: true,
        ..FixedSpreadOptions::default()
    };
    let spreads = fixed_layout_spreads_with_options(&book, 1200.0, 800.0, &options);
    assert_eq!(spreads[0].placements.len(), 2);
    let page = engine
        .session(book)
        .unwrap()
        .fixed_layout_spread_page_typeset(&spreads[0], 1200.0, 800.0, &settings)
        .unwrap()
        .page;
    let ligatures: Vec<_> = page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if g.cell().width > 0.0 => Some(g.cell()),
            _ => None,
        })
        .collect();
    assert_eq!(ligatures.len(), 2);
    for cell in ligatures {
        for share in [0.1, 0.9] {
            let hit = page.char_at_point(cell.x + cell.width * share, cell.y + cell.height / 2.0);
            let range = hit.unwrap().range();
            assert_eq!((range.start().get(), range.end().get()), (0, 3), "{share}");
        }
    }
}
