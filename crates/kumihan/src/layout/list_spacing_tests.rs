//! リストと定義の、既定の行の始まりの側の余白。

use crate::book::{ChapterPart, Inner};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings, WritingMode};

fn page(body: &str, css: &str, vertical: bool, root: &str, forced: Option<WritingMode>) -> Page {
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
        writing_mode: forced,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0)
}

/// `n` 番目の `x` の行の始まりの側の位置（横組みは左端、縦組みは上端、右から左は右端の符号を
/// 反転）と、字の大きさ。字はどれも同じなので、右端は左端と同じ幅だけ離れる。
fn start(page: &Page, n: usize, vertical: bool, rtl: bool) -> (f32, f32) {
    page.items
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
        .nth(n)
        .expect("字がある")
}

/// `n` 番目の `x` が、先頭の `div` の `x` より、行の始まりの側へ何字分下がっているか。
fn indent_ems(body: &str, css: &str, vertical: bool, root: &str, n: usize) -> f32 {
    let page = page(&format!("<div>x</div>{body}"), css, vertical, root, None);
    let rtl = !root.is_empty() && !vertical;
    let (first, size) = start(&page, 0, vertical, rtl);
    (start(&page, n, vertical, rtl).0 - first) / size
}

const PLAIN: &str = "li, dt, dd, div { list-style: none; text-indent: 0 }";

#[test]
fn lists_and_definitions_start_away_from_the_edge() {
    for (vertical, root) in [(false, ""), (true, ""), (false, " dir='rtl'")] {
        for tag in ["ul", "ol", "menu", "dir"] {
            let body = format!("<{tag}><li>x<{tag}><li>x</li></{tag}></li></{tag}>");
            let at = |n| indent_ems(&body, PLAIN, vertical, root, n);
            assert!((at(1) - 1.0).abs() < 0.05, "{vertical} {root} {tag}");
            assert!((at(2) - 2.0).abs() < 0.05, "{vertical} {root} {tag}");
        }
        let body = "<dl><dt>x</dt><dd>x</dd></dl>";
        let at = |n| indent_ems(body, PLAIN, vertical, root, n);
        assert!(at(1).abs() < 0.05, "{vertical} {root}");
        assert!((at(2) - 2.0).abs() < 0.05, "{vertical} {root}");
    }
}

#[test]
fn a_list_without_markers_keeps_the_space() {
    let body = "<ul><li>x</li></ul>";
    for vertical in [false, true] {
        let css = "ul { list-style: none } li { list-style: none }";
        assert!((indent_ems(body, css, vertical, "", 1) - 1.0).abs() < 0.05);
    }
}

#[test]
fn the_book_can_take_the_space_away() {
    let body = "<ul><li>x</li></ul><dl><dd>x</dd></dl>";
    for css in [
        "ul { padding: 0 } dd { margin: 0 }",
        "ul { padding-left: 0 } dd { margin-left: 0 }",
        "* { margin: 0; padding: 0 }",
    ] {
        let css = format!("{PLAIN} {css}");
        for n in [1, 2] {
            assert!(
                indent_ems(body, &css, false, "", n).abs() < 0.05,
                "{css} {n}"
            );
        }
    }
    // 縦組みの行の始まりは上。
    let css = format!("{PLAIN} ul {{ padding-top: 0 }} dd {{ margin-top: 0 }}");
    for n in [1, 2] {
        assert!(indent_ems(body, &css, true, "", n).abs() < 0.05, "{n}");
    }
}

#[test]
fn a_list_in_the_contents_keeps_the_space() {
    let nav = "<nav epub:type='toc'><ol><li><a href='c.xhtml'>x</a></li></ol></nav>";
    assert!((indent_ems(nav, PLAIN, false, "", 1) - 1.0).abs() < 0.05);
}

#[test]
fn the_default_space_makes_no_box() {
    // 箱を作らないので、引用の枠は内側のリストに奪われない。
    let body = "<blockquote><ul><li>x</li></ul></blockquote>";
    let css = format!("{PLAIN} blockquote {{ margin: 0; border: 1px solid }}");
    let rects = |css: &str| {
        page(body, css, false, "", None)
            .items
            .iter()
            .filter(|item| matches!(item, DisplayItem::Rect(_)))
            .count()
    };
    assert_eq!(rects(&css), rects(&format!("{css} ul {{ padding: 0 }}")));
}

#[test]
fn the_book_s_own_one_em_starts_at_the_same_place() {
    let body = "<ul><li>x<ul><li>x</li></ul></li></ul>";
    for (vertical, root, side) in [
        (false, "", "left"),
        (true, "", "top"),
        (false, " dir='rtl'", "right"),
    ] {
        let own = format!("{PLAIN} ul {{ padding-{side}: 1em }}");
        for n in [1, 2] {
            let got = indent_ems(body, &own, vertical, root, n);
            let want = indent_ems(body, PLAIN, vertical, root, n);
            assert!(
                (got - want).abs() < 0.05,
                "{vertical} {root} {n} {got} {want}"
            );
        }
    }
}

/// 本の向きを設定で変えたときも、余白は組む向きの行の始まりの側に入る。
#[test]
fn a_changed_writing_direction_keeps_the_space_on_the_start_side() {
    let body = "<div>x</div><ul><li>x<ul><li>x</li></ul></li></ul><dl><dt>x</dt><dd>x</dd></dl>";
    for book_vertical in [false, true] {
        let forced = if book_vertical {
            WritingMode::Horizontal
        } else {
            WritingMode::Vertical
        };
        let page = page(body, PLAIN, book_vertical, "", Some(forced));
        let vertical = !book_vertical;
        let (first, size) = start(&page, 0, vertical, false);
        let at = |n| (start(&page, n, vertical, false).0 - first) / size;
        for (n, want) in [(1, 1.0), (2, 2.0), (3, 0.0), (4, 2.0)] {
            assert!((at(n) - want).abs() < 0.05, "{book_vertical} {n} {}", at(n));
        }
    }
}

/// 浮かせたリストの横に箱が並ぶときも、既定の余白の分で項目の行が割れない。
#[test]
fn a_floated_list_beside_a_box_keeps_its_item_on_one_line() {
    let css =
        format!("{PLAIN} ul {{ float: left }} .o {{ overflow: hidden }} p {{ text-indent: 0 }}");
    for vertical in [false, true] {
        let page = page(
            "<ul><li>xxxx</li></ul><div class='o'><p>y</p></div>",
            &css,
            vertical,
            "",
            None,
        );
        let at = |ch: char| -> Vec<(f32, f32)> {
            page.items
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == ch => {
                        Some(if vertical { (g.y, g.x) } else { (g.x, g.y) })
                    }
                    _ => None,
                })
                .collect()
        };
        let item = at('x');
        assert!(
            item.iter().all(|(_, line)| (line - item[0].1).abs() < 0.5),
            "{vertical} {item:?}"
        );
        // 箱はリストの横に並ぶ。
        assert!(
            at('y')[0].0 > item[3].0,
            "{vertical} {item:?} {:?}",
            at('y')
        );
    }
}
