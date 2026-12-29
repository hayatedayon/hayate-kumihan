//! 箱の塗り（枠・`outline`・段の間の線・角丸・背景）のテスト。

use crate::book::ChapterPart;
use crate::book::Inner;
use crate::display::{ClipPath, DisplayItem, Page, RectPlacement};
use crate::{Engine, LayoutSettings};

fn pages(css: &str, body: &str) -> Vec<Page> {
    pages_with(css, body, &settings())
}

fn settings() -> LayoutSettings {
    LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    }
}

fn pages_with(css: &str, body: &str, settings: &LayoutSettings) -> Vec<Page> {
    pages_of(css, &format!("<html><body>{body}</body></html>"), settings)
}

fn pages_of(css: &str, xhtml: &str, settings: &LayoutSettings) -> Vec<Page> {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: xhtml.to_string().into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    Engine::new()
        .session(book)
        .unwrap()
        .layout(settings)
        .unwrap()
        .pages
}

fn rects(css: &str, body: &str) -> Vec<RectPlacement> {
    pages(css, body)
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            DisplayItem::Rect(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_dashed_or_double_shorthand_is_drawn_as_such() {
    let count = |css: &str| rects(css, "<div><p>ab</p></div>").len();
    assert_eq!(count("div { border: 3px solid }"), 4);
    assert!(count("div { border: 3px dashed }") > 4);
    // 二重線は、角を 45 度で分けた外と内の 2 本の輪になる。
    assert_eq!(count("div { border: 3px double }"), 2);
    assert!(count("div { outline: 3px dotted }") > 4);
}

#[test]
fn a_dotted_line_is_drawn_with_round_dots() {
    let body = "<div><p>ab</p></div>";
    for css in [
        "div { border: 4px dotted }",
        "div { outline: 4px dotted }",
        "div { border: 4px dotted; border-radius: 12px }",
    ] {
        let dots = rects(css, body);
        assert!(dots.len() > 8, "{css}: {}", dots.len());
        for dot in &dots {
            let rect = dot.rect();
            assert_eq!((rect.width, rect.height), (4.0, 4.0), "{css}");
            assert_eq!(dot.corner_radii, [2.0; 4], "{css}");
        }
        // 角で同じ所に 2 つ置かない。
        for (i, a) in dots.iter().enumerate() {
            for b in &dots[i + 1..] {
                let (a, b) = (a.rect(), b.rect());
                assert!((a.x - b.x).hypot(a.y - b.y) > 0.5, "{css}");
            }
        }
    }
    // 1px の点線は四角のまま。
    assert!(rects("div { border: 1px dotted }", body)
        .iter()
        .all(|r| r.corner_radii == [0.0; 4]));
}

/// 点線と破線の角は、隣り合う 2 辺で二重に塗らない（半透明の線の角が濃くならない）。
#[test]
fn the_corners_of_dotted_and_dashed_lines_are_painted_once() {
    let table = "<table><tr><td>a</td><td>b</td></tr></table>";
    let boxed = "<div><p>ab</p></div>";
    for (css, body) in [
        ("td { border: 4px dotted rgba(0,0,0,.5) }", table),
        ("td { border: 1px dotted rgba(0,0,0,.5) }", table),
        (
            "table { border-collapse: collapse } td { border: 4px dotted rgba(0,0,0,.5) }",
            table,
        ),
        ("div { border: 1px dotted rgba(0,0,0,.5) }", boxed),
        ("div { border: 4px dashed rgba(0,0,0,.5) }", boxed),
        ("div { outline: 4px dashed rgba(0,0,0,.5) }", boxed),
    ] {
        // 同じセルの線の中だけを見る。隣のセルとの重なりは数えない。
        let found = rects(css, body);
        assert!(found.len() > 8, "{css}: {}", found.len());
        let cells = if body == table { 2 } else { 1 };
        for group in found.chunks(found.len() / cells) {
            for (i, a) in group.iter().enumerate() {
                for b in &group[i + 1..] {
                    let (a, b) = (a.rect(), b.rect());
                    let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
                    let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
                    assert!(w <= 0.5 || h <= 0.5, "{css}: {a:?} {b:?}");
                }
            }
        }
    }
}

/// `inset`・`outset`・`groove`・`ridge` は、辺と幅の半分で明暗を付ける。
#[test]
fn the_three_dimensional_styles_shade_the_sides() {
    let colors = |css: &str| {
        let mut colors: Vec<[u8; 3]> = rects(css, "<div><p>ab</p></div>")
            .iter()
            .map(|r| {
                let c = r.color();
                [c.r, c.g, c.b]
            })
            .collect();
        colors.sort_unstable();
        colors.dedup();
        colors.len()
    };
    for style in ["inset", "outset", "groove", "ridge"] {
        let css = format!("div {{ border: 6px {style} #888 }}");
        assert_eq!(colors(&css), 2, "{style}");
        let black = format!("div {{ border: 6px {style} black }}");
        assert_eq!(colors(&black), 2, "{style} black");
    }
    assert_eq!(colors("div { border: 6px solid #888 }"), 1);
    // 上と左、右と下は明暗が同じなので 1 本の道のりになり、それぞれ外と内の 2 本の帯。
    assert_eq!(
        rects("div { border: 6px groove #888 }", "<div><p>ab</p></div>").len(),
        4
    );
}

/// 直角の角で色の違う辺は、45 度で分ける（四角を重ねない）。
#[test]
fn sharp_corners_of_different_colors_are_mitred() {
    let css =
        "div { border: 8px solid rgba(255, 0, 0, 0.5); border-top-color: rgba(0, 0, 255, 0.5) }";
    let sides = rects(css, "<div><p>ab</p></div>");
    assert_eq!(sides.len(), 2, "{sides:?}");
}

/// 不透明な辺の直線は四角のままで、色の違う角だけを 2 つの片で塗る。
#[test]
fn opaque_corners_of_different_colors_are_two_pieces() {
    let css = "div { border: 8px solid; border-color: red blue green black }";
    let parts = rects(css, "<div><p>ab</p></div>");
    let clipped = |r: &&RectPlacement| r.effects().clip.is_some();
    assert_eq!(parts.iter().filter(|r| !clipped(r)).count(), 4, "{parts:?}");
    let pieces: Vec<_> = parts.iter().filter(clipped).collect();
    assert_eq!(pieces.len(), 8);
    for piece in pieces {
        let rect = piece.rect();
        assert_eq!(rect.width.min(rect.height), 8.0);
        assert_eq!(rect.width.max(rect.height), 9.0);
    }
}

/// 短い辺の破線と点線も、両端の線と切れ目になる。
#[test]
fn short_dashed_sides_keep_a_break() {
    for style in ["dashed", "dotted"] {
        let css = format!("div {{ border: 9px {style}; width: 200px; height: 24px }}");
        let parts = rects(&css, "<div>.</div>");
        let edge = parts.iter().map(|p| p.rect().x).fold(f32::MAX, f32::min);
        // 左の辺の片は、左端にある幅 9px の片。
        let left: Vec<_> = parts
            .iter()
            .map(RectPlacement::rect)
            .filter(|r| r.x == edge && r.width == 9.0)
            .collect();
        assert!(left.len() >= 2, "{style}: {parts:?}");
    }
}

/// 左右の辺が上下の線の区切りより太くても、角の四角は欠けない。
#[test]
fn a_wide_dashed_side_leaves_no_notch_at_a_thin_dashed_edge() {
    for thin in [1.0, 2.0] {
        let css = format!(
            "div {{ border-style: dashed; border-width: {thin}px 9px; width: 90px; height: 24px }}"
        );
        let parts = rects(&css, "<div>.</div>");
        let rects: Vec<_> = parts.iter().map(RectPlacement::rect).collect();
        let left = rects.iter().map(|r| r.x).fold(f32::MAX, f32::min);
        let right = rects.iter().map(|r| r.x + r.width).fold(f32::MIN, f32::max);
        // 上と下の辺の両端の区切りは、左右の辺の幅まで届く。
        let horizontal: Vec<_> = rects.iter().filter(|r| r.height == thin).collect();
        for y in horizontal.iter().map(|r| r.y) {
            let covers = |from: f32, to: f32| {
                horizontal
                    .iter()
                    .any(|r| r.y == y && r.x <= from + 0.01 && r.x + r.width >= to - 0.01)
            };
            assert!(covers(left, left + 9.0), "{thin}: {parts:?}");
            assert!(covers(right - 9.0, right), "{thin}: {parts:?}");
        }
    }
}

/// 上下が破線で左右が実線のとき、角の四角は左右の辺だけが塗る。
#[test]
fn dashed_edges_leave_the_corners_to_wider_solid_sides() {
    let css =
        "div { border-style: dashed solid; border-width: 2px 9px; width: 90px; height: 24px }";
    let parts = rects(css, "<div>.</div>");
    let rects: Vec<_> = parts.iter().map(RectPlacement::rect).collect();
    let left = rects.iter().map(|r| r.x).fold(f32::MAX, f32::min);
    let right = rects.iter().map(|r| r.x + r.width).fold(f32::MIN, f32::max);
    let top = rects.iter().map(|r| r.y).fold(f32::MAX, f32::min);
    let bottom = rects
        .iter()
        .map(|r| r.y + r.height)
        .fold(f32::MIN, f32::max);
    for x in [left, right - 9.0] {
        assert!(
            rects
                .iter()
                .any(|r| r.x == x && r.width == 9.0 && r.y == top && r.y + r.height == bottom),
            "{parts:?}"
        );
    }
    for r in rects.iter().filter(|r| r.height == 2.0) {
        assert!(
            r.x >= left + 9.0 - 0.01 && r.x + r.width <= right - 9.0 + 0.01,
            "{parts:?}"
        );
    }
}

/// 論理の名前の幅・種類・色は、書字の向きの辺に当たる。
#[test]
fn logical_border_longhands_reach_their_sides() {
    let css = "div { border-inline-start-width: 8px; border-inline-start-style: solid; \
               border-inline-start-color: red }";
    let parts = rects(css, "<div><p>ab</p></div>");
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert_eq!(parts[0].rect().width, 8.0);
}

/// 段落と表のセルの枠の半透明の線は、角を 1 回だけ塗る。二重線は外と内の 2 本の輪になる。
#[test]
fn flat_borders_paint_the_corners_once() {
    let table = "<table><tr><td>a</td></tr></table>";
    for border in ["6px solid", "6px double", "6px dashed", "6px groove"] {
        let css = format!("td {{ border: {border} rgba(0,0,0,.5) }}");
        let found = rects(&css, table);
        assert!(!found.is_empty(), "{css}");
        for (i, a) in found.iter().enumerate() {
            for b in &found[i + 1..] {
                let (a, b) = (a.rect(), b.rect());
                let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
                let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
                assert!(w <= 0.5 || h <= 0.5, "{css}: {a:?} {b:?}");
            }
        }
    }
}

/// `clip-path` のある箱の枠は、直角の四角にして、切り抜きを保つ。
#[test]
fn a_border_of_a_clipped_box_keeps_the_clip_path() {
    let css = "div { border: 4px double red; border-radius: 10px; clip-path: inset(2px) }";
    let parts = rects(css, "<div><p>ab</p></div>");
    assert!(!parts.is_empty());
    for part in &parts {
        assert_eq!(part.effects().clip, parts[0].effects().clip);
        assert!(!matches!(
            part.effects().clip,
            Some(ClipPath::Polygon(_)) | Some(ClipPath::EvenOddPolygon(_)) | None
        ));
    }
}

/// 名前付き `@page` の余白のページでも、`html` の背景色はページ全体の地になる。
#[test]
fn the_ground_covers_a_named_page() {
    let css = "html { background-color: #123456 } @page wide { margin: 10px } div { page: wide }";
    let pages = pages(css, "<p>a</p><div><p>b</p></div>");
    assert!(pages.len() >= 2);
    for page in &pages {
        assert_eq!(page.background.map(|c| c.r), Some(0x12));
    }
}

/// 多角形の頂点を、ページの座標にする。
fn corners(r: &RectPlacement) -> Vec<(f32, f32)> {
    let rect = r.rect();
    let Some(ClipPath::Polygon(points)) = r.effects().clip.clone() else {
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        return vec![
            (rect.x, rect.y),
            (right, rect.y),
            (rect.x, bottom),
            (right, bottom),
        ];
    };
    points
        .iter()
        .map(|(x, y)| {
            (
                rect.x + x.resolve(rect.width),
                rect.y + y.resolve(rect.height),
            )
        })
        .collect()
}

/// 切り抜く層は角の大きさだけで、まっすぐな部分は飾りの無い四角。
#[test]
fn only_the_corners_of_a_rounded_border_are_clipped() {
    let body = format!("<div><p>{}</p></div>", "あいうえお".repeat(20));
    let drawn = rects("div { border: 2px solid; border-radius: 8px }", &body);
    let (clipped, plain): (Vec<_>, Vec<_>) = drawn.iter().partition(|r| r.effects().clip.is_some());
    assert_eq!((clipped.len(), plain.len()), (4, 4));
    for corner in clipped {
        let rect = corner.rect();
        assert!(rect.width <= 9.01 && rect.height <= 9.01, "{rect:?}");
    }
}

/// 角の半径が混ざる、隣の辺が無い、幅が半径より太い、半径の和が辺より長い、のどれでも、
/// 枠は箱の中に収まる。
#[test]
fn unusual_rounded_borders_stay_inside_the_box() {
    let body = "<div><p>ab</p></div>";
    let plain = rects("div { border: 1px solid }", body);
    let right = plain
        .iter()
        .flat_map(corners)
        .map(|c| c.0)
        .fold(0.0, f32::max);
    let bottom = |css: &str| {
        rects(css, body)
            .iter()
            .flat_map(corners)
            .map(|c| c.1)
            .fold(0.0, f32::max)
    };
    for css in [
        "div { border: 2px solid; border-radius: 10px 0 10px 0 }",
        "div { border-top: 3px solid; border-radius: 12px }",
        "div { border: 9px double; border-radius: 4px }",
        "div { border: 2px dashed; border-radius: 4000px }",
        "div { border: 2px solid; border-left-style: hidden; border-radius: 10px }",
    ] {
        let drawn = rects(css, body);
        assert!(!drawn.is_empty(), "{css}");
        let end = bottom(css);
        for (x, y) in drawn.iter().flat_map(corners) {
            assert!((39.99..=right + 0.01).contains(&x), "{css}: {x}");
            assert!((39.99..=end + 0.01).contains(&y), "{css}: {y}");
        }
    }
}

#[test]
fn a_border_follows_the_rounded_corners() {
    let body = "<div><p>ab</p></div>";
    for css in [
        "div { border: 2px solid; border-radius: 10px }",
        "div { border-radius: 10px; border-top: 2px solid; border-left: 2px dashed; \
         border-right: 3px double; border-bottom: 1px dotted }",
    ] {
        let drawn = rects(css, body);
        assert!(drawn.len() >= 4, "{css}");
        // 箱の左上の角から半径より内側の点は、どれも丸い角の外に出ない。
        let (x0, y0) = (40.0, 40.0);
        for (x, y) in drawn.iter().flat_map(corners) {
            if x < x0 + 10.0 && y < y0 + 10.0 {
                let from_centre = (x - x0 - 10.0).hypot(y - y0 - 10.0);
                assert!(from_centre <= 10.01, "{css}: {x} {y}");
            }
        }
    }
    let square = rects("div { border: 2px solid }", body);
    assert!(square.iter().all(|r| r.effects().clip.is_none()));
}

#[test]
fn the_page_takes_the_background_of_html_and_body_keeps_its_box() {
    const GREY: [u8; 4] = [0x88, 0x88, 0x88, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    let drawn = |css: &str| {
        let pages = pages(css, "<p>ab</p>");
        let page = pages[0].background.map(|c| [c.r, c.g, c.b, c.a]);
        let boxes: Vec<[u8; 4]> = rects(css, "<p>ab</p>")
            .iter()
            .map(|r| {
                let c = r.color();
                [c.r, c.g, c.b, c.a]
            })
            .collect();
        (page, boxes)
    };
    // `html` に背景が無ければ、`body` の背景がページ全体に広がる。
    assert_eq!(drawn("body { background: #00f }").0, Some(BLUE));
    let (page, boxes) = drawn("html { background: #888 } body { background: #00f }");
    assert_eq!((page, boxes), (Some(GREY), vec![BLUE]));
    let (page, boxes) = drawn("html { background: #888 }");
    assert_eq!((page, boxes), (Some(GREY), Vec::new()));

    // 利用者が背景色を選んでいれば、ページの地はその色で、`body` の箱も塗らない。
    let settings = LayoutSettings {
        background_color: Some([0, 0, 0, 255].into()),
        ..settings()
    };
    let chosen = pages_with(
        "html { background: #888 } body { background: #00f }",
        "<p>ab</p>",
        &settings,
    );
    assert!(chosen[0]
        .items
        .iter()
        .all(|i| !matches!(i, DisplayItem::Rect(_))));
}

#[test]
fn display_contents_leaves_no_box_and_keeps_inherited_values() {
    const BODY: &str = "<div class=\"w\"><p>ab <span class=\"w\">cd</span></p></div>";
    let glyphs = |css: &str| -> Vec<(char, i32, i32, u8)> {
        pages(css, BODY)[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => {
                    Some((g.ch, g.x.round() as i32, g.y.round() as i32, g.color.r))
                }
                _ => None,
            })
            .collect()
    };
    const BOX: &str = ".w { color: #f00; margin: 40px; padding: 10px; \
        border: 2px solid; background: #ccc }";
    let css = format!("{BOX} .w {{ display: contents }}");
    assert_eq!(glyphs(&css), glyphs(".w { color: #f00 }"));
    assert!(rects(&css, BODY).is_empty());
}

/// 箱の無い要素の counter は、CSS のとおり数える。
#[test]
fn display_contents_still_counts() {
    let text = |css: &str| -> String {
        pages(
            css,
            "<div class=\"w\"><p>a</p></div><div class=\"w\"><p>b</p></div>",
        )[0]
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g.ch),
            _ => None,
        })
        .collect()
    };
    let counted =
        text(".w { counter-increment: n; display: contents } p::before { content: counter(n) }");
    assert_eq!(counted, "1a2b");
}

/// ページの地の色は、章の `html`・`body` のクラス・ID・`style` 属性に当たる指定でも決まる。
#[test]
fn the_page_ground_follows_the_chapter_root_elements() {
    let ground = |css: &str, html: &str| {
        let pages = pages_of(css, html, &settings());
        pages[0].background.map(|c| [c.r, c.g, c.b])
    };
    let chapter =
        |root: &str, body: &str| format!("<html{root}><body{body}><p>ab</p></body></html>");
    let css = ".dark { background: #000 } #night { background: #00f }";
    assert_eq!(
        ground(css, &chapter("", " class=\"dark\"")),
        Some([0, 0, 0])
    );
    assert_eq!(
        ground(css, &chapter(" id=\"night\"", "")),
        Some([0, 0, 255])
    );
    assert_eq!(
        ground(css, &chapter("", " style=\"background: #fff\"")),
        Some([255, 255, 255])
    );
    assert_eq!(ground(css, &chapter("", "")), None);
}

/// 表のセルの枠も、指定した線の種類で引く。
#[test]
fn table_cell_borders_keep_the_line_style() {
    let body = "<table><tr><td>ab</td></tr></table>";
    let count = |css: &str| rects(css, body).len();
    let solid = count("td { border: 1px solid }");
    assert_eq!(solid, 4);
    assert!(count("td { border: 1px dashed }") > solid);
    assert_eq!(count("td { border: 3px double }"), 8);
    assert_eq!(count("td { border: 1px }"), 0);
    // 枠を重ねる指定でも、同じ種類で引く。
    let collapse = "table { border-collapse: collapse }";
    assert!(count(&format!("{collapse} td {{ border: 1px dashed }}")) > solid);
    // 重ねる枠の角は、外側と内側の線がつながるように 6 つの升で塗る。
    assert_eq!(
        count(&format!("{collapse} td {{ border: 3px double }}")),
        8 + 4 * 6
    );
}

/// 表のセルの枠の色は、辺ごと。色を書かない辺は文字の色。
#[test]
fn table_cell_borders_take_each_sides_color() {
    let body = "<table><tr><td>ab</td></tr></table>";
    let css = "td { border: 1px solid #999; border-bottom: 2px solid }";
    let drawn = rects(css, body);
    assert_eq!(drawn.len(), 4);
    let grey = drawn
        .iter()
        .filter(|r| <[u8; 4]>::from(r.color) == [0x99, 0x99, 0x99, 255]);
    assert_eq!(grey.count(), 3);
}

/// `outline` も角の丸みに沿う。
#[test]
fn an_outline_follows_the_rounded_corners() {
    let body = "<div><p>ab</p></div>";
    let square = rects("div { outline: 2px solid }", body);
    assert!(square.iter().all(|r| r.effects().clip.is_none()));
    let rounded = rects("div { outline: 2px solid; border-radius: 10px }", body);
    let clipped: Vec<_> = rounded
        .iter()
        .filter(|r| r.effects().clip.is_some())
        .collect();
    assert_eq!(clipped.len(), 4);
    // 外側の半径は 12px。左上の角の外の弧より外に点は出ない。
    for (x, y) in clipped.into_iter().flat_map(corners) {
        if x < 50.0 && y < 50.0 {
            assert!((x - 50.0).hypot(y - 50.0) <= 12.01, "{x} {y}");
        }
    }
}

/// flex の項目の包みを `display: contents` にすると、中の要素がそれぞれ項目になる。
#[test]
fn display_contents_wrappers_are_not_flex_or_grid_items() {
    let places = |css: &str, body: &str| -> Vec<(char, i32, i32)> {
        pages(css, body)[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some((g.ch, g.x.round() as i32, g.y.round() as i32)),
                _ => None,
            })
            .collect()
    };
    let wrapped = "<div class=\"f\"><div class=\"w\"><p>a</p><p>b</p></div><p>c</p></div>";
    let flat = "<div class=\"f\"><p>a</p><p>b</p><p>c</p></div>";
    for display in ["flex", "grid"] {
        let css = format!(".f {{ display: {display} }} .w {{ display: contents }}");
        assert_eq!(places(&css, wrapped), places(&css, flat), "{display}");
    }
}

/// 表の行やセルに `display: contents` を指定しても、行と列の組み方と字は残る。
#[test]
fn display_contents_on_table_parts_keeps_the_text() {
    let body = "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>";
    for css in ["tr { display: contents }", "td { display: contents }"] {
        let text: String = pages(css, body)[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g.ch),
                _ => None,
            })
            .collect();
        assert_eq!(text, "abc", "{css}");
    }
}

/// 4 辺が同じ半透明の実線は 1 つの多角形で塗り、辺の色が違えば辺ごとに分ける。
#[test]
fn a_translucent_uniform_border_is_one_polygon() {
    let body = "<div><p>ab</p></div>";
    let one = rects(
        "div { border: 4px solid rgba(200,0,0,0.5); border-radius: 12px }",
        body,
    );
    assert_eq!(one.len(), 1);
    let square = rects("div { border: 4px solid rgba(200,0,0,0.5) }", body);
    assert_eq!(square.len(), 1);
    // 色の違う半透明の辺は、角と直線を分けず、辺ごとに 1 つの多角形にする。
    let mixed = rects(
        "div { border: 4px solid; border-color: rgba(200,0,0,0.5) rgba(0,120,0,0.5) \
         rgba(0,0,200,0.5) rgba(0,0,0,0.5); border-radius: 12px }",
        body,
    );
    assert_eq!(mixed.len(), 4);
}

/// 縦書きと右から左の箱の角、`overflow: hidden` の中の角の丸い枠も、箱の中に収まる。
#[test]
fn rounded_borders_hold_in_vertical_rtl_and_clipping_boxes() {
    for (css, body) in [
        (
            "div { border: 3px solid; border-radius: 10px; writing-mode: vertical-rl }",
            "<div><p>縦書き</p></div>",
        ),
        (
            "div { border: 3px solid; border-radius: 10px }",
            "<div dir=\"rtl\"><p>ab</p></div>",
        ),
        (
            "div { border: 3px solid; border-radius: 10px; overflow: hidden } p { border: 2px dashed; border-radius: 6px }",
            "<div><p>ab</p></div>",
        ),
    ] {
        let drawn = rects(css, body);
        assert!(drawn.len() >= 8, "{css}: {}", drawn.len());
        let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for (x, y) in drawn.iter().flat_map(corners) {
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
        // 版面（余白 40px の内側）に収まる。
        assert!(x0 >= 39.99 && x1 <= 560.01 && y0 >= 39.99 && y1 <= 760.01, "{css}: {x0} {x1} {y0} {y1}");
    }
}
