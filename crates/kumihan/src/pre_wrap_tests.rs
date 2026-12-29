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
                xhtml: format!("<html><body>{body}</body></html>").into(),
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

/// `pre` の中の字 `ch` の、行の始まりからの位置。
fn x_of(body: &str, css: &str, ch: char) -> f32 {
    glyphs(body, css)
        .iter()
        .find(|g| g.ch == ch)
        .expect("字がある")
        .x
}

#[test]
fn a_tab_stop_is_counted_from_the_start_of_each_line() {
    let stop = x_of("<pre>\tx</pre>", "", 'x');
    for body in [
        "<pre>あ\tx</pre>",
        "<pre>abc<br/>\tx</pre>",
        "<pre>abc\n\tx</pre>",
        "<pre><ruby>ab<rt>r</rt></ruby>\tx</pre>",
    ] {
        assert!((x_of(body, "", 'x') - stop).abs() < 0.5, "{body}");
    }
    let none = x_of("<pre>a\tx</pre>", "pre { tab-size: 0 }", 'x');
    assert!((none - x_of("<pre>ax</pre>", "", 'x')).abs() < 0.5);
    // 大きすぎる値でも組める。
    assert!(!glyphs("<pre>a\tx</pre>", "pre { tab-size: 1000000 }").is_empty());
}

#[test]
fn a_wrapped_pre_wrap_line_does_not_start_with_the_break_space() {
    let body = format!("<div>{}</div>", "word ".repeat(40));
    let css = "div { white-space: pre-wrap }";
    let shown = glyphs(&body, css);
    let left = shown[0].x;
    for g in shown.iter().filter(|g| (g.x - left).abs() < 0.5) {
        assert_ne!(g.ch, ' ');
    }
}

/// 行に入らない半角の空白の並びは、次の行の頭に置かない。
#[test]
fn spaces_past_the_end_of_a_wrapped_pre_wrap_line_do_not_start_the_next_line() {
    let body = format!("<p>{}{}いいい</p>", "あ".repeat(14), " ".repeat(30));
    let gs = glyphs(&body, "p { white-space: pre-wrap; text-indent: 0 }");
    let first = gs.iter().find(|g| g.ch == 'い').expect("字がある");
    assert!((first.x - gs[0].x).abs() < 0.5, "{}", first.x);
}

/// `pre-wrap` でも、行に入らない全角の空白は行の外へ出る。
#[test]
fn an_ideographic_space_hangs_in_pre_wrap() {
    for (vertical, chars) in [(false, 16), (true, 26)] {
        let body = format!(
            "<p>{}{}いいい</p>",
            "あ".repeat(chars),
            "\u{3000}".repeat(3)
        );
        let gs = glyphs_in(
            &body,
            "p { white-space: pre-wrap; text-indent: 0 }",
            vertical,
        );
        let first = gs.iter().find(|g| g.ch == 'い').expect("字がある");
        let head = if vertical {
            first.y - gs[0].y
        } else {
            first.x - gs[0].x
        };
        assert!(head.abs() < 0.5, "{vertical}: {head}");
    }
}
