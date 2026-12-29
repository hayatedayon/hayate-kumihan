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
            )
            .into(),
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
                ).into(),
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

/// 紙の版面として 1 章を組み、流れと箱で行に分けた数を返す。
fn lines_on_paper(body: String, items: usize) -> (usize, usize) {
    use crate::layout::{Ceilings, RunShared, FLOW_LINES, OUT_OF_FLOW_LINES};
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(0.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let mut fs = crate::fonts::FontSystem::new();
    fs.db_mut()
        .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
    let shared = RunShared::for_call(None, Default::default())
        .with_ceilings(Ceilings::default().with_items(items))
        .on_paper();
    FLOW_LINES.with(|w| w.set(0));
    OUT_OF_FLOW_LINES.with(|w| w.set(0));
    crate::layout::layout_chapter_of(
        &mut fs,
        &book,
        0,
        &settings,
        &Default::default(),
        false,
        &shared,
    );
    (
        FLOW_LINES.with(|w| w.get()),
        OUT_OF_FLOW_LINES.with(|w| w.get()),
    )
}

/// 紙の版面では、紙の長さを超えた段落の残りの行は作らない。
#[test]
fn a_paragraph_stops_being_broken_past_the_paper() {
    let paragraph =
        |chars: usize| lines_on_paper(format!("<p>{}</p>", "あ".repeat(chars)), usize::MAX).0;
    let (short, long) = (paragraph(2_000), paragraph(20_000));
    assert!(short > 0 && short < 40, "{short}");
    assert_eq!(short, long);
}

/// 紙に重ねた箱は、項目の上限に届いた所で組むのをやめる。
#[test]
fn boxes_on_one_paper_stop_at_the_item_limit() {
    let boxes = "<div style=\"position:absolute;top:0;left:0\">あいうえお</div>".repeat(1000);
    let (_, lines) = lines_on_paper(boxes, 50);
    assert!(lines > 0 && lines < 20, "{lines}");
}

/// 流し込みの本の表で、セルに入らない中身の行分けは、区間の指定を受けない（行の高さだけを継ぐ）。
#[test]
fn text_outside_the_cells_of_a_flowed_table_is_broken_as_before() {
    use crate::display::DisplayItem;
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!(
                "<html><body><table><tr style=\"white-space:nowrap\"><td>い</td>{}</tr></table></body></html>",
                "あ".repeat(100)
            ).into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 2000.0,
        margin: Some(0.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let mut tops: Vec<i32> = pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if g.ch == 'あ' => Some(item.bounds().y.round() as i32),
            _ => None,
        })
        .collect();
    tops.dedup();
    assert!(tops.len() > 1, "{tops:?}");
}

/// 固定レイアウトの本の流し込みの項目は、章が長くても 1 ページ目の分の行しか作らず、設定の字の
/// 大きさを版面と同じ縮尺で使う。
#[test]
fn the_first_page_of_a_reflowable_item_is_all_that_is_broken() {
    use crate::display::DisplayItem;
    use crate::layout::{FIRST_PAGE_BLOCKS, FLOW_LINES};
    let typeset = |paragraphs: usize| {
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!(
                    "<html><body>{}</body></html>",
                    "<p>あいうえお</p>".repeat(paragraphs)
                )
                .into(),
                linear: true,
                ..Default::default()
            }],
            fixed_layout: true,
            fixed_layout_pages: vec![crate::book::FixedLayoutPage {
                spine_index: 0,
                chapter_index: Some(0),
                href: "OEBPS/c.xhtml".to_string(),
                idref: None,
                linear: true,
                width: Some(800),
                height: Some(800),
                image: None,
                page_spread: None,
                text_map: None,
                has_more_than_image: false,
                reflowable: true,
                stretched: Default::default(),
            }],
            ..Default::default()
        }
        .into_book();
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let font = engine
            .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestSerif.ttf"))
            .unwrap();
        let settings = LayoutSettings {
            font_family: font.families[0].clone(),
            page_width: 400.0,
            page_height: 400.0,
            margin: Some(40.0),
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        FLOW_LINES.with(|w| w.set(0));
        FIRST_PAGE_BLOCKS.with(|w| w.set(0));
        let laid = engine
            .session(book)
            .unwrap()
            .fixed_layout_single_page_typeset(0, 800.0, 800.0, &settings)
            .unwrap()
            .unwrap();
        assert!(laid.warnings.is_empty(), "{:?}", laid.warnings);
        let size = laid.page.items.iter().find_map(|item| match item {
            DisplayItem::Glyph(_) => Some(item.bounds().width),
            _ => None,
        });
        (
            (
                FLOW_LINES.with(|w| w.get()),
                FIRST_PAGE_BLOCKS.with(|w| w.get()),
            ),
            (size.expect("a glyph"), laid.page.items.len()),
        )
    };
    let (short, (size, items)) = typeset(100);
    let (long, (_, long_items)) = typeset(3000);
    // 行だけでなく、区間を作るブロックも章の長さで増えない。
    assert_eq!(short, long);
    assert_eq!(items, long_items);
    assert!((size - 40.0).abs() < 0.5, "{size}");
}

/// 位置指定の箱を深く入れ子にしても、区間を並べ直す仕事は深さの 2 乗にならない。
#[test]
fn nested_boxes_are_gathered_in_one_pass() {
    let depth = 100;
    let body = format!(
        "{}{}",
        "<div style=\"position:absolute\">あ".repeat(depth),
        "</div>".repeat(depth)
    );
    crate::layout::GATHER_STEPS.with(|w| w.set(0));
    lines_on_paper(body, usize::MAX);
    let steps = crate::layout::GATHER_STEPS.with(|w| w.get());
    assert!(steps > 0 && steps <= 8 * depth, "{steps}");
}

/// 紙の版面の位置指定の箱が上限を超えたら、超えた分は流れの中で組む。
#[test]
fn boxes_past_the_limit_of_a_sheet_stay_in_the_flow() {
    use crate::layout::{Ceilings, RunShared, FLOW_LINES, OUT_OF_FLOW_LINES};
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!(
                "<html><body>{}</body></html>",
                "<div style=\"position:absolute\">あ</div>".repeat(10)
            )
            .into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(0.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let mut fs = crate::fonts::FontSystem::new();
    fs.db_mut()
        .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
    let shared = RunShared::for_call(None, Default::default())
        .with_ceilings(Ceilings::default().with_boxes(3))
        .on_paper();
    FLOW_LINES.with(|w| w.set(0));
    OUT_OF_FLOW_LINES.with(|w| w.set(0));
    crate::layout::layout_chapter_of(
        &mut fs,
        &book,
        0,
        &settings,
        &Default::default(),
        false,
        &shared,
    );
    assert_eq!(OUT_OF_FLOW_LINES.with(|w| w.get()), 3);
    assert_eq!(FLOW_LINES.with(|w| w.get()), 7);
}
