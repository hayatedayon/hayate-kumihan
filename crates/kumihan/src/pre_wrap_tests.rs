//! `pre` の長い行が、箱の端で切れずに折り返されることのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

fn glyphs(body: &str, css: &str) -> Vec<GlyphPlacement> {
    glyphs_in(body, css, false)
}

fn glyphs_in(body: &str, css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = BookParts {
        vertical,
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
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

/// 本文の幅は 400 - 80 = 320 px。字 20 px の等幅でない字体でも、収まるはず。
const LONG: &str =
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn long_word_in_pre_wraps_inside_the_box() {
    let gs = glyphs(&format!("<pre>{LONG}</pre>"), "");
    assert_eq!(gs.len(), LONG.len());
    let right = gs.iter().map(|g| g.x + g.cell_w).fold(0.0f32, f32::max);
    assert!(right <= 360.5, "{right}");
    let rows: std::collections::BTreeSet<i32> = gs.iter().map(|g| g.y as i32).collect();
    assert!(rows.len() >= 3, "{rows:?}");
    // 字の順序は変わらない。
    assert!(gs.windows(2).all(|w| w[0].char_offset < w[1].char_offset));
}

#[test]
fn long_word_in_vertical_pre_wraps_inside_the_box() {
    let gs = glyphs_in(&format!("<pre>{LONG}</pre>"), "", true);
    let bottom = gs.iter().map(|g| g.y + g.cell_h).fold(0.0f32, f32::max);
    assert!(bottom <= 560.5, "{bottom}");
    let cols: std::collections::BTreeSet<i32> = gs.iter().map(|g| g.x as i32).collect();
    assert!(cols.len() >= 2, "{cols:?}");
}

#[test]
fn pre_still_wraps_at_spaces() {
    let words = "word ".repeat(30);
    let gs = glyphs(&format!("<pre>{words}</pre>"), "");
    let right = gs.iter().map(|g| g.x + g.cell_w).fold(0.0f32, f32::max);
    assert!(right <= 360.5, "{right}");
    // 語の途中では切れない: 行の先頭の字は `w` か空白。
    let mut rows: std::collections::BTreeMap<i32, Vec<&GlyphPlacement>> = Default::default();
    for g in &gs {
        rows.entry(g.y as i32).or_default().push(g);
    }
    for row in rows.values() {
        let first = row.iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        assert!(first.ch == 'w' || first.ch == ' ', "{}", first.ch);
    }
}

/// 行内と改行とタブが大量に並ぶ段落でも、時間が行内の数に比例すること。
#[test]
fn a_long_pre_wrap_paragraph_of_inlines_is_laid_out_in_linear_time() {
    crate::test_scaling::assert_not_quadratic("pre-wrap", 2_000, |n| {
        let body = format!(
            "<p style=\"white-space: pre-wrap\">{}</p>",
            "<b>x\t</b>y\n".repeat(n)
        );
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>"),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_book();
        let start = crate::test_scaling::Stopwatch::start();
        Engine::new()
            .session(book)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        start.elapsed()
    });
}
