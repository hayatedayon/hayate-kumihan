//! 行の頭の全角の空白が、縦書きでも横書きと同じだけ空くことのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

const SIZE: f32 = 20.0;
const MARGIN: f32 = 50.0;

/// 組んだ 1 ページ目の項目。
fn lay(css: &str, body: &str, vertical: bool) -> Vec<DisplayItem> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: format!("p {{ margin: 0 }} {css}"),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 300.0,
        page_height: 300.0,
        margin: Some(MARGIN),
        font_size: SIZE,
        ..LayoutSettings::default()
    };
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0)
        .items
}

/// 全角の空白でない字の、行ごとの（行の位置、行の始まりの側の端）。行の位置は組み方向に直交する。
fn rows(css: &str, body: &str, vertical: bool) -> Vec<(f32, f32)> {
    let mut rows: Vec<(f32, f32)> = Vec::new();
    for item in &lay(css, body, vertical) {
        let DisplayItem::Glyph(g) = item else {
            continue;
        };
        if g.ch == '\u{3000}' {
            continue;
        }
        let (across, along) = if vertical { (g.x, g.y) } else { (g.y, g.x) };
        match rows.iter_mut().find(|(at, _)| (*at - across).abs() < 1.0) {
            Some((_, start)) => *start = start.min(along),
            None => rows.push((across, along)),
        }
    }
    rows
}

/// 行の始まりの位置を、余白からの字の数の 10 倍で返す。
fn starts(css: &str, body: &str, vertical: bool) -> Vec<i32> {
    rows(css, body, vertical)
        .iter()
        .map(|&(_, start)| ((start - MARGIN) / SIZE * 10.0).round() as i32)
        .collect()
}

fn same_as_horizontal(body: &str, head: &str) {
    for indent in ["0", "1em"] {
        let css = format!("p {{ text-indent: {indent} }} {head}");
        assert_eq!(
            starts(&css, body, true),
            starts(&css, body, false),
            "{indent}: {body}"
        );
    }
}

#[test]
fn a_space_at_the_head_of_a_paragraph_or_after_a_break_stays() {
    same_as_horizontal("<p>\u{3000}ああ</p>", "");
    same_as_horizontal("<p>ああ<br/>\u{3000}いい</p>", "");
    same_as_horizontal("<p>ああ<hr/>\u{3000}いい</p>", "");
    same_as_horizontal("<p><span>\u{3000}</span>ああ</p>", "");
    same_as_horizontal("<p>\u{3000}\u{3000}ああ</p>", "");
    same_as_horizontal("<p>\u{3000}「ああ」</p>", "");
    same_as_horizontal("<p style=\"text-align:center\">\u{3000}ああ</p>", "");
    assert_eq!(
        starts("p { text-indent: 0 }", "<p>\u{3000}ああ</p>", true),
        [10]
    );
}

/// 折り返しで行末に回る空白の扱いは今までと同じ。縦書きは行末で捨て、次の行は頭から組む。
/// 横書きは字形を次の行の頭へ送る。
#[test]
fn a_space_that_overflows_a_line_is_dropped_as_before() {
    let body = format!("<p>{}\u{3000}{}</p>", "あ".repeat(10), "い".repeat(5));
    assert_eq!(starts("p { text-indent: 0 }", &body, true), [0, 0]);
}

#[test]
fn a_space_beside_a_float_stays() {
    let body = "<div style=\"float:left;width:4em;height:4em\">浮</div>\
                <p>\u{3000}ああ<br/>\u{3000}いい</p>";
    same_as_horizontal(body, "");
}

#[test]
fn a_space_before_tate_chu_yoko_stays() {
    // 縦中横は 1 字分の枠に入るので、次の「あ」は空白と枠の 2 字分下がる。
    for (indent, ems) in [("0", 2.0), ("1em", 3.0)] {
        let css = format!("p {{ text-indent: {indent} }}");
        let page = lay(&css, "<p>\u{3000}12ああ</p>", true);
        let first = page
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'あ' => Some(g.y),
                _ => None,
            })
            .fold(f32::MAX, f32::min);
        assert!(
            (first - MARGIN - ems * SIZE).abs() < 1.0,
            "{indent}: {first}"
        );
    }
}

#[test]
fn a_paragraph_of_a_space_only_is_one_blank_line() {
    let body = "<p>ああ</p><p>\u{3000}</p><p>いい</p>";
    // 空白だけの段落は 1 行の空き。行の送りは向きで違うので、空きの無い本との比で比べる。
    let step = |body: &str, vertical| {
        let rows = rows("p { text-indent: 0 }", body, vertical);
        (rows[1].0 - rows[0].0).abs()
    };
    let plain = "<p>ああ</p><p>いい</p>";
    for vertical in [false, true] {
        let ratio = step(body, vertical) / step(plain, vertical);
        assert!((ratio - 2.0).abs() < 0.1, "{vertical}: {ratio}");
    }
}
