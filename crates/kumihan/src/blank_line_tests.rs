//! 空行（字の無い行）が 1 行分の高さを持つことのテスト。

use crate::book::{Book, Chapter};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

fn glyphs_in(body: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = Book {
        chapters: vec![Chapter {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: "p { text-indent: 0; margin: 0 }".to_string(),
        ..Default::default()
    };
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: 40.0,
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g.clone()),
            _ => None,
        })
        .collect()
}

/// 1 行の高さ（ページの設定の字 20 px に対する行送り）。`AAA` と `BBB` を隣り合う段落に置いた間隔。
fn pitch(vertical: bool) -> f32 {
    let gs = glyphs_in("<p>AAA</p><p>BBB</p>", vertical);
    gap(&gs, vertical)
}

/// `A` と `B` の、行の積む向きの間隔。
fn gap(gs: &[GlyphPlacement], vertical: bool) -> f32 {
    let a = gs.iter().find(|g| g.ch == 'A').expect("A");
    let b = gs.iter().find(|g| g.ch == 'B').expect("B");
    if vertical {
        a.x - b.x
    } else {
        b.y - a.y
    }
}

/// `body` の `AAA` と `BBB` の間に、空行が `lines` 行できること。
fn assert_blank_lines(body: &str, lines: f32) {
    for vertical in [false, true] {
        let gs = glyphs_in(body, vertical);
        let want = pitch(vertical) * (1.0 + lines);
        let got = gap(&gs, vertical);
        assert!(
            (got - want).abs() < 0.5,
            "{body} (vertical={vertical}): {got} != {want}"
        );
    }
}

#[test]
fn a_paragraph_of_only_a_break_is_one_blank_line() {
    assert_blank_lines("<p>AAA</p><p><br/></p><p>BBB</p>", 1.0);
    assert_blank_lines("<p>AAA</p><p><br/><br/></p><p>BBB</p>", 2.0);
}

#[test]
fn a_paragraph_of_only_a_no_break_or_ideographic_space_is_one_blank_line() {
    assert_blank_lines("<p>AAA</p><p>&#160;</p><p>BBB</p>", 1.0);
    assert_blank_lines("<p>AAA</p><p>\u{3000}</p><p>BBB</p>", 1.0);
}

#[test]
fn consecutive_breaks_leave_blank_lines() {
    assert_blank_lines("<p>AAA<br/><br/>BBB</p>", 1.0);
    assert_blank_lines("<p>AAA<br/><br/><br/>BBB</p>", 2.0);
}

#[test]
fn empty_and_collapsible_paragraphs_have_no_height() {
    assert_blank_lines("<p>AAA</p><p></p><p>BBB</p>", 0.0);
    assert_blank_lines("<p>AAA</p><p> </p><p>BBB</p>", 0.0);
    assert_blank_lines("<p>AAA</p><p>\n  </p><p>BBB</p>", 0.0);
}

#[test]
fn a_single_break_only_ends_the_line() {
    assert_blank_lines("<p>AAA<br/>BBB</p>", 0.0);
    // 段落の終わりの `<br/>` は、空行を足さない。
    assert_blank_lines("<p>AAA<br/></p><p>BBB</p>", 0.0);
}

#[test]
fn a_blank_paragraph_of_spaces_counts_as_a_block_with_one_character() {
    let offset_of_b = |body: &str| {
        glyphs_in(body, false)
            .iter()
            .find(|g| g.ch == 'B')
            .unwrap()
            .char_offset
    };
    let without = offset_of_b("<p>AAA</p><p>BBB</p>");
    // 区切りの 1 字と、空白の 1 字。
    assert_eq!(
        offset_of_b("<p>AAA</p><p>&#160;</p><p>BBB</p>"),
        without + 2
    );
    // `<br/>` の段落は、今までも同じ数だけ進む。
    assert_eq!(offset_of_b("<p>AAA</p><p><br/></p><p>BBB</p>"), without + 2);
}
