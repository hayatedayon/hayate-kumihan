//! ルビ・下線・上線と親文字の間が、親文字の大きさに比例することのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement, Page, RectPlacement};
use crate::{Engine, LayoutSettings};

const CSS: &str = ".u{text-decoration:underline} .o{text-decoration:overline}\
    .px{text-underline-offset:3px} .pc{text-underline-offset:10%} .low{text-underline-position:under}\
    .left{text-underline-position:under left} .au{text-underline-offset:auto}";

fn lay(body: &str, vertical: bool, font_size: f32) -> Page {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: CSS.to_string(),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(50.0),
        font_size,
        ..LayoutSettings::default()
    };
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 指定の無い縦書きの下線は、中国語の要素では字の左、ほかは右に引く。指定があればそちら。
#[test]
fn a_vertical_underline_of_chinese_text_is_on_the_left_unless_a_side_is_given() {
    let side = |body: &str| {
        let page = lay(body, true, 20.0);
        let glyph = glyphs(&page)[0].x;
        rects(&page)[0].rect.x < glyph
    };
    assert!(side("<p lang=\"zh\"><span class=\"u\">下線</span></p>"));
    assert!(side("<p lang=\"zh-TW\"><span class=\"u\">下線</span></p>"));
    for body in [
        "<p><span class=\"u\">下線</span></p>",
        "<p lang=\"ja\"><span class=\"u\">下線</span></p>",
        "<p lang=\"zh\"><span class=\"u\" lang=\"en\">下線</span></p>",
        "<p lang=\"zh\"><span class=\"u\" style=\"text-underline-position: right\">下線</span></p>",
    ] {
        assert!(!side(body), "{body}");
    }
}

fn glyphs(page: &Page) -> Vec<&GlyphPlacement> {
    page.items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .collect()
}

fn rects(page: &Page) -> Vec<&RectPlacement> {
    page.items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Rect(r) => Some(r),
            _ => None,
        })
        .collect()
}

/// 親文字（いちばん大きい字）と、ルビ（いちばん小さい字）。
fn base_and_ruby(page: &Page) -> (&GlyphPlacement, &GlyphPlacement) {
    let all = glyphs(page);
    let base = all
        .iter()
        .copied()
        .max_by(|a, b| a.cell_h.total_cmp(&b.cell_h))
        .unwrap();
    let ruby = all
        .iter()
        .copied()
        .min_by(|a, b| a.cell_h.total_cmp(&b.cell_h))
        .unwrap();
    assert!(ruby.cell_h < base.cell_h, "ルビが組まれている");
    (base, ruby)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

const RUBY: &str = "<p><ruby>空<rt>そら</rt></ruby></p>";
const UNDER: &str = "<p><span class=\"u\">下線</span></p>";
const OVER: &str = "<p><span class=\"o\">上線</span></p>";

#[test]
fn the_ruby_gap_is_the_same_share_of_the_base_size_at_every_size() {
    for size in [20.0_f32, 30.0, 42.0] {
        let want = size * 0.10;
        // 横書き: ルビは親文字の上。
        let page = lay(RUBY, false, size);
        let (base, ruby) = base_and_ruby(&page);
        let gap = base.y - (ruby.y + ruby.cell_h);
        assert!(close(gap, want), "横 {size}: {gap} / {want}");
        // 縦書き: ルビは親文字の右。
        let page = lay(RUBY, true, size);
        let (base, ruby) = base_and_ruby(&page);
        let gap = ruby.x - (base.x + base.cell_w);
        assert!(close(gap, want), "縦 {size}: {gap} / {want}");
    }
}

#[test]
fn the_underline_and_overline_gaps_are_the_same_share_of_the_base_size() {
    for size in [20.0_f32, 30.0, 42.0] {
        let want = size * 0.10;
        let first = |page: &Page| glyphs(page)[0].clone();
        // 横書き: 下線は字の下、上線は字の上。
        let page = lay(UNDER, false, size);
        let (g, r) = (first(&page), rects(&page)[0].rect);
        assert!(close(r.y - (g.y + g.cell_h), want), "横の下線 {size}");
        let page = lay(OVER, false, size);
        let (g, r) = (first(&page), rects(&page)[0].rect);
        assert!(close(g.y - (r.y + r.height), want), "横の上線 {size}");
        // 縦書き: 下線は字の右、上線は字の左。
        let page = lay(UNDER, true, size);
        let (g, r) = (first(&page), rects(&page)[0].rect);
        assert!(close(r.x - (g.x + g.cell_w), want), "縦の下線 {size}");
        let page = lay(OVER, true, size);
        let (g, r) = (first(&page), rects(&page)[0].rect);
        assert!(close(g.x - (r.x + r.width), want), "縦の上線 {size}");
    }
}

const LINK: &str = "<p><a href=\"https://example.com/\">リンク</a></p>";
const LINK_MIXED: &str =
    "<p><a href=\"https://example.com/\">小<span style=\"font-size:2em\">大</span></a></p>";

#[test]
fn the_link_underline_gap_is_the_same_share_of_the_base_size() {
    for size in [20.0_f32, 30.0, 42.0] {
        let want = size * 0.10;
        let page = lay(LINK, false, size);
        let (g, r) = (glyphs(&page)[0].clone(), rects(&page)[0].rect);
        assert!(close(r.y - (g.y + g.cell_h), want), "横のリンク {size}");
        let page = lay(LINK, true, size);
        let (g, r) = (glyphs(&page)[0].clone(), rects(&page)[0].rect);
        assert!(close(r.x - (g.x + g.cell_w), want), "縦のリンク {size}");
    }
}

#[test]
fn a_link_underline_follows_the_largest_glyph_of_the_link() {
    // 20 px と 40 px の字が同じリンクにあるときは、大きい方（40 px）の 0.10 倍。
    let page = lay(LINK_MIXED, false, 20.0);
    let big = glyphs(&page)
        .into_iter()
        .max_by(|a, b| a.cell_h.total_cmp(&b.cell_h))
        .unwrap()
        .clone();
    assert!(big.cell_h > 30.0, "大きい字が組まれている");
    let r = rects(&page)[0].rect;
    assert!(
        close(r.y - (big.y + big.cell_h), 4.0),
        "{}",
        r.y - (big.y + big.cell_h)
    );
}

/// 下線の四角と、下線の付いた最初の字。
fn underlined(class: &str, vertical: bool) -> (RectPlacement, GlyphPlacement) {
    let body = format!("<p><span class=\"u {class}\">下線</span></p>");
    let page = lay(&body, vertical, 20.0);
    (rects(&page)[0].clone(), glyphs(&page)[0].clone())
}

#[test]
fn an_underline_offset_is_measured_from_the_baseline_or_the_box_edge() {
    let below = |class: &str| {
        let (r, g) = underlined(class, false);
        r.rect.y - g.y
    };
    let size = 20.0;
    let baseline = size * crate::display::BASELINE_RATIO;
    assert!(close(below(""), size * 1.1));
    assert!(close(below("au"), size * 1.1));
    assert!(close(below("px"), baseline + 3.0));
    // 割合は要素の字の大きさに対する値。
    assert!(close(below("pc"), baseline + 2.0));
    assert!(close(below("px low"), size + 3.0));
    // `auto` の位置は `under` でも変わらない。
    assert!(close(below("low"), size * 1.1));
}

#[test]
fn a_vertical_sideline_follows_the_offset_and_side() {
    let (r, g) = underlined("px", true);
    assert!(close(r.rect.x - (g.x + g.cell_w), 3.0));
    let (r, g) = underlined("left px", true);
    assert!(close(g.x - (r.rect.x + r.rect.width), 3.0));
    let (r, g) = underlined("left", true);
    assert!(close(g.x - (r.rect.x + r.rect.width), 2.0));
}

#[test]
fn a_link_underline_follows_the_offset_and_side() {
    let link = |css: &str, vertical: bool| {
        let body = format!("<p><a class=\"{css}\" href=\"https://example.com/\">下線</a></p>");
        let page = lay(&body, vertical, 20.0);
        (rects(&page)[0].rect, glyphs(&page)[0].clone())
    };
    let baseline = 20.0 * crate::display::BASELINE_RATIO;
    let (r, g) = link("px", false);
    assert!(close(r.y - g.y, baseline + 3.0));
    let (r, g) = link("px low", false);
    assert!(close(r.y - g.y, 23.0));
    let (r, g) = link("left px", true);
    assert!(close(g.x - (r.x + r.width), 3.0));
}

#[test]
fn a_left_sideline_moves_the_overline_to_the_right() {
    let body =
        "<p><span style=\"text-decoration: underline overline\" class=\"left\">下線</span></p>";
    let page = lay(body, true, 20.0);
    let g = glyphs(&page)[0].clone();
    let rects = rects(&page);
    assert!(rects.iter().any(|r| r.rect.x + r.rect.width <= g.x));
    assert!(rects.iter().any(|r| r.rect.x >= g.x + g.cell_w));
}
