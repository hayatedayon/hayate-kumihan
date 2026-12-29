//! Opening a book from a reader gives what opening its bytes gives.

use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use crate::formats::Format;
use crate::{open_bytes, open_reader, Book, CancelToken, ErrorKind, OpenOptions};

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn same(bytes: Vec<u8>, format: Format) {
    let facts = |book: &Book| {
        let mut images: Vec<String> = book.images.keys().cloned().collect();
        images.sort();
        format!(
            "{:?} {:?} {:?} {:?} {:?} {images:?} {:?}",
            book.title,
            book.format,
            book.chapters
                .iter()
                .map(|c| (&c.href, &c.xhtml))
                .collect::<Vec<_>>(),
            book.toc,
            book.fixed_layout_pages.len(),
            book.warnings(),
        )
    };
    let from_bytes = open_bytes(&bytes, format).unwrap();
    // The reader is left in the middle: the book is read from its beginning.
    let mut reader = Cursor::new(bytes);
    reader.seek(SeekFrom::Start(3)).unwrap();
    let from_reader = open_reader(reader, format).unwrap();
    assert_eq!(facts(&from_reader), facts(&from_bytes), "{format:?}");
}

#[cfg(feature = "epub")]
#[test]
fn an_epub() {
    let container = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
    let bytes = zip_of(&[
        ("META-INF/container.xml", container),
        ("p.opf", opf),
        ("c.xhtml", b"<html><body><p>text</p></body></html>"),
    ]);
    same(bytes, Format::Epub);
}

#[cfg(feature = "comic")]
#[test]
fn a_comic() {
    same(zip_of(&[("1.png", b"one"), ("2.png", b"two")]), Format::Cbz);
}

#[cfg(feature = "web")]
#[test]
fn a_format_that_is_read_whole() {
    let html = b"<html><head><title>t</title></head><body><h1>a</h1></body></html>";
    same(html.to_vec(), Format::Html);
}

/// A reader of more bytes than any text book may hold, without holding them.
#[cfg(feature = "web")]
#[derive(Default)]
struct Endless(u64);

#[cfg(feature = "web")]
impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        buf.fill(b' ');
        self.0 += buf.len() as u64;
        assert!(self.0 < 64 * 1024 * 1024, "read on past the limit");
        Ok(buf.len())
    }
}

#[cfg(feature = "web")]
impl Seek for Endless {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Ok(0)
    }
}

#[cfg(feature = "web")]
#[test]
fn reading_stops_at_the_limit_of_the_format() {
    let error = open_reader(Endless::default(), Format::Html).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LimitExceeded);
}

#[test]
fn a_cancelled_token_stops_it() {
    let token = CancelToken::new();
    token.cancel();
    let error = OpenOptions::default()
        .with_cancel_token(Some(token))
        .open_reader(Cursor::new(b"text".to_vec()), Format::Aozora)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
}

/// Fails one read, the `at`-th, and works again after it.
#[cfg(any(
    feature = "epub",
    feature = "comic",
    feature = "pdf",
    feature = "mobi",
    feature = "kfx"
))]
struct FailsOnce {
    inner: Cursor<Vec<u8>>,
    reads: usize,
    at: usize,
    failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(any(
    feature = "epub",
    feature = "comic",
    feature = "pdf",
    feature = "mobi",
    feature = "kfx"
))]
impl Read for FailsOnce {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reads += 1;
        if self.reads == self.at {
            self.failed
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "the storage failed",
            ));
        }
        // Small pieces, so that there are many reads to fail.
        let len = buf.len().min(64);
        self.inner.read(&mut buf[..len])
    }
}

#[cfg(any(
    feature = "epub",
    feature = "comic",
    feature = "pdf",
    feature = "mobi",
    feature = "kfx"
))]
impl Seek for FailsOnce {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(position)
    }
}

/// Whichever read fails, the opening is an [`ErrorKind::Io`] and not a book
/// with parts missing.
#[cfg(any(feature = "epub", feature = "comic"))]
fn every_failed_read_fails_the_opening(bytes: &[u8], format: Format) {
    for at in 1.. {
        let failed = std::sync::Arc::default();
        let reader = FailsOnce {
            inner: Cursor::new(bytes.to_vec()),
            reads: 0,
            at,
            failed: std::sync::Arc::clone(&failed),
        };
        let result = open_reader(reader, format);
        if !failed.load(std::sync::atomic::Ordering::Relaxed) {
            assert!(result.is_ok() && at > 3, "{at}");
            break;
        }
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Io, "{format:?} {at}");
    }
}

#[cfg(feature = "comic")]
#[test]
fn a_comic_from_a_reader_that_fails_once() {
    let bytes = zip_of(&[("1.png", &[1; 500]), ("2.png", &[2; 500])]);
    every_failed_read_fails_the_opening(&bytes, Format::Cbz);
}

#[cfg(feature = "epub")]
#[test]
fn an_epub_from_a_reader_that_fails_once() {
    let container = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/><item id="p" href="p.png" media-type="image/png"/></manifest><spine><itemref idref="c"/></spine></package>"#;
    let bytes = zip_of(&[
        ("META-INF/container.xml", container),
        ("p.opf", opf),
        ("c.xhtml", b"<html><body><p>text</p></body></html>"),
        ("p.png", &[3; 500]),
    ]);
    every_failed_read_fails_the_opening(&bytes, Format::Epub);
}

#[cfg(feature = "comic")]
#[test]
fn facts_from_a_reader_that_fails_once() {
    let bytes = zip_of(&[("1.png", &[1; 500]), ("2.png", &[2; 500])]);
    for at in 1.. {
        let failed = std::sync::Arc::default();
        let reader = FailsOnce {
            inner: Cursor::new(bytes.clone()),
            reads: 0,
            at,
            failed: std::sync::Arc::clone(&failed),
        };
        let result = crate::open_info_reader(reader, Format::Cbz);
        if !failed.load(std::sync::atomic::Ordering::Relaxed) {
            assert!(result.is_ok() && at > 1, "{at}");
            break;
        }
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Io, "{at}");
    }
}

/// 本を開かずに情報を読むときも、どの読み込みの失敗も [`ErrorKind::Io`] になる。
/// 目次を頼まないときと頼むときの両方を確かめる。
#[cfg(any(feature = "pdf", feature = "mobi"))]
fn every_failed_read_fails_the_facts(bytes: &[u8], format: Format) {
    for navigation in [false, true] {
        let options = OpenOptions::default().with_navigation(navigation);
        for at in 1.. {
            let failed = std::sync::Arc::default();
            let reader = FailsOnce {
                inner: Cursor::new(bytes.to_vec()),
                reads: 0,
                at,
                failed: std::sync::Arc::clone(&failed),
            };
            let result = options.open_info_reader(reader, format);
            if !failed.load(std::sync::atomic::Ordering::Relaxed) {
                assert!(result.is_ok() && at > 1, "{format:?} {navigation} {at}");
                break;
            }
            let kind = result.map(|_| ()).map_err(|error| error.kind());
            assert_eq!(kind, Err(ErrorKind::Io), "{format:?} {navigation} {at}");
        }
    }
}

#[cfg(feature = "pdf")]
#[test]
fn facts_of_a_pdf_from_a_reader_that_fails_once() {
    use lopdf::{dictionary, Document, Object};
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    every_failed_read_fails_the_facts(&bytes, Format::Pdf);
    every_failed_read_fails_the_path_facts(&bytes, "pdf", Format::Pdf);
}

#[cfg(feature = "mobi")]
#[test]
fn facts_of_a_kf8_book_from_a_reader_that_fails_once() {
    let bytes = include_bytes!("../tests/fixtures/sample-contents.azw3");
    every_failed_read_fails_the_facts(bytes, Format::Mobi);
    every_failed_read_fails_the_path_facts(bytes, "azw3", Format::Mobi);
}

/// パスから本を開かずに情報を読むときも、どの読み込みの失敗も [`ErrorKind::Io`] になる。
#[cfg(any(feature = "pdf", feature = "mobi", feature = "kfx"))]
pub(crate) fn every_failed_read_fails_the_path_facts(bytes: &[u8], ext: &str, format: Format) {
    let path =
        std::env::temp_dir().join(format!("kumihan-fails-once-{}.{ext}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    for navigation in [false, true] {
        let options = OpenOptions::default().with_navigation(navigation);
        for at in 1.. {
            let failed = std::sync::Arc::default();
            let source = || {
                Ok(FailsOnce {
                    inner: Cursor::new(bytes.to_vec()),
                    reads: 0,
                    at,
                    failed: std::sync::Arc::clone(&failed),
                })
            };
            let result = crate::info::read_path_from(&path, &options, &source);
            if !failed.load(std::sync::atomic::Ordering::Relaxed) {
                assert!(result.is_ok() && at > 1, "{format:?} {navigation} {at}");
                break;
            }
            let kind = result.map(|_| ()).map_err(|error| error.kind());
            assert_eq!(kind, Err(ErrorKind::Io), "{format:?} {navigation} {at}");
        }
    }
    std::fs::remove_file(&path).unwrap();
}
