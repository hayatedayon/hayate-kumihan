//! The facts of an EPUB from its central directory, `container.xml`, the
//! package document and the cover, through the readers the full opening uses.

use std::io::{Read, Seek};

use super::{attach, read_cover, BookInfo, BookNavigation, ChapterInfo, Limits};
use crate::book::{BookWarningKind, Cover, OpenOptions, Result, Warnings};
use crate::book::{Error, MAX_CHAPTERS, MAX_ZIP_ENTRIES};
use crate::epub::{encrypted_paths, fill_identifier, load_toc, protection_of, resolve_guide};
use crate::formats::Format;
use crate::package::{
    cover_effective_item, effective_item, locate_package, parse_package, spine_chapter_entries,
    LocatedPackage, Package,
};
use crate::resource::{plain_head, Held};
use crate::Protection;
use crate::WritingMode;

pub(super) fn read<R: Read + Seek>(
    source: R,
    limits: Limits,
    options: &OpenOptions,
) -> Result<BookInfo> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let LocatedPackage {
        renditions,
        opf_path,
        opf,
        ..
    } = locate_package(&mut zip, options)?;
    let Package {
        title,
        mut metadata,
        manifest,
        spine,
        cover_id,
        fixed_layout,
        rtl_spine,
        page_progression,
        progression_declared,
        spine_toc,
        guide_raw,
        ..
    } = parse_package(&opf)?;
    // この後は要らない。目次を読む間まで持たない。
    drop(opf);
    fill_identifier(&mut zip, &mut metadata);
    // The stylesheets are not read, so only what the package alone settles is said.
    let vertical = crate::direction::is_vertical(false, rtl_spine, metadata.language.as_deref());

    // The chapters the full opening would list: those whose document is in the
    // archive, which the central directory says without reading them.
    let mut chapters = spine_chapter_entries(
        &opf_path,
        &manifest,
        spine
            .iter()
            .map(|(idref, linear, _properties, id)| (idref.as_str(), *linear, id.as_deref())),
    );
    chapters.retain(|entry| zip.index_for_name(&entry.href).is_some());
    if chapters.len() > MAX_CHAPTERS {
        return Err(Error::limit_exceeded("chapter count"));
    }
    let encrypted = crate::book::read_xml_entry(&mut zip, "META-INF/encryption.xml")
        .map(|xml| encrypted_paths(&xml, &opf_path))
        .unwrap_or_default();
    let protection = protection_of(
        &encrypted,
        &opf_path,
        &manifest,
        spine.iter().map(|(idref, ..)| idref.as_str()),
        fixed_layout,
        |name, kind| plain_head(&mut zip, name, kind) != Some(true),
    );
    drop(spine);

    // The same choice of cover as the full opening, which holds the image only
    // when the manifest lists it as one.
    let mut warnings = Warnings::default();
    let cover = manifest.cover_item(cover_id.as_deref()).and_then(|item| {
        let item = cover_effective_item(&manifest, item);
        let mut cover = Cover::new(
            crate::book::resolve_href(&opf_path, &item.href),
            item.media.clone(),
        );
        if zip.index_for_name(&cover.href).is_none() {
            warnings.push(BookWarningKind::ResourceMissing, Some(&cover.href));
            return None;
        }
        let listed = encrypted.contains(&cover.href);
        // 中身を読まず、暗号の一覧にも無いなら、manifest が画像として載せているかは要らない。
        let is_image = (limits.max_cover_bytes > 0 || listed)
            && manifest
                .values()
                .map(|other| effective_item(&manifest, other))
                .filter(|other| other.media.starts_with("image/"))
                .any(|other| crate::book::resolve_href(&opf_path, &other.href) == cover.href);
        // 開く道が持つ画像は、暗号でない。
        cover.encrypted =
            listed && !(is_image && plain_head(&mut zip, &cover.href, Held::Image) == Some(true));
        if limits.max_cover_bytes > 0 && is_image && !cover.encrypted {
            if let Some(bytes) = read_cover(&mut zip, &cover.href, limits) {
                attach(&mut cover, bytes);
            }
        }
        Some(cover)
    });

    // 目次の読みは本を開くときと同じ。
    let chapter_count = chapters.len();
    let navigation = (options.navigation && protection == Protection::Unprotected).then(|| {
        let hrefs: Vec<&str> = chapters.iter().map(|c| c.href.as_str()).collect();
        let (toc, landmarks, page_list) = load_toc(
            &mut zip,
            &opf_path,
            &manifest,
            spine_toc.as_deref(),
            &hrefs,
            &mut warnings,
        );
        let guide = resolve_guide(guide_raw, &opf_path, &hrefs);
        drop(hrefs);
        Box::new(BookNavigation {
            toc,
            landmarks,
            page_list,
            guide,
            chapters: chapters
                .into_iter()
                .map(|entry| ChapterInfo {
                    href: entry.href,
                    linear: entry.linear,
                    spine_index: entry.spine_index,
                    idref: Some(entry.idref),
                })
                .collect(),
        })
    });

    Ok(BookInfo {
        format: Some(Format::Epub),
        title,
        metadata,
        cover,
        // The package says vertical; the stylesheets, which may say so too,
        // are not read, so anything else is unknown.
        writing_mode: vertical.then_some(WritingMode::Vertical),
        page_progression: progression_declared.then_some(page_progression),
        fixed_layout: Some(fixed_layout),
        chapter_count: (protection == Protection::Unprotected).then_some(chapter_count),
        protection,
        renditions,
        warnings: warnings.0,
        cover_read: true,
        all_warnings: false,
        navigation,
    })
}
