//! `inherit`・`initial`・`unset`・`revert` が CSS の決まりどおりに効くことのテスト。

use crate::css::{ComputedStyle, ResolveContext, StyleSheet};
use crate::html::ElemRef;

const F: f32 = 20.0;

fn elem(tag: &str, class: Option<&str>) -> ElemRef {
    let mut e = ElemRef::default();
    e.tag = tag.into();
    e.class = class.map(crate::html::Tag::from);
    e
}

fn ctx() -> ResolveContext<'static> {
    ResolveContext {
        root_font_size: F,
        rem_font_size: F,
        page_width: 1200.0,
        page_height: 1600.0,
        font_size_cap: 1600.0,
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: F / 16.0,
        color_scheme: crate::ColorScheme::Light,
        match_work: None,
        media_answers: None,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    }
}

/// `body > div > p`（`p` の class は `c`）のスタイル。
fn p_in_div(css: &str, c: Option<&str>) -> ComputedStyle {
    StyleSheet::parse(css).resolve_path(
        &[elem("body", None), elem("div", None), elem("p", c)],
        &ctx(),
    )
}

#[test]
fn the_wide_keywords_work_for_the_mask_and_its_mode() {
    let css = "div { mask: url(a.png) luminance } p { mask: inherit }";
    assert!(p_in_div(css, None).mask_luminance);
    let css = "div { mask-mode: luminance } p { mask-mode: inherit }";
    assert!(p_in_div(css, None).mask_luminance);
    let css = "p { mask-mode: luminance; mask-mode: initial }";
    assert!(!p_in_div(css, None).mask_luminance);
    let css = "p { mask: url(a.png) luminance; mask: unset }";
    assert!(!p_in_div(css, None).mask_luminance);
}

#[test]
fn inherit_takes_the_parents_value_even_for_properties_that_do_not_inherit() {
    let css = "div { background-color: #0000ff; width: 100px; margin-left: 30px; border-top-width: 3px; border-top-style: solid } \
               p { background-color: inherit; width: inherit; margin: inherit; border-top: inherit }";
    let p = p_in_div(css, None);
    assert_eq!(p.background_color, Some([0, 0, 255, 255]));
    assert_eq!(p.width, Some(100.0));
    assert_eq!(p.margin_left, 30.0);
    assert_eq!(p.border_widths[0], 3.0);
    let none = p_in_div("div { background-color: #0000ff; width: 100px }", None);
    assert_eq!(none.background_color, None);
    assert_eq!(none.width, None);
}

#[test]
fn inherit_beats_an_earlier_declaration_and_loses_to_a_later_one() {
    let css = "div { color: #ff0000 } p { color: #00ff00; color: inherit } p.x { color: inherit; color: #0000ff }";
    assert_eq!(p_in_div(css, None).color, [255, 0, 0, 255]);
    assert_eq!(p_in_div(css, Some("x")).color, [0, 0, 255, 255]);
}

#[test]
fn font_size_inherit_initial_and_unset() {
    let css = "body { font-size: 16px } div { font-size: 24px } p { font-size: 50px } \
               .i { font-size: inherit } .n { font-size: initial } .u { font-size: unset }";
    let k = F / 16.0;
    assert!((p_in_div(css, Some("i")).font_size - 24.0 * k).abs() < 0.01);
    // `initial` は `medium`（設定の字の大きさ）。
    assert!((p_in_div(css, Some("n")).font_size - F).abs() < 0.01);
    // 字の大きさは継ぐので `unset` は `inherit`。
    assert!((p_in_div(css, Some("u")).font_size - 24.0 * k).abs() < 0.01);
    // `em` は `inherit` した大きさに対して解く。
    let css = "div { font-size: 30px } p { font-size: inherit; text-indent: 2em }";
    let p = p_in_div(css, None);
    assert!((p.text_indent.unwrap() - 2.0 * 30.0 * k).abs() < 0.01);
}

#[test]
fn initial_is_the_initial_value_not_the_parents() {
    let css = "body { color: #ff0000; font-weight: bold; font-style: italic } \
               div { text-indent: 2em; background-color: #0000ff } \
               p { color: initial; font-weight: initial; font-style: initial; text-indent: initial; background-color: initial }";
    let p = p_in_div(css, None);
    assert_eq!(p.color, [0, 0, 0, 255]);
    assert!(!p.color_set);
    assert_eq!(p.font_weight, 400);
    assert!(!p.italic);
    assert_eq!(p.text_indent, Some(0.0));
    assert_eq!(p.background_color, None);
}

#[test]
fn unset_inherits_inherited_properties_and_resets_the_others() {
    let css = "div { color: #ff0000; background-color: #0000ff; text-align: end } \
               p { color: #00ff00; background-color: #00ff00; text-align: center; \
                   color: unset; background-color: unset; text-align: unset }";
    let p = p_in_div(css, None);
    assert_eq!(p.color, [255, 0, 0, 255]);
    assert_eq!(p.background_color, None);
    assert_eq!(p.text_align, crate::css::TextAlign::End);
}

#[test]
fn font_shorthand_with_inherit() {
    let css = "div { font-weight: bold; font-style: italic; font-size: 30px } p { font-weight: normal; font: inherit }";
    let p = p_in_div(css, None);
    assert_eq!(p.font_weight, 700);
    assert!(p.italic);
    assert!((p.font_size - 30.0 * F / 16.0).abs() < 0.01);
}

#[test]
fn revert_goes_back_to_the_user_agent_value() {
    // UA は `a { color: #0645ad }`。本の規則を `revert` で取り消すと UA の色になる。
    let sheet = StyleSheet::parse("a { color: #ff0000 } a.x { color: revert }");
    let path = |c| [elem("body", None), elem("a", c)];
    let a = sheet.resolve_path(&path(None), &ctx());
    assert_eq!(a.color, [255, 0, 0, 255]);
    let x = sheet.resolve_path(&path(Some("x")), &ctx());
    assert_eq!(x.color, [0x06, 0x45, 0xad, 255]);
    // UA に宣言が無いプロパティの `revert` は `unset`（`color` は継ぐ）。
    let css = "div { color: #ff0000 } p { color: #00ff00; color: revert }";
    assert_eq!(p_in_div(css, None).color, [255, 0, 0, 255]);
    // UA の `font-size`（`h1` の 1.5em）に戻る。
    let sheet = StyleSheet::parse("h1 { font-size: 40px } h1.x { font-size: revert }");
    let h1 = |c| sheet.resolve_path(&[elem("body", None), elem("h1", c)], &ctx());
    assert!((h1(None).font_size - 40.0 * F / 16.0).abs() < 0.01);
    assert!((h1(Some("x")).font_size - 1.5 * F).abs() < 0.01);
}

#[test]
fn a_child_keeps_the_face_that_from_font_was_declared_with() {
    let face = |s: &ComputedStyle| {
        s.from_font_face
            .as_ref()
            .and_then(|f| f.font_family.clone())
    };
    let css = "div { font-family: a; font-size-adjust: from-font } p { font-family: b }";
    assert_eq!(face(&p_in_div(css, None)).as_deref(), Some("a"));
    // 自分で指定した要素は、自分の字体で数にする。
    let own = format!("{css} p {{ font-size-adjust: from-font }}");
    assert_eq!(face(&p_in_div(&own, None)), None);
    // `inherit` は継ぐのと同じ。
    let kept = format!("{css} p {{ font-size-adjust: inherit }}");
    assert_eq!(face(&p_in_div(&kept, None)).as_deref(), Some("a"));
    let off = format!("{css} p {{ font-size-adjust: 0.5 }}");
    assert_eq!(face(&p_in_div(&off, None)), None);
}
