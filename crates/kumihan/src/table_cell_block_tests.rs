//! 表の組み方の確かめ。

use crate::book::{BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 組んだ字。`(字, 本文の位置, 横, 縦, 印か)`。
type Placed = (char, u32, f32, f32, bool);

fn book(body: &str, css: &str, vertical: bool) -> crate::Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        css_files: vec![("s.css".to_string(), css.to_string())],
        vertical,
        ..Default::default()
    }
    .into_book()
}

/// 横組みは `(行の始まりからの位置, 行の重なる位置)` が `(x, y)`、縦組みは `(y, -x)`。
fn lay(body: &str, css: &str, vertical: bool) -> Vec<Placed> {
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(40.0),
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book(body, css, vertical))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    assert_eq!(pages.len(), 1);
    pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if !g.ch.is_whitespace() => {
                let (along, across) = if vertical { (g.y, -g.x) } else { (g.x, g.y) };
                Some((g.ch, g.char_offset, along, across, g.annotation()))
            }
            _ => None,
        })
        .collect()
}

fn find(glyphs: &[Placed], c: char) -> (f32, f32) {
    glyphs
        .iter()
        .find(|g| g.0 == c)
        .map(|g| (g.2, g.3))
        .unwrap_or_else(|| panic!("{c} が無い"))
}

#[test]
fn a_column_counts_the_space_between_scripts_and_the_indent() {
    for vertical in [false, true] {
        // 和欧の間の自動の空き。
        let glyphs = lay("<table><tr><td>あAB</td></tr></table>", "", vertical);
        assert!(
            (find(&glyphs, 'あ').1 - find(&glyphs, 'B').1).abs() < 8.0,
            "{vertical} {glyphs:?}"
        );
        // 字下げ。
        let glyphs = lay(
            "<table><tr><td>あいう</td></tr></table>",
            "table{text-indent:2em}",
            vertical,
        );
        assert!(
            (find(&glyphs, 'あ').1 - find(&glyphs, 'う').1).abs() < 8.0,
            "{vertical} {glyphs:?}"
        );
    }
}
