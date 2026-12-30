//! The facts of a comic zip from its central directory, `ComicInfo.xml` and the
//! first page.

use std::io::{Read, Seek};
use std::path::Path;

use super::{attach, read_cover, BookInfo, BookNavigation, ChapterInfo, Limits};
use crate::book::{Cover, PageProgressionDirection, Result};
use crate::book::{Error, MAX_RESOURCE_BYTES, MAX_SPINE_ITEMS, MAX_ZIP_ENTRIES};
use crate::comic::{
    comic_entry_wanted, comic_facts, comic_rendition, is_cbz_image, page_order, ComicFacts,
};
use crate::formats::Format;
use crate::image::guess_image_media_type;
use crate::Protection;
use crate::WritingMode;

pub(super) fn read<R: Read + Seek>(
    source: R,
    path: &Path,
    limits: Limits,
    navigation: bool,
) -> Result<BookInfo> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut pages: Vec<String> = Vec::new();
    let mut listed = 0usize;
    // Opening fails on any encrypted entry, page or not.
    let mut locked = false;
    let mut comic_info: Option<String> = None;
    for index in 0..zip.len() {
        // The central directory only: no page is touched.
        let entry = zip.by_index_data(index).map_err(Error::zip)?;
        let name = entry.name().map_err(Error::zip)?.replace('\\', "/");
        locked |= entry.encrypted();
        if !comic_entry_wanted(&name) {
            continue;
        }
        let base = name.rsplit('/').next().unwrap_or(&name);
        if base.eq_ignore_ascii_case("comicinfo.xml") {
            comic_info = Some(name);
        } else if is_cbz_image(&name) {
            if listed >= MAX_SPINE_ITEMS {
                return Err(Error::limit_exceeded("comic page count"));
            }
            listed += 1;
            // The full opening leaves out the pages it cannot read: too large,
            // or not found under the name with `/`.
            if entry.size() <= MAX_RESOURCE_BYTES && zip.index_for_name(&name).is_some() {
                pages.push(name);
            }
        }
    }
    let count = pages.len();
    // ページの一覧には全部を順に並べる。表紙だけなら最初の 1 枚でよい。
    let navigation = navigation && !locked;
    let (first, pages) = if navigation {
        pages.sort_by(|a, b| page_order(a, b));
        (pages.first().cloned(), pages)
    } else {
        (
            pages.into_iter().min_by(|a, b| page_order(a, b)),
            Vec::new(),
        )
    };
    if first.is_none() && !locked {
        return Err(Error::missing("comic pages"));
    }
    let declared = comic_info.is_some();
    let comic_info = comic_info.and_then(|name| crate::book::read_xml_entry(&mut zip, &name).ok());
    // What says the direction is there but locked away.
    let direction_hidden = locked && declared && comic_info.is_none();
    let ComicFacts {
        title,
        vertical,
        metadata,
    } = comic_facts(path, comic_info.as_deref());
    let cover = first.filter(|_| !locked).map(|first| {
        let bytes = read_cover(&mut zip, &first, limits);
        let media_type = guess_image_media_type(&first, bytes.as_deref().unwrap_or_default());
        let mut cover = Cover::new(first, media_type);
        if let Some(bytes) = bytes {
            attach(&mut cover, bytes);
        }
        cover
    });
    Ok(BookInfo {
        format: Some(Format::Cbz),
        title,
        metadata,
        cover,
        writing_mode: (!direction_hidden).then_some(if vertical {
            WritingMode::Vertical
        } else {
            WritingMode::Horizontal
        }),
        page_progression: (!direction_hidden).then_some(if vertical {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        }),
        fixed_layout: Some(true),
        chapter_count: (!locked).then_some(count),
        protection: if locked {
            Protection::PasswordRequired
        } else {
            Protection::Unprotected
        },
        renditions: vec![comic_rendition("application/x-cbz")],
        warnings: Vec::new(),
        cover_read: !locked,
        all_warnings: false,
        navigation: navigation.then(|| {
            Box::new(BookNavigation {
                toc: Vec::new(),
                landmarks: Vec::new(),
                page_list: Vec::new(),
                guide: Vec::new(),
                chapters: pages
                    .into_iter()
                    .enumerate()
                    .map(|(spine_index, href)| ChapterInfo {
                        href,
                        linear: true,
                        spine_index,
                        idref: None,
                    })
                    .collect(),
            })
        }),
    })
}
