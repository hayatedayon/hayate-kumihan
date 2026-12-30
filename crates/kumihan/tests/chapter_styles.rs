//! 章が `<head>` などで指定するスタイルシートを、本文と同じ区切り方で探すことを確かめる。
//! 本は、テストの中で小さく作る。
#![cfg(feature = "epub")]
mod items;
use items::{flat, Flat};
mod common;

use common::*;
use hayate_kumihan::Engine;

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
const HIDE: &str = "p { display: none }";
const BODY: &str = "<p>本文の字です</p>";

/// `head` と `body` の章と、段落を隠す `hide.css` を置いた本を組んだときの、字の数。
fn glyphs(tag: &str, head: &str, body: &str) -> usize {
    // `hide.css` は manifest に載せない。載せると本全体の CSS になり、章が指定を読み落としても
    // 段落が隠れてしまう。
    let epub = epub_bytes(
        "t",
        &[EpubItem {
            id: "c1",
            href: "c1.xhtml",
            media: "application/xhtml+xml",
        }],
        &["c1"],
        &[
            ("c1.xhtml", xhtml(head, body).into_bytes()),
            ("hide.css", HIDE.as_bytes().to_vec()),
        ],
    );
    let file = TempBook::new(tag, "epub", &epub);
    let book = hayate_kumihan::open(&file.0).unwrap();
    // 組む機械の字体に頼らないように、テスト用の字体だけで組む。
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = small_settings();
    settings.font_family = font.families[0].clone();
    let pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages
        .iter()
        .flat_map(flat)
        .filter(|i| matches!(i, Flat::Glyph(_)))
        .count()
}

#[test]
fn a_quote_in_a_comment_does_not_hide_the_stylesheets_after_it() {
    let comment = "<!-- Publisher's sheet -->";
    let style = format!("{comment}<style>{HIDE}</style>");
    let link = format!(r#"{comment}<link rel="stylesheet" href="hide.css"/>"#);
    assert_eq!(glyphs("style-after-quote", &style, BODY), 0);
    assert_eq!(glyphs("link-after-quote", &link, BODY), 0);
}

#[test]
fn a_style_element_in_a_comment_or_script_is_not_a_stylesheet() {
    let in_comment = format!("<!-- a > <style>{HIDE}</style> -->");
    assert_eq!(glyphs("style-in-comment", &in_comment, BODY), 6);
    let in_script = format!(r#"<script>var s = "<style>{HIDE}</style>";</script>{BODY}"#);
    assert_eq!(glyphs("style-in-script", "", &in_script), 6);
}

#[test]
fn a_style_element_and_a_cdata_wrapper_still_apply() {
    let plain = format!("<style>{HIDE}</style>");
    let wrapped = format!("<style><![CDATA[{HIDE}]]></style>");
    assert_eq!(glyphs("style-plain", &plain, BODY), 0);
    assert_eq!(glyphs("style-cdata", &wrapped, BODY), 0);
}

#[test]
fn the_media_of_a_style_element_is_evaluated() {
    let print = format!(r#"<style media="print">{HIDE}</style>"#);
    let screen = format!(r#"<style media="screen">{HIDE}</style>"#);
    assert_eq!(glyphs("style-print", &print, BODY), 6);
    assert_eq!(glyphs("style-screen", &screen, BODY), 0);
}

#[test]
fn a_stylesheet_of_another_type_is_not_read() {
    for (name, type_attr, shown) in [
        ("css", r#" type="text/css""#, 0),
        ("css-params", r#" type="Text/CSS; charset=utf-8""#, 0),
        ("empty", r#" type="""#, 0),
        (
            "other",
            r#" type="application/vnd.adobe-page-template+xml""#,
            6,
        ),
    ] {
        let style = format!("<style{type_attr}>{HIDE}</style>");
        let link = format!(r#"<link rel="stylesheet" href="hide.css"{type_attr}/>"#);
        let tag = format!("style-type-{name}");
        assert_eq!(glyphs(&tag, &style, BODY), shown, "{style}");
        let tag = format!("link-type-{name}");
        assert_eq!(glyphs(&tag, &link, BODY), shown, "{link}");
    }
}

#[test]
fn a_stylesheet_in_a_part_that_is_not_read_does_not_apply() {
    let style = format!("<style>{HIDE}</style>");
    let template = format!("<template>{style}</template>{BODY}");
    assert_eq!(glyphs("style-in-template", "", &template), 6);
    let switch = |case: &str, default: &str| {
        format!(
            r#"<epub:switch xmlns:epub="http://www.idpf.org/2007/ops"><epub:case required-namespace="http://www.w3.org/1999/xhtml">{case}</epub:case><epub:default>{default}</epub:default></epub:switch>{BODY}"#
        )
    };
    assert_eq!(glyphs("style-in-unchosen", "", &switch("", &style)), 6);
    assert_eq!(glyphs("style-in-chosen", "", &switch(&style, "")), 0);
}

#[test]
fn a_prefixed_style_element_reads_a_cdata_section() {
    let style = format!("<svg:style><![CDATA[{HIDE}]]></svg:style>");
    assert_eq!(glyphs("svg-style-cdata", &style, BODY), 0);
    // 閉じタグの無い指定の後ろも読む。
    let broken = r#"<svg:style><link rel="stylesheet" href="hide.css"/>"#;
    assert_eq!(glyphs("svg-style-unclosed", broken, BODY), 0);
}
