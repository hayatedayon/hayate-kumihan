//! Cancelling the opening of a book, for each way of reading one.

use std::io::{Cursor, Write};

use crate::cancel::tests::cancelling_at;
use crate::formats::Format;
use crate::{CancelToken, ErrorKind, OpenOptions};

fn zip_of(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Bytes that do not compress away, so that a long entry is a long read.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 1u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as u8
        })
        .collect()
}

/// The number of times an opening with a token looks at it when nothing
/// cancels it, after checking that cancelling at the first, a middle and the
/// last of those looks each gives `Cancelled`.
pub(crate) fn looks(what: &str, open: impl Fn(&OpenOptions) -> crate::book::Result<()>) -> usize {
    let run = |at: usize| {
        let options = OpenOptions::default().with_cancel_token(Some(CancelToken::new()));
        cancelling_at(at, || open(&options))
    };
    let (result, total) = run(usize::MAX);
    result.expect(what);
    for at in [1, total.div_ceil(2), total] {
        let (result, _) = run(at);
        assert_eq!(
            result.expect_err(what).kind(),
            ErrorKind::Cancelled,
            "{what}: at look {at} of {total}"
        );
    }
    total
}

fn bytes_looks(what: &str, bytes: &[u8], format: Format) -> usize {
    looks(what, |options| {
        options.open_bytes(bytes, format).map(|_| ())
    })
}

#[cfg(feature = "comic")]
fn comic(pages: usize, page_bytes: usize) -> Vec<u8> {
    let entries: Vec<(String, std::sync::Arc<[u8]>)> = (0..pages)
        .map(|n| (format!("{n}.png"), noise(page_bytes).into()))
        .collect();
    let borrowed: Vec<(&str, Vec<u8>)> = entries
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.to_vec()))
        .collect();
    zip_of(&borrowed)
}

#[cfg(feature = "comic")]
#[test]
fn a_comic_is_stopped_and_looked_at_by_the_amount_read() {
    let small = bytes_looks("small comic", &comic(2, 1_000), Format::Cbz);
    // One look for every 64 KiB of a long entry, whatever time it takes.
    let long = bytes_looks("long comic", &comic(2, 1_000_000), Format::Cbz);
    assert!(
        long >= small + 2 * 1_000_000 / (64 * 1024),
        "{small} {long}"
    );
    let many = bytes_looks("many pages", &comic(40, 1_000), Format::Cbz);
    assert!(many >= small + 38, "{small} {many}");
    let facts = comic(3, 100_000);
    looks("comic facts", |options| {
        options
            .open_info_reader(Cursor::new(&facts), Format::Cbz)
            .map(|_| ())
    });
}

#[cfg(feature = "epub")]
#[test]
fn an_epub_is_stopped() {
    let container = br#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="b.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = br#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#;
    let page = "<html><body><p>text</p></body></html>".as_bytes().to_vec();
    let bytes = zip_of(&[
        ("META-INF/container.xml", container.to_vec()),
        ("b.opf", opf.to_vec()),
        ("a.xhtml", page.clone()),
        ("b.xhtml", page),
    ]);
    bytes_looks("epub", &bytes, Format::Epub);
    looks("epub facts", |options| {
        options
            .open_info_reader(Cursor::new(&bytes), Format::Epub)
            .map(|_| ())
    });
}

#[cfg(feature = "web")]
#[test]
fn a_text_book_is_stopped() {
    let html = b"<html><body><h1>a</h1><p>text</p></body></html>";
    bytes_looks("html", html, Format::Html);
}

#[test]
fn a_cancelled_token_stops_before_the_file_is_read() {
    let token = CancelToken::new();
    token.cancel();
    let options = OpenOptions::default().with_cancel_token(Some(token));
    let missing = std::env::temp_dir().join("hayate-kumihan-no-such-book.epub");
    for kind in [
        options.open(&missing).map(|_| ()),
        options.open_info(&missing).map(|_| ()),
    ]
    .map(|result| result.unwrap_err().kind())
    {
        assert_eq!(kind, ErrorKind::Cancelled);
    }
}

#[cfg(feature = "mobi")]
#[test]
fn a_mobi_book_is_stopped() {
    for (what, bytes) in [
        (
            "mobi6",
            &include_bytes!("../tests/fixtures/sample.mobi")[..],
        ),
        ("kf8", include_bytes!("../tests/fixtures/sample.azw3")),
        ("huff", include_bytes!("../tests/fixtures/sample-huff.mobi")),
    ] {
        bytes_looks(what, bytes, Format::Mobi);
        looks(what, |options| {
            options
                .open_info_reader(Cursor::new(bytes), Format::Mobi)
                .map(|_| ())
        });
    }
}

/// Enough lines that the parsing of a text has many more looks than the
/// reading of its bytes.
fn lines(line: &str, count: usize) -> Vec<u8> {
    format!("{line}\n").repeat(count).into_bytes()
}

#[cfg(all(feature = "aozora", feature = "markup"))]
#[test]
fn the_parsing_of_a_text_is_stopped_between_lines() {
    for (what, bytes, format) in [
        (
            "aozora",
            // The first lines up to an empty one are the title and author.
            [b"t\nauthor\n\n".to_vec(), lines("吾輩は猫である。", 2_000)].concat(),
            Format::Aozora,
        ),
        ("markdown", lines("text\n", 2_000), Format::Markdown),
        ("org", lines("text", 2_000), Format::Org),
    ] {
        let looks = bytes_looks(what, &bytes, format);
        assert!(looks >= 2_000, "{what}: {looks}");
    }
}

#[cfg(feature = "documents")]
#[test]
fn a_long_rtf_is_stopped_by_the_amount_parsed() {
    let rtf =
        |paragraphs: usize| format!("{{\\rtf1 {}}}", "word\\par ".repeat(paragraphs)).into_bytes();
    let small = bytes_looks("small rtf", &rtf(10), Format::Rtf);
    let long = bytes_looks("long rtf", &rtf(100_000), Format::Rtf);
    // The text is 900 KB: one look for every 64 KiB of it.
    assert!(long >= small + 900_000 / (64 * 1024), "{small} {long}");
}
