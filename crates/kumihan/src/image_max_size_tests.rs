//! 画像の `min-*` と `max-*` のテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 1 ページ目の画像の大きさ。版面は 200×200px、画像は 40×20px。
fn sizes(css: &str, body: &str) -> Vec<(f32, f32)> {
    sizes_in(css, body, false)
}

fn sizes_in(css: &str, body: &str, vertical: bool) -> Vec<(f32, f32)> {
    let mut book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: format!("p {{ margin: 0; text-indent: 0 }} {css}"),
        ..Default::default()
    };
    let mut png = Vec::new();
    image::RgbImage::new(40, 20)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    book.images.insert("OEBPS/a.png".to_string(), png.into());
    let settings = LayoutSettings {
        page_width: 300.0,
        page_height: 300.0,
        margin: Some(50.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let page = Engine::new()
        .session(book.into_book())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some((i.rect.width.round(), i.rect.height.round())),
            _ => None,
        })
        .collect()
}

#[test]
fn an_image_is_cut_at_its_maximum_size() {
    let block = "<p><img src=\"a.png\"/></p>";
    let in_text = "<p>あ<img src=\"a.png\"/></p>";
    for body in [block, in_text] {
        for (css, expected) in [
            ("img { max-width: 10px }", (10.0, 5.0)),
            ("img { max-height: 10px }", (20.0, 10.0)),
            ("img { width: 100px; max-width: 30px }", (30.0, 15.0)),
            ("img { height: 100px; max-height: 30px }", (60.0, 30.0)),
            ("img { width: 30px; max-height: 5px }", (30.0, 5.0)),
            (
                "img { width: 30px; height: 30px; max-width: 10px }",
                (10.0, 30.0),
            ),
            ("img { max-width: 500px }", (40.0, 20.0)),
        ] {
            assert_eq!(sizes(css, body), [expected], "{css} {body}");
        }
        // HTML の属性の大きさは、比を保って縮める。
        let body = body.replace("<img ", "<img width=\"40\" height=\"20\" ");
        assert_eq!(
            sizes("img { max-width: 10px }", &body),
            [(10.0, 5.0)],
            "{body}"
        );
    }
}

#[test]
fn a_maximum_width_percentage_is_taken_from_the_containing_box() {
    let body = "<div class=\"o\"><p><img src=\"a.png\"/></p></div>";
    let css = ".o { margin: 0 80px } img { max-width: 50% }";
    assert_eq!(sizes(css, body), [(20.0, 10.0)]);
}

#[test]
fn a_minimum_size_enlarges_an_image_and_wins_over_the_maximum() {
    for body in [
        "<p><img src=\"a.png\"/></p>",
        "<p>あ<img src=\"a.png\"/></p>",
    ] {
        for (css, expected) in [
            ("img { min-width: 80px }", (80.0, 40.0)),
            ("img { min-height: 40px }", (80.0, 40.0)),
            ("img { width: 10px; min-width: 30px }", (30.0, 15.0)),
            ("img { max-width: 10px; min-width: 20px }", (20.0, 10.0)),
            (
                "img { width: 30px; height: 30px; min-height: 50px }",
                (30.0, 50.0),
            ),
        ] {
            assert_eq!(sizes(css, body), [expected], "{css} {body}");
        }
    }
    let body = "<div class=\"o\"><p><img src=\"a.png\"/></p></div>";
    let css = ".o { margin: 0 80px } img { min-width: 200% }";
    assert_eq!(sizes(css, body), [(80.0, 40.0)]);
}

#[test]
fn a_maximum_size_applies_in_every_place_an_image_is_put() {
    let block = "<p><img src=\"a.png\"/></p>";
    let cases = [
        ("<table><tr><td><img src=\"a.png\"/></td></tr></table>", ""),
        (
            "<p><img class=\"f\" src=\"a.png\"/>ああああ</p>",
            ".f { float: left }",
        ),
    ];
    for (body, extra) in cases {
        let css = format!("{extra} img {{ max-width: 10px }}");
        assert_eq!(sizes(&css, body), [(10.0, 5.0)], "{body}");
    }
    for (css, expected) in [
        ("img { max-width: 0 }", vec![(0.0, 0.0)]),
        ("img { max-height: 5% }", vec![(30.0, 15.0)]),
        (
            "img { width: 30px; aspect-ratio: 1; max-height: 10px }",
            vec![(30.0, 10.0)],
        ),
        (
            "img { width: 30px; height: 30px; object-fit: contain; max-width: 10px }",
            vec![(10.0, 5.0)],
        ),
    ] {
        assert_eq!(sizes(css, block), expected, "{css}");
    }
    let attributes = "<p><img width=\"40\" height=\"20\" src=\"a.png\"/></p>";
    assert_eq!(
        sizes("img { max-height: 10px }", attributes),
        [(20.0, 10.0)]
    );
    // 縦組みでも、物理の幅と高さを切る。
    for css in ["img { max-width: 10px }", "img { max-height: 5px }"] {
        assert_eq!(sizes_in(css, block, true), [(10.0, 5.0)], "{css}");
    }
    assert_eq!(
        sizes_in("img { max-width: 5% }", block, true),
        sizes_in("img { max-width: 15px }", block, true),
    );
}

/// 大きさや上限が 0 でも、上下限が大きくても、画像の大きさは有限になる。
#[test]
fn an_image_size_stays_finite_with_zero_and_large_limits() {
    let zero = "<p><img width=\"0\" src=\"a.png\"/></p>";
    assert_eq!(sizes("img { min-width: 30px }", zero), [(30.0, 15.0)]);
    let plain = "<p><img src=\"a.png\"/></p>";
    let css = "img { max-width: 0; min-height: 10px }";
    assert_eq!(sizes(css, plain), [(0.0, 10.0)]);
    let css = "img { max-height: 0; min-width: 10px }";
    assert_eq!(sizes(css, plain), [(10.0, 0.0)]);
    let bodies = [
        plain,
        zero,
        "<p><img height=\"0\" src=\"a.png\"/></p>",
        "<p><img width=\"0\" height=\"0\" src=\"a.png\"/></p>",
        "<p>あ<img width=\"0\" src=\"a.png\"/></p>",
    ];
    let given = [
        "",
        "width: 0;",
        "height: 0;",
        "width: 0; height: 0;",
        "width: 20px;",
    ];
    let limits = [
        "max-width: 0",
        "max-height: 0",
        "min-width: 100000px",
        "min-height: 100000px",
        "max-width: 0; min-height: 10px",
        "max-height: 0; min-width: 100000px",
        "max-width: 0; max-height: 0",
    ];
    for body in bodies {
        for given in given {
            for limit in limits {
                let css = format!("img {{ {given} {limit} }}");
                for (w, h) in sizes(&css, body) {
                    assert!(w.is_finite() && h.is_finite(), "{css} {body}: {w} {h}");
                }
            }
        }
    }
}
