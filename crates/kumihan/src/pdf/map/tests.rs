//! 本が持つ字の位置のテスト。ページは 200 × 400 で、画像が全面を覆う。

use std::path::Path;

use super::super::position::{placement_of, MetricsCache};
use super::super::tests::{assemble, stream};
use super::super::{
    extract_page_text, may_place_picture, page_box, page_resources, parse_pdf_book,
    parse_pdf_book_unguarded, MAX_TEXT_MAP_BYTES,
};
use super::*;
use crate::book::{Book, BookWarningKind};
use crate::text_map::EDGE_STRIDE;
use crate::{Format, Limit, OpenOptions};

const FULL: &str = "q 200 0 0 400 0 0 cm /Im Do Q ";

/// 全部の字の幅が 500 のページを、内容の流れの数だけ持つ PDF。
fn pdf(contents: &[String]) -> Vec<u8> {
    let count = contents.len();
    let kids: String = (0..count).map(|i| format!("{} 0 R ", 5 + i * 2)).collect();
    let widths = "500 ".repeat(224);
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n0\nendstream".to_string(),
        format!("<< /Type /Font /Subtype /TrueType /BaseFont /Test /FirstChar 32 /Widths [{widths}] >>"),
    ];
    for (i, content) in contents.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Resources << /Font << /F1 4 0 R >> /XObject << /Im 3 0 R >> >> /Contents {} 0 R >>",
            6 + i * 2
        ));
        objects.push(stream(content));
    }
    let objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
    assemble(&objects, "/Root 1 0 R")
}

fn open(contents: &[String]) -> Book {
    parse_pdf_book(&pdf(contents), Path::new("m.pdf"), None, true)
        .unwrap()
        .into_book()
}

fn scanned(text: &str) -> String {
    format!("{FULL}BT /F1 10 Tf 3 Tr {text} ET")
}

fn map_of(book: &Book, page: usize) -> &PageTextMap {
    book.fixed_layout_pages[page]
        .text_map
        .as_deref()
        .expect("字の位置が無い")
}

/// 続きが指す、本文の字。
fn texts(book: &Book, page: usize) -> Vec<String> {
    let body: Vec<char> = crate::chapter_plain_text(&book.chapters[page])
        .chars()
        .collect();
    map_of(book, page)
        .runs
        .iter()
        .map(|run| {
            body[run.first as usize..][..usize::from(run.chars)]
                .iter()
                .collect()
        })
        .collect()
}

#[track_caller]
fn near(got: u16, ratio: f64) {
    let want = (ratio * UNIT).round();
    assert!((f64::from(got) - want).abs() <= 1.0, "{got} != {want}");
}

#[test]
fn runs_point_to_the_characters_of_the_chapter() {
    let book = open(&[scanned(
        "20 300 Td (Hello) Tj 0 -20 Td [(wide) -1000 (gap)] TJ",
    )]);
    assert!(book.fixed_layout_pages[0].has_text_positions());
    assert_eq!(texts(&book, 0), ["Hello", "wide ", "gap"]);
    let map = map_of(&book, 0);
    let body = crate::chapter_plain_text(&book.chapters[0]);
    assert!(body.starts_with("Hello\nwide gap"), "{body:?}");
    assert_eq!(
        &*map.lines,
        [
            MapLine { start: 0, chars: 5 },
            MapLine { start: 6, chars: 8 }
        ]
    );
    assert!(map.covers_page);
    let hello = map.runs[0];
    assert_eq!(hello.direction, RunDirection::Right);
    assert_eq!(hello.flags, RUN_INVISIBLE);
    near(hello.x, 20.0 / 200.0);
    near(hello.y, 1.0 - 308.8 / 400.0);
    near(hello.along, 25.0 / 200.0);
    near(hello.across, 10.0 / 400.0);
    // 字の終わりは、続きの長さの中の割合。
    for (i, &edge) in map.edges[..5].iter().enumerate() {
        near(edge, (i + 1) as f64 / 5.0);
    }
    // 足した空白は、前の字の終わりに幅 0 で置く。
    assert_eq!(map.edges[5 + 4], map.edges[5 + 3]);
}

#[test]
fn characters_the_reader_drops_are_left_out_of_the_numbers() {
    // タブと改行は本文に残らない。
    let book = open(&[scanned("20 300 Td (a\\tb\\nc  d) Tj 0 -20 Td (e<f&g) Tj")]);
    let body = crate::chapter_plain_text(&book.chapters[0]);
    let kept: String = texts(&book, 0).concat();
    assert_eq!(kept, body.trim_end().replace('\n', ""));
    assert_eq!(map_of(&book, 0).lines.len(), 2);
}

#[test]
fn alignment_skips_and_matches() {
    let all = |line: &str, paragraph: &str| {
        let mut align = Align::new(line, paragraph);
        (0..line.chars().count())
            .map(|i| align.find(i))
            .collect::<Vec<_>>()
    };
    assert_eq!(all("a\tb", "ab"), [Some(0), None, Some(1)]);
    assert_eq!(all("a  b", "a b"), [Some(0), Some(1), None, Some(2)]);
    assert_eq!(all("a\tb", "a b"), [Some(0), Some(1), Some(2)]);
    assert_eq!(all("ab", "a b"), [Some(0), Some(2)]);
    assert_eq!(all("a\u{1}b", "ab"), [Some(0), None, Some(1)]);
    // 間の字を聞かなくても、同じ番号になる。
    assert_eq!(Align::new("a\tbc", "abc").find(3), Some(2));
}

#[test]
fn a_slanted_run_is_split_into_characters() {
    let book = open(&[scanned("1 1 -1 1 100 100 Tm (ABCD) Tj")]);
    // 囲みがずれて重なる字は、1 字ずつになる。
    assert_eq!(texts(&book, 0), ["A", "B", "C", "D"]);
    assert!(map_of(&book, 0).edges.is_empty());
}

#[test]
fn pages_without_drawn_text_over_a_picture_have_no_positions() {
    let text_only = "BT /F1 10 Tf 20 300 Td (A) Tj ET".to_string();
    let picture_only = FULL.to_string();
    // 画像を内容の流れで描かないページは、置いた場所が分からない。
    let book = open(&[text_only, picture_only, scanned("(B) Tj")]);
    let has: Vec<bool> = book
        .fixed_layout_pages
        .iter()
        .map(|p| p.has_text_positions())
        .collect();
    assert_eq!(has, [false, false, true]);
    assert!(book.warnings.is_empty());
}

#[test]
fn turning_positions_off_changes_nothing_else() {
    let bytes = pdf(&[scanned("20 300 Td (Hello) Tj")]);
    let on = OpenOptions::default()
        .open_bytes(&bytes, Format::Pdf)
        .unwrap();
    let off = OpenOptions::default()
        .with_page_text_positions(false)
        .open_bytes(&bytes, Format::Pdf)
        .unwrap();
    assert!(on.fixed_layout_pages[0].has_text_positions());
    assert!(!off.fixed_layout_pages[0].has_text_positions());
    assert_eq!(on.chapters[0].xhtml, off.chapters[0].xhtml);
    let href = &on.fixed_layout_pages[0].href;
    assert_eq!(on.image(href), off.image(href));
}

#[test]
fn the_book_limit_stops_the_positions_of_later_pages() {
    let pages = vec![scanned("20 300 Td (Hello) Tj"); 3];
    let one = map_of(&open(&pages[..1]), 0).bytes();
    assert!(one < MAX_TEXT_MAP_BYTES);
    let parts = parse_pdf_book_unguarded(&pdf(&pages), Path::new("m.pdf"), None, Some(one * 2 - 1))
        .unwrap();
    let book = parts.into_book();
    let has: Vec<bool> = book
        .fixed_layout_pages
        .iter()
        .map(|p| p.has_text_positions())
        .collect();
    assert_eq!(has, [true, false, false]);
    let warnings: Vec<_> = book
        .warnings
        .iter()
        .map(|w| (w.kind, w.href.as_deref()))
        .collect();
    assert_eq!(
        warnings,
        [(
            BookWarningKind::LimitReached(Limit::TextPositions),
            Some("page0002.xhtml")
        )]
    );
    // 本文は全部のページに残る。
    assert!(crate::chapter_plain_text(&book.chapters[2]).starts_with("Hello"));
}

#[test]
fn a_page_past_the_page_limit_is_told() {
    let chars = "A".repeat(1_000_001);
    let book = open(&[scanned(&format!("/F1 0.1 Tf ({chars}) Tj"))]);
    assert!(!book.fixed_layout_pages[0].has_text_positions());
    assert_eq!(book.warnings.len(), 1);
    assert_eq!(
        book.warnings[0].kind,
        BookWarningKind::LimitReached(Limit::TextPositions)
    );
}

#[test]
fn pages_left_without_positions_keep_their_text_and_pictures() {
    let pages = [
        scanned("20 300 Td (Hello) Tj"),
        "BT /F1 10 Tf 20 300 Td (A) Tj ET".to_string(),
        FULL.to_string(),
        scanned(&format!("/F1 0.1 Tf ({}) Tj", "A".repeat(1_000_001))),
    ];
    let bytes = pdf(&pages);
    let parsed = |budget| {
        parse_pdf_book_unguarded(&bytes, Path::new("m.pdf"), None, budget)
            .unwrap()
            .into_book()
    };
    let off = parsed(None);
    // 使える量が足りず、どのページにも位置が無い本も同じになる。
    for book in [parsed(Some(MAX_TEXT_MAP_BYTES)), parsed(Some(1))] {
        assert!(!book.fixed_layout_pages.last().unwrap().has_text_positions());
        assert_eq!(book.chapters.len(), off.chapters.len());
        for (got, want) in book.chapters.iter().zip(&off.chapters) {
            assert_eq!(got.xhtml, want.xhtml);
        }
        assert_eq!(book.toc, off.toc);
        let others = |book: &Book| {
            book.warnings
                .iter()
                .filter(|w| w.kind != BookWarningKind::LimitReached(Limit::TextPositions))
                .map(|w| (w.kind, w.href.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(others(&book), others(&off));
        assert_eq!(book.fixed_layout_pages.len(), off.fixed_layout_pages.len());
        for (got, want) in book.fixed_layout_pages.iter().zip(&off.fixed_layout_pages) {
            assert_eq!(got.href, want.href);
            assert_eq!(book.image(&got.href), off.image(&want.href));
        }
    }
}

/// 1 ページ分の字の場所を作る。`body` は突き合わせる本文で、`None` は読んだ本文。
fn built(content: &str, body: Option<&str>) -> Option<PageTextMap> {
    let doc = lopdf::Document::load_mem(&pdf(&[content.to_string()])).unwrap();
    let id = *doc.get_pages().values().next().unwrap();
    let stream = doc.get_page_content(id);
    let box_ = page_box(&doc, id);
    let page = extract_page_text(
        &doc,
        &stream,
        page_resources(&doc, id),
        box_,
        Some(&mut MetricsCache::default()),
        &mut Default::default(),
    );
    let placement = placement_of(&page.images, &page.draws, &page.images[0]).unwrap();
    let own = page.lines.join("\n") + "\n";
    build(
        &mut Builder::default(),
        &page.text,
        &page.lines,
        body.unwrap_or(&own),
        &placement,
        box_,
    )
}

#[test]
fn a_body_that_does_not_line_up_with_the_lines_gives_no_positions() {
    let content =
        scanned("20 300 Td (first line) Tj 0 -20 Td (second one) Tj 0 -20 Td (third row) Tj");
    assert!(built(&content, None).is_some());
    let fits = "first line\nsecond one\nthird row\n";
    assert!(built(&content, Some(fits)).is_some());
    // 段落が 1 つ多い。
    assert!(built(&content, Some("extra\nfirst line\nsecond one\nthird row\n")).is_none());
    assert!(built(&content, Some("first line\nsecond one\nthird row\nextra\n")).is_none());
    // 1 つ足りない。
    assert!(built(&content, Some("first line\nsecond one\n")).is_none());
    // 数は同じで、1 つずれている。合う字が少ないので捨てる。
    assert!(built(&content, Some("second one\nthird row\nfourth\n")).is_none());
}

#[test]
fn a_number_given_by_alignment_always_names_the_same_character() {
    // 並びを作る種の違う擬似乱数。空白・落ちる字・置き換わらない字を混ぜる。
    let letters = [
        ' ', '\t', 'a', 'b', 'あ', '\u{3000}', '\u{1}', '&', '<', '\0',
    ];
    let mut seed = 1u32;
    for _ in 0..500 {
        let line: String = (0..24)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                letters[(seed >> 16) as usize % letters.len()]
            })
            .collect();
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let escaped = line.replace('&', "&amp;").replace('<', "&lt;");
        let xhtml = format!("<html><body><p>{escaped}</p></body></html>");
        let body = crate::html::plain_text_of_markup(&xhtml, "c.xhtml");
        let paragraph: Vec<char> = body.split('\n').next().unwrap().chars().collect();
        let mut align = Align::new(line, body.split('\n').next().unwrap());
        let mut last = None;
        for (i, c) in line.chars().enumerate() {
            let Some(at) = align.find(i) else { continue };
            let got = paragraph[at as usize];
            assert!(
                got == c || (got.is_whitespace() && c.is_whitespace()),
                "{line:?} {i} {at}"
            );
            assert!(last.is_none_or(|last| last < at), "{line:?}");
            last = Some(at);
        }
        // 読みは、空白でない字をどれも本文に残すので、割合は 1 になる。
        let (seen, matched) = Align::new(line, body.split('\n').next().unwrap()).finish();
        assert_eq!(seen, matched, "{line:?}");
    }
}

#[test]
fn characters_after_a_replaced_one_get_no_number() {
    let mut align = Align::new("axc", "abc");
    assert_eq!(
        [align.find(0), align.find(1), align.find(2)],
        [Some(0), None, None]
    );
}

#[test]
fn a_flipped_or_turned_picture_keeps_characters_on_their_place() {
    // 左右を返して置くと、右へ進む字は画像の上で左へ進む。
    let flipped = built(
        "q -200 0 0 400 200 0 cm /Im Do Q BT /F1 10 Tf 3 Tr 10 100 Td (AB) Tj ET",
        None,
    )
    .unwrap();
    let run = flipped.runs[0];
    assert_eq!(run.direction, RunDirection::Left);
    near(run.x, 180.0 / 200.0);
    near(run.along, 10.0 / 200.0);
    near(flipped.edges[0], 0.5);
    // 90 度回して置くと、画像の上では下へ進む。
    let turned = built(
        "q 0 400 -200 0 200 0 cm /Im Do Q BT /F1 10 Tf 3 Tr 10 100 Td (AB) Tj ET",
        None,
    )
    .unwrap();
    let run = turned.runs[0];
    assert_eq!(run.direction, RunDirection::Down);
    near(run.x, 98.8 / 400.0);
    near(run.y, 10.0 / 200.0);
    near(run.along, 10.0 / 200.0);
}

#[test]
fn the_wider_placement_of_a_picture_is_used() {
    let map = built(
        &format!("{FULL}q 50 0 0 100 0 0 cm /Im Do Q BT /F1 10 Tf 3 Tr 20 300 Td (A) Tj ET"),
        None,
    )
    .unwrap();
    near(map.runs[0].x, 20.0 / 200.0);
}

#[test]
fn characters_set_one_under_another_keep_their_own_places() {
    let book = open(&[scanned(
        "1 0 0 1 100 300 Tm (A) Tj 1 0 0 1 100 290 Tm (B) Tj 1 0 0 1 100 280 Tm (C) Tj",
    )]);
    assert_eq!(texts(&book, 0), ["A", "B", "C"]);
    let map = map_of(&book, 0);
    for (i, run) in map.runs.iter().enumerate() {
        near(run.y, 1.0 - (308.8 - 10.0 * i as f64) / 400.0);
        near(run.x, 0.5);
    }
}

#[test]
fn the_start_of_the_edges_is_kept_every_so_many_runs() {
    let lines: String = (0..150)
        .map(|i| format!("1 0 0 1 20 {} Tm (AB) Tj (C) Tj ", 390 - i * 2))
        .collect();
    let map = built(&scanned(&format!("/F1 1 Tf {lines}")), None).unwrap();
    assert!(map.runs.len() > 2 * EDGE_STRIDE);
    assert_eq!(map.edge_starts.len(), map.runs.len().div_ceil(EDGE_STRIDE));
    let mut start = 0u32;
    for (i, run) in map.runs.iter().enumerate() {
        if i % EDGE_STRIDE == 0 {
            assert_eq!(map.edge_starts[i / EDGE_STRIDE], start, "{i}");
        }
        start += if run.chars > 1 {
            u32::from(run.chars)
        } else {
            0
        };
    }
    assert_eq!(start as usize, map.edges.len());
}

#[test]
fn only_pages_that_can_place_a_picture_are_followed() {
    let doc = lopdf::Document::load_mem(&pdf(&[FULL.to_string()])).unwrap();
    let id = *doc.get_pages().values().next().unwrap();
    assert!(may_place_picture(&doc, page_resources(&doc, id)));
    assert!(!may_place_picture(&doc, None));
    let fonts_only = lopdf::dictionary! { "Font" => lopdf::dictionary! {} };
    assert!(!may_place_picture(&doc, Some(&fonts_only)));
}
