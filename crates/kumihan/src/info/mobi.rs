//! The facts of a MOBI or AZW3 book from its header records and cover, through
//! the parsers the full opening uses.

use std::io::{Read, Seek};
use std::path::Path;

use super::{attach, BookInfo, Limits};
use crate::book::Cover;
use crate::book::Result;
use crate::formats::Format;
use crate::mobi::read_bibliography;
use crate::Protection;

pub(super) fn read<R: Read + Seek>(source: R, path: &Path, limits: Limits) -> Result<BookInfo> {
    let hint = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let found = read_bibliography(source, &hint, limits.max_cover_bytes)?;
    let cover = found.cover.map(|(href, media_type, bytes)| {
        let mut cover = Cover::new(href, media_type);
        if let Some(bytes) = bytes {
            attach(&mut cover, bytes);
        }
        cover
    });
    Ok(BookInfo {
        format: Some(Format::Mobi),
        title: found.title,
        metadata: found.metadata,
        cover,
        // The stylesheets, which say it, are in the text that is not read.
        writing_mode: None,
        page_progression: found.page_progression,
        fixed_layout: Some(found.fixed_layout),
        // Chapters come from the text too.
        chapter_count: None,
        protection: if found.drm {
            Protection::Drm
        } else {
            Protection::Unprotected
        },
        renditions: Vec::new(),
        warnings: Vec::new(),
        navigation: None,
    })
}
