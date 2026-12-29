//! 設定の字の大きさ（CSS の `medium`）に、本が絶対の長さで書いた字の大きさが比例することのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::css::{ComputedStyle, LineHeight, ResolveContext, StyleSheet};
use crate::html::ElemRef;

fn elem(tag: &str, class: Option<&str>, attrs: &[(&str, &str)]) -> ElemRef {
    let mut e = ElemRef::default();
    e.tag = tag.into();
    e.class = class.map(crate::html::Tag::from);
    e.set_attrs(
        attrs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    );
    e
}

/// 設定の字の大きさが `f` のとき（倍率は `f / 16`）の文脈。
fn ctx(f: f32) -> ResolveContext<'static> {
    ResolveContext {
        root_font_size: f,
        rem_font_size: f,
        page_width: 1200.0,
        page_height: 1600.0,
        font_size_cap: 1600.0,
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: f / 16.0,
        color_scheme: crate::ColorScheme::Light,
        match_work: None,
        media_answers: None,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    }
}

fn resolve(css: &str, path: Vec<ElemRef>, f: f32) -> ComputedStyle {
    StyleSheet::parse(css).resolve_path(&path, &ctx(f))
}

fn body_p(css: &str, f: f32) -> ComputedStyle {
    resolve(css, vec![elem("body", None, &[]), elem("p", None, &[])], f)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn absolute_font_sizes_follow_the_setting() {
    // 本の CSS: body は 12px、.c は本文の 1.5 倍、.b は 14pt、.a は large。
    let css = "body { font-size: 12px } .c { font-size: 1.5em } .b { font-size: 14pt } .a { font-size: large }";
    for (f, k) in [(21.0f32, 21.0f32 / 16.0), (42.0, 42.0 / 16.0)] {
        let body = |class: &str| {
            resolve(
                css,
                vec![elem("body", None, &[]), elem("p", Some(class), &[])],
                f,
            )
        };
        assert!(close(body("none").font_size, 12.0 * k), "F={f}");
        assert!(close(body("c").font_size, 18.0 * k), "F={f}");
        assert!(close(body("b").font_size, 14.0 * 96.0 / 72.0 * k), "F={f}");
        // large は設定の字の大きさ（medium）の 6/5。親の 12px には掛けない。
        assert!(close(body("a").font_size, f * 1.2), "F={f}");
        let nested = resolve(
            css,
            vec![
                elem("body", None, &[]),
                elem("div", Some("a"), &[]),
                elem("p", Some("a"), &[]),
            ],
            f,
        );
        assert!(close(nested.font_size, f * 1.2), "nested F={f}");
    }
}

#[test]
fn px_that_equal_medium_become_the_setting() {
    let style = body_p("p { font-size: 16px }", 21.0);
    assert!(close(style.font_size, 21.0));
    // 倍率 1 では今までどおり。
    let style = resolve(
        "p { font-size: 16px }",
        vec![elem("body", None, &[]), elem("p", None, &[])],
        16.0,
    );
    assert!(close(style.font_size, 16.0));
}

#[test]
fn em_and_percent_follow_the_parent_without_a_second_scale() {
    let css = "body { font-size: 20px } p { font-size: 1.5em } q { font-size: 50% }";
    let f = 21.0;
    let k = f / 16.0;
    let p = resolve(css, vec![elem("body", None, &[]), elem("p", None, &[])], f);
    assert!(close(p.font_size, 20.0 * k * 1.5));
    let q = resolve(css, vec![elem("body", None, &[]), elem("q", None, &[])], f);
    assert!(close(q.font_size, 20.0 * k * 0.5));
}

fn line_px(style: &ComputedStyle) -> f32 {
    match style.line_height {
        Some(LineHeight::Px(px)) => px,
        other => panic!("px の行送りではない: {other:?}"),
    }
}

#[test]
fn font_shorthand_scales_size_and_line_height() {
    let f = 21.0;
    let k = f / 16.0;
    let style = body_p("p { font: 12px/18px serif }", f);
    assert!(close(style.font_size, 12.0 * k));
    // 長さの行送りは px で持ち、字と同じ倍率が掛かる。
    assert!(close(line_px(&style), 18.0 * k));
    let style = body_p("p { font: bold large serif }", f);
    assert!(close(style.font_size, f * 1.2));
    assert_eq!(style.font_weight, 700);
}

#[test]
fn calc_scales_only_the_absolute_terms() {
    let f = 21.0;
    let k = f / 16.0;
    // 字の大きさ（親は本文の 21）。em は親の大きさ。
    let style = body_p("p { font-size: calc(12px + 1em) }", f);
    assert!(close(style.font_size, 12.0 * k + f));
    let style = body_p("p { font-size: 20px; text-indent: calc(10px + 2em) }", f);
    assert!(close(style.text_indent.unwrap(), 10.0 * k + 2.0 * 20.0 * k));
}

#[test]
fn rem_and_root_sizes_follow_the_setting() {
    // `rem` は今も設定の字の大きさ（根の大きさ）に対する倍で、倍率は掛からない。
    for f in [21.0f32, 42.0] {
        let style = resolve(
            "p { font-size: 1.4rem }",
            vec![
                elem("html", None, &[]),
                elem("body", None, &[]),
                elem("p", None, &[]),
            ],
            f,
        );
        assert!(close(style.font_size, f * 1.4), "F={f}");
        // 根の `%` は設定の字の大きさに対する割合のまま。
        let root = resolve(
            "html { font-size: 62.5% }",
            vec![elem("html", None, &[]), elem("body", None, &[])],
            f,
        );
        assert!(close(root.font_size, f * 0.625), "F={f}");
    }
    let style = resolve(
        "html { font-size: 10px }",
        vec![elem("html", None, &[]), elem("body", None, &[])],
        21.0,
    );
    assert!(close(style.font_size, 10.0 * 21.0 / 16.0));
}

#[test]
fn absolute_line_height_keeps_the_ratio_the_book_meant() {
    let f = 21.0;
    // 本文の字の大きさを書かず、行送りだけを 24px と書いた本。1.5 倍の行送りになる。
    let style = body_p("p { line-height: 24px }", f);
    assert!(close(line_px(&style) / style.font_size, 1.5));
}

#[test]
fn indent_and_spacing_follow_the_letter_size() {
    let f = 21.0;
    let k = f / 16.0;
    let style = body_p(
        "p { text-indent: 16px; letter-spacing: 1px; word-spacing: 2px }",
        f,
    );
    // 16px の字下げは 1 字（設定の字の大きさ）になる。
    assert!(close(style.text_indent.unwrap(), f));
    assert!(close(style.letter_spacing, k));
    assert!(close(style.word_spacing, 2.0 * k));
    // em の字下げは変わらない。
    let style = body_p("p { text-indent: 1em }", f);
    assert!(close(style.text_indent.unwrap(), f));
}

#[test]
fn lengths_that_are_not_attached_to_letters_do_not_scale() {
    let style = body_p(
        "p { margin-left: 10px; padding-top: 5px; width: 100px; border-style: solid; border-width: medium }",
        21.0,
    );
    assert!(close(style.margin_left, 10.0));
    assert!(close(style.padding_sides[0], 5.0));
    assert_eq!(style.width, Some(100.0));
    assert!(close(style.border_widths[0], 3.0));
}

#[test]
fn the_result_is_still_clamped_to_the_cap() {
    let style = body_p("p { font-size: 1000px }", 42.0);
    assert!(close(style.font_size, 1600.0));
    let style = body_p("p { font-size: 0px }", 21.0);
    assert!(close(style.font_size, 1.0));
}

#[test]
fn big_and_font_size_attribute_use_the_keywords() {
    let f = 21.0;
    let big = resolve("", vec![elem("body", None, &[]), elem("big", None, &[])], f);
    assert!(close(big.font_size, f * 1.2));
    let size = |v: &str| {
        resolve(
            "",
            vec![elem("body", None, &[]), elem("font", None, &[("size", v)])],
            f,
        )
        .font_size
    };
    assert!(close(size("1"), f * 0.75));
    assert!(close(size("3"), f));
    assert!(close(size("5"), f * 1.5));
    assert!(close(size("7"), f * 3.0));
    assert!(close(size("+1"), f * 1.2));
    assert!(close(size("-1"), f * 8.0 / 9.0));
    // 本の CSS は UA の指定に勝つ。
    let author = resolve(
        "font { font-size: 10px }",
        vec![
            elem("body", None, &[]),
            elem("font", None, &[("size", "5")]),
        ],
        f,
    );
    assert!(close(author.font_size, 10.0 * f / 16.0));
}

#[test]
fn smaller_and_larger_follow_the_parent() {
    let f = 21.0;
    let style = resolve(
        "div { font-size: 20px } p { font-size: smaller }",
        vec![
            elem("body", None, &[]),
            elem("div", None, &[]),
            elem("p", None, &[]),
        ],
        f,
    );
    assert!(close(style.font_size, 20.0 * f / 16.0 / 1.2));
}

/// 固定レイアウトの文字のページは、設定の字の大きさにかかわらず、宣言の大きさの中の 16px を基準に組む。
#[test]
fn fixed_layout_text_is_typeset_at_medium_of_the_declared_page() {
    use crate::book::FixedLayoutPage;
    use crate::display::DisplayItem;
    use crate::{Engine, LayoutSettings};
    let cell = |f: f32| {
        let book = BookParts {
            fixed_layout: true,
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: "<html><body><p>固定の本文です。</p></body></html>"
                    .to_string()
                    .into(),
                linear: true,
                ..Default::default()
            }],
            fixed_layout_pages: vec![FixedLayoutPage {
                has_more_than_image: false,
                reflowable: false,
                stretched: Default::default(),
                spine_index: 0,
                chapter_index: Some(0),
                href: "OEBPS/c.xhtml".to_string(),
                idref: None,
                linear: true,
                width: Some(600),
                height: Some(800),
                image: None,
                page_spread: None,
                text_map: None,
            }],
            ..Default::default()
        }
        .into_book();
        let settings = LayoutSettings {
            font_size: f,
            ..LayoutSettings::default()
        };
        let page = Engine::new()
            .session(book)
            .unwrap()
            .fixed_layout_single_page_typeset(0, 600.0, 800.0, &settings)
            .unwrap()
            .unwrap()
            .page;
        page.items
            .iter()
            .find_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g.cell_w),
                _ => None,
            })
            .expect("glyph")
    };
    let a = cell(21.0);
    assert!(close(a, 16.0), "cell {a}");
    assert!(close(cell(42.0), a));
}
