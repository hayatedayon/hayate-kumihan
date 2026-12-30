//! 縦の文のまとめ直しのテスト。ページは 200 × 400 で、画像が全面を覆う。

use std::path::Path;

use super::super::parse_pdf_book;
use super::super::tests::{assemble, stream};
use crate::book::Book;

/// `A` から順の字を、和文の字として読むフォントを持つ 1 ページの本。
fn open(content: &str, positions: bool) -> Book {
    let cmap = "beginbfchar <41> <3042> <42> <3044> <43> <3046> <44> <0061> endbfchar";
    let widths = "1000 ".repeat(224);
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Resources << /Font << /F1 6 0 R >> /XObject << /Im 5 0 R >> >> /Contents 4 0 R >>".to_string(),
        stream(&format!("q 200 0 0 400 0 0 cm /Im Do Q {content}")),
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n0\nendstream".to_string(),
        format!("<< /Type /Font /Subtype /TrueType /BaseFont /Test /FirstChar 32 /Widths [{widths}] /ToUnicode 7 0 R >>"),
        stream(cmap),
    ];
    let objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
    parse_pdf_book(
        &assemble(&objects, "/Root 1 0 R"),
        Path::new("c.pdf"),
        None,
        positions,
    )
    .unwrap()
    .into_book()
}

fn body(content: &str) -> String {
    let with = crate::chapter_plain_text(&open(content, true).chapters[0]);
    let without = crate::chapter_plain_text(&open(content, false).chapters[0]);
    assert_eq!(with, without);
    with.trim_end().to_string()
}

/// `(x, y)` に 1 字ずつ、行列の指定で置く。
fn set(chars: &[(&str, f64, f64)]) -> String {
    let shown: String = chars
        .iter()
        .map(|(c, x, y)| format!("1 0 0 1 {x} {y} Tm ({c}) Tj "))
        .collect();
    format!("BT /F1 10 Tf 3 Tr {shown}ET")
}

#[test]
fn characters_set_one_under_another_become_one_line() {
    let content = set(&[
        ("A", 100.0, 300.0),
        ("B", 100.0, 290.0),
        ("C", 101.0, 278.0),
    ]);
    assert_eq!(body(&content), "あいう");
    // 次の列は別の行。
    let two = set(&[
        ("A", 100.0, 300.0),
        ("B", 100.0, 290.0),
        ("C", 100.0, 280.0),
        ("C", 85.0, 300.0),
        ("B", 85.0, 290.0),
        ("A", 85.0, 280.0),
    ]);
    assert_eq!(body(&two), "あいう\nういあ");
}

#[test]
fn each_character_in_its_own_text_object_is_joined_too() {
    let content: String = [("A", 300), ("B", 290), ("C", 280)]
        .iter()
        .map(|(c, y)| format!("q BT /F1 10 Tf 3 Tr 100 {y} Td ({c}) Tj ET Q "))
        .collect();
    assert_eq!(body(&content), "あいう");
}

#[test]
fn the_joined_line_keeps_the_place_of_each_character() {
    let content = set(&[
        ("A", 100.0, 300.0),
        ("B", 100.0, 290.0),
        ("C", 100.0, 280.0),
    ]);
    let book = open(&content, true);
    let map = book.fixed_layout_pages[0].text_map.as_deref().unwrap();
    assert_eq!(map.lines.len(), 1);
    assert_eq!(map.lines[0].chars, 3);
    let first: Vec<u32> = map.runs.iter().map(|run| run.first).collect();
    assert_eq!(first, [0, 1, 2]);
    assert!(map.runs.windows(2).all(|w| w[0].y < w[1].y));
}

#[test]
fn lines_that_are_not_a_column_stay_apart() {
    // 2 字だけ。
    assert_eq!(
        body(&set(&[("A", 100.0, 300.0), ("B", 100.0, 290.0)])),
        "あ\nい"
    );
    // 行送りの分だけ下の字（表や箇条の頭）。
    assert_eq!(
        body(&set(&[
            ("A", 100.0, 300.0),
            ("B", 100.0, 285.0),
            ("C", 100.0, 270.0)
        ])),
        "あ\nい\nう"
    );
    // 欧字。
    assert_eq!(
        body(&set(&[
            ("D", 100.0, 300.0),
            ("D", 100.0, 290.0),
            ("D", 100.0, 280.0)
        ])),
        "a\na\na"
    );
    // 1 字より長い行。
    assert_eq!(
        body(&set(&[
            ("AB", 100.0, 300.0),
            ("A", 100.0, 290.0),
            ("B", 100.0, 280.0)
        ])),
        "あい\nあ\nい"
    );
    // 間で変形が変わる。
    let moved: String = [("A", 300, 0), ("B", 290, 1), ("C", 280, 2)]
        .iter()
        .map(|(c, y, x)| format!("q 1 0 0 1 {x} 0 cm BT /F1 10 Tf 100 {y} Td ({c}) Tj ET Q "))
        .collect();
    assert_eq!(body(&moved), "あ\nい\nう");
}
