//! Lazy book opening: metadata and structure without reading
//! chapter bodies or images.
//!
//! [`open_book_info`] reads only the container/OPF (EPUB) or
//! the archive directory plus ComicInfo (CBZ), so a host can
//! populate a bookshelf or show a table of contents for a
//! large book without paying the full [`crate::formats::open_with_options`]
//! cost. Chapter XHTML and resources are then fetched one at
//! a time with [`load_book_resource`] /
//! [`BookInfo::load_chapter_xhtml`], each bounded. Full
//! typesetting still goes through `open_book`, whose chapter
//! cache already avoids re-shaping unchanged chapters.
//!
//! The package (container, OPF, manifest, spine, writing direction and the
//! table of contents from the nav or the NCX) is read by the functions in
//! `crate::package`, the same ones the full opening uses, so a book gives
//! the same title, metadata, reading order and table of contents either way.
//! Only what needs a chapter's text is left out: a table-of-contents entry
//! that points to a fragment has no character offset, and a stylesheet that
//! only a chapter links to does not set [`BookInfo::vertical`].
//!
//! The types here will change shape with the lazy-loading work that is
//! still to come, so do not build on their fields yet.

use crate::book::{
    resolve_toc, Creator, Error, Metadata, OpenOptions, PageProgressionDirection, Result, TocEntry,
};
#[cfg(feature = "aozora")]
use crate::formats::{classify_archive, ArchiveKind, ZipKind};
use crate::package::{
    cover_effective_item, locate_package, parse_package, read_manifest_css, read_toc_source,
    spine_chapter_entries, LocatedPackage, Package,
};
use std::io::Read;
use std::path::Path;

const MAX_ENTRIES: usize = 10_000;
const MAX_OPF_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RESOURCE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5_000;

/// One chapter's identity, without its body.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ChapterInfo {
    /// Archive path of the chapter document.
    pub href: String,
    /// Whether the chapter is in the main reading flow.
    pub linear: bool,
    /// Zero-based position in the spine once `itemref`s that name no
    /// manifest item are left out, the same value as
    /// [`crate::book::Chapter::spine_index`]. For a book with no such
    /// `itemref`, this is the position in the OPF `<spine>`. The spine
    /// step of an EPUB CFI is built from this value, not from the
    /// chapter index. Comic archives number their pages in order.
    pub spine_index: usize,
    /// Manifest id from the spine itemref.
    pub idref: Option<String>,
}

/// Book structure read without chapter bodies or images.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct BookInfo {
    /// Title of the book.
    pub title: String,
    /// Metadata of the package document.
    pub metadata: Metadata,
    /// The table of contents.
    pub toc: Vec<TocEntry>,
    /// The chapters in reading order, without their text.
    pub chapters: Vec<ChapterInfo>,
    /// Whether the book is fixed-layout.
    pub fixed_layout: bool,
    /// Right-to-left page progression declared in the spine.
    pub rtl: bool,
    /// Whether the book is set vertically: a right-to-left spine, or a
    /// stylesheet in the manifest with a vertical `writing-mode`. A
    /// stylesheet that only a chapter links to is not looked at without
    /// opening the chapter.
    pub vertical: bool,
    /// Archive path of the cover image, if declared.
    pub cover_href: Option<String>,
    /// Archive entry count (EPUB/CBZ).
    pub entry_count: usize,
}

impl BookInfo {
    /// Fetch one chapter's XHTML from the archive, bounded.
    pub fn load_chapter_xhtml(&self, path: &Path, chapter_index: usize) -> Result<String> {
        crate::book::guard(|| {
            let chapter = self
                .chapters
                .get(chapter_index)
                .ok_or(Error::missing("chapter index out of range"))?;
            let bytes = load_book_resource(path, &chapter.href)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        })
    }
}

/// Read one archive entry by name (EPUB/CBZ/ZIP), bounded to
/// 64 MiB. The name must match an entry exactly; no path
/// traversal is possible because nothing is extracted.
pub fn load_book_resource(path: &Path, href: &str) -> Result<Vec<u8>> {
    crate::book::guard(|| load_book_resource_unguarded(path, href))
}

fn load_book_resource_unguarded(path: &Path, href: &str) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut entry = zip
        .by_name(href)
        .map_err(|_| Error::missing("resource not found"))?;
    if entry.size() > MAX_RESOURCE_BYTES {
        return Err(Error::limit_exceeded("resource size"));
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .by_ref()
        .take(MAX_RESOURCE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RESOURCE_BYTES {
        return Err(Error::limit_exceeded("resource size"));
    }
    Ok(bytes)
}

fn read_entry_text<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    cap: u64,
) -> Result<String> {
    let mut entry = zip
        .by_name(name)
        .map_err(|_| Error::missing("entry not found"))?;
    if entry.size() > cap {
        return Err(Error::limit_exceeded("entry size"));
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry.by_ref().take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(Error::limit_exceeded("entry size"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn resolve(base: &str, href: &str) -> String {
    crate::book::resolve_href(base, href)
}

/// Open book structure lazily. EPUB and CBZ/ZIP archives are
/// supported; other formats return an error (open them fully
/// with `open_book`).
pub fn open_book_info(path: &Path) -> Result<BookInfo> {
    crate::book::guard(|| open_book_info_unguarded(path))
}

fn open_book_info_unguarded(path: &Path) -> Result<BookInfo> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let entry_count = zip.len();
    if ext == "cbz" {
        #[cfg(feature = "comic")]
        return comic_info(&mut zip, entry_count);
        #[cfg(not(feature = "comic"))]
        return Err(Error::unsupported("comic (feature `comic` is disabled)"));
    }
    // Without `aozora`, a `.zip` cannot be told apart from an EPUB, so it is
    // read as one.
    #[cfg(feature = "aozora")]
    if ext == "zip" {
        // The same question the full opening asks of a `.zip`.
        match classify_archive(&mut zip)? {
            ArchiveKind::Epub => {}
            #[cfg(feature = "comic")]
            ArchiveKind::Zip(ZipKind::Comic) => return comic_info(&mut zip, entry_count),
            ArchiveKind::Zip(_) => {
                return Err(Error::unsupported(
                    "a zip that is neither an EPUB nor a comic; open it with open_book",
                ))
            }
        }
    }
    epub_info(&mut zip, entry_count)
}

#[cfg(feature = "comic")]
fn comic_info<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    entry_count: usize,
) -> Result<BookInfo> {
    let mut images: Vec<String> = Vec::new();
    let mut comic_info_name: Option<String> = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(Error::zip)?;
        let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with("comicinfo.xml") {
            comic_info_name = Some(name);
        } else if [".jpg", ".jpeg", ".png", ".webp", ".gif", ".bmp", ".avif"]
            .iter()
            .any(|ext| lower.ends_with(ext))
            && images.len() < MAX_CHAPTERS
        {
            images.push(name);
        }
    }
    images.sort_by(|a, b| natural_cmp(a, b));
    let mut info = BookInfo {
        fixed_layout: true,
        cover_href: images.first().cloned(),
        chapters: images
            .iter()
            .enumerate()
            .map(|(i, href)| ChapterInfo {
                href: href.clone(),
                linear: true,
                spine_index: i,
                idref: None,
            })
            .collect(),
        entry_count,
        ..Default::default()
    };
    if let Some(name) = comic_info_name {
        if let Ok(xml) = read_entry_text(zip, &name, MAX_OPF_BYTES) {
            for (tag, value) in simple_elements(&xml) {
                match tag.as_str() {
                    "title" if info.title.is_empty() => info.title = value,
                    "writer" => {
                        info.metadata.creators.push(value.clone());
                        info.metadata.creator_details.push(Creator {
                            name: value,
                            ..Default::default()
                        });
                    }
                    "languageiso" => info.metadata.language = Some(value),
                    "publisher" => info.metadata.publisher = Some(value),
                    "summary" => info.metadata.description = Some(value),
                    _ => {}
                }
            }
        }
    }
    Ok(info)
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| {
        let mut parts: Vec<(bool, u64, String)> = Vec::new();
        let mut rest = s;
        while !rest.is_empty() {
            let digit_len = rest.chars().take_while(|c| c.is_ascii_digit()).count();
            if digit_len > 0 {
                let (num, tail) = rest.split_at(digit_len);
                parts.push((true, num.parse().unwrap_or(u64::MAX), String::new()));
                rest = tail;
            } else {
                let text_len = rest.chars().take_while(|c| !c.is_ascii_digit()).count();
                let (text, tail) = rest.split_at(text_len);
                parts.push((false, 0, text.to_ascii_lowercase()));
                rest = tail;
            }
        }
        parts
    };
    key(a).cmp(&key(b))
}

/// (lowercased tag, text) pairs for simple XML documents.
fn simple_elements(xml: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut capture: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                capture = Some(e.name().as_ref().to_ascii_lowercase());
            }
            Ok(quick_xml::events::Event::Text(t)) => {
                if let Some(tag) = &capture {
                    let value = crate::html::decode_entities(&t).trim().to_string();
                    if !value.is_empty() && out.len() < 256 {
                        out.push((tag.clone(), value));
                    }
                }
            }
            Ok(quick_xml::events::Event::End(_)) => capture = None,
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

fn epub_info<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    entry_count: usize,
) -> Result<BookInfo> {
    // The package is read by the same functions as the full opening
    // (`crate::package`): the same rendition, metadata, reading order, CSS
    // direction and table of contents, with the same limits and errors.
    let LocatedPackage { opf_path, opf, .. } = locate_package(zip, &OpenOptions::default())?;
    let Package {
        title,
        metadata,
        manifest,
        spine,
        spine_toc,
        cover_id,
        fixed_layout,
        vertical,
        page_progression,
        ..
    } = parse_package(&opf)?;
    let css = read_manifest_css(zip, &opf_path, &manifest)?;
    let mut info = BookInfo {
        title,
        metadata,
        fixed_layout,
        rtl: page_progression == PageProgressionDirection::Rtl,
        vertical: vertical || css.vertical,
        entry_count,
        ..Default::default()
    };
    // 表紙は、`epub::open` と同じ規則で選ぶ（`Manifest::cover_item` と
    // `cover_effective_item`: 画像を優先して `fallback` をたどる）。
    info.cover_href = manifest
        .cover_item(cover_id.as_deref())
        .map(|item| resolve(&opf_path, &cover_effective_item(&manifest, item).href));
    // The same chapter list as `epub::open` builds (see
    // `spine_chapter_entries`); like `epub::open`, it leaves out a chapter
    // whose document is not in the archive, and keeps the spine numbers.
    for entry in spine_chapter_entries(
        &opf_path,
        &manifest,
        spine
            .iter()
            .map(|(idref, linear, _properties)| (idref.as_str(), *linear)),
    ) {
        if zip.by_name(&entry.href).is_err() {
            continue;
        }
        info.chapters.push(ChapterInfo {
            href: entry.href,
            linear: entry.linear,
            spine_index: entry.spine_index,
            idref: Some(entry.idref),
        });
    }
    // The table of contents (nav, else NCX) is read and resolved by the
    // functions the full opening uses. An entry whose fragment points into a
    // chapter has no `char_offset` here: that needs the chapter's text.
    let source = read_toc_source(zip, &opf_path, &manifest, spine_toc.as_deref());
    let hrefs: Vec<&str> = info.chapters.iter().map(|c| c.href.as_str()).collect();
    info.toc = resolve_toc(source.toc, &source.toc_base, &hrefs, &mut |_, _| None);
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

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
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        path
    }

    #[test]
    fn epub_info_without_bodies() {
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
        let info = open_book_info(&path).unwrap();
        assert_eq!(info.title, "遅延の本");
        assert_eq!(info.metadata.creators, vec!["著者"]);
        assert!(info.rtl);
        assert_eq!(info.chapters.len(), 2);
        assert!(!info.chapters[1].linear);
        assert_eq!(info.toc.len(), 1);
        assert_eq!(info.toc[0].chapter_index, Some(0));
        let xhtml = info.load_chapter_xhtml(&path, 1).unwrap();
        assert!(xhtml.contains('二'));
        assert!(load_book_resource(&path, "../etc/passwd").is_err());
        let _ = std::fs::remove_file(path);
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    /// The chapters `open_book_info` lists are the chapters `epub::open`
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
        let book = crate::formats::open(&path).unwrap();
        let info = open_book_info(&path).unwrap();
        let from_book: Vec<_> = book
            .chapters
            .iter()
            .map(|c| (c.href.clone(), c.spine_index, c.idref.clone(), c.linear))
            .collect();
        let from_info: Vec<_> = info
            .chapters
            .iter()
            .map(|c| (c.href.clone(), c.spine_index, c.idref.clone(), c.linear))
            .collect();
        assert_eq!(from_info, from_book);
        for (i, c) in book.chapters.iter().enumerate() {
            assert_eq!(info.load_chapter_xhtml(&path, i).unwrap(), c.xhtml);
        }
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
    fn cbz_info_lists_pages() {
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
        let info = open_book_info(&path).unwrap();
        assert_eq!(info.title, "漫画");
        assert_eq!(info.metadata.creators, vec!["絵師"]);
        assert_eq!(
            info.chapters
                .iter()
                .map(|c| c.href.as_str())
                .collect::<Vec<_>>(),
            vec!["p1.jpg", "p2.jpg", "p10.jpg"]
        );
        assert_eq!(info.cover_href.as_deref(), Some("p1.jpg"));
        let _ = std::fs::remove_file(path);
    }

    /// `cover-image` と `nav` を持つ項目が 2 つずつある本を、書く順を変えて 2 冊作り、
    /// `epub::open` と `open_book_info` が同じ項目を選ぶことを確かめる。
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
            let book = crate::formats::open(&path).unwrap();
            let info = open_book_info(&path).unwrap();
            // どちらの本でも、書かれた順の最初の項目（fallback をたどった先）が選ばれる。
            assert_eq!(book.cover.as_ref().map(|c| c.href.as_str()), Some(cover));
            assert_eq!(info.cover_href.as_deref(), Some(cover), "{name}");
            let full: Vec<&str> = book.toc.iter().map(|e| e.label.as_str()).collect();
            let lazy: Vec<&str> = info.toc.iter().map(|e| e.label.as_str()).collect();
            assert_eq!(full, [toc_label], "{name}");
            assert_eq!(lazy, full, "{name}");
            let _ = std::fs::remove_file(path);
        }
    }

    /// 表紙の項目の選び方を、代替（`fallback`）の付き方ごとに確かめる。
    /// どの本でも、`epub::open` の `Book::cover` と `open_book_info` の `cover_href` が同じ項目を指す。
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
            let book = crate::formats::open(&path).unwrap();
            let info = open_book_info(&path).unwrap();
            let cover = book.cover.as_ref().expect(name);
            assert_eq!(
                (cover.href.as_str(), cover.media_type.as_str()),
                (href, media),
                "{name}"
            );
            assert_eq!(info.cover_href.as_deref(), Some(href), "{name}");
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
        let book = crate::formats::open(&path).unwrap();
        let info = open_book_info(&path).unwrap();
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
        assert_eq!(shape(&info.toc), shape(&book.toc));
        assert_eq!(info.toc[1].level, 1);
        assert_eq!(info.toc[1].fragment.as_deref(), Some("a"));
        assert_eq!(info.toc[3].href, "https://example.com/x");
        // The position of a fragment needs the chapter's text, which the lazy
        // opening does not read. An entry without a fragment starts the chapter.
        assert_eq!(info.toc[0].char_offset, book.toc[0].char_offset);
        assert!(book.toc[1].char_offset.is_some());
        assert_eq!(info.toc[1].char_offset, None);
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
        let book = crate::formats::open(&path).unwrap();
        let info = open_book_info(&path).unwrap();
        assert_eq!(info.title, book.title);
        assert_eq!(info.metadata, book.metadata);
        assert_eq!(info.metadata.titles, ["主題", "副題"]);
        assert_eq!(info.metadata.creators, ["山田 太郎", "鈴木 花子"]);
        assert_eq!(info.metadata.contributors, ["佐藤 次郎"]);
        assert_eq!(info.metadata.subjects, ["小説", "旅"]);
        assert_eq!(info.metadata.languages, ["ja", "en"]);
        assert_eq!(info.metadata.series.as_deref(), Some("叢書"));
        assert_eq!(
            info.metadata.creator_details[0].file_as.as_deref(),
            Some("ヤマダ, タロウ")
        );
        assert!(info.metadata.creator_details[0].role.is_some());
        assert!(info.metadata.contributor_details[0].role.is_some());
        assert_eq!(info.metadata.accessibility.access_modes, ["textual"]);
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
            let book = crate::formats::open(&path).unwrap();
            let info = open_book_info(&path).unwrap();
            assert_eq!(book.fixed_layout, fixed, "{name}");
            assert_eq!(info.fixed_layout, fixed, "{name}");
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
            let book = crate::formats::open(&path).unwrap();
            let info = open_book_info(&path).unwrap();
            assert_eq!(book.vertical, vertical, "{name}");
            assert_eq!(info.vertical, vertical, "{name}");
            assert_eq!(info.rtl, rtl, "{name}");
            let _ = std::fs::remove_file(path);
        }
    }

    /// A `.zip` is classified once, for both openings. A `.zip` that holds an
    /// EPUB is an EPUB; a `.zip` of Aozora text is neither an EPUB nor a comic,
    /// so the lazy opening refuses it instead of listing it as comic pages.
    #[cfg(all(feature = "aozora", feature = "comic"))]
    #[test]
    fn a_zip_is_classified_the_same_way_for_both_openings() {
        use crate::formats::{classify_archive, ArchiveKind, ZipKind};
        let opf = opf_with(
            "3.0",
            "<dc:title>zip の EPUB</dc:title>",
            r#"<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>"#,
            r#"<spine><itemref idref="a"/></spine>"#,
        );
        let epub = package_book("renamed-epub.zip", &opf, &[]);
        let book = crate::formats::open_with_options(&epub, &Default::default()).unwrap();
        let info = open_book_info(&epub).unwrap();
        assert_eq!(info.title, "zip の EPUB");
        assert_eq!(info.title, book.title);
        assert_eq!(info.chapters.len(), book.chapters.len());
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
        let error = open_book_info(&aozora).unwrap_err();
        assert_eq!(error.kind(), crate::error::ErrorKind::Unsupported);
        // The full opening opens it as Aozora text.
        assert!(crate::formats::open_with_options(&aozora, &Default::default()).is_ok());
        let _ = std::fs::remove_file(aozora);

        // Images only: a comic, which the lazy opening still lists.
        let comic = zip_file("pages.zip", &[("1.png", "x"), ("2.png", "x")]);
        let info = open_book_info(&comic).unwrap();
        assert_eq!(info.chapters.len(), 2);
        let _ = std::fs::remove_file(comic);
    }

    /// A manifest over the limit is `LimitExceeded` for both openings: the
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
        let book_error = crate::formats::open(&path).err().unwrap();
        let info_error = open_book_info(&path).unwrap_err();
        assert_eq!(book_error.kind(), ErrorKind::LimitExceeded);
        assert_eq!(info_error.kind(), ErrorKind::LimitExceeded);
        let _ = std::fs::remove_file(path);
    }

    /// A malformed package document is an error for both openings.
    #[test]
    fn a_malformed_package_is_an_error_for_both_openings() {
        let opf = r#"<?xml version="1.0"?><package><metadata><dc:title>壊れ</metadata></package>"#;
        let path = package_book("malformed.epub", opf, &[]);
        assert!(crate::formats::open(&path).is_err());
        assert!(open_book_info(&path).is_err());
        let _ = std::fs::remove_file(path);
    }
}
