//! 行の方向の `margin` と `padding`（物理の辺と論理の辺、右から左の章、入れ子）。

use crate::book::ChapterPart;
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 行の始まりの側と終わりの側の位置。横組みは左右、縦組みは上下。
fn lines(body: &str, css: &str, vertical: bool) -> Vec<(f32, f32)> {
    let book = crate::book::Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let settings = LayoutSettings {
        font_family: family,
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(20.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    let pages = session.layout_chapter(0, &settings).unwrap().pages;
    let mut lines: Vec<(i32, f32, f32)> = Vec::new();
    for item in &pages[0].items {
        let DisplayItem::Glyph(g) = item else {
            continue;
        };
        let (a, b, k) = if vertical {
            (g.y, g.y + g.cell_h, g.x as i32)
        } else {
            (g.x, g.x + g.cell_w, g.y as i32)
        };
        match lines.iter_mut().find(|l| (l.0 - k).abs() < 4) {
            Some(l) => (l.1, l.2) = (l.1.min(a), l.2.max(b)),
            None => lines.push((k, a, b)),
        }
    }
    lines.into_iter().map(|(_, a, b)| (a, b)).collect()
}

fn long() -> String {
    "<p>".to_string() + &"あ".repeat(60) + "</p>"
}

/// 行の始まりと終わりの側の物理の辺の名前。
fn sides(vertical: bool) -> (&'static str, &'static str) {
    if vertical {
        ("top", "bottom")
    } else {
        ("left", "right")
    }
}

#[test]
fn a_physical_margin_is_the_same_as_the_logical_one() {
    let p = long();
    for vertical in [false, true] {
        let (start, end) = sides(vertical);
        for (physical, logical) in [
            (format!("margin-{start}: 40px"), "margin-inline-start: 40px"),
            (format!("margin-{end}: 40px"), "margin-inline-end: 40px"),
            (
                format!("padding-{start}: 40px"),
                "padding-inline-start: 40px",
            ),
            (format!("padding-{end}: 40px"), "padding-inline-end: 40px"),
        ] {
            let physical = lines(&p, &format!("p {{ {physical} }}"), vertical);
            let written = lines(&p, &format!("p {{ {logical} }}"), vertical);
            assert_eq!(physical, written, "{vertical} {logical}");
            assert_ne!(physical, lines(&p, "", vertical), "{vertical} {logical}");
        }
    }
}

#[test]
fn a_start_margin_moves_the_start_and_an_end_margin_the_end() {
    let p = long();
    for vertical in [false, true] {
        let (start, end) = sides(vertical);
        let plain = lines(&p, "", vertical);
        let moved = lines(&p, &format!("p {{ margin-{start}: 40px }}"), vertical);
        assert_eq!(moved[1].0, plain[1].0 + 40.0, "{vertical}");
        let short = lines(&p, &format!("p {{ margin-{end}: 80px }}"), vertical);
        assert_eq!(short[1].0, plain[1].0, "{vertical}");
        assert!(short[1].1 <= plain[1].1 - 80.0, "{vertical} {short:?}");
    }
}

#[test]
fn a_margin_shorthand_with_auto_keeps_its_places() {
    let p = long();
    let plain = lines(&p, "", false);
    let written = lines(&p, "p { margin: 0 auto 0 40px }", false);
    assert_eq!(written[1].0, plain[1].0 + 40.0);
    assert_eq!(written, lines(&p, "p { margin: 0 0 0 40px }", false));
    assert_eq!(
        lines(&p, "p { margin: 0 10% }", false)[1].0,
        plain[1].0 + 36.0
    );
}

#[test]
fn a_padding_shorthand_is_counted_once() {
    let p = long();
    for vertical in [false, true] {
        let (start, _) = sides(vertical);
        let shorthand = if vertical {
            "p { padding: 40px 0 0 0 }"
        } else {
            "p { padding: 0 0 0 40px }"
        };
        assert_eq!(
            lines(&p, shorthand, vertical),
            lines(&p, &format!("p {{ padding-{start}: 40px }}"), vertical),
            "{vertical}"
        );
    }
}

#[test]
fn margins_of_the_elements_around_add_up() {
    let body = format!("<div><div>{}</div></div>", long());
    for vertical in [false, true] {
        let (start, _) = sides(vertical);
        let plain = lines(&body, "", vertical);
        let nested = lines(&body, &format!("div {{ margin-{start}: 20px }}"), vertical);
        assert_eq!(nested[1].0, plain[1].0 + 40.0, "{vertical}");
        let pulled = lines(
            &body,
            &format!("div {{ margin-{start}: 40px }} p {{ margin-{start}: -40px }}"),
            vertical,
        );
        assert_eq!(pulled[1].0, plain[1].0 + 40.0, "{vertical}");
    }
}

#[test]
fn a_quotation_is_indented_by_the_default_style() {
    let body = format!("<blockquote>{}</blockquote>", long());
    let plain = lines(&long(), "", false);
    let quoted = lines(&body, "", false);
    assert_eq!(quoted[1].0, plain[1].0 + 20.0);
    assert!(quoted[1].1 <= plain[1].1 - 20.0);
}

#[test]
fn in_right_to_left_text_the_start_side_is_the_right() {
    let body = format!("<p dir=\"rtl\">{}</p>", "あ".repeat(60));
    for (logical, physical) in [
        ("margin-inline-start: 40px", "margin-right: 40px"),
        ("padding-inline-start: 40px", "padding-right: 40px"),
        ("margin-inline-end: 40px", "margin-left: 40px"),
        ("margin-inline: 40px 0", "margin-right: 40px"),
        ("padding-inline: 0 40px", "padding-left: 40px"),
    ] {
        assert_eq!(
            lines(&body, &format!("p {{ {logical} }}"), false),
            lines(&body, &format!("p {{ {physical} }}"), false),
            "{logical}"
        );
    }
    let plain = lines(&body, "", false);
    let moved = lines(&body, "p { margin-inline-start: 40px }", false);
    assert!(moved[1].1 <= plain[1].1 - 40.0, "{moved:?} {plain:?}");
}

/// 100 × 50 の絵を 1 枚置いた章の、絵の (x, y, 幅, 高さ)。ページは 400 × 400、余白は 20。
fn picture(css: &str, vertical: bool, rtl: bool) -> (f32, f32, f32, f32) {
    let dir = if rtl { " dir=\"rtl\"" } else { "" };
    let mut book = crate::book::Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html{dir}><body><p><img src=\"a.png\"/></p></body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(100, 50)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    book.insert_image("a.png", png.into_inner());
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let settings = LayoutSettings {
        font_family: family,
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(20.0),
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    session.layout_chapter(0, &settings).unwrap().pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(i) => Some((i.rect.x, i.rect.y, i.rect.width, i.rect.height)),
            _ => None,
        })
        .expect("絵がある")
}

#[test]
fn auto_margins_place_a_block_picture() {
    for vertical in [false, true] {
        let (start, end) = sides(vertical);
        // 行の向きの (始まり, 長さ)。
        let along = |css: &str, rtl: bool| {
            let (x, y, w, h) = picture(css, vertical, rtl);
            if vertical {
                (y, h)
            } else {
                (x, w)
            }
        };
        for rtl in [false, true] {
            let block = "img { display: block }";
            let (at, len) = along(block, rtl);
            // 本文の行の向きの長さは 360。
            let spare = 360.0 - len;
            // 右から左の横組みは、指定の無い塊の絵を右に置く。`auto` は左からの位置で決まる。
            let start_at = if rtl && !vertical { at - spare } else { at };
            let centered = format!("{block} img {{ margin-{start}: auto; margin-{end}: auto }}");
            assert_eq!(
                along(&centered, rtl).0,
                start_at + spare / 2.0,
                "{vertical} {rtl}"
            );
            assert_eq!(
                along(&format!("{block} img {{ margin: auto }}"), rtl).0,
                start_at + spare / 2.0,
                "{vertical} {rtl}"
            );
            assert_eq!(
                along(&format!("{block} img {{ margin-{start}: auto }}"), rtl).0,
                start_at + spare,
                "{vertical} {rtl}"
            );
            assert_eq!(
                along(&format!("{block} img {{ margin-{end}: auto }}"), rtl).0,
                start_at,
                "{vertical} {rtl}"
            );
            // 後の指定が勝つ。
            assert_eq!(
                along(&format!("{centered} img {{ margin: 0 }}"), rtl).0,
                at,
                "{vertical} {rtl}"
            );
        }
    }
}
