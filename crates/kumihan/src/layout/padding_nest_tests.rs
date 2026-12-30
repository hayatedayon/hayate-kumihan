//! 入れ子の要素の、行の向きの `padding`。

use crate::book::{ChapterPart, Inner};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

fn page(body: &str, css: &str, vertical: bool, root: &str) -> Page {
    let book = Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html{root}><body>{body}</body></html>").into(),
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

/// `body` の背景はページの地で、箱に塗らないので、`body` の `padding` は自分の箱を持つ段落でも残る。
#[test]
fn the_padding_of_a_body_with_a_ground_colour_reaches_a_boxed_paragraph() {
    let css = "body { background: #fff; padding-left: 2em } .b { border: 1px solid }";
    let got = indents("<p>x</p><p class='b'>x</p>", css, false, "");
    assert!((got[0] - got[1]).abs() < 0.1, "{got:?}");
}

/// 枠か背景を持つ外側のリストでも、既定の余白は残る。
#[test]
fn the_default_space_of_a_list_with_a_background_is_kept() {
    let body = "<ul><li>x<ul><li>x</li></ul></li></ul>";
    let css = "ul { background: #f5f5f5 } li { padding-left: 2px }";
    let with = indents(body, css, false, "");
    let without = indents(body, "li { padding-left: 2px }", false, "");
    assert!(near(&with, &without), "{with:?} {without:?}");
    // 入れ子の段は、既定の 1em と項目の 2px。
    assert!(with[1] - with[0] > 1.0, "{with:?}");
}

#[test]
fn a_floated_list_keeps_the_default_space() {
    for (vertical, side) in [(false, "left"), (true, "top")] {
        let body = "<ul><li>x</li></ul>";
        let float = "ul { float: left }";
        let with = indents(body, float, vertical, "");
        let without = indents(
            body,
            &format!("{float} ul {{ padding-{side}: 0 }}"),
            vertical,
            "",
        );
        assert!(
            (with[0] - without[0] - 1.0).abs() < 0.05,
            "{vertical} {with:?} {without:?}"
        );
    }
}

/// 引用の既定の余白は、組む向きの行の頭に入る。
#[test]
fn the_default_space_of_a_quotation_follows_the_writing_direction() {
    for (vertical, root) in [(false, ""), (true, ""), (false, " dir='rtl'")] {
        // `indents` の助けの CSS は引用の `margin` を消すので、戻さずに組む。
        let page = page(
            "<div>x</div><blockquote>x</blockquote>",
            "div, blockquote { text-indent: 0 }",
            vertical,
            root,
        );
        let at: Vec<(f32, f32)> = page
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'x' => Some(match (vertical, root) {
                    (true, _) => (g.y, g.font_size),
                    (false, "") => (g.x, g.font_size),
                    _ => (-g.x, g.font_size),
                }),
                _ => None,
            })
            .collect();
        let ems = (at[1].0 - at[0].0) / at[0].1;
        assert!((ems - 1.0).abs() < 0.05, "{vertical} {root} {ems}");
    }
}

/// 縦組みの本が左右の `margin` を消しても、引用の行の頭（上）の余白は残る。
#[test]
fn a_vertical_book_that_clears_the_side_margins_keeps_the_space_of_a_quotation() {
    let page = page(
        "<div>x</div><blockquote>x</blockquote>",
        "div, blockquote { text-indent: 0 } blockquote { margin-left: 0; margin-right: 0 }",
        true,
        "",
    );
    let at: Vec<(f32, f32)> = page
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if g.ch == 'x' => Some((g.y, g.font_size)),
            _ => None,
        })
        .collect();
    let ems = (at[1].0 - at[0].0) / at[0].1;
    assert!((ems - 1.0).abs() < 0.05, "{ems}");
}
