//! Comic archives: CBZ (zip), CB7 (7z) and CBT (tar) into a [`Book`] of
//! fixed-layout image pages.

use crate::book::BookParts;
use crate::book::RenditionSpread;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use crate::book::*;
use crate::formats::{is_image_name, MAX_IMAGE_BYTES};
use crate::image::{guess_image_media_type, image_dimensions, svg_dimensions};
use crate::xml_text::XmlText;

/// CB7（7z）の展開器が使うメモリ（辞書・モデル・ヘッダーの buffer）の上限（KiB）。
/// 7-Zip の既定から最大圧縮までの LZMA2 の辞書は 16〜64 MiB なので、256 MiB に十分収まる。
#[cfg(feature = "cb7")]
pub(crate) const MAX_CB7_DECODER_MEMORY_KIB: usize = 256 * 1024;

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

/// A picture of a kind that is not read, so that it is not taken as a page.
fn is_unread_picture(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".tif", ".tiff", ".heic", ".heif", ".jxl", ".jp2", ".j2k", ".psd", ".ico", ".tga",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// The order of comic pages: natural filename order.
pub(crate) fn page_order(a: &str, b: &str) -> std::cmp::Ordering {
    natural_key(a).cmp(&natural_key(b)).then(a.cmp(b))
}

/// The one rendition of a comic.
pub(crate) fn comic_rendition(media_type: &str) -> PublicationRendition {
    PublicationRendition {
        index: 0,
        media_type: media_type.to_string(),
        layout: Some("pre-paginated".to_string()),
        selected: true,
        ..PublicationRendition::default()
    }
}

/// The bibliographic facts of a comic.
pub(crate) struct ComicFacts {
    pub(crate) title: String,
    /// Comics open right-to-left unless `ComicInfo.xml` says otherwise.
    pub(crate) vertical: bool,
    pub(crate) metadata: Metadata,
}

/// `Year`・`Month`・`Day` を、ある所まで `YYYY`・`YYYY-MM`・`YYYY-MM-DD` にする。暦に無い
/// 月と日は落とす。年が 4 桁の数でなければ、書いてあるとおりの年だけを返す。
fn comic_date(year: String, month: Option<&str>, day: Option<&str>) -> String {
    let number = |text: &str| {
        text.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| text.parse().ok())?
    };
    let Some(of_year) = number(&year).filter(|_| year.len() == 4) else {
        return year;
    };
    let of_year: u32 = of_year;
    let Some(month) = month.and_then(number).filter(|m| (1..=12).contains(m)) else {
        return year;
    };
    let leap = of_year % 4 == 0 && (of_year % 100 != 0 || of_year % 400 == 0);
    let last = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    match day.and_then(number).filter(|d| (1..=last).contains(d)) {
        Some(day) => format!("{year}-{month:02}-{day:02}"),
        None => format!("{year}-{month:02}"),
    }
}

/// `ComicInfo.xml` の、値を読む要素。
const COMIC_INFO_FIELDS: [&str; 18] = [
    "Title",
    "Series",
    "Number",
    "Manga",
    "Writer",
    "Penciller",
    "Inker",
    "Colorist",
    "Letterer",
    "CoverArtist",
    "Editor",
    "LanguageISO",
    "Publisher",
    "Summary",
    "Year",
    "Month",
    "Day",
    "Genre",
];

/// The facts of a comic, from its `ComicInfo.xml` when it has one. `path`
/// names the book when that gives no title.
pub(crate) fn comic_facts(path: &Path, comic_info: Option<&str>) -> ComicFacts {
    let mut title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Comics open right-to-left by default, as in Hayate Reader;
    // ComicInfo `<Manga>No</Manga>` switches to left-to-right.
    let mut vertical = true;
    let mut metadata = Metadata::default();
    if let Some(info) = comic_info {
        let mut reader = quick_xml::Reader::from_str(info);
        let mut capture: Option<String> = None;
        let mut xml = XmlText::default();
        let mut text = String::new();
        let mut series = String::new();
        let mut number = String::new();
        let mut info_title = String::new();
        let [mut year, mut month, mut day] = [const { None::<String> }; 3];
        loop {
            let event = reader.read_event().unwrap_or(quick_xml::events::Event::Eof);
            let closes = match &event {
                quick_xml::events::Event::Start(e) => {
                    let name = e.name();
                    if COMIC_INFO_FIELDS.contains(&name.as_ref()) {
                        capture = Some(name.as_ref().to_string());
                        text.clear();
                    }
                    false
                }
                quick_xml::events::Event::End(e) => capture.as_deref() == Some(e.name().as_ref()),
                quick_xml::events::Event::Eof => true,
                // 値を読んでいない間の字は写さない。文書型宣言の実体は、いつでも覚える。
                other => {
                    if capture.is_some() || matches!(other, quick_xml::events::Event::DocType(_)) {
                        xml.push(&mut text, other);
                    }
                    false
                }
            };
            if let Some(field) = capture.take_if(|_| closes) {
                let value = text.trim().to_string();
                if !value.is_empty() {
                    match Some(field.as_str()) {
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
                                    && metadata.creators.len() <= crate::book::MAX_METADATA_VALUES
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
                        Some("Year") if year.is_none() => year = Some(value),
                        Some("Month") if month.is_none() => month = Some(value),
                        Some("Day") if day.is_none() => day = Some(value),
                        Some("Genre") => {
                            for genre in value.split(',') {
                                let genre = genre.trim();
                                if !genre.is_empty()
                                    && metadata.subjects.len() <= crate::book::MAX_METADATA_VALUES
                                {
                                    metadata.subjects.push(genre.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            if matches!(event, quick_xml::events::Event::Eof) {
                break;
            }
        }
        metadata.date = year.map(|year| comic_date(year, month.as_deref(), day.as_deref()));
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

    ComicFacts {
        title,
        vertical,
        metadata,
    }
}

/// Assemble a comic book (CBZ/CB7) from image entries and an
/// optional ComicInfo.xml text. Entries are sorted in natural
/// filename order; the first page is the cover.
pub(crate) fn comic_book(
    path: &Path,
    media_type: &str,
    mut entries: Vec<(String, Arc<[u8]>)>,
    comic_info: Option<String>,
    warnings: Warnings,
) -> Result<BookParts> {
    entries.retain(|(name, _)| is_cbz_image(name));
    if entries.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    if entries.len() > MAX_SPINE_ITEMS {
        return Err(Error::limit_exceeded("comic page count"));
    }
    entries.sort_by(|a, b| page_order(&a.0, &b.0));

    let ComicFacts {
        title,
        vertical,
        metadata,
    } = comic_facts(path, comic_info.as_deref());

    let mut images: HashMap<String, Arc<[u8]>> = HashMap::new();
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
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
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
            text_map: None,
        });
    }
    if pages.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    let cover = pages.first().and_then(|page| {
        page.image
            .as_ref()
            .map(|image| Cover::new(image.href.clone(), image.media_type.clone()))
    });
    Ok(BookParts {
        title,
        vertical,
        page_progression: if vertical {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        },
        images,
        cover,
        fixed_layout: true,
        rendition: Rendition {
            layout: Some("pre-paginated".to_string()),
            spread: Some(RenditionSpread::Auto),
            ..Rendition::default()
        },
        fixed_layout_pages: pages,
        metadata,
        format: Some(match media_type {
            "application/x-cbz" => crate::formats::Format::Cbz,
            "application/x-cb7" => crate::formats::Format::Cb7,
            _ => crate::formats::Format::Cbt,
        }),
        renditions: vec![comic_rendition(media_type)],
        warnings: warnings.0,
        ..BookParts::default()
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
pub(crate) fn open_cbz(path: &Path, max_image_bytes: usize) -> Result<BookParts> {
    crate::cancel::watched(std::fs::File::open(path)?, |file| {
        open_cbz_reader(file, path, max_image_bytes)
    })
}

/// [`open_cbz`] for any archive that can be read and sought. `path` only
/// names the book (its title) when the comic has no title of its own.
pub(crate) fn open_cbz_reader<R: std::io::Read + std::io::Seek>(
    mut source: R,
    path: &Path,
    max_image_bytes: usize,
) -> Result<BookParts> {
    let holds = source.seek(std::io::SeekFrom::End(0))?;
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut names: Vec<String> = Vec::new();
    let mut comic_info: Option<String> = None;
    // 申告された大きさの合計。読み始める前に、ページ数と画像の合計の上限で断る
    // （すべて読んでから調べると、上限を超える量をメモリに持ってしまう）。
    let mut declared_total = 0u64;
    let mut warnings = Warnings::default();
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
            // `read_resource_shared` が読まない大きすぎる項目は、合計に入れない。
            if entry.size() <= MAX_RESOURCE_BYTES {
                declared_total = declared_total.saturating_add(entry.size());
            }
            if declared_total > max_image_bytes as u64 {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            names.push(name);
        } else if is_unread_picture(&name) {
            warnings.push(BookWarningKind::ResourceUnsupported, Some(&name));
        }
    }
    let comic_info = comic_info.and_then(|name| {
        let info = read_xml_entry(&mut zip, &name).ok();
        if info.is_none() {
            warnings.push(unread_kind(&mut zip, &name, MAX_ENTRY_BYTES), Some(&name));
        }
        info
    });
    let mut entries = Vec::new();
    // 申告を信用しないので、実際に読んだ量でも合計を数え、超えたらその場でやめる。
    let mut total = 0usize;
    // 項目が言う大きさを先に取る量の残り。
    let mut reserve = max_image_bytes as u64;
    for name in names {
        if let Some(bytes) = read_resource_shared(&mut zip, &name, holds, &mut reserve) {
            total = total.saturating_add(bytes.len());
            if total > max_image_bytes {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            entries.push((name, bytes));
        } else {
            warnings.push(
                unread_kind(&mut zip, &name, MAX_RESOURCE_BYTES),
                Some(&name),
            );
        }
    }
    comic_book(path, "application/x-cbz", entries, comic_info, warnings)
}

/// Open a CB7 (comic 7z) with sevenz-rust2 (Apache-2.0, pure
/// Rust; LZMA/LZMA2/Copy coders). Same page assembly and caps
/// as CBZ. Declared entry sizes are not trusted: each entry is
/// read through a bounded reader and the running total is
/// capped. Encrypted archives error out (no password support).
pub(crate) fn open_cb7(path: &Path) -> Result<BookParts> {
    #[cfg(feature = "cb7")]
    {
        crate::cancel::watched(std::fs::File::open(path)?, |file| {
            open_cb7_reader(file, path)
        })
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
) -> Result<BookParts> {
    Err(Error::unsupported("cb7 (feature `cb7` is disabled)"))
}

#[cfg(feature = "cb7")]
pub(crate) fn open_cb7_reader<R: std::io::Read + std::io::Seek>(
    source: R,
    path: &Path,
) -> Result<BookParts> {
    use std::io::Read as _;
    // 辞書（LZMA2）・モデル（PPMd）の確保量を、ヘッダーが申告した値のまま
    // 受けると 4 GiB ほどを確保しようとする。上限を渡して、確保の前に断る。
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
        // 項目の一覧を読む所と、読まずに飛ばす項目の展開も止められるように。
        crate::cancel::Stoppable(source),
        sevenz_rust2::Password::empty(),
        MAX_CB7_DECODER_MEMORY_KIB,
    )
    .map_err(|e| match e {
        sevenz_rust2::Error::MaxMemLimited { .. } => Error::limit_exceeded("cb7 decoder memory"),
        _ => Error::unsupported("cb7 archive"),
    })?;
    let mut entries: Vec<(String, Arc<[u8]>)> = Vec::new();
    let mut comic_info: Option<String> = None;
    let mut total = 0usize;
    let mut count = 0usize;
    let mut failure: Option<Error> = None;
    let mut warnings = Warnings::default();
    let result = reader.for_each_entries(|entry, data| {
        if crate::cancel::is_cancelled() {
            return Ok(false);
        }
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
            if is_unread_picture(&name) {
                warnings.push(BookWarningKind::ResourceUnsupported, Some(&name));
            }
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
        std::io::Read::take(crate::cancel::Stoppable(&mut *data), cap as u64 + 1)
            .read_to_end(&mut bytes)?;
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
            entries.push((name, bytes.into()));
        }
        Ok(true)
    });
    if let Some(err) = failure {
        return Err(err);
    }
    result.map_err(|_| Error::unsupported("cb7 archive"))?;
    comic_book(path, "application/x-cb7", entries, comic_info, warnings)
}

// ---------- CBT (tar comic) ----------

/// Open a CBT comic: a tar archive (plain, or gzip-compressed
/// for `.cbt.gz` / `.tar.gz`) of page images plus an optional
/// `ComicInfo.xml`, assembled exactly like CBZ/CB7. The tar
/// reader is hand-written (ustar prefix, GNU long names and pax
/// `path=` records) so no new dependency enters the core; header
/// checksums are verified and every size is capped before use.
pub(crate) const MAX_CBT_FILE_BYTES: u64 = 1024 * 1024 * 1024;

pub(crate) fn open_cbt(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_cbt_unguarded(path))
}

pub(crate) fn open_cbt_unguarded(path: &Path) -> Result<BookParts> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_CBT_FILE_BYTES {
        return Err(Error::limit_exceeded("cbt file size"));
    }
    let bytes = crate::cancel::read_file(path)?;
    if bytes.len() as u64 > MAX_CBT_FILE_BYTES {
        return Err(Error::limit_exceeded("cbt file size"));
    }
    parse_cbt_book(&bytes, path)
}

/// Convert a tar archive of images (`.cbt`) held in memory into a [`Book`]. `path` names the file for error messages and the title.
pub(crate) fn parse_cbt_book(bytes: &[u8], path: &Path) -> Result<BookParts> {
    crate::book::guard(|| parse_cbt_book_unguarded(bytes, path))
}

pub(crate) fn parse_cbt_book_unguarded(bytes: &[u8], path: &Path) -> Result<BookParts> {
    const MAX_TAR_BYTES: usize = 1024 * 1024 * 1024;
    let owned;
    let data: &[u8] = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut expanded = Vec::new();
        crate::cancel::Stoppable(flate2::read::GzDecoder::new(bytes))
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
    let mut entries: Vec<(String, Arc<[u8]>)> = Vec::new();
    let mut comic_info: Option<String> = None;
    let mut total = 0usize;
    let mut count = 0usize;
    let mut long_name: Option<String> = None;
    let mut warnings = Warnings::default();
    let mut pos = 0usize;
    while pos + 512 <= data.len() {
        crate::cancel::check()?;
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
                    entries.push((name, body.into()));
                } else if wanted && is_unread_picture(&name) {
                    warnings.push(BookWarningKind::ResourceUnsupported, Some(&name));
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
    comic_book(path, "application/x-cbt", entries, comic_info, warnings)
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
