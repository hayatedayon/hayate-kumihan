//! 根の要素（`html`）に書いた規則が効き、`rem` が根の要素の字の大きさになることのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

const F: f32 = 20.0;

fn glyphs_in(html_tag: &str, css: &str, body: &str) -> Vec<GlyphPlacement> {
    let book = BookParts {
        vertical: false,
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html{html_tag}><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: F,
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g.clone()),
            _ => None,
        })
        .collect()
}

fn size_of(gs: &[GlyphPlacement], ch: char) -> f32 {
    gs.iter().find(|g| g.ch == ch).expect("glyph").font_size
}

fn color_of(gs: &[GlyphPlacement], ch: char) -> [u8; 4] {
    let c = gs.iter().find(|g| g.ch == ch).expect("glyph").color;
    [c.r, c.g, c.b, c.a]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn a_rule_for_html_reaches_the_text() {
    // 設定の字の大きさ 20 に、本の `html` の 16px（F÷16 を掛けて 20）と 24px（30）。
    let plain = glyphs_in("", "", "<p>ab</p>");
    assert!(close(size_of(&plain, 'a'), F));
    let big = glyphs_in("", "html { font-size: 24px }", "<p>ab</p>");
    assert!(close(size_of(&big, 'a'), 30.0), "{}", size_of(&big, 'a'));
}

#[test]
fn root_pseudo_class_matches_the_root_element() {
    let gs = glyphs_in("", ":root { font-size: 24px }", "<p>ab</p>");
    assert!(close(size_of(&gs, 'a'), 30.0), "{}", size_of(&gs, 'a'));
}

#[test]
fn html_rule_is_inherited_and_body_can_override() {
    let css = "html { color: #ff0000 } .o { color: #0000ff }";
    let gs = glyphs_in("", css, "<p>a</p><p class=\"o\">b</p>");
    assert_eq!(color_of(&gs, 'a'), [255, 0, 0, 255]);
    assert_eq!(color_of(&gs, 'b'), [0, 0, 255, 255]);
}

#[test]
fn rem_is_the_font_size_of_the_root_element() {
    // 根が 24px（30）のとき、`2rem` は 60。根に書かなければ設定の字の大きさ 20 の 2 倍。
    let css_root = "html { font-size: 24px } p { font-size: 2rem }";
    let gs = glyphs_in("", css_root, "<p>ab</p>");
    assert!(close(size_of(&gs, 'a'), 60.0), "{}", size_of(&gs, 'a'));
    let gs = glyphs_in("", "p { font-size: 2rem }", "<p>ab</p>");
    assert!(close(size_of(&gs, 'a'), 40.0));
    // 根の `%` と `em` は設定の字の大きさに対する値で、`body` の `em` は根の大きさに対する値。
    let gs = glyphs_in(
        "",
        "html { font-size: 50% } body { font-size: 2em }",
        "<p>ab</p>",
    );
    assert!(close(size_of(&gs, 'a'), 20.0), "{}", size_of(&gs, 'a'));
}

#[test]
fn selectors_see_the_root_element_as_an_ancestor() {
    let css = "html body p { color: #ff0000 } html > body > .c { color: #00ff00 } html.dark p.d { color: #0000ff }";
    let gs = glyphs_in(
        " class=\"dark\"",
        css,
        "<p>a</p><div class=\"c\">b</div><p class=\"d\">c</p>",
    );
    assert_eq!(color_of(&gs, 'a'), [255, 0, 0, 255]);
    assert_eq!(color_of(&gs, 'b'), [0, 255, 0, 255]);
    assert_eq!(color_of(&gs, 'c'), [0, 0, 255, 255]);
    // `html` に class が無ければ、`html.dark` の規則は合わない。
    let gs = glyphs_in("", css, "<p class=\"d\">c</p>");
    assert_eq!(color_of(&gs, 'c'), [255, 0, 0, 255]);
}

#[test]
fn html_style_attribute_applies() {
    let gs = glyphs_in(" style=\"font-size: 24px\"", "", "<p>ab</p>");
    assert!(close(size_of(&gs, 'a'), 30.0), "{}", size_of(&gs, 'a'));
}

#[test]
fn a_fragment_without_html_or_body_still_has_a_root() {
    // `html`・`body` を書かない断片でも、`html` の規則と `rem` が効く。
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: "<p>ab</p>".to_string().into(),
            linear: true,
            ..Default::default()
        }],
        css: "html { font-size: 24px } p { font-size: 1rem }".to_string(),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: F,
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let g = pages[0]
        .items
        .iter()
        .find_map(|i| match i {
            DisplayItem::Glyph(g) if g.ch == 'a' => Some(g.clone()),
            _ => None,
        })
        .unwrap();
    assert!(close(g.font_size, 30.0), "{}", g.font_size);
}

#[test]
fn percent_on_html_and_rem_in_a_book_compose() {
    // `html { font-size: 62.5% }` と `p { font-size: 1.4rem }` の本は、設定の字の大きさの 0.625 × 1.4 倍。
    let gs = glyphs_in(
        "",
        "html { font-size: 62.5% } p { font-size: 1.4rem }",
        "<p>ab</p>",
    );
    assert!(
        close(size_of(&gs, 'a'), F * 0.625 * 1.4),
        "{}",
        size_of(&gs, 'a')
    );
}

#[test]
fn text_directly_in_body_takes_the_rules_for_body() {
    let book = crate::book::BookParts {
        chapters: vec![crate::book::ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: "<html><head></head><body class=\"red\">ab<p>cd</p></body></html>"
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        css: ".red { color: #f00 }".to_string(),
        ..Default::default()
    }
    .into_book();
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages;
    let reds: String = pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if g.color.r == 255 && g.color.g == 0 => Some(g.ch),
            _ => None,
        })
        .collect();
    assert_eq!(reds, "abcd");
}
