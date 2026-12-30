//! 両端揃えの行は、空きの量に上限を付けず端まで広げることのテスト。

use crate::book::{ChapterPart, Inner};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

const RIGHT: f32 = 180.0;

/// 字 20 px、本文の幅 `RIGHT - 20` px。
fn page(body: &str, css: &str, vertical: bool) -> crate::Page {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html lang=\"en\"><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: format!("p {{ text-align: justify; margin: 0; text-indent: 0 }} {css}"),
        ..Default::default()
    }
    .into_test_book();
    let settings = LayoutSettings {
        page_width: RIGHT + 20.0,
        page_height: RIGHT + 20.0,
        margin: Some(20.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    // 幅がシステムの字体で変わらないように、同梱の字体だけで組む。
    Engine::builder()
        .system_fonts(false)
        .build()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages[0]
        .clone()
}

fn items(body: &str, css: &str, vertical: bool) -> Vec<DisplayItem> {
    page(body, css, vertical).items.into_vec()
}

fn glyphs(items: &[DisplayItem]) -> Vec<GlyphPlacement> {
    items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if g.ch != ' ' && !g.annotation() => Some(g.clone()),
            _ => None,
        })
        .collect()
}

/// 行ごとの（行の字、流れの向きの始まりと終わり）。
fn lines(items: &[DisplayItem], vertical: bool) -> Vec<(String, f32, f32)> {
    let mut rows: Vec<(f32, Vec<GlyphPlacement>)> = Vec::new();
    for g in glyphs(items) {
        let cross = if vertical { g.x + g.cell_w / 2.0 } else { g.y };
        match rows.iter_mut().find(|r| (r.0 - cross).abs() < 6.0) {
            Some(r) => r.1.push(g),
            None => rows.push((cross, vec![g])),
        }
    }
    rows.into_iter()
        .map(|(_, gs)| {
            let start = gs
                .iter()
                .map(|g| if vertical { g.y } else { g.x })
                .fold(f32::MAX, f32::min);
            let end = gs
                .iter()
                .map(|g| {
                    if vertical {
                        g.y + g.cell_h
                    } else {
                        g.x + g.cell_w
                    }
                })
                .fold(f32::MIN, f32::max);
            (gs.iter().map(|g| g.ch).collect(), start, end)
        })
        .collect()
}

fn assert_flush_but_last(body: &str, css: &str, vertical: bool) -> Vec<(String, f32, f32)> {
    let got = lines(&items(body, css, vertical), vertical);
    assert!(got.len() > 1, "{got:?}");
    for line in &got[..got.len() - 1] {
        // 語が 1 つだけの行には空ける所が無い。
        if line.0.chars().all(|c| c.is_ascii_lowercase()) && line.0.len() > 3 {
            continue;
        }
        assert!((line.2 - RIGHT).abs() < 0.5, "{vertical} {line:?} {got:?}");
    }
    got
}

#[test]
fn a_line_with_few_words_reaches_the_end() {
    // 次の語が長く、1 行目は短い 2 語だけ。
    let body = "<p>a an understanding and so on</p>";
    for vertical in [false, true] {
        let got = assert_flush_but_last(body, "p { hyphens: none }", vertical);
        assert_eq!(got[0].0, "aan", "{got:?}");
    }
}

#[test]
fn a_single_word_line_is_not_stretched() {
    let body = "<p>an understanding</p>";
    let got = lines(&items(body, "p { hyphens: none }", false), false);
    assert_eq!(got[0].0, "an", "{got:?}");
    assert!(got[0].2 < 60.0, "{got:?}");
}

#[test]
fn one_cjk_glyph_line_is_not_stretched() {
    let body = "<p>あ understanding</p>";
    let got = lines(&items(body, "p { hyphens: none }", false), false);
    assert_eq!(got[0].0, "あ", "{got:?}");
    assert!(got[0].2 < 45.0, "{got:?}");
}

#[test]
fn cjk_and_latin_mixed_lines_reach_the_end() {
    let body = "<p>これは understanding という語と Kumihan の混じる段落です。</p>";
    for vertical in [false, true] {
        assert_flush_but_last(body, "p { hyphens: none }", vertical);
    }
}

#[test]
fn leaders_and_dashes_stay_joined_on_a_widened_line() {
    let body = "<p>あ……い——うえ understanding</p>";
    for vertical in [false, true] {
        let all = items(body, "", vertical);
        let gs = glyphs(&all);
        for pair in gs.windows(2) {
            if (pair[0].ch == '…' && pair[1].ch == '…') || (pair[0].ch == '—' && pair[1].ch == '—')
            {
                let (end, start) = if vertical {
                    (pair[0].y + pair[0].cell_h, pair[1].y)
                } else {
                    (pair[0].x + pair[0].cell_w, pair[1].x)
                };
                assert!((start - end).abs() < 0.5, "{vertical} {pair:?}");
            }
        }
        assert_flush_but_last(body, "", vertical);
    }
}

#[test]
fn ruby_and_upright_digits_keep_their_shape_on_a_widened_line() {
    let body = "<p>あ<ruby>漢字<rt>かんじ</rt></ruby><span class=\"tcy\">12</span>\
                い understanding</p>";
    for vertical in [false, true] {
        let css = "p { hyphens: none } .tcy { text-combine-upright: all }";
        let got = assert_flush_but_last(body, css, vertical);
        assert!(got[0].0.contains('漢'), "{got:?}");
    }
}

#[test]
fn the_line_before_a_forced_break_stays_ragged() {
    let body = "<p>a an<br/>understanding and</p>";
    let got = lines(&items(body, "p { hyphens: none }", false), false);
    assert!(got[0].2 < RIGHT - 20.0, "{got:?}");
}

#[test]
fn inter_character_and_table_cells_reach_the_end() {
    let body = "<p style=\"text-justify: inter-character\">a an understanding</p>";
    assert_flush_but_last(body, "p { hyphens: none }", false);
    let body = "<table><tr><td style=\"padding: 0\"><p>a an understanding b</p></td></tr></table>";
    let got = lines(
        &items(
            body,
            "table { width: 100%; border-spacing: 0 } td, td p { hyphens: none }",
            false,
        ),
        false,
    );
    // セルの中の段落は、欄の内側の余白（字の大きさの 0.22 倍）の内側で端に届く。
    let first = &got[0];
    assert!(first.2 > RIGHT - 20.0 * 0.22 - 0.5, "{got:?}");
}

#[test]
fn link_rects_follow_the_widened_glyphs() {
    let body = "<p><a href=\"#x\">a an</a> understanding</p><p id=\"x\">x</p>";
    for vertical in [false, true] {
        let page = page(body, "p { hyphens: none }", vertical);
        let first = &lines(&page.items, vertical)[0];
        let link_end = page
            .links()
            .iter()
            .map(|l| {
                let r = l.rect();
                if vertical {
                    r.y + r.height
                } else {
                    r.x + r.width
                }
            })
            .fold(f32::MIN, f32::max);
        assert!(
            (link_end - first.2).abs() < 0.5,
            "{vertical} {link_end} {first:?}"
        );
    }
}

#[test]
fn the_last_line_is_justified_only_when_asked() {
    // 短い 2 行。前は強制改行の前の行、後は段落の最後の行。
    let body = "<p>aa bb<br/>ああ</p>";
    for vertical in [false, true] {
        for css in [
            "p { text-align-last: justify }",
            "p { text-align: justify-all }",
            "p { text-align: center; text-align-last: justify }",
        ] {
            let got = lines(&items(body, css, vertical), vertical);
            assert_eq!(got.len(), 2, "{got:?}");
            for line in &got {
                assert!((line.2 - RIGHT).abs() < 0.5, "{vertical} {css} {got:?}");
            }
        }
        let got = lines(&items(body, "", vertical), vertical);
        for line in &got {
            assert!(line.2 < RIGHT - 20.0, "{vertical} {got:?}");
        }
    }
}

#[test]
fn the_line_before_a_displayed_formula_stays_ragged() {
    let body = "<p>a an<math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"block\">\
                <mi>x</mi></math>bb cc</p>";
    for vertical in [false, true] {
        let got = lines(&items(body, "p { hyphens: none }", vertical), vertical);
        assert!(got[0].2 < RIGHT - 20.0, "{vertical} {got:?}");
    }
}
