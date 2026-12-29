//! `text-indent` と `hanging-punctuation: first` の、行の頭の位置のテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::layout::RunShared;
use crate::{Engine, LayoutSettings};

const SIZE: f32 = 20.0;
const MARGIN: f32 = 50.0;

/// 行ごとの、行の始まりの位置（横書きは左、縦書きは上）を、余白からの字の数で返す。
fn starts(css: &str, body: &str, vertical: bool) -> Vec<i32> {
    lines(css, body, vertical)
        .iter()
        .map(|start| (start / SIZE).round() as i32)
        .collect()
}

/// 行ごとの、いちばん手前の字の位置（横書きは左、縦書きは上）を、余白からの px で返す。
fn lines(css: &str, body: &str, vertical: bool) -> Vec<f32> {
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
    let page = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    let mut lines: Vec<(i32, f32)> = Vec::new();
    for item in &page.items {
        let DisplayItem::Glyph(g) = item else {
            continue;
        };
        let (across, along) = if vertical { (g.x, g.y) } else { (g.y, g.x) };
        let across = across.round() as i32;
        match lines.iter_mut().find(|(at, _)| *at == across) {
            Some((_, start)) => *start = start.min(along),
            None => lines.push((across, along)),
        }
    }
    lines.iter().map(|&(_, start)| start - MARGIN).collect()
}

/// 1 行に 10 字、字下げの行には 8 字入る。27 字は、1 行目だけ下げると 3 行、残りを下げると 4 行。
fn long() -> String {
    format!("<p>{}</p>", "あ".repeat(27))
}

/// 短い行 2 つを強制改行で分けた後に、折り返す長い行。
fn broken() -> String {
    format!("<p>ああ<br/>いい<br/>{}</p>", "う".repeat(12))
}

#[test]
fn hanging_indents_the_wrapped_lines() {
    for vertical in [false, true] {
        assert_eq!(
            starts("p { text-indent: 2em }", &long(), vertical),
            [2, 0, 0]
        );
        assert_eq!(
            starts("p { text-indent: 2em hanging }", &long(), vertical),
            [0, 2, 2, 2]
        );
    }
}

#[test]
fn each_line_indents_after_forced_breaks_only() {
    assert_eq!(
        starts("p { text-indent: 2em }", &broken(), false),
        [2, 0, 0, 0]
    );
    assert_eq!(
        starts("p { text-indent: each-line 2em }", &broken(), false),
        [2, 2, 2, 0]
    );
    assert_eq!(
        starts("p { text-indent: 2em hanging each-line }", &broken(), false),
        [0, 0, 0, 2]
    );
}

#[test]
fn the_words_are_inherited_with_the_length() {
    let css = "div { text-indent: 2em hanging } p { text-indent: inherit }";
    let body = format!("<div>{}</div>", long());
    assert_eq!(starts(css, &body, false), [0, 2, 2, 2]);
    // 子が長さだけを書けば、語は残らない。
    let css = "div { text-indent: 2em hanging } p { text-indent: 2em }";
    assert_eq!(starts(css, &body, false), [2, 0, 0]);
}

#[test]
fn an_unreadable_value_is_ignored() {
    for value in ["2em bogus", "hanging", "2em 1em", "2em hanging hanging"] {
        let css = format!("p {{ text-indent: {value} }}");
        // 指定が無いときの段落の字下げは 1 字。
        assert_eq!(starts(&css, &long(), false), [1, 0, 0], "{value}");
    }
}

#[test]
fn a_percentage_is_taken_from_the_line_length() {
    for vertical in [false, true] {
        // 行の長さは 10 字。2 割は 2 字。
        assert_eq!(
            starts("p { text-indent: 20% }", &long(), vertical),
            [2, 0, 0]
        );
        assert_eq!(
            starts("p { text-indent: 20% hanging }", &long(), vertical),
            [0, 2, 2, 2]
        );
    }
}

#[test]
fn a_percentage_is_inherited_as_a_percentage() {
    // 子の行は半分の 5 字なので、2 割は 1 字になる。
    let css = "div { text-indent: 20% } p { margin-left: 100px }";
    let body = "<div><p>ああああああ</p></div>";
    assert_eq!(starts(css, body, false), [6, 5]);
}

const FIRST: &str = "p { text-indent: 0; hanging-punctuation: first }";

#[test]
fn an_opening_bracket_hangs_out_of_the_first_line() {
    let body = format!("<p>「{}</p><p>「ああ</p>", "あ".repeat(12));
    for vertical in [false, true] {
        assert_eq!(starts("p { text-indent: 0 }", &body, vertical), [0, 0, 0]);
        // 折り返した行は出さない。次の段落の最初の行は出す。
        assert_eq!(starts(FIRST, &body, vertical), [-1, 0, -1]);
    }
    // 出した分、最初の行に入る字が 1 つ増える。
    let body = format!("<p>「{}</p>", "あ".repeat(10));
    assert_eq!(starts(FIRST, &body, false), [-1]);
}

#[test]
fn the_bracket_hangs_from_the_indented_position() {
    let body = "<p>「ああ</p>";
    let css = "p { text-indent: 2em; hanging-punctuation: first }";
    assert_eq!(starts(css, body, false), [1]);
    let css = "p { text-indent: 2em hanging; hanging-punctuation: first }";
    assert_eq!(starts(css, body, false), [-1]);
}

#[test]
fn a_narrowed_bracket_hangs_by_its_narrowed_width() {
    // 始め括弧どうしは、前の括弧の送りが半分になる。
    assert_eq!(lines(FIRST, "<p>「「ああ</p>", false)[0], -SIZE / 2.0);
}

#[test]
fn a_bracket_with_ruby_hangs_and_a_first_letter_does_not() {
    let ruby = "<p><ruby>「<rt>あ</rt></ruby>ああ</p>";
    assert_eq!(starts(FIRST, ruby, false).last(), Some(&-1));
    let css = "p { text-indent: 0; hanging-punctuation: first } p::first-letter { color: red }";
    assert_eq!(starts(css, "<p>「ああ</p>", false), [0]);
    let css = "p { text-indent: 0; hanging-punctuation: first; initial-letter: 2 }";
    assert!(starts(css, "<p>「ああ</p>", false)
        .iter()
        .all(|&at| at >= 0));
}

#[test]
fn a_bracket_in_a_table_cell_hangs() {
    let body = "<table><tr><td><p>「ああ</p></td></tr></table>";
    let without = starts("p { text-indent: 0 }", body, false);
    // セルの中は、セルの要素の値（親から継いだ値）に従う。
    let with = starts(
        "table { hanging-punctuation: first } p { text-indent: 0 }",
        body,
        false,
    );
    assert_eq!(with, [without[0] - 1]);
}

#[test]
fn the_end_keywords_do_not_hang_the_start() {
    let body = "<p>「ああ</p>";
    for value in [
        "last",
        "allow-end",
        "force-end",
        "none",
        "first bogus",
        "first first",
    ] {
        let css = format!("p {{ text-indent: 0; hanging-punctuation: {value} }}");
        assert_eq!(starts(&css, body, false), [0], "{value}");
    }
    let css = "p { text-indent: 0; hanging-punctuation: first allow-end last }";
    assert_eq!(starts(css, body, false), [-1]);
}

#[test]
fn only_brackets_and_quotes_hang() {
    for vertical in [false, true] {
        // 行頭の全角の空白は、字下げに使う本がある。
        // 出さないので、縦書きでは空白の後の括弧が 1 字分下がった所にある。横書きは空白の字形も
        // 数えるので、行の始まりは空白の字形の所になる。
        let expected = i32::from(vertical);
        assert_eq!(
            starts(FIRST, "<p>\u{3000}「ああ</p>", vertical)[0],
            expected
        );
    }
    for open in ['“', '"', '\''] {
        let body = format!("<p>{open}ああ</p>");
        assert!(lines(FIRST, &body, false)[0] < 0.0, "{open}");
    }
}

/// 段落の途中に罫がある形。罫の後の続きは、ブロックの最初の行ではない。
fn split_by_rule() -> String {
    format!("<p>{}<hr/>{}</p>", "あ".repeat(12), "い".repeat(12))
}

#[test]
fn the_text_after_a_rule_in_a_paragraph_does_not_indent_again() {
    let css = |indent: &str| format!("p {{ text-indent: {indent} }}");
    assert_eq!(starts(&css("10%"), &split_by_rule(), false), [1, 0, 0, 0]);
    assert_eq!(
        starts(&css("2em hanging"), &split_by_rule(), false),
        [0, 2, 2, 2]
    );
    assert_eq!(
        starts(&css("2em each-line"), &split_by_rule(), false),
        [2, 0, 0, 0]
    );
}

#[test]
fn each_paragraph_of_a_cell_starts_a_block() {
    let body = "<table><tr><td><p>「ああ</p><p>「いい</p></td></tr></table>";
    let plain = starts("p { text-indent: 0 }", body, false);
    let first = starts(
        "table { hanging-punctuation: first } p { text-indent: 0 }",
        body,
        false,
    );
    assert_eq!(first, plain.iter().map(|at| at - 1).collect::<Vec<_>>());
    // セルが割合を継ぎ、段落が長さの字下げを持つとき、どの段落にも両方が効く。
    let body = format!(
        "<table><tr><td><p>{0}</p><p>{0}</p></td></tr></table>",
        "あ".repeat(15)
    );
    let both = starts(
        "table { text-indent: 10% } p { text-indent: 1em }",
        &body,
        false,
    );
    assert_eq!(both.len(), 4, "{both:?}");
    assert_eq!(both[..2], both[2..], "{both:?}");
    assert!(both[0] > both[1], "{both:?}");
}

#[test]
fn a_percentage_inside_calc_follows_the_line_length() {
    // 行の長さ 200px。10% は 20px、足す 1em は 20px。
    let css = "p { text-indent: calc(10% + 1em) }";
    assert_eq!(starts(css, &long(), false), [2, 0, 0]);
    let css = "p { text-indent: calc(20% - 1em) hanging }";
    assert_eq!(starts(css, &long(), false), [0, 1, 1]);
    let css = "p { text-indent: calc(-1% - 1em) }";
    let first = lines(css, &long(), false)[0];
    assert!((first + 22.0).abs() < 0.3, "{first}");
}

#[test]
fn the_continuation_takes_the_indent_of_the_element_that_breaks_the_lines() {
    let text = format!("<p>{}<hr/>{}</p>", "あ".repeat(12), "い".repeat(12));
    // セルの行分けはセルの要素の値を使う。段落だけの `hanging` は持たないので、続きに字下げを足さない。
    let body = format!("<table><tr><td>{text}</td></tr></table>");
    let css = "p { text-indent: 2em hanging } td { border: 1px solid }";
    let cell = starts(css, &body, false);
    assert_eq!(cell[cell.len() - 2..], [0, 0], "{cell:?}");
    // flex の項目の中も、項目の値で行を分ける。
    let body = format!("<div style=\"display:flex\"><div>{text}</div></div>");
    let item = starts("p { text-indent: 2em hanging }", &body, false);
    assert_eq!(item[item.len() - 2..], [0, 0], "{item:?}");
}

/// 紙の版面の、段落の後ろに回す箱の中の行の始まり。箱のいちばん手前の行からの差を px で返す。
fn box_lines(css: &str) -> Vec<f32> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!(
                "<html><body><p>あ<span style=\"position:absolute;top:100px;left:0;width:200px\">\
                 {}</span></p></body></html>",
                "い".repeat(27)
            )
            .into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("p {{ margin: 0 }} {css}"),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(0.0),
        font_size: SIZE,
        ..LayoutSettings::default()
    };
    let mut fs = crate::fonts::FontSystem::new();
    fs.db_mut()
        .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
    let shared = RunShared::for_call(None, Default::default()).on_paper();
    let chapter = crate::layout::layout_chapter_of(
        &mut fs,
        &book,
        0,
        &settings,
        &Default::default(),
        false,
        &shared,
    );
    let mut rows: Vec<(i32, f32)> = Vec::new();
    for item in &chapter.pages[0].items {
        let DisplayItem::Glyph(g) = item else {
            continue;
        };
        if g.ch != 'い' {
            continue;
        }
        let across = g.y.round() as i32;
        match rows.iter_mut().find(|(at, _)| *at == across) {
            Some((_, start)) => *start = start.min(g.x),
            None => rows.push((across, g.x)),
        }
    }
    rows.sort_by_key(|&(at, _)| at);
    let edge = rows.iter().map(|&(_, x)| x).fold(f32::MAX, f32::min);
    rows.iter().map(|&(_, x)| x - edge).collect()
}

#[test]
fn a_box_taken_out_of_the_paragraph_does_not_take_the_length_of_its_indent() {
    let rows = box_lines("p { text-indent: 2em hanging }");
    assert!(rows.len() > 2 && rows.iter().all(|&x| x == 0.0), "{rows:?}");
}

#[test]
fn the_continuation_of_a_paragraph_in_a_cell_is_not_its_first_line() {
    // セルの中の画像は行内に置くので、区間が分かれるのは罫だけ。
    let body = format!(
        "<table><tr><td><p>{}<hr/>{}</p></td></tr></table>",
        "あ".repeat(12),
        "い".repeat(12)
    );
    for vertical in [false, true] {
        for (indent, expected) in [
            ("2em hanging", [0, 2, 2, 2]),
            ("2em each-line", [2, 0, 0, 0]),
            ("10%", [1, 0, 0, 0]),
        ] {
            let css = format!("td {{ text-indent: {indent} }} p {{ text-indent: inherit }}");
            assert_eq!(
                starts(&css, &body, vertical),
                expected,
                "{vertical} {indent}"
            );
        }
    }
    // 出し括弧も、続きの区間の頭には出さない。
    let body = "<table><tr><td><p>「ああ<hr/>「いい</p></td></tr></table>";
    let first = starts("td { hanging-punctuation: first }", body, false);
    assert!(first[0] < first[1], "{first:?}");
}
