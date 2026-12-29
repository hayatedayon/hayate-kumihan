//! Readium Web Publication manifests (`.webpub`).

use super::common::*;
use super::*;
#[cfg(feature = "web")]
use crate::book::unread_kind;
use crate::book::BookParts;
use crate::resource::{looks_plain, Held};

/// Open a `.webpub` package: a zip with a Readium Web
/// Publication Manifest (`manifest.json`) whose `readingOrder`
/// resources are XHTML/HTML chapters inside the same zip.
/// External (http/https) resources are never fetched; a package
/// whose reading order is entirely external is an error.
pub(crate) fn open_webpub(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_webpub_unguarded(path))
}

pub(crate) fn open_webpub_unguarded(path: &Path) -> Result<BookParts> {
    open_webpub_reader(std::fs::File::open(path)?, path)
}

/// リンクの指す、本の中の名前。ネットワーク上の物は `None`。
fn href_of(link: &Json) -> Option<String> {
    let href = link.get("href").and_then(|v| v.as_str())?;
    let href = href.split('#').next().unwrap_or(href);
    if href.contains("://") || href.starts_with("//") {
        return None;
    }
    Some(percent_decode(href.trim_start_matches('/')))
}

/// 一覧表の全部のリンク。
fn links(manifest: &Json) -> impl Iterator<Item = &Json> {
    ["readingOrder", "resources", "links"]
        .into_iter()
        .filter_map(|key| manifest.get(key))
        .flat_map(|items| items.as_arr())
}

/// `properties.encrypted` を持つリンクの名前。
fn encrypted_hrefs(manifest: &Json) -> std::collections::HashSet<String> {
    links(manifest)
        .filter(|link| {
            link.get("properties")
                .and_then(|properties| properties.get("encrypted"))
                .is_some()
        })
        .filter_map(href_of)
        .collect()
}

/// 資源を後から読むときに要る、項目の種類と、暗号化された項目の名前。
pub(crate) fn resource_facts<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
) -> Result<(HashMap<String, String>, std::collections::HashSet<String>)> {
    let entry = zip.by_name("manifest.json").map_err(Error::zip)?;
    let mut bytes = Vec::new();
    crate::cancel::Stoppable(entry)
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("webpub manifest size"));
    }
    let manifest = parse_json(&bytes).map_err(|_| Error::unsupported("webpub manifest json"))?;
    let mut types = HashMap::new();
    let sealed = encrypted_hrefs(&manifest);
    for link in links(&manifest) {
        let Some(href) = href_of(link) else { continue };
        if let Some(media) = link.get("type").and_then(|v| v.as_str()) {
            types.insert(href, media.to_string());
        }
    }
    Ok((types, sealed))
}

/// [`open_webpub`] for any archive that can be read and sought. `path` only
/// names the book when the manifest has no title.
pub(crate) fn open_webpub_reader<R: Read + std::io::Seek>(
    source: R,
    path: &Path,
) -> Result<BookParts> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let read_named = |zip: &mut zip::ZipArchive<R>, name: &str, cap: u64| -> Option<Vec<u8>> {
        let entry = zip.by_name(name).ok()?;
        if entry.size() > cap {
            return None;
        }
        let mut buf = Vec::new();
        crate::cancel::Stoppable(entry)
            .take(cap + 1)
            .read_to_end(&mut buf)
            .ok()?;
        (buf.len() as u64 <= cap).then_some(buf)
    };
    let manifest_bytes = read_named(&mut zip, "manifest.json", MAX_FILE_BYTES)
        .ok_or(Error::missing("webpub manifest.json"))?;
    let manifest =
        parse_json(&manifest_bytes).map_err(|_| Error::unsupported("webpub manifest json"))?;
    let metadata_json = manifest.get("metadata").cloned().unwrap_or(Json::Null);
    let title = metadata_json
        .get("title")
        .and_then(|v| v.as_text())
        .unwrap_or_else(|| title_hint(path));
    let mut metadata = Metadata {
        titles: vec![title.clone()],
        creators: metadata_json
            .get("author")
            .map(|v| v.as_texts())
            .unwrap_or_default(),
        language: metadata_json.get("language").and_then(|v| v.as_text()),
        identifier: metadata_json.get("identifier").and_then(|v| v.as_text()),
        publisher: metadata_json.get("publisher").and_then(|v| v.as_text()),
        description: metadata_json.get("description").and_then(|v| v.as_text()),
        date: metadata_json.get("published").and_then(|v| v.as_text()),
        subjects: metadata_json
            .get("subject")
            .map(|v| v.as_texts())
            .unwrap_or_default(),
        series: metadata_json
            .get("belongsTo")
            .and_then(|v| v.get("series"))
            .and_then(|v| v.as_text()),
        ..Metadata::default()
    };
    if metadata.creators.len() > 256 {
        metadata.creators.truncate(256);
    }

    let media = links(&manifest)
        .filter_map(|link| link.get("type").and_then(|v| v.as_str()))
        .any(crate::resource::is_media);
    // 暗号のままの画像は持たない。一覧表がそう言っていても、中身が画像なら持つ。
    let encrypted = encrypted_hrefs(&manifest);
    let is_sealed =
        |href: &str, bytes: &[u8]| encrypted.contains(href) && !looks_plain(bytes, Held::Image);
    let mut chapters: Vec<ChapterPart> = Vec::new();
    let mut chapter_titles: Vec<String> = Vec::new();
    let mut total_chapter_bytes = 0usize;
    let mut picture_bytes: Vec<(String, Vec<u8>)> = Vec::new();
    let mut warnings = Warnings::default();
    for link in manifest
        .get("readingOrder")
        .map(|v| v.as_arr())
        .unwrap_or(&[])
    {
        crate::cancel::check()?;
        if chapters.len() >= MAX_CHAPTERS {
            return Err(Error::limit_exceeded("webpub chapter count"));
        }
        let Some(href) = href_of(link) else {
            // A chapter elsewhere on the network is not fetched.
            let elsewhere = link.get("href").and_then(|v| v.as_str());
            warnings.push(BookWarningKind::ChapterMissing, elsewhere);
            continue;
        };
        let Some(bytes) = read_named(&mut zip, &href, MAX_FILE_BYTES) else {
            let kind = match unread_kind(&mut zip, &href, MAX_FILE_BYTES) {
                BookWarningKind::ResourceMissing => BookWarningKind::ChapterMissing,
                other => other,
            };
            warnings.push(kind, Some(&href));
            continue;
        };
        total_chapter_bytes = total_chapter_bytes.saturating_add(bytes.len());
        if total_chapter_bytes > 256 * 1024 * 1024 {
            return Err(Error::limit_exceeded("webpub chapter bytes"));
        }
        let lower = href.to_ascii_lowercase();
        let media = link
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let picture = is_picture_media(media)
            || (media.is_empty()
                && [".png", ".jpg", ".jpeg", ".gif", ".webp"]
                    .iter()
                    .any(|extension| lower.ends_with(extension)));
        // 前から章なので、章の列は変わらない。絵のバイトを文書として読まないようにする。
        let text = if picture {
            String::new()
        } else {
            decode_text_bytes(&bytes)
        };
        let xhtml = if picture {
            picture_xhtml(&href)
        } else if lower.ends_with(".txt") || lower.ends_with(".text") {
            let mut body = String::new();
            for para in text.split("\n\n") {
                let para = para.trim();
                if !para.is_empty() {
                    body.push_str(&format!("<p>{}</p>", escape_html(para)));
                }
            }
            wrap_xhtml(&title, &body)
        } else {
            text
        };
        chapter_titles.push(
            link.get("title")
                .and_then(|v| v.as_text())
                .unwrap_or_default(),
        );
        let index = chapters.len();
        chapters.push(chapter(&href, xhtml, index));
        if picture {
            chapters[index].marks.picture = true;
            if is_sealed(&href, &bytes) {
                warnings.push(BookWarningKind::ResourceUnsupported, Some(&href));
            } else {
                picture_bytes.push((href, bytes));
            }
        }
    }
    if chapters.is_empty() {
        return Err(Error::missing("webpub reading order chapters"));
    }
    // Resources: images, stylesheet and cover.
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut css = String::new();
    let mut cover = None;
    let mut total_image_bytes = 0usize;
    for (href, bytes) in picture_bytes {
        if images.contains_key(&href) {
            continue;
        }
        total_image_bytes = total_image_bytes.saturating_add(bytes.len());
        if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
            return Err(Error::limit_exceeded("total image bytes"));
        }
        images.insert(href, bytes);
    }
    let mut resource_links: Vec<Json> = Vec::new();
    for key in ["resources", "links"] {
        if let Some(items) = manifest.get(key) {
            resource_links.extend(items.as_arr().iter().cloned());
        }
    }
    for link in &resource_links {
        let Some(href) = href_of(link) else { continue };
        let rels: Vec<String> = link.get("rel").map(|v| v.as_texts()).unwrap_or_default();
        let media = link.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if is_image_name(&href) || media.starts_with("image/") {
            if let Some(bytes) = read_named(&mut zip, &href, MAX_IMAGE_BYTES as u64) {
                if is_sealed(&href, &bytes) {
                    warnings.push(BookWarningKind::ResourceUnsupported, Some(&href));
                    if rels.iter().any(|r| r == "cover") && cover.is_none() {
                        // 中身は読めないので、一覧表に無ければ名前から決める。
                        let media_type = if media.is_empty() {
                            crate::image::guess_image_media_type(&href, &[])
                        } else {
                            media.to_string()
                        };
                        let mut sealed = crate::book::Cover::new(href.clone(), media_type);
                        sealed.encrypted = true;
                        cover = Some(sealed);
                    }
                    continue;
                }
                // 読む順に載っていた絵は、もう数えてある。
                if !images.contains_key(&href) {
                    total_image_bytes = total_image_bytes.saturating_add(bytes.len());
                }
                if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                    return Err(Error::limit_exceeded("total image bytes"));
                }
                if rels.iter().any(|r| r == "cover") && cover.is_none() {
                    let media_type = if media.is_empty() { "image/png" } else { media };
                    cover = Some(crate::book::Cover::new(href.clone(), media_type));
                }
                images.insert(href, bytes);
            } else {
                warnings.push(
                    unread_kind(&mut zip, &href, MAX_IMAGE_BYTES as u64),
                    Some(&href),
                );
            }
        } else if href.to_ascii_lowercase().ends_with(".css") {
            if css.len() >= 16 * 1024 * 1024 {
                warnings.push(
                    BookWarningKind::LimitReached(crate::Limit::CssBytes),
                    Some(&href),
                );
            } else if let Some(bytes) = read_named(&mut zip, &href, 16 * 1024 * 1024) {
                css.push_str(&decode_text_bytes(&bytes));
                css.push('\n');
            } else {
                warnings.push(unread_kind(&mut zip, &href, 16 * 1024 * 1024), Some(&href));
            }
        }
    }
    // TOC from the manifest, else reading-order titles.
    let mut toc: Vec<TocEntry> = Vec::new();
    fn walk_toc(items: &[Json], chapters: &[ChapterPart], level: usize, toc: &mut Vec<TocEntry>) {
        for item in items {
            if toc.len() >= 10_000 || level > 32 {
                return;
            }
            let label = item.get("title").and_then(|v| v.as_text());
            let href = item.get("href").and_then(|v| v.as_str());
            if let (Some(label), Some(href)) = (label, href) {
                let (path, fragment) = match href.split_once('#') {
                    Some((p, f)) => (p.to_string(), Some(f.to_string())),
                    None => (href.to_string(), None),
                };
                let path = percent_decode(path.trim_start_matches('/'));
                let chapter_index = chapters.iter().position(|c| c.href == path);
                toc.push(TocEntry {
                    label,
                    href: path,
                    fragment,
                    level,
                    chapter_index,
                    at: None,
                    epub_type: None,
                });
            }
            if let Some(children) = item.get("children") {
                walk_toc(children.as_arr(), chapters, level + 1, toc);
            }
        }
    }
    if let Some(items) = manifest.get("toc") {
        walk_toc(items.as_arr(), &chapters, 0, &mut toc);
    }
    if toc.is_empty() {
        for (i, (chapter, label)) in chapters.iter().zip(chapter_titles.iter()).enumerate() {
            if !label.trim().is_empty() {
                toc.push(TocEntry {
                    label: label.clone(),
                    href: chapter.href.clone(),
                    fragment: None,
                    level: 0,
                    chapter_index: Some(i),
                    at: None,
                    epub_type: None,
                });
            }
        }
    }
    let rtl = metadata_json
        .get("readingProgression")
        .and_then(|v| v.as_str())
        == Some("rtl");
    // CSS の縦書きは、右から左に進む本だけで見る（ほかの本は、今までどおり横書き）。
    let vertical = rtl
        && crate::direction::is_vertical(
            crate::direction::declares_vertical(&css),
            rtl,
            metadata.language.as_deref(),
        );
    Ok(BookParts {
        media,
        warnings: warnings.0,
        title,
        chapters,
        vertical,
        page_progression: if rtl {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        },
        css,
        images: crate::book::shared_images(images),
        toc,
        metadata,
        cover,
        ..BookParts::default()
    })
}
