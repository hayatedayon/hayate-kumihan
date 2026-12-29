//! MOBI と AZW3 の書誌を、見出しのレコードと表紙から、全部開くときと同じ
//! 解析の関数で読む。目次を頼まれたときは、KF8 の本なら目次と章の区切りの
//! 索引も読む。本文は読まない。

use std::io::{Read, Seek};
use std::path::Path;

use super::{attach, BookInfo, BookNavigation, ChapterInfo, Limits};
use crate::book::{BookWarning, BookWarningKind, Cover, Result};
use crate::formats::Format;
use crate::mobi::{chapter_href, read_bibliography};
use crate::Protection;
use crate::WritingMode;

/// When `navigation` asks for contents that cannot be told without the text,
/// the facts come with none: the book is then to be opened.
pub(super) fn read<R: Read + Seek>(
    source: R,
    path: &Path,
    limits: Limits,
    navigation: bool,
) -> Result<BookInfo> {
    let hint = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let found = read_bibliography(source, &hint, limits.max_cover_bytes, navigation)?;
    let cover = found.cover.map(|(href, media_type, bytes)| {
        let mut cover = Cover::new(href, media_type);
        if let Some(bytes) = bytes {
            attach(&mut cover, bytes);
        }
        cover
    });
    let chapter_count = found.contents.as_ref().map(|(count, _)| *count);
    let contents = found.contents.map(|(count, toc)| {
        let chapters = (0..count)
            .map(|index| ChapterInfo {
                href: chapter_href(index),
                linear: true,
                spine_index: index,
                idref: None,
            })
            .collect();
        Box::new(BookNavigation {
            toc,
            landmarks: Vec::new(),
            page_list: Vec::new(),
            guide: Vec::new(),
            chapters,
        })
    });
    Ok(BookInfo {
        format: Some(Format::Mobi),
        title: found.title,
        metadata: found.metadata,
        cover,
        // A book the header says nothing of may be vertical by its
        // stylesheets, which are in the text that is not read.
        writing_mode: found.vertical.then_some(WritingMode::Vertical),
        page_progression: found.page_progression,
        fixed_layout: Some(found.fixed_layout),
        // Chapters come from the text too, or from an index read for the
        // contents.
        chapter_count,
        protection: if found.drm {
            Protection::Drm
        } else {
            Protection::Unprotected
        },
        renditions: Vec::new(),
        warnings: match found.contents_over_budget {
            true => vec![BookWarning {
                kind: BookWarningKind::LimitReached(crate::Limit::InfoBytes),
                href: None,
            }],
            false => Vec::new(),
        },
        cover_read: true,
        all_warnings: false,
        navigation: contents,
    })
}
