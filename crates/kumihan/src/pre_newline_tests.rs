//! `pre` 系の `white-space` で、本文の改行が行の区切りになることのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

fn glyphs_in(body: &str, css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = BookParts {
        vertical,
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 600.0,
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
    pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g.clone()),
            _ => None,
        })
        .collect()
}

/// 行の積む向きの位置（横組みは y、縦組みは x）。
fn line_pos(g: &GlyphPlacement, vertical: bool) -> f32 {
    if vertical {
        g.x
    } else {
        g.y
    }
}

fn glyph(gs: &[GlyphPlacement], ch: char) -> &GlyphPlacement {
    gs.iter().find(|g| g.ch == ch).expect("glyph")
}

fn doc(ws: &str, text: &str, vertical: bool) -> Vec<GlyphPlacement> {
    glyphs_in(
        &format!("<pre style=\"white-space:{ws}; text-indent:0\">{text}</pre><p>ZZ</p>"),
        "p { text-indent: 0; margin: 0 }",
        vertical,
    )
}

const SPACES: [&str; 4] = ["pre", "pre-wrap", "pre-line", "break-spaces"];

#[test]
fn newline_starts_a_new_line() {
    for vertical in [false, true] {
        for ws in SPACES {
            let gs = doc(ws, "ab\ncd", vertical);
            let (a, b, c, d) = (
                glyph(&gs, 'a'),
                glyph(&gs, 'b'),
                glyph(&gs, 'c'),
                glyph(&gs, 'd'),
            );
            // a と b は同じ行、c と d は次の行。
            assert_eq!(
                line_pos(a, vertical),
                line_pos(b, vertical),
                "{ws} {vertical}"
            );
            assert_eq!(
                line_pos(c, vertical),
                line_pos(d, vertical),
                "{ws} {vertical}"
            );
            assert_ne!(
                line_pos(a, vertical),
                line_pos(c, vertical),
                "{ws} {vertical}"
            );
            // 行の頭にそろう。
            let (pa, pc) = if vertical { (a.y, c.y) } else { (a.x, c.x) };
            assert_eq!(pa, pc, "{ws} {vertical}");
        }
    }
}

#[test]
fn newline_in_normal_text_still_joins() {
    let gs = doc("normal", "ab\ncd", false);
    assert_eq!(
        line_pos(glyph(&gs, 'a'), false),
        line_pos(glyph(&gs, 'd'), false)
    );
}

#[test]
fn two_newlines_leave_a_blank_line() {
    for vertical in [false, true] {
        for ws in SPACES {
            let one = doc(ws, "ab\ncd", vertical);
            let two = doc(ws, "ab\n\ncd", vertical);
            let step = |gs: &[GlyphPlacement]| {
                (line_pos(glyph(gs, 'c'), vertical) - line_pos(glyph(gs, 'a'), vertical)).abs()
            };
            let ratio = step(&two) / step(&one);
            assert!((ratio - 2.0).abs() < 0.01, "{ws} {vertical} {ratio}");
        }
    }
}

#[test]
fn trailing_newline_adds_no_line() {
    for vertical in [false, true] {
        for ws in SPACES {
            let with = doc(ws, "ab\n", vertical);
            let without = doc(ws, "ab", vertical);
            assert_eq!(
                line_pos(glyph(&with, 'Z'), vertical),
                line_pos(glyph(&without, 'Z'), vertical),
                "{ws} {vertical}"
            );
        }
    }
}

/// 整形済みの文章の改行は本文の 1 字で、位置を進める。
#[test]
fn newline_takes_one_position() {
    let gs = doc("pre", "ab\ncd", false);
    assert_eq!(glyph(&gs, 'b').char_offset, 1);
    assert_eq!(glyph(&gs, 'c').char_offset, 3);
    assert_eq!(glyph(&gs, 'd').char_offset, 4);
}

/// 本文の既定の 1 字下げは、整形済みの `pre` の最初の行に掛からない。
#[test]
fn pre_has_no_default_first_line_indent() {
    for vertical in [false, true] {
        let gs = glyphs_in(
            "<pre>ab\ncd</pre><p>ZZ</p>",
            "pre, p { margin: 0 }",
            vertical,
        );
        let (a, c) = (glyph(&gs, 'a'), glyph(&gs, 'c'));
        let along = |g: &GlyphPlacement| if vertical { g.y } else { g.x };
        assert_eq!(along(a), along(c), "vertical={vertical}");
        // 本文の段落には、今までどおり 1 字下げが掛かる。
        let z = glyph(&gs, 'Z');
        assert!(along(z) > along(a), "vertical={vertical}");
    }
}

/// 本の CSS が `pre` に字下げを書いたときは、その指定が効く。
#[test]
fn pre_keeps_an_indent_the_book_asks_for() {
    let gs = glyphs_in(
        "<pre>ab\ncd</pre>",
        "pre { margin: 0; text-indent: 40px }",
        false,
    );
    assert!(glyph(&gs, 'a').x > glyph(&gs, 'c').x);
}
