//! 要素の `line-height` が行の高さと字の置き場所に効く。

use crate::display::{DisplayItem, Page};
use crate::{LayoutSettings, LinePitchMode, WritingMode};

fn lay_out(css: &str, body: &str, settings: LayoutSettings) -> Vec<Page> {
    let book = crate::book::BookParts {
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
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
