//! タグの属性を、名前の全体で、XML の書き方（`=` の前後の空白など）のとおりに読むことのテスト。
//! 本文の組み・リンク・章内の行き先・注・目次に出る形で確かめる。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, LinkTarget, Page};
use crate::{Engine, LayoutSettings};

fn chapter(body: &str) -> String {
    format!("<html><body>{body}</body></html>")
}

fn layout(body: &str, css: &str) -> Vec<Page> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: chapter(body).into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("p {{ text-indent: 0; margin: 0 }} {css}"),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 800.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// 組んだページの字（置いた順）。
fn text(body: &str, css: &str) -> String {
    layout(body, css)
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g.ch),
            _ => None,
        })
        .collect()
}

fn plain(body: &str) -> String {
    crate::book::chapter_plain_text(&ChapterPart {
        href: "OEBPS/c.xhtml".to_string(),
        xhtml: chapter(body).into(),
        linear: true,
        ..Default::default()
    })
}

fn link_targets(body: &str) -> Vec<String> {
    let mut out: Vec<String> = layout(body, "")
        .iter()
        .flat_map(|p| &p.links)
        .map(|l| match &l.target {
            LinkTarget::Internal { href, .. } => href.to_string(),
            LinkTarget::External { href, .. } => href.to_string(),
        })
        .collect();
    out.dedup();
    out
}

fn anchors(body: &str) -> Vec<String> {
    let (_, _, anchors) = crate::html::parse_blocks_for_layout(
        &chapter(body),
        "OEBPS/c.xhtml",
        Default::default(),
        false,
    );
    let mut ids: Vec<String> = anchors.into_keys().collect();
    ids.sort();
    ids
}

/// 表のセルの `colspan`（閉じタグの順）。
fn colspans(body: &str) -> Vec<u8> {
    let (blocks, elems, _) = crate::html::parse_blocks_for_layout(
        &chapter(body),
        "OEBPS/c.xhtml",
        Default::default(),
        false,
    );
    blocks
        .iter()
        .flat_map(|b| &b.inlines)
        .filter_map(|i| match i {
            crate::html::Inline::CellEnd { ctx, .. } => Some(elems.get(ctx.elem).colspan),
            _ => None,
        })
        .collect()
}

#[test]
fn a_longer_name_that_ends_in_the_name_is_another_attribute() {
    assert_eq!(anchors(r#"<p data-id="x">a</p>"#), Vec::<String>::new());
    assert_eq!(anchors(r#"<p data-id="x" id="real">a</p>"#), ["real"]);
    let hide = ".h { display: none }";
    assert_eq!(text(r#"<p data-class="h">残る</p>"#, hide), "残る");
    assert_eq!(text(r#"<p data-style="display:none">残る</p>"#, ""), "残る");
    assert_eq!(
        text("<p data-alt=\"x\">残る<img data-src=\"a.png\"/></p>", ""),
        "残る"
    );
    assert_eq!(
        link_targets(r#"<p><a data-href="y.xhtml">字</a></p>"#),
        Vec::<String>::new()
    );
    assert_eq!(
        colspans(r#"<table><tr><td data-colspan="2">a</td></tr></table>"#),
        [1]
    );
    assert_eq!(
        text(r#"<p><input data-type="hidden" value="値"/></p>"#, ""),
        "値"
    );
    assert_eq!(text(r#"<p><input data-value="値"/></p>"#, ""), "");
    assert_eq!(
        plain("<p><math data-alttext=\"z\"><mi>y</mi></math></p>"),
        "y"
    );
}

#[test]
fn a_name_inside_another_value_is_not_an_attribute() {
    assert_eq!(anchors(r#"<p title='id="t"'>a</p>"#), Vec::<String>::new());
    assert_eq!(anchors(r#"<p id='a' title='id="b"'>a</p>"#), ["a"]);
    assert_eq!(
        text(r#"<p title='class="h"'>残る</p>"#, ".h { display: none }"),
        "残る"
    );
    // `alttext` は `math` の開きタグのもので、中の要素のものは読まない。
    assert_eq!(plain(r#"<p><math><mi alttext="z">y</mi></math></p>"#), "y");
}

#[test]
fn white_space_around_the_equals_sign_is_allowed() {
    assert_eq!(
        anchors("<p id = \"s\">a</p><p id\n=\t'n'>b</p>"),
        ["n", "s"]
    );
    let hide = ".h { display: none }";
    assert_eq!(text("<p class = \"h\">消</p><p>残</p>", hide), "残");
    assert_eq!(
        text("<p style\r\n= \"display:none\">消</p><p>残</p>", ""),
        "残"
    );
    assert_eq!(
        link_targets("<p><a href\n=\n\"c.xhtml#y\">字</a></p>"),
        ["OEBPS/c.xhtml#y"]
    );
    assert_eq!(
        colspans("<table><tr><td colspan = \"2\">a</td></tr></table>"),
        [2]
    );
}

#[test]
fn the_first_value_of_an_attribute_is_read_whatever_the_quotes() {
    assert_eq!(anchors(r#"<p id='a' id="b">a</p>"#), ["a"]);
}

#[test]
fn names_ignore_ascii_case_and_values_may_be_unquoted() {
    let hide = ".h { display: none }";
    assert_eq!(text("<p CLASS=\"h\">消</p><p>残</p>", hide), "残");
    assert_eq!(text("<p class=h>消</p><p>残</p>", hide), "残");
    assert_eq!(
        link_targets("<p><a href=c.xhtml#y>字</a></p>"),
        ["OEBPS/c.xhtml#y"]
    );
}

#[test]
fn a_value_is_decoded_once() {
    assert_eq!(
        link_targets(r#"<p><a href="http://example.com/?a=&amp;amp;b">字</a></p>"#),
        ["http://example.com/?a=&amp;b"]
    );
}

#[cfg(feature = "epub")]
#[test]
fn a_value_in_the_table_of_contents_is_decoded_once() {
    let entries = crate::package::parse_nav_document(
        r#"<nav epub:type="toc"><ol><li><a href="c.xhtml?a=&amp;amp;b">章</a></li></ol></nav>"#,
    )
    .toc;
    assert_eq!(entries[0].1, "c.xhtml?a=&amp;b");
    let entries = crate::package::parse_ncx(
        r#"<navMap><navPoint><navLabel><text>章</text></navLabel><content src="c.xhtml?a=&amp;amp;b"/></navPoint></navMap>"#,
    );
    assert_eq!(entries[0].1, "c.xhtml?a=&amp;b");
}

#[test]
fn a_link_of_an_svg_style_is_still_a_link() {
    assert_eq!(
        link_targets(r#"<p><a xlink:href="c.xhtml#y">字</a></p>"#),
        ["OEBPS/c.xhtml#y"]
    );
}

#[test]
fn a_prefixed_name_is_another_attribute() {
    let footnotes = |body: &str| {
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: chapter(body).into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_book();
        crate::notes::footnotes(&book).unwrap().notes.len()
    };
    assert_eq!(
        footnotes(r#"<aside data-epub:type="footnote" id="n">注</aside>"#),
        0
    );
    assert_eq!(
        footnotes(r#"<aside epub:type = "footnote" id="n">注</aside>"#),
        1
    );
}

#[test]
fn a_switch_case_is_chosen_by_its_own_namespace_attribute() {
    assert_eq!(
        text(
            concat!(
                r#"<p><epub:switch><epub:case data-required-namespace="http://www.w3.org/2000/svg">a</epub:case>"#,
                "<epub:default>b</epub:default></epub:switch></p>"
            ),
            ""
        ),
        "b"
    );
}

#[test]
fn the_language_of_an_element_is_read_from_lang() {
    let hide = "[lang=en] { display: none }";
    assert_eq!(text("<p data-lang=\"en\">残る</p>", hide), "残る");
    assert_eq!(text("<p lang = \"en\">消</p><p>残</p>", hide), "残");
}

/// 画像の行き先（本文の順）。
fn image_sources(body: &str) -> Vec<String> {
    let (blocks, _, _) = crate::html::parse_blocks_for_layout(
        &chapter(body),
        "OEBPS/c.xhtml",
        Default::default(),
        false,
    );
    blocks
        .iter()
        .flat_map(|b| &b.inlines)
        .filter_map(|i| match i {
            crate::html::Inline::Image { src, .. } => Some(src.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_slash_that_closes_a_tag_is_not_part_of_an_unquoted_value() {
    assert_eq!(image_sources("<p><img src=a.png/></p>"), ["OEBPS/a.png"]);
    assert_eq!(anchors("<p>a</p><hr id=h/>"), ["h"]);
    // 要素の木も同じ値を持つので、CSS の属性の選択子も同じに当たる。
    let hide = "img[src=\"a.png\"] { display: none }";
    let pages = layout("<p><img src=a.png/></p>", hide);
    assert!(!pages
        .iter()
        .flat_map(|p| &p.items)
        .any(|i| matches!(i, DisplayItem::Image(_))));
    // 途中の `/` と、後ろに空白がある `/` は、値の字。
    assert_eq!(image_sources("<p><img src=d/a.png></p>"), ["OEBPS/d/a.png"]);
    assert_eq!(
        link_targets("<p><a href=http://example.com/a/ >字</a></p>"),
        ["http://example.com/a/"]
    );
}

#[test]
fn an_image_without_a_source_of_its_own_is_read_from_data_src() {
    assert_eq!(
        image_sources(r#"<p><img data-src="a.png"/></p>"#),
        ["OEBPS/a.png"]
    );
    assert_eq!(
        image_sources(r#"<p><img data-src="b.png" src="a.png"/></p>"#),
        ["OEBPS/a.png"]
    );
    assert_eq!(
        image_sources(r#"<p><image data-src="b.png" xlink:href="a.png"/></p>"#),
        ["OEBPS/a.png"]
    );
}

#[test]
fn one_link_shares_one_string_from_the_parse_to_the_page() {
    // 字の並びが分かれ、行も分かれるリンク。
    let body = format!(
        r##"<p><a href="#far">{}</a></p>"##,
        "<b>あ</b>い".repeat(60)
    );
    let parsed = crate::html::parse_chapter(&chapter(&body), "OEBPS/c.xhtml");
    let parsed_links: Vec<_> = parsed.blocks[0]
        .inlines
        .iter()
        .filter_map(|inline| match inline {
            crate::html::Inline::Text { ctx, .. } => ctx.link.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(parsed_links.len(), 120);
    assert!(parsed_links
        .iter()
        .all(|link| std::sync::Arc::ptr_eq(link, &parsed_links[0])));

    let pages = layout(&body, "");
    let areas: Vec<_> = pages
        .iter()
        .flat_map(|page| &page.links)
        .map(|area| match &area.target {
            LinkTarget::Internal { href, .. } | LinkTarget::External { href } => href,
        })
        .collect();
    assert!(areas.len() > 1, "{}", areas.len());
    assert!(areas
        .iter()
        .all(|href| std::sync::Arc::ptr_eq(href, areas[0])));
}

#[test]
fn a_comment_in_a_style_attribute_is_not_read() {
    let body = "<p style=\"color: #f00; /* x; color: #00f; */\">字</p>\
        <p style=\"/* ; */ color/**/: /* : */ #0f0\">字</p>";
    let pages = layout(body, "");
    let colors: Vec<_> = pages
        .iter()
        .flat_map(|page| page.items())
        .filter_map(|item| match item {
            crate::display::Item::Glyphs(run) => Some(run.color().to_array()),
            _ => None,
        })
        .collect();
    assert_eq!(colors, [[255, 0, 0, 255], [0, 255, 0, 255]]);
}
