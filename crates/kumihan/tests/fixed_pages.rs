//! 固定レイアウトの本の、字を組む口（`fixed_layout_single_page_typeset`）の出方。
#![cfg(feature = "epub")]

mod common;

use common::png_gray1;
use hayate_kumihan::{
    formats::Format, DisplayItem, Engine, LayoutSettings, OpenOptions, PageLayout, Rect,
};
use std::io::Write;

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
const PAGE_W: f32 = 800.0;
const PAGE_H: f32 = 1200.0;
const WHOLE: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: PAGE_W,
    height: PAGE_H,
};

/// 1 ページの固定レイアウトの EPUB。`p.png` はページと同じ大きさ、`q.png` は上半分の大きさ。
fn book(head: &str, body: &str) -> Vec<u8> {
    pages_book(head, &[(body, "")])
}

/// ページごとの本文と itemref の `properties` から作る固定レイアウトの EPUB。
fn pages_book(head: &str, pages: &[(&str, &str)]) -> Vec<u8> {
    let xhtml = |body: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title><meta name="viewport" content="width=800, height=1200"/>{head}</head><body>{body}</body></html>"#
        )
    };
    let items: String = (0..pages.len())
        .map(|i| {
            format!(r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#)
        })
        .collect();
    let refs: String = pages
        .iter()
        .enumerate()
        .map(|(i, (_, props))| format!(r#"<itemref idref="c{i}" properties="{props}"/>"#))
        .collect();
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>t</dc:title><dc:language>ja</dc:language><meta property="rendition:layout">pre-paginated</meta></metadata><manifest>{items}<item id="p" href="p.png" media-type="image/png"/><item id="q" href="q.png" media-type="image/png"/></manifest><spine>{refs}</spine></package>"#
    );
    let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut buf = Vec::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
    for (name, data) in [
        (
            "META-INF/container.xml".to_string(),
            container.as_bytes().to_vec(),
        ),
        ("content.opf".to_string(), opf.as_bytes().to_vec()),
        ("p.png".to_string(), png_gray1(800, 1200)),
        ("q.png".to_string(), png_gray1(800, 600)),
    ]
    .into_iter()
    .chain(
        pages
            .iter()
            .enumerate()
            .map(|(i, (body, _))| (format!("c{i}.xhtml"), xhtml(body).into_bytes())),
    ) {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap();
    buf
}

fn typeset_with(head: &str, body: &str, change: impl FnOnce(&mut LayoutSettings)) -> PageLayout {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    change(&mut settings);
    let book = OpenOptions::default()
        .open_bytes(&book(head, body), Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    session
        .fixed_layout_single_page_typeset(0, PAGE_W, PAGE_H, &settings)
        .unwrap()
        .expect("page 0")
}

fn typeset(head: &str, body: &str) -> PageLayout {
    typeset_with(head, body, |_| {})
}

fn images(layout: &PageLayout) -> Vec<Rect> {
    layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some(i.rect()),
            _ => None,
        })
        .collect()
}

/// 画像を 1 枚置くだけのページは、本文を組まずに画像を配置いっぱいに置く（漫画の出方は変えない）。
#[test]
fn a_page_that_only_shows_one_image_is_placed_as_that_image() {
    let img = r#"<img src="p.png" alt="とても長い代わりの字"/>"#;
    let svg = |inner: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200" width="100%" height="100%">{inner}</svg>"#
        )
    };
    let image = r#"<image width="800" height="1200" xlink:href="p.png"/>"#;
    let cases = [
        ("bare", img.to_string()),
        (
            "empty boxes",
            format!(r#"<div>{img}<div class="zoom"><a></a></div></div>"#),
        ),
        ("link", format!(r#"<a href="c0.xhtml">{img}</a>"#)),
        (
            "figure",
            format!("<section><figure><span>{img}</span></figure></section>"),
        ),
        (
            "sized",
            r#"<img src="p.png" width="800" height="1200" style="width:100%"/>"#.to_string(),
        ),
        (
            "hidden text",
            format!(r#"{img}<p style="display: none">よみ</p><p hidden="hidden">よみ</p>"#),
        ),
        ("spaces", format!("<p>&#x3000;{img}&#160;</p>")),
        ("script", format!("{img}<script>var a = 1;</script>")),
        (
            "fallback text",
            format!("{img}<noscript>あ</noscript><video>再生できません</video><object>x</object>"),
        ),
        ("svg", svg(&format!("<title>題</title><g>{image}</g>"))),
        (
            "svg link",
            svg(&format!(
                r#"{image}<a href="c0.xhtml"><rect width="10" height="10" fill-opacity="0"/></a>"#
            )),
        ),
    ];
    for (name, body) in cases {
        let layout = typeset("", &body);
        assert_eq!(layout.page.items().len(), 1, "{name}");
        assert_eq!(images(&layout), [WHOLE], "{name}");
    }
}

#[test]
fn the_text_of_an_svg_page_is_drawn_as_part_of_the_picture() {
    let body = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200" width="800" height="1200"><image width="800" height="1200" xlink:href="p.png"/><text x="100" y="200">あ</text></svg>"#;
    let layout = typeset("", body);
    assert_eq!(images(&layout).len(), 1);
    // resvg が描いた 1 枚になる（元の PNG の参照は残らない）。
    let Some(image) = layout.page.items().iter().find_map(|item| match item {
        DisplayItem::Image(image) => Some(image),
        _ => None,
    }) else {
        panic!("an image");
    };
    assert!(image.href().is_none());
}
