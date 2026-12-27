//! eReader PDB (PNRdPPrs), DRM-free books only.

use super::common::*;
use super::*;
use crate::book::BookParts;

/// Parse a DRM-free eReader book (`PNRdPPrs`): PalmDOC- or
/// zlib-compressed PML text records, PNG image records and a
/// metadata record, per the public MobileRead description of
/// the DropBook header. DRM variants (compression 260/272,
/// keyed to the purchaser) are rejected; no decryption is
/// attempted.
pub(crate) fn parse_ereader_book(
    bytes: &[u8],
    offsets: &[usize],
    title_hint: &str,
) -> Result<BookParts> {
    const MAX_TEXT_BYTES: usize = 64 * 1024 * 1024;
    let record = |index: usize| -> Option<&[u8]> {
        let start = *offsets.get(index)?;
        let end = offsets.get(index + 1).copied().unwrap_or(bytes.len());
        if start > end || end > bytes.len() {
            return None;
        }
        bytes.get(start..end)
    };
    let header = record(0).ok_or(Error::missing("ereader header record"))?;
    if header.len() < 54 {
        return Err(Error::missing("ereader header record"));
    }
    let h_u16 = |at: usize| -> usize { u16::from_be_bytes([header[at], header[at + 1]]) as usize };
    let compression = h_u16(0);
    if compression == 260 || compression == 272 {
        return Err(Error::protected(
            crate::info::Protection::Drm,
            "ereader drm",
        ));
    }
    if !matches!(compression, 1 | 2 | 10) {
        return Err(Error::unsupported("ereader compression"));
    }
    let non_text_start = h_u16(12);
    let image_count = h_u16(20);
    let has_metadata = h_u16(24) != 0;
    let footnote_count = h_u16(28);
    let sidebar_count = h_u16(30);
    let image_start = h_u16(40);
    let metadata_start = h_u16(44);
    let footnote_start = h_u16(48);
    let sidebar_start = h_u16(50);
    let last_data = h_u16(52);
    let record_count = offsets.len();
    let decompress = |data: &[u8], cap: usize| -> Result<Vec<u8>> {
        match compression {
            1 => {
                if data.len() > cap {
                    Err(Error::limit_exceeded("ereader text size"))
                } else {
                    Ok(data.to_vec())
                }
            }
            2 => crate::mobi::palmdoc_decompress(data, cap),
            _ => {
                let mut out = Vec::new();
                crate::cancel::Stoppable(flate2::read::ZlibDecoder::new(data))
                    .take(cap as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|_| Error::unsupported("ereader zlib record"))?;
                if out.len() > cap {
                    return Err(Error::limit_exceeded("ereader text size"));
                }
                Ok(out)
            }
        }
    };
    // Text records run 1..first non-text record. The header's
    // own starts bound the range defensively.
    let mut text_end = if non_text_start > 1 {
        non_text_start
    } else {
        record_count
    };
    for start in [image_start, metadata_start, footnote_start, sidebar_start] {
        if start > 1 && start < text_end {
            text_end = start;
        }
    }
    if text_end <= 1 || text_end > record_count {
        return Err(Error::missing("ereader text records"));
    }
    let mut raw = Vec::new();
    for i in 1..text_end {
        let data = record(i).ok_or(Error::missing("ereader text record"))?;
        let chunk = decompress(data, MAX_TEXT_BYTES - raw.len())?;
        raw.extend(chunk);
    }
    // Declared cp1252; UTF-8 is accepted when it validates so
    // newer/Japanese PML survives.
    let decode_cp1252 = |raw: &[u8]| -> String {
        if std::str::from_utf8(raw).is_ok() {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            encoding_rs::WINDOWS_1252.decode(raw).0.into_owned()
        }
    };
    let pml = decode_cp1252(&raw);

    // Image records: `PNG ` + 32-byte name + 22 unknown bytes +
    // width/height + PNG data.
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    let mut warnings = Warnings::default();
    if image_count > 0 && image_start > 0 {
        for i in 0..image_count.min(10_000) {
            let Some(data) = record(image_start + i) else {
                warnings.push(BookWarningKind::ResourceMissing, None);
                break;
            };
            if data.len() < 62 || &data[0..4] != b"PNG " {
                warnings.push(BookWarningKind::ResourceUnsupported, None);
                continue;
            }
            let name = String::from_utf8_lossy(&data[4..36])
                .trim_end_matches('\0')
                .trim()
                .to_string();
            if name.is_empty() || name.contains("..") {
                warnings.push(BookWarningKind::ResourceUnreadable, None);
                continue;
            }
            let png = &data[62..];
            if png.len() > MAX_IMAGE_BYTES {
                warnings.push(
                    BookWarningKind::LimitReached(crate::Limit::EntryBytes),
                    Some(&name),
                );
                continue;
            }
            total_image_bytes = total_image_bytes.saturating_add(png.len());
            if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            images.insert(name, png.to_vec());
        }
    }
    // Footnote/sidebar sections: an id list record followed by
    // one compressed text record per id.
    let read_notes = |start: usize, count: usize| -> Vec<(String, String)> {
        let mut notes = Vec::new();
        if count == 0 || start == 0 || start >= record_count {
            return notes;
        }
        let Some(ids_raw) = record(start) else {
            return notes;
        };
        let ids: Vec<String> = ids_raw
            .split(|b| *b == 0)
            .map(|s| decode_cp1252(s).trim().to_string())
            .filter(|s| !s.is_empty())
            .take(count.min(10_000))
            .collect();
        for (i, id) in ids.into_iter().enumerate() {
            if let Some(data) = record(start + 1 + i) {
                if let Ok(text) = decompress(data, 4 * 1024 * 1024) {
                    notes.push((id, decode_cp1252(&text)));
                }
            }
        }
        notes
    };
    let footnotes = read_notes(footnote_start, footnote_count);
    let sidebars = read_notes(sidebar_start, sidebar_count);
    let _ = last_data;

    // Metadata record: NUL-separated title/author/copyright/
    // publisher/isbn, followed by a `MeTaInFo` record.
    let mut metadata = Metadata::default();
    let mut title = String::new();
    if has_metadata && metadata_start > 0 && metadata_start < record_count {
        if let Some(data) = record(metadata_start) {
            let fields: Vec<String> = data
                .split(|b| *b == 0)
                .map(|s| decode_cp1252(s).trim().to_string())
                .collect();
            if let Some(t) = fields.first().filter(|t| !t.is_empty()) {
                title = t.clone();
            }
            if let Some(author) = fields.get(1).filter(|a| !a.is_empty()) {
                metadata.creators.push(author.clone());
            }
            if let Some(rights) = fields.get(2).filter(|r| !r.is_empty()) {
                metadata.rights = Some(rights.clone());
            }
            if let Some(publisher) = fields.get(3).filter(|p| !p.is_empty()) {
                metadata.publisher = Some(publisher.clone());
            }
            if let Some(isbn) = fields.get(4).filter(|i| !i.is_empty()) {
                metadata.identifier = Some(isbn.clone());
            }
        }
    }
    // Invisible PML metadata block as a fallback.
    for (key, slot) in [
        ("TITLE", 0usize),
        ("AUTHOR", 1),
        ("PUBLISHER", 2),
        ("EISBN", 3),
    ] {
        if let Some(value) = pml_meta_value(&pml, key) {
            match slot {
                0 if title.is_empty() => title = value,
                1 if metadata.creators.is_empty() => metadata.creators.push(value),
                2 if metadata.publisher.is_none() => metadata.publisher = Some(value),
                3 if metadata.identifier.is_none() => metadata.identifier = Some(value),
                _ => {}
            }
        }
    }
    if title.is_empty() {
        let db_name = bytes[..32]
            .split(|b| *b == 0)
            .next()
            .map(|name| decode_cp1252(name).trim().to_string())
            .filter(|name| !name.is_empty());
        title = db_name.unwrap_or_else(|| title_hint.to_string());
    }
    metadata.titles = vec![title.clone()];

    let (chapters, toc) = pml_to_chapters(&pml, &title, &footnotes, &sidebars);
    if chapters.is_empty() {
        return Err(Error::missing("ereader text"));
    }
    let cover = images
        .keys()
        .find(|name| name.eq_ignore_ascii_case("cover.png"))
        .map(|name| crate::book::Cover::new(name.clone(), "image/png"));
    let mut book = BookParts {
        title,
        chapters,
        images: crate::book::shared_images(images),
        toc,
        metadata,
        cover,
        warnings: warnings.0,
        ..BookParts::default()
    };
    crate::html::warn_pictures_not_in_book(&mut book);
    Ok(book)
}

pub(crate) fn pml_meta_value(pml: &str, key: &str) -> Option<String> {
    let head = &pml[..pml.floor_char_boundary(8192)];
    let at = head.find(&format!("{key}=\""))? + key.len() + 2;
    let end = head[at..].find('"')? + at;
    let value = head[at..end].trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// Convert PML to chapters. `\x...\x` (and `\Xn`) start a
/// chapter; footnote/sidebar bodies are appended to the last
/// chapter as anchored asides so `\Fn`/`\Sd` links resolve.
pub(crate) fn pml_to_chapters(
    pml: &str,
    title: &str,
    footnotes: &[(String, String)],
    sidebars: &[(String, String)],
) -> (Vec<ChapterPart>, Vec<TocEntry>) {
    // Split into (level, chapter title, body pml) at \x / \Xn.
    let mut sections: Vec<(usize, String, String)> = vec![(0, String::new(), String::new())];
    let chars: Vec<char> = pml.chars().collect();
    let mut i = 0usize;
    let mut pace = crate::cancel::Pace::default();
    while i < chars.len() {
        if pace.stop(i) {
            break;
        }
        if chars[i] == '\\' && i + 1 < chars.len() && (chars[i + 1] == 'x' || chars[i + 1] == 'X') {
            let mut j = i + 2;
            let mut level = 0usize;
            if chars[i + 1] == 'X' && j < chars.len() && chars[j].is_ascii_digit() {
                level = chars[j].to_digit(10).unwrap_or(0) as usize;
                j += 1;
            }
            // Chapter title runs to the matching \x / \Xn.
            let mut label = String::new();
            let mut k = j;
            let mut closed = false;
            while k < chars.len() {
                if chars[k] == '\\'
                    && k + 1 < chars.len()
                    && (chars[k + 1] == 'x' || chars[k + 1] == 'X')
                {
                    closed = true;
                    break;
                }
                label.push(chars[k]);
                k += 1;
            }
            if closed {
                let label = pml_plain(&label);
                sections.push((level, label, String::new()));
                // Skip the closing tag (and its level digit).
                i = k + 2;
                if i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                continue;
            }
        }
        sections.last_mut().unwrap().2.push(chars[i]);
        i += 1;
    }
    // Drop an empty front section when real chapters follow.
    if sections.len() > 1 && pml_plain(&sections[0].2).trim().is_empty() {
        sections.remove(0);
    }
    let mut chapters = Vec::new();
    let mut toc = Vec::new();
    for (index, (level, label, body_pml)) in sections.iter().enumerate() {
        if crate::cancel::is_cancelled() {
            break;
        }
        let mut body = String::new();
        if !label.trim().is_empty() {
            body.push_str(&format!("<h1>{}</h1>", escape_html(label.trim())));
        }
        body.push_str(&pml_body_html(body_pml));
        if index + 1 == sections.len() {
            for (id, text) in footnotes.iter().chain(sidebars.iter()) {
                body.push_str(&format!(
                    "<aside id=\"{}\" epub:type=\"footnote\">{}</aside>",
                    escape_html(id),
                    pml_body_html(text)
                ));
            }
        }
        if body.trim().is_empty() {
            body.push_str("<p></p>");
        }
        let href = format!("chapter{}.html", index + 1);
        if !label.trim().is_empty() {
            toc.push(TocEntry {
                label: label.trim().to_string(),
                href: href.clone(),
                fragment: None,
                level: *level,
                chapter_index: Some(index),
                char_offset: Some(CharOffset::new(0)),
                epub_type: None,
            });
        }
        let mut part = chapter(&href, wrap_xhtml(title, &body), index);
        // 1 つの文書を見出しで分けている。
        part.continued = index > 0;
        chapters.push(part);
    }
    (chapters, toc)
}

/// PML with all tags removed (chapter labels, emptiness).
pub(crate) fn pml_plain(pml: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = pml.chars().collect();
    let mut i = 0usize;
    let mut invisible = false;
    let mut pace = crate::cancel::Pace::default();
    while i < chars.len() {
        if pace.stop(i) {
            break;
        }
        if chars[i] == '\\' && i + 1 < chars.len() {
            if chars[i + 1] == 'v' {
                invisible = !invisible;
                i += 2;
                continue;
            }
            let (consumed, text) = pml_tag(&chars, i);
            if !invisible {
                if let Some(text) = text {
                    out.push_str(&text);
                }
            }
            i += consumed.max(1);
        } else {
            if !invisible {
                out.push(chars[i]);
            }
            i += 1;
        }
    }
    out
}

/// One PML tag at `chars[i] == '\\'`: (chars consumed, literal
/// text the tag stands for, if any). Style tags are handled by
/// the HTML converter, which shares this scanner for the
/// argument-carrying tags.
pub(crate) fn pml_tag(chars: &[char], i: usize) -> (usize, Option<String>) {
    let Some(&tag) = chars.get(i + 1) else {
        return (1, None);
    };
    match tag {
        '\\' => (2, Some("\\".to_string())),
        '-' => (2, Some("\u{00ad}".to_string())),
        'a' => {
            // \aXXX decimal Windows-1252 code.
            let digits: String = chars[i + 2..]
                .iter()
                .take(3)
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if digits.len() == 3 {
                let byte = digits.parse::<u8>().unwrap_or(b'?');
                let text = encoding_rs::WINDOWS_1252.decode(&[byte]).0.into_owned();
                (5, Some(text))
            } else {
                (2, None)
            }
        }
        'U' => {
            let hex: String = chars[i + 2..]
                .iter()
                .take(4)
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            if hex.len() == 4 {
                let c = u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{fffd}');
                (6, Some(c.to_string()))
            } else {
                (2, None)
            }
        }
        _ => (2, None),
    }
}

/// PML body to HTML paragraphs with inline styles, images and
/// links. Unknown tags are dropped, their text kept.
pub(crate) fn pml_body_html(pml: &str) -> String {
    // Footnote/sidebar definitions at the end of the PML are
    // not body text.
    let pml = match pml.find("<footnote").or_else(|| pml.find("<sidebar")) {
        Some(at) => &pml[..at],
        None => pml,
    };
    let chars: Vec<char> = pml.chars().collect();
    let mut out = String::new();
    let mut para = String::new();
    let mut invisible = false;
    let mut bold = false;
    let mut italic = false;
    let mut underline = false;
    let mut strike = false;
    let mut smallcaps = false;
    let mut align: Option<&str> = None;
    let flush = |out: &mut String, para: &mut String, align: Option<&str>| {
        let text = para.trim().to_string();
        para.clear();
        if !text.is_empty() {
            match align {
                Some(a) => out.push_str(&format!("<p style=\"text-align:{a}\">{text}</p>")),
                None => out.push_str(&format!("<p>{text}</p>")),
            }
        }
    };
    let mut i = 0usize;
    let mut pace = crate::cancel::Pace::default();
    while i < chars.len() {
        if pace.stop(i) {
            break;
        }
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let tag = chars[i + 1];
            // Argument tags: \m="img", \q="#a", \Q="a",
            // \Fn="id", \Sd="id", \w="50%", \T="50%",
            // \Cn="title".
            let arg_tag = |chars: &[char], i: usize, name_len: usize| -> Option<(String, usize)> {
                let rest: String = chars[i + 1 + name_len..].iter().take(300).collect();
                let inner = rest.strip_prefix("=\"")?;
                let end = inner.find('"')?;
                Some((
                    inner[..end].to_string(),
                    1 + name_len + 2 + inner[..end].chars().count() + 1,
                ))
            };
            match tag {
                'v' => {
                    invisible = !invisible;
                    i += 2;
                    continue;
                }
                'p' => {
                    flush(&mut out, &mut para, align);
                    out.push_str("<hr/>");
                    i += 2;
                    continue;
                }
                'b' | 'B' => {
                    para.push_str(if bold { "</strong>" } else { "<strong>" });
                    bold = !bold;
                    i += 2;
                    continue;
                }
                'i' => {
                    para.push_str(if italic { "</em>" } else { "<em>" });
                    italic = !italic;
                    i += 2;
                    continue;
                }
                'u' => {
                    para.push_str(if underline { "</u>" } else { "<u>" });
                    underline = !underline;
                    i += 2;
                    continue;
                }
                'o' => {
                    para.push_str(if strike { "</s>" } else { "<s>" });
                    strike = !strike;
                    i += 2;
                    continue;
                }
                'k' => {
                    para.push_str(if smallcaps {
                        "</span>"
                    } else {
                        "<span style=\"font-variant:small-caps\">"
                    });
                    smallcaps = !smallcaps;
                    i += 2;
                    continue;
                }
                'c' => {
                    flush(&mut out, &mut para, align);
                    align = if align == Some("center") {
                        None
                    } else {
                        Some("center")
                    };
                    i += 2;
                    continue;
                }
                'r' => {
                    flush(&mut out, &mut para, align);
                    align = if align == Some("right") {
                        None
                    } else {
                        Some("right")
                    };
                    i += 2;
                    continue;
                }
                'S' if i + 2 < chars.len() && chars[i + 2] == 'p' => {
                    // \Sp toggles superscript; tracked by a
                    // sentinel in the paragraph is overkill, so
                    // emit balanced tags via a counter-free
                    // approach: alternate on presence.
                    if para.matches("<sup>").count() > para.matches("</sup>").count() {
                        para.push_str("</sup>");
                    } else {
                        para.push_str("<sup>");
                    }
                    i += 3;
                    continue;
                }
                'S' if i + 2 < chars.len() && chars[i + 2] == 'b' => {
                    if para.matches("<sub>").count() > para.matches("</sub>").count() {
                        para.push_str("</sub>");
                    } else {
                        para.push_str("<sub>");
                    }
                    i += 3;
                    continue;
                }
                'F' if i + 2 < chars.len() && chars[i + 2] == 'n' => {
                    if let Some((id, consumed)) = arg_tag(&chars, i, 2) {
                        para.push_str(&format!(
                            "<a href=\"#{}\" epub:type=\"noteref\">",
                            escape_html(&id)
                        ));
                        i += consumed;
                    } else {
                        para.push_str("</a>");
                        i += 3;
                    }
                    continue;
                }
                'S' if i + 2 < chars.len() && chars[i + 2] == 'd' => {
                    if let Some((id, consumed)) = arg_tag(&chars, i, 2) {
                        para.push_str(&format!("<a href=\"#{}\">", escape_html(&id)));
                        i += consumed;
                    } else {
                        para.push_str("</a>");
                        i += 3;
                    }
                    continue;
                }
                'm' => {
                    if let Some((name, consumed)) = arg_tag(&chars, i, 1) {
                        flush(&mut out, &mut para, align);
                        out.push_str(&format!(
                            "<p><img src=\"{}\" alt=\"\"/></p>",
                            escape_html(&name)
                        ));
                        i += consumed;
                    } else {
                        i += 2;
                    }
                    continue;
                }
                'q' => {
                    if let Some((href, consumed)) = arg_tag(&chars, i, 1) {
                        para.push_str(&format!("<a href=\"{}\">", escape_html(&href)));
                        i += consumed;
                    } else {
                        para.push_str("</a>");
                        i += 2;
                    }
                    continue;
                }
                'Q' => {
                    if let Some((id, consumed)) = arg_tag(&chars, i, 1) {
                        para.push_str(&format!("<a id=\"{}\"></a>", escape_html(&id)));
                        i += consumed;
                    } else {
                        i += 2;
                    }
                    continue;
                }
                'w' => {
                    flush(&mut out, &mut para, align);
                    out.push_str("<hr/>");
                    i += arg_tag(&chars, i, 1).map(|(_, n)| n).unwrap_or(2);
                    continue;
                }
                'T' | 'C' => {
                    // Indent / chapter-listing mark: no body text.
                    let name_len =
                        if tag == 'C' && i + 2 < chars.len() && chars[i + 2].is_ascii_digit() {
                            2
                        } else {
                            1
                        };
                    i += arg_tag(&chars, i, name_len).map(|(_, n)| n).unwrap_or(2);
                    continue;
                }
                _ => {
                    let (consumed, text) = pml_tag(&chars, i);
                    if !invisible {
                        if let Some(text) = text {
                            para.push_str(&escape_html(&text));
                        }
                    }
                    i += consumed.max(1);
                    continue;
                }
            }
        }
        if invisible {
            i += 1;
            continue;
        }
        if c == '\n' {
            // Blank line ends a paragraph; single newline is a
            // space (PML wraps at line ends).
            if chars.get(i + 1) == Some(&'\n') {
                flush(&mut out, &mut para, align);
            } else if !para.ends_with(' ') && !para.is_empty() {
                para.push(' ');
            }
            i += 1;
            continue;
        }
        if c != '\r' {
            para.push_str(&escape_html(&c.to_string()));
        }
        i += 1;
    }
    flush(&mut out, &mut para, align);
    out
}
