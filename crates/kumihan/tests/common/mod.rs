//! 細工した入力を使うテストの共通の道具。入力は、テストの中で小さく作る。
#![allow(dead_code)]

use hayate_kumihan::{Book, Engine, LayoutSettings, Page};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

pub struct EpubItem<'a> {
    pub id: &'a str,
    pub href: &'a str,
    pub media: &'a str,
}

/// `OEBPS/` の下に `files` を置いた EPUB のバイト列を作る。
/// `items` が manifest、`spine` が読む順（id）。
pub fn epub_bytes(
    title: &str,
    items: &[EpubItem],
    spine: &[&str],
    files: &[(&str, Vec<u8>)],
) -> Vec<u8> {
    let manifest: String = items
        .iter()
        .map(|i| {
            format!(
                r#"<item id="{}" href="{}" media-type="{}"/>"#,
                i.id, i.href, i.media
            )
        })
        .collect();
    let spine: String = spine
        .iter()
        .map(|id| format!(r#"<itemref idref="{id}"/>"#))
        .collect();
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>{title}</dc:title><dc:language>ja</dc:language></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    );
    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        zip.start_file("META-INF/container.xml", deflated).unwrap();
        zip.write_all(CONTAINER.as_bytes()).unwrap();
        zip.start_file("OEBPS/content.opf", deflated).unwrap();
        zip.write_all(opf.as_bytes()).unwrap();
        for (name, data) in files {
            zip.start_file(format!("OEBPS/{name}"), deflated).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf
}

pub fn xhtml(head: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>t</title>{head}</head><body>{body}</body></html>"#
    )
}

/// 章 1 つだけの EPUB。
pub fn single_chapter_epub(title: &str, head: &str, body: &str) -> Vec<u8> {
    epub_bytes(
        title,
        &[EpubItem {
            id: "c1",
            href: "c1.xhtml",
            media: "application/xhtml+xml",
        }],
        &["c1"],
        &[("c1.xhtml", xhtml(head, body).into_bytes())],
    )
}

/// 一時ファイルに書き、終わったら消す。
pub struct TempBook(pub PathBuf);

impl TempBook {
    pub fn new(tag: &str, ext: &str, bytes: &[u8]) -> TempBook {
        let path =
            std::env::temp_dir().join(format!("hayate-hostile-{}-{tag}.{ext}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        TempBook(path)
    }
}

impl Drop for TempBook {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 1 冊を開いて組む。開けないときは `Err` の文字列を返す。
pub fn open_and_layout(
    tag: &str,
    ext: &str,
    bytes: &[u8],
    settings: &LayoutSettings,
) -> (Result<Book, String>, Vec<Page>, Vec<String>, Duration) {
    let file = TempBook::new(tag, ext, bytes);
    let mut engine = Engine::new();
    let start = Instant::now();
    match engine.open_book(&file.0) {
        Ok(book) => {
            let pages = engine.layout(&book, settings);
            let errors = engine.take_layout_errors();
            (Ok(book), pages, errors, start.elapsed())
        }
        Err(e) => (Err(e.to_string()), Vec::new(), Vec::new(), start.elapsed()),
    }
}

pub fn small_settings() -> LayoutSettings {
    LayoutSettings {
        page_width: 400.0,
        page_height: 600.0,
        margin: 40.0,
        font_size: 28.0,
        max_layout_threads: 1,
        ..LayoutSettings::default()
    }
}
