//! 行内の要素の `vertical-align` のずれは、中の要素にも残る。

use crate::book::{ChapterPart, Inner};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

/// 1 ページ目。
fn page(body: &str, css: &str, vertical: bool) -> Page {
    let book = Inner {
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
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0)
}

/// `x` から見た `1` の、行を送る向きの位置（横組みは y、縦組みは x）と、`1` の字の大きさ。
/// 行の高さが変わっても同じ値になる。
fn one(body: &str, css: &str, vertical: bool) -> (f32, f32) {
    let page = page(body, css, vertical);
    let glyph = |ch: char| {
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == ch => {
                    Some((if vertical { g.x } else { g.y }, g.font_size))
                }
                _ => None,
            })
            .expect("字がある")
    };
    let (at, size) = glyph('1');
    (at - glyph('x').0, size)
}

#[test]
fn an_element_inside_a_superscript_is_raised_with_it() {
    for vertical in [false, true] {
        let raised = one("<p>x<sup>1</sup></p>", "", vertical);
        for body in [
            "<p>x<a href='#n'><sup>1</sup></a></p>",
            "<p>x<sup><a href='#n'>1</a></sup></p>",
            "<p>x<sup><span>1</span></sup></p>",
        ] {
            assert_eq!(one(body, "", vertical), raised, "{vertical} {body}");
        }
        let lowered = one("<p>x<sub>1</sub></p>", "", vertical);
        assert_eq!(
            one("<p>x<sub><i>1</i></sub></p>", "", vertical),
            lowered,
            "{vertical}"
        );
        assert_ne!(raised.0, lowered.0, "{vertical}");
    }
}

#[test]
fn the_shifts_of_nested_elements_add_up() {
    let css = "span.u { vertical-align: 5px } span.d { vertical-align: -3px }";
    for vertical in [false, true] {
        let at = |body: &str| one(body, css, vertical).0;
        let plain = at("<p>x<span>1</span></p>");
        let up = at("<p>x<span class='u'>1</span></p>") - plain;
        assert_ne!(up, 0.0);
        let twice = at("<p>x<span class='u'><span class='u'>1</span></span></p>") - plain;
        assert!((twice - 2.0 * up).abs() < 0.01, "{vertical} {twice} {up}");
        let back = at("<p>x<span class='u'><span class='d'>1</span></span></p>") - plain;
        let down = at("<p>x<span class='d'>1</span></p>") - plain;
        assert!((back - (up + down)).abs() < 0.01, "{vertical} {back}");
        // 上付きの中の上付きと下付き。字の大きさをそろえて、ずれだけを比べる。
        let same = "sup, sub { font-size: 1em }";
        let at = |body: &str| one(body, same, vertical).0;
        let up = at("<p>x<sup>1</sup></p>") - plain;
        let down = at("<p>x<sub>1</sub></p>") - plain;
        let sup_sup = at("<p>x<sup><sup>1</sup></sup></p>") - plain;
        let sup_sub = at("<p>x<sup><sub>1</sub></sup></p>") - plain;
        assert!(
            (sup_sup - 2.0 * up).abs() < 0.01,
            "{vertical} {sup_sup} {up}"
        );
        assert!((sup_sub - (up + down)).abs() < 0.01, "{vertical} {sup_sub}");
    }
}

#[test]
fn a_top_or_a_block_starts_over() {
    let css = "span.u { vertical-align: 5px } span.t { vertical-align: top }";
    for vertical in [false, true] {
        let at = |body: &str| one(body, css, vertical).0;
        let plain = at("<p>x<span>1</span></p>");
        assert_eq!(
            at("<p>x<span class='u'><span class='t'>1</span></span></p>"),
            plain,
            "{vertical}"
        );
        // 塊の `vertical-align` は、中の行内の要素に足さない。
        assert_eq!(
            at("<div><span class='u'><div>x<span>1</span></div></span></div>"),
            plain,
            "{vertical}"
        );
    }
}

#[test]
fn the_underline_moves_with_the_character() {
    let css = "sup { font-size: 1em } span.n { text-decoration: underline }";
    for vertical in [false, true] {
        // 下線は、上げた行内の中の行内の字についていく。
        let line = |body: &str| {
            let page = page(body, css, vertical);
            let at = page
                .items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Rect(r) => Some(if vertical { r.rect.x } else { r.rect.y }),
                    _ => None,
                })
                .expect("下線がある");
            let glyph = page
                .items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == '1' => Some(if vertical { g.x } else { g.y }),
                    _ => None,
                })
                .expect("字がある");
            at - glyph
        };
        let flat = line("<p>x<span class='n'>1</span></p>");
        let raised = line("<p>x<sup><span class='n'>1</span></sup></p>");
        assert!((raised - flat).abs() < 0.01, "{vertical} {raised} {flat}");
    }
}

#[test]
fn an_inherited_vertical_align_is_the_parents_own_amount() {
    let css = "span.u { vertical-align: 5px } span.i { vertical-align: inherit }";
    for vertical in [false, true] {
        let at = |body: &str| one(body, css, vertical).0;
        assert_eq!(
            at("<p>x<span class='u'><span class='i'>1</span></span></p>"),
            at("<p>x<span class='u'><span class='u'>1</span></span></p>"),
            "{vertical}"
        );
        // 深く重ねても、ずれは根の字の大きさの 3 倍で止まる。
        let deep = |n: usize| {
            let body = format!(
                "<p>x{}1{}</p>",
                "<span class='u'>".repeat(n),
                "</span>".repeat(n)
            );
            at(&body)
        };
        assert_eq!(deep(40), deep(60), "{vertical}");
    }
}

#[test]
fn an_inline_image_is_raised_with_its_parent() {
    let css = "span.u { vertical-align: 5px } img.u { vertical-align: 5px } img { width: 8px; height: 8px }";
    for vertical in [false, true] {
        // `x` から見た絵の、行を送る向きの位置。
        let at = |body: &str| {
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
            image::RgbaImage::new(8, 8)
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
                ..LayoutSettings::default()
            };
            let mut session = engine.session(book).unwrap();
            let page = session
                .layout_chapter(0, &settings)
                .unwrap()
                .pages
                .remove(0);
            let picture = page
                .items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Image(i) => Some(if vertical { i.rect.x } else { i.rect.y }),
                    _ => None,
                })
                .expect("絵がある");
            let x = page
                .items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == 'x' => Some(if vertical { g.x } else { g.y }),
                    _ => None,
                })
                .expect("x がある");
            picture - x
        };
        let plain = at("<p>x<img src='a.png'/></p>");
        let own = at("<p>x<img class='u' src='a.png'/></p>") - plain;
        assert_ne!(own, 0.0);
        let inherited = at("<p>x<span class='u'><img src='a.png'/></span></p>") - plain;
        assert!(
            (inherited - own).abs() < 0.01,
            "{vertical} {inherited} {own}"
        );
        let both = at("<p>x<span class='u'><img class='u' src='a.png'/></span></p>") - plain;
        assert!((both - 2.0 * own).abs() < 0.01, "{vertical} {both}");
        let mark = at("<p>x<sup><a href='#n'><img src='a.png'/></a></sup></p>") - plain;
        assert!(mark * own > 0.0, "{vertical} {mark}");
    }
}

#[test]
fn a_formula_is_raised_with_its_parent() {
    let css = "sup.n, sub.n { vertical-align: baseline }";
    // 3 つめは、縦組みで横倒しになる長さの式。
    for mn in ["1", "123456"] {
        for vertical in [false, true] {
            let at = |body: &str| one(body, css, vertical).0;
            for tag in ["sup", "sub"] {
                // 同じ字の大きさの字が受ける上げ下げ。
                let shift = at(&format!("<p>x<{tag}>1</{tag}></p>"))
                    - at(&format!("<p>x<{tag} class='n'>1</{tag}></p>"));
                assert_ne!(shift, 0.0);
                for (open, close) in [("", ""), ("<span>", "</span>")] {
                    let formula = |class: &str| {
                        at(&format!(
                            "<p>x<{tag}{class}>{open}<math><mn>{mn}</mn></math>{close}</{tag}></p>"
                        ))
                    };
                    let moved = formula("") - formula(" class='n'");
                    assert!(
                        (moved - shift).abs() < 0.01,
                        "{vertical} {tag} {open} {mn} {moved} {shift}"
                    );
                }
            }
        }
    }
}
