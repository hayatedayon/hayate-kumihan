//! 余白の合成（`PageGeometry`）と、ページの箱を基準にする長さ。

use super::PageGeometry;
use crate::book::Inner;
use crate::book::{Book, ChapterPart};
use crate::display::{ClipPath, DisplayItem, Page, Rect};
use crate::{Engine, LayoutSettings, ScrollMode, WritingMode};

fn page(width: f32, height: f32, margin: f32) -> LayoutSettings {
    LayoutSettings {
        page_width: width,
        page_height: height,
        margin: Some(margin),
        ..LayoutSettings::default()
    }
}

fn compose(s: &LayoutSettings, vertical: bool, rule: Option<[f32; 4]>) -> PageGeometry {
    let rule = rule.map_or([None; 4], |rule| rule.map(Some));
    PageGeometry::compose(s, vertical, rule)
}

fn insets(g: PageGeometry) -> [f32; 4] {
    [g.top, g.right, g.bottom, g.left]
}

/// 辺ごとに、`margin_<辺>`、`margin`、`@page` のその辺、既定の 45 の順で決まる。
#[test]
fn each_side_takes_the_setting_then_the_page_rule_then_the_default() {
    // 右の辺は 0 で、本が指定していないのと同じに扱う。
    let rule = Some([10.0, 0.0, 30.0, 40.0]);
    let mut s = page(600.0, 900.0, 45.0);
    s.margin = None;
    assert_eq!(insets(compose(&s, false, None)), [45.0; 4]);
    assert_eq!(insets(compose(&s, false, rule)), [10.0, 45.0, 30.0, 40.0]);
    s.margin_left = Some(80.0);
    assert_eq!(insets(compose(&s, false, rule)), [10.0, 45.0, 30.0, 80.0]);
    s.margin = Some(60.0);
    assert_eq!(insets(compose(&s, false, rule)), [60.0, 60.0, 60.0, 80.0]);
}

#[test]
fn the_max_line_length_goes_to_both_ends_of_the_line() {
    let mut s = page(600.0, 900.0, 45.0);
    s.max_line_length = Some(300.0);
    let horizontal = compose(&s, false, None);
    assert_eq!(insets(horizontal), [45.0, 150.0, 45.0, 150.0]);
    assert_eq!(horizontal.content_width(), 300.0);
    let vertical = compose(&s, true, None);
    assert_eq!(insets(vertical), [300.0, 45.0, 300.0, 45.0]);
    assert_eq!(vertical.content_height(), 300.0);
    // 行がページの 1/3 より短くても守る。余りを足した後は 1/3 に丸めない。
    let mut wide = page(1800.0, 900.0, 45.0);
    wide.max_line_length = Some(500.0);
    assert_eq!(compose(&wide, false, None).content_width(), 500.0);
    let mut tall = page(900.0, 1800.0, 45.0);
    tall.max_line_length = Some(500.0);
    assert_eq!(compose(&tall, true, None).content_height(), 500.0);
}

#[test]
fn each_margin_is_at_most_a_third_of_the_page() {
    let mut s = page(600.0, 900.0, 45.0);
    s.margin = None;
    let geometry = compose(&s, false, Some([1000.0; 4]));
    assert_eq!(insets(geometry), [300.0, 200.0, 300.0, 200.0]);
    // 全辺の `margin` も、辺ごとの欄も、その向きの 1/3 まで。
    s.margin = Some(250.0);
    let rounded = s.checked().unwrap();
    assert_eq!(
        insets(compose(&rounded, false, None)),
        [250.0, 200.0, 250.0, 200.0]
    );
    s.margin = None;
    s.margin_top = Some(250.0);
    let rounded = s.checked().unwrap();
    assert_eq!(compose(&rounded, false, None).top, 250.0);
}

/// 本の `@page` の余白は、本文が字の大きさ以上残るように縮める。字の大きさは変えない。
#[test]
fn a_page_rule_margin_gives_way_to_the_font_size() {
    let mut s = page(600.0, 900.0, 45.0);
    s.margin = None;
    s.font_size = 400.0;
    let rounded = s.checked().unwrap();
    assert_eq!(rounded.font_size, 400.0);
    let geometry = compose(&rounded, false, Some([200.0; 4]));
    assert_eq!(insets(geometry), [200.0, 100.0, 200.0, 100.0]);
    // 片方だけが本の余白なら、その辺だけを縮める。
    let geometry = compose(&rounded, false, Some([0.0, 200.0, 0.0, 0.0]));
    assert_eq!(insets(geometry), [45.0, 155.0, 45.0, 45.0]);
    // 設定の余白は縮めない。
    s.margin = Some(200.0);
    let rounded = s.checked().unwrap();
    assert_eq!(rounded.font_size, 200.0);
    let geometry = compose(&rounded, false, Some([200.0; 4]));
    assert_eq!(insets(geometry), [200.0; 4]);
}

/// 余白が違っても本文の区画の大きさが同じなら、組んだ物はすべて余白の差だけずれる。
#[test]
fn every_item_moves_by_the_difference_of_the_margins() {
    let body = "<h1>見出し</h1><p>本文の<ruby>漢字<rt>かんじ</rt></ruby>と<em>傍点</em>を\
        <a epub:type=\"noteref\" href=\"#n\">注1</a>並べて長く続ける文章です。本文の文章です。</p>\
        <div class=\"float\">浮き</div><p>浮きの横に回り込む長い文章を続けて書きます。</p>\
        <table><tr><td>一</td><td>二</td></tr><tr><td>三</td><td>四</td></tr></table><hr/>\
        <div class=\"cols\"><p>段組の文章を長く続けて書いて、二つの段に分けます。</p></div>\
        <div class=\"abs\">位置</div><p><math><mi>x</mi><mo>=</mo><mn>1</mn></math></p>\
        <aside epub:type=\"footnote\" id=\"n\"><p>注の本文</p></aside>";
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!(
                "<html xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{body}</body></html>"
            )
            .into(),
            linear: true,
            ..Default::default()
        }],
        css: "em { text-emphasis: filled dot } .float { float: left; width: 4em; height: 3em; \
            background: #ccc; border: 2px solid } .cols { column-count: 2 } \
            .abs { position: absolute; top: 2em; left: 3em } td { border: 1px solid }"
            .into(),
        ..Default::default()
    }
    .into_test_book();
    let (_, engine, mut settings) = book_and_engine("");
    let mut session = engine.session(book).unwrap();
    for mode in [WritingMode::Horizontal, WritingMode::Vertical] {
        settings.writing_mode = Some(mode);
        settings.margin = Some(50.0);
        let even = session.layout_chapter(0, &settings).unwrap();
        settings.margin = None;
        (settings.margin_top, settings.margin_right) = (Some(40.0), Some(70.0));
        (settings.margin_bottom, settings.margin_left) = (Some(60.0), Some(30.0));
        let uneven = session.layout_chapter(0, &settings).unwrap();
        (settings.margin_top, settings.margin_right) = (None, None);
        (settings.margin_bottom, settings.margin_left) = (None, None);
        assert_eq!(even.pages.len(), uneven.pages.len(), "{mode:?}");
        for (a, b) in even.pages.iter().zip(&uneven.pages) {
            assert_eq!(a.items.len(), b.items.len(), "{mode:?}");
            for (x, y) in a.items.iter().zip(&b.items) {
                let (x, y) = (x.bounds(), y.bounds());
                for (got, want) in [
                    (y.x, x.x - 20.0),
                    (y.y, x.y - 10.0),
                    (y.width, x.width),
                    (y.height, x.height),
                ] {
                    assert!((got - want).abs() < 0.01, "{mode:?}: {x:?} {y:?}");
                }
            }
            let (x, y) = (a.content_rect(), b.content_rect());
            assert_eq!((y.x, y.y), (30.0, 40.0));
            assert_eq!((y.width, y.height), (x.width, x.height));
        }
    }
}

#[test]
fn the_content_rectangle_moves_with_the_page() {
    let (book, engine, settings) = book_and_engine("@page { margin: 10px 20px 30px 40px }");
    let mut session = engine.session(book).unwrap();
    let mut laid = session.layout_chapter(0, &settings).unwrap();
    let page = &mut laid.pages[0];
    assert_eq!(page.content_rect(), Rect::new(40.0, 10.0, 540.0, 860.0));
    page.translate(5.0, -5.0);
    assert_eq!(page.content_rect(), Rect::new(45.0, 5.0, 540.0, 860.0));
    assert_eq!(
        Page::new((100.0, 200.0)).content_rect(),
        Rect::new(0.0, 0.0, 100.0, 200.0)
    );
    let scroll = session
        .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
        .unwrap()
        .page;
    let rect = scroll.content_rect();
    assert_eq!((rect.x, rect.width), (40.0, 540.0));
    assert_eq!((rect.y, rect.height), (10.0, scroll.height - 40.0));
}

#[test]
fn the_same_margin_on_both_sides_gives_the_same_area_as_twice_the_margin() {
    let (width, height, margin) = (1086.7193_f32, 1545.1112_f32, 43.44671_f32);
    let geometry = compose(&page(width, height, margin), false, None);
    assert_eq!(geometry.content_width(), width - margin * 2.0);
    assert_eq!(geometry.content_height(), height - margin * 2.0);
}

/// `vh` と `vw` は、余白を引く前のページの大きさを指す。
#[test]
fn viewport_units_read_the_page_whatever_the_margins() {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: "<html><body><p><span style=\"font-size:5vw\">あ</span><span style=\"font-size:5vh\">い</span></p></body></html>".to_string().into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }.into_test_book();
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    for (margin, left) in [(0.0, None), (80.0, None), (45.0, Some(120.0))] {
        let mut settings = page(600.0, 900.0, margin);
        settings.margin_left = left;
        settings.writing_mode = Some(WritingMode::Horizontal);
        settings.font_family = family.clone();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let widths: Vec<f32> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.cell_w),
                _ => None,
            })
            .collect();
        assert_eq!(widths, [30.0, 45.0], "{margin} {left:?}");
    }
}

/// テスト用の字体だけで、1 章の本を組むエンジンと設定。
fn book_and_engine(css: &str) -> (Book, Engine, LayoutSettings) {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: "<html><body><p>あいうえお</p></body></html>"
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("p {{ margin: 0; text-indent: 0 }} {css}"),
        ..Default::default()
    }
    .into_test_book();
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let mut settings = page(600.0, 900.0, 45.0);
    settings.margin = None;
    settings.font_family = family;
    (book, engine, settings)
}

fn glyphs(page: &Page) -> Vec<(f32, f32, f32, f32)> {
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some((g.x, g.y, g.cell_w, g.cell_h)),
            _ => None,
        })
        .collect()
}

/// `@page` の `%` は、書字方向に依らず、左右はページの幅、上下はページの高さに対する割合である。
#[test]
fn a_percentage_in_the_page_rule_is_of_the_side_it_is_on() {
    let css = "@page { margin: 10% 5% 20% 15% }";
    let (_, _, settings) = book_and_engine(css);
    let sheet = crate::css::StyleSheet::parse(css);
    for vertical in [false, true] {
        let geometry = PageGeometry::of_page(
            &sheet,
            &settings,
            vertical,
            &super::RunShared::for_call(None, Default::default()),
            &super::RunState::new(&super::RunLimits::default()),
        );
        assert_eq!(insets(geometry), [90.0, 30.0, 180.0, 90.0]);
    }
}

/// スクロールの末尾の余白は、本文と同じ決め方（設定、`@page`、45）の値である。
#[test]
fn a_scroll_ends_with_the_margins_of_its_text() {
    let (book, engine, mut settings) = book_and_engine("@page { margin: 10% 5% 20% 15% }");
    let mut session = engine.session(book).unwrap();
    // 横書きは下の辺、縦書きは左右の辺を足す。
    for (setting, [top, right, bottom, left]) in
        [(None, [90.0, 30.0, 180.0, 90.0]), (Some(20.0), [20.0; 4])]
    {
        settings.margin = setting;
        for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
            settings.writing_mode = Some(WritingMode::Horizontal);
            let page = session
                .layout_chapter_scroll(0, &settings, mode)
                .unwrap()
                .page;
            let first = glyphs(&page)[0];
            assert_eq!(first.0, left, "{setting:?} {mode:?}");
            let end = glyphs(&page)
                .iter()
                .map(|g| g.1 + g.3)
                .fold(0.0f32, f32::max);
            assert!(
                (page.height - end - bottom).abs() < 30.0 && page.height - end >= bottom,
                "{setting:?} {mode:?}: {} {end} {top}",
                page.height
            );
        }
        settings.writing_mode = Some(WritingMode::Vertical);
        let page = session
            .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
            .unwrap()
            .page;
        let cells = glyphs(&page);
        let start = cells.iter().map(|g| g.0).fold(f32::MAX, f32::min);
        let end = cells.iter().map(|g| g.0 + g.2).fold(0.0f32, f32::max);
        assert!(
            (start - left).abs() < 30.0 && start >= left,
            "{setting:?} {start}"
        );
        assert!(
            (page.width - end - right).abs() < 30.0 && page.width - end >= right,
            "{setting:?} {} {end}",
            page.width
        );
        assert_eq!(cells[0].1, top, "{setting:?}");
    }
}

/// 縦の流しスクロールで本文を左へ寄せるとき、`overflow: hidden` の切り抜きも一緒に動く。
#[test]
fn a_vertical_scroll_moves_the_clip_with_its_text() {
    let (mut book, engine, mut settings) = book_and_engine("div { overflow: hidden }");
    book.chapters[0].xhtml = "<html><body><div><p>あいうえお</p></div></body></html>"
        .to_string()
        .into();
    settings.writing_mode = Some(WritingMode::Vertical);
    let page = engine
        .session(book)
        .unwrap()
        .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
        .unwrap()
        .page;
    let mut clipped = 0;
    for item in &page.items {
        let DisplayItem::Glyph(glyph) = item else {
            continue;
        };
        let Some(ClipPath::PageRect { x, y, w, h }) = glyph.effects().clip else {
            continue;
        };
        clipped += 1;
        let (cx, cy) = (glyph.x + glyph.cell_w / 2.0, glyph.y + glyph.cell_h / 2.0);
        assert!(
            cx > x && cx < x + w && cy > y && cy < y + h,
            "{cx} {cy} {x} {y} {w} {h}"
        );
    }
    assert_eq!(clipped, 5);
}
