//! 画像の寄せ、一覧の印の後の空き、既定の字下げを付ける箱。

use crate::book::ChapterPart;
use crate::book::Inner;
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

fn page(body: &str, css: &str, vertical: bool) -> Page {
    let mut book = Inner {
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
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(100, 100)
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
        page_height: 600.0,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 最初の絵の、行の向きの (始まり, 終わり)。
fn picture(body: &str, css: &str, vertical: bool) -> (f32, f32) {
    page(body, css, vertical)
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(image) => Some(if vertical {
                (image.rect.y, image.rect.y + image.rect.height)
            } else {
                (image.rect.x, image.rect.x + image.rect.width)
            }),
            _ => None,
        })
        .expect("絵がある")
}

/// 字を順に並べた、行の向きの位置。
fn positions(body: &str, css: &str, vertical: bool) -> Vec<(char, f32, f32)> {
    page(body, css, vertical)
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some((
                g.ch,
                if vertical { g.y } else { g.x },
                if vertical { g.cell_h } else { g.cell_w },
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn a_picture_on_its_own_line_follows_text_align() {
    let img = "<img src=\"a.png\" alt=\"\"/>";
    for vertical in [false, true] {
        let (start, start_end) = picture(&format!("<p>{img}</p>"), "", vertical);
        let line = if vertical { 600.0 } else { 400.0 };
        let margin = start;
        for body in [
            format!("<p class=\"c\">{img}</p>"),
            format!("<div class=\"c\">{img}</div>"),
            format!("<figure class=\"c\">{img}<figcaption>図</figcaption></figure>"),
        ] {
            let (a, b) = picture(&body, ".c { text-align: center }", vertical);
            assert!(
                ((a - margin) - (line - margin - b)).abs() < 1.0,
                "{body} {a} {b}"
            );
        }
        let (a, b) = picture(
            &format!("<p>{img}</p>"),
            "p { text-align: right }",
            vertical,
        );
        assert!((b - (line - margin)).abs() < 1.0, "{a} {b}");
        // 塊の画像は `text-align` で動かない。
        let css = "p { text-align: center } img { display: block }";
        assert_eq!(
            picture(&format!("<p>{img}</p>"), css, vertical),
            (start, start_end)
        );
    }
}

#[test]
fn a_gap_follows_the_marker_of_a_horizontal_list() {
    for (body, css) in [
        ("<ol><li>あ</li></ol>", ""),
        ("<ul><li>あ</li></ul>", "ul { list-style-type: disc }"),
    ] {
        let mut shown = positions(body, css, false);
        shown.retain(|(ch, ..)| *ch != ' ');
        let [.., marker, text] = shown.as_slice() else {
            panic!("{shown:?}");
        };
        assert!(text.1 - (marker.1 + marker.2) > 3.0, "{shown:?}");
    }
    // 縦組みは今の見え方のまま。
    let shown = positions("<ul><li>あ</li></ul>", "ul { list-style-type: disc }", true);
    let [marker, text] = shown.as_slice() else {
        panic!("{shown:?}");
    };
    assert!((text.1 - (marker.1 + marker.2)).abs() < 1.0, "{shown:?}");
}

#[test]
fn a_picture_in_a_right_to_left_chapter_is_centered() {
    let css = "body { direction: rtl } p { text-align: center }";
    let (a, b) = picture("<p><img src=\"a.png\" alt=\"\"/></p>", css, false);
    let (start, _) = picture("<p><img src=\"a.png\" alt=\"\"/></p>", "", false);
    assert!(((a - start) - (400.0 - start - b)).abs() < 1.0, "{a} {b}");
}

#[test]
fn only_a_paragraph_is_indented_without_text_indent() {
    for vertical in [false, true] {
        let first = |body: &str, css: &str| positions(body, css, vertical)[0].1;
        let edge = first("<div>あ</div>", "div { text-indent: 0 }");
        for (body, css) in [
            ("<div>あ</div>", ""),
            ("<div><div>あ</div></div>", "div div { color: black }"),
            (
                "<div class=\"f\"><div>あ</div></div>",
                ".f { display: flex }",
            ),
            (
                "<div class=\"g\"><div>あ</div></div>",
                ".g { display: grid }",
            ),
        ] {
            assert_eq!(first(body, css), edge, "{body} {css}");
        }
        assert!(first("<p>あ</p>", "p { margin: 0 }") > edge + 5.0);
        // 寄せた段落には、本が書かなければ字下げを付けない。
        for align in ["center", "right"] {
            let css = format!("p {{ text-align: {align} }}");
            let none = format!("p {{ text-align: {align}; text-indent: 0 }}");
            let written = format!("p {{ text-align: {align}; text-indent: 2em }}");
            assert_eq!(
                first("<p>あ</p>", &css),
                first("<p>あ</p>", &none),
                "{align}"
            );
            // 末尾寄せの 1 行は、字下げを足しても末尾の位置が変わらない。
            if align == "center" {
                assert_ne!(first("<p>あ</p>", &written), first("<p>あ</p>", &none));
            }
        }
        assert!(first("<div>あ</div>", "div { text-indent: 2em }") > edge + 20.0);
    }
}

/// この crate が章の XHTML を作る形式でも、段落の 1 行目は 1 字下がる。
#[cfg(any(feature = "aozora", feature = "markup"))]
#[test]
fn a_paragraph_made_from_a_text_file_is_indented() {
    let long = "本".repeat(60);
    let mut sources = Vec::new();
    #[cfg(feature = "aozora")]
    sources.push((crate::Format::Aozora, format!("題\n著者\n\n{long}\n")));
    #[cfg(feature = "markup")]
    sources.push((crate::Format::Markdown, format!("{long}\n")));
    for (format, source) in sources {
        let book = crate::open_bytes(source.as_bytes(), format).unwrap();
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
            .unwrap()
            .families[0]
            .clone();
        let settings = LayoutSettings {
            font_family: family,
            page_width: 400.0,
            page_height: 600.0,
            ..LayoutSettings::default()
        };
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let body: Vec<(f32, f32)> = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == '本' => Some((g.x, g.y)),
                _ => None,
            })
            .collect();
        let first = body[0];
        // 組み方向は本の側が決める。行の向きの位置は、縦なら y、横なら x。
        let vertical = body[1].0 == first.0;
        let along = |g: &(f32, f32)| if vertical { g.1 } else { g.0 };
        let next_line = body
            .iter()
            .find(|g| {
                if vertical {
                    g.0 != first.0
                } else {
                    g.1 != first.1
                }
            })
            .unwrap();
        assert!(
            along(&first) > along(next_line) + 5.0,
            "{format:?} {first:?} {next_line:?}"
        );
    }
}
