//! 組版 1 回ぶんの状態（上限で止まった控え）が、ほかの本や章の組版と混ざらないことを確かめる。

use super::book_language_tests::{font_system, plain_book};
use super::native_shaper::{SINGLE_EVICTED, SINGLE_EVICTIONS};
use super::{
    layout_chapter_of, layout_chapters, ChapterText, LayoutCeiling, LayoutOutcome, RunShared,
    TEST_MATCH_WORK,
};
use crate::book::Book;
use crate::font_order::Os;
use crate::fonts::FontSystem;
use crate::{Color, DisplayItem, Engine, LayoutSettings, Page};

/// 上限を `items` にして 1 章目を組む。`None` なら本来の上限。
fn lay(fs: &mut FontSystem, book: &Book, items: Option<usize>) -> LayoutOutcome {
    let mut shared = RunShared::for_call(None, Default::default());
    if let Some(items) = items {
        shared.limits.items = items;
    }
    let settings = LayoutSettings::default();
    layout_chapter_of(fs, book, 0, &settings, &Default::default(), false, &shared)
}

fn assert_cut(outcome: &LayoutOutcome) {
    assert!(
        matches!(
            outcome.cut,
            Some(LayoutCeiling::BlockItems(10) | LayoutCeiling::DisplayItems(10))
        ),
        "{:?}",
        outcome.cut
    );
}

/// 章をいくつも 1 回で組むときも、1 字の語の表の枠を捨てる回数は、章ごとに数える。
#[test]
fn every_chapter_of_one_call_may_evict_the_single_character_slots() {
    let mut fs = font_system(Os::Unix, "ja");
    let book = plain_book(None, 1);
    // 太さの違う書式が、枠の数より多く、1 字ごとに替わる。
    let spans: String = (0..1200)
        .map(|i| {
            let weight = (i % 8 + 1) * 100;
            format!("<span style=\"font-weight:{weight}\">あ</span>")
        })
        .collect();
    let xhtml = format!("<html><body><p>{spans}</p></body></html>");
    let xhtml = std::sync::Arc::new(xhtml);
    let chapter = |index| ChapterText {
        index,
        href: "c.xhtml",
        xhtml: std::sync::Arc::clone(&xhtml),
        css: None,
        starts_document: true,
    };
    let shared = RunShared::for_call(None, Default::default());
    let settings = LayoutSettings::default();
    SINGLE_EVICTED.set(0);
    let range = [chapter(0), chapter(1)];
    layout_chapters(
        &mut fs,
        &book,
        &settings,
        &Default::default(),
        &range,
        false,
        &shared,
    );
    assert_eq!(SINGLE_EVICTED.get(), 2 * SINGLE_EVICTIONS);
}

#[test]
fn cut_marks_do_not_leak_between_books_laid_out_in_turn() {
    let mut fs = font_system(Os::Unix, "ja");
    let cut = plain_book(None, 1);
    let whole = plain_book(None, 1);
    for _ in 0..2 {
        assert_cut(&lay(&mut fs, &cut, Some(10)));
        assert_eq!(lay(&mut fs, &whole, None).cut, None);
    }
}

#[test]
fn cut_marks_do_not_leak_between_threads() {
    std::thread::scope(|scope| {
        for items in [Some(10), None] {
            scope.spawn(move || {
                let mut fs = font_system(Os::Unix, "ja");
                let book = plain_book(None, 1);
                for _ in 0..3 {
                    let outcome = lay(&mut fs, &book, items);
                    match items {
                        Some(_) => assert_cut(&outcome),
                        None => assert_eq!(outcome.cut, None),
                    }
                }
            });
        }
    });
}

/// 余白を変えて組み直すときも同じ状態を使うので、組み直した中で切れた控えが外に届く。
#[test]
fn a_cut_is_kept_when_the_page_box_is_adjusted_and_laid_out_again() {
    let mut fs = font_system(Os::Unix, "ja");
    let book = plain_book(None, 1);
    let mut shared = RunShared::for_call(None, Default::default());
    shared.limits.items = 10;
    let settings = LayoutSettings {
        margin_top: Some(80.0),
        ..LayoutSettings::default()
    };
    assert_cut(&layout_chapter_of(
        &mut fs,
        &book,
        0,
        &settings,
        &Default::default(),
        false,
        &shared,
    ));
}

/// 段落・ルビ・行内の箱・表の升・箇条書き・`::before` の全部に赤を当てる章を `count` 章持つ本。
fn red_book(count: usize) -> Book {
    let mut book = plain_book(None, count);
    for chapter in &mut book.chapters {
        chapter.xhtml = format!(
            "<html><body><p class=\"a\">赤の段落<ruby>漢<rt>かん</rt></ruby>\
             <span class=\"s\">箱</span></p><table><tr><td class=\"c\">表の升</td></tr></table>\
             <ul><li class=\"l\">項目</li></ul><p class=\"b\">末尾</p><!--{}--></body></html>",
            // 並行の組版になる大きさ（章の合計が 16 KiB 以上）にする。
            "x".repeat(6000)
        )
        .into();
    }
    book.css = ".a, rt, .s, td.c, li.l, .b { color: #f00 } \
                .b::before { content: \"前\"; color: #f00 } \
                .s { display: inline-block }"
        .to_string();
    book
}

/// ページの字の数と、そのうち赤い字の数。
fn glyphs_and_red(pages: &[Page]) -> (usize, usize) {
    let colors: Vec<Color> = pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(glyph) => Some(glyph.color()),
            _ => None,
        })
        .collect();
    let red = colors
        .iter()
        .filter(|&&c| c == Color::rgb(255, 0, 0))
        .count();
    (colors.len(), red)
}

/// 1 章目を、照合の仕事量を `work` にして組んだ字の数。
fn counts_with(work: Option<u64>) -> (usize, usize) {
    let mut fs = font_system(Os::Unix, "ja");
    let mut shared = RunShared::for_call(None, Default::default());
    if let Some(work) = work {
        shared.limits.match_work = work;
    }
    let settings = LayoutSettings::default();
    let outcome = layout_chapter_of(
        &mut fs,
        &red_book(1),
        0,
        &settings,
        &Default::default(),
        false,
        &shared,
    );
    glyphs_and_red(&outcome.pages)
}

#[test]
fn the_match_work_limit_reaches_every_part_of_a_chapter() {
    let (all, red) = counts_with(None);
    assert_eq!(all, red);
    // 使い切っていれば、どの規則も当たらず、`::before` の字も作らない。
    assert_eq!(counts_with(Some(0)), (all - 1, 0));
    let (_, partly) = counts_with(Some(40));
    assert!(partly > 0 && partly < red, "{partly} of {red}");
}

/// 仕事量の残りは章ごとに数えるので、章 1 つを組んでも本全体を組んでも同じ字になる。
#[test]
fn each_chapter_starts_with_the_whole_match_work() {
    TEST_MATCH_WORK.set(Some(40));
    for threads in [1, 3] {
        let engine = Engine::builder().max_layout_threads(threads).build();
        let mut session = engine.session(red_book(3)).unwrap();
        let settings = LayoutSettings::default();
        let whole = session.layout(&settings).unwrap();
        let one_by_one: Vec<Page> = (0..3)
            .flat_map(|i| session.layout_chapter(i, &settings).unwrap().pages)
            .collect();
        assert_eq!(format!("{:?}", whole.pages), format!("{one_by_one:?}"));
        let (all, red) = glyphs_and_red(&whole.pages);
        assert!(red > 0 && red < all);
    }
    TEST_MATCH_WORK.set(None);
}

/// 式の字形は、式が 1 つの項目でも、1 ブロックの項目の数に入れる。上限を超えた後の本文は組まない
/// ので、そこにしか無い字は、字形の無い字の控えに入らない。
#[test]
fn the_glyphs_of_a_formula_count_towards_the_items_of_a_block() {
    let mut fs = font_system(Os::Unix, "ja");
    let mut book = plain_book(None, 1);
    let formula = "<mi>x</mi>".repeat(40);
    book.chapters[0].xhtml = format!(
        "<html><body><p><math xmlns=\"http://www.w3.org/1998/Math/MathML\">{formula}</math>\
         <span>\u{10fffe}</span></p></body></html>"
    )
    .into();
    let whole = lay(&mut fs, &book, None);
    assert!(
        whole.missing_chars.contains(&'\u{10fffe}'),
        "{:?}",
        whole.missing_chars
    );
    let cut = lay(&mut fs, &book, Some(30));
    assert!(cut.cut.is_some());
    assert!(cut.missing_chars.is_empty(), "{:?}", cut.missing_chars);
}
