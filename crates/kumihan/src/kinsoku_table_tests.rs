//! 行頭禁則の表に、連続する感嘆符・疑問符、くり返しの記号、ハイフン類が入っていることのテスト。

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

/// 16 字目に `c` が来る行で、`c` が行の先頭に来ていないか（前の字が一緒に次の行へ送られたか）。
fn kept_off_the_line_head(c: char, css: &str, vertical: bool) -> bool {
    let body = format!("<p>{}{c}いう</p>", "あ".repeat(15));
    let gs = glyphs(&body, &format!("p {{ text-indent: 0 }} {css}"), vertical);
    let g = gs.iter().find(|g| g.ch == c).expect("字が組まれている");
    let along = if vertical { g.y } else { g.x };
    along > 40.5
}

const ADDED: [char; 9] = [
    '\u{203c}', '\u{2047}', '\u{2048}', '\u{2049}', '〃', 'ゟ', '\u{2010}', '\u{2013}', '\u{30a0}',
];

#[test]
fn added_characters_do_not_start_a_line() {
    for vertical in [false, true] {
        for c in ADDED {
            assert!(
                kept_off_the_line_head(c, "", vertical),
                "U+{:04X} (vertical={vertical})",
                c as u32
            );
        }
    }
}

#[test]
fn exclamation_pairs_stay_off_the_head_in_loose_mode() {
    for c in ['\u{203c}', '\u{2047}', '\u{2048}', '\u{2049}'] {
        assert!(
            kept_off_the_line_head(c, "p { line-break: loose }", false),
            "U+{:04X}",
            c as u32
        );
    }
}

#[test]
fn ordinary_characters_may_start_a_line() {
    // 表が広がり過ぎていないことの確かめ。
    assert!(!kept_off_the_line_head('う', "", false));
}
