//! spine に直に置いた絵が、字の無い章になることのテスト。

use std::io::Write as _;

use crate::{Book, BookPosition, BookRange, CharOffset, Engine, Item, LayoutSettings};

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="O/c.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

/// 1 画素の PNG。
fn png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// 絵の名前は、URL と XML で意味を持つ字を含む。
const PICTURE: &str = "O/img/p 1#&%:あ.png";

fn epub(metadata: &str, manifest: &str, spine: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>絵の本</dc:title>{metadata}</metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    );
    let mut all: Vec<(&str, &[u8])> = vec![
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("O/c.opf", opf.as_bytes()),
    ];
    all.extend_from_slice(files);
    zip_of(&all)
}

const MANIFEST: &str = r#"<item id="p" href="img/p%201%23&amp;%25%3Aあ.png" media-type="image/png"/><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/><item id="s" href="s.svg" media-type="image/svg+xml"/><item id="n" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#;
const SPINE: &str =
    r#"<itemref idref="c"/><itemref idref="p"/><itemref idref="s"/><itemref idref="p"/>"#;
const NAV: &str = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="img/p%201%23&amp;%25%3Aあ.png">絵</a></li></ol></nav></body></html>"#;
const TEXT: &str = "<html><body><p>本文</p></body></html>";
const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;

fn book_bytes(metadata: &str) -> Vec<u8> {
    let picture = png();
    epub(
        metadata,
        MANIFEST,
        SPINE,
        &[
            ("O/c.xhtml", TEXT.as_bytes()),
            ("O/nav.xhtml", NAV.as_bytes()),
            ("O/s.svg", SVG.as_bytes()),
            (PICTURE, &picture),
        ],
    )
}

fn open(bytes: Vec<u8>) -> Book {
    crate::open_bytes(&bytes, crate::Format::Epub).unwrap()
}

fn pictures_of(book: &Book) -> Vec<String> {
    let pages = Engine::builder()
        .system_fonts(false)
        .build()
        .session(book.clone())
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages;
    pages
        .iter()
        .flat_map(|page| page.items())
        .filter_map(|item| match item {
            Item::Image(image) => Some(format!("{image:?}")),
            _ => None,
        })
        .collect()
}

#[test]
fn a_picture_in_the_spine_is_a_chapter_without_text() {
    let book = open(book_bytes(""));
    let hrefs: Vec<&str> = book.chapters.iter().map(|c| c.href.as_str()).collect();
    assert_eq!(hrefs, ["O/c.xhtml", PICTURE, "O/s.svg", PICTURE]);
    let spine: Vec<usize> = book.chapters.iter().map(|c| c.spine_index).collect();
    assert_eq!(spine, [0, 1, 2, 3]);
    assert!(book.warnings().is_empty(), "{:?}", book.warnings());
    let marks: Vec<(bool, bool, u32)> = book
        .chapters
        .iter()
        .map(|c| (c.marks.picture, c.marks.svg_text, c.marks.added_in))
        .collect();
    assert_eq!(
        marks,
        [
            (false, false, 0),
            (true, false, 2),
            (false, true, 0),
            (true, false, 2)
        ]
    );
    let chapter = book.chapter(1).unwrap();
    assert!(chapter.is_image_only().unwrap());
    assert_eq!(chapter.plain_text().unwrap().trim(), "");
    assert_eq!(book.toc()[0].chapter_index, Some(1));
    // 作った章の `img` は、名前に何があっても絵を指す。
    let drawn = pictures_of(&book);
    assert_eq!(drawn.len(), 2, "{drawn:?}");
    assert!(drawn.iter().all(|d| d.contains(PICTURE)), "{drawn:?}");
}

#[test]
fn a_cfi_of_a_picture_chapter_names_the_spine_item_alone() {
    let book = open(book_bytes(""));
    let at = BookPosition::new(1, CharOffset::new(0));
    let cfi = book.cfi_for_position(at).unwrap().unwrap();
    assert_eq!(cfi, "epubcfi(/6/4)");
    assert_eq!(book.resolve_cfi(&cfi).unwrap(), at);
    let range = book.cfi_for_range(BookRange::new(at, at)).unwrap().unwrap();
    assert_eq!(range, cfi);
    // 本文の章からまたぐ範囲。
    let from = BookPosition::new(0, CharOffset::new(1));
    let cfi = book
        .cfi_for_range(BookRange::new(from, at))
        .unwrap()
        .unwrap();
    let back = book.resolve_cfi_range(&cfi).unwrap();
    assert_eq!((back.start(), back.end()), (from, at), "{cfi}");
}

#[test]
fn the_info_reader_counts_picture_chapters_the_same() {
    let bytes = book_bytes("");
    let path = std::env::temp_dir().join(format!("picture-info-{}.epub", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let info = crate::open_info(&path);
    std::fs::remove_file(&path).ok();
    assert_eq!(info.unwrap().chapter_count(), Some(4));
}

#[test]
fn a_fixed_book_gives_every_picture_page_its_chapter() {
    let book = open(book_bytes(
        r#"<meta property="rendition:layout">pre-paginated</meta>"#,
    ));
    let chapters: Vec<Option<usize>> = book.fixed_pages().iter().map(|p| p.chapter_index).collect();
    assert_eq!(chapters, [Some(0), Some(1), Some(2), Some(3)]);
    let marks: Vec<bool> = book.chapters.iter().map(|c| c.marks.svg_text).collect();
    assert_eq!(marks, [true, false, true, false]);
    assert!(!book.fixed_pages()[1].is_typeset());
}

#[test]
fn what_a_picture_item_falls_back_to_decides_the_chapter() {
    let picture = png();
    let manifest = r#"<item id="a" href="a.png" media-type="image/png" fallback="x"/><item id="x" href="x.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.avif" media-type="image/avif" fallback="bp"/><item id="bp" href="b.png" media-type="image/png"/><item id="d" href="d.avif" media-type="image/avif"/><item id="m" href="missing.png" media-type="image/png"/>"#;
    let spine =
        r#"<itemref idref="a"/><itemref idref="b"/><itemref idref="d"/><itemref idref="m"/>"#;
    let book = open(epub(
        "",
        manifest,
        spine,
        &[
            ("O/a.png", &picture),
            ("O/x.xhtml", TEXT.as_bytes()),
            ("O/b.avif", b"avif"),
            ("O/b.png", &picture),
            ("O/d.avif", b"avif"),
        ],
    ));
    let hrefs: Vec<&str> = book.chapters.iter().map(|c| c.href.as_str()).collect();
    assert_eq!(hrefs, ["O/x.xhtml", "O/b.png", "O/missing.png"]);
    // 本に無い画像の章は、列に残るが読めない。
    assert!(book.chapter(2).unwrap().xhtml().is_err());
    let kinds: Vec<_> = book.warnings().iter().map(|w| w.kind).collect();
    assert!(
        kinds.contains(&crate::BookWarningKind::ResourceUnsupported)
            && kinds.contains(&crate::BookWarningKind::ChapterMissing),
        "{kinds:?}"
    );
}
