//! 表の組み方（セルの揃え）のテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

fn page(css: &str, body: &str, vertical: bool) -> Page {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        vertical,
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let mut session = Engine::new().session(book).unwrap();
    session.layout(&settings).unwrap().pages.remove(0)
}

/// 行の向きに測った字の位置。
fn inline_pos(page: &Page, ch: char, vertical: bool) -> f32 {
    let g = page
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) if g.ch == ch => Some(g),
            _ => None,
        })
        .unwrap();
    if vertical {
        g.y
    } else {
        g.x
    }
}

/// 1 行目が列の幅を決め、2 行目の `x` の位置を返す。
fn second_row_x(css: &str, second: &str, vertical: bool) -> f32 {
    let body = format!("<table><tr><td>あいうえおかきくけこ</td></tr>{second}</table>");
    inline_pos(&page(css, &body, vertical), 'x', vertical)
}

#[test]
fn cells_follow_text_align() {
    for vertical in [false, true] {
        let x = |css: &str, row: &str| second_row_x(css, row, vertical);
        let start = x("", "<tr><td>x</td></tr>");
        let center = x("td { text-align: center }", "<tr><td>x</td></tr>");
        let end = x("td { text-align: right }", "<tr><td>x</td></tr>");
        assert!(center > start + 50.0, "{vertical}: {start} {center}");
        assert!(end > center + 50.0, "{vertical}: {center} {end}");
        // 表や行の指定は継ぐ。
        let inherited = x("tr { text-align: center }", "<tr><td>x</td></tr>");
        assert_eq!(inherited, center, "{vertical}");
    }
}

#[test]
fn header_cells_are_centered_unless_an_alignment_is_inherited_or_declared() {
    for vertical in [false, true] {
        let x = |css: &str, row: &str| second_row_x(css, row, vertical);
        let th = "<tr><th>x</th></tr>";
        let center = x("th, td { text-align: center; font-weight: bold }", th);
        assert_eq!(x("", th), center, "{vertical}");
        let start = x("th { text-align: start }", th);
        assert!(start < center - 50.0, "{vertical}: {start} {center}");
        let end = x("tr { text-align: right }", th);
        assert!(end > center + 50.0, "{vertical}: {center} {end}");
    }
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// `color` で塗った四角の (x, y, 幅, 高さ)。
fn rects(page: &Page, color: [u8; 4]) -> Vec<(f32, f32, f32, f32)> {
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Rect(r) if <[u8; 4]>::from(r.color) == color => {
                Some((r.rect.x, r.rect.y, r.rect.width, r.rect.height))
            }
            _ => None,
        })
        .collect()
}

/// 塗った四角が、横に長い線か縦に長い線か。
fn lines(page: &Page, color: [u8; 4]) -> (usize, usize) {
    let all = rects(page, color);
    let across = all.iter().filter(|r| r.2 > r.3).count();
    (across, all.len() - across)
}

const TWO_BY_TWO: &str =
    "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>";
/// 列の幅が中身で決まる（字の 2 個分の下限より長い）表。
const LONG_CELLS: &str = "<table><tr><td>aあああ</td><td>bいいい</td></tr></table>";

#[test]
fn a_bottom_border_draws_only_the_bottom() {
    for css in [
        "td { border-bottom: 2px solid #f00 }",
        "table { border-collapse: collapse } td { border-bottom: 2px solid #f00 }",
    ] {
        let page = page(css, TWO_BY_TWO, false);
        let (across, down) = lines(&page, RED);
        assert!(across >= 2 && down == 0, "{css}: {across} {down}");
    }
}

#[test]
fn row_borders_apply_only_when_collapsed() {
    let css = "tr { border-bottom: 2px solid #f00 }";
    assert_eq!(rects(&page(css, TWO_BY_TWO, false), RED), []);
    let collapsed = format!("table {{ border-collapse: collapse }} {css}");
    let (across, down) = lines(&page(&collapsed, TWO_BY_TWO, false), RED);
    assert!(across >= 1 && down == 0, "{across} {down}");
}

#[test]
fn table_borders_surround_the_table_not_the_cells() {
    let page = page("table { border-top: 2px solid #f00 }", TWO_BY_TWO, false);
    assert_eq!(lines(&page, RED), (1, 0));
}

#[test]
fn collapsed_neighbours_share_one_line() {
    let page = page(
        "table { border-collapse: collapse } td { border: 2px solid #f00 }",
        TWO_BY_TWO,
        false,
    );
    // 横の 3 本は端から端まで 1 本。縦の 3 本は、行ごとに 1 本。
    assert_eq!(lines(&page, RED), (3, 6));
}

#[test]
fn the_wider_border_wins_the_shared_line() {
    let page = page(
        "table { border-collapse: collapse } td { border: 1px solid #f00 } .w { border: 4px solid #00f }",
        "<table><tr><td>a</td><td class=\"w\">b</td></tr></table>",
        false,
    );
    let shared: Vec<_> = rects(&page, BLUE)
        .into_iter()
        .filter(|r| r.3 > r.2)
        .collect();
    assert_eq!(shared.len(), 2, "{shared:?}");
    assert_eq!(lines(&page, RED).1, 1);
}

#[test]
fn borders_take_room_around_the_text() {
    for vertical in [false, true] {
        for collapse in ["separate", "collapse"] {
            let at = |width: u32| {
                let css = format!(
                    "table {{ border-collapse: {collapse} }} td {{ border: {width}px solid #f00 }}"
                );
                let p = page(&css, LONG_CELLS, vertical);
                (inline_pos(&p, 'a', vertical), inline_pos(&p, 'b', vertical))
            };
            let (a1, b1) = at(1);
            let (a9, b9) = at(9);
            assert!(
                (a9 - a1 - 8.0).abs() < 0.5,
                "{vertical} {collapse}: {a1} {a9}"
            );
            let grown = if collapse == "collapse" { 16.0 } else { 24.0 };
            assert!(
                (b9 - b1 - grown).abs() < 0.5,
                "{vertical} {collapse}: {b1} {b9}"
            );
        }
    }
}

#[test]
fn adjacent_tables_are_two_tables() {
    let css = "table { border: 2px solid #f00 }";
    let body =
        "<table><tr><td>a</td></tr></table><table><tr><td>bbbbbbbbbbbbbbbbbbbb</td></tr></table>";
    let tops: Vec<_> = rects(&page(css, body, false), RED)
        .into_iter()
        .filter(|r| r.2 > r.3)
        .collect();
    assert_eq!(tops.len(), 4, "{tops:?}");
    assert!(tops[0].2 < tops[2].2, "{tops:?}");
}

/// 行の指定は、行がセルの中の段落で始まっても、その行に付く。隣の表の行には付かない。
#[test]
fn a_row_that_begins_with_a_paragraph_keeps_its_own_style() {
    for vertical in [false, true] {
        let page = page(
            "p{margin:0}",
            "<table><tr style=\"background:#ff0000\"><td><p>a</p></td></tr></table>\
             <table><tr style=\"background:#0000ff\"><td><p>b</p></td></tr></table>",
            vertical,
        );
        assert_eq!(rects(&page, [255, 0, 0, 255]).len(), 1);
        assert_eq!(rects(&page, [0, 0, 255, 255]).len(), 1);
    }
}

#[test]
fn a_wrapper_border_surrounds_the_table_once() {
    let css = "div { border: 2px solid #f00 }";
    let body = format!("<div>{TWO_BY_TWO}</div>");
    assert_eq!(lines(&page(css, &body, false), RED), (2, 2));
}

#[test]
fn spans_longer_than_the_table_stop_at_the_last_row() {
    let page = page(
        "table { border-collapse: collapse } td { border: 1px solid #f00 }",
        "<table><tr><td rowspan=\"9\">a</td><td>b</td></tr><tr><td colspan=\"9\">c</td></tr></table>",
        false,
    );
    assert!(!rects(&page, RED).is_empty());
}

/// `rowspan` は行の集まりの終わりで切る。次の集まりの行は、最初の列から置く。
#[test]
fn row_spans_end_at_their_row_group() {
    for vertical in [false, true] {
        for span in ["0", "9"] {
            let body = format!(
                "<table><tbody><tr><td rowspan=\"{span}\">a</td><td>b</td></tr>\
                 <tr><td>c</td></tr></tbody><tbody><tr><td>d</td></tr></tbody></table>"
            );
            let page = page("", &body, vertical);
            let at = |ch| inline_pos(&page, ch, vertical);
            assert_eq!(at('c'), at('b'), "{span} {vertical}");
            assert_eq!(at('d'), at('a'), "{span} {vertical}");
        }
    }
}

#[test]
fn a_declared_zero_padding_is_kept() {
    let at = |css: &str| inline_pos(&page(css, LONG_CELLS, false), 'a', false);
    let default = at("");
    assert!(default - at("td { padding: 0 }") > 3.0);
    assert!(default - at("td { padding-left: 0 }") > 3.0);
    assert_eq!(at("td { padding-top: 0 }"), default);
}

/// 3 列の表。列の指定は `cols` に書く。
fn with_columns(cols: &str) -> String {
    format!("<table>{cols}<tr><td>a</td><td>b</td><td>c</td></tr></table>")
}

#[test]
fn column_borders_apply_only_when_collapsed() {
    let body = with_columns("<col/><col class=\"k\"/><col/>");
    let css = ".k { border-left: 2px solid #f00; border-bottom: 2px solid #f00 }";
    assert_eq!(rects(&page(css, &body, false), RED), []);
    let collapsed = format!("table {{ border-collapse: collapse }} {css}");
    assert_eq!(lines(&page(&collapsed, &body, false), RED), (1, 1));
}

#[test]
fn a_column_span_covers_that_many_columns() {
    let css = "table { border-collapse: collapse } .k { border-left: 2px solid #f00 }";
    let line = |cols: &str| rects(&page(css, &with_columns(cols), false), RED)[0].0;
    let second = line("<col/><col class=\"k\"/>");
    let third = line("<col span=\"2\"/><col class=\"k\"/>");
    assert!(third > second, "{second} {third}");
    let grouped = line("<colgroup span=\"2\"></colgroup><colgroup class=\"k\"></colgroup>");
    assert_eq!(grouped, third);
    let nested = line("<colgroup><col/><col/></colgroup><colgroup class=\"k\"><col/></colgroup>");
    assert_eq!(nested, third);
}

#[test]
fn column_backgrounds_fill_the_column() {
    for css in ["", "table { border-collapse: collapse }"] {
        let css = format!("{css} col.k {{ background-color: #f00 }}");
        let body = with_columns("<col/><col class=\"k\"/>");
        let found = rects(&page(&css, &body, false), RED);
        assert_eq!(found.len(), 1, "{found:?}");
    }
}

/// 表の上の枠の (始め, 長さ)。
fn table_line(css: &str, body: &str, vertical: bool) -> (f32, f32) {
    // 横組みは上の辺、縦組みは右の辺が、行の向きに伸びる。
    let side = if vertical { "right" } else { "top" };
    let css = format!("table {{ border-{side}: 1px solid #f00 }} {css}");
    let page = page(&css, body, vertical);
    let along = rects(&page, RED)
        .into_iter()
        .find(|r| if vertical { r.3 > r.2 } else { r.2 > r.3 })
        .unwrap();
    if vertical {
        (along.1, along.3)
    } else {
        (along.0, along.2)
    }
}

const SHORT_CELLS: &str = "<table><tr><td>a</td><td class=\"k\">x</td></tr></table>";

#[test]
fn a_table_width_is_kept_and_a_percentage_is_of_the_line() {
    // ページは 600x800、余白は 40。横の行は 520、縦の行は 720。
    for (vertical, line, side) in [(false, 520.0, "width"), (true, 720.0, "height")] {
        let len = |css: &str| table_line(css, SHORT_CELLS, vertical).1;
        assert!(len("") < 100.0, "{vertical}");
        assert_eq!(
            len(&format!("table {{ {side}: 100% }}")),
            line,
            "{vertical}"
        );
        assert_eq!(
            len(&format!("table {{ {side}: 50% }}")),
            line / 2.0,
            "{vertical}"
        );
        assert_eq!(
            len(&format!("table {{ {side}: 300px }}")),
            300.0,
            "{vertical}"
        );
        assert_eq!(
            len(&format!("table {{ {side}: 2000px }}")),
            line,
            "{vertical}"
        );
    }
}

#[test]
fn margins_around_a_table_move_it_in_and_narrow_it() {
    for (vertical, side, margin) in [(false, "width", "0 40px"), (true, "height", "40px 0")] {
        let full = |css: &str, body: &str| table_line(css, body, vertical);
        let (start, len) = full(&format!("table {{ {side}: 100% }}"), SHORT_CELLS);
        let body = format!("<div>{SHORT_CELLS}</div>");
        let css = format!("div {{ margin: {margin} }} table {{ {side}: 100% }}");
        assert_eq!(full(&css, &body), (start + 40.0, len - 80.0), "{vertical}");
        // `%` は、表の外の要素の余白を引いた長さに当たる。
        let css = format!("div {{ margin: {margin} }} table {{ {side}: 50% }}");
        assert_eq!(full(&css, &body).1, (len - 80.0) / 2.0, "{vertical}");
        let body = format!("<section><div>{SHORT_CELLS}</div></section>");
        let css = format!("section, div {{ margin: {margin} }} table {{ {side}: 100% }}");
        assert_eq!(full(&css, &body), (start + 80.0, len - 160.0), "{vertical}");
    }
}

#[test]
fn a_table_margin_moves_it_and_leaves_the_percentage_base() {
    let (start, len) = table_line("table { width: 100% }", SHORT_CELLS, false);
    for direction in ["ltr", "rtl"] {
        let css = |width: &str| {
            format!("table {{ margin-left: 40px; width: {width}; direction: {direction} }}")
        };
        assert_eq!(
            table_line(&css("100%"), SHORT_CELLS, false),
            (start + 40.0, len - 40.0),
            "{direction}"
        );
        assert_eq!(
            table_line(&css("50%"), SHORT_CELLS, false).1,
            len / 2.0,
            "{direction}"
        );
    }
}

#[test]
fn a_padded_box_adds_its_padding_only_at_its_first_and_last_block() {
    // `height` は、枠の無い 1 升の表も表の組版で組ませる。
    let css = "div { padding: 30px 0 } p { margin: 0 } \
               table { border-spacing: 0; height: 1px } td { padding: 0 }";
    let table = "<table><tr><td>x</td></tr></table>";
    let at = |body: String, ch: char| inline_pos(&page(css, &body, false), ch, true);
    // 段落に挟まれた表は、箱の余白を段落が取る分だけにする。
    let inside = format!("<div><p>a</p>{table}<p>b</p></div>");
    let outside = format!("<div><p>a</p></div><div>{table}</div><div><p>b</p></div>");
    assert!(at(inside.clone(), 'x') < at(outside.clone(), 'x'));
    assert!(at(inside, 'b') < at(outside, 'b'));
    // 表だけの箱は、余白をそのまま取る。
    let alone = at(format!("<div>{table}</div>"), 'x');
    assert_eq!(alone, at(table.to_string(), 'x') + 30.0);
}

/// 余白のある箱の中の表は、入れ子の後で外の表に戻っても前の余白を保ち、隣り合う表の間に余白を足さない。
#[test]
fn a_padded_box_is_padded_once_around_nested_and_adjacent_tables() {
    // `height` は、枠の無い 1 升の表も表の組版で組ませる。
    let css = "div { padding: 30px 0 } p { margin: 0 } \
               table { border-spacing: 0; height: 1px } td { padding: 0 }";
    let at = |body: &str, ch: char| inline_pos(&page(css, body, false), ch, true);
    let row = |ch: char| format!("<tr><td>{ch}</td></tr>");
    let table = |rows: &str| format!("<table>{rows}</table>");
    let pitch = at(&table(&format!("{}{}", row('a'), row('b'))), 'b') - at(&table(&row('a')), 'a');
    // 外の表の行に戻っても、外の表の前の余白は残る。中の表で分かれた所の余白は、前の版と同じ。
    let inner = format!("<tr><td>{}</td></tr>", table(&row('b')));
    let nested = format!(
        "<div>{}</div>",
        table(&format!("{}{inner}{}", row('a'), row('c')))
    );
    assert_eq!(
        at(&nested, 'a'),
        at(&format!("<div>{}</div>", table(&row('a'))), 'a')
    );
    // 隣り合う表の間に、箱の余白は入らない。後ろの余白は後の表の後ろにだけ入る。
    let two = format!(
        "<div>{}{}</div><p>z</p>",
        table(&row('a')),
        table(&row('b'))
    );
    assert!((at(&two, 'b') - at(&two, 'a') - pitch).abs() < 0.1);
    let one = format!("<div>{}</div><p>z</p>", table(&row('a')));
    assert!((at(&two, 'z') - at(&two, 'b') - (at(&one, 'z') - at(&one, 'a'))).abs() < 0.1);
}

/// 表は、段落と同じく内側の箱の余白の分だけ右へ寄る。
#[test]
fn nested_padding_and_quotes_move_a_table_like_a_paragraph() {
    let css =
        "div { padding: 0 20px } p { margin: 0 } table { border-spacing: 0 } td { padding: 0 }";
    let shift = |open: &str, close: &str, inner: &str| {
        let at = |body: String| inline_pos(&page(css, &body, false), 'x', false);
        at(format!("{open}{inner}{close}")) - at(inner.to_string())
    };
    for (open, close) in [
        ("<div><div>", "</div></div>"),
        ("<blockquote>", "</blockquote>"),
    ] {
        let table = shift(open, close, "<table><tr><td>x</td></tr></table>");
        let para = shift(open, close, "<p>x</p>");
        assert!(table > 0.0, "{open}");
        assert_eq!(table, para, "{open}");
    }
}

#[test]
fn a_zero_percent_width_is_read_as_zero() {
    let len = |css: &str| table_line(css, SHORT_CELLS, false).1;
    assert!(len("table { width: 0% }") < len(""));
}

#[test]
fn a_table_max_width_caps_its_width() {
    let len = |css: &str| table_line(css, SHORT_CELLS, false).1;
    assert_eq!(len("table { width: 100%; max-width: 200px }"), 200.0);
    assert_eq!(len("table { width: 100%; max-width: 50% }"), 260.0);
}

/// 2 列目の字の位置から、表の行の始めを引いた値。
fn second_column(css: &str, body: &str) -> f32 {
    let css = format!("table {{ border-spacing: 0 }} td {{ padding: 0 }} {css}");
    let page = page(&css, body, false);
    inline_pos(&page, 'x', false) - 40.0
}

#[test]
fn column_percentages_are_of_the_table_width() {
    let css = "table { width: 400px } .k { width: 25% }";
    assert_eq!(second_column(css, SHORT_CELLS), 300.0);
    let cols = "<table><colgroup><col style=\"width: 25%\"/><col/></colgroup><tr><td>a</td><td>x</td></tr></table>";
    assert_eq!(second_column("table { width: 400px }", cols), 100.0);
}

#[test]
fn pixel_columns_keep_their_width_and_the_rest_fill_the_table() {
    let cols = "<table><col style=\"width: 100px\"/><col/><tr><td>a</td><td>x</td></tr></table>";
    assert_eq!(second_column("table { width: 400px }", cols), 100.0);
    // 指定の列だけでは届かないときは、指定の比で足す。
    let both = "<table><col style=\"width: 100px\"/><col style=\"width: 300px\"/><tr><td>a</td><td>x</td></tr></table>";
    assert_eq!(
        second_column("table { width: 600px; border-spacing: 0 }", both),
        130.0
    );
}

#[test]
fn box_sizing_decides_whether_a_cell_width_includes_its_padding() {
    let body = "<table><tr><td class=\"w\">a</td><td>x</td></tr></table>";
    let css = ".w { width: 100px; padding: 0 10px }";
    assert_eq!(second_column(css, body), 120.0);
    let border_box = ".w { width: 100px; padding: 0 10px; box-sizing: border-box }";
    assert_eq!(second_column(border_box, body), 100.0);
}

#[test]
fn a_cell_that_spans_columns_widens_the_unsized_ones() {
    let body = "<table><tr><td colspan=\"2\" class=\"w\">a</td></tr><tr><td class=\"n\">b</td><td>c</td></tr><tr><td>d</td><td>x</td></tr></table>";
    assert_eq!(
        second_column(".n { width: 50px } .w { width: 200px }", body),
        50.0
    );
}

#[test]
fn a_fixed_table_takes_the_widths_of_the_first_row() {
    let body = "<table><tr><td class=\"w\">a</td><td>b</td></tr><tr><td>あいうえおかきくけこさしすせそ</td><td>x</td></tr></table>";
    let css = "table { width: 400px; table-layout: fixed } .w { width: 60px }";
    assert_eq!(second_column(css, body), 60.0);
}

#[test]
fn a_table_narrower_than_its_words_keeps_every_glyph_on_the_page() {
    let word = "abcdefghijklmnopqrstuvwxyz".repeat(2);
    let body = format!("<table><tr><td>{word}</td><td>{word}</td><td>{word}</td></tr></table>");
    let page = page("", &body, false);
    for item in &page.items {
        if let DisplayItem::Glyph(g) = item {
            assert!(g.x < 560.0, "{}", g.x);
        }
    }
}

#[test]
fn the_width_attribute_sets_table_column_and_cell_widths() {
    let body =
        "<table width=\"50%\" style=\"border-top: 1px solid #f00\"><tr><td>a</td></tr></table>";
    let found = rects(&page("", body, false), RED);
    assert_eq!(found[0].2, 260.0, "{found:?}");
    let cells = "<table width=\"400\"><tr><td width=\"25%\">a</td><td>x</td></tr></table>";
    assert_eq!(second_column("", cells), 100.0);
    let cols =
        "<table width=\"400\"><col width=\"60\"/><col/><tr><td>a</td><td>x</td></tr></table>";
    assert_eq!(second_column("", cols), 60.0);
}

#[test]
fn a_book_rule_beats_the_attribute() {
    let body =
        "<table width=\"100\" style=\"border-top: 1px solid #f00\"><tr><td>a</td></tr></table>";
    let found = rects(&page("table { width: 300px }", body, false), RED);
    assert_eq!(found[0].2, 300.0, "{found:?}");
}

#[test]
fn cellpadding_and_cellspacing_move_the_cells() {
    let body = |attrs: &str| format!("<table {attrs}><tr><td>aあああ</td><td>x</td></tr></table>");
    let x = |attrs: &str| inline_pos(&page("", &body(attrs), false), 'x', false);
    let none = x("cellpadding=\"0\" cellspacing=\"0\"");
    assert_eq!(x("cellpadding=\"10\" cellspacing=\"0\""), none + 30.0);
    assert_eq!(x("cellpadding=\"0\" cellspacing=\"5\""), none + 10.0);
}

#[test]
fn the_border_attribute_draws_around_the_table_and_the_cells() {
    let body = "<table border=\"1\"><tr><td>a</td><td>b</td></tr></table>";
    let grey = |page: &Page| {
        page.items
            .iter()
            .filter(|item| matches!(item, DisplayItem::Rect(r) if r.color.r == r.color.g))
            .count()
    };
    assert!(grey(&page("", body, false)) >= 12);
    assert_eq!(
        grey(&page(
            "",
            "<table border=\"0\"><tr><td>a</td></tr></table>",
            false
        )),
        0
    );
}

#[test]
fn rules_rows_draws_only_between_rows() {
    let body =
        "<table rules=\"rows\"><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>";
    let black = |page: &Page| {
        page.items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Rect(r) => Some((r.rect.width, r.rect.height)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let found = black(&page("", body, false));
    assert!(
        !found.is_empty() && found.iter().all(|(w, h)| w > h),
        "{found:?}"
    );
}

#[test]
fn align_bgcolor_and_nowrap_are_read() {
    let x = |row: &str| second_row_x("", row, false);
    let start = x("<tr><td>x</td></tr>");
    assert!(x("<tr><td align=\"right\">x</td></tr>") > start + 100.0);
    assert!(x("<tr align=\"center\"><td>x</td></tr>") > start + 50.0);
    let body = "<table><tr><td bgcolor=\"ff0000\">a</td></tr></table>";
    // セルの背景は 1 回だけ塗る。
    assert_eq!(rects(&page("", body, false), RED).len(), 1);
    let long = "あ".repeat(20);
    let other = "い".repeat(40);
    let wrapped = format!("<table><tr><td>{long}</td><td>{other}</td></tr></table>");
    let kept = format!("<table><tr><td nowrap=\"nowrap\">{long}</td><td>{other}</td></tr></table>");
    let y = |body: &str| {
        let page = page("", body, false);
        let ys: std::collections::BTreeSet<i32> = page
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if g.ch == 'あ' => Some(g.y as i32),
                _ => None,
            })
            .collect();
        ys.len()
    };
    assert!(y(&wrapped) > 1);
    assert_eq!(y(&kept), 1);
}

/// 升の数（行 × 列）が上限を超える表は、線を別々に描いて知らせる。
#[test]
fn a_table_over_the_slot_limit_keeps_its_borders_and_warns() {
    let css = "table { border-collapse: collapse } td { border: 1px solid #f00 }";
    let rows = "<tr><td>a</td></tr>".repeat(4100);
    let body = format!("<table><tr><td colspan=\"64\">b</td></tr>{rows}</table>");
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_book();
    let laid = Engine::new()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap();
    assert!(!rects(&laid.pages[0], RED).is_empty());
    let kinds: Vec<_> = laid.warnings.iter().map(|w| w.kind).collect();
    assert_eq!(
        kinds,
        [crate::LayoutWarningKind::LimitReached(
            crate::Limit::TableSlots
        )]
    );
}

#[test]
fn cells_past_the_column_limit_go_on_in_another_row() {
    let cells = "<td>a</td>".repeat(1003);
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body><table><tr>{cells}</tr></table></body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let laid = Engine::new()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap();
    let placed: usize = laid
        .pages
        .iter()
        .flat_map(|p| &p.items)
        .filter(|item| matches!(item, DisplayItem::Glyph(g) if g.ch == 'a'))
        .count();
    assert_eq!(placed, 1003);
    let kinds: Vec<_> = laid.warnings.iter().map(|w| w.kind).collect();
    assert_eq!(
        kinds,
        [crate::LayoutWarningKind::LimitReached(
            crate::Limit::TableColumns
        )]
    );
}

#[test]
fn a_row_span_over_the_budget_is_dropped_with_a_warning() {
    // 1,001 個の結合は列の上限で折り返し、覆う升の予算も超える。
    for cells in [300, 1_001] {
        let first: String = (0..cells).map(|_| "<td rowspan=\"0\">a</td>").collect();
        let rows: String = (0..1_000).map(|_| "<tr><td>b</td></tr>").collect();
        let body = format!("<table><tr>{first}</tr>{rows}</table>");
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_book();
        let laid = Engine::new()
            .session(book)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        let kinds: Vec<_> = laid.warnings.iter().map(|w| w.kind).collect();
        assert!(
            kinds.contains(&crate::LayoutWarningKind::LimitReached(
                crate::Limit::TableSlots
            )),
            "{cells}: {kinds:?}"
        );
    }
}

#[test]
fn header_cells_follow_a_non_initial_alignment_of_the_parent() {
    let x = |css: &str, row: &str| second_row_x(css, row, false);
    let th = "<tr><th>x</th></tr>";
    let start = x("th { text-align: start }", th);
    let center = x("", th);
    assert!(center > start + 50.0, "{start} {center}");
    for css in [
        "tr { text-align: left }",
        "table { text-align: left }",
        "tr { text-align: justify }",
    ] {
        assert_eq!(x(css, th), start, "{css}");
    }
    assert_eq!(x("", "<tr align=\"left\"><th>x</th></tr>"), start);
    assert_eq!(x("tr { text-align: start }", th), center);
}

/// 1 行に、3 行になるセルと `x` のセルを並べて、`x` の行を積む向きの位置を返す。
fn x_block(css: &str, cell: &str, vertical: bool) -> f32 {
    let body = format!("<table><tr><td>a<br/>b<br/>c</td>{cell}</tr></table>");
    let page = page(css, &body, vertical);
    let glyph = page
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) if g.ch == 'x' => Some((g.x, g.y)),
            _ => None,
        })
        .unwrap();
    if vertical {
        -glyph.0
    } else {
        glyph.1
    }
}

#[test]
fn cells_are_middle_aligned_unless_valign_says_otherwise() {
    for vertical in [false, true] {
        let at = |css: &str, cell: &str| x_block(css, cell, vertical);
        let middle = at("", "<td>x</td>");
        let top = at("", "<td valign=\"top\">x</td>");
        let bottom = at("td { vertical-align: bottom }", "<td>x</td>");
        assert!(middle > top + 10.0, "{vertical}: {top} {middle}");
        assert!(bottom > middle + 10.0, "{vertical}: {middle} {bottom}");
        assert_eq!(at("", "<td valign=\"middle\">x</td>"), middle);
        assert_eq!(at("tr { vertical-align: top }", "<td>x</td>"), top);
        // `inherit` は行に従い、`initial` は `baseline`（今は上に寄せる）。
        assert_eq!(at("td { vertical-align: inherit }", "<td>x</td>"), middle);
        assert_eq!(at("td { vertical-align: initial }", "<td>x</td>"), top);
    }
}

#[test]
fn cell_row_and_table_heights_make_room() {
    let below = |body: &str| {
        let page = page("p { margin: 0 }", &format!("{body}<p>z</p>"), false);
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'z' => Some(g.y),
                _ => None,
            })
            .unwrap()
    };
    let plain = below("<table><tr><td>a</td></tr></table>");
    for body in [
        "<table><tr><td height=\"200\">a</td></tr></table>",
        "<table><tr height=\"200\"><td>a</td></tr></table>",
        "<table height=\"200\"><tr><td>a</td></tr></table>",
    ] {
        assert!(below(body) > plain + 150.0, "{body}: {plain}");
    }
}

#[test]
fn a_centred_table_is_centred_in_the_line() {
    let at = |body: &str, css: &str| inline_pos(&page(css, body, false), 'a', false);
    let table = "<table><tr><td>a</td></tr></table>";
    let start = at(table, "");
    let centred = at("<table align=\"center\"><tr><td>a</td></tr></table>", "");
    let margin = at(table, "table { margin: 0 auto }");
    let end = at("<table align=\"right\"><tr><td>a</td></tr></table>", "");
    assert!(centred > start + 100.0, "{start} {centred}");
    assert_eq!(margin, centred);
    assert!(end > centred + 100.0, "{centred} {end}");
}

#[test]
fn a_straight_vertical_line_is_one_piece() {
    let css = "table { border-collapse: collapse } td { border-left: 2px solid #f00 }";
    let body = "<table><tr><td>a</td></tr><tr><td>b</td></tr><tr><td>c</td></tr></table>";
    let page = page(css, body, false);
    assert_eq!(lines(&page, RED), (0, 1), "{:?}", rects(&page, RED));
}

#[test]
fn br_breaks_a_line_inside_a_cell() {
    let y = |body: &str| {
        let page = page("", body, false);
        page.items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some((g.ch, g.y)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let glyphs = y("<table><tr><td>a<br/>b<br/></td><td>c</td></tr></table>");
    let at = |ch| glyphs.iter().find(|g| g.0 == ch).unwrap().1;
    assert!(at('b') > at('a') + 10.0, "{glyphs:?}");
}

#[test]
fn nested_tables_read_the_outer_columns_once() {
    let inner = "<table><tr><td>i</td></tr></table>";
    let rows = format!("<tr><td>{inner}</td></tr>").repeat(20);
    let body = format!("<table><col/><col/>{rows}</table>");
    let calls = crate::layout::COLUMN_SPEC_CALLS.get();
    page("", &body, false);
    // 外の表と、20 個の内の表。
    let made = crate::layout::COLUMN_SPEC_CALLS.get() - calls;
    assert!(made <= 21, "{made}");
}

#[test]
fn a_right_to_left_table_runs_from_the_right() {
    let body = "<table><tr><td class=\"k\">a</td><td>b</td></tr></table>";
    let css =
        "table { direction: rtl; border-collapse: collapse } .k { border-left: 4px solid #f00 }";
    let page = page(css, body, false);
    let a = inline_pos(&page, 'a', false);
    let b = inline_pos(&page, 'b', false);
    assert!(a > b, "{a} {b}");
    let lines = rects(&page, RED);
    assert!(
        lines.iter().all(|r| r.0 < a && r.0 > b),
        "{lines:?} {a} {b}"
    );
}

#[test]
fn a_table_in_a_padded_block_is_indented_and_sized_like_a_paragraph() {
    // `height` は、枠の無い 1 升の表も表の組版で組ませる。
    let at = |body: &str, css: &str| {
        let css = format!("table {{ height: 1px }} {css}");
        inline_pos(&page(&css, body, false), 'x', false)
    };
    let table = "<div style=\"padding-left:60px\"><table><tr><td>x</td></tr></table></div>";
    let plain = at("<table><tr><td>x</td></tr></table>", "");
    assert!((at(table, "") - plain - 60.0).abs() < 1.0, "{plain}");
    let half = "<div style=\"padding-left:200px\"><table width=\"50%\"><tr><td>a</td><td>x</td></tr></table></div>";
    let full = "<table width=\"50%\"><tr><td>a</td><td>x</td></tr></table>";
    let second = |body: &str| at(body, "") - inline_pos(&page("", body, false), 'a', false);
    assert!(second(half) < second(full) - 30.0);
}

#[test]
fn a_cell_over_two_columns_gives_them_its_percentage() {
    let css = "table { width: 400px; border-collapse: collapse } td { padding: 0 }";
    let body = "<table><tr><td colspan=\"2\" style=\"width:80%\">h</td><td>z</td></tr><tr><td>a</td><td>b</td><td>c</td></tr></table>";
    let page = page(css, body, false);
    let z = inline_pos(&page, 'z', false) - inline_pos(&page, 'a', false);
    assert!((z - 320.0).abs() < 3.0, "{z}");
}

#[test]
fn a_column_with_a_width_and_no_cells_takes_room() {
    let width = |cols: &str| {
        let body = format!("<table>{cols}<tr><td>a</td></tr></table>");
        rects(&page("table { background: #00f }", &body, false), BLUE)[0].2
    };
    let plain = width("");
    assert!(
        width("<col/><col width=\"100\"/>") > plain + 90.0,
        "{plain}"
    );
    assert_eq!(width("<col/><col/>"), plain);
}

#[test]
fn a_cell_background_is_painted_once_but_an_inline_one_over_it() {
    let css = "td { background-color: rgba(255,0,0,0.5) } span { background-color: #00f }";
    let body = "<table><tr><td>a<span>b</span></td></tr></table>";
    let page = page(css, body, false);
    let reds = page
        .items
        .iter()
        .filter(|item| match item {
            DisplayItem::Rect(r) => {
                let [r, g, b, a] = <[u8; 4]>::from(r.color);
                r == 255 && g == 0 && b == 0 && a < 255
            }
            _ => false,
        })
        .count();
    assert_eq!(reds, 1);
    assert_eq!(rects(&page, BLUE).len(), 1);
}

#[test]
fn collapsed_double_lines_join_at_crossings_and_corners() {
    let css = "table { border-collapse: collapse } td { border: 6px double #f00; padding: 0 }";
    let body = "<table><tr><td>a</td><td>a</td></tr><tr><td>a</td><td>a</td></tr></table>";
    let page = page(css, body, false);
    let all = rects(&page, RED);
    let x0 = all.iter().map(|r| r.0).fold(f32::MAX, f32::min);
    let y0 = all.iter().map(|r| r.1).fold(f32::MAX, f32::min);
    let x1 = all.iter().map(|r| r.0 + r.2).fold(0.0, f32::max);
    let y1 = all.iter().map(|r| r.1 + r.3).fold(0.0, f32::max);
    let covered = |x: f32, y: f32| {
        all.iter()
            .any(|r| x > r.0 && x < r.0 + r.2 && y > r.1 && y < r.1 + r.3)
    };
    // 左上の角（╔）。
    for (dx, dy, want) in [
        (1.0, 1.0, true),
        (3.0, 1.0, true),
        (1.0, 3.0, true),
        (3.0, 3.0, false),
        (5.0, 3.0, false),
        (3.0, 5.0, false),
        (5.0, 5.0, true),
    ] {
        assert_eq!(covered(x0 + dx, y0 + dy), want, "corner {dx} {dy}: {all:?}");
    }
    // 中央の十字（╬）。四隅だけを塗る。
    let (cx, cy) = ((x0 + x1) / 2.0 - 3.0, (y0 + y1) / 2.0 - 3.0);
    for (dx, dy, want) in [
        (1.0, 1.0, true),
        (5.0, 5.0, true),
        (3.0, 1.0, false),
        (1.0, 3.0, false),
        (3.0, 3.0, false),
        (5.0, 3.0, false),
        (3.0, 5.0, false),
    ] {
        assert_eq!(covered(cx + dx, cy + dy), want, "cross {dx} {dy}: {all:?}");
    }
    // 上の辺の T 字（╦）。上の線は切れず、下は開く。
    for (dx, dy, want) in [
        (1.0, 1.0, true),
        (3.0, 1.0, true),
        (3.0, 3.0, false),
        (3.0, 5.0, false),
        (1.0, 5.0, true),
    ] {
        assert_eq!(covered(cx + dx, y0 + dy), want, "tee {dx} {dy}: {all:?}");
    }
}

#[test]
fn separated_tables_and_cells_round_their_corners_but_collapsed_ones_do_not() {
    let css = "table { border: 1px solid #00f; border-radius: 8px; background: #0f0 } \
               td { border: 1px solid #f00; border-radius: 6px; background: #ff0 }";
    let body = "<table><tr><td>a</td></tr></table>";
    let rounded = |css: &str| {
        page(css, body, false)
            .items
            .iter()
            .filter(|item| match item {
                DisplayItem::Rect(r) => {
                    r.effects().clip.is_some() || r.corner_radii.iter().any(|v| *v > 0.0)
                }
                _ => false,
            })
            .count()
    };
    // 表と 1 つのセルで、背景と 4 隅。
    assert!(rounded(css) >= 10, "{}", rounded(css));
    let collapsed = format!("table {{ border-collapse: collapse }} {css}");
    assert_eq!(rounded(&collapsed), 0);
}

fn pages(css: &str, body: &str, vertical: bool, height: f32) -> Vec<Page> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        vertical,
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: height,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let mut session = Engine::new().session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

fn glyph(page: &Page, ch: char) -> Option<(f32, f32)> {
    page.items.iter().find_map(|item| match item {
        DisplayItem::Glyph(g) if g.ch == ch => Some((g.x, g.y)),
        _ => None,
    })
}

/// 行の向きに長い線（横の線）の上端と、縦の線の左端。
fn flat(page: &Page, color: [u8; 4]) -> Vec<f32> {
    rects(page, color)
        .into_iter()
        .filter(|r| r.2 > r.3)
        .map(|r| r.1)
        .collect()
}

fn upright(page: &Page, color: [u8; 4]) -> Vec<f32> {
    rects(page, color)
        .into_iter()
        .filter(|r| r.3 > r.2)
        .map(|r| r.0)
        .collect()
}

const GREEN: [u8; 4] = [0, 255, 0, 255];

fn numbered_rows(n: usize) -> String {
    (0..n)
        .map(|i| format!("<tr><td>{}</td></tr>", char::from(b'A' + (i % 26) as u8)))
        .collect()
}

#[test]
fn a_cut_collapsed_table_draws_lines_on_both_sides_of_the_cut() {
    let css = "table { border-collapse: collapse } td { border: 2px solid #f00 }";
    let body = format!("<table>{}</table>", numbered_rows(20));
    let pages = pages(css, &body, false, 300.0);
    assert!(pages.len() > 1);
    for page in &pages {
        let lines = flat(page, RED);
        let glyphs: Vec<f32> = page
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g.y),
                _ => None,
            })
            .collect();
        let top = glyphs.iter().copied().fold(f32::MAX, f32::min);
        let bottom = glyphs.iter().copied().fold(0.0, f32::max);
        assert!(lines.iter().any(|y| *y < top), "{top} {lines:?}");
        assert!(lines.iter().any(|y| *y > bottom), "{bottom} {lines:?}");
    }
}

#[test]
fn a_cut_separated_table_has_no_frame_on_the_cut_side() {
    let css = "table { border: 2px solid #00f }";
    let body = format!("<table>{}</table>", numbered_rows(20));
    let pages = pages(css, &body, false, 300.0);
    assert!(pages.len() > 2);
    let count = |p: &Page| flat(p, BLUE).len();
    assert_eq!(count(&pages[0]), 1);
    assert_eq!(count(&pages[1]), 0);
    assert_eq!(count(pages.last().unwrap()), 1);
}

#[test]
fn a_header_group_is_not_left_at_the_bottom_and_a_spanning_cell_is_not_cut() {
    let body = "<table><thead><tr><td>H</td></tr></thead><tbody><tr><td>I</td></tr>\
                <tr><td rowspan=\"2\">S</td><td>x</td></tr><tr><td>T</td></tr></tbody></table>";
    for filler in 0..12 {
        let body = format!("{}{body}", "<p>あ</p>".repeat(filler));
        let pages = pages("", &body, false, 300.0);
        let page_of = |ch| pages.iter().position(|p| glyph(p, ch).is_some());
        assert_eq!(page_of('H'), page_of('I'), "{filler}");
        assert_eq!(page_of('S'), page_of('x'), "{filler}");
        assert_eq!(page_of('S'), page_of('T'), "{filler}");
    }
}

#[test]
fn a_foot_written_first_is_placed_after_the_body() {
    let body = "<table><tfoot><tr><td>F</td></tr></tfoot><thead><tr><td>H</td></tr></thead>\
                <tbody><tr><td>B</td></tr></tbody><thead><tr><td>C</td></tr></thead></table>";
    let page = &pages("", body, false, 600.0)[0];
    let y = |ch| glyph(page, ch).unwrap().1;
    assert!(y('H') < y('B') && y('B') < y('C') && y('C') < y('F'));
}

#[test]
fn a_wrapper_border_follows_the_cut_table() {
    let css = "div { border: 2px solid #f00 }";
    let body = format!("<div><table>{}</table></div>", numbered_rows(20));
    let pages = pages(css, &body, false, 300.0);
    assert!(pages.len() > 2);
    for page in &pages {
        assert_eq!(upright(page, RED).len(), 2);
    }
    // 欠片ごとに、今の段落の箱と同じく四辺を引く。
    for page in &pages {
        assert_eq!(flat(page, RED).len(), 2);
    }
}

#[test]
fn a_spanning_cell_has_no_lines_inside_and_wins_the_outer_edge() {
    let css = "table { border-collapse: collapse; border: 2px solid #00f } \
               td { border: 1px solid #0f0 } .wide { border: 6px solid #f00 }";
    let body = "<table><tr><td class=\"wide\" colspan=\"2\" rowspan=\"2\">a</td><td>b</td></tr>\
                <tr><td>c</td></tr></table>";
    let page = page(css, body, false);
    let all = rects(&page, RED);
    let x0 = all.iter().map(|r| r.0).fold(f32::MAX, f32::min);
    let x1 = all.iter().map(|r| r.0 + r.2).fold(0.0, f32::max);
    let y0 = all.iter().map(|r| r.1).fold(f32::MAX, f32::min);
    let y1 = all.iter().map(|r| r.1 + r.3).fold(0.0, f32::max);
    // 外周の 2px の表の枠より、6px のセルの枠が勝つ。
    assert!(rects(&page, BLUE)
        .iter()
        .all(|r| r.0 > x1 - 6.0 || r.0 + r.2 > x1));
    // またぐセルの中には線が無い。
    let inside = |r: &(f32, f32, f32, f32)| {
        r.0 > x0 + 7.0 && r.0 + r.2 < x1 - 7.0 && r.1 > y0 + 7.0 && r.1 + r.3 < y1 - 7.0
    };
    for color in [RED, GREEN, BLUE] {
        assert!(!rects(&page, color).iter().any(inside), "{color:?}");
    }
}

#[test]
fn every_box_of_a_table_can_win_a_shared_line() {
    let base = "table { border-collapse: collapse } td { border: 1px solid #00f }";
    let body = "<table><colgroup><col/></colgroup><tbody><tr><td>a</td></tr></tbody></table>";
    for who in ["tr", "tbody", "col", "colgroup", "table"] {
        let css = format!("{base} {who} {{ border: 3px solid #f00 }}");
        let page = page(&css, body, false);
        assert!(!rects(&page, RED).is_empty(), "{who}");
    }
    let css = format!("{base} table {{ border-style: hidden }}");
    let hidden = page(&css, body, false);
    assert!(rects(&hidden, BLUE).is_empty());
    let two = "<table><tr><td>a</td><td>b</td></tr></table>";
    assert_eq!(upright(&page(&css, two, false), BLUE).len(), 1);
}

#[test]
fn vertical_tables_keep_physical_edges_and_swap_spacing() {
    let top = page(
        "td { border-top: 2px solid #f00 }",
        "<table><tr><td>a</td></tr></table>",
        true,
    );
    let line = rects(&top, RED);
    assert_eq!(line.len(), 1);
    assert!(line[0].2 > line[0].3, "{line:?}");
    assert!(line[0].1 < glyph(&top, 'a').unwrap().1);
    let body = "<table><tr><td>a</td></tr><tr><td>b</td></tr></table>";
    let gap = |css: &str| {
        let page = page(css, body, true);
        glyph(&page, 'a').unwrap().0 - glyph(&page, 'b').unwrap().0
    };
    let plain = gap("table { border-spacing: 0 }");
    // 縦組みの行の間は、横の向きの 1 つ目の値。
    assert!((gap("table { border-spacing: 30px 0 }") - plain - 30.0).abs() < 0.5);
    let collapsed = gap("table { border-collapse: collapse } td { border: 6px solid }");
    assert!(collapsed > plain + 5.0, "{plain} {collapsed}");
}

#[test]
fn column_widths_from_percentages_minimums_and_fixed_layout() {
    let widths = |css: &str, body: &str| -> Vec<f32> {
        let page = page(&format!("table {{ border-spacing: 0 }} {css}"), body, false);
        rects(&page, BLUE).iter().map(|r| r.2).collect()
    };
    let two = |a: &str, b: &str| {
        format!("<table><tr><td style=\"{a}\">a</td><td style=\"{b}\">b</td></tr></table>")
    };
    let css = "td { background: #00f; padding: 0 }";
    let auto = widths(css, &two("width: 25%", ""));
    assert!((auto[1] / auto[0] - 3.0).abs() < 0.1, "{auto:?}");
    let over = widths(css, &two("width: 80%", "width: 80%"));
    assert!(over.iter().sum::<f32>() <= 520.5, "{over:?}");
    let filled = widths(
        &format!("{css} table {{ width: 480px }}"),
        &two("width: 80px", "width: 240px"),
    );
    assert!(
        (filled[0] - 120.0).abs() < 0.5 && (filled[1] - 360.0).abs() < 0.5,
        "{filled:?}"
    );
    let min = widths(&format!("{css} table {{ min-width: 300px }}"), &two("", ""));
    assert!((min.iter().sum::<f32>() - 300.0).abs() < 0.5, "{min:?}");
    let fixed = format!("{css} table {{ table-layout: fixed; width: 200px }}");
    let wide = widths(&fixed, &two("width: 200px", "width: 200px"));
    assert!((wide[0] - wide[1]).abs() < 0.5, "{wide:?}");
    let spanned = "<table><tr><td colspan=\"2\">a</td></tr><tr><td>b</td><td>c</td></tr></table>";
    let even = widths(&fixed, spanned);
    assert!((even[1] - even[2]).abs() < 0.5, "{even:?}");
    let word = "abcdefghijklmnopqrstuvwxyzabcdefghij";
    let body = format!(
        "<table><tr>{}</tr></table>",
        format!("<td>{word}</td>").repeat(6)
    );
    let page = page(
        "table { border-collapse: collapse } td { border: 4px solid }",
        &body,
        false,
    );
    for item in &page.items {
        if let DisplayItem::Glyph(g) = item {
            assert!(g.x >= 0.0 && g.x < 600.0, "{}", g.x);
        }
    }
}

#[test]
fn empty_cells_hide_and_the_caption_is_outside_the_table_box() {
    let css = "table { empty-cells: hide; border: 2px solid #00f } td { border: 1px solid #f00 }";
    let body = "<table><caption>c</caption><tr><td>a</td><td></td></tr></table>";
    let page = page(css, body, false);
    assert_eq!(rects(&page, RED).len(), 4);
    let frame_top = flat(&page, BLUE).into_iter().fold(f32::MAX, f32::min);
    assert!(
        glyph(&page, 'c').unwrap().1 < frame_top,
        "{:?} {frame_top} {:?}",
        glyph(&page, 'c'),
        rects(&page, BLUE)
    );
}

#[test]
fn dashed_and_dotted_collapsed_junctions_are_drawn() {
    for style in ["dashed", "dotted", "double"] {
        let css =
            format!("table {{ border-collapse: collapse }} td {{ border: 4px {style} #f00 }}");
        let body = "<table><tr><td>a</td><td>a</td></tr><tr><td>a</td><td>a</td></tr></table>";
        let page = page(&css, body, false);
        assert!(rects(&page, RED).len() > 8, "{style}");
    }
}

/// 足を先に書いた小さい表を `n` 個。足はそれぞれ表の終わりへ移る。
fn footer_first_tables(n: usize) -> String {
    "<table><tfoot><tr><td>f</td></tr></tfoot><tbody><tr><td>b</td></tr></tbody></table>".repeat(n)
}

/// 1 ページに移した範囲がページの数の何倍あっても、控えの文字の形は読める。
#[test]
fn many_moved_ranges_on_a_page_round_trip() {
    for vertical in [false, true] {
        let pages = every_glyph_is_found_on_its_page(&footer_first_tables(5), vertical, 2000.0);
        assert_eq!(pages.len(), 1);
        // 表の無い形と、ページをまたぐ形。
        every_glyph_is_found_on_its_page("<p>abc</p>", vertical, 800.0);
        every_glyph_is_found_on_its_page(&footer_first_tables(40), vertical, 400.0);
    }
}

/// 組むときと、字の位置をページに引くときの、移した範囲と比べる回数。
#[test]
fn moved_ranges_cost_in_proportion_to_their_number() {
    let work = |n: usize| {
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{}</body></html>", footer_first_tables(n)).into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_book();
        let mut session = Engine::new().session(book).unwrap();
        crate::location::MOVED_WORK.with(|work| work.set(0));
        let layout = session.layout(&LayoutSettings::default()).unwrap();
        let pagination = layout.pagination();
        for offset in 0..n * 2 {
            let at = crate::BookPosition::new(0, crate::CharOffset::new(offset));
            assert!(pagination.page_for_position(at).is_some());
        }
        crate::location::MOVED_WORK.with(std::cell::Cell::get)
    };
    let (small, large) = (work(100), work(200));
    // 二分探索の段が 1 つ増える分まで。2 乗なら 4 倍になる。
    assert!(small > 0 && large < small * 3, "{small} {large}");
}

/// 戻る位置があるページは、その位置で引くと同じページになる。字のあるページには必ずある。組んだ
/// 結果と控えは同じ値を返す。
fn resume_positions_lead_back(
    pages: &[Page],
    pagination: &crate::Pagination,
    cache: &crate::cache::PaginationCache,
    body: &str,
) {
    for (index, page) in pages.iter().enumerate() {
        let position = page.resume_position();
        assert_eq!(
            pagination.position_of_page(index),
            position,
            "{index}: {body}"
        );
        assert_eq!(cache.position_of_page(index), position, "{index}: {body}");
        assert!(position.is_some() || !page.has_text(), "{index}: {body}");
        if let Some(position) = position {
            assert_eq!(position.page_in(pages), Some(index), "{index}: {body}");
            assert_eq!(
                pagination.page_for_position(position),
                Some(index),
                "{body}"
            );
            assert_eq!(cache.page_for_position(position), Some(index), "{body}");
        }
    }
    assert_eq!(pagination.position_of_page(pages.len()), None);
}

/// 空きページと画像だけのページ。戻れないページは `None` になり、ほかは戻る。
#[test]
fn pages_without_text_resume_only_where_a_position_leads_back() {
    use crate::cache::PaginationCache;
    let image = "<div style=\"page-break-before:always\">\
                 <img src=\"p.png\" style=\"width:300px;height:500px\"/></div>";
    let footer = format!(
        "<table><tfoot>{}</tfoot><tbody><tr><td>b</td></tr></tbody></table>",
        numbered_rows(40)
    );
    let bodies = [
        format!("<p>a</p>{image}{image}<p style=\"page-break-before:always\">b</p>"),
        "<p>a</p><p style=\"page-break-before:right\">b</p>".to_string(),
        "<p>a</p><p style=\"page-break-before:left\">b</p>".to_string(),
        "<p>a</p><p style=\"page-break-before:right\">b</p>".to_string(),
        "<p>a</p><p><img src=\"p.png\" style=\"width:300px;height:500px\"/>\
             <img src=\"p.png\" style=\"width:300px;height:500px\"/></p><p>b</p>"
            .to_string(),
        format!("{image}{image}"),
        format!("<p>a</p>{image}"),
        format!("{footer}<p>after</p>{image}"),
    ];
    let mut kinds = std::collections::HashSet::new();
    for body in &bodies {
        // 1 ページ目の側を指定すると、`break-before` の左右で空きページが入る。
        for (vertical, side) in [
            (false, None),
            (true, None),
            (false, Some(crate::PageSide::Left)),
            (true, Some(crate::PageSide::Right)),
        ] {
            let mut parts = BookParts {
                chapters: vec![ChapterPart {
                    href: "c.xhtml".to_string(),
                    xhtml: format!("<html><body>{body}</body></html>").into(),
                    linear: true,
                    ..Default::default()
                }],
                vertical,
                ..Default::default()
            };
            parts.images.insert("p.png".to_string(), white_png().into());
            let book = parts.into_book();
            let settings = LayoutSettings {
                page_width: 600.0,
                page_height: 800.0,
                margin: Some(40.0),
                font_size: 20.0,
                first_page_side: side,
                ..LayoutSettings::default()
            };
            let mut session = Engine::new().session(book).unwrap();
            let layout = session.layout(&settings).unwrap();
            let pagination = layout.pagination();
            let cache = PaginationCache::from_pagination(&pagination).unwrap();
            let restored = PaginationCache::from_text(&cache.to_text()).unwrap();
            resume_positions_lead_back(&layout.pages, &pagination, &restored, body);
            for page in &layout.pages {
                kinds.insert((page.has_text(), page.resume_position().is_some()));
            }
        }
    }
    // 字の無いページで、戻れる形と戻れない形の両方を通る。
    assert!(
        kinds.contains(&(false, true)) && kinds.contains(&(false, false)),
        "{kinds:?}"
    );
}

/// 下に題のある表の後ろに、囲む箱の余白は 1 回だけ付く。
#[test]
fn a_table_with_a_bottom_caption_takes_the_space_after_its_box_once() {
    let css = "div { padding: 20px; background: #eee } p { margin: 0 } \
               table { border-spacing: 0 } td { padding: 0 } caption { caption-side: bottom }";
    let table =
        |caption: &str, cell: &str| format!("<table>{caption}<tr><td>{cell}</td></tr></table>");
    // 表の最後の字 `l` から、箱の後ろの段落 `z` まで。
    let gap = |inner: String, vertical: bool| {
        let page = page(css, &format!("<div>{inner}</div><p>z</p>"), vertical);
        let at = |ch| inline_pos(&page, ch, !vertical);
        (at('z') - at('l')).abs()
    };
    let one = |caption: &str, last: &str| table(caption, last);
    for vertical in [false, true] {
        let plain = gap(one("", "l"), vertical);
        let captioned = [
            ("1 つ", one("<caption>l</caption>", "a")),
            ("2 つ並び", one("", "a") + &one("<caption>l</caption>", "b")),
            (
                "入れ子の表を持つ表",
                table("<caption>l</caption>", &one("", "a")),
            ),
        ];
        for (name, inner) in captioned {
            let found = gap(inner, vertical);
            // 余白が 2 回付けば 20 増える。行の寸法の違いは見ない。
            assert!(
                (found - plain).abs() < 8.0,
                "{vertical} {name}: {plain} {found}"
            );
        }
    }
}

/// 足の中の入れ子の表の字も、置いたページに引かれる。
#[test]
fn a_table_inside_a_moved_footer_is_found_on_its_page() {
    let body = format!(
        "<table><tfoot><tr><td>f<table><tfoot><tr><td>g</td></tr></tfoot>\
         <tbody><tr><td>h</td></tr></tbody></table>i</td></tr></tfoot><tbody>{}</tbody></table>\
         <p>after</p>",
        numbered_rows(40)
    );
    for vertical in [false, true] {
        every_glyph_is_found_on_its_page(&body, vertical, 400.0);
    }
}

#[test]
fn large_tables_cost_in_proportion_to_their_size() {
    let count = |n: usize| {
        let body = format!("<table>{}</table>", numbered_rows(n));
        pages("td { border: 1px solid }", &body, false, 800.0)
            .iter()
            .map(|p| p.items.len())
            .sum::<usize>()
    };
    let (small, large) = (count(100), count(200));
    assert!(large < small * 5 / 2, "{small} {large}");
    let spans = "<table><tr><td rowspan=\"255\" colspan=\"255\">a</td></tr>\
                 <tr><td rowspan=\"255\" colspan=\"255\">b</td></tr></table>";
    assert!(!pages("", spans, false, 800.0).is_empty());
    let columns = "<table><colgroup span=\"1000\"></colgroup><col span=\"1000\"/>\
                   <tr><td>a</td></tr></table>";
    assert!(!pages("", columns, false, 800.0).is_empty());
}

#[test]
fn separated_row_and_column_backgrounds_stay_inside_the_cells() {
    let css = "table { border-spacing: 10px; background: #f00 } tr { background: #00f } \
               col { background: #0f0 }";
    let body = "<table><colgroup><col/><col/></colgroup><tr><td>a</td><td>b</td></tr></table>";
    let page = page(css, body, false);
    let blue = rects(&page, BLUE);
    let green = rects(&page, GREEN);
    assert_eq!(blue.len(), 2, "{blue:?}");
    assert_eq!(green, blue);
    let table = rects(&page, RED);
    assert!(
        blue.iter().all(|r| r.0 >= table[0].0 + 9.9),
        "{blue:?} {table:?}"
    );
    let gap = blue[1].0 - (blue[0].0 + blue[0].2);
    assert!((gap - 10.0).abs() < 0.1, "{gap}");
}

#[test]
fn a_cell_narrower_than_a_word_grows_to_hold_it() {
    for vertical in [false, true] {
        let side = if vertical { "height" } else { "width" };
        let css = format!("td {{ {side}: 2em }}");
        let p = page(&css, "<table><tr><td>middle</td></tr></table>", vertical);
        let line = |ch| {
            let across = !vertical;
            inline_pos(&p, ch, across)
        };
        assert_eq!(line('m'), line('e'), "{vertical}");
    }
}

/// 字のある位置はどれも、その字を置いたページに引かれる。ページの境からも、控えからも同じ。
/// ページの始まりは前のページより前に戻らない。
fn every_glyph_is_found_on_its_page(body: &str, vertical: bool, height: f32) -> Vec<Page> {
    use crate::cache::PaginationCache;
    use crate::{BookPosition, CharOffset, LayoutControl};
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: height,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let mut session = Engine::new().session(book.clone()).unwrap();
    let layout = session.layout(&settings).unwrap();
    let pagination = layout.pagination();
    let pages = layout.pages;
    let cache = PaginationCache::from_pagination(&pagination).unwrap();
    let restored = PaginationCache::from_text(&cache.to_text()).unwrap();
    assert_eq!(cache, restored);
    let mut built =
        PaginationCache::builder(&book, &settings, session.layout_environment_key()).unwrap();
    built
        .push(&session.layout_chapter(0, &settings).unwrap().pagination())
        .unwrap();
    assert_eq!(built.finish().unwrap(), cache);
    assert!(pages.windows(2).all(|p| p[0].char_start <= p[1].char_start));
    resume_positions_lead_back(&pages, &pagination, &restored, body);
    let offsets = |page: &Page| -> Vec<CharOffset> {
        page.items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if !g.annotation() => Some(g.text_range().start()),
                _ => None,
            })
            .collect()
    };
    for (index, page) in pages.iter().enumerate() {
        for offset in offsets(page) {
            let at = BookPosition::new(0, offset);
            let found = at.page_in(&pages).unwrap();
            assert!(
                offsets(&pages[found]).contains(&offset),
                "{offset} on page {index}, found {found}: {body}"
            );
            assert_eq!(pagination.page_for_position(at), Some(found), "{body}");
            assert_eq!(restored.page_for_position(at), Some(found), "{body}");
        }
        if let Some(&offset) = offsets(page).last() {
            let mut chapter = session.chapter_pages(0, &settings).unwrap();
            chapter
                .skip_to(&mut session, offset, LayoutControl::new())
                .unwrap();
            let found = BookPosition::new(0, offset).page_in(&pages);
            assert_eq!(Some(chapter.next_page_index()), found, "{body}");
        }
    }
    pages
}

fn row_group(tag: &str, rows: usize, text: &str) -> String {
    let rows: String = (0..rows)
        .map(|_| format!("<tr><td>{text}</td></tr>"))
        .collect();
    format!("<{tag}>{rows}</{tag}>")
}

#[test]
fn a_position_in_a_moved_row_group_is_on_the_page_that_shows_it() {
    for vertical in [false, true] {
        let height = if vertical { 600.0 } else { 300.0 };
        let foot = row_group("tfoot", 1, "足の行");
        let head = row_group("thead", 1, "頭の行");
        let after = "<p>表の後の段落</p>";
        // 足だけのページや、足の途中でページが替わる所を、本体の行の数を変えて通る。
        for rows in 1..24 {
            let body = row_group("tbody", rows, "本体の行");
            let pages = every_glyph_is_found_on_its_page(
                &format!("<table>{foot}{body}</table>{after}"),
                vertical,
                height,
            );
            let long_foot = row_group("tfoot", 9, "長い足");
            every_glyph_is_found_on_its_page(
                &format!("<table>{long_foot}{body}</table>{after}"),
                vertical,
                height,
            );
            every_glyph_is_found_on_its_page(
                &format!("<table>{body}{head}</table>{after}"),
                vertical,
                height,
            );
            assert!(!pages.is_empty());
        }
    }
}

#[test]
fn random_row_group_orders_keep_every_position_on_its_page() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    for _ in 0..60 {
        let mut table = String::new();
        for _ in 0..1 + next(4) {
            let tag = ["thead", "tbody", "tfoot"][next(3)];
            let text = [
                "あ",
                "かなの行を長めに書いて折り返させる行にする",
                "字<br/>字",
            ][next(3)];
            table.push_str(&row_group(tag, 1 + next(8), text));
        }
        let lead = "<p>前</p>".repeat(next(8));
        let height = 160.0 + 20.0 * next(20) as f32;
        every_glyph_is_found_on_its_page(
            &format!("{lead}<table>{table}</table><p>後</p>"),
            next(2) == 1,
            height,
        );
    }
}

/// 上の行から続く升を飛ばした後の列が上限を超える升も、次の行に置く。
#[test]
fn cells_past_the_column_limit_after_row_spans_move_to_the_next_row() {
    let cells = |n: usize, attrs: &str| format!("<td{attrs}>a</td>").repeat(n);
    let body = format!(
        "<table><tr>{}</tr><tr>{}</tr></table>",
        cells(600, " rowspan=\"3\""),
        cells(600, "")
    );
    let laid = pages("", &body, false, 100_000.0);
    let drawn: usize = laid
        .iter()
        .flat_map(|p| &p.items)
        .filter(|item| matches!(item, DisplayItem::Glyph(g) if g.ch == 'a'))
        .count();
    assert_eq!(drawn, 1200);
    let columns = crate::layout::PLACED_TABLES.with(|tables| {
        tables
            .borrow()
            .last()
            .and_then(|cells| cells.iter().map(|&(_, c, span, _)| c + span).max())
    });
    assert_eq!(columns, Some(crate::html::MAX_COLUMNS));
}

/// 白い PNG。
fn white_png() -> Vec<u8> {
    let (width, height) = (8u32, 8u32);
    use std::io::Write;
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[1, 0, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    let row = vec![0u8; 1 + (width as usize).div_ceil(8)];
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for _ in 0..height {
        enc.write_all(&row).unwrap();
    }
    chunk(&mut out, b"IDAT", &enc.finish().unwrap());
    chunk(&mut out, b"IEND", &[]);
    out
}

/// 余白や背景のある箱の中の表は、同じ箱の段落と同じ位置から始まる。
#[test]
fn a_table_in_a_list_quote_or_background_box_starts_where_a_paragraph_does() {
    let css = "p { margin: 0; text-indent: 0 } table { border-spacing: 0 } td { padding: 0 } \
               .b { background: #eee; padding: 20px } ul { list-style: none }";
    for (open, close) in [
        ("<ul><li>", "</li></ul>"),
        ("<blockquote>", "</blockquote>"),
        ("<div class=\"b\">", "</div>"),
    ] {
        for (dir, vertical) in [("ltr", false), ("rtl", false), ("ltr", true)] {
            let css = format!("html {{ direction: {dir} }} {css}");
            let at = |inner: &str| {
                let body = format!("{open}{inner}{close}");
                inline_pos(&page(&css, &body, vertical), 'x', vertical)
            };
            let para = at("<p>x</p>");
            let table = at("<table><tr><td>x</td></tr></table>");
            assert!(
                (table - para).abs() < 0.5,
                "{open} {dir} {vertical}: {table} {para}"
            );
        }
    }
}

/// 右から左の欄の中の一覧は、既定の余白の分だけ、行の始まりの右から内側へ寄る。
#[test]
fn a_default_list_in_a_right_to_left_cell_is_indented_from_the_right() {
    let at = |dir: &str, cell: &str| {
        let css = format!("html {{ direction: {dir} }} p {{ margin: 0 }}");
        let body = format!("<table style=\"width:100%\"><tr><td>{cell}</td></tr></table>");
        inline_pos(&page(&css, &body, false), 'x', false)
    };
    let list = "<ul style=\"list-style:none\"><li>x</li></ul>";
    assert!(at("ltr", list) > at("ltr", "<p>x</p>") + 5.0);
    assert!(at("rtl", list) < at("rtl", "<p>x</p>") - 5.0);
}

/// 紙の版面のセルの画像は、段落の画像と同じく、宣言した大きさのまま置く。
#[test]
fn a_paper_cell_picture_is_not_shrunk() {
    let size = |body: &str| {
        let mut parts = BookParts {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        parts
            .images
            .insert("OEBPS/p.png".to_string(), white_png().into());
        let book = parts.into_book();
        let settings = LayoutSettings {
            page_width: 400.0,
            page_height: 400.0,
            margin: Some(0.0),
            ..LayoutSettings::default()
        };
        let mut fs = crate::fonts::FontSystem::new();
        let shared = crate::layout::RunShared::for_call(None, Default::default()).on_paper();
        let pages = crate::layout::layout_chapter_of(
            &mut fs,
            &book,
            0,
            &settings,
            &Default::default(),
            false,
            &shared,
        )
        .pages;
        pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Image(image) => Some((image.rect.width, image.rect.height)),
                _ => None,
            })
            .expect("画像がある")
    };
    let img = "<img src=\"p.png\" style=\"width:100px;height:384px\"/>";
    let plain = size(&format!("<p>{img}</p>"));
    let cell = size(&format!("<table><tr><td>{img}</td></tr></table>"));
    assert_eq!(cell, plain);
}

/// 題を下に置く表でも、移した足の行の字の位置は、その字のあるページを指す。
#[test]
fn a_position_in_a_moved_row_group_of_a_bottom_caption_table_is_on_its_page() {
    for vertical in [false, true] {
        let height = if vertical { 600.0 } else { 300.0 };
        let caption = "<caption style=\"caption-side:bottom\">下の題</caption>";
        let foot = row_group("tfoot", 3, "足の行");
        let mut most = 0;
        for rows in 1..24 {
            let body = row_group("tbody", rows, "本体の行");
            let pages = every_glyph_is_found_on_its_page(
                &format!("<table>{caption}{foot}{body}</table><p>表の後の段落</p>"),
                vertical,
                height,
            );
            most = most.max(pages.len());
            // 移した足の行の中の表にも下の題がある形。
            let inner = "<table><caption style=\"caption-side:bottom\">内の題</caption>\
                <tr><td>内の升</td></tr></table>";
            every_glyph_is_found_on_its_page(
                &format!(
                    "<table>{caption}<tfoot><tr><td>前{inner}後</td></tr></tfoot>{body}</table>"
                ),
                vertical,
                height,
            );
        }
        assert!(most >= 2, "{most}");
    }
}

/// 64 行を超える `rowspan`（年表の年の欄など）も、最後の行まで列をふさぐ。
#[test]
fn a_row_span_longer_than_sixty_four_rows_covers_them_all() {
    let rows = "<tr><td>b</td></tr>".repeat(98);
    let body = format!(
        "<table><tr><td rowspan=\"100\">a</td><td>b</td></tr>{rows}<tr><td>c</td></tr></table>"
    );
    for vertical in [false, true] {
        let laid = Engine::new()
            .session(
                BookParts {
                    chapters: vec![ChapterPart {
                        href: "c.xhtml".to_string(),
                        xhtml: format!("<html><body>{body}</body></html>").into(),
                        linear: true,
                        ..Default::default()
                    }],
                    vertical,
                    ..Default::default()
                }
                .into_book(),
            )
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        assert_eq!(laid.warnings, []);
        let at = |page: &Page, ch| inline_pos(page, ch, vertical);
        let (first, last) = (&laid.pages[0], laid.pages.last().unwrap());
        assert!((at(last, 'c') - at(first, 'b')).abs() < 1.0, "{vertical}");
    }
}

/// つないだページの戻る位置は、先頭のページの値。
#[test]
fn joined_pages_resume_where_the_first_page_does() {
    let body = format!(
        "<table>{}{}</table>",
        row_group("tfoot", 9, "長い足"),
        row_group("tbody", 12, "本体の行")
    );
    let pages = every_glyph_is_found_on_its_page(&body, false, 300.0);
    let moved = pages
        .iter()
        .find(|page| {
            page.resume_position()
                .is_some_and(|at| at.char_offset != page.char_start)
        })
        .expect("始まりと違う戻る位置のページがある");
    for other in &pages {
        let mut joined = moved.clone();
        joined.append(other.clone());
        assert_eq!(joined.resume_position(), moved.resume_position());
        let mut spread = moved.clone();
        spread.append_spread_page(other.clone());
        assert_eq!(spread.resume_position(), moved.resume_position());
    }
}

/// 組版も、`rowspan="0"` は行の集まりの終わりまでを覆う。
#[test]
fn a_row_span_of_zero_covers_the_rest_of_its_row_group() {
    let css = "p { margin: 0 } table { border-spacing: 0 } td { padding: 0 }";
    let body = "<table><tbody><tr><td rowspan=\"0\">a</td><td>b</td></tr><tr><td>c</td></tr>\
                </tbody><tbody><tr><td>d</td></tr></tbody></table>";
    let page = page(css, body, false);
    let x = |ch| {
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == ch => Some(g.x),
                _ => None,
            })
            .unwrap()
    };
    assert!(x('c') > x('a') + 1.0, "{} {}", x('c'), x('a'));
    assert!((x('d') - x('a')).abs() < 1.0, "{} {}", x('d'), x('a'));
}

/// 列の上限で折り返す表でも、結合は行の集まりの終わりで切る。
#[test]
fn wrapped_columns_end_row_spans_at_their_row_group() {
    let cells: String = (0..1_000).map(|_| "<td>a</td>").collect();
    let body = format!(
        "<table><tbody><tr><td rowspan=\"0\">s</td>{cells}</tr></tbody>\
         <tbody><tr><td>d</td></tr></tbody></table>"
    );
    let page = page(
        "table { border-spacing: 0 } td { padding: 0 }",
        &body,
        false,
    );
    let x = |ch| {
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == ch => Some(g.x),
                _ => None,
            })
            .unwrap()
    };
    assert!((x('d') - x('s')).abs() < 1.0, "{} {}", x('d'), x('s'));
}

/// 内側の余白のある箱の中でも、下の題は最後の行のすぐ後に置く。
#[test]
fn a_bottom_caption_in_a_padded_box_follows_the_last_row() {
    let css = "div { padding: 40px; background: #eee } p { margin: 0 } \
               table { border-spacing: 0 } td { padding: 0 } caption { caption-side: bottom }";
    let gap = |body: &str, vertical: bool| {
        let page = page(css, body, vertical);
        let y = |ch| {
            page.items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == ch => Some(if vertical { g.x } else { g.y }),
                    _ => None,
                })
                .unwrap()
        };
        (y('c') - y('a')).abs()
    };
    let table = "<table><caption>c</caption><tr><td>a</td></tr></table>";
    for vertical in [false, true] {
        let (boxed, bare) = (
            gap(&format!("<div>{table}</div>"), vertical),
            gap(table, vertical),
        );
        assert!((boxed - bare).abs() < 1.0, "{vertical}: {boxed} {bare}");
    }
}

/// 外の表の升の中の余白のある箱でも、中の表の下の題は最後の行のすぐ後に置く。
// 箱の木が入るまで、題はいちばん外の表の後ろに置く。
#[test]
fn a_bottom_caption_of_a_nested_table_follows_its_last_row() {
    let css = "div { padding: 40px; background: #eee } p { margin: 0 } \
               table { border-spacing: 0 } td { padding: 0 } caption { caption-side: bottom }";
    let gap = |body: &str| {
        let page = page(css, body, false);
        let y = |ch| {
            page.items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == ch => Some(g.y),
                    _ => None,
                })
                .unwrap()
        };
        y('c') - y('a')
    };
    let inner = "<table><caption>c</caption><tr><td>a</td></tr></table>";
    let (boxed, bare) = (
        gap(&format!(
            "<table><tr><td><div>{inner}</div></td></tr></table>"
        )),
        gap(&format!("<table><tr><td>{inner}</td></tr></table>")),
    );
    assert!((boxed - bare).abs() < 1.0, "{boxed} {bare}");
}

#[test]
fn a_bottom_caption_of_a_table_without_rows_keeps_the_box_padding() {
    let css = "div { padding: 40px; background: #eee } p { margin: 0 } \
               table { border-spacing: 0 } caption { caption-side: bottom }";
    let top_of = |body: &str| {
        page(css, body, false)
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'c' => Some(g.y),
                _ => None,
            })
            .unwrap()
    };
    let caption = top_of("<div><table><caption>c</caption></table></div>");
    let above =
        top_of("<div><table><caption style=\"caption-side: top\">c</caption></table></div>");
    assert!((caption - above).abs() < 1.0, "{caption} {above}");
}

/// 全ページの、字と行の向きの位置。
fn glyphs_of(pages: &[Page]) -> Vec<Vec<(char, i32, i32)>> {
    pages
        .iter()
        .map(|page| {
            page.items
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) => Some((g.ch, g.x.round() as i32, g.y.round() as i32)),
                    _ => None,
                })
                .collect()
        })
        .collect()
}

#[test]
fn a_bare_one_cell_table_breaks_pages_like_plain_paragraphs() {
    let paragraphs: String = (0..40)
        .map(|i| format!("<p>{i}番目の段落は、表に包んでも同じ所でページを分ける。</p>"))
        .collect();
    let css = "p { text-indent: 0 } table { border-spacing: 0; margin: 0 } td { padding: 0 }";
    for vertical in [false, true] {
        let plain = pages(css, &paragraphs, vertical, 400.0);
        let wrapped = pages(
            css,
            &format!("<table><tr><td>{paragraphs}</td></tr></table>"),
            vertical,
            400.0,
        );
        assert!(plain.len() > 2);
        assert_eq!(glyphs_of(&wrapped), glyphs_of(&plain), "{vertical}");
    }
}

#[test]
fn text_of_a_bare_one_cell_table_stays_on_the_page() {
    let body = format!("<table><tr><td>{}</td></tr></table>", "あ".repeat(2000));
    for vertical in [false, true] {
        let out = pages("", &body, vertical, 400.0);
        assert!(out.len() > 1);
        let glyphs = glyphs_of(&out);
        assert_eq!(glyphs.iter().map(Vec::len).sum::<usize>(), 2000);
        assert!(glyphs
            .iter()
            .flatten()
            .all(|&(_, x, y)| (0..600).contains(&x) && (0..400).contains(&y)));
    }
}

#[test]
fn a_bare_one_cell_table_with_auto_margins_is_centered() {
    let css = "table { margin: 0 auto }";
    let x = |css| {
        inline_pos(
            &page(css, "<table><tr><td>あい</td></tr></table>", false),
            'あ',
            false,
        )
    };
    assert!(x(css) > x("") + 200.0);
}

// 表の組版はセルの中の改ページを読まないので、ページの数で道が分かる。
#[test]
fn a_one_cell_table_keeps_the_table_layout_when_decorated_or_captioned() {
    let breaks = "<p>a</p><p style=\"page-break-before: always\">b</p>";
    let count = |css: &str, caption: &str| {
        let body = format!("<table>{caption}<tr><td>{breaks}</td></tr></table>");
        pages(css, &body, false, 400.0).len()
    };
    assert_eq!(count("", ""), 2);
    assert_eq!(count("td { border: 1px solid }", ""), 1);
    assert_eq!(count("table { background: #eee }", ""), 1);
    assert_eq!(count("tr { background: #eee }", ""), 1);
    assert_eq!(count("table { height: 100px }", ""), 1);
    assert_eq!(count("", "<caption>題</caption>"), 1);
}

/// 1 行目の字の x の幅（左の端と右の端）。
fn extent_of(page: &Page) -> (f32, f32) {
    let xs: Vec<f32> = page
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.x),
            _ => None,
        })
        .collect();
    (
        xs.iter().copied().fold(f32::MAX, f32::min),
        xs.iter().copied().fold(f32::MIN, f32::max),
    )
}

#[test]
fn a_bare_one_cell_table_wraps_in_its_declared_width() {
    let text = "長い文を折り返す。".repeat(10);
    for (css, body) in [
        (
            "table { width: 50%; margin: 0 auto }",
            format!("<p>{text}</p>"),
        ),
        (
            "table { max-width: 260px; margin: 0 auto }",
            format!("<p>{text}</p>"),
        ),
        (
            "table { width: 50%; margin: 0 auto }",
            format!("<p>{text}</p><p style=\"page-break-before: always\">{text}</p>"),
        ),
    ] {
        let body = format!("<table><tr><td>{body}</td></tr></table>");
        let out = pages(css, &body, false, 600.0);
        for page in &out {
            let (left, right) = extent_of(page);
            // 版面は 40 から 560。幅は 260 前後で、中央に寄る。
            assert!(left > 150.0 && right < 450.0, "{css} {left} {right}");
            assert!(right - left > 180.0, "{css} {left} {right}");
        }
    }
}

#[test]
fn a_bare_one_cell_table_in_a_float_or_with_a_wide_spacing_keeps_the_table_layout() {
    let breaks = "<p>a</p><p style=\"page-break-before: always\">b</p>";
    let count = |css: &str, open: &str, close: &str| {
        let body = format!("{open}<table><tr><td>{breaks}</td></tr></table>{close}");
        pages(css, &body, false, 400.0).len()
    };
    assert_eq!(count("", "", ""), 2);
    for css in [
        "table { border-spacing: 20px }",
        "table { overflow: hidden }",
        "table { break-inside: avoid }",
        "div { float: left; width: 200px }",
        "div { column-count: 2 }",
    ] {
        assert_eq!(count(css, "<div>", "</div>"), 1, "{css}");
    }
    assert_eq!(
        count(
            "",
            "<table><colgroup><col style=\"width: 50px\"/></colgroup><tr><td>",
            "</td></tr></table>"
        ),
        1
    );
}

#[cfg(feature = "svg")]
#[test]
fn a_centered_picture_cell_keeps_the_table_layout() {
    let body = "<table><tr><td style=\"text-align: center\">\
                <svg width=\"100\" height=\"50\"><rect width=\"100\" height=\"50\"/></svg>\
                <p>題</p></td></tr></table>";
    let layout = |css: &str| page(css, body, false).items.len();
    let at = |css: &str| inline_pos(&page(css, body, false), '題', false);
    assert_eq!(at(""), at("table { height: 1px }"));
    assert_eq!(layout(""), layout("table { height: 1px }"));
}

/// 全部の字がページの中にあり、ページをまたいで順に並ぶことを確かめ、ページを返す。
fn split_pages(css: &str, body: &str, vertical: bool, text: &str) -> Vec<Page> {
    let out = pages(css, body, vertical, 400.0);
    assert!(out.len() > 2, "{}", out.len());
    let glyphs = glyphs_of(&out);
    let seen: String = glyphs.iter().flatten().map(|g| g.0).collect();
    assert_eq!(seen, text);
    for &(c, x, y) in glyphs.iter().flatten() {
        assert!(
            (0..600).contains(&x) && (0..400).contains(&y),
            "{c} {x} {y}"
        );
    }
    for page in &glyphs {
        let places: std::collections::HashSet<_> = page.iter().map(|g| (g.1, g.2)).collect();
        assert_eq!(places.len(), page.len());
    }
    out
}

/// 同じ字が並ばないように、番号を混ぜた長い文。
fn long_text(prefix: &str) -> String {
    (0..150)
        .map(|i| format!("{prefix}{i}番目の文を読む。"))
        .collect()
}

#[test]
fn a_row_taller_than_a_page_is_split_between_its_lines() {
    let text = long_text("");
    for vertical in [false, true] {
        for css in [
            "td { border: 1px solid }",
            "table { border: 2px solid; background: #eee }",
            "table { border-collapse: collapse } td { border: 1px solid; background: #eee }",
            "td { border: 1px solid; height: 3000px; vertical-align: middle }",
        ] {
            let body = format!("<table><tr><td>{text}</td></tr></table>");
            split_pages(css, &body, vertical, &text);
        }
    }
}

#[test]
fn a_split_row_keeps_the_text_around_it() {
    let text = long_text("");
    let css = "td { border: 1px solid }";
    let inner = format!("<table><tr><td>{text}</td></tr></table>");
    for (body, all) in [
        (
            format!("<table><caption>題</caption><tr><td>{text}</td></tr></table>"),
            format!("題{text}"),
        ),
        (
            format!("<table><thead><tr><th>頭</th></tr></thead><tr><td>{text}</td></tr><tr><td>後</td></tr></table>"),
            format!("頭{text}後"),
        ),
        (
            format!("<table><tr><td rowspan=2>{text}</td></tr></table>"),
            text.clone(),
        ),
        (format!("<table><tr><td>{inner}</td></tr></table>"), text.clone()),
        (
            format!("<p>前</p><table><tr><td>{text}</td></tr></table><p>後</p>"),
            format!("前{text}後"),
        ),
    ] {
        for vertical in [false, true] {
            split_pages(css, &body, vertical, &all);
        }
    }
}

#[test]
fn a_split_cell_has_no_edge_at_the_cuts() {
    let body = format!("<table><tr><td>{}</td></tr></table>", long_text(""));
    for css in [
        "td { border: 1px solid #f00 }",
        "table { border: 1px solid #f00 }",
        "table { border-collapse: collapse } td { border: 1px solid #f00 }",
    ] {
        let out = pages(css, &body, false, 400.0);
        assert!(out.len() > 2);
        let across: Vec<usize> = out.iter().map(|page| lines(page, RED).0).collect();
        let mut expected = vec![0; out.len()];
        expected[0] = 1;
        *expected.last_mut().unwrap() = 1;
        assert_eq!(across, expected, "{css}");
        assert!(out.iter().all(|page| lines(page, RED).1 == 2), "{css}");
    }
}

#[test]
fn a_row_that_fits_an_empty_page_moves_to_the_next_page_whole() {
    let css = "p { margin: 0 } td { border: 1px solid }";
    let body = format!(
        "{}<table><tr><td>{}</td></tr></table>",
        "<p>前</p>".repeat(6),
        "あ".repeat(150)
    );
    let out = pages(css, &body, false, 400.0);
    assert_eq!(out.len(), 2);
    let glyphs = glyphs_of(&out);
    assert!(glyphs[0].iter().all(|g| g.0 == '前'));
}

#[test]
fn splitting_a_long_cell_takes_time_in_proportion_to_its_text() {
    let work = |n: usize| {
        let text: String = (0..n).map(|i| format!("{i}番目の文を読む。")).collect();
        crate::layout::LINE_WORK.set(0);
        let body = format!("<table><tr><td>{text}</td></tr></table>");
        let out = pages("td { border: 1px solid }", &body, false, 400.0);
        (out.len(), crate::layout::LINE_WORK.get())
    };
    let (pages_small, small) = work(200);
    let (pages_large, large) = work(400);
    assert!(pages_large > pages_small + 2, "{pages_small} {pages_large}");
    assert!(small > 0 && large < small * 5 / 2, "{small} {large}");
}

#[test]
fn a_row_of_several_cells_taller_than_a_page_is_split() {
    let (left, right) = (long_text("左"), long_text("右"));
    let body = format!("<table><tr><td>{left}</td><td>{right}</td></tr></table>");
    for vertical in [false, true] {
        for css in [
            "td { border: 1px solid }",
            "table { border-collapse: collapse } td { border: 1px solid }",
        ] {
            let out = pages(css, &body, vertical, 400.0);
            assert!(out.len() > 2);
            let glyphs = glyphs_of(&out);
            let seen = glyphs.iter().map(Vec::len).sum::<usize>();
            assert_eq!(seen, left.chars().count() + right.chars().count());
            for &(c, x, y) in glyphs.iter().flatten() {
                assert!(
                    (0..600).contains(&x) && (0..400).contains(&y),
                    "{c} {x} {y}"
                );
            }
            for page in &glyphs {
                let places: std::collections::HashSet<_> =
                    page.iter().map(|g| (g.1, g.2)).collect();
                assert_eq!(places.len(), page.len());
            }
        }
    }
}

#[test]
fn a_position_in_a_split_row_opens_the_page_that_shows_it() {
    use crate::cache::PaginationCache;
    for columns in [1, 2, 3] {
        for vertical in [false, true] {
            let cells: String = (0..columns)
                .map(|c| format!("<td>{}</td>", long_text(&format!("{c}列"))))
                .collect();
            let table = match columns {
                // 1 列目のセルが次の行まで伸びる組。
                3 => spanning_table(&long_text("左"), &long_text("上"), &long_text("下")),
                _ => format!("<table><tr>{cells}</tr></table>"),
            };
            let body = format!("{table}<p>後の段落</p>");
            let book = BookParts {
                chapters: vec![ChapterPart {
                    href: "c.xhtml".to_string(),
                    xhtml: format!("<html><body>{body}</body></html>").into(),
                    linear: true,
                    ..Default::default()
                }],
                css: "td { border: 1px solid }".to_string(),
                vertical,
                ..Default::default()
            }
            .into_book();
            let settings = LayoutSettings {
                page_width: 600.0,
                page_height: 400.0,
                margin: Some(40.0),
                font_size: 20.0,
                ..LayoutSettings::default()
            };
            let mut session = Engine::new().session(book).unwrap();
            let layout = session.layout(&settings).unwrap();
            let pagination = layout.pagination();
            assert!(layout.pages.len() > 3);
            for (index, page) in layout.pages.iter().enumerate() {
                for item in &page.items {
                    let DisplayItem::Glyph(g) = item else {
                        continue;
                    };
                    let at =
                        crate::BookPosition::new(0, crate::CharOffset::new(g.char_offset as usize));
                    assert_eq!(pagination.page_for_position(at), Some(index), "{}", g.ch);
                    assert_eq!(at.page_in(&layout.pages), Some(index), "{}", g.ch);
                }
            }
            let cache = PaginationCache::from_pagination(&pagination).unwrap();
            let restored = PaginationCache::from_text(&cache.to_text()).unwrap();
            resume_positions_lead_back(&layout.pages, &pagination, &restored, &body);
        }
    }
}

#[test]
fn a_continued_piece_keeps_its_ruby_on_the_page() {
    let text: String = (0..200)
        .map(|i| format!("<ruby>漢<rt>かん</rt></ruby><span style=\"text-emphasis: filled dot\">強{i}</span>の文を読む。"))
        .collect();
    for vertical in [false, true] {
        let body = format!("<table><tr><td>{text}</td></tr></table>");
        let out = pages("td { border: 1px solid }", &body, vertical, 400.0);
        assert!(out.len() > 2);
        for page in &out {
            for item in &page.items {
                let DisplayItem::Glyph(g) = item else {
                    continue;
                };
                // 版面は幅 600、余白 40。
                if vertical {
                    assert!(g.x + g.cell_w <= 560.5, "right {}", g.x + g.cell_w);
                } else {
                    assert!(g.y >= 39.5, "top {}", g.y);
                }
            }
        }
    }
}

/// 縁の無い版面の本。1 升の表の中に、長い文と画像と式とリンクを置く。
fn long_cell_book(vertical: bool) -> crate::Book {
    let text: String = (0..150)
        .map(|i| {
            let extra = if i % 30 == 7 {
                "<img src=\"p.png\" style=\"width:20px;height:60px\"/>\
                 <math><mfrac><mi>a</mi><mi>b</mi></mfrac></math>"
            } else {
                ""
            };
            format!("<a href=\"#t\">{i}番目の文を読む。</a>{extra}")
        })
        .collect();
    let mut parts = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!(
                "<html><body><table id=\"t\"><tr><td>{text}</td></tr></table></body></html>"
            )
            .into(),
            linear: true,
            ..Default::default()
        }],
        css: "td { border: 1px solid }".to_string(),
        vertical,
        ..Default::default()
    };
    parts
        .images
        .insert("OEBPS/p.png".to_string(), white_png().into());
    parts.into_book()
}

fn small_settings() -> LayoutSettings {
    LayoutSettings {
        page_width: 600.0,
        page_height: 400.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    }
}

#[test]
fn a_split_row_keeps_its_images_formulas_and_links_on_the_page() {
    for vertical in [false, true] {
        let book = long_cell_book(vertical);
        let mut session = Engine::new().session(book).unwrap();
        let pages = session.layout(&small_settings()).unwrap().pages;
        assert!(pages.len() > 3);
        let mut images = 0;
        for page in &pages {
            for item in &page.items {
                match item {
                    DisplayItem::Image(image) => {
                        images += 1;
                        let r = image.rect;
                        assert!(r.x >= 39.5 && r.x + r.width <= 560.5, "{r:?}");
                        assert!(r.y >= 39.5 && r.y + r.height <= 360.5, "{r:?}");
                    }
                    DisplayItem::Glyph(g) if g.ch == '番' => {
                        let at = (g.x + g.cell_w / 2.0, g.y + g.cell_h / 2.0);
                        assert!(page.link_at_point((at.0, at.1)).is_some(), "{at:?}");
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(images, 5);
    }
}

#[test]
fn a_tall_row_on_paper_is_not_split() {
    let book = long_cell_book(false);
    let mut fs = crate::fonts::FontSystem::new();
    let shared = crate::layout::RunShared::for_call(None, Default::default()).on_paper();
    let pages = crate::layout::layout_chapter_of(
        &mut fs,
        &book,
        0,
        &small_settings(),
        &Default::default(),
        false,
        &shared,
    )
    .pages;
    assert_eq!(pages.len(), 1);
}

#[test]
fn a_split_row_reads_on_without_a_gap_in_scroll_view() {
    for vertical in [false, true] {
        for mode in [crate::ScrollMode::Flow, crate::ScrollMode::Stacked] {
            let mut session = Engine::new().session(long_cell_book(vertical)).unwrap();
            let strip = session
                .layout_chapter_scroll(0, &small_settings(), mode)
                .unwrap()
                .page;
            let mut places = std::collections::HashSet::new();
            let mut last = None;
            let mut seen = 0;
            for item in &strip.items {
                let DisplayItem::Glyph(g) = item else {
                    continue;
                };
                if g.ch == '番' {
                    seen += 1;
                }
                assert!(places.insert((g.x as i32, g.y as i32)), "{}", g.ch);
                if g.annotation() {
                    continue;
                }
                // 本文の順に、行を積む向きへ進む。
                let along = if vertical { -g.x } else { g.y };
                // 縦組みの積む表示は、帯ごとに右の端へ戻る。
                if g.ch == '目' && !(vertical && mode == crate::ScrollMode::Stacked) {
                    assert!(last.is_none_or(|at| along >= at - 30.0), "{along} {last:?}");
                    last = Some(along);
                }
            }
            assert_eq!(seen, 150);
        }
    }
}

/// 画像のある 1 升の表は、中の段落が中央寄せなら表として組み、題が画像からずれない。
#[test]
fn a_centered_line_under_a_picture_stays_under_it() {
    let mut parts = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: "<html><body><table><tr><td><p><img src=\"p.png\" \
                    style=\"width:100px;height:100px\"/></p>\
                    <p style=\"text-align:center;text-indent:0\">題</p></td></tr></table></body></html>"
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    parts
        .images
        .insert("OEBPS/p.png".to_string(), white_png().into());
    let mut session = Engine::new().session(parts.into_book()).unwrap();
    let page = session.layout(&small_settings()).unwrap().pages.remove(0);
    let image = page
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(i) => Some(i.rect),
            _ => None,
        })
        .expect("画像がある");
    let (x, _) = glyph(&page, '題').expect("題がある");
    let middle = x + 10.0;
    assert!(
        (image.x..=image.x + image.width).contains(&middle),
        "{middle} {image:?}"
    );
}

#[test]
fn a_short_indented_line_in_a_bare_one_cell_table_does_not_wrap() {
    for vertical in [false, true] {
        let out = pages(
            "p { text-indent: 3em }",
            "<table><tr><td><p>短い行です。</p></td></tr></table>",
            vertical,
            400.0,
        );
        let line: std::collections::HashSet<i32> = out[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(if vertical { g.x } else { g.y } as i32),
                _ => None,
            })
            .collect();
        assert_eq!(line.len(), 1, "{vertical} {line:?}");
    }
}

fn one_chapter(css: &str, body: &str, vertical: bool) -> crate::Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        vertical,
        ..Default::default()
    }
    .into_book()
}

/// 全部の字の位置が、その字のあるページを引き、しおりがそのページに戻る。どのページにも字の範囲が
/// 付く。
fn positions_lead_to_their_pages(css: &str, body: &str, vertical: bool) {
    for (index, page) in positions_lead_back_to_pages(css, body, vertical)
        .iter()
        .enumerate()
    {
        assert!(page.char_start < page.char_end, "{index}: {body}");
    }
}

/// 全部の字の位置が、その字のあるページを引き、しおりがそのページに戻る。
fn positions_lead_back_to_pages(css: &str, body: &str, vertical: bool) -> Vec<crate::Page> {
    use crate::cache::PaginationCache;
    let book = one_chapter(css, body, vertical);
    let mut session = Engine::new().session(book).unwrap();
    let layout = session.layout(&small_settings()).unwrap();
    let pagination = layout.pagination();
    assert!(layout.pages.len() > 3, "{body}");
    for (index, page) in layout.pages.iter().enumerate() {
        for item in &page.items {
            let DisplayItem::Glyph(g) = item else {
                continue;
            };
            let at = crate::BookPosition::new(0, crate::CharOffset::new(g.char_offset as usize));
            assert_eq!(pagination.page_for_position(at), Some(index), "{}", g.ch);
            assert_eq!(at.page_in(&layout.pages), Some(index), "{}", g.ch);
        }
    }
    let cache = PaginationCache::from_pagination(&pagination).unwrap();
    let restored = PaginationCache::from_text(&cache.to_text()).unwrap();
    resume_positions_lead_back(&layout.pages, &pagination, &restored, body);
    layout.pages.to_vec()
}

#[test]
fn positions_lead_back_when_the_cells_of_a_split_row_differ_in_length() {
    let long = long_text("長");
    let short = "短い文。";
    let css = "td { border: 1px solid }";
    for vertical in [false, true] {
        for body in [
            format!("<table><tr><td>{long}</td><td>{short}</td></tr></table>"),
            format!("<table><tr><td>{short}</td><td>{long}</td></tr></table>"),
            format!(
                "<table><thead><tr><td>{long}</td><td>{short}</td></tr></thead>\
                 <tbody><tr><td>{short}</td><td>{short}</td></tr></tbody>\
                 <tfoot><tr><td>{short}</td><td>{long}</td></tr></tfoot></table>"
            ),
        ] {
            positions_lead_to_their_pages(css, &body, vertical);
        }
    }
}

/// 欠片の間の、字にならない位置（行末の空白）も、前か後ろの字のページを引く。
#[test]
fn a_position_between_the_pieces_of_a_split_cell_stays_near_its_text() {
    let words = "several plain words fill this line of the cell ".repeat(60);
    let body = format!("<table><tr><td>{words}</td><td>{words}</td></tr></table>");
    let book = one_chapter("td { border: 1px solid }", &body, false);
    let mut session = Engine::new().session(book).unwrap();
    let layout = session.layout(&small_settings()).unwrap();
    let pagination = layout.pagination();
    assert!(layout.pages.len() > 3);
    let mut places: Vec<(u32, usize)> = layout
        .pages
        .iter()
        .enumerate()
        .flat_map(|(index, page)| {
            page.items.iter().filter_map(move |item| match item {
                DisplayItem::Glyph(g) => Some((g.char_offset, index)),
                _ => None,
            })
        })
        .collect();
    places.sort_unstable();
    for pair in places.windows(2) {
        for offset in pair[0].0 + 1..pair[1].0 {
            let at = crate::BookPosition::new(0, crate::CharOffset::new(offset as usize));
            let found = pagination.page_for_position(at).unwrap();
            assert!(
                found == pair[0].1 || found == pair[1].1,
                "{offset}: {found} {pair:?}"
            );
        }
    }
}

#[test]
fn a_tall_row_inside_a_nested_table_or_a_column_block_stays_on_the_page() {
    let long = long_text("中");
    let inner = format!("<table><tr><td>{long}</td></tr></table>");
    for (css, body) in [
        (
            "td { border: 1px solid }",
            format!("<table><tr><td>{inner}</td></tr></table>"),
        ),
        (
            "td { border: 1px solid } div { column-count: 2 }",
            format!("<div>{inner}</div>"),
        ),
    ] {
        let out = pages(css, &body, false, 400.0);
        assert!(out.len() > 3, "{}", out.len());
        let glyphs = glyphs_of(&out);
        assert_eq!(
            glyphs.iter().map(Vec::len).sum::<usize>(),
            long.chars().count()
        );
        for &(c, x, y) in glyphs.iter().flatten() {
            assert!(
                (0..600).contains(&x) && (0..400).contains(&y),
                "{c} {x} {y}"
            );
        }
    }
}

/// 固定レイアウトの本は、紙の版面の 1 枚に組むので、高い行を分けず、全部の字を 1 枚に置く。
#[test]
fn a_tall_row_of_a_fixed_layout_book_is_not_split() {
    use crate::book::FixedLayoutPage;
    let long = long_text("固");
    let book = BookParts {
        fixed_layout: true,
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body><table><tr><td>{long}</td></tr></table></body></html>")
                .into(),
            linear: true,
            ..Default::default()
        }],
        fixed_layout_pages: vec![FixedLayoutPage {
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
            spine_index: 0,
            chapter_index: Some(0),
            href: "OEBPS/c.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(400),
            image: None,
            page_spread: None,
            text_map: None,
        }],
        ..Default::default()
    }
    .into_book();
    let page = Engine::new()
        .session(book)
        .unwrap()
        .fixed_layout_single_page_typeset(0, crate::Size::new(600.0, 400.0), &small_settings())
        .unwrap()
        .page;
    // 紙に収まる字だけが出る。分けていれば、次のページの字はこの紙に無い。
    let glyphs = glyphs_of(std::slice::from_ref(&page));
    assert!(!glyphs[0].is_empty());
    assert!(glyphs[0].iter().all(|g| (0..400).contains(&g.2)));
}

#[test]
fn a_chapter_past_the_limit_of_nodes_is_told() {
    let tags = "<i></i>".repeat(crate::html::MAX_CHAPTER_NODES / 2 + 1);
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body><p>a</p><p>{tags}b</p></body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let laid = Engine::new()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap();
    let kinds: Vec<_> = laid.warnings.iter().map(|w| w.kind).collect();
    assert_eq!(
        kinds,
        [crate::LayoutWarningKind::LimitReached(
            crate::Limit::DisplayItems
        )]
    );
}

/// `rowspan` で次の行まで伸びる組。`long` は左の伸びたセル、`right` は右の 2 行。
fn spanning_table(left: &str, top: &str, bottom: &str) -> String {
    format!(
        "<table><tr><td rowspan=\"2\" class=\"s\">{left}</td><td>{top}</td></tr>\
         <tr><td>{bottom}</td></tr></table>"
    )
}

#[test]
fn a_spanning_group_taller_than_a_page_is_split() {
    let long = long_text("左");
    let (top, bottom) = (long_text("上"), long_text("下"));
    let short = "短い文。";
    for (left, top, bottom) in [
        (long.as_str(), top.as_str(), bottom.as_str()),
        (long.as_str(), short, short),
        (short, top.as_str(), bottom.as_str()),
    ] {
        let body = spanning_table(left, top, bottom);
        let expected = left.chars().count() + top.chars().count() + bottom.chars().count();
        for vertical in [false, true] {
            for css in [
                "td { border: 1px solid }",
                "table { border-collapse: collapse } td { border: 1px solid }",
            ] {
                let out = pages(css, &body, vertical, 400.0);
                assert!(out.len() > 2);
                let glyphs = glyphs_of(&out);
                let seen = glyphs.iter().map(Vec::len).sum::<usize>();
                assert_eq!(seen, expected, "{vertical} {css}");
                for &(c, x, y) in glyphs.iter().flatten() {
                    assert!(
                        (0..600).contains(&x) && (0..400).contains(&y),
                        "{c} {x} {y}"
                    );
                }
                for page in &glyphs {
                    let places: std::collections::HashSet<_> =
                        page.iter().map(|g| (g.1, g.2)).collect();
                    assert_eq!(places.len(), page.len(), "{vertical} {css}");
                }
            }
        }
    }
}

#[test]
fn the_background_of_a_spanning_cell_runs_over_every_piece() {
    let body = spanning_table("短い文。", &long_text("上"), &long_text("下"));
    for vertical in [false, true] {
        let out = pages(
            "td { border: 1px solid } .s { background: #ff0000 }",
            &body,
            vertical,
            400.0,
        );
        assert!(out.len() > 2);
        for page in &out {
            assert!(
                !rects(page, [255, 0, 0, 255]).is_empty(),
                "{vertical}: 続きのページに背景が無い"
            );
        }
    }
}

#[test]
fn a_spanning_group_that_fits_an_empty_page_is_not_split() {
    let filler: String = (0..9).map(|i| format!("<p>{i}段落。</p>")).collect();
    let body = format!(
        "{filler}{}",
        spanning_table("左の文。", "上の文。上の文。", "下の文。下の文。")
    );
    let out = pages(
        "td { border: 1px solid; height: 90px }",
        &body,
        false,
        400.0,
    );
    let table: Vec<usize> = glyphs_of(&out)
        .iter()
        .enumerate()
        .filter(|(_, page)| page.iter().any(|g| "左上下".contains(g.0)))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(table.len(), 1, "{table:?}");
}

/// 伸びたセルが長い形、短い形、次々に伸びる形（鎖）。
fn spanning_shapes() -> Vec<String> {
    let (long, top, bottom) = (long_text("左"), long_text("上"), long_text("下"));
    let chain = format!(
        "<table><tr><td rowspan=\"2\">{}</td><td>短い。</td></tr>\
         <tr><td rowspan=\"2\">{}</td></tr>\
         <tr><td rowspan=\"2\">{}</td></tr>\
         <tr><td>短い。</td></tr></table>",
        long_text("甲"),
        long_text("乙"),
        long_text("丙"),
    );
    vec![
        spanning_table(&long, "短い。", "短い。"),
        spanning_table("短い。", &top, &bottom),
        spanning_table(&long, &top, "短い。"),
        spanning_table(&long, "短い。", &bottom),
        chain,
        format!(
            "<table><thead><tr><th>見出し</th><th>見出し</th></tr></thead>\
             <tbody><tr><td rowspan=\"2\">{long}</td><td>{top}</td></tr>\
             <tr><td>{bottom}</td></tr></tbody></table>"
        ),
    ]
}

#[test]
fn positions_in_a_spanning_group_lead_to_their_pages() {
    for body in spanning_shapes() {
        for vertical in [false, true] {
            positions_lead_back_to_pages("td { border: 1px solid }", &body, vertical);
        }
    }
}

#[test]
fn every_piece_of_a_spanning_group_stays_on_the_page() {
    for body in spanning_shapes() {
        let expected: usize = body
            .split('<')
            .map(|part| part.rsplit('>').next().unwrap_or("").chars().count())
            .sum();
        for vertical in [false, true] {
            for css in [
                "td, th { border: 1px solid }",
                "table { border-collapse: collapse } td, th { border: 1px solid }",
                "table { border-spacing: 8px } td, th { padding: 12px }",
            ] {
                let out = pages(css, &body, vertical, 400.0);
                let glyphs = glyphs_of(&out);
                let seen = glyphs.iter().map(Vec::len).sum::<usize>();
                assert_eq!(seen, expected, "{vertical} {css} {body}");
                for &(c, x, y) in glyphs.iter().flatten() {
                    assert!(
                        (0..600).contains(&x) && (0..400).contains(&y),
                        "{c} {x} {y} {vertical} {css}"
                    );
                }
                for page in &glyphs {
                    let places: std::collections::HashSet<_> =
                        page.iter().map(|g| (g.1, g.2)).collect();
                    assert_eq!(places.len(), page.len(), "{vertical} {css} {body}");
                }
            }
        }
    }
}

#[test]
fn rows_chained_by_row_spans_move_to_the_next_page_together() {
    // 2 行目で始まるセルが 3 行目まで伸びる。3 行目の前ではページを改められないので、組の全部を
    // 次のページへ送る。
    let filler: String = (0..11).map(|i| format!("<p>{i}段落。</p>")).collect();
    let body = format!(
        "{filler}<table><tr><td rowspan=\"2\">甲</td><td>乙</td></tr>\
         <tr><td rowspan=\"2\">丙</td></tr><tr><td>丁</td></tr></table>"
    );
    for height in [380.0, 400.0, 420.0, 440.0] {
        let out = pages(
            "td { border: 1px solid; height: 60px }",
            &body,
            false,
            height,
        );
        let glyphs = glyphs_of(&out);
        let table: Vec<usize> = glyphs
            .iter()
            .enumerate()
            .filter(|(_, page)| page.iter().any(|g| "甲乙丙丁".contains(g.0)))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(table.len(), 1, "{height}: {table:?}");
        for &(c, _, y) in glyphs.iter().flatten() {
            assert!((0..height as i32).contains(&y), "{height} {c} {y}");
        }
    }
}

#[test]
fn a_split_spanning_group_breaks_between_its_rows_as_rows_do() {
    let text = |prefix: &str, count: usize| -> String {
        (0..count)
            .map(|i| format!("{prefix}{i}番目の文を読む。"))
            .collect()
    };
    let (top, bottom) = (text("上", 14), text("下", 14));
    let spanning = spanning_table("短い。", &top, &bottom);
    let plain = format!(
        "<table><tr><td>短い。</td><td>{top}</td></tr><tr><td></td><td>{bottom}</td></tr></table>"
    );
    for css in [
        "td { border: 1px solid }",
        "table { border-collapse: collapse } td { border: 1px solid }",
    ] {
        // 左の列は、分けた組では上から、分けない行では中央に置くので、右の列だけ比べる。
        let right = |body: &str| -> Vec<Vec<(char, i32, i32)>> {
            // 下の行が 1 行も入らない高さの紙にする。
            let mut pages = glyphs_of(&pages(css, body, false, 340.0));
            pages.iter_mut().for_each(|page| page.retain(|g| g.1 > 90));
            pages
        };
        let (spanning, plain) = (right(&spanning), right(&plain));
        assert_eq!(spanning.len(), 2, "{css}");
        // `collapse` は行の高さを整数に切り上げるので、中央に置く普通の行と 1px までずれる。
        let same = |a: &[(char, i32, i32)], b: &[(char, i32, i32)]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.0 == b.0 && a.1 == b.1 && a.2.abs_diff(b.2) <= 1)
        };
        for (spanning, plain) in spanning.iter().zip(&plain) {
            assert!(same(spanning, plain), "{css}");
        }
        assert_eq!(plain.len(), 2, "{css}");
    }
}

#[test]
fn the_border_of_a_split_spanning_cell_is_open_at_the_cuts() {
    let body = spanning_table("短い。", &long_text("上"), &long_text("下"));
    for vertical in [false, true] {
        let out = pages(".s { border: 1px solid #00ff00 }", &body, vertical, 400.0);
        assert!(out.len() > 2);
        for (index, page) in out.iter().enumerate() {
            let edges = rects(page, [0, 255, 0, 255]).len();
            let ends = usize::from(index == 0) + usize::from(index + 1 == out.len());
            assert_eq!(edges, 2 + ends, "{vertical} {index}");
        }
    }
}

/// ページの字（字の大きさの四角。半角の字は送りの幅）と画像が紙の中にあり、互いに重ならない。
/// 0.5px は、座標の丸めの分。
fn assert_glyph_boxes_apart(out: &[Page], size: (f32, f32), context: &str) {
    assert_apart(out, size, None, context);
}

/// 字がすべて出ている。章の組版が失敗すると空のページが返り、重なりやページの数だけの
/// 確認は通ってしまう。
fn assert_letters(out: &[Page], expected: &[(char, usize)], context: &str) {
    for &(ch, count) in expected {
        let seen = out
            .iter()
            .flat_map(|page| &page.items)
            .filter(|item| matches!(item, DisplayItem::Glyph(g) if g.ch == ch))
            .count();
        assert_eq!(seen, count, "{ch} {context}");
    }
}

/// `assert_glyph_boxes_apart` と同じ。`tight` の字どうしの重なりは見ない。
fn assert_apart(out: &[Page], (width, height): (f32, f32), tight: Option<char>, context: &str) {
    for (index, page) in out.iter().enumerate() {
        // 名前、中心、半分の幅と高さ。
        let boxes: Vec<(char, f32, f32, f32, f32)> = page
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some((
                    g.ch,
                    g.x + g.cell_w / 2.0,
                    g.y + g.cell_h / 2.0,
                    g.cell_w.min(g.font_size) / 2.0,
                    g.cell_h.min(g.font_size) / 2.0,
                )),
                DisplayItem::Image(image) => {
                    let r = image.rect;
                    let (w, h) = (r.width / 2.0, r.height / 2.0);
                    Some(('画', r.x + w, r.y + h, w, h))
                }
                _ => None,
            })
            .collect();
        for (n, &(c, x, y, w, h)) in boxes.iter().enumerate() {
            assert!(
                x - w >= -0.5 && y - h >= -0.5 && x + w <= width + 0.5 && y + h <= height + 0.5,
                "紙の外: {c} {x} {y} ページ {index} {context}"
            );
            for &(d, a, b, e, f) in &boxes[n + 1..] {
                assert!(
                    (x - a).abs() >= w + e - 0.5
                        || (y - b).abs() >= h + f - 0.5
                        || (tight == Some(c) && c == d),
                    "重なり: {c} ({x}, {y}) と {d} ({a}, {b}) ページ {index} {context}"
                );
            }
        }
    }
}

/// 字の大きさ、余白、画像、枠の重ね方、行の間のすき間、`rowspan`、空の行を、種を決めた乱数で
/// 変えた表を分ける。字の欠けと重なりに加えて、ページの数と、字の位置が引くページの順を見る。
#[test]
fn split_tables_of_many_shapes_lose_and_overlap_nothing() {
    let mut seed = 7u64;
    let mut rand = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for case in 0..300 {
        let (rows, cols) = (2 + rand(4) as usize, 2 + rand(2) as usize);
        let mut left = vec![0usize; cols];
        let mut body = String::from("<table>");
        let mut expected = 0;
        for r in 0..rows {
            body.push_str("<tr>");
            // 中身も余白も無い行。
            let bare = rand(8) == 0;
            for l in left.iter_mut() {
                if *l > 0 {
                    *l -= 1;
                    continue;
                }
                let span = if rand(3) == 0 {
                    2 + rand(2) as usize
                } else {
                    1
                };
                let span = span.min(rows - r);
                let len = match rand(4) {
                    _ if bare => 0,
                    0 => 0,
                    1 => 3,
                    2 => 10 + rand(60),
                    _ => 40 + rand(300),
                } as usize;
                expected += len;
                let mut content = "あ".repeat(len);
                if rand(8) == 0 && !bare {
                    content.push_str("<img src=\"p.png\" style=\"width: 50px; height: 50px\"/>");
                }
                // 表の行の送りは本の字の大きさで決まるので、送りに収まる大きさにする。
                let size = [11, 14, 17][rand(3) as usize];
                let pad = [1, 7, 16][rand(3) as usize] * u32::from(!bare);
                body.push_str(&format!(
                    "<td rowspan=\"{span}\" style=\"font-size: {size}px; padding: {pad}px\">\
                     {content}</td>"
                ));
                *l = span - 1;
            }
            body.push_str("</tr>");
        }
        body.push_str("</table>");
        let css = [
            "td { border: 1px solid }",
            "table { border-collapse: collapse } td { border: 1px solid }",
            "table { border-spacing: 8px } td { border: 3px solid }",
            "table { border-spacing: 60px } td { border: 1px solid }",
        ][rand(4) as usize];
        let vertical = rand(2) == 0;
        let height = 260.0 + rand(240) as f32;
        let mut parts = BookParts {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css: css.to_string(),
            vertical,
            ..Default::default()
        };
        parts.images.insert("p.png".to_string(), white_png().into());
        let settings = LayoutSettings {
            page_height: height,
            ..small_settings()
        };
        let mut session = Engine::new().session(parts.into_book()).unwrap();
        let layout = session.layout(&settings).unwrap();
        let pagination = layout.pagination();
        let context = format!("{case} 縦 {vertical} 高さ {height} {css} {body}");
        let out = &layout.pages;
        assert!(out.len() < 100, "{} ページ {context}", out.len());
        let mut start = out[0].char_start;
        for (index, page) in out.iter().enumerate() {
            assert!(start <= page.char_start, "ページの順: {index} {context}");
            assert!(page.char_start <= page.char_end, "{index} {context}");
            start = page.char_start;
            for item in &page.items {
                if let DisplayItem::Glyph(g) = item {
                    let at =
                        crate::BookPosition::new(0, crate::CharOffset::new(g.char_offset as usize));
                    assert_eq!(
                        pagination.page_for_position(at),
                        Some(index),
                        "{} {context}",
                        g.char_offset
                    );
                }
            }
        }
        let seen: usize = out
            .iter()
            .flat_map(|page| &page.items)
            .filter(|item| matches!(item, DisplayItem::Glyph(g) if g.ch == 'あ'))
            .count();
        assert_eq!(seen, expected, "{context}");
        assert_glyph_boxes_apart(out, (600.0, height), &context);
    }
}

/// 伸びたセルの行の途中に行の境が来ても、次のページで字が下のセルに掛からない。
#[test]
fn a_cell_that_runs_over_a_row_boundary_stays_inside_its_box() {
    let text = |ch: char, count: usize| ch.to_string().repeat(count);
    for height in (300..420).step_by(9) {
        for count in (30..170).step_by(8) {
            let body = format!(
                "<table><tr><td rowspan=\"2\">{}</td><td style=\"font-size: 27px\">{}</td></tr>\
                 <tr><td rowspan=\"2\">{}</td></tr><tr><td>{}</td></tr></table>",
                text('甲', 700),
                text('乙', count),
                text('丙', 90),
                text('丁', 60),
            );
            let settings = LayoutSettings {
                page_height: height as f32,
                ..small_settings()
            };
            let book = one_chapter("td { border: 1px solid; padding: 3px }", &body, false);
            let mut session = Engine::new().session(book).unwrap();
            let out = session.layout(&settings).unwrap().pages;
            // 上の行の大きい字は、表の行の送りより大きいので、その字どうしは重なる。
            let context = format!("{height} {count}");
            let letters = [('甲', 700), ('乙', count), ('丙', 90), ('丁', 60)];
            assert_letters(&out, &letters, &context);
            assert_apart(&out, (600.0, height as f32), Some('乙'), &context);
        }
    }
}

/// 字の無い所が紙より長い組でも、ページを足し続けない。
#[test]
fn a_spanning_group_with_room_longer_than_a_page_ends() {
    let long = long_text("長");
    for (css, body) in [
        (
            "table { border-bottom: 900px solid }",
            spanning_table("短い。", &long, ""),
        ),
        (
            "table { border-bottom: 900px solid }",
            spanning_table("短い。", &long, "短い。"),
        ),
        (
            ".s { padding-bottom: 900px }",
            spanning_table("短い。", &long, &long),
        ),
        (
            ".top { padding-bottom: 900px }",
            format!(
                "<table><tr><td rowspan=\"2\">短い。</td><td class=\"top\">短い。</td></tr>\
                 <tr><td>{long}</td></tr></table>"
            ),
        ),
    ] {
        // 縦組みで左の枠が行を積む向きになる指定と、横組みの下の枠を、向きに合わせて使う。
        for vertical in [false, true] {
            let css = match (vertical, css.starts_with("table")) {
                (false, true) => "table { border-bottom: 900px solid }",
                (true, true) => "table { border-left: 900px solid }",
                _ => css,
            };
            let css = match vertical {
                true => css.replace("padding-bottom", "padding-left"),
                false => css.to_string(),
            };
            let out = pages(&css, &body, vertical, 400.0);
            assert!(out.len() < 60, "{css} {vertical} {}", out.len());
            for ch in ['長', '短'] {
                assert_letters(&out, &[(ch, body.matches(ch).count())], &css);
            }
        }
    }
}

/// 右から左の表、見出しと `tfoot` の中の組、入れ子の表のあるセル、段組みの中の表。
#[test]
fn spanning_groups_in_other_places_lose_nothing() {
    let long = long_text("長");
    let group = spanning_table(&long, "短い。", &long_text("下"));
    let rows = group
        .trim_start_matches("<table>")
        .trim_end_matches("</table>");
    let nested = spanning_table("<table><tr><td>中の表。</td></tr></table>", &long, "短い。");
    for (css, body) in [
        ("table { direction: rtl }", group.clone()),
        (
            "",
            format!("<table><thead>{rows}</thead><tbody><tr><td>本体。</td></tr></tbody></table>"),
        ),
        (
            "",
            format!("<table><tbody><tr><td>本体。</td></tr></tbody><tfoot>{rows}</tfoot></table>"),
        ),
        ("", nested),
        ("div { column-count: 2 }", format!("<div>{group}</div>")),
    ] {
        let expected = body
            .split('<')
            .map(|part| part.rsplit('>').next().unwrap_or("").chars().count())
            .sum::<usize>();
        for vertical in [false, true] {
            let css = format!("td {{ border: 1px solid }} {css}");
            let out = pages(&css, &body, vertical, 400.0);
            let seen = glyphs_of(&out).iter().map(Vec::len).sum::<usize>();
            assert_eq!(seen, expected, "{vertical} {css} {body}");
            assert_glyph_boxes_apart(&out, (600.0, 400.0), &format!("{vertical} {css}"));
        }
    }
}

/// 固定レイアウトの本は、`rowspan` が次々に続く組も分けず、紙に収まる分を置く。
#[test]
fn a_chained_spanning_table_of_a_fixed_layout_book_is_not_split() {
    use crate::book::FixedLayoutPage;
    let long = long_text("固");
    let filler = "<p>段落。</p>".repeat(5);
    let body = format!(
        "{filler}<table><tr><td rowspan=\"2\">甲</td><td>{long}</td></tr>\
         <tr><td rowspan=\"2\">丙</td></tr><tr><td>丁</td></tr></table>"
    );
    let book = BookParts {
        fixed_layout: true,
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        fixed_layout_pages: vec![FixedLayoutPage {
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
            spine_index: 0,
            chapter_index: Some(0),
            href: "OEBPS/c.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(400),
            image: None,
            page_spread: None,
            text_map: None,
        }],
        ..Default::default()
    }
    .into_book();
    let page = Engine::new()
        .session(book)
        .unwrap()
        .fixed_layout_single_page_typeset(0, crate::Size::new(600.0, 400.0), &small_settings())
        .unwrap()
        .page;
    let glyphs = glyphs_of(std::slice::from_ref(&page));
    assert!(glyphs[0].iter().any(|g| g.0 == '固'));
    assert!(glyphs[0].iter().all(|g| (0..400).contains(&g.2)));
}

/// 見出しの行は、次の本体の行と合わせた組が空のページに収まらないときは、組に入れない。
#[test]
fn a_header_is_not_drawn_into_a_group_taller_than_a_page() {
    let body = format!(
        "<table><thead><tr><th>頭</th><th>頭</th></tr></thead><tbody>\
         <tr><td rowspan=\"2\">{}</td><td>短。</td></tr><tr><td>短。</td></tr></tbody></table>",
        long_text("長")
    );
    let out = pages("th { height: 120px }", &body, false, 400.0);
    let glyphs = glyphs_of(&out);
    let head = glyphs[0].iter().find(|g| g.0 == '頭').expect("見出し").2;
    let first = glyphs[0].iter().find(|g| g.0 == '長').expect("本体").2;
    // 見出しの行は指定の高さを保つので、本体はその下から始まる。
    assert!(first - head > 60, "{head} {first}");
}

/// `collapse` の行の境の切れ目では、境をまたぐ伸びたセルの列に、横の線を引かない。
#[test]
fn a_collapsed_line_at_a_row_boundary_skips_the_spanning_cell() {
    let text = |prefix: &str, count: usize| -> String {
        (0..count)
            .map(|i| format!("{prefix}{i}番目の文を読む。"))
            .collect()
    };
    let body = spanning_table("短い。", &text("上", 14), &text("下", 14));
    let css = "table { border-collapse: collapse } td { border: 2px solid #00ff00 }";
    let out = pages(css, &body, false, 340.0);
    assert_eq!(out.len(), 2);
    for (page, bottom) in [(&out[0], true), (&out[1], false)] {
        let lines: Vec<_> = rects(page, [0, 255, 0, 255])
            .into_iter()
            .filter(|r| r.2 > r.3)
            .collect();
        // 1 ページ目の一番下と、2 ページ目の一番上の線は、右の列だけに引く。
        let edge = match bottom {
            true => lines.iter().map(|r| r.1).fold(f32::MIN, f32::max),
            false => lines.iter().map(|r| r.1).fold(f32::MAX, f32::min),
        };
        for line in lines.iter().filter(|r| (r.1 - edge).abs() < 1.0) {
            assert!(line.0 > 60.0, "{bottom} {line:?}");
        }
    }
}

/// 行の間のすき間が紙より長く、空のページにも置ける長さが無い組でも、ページを足し続けない。
#[test]
fn a_spanning_group_with_gaps_longer_than_a_page_ends() {
    let long = long_text("長");
    for body in [
        format!(
            "<table><tr><td rowspan=\"2\"></td><td></td></tr>\
             <tr><td rowspan=\"2\">{long}</td></tr><tr><td>{long}</td></tr></table>"
        ),
        "<table><tr><td rowspan=\"2\">短。</td><td></td></tr>\
         <tr><td rowspan=\"2\"></td></tr><tr><td>短。</td></tr></table>"
            .to_string(),
    ] {
        for vertical in [false, true] {
            let spacing = if vertical { "900px 0" } else { "0 900px" };
            let css = format!("table {{ border-spacing: {spacing} }} td {{ padding: 0 }}");
            let out = pages(&css, &body, vertical, 400.0);
            assert!(out.len() < 200, "{css} {body} {}", out.len());
            for ch in ['長', '短'] {
                assert_letters(&out, &[(ch, body.matches(ch).count())], &css);
            }
        }
    }
}

#[test]
fn the_pictures_of_row_groups_in_a_collapsed_table_cost_no_more_than_the_rows() {
    let groups = 600;
    let body = format!(
        "<table>{}</table>",
        "<tbody><tr><td>字</td></tr></tbody>".repeat(groups)
    );
    crate::layout::LINE_WORK.set(0);
    let out = pages(
        "table { border-collapse: collapse } tbody { background-image: linear-gradient(red, red) }",
        &body,
        false,
        400.0,
    );
    let work = crate::layout::LINE_WORK.get();
    let pictures = out
        .iter()
        .flat_map(|page| page.items.iter())
        .filter(|item| matches!(item, DisplayItem::Rect(r) if r.effects().gradient.is_some()))
        .count();
    assert_eq!(pictures, groups);
    assert!(work <= groups * 40, "{work}");
}

const DIV_TABLE_CSS: &str = "p { margin: 0 } .t { display: table } .r { display: table-row } .h { display: table-caption } .g { display: table-header-group } \
     .b, caption.b { display: table-caption; caption-side: bottom; font-size: 20px; text-align: left; margin: 0; padding: 0 } \
     .c, td { display: table-cell; border: 1px solid; padding: 3px } .t, table { border-spacing: 0 } .h, caption { font-size: 20px; text-align: left; margin: 0; padding: 0 }";

/// 字の位置が、`<table>` で書いた本と同じになる。
fn same_as_html_table(div: &str, html: &str) {
    for vertical in [false, true] {
        let got = glyphs_of(&pages(DIV_TABLE_CSS, div, vertical, 400.0));
        let want = glyphs_of(&pages(DIV_TABLE_CSS, html, vertical, 400.0));
        assert!(!want.is_empty());
        assert_eq!(got, want, "{vertical} {div}");
    }
}

#[test]
fn a_display_table_of_divs_is_laid_out_as_a_table() {
    let cell = |text: &str| format!("<div class=\"c\">{text}</div>");
    same_as_html_table(
        &format!(
            "<div class=\"t\"><div class=\"r\">{}{}</div><div class=\"r\">{}{}</div></div>",
            cell("左の列"),
            cell("右の列"),
            cell("下の左の長い列の字"),
            cell("下の右")
        ),
        "<table><tr><td>左の列</td><td>右の列</td></tr>\
         <tr><td>下の左の長い列の字</td><td>下の右</td></tr></table>",
    );
}

#[test]
fn display_cells_without_a_row_or_a_table_are_put_in_one() {
    same_as_html_table(
        "<div class=\"t\"><div class=\"c\">一</div><div class=\"c\">二</div></div>",
        "<table><tr><td>一</td><td>二</td></tr></table>",
    );
    same_as_html_table(
        "<div><div class=\"c\">一</div><div class=\"c\">二</div></div><p>後。</p>",
        "<table><tr><td>一</td><td>二</td></tr></table><p>後。</p>",
    );
}

#[test]
fn a_display_cell_of_several_paragraphs_is_one_cell() {
    same_as_html_table(
        "<div class=\"t\"><div class=\"r\"><div class=\"c\"><p>甲の段。</p><p>乙の段。</p></div>\
         <div class=\"c\">丙</div></div></div>",
        "<table><tr><td><p>甲の段。</p><p>乙の段。</p></td><td>丙</td></tr></table>",
    );
}

#[test]
fn an_undecorated_display_table_of_one_cell_stays_blocks() {
    let body =
        "<div class=\"w\"><div class=\"b\"><p>一つ目の段落。</p><p>二つ目の段落。</p></div></div>";
    let css = "p { margin: 0 } .w { display: table } .b { display: table-cell }";
    let plain = "p { margin: 0 }";
    assert_eq!(
        glyphs_of(&pages(css, body, false, 400.0)),
        glyphs_of(&pages(plain, body, false, 400.0))
    );
}

#[test]
fn display_captions_and_row_groups_match_the_html_table() {
    same_as_html_table(
        "<div class=\"t\"><div class=\"h\">表の題</div><div class=\"g\"><div class=\"r\">\
         <div class=\"c\">見出し</div></div></div><div class=\"r\"><div class=\"c\">本体</div></div></div>",
        "<table><caption>表の題</caption><thead><tr><td>見出し</td></tr></thead>\
         <tbody><tr><td>本体</td></tr></tbody></table>",
    );
    same_as_html_table(
        "<div class=\"t\"><div class=\"r\"><div class=\"c\">本体</div></div>\
         <div class=\"b\">下の題</div></div><p>後。</p>",
        "<table><tr><td>本体</td></tr><caption class=\"b\">下の題</caption></table><p>後。</p>",
    );
}

#[test]
fn text_written_straight_into_a_display_table_gets_its_own_cell() {
    same_as_html_table(
        "<div class=\"t\"><div class=\"r\">直書き<div class=\"c\">升</div></div></div>",
        // 名無しの升に、枠と余白は無い。
        "<table><tr><td style=\"border: none; padding: 0\">直書き</td><td>升</td></tr></table>",
    );
}

#[test]
fn a_floated_display_table_keeps_the_old_layout() {
    let body = "<div style=\"float: right\" class=\"t\"><div class=\"c\">甲</div><div class=\"c\">乙</div></div><p>本文。</p>";
    let floated = |css: &str| glyphs_of(&pages(css, body, false, 400.0));
    assert_eq!(
        floated(DIV_TABLE_CSS),
        floated("p { margin: 0 } .c { display: block; border: 1px solid; padding: 3px }")
    );
}

#[test]
fn a_display_table_of_too_many_columns_is_told() {
    let cells = "<div class=\"c\">字</div>".repeat(1100);
    let book = one_chapter(
        DIV_TABLE_CSS,
        &format!("<div class=\"t\">{cells}</div>"),
        false,
    );
    let mut session = Engine::new().session(book).unwrap();
    let layout = session.layout(&small_settings()).unwrap();
    assert!(
        layout
            .warnings
            .iter()
            .any(|w| w.kind == crate::LayoutWarningKind::LimitReached(crate::Limit::TableColumns)),
        "{:?}",
        layout.warnings
    );
}

#[test]
fn a_right_to_left_display_table_matches_the_html_table() {
    let css = format!("{DIV_TABLE_CSS} .t, table {{ direction: rtl }}");
    let cell = |text: &str| format!("<div class=\"c\">{text}</div>");
    let div = format!(
        "<div class=\"t\"><div class=\"r\">{}{}</div><div class=\"r\">{}{}</div></div>",
        cell("一"),
        cell("二"),
        cell("三"),
        cell("四")
    );
    let html = "<table><tr><td>一</td><td>二</td></tr><tr><td>三</td><td>四</td></tr></table>";
    let got = glyphs_of(&pages(&css, &div, false, 400.0));
    assert_eq!(got, glyphs_of(&pages(&css, html, false, 400.0)));
    let x = |ch: char| {
        got[0]
            .iter()
            .find(|g| g.0 == ch)
            .map(|g| g.1)
            .unwrap_or_default()
    };
    assert!(x('一') > x('二'), "{got:?}");
}

/// 固定レイアウトの紙の版面に流し込む 1 ページの字の位置。
fn paper_glyphs(body: &str) -> Vec<Vec<(char, i32, i32)>> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: DIV_TABLE_CSS.to_string(),
        fixed_layout: true,
        fixed_layout_pages: vec![crate::book::FixedLayoutPage {
            spine_index: 0,
            chapter_index: Some(0),
            href: "c.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(400),
            image: None,
            page_spread: None,
            text_map: None,
            has_more_than_image: false,
            reflowable: true,
            stretched: Default::default(),
        }],
        ..Default::default()
    }
    .into_book();
    let mut session = Engine::new().session(book).unwrap();
    glyphs_of(&session.layout(&small_settings()).unwrap().pages)
}

#[test]
fn a_display_table_in_a_fixed_layout_page_matches_the_html_table() {
    let cell = |text: &str| format!("<div class=\"c\">{text}</div>");
    let got = paper_glyphs(&format!(
        "<div class=\"t\"><div class=\"r\">{}{}</div></div>",
        cell("左の列"),
        cell("右の列")
    ));
    assert!(!got[0].is_empty());
    assert_eq!(
        got,
        paper_glyphs("<table><tr><td>左の列</td><td>右の列</td></tr></table>")
    );
}

#[test]
fn a_floated_display_table_of_a_picture_and_a_caption_keeps_the_old_layout() {
    let body = "<div style=\"float: right\" class=\"t\"><div class=\"c\"><img src=\"a.png\" alt=\"図\"/></div>\
                <div class=\"h\">題</div></div><p>本文。</p>";
    let laid = |css: &str| glyphs_of(&pages(css, body, false, 400.0));
    assert_eq!(
        laid(DIV_TABLE_CSS),
        laid(&format!("{DIV_TABLE_CSS} .t, .c, .h {{ display: block }}"))
    );
}

/// 字の位置を、字ごとに引く。
fn place_of(css: &str, body: &str, ch: char) -> (i32, i32) {
    let got = glyphs_of(&pages(css, body, false, 400.0));
    got.iter()
        .flatten()
        .find(|g| g.0 == ch)
        .map(|g| (g.1, g.2))
        .unwrap_or_else(|| panic!("{ch} {got:?}"))
}

/// 枠も余白も無い升の `div` を並べる指定。升が 1 つの表は塊のまま、2 つ以上は表になる。
const BARE_CELLS: &str =
    "p { margin: 0 } .n { display: table-cell } .r { display: table-row } .t { display: table } \
     table { border-spacing: 0 } td { padding: 0 }";

#[test]
fn anonymous_tables_on_both_sides_of_a_block_are_told_apart() {
    let cell = |ch: char| format!("<div class=\"n\">{ch}</div>");
    for (first, second) in [("一", "二三"), ("一二", "三")] {
        let body: String = [first, "段", second]
            .iter()
            .map(|part| match *part {
                "段" => "<p>段</p>".to_string(),
                part => part.chars().map(cell).collect(),
            })
            .collect();
        let got = glyphs_of(&pages(
            BARE_CELLS,
            &format!("<div>{body}</div>"),
            false,
            400.0,
        ));
        let y = |ch: char| got[0].iter().find(|g| g.0 == ch).map(|g| g.2);
        let chars: Vec<char> = format!("{first}{second}").chars().collect();
        let (pair, _) = if first.chars().count() == 2 {
            ((chars[0], chars[1]), chars[2])
        } else {
            ((chars[1], chars[2]), chars[0])
        };
        assert_eq!(y(pair.0), y(pair.1), "{first} {second} {got:?}");
    }
}

#[test]
fn an_anonymous_table_does_not_take_the_direction_of_an_earlier_one() {
    let cells = |a: char, b: char| format!("<div class=\"c\">{a}</div><div class=\"c\">{b}</div>");
    let body = format!(
        "<div style=\"direction: rtl\">{}</div><p>段</p><div>{}</div>",
        cells('一', '二'),
        cells('三', '四')
    );
    let x = |ch: char| place_of(DIV_TABLE_CSS, &body, ch).0;
    assert!(x('一') > x('二'));
    assert!(x('三') < x('四'));
}

#[test]
fn a_display_table_inside_a_wrapping_display_table_is_still_a_table() {
    let inner = "<div class=\"t\"><div class=\"n\">左</div><div class=\"n\">右</div></div>";
    let wrapped =
        format!("<div class=\"t\"><div class=\"n\"><p>前。</p>{inner}<p>後。</p></div></div>");
    let plain = format!("<p>前。</p>{inner}<p>後。</p>");
    let laid = |body: &str| glyphs_of(&pages(BARE_CELLS, body, false, 400.0));
    assert_eq!(laid(&wrapped), laid(&plain));
    assert_eq!(
        place_of(BARE_CELLS, &wrapped, '左').1,
        place_of(BARE_CELLS, &wrapped, '右').1
    );
}

#[test]
fn nested_display_tables_and_html_tables_keep_their_cells() {
    let body = "<div class=\"t\"><div class=\"n\"><div class=\"t\"><div class=\"n\">甲</div>\
                <div class=\"n\">乙</div></div></div><div class=\"n\">丙</div></div>\
                <div class=\"t\"><div class=\"n\"><table><tr><td>丁</td><td>戊</td></tr></table></div>\
                <div class=\"n\">己</div></div>";
    let at = |ch| place_of(BARE_CELLS, body, ch);
    // 中の表の後の升は、`<table>` の入れ子と同じく下の行に出る。
    assert_eq!(at('甲').1, at('乙').1);
    assert!(at('乙').0 > at('甲').0 && at('丙').1 > at('甲').1);
    assert_eq!(at('丁').1, at('戊').1);
    assert!(at('己').0 > at('戊').0);
}

#[test]
fn the_lookahead_for_nested_one_cell_tables_reads_each_block_a_few_times() {
    let depth = 30;
    let open = "<div class=\"t\"><div class=\"n\">".repeat(depth);
    let close = "</div></div>".repeat(depth);
    let body = format!("{open}{}{close}", "<p>字</p>".repeat(200));
    crate::layout::virtual_table_blocks_seen_reset();
    pages(BARE_CELLS, &body, false, 400.0);
    let seen = crate::layout::virtual_table_blocks_seen();
    assert!(seen > 0 && seen <= 3 * 200, "{seen}");
}

/// ページごとの、字の範囲、矩形、リンクの区画。
fn ranges_boxes_and_links(css: &str, body: &str) -> Vec<String> {
    pages(css, body, false, 400.0)
        .iter()
        .map(|page| {
            let boxes: Vec<String> = page
                .items
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Rect(r) => Some(format!("{:?}", r.rect)),
                    _ => None,
                })
                .collect();
            format!(
                "{:?}..{:?} {boxes:?} {:?}",
                page.char_start, page.char_end, page.links
            )
        })
        .collect()
}

/// 中身の無い箱の枠は、表の役でも `display: block` と同じに描く。
#[test]
fn an_empty_display_table_keeps_the_layout_of_an_empty_box() {
    for d in ["table", "table-row", "table-cell"] {
        let body = |d: &str| {
            format!("<p>前。<a href=\"#e\">先</a></p><div id=\"e\" style=\"display:{d};border:2px solid;height:50px\"></div><p>後。</p>")
        };
        let laid = |d: &str| {
            (
                glyphs_of(&pages("p { margin: 0 }", &body(d), false, 400.0)),
                ranges_boxes_and_links("p { margin: 0 }", &body(d)),
            )
        };
        assert_eq!(laid(d), laid("block"), "{d}");
        assert!(pages("p { margin: 0 }", &body(d), false, 400.0)
            .iter()
            .flat_map(|page| page.items.iter())
            .any(|item| matches!(item, DisplayItem::Rect(_))));
    }
}

#[test]
fn the_columns_of_a_display_table_are_read_once() {
    let groups = "<div style=\"display: table-column-group\"></div>".repeat(1000);
    let body = format!(
        "<div class=\"t\">{groups}<div class=\"r\"><div class=\"n\">一</div><div class=\"n\">二</div></div></div>"
    );
    crate::layout::column_elements_seen_reset();
    pages(BARE_CELLS, &body, false, 400.0);
    let seen = crate::layout::column_elements_seen();
    assert!(seen > 0 && seen <= 2 * 1000, "{seen}");
}

#[test]
fn a_display_column_gives_its_width() {
    let body = "<div class=\"t\"><div style=\"display: table-column; width: 300px\"></div>\
                <div class=\"r\"><div class=\"n\">一</div><div class=\"n\">二</div></div></div>";
    let html = "<table><col style=\"width: 300px\"/><tr><td>一</td><td>二</td></tr></table>";
    let x = |body: &str| place_of(BARE_CELLS, body, '二').0;
    assert_eq!(x(body), x(html));
}

#[test]
fn a_display_cell_of_headings_lists_and_pictures_is_one_cell() {
    let inner = "<h2>題</h2><ul><li>甲</li><li>乙</li></ul><p><img src=\"a.png\" alt=\"図\"/></p>";
    same_as_html_table(
        &format!("<div class=\"t\"><div class=\"r\"><div class=\"c\">{inner}</div><div class=\"c\">丙</div></div></div>"),
        &format!("<table><tr><td>{inner}</td><td>丙</td></tr></table>"),
    );
}
