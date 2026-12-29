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
        .into_vec()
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

/// 折り返す所の全角の空白は、CSS の行末の空白と同じく行の外へ出し、次の行の頭に置かない。
#[test]
fn a_space_that_overflows_a_line_does_not_head_the_next_one() {
    let (a, i) = ("あ".repeat(10), "い".repeat(5));
    for spaces in ["\u{3000}", "\u{3000}\u{3000}\u{3000}"] {
        for vertical in [false, true] {
            let body = format!("<p>{a}{spaces}{i}</p>");
            assert_eq!(
                starts("p { text-indent: 0 }", &body, vertical),
                [0, 0],
                "{vertical}"
            );
        }
    }
}

/// 行の外へ出す空白の後ろが改行や段落の終わりなら、行は増えない。
#[test]
fn a_space_that_overflows_before_a_break_adds_no_line() {
    let a = "あ".repeat(10);
    for vertical in [false, true] {
        for spaces in ["\u{3000}", "\u{3000}\u{3000}"] {
            let end = format!("<p>{a}{spaces}</p><p>いい</p>");
            let br = format!("<p>{a}{spaces}<br/>いい</p>");
            let plain = format!("<p>{a}</p><p>いい</p>");
            let expected = rows("p { text-indent: 0 }", &plain, vertical);
            for body in [end, br] {
                assert_eq!(
                    rows("p { text-indent: 0 }", &body, vertical),
                    expected,
                    "{vertical}: {body}"
                );
            }
        }
    }
}

/// 両端揃えの行は、行の末の空白を数えず、最後の字が行の端に届く。
#[test]
fn a_justified_line_ends_with_its_last_character_before_a_space() {
    // 9 字と空白で行が埋まり、次の字から折り返す。
    let body = format!("<p>{}\u{3000}{}</p>", "あ".repeat(9), "い".repeat(5));
    for vertical in [false, true] {
        let items = lay("p { text-indent: 0; text-align: justify }", &body, vertical);
        let last = items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'あ' => Some(if vertical { g.y } else { g.x }),
                _ => None,
            })
            .fold(f32::MIN, f32::max);
        assert!(
            (last - MARGIN - 9.0 * SIZE).abs() < 1.0,
            "{vertical}: {last}"
        );
    }
}

/// 行の外へ出す空白が長く続いても、1 つずつ 1 回読むだけで終わる。
#[test]
fn many_spaces_at_a_wrap_are_read_once() {
    let body = format!(
        "<p>{}{}いい</p>",
        "あ".repeat(10),
        "\u{3000}".repeat(20_000)
    );
    for vertical in [false, true] {
        crate::layout::SPACE_LOOKAHEAD_WORK.with(|c| c.set(0));
        assert_eq!(starts("p { text-indent: 0 }", &body, vertical), [0, 0]);
        let work = crate::layout::SPACE_LOOKAHEAD_WORK.with(std::cell::Cell::get);
        assert!(work <= 40_000, "{vertical}: {work}");
    }
    // 後ろが行の頭に置けない字なら、空白は行の外へ出さずに次の行へ送る。その場合も、並びの
    // 終わりを調べるのは行の数によらない。
    let body = format!("<p>{}{}。</p>", "あ".repeat(10), "\u{3000}".repeat(2_000));
    for vertical in [false, true] {
        crate::layout::SPACE_LOOKAHEAD_WORK.with(|c| c.set(0));
        starts("p { text-indent: 0 }", &body, vertical);
        let work = crate::layout::SPACE_LOOKAHEAD_WORK.with(std::cell::Cell::get);
        assert!(work <= 6_000, "{vertical}: {work}");
    }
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

/// 下線と背景の付いた全角の空白（記入欄）は、折り返す行の末に収まった分をそのまま描く。
/// 入らない分は行の外へ出し、幅を持たない。
#[test]
fn an_underlined_space_at_the_end_of_a_line_keeps_its_underline() {
    for style in ["text-decoration: underline", "background-color: #ff0000"] {
        let css = format!("p {{ text-indent: 0 }} span {{ {style} }}");
        // 6 字の後ろの空白は、4 字分が行に収まる。
        for (align, start) in [
            ("left", 0.0),
            ("justify", 4.0),
            ("right", 4.0),
            ("center", 2.0),
        ] {
            let body = format!(
                "<p style=\"text-align:{align}\">{}<span>{}</span>いい</p>",
                "あ".repeat(6),
                "\u{3000}".repeat(10)
            );
            let (mut left, mut width) = (f32::MAX, 0.0);
            for item in &lay(&css, &body, false) {
                if let DisplayItem::Rect(r) = item {
                    left = left.min(r.rect.x);
                    width += r.rect.width;
                }
            }
            assert!((width - 4.0 * SIZE).abs() < 1.0, "{style} {align}: {width}");
            // 揃える幅は空白を数えないので、両端揃えと右寄せの行は空白が行の端の外へ出る。
            let expected = MARGIN + (6.0 + start) * SIZE;
            assert!((left - expected).abs() < 1.0, "{style} {align}: {left}");
        }
    }
}
