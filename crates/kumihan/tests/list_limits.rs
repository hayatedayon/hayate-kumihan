//! 書誌と目次の並びの上限。開く道は超えた分を落として 1 回知らせ、組み立てる側は誤りにする。
#![cfg(feature = "epub")]
mod common;

use std::io::Write;

use common::*;
use hayate_kumihan::book::Metadata;
use hayate_kumihan::{
    formats::list_epub_renditions, open, open_info, BookBuilder, BookWarning, BookWarningKind,
    ErrorKind, Limit, OpenOptions, TocItem,
};

/// `dc:subject` と `dc:creator` が `count` 個ずつある本。
fn epub_with(count: usize) -> Vec<u8> {
    let many: String = (0..count)
        .map(|i| format!("<dc:subject>s{i}</dc:subject><dc:creator>c{i}</dc:creator>"))
        .collect();
    // 題の欄を閉じて、後ろに足す。
    single_chapter_epub(&format!("t</dc:title>{many}<dc:title>u"), "", "<p>a</p>")
}

fn of_metadata(warnings: &[BookWarning]) -> usize {
    warnings
        .iter()
        .filter(|w| w.kind == BookWarningKind::LimitReached(Limit::MetadataEntries))
        .count()
}

#[test]
fn a_book_over_the_limit_of_the_metadata_is_cut_and_told_once_on_both_paths() {
    for (count, warned) in [(256, 0), (257, 1), (600, 1)] {
        let file = TempBook::new("list-limits", "epub", &epub_with(count));
        let book = open(&file.0).unwrap();
        let info = open_info(&file.0).unwrap();
        for (metadata, warnings) in [
            (book.metadata(), book.warnings()),
            (info.metadata(), info.warnings()),
        ] {
            assert_eq!(metadata.subjects.len(), 256, "{count}");
            assert_eq!(metadata.creators.len(), 256, "{count}");
            assert_eq!(metadata.creator_details.len(), 256, "{count}");
            assert_eq!(of_metadata(warnings), warned, "{count}");
        }
        assert_eq!(book.warnings(), info.warnings(), "{count}");
    }
}

/// `count` 個の版を挙げる本。版はどれも同じ package を指し、最後の版だけが `en` を名乗る。
/// `subjects` 個の `dc:subject` を持つ。
fn epub_with_renditions(count: usize, subjects: usize) -> Vec<u8> {
    let rootfiles: String = (0..count)
        .map(|i| {
            let language = if i + 1 == count { "en" } else { "ja" };
            format!(
                r#"<rootfile full-path="p.opf" media-type="application/oebps-package+xml" rendition:language="{language}"/>"#
            )
        })
        .collect();
    let container = format!(
        r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:rendition="http://www.idpf.org/2013/rendition"><rootfiles>{rootfiles}</rootfiles></container>"#
    );
    let subjects: String = (0..subjects)
        .map(|i| format!("<dc:subject>s{i}</dc:subject>"))
        .collect();
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title>{subjects}</metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#
    );
    zip_of(&[
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", &container),
        ("p.opf", &opf),
        ("c.xhtml", &xhtml("", "<p>a</p>")),
    ])
}

#[test]
fn renditions_over_the_limit_are_cut_and_told_once_on_both_paths() {
    for (count, subjects, warned) in [(64, 0, 0), (65, 0, 1), (200, 0, 1), (65, 257, 1)] {
        let file = TempBook::new(
            "rendition-limit",
            "epub",
            &epub_with_renditions(count, subjects),
        );
        let book = open(&file.0).unwrap();
        let info = open_info(&file.0).unwrap();
        for (renditions, warnings) in [
            (book.renditions(), book.warnings()),
            (info.renditions(), info.warnings()),
        ] {
            assert_eq!(renditions.len(), 64, "{count}");
            assert_eq!(of_metadata(warnings), warned, "{count}");
        }
        assert_eq!(book.warnings(), info.warnings(), "{count}");
        assert_eq!(list_epub_renditions(&file.0).unwrap().len(), 64);
    }
}

#[test]
fn a_rendition_over_the_limit_is_not_chosen() {
    let file = TempBook::new("rendition-choice", "epub", &epub_with_renditions(65, 0));
    let with_language = OpenOptions::default().with_prefer_language("en");
    let book = with_language.open(&file.0).unwrap();
    assert!(book.renditions()[0].selected);
    let past = OpenOptions::default().with_rendition_index(64);
    let error = past.open(&file.0).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Corrupt, "{error}");
}

fn builder() -> BookBuilder {
    BookBuilder::new().chapter_html("c.xhtml", xhtml("", "<p>a</p>"))
}

#[test]
fn a_builder_refuses_lists_over_the_limit() {
    let subjects = |count: usize| {
        let mut metadata = Metadata::default();
        metadata.subjects = vec!["s".into(); count];
        builder().metadata(metadata).build()
    };
    let sets = |count: usize| {
        let mut metadata = Metadata::default();
        metadata.accessibility.access_mode_sufficient = vec![vec!["textual".into(); count]];
        builder().metadata(metadata).build()
    };
    let entries = |count: usize, add: fn(BookBuilder, TocItem) -> BookBuilder| {
        (0..count)
            .fold(builder(), |book, _| add(book, TocItem::new("x", "c.xhtml")))
            .build()
    };
    for built in [subjects(256), sets(256)] {
        assert_eq!(of_metadata(built.unwrap().warnings()), 0);
    }
    for add in [
        BookBuilder::toc_entry,
        BookBuilder::landmark,
        BookBuilder::page_list_entry,
    ] {
        assert!(entries(10_000, add).is_ok());
        let error = entries(10_001, add).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{error}");
    }
    for built in [subjects(257), sets(257)] {
        let error = built.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{error}");
        assert!(error.to_string().contains("257"), "{error}");
    }
}

/// 開く道と書誌だけを読む道で、目次が `entries` 件で、`limit` の知らせを 1 回出すことを確かめる。
#[cfg(any(feature = "aozora", feature = "fb2", feature = "web"))]
fn assert_told_once(ext: &str, data: &[u8], limit: Limit, entries: usize, creators: usize) {
    let file = TempBook::new("list-limits-format", ext, data);
    let book = open(&file.0).unwrap();
    let info = open_info(&file.0).unwrap();
    assert_eq!(book.toc().len(), entries, "{ext}");
    assert_eq!(book.metadata().creators.len(), creators, "{ext}");
    assert_eq!(info.metadata().creators.len(), creators, "{ext}");
    for warnings in [book.warnings(), info.warnings()] {
        let told = warnings
            .iter()
            .filter(|w| w.kind == BookWarningKind::LimitReached(limit))
            .count();
        assert_eq!(told, 1, "{ext}: {warnings:?}");
    }
    assert_eq!(book.warnings(), info.warnings(), "{ext}");
}

#[cfg(feature = "aozora")]
#[test]
fn the_headings_of_an_aozora_text_over_the_limit_are_told() {
    let text: String = (0..2_001)
        .map(|i| format!("見出し{i}［＃「見出し{i}」は大見出し］\n本文\n"))
        .collect();
    let text = format!("題\n著者\n\n{text}");
    assert_told_once("txt", text.as_bytes(), Limit::TocEntries, 2_000, 1);
}

#[cfg(feature = "fb2")]
#[test]
fn the_authors_of_an_fb2_book_over_the_limit_are_told() {
    let authors: String = (0..257)
        .map(|i| format!("<author><nickname>a{i}</nickname></author>"))
        .collect();
    let text = format!(
        r#"<?xml version="1.0"?><FictionBook><description><title-info>{authors}<book-title>t</book-title></title-info></description><body><section><title><p>h</p></title><p>a</p></section></body></FictionBook>"#
    );
    assert_told_once("fb2", text.as_bytes(), Limit::MetadataEntries, 1, 256);
}

#[cfg(feature = "web")]
#[test]
fn the_headings_of_an_html_file_over_the_limit_are_told() {
    let body: String = (0..10_001).map(|i| format!("<h1>h{i}</h1>")).collect();
    let text = format!("<!DOCTYPE html><html><body>{body}</body></html>");
    assert_told_once("html", text.as_bytes(), Limit::TocEntries, 10_000, 0);
}

#[cfg(feature = "web")]
#[test]
fn the_lists_of_a_webpub_over_the_limit_are_told() {
    let webpub = |authors: usize, entries: usize| {
        let authors: Vec<String> = (0..authors).map(|i| format!(r#""a{i}""#)).collect();
        let entries = vec![r#"{"title":"x","href":"c.html"}"#; entries];
        let manifest = format!(
            r#"{{"metadata":{{"title":"t","author":[{}]}},"readingOrder":[{{"href":"c.html","type":"text/html"}}],"toc":[{}]}}"#,
            authors.join(","),
            entries.join(",")
        );
        zip_of(&[("manifest.json", &manifest), ("c.html", "<p>a</p>")])
    };
    assert_told_once("webpub", &webpub(257, 1), Limit::MetadataEntries, 1, 256);
    assert_told_once("webpub", &webpub(1, 10_001), Limit::TocEntries, 10_000, 1);
}

/// package に `metadata` と `guide` を足し、`toc` 件の目次を持つ本。
fn epub_with_lists(metadata: &str, toc: usize, guide: usize) -> Vec<u8> {
    let entries = "<li><a href=\"c.xhtml\">x</a></li>".repeat(toc);
    let nav = xhtml(
        "",
        &format!(
            r#"<nav xmlns:epub="http://www.idpf.org/2007/ops" epub:type="toc"><ol>{entries}</ol></nav>"#
        ),
    );
    let references = r#"<reference type="text" title="x" href="c.xhtml"/>"#.repeat(guide);
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title>{metadata}</metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/><item id="n" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/></manifest><spine><itemref idref="c"/></spine><guide>{references}</guide></package>"#
    );
    let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    zip_of(&[
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", container),
        ("p.opf", &opf),
        ("c.xhtml", &xhtml("", "<p>a</p>")),
        ("nav.xhtml", &nav),
    ])
}

#[test]
fn the_warnings_of_the_limits_come_in_the_same_order_on_both_paths() {
    let subjects: String = (0..257)
        .map(|i| format!("<dc:subject>s{i}</dc:subject>"))
        .collect();
    for (metadata, toc, guide) in [
        (subjects.as_str(), 10_001, 0),
        ("", 1, 10_001),
        (subjects.as_str(), 1, 10_001),
    ] {
        let file = TempBook::new("list-order", "epub", &epub_with_lists(metadata, toc, guide));
        let book = open(&file.0).unwrap();
        let info = OpenOptions::default()
            .with_navigation(true)
            .open_info(&file.0)
            .unwrap();
        assert_eq!(book.warnings(), info.warnings(), "{toc} {guide}");
        let expected = usize::from(!metadata.is_empty()) + 1;
        assert_eq!(book.warnings().len(), expected, "{:?}", book.warnings());
        assert!(book.toc().len() <= 10_000);
        assert!(info.navigation().unwrap().guide().len() <= 10_000);
    }
}

#[cfg(feature = "comic")]
#[test]
fn the_lists_of_a_comic_over_the_limit_are_told_on_both_paths() {
    let writers: Vec<String> = (0..257).map(|i| format!("w{i}")).collect();
    let info = format!(
        "<ComicInfo><Writer>{}</Writer></ComicInfo>",
        writers.join(",")
    );
    let data = zip_of_bytes(&[
        ("ComicInfo.xml", info.as_bytes()),
        ("p.png", &png_gray1(4, 4)),
    ]);
    let file = TempBook::new("list-comic", "cbz", &data);
    let book = open(&file.0).unwrap();
    let info = open_info(&file.0).unwrap();
    assert_eq!(book.metadata().creators.len(), 256);
    assert_eq!(info.metadata().creators.len(), 256);
    assert_eq!(of_metadata(book.warnings()), 1);
    assert_eq!(book.warnings(), info.warnings());
}

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    let files: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, data)| (*name, data.as_bytes()))
        .collect();
    zip_of_bytes(&files)
}

fn zip_of_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
    for (name, data) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
    bytes
}
