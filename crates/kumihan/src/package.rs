//! The package of an EPUB: `META-INF/container.xml`, the OPF package
//! document, the manifest, the spine, the CSS that sets the writing
//! direction and the table of contents (nav or NCX).
//!
//! [`crate::epub`] (the full opening) and [`crate::open_info`] (which reads no
//! chapter body) both read the package through the functions here, so the two
//! always take the same rendition, the same metadata, the same reading order
//! and the same table of contents from the same archive. What only the full
//! opening reads stays in `epub`: the media overlays, fonts and images, and
//! the chapter text itself.

use std::collections::HashMap;
use std::io::{Read, Seek};

use crate::book::RenditionSpread;
use crate::book::*;
use crate::display::Size;
use crate::epub::parse_clock_ms;
use crate::formats::is_picture_media;
use crate::html::*;
use crate::xml_text::XmlText;

pub(crate) fn push_capped(list: &mut Vec<String>, value: String) {
    // 上限より 1 件多く持つ。切ったことは、本を作る所が知らせる。
    if list.len() <= MAX_METADATA_VALUES && !list.contains(&value) {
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
                // 上限より 1 件多く持つ。切ったことは、本を作る所が知らせる。
                if renditions.len() > MAX_RENDITIONS {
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
                            // 上限より 1 件多く持つ。切ったことは、本を作る所が知らせる。
                            v.split_whitespace()
                                .take(MAX_METADATA_VALUES + 1)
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
        let Ok(opf) = read_xml_entry(zip, &rendition.package_href) else {
            continue;
        };
        enrich_rendition(rendition, &opf);
    }
}

/// [`enrich_renditions`] for one package document that has been read.
fn enrich_rendition(rendition: &mut PublicationRendition, opf: &str) {
    let mut reader = quick_xml::Reader::from_str(opf);
    let mut capture: Option<String> = None;
    let mut xml = XmlText::capped(MAX_METADATA_VALUE_BYTES);
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                let name = e.name();
                match name.as_ref() {
                    "dc:title" | "dc:language" => {
                        capture = Some(name.as_ref().to_string());
                        text.clear();
                    }
                    "meta" => {
                        if let Some(prop) = attr(&e, "property") {
                            if matches!(prop.as_str(), "rendition:layout" | "schema:accessMode") {
                                capture = Some(prop);
                                text.clear();
                            }
                        }
                    }
                    // Metadata is over; stop scanning.
                    "manifest" | "spine" => break,
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                // `property` の値を読んでいる要素の名前は `meta`。
                let closes = capture
                    .as_deref()
                    .is_some_and(|name| name == e.name().as_ref() || e.name().as_ref() == "meta");
                if let Some(name) = capture.take_if(|_| closes) {
                    let value = text.trim().to_string();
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
                                if rendition.access_modes.len() <= MAX_METADATA_VALUES
                                    && !rendition.access_modes.contains(&value) =>
                            {
                                rendition.access_modes.push(value);
                            }
                            _ => {}
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            // 値を読んでいない間の字は写さない。文書型宣言の実体は、いつでも覚える。
            Ok(event) => {
                if capture.is_some() || matches!(event, quick_xml::events::Event::DocType(_)) {
                    xml.push(&mut text, &event);
                }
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
        if let (Some(size), Some(media)) = (options.viewport, &rendition.media) {
            if crate::css::eval_media_query(media, size.width, size.height) {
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
    /// `epub::open` と `open_info` が同じ規則で選ぶための入口。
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
    /// `id` of the `itemref` itself.
    pub(crate) itemref_id: Option<String>,
    pub(crate) linear: bool,
    /// Position in the spine without the `itemref`s that name no manifest
    /// item (see [`Chapter::spine_index`]).
    pub(crate) spine_index: usize,
    /// 絵を直に置いた項目。章の文書は無いので、作る。
    pub(crate) picture: bool,
    /// SVG の文書。
    pub(crate) svg: bool,
}

/// Whether a spine item of this media type is a chapter.
pub(crate) fn is_chapter_media(media: &str) -> bool {
    matches!(
        media,
        "application/xhtml+xml"
            | "application/x-dtbook+xml"
            | "text/html"
            | "text/x-oeb1-document"
            // An SVG document in the spine is a chapter of its own
            // (Hayate Reader reads it as one); its `<svg>` becomes
            // one inline image.
            | "image/svg+xml"
    )
}

/// The chapters of a spine, with the rules both the full opening
/// and `open_info` share: an `itemref` that names no manifest item is not part of
/// the reading order and is not counted in `spine_index`; the item's
/// fallback chain picks the document actually read; XHTML, DTBook, legacy
/// HTML and SVG documents are chapters, other items (raster images, ...)
/// are not.
pub(crate) fn spine_chapter_entries<'a>(
    opf_path: &str,
    manifest: &Manifest,
    spine: impl Iterator<Item = (&'a str, bool, Option<&'a str>)>,
) -> Vec<SpineChapterEntry> {
    let mut out = Vec::new();
    // 章はたいてい spine の項目と同じ数なので、伸ばし直さないように先に取る。
    out.reserve_exact(spine.size_hint().1.unwrap_or(0));
    let known = spine.filter(|(idref, _, _)| manifest.contains_key(idref));
    for (spine_index, (idref, linear, itemref_id)) in known.enumerate() {
        let item = effective_item(manifest, &manifest[idref]);
        let picture = is_picture_media(&item.media);
        if picture || is_chapter_media(&item.media) {
            out.push(SpineChapterEntry {
                picture,
                svg: item.media == "image/svg+xml",
                href: resolve(opf_path, &item.href),
                idref: idref.to_string(),
                itemref_id: itemref_id.map(str::to_string),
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

type TocEntries = Vec<(String, String, usize, Option<String>)>;

/// The lists of an EPUB 3 nav document. Entries are (label, href, level, epub:type).
pub(crate) struct NavDocument {
    /// The `epub:type="toc"` nav (or the first nav, or the whole document),
    /// nested `ol`/`li`/`a`.
    pub(crate) toc: TocEntries,
    /// The `landmarks` nav; empty when there is none.
    pub(crate) landmarks: TocEntries,
    /// The `page-list` nav; empty when there is none.
    pub(crate) page_list: TocEntries,
}

/// 目次の文書の節。題の字の HTML の名前（`&hellip;` など）も解く。
fn toc_nodes(source: &str) -> Nodes<'_> {
    Nodes::new(source).with_names(quick_xml::escape::resolve_html5_entity)
}

/// Parse an EPUB 3 nav document.
pub(crate) fn parse_nav_document(xhtml: &str) -> NavDocument {
    // 本文と同じ下ごしらえと区切り方で読む。下ごしらえは 3 つの読みで 1 回。
    let cleaned = prepare(xhtml);
    let typed =
        |kind: &str| nav_entries_of(&cleaned, |tag| has_epub_type(tag, kind)).unwrap_or_default();
    NavDocument {
        toc: nav_entries_of(&cleaned, |tag| has_epub_type(tag, "toc"))
            .or_else(|| nav_entries_of(&cleaned, |_| true))
            .unwrap_or_else(|| list_entries(&mut toc_nodes(&cleaned), false)),
        landmarks: typed("landmarks"),
        page_list: typed("page-list"),
    }
}

fn has_epub_type(tag: &str, kind: &str) -> bool {
    tag_attr(tag, "epub:type").is_some_and(|t| t.split_whitespace().any(|x| x == kind))
}

/// `wanted` に合う最初の `nav` の中の項目。合う `nav` が無ければ `None`。
fn nav_entries_of(xhtml: &str, wanted: impl Fn(&str) -> bool) -> Option<TocEntries> {
    let mut nodes = toc_nodes(xhtml);
    loop {
        if let Node::Open(open) = nodes.next()? {
            if open.local() == "nav" && !open.self_closing && wanted(open.tag) {
                return Some(list_entries(&mut nodes, true));
            }
        }
    }
}

/// 並びの中のリンクを項目にする。`in_nav` なら、最初の `</nav>` で終える。
fn list_entries(nodes: &mut Nodes<'_>, in_nav: bool) -> TocEntries {
    let mut entries = Vec::new();
    let mut list_depth = 0usize;
    // (href, 題, epub:type, `a` を開いた所の並びの深さ)
    let mut link: Option<(String, Gathered, Option<String>, usize)> = None;
    let ends = RubyEnds::new(nodes.source());
    // 開いている項目を、題と行き先があれば載せる。
    let push = |entries: &mut TocEntries,
                link: &mut Option<(String, Gathered, Option<String>, usize)>| {
        let Some((href, label, epub_type, depth)) = link.take() else {
            return;
        };
        let label = label.label();
        // One past the cap is kept, so that the cut can be told.
        if !href.is_empty() && !label.is_empty() && entries.len() <= MAX_TOC_ENTRIES {
            entries.push((label, href, depth.saturating_sub(1), epub_type));
        }
    };
    for node in nodes {
        match &node {
            Node::Close(name) if in_nav && local_of(name) == "nav" => break,
            Node::Open(open) if matches!(open.local(), "ol" | "ul") => {
                if !open.self_closing {
                    list_depth += 1;
                }
            }
            Node::Close(name) if matches!(local_of(name), "ol" | "ul") => {
                push(&mut entries, &mut link);
                list_depth = list_depth.saturating_sub(1);
            }
            Node::Close(name) if matches!(local_of(name), "li" | "a") => {
                push(&mut entries, &mut link);
            }
            // 自己閉じの `a` は本文の中の位置の印で、項目を閉じない。
            Node::Open(open) if open.local() == "a" && !open.self_closing => {
                push(&mut entries, &mut link);
                if let Some(href) = tag_attr(open.tag, "href") {
                    let epub_type = tag_attr(open.tag, "epub:type").map(|t| t.into_owned());
                    link = Some((
                        href.into_owned(),
                        Gathered::default(),
                        epub_type,
                        list_depth,
                    ));
                }
            }
            _ => {
                if let Some((_, label, _, _)) = &mut link {
                    label.feed(&node, &ends);
                }
            }
        }
    }
    push(&mut entries, &mut link);
    entries
}

/// Parse an EPUB 2 NCX: nested `navPoint` under `navMap`.
pub(crate) fn parse_ncx(ncx: &str) -> TocEntries {
    // Stack of open navPoints: (open sequence, label, href, level).
    // Entries close child-first, so sort by open sequence at the end
    // to restore document order.
    let mut stack: Vec<(usize, String, Option<String>, usize)> = Vec::new();
    // 開いている `navPoint` の数。積むのは段の上限の分までで、それより深い所は、
    // 上の項目を先に載せて入れ替える（題と行き先は、子より前に書かれる）。
    let mut open_points = 0usize;
    let mut done: Vec<(usize, String, String, usize)> = Vec::new();
    let mut seq = 0usize;
    let mut in_text = false;
    // XML としての誤りがあっても読めるように、本文と同じ字句解析で区切る。
    for node in toc_nodes(ncx) {
        match node {
            Node::Text(text) => {
                if let Some((_, label, _, _)) = stack.last_mut().filter(|_| in_text) {
                    label.push_str(&text);
                }
            }
            Node::Open(open) => match open.local() {
                "navpoint" if !open.self_closing => {
                    // 上限より 1 段深い所まで持つ。浅くしたことは、本を作る所が知らせる。
                    if stack.len() > MAX_TOC_LEVEL + 1 {
                        if let Some(point) = stack.pop() {
                            finish_point(point, &mut done);
                        }
                    }
                    let level = open_points.min(MAX_TOC_LEVEL + 1);
                    open_points += 1;
                    stack.push((seq, String::new(), None, level));
                    seq += 1;
                }
                "text" => in_text = !open.self_closing,
                "content" => {
                    if let (Some(src), Some((_, _, href, _))) =
                        (tag_attr(open.tag, "src"), stack.last_mut())
                    {
                        *href = Some(src.into_owned());
                    }
                }
                _ => {}
            },
            Node::Close(name) => match local_of(&name) {
                "navpoint" => {
                    // 入れ替えで先に載せた項目の閉じは、積んだ物を閉じない。
                    let level = open_points.saturating_sub(1).min(MAX_TOC_LEVEL + 1);
                    open_points = open_points.saturating_sub(1);
                    if stack.last().is_some_and(|point| point.3 == level) {
                        if let Some(point) = stack.pop() {
                            finish_point(point, &mut done);
                        }
                    }
                }
                "text" => in_text = false,
                _ => {}
            },
        }
    }
    // 途中で切れた NCX でも、開いたままの項目を載せる。
    while let Some(point) = stack.pop() {
        finish_point(point, &mut done);
    }
    done.sort_by_key(|(seq, _, _, _)| *seq);
    done.into_iter()
        .map(|(_, label, href, level)| (label, href, level, None))
        .collect()
}

/// 読み終えた `navPoint` を、題と行き先があれば載せる。
fn finish_point(
    (seq, label, href, level): (usize, String, Option<String>, usize),
    done: &mut Vec<(usize, String, String, usize)>,
) {
    let Some(href) = href else {
        return;
    };
    let label = collapse_ws(&label);
    if !label.is_empty() && !href.is_empty() {
        done.push((seq, label, href, level));
    }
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
    /// (idref, linear, itemref properties, itemref id), only the itemrefs
    /// that name a manifest item.
    pub(crate) spine: Vec<(String, bool, String, Option<String>)>,
    /// The idrefs of the itemrefs that name no manifest item.
    pub(crate) spine_unknown: Vec<String>,
    /// `toc` attribute of the spine: the id of the NCX item.
    pub(crate) spine_toc: Option<String>,
    /// CFI step of the spine element among the package children.
    pub(crate) spine_cfi_step: usize,
    /// `<meta name="cover" content="id">`.
    pub(crate) cover_id: Option<String>,
    pub(crate) fixed_layout: bool,
    /// Whether a spine declares right-to-left page progression. Whether
    /// the book is vertical is decided by [`crate::direction::is_vertical`].
    pub(crate) rtl_spine: bool,
    pub(crate) page_progression: PageProgressionDirection,
    /// Whether a spine gives the page progression; `page_progression` is left
    /// to right when none does.
    pub(crate) progression_declared: bool,
    pub(crate) rendition: Rendition,
    /// EPUB 2 `<reference>` elements: (type, title, href). `open_info`
    /// resolves them only with the navigation.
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
    let mut spine: Vec<(String, bool, String, Option<String>)> = Vec::new();
    let mut spine_toc: Option<String> = None;
    // CFI step of the spine element among package children.
    let mut spine_cfi_step = 6usize;
    let mut package_depth = 0usize;
    let mut package_children = 0usize;
    let mut title = String::new();
    let mut metadata = Metadata::default();
    let mut cover_id: Option<String> = None;
    let mut fixed_layout = false;
    let mut rtl_spine = false;
    let mut page_progression = PageProgressionDirection::Ltr;
    let mut progression_declared = false;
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
    let mut xml = XmlText::capped(MAX_METADATA_VALUE_BYTES);
    let mut text = String::new();
    // calibre の `<meta name="calibre:series">` と、その番号。
    let mut calibre_series: Option<String> = None;
    let mut calibre_index: Option<String> = None;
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
                        if guide_raw.len() <= MAX_TOC_ENTRIES {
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
                        let [id, href, media, properties, fallback, media_overlay] = attrs(
                            &e,
                            [
                                "id",
                                "href",
                                "media-type",
                                "properties",
                                "fallback",
                                "media-overlay",
                            ],
                        );
                        if let (Some(id), Some(href)) = (id, href) {
                            manifest.insert(
                                xml.decoded_whole(id),
                                ManifestItem {
                                    href: decode_entities(&href),
                                    media: media.unwrap_or_default(),
                                    properties: properties.unwrap_or_default(),
                                    fallback: fallback.map(|id| xml.decoded_whole(id)),
                                    media_overlay: media_overlay.map(|id| xml.decoded_whole(id)),
                                },
                            );
                        }
                    }
                    "itemref" => {
                        let [properties, idref, linear, id] =
                            attrs(&e, ["properties", "idref", "linear", "id"]);
                        let itemref_properties = properties.unwrap_or_default();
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
                                            rendition
                                                .spread
                                                .get_or_insert_with(|| RenditionSpread::from(v));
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
                        if let Some(idref) = idref.map(|idref| xml.decoded_whole(idref)) {
                            let linear = linear.as_deref() != Some("no");
                            spine.push((idref, linear, itemref_properties, id));
                        }
                    }
                    "spine" => {
                        match attr(&e, "page-progression-direction").as_deref() {
                            Some("rtl") => {
                                rtl_spine = true;
                                page_progression = PageProgressionDirection::Rtl;
                                progression_declared = true;
                            }
                            Some("ltr") => {
                                page_progression = PageProgressionDirection::Ltr;
                                progression_declared = true;
                            }
                            _ => {}
                        }
                        spine_toc = attr(&e, "toc").map(|id| xml.decoded_whole(id));
                    }
                    "meta" => {
                        let [name, content, property, refines] =
                            attrs(&e, ["name", "content", "property", "refines"]);
                        match name.as_deref() {
                            Some("cover") => cover_id = content.map(|id| xml.decoded_whole(id)),
                            Some(name @ ("calibre:series" | "calibre:series_index")) => {
                                let slot = if name == "calibre:series" {
                                    &mut calibre_series
                                } else {
                                    &mut calibre_index
                                };
                                let mut value = content
                                    .map(|value| xml.decoded(value).trim().to_string())
                                    .filter(|value| !value.is_empty());
                                if let Some(value) = &mut value {
                                    truncate_to_char_boundary(value, MAX_METADATA_VALUE_BYTES);
                                }
                                *slot = slot.take().or(value);
                            }
                            _ => {}
                        }
                        if let Some(prop) = property.filter(|_| !is_empty) {
                            let refines = refines.map(|r| r.trim_start_matches('#').to_string());
                            capture = Some(("meta".to_string(), Some(prop), refines, None, None));
                            text.clear();
                        }
                    }
                    name if name.starts_with("dc:") && !is_empty => {
                        let [id, role, file_as] = attrs(&e, ["id", "opf:role", "opf:file-as"]);
                        let file_as = file_as.map(|value| {
                            let mut value = xml.decoded(value);
                            truncate_to_char_boundary(&mut value, MAX_METADATA_VALUE_BYTES);
                            value
                        });
                        capture = Some((name.to_string(), None, id, role, file_as));
                        text.clear();
                    }
                    _ => {}
                }
            }
            event @ (quick_xml::events::Event::End(_) | quick_xml::events::Event::Eof) => {
                let (at_end_of_file, closes) = match &event {
                    quick_xml::events::Event::End(e) => {
                        package_depth = package_depth.saturating_sub(1);
                        let closes = capture
                            .as_ref()
                            .is_some_and(|(name, ..)| name == e.name().as_ref());
                        (false, closes)
                    }
                    // 閉じないまま終わる文書でも、読めた値は残す。
                    _ => (true, true),
                };
                if let Some((name, prop, elem_id, elem_role, elem_file_as)) =
                    &capture.take_if(|_| closes)
                {
                    let mut value = text.trim().to_string();
                    truncate_to_char_boundary(&mut value, MAX_METADATA_VALUE_BYTES);
                    if !value.is_empty() {
                        match (name.as_str(), prop.as_deref()) {
                            ("dc:title", _) => {
                                if metadata.titles.len() <= MAX_METADATA_VALUES {
                                    metadata.titles.push(value.clone());
                                }
                                if title.is_empty() {
                                    title = value;
                                }
                            }
                            ("dc:creator", _) => {
                                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                                if metadata.creators.len() <= MAX_METADATA_VALUES {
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
                                if metadata.languages.len() <= MAX_METADATA_VALUES {
                                    metadata.languages.push(value.clone());
                                }
                                metadata.language.get_or_insert(value);
                            }
                            ("dc:identifier", _) => {
                                if identifiers.len() < MAX_METADATA_VALUES {
                                    identifiers.push((elem_id.clone(), value.clone()));
                                }
                                if metadata.identifiers.len() <= MAX_METADATA_VALUES {
                                    metadata.identifiers.push(value.clone());
                                }
                                metadata.identifier.get_or_insert(value);
                            }
                            ("dc:subject", _) => {
                                if metadata.subjects.len() <= MAX_METADATA_VALUES {
                                    metadata.subjects.push(value)
                                }
                            }
                            ("dc:contributor", _) => {
                                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                                if metadata.contributors.len() <= MAX_METADATA_VALUES {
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
                                rendition
                                    .spread
                                    .get_or_insert_with(|| RenditionSpread::from(value.as_str()));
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
                                    <= MAX_METADATA_VALUES
                                {
                                    metadata.accessibility.access_mode_sufficient.push(
                                        value
                                            .split(',')
                                            .map(|v| v.trim().to_string())
                                            .filter(|v| !v.is_empty())
                                            .take(MAX_METADATA_VALUES + 1)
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
                                rendition.viewport =
                                    parse_viewport(&value).map(|(w, h)| Size::new(w, h));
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
                                    if metadata.meta_properties.len() <= MAX_METADATA_VALUES {
                                        metadata.meta_properties.push((prop.to_string(), value));
                                    }
                                }
                            },
                            _ => {}
                        }
                    }
                }
                if at_end_of_file {
                    break;
                }
            }
            event => {
                if capture.is_some() || matches!(event, quick_xml::events::Event::DocType(_)) {
                    xml.push(&mut text, &event);
                }
            }
        }
    }

    // `belongs-to-collection` があればそちらを使う。番号は、名前を取った側の物だけ。
    if metadata.series.is_none() && calibre_series.is_some() {
        metadata.series = calibre_series;
        metadata.series_index = calibre_index;
    }

    // An itemref whose idref names no manifest item is not part of the
    // reading order: Hayate Reader drops it before numbering the spine, and
    // `spine_index` (and so the chapter numbers and CFI steps built on it)
    // must count the same items.
    let spine_unknown: Vec<String> = spine
        .iter()
        .filter(|(idref, ..)| !manifest.contains_key(idref))
        .map(|(idref, ..)| idref.clone())
        .collect();
    spine.retain(|(idref, ..)| manifest.contains_key(idref));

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
        spine_unknown,
        spine_toc,
        spine_cfi_step,
        cover_id,
        fixed_layout,
        rtl_spine,
        page_progression,
        progression_declared,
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
    let container = read_xml_entry(zip, "META-INF/container.xml")?;
    let mut renditions = parse_container(&container);
    if renditions.is_empty() {
        return Err(Error::missing("rootfile"));
    }
    // The rendition past the limit only says that the list was cut: it is neither read nor chosen.
    let listed = renditions.len().min(MAX_RENDITIONS);
    // A book with one rendition, the usual one, has its package read once.
    let only = match &mut renditions[..listed] {
        [rendition] => {
            let opf = read_xml_entry(zip, &rendition.package_href)?;
            enrich_rendition(rendition, &opf);
            Some(opf)
        }
        several => {
            enrich_renditions(zip, several);
            None
        }
    };
    let selected = select_rendition(&renditions[..listed], options)?;
    renditions[selected].selected = true;
    let opf_path = renditions[selected].package_href.clone();
    let opf = match only {
        Some(opf) => opf,
        None => read_xml_entry(zip, &opf_path)?,
    };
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
    /// The paths of the listed sheets that could not be read.
    pub(crate) unread: Vec<String>,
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
        unread: Vec::new(),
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
            if crate::direction::declares_vertical(&css) {
                found.vertical = true;
            }
            found.all.push_str(&css);
            found.all.push('\n');
            found.files.push((href, css));
        } else if !href.contains("://") {
            found.unread.push(href);
        }
    }
    Ok(found)
}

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
    /// The path of a declared nav or NCX that could not be read, when nothing
    /// gave a table of contents.
    pub(crate) unreadable: Option<String>,
    /// The `<base>` of the nav was past a limit, and some entries do not use it.
    pub(crate) base_left_out: bool,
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
        unreadable: None,
        base_left_out: false,
    };
    let mut failed: Option<String> = None;
    if let Some(item) = manifest.nav_item() {
        let item = effective_item(manifest, item);
        source.toc_base = resolve(opf_path, &item.href);
        source.nav_base = source.toc_base.clone();
        if let Ok(nav) = read_xml_entry(zip, &source.toc_base) {
            let lists = parse_nav_document(&nav);
            source.toc = lists.toc;
            source.landmarks = lists.landmarks;
            source.page_list = lists.page_list;
            // 目次の文書の `<base>` は、その文書のリンクに効く（NCX には無い）。
            if let Some(base) = crate::html::Base::of_document(&source.toc_base, &nav) {
                let mut left = crate::html::Allowance::new(nav.len());
                for list in [
                    &mut source.toc,
                    &mut source.landmarks,
                    &mut source.page_list,
                ] {
                    for (_, href, ..) in list {
                        if let std::borrow::Cow::Owned(changed) = base.link_within(href, &mut left)
                        {
                            *href = changed;
                        }
                    }
                }
                source.base_left_out = left.used_up || base == crate::html::Base::LeftOut;
            }
        } else {
            failed = Some(source.toc_base.clone());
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
            if let Ok(ncx) = read_xml_entry(zip, &source.toc_base) {
                source.toc = parse_ncx(&ncx);
            } else {
                failed.get_or_insert_with(|| source.toc_base.clone());
            }
        }
    }
    if source.toc.is_empty() {
        source.unreadable = failed;
    }
    source
}
