//! Minimal EPUB parser.
//!
//! Scope: zip -> META-INF/container.xml -> OPF -> spine XHTML documents,
//! plus the book's CSS text and image resources. CSS interpretation
//! lives in [`crate::css`]; this module only extracts raw material.

use crate::book::prepare::{self, scan_epub_types, SheetRead};
use crate::book::{
    resolve_toc, BookParts, ChapterMarks, ChapterPart, PICTURE_CHAPTERS_SINCE,
    UNREADABLE_CHAPTERS_SINCE,
};
use crate::data_url::sha1;
use crate::formats::{is_picture_media, picture_xhtml};
use crate::resource::{Heads, Held};
use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::Arc;

use crate::book::*;
use crate::html::*;
use crate::image::image_dimensions;
use crate::info::Protection;
use crate::overlay_data::{OverlayBudget, OverlayBuilder, OverlayData, TextAt};
use crate::package::*;

/// The renditions that `META-INF/container.xml` of an EPUB declares, to choose
/// one with [`OpenOptions::with_rendition_index`](crate::OpenOptions::with_rendition_index).
///
/// Only the container is needed, so the list is returned even when the package
/// document of the default rendition cannot be read, where [`open_info`](crate::open_info)
/// and opening the book fail. No rendition is marked as selected. A `.txt` or
/// `.text` file has none and gives an empty list. The first 64 are listed.
pub fn list_epub_renditions(path: &Path) -> Result<Vec<PublicationRendition>> {
    crate::book::guard(|| list_epub_renditions_unguarded(path))
}

fn list_epub_renditions_unguarded(path: &Path) -> Result<Vec<PublicationRendition>> {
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
    let container = read_xml_entry(&mut zip, "META-INF/container.xml")?;
    let mut renditions = parse_container(&container);
    renditions.truncate(MAX_RENDITIONS);
    enrich_renditions(&mut zip, &mut renditions);
    Ok(renditions)
}

/// Page size declared by an XHTML viewport meta or an SVG
/// viewBox/width/height, when present. The SVG counts only when it is all the
/// page shows: a figure among text does not say how large the page is.
fn xhtml_page_size(xhtml: &str) -> Option<(u32, u32)> {
    let mut reader = quick_xml::Reader::from_str(xhtml);
    let mut svg_size = None;
    // 開いている `svg` の深さと、`head` などの中にいる深さ。
    let (mut svg, mut unseen) = (0usize, 0usize);
    loop {
        match reader.read_event() {
            Ok(
                event @ (quick_xml::events::Event::Start(_) | quick_xml::events::Event::Empty(_)),
            ) => {
                let opens = matches!(event, quick_xml::events::Event::Start(_));
                let (quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) =
                    event
                else {
                    continue;
                };
                if opens {
                    match e.name().as_ref() {
                        "svg" => svg += 1,
                        "head" | "script" | "style" => unseen += 1,
                        _ => {}
                    }
                }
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
                                svg_size.get_or_insert((
                                    parts[2].round() as u32,
                                    parts[3].round() as u32,
                                ));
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
                            svg_size.get_or_insert((w, h));
                        }
                    }
                    "img" if svg == 0 => return None,
                    _ => {}
                }
            }
            Ok(event) if svg == 0 && unseen == 0 && shows_a_letter(&event) => return None,
            Ok(quick_xml::events::Event::End(e)) => match e.name().as_ref() {
                "svg" => svg = svg.saturating_sub(1),
                "head" | "script" | "style" => unseen = unseen.saturating_sub(1),
                _ => {}
            },
            Ok(quick_xml::events::Event::Eof) | Err(_) => return svg_size,
            _ => {}
        }
    }
}

/// `event` が、見える字を持つ字のまとまり（字、CDATA、文字参照）か。空白とゼロ幅の字は見えない。
/// 参照は解いた字で見て、知らない名前は字が見えるとする。
fn shows_a_letter(event: &quick_xml::events::Event<'_>) -> bool {
    use quick_xml::events::Event;
    fn invisible(c: char) -> bool {
        c.is_whitespace() || matches!(c, '\u{200b}' | '\u{feff}')
    }
    match event {
        Event::Text(text) => !text.chars().all(invisible),
        Event::CData(data) => !data.chars().all(invisible),
        // `nbsp` と数値の参照は、字の並びを作らずに答える。
        Event::GeneralRef(name) => match &**name {
            "nbsp" => false,
            name => match name.strip_prefix('#') {
                Some(number) => {
                    crate::xml_text::character_reference(number).is_none_or(|c| !invisible(c))
                }
                None => !crate::xml_text::XmlText::default()
                    .decoded(format!("&{name};"))
                    .chars()
                    .all(invisible),
            },
        },
        _ => false,
    }
}

/// `<img src>` か SVG の `<image href>` の、本の中を指す参照。
fn local_image_reference(e: &quick_xml::events::BytesStart<'_>) -> Option<(&'static str, String)> {
    let (name, reference) = match e.name().as_ref() {
        "img" => ("src", attr(e, "src")?),
        "image" => ("href", attr(e, "href").or_else(|| attr(e, "xlink:href"))?),
        _ => return None,
    };
    let reference = decode_entities(&reference);
    let lower = reference.to_ascii_lowercase();
    let local =
        !lower.starts_with("data:") && !lower.contains("://") && !reference.trim().is_empty();
    local.then_some((name, reference))
}

/// ページの最初の画像の要素と、大きさの決め方。
pub(crate) enum PageImageElement {
    /// SVG の `image`。`stretched` は、その `svg` か `image` が `preserveAspectRatio="none"`。
    Svg { stretched: bool },
    /// `img`。`width`・`height` は属性があるか。
    Img { width: bool, height: bool },
}

/// 最初の `img` か SVG の `image`。
pub(crate) fn page_image_element(xhtml: &str) -> Option<PageImageElement> {
    use quick_xml::events::Event;

    let none = |e: &quick_xml::events::BytesStart<'_>| {
        attr(e, "preserveAspectRatio").is_some_and(|v| v.trim() == "none")
    };
    let mut reader = quick_xml::Reader::from_str(xhtml);
    reader.config_mut().check_end_names = false;
    // 開いている `svg` が引き伸ばすか。
    let mut stretched: Vec<bool> = Vec::new();
    loop {
        let (e, empty) = match reader.read_event() {
            Ok(Event::Start(e)) => (e, false),
            Ok(Event::Empty(e)) => (e, true),
            Ok(Event::End(e)) => {
                if e.name().as_ref() == "svg" {
                    stretched.pop();
                }
                continue;
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => continue,
        };
        if local_image_reference(&e).is_some() {
            return Some(if e.name().as_ref() == "img" {
                PageImageElement::Img {
                    width: attr(&e, "width").is_some(),
                    height: attr(&e, "height").is_some(),
                }
            } else {
                PageImageElement::Svg {
                    stretched: none(&e) || stretched.last() == Some(&true),
                }
            });
        }
        if e.name().as_ref() == "svg" && !empty {
            stretched.push(none(&e));
        }
    }
}

/// First image reference (`<img src>` / SVG `<image href>`) in a
/// page document, resolved against the page href. External and
/// data: references are skipped.
fn first_page_image_href(xhtml: &str, page_href: &str) -> Option<String> {
    let base = crate::html::Base::of_chapter(page_href, xhtml);
    let mut reader = quick_xml::Reader::from_str(xhtml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                if let Some((name, mut reference)) = local_image_reference(&e) {
                    if let Some(base) = &base {
                        reference = base.attribute(name, &reference, false).into_owned();
                    }
                    // 本の外の `<base>` の下の参照は、本の画像ではない。
                    if !crate::book::is_outside_url(&reference) {
                        return Some(resolve(page_href, &reference));
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// 画像を 1 枚置くだけでは中身が失われるページか。見える字（SVG の `<text>` を含む）があるか、
/// 画像が 2 枚以上あれば `true`。読み切れない文書も、字を失わないほうに倒して `true`。
/// `head`・`script`・`style`、SVG の `title`・`desc`・`metadata`、`hidden` か
/// `style` で隠した要素の中の字と、`noscript`・`audio`・`video`・`object` の代わりの字は数えない。
/// SVG の図形（`a` と `defs` の中の物は除く）と `foreignObject` があるページも `true`。
fn page_has_more_than_image(xhtml: &str) -> bool {
    use quick_xml::events::Event;

    // 閉じていないタグを探して遡る深さの上限。壊れた文書で手間が文の長さの 2 乗にならないようにする。
    const MAX_UNCLOSED: usize = 64;
    let mut reader = quick_xml::Reader::from_str(xhtml);
    reader.config_mut().check_end_names = false;
    // 開いている要素と、その中で効く指定。祖先のぶんは子へ引き継ぎ、遡って調べ直さない。
    #[derive(Clone, Copy, Default)]
    struct Within {
        /// 中の字が見えない。
        hidden: bool,
        /// `svg` の中。
        svg: bool,
        /// `a` や `defs` などの中。
        undrawn: bool,
    }
    let mut open: Vec<(String, Within)> = Vec::new();
    let mut images = 0usize;
    // `a` の中の図形は押せる所を示すだけ、`defs` などの中の図形は描かれない。
    let draws = |name: &str, within: Within| {
        let shape = matches!(
            name,
            "rect" | "path" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
        );
        (shape || name == "foreignObject") && within.svg && !within.undrawn
    };
    loop {
        // 取り消されたら、途中の答えは呼んだ側が捨てる。
        if crate::cancel::is_cancelled() {
            return true;
        }
        let within = open.last().map(|(_, within)| *within).unwrap_or_default();
        let hidden = within.hidden;
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                images += usize::from(local_image_reference(&e).is_some());
                let name = e.name().as_ref().to_string();
                if !hidden && draws(&name, within) {
                    return true;
                }
                let svg = within.svg || name == "svg";
                let hides = match svg {
                    true => crate::fixed_links::hides_in_svg(&name, &e),
                    false => crate::fixed_links::hides(&name, &e),
                };
                let hidden = hidden || hides;
                let within = Within {
                    hidden,
                    svg,
                    undrawn: within.undrawn
                        || matches!(
                            name.as_str(),
                            "a" | "defs" | "clipPath" | "mask" | "pattern" | "marker" | "symbol"
                        ),
                };
                open.push((name, within));
            }
            Ok(Event::Empty(e)) => {
                if !hidden && draws(e.name().as_ref(), within) {
                    return true;
                }
                images += usize::from(local_image_reference(&e).is_some());
            }
            Ok(Event::End(e)) => {
                let name = e.name();
                if let Some(back) = open
                    .iter()
                    .rev()
                    .take(MAX_UNCLOSED)
                    .position(|(open, _)| open == name.as_ref())
                {
                    open.truncate(open.len() - back - 1);
                }
            }
            Ok(event) if !hidden && shows_a_letter(&event) => return true,
            Ok(Event::Eof) => return images > 1,
            Err(_) => return true,
            _ => {}
        }
        if images > 1 {
            return true;
        }
    }
}

/// Open the EPUB file at `path`.
pub(crate) fn open_epub_path(path: &Path, options: &OpenOptions) -> Result<BookParts> {
    let file = std::fs::File::open(path)?;
    crate::cancel::watched(file, |file| open_epub_archive(file, options))
}

/// Open an EPUB held in memory, with the same checks as a file.
pub(crate) fn open_epub_bytes(bytes: &[u8], options: &OpenOptions) -> Result<BookParts> {
    crate::book::guard(|| open_epub_archive(std::io::Cursor::new(bytes), options))
}

/// Reads a font, up to the size the archive declares for it. An entry that
/// turns out to be longer than it says is treated as one that cannot be read,
/// so that what is expanded stays in step with what was counted.
fn read_declared_font<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Option<Vec<u8>> {
    let file = zip.by_name(name).ok()?;
    let declared = file.size();
    if declared > MAX_RESOURCE_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    let read = crate::cancel::Stoppable(file)
        .take(declared + 1)
        .read_to_end(&mut buf);
    #[cfg(test)]
    tests_expanded::add(buf.len());
    read.ok()?;
    (buf.len() as u64 <= declared).then_some(buf)
}

#[cfg(test)]
mod base_element_tests;
/// How much the reading of fonts has expanded, for the tests.
#[cfg(test)]
mod style_font_tests;
#[cfg(test)]
pub(crate) mod tests_expanded {
    thread_local! {
        static BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub(super) fn add(len: usize) {
        BYTES.set(BYTES.get() + len);
    }
    pub(crate) fn take() -> usize {
        BYTES.replace(0)
    }
}

/// The EPUB reader proper: the same for a file and for bytes in memory.
pub(crate) fn open_epub_archive<R: Read + Seek>(
    mut source: R,
    options: &OpenOptions,
) -> Result<BookParts> {
    let holds = source.seek(std::io::SeekFrom::End(0))?;
    let mut zip = zip::ZipArchive::new(source).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }

    // container.xml -> renditions -> selected OPF path
    let LocatedPackage {
        renditions,
        selected: selected_rendition,
        opf_path,
        opf,
    } = locate_package(&mut zip, options)?;

    let Package {
        title,
        mut metadata,
        manifest,
        spine,
        spine_unknown,
        spine_toc,
        spine_cfi_step,
        cover_id,
        fixed_layout,
        rtl_spine,
        page_progression,
        progression_declared: _,
        rendition,
        guide_raw,
        unique_id,
        overlay_durations,
    } = parse_package(&opf)?;
    let media = manifest
        .values()
        .any(|item| crate::resource::is_media(&item.media));
    let encryption = read_xml_entry(&mut zip, "META-INF/encryption.xml").ok();
    let encrypted = encryption
        .as_deref()
        .map(|xml| encrypted_paths(xml, &opf_path))
        .unwrap_or_default();
    let obfuscated = encryption
        .as_deref()
        .map(|xml| parse_encryption(xml, &opf_path))
        .unwrap_or_default();

    // 保護と表紙の印は、資源を読む前に決める。書誌だけ読む道と同じ順で頭を見るので、
    // 見る量が上限に着いても答えが割れない。
    let mut heads = Heads::new();
    let protection = protection_of(
        &encrypted,
        &opf_path,
        &manifest,
        spine.iter().map(|(idref, ..)| idref.as_str()),
        fixed_layout,
        |name, kind| heads.plain(&mut zip, name, kind) != Some(true),
    )?;
    let cover_sealed = cover_is_sealed(
        &mut heads,
        &mut zip,
        &encrypted,
        &opf_path,
        &manifest,
        cover_id.as_deref(),
    );

    let mut warnings = Warnings::default();

    // Collect CSS text; scan it for writing-mode. manifest に書かれた順に
    // 集める（CSS は後に書いたものが勝つので、順が表示を決める）。
    let ManifestCss {
        all: mut css_all,
        files: mut css_files,
        vertical: mut css_vertical,
        unread,
    } = read_manifest_css(&mut zip, &opf_path, &manifest)?;
    for href in &unread {
        warnings.push(unread_kind(&mut zip, href, MAX_ENTRY_BYTES), Some(href));
    }

    // Collect font resources.
    let mut fonts: HashMap<String, Arc<Vec<u8>>> = HashMap::new();
    let mut total_font_bytes = 0usize;
    // 宣言の大きさで見て読んだ量。読めなかった字体の分も数え、展開する量を上限の 2 倍までにする。
    let mut expanded_font_bytes = 0usize;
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
            if item.href.contains("://") {
                continue;
            }
            // 暗号のままのバイト列は持たない。一覧に載っていても中身が字体なら持つ。
            crate::cancel::check()?;
            if encrypted.contains(&full) && heads.plain(&mut zip, &full, Held::Font) == Some(false)
            {
                warnings.push(BookWarningKind::ResourceUnsupported, Some(&full));
                continue;
            }
            // Fonts are counted in the order of the manifest, and one that
            // would go past the limit is left out, without being read when its
            // declared size already says so.
            let limit = options.font_byte_limit();
            let past_limit = BookWarningKind::LimitReached(crate::Limit::FontBytes);
            let declared = zip.by_name(&full).ok().map(|file| file.size());
            if let Some(declared) = declared.filter(|size| *size <= MAX_RESOURCE_BYTES) {
                let declared = declared as usize;
                if total_font_bytes.saturating_add(declared) > limit
                    || expanded_font_bytes.saturating_add(declared) > limit.saturating_mul(2)
                {
                    warnings.push(past_limit, Some(&full));
                    continue;
                }
                expanded_font_bytes += declared;
            }
            if let Some(mut buf) = read_declared_font(&mut zip, &full) {
                if total_font_bytes + buf.len() > limit {
                    warnings.push(past_limit, Some(&full));
                    continue;
                }
                total_font_bytes += buf.len();
                if let (Some(algo), Some(uid)) = (obfuscated.get(&full), unique_id.as_deref()) {
                    deobfuscate_font(&mut buf, *algo, uid);
                }
                fonts.insert(full, Arc::new(buf));
            } else {
                warnings.push(
                    unread_kind(&mut zip, &full, MAX_RESOURCE_BYTES),
                    Some(&full),
                );
            }
        }
    }

    // シートの `data:` の字体。CSS は名前に置き換えた物を持つ。
    let mut data_fonts =
        crate::chapter_fonts::DataFonts::new(total_font_bytes, options.font_byte_limit());
    let mut renamed = false;
    for (href, css) in &mut css_files {
        let before = css.len();
        data_fonts.take(href, css);
        renamed |= css.len() != before;
    }
    if renamed {
        css_all.clear();
        for (_, css) in &css_files {
            css_all.push_str(css);
            css_all.push('\n');
        }
    }
    data_fonts.add_to(&mut fonts, &mut warnings);

    // Collect image resources.
    let mut images: HashMap<String, Arc<[u8]>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    // 項目が言う大きさを先に取る量の残り。
    let mut reserve = options.image_byte_limit() as u64;
    for item in manifest.values() {
        let item = effective_item(&manifest, item);
        if item.media.starts_with("image/") {
            let full = resolve(&opf_path, &item.href);
            if images.contains_key(&full) {
                continue;
            }
            crate::cancel::check()?;
            if encrypted.contains(&full) && heads.plain(&mut zip, &full, Held::Image) == Some(false)
            {
                warnings.push(BookWarningKind::ResourceUnsupported, Some(&full));
                continue;
            }
            if let Some(buf) = read_resource_shared(&mut zip, &full, holds, &mut reserve) {
                total_image_bytes += buf.len();
                if total_image_bytes > options.image_byte_limit() {
                    return Err(Error::limit_exceeded("total image size"));
                }
                images.insert(full, buf);
            } else if !item.href.contains("://") {
                warnings.push(
                    unread_kind(&mut zip, &full, MAX_RESOURCE_BYTES),
                    Some(&full),
                );
            }
        }
    }

    for idref in &spine_unknown {
        warnings.push(BookWarningKind::ChapterMissing, Some(idref));
    }
    for (idref, ..) in &spine {
        if manifest.contains_key(idref) {
            let item = effective_item(&manifest, &manifest[idref]);
            if !is_chapter_media(&item.media) && !is_picture_media(&item.media) {
                let href = resolve(&opf_path, &item.href);
                warnings.push(BookWarningKind::ResourceUnsupported, Some(&href));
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
            .map(|(idref, linear, _properties, id)| (idref.as_str(), *linear, id.as_deref())),
    ) {
        crate::cancel::check()?;
        if chapters.len() >= options.chapter_limit() {
            return Err(Error::limit_exceeded("chapter count"));
        }
        let read = if !entry.picture {
            read_entry(&mut zip, &entry.href)
        } else if zip.index_for_name(&entry.href).is_some() {
            // 絵の中身は上で画像として読んである。
            Ok(picture_xhtml(&entry.href))
        } else {
            Err(Error::missing("spine image"))
        };
        // 読めない章も章の列に残し、番号がずれないようにする。
        let (xhtml, unreadable) = match read {
            Ok(xhtml) => (xhtml, None),
            Err(error) => {
                let kind = match unread_kind(&mut zip, &entry.href, MAX_ENTRY_BYTES) {
                    BookWarningKind::ResourceMissing => BookWarningKind::ChapterMissing,
                    other => other,
                };
                warnings.push(kind, Some(&entry.href));
                // 開いた後に読み直すことは無いので、一時の失敗の種類は残さない。
                let kind = match error.kind() {
                    crate::ErrorKind::Io => crate::ErrorKind::Corrupt,
                    kind => kind,
                };
                (String::new(), Some(kind))
            }
        };
        total_chapter_bytes += xhtml.len();
        if total_chapter_bytes > options.chapter_byte_limit() {
            return Err(Error::limit_exceeded("total chapter size"));
        }
        let (semantic_types, types_left_out) = scan_epub_types(&xhtml);
        if types_left_out {
            warnings.push(
                BookWarningKind::LimitReached(crate::Limit::MetadataEntries),
                None,
            );
        }
        // 絵の章の本文は `href` から作るので、項目の印は持たない。読めない章に印を付けると、
        // 読めた時と保存の鍵が同じになる。
        let entry_stamp = (!entry.picture && unreadable.is_none())
            .then(|| zip.index_for_name(&entry.href))
            .flatten()
            .and_then(|at| zip.by_index_data(at).ok())
            .map(|found| (found.crc32(), found.size()));
        let added_in = if unreadable.is_some() {
            UNREADABLE_CHAPTERS_SINCE
        } else if entry.picture {
            PICTURE_CHAPTERS_SINCE
        } else {
            0
        };
        let marks = ChapterMarks {
            entry_stamp,
            unreadable,
            svg_text: entry.svg,
            picture: entry.picture,
            added_in,
        };
        chapters.push(ChapterPart {
            marks,
            href: entry.href,
            xhtml: xhtml.into(),
            semantic_types,
            linear: entry.linear,
            spine_index: entry.spine_index,
            idref: Some(entry.idref),
            continued: false,
            itemref_id: entry.itemref_id,
        });
    }

    // Per-chapter stylesheets: linked sheets and <style>
    // elements in document order, internal @import expanded.
    // A chapter that declares none falls back to the book-wide
    // CSS (None). Sheets pulled in here join css_files so
    // @font-face resolution sees them too.
    let prepared = prepare::chapter_css(
        &chapters,
        &mut css_files,
        &mut data_fonts,
        &mut warnings,
        &mut |href| read_sheet(&mut zip, href),
        true,
    )?;
    css_vertical |= prepared.vertical;
    data_fonts.add_to(&mut fonts, &mut warnings);
    let chapter_css = prepared.chapter_css;
    let font_orders = prepared.font_orders;

    let cover = manifest.cover_item(cover_id.as_deref()).and_then(|item| {
        let item = cover_effective_item(&manifest, item);
        let mut cover = Cover::new(resolve(&opf_path, &item.href), item.media.clone());
        if zip.index_for_name(&cover.href).is_none() {
            warnings.push(BookWarningKind::ResourceMissing, Some(&cover.href));
            return None;
        }
        cover.encrypted = cover_sealed;
        Some(cover)
    });

    let chapter_hrefs: Vec<&str> = chapters.iter().map(|c| c.href.as_str()).collect();
    let (toc, landmarks, page_list) = load_toc(
        &mut zip,
        &opf_path,
        &manifest,
        spine_toc.as_deref(),
        &chapter_hrefs,
        &mut warnings,
    );
    let guide = resolve_guide(guide_raw, &opf_path, &chapter_hrefs);
    let (media_overlays, overlays_cut) = load_media_overlays(
        &mut zip,
        &opf_path,
        &manifest,
        &chapters,
        &overlay_durations,
        &mut warnings,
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
            .filter_map(|(spine_index, (idref, linear, properties, _id))| {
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
                    .or(rendition.viewport.map(|s| (s.width, s.height)))
                    .or_else(|| {
                        image
                            .as_ref()
                            .and_then(|img| Some((img.width?, img.height?)))
                    });
                let has_more_than_image = !item.media.starts_with("image/")
                    && image.is_some()
                    && chapter_index
                        .is_some_and(|ci| page_has_more_than_image(&chapters[ci].xhtml));
                // 混在の本の流し込みの項目は、1 枚の紙に切らず、アプリが章として組む。
                let says = |name: &str| properties.split_whitespace().any(|prop| prop == name);
                let reflowable = says("rendition:layout-reflowable")
                    || (rendition.layout.as_deref() == Some("reflowable")
                        && !says("rendition:layout-pre-paginated"));
                Some(FixedLayoutPage {
                    has_more_than_image,
                    reflowable,
                    stretched: Default::default(),
                    spine_index,
                    chapter_index,
                    href,
                    idref: Some(idref.clone()),
                    linear: *linear,
                    width: declared.map(|d| d.0),
                    height: declared.map(|d| d.1),
                    image,
                    page_spread,
                    text_map: None,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    for page in &fixed_layout_pages {
        if let Some(chapter) = page.chapter_index.and_then(|i| chapters.get_mut(i)) {
            chapter.marks.svg_text |= !page.reflowable && !chapter.marks.picture;
        }
    }

    fill_identifier(&mut zip, &mut metadata);

    let mut content_features: Vec<String> = manifest
        .values()
        .flat_map(|item| item.properties.split_whitespace().map(str::to_string))
        .collect();
    content_features.sort();
    content_features.dedup();
    let vertical =
        crate::direction::is_vertical(css_vertical, rtl_spine, metadata.language.as_deref());
    Ok(BookParts {
        media,
        layered_css: false,
        font_orders,
        title,
        chapters,
        vertical,
        page_progression,
        css: css_all,
        css_files,
        chapter_css,
        fonts,
        images,
        toc,
        metadata,
        cover,
        fixed_layout,
        landmarks,
        page_list,
        guide,
        rendition,
        media_overlays,
        overlays_cut,
        spine_cfi_step,
        fixed_layout_pages,
        renditions,
        selected_rendition,
        content_features,
        format: Some(crate::formats::Format::Epub),
        protection,
        warnings: warnings.0,
    })
}

/// The publication identifier of `META-INF/metadata.xml`, for a package
/// document that declares none.
pub(crate) fn fill_identifier<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    metadata: &mut Metadata,
) {
    if metadata.identifier.is_some() {
        return;
    }
    let Ok(xml) = read_xml_entry(zip, "META-INF/metadata.xml") else {
        return;
    };
    let mut reader = quick_xml::Reader::from_str(&xml);
    let mut capture: Option<String> = None;
    let mut xml_text = crate::xml_text::XmlText::capped(MAX_METADATA_VALUE_BYTES);
    let mut text = String::new();
    loop {
        let event = reader.read_event().unwrap_or(quick_xml::events::Event::Eof);
        let closes = match &event {
            quick_xml::events::Event::Start(e) => {
                if e.name().as_ref().ends_with("identifier") {
                    capture = Some(e.name().as_ref().to_string());
                    text.clear();
                }
                false
            }
            quick_xml::events::Event::End(e) => capture.as_deref() == Some(e.name().as_ref()),
            quick_xml::events::Event::Eof => true,
            // 値を読んでいない間の字は写さない。文書型宣言の実体は、いつでも覚える。
            other => {
                if capture.is_some() || matches!(other, quick_xml::events::Event::DocType(_)) {
                    xml_text.push(&mut text, other);
                }
                false
            }
        };
        if capture.take_if(|_| closes).is_some() {
            let value = text.trim();
            if !value.is_empty() && value.len() <= MAX_METADATA_VALUE_BYTES {
                metadata.identifier = Some(value.to_string());
                return;
            }
        }
        if matches!(event, quick_xml::events::Event::Eof) {
            return;
        }
    }
}

/// `Drm` when a document of the spine is among the `encrypted` paths and is
/// `sealed`, that is, does not start like a plain one, or, in a fixed-layout
/// book, whose pages are pictures, an image of the manifest is. `sealed` is only
/// asked about listed paths.
pub(crate) fn protection_of<'a>(
    encrypted: &std::collections::HashSet<String>,
    opf_path: &str,
    manifest: &Manifest,
    spine: impl Iterator<Item = &'a str>,
    fixed_layout: bool,
    mut sealed: impl FnMut(&str, Held) -> bool,
) -> Result<Protection> {
    if encrypted.is_empty() {
        return Ok(Protection::Unprotected);
    }
    let mut is_encrypted = |item: &ManifestItem| {
        let path = resolve(opf_path, &item.href);
        let kind = if item.media.starts_with("image/") {
            Held::Image
        } else {
            Held::Document
        };
        encrypted.contains(&path) && sealed(&path, kind)
    };
    let pages = spine
        .filter_map(|idref| manifest.get(idref))
        .map(|item| effective_item(manifest, item));
    let pictures = manifest
        .values()
        .filter(|_| fixed_layout)
        .map(|item| effective_item(manifest, item))
        .filter(|item| item.media.starts_with("image/"));
    for item in pages.chain(pictures) {
        crate::cancel::check()?;
        if is_encrypted(item) {
            return Ok(Protection::Drm);
        }
    }
    Ok(Protection::Unprotected)
}

/// `href` を画像として載せる項目が、一覧表にあるか。開く道が持つ画像はこれだけ。
pub(crate) fn is_listed_image(opf_path: &str, manifest: &Manifest, href: &str) -> bool {
    manifest
        .values()
        .map(|item| effective_item(manifest, item))
        .filter(|item| item.media.starts_with("image/"))
        .any(|item| resolve(opf_path, &item.href) == href)
}

/// 表紙が暗号のままか。暗号の一覧に載っていて、頭が画像のものでないとき。
pub(crate) fn cover_is_sealed<R: Read + Seek>(
    heads: &mut Heads,
    zip: &mut zip::ZipArchive<R>,
    encrypted: &std::collections::HashSet<String>,
    opf_path: &str,
    manifest: &Manifest,
    cover_id: Option<&str>,
) -> bool {
    let Some(item) = manifest.cover_item(cover_id) else {
        return false;
    };
    let href = resolve(opf_path, &cover_effective_item(manifest, item).href);
    encrypted.contains(&href)
        && !(is_listed_image(opf_path, manifest, &href)
            && heads.plain(zip, &href, Held::Image) == Some(true))
}

/// The archive paths that `encryption.xml` encrypts with an algorithm that is
/// not font obfuscation.
pub(crate) fn encrypted_paths(xml: &str, opf_path: &str) -> std::collections::HashSet<String> {
    let obfuscated = parse_encryption(xml, opf_path);
    let mut paths = std::collections::HashSet::new();
    let mut reader = quick_xml::Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                if e.name().as_ref().rsplit(':').next() == Some("CipherReference") {
                    if let Some(uri) = attr(&e, "URI") {
                        let uri = decode_entities(&uri);
                        for path in [
                            resolve(opf_path, &uri),
                            normalize_str(&percent_decode(&uri)),
                        ] {
                            if !obfuscated.contains_key(&path) {
                                paths.insert(path);
                            }
                        }
                    }
                }
                if paths.len() > MAX_MANIFEST_ITEMS {
                    break;
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    paths
}

/// SMIL の `audio` の行き先。本の外の URL は、書かれたまま残す。
fn audio_name(smil_href: &str, src: &str) -> String {
    if crate::book::is_outside_url(src) {
        src.to_string()
    } else {
        resolve(smil_href, src)
    }
}

/// 字体の難読化を解く鍵と、頭から解くバイト数。
pub(crate) type ObfuscationKey = (Arc<[u8]>, u64);

/// 資源を後から読むときに要る、本の一覧表と暗号の一覧の中身。
pub(crate) struct ResourceFacts {
    /// 暗号化されていて、解けない項目。
    pub(crate) sealed: std::collections::HashSet<String>,
    /// 項目の種類。
    pub(crate) types: HashMap<String, String>,
    /// 難読化した項目の、鍵と解くバイト数。
    pub(crate) keys: HashMap<String, ObfuscationKey>,
}

/// パッケージ文書 `opf_path` と `encryption.xml` を読む。
pub(crate) fn resource_facts<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
) -> Result<ResourceFacts> {
    let opf = read_xml_entry(zip, opf_path)?;
    let package = parse_package(&opf)?;
    let types = package
        .manifest
        .values()
        .map(|item| (resolve(opf_path, &item.href), item.media.clone()))
        .collect();
    let mut facts = ResourceFacts {
        sealed: Default::default(),
        types,
        keys: HashMap::new(),
    };
    // 暗号の一覧があるのに読めなければ、何が暗号か分からないので、渡さない。
    if zip.index_for_name("META-INF/encryption.xml").is_none() {
        return Ok(facts);
    }
    let encryption = read_xml_entry(zip, "META-INF/encryption.xml")?;
    facts.sealed = encrypted_paths(&encryption, opf_path);
    let (mut idpf, mut adobe) = (None, None);
    for (path, algorithm) in parse_encryption(&encryption, opf_path) {
        let made = match algorithm {
            Obfuscation::Idfp => &mut idpf,
            Obfuscation::Adobe => &mut adobe,
        };
        let key = made.get_or_insert_with(|| {
            let uid = package.unique_id.as_deref()?;
            let (key, count) = obfuscation_key(algorithm, uid)?;
            Some((key.into(), count as u64))
        });
        match key {
            Some(key) => {
                facts.keys.insert(path, key.clone());
            }
            None => {
                facts.sealed.insert(path);
            }
        }
    }
    Ok(facts)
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
    let Some((key, count)) = obfuscation_key(algo, unique_id) else {
        return;
    };
    for (i, byte) in bytes.iter_mut().take(count).enumerate() {
        *byte ^= key[i % key.len()];
    }
}

/// 難読化を解く鍵と、頭から解くバイト数。識別子から鍵を作れなければ `None`。
fn obfuscation_key(algo: Obfuscation, unique_id: &str) -> Option<(Vec<u8>, usize)> {
    Some(match algo {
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
                return None;
            }
            let key: Vec<u8> = (0..cleaned.len())
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&cleaned[i..i + 2], 16).ok())
                .collect();
            if key.is_empty() {
                return None;
            }
            (key, 1024)
        }
    })
}

/// Load the table of contents (EPUB 3 nav first, NCX fallback),
/// plus landmarks and page-list from the nav document.
pub(crate) fn load_toc<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
    spine_toc: Option<&str>,
    chapter_hrefs: &[&str],
    warnings: &mut Warnings,
) -> (Vec<TocEntry>, Vec<TocEntry>, Vec<TocEntry>) {
    let source = read_toc_source(zip, opf_path, manifest, spine_toc);
    if let Some(href) = &source.unreadable {
        warnings.push(BookWarningKind::TocUnreadable, Some(href));
    }
    if source.base_left_out {
        warnings.push(
            BookWarningKind::LimitReached(crate::Limit::BaseReferences),
            Some(&source.nav_base),
        );
    }
    if [&source.toc, &source.landmarks, &source.page_list]
        .iter()
        .any(|entries| entries.len() > MAX_TOC_ENTRIES)
    {
        warnings.push(
            BookWarningKind::LimitReached(crate::Limit::TocEntries),
            None,
        );
    }
    let toc = resolve_toc(source.toc, &source.toc_base, chapter_hrefs);
    let landmarks = resolve_toc(source.landmarks, &source.nav_base, chapter_hrefs);
    let page_list = resolve_toc(source.page_list, &source.nav_base, chapter_hrefs);
    // An entry of the contents that names no chapter leads nowhere. Landmarks
    // and page lists often name documents outside the reading order (the
    // contents page itself), so those count only when the file is not there.
    let nowhere = |entry: &TocEntry| {
        entry.chapter_index.is_none()
            && !entry.href.is_empty()
            && !entry.href.starts_with("//")
            && crate::book::url_scheme(&entry.href).is_none()
    };
    for entry in toc.iter().filter(|entry| nowhere(entry)) {
        warnings.push(BookWarningKind::TocTargetMissing, Some(&entry.href));
    }
    for entry in landmarks.iter().chain(&page_list) {
        if nowhere(entry) && zip.index_for_name(&entry.href).is_none() {
            warnings.push(BookWarningKind::TocTargetMissing, Some(&entry.href));
        }
    }
    (toc, landmarks, page_list)
}

/// Resolve EPUB 2 guide references against chapters.
pub(crate) fn resolve_guide(
    raw: Vec<(String, String, String)>,
    opf_path: &str,
    chapter_hrefs: &[&str],
) -> Vec<GuideEntry> {
    raw.into_iter()
        .map(|(kind, title, href)| {
            let entries = resolve_toc(
                vec![(title.clone(), href, 0, None)],
                opf_path,
                chapter_hrefs,
            );
            let entry = entries.into_iter().next();
            GuideEntry {
                kind,
                title,
                href: entry.as_ref().map(|e| e.href.clone()).unwrap_or_default(),
                fragment: entry.as_ref().and_then(|e| e.fragment.clone()),
                chapter_index: entry.as_ref().and_then(|e| e.chapter_index),
            }
        })
        .collect()
}

/// Parse a SMIL clock value (`1:02:03.5`, `02:03.5`, `12.5s`,
/// `500ms`, `2min`, `1h`) into milliseconds.
pub(crate) fn parse_clock_ms(value: &str) -> Option<u64> {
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

const MAX_CLIPS: usize = 100_000;
/// `seq` の入れ子で `epub:type` を控える段の数と、1 つの値の長さ。
const MAX_OVERLAY_DEPTH: usize = 16;
const MAX_OVERLAY_TYPE_BYTES: usize = 256;

#[derive(Default)]
struct SmilClips {
    data: OverlayData,
    truncated: bool,
    broken: bool,
}

/// SMIL の `par` を区切りにする。`par` の中の `text` と `audio` は、どちらが先でもよい。
/// `budget` が尽きれば、そこまでの区切りで終える。
fn smil_clips(
    smil: &str,
    smil_href: &str,
    chapters: &HashMap<&str, usize>,
    budget: &mut OverlayBudget,
) -> SmilClips {
    let mut found = SmilBuild::default();
    let mut reader = quick_xml::Reader::from_str(smil);
    // 開いている `body` と `seq` の、いちばん内側の `epub:type` を持つ要素とその深さ。
    let mut structure: (Option<u32>, usize) = (None, 0);
    let mut open: Vec<(Option<u32>, usize)> = Vec::new();
    // 今の `par`: `epub:type`、指す先、音声。
    let mut in_par = false;
    let mut par_type: Option<String> = None;
    let mut fragment = None;
    let mut text = TextAt::Own;
    let mut audio = None;
    // 区切りはたいてい同じファイルを続けて指すので、直前の名前の解決を使い回す。
    let mut last_file: Option<(String, TextAt)> = None;
    loop {
        let event = reader.read_event();
        let (element, empty) = match &event {
            Ok(quick_xml::events::Event::Start(e)) => (Some(e), false),
            Ok(quick_xml::events::Event::Empty(e)) => (Some(e), true),
            Ok(quick_xml::events::Event::End(e)) => {
                match e.name().as_ref().rsplit(':').next().unwrap_or("") {
                    "seq" | "body" => {
                        if let Some(around) = open.pop() {
                            structure = around;
                        }
                    }
                    "par" => {
                        in_par = false;
                        if let Some(audio) = audio.take() {
                            found.push(
                                audio,
                                (fragment.take(), std::mem::take(&mut text)),
                                par_type.take(),
                                structure.0,
                                budget,
                            );
                        }
                    }
                    _ => {}
                }
                (None, false)
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(_) => {
                found.broken = true;
                break;
            }
            _ => (None, false),
        };
        if found.truncated || budget.is_spent() {
            break;
        }
        let Some(e) = element else { continue };
        let kind = || {
            attr(e, "epub:type").map(|value| {
                let mut value = decode_entities(&value);
                truncate_to_char_boundary(&mut value, MAX_OVERLAY_TYPE_BYTES);
                value
            })
        };
        match e.name().as_ref().rsplit(':').next().unwrap_or("") {
            "seq" | "body" if !empty => {
                open.push(structure);
                if let Some(kind) = kind().filter(|_| structure.1 < MAX_OVERLAY_DEPTH) {
                    if let Some(node) = found.builder.node(&kind, structure.0, budget) {
                        structure = (Some(node), structure.1 + 1);
                    }
                }
            }
            "par" if !empty => {
                in_par = true;
                (par_type, fragment, audio) = (kind(), None, None);
                text = TextAt::Own;
            }
            "text" => {
                let src = attr(e, "src").map(|s| decode_entities(&s));
                let src = src.as_deref().unwrap_or("");
                let (file, id) = src.split_once('#').unwrap_or((src, ""));
                fragment = Some(percent_decode(id));
                text = if file.is_empty() {
                    TextAt::Own
                } else {
                    match &last_file {
                        Some((named, at)) if named == file => *at,
                        _ => {
                            let at = chapters
                                .get(resolve(smil_href, file).as_str())
                                .map_or(TextAt::Outside, |&chapter| TextAt::Chapter(chapter));
                            last_file = Some((file.to_string(), at));
                            at
                        }
                    }
                };
            }
            "audio" => {
                let clip = SmilAudio {
                    href: attr(e, "src")
                        .map(|s| audio_name(smil_href, &decode_entities(&s)))
                        .unwrap_or_default(),
                    begin: attr(e, "clipBegin").and_then(|v| parse_clock_ms(&v)),
                    end: attr(e, "clipEnd").and_then(|v| parse_clock_ms(&v)),
                };
                if in_par {
                    audio.get_or_insert(clip);
                } else {
                    // `par` の外の `audio` は形が違うが、直前の `text` の区切りとして残す。
                    found.push(clip, (fragment.clone(), text), None, structure.0, budget);
                }
            }
            _ => {}
        }
    }
    // 閉じていない `par` は、読めた分を区切りにする。
    if let Some(audio) = audio {
        found.push(audio, (fragment, text), None, structure.0, budget);
    }
    SmilClips {
        data: found.builder.finish(),
        truncated: found.truncated,
        broken: found.broken,
    }
}

struct SmilAudio {
    href: String,
    begin: Option<u64>,
    end: Option<u64>,
}

/// 読んでいる途中の SMIL。
#[derive(Default)]
struct SmilBuild {
    builder: OverlayBuilder,
    truncated: bool,
    broken: bool,
}

impl SmilBuild {
    /// `own` は `par` の `epub:type`、`around` は外側の要素。
    fn push(
        &mut self,
        audio: SmilAudio,
        (fragment, text): (Option<String>, TextAt),
        own: Option<String>,
        around: Option<u32>,
        budget: &mut OverlayBudget,
    ) {
        if self.builder.len() >= MAX_CLIPS {
            self.truncated = true;
            return;
        }
        let node = match own {
            Some(kind) => self.builder.node(&kind, around, budget),
            None => around,
        };
        let times = (audio.begin.unwrap_or(0), audio.end);
        let fragment = fragment.as_deref().unwrap_or("");
        self.builder
            .clip((fragment, text), &audio.href, times, node, budget);
    }
}

/// Load media overlays: for each manifest item with a
/// `media-overlay` attribute, parse the SMIL document's clips.
/// Playback is the host application's job.
fn load_media_overlays<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
    chapters: &[ChapterPart],
    durations: &HashMap<String, u64>,
    warnings: &mut Warnings,
) -> (Vec<MediaOverlay>, bool) {
    const MAX_OVERLAYS: usize = 1_000;
    let mut overlays = Vec::new();
    let mut cut = false;
    let mut budget = OverlayBudget::new();
    let mut chapter_of: HashMap<&str, usize> = HashMap::new();
    for (index, chapter) in chapters.iter().enumerate() {
        chapter_of.entry(chapter.href.as_str()).or_insert(index);
    }
    // 読んだ SMIL。同じ物を指す項目は、区切りを分け合う。
    let mut read: HashMap<String, Arc<OverlayData>> = HashMap::new();
    // 決まった順: 本文の href の順。同じ href の項目は manifest に書かれた順
    // （`sort_by` は安定なので、`values()` の順が保たれる）。
    let mut items: Vec<&ManifestItem> = manifest
        .values()
        .filter(|i| i.media_overlay.is_some())
        .collect();
    items.sort_by(|a, b| a.href.cmp(&b.href));
    for item in items {
        let past_limit = BookWarningKind::LimitReached(crate::Limit::MediaOverlays);
        if overlays.len() >= MAX_OVERLAYS {
            warnings.push(past_limit, None);
            cut = true;
            break;
        }
        let Some(id) = item.media_overlay.as_ref() else {
            continue;
        };
        let Some(smil_item) = manifest.get(id) else {
            warnings.push(BookWarningKind::ResourceMissing, Some(id));
            continue;
        };
        let smil_item = effective_item(manifest, smil_item);
        let smil_href = resolve(opf_path, &smil_item.href);
        let data = match read.get(&smil_href) {
            Some(data) => Arc::clone(data),
            None => {
                let Ok(smil) = read_xml_entry(zip, &smil_href) else {
                    warnings.push(
                        unread_kind(zip, &smil_href, MAX_ENTRY_BYTES),
                        Some(&smil_href),
                    );
                    continue;
                };
                budget.charge(size_of::<OverlayData>() + smil_href.len());
                let found = smil_clips(&smil, &smil_href, &chapter_of, &mut budget);
                if found.truncated || budget.is_spent() {
                    warnings.push(past_limit, Some(&smil_href));
                    cut = true;
                }
                if found.broken {
                    warnings.push(BookWarningKind::ResourceUnreadable, Some(&smil_href));
                }
                let data = Arc::new(found.data);
                read.insert(smil_href.clone(), Arc::clone(&data));
                data
            }
        };
        let content_href = resolve(opf_path, &effective_item(manifest, item).href);
        let chapter_index = chapter_of.get(content_href.as_str()).copied();
        overlays.push(MediaOverlay {
            chapter_index,
            smil_href,
            duration_ms: item
                .media_overlay
                .as_ref()
                .and_then(|id| durations.get(id).copied()),
            data,
            index: overlays.len(),
        });
        // 上限に当たった後は、残りを読まない。
        if budget.is_spent() {
            break;
        }
    }
    (overlays, cut)
}

/// 章が指すシートを、アーカイブから引く。
fn read_sheet<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> SheetRead {
    if let Ok(css) = read_entry(zip, name) {
        return SheetRead::Found(css);
    }
    match unread_kind(zip, name, MAX_ENTRY_BYTES) {
        BookWarningKind::ResourceMissing => SheetRead::Missing,
        kind => SheetRead::Unreadable {
            kind,
            size: zip.by_name(name).map_or(0, |file| file.size()),
        },
    }
}

#[cfg(test)]
mod tests {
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
        let parsed = parse_chapter(xhtml, "OEBPS/chap1.xhtml");
        let blocks = &parsed.blocks;
        assert_eq!(blocks.len(), 3);
        assert!(blocks[0].is_heading());
        assert_eq!(blocks[1].class.as_deref(), Some("lead"));
        assert!(blocks[1]
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Ruby { .. })));
        assert!(blocks[1].inlines.iter().any(|i| matches!(
            i,
            Inline::Text { ctx, .. } if ctx.has_class(&parsed.elems, "tcy")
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
        assert_eq!(without_comments(xhtml), xhtml);
        let parsed = parse_chapter(xhtml, "chap.xhtml");
        assert_eq!(parsed.plain_text, "あ\nい");
        // `script` and `style` text is raw: `<!--` there starts nothing.
        let raw =
            "<style>a<!--b</style><p>う</p><SCRIPT type=\"x\">if (a<!--b) {}</SCRIPT><p>え</p>";
        assert_eq!(without_comments(raw), raw);
        assert_eq!(without_comments("<p>お<!--x--></p>"), "<p>お</p>");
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
                Inline::Ruby { base, rt, .. } => Some((base.as_str(), &**rt)),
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
        assert!(is_rule_mark(&parsed.elems, &rule.inlines[0]));
        assert_eq!(rule.inlines[0].char_len(), 0);
        assert_eq!(parsed.elems.get(rule.elem).tag, "hr");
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
        let entries = parse_nav_document(nav).toc;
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
    fn a_contents_label_reads_html_names_once() {
        let nav = "<nav epub:type=\"toc\"><ol><li><a href=\"a\">\
            A&hellip;&nbsp;B &amp;hellip; &nosuch; &copy</a></li></ol></nav>";
        let ncx = "<ncx><navMap><navPoint><navLabel><text>\
            A&hellip;&nbsp;B &amp;hellip; &nosuch; &copy</text></navLabel>\
            <content src=\"a\"/></navPoint></navMap></ncx>";
        // `nbsp` は、前と同じく題の中の空白の 1 つになる。
        let expected = "A… B &hellip; &nosuch; &copy";
        assert_eq!(parse_nav_document(nav).toc[0].0, expected);
        assert_eq!(
            parse_ncx(ncx)[0]
                .0
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            expected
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
        let book = crate::open(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        book
    }

    fn css_item(id: &str, href: &str) -> String {
        format!(r#"<item id="{id}" href="{href}" media-type="text/css"/>"#)
    }

    fn visible(book: &Book) -> bool {
        let engine = crate::Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&crate::LayoutSettings::default())
            .unwrap()
            .pages;
        let text: String = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                crate::DisplayItem::Glyph(g) if !g.annotation() => Some(g.ch),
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
        assert_eq!(book.cover.as_ref().unwrap().href, "one.png");
        let book = open_with(
            "cover-21.epub",
            &[png("k2", "two.png"), png("k1", "one.png")],
            &files,
        );
        assert_eq!(book.cover.as_ref().unwrap().href, "two.png");
    }
}

#[cfg(test)]
mod open_error_tests {
    use super::*;
    use std::io::Write;

    /// 一時ファイル。テストが終わる（落ちたときも）と消す。
    struct TempFile(std::path::PathBuf);

    impl AsRef<std::path::Path> for TempFile {
        fn as_ref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn temp_file(name: &str, bytes: &[u8]) -> TempFile {
        let path =
            std::env::temp_dir().join(format!("hayate-native-test-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        TempFile(path)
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

    #[cfg(feature = "comic")]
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
        let book = crate::open(&path).unwrap();
        assert_eq!(book.title, "Test Series 3");
        assert_eq!(book.metadata.creators, ["Author A", "Author B"]);
        assert_eq!(book.metadata.language.as_deref(), Some("ja"));
        assert_eq!(book.han_form(), Some(crate::font_order::HanForm::Ja));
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
        let book = crate::open(&path).unwrap();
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
        assert!(crate::open(&bad).is_err());
    }

    #[cfg(not(feature = "cb7"))]
    #[test]
    fn cb7_without_the_feature_is_unsupported() {
        let bytes = include_bytes!("../tests/fixtures/sample.cb7");
        let path = temp_file("comic-off.cb7", bytes);
        let err = crate::open(&path).unwrap_err();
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
            match crate::open(&path) {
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
        assert!(crate::open(&path).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_file_is_error() {
        assert!(crate::open(Path::new("/nonexistent/book.epub")).is_err());
    }

    #[test]
    fn zip_without_container_is_error() {
        let path = temp_file("nocontainer.epub", &zip_with(&[("hello.txt", "hi")]));
        assert!(crate::open(&path).is_err());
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
        assert!(crate::open(&path).is_err());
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
        let book = crate::open(&path).expect("empty book opens");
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
        let book = crate::open(&path).expect("opens");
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
        let book = crate::open(&path).expect("opens");
        // 絵の項目は字の無い章になる。
        let chapters: Vec<_> = book
            .chapters
            .iter()
            .map(|c| (c.spine_index, c.idref.as_deref()))
            .collect();
        assert_eq!(chapters, [(0, Some("cov")), (1, Some("c"))]);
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
        let book = crate::open(&path).expect("opens");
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
        let book = crate::open(&path).expect("opens");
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

    /// 深い入れ子のいちばん奥に図形が並んでも、調べる時間は文書の長さに比例する。
    #[test]
    fn text_an_svg_hides_by_an_attribute_does_not_make_a_text_page() {
        let page = |body: &str| format!("<html><body><img src=\"p.png\"/>{body}</body></html>");
        for hidden in [r#"display="none""#, r#"visibility="hidden""#] {
            let in_svg = page(&format!("<svg><g {hidden}><text>字</text></g></svg>"));
            assert!(!super::page_has_more_than_image(&in_svg), "{hidden}");
            // HTML の要素では、この属性は何も隠さない。
            let in_html = page(&format!("<p {hidden}>字</p>"));
            assert!(super::page_has_more_than_image(&in_html), "{hidden}");
        }
    }

    #[test]
    fn shapes_at_the_bottom_of_a_deep_tree_are_scanned_in_linear_time() {
        let depth = 20_000;
        let xhtml = format!(
            "<html><body><svg>{}<a>{}</a>{}</svg></body></html>",
            "<g>".repeat(depth),
            "<rect/>".repeat(depth),
            "</g>".repeat(depth),
        );
        let started = std::time::Instant::now();
        assert!(!super::page_has_more_than_image(&xhtml));
        // 2 乗なら分の桁になる。比例なら 1 秒もかからない。
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }

    #[test]
    fn a_small_figure_does_not_become_the_page_size() {
        let figure = r#"<svg viewBox="0 0 10 20"><rect width="1" height="1"/></svg>"#;
        let page =
            |body: String| format!("<html><head><title>t</title></head><body>{body}</body></html>");
        assert_eq!(
            xhtml_page_size(&page(format!("<div>{figure}</div>"))),
            Some((10, 20))
        );
        assert_eq!(xhtml_page_size(&page(format!("<p>あ</p>{figure}"))), None);
        assert_eq!(
            xhtml_page_size(&page(format!("{figure}<img src=\"p.png\"/>"))),
            None
        );
    }

    #[test]
    fn a_page_with_letters_by_reference_or_cdata_is_not_only_a_figure() {
        let figure = r#"<svg viewBox="0 0 10 20"><rect width="1" height="1"/></svg>"#;
        let size = |letters: &str| {
            xhtml_page_size(&format!("<html><body>{letters}{figure}</body></html>"))
        };
        for blank in [
            "&#160;",
            "&nbsp;",
            "&#x3000;",
            "&emsp;",
            "<![CDATA[ \n]]>",
            "&#x200b;",
        ] {
            assert_eq!(size(blank), Some((10, 20)), "{blank}");
        }
        for letters in [
            "<![CDATA[あ]]>",
            "&#x3042;",
            "&hellip;",
            "&amp;",
            "&nosuch;",
        ] {
            assert_eq!(size(letters), None, "{letters}");
            assert!(super::page_has_more_than_image(&format!(
                "<html><body>{letters}<img src=\"p.png\"/></body></html>"
            )));
        }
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
        let book = crate::open(&path).expect("opens");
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
        // Image-only spine item: a chapter without text, size from
        // viewport fallback, image dimensions from the PNG header.
        let second = &book.fixed_layout_pages[1];
        assert_eq!(second.chapter_index, Some(1));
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
        let book = crate::open(&path).expect("opens");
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
    fn renditions_are_listed_when_the_default_package_is_broken() {
        use std::io::Write;
        let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles>
<rootfile full-path="broken/content.opf" media-type="application/oebps-package+xml"/>
<rootfile full-path="other/content.opf" media-type="application/oebps-package+xml"/>
</rootfiles>
</container>"#;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in [
                ("META-INF/container.xml", container),
                ("broken/content.opf", "<package><metadata></package>"),
            ] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(data.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!(
            "hayate-native-test-{}-broken-default.epub",
            std::process::id()
        ));
        std::fs::write(&path, buf).unwrap();

        let listed = list_epub_renditions(&path).expect("list");
        let info = crate::open_info(&path);
        std::fs::remove_file(&path).ok();
        assert_eq!(listed.len(), 2);
        assert!(info.is_err(), "{info:?}");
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

        let renditions = list_epub_renditions(&path).expect("list");
        assert_eq!(renditions.len(), 2);
        assert_eq!(renditions[0].layout.as_deref(), Some("reflowable"));
        assert_eq!(renditions[0].language.as_deref(), Some("ja"));
        assert_eq!(renditions[0].access_modes, vec!["textual"]);
        assert_eq!(renditions[0].title.as_deref(), Some("リフロー版"));
        assert_eq!(renditions[1].label.as_deref(), Some("Fixed"));

        // Default: first rootfile.
        let book = crate::open(&path).expect("default opens");
        assert_eq!(book.title, "リフロー版");
        assert_eq!(book.selected_rendition, 0);
        assert_eq!(book.renditions.len(), 2);
        assert!(book.renditions[0].selected);

        // Preference picks the fixed rendition.
        let book = crate::formats::open_with_options(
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
        let book = crate::formats::open_with_options(
            &path,
            &OpenOptions {
                rendition_index: Some(1),
                ..Default::default()
            },
        )
        .expect("indexed opens");
        assert_eq!(book.selected_rendition, 1);
        assert!(crate::formats::open_with_options(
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
        assert_eq!(
            decode_entities("a &amp; b &#65; &#x42; &#X43;"),
            "a & b A B C"
        );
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
            assert!(parsed.elems.chain(block.elem).len() <= MAX_ELEMENT_DEPTH);
            for inline in &block.inlines {
                if let Inline::Text { ctx, .. } = inline {
                    assert!(parsed.elems.chain(ctx.elem).len() <= MAX_ELEMENT_DEPTH);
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
        let result = crate::open(&path);
        let _ = std::fs::remove_file(path);
        result
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    /// 章 1 つの EPUB。
    fn one_chapter_epub(xhtml: &str) -> Vec<u8> {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>鍵</dc:title></metadata>
<manifest><item id="c" href="fault-key.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine></package>"#;
        epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.into()),
            ("content.opf", opf.into()),
            ("fault-key.xhtml", xhtml.into()),
        ])
    }

    #[test]
    fn the_book_key_of_an_epub_takes_the_entries_without_reading_the_chapters() {
        use crate::book::read_fault::{arm, Part};
        let open = |xhtml: &str| open_bytes("key.epub", &one_chapter_epub(xhtml)).unwrap();
        let first = open("<html><body><p>あい</p></body></html>");
        let other = open("<html><body><p>うえ</p></body></html>");
        let key = crate::cache::book_cache_key(&first);
        assert_ne!(key, crate::cache::book_cache_key(&other));
        let _armed = arm("fault-key.xhtml", Part::Xhtml, crate::ErrorKind::Io);
        let (again, retry) = crate::cache::keyed_book(&first);
        assert_eq!(again, key);
        assert!(retry.is_none());
    }

    /// 索引の CRC と大きさが同じでも、本文を読めない章のある本は、読めた本と鍵を分ける。
    #[test]
    fn a_book_with_an_unreadable_chapter_has_its_own_key() {
        let good = one_chapter_epub("<html><body><p>あい</p></body></html>");
        let mut broken = good.clone();
        let name = b"fault-key.xhtml";
        let at = (0..good.len() - 30)
            .find(|&at| good[at..].starts_with(b"PK\x03\x04") && good[at + 30..].starts_with(name))
            .unwrap();
        let extra = usize::from(u16::from_le_bytes([good[at + 28], good[at + 29]]));
        broken[at + 30 + name.len() + extra] ^= 0xff;
        let good = open_bytes("key.epub", &good).unwrap();
        let broken = open_bytes("key.epub", &broken).unwrap();
        assert!(good.chapter(0).unwrap().xhtml().is_ok());
        assert!(broken.chapter(0).unwrap().xhtml().is_err());
        assert_ne!(
            crate::cache::book_cache_key(&good),
            crate::cache::book_cache_key(&broken)
        );
    }

    /// 鍵が索引の CRC に頼れるのは、章を読む時に CRC を確かめるから。CRC を 0 と書いた項目は読めない。
    #[test]
    fn a_chapter_whose_entry_says_a_wrong_crc_is_not_read() {
        let mut bytes = one_chapter_epub("<html><body><p>あい</p></body></html>");
        let name = b"fault-key.xhtml";
        // 局所ヘッダ（署名の 14 バイト後）と中央ディレクトリ（16 バイト後）の CRC を消す。
        let mut cleared = 0;
        for at in 0..bytes.len() - 46 {
            let (crc_at, name_at) = match &bytes[at..at + 4] {
                b"PK\x03\x04" => (at + 14, at + 30),
                b"PK\x01\x02" => (at + 16, at + 46),
                _ => continue,
            };
            if bytes[name_at..].starts_with(name) {
                bytes[crc_at..crc_at + 4].fill(0);
                cleared += 1;
            }
        }
        assert_eq!(cleared, 2);
        let book = open_bytes("crc.epub", &bytes).unwrap();
        // 章は列に残り、本文を読むと失敗する。
        assert_eq!(book.chapter_len(), 1);
        assert!(book.chapter(0).unwrap().xhtml().is_err());
        assert!(!book.warnings().is_empty());
    }

    /// 章の `<style>` は、頭に書けば本の向きに入り、`body` の中に書けばその章の CSS にだけ入る。
    #[test]
    fn a_style_in_the_body_stays_in_its_chapter() {
        const VERTICAL: &str = "<style>p { writing-mode: vertical-rl }</style>";
        let open = |xhtml: String| open_bytes("body.epub", &one_chapter_epub(&xhtml)).unwrap();
        let in_head = open(format!(
            "<html><head>{VERTICAL}</head><body><p>あ</p></body></html>"
        ));
        let in_body = open(format!("<html><body>{VERTICAL}<p>あ</p></body></html>"));
        assert!(in_head.vertical);
        assert!(!in_body.vertical);
        for book in [in_head, in_body] {
            assert!(book.chapter_css[0]
                .as_deref()
                .unwrap()
                .contains("vertical-rl"));
        }
        // `body` の無い文書と、根が `svg` の文書は、全部を頭に数える。
        let no_body = open(format!("<html>{VERTICAL}<p>あ</p></html>"));
        assert!(no_body.vertical);
        let svg = open(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><body/>{VERTICAL}</svg>"
        ));
        assert!(svg.vertical);
    }

    /// 章と、足す項目を持つ EPUB。章は `c0.xhtml` から。
    fn epub_of(chapters: &[&str], files: &[(&str, &str, &[u8])]) -> Vec<u8> {
        let mut manifest = String::new();
        let mut spine = String::new();
        for i in 0..chapters.len() {
            manifest += &format!(
                "<item id=\"c{i}\" href=\"c{i}.xhtml\" media-type=\"application/xhtml+xml\"/>"
            );
            spine += &format!("<itemref idref=\"c{i}\"/>");
        }
        for (i, (name, media, _)) in files.iter().enumerate() {
            if !media.is_empty() {
                manifest += &format!("<item id=\"f{i}\" href=\"{name}\" media-type=\"{media}\"/>");
            }
        }
        let opf = format!(
            "<?xml version=\"1.0\"?><package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\">\
             <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>頭</dc:title></metadata>\
             <manifest>{manifest}</manifest><spine>{spine}</spine></package>"
        );
        let names: Vec<String> = (0..chapters.len()).map(|i| format!("c{i}.xhtml")).collect();
        let mut entries = vec![
            ("META-INF/container.xml", CONTAINER.into()),
            ("content.opf", opf.into_bytes()),
        ];
        entries.extend(
            names
                .iter()
                .zip(chapters)
                .map(|(name, xhtml)| (name.as_str(), xhtml.as_bytes().to_vec())),
        );
        entries.extend(files.iter().map(|(name, _, data)| (*name, data.to_vec())));
        epub_bytes(&entries)
    }

    const VERTICAL_SHEET: &[u8] = b"p { writing-mode: vertical-rl }";

    /// DOCTYPE と XML 宣言は根の要素でないので、`svg` の文書は `body` という名の要素があっても
    /// 全部が頭。
    #[test]
    fn a_declaration_in_front_of_svg_does_not_make_a_body() {
        for before in [
            "<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"svg11.dtd\">",
            "<?xml version=\"1.0\"?>",
        ] {
            let svg = format!(
                "{before}<svg xmlns=\"http://www.w3.org/2000/svg\"><body/>\
                 <style>p {{ writing-mode: vertical-rl }}</style></svg>"
            );
            let book = open_bytes("svg.epub", &epub_of(&[&svg], &[])).unwrap();
            assert!(book.vertical, "{before}");
        }
    }

    /// 同じシートを、前の章は本文で、後の章は頭で指す。後の章の分は本の向きに入る。
    #[test]
    fn the_same_sheet_in_the_head_of_a_later_chapter_counts() {
        const LINK: &str = "<link rel=\"stylesheet\" href=\"v.css\"/>";
        let in_body = format!("<html><body>{LINK}<p>あ</p></body></html>");
        let in_head = format!("<html><head>{LINK}</head><body><p>い</p></body></html>");
        let files: &[(&str, &str, &[u8])] = &[("v.css", "", VERTICAL_SHEET)];
        let one = open_bytes("one.epub", &epub_of(&[&in_body], files)).unwrap();
        assert!(!one.vertical);
        let both = open_bytes("both.epub", &epub_of(&[&in_body, &in_head], files)).unwrap();
        assert!(both.vertical);
    }

    /// `body` より後ろの `<base>` は、頭の `<link>` の指し先を変えない。本文の `<link>` には効く。
    #[test]
    fn a_base_in_the_body_does_not_move_the_sheets_of_the_head() {
        let xhtml = "<html><head><link rel=\"stylesheet\" href=\"a.css\"/></head><body>\
                     <base href=\"sub/\"/><link rel=\"stylesheet\" href=\"b.css\"/></body></html>";
        let files: &[(&str, &str, &[u8])] = &[
            ("a.css", "", VERTICAL_SHEET),
            ("sub/a.css", "", b"p { color: red }"),
            ("sub/b.css", "", b"p { color: blue }"),
        ];
        let book = open_bytes("base.epub", &epub_of(&[xhtml], files)).unwrap();
        assert!(book.vertical);
        let css = book.chapter_css[0].as_deref().unwrap();
        assert!(
            css.contains("vertical-rl") && css.contains("blue"),
            "{}",
            &**css
        );
    }

    /// `body` の中の `@font-face` は、そのシートがマニフェストにある時だけ本の字体の宣言になる。
    /// ほかは章ごとに 1 回知らせる。
    #[test]
    fn a_font_declared_in_the_body_is_told_unless_the_manifest_lists_its_sheet() {
        use crate::BookWarningKind::ResourceUnsupported;
        const URL: &str = "<style>@font-face { font-family: A; src: url(a.ttf) }</style>";
        const DATA: &str =
            "<style>@font-face { font-family: D; src: url(data:font/ttf;base64,AAEAAA==) }</style>";
        const LINK: &str = "<link rel=\"stylesheet\" href=\"f.css\"/>";
        const SHEET: &[u8] = b"@font-face { font-family: L; src: url(a.ttf) }";
        let open = |head: &str, body: &str, media: &str| {
            let xhtml = format!("<html><head>{head}</head><body>{body}<p>あ</p></body></html>");
            let files: &[(&str, &str, &[u8])] = &[("f.css", media, SHEET)];
            open_bytes("face.epub", &epub_of(&[&xhtml], files)).unwrap()
        };
        let declared = |book: &Book, family: &str| {
            let named = format!("font-family: {family};");
            book.css_files().iter().any(|(_, css)| css.contains(&named))
        };
        let told = |book: &Book| {
            book.warnings()
                .iter()
                .filter(|w| w.kind == ResourceUnsupported && w.href.as_deref() == Some("c0.xhtml"))
                .count()
        };
        for (style, family) in [(URL, "A"), (DATA, "D")] {
            let in_head = open(style, "", "");
            assert!(declared(&in_head, family) || family == "D");
            assert_eq!(told(&in_head), 0, "{family}");
            let in_body = open("", &format!("{style}{style}"), "");
            assert!(!declared(&in_body, family));
            assert_eq!(told(&in_body), 1, "{family}");
        }
        let listed = open("", LINK, "text/css");
        assert!(declared(&listed, "L"));
        assert_eq!(told(&listed), 0);
        let unlisted = open("", LINK, "");
        assert!(!declared(&unlisted, "L"));
        assert_eq!(told(&unlisted), 1);
        // 字体を宣言していない `<style>` は、逆斜線があっても知らせない。
        let plain = "<style>@media all { p::before { content: \"\\201C\" } } \
                     /* @font-face */</style>";
        assert_eq!(told(&open("", plain, "")), 0);
    }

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
    use crate::location::CharOffset;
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
<meta property="media:narrator">読み手</meta>
<meta property="media:active-class">-epub-media-overlay-active</meta>
<meta property="media:playback-active-class">-epub-media-overlay-playing</meta>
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
        let book = crate::open(&path).expect("opens");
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
        assert_eq!(
            book.rendition.spread,
            Some(crate::book::RenditionSpread::Both)
        );
        assert_eq!(book.rendition.flow.as_deref(), Some("paginated"));
        assert_eq!(
            book.rendition.viewport,
            Some(crate::display::Size::new(1200, 1600))
        );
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
        assert_eq!(overlay.clips().len(), 2);
        for (property, value) in [
            ("media:narrator", "読み手"),
            ("media:active-class", "-epub-media-overlay-active"),
            ("media:playback-active-class", "-epub-media-overlay-playing"),
        ] {
            let held = (property.to_string(), value.to_string());
            assert!(book.metadata.meta_properties.contains(&held), "{property}");
        }
        assert_eq!(overlay.clips().next().unwrap().clip_end_ms, Some(2500));
        assert_eq!(overlay.clips().nth(1).unwrap().clip_begin_ms, 2500);
        assert_eq!(overlay.clips().nth(1).unwrap().clip_end_ms, Some(5000));
        let fragment = overlay.clips().next().unwrap().fragment.unwrap();
        let fragment = fragment.as_str();
        assert!(book.anchor_offset(0, fragment).unwrap().is_some());
        // Deobfuscated font restored.
        assert_eq!(
            book.fonts.get("OEBPS/fonts/obf.ttf").map(|f| f.as_slice()),
            Some(plain_font.as_slice())
        );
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
        let book = crate::open(&path).expect("opens");
        let _ = std::fs::remove_file(path);

        let full: Vec<HashMap<String, usize>> = book
            .chapters
            .iter()
            .map(|c| parse_chapter(&c.xhtml, &c.href).anchors)
            .collect();
        let expected = |chapter: Option<usize>, fragment: &Option<String>| match (chapter, fragment)
        {
            (Some(ci), Some(frag)) => full[ci].get(frag).copied().map(CharOffset::new),
            (Some(_), None) => Some(CharOffset::new(0)),
            _ => None,
        };

        let offset = |chapter: Option<usize>, fragment: &Option<String>| match (chapter, fragment) {
            (Some(chapter), Some(fragment)) => book.anchor_offset(chapter, fragment).unwrap(),
            (Some(_), None) => Some(CharOffset::new(0)),
            _ => None,
        };
        let entry_offset = |entry: &TocEntry| {
            let at = book.toc_position(entry).unwrap()?;
            let fragment_found = offset(entry.chapter_index, &entry.fragment);
            assert_eq!(at.position.char_offset, fragment_found.unwrap_or_default());
            fragment_found
        };

        let mut resolved = 0;
        for entry in book
            .toc
            .iter()
            .chain(&book.landmarks)
            .chain(&book.page_list)
        {
            assert_eq!(
                entry_offset(entry),
                expected(entry.chapter_index, &entry.fragment),
                "目次の項目 {:?} の位置",
                entry.label
            );
            resolved += usize::from(entry_offset(entry).is_some());
        }
        assert!(book.toc.len() > ids1.len(), "目次の項目が足りない");
        assert!(resolved >= 20, "位置が決まった項目が少ない: {resolved}");
        for guide in &book.guide {
            assert_eq!(
                offset(guide.chapter_index, &guide.fragment),
                expected(guide.chapter_index, &guide.fragment),
                "ガイド {:?} の位置",
                guide.title
            );
        }
        assert_eq!(book.guide.len(), 2);
        assert!(book
            .guide
            .iter()
            .all(|g| offset(g.chapter_index, &g.fragment).is_some()));

        assert_eq!(book.media_overlays.len(), 2);
        let mut clips = 0;
        for overlay in &book.media_overlays {
            for clip in overlay.clips() {
                assert_eq!(
                    offset(overlay.chapter_index, &clip.fragment),
                    expected(overlay.chapter_index, &clip.fragment),
                    "クリップ {:?} の位置",
                    clip.fragment
                );
                clips += usize::from(offset(overlay.chapter_index, &clip.fragment).is_some());
            }
        }
        assert!(clips >= 20, "位置が決まったクリップが少ない: {clips}");
        // 見つからない id と、コメントの中の id は位置を持たない。
        let nothing = book.media_overlays[0]
            .clips()
            .find(|c| c.fragment.as_deref() == Some("nothing"))
            .unwrap();
        assert_eq!(
            offset(book.media_overlays[0].chapter_index, &nothing.fragment),
            None
        );
        let ghost = book
            .toc
            .iter()
            .find(|e| e.fragment.as_deref() == Some("ghost"))
            .unwrap();
        assert_eq!(offset(ghost.chapter_index, &ghost.fragment), None);
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::*;
    use std::io::Write;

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
    fn a_linked_sheet_keeps_its_media_attribute() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata>
<manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c"/></spine>
</package>"#;
        let chapter = r#"<html><head><link rel="stylesheet" href="d.css" media="(prefers-color-scheme: dark)"/></head><body><p>x</p></body></html>"#;
        let path = epub_with_files(
            "linked-media.epub",
            &[
                ("META-INF/container.xml", CONTAINER),
                ("content.opf", opf),
                ("c.xhtml", chapter),
                ("d.css", "p { color: blue }"),
            ],
        );
        let book = crate::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        let css: &str = book.chapter_css[0].as_deref().unwrap();
        assert!(
            css.starts_with("@media (prefers-color-scheme: dark) {"),
            "{css}"
        );
    }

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
        let book = crate::open(&path).expect("opens");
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
        let book = crate::open(&path).expect("EPUB2 opens");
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
        let book = crate::open(&path).expect("guide-only opens");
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
        let book = crate::open(&path).expect("DAISY opens");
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
        let book = crate::open(&path).expect("opens");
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
        let e1 = &p1.elems.chain(p1.blocks[1].elem).to_vec();
        let e1_clone = e1.clone();
        let Inline::Text { ctx, .. } = &p1.blocks[1].inlines[0] else {
            panic!("text inline expected");
        };
        assert_eq!(e1, &e1_clone);
        let ctx_path = p1.elems.chain(ctx.elem).to_vec();
        assert_eq!(e1, &ctx_path);
        for (a, b) in e1.iter().zip(ctx_path.iter()) {
            assert_eq!(hash_of(a), hash_of(b));
        }

        // 別々の章から読んだ、同じ形の要素も等価かつ同じハッシュになる（関係の一覧は、中身が
        // 浅く等しい要素どうしなら等しい）。`:has()` を使わない関係だけを引く読みで比べる。
        let rel = crate::css::SelectorRelations {
            prev_siblings: true,
            next_siblings: true,
            has_tree: false,
            br_order: false,
            positional: false,
            table_display: false,
        };
        let read = |xhtml: &str| {
            let (_, elems, _) = crate::html::parse_blocks_for_layout(xhtml, "c.xhtml", rel, false);
            elems.find_for_test("p").expect("p")
        };
        let manual_a = read("<h1>t</h1><p>x</p>");
        let manual_b = read("<h1>t</h1><p>x</p>");
        assert_eq!(manual_a, manual_b);
        assert_eq!(hash_of(&manual_a), hash_of(&manual_b));

        // 兄弟の一覧が異なる要素は非等価。
        let diff = read("<p>x</p>");
        assert_ne!(manual_a, diff);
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

        let (blocks, _elems, layout_anchors) = parse_blocks_for_layout(
            xhtml,
            "OEBPS/ch1.xhtml",
            crate::css::SelectorRelations::default(),
            false,
        );
        assert_eq!(layout_anchors, full.anchors);
        assert_eq!(blocks.len(), full.blocks.len());
    }
}

#[cfg(test)]
mod chapter_css_tests {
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
        let book = crate::open(&path).expect("開ける");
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
    fn chapters_that_share_a_sheet_get_the_same_copy_until_the_budget_runs_out() {
        // 15 MiB の CSS を 40 の章が `<link>` する。合計の上限は 64 MiB なので、持てるのは先頭の
        // 4 章（60 MiB）で、5 章目からは本全体の CSS で組む。使い回しても、持つ章と持たない章、
        // 縦書きの検出は、章ごとにつないだときと同じになる。
        let mut sheet = b"p { writing-mode: vertical-rl; } /*".to_vec();
        sheet.resize(15 * 1024 * 1024, b'a');
        sheet.extend_from_slice(b"*/");
        let path = epub_where_every_chapter_links_one_sheet("chapter-css-shared.epub", 40, sheet);
        let book = crate::open(&path).expect("開ける");
        std::fs::remove_file(&path).ok();
        assert_eq!(book.chapter_css.len(), 40);
        let held: Vec<usize> = book
            .chapter_css
            .iter()
            .enumerate()
            .filter(|(_, c)| c.is_some())
            .map(|(i, _)| i)
            .collect();
        assert_eq!(held, vec![0, 1, 2, 3]);
        assert_eq!(book.chapter_css[0], book.chapter_css[3]);
        assert!(book.vertical, "縦書きの指定は、持たない章でも見つかる");
    }

    #[test]
    fn ordinary_shared_stylesheet_is_kept_for_every_chapter() {
        let path = epub_where_every_chapter_links_one_sheet(
            "chapter-css-ok.epub",
            40,
            b"p { color: red; }".to_vec(),
        );
        let book = crate::open(&path).expect("開ける");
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

    /// 入れ子の深い章でも、祖先の経路は写さない。章が持つ要素は、タグの数に比例する表の行だけで、
    /// ブロックの数 × 深さにならない。
    #[test]
    fn ancestor_paths_of_a_deeply_nested_chapter_are_not_copied() {
        let (open, close, depth) = ("<dl><dt>x</dt><dd>", "</dd></dl>", 13_000usize);
        let xhtml = format!(
            "<html><body>{}x{}</body></html>",
            open.repeat(depth),
            close.repeat(depth)
        );
        let parsed = parse_chapter(&xhtml, "c.xhtml");
        assert!(parsed.blocks.len() > 10_000, "{}", parsed.blocks.len());
        // 開くタグは 3 つ（`dl`・`dt`・`dd`）ずつ。行は html・body とそれだけ。
        let tags = depth * 3 + 2;
        assert!(
            parsed.elems.len() <= tags,
            "表の行が {} 個ある（タグ {tags}）",
            parsed.elems.len()
        );
    }
}

#[cfg(test)]
mod smil_tests {
    use std::sync::Arc;

    use super::smil_clips;
    use crate::book::{MediaOverlay, OverlayClip};
    use crate::overlay_data::OverlayBudget;

    fn read(body: &str) -> Vec<OverlayClip> {
        read_within(body, &mut OverlayBudget::new())
    }

    fn read_within(body: &str, budget: &mut OverlayBudget) -> Vec<OverlayClip> {
        let smil = format!(
            "<smil xmlns=\"http://www.w3.org/ns/SMIL\" xmlns:epub=\"http://www.idpf.org/2007/ops\">{body}</smil>"
        );
        let overlay = MediaOverlay {
            chapter_index: Some(2),
            smil_href: "o/a.smil".to_string(),
            duration_ms: None,
            data: Arc::new(smil_clips(&smil, "o/a.smil", &[("o/c.xhtml", 2)].into(), budget).data),
            index: 5,
        };
        overlay.clips().collect()
    }

    #[test]
    fn a_par_takes_its_text_in_either_order() {
        let found = read(
            "<body><par><text src=\"c.xhtml#s1\"/><audio src=\"a.mp3\" clipEnd=\"1s\"/></par>\
             <par><audio src=\"a.mp3\" clipBegin=\"1s\" clipEnd=\"2s\"/><text src=\"c.xhtml#s2\"/></par>\
             <par><text src=\"c.xhtml#s3\"/></par>\
             <par><audio src=\"a.mp3\" clipBegin=\"3s\" clipEnd=\"3s\"/><text src=\"c.xhtml#%E3%81%82\"/></par></body>",
        );
        let clips: Vec<_> = found
            .iter()
            .map(|c| (c.fragment.as_deref(), c.clip_begin_ms, c.clip_end_ms))
            .collect();
        assert_eq!(
            clips,
            [
                (Some("s1"), 0, Some(1_000)),
                (Some("s2"), 1_000, Some(2_000)),
                // 始め以前の終わりは、終わりが無い扱い。
                (Some("あ"), 3_000, None),
            ]
        );
        let last = &found[2];
        assert_eq!(&*last.audio_href, "o/a.mp3");
        assert_eq!(
            (last.chapter_index, last.overlay_index, last.clip_index),
            (Some(2), 5, 2)
        );
    }

    /// `text` の `src` がほかの章を指す区切りは、その章の区切りになる。章でないファイルを指せば、
    /// 本文の場所を持たない。
    #[test]
    fn a_clip_is_in_the_chapter_its_text_names() {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let par = |src: &str, at: u64| {
            format!("<par><text src=\"{src}\"/><audio src=\"a.mp3\" clipBegin=\"{at}s\" clipEnd=\"{}s\"/></par>", at + 1)
        };
        let smil = [
            par("../c0.xhtml#a", 0),
            par("../c1.xhtml#a", 1),
            par("#a", 2),
            par("../gone.xhtml#a", 3),
            par("../c1.xhtml", 4),
        ]
        .concat();
        let page = "<html><body><p id=\"a\">x</p></body></html>";
        for (name, content) in [
            ("META-INF/container.xml", "<container><rootfiles><rootfile full-path=\"p.opf\"/></rootfiles></container>".to_string()),
            ("p.opf", "<package version=\"3.0\"><metadata/><manifest><item id=\"c0\" href=\"c0.xhtml\" media-type=\"application/xhtml+xml\" media-overlay=\"o\"/><item id=\"c1\" href=\"c1.xhtml\" media-type=\"application/xhtml+xml\"/><item id=\"o\" href=\"s/o.smil\" media-type=\"application/smil+xml\"/></manifest><spine><itemref idref=\"c0\"/><itemref idref=\"c1\"/></spine></package>".to_string()),
            ("c0.xhtml", page.to_string()),
            ("c1.xhtml", page.to_string()),
            ("s/o.smil", format!("<smil><body>{smil}</body></smil>")),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        let book = crate::open_bytes(&bytes, crate::Format::Epub).unwrap();
        let chapters: Vec<_> = book.media_overlays()[0]
            .clips()
            .map(|clip| clip.chapter_index)
            .collect();
        assert_eq!(chapters, [Some(0), Some(1), Some(0), None, Some(1)]);
        let at = |chapter| {
            let position = crate::BookPosition::new(chapter, crate::CharOffset::new(0));
            let found = book.overlay_clip_at_position(position).unwrap();
            found.map(|clip| clip.clip_index)
        };
        assert_eq!((at(0), at(1)), (Some(2), Some(4)));
        let clip = book
            .overlay_clip_at_time("s/a.mp3", 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(clip.range.unwrap().chapter_index(), 1);
    }

    /// 章ごとに `media-overlay` を持つ本。`smils[n]` は章 n が指す SMIL の番号。
    fn narrated(smils: &[usize]) -> Vec<u8> {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let mut add = |name: &str, content: &str| {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        };
        add(
            "META-INF/container.xml",
            "<container><rootfiles><rootfile full-path=\"p.opf\"/></rootfiles></container>",
        );
        let (mut items, mut refs) = (String::new(), String::new());
        for (n, smil) in smils.iter().enumerate() {
            items += &format!(
                "<item id=\"c{n}\" href=\"c{n}.xhtml\" media-type=\"application/xhtml+xml\" media-overlay=\"o{smil}\"/>"
            );
            refs += &format!("<itemref idref=\"c{n}\"/>");
            add(
                &format!("c{n}.xhtml"),
                "<html><body><p id=\"a\">x</p></body></html>",
            );
        }
        let mut written = smils.to_vec();
        written.sort_unstable();
        written.dedup();
        for smil in written {
            items += &format!(
                "<item id=\"o{smil}\" href=\"o{smil}.smil\" media-type=\"application/smil+xml\"/>"
            );
            let pars: String = (0..100)
                .map(|i| {
                    format!(
                        "<par><audio src=\"a.mp3\" clipBegin=\"{i}s\" clipEnd=\"{}s\"/></par>",
                        i + 1
                    )
                })
                .collect();
            add(
                &format!("o{smil}.smil"),
                &format!("<smil><body>{pars}</body></smil>"),
            );
        }
        add(
            "p.opf",
            &format!("<package version=\"3.0\"><metadata/><manifest>{items}</manifest><spine>{refs}</spine></package>"),
        );
        zip.finish().unwrap().into_inner()
    }

    fn cuts(book: &crate::Book) -> usize {
        let cut = crate::BookWarningKind::LimitReached(crate::Limit::MediaOverlays);
        book.warnings().iter().filter(|w| w.kind == cut).count()
    }

    /// 同じ SMIL を指す項目は、読むのも持つのも 1 度にする。
    #[test]
    fn overlays_of_one_smil_share_its_clips() {
        crate::overlay_data::TEST_MAX_BYTES.set(Some(6_000));
        let book = crate::open_bytes(&narrated(&[0; 20]), crate::Format::Epub);
        crate::overlay_data::TEST_MAX_BYTES.set(None);
        let book = book.unwrap();
        let overlays = book.media_overlays();
        assert_eq!((overlays.len(), cuts(&book)), (20, 0));
        assert!(Arc::ptr_eq(&overlays[0].data, &overlays[19].data));
        assert_eq!(book.overlay_total_duration_ms(), Some(100_000));
    }

    /// 上限に当たったら、そこまでを残して残りを読まず、知らせは 1 つ。全体の長さは分からない。
    #[test]
    fn the_narration_past_the_budget_is_not_read() {
        crate::overlay_data::TEST_MAX_BYTES.set(Some(6_000));
        let book = crate::open_bytes(&narrated(&[0, 1, 2, 3]), crate::Format::Epub);
        crate::overlay_data::TEST_MAX_BYTES.set(None);
        let book = book.unwrap();
        let kept: Vec<usize> = book
            .media_overlays()
            .iter()
            .map(|overlay| overlay.clips().len())
            .collect();
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!(kept[0] == 100 && kept[1] > 0 && kept[1] < 100, "{kept:?}");
        assert_eq!(cuts(&book), 1);
        assert_eq!(book.overlay_total_duration_ms(), None);
        let found = book.overlay_clip_at_time("a.mp3", 0).unwrap();
        assert!(found.is_some());
    }

    /// 区切りは名前の字の写しを持たない。持つと、区切りの数に比例して膨らむ。
    #[test]
    fn a_clip_holds_no_copy_of_what_others_share() {
        let found =
            read("<body><par><audio src=\"a.mp3\"/></par><par><audio src=\"a.mp3\"/></par></body>");
        assert!(Arc::ptr_eq(&found[0].audio_href, &found[1].audio_href));
    }

    /// 上限に当たれば、そこまでの区切りを残す。同じ字は 1 度だけ数える。
    #[test]
    fn clips_past_the_budget_are_left_out() {
        let par = "<par><text src=\"c.xhtml#a\"/><audio src=\"a.mp3\"/></par>";
        let body = format!(
            "<body epub:type=\"bodymatter\">{}</body>",
            par.repeat(1_000)
        );
        let mut budget = OverlayBudget::new();
        assert_eq!(read_within(&body, &mut budget).len(), 1_000);
        assert!(!budget.is_spent());
        crate::overlay_data::TEST_MAX_BYTES.set(Some(2_000));
        let mut budget = OverlayBudget::new();
        crate::overlay_data::TEST_MAX_BYTES.set(None);
        let kept = read_within(&body, &mut budget).len();
        assert!(budget.is_spent());
        assert!((10..100).contains(&kept), "{kept}");
    }

    #[test]
    fn the_types_of_a_par_and_of_what_holds_it_are_kept() {
        let par = |kind: &str| {
            format!("<par{kind}><text src=\"c.xhtml#a\"/><audio src=\"a.mp3\"/></par>")
        };
        let body = format!(
            "<body epub:type=\"bodymatter\"><seq epub:type=\"table\">{}<seq>{}</seq></seq>\
             <seq epub:type=\"table\">{}</seq>{}</body>",
            par(""),
            par(" epub:type=\"pagebreak\""),
            par(""),
            par(""),
        );
        let found = read(&body);
        let kinds: Vec<Vec<(&str, u32)>> = found
            .iter()
            .map(|clip| {
                clip.structures
                    .iter()
                    .map(|s| (s.epub_type.as_str(), s.element))
                    .collect()
            })
            .collect();
        let body = kinds[0][0];
        let table = kinds[0][1];
        assert_eq!((body.0, table.0), ("bodymatter", "table"));
        assert_eq!(kinds[0].len(), 2);
        // 同じ要素の中は同じ番号、別の要素は別の番号。
        assert_eq!(kinds[1][..2], [body, table]);
        assert_eq!(kinds[1][2].0, "pagebreak");
        assert_eq!(kinds[2][1].0, "table");
        assert_ne!(kinds[2][1].1, table.1);
        assert_eq!(kinds[3], [body]);
    }
}
