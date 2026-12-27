//! 入れ子の要素の、行の向きの `padding`。

use crate::book::{ChapterPart, Inner};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

fn page(body: &str, css: &str, vertical: bool, root: &str) -> Page {
    let book = Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html{root}><body>{body}</body></html>"),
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

/// 先頭の `div` の `x` から見た、残りの `x` の行の始まりの側へのずれ（字の大きさの倍数）。
fn indents(body: &str, css: &str, vertical: bool, root: &str) -> Vec<f32> {
    let rtl = !root.is_empty() && !vertical;
    let css =
        format!("li, div, p, blockquote {{ list-style: none; text-indent: 0; margin: 0 }} {css}");
    let page = page(&format!("<div>x</div>{body}"), &css, vertical, root);
    let at: Vec<(f32, f32)> = page
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if g.ch == 'x' => Some((
                if vertical {
                    g.y
                } else if rtl {
                    -g.x
                } else {
                    g.x
                },
                g.font_size,
            )),
            _ => None,
        })
        .collect();
    let (first, size) = at[0];
    at[1..].iter().map(|(at, _)| (at - first) / size).collect()
}

fn near(got: &[f32], want: &[f32]) -> bool {
    got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.05)
}

#[test]
fn the_paddings_of_nested_elements_add_up() {
    let lists = "<ul><li>x<ul><li>x<ul><li>x</li></ul></li></ul></li></ul>";
    let blocks =
        "<div class='p'><p>x</p><div class='p'><p>x</p><div class='p'><p>x</p></div></div></div>";
    for (vertical, root, side) in [
        (false, "", "left"),
        (true, "", "top"),
        (false, " dir='rtl'", "right"),
    ] {
        let css = format!("ul, .p {{ padding-{side}: 2em }}");
        for body in [lists, blocks] {
            let got = indents(body, &css, vertical, root);
            assert!(
                near(&got, &[2.0, 4.0, 6.0]),
                "{vertical} {root} {body} {got:?}"
            );
        }
    }
}

#[test]
fn a_padded_element_around_a_boxed_one_keeps_its_space() {
    // 内側の要素が箱の余白を持つとき、外の余白も足し合わさる。
    let body = "<div class='p'><div class='b'><p>x</p></div></div>";
    let css = ".p { padding-left: 2em } .b { border: 1px solid; padding-left: 1em }";
    let got = indents(body, css, false, "");
    // 枠の太さの分だけ、3 字より少し内側になる。
    assert!((got[0] - 3.0).abs() < 0.1, "{got:?}");
}
