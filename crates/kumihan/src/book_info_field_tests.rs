//! 書誌の欄（シリーズ）を、本を開く時と書誌だけを読む時の両方で確かめる。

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

#[cfg(feature = "epub")]
fn epub(metadata: &str) -> Vec<u8> {
    let container = "<container><rootfiles><rootfile full-path=\"p.opf\" \
        media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let opf = format!(
        "<package version=\"3.0\"><metadata>{metadata}</metadata><manifest>\
         <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/>\
         </manifest><spine><itemref idref=\"c\"/></spine></package>"
    );
    zip_of(&[
        ("META-INF/container.xml", container),
        ("p.opf", opf.as_str()),
        ("c.xhtml", "<html><body><p>text</p></body></html>"),
    ])
}

fn both_metadata(bytes: &[u8], format: Format) -> [Metadata; 2] {
    [
        open_bytes(bytes, format).unwrap().metadata().clone(),
        open_info_reader(Cursor::new(bytes), format)
            .unwrap()
            .metadata()
            .clone(),
    ]
}

#[cfg(feature = "epub")]
#[test]
fn a_calibre_series_is_read_unless_the_book_declares_a_collection() {
    let calibre = "<meta name=\"calibre:series\" content=\"連作 &amp; 外伝\"/>\
        <meta name=\"calibre:series_index\" content=\"2.5\"/>";
    for metadata in both_metadata(&epub(calibre), Format::Epub) {
        assert_eq!(metadata.series.as_deref(), Some("連作 & 外伝"));
        assert_eq!(metadata.series_index.as_deref(), Some("2.5"));
    }
    // 番号は、名前を取った側の物だけを使う。
    let both = format!("{calibre}<meta property=\"belongs-to-collection\">叢書</meta>");
    for metadata in both_metadata(&epub(&both), Format::Epub) {
        assert_eq!(metadata.series.as_deref(), Some("叢書"));
        assert_eq!(metadata.series_index, None);
    }
}
