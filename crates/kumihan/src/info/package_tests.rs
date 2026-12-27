//! What `open_info` takes from the package document is what opening the book
//! takes: the chapters, the contents, the metadata and the cover.

use std::io::Write;

use crate::book::TocEntry;
use crate::BookInfo;
use crate::OpenOptions;

fn read_info(path: &std::path::Path) -> crate::Result<BookInfo> {
    OpenOptions::default().with_navigation(true).open_info(path)
}

fn chapters(info: &BookInfo) -> &[crate::ChapterInfo] {
    info.navigation().expect("navigation").chapters()
}

fn toc(info: &BookInfo) -> &[TocEntry] {
    info.navigation().expect("navigation").toc()
}

fn cover_href(info: &BookInfo) -> Option<&str> {
    info.cover().map(|cover| cover.href())
}

fn zip_file(name: &str, entries: &[(&str, &str)]) -> std::path::PathBuf {
    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = zip::write::SimpleFileOptions::default();
        for (entry_name, data) in entries {
            zip.start_file(*entry_name, opts).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }
    let path =
        std::env::temp_dir().join(format!("hayate-info-package-{}-{name}", std::process::id()));
    std::fs::write(&path, buf).unwrap();
    path
}

#[test]
fn a_package_is_read_without_the_chapters() {
    let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>遅延の本</dc:title>
<dc:creator opf:role="aut">著者</dc:creator>
<dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="chap2.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine page-progression-direction="rtl"><itemref idref="c1"/><itemref idref="c2" linear="no"/></spine>
</package>"#;
    let nav = r#"<html><body><nav><ol><li><a href="chap1.xhtml">第一章</a></li></ol></nav></body></html>"#;
    let path = zip_file(
        "lazy.epub",
        &[
            ("META-INF/container.xml", container),
            ("OEBPS/content.opf", opf),
            ("OEBPS/nav.xhtml", nav),
            ("OEBPS/chap1.xhtml", "<html><body><p>一</p></body></html>"),
            ("OEBPS/chap2.xhtml", "<html><body><p>二</p></body></html>"),
        ],
    );
    let info = read_info(&path).unwrap();
    assert_eq!(info.title(), "遅延の本");
    assert_eq!(info.metadata().creators, vec!["著者"]);
    assert_eq!(
        info.page_progression(),
        Some(crate::PageProgressionDirection::Rtl)
    );
    assert_eq!(chapters(&info).len(), 2);
    assert!(!chapters(&info)[1].linear());
    assert_eq!(toc(&info).len(), 1);
    assert_eq!(toc(&info)[0].chapter_index, Some(0));
    let _ = std::fs::remove_file(path);
}

const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

/// The chapters `open_info` lists are the chapters `epub::open`
/// builds: same href, `spine_index`, idref and `linear`, in the same order.
fn assert_same_chapters_as_book(name: &str, manifest: &str, spine: &str) -> Vec<usize> {
    let opf = format!(
        r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>章の一覧</dc:title></metadata>
<manifest>{manifest}</manifest>
<spine>{spine}</spine>
</package>"#
    );
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
    let page = "<html><body><p>本文</p></body></html>";
    let path = zip_file(
        name,
        &[
            ("META-INF/container.xml", CONTAINER),
            ("content.opf", &opf),
            ("a.xhtml", page),
            ("b.xhtml", page),
            ("p.svg", svg),
            ("q.svg", svg),
            ("sp ace.xhtml", page),
        ],
    );
    let book = crate::open(&path).unwrap();
    let info = read_info(&path).unwrap();
    let from_book: Vec<_> = book
        .chapters
        .iter()
        .map(|c| (c.href.clone(), c.spine_index, c.idref.clone(), c.linear))
        .collect();
    let from_info: Vec<_> = chapters(&info)
        .iter()
        .map(|c| {
            (
                c.href().to_string(),
                c.spine_index(),
                c.idref().map(str::to_string),
                c.linear(),
            )
        })
        .collect();
    assert_eq!(from_info, from_book);
    let _ = std::fs::remove_file(path);
    from_info.iter().map(|c| c.1).collect()
}

#[test]
fn chapters_match_the_book_for_a_plain_spine() {
    let spine_indices = assert_same_chapters_as_book(
        "plain.epub",
        r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
<item id="b" href="b.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<itemref idref="a"/><itemref idref="b" linear="no"/>"#,
    );
    assert_eq!(spine_indices, [0, 1]);
}

#[test]
fn chapters_match_the_book_with_unknown_itemrefs() {
    let spine_indices = assert_same_chapters_as_book(
        "ghost.epub",
        r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
<item id="b" href="b.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<itemref idref="ghost1"/><itemref idref="a"/><itemref idref="ghost2"/><itemref idref="b"/>"#,
    );
    // The itemrefs that name no manifest item are not counted.
    assert_eq!(spine_indices, [0, 1]);
}

#[test]
fn chapters_match_the_book_with_svg_items() {
    let spine_indices = assert_same_chapters_as_book(
        "svg.epub",
        r#"<item id="p" href="p.svg" media-type="image/svg+xml"/>
<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
<item id="q" href="q.svg" media-type="image/svg+xml"/>
<item id="png" href="x.png" media-type="image/png"/>
<item id="s" href="sp%20ace.xhtml" media-type="application/xhtml+xml"/>
<item id="gone" href="gone.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<itemref idref="p"/><itemref idref="nope"/><itemref idref="a"/><itemref idref="png"/><itemref idref="q"/><itemref idref="gone"/><itemref idref="s"/>"#,
    );
    // The raster image takes a spine position but is not a chapter, and
    // neither is the item whose document is not in the archive.
    assert_eq!(spine_indices, [0, 1, 3, 5]);
}

#[cfg(feature = "comic")]
#[test]
fn a_comic_info_lists_pages() {
    let path = zip_file(
        "lazy.cbz",
        &[
            (
                "ComicInfo.xml",
                "<ComicInfo><Title>漫画</Title><Writer>絵師</Writer></ComicInfo>",
            ),
            ("p10.jpg", "x"),
            ("p2.jpg", "x"),
            ("p1.jpg", "x"),
        ],
    );
    let info = read_info(&path).unwrap();
    assert_eq!(info.title(), "漫画");
    assert_eq!(info.metadata().creators, vec!["絵師"]);
    assert_eq!(
        chapters(&info).iter().map(|c| c.href()).collect::<Vec<_>>(),
        vec!["p1.jpg", "p2.jpg", "p10.jpg"]
    );
    assert_eq!(cover_href(&info), Some("p1.jpg"));
    let _ = std::fs::remove_file(path);
}

/// `cover-image` と `nav` を持つ項目が 2 つずつある本を、書く順を変えて 2 冊作り、
/// `epub::open` と `read_info` が同じ項目を選ぶことを確かめる。
fn two_cover_two_nav_book(name: &str, reversed: bool) -> std::path::PathBuf {
    let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let mut items = [
        // 表紙の 1 つ目は、対応していない型で、fallback の先の画像が表紙になる。
        r#"<item id="c1" href="cover1.tif" media-type="image/tiff" properties="cover-image" fallback="c1png"/>"#,
        r#"<item id="c1png" href="cover1.png" media-type="image/png"/>"#,
        r#"<item id="c2" href="cover2.png" media-type="image/png" properties="cover-image"/>"#,
        r#"<item id="n1" href="nav1.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#,
        r#"<item id="n2" href="nav2.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#,
    ];
    if reversed {
        items.reverse();
    }
    let opf = format!(
        r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>二重の本</dc:title></metadata>
<manifest>
<item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/>
{}
</manifest>
<spine><itemref idref="c"/></spine>
</package>"#,
        items.join("\n")
    );
    let nav = |label: &str| {
        format!(
            r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="chap.xhtml">{label}</a></li></ol></nav></body></html>"#
        )
    };
    zip_file(
        name,
        &[
            ("META-INF/container.xml", container),
            ("content.opf", &opf),
            ("chap.xhtml", "<html><body><p>本文</p></body></html>"),
            ("cover1.tif", "1"),
            ("cover1.png", "1"),
            ("cover2.png", "2"),
            ("nav1.xhtml", &nav("一つ目の目次")),
            ("nav2.xhtml", &nav("二つ目の目次")),
        ],
    )
}

#[test]
fn cover_and_nav_are_the_same_items_as_the_full_opening_picks() {
    for (name, reversed, cover, toc_label) in [
        ("two-items-fwd.epub", false, "cover1.png", "一つ目の目次"),
        ("two-items-rev.epub", true, "cover2.png", "二つ目の目次"),
    ] {
        let path = two_cover_two_nav_book(name, reversed);
        let book = crate::open(&path).unwrap();
        let info = read_info(&path).unwrap();
        // どちらの本でも、書かれた順の最初の項目（fallback をたどった先）が選ばれる。
        assert_eq!(book.cover.as_ref().map(|c| c.href.as_str()), Some(cover));
        assert_eq!(cover_href(&info), Some(cover), "{name}");
        let full: Vec<&str> = book.toc.iter().map(|e| e.label.as_str()).collect();
        let lazy: Vec<&str> = toc(&info).iter().map(|e| e.label.as_str()).collect();
        assert_eq!(full, [toc_label], "{name}");
        assert_eq!(lazy, full, "{name}");
        let _ = std::fs::remove_file(path);
    }
}

/// 表紙の項目の選び方を、代替（`fallback`）の付き方ごとに確かめる。
/// どの本でも、`epub::open` の `Book::cover` と `read_info` の `cover_href` が同じ項目を指す。
#[test]
fn cover_prefers_an_image_over_an_xhtml_fallback() {
    let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    // (名前, 表紙まわりの項目, 期待する href と media_type)
    let cases: [(&str, &str, (&str, &str)); 4] = [
        (
            "cover-xhtml-fallback.epub",
            r#"<item id="img" href="cover.png" media-type="image/png" properties="cover-image" fallback="page"/>
<item id="page" href="cover.xhtml" media-type="application/xhtml+xml"/>"#,
            ("cover.png", "image/png"),
        ),
        (
            "cover-no-fallback.epub",
            r#"<item id="img" href="cover.jpg" media-type="image/jpeg" properties="cover-image"/>"#,
            ("cover.jpg", "image/jpeg"),
        ),
        (
            "cover-xhtml-to-image.epub",
            r#"<item id="page" href="cover.xhtml" media-type="application/xhtml+xml" properties="cover-image" fallback="img"/>
<item id="img" href="cover.png" media-type="image/png"/>"#,
            ("cover.png", "image/png"),
        ),
        (
            // 鎖に画像が無いときは、これまでの `effective_item` の結果のまま。
            "cover-chain-without-image.epub",
            r#"<item id="tif" href="cover.tif" media-type="image/tiff" properties="cover-image" fallback="page"/>
<item id="page" href="cover.xhtml" media-type="application/xhtml+xml"/>"#,
            ("cover.xhtml", "application/xhtml+xml"),
        ),
    ];
    for (name, items, (href, media)) in cases {
        let opf = format!(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>表紙の本</dc:title></metadata>
<manifest>
<item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/>
{items}
</manifest>
<spine><itemref idref="c"/></spine>
</package>"#
        );
        let path = zip_file(
            name,
            &[
                ("META-INF/container.xml", container),
                ("content.opf", &opf),
                ("chap.xhtml", "<html><body><p>本文</p></body></html>"),
                ("cover.png", "1"),
                ("cover.jpg", "1"),
                ("cover.tif", "1"),
                ("cover.xhtml", "<html><body/></html>"),
            ],
        );
        let book = crate::open(&path).unwrap();
        let info = read_info(&path).unwrap();
        let cover = book.cover.as_ref().expect(name);
        assert_eq!(
            (cover.href.as_str(), cover.media_type.as_str()),
            (href, media),
            "{name}"
        );
        assert_eq!(cover_href(&info), Some(href), "{name}");
        let _ = std::fs::remove_file(path);
    }
}

/// An EPUB with the given package document, nav (or none), NCX (or none)
/// and extra files, opened through a path with the given name.
fn package_book(name: &str, opf: &str, extra: &[(&str, &str)]) -> std::path::PathBuf {
    let page = "<html><body><p id=\"a\">本文</p></body></html>";
    let mut entries: Vec<(&str, &str)> = vec![
        ("META-INF/container.xml", CONTAINER),
        ("content.opf", opf),
        ("a.xhtml", page),
        ("b.xhtml", page),
    ];
    entries.extend_from_slice(extra);
    zip_file(name, &entries)
}

fn opf_with(version: &str, metadata: &str, manifest: &str, spine: &str) -> String {
    format!(
        r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="{version}" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">{metadata}</metadata>
<manifest>{manifest}</manifest>
{spine}
</package>"#
    )
}

/// An EPUB 2 book has only an NCX. Its table of contents is the one the
/// full opening reads: same labels, levels, targets and fragments.
#[test]
fn an_ncx_only_epub2_has_the_table_of_contents_of_the_full_opening() {
    let opf = opf_with(
        "2.0",
        "<dc:title>NCX の本</dc:title><dc:identifier id=\"uid\">u</dc:identifier>",
        r#"<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
<item id="b" href="b.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<spine toc="ncx"><itemref idref="a"/><itemref idref="b"/></spine>"#,
    );
    let ncx = r##"<?xml version="1.0"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><navMap>
<navPoint id="p1" playOrder="1"><navLabel><text>第一部</text></navLabel><content src="a.xhtml"/>
<navPoint id="p2" playOrder="2"><navLabel><text>第一章</text></navLabel><content src="a.xhtml#a"/></navPoint>
</navPoint>
<navPoint id="p3" playOrder="3"><navLabel><text>第二部</text></navLabel><content src="b.xhtml"/></navPoint>
<navPoint id="p4" playOrder="4"><navLabel><text>外</text></navLabel><content src="https://example.com/x"/></navPoint>
</navMap></ncx>"##;
    let path = package_book("ncx-only.epub", &opf, &[("toc.ncx", ncx)]);
    let book = crate::open(&path).unwrap();
    let info = read_info(&path).unwrap();
    assert_eq!(book.toc.len(), 4);
    let shape = |toc: &[TocEntry]| {
        toc.iter()
            .map(|e| {
                (
                    e.label.clone(),
                    e.level,
                    e.href.clone(),
                    e.fragment.clone(),
                    e.chapter_index,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(toc(&info)), shape(&book.toc));
    assert_eq!(toc(&info)[1].level, 1);
    assert_eq!(toc(&info)[1].fragment.as_deref(), Some("a"));
    assert_eq!(toc(&info)[3].href, "https://example.com/x");
    // The position of a fragment needs the chapter's text, which the lazy
    // opening does not read. An entry without a fragment starts the chapter.
    assert_eq!(toc(&info)[0].char_offset, book.toc[0].char_offset);
    assert!(book.toc[1].char_offset.is_some());
    assert_eq!(toc(&info)[1].char_offset, None);
    let _ = std::fs::remove_file(path);
}

/// Several titles, creators, subjects and contributors, a publisher, a
/// date, a series, and a refining role and file-as: the metadata is what
/// the full opening reads.
#[test]
fn metadata_is_the_metadata_of_the_full_opening() {
    let metadata = r##"<dc:title>主題</dc:title><dc:title>副題</dc:title>
<dc:identifier id="uid">urn:uuid:1</dc:identifier>
<dc:language>ja</dc:language><dc:language>en</dc:language>
<dc:creator id="c1">山田 太郎</dc:creator><dc:creator id="c2">鈴木 花子</dc:creator>
<dc:contributor id="t1">佐藤 次郎</dc:contributor>
<dc:subject>小説</dc:subject><dc:subject>旅</dc:subject>
<dc:publisher>出版社</dc:publisher><dc:date>2020-01-02</dc:date>
<meta property="role" refines="#c1">aut</meta>
<meta property="file-as" refines="#c1">ヤマダ, タロウ</meta>
<meta property="role" refines="#t1">trl</meta>
<meta property="belongs-to-collection">叢書</meta><meta property="group-position">3</meta>
<meta property="schema:accessMode">textual</meta>
<meta property="schema:accessibilityFeature">tableOfContents</meta>
<meta property="dcterms:modified">2021-01-02T00:00:00Z</meta>"##;
    let opf = opf_with(
        "3.0",
        metadata,
        r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<spine><itemref idref="a"/></spine>"#,
    );
    let path = package_book("metadata.epub", &opf, &[]);
    let book = crate::open(&path).unwrap();
    let info = read_info(&path).unwrap();
    assert_eq!(info.title(), book.title());
    assert_eq!(*info.metadata(), book.metadata);
    assert_eq!(info.metadata().titles, ["主題", "副題"]);
    assert_eq!(info.metadata().creators, ["山田 太郎", "鈴木 花子"]);
    assert_eq!(info.metadata().contributors, ["佐藤 次郎"]);
    assert_eq!(info.metadata().subjects, ["小説", "旅"]);
    assert_eq!(info.metadata().languages, ["ja", "en"]);
    assert_eq!(info.metadata().series.as_deref(), Some("叢書"));
    assert_eq!(
        info.metadata().creator_details[0].file_as.as_deref(),
        Some("ヤマダ, タロウ")
    );
    assert!(info.metadata().creator_details[0].role.is_some());
    assert!(info.metadata().contributor_details[0].role.is_some());
    assert_eq!(info.metadata().accessibility.access_modes, ["textual"]);
    let _ = std::fs::remove_file(path);
}

/// A fixed layout declared only on an `itemref` is found.
#[test]
fn an_itemref_property_makes_the_book_fixed_layout() {
    let opf = |properties: &str| {
        opf_with(
            "3.0",
            "<dc:title>固定</dc:title>",
            r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>"#,
            &format!(r#"<spine><itemref idref="a" {properties}/></spine>"#),
        )
    };
    for (name, properties, fixed) in [
        (
            "itemref-fixed.epub",
            r#"properties="rendition:layout-pre-paginated""#,
            true,
        ),
        (
            "itemref-plain.epub",
            r#"properties="page-spread-left""#,
            false,
        ),
    ] {
        let path = package_book(name, &opf(properties), &[]);
        let book = crate::open(&path).unwrap();
        let info = read_info(&path).unwrap();
        assert_eq!(book.fixed_layout, fixed, "{name}");
        assert_eq!(info.is_fixed_layout(), Some(fixed), "{name}");
        let _ = std::fs::remove_file(path);
    }
}

/// A vertical `writing-mode` in a manifest stylesheet makes the book
/// vertical, with or without a right-to-left spine.
#[test]
fn a_vertical_stylesheet_in_the_manifest_makes_the_book_vertical() {
    let opf = |spine_attr: &str| {
        opf_with(
            "3.0",
            "<dc:title>縦</dc:title>",
            r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
<item id="css" href="style.css" media-type="text/css"/>"#,
            &format!(r#"<spine {spine_attr}><itemref idref="a"/></spine>"#),
        )
    };
    for (name, spine_attr, css, vertical, rtl) in [
        (
            "css-vertical.epub",
            "",
            "body { writing-mode: vertical-rl; }",
            true,
            false,
        ),
        (
            "css-horizontal.epub",
            "",
            "body { color: black; }",
            false,
            false,
        ),
        (
            "spine-rtl.epub",
            r#"page-progression-direction="rtl""#,
            "body { color: black; }",
            true,
            true,
        ),
    ] {
        let path = package_book(name, &opf(spine_attr), &[("style.css", css)]);
        let book = crate::open(&path).unwrap();
        let info = read_info(&path).unwrap();
        assert_eq!(book.vertical, vertical, "{name}");
        // The stylesheets are not read: only what the package alone settles.
        assert_eq!(
            info.writing_mode(),
            rtl.then_some(crate::WritingMode::Vertical),
            "{name}"
        );
        assert_eq!(
            info.page_progression(),
            rtl.then_some(crate::PageProgressionDirection::Rtl),
            "{name}"
        );
        let _ = std::fs::remove_file(path);
    }
}

/// A right-to-left spine without vertical CSS makes a book horizontal
/// only when its language is written right to left.
#[test]
fn a_right_to_left_spine_is_vertical_unless_the_language_is_right_to_left() {
    for (i, (language, css, vertical)) in [
        (Some("ar"), "", false),
        (Some("he-IL"), "", false),
        (Some("ar-Latn"), "", true),
        (Some("ja"), "", true),
        (None, "", true),
        (Some("ar"), "body { writing-mode: vertical-rl; }", true),
    ]
    .into_iter()
    .enumerate()
    {
        let language = language
            .map(|tag| format!("<dc:language>{tag}</dc:language>"))
            .unwrap_or_default();
        let opf = opf_with(
            "3.0",
            &format!("<dc:title>向き</dc:title>{language}"),
            r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
<item id="css" href="style.css" media-type="text/css"/>"#,
            r#"<spine page-progression-direction="rtl"><itemref idref="a"/></spine>"#,
        );
        let path = package_book(&format!("direction-{i}.epub"), &opf, &[("style.css", css)]);
        let book = crate::open(&path).unwrap();
        let info = read_info(&path).unwrap();
        assert_eq!(book.vertical, vertical, "{i}");
        // A right-to-left language written vertically says so only in CSS.
        assert_eq!(
            info.writing_mode().is_some(),
            vertical && css.is_empty(),
            "{i}"
        );
        assert_eq!(
            info.page_progression(),
            Some(crate::PageProgressionDirection::Rtl),
            "{i}"
        );
        assert!(book.page_progression.is_rtl(), "{i}");
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(all(feature = "aozora", feature = "comic"))]
#[test]
fn a_zip_is_read_as_what_it_holds() {
    use crate::formats::{classify_archive, ArchiveKind, ZipKind};
    let opf = opf_with(
        "3.0",
        "<dc:title>zip の EPUB</dc:title>",
        r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<spine><itemref idref="a"/></spine>"#,
    );
    let epub = package_book("renamed-epub.zip", &opf, &[]);
    let book = crate::formats::open_with_options(&epub, &Default::default()).unwrap();
    let info = read_info(&epub).unwrap();
    assert_eq!(info.title(), "zip の EPUB");
    assert_eq!(info.title(), book.title());
    assert_eq!(chapters(&info).len(), book.chapters.len());
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&epub).unwrap()).unwrap();
    assert_eq!(classify_archive(&mut archive).unwrap(), ArchiveKind::Epub);
    let _ = std::fs::remove_file(epub);

    let aozora = zip_file(
        "aozora-text.zip",
        &[("work.txt", "題名\n著者\n\n本文です。\n\n底本：テスト全集\n")],
    );
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&aozora).unwrap()).unwrap();
    assert!(matches!(
        classify_archive(&mut archive).unwrap(),
        ArchiveKind::Zip(ZipKind::Aozora(..))
    ));
    let book = crate::formats::open_with_options(&aozora, &Default::default()).unwrap();
    let info = read_info(&aozora).unwrap();
    assert_eq!(chapters(&info).len(), book.chapters.len());
    let _ = std::fs::remove_file(aozora);

    // Images only: a comic.
    let comic = zip_file("pages.zip", &[("1.png", "x"), ("2.png", "x")]);
    let info = read_info(&comic).unwrap();
    assert_eq!(chapters(&info).len(), 2);
    let _ = std::fs::remove_file(comic);
}

/// A manifest over the limit is `LimitExceeded` for both openings:
/// lazy opening no longer lists the first part of it silently.
#[test]
fn a_manifest_over_the_limit_is_an_error_for_both_openings() {
    use crate::error::ErrorKind;
    let items: String = (0..=crate::book::MAX_MANIFEST_ITEMS)
        .map(|i| format!(r#"<item id="i{i}" href="f{i}.png" media-type="image/png"/>"#))
        .collect();
    let opf = opf_with(
        "3.0",
        "<dc:title>多すぎる</dc:title>",
        &format!(r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>{items}"#),
        r#"<spine><itemref idref="a"/></spine>"#,
    );
    let path = package_book("many-items.epub", &opf, &[]);
    let book_error = crate::open(&path).err().unwrap();
    let info_error = read_info(&path).unwrap_err();
    assert_eq!(book_error.kind(), ErrorKind::LimitExceeded);
    assert_eq!(info_error.kind(), ErrorKind::LimitExceeded);
    let _ = std::fs::remove_file(path);
}

/// A malformed package document is an error for both openings.
#[test]
fn a_malformed_package_is_an_error_for_both_openings() {
    let opf = r#"<?xml version="1.0"?><package><metadata><dc:title>壊れ</metadata></package>"#;
    let path = package_book("malformed.epub", opf, &[]);
    assert!(crate::open(&path).is_err());
    assert!(read_info(&path).is_err());
    let _ = std::fs::remove_file(path);
}
