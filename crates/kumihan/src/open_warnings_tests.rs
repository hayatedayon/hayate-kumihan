//! What the opening of a book says it left out.

use std::io::{Cursor, Write};

use crate::formats::Format;
use crate::{Book, BookWarningKind, Limit, OpenOptions};

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
const PAGE: &str = "<html><body><p>text</p></body></html>";

fn epub_bytes(manifest: &str, spine: &str, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="i"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="i">x</dc:identifier><dc:title>t</dc:title></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/>{manifest}</manifest><spine><itemref idref="c"/>{spine}</spine></package>"#
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let base: [(&str, &[u8]); 2] = [
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("p.opf", opf.as_bytes()),
    ];
    let page = [("c.xhtml", PAGE.as_bytes())];
    let own_page = entries.iter().any(|(name, _)| *name == "c.xhtml");
    for (name, bytes) in base
        .iter()
        .filter(|(name, _)| !entries.iter().any(|(own, _)| own == name))
        .chain(page.iter().filter(|_| !own_page))
        .chain(entries)
    {
        zip.start_file(*name, stored).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> Book {
    OpenOptions::default()
        .open_bytes(bytes, Format::Epub)
        .unwrap()
}

fn said(book: &Book) -> Vec<(BookWarningKind, Option<&str>)> {
    book.warnings()
        .iter()
        .map(|w| (w.kind, w.href.as_deref()))
        .collect()
}

#[test]
fn a_book_read_in_full_has_no_warning() {
    let book = open(&epub_bytes("", "", &[]));
    assert!(book.warnings().is_empty());
    assert!(book.info().warnings().is_empty());
}

#[test]
fn a_font_past_the_limit_is_left_out() {
    let bytes = epub_bytes(
        r#"<item id="a" href="a.ttf" media-type="font/ttf"/><item id="b" href="b.ttf" media-type="font/ttf"/>"#,
        "",
        &[("a.ttf", &[1; 60]), ("b.ttf", &[2; 60])],
    );
    let book = OpenOptions::default()
        .with_max_total_font_bytes(Some(100))
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    assert_eq!(book.fonts.keys().collect::<Vec<_>>(), ["a.ttf"]);
    assert_eq!(
        said(&book),
        [(
            BookWarningKind::LimitReached(Limit::FontBytes),
            Some("b.ttf")
        )]
    );
    assert_eq!(book.info().warnings(), book.warnings());
    assert!(book.warnings()[0].to_string().contains("b.ttf"));
}

#[test]
fn style_sheets_past_the_limit_of_a_chapter_are_told() {
    let sheet = vec![b' '; 17 * 1024 * 1024];
    let page = br#"<html><head><link rel="stylesheet" href="s.css"/></head><body/></html>"#;
    let book = open(&epub_bytes("", "", &[("c.xhtml", page), ("s.css", &sheet)]));
    assert_eq!(
        said(&book),
        [(
            BookWarningKind::LimitReached(Limit::CssBytes),
            Some("c.xhtml")
        )]
    );
}

#[test]
fn a_table_of_contents_past_the_limit_is_told() {
    let entries = |n: usize| {
        let items = r#"<li><a href="c.xhtml">a</a></li>"#.repeat(n);
        let nav = format!(
            r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol>{items}</ol></nav></body></html>"#
        );
        epub_bytes(
            r#"<item id="n" href="n.xhtml" properties="nav" media-type="application/xhtml+xml"/>"#,
            "",
            &[("n.xhtml", nav.as_bytes())],
        )
    };
    let at = open(&entries(crate::book::MAX_TOC_ENTRIES));
    assert!(at.warnings().is_empty());
    let over = open(&entries(crate::book::MAX_TOC_ENTRIES + 1));
    assert_eq!(over.toc.len(), crate::book::MAX_TOC_ENTRIES);
    assert_eq!(
        said(&over),
        [(BookWarningKind::LimitReached(Limit::TocEntries), None)]
    );
}

#[test]
fn a_chapter_and_resources_the_book_does_not_hold_are_told() {
    let book = open(&epub_bytes(
        r#"<item id="d" href="d.xhtml" media-type="application/xhtml+xml"/><item id="p" href="p.png" media-type="image/png"/><item id="f" href="f.ttf" media-type="font/ttf"/><item id="s" href="s.css" media-type="text/css"/><item id="w" href="http://example.invalid/w.png" media-type="image/png"/>"#,
        r#"<itemref idref="d"/>"#,
        &[],
    ));
    // 本に無い章も列に残り、本文を読むと失敗する。
    assert_eq!(book.chapters.len(), 2);
    let missing = book
        .chapters()
        .find(|chapter| chapter.href() == "d.xhtml")
        .unwrap();
    assert!(missing.xhtml().is_err());
    let mut got = said(&book);
    got.sort_by_key(|(_, href)| href.map(str::to_string));
    assert_eq!(
        got,
        [
            (BookWarningKind::ChapterMissing, Some("d.xhtml")),
            (BookWarningKind::ResourceMissing, Some("f.ttf")),
            (BookWarningKind::ResourceMissing, Some("p.png")),
            (BookWarningKind::ResourceMissing, Some("s.css")),
        ]
    );
}

#[test]
fn an_entry_that_cannot_be_taken_out_is_told() {
    let mut bytes = epub_bytes(
        r#"<item id="p" href="p.png" media-type="image/png"/>"#,
        "",
        &[("p.png", b"unmistakable picture bytes")],
    );
    // One byte of the stored entry is changed, so that its CRC does not match.
    let at = bytes
        .windows(12)
        .position(|w| w == b"unmistakable")
        .unwrap();
    bytes[at] = b'U';
    assert_eq!(
        said(&open(&bytes)),
        [(BookWarningKind::ResourceUnreadable, Some("p.png"))]
    );
}

#[test]
fn a_linked_style_sheet_that_cannot_be_read_is_told_once() {
    let page = br#"<html><head><link rel="stylesheet" href="s.css"/></head><body/></html>"#;
    let book = open(&epub_bytes(
        r#"<item id="d" href="d.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<itemref idref="d"/>"#,
        &[("c.xhtml", page), ("d.xhtml", page)],
    ));
    assert_eq!(
        said(&book),
        [(BookWarningKind::StyleSheetSkipped, Some("s.css"))]
    );
}

#[test]
fn a_table_of_contents_that_cannot_be_read_is_told() {
    let book = open(&epub_bytes(
        r#"<item id="n" href="n.xhtml" properties="nav" media-type="application/xhtml+xml"/>"#,
        "",
        &[],
    ));
    assert!(book.toc.is_empty());
    assert_eq!(
        said(&book),
        [(BookWarningKind::TocUnreadable, Some("n.xhtml"))]
    );
}

#[test]
fn warnings_stop_at_their_cap() {
    let items: String = (0..300)
        .map(|n| format!(r#"<item id="p{n}" href="p{n}.png" media-type="image/png"/>"#))
        .collect();
    let book = open(&epub_bytes(&items, "", &[]));
    assert_eq!(book.warnings().len(), 257);
    assert_eq!(book.warnings()[256].kind, BookWarningKind::MoreWarnings);
}

#[test]
fn a_long_path_is_cut_in_a_warning() {
    let name = "p".repeat(3000);
    let item = format!(r#"<item id="p" href="{name}.png" media-type="image/png"/>"#);
    let book = open(&epub_bytes(&item, "", &[]));
    assert_eq!(book.warnings()[0].href.as_ref().unwrap().len(), 1024);
}

#[test]
fn many_fonts_past_the_limit_are_not_expanded() {
    let font = vec![0; 100_000];
    let names: Vec<String> = (0..200).map(|n| format!("f{n}.ttf")).collect();
    let items: String = names
        .iter()
        .enumerate()
        .map(|(n, name)| format!(r#"<item id="f{n}" href="{name}" media-type="font/ttf"/>"#))
        .collect();
    let entries: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (name.as_str(), font.as_slice()))
        .collect();
    let bytes = epub_bytes(&items, "", &entries);
    crate::epub::tests_expanded::take();
    let book = OpenOptions::default()
        .with_max_total_font_bytes(Some(250_000))
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    assert_eq!(book.fonts.len(), 2);
    assert_eq!(crate::epub::tests_expanded::take(), 200_000);
}

#[test]
fn parts_of_the_package_that_lead_nowhere_are_told() {
    let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="c.xhtml">a</a></li><li><a href="gone.xhtml">b</a></li><li><a href="http://example.invalid/">c</a></li></ol></nav></body></html>"#;
    let book = open(&epub_bytes(
        r#"<item id="n" href="n.xhtml" properties="nav" media-type="application/xhtml+xml"/><item id="p" href="p.avif" media-type="image/avif"/><item id="o" href="o.xhtml" media-type="application/xhtml+xml" media-overlay="s"/><item id="s" href="s.smil" media-type="application/smil+xml"/>"#,
        r#"<itemref idref="nothing"/><itemref idref="p"/>"#,
        &[("n.xhtml", nav.as_bytes()), ("p.avif", b"x")],
    ));
    let got = said(&book);
    for want in [
        (BookWarningKind::ChapterMissing, Some("nothing")),
        (BookWarningKind::ResourceUnsupported, Some("p.avif")),
        (BookWarningKind::TocTargetMissing, Some("gone.xhtml")),
        (BookWarningKind::ResourceMissing, Some("s.smil")),
    ] {
        assert!(got.contains(&want), "{want:?} in {got:?}");
    }
    assert_eq!(got.len(), 4, "{got:?}");
}

#[test]
fn style_sheets_named_by_a_url_are_left_alone() {
    let page = br#"<html><head><link rel="stylesheet" href="https://example.invalid/a.css"/><link rel="stylesheet" href="//example.invalid/b.css"/><style>@import url(https://example.invalid/c.css); @import "//example.invalid/d.css";</style></head><body/></html>"#;
    let book = open(&epub_bytes("", "", &[("c.xhtml", page)]));
    assert_eq!(said(&book), []);
}

#[test]
fn style_sheets_past_the_number_or_depth_read_are_told() {
    let links = r#"<link rel="stylesheet" href="a.css"/>"#.repeat(65);
    let many = format!("<html><head>{links}</head><body/></html>");
    let deep = br#"<html><head><style>@import "0.css";</style></head><body/></html>"#;
    let sheets: Vec<(String, String)> = (0..12)
        .map(|n| (format!("{n}.css"), format!("@import \"{}.css\";", n + 1)))
        .collect();
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("c.xhtml", many.as_bytes()),
        ("d.xhtml", deep),
        ("a.css", b"p{}"),
    ];
    entries.extend(sheets.iter().map(|(n, css)| (n.as_str(), css.as_bytes())));
    let book = open(&epub_bytes(
        r#"<item id="d" href="d.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<itemref idref="d"/>"#,
        &entries,
    ));
    let kind = BookWarningKind::LimitReached(Limit::StyleSheets);
    assert_eq!(
        said(&book),
        [(kind, Some("c.xhtml")), (kind, Some("d.xhtml"))]
    );
}

#[cfg(feature = "comic")]
#[test]
fn pictures_of_a_comic_that_are_not_read_are_told() {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        ("1.png", b"one".as_slice()),
        ("2.png", b"unmistakable"),
        ("3.tiff", b"three"),
        ("notes.txt", b"text"),
        (".DS_Store", b"x"),
        ("__MACOSX/4.tiff", b"x"),
    ] {
        zip.start_file(name, stored).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let mut bytes = zip.finish().unwrap().into_inner();
    let at = bytes
        .windows(12)
        .position(|w| w == b"unmistakable")
        .unwrap();
    bytes[at] = b'U';
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Cbz)
        .unwrap();
    assert_eq!(
        said(&book),
        [
            (BookWarningKind::ResourceUnsupported, Some("3.tiff")),
            (BookWarningKind::ResourceUnreadable, Some("2.png")),
        ]
    );
}

#[cfg(feature = "aozora")]
#[test]
fn pictures_and_annotations_of_an_aozora_text_are_told() {
    // Three instructions on the typesetting are not understood (one of
    // them said twice). The rest is about the printed page.
    let text = concat!(
        "題\n著者\n\n本文［＃挿絵（fig.png）入る］\n本文［＃ここに何か］\n",
        "「字」［＃「字」はママ］\n［＃ここから二段組み］\n本文［＃ここから詩］\n",
        "［＃ここで詩終わり］\n本文［＃「本文」に二重の囲み線］\n本文［＃ここから詩］"
    );
    let book = OpenOptions::default()
        .open_bytes(text.as_bytes(), Format::Aozora)
        .unwrap();
    assert_eq!(
        said(&book),
        [
            (BookWarningKind::AnnotationIgnored, Some("ここから二段組み")),
            (BookWarningKind::AnnotationIgnored, Some("ここから詩")),
            (BookWarningKind::AnnotationIgnored, Some("ここで詩終わり")),
            (
                BookWarningKind::AnnotationIgnored,
                Some("「本文」に二重の囲み線")
            ),
            (BookWarningKind::ResourceMissing, Some("fig.png")),
        ]
    );
    let plain = OpenOptions::default()
        .open_bytes(
            "題\n著者\n\n「字」［＃「字」はママ］".as_bytes(),
            Format::Aozora,
        )
        .unwrap();
    assert_eq!(said(&plain), []);
}

#[cfg(feature = "web")]
#[test]
fn a_picture_an_html_file_does_not_hold_is_told() {
    let html = br#"<html><body><img src="a.png"/><img src="https://example.invalid/b.png"/><img src="data:image/png;base64,AA=="/></body></html>"#;
    let book = OpenOptions::default()
        .open_bytes(html, Format::Html)
        .unwrap();
    assert_eq!(
        said(&book),
        [(BookWarningKind::ResourceMissing, Some("a.png"))]
    );
}

#[cfg(feature = "fb2")]
#[test]
fn a_picture_of_an_fb2_that_cannot_be_read_is_told() {
    let fb2 = r##"<?xml version="1.0"?><FictionBook xmlns:l="http://www.w3.org/1999/xlink"><body><section><p>t</p><image l:href="#gone"/></section></body><binary id="bad" content-type="image/png">!!!</binary></FictionBook>"##;
    let book = OpenOptions::default()
        .open_bytes(fb2.as_bytes(), Format::Fb2)
        .unwrap();
    let got = said(&book);
    assert_eq!(
        got,
        [
            (BookWarningKind::ResourceUnreadable, Some("bad")),
            (BookWarningKind::ResourceMissing, Some("gone")),
        ]
    );
}

#[cfg(feature = "documents")]
#[test]
fn a_picture_of_a_document_that_is_not_read_is_told() {
    let document =
        br#"<w:document><w:body><w:p><w:r><w:t>t</w:t></w:r></w:p></w:body></w:document>"#;
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("word/document.xml", document.as_slice()),
        ("word/media/a.emf", b"x"),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    let book = OpenOptions::default()
        .open_bytes(&zip.finish().unwrap().into_inner(), Format::Docx)
        .unwrap();
    assert_eq!(
        said(&book),
        [(
            BookWarningKind::ResourceUnsupported,
            Some("word/media/a.emf")
        )]
    );
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[cfg(feature = "web")]
#[test]
fn what_a_webpub_does_not_hold_is_told() {
    let manifest = br#"{"metadata":{"title":"t"},
        "readingOrder":[{"href":"a.html"},{"href":"gone.html"},{"href":"https://example.invalid/b.html"}],
        "resources":[{"href":"gone.png","type":"image/png"},{"href":"gone.css","type":"text/css"}]}"#;
    let bytes = zip_of(&[("manifest.json", manifest), ("a.html", PAGE.as_bytes())]);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Webpub)
        .unwrap();
    assert_eq!(
        said(&book),
        [
            (BookWarningKind::ChapterMissing, Some("gone.html")),
            (
                BookWarningKind::ChapterMissing,
                Some("https://example.invalid/b.html")
            ),
            (BookWarningKind::ResourceMissing, Some("gone.png")),
            (BookWarningKind::ResourceMissing, Some("gone.css")),
        ]
    );
}

#[cfg(feature = "web")]
#[test]
fn style_sheets_of_a_web_archive_past_the_limit_are_told() {
    let mut archive = String::from(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=b\r\n\r\n\
         --b\r\nContent-Type: text/html\r\nContent-Location: http://e.invalid/a.html\r\n\r\n\
         <html><body><p>text</p></body></html>\r\n\
         --b\r\nContent-Type: text/css\r\nContent-Location: http://e.invalid/1.css\r\n\r\n",
    );
    archive.push_str(&"/* */\n".repeat(16 * 1024 * 1024 / 6 + 1));
    archive.push_str(
        "\r\n--b\r\nContent-Type: text/css\r\nContent-Location: http://e.invalid/2.css\r\n\r\n\
         p{}\r\n--b--\r\n",
    );
    let book = OpenOptions::default()
        .open_bytes(archive.as_bytes(), Format::Mhtml)
        .unwrap();
    assert_eq!(
        said(&book),
        [(
            BookWarningKind::LimitReached(Limit::CssBytes),
            Some("http://e.invalid/2.css")
        )]
    );
}

#[cfg(feature = "fb2")]
#[test]
fn chapters_of_an_fb2_past_the_limit_are_told() {
    let sections = "<section><p>a</p></section>".repeat(5_001);
    let fb2 = format!("<FictionBook><body>{sections}</body></FictionBook>");
    let book = OpenOptions::default()
        .open_bytes(fb2.as_bytes(), Format::Fb2)
        .unwrap();
    assert_eq!(book.chapters.len(), 5_000);
    assert_eq!(
        said(&book),
        [(BookWarningKind::LimitReached(Limit::Chapters), None)]
    );
}

/// An eReader PDB of one line of text, that counts `images` picture records
/// and holds `records` of them.
#[cfg(feature = "mobi")]
fn ereader_pdb(images: u16, records: &[Vec<u8>]) -> Vec<u8> {
    let mut text = Vec::new();
    flate2::write::ZlibEncoder::new(&mut text, flate2::Compression::default())
        .write_all(b"\\m=\"gone.png\"\ntext\n")
        .unwrap();
    let count = 2 + records.len() as u16;
    let mut header = vec![0u8; 132];
    for (at, value) in [
        (0, 10),
        (6, 2515),
        (12, 2),
        (20, images),
        (34, 2560),
        (40, 2),
        (44, count),
        (48, count),
        (50, count),
        (52, count - 1),
    ] {
        header[at..at + 2].copy_from_slice(&u16::to_be_bytes(value));
    }
    let all: Vec<&[u8]> = [header.as_slice(), text.as_slice()]
        .into_iter()
        .chain(records.iter().map(Vec::as_slice))
        .collect();
    let mut out = vec![0u8; 78];
    out[60..68].copy_from_slice(b"PNRdPPrs");
    out[76..78].copy_from_slice(&(all.len() as u16).to_be_bytes());
    let mut offset = 78 + all.len() * 8 + 2;
    for record in &all {
        out.extend((offset as u32).to_be_bytes());
        out.extend([0, 0, 0, 1]);
        offset += record.len();
    }
    out.extend([0, 0]);
    for record in &all {
        out.extend_from_slice(record);
    }
    out
}

#[cfg(feature = "mobi")]
#[test]
fn pictures_of_an_ereader_book_that_are_not_read_are_told() {
    let mut nameless = b"PNG ".to_vec();
    nameless.resize(62, 0);
    let bytes = ereader_pdb(3, &[b"????".to_vec(), nameless]);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Pdb)
        .unwrap();
    assert_eq!(
        said(&book),
        [
            (BookWarningKind::ResourceUnsupported, None),
            (BookWarningKind::ResourceUnreadable, None),
            (BookWarningKind::ResourceMissing, None),
            (BookWarningKind::ResourceMissing, Some("gone.png")),
        ]
    );
}

#[cfg(feature = "mobi")]
#[test]
fn a_font_of_a_mobi_that_cannot_be_decoded_is_told() {
    let mut bytes = include_bytes!("../tests/fixtures/sample.mobi").to_vec();
    let at = bytes
        .windows(8)
        .position(|window| window == b"\x89PNG\r\n\x1a\n")
        .unwrap();
    bytes[at..at + 8].copy_from_slice(b"FONT\0\0\0\0");
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Mobi)
        .unwrap();
    assert_eq!(
        said(&book),
        [
            (BookWarningKind::ResourceUnreadable, None),
            (BookWarningKind::ResourceMissing, None),
        ]
    );
}

#[cfg(feature = "mobi")]
#[test]
fn a_table_of_contents_of_a_mobi_that_cannot_be_read_is_told() {
    let mut bytes = include_bytes!("../tests/fixtures/sample.mobi").to_vec();
    let at = bytes
        .windows(4)
        .position(|window| window == b"INDX")
        .unwrap();
    bytes[at..at + 4].copy_from_slice(b"XXXX");
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Mobi)
        .unwrap();
    assert!(book.toc.is_empty());
    assert_eq!(said(&book), [(BookWarningKind::TocUnreadable, None)]);
}

const NAV_ITEM: &str =
    r#"<item id="n" href="n.xhtml" properties="nav" media-type="application/xhtml+xml"/>"#;

/// 段が上限より 3 つ深い目次は、全部の項目を残して段を上限にそろえ、知らせる。
fn assert_deep_contents_are_kept(book: &Book, levels: usize) {
    assert_eq!(book.toc.len(), levels);
    for (index, entry) in book.toc.iter().enumerate() {
        assert_eq!(entry.label, format!("e{index}"));
        assert_eq!(entry.level, index.min(crate::book::MAX_TOC_LEVEL));
    }
    assert_eq!(
        said(book),
        [(BookWarningKind::LimitReached(Limit::TocEntries), None)]
    );
}

#[test]
fn a_nav_deeper_than_the_levels_keeps_its_entries() {
    let deep = |levels: usize| {
        let mut list = String::new();
        for index in 0..levels {
            list.push_str(&format!(r#"<ol><li><a href="c.xhtml">e{index}</a>"#));
        }
        list.push_str(&"</li></ol>".repeat(levels));
        let nav = format!(
            r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc">{list}</nav></body></html>"#
        );
        open(&epub_bytes(NAV_ITEM, "", &[("n.xhtml", nav.as_bytes())]))
    };
    assert!(deep(crate::book::MAX_TOC_LEVEL + 1).warnings().is_empty());
    let levels = crate::book::MAX_TOC_LEVEL + 4;
    assert_deep_contents_are_kept(&deep(levels), levels);
}

#[test]
fn an_ncx_deeper_than_the_levels_keeps_its_entries() {
    let deep = |levels: usize| {
        let mut points = String::new();
        for index in 0..levels {
            points.push_str(&format!(
                r#"<navPoint><navLabel><text>e{index}</text></navLabel><content src="c.xhtml#{index}"/>"#
            ));
        }
        points.push_str(&"</navPoint>".repeat(levels));
        let ncx = format!("<ncx><navMap>{points}</navMap></ncx>");
        open(&epub_bytes(
            r#"<item id="t" href="t.ncx" media-type="application/x-dtbncx+xml"/>"#,
            "",
            &[("t.ncx", ncx.as_bytes())],
        ))
    };
    assert!(deep(crate::book::MAX_TOC_LEVEL + 1).warnings().is_empty());
    for levels in [crate::book::MAX_TOC_LEVEL + 4, 300] {
        let book = deep(levels);
        assert_deep_contents_are_kept(&book, levels);
        for (index, entry) in book.toc.iter().enumerate() {
            assert_eq!(entry.fragment.as_deref(), Some(index.to_string().as_str()));
        }
    }
}

#[test]
fn an_ncx_entry_after_a_deep_one_keeps_its_own_level() {
    let open_point = |name: &str| {
        format!(r#"<navPoint><navLabel><text>{name}</text></navLabel><content src="c.xhtml"/>"#)
    };
    let mut points: String = (0..crate::book::MAX_TOC_LEVEL + 4)
        .map(|index| open_point(&format!("e{index}")))
        .collect();
    points.push_str(&"</navPoint>".repeat(crate::book::MAX_TOC_LEVEL + 3));
    points.push_str(&open_point("after"));
    points.push_str("</navPoint></navPoint>");
    points.push_str(&open_point("top"));
    points.push_str("</navPoint>");
    let ncx = format!("<ncx><navMap>{points}</navMap></ncx>");
    let book = open(&epub_bytes(
        r#"<item id="t" href="t.ncx" media-type="application/x-dtbncx+xml"/>"#,
        "",
        &[("t.ncx", ncx.as_bytes())],
    ));
    let last: Vec<(&str, usize)> = book.toc[book.toc.len() - 2..]
        .iter()
        .map(|e| (e.label.as_str(), e.level))
        .collect();
    assert_eq!(last, [("after", 1), ("top", 0)]);
}

#[test]
fn access_modes_of_a_rendition_are_kept_up_to_the_cap_of_the_lists() {
    let words = |n: usize| {
        (0..n)
            .map(|i| format!("m{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let in_container = |n: usize| {
        let container = CONTAINER.replace(
            "<rootfiles><rootfile ",
            &format!(
                r#"<rootfiles xmlns:rendition="http://www.idpf.org/2013/rendition"><rootfile rendition:accessMode="{}" "#,
                words(n)
            ),
        );
        open(&epub_bytes(
            "",
            "",
            &[("META-INF/container.xml", container.as_bytes())],
        ))
    };
    let max = crate::book::MAX_METADATA_VALUES;
    for (n, kept, told) in [(40, 40, false), (max, max, false), (max + 1, max, true)] {
        let book = in_container(n);
        assert_eq!(book.renditions()[0].access_modes.len(), kept, "{n}");
        let expected: &[_] = if told {
            &[(BookWarningKind::LimitReached(Limit::MetadataEntries), None)]
        } else {
            &[]
        };
        assert_eq!(said(&book), expected, "{n}");
    }
}

#[test]
fn access_modes_in_the_package_of_a_rendition_are_kept_up_to_the_cap() {
    let max = crate::book::MAX_METADATA_VALUES;
    for (n, kept, told) in [(40, 40, false), (max + 1, max, true)] {
        let modes: String = (0..n)
            .map(|i| format!(r#"<meta property="schema:accessMode">m{i}</meta>"#))
            .collect();
        let opf = format!(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="i"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="i">x</dc:identifier><dc:title>t</dc:title>{modes}</metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#
        );
        let book = open(&epub_bytes("", "", &[("p.opf", opf.as_bytes())]));
        assert_eq!(book.renditions()[0].access_modes.len(), kept, "{n}");
        assert_eq!(
            !book.warnings().is_empty(),
            told,
            "{n} {:?}",
            book.warnings()
        );
    }
}

#[test]
fn epub_types_of_a_chapter_past_their_cap_are_told() {
    let page = |n: usize, long: bool| {
        let marks: String = (0..n)
            .map(|i| format!(r#"<p epub:type="t{i}">a</p>"#))
            .collect();
        let long = if long {
            format!(r#"<p epub:type="{}">a</p>"#, "x".repeat(129))
        } else {
            String::new()
        };
        format!(
            r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>{marks}{long}</body></html>"#
        )
    };
    for (n, long, kept, told) in [
        (256, false, 256, false),
        (257, false, 256, true),
        (1, true, 1, true),
    ] {
        let page = page(n, long);
        let book = open(&epub_bytes("", "", &[("c.xhtml", page.as_bytes())]));
        let chapter = book.chapter(0).unwrap();
        assert_eq!(chapter.semantic_types().count(), kept, "{n} {long}");
        let expected: &[_] = if told {
            &[(BookWarningKind::LimitReached(Limit::MetadataEntries), None)]
        } else {
            &[]
        };
        assert_eq!(said(&book), expected, "{n} {long}");
    }
}

#[cfg(feature = "web")]
#[test]
fn the_parts_of_a_web_archive_past_the_limit_are_told() {
    let archive = |parts: usize| {
        let mut archive = String::from(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=b\r\n\r\n\
             --b\r\nContent-Type: text/html\r\n\r\n<html><body><p>text</p></body></html>\r\n",
        );
        archive.push_str(&"--b\r\nContent-Type: text/plain\r\n\r\nx\r\n".repeat(parts - 1));
        archive.push_str("--b--\r\n");
        OpenOptions::default()
            .open_bytes(archive.as_bytes(), Format::Mhtml)
            .unwrap()
    };
    let max = crate::formats::web_archive::MAX_ARCHIVE_PARTS;
    assert!(archive(max).warnings().is_empty());
    assert_eq!(
        said(&archive(max + 1)),
        [(BookWarningKind::LimitReached(Limit::Chapters), None)]
    );
}

#[cfg(feature = "web")]
#[test]
fn the_style_elements_of_an_html_document_past_the_limit_are_told() {
    let filler = "/* */\n".repeat(16 * 1024 * 1024 / 6 + 1);
    let html = format!(
        "<html><head><style>{filler}</style><style>p{{}}</style></head><body><p>a</p></body></html>"
    );
    let book = OpenOptions::default()
        .open_bytes(html.as_bytes(), Format::Html)
        .unwrap();
    assert_eq!(
        said(&book),
        [(
            BookWarningKind::LimitReached(Limit::CssBytes),
            Some("index.html")
        )]
    );
}

#[cfg(feature = "documents")]
#[test]
fn an_xps_document_with_too_many_pages_is_refused_rather_than_cut() {
    let pages = "<PageContent Source=\"1.fpage\"/>".repeat(crate::book::MAX_CHAPTERS + 1);
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        (
            "Documents/1/FixedDocument.fdoc",
            format!("<FixedDocument>{pages}</FixedDocument>"),
        ),
        ("Documents/1/1.fpage", "<FixedPage/>".to_string()),
    ] {
        zip.start_file(name, stored).unwrap();
        zip.write_all(bytes.as_bytes()).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let refused = OpenOptions::default().open_bytes(&bytes, Format::Xps);
    assert!(refused.is_err_and(|e| e.to_string().contains("page count")));
}
