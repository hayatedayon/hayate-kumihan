//! 表のセルの中の段落・見出し・一覧などは、欄の中に縦に並び、行は崩れない。

use crate::book::{chapter_plain_text, BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 組んだ字。`(字, 本文の位置, 横, 縦, 印か)`。
type Placed = (char, u32, f32, f32, bool);

fn book(body: &str, css: &str, vertical: bool) -> crate::Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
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
        .session(book(
            body,
            // セルの中の行の位置を比べるので、縦の位置は上に寄せる（既定は中央）。
            &format!("td{{vertical-align:top}}{css}"),
            vertical,
        ))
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

fn same_row(glyphs: &[Placed], a: char, b: char) {
    let (a_at, b_at) = (find(glyphs, a), find(glyphs, b));
    assert!(
        (a_at.1 - b_at.1).abs() < 8.0 && a_at.0 < b_at.0,
        "{a}{a_at:?} と {b}{b_at:?} が同じ行の左右に無い"
    );
}

fn below(glyphs: &[Placed], upper: char, lower: char) {
    let (u, l) = (find(glyphs, upper), find(glyphs, lower));
    assert!(
        l.1 > u.1 + 1.0,
        "{lower}{l:?} が {upper}{u:?} の下の行に無い"
    );
}

fn markers(glyphs: &[Placed]) -> String {
    glyphs.iter().filter(|g| g.4).map(|g| g.0).collect()
}

fn table(rows: &str) -> String {
    format!("<table>{rows}</table>")
}

#[test]
fn a_block_in_a_cell_stays_in_its_row() {
    for vertical in [false, true] {
        for inner in [
            "<div>a</div>",
            "<p>a</p>",
            "<h3>a</h3>",
            "<blockquote>a</blockquote>",
            "<pre>a</pre>",
            "<div><p>a</p></div>",
        ] {
            let body = table(&format!("<tr><td>{inner}</td><td>b</td></tr>"));
            same_row(&lay(&body, "", vertical), 'a', 'b');
        }
    }
}

#[test]
fn blocks_of_one_cell_are_lines_under_each_other() {
    for vertical in [false, true] {
        let body = table("<tr><td><p>a</p><p>d</p></td><td>c</td></tr><tr><td>e</td></tr>");
        let glyphs = lay(&body, "p{margin:0}", vertical);
        same_row(&glyphs, 'a', 'c');
        below(&glyphs, 'a', 'd');
        below(&glyphs, 'd', 'e');
    }
}

#[test]
fn text_and_blocks_mixed_in_a_cell_are_lines_under_each_other() {
    let body = table("<tr><td>a<div>d</div>e</td><td>c<br/>f</td></tr>");
    let glyphs = lay(&body, "", false);
    same_row(&glyphs, 'a', 'c');
    below(&glyphs, 'a', 'd');
    below(&glyphs, 'd', 'e');
    below(&glyphs, 'c', 'f');
    // ブロックのある欄の後ろの欄も、行の頭から始まる。
    assert!((find(&glyphs, 'a').1 - find(&glyphs, 'c').1).abs() < 1.0);
}

#[test]
fn a_cell_after_a_block_starts_at_the_top_of_the_row() {
    let body = table("<tr><td>a</td><td><div>b</div></td><td><p>c</p></td></tr>");
    let glyphs = lay(&body, "", false);
    same_row(&glyphs, 'a', 'b');
    same_row(&glyphs, 'b', 'c');
}

#[test]
fn spans_and_empty_cells_keep_their_places() {
    let body = table(
        "<tr><td rowspan=\"2\"><div>a</div></td><td colspan=\"2\"><div>b</div></td></tr>\
         <tr><td><div></div></td><td><div>d</div></td></tr>",
    );
    let glyphs = lay(&body, "", false);
    same_row(&glyphs, 'a', 'b');
    below(&glyphs, 'b', 'd');
    assert!(find(&glyphs, 'd').0 > find(&glyphs, 'b').0 + 1.0);
}

#[test]
fn right_to_left_rows_stay_rows() {
    let body = table("<tr><td><div>a</div></td><td>b</td></tr>");
    let glyphs = lay(&body, "html{direction:rtl}", false);
    assert!((find(&glyphs, 'a').1 - find(&glyphs, 'b').1).abs() < 1.0);
}

#[test]
fn lists_in_a_cell_keep_their_markers() {
    for vertical in [false, true] {
        let body = table(
            "<tr><td><ol start=\"3\"><li>a</li><li value=\"7\">d</li></ol></td><td>c</td></tr>",
        );
        let glyphs = lay(&body, "", vertical);
        same_row(&glyphs, 'a', 'c');
        below(&glyphs, 'a', 'd');
        assert_eq!(markers(&glyphs), "3.7.", "{vertical}");
        let body = table("<tr><td><ul><li>a<ul><li>d</li></ul></li></ul></td><td>c</td></tr>");
        // 利用者の余白が無ければ、入れ子の一覧は字下げしない（表の外と同じ）。
        let glyphs = lay(&body, "ul{margin-left:30px;margin-top:30px}", vertical);
        below(&glyphs, 'a', 'd');
        assert_eq!(markers(&glyphs), "・・", "{vertical}");
        // 入れ子の一覧は、行の頭が下がる。
        assert!(
            find(&glyphs, 'd').0 > find(&glyphs, 'a').0 + 1.0,
            "{vertical}"
        );
    }
}

/// 直す前の値。組み方が変わっても、本文と、字が指す位置は変わらない。
const POSITIONS: &[&str] = &[
    "\"a\\n\\u{3000}b\\u{3000}\" 0a 3b",
    "\"a\\nd\\n\\u{3000}c\\u{3000}\\ne\\u{3000}\" 0a 2d 5c 8e",
    "\"a\\nd\\ne\\u{3000}c\\nf\\u{3000}\" 0a 2d 4e 6c 8f",
    "\"a\\nd\\n\\u{3000}\\nc\\n\\u{3000}\" 0a 2d 6c",
    "\"\\u{3000}\\n\\u{3000}b\\u{3000}\" 3b",
    "\"a\\u{3000}b\\u{3000}\" 0a 2b",
    "\"ad\\u{3000}\\nc\\n\\u{3000}\" 0a 1d 4c",
    "\"a\\nd\\ne\\n\\u{3000}\\nc\\n\\u{3000}\" 0a 2d 4e 8c",
    "\"a\\nd\\ne\\n\\u{3000}c\\u{3000}\" 0a 2d 4e 7c",
    "\"x\\ny\\na\\n\\u{3000}b\\u{3000}\\nz\" 0x 2y 4a 7b 10z",
    "\"a\\nd\\n\\u{3000}\\ne\\u{3000}c\\u{3000}\" 0a 2d 6e 8c",
    "\"a\\nd\\u{3000}c\\n\\u{3000}\" 2d 4c",
];

fn positions(body: &str) -> String {
    let mut glyphs: Vec<(u32, char)> = lay(body, "", false)
        .into_iter()
        .filter(|g| !g.4)
        .map(|g| (g.1, g.0))
        .collect();
    glyphs.sort_unstable();
    let placed: Vec<String> = glyphs.iter().map(|(at, c)| format!("{at}{c}")).collect();
    format!(
        "{:?} {}",
        chapter_plain_text(&book(body, "", false).chapters[0]),
        placed.join(" ")
    )
}

const BODIES: &[&str] = &[
    "<table><tr><td><div>a</div></td><td>b</td></tr></table>",
    "<table><tr><td><p>a</p><p>d</p></td><td>c</td></tr><tr><td>e</td></tr></table>",
    "<table><tr><td>a<div>d</div>e</td><td>c<br/>f</td></tr></table>",
    "<table> <tr> <td> <div>a</div> <div>d</div> </td> <td> <p>c</p> </td> </tr> </table>",
    "<table><tr><td><div></div></td><td><div> </div></td><td>b</td></tr></table>",
    "<table><tr><td><div>\u{3000}</div><p>\u{a0}</p>a</td><td>b</td></tr></table>",
    "<table><tr><td>a<hr/>d</td><td><hr/><p>c</p></td></tr></table>",
    "<table><tr><td><h2>a</h2><pre>d\ne</pre></td><td><blockquote>c</blockquote></td></tr></table>",
    "<table><tr><td><ul><li>a<ul><li>d</li></ul>e</li><li></li></ul></td><td>c</td></tr></table>",
    "<p>x</p><table><caption>y</caption><tr><td><div>a</div></td><td>b</td></tr></table><p>z</p>",
    "<table><tr><td><div>a</div><table><tr><td><p>d</p></td></tr></table>e</td><td>c</td></tr></table>",
    "<table><tr><td><div style=\"display:none\">a</div>d</td><td>c<br/></td></tr></table>",
];

#[test]
fn positions_do_not_change() {
    let actual: Vec<String> = BODIES.iter().map(|body| positions(body)).collect();
    assert_eq!(actual, POSITIONS);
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

/// 1 行目の長い字で欄を広くして、2 行目のセルの中の寄せを確かめる。
fn aligned(cell: &str, table_attr: &str, vertical: bool) -> (f32, f32) {
    let body = format!(
        "<table{table_attr}><tr><td>abcdefgh</td><td>x</td></tr><tr><td>{cell}</td><td>y</td></tr></table>"
    );
    let glyphs = lay(&body, "", vertical);
    (find(&glyphs, 'a').0, find(&glyphs, 'z').0)
}

#[test]
fn a_paragraph_in_a_cell_keeps_its_alignment() {
    for vertical in [false, true] {
        let (a, start) = aligned("<p>z</p>", "", vertical);
        let (_, center) = aligned("<p style=\"text-align:center\">z</p>", "", vertical);
        let (_, end) = aligned("<div style=\"text-align:end\"><p>z</p></div>", "", vertical);
        assert!(
            center > a + 5.0 && end > center + 5.0,
            "寄せが効かない: {a} {start} {center} {end}"
        );
        // 段落の後ろの塊と、隣のセルは先頭に戻る。
        let body = "<table><tr><td>abcdefgh</td><td>x</td></tr><tr><td>\
                    <p style=\"text-align:end\">z</p><div>q</div></td><td>y</td></tr></table>";
        let glyphs = lay(body, "", vertical);
        assert!((find(&glyphs, 'q').0 - find(&glyphs, 'a').0).abs() < 1.0);
        assert!((find(&glyphs, 'y').0 - find(&glyphs, 'x').0).abs() < 1.0);
    }
}

#[test]
fn a_paragraph_in_a_right_to_left_cell_starts_at_the_right() {
    let (a, z) = aligned("<p>z</p>", " dir=\"rtl\"", false);
    assert!(z > a + 30.0, "右に寄らない: {a} {z}");
}

/// 段落の無いセルも、セルの寄せの指定に従う。
#[test]
fn a_cell_without_blocks_follows_its_alignment() {
    for vertical in [false, true] {
        let body =
            "<table><tr><td>abcdefgh</td></tr><tr><td style=\"text-align:end\">z</td></tr></table>";
        let glyphs = lay(body, "", vertical);
        assert!(find(&glyphs, 'z').0 > find(&glyphs, 'a').0 + 30.0);
    }
}

/// 章 1 つの本を組んだ全部のページ。絵 `a.png` は `image` の大きさの白い絵。
fn pages(body: &str, css: &str, vertical: bool, image: (u32, u32)) -> Vec<crate::display::Page> {
    let mut book = book(body, css, vertical);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(image.0, image.1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    book.insert_image("OEBPS/a.png", png.into_inner());
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(40.0),
        ..LayoutSettings::default()
    };
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

#[test]
fn adjacent_tables_keep_their_own_columns() {
    for vertical in [false, true] {
        let alone = lay("<table><tr><td>p</td><td>q</td></tr></table>", "", vertical);
        for body in [
            "<table><tr><td>abcdefgh</td><td>x</td></tr></table>\
             <table><tr><td>p</td><td>q</td></tr></table>",
            "<table><tr><td><p>abcdefgh</p></td><td>x</td></tr></table>\
             <table><tr><td><p>p</p></td><td>q</td></tr></table>",
        ] {
            let glyphs = lay(body, "", vertical);
            let gap = |g: &[Placed]| find(g, 'q').0 - find(g, 'p').0;
            assert!(
                (gap(&glyphs) - gap(&alone)).abs() < 1.0,
                "後ろの表の列が前の表の列の幅になる: {} {}",
                gap(&glyphs),
                gap(&alone)
            );
        }
    }
}

#[test]
fn a_rule_in_a_cell_takes_its_own_line() {
    for vertical in [false, true] {
        let found = pages(
            "<table><tr><td>a<hr/>d</td><td>c</td></tr></table>",
            "",
            vertical,
            (1, 1),
        );
        let across = |x: f32, y: f32| if vertical { -x } else { y };
        let mut at = [0.0f32; 2];
        for item in &found[0].items {
            match item {
                DisplayItem::Glyph(g) if g.ch == 'a' => at[0] = across(g.x, g.y),
                DisplayItem::Glyph(g) if g.ch == 'd' => at[1] = across(g.x, g.y),
                _ => {}
            }
        }
        let rule = found[0]
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Rect(r) if r.rect.width.min(r.rect.height) < 4.0 => {
                    Some(if vertical {
                        -(r.rect.x + r.rect.width / 2.0)
                    } else {
                        r.rect.y + r.rect.height / 2.0
                    })
                }
                _ => None,
            })
            .expect("罫線がある");
        assert!(
            rule > at[0] + 4.0 && rule < at[1] - 4.0,
            "罫線が字の行に重なる: {} {rule} {}",
            at[0],
            at[1]
        );
    }
}

#[test]
fn a_hanging_indent_stays_inside_the_cell() {
    let body = "<table><tr><td>a</td></tr><tr><td>\
                <p style=\"padding-left:1em;text-indent:-1em\">z</p></td></tr></table>";
    let glyphs = lay(body, "", false);
    assert!(find(&glyphs, 'z').0 >= find(&glyphs, 'a').0 - 0.5);
}

#[test]
fn page_breaks_inside_a_cell_do_not_split_the_row() {
    for vertical in [false, true] {
        for inner in [
            "<h2 style=\"page-break-before:always\">a</h2>",
            "<p style=\"page-break-after:always\">a</p>",
            "<div style=\"page: other\">a</div>",
        ] {
            let body = table(&format!("<tr><td>{inner}</td><td>b</td></tr>"));
            same_row(&lay(&body, "", vertical), 'a', 'b');
        }
    }
}

#[test]
fn a_paragraph_in_a_cell_is_not_indented_by_default() {
    for vertical in [false, true] {
        let body = "<table><tr><td>a</td></tr><tr><td><p>z</p></td></tr></table>";
        let plain = lay(body, "", vertical);
        assert!((find(&plain, 'z').0 - find(&plain, 'a').0).abs() < 0.5);
        let written = lay(body, "p{text-indent:1em}", vertical);
        assert!(find(&written, 'z').0 > find(&written, 'a').0 + 5.0);
    }
}

#[test]
fn an_image_in_a_paragraph_stays_in_its_cell() {
    for vertical in [false, true] {
        for (inner, size) in [
            ("<p><img src=\"a.png\"/></p>", (100, 100)),
            ("<div><img src=\"a.png\"/></div>", (100, 100)),
            ("<p><img src=\"a.png\"/></p>", (3000, 300)),
        ] {
            let body = format!(
                "<table><tr><td>a</td><td>b</td></tr><tr><td>{inner}</td><td>c</td></tr>\
                 <tr><td>d</td><td>e</td></tr></table>"
            );
            // 大きい絵は、行の向きに長くする。
            let size = match vertical && size.0 != size.1 {
                true => (size.1, size.0),
                false => size,
            };
            let found = pages(&body, "", vertical, size);
            assert_eq!(found.len(), 1, "{inner}");
            let across = |x: f32, y: f32| if vertical { -x } else { y };
            let glyph = |c: char| {
                found[0]
                    .items
                    .iter()
                    .find_map(|item| match item {
                        DisplayItem::Glyph(g) if g.ch == c => Some(g.clone()),
                        _ => None,
                    })
                    .expect("字がある")
            };
            let rect = found[0]
                .items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Image(i) => Some(i.rect),
                    _ => None,
                })
                .expect("絵がある");
            let (start, end) = if vertical {
                (-(rect.x + rect.width), -rect.x)
            } else {
                (rect.y, rect.y + rect.height)
            };
            let c = glyph('c');
            let (d, e) = (glyph('d'), glyph('e'));
            assert!(
                start > across(glyph('a').x, glyph('a').y),
                "{inner}: 上の行に重なる"
            );
            assert!(end < across(d.x, d.y) + 1.0, "{inner}: 下の行に重なる");
            // 画像の分だけ行が伸びる。同じ分を二度足さないので、画像の行は、画像の長さと
            // 画像の無い行 1 つ分の高さより高くならない。
            let plain = across(c.x, c.y) - across(glyph('a').x, glyph('a').y);
            let pictured = across(d.x, d.y) - across(c.x, c.y);
            assert!(
                pictured < (end - start) + plain,
                "{inner}: 絵の下が空きすぎる {pictured} {plain} {}",
                end - start
            );
            assert!(across(c.x, c.y) < across(e.x, e.y));
            let (along, limit) = if vertical {
                (rect.y + rect.height, glyph('c').y)
            } else {
                (rect.x + rect.width, c.x)
            };
            assert!(
                along <= limit + 1.0,
                "{inner}: 隣の欄に重なる {along} {limit}"
            );
        }
    }
}

#[test]
fn a_float_in_a_cell_keeps_the_row() {
    for vertical in [false, true] {
        let body = "<p><span style=\"float:left\">f</span></p><table><tr><td>\
                    <div style=\"float:left\">a</div>b</td><td>c</td></tr></table>";
        let glyphs = lay(body, "", vertical);
        same_row(&glyphs, 'a', 'c');
        below(&glyphs, 'a', 'b');
    }
}

#[test]
fn a_reversed_list_in_a_cell_counts_down() {
    for vertical in [false, true] {
        let body = table("<tr><td><ol reversed=\"reversed\"><li>a</li><li>b</li></ol></td></tr>");
        assert_eq!(markers(&lay(&body, "", vertical)), "2.1.");
    }
}

/// 長い表の見出し行と足の行は、ページを分けても行のまま出る。
#[test]
fn a_long_table_keeps_its_rows_on_later_pages() {
    let rows: String = (0..60)
        .map(|_| "<tr><td><p>r</p></td><td>s</td></tr>")
        .collect();
    let body = format!(
        "<table><thead><tr><th><p>h</p></th><th>i</th></tr></thead><tbody>{rows}</tbody>\
         <tfoot><tr><td><p>t</p></td><td>u</td></tr></tfoot></table>"
    );
    let found = pages(&body, "", false, (1, 1));
    assert!(found.len() > 1);
    let count = |c: char| {
        found
            .iter()
            .flat_map(|page| &page.items)
            .filter(|item| matches!(item, DisplayItem::Glyph(g) if g.ch == c))
            .count()
    };
    assert_eq!(
        (count('r'), count('s'), count('t'), count('u')),
        (60, 60, 1, 1)
    );
    for page in &found {
        let of = |c: char| {
            page.items
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == c => Some(g.y),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let (r, s) = (of('r'), of('s'));
        assert_eq!(r.len(), s.len());
        assert!(r.iter().zip(&s).all(|(a, b)| (a - b).abs() < 8.0));
    }
}

/// 1 つの行の区切りや塊を増やしても、組む仕事は大きさに比例する。
#[test]
fn a_row_with_many_blocks_is_not_quadratic() {
    let time = |body: String| {
        let source = book(&body, "", false);
        let mut session = Engine::new().session(source).unwrap();
        let start = std::time::Instant::now();
        session.layout(&LayoutSettings::default()).unwrap();
        start.elapsed()
    };
    crate::test_scaling::assert_not_quadratic("1 つの行の区切りの数", 1_000, |n| {
        time(table(&format!("<tr><td>{}</td></tr>", "a<hr/>".repeat(n))))
    });
    crate::test_scaling::assert_not_quadratic("1 つのセルの塊の数", 1_000, |n| {
        time(table(&format!(
            "<tr><td>{}</td></tr>",
            "<p>a</p>".repeat(n)
        )))
    });
    crate::test_scaling::assert_not_quadratic("1 つの行のセルの数", 1_000, |n| {
        time(table(&format!(
            "<tr>{}</tr>",
            "<td><p>a</p></td>".repeat(n)
        )))
    });
}

#[test]
fn a_bottom_caption_stays_with_its_table_when_another_table_follows() {
    for vertical in [false, true] {
        let glyphs = lay(
            "<table><caption>z</caption><tr><td>a</td></tr></table>\
             <table><tr><td>p</td></tr></table>",
            "caption{caption-side:bottom}",
            vertical,
        );
        below(&glyphs, 'a', 'z');
        below(&glyphs, 'z', 'p');
    }
}

/// 行を重ねる向きの、画像の始まりと終わりと、字の位置。
fn image_and_glyphs(
    page: &crate::display::Page,
    vertical: bool,
) -> ((f32, f32), impl Fn(char) -> f32 + '_) {
    let rect = page
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(i) => Some(i.rect),
            _ => None,
        })
        .expect("絵がある");
    let image = if vertical {
        (-(rect.x + rect.width), -rect.x)
    } else {
        (rect.y, rect.y + rect.height)
    };
    let across = move |c: char| {
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == c => Some(if vertical { -g.x } else { g.y }),
                _ => None,
            })
            .expect("字がある")
    };
    (image, across)
}

#[test]
fn an_image_in_a_spanning_cell_does_not_cover_the_next_row() {
    for vertical in [false, true] {
        let body = "<table><tr><td rowspan=\"2\"><p><img src=\"a.png\"/></p></td><td>b</td></tr>\
                    <tr><td>c</td></tr><tr><td>d</td><td>e</td></tr></table>";
        let size = if vertical { (200, 60) } else { (60, 200) };
        let found = pages(body, "", vertical, size);
        let (image, across) = image_and_glyphs(&found[0], vertical);
        assert!(
            image.1 < across('d') + 1.0,
            "{vertical} {image:?} {}",
            across('d')
        );
    }
}

#[test]
fn an_image_as_tall_as_the_page_fits_with_the_padding_of_its_cell() {
    for vertical in [false, true] {
        let size = if vertical { (3000, 100) } else { (100, 3000) };
        let body = "<table><tr><td><p><img src=\"a.png\"/></p></td></tr></table>";
        let found = pages(body, "td{padding:30px;border:4px solid}", vertical, size);
        assert_eq!(found.len(), 1, "{vertical}");
        let rect = found[0]
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Image(i) => Some(i.rect),
                _ => None,
            })
            .expect("絵がある");
        // 紙の 600 から余白の 40 を引いた中に、セルの余白の分を残して収まる。
        if vertical {
            assert!(rect.x >= 70.0 - 1.0, "{rect:?}");
        } else {
            assert!(rect.y + rect.height <= 530.0 + 1.0, "{rect:?}");
        }
    }
}

#[test]
fn an_inline_block_in_a_paragraph_stays_in_its_cell() {
    for vertical in [false, true] {
        let glyphs = lay(
            "<table><tr><td><p>a<span style=\"display:inline-block\">b</span>c</p></td>\
             <td>d</td></tr></table>",
            "",
            vertical,
        );
        same_row(&glyphs, 'a', 'b');
        same_row(&glyphs, 'b', 'c');
        same_row(&glyphs, 'c', 'd');
    }
}

#[test]
fn a_list_marker_stays_with_its_text_in_a_narrow_column() {
    let long = "<td>かきくけこさしすせそたちつてと</td>".repeat(12);
    for vertical in [false, true] {
        let body = table(&format!("<tr><td><ul><li>あ</li></ul></td>{long}</tr>"));
        let glyphs = lay(&body, "ul{margin:0;padding:0}", vertical);
        same_row(&glyphs, '・', 'あ');
    }
}

#[test]
fn a_list_margin_in_a_right_to_left_cell_moves_the_text_away_from_the_right() {
    // 2 行目の長いセルが欄の幅を決めるので、右の端は動かない。
    let body =
        table("<tr><td><ul><li>あ</li></ul></td></tr><tr><td>かきくけこさしすせそ</td></tr>");
    let at = |right: u32| {
        let css = format!("html{{direction:rtl}} ul{{margin:0 {right}px 0 0;padding:0}}");
        find(&lay(&body, &css, false), 'あ').0
    };
    let (flush, indented) = (at(0), at(40));
    assert!((flush - indented - 40.0).abs() < 1.0, "{flush} {indented}");
}

/// 長いセルが並び、一覧の欄が行頭の印と 1 字の幅まで狭くなる表。
fn crowded(first: &str) -> String {
    let long = "<td>かきくけこさしすせそたちつてと</td>".repeat(12);
    table(&format!("<tr><td>{first}</td>{long}</tr>"))
}

#[test]
fn a_list_marker_stays_with_its_text_in_an_indented_list() {
    for css in ["", "ul{margin:0;padding:0} li{text-indent:16px}"] {
        let glyphs = lay(&crowded("<ul><li>あいう</li></ul>"), css, false);
        same_row(&glyphs, '・', 'あ');
    }
}

#[test]
fn a_list_item_split_by_a_rule_is_not_glued_after_the_marker() {
    let body = crowded("<ul><li>あ<hr/>うえおか</li></ul>");
    let glyphs = lay(&body, "ul{margin:0;padding:0} li{text-indent:1px}", false);
    below(&glyphs, 'あ', 'う');
    let (u, e) = (find(&glyphs, 'う'), find(&glyphs, 'え'));
    assert!((u.1 - e.1).abs() < 1.0, "{u:?} {e:?}");
}

#[test]
fn an_indent_wider_than_its_cell_leaves_room_for_a_character() {
    let body = table("<tr><td class=\"n\"><ul><li>あい</li></ul></td><td>か</td></tr>");
    for dir in ["ltr", "rtl"] {
        let css = format!(
            "html{{direction:{dir}}} table{{table-layout:fixed;width:400px;background:#eee}} \
             td.n{{width:40px}} ul{{margin:0 400px;padding:0;list-style:none}}"
        );
        let glyphs = lay(&body, &css, false);
        for c in ['あ', 'い'] {
            let x = find(&glyphs, c).0;
            // 右から左の表は、列が右から並ぶ。
            let range = match dir {
                "rtl" => 511.0..=560.0,
                _ => 40.0..=68.0,
            };
            assert!(range.contains(&x), "{dir} {c} {x}");
        }
    }
}

#[test]
fn a_bottom_caption_of_a_nested_table_does_not_split_the_outer_table() {
    let body = "<table><tr><td><table><caption style=\"caption-side:bottom\">題</caption>\
                <tr><td>い</td></tr></table></td><td>う</td></tr><tr><td>え</td><td>お</td></tr></table>";
    let glyphs = lay(body, "", false);
    below(&glyphs, 'お', '題');
    let (inner, after) = (find(&glyphs, 'う'), find(&glyphs, 'お'));
    assert!((inner.0 - after.0).abs() < 1.0, "{inner:?} {after:?}");
}

#[test]
fn a_bottom_caption_comes_before_the_page_break_of_the_next_table() {
    let body =
        "<table><caption style=\"caption-side:bottom\">題</caption><tr><td>あ</td></tr></table>\
                <table><tr class=\"b\"><td>い</td></tr></table>";
    let found = pages(body, "tr.b{page-break-before:always}", false, (8, 8));
    let on = |page: &crate::display::Page, c: char| {
        page.items
            .iter()
            .any(|i| matches!(i, DisplayItem::Glyph(g) if g.ch == c))
    };
    assert!(found.len() == 2 && on(&found[0], '題') && on(&found[1], 'い'));
}

#[test]
fn a_tall_spanning_cell_of_text_in_vertical_text_does_not_cover_the_next_row() {
    let body = table(
        "<tr><td rowspan=\"2\">一<br/>二<br/>三<br/>四<br/>五<br/>六</td><td>b</td></tr>\
         <tr><td>c</td></tr><tr><td>d</td><td>e</td></tr>",
    );
    let glyphs = lay(&body, "", true);
    below(&glyphs, '六', 'd');
}

#[test]
fn a_rule_in_a_right_to_left_cell_splits_the_lines_of_a_list_item() {
    let body = table("<tr><td><ul><li>ああ<hr/>いい</li></ul></td></tr>");
    let css = "html{direction:rtl} ul{margin:0 40px 0 0;padding:0;list-style:none}";
    let glyphs = lay(&body, css, false);
    below(&glyphs, 'あ', 'い');
    assert!((find(&glyphs, 'あ').0 - find(&glyphs, 'い').0).abs() < 1.0);
}

#[test]
fn a_break_and_a_ruby_in_a_right_to_left_cell_keep_the_margin() {
    let body = table(
        "<tr><td><ul><li><ruby>漢<rt>か</rt></ruby><br/>いう</li></ul></td></tr>\
         <tr><td>かきくけこさしすせそ</td></tr>",
    );
    let at = |right: u32| {
        let css =
            format!("table{{border-spacing:0}} html{{direction:rtl}} ul{{margin:0 {right}px 0 0;padding:0;list-style:none}}");
        let glyphs = lay(&body, &css, false);
        below(&glyphs, '漢', 'い');
        (find(&glyphs, '漢').0, find(&glyphs, 'う').0)
    };
    let (flush, indented) = (at(0), at(40));
    assert!((flush.0 - indented.0 - 40.0).abs() < 1.0);
    assert!((flush.1 - indented.1 - 40.0).abs() < 1.0);
}

#[test]
fn an_image_in_a_cell_keeps_its_size_in_a_scrolled_layout() {
    let mut book = book(
        "<table><tr><td><p><img src=\"a.png\"/></p></td></tr></table>",
        "",
        false,
    );
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(200, 100)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    book.insert_image("OEBPS/a.png", png.into_inner());
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(40.0),
        ..LayoutSettings::default()
    };
    let page = Engine::new()
        .session(book)
        .unwrap()
        .layout_chapter_scroll(0, &settings, crate::ScrollMode::Flow)
        .unwrap()
        .page;
    let rect = page
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(i) => Some(i.rect),
            _ => None,
        })
        .expect("絵がある");
    assert!((rect.width - 200.0).abs() < 0.5, "{rect:?}");
}

fn caption_tables(css: &str, a_top: bool, vertical: bool) -> Vec<Placed> {
    let first = if a_top {
        "caption-side:top"
    } else {
        "caption-side:bottom"
    };
    let body = format!(
        "<table><caption style=\"caption-side:bottom\">甲</caption><tr><td>a</td></tr></table>\
         <table><caption style=\"{first}\">乙</caption><tr><td>p</td></tr></table>"
    );
    lay(&body, css, vertical)
}

#[test]
fn a_bottom_caption_stays_with_its_table_when_the_next_table_starts_with_a_caption() {
    for vertical in [false, true] {
        let glyphs = caption_tables("", true, vertical);
        below(&glyphs, 'a', '甲');
        below(&glyphs, '甲', '乙');
        below(&glyphs, '乙', 'p');
    }
}

#[test]
fn bottom_captions_of_tables_in_a_row_stay_with_their_own_table() {
    for vertical in [false, true] {
        let glyphs = caption_tables("", false, vertical);
        below(&glyphs, 'a', '甲');
        below(&glyphs, '甲', 'p');
        below(&glyphs, 'p', '乙');
    }
}

#[test]
fn a_second_caption_of_the_outer_table_does_not_end_it() {
    let body = "<table><tr><td><table><caption style=\"caption-side:bottom\">内</caption>\
                <tr><td>い</td></tr></table></td></tr>\
                <caption style=\"caption-side:bottom\">外</caption>\
                <tr><td>え</td></tr></table>";
    let glyphs = lay(body, "", false);
    below(&glyphs, 'え', '内');
    below(&glyphs, '内', '外');
}

/// 幅を決めた欄 `n` と、その右の欄 `か`。
fn fixed_cell(cell: &str, css: &str) -> Vec<Placed> {
    let body = table(&format!("<tr><td class=\"n\">{cell}</td><td>か</td></tr>"));
    let css = format!("table{{table-layout:fixed;background:#eee}} {css}");
    lay(&body, &css, false)
}

#[test]
fn an_indent_and_a_margin_in_a_right_to_left_cell_do_not_leave_an_empty_line() {
    let css = "html{direction:rtl} td.n{width:40px} ul{margin:0 400px;padding:0;list-style:none} \
               li{text-indent:400px}";
    let glyphs = fixed_cell("<ul><li>あい</li></ul>", css);
    let (first, other) = (find(&glyphs, 'あ').1, find(&glyphs, 'か').1);
    assert!((first - other).abs() < 8.0, "{first} {other}");
}

#[test]
fn a_large_character_keeps_room_in_a_cell_narrowed_by_an_indent() {
    let row = "<td><ul><li>あ</li></ul></td>".repeat(10);
    let css = "td{font-size:32px;padding:1px} ul{margin:0;padding:0;list-style:none} \
               li{text-indent:400px}";
    let glyphs = lay(&table(&format!("<tr>{row}</tr>")), css, false);
    // 空きが広すぎると、字下げだけの行ができ、字は字下げの無い次の行へ移る。
    let first = find(&glyphs, 'あ').0;
    assert!(first > 40.0 + 5.0, "{first}");
    let last = glyphs.iter().map(|g| g.2).fold(0.0, f32::max);
    assert!(last + 32.0 <= 560.5, "{last}");
}

#[test]
fn a_justified_line_with_a_margin_in_a_right_to_left_cell_reaches_its_end() {
    let body =
        table("<tr><td class=\"n\"><ul><li>かきくけこさしすせそたちつてと</li></ul></td></tr>");
    let end = |right: u32| {
        let css = format!(
            "html{{direction:rtl}} table{{table-layout:fixed}} td.n{{width:{}px;padding:0}} \
             ul{{margin:0 {right}px 0 0;padding:0;list-style:none}} li{{text-align:justify}}",
            216 + right
        );
        let glyphs = lay(&body, &css, false);
        let first = find(&glyphs, 'か');
        glyphs
            .iter()
            .filter(|g| (g.3 - first.1).abs() < 8.0)
            .map(|g| g.2 - first.0)
            .fold(0.0, f32::max)
    };
    let (flush, indented) = (end(0), end(40));
    assert!(flush > 11.0 * 16.0 + 4.0, "{flush} {indented}");
    assert!((flush - indented).abs() < 0.5, "{flush} {indented}");
}

#[test]
fn a_default_list_margin_in_a_right_to_left_cell_is_on_the_right() {
    let body =
        table("<tr><td><ul><li>あ</li></ul></td></tr><tr><td>かきくけこさしすせそ</td></tr>");
    let at = |css: &str| {
        let css = format!("html{{direction:rtl}} ul{{list-style:none}} {css}");
        find(&lay(&body, &css, false), 'あ').0
    };
    let (plain, default) = (at("ul{margin:0;padding:0}"), at(""));
    assert!(plain - default > 8.0, "{plain} {default}");
}

#[test]
fn a_warichu_and_a_formula_on_its_own_line_keep_the_margin_of_a_right_to_left_cell() {
    let formula = "<math display=\"block\" xmlns=\"http://www.w3.org/1998/Math/MathML\">\
                   <mn>1</mn><mo>+</mo><mn>2</mn></math>";
    let body = table(&format!(
        "<tr><td><ul><li><span class=\"warichu\">上下</span>{formula}</li></ul></td></tr>\
         <tr><td>かきくけこさしすせそ</td></tr>"
    ));
    let at = |right: u32| {
        let css =
            format!("table{{border-spacing:0}} html{{direction:rtl}} ul{{margin:0 {right}px 0 0;padding:0;list-style:none}}");
        let glyphs = lay(&body, &css, false);
        (find(&glyphs, '上').0, find(&glyphs, '2').0)
    };
    let (flush, indented) = (at(0), at(40));
    assert!(
        (flush.0 - indented.0 - 40.0).abs() < 1.0,
        "{flush:?} {indented:?}"
    );
    // 中央に置く式は、空けた長さの半分だけ動く。
    assert!(
        (flush.1 - indented.1 - 20.0).abs() < 1.0,
        "{flush:?} {indented:?}"
    );
}

#[test]
fn a_formula_in_a_right_to_left_cell_widens_its_column_by_the_margin() {
    let formula = "<math xmlns=\"http://www.w3.org/1998/Math/MathML\">\
                   <msqrt><mn>123456</mn></msqrt></math>";
    let long = "<td>かきくけこさしすせそたちつてと</td>".repeat(12);
    let body = table(&format!(
        "<tr><td><ul><li>{formula}</li></ul></td>{long}</tr>"
    ));
    let size = |right: u32| {
        let css =
            format!("table{{border-spacing:0}} html{{direction:rtl}} ul{{margin:0 {right}px 0 0;padding:0;list-style:none}}");
        let book = book(&body, &css, false);
        let settings = LayoutSettings {
            page_width: 600.0,
            page_height: 600.0,
            margin: Some(40.0),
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
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == '1' => Some(g.font_size),
                _ => None,
            })
            .expect("字がある")
    };
    // 列の幅と字の大きさの計算の丸めの差は許す。
    let (flush, indented) = (size(0), size(40));
    assert!((flush - indented).abs() < 0.01, "{flush} {indented}");
}

#[test]
fn a_marker_before_an_image_does_not_glue_the_text_after_the_image() {
    let body =
        table("<tr><td class=\"n\"><ul><li><img src=\"a.png\"/>あ</li></ul></td><td>か</td></tr>");
    let css = "table{table-layout:fixed;background:#eee} td.n{width:48px} ul{margin:0;padding:0}";
    let found = pages(&body, css, false, (16, 16));
    let (image, across) = image_and_glyphs(&found[0], false);
    assert!(image.0 < across('・') + 8.0, "{image:?} {}", across('・'));
    assert!(across('あ') > across('・') + 8.0);
}
