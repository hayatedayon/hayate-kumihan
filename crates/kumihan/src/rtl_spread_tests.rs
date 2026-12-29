//! A horizontal book whose pages turn from right to left.

use std::io::Write;

fn book_path() -> std::path::PathBuf {
    let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>向き</dc:title><dc:language>ar</dc:language></metadata>
<manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine page-progression-direction="rtl"><itemref idref="a"/></spine>
</package>"#;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in [
        ("META-INF/container.xml", container),
        ("content.opf", opf),
        ("a.xhtml", "<html><body><p>本文</p></body></html>"),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    let path = std::env::temp_dir().join(format!("hayate-rtl-spread-{}.epub", std::process::id()));
    std::fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();
    path
}

/// A horizontal book that turns its pages from right to left opens its
/// spreads from the right, and its pages still follow the text.
#[test]
fn a_horizontal_right_to_left_book_is_spread_from_the_right() {
    use crate::reading::{spread_layout, SpreadOptions};

    let path = book_path();
    let mut book = crate::open(&path).unwrap();
    let _ = std::fs::remove_file(path);
    book.chapters[0].xhtml = format!(
        "<html><body>{}</body></html>",
        "<p>مرحبا بالعالم العربي الجميل</p>".repeat(200)
    )
    .into();
    assert!(!book.vertical);
    assert_eq!(
        crate::contents::effective_page_progression(&book, None),
        crate::book::PageProgressionDirection::Rtl
    );
    assert!(crate::contents::effective_page_progression(&book, None).is_rtl());
    let direction = crate::contents::effective_page_progression(&book, None);
    let pages = crate::Engine::new()
        .session(book)
        .unwrap()
        .layout(&crate::LayoutSettings::default())
        .unwrap()
        .pages;
    assert!(pages.len() >= 3, "{}", pages.len());
    assert!(pages
        .windows(2)
        .all(|w| w[0].range().range().end() <= w[1].range().range().start()));
    let spreads = spread_layout(
        pages.len(),
        &SpreadOptions {
            direction,
            ..SpreadOptions::default()
        },
    );
    // 表紙は右に 1 ページ、次の見開きは右が先で左が後。
    assert_eq!(
        (spreads[0].right_page, spreads[0].left_page),
        (Some(0), None)
    );
    assert_eq!(
        (spreads[1].right_page, spreads[1].left_page),
        (Some(1), Some(2))
    );
}
