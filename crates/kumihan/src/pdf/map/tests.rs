//! 本が持つ字の位置のテスト。ページは 200 × 400 で、画像が全面を覆う。

use std::path::Path;

use super::super::position::{placement_of, MetricsCache, Placement};
use super::super::tests::{assemble, stream};
use super::super::{
    extract_page_text, may_place_picture, page_box, page_resources, parse_pdf_book,
    parse_pdf_book_unguarded, xml_escape, MAX_TEXT_MAP_BYTES,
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

/// 1 ページ分の字の場所を作る。
fn built(content: &str) -> Option<PageTextMap> {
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
    build(&mut Builder::default(), &page.text, &page.lines, &placement)
}

/// 行の並びから、章を読まずに求めた本文（段落の区切りは改行）。
fn direct_body(lines: &[&str]) -> String {
    let mut body = String::new();
    for line in lines {
        mask_line(line).push_plain(line, &mut body);
        body.push('\n');
    }
    body
}

/// ページと同じ形の章を読んだ本文。
fn read_body(lines: &[&str], picture: bool) -> String {
    let mut body = String::new();
    for line in lines {
        body.push_str(&format!("<p>{}</p>", xml_escape(line)));
    }
    if picture {
        body.push_str("<p><img src=\"images/page0001-vector.svg\" alt=\"\"/></p>");
    }
    let xhtml = format!(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t 1</title></head><body>{body}</body></html>"
    );
    crate::html::plain_text_of_markup(&xhtml, "page0001.xhtml")
}

#[test]
fn the_body_computed_from_the_lines_is_the_body_of_the_chapter() {
    let pieces = [
        "a",
        "b",
        "あ",
        "漢",
        " ",
        "  ",
        "\t",
        "\n",
        "\r",
        "\r\n",
        "\u{3000}",
        "\u{a0}",
        "\u{b}",
        "\u{c}",
        "\u{85}",
        "\u{2028}",
        "\u{feff}",
        "\u{200b}",
        "\0",
        "\u{1}",
        "&",
        "<",
        ">",
        "&amp;",
        "&lt;",
        "&#x41;",
        "&nbsp;",
        "]]>",
        "<![CDATA[",
        "<!--",
        "</p>",
        "<br/>",
        ";",
        "\"",
        "'",
    ];
    // 種の違う擬似乱数の行。行は、取り出しと同じく端の空白を除き、空の行は捨てる。
    let mut seed = 1u32;
    let mut random = move |below: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % below
    };
    for page in 0..2000 {
        let raw: Vec<String> = (0..1 + random(6))
            .map(|_| {
                (0..random(16))
                    .map(|_| pieces[random(pieces.len())])
                    .collect()
            })
            .collect();
        let lines: Vec<&str> = raw
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let read = read_body(&lines, page % 2 == 0);
        let direct = direct_body(&lines);
        assert_eq!(
            read.trim_end_matches('\n'),
            direct.trim_end_matches('\n'),
            "{lines:?}"
        );
        // 段落ごとの字の数も合う。
        for (line, paragraph) in lines.iter().zip(read.split('\n')) {
            assert_eq!(
                mask_line(line).count(line),
                paragraph.chars().count(),
                "{line:?}"
            );
        }
    }
}

#[test]
fn a_dropped_character_in_a_line_moves_the_later_numbers() {
    // タブと改行と続いた空白を含む行と、そのあとの行。
    let book = open(&[scanned(
        "20 300 Td (a\\tb  c) Tj 0 -20 Td (d e) Tj 0 -20 Td (   ) Tj 0 -20 Td (f) Tj",
    )]);
    let body = crate::chapter_plain_text(&book.chapters[0]);
    assert!(body.starts_with("a b c\nd e\nf"), "{body:?}");
    // 落ちた空白の分だけ離れるので、続きはそこで切れる。
    assert_eq!(texts(&book, 0), ["a b ", "c", "d e", "f"]);
    assert_eq!(
        &*map_of(&book, 0).lines,
        [
            MapLine { start: 0, chars: 5 },
            MapLine { start: 6, chars: 3 },
            MapLine {
                start: 10,
                chars: 1
            }
        ]
    );
}

#[test]
fn a_flipped_or_turned_picture_keeps_characters_on_their_place() {
    // 左右を返して置くと、右へ進む字は画像の上で左へ進む。
    let flipped =
        built("q -200 0 0 400 200 0 cm /Im Do Q BT /F1 10 Tf 3 Tr 10 100 Td (AB) Tj ET").unwrap();
    let run = flipped.runs[0];
    assert_eq!(run.direction, RunDirection::Left);
    near(run.x, 180.0 / 200.0);
    near(run.along, 10.0 / 200.0);
    near(flipped.edges[0], 0.5);
    // 90 度回して置くと、画像の上では下へ進む。
    let turned =
        built("q 0 400 -200 0 200 0 cm /Im Do Q BT /F1 10 Tf 3 Tr 10 100 Td (AB) Tj ET").unwrap();
    let run = turned.runs[0];
    assert_eq!(run.direction, RunDirection::Down);
    near(run.x, 98.8 / 400.0);
    near(run.y, 10.0 / 200.0);
    near(run.along, 10.0 / 200.0);
}

#[test]
fn the_wider_placement_of_a_picture_is_used() {
    let map = built(&format!(
        "{FULL}q 50 0 0 100 0 0 cm /Im Do Q BT /F1 10 Tf 3 Tr 20 300 Td (A) Tj ET"
    ))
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
    let map = built(&scanned(&format!("/F1 1 Tf {lines}"))).unwrap();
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

/// 続きをまとめて作る道と、字ごとに作る道で同じページを作り、まとめられる続きの数も返す。
fn both_ways(content: &str) -> (Option<PageTextMap>, Option<PageTextMap>, usize) {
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
    let measured = Placement::new(&placement);
    let straight = measured.map_or(0, |image| {
        (0..page.lines.len())
            .flat_map(|line| page.text.line_runs(line))
            .filter(|run| page.text.straight(run, &image).is_some())
            .count()
    });
    let mut builder = Builder::default();
    let fast = build(&mut builder, &page.text, &page.lines, &placement);
    builder.cells_only = true;
    let plain = build(&mut builder, &page.text, &page.lines, &placement);
    (fast, plain, straight)
}

#[test]
fn runs_made_at_once_are_the_runs_made_character_by_character() {
    let mut seed = 1u32;
    let mut random = move |below: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % below
    };
    let images = [
        "200 0 0 400 0 0",
        "180 0 0 360 10 20",
        "333 0 0 517 -40 -30",
        "-200 0 0 400 200 0",
        "0 400 -200 0 200 0",
        "200 0 0 -400 0 400",
    ];
    let (mut straight, mut pages) = (0usize, 0usize);
    for _ in 0..1500 {
        let mut content = format!(
            "q {} cm /Im Do Q BT /F1 10 Tf ",
            images[random(images.len())]
        );
        for _ in 0..1 + random(24) {
            let op = match random(14) {
                0 => format!(
                    "/F1 {} Tf ",
                    ["10", "7.3", "1", "0.013", "-10", "55"][random(6)]
                ),
                1 => format!("{} Tc ", ["0", "0.7", "-2", "-8", "30"][random(5)]),
                2 => format!("{} Tw ", ["0", "3", "-20"][random(3)]),
                3 => format!("{} Tz ", ["100", "63.7", "-100", "310"][random(4)]),
                4 => format!("{} Ts {} Tr ", random(9) as i32 - 4, [0, 3, 7][random(3)]),
                5 => {
                    let matrix = [
                        "1 0 0 1",
                        "1 0 0 1",
                        "2.5 0 0 1.5",
                        "-1 0 0 1",
                        "1 1 -1 1",
                        "0 1 -1 0",
                    ];
                    format!(
                        "{} {}.{} {}.{} Tm ",
                        matrix[random(matrix.len())],
                        random(260) as i32 - 30,
                        random(100),
                        random(460) as i32 - 30,
                        random(100)
                    )
                }
                6 => format!(
                    "{} {} Td ",
                    random(60) as i32 - 20,
                    [0, 0, -12, -1, 3][random(5)]
                ),
                7 => format!(
                    "[(ab) {} (c d) {} (e)] TJ ",
                    random(900) as i32 - 450,
                    random(2400) as i32 - 1200
                ),
                _ => {
                    let pieces = ["a", "b", "word", " ", " ", "  ", "\\t", "x y"];
                    let text: String = (0..random(9))
                        .map(|_| pieces[random(pieces.len())])
                        .collect();
                    format!("({text}) Tj ")
                }
            };
            content.push_str(&op);
        }
        content.push_str("ET");
        let (fast, plain, at_once) = both_ways(&content);
        assert_eq!(fast, plain, "{content}");
        straight += at_once;
        pages += usize::from(fast.is_some());
    }
    // 両方の道が実際に通っている。
    assert!(straight > 500 && pages > 500, "{straight} {pages}");
}

/// 字を組まずに出した絵のページで、絵の上の字を引ける。
#[test]
fn a_scanned_page_answers_over_its_picture() {
    use crate::{BookPosition, BookRange, CharOffset};
    let book = open(&[scanned("20 300 Td (Hello) Tj")]);
    let mut pages = book
        .fixed_layout_spread_pages(crate::Size::new(200.0, 400.0), &alone_off())
        .unwrap();
    let page = pages.remove(0).page;
    assert!(page.has_text() && !page.lines().is_empty());
    // 字は描かず、位置だけを持つ。
    assert!(
        !page
            .items
            .iter()
            .any(|item| matches!(item, crate::DisplayItem::Glyph(_))),
        "{:?}",
        page.items
    );
    let at = |offset| BookPosition::new(0, CharOffset::new(offset));
    let cell = page.rects_for_range(BookRange::new(at(0), at(1)))[0];
    let point = (cell.x + cell.width * 0.2, cell.y + cell.height / 2.0);
    let hit = page.char_at_point((point.0, point.1)).unwrap();
    assert_eq!(hit.range().start().get(), 0, "{cell:?}");
    assert_eq!(page.position_at_point((point.0, point.1)), Some(at(0)));
}

/// 字を組む口の絵のページでも、検索・点・CFI・読み上げの位置が絵の上の字に重なる。
#[test]
fn positions_of_a_scanned_page_make_the_round_trip() {
    let book = open(&[scanned("20 300 Td (Hello world.) Tj")]);
    let engine = crate::Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let spreads = book.fixed_layout_spreads(crate::Size::new(200.0, 400.0), &alone_off());
    let mut session = engine.session(book.clone()).unwrap();
    let settings = crate::LayoutSettings::default();
    let page = session
        .fixed_layout_spread_page_typeset(&spreads[0], crate::Size::new(200.0, 400.0), &settings)
        .unwrap()
        .page;
    let hits = book
        .search("world", &crate::SearchOptions::default())
        .unwrap()
        .hits;
    let range: crate::BookRange = hits[0].range.into();
    let rects = page.rects_for_range(range);
    assert_eq!(rects.len(), 1, "{rects:?}");
    // 6 字目から。1 字は 5 ポイント。
    let cell = rects[0];
    assert!((cell.x - 50.0).abs() < 0.5, "{cell:?}");
    assert!((cell.width - 25.0).abs() < 0.5, "{cell:?}");
    let start = page
        .position_at_point((cell.x + 1.0, cell.y + cell.height / 2.0))
        .unwrap();
    assert_eq!(start, range.start());
    let cfi = book.cfi_for_position(start).unwrap().unwrap();
    assert_eq!(book.resolve_cfi(&cfi).unwrap(), start);
    let sentence = book.sentence_range_at(start).unwrap().unwrap();
    assert!(!page.rects_for_range(sentence).is_empty());
}

/// 字の位置があっても、描く物は増えない。
#[test]
fn a_text_layer_draws_nothing() {
    let contents = [scanned("20 300 Td (Hello) Tj")];
    let pages = |positions| {
        let book = parse_pdf_book(&pdf(&contents), Path::new("m.pdf"), None, positions)
            .unwrap()
            .into_book();
        let mut pages = book
            .fixed_layout_spread_pages(crate::Size::new(200.0, 400.0), &alone_off())
            .unwrap();
        pages.remove(0).page
    };
    let (with, without) = (pages(true), pages(false));
    assert!(with.has_text() && !without.has_text());
    let drawn = |page: &crate::Page| {
        page.items
            .iter()
            .map(crate::DisplayItem::bounds)
            .collect::<Vec<_>>()
    };
    assert_eq!(drawn(&with), drawn(&without));
}

/// 見開きの 2 枚は、章ごとに別の字を答える。
#[test]
fn a_spread_of_two_scans_keeps_its_chapters_apart() {
    let book = open(&[
        scanned("20 300 Td (Left) Tj"),
        scanned("20 300 Td (Right) Tj"),
    ]);
    let mut pages = book
        .fixed_layout_spread_pages(crate::Size::new(800.0, 400.0), &alone_off())
        .unwrap();
    assert_eq!(pages.len(), 1);
    let page = pages.remove(0).page;
    let mut lefts = Vec::new();
    for (chapter, word) in ["Left", "Right"].into_iter().enumerate() {
        let hit = book
            .search(word, &crate::SearchOptions::default())
            .unwrap()
            .hits[0]
            .range;
        assert_eq!(hit.chapter_index(), chapter);
        let rects = page.rects_for_range(hit);
        assert_eq!(rects.len(), 1, "{word}: {rects:?}");
        let cell = rects[0];
        let found = page
            .position_at_point((cell.x + 1.0, cell.y + cell.height / 2.0))
            .unwrap();
        assert_eq!((found.chapter_index, found.char_offset.get()), (chapter, 0));
        lefts.push(cell.x);
    }
    assert!((lefts[0] - lefts[1]).abs() >= 200.0, "{lefts:?}");
}

/// 本文の段落と字数が、控えた行と合わないページは、字の層を出さずに知らせる。
#[test]
fn a_page_whose_counts_differ_has_no_positions() {
    let contents = [
        scanned("20 300 Td (Hello) Tj"),
        scanned("20 300 Td (World) Tj"),
    ];
    let mut parts = parse_pdf_book(&pdf(&contents), Path::new("m.pdf"), None, true).unwrap();
    let mut map = (**parts.fixed_layout_pages[0].text_map.as_ref().unwrap()).clone();
    map.lines[0].chars += 1;
    parts.fixed_layout_pages[0].text_map = Some(std::sync::Arc::new(map));
    let book = parts.into_book();
    // 2 回目は、ページに覚えた答えを使う。
    for _ in 0..2 {
        let mut spreads = book
            .fixed_layout_spread_pages(crate::Size::new(800.0, 400.0), &alone_off())
            .unwrap();
        assert_eq!(spreads.len(), 1);
        let spread = spreads.remove(0);
        let warnings = &spread.warnings;
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].chapter_index, Some(0));
        assert!(warnings[0].message.contains("text positions"));
        // 合わないページの行だけが無く、隣のページの行は残る。
        let lines = spread.page.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
    }
}

/// 表紙も 2 枚ずつ組む。
fn alone_off() -> crate::fixed_layout::FixedSpreadOptions {
    crate::fixed_layout::FixedSpreadOptions::default().with_cover_alone(false)
}

/// 字の番号の対応を `bfchar` で決めた字体を持つ、1 ページの PDF。
fn mapped(content: &str, pairs: &[(u8, &str)]) -> Vec<u8> {
    let chars: String = pairs
        .iter()
        .map(|(code, to)| format!("<{code:02x}> <{to}>\n"))
        .collect();
    let map = format!(
        "1 begincodespacerange <00> <FF> endcodespacerange {} beginbfchar\n{chars}endbfchar",
        pairs.len()
    );
    let widths = "500 ".repeat(224);
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [6 0 R] /Count 1 >>".to_string(),
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n0\nendstream".to_string(),
        format!("<< /Type /Font /Subtype /TrueType /BaseFont /Test /FirstChar 32 /Widths [{widths}] /ToUnicode 5 0 R >>"),
        stream(&map),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Resources << /Font << /F1 4 0 R >> /XObject << /Im 3 0 R >> >> /Contents 7 0 R >>".to_string(),
        stream(content),
    ];
    let objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
    assemble(&objects, "/Root 1 0 R")
}

/// 整えると字数の変わりうる行でも、本文と照合が合って、字の位置が使える。
#[test]
fn pages_with_awkward_lines_keep_their_positions() {
    let pairs = [
        (b'x', "0078"),
        (b'a', "0061"),
        (b'b', "0062"),
        (b' ', "0020"),
        (b'L', "00660069"),
        (b'M', "D842DFB7"),
        (b'N', "000D"),
        (b'O', "000A"),
        (b'P', "2028"),
    ];
    let cases = [
        (
            "空白だけの行",
            "20 300 Td (x) Tj 0 -20 Td (   ) Tj 0 -20 Td (x) Tj",
        ),
        ("続いた空白", "20 300 Td (a    b) Tj"),
        ("合字", "20 300 Td (aLb) Tj"),
        ("BMP の外の字", "20 300 Td (aMb) Tj 0 -20 Td (x) Tj"),
        ("行の中の改行の字", "20 300 Td (aNbOaPb) Tj 0 -20 Td (x) Tj"),
        (
            "後ろに付く図の段落",
            "20 300 Td (ab) Tj ET 10 10 m 100 10 l 100 100 l 10 100 l h S 20 20 m 90 90 l S BT",
        ),
    ];
    for (name, text) in cases {
        let bytes = mapped(&scanned(text), &pairs);
        let book = parse_pdf_book(&bytes, Path::new("m.pdf"), None, true)
            .unwrap()
            .into_book();
        let mut spreads = book
            .fixed_layout_spread_pages(crate::Size::new(200.0, 400.0), &alone_off())
            .unwrap();
        let spread = spreads.remove(0);
        assert!(spread.warnings.is_empty(), "{name}: {:?}", spread.warnings);
        assert!(!spread.page.lines().is_empty(), "{name}");
    }
}

/// 右綴じでは見開きの左右が入れ替わり、字の位置は画像に付いていく。
#[test]
fn a_right_bound_spread_moves_the_positions_with_the_pictures() {
    let book = open(&[
        scanned("20 300 Td (Left) Tj"),
        scanned("20 300 Td (Right) Tj"),
    ]);
    let mut options = alone_off();
    options.direction = Some(crate::PageProgressionDirection::Rtl);
    let mut spreads = book
        .fixed_layout_spread_pages(crate::Size::new(800.0, 400.0), &options)
        .unwrap();
    let page = spreads.remove(0).page;
    let at = |chapter, offset| crate::BookPosition::new(chapter, crate::CharOffset::new(offset));
    let cell =
        |chapter| page.rects_for_range(crate::BookRange::new(at(chapter, 0), at(chapter, 1)))[0];
    assert!(cell(0).x > cell(1).x + 200.0, "{:?} {:?}", cell(0), cell(1));
}

/// ページをずらしたり縮めたりすると、字の位置も一緒に動く。
#[test]
fn positions_follow_the_page_when_it_is_moved_or_scaled() {
    let book = open(&[scanned("20 300 Td (Hello) Tj")]);
    let mut spreads = book
        .fixed_layout_spread_pages(crate::Size::new(200.0, 400.0), &alone_off())
        .unwrap();
    let mut page = spreads.remove(0).page;
    let at = |offset| crate::BookPosition::new(0, crate::CharOffset::new(offset));
    let range = crate::BookRange::new(at(0), at(1));
    let before = page.rects_for_range(range)[0];
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    page.translate(10.0, 20.0);
    let moved = page.rects_for_range(range)[0];
    assert!(near(moved.x, before.x + 10.0) && near(moved.y, before.y + 20.0));
    page.scale_translate(2.0, 1.0, 3.0);
    let scaled = page.rects_for_range(range)[0];
    assert!(near(scaled.x, moved.x * 2.0 + 1.0) && near(scaled.width, moved.width * 2.0));
    assert!(near(scaled.y, moved.y * 2.0 + 3.0) && near(scaled.height, moved.height * 2.0));
    let point = (scaled.x + 1.0, scaled.y + scaled.height / 2.0);
    assert_eq!(page.position_at_point((point.0, point.1)), Some(at(0)));
}

/// 続きが多いページでも、範囲とキャレットは、途中の続きから読んで同じ字を答える。
#[test]
fn ranges_and_carets_are_read_from_the_middle_of_many_runs() {
    let mut text = "20 390 Td ".to_string();
    for row in 0..30 {
        for _ in 0..3 {
            // 1 字の続きと、何字かの続きを混ぜる。
            text.push_str("(abc) Tj 20 0 Td (d) Tj 10 0 Td ");
        }
        text.push_str(if row < 29 { "-90 -12 Td " } else { "" });
    }
    let book = open(&[scanned(&text)]);
    assert!(map_of(&book, 0).runs.len() > 2 * EDGE_STRIDE);
    let before = crate::book::CHAPTERS_COUNTED.with(std::cell::Cell::get);
    let mut spreads = book
        .fixed_layout_spread_pages(crate::Size::new(200.0, 400.0), &alone_off())
        .unwrap();
    // 照合で読んだ本文から字数を覚えるので、数え直さない。
    assert_eq!(
        crate::book::CHAPTERS_COUNTED.with(std::cell::Cell::get),
        before
    );
    let page = spreads.remove(0).page;
    let at = |offset| crate::BookPosition::new(0, crate::CharOffset::new(offset));
    let end = page.range().range().end().get();
    let mut seen = 0;
    for offset in 0..end {
        let rects = page.rects_for_range(crate::BookRange::new(at(offset), at(offset + 1)));
        let [cell] = rects[..] else {
            continue;
        };
        if cell.width <= 0.0 {
            continue;
        }
        let point = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
        let hit = page.char_at_point((point.0, point.1)).unwrap();
        assert_eq!(hit.range().start().get(), offset);
        let caret = page.caret_rect(at(offset)).unwrap();
        assert!(
            (caret.x - cell.x).abs() < 1.0,
            "{offset}: {caret:?} {cell:?}"
        );
        seen += 1;
    }
    assert!(seen > 300, "{seen}");
    // 最後の字の後ろは、最後の字の右。
    assert!(page.caret_rect(at(end)).is_some());
}
