//! 本文の既定が両端揃え（`text-align: justify`）であることのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

/// 字 21 px、本文の幅 320 px。`あ` は 1 行に 15 字入り、5 px 余る。
fn glyphs(body: &str, css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: css.to_string(),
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

const TEXT: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよ";

/// 1 行目（横組みは y が最小の行、縦組みは x が最大の列）の、流れの向きの終わり。
fn first_line_end(gs: &[GlyphPlacement], vertical: bool) -> f32 {
    if vertical {
        let col = gs.iter().map(|g| g.x).fold(f32::MIN, f32::max);
        gs.iter()
            .filter(|g| (g.x - col).abs() < 0.5)
            .map(|g| g.y + g.cell_h)
            .fold(f32::MIN, f32::max)
    } else {
        let row = gs.iter().map(|g| g.y).fold(f32::MAX, f32::min);
        gs.iter()
            .filter(|g| (g.y - row).abs() < 0.5)
            .map(|g| g.x + g.cell_w)
            .fold(f32::MIN, f32::max)
    }
}

#[test]
fn lines_end_flush_by_default() {
    for vertical in [false, true] {
        let gs = glyphs(&format!("<p>{TEXT}</p>"), "", vertical);
        let end = first_line_end(&gs, vertical);
        // 本文の終わりは 40 + 320 = 360。
        assert!((end - 360.0).abs() < 0.5, "{end} (vertical={vertical})");
    }
}

#[test]
fn explicit_start_leaves_the_line_end_ragged() {
    for vertical in [false, true] {
        let gs = glyphs(
            &format!("<p>{TEXT}</p>"),
            "p { text-align: start }",
            vertical,
        );
        let end = first_line_end(&gs, vertical);
        assert!(end < 358.0, "{end} (vertical={vertical})");
    }
}

#[test]
fn pre_is_not_justified() {
    let gs = glyphs(&format!("<pre>{TEXT}</pre>"), "", false);
    let end = first_line_end(&gs, false);
    assert!(end < 358.0, "{end}");
}

#[test]
fn the_last_line_is_not_stretched() {
    let gs = glyphs(&format!("<p>{TEXT}</p>"), "", false);
    let row = gs.iter().map(|g| g.y).fold(f32::MIN, f32::max);
    let last: Vec<_> = gs.iter().filter(|g| (g.y - row).abs() < 0.5).collect();
    let end = last.iter().map(|g| g.x + g.cell_w).fold(f32::MIN, f32::max);
    assert!(end < 358.0, "{end}");
}

#[test]
fn right_to_left_last_line_stays_at_the_right_edge() {
    let gs = glyphs(&format!("<p dir=\"rtl\">{TEXT}</p>"), "", false);
    let row = gs.iter().map(|g| g.y).fold(f32::MIN, f32::max);
    let last: Vec<_> = gs.iter().filter(|g| (g.y - row).abs() < 0.5).collect();
    let end = last.iter().map(|g| g.x + g.cell_w).fold(f32::MIN, f32::max);
    assert!((end - 360.0).abs() < 0.5, "{end}");
}
