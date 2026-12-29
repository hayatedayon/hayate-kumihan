//! 塊の画像の、行の向きの `margin`。

use crate::book::{ChapterPart, Inner};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

/// 100 × 100 の絵を 1 枚置いた章の、絵の行の向きの位置（横組みは x、縦組みは y）。
fn at(css: &str, vertical: bool, rtl: bool) -> f32 {
    let dir = if rtl { " dir=\"rtl\"" } else { "" };
    at_body(
        &format!("<html><body{dir}><p><img src=\"a.png\"/></p></body></html>"),
        css,
        vertical,
    )
}

/// `xhtml` の章の、最初の絵の行の向きの位置。
fn at_body(xhtml: &str, css: &str, vertical: bool) -> f32 {
    let mut book = Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: xhtml.to_string().into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("img {{ display: block }} {css}"),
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
        font_size: 20.0,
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
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(i) => Some(if vertical { i.rect.y } else { i.rect.x }),
            _ => None,
        })
        .expect("絵がある")
}

/// (行の始まりの端, 絵を置いて余る長さ)。
fn room(vertical: bool) -> (f32, f32) {
    let start = at("", vertical, false);
    let middle = at(
        "img { margin-left: auto; margin-right: auto }",
        false,
        false,
    );
    let spare = if vertical {
        at("img { margin-top: auto; margin-bottom: auto }", true, false) - start
    } else {
        middle - start
    } * 2.0;
    (start, spare)
}

#[test]
fn a_block_image_keeps_the_margin_at_the_start_of_the_line() {
    let (start, spare) = room(false);
    let close = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(close(
        at("img { margin-left: 40px }", false, false),
        start + 40.0
    ));
    assert!(close(
        at("img { margin-left: 2em }", false, false),
        start + 40.0
    ));
    assert!(close(
        at("img { margin-left: 10% }", false, false),
        start + (spare + 100.0) * 0.1
    ));
    assert!(close(
        at("img { margin: 0 0 0 40px }", false, false),
        start + 40.0
    ));
    // 行の終わりの側の余白は、始まりに寄せた絵を動かさない。
    assert!(close(at("img { margin-right: 40px }", false, false), start));
    assert!(close(
        at(
            "img { margin-left: auto; margin-right: 40px }",
            false,
            false
        ),
        start + spare - 40.0
    ));
    assert!(close(
        at(
            "img { margin-left: 40px; margin-right: auto }",
            false,
            false
        ),
        start + 40.0
    ));
    // 余りより大きい余白は、ページの中で止め、負の値は 0 にする。
    assert!(close(
        at("img { margin-left: 1000px }", false, false),
        start + spare
    ));
    assert!(close(at("img { margin-left: -40px }", false, false), start));
    let (top, _) = room(true);
    assert!(close(
        at("img { margin-top: 40px }", true, false),
        top + 40.0
    ));
    assert!(close(at("img { margin-bottom: 40px }", true, false), top));
}

#[test]
fn a_block_image_in_a_right_to_left_chapter_starts_at_the_right() {
    let (start, spare) = room(false);
    let close = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(close(at("", false, true), start + spare));
    assert!(close(
        at("img { margin-right: 40px }", false, true),
        start + spare - 40.0
    ));
    assert!(close(
        at("img { margin-left: 40px }", false, true),
        start + spare
    ));
    assert!(close(at("img { margin-right: auto }", false, true), start));
    assert!(close(
        at("img { margin-left: auto; margin-right: auto }", false, true),
        start + spare / 2.0
    ));
    // 縦組みは、右から左の章でも、上から始める。
    let (top, _) = room(true);
    assert!(close(at("", true, true), top));
}

#[test]
fn a_block_image_follows_the_dir_of_the_root_element() {
    let (start, spare) = room(false);
    let image = "<html dir=\"rtl\"><body><p><img src=\"a.png\"/></p></body></html>";
    assert!((at_body(image, "", false) - (start + spare)).abs() < 0.01);
}
