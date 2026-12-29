//! 書誌の欄（シリーズ、日付、表紙）を、本を開く時と書誌だけを読む時の両方で確かめる。

use std::io::{Cursor, Write};

use crate::formats::Format;
use crate::{open_bytes, open_info_reader, BookWarningKind, Metadata};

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
fn epub(metadata: &str, manifest: &str, more: &[(&str, &str)]) -> Vec<u8> {
    let container = "<container><rootfiles><rootfile full-path=\"p.opf\" \
        media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let opf = format!(
        "<package version=\"3.0\"><metadata>{metadata}</metadata><manifest>\
         <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/>{manifest}\
         </manifest><spine><itemref idref=\"c\"/></spine></package>"
    );
    let mut entries = vec![
        ("META-INF/container.xml", container),
        ("p.opf", opf.as_str()),
    ];
    if !more.iter().any(|(name, _)| *name == "c.xhtml") {
        entries.push(("c.xhtml", "<html><body><p>text</p></body></html>"));
    }
    entries.extend_from_slice(more);
    zip_of(&entries)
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
    for metadata in both_metadata(&epub(calibre, "", &[]), Format::Epub) {
        assert_eq!(metadata.series.as_deref(), Some("連作 & 外伝"));
        assert_eq!(metadata.series_index.as_deref(), Some("2.5"));
    }
    // 番号は、名前を取った側の物だけを使う。
    let both = format!("{calibre}<meta property=\"belongs-to-collection\">叢書</meta>");
    for metadata in both_metadata(&epub(&both, "", &[]), Format::Epub) {
        assert_eq!(metadata.series.as_deref(), Some("叢書"));
        assert_eq!(metadata.series_index, None);
    }
}

#[cfg(feature = "comic")]
#[test]
fn a_comic_info_date_is_given_as_far_as_it_is_known() {
    for (fields, date) in [
        ("<Year>2024</Year>", "2024"),
        ("<Year>2024</Year><Month>5</Month>", "2024-05"),
        (
            "<Year>2024</Year><Month>5</Month><Day>3</Day>",
            "2024-05-03",
        ),
        (
            "<Day>29</Day><Month>2</Month><Year>2024</Year>",
            "2024-02-29",
        ),
        ("<Year>2023</Year><Month>2</Month><Day>29</Day>", "2023-02"),
        ("<Year>1900</Year><Month>2</Month><Day>29</Day>", "1900-02"),
        ("<Year>2024</Year><Month>4</Month><Day>31</Day>", "2024-04"),
        ("<Year>2024</Year><Month>13</Month><Day>1</Day>", "2024"),
        ("<Year>2024</Year><Month>-1</Month>", "2024"),
        ("<Year>2024</Year><Day>3</Day>", "2024"),
        ("<Year>24</Year><Month>5</Month>", "24"),
    ] {
        let info = format!("<ComicInfo>{fields}</ComicInfo>");
        let bytes = zip_of(&[("1.png", "one"), ("ComicInfo.xml", &info)]);
        for metadata in both_metadata(&bytes, Format::Cbz) {
            assert_eq!(metadata.date.as_deref(), Some(date), "{fields}");
        }
    }
    let bytes = zip_of(&[
        ("1.png", "one"),
        ("ComicInfo.xml", "<ComicInfo><Month>5</Month></ComicInfo>"),
    ]);
    for metadata in both_metadata(&bytes, Format::Cbz) {
        assert_eq!(metadata.date, None);
    }
}

#[cfg(feature = "epub")]
#[test]
fn an_opf_that_stands_on_its_own_gives_its_facts() {
    let opf = |reference: &str, manifest: &str| {
        format!(
            "<?xml version=\"1.0\"?><package version=\"2.0\"><metadata>\
             <dc:title>題 &amp; 副題</dc:title><dc:creator>甲</dc:creator>\
             <meta name=\"calibre:series\" content=\"連作\"/></metadata>{manifest}\
             <guide><reference type=\"cover\" href=\"{reference}\"/></guide></package>"
        )
    };
    // calibre の OPF は manifest を持たず、表紙を guide だけに書く。
    let info = crate::opf_info(opf("cover%20image.jpg", "").as_bytes()).unwrap();
    assert_eq!(info.title(), "題 & 副題");
    assert_eq!(info.metadata().creators, ["甲"]);
    assert_eq!(info.metadata().series.as_deref(), Some("連作"));
    assert_eq!(info.format(), None);
    assert_eq!(info.chapter_count(), None);
    let cover = info.cover().unwrap();
    assert_eq!(cover.href(), "cover image.jpg");
    assert_eq!(cover.media_type(), "image/jpeg");
    assert!(cover.bytes().is_none() && info.is_cover_known() && info.warnings().is_empty());

    // manifest の表紙は guide より先。
    let manifest = "<manifest><item id=\"v\" href=\"./img/a.png\" media-type=\"image/png\" \
        properties=\"cover-image\"/></manifest>";
    let info = crate::opf_info(opf("b.jpg", manifest).as_bytes()).unwrap();
    assert_eq!(info.cover().unwrap().href(), "img/a.png");

    for outside in [
        "../a.jpg",
        "a/../../b.jpg",
        "%2e%2e/a.jpg",
        "/etc/a.jpg",
        "%2fetc/a.jpg",
        "..\\a.jpg",
        "http://example.com/a.jpg",
        "file:///a.jpg",
        "data:image/png;base64,AAAA",
        "C:\\a.jpg",
        "C%3A/a.jpg",
        "file%3a/a.jpg",
        ".",
        "",
    ] {
        let info = crate::opf_info(opf(outside, "").as_bytes()).unwrap();
        assert!(info.cover().is_none(), "{outside}");
        assert_eq!(info.warnings().len(), 1, "{outside}");
    }

    // BOM つきの UTF-16。
    let mut utf16 = vec![0xFF, 0xFE];
    utf16.extend(opf("a.jpg", "").encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(crate::opf_info(&utf16).unwrap().title(), "題 & 副題");
    // BOM の無い UTF-16。
    for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
        let no_bom: Vec<u8> = opf("a.jpg", "").encode_utf16().flat_map(bytes).collect();
        assert_eq!(crate::opf_info(&no_bom).unwrap().title(), "題 & 副題");
    }
    // XML 宣言が言う符号。
    let declared = |label: &str, title: &[u8]| {
        let mut bytes =
            format!("<?xml version='1.0' encoding='{label}'?><package><metadata><dc:title>")
                .into_bytes();
        bytes.extend_from_slice(title);
        bytes.extend_from_slice(b"</dc:title></metadata></package>");
        crate::opf_info(&bytes).unwrap().title().to_string()
    };
    assert_eq!(declared("windows-1252", b"caf\xe9"), "café");
    assert_eq!(declared("gbk", b"\xd6\xd0"), "中");
    assert_eq!(declared("shift_jis", "題".as_bytes()), "題");
    // 読み方の決まっていない古い符号の名前は、無いのと同じに扱う。
    assert_eq!(declared("iso-2022-kr", b"Title"), "Title");
    assert!(!info_of_fixed(&opf("a.jpg", "")));

    assert!(crate::opf_info(b"<package><metadata></package>").is_err());
}

#[cfg(feature = "epub")]
fn info_of_fixed(opf: &str) -> bool {
    crate::opf_info(opf.as_bytes())
        .unwrap()
        .is_fixed_layout()
        .unwrap()
}

#[cfg(feature = "epub")]
#[test]
fn an_epub_whose_documents_are_utf_16_is_read() {
    let utf16 = |text: &str| -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    };
    let container = "<container><rootfiles><rootfile full-path=\"p.opf\" \
        media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let opf = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><package version=\"3.0\">\
        <metadata><dc:title>題</dc:title></metadata><manifest>\
        <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/>\
        <item id=\"n\" href=\"n.ncx\" media-type=\"application/x-dtbncx+xml\"/>\
        </manifest><spine toc=\"n\"><itemref idref=\"c\"/></spine></package>";
    let ncx = "<ncx><navMap><navPoint><navLabel><text>章</text></navLabel>\
        <content src=\"c.xhtml\"/></navPoint></navMap></ncx>";
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("META-INF/container.xml", utf16(container)),
        ("p.opf", utf16(opf)),
        ("n.ncx", utf16(ncx)),
        ("c.xhtml", b"<html><body><p>text</p></body></html>".to_vec()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let book = open_bytes(&bytes, Format::Epub).unwrap();
    assert_eq!(book.title(), "題");
    assert_eq!(book.toc[0].label, "章");
    let info = open_info_reader(Cursor::new(&bytes), Format::Epub).unwrap();
    assert_eq!(info.title(), "題");
}

#[cfg(feature = "epub")]
#[test]
fn a_cover_the_archive_does_not_hold_is_not_a_cover() {
    let manifest = "<item id=\"v\" href=\"gone.png\" media-type=\"image/png\" \
        properties=\"cover-image\"/>";
    let bytes = epub("", manifest, &[]);
    let book = open_bytes(&bytes, Format::Epub).unwrap();
    assert!(book.cover().is_none());
    let missing = |warnings: &[crate::BookWarning]| {
        warnings
            .iter()
            .filter(|w| w.kind == BookWarningKind::ResourceMissing)
            .count()
    };
    assert_eq!(missing(book.warnings()), 1);
    let info = open_info_reader(Cursor::new(&bytes), Format::Epub).unwrap();
    assert!(info.cover().is_none() && info.is_cover_known());
    assert_eq!(missing(info.warnings()), 1);
}

#[cfg(feature = "epub")]
#[test]
fn a_page_gives_its_chapter_and_start() {
    let chapter = format!("<html><body><p>{}</p></body></html>", "字".repeat(4000));
    let bytes = epub("", "", &[("c.xhtml", &chapter)]);
    let book = std::sync::Arc::new(open_bytes(&bytes, Format::Epub).unwrap());
    let mut session = crate::Engine::new().session(book).unwrap();
    let pages = session
        .layout_chapter(0, &crate::LayoutSettings::default())
        .unwrap()
        .pages;
    assert!(pages.len() > 1);
    for page in &pages {
        assert_eq!(page.chapter_index(), page.range().chapter_index());
        assert_eq!(page.start(), page.range().start());
    }
}

/// UTF-8 の 2 バイトの形にもなる 2 バイトの符号の字は、宣言の符号で読む。
#[cfg(feature = "epub")]
#[test]
fn two_byte_east_asian_bytes_that_also_read_as_utf_8_follow_the_declaration() {
    let title = |label: &str, title: &[u8]| {
        let mut bytes =
            format!("<?xml version='1.0' encoding='{label}'?><package><metadata><dc:title>")
                .into_bytes();
        bytes.extend_from_slice(title);
        bytes.extend_from_slice(b"</dc:title></metadata></package>");
        crate::opf_info(&bytes).unwrap().title().to_string()
    };
    let expected = encoding_rs::GBK.decode(b"\xc2\xa1").0;
    assert_eq!(title("gbk", b"\xc2\xa1"), expected);
    // 3 バイトの形の字がある UTF-8 は、宣言を直し忘れた本として UTF-8 と読む。
    assert_eq!(title("gbk", "é題".as_bytes()), "é題");
    // 東アジアの符号でなければ、UTF-8 のまま。
    assert_eq!(title("windows-1252", "é".as_bytes()), "é");
}

#[cfg(feature = "epub")]
#[test]
fn references_in_ids_and_an_encrypted_table_in_utf_16_are_read() {
    let long = "x".repeat(70_000);
    let metadata = format!("<meta name=\"cover\" content=\"{long}&#65;\"/>");
    let manifest = format!("<item id=\"{long}A\" href=\"a.png\" media-type=\"image/png\"/>");
    let bytes = epub(&metadata, &manifest, &[("a.png", "png")]);
    let info = open_info_reader(Cursor::new(&bytes), Format::Epub).unwrap();
    assert_eq!(info.cover().map(|cover| cover.href()), Some("a.png"));

    let encryption = "<encryption xmlns:enc=\"e\"><enc:EncryptedData>\
        <enc:EncryptionMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#aes256-cbc\"/>\
        <enc:CipherData><enc:CipherReference URI=\"c.xhtml\"/></enc:CipherData>\
        </enc:EncryptedData></encryption>";
    let mut utf16 = vec![0xFF, 0xFE];
    utf16.extend(encryption.encode_utf16().flat_map(u16::to_le_bytes));
    let container = "<container><rootfiles><rootfile full-path=\"p.opf\" \
        media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let opf = "<package version=\"3.0\"><metadata/><manifest>\
        <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/></manifest>\
        <spine><itemref idref=\"c\"/></spine></package>";
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("META-INF/container.xml", container.as_bytes()),
        ("p.opf", opf.as_bytes()),
        ("META-INF/encryption.xml", &utf16),
        ("c.xhtml", b"<html><body><p>text</p></body></html>"),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let info = open_info_reader(Cursor::new(&bytes), Format::Epub).unwrap();
    assert_eq!(info.protection(), crate::info::Protection::Drm);
}
