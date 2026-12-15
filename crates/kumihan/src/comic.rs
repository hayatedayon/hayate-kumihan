//! Comic archives: CBZ (zip), CB7 (7z) and CBT (tar) into a [`Book`] of
//! fixed-layout image pages, plus the image header probes they share.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use crate::book::*;
use crate::formats::{is_image_name, MAX_IMAGE_BYTES};
use crate::html::decode_entities;

/// CB7（7z）の展開器が使うメモリ（辞書・モデル・ヘッダーの buffer）の上限（KiB）。
/// 7-Zip の既定から最大圧縮までの LZMA2 の辞書は 16〜64 MiB なので、256 MiB に十分収まる。
#[cfg(feature = "cb7")]
pub(crate) const MAX_CB7_DECODER_MEMORY_KIB: usize = 256 * 1024;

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

/// Natural-order sort key: digit runs compare numerically, so
/// `page2.jpg` sorts before `page10.jpg`.
pub(crate) fn natural_key(name: &str) -> Vec<(bool, u64, String)> {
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

pub(crate) fn is_cbz_image(name: &str) -> bool {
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

pub(crate) fn comic_entry_wanted(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    !name.starts_with("__MACOSX/") && !base.starts_with('.') && !name.ends_with('/')
}

/// Open a CBZ (comic zip): image entries in natural filename
/// order become fixed-layout pages, the same public shape as a
/// pre-paginated EPUB. The same entry/size caps as EPUB apply.
/// `ComicInfo.xml`, when present, supplies title and reading
/// direction; the first page is the cover.
pub(crate) fn open_cbz(path: &Path) -> Result<Book> {
    open_cbz_reader(std::fs::File::open(path)?, path)
}

/// [`open_cbz`] for any archive that can be read and sought. `path` only
/// names the book (its title) when the comic has no title of its own.
pub(crate) fn open_cbz_reader<R: std::io::Read + std::io::Seek>(
    source: R,
    path: &Path,
) -> Result<Book> {
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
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
pub(crate) fn open_cb7(path: &Path) -> Result<Book> {
    #[cfg(feature = "cb7")]
    {
        open_cb7_reader(std::fs::File::open(path)?, path)
    }
    #[cfg(not(feature = "cb7"))]
    {
        let _ = path;
        Err(Error::unsupported("cb7 (feature `cb7` is disabled)"))
    }
}

/// [`open_cb7`] for any archive that can be read and sought.
#[cfg(not(feature = "cb7"))]
pub(crate) fn open_cb7_reader<R: std::io::Read + std::io::Seek>(
    _source: R,
    _path: &Path,
) -> Result<Book> {
    Err(Error::unsupported("cb7 (feature `cb7` is disabled)"))
}

#[cfg(feature = "cb7")]
pub(crate) fn open_cb7_reader<R: std::io::Read + std::io::Seek>(
    source: R,
    path: &Path,
) -> Result<Book> {
    use std::io::Read as _;
    // 辞書（LZMA2）・モデル（PPMd）の確保量を、ヘッダーが申告した値のまま
    // 受けると 4 GiB ほどを確保しようとする。上限を渡して、確保の前に断る。
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
        source,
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

// ---------- CBT (tar comic) ----------

/// Open a CBT comic: a tar archive (plain, or gzip-compressed
/// for `.cbt.gz` / `.tar.gz`) of page images plus an optional
/// `ComicInfo.xml`, assembled exactly like CBZ/CB7. The tar
/// reader is hand-written (ustar prefix, GNU long names and pax
/// `path=` records) so no new dependency enters the core; header
/// checksums are verified and every size is capped before use.
pub(crate) const MAX_CBT_FILE_BYTES: u64 = 1024 * 1024 * 1024;

pub(crate) fn open_cbt(path: &Path) -> Result<Book> {
    crate::book::guard(|| open_cbt_unguarded(path))
}

pub(crate) fn open_cbt_unguarded(path: &Path) -> Result<Book> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_CBT_FILE_BYTES {
        return Err(Error::limit_exceeded("cbt file size"));
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() as u64 > MAX_CBT_FILE_BYTES {
        return Err(Error::limit_exceeded("cbt file size"));
    }
    parse_cbt_book(&bytes, path)
}

/// Convert a tar archive of images (`.cbt`) held in memory into a [`Book`]. `path` names the file for error messages and the title.
pub fn parse_cbt_book(bytes: &[u8], path: &Path) -> Result<Book> {
    crate::book::guard(|| parse_cbt_book_unguarded(bytes, path))
}

pub(crate) fn parse_cbt_book_unguarded(bytes: &[u8], path: &Path) -> Result<Book> {
    const MAX_TAR_BYTES: usize = 1024 * 1024 * 1024;
    let owned;
    let data: &[u8] = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut expanded = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(MAX_TAR_BYTES as u64 + 1)
            .read_to_end(&mut expanded)
            .map_err(|_| Error::unsupported("cbt gzip stream"))?;
        if expanded.len() > MAX_TAR_BYTES {
            return Err(Error::limit_exceeded("cbt tar size"));
        }
        owned = expanded;
        &owned
    } else {
        bytes
    };
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut comic_info: Option<String> = None;
    let mut total = 0usize;
    let mut count = 0usize;
    let mut long_name: Option<String> = None;
    let mut pos = 0usize;
    while pos + 512 <= data.len() {
        let header = &data[pos..pos + 512];
        if header.iter().all(|b| *b == 0) {
            break;
        }
        // Verify the header checksum (field counted as spaces)
        // so a non-tar file is rejected instead of misread.
        let stored = tar_octal(&header[148..156]).ok_or(Error::unsupported("cbt tar header"))?;
        let sum: u64 = header
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    u64::from(b' ')
                } else {
                    u64::from(*b)
                }
            })
            .sum();
        let signed_sum: i64 = header
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    i64::from(b' ')
                } else {
                    i64::from(*b as i8)
                }
            })
            .sum();
        if stored != sum && stored as i64 != signed_sum {
            return Err(Error::unsupported("cbt tar checksum"));
        }
        count += 1;
        if count > MAX_ZIP_ENTRIES {
            return Err(Error::limit_exceeded("cbt entry count"));
        }
        let size = tar_size(&header[124..136]).ok_or(Error::unsupported("cbt tar size"))?;
        let typeflag = header[156];
        let name_field = tar_text(&header[0..100]);
        let prefix = if &header[257..262] == b"ustar" {
            tar_text(&header[345..500])
        } else {
            String::new()
        };
        let mut name = if prefix.is_empty() {
            name_field
        } else {
            format!("{prefix}/{name_field}")
        };
        if let Some(long) = long_name.take() {
            name = long;
        }
        let name = name.replace('\\', "/");
        let body_start = pos + 512;
        let body_end = body_start
            .checked_add(size)
            .filter(|end| *end <= data.len())
            .ok_or(Error::missing("cbt entry body"))?;
        let body = &data[body_start..body_end];
        match typeflag {
            b'L' => {
                // GNU long name for the next entry.
                if size > 64 * 1024 {
                    return Err(Error::limit_exceeded("cbt long name"));
                }
                long_name = Some(
                    String::from_utf8_lossy(body)
                        .trim_end_matches('\0')
                        .to_string(),
                );
            }
            b'x' | b'g' => {
                // pax extended header: `len key=value\n` records.
                if size > 1024 * 1024 {
                    return Err(Error::limit_exceeded("cbt pax header"));
                }
                if typeflag == b'x' {
                    if let Some(pax_path) = pax_value(body, "path") {
                        long_name = Some(pax_path);
                    }
                }
            }
            b'0' | 0 => {
                let base = name.rsplit('/').next().unwrap_or(&name);
                let wanted = !name.starts_with("__MACOSX/")
                    && !base.starts_with('.')
                    && !name.ends_with('/');
                if wanted && base.eq_ignore_ascii_case("comicinfo.xml") {
                    if size > 4 * 1024 * 1024 {
                        return Err(Error::limit_exceeded("comicinfo size"));
                    }
                    comic_info = Some(String::from_utf8_lossy(body).into_owned());
                } else if wanted && is_image_name(&name) {
                    if entries.len() >= MAX_CHAPTERS {
                        return Err(Error::limit_exceeded("comic page count"));
                    }
                    if size > MAX_IMAGE_BYTES {
                        return Err(Error::limit_exceeded("cbt entry bytes"));
                    }
                    total = total.saturating_add(size);
                    if total > MAX_TOTAL_IMAGE_BYTES {
                        return Err(Error::limit_exceeded("total image bytes"));
                    }
                    entries.push((name, body.to_vec()));
                }
            }
            _ => {}
        }
        let padded = size.div_ceil(512) * 512;
        pos = body_start
            .checked_add(padded)
            .ok_or(Error::limit_exceeded("cbt tar size"))?;
    }
    if entries.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    comic_book(path, "application/x-cbt", entries, comic_info)
}

pub(crate) fn tar_text(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).trim().to_string()
}

pub(crate) fn tar_octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?;
    let text = text.trim_matches(|c| c == ' ' || c == '\0');
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

/// Tar numeric field: octal, or GNU base-256 when the high bit
/// of the first byte is set.
pub(crate) fn tar_size(field: &[u8]) -> Option<usize> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        let mut value: u128 = u128::from(field[0] & 0x7f);
        for b in &field[1..] {
            value = (value << 8) | u128::from(*b);
            if value > (usize::MAX as u128) {
                return None;
            }
        }
        usize::try_from(value).ok()
    } else {
        usize::try_from(tar_octal(field)?).ok()
    }
}

pub(crate) fn pax_value(body: &[u8], key: &str) -> Option<String> {
    let mut pos = 0usize;
    while pos < body.len() {
        let space = body[pos..].iter().position(|b| *b == b' ')? + pos;
        let len: usize = std::str::from_utf8(&body[pos..space]).ok()?.parse().ok()?;
        if len == 0 || pos + len > body.len() {
            return None;
        }
        let record = &body[space + 1..pos + len];
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(eq) = record.iter().position(|b| *b == b'=') {
            if &record[..eq] == key.as_bytes() {
                return Some(String::from_utf8_lossy(&record[eq + 1..]).into_owned());
            }
        }
        pos += len;
    }
    None
}
