//! KFX の書誌を、コンテナの頭と表紙から、全部開くときと同じ解析の関数で
//! 読む。目次を頼まれたときは、読む順・section・storyline・目次の部品も読む。
//! 文章の部品は読まない。

use std::io::{Read, Seek};
use std::path::Path;

use super::{attach, BookInfo, BookNavigation, ChapterInfo, Limits};
use crate::book::Cover;
use crate::book::Result;
use crate::book::{BookWarning, BookWarningKind};
use crate::formats::Format;
use crate::kfx::read_bibliography;
use crate::Protection;
use crate::WritingMode;

/// `None` when the book is to be opened in full (see [`read_bibliography`]),
/// among them when `navigation` asks for contents that cannot be told in part.
pub(super) fn read<R: Read + Seek>(
    source: R,
    path: &Path,
    limits: Limits,
    navigation: bool,
) -> Result<Option<BookInfo>> {
    let Some(found) = read_bibliography(source, limits.max_cover_bytes, navigation)? else {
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
    let chapter_count = found.contents.as_ref().map(|(hrefs, _)| hrefs.len());
    let contents = found.contents.map(|(hrefs, toc)| {
        let chapters = hrefs
            .into_iter()
            .enumerate()
            .map(|(index, href)| ChapterInfo {
                href,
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
        // What marks it may be among the encrypted parts, or past a limit.
        fixed_layout: match &found.rendition {
            Some(_) => Some(true),
            None => (!found.drm && !found.layout_unknown).then_some(false),
        },
        // Chapters come from the storylines, which are read for the contents.
        chapter_count,
        protection: if found.drm {
            Protection::Drm
        } else {
            Protection::Unprotected
        },
        renditions: found.rendition.into_iter().collect(),
        warnings: found
            .over_limit
            .then_some(BookWarning {
                kind: BookWarningKind::LimitReached(crate::Limit::InfoBytes),
                href: None,
            })
            .into_iter()
            .collect(),
        cover_read: !found.drm && !found.cover_unknown,
        all_warnings: false,
        navigation: contents,
    }))
}
