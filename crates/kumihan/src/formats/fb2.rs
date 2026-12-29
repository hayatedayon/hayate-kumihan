//! FictionBook (FB2), and FB2 inside a zip (`.fbz`).

use super::common::*;
use super::*;
use crate::book::{BookParts, MAX_METADATA_VALUES};
use crate::xml_text::XmlText;

/// Open a FictionBook 2 (`.fb2`) file.
pub(crate) fn open_fb2(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_fb2_unguarded(path))
}

pub(crate) fn open_fb2_unguarded(path: &Path) -> Result<BookParts> {
    let bytes = read_capped(path)?;
    parse_fb2_book(&fb2_text(&bytes), &title_hint(path))
}

/// FB2 declares its encoding in the XML prolog; honour the common ones,
/// else fall back to the text decoder.
pub(crate) fn fb2_text(bytes: &[u8]) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]).to_ascii_lowercase();
    if head.contains("windows-1251") {
        encoding_rs::WINDOWS_1251.decode(bytes).0.into_owned()
    } else if head.contains("iso-8859-1") || head.contains("windows-1252") {
        encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
    } else {
        decode_text_bytes(bytes)
    }
}

/// `href` の属性。名前空間の接頭辞は問わない。
fn href_of(xml: &mut XmlText, e: &quick_xml::events::BytesStart<'_>) -> Option<String> {
    let key = e
        .attributes()
        .flatten()
        .find(|a| a.key.as_ref().ends_with("href"))?
        .key;
    xml.attr(e, key.as_ref())
}

/// `title-info` の要素の字を、書誌に足す。
fn fb2_field(
    field: &str,
    text: &str,
    title: &mut String,
    language: &mut Option<String>,
    author_parts: &mut Vec<String>,
) {
    if text.is_empty() {
        return;
    }
    match field {
        "book-title" => title.push_str(text),
        "lang" => *language = Some(text.to_string()),
        _ => author_parts.push(text.to_string()),
    }
}

/// FictionBook 2 subset: title-info metadata, body sections as
/// chapters, paragraphs/subtitles/empty lines, emphasis/strong/
/// links, inline images and the coverpage binary.
pub(crate) fn parse_fb2_book(xml: &str, title_hint: &str) -> Result<BookParts> {
    crate::book::guard(|| Ok(fb2_book(xml, title_hint)))
}

fn fb2_book(xml: &str, title_hint: &str) -> BookParts {
    let mut warnings = Warnings::default();
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut title = String::new();
    let mut authors: Vec<String> = Vec::new();
    let mut language = None;
    let mut binaries: HashMap<String, Vec<u8>> = HashMap::new();
    let mut cover_id: Option<String> = None;
    let mut chapters: Vec<ChapterPart> = Vec::new();
    let mut toc: Vec<TocEntry> = Vec::new();

    let mut stack: Vec<String> = Vec::new();
    let mut capture: Option<String> = None;
    let mut author_parts: Vec<String> = Vec::new();
    let mut section_depth = 0usize;
    let mut section_html = String::new();
    let mut section_title = String::new();
    let mut in_section_title = false;
    let mut binary_id: Option<String> = None;
    let mut binary_text = String::new();
    let mut paragraph: Option<String> = None;
    let mut xml_text = XmlText::default();
    // `capture` の要素の字と、そのほかの 1 回分の字。
    let mut field_text = String::new();
    let mut chunk = String::new();

    let capped = std::cell::Cell::new(false);
    let finish_section = |chapters: &mut Vec<ChapterPart>,
                          toc: &mut Vec<TocEntry>,
                          html: &mut String,
                          sec_title: &mut String| {
        if html.trim().is_empty() && sec_title.trim().is_empty() {
            return;
        }
        if chapters.len() >= MAX_CHAPTERS {
            capped.set(true);
            return;
        }
        let index = chapters.len();
        let heading = if sec_title.trim().is_empty() {
            String::new()
        } else {
            format!("<h2>{}</h2>", escape_html(sec_title.trim()))
        };
        let mut part = chapter(
            &format!("section{index}.xhtml"),
            wrap_xhtml(sec_title.trim(), &format!("{heading}{html}")),
            index,
        );
        // 1 つの文書を節で分けている。
        part.continued = index > 0;
        chapters.push(part);
        if !sec_title.trim().is_empty() {
            toc.push(TocEntry {
                label: sec_title.trim().to_string(),
                href: format!("section{index}.xhtml"),
                fragment: None,
                level: 0,
                chapter_index: Some(index),
                at: None,
                epub_type: None,
            });
        }
        html.clear();
        sec_title.clear();
    };

    loop {
        if crate::cancel::is_cancelled() {
            break;
        }
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_string();
                stack.push(name.clone());
                match name.as_str() {
                    "book-title" | "lang" | "first-name" | "middle-name" | "last-name"
                    | "nickname" => {
                        capture = Some(name.clone());
                        field_text.clear();
                    }
                    "author" if stack.iter().any(|s| s == "title-info") => author_parts.clear(),
                    "section" => {
                        if section_depth == 0 {
                            section_html.clear();
                            section_title.clear();
                        }
                        section_depth += 1;
                    }
                    "title" if section_depth > 0 => in_section_title = true,
                    "p" | "subtitle" if section_depth > 0 && !in_section_title => {
                        paragraph = Some(String::new())
                    }
                    "emphasis" => {
                        if let Some(p) = &mut paragraph {
                            p.push_str("<em>")
                        }
                    }
                    "strong" => {
                        if let Some(p) = &mut paragraph {
                            p.push_str("<strong>")
                        }
                    }
                    "a" => {
                        if let Some(p) = &mut paragraph {
                            let href = href_of(&mut xml_text, &e).unwrap_or_default();
                            p.push_str(&format!("<a href=\"{}\">", escape_html(&href)));
                        }
                    }
                    "binary" => {
                        binary_id = xml_text.attr(&e, "id");
                        binary_text.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.name().as_ref().to_string();
                let href = href_of(&mut xml_text, &e);
                match name.as_str() {
                    "image" => {
                        if stack.iter().any(|s| s == "coverpage") {
                            cover_id = href.map(|h| h.trim_start_matches('#').to_string());
                        } else if let (Some(p), Some(href)) = (&mut paragraph, href.clone()) {
                            p.push_str(&format!(
                                "<img src=\"{}\"/>",
                                escape_html(href.trim_start_matches('#'))
                            ));
                        } else if section_depth > 0 {
                            if let Some(href) = href {
                                section_html.push_str(&format!(
                                    "<p><img src=\"{}\"/></p>",
                                    escape_html(href.trim_start_matches('#'))
                                ));
                            }
                        }
                    }
                    "empty-line" if section_depth > 0 => {
                        section_html.push_str("<p></p>");
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name().as_ref().to_string();
                match name.as_str() {
                    "book-title" | "lang" | "first-name" | "middle-name" | "last-name"
                    | "nickname" => {
                        if let Some(field) = capture.take() {
                            fb2_field(
                                &field,
                                field_text.trim(),
                                &mut title,
                                &mut language,
                                &mut author_parts,
                            );
                        }
                    }
                    "author" if stack.iter().any(|s| s == "title-info") => {
                        // 上限より 1 件多く持つ。切ったことは、本を作る所が知らせる。
                        if !author_parts.is_empty() && authors.len() <= MAX_METADATA_VALUES {
                            authors.push(author_parts.join(" "));
                        }
                    }
                    "title" => in_section_title = false,
                    "p" | "subtitle" => {
                        if let Some(p) = paragraph.take() {
                            let tag = if name == "subtitle" { "h3" } else { "p" };
                            section_html.push_str(&format!("<{tag}>{p}</{tag}>"));
                        }
                    }
                    "emphasis" => {
                        if let Some(p) = &mut paragraph {
                            p.push_str("</em>")
                        }
                    }
                    "strong" => {
                        if let Some(p) = &mut paragraph {
                            p.push_str("</strong>")
                        }
                    }
                    "a" => {
                        if let Some(p) = &mut paragraph {
                            p.push_str("</a>")
                        }
                    }
                    "binary" => {
                        if let Some(id) = binary_id.take() {
                            // 長すぎる文字列は途中で切ってあるので、先に長さで見る。
                            if binary_text.len() >= MAX_IMAGE_BYTES * 2 {
                                warnings.push(
                                    BookWarningKind::LimitReached(crate::Limit::EntryBytes),
                                    Some(&id),
                                );
                            } else if let Some(bytes) =
                                base64_decode(&binary_text).filter(|bytes| !bytes.is_empty())
                            {
                                if bytes.len() <= MAX_IMAGE_BYTES {
                                    binaries.insert(id, bytes);
                                } else {
                                    warnings.push(
                                        BookWarningKind::LimitReached(crate::Limit::EntryBytes),
                                        Some(&id),
                                    );
                                }
                            } else {
                                warnings.push(BookWarningKind::ResourceUnreadable, Some(&id));
                            }
                        }
                        binary_text.clear();
                    }
                    "section" => {
                        section_depth = section_depth.saturating_sub(1);
                        if section_depth == 0 {
                            finish_section(
                                &mut chapters,
                                &mut toc,
                                &mut section_html,
                                &mut section_title,
                            );
                        }
                    }
                    _ => {}
                }
                stack.pop();
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(event) => {
                chunk.clear();
                if !xml_text.push(&mut chunk, &event) {
                    continue;
                }
                if binary_id.is_some() {
                    if binary_text.len() < MAX_IMAGE_BYTES * 2 {
                        binary_text.push_str(chunk.trim());
                    }
                } else if capture.is_some() {
                    field_text.push_str(&chunk);
                } else if in_section_title {
                    section_title.push_str(&chunk);
                } else if let Some(p) = &mut paragraph {
                    p.push_str(&escape_html(&chunk));
                }
            }
        }
    }
    // 閉じないまま終わる文書でも、読めた値は残す。
    if let Some(field) = capture.take() {
        let text = field_text.trim();
        fb2_field(&field, text, &mut title, &mut language, &mut author_parts);
    }
    if chapters.is_empty() {
        chapters.push(chapter("section0.xhtml", wrap_xhtml(title_hint, ""), 0));
    }
    let title = if title.is_empty() {
        title_hint.to_string()
    } else {
        title
    };
    let cover = cover_id.as_ref().and_then(|id| {
        binaries
            .get(id)
            .map(|_| crate::book::Cover::new(id.clone(), "image/jpeg"))
    });
    if capped.get() {
        warnings.push(BookWarningKind::LimitReached(crate::Limit::Chapters), None);
    }
    let mut book = BookParts {
        warnings: warnings.0,
        title: title.clone(),
        chapters,
        toc,
        images: crate::book::shared_images(binaries),
        cover,
        metadata: Metadata {
            titles: vec![title],
            creators: authors,
            language,
            ..Metadata::default()
        },
        ..BookParts::default()
    };
    crate::html::warn_pictures_not_in_book(&mut book);
    book
}

/// Open an `.fbz`: a zip holding one FictionBook (`.fb2`)
/// document, the packaging Calibre and FBReader produce.
pub(crate) fn open_fbz(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_fbz_unguarded(path))
}

pub(crate) fn open_fbz_unguarded(path: &Path) -> Result<BookParts> {
    open_fbz_reader(std::fs::File::open(path)?, path)
}

/// [`open_fbz`] for any archive that can be read and sought. `path` only
/// names the book when the document has no title.
pub(crate) fn open_fbz_reader<R: Read + std::io::Seek>(
    source: R,
    path: &Path,
) -> Result<BookParts> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut fb2_name: Option<String> = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(Error::zip)?;
        let name = entry.name().map_err(Error::zip)?.replace('\\', "/");
        if name.to_ascii_lowercase().ends_with(".fb2") {
            fb2_name = Some(name);
            break;
        }
    }
    let name = fb2_name.ok_or(Error::missing("fb2 document in fbz"))?;
    let entry = zip.by_name(&name).map_err(Error::zip)?;
    if entry.size() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("fb2 document size"));
    }
    let mut buf = Vec::new();
    crate::cancel::Stoppable(entry)
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("fb2 document size"));
    }
    let xml = decode_text_bytes(&buf);
    parse_fb2_book(&xml, &title_hint(path))
}
