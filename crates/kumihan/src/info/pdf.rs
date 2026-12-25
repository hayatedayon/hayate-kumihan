//! The facts of a PDF, from its cross reference table, its information
//! dictionary and the count of its page tree. No page is parsed.

use std::path::Path;

use lopdf::Document;

use super::{BookInfo, Protection};
use crate::book::{Metadata, PageProgressionDirection, PublicationRendition, Result};
use crate::formats::Format;
use crate::pdf::{Lock, MAX_PAGES, MAX_PDF_BYTES};
use crate::WritingMode;

/// The facts of the file at `path`. `None` when they cannot be told from the
/// parts looked at: the full opening then says what is wrong with it.
pub(super) fn read_file(path: &Path, password: Option<&str>) -> Result<Option<BookInfo>> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_PDF_BYTES {
        return Ok(None);
    }
    let bytes = crate::cancel::read_file(path)?;
    Ok(read(&bytes, path, password))
}

/// The facts of the PDF `bytes`, named after `path` when it has no title.
pub(super) fn read(bytes: &[u8], path: &Path, password: Option<&str>) -> Option<BookInfo> {
    if !bytes.starts_with(b"%PDF-") {
        return None;
    }
    // The second tries the empty password first, so one reading is enough.
    let found = match password {
        None => Document::load_metadata_mem(bytes),
        Some(password) => Document::load_metadata_mem_with_password(bytes, password),
    };
    let stem = || {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    // A file that stays locked is told apart here, without opening it.
    let locked = match &found {
        Ok(found) => found.encrypted && found.page_count == 0,
        Err(_) => true,
    };
    if locked {
        // `None` leaves it to the full opening to say what is wrong.
        let protection = match crate::pdf::lock(bytes, password)? {
            Lock::Password => Protection::PasswordRequired,
            Lock::Other => Protection::Drm,
        };
        return Some(BookInfo::closed(Format::Pdf, stem(), protection));
    }
    let found = found.ok().filter(|found| found.page_count > 0)?;
    let pages = found.page_count as usize;
    if pages > MAX_PAGES {
        return None;
    }
    let text = |value: Option<String>| {
        value
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let title = text(found.title).unwrap_or_else(stem);
    let metadata = Metadata {
        titles: vec![title.clone()],
        creators: text(found.author).into_iter().collect(),
        description: text(found.subject),
        ..Metadata::default()
    };
    Some(BookInfo {
        format: Some(Format::Pdf),
        title,
        metadata,
        // The cover is the picture of the first page, which is not read.
        cover: None,
        writing_mode: Some(WritingMode::Horizontal),
        page_progression: Some(PageProgressionDirection::Ltr),
        // A PDF whose every page is a picture is fixed layout; the pages are
        // not read to tell.
        fixed_layout: None,
        chapter_count: Some(pages),
        protection: Protection::Unprotected,
        renditions: vec![PublicationRendition {
            media_type: "application/pdf".to_string(),
            selected: true,
            ..PublicationRendition::default()
        }],
        warnings: Vec::new(),
    })
}
