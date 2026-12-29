//! 要素の `line-height` が行の高さと字の置き場所に効く。

use crate::display::{DisplayItem, Page};
use crate::{LayoutSettings, LinePitchMode, WritingMode};

fn lay_out(css: &str, body: &str, settings: LayoutSettings) -> Vec<Page> {
    let book = crate::book::BookParts {
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_book();
    crate::Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

fn settings() -> LayoutSettings {
    LayoutSettings {
        font_size: 20.0,
        ..LayoutSettings::default()
    }
}

/// 横組みの 1 ページ目の行の高さ。
fn rows(css: &str, body: &str, settings: LayoutSettings) -> Vec<f32> {
    let pages = lay_out(css, body, settings);
    pages[0].lines().iter().map(|l| l.rect().height).collect()
}

#[track_caller]
fn assert_rows(css: &str, body: &str, settings: LayoutSettings, want: &[f32]) {
    let got = rows(css, body, settings);
    assert!(
        got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01),
        "rows {got:?}, want {want:?}"
    );
}

#[test]
fn the_line_height_of_a_block_is_the_height_of_its_lines() {
    let css = "p.a { line-height: 3; margin: 0 } p.b { line-height: 1; margin: 0 }";
    let body = r#"<p class="a">あ<br/>い</p><p class="b">う</p>"#;
    assert_rows(css, body, settings(), &[60.0, 60.0, 20.0]);
}

#[test]
fn a_vertical_column_takes_the_line_height_of_its_block() {
    let mut vertical = settings();
    vertical.writing_mode = Some(WritingMode::Vertical);
    let pages = lay_out("p { line-height: 3 }", "<p>あ<br/>い</p>", vertical);
    let widths: Vec<f32> = pages[0].lines().iter().map(|l| l.rect().width).collect();
    assert!(widths.iter().all(|w| (w - 60.0).abs() < 0.01), "{widths:?}");
}

#[test]
fn a_larger_letter_under_pixels_widens_its_line_by_what_sticks_out() {
    // 16px・24px の中の 32px の字: 上 24.16、下 5.92。
    let css = "p { line-height: 24px; margin: 0 } span { font-size: 2em }";
    let mut sixteen = settings();
    sixteen.font_size = 16.0;
    assert_rows(
        css,
        "<p>あ<span>い</span><br/>う</p>",
        sixteen,
        &[30.08, 24.0],
    );
}

#[test]
fn a_factor_inherited_by_a_larger_letter_widens_only_its_line() {
    let css = "p { line-height: 1; margin: 0 } span { font-size: 2em }";
    let body = "<p>あ<span>い</span><br/>う</p>";
    assert_rows(css, body, settings(), &[40.0, 20.0]);
}

#[test]
fn an_element_inside_a_block_without_a_line_height_can_only_widen_the_line() {
    let css = "span { line-height: 3 } b { line-height: 0 }";
    let body = "<p>あ<span>い</span><br/><b>う</b></p>";
    assert_rows(css, body, settings(), &[60.0, 36.0]);
}

#[test]
fn a_line_height_below_half_the_font_size_is_half_of_it() {
    assert_rows(
        "p { line-height: 0 }",
        "<p>あ<br/>い</p>",
        settings(),
        &[10.0, 10.0],
    );
}

#[test]
fn a_heading_with_a_line_height_is_not_rounded_up_to_the_pitch() {
    let css = "body { line-height: 1.5 } h1 { font-size: 2em; line-height: 1.2; margin: 0 }";
    assert_rows(css, "<h1>あ</h1>", settings(), &[48.0]);
}

#[test]
fn a_line_pitch_wins_unless_it_stands_in_for_the_body() {
    let css = "body { line-height: 1.6; margin: 0 } p { margin: 0 } p.w { line-height: 3.2 }";
    let body = r#"<p>あ</p><p class="w">い</p>"#;
    let mut chosen = settings();
    chosen.line_pitch = Some(40.0);
    assert_rows(css, body, chosen.clone(), &[40.0, 40.0]);
    // body の 32px を 40px に置き換え、要素の 64px は比を保って 80px。
    chosen.line_pitch_mode = LinePitchMode::Base;
    assert_rows(css, body, chosen, &[40.0, 80.0]);
}

#[test]
fn the_letters_of_a_block_with_a_line_height_keep_room_below() {
    // 60px の行の 20px の字は、下に min(60 × 0.12, 20) = 7.2px を残す。
    let pages = lay_out("p { line-height: 3 }", "<p>あ</p>", settings());
    let line = pages[0].lines()[0].rect();
    let glyph = pages[0]
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.clone()),
            _ => None,
        })
        .unwrap();
    let below = line.y + line.height - (glyph.y + glyph.font_size);
    assert!((below - 7.2).abs() < 0.01, "{below}");
    // 1.32 倍より低い行は、字を中央に寄せる。
    let pages = lay_out("p { line-height: 1 }", "<p>あ</p>", settings());
    let line = pages[0].lines()[0].rect();
    let y = pages[0]
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.y),
            _ => None,
        })
        .unwrap();
    assert!((y - line.y).abs() < 0.01, "{y} {line:?}");
}

#[test]
fn every_line_of_a_block_with_ruby_leaves_room_for_the_reading() {
    // 20px の親字と 10px の読み。読みの無い行も同じ高さにする。
    let css = "p { line-height: 1; margin: 0 }";
    let body = "<p>あ<br/><ruby>漢<rt>かん</rt></ruby></p><p>い</p>";
    let got = rows(css, body, settings());
    assert!((got[0] - got[1]).abs() < 0.01 && got[0] >= 30.0, "{got:?}");
    assert!((got[2] - 20.0).abs() < 0.01, "{got:?}");
}

#[test]
fn emphasis_marks_on_both_sides_of_a_block_add_up() {
    let css = "p { line-height: 1; margin: 0 } .a { -webkit-text-emphasis: dot } \
               .b { -webkit-text-emphasis: dot; text-emphasis-position: under }";
    let over = rows(css, r#"<p><span class="a">あ</span></p>"#, settings());
    let both = rows(
        css,
        r#"<p><span class="a">あ</span><br/><span class="b">い</span></p>"#,
        settings(),
    );
    assert!(over[0] >= 30.0, "{over:?}");
    assert!(
        both[0] >= over[0] + 9.9 && (both[0] - both[1]).abs() < 0.01,
        "{both:?}"
    );
}

#[test]
fn ruby_widens_an_unspecified_block_only_where_the_pitch_stands_in_for_the_body() {
    let body = "<p>あ<br/><ruby>漢<rt>かん</rt></ruby></p>";
    let mut chosen = settings();
    // 字の 1.35 倍より広い送りにする。
    chosen.line_pitch = Some(28.0);
    assert_rows("p { margin: 0 }", body, chosen.clone(), &[28.0, 28.0]);
    chosen.line_pitch_mode = LinePitchMode::Base;
    let got = rows("p { margin: 0 }", body, chosen);
    assert!((got[0] - got[1]).abs() < 0.01 && got[0] >= 30.0, "{got:?}");
    assert!(got[0] > 28.0, "{got:?}");
}

/// どのページの字も、本文の枠の外に出ない。
#[track_caller]
fn assert_letters_inside(pages: &[Page]) {
    for (index, page) in pages.iter().enumerate() {
        let content = page.content_rect();
        for item in page.items() {
            let DisplayItem::Glyph(g) = item else {
                continue;
            };
            let (width, height) = (g.font_size, g.font_size);
            assert!(
                g.x >= content.x - 0.01
                    && g.y >= content.y - 0.01
                    && g.x + width <= content.x + content.width + 0.01
                    && g.y + height <= content.y + content.height + 0.01,
                "page {index}: ({}, {}) size {} outside {content:?}",
                g.x,
                g.y,
                g.font_size
            );
        }
    }
}

fn vertical_settings() -> LayoutSettings {
    LayoutSettings {
        writing_mode: Some(WritingMode::Vertical),
        ..settings()
    }
}

#[test]
fn letters_taller_than_their_lines_stay_inside_every_page() {
    // 20px の字より低い行は、字が行の上と下に出る。
    let css = "p { line-height: 12px; margin: 0 }";
    let body = "<p>あ<br/></p>".repeat(200);
    for settings in [settings(), vertical_settings()] {
        let pages = lay_out(css, &body, settings);
        assert!(pages.len() > 2);
        assert_letters_inside(&pages);
    }
}

#[test]
fn a_reading_that_sticks_out_stays_inside_the_page() {
    let body = "<p><ruby>漢<rt>かん</rt></ruby></p>".repeat(100);
    for side in ["over", "under"] {
        let css = format!("p {{ line-height: 1; margin: 0 }} ruby {{ ruby-position: {side} }}");
        for settings in [settings(), vertical_settings()] {
            assert_letters_inside(&lay_out(&css, &body, settings));
        }
    }
}

#[test]
fn columns_hold_lines_taller_than_the_pitch() {
    let css = "div { column-count: 2 } p { line-height: 3; margin: 0 }";
    let body = format!("<div>{}</div>", "<p>あ</p>".repeat(100));
    for settings in [settings(), vertical_settings()] {
        let pages = lay_out(css, &body, settings);
        assert_letters_inside(&pages);
    }
}

#[test]
fn a_line_taller_than_the_page_takes_a_page_of_its_own() {
    // 本文の高さは 110px で、行は 200px。
    let css = "p { line-height: 200px; margin: 0 }";
    let low = LayoutSettings {
        page_height: 200.0,
        ..settings()
    };
    let pages = lay_out(css, "<p>あ<br/>い</p>", low);
    assert_eq!(pages.len(), 2);
    assert_letters_inside(&pages);
}

#[test]
fn a_caret_on_a_line_lower_than_its_letters_is_as_tall_as_they_are() {
    // 20px の字より低い行。
    let css = "p { line-height: 12px; margin: 0 }";
    for (settings, vertical) in [(settings(), false), (vertical_settings(), true)] {
        let pages = lay_out(css, "<p>あ</p>", settings);
        let caret = pages[0].caret_rect(pages[0].range().start()).unwrap();
        let across = if vertical { caret.width } else { caret.height };
        assert!(across >= 20.0 - 0.01, "{caret:?}");
    }
}

/// 全部のページの行の数。
fn lines_per_page(pages: &[Page]) -> Vec<usize> {
    pages.iter().map(|p| p.lines().len()).collect()
}

#[test]
fn the_lookahead_of_a_tight_block_measures_what_the_page_holds() {
    // 字より低い行の下の圏点。ページの終わりの前後の高さで、段落を分ける指定を変えても、
    // 置く行の数は変わらず、字は枠の外に出ない。
    let css = "p { line-height: 1; margin: 0; orphans: 1; widows: 1 } \
               .m { -webkit-text-emphasis: dot; text-emphasis-position: under } \
               .k { break-inside: avoid } .a { break-after: avoid }";
    let filler = "<p>あ</p>";
    for class in ["m", "m k", "m a"] {
        for before in 1..40 {
            let body = format!(
                "{}<p class=\"{class}\">あ<br/>い</p>{filler}",
                filler.repeat(before)
            );
            let low = LayoutSettings {
                page_height: 250.0,
                ..settings()
            };
            let pages = lay_out(css, &body, low);
            assert_letters_inside(&pages);
            assert!(
                lines_per_page(&pages).iter().all(|&n| n > 0),
                "{class} {before}: {:?}",
                lines_per_page(&pages)
            );
        }
    }
}

#[test]
fn a_paragraph_kept_whole_counts_what_sticks_out_below_its_last_line() {
    // 16px の行の 20px の字は、行の上と下に 2px ずつ出る。5 行の後の 2 行は、行の高さだけなら
    // 本文の 115px に入るが、下へ出る分を足すと入らない。
    let css = "p { line-height: 0.8; margin: 0; orphans: 1; widows: 1 } .k { break-inside: avoid }";
    let body = format!("{}<p class=\"k\">き<br/>く</p>", "<p>あ</p>".repeat(5));
    let low = LayoutSettings {
        page_height: 205.0,
        ..settings()
    };
    let pages = lay_out(css, &body, low);
    assert_letters_inside(&pages);
    assert_eq!(lines_per_page(&pages), [5, 2]);
}

#[test]
fn each_block_of_a_column_group_keeps_its_line_height() {
    let css =
        "body { column-count: 2 } p { margin: 0 } .a { line-height: 1 } .b { line-height: 3 }";
    let body = r#"<p class="a">あ<br/>い</p><p class="b">う<br/>え</p>"#;
    assert_rows(css, body, settings(), &[20.0, 20.0, 60.0, 60.0]);
}

#[test]
fn the_length_of_a_band_takes_what_sticks_out_below_its_last_line() {
    let css = "p { line-height: 1; margin: 0 } \
               p { -webkit-text-emphasis: dot; text-emphasis-position: under }";
    let low = LayoutSettings {
        page_height: 200.0,
        ..settings()
    };
    let pages = lay_out(css, &"<p>あ</p>".repeat(20), low);
    // 最後の帯の後には何もつながないので、長さを持たない。
    assert!(pages.len() > 2);
    for page in &pages[..pages.len() - 1] {
        let top = page.content_rect().y;
        let end = page
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.y + g.font_size),
                _ => None,
            })
            .fold(top, f32::max);
        assert!(
            top + page.flow_used >= end - 0.01,
            "{end} {}",
            page.flow_used
        );
    }
}

#[test]
fn what_stuck_out_on_a_page_does_not_lengthen_the_band_after_a_table() {
    // 下の傍点のある段落、ページをまたぐ表、短い段落、強制の改ページの順。
    let css = "p { line-height: 1; margin: 0 } td { padding: 0 } \
               .u { -webkit-text-emphasis: dot; text-emphasis-position: under } \
               .next { page-break-before: always }";
    let body = format!(
        "{}<table>{}</table><p>う</p><p class=\"next\">え</p>",
        "<p class=\"u\">あ</p>".repeat(6),
        "<tr><td>い</td></tr>".repeat(4),
    );
    let low = LayoutSettings {
        page_height: 200.0,
        margin: Some(0.0),
        ..settings()
    };
    let pages = lay_out(css, &body, low);
    assert!(pages.len() >= 3, "{}", pages.len());
    // 強制の改ページの前のページ。表の続きと短い段落がある。
    let page = &pages[pages.len() - 2];
    let last = page.lines().last().unwrap().rect();
    let end = last.y + last.height - page.content_rect().y;
    assert!(
        (page.flow_used - end).abs() < 0.01,
        "{} {end}",
        page.flow_used
    );
}

/// 注記の分の高さが行の送りより高い、`Base` の設定。
fn low_base(page_height: f32) -> LayoutSettings {
    LayoutSettings {
        page_height,
        margin: Some(0.0),
        line_pitch: Some(20.0),
        line_pitch_mode: LinePitchMode::Base,
        ..settings()
    }
}

#[test]
fn widows_count_the_room_the_readings_take_under_a_low_base_pitch() {
    // 3 行のうち 2 行しか入らないので、残りを 1 行にしないために段落ごと次のページへ送る。
    let body = format!(
        "<p>あ</p><p>{}</p>",
        ["<ruby>漢<rt>かん</rt></ruby>"; 3].join("<br/>")
    );
    let pages = lay_out("p { margin: 0 }", &body, low_base(100.0));
    let lines: Vec<usize> = pages.iter().map(|p| p.lines().len()).collect();
    assert_eq!(lines, [1, 3]);
}

#[test]
fn columns_count_the_room_the_readings_take_under_a_low_base_pitch() {
    let body = format!(
        "<p>{}</p>",
        ["<ruby>漢<rt>かん</rt></ruby>"; 16].join("<br/>")
    );
    let css = "body { column-count: 2 } p { margin: 0 }";
    let pages = lay_out(css, &body, low_base(100.0));
    // ルビは行の上の余白に出るので、行の箱で確かめる。
    for line in pages.iter().flat_map(|p| p.lines()) {
        assert!(line.rect().y + line.rect().height <= 100.01, "{line:?}");
    }
}

#[test]
fn a_caret_on_a_turned_page_is_as_tall_as_its_letters() {
    let css = "p { line-height: 12px; margin: 0 } body { direction: rtl }";
    let pages = lay_out(css, "<p>\u{5d0}\u{5d1}</p>", settings());
    let caret = pages[0].caret_rect(pages[0].range().start()).unwrap();
    assert!(caret.height >= 20.0 - 0.01, "{caret:?}");
}

/// 段の高さに合わせて配った結果、同じ比の違う大きさのブロックも、それぞれの高さを保つ。
#[test]
fn blocks_of_one_ratio_keep_their_own_heights_in_a_column_group() {
    let css = "body { column-count: 2; line-height: 1.5 } p { margin: 0 } .b { font-size: 2em }";
    let body = r#"<p class="b">あ<br/>い</p><p>う<br/>え</p>"#;
    assert_rows(css, body, settings(), &[60.0, 60.0, 30.0, 30.0]);
}

#[test]
fn a_tall_formula_on_tight_lines_stays_on_its_page() {
    let formula = r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mfrac><mi>a</mi><mfrac><mi>b</mi><mi>c</mi></mfrac></mfrac></math>"#;
    let body = format!("<p>あ{formula}い</p>").repeat(30);
    for height in ["1", "1.2"] {
        let css = format!("p {{ line-height: {height}; margin: 0 }}");
        let pages = lay_out(&css, &body, settings());
        for page in &pages {
            let bottom = page.content_rect().y + page.content_rect().height;
            for line in page.lines() {
                assert!(line.rect().y + line.rect().height <= bottom + 0.01);
            }
        }
    }
}

#[test]
fn line_boxes_of_a_paragraph_meet_without_overlapping() {
    let css = "p { line-height: 1; margin: 0 }";
    let pages = lay_out(
        css,
        "<p>あ<ruby>漢<rt>かん</rt></ruby><br/>い<br/>う</p>",
        settings(),
    );
    let lines = pages[0].lines();
    for pair in lines.windows(2) {
        let (a, b) = (pair[0].rect(), pair[1].rect());
        assert!((a.y + a.height - b.y).abs() < 0.01, "{a:?} {b:?}");
    }
    for line in lines {
        let r = line.rect();
        let hit = pages[0]
            .line_at_point(r.x + 1.0, r.y + r.height / 2.0)
            .unwrap();
        assert_eq!(hit.rect(), r);
    }
}

#[test]
fn a_cell_keeps_its_own_spacing_whatever_the_line_height_says() {
    let body = "<table><tr><td>あ<br/>い</td></tr></table>";
    let mut chosen = settings();
    chosen.line_pitch = Some(40.0);
    let plain = rows("", body, chosen.clone());
    let specified = rows("td { line-height: 3 }", body, chosen);
    assert_eq!(plain, specified);
}

#[test]
fn the_font_shorthand_resets_the_line_height() {
    let css =
        "p { line-height: 3; margin: 0 } .a { font: bold 1em serif } .b { font: 20px/30px serif }";
    let got = rows(css, r#"<p class="a">あ</p><p class="b">い</p>"#, settings());
    // 省いた行の高さは指定なし（行の送り 36px）。px は字の大きさの設定に合わせて 30 × 20 ÷ 16。
    assert!(
        (got[0] - 36.0).abs() < 0.01 && (got[1] - 37.5).abs() < 0.01,
        "{got:?}"
    );
}

#[test]
fn a_body_of_no_height_or_no_size_leaves_the_base_ratio_finite() {
    let body = "<p>あ</p>";
    let mut chosen = settings();
    chosen.line_pitch = Some(40.0);
    chosen.line_pitch_mode = LinePitchMode::Base;
    for css in [
        "body { line-height: 0 }",
        "body { line-height: 0.0000001 }",
        "body { line-height: 0px }",
        "body { line-height: 0.001px }",
        "body { font-size: 0 } p { font-size: 20px; line-height: 2 }",
        "body { font-size: 0.0001px } p { font-size: 20px; line-height: 2 }",
        "body { font-size: 0; line-height: 0 }",
    ] {
        let got = rows(css, body, chosen.clone());
        assert!(
            got.iter().all(|h| h.is_finite() && *h > 0.0 && *h <= 200.0),
            "{css}: {got:?}"
        );
    }
}

/// 白い PNG。
fn png(width: u32, height: u32) -> Vec<u8> {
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

/// `a.png`（40×40）と `w.png`（600×60）を持つ本を組む。
fn lay_out_images(css: &str, body: &str, settings: LayoutSettings) -> Vec<Page> {
    let mut book = crate::book::BookParts {
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    };
    book.images
        .insert("OEBPS/a.png".to_string(), png(40, 40).into());
    book.images
        .insert("OEBPS/w.png".to_string(), png(600, 60).into());
    crate::Engine::new()
        .session(book.into_book())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

fn sixteen() -> LayoutSettings {
    LayoutSettings {
        font_size: 16.0,
        line_pitch: Some(24.0),
        ..LayoutSettings::default()
    }
}

/// ページの画像の矩形。
fn images(page: &Page) -> Vec<crate::display::Rect> {
    page.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some(i.rect),
            _ => None,
        })
        .collect()
}

fn heights(page: &Page) -> Vec<f32> {
    page.lines().iter().map(|l| l.rect().height).collect()
}

fn near(got: f32, want: f32) -> bool {
    (got - want).abs() < 0.05
}

#[test]
fn an_image_taller_than_the_line_sits_in_a_taller_line() {
    let css = "p { margin: 0; text-indent: 0 }";
    for align in ["baseline", "middle", "top", "bottom"] {
        let body =
            format!(r#"<p>あ<img src="a.png" style="vertical-align:{align}"/>い</p><p>う</p>"#);
        let pages = lay_out_images(css, &body, sixteen());
        let page = &pages[0];
        let got = heights(page);
        let image = images(page)[0];
        let line = page.lines()[0].rect();
        assert_eq!(got.len(), 2, "{align}: {got:?}");
        assert!(
            image.y >= line.y - 0.05 && image.y + image.height <= line.y + line.height + 0.05,
            "{align}: {image:?} {line:?}"
        );
        assert!(near(got[1], 24.0), "{align}: {got:?}");
        // 字は 2 つとも画像と同じ行にある。
        assert_eq!(page.lines()[0].range().range().end().get(), 2, "{align}");
    }
}

#[test]
fn an_image_no_taller_than_the_line_keeps_the_line_pitch() {
    let css = "p { margin: 0; text-indent: 0 } img { width: 20px; height: 20px }";
    let pages = lay_out_images(css, r#"<p>あ<img src="a.png"/>い</p>"#, sixteen());
    assert!(near(heights(&pages[0])[0], 24.0));
}

#[test]
fn an_image_wider_than_the_line_shrinks_to_it() {
    let css = "p { margin: 0; text-indent: 0 }";
    let narrow = LayoutSettings {
        page_width: 300.0,
        ..sixteen()
    };
    for css in [
        css.to_string(),
        format!("{css} body {{ column-count: 2 }}"),
        format!("{css} p {{ margin: 0 2em; padding: 4px; border: 1px solid }}"),
    ] {
        let pages = lay_out_images(&css, r#"<p>あ<img src="w.png"/>い</p>"#, narrow.clone());
        let page = &pages[0];
        let image = images(page)[0];
        let content = page.content_rect();
        assert!(
            image.width <= content.width + 0.05 && near(image.height, image.width / 10.0),
            "{css}: {image:?}"
        );
    }
}

#[test]
fn a_wide_image_in_a_table_cell_does_not_cover_the_next_row() {
    let css = "p { margin: 0 } td { padding: 0 }";
    let body = r#"<table><tr><td>あ<img src="a.png"/></td></tr><tr><td>い</td></tr></table>"#;
    let pages = lay_out_images(css, body, sixteen());
    let page = &pages[0];
    let image = images(page)[0];
    let below = page
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) if g.source_char() == 'い' => Some(g.y),
            _ => None,
        })
        .unwrap();
    assert!(image.y + image.height <= below + 0.05, "{image:?} {below}");
}

#[test]
fn a_paragraph_of_only_images_keeps_its_own_block() {
    let css = "p { margin: 0 }";
    let pages = lay_out_images(css, r#"<p><img src="a.png"/></p>"#, sixteen());
    assert!(pages[0].lines().is_empty(), "{:?}", heights(&pages[0]));
}

#[test]
fn an_image_alone_on_a_line_after_a_break_takes_no_blank_line() {
    let css = "p { margin: 0 }";
    let body = r#"<p>あ<br/><img src="a.png"/><br/>い</p>"#;
    let pages = lay_out_images(css, body, sixteen());
    let page = &pages[0];
    // 高さ 40px の画像は、行の送り 24px の 2 つ分。行の頭の端に置き、字下げは掛けない。
    let got = heights(page);
    assert!(got.len() == 3 && near(got[1], 48.0), "{got:?}");
    let image = images(page)[0];
    let line = page.lines()[1].rect();
    assert!(
        near(image.y, line.y) && near(image.x, line.x),
        "{image:?} {line:?}"
    );
    // 2 つ目の `<br>` は空行になる。
    let body = r#"<p>あ<br/><img src="a.png"/><br/><br/>い</p>"#;
    assert_eq!(heights(&lay_out_images(css, body, sixteen())[0]).len(), 4);
    // 指定のあるブロックでは、指定と画像の高さの大きい方。
    for (lh, want) in [(64.0, 64.0), (20.0, 40.0)] {
        let css = format!("p {{ margin: 0; line-height: {lh}px }}");
        let body = r#"<p>あ<br/><img src="a.png"/><br/>い</p>"#;
        let mut book_pitch = sixteen();
        book_pitch.line_pitch = None;
        let got = heights(&lay_out_images(&css, body, book_pitch)[0]);
        assert!(near(got[1], want), "{lh}: {got:?}");
    }
}

#[test]
fn a_block_image_and_a_picture_taller_than_the_page_keep_their_own_blocks() {
    let css = "p { margin: 0 } img { display: block }";
    let body = r#"<p>あ<img src="a.png"/>い</p>"#;
    let pages = lay_out_images(css, body, sixteen());
    assert_eq!(heights(&pages[0]).len(), 2);
    let pages = lay_out_images(
        "p { margin: 0 } img { width: 40px; height: 2000px }",
        body,
        sixteen(),
    );
    // ページより高い画像は行に入れない。字の行の高さは行の送りのまま。
    let all: Vec<f32> = pages.iter().flat_map(heights).collect();
    assert!(all.len() == 2 && all.iter().all(|h| *h < 30.0), "{all:?}");
}

#[test]
fn a_page_holding_only_an_image_line_keeps_its_place_in_the_text() {
    let css = "p { margin: 0 }";
    let body = r#"<p>あいう<br/><img src="a.png"/><br/>え</p>"#;
    let low = LayoutSettings {
        page_height: 48.0,
        margin: Some(0.0),
        ..sixteen()
    };
    let pages = lay_out_images(css, body, low);
    assert_eq!(pages.len(), 3);
    assert_eq!(images(&pages[1]).len(), 1);
    let spans: Vec<(usize, usize)> = pages
        .iter()
        .map(|p| {
            let r = p.range().range();
            (r.start().get(), r.end().get())
        })
        .collect();
    assert!(
        spans[1].0 >= spans[0].1 && spans[1].1 <= spans[2].0 && spans[1].0 > 0,
        "{spans:?}"
    );
}

#[test]
fn an_aligned_image_stays_inside_its_line_box() {
    for align in ["baseline", "middle", "top", "bottom"] {
        for lh in ["", "line-height: 16px;"] {
            let css = format!("p {{ margin: 0; {lh} }} img {{ vertical-align: {align} }}");
            let body = r#"<p>あ<img src="a.png"/>い</p>"#;
            let mut settings = sixteen();
            if !lh.is_empty() {
                settings.line_pitch = None;
            }
            let pages = lay_out_images(&css, body, settings);
            let image = images(&pages[0])[0];
            let line = pages[0].lines()[0].rect();
            assert!(
                image.y >= line.y - 0.01 && image.y + image.height <= line.y + line.height + 0.01,
                "{align} {lh}: {image:?} {line:?}"
            );
        }
    }
}

#[test]
fn a_tall_image_in_a_table_cell_does_not_cover_the_next_row() {
    let body = r#"<table><tr><td>あ<img src="a.png"/>い</td></tr><tr><td>う</td></tr></table>"#;
    let pages = lay_out_images("p { margin: 0 }", body, sixteen());
    let image = images(&pages[0])[0];
    let next = pages[0]
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) if g.source_char() == 'う' => Some(g.cell()),
            _ => None,
        })
        .expect("2 行目の字");
    assert!(
        next.y >= image.y + image.height - 0.01,
        "{next:?} {image:?}"
    );
}

#[test]
fn a_raised_tall_image_stays_inside_its_line_box() {
    for vertical in [false, true] {
        for element in ["sup", "sub"] {
            let body = format!(r#"<p>あ<{element}><img src="a.png"/></{element}>い</p>"#);
            let mut settings = sixteen();
            if vertical {
                settings.writing_mode = Some(WritingMode::Vertical);
            }
            let pages = lay_out_images("p { margin: 0 }", &body, settings);
            let image = images(&pages[0])[0];
            let line = pages[0].lines()[0].rect();
            let inside = match vertical {
                true => {
                    image.x >= line.x - 0.01 && image.x + image.width <= line.x + line.width + 0.01
                }
                false => {
                    image.y >= line.y - 0.01
                        && image.y + image.height <= line.y + line.height + 0.01
                }
            };
            assert!(inside, "{element} vertical={vertical}: {image:?} {line:?}");
        }
    }
}

fn vertical_images() -> LayoutSettings {
    LayoutSettings {
        writing_mode: Some(WritingMode::Vertical),
        ..sixteen()
    }
}

/// 版面に収まらない行・字・画像があれば、その名前を返す。
fn outside_content(pages: &[Page]) -> Option<String> {
    for (n, page) in pages.iter().enumerate() {
        let content = page.content_rect();
        let out = |r: crate::display::Rect| {
            r.y + r.height > content.y + content.height + 0.5 || r.x < content.x - 0.5
        };
        if let Some(line) = page.lines().iter().find(|l| out(l.rect())) {
            return Some(format!("page {n}: line {:?} in {content:?}", line.rect()));
        }
        if let Some(image) = images(page).into_iter().find(|r| out(*r)) {
            return Some(format!("page {n}: image {image:?} in {content:?}"));
        }
    }
    None
}

#[test]
fn columns_holding_tall_images_stay_inside_the_page() {
    // 行内の画像、ルビ、行の高さの指定を混ぜた並びを、固定の種で作る。
    let mut seed = 0x9e37_79b9_u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let low = LayoutSettings {
        page_width: 500.0,
        page_height: 300.0,
        margin: Some(0.0),
        line_pitch: None,
        ..sixteen()
    };
    for case in 0..120 {
        let height = ["", "p { line-height: 1.5 }", "p { line-height: 20px }"][next(3) as usize];
        let css = format!("body {{ column-count: 2 }} p {{ margin: 0 }} {height}");
        let mut body = String::new();
        for _ in 0..1 + next(3) {
            body.push_str("<p>");
            for _ in 0..1 + next(14) {
                match next(8) {
                    0 => body.push_str(&format!(
                        r#"<img src="a.png" style="width:{0}px;height:{0}px"/>"#,
                        30 + next(150)
                    )),
                    1 => body.push_str("<ruby>漢<rt>かん</rt></ruby>"),
                    _ => body.push_str("あいうえお<br/>"),
                }
            }
            body.push_str("</p>");
        }
        let pages = lay_out_images(&css, &body, low.clone());
        if let Some(found) = outside_content(&pages) {
            panic!("case {case}: {css} {body}: {found}");
        }
    }
}

#[test]
fn a_paragraph_with_a_tall_image_counts_its_height_for_widows() {
    let low = LayoutSettings {
        page_height: 120.0,
        margin: Some(0.0),
        ..sixteen()
    };
    let css = "p { margin: 0; text-indent: 0 } img { width: 60px; height: 60px }";
    let body = r#"<p>あ<br/>い</p><p>う<br/>え<img src="a.png"/><br/>お</p>"#;
    let pages = lay_out_images(css, body, low);
    assert_eq!(lines_per_page(&pages), [2, 3]);
}

#[test]
fn a_cell_of_many_lines_looks_for_images_once() {
    let body = format!("<table><tr><td>{}</td></tr></table>", "あ<br/>".repeat(60));
    crate::layout::CELL_IMAGE_LOOKS.with(|w| w.set(0));
    lay_out_images("td { padding: 0 }", &body, vertical_images());
    let looks = crate::layout::CELL_IMAGE_LOOKS.with(|w| w.get());
    assert!(looks <= 200, "{looks}");
}

#[test]
fn vertical_boxes_and_items_measure_a_wide_image_by_its_width() {
    // 幅 30px・高さ 100px の画像がある列は、30px 余りの厚み。箱や項目の背景を画像の高さで広げない。
    let img = r#"<img src="a.png" style="width:30px;height:100px"/>"#;
    let cases = [
        format!(r#"<div class="box" style="position:absolute;top:0;right:0">あ{img}<br/>い</div>"#),
        format!(r#"<div style="display:flex"><div class="box">あ{img}<br/>い</div></div>"#),
        format!(r#"<div style="display:grid"><div class="box">あ{img}<br/>い</div></div>"#),
    ];
    for body in cases {
        let css = "div { margin: 0; padding: 0 } .box { background: #abcdef }";
        let pages = lay_out_images(css, &body, vertical_images());
        let width = pages[0]
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Rect(r) if r.color == crate::Color::rgb(0xab, 0xcd, 0xef) => {
                    Some(r.rect.width)
                }
                _ => None,
            })
            .fold(0.0, f32::max);
        assert!(width > 0.0 && width <= 70.0, "{body}: {width}");
    }
}

#[test]
fn an_image_in_a_box_set_in_the_other_direction_keeps_its_own_block() {
    let body = r#"<div style="writing-mode:vertical-rl">あいう<br/>か<img src="a.png" style="width:60px;height:60px"/>き<br/>くけこ</div>"#;
    let pages = lay_out_images("", body, sixteen());
    let image = images(&pages[0])[0];
    for item in pages[0].items() {
        if let DisplayItem::Glyph(g) = item {
            let cell = g.cell();
            let clear = cell.x + cell.width <= image.x + 0.05
                || cell.x >= image.x + image.width - 0.05
                || cell.y + cell.height <= image.y + 0.05
                || cell.y >= image.y + image.height - 0.05;
            assert!(clear, "{cell:?} {image:?}");
        }
    }
}

#[test]
fn a_blank_before_a_break_after_an_image_is_still_an_image_line() {
    let css = "p { margin: 0 }";
    let body = "<p>あ<br/><img src=\"a.png\"/>\n<br/>い</p>";
    let got = heights(&lay_out_images(css, body, sixteen())[0]);
    assert!(got.len() == 3 && near(got[1], 48.0), "{got:?}");
}

#[test]
fn a_page_of_an_image_after_hidden_text_starts_at_the_image() {
    // 隠した字は本文の位置に数える。画像だけのページは、前のページの終わりでなく画像の位置。
    let body =
        r#"<p>あ<span style="display:none">かきくけこ</span><br/><img src="a.png"/><br/>え</p>"#;
    let low = LayoutSettings {
        page_height: 48.0,
        margin: Some(0.0),
        ..sixteen()
    };
    let pages = lay_out_images("p { margin: 0 }", body, low);
    let starts: Vec<usize> = pages.iter().map(|p| p.char_start.get()).collect();
    assert!(starts.len() == 3 && starts[1] >= 6, "{starts:?}");
}

#[test]
fn pages_of_an_image_in_the_line_or_in_a_block_of_its_own_join_to_the_same_text() {
    let body = r#"<p>あいうえお<br/>か<img src="a.png"/>き<br/>くけこ</p>"#;
    let low = LayoutSettings {
        page_height: 60.0,
        margin: Some(0.0),
        ..sixteen()
    };
    let text = |css: &str| {
        let pages = lay_out_images(css, body, low.clone());
        let mut last = 0;
        for page in &pages {
            let (start, end) = (page.char_start.get(), page.char_end.get());
            assert!(start <= end);
            assert!(start >= last, "{start} after {last}");
            last = end;
        }
        last
    };
    assert_eq!(
        text("p { margin: 0 }"),
        text("p { margin: 0 } img { display: block }")
    );
}

#[test]
fn an_image_that_fits_below_a_float_moves_past_it() {
    let css = "p { margin: 0; text-indent: 0 } .f { float: left; width: 80px; height: 40px }";
    let body =
        r#"<div class="f">う</div><p><img src="w.png" style="width:240px;height:24px"/></p>"#;
    let narrow = LayoutSettings {
        page_width: 300.0,
        margin: Some(0.0),
        ..sixteen()
    };
    let pages = lay_out_images(css, body, narrow);
    let image = images(&pages[0])[0];
    assert!(near(image.width, 240.0) && image.y >= 23.9, "{image:?}");
}

#[test]
fn vertical_top_and_bottom_images_sit_at_the_edges_of_the_column() {
    let css =
        "p { margin: 0; text-indent: 0; line-height: 40px } img { width: 20px; height: 20px }";
    for (align, right) in [("top", true), ("bottom", false)] {
        let body = format!(r#"<p>あ<img src="a.png" style="vertical-align:{align}"/></p>"#);
        let mut vertical = vertical_images();
        vertical.line_pitch = None;
        let pages = lay_out_images(css, &body, vertical);
        let image = images(&pages[0])[0];
        let column = pages[0].lines()[0].rect();
        let want = match right {
            true => column.x + column.width - image.width,
            false => column.x,
        };
        assert!(near(image.x, want), "{align}: {image:?} {column:?}");
    }
}

#[test]
fn a_caret_beside_a_tall_image_stays_inside_the_line_box() {
    let css = "p { margin: 0; text-indent: 0 }";
    let pages = lay_out_images(css, r#"<p>あ<img src="a.png"/>い</p>"#, sixteen());
    let page = &pages[0];
    let line = &page.lines()[0];
    let range = line.range().range();
    for at in [range.start(), range.end()] {
        let caret = page
            .caret_rect(crate::BookPosition::new(0, at))
            .expect("a caret");
        let r = line.rect();
        assert!(
            caret.y >= r.y - 0.5 && caret.y + caret.height <= r.y + r.height + 0.5,
            "{caret:?} {r:?}"
        );
    }
}

#[test]
fn an_image_in_a_right_to_left_line_does_not_cover_the_letters() {
    let css = "p { margin: 0; text-indent: 0 } body { direction: rtl }";
    let pages = lay_out_images(css, r#"<p>אבג<img src="a.png"/>דהו</p>"#, sixteen());
    let page = &pages[0];
    assert_eq!(page.lines().len(), 1);
    let image = images(page)[0];
    for item in page.items() {
        if let DisplayItem::Glyph(g) = item {
            let cell = g.cell();
            assert!(
                cell.x + cell.width <= image.x + 0.5 || cell.x >= image.x + image.width - 0.5,
                "{cell:?} {image:?}"
            );
        }
    }
}

#[test]
fn a_word_after_an_image_line_in_vertical_text_stays_whole() {
    let css = "p { margin: 0 }";
    let body = r#"<p><img src="a.png"/><br/>あ12345い</p>"#;
    let pages = lay_out_images(css, body, vertical_images());
    let xs: Vec<f32> = pages[0]
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if g.source_char().is_ascii_digit() => Some(g.x),
            _ => None,
        })
        .collect();
    assert_eq!(xs.len(), 5);
    assert!(xs.iter().all(|x| near(*x, xs[0])), "{xs:?}");
}

#[test]
fn the_reading_tree_keeps_a_tall_image_between_its_letters() {
    let mut book = crate::book::BookParts {
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: r#"<html><body><p>まえ<img src="a.png" alt="写真"/>あと</p></body></html>"#
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    book.images
        .insert("OEBPS/a.png".to_string(), png(40, 40).into());
    let tree = crate::Engine::new()
        .session(book.into_book())
        .unwrap()
        .accessibility_tree(0, &sixteen(), &Default::default())
        .unwrap();
    // 字はまとめて持つので、節の並びで画像が字の間にあることを見る。
    let text = format!("{tree:?}");
    let image = text.find("role: Image").expect("an image node");
    let first = text.find("role: Text").expect("a text node");
    let last = text.rfind("role: Text").unwrap();
    assert!(first < image && image < last, "{text}");
    assert!(text.contains("写真"), "{text}");
}

/// 縦組みで、画像だけの列は行の送りの倍数の幅を取り、画像の段と同じ側に画像を置く。
#[test]
fn a_vertical_column_of_only_images_is_a_multiple_of_the_pitch() {
    let css = "p { margin: 0 }";
    let img = |w: u32| format!(r#"<img src="a.png" style="width:{w}px;height:30px"/>"#);
    let x = |pages: &[Page], c: char| {
        pages[0]
            .items()
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.source_char() == c => Some(g.x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {c}"))
    };
    let plain = lay_out_images(css, "<p>あ<br/>い<br/>う</p>", vertical_images());
    let pitch = x(&plain, 'あ') - x(&plain, 'い');
    for images in [img(36), format!("{}{}", img(36), img(30))] {
        for head in ["あ", "<ruby>あ<rt>ア</rt></ruby>"] {
            let body = format!("<p>{head}<br/>{images}<br/>い</p>");
            let pages = lay_out_images(css, &body, vertical_images());
            let step = x(&pages, 'あ') - x(&pages, 'い');
            let lines = step / pitch;
            assert!(
                (lines - lines.round()).abs() < 0.01 && lines.round() == 3.0,
                "{body}: {step} {pitch}"
            );
        }
    }
    // 画像の段にした組み方と、次の字の列と画像の位置が同じ。
    let inline = lay_out_images(
        css,
        &format!("<p>あ<br/>{}<br/>い</p>", img(36)),
        vertical_images(),
    );
    let block = lay_out_images(
        css,
        &format!("<p>あ</p><p>{}</p><p>い</p>", img(36)),
        vertical_images(),
    );
    assert!(
        (x(&inline, 'い') - x(&block, 'い')).abs() < 0.01,
        "{} {}",
        x(&inline, 'い'),
        x(&block, 'い')
    );
    let (a, b) = (images(&inline[0])[0], images(&block[0])[0]);
    assert!((a.x - b.x).abs() < 0.01, "{a:?} {b:?}");
}

/// 行にまたがるセルの背の高い画像は、またいだ行の下の行に重ならない（横組み）。縦組みは、
/// またいだ行の列の中で画像の列が列の送りの倍数になる。
#[test]
fn a_tall_image_in_a_cell_spanning_rows_keeps_the_table_together() {
    let body = r#"<table><tr><td rowspan="2"><img src="a.png"/></td><td>い</td></tr><tr><td>う</td></tr><tr><td>え</td><td>お</td></tr></table>"#;
    for vertical in [false, true] {
        let settings = if vertical {
            vertical_images()
        } else {
            sixteen()
        };
        let pages = lay_out_images("td { padding: 0 } p { margin: 0 }", body, settings);
        let image = images(&pages[0])[0];
        let cell = |c: char| {
            pages[0]
                .items()
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) if g.source_char() == c => Some(g.cell()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {c}"))
        };
        let e = cell('え');
        if vertical {
            assert!(e.x + e.width <= image.x + 0.05, "{image:?} {e:?}");
        } else {
            assert!(e.y >= image.y + image.height - 0.05, "{image:?} {e:?}");
        }
    }
}

/// ページの幅に抑えた画像だけの列も、本文の右の端より外へ出ない。
#[test]
fn a_full_width_column_of_only_images_stays_inside_the_right_edge() {
    let settings = || LayoutSettings {
        page_width: 500.0,
        margin: Some(30.0),
        ..vertical_images()
    };
    let body = r#"<p>あ<br/><img src="a.png" style="width:440px;height:30px"/><br/>い</p>"#;
    for css in [
        "p { margin: 0 }",
        "body { column-count: 2 } p { margin: 0 }",
    ] {
        let inline = lay_out_images(css, body, settings());
        let block = lay_out_images(
            &format!("{css} img {{ display: block }}"),
            r#"<p><img src="a.png" style="width:440px;height:30px"/></p>"#,
            settings(),
        );
        let edge = images(&block[0])[0];
        for page in &inline {
            for image in images(page) {
                assert!(
                    image.x + image.width <= edge.x + edge.width + 0.05,
                    "{css}: {image:?} {edge:?}"
                );
            }
        }
    }
}

/// 行の送りに収まる画像は、画像だけの行でも、字のある行と同じく `vertical-align` のずれを当てて置く。
#[test]
fn a_small_shifted_image_alone_on_a_line_keeps_its_shift() {
    for vertical in [false, true] {
        for align in ["3px", "-2px", "middle", "text-bottom"] {
            let img = format!(
                r#"<img src="a.png" style="width:10px;height:10px;vertical-align:{align}"/>"#
            );
            let place = |body: String| {
                let settings = if vertical {
                    vertical_images()
                } else {
                    sixteen()
                };
                let pages = lay_out_images("p { margin: 0 }", &body, settings);
                let image = images(&pages[0])[0];
                match vertical {
                    true => image.x,
                    false => image.y,
                }
            };
            let alone = place(format!("<p>あ<br/>{img}<br/>い</p>"));
            let beside = place(format!("<p>あ<br/>{img}う<br/>い</p>"));
            assert!(
                (alone - beside).abs() < 0.01,
                "{vertical} {align}: {alone} {beside}"
            );
        }
    }
}

/// 一覧の印の直後の、行より長い画像は、行の頭と同じく縮めて印の行に置く。
#[test]
fn a_long_image_right_after_a_list_marker_stays_on_the_marker_line() {
    for vertical in [false, true] {
        let (settings, size) = if vertical {
            (vertical_images(), "width:400px;height:2000px")
        } else {
            (sixteen(), "width:2000px;height:400px")
        };
        let body = format!(r#"<ul><li><img src="a.png" style="{size}"/>字</li></ul>"#);
        let pages = lay_out_images("ul { margin: 0 }", &body, settings);
        let image = images(&pages[0])[0];
        let marker = pages[0]
            .items()
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.source_char() != '字' => Some(g.cell()),
                _ => None,
            })
            .expect("list marker");
        // 行を重ねる向きの範囲が重なる。
        let shares = if vertical {
            image.x < marker.x + marker.width && marker.x < image.x + image.width
        } else {
            image.y < marker.y + marker.height && marker.y < image.y + image.height
        };
        assert!(shares, "{vertical}: {marker:?} {image:?}");
    }
}

/// 縦組みで上げ下げした分も含めると列に入らない画像は、行に入れない。
#[test]
fn a_shifted_image_wider_than_a_vertical_column_stays_inside_the_page() {
    let settings = LayoutSettings {
        page_width: 500.0,
        margin: Some(30.0),
        ..vertical_images()
    };
    let body =
        r#"<p>あ<img src="a.png" style="width:440px;height:30px;vertical-align:1em"/>い</p>"#;
    let pages = lay_out_images("p { margin: 0 }", body, settings);
    let image = images(&pages[0])
        .first()
        .copied()
        .or_else(|| pages.get(1).map(|p| images(p)[0]))
        .expect("an image");
    assert!(
        image.x >= 29.5 && image.x + image.width <= 470.5,
        "{image:?}"
    );
}
