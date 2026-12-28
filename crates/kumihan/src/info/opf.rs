//! 単独の OPF 文書（calibre の `metadata.opf` など）の書誌。

use super::BookInfo;
use crate::book::{BookWarningKind, Cover, Error, Result, Warnings, MAX_ENTRY_BYTES};
use crate::image::guess_image_media_type;
use crate::package::{cover_effective_item, parse_package, Package};
use crate::text_decode::{decode_text_bytes, decode_xml_bytes};
use crate::Protection;

pub(super) fn read(bytes: &[u8]) -> Result<BookInfo> {
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return Err(Error::limit_exceeded("entry size"));
    }
    let Package {
        title,
        metadata,
        manifest,
        cover_id,
        fixed_layout,
        page_progression,
        progression_declared,
        guide_raw,
        ..
    } = parse_package(
        &decode_xml_bytes(bytes.to_vec()).unwrap_or_else(|| decode_text_bytes(bytes)),
    )?;

    // manifest の項目は EPUB と同じに選び、無ければ guide の表紙（calibre はこれだけを書く）。
    let declared = match manifest.cover_item(cover_id.as_deref()) {
        Some(item) => {
            let item = cover_effective_item(&manifest, item);
            Some((item.href.clone(), item.media.clone()))
        }
        None => guide_raw
            .into_iter()
            .find(|(kind, ..)| kind.eq_ignore_ascii_case("cover"))
            .map(|(_, _, href)| {
                let media = guess_image_media_type(path_part(&href), &[]);
                (href, media)
            }),
    };
    let mut warnings = Warnings::default();
    let cover = declared.and_then(|(href, media)| {
        let found = beside(&href).map(|path| Cover::new(path, media));
        if found.is_none() {
            warnings.push(BookWarningKind::ResourceMissing, Some(&href));
        }
        found
    });

    Ok(BookInfo {
        format: None,
        title,
        metadata,
        cover,
        writing_mode: None,
        page_progression: progression_declared.then_some(page_progression),
        fixed_layout: Some(fixed_layout),
        chapter_count: None,
        protection: Protection::Unprotected,
        renditions: Vec::new(),
        warnings: warnings.0,
        cover_read: true,
        all_warnings: false,
        navigation: None,
    })
}

/// `#` と `?` の前まで。
fn path_part(href: &str) -> &str {
    href.split(['#', '?']).next().unwrap_or(href)
}

/// `href` を、文書のあるフォルダからの相対の場所にする。区切りは `/`。フォルダの外を指す
/// 場所（`..`、`/` で始まる場所、スキームやドライブ名のある場所）は `None`。
fn beside(href: &str) -> Option<String> {
    let path = path_part(href);
    // `名前:` は、最初の区切りより前にあれば、スキームかドライブ名。
    if path.split(['/', '\\']).next()?.contains(':') {
        return None;
    }
    let decoded = crate::book::percent_decode(path).replace('\\', "/");
    if decoded.starts_with('/') || decoded.contains('\0') {
        return None;
    }
    let mut parts = Vec::new();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            // パーセントの符号に隠れていたスキームやドライブ名。
            _ if parts.is_empty() && part.contains(':') => return None,
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
