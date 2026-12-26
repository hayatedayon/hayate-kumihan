//! 字の場所のテスト。PDF はここで組み立て、期待する割合は置いた値の式で書く。
//!
//! ページは 200 × 400 で、断らない限り画像がページの全面を覆う。割合は左上が
//! 0,0 なので、ページの (x, y) は (x / 200, 1 - y / 400) になる。

use super::super::tests::{assemble, stream};
use super::super::{extract_page_text, page_box, page_resources, PageContent};
use super::*;

const PAGE_WIDTH: f64 = 200.0;
const PAGE_HEIGHT: f64 = 400.0;
const FULL: &str = "q 200 0 0 400 0 0 cm /Im Do Q ";

/// 32〜67 の幅を持つ単純なフォント。空白は 0.25、A・B・C は 0.5・0.6・0.7。
fn simple_font() -> String {
    let widths: Vec<String> = (32..=67)
        .map(|code| {
            match code {
                32 => 250,
                65 => 500,
                66 => 600,
                67 => 700,
                _ => 0,
            }
            .to_string()
        })
        .collect();
    format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Test /FirstChar 32 /Widths [{}] >>",
        widths.join(" ")
    )
}

/// 5 は画像、6 は `/F1`、7 からは `extra`。
fn read(font: &str, resources: &str, content: &str, extra: &[String]) -> PageContent {
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Resources << /Font << /F1 6 0 R >> /XObject << /Im 5 0 R >> {resources} >> /Contents 4 0 R >>"
        ),
        stream(content),
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n0\nendstream".to_string(),
        font.to_string(),
    ];
    objects.extend_from_slice(extra);
    let objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
    let doc = Document::load_mem(&assemble(&objects, "/Root 1 0 R")).unwrap();
    let id = *doc.get_pages().values().next().unwrap();
    let content = doc.get_page_content(id);
    let page = extract_page_text(
        &doc,
        &content,
        page_resources(&doc, id),
        page_box(&doc, id),
        Some(&mut MetricsCache::default()),
        &mut Default::default(),
    );
    // 場所を持つページは、本文の行と字数が 1 対 1 に並ぶ。
    if !page.text.lines.is_empty() {
        assert_eq!(page.text.lines.len(), page.lines.len());
        for (line, text) in page.text.lines.iter().zip(&page.lines) {
            assert_eq!(line.chars as usize, text.chars().count(), "{text:?}");
        }
    }
    page
}

fn simple(content: &str) -> PageContent {
    read(&simple_font(), "", &format!("{FULL}{content}"), &[])
}

fn cells(page: &PageContent, line: usize) -> Vec<Option<Cell>> {
    let placement = page
        .images
        .first()
        .and_then(|image| placement_of(&page.images, &page.draws, image));
    match placement {
        Some(placement) => page.text.cells(line, &placement),
        None => vec![None; page.text.lines.get(line).map_or(0, |l| l.chars as usize)],
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-5
}

/// `[x0, y0, x1, y1]` はページの座標（y は上向き）。
#[track_caller]
fn expect(cell: Option<Cell>, [x0, y0, x1, y1]: [f64; 4], direction: Direction) {
    let cell = cell.expect("字の場所が無い");
    let want = [
        x0 / PAGE_WIDTH,
        1.0 - y1 / PAGE_HEIGHT,
        x1 / PAGE_WIDTH,
        1.0 - y0 / PAGE_HEIGHT,
    ];
    let got = [cell.x0, cell.y0, cell.x1, cell.y1];
    assert!(
        got.iter().zip(want).all(|(a, b)| close(*a, b)),
        "{got:?} != {want:?}"
    );
    assert_eq!(cell.direction, direction);
}

/// 大きさ `size` の字の、基線 `y` の上の枠。
fn em(x0: f64, x1: f64, y: f64, size: f64) -> [f64; 4] {
    [x0, y - 0.12 * size, x1, y + 0.88 * size]
}

#[test]
fn characters_advance_by_the_widths_of_the_font() {
    let page = simple("BT /F1 20 Tf 30 100 Td (ABC) Tj ET");
    let cells = cells(&page, 0);
    let ends = [
        30.0,
        30.0 + 0.5 * 20.0,
        30.0 + 1.1 * 20.0,
        30.0 + 1.8 * 20.0,
    ];
    for (i, cell) in cells.into_iter().enumerate() {
        assert!(!cell.unwrap().approximate && !cell.unwrap().invisible);
        expect(
            cell,
            em(ends[i], ends[i + 1], 100.0, 20.0),
            Direction::Right,
        );
    }
}

#[test]
fn a_text_matrix_scales_turns_and_slants() {
    // 拡大。
    let page = simple("BT /F1 10 Tf 2 0 0 3 10 20 Tm (A) Tj ET");
    expect(
        cells(&page, 0)[0],
        [10.0, 20.0 - 3.0 * 1.2, 10.0 + 2.0 * 5.0, 20.0 + 3.0 * 8.8],
        Direction::Right,
    );
    // 90・180・270 度の回転。
    for (matrix, rect, direction) in [
        (
            "0 1 -1 0",
            [100.0 - 8.8, 100.0, 100.0 + 1.2, 105.0],
            Direction::Up,
        ),
        (
            "-1 0 0 -1",
            [95.0, 100.0 - 8.8, 100.0, 100.0 + 1.2],
            Direction::Left,
        ),
        (
            "0 -1 1 0",
            [100.0 - 1.2, 95.0, 100.0 + 8.8, 100.0],
            Direction::Down,
        ),
    ] {
        let page = simple(&format!("BT /F1 10 Tf {matrix} 100 100 Tm (A) Tj ET"));
        expect(cells(&page, 0)[0], rect, direction);
    }
    // 傾き: x は y の 0.5 倍だけずれ、囲む矩形にする。
    let page = simple("BT /F1 10 Tf 1 0 0.5 1 50 50 Tm (A) Tj ET");
    expect(
        cells(&page, 0)[0],
        [50.0 - 0.6, 48.8, 55.0 + 4.4, 58.8],
        Direction::Right,
    );
}

#[test]
fn a_tj_array_moves_and_splits_at_wide_gaps() {
    // 小さい詰めは次の字の前に含める。
    let page = simple("BT /F1 10 Tf 10 100 Td [(A) -100 (B)] TJ ET");
    let small = cells(&page, 0);
    expect(small[0], em(10.0, 15.0, 100.0, 10.0), Direction::Right);
    expect(
        small[1],
        em(15.0, 16.0 + 6.0, 100.0, 10.0),
        Direction::Right,
    );
    // 大きく飛ぶ所は空白になり、前の字の終わりに幅 0 で置く。
    let page = simple("BT /F1 10 Tf 10 100 Td [(A) -1000 (B)] TJ ET");
    assert_eq!(page.lines, ["A B"]);
    let wide = cells(&page, 0);
    expect(wide[0], em(10.0, 15.0, 100.0, 10.0), Direction::Right);
    expect(wide[1], em(15.0, 15.0, 100.0, 10.0), Direction::Right);
    expect(wide[2], em(25.0, 31.0, 100.0, 10.0), Direction::Right);
    // 大きく戻る所は空白を足さずに、置き直す。
    let page = simple("BT /F1 10 Tf 10 100 Td [(A) 500 (B)] TJ ET");
    expect(
        cells(&page, 0)[1],
        em(10.0, 16.0, 100.0, 10.0),
        Direction::Right,
    );
}

#[test]
fn spacing_and_scaling_change_the_advance() {
    let page = simple("BT /F1 10 Tf 2 Tc 3 Tw 50 Tz 10 100 Td (A B) Tj ET");
    let cells = cells(&page, 0);
    let a = (5.0 + 2.0) * 0.5;
    let space = (2.5 + 2.0 + 3.0) * 0.5;
    let b = (6.0 + 2.0) * 0.5;
    expect(cells[0], em(10.0, 10.0 + a, 100.0, 10.0), Direction::Right);
    expect(
        cells[1],
        em(10.0 + a, 10.0 + a + space, 100.0, 10.0),
        Direction::Right,
    );
    expect(
        cells[2],
        em(10.0 + a + space, 10.0 + a + space + b, 100.0, 10.0),
        Direction::Right,
    );
}

#[test]
fn rise_and_invisible_text() {
    let page = simple("BT /F1 10 Tf 5 Ts 3 Tr 10 100 Td (A) Tj 7 Tr (B) Tj 0 Tr (C) Tj ET");
    let cells = cells(&page, 0);
    expect(cells[0], em(10.0, 15.0, 105.0, 10.0), Direction::Right);
    let invisible: Vec<bool> = cells.iter().map(|c| c.unwrap().invisible).collect();
    assert_eq!(invisible, [true, true, false]);
}

#[test]
fn next_line_operators_set_and_use_the_leading() {
    let page = simple(
        "BT /F1 10 Tf 12 TL 10 200 Td (A) Tj (B) ' 3 1 (C) \" ET \
         BT /F1 10 Tf 10 100 Td 0 -15 TD (A) Tj T* (B) Tj ET",
    );
    assert_eq!(page.lines, ["A", "B", "C", "A", "B"]);
    for (line, rect) in [
        em(10.0, 15.0, 200.0, 10.0),
        em(10.0, 16.0, 188.0, 10.0),
        // `"` は語間 3 と字間 1 を置いてから描く。
        em(10.0, 18.0, 176.0, 10.0),
        // `TD` は行送りを 15 にする。`Tc` は `BT` をまたいで残る。
        em(10.0, 16.0, 85.0, 10.0),
        em(10.0, 17.0, 70.0, 10.0),
    ]
    .into_iter()
    .enumerate()
    {
        expect(cells(&page, line)[0], rect, Direction::Right);
    }
}

#[test]
fn q_restores_the_text_state_and_the_transform() {
    let page = simple(
        "BT /F1 10 Tf ET q 2 0 0 2 0 0 cm BT /F1 20 Tf 10 10 Td (A) Tj ET Q \
         BT 10 100 Td (B) Tj ET",
    );
    expect(
        cells(&page, 0)[0],
        [20.0, 20.0 - 4.8, 40.0, 20.0 + 35.2],
        Direction::Right,
    );
    expect(
        cells(&page, 1)[0],
        em(10.0, 16.0, 100.0, 10.0),
        Direction::Right,
    );
}

#[test]
fn text_and_images_inside_a_form_follow_its_matrix() {
    let content = "BT /F1 10 Tf (A) Tj ET q 1 0 0 1 0 0 cm /Im Do Q";
    let form = format!(
        "<< /Type /XObject /Subtype /Form /Matrix [1 0 0 1 50 60] /Resources << /Font << /F1 6 0 R >> /XObject << /Im 5 0 R >> >> /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    );
    let page = read(
        &simple_font(),
        "/XObject << /Fm 7 0 R >>",
        "q 2 0 0 2 0 0 cm /Fm Do Q",
        &[form],
    );
    assert_eq!(page.draws, [Some([2.0, 0.0, 0.0, 2.0, 100.0, 120.0])]);
    let placement = [200.0, 0.0, 0.0, 400.0, 0.0, 0.0];
    expect(
        page.text.cells(0, &placement)[0],
        [100.0, 2.0 * 58.8, 110.0, 2.0 * 68.8],
        Direction::Right,
    );
}

#[test]
fn text_of_a_soft_mask_keeps_its_count_but_has_no_place() {
    let content = "BT /F1 10 Tf 10 100 Td (A) Tj ET";
    let group = format!(
        "<< /Type /XObject /Subtype /Form /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    );
    let state = "<< /Type /ExtGState /SMask << /S /Alpha /G 7 0 R >> >>".to_string();
    let page = read(
        &simple_font(),
        "/ExtGState << /G1 8 0 R >>",
        &format!("{FULL}/G1 gs BT /F1 10 Tf 10 200 Td (B) Tj ET"),
        &[group, state],
    );
    let placed: Vec<bool> = (0..page.lines.len())
        .flat_map(|line| cells(&page, line))
        .map(|cell| cell.is_some())
        .collect();
    assert_eq!(page.lines, ["A", "B"]);
    assert_eq!(placed, [false, true]);
}

const TO_UNICODE: &str = "1 beginbfrange <0001> <0063> <0041> endbfrange";

fn cid_font(encoding: &str, descendant: &str) -> (String, Vec<String>) {
    (
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /{encoding} /DescendantFonts [7 0 R] /ToUnicode 8 0 R >>"
        ),
        vec![
            format!("<< /Type /Font /Subtype /CIDFontType2 {descendant} >>"),
            stream(TO_UNICODE),
        ],
    )
}

#[test]
fn cid_widths_come_from_w_and_dw() {
    let descendant = "/DW 900 /W [1 [500 600] 10 12 700]";
    let content = format!("{FULL}BT /F1 10 Tf 10 100 Td <00010002000B0063> Tj ET");
    let (font, extra) = cid_font("Identity-H", descendant);
    let page = read(&font, "", &content, &extra);
    let ends = [10.0, 15.0, 21.0, 28.0, 37.0];
    for (i, cell) in cells(&page, 0).into_iter().enumerate() {
        assert!(!cell.unwrap().approximate);
        expect(
            cell,
            em(ends[i], ends[i + 1], 100.0, 10.0),
            Direction::Right,
        );
    }
    // 文字コードが CID でない符号化は `W` を引けないので、`DW` を近似にする。
    let (font, extra) = cid_font("UniJIS-UCS2-H", descendant);
    let page = read(&font, "", &content, &extra);
    let cell = cells(&page, 0)[1];
    assert!(cell.unwrap().approximate);
    expect(cell, em(19.0, 28.0, 100.0, 10.0), Direction::Right);
}

#[test]
fn a_font_without_widths_is_approximate() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Test >>";
    let page = read(
        font,
        "",
        &format!("{FULL}BT /F1 10 Tf 10 100 Td (AB) Tj ET"),
        &[],
    );
    let cell = cells(&page, 0)[1];
    assert!(cell.unwrap().approximate);
    expect(cell, em(15.0, 20.0, 100.0, 10.0), Direction::Right);
}

/// 幅の表の無い `name` のフォントで、`(10, 100)` から 10 pt で `shown` を置く。
fn standard(name: &str, encoding: &str, shown: &str) -> PageContent {
    let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} {encoding} >>");
    let content = format!("{FULL}BT /F1 10 Tf 10 100 Td <{shown}> Tj ET");
    read(&font, "", &content, &[])
}

/// 1 行目の字が、順に `widths`（1/1000）の幅を持つ。`None` は表に無い字で、
/// 幅の分からない時の 500 になる。近似の印は続きごとに付くので、表に無い字が
/// 1 つでもあれば、同じ続きの字の全部に付く。
#[track_caller]
fn expect_widths(page: &PageContent, widths: &[Option<u32>]) {
    let cells = cells(page, 0);
    assert_eq!(cells.len(), widths.len());
    let mut x = 10.0;
    let approximate = widths.contains(&None);
    for (cell, width) in cells.into_iter().zip(widths) {
        assert_eq!(cell.unwrap().approximate, approximate);
        let next = x + f64::from(width.unwrap_or(500)) / 100.0;
        expect(cell, em(x, next, 100.0, 10.0), Direction::Right);
        x = next;
    }
}

#[test]
fn helvetica_without_widths_uses_the_width_of_each_character() {
    expect_widths(&standard("Helvetica", "", "69696969"), &[Some(222); 4]);
    expect_widths(&standard("Helvetica", "", "57575757"), &[Some(944); 4]);
}

#[test]
fn each_standard_face_and_its_other_name_read_the_same_table() {
    // `i` と `W` の幅。
    for (names, narrow, wide) in [
        (
            &["Helvetica", "Helvetica-Oblique", "Arial", "Arial,Italic"][..],
            222,
            944,
        ),
        (
            &[
                "Helvetica-Bold",
                "Helvetica-BoldOblique",
                "Arial,Bold",
                "Arial,BoldItalic",
            ],
            278,
            944,
        ),
        (&["Times-Roman", "TimesNewRoman"], 278, 944),
        (&["Times-Bold", "TimesNewRoman,Bold"], 278, 1000),
        (&["Times-Italic", "TimesNewRoman,Italic"], 278, 833),
        (&["Times-BoldItalic", "TimesNewRoman,BoldItalic"], 278, 889),
    ] {
        for name in names {
            expect_widths(&standard(name, "", "6957"), &[Some(narrow), Some(wide)]);
        }
    }
}

#[test]
fn the_encoding_decides_which_character_a_code_is() {
    // `quoteright`（0x27）と `quotesingle`。
    expect_widths(&standard("Helvetica", "", "27"), &[Some(222)]);
    expect_widths(
        &standard("Helvetica", "/Encoding /WinAnsiEncoding", "2780"),
        &[Some(191), Some(556)],
    );
    expect_widths(
        &standard("Helvetica", "/Encoding /MacRomanEncoding", "DB"),
        &[Some(556)],
    );
    // StandardEncoding には 0x80 の字が無く、知らない符号化はどの字も分からない。
    expect_widths(&standard("Helvetica", "", "80"), &[None]);
    expect_widths(
        &standard("Helvetica", "/Encoding /MacExpertEncoding", "69"),
        &[None],
    );
}

#[test]
fn differences_replace_characters_and_an_unlisted_name_is_approximate() {
    let encoding =
        "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [65 /W /nosuchname] >>";
    expect_widths(
        &standard("Helvetica", encoding, "414269"),
        &[Some(944), None, Some(222)],
    );
}

#[test]
fn a_widths_array_wins_over_the_standard_table() {
    let font = simple_font().replace("/BaseFont /Test", "/BaseFont /Helvetica");
    let content = format!("{FULL}BT /F1 10 Tf 10 100 Td (A) Tj ET");
    expect_widths(&read(&font, "", &content, &[]), &[Some(500)]);
}

#[test]
fn courier_without_widths_advances_by_600() {
    for name in [
        "Courier",
        "Courier-Bold",
        "Courier-Oblique",
        "Courier-BoldOblique",
    ] {
        let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} >>");
        let page = read(
            &font,
            "",
            &format!("{FULL}BT /F1 10 Tf 10 100 Td (Ai) Tj ET"),
            &[],
        );
        let cell = cells(&page, 0)[1];
        assert!(!cell.unwrap().approximate, "{name}");
        expect(cell, em(16.0, 22.0, 100.0, 10.0), Direction::Right);
    }
}

#[test]
fn a_q_left_out_at_the_limit_takes_its_q_with_it() {
    let depth = MAX_GRAPHICS_STACK;
    let content = format!(
        "{} q 1 0 0 1 50 0 cm Q {} BT /F1 10 Tf 10 100 Td (A) Tj ET",
        "q 1 0 0 1 1 0 cm ".repeat(depth),
        "Q ".repeat(depth),
    );
    let page = simple(&content);
    // 積んだ分を全部戻すので、字は元の位置にある。
    expect(
        cells(&page, 0)[0],
        em(10.0, 15.0, 100.0, 10.0),
        Direction::Right,
    );
}

#[test]
fn a_rotated_page_keeps_places_on_the_picture() {
    // 回して見せる指定は、画像の上の割合を変えない。
    let page = read(
        &simple_font(),
        ">> /Rotate 90 /Extra <<",
        &format!("{FULL}BT /F1 10 Tf 10 100 Td (A) Tj ET"),
        &[],
    );
    expect(
        cells(&page, 0)[0],
        em(10.0, 15.0, 100.0, 10.0),
        Direction::Right,
    );
}

#[test]
fn vertical_fonts_advance_downward() {
    let content = format!("{FULL}BT /F1 10 Tf 100 200 Td <00010001> Tj <0002> Tj ET");
    let (font, extra) = cid_font("Identity-V", "");
    let page = read(&font, "", &content, &extra);
    // 原点は字の上の中央。`DW2` の既定は下へ 1000。
    let cells_default = cells(&page, 0);
    expect(
        cells_default[0],
        [95.0, 190.0, 105.0, 200.0],
        Direction::Down,
    );
    expect(
        cells_default[1],
        [95.0, 180.0, 105.0, 190.0],
        Direction::Down,
    );
    expect(
        cells_default[2],
        [95.0, 170.0, 105.0, 180.0],
        Direction::Down,
    );
    let (font, extra) = cid_font("Identity-V", "/DW2 [880 -500] /W2 [2 [-800 250 880]]");
    let page = read(&font, "", &content, &extra);
    let changed = cells(&page, 0);
    expect(changed[1], [95.0, 190.0, 105.0, 195.0], Direction::Down);
    expect(changed[2], [97.5, 182.0, 107.5, 190.0], Direction::Down);
    // `TJ` の正の数は下へ動かし、横の倍率は縦の進みに掛からない。
    let (font, extra) = cid_font("Identity-V", "");
    let page = read(
        &font,
        "",
        &format!("{FULL}BT /F1 10 Tf 50 Tz 100 200 Td [<0001> 200 <0001>] TJ ET"),
        &extra,
    );
    let pulled = cells(&page, 0);
    expect(pulled[0], [97.5, 190.0, 102.5, 200.0], Direction::Down);
    expect(pulled[1], [97.5, 178.0, 102.5, 190.0], Direction::Down);
}

#[test]
fn a_type3_font_uses_its_font_matrix() {
    let font = "<< /Type /Font /Subtype /Type3 /FontMatrix [0.01 0 0 0.01 0 0] /FontBBox [0 0 100 100] /FirstChar 65 /Widths [50] /CharProcs << >> >>";
    let page = read(
        font,
        "",
        &format!("{FULL}BT /F1 10 Tf 10 100 Td (A) Tj ET"),
        &[],
    );
    expect(
        cells(&page, 0)[0],
        em(10.0, 15.0, 100.0, 10.0),
        Direction::Right,
    );
}

#[test]
fn places_are_relative_to_the_drawn_image() {
    let text = "BT /F1 10 Tf 50 100 Td (A) Tj ET";
    // 90 度回して置いた画像: 右へ進む字は、画像の上では下へ進む。
    let page = read(
        &simple_font(),
        "",
        &format!("q 0 400 -200 0 200 0 cm /Im Do Q {text}"),
        &[],
    );
    let cell = cells(&page, 0)[0].unwrap();
    let want = [98.8 / 400.0, 50.0 / 200.0, 108.8 / 400.0, 55.0 / 200.0];
    for (got, want) in [cell.x0, cell.y0, cell.x1, cell.y1].into_iter().zip(want) {
        assert!(close(got, want), "{got} != {want}");
    }
    assert_eq!(cell.direction, Direction::Down);
    // ページの一部だけの画像: 外の字は落とし、またぐ字は端で切る。
    let page = read(
        &simple_font(),
        "",
        "q 100 0 0 100 50 50 cm /Im Do Q BT /F1 10 Tf 60 60 Td (A) Tj \
         -12 0 Td (A) Tj 0 300 Td (A) Tj ET",
        &[],
    );
    let inside = cells(&page, 0)[0].unwrap();
    assert!(close(inside.x0, 0.1) && close(inside.x1, 0.15));
    assert!(close(inside.y0, 1.0 - 0.188) && close(inside.y1, 1.0 - 0.088));
    let straddling = cells(&page, 0)[1].unwrap();
    assert!(close(straddling.x0, 0.0) && close(straddling.x1, 0.03));
    assert_eq!(cells(&page, 1), [None]);
}

#[test]
fn the_widest_draw_of_an_image_is_used() {
    let page = read(
        &simple_font(),
        "",
        "q 10 0 0 10 0 0 cm /Im Do Q q 200 0 0 400 0 0 cm /Im Do Q q 5 0 0 5 0 0 cm /Im Do Q",
        &[],
    );
    assert_eq!(
        placement_of(&page.images, &page.draws, &page.images[0]),
        Some([200.0, 0.0, 0.0, 400.0, 0.0, 0.0])
    );
    // 内容の流れで置いていない画像には、場所が無い。
    let page = read(&simple_font(), "", "BT /F1 10 Tf (A) Tj ET", &[]);
    assert_eq!(
        placement_of(&page.images, &page.draws, &Object::Reference((5, 0))),
        None
    );
}

#[test]
fn spaces_trimmed_from_a_line_are_trimmed_from_its_places() {
    let page = simple("BT /F1 10 Tf 10 100 Td ( ) Tj (  A  ) Tj ( ) Tj ET");
    assert_eq!(page.lines, ["A"]);
    let cells = cells(&page, 0);
    assert_eq!(cells.len(), 1);
    expect(cells[0], em(17.5, 22.5, 100.0, 10.0), Direction::Right);
    // 空白だけの行は、本文にも場所にも残らない。
    let page = simple("BT /F1 10 Tf ( ) Tj 0 -10 Td (B) Tj ET");
    assert_eq!(page.lines, ["B"]);
    assert_eq!(page.text.runs.len(), 1);
}

#[test]
fn numbers_out_of_range_drop_the_places_and_keep_the_text() {
    for state in [
        "1e999 0 0 1 0 0 Tm",
        "NaN 0 0 NaN 0 0 Tm",
        "0 0 0 0 0 0 Tm",
        "1 0 0 1 9999999 0 Tm",
        "/F1 0 Tf",
        "/F1 1e30 Tf",
        "1e30 Tc",
        "NaN Tz",
        "-inf Ts",
        "1e308 TL T*",
    ] {
        let page = simple(&format!("BT /F1 10 Tf {state} (AB) Tj ET"));
        assert_eq!(page.lines, ["AB"], "{state}");
        assert_eq!(cells(&page, 0), [None, None], "{state}");
    }
    // 逆の無い変形で置いた画像には、場所を付けない。
    let page = simple("BT /F1 10 Tf (A) Tj ET");
    assert_eq!(page.text.cells(0, &[0.0; 6]), [None]);
    assert_eq!(page.text.cells(0, &[f64::NAN; 6]), [None]);
    assert_eq!(page.text.cells(9, &IDENTITY), []);
    // 深すぎる `q` と、余る `Q`。
    let deep = "q ".repeat(1000) + &"Q ".repeat(2000);
    let page = simple(&format!("{deep}BT /F1 10 Tf 10 100 Td (A) Tj ET"));
    assert_eq!(page.lines, ["A"]);
}

#[test]
fn broken_width_tables_do_not_stop_the_page() {
    for descendant in [
        "/W [1]",
        "/W [(x) [1]]",
        "/W [5 1 500]",
        "/W [-1 [500]]",
        "/W [1 [(x) 500]]",
        "/W [1 2]",
        "/W 7",
        "/DW (x) /W2 [1 [1 2]] /DW2 [1]",
    ] {
        for encoding in ["Identity-H", "Identity-V"] {
            let (font, extra) = cid_font(encoding, descendant);
            let page = read(&font, "", "BT /F1 10 Tf <0001> Tj ET", &extra);
            assert_eq!(page.lines, ["A"], "{descendant}");
        }
    }
    for font in [
        "<< /Type /Font /Subtype /TrueType /Widths 3 >>",
        "<< /Type /Font /Subtype /TrueType /FirstChar -9 /Widths [(x) 1e30] >>",
        "<< /Type /Font /Subtype /Type3 /FontMatrix [] /Widths [1] >>",
        "<< /Type /Font /Subtype /Type0 /DescendantFonts [] >>",
        "7",
    ] {
        let page = read(font, "", "BT /F1 10 Tf (AB) Tj ET", &[]);
        assert_eq!(page.lines.len(), 1, "{font}");
    }
}

#[test]
fn huge_width_tables_are_cut_at_the_limits() {
    let many = "0 [1]\n".repeat(MAX_CID_RANGES + 100);
    let long = "1 ".repeat(MAX_CID_ELEMENTS + 100);
    for table in [format!("/W [{many}]"), format!("/W [0 [{long}]]")] {
        let (font, extra) = cid_font("Identity-H", &table);
        let page = read(&font, "", "BT /F1 10 Tf <0001> Tj ET", &extra);
        assert_eq!(page.lines, ["A"]);
    }
    // 本 1 冊の幅の数を使い切ると、それより後のフォントは既定の幅になる。
    let descendant = "/W [1 [500 600]]";
    let (font, extra) = cid_font("Identity-H", descendant);
    let mut objects = vec![
        "<< /Type /Catalog >>".to_string(),
        "<< >>".into(),
        "<< >>".into(),
        "<< >>".into(),
        "<< >>".into(),
        font,
    ];
    objects.extend(extra);
    let objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
    let doc = Document::load_mem(&assemble(&objects, "/Root 1 0 R")).unwrap();
    let font = doc.get_dictionary((6, 0)).unwrap();
    let mut cache = MetricsCache {
        widths: MAX_BOOK_WIDTHS - 1,
        ..MetricsCache::default()
    };
    let metrics = cache.get(&doc, font);
    assert_eq!(cache.widths, MAX_BOOK_WIDTHS);
    assert_eq!(metrics.width(1).0, 0.5);
    assert_eq!(metrics.width(2).0, 1.0);
    // 同じ辞書は読み直さない。
    assert!(Rc::ptr_eq(&metrics, &cache.get(&doc, font)));
}

#[test]
fn a_page_past_the_limits_has_text_but_no_places() {
    let runs = "(A)Tj ".repeat(MAX_PAGE_RUNS + 1);
    let chars = format!("({})Tj ", "A".repeat(MAX_PAGE_CHARS + 1));
    for (content, len) in [(runs, MAX_PAGE_RUNS + 1), (chars, MAX_PAGE_CHARS + 1)] {
        // 位置が座標の上限を超えないように、小さい字にする。
        let page = simple(&format!("BT /F1 0.1 Tf {content}ET BT (B) Tj ET"));
        assert_eq!(page.lines.len(), 2);
        assert_eq!(page.lines[0].len(), len);
        assert_eq!(
            (page.text.lines.len(), page.text.runs.len()),
            (0, 0),
            "{len}"
        );
    }
}
