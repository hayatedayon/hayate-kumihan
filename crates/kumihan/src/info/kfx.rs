//! The facts of a KFX book from the head of its container and its cover,
//! through the parsers the full opening uses.

use std::io::{Read, Seek};
use std::path::Path;

use super::{attach, BookInfo, Limits};
use crate::book::Cover;
use crate::book::Result;
use crate::formats::Format;
use crate::kfx::read_bibliography;
use crate::Protection;
use crate::WritingMode;

/// `None` when the book is to be opened in full (see [`read_bibliography`]).
pub(super) fn read<R: Read + Seek>(
    source: R,
    path: &Path,
    limits: Limits,
) -> Result<Option<BookInfo>> {
    let Some(found) = read_bibliography(source, limits.max_cover_bytes)? else {
        return Ok(None);
    };
    let cover = found.cover.map(|(href, media_type, bytes)| {
        let mut cover = Cover::new(href, media_type);
        if let Some(bytes) = bytes {
            attach(&mut cover, bytes);
        }
        cover
    });
    let title = match found.title {
        title if !title.is_empty() => title,
        // An encrypted book whose title could not be read goes by its file.
        _ if found.drm => path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        _ => "KFX".to_string(),
    };
    Ok(Some(BookInfo {
        format: Some(Format::Kfx),
        title,
        metadata: found.metadata,
        cover,
        writing_mode: found.vertical.map(|vertical| {
            if vertical {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            }
        }),
        page_progression: found.page_progression,
        // What marks it may be among the encrypted parts.
        fixed_layout: match &found.rendition {
            Some(_) => Some(true),
            None => (!found.drm).then_some(false),
        },
        // Chapters come from the storylines, which are not read.
        chapter_count: None,
        protection: if found.drm {
            Protection::Drm
        } else {
            Protection::Unprotected
        },
        renditions: found.rendition.into_iter().collect(),
        warnings: Vec::new(),
        navigation: None,
    }))
}
