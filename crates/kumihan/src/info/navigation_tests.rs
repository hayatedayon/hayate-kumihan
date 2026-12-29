//! [`OpenOptions::with_navigation`] を指定した `open_info` は、目次について
//! 開いた本と同じものを返す。

use std::io::{Cursor, Write};

use super::*;
use crate::open_bytes;
use crate::BookWarningKind;
use crate::CancelToken;
use crate::ErrorKind;
use crate::Limit;

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn png() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend(3u32.to_be_bytes());
    bytes.extend(4u32.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

fn with_navigation() -> OpenOptions {
    OpenOptions::default().with_navigation(true)
}

fn info_of(bytes: &[u8], format: Format) -> BookInfo {
    with_navigation()
        .open_info_reader(Cursor::new(bytes), format)
        .unwrap()
}

/// 2 つの読みで同じになる部分。フラグメントを指す行の文字位置は、
/// 開いた本だけが知っている。
fn without_offsets(entries: &[TocEntry]) -> Vec<TocEntry> {
    let mut entries = entries.to_vec();
    for entry in &mut entries {
        if entry.fragment.is_some() {
            entry.char_offset = None;
        }
    }
    entries
}

fn toc_warnings(warnings: &[BookWarning]) -> Vec<BookWarning> {
    warnings
        .iter()
        .filter(|warning| {
            matches!(
                warning.kind,
                BookWarningKind::TocUnreadable
                    | BookWarningKind::TocTargetMissing
                    | BookWarningKind::LimitReached(Limit::TocEntries)
            )
        })
        .cloned()
        .collect()
}

fn assert_navigation_matches(bytes: &[u8], format: Format, what: &str) -> BookInfo {
    let info = info_of(bytes, format);
    let book = with_navigation().open_bytes(bytes, format).unwrap();
    let navigation = info.navigation().expect(what);
    assert_eq!(navigation.toc(), without_offsets(book.toc()), "{what}: toc");
    assert_eq!(
        navigation.landmarks(),
        without_offsets(book.landmarks()),
        "{what}: landmarks"
    );
    assert_eq!(
        navigation.page_list(),
        without_offsets(book.page_list()),
        "{what}: page list"
    );
    let mut guide = book.guide().to_vec();
    for entry in &mut guide {
        if entry.fragment.is_some() {
            entry.char_offset = None;
        }
    }
    assert_eq!(navigation.guide(), guide, "{what}: guide");
    let chapters: Vec<_> = navigation
        .chapters()
        .iter()
        .map(|c| (c.href(), c.linear(), c.spine_index(), c.idref()))
        .collect();
    if !matches!(format, Format::Cbz) {
        let opened: Vec<_> = book
            .chapters()
            .map(|c| (c.href(), c.linear(), c.spine_index(), c.idref()))
            .collect();
        assert_eq!(chapters, opened, "{what}: chapters");
    }
    assert_eq!(info.chapter_count(), Some(chapters.len()), "{what}: count");
    assert_eq!(
        toc_warnings(info.warnings()),
        toc_warnings(book.warnings()),
        "{what}: warnings"
    );
    info
}

#[cfg(feature = "epub")]
mod epub {
    use super::*;

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles>
<rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
<rootfile full-path="OEBPS/second.opf" media-type="application/oebps-package+xml"/>
</rootfiles>
</container>"#;

    const PAGE: &str = r#"<html><body><h1 id="a">一</h1><p id="b c">本文</p></body></html>"#;

    const NAV_ITEM: &str =
        r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#;
    const NCX_ITEM: &str =
        r#"<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#;

    /// `items` は manifest に足し、`spine` は spine 要素の全体。
    fn opf(items: &str, spine: &str, guide: &str) -> String {
        format!(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>棚の本</dc:title><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="text/%E7%AB%A0%202.xhtml" media-type="application/xhtml+xml"/>
<item id="c3" href="c3.xhtml" media-type="application/xhtml+xml"/>
<item id="gone" href="gone.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="p.png" media-type="image/png"/>
<item id="extra" href="extra.xhtml" media-type="application/xhtml+xml"/>
{items}
</manifest>
{spine}
{guide}
</package>"#
        )
    }

    const SPINE: &str = r#"<spine toc="ncx"><itemref idref="c1"/><itemref idref="nowhere"/><itemref idref="img"/><itemref idref="gone"/><itemref idref="c2" linear="no"/><itemref idref="c3"/></spine>"#;

    fn nav(toc: &str, more: &str) -> String {
        format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol>{toc}</ol></nav>{more}</body></html>"#
        )
    }

    fn full_nav() -> String {
        nav(
            r##"<li><a href="c1.xhtml">一</a><ol><li><a href="c1.xhtml#a">一の一</a></li></ol></li>
<li><a href="text/%E7%AB%A0%202.xhtml#b%20c">二</a></li>
<li><a href="gone.xhtml">無い章</a></li>
<li><a href="extra.xhtml">並びの外</a></li>
<li><a href="#here">目次の中</a></li>
<li><a href="https://example.org/a">外</a></li>
<li><span>見出し</span><ol><li><a href="c3.xhtml#none">三</a></li></ol></li>"##,
            r##"<nav epub:type="landmarks"><ol><li><a epub:type="toc" href="nav.xhtml">目次</a></li>
<li><a epub:type="bodymatter" href="c1.xhtml#a">本文</a></li>
<li><a href="absent.xhtml">無い</a></li></ol></nav>
<nav epub:type="page-list"><ol><li><a href="c1.xhtml#a">1</a></li><li><a href="c3.xhtml">2</a></li></ol></nav>"##,
        )
    }

    const NCX: &str = r#"<?xml version="1.0"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap>
<navPoint id="n1"><navLabel><text>NCX の一</text></navLabel><content src="c1.xhtml"/>
<navPoint id="n2"><navLabel><text>NCX の一の一</text></navLabel><content src="c1.xhtml#a"/></navPoint>
</navPoint>
<navPoint id="n3"><navLabel><text>NCX の三</text></navLabel><content src="c3.xhtml"/></navPoint>
</navMap></ncx>"#;

    const GUIDE: &str = r#"<guide><reference type="text" title="本文" href="c1.xhtml#a"/><reference type="toc" title="目次" href="nav.xhtml"/></guide>"#;

    /// spine に章が 3 つ（2 つめは本流の外）と画像 1 つと欠けた文書 1 つがある本。
    /// package document は引数のもの。
    fn epub_of(opf: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let image = png();
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/c1.xhtml", PAGE.as_bytes()),
            ("OEBPS/text/章 2.xhtml", PAGE.as_bytes()),
            ("OEBPS/c3.xhtml", PAGE.as_bytes()),
            ("OEBPS/extra.xhtml", PAGE.as_bytes()),
            ("OEBPS/p.png", &image),
        ];
        entries.extend_from_slice(extra);
        zip_bytes(&entries)
    }

    fn both() -> Vec<u8> {
        let items = format!("{NAV_ITEM}{NCX_ITEM}");
        epub_of(
            &opf(&items, SPINE, GUIDE),
            &[
                ("OEBPS/nav.xhtml", full_nav().as_bytes()),
                ("OEBPS/toc.ncx", NCX.as_bytes()),
            ],
        )
    }

    #[test]
    fn a_nav_document_reads_as_in_the_opened_book() {
        let info = assert_navigation_matches(&both(), Format::Epub, "both");
        let navigation = info.navigation().unwrap();
        assert_eq!(navigation.toc()[0].label, "一");
        assert_eq!(navigation.toc()[1].level, 1);
        assert_eq!(navigation.toc()[0].char_offset.map(|o| o.get()), Some(0));
        assert_eq!(navigation.toc()[1].char_offset, None);
        assert_eq!(navigation.toc()[2].chapter_index, Some(1));
        let spine: Vec<_> = navigation
            .chapters()
            .iter()
            .map(|c| (c.spine_index(), c.linear()))
            .collect();
        assert_eq!(spine, [(0, true), (3, false), (4, true)]);
        assert_eq!(navigation.landmarks().len(), 3);
        assert_eq!(navigation.page_list().len(), 2);
        assert_eq!(navigation.guide().len(), 2);
        assert!(!toc_warnings(info.warnings()).is_empty());
    }

    #[test]
    fn an_ncx_or_nav_alone_or_neither_reads_as_in_the_opened_book() {
        let ncx = epub_of(
            &opf(NCX_ITEM, SPINE, ""),
            &[("OEBPS/toc.ncx", NCX.as_bytes())],
        );
        let info = assert_navigation_matches(&ncx, Format::Epub, "NCX only");
        assert_eq!(info.navigation().unwrap().toc()[0].label, "NCX の一");

        let nav_only = epub_of(
            &opf(NAV_ITEM, SPINE, ""),
            &[("OEBPS/nav.xhtml", full_nav().as_bytes())],
        );
        assert_navigation_matches(&nav_only, Format::Epub, "nav only");

        let neither = epub_of(&opf("", "<spine><itemref idref=\"c1\"/></spine>", ""), &[]);
        let info = assert_navigation_matches(&neither, Format::Epub, "neither");
        assert!(info.navigation().unwrap().toc().is_empty());
    }

    #[test]
    fn a_nav_without_contents_falls_back_to_the_ncx() {
        let empty = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>無し</p></body></html>"#;
        let items = format!("{NAV_ITEM}{NCX_ITEM}");
        // spine が指す場合と、メディアの型で見つける場合。
        for spine in [
            SPINE,
            "<spine><itemref idref=\"c1\"/><itemref idref=\"c3\"/></spine>",
        ] {
            let bytes = epub_of(
                &opf(&items, spine, ""),
                &[
                    ("OEBPS/nav.xhtml", empty.as_bytes()),
                    ("OEBPS/toc.ncx", NCX.as_bytes()),
                ],
            );
            let info = assert_navigation_matches(&bytes, Format::Epub, spine);
            assert_eq!(info.navigation().unwrap().toc()[0].label, "NCX の一");
        }
    }

    #[test]
    fn a_nav_that_cannot_be_read_is_said_as_the_opened_book_says_it() {
        let items = NAV_ITEM;
        let missing = epub_of(&opf(items, SPINE, ""), &[]);
        let broken = epub_of(
            &opf(items, SPINE, ""),
            &[("OEBPS/nav.xhtml", b"<html><nav" as &[u8])],
        );
        let encryption = r#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/><enc:CipherData><enc:CipherReference URI="OEBPS/nav.xhtml"/></enc:CipherData></enc:EncryptedData></encryption>"#;
        let listed = epub_of(
            &opf(items, SPINE, ""),
            &[
                ("OEBPS/nav.xhtml", full_nav().as_bytes()),
                ("META-INF/encryption.xml", encryption.as_bytes()),
            ],
        );
        for (what, bytes) in [("missing", missing), ("broken", broken), ("listed", listed)] {
            assert_navigation_matches(&bytes, Format::Epub, what);
        }
    }

    #[test]
    fn contents_past_the_limit_and_nested_deeply_are_cut_as_in_the_opened_book() {
        let long = "<li><a href=\"c1.xhtml\">x</a></li>".repeat(10_001);
        let deep = format!(
            "{}<li><a href=\"c3.xhtml\">底</a></li>{}",
            "<li><a href=\"c1.xhtml\">段</a><ol>".repeat(300),
            "</ol></li>".repeat(300)
        );
        for (what, toc) in [("long", long), ("deep", deep)] {
            let bytes = epub_of(
                &opf(NAV_ITEM, SPINE, ""),
                &[("OEBPS/nav.xhtml", nav(&toc, "").as_bytes())],
            );
            let info = assert_navigation_matches(&bytes, Format::Epub, what);
            assert!(!info.navigation().unwrap().toc().is_empty());
        }
    }

    #[test]
    fn each_rendition_gives_its_own_contents() {
        let second = opf(NAV_ITEM, "<spine><itemref idref=\"c3\"/></spine>", "");
        let bytes = epub_of(
            &opf(NAV_ITEM, SPINE, ""),
            &[
                ("OEBPS/second.opf", second.as_bytes()),
                ("OEBPS/nav.xhtml", full_nav().as_bytes()),
            ],
        );
        let options = with_navigation().with_rendition_index(Some(1));
        let info = options
            .open_info_reader(Cursor::new(&bytes), Format::Epub)
            .unwrap();
        let chapters = info.navigation().unwrap().chapters();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].href(), "OEBPS/c3.xhtml");
    }

    #[test]
    fn contents_that_are_not_asked_for_are_not_read() {
        let bytes = both();
        let info = open_info_reader(Cursor::new(&bytes), Format::Epub).unwrap();
        assert!(info.navigation().is_none());
        assert!(info.warnings().is_empty());
        let book = open_bytes(&bytes, Format::Epub).unwrap();
        assert!(book.info().navigation().is_none());
    }

    /// 目次の文書を読んだかは、無圧縮で大きくした文書のときの読んだ量で分かる。
    #[test]
    fn the_navigation_document_is_read_only_when_asked_for() {
        let big = format!("{}{}", full_nav(), " ".repeat(200_000));
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, text) in [
            ("META-INF/container.xml", CONTAINER),
            ("OEBPS/content.opf", opf(NAV_ITEM, SPINE, "").as_str()),
            ("OEBPS/c1.xhtml", PAGE),
            ("OEBPS/nav.xhtml", big.as_str()),
        ] {
            zip.start_file(name, stored).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        for asked in [false, true] {
            let mut read = 0;
            let counting = crate::info::tests::Counting::new(&bytes, bytes.len() as u64, &mut read);
            let options = OpenOptions::default().with_navigation(asked);
            options.open_info_reader(counting, Format::Epub).unwrap();
            assert_eq!(read > 200_000, asked, "{read}");
        }
    }

    #[test]
    fn a_protected_book_gives_no_contents() {
        let encryption = r#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes256-cbc"/><enc:CipherData><enc:CipherReference URI="OEBPS/c1.xhtml"/></enc:CipherData></enc:EncryptedData></encryption>"#;
        let bytes = epub_of(
            &opf(NAV_ITEM, SPINE, ""),
            &[
                ("OEBPS/nav.xhtml", full_nav().as_bytes()),
                ("META-INF/encryption.xml", encryption.as_bytes()),
            ],
        );
        let info = info_of(&bytes, Format::Epub);
        assert_eq!(info.protection(), Protection::Drm);
        assert!(info.navigation().is_none());
    }

    #[test]
    fn the_path_and_the_reader_say_the_same() {
        let dir = std::env::temp_dir().join(format!("hayate-info-nav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = both();
        // EPUB を収めた `.zip` も同じ道を通る。
        for (name, format) in [("a.epub", Format::Epub), ("a.zip", Format::Zip)] {
            if format == Format::Zip && !cfg!(feature = "aozora") {
                continue;
            }
            let path = dir.join(name);
            std::fs::write(&path, &bytes).unwrap();
            let read = info_of(&bytes, format);
            assert!(read.navigation().is_some(), "{name}");
            assert_eq!(with_navigation().open_info(&path).unwrap(), read, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancelling_while_the_contents_are_read_is_an_error() {
        let bytes = both();
        let token = CancelToken::new();
        let options = with_navigation().with_cancel_token(token.clone());
        token.cancel();
        let error = options
            .open_info_reader(Cursor::new(&bytes), Format::Epub)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }
}

#[cfg(feature = "comic")]
#[test]
fn a_comic_lists_its_pages_and_no_contents() {
    let image = png();
    let bytes = zip_bytes(&[("10.png", &image), ("2.png", &image), ("1.png", &image)]);
    let info = assert_navigation_matches(&bytes, Format::Cbz, "cbz");
    let navigation = info.navigation().unwrap();
    assert!(navigation.toc().is_empty());
    let pages: Vec<_> = navigation
        .chapters()
        .iter()
        .map(|c| (c.href(), c.linear(), c.spine_index(), c.idref()))
        .collect();
    assert_eq!(
        pages,
        [
            ("1.png", true, 0, None),
            ("2.png", true, 1, None),
            ("10.png", true, 2, None)
        ]
    );
    let opened = open_bytes(&bytes, Format::Cbz).unwrap();
    let opened: Vec<_> = opened
        .fixed_layout_pages()
        .iter()
        .map(|page| (page.href.clone(), page.linear, page.spine_index))
        .collect();
    let read: Vec<_> = navigation
        .chapters()
        .iter()
        .map(|c| (c.href().to_string(), c.linear(), c.spine_index()))
        .collect();
    assert_eq!(read, opened);
}

#[cfg(feature = "mobi")]
mod mobi {
    use super::*;

    const MOBI6: &[u8] = include_bytes!("../../tests/fixtures/sample.mobi");
    const KF8: [(&str, &[u8]); 4] = [
        (
            "sample.azw3",
            include_bytes!("../../tests/fixtures/sample.azw3"),
        ),
        (
            "sample-dual.azw3",
            include_bytes!("../../tests/fixtures/sample-dual.azw3"),
        ),
        (
            "sample-huff-kf8.azw3",
            include_bytes!("../../tests/fixtures/sample-huff-kf8.azw3"),
        ),
        (
            "sample-contents.azw3",
            include_bytes!("../../tests/fixtures/sample-contents.azw3"),
        ),
    ];

    fn chapters_of(info: &BookInfo) -> Vec<(String, bool, usize)> {
        info.navigation()
            .unwrap()
            .chapters()
            .iter()
            .map(|c| (c.href().to_string(), c.linear(), c.spine_index()))
            .collect()
    }

    /// 開いた本の目次から、文字の位置を除いた物。
    fn without_positions(toc: &[TocEntry]) -> Vec<TocEntry> {
        let mut toc = toc.to_vec();
        for entry in &mut toc {
            entry.char_offset = None;
        }
        toc
    }

    /// 目次を頼んでも、ほかの書誌は頼まないときと同じ（章の数は分かる）。
    fn assert_facts_as_without(bytes: &[u8], info: &BookInfo, what: &str) {
        let mut facts = info.clone();
        facts.navigation = None;
        facts.chapter_count = None;
        let without = open_info_reader(Cursor::new(bytes), Format::Mobi).unwrap();
        assert_eq!(facts, without, "{what}");
    }

    #[test]
    fn contents_of_kf8_read_in_part_are_those_of_the_opened_book() {
        for (name, bytes) in KF8 {
            let info = info_of(bytes, Format::Mobi);
            let book = open_bytes(bytes, Format::Mobi).unwrap();
            let navigation = info.navigation().expect(name);
            assert_eq!(navigation.toc(), without_positions(book.toc()), "{name}");
            let opened: Vec<_> = book
                .chapters()
                .map(|c| (c.href().to_string(), c.linear(), c.spine_index()))
                .collect();
            assert_eq!(chapters_of(&info), opened, "{name}");
            assert_eq!(info.chapter_count(), Some(opened.len()), "{name}");
            assert_facts_as_without(bytes, &info, name);
        }
    }

    #[test]
    fn contents_of_kf8_are_read_without_the_text() {
        let (_, clear) = KF8[3];
        let mut bytes = clear.to_vec();
        let record0 = u32::from_be_bytes(bytes[78..82].try_into().unwrap()) as usize;
        // どの読み手も知らない圧縮の番号。本文を読めば失敗する。
        bytes[record0..record0 + 2].copy_from_slice(&9u16.to_be_bytes());
        assert!(open_bytes(&bytes, Format::Mobi).is_err());
        let info = info_of(&bytes, Format::Mobi);
        assert_eq!(info.navigation(), info_of(clear, Format::Mobi).navigation());
        assert!(info.warnings().is_empty());
    }

    #[test]
    fn mobi6_is_opened_for_its_contents() {
        let info = info_of(MOBI6, Format::Mobi);
        let book = open_bytes(MOBI6, Format::Mobi).unwrap();
        assert_eq!(info.navigation().unwrap().toc(), book.toc());
        let mut facts = info.clone();
        facts.navigation = None;
        // 全部開いて読んだ書誌は、表紙も警告も開いた本と同じだと言う。
        assert!(facts.has_all_warnings() && facts.is_cover_known());
        assert_eq!(facts, book.info());
    }

    /// どの確認の所で取り消しても、取り消しの誤りになる。
    #[test]
    fn cancelling_while_kf8_is_read_in_part_is_an_error() {
        let bytes = KF8[0].1;
        let read = |at: usize| {
            let token = crate::CancelToken::new();
            let options = crate::OpenOptions::default()
                .with_navigation(true)
                .with_cancel_token(token);
            crate::cancel::tests::cancelling_at(at, || {
                options.open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Mobi)
            })
        };
        let (whole, looks) = read(usize::MAX);
        assert!(whole.unwrap().navigation().is_some());
        for at in 1..=looks {
            let error = read(at).0.expect_err("cancelled");
            assert_eq!(error.kind(), crate::ErrorKind::Cancelled, "at look {at}");
        }
    }

    /// 壊した本でも panic せず、開けるならその目次と同じものを返す。
    #[test]
    fn damaged_kf8_contents_are_those_of_the_opened_book_or_none() {
        let (_, clear) = KF8[0];
        let check = |damaged: &[u8], what: &str| {
            let found = std::panic::catch_unwind(|| {
                with_navigation().open_info_reader(Cursor::new(damaged), Format::Mobi)
            });
            let Ok(found) = found else {
                panic!("{what}");
            };
            let Some(navigation) = found.ok().and_then(|info| info.navigation().cloned()) else {
                return;
            };
            let Ok(Ok(book)) = std::panic::catch_unwind(|| open_bytes(damaged, Format::Mobi))
            else {
                return;
            };
            let opened = without_positions(book.toc());
            assert_eq!(without_positions(navigation.toc()), opened, "{what}");
            assert_eq!(navigation.chapters().len(), book.chapters().len(), "{what}");
        };
        for length in 0..clear.len() {
            check(&clear[..length], &format!("cut at {length}"));
        }
        for at in 0..clear.len() {
            for byte in [0, 1, 0x80, 0xff] {
                let mut damaged = clear.to_vec();
                damaged[at] = byte;
                check(&damaged, &format!("{byte} at {at}"));
            }
        }
    }

    /// 見出しと表紙は読めて、本文は読めない。
    #[test]
    fn a_book_whose_text_cannot_be_read_still_gives_its_facts() {
        let mut bytes = MOBI6.to_vec();
        let record0 = u32::from_be_bytes(bytes[78..82].try_into().unwrap()) as usize;
        // どの読み手も知らない圧縮の番号。
        bytes[record0..record0 + 2].copy_from_slice(&9u16.to_be_bytes());
        assert!(open_bytes(&bytes, Format::Mobi).is_err());
        let without = open_info_reader(Cursor::new(&bytes), Format::Mobi).unwrap();
        let with = info_of(&bytes, Format::Mobi);
        assert!(with.navigation().is_none());
        assert_eq!(with.warnings().len(), 1);
        assert_eq!(with.warnings()[0].kind, BookWarningKind::TocUnreadable);
        let mut facts = with.clone();
        facts.warnings = Vec::new();
        assert_eq!(facts, without);
    }
}

#[cfg(feature = "pdf")]
#[test]
fn an_encrypted_pdf_gives_no_contents_without_its_password() {
    let bytes = crate::pdf::tests::encrypted_pdf(b"open");
    let info = info_of(&bytes, Format::Pdf);
    assert_eq!(info.protection(), Protection::PasswordRequired);
    assert!(info.navigation().is_none());
    let options = with_navigation().with_password(String::from("open"));
    let info = options
        .open_info_reader(Cursor::new(&bytes), Format::Pdf)
        .unwrap();
    let book = options.open_bytes(&bytes, Format::Pdf).unwrap();
    assert_eq!(info.navigation().unwrap().toc(), book.toc());
    assert_eq!(info.chapter_count(), Some(book.chapters().len()));
}

#[cfg(all(feature = "comic", feature = "aozora"))]
#[test]
fn a_comic_under_the_zip_name_lists_its_pages() {
    let image = png();
    let bytes = zip_bytes(&[("2.png", &image), ("1.png", &image)]);
    let info = info_of(&bytes, Format::Zip);
    let pages: Vec<_> = info
        .navigation()
        .unwrap()
        .chapters()
        .iter()
        .map(|c| c.href())
        .collect();
    assert_eq!(pages, ["1.png", "2.png"]);
}

#[test]
fn a_text_book_reads_as_the_opened_book() {
    if !cfg!(feature = "web") {
        return;
    }
    let html = "<html><head><title>題</title></head><body><h1>一</h1><p>本文</p></body></html>";
    let info = info_of(html.as_bytes(), Format::Html);
    let book = open_bytes(html.as_bytes(), Format::Html).unwrap();
    let navigation = info.navigation().unwrap();
    assert_eq!(navigation.toc(), book.toc());
    assert_eq!(info.chapter_count(), Some(navigation.chapters().len()));
}
