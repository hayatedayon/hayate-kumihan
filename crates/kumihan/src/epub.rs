//! Minimal EPUB parser.
//!
//! Scope: zip -> META-INF/container.xml -> OPF -> spine XHTML documents,
//! plus the book's CSS text and image resources. CSS interpretation
//! lives in [`crate::css`]; this module only extracts raw material.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

use crate::book::*;
use crate::html::*;
use crate::location::CharOffset;

const MAX_RENDITIONS: usize = 64;

fn push_capped(list: &mut Vec<String>, value: String) {
    if list.len() < MAX_METADATA_VALUES && !list.contains(&value) {
        list.push(value);
    }
}

/// All `epub:type` values in a document, deduplicated in
/// document order (capped). A lightweight attribute scan; the
/// full parse keeps per-element types in `ElemRef`.
fn scan_epub_types(xhtml: &str) -> Vec<String> {
    let mut types: Vec<String> = Vec::new();
    let mut rest = xhtml;
    while let Some(pos) = rest.find("epub:type") {
        rest = &rest[pos + "epub:type".len()..];
        let trimmed = rest.trim_start();
        let Some(after_eq) = trimmed.strip_prefix('=') else {
            continue;
        };
        let after_eq = after_eq.trim_start();
        let Some(quote) = after_eq.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let Some(end) = after_eq[1..].find(quote) else {
            break;
        };
        for value in after_eq[1..1 + end].split_whitespace() {
            if types.len() >= 256 {
                return types;
            }
            if value.len() <= 128 && !types.iter().any(|t| t == value) {
                types.push(value.to_string());
            }
        }
        rest = &after_eq[1 + end..];
    }
    types
}

/// Parse container.xml rootfiles into rendition descriptors.
/// Attribute values are length-capped like other metadata.
fn parse_container(container: &str) -> Vec<PublicationRendition> {
    let cap = |v: Option<String>| {
        v.map(|mut s| {
            truncate_to_char_boundary(&mut s, 4096);
            decode_entities(&s)
        })
    };
    let mut renditions = Vec::new();
    let mut reader = quick_xml::Reader::from_str(container);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e))
                if e.name().as_ref() == "rootfile" =>
            {
                if renditions.len() >= MAX_RENDITIONS {
                    break;
                }
                let Some(package_href) = cap(attr(&e, "full-path")) else {
                    continue;
                };
                renditions.push(PublicationRendition {
                    index: renditions.len(),
                    package_href,
                    media_type: cap(attr(&e, "media-type")).unwrap_or_default(),
                    layout: cap(attr(&e, "rendition:layout")),
                    language: cap(attr(&e, "rendition:language")),
                    access_modes: cap(attr(&e, "rendition:accessMode"))
                        .map(|v| {
                            v.split_whitespace()
                                .take(32)
                                .map(|s| s.to_string())
                                .collect()
                        })
                        .unwrap_or_default(),
                    label: cap(attr(&e, "rendition:label")),
                    media: cap(attr(&e, "rendition:media")),
                    title: None,
                    selected: false,
                });
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    renditions
}

/// Fill rendition descriptors from each package document's
/// metadata (title/language/layout/access modes) when the
/// container attributes did not declare them. Unreadable
/// renditions keep their container-level data.
fn enrich_renditions<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    renditions: &mut [PublicationRendition],
) {
    for rendition in renditions.iter_mut() {
        let Ok(opf) = read_entry(zip, &rendition.package_href) else {
            continue;
        };
        let mut reader = quick_xml::Reader::from_str(&opf);
        let mut capture: Option<String> = None;
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(e)) => {
                    let name = e.name();
                    match name.as_ref() {
                        "dc:title" | "dc:language" => {
                            capture = Some(name.as_ref().to_string());
                        }
                        "meta" => {
                            if let Some(prop) = attr(&e, "property") {
                                if matches!(prop.as_str(), "rendition:layout" | "schema:accessMode")
                                {
                                    capture = Some(prop);
                                }
                            }
                        }
                        // Metadata is over; stop scanning.
                        "manifest" | "spine" => break,
                        _ => {}
                    }
                }
                Ok(quick_xml::events::Event::Text(t)) => {
                    if let Some(name) = &capture {
                        let value = decode_entities(&t).trim().to_string();
                        if !value.is_empty() && value.len() <= MAX_METADATA_VALUE_BYTES {
                            match name.as_str() {
                                "dc:title" => {
                                    rendition.title.get_or_insert(value);
                                }
                                "dc:language" => {
                                    rendition.language.get_or_insert(value);
                                }
                                "rendition:layout" => {
                                    rendition.layout.get_or_insert(value);
                                }
                                "schema:accessMode"
                                    if rendition.access_modes.len() < 32
                                        && !rendition.access_modes.contains(&value) =>
                                {
                                    rendition.access_modes.push(value);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Ok(quick_xml::events::Event::End(_)) => capture = None,
                Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }
}

/// Choose a rendition: explicit index (validated), else the
/// best preference score, else the first rootfile.
fn select_rendition(renditions: &[PublicationRendition], options: &OpenOptions) -> Result<usize> {
    if renditions.is_empty() {
        return Err(Error::missing("rootfile"));
    }
    if let Some(index) = options.rendition_index {
        if index >= renditions.len() {
            return Err(Error::missing("rendition index out of range"));
        }
        return Ok(index);
    }
    let mut best = 0usize;
    let mut best_score = i64::MIN;
    for (i, rendition) in renditions.iter().enumerate() {
        let mut score = 0i64;
        if let Some(layout) = &options.prefer_layout {
            if rendition.layout.as_deref() == Some(layout.as_str()) {
                score += 4;
            }
        }
        if let Some(language) = &options.prefer_language {
            if let Some(declared) = &rendition.language {
                let declared = declared.to_ascii_lowercase();
                let wanted = language.to_ascii_lowercase();
                if declared == wanted || declared.starts_with(&format!("{wanted}-")) {
                    score += 2;
                }
            }
        }
        if let Some(mode) = &options.prefer_access_mode {
            if rendition.access_modes.iter().any(|m| m == mode) {
                score += 1;
            }
        }
        if let (Some((w, h)), Some(media)) = (options.viewport, &rendition.media) {
            if crate::css::eval_media_query(media, w, h) {
                score += 8;
            } else {
                score -= 8;
            }
        }
        if score > best_score {
            best_score = score;
            best = i;
        }
    }
    Ok(best)
}

/// List the renditions of an EPUB without opening one.
/// Aozora text files have a single implicit rendition and
/// return an empty list.
pub fn list_renditions(path: &Path) -> Result<Vec<PublicationRendition>> {
    crate::book::guard(|| list_renditions_unguarded(path))
}

fn list_renditions_unguarded(path: &Path) -> Result<Vec<PublicationRendition>> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("text"))
    {
        return Ok(Vec::new());
    }
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let container = read_entry(&mut zip, "META-INF/container.xml")?;
    let mut renditions = parse_container(&container);
    enrich_renditions(&mut zip, &mut renditions);
    Ok(renditions)
}

/// Pixel dimensions from an image header (PNG/JPEG/GIF/WebP/
/// BMP), without decoding the image. `None` when unrecognised
/// or implausible.
pub(crate) fn guess_image_media_type(href: &str, bytes: &[u8]) -> String {
    let lower = href.to_ascii_lowercase();
    let by_ext = if lower.ends_with(".png") {
        Some("image/png")
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        Some("image/jpeg")
    } else if lower.ends_with(".gif") {
        Some("image/gif")
    } else if lower.ends_with(".webp") {
        Some("image/webp")
    } else if lower.ends_with(".svg") || lower.ends_with(".svgz") {
        Some("image/svg+xml")
    } else if lower.ends_with(".bmp") {
        Some("image/bmp")
    } else if lower.ends_with(".avif") {
        Some("image/avif")
    } else {
        None
    };
    if let Some(media_type) = by_ext {
        return media_type.to_string();
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png".to_string()
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg".to_string()
    } else if bytes.starts_with(b"GIF8") {
        "image/gif".to_string()
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp".to_string()
    } else if String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).contains("<svg") {
        "image/svg+xml".to_string()
    } else {
        "application/octet-stream".to_string()
    }
}

/// SVG intrinsic size from `width`/`height` attributes on the
/// root element, falling back to the `viewBox` size. Only the
/// document head is scanned; values are plausibility-capped.
pub(crate) fn svg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let svg_at = head.find("<svg")?;
    let tag_end = head[svg_at..].find('>')? + svg_at;
    let tag = &head[svg_at..tag_end];
    let plausible = |w: f32, h: f32| {
        (w > 0.0 && h > 0.0 && w <= 100_000.0 && h <= 100_000.0)
            .then_some((w.round() as u32, h.round() as u32))
    };
    let attr = |name: &str| -> Option<String> {
        // Require a space before the name so `stroke-width` does
        // not answer for `width`.
        let pat = format!(" {name}=\"");
        let pos = tag.find(&pat)?;
        let rest = &tag[pos + pat.len()..];
        let end = rest.find('"')?;
        Some(rest[..end].to_string())
    };
    let attr_num = |name: &str| -> Option<f32> {
        let value = attr(name)?;
        let digits: String = value
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        digits.parse().ok()
    };
    if let (Some(w), Some(h)) = (attr_num("width"), attr_num("height")) {
        if let Some(size) = plausible(w, h) {
            return Some(size);
        }
    }
    let view_box = attr("viewBox")?;
    let parts: Vec<f32> = view_box
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    if parts.len() == 4 {
        return plausible(parts[2], parts[3]);
    }
    None
}

pub(crate) fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let plausible =
        |(w, h): (u32, u32)| (w > 0 && h > 0 && w <= 100_000 && h <= 100_000).then_some((w, h));
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return plausible((w, h));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
        let h = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
        return plausible((w, h));
    }
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let w = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
        let h = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
        return plausible((w.unsigned_abs(), h.unsigned_abs()));
    }
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        // VP8X carries canvas size minus one as 24-bit LE.
        if &bytes[12..16] == b"VP8X" {
            let w = 1 + (bytes[24] as u32 | (bytes[25] as u32) << 8 | (bytes[26] as u32) << 16);
            let h = 1 + (bytes[27] as u32 | (bytes[28] as u32) << 8 | (bytes[29] as u32) << 16);
            return plausible((w, h));
        }
        if &bytes[12..16] == b"VP8 " && bytes.len() >= 30 {
            // Lossy keyframe: 14-bit width/height after the
            // frame tag and start code.
            let w = u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3fff;
            let h = u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3fff;
            return plausible((w as u32, h as u32));
        }
        if &bytes[12..16] == b"VP8L" && bytes.len() >= 25 {
            // Lossless: 14-bit (width-1, height-1) packed after
            // the 0x2f signature byte.
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let w = (bits & 0x3fff) + 1;
            let h = ((bits >> 14) & 0x3fff) + 1;
            return plausible((w, h));
        }
        return None;
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        // AVIF/HEIF: 縦横は ispe の箱にある。画素は復号しない
        // （AVIF も HEIF も縦横を読むだけで、描かない）。
        if let Some(pos) = bytes.windows(4).position(|w| w == b"ispe") {
            let at = pos + 4 + 4; // version/flags
            if at + 8 <= bytes.len() {
                let w = u32::from_be_bytes(bytes[at..at + 4].try_into().ok()?);
                let h = u32::from_be_bytes(bytes[at + 4..at + 8].try_into().ok()?);
                return plausible((w, h));
            }
        }
        return None;
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0xFF, 0xD8]) {
        // Walk JPEG segments to a start-of-frame marker.
        let mut pos = 2usize;
        while pos + 9 < bytes.len() {
            if bytes[pos] != 0xFF {
                return None;
            }
            let marker = bytes[pos + 1];
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                let h = u16::from_be_bytes(bytes[pos + 5..pos + 7].try_into().ok()?) as u32;
                let w = u16::from_be_bytes(bytes[pos + 7..pos + 9].try_into().ok()?) as u32;
                return plausible((w, h));
            }
            let len = u16::from_be_bytes(bytes[pos + 2..pos + 4].try_into().ok()?) as usize;
            if len < 2 {
                return None;
            }
            pos += 2 + len;
        }
    }
    None
}

/// Page size declared by an XHTML viewport meta or an SVG
/// viewBox/width/height, when present.
fn xhtml_page_size(xhtml: &str) -> Option<(u32, u32)> {
    let mut reader = quick_xml::Reader::from_str(xhtml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                match e.name().as_ref() {
                    "meta" if attr(&e, "name").as_deref() == Some("viewport") => {
                        if let Some(content) = attr(&e, "content") {
                            if let Some(size) = parse_viewport(&content) {
                                return Some(size);
                            }
                        }
                    }
                    "svg" => {
                        if let Some(view_box) = attr(&e, "viewBox") {
                            let parts: Vec<f32> = view_box
                                .split(|c: char| c.is_whitespace() || c == ',')
                                .filter(|p| !p.is_empty())
                                .filter_map(|p| p.parse().ok())
                                .collect();
                            if parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0 {
                                return Some((parts[2].round() as u32, parts[3].round() as u32));
                            }
                        }
                        let parse_dim = |v: Option<String>| {
                            v.and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
                                .filter(|v| *v > 0.0)
                                .map(|v| v.round() as u32)
                        };
                        if let (Some(w), Some(h)) =
                            (parse_dim(attr(&e, "width")), parse_dim(attr(&e, "height")))
                        {
                            return Some((w, h));
                        }
                    }
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// First image reference (`<img src>` / SVG `<image href>`) in a
/// page document, resolved against the page href. External and
/// data: references are skipped.
fn first_page_image_href(xhtml: &str, page_href: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_str(xhtml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                let reference = match e.name().as_ref() {
                    "img" => attr(&e, "src"),
                    "image" => attr(&e, "href").or_else(|| attr(&e, "xlink:href")),
                    _ => None,
                };
                if let Some(reference) = reference {
                    let reference = decode_entities(&reference);
                    let lower = reference.to_ascii_lowercase();
                    if !lower.starts_with("data:")
                        && !lower.contains("://")
                        && !reference.trim().is_empty()
                    {
                        return Some(resolve(page_href, &reference));
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// Natural-order sort key: digit runs compare numerically, so
/// `page2.jpg` sorts before `page10.jpg`.
fn natural_key(name: &str) -> Vec<(bool, u64, String)> {
    let mut key = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut num = c.to_digit(10).unwrap() as u64;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                num = num.saturating_mul(10).saturating_add(d as u64);
                chars.next();
            }
            key.push((true, num, String::new()));
        } else {
            let mut text = c.to_lowercase().collect::<String>();
            while let Some(&c) = chars.peek() {
                if c.is_ascii_digit() {
                    break;
                }
                text.extend(c.to_lowercase());
                chars.next();
            }
            key.push((false, 0, text));
        }
    }
    key
}

fn is_cbz_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".avif", ".svg", ".svgz",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// Assemble a comic book (CBZ/CB7) from image entries and an
/// optional ComicInfo.xml text. Entries are sorted in natural
/// filename order; the first page is the cover.
pub(crate) fn comic_book(
    path: &Path,
    media_type: &str,
    mut entries: Vec<(String, Vec<u8>)>,
    comic_info: Option<String>,
) -> Result<Book> {
    entries.retain(|(name, _)| is_cbz_image(name));
    if entries.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    if entries.len() > MAX_SPINE_ITEMS {
        return Err(Error::limit_exceeded("comic page count"));
    }
    entries.sort_by(|a, b| {
        natural_key(&a.0)
            .cmp(&natural_key(&b.0))
            .then(a.0.cmp(&b.0))
    });

    let mut title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Comics open right-to-left by default, as in Hayate Reader;
    // ComicInfo `<Manga>No</Manga>` switches to left-to-right.
    let mut vertical = true;
    let mut metadata = Metadata::default();
    if let Some(info) = comic_info {
        let mut reader = quick_xml::Reader::from_str(&info);
        let mut capture: Option<String> = None;
        let mut series = String::new();
        let mut number = String::new();
        let mut info_title = String::new();
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(e)) => {
                    capture = Some(e.name().as_ref().to_string());
                }
                Ok(quick_xml::events::Event::Text(t)) => {
                    let value = decode_entities(&t).trim().to_string();
                    if value.is_empty() {
                        continue;
                    }
                    match capture.as_deref() {
                        Some("Title") if info_title.is_empty() => info_title = value,
                        Some("Series") if series.is_empty() => series = value,
                        Some("Number") if number.is_empty() => number = value,
                        Some("Manga") => {
                            vertical = value != "No";
                        }
                        Some(
                            "Writer" | "Penciller" | "Inker" | "Colorist" | "Letterer"
                            | "CoverArtist" | "Editor",
                        ) => {
                            for name in value.split(',') {
                                let name = name.trim();
                                if !name.is_empty()
                                    && metadata.creators.len() < 256
                                    && !metadata.creators.iter().any(|c| c == name)
                                {
                                    metadata.creators.push(name.to_string());
                                }
                            }
                        }
                        Some("LanguageISO") if metadata.language.is_none() => {
                            metadata.language = Some(value)
                        }
                        Some("Publisher") if metadata.publisher.is_none() => {
                            metadata.publisher = Some(value)
                        }
                        Some("Summary") if metadata.description.is_none() => {
                            metadata.description = Some(value)
                        }
                        Some("Year") if metadata.date.is_none() => metadata.date = Some(value),
                        Some("Genre") => {
                            for genre in value.split(',') {
                                let genre = genre.trim();
                                if !genre.is_empty() && metadata.subjects.len() < 256 {
                                    metadata.subjects.push(genre.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        if !info_title.is_empty() {
            title = info_title;
        } else if !series.is_empty() {
            title = if number.is_empty() {
                series.clone()
            } else {
                format!("{series} {number}")
            };
        }
        metadata.titles = vec![title.clone()];
        if !series.is_empty() {
            metadata.series = Some(series);
            if !number.is_empty() {
                metadata.series_index = Some(number);
            }
        }
    }

    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    let mut pages: Vec<FixedLayoutPage> = Vec::new();
    for (index, (name, bytes)) in entries.into_iter().enumerate() {
        total_image_bytes = total_image_bytes.saturating_add(bytes.len());
        if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
            return Err(Error::limit_exceeded("total image bytes"));
        }
        let (width, height) = match image_dimensions(&bytes) {
            Some((w, h)) => (Some(w), Some(h)),
            None => match svg_dimensions(&bytes) {
                Some((w, h)) => (Some(w), Some(h)),
                None => (None, None),
            },
        };
        let page_media_type = guess_image_media_type(&name, &bytes);
        images.insert(name.clone(), bytes);
        pages.push(FixedLayoutPage {
            spine_index: index,
            chapter_index: None,
            href: name.clone(),
            idref: None,
            linear: true,
            width,
            height,
            image: Some(FixedLayoutImage {
                href: name,
                media_type: page_media_type,
                width,
                height,
            }),
            page_spread: None,
        });
    }
    if pages.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    let cover = pages.first().and_then(|page| {
        page.image.as_ref().map(|image| Cover {
            href: image.href.clone(),
            media_type: image.media_type.clone(),
        })
    });
    Ok(Book {
        title,
        vertical,
        page_progression: if vertical {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        },
        images: shared_images(images),
        cover,
        fixed_layout: true,
        rendition: Rendition {
            layout: Some("pre-paginated".to_string()),
            spread: Some("auto".to_string()),
            ..Rendition::default()
        },
        fixed_layout_pages: pages,
        metadata,
        renditions: vec![PublicationRendition {
            index: 0,
            media_type: media_type.to_string(),
            layout: Some("pre-paginated".to_string()),
            selected: true,
            ..PublicationRendition::default()
        }],
        ..Book::default()
    })
}

fn comic_entry_wanted(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    !name.starts_with("__MACOSX/") && !base.starts_with('.') && !name.ends_with('/')
}

/// Open a CBZ (comic zip): image entries in natural filename
/// order become fixed-layout pages, the same public shape as a
/// pre-paginated EPUB. The same entry/size caps as EPUB apply.
/// `ComicInfo.xml`, when present, supplies title and reading
/// direction; the first page is the cover.
pub(crate) fn open_cbz(path: &Path) -> Result<Book> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut names: Vec<String> = Vec::new();
    let mut comic_info: Option<String> = None;
    // 申告された大きさの合計。読み始める前に、ページ数と画像の合計の上限で断る
    // （すべて読んでから調べると、上限を超える量をメモリに持ってしまう）。
    let mut declared_total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(Error::zip)?;
        let name = entry.name().map_err(Error::zip)?.replace('\\', "/");
        if !comic_entry_wanted(&name) {
            continue;
        }
        let base = name.rsplit('/').next().unwrap_or(&name);
        if base.eq_ignore_ascii_case("comicinfo.xml") {
            comic_info = Some(name);
        } else if is_cbz_image(&name) {
            if names.len() >= MAX_SPINE_ITEMS {
                return Err(Error::limit_exceeded("comic page count"));
            }
            // `read_resource` が読まない大きすぎる項目は、合計に入れない。
            if entry.size() <= MAX_RESOURCE_BYTES {
                declared_total = declared_total.saturating_add(entry.size());
            }
            if declared_total > MAX_TOTAL_IMAGE_BYTES as u64 {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            names.push(name);
        }
    }
    let comic_info = comic_info.and_then(|name| read_entry(&mut zip, &name).ok());
    let mut entries = Vec::new();
    // 申告を信用しないので、実際に読んだ量でも合計を数え、超えたらその場でやめる。
    let mut total = 0usize;
    for name in names {
        if let Some(bytes) = read_resource(&mut zip, &name) {
            total = total.saturating_add(bytes.len());
            if total > MAX_TOTAL_IMAGE_BYTES {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            entries.push((name, bytes));
        }
    }
    comic_book(path, "application/x-cbz", entries, comic_info)
}

/// Open a CB7 (comic 7z) with sevenz-rust2 (Apache-2.0, pure
/// Rust; LZMA/LZMA2/Copy coders). Same page assembly and caps
/// as CBZ. Declared entry sizes are not trusted: each entry is
/// read through a bounded reader and the running total is
/// capped. Encrypted archives error out (no password support).
#[cfg(not(feature = "cb7"))]
pub(crate) fn open_cb7(_path: &Path) -> Result<Book> {
    Err(Error::unsupported("cb7 (feature `cb7` is disabled)"))
}

#[cfg(feature = "cb7")]
pub(crate) fn open_cb7(path: &Path) -> Result<Book> {
    use std::io::Read as _;
    // 辞書（LZMA2）・モデル（PPMd）の確保量を、ヘッダーが申告した値のまま
    // 受けると 4 GiB ほどを確保しようとする。上限を渡して、確保の前に断る。
    let file = std::fs::File::open(path)?;
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
        file,
        sevenz_rust2::Password::empty(),
        MAX_CB7_DECODER_MEMORY_KIB,
    )
    .map_err(|e| match e {
        sevenz_rust2::Error::MaxMemLimited { .. } => Error::limit_exceeded("cb7 decoder memory"),
        _ => Error::unsupported("cb7 archive"),
    })?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut comic_info: Option<String> = None;
    let mut total = 0usize;
    let mut count = 0usize;
    let mut failure: Option<Error> = None;
    let result = reader.for_each_entries(|entry, data| {
        count += 1;
        if count > MAX_ZIP_ENTRIES {
            failure = Some(Error::limit_exceeded("cb7 entry count"));
            return Ok(false);
        }
        let name = entry.name.replace('\\', "/");
        if entry.is_directory || !comic_entry_wanted(&name) {
            return Ok(true);
        }
        let base = name.rsplit('/').next().unwrap_or(&name);
        let is_info = base.eq_ignore_ascii_case("comicinfo.xml");
        if !is_info && !is_cbz_image(&name) {
            return Ok(true);
        }
        if entries.len() > MAX_SPINE_ITEMS {
            failure = Some(Error::limit_exceeded("comic page count"));
            return Ok(false);
        }
        // 1 項目で読める量は、合計の残りまで。
        let cap = if is_info {
            4 * 1024 * 1024
        } else {
            MAX_TOTAL_IMAGE_BYTES.saturating_sub(total)
        };
        let mut bytes = Vec::new();
        std::io::Read::take(&mut *data, cap as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > cap {
            failure = Some(Error::limit_exceeded("cb7 entry bytes"));
            return Ok(false);
        }
        total = total.saturating_add(bytes.len());
        if total > MAX_TOTAL_IMAGE_BYTES + 4 * 1024 * 1024 {
            failure = Some(Error::limit_exceeded("total image bytes"));
            return Ok(false);
        }
        if is_info {
            comic_info = Some(String::from_utf8_lossy(&bytes).into_owned());
        } else {
            entries.push((name, bytes));
        }
        Ok(true)
    });
    if let Some(err) = failure {
        return Err(err);
    }
    result.map_err(|_| Error::unsupported("cb7 archive"))?;
    comic_book(path, "application/x-cb7", entries, comic_info)
}

pub fn open(path: &Path) -> Result<Book> {
    open_with_options(path, &OpenOptions::default())
}

/// Open a book choosing a rendition (multiple renditions).
/// The default is the first rootfile in container.xml.
pub fn open_with_options(path: &Path, options: &OpenOptions) -> Result<Book> {
    crate::book::guard(|| open_with_options_unguarded(path, options))
}

fn open_with_options_unguarded(path: &Path, options: &OpenOptions) -> Result<Book> {
    #[cfg(test)]
    fault::check("open");
    // Aozora-format plain text is dispatched by extension; a
    // broken .epub still errors as a zip, never as text.
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("text"))
    {
        return crate::aozora::open_aozora(path);
    }
    if path.file_name().is_some_and(|n| {
        n.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".warc.gz")
    }) {
        return crate::formats::open_warc(path);
    }
    if path.file_name().is_some_and(|n| {
        let name = n.to_string_lossy().to_ascii_lowercase();
        name.ends_with(".cbt.gz") || name.ends_with(".tar.gz")
    }) {
        return crate::formats::open_cbt(path);
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
    {
        return open_cbz(path);
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cb7") || e.eq_ignore_ascii_case("7z"))
    {
        return open_cb7(path);
    }
    // Single HTML / Markdown / FB2, dispatched by extension.
    match path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm" | "xhtml") => return crate::formats::open_html(path),
        Some("mhtml" | "mht") => return crate::formats::open_mhtml(path),
        Some("warc") => return crate::formats::open_warc(path),
        Some("md" | "markdown") => return crate::formats::open_markdown(path),
        Some("fb2") => return crate::formats::open_fb2(path),
        Some("mobi" | "azw" | "azw3" | "prc") => return crate::mobi::open_mobi(path),
        Some("pdb") => return crate::formats::open_pdb(path),
        Some("pdf") => return crate::pdf::open_pdf(path),
        Some("djvu" | "djv") => {
            // DjVu は、解析器の保守の状況から対応を外した。
            // 壊れた zip として失敗させず、対応していない形式として返す。
            return Err(Error::unsupported("djvu format"));
        }
        Some("cbr" | "rar") => {
            // CBR（RAR の漫画）は、解析器の保守の状況と上限の問題から対応を外した。
            return Err(Error::unsupported("cbr format"));
        }
        Some("rtf") => return crate::documents::open_rtf(path),
        Some("docx") => return crate::documents::open_docx(path),
        Some("odt") => return crate::documents::open_odt(path),
        Some("xps" | "oxps") => return crate::documents::open_xps(path),
        Some("chm") => {
            // Microsoft Compiled HTML Help: ITSF container with
            // LZX-compressed HTML. The MIT-labelled libchm has
            // unclear provenance (formerly vendored LGPL chmlib
            // C sources), so CHM is reported unsupported
            // explicitly; see docs/epub-coverage.md.
            return Err(Error::unsupported("chm format"));
        }
        Some("lit") => {
            // Microsoft Reader LIT: not supported by policy.
            // Reported unsupported explicitly instead of
            // failing as a broken zip.
            return Err(Error::unsupported("lit format"));
        }
        Some("kfx" | "azw8" | "kfx-zip") => return crate::kfx::open_kfx(path),
        Some("cbt" | "tar") => return crate::formats::open_cbt(path),
        Some("fbz") => return crate::formats::open_fbz(path),
        Some("webpub") => return crate::formats::open_webpub(path),
        Some("rst") => {
            return crate::formats::open_markup(path, crate::formats::MarkupKind::RestructuredText)
        }
        Some("org") => return crate::formats::open_markup(path, crate::formats::MarkupKind::Org),
        Some("adoc" | "asciidoc") => {
            return crate::formats::open_markup(path, crate::formats::MarkupKind::AsciiDoc)
        }
        Some("tex" | "latex") => {
            return crate::formats::open_markup(path, crate::formats::MarkupKind::Tex)
        }
        Some("iba") => {
            // iBooks Author project: proprietary index.xml
            // layout document, not a reading format. The
            // exported .ibooks package is EPUB-shaped and opens
            // through the EPUB path below.
            return Err(Error::unsupported("iba format"));
        }
        Some("azw4" | "azw1" | "tpz" | "topaz" | "acsm" | "lrf" | "cba" | "cbc") => {
            // DRM wrappers / proprietary containers with no
            // DRM-free reading path in this core.
            return Err(Error::unsupported("drm or proprietary ebook format"));
        }
        Some("zip") => {
            // An EPUB renamed .zip still opens as EPUB; anything
            // else follows the plain-ZIP rules in formats.rs (the
            // same discrimination as Hayate Reader's).
            let is_epub = std::fs::File::open(path)
                .and_then(|f| zip::ZipArchive::new(f).map_err(std::io::Error::other))
                .map(|mut z| z.by_name("META-INF/container.xml").is_ok())
                .unwrap_or(false);
            if !is_epub {
                return crate::formats::open_zip_book(path);
            }
        }
        _ => {}
    }
    let file = std::fs::File::open(path)?;
    open_epub_archive(file, options)
}

/// Open an EPUB held in memory, with the same checks as a file.
pub fn open_epub_bytes(bytes: &[u8], options: &OpenOptions) -> Result<Book> {
    crate::book::guard(|| open_epub_archive(std::io::Cursor::new(bytes), options))
}

/// The EPUB reader proper: the same for a file and for bytes in memory.
fn open_epub_archive<R: Read + Seek>(source: R, options: &OpenOptions) -> Result<Book> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }

    // container.xml -> renditions -> selected OPF path
    let container = read_entry(&mut zip, "META-INF/container.xml")?;
    let mut renditions = parse_container(&container);
    if renditions.is_empty() {
        return Err(Error::missing("rootfile"));
    }
    enrich_renditions(&mut zip, &mut renditions);
    let selected_rendition = select_rendition(&renditions, options)?;
    renditions[selected_rendition].selected = true;
    let opf_path = renditions[selected_rendition].package_href.clone();
    let opf = read_entry(&mut zip, &opf_path)?;

    // OPF: manifest, spine, title, progression direction
    let mut reader = quick_xml::Reader::from_str(&opf);
    let mut manifest = Manifest::default();
    // (idref, linear, itemref properties)
    let mut spine: Vec<(String, bool, String)> = Vec::new();
    let mut spine_toc: Option<String> = None;
    // CFI step of the spine element among package children.
    let mut spine_cfi_step = 6usize;
    let mut package_depth = 0usize;
    let mut package_children = 0usize;
    let mut title = String::new();
    let mut metadata = Metadata::default();
    let mut cover_id: Option<String> = None;
    let mut fixed_layout = false;
    let mut vertical = false;
    let mut page_progression = PageProgressionDirection::Ltr;
    let mut rendition = Rendition::default();
    let mut guide_raw: Vec<(String, String, String)> = Vec::new();
    let mut unique_identifier_id: Option<String> = None;
    let mut identifiers: Vec<(Option<String>, String)> = Vec::new();
    let mut overlay_durations: HashMap<String, u64> = HashMap::new();
    // Element whose text is being captured, plus its `property`
    // attribute for <meta property="rendition:layout"> and its
    // `id` for dc:identifier selection.
    // (element, property, id, opf:role, opf:file-as)
    #[allow(clippy::type_complexity)]
    let mut capture: Option<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = None;
    // Refining role/file-as metas, applied after the parse.
    let mut refinements: Vec<(String, String, String)> = Vec::new();
    loop {
        let event = reader.read_event().map_err(Error::xml)?;
        let is_empty = matches!(event, quick_xml::events::Event::Empty(_));
        match event {
            quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) => {
                // Track direct package children so the CFI spine
                // step is right even with extra package elements.
                if e.name().as_ref() == "package" {
                    package_depth = 1;
                } else if package_depth == 1 {
                    package_children += 1;
                    if e.name().as_ref() == "spine" {
                        spine_cfi_step = package_children * 2;
                    }
                    if !is_empty {
                        package_depth = 2;
                    }
                } else if package_depth > 1 && !is_empty {
                    package_depth += 1;
                }
                match e.name().as_ref() {
                    "package" => {
                        unique_identifier_id = attr(&e, "unique-identifier");
                    }
                    "reference" => {
                        if guide_raw.len() < MAX_TOC_ENTRIES {
                            if let Some(href) = attr(&e, "href") {
                                guide_raw.push((
                                    attr(&e, "type").unwrap_or_default(),
                                    attr(&e, "title").unwrap_or_default(),
                                    decode_entities(&href),
                                ));
                            }
                        }
                    }
                    "item" => {
                        if manifest.len() >= MAX_MANIFEST_ITEMS {
                            return Err(Error::limit_exceeded("manifest item count"));
                        }
                        if let (Some(id), Some(href)) = (attr(&e, "id"), attr(&e, "href")) {
                            manifest.insert(
                                id,
                                ManifestItem {
                                    href: decode_entities(&href),
                                    media: attr(&e, "media-type").unwrap_or_default(),
                                    properties: attr(&e, "properties").unwrap_or_default(),
                                    fallback: attr(&e, "fallback"),
                                    media_overlay: attr(&e, "media-overlay"),
                                },
                            );
                        }
                    }
                    "itemref" => {
                        let itemref_properties = attr(&e, "properties").unwrap_or_default();
                        {
                            for prop in itemref_properties.split_whitespace() {
                                match prop {
                                    "rendition:layout-pre-paginated" => {
                                        fixed_layout = true;
                                        rendition
                                            .layout
                                            .get_or_insert_with(|| "pre-paginated".to_string());
                                    }
                                    _ => {
                                        if let Some(v) = prop.strip_prefix("rendition:orientation-")
                                        {
                                            rendition
                                                .orientation
                                                .get_or_insert_with(|| v.to_string());
                                        } else if let Some(v) =
                                            prop.strip_prefix("rendition:spread-")
                                        {
                                            rendition.spread.get_or_insert_with(|| v.to_string());
                                        } else if let Some(v) = prop.strip_prefix("rendition:flow-")
                                        {
                                            rendition.flow.get_or_insert_with(|| v.to_string());
                                        }
                                    }
                                }
                            }
                        }
                        if spine.len() >= MAX_SPINE_ITEMS {
                            return Err(Error::limit_exceeded("spine item count"));
                        }
                        if let Some(idref) = attr(&e, "idref") {
                            let linear = attr(&e, "linear").as_deref() != Some("no");
                            spine.push((idref, linear, itemref_properties));
                        }
                    }
                    "spine" => {
                        match attr(&e, "page-progression-direction").as_deref() {
                            Some("rtl") => {
                                vertical = true;
                                page_progression = PageProgressionDirection::Rtl;
                            }
                            Some("ltr") => {
                                page_progression = PageProgressionDirection::Ltr;
                            }
                            _ => {}
                        }
                        spine_toc = attr(&e, "toc");
                    }
                    "meta" => {
                        if attr(&e, "name").as_deref() == Some("cover") {
                            cover_id = attr(&e, "content");
                        }
                        if let Some(prop) = attr(&e, "property") {
                            let refines =
                                attr(&e, "refines").map(|r| r.trim_start_matches('#').to_string());
                            capture = Some(("meta".to_string(), Some(prop), refines, None, None));
                        }
                    }
                    name if name.starts_with("dc:") => {
                        capture = Some((
                            name.to_string(),
                            None,
                            attr(&e, "id"),
                            attr(&e, "opf:role"),
                            attr(&e, "opf:file-as"),
                        ));
                    }
                    _ => {}
                }
            }
            quick_xml::events::Event::Text(t) => {
                if let Some((name, prop, elem_id, elem_role, elem_file_as)) = &capture {
                    let mut value = decode_entities(&t).trim().to_string();
                    truncate_to_char_boundary(&mut value, MAX_METADATA_VALUE_BYTES);
                    if !value.is_empty() {
                        match (name.as_str(), prop.as_deref()) {
                            ("dc:title", _) => {
                                if metadata.titles.len() < MAX_METADATA_VALUES {
                                    metadata.titles.push(value.clone());
                                }
                                if title.is_empty() {
                                    title = value;
                                }
                            }
                            ("dc:creator", _) => {
                                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                                if metadata.creators.len() < MAX_METADATA_VALUES {
                                    metadata.creators.push(value.clone());
                                    metadata.creator_details.push(Creator {
                                        name: value,
                                        role: elem_role.as_deref().and_then(normalize_role),
                                        file_as: elem_file_as.clone(),
                                        id: elem_id.clone(),
                                    });
                                }
                            }
                            ("dc:language", _) => {
                                if metadata.languages.len() < MAX_METADATA_VALUES {
                                    metadata.languages.push(value.clone());
                                }
                                metadata.language.get_or_insert(value);
                            }
                            ("dc:identifier", _) => {
                                if identifiers.len() < MAX_METADATA_VALUES {
                                    identifiers.push((elem_id.clone(), value.clone()));
                                }
                                if metadata.identifiers.len() < MAX_METADATA_VALUES {
                                    metadata.identifiers.push(value.clone());
                                }
                                metadata.identifier.get_or_insert(value);
                            }
                            ("dc:subject", _) => {
                                if metadata.subjects.len() < MAX_METADATA_VALUES {
                                    metadata.subjects.push(value)
                                }
                            }
                            ("dc:contributor", _) => {
                                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                                if metadata.contributors.len() < MAX_METADATA_VALUES {
                                    metadata.contributors.push(value.clone());
                                    metadata.contributor_details.push(Creator {
                                        name: value,
                                        role: elem_role.as_deref().and_then(normalize_role),
                                        file_as: elem_file_as.clone(),
                                        id: elem_id.clone(),
                                    });
                                }
                            }
                            ("dc:type", _) => {
                                metadata.dc_type.get_or_insert(value);
                            }
                            ("dc:format", _) => {
                                metadata.format.get_or_insert(value);
                            }
                            ("dc:source", _) => {
                                metadata.source.get_or_insert(value);
                            }
                            ("dc:relation", _) => {
                                metadata.relation.get_or_insert(value);
                            }
                            ("dc:coverage", _) => {
                                metadata.coverage.get_or_insert(value);
                            }
                            ("dc:rights", _) => {
                                metadata.rights.get_or_insert(value);
                            }
                            ("dc:publisher", _) => {
                                metadata.publisher.get_or_insert(value);
                            }
                            ("dc:description", _) => {
                                metadata.description.get_or_insert(value);
                            }
                            ("dc:date", _) => {
                                metadata.date.get_or_insert(value);
                            }
                            ("meta", Some("rendition:layout")) => {
                                if value == "pre-paginated" {
                                    fixed_layout = true;
                                }
                                rendition.layout.get_or_insert(value);
                            }
                            ("meta", Some("rendition:orientation")) => {
                                rendition.orientation.get_or_insert(value);
                            }
                            ("meta", Some("rendition:spread")) => {
                                rendition.spread.get_or_insert(value);
                            }
                            ("meta", Some("rendition:flow")) => {
                                rendition.flow.get_or_insert(value);
                            }
                            ("meta", Some("media:duration")) => {
                                if let (Some(id), Some(ms)) =
                                    (elem_id.clone(), parse_clock_ms(&value))
                                {
                                    overlay_durations.insert(id, ms);
                                }
                            }
                            ("meta", Some("schema:accessMode")) => {
                                push_capped(&mut metadata.accessibility.access_modes, value);
                            }
                            ("meta", Some("schema:accessModeSufficient")) => {
                                if metadata.accessibility.access_mode_sufficient.len()
                                    < MAX_METADATA_VALUES
                                {
                                    metadata.accessibility.access_mode_sufficient.push(
                                        value
                                            .split(',')
                                            .map(|v| v.trim().to_string())
                                            .filter(|v| !v.is_empty())
                                            .collect(),
                                    );
                                }
                            }
                            ("meta", Some("schema:accessibilityFeature")) => {
                                push_capped(&mut metadata.accessibility.features, value);
                            }
                            ("meta", Some("schema:accessibilityHazard")) => {
                                push_capped(&mut metadata.accessibility.hazards, value);
                            }
                            ("meta", Some("schema:accessibilitySummary")) => {
                                metadata.accessibility.summary.get_or_insert(value);
                            }
                            ("meta", Some("dcterms:conformsTo")) => {
                                push_capped(&mut metadata.accessibility.conforms_to, value);
                            }
                            ("meta", Some("a11y:certifiedBy")) => {
                                metadata.accessibility.certified_by.get_or_insert(value);
                            }
                            ("meta", Some("a11y:certifierCredential")) => {
                                metadata
                                    .accessibility
                                    .certifier_credential
                                    .get_or_insert(value);
                            }
                            ("meta", Some("a11y:certifierReport")) => {
                                metadata.accessibility.certifier_report.get_or_insert(value);
                            }
                            ("meta", Some("rendition:viewport"))
                                if rendition.viewport.is_none() =>
                            {
                                rendition.viewport = parse_viewport(&value);
                            }
                            ("meta", Some(prop @ ("role" | "file-as"))) => {
                                if let Some(target) = elem_id {
                                    if refinements.len() < MAX_METADATA_VALUES {
                                        refinements.push((target.clone(), prop.to_string(), value));
                                    }
                                }
                            }
                            ("meta", Some(prop)) => match prop {
                                "dcterms:modified" => {
                                    metadata.modified.get_or_insert(value);
                                }
                                "belongs-to-collection" => {
                                    metadata.series.get_or_insert(value);
                                }
                                "group-position" => {
                                    metadata.series_index.get_or_insert(value);
                                }
                                _ => {
                                    if metadata.meta_properties.len() < MAX_METADATA_VALUES {
                                        metadata.meta_properties.push((prop.to_string(), value));
                                    }
                                }
                            },
                            _ => {}
                        }
                    }
                }
            }
            quick_xml::events::Event::End(e) => {
                package_depth = package_depth.saturating_sub(1);
                if capture
                    .as_ref()
                    .map(|(name, _, _, _, _)| name.as_str() == e.name().as_ref())
                    .unwrap_or(false)
                {
                    capture = None;
                }
            }
            quick_xml::events::Event::Eof => break,
            _ => {}
        }
    }

    // An itemref whose idref names no manifest item is not part of the
    // reading order: Hayate Reader drops it before numbering the spine, and
    // `spine_index` (and so the chapter numbers and CFI steps built on it)
    // must count the same items.
    spine.retain(|(idref, _, _)| manifest.contains_key(idref));

    for (target, prop, value) in refinements {
        for creator in metadata
            .creator_details
            .iter_mut()
            .chain(metadata.contributor_details.iter_mut())
        {
            if creator.id.as_deref() == Some(target.as_str()) {
                match prop.as_str() {
                    // A refining role wins over opf:role, the
                    // last one wins, and a value that is not a
                    // role code removes the role.
                    "role" => creator.role = normalize_role(&value),
                    _ => creator.file_as = Some(value.clone()),
                }
            }
        }
    }

    // Unique identifier for font deobfuscation: the dc:identifier
    // named by package/@unique-identifier, else the first one.
    let unique_id: Option<String> = unique_identifier_id
        .as_ref()
        .and_then(|id| {
            identifiers
                .iter()
                .find(|(elem_id, _)| elem_id.as_deref() == Some(id.as_str()))
                .map(|(_, value)| value.clone())
        })
        .or_else(|| identifiers.first().map(|(_, value)| value.clone()));
    let obfuscated = read_entry(&mut zip, "META-INF/encryption.xml")
        .map(|xml| parse_encryption(&xml, &opf_path))
        .unwrap_or_default();

    // Collect CSS text; scan it for writing-mode. manifest に書かれた順に
    // 集める（CSS は後に書いたものが勝つので、順が表示を決める）。
    let css_hrefs: Vec<String> = manifest
        .values()
        .map(|item| effective_item(&manifest, item))
        .filter(|item| item.media == "text/css")
        .map(|item| resolve(&opf_path, &item.href))
        .collect();
    let mut css_all = String::new();
    let mut css_files: Vec<(String, String)> = Vec::new();
    let mut seen_css: std::collections::HashSet<String> = Default::default();
    for href in css_hrefs {
        if !seen_css.insert(href.clone()) {
            continue;
        }
        if let Ok(css) = read_entry(&mut zip, &href) {
            if css_all.len() + css.len() > MAX_TOTAL_CSS_BYTES {
                return Err(Error::limit_exceeded("total CSS size"));
            }
            let squashed: String = css.chars().filter(|c| !c.is_whitespace()).collect();
            if squashed.contains("writing-mode:vertical")
                || squashed.contains("-epub-writing-mode:vertical")
            {
                vertical = true;
            }
            css_all.push_str(&css);
            css_all.push('\n');
            css_files.push((href, css));
        }
    }

    // Collect font resources.
    let mut fonts: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_font_bytes = 0usize;
    for item in manifest.values() {
        let item = effective_item(&manifest, item);
        let m = item.media.as_str();
        if m.starts_with("font/")
            || m.starts_with("application/font")
            || m.starts_with("application/x-font")
            || m == "application/vnd.ms-opentype"
        {
            let full = resolve(&opf_path, &item.href);
            if fonts.contains_key(&full) {
                continue;
            }
            if let Some(mut buf) = read_resource(&mut zip, &full) {
                total_font_bytes += buf.len();
                if total_font_bytes > MAX_TOTAL_FONT_BYTES {
                    return Err(Error::limit_exceeded("total font size"));
                }
                if let (Some(algo), Some(uid)) = (obfuscated.get(&full), unique_id.as_deref()) {
                    deobfuscate_font(&mut buf, *algo, uid);
                }
                fonts.insert(full, buf);
            }
        }
    }

    // Collect image resources.
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    for item in manifest.values() {
        let item = effective_item(&manifest, item);
        if item.media.starts_with("image/") {
            let full = resolve(&opf_path, &item.href);
            if images.contains_key(&full) {
                continue;
            }
            if let Some(buf) = read_resource(&mut zip, &full) {
                total_image_bytes += buf.len();
                if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                    return Err(Error::limit_exceeded("total image size"));
                }
                images.insert(full, buf);
            }
        }
    }

    let mut chapters = Vec::new();
    let mut total_chapter_bytes = 0usize;
    for entry in spine_chapter_entries(
        &opf_path,
        &manifest,
        spine
            .iter()
            .map(|(idref, linear, _properties)| (idref.as_str(), *linear)),
    ) {
        if chapters.len() >= MAX_CHAPTERS {
            return Err(Error::limit_exceeded("chapter count"));
        }
        if let Ok(xhtml) = read_entry(&mut zip, &entry.href) {
            total_chapter_bytes += xhtml.len();
            if total_chapter_bytes > MAX_TOTAL_CHAPTER_BYTES {
                return Err(Error::limit_exceeded("total chapter size"));
            }
            let semantic_types = scan_epub_types(&xhtml);
            chapters.push(Chapter {
                href: entry.href,
                xhtml,
                semantic_types,
                linear: entry.linear,
                spine_index: entry.spine_index,
                idref: Some(entry.idref),
            });
        }
    }

    // Per-chapter stylesheets: linked sheets and <style>
    // elements in document order, internal @import expanded.
    // A chapter that declares none falls back to the book-wide
    // CSS (None). Sheets pulled in here join css_files so
    // @font-face resolution sees them too.
    let mut chapter_css: Vec<Option<String>> = Vec::with_capacity(chapters.len());
    {
        let mut raw_cache: HashMap<String, Option<String>> = css_files
            .iter()
            .map(|(href, css)| (href.clone(), Some(css.clone())))
            .collect();
        // 章が読む CSS の合計（異なるファイルごとに 1 回数える）と、章ごとにつないだ
        // CSS の合計。どちらも上限を超えたら、それ以降の章は本全体の CSS だけで組む。
        let mut linked_css_bytes = 0usize;
        let mut chapter_css_bytes = 0usize;
        for chapter in &chapters {
            let refs = chapter_style_refs(&chapter.xhtml);
            if refs.is_empty() || chapter_css_bytes >= MAX_TOTAL_CHAPTER_CSS_BYTES {
                chapter_css.push(None);
                continue;
            }
            let mut joined = String::new();
            for style_ref in refs {
                let (css_text, base_href, media) = match style_ref {
                    ChapterStyleRef::Inline(css) => (css, chapter.href.clone(), None),
                    ChapterStyleRef::Link { href, media } => {
                        if href.contains("://") {
                            continue;
                        }
                        let full = resolve(&chapter.href, &href);
                        let text = load_linked_sheet(
                            &mut zip,
                            &mut raw_cache,
                            &mut css_files,
                            &mut linked_css_bytes,
                            &full,
                        );
                        match text {
                            Some(css) => (css, full, media),
                            None => continue,
                        }
                    }
                };
                let mut load = |href: &str| -> Option<String> {
                    load_linked_sheet(
                        &mut zip,
                        &mut raw_cache,
                        &mut css_files,
                        &mut linked_css_bytes,
                        href,
                    )
                };
                let mut visited = vec![base_href.clone()];
                let expanded =
                    expand_css_imports(&css_text, &base_href, 0, &mut visited, &mut load);
                match media {
                    Some(media) if !media.trim().is_empty() => {
                        joined.push_str(&format!("@media {} {{\n{}\n}}\n", media.trim(), expanded));
                    }
                    _ => {
                        joined.push_str(&expanded);
                        joined.push('\n');
                    }
                }
                if joined.len() > MAX_TOTAL_CSS_BYTES {
                    truncate_to_char_boundary(&mut joined, MAX_TOTAL_CSS_BYTES);
                    break;
                }
            }
            let squashed: String = joined.chars().filter(|c| !c.is_whitespace()).collect();
            if squashed.contains("writing-mode:vertical")
                || squashed.contains("-epub-writing-mode:vertical")
            {
                vertical = true;
            }
            // 章ごとの写しは章の数だけ持つので、合計が上限を超える章は持たない。
            if chapter_css_bytes.saturating_add(joined.len()) > MAX_TOTAL_CHAPTER_CSS_BYTES {
                chapter_css.push(None);
                continue;
            }
            chapter_css_bytes += joined.len();
            chapter_css.push(Some(joined));
        }
    }

    let cover = manifest.cover_item(cover_id.as_deref()).map(|item| {
        let item = cover_effective_item(&manifest, item);
        Cover {
            href: resolve(&opf_path, &item.href),
            media_type: item.media.clone(),
        }
    });

    let (toc, landmarks, page_list) = load_toc(
        &mut zip,
        &opf_path,
        &manifest,
        spine_toc.as_deref(),
        &chapters,
    );
    let guide = resolve_guide(guide_raw, &opf_path, &chapters);
    let media_overlays = load_media_overlays(
        &mut zip,
        &opf_path,
        &manifest,
        &chapters,
        &overlay_durations,
    );

    // Fixed-layout pages: dimensions + page image per spine
    // item, for hosts that show pre-paginated books as images.
    let fixed_layout_pages: Vec<FixedLayoutPage> = if fixed_layout {
        let media_by_href: HashMap<String, String> = manifest
            .values()
            .map(|item| {
                let item = effective_item(&manifest, item);
                (resolve(&opf_path, &item.href), item.media.clone())
            })
            .collect();
        spine
            .iter()
            .enumerate()
            .filter_map(|(spine_index, (idref, linear, properties))| {
                let item = effective_item(&manifest, manifest.get(idref)?);
                let href = resolve(&opf_path, &item.href);
                let chapter_index = chapters.iter().position(|c| c.spine_index == spine_index);
                let page_spread = properties.split_whitespace().find_map(|prop| match prop {
                    "page-spread-left" | "rendition:page-spread-left" => Some(PageSpreadSide::Left),
                    "page-spread-right" | "rendition:page-spread-right" => {
                        Some(PageSpreadSide::Right)
                    }
                    "page-spread-center" | "rendition:page-spread-center" => {
                        Some(PageSpreadSide::Center)
                    }
                    _ => None,
                });
                let image_href = if item.media.starts_with("image/") {
                    Some(href.clone())
                } else {
                    chapter_index.and_then(|ci| first_page_image_href(&chapters[ci].xhtml, &href))
                };
                let image = image_href.map(|image_href| {
                    let dims = images
                        .get(&image_href)
                        .and_then(|bytes| image_dimensions(bytes));
                    FixedLayoutImage {
                        media_type: media_by_href.get(&image_href).cloned().unwrap_or_default(),
                        width: dims.map(|d| d.0),
                        height: dims.map(|d| d.1),
                        href: image_href,
                    }
                });
                let declared = chapter_index
                    .and_then(|ci| xhtml_page_size(&chapters[ci].xhtml))
                    .or(rendition.viewport)
                    .or_else(|| {
                        image
                            .as_ref()
                            .and_then(|img| Some((img.width?, img.height?)))
                    });
                Some(FixedLayoutPage {
                    spine_index,
                    chapter_index,
                    href,
                    idref: Some(idref.clone()),
                    linear: *linear,
                    width: declared.map(|d| d.0),
                    height: declared.map(|d| d.1),
                    image,
                    page_spread,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    // Publication identifier from META-INF/metadata.xml fills
    // in when the package document declares none.
    if metadata.identifier.is_none() {
        if let Ok(xml) = read_entry(&mut zip, "META-INF/metadata.xml") {
            let mut reader = quick_xml::Reader::from_str(&xml);
            let mut in_identifier = false;
            loop {
                match reader.read_event() {
                    Ok(quick_xml::events::Event::Start(e)) => {
                        in_identifier = e.name().as_ref().ends_with("identifier");
                    }
                    Ok(quick_xml::events::Event::Text(t)) if in_identifier => {
                        let value = decode_entities(&t).trim().to_string();
                        if !value.is_empty() && value.len() <= MAX_METADATA_VALUE_BYTES {
                            metadata.identifier = Some(value);
                            break;
                        }
                    }
                    Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                    _ => {}
                }
            }
        }
    }

    let mut content_features: Vec<String> = manifest
        .values()
        .flat_map(|item| item.properties.split_whitespace().map(str::to_string))
        .collect();
    content_features.sort();
    content_features.dedup();
    Ok(Book {
        title,
        chapters,
        vertical,
        page_progression,
        css: css_all,
        css_files,
        chapter_css,
        fonts,
        images: shared_images(images),
        toc,
        metadata,
        cover,
        fixed_layout,
        landmarks,
        page_list,
        guide,
        rendition,
        media_overlays,
        spine_cfi_step,
        fixed_layout_pages,
        renditions,
        selected_rendition,
        unknown_annotations: Vec::new(),
        content_features,
    })
}

#[derive(Clone)]
pub(crate) struct ManifestItem {
    pub(crate) href: String,
    pub(crate) media: String,
    pub(crate) properties: String,
    pub(crate) fallback: Option<String>,
    pub(crate) media_overlay: Option<String>,
}

/// OPF の manifest。項目を id で引けて、`values()` は
/// manifest に書かれた順（文書の順）に回る。
///
/// `HashMap` で持つと並びが実行ごとに変わり、CSS を集める順（後に書いた
/// ものが勝つ）や、同じ性質の項目が複数あるときにどれを選ぶかが実行ごとに
/// 変わる。同じ id が 2 回書かれたときは、項目の中身は後のもので置き換え、
/// 位置は最初に書かれた所のままにする（`get` が返す中身は `HashMap` のときと同じ）。
#[derive(Default)]
pub(crate) struct Manifest {
    /// 書かれた順の項目。
    items: Vec<ManifestItem>,
    /// id から `items` の位置への索引。id の文字列はここだけに持つ。
    index: HashMap<String, usize>,
}

impl Manifest {
    /// 異なる id の数。
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// 項目を足す。同じ id があれば、位置を保ったまま中身を置き換える。
    pub(crate) fn insert(&mut self, id: String, item: ManifestItem) {
        match self.index.get(&id) {
            Some(&position) => self.items[position] = item,
            None => {
                self.index.insert(id, self.items.len());
                self.items.push(item);
            }
        }
    }

    pub(crate) fn get(&self, id: &str) -> Option<&ManifestItem> {
        self.index.get(id).map(|&position| &self.items[position])
    }

    pub(crate) fn contains_key(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }

    /// 表紙の項目。`cover-image` を持つ項目のうち書かれた順の最初のもの。
    /// 無ければ、`<meta name="cover" content="id">` が指す項目。
    /// `epub::open` と `lazy::epub_info` が同じ規則で選ぶための入口。
    pub(crate) fn cover_item(&self, cover_meta_id: Option<&str>) -> Option<&ManifestItem> {
        self.values()
            .find(|item| {
                item.properties
                    .split_whitespace()
                    .any(|p| p == "cover-image")
            })
            .or_else(|| cover_meta_id.and_then(|id| self.get(id)))
    }

    /// 目次の文書（`nav` を持つ項目のうち書かれた順の最初のもの）。
    pub(crate) fn nav_item(&self) -> Option<&ManifestItem> {
        self.values()
            .find(|item| item.properties.split_whitespace().any(|p| p == "nav"))
    }

    /// 書かれた順の項目。
    pub(crate) fn values(&self) -> impl Iterator<Item = &ManifestItem> {
        self.items.iter()
    }
}

impl std::ops::Index<&str> for Manifest {
    type Output = ManifestItem;

    fn index(&self, id: &str) -> &ManifestItem {
        // 呼ぶ側は `contains_key` で確かめてから引く（`HashMap` の添字と同じ約束）。
        &self.items[self.index[id]]
    }
}

/// One spine item that is a chapter.
pub(crate) struct SpineChapterEntry {
    /// Archive path of the chapter document.
    pub(crate) href: String,
    pub(crate) idref: String,
    pub(crate) linear: bool,
    /// Position in the spine without the `itemref`s that name no manifest
    /// item (see [`Chapter::spine_index`]).
    pub(crate) spine_index: usize,
}

/// The chapters of a spine, with the rules both [`open`] and the lazy
/// opening share: an `itemref` that names no manifest item is not part of
/// the reading order and is not counted in `spine_index`; the item's
/// fallback chain picks the document actually read; XHTML, DTBook, legacy
/// HTML and SVG documents are chapters, other items (raster images, ...)
/// are not.
pub(crate) fn spine_chapter_entries<'a>(
    opf_path: &str,
    manifest: &Manifest,
    spine: impl Iterator<Item = (&'a str, bool)>,
) -> Vec<SpineChapterEntry> {
    let mut out = Vec::new();
    let known = spine.filter(|(idref, _)| manifest.contains_key(idref));
    for (spine_index, (idref, linear)) in known.enumerate() {
        let item = effective_item(manifest, &manifest[idref]);
        if matches!(
            item.media.as_str(),
            "application/xhtml+xml"
                | "application/x-dtbook+xml"
                | "text/html"
                | "text/x-oeb1-document"
                // An SVG document in the spine is a chapter of its own
                // (Hayate Reader reads it as one); its `<svg>` becomes
                // one inline image.
                | "image/svg+xml"
        ) {
            out.push(SpineChapterEntry {
                href: resolve(opf_path, &item.href),
                idref: idref.to_string(),
                linear,
                spine_index,
            });
        }
    }
    out
}

/// Media types this core can consume directly. Manifest items of
/// other types are followed through their `fallback` chain.
fn media_supported(media: &str) -> bool {
    matches!(
        media,
        "application/xhtml+xml"
            | "application/x-dtbook+xml"
            | "text/html"
            | "text/x-oeb1-document"
            | "text/css"
            | "application/x-dtbncx+xml"
            | "application/smil+xml"
            | "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/svg+xml"
    ) || media.starts_with("font/")
        || media.starts_with("application/font")
        || media.starts_with("application/x-font")
        || media == "application/vnd.ms-opentype"
}

/// 項目から `fallback` をたどった鎖（先頭は項目自身）。たどるのは最大 16 回で、
/// 循環と、manifest に無い id で止まる。
fn fallback_chain<'a>(manifest: &'a Manifest, item: &'a ManifestItem) -> Vec<&'a ManifestItem> {
    let mut chain: Vec<&ManifestItem> = vec![item];
    let mut seen: Vec<&str> = Vec::new();
    let mut current = item;
    for _ in 0..16 {
        let Some(next_id) = current.fallback.as_deref() else {
            break;
        };
        if seen.contains(&next_id) {
            break;
        }
        seen.push(next_id);
        match manifest.get(next_id) {
            Some(next) => {
                chain.push(next);
                current = next;
            }
            None => break,
        }
    }
    chain
}

/// Follow a manifest item's fallback chain to the first item
/// whose media type is supported. Cycle-safe, depth-capped.
pub(crate) fn effective_item<'a>(
    manifest: &'a Manifest,
    item: &'a ManifestItem,
) -> &'a ManifestItem {
    // Walk the fallback chain once, collecting candidates.
    let chain = fallback_chain(manifest, item);
    // XHTML is richer than DTBook/OEB text: when a DTBook (or
    // legacy HTML) item falls back to XHTML, prefer the XHTML.
    if item.media != "application/xhtml+xml" {
        if let Some(xhtml) = chain
            .iter()
            .find(|candidate| candidate.media == "application/xhtml+xml")
        {
            return xhtml;
        }
    }
    chain
        .into_iter()
        .find(|candidate| media_supported(&candidate.media))
        .unwrap_or(item)
}

/// 表紙の項目の、実際に使う項目。表紙は画像そのものが目的なので、
/// `effective_item` の「XHTML の代替を優先する」規則（spine の文書向け）は当てず、
/// 項目自身から `fallback` をたどって最初の対応する画像を返す。
/// 鎖に画像が無ければ `effective_item` と同じ項目を返す。
pub(crate) fn cover_effective_item<'a>(
    manifest: &'a Manifest,
    item: &'a ManifestItem,
) -> &'a ManifestItem {
    fallback_chain(manifest, item)
        .into_iter()
        .find(|candidate| {
            matches!(
                candidate.media.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml"
            )
        })
        .unwrap_or_else(|| effective_item(manifest, item))
}

/// Parse `rendition:viewport` content (`width=1200, height=1600`).
fn parse_viewport(value: &str) -> Option<(u32, u32)> {
    let mut width = None;
    let mut height = None;
    for part in value.split(',') {
        let (k, v) = part.split_once('=')?;
        match k.trim() {
            "width" => width = v.trim().parse().ok(),
            "height" => height = v.trim().parse().ok(),
            _ => {}
        }
    }
    Some((width?, height?))
}

/// SHA-1 (FIPS 180-1), implemented locally to avoid a new
/// dependency for one 20-byte key derivation.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// Font obfuscation algorithms from META-INF/encryption.xml.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Obfuscation {
    /// IDPF: XOR first 1040 bytes with SHA-1(unique identifier).
    Idfp,
    /// Adobe: XOR first 1024 bytes with the UUID bytes.
    Adobe,
}

/// Parse META-INF/encryption.xml into archive-path -> algorithm.
/// Only font obfuscation algorithms are recognised; real DRM
/// encryption is left untouched (and will fail to load as a font).
fn parse_encryption(xml: &str, opf_path: &str) -> HashMap<String, Obfuscation> {
    let mut map = HashMap::new();
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut algorithm: Option<Obfuscation> = None;
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                let name = e.name();
                let local = name.as_ref().rsplit(':').next().unwrap_or("");
                match local {
                    "EncryptionMethod" => {
                        algorithm = match attr(&e, "Algorithm").as_deref() {
                            Some("http://www.idpf.org/2008/embedding") => Some(Obfuscation::Idfp),
                            Some("http://ns.adobe.com/pdf/enc#RC") => Some(Obfuscation::Adobe),
                            _ => None,
                        };
                    }
                    "CipherReference" => {
                        if let (Some(algo), Some(uri)) = (algorithm, attr(&e, "URI")) {
                            let uri = decode_entities(&uri);
                            map.insert(resolve(opf_path, &uri), algo);
                            map.insert(normalize_str(&percent_decode(&uri)), algo);
                        }
                    }
                    "EncryptedData" => algorithm = None,
                    _ => {}
                }
                if map.len() > MAX_MANIFEST_ITEMS {
                    break;
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

/// Undo font obfuscation in place, per EPUB 3.3 § Font
/// Obfuscation. `unique_id` is the package unique identifier.
fn deobfuscate_font(bytes: &mut [u8], algo: Obfuscation, unique_id: &str) {
    let (key, count): (Vec<u8>, usize) = match algo {
        Obfuscation::Idfp => {
            let uid: String = unique_id.chars().filter(|c| !c.is_whitespace()).collect();
            (sha1(uid.as_bytes()).to_vec(), 1040)
        }
        Obfuscation::Adobe => {
            let cleaned: String = unique_id
                .trim()
                .strip_prefix("urn:uuid:")
                .or_else(|| unique_id.trim().strip_prefix("URN:UUID:"))
                .unwrap_or(unique_id.trim())
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .collect();
            if !cleaned.len().is_multiple_of(2) || !cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
                return;
            }
            let key: Vec<u8> = (0..cleaned.len())
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&cleaned[i..i + 2], 16).ok())
                .collect();
            if key.is_empty() {
                return;
            }
            (key, 1024)
        }
    };
    for (i, byte) in bytes.iter_mut().take(count).enumerate() {
        *byte ^= key[i % key.len()];
    }
}

/// Load the table of contents (EPUB 3 nav first, NCX fallback),
/// plus landmarks and page-list from the nav document.
fn load_toc<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
    spine_toc: Option<&str>,
    chapters: &[Chapter],
) -> (Vec<TocEntry>, Vec<TocEntry>, Vec<TocEntry>) {
    let mut raw: Vec<(String, String, usize, Option<String>)> = Vec::new();
    let mut landmarks_raw: Vec<(String, String, usize, Option<String>)> = Vec::new();
    let mut page_list_raw: Vec<(String, String, usize, Option<String>)> = Vec::new();
    let mut base_path = String::new();
    let mut nav_base = String::new();

    if let Some(item) = manifest.nav_item() {
        let item = effective_item(manifest, item);
        base_path = resolve(opf_path, &item.href);
        nav_base = base_path.clone();
        if let Ok(nav) = read_entry(zip, &base_path) {
            raw = parse_nav(&nav);
            landmarks_raw = parse_nav_typed(&nav, "landmarks");
            page_list_raw = parse_nav_typed(&nav, "page-list");
        }
    }
    if raw.is_empty() {
        let ncx_item = spine_toc.and_then(|id| manifest.get(id)).or_else(|| {
            manifest
                .values()
                .find(|i| i.media == "application/x-dtbncx+xml")
        });
        if let Some(item) = ncx_item {
            let item = effective_item(manifest, item);
            base_path = resolve(opf_path, &item.href);
            if let Ok(ncx) = read_entry(zip, &base_path) {
                raw = parse_ncx(&ncx);
            }
        }
    }

    (
        resolve_entries(raw, &base_path, chapters),
        resolve_entries(landmarks_raw, &nav_base, chapters),
        resolve_entries(page_list_raw, &nav_base, chapters),
    )
}

/// Table-of-contents entries for a converter that builds its own
/// chapters (Aozora text): raw (label, `href#fragment`, depth, type)
/// tuples resolved against `chapters` with fragment char offsets.
pub(crate) fn resolve_toc_entries(
    raw: Vec<(String, String, usize, Option<String>)>,
    chapters: &[Chapter],
) -> Vec<TocEntry> {
    resolve_entries(raw, "", chapters)
}

/// Resolve raw (label, href, level) entries against chapters,
/// computing fragment char offsets.
fn resolve_entries(
    mut raw: Vec<(String, String, usize, Option<String>)>,
    base_path: &str,
    chapters: &[Chapter],
) -> Vec<TocEntry> {
    raw.truncate(MAX_TOC_ENTRIES);
    // Anchor offsets per chapter, computed lazily only for chapters the
    // entries actually point into with a fragment.
    let mut anchors_cache: HashMap<usize, HashMap<String, usize>> = HashMap::new();
    raw.into_iter()
        .map(|(label, href, level, epub_type)| {
            let (path_part, fragment) = match href.split_once('#') {
                Some((p, f)) => (p.to_string(), Some(percent_decode(f))),
                None => (href.clone(), None),
            };
            let resolved = match url_scheme(&path_part) {
                // Allowed external schemes pass through raw;
                // dangerous ones (javascript:, file:, data:, ...)
                // are dropped to an empty href.
                Some(scheme) if scheme_allowed(&scheme) => path_part,
                Some(_) => String::new(),
                None if path_part.is_empty() => base_path.to_string(),
                None => resolve(base_path, &path_part),
            };
            let chapter_index = chapters.iter().position(|c| c.href == resolved);
            let char_offset = match (chapter_index, &fragment) {
                (Some(ci), Some(frag)) => anchors_cache
                    .entry(ci)
                    .or_insert_with(|| {
                        // 行き先に要るのは id の文字位置だけなので、本文や意味情報を作らない軽い解析を使う。
                        parse_chapter_anchors(&chapters[ci].xhtml, &chapters[ci].href)
                    })
                    .get(frag)
                    .copied(),
                (Some(_), None) => Some(0),
                _ => None,
            };
            TocEntry {
                label,
                href: resolved,
                fragment,
                level,
                chapter_index,
                char_offset: char_offset.map(CharOffset),
                epub_type,
            }
        })
        .collect()
}

/// Resolve EPUB 2 guide references against chapters.
fn resolve_guide(
    raw: Vec<(String, String, String)>,
    opf_path: &str,
    chapters: &[Chapter],
) -> Vec<GuideEntry> {
    raw.into_iter()
        .map(|(kind, title, href)| {
            let entries = resolve_entries(vec![(title.clone(), href, 0, None)], opf_path, chapters);
            let entry = entries.into_iter().next();
            GuideEntry {
                kind,
                title,
                href: entry.as_ref().map(|e| e.href.clone()).unwrap_or_default(),
                fragment: entry.as_ref().and_then(|e| e.fragment.clone()),
                chapter_index: entry.as_ref().and_then(|e| e.chapter_index),
                char_offset: entry.and_then(|e| e.char_offset),
            }
        })
        .collect()
}

/// Parse a SMIL clock value (`1:02:03.5`, `02:03.5`, `12.5s`,
/// `500ms`, `2min`, `1h`) into milliseconds.
fn parse_clock_ms(value: &str) -> Option<u64> {
    let v = value.trim();
    if let Some(n) = v.strip_suffix("ms") {
        return n.trim().parse::<f64>().ok().map(|n| n.max(0.0) as u64);
    }
    if let Some(n) = v.strip_suffix("min") {
        return n
            .trim()
            .parse::<f64>()
            .ok()
            .map(|n| (n.max(0.0) * 60_000.0) as u64);
    }
    if let Some(n) = v.strip_suffix('s') {
        return n
            .trim()
            .parse::<f64>()
            .ok()
            .map(|n| (n.max(0.0) * 1000.0) as u64);
    }
    if let Some(n) = v.strip_suffix('h') {
        return n
            .trim()
            .parse::<f64>()
            .ok()
            .map(|n| (n.max(0.0) * 3_600_000.0) as u64);
    }
    let parts: Vec<&str> = v.split(':').collect();
    let secs: f64 = match parts.len() {
        1 => parts[0].parse().ok()?,
        2 => parts[0].parse::<f64>().ok()? * 60.0 + parts[1].parse::<f64>().ok()?,
        3 => {
            parts[0].parse::<f64>().ok()? * 3600.0
                + parts[1].parse::<f64>().ok()? * 60.0
                + parts[2].parse::<f64>().ok()?
        }
        _ => return None,
    };
    if secs.is_finite() && secs >= 0.0 {
        Some((secs * 1000.0) as u64)
    } else {
        None
    }
}

/// Load media overlays: for each manifest item with a
/// `media-overlay` attribute, parse the SMIL document's clips.
/// Playback is the host application's job.
fn load_media_overlays<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
    chapters: &[Chapter],
    durations: &HashMap<String, u64>,
) -> Vec<MediaOverlay> {
    const MAX_OVERLAYS: usize = 1_000;
    const MAX_CLIPS: usize = 100_000;
    let mut overlays = Vec::new();
    // 決まった順: 本文の href の順。同じ href の項目は manifest に書かれた順
    // （`sort_by` は安定なので、`values()` の順が保たれる）。
    let mut items: Vec<&ManifestItem> = manifest
        .values()
        .filter(|i| i.media_overlay.is_some())
        .collect();
    items.sort_by(|a, b| a.href.cmp(&b.href));
    for item in items {
        if overlays.len() >= MAX_OVERLAYS {
            break;
        }
        let Some(smil_item) = item.media_overlay.as_ref().and_then(|id| manifest.get(id)) else {
            continue;
        };
        let smil_item = effective_item(manifest, smil_item);
        let smil_href = resolve(opf_path, &smil_item.href);
        let Ok(smil) = read_entry(zip, &smil_href) else {
            continue;
        };
        let content_href = resolve(opf_path, &effective_item(manifest, item).href);
        let chapter_index = chapters.iter().position(|c| c.href == content_href);
        // クリップの行き先に要るのは id の文字位置だけなので、軽い解析を使う。
        let anchors =
            chapter_index.map(|ci| parse_chapter_anchors(&chapters[ci].xhtml, &chapters[ci].href));
        let mut clips = Vec::new();
        let mut reader = quick_xml::Reader::from_str(&smil);
        let mut text_src: Option<String> = None;
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                    let name = e.name();
                    let local = name.as_ref().rsplit(':').next().unwrap_or("");
                    match local {
                        "text" => text_src = attr(&e, "src").map(|s| decode_entities(&s)),
                        "audio" => {
                            if clips.len() >= MAX_CLIPS {
                                break;
                            }
                            let fragment = text_src
                                .as_deref()
                                .and_then(|s| s.split_once('#'))
                                .map(|(_, f)| percent_decode(f));
                            let char_offset = match (&anchors, &fragment) {
                                (Some(map), Some(frag)) => map.get(frag).copied(),
                                _ => None,
                            };
                            clips.push(OverlayClip {
                                fragment,
                                char_offset: char_offset.map(CharOffset),
                                audio_href: attr(&e, "src")
                                    .map(|s| resolve(&smil_href, &decode_entities(&s)))
                                    .unwrap_or_default(),
                                clip_begin_ms: attr(&e, "clipBegin")
                                    .and_then(|v| parse_clock_ms(&v))
                                    .unwrap_or(0),
                                clip_end_ms: attr(&e, "clipEnd").and_then(|v| parse_clock_ms(&v)),
                            });
                        }
                        _ => {}
                    }
                }
                Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        overlays.push(MediaOverlay {
            chapter_index,
            smil_href,
            duration_ms: item
                .media_overlay
                .as_ref()
                .and_then(|id| durations.get(id).copied()),
            clips,
        });
    }
    overlays
}

/// One stylesheet reference inside a content document, in
/// document order.
enum ChapterStyleRef {
    Link { href: String, media: Option<String> },
    Inline(String),
}

/// Stylesheets a chapter declares for itself: `<link
/// rel="stylesheet">` (alternate sheets are not applied) and
/// `<style>` elements, in document order.
fn chapter_style_refs(xhtml: &str) -> Vec<ChapterStyleRef> {
    let mut refs = Vec::new();
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else { break };
        let tag = &tail[1..gt];
        let name = tag_local_name(tag);
        let closing = tag.starts_with('/');
        rest = &tail[gt + 1..];
        if closing {
            continue;
        }
        match name.as_str() {
            "link" => {
                let rel = tag_attr(tag, "rel")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let rels: Vec<&str> = rel.split_whitespace().collect();
                if rels.contains(&"stylesheet") && !rels.contains(&"alternate") {
                    if let Some(href) = tag_attr(tag, "href") {
                        if refs.len() < 64 {
                            refs.push(ChapterStyleRef::Link {
                                href: decode_entities(&href),
                                media: tag_attr(tag, "media"),
                            });
                        }
                    }
                }
            }
            "style" => {
                // 閉じるタグが無ければ、残りはすべて CSS の本文で、後ろにタグは無い。
                // 以前は `rest` を進めずに次の `<style` を探したので、閉じない `<style` の
                // 繰り返しで探す量が二次になった。
                let Some(end) = find_ascii_ci(rest, "</style") else {
                    break;
                };
                let mut css = rest[..end].trim().to_string();
                if let Some(inner) = css
                    .strip_prefix("<![CDATA[")
                    .and_then(|c| c.strip_suffix("]]>"))
                {
                    css = inner.to_string();
                }
                if refs.len() < 64 && css.len() <= MAX_ENTRY_BYTES as usize {
                    refs.push(ChapterStyleRef::Inline(css));
                }
                rest = &rest[end..];
            }
            _ => {}
        }
    }
    refs
}

/// Expand internal `@import` statements in a stylesheet.
/// External imports are dropped (no network); cycles and
/// depth are capped; a media query on the import wraps the
/// expanded sheet in `@media`. `load` fetches a sheet by
/// archive path.
fn expand_css_imports(
    css: &str,
    base_href: &str,
    depth: usize,
    visited: &mut Vec<String>,
    load: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    if depth > 8 || !css.contains("@import") {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(pos) = rest.find("@import") {
        out.push_str(&rest[..pos]);
        let stmt = &rest[pos..];
        let Some(semi) = stmt.find(';') else {
            out.push_str(stmt);
            return out;
        };
        let statement = &stmt[..semi];
        rest = &stmt[semi + 1..];
        // Target: url(...) or a quoted string.
        let target = extract_css_url(statement).or_else(|| {
            let q = statement.find(['"', '\''])?;
            let quote = statement.as_bytes()[q] as char;
            let tail = &statement[q + 1..];
            let end = tail.find(quote)?;
            Some(tail[..end].to_string())
        });
        let Some(target) = target else { continue };
        if target.contains("://") || target.starts_with("data:") {
            continue;
        }
        let href = resolve(base_href, &target);
        if visited.contains(&href) {
            continue;
        }
        let Some(sheet) = load(&href) else { continue };
        visited.push(href.clone());
        let expanded = expand_css_imports(&sheet, &href, depth + 1, visited, load);
        visited.pop();
        // Trailing conditions: drop `layer [name]` and
        // `supports(...)`; what remains is a media query.
        let after = statement
            .split_once(')')
            .map(|(_, a)| a)
            .unwrap_or("")
            .trim();
        let mut media = after.to_string();
        if let Some(stripped) = media.strip_prefix("layer") {
            media = stripped
                .trim()
                .split_once(char::is_whitespace)
                .map(|(_, m)| m.trim().to_string())
                .unwrap_or_default();
        }
        if media.is_empty() {
            out.push_str(&expanded);
        } else {
            out.push_str(&format!("@media {media} {{\n{expanded}\n}}"));
        }
        out.push('\n');
        if out.len() > MAX_TOTAL_CSS_BYTES {
            break;
        }
    }
    out.push_str(rest);
    out
}

fn extract_css_url(statement: &str) -> Option<String> {
    let start = statement.find("url(")? + 4;
    let rest = &statement[start..];
    let end = rest.find(')')?;
    let url = rest[..end].trim().trim_matches(['"', '\'']);
    if url.is_empty() {
        None
    } else {
        Some(url.to_string())
    }
}

/// Parse an EPUB 3 nav document: the `epub:type="toc"` nav (or the
/// first nav), nested `ol`/`li`/`a`. Returns (label, href, level).
fn parse_nav(xhtml: &str) -> Vec<(String, String, usize, Option<String>)> {
    // Pick the toc nav region when several navs exist.
    let region = nav_region(xhtml).unwrap_or(xhtml);
    parse_nav_entries(region)
}

fn parse_nav_entries(region: &str) -> Vec<(String, String, usize, Option<String>)> {
    let mut entries = Vec::new();
    let mut ol_depth = 0usize;
    let mut link: Option<(String, String, Option<String>)> = None; // (href, label, epub:type)
    let mut rest = region;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if let Some((_, label, _)) = &mut link {
            label.push_str(&decode_entities(text));
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            "ol" | "ul" => {
                if closing {
                    ol_depth = ol_depth.saturating_sub(1);
                } else if !tag.ends_with('/') {
                    ol_depth += 1;
                }
            }
            "a" => {
                if closing {
                    if let Some((href, label, epub_type)) = link.take() {
                        let label = collapse_ws(&label);
                        if !href.is_empty() && !label.is_empty() && entries.len() < MAX_TOC_ENTRIES
                        {
                            entries.push((label, href, ol_depth.saturating_sub(1), epub_type));
                        }
                    }
                } else if let Some(href) = tag_attr(tag, "href") {
                    link = Some((
                        decode_entities(&href),
                        String::new(),
                        tag_attr(tag, "epub:type"),
                    ));
                }
            }
            _ => {}
        }
    }
    entries
}

/// Slice out the `<nav epub:type="toc">...</nav>` region if present.
fn nav_region(xhtml: &str) -> Option<&str> {
    nav_region_typed(xhtml, "toc").or_else(|| {
        // Fall back to the first nav of any type.
        let start = xhtml.find("<nav")?;
        let end = xhtml[start..]
            .find("</nav>")
            .map(|e| start + e + "</nav>".len())
            .unwrap_or(xhtml.len());
        Some(&xhtml[start..end])
    })
}

/// Slice out the nav region whose `epub:type` contains `kind`
/// (`toc`, `landmarks`, `page-list`).
fn nav_region_typed<'a>(xhtml: &'a str, kind: &str) -> Option<&'a str> {
    let mut search_from = 0;
    while let Some(pos) = xhtml[search_from..].find("<nav") {
        let start = search_from + pos;
        let Some(gt) = xhtml[start..].find('>') else {
            break;
        };
        let open_tag = &xhtml[start..start + gt];
        let end = xhtml[start..]
            .find("</nav>")
            .map(|e| start + e + "</nav>".len())
            .unwrap_or(xhtml.len());
        if tag_attr(open_tag, "epub:type")
            .map(|t| t.split_whitespace().any(|x| x == kind))
            .unwrap_or(false)
        {
            return Some(&xhtml[start..end]);
        }
        search_from = end;
    }
    None
}

/// Parse a typed nav (`landmarks` / `page-list`); empty when the
/// nav document has no such section.
fn parse_nav_typed(xhtml: &str, kind: &str) -> Vec<(String, String, usize, Option<String>)> {
    match nav_region_typed(xhtml, kind) {
        Some(region) => parse_nav_entries(region),
        None => Vec::new(),
    }
}

/// Parse an EPUB 2 NCX: nested `navPoint` under `navMap`.
fn parse_ncx(ncx: &str) -> Vec<(String, String, usize, Option<String>)> {
    // Stack of open navPoints: (open sequence, label, href, level).
    // Entries close child-first, so sort by open sequence at the end
    // to restore document order.
    let mut stack: Vec<(usize, Option<String>, Option<String>, usize)> = Vec::new();
    let mut done: Vec<(usize, String, String, usize)> = Vec::new();
    let mut seq = 0usize;
    let mut in_text = false;
    let mut rest = ncx;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if in_text {
            if let Some((_, label, _, _)) = stack.last_mut() {
                let decoded = decode_entities(text);
                match label {
                    Some(l) => l.push_str(&decoded),
                    None => *label = Some(decoded),
                }
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            "navpoint" => {
                if closing {
                    if let Some((seq, label, href, level)) = stack.pop() {
                        if let (Some(label), Some(href)) = (label, href) {
                            let label = collapse_ws(&label);
                            if !label.is_empty() && !href.is_empty() {
                                done.push((seq, label, href, level));
                            }
                        }
                    }
                } else if !tag.ends_with('/') && stack.len() < MAX_ELEMENT_DEPTH {
                    let level = stack.len();
                    stack.push((seq, None, None, level));
                    seq += 1;
                }
            }
            "text" => in_text = !closing,
            "content" if !closing => {
                if let (Some(src), Some((_, _, href, _))) = (tag_attr(tag, "src"), stack.last_mut())
                {
                    *href = Some(decode_entities(&src));
                }
            }
            _ => {}
        }
    }
    done.sort_by_key(|(seq, _, _, _)| *seq);
    done.into_iter()
        .map(|(_, label, href, level)| (label, href, level, None))
        .collect()
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn find_ascii_ci_matches_the_lowercased_search() {
        for hay in [
            "x</STYLE>y",
            "あ</Style",
            "</style",
            "a",
            "",
            "<//style</sTyle",
        ] {
            assert_eq!(
                super::find_ascii_ci(hay, "</style"),
                hay.to_ascii_lowercase().find("</style"),
                "{hay}"
            );
        }
    }

    #[test]
    fn truncate_to_char_boundary_never_splits_a_char() {
        for max in 0..12 {
            let mut s = "aあい𠮷".to_string();
            super::truncate_to_char_boundary(&mut s, max);
            assert!(s.len() <= max, "{max}");
            assert!("aあい𠮷".starts_with(&s));
        }
        let mut short = "abc".to_string();
        super::truncate_to_char_boundary(&mut short, 10);
        assert_eq!(short, "abc");
    }

    #[test]
    fn percent_decode_survives_multibyte_after_the_sign() {
        assert_eq!(super::percent_decode("a%aé"), "a%aé");
        assert_eq!(super::percent_decode("%é9"), "%é9");
        assert_eq!(super::percent_decode("x%e3%81%82"), "xあ");
        assert_eq!(crate::formats::percent_decode("a%aé"), "a%aé",);
    }

    #[test]
    fn container_attributes_over_the_cap_are_cut_at_a_char_boundary() {
        let label = "あ".repeat(2_000);
        let xml = format!(
            r#"<container><rootfiles><rootfile full-path="a.opf" media-type="x{label}" rendition:label="b{label}"/></rootfiles></container>"#
        );
        let renditions = super::parse_container(&xml);
        assert_eq!(renditions.len(), 1);
        assert!(renditions[0].media_type.len() <= 4096);
    }

    use super::*;

    #[test]
    fn nested_svg_captured_whole() {
        let xhtml = r#"<html><body><p>前</p><p><svg width="340" height="160"><rect width="10" height="10"/><svg x="10" y="10" width="70" height="44"><circle r="5"/><text>内</text></svg><text>外</text></svg></p><p>後</p></body></html>"#;
        let parsed = parse_chapter(xhtml, "OEBPS/chap1.xhtml");
        let svgs: Vec<&str> = parsed
            .blocks
            .iter()
            .flat_map(|b| b.inlines.iter())
            .filter_map(|i| match i {
                Inline::Svg { markup, .. } => Some(markup.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(svgs.len(), 1);
        assert!(
            svgs[0].contains("内") && svgs[0].contains("外"),
            "{}",
            svgs[0]
        );
        assert!(svgs[0].ends_with("</svg>"));
        // SVG text must not leak into the body plain text.
        assert_eq!(parsed.plain_text.replace('\n', ""), "前後");
    }

    #[test]
    fn parse_blocks_extracts_ruby_image_and_class() {
        let xhtml = r#"<html><head><title>t</title></head><body>
            <h1>見出し</h1>
            <p class="lead">本文<ruby>漢字<rt>かんじ</rt></ruby>と<span class="tcy">AB</span></p>
            <p><img src="img/a.png" alt="絵"/></p>
            </body></html>"#;
        let blocks = parse_blocks(xhtml, "OEBPS/chap1.xhtml");
        assert_eq!(blocks.len(), 3);
        assert!(blocks[0].is_heading());
        assert_eq!(blocks[1].class.as_deref(), Some("lead"));
        assert!(blocks[1]
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Ruby { .. })));
        assert!(blocks[1].inlines.iter().any(|i| matches!(
            i,
            Inline::Text { ctx, .. } if ctx.has_class("tcy")
        )));
        assert!(blocks[2]
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Image { src, .. } if src == "OEBPS/img/a.png")));
    }

    #[test]
    fn comment_containing_gt_does_not_leak_into_text() {
        // A `>` inside a comment must not end it: the rest of the
        // comment used to be read as body text.
        let xhtml = r#"<html><body><p>前<!--note </span> tag ">" and more-->後</p></body></html>"#;
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "前後");
    }

    #[test]
    fn comment_ends_like_the_html_tokenizer() {
        // `--!>` closes a comment, `<!-->` and `<!--->` are empty
        // comments, and an unclosed comment runs to the end.
        let xhtml = "<html><body><p>あ<!-- x > y --!>い<!-->う<!--->え</p><!-- お > か";
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "あいうえ");
        assert_eq!(html_comment_len("<!-- a -- b --> c"), Some(15));
        assert_eq!(html_comment_len("<!--- -->x"), Some(9));
        assert_eq!(html_comment_len("<!---->x"), Some(7));
        assert_eq!(html_comment_len("<!DOCTYPE html>"), None);
    }

    #[test]
    fn comment_start_inside_script_or_attribute_is_not_a_comment() {
        let xhtml = r#"<html><body><p title="<!--">あ</p><p>い</p></body></html>"#;
        assert_eq!(strip_html_comments(xhtml), xhtml);
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "あ\nい");
        // `script` and `style` text is raw: `<!--` there starts nothing.
        let raw =
            "<style>a<!--b</style><p>う</p><SCRIPT type=\"x\">if (a<!--b) {}</SCRIPT><p>え</p>";
        assert_eq!(strip_html_comments(raw), raw);
        assert_eq!(strip_html_comments("<p>お<!--x--></p>"), "<p>お</p>");
    }

    #[test]
    fn newline_right_after_pre_start_tag_is_dropped() {
        // As in a browser: only the first newline, and only right after
        // the start tag.
        let texts = |xhtml: &str| -> Vec<String> {
            parse_blocks(xhtml, "chap.xhtml")
                .iter()
                .flat_map(|b| b.inlines.iter())
                .filter_map(|i| match i {
                    Inline::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            texts("<html><body><pre>\nA\nB</pre></body></html>"),
            ["A\nB"]
        );
        assert_eq!(texts("<html><body><pre>\n\nA</pre></body></html>"), ["\nA"]);
        assert_eq!(
            texts("<html><body><pre><b>x</b>\nA</pre></body></html>"),
            ["x", "\nA"]
        );
        assert_eq!(texts("<html><body><p>\nA</p></body></html>"), ["\nA"]);
    }

    #[test]
    fn nested_ruby_keeps_readings_out_of_the_text() {
        // The Aozora Bunko converter nests `<ruby>` when readings follow one
        // another (aozora-wagahai: 実名《じつみょう》立町老梅《たちまちろうばい》).
        // The inner readings used to fall out of the ruby and into the text.
        let xhtml = "<html><body><p>前<ruby><ruby><ruby>天道<rt>てんどう</rt></ruby>実名<rt>じつみょう</rt></ruby>立町<rt>たちまち</rt></ruby>後</p></body></html>";
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "前天道実名立町後");
        let rubies: Vec<(&str, &str)> = parsed.blocks[0]
            .inlines
            .iter()
            .filter_map(|i| match i {
                Inline::Ruby { base, rt, .. } => Some((base.as_str(), rt.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            rubies,
            [
                ("天道", "てんどう"),
                ("実名", "じつみょう"),
                ("立町", "たちまち")
            ]
        );
        // Text of the outer ruby that comes before the inner one keeps its
        // place.
        let xhtml =
            "<html><body><p><ruby>あ<ruby>い<rt>i</rt></ruby>う<rt>x</rt></ruby></p></body></html>";
        assert_eq!(parse_chapter(xhtml, "chap.xhtml").plain_text, "あいう");
    }

    #[test]
    fn plain_text_and_anchors_exclude_ruby_readings() {
        let xhtml = r#"<html><body>
            <h1>見出し</h1>
            <p>本文<ruby>漢字<rt>かんじ</rt></ruby>です。</p>
            <p id="sea">海が見えた。</p>
            </body></html>"#;
        let parsed = parse_chapter(xhtml, "OEBPS/chap1.xhtml");
        assert_eq!(parsed.plain_text, "見出し\n本文漢字です。\n海が見えた。");
        assert_eq!(parsed.anchors.get("sea"), Some(&12));
        // Inline offsets index into plain_text by char.
        let ruby = parsed.blocks[1]
            .inlines
            .iter()
            .find(|i| matches!(i, Inline::Ruby { .. }))
            .unwrap();
        assert_eq!(ruby.char_offset(), 6);
        assert_eq!(ruby.char_len(), 2);
    }

    #[test]
    fn hr_adds_no_characters_and_its_anchor_is_where_the_text_after_it_starts() {
        let xhtml =
            "<html><body><p>前</p>\n<hr id=\"a\"/>\n<p id=\"b\">後</p><hr id=\"c\"/></body></html>";
        let parsed = parse_chapter(xhtml, "c.xhtml");
        assert_eq!(parsed.plain_text, "前\n後");
        // 罫線の前の字は 0、後ろの字は 2（段落の区切りの改行 1 つ分だけ）。
        assert_eq!(parsed.anchors.get("a"), Some(&2));
        assert_eq!(parsed.anchors.get("b"), Some(&2));
        // 後ろに本文が無い罫線は、本文の終わりを指す。
        assert_eq!(parsed.anchors.get("c"), Some(&3));
        let tags: Vec<&str> = parsed.blocks.iter().map(|b| b.tag.as_str()).collect();
        assert_eq!(tags, ["p", "hr", "p", "hr"]);
        let rule = &parsed.blocks[1];
        assert_eq!(rule.inlines.len(), 1);
        assert!(is_rule_mark(&rule.inlines[0]));
        assert_eq!(rule.inlines[0].char_len(), 0);
        assert_eq!(rule.path.last().map(|e| e.tag.as_str()), Some("hr"));
        assert_eq!(parse_chapter_anchors(xhtml, "c.xhtml"), parsed.anchors);
        // 段落の中の罫線は、段落を分けず、字も足さない。
        let inner = parse_chapter(
            "<html><body><p id=\"p\">前<hr id=\"h\"/>後</p></body></html>",
            "c.xhtml",
        );
        assert_eq!(inner.plain_text, "前後");
        assert_eq!(inner.anchors.get("h"), Some(&1));
        assert_eq!(inner.blocks.len(), 1);
    }

    #[test]
    fn switch_template_trigger_and_rtc_are_resolved() {
        let xhtml = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <p>前<epub:switch><epub:case required-namespace="http://www.w3.org/2002/07/owl#">OWL</epub:case><epub:default>既定</epub:default></epub:switch>後</p>
            <p><epub:switch><epub:case required-namespace="http://www.w3.org/1998/Math/MathML"><math><mi>x</mi></math></epub:case><epub:default>数式なし</epub:default></epub:switch></p>
            <template><p>雛形</p></template>
            <p><epub:trigger ref="a1" ev:event="click" action="play"/>本文<ruby><rb>漢</rb><rt>かん</rt><rtc>kan</rtc></ruby></p>
            <p><picture><source srcset="img/small.png 400w, img/large.png 1200w" type="image/png"/><img src="img/fallback.png" alt="絵"/></picture></p>
            <p><img srcset="img/a.png 1x, img/b.png 2x" alt=""/></p>
            </body></html>"#;
        let parsed = parse_chapter(xhtml, "OEBPS/chap1.xhtml");
        assert!(
            parsed.plain_text.contains("前既定後"),
            "{}",
            parsed.plain_text
        );
        assert!(!parsed.plain_text.contains("OWL"));
        assert!(!parsed.plain_text.contains("雛形"));
        assert!(!parsed.plain_text.contains("数式なし"));
        assert!(parsed.plain_text.contains('x'));
        assert!(!parsed.plain_text.contains("kan"), "{}", parsed.plain_text);
        let images: Vec<&str> = parsed
            .blocks
            .iter()
            .flat_map(|b| b.inlines.iter())
            .filter_map(|i| match i {
                Inline::Image { src, .. } => Some(src.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(images, ["OEBPS/img/large.png", "OEBPS/img/b.png"]);
    }

    #[test]
    fn mathml_text_keeps_structure_and_hides_phantom() {
        let text = mathml_to_text(
            "<math><msubsup><mi>x</mi><mi>i</mi><mn>2</mn></msubsup><mo>+</mo><mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr><mtr><mtd><mn>3</mn></mtd><mtd><mn>4</mn></mtd></mtr></mtable><mphantom><mi>ghost</mi></mphantom><mfenced open=\"[\" close=\"]\"><mi>y</mi></mfenced></math>",
        );
        assert_eq!(text, "x_i^2+[1,2;3,4;][y]");
    }

    #[test]
    fn parse_nav_toc_with_nesting() {
        let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <nav epub:type="landmarks"><ol><li><a href="chap1.xhtml">本文</a></li></ol></nav>
            <nav epub:type="toc"><ol>
            <li><a href="chap1.xhtml">第一章</a></li>
            <li><a href="chap2.xhtml">第二章</a><ol>
            <li><a href="chap2.xhtml#sea">海</a></li>
            </ol></li>
            </ol></nav>
            </body></html>"#;
        let entries = parse_nav(nav);
        assert_eq!(
            entries,
            vec![
                ("第一章".to_string(), "chap1.xhtml".to_string(), 0, None),
                ("第二章".to_string(), "chap2.xhtml".to_string(), 0, None),
                ("海".to_string(), "chap2.xhtml#sea".to_string(), 1, None),
            ]
        );
    }

    #[test]
    fn parse_ncx_toc_document_order() {
        let ncx = r#"<ncx><navMap>
            <navPoint id="n1"><navLabel><text>第一章</text></navLabel>
            <content src="chap1.xhtml"/></navPoint>
            <navPoint id="n2"><navLabel><text>第二章</text></navLabel>
            <content src="chap2.xhtml"/>
            <navPoint id="n3"><navLabel><text>海</text></navLabel>
            <content src="chap2.xhtml#sea"/></navPoint>
            </navPoint>
            </navMap></ncx>"#;
        let entries = parse_ncx(ncx);
        assert_eq!(
            entries,
            vec![
                ("第一章".to_string(), "chap1.xhtml".to_string(), 0, None),
                ("第二章".to_string(), "chap2.xhtml".to_string(), 0, None),
                ("海".to_string(), "chap2.xhtml#sea".to_string(), 1, None),
            ]
        );
    }
}

#[cfg(test)]
mod manifest_order_tests {
    use super::*;
    use std::io::Write;

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    /// manifest の項目を `items`（OPF にそのまま書く `<item>`）の順で書いた本を開く。
    fn open_with(name: &str, items: &[String], files: &[(String, String)]) -> Book {
        let opf = format!(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>順の本</dc:title></metadata>
<manifest>
<item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/>
{}
</manifest>
<spine><itemref idref="c"/></spine>
</package>"#,
            items.join("\n")
        );
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            let mut put = |file_name: &str, data: &str| {
                zip.start_file(file_name, opts).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            };
            put("META-INF/container.xml", CONTAINER);
            put("content.opf", &opf);
            put(
                "chap.xhtml",
                r#"<html><body><p class="x">表示の確認</p></body></html>"#,
            );
            for (file_name, data) in files {
                put(file_name, data);
            }
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        book
    }

    fn css_item(id: &str, href: &str) -> String {
        format!(r#"<item id="{id}" href="{href}" media-type="text/css"/>"#)
    }

    fn visible(book: &Book) -> bool {
        let mut engine = crate::Engine::new();
        let pages = engine
            .layout(book, &crate::LayoutSettings::default())
            .unwrap();
        let text: String = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                crate::DisplayItem::Glyph(g) if !g.annotation => Some(g.ch),
                _ => None,
            })
            .collect();
        text.contains("表示の確認")
    }

    #[test]
    fn manifest_iterates_in_written_order_and_keeps_first_position_of_a_repeated_id() {
        let item = |href: &str| ManifestItem {
            href: href.to_string(),
            media: String::new(),
            properties: String::new(),
            fallback: None,
            media_overlay: None,
        };
        let mut manifest = Manifest::default();
        let ids: Vec<String> = (0..200).map(|i| format!("id{}", (i * 37) % 200)).collect();
        for id in &ids {
            manifest.insert(id.clone(), item(&format!("{id}.css")));
        }
        manifest.insert(ids[3].clone(), item("replaced.css"));
        assert_eq!(manifest.len(), 200);
        let hrefs: Vec<&str> = manifest.values().map(|i| i.href.as_str()).collect();
        for (position, id) in ids.iter().enumerate() {
            let expected = if position == 3 {
                "replaced.css".to_string()
            } else {
                format!("{id}.css")
            };
            assert_eq!(hrefs[position], expected);
        }
        assert_eq!(manifest.get(&ids[3]).unwrap().href, "replaced.css");
        assert_eq!(manifest[ids[5].as_str()].href, format!("{}.css", ids[5]));
        assert!(manifest.contains_key("id0") && !manifest.contains_key("none"));
    }

    #[test]
    fn css_and_css_files_follow_the_manifest_order_not_a_hash_order() {
        // 並びを HashMap に頼っていると、項目の数が多いほど、どちらの本も
        // 書かれた順と一致する見込みは無い（30 個で 30! 分の 1）。
        let names: Vec<String> = (0..30)
            .map(|i| format!("css/s{:02}.css", (i * 7) % 30))
            .collect();
        let files: Vec<(String, String)> = names
            .iter()
            .map(|n| (n.clone(), format!("/* {n} */")))
            .collect();
        let forward: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, n)| css_item(&format!("s{i}"), n))
            .collect();
        let mut backward = forward.clone();
        backward.reverse();
        let mut backward_names = names.clone();
        backward_names.reverse();

        for (label, items, expected) in [
            ("forward", &forward, &names),
            ("backward", &backward, &backward_names),
        ] {
            let book = open_with(&format!("css-order-{label}.epub"), items, &files);
            let hrefs: Vec<&str> = book.css_files.iter().map(|(h, _)| h.as_str()).collect();
            let expected_hrefs: Vec<&str> = expected.iter().map(String::as_str).collect();
            assert_eq!(hrefs, expected_hrefs, "{label}: css_files の順");
            let joined: String = expected.iter().map(|n| format!("/* {n} */\n")).collect();
            assert_eq!(book.css, joined, "{label}: css の連結の順");
        }
    }

    #[test]
    fn the_stylesheet_written_later_in_the_manifest_wins() {
        let files = vec![
            ("a.css".to_string(), ".x{display:none}".to_string()),
            ("b.css".to_string(), ".x{display:block}".to_string()),
        ];
        // 字面の順（a, b）と id の順（b が先）を食い違わせ、manifest の順だけが効くようにする。
        let a_then_b = [css_item("z1", "a.css"), css_item("y1", "b.css")];
        let b_then_a = [css_item("y1", "b.css"), css_item("z1", "a.css")];
        let book = open_with("css-wins-ab.epub", &a_then_b, &files);
        assert!(visible(&book), "後の b.css（block）が勝つので見える");
        let book = open_with("css-wins-ba.epub", &b_then_a, &files);
        assert!(!visible(&book), "後の a.css（none）が勝つので見えない");
    }

    #[test]
    fn same_stylesheet_listed_twice_keeps_its_first_position() {
        let files = vec![
            ("a.css".to_string(), "/* a */".to_string()),
            ("b.css".to_string(), "/* b */".to_string()),
        ];
        let items = [
            css_item("a1", "a.css"),
            css_item("b1", "b.css"),
            css_item("a2", "a.css"),
        ];
        let book = open_with("css-twice.epub", &items, &files);
        let hrefs: Vec<&str> = book.css_files.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(hrefs, ["a.css", "b.css"]);
        assert_eq!(book.css, "/* a */\n/* b */\n");
    }

    #[test]
    fn first_cover_image_in_the_manifest_is_the_cover() {
        let png = |id: &str, href: &str| {
            format!(
                r#"<item id="{id}" href="{href}" media-type="image/png" properties="cover-image"/>"#
            )
        };
        let files = vec![
            ("one.png".to_string(), "1".to_string()),
            ("two.png".to_string(), "2".to_string()),
        ];
        let book = open_with(
            "cover-12.epub",
            &[png("k1", "one.png"), png("k2", "two.png")],
            &files,
        );
        assert_eq!(book.cover.unwrap().href, "one.png");
        let book = open_with(
            "cover-21.epub",
            &[png("k2", "two.png"), png("k1", "one.png")],
            &files,
        );
        assert_eq!(book.cover.unwrap().href, "two.png");
    }
}

#[cfg(test)]
mod open_error_tests {
    use super::*;
    use std::io::Write;

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn zip_with(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for (name, data) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        buf
    }

    #[test]
    fn cbz_pages_natural_order_and_comic_info() {
        // Minimal PNG header (dimensions only; bytes are not
        // decoded by the opener).
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&1200u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for name in ["page10.png", "page2.png", "__MACOSX/page1.png", "page1.png"] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(&png).unwrap();
            }
            zip.start_file("ComicInfo.xml", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(
                b"<ComicInfo><Series>Test Series</Series><Number>3</Number><Writer>Author A, Author B</Writer><LanguageISO>ja</LanguageISO><Manga>YesAndRightToLeft</Manga></ComicInfo>",
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let path = temp_file("comic.cbz", &buf);
        let book = open(&path).unwrap();
        assert_eq!(book.title, "Test Series 3");
        assert_eq!(book.metadata.creators, ["Author A", "Author B"]);
        assert_eq!(book.metadata.language.as_deref(), Some("ja"));
        assert_eq!(book.metadata.series.as_deref(), Some("Test Series"));
        assert_eq!(book.metadata.series_index.as_deref(), Some("3"));
        assert!(book.fixed_layout);
        assert!(book.vertical);
        let hrefs: Vec<&str> = book
            .fixed_layout_pages
            .iter()
            .map(|p| p.href.as_str())
            .collect();
        assert_eq!(hrefs, ["page1.png", "page2.png", "page10.png"]);
        assert_eq!(book.fixed_layout_pages[0].width, Some(800));
        assert_eq!(book.cover.as_ref().unwrap().href, "page1.png");
        assert!(book.cover_bytes().is_some());
    }

    #[cfg(feature = "cb7")]
    #[test]
    fn cb7_pages_and_comic_info() {
        // Self-generated fixture (py7zr): two PNG pages and a
        // ComicInfo.xml with a right-to-left declaration.
        let bytes = include_bytes!("../tests/fixtures/sample.cb7");
        let path = temp_file("comic.cb7", bytes);
        let book = open(&path).unwrap();
        assert_eq!(book.title, "自前CB7");
        assert!(book.fixed_layout);
        assert!(book.vertical);
        let hrefs: Vec<&str> = book
            .fixed_layout_pages
            .iter()
            .map(|p| p.href.as_str())
            .collect();
        assert_eq!(hrefs, ["001.png", "002.png"]);
        assert_eq!(book.fixed_layout_pages[0].width, Some(10));
        assert_eq!(book.cover.as_ref().unwrap().href, "001.png");
        // Garbage .cb7 errors, never panics.
        let bad = temp_file("bad.cb7", b"not a 7z archive at all");
        assert!(open(&bad).is_err());
    }

    #[cfg(not(feature = "cb7"))]
    #[test]
    fn cb7_without_the_feature_is_unsupported() {
        let bytes = include_bytes!("../tests/fixtures/sample.cb7");
        let path = temp_file("comic-off.cb7", bytes);
        let err = open(&path).unwrap_err();
        assert_eq!(err.kind(), crate::ErrorKind::Unsupported);
    }

    #[test]
    fn dropped_formats_are_unsupported_not_panic() {
        // 対応を外した形式は、拡張子の大小や中身（本物らしい先頭、壊れた中身、空）に
        // かかわらず「対応していない形式」の誤りで返り、落ちない。
        let rar5 = b"Rar!\x1a\x07\x01\x00garbage".to_vec();
        let rar4 = b"Rar!\x1a\x07\x00garbage".to_vec();
        let djvu = b"AT&TFORM\x00\x00\x00\x10DJVUgarbage".to_vec();
        let cases: [(&str, &[u8], &str); 8] = [
            ("dropped.cbr", &rar5, "cbr format"),
            ("dropped.CBR", &rar4, "cbr format"),
            ("dropped.rar", &rar5, "cbr format"),
            ("empty.cbr", b"", "cbr format"),
            ("dropped.djvu", &djvu, "djvu format"),
            ("dropped.DjVu", &djvu, "djvu format"),
            ("dropped.djv", &djvu, "djvu format"),
            ("empty.djvu", b"", "djvu format"),
        ];
        for (name, bytes, what) in cases {
            let path = temp_file(name, bytes);
            match open(&path) {
                Err(e) if e.kind() == crate::ErrorKind::Unsupported => {
                    assert_eq!(e.to_string(), format!("unsupported: {what}"), "{name}")
                }
                other => panic!("{name}: expected Unsupported({what}), got {other:?}"),
            }
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn broken_zip_is_error_not_panic() {
        let path = temp_file("broken.epub", b"this is not a zip file at all");
        assert!(open(&path).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_file_is_error() {
        assert!(open(Path::new("/nonexistent/book.epub")).is_err());
    }

    #[test]
    fn zip_without_container_is_error() {
        let path = temp_file("nocontainer.epub", &zip_with(&[("hello.txt", "hi")]));
        assert!(open(&path).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn container_pointing_at_missing_opf_is_error() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/missing.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let path = temp_file(
            "noopf.epub",
            &zip_with(&[("META-INF/container.xml", container)]),
        );
        assert!(open(&path).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn opf_without_spine_items_opens_empty() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>空の本</dc:title></metadata>
<manifest/><spine/>
</package>"#;
        let path = temp_file(
            "empty.epub",
            &zip_with(&[("META-INF/container.xml", container), ("content.opf", opf)]),
        );
        let book = open(&path).expect("empty book opens");
        assert_eq!(book.title, "空の本");
        assert!(book.chapters.is_empty());
        assert!(book.toc.is_empty());
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use std::io::Write;

    fn epub_with_opf(name: &str, opf: &str) -> std::path::PathBuf {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("META-INF/container.xml", opts).unwrap();
            zip.write_all(container.as_bytes()).unwrap();
            zip.start_file("content.opf", opts).unwrap();
            zip.write_all(opf.as_bytes()).unwrap();
            zip.start_file("chap1.xhtml", opts).unwrap();
            zip.write_all(b"<html><body><p>text</p></body></html>")
                .unwrap();
            zip.start_file("cover.png", opts).unwrap();
            zip.write_all(b"\x89PNG").unwrap();
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        path
    }

    #[test]
    fn metadata_cover_and_fixed_layout() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>固定の本</dc:title>
<dc:creator>著者一</dc:creator><dc:creator>著者二</dc:creator>
<dc:language>ja</dc:language>
<dc:identifier>urn:isbn:0000000000</dc:identifier>
<dc:publisher>出版社</dc:publisher>
<meta property="rendition:layout">pre-paginated</meta>
</metadata>
<manifest>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="cov" href="cover.png" media-type="image/png" properties="cover-image"/>
</manifest>
<spine><itemref idref="c"/></spine>
</package>"#;
        let path = epub_with_opf("fixed.epub", opf);
        let book = open(&path).expect("opens");
        assert!(book.fixed_layout);
        assert_eq!(book.metadata.creators, vec!["著者一", "著者二"]);
        assert_eq!(book.metadata.language.as_deref(), Some("ja"));
        assert_eq!(
            book.metadata.identifier.as_deref(),
            Some("urn:isbn:0000000000")
        );
        assert_eq!(
            book.cover.as_ref().map(|c| c.href.as_str()),
            Some("cover.png")
        );
        assert_eq!(book.cover_bytes().as_deref(), Some(b"\x89PNG".as_slice()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn itemref_without_manifest_item_is_not_counted_in_the_spine() {
        // Hayate Reader drops an itemref that names no manifest item before
        // it numbers the spine; the chapter after it keeps the same number.
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>幽霊の本</dc:title></metadata>
<manifest>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="cov" href="cover.png" media-type="image/png"/>
</manifest>
<spine><itemref idref="ghost"/><itemref idref="cov"/><itemref idref="ghost2"/><itemref idref="c"/></spine>
</package>"#;
        let path = epub_with_opf("ghost-itemref.epub", opf);
        let book = open(&path).expect("opens");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].spine_index, 1);
        assert_eq!(book.chapters[0].idref.as_deref(), Some("c"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn creator_roles_follow_shared_rule() {
        // Shared-format creators rule: opf:role, refining role
        // wins (last one, invalid removes), name whitespace
        // collapsed, display appends only trl/ill/edt.
        let opf = r##"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>役割の本</dc:title>
<dc:creator id="c1" opf:role="AUT" opf:file-as="Doe, John">John   Doe</dc:creator>
<dc:creator id="c2" opf:role="aut">神西清</dc:creator>
<meta refines="#c2" property="role">ill</meta>
<meta refines="#c2" property="role">TRL</meta>
<dc:creator id="c3" opf:role="edt">Sixth</dc:creator>
<meta refines="#c3" property="role">not a role!</meta>
<dc:contributor opf:role="pbl">Publisher Person</dc:contributor>
</metadata>
<manifest><item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine>
</package>"##;
        let path = epub_with_opf("roles.epub", opf);
        let book = open(&path).expect("opens");
        let details = &book.metadata.creator_details;
        assert_eq!(details.len(), 3);
        assert_eq!(details[0].name, "John Doe");
        assert_eq!(details[0].role.as_deref(), Some("aut"));
        assert_eq!(details[0].file_as.as_deref(), Some("Doe, John"));
        assert_eq!(details[1].role.as_deref(), Some("trl"));
        assert_eq!(details[2].role, None);
        assert_eq!(
            book.metadata.contributor_details[0].role.as_deref(),
            Some("pbl")
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn epub2_cover_meta_and_itemref_fixed_layout() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>旧形式</dc:title>
<meta name="cover" content="cov"/>
</metadata>
<manifest>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="cov" href="cover.png" media-type="image/png"/>
</manifest>
<spine><itemref idref="c" properties="rendition:layout-pre-paginated"/></spine>
</package>"#;
        let path = epub_with_opf("epub2.epub", opf);
        let book = open(&path).expect("opens");
        assert!(book.fixed_layout);
        assert_eq!(
            book.cover.as_ref().map(|c| c.href.as_str()),
            Some("cover.png")
        );
        let _ = std::fs::remove_file(path);
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        buf.extend_from_slice(&13u32.to_be_bytes());
        buf.extend_from_slice(b"IHDR");
        buf.extend_from_slice(&width.to_be_bytes());
        buf.extend_from_slice(&height.to_be_bytes());
        buf.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        buf
    }

    #[test]
    fn fixed_layout_pages_carry_size_image_and_spread() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>漫画</dc:title><dc:language>ja</dc:language>
<meta property="rendition:layout">pre-paginated</meta>
<meta property="rendition:viewport">width=1200, height=1600</meta>
</metadata>
<manifest>
<item id="p1" href="p1.xhtml" media-type="application/xhtml+xml"/>
<item id="p2" href="img/p2.png" media-type="image/png"/>
<item id="i1" href="img/p1.png" media-type="image/png"/>
</manifest>
<spine page-progression-direction="rtl">
<itemref idref="p1" properties="rendition:page-spread-right"/>
<itemref idref="p2" properties="rendition:page-spread-left"/>
</spine>
</package>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in [
                ("META-INF/container.xml", container.as_bytes().to_vec()),
                ("content.opf", opf.as_bytes().to_vec()),
                (
                    "p1.xhtml",
                    br#"<html><head><meta name="viewport" content="width=800, height=1200"/></head><body><img src="img/p1.png"/></body></html>"#
                        .to_vec(),
                ),
                ("img/p1.png", png_header(800, 1200)),
                ("img/p2.png", png_header(1024, 1536)),
            ] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(&data).unwrap();
            }
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!(
            "hayate-native-test-{}-fxl.epub",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        assert!(book.fixed_layout);
        assert_eq!(book.fixed_layout_pages.len(), 2);
        let first = &book.fixed_layout_pages[0];
        assert_eq!(first.chapter_index, Some(0));
        assert_eq!((first.width, first.height), (Some(800), Some(1200)));
        assert_eq!(first.page_spread, Some(PageSpreadSide::Right));
        let image = first.image.as_ref().expect("page image");
        assert_eq!(image.href, "img/p1.png");
        assert_eq!(image.media_type, "image/png");
        assert_eq!((image.width, image.height), (Some(800), Some(1200)));
        assert!(book.images.contains_key(&image.href));
        // Image-only spine item: no chapter, size from viewport
        // fallback, image dimensions from the PNG header.
        let second = &book.fixed_layout_pages[1];
        assert_eq!(second.chapter_index, None);
        assert_eq!(second.page_spread, Some(PageSpreadSide::Left));
        assert_eq!((second.width, second.height), (Some(1200), Some(1600)));
        let image2 = second.image.as_ref().expect("image page");
        assert_eq!((image2.width, image2.height), (Some(1024), Some(1536)));
    }

    #[test]
    fn fixed_layout_spread_side_is_read_with_or_without_the_rendition_prefix() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>漫画</dc:title><dc:language>ja</dc:language>
<meta property="rendition:layout">pre-paginated</meta>
<meta property="rendition:viewport">width=1200, height=1600</meta>
</metadata>
<manifest>
<item id="a" href="a.png" media-type="image/png"/>
<item id="b" href="b.png" media-type="image/png"/>
<item id="c" href="c.png" media-type="image/png"/>
<item id="d" href="d.png" media-type="image/png"/>
<item id="e" href="e.png" media-type="image/png"/>
<item id="f" href="f.png" media-type="image/png"/>
</manifest>
<spine page-progression-direction="rtl">
<itemref idref="a" properties="page-spread-right"/>
<itemref idref="b" properties="page-spread-left"/>
<itemref idref="c" properties="page-spread-center"/>
<itemref idref="d" properties="rendition:layout-pre-paginated page-spread-left"/>
<itemref idref="e" properties="page-spread-rightish"/>
<itemref idref="f"/>
</spine>
</package>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            let mut files = vec![
                ("META-INF/container.xml", container.as_bytes().to_vec()),
                ("content.opf", opf.as_bytes().to_vec()),
            ];
            for name in ["a.png", "b.png", "c.png", "d.png", "e.png", "f.png"] {
                files.push((name, png_header(800, 1200)));
            }
            for (name, data) in files {
                zip.start_file(name, opts).unwrap();
                zip.write_all(&data).unwrap();
            }
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!(
            "hayate-native-test-{}-fxl-unprefixed.epub",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        let sides: Vec<_> = book
            .fixed_layout_pages
            .iter()
            .map(|page| page.page_spread)
            .collect();
        assert_eq!(
            sides,
            [
                Some(PageSpreadSide::Right),
                Some(PageSpreadSide::Left),
                Some(PageSpreadSide::Center),
                Some(PageSpreadSide::Left),
                None,
                None,
            ]
        );
    }

    #[test]
    fn multiple_renditions_list_and_select() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"
 xmlns:rendition="http://www.idpf.org/2013/rendition">
<rootfiles>
<rootfile full-path="reflow/content.opf" media-type="application/oebps-package+xml"
 rendition:layout="reflowable" rendition:language="ja" rendition:accessMode="textual"/>
<rootfile full-path="fixed/content.opf" media-type="application/oebps-package+xml"
 rendition:layout="pre-paginated" rendition:language="en" rendition:label="Fixed"/>
</rootfiles>
</container>"#;
        let opf = |title: &str, layout: &str| {
            format!(
                r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>{title}</dc:title>
<meta property="rendition:layout">{layout}</meta>
</metadata>
<manifest><item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine>
</package>"#
            )
        };
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in [
                ("META-INF/container.xml", container.to_string()),
                ("reflow/content.opf", opf("リフロー版", "reflowable")),
                ("fixed/content.opf", opf("固定版", "pre-paginated")),
                (
                    "reflow/chap.xhtml",
                    "<html><body><p>本文</p></body></html>".to_string(),
                ),
                (
                    "fixed/chap.xhtml",
                    "<html><body><p>page</p></body></html>".to_string(),
                ),
            ] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!(
            "hayate-native-test-{}-multi.epub",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();

        let renditions = list_renditions(&path).expect("list");
        assert_eq!(renditions.len(), 2);
        assert_eq!(renditions[0].layout.as_deref(), Some("reflowable"));
        assert_eq!(renditions[0].language.as_deref(), Some("ja"));
        assert_eq!(renditions[0].access_modes, vec!["textual"]);
        assert_eq!(renditions[0].title.as_deref(), Some("リフロー版"));
        assert_eq!(renditions[1].label.as_deref(), Some("Fixed"));

        // Default: first rootfile.
        let book = open(&path).expect("default opens");
        assert_eq!(book.title, "リフロー版");
        assert_eq!(book.selected_rendition, 0);
        assert_eq!(book.renditions.len(), 2);
        assert!(book.renditions[0].selected);

        // Preference picks the fixed rendition.
        let book = open_with_options(
            &path,
            &OpenOptions {
                prefer_layout: Some("pre-paginated".to_string()),
                ..Default::default()
            },
        )
        .expect("preferred opens");
        assert_eq!(book.title, "固定版");
        assert_eq!(book.selected_rendition, 1);
        assert!(book.fixed_layout);

        // Explicit index, and out-of-range is an error.
        let book = open_with_options(
            &path,
            &OpenOptions {
                rendition_index: Some(1),
                ..Default::default()
            },
        )
        .expect("indexed opens");
        assert_eq!(book.selected_rendition, 1);
        assert!(open_with_options(
            &path,
            &OpenOptions {
                rendition_index: Some(9),
                ..Default::default()
            },
        )
        .is_err());
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn resolve_clamps_traversal_and_roots_absolute() {
        assert_eq!(
            resolve("OEBPS/chap.xhtml", "../../etc/passwd"),
            "etc/passwd"
        );
        assert_eq!(resolve("OEBPS/chap.xhtml", "/etc/passwd"), "etc/passwd");
        assert_eq!(
            resolve("OEBPS/chap.xhtml", "..\\..\\secret.txt"),
            "secret.txt"
        );
        assert_eq!(
            resolve("OEBPS/text/chap.xhtml", "../img/a.png"),
            "OEBPS/img/a.png"
        );
        assert_eq!(
            resolve("OEBPS/chap.xhtml", "%2e%2e/%2e%2e/etc/passwd"),
            "etc/passwd"
        );
    }

    #[test]
    fn dangerous_link_schemes_are_dropped() {
        for href in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "  javascript:alert(1)",
            "\u{1}javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "vbscript:msgbox(1)",
            "blob:https://example.com/x",
        ] {
            assert_eq!(
                resolve_link("OEBPS/chap.xhtml", href),
                "",
                "href {href:?} must be dropped"
            );
        }
        assert_eq!(
            resolve_link("OEBPS/chap.xhtml", "https://example.com/x"),
            "https://example.com/x"
        );
        assert_eq!(
            resolve_link("OEBPS/chap.xhtml", "chap2.xhtml#sea"),
            "OEBPS/chap2.xhtml#sea"
        );
        // A colon in a relative path is not a scheme.
        assert_eq!(
            resolve_link("OEBPS/chap.xhtml", "a/b:c.xhtml"),
            "OEBPS/a/b:c.xhtml"
        );
    }

    #[test]
    fn entities_are_not_expanded() {
        // Billion-laughs style definitions stay literal: only the
        // five predefined entities and numeric refs expand.
        assert_eq!(decode_entities("&lol9;"), "&lol9;");
        assert_eq!(decode_entities("&xxe;"), "&xxe;");
        assert_eq!(decode_entities("a &amp; b &#65; &#x42;"), "a & b A B");
        // Windowed ';' search: long runs of '&' stay linear.
        let bomb = "&".repeat(100_000) + ";";
        assert_eq!(decode_entities(&bomb).len(), 100_001);
    }

    #[test]
    fn deep_nesting_is_flattened() {
        let xhtml = format!(
            "<html><body>{}text{}</body></html>",
            "<div>".repeat(10_000),
            "</div>".repeat(10_000)
        );
        let parsed = parse_chapter(&xhtml, "chap.xhtml");
        assert!(parsed.plain_text.contains("text"));
        for block in &parsed.blocks {
            assert!(block.path.len() <= MAX_ELEMENT_DEPTH);
            for inline in &block.inlines {
                if let Inline::Text { ctx, .. } = inline {
                    assert!(ctx.path.len() <= MAX_ELEMENT_DEPTH);
                }
            }
        }
    }

    #[test]
    fn node_flood_is_truncated() {
        let xhtml = format!("<html><body>{}</body></html>", "<br/>".repeat(2_000_000));
        let parsed = parse_chapter(&xhtml, "chap.xhtml");
        let inlines: usize = parsed.blocks.iter().map(|b| b.inlines.len()).sum();
        assert!(inlines <= MAX_CHAPTER_NODES);
    }

    fn epub_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for (name, data) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        buf
    }

    fn open_bytes(name: &str, bytes: &[u8]) -> Result<Book> {
        let path =
            std::env::temp_dir().join(format!("hayate-native-sec-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let result = open(&path);
        let _ = std::fs::remove_file(path);
        result
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    #[test]
    fn an_epub_in_memory_opens_like_the_same_file() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>メモリ</dc:title></metadata>
<manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine>
</package>"#;
        let bytes = epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
            ("content.opf", opf.as_bytes().to_vec()),
            (
                "c.xhtml",
                b"<html><body><p>\xe6\x9c\xac\xe6\x96\x87</p></body></html>".to_vec(),
            ),
        ]);
        let from_file = open_bytes("memory.epub", &bytes).unwrap();
        let from_memory = open_epub_bytes(&bytes, &OpenOptions::default()).unwrap();
        assert_eq!(from_memory.title, "メモリ");
        assert_eq!(from_memory.title, from_file.title);
        assert_eq!(from_memory.chapters.len(), from_file.chapters.len());
        assert_eq!(from_memory.chapters[0].xhtml, from_file.chapters[0].xhtml);
        // Bytes that are not a zip are an error, not a panic.
        let err = open_epub_bytes(b"not a zip", &OpenOptions::default()).unwrap_err();
        assert_eq!(err.kind(), crate::ErrorKind::Corrupt);
    }

    #[test]
    fn xxe_in_opf_does_not_read_files() {
        let opf = r#"<?xml version="1.0"?>
<!DOCTYPE package [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>&xxe;</dc:title></metadata>
<manifest/><spine/>
</package>"#;
        let bytes = epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
            ("content.opf", opf.as_bytes().to_vec()),
        ]);
        if let Ok(book) = open_bytes("xxe.epub", &bytes) {
            assert!(!book.title.contains("root:"));
        }
    }

    #[test]
    fn zip_entry_flood_is_rejected() {
        let entries: Vec<(String, Vec<u8>)> = (0..MAX_ZIP_ENTRIES + 1)
            .map(|i| (format!("f{i}.txt"), Vec::new()))
            .collect();
        let refs: Vec<(&str, Vec<u8>)> = entries
            .iter()
            .map(|(n, d)| (n.as_str(), d.clone()))
            .collect();
        let bytes = epub_bytes(&refs);
        assert!(matches!(
            open_bytes("flood.epub", &bytes),
            Err(e) if e.kind() == crate::ErrorKind::LimitExceeded
        ));
    }

    #[test]
    fn spine_repetition_amplification_is_capped() {
        let mut opf = String::from(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata>
<manifest><item id="c" href="chap.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine>"#,
        );
        for _ in 0..MAX_CHAPTERS + 1 {
            opf.push_str(r#"<itemref idref="c"/>"#);
        }
        opf.push_str("</spine></package>");
        let bytes = epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
            ("content.opf", opf.into_bytes()),
            (
                "chap.xhtml",
                b"<html><body><p>text</p></body></html>".to_vec(),
            ),
        ]);
        assert!(matches!(
            open_bytes("spine.epub", &bytes),
            Err(e) if e.kind() == crate::ErrorKind::LimitExceeded
        ));
    }
}

#[cfg(test)]
mod epub_feature_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn sha1_known_vectors() {
        let hex = |b: [u8; 20]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(sha1(&vec![b'a'; 1_000_000])),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
    }

    #[test]
    fn deobfuscation_roundtrip_both_algorithms() {
        let original: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
        for (algo, uid) in [
            (
                Obfuscation::Idfp,
                "urn:uuid:12345678-1234-1234-1234-123456789abc",
            ),
            (
                Obfuscation::Adobe,
                "urn:uuid:12345678-1234-1234-1234-123456789abc",
            ),
        ] {
            let mut obfuscated = original.clone();
            deobfuscate_font(&mut obfuscated, algo, uid);
            assert_ne!(obfuscated, original);
            // XOR is its own inverse.
            deobfuscate_font(&mut obfuscated, algo, uid);
            assert_eq!(obfuscated, original);
        }
        // Adobe with a non-UUID identifier leaves bytes untouched.
        let mut bytes = original.clone();
        deobfuscate_font(&mut bytes, Obfuscation::Adobe, "not-a-uuid!");
        assert_eq!(bytes, original);
    }

    #[test]
    fn clock_values_parse() {
        assert_eq!(parse_clock_ms("1:02:03.5"), Some(3_723_500));
        assert_eq!(parse_clock_ms("02:03.5"), Some(123_500));
        assert_eq!(parse_clock_ms("12.5s"), Some(12_500));
        assert_eq!(parse_clock_ms("500ms"), Some(500));
        assert_eq!(parse_clock_ms("2min"), Some(120_000));
        assert_eq!(parse_clock_ms("nonsense"), None);
    }

    #[test]
    fn mathml_flattens_to_text() {
        let xhtml = r#"<html><body><p>式は <math xmlns="http://www.w3.org/1998/Math/MathML"><mfrac><mi>a</mi><mi>b</mi></mfrac><mo>+</mo><msup><mi>x</mi><mn>2</mn></msup></math> です</p>
        <p><math alttext="y = 3"><mi>y</mi></math></p></body></html>"#;
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert!(
            parsed.plain_text.contains("a/b+x^2"),
            "{}",
            parsed.plain_text
        );
        assert!(parsed.plain_text.contains("y = 3"), "{}", parsed.plain_text);
    }

    fn epub_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for (name, data) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        buf
    }

    #[test]
    fn full_feature_book_opens() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let uid = "urn:uuid:12345678-1234-1234-1234-123456789abc";
        let opf = format!(
            r##"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>機能の本</dc:title>
<dc:identifier id="uid">{uid}</dc:identifier>
<dc:subject>小説</dc:subject><dc:subject>港</dc:subject>
<dc:contributor>編集者</dc:contributor>
<dc:rights>MIT</dc:rights>
<meta property="rendition:layout">reflowable</meta>
<meta property="rendition:orientation">portrait</meta>
<meta property="rendition:spread">both</meta>
<meta property="rendition:flow">paginated</meta>
<meta property="rendition:viewport">width=1200, height=1600</meta>
<meta property="media:duration" refines="#smil1">0:01:30</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml" media-overlay="smil1"/>
<item id="notes" href="notes.xhtml" media-type="application/xhtml+xml"/>
<item id="weird" href="chap2.dtbook" media-type="application/x-dtbook+xml" fallback="c2"/>
<item id="c2" href="chap2.xhtml" media-type="application/xhtml+xml"/>
<item id="smil1" href="chap1.smil" media-type="application/smil+xml"/>
<item id="font1" href="fonts/obf.ttf" media-type="font/ttf"/>
</manifest>
<spine>
<itemref idref="c1"/>
<itemref idref="notes" linear="no"/>
<itemref idref="weird"/>
</spine>
<guide>
<reference type="text" title="本文" href="chap1.xhtml"/>
<reference type="notes" title="注" href="notes.xhtml#n1"/>
</guide>
</package>"##
        );
        let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol><li><a href="chap1.xhtml">第一章</a></li></ol></nav>
<nav epub:type="landmarks"><ol><li><a epub:type="bodymatter" href="chap1.xhtml">本文開始</a></li></ol></nav>
<nav epub:type="page-list"><ol><li><a href="chap1.xhtml#p1">1</a></li><li><a href="chap2.xhtml#p2">2</a></li></ol></nav>
</body></html>"#;
        let chap1 = r#"<html><body><p id="p1">本文です。</p><p id="s1">文一。</p><p id="s2">文二。</p></body></html>"#;
        let notes = r#"<html><body><p id="n1">注釈です。</p></body></html>"#;
        let chap2 = r#"<html><body><p id="p2">第二章。</p></body></html>"#;
        let smil = r#"<?xml version="1.0"?>
<smil xmlns="http://www.w3.org/ns/SMIL"><body><seq>
<par><text src="chap1.xhtml#s1"/><audio src="audio/a.mp3" clipBegin="0s" clipEnd="2.5s"/></par>
<par><text src="chap1.xhtml#s2"/><audio src="audio/a.mp3" clipBegin="2.5s" clipEnd="0:00:05"/></par>
</seq></body></smil>"#;
        let encryption = r#"<?xml version="1.0"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>
<enc:CipherData><enc:CipherReference URI="fonts/obf.ttf"/></enc:CipherData></enc:EncryptedData>
</encryption>"#;
        // Obfuscated font: plain bytes XORed with the IDPF key.
        let plain_font: Vec<u8> = (0..2000u32).map(|i| (i % 253) as u8).collect();
        let mut obf_font = plain_font.clone();
        deobfuscate_font(&mut obf_font, Obfuscation::Idfp, uid);

        let bytes = epub_bytes(&[
            ("META-INF/container.xml", container.as_bytes().to_vec()),
            ("META-INF/encryption.xml", encryption.as_bytes().to_vec()),
            ("OEBPS/content.opf", opf.into_bytes()),
            ("OEBPS/nav.xhtml", nav.as_bytes().to_vec()),
            ("OEBPS/chap1.xhtml", chap1.as_bytes().to_vec()),
            ("OEBPS/notes.xhtml", notes.as_bytes().to_vec()),
            ("OEBPS/chap2.xhtml", chap2.as_bytes().to_vec()),
            ("OEBPS/chap1.smil", smil.as_bytes().to_vec()),
            ("OEBPS/fonts/obf.ttf", obf_font),
        ]);
        let path =
            std::env::temp_dir().join(format!("hayate-native-feat-{}.epub", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);

        // Chapters: fallback resolved chap2, notes non-linear.
        assert_eq!(book.chapters.len(), 3);
        assert!(book.chapters[0].linear);
        assert!(!book.chapters[1].linear);
        assert_eq!(book.chapters[2].href, "OEBPS/chap2.xhtml");
        // Metadata / rendition.
        assert_eq!(book.metadata.subjects, vec!["小説", "港"]);
        assert_eq!(book.metadata.contributors, vec!["編集者"]);
        assert_eq!(book.metadata.rights.as_deref(), Some("MIT"));
        assert_eq!(book.rendition.orientation.as_deref(), Some("portrait"));
        assert_eq!(book.rendition.spread.as_deref(), Some("both"));
        assert_eq!(book.rendition.flow.as_deref(), Some("paginated"));
        assert_eq!(book.rendition.viewport, Some((1200, 1600)));
        assert!(!book.fixed_layout);
        // Nav sections.
        assert_eq!(book.toc.len(), 1);
        assert_eq!(book.landmarks.len(), 1);
        assert_eq!(book.landmarks[0].label, "本文開始");
        assert_eq!(book.page_list.len(), 2);
        assert_eq!(book.page_list[1].chapter_index, Some(2));
        // Guide.
        assert_eq!(book.guide.len(), 2);
        assert_eq!(book.guide[1].kind, "notes");
        assert_eq!(book.guide[1].chapter_index, Some(1));
        // Media overlay.
        assert_eq!(book.media_overlays.len(), 1);
        let overlay = &book.media_overlays[0];
        assert_eq!(overlay.chapter_index, Some(0));
        assert_eq!(overlay.duration_ms, Some(90_000));
        assert_eq!(overlay.clips.len(), 2);
        assert_eq!(overlay.clips[0].clip_end_ms, Some(2500));
        assert_eq!(overlay.clips[1].clip_begin_ms, 2500);
        assert_eq!(overlay.clips[1].clip_end_ms, Some(5000));
        assert!(overlay.clips[0].char_offset.is_some());
        // Deobfuscated font restored.
        assert_eq!(book.fonts.get("OEBPS/fonts/obf.ttf"), Some(&plain_font));
    }

    /// 目次・ランドマーク・ページ一覧・ガイド・メディアオーバーレイの行き先の文字位置が、
    /// 章を丸ごと解析した `parse_chapter` の `anchors` と同じになる。
    /// 保存した読書位置と同じ数え方なので、軽い解析に替えても 1 つも変わってはいけない。
    #[test]
    fn toc_and_overlay_offsets_match_full_parse() {
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>目次の確認</dc:title>
<dc:identifier id="uid">urn:uuid:12345678-1234-1234-1234-123456789abc</dc:identifier>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml" media-overlay="smil1"/>
<item id="c2" href="chap2.xhtml" media-type="application/xhtml+xml" media-overlay="smil2"/>
<item id="smil1" href="chap1.smil" media-type="application/smil+xml"/>
<item id="smil2" href="chap2.smil" media-type="application/smil+xml"/>
</manifest>
<spine><itemref idref="c1"/><itemref idref="c2"/></spine>
<guide>
<reference type="text" title="本文" href="chap1.xhtml#p1"/>
<reference type="notes" title="注" href="chap2.xhtml#a2"/>
</guide>
</package>"#;
        // 断片は、ブロックの先頭・インライン要素・ルビ・画像・表・整形済み・改行・
        // 数式・コメントの中・template の中・重複・空要素・百分率符号化など、
        // 位置の数え方が分かれる場所に置く。
        let chap1 = r#"<html><head><title>x</title></head><body>
<!-- <p id="ghost">x</p> -->
<section id="s0"><h1 id="h1">見出し</h1>
<p id="p1">本文<span id="sp1">強調</span><ruby id="rb1">漢字<rt>かんじ</rt></ruby>と<br id="br1"/>改行</p>
<p id="p2"><img id="im1" src="a.png" alt="図"/><svg id="sv1"><rect/></svg>後</p>
<hr id="hr1"/>
<table id="t1"><tr id="tr1"><td id="td1">セル1</td><td id="td2">セル2</td></tr></table>
<pre id="pre1">
line1
line2</pre>
<p id="p&#x3042;">日本語の id</p>
<p id="dup">一</p><p id="dup">二</p>
<ul id="ul1"><li id="li1">項目1</li><li id="li2">項目2<ul><li id="li3">入れ子</li></ul></li></ul>
<p>数式<math id="m1"><mi>x</mi><mo>=</mo><mn>1</mn></math>後</p>
<p><q id="q1">引用</q><wbr id="w1"/>続き<input id="in1" type="text" value="値"/></p>
<template><p id="tpl1">tpl</p></template>
<ruby id="rb2">漢<rt>かん</rt>字<rt>じ</rt></ruby>
<p id="last">おわり</p>
<div id="empty"></div>
</section></body></html>"#;
        let chap2 = r#"<html><body><p id="a1">二章の最初</p><div><div id="nest"><p>入れ子の中</p></div></div><p id="a2">後</p></body></html>"#;
        let ids1 = [
            "h1",
            "sp1",
            "rb1",
            "br1",
            "im1",
            "sv1",
            "hr1",
            "td2",
            "pre1",
            "p%E3%81%82",
            "dup",
            "li3",
            "m1",
            "q1",
            "in1",
            "tpl1",
            "rb2",
            "last",
            "empty",
            "ghost",
            "nothing",
        ];
        let nav_items: String = ids1
            .iter()
            .map(|id| format!(r##"<li><a href="chap1.xhtml#{id}">{id}</a></li>"##))
            .collect();
        let nav = format!(
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol>
<li><a href="chap1.xhtml">第一章</a><ol>{nav_items}</ol></li>
<li><a href="chap2.xhtml#nest">第二章</a></li>
</ol></nav>
<nav epub:type="landmarks"><ol><li><a epub:type="bodymatter" href="chap1.xhtml#p1">本文開始</a></li></ol></nav>
<nav epub:type="page-list"><ol><li><a href="chap1.xhtml#p2">1</a></li><li><a href="chap2.xhtml#a2">2</a></li></ol></nav>
</body></html>"##
        );
        let pars = |doc: &str, ids: &[&str]| -> String {
            let body: String = ids
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    format!(
                        r##"<par><text src="{doc}#{id}"/><audio src="audio/a.mp3" clipBegin="{i}s" clipEnd="{}s"/></par>"##,
                        i + 1
                    )
                })
                .collect();
            format!(
                r#"<?xml version="1.0"?><smil xmlns="http://www.w3.org/ns/SMIL"><body><seq>{body}</seq></body></smil>"#
            )
        };
        let smil1 = pars("chap1.xhtml", &ids1);
        let smil2 = pars("chap2.xhtml", &["a1", "nest", "a2", "nothing"]);

        let bytes = epub_bytes(&[
            ("META-INF/container.xml", container.as_bytes().to_vec()),
            ("OEBPS/content.opf", opf.as_bytes().to_vec()),
            ("OEBPS/nav.xhtml", nav.into_bytes()),
            ("OEBPS/chap1.xhtml", chap1.as_bytes().to_vec()),
            ("OEBPS/chap2.xhtml", chap2.as_bytes().to_vec()),
            ("OEBPS/chap1.smil", smil1.into_bytes()),
            ("OEBPS/chap2.smil", smil2.into_bytes()),
        ]);
        let path =
            std::env::temp_dir().join(format!("hayate-toc-anchors-{}.epub", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);

        let full: Vec<HashMap<String, usize>> = book
            .chapters
            .iter()
            .map(|c| parse_chapter(&c.xhtml, &c.href).anchors)
            .collect();
        let expected = |chapter: Option<usize>, fragment: &Option<String>| match (chapter, fragment)
        {
            (Some(ci), Some(frag)) => full[ci].get(frag).copied().map(CharOffset),
            (Some(_), None) => Some(CharOffset(0)),
            _ => None,
        };

        let mut resolved = 0;
        for entry in book
            .toc
            .iter()
            .chain(&book.landmarks)
            .chain(&book.page_list)
        {
            assert_eq!(
                entry.char_offset,
                expected(entry.chapter_index, &entry.fragment),
                "目次の項目 {:?} の位置",
                entry.label
            );
            resolved += usize::from(entry.char_offset.is_some());
        }
        assert!(book.toc.len() > ids1.len(), "目次の項目が足りない");
        assert!(resolved >= 20, "位置が決まった項目が少ない: {resolved}");
        for guide in &book.guide {
            assert_eq!(
                guide.char_offset,
                expected(guide.chapter_index, &guide.fragment),
                "ガイド {:?} の位置",
                guide.title
            );
        }
        assert_eq!(book.guide.len(), 2);
        assert!(book.guide.iter().all(|g| g.char_offset.is_some()));

        assert_eq!(book.media_overlays.len(), 2);
        let mut clips = 0;
        for overlay in &book.media_overlays {
            for clip in &overlay.clips {
                assert_eq!(
                    clip.char_offset,
                    expected(overlay.chapter_index, &clip.fragment),
                    "クリップ {:?} の位置",
                    clip.fragment
                );
                clips += usize::from(clip.char_offset.is_some());
            }
        }
        assert!(clips >= 20, "位置が決まったクリップが少ない: {clips}");
        // 見つからない id と、コメントの中の id は位置を持たない。
        let nothing = book.media_overlays[0]
            .clips
            .iter()
            .find(|c| c.fragment.as_deref() == Some("nothing"))
            .unwrap();
        assert_eq!(nothing.char_offset, None);
        let ghost = book
            .toc
            .iter()
            .find(|e| e.fragment.as_deref() == Some("ghost"))
            .unwrap();
        assert_eq!(ghost.char_offset, None);
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::*;
    use std::io::Write;
    use std::sync::Arc;

    fn epub_with_files(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (file_name, data) in files {
                zip.start_file(*file_name, opts).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        path
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    #[test]
    fn svg_document_in_the_spine_is_a_chapter() {
        // Hayate Reader counts an SVG spine item as a chapter; so does the
        // chapter number built from `spine_index`.
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>SVG の本</dc:title></metadata>
<manifest>
<item id="p1" href="p1.svg" media-type="image/svg+xml"/>
<item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/>
<item id="p2" href="p2.svg" media-type="image/svg+xml"/>
</manifest>
<spine><itemref idref="p1"/><itemref idref="c"/><itemref idref="p2"/></spine>
</package>"#;
        let svg = r##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><rect width="100" height="100" fill="#ccc"/></svg>"##;
        let path = epub_with_files(
            "svg-spine.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("p1.svg", svg),
                ("chap1.xhtml", "<html><body><p>本文</p></body></html>"),
                ("p2.svg", svg),
            ],
        );
        let book = open(&path).expect("opens");
        let spine: Vec<_> = book.chapters.iter().map(|c| c.spine_index).collect();
        assert_eq!(spine, [0, 1, 2]);
        let blocks = parse_blocks(&book.chapters[0].xhtml, &book.chapters[0].href);
        assert!(blocks
            .iter()
            .flat_map(|b| b.inlines.iter())
            .any(|i| matches!(i, Inline::Svg { .. })));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn epub2_opf_ncx_only_opens() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="BookID">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
<dc:title>旧形式の本</dc:title>
<dc:creator opf:role="aut">著者</dc:creator>
<dc:language>ja</dc:language>
<dc:identifier id="BookID">urn:uuid:00000000-0000-0000-0000-000000000001</dc:identifier>
</metadata>
<manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="c1" href="chap1.html" media-type="application/xhtml+xml"/>
</manifest>
<spine toc="ncx"><itemref idref="c1"/></spine>
</package>"#;
        let ncx = r#"<?xml version="1.0"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head/><docTitle><text>旧形式の本</text></docTitle>
<navMap><navPoint id="n1" playOrder="1">
<navLabel><text>第一章</text></navLabel><content src="chap1.html"/>
</navPoint></navMap></ncx>"#;
        let path = epub_with_files(
            "epub2-ncx.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("toc.ncx", ncx),
                (
                    "chap1.html",
                    "<html><body><h1>第一章</h1><p>本文である。</p></body></html>",
                ),
            ],
        );
        let book = open(&path).expect("EPUB2 opens");
        let _ = std::fs::remove_file(path);
        assert_eq!(book.title, "旧形式の本");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.toc.len(), 1);
        assert_eq!(book.toc[0].label, "第一章");
        assert_eq!(book.toc[0].chapter_index, Some(0));
        assert!(chapter_plain_text(&book.chapters[0]).contains("本文である"));
    }

    #[test]
    fn guide_only_book_opens() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>ガイドのみ</dc:title><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="c1" href="chap1.html" media-type="application/xhtml+xml"/>
</manifest>
<spine><itemref idref="c1"/></spine>
<guide>
<reference type="text" title="本文" href="chap1.html"/>
<reference type="toc" title="目次" href="chap1.html#toc"/>
</guide>
</package>"#;
        let path = epub_with_files(
            "guide-only.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                (
                    "chap1.html",
                    "<html><body><h1 id=\"toc\">目次</h1><p>本文である。</p></body></html>",
                ),
            ],
        );
        let book = open(&path).expect("guide-only opens");
        let _ = std::fs::remove_file(path);
        assert_eq!(book.chapters.len(), 1);
        assert!(book.toc.is_empty());
        assert_eq!(book.guide.len(), 2);
        assert_eq!(book.guide[0].kind, "text");
        assert_eq!(book.guide[0].chapter_index, Some(0));
        assert_eq!(book.guide[1].fragment.as_deref(), Some("toc"));
    }

    #[test]
    fn daisy_dtbook_opens_as_chapter() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>DAISYの本</dc:title><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="dtb" href="book.xml" media-type="application/x-dtbook+xml"/>
</manifest>
<spine toc="ncx"><itemref idref="dtb"/></spine>
</package>"#;
        let dtbook = r#"<?xml version="1.0"?>
<dtbook xmlns="http://www.daisy.org/z3986/2005/dtbook/" version="2005-3">
<book><frontmatter><doctitle>DAISYの本</doctitle></frontmatter>
<bodymatter><level1><h1>第一章</h1>
<p>本文の段落である。</p>
<sidebar><p>傍注である。</p></sidebar>
<note id="n1"><p>注釈である。</p></note>
</level1></bodymatter></book></dtbook>"#;
        let ncx = r#"<?xml version="1.0"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head/><docTitle><text>DAISYの本</text></docTitle>
<navMap><navPoint id="n1" playOrder="1">
<navLabel><text>第一章</text></navLabel><content src="book.xml"/>
</navPoint></navMap></ncx>"#;
        let path = epub_with_files(
            "daisy.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("toc.ncx", ncx),
                ("book.xml", dtbook),
            ],
        );
        let book = open(&path).expect("DAISY opens");
        let _ = std::fs::remove_file(path);
        assert_eq!(book.chapters.len(), 1);
        let plain = chapter_plain_text(&book.chapters[0]);
        assert!(plain.contains("第一章"), "{plain}");
        assert!(plain.contains("本文の段落である"), "{plain}");
        assert!(plain.contains("傍注である"), "{plain}");
        assert!(plain.contains("注釈である"), "{plain}");
        let parsed = parse_chapter(&book.chapters[0].xhtml, &book.chapters[0].href);
        assert!(
            parsed.blocks.iter().any(|b| b.is_heading()),
            "doctitle/h1 heading block present"
        );
    }

    #[test]
    fn epub_type_semantics_and_accessibility_metadata() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>意味情報の本</dc:title><dc:language>ja</dc:language>
<meta property="schema:accessMode">textual</meta>
<meta property="schema:accessMode">visual</meta>
<meta property="schema:accessModeSufficient">textual</meta>
<meta property="schema:accessibilityFeature">alternativeText</meta>
<meta property="schema:accessibilityFeature">readingOrder</meta>
<meta property="schema:accessibilityHazard">none</meta>
<meta property="schema:accessibilitySummary">読み上げに対応している。</meta>
<meta property="dcterms:conformsTo">EPUB Accessibility 1.1 - WCAG 2.1 Level AA</meta>
<meta property="a11y:certifiedBy">作例認証</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine><itemref idref="c1"/></spine>
</package>"#;
        let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="landmarks"><ol>
<li><a epub:type="bodymatter" href="chap1.xhtml">本文</a></li>
</ol></nav>
<nav epub:type="toc"><ol><li><a href="chap1.xhtml">第一章</a></li></ol></nav>
</body></html>"#;
        let chap = r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<section epub:type="chapter" id="ch1"><h1>第一章</h1>
<p>本文<a epub:type="noteref" href="#fn1">*1</a>である。</p>
<aside epub:type="footnote" id="fn1"><p>脚注の内容。</p></aside>
</section></body></html>"##;
        let path = epub_with_files(
            "semantics.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("nav.xhtml", nav),
                ("chap1.xhtml", chap),
            ],
        );
        let book = open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        // Chapter-level semantic types.
        assert_eq!(
            book.chapters[0].semantic_types,
            vec!["chapter", "noteref", "footnote"]
        );
        // Landmark epub:type preserved.
        assert_eq!(book.landmarks.len(), 1);
        assert_eq!(book.landmarks[0].epub_type.as_deref(), Some("bodymatter"));
        // Per-element semantics with offsets.
        let parsed = parse_chapter(&book.chapters[0].xhtml, &book.chapters[0].href);
        let footnote = parsed
            .semantics
            .iter()
            .find(|s| s.types.iter().any(|t| t == "footnote"))
            .expect("footnote semantic");
        assert_eq!(footnote.id.as_deref(), Some("fn1"));
        let plain: Vec<char> = parsed.plain_text.chars().collect();
        let at: String = plain[footnote.char_offset.get()..].iter().take(5).collect();
        assert!(at.starts_with("脚注の内容"), "{at}");
        // Accessibility metadata.
        let a11y = &book.metadata.accessibility;
        assert_eq!(a11y.access_modes, vec!["textual", "visual"]);
        assert_eq!(a11y.access_mode_sufficient, vec![vec!["textual"]]);
        assert_eq!(a11y.features, vec!["alternativeText", "readingOrder"]);
        assert_eq!(a11y.hazards, vec!["none"]);
        assert_eq!(a11y.summary.as_deref(), Some("読み上げに対応している。"));
        assert_eq!(a11y.conforms_to.len(), 1);
        assert_eq!(a11y.certified_by.as_deref(), Some("作例認証"));
    }

    #[test]
    fn elem_ref_eq_and_hash_consistent() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let hash_of = |e: &ElemRef| {
            let mut h = DefaultHasher::new();
            e.hash(&mut h);
            h.finish()
        };

        let xhtml = "<html><body><div><p id=\"a\" class=\"x\">1</p><p class=\"y\">2</p></div></body></html>";
        let p1 = parse_chapter(xhtml, "c.xhtml");

        // 同じ解析から複製された経路と、ブロック・インライン間の同一経路で等価かつ同じハッシュになる。
        let e1 = &p1.blocks[1].path;
        let e1_clone = e1.clone();
        let Inline::Text { ctx, .. } = &p1.blocks[1].inlines[0] else {
            panic!("text inline expected");
        };
        assert_eq!(e1, &e1_clone);
        assert_eq!(e1, &ctx.path);
        for (a, b) in e1.iter().zip(ctx.path.iter()) {
            assert_eq!(hash_of(a), hash_of(b));
        }

        // 別々に構築した同値の ElemRef も等価かつ同じハッシュになる。
        let make_summary = || {
            let mut s = ElemSummary::default();
            s.tag = "h1".to_string();
            Arc::new(s)
        };
        let mut manual_a = ElemRef::new("p");
        manual_a.prev_siblings = Arc::from([make_summary()]);
        let mut manual_b = ElemRef::new("p");
        manual_b.prev_siblings = Arc::from([make_summary()]);
        assert_eq!(manual_a, manual_b);
        assert_eq!(hash_of(&manual_a), hash_of(&manual_b));

        // 兄弟の要約リストが異なる要素は非等価。
        let mut diff = p1.blocks[1].path.last().unwrap().clone();
        diff.prev_siblings = Arc::from([]);
        assert_ne!(p1.blocks[1].path.last().unwrap(), &diff);
    }

    #[test]
    fn fast_chapter_anchors_matches_full_parse() {
        let xhtml = r#"<html><body>
            <!-- ignored <p id="ghost">x</p> -->
            <section id="s1">
                <h1 id="h1">見出し</h1>
                <p id="p1">本文<span id="sp1">強調</span><ruby id="rb1">漢字<rt>かんじ</rt></ruby>と<br id="br1"/>改行</p>
                <p id="p2"><img id="im1" src="a.png" alt="図"/><svg id="sv1"><rect/></svg></p>
                <table id="t1"><tr id="tr1"><td id="td1">セル1</td><td id="td2">セル2</td></tr></table>
                <pre id="pre1">
line1</pre>
            </section>
        </body></html>"#;
        let full = parse_chapter(xhtml, "OEBPS/ch1.xhtml");
        let fast = parse_chapter_anchors(xhtml, "OEBPS/ch1.xhtml");
        assert_eq!(fast, full.anchors);

        let (blocks, layout_anchors) = parse_blocks_for_layout(
            xhtml,
            "OEBPS/ch1.xhtml",
            crate::css::SelectorRelations::default(),
        );
        assert_eq!(layout_anchors, full.anchors);
        assert_eq!(blocks.len(), full.blocks.len());
    }
}

#[cfg(test)]
mod chapter_css_tests {
    use super::*;
    use std::io::Write;

    /// 全部の章が同じ CSS を `<link>` する EPUB を、一時のファイルに作る。
    fn epub_where_every_chapter_links_one_sheet(
        name: &str,
        chapters: usize,
        sheet: Vec<u8>,
    ) -> std::path::PathBuf {
        let manifest: String = (0..chapters)
            .map(|i| {
                format!(r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#)
            })
            .collect();
        let spine: String = (0..chapters)
            .map(|i| format!(r#"<itemref idref="c{i}"/>"#))
            .collect();
        let opf = format!(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest>{manifest}<item id="s" href="s.css" media-type="text/css"/></manifest><spine>{spine}</spine></package>"#
        );
        let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            let mut add = |name: &str, data: &[u8]| {
                zip.start_file(name, opts).unwrap();
                zip.write_all(data).unwrap();
            };
            add("META-INF/container.xml", container.as_bytes());
            add("content.opf", opf.as_bytes());
            add("s.css", &sheet);
            for i in 0..chapters {
                let xhtml = format!(
                    r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title><link rel="stylesheet" type="text/css" href="s.css"/></head><body><p>章 {i}</p></body></html>"#
                );
                add(&format!("c{i}.xhtml"), xhtml.as_bytes());
            }
            zip.finish().unwrap();
        }
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, buf).unwrap();
        path
    }

    #[test]
    fn chapter_css_copies_are_capped_when_every_chapter_links_a_huge_sheet() {
        // 15 MiB の空白だけの CSS を、30 の章がすべて `<link>` する。章ごとに写しを持つので、
        // 以前は章の数 × 15 MiB を確保した（章は 5000 まで許される）。
        let path = epub_where_every_chapter_links_one_sheet(
            "chapter-css-huge.epub",
            30,
            vec![b' '; 15 * 1024 * 1024],
        );
        let book = open(&path).expect("開ける");
        std::fs::remove_file(&path).ok();
        assert_eq!(book.chapters.len(), 30);
        let copies = book.chapter_css.iter().filter(|c| c.is_some()).count();
        let bytes: usize = book.chapter_css.iter().flatten().map(|c| c.len()).sum();
        assert!(copies >= 1, "上限の内側の章は、自分の CSS を持つ");
        assert!(
            bytes <= 64 * 1024 * 1024 + 16,
            "{bytes} バイトの写しを持った"
        );
    }

    #[test]
    fn ordinary_shared_stylesheet_is_kept_for_every_chapter() {
        let path = epub_where_every_chapter_links_one_sheet(
            "chapter-css-ok.epub",
            40,
            b"p { color: red; }".to_vec(),
        );
        let book = open(&path).expect("開ける");
        std::fs::remove_file(&path).ok();
        assert_eq!(book.chapter_css.len(), 40);
        assert!(book
            .chapter_css
            .iter()
            .all(|c| c.as_deref().is_some_and(|c| c.contains("color: red"))));
    }
}

#[cfg(test)]
mod ancestor_path_tests {
    use super::*;

    /// 入れ子の深い章でも、ブロックと行内の文脈が写す祖先の経路の要素の数は、
    /// ブロックの数 × 深さにならず、1 章で上限（約 210 万）までに収まる。
    #[test]
    fn ancestor_paths_copied_for_a_deeply_nested_chapter_stay_bounded() {
        let (open, close, depth) = ("<dl><dt>x</dt><dd>", "</dd></dl>", 13_000usize);
        let xhtml = format!(
            "<html><body>{}x{}</body></html>",
            open.repeat(depth),
            close.repeat(depth)
        );
        let blocks = parse_chapter(&xhtml, "c.xhtml").blocks;
        assert!(blocks.len() > 10_000, "{}", blocks.len());
        let copied: usize = blocks
            .iter()
            .map(|b| {
                b.path.len()
                    + b.inlines
                        .iter()
                        .map(|i| match i {
                            Inline::Text { ctx, .. } => ctx.path.len(),
                            _ => 0,
                        })
                        .sum::<usize>()
            })
            .sum();
        assert!(
            copied < 2_500_000,
            "経路の写しが {copied} 要素ある（ブロック {}）",
            blocks.len()
        );
    }
}
