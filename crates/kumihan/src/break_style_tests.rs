//! 箱の飾りの無い段落にも、行分けの指定（`line-break`・`hanging-punctuation`・`text-align-last`・
//! `white-space: nowrap`・`text-wrap`・`overflow-wrap`）が効くことのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

/// 字 21 px、本文の幅 320 px で、`あ` は 1 行に 15 字入る。
fn glyphs(body: &str, css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: format!("p {{ text-indent: 0; margin: 0 }} {css}"),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(40.0),
        font_size: 21.0,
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

/// 行の流れの向きの位置（横組みは x、縦組みは y）。
fn along(g: &GlyphPlacement, vertical: bool) -> f32 {
    if vertical {
        g.y
    } else {
        g.x
    }
}

/// 行の積む向きの位置（横組みは y、縦組みは x）。
fn across(g: &GlyphPlacement, vertical: bool) -> f32 {
    if vertical {
        g.x
    } else {
        g.y
    }
}

fn find(gs: &[GlyphPlacement], ch: char) -> &GlyphPlacement {
    gs.iter().find(|g| g.ch == ch).expect("字が組まれている")
}

fn line_count(gs: &[GlyphPlacement], vertical: bool) -> usize {
    let rows: std::collections::BTreeSet<i32> =
        gs.iter().map(|g| across(g, vertical) as i32).collect();
    rows.len()
}

/// 16 字目に `ー`（普通は行頭に置かない字）が来る段落。
fn prolonged_mark(css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    glyphs(&format!("<p>{}ーいう</p>", "あ".repeat(15)), css, vertical)
}

#[test]
fn loose_line_break_works_on_a_plain_paragraph() {
    for vertical in [false, true] {
        // 既定では行頭に置かず、前の字ごと次の行へ送る。
        let normal = prolonged_mark("", vertical);
        assert!(along(find(&normal, 'ー'), vertical) > 40.5, "{vertical}");
        // `loose` では行頭に置ける。
        let loose = prolonged_mark("p { line-break: loose }", vertical);
        assert!(along(find(&loose, 'ー'), vertical) < 40.5, "{vertical}");
    }
}

#[test]
fn hanging_punctuation_works_on_a_plain_paragraph() {
    for vertical in [false, true] {
        let normal = prolonged_mark("", vertical);
        let hung = prolonged_mark("p { hanging-punctuation: allow-end }", vertical);
        // ぶら下げると、`ー` は 1 行目に残る。
        assert!(
            across(find(&hung, 'ー'), vertical) == across(find(&hung, 'あ'), vertical),
            "{vertical}"
        );
        assert!(
            across(find(&normal, 'ー'), vertical) != across(find(&normal, 'あ'), vertical),
            "{vertical}"
        );
    }
}

#[test]
fn text_align_last_works_on_a_plain_paragraph() {
    for vertical in [false, true] {
        let start = glyphs("<p>あいう</p>", "", vertical);
        let end = glyphs("<p>あいう</p>", "p { text-align-last: end }", vertical);
        let (a, b) = (find(&start, 'う'), find(&end, 'う'));
        assert!(
            along(b, vertical) > along(a, vertical) + 100.0,
            "{vertical}"
        );
    }
}

#[test]
fn nowrap_works_on_a_plain_paragraph() {
    let body = format!("<p>{}</p>", "あ".repeat(30));
    for vertical in [false, true] {
        assert_eq!(line_count(&glyphs(&body, "", vertical), vertical), 2);
        let nowrap = glyphs(&body, "p { white-space: nowrap }", vertical);
        assert_eq!(line_count(&nowrap, vertical), 1, "{vertical}");
        let text_wrap = glyphs(&body, "p { text-wrap: nowrap }", vertical);
        assert_eq!(line_count(&text_wrap, vertical), 1, "{vertical}");
    }
}

#[test]
fn overflow_wrap_breaks_a_long_word_on_a_plain_paragraph() {
    let body = format!("<p>{}</p>", "a".repeat(80));
    let right = |gs: &[GlyphPlacement]| gs.iter().map(|g| g.x + g.cell_w).fold(0.0f32, f32::max);
    // 指定が無くても、1 行に入らない語は紙の外へ出さない。
    let plain = glyphs(&body, "", false);
    assert!(right(&plain) <= 360.5, "{}", right(&plain));
    for value in ["normal", "break-word", "anywhere"] {
        let wrapped = glyphs(&body, &format!("p {{ overflow-wrap: {value} }}"), false);
        assert!(right(&wrapped) <= 360.5, "{value} {}", right(&wrapped));
        assert!(line_count(&wrapped, false) >= 2, "{value}");
    }
}
