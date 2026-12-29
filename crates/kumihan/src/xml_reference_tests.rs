//! XML の字の文字参照と CDATA を、書誌と本文の読みが落とさないことを確かめる。

use std::io::{Cursor, Write};

use crate::formats::Format;
use crate::{open_bytes, open_info_reader, Metadata};

fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, text) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// 本として開いた時と、書誌だけを読んだ時の、題と書誌。
fn both(bytes: &[u8], format: Format) -> [(&'static str, String, Metadata); 2] {
    let book = open_bytes(bytes, format).unwrap();
    let info = open_info_reader(Cursor::new(bytes), format).unwrap();
    [
        ("open", book.title().to_string(), book.metadata().clone()),
        (
            "open_info",
            info.title().to_string(),
            info.metadata().clone(),
        ),
    ]
}

#[cfg(feature = "epub")]
fn epub(opf: &str, more: &[(&str, &str)]) -> Vec<u8> {
    let container = "<container><rootfiles><rootfile full-path=\"p.opf\" \
        media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let mut entries = vec![
        ("META-INF/container.xml", container),
        ("p.opf", opf),
        ("c.xhtml", "<html><body><p>text</p></body></html>"),
    ];
    entries.extend_from_slice(more);
    zip_of(&entries)
}

#[cfg(feature = "epub")]
const MANIFEST: &str = "<manifest><item id=\"c\" href=\"c.xhtml\" \
    media-type=\"application/xhtml+xml\"/></manifest><spine><itemref idref=\"c\"/></spine>";

#[cfg(feature = "epub")]
#[test]
fn an_opf_keeps_references_and_cdata() {
    let opf = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE package [ <!ENTITY pub \"O&#39;Reilly\"> ]>\
         <package version=\"3.0\"><metadata>\
         <dc:title>Bread &amp; Butter</dc:title>\
         <dc:creator opf:file-as=\"Sons, Smith &amp;\">Smith &amp; Sons</dc:creator>\
         <dc:publisher>&pub;</dc:publisher>\
         <dc:subject><![CDATA[C&C]]></dc:subject>\
         <dc:description>&lt;p&gt;x&hellip;&nosuch;&lt;/p&gt;</dc:description>\
         <meta property=\"belongs-to-collection\">A &#x26; B</meta>\
         </metadata>{MANIFEST}</package>"
    );
    for (how, title, metadata) in both(&epub(&opf, &[]), Format::Epub) {
        assert_eq!(title, "Bread & Butter", "{how}");
        assert_eq!(metadata.titles, ["Bread & Butter"], "{how}");
        assert_eq!(metadata.creators, ["Smith & Sons"], "{how}");
        assert_eq!(
            metadata.creator_details[0].file_as.as_deref(),
            Some("Sons, Smith &"),
            "{how}"
        );
        assert_eq!(metadata.publisher.as_deref(), Some("O'Reilly"), "{how}");
        assert_eq!(metadata.subjects, ["C&C"], "{how}");
        assert_eq!(
            metadata.description.as_deref(),
            Some("<p>x…&nosuch;</p>"),
            "{how}"
        );
        assert_eq!(metadata.series.as_deref(), Some("A & B"), "{how}");
    }
}

#[cfg(feature = "epub")]
#[test]
fn an_identifier_of_metadata_xml_keeps_references() {
    let opf = format!("<package><metadata/>{MANIFEST}</package>");
    let metadata_xml = "<metadata><identifier>urn:a&amp;b</identifier></metadata>";
    let bytes = epub(&opf, &[("META-INF/metadata.xml", metadata_xml)]);
    for (how, _, metadata) in both(&bytes, Format::Epub) {
        assert_eq!(metadata.identifier.as_deref(), Some("urn:a&b"), "{how}");
    }
}

#[cfg(feature = "comic")]
#[test]
fn a_comic_info_keeps_references_and_cdata() {
    let info = "<ComicInfo><Title>Tom &amp; Jerry</Title>\
        <Writer>甲 &amp; 乙, <![CDATA[丙]]></Writer>\
        <Publisher>O&#39;Reilly</Publisher></ComicInfo>";
    let bytes = zip_of(&[("1.png", "one"), ("ComicInfo.xml", info)]);
    for (how, title, metadata) in both(&bytes, Format::Cbz) {
        assert_eq!(title, "Tom & Jerry", "{how}");
        assert_eq!(metadata.creators, ["甲 & 乙", "丙"], "{how}");
        assert_eq!(metadata.publisher.as_deref(), Some("O'Reilly"), "{how}");
    }
}

#[cfg(feature = "fb2")]
#[test]
fn an_fb2_keeps_references_and_cdata() {
    let fb2 = "<?xml version=\"1.0\"?><FictionBook><description><title-info>\
        <author><first-name>A&amp;B</first-name><last-name><![CDATA[C&D]]></last-name></author>\
        <book-title>Tom &amp; Jerry</book-title></title-info></description>\
        <body><section><title><p>one &amp; two</p></title>\
        <p>x &lt; y <![CDATA[<z>]]> <a href=\"http://e/?a=1&amp;b=2\">l</a></p>\
        </section></body></FictionBook>";
    for (how, title, metadata) in both(fb2.as_bytes(), Format::Fb2) {
        assert_eq!(title, "Tom & Jerry", "{how}");
        assert_eq!(metadata.creators, ["A&B C&D"], "{how}");
    }
    let book = open_bytes(fb2.as_bytes(), Format::Fb2).unwrap();
    assert_eq!(book.toc[0].label, "one & two");
    let body = &book.chapters[0].xhtml;
    assert!(body.contains("x &lt; y &lt;z&gt;"), "{body}");
    assert!(body.contains("href=\"http://e/?a=1&amp;b=2\""), "{body}");
}

#[cfg(feature = "documents")]
#[test]
fn a_docx_keeps_references_and_cdata() {
    let core = "<coreProperties><dc:title>Tom &amp; Jerry</dc:title>\
        <dc:creator><![CDATA[C&D]]></dc:creator></coreProperties>";
    let document = "<w:document><w:body><w:p><w:r><w:t>x &lt; y <![CDATA[<z>]]></w:t>\
        </w:r></w:p></w:body></w:document>";
    let bytes = zip_of(&[("word/document.xml", document), ("docProps/core.xml", core)]);
    for (how, title, metadata) in both(&bytes, Format::Docx) {
        assert_eq!(title, "Tom & Jerry", "{how}");
        assert_eq!(metadata.creators, ["C&D"], "{how}");
    }
    let book = open_bytes(&bytes, Format::Docx).unwrap();
    let body = &book.chapters[0].xhtml;
    assert!(body.contains("x &lt; y &lt;z&gt;"), "{body}");
}

#[cfg(feature = "documents")]
#[test]
fn an_odt_keeps_references_and_cdata() {
    let meta = "<office:document-meta><office:meta><dc:title>Tom &amp; Jerry</dc:title>\
        <dc:creator><![CDATA[C&D]]></dc:creator></office:meta></office:document-meta>";
    let content = "<office:document-content><office:body><office:text>\
        <text:p>x &lt; y <![CDATA[<z>]]></text:p>\
        </office:text></office:body></office:document-content>";
    let bytes = zip_of(&[("content.xml", content), ("meta.xml", meta)]);
    for (how, title, metadata) in both(&bytes, Format::Odt) {
        assert_eq!(title, "Tom & Jerry", "{how}");
        assert_eq!(metadata.creators, ["C&D"], "{how}");
    }
    let book = open_bytes(&bytes, Format::Odt).unwrap();
    let body = &book.chapters[0].xhtml;
    assert!(body.contains("x &lt; y &lt;z&gt;"), "{body}");
}

#[cfg(feature = "fb2")]
#[test]
fn an_fb2_body_stops_expanding_at_the_budget() {
    let wide = "&b;".repeat(100);
    let fb2 = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE FictionBook [ <!ENTITY a \"{wide}\"> \
         <!ENTITY b \"&a;\"> ]><FictionBook><body><section><p>&a;</p></section></body></FictionBook>"
    );
    let book = open_bytes(fb2.as_bytes(), Format::Fb2).unwrap();
    assert!(book.chapters[0].xhtml.len() < 40 * 1024 * 1024);
}

#[cfg(feature = "epub")]
#[test]
fn a_reference_in_the_toc_attribute_of_the_spine_is_read_like_the_id() {
    // 種類では目次と分からない項目を、`toc` の id だけで引く。
    let opf = "<package version=\"3.0\"><metadata/><manifest>\
        <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/>\
        <item id=\"a&amp;b\" href=\"t.ncx\" media-type=\"text/xml\"/></manifest>\
        <spine toc=\"a&amp;b\"><itemref idref=\"c\"/></spine></package>";
    let ncx = "<ncx><navMap><navPoint><navLabel><text>one</text></navLabel>\
        <content src=\"c.xhtml\"/></navPoint></navMap></ncx>";
    let book = open_bytes(&epub(opf, &[("t.ncx", ncx)]), Format::Epub).unwrap();
    let labels: Vec<_> = book
        .toc()
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    assert_eq!(labels, ["one"]);
}
