//! `line-height` の値の読み方と継承。数は倍率のまま継ぎ、長さと % は宣言した要素で px にして
//! その px を継ぐ。`lh`・`rlh` は計算値を使う。

use std::sync::Arc;

use crate::css::{BoxAlign, ComputedStyle, LineHeight, ResolveContext, StyleSheet};
use crate::html::ElemRef;

fn ctx() -> ResolveContext<'static> {
    ResolveContext {
        root_font_size: 20.0,
        rem_font_size: 20.0,
        page_width: 600.0,
        page_height: 800.0,
        font_size_cap: 800.0,
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: 1.0,
        color_scheme: crate::ColorScheme::Light,
        match_work: None,
        media_answers: None,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    }
}

/// `html` から `tags` を順にたどった要素の計算値。
fn style_of(sheet: &StyleSheet, tags: &[&str]) -> ComputedStyle {
    let mut path = vec![ElemRef::bare("html")];
    path.extend(tags.iter().map(|t| ElemRef::bare(t)));
    let refs: Vec<&ElemRef> = path.iter().collect();
    sheet.resolve_path_refs(&refs, &ctx())
}

fn line_height(css: &str, tags: &[&str]) -> Option<LineHeight> {
    style_of(&StyleSheet::parse(css), tags).line_height
}

fn number(n: f32) -> Option<LineHeight> {
    Some(LineHeight::Number(n))
}

fn px(n: f32) -> Option<LineHeight> {
    Some(LineHeight::Px(n))
}

#[test]
fn a_number_is_inherited_as_a_number() {
    let css = "body { line-height: 1.5 } h1 { font-size: 2em }";
    assert_eq!(line_height(css, &["body"]), number(1.5));
    assert_eq!(line_height(css, &["body", "h1"]), number(1.5));
}

#[test]
fn a_length_and_a_percentage_are_inherited_as_pixels() {
    // 宣言した要素の字は 20px。子の字が 40px でも、継ぐのは宣言した所で決まった px。
    for (value, want) in [
        ("30px", 30.0),
        ("1.5em", 30.0),
        ("150%", 30.0),
        ("calc(1em + 4px)", 24.0),
    ] {
        let css = format!("body {{ line-height: {value} }} h1 {{ font-size: 2em }}");
        assert_eq!(line_height(&css, &["body"]), px(want), "{value}");
        assert_eq!(line_height(&css, &["body", "h1"]), px(want), "{value}");
    }
}

#[test]
fn a_length_in_em_is_computed_from_the_font_of_the_declaring_element() {
    let css = "h1 { font-size: 2em; line-height: 1.5em } h1 span { font-size: 0.5em }";
    assert_eq!(line_height(css, &["body", "h1"]), px(60.0));
    assert_eq!(line_height(css, &["body", "h1", "span"]), px(60.0));
}

#[test]
fn normal_drops_the_inherited_value() {
    let css = "body { line-height: 2 } p { line-height: normal }";
    assert_eq!(line_height(css, &["body", "p"]), None);
    assert_eq!(line_height(css, &["body", "p", "span"]), None);
    assert_eq!(line_height("p {}", &["body", "p"]), None);
}

#[test]
fn nested_elements_take_the_nearest_declaration() {
    let css = "body { line-height: 2 } div { line-height: 150% } p { line-height: 1.2 }";
    assert_eq!(line_height(css, &["body", "div"]), px(30.0));
    assert_eq!(line_height(css, &["body", "div", "ul"]), px(30.0));
    assert_eq!(line_height(css, &["body", "div", "p"]), number(1.2));
    assert_eq!(line_height(css, &["body", "div", "p", "em"]), number(1.2));
}

#[test]
fn inline_elements_keep_their_own_value() {
    let css = "body { line-height: 2 } sup { line-height: 0 } span { line-height: 3em }";
    assert_eq!(line_height(css, &["body", "p", "sup"]), number(0.0));
    assert_eq!(line_height(css, &["body", "p", "span"]), px(60.0));
}

#[test]
fn the_font_shorthand_reads_the_part_after_the_slash_the_same_way() {
    let css =
        "body { font: 20px/1.4 serif } p { font: 40px/30px serif } li { font: 40px/150% serif }";
    assert_eq!(line_height(css, &["body"]), number(1.4));
    assert_eq!(line_height(css, &["body", "p"]), px(30.0));
    assert_eq!(line_height(css, &["body", "li"]), px(60.0));
    assert_eq!(line_height(css, &["body", "p", "span"]), px(30.0));
}

#[test]
fn a_negative_value_is_ignored() {
    for bad in ["-1", "-10px", "-50%"] {
        let css = format!("p {{ line-height: 1.5; line-height: {bad} }}");
        assert_eq!(line_height(&css, &["body", "p"]), number(1.5), "{bad}");
    }
}

#[test]
fn wide_keywords_copy_the_computed_value() {
    let css = "body { line-height: 30px } p { line-height: 2 } \
               p.a { line-height: inherit } p.b { line-height: initial }";
    let sheet = StyleSheet::parse(css);
    let resolve = |class: &str| {
        let mut p = ElemRef::new("p");
        p.class = Some(class.into());
        let path = [ElemRef::bare("html"), ElemRef::bare("body"), p];
        let refs: Vec<&ElemRef> = path.iter().collect();
        sheet.resolve_path_refs(&refs, &ctx()).line_height
    };
    assert_eq!(resolve("a"), px(30.0));
    assert_eq!(resolve("b"), None);
}

#[test]
fn a_user_stylesheet_follows_the_cascade_order() {
    let with_user = |user: &str| {
        let sheet = StyleSheet::parse("p { line-height: 2 }")
            .with_user(Some(Arc::new(StyleSheet::parse_user(user))));
        style_of(&sheet, &["body", "p"]).line_height
    };
    assert_eq!(with_user("p { line-height: 30px }"), number(2.0));
    assert_eq!(with_user("p { line-height: 30px !important }"), px(30.0));
    assert_eq!(with_user("body { line-height: 30px }"), number(2.0));
}

/// `text-indent: 1lh` が何 px になるか。
fn lh(css: &str, tags: &[&str]) -> Option<f32> {
    style_of(&StyleSheet::parse(css), tags).text_indent
}

#[test]
fn lh_uses_the_computed_line_height_of_the_element() {
    assert_eq!(
        lh("p { line-height: 30px; text-indent: 1lh }", &["body", "p"]),
        Some(30.0)
    );
    assert_eq!(
        lh(
            "body { line-height: 30px } p { font-size: 2em; text-indent: 1lh }",
            &["body", "p"]
        ),
        Some(30.0)
    );
    assert_eq!(
        lh(
            "body { line-height: 2 } p { font-size: 2em; text-indent: 1lh }",
            &["body", "p"]
        ),
        Some(80.0)
    );
    assert_eq!(
        lh(
            "p { font: 20px/40px serif; text-indent: 1lh }",
            &["body", "p"]
        ),
        Some(40.0)
    );
    // 指定が無いときは、今までどおり組版の既定の倍率。
    assert_eq!(lh("p { text-indent: 1lh }", &["body", "p"]), Some(36.0));
}

#[test]
fn rlh_uses_the_computed_line_height_of_the_root() {
    let css = "html { line-height: 40px } p { font-size: 2em; text-indent: 1rlh }";
    assert_eq!(lh(css, &["body", "p"]), Some(40.0));
    let css = "html { font-size: 30px; line-height: 2 } p { text-indent: 1rlh }";
    assert_eq!(lh(css, &["body", "p"]), Some(60.0));
}

#[test]
fn an_absolute_length_follows_the_font_size_of_the_settings() {
    // 設定の字が 2 倍なら、本が px で書いた行の高さも 2 倍になる。em と数は字に付くので同じ。
    let sheet = StyleSheet::parse("p { line-height: 24px } h1 { line-height: 1.5 }");
    let mut larger = ctx();
    larger.abs_scale = 2.0;
    let of = |tag: &str, ctx: &ResolveContext| {
        let path = [
            ElemRef::bare("html"),
            ElemRef::bare("body"),
            ElemRef::bare(tag),
        ];
        let refs: Vec<&ElemRef> = path.iter().collect();
        sheet.resolve_path_refs(&refs, ctx).line_height
    };
    assert_eq!(of("p", &ctx()), px(24.0));
    assert_eq!(of("p", &larger), px(48.0));
    assert_eq!(of("h1", &larger), number(1.5));
}

/// 横組みで 2 行を組んだときの、行の間隔。
fn line_step(css: &str) -> f32 {
    let book = crate::book::BookParts {
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: "<html><body><p>あ<br/>い</p></body></html>"
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_book();
    let settings = crate::LayoutSettings {
        font_size: 20.0,
        ..crate::LayoutSettings::default()
    };
    let page = crate::Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    let y: Vec<f32> = page
        .items
        .iter()
        .filter_map(|i| match i {
            crate::display::DisplayItem::Glyph(g) => Some(g.y),
            _ => None,
        })
        .collect();
    y[1] - y[0]
}

#[test]
fn the_page_pitch_follows_the_pixels_the_body_inherits() {
    // html の字は 20px なので 150% は 30px。body の字が 10px でも、継ぐのは 30px。
    let css = "html { line-height: 150% } body { font-size: 0.5em }";
    assert!((line_step(css) - 30.0).abs() < 0.01, "{}", line_step(css));
    // 数は倍率のまま継ぐので、body の字に掛かる。
    let css = "html { line-height: 1.5 } body { font-size: 0.5em }";
    assert!((line_step(css) - 15.0).abs() < 0.01, "{}", line_step(css));
}

#[test]
fn lh_in_the_font_size_means_the_line_height_of_the_parent() {
    let sheet =
        StyleSheet::parse("body { font-size: 20px; line-height: 30px } p { font-size: 2lh }");
    assert_eq!(style_of(&sheet, &["body", "p"]).font_size, 60.0);
}

#[test]
fn lh_in_line_height_itself_means_the_parents_line_height() {
    // 祖先に指定が無いときの親の行の高さは、組版の既定の倍率 × 親の字。
    let css = "body { font-size: 20px } p { line-height: 2lh; text-indent: 1lh }";
    assert_eq!(line_height(css, &["body", "p"]), px(72.0));
    assert_eq!(lh(css, &["body", "p"]), Some(72.0));
    let css = "body { font-size: 20px } p { font: 20px/2lh serif; text-indent: 1lh }";
    assert_eq!(lh(css, &["body", "p"]), Some(72.0));
    let css = "body { line-height: 30px } p { line-height: 2lh; text-indent: 1lh }";
    assert_eq!(line_height(css, &["body", "p"]), px(60.0));
    assert_eq!(lh(css, &["body", "p"]), Some(60.0));
}

#[test]
fn lh_of_an_element_that_says_normal_is_the_default_again() {
    let css = "body { line-height: 3 } p { line-height: normal; text-indent: 1lh }";
    assert_eq!(lh(css, &["body", "p"]), Some(36.0));
}

#[test]
fn lh_that_comes_from_an_ancestors_style_attribute_uses_the_elements_own_line_height() {
    // シートの値に `lh` が無くても、祖先の `style` の変数から届く。
    let sheet = StyleSheet::parse("p { line-height: var(--tall); text-indent: var(--one) }");
    let mut body = ElemRef::bare("body");
    body.set_style(Some("--tall: 30px; --one: 1lh".into()));
    let path = [ElemRef::bare("html"), body, ElemRef::bare("p")];
    let refs: Vec<&ElemRef> = path.iter().collect();
    assert_eq!(
        sheet.resolve_path_refs(&refs, &ctx()).text_indent,
        Some(30.0)
    );
}

#[test]
fn a_calculation_below_zero_is_zero() {
    let css = "p { line-height: 2; line-height: calc(-1em) }";
    assert_eq!(line_height(css, &["body", "p"]), px(0.0));
}

#[test]
fn a_number_that_is_not_finite_keeps_the_earlier_value() {
    for value in ["inf", "infinity", "NaN"] {
        let css = format!("p {{ line-height: 2; line-height: {value} }}");
        assert_eq!(line_height(&css, &["body", "p"]), number(2.0), "{value}");
    }
}

#[test]
fn a_huge_length_stops_at_ten_times_the_font_size() {
    assert_eq!(
        line_height("p { line-height: 9000px }", &["body", "p"]),
        px(200.0)
    );
}

#[test]
fn vertical_align_keeps_middle_top_and_bottom() {
    let align = |css: &str, tags: &[&str]| {
        let style = style_of(&StyleSheet::parse(css), tags);
        (style.box_align(), style.baseline_shift)
    };
    for (value, expected) in [
        ("middle", BoxAlign::Middle),
        ("top", BoxAlign::Top),
        ("bottom", BoxAlign::Bottom),
        ("baseline", BoxAlign::Baseline),
        ("text-top", BoxAlign::Baseline),
    ] {
        let css = format!("p {{ vertical-align: {value} }}");
        assert_eq!(align(&css, &["body", "p"]), (expected, 0.0), "{value}");
    }
    // 子は継がない。後の指定は前のキーワードを消す。
    let css = "p { vertical-align: top }";
    assert_eq!(align(css, &["body", "p", "span"]).0, BoxAlign::Baseline);
    let css = "p { vertical-align: middle; vertical-align: super }";
    let (keyword, shift) = align(css, &["body", "p"]);
    assert_eq!(keyword, BoxAlign::Baseline);
    assert!(shift > 0.0);
    let css = "p { vertical-align: middle } span { vertical-align: inherit }";
    assert_eq!(align(css, &["body", "p", "span"]).0, BoxAlign::Middle);
}
