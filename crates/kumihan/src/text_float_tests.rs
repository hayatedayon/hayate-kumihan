//! 文字のブロックの float（番号のラベルと本文を横に並べる）のテスト。
//!
//! 画面は 600×800、余白 50、字の大きさ 40 で、行の送りは 72、行の長さは 500（縦組みは 700）。

use crate::book::Book;
use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement, Page};
use crate::layout::TEST_TEXT_FLOAT_OFF;
use crate::location::{ChapterRange, CharOffset, TextRange};
use crate::search::{search_book, SearchOptions};
use crate::{Engine, LayoutSettings};

fn book(body: &str, css: &str, vertical: bool) -> Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: css.to_string(),
        ..Default::default()
    }
    .into_book()
}

fn settings() -> LayoutSettings {
    LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(50.0),
        font_size: 40.0,
        ..LayoutSettings::default()
    }
}

fn lay(body: &str, css: &str, vertical: bool) -> Vec<Page> {
    Engine::new()
        .session(book(body, css, vertical))
        .unwrap()
        .layout(&settings())
        .unwrap()
        .pages
}

/// 文字のブロックの float を並べないで（今までの普通のブロックとして）組む。
fn lay_plain(body: &str, css: &str, vertical: bool) -> Vec<Page> {
    TEST_TEXT_FLOAT_OFF.with(|c| c.set(true));
    let pages = lay(body, css, vertical);
    TEST_TEXT_FLOAT_OFF.with(|c| c.set(false));
    pages
}

fn glyphs(page: &Page) -> Vec<&GlyphPlacement> {
    page.items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if !g.annotation() => Some(g),
            _ => None,
        })
        .collect()
}

fn all_glyphs(pages: &[Page]) -> Vec<&GlyphPlacement> {
    pages.iter().flat_map(glyphs).collect()
}

fn plain_text(body: &str, css: &str) -> Vec<char> {
    crate::book::chapter_plain_text(&book(body, css, false).chapters[0])
        .chars()
        .collect()
}

/// 本文の中の `needle` の最初の字の、章の本文での位置。
fn offset_of(body: &str, needle: &str) -> u32 {
    let text: String = plain_text(body, "").into_iter().collect();
    let byte = text.find(needle).expect("needle is in the text");
    text[..byte].chars().count() as u32
}

fn glyph_at(pages: &[Page], offset: u32) -> &GlyphPlacement {
    all_glyphs(pages)
        .into_iter()
        .find(|g| g.char_offset == offset)
        .expect("glyph at offset")
}

fn kana(n: usize) -> String {
    "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろ"
        .chars()
        .cycle()
        .take(n)
        .collect()
}

const LABEL_CSS: &str =
    ".label { float: left; margin-right: 5%; } .body { overflow: hidden; margin: 0; } p { margin: 0; }";
const V_LABEL_CSS: &str =
    ".label { float: left; margin-bottom: 5%; } .body { overflow: hidden; margin: 0; } p { margin: 0; }";

/// 報告された形: 祖先の `<div>` に float が付いたラベルと、`overflow: hidden` の本文。
/// `label` はラベルの `<div>` の中身（`<p>` を含む）。
fn report(label: &str, body: &str) -> String {
    format!("<div><div class=\"label\">{label}</div><p class=\"body\">{body}</p></div>")
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.6
}

#[test]
fn horizontal_label_and_body_share_a_row_and_every_body_line_clears_the_label() {
    let html = report("<p>一二</p>", &kana(120));
    let pages = lay(&html, LABEL_CSS, false);
    let label = glyph_at(&pages, offset_of(&html, "一"));
    let body_start = offset_of(&html, "あ");
    let first = glyph_at(&pages, body_start);
    assert!(close(label.x, 50.0), "label at the left edge: {}", label.x);
    assert!(close(label.y, first.y), "same row: {} {}", label.y, first.y);
    // ラベルの幅 80 + 余白（行の長さの 5% = 25）= 105。
    let body: Vec<_> = all_glyphs(&pages)
        .into_iter()
        .filter(|g| g.char_offset >= body_start)
        .collect();
    assert!(body.iter().all(|g| g.x >= 50.0 + 105.0 - 0.6));
    let later: Vec<_> = body.iter().filter(|g| g.y > first.y + 1.0).collect();
    assert!(!later.is_empty(), "the body wraps");
    let min_x = later.iter().map(|g| g.x).fold(f32::MAX, f32::min);
    assert!(
        close(min_x, 155.0),
        "later lines start beside the label: {min_x}"
    );
    // 打ち消さない例（並べない組み方）とは違う。
    let plain = lay_plain(&html, LABEL_CSS, false);
    let plain_first = glyph_at(&plain, body_start);
    assert!(
        plain_first.y > label.y + 1.0,
        "without the float the body is on its own line"
    );
}

#[test]
fn vertical_label_sits_at_the_column_head_and_the_body_starts_below_it() {
    let html = report("<p>一二</p>", &kana(160));
    let pages = lay(&html, V_LABEL_CSS, true);
    let label = glyph_at(&pages, offset_of(&html, "一"));
    let body_start = offset_of(&html, "あ");
    let first = glyph_at(&pages, body_start);
    assert!(
        close(label.y, 50.0),
        "label at the column head: {}",
        label.y
    );
    assert!(
        close(label.x, first.x),
        "same column: {} {}",
        label.x,
        first.x
    );
    // ラベルの長さ 80 + 余白（行の長さの 5% = 35）= 115。
    let body: Vec<_> = all_glyphs(&pages)
        .into_iter()
        .filter(|g| g.char_offset >= body_start)
        .collect();
    assert!(body.iter().all(|g| g.y >= 50.0 + 115.0 - 0.6));
    let later: Vec<_> = body.iter().filter(|g| g.x < first.x - 1.0).collect();
    assert!(!later.is_empty(), "the body wraps to another column");
    let min_y = later.iter().map(|g| g.y).fold(f32::MAX, f32::min);
    assert!(
        close(min_y, 165.0),
        "later columns start below the label: {min_y}"
    );
}

#[test]
fn the_body_stays_narrow_across_a_page_break() {
    let html = report("<p>一二</p>", &kana(400));
    let pages = lay(&html, LABEL_CSS, false);
    assert!(
        pages.len() >= 3,
        "the body needs several pages: {}",
        pages.len()
    );
    for (n, page) in pages.iter().enumerate() {
        let body: Vec<_> = glyphs(page)
            .into_iter()
            .filter(|g| g.char_offset >= offset_of(&html, "あ"))
            .collect();
        assert!(!body.is_empty(), "page {n} has body text");
        assert!(
            body.iter()
                .all(|g| g.x >= 155.0 - 0.6 && g.x + g.cell_w <= 550.5),
            "page {n} stays inside the narrowed box"
        );
    }
    let label_pages = pages
        .iter()
        .filter(|p| glyphs(p).iter().any(|g| g.ch == '一'))
        .count();
    assert_eq!(label_pages, 1);
}

#[test]
fn the_body_may_be_the_wrapper_that_has_the_overflow() {
    let html = "<div><div class=\"label\"><p>一二</p></div><div class=\"wrap\"><p>あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろ</p><p>さしすせそ</p></div></div>";
    let css =
        ".label { float: left; margin-right: 5%; } .wrap { overflow: hidden; } p { margin: 0; }";
    let pages = lay(html, css, false);
    let label = glyph_at(&pages, offset_of(html, "一"));
    let first = glyph_at(&pages, offset_of(html, "あ"));
    assert!(close(label.y, first.y));
    let second_para = glyph_at(&pages, offset_of(html, "さしすせそ"));
    assert!(
        second_para.x >= 155.0 - 0.6,
        "the second paragraph of the box is narrowed too"
    );
    assert!(lay_plain(html, css, false)[0].items.len() == pages[0].items.len());
}

#[test]
fn a_label_of_several_lines_and_a_taller_label_push_the_following_flow_down() {
    // ラベルが 3 行、本文が 1 行。続きの段落はラベルの下から始まる。
    let html = format!(
        "{}<p class=\"after\">次のだんらく</p>",
        report("<p>一</p><p>二</p><p>三</p>", "あいう")
    );
    let css = LABEL_CSS;
    let pages = lay(&html, css, false);
    let first = glyph_at(&pages, offset_of(&html, "あ"));
    let after = glyph_at(&pages, offset_of(&html, "次"));
    assert!(
        after.y >= first.y + 3.0 * 72.0 - 1.0,
        "the next paragraph starts below the three label rows: {} vs {}",
        after.y,
        first.y
    );
    // ラベルの 2 行目・3 行目も、本文の左に重ならない列にある。
    let two = glyph_at(&pages, offset_of(&html, "二"));
    assert!(two.y > first.y + 60.0 && close(two.x, 50.0));
}

#[test]
fn the_float_width_comes_from_the_css_width_the_content_or_half_the_line() {
    // CSS の幅 150 + 余白 25。
    let css = ".label { float: left; width: 150px; margin-right: 25px; } .body { overflow: hidden; } p { margin: 0; }";
    let html = report("<p>一二</p>", &kana(60));
    let pages = lay(&html, css, false);
    let body: Vec<_> = all_glyphs(&pages)
        .into_iter()
        .filter(|g| g.char_offset >= offset_of(&html, "あ"))
        .collect();
    let later_min = body
        .iter()
        .filter(|g| g.y > body[0].y + 1.0)
        .map(|g| g.x)
        .fold(f32::MAX, f32::min);
    assert!(close(later_min, 50.0 + 175.0), "{later_min}");
    // 余白が 1em（40）、指定なし（0.5em = 20）。
    for (margin, gap) in [("margin-right: 1em;", 40.0), ("", 20.0)] {
        let css = format!(
            ".label {{ float: left; {margin} }} .body {{ overflow: hidden; }} p {{ margin: 0; }}"
        );
        let pages = lay(&html, &css, false);
        let later_min = all_glyphs(&pages)
            .into_iter()
            .filter(|g| g.char_offset >= offset_of(&html, "あ") && g.y > 60.0 + 72.0)
            .map(|g| g.x)
            .fold(f32::MAX, f32::min);
        assert!(close(later_min, 50.0 + 80.0 + gap), "{margin}: {later_min}");
    }
    // 内容の最も長い行が行の長さの半分（250）を超えると、半分で折り返す。
    let wide = report("<p>あいうえおかきくけこ</p>", &kana(60));
    let pages = lay(&wide, LABEL_CSS, false);
    let first_label = glyph_at(&pages, 0);
    let second_row_label = glyph_at(&pages, 6);
    assert!(
        second_row_label.y > first_label.y + 60.0 && close(second_row_label.x, 50.0),
        "wrapped at 250px (six characters of 40px)"
    );
    let body_x = all_glyphs(&pages)
        .into_iter()
        .filter(|g| g.char_offset >= offset_of(&wide, "あ") + 10)
        .map(|g| g.x)
        .fold(f32::MAX, f32::min);
    assert!(body_x >= 50.0 + 250.0 + 25.0 - 0.6, "{body_x}");
}

#[test]
fn a_label_with_ruby_keeps_the_row_and_the_character_offsets() {
    let html = report("<p><ruby>一<rt>に</rt></ruby>二</p>", &kana(60));
    let pages = lay(&html, LABEL_CSS, false);
    let label = glyph_at(&pages, offset_of(&html, "一"));
    let first = glyph_at(&pages, offset_of(&html, "あ"));
    assert!(close(label.y, first.y) || (label.y - first.y).abs() < 40.0);
    assert!(first.x >= 155.0 - 0.6 || first.x >= 50.0 + 80.0);
    let text = plain_text(&html, "");
    for g in all_glyphs(&pages) {
        assert_eq!(text[g.char_offset as usize], g.ch);
    }
}

#[test]
fn the_label_and_the_first_body_line_move_to_the_next_page_together() {
    // 8 行の詰め物のあとの残りは 1 行ぶん（700 − 576 = 124）。2 行のラベルは入らない。
    let filler: String = (0..8).map(|_| "<p>あいう</p>").collect();
    let tall = format!("{filler}{}", report("<p>一</p><p>二</p>", "ゑあい"));
    let pages = lay(&tall, LABEL_CSS, false);
    let label_page = pages
        .iter()
        .position(|p| glyphs(p).iter().any(|g| g.ch == '一'))
        .unwrap();
    let body_page = pages
        .iter()
        .position(|p| {
            glyphs(p)
                .iter()
                .any(|g| g.char_offset == offset_of(&tall, "ゑ"))
        })
        .unwrap();
    assert_eq!(label_page, 1, "the label goes to the second page");
    assert_eq!(body_page, 1, "and so does the first body line");
    assert_eq!(glyphs(&pages[0]).iter().filter(|g| g.ch == 'あ').count(), 8);
    // 1 行のラベルなら、同じ所に収まる。
    let short = format!("{filler}{}", report("<p>一</p>", "ゑあい"));
    let pages = lay(&short, LABEL_CSS, false);
    assert!(glyphs(&pages[0]).iter().any(|g| g.ch == '一'));
    assert!(glyphs(&pages[0]).iter().any(|g| g.ch == 'ゑ'));
}

#[test]
fn a_label_taller_than_a_page_is_an_ordinary_block() {
    let rows: String = (0..11).map(|_| "<p>一</p>").collect();
    let html = report(&rows, "あいう");
    assert_eq!(
        format!("{:?}", lay(&html, LABEL_CSS, false)),
        format!("{:?}", lay_plain(&html, LABEL_CSS, false))
    );
}

fn same_as_plain(name: &str, html: &str, css: &str, vertical: bool) {
    assert_eq!(
        format!("{:?}", lay(html, css, vertical)),
        format!("{:?}", lay_plain(html, css, vertical)),
        "{name} is laid out as an ordinary block"
    );
}

#[test]
fn shapes_that_cannot_sit_beside_stay_ordinary_blocks() {
    let body = kana(60);
    let float_css = ".label { float: left; margin-right: 5%; } p { margin: 0; }";
    // 後ろが overflow: visible の段落。
    same_as_plain(
        "visible paragraph",
        &report("<p>一二</p>", &body).replace(" class=\"body\"", ""),
        float_css,
        false,
    );
    // 兄弟が無い（float のあとに、親の外の箱が続く）。
    same_as_plain(
        "no sibling",
        &format!("<div><div class=\"label\"><p>一二</p></div></div><p class=\"body\">{body}</p>"),
        &format!("{float_css} .body {{ overflow: hidden; }}"),
        false,
    );
    // 横に並べるメニュー。
    same_as_plain(
        "menu",
        &format!("<ul><li>あ</li><li>い</li><li>う</li></ul><p class=\"body\">{body}</p>"),
        "li { float: left; } .body { overflow: hidden; } p { margin: 0; }",
        false,
    );
    // 幅 50% の float が 2 つ続く。
    same_as_plain(
        "two halves",
        &format!(
            "<div><div class=\"h\"><p>あ</p></div><div class=\"h\"><p>い</p></div><p class=\"body\">{body}</p></div>"
        ),
        ".h { float: left; width: 50%; } .body { overflow: hidden; } p { margin: 0; }",
        false,
    );
    // 行の長さ − 2em を超える幅。
    same_as_plain(
        "too wide",
        &report("<p>一二</p>", &body),
        ".label { float: left; width: 90%; } .body { overflow: hidden; } p { margin: 0; }",
        false,
    );
    // 字の無い float。
    same_as_plain(
        "no text",
        &format!("<div><div class=\"label\"></div><p class=\"body\">{body}</p></div>"),
        LABEL_CSS,
        false,
    );
    // 段組みの中。
    same_as_plain(
        "columns",
        &format!(
            "<div class=\"cols\"><div class=\"label\"><p>一二</p></div><p class=\"body\">{body}</p></div>"
        ),
        &format!("{LABEL_CSS} .cols {{ column-count: 2; }}"),
        false,
    );
    // flex の中。
    same_as_plain(
        "flex",
        &format!(
            "<div class=\"flex\"><div class=\"label\"><p>一二</p></div><p class=\"body\">{body}</p></div>"
        ),
        &format!("{LABEL_CSS} .flex {{ display: flex; }}"),
        false,
    );
    // 表の中。
    same_as_plain(
        "table",
        &format!(
            "<table><tr><td class=\"label\">一二</td><td class=\"body\">{body}</td></tr></table>"
        ),
        LABEL_CSS,
        false,
    );
    // 行内の要素の float。
    same_as_plain(
        "inline float",
        &format!("<p>あ<span class=\"f\">い</span>{body}</p>"),
        ".f { float: left; } p { margin: 0; }",
        false,
    );
    // float 自身が clear を持つ。
    same_as_plain(
        "clear on the float",
        &report("<p>一二</p>", &body),
        &format!("{LABEL_CSS} .label {{ clear: both; }}"),
        false,
    );
    // 後ろの箱が、位置を指定した箱・ほかの書字方向の箱・位置を指定した祖先の中。
    same_as_plain(
        "absolute beside",
        &report("<p>一二</p>", &body),
        &format!("{LABEL_CSS} .body {{ position: absolute; }}"),
        false,
    );
    same_as_plain(
        "writing mode override",
        &report("<p>一二</p>", &body),
        &format!("{LABEL_CSS} .body {{ writing-mode: vertical-rl; }}"),
        false,
    );
    same_as_plain(
        "positioned ancestor",
        &format!("<div class=\"pos\">{}</div>", report("<p>一二</p>", &body)),
        &format!("{LABEL_CSS} .pos {{ position: relative; }}"),
        false,
    );
    // 縦組みでも、同じ形は並べない。
    same_as_plain(
        "vertical visible paragraph",
        &report("<p>一二</p>", &body).replace(" class=\"body\"", ""),
        ".label { float: left; margin-bottom: 5%; } p { margin: 0; }",
        true,
    );
    // 画像の float と同じ行に並ぶ形。
    same_as_plain(
        "float group with a following float",
        &format!("<div><div class=\"label\"><p>一二</p></div><div class=\"label\"><p>三</p></div><p class=\"body\">{body}</p></div>"),
        LABEL_CSS,
        false,
    );
}

#[test]
fn the_report_shape_is_laid_out_differently_from_an_ordinary_block() {
    let html = report("<p>一二</p>", &kana(60));
    assert_ne!(
        format!("{:?}", lay(&html, LABEL_CSS, false)),
        format!("{:?}", lay_plain(&html, LABEL_CSS, false))
    );
}

#[test]
fn character_offsets_follow_the_document_order_whatever_the_float() {
    for (vertical, css) in [(false, LABEL_CSS), (true, V_LABEL_CSS)] {
        let html = report("<p><ruby>一<rt>に</rt></ruby>二三</p>", &kana(300));
        let text = plain_text(&html, css);
        let pages = lay(&html, css, vertical);
        let plain = lay_plain(&html, css, vertical);
        let key = |pages: &[Page]| {
            let mut v: Vec<(char, u32)> = all_glyphs(pages)
                .into_iter()
                .map(|g| (g.ch, g.char_offset))
                .collect();
            v.sort_by_key(|&(_, o)| o);
            v
        };
        assert_eq!(key(&pages), key(&plain), "vertical={vertical}");
        for g in all_glyphs(&pages) {
            assert_eq!(text[g.char_offset as usize], g.ch);
        }
        // 表示項目も、文書の順に並んでいる。
        let offsets: Vec<u32> = pages
            .iter()
            .flat_map(glyphs)
            .map(|g| g.char_offset)
            .collect();
        assert!(
            offsets.windows(2).all(|w| w[0] <= w[1]),
            "vertical={vertical}"
        );
        // ページの字の範囲は、載っている字を覆う。
        for page in &pages {
            let gs = glyphs(page);
            if let (Some(lo), Some(hi)) = (
                gs.iter().map(|g| g.char_offset).min(),
                gs.iter().map(|g| g.char_offset + g.char_len as u32).max(),
            ) {
                assert_eq!(page.char_start, CharOffset::new(lo as usize));
                assert_eq!(page.char_end, CharOffset::new(hi as usize));
            }
        }
    }
}

#[test]
fn search_hits_and_selection_rectangles_land_on_the_right_glyphs() {
    let html = report(
        "<p>一二</p><p>三</p>",
        &format!("{}ほまれ{}", kana(40), kana(20)),
    );
    let b = book(&html, LABEL_CSS, false);
    let pages = Engine::new()
        .session(b.clone())
        .unwrap()
        .layout(&settings())
        .unwrap()
        .pages;
    // 本文の中の検索。
    let hits = search_book(&b, "ほまれ", &SearchOptions::default())
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
    let hit = hits[0].position().char_offset.get() as u32;
    let g = glyph_at(&pages, hit);
    assert_eq!(g.ch, 'ほ');
    assert_eq!(glyph_at(&pages, hit + 1).ch, 'ま');
    // ラベルの中の検索。
    let hits = search_book(&b, "三", &SearchOptions::default())
        .unwrap()
        .hits;
    assert_eq!(
        glyph_at(&pages, hits[0].position().char_offset.get() as u32).ch,
        '三'
    );
    // ラベルから本文へ選ぶと、矩形が字の上にある。
    let start = offset_of(&html, "一") as usize;
    let end = offset_of(&html, "ほまれ") as usize + 3;
    let rects = pages[0].rects_for_range(ChapterRange::new(
        pages[0].range().chapter_index(),
        TextRange::new(CharOffset::new(start), CharOffset::new(end)),
    ));
    assert!(
        rects.len() >= 3,
        "label rows and body rows: {}",
        rects.len()
    );
    for g in glyphs(&pages[0]) {
        let o = g.char_offset as usize;
        if o >= start && o < end {
            let (cx, cy) = (g.x + g.cell_w / 2.0, g.y + g.cell_h / 2.0);
            assert!(
                rects
                    .iter()
                    .any(|r| cx >= r.x && cx <= r.x + r.width && cy >= r.y && cy <= r.y + r.height),
                "glyph {} at offset {o} is covered",
                g.ch
            );
        }
    }
}

#[test]
fn the_label_and_the_body_paint_their_backgrounds_at_their_own_widths() {
    let css = format!(
        "{LABEL_CSS} .label {{ background-color: #ff0000; }} .body {{ background-color: #00ff00; }}"
    );
    let html = report("<p>一二</p>", &kana(60));
    let pages = lay(&html, &css, false);
    let rect_of = |r: u8, g: u8| {
        pages[0].items.iter().find_map(|i| match i {
            DisplayItem::Rect(p) if p.color.r == r && p.color.g == g && p.color.b == 0 => {
                Some(p.clone())
            }
            _ => None,
        })
    };
    let red = rect_of(255, 0).expect("the label background");
    assert!(
        close(red.rect.x, 50.0) && close(red.rect.width, 80.0),
        "{red:?}"
    );
    let green = rect_of(0, 255).expect("the body background");
    assert!(
        close(green.rect.x, 155.0) && close(green.rect.width, 395.0),
        "{green:?}"
    );
}

#[test]
fn a_float_image_that_still_wraps_the_text_keeps_the_label_an_ordinary_block() {
    // 1x1 の PNG。画像の float が残っている間は、ラベルを並べず普通のブロックにする。
    let png: Vec<u8> = vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let html = format!(
        "<p><img class=\"f\" src=\"img/a.png\"/>あ</p>{}",
        report("<p>一二</p>", &kana(30))
    );
    let css = format!("{LABEL_CSS} .f {{ float: left; width: 100px; height: 300px; }}");
    let lay_with_image = |plain: bool| {
        let mut b = book(&html, &css, false);
        b.insert_image("OEBPS/img/a.png".to_string(), png.clone());
        TEST_TEXT_FLOAT_OFF.with(|c| c.set(plain));
        let pages = Engine::new()
            .session(b.clone())
            .unwrap()
            .layout(&settings())
            .unwrap()
            .pages;
        TEST_TEXT_FLOAT_OFF.with(|c| c.set(false));
        format!("{pages:?}")
    };
    assert_eq!(lay_with_image(false), lay_with_image(true));
}

#[test]
fn the_vertical_body_stays_below_the_label_across_a_page_break() {
    let html = report("<p>一二</p>", &kana(500));
    let pages = lay(&html, V_LABEL_CSS, true);
    assert!(pages.len() >= 2, "{}", pages.len());
    let body_start = offset_of(&html, "あ");
    for (n, page) in pages.iter().enumerate() {
        let body: Vec<_> = glyphs(page)
            .into_iter()
            .filter(|g| g.char_offset >= body_start)
            .collect();
        assert!(!body.is_empty(), "page {n}");
        assert!(body.iter().all(|g| g.y >= 165.0 - 0.6), "page {n}");
    }
}

#[test]
fn a_right_float_narrows_the_body_from_the_right_edge() {
    let css =
        ".label { float: right; margin-left: 5%; } .body { overflow: hidden; } p { margin: 0; }";
    let html = report("<p>一二</p>", &kana(60));
    let pages = lay(&html, css, false);
    let label = glyph_at(&pages, offset_of(&html, "一"));
    // ラベルは右の端（550 - 80 = 470 から）に置かれる。
    assert!(close(label.x, 470.0), "{}", label.x);
    let body_start = offset_of(&html, "あ");
    let body = all_glyphs(&pages)
        .into_iter()
        .filter(|g| g.char_offset >= body_start);
    // 本文は左から始まり、ラベルと余白（105）の手前で折り返す。
    for g in body {
        assert!(g.x + g.cell_w <= 550.0 - 105.0 + 0.6, "{} {}", g.ch, g.x);
    }
}

#[test]
fn a_padding_on_the_wrapper_moves_both_boxes_down_together() {
    // 親の `<div>` の `padding-top` は、ラベルと本文の両方の上に付く。
    let css = format!("{LABEL_CSS} .w {{ padding-top: 0.5em; }}");
    let html = format!(
        "<p>前置き</p><div class=\"w\">{}</div>",
        report("<p>一二</p>", &kana(60))
    );
    let pages = lay(&html, &css, false);
    let label = glyph_at(&pages, offset_of(&html, "一"));
    let first = glyph_at(&pages, offset_of(&html, "あ"));
    assert!(close(label.y, first.y), "same row: {} {}", label.y, first.y);
    let plain = lay_plain(&html, &css, false);
    let plain_first = glyph_at(&plain, offset_of(&html, "あ"));
    assert!(
        plain_first.y > label.y + 1.0,
        "without the float the body is on its own line"
    );
    // 余白のぶん、余白の無いときより下に始まる。
    let flat = format!("<p>前置き</p>{}", report("<p>一二</p>", &kana(60)));
    let flat_pages = lay(&flat, LABEL_CSS, false);
    let flat_label = glyph_at(&flat_pages, offset_of(&flat, "一"));
    assert!(
        close(label.y - flat_label.y, 20.0),
        "the padding adds 0.5em: {} {}",
        label.y,
        flat_label.y
    );
}

#[test]
fn a_padding_on_the_float_itself_stays_an_ordinary_block() {
    let css = format!("{LABEL_CSS} .label {{ padding-top: 0.5em; }}");
    let html = report("<p>一二</p>", &kana(60));
    same_as_plain("padding on the float", &html, &css, false);
}
