//! The package of an EPUB: `META-INF/container.xml`, the OPF package
//! document, the manifest, the spine, the CSS that sets the writing
//! direction and the table of contents (nav or NCX).
//!
//! [`crate::epub`] (the full opening) and [`crate::lazy`] (the opening that
//! reads no chapter body) both read the package through the functions here,
//! so the two always take the same rendition, the same metadata, the same
//! reading order and the same table of contents from the same archive.
//! What stays in `epub` is what only the full opening reads: the guide, the
//! media overlays, fonts and images, and the chapter text itself.

use std::collections::HashMap;
use std::io::{Read, Seek};

use crate::book::*;
use crate::epub::parse_clock_ms;
use crate::html::*;

pub(crate) const MAX_RENDITIONS: usize = 64;

pub(crate) fn push_capped(list: &mut Vec<String>, value: String) {
    if list.len() < MAX_METADATA_VALUES && !list.contains(&value) {
        list.push(value);
    }
}

/// Parse container.xml rootfiles into rendition descriptors.
/// Attribute values are length-capped like other metadata.
pub(crate) fn parse_container(container: &str) -> Vec<PublicationRendition> {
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
pub(crate) fn enrich_renditions<R: Read + Seek>(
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
pub(crate) fn select_rendition(
    renditions: &[PublicationRendition],
    options: &OpenOptions,
) -> Result<usize> {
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
pub(crate) fn media_supported(media: &str) -> bool {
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
pub(crate) fn fallback_chain<'a>(
    manifest: &'a Manifest,
    item: &'a ManifestItem,
) -> Vec<&'a ManifestItem> {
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
pub(crate) fn parse_viewport(value: &str) -> Option<(u32, u32)> {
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

/// Parse an EPUB 3 nav document: the `epub:type="toc"` nav (or the
/// first nav), nested `ol`/`li`/`a`. Returns (label, href, level).
pub(crate) fn parse_nav(xhtml: &str) -> Vec<(String, String, usize, Option<String>)> {
    // Pick the toc nav region when several navs exist.
    let region = nav_region(xhtml).unwrap_or(xhtml);
    parse_nav_entries(region)
}

pub(crate) fn parse_nav_entries(region: &str) -> Vec<(String, String, usize, Option<String>)> {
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
pub(crate) fn nav_region(xhtml: &str) -> Option<&str> {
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
pub(crate) fn nav_region_typed<'a>(xhtml: &'a str, kind: &str) -> Option<&'a str> {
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
pub(crate) fn parse_nav_typed(
    xhtml: &str,
    kind: &str,
) -> Vec<(String, String, usize, Option<String>)> {
    match nav_region_typed(xhtml, kind) {
        Some(region) => parse_nav_entries(region),
        None => Vec::new(),
    }
}

/// Parse an EPUB 2 NCX: nested `navPoint` under `navMap`.
pub(crate) fn parse_ncx(ncx: &str) -> Vec<(String, String, usize, Option<String>)> {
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

pub(crate) fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What the OPF package document says, read the same way for every
/// opening.
pub(crate) struct Package {
    pub(crate) title: String,
    pub(crate) metadata: Metadata,
    pub(crate) manifest: Manifest,
    /// (idref, linear, itemref properties), only the itemrefs that name a
    /// manifest item.
    pub(crate) spine: Vec<(String, bool, String)>,
    /// `toc` attribute of the spine: the id of the NCX item.
    pub(crate) spine_toc: Option<String>,
    /// CFI step of the spine element among the package children.
    pub(crate) spine_cfi_step: usize,
    /// `<meta name="cover" content="id">`.
    pub(crate) cover_id: Option<String>,
    pub(crate) fixed_layout: bool,
    /// Right-to-left spine (the stylesheets may add vertical writing).
    pub(crate) vertical: bool,
    pub(crate) page_progression: PageProgressionDirection,
    pub(crate) rendition: Rendition,
    /// EPUB 2 `<reference>` elements: (type, title, href). Only the full
    /// opening reads the guide.
    pub(crate) guide_raw: Vec<(String, String, String)>,
    /// The identifier the package names as its unique one.
    pub(crate) unique_id: Option<String>,
    /// `media:duration` of media overlay items, by item id.
    pub(crate) overlay_durations: HashMap<String, u64>,
}

/// Read an OPF package document. A malformed document is an error, and a
/// manifest or spine over the limits is `LimitExceeded`.
pub(crate) fn parse_package(opf: &str) -> Result<Package> {
    let mut reader = quick_xml::Reader::from_str(opf);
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
    Ok(Package {
        title,
        metadata,
        manifest,
        spine,
        spine_toc,
        spine_cfi_step,
        cover_id,
        fixed_layout,
        vertical,
        page_progression,
        rendition,
        guide_raw,
        unique_id,
        overlay_durations,
    })
}

/// Where the package document of an archive is, and what it says.
pub(crate) struct LocatedPackage {
    /// Every rendition the container lists, the chosen one marked
    /// `selected`.
    pub(crate) renditions: Vec<PublicationRendition>,
    /// Index of the chosen rendition in `renditions`.
    pub(crate) selected: usize,
    /// Archive path of the package document.
    pub(crate) opf_path: String,
    /// The package document's text.
    pub(crate) opf: String,
}

/// `META-INF/container.xml` to the text of the chosen package document.
pub(crate) fn locate_package<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    options: &OpenOptions,
) -> Result<LocatedPackage> {
    let container = read_entry(zip, "META-INF/container.xml")?;
    let mut renditions = parse_container(&container);
    if renditions.is_empty() {
        return Err(Error::missing("rootfile"));
    }
    enrich_renditions(zip, &mut renditions);
    let selected = select_rendition(&renditions, options)?;
    renditions[selected].selected = true;
    let opf_path = renditions[selected].package_href.clone();
    let opf = read_entry(zip, &opf_path)?;
    Ok(LocatedPackage {
        renditions,
        selected,
        opf_path,
        opf,
    })
}

/// The manifest's stylesheets, in manifest order.
pub(crate) struct ManifestCss {
    /// All of them, joined.
    pub(crate) all: String,
    /// (archive path, text) of each distinct stylesheet that could be read.
    pub(crate) files: Vec<(String, String)>,
    /// Whether any of them sets a vertical `writing-mode`.
    pub(crate) vertical: bool,
}

/// Read the stylesheets the manifest lists. CSS wins by order, so the
/// manifest order decides the display. Over `MAX_TOTAL_CSS_BYTES` is
/// `LimitExceeded`.
pub(crate) fn read_manifest_css<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
) -> Result<ManifestCss> {
    let css_hrefs: Vec<String> = manifest
        .values()
        .map(|item| effective_item(manifest, item))
        .filter(|item| item.media == "text/css")
        .map(|item| resolve(opf_path, &item.href))
        .collect();
    let mut found = ManifestCss {
        all: String::new(),
        files: Vec::new(),
        vertical: false,
    };
    let mut seen_css: std::collections::HashSet<String> = Default::default();
    for href in css_hrefs {
        if !seen_css.insert(href.clone()) {
            continue;
        }
        if let Ok(css) = read_entry(zip, &href) {
            if found.all.len() + css.len() > MAX_TOTAL_CSS_BYTES {
                return Err(Error::limit_exceeded("total CSS size"));
            }
            let squashed: String = css.chars().filter(|c| !c.is_whitespace()).collect();
            if squashed.contains("writing-mode:vertical")
                || squashed.contains("-epub-writing-mode:vertical")
            {
                found.vertical = true;
            }
            found.all.push_str(&css);
            found.all.push('\n');
            found.files.push((href, css));
        }
    }
    Ok(found)
}

/// (label, `href#fragment`, depth, `epub:type`) of a table-of-contents
/// entry before its target is resolved.
pub(crate) type RawTocEntry = (String, String, usize, Option<String>);

/// The table of contents, landmarks and page list as the package
/// declares them, not yet resolved against the chapters.
pub(crate) struct TocSource {
    pub(crate) toc: Vec<RawTocEntry>,
    pub(crate) landmarks: Vec<RawTocEntry>,
    pub(crate) page_list: Vec<RawTocEntry>,
    /// Archive path the `toc` hrefs are relative to.
    pub(crate) toc_base: String,
    /// Archive path the `landmarks` and `page_list` hrefs are relative to.
    pub(crate) nav_base: String,
}

/// Read the table of contents: the EPUB 3 nav first, the NCX when the nav
/// gives nothing, plus landmarks and page list from the nav. The EPUB 2
/// guide is not part of it.
pub(crate) fn read_toc_source<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    opf_path: &str,
    manifest: &Manifest,
    spine_toc: Option<&str>,
) -> TocSource {
    let mut source = TocSource {
        toc: Vec::new(),
        landmarks: Vec::new(),
        page_list: Vec::new(),
        toc_base: String::new(),
        nav_base: String::new(),
    };
    if let Some(item) = manifest.nav_item() {
        let item = effective_item(manifest, item);
        source.toc_base = resolve(opf_path, &item.href);
        source.nav_base = source.toc_base.clone();
        if let Ok(nav) = read_entry(zip, &source.toc_base) {
            source.toc = parse_nav(&nav);
            source.landmarks = parse_nav_typed(&nav, "landmarks");
            source.page_list = parse_nav_typed(&nav, "page-list");
        }
    }
    if source.toc.is_empty() {
        let ncx_item = spine_toc.and_then(|id| manifest.get(id)).or_else(|| {
            manifest
                .values()
                .find(|i| i.media == "application/x-dtbncx+xml")
        });
        if let Some(item) = ncx_item {
            let item = effective_item(manifest, item);
            source.toc_base = resolve(opf_path, &item.href);
            if let Ok(ncx) = read_entry(zip, &source.toc_base) {
                source.toc = parse_ncx(&ncx);
            }
        }
    }
    source
}

/// Resolve raw entries against the chapters' archive paths. `anchor_offset`
/// gives the character offset of a fragment inside a chapter (by chapter
/// index); the opening that does not read chapter text returns `None`.
pub(crate) fn resolve_toc(
    mut raw: Vec<RawTocEntry>,
    base_path: &str,
    chapter_hrefs: &[&str],
    anchor_offset: &mut dyn FnMut(usize, &str) -> Option<usize>,
) -> Vec<TocEntry> {
    raw.truncate(MAX_TOC_ENTRIES);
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
            let chapter_index = chapter_hrefs.iter().position(|c| *c == resolved);
            let char_offset = match (chapter_index, &fragment) {
                (Some(ci), Some(frag)) => anchor_offset(ci, frag),
                (Some(_), None) => Some(0),
                _ => None,
            };
            TocEntry {
                label,
                href: resolved,
                fragment,
                level,
                chapter_index,
                char_offset: char_offset.map(crate::location::CharOffset),
                epub_type,
            }
        })
        .collect()
}
