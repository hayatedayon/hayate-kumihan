//! Document formats: RTF, DOCX, ODT and XPS/OXPS.
//!
//! Everything converts into the same [`Book`] shape (chapters of
//! XHTML). Macros and external references are never executed or
//! fetched. CHM is reported unsupported explicitly: it is an
//! ITSF container with LZX-compressed HTML. The MIT-labelled
//! pure-Rust libchm formerly vendored the LGPL chmlib C sources
//! and its rewrite still carries port-artifact comments, so a
//! translation origin cannot be ruled out and it is not used
//! in this MIT core.

use crate::book::{
    BookParts, BookWarningKind, ChapterPart, Error, Metadata, PageProgressionDirection, Result,
    TocEntry, Warnings,
};
use crate::formats::{decode_entities, escape_html};
use crate::xml_text::XmlText;
use crate::Limit;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

pub(crate) const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 10_000;
const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5_000;
const MAX_IMAGES: usize = 10_000;
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;

fn title_hint(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "無題".to_string())
}

fn chapter(href: &str, title: &str, body: &str, spine_index: usize) -> ChapterPart {
    ChapterPart {
        href: href.to_string(),
        xhtml: format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{}</title></head><body>{}</body></html>",
            escape_html(title),
            body
        ).into(),
        linear: true,
        spine_index,
        idref: None,
        semantic_types: Vec::new(),
        continued: false,
        itemref_id: None,
        marks: Default::default(),
    }
}

fn finish_book(
    title: String,
    creators: Vec<String>,
    chapters: Vec<ChapterPart>,
    images: HashMap<String, Vec<u8>>,
    toc: Vec<TocEntry>,
    warnings: Warnings,
) -> BookParts {
    let mut book = BookParts {
        title: title.clone(),
        chapters,
        vertical: false,
        page_progression: PageProgressionDirection::Ltr,
        images: crate::book::shared_images(images),
        toc,
        metadata: Metadata {
            titles: vec![title],
            creators,
            ..Metadata::default()
        },
        warnings: warnings.0,
        ..BookParts::default()
    };
    crate::html::warn_pictures_not_in_book(&mut book);
    book
}

/// Read a zip-based document (DOCX/ODT/XPS) into a name -> bytes
/// map with entry, per-entry and total caps. Encrypted entries
/// error from the zip reader.
fn read_zip(path: &Path) -> Result<HashMap<String, Vec<u8>>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    read_zip_reader(std::fs::File::open(path)?)
}

fn read_zip_reader<R: Read + std::io::Seek>(source: R) -> Result<HashMap<String, Vec<u8>>> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut out = HashMap::new();
    let mut total = 0usize;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(Error::zip)?;
        if entry.is_dir() {
            continue;
        }
        let name = match entry.name() {
            Ok(name) => name.replace('\\', "/"),
            Err(_) => continue,
        };
        if name.contains("..") {
            continue;
        }
        let mut bytes = Vec::new();
        crate::cancel::Stoppable(entry.by_ref())
            .take((MAX_ENTRY_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_ENTRY_BYTES {
            return Err(Error::limit_exceeded("zip entry size"));
        }
        total = total.saturating_add(bytes.len());
        if total > MAX_TOTAL_BYTES {
            return Err(Error::limit_exceeded("zip total size"));
        }
        out.insert(name, bytes);
    }
    Ok(out)
}

fn xml_text(files: &HashMap<String, Vec<u8>>, name: &str) -> Option<String> {
    files
        .get(name)
        .map(|b| String::from_utf8_lossy(b).into_owned())
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attr(e: &quick_xml::events::BytesStart, key: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if local_name(a.key.as_ref()) == key {
            return Some(decode_entities(&a.value));
        }
    }
    None
}

/// Collect image entries under a prefix into the book image map.
fn collect_images(
    files: &HashMap<String, Vec<u8>>,
    prefix: &str,
    warnings: &mut Warnings,
) -> HashMap<String, Vec<u8>> {
    let mut images = HashMap::new();
    let mut total = 0usize;
    // 名前の順に数えるので、上限で落ちる画像は開くたびに変わらない。
    let mut names: Vec<&String> = files.keys().filter(|n| n.starts_with(prefix)).collect();
    names.sort();
    for name in names {
        let bytes = &files[name];
        if bytes.len() > MAX_ENTRY_BYTES {
            warnings.push(BookWarningKind::LimitReached(Limit::EntryBytes), Some(name));
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if ![
            ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp", ".avif", ".svg",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext))
        {
            if [
                ".tif", ".tiff", ".emf", ".wmf", ".heic", ".jp2", ".jxl", ".wdp",
            ]
            .iter()
            .any(|ext| lower.ends_with(ext))
            {
                warnings.push(BookWarningKind::ResourceUnsupported, Some(name));
            }
            continue;
        }
        total = total.saturating_add(bytes.len());
        if total > MAX_TOTAL_IMAGE_BYTES || images.len() >= MAX_IMAGES {
            warnings.push(BookWarningKind::LimitReached(Limit::ImageBytes), Some(name));
            continue;
        }
        images.insert(name.clone(), bytes.clone());
    }
    images
}

// ---------- DOCX ----------

/// Open a Word (`.docx`) file as a book.
pub(crate) fn open_docx(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_docx_unguarded(path))
}

fn open_docx_unguarded(path: &Path) -> Result<BookParts> {
    docx_book(read_zip(path)?, path)
}

/// The book of a `.docx` held in memory.
pub(crate) fn docx_from_bytes(bytes: &[u8], path: &Path) -> Result<BookParts> {
    docx_book(read_zip_reader(std::io::Cursor::new(bytes))?, path)
}

/// The book of a `.docx` whose entries are already read. `path` only names
/// the book when the document has no title.
pub(crate) fn docx_book(files: HashMap<String, Vec<u8>>, path: &Path) -> Result<BookParts> {
    let document = xml_text(&files, "word/document.xml").ok_or(Error::missing("document.xml"))?;
    // Relationship id -> target (images, hyperlinks). External
    // targets are kept as link hrefs only, never fetched.
    let mut rels: HashMap<String, String> = HashMap::new();
    if let Some(rels_xml) = xml_text(&files, "word/_rels/document.xml.rels") {
        let mut reader = quick_xml::Reader::from_str(&rels_xml);
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(e)) | Ok(quick_xml::events::Event::Empty(e)) => {
                    if local_name(e.name().as_ref()) == "Relationship" {
                        if let (Some(id), Some(target)) = (attr(&e, "Id"), attr(&e, "Target")) {
                            rels.insert(id, target);
                        }
                    }
                }
                Ok(quick_xml::events::Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
        }
    }
    let (mut title, mut creators) = (title_hint(path), Vec::new());
    if let Some(core) = xml_text(&files, "docProps/core.xml") {
        for (field, text) in xml_fields(&core, &["title", "creator"]) {
            match field {
                "title" => title = text,
                _ => creators.push(text),
            }
        }
    }
    let body = docx_body(&document, &rels);
    let mut warnings = Warnings::default();
    let images = collect_images(&files, "word/media/", &mut warnings);
    let chapters = vec![chapter("document.xhtml", &title, &body, 0)];
    let mut book = finish_book(title, creators, chapters, images, Vec::new(), warnings);
    book.toc = heading_toc(&book);
    Ok(book)
}

/// `names` の要素（名前空間の接頭辞を除いた名前）の、空でない字を文書の順に返す。
fn xml_fields<'a>(source: &str, names: &[&'a str]) -> Vec<(&'a str, String)> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(source);
    let mut capture: Option<&'a str> = None;
    let mut xml = XmlText::default();
    let mut text = String::new();
    let mut fields = Vec::new();
    loop {
        let event = reader.read_event().unwrap_or(Event::Eof);
        let closes = match &event {
            Event::Start(e) => {
                let name = local_name(e.name().as_ref()).to_string();
                if let Some(&wanted) = names.iter().find(|&&wanted| wanted == name) {
                    capture = Some(wanted);
                    text.clear();
                }
                false
            }
            Event::End(e) => capture == Some(local_name(e.name().as_ref())),
            Event::Eof => true,
            // 値を読んでいない間の字は写さない。文書型宣言の実体は、いつでも覚える。
            other => {
                if capture.is_some() || matches!(other, Event::DocType(_)) {
                    xml.push(&mut text, other);
                }
                false
            }
        };
        if let Some(field) = capture.take_if(|_| closes) {
            let value = text.trim();
            if !value.is_empty() {
                fields.push((field, value.to_string()));
            }
        }
        if matches!(event, Event::Eof) {
            return fields;
        }
    }
}

fn docx_body(xml: &str, rels: &HashMap<String, String>) -> String {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    let mut para = String::new();
    let mut para_tag = "p".to_string();
    let mut in_para = false;
    let mut bold = false;
    let mut italic = false;
    let mut in_run_props = false;
    let mut in_text = false;
    let mut link_href: Option<String> = None;
    let mut table_depth = 0usize;
    let mut xml_text = XmlText::default();
    let mut run = String::new();
    loop {
        if crate::cancel::is_cancelled() {
            break;
        }
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => match local_name(e.name().as_ref()) {
                "p" => {
                    in_para = true;
                    para.clear();
                    para_tag = "p".to_string();
                }
                "pStyle" if in_para => {
                    if let Some(style) = attr(&e, "val") {
                        let lower = style.to_ascii_lowercase();
                        if let Some(level) = lower
                            .strip_prefix("heading")
                            .and_then(|n| n.trim().parse::<usize>().ok())
                            .filter(|l| (1..=6).contains(l))
                        {
                            para_tag = format!("h{level}");
                        } else if lower == "title" {
                            para_tag = "h1".to_string();
                        }
                    }
                }
                "rPr" => in_run_props = true,
                "b" if in_run_props => bold = true,
                "i" if in_run_props => italic = true,
                "t" => in_text = true,
                "tab" if in_para => para.push('\t'),
                "br" | "cr" if in_para => para.push_str("<br/>"),
                "hyperlink" => {
                    link_href = attr(&e, "id")
                        .and_then(|id| rels.get(&id).cloned())
                        .filter(|h| {
                            let l = h.to_ascii_lowercase();
                            l.starts_with("http://")
                                || l.starts_with("https://")
                                || l.starts_with("mailto:")
                        });
                    if let Some(href) = &link_href {
                        para.push_str(&format!("<a href=\"{}\">", escape_html(href)));
                    }
                }
                "blip" if in_para => {
                    if let Some(target) = attr(&e, "embed").and_then(|id| rels.get(&id).cloned()) {
                        let src = if target.starts_with("word/") {
                            target
                        } else {
                            format!("word/{target}")
                        };
                        para.push_str(&format!("<img src=\"{}\" alt=\"\"/>", escape_html(&src)));
                    }
                }
                "tbl" => {
                    table_depth += 1;
                    out.push_str("<table>");
                }
                "tr" if table_depth > 0 => out.push_str("<tr>"),
                "tc" if table_depth > 0 => out.push_str("<td>"),
                _ => {}
            },
            Ok(quick_xml::events::Event::Empty(e)) => match local_name(e.name().as_ref()) {
                "pStyle" if in_para => {
                    if let Some(style) = attr(&e, "val") {
                        let lower = style.to_ascii_lowercase();
                        if let Some(level) = lower
                            .strip_prefix("heading")
                            .and_then(|n| n.trim().parse::<usize>().ok())
                            .filter(|l| (1..=6).contains(l))
                        {
                            para_tag = format!("h{level}");
                        }
                    }
                }
                "b" if in_run_props => bold = true,
                "i" if in_run_props => italic = true,
                "tab" if in_para => para.push('\t'),
                "br" | "cr" if in_para => para.push_str("<br/>"),
                "blip" if in_para => {
                    if let Some(target) = attr(&e, "embed").and_then(|id| rels.get(&id).cloned()) {
                        let src = if target.starts_with("word/") {
                            target
                        } else {
                            format!("word/{target}")
                        };
                        para.push_str(&format!("<img src=\"{}\" alt=\"\"/>", escape_html(&src)));
                    }
                }
                _ => {}
            },
            Ok(quick_xml::events::Event::End(e)) => match local_name(e.name().as_ref()) {
                "p" => {
                    if in_para && !para.trim().is_empty() {
                        out.push_str(&format!("<{para_tag}>{para}</{para_tag}>"));
                    }
                    in_para = false;
                }
                "r" => {
                    bold = false;
                    italic = false;
                }
                "rPr" => in_run_props = false,
                "t" => {
                    in_text = false;
                    if in_para && !run.is_empty() {
                        let text = escape_html(&run);
                        if bold && italic {
                            para.push_str(&format!("<strong><em>{text}</em></strong>"));
                        } else if bold {
                            para.push_str(&format!("<strong>{text}</strong>"));
                        } else if italic {
                            para.push_str(&format!("<em>{text}</em>"));
                        } else {
                            para.push_str(&text);
                        }
                    }
                    run.clear();
                }
                "hyperlink" => {
                    if link_href.take().is_some() {
                        para.push_str("</a>");
                    }
                }
                "tbl" => {
                    table_depth = table_depth.saturating_sub(1);
                    out.push_str("</table>");
                }
                "tr" if table_depth > 0 => out.push_str("</tr>"),
                "tc" if table_depth > 0 => out.push_str("</td>"),
                _ => {}
            },
            Ok(quick_xml::events::Event::Eof) => break,
            Err(_) => break,
            Ok(event) => {
                let before = run.len();
                if xml_text.push(&mut run, &event) && !in_text {
                    run.truncate(before);
                }
            }
        }
        if out.len() > MAX_TOTAL_BYTES {
            break;
        }
    }
    out
}

// ---------- ODT ----------

/// Open an OpenDocument text (`.odt`) file as a book.
pub(crate) fn open_odt(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_odt_unguarded(path))
}

fn open_odt_unguarded(path: &Path) -> Result<BookParts> {
    odt_book(read_zip(path)?, path)
}

/// The book of a `.odt` held in memory.
pub(crate) fn odt_from_bytes(bytes: &[u8], path: &Path) -> Result<BookParts> {
    odt_book(read_zip_reader(std::io::Cursor::new(bytes))?, path)
}

/// The book of a `.odt` whose entries are already read. `path` only names
/// the book when the document has no title.
pub(crate) fn odt_book(files: HashMap<String, Vec<u8>>, path: &Path) -> Result<BookParts> {
    let content = xml_text(&files, "content.xml").ok_or(Error::missing("content.xml"))?;
    let (mut title, mut creators) = (title_hint(path), Vec::new());
    if let Some(meta) = xml_text(&files, "meta.xml") {
        for (field, text) in xml_fields(&meta, &["title", "creator", "initial-creator"]) {
            match field {
                "title" => title = text,
                _ if !creators.contains(&text) => creators.push(text),
                _ => {}
            }
        }
    }
    let body = odt_body(&content);
    let mut warnings = Warnings::default();
    let images = collect_images(&files, "Pictures/", &mut warnings);
    let chapters = vec![chapter("content.xhtml", &title, &body, 0)];
    let mut book = finish_book(title, creators, chapters, images, Vec::new(), warnings);
    book.toc = heading_toc(&book);
    Ok(book)
}

fn odt_body(xml: &str) -> String {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    // Stack of open output tags for p/h/list/table structure.
    let mut stack: Vec<String> = Vec::new();
    let mut in_body = false;
    let mut xml_text = XmlText::default();
    let mut chunk = String::new();
    loop {
        if crate::cancel::is_cancelled() {
            break;
        }
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "text" => in_body = true,
                    "p" if in_body => {
                        out.push_str("<p>");
                        stack.push("p".to_string());
                    }
                    "h" if in_body => {
                        let level = attr(&e, "outline-level")
                            .and_then(|v| v.parse::<usize>().ok())
                            .filter(|l| (1..=6).contains(l))
                            .unwrap_or(1);
                        out.push_str(&format!("<h{level}>"));
                        stack.push(format!("h{level}"));
                    }
                    "list" if in_body => {
                        out.push_str("<ul>");
                        stack.push("ul".to_string());
                    }
                    "list-item" if in_body => {
                        out.push_str("<li>");
                        stack.push("li".to_string());
                    }
                    "table" if in_body => {
                        out.push_str("<table>");
                        stack.push("table".to_string());
                    }
                    "table-row" if in_body => {
                        out.push_str("<tr>");
                        stack.push("tr".to_string());
                    }
                    "table-cell" if in_body => {
                        out.push_str("<td>");
                        stack.push("td".to_string());
                    }
                    "a" if in_body => {
                        let href = attr(&e, "href").filter(|h| {
                            let l = h.to_ascii_lowercase();
                            l.starts_with("http://")
                                || l.starts_with("https://")
                                || l.starts_with("mailto:")
                        });
                        match href {
                            Some(href) => {
                                out.push_str(&format!("<a href=\"{}\">", escape_html(&href)));
                                stack.push("a".to_string());
                            }
                            None => stack.push(String::new()),
                        }
                    }
                    "image" if in_body => {
                        if let Some(href) = attr(&e, "href") {
                            out.push_str(&format!(
                                "<img src=\"{}\" alt=\"\"/>",
                                escape_html(&href)
                            ));
                        }
                        stack.push(String::new());
                    }
                    "line-break" if in_body => out.push_str("<br/>"),
                    "tab" if in_body => out.push('\t'),
                    "s" if in_body => out.push(' '),
                    _ => stack.push(String::new()),
                }
            }
            Ok(quick_xml::events::Event::Empty(e)) => {
                if in_body {
                    match local_name(e.name().as_ref()) {
                        "image" => {
                            if let Some(href) = attr(&e, "href") {
                                out.push_str(&format!(
                                    "<img src=\"{}\" alt=\"\"/>",
                                    escape_html(&href)
                                ));
                            }
                        }
                        "line-break" => out.push_str("<br/>"),
                        "tab" => out.push('\t'),
                        "s" => out.push(' '),
                        _ => {}
                    }
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                if local_name(e.name().as_ref()) == "text" {
                    in_body = false;
                }
                if let Some(tag) = stack.pop() {
                    if !tag.is_empty() {
                        out.push_str(&format!("</{tag}>"));
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(_) => break,
            Ok(event) => {
                chunk.clear();
                if xml_text.push(&mut chunk, &event) && in_body {
                    out.push_str(&escape_html(&chunk));
                }
            }
        }
        if out.len() > MAX_TOTAL_BYTES {
            break;
        }
    }
    out
}

// ---------- XPS / OXPS ----------

/// Open an XPS (`.xps`, `.oxps`) file as a book.
pub(crate) fn open_xps(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_xps_unguarded(path))
}

fn open_xps_unguarded(path: &Path) -> Result<BookParts> {
    xps_book(read_zip(path)?, path)
}

/// The book of a `.xps` held in memory.
pub(crate) fn xps_from_bytes(bytes: &[u8], path: &Path) -> Result<BookParts> {
    xps_book(read_zip_reader(std::io::Cursor::new(bytes))?, path)
}

/// The book of a `.xps` whose entries are already read. `path` only names
/// the book when the document has no title.
pub(crate) fn xps_book(files: HashMap<String, Vec<u8>>, path: &Path) -> Result<BookParts> {
    // FixedDocumentSequence -> FixedDocument -> FixedPage, in
    // declared order; fall back to sorted FixedPage parts.
    let mut page_names: Vec<String> = Vec::new();
    let mut doc_names: Vec<String> = Vec::new();
    for (name, bytes) in &files {
        if name.to_ascii_lowercase().ends_with(".fdseq") {
            let xml = String::from_utf8_lossy(bytes);
            for target in xps_sources(&xml) {
                doc_names.push(normalize_part(&target));
            }
        }
    }
    if doc_names.is_empty() {
        let mut names: Vec<String> = files
            .keys()
            .filter(|n| n.to_ascii_lowercase().ends_with(".fdoc"))
            .cloned()
            .collect();
        names.sort();
        doc_names = names;
    }
    for doc in &doc_names {
        if let Some(xml) = xml_text(&files, doc) {
            let base = doc.rsplit_once('/').map(|(d, _)| d.to_string());
            for target in xps_sources(&xml) {
                page_names.push(join_part(base.as_deref(), &target));
            }
        }
    }
    if page_names.is_empty() {
        let mut names: Vec<String> = files
            .keys()
            .filter(|n| n.to_ascii_lowercase().ends_with(".fpage"))
            .cloned()
            .collect();
        names.sort();
        page_names = names;
    }
    if page_names.is_empty() {
        return Err(Error::missing("FixedPage"));
    }
    if page_names.len() > MAX_CHAPTERS {
        return Err(Error::limit_exceeded("page count"));
    }
    let title = title_hint(path);
    let mut chapters = Vec::new();
    let mut warnings = Warnings::default();
    let mut images = collect_images(&files, "Documents/", &mut warnings);
    for (i, name) in page_names.iter().enumerate() {
        if crate::cancel::is_cancelled() {
            break;
        }
        let Some(xml) = xml_text(&files, name) else {
            warnings.push(BookWarningKind::ChapterMissing, Some(name));
            continue;
        };
        let (mut body, svg) = xps_page_body(&xml);
        if let Some(svg) = svg {
            if images.len() < MAX_IMAGES {
                let image_name = format!("xps-page-{}.svg", i + 1);
                body = format!("<p><img src=\"{image_name}\" alt=\"\"/></p>{body}");
                images.insert(image_name, svg);
            } else {
                warnings.push(BookWarningKind::LimitReached(Limit::ImageBytes), Some(name));
            }
        }
        chapters.push(chapter(
            &format!("page{}.xhtml", i + 1),
            &format!("{title} {}", i + 1),
            &body,
            chapters.len(),
        ));
    }
    if chapters.is_empty() {
        return Err(Error::missing("FixedPage content"));
    }
    Ok(finish_book(
        title,
        Vec::new(),
        chapters,
        images,
        Vec::new(),
        warnings,
    ))
}

fn xps_sources(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut reader = quick_xml::Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) | Ok(quick_xml::events::Event::Empty(e)) => {
                if let Some(source) = attr(&e, "Source") {
                    // 上限より 1 件多く持つ。超える本は、呼んだ所が断る。
                    if out.len() <= MAX_CHAPTERS {
                        out.push(source);
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    out
}

fn normalize_part(target: &str) -> String {
    target.trim_start_matches('/').replace('\\', "/")
}

fn join_part(base: Option<&str>, target: &str) -> String {
    if target.starts_with('/') {
        return normalize_part(target);
    }
    let target = normalize_part(target);
    match base {
        Some(base) => format!("{base}/{target}"),
        None => target,
    }
}

/// Convert an XPS colour (`#AARRGGBB`, `#RRGGBB`, or a small set
/// of named colours) to SVG paint plus opacity.
fn xps_color(value: &str) -> Option<(String, f64)> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        let parsed = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            8 => Some((
                format!("#{:06x}", parsed & 0x00ff_ffff),
                (parsed >> 24) as f64 / 255.0,
            )),
            6 => Some((format!("#{hex}"), 1.0)),
            _ => None,
        };
    }
    let named = match value.to_ascii_lowercase().as_str() {
        "black" => "#000000",
        "white" => "#ffffff",
        "red" => "#ff0000",
        "green" => "#008000",
        "blue" => "#0000ff",
        "yellow" => "#ffff00",
        "gray" | "grey" => "#808080",
        "transparent" => return Some(("none".to_string(), 0.0)),
        _ => return None,
    };
    Some((named.to_string(), 1.0))
}

fn xps_number(value: Option<String>) -> Option<f64> {
    value
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

/// XPS abbreviated geometry uses nearly SVG path syntax; the
/// differences are the leading fill-rule command (`F0`/`F1`) and
/// comma/space separators, both normalised here. Returns the SVG
/// path data and fill rule, with a point cap.
fn xps_path_data(data: &str) -> Option<(String, &'static str)> {
    let mut fill_rule = "nonzero";
    let mut out = String::new();
    let mut chars = data.chars().peekable();
    let mut points = 0usize;
    while let Some(c) = chars.next() {
        match c {
            'F' | 'f' => {
                // Fill rule: F0 = even-odd, F1 = nonzero. Only
                // valid at the start, but tolerated anywhere.
                match chars.next() {
                    Some('0') => fill_rule = "evenodd",
                    Some('1') => fill_rule = "nonzero",
                    _ => return None,
                }
            }
            'M' | 'm' | 'L' | 'l' | 'H' | 'h' | 'V' | 'v' | 'C' | 'c' | 'Q' | 'q' | 'S' | 's'
            | 'A' | 'a' | 'Z' | 'z' => {
                out.push(c);
                out.push(' ');
            }
            '0'..='9' | '.' | '-' | '+' | 'e' | 'E' => {
                out.push(c);
                points += 1;
                if points > 200_000 {
                    return None;
                }
            }
            ',' | ' ' | '\t' | '\r' | '\n' => out.push(' '),
            _ => return None,
        }
        if out.len() > 4 * 1024 * 1024 {
            return None;
        }
    }
    if out.trim().is_empty() {
        None
    } else {
        Some((out, fill_rule))
    }
}

/// Glyphs elements carry the page text in `UnicodeString`;
/// each Glyphs run becomes a paragraph. Vector `Path` elements
/// (abbreviated geometry, solid/gradient brushes, canvas and
/// path transforms) become one SVG image per page, returned
/// alongside the body. Images referenced by
/// ImageBrush/ImageSource become img elements.
fn xps_page_body(xml: &str) -> (String, Option<Vec<u8>>) {
    let mut out = String::new();
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut page_width = 816.0f64;
    let mut page_height = 1056.0f64;
    let mut svg_elements: Vec<String> = Vec::new();
    let mut svg_defs: Vec<String> = Vec::new();
    // Stack of (element name, transform attribute) for Canvas
    // nesting; transforms compose by nesting SVG groups.
    let mut stack: Vec<(String, Option<String>)> = Vec::new();
    // Current Path being built (for child brush elements).
    let mut current_path: Option<(String, String)> = None; // (attrs, data)
    let mut brush_target: Option<String> = None; // "fill" / "stroke"
    type GradientStops = Vec<(f64, String, f64)>;
    let mut gradient: Option<(String, String, GradientStops)> = None;
    let mut gradient_count = 0usize;
    let transform_of = |e: &quick_xml::events::BytesStart| -> Option<String> {
        // RenderTransform="m11,m12,m21,m22,dx,dy" abbreviated form.
        let raw = attr(e, "RenderTransform")?;
        let nums: Vec<f64> = raw
            .split([',', ' '])
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        if nums.len() == 6 && nums.iter().all(|n| n.is_finite()) {
            Some(format!(
                "matrix({} {} {} {} {} {})",
                nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]
            ))
        } else {
            None
        }
    };
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "FixedPage" => {
                        if let Some(w) = xps_number(attr(&e, "Width")) {
                            page_width = w.clamp(1.0, 100_000.0);
                        }
                        if let Some(h) = xps_number(attr(&e, "Height")) {
                            page_height = h.clamp(1.0, 100_000.0);
                        }
                    }
                    "Path" => {
                        let mut attrs = String::new();
                        if let Some(fill) = attr(&e, "Fill") {
                            if let Some((paint, opacity)) = xps_color(&fill) {
                                attrs.push_str(&format!(" fill=\"{paint}\""));
                                if opacity < 1.0 {
                                    attrs.push_str(&format!(" fill-opacity=\"{opacity:.3}\""));
                                }
                            }
                        }
                        if let Some(stroke) = attr(&e, "Stroke") {
                            if let Some((paint, opacity)) = xps_color(&stroke) {
                                attrs.push_str(&format!(" stroke=\"{paint}\""));
                                if opacity < 1.0 {
                                    attrs.push_str(&format!(" stroke-opacity=\"{opacity:.3}\""));
                                }
                            }
                        }
                        if let Some(width) = xps_number(attr(&e, "StrokeThickness")) {
                            attrs.push_str(&format!(
                                " stroke-width=\"{}\"",
                                width.clamp(0.0, 1000.0)
                            ));
                        }
                        if let Some(opacity) = xps_number(attr(&e, "Opacity")) {
                            attrs.push_str(&format!(" opacity=\"{}\"", opacity.clamp(0.0, 1.0)));
                        }
                        if let Some(transform) = transform_of(&e) {
                            attrs.push_str(&format!(" transform=\"{transform}\""));
                        }
                        let data = attr(&e, "Data").unwrap_or_default();
                        current_path = Some((attrs, data));
                    }
                    "Path.Fill" => brush_target = Some("fill".to_string()),
                    "Path.Stroke" => brush_target = Some("stroke".to_string()),
                    "SolidColorBrush" => {
                        if let (Some((attrs, _)), Some(target)) = (&mut current_path, &brush_target)
                        {
                            if let Some(color) = attr(&e, "Color") {
                                if let Some((paint, opacity)) = xps_color(&color) {
                                    attrs.push_str(&format!(" {target}=\"{paint}\""));
                                    if opacity < 1.0 {
                                        attrs.push_str(&format!(
                                            " {target}-opacity=\"{opacity:.3}\""
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    "LinearGradientBrush" | "RadialGradientBrush" => {
                        gradient_count += 1;
                        let id = format!("xps-grad-{gradient_count}");
                        let kind = if name.starts_with("Linear") {
                            "linearGradient"
                        } else {
                            "radialGradient"
                        };
                        gradient = Some((id, kind.to_string(), Vec::new()));
                    }
                    "GradientStop" => {
                        if let Some((_, _, stops)) = &mut gradient {
                            let offset = xps_number(attr(&e, "Offset")).unwrap_or(0.0);
                            if let Some(color) = attr(&e, "Color") {
                                if let Some((paint, opacity)) = xps_color(&color) {
                                    if stops.len() < 256 {
                                        stops.push((offset.clamp(0.0, 1.0), paint, opacity));
                                    }
                                }
                            }
                        }
                    }
                    "Glyphs" => {
                        if let Some(text) = attr(&e, "UnicodeString") {
                            if !text.trim().is_empty() {
                                out.push_str(&format!("<p>{}</p>", escape_html(&text)));
                            }
                        }
                    }
                    "ImageBrush" => {
                        if let Some(src) = attr(&e, "ImageSource") {
                            out.push_str(&format!(
                                "<p><img src=\"{}\" alt=\"\"/></p>",
                                escape_html(&normalize_part(&src))
                            ));
                        }
                    }
                    _ => {}
                }
                stack.push((name, transform_of(&e)));
            }
            Ok(quick_xml::events::Event::Empty(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "Glyphs" => {
                        if let Some(text) = attr(&e, "UnicodeString") {
                            if !text.trim().is_empty() {
                                out.push_str(&format!("<p>{}</p>", escape_html(&text)));
                            }
                        }
                    }
                    "ImageBrush" => {
                        if let Some(src) = attr(&e, "ImageSource") {
                            out.push_str(&format!(
                                "<p><img src=\"{}\" alt=\"\"/></p>",
                                escape_html(&normalize_part(&src))
                            ));
                        }
                    }
                    "Path" => {
                        // Self-closing path with attribute brushes.
                        let mut attrs = String::new();
                        if let Some(fill) = attr(&e, "Fill") {
                            if let Some((paint, opacity)) = xps_color(&fill) {
                                attrs.push_str(&format!(" fill=\"{paint}\""));
                                if opacity < 1.0 {
                                    attrs.push_str(&format!(" fill-opacity=\"{opacity:.3}\""));
                                }
                            }
                        } else {
                            attrs.push_str(" fill=\"none\"");
                        }
                        if let Some(stroke) = attr(&e, "Stroke") {
                            if let Some((paint, opacity)) = xps_color(&stroke) {
                                attrs.push_str(&format!(" stroke=\"{paint}\""));
                                if opacity < 1.0 {
                                    attrs.push_str(&format!(" stroke-opacity=\"{opacity:.3}\""));
                                }
                            }
                        }
                        if let Some(width) = xps_number(attr(&e, "StrokeThickness")) {
                            attrs.push_str(&format!(
                                " stroke-width=\"{}\"",
                                width.clamp(0.0, 1000.0)
                            ));
                        }
                        if let Some(opacity) = xps_number(attr(&e, "Opacity")) {
                            attrs.push_str(&format!(" opacity=\"{}\"", opacity.clamp(0.0, 1.0)));
                        }
                        if let Some(transform) = transform_of(&e) {
                            attrs.push_str(&format!(" transform=\"{transform}\""));
                        }
                        if let Some(data) = attr(&e, "Data") {
                            if let Some((d, rule)) = xps_path_data(&data) {
                                if svg_elements.len() < 10_000 {
                                    let group = stack
                                        .iter()
                                        .filter_map(|(_, t)| t.clone())
                                        .collect::<Vec<_>>();
                                    let mut element = String::new();
                                    for t in &group {
                                        element.push_str(&format!("<g transform=\"{t}\">"));
                                    }
                                    element.push_str(&format!(
                                        "<path d=\"{}\" fill-rule=\"{rule}\"{attrs}/>",
                                        escape_html(&d)
                                    ));
                                    for _ in &group {
                                        element.push_str("</g>");
                                    }
                                    svg_elements.push(element);
                                }
                            }
                        }
                    }
                    "GradientStop" => {
                        if let Some((_, _, stops)) = &mut gradient {
                            let offset = xps_number(attr(&e, "Offset")).unwrap_or(0.0);
                            if let Some(color) = attr(&e, "Color") {
                                if let Some((paint, opacity)) = xps_color(&color) {
                                    if stops.len() < 256 {
                                        stops.push((offset.clamp(0.0, 1.0), paint, opacity));
                                    }
                                }
                            }
                        }
                    }
                    "SolidColorBrush" => {
                        if let (Some((attrs, _)), Some(target)) = (&mut current_path, &brush_target)
                        {
                            if let Some(color) = attr(&e, "Color") {
                                if let Some((paint, opacity)) = xps_color(&color) {
                                    attrs.push_str(&format!(" {target}=\"{paint}\""));
                                    if opacity < 1.0 {
                                        attrs.push_str(&format!(
                                            " {target}-opacity=\"{opacity:.3}\""
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "Path" => {
                        if let Some((attrs, data)) = current_path.take() {
                            if let Some((d, rule)) = xps_path_data(&data) {
                                if svg_elements.len() < 10_000 {
                                    let group = stack
                                        .iter()
                                        .take(stack.len().saturating_sub(1))
                                        .filter_map(|(_, t)| t.clone())
                                        .collect::<Vec<_>>();
                                    let mut element = String::new();
                                    for t in &group {
                                        element.push_str(&format!("<g transform=\"{t}\">"));
                                    }
                                    element.push_str(&format!(
                                        "<path d=\"{}\" fill-rule=\"{rule}\"{attrs}/>",
                                        escape_html(&d)
                                    ));
                                    for _ in &group {
                                        element.push_str("</g>");
                                    }
                                    svg_elements.push(element);
                                }
                            }
                        }
                        brush_target = None;
                    }
                    "Path.Fill" | "Path.Stroke" => brush_target = None,
                    "LinearGradientBrush" | "RadialGradientBrush" => {
                        if let Some((id, kind, stops)) = gradient.take() {
                            let mut def = format!("<{kind} id=\"{id}\">");
                            for (offset, paint, opacity) in stops {
                                def.push_str(&format!(
                                    "<stop offset=\"{offset:.3}\" stop-color=\"{paint}\" stop-opacity=\"{opacity:.3}\"/>"
                                ));
                            }
                            def.push_str(&format!("</{kind}>"));
                            if svg_defs.len() < 1_000 {
                                svg_defs.push(def);
                            }
                            if let (Some((attrs, _)), Some(target)) =
                                (&mut current_path, &brush_target)
                            {
                                attrs.push_str(&format!(" {target}=\"url(#{id})\""));
                            }
                        }
                    }
                    _ => {}
                }
                stack.pop();
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        if out.len() > MAX_TOTAL_BYTES {
            break;
        }
    }
    let svg = if svg_elements.is_empty() {
        None
    } else {
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{page_width}\" height=\"{page_height}\" viewBox=\"0 0 {page_width} {page_height}\">"
        );
        if !svg_defs.is_empty() {
            svg.push_str("<defs>");
            for def in &svg_defs {
                svg.push_str(def);
            }
            svg.push_str("</defs>");
        }
        for element in &svg_elements {
            svg.push_str(element);
            if svg.len() > 16 * 1024 * 1024 {
                break;
            }
        }
        svg.push_str("</svg>");
        Some(svg.into_bytes())
    };
    (out, svg)
}

// ---------- RTF ----------

/// Open an RTF (`.rtf`) file as a book.
pub(crate) fn open_rtf(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_rtf_unguarded(path))
}

fn open_rtf_unguarded(path: &Path) -> Result<BookParts> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    rtf_book(&crate::cancel::read_file(path)?, path)
}

/// The book of an RTF document held in memory. `path` only names the book
/// when the document has no title.
pub(crate) fn rtf_book(bytes: &[u8], path: &Path) -> Result<BookParts> {
    let mut warnings = Warnings::default();
    let (title, creators, body, images) = parse_rtf(bytes, &title_hint(path), &mut warnings);
    let chapters = vec![chapter("document.xhtml", &title, &body, 0)];
    let mut book = finish_book(title, creators, chapters, images, Vec::new(), warnings);
    book.toc = heading_toc(&book);
    Ok(book)
}

/// RTF subset: paragraphs, bold/italic, Unicode and code-page
/// escapes, title/author info, tables (`\trowd`/`\cell`/`\row`
/// with cell widths and horizontal/vertical merges), and
/// pictures (`\pict` with `\pngblip`/`\jpegblip` hex data;
/// EMF/WMF metafiles are converted to SVG). Hyperlink field instructions are dropped to their
/// result text. Font/colour tables and similar destinations
/// are skipped.
#[derive(Default)]
struct RtfCell {
    html: String,
    colspan: usize,
    rowspan: usize,
    width_px: Option<i64>,
    header: bool,
    vertical_merge_continuation: bool,
}

fn parse_rtf(
    bytes: &[u8],
    title_hint: &str,
    warnings: &mut Warnings,
) -> (String, Vec<String>, String, HashMap<String, Vec<u8>>) {
    let text = String::from_utf8_lossy(bytes);
    let chars: Vec<char> = text.chars().collect();
    let mut title: Option<String> = None;
    let mut creators: Vec<String> = Vec::new();
    let mut body = String::new();
    let mut para = String::new();
    let mut run = String::new();
    let mut run_bold = false;
    let mut run_italic = false;
    let mut bold = false;
    let mut italic = false;
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    let mut last_image: Vec<u8> = Vec::new();
    // Table state.
    let mut table_rows: Vec<Vec<RtfCell>> = Vec::new();
    let mut current_row: Vec<RtfCell> = Vec::new();
    let mut cell_defs: Vec<(Option<i64>, bool, bool)> = Vec::new(); // width, hmerge cont, vmerge cont
    let mut pending_hmerge = false;
    let mut pending_vmerge = false;
    let mut row_header = false;
    let mut in_table = false;
    let mut last_cellx: i64 = 0;
    // Picture state.
    let mut pict_depth: Option<usize> = None;
    let mut pict_format = String::new();
    let mut pict_hex = String::new();
    let mut pict_width_goal: Option<i64> = None;
    let mut pict_height_goal: Option<i64> = None;
    // \shppict / \nonshppict carry the same picture twice
    // (often EMF + WMF); the fallback copy is dropped when it
    // follows a shape picture of the same goal size.
    let mut pict_fallback = false;
    let mut last_shape_goal: Option<(Option<i64>, Option<i64>)> = None;
    // Destination groups to skip entirely.
    let skip_dests = [
        "fonttbl",
        "colortbl",
        "stylesheet",
        "object",
        "header",
        "footer",
        "footnote",
        "annotation",
        "generator",
        "themedata",
        "colorschememapping",
        "datastore",
        "listtable",
        "listoverridetable",
        "rsidtbl",
        "mmathPr",
        "wgrffmtfilter",
        "filetbl",
        "revtbl",
        "fldinst",
        "listtext",
        "pntext",
        "blipuid",
        "shpinst",
        "sp",
        "do",
        "objdata",
        "result",
    ];
    // Saved skipping depth per group, restored on group end so
    // nested groups inside a skipped destination cannot end the
    // skip early.
    let mut group_stack: Vec<usize> = Vec::new();
    let mut skipping = 0usize;
    let mut info_field: Option<String> = None;
    let mut codepage_shift_jis = false;
    let mut i = 0usize;
    fn flush_para(body: &mut String, para: &mut String) {
        if !para.trim().is_empty() {
            body.push_str(&format!("<p>{}</p>", para.trim()));
        }
        para.clear();
    }
    fn flush_table(body: &mut String, rows: &mut Vec<Vec<RtfCell>>) {
        if rows.is_empty() {
            return;
        }
        // Vertical merges: a continuation cell grows the rowspan
        // of the nearest non-continuation cell above it in the
        // same column and is then removed.
        let mut grid: Vec<Vec<RtfCell>> = std::mem::take(rows);
        for r in 1..grid.len() {
            for c in 0..grid[r].len() {
                if grid[r][c].vertical_merge_continuation {
                    for above in (0..r).rev() {
                        if c < grid[above].len() && !grid[above][c].vertical_merge_continuation {
                            grid[above][c].rowspan += 1;
                            break;
                        }
                    }
                }
            }
        }
        body.push_str("<table>");
        for row in grid {
            body.push_str("<tr>");
            for cell in row {
                if cell.vertical_merge_continuation {
                    continue;
                }
                let tag = if cell.header { "th" } else { "td" };
                let mut attrs = String::new();
                if cell.colspan > 1 {
                    attrs.push_str(&format!(" colspan=\"{}\"", cell.colspan));
                }
                if cell.rowspan > 1 {
                    attrs.push_str(&format!(" rowspan=\"{}\"", cell.rowspan));
                }
                if let Some(width) = cell.width_px.filter(|w| *w > 0) {
                    attrs.push_str(&format!(" style=\"width:{}px\"", width));
                }
                body.push_str(&format!("<{tag}{attrs}>{}</{tag}>", cell.html.trim()));
            }
            body.push_str("</tr>");
        }
        body.push_str("</table>");
    }
    let mut pace = crate::cancel::Pace::default();
    while i < chars.len() {
        if pace.stop(i) {
            break;
        }
        let c = chars[i];
        match c {
            '{' => {
                group_stack.push(skipping);
                i += 1;
            }
            '}' => {
                if pict_depth == Some(group_stack.len()) {
                    // End of the \pict group: decode the hex data.
                    pict_depth = None;
                    let ext = match pict_format.as_str() {
                        "png" => Some("png"),
                        "jpeg" => Some("jpg"),
                        "emf" | "wmf" => Some("svg"),
                        _ => None,
                    };
                    if ext.is_none() && !pict_hex.is_empty() {
                        warnings.push(BookWarningKind::ResourceUnsupported, None);
                    }
                    if let Some(ext) = ext {
                        let hex: String =
                            pict_hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
                        if hex.len().is_multiple_of(2) && hex.len() / 2 <= MAX_ENTRY_BYTES {
                            let data: Option<Vec<u8>> = (0..hex.len())
                                .step_by(2)
                                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
                                .collect();
                            let data = data.and_then(|d| {
                                if pict_format == "emf" || pict_format == "wmf" {
                                    metafile_to_svg(&d)
                                } else {
                                    Some(d)
                                }
                            });
                            if data.as_ref().is_none_or(|d| d.is_empty()) {
                                warnings.push(BookWarningKind::ResourceUnreadable, None);
                            }
                            if let Some(data) = data.filter(|d| !d.is_empty()) {
                                let duplicate_fallback = pict_fallback
                                    && last_shape_goal == Some((pict_width_goal, pict_height_goal));
                                if !pict_fallback {
                                    last_shape_goal = Some((pict_width_goal, pict_height_goal));
                                }
                                // \shppict and \nonshppict carry the
                                // same picture twice; keep one.
                                if !duplicate_fallback
                                    && data != last_image
                                    && (images.len() >= MAX_IMAGES
                                        || total_image_bytes + data.len() > MAX_TOTAL_IMAGE_BYTES)
                                {
                                    warnings.push(
                                        BookWarningKind::LimitReached(Limit::ImageBytes),
                                        None,
                                    );
                                }
                                if !duplicate_fallback
                                    && data != last_image
                                    && images.len() < MAX_IMAGES
                                    && total_image_bytes + data.len() <= MAX_TOTAL_IMAGE_BYTES
                                {
                                    total_image_bytes += data.len();
                                    last_image = data.clone();
                                    let name = format!("rtf-image-{}.{ext}", images.len() + 1);
                                    images.insert(name.clone(), data);
                                    flush_run(&mut para, &mut run, run_bold, run_italic);
                                    if in_table {
                                        para.push_str(&format!("<img src=\"{name}\" alt=\"\"/>"));
                                    } else {
                                        flush_para(&mut body, &mut para);
                                        flush_table(&mut body, &mut table_rows);
                                        let mut style = String::new();
                                        if let Some(w) = pict_width_goal
                                            .map(|twips| twips / 15)
                                            .filter(|w| *w > 0)
                                        {
                                            style.push_str(&format!("width:{w}px;"));
                                        }
                                        if let Some(h) = pict_height_goal
                                            .map(|twips| twips / 15)
                                            .filter(|h| *h > 0)
                                        {
                                            style.push_str(&format!("height:{h}px;"));
                                        }
                                        if style.is_empty() {
                                            body.push_str(&format!(
                                                "<p><img src=\"{name}\" alt=\"\"/></p>"
                                            ));
                                        } else {
                                            body.push_str(&format!(
                                                "<p><img src=\"{name}\" alt=\"\" style=\"{style}\"/></p>"
                                            ));
                                        }
                                    }
                                }
                            }
                        } else {
                            warnings.push(
                                if hex.len() / 2 > MAX_ENTRY_BYTES {
                                    BookWarningKind::LimitReached(Limit::EntryBytes)
                                } else {
                                    BookWarningKind::ResourceUnreadable
                                },
                                None,
                            );
                        }
                    }
                    pict_hex.clear();
                    pict_format.clear();
                    pict_width_goal = None;
                    pict_height_goal = None;
                }
                skipping = group_stack.pop().unwrap_or(0);
                if info_field.is_some() && group_stack.len() <= 2 {
                    info_field = None;
                }
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                let next = chars[i];
                if next == '\'' {
                    // \'xx code-page byte.
                    let hex: String = chars[i + 1..(i + 3).min(chars.len())].iter().collect();
                    if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                        if skipping == 0 && pict_depth.is_none() {
                            let raw = [byte];
                            let decoded = if codepage_shift_jis {
                                let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(&raw);
                                cow.into_owned()
                            } else {
                                let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(&raw);
                                cow.into_owned()
                            };
                            push_run(
                                &mut para,
                                &mut run,
                                &mut run_bold,
                                &mut run_italic,
                                &decoded,
                                bold,
                                italic,
                            );
                        }
                    }
                    i += 3;
                } else if next.is_ascii_alphabetic() {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word: String = chars[start..i].iter().collect();
                    let num_start = i;
                    if i < chars.len() && chars[i] == '-' {
                        i += 1;
                    }
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                    let number: Option<i64> = if i > num_start {
                        chars[num_start..i].iter().collect::<String>().parse().ok()
                    } else {
                        None
                    };
                    if i < chars.len() && chars[i] == ' ' {
                        i += 1;
                    }
                    if pict_depth.is_some() {
                        match word.as_str() {
                            "pngblip" => pict_format = "png".to_string(),
                            "jpegblip" => pict_format = "jpeg".to_string(),
                            "emfblip" => pict_format = "emf".to_string(),
                            "wmetafile" => pict_format = "wmf".to_string(),
                            "picwgoal" => pict_width_goal = number,
                            "pichgoal" => pict_height_goal = number,
                            _ => {}
                        }
                        continue;
                    }
                    if word == "shppict" {
                        pict_fallback = false;
                        continue;
                    }
                    if word == "nonshppict" {
                        pict_fallback = true;
                        continue;
                    }
                    if word == "pict" && skipping == 0 {
                        pict_depth = Some(group_stack.len());
                        pict_format.clear();
                        pict_hex.clear();
                        pict_width_goal = None;
                        pict_height_goal = None;
                        continue;
                    }
                    if skip_dests.contains(&word.as_str()) {
                        skipping += 1;
                        continue;
                    }
                    if skipping > 0 {
                        continue;
                    }
                    match word.as_str() {
                        "trowd" => {
                            in_table = true;
                            cell_defs.clear();
                            pending_hmerge = false;
                            pending_vmerge = false;
                            row_header = false;
                            last_cellx = 0;
                        }
                        "trhdr" => row_header = true,
                        "clmgf" => pending_hmerge = false,
                        "clmrg" => pending_hmerge = true,
                        "clvmgf" => pending_vmerge = false,
                        "clvmrg" => pending_vmerge = true,
                        "cellx" => {
                            let right = number.unwrap_or(last_cellx);
                            let width = (right - last_cellx) / 15;
                            last_cellx = right;
                            if cell_defs.len() < 256 {
                                cell_defs.push((Some(width), pending_hmerge, pending_vmerge));
                            }
                            pending_hmerge = false;
                            pending_vmerge = false;
                        }
                        "intbl" => in_table = true,
                        "cell" => {
                            flush_run(&mut para, &mut run, run_bold, run_italic);
                            let index = current_row.len();
                            let (width, hmerge, vmerge) = cell_defs
                                .get(index)
                                .copied()
                                .unwrap_or((None, false, false));
                            if hmerge {
                                if let Some(prev) = current_row.last_mut() {
                                    prev.colspan += 1;
                                }
                                para.clear();
                            } else if current_row.len() < 256 {
                                current_row.push(RtfCell {
                                    html: std::mem::take(&mut para),
                                    colspan: 1,
                                    rowspan: 1,
                                    width_px: width,
                                    header: row_header,
                                    vertical_merge_continuation: vmerge,
                                });
                            } else {
                                para.clear();
                            }
                        }
                        "row" => {
                            if !current_row.is_empty() && table_rows.len() < 5_000 {
                                table_rows.push(std::mem::take(&mut current_row));
                            } else {
                                current_row.clear();
                            }
                            in_table = false;
                        }
                        "par" | "sect" => {
                            flush_run(&mut para, &mut run, run_bold, run_italic);
                            if in_table {
                                if !para.trim().is_empty() {
                                    para.push_str("<br/>");
                                }
                            } else {
                                flush_table(&mut body, &mut table_rows);
                                flush_para(&mut body, &mut para);
                            }
                        }
                        "line" => {
                            flush_run(&mut para, &mut run, run_bold, run_italic);
                            para.push_str("<br/>");
                        }
                        "tab" => {
                            flush_run(&mut para, &mut run, run_bold, run_italic);
                            para.push('\t');
                        }
                        "b" => bold = number != Some(0),
                        "i" => italic = number != Some(0),
                        "pard" => {
                            bold = false;
                            italic = false;
                            if number.is_none() {
                                // \pard outside a table ends table
                                // paragraph state in most writers.
                            }
                        }
                        "ansicpg" => codepage_shift_jis = number == Some(932),
                        "title" | "author" => info_field = Some(word.clone()),
                        "u" => {
                            if let Some(n) = number {
                                let code = if n < 0 { n + 65536 } else { n } as u32;
                                if let Some(ch) = char::from_u32(code) {
                                    push_run(
                                        &mut para,
                                        &mut run,
                                        &mut run_bold,
                                        &mut run_italic,
                                        &ch.to_string(),
                                        bold,
                                        italic,
                                    );
                                }
                            }
                            // Skip the fallback character.
                            if i < chars.len() && chars[i] == '?' {
                                i += 1;
                            }
                        }
                        _ => {}
                    }
                } else {
                    // Control symbol: \{ \} \\ \~ \- \_ etc.
                    if skipping == 0 && pict_depth.is_none() {
                        match next {
                            '{' | '}' | '\\' => push_run(
                                &mut para,
                                &mut run,
                                &mut run_bold,
                                &mut run_italic,
                                &next.to_string(),
                                bold,
                                italic,
                            ),
                            '~' => push_run(
                                &mut para,
                                &mut run,
                                &mut run_bold,
                                &mut run_italic,
                                "\u{00a0}",
                                bold,
                                italic,
                            ),
                            '-' => {}
                            '_' => push_run(
                                &mut para,
                                &mut run,
                                &mut run_bold,
                                &mut run_italic,
                                "-",
                                bold,
                                italic,
                            ),
                            '*' => {
                                // \* marks an ignorable destination;
                                // the following word decides.
                            }
                            _ => {}
                        }
                    }
                    i += 1;
                }
            }
            '\r' | '\n' => i += 1,
            _ => {
                if pict_depth.is_some() {
                    if c.is_ascii_hexdigit() && pict_hex.len() <= MAX_ENTRY_BYTES * 2 {
                        pict_hex.push(c);
                    }
                    i += 1;
                    continue;
                }
                if skipping == 0 {
                    if let Some(field) = &info_field {
                        let start = i;
                        while i < chars.len() && chars[i] != '}' && chars[i] != '\\' {
                            i += 1;
                        }
                        let value: String = chars[start..i].iter().collect();
                        let value = value.trim().to_string();
                        if !value.is_empty() {
                            if field == "title" {
                                title = Some(value);
                            } else if !creators.contains(&value) {
                                creators.push(value);
                            }
                        }
                        continue;
                    }
                    push_run(
                        &mut para,
                        &mut run,
                        &mut run_bold,
                        &mut run_italic,
                        &c.to_string(),
                        bold,
                        italic,
                    );
                }
                i += 1;
            }
        }
        if body.len() > MAX_TOTAL_BYTES {
            break;
        }
    }
    flush_run(&mut para, &mut run, run_bold, run_italic);
    if !current_row.is_empty() {
        table_rows.push(current_row);
    }
    flush_table(&mut body, &mut table_rows);
    flush_para(&mut body, &mut para);
    (
        title.unwrap_or_else(|| title_hint.to_string()),
        creators,
        body,
        images,
    )
}

fn flush_run(para: &mut String, run: &mut String, bold: bool, italic: bool) {
    if run.is_empty() {
        return;
    }
    let escaped = escape_html(run);
    if bold && italic {
        para.push_str(&format!("<strong><em>{escaped}</em></strong>"));
    } else if bold {
        para.push_str(&format!("<strong>{escaped}</strong>"));
    } else if italic {
        para.push_str(&format!("<em>{escaped}</em>"));
    } else {
        para.push_str(&escaped);
    }
    run.clear();
}

fn push_run(
    para: &mut String,
    run: &mut String,
    run_bold: &mut bool,
    run_italic: &mut bool,
    text: &str,
    bold: bool,
    italic: bool,
) {
    if !run.is_empty() && (*run_bold != bold || *run_italic != italic) {
        flush_run(para, run, *run_bold, *run_italic);
    }
    *run_bold = bold;
    *run_italic = italic;
    run.push_str(text);
}

/// TOC from h1-h3 headings in the first chapter.
fn heading_toc(book: &BookParts) -> Vec<TocEntry> {
    let href = book.chapters.first().map_or("", |c| c.href.as_str());
    crate::formats::heading_toc(&book.chapters, href)
}

// ---------- EMF/WMF metafiles to SVG ----------
//
// RTF pictures are often Windows metafiles (`\emfblip` /
// `\wmetafile`) rather than raster blips. The record subset
// Word actually emits for drawings — pens, brushes, fonts,
// lines, polygons, ellipses, rectangles, paths, text and
// embedded DIBs — is converted to SVG here, which the layout
// image path already rasterises with the usual caps. Records
// outside the subset are skipped, never guessed at.

#[derive(Clone, Copy)]
struct MetaPen {
    style: u32,
    width: f64,
    color: [u8; 3],
}

#[derive(Clone, Copy)]
struct MetaBrush {
    style: u32,
    color: [u8; 3],
}

#[derive(Clone)]
struct MetaFont {
    height: f64,
    bold: bool,
    italic: bool,
    family: String,
}

#[derive(Clone)]
struct MetaState {
    pen: MetaPen,
    brush: MetaBrush,
    font: MetaFont,
    text_color: [u8; 3],
    bk_color: [u8; 3],
    bk_transparent: bool,
    pos: (f64, f64),
    // World transform [a b c d e f].
    transform: [f64; 6],
}

impl Default for MetaState {
    fn default() -> Self {
        Self {
            pen: MetaPen {
                style: 0,
                width: 1.0,
                color: [0, 0, 0],
            },
            brush: MetaBrush {
                style: 1, // hollow
                color: [255, 255, 255],
            },
            font: MetaFont {
                height: 12.0,
                bold: false,
                italic: false,
                family: String::new(),
            },
            text_color: [0, 0, 0],
            bk_color: [255, 255, 255],
            bk_transparent: true,
            pos: (0.0, 0.0),
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }
}

struct MetaSvg {
    elements: Vec<String>,
    bbox: (f64, f64, f64, f64),
    points: usize,
}

impl MetaSvg {
    fn new() -> Self {
        Self {
            elements: Vec::new(),
            bbox: (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
            points: 0,
        }
    }
    fn touch(&mut self, x: f64, y: f64) {
        if x.is_finite() && y.is_finite() && x.abs() < 1e7 && y.abs() < 1e7 {
            self.bbox.0 = self.bbox.0.min(x);
            self.bbox.1 = self.bbox.1.min(y);
            self.bbox.2 = self.bbox.2.max(x);
            self.bbox.3 = self.bbox.3.max(y);
        }
    }
    fn push(&mut self, element: String) {
        if self.elements.len() < 20_000 {
            self.elements.push(element);
        }
    }
    fn finish(self, view: Option<(f64, f64, f64, f64)>) -> Option<Vec<u8>> {
        if self.elements.is_empty() {
            return None;
        }
        let (x, y, w, h) = match view {
            Some((x, y, w, h)) if w > 0.0 && h > 0.0 && w < 1e7 && h < 1e7 => (x, y, w, h),
            _ => {
                if self.bbox.0 == f64::MAX {
                    return None;
                }
                let w = (self.bbox.2 - self.bbox.0).max(1.0);
                let h = (self.bbox.3 - self.bbox.1).max(1.0);
                (self.bbox.0, self.bbox.1, w, h)
            }
        };
        // Display size: cap the long side at 1600px like other
        // SVG images, keeping the viewBox in logical units.
        let scale = (1600.0 / w.max(h)).min(1.0);
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{:.0}\" height=\"{:.0}\" viewBox=\"{x:.2} {y:.2} {w:.2} {h:.2}\">",
            (w * scale).max(1.0),
            (h * scale).max(1.0)
        );
        for element in &self.elements {
            svg.push_str(element);
            if svg.len() > 8 * 1024 * 1024 {
                return None;
            }
        }
        svg.push_str("</svg>");
        Some(svg.into_bytes())
    }
}

fn meta_colorref(v: u32) -> [u8; 3] {
    [
        (v & 0xFF) as u8,
        ((v >> 8) & 0xFF) as u8,
        ((v >> 16) & 0xFF) as u8,
    ]
}

fn meta_rgb(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn meta_apply(state: &MetaState, x: f64, y: f64) -> (f64, f64) {
    let [a, b, c, d, e, f] = state.transform;
    (a * x + c * y + e, b * x + d * y + f)
}

fn meta_paint_attrs(state: &MetaState, fill: bool, stroke: bool) -> String {
    let mut attrs = String::new();
    if fill && state.brush.style != 1 {
        attrs.push_str(&format!(" fill=\"{}\"", meta_rgb(state.brush.color)));
    } else {
        attrs.push_str(" fill=\"none\"");
    }
    if stroke && state.pen.style != 5 {
        attrs.push_str(&format!(
            " stroke=\"{}\" stroke-width=\"{:.2}\"",
            meta_rgb(state.pen.color),
            state.pen.width.max(0.1)
        ));
        match state.pen.style {
            1 => attrs.push_str(" stroke-dasharray=\"6 4\""),
            2 => attrs.push_str(" stroke-dasharray=\"2 3\""),
            3 => attrs.push_str(" stroke-dasharray=\"8 3 2 3\""),
            4 => attrs.push_str(" stroke-dasharray=\"8 3 2 3 2 3\""),
            _ => {}
        }
    }
    attrs
}

fn meta_points_attr(svg: &mut MetaSvg, state: &MetaState, pts: &[(f64, f64)]) -> String {
    let mut out = String::new();
    for (x, y) in pts {
        let (x, y) = meta_apply(state, *x, *y);
        svg.touch(x, y);
        out.push_str(&format!("{x:.2},{y:.2} "));
    }
    out
}

fn meta_text_element(svg: &mut MetaSvg, state: &MetaState, x: f64, y: f64, text: &str) {
    let text = text.trim_end_matches('\0');
    if text.trim().is_empty() {
        return;
    }
    let (x, y) = meta_apply(state, x, y);
    svg.touch(x, y);
    let size = state.font.height.abs().clamp(1.0, 1000.0);
    let mut attrs = format!(
        "x=\"{x:.2}\" y=\"{y:.2}\" font-size=\"{size:.1}\" fill=\"{}\"",
        meta_rgb(state.text_color)
    );
    if state.font.bold {
        attrs.push_str(" font-weight=\"bold\"");
    }
    if state.font.italic {
        attrs.push_str(" font-style=\"italic\"");
    }
    if !state.font.family.is_empty() {
        attrs.push_str(&format!(
            " font-family=\"{}\"",
            escape_html(&state.font.family)
        ));
    }
    svg.push(format!("<text {attrs}>{}</text>", escape_html(text)));
}

/// Wrap a DIB (BITMAPINFO + pixels) as a BMP file for SVG
/// `<image>` embedding.
fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if !(12..=256).contains(&header_size) || header_size > dib.len() {
        return None;
    }
    let (bit_count, colors_used, compression) = if header_size >= 40 {
        (
            u16::from_le_bytes(dib[14..16].try_into().ok()?),
            u32::from_le_bytes(dib[32..36].try_into().ok()?),
            u32::from_le_bytes(dib[16..20].try_into().ok()?),
        )
    } else {
        (u16::from_le_bytes(dib[10..12].try_into().ok()?), 0, 0)
    };
    if compression != 0 && compression != 3 {
        return None; // BI_RGB / BI_BITFIELDS only
    }
    let palette_entries = if bit_count <= 8 {
        if colors_used > 0 {
            colors_used as usize
        } else {
            1usize << bit_count
        }
    } else {
        0
    };
    let entry_size = if header_size >= 40 { 4 } else { 3 };
    let pixel_offset = 14 + header_size + palette_entries * entry_size;
    if pixel_offset > 14 + dib.len() {
        return None;
    }
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&(pixel_offset as u32).to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 0xF) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn meta_dib_image(
    svg: &mut MetaSvg,
    state: &MetaState,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    dib: &[u8],
) {
    if dib.len() > 16 * 1024 * 1024 {
        return;
    }
    let Some(bmp) = dib_to_bmp(dib) else { return };
    let (x, y) = meta_apply(state, x, y);
    svg.touch(x, y);
    svg.touch(x + w, y + h);
    svg.push(format!(
        "<image x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\" href=\"data:image/bmp;base64,{}\"/>",
        w.abs().max(1.0),
        h.abs().max(1.0),
        base64_encode(&bmp)
    ));
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn le_i16(b: &[u8], at: usize) -> Option<i16> {
    Some(i16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn le_i32(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn le_f32(b: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(f32::from_le_bytes(
        b.get(at..at + 4)?.try_into().ok()?,
    )))
}

/// Convert an EMF or WMF metafile to SVG bytes. `None` when
/// nothing drawable was found.
fn metafile_to_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > MAX_ENTRY_BYTES {
        return None;
    }
    // EMF header signature " EMF" at offset 40.
    if bytes.len() > 44 && &bytes[40..44] == b" EMF" {
        emf_to_svg(bytes)
    } else {
        wmf_to_svg(bytes)
    }
}

fn wmf_to_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 0usize;
    let mut view: Option<(f64, f64, f64, f64)> = None;
    // Placeable header.
    if bytes.len() > 22 && bytes[0..4] == [0xD7, 0xCD, 0xC6, 0x9A] {
        let left = f64::from(le_i16(bytes, 6)?);
        let top = f64::from(le_i16(bytes, 8)?);
        let right = f64::from(le_i16(bytes, 10)?);
        let bottom = f64::from(le_i16(bytes, 12)?);
        if right > left && bottom > top {
            view = Some((left, top, right - left, bottom - top));
        }
        pos = 22;
    }
    // Standard header: type, header size (words), version...
    let header_words = le_u16(bytes, pos + 2)? as usize;
    if header_words < 9 {
        return None;
    }
    pos += header_words * 2;
    let mut svg = MetaSvg::new();
    let mut state = MetaState::default();
    let mut saved: Vec<MetaState> = Vec::new();
    let mut objects: Vec<Option<MetaObject>> = Vec::new();
    let mut window_org = (0.0f64, 0.0f64);
    let mut window_ext: Option<(f64, f64)> = None;
    let mut records = 0usize;
    while pos + 6 <= bytes.len() && records < 100_000 {
        records += 1;
        let size_words = le_u32(bytes, pos)? as usize;
        let function = le_u16(bytes, pos + 4)?;
        if size_words < 3 || pos + size_words * 2 > bytes.len() {
            break;
        }
        let params = &bytes[pos + 6..pos + size_words * 2];
        pos += size_words * 2;
        if function == 0 {
            break;
        }
        let p16 = |i: usize| le_i16(params, i * 2).map(f64::from).unwrap_or(0.0);
        let pu16 = |i: usize| le_u16(params, i * 2).unwrap_or(0);
        let pu32 = |i: usize| le_u32(params, i * 4).unwrap_or(0);
        match function {
            0x020B => window_org = (p16(1), p16(0)), // SetWindowOrg (y, x)
            0x020C => window_ext = Some((p16(1), p16(0))), // SetWindowExt (y, x)
            0x001E => {
                if saved.len() < 64 {
                    saved.push(state.clone());
                }
            }
            0x0127 => {
                // RestoreDC: negative = relative depth.
                let depth = le_i16(params, 0).unwrap_or(-1);
                let keep = if depth < 0 {
                    saved.len().saturating_sub((-depth) as usize)
                } else {
                    (depth as usize).saturating_sub(1)
                };
                if let Some(restored) = saved.get(keep).cloned() {
                    state = restored;
                    saved.truncate(keep);
                }
            }
            0x02FA => {
                // CreatePenIndirect: style, width (point), color.
                let pen = MetaPen {
                    style: u32::from(pu16(0)) & 0xF,
                    width: p16(1).abs().max(1.0),
                    color: meta_colorref(le_u32(params, 6).unwrap_or(0)),
                };
                push_meta_object(&mut objects, MetaObject::Pen(pen));
            }
            0x02FC => {
                // CreateBrushIndirect: style, color, hatch.
                let brush = MetaBrush {
                    style: u32::from(pu16(0)),
                    color: meta_colorref(le_u32(params, 2).unwrap_or(0)),
                };
                push_meta_object(&mut objects, MetaObject::Brush(brush));
            }
            0x02FB => {
                // CreateFontIndirect: LOGFONT (height first).
                let height = p16(0).abs();
                let weight = le_i16(params, 8).unwrap_or(400);
                let italic = params.get(10).copied().unwrap_or(0) != 0;
                let face = params
                    .get(18..50)
                    .map(|raw| {
                        String::from_utf8_lossy(raw)
                            .trim_end_matches('\0')
                            .trim()
                            .to_string()
                    })
                    .unwrap_or_default();
                push_meta_object(
                    &mut objects,
                    MetaObject::Font(MetaFont {
                        height: if height > 0.0 { height } else { 12.0 },
                        bold: weight >= 600,
                        italic,
                        family: face,
                    }),
                );
            }
            0x012D => {
                // SelectObject.
                if let Some(object) = objects.get(pu16(0) as usize).cloned().flatten() {
                    apply_meta_object(&mut state, object);
                }
            }
            0x01F0 => {
                if let Some(slot) = objects.get_mut(pu16(0) as usize) {
                    *slot = None;
                }
            }
            0x0209 => state.text_color = meta_colorref(pu32(0)),
            0x0201 => state.bk_color = meta_colorref(pu32(0)),
            0x0102 => state.bk_transparent = pu16(0) == 1,
            0x0214 => state.pos = (p16(1), p16(0)), // MoveTo (y, x)
            0x0213 => {
                // LineTo (y, x).
                let to = (p16(1), p16(0));
                let pts = meta_points_attr(&mut svg, &state, &[state.pos, to]);
                let attrs = meta_paint_attrs(&state, false, true);
                svg.push(format!("<polyline points=\"{pts}\"{attrs}/>"));
                state.pos = to;
            }
            0x041B | 0x0418 => {
                // Rectangle / Ellipse (bottom, right, top, left).
                let (bottom, right, top, left) = (p16(0), p16(1), p16(2), p16(3));
                let attrs = meta_paint_attrs(&state, true, true);
                let (x, y) = meta_apply(&state, left.min(right), top.min(bottom));
                svg.touch(x, y);
                svg.touch(x + (right - left).abs(), y + (bottom - top).abs());
                if function == 0x041B {
                    svg.push(format!(
                        "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\"{attrs}/>",
                        (right - left).abs(),
                        (bottom - top).abs()
                    ));
                } else {
                    svg.push(format!(
                        "<ellipse cx=\"{:.2}\" cy=\"{:.2}\" rx=\"{:.2}\" ry=\"{:.2}\"{attrs}/>",
                        x + (right - left).abs() / 2.0,
                        y + (bottom - top).abs() / 2.0,
                        (right - left).abs() / 2.0,
                        (bottom - top).abs() / 2.0
                    ));
                }
            }
            0x061C => {
                // RoundRect (ellipse h, w, bottom, right, top, left).
                let (bottom, right, top, left) = (p16(2), p16(3), p16(4), p16(5));
                let attrs = meta_paint_attrs(&state, true, true);
                let (x, y) = meta_apply(&state, left.min(right), top.min(bottom));
                svg.touch(x, y);
                svg.touch(x + (right - left).abs(), y + (bottom - top).abs());
                svg.push(format!(
                    "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"{:.2}\" ry=\"{:.2}\"{attrs}/>",
                    (right - left).abs(),
                    (bottom - top).abs(),
                    p16(1).abs() / 2.0,
                    p16(0).abs() / 2.0
                ));
            }
            0x0324 | 0x0325 => {
                // Polygon / Polyline: count, then (x, y) pairs.
                let count = pu16(0) as usize;
                if (2..=100_000).contains(&count) && svg.points + count <= 500_000 {
                    svg.points += count;
                    let pts: Vec<(f64, f64)> = (0..count)
                        .map(|i| (p16(1 + i * 2), p16(2 + i * 2)))
                        .collect();
                    let points = meta_points_attr(&mut svg, &state, &pts);
                    let attrs = meta_paint_attrs(&state, function == 0x0324, true);
                    let tag = if function == 0x0324 {
                        "polygon"
                    } else {
                        "polyline"
                    };
                    svg.push(format!("<{tag} points=\"{points}\"{attrs}/>"));
                }
            }
            0x0538 => {
                // PolyPolygon: count, counts[], points...
                let polys = pu16(0) as usize;
                if (1..=10_000).contains(&polys) {
                    let counts: Vec<usize> = (0..polys).map(|i| pu16(1 + i) as usize).collect();
                    let mut at = 1 + polys;
                    let attrs = meta_paint_attrs(&state, true, true);
                    let mut d = String::new();
                    for count in counts {
                        if count < 2 || svg.points + count > 500_000 {
                            break;
                        }
                        svg.points += count;
                        for i in 0..count {
                            let (x, y) = meta_apply(&state, p16(at + i * 2), p16(at + i * 2 + 1));
                            svg.touch(x, y);
                            d.push_str(&format!("{}{x:.2} {y:.2}", if i == 0 { "M" } else { "L" }));
                        }
                        d.push('Z');
                        at += count * 2;
                    }
                    if !d.is_empty() {
                        svg.push(format!("<path d=\"{d}\"{attrs}/>"));
                    }
                }
            }
            0x0521 => {
                // TextOut: count, string, y, x.
                let count = pu16(0) as usize;
                if count > 0 && params.len() >= 2 + count + 4 {
                    let raw = &params[2..2 + count];
                    let text = meta_decode_text(raw);
                    let y_at = 2 + count + (count % 2);
                    let y = le_i16(params, y_at).map(f64::from).unwrap_or(0.0);
                    let x = le_i16(params, y_at + 2).map(f64::from).unwrap_or(0.0);
                    meta_text_element(&mut svg, &state, x, y + state.font.height.abs(), &text);
                }
            }
            0x0A32 => {
                // ExtTextOut: y, x, count, options, [rect], string.
                let (y, x) = (p16(0), p16(1));
                let count = pu16(2) as usize;
                let options = pu16(3);
                let mut at = 8usize;
                if options & 0x0006 != 0 {
                    at += 8; // rectangle
                }
                if count > 0 && params.len() >= at + count {
                    let text = meta_decode_text(&params[at..at + count]);
                    meta_text_element(&mut svg, &state, x, y + state.font.height.abs(), &text);
                }
            }
            0x0F43 => {
                // StretchDIBits: rop, usage, src h/w/y/x,
                // dst h/w/y/x, DIB.
                if params.len() > 22 {
                    let dst_h = p16(6);
                    let dst_w = p16(7);
                    let dst_y = p16(8);
                    let dst_x = p16(9);
                    meta_dib_image(&mut svg, &state, dst_x, dst_y, dst_w, dst_h, &params[22..]);
                }
            }
            0x0B41 => {
                // DIBStretchBlt: rop, src h/w/y/x, dst h/w/y/x, DIB.
                if params.len() > 20 {
                    meta_dib_image(
                        &mut svg,
                        &state,
                        p16(9),
                        p16(8),
                        p16(7),
                        p16(6),
                        &params[20..],
                    );
                }
            }
            0x061D => {
                // PatBlt: rop, h, w, y, x.
                let attrs = meta_paint_attrs(&state, true, false);
                let (x, y) = meta_apply(&state, p16(4), p16(3));
                svg.touch(x, y);
                svg.touch(x + p16(2).abs(), y + p16(1).abs());
                svg.push(format!(
                    "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\"{attrs}/>",
                    p16(2).abs(),
                    p16(1).abs()
                ));
            }
            _ => {}
        }
    }
    if view.is_none() {
        if let Some((w, h)) = window_ext {
            if w != 0.0 && h != 0.0 {
                view = Some((window_org.0, window_org.1, w.abs(), h.abs()));
            }
        }
    }
    svg.finish(view)
}

#[derive(Clone)]
enum MetaObject {
    Pen(MetaPen),
    Brush(MetaBrush),
    Font(MetaFont),
}

fn push_meta_object(objects: &mut Vec<Option<MetaObject>>, object: MetaObject) {
    if let Some(slot) = objects.iter_mut().find(|slot| slot.is_none()) {
        *slot = Some(object);
    } else if objects.len() < 10_000 {
        objects.push(Some(object));
    }
}

fn apply_meta_object(state: &mut MetaState, object: MetaObject) {
    match object {
        MetaObject::Pen(pen) => state.pen = pen,
        MetaObject::Brush(brush) => state.brush = brush,
        MetaObject::Font(font) => state.font = font,
    }
}

fn meta_decode_text(raw: &[u8]) -> String {
    if std::str::from_utf8(raw).is_ok() {
        String::from_utf8_lossy(raw).into_owned()
    } else if raw.iter().any(|b| (0x81..=0x9F).contains(b)) {
        encoding_rs::SHIFT_JIS.decode(raw).0.into_owned()
    } else {
        encoding_rs::WINDOWS_1252.decode(raw).0.into_owned()
    }
}

fn emf_to_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut svg = MetaSvg::new();
    let mut state = MetaState::default();
    let mut saved: Vec<MetaState> = Vec::new();
    let mut objects: Vec<Option<MetaObject>> = Vec::new();
    let mut window_org = (0.0f64, 0.0f64);
    let mut window_ext: Option<(f64, f64)> = None;
    let mut path: Option<String> = None;
    let mut pos = 0usize;
    let mut records = 0usize;
    while pos + 8 <= bytes.len() && records < 100_000 {
        records += 1;
        let kind = le_u32(bytes, pos)?;
        let size = le_u32(bytes, pos + 4)? as usize;
        if size < 8 || pos + size > bytes.len() {
            break;
        }
        let rec = &bytes[pos..pos + size];
        pos += size;
        if kind == 14 {
            break; // EMR_EOF
        }
        let i32_at = |at: usize| le_i32(rec, at).map(f64::from).unwrap_or(0.0);
        let u32_at = |at: usize| le_u32(rec, at).unwrap_or(0);
        let point = |at: usize| (i32_at(at), i32_at(at + 4));
        let points16 = |count: usize, at: usize| -> Vec<(f64, f64)> {
            (0..count)
                .map(|i| {
                    (
                        f64::from(le_i16(rec, at + i * 4).unwrap_or(0)),
                        f64::from(le_i16(rec, at + i * 4 + 2).unwrap_or(0)),
                    )
                })
                .collect()
        };
        let points32 = |count: usize, at: usize| -> Vec<(f64, f64)> {
            (0..count).map(|i| point(at + i * 8)).collect()
        };
        match kind {
            9 => window_ext = Some((i32_at(8), i32_at(12))), // SetWindowExtEx
            10 => window_org = point(8),                     // SetWindowOrgEx
            33 => {
                if saved.len() < 64 {
                    saved.push(state.clone());
                }
            }
            34 => {
                let depth = le_i32(rec, 8).unwrap_or(-1);
                let keep = if depth < 0 {
                    saved.len().saturating_sub((-depth) as usize)
                } else {
                    (depth as usize).saturating_sub(1)
                };
                if let Some(restored) = saved.get(keep).cloned() {
                    state = restored;
                    saved.truncate(keep);
                }
            }
            35 => {
                // SetWorldTransform: m11 m12 m21 m22 dx dy.
                state.transform = [
                    le_f32(rec, 8).unwrap_or(1.0),
                    le_f32(rec, 12).unwrap_or(0.0),
                    le_f32(rec, 16).unwrap_or(0.0),
                    le_f32(rec, 20).unwrap_or(1.0),
                    le_f32(rec, 24).unwrap_or(0.0),
                    le_f32(rec, 28).unwrap_or(0.0),
                ];
            }
            36 => {
                // ModifyWorldTransform.
                let m = [
                    le_f32(rec, 8).unwrap_or(1.0),
                    le_f32(rec, 12).unwrap_or(0.0),
                    le_f32(rec, 16).unwrap_or(0.0),
                    le_f32(rec, 20).unwrap_or(1.0),
                    le_f32(rec, 24).unwrap_or(0.0),
                    le_f32(rec, 28).unwrap_or(0.0),
                ];
                let mode = u32_at(32);
                state.transform = match mode {
                    1 => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],        // identity
                    3 => compose_transform(m, state.transform), // right-multiply
                    _ => compose_transform(state.transform, m), // left-multiply
                };
            }
            38 => {
                // CreatePen: ihPen, style, width, color.
                let index = u32_at(8) as usize;
                set_meta_object(
                    &mut objects,
                    index,
                    MetaObject::Pen(MetaPen {
                        style: u32_at(12) & 0xF,
                        width: i32_at(16).abs().max(1.0),
                        color: meta_colorref(u32_at(24)),
                    }),
                );
            }
            95 => {
                // ExtCreatePen: ihPen, offBmi, cbBmi, offBits,
                // cbBits, style, width, brushStyle, color, hatch.
                let index = u32_at(8) as usize;
                set_meta_object(
                    &mut objects,
                    index,
                    MetaObject::Pen(MetaPen {
                        style: u32_at(28) & 0xF,
                        width: i32_at(32).abs().max(1.0),
                        color: meta_colorref(u32_at(40)),
                    }),
                );
            }
            39 => {
                // CreateBrushIndirect: ihBrush, style, color, hatch.
                let index = u32_at(8) as usize;
                set_meta_object(
                    &mut objects,
                    index,
                    MetaObject::Brush(MetaBrush {
                        style: u32_at(12),
                        color: meta_colorref(u32_at(16)),
                    }),
                );
            }
            82 => {
                // ExtCreateFontIndirectW: ihFont, LOGFONTW.
                let index = u32_at(8) as usize;
                let height = i32_at(12).abs();
                let weight = le_i32(rec, 28).unwrap_or(400);
                let italic = rec.get(32).copied().unwrap_or(0) != 0;
                let mut family = String::new();
                for i in 0..32 {
                    let unit = le_u16(rec, 40 + i * 2).unwrap_or(0);
                    if unit == 0 {
                        break;
                    }
                    family.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
                }
                set_meta_object(
                    &mut objects,
                    index,
                    MetaObject::Font(MetaFont {
                        height: if height > 0.0 { height } else { 12.0 },
                        bold: weight >= 600,
                        italic,
                        family,
                    }),
                );
            }
            37 => {
                // SelectObject (stock objects have the high bit).
                let index = u32_at(8);
                if index & 0x8000_0000 != 0 {
                    match index & 0xFFFF {
                        0 => {
                            state.brush = MetaBrush {
                                style: 0,
                                color: [255, 255, 255],
                            }
                        }
                        1 => {
                            state.brush = MetaBrush {
                                style: 0,
                                color: [192, 192, 192],
                            }
                        }
                        2 => {
                            state.brush = MetaBrush {
                                style: 0,
                                color: [128, 128, 128],
                            }
                        }
                        3 => {
                            state.brush = MetaBrush {
                                style: 0,
                                color: [64, 64, 64],
                            }
                        }
                        4 => {
                            state.brush = MetaBrush {
                                style: 0,
                                color: [0, 0, 0],
                            }
                        }
                        5 => {
                            state.brush = MetaBrush {
                                style: 1,
                                color: [255, 255, 255],
                            }
                        }
                        6 => {
                            state.pen = MetaPen {
                                style: 0,
                                width: 1.0,
                                color: [255, 255, 255],
                            }
                        }
                        7 => {
                            state.pen = MetaPen {
                                style: 0,
                                width: 1.0,
                                color: [0, 0, 0],
                            }
                        }
                        8 => {
                            state.pen = MetaPen {
                                style: 5,
                                width: 1.0,
                                color: [0, 0, 0],
                            }
                        }
                        _ => {}
                    }
                } else if let Some(object) = objects.get(index as usize).cloned().flatten() {
                    apply_meta_object(&mut state, object);
                }
            }
            40 => {
                if let Some(slot) = objects.get_mut(u32_at(8) as usize) {
                    *slot = None;
                }
            }
            24 => state.text_color = meta_colorref(u32_at(8)),
            25 => state.bk_color = meta_colorref(u32_at(8)),
            18 => state.bk_transparent = u32_at(8) == 1,
            27 => state.pos = point(8), // MoveToEx
            54 => {
                // LineTo.
                let to = point(8);
                if let Some(d) = &mut path {
                    let (x, y) = meta_apply(&state, to.0, to.1);
                    svg.touch(x, y);
                    d.push_str(&format!("L{x:.2} {y:.2}"));
                } else {
                    let pts = meta_points_attr(&mut svg, &state, &[state.pos, to]);
                    let attrs = meta_paint_attrs(&state, false, true);
                    svg.push(format!("<polyline points=\"{pts}\"{attrs}/>"));
                }
                state.pos = to;
            }
            42 | 43 => {
                // Ellipse / Rectangle: bounds rect.
                let (left, top, right, bottom) = (i32_at(8), i32_at(12), i32_at(16), i32_at(20));
                let attrs = meta_paint_attrs(&state, true, true);
                let (x, y) = meta_apply(&state, left.min(right), top.min(bottom));
                let w = (right - left).abs();
                let h = (bottom - top).abs();
                svg.touch(x, y);
                svg.touch(x + w, y + h);
                if kind == 43 {
                    svg.push(format!(
                        "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\"{attrs}/>"
                    ));
                } else {
                    svg.push(format!(
                        "<ellipse cx=\"{:.2}\" cy=\"{:.2}\" rx=\"{:.2}\" ry=\"{:.2}\"{attrs}/>",
                        x + w / 2.0,
                        y + h / 2.0,
                        w / 2.0,
                        h / 2.0
                    ));
                }
            }
            44 => {
                // RoundRect: bounds, corner size.
                let (left, top, right, bottom) = (i32_at(8), i32_at(12), i32_at(16), i32_at(20));
                let attrs = meta_paint_attrs(&state, true, true);
                let (x, y) = meta_apply(&state, left.min(right), top.min(bottom));
                let w = (right - left).abs();
                let h = (bottom - top).abs();
                svg.touch(x, y);
                svg.touch(x + w, y + h);
                svg.push(format!(
                    "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\" rx=\"{:.2}\" ry=\"{:.2}\"{attrs}/>",
                    i32_at(24).abs() / 2.0,
                    i32_at(28).abs() / 2.0
                ));
            }
            2 | 3 | 4 | 5 | 6 | 85 | 86 | 87 | 88 | 89 => {
                // PolyBezier/Polygon/Polyline (+To, 16-bit):
                // bounds, count, points.
                let count = u32_at(24) as usize;
                if (2..=100_000).contains(&count) && svg.points + count <= 500_000 {
                    svg.points += count;
                    let pts = if kind >= 85 {
                        points16(count, 28)
                    } else {
                        points32(count, 28)
                    };
                    let bezier = matches!(kind, 2 | 5 | 85 | 88);
                    let to_current = matches!(kind, 5 | 6 | 88 | 89);
                    let polygon = matches!(kind, 3 | 86);
                    let mut all: Vec<(f64, f64)> = Vec::new();
                    if to_current {
                        all.push(state.pos);
                    }
                    all.extend(pts.iter().copied());
                    if let Some(last) = pts.last() {
                        state.pos = *last;
                    }
                    if bezier && all.len() >= 4 {
                        let mut d = String::new();
                        let (sx, sy) = meta_apply(&state, all[0].0, all[0].1);
                        svg.touch(sx, sy);
                        d.push_str(&format!("M{sx:.2} {sy:.2}"));
                        for seg in all[1..].chunks(3) {
                            if seg.len() == 3 {
                                let mut coords = Vec::new();
                                for (px, py) in seg {
                                    let (x, y) = meta_apply(&state, *px, *py);
                                    svg.touch(x, y);
                                    coords.push(format!("{x:.2} {y:.2}"));
                                }
                                d.push_str(&format!("C{}", coords.join(" ")));
                            }
                        }
                        if let Some(open) = &mut path {
                            open.push_str(&d);
                        } else {
                            let attrs = meta_paint_attrs(&state, false, true);
                            svg.push(format!("<path d=\"{d}\"{attrs}/>"));
                        }
                    } else if let Some(open) = &mut path {
                        for (i, (px, py)) in all.iter().enumerate() {
                            let (x, y) = meta_apply(&state, *px, *py);
                            svg.touch(x, y);
                            open.push_str(&format!(
                                "{}{x:.2} {y:.2}",
                                if i == 0 && !to_current { "M" } else { "L" }
                            ));
                        }
                        if polygon {
                            open.push('Z');
                        }
                    } else {
                        let points = meta_points_attr(&mut svg, &state, &all);
                        let attrs = meta_paint_attrs(&state, polygon, true);
                        let tag = if polygon { "polygon" } else { "polyline" };
                        svg.push(format!("<{tag} points=\"{points}\"{attrs}/>"));
                    }
                }
            }
            7 | 8 | 90 | 91 => {
                // PolyPolyline/PolyPolygon (+16): bounds,
                // nPolys, total points, counts[], points.
                let polys = u32_at(24) as usize;
                let total = u32_at(28) as usize;
                if (1..=10_000).contains(&polys)
                    && total <= 100_000
                    && svg.points + total <= 500_000
                {
                    svg.points += total;
                    let counts: Vec<usize> =
                        (0..polys).map(|i| u32_at(32 + i * 4) as usize).collect();
                    let at = 32 + polys * 4;
                    let pts = if kind >= 90 {
                        points16(total, at)
                    } else {
                        points32(total, at)
                    };
                    let attrs = meta_paint_attrs(&state, matches!(kind, 8 | 91), true);
                    let mut d = String::new();
                    let mut offset = 0usize;
                    for count in counts {
                        for i in 0..count {
                            if let Some((px, py)) = pts.get(offset + i) {
                                let (x, y) = meta_apply(&state, *px, *py);
                                svg.touch(x, y);
                                d.push_str(&format!(
                                    "{}{x:.2} {y:.2}",
                                    if i == 0 { "M" } else { "L" }
                                ));
                            }
                        }
                        if matches!(kind, 8 | 91) {
                            d.push('Z');
                        }
                        offset += count;
                    }
                    if let Some(open) = &mut path {
                        open.push_str(&d);
                    } else if !d.is_empty() {
                        svg.push(format!("<path d=\"{d}\"{attrs}/>"));
                    }
                }
            }
            59 => path = Some(String::new()), // BeginPath
            61 => {
                if let Some(d) = &mut path {
                    d.push('Z');
                }
            }
            62..=64 => {
                // FillPath / StrokeAndFillPath / StrokePath.
                if let Some(d) = path.take() {
                    if !d.is_empty() {
                        let attrs = meta_paint_attrs(&state, kind != 64, kind != 62);
                        svg.push(format!("<path d=\"{d}\"{attrs}/>"));
                    }
                }
            }
            60 | 68 => {
                // EndPath keeps the path for a following
                // Fill/Stroke; AbortPath discards it.
                if kind == 68 {
                    path = None;
                }
            }
            83 | 84 => {
                // ExtTextOut A/W: bounds, mode, scale, EMRTEXT
                // (ref point, nChars, offString, options, rect,
                // offDx).
                let n_chars = u32_at(44) as usize;
                let off_string = u32_at(48) as usize;
                let (x, y) = point(36);
                if n_chars > 0 && n_chars <= 100_000 {
                    let text = if kind == 84 {
                        let mut text = String::new();
                        for i in 0..n_chars {
                            let unit = le_u16(rec, off_string + i * 2).unwrap_or(0);
                            text.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
                        }
                        text
                    } else {
                        rec.get(off_string..off_string + n_chars)
                            .map(meta_decode_text)
                            .unwrap_or_default()
                    };
                    meta_text_element(&mut svg, &state, x, y + state.font.height.abs(), &text);
                }
            }
            81 => {
                // StretchDIBits: bounds, dst x/y/w/h, rop,
                // src x/y/w/h, offBmi, cbBmi, offBits, cbBits,
                // usage, operation.
                let (x, y, w, h) = (i32_at(24), i32_at(28), i32_at(32), i32_at(36));
                let off_bmi = u32_at(64) as usize;
                let cb_bmi = u32_at(68) as usize;
                let off_bits = u32_at(72) as usize;
                let cb_bits = u32_at(76) as usize;
                if let (Some(bmi), Some(bits)) = (
                    rec.get(off_bmi..off_bmi + cb_bmi),
                    rec.get(off_bits..off_bits + cb_bits),
                ) {
                    let mut dib = bmi.to_vec();
                    dib.extend_from_slice(bits);
                    meta_dib_image(&mut svg, &state, x, y, w, h, &dib);
                }
            }
            80 => {
                // SetDIBitsToDevice: bounds, dst x/y, src x/y,
                // src w/h, offBmi, cbBmi, offBits, cbBits, ...
                let (x, y, w, h) = (i32_at(24), i32_at(28), i32_at(40), i32_at(44));
                let off_bmi = u32_at(48) as usize;
                let cb_bmi = u32_at(52) as usize;
                let off_bits = u32_at(56) as usize;
                let cb_bits = u32_at(60) as usize;
                if let (Some(bmi), Some(bits)) = (
                    rec.get(off_bmi..off_bmi + cb_bmi),
                    rec.get(off_bits..off_bits + cb_bits),
                ) {
                    let mut dib = bmi.to_vec();
                    dib.extend_from_slice(bits);
                    meta_dib_image(&mut svg, &state, x, y, w, h, &dib);
                }
            }
            _ => {}
        }
    }
    let view = window_ext.and_then(|(w, h)| {
        if w != 0.0 && h != 0.0 {
            Some((window_org.0, window_org.1, w.abs(), h.abs()))
        } else {
            None
        }
    });
    svg.finish(view)
}

fn set_meta_object(objects: &mut Vec<Option<MetaObject>>, index: usize, object: MetaObject) {
    if index >= 10_000 {
        return;
    }
    if objects.len() <= index {
        objects.resize_with(index + 1, || None);
    }
    objects[index] = Some(object);
}

fn compose_transform(outer: [f64; 6], inner: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, e, f] = outer;
    let [g, h, i, j, k, l] = inner;
    [
        a * g + c * h,
        b * g + d * h,
        a * i + c * j,
        b * i + d * j,
        a * k + c * l + e,
        b * k + d * l + f,
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn rtf_emf_and_wmf_pictures_become_svg() {
        // Self-generated WMF: placeable header, window ext,
        // solid brush + rectangle + text.
        fn wmf_record(function: u16, params: &[u8]) -> Vec<u8> {
            let words = (6 + params.len()) / 2;
            let mut out = Vec::new();
            out.extend_from_slice(&(words as u32).to_le_bytes());
            out.extend_from_slice(&function.to_le_bytes());
            out.extend_from_slice(params);
            out
        }
        let i16s =
            |values: &[i16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let mut wmf = Vec::new();
        // Placeable header: key, handle, bbox, inch, reserved, checksum.
        wmf.extend_from_slice(&[0xD7, 0xCD, 0xC6, 0x9A]);
        wmf.extend_from_slice(&i16s(&[0, 0, 0, 200, 100, 1440, 0]));
        wmf.extend_from_slice(&[0, 0, 0, 0]);
        // Standard header (9 words).
        wmf.extend_from_slice(&i16s(&[1, 9, 0x300, 0, 0, 0, 0, 0, 0]));
        // SetWindowExt (y=100, x=200), SetWindowOrg (0,0).
        wmf.extend(wmf_record(0x020C, &i16s(&[100, 200])));
        wmf.extend(wmf_record(0x020B, &i16s(&[0, 0])));
        // CreateBrushIndirect: solid red; select it.
        let mut brush = i16s(&[0]);
        brush.extend_from_slice(&[0xFF, 0x00, 0x00, 0x00]); // COLORREF red
        brush.extend_from_slice(&i16s(&[0]));
        wmf.extend(wmf_record(0x02FC, &brush));
        wmf.extend(wmf_record(0x012D, &i16s(&[0])));
        // Rectangle (bottom=80, right=150, top=10, left=20).
        wmf.extend(wmf_record(0x041B, &i16s(&[80, 150, 10, 20])));
        // TextOut "Hi" at y=90, x=20.
        let mut text = i16s(&[2]);
        text.extend_from_slice(b"Hi");
        text.extend_from_slice(&i16s(&[90, 20]));
        wmf.extend(wmf_record(0x0521, &text));
        wmf.extend(wmf_record(0x0000, &[]));
        let svg = metafile_to_svg(&wmf).expect("wmf converts");
        let svg = String::from_utf8(svg).unwrap();
        assert!(svg.contains("<rect"), "{svg}");
        assert!(svg.contains("fill=\"#ff0000\""), "{svg}");
        assert!(svg.contains(">Hi</text>"), "{svg}");

        // Self-generated EMF: header, window ext/org, brush,
        // ellipse, ExtTextOutW.
        fn emf_record(kind: u32, payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&((8 + payload.len()) as u32).to_le_bytes());
            out.extend_from_slice(payload);
            out
        }
        let i32s =
            |values: &[i32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let mut emf = Vec::new();
        let mut header = i32s(&[0, 0, 199, 99, 0, 0, 5000, 2500]);
        header.extend_from_slice(b" EMF");
        header.resize(80, 0);
        emf.extend(emf_record(1, &header));
        emf.extend(emf_record(9, &i32s(&[200, 100]))); // window ext
        emf.extend(emf_record(10, &i32s(&[0, 0]))); // window org
                                                    // CreateBrushIndirect: index 0, solid blue.
        let mut brush = i32s(&[0, 0]);
        brush.extend_from_slice(&[0x00, 0x00, 0xFF, 0x00]);
        brush.extend_from_slice(&i32s(&[0]));
        emf.extend(emf_record(39, &brush));
        emf.extend(emf_record(37, &i32s(&[0]))); // select
        emf.extend(emf_record(42, &i32s(&[10, 10, 150, 80]))); // ellipse
                                                               // ExtTextOutW "海" at (20, 90).
        let mut text = i32s(&[0, 0, 200, 100, 1, 0, 0, 20, 90, 1, 76, 0, 0, 0, 0, 0, 0]);
        text.extend_from_slice(&[0x77, 0x6D]); // 海 UTF-16LE
        text.resize(72, 0);
        emf.extend(emf_record(84, &text));
        emf.extend(emf_record(14, &i32s(&[0, 0, 0]))); // EOF
        let svg = metafile_to_svg(&emf).expect("emf converts");
        let svg = String::from_utf8(svg).unwrap();
        assert!(svg.contains("<ellipse"), "{svg}");
        assert!(svg.contains("fill=\"#0000ff\""), "{svg}");
        assert!(svg.contains("海</text>"), "{svg}");

        // Through RTF: \emfblip becomes an SVG image, and the
        // \nonshppict WMF copy of the same goal size is dropped.
        let hex = |data: &[u8]| -> String { data.iter().map(|b| format!("{b:02x}")).collect() };
        let rtf = format!(
            "{{\\rtf1\\ansi 前文\\par{{\\*\\shppict{{\\pict\\emfblip\\picwgoal3000\\pichgoal1500 {}}}}}{{\\nonshppict{{\\pict\\wmetafile8\\picwgoal3000\\pichgoal1500 {}}}}}\\par後文\\par}}",
            hex(&emf),
            hex(&wmf)
        );
        let (_, _, body, images) = parse_rtf(rtf.as_bytes(), "hint", &mut Warnings::default());
        assert_eq!(images.len(), 1, "{body}");
        assert!(images.keys().next().unwrap().ends_with(".svg"));
    }

    use super::*;
    use std::io::Write;

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "hayate-documents-test-{}-{name}",
            std::process::id()
        ));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            for (name, bytes) in entries {
                writer
                    .start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(bytes).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn rtf_parses() {
        let rtf = r"{\rtf1\ansi\ansicpg932{\info{\title 自前の文書}{\author 自前 太郎}}{\fonttbl{\f0 Arial;}}\pard\fs24 朝が\u26469?た。\par \b 太字\b0 と\i 斜体\i0。\par}";
        let path = temp_file("sample.rtf", rtf.as_bytes());
        let book = open_rtf(&path).unwrap();
        assert_eq!(book.title, "自前の文書");
        assert_eq!(book.metadata.creators, vec!["自前 太郎"]);
        let plain = crate::book::chapter_plain_text(&book.chapters[0]);
        assert!(plain.contains("朝が来た"), "{plain}");
        assert!(book.chapters[0].xhtml.contains("<strong>太字</strong>"));
        assert!(book.chapters[0].xhtml.contains("<em>斜体</em>"));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn rtf_table_and_picture() {
        let png_hex = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478da63fccfc0500f000485018084a98c210000000049454e44ae426082";
        let rtf = format!(
            r"{{\rtf1\ansi 前文\par{{\*\shppict{{\pict\pngblip\picwgoal1500\pichgoal750 {png_hex}}}}}{{\nonshppict{{\pict\pngblip {png_hex}}}}}\par\trowd\trhdr\cellx3000\clmgf\cellx6000\clmrg\cellx9000\intbl 見出し1\cell 結合\cell\cell\row\trowd\cellx3000\cellx6000\cellx9000\intbl 甲\cell 乙\cell 丙\cell\row 後文\par}}"
        );
        let path = temp_file("table.rtf", rtf.as_bytes());
        let book = open_rtf(&path).unwrap();
        let xhtml = &book.chapters[0].xhtml;
        assert_eq!(book.images.len(), 1, "{xhtml}");
        assert!(xhtml.contains("rtf-image-1.png"), "{xhtml}");
        assert!(xhtml.contains("width:100px"), "{xhtml}");
        assert!(xhtml.contains("<table>"), "{xhtml}");
        assert!(xhtml.contains("<th"), "{xhtml}");
        assert!(xhtml.contains("colspan=\"2\""), "{xhtml}");
        assert!(xhtml.contains("見出し1"), "{xhtml}");
        assert!(xhtml.contains("丙"), "{xhtml}");
        let plain = crate::book::chapter_plain_text(&book.chapters[0]);
        assert!(plain.contains("後文"), "{plain}");
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn docx_parses() {
        let document = r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>第一章</w:t></w:r></w:p><w:p><w:r><w:t>朝が</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>来た</w:t></w:r><w:hyperlink r:id="rId5"><w:r><w:t>リンク</w:t></w:r></w:hyperlink></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>セル</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#;
        let rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.invalid/" TargetMode="External"/></Relationships>"#;
        let core = r#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>自前のDOCX</dc:title><dc:creator>自前 太郎</dc:creator></cp:coreProperties>"#;
        let bytes = make_zip(&[
            ("word/document.xml", document.as_bytes()),
            ("word/_rels/document.xml.rels", rels.as_bytes()),
            ("docProps/core.xml", core.as_bytes()),
        ]);
        let path = temp_file("sample.docx", &bytes);
        let book = open_docx(&path).unwrap();
        assert_eq!(book.title, "自前のDOCX");
        assert_eq!(book.metadata.creators, vec!["自前 太郎"]);
        assert!(book.chapters[0].xhtml.contains("<h1>第一章</h1>"));
        assert!(book.chapters[0].xhtml.contains("<strong>来た</strong>"));
        assert!(book.chapters[0]
            .xhtml
            .contains("<a href=\"https://example.invalid/\">リンク</a>"));
        assert!(book.chapters[0].xhtml.contains("<td>"));
        assert_eq!(book.toc.len(), 1);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn odt_parses() {
        let content = r#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:h text:outline-level="1">見出し</text:h><text:p>朝が来た。</text:p><text:list><text:list-item><text:p>項目</text:p></text:list-item></text:list></office:text></office:body></office:document-content>"#;
        let meta = r#"<?xml version="1.0"?><office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/"><office:meta><dc:title>自前のODT</dc:title><dc:creator>自前 太郎</dc:creator></office:meta></office:document-meta>"#;
        let bytes = make_zip(&[
            ("content.xml", content.as_bytes()),
            ("meta.xml", meta.as_bytes()),
        ]);
        let path = temp_file("sample.odt", &bytes);
        let book = open_odt(&path).unwrap();
        assert_eq!(book.title, "自前のODT");
        assert!(book.chapters[0].xhtml.contains("<h1>見出し</h1>"));
        assert!(book.chapters[0].xhtml.contains("<li>"));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn xps_parses() {
        let fdseq = r#"<?xml version="1.0"?><FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06"><DocumentReference Source="/Documents/1/FixedDocument.fdoc"/></FixedDocumentSequence>"#;
        let fdoc = r#"<?xml version="1.0"?><FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06"><PageContent Source="Pages/1.fpage"/><PageContent Source="Pages/2.fpage"/></FixedDocument>"#;
        let page1 = r#"<?xml version="1.0"?><FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="816" Height="1056"><Canvas><Glyphs UnicodeString="朝が来た。"/></Canvas></FixedPage>"#;
        let page2 = r#"<?xml version="1.0"?><FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="816" Height="1056"><Canvas><Glyphs UnicodeString="鳥が鳴く。"/></Canvas></FixedPage>"#;
        let bytes = make_zip(&[
            ("FixedDocumentSequence.fdseq", fdseq.as_bytes()),
            ("Documents/1/FixedDocument.fdoc", fdoc.as_bytes()),
            ("Documents/1/Pages/1.fpage", page1.as_bytes()),
            ("Documents/1/Pages/2.fpage", page2.as_bytes()),
        ]);
        let path = temp_file("sample.xps", &bytes);
        let book = open_xps(&path).unwrap();
        assert_eq!(book.chapters.len(), 2);
        assert!(crate::book::chapter_plain_text(&book.chapters[0]).contains("朝が来た"));
        assert!(crate::book::chapter_plain_text(&book.chapters[1]).contains("鳥が鳴く"));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn xps_vector_paths() {
        let page = r##"<?xml version="1.0"?><FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="400" Height="300"><Canvas RenderTransform="1,0,0,1,10,20"><Path Fill="#80FF0000" Stroke="#FF0000FF" StrokeThickness="2" Data="F1 M 0,0 L 100,0 L 100,50 Z"/><Path Data="M 0,60 L 50,60 L 50,90 Z"><Path.Fill><LinearGradientBrush><GradientStop Offset="0" Color="#FF00FF00"/><GradientStop Offset="1" Color="#FF000000"/></LinearGradientBrush></Path.Fill></Path><Glyphs UnicodeString="図形の頁"/></Canvas></FixedPage>"##;
        let bytes = make_zip(&[("Documents/1/Pages/1.fpage", page.as_bytes())]);
        let path = temp_file("vector.xps", &bytes);
        let book = open_xps(&path).unwrap();
        let svg = book.images.get("xps-page-1.svg").expect("vector svg image");
        let svg = String::from_utf8_lossy(svg);
        assert!(svg.contains("viewBox=\"0 0 400 300\""), "{svg}");
        assert!(svg.contains("fill=\"#ff0000\""), "{svg}");
        assert!(svg.contains("fill-opacity=\"0.502\""), "{svg}");
        assert!(svg.contains("stroke=\"#0000ff\""), "{svg}");
        assert!(svg.contains("url(#xps-grad-1)"), "{svg}");
        assert!(svg.contains("matrix(1 0 0 1 10 20)"), "{svg}");
        assert!(book.chapters[0].xhtml.contains("xps-page-1.svg"));
        assert!(crate::book::chapter_plain_text(&book.chapters[0]).contains("図形の頁"));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn broken_documents_error_not_panic() {
        for (name, bytes) in [
            ("broken.docx", b"not a zip".as_slice()),
            ("broken.odt", b"PK\x03\x04garbage".as_slice()),
            ("broken.xps", b"".as_slice()),
            ("broken.rtf", b"{{{\\".as_slice()),
        ] {
            let path = temp_file(name, bytes);
            let result = match name.rsplit('.').next() {
                Some("docx") => open_docx(&path),
                Some("odt") => open_odt(&path),
                Some("xps") => open_xps(&path),
                _ => open_rtf(&path),
            };
            if name.ends_with(".rtf") {
                assert!(result.is_ok());
            } else {
                assert!(result.is_err(), "{name}");
            }
            std::fs::remove_file(path).ok();
        }
    }
}
