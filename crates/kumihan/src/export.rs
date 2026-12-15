//! Export and catalogue interchange: OPDS catalogue parsing
//! (a catalogue document handed over as bytes — this core never
//! fetches anything), SSML for read-aloud, and reading-statistics
//! export.

use crate::catalog::{book_stats, BookStats};
use crate::epub::Book;
use crate::reading::speech_segments;
use std::sync::Arc;

/// What the text-only exports write for a thematic break. The chapter text has no
/// character for it, so this line exists only in the exported file.
const RULE_TEXT: &str = "＊　＊　＊";

/// A block that holds a thematic break and nothing else.
fn is_rule_block(block: &crate::epub::Block) -> bool {
    block.inlines.iter().any(crate::epub::is_rule_mark)
}

/// Caps for untrusted catalogue documents.
const MAX_OPDS_BYTES: usize = 16 * 1024 * 1024;
const MAX_OPDS_ENTRIES: usize = 10_000;
const MAX_FIELD_CHARS: usize = 8_192;

/// A link of an OPDS feed (`atom:link`).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct OpdsLink {
    /// Relation of the link (`rel`).
    pub rel: String,
    /// Target of the link.
    pub href: String,
    /// Media type of the target, when declared.
    pub media_type: Option<String>,
    /// Title of the link, when declared.
    pub title: Option<String>,
}

/// One entry of an OPDS feed: a book, or a link to another shelf.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct OpdsEntry {
    /// Identifier of the entry.
    pub id: String,
    /// Title.
    pub title: String,
    /// Authors.
    pub authors: Vec<String>,
    /// Summary or description.
    pub summary: Option<String>,
    /// Language.
    pub language: Option<String>,
    /// Publisher.
    pub publisher: Option<String>,
    /// Date of first publication, as written in the feed.
    pub issued: Option<String>,
    /// Date of the last update, as written in the feed.
    pub updated: Option<String>,
    /// Categories (subjects).
    pub categories: Vec<String>,
    /// Acquisition links (`rel` contains `acquisition`).
    pub acquisitions: Vec<OpdsLink>,
    /// Cover / thumbnail image hrefs, when declared.
    pub cover: Option<String>,
    /// Thumbnail image href, when declared.
    pub thumbnail: Option<String>,
    /// Navigation link to a sub-catalogue, when this entry is a
    /// shelf rather than a book.
    pub navigation: Option<String>,
}

/// An OPDS catalogue: the feed document with its links and entries. See [`parse_opds_catalog`] and [`parse_opds2_catalog`].
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct OpdsCatalog {
    /// Identifier of the feed.
    pub id: String,
    /// Title of the feed.
    pub title: String,
    /// Date of the last update, as written in the feed.
    pub updated: Option<String>,
    /// Links of the feed itself (paging, search, ...).
    pub links: Vec<OpdsLink>,
    /// The entries of the feed.
    pub entries: Vec<OpdsEntry>,
    /// `opensearch:totalResults`, when declared.
    pub total_results: Option<u64>,
}

fn local_name(name: &str) -> String {
    name.rsplit(':').next().unwrap_or("").to_string()
}

fn attr(e: &quick_xml::events::BytesStart, key: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if local_name(a.key.as_ref()) == key {
            return Some(a.value.chars().take(MAX_FIELD_CHARS).collect());
        }
    }
    None
}

/// Parse an OPDS catalogue document: 1.x Atom XML, or 2.0
/// JSON (detected by the leading `{`). Acquisition
/// hrefs are returned as written; resolving or fetching them is
/// the host's job — this core does no network access.
pub fn parse_opds_catalog(bytes: &[u8]) -> crate::Result<OpdsCatalog> {
    crate::epub::guard_text(|| parse_opds_catalog_impl(bytes))
}

fn parse_opds_catalog_impl(bytes: &[u8]) -> Result<OpdsCatalog, String> {
    if bytes.len() > MAX_OPDS_BYTES {
        return Err("opds catalog too large".to_string());
    }
    // OPDS 2.0 feeds are JSON; OPDS 1.x feeds are Atom XML.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
        return parse_opds2_catalog_impl(bytes);
    }
    let text = String::from_utf8_lossy(bytes);
    let mut reader = quick_xml::Reader::from_str(&text);
    reader.config_mut().trim_text(false);
    let mut catalog = OpdsCatalog::default();
    let mut entry: Option<OpdsEntry> = None;
    let mut in_author = false;
    // (element local name, accumulated text)
    let mut capture: Option<(String, String)> = None;
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "entry" => {
                        if catalog.entries.len() >= MAX_OPDS_ENTRIES {
                            return Err("opds entry count".to_string());
                        }
                        entry = Some(OpdsEntry::default());
                    }
                    "author" => in_author = true,
                    "link" => push_link(&mut catalog, &mut entry, &e),
                    "category" => {
                        if let (Some(en), Some(term)) = (&mut entry, attr(&e, "term")) {
                            if en.categories.len() < 256 {
                                en.categories.push(term);
                            }
                        }
                    }
                    _ => capture = Some((name, String::new())),
                }
            }
            Ok(quick_xml::events::Event::Empty(e)) => {
                let name = local_name(e.name().as_ref());
                if name == "link" {
                    push_link(&mut catalog, &mut entry, &e);
                } else if name == "category" {
                    if let (Some(en), Some(term)) = (&mut entry, attr(&e, "term")) {
                        if en.categories.len() < 256 {
                            en.categories.push(term);
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::Text(t)) => {
                if let Some((_, buf)) = &mut capture {
                    if buf.len() < MAX_FIELD_CHARS * 4 {
                        buf.push_str(&crate::epub::decode_entities(&t));
                    }
                }
            }
            Ok(quick_xml::events::Event::GeneralRef(t)) => {
                if let Some((_, buf)) = &mut capture {
                    buf.push_str(&crate::epub::decode_entities(&format!("&{};", &*t)));
                }
            }
            Ok(quick_xml::events::Event::CData(t)) => {
                if let Some((_, buf)) = &mut capture {
                    if buf.len() < MAX_FIELD_CHARS * 4 {
                        buf.push_str(&t);
                    }
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                let name = local_name(e.name().as_ref());
                if name == "entry" {
                    if let Some(en) = entry.take() {
                        catalog.entries.push(en);
                    }
                    capture = None;
                    continue;
                }
                if name == "author" {
                    in_author = false;
                }
                if let Some((cap_name, buf)) = capture.take() {
                    if cap_name == name {
                        let value: String = buf.trim().chars().take(MAX_FIELD_CHARS).collect();
                        assign_field(&mut catalog, &mut entry, in_author, &name, value);
                    } else {
                        capture = Some((cap_name, buf));
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(err) => return Err(format!("opds xml: {err}")),
            _ => {}
        }
    }
    Ok(catalog)
}

fn push_link(
    catalog: &mut OpdsCatalog,
    entry: &mut Option<OpdsEntry>,
    e: &quick_xml::events::BytesStart,
) {
    let Some(href) = attr(e, "href") else { return };
    let link = OpdsLink {
        rel: attr(e, "rel").unwrap_or_default(),
        href: href.clone(),
        media_type: attr(e, "type"),
        title: attr(e, "title"),
    };
    match entry {
        None => {
            if catalog.links.len() < 1024 {
                catalog.links.push(link);
            }
        }
        Some(en) => {
            if link.rel.contains("acquisition") {
                if en.acquisitions.len() < 256 {
                    en.acquisitions.push(link);
                }
            } else if link.rel.ends_with("/image/thumbnail") {
                en.thumbnail = Some(href);
            } else if link.rel.ends_with("/image") {
                en.cover = Some(href);
            } else if link
                .media_type
                .as_deref()
                .is_some_and(|t| t.contains("opds-catalog"))
                || link.rel == "subsection"
            {
                en.navigation = Some(href);
            }
        }
    }
}

fn assign_field(
    catalog: &mut OpdsCatalog,
    entry: &mut Option<OpdsEntry>,
    in_author: bool,
    name: &str,
    value: String,
) {
    if value.is_empty() {
        return;
    }
    match entry {
        None => match name {
            "id" => catalog.id = value,
            "title" => catalog.title = value,
            "updated" => catalog.updated = Some(value),
            "totalResults" => catalog.total_results = value.parse().ok(),
            _ => {}
        },
        Some(en) => match name {
            "id" => en.id = value,
            "title" => en.title = value,
            "name" if in_author => {
                if en.authors.len() < 256 {
                    en.authors.push(value);
                }
            }
            "summary" | "content" => en.summary = Some(value),
            "language" => en.language = Some(value),
            "publisher" => en.publisher = Some(value),
            "issued" | "published" => en.issued = Some(value),
            "updated" => en.updated = Some(value),
            _ => {}
        },
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

/// SSML 1.1 document for one chapter's read-aloud segments.
/// Each sentence is a `<s>` inside a `<p>`, with a short break
/// between sentences; ruby readings already replaced the base
/// text in the plain-text extraction.
pub fn chapter_ssml(book: &Book, chapter_index: usize) -> String {
    crate::epub::guarded_default(|| {
        let lang = book.metadata.language.as_deref().unwrap_or("ja");
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
        "<speak version=\"1.1\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"{}\">\n<p>\n",
        xml_escape(lang)
    ));
        for seg in speech_segments(book, chapter_index) {
            out.push_str(&format!(
                "<s>{}</s><break time=\"300ms\"/>\n",
                xml_escape(&seg.text)
            ));
        }
        out.push_str("</p>\n</speak>\n");
        out
    })
}

/// SSML for the whole book, one `<p>` per linear chapter.
pub fn book_ssml(book: &Book) -> String {
    crate::epub::guarded_default(|| {
        let lang = book.metadata.language.as_deref().unwrap_or("ja");
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
        "<speak version=\"1.1\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"{}\">\n",
        xml_escape(lang)
    ));
        for (i, chapter) in book.chapters.iter().enumerate() {
            if !chapter.linear {
                continue;
            }
            out.push_str("<p>\n");
            for seg in speech_segments(book, i) {
                out.push_str(&format!(
                    "<s>{}</s><break time=\"300ms\"/>\n",
                    xml_escape(&seg.text)
                ));
            }
            out.push_str("</p>\n");
        }
        out.push_str("</speak>\n");
        out
    })
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Reading statistics as JSON (title, authors, totals and
/// per-chapter counts), for hosts that log or sync progress.
pub fn stats_json(book: &Book) -> String {
    stats_json_from(book, &book_stats(book))
}

/// The same as [`stats_json`], from statistics you already have.
pub fn stats_json_from(book: &Book, stats: &BookStats) -> String {
    crate::epub::guarded_default(|| {
        let authors: Vec<String> = book
            .metadata
            .creators
            .iter()
            .map(|a| json_escape(a))
            .collect();
        let mut out = String::new();
        out.push_str("{\n");
        out.push_str(&format!("  \"title\": {},\n", json_escape(&book.title)));
        out.push_str(&format!("  \"authors\": [{}],\n", authors.join(", ")));
        if let Some(id) = &book.metadata.identifier {
            out.push_str(&format!("  \"identifier\": {},\n", json_escape(id)));
        }
        out.push_str(&format!("  \"total_chars\": {},\n", stats.total_chars));
        out.push_str(&format!(
            "  \"total_chars_all\": {},\n",
            stats.total_chars_all
        ));
        out.push_str(&format!("  \"total_images\": {},\n", stats.total_images));
        out.push_str(&format!("  \"total_links\": {},\n", stats.total_links));
        out.push_str(&format!("  \"toc_entries\": {},\n", stats.toc_entries));
        out.push_str(&format!(
            "  \"estimated_minutes\": {:.1},\n",
            stats.estimated_minutes
        ));
        out.push_str("  \"chapters\": [\n");
        for (i, ch) in stats.chapters.iter().enumerate() {
            let comma = if i + 1 < stats.chapters.len() {
                ","
            } else {
                ""
            };
            out.push_str(&format!(
                "    {{\"index\": {}, \"chars\": {}, \"images\": {}, \"links\": {}}}{}\n",
                ch.chapter_index, ch.chars, ch.images, ch.links, comma
            ));
        }
        out.push_str("  ]\n}\n");
        out
    })
}

/// Media type from a file extension, for EPUB export manifest.
fn media_type_for(href: &str) -> &'static str {
    let lower = href.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".avif") {
        "image/avif"
    } else if lower.ends_with(".css") {
        "text/css"
    } else if lower.ends_with(".ttf") {
        "font/ttf"
    } else if lower.ends_with(".otf") {
        "font/otf"
    } else if lower.ends_with(".woff") {
        "font/woff"
    } else if lower.ends_with(".woff2") {
        "font/woff2"
    } else {
        "application/octet-stream"
    }
}

/// The package document's name inside `OEBPS/`, written by `export_epub` itself.
const OPF_NAME: &str = "content.opf";

/// Make an archive path safe and unique for export.
fn safe_href(href: &str, used: &mut std::collections::HashSet<String>) -> String {
    let mut cleaned: String = href
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    cleaned = cleaned
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".." && *part != ".")
        .collect::<Vec<_>>()
        .join("/");
    if cleaned.is_empty() {
        cleaned = "item".to_string();
    }
    let mut candidate = cleaned.clone();
    let mut n = 2usize;
    while !used.insert(candidate.clone()) {
        candidate = format!("{cleaned}-{n}");
        n += 1;
    }
    candidate
}

/// Export a book as EPUB 3 bytes: metadata, nav TOC, chapter
/// XHTML, stylesheet, images, fonts and cover. Works for books
/// opened from any format, so hosts can convert e.g. MOBI or
/// DOCX input into EPUB. The result re-opens with this core.
pub fn export_epub(book: &Book) -> crate::Result<Vec<u8>> {
    crate::epub::guard_text(|| export_epub_impl(book))
}

fn export_epub_impl(book: &Book) -> Result<Vec<u8>, String> {
    use std::io::Write;
    // 書き出し側が自分で置く `OEBPS/content.opf` の名前は、先に使われたことにして、
    // 本の中身の名前（章や画像が `content.opf` という名前でも）と重ならないようにする。
    let mut used: std::collections::HashSet<String> = [OPF_NAME.to_string()].into_iter().collect();
    let mut manifest: Vec<(String, String, String, Option<String>)> = Vec::new();
    let mut spine: Vec<(String, bool)> = Vec::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    let mut chapter_hrefs: Vec<String> = Vec::new();
    for (i, chapter) in book.chapters.iter().enumerate() {
        let href = if chapter.href.is_empty() {
            safe_href(&format!("chapter{}.xhtml", i + 1), &mut used)
        } else {
            safe_href(&chapter.href, &mut used)
        };
        let id = format!("chap{}", i + 1);
        manifest.push((
            id.clone(),
            href.clone(),
            "application/xhtml+xml".to_string(),
            None,
        ));
        spine.push((id, chapter.linear));
        let xhtml = if chapter.xhtml.trim_start().starts_with("<?xml") {
            chapter.xhtml.clone()
        } else {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}",
                chapter.xhtml
            )
        };
        files.push((href.clone(), xhtml.into_bytes()));
        chapter_hrefs.push(href);
    }
    if !book.css.trim().is_empty() {
        let href = safe_href("style.css", &mut used);
        manifest.push((
            "css".to_string(),
            href.clone(),
            "text/css".to_string(),
            None,
        ));
        files.push((href, book.css.clone().into_bytes()));
    }
    let cover_href = book.cover.as_ref().map(|c| c.href.clone());
    let mut image_names: Vec<String> = book.images.keys().cloned().collect();
    image_names.sort();
    for (i, name) in image_names.iter().enumerate() {
        let href = safe_href(name, &mut used);
        let properties = if cover_href.as_deref() == Some(name.as_str()) {
            Some("cover-image".to_string())
        } else {
            None
        };
        manifest.push((
            format!("img{}", i + 1),
            href.clone(),
            media_type_for(name).to_string(),
            properties,
        ));
        files.push((href, book.images[name].to_vec()));
    }
    let mut font_names: Vec<String> = book.fonts.keys().cloned().collect();
    font_names.sort();
    for (i, name) in font_names.iter().enumerate() {
        let href = safe_href(name, &mut used);
        manifest.push((
            format!("font{}", i + 1),
            href.clone(),
            media_type_for(name).to_string(),
            None,
        ));
        files.push((href, book.fonts[name].clone()));
    }

    // Nav document from the TOC, falling back to chapter list.
    let mut nav_items = String::new();
    if book.toc.is_empty() {
        for (i, href) in chapter_hrefs.iter().enumerate() {
            nav_items.push_str(&format!(
                "<li><a href=\"{}\">{}</a></li>\n",
                xml_escape(href),
                xml_escape(&format!("{} {}", book.title, i + 1))
            ));
        }
    } else {
        for entry in &book.toc {
            let href = entry
                .chapter_index
                .and_then(|i| chapter_hrefs.get(i))
                .cloned()
                .unwrap_or_else(|| safe_href(&entry.href, &mut std::collections::HashSet::new()));
            let fragment = entry
                .fragment
                .as_ref()
                .map(|f| format!("#{}", xml_escape(f)))
                .unwrap_or_default();
            nav_items.push_str(&format!(
                "<li class=\"level-{}\"><a href=\"{}{}\">{}</a></li>\n",
                entry.level,
                xml_escape(&href),
                fragment,
                xml_escape(&entry.label)
            ));
        }
    }
    let nav_href = safe_href("nav.xhtml", &mut used);
    let nav = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>{}</title></head><body><nav epub:type=\"toc\"><ol>\n{}</ol></nav></body></html>",
        xml_escape(&book.title),
        nav_items
    );
    manifest.push((
        "nav".to_string(),
        nav_href.clone(),
        "application/xhtml+xml".to_string(),
        Some("nav".to_string()),
    ));
    files.push((nav_href, nav.into_bytes()));

    let identifier = book
        .metadata
        .identifier
        .clone()
        .unwrap_or_else(|| "urn:hayate:export".to_string());
    let language = book.metadata.language.as_deref().unwrap_or("ja");
    let mut metadata = String::new();
    metadata.push_str(&format!(
        "<dc:identifier id=\"bookid\">{}</dc:identifier>\n",
        xml_escape(&identifier)
    ));
    metadata.push_str(&format!(
        "<dc:title>{}</dc:title>\n",
        xml_escape(&book.title)
    ));
    metadata.push_str(&format!(
        "<dc:language>{}</dc:language>\n",
        xml_escape(language)
    ));
    for creator in &book.metadata.creators {
        metadata.push_str(&format!(
            "<dc:creator>{}</dc:creator>\n",
            xml_escape(creator)
        ));
    }
    if let Some(publisher) = &book.metadata.publisher {
        metadata.push_str(&format!(
            "<dc:publisher>{}</dc:publisher>\n",
            xml_escape(publisher)
        ));
    }
    if let Some(description) = &book.metadata.description {
        metadata.push_str(&format!(
            "<dc:description>{}</dc:description>\n",
            xml_escape(description)
        ));
    }
    metadata.push_str("<meta property=\"dcterms:modified\">2026-01-01T00:00:00Z</meta>\n");
    if book.fixed_layout {
        metadata.push_str("<meta property=\"rendition:layout\">pre-paginated</meta>\n");
    }
    let mut manifest_xml = String::new();
    for (id, href, media_type, properties) in &manifest {
        let props = properties
            .as_ref()
            .map(|p| format!(" properties=\"{}\"", xml_escape(p)))
            .unwrap_or_default();
        manifest_xml.push_str(&format!(
            "<item id=\"{}\" href=\"{}\" media-type=\"{}\"{} />\n",
            xml_escape(id),
            xml_escape(href),
            xml_escape(media_type),
            props
        ));
    }
    let mut spine_xml = String::new();
    for (id, linear) in &spine {
        let linear_attr = if *linear { "" } else { " linear=\"no\"" };
        spine_xml.push_str(&format!(
            "<itemref idref=\"{}\"{} />\n",
            xml_escape(id),
            linear_attr
        ));
    }
    let progression = match book.page_progression {
        crate::epub::PageProgressionDirection::Rtl => " page-progression-direction=\"rtl\"",
        crate::epub::PageProgressionDirection::Ltr => "",
    };
    let opf = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" unique-identifier=\"bookid\" version=\"3.0\">\n<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n{}</metadata>\n<manifest>\n{}</manifest>\n<spine{}>\n{}</spine>\n</package>",
        metadata, manifest_xml, progression, spine_xml
    );
    let container = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles><rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>";

    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer
            .start_file("mimetype", stored)
            .map_err(|e| e.to_string())?;
        writer
            .write_all(b"application/epub+zip")
            .map_err(|e| e.to_string())?;
        let deflated = zip::write::SimpleFileOptions::default();
        writer
            .start_file("META-INF/container.xml", deflated)
            .map_err(|e| e.to_string())?;
        writer
            .write_all(container.as_bytes())
            .map_err(|e| e.to_string())?;
        writer
            .start_file(format!("OEBPS/{OPF_NAME}"), deflated)
            .map_err(|e| e.to_string())?;
        writer
            .write_all(opf.as_bytes())
            .map_err(|e| e.to_string())?;
        for (href, bytes) in &files {
            writer
                .start_file(format!("OEBPS/{href}"), deflated)
                .map_err(|e| e.to_string())?;
            writer.write_all(bytes).map_err(|e| e.to_string())?;
        }
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(cursor.into_inner())
}

// ---------- OPDS 2.0 (JSON) ----------

/// Parse an OPDS 2.0 catalogue feed (`application/opds+json`,
/// Readium Web Publication Manifest model) into the same
/// [`OpdsCatalog`] shape as OPDS 1.x. Navigation links and
/// group publications are flattened into entries; acquisition,
/// cover and thumbnail links keep their roles. Nothing is
/// fetched.
pub fn parse_opds2_catalog(bytes: &[u8]) -> crate::Result<OpdsCatalog> {
    crate::epub::guard_text(|| parse_opds2_catalog_impl(bytes))
}

fn parse_opds2_catalog_impl(bytes: &[u8]) -> Result<OpdsCatalog, String> {
    if bytes.len() > MAX_OPDS_BYTES {
        return Err("opds catalog too large".to_string());
    }
    let root = crate::formats::parse_json(bytes)?;
    let mut catalog = OpdsCatalog::default();
    if let Some(metadata) = root.get("metadata") {
        catalog.title = metadata
            .get("title")
            .and_then(|v| v.as_text())
            .unwrap_or_default();
        catalog.id = metadata
            .get("identifier")
            .and_then(|v| v.as_text())
            .unwrap_or_default();
        catalog.updated = metadata.get("modified").and_then(|v| v.as_text());
        catalog.total_results = metadata.get("numberOfItems").and_then(|v| match v {
            crate::formats::Json::Num(n) if *n >= 0.0 => Some(*n as u64),
            _ => None,
        });
    }
    for link in root.get("links").map(|v| v.as_arr()).unwrap_or(&[]) {
        if let Some(link) = opds2_link(link) {
            if catalog.links.len() < 1024 {
                catalog.links.push(link);
            }
        }
    }
    fn push_publications(
        items: &[crate::formats::Json],
        catalog: &mut OpdsCatalog,
    ) -> Result<(), String> {
        for item in items {
            if catalog.entries.len() >= MAX_OPDS_ENTRIES {
                return Err("opds entry count".to_string());
            }
            catalog.entries.push(opds2_publication(item));
        }
        Ok(())
    }
    fn push_navigation(
        items: &[crate::formats::Json],
        catalog: &mut OpdsCatalog,
    ) -> Result<(), String> {
        for item in items {
            if catalog.entries.len() >= MAX_OPDS_ENTRIES {
                return Err("opds entry count".to_string());
            }
            if let Some(link) = opds2_link(item) {
                catalog.entries.push(OpdsEntry {
                    title: link.title.clone().unwrap_or_default(),
                    navigation: Some(link.href),
                    ..OpdsEntry::default()
                });
            }
        }
        Ok(())
    }
    if let Some(items) = root.get("publications") {
        push_publications(items.as_arr(), &mut catalog)?;
    }
    if let Some(items) = root.get("navigation") {
        push_navigation(items.as_arr(), &mut catalog)?;
    }
    for group in root.get("groups").map(|v| v.as_arr()).unwrap_or(&[]) {
        if let Some(items) = group.get("publications") {
            push_publications(items.as_arr(), &mut catalog)?;
        }
        if let Some(items) = group.get("navigation") {
            push_navigation(items.as_arr(), &mut catalog)?;
        }
    }
    // Facet links are catalogue-level navigation aids.
    for facet in root.get("facets").map(|v| v.as_arr()).unwrap_or(&[]) {
        for link in facet.get("links").map(|v| v.as_arr()).unwrap_or(&[]) {
            if let Some(link) = opds2_link(link) {
                if catalog.links.len() < 1024 {
                    catalog.links.push(link);
                }
            }
        }
    }
    Ok(catalog)
}

fn opds2_link(link: &crate::formats::Json) -> Option<OpdsLink> {
    let href = link.get("href").and_then(|v| v.as_str())?;
    let rels = link.get("rel").map(|v| v.as_texts()).unwrap_or_default();
    Some(OpdsLink {
        rel: rels.join(" "),
        href: href.chars().take(MAX_FIELD_CHARS).collect(),
        media_type: link
            .get("type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        title: link.get("title").and_then(|v| v.as_text()),
    })
}

fn opds2_publication(item: &crate::formats::Json) -> OpdsEntry {
    let metadata = item
        .get("metadata")
        .cloned()
        .unwrap_or(crate::formats::Json::Null);
    let mut entry = OpdsEntry {
        id: metadata
            .get("identifier")
            .and_then(|v| v.as_text())
            .unwrap_or_default(),
        title: metadata
            .get("title")
            .and_then(|v| v.as_text())
            .unwrap_or_default(),
        authors: metadata
            .get("author")
            .map(|v| v.as_texts())
            .unwrap_or_default(),
        summary: metadata.get("description").and_then(|v| v.as_text()),
        language: metadata.get("language").and_then(|v| v.as_text()),
        publisher: metadata.get("publisher").and_then(|v| v.as_text()),
        issued: metadata.get("published").and_then(|v| v.as_text()),
        updated: metadata.get("modified").and_then(|v| v.as_text()),
        categories: metadata
            .get("subject")
            .map(|v| v.as_texts())
            .unwrap_or_default(),
        ..OpdsEntry::default()
    };
    if entry.authors.len() > 256 {
        entry.authors.truncate(256);
    }
    if entry.categories.len() > 256 {
        entry.categories.truncate(256);
    }
    for link in item.get("links").map(|v| v.as_arr()).unwrap_or(&[]) {
        let Some(link) = opds2_link(link) else {
            continue;
        };
        if link.rel.contains("acquisition") {
            if entry.acquisitions.len() < 256 {
                entry.acquisitions.push(link);
            }
        } else if link.rel.split(' ').any(|r| r == "cover") && entry.cover.is_none() {
            entry.cover = Some(link.href);
        }
    }
    // Cover images: first `images` entry is the cover, a
    // second (or a rel=thumbnail one) the thumbnail.
    for image in item.get("images").map(|v| v.as_arr()).unwrap_or(&[]) {
        let Some(link) = opds2_link(image) else {
            continue;
        };
        if link.rel.contains("thumbnail") {
            if entry.thumbnail.is_none() {
                entry.thumbnail = Some(link.href);
            }
        } else if entry.cover.is_none() {
            entry.cover = Some(link.href);
        } else if entry.thumbnail.is_none() {
            entry.thumbnail = Some(link.href);
        }
    }
    entry
}

// ---------- plain-text export ----------

/// Export the book as plain text: title/author header, then
/// each linear chapter's blocks as paragraphs (headings kept,
/// ruby readings in parentheses after their base text, images
/// as `[画像: alt]` placeholders). Fixed-layout-only books
/// export their page list instead of empty text.
pub fn export_text(book: &Book) -> String {
    crate::epub::guarded_default(|| {
        let mut out = String::new();
        out.push_str(&book.title);
        out.push('\n');
        if !book.metadata.creators.is_empty() {
            out.push_str(&book.metadata.creators.join(", "));
            out.push('\n');
        }
        out.push('\n');
        let mut wrote = false;
        for chapter in &book.chapters {
            if !chapter.linear {
                continue;
            }
            for block in crate::epub::parse_blocks(&chapter.xhtml, &chapter.href) {
                let mut line = String::new();
                for inline in &block.inlines {
                    match inline {
                        crate::epub::Inline::Text { text, .. } => line.push_str(text),
                        crate::epub::Inline::Ruby { base, rt, .. } => {
                            line.push_str(base);
                            if !rt.is_empty() {
                                line.push_str(&format!("（{rt}）"));
                            }
                        }
                        crate::epub::Inline::Image { alt, .. } => {
                            if alt.is_empty() {
                                line.push_str("[画像]");
                            } else {
                                line.push_str(&format!("[画像: {alt}]"));
                            }
                        }
                        crate::epub::Inline::Math { text, .. } => line.push_str(text),
                        _ => {}
                    }
                }
                let line = line.trim();
                let line = if line.is_empty() && is_rule_block(&block) {
                    RULE_TEXT
                } else {
                    line
                };
                if !line.is_empty() {
                    out.push_str(line);
                    out.push_str("\n\n");
                    wrote = true;
                }
            }
        }
        if !wrote && !book.fixed_layout_pages.is_empty() {
            for (i, page) in book.fixed_layout_pages.iter().enumerate() {
                out.push_str(&format!("{}: {}\n", i + 1, page.href));
            }
        }
        out
    })
}

// ---------- CBZ export ----------

/// Export page images as a CBZ comic (natural-order page
/// names plus `ComicInfo.xml` with title/series/authors and
/// reading direction). Uses fixed-layout pages when present,
/// otherwise the book's images in path order. Errors when the
/// book has no page images.
pub fn export_cbz(book: &Book) -> crate::Result<Vec<u8>> {
    crate::epub::guard_text(|| export_cbz_impl(book))
}

fn export_cbz_impl(book: &Book) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut pages: Vec<(String, &[u8])> = Vec::new();
    if !book.fixed_layout_pages.is_empty() {
        for page in &book.fixed_layout_pages {
            if let Some(image) = &page.image {
                if let Some(bytes) = book.images.get(&image.href) {
                    pages.push((image.href.clone(), bytes));
                }
            }
        }
    }
    if pages.is_empty() {
        let mut names: Vec<&String> = book.images.keys().collect();
        names.sort();
        for name in names {
            pages.push((name.clone(), &book.images[name]));
        }
    }
    if pages.is_empty() {
        return Err("no page images to export as cbz".to_string());
    }
    let mut info = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ComicInfo>\n");
    info.push_str(&format!("<Title>{}</Title>\n", xml_escape(&book.title)));
    if let Some(series) = &book.metadata.series {
        info.push_str(&format!("<Series>{}</Series>\n", xml_escape(series)));
    }
    if let Some(index) = &book.metadata.series_index {
        info.push_str(&format!("<Number>{}</Number>\n", xml_escape(index)));
    }
    if !book.metadata.creators.is_empty() {
        info.push_str(&format!(
            "<Writer>{}</Writer>\n",
            xml_escape(&book.metadata.creators.join(", "))
        ));
    }
    if let Some(language) = &book.metadata.language {
        info.push_str(&format!(
            "<LanguageISO>{}</LanguageISO>\n",
            xml_escape(language)
        ));
    }
    if let Some(description) = &book.metadata.description {
        info.push_str(&format!("<Summary>{}</Summary>\n", xml_escape(description)));
    }
    let manga = match book.page_progression {
        crate::epub::PageProgressionDirection::Rtl => "YesAndRightToLeft",
        crate::epub::PageProgressionDirection::Ltr => "No",
    };
    info.push_str(&format!("<Manga>{manga}</Manga>\n</ComicInfo>\n"));

    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer
            .start_file("ComicInfo.xml", stored)
            .map_err(|e| e.to_string())?;
        writer
            .write_all(info.as_bytes())
            .map_err(|e| e.to_string())?;
        let width = pages.len().to_string().len().max(4);
        for (i, (href, bytes)) in pages.iter().enumerate() {
            let ext = href
                .rsplit('.')
                .next()
                .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
                .unwrap_or("png")
                .to_ascii_lowercase();
            writer
                .start_file(
                    format!("page{:0width$}.{ext}", i + 1, width = width),
                    stored,
                )
                .map_err(|e| e.to_string())?;
            writer.write_all(bytes).map_err(|e| e.to_string())?;
        }
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(cursor.into_inner())
}

// ---------- DOCX export ----------

/// Export as DOCX (Office Open XML): headings, paragraphs,
/// lists and bold/italic runs from the chapter blocks, with
/// core properties. Images and tables are flattened to their
/// text/alt text; the result re-opens with this core's DOCX
/// reader.
pub fn export_docx(book: &Book) -> crate::Result<Vec<u8>> {
    crate::epub::guard_text(|| export_docx_impl(book))
}

fn export_docx_impl(book: &Book) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut body = String::new();
    body.push_str(&format!(
        "<w:p><w:pPr><w:pStyle w:val=\"Title\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
        xml_escape(&book.title)
    ));
    if !book.metadata.creators.is_empty() {
        body.push_str(&format!(
            "<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            xml_escape(&book.metadata.creators.join(", "))
        ));
    }
    for chapter in &book.chapters {
        if !chapter.linear {
            continue;
        }
        for block in crate::epub::parse_blocks(&chapter.xhtml, &chapter.href) {
            let mut runs = String::new();
            for inline in &block.inlines {
                match inline {
                    crate::epub::Inline::Text { text, ctx, .. } => {
                        runs.push_str(&docx_run(
                            text,
                            inline_is(ctx, &["strong", "b"]),
                            inline_is(ctx, &["em", "i"]),
                        ));
                    }
                    crate::epub::Inline::Ruby { base, rt, ctx, .. } => {
                        runs.push_str(&docx_run(
                            base,
                            inline_is(ctx, &["strong", "b"]),
                            inline_is(ctx, &["em", "i"]),
                        ));
                        if !rt.is_empty() {
                            runs.push_str(&docx_run(&format!("（{rt}）"), false, false));
                        }
                    }
                    crate::epub::Inline::Image { alt, .. } => {
                        if !alt.is_empty() {
                            runs.push_str(&docx_run(&format!("[画像: {alt}]"), false, false));
                        }
                    }
                    crate::epub::Inline::Math { text, .. } => {
                        runs.push_str(&docx_run(text, false, false));
                    }
                    _ => {}
                }
            }
            if runs.is_empty() && is_rule_block(&block) {
                runs.push_str(&docx_run(RULE_TEXT, false, false));
            }
            if runs.is_empty() {
                continue;
            }
            let style = match block.tag.as_str() {
                "h1" => Some("Heading1"),
                "h2" => Some("Heading2"),
                "h3" => Some("Heading3"),
                "h4" => Some("Heading4"),
                "h5" => Some("Heading5"),
                "h6" => Some("Heading6"),
                "li" => Some("ListParagraph"),
                _ => None,
            };
            match style {
                Some(style) => body.push_str(&format!(
                    "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr>{runs}</w:p>"
                )),
                None => body.push_str(&format!("<w:p>{runs}</w:p>")),
            }
        }
    }
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}</w:body></w:document>"
    );
    let content_types = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>";
    let rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>";
    let core = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title><dc:creator>{}</dc:creator></cp:coreProperties>",
        xml_escape(&book.title),
        xml_escape(&book.metadata.creators.join(", "))
    );
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in [
            ("[Content_Types].xml", content_types.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("word/document.xml", document.as_bytes()),
            ("docProps/core.xml", core.as_bytes()),
        ] {
            writer
                .start_file(name, options)
                .map_err(|e| e.to_string())?;
            writer.write_all(bytes).map_err(|e| e.to_string())?;
        }
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(cursor.into_inner())
}

fn docx_run(text: &str, bold: bool, italic: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut props = String::new();
    if bold {
        props.push_str("<w:b/>");
    }
    if italic {
        props.push_str("<w:i/>");
    }
    if props.is_empty() {
        format!(
            "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>",
            xml_escape(text)
        )
    } else {
        format!(
            "<w:r><w:rPr>{props}</w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",
            xml_escape(text)
        )
    }
}

// ---------- MOBI export ----------

/// Export as a DRM-free MOBI 6 book (PalmDB + PalmDOC/MOBI/
/// EXTH headers, uncompressed UTF-8 HTML flow, image records
/// referenced by `recindex`). The result re-opens with this
/// core's MOBI reader. AZW3/KF8 writing is not attempted:
/// KF8 skeleton/fragment/INDX generation without a reference
/// converter to validate against would produce files other
/// readers may reject, while MOBI 6 is the documented legacy
/// interchange form.
pub fn export_mobi(book: &Book) -> crate::Result<Vec<u8>> {
    crate::epub::guard_text(|| export_mobi_impl(book))
}

fn export_mobi_impl(book: &Book) -> Result<Vec<u8>, String> {
    // Image records in deterministic order; cover first.
    let mut image_names: Vec<String> = Vec::new();
    if let Some(cover) = &book.cover {
        if book.images.contains_key(&cover.href) {
            image_names.push(cover.href.clone());
        }
    }
    let mut rest: Vec<&String> = book
        .images
        .keys()
        .filter(|name| !image_names.contains(name))
        .collect();
    rest.sort();
    image_names.extend(rest.into_iter().cloned());
    // 名前から recindex（1 始まり）への表。画像の数が多くても、引くのは 1 回ずつで済む。
    let image_positions: std::collections::HashMap<&str, usize> = image_names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i + 1))
        .collect();
    let image_index = |href: &str| -> Option<usize> { image_positions.get(href).copied() };

    // HTML flow: chapter XHTML bodies with image sources
    // rewritten to recindex references.
    let mut html = String::new();
    html.push_str("<html><head><title>");
    html.push_str(&xml_escape(&book.title));
    html.push_str("</title></head><body>");
    let mut first = true;
    for chapter in &book.chapters {
        if !chapter.linear {
            continue;
        }
        if !first {
            html.push_str("<mbp:pagebreak/>");
        }
        first = false;
        html.push_str(&mobi_rewrite_images(&chapter.xhtml, &image_index));
    }
    if first {
        // Fixed-layout-only book: one image per page.
        for page in &book.fixed_layout_pages {
            if let Some(image) = &page.image {
                if let Some(index) = image_index(&image.href) {
                    if !first {
                        html.push_str("<mbp:pagebreak/>");
                    }
                    first = false;
                    html.push_str(&format!("<p><img recindex=\"{index:05}\"/></p>"));
                }
            }
        }
    }
    html.push_str("</body></html>");
    let text = html.into_bytes();
    if text.len() > 256 * 1024 * 1024 {
        return Err("mobi text too large".to_string());
    }
    let text_records: Vec<&[u8]> = text.chunks(4096).collect();
    let first_image_record = 1 + text_records.len();
    // PalmDB の記録の数は 16 ビットで書く（記録 0、本文、画像、最後の 1 つ）。
    // あふれたまま書くと、数が小さく書かれて壊れたファイルになる。
    let record_count = first_image_record + image_names.len() + 1;
    if record_count > usize::from(u16::MAX) {
        return Err(format!(
            "mobi record count too large ({record_count}, at most {})",
            u16::MAX
        ));
    }

    // EXTH metadata.
    let mut exth_records: Vec<(u32, Vec<u8>)> = Vec::new();
    for author in &book.metadata.creators {
        exth_records.push((100, author.clone().into_bytes()));
    }
    if let Some(publisher) = &book.metadata.publisher {
        exth_records.push((101, publisher.clone().into_bytes()));
    }
    if let Some(description) = &book.metadata.description {
        exth_records.push((103, description.clone().into_bytes()));
    }
    if let Some(isbn) = &book.metadata.identifier {
        exth_records.push((104, isbn.clone().into_bytes()));
    }
    for subject in &book.metadata.subjects {
        exth_records.push((105, subject.clone().into_bytes()));
    }
    if let Some(date) = &book.metadata.date {
        exth_records.push((106, date.clone().into_bytes()));
    }
    if book.cover.is_some() && !image_names.is_empty() {
        exth_records.push((201, 0u32.to_be_bytes().to_vec()));
        exth_records.push((202, 0u32.to_be_bytes().to_vec()));
    }
    exth_records.push((503, book.title.clone().into_bytes()));
    let mut exth = Vec::new();
    exth.extend_from_slice(b"EXTH");
    let exth_len = 12
        + exth_records
            .iter()
            .map(|(_, v)| 8 + v.len() + (4 - (8 + v.len()) % 4) % 4)
            .sum::<usize>();
    exth.extend_from_slice(&(exth_len as u32).to_be_bytes());
    exth.extend_from_slice(&(exth_records.len() as u32).to_be_bytes());
    for (kind, value) in &exth_records {
        // Record length covers the 4-byte alignment padding.
        let len = (8 + value.len()).div_ceil(4) * 4;
        exth.extend_from_slice(&kind.to_be_bytes());
        exth.extend_from_slice(&(len as u32).to_be_bytes());
        exth.extend_from_slice(value);
        while exth.len() % 4 != 0 {
            exth.push(0);
        }
    }

    // Record 0: PalmDOC header (16) + MOBI header (232) +
    // EXTH + full name.
    const MOBI_HEADER_LEN: usize = 232;
    let full_name = book.title.as_bytes();
    let name_offset = 16 + MOBI_HEADER_LEN + exth.len();
    let mut record0 = vec![0u8; name_offset + full_name.len()];
    let put_u16 = |buf: &mut [u8], at: usize, v: u16| {
        buf[at..at + 2].copy_from_slice(&v.to_be_bytes());
    };
    let put_u32 = |buf: &mut [u8], at: usize, v: u32| {
        buf[at..at + 4].copy_from_slice(&v.to_be_bytes());
    };
    put_u16(&mut record0, 0, 1); // no compression
    put_u32(&mut record0, 4, text.len() as u32);
    put_u16(&mut record0, 8, text_records.len() as u16);
    put_u16(&mut record0, 10, 4096);
    put_u16(&mut record0, 12, 0); // no encryption
    record0[16..20].copy_from_slice(b"MOBI");
    put_u32(&mut record0, 20, MOBI_HEADER_LEN as u32);
    put_u32(&mut record0, 24, 2); // mobi type: book
    put_u32(&mut record0, 28, 65001); // UTF-8
    put_u32(&mut record0, 32, 0x4d4f_4249); // unique id seed
    put_u32(&mut record0, 36, 6); // file version (MOBI 6)
    put_u32(&mut record0, 16 + 68, name_offset as u32);
    put_u32(&mut record0, 16 + 72, full_name.len() as u32);
    // Locale: Japanese (0x411) when declared, else neutral.
    let locale = if book
        .metadata
        .language
        .as_deref()
        .is_some_and(|l| l.starts_with("ja"))
    {
        0x411
    } else {
        0
    };
    put_u32(&mut record0, 16 + 76, locale);
    if !image_names.is_empty() {
        put_u32(&mut record0, 16 + 92, first_image_record as u32);
    } else {
        put_u32(&mut record0, 16 + 92, 0xFFFF_FFFF);
    }
    put_u32(&mut record0, 16 + 96, 0xFFFF_FFFF); // no HUFF
    put_u32(&mut record0, 16 + 112, 0x40); // EXTH present
                                           // Index slots default to NULL_INDEX.
    for at in [
        176usize, 180, 184, 188, 192, 196, 200, 204, 208, 212, 216, 220, 228,
    ] {
        put_u32(&mut record0, 16 + at, 0xFFFF_FFFF);
    }
    record0[16 + MOBI_HEADER_LEN..16 + MOBI_HEADER_LEN + exth.len()].copy_from_slice(&exth);
    record0[name_offset..].copy_from_slice(full_name);

    // PalmDB container.
    let mut records: Vec<Vec<u8>> = Vec::new();
    records.push(record0);
    for chunk in &text_records {
        records.push(chunk.to_vec());
    }
    for name in &image_names {
        records.push(book.images[name].to_vec());
    }
    records.push(vec![0xe9, 0x8e, 0x0d, 0x0a]); // EOF record
    let mut out = vec![0u8; 78];
    let db_name: String = book.title.chars().take(31).collect();
    let name_bytes = db_name.as_bytes();
    let name_len = name_bytes.len().min(31);
    out[..name_len].copy_from_slice(&name_bytes[..name_len]);
    out[60..68].copy_from_slice(b"BOOKMOBI");
    out[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut offset = 78 + records.len() * 8 + 2;
    for record in &records {
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        offset += record.len();
    }
    out.extend_from_slice(&[0, 0]);
    for record in &records {
        out.extend_from_slice(record);
    }
    Ok(out)
}

fn mobi_rewrite_images(xhtml: &str, image_index: &dyn Fn(&str) -> Option<usize>) -> String {
    // Extract the body, then rewrite src="..." to recindex.
    let lower = xhtml.to_ascii_lowercase();
    let body = match (lower.find("<body"), lower.rfind("</body>")) {
        (Some(start), Some(end)) => {
            let gt = xhtml[start..]
                .find('>')
                .map(|p| start + p + 1)
                .unwrap_or(start);
            &xhtml[gt..end]
        }
        _ => xhtml,
    };
    let mut out = String::with_capacity(body.len());
    let body_lower = body.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < body.len() {
        let Some(rel) = body_lower[pos..].find("src=\"") else {
            out.push_str(&body[pos..]);
            break;
        };
        let at = pos + rel;
        let value_start = at + 5;
        let Some(end_rel) = body[value_start..].find('"') else {
            out.push_str(&body[pos..]);
            break;
        };
        let value = &body[value_start..value_start + end_rel];
        out.push_str(&body[pos..at]);
        match image_index(value) {
            Some(index) => out.push_str(&format!("recindex=\"{index:05}\"")),
            None => out.push_str(&format!("src=\"{value}\"")),
        }
        pos = value_start + end_rel + 1;
    }
    out
}

// ---------- PDF export ----------

/// Export as PDF. Fixed-layout/image books become one image
/// page per page image (JPEG passed through as DCTDecode,
/// other formats decoded and Flate-compressed). Text books
/// become A4 pages set in the standard Adobe CJK font
/// (Ryumin-Light, UniJIS-UCS2-H) with a ToUnicode map, so no
/// font file is embedded and Japanese text stays selectable;
/// viewers without CJK fonts substitute their own.
pub fn export_pdf(book: &Book) -> crate::Result<Vec<u8>> {
    crate::epub::guard_text(|| export_pdf_impl(book))
}

fn export_pdf_impl(book: &Book) -> Result<Vec<u8>, String> {
    let mut pages: Vec<PdfPage> = Vec::new();
    if !book.fixed_layout_pages.is_empty() {
        for page in &book.fixed_layout_pages {
            if let Some(image) = &page.image {
                if let Some(bytes) = book.images.get(&image.href) {
                    if let Some(page) = pdf_image_page(bytes) {
                        pages.push(page);
                    }
                }
            }
        }
    }
    if pages.is_empty() {
        pages = pdf_text_pages(book);
    }
    if pages.is_empty() {
        return Err("nothing to export as pdf".to_string());
    }
    Ok(assemble_pdf(book, &pages))
}

struct PdfPage {
    width: f64,
    height: f64,
    content: Vec<u8>,
    /// (dict entries, stream) image XObjects named /Im0...
    images: Vec<(String, Vec<u8>)>,
}

fn pdf_image_page(bytes: &[u8]) -> Option<PdfPage> {
    // JPEG passthrough when the SOF marker parses.
    if bytes.starts_with(&[0xFF, 0xD8]) {
        if let Some((w, h, components)) = jpeg_dimensions(bytes) {
            let colour = match components {
                1 => "DeviceGray",
                4 => "DeviceCMYK",
                _ => "DeviceRGB",
            };
            let (pw, ph) = fit_page(w, h);
            return Some(PdfPage {
                width: pw,
                height: ph,
                content: format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im0 Do Q\n").into_bytes(),
                images: vec![(
                    format!(
                        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /{colour} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>",
                        bytes.len()
                    ),
                    bytes.to_vec(),
                )],
            });
        }
    }
    let decoded = crate::layout::decode_pixels(bytes, None)?;
    let (w, h) = (decoded.width, decoded.height);
    if w == 0 || h == 0 {
        return None;
    }
    // Premultiplied RGBA -> RGB composited on white.
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in decoded.rgba.as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        for c in &px[..3] {
            rgb.push((u32::from(*c) + 255 - a).min(255) as u8);
        }
    }
    let compressed = deflate(&rgb);
    let (pw, ph) = fit_page(w, h);
    Some(PdfPage {
        width: pw,
        height: ph,
        content: format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im0 Do Q\n").into_bytes(),
        images: vec![(
            format!(
                "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
                compressed.len()
            ),
            compressed,
        )],
    })
}

fn fit_page(w: u32, h: u32) -> (f64, f64) {
    // Points: image pixels at 150dpi, capped to A4-ish bounds.
    let scale = (595.0 / f64::from(w))
        .min(842.0 / f64::from(h))
        .min(72.0 / 150.0);
    (f64::from(w) * scale, f64::from(h) * scale)
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32, u32)> {
    let mut pos = 2usize;
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        let marker = bytes[pos + 1];
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        let len = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        if len < 2 || pos + 2 + len > bytes.len() {
            return None;
        }
        if matches!(marker, 0xC0..=0xC2) && len >= 8 {
            let h = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            let w = u16::from_be_bytes([bytes[pos + 7], bytes[pos + 8]]) as u32;
            let components = u32::from(bytes[pos + 9]);
            if w > 0 && h > 0 {
                return Some((w, h, components));
            }
            return None;
        }
        pos += 2 + len;
    }
    None
}

fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

/// Wrap text to a column width in em units (fullwidth = 1,
/// halfwidth = 0.5), breaking at spaces when possible.
fn wrap_pdf_line(text: &str, max_em: f64) -> Vec<String> {
    let width_of = |c: char| -> f64 {
        if (c as u32) < 0x1100 && !matches!(c, '\u{3000}'..='\u{30ff}') {
            0.5
        } else {
            1.0
        }
    };
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut width = 0.0f64;
    for c in text.chars() {
        let w = width_of(c);
        if width + w > max_em && !current.is_empty() {
            lines.push(current.trim_end().to_string());
            current = String::new();
            width = 0.0;
            if c == ' ' {
                continue;
            }
        }
        current.push(c);
        width += w;
    }
    if !current.trim().is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn pdf_text_pages(book: &Book) -> Vec<PdfPage> {
    // (text, font size) lines across the whole book.
    let mut lines: Vec<(String, f64)> = Vec::new();
    lines.push((book.title.clone(), 20.0));
    if !book.metadata.creators.is_empty() {
        lines.push((book.metadata.creators.join(", "), 12.0));
    }
    lines.push((String::new(), 12.0));
    for chapter in &book.chapters {
        if !chapter.linear {
            continue;
        }
        for block in crate::epub::parse_blocks(&chapter.xhtml, &chapter.href) {
            let mut text = String::new();
            for inline in &block.inlines {
                match inline {
                    crate::epub::Inline::Text { text: t, .. } => text.push_str(t),
                    crate::epub::Inline::Ruby { base, .. } => text.push_str(base),
                    crate::epub::Inline::Math { text: t, .. } => text.push_str(t),
                    _ => {}
                }
            }
            let mut text = text.trim().to_string();
            if text.is_empty() && is_rule_block(&block) {
                text = RULE_TEXT.to_string();
            }
            if text.is_empty() {
                continue;
            }
            let size = match block.tag.as_str() {
                "h1" => 18.0,
                "h2" => 16.0,
                "h3" => 14.0,
                _ => 11.0,
            };
            for line in wrap_pdf_line(&text, 42.0 * 11.0 / size) {
                lines.push((line, size));
            }
            lines.push((String::new(), 6.0));
        }
    }
    // A4, 48pt margins, line height 1.6em.
    let mut pages = Vec::new();
    let mut content = String::new();
    let mut y = 842.0 - 56.0;
    let flush = |pages: &mut Vec<PdfPage>, content: &mut String| {
        if !content.is_empty() {
            pages.push(PdfPage {
                width: 595.0,
                height: 842.0,
                content: std::mem::take(content).into_bytes(),
                images: Vec::new(),
            });
        }
    };
    for (line, size) in lines {
        let advance = size * 1.6;
        if y - advance < 48.0 {
            flush(&mut pages, &mut content);
            y = 842.0 - 56.0;
        }
        y -= advance;
        if line.is_empty() {
            continue;
        }
        let mut hex = String::new();
        for unit in line.encode_utf16() {
            hex.push_str(&format!("{unit:04X}"));
        }
        content.push_str(&format!("BT /F0 {size:.1} Tf 48 {y:.1} Td <{hex}> Tj ET\n"));
    }
    flush(&mut pages, &mut content);
    pages
}

fn assemble_pdf(book: &Book, pages: &[PdfPage]) -> Vec<u8> {
    // Object layout: 1 catalog, 2 pages, 3 font, 4 CID font,
    // 5 ToUnicode, then per page: page, content, images...
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let push = |objects: &mut Vec<Vec<u8>>, body: Vec<u8>| -> usize {
        objects.push(body);
        objects.len() // 1-based object number
    };
    // Reserve 1..=5, fill later.
    for _ in 0..5 {
        objects.push(Vec::new());
    }
    let mut page_objects = Vec::new();
    for page in pages {
        let content_obj = push(
            &mut objects,
            pdf_stream(
                &format!("<< /Length {} >>", page.content.len()),
                &page.content,
            ),
        );
        let mut resources = String::from("<< /Font << /F0 3 0 R >>");
        if !page.images.is_empty() {
            resources.push_str(" /XObject <<");
            for (i, (dict, stream)) in page.images.iter().enumerate() {
                let image_obj = push(&mut objects, pdf_stream(dict, stream));
                resources.push_str(&format!(" /Im{i} {image_obj} 0 R"));
            }
            resources.push_str(" >>");
        }
        resources.push_str(" >>");
        let page_obj = push(
            &mut objects,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources {resources} /Contents {content_obj} 0 R >>",
                page.width, page.height
            )
            .into_bytes(),
        );
        page_objects.push(page_obj);
    }
    let kids: Vec<String> = page_objects.iter().map(|n| format!("{n} 0 R")).collect();
    objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    objects[1] = format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        page_objects.len()
    )
    .into_bytes();
    objects[2] = b"<< /Type /Font /Subtype /Type0 /BaseFont /Ryumin-Light /Encoding /UniJIS-UCS2-H /DescendantFonts [4 0 R] /ToUnicode 5 0 R >>".to_vec();
    objects[3] = b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Ryumin-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >> /DW 1000 >>".to_vec();
    let to_unicode = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n1 beginbfrange\n<0000> <FFFF> <0000>\nendbfrange\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
    objects[4] = pdf_stream(
        &format!("<< /Length {} >>", to_unicode.len()),
        to_unicode.as_bytes(),
    );
    // Info object with title/author (UTF-16BE hex strings).
    let utf16_hex = |s: &str| -> String {
        let mut hex = String::from("FEFF");
        for unit in s.encode_utf16() {
            hex.push_str(&format!("{unit:04X}"));
        }
        hex
    };
    let info_obj = push(
        &mut objects,
        format!(
            "<< /Title <{}> /Author <{}> /Producer (hayate-kumihan) >>",
            utf16_hex(&book.title),
            utf16_hex(&book.metadata.creators.join(", "))
        )
        .into_bytes(),
    );

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info {info_obj} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn pdf_stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(dict.as_bytes());
    out.extend_from_slice(b"\nstream\n");
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

// ---------- Calibre metadata export ----------

/// Calibre `metadata.opf` for the book (the sidecar Calibre
/// writes beside each library book), so hosts can drop the
/// book into a Calibre library folder structure.
pub fn export_calibre_opf(book: &Book) -> String {
    crate::epub::guarded_default(|| {
        let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" unique-identifier=\"uuid\" version=\"2.0\">\n<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n",
    );
        out.push_str(&format!(
            "<dc:title>{}</dc:title>\n",
            xml_escape(&book.title)
        ));
        for creator in &book.metadata.creators {
            out.push_str(&format!(
                "<dc:creator opf:role=\"aut\">{}</dc:creator>\n",
                xml_escape(creator)
            ));
        }
        if let Some(identifier) = &book.metadata.identifier {
            out.push_str(&format!(
                "<dc:identifier id=\"uuid\">{}</dc:identifier>\n",
                xml_escape(identifier)
            ));
        }
        if let Some(language) = &book.metadata.language {
            out.push_str(&format!(
                "<dc:language>{}</dc:language>\n",
                xml_escape(language)
            ));
        }
        if let Some(publisher) = &book.metadata.publisher {
            out.push_str(&format!(
                "<dc:publisher>{}</dc:publisher>\n",
                xml_escape(publisher)
            ));
        }
        if let Some(description) = &book.metadata.description {
            out.push_str(&format!(
                "<dc:description>{}</dc:description>\n",
                xml_escape(description)
            ));
        }
        if let Some(date) = &book.metadata.date {
            out.push_str(&format!("<dc:date>{}</dc:date>\n", xml_escape(date)));
        }
        for subject in &book.metadata.subjects {
            out.push_str(&format!(
                "<dc:subject>{}</dc:subject>\n",
                xml_escape(subject)
            ));
        }
        if let Some(series) = &book.metadata.series {
            out.push_str(&format!(
                "<meta name=\"calibre:series\" content=\"{}\"/>\n",
                xml_escape(series)
            ));
            if let Some(index) = &book.metadata.series_index {
                out.push_str(&format!(
                    "<meta name=\"calibre:series_index\" content=\"{}\"/>\n",
                    xml_escape(index)
                ));
            }
        }
        out.push_str("</metadata>\n<guide>\n");
        if book.cover.is_some() {
            out.push_str("<reference type=\"cover\" href=\"cover.jpg\"/>\n");
        }
        out.push_str("</guide>\n</package>\n");
        out
    })
}

// ---------- cover extraction / thumbnails ----------

/// Cover image with its facts, for library grids.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CoverImage {
    /// Archive path of the image.
    pub href: String,
    /// Media type of the image.
    pub media_type: String,
    /// Pixel width, when known.
    pub width: Option<u32>,
    /// Pixel height, when known.
    pub height: Option<u32>,
    /// The encoded image, shared with the book.
    pub bytes: Arc<[u8]>,
}

/// Extract the declared cover (bytes + media type + size).
/// `None` when the book declares no cover or its bytes are
/// absent; hosts can fall back to the first fixed-layout page
/// via [`page_thumbnail_png`].
pub fn cover_image(book: &Book) -> Option<CoverImage> {
    crate::epub::guarded_default(|| {
        let cover = book.cover.as_ref()?;
        let bytes = book.image(&cover.href)?;
        let info = book.image_info(&cover.href);
        Some(CoverImage {
            href: cover.href.clone(),
            media_type: cover.media_type.clone(),
            width: info.as_ref().and_then(|i| i.width),
            height: info.as_ref().and_then(|i| i.height),
            bytes,
        })
    })
}

/// PNG thumbnail of the cover, scaled to fit `max_width` x
/// `max_height` (never upscaled). Decoding uses the same path
/// and caps as layout (PNG/JPEG/WebP/GIF first frame/BMP/SVG;
/// AVIF is not decoded); `None` when there is no cover or it does not decode.
pub fn cover_thumbnail_png(book: &Book, max_width: u32, max_height: u32) -> Option<Vec<u8>> {
    crate::epub::guarded_default(|| {
        let cover = cover_image(book)?;
        image_thumbnail_png(&cover.bytes, max_width, max_height)
    })
}

/// PNG thumbnail of one fixed-layout page image (comic/PDF/
/// KFX page), for page grids.
pub fn page_thumbnail_png(
    book: &Book,
    page_index: usize,
    max_width: u32,
    max_height: u32,
) -> Option<Vec<u8>> {
    crate::epub::guarded_default(|| {
        let page = book.fixed_layout_pages.get(page_index)?;
        let image = page.image.as_ref()?;
        let bytes = book.images.get(&image.href)?;
        image_thumbnail_png(bytes, max_width, max_height)
    })
}

/// PNG thumbnail of arbitrary image bytes, fit inside the box
/// with a box-average downscale. Alpha is composited on white.
pub fn image_thumbnail_png(bytes: &[u8], max_width: u32, max_height: u32) -> Option<Vec<u8>> {
    crate::epub::guarded_default(|| {
        if max_width == 0 || max_height == 0 || max_width > 8192 || max_height > 8192 {
            return None;
        }
        let decoded = crate::layout::decode_pixels(bytes, None)?;
        let (w, h) = (decoded.width, decoded.height);
        if w == 0 || h == 0 {
            return None;
        }
        let scale = (f64::from(max_width) / f64::from(w))
            .min(f64::from(max_height) / f64::from(h))
            .min(1.0);
        let out_w = ((f64::from(w) * scale).round() as u32).max(1);
        let out_h = ((f64::from(h) * scale).round() as u32).max(1);
        let mut rgb = vec![0u8; (out_w as usize) * (out_h as usize) * 3];
        for oy in 0..out_h {
            let y0 = (u64::from(oy) * u64::from(h) / u64::from(out_h)) as u32;
            let y1 = (((u64::from(oy) + 1) * u64::from(h) / u64::from(out_h)) as u32)
                .max(y0 + 1)
                .min(h);
            for ox in 0..out_w {
                let x0 = (u64::from(ox) * u64::from(w) / u64::from(out_w)) as u32;
                let x1 = (((u64::from(ox) + 1) * u64::from(w) / u64::from(out_w)) as u32)
                    .max(x0 + 1)
                    .min(w);
                let mut sum = [0u64; 3];
                let mut count = 0u64;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let at = ((y as usize) * (w as usize) + x as usize) * 4;
                        let px = &decoded.rgba[at..at + 4];
                        let a = u64::from(px[3]);
                        for (i, c) in px[..3].iter().enumerate() {
                            sum[i] += u64::from(*c) + 255 - a;
                        }
                        count += 1;
                    }
                }
                let at = ((oy as usize) * (out_w as usize) + ox as usize) * 3;
                for i in 0..3 {
                    rgb[at + i] = (sum[i] / count.max(1)).min(255) as u8;
                }
            }
        }
        let img = image::RgbImage::from_raw(out_w, out_h, rgb)?;
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some(png)
    })
}

fn inline_is(ctx: &crate::epub::InlineContext, tags: &[&str]) -> bool {
    ctx.path.iter().any(|e| tags.contains(&e.tag.as_str()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn opds2_json_catalog_parses() {
        let json = r#"{
          "metadata": {"title": "自前OPDS2", "numberOfItems": 2},
          "links": [{"rel": "self", "href": "/opds2", "type": "application/opds+json"}],
          "navigation": [{"title": "棚", "href": "/opds2/shelf", "type": "application/opds+json"}],
          "publications": [{
            "metadata": {
              "title": "自前の本", "identifier": "urn:book:1",
              "author": [{"name": "自前 太郎"}], "language": "ja",
              "publisher": "自前出版", "description": "あらすじ",
              "subject": ["小説"]
            },
            "links": [{"rel": "http://opds-spec.org/acquisition", "href": "/books/1.epub", "type": "application/epub+zip"}],
            "images": [
              {"href": "/books/1.jpg", "type": "image/jpeg"},
              {"href": "/books/1t.jpg", "type": "image/jpeg", "rel": "thumbnail"}
            ]
          }],
          "groups": [{"metadata": {"title": "特集"}, "publications": [{
            "metadata": {"title": "二冊目"},
            "links": [{"rel": "http://opds-spec.org/acquisition/open-access", "href": "/books/2.pdf", "type": "application/pdf"}]
          }]}]
        }"#;
        let cat = parse_opds_catalog(json.as_bytes()).unwrap();
        assert_eq!(cat.title, "自前OPDS2");
        assert_eq!(cat.total_results, Some(2));
        assert_eq!(cat.entries.len(), 3);
        let book = &cat.entries[0];
        assert_eq!(book.title, "自前の本");
        assert_eq!(book.authors, vec!["自前 太郎"]);
        assert_eq!(book.acquisitions[0].href, "/books/1.epub");
        assert_eq!(book.cover.as_deref(), Some("/books/1.jpg"));
        assert_eq!(book.thumbnail.as_deref(), Some("/books/1t.jpg"));
        assert_eq!(cat.entries[1].navigation.as_deref(), Some("/opds2/shelf"));
        assert_eq!(cat.entries[2].title, "二冊目");
        assert!(parse_opds2_catalog(b"{broken").is_err());
    }

    #[test]
    fn text_export_keeps_a_line_for_a_thematic_break() {
        // 章の本文には罫線の字が無い。書き出したファイルにだけ、区切りの 1 行を残す。
        let mut book = sample_book();
        book.chapters[0].xhtml =
            "<html><body><p>前の場面</p><hr/><p>次の場面</p></body></html>".to_string();
        assert_eq!(
            crate::epub::chapter_plain_text(&book.chapters[0]),
            "前の場面\n次の場面"
        );
        let text = export_text(&book);
        assert!(
            text.contains("前の場面\n\n＊　＊　＊\n\n次の場面"),
            "{text}"
        );
    }

    #[test]
    fn text_cbz_docx_mobi_pdf_calibre_exports() {
        // 2x2 red PNG generated in-test.
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([255, 0, 0])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut book = sample_book();
        book.chapters[0].xhtml =
            "<html><body><h1>第一章</h1><p>朝が<strong>来た</strong>。<ruby>海<rt>うみ</rt></ruby>が見えた。</p><p><img src=\"cover.png\" alt=\"表紙\"/></p></body></html>"
                .to_string();
        book.insert_image("cover.png".to_string(), png.clone());
        book.cover = Some(crate::epub::Cover {
            href: "cover.png".to_string(),
            media_type: "image/png".to_string(),
        });
        book.metadata.publisher = Some("自前出版".to_string());
        book.metadata.series = Some("自前シリーズ".to_string());
        book.metadata.series_index = Some("1".to_string());

        let text = export_text(&book);
        assert!(text.contains("第一章"));
        assert!(text.contains("海（うみ）"));
        assert!(text.contains("[画像: 表紙]"));

        // CBZ round-trips through the comic reader.
        let cbz = export_cbz(&book).unwrap();
        let path =
            std::env::temp_dir().join(format!("hayate-export-test-{}.cbz", std::process::id()));
        std::fs::write(&path, &cbz).unwrap();
        let comic = crate::epub::open(&path).unwrap();
        assert_eq!(comic.fixed_layout_pages.len(), 1);
        std::fs::remove_file(&path).ok();

        // DOCX round-trips through the DOCX reader.
        let docx = export_docx(&book).unwrap();
        let path =
            std::env::temp_dir().join(format!("hayate-export-test-{}.docx", std::process::id()));
        std::fs::write(&path, &docx).unwrap();
        let reopened = crate::documents::open_docx(&path).unwrap();
        assert!(crate::epub::chapter_plain_text(&reopened.chapters[0]).contains("朝が来た"));
        std::fs::remove_file(&path).ok();

        // MOBI round-trips through the MOBI reader.
        let mobi = export_mobi(&book).unwrap();
        assert_eq!(&mobi[60..68], b"BOOKMOBI");
        let reopened = crate::mobi::parse_mobi_book(&mobi, "hint").unwrap();
        assert!(reopened.title.contains("自前の本"), "{}", reopened.title);
        assert_eq!(reopened.metadata.creators, vec!["自前 太郎"]);
        assert!(
            crate::epub::chapter_plain_text(&reopened.chapters[0]).contains("朝が来た"),
            "{}",
            reopened.chapters[0].xhtml
        );
        assert!(reopened.cover_bytes().is_some());

        // PDF: text book and image book both produce a
        // parseable PDF for this core's reader.
        let pdf = export_pdf(&book).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        #[cfg(feature = "pdf")]
        {
            let reopened = crate::pdf::parse_pdf_book(&pdf, std::path::Path::new("x.pdf")).unwrap();
            assert!(!reopened.chapters.is_empty());
        }
        #[cfg(not(feature = "pdf"))]
        assert_eq!(
            crate::pdf::parse_pdf_book(&pdf, std::path::Path::new("x.pdf"))
                .unwrap_err()
                .kind(),
            crate::ErrorKind::Unsupported
        );
        let mut comic_book = Book {
            title: "漫画".to_string(),
            fixed_layout: true,
            fixed_layout_pages: vec![crate::epub::FixedLayoutPage {
                spine_index: 0,
                chapter_index: None,
                href: "p1.png".to_string(),
                idref: None,
                linear: true,
                width: Some(2),
                height: Some(2),
                image: Some(crate::epub::FixedLayoutImage {
                    href: "p1.png".to_string(),
                    media_type: "image/png".to_string(),
                    width: Some(2),
                    height: Some(2),
                }),
                page_spread: None,
            }],
            ..Book::default()
        };
        comic_book.insert_image("p1.png".to_string(), png);
        let pdf = export_pdf(&comic_book).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&pdf).contains("/Subtype /Image"));

        let opf = export_calibre_opf(&book);
        assert!(opf.contains("calibre:series"));
        assert!(opf.contains("自前シリーズ"));

        // Cover extraction + thumbnail.
        let cover = cover_image(&book).unwrap();
        assert_eq!(cover.media_type, "image/png");
        assert_eq!(cover.width, Some(2));
        let thumb = cover_thumbnail_png(&book, 1, 1).unwrap();
        assert!(thumb.starts_with(b"\x89PNG"));
        let page_thumb = page_thumbnail_png(&comic_book, 0, 1, 1).unwrap();
        assert!(page_thumb.starts_with(b"\x89PNG"));
        assert!(image_thumbnail_png(b"not an image", 10, 10).is_none());
    }

    use super::*;
    use crate::epub::{Chapter, Metadata};

    const OPDS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:dc="http://purl.org/dc/terms/" xmlns:opensearch="http://a9.com/-/spec/opensearch/1.1/">
  <id>urn:catalog:root</id>
  <title>自前カタログ</title>
  <updated>2026-12-08T00:00:00Z</updated>
  <opensearch:totalResults>2</opensearch:totalResults>
  <link rel="self" href="/opds" type="application/atom+xml;profile=opds-catalog"/>
  <link rel="next" href="/opds?page=2" type="application/atom+xml;profile=opds-catalog"/>
  <entry>
    <id>urn:book:1</id>
    <title>自前の本</title>
    <author><name>自前 太郎</name></author>
    <dc:language>ja</dc:language>
    <summary>あらすじ &amp; 説明</summary>
    <category term="小説"/>
    <link rel="http://opds-spec.org/acquisition" href="/books/1.epub" type="application/epub+zip"/>
    <link rel="http://opds-spec.org/image" href="/books/1.jpg" type="image/jpeg"/>
    <link rel="http://opds-spec.org/image/thumbnail" href="/books/1t.jpg" type="image/jpeg"/>
  </entry>
  <entry>
    <id>urn:shelf:1</id>
    <title>棚</title>
    <link rel="subsection" href="/opds/shelf" type="application/atom+xml;profile=opds-catalog;kind=navigation"/>
  </entry>
</feed>"#;

    #[test]
    fn opds_catalog_parses() {
        let cat = parse_opds_catalog(OPDS.as_bytes()).unwrap();
        assert_eq!(cat.title, "自前カタログ");
        assert_eq!(cat.total_results, Some(2));
        assert_eq!(cat.links.len(), 2);
        assert_eq!(cat.entries.len(), 2);
        let book = &cat.entries[0];
        assert_eq!(book.authors, vec!["自前 太郎"]);
        assert_eq!(book.language.as_deref(), Some("ja"));
        assert_eq!(book.summary.as_deref(), Some("あらすじ & 説明"));
        assert_eq!(book.acquisitions.len(), 1);
        assert_eq!(book.acquisitions[0].href, "/books/1.epub");
        assert_eq!(book.cover.as_deref(), Some("/books/1.jpg"));
        assert_eq!(book.thumbnail.as_deref(), Some("/books/1t.jpg"));
        assert_eq!(cat.entries[1].navigation.as_deref(), Some("/opds/shelf"));
        // Broken input errors, never panics.
        assert!(parse_opds_catalog(b"<feed><entry>").is_ok());
        assert!(parse_opds_catalog(&vec![b'x'; MAX_OPDS_BYTES + 1]).is_err());
    }

    fn sample_book() -> Book {
        Book {
            title: "自前の本 <試>".to_string(),
            metadata: Metadata {
                creators: vec!["自前 太郎".to_string()],
                language: Some("ja".to_string()),
                ..Metadata::default()
            },
            chapters: vec![Chapter {
                href: "c1.xhtml".to_string(),
                xhtml: "<html><body><p>朝が来た。鳥が鳴く！</p></body></html>".to_string(),
                linear: true,
                ..Chapter::default()
            }],
            ..Book::default()
        }
    }

    #[test]
    fn exported_epub_names_never_collide_with_the_package_document() {
        let mut book = sample_book();
        book.chapters[0].href = "content.opf".to_string();
        book.images
            .insert("content.opf".to_string(), vec![1, 2, 3].into());
        let bytes = export_epub(&book).unwrap();
        let archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut names: Vec<String> = archive
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "重複した名前がある: {names:?}");
        for expected in [
            "OEBPS/content.opf",
            "OEBPS/content.opf-2",
            "OEBPS/content.opf-3",
        ] {
            assert!(names.iter().any(|n| n == expected), "{expected}: {names:?}");
        }
    }

    #[test]
    fn mobi_with_too_many_records_is_an_error_not_a_broken_file() {
        let mut book = sample_book();
        // 記録は、記録 0 と本文 1 つと画像と最後の 1 つ。画像が 65,532 枚までなら 65,535 に収まる。
        for i in 0..65_532 {
            book.images.insert(format!("i{i}.png"), vec![0u8].into());
        }
        let bytes = export_mobi(&book).expect("65,535 records fit");
        assert_eq!(u16::from_be_bytes([bytes[76], bytes[77]]), u16::MAX);
        book.images
            .insert("one-more.png".to_string(), vec![0u8].into());
        let error = export_mobi(&book).expect_err("65,536 records do not fit");
        assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded, "{error}");
    }

    #[test]
    fn ssml_and_stats_export() {
        let book = sample_book();
        let ssml = chapter_ssml(&book, 0);
        assert!(ssml.contains("xml:lang=\"ja\""));
        assert!(ssml.contains("<s>朝が来た。</s>"));
        assert!(ssml.contains("<s>鳥が鳴く！</s>"));
        assert!(book_ssml(&book).contains("<p>"));
        // EPUB export round-trips through this core.
        let epub_bytes = export_epub(&book).unwrap();
        let path =
            std::env::temp_dir().join(format!("hayate-export-test-{}.epub", std::process::id()));
        std::fs::write(&path, &epub_bytes).unwrap();
        let reopened = crate::epub::open(&path).unwrap();
        assert!(reopened.title.starts_with("自前の本"), "{}", reopened.title);
        assert_eq!(reopened.metadata.creators, vec!["自前 太郎"]);
        assert_eq!(reopened.chapters.len(), 1);
        assert!(crate::epub::chapter_plain_text(&reopened.chapters[0]).contains("朝が来た"));
        std::fs::remove_file(path).ok();
        let json = stats_json(&book);
        assert!(json.contains("\"title\": \"自前の本 <試>\""));
        assert!(json.contains("\"total_chars\":"));
        assert!(json.contains("\"authors\": [\"自前 太郎\"]"));
    }
}
