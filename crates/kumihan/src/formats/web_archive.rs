//! Web archives: MHTML and WARC.

use super::common::*;
use super::*;
use crate::book::BookParts;
use crate::html::Base;

pub(crate) const MAX_ARCHIVE_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_ARCHIVE_PARTS: usize = 10_000;
pub(crate) const MAX_ARCHIVE_TOTAL_BYTES: usize = 512 * 1024 * 1024;

pub(crate) fn read_archive_capped(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_ARCHIVE_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    let bytes = crate::cancel::read_file(path)?;
    if bytes.len() as u64 > MAX_ARCHIVE_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    Ok(bytes)
}

/// Parse `Name: value` header blocks (MIME, HTTP, WARC share the
/// shape). Returns headers and the offset where the body starts.
pub(crate) fn parse_headers(bytes: &[u8]) -> (Vec<(String, String)>, usize) {
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let line_end = bytes[pos..]
            .iter()
            .position(|b| *b == b'\n')
            .map(|rel| pos + rel + 1)
            .unwrap_or(bytes.len());
        let line = String::from_utf8_lossy(&bytes[pos..line_end]);
        let line = line.trim_end_matches(['\r', '\n']);
        pos = line_end;
        if line.is_empty() {
            break;
        }
        if (line.starts_with(' ') || line.starts_with('\t')) && !headers.is_empty() {
            let last = headers.last_mut().expect("checked non-empty");
            last.1.push(' ');
            last.1.push_str(line.trim());
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            if headers.len() < 1_000 {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
            }
        }
        if pos > 1024 * 1024 {
            break;
        }
    }
    (headers, pos)
}

pub(crate) fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

pub(crate) fn header_param(value: &str, param: &str) -> Option<String> {
    for part in value.split(';').skip(1) {
        if let Some((name, raw)) = part.trim().split_once('=') {
            if name.trim().eq_ignore_ascii_case(param) {
                return Some(
                    raw.trim()
                        .trim_matches('"')
                        .trim_matches('<')
                        .trim_matches('>')
                        .to_string(),
                );
            }
        }
    }
    None
}

pub(crate) fn decode_quoted_printable(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'=' && i + 2 < bytes.len() {
            if bytes[i + 1] == b'\r' && bytes[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub(crate) fn decode_transfer(bytes: &[u8], encoding: Option<&str>) -> Vec<u8> {
    match encoding.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "base64" => base64_decode(&String::from_utf8_lossy(bytes)).unwrap_or_default(),
        "quoted-printable" => decode_quoted_printable(bytes),
        _ => bytes.to_vec(),
    }
}

pub(crate) fn decode_charset(bytes: &[u8], charset: Option<&str>) -> String {
    if let Some(label) = charset {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            return encoding.decode(bytes).0.into_owned();
        }
    }
    decode_text_bytes(bytes)
}

pub(crate) fn stored_part_name(location: Option<&str>, content_type: &str, index: usize) -> String {
    if let Some(location) = location {
        let tail = location
            .split(['?', '#'])
            .next()
            .unwrap_or(location)
            .rsplit('/')
            .next()
            .unwrap_or("");
        let clean: String = tail
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        if clean.contains('.') && clean.len() > 1 && clean.len() <= 128 {
            return clean;
        }
    }
    let ext = match content_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "text/css" => "css",
        _ => "bin",
    };
    format!("part-{index}.{ext}")
}

pub(crate) struct WebPart {
    content_type: String,
    location: Option<String>,
    content_id: Option<String>,
    charset: Option<String>,
    body: Vec<u8>,
}

/// Assemble a book from web-archive parts: HTML parts become
/// chapters, image parts go to the image map, CSS parts join the
/// stylesheet, and references (Content-Location URLs and `cid:`)
/// are rewritten to stored names. External references are left
/// as-is and never fetched.
pub(crate) fn book_from_web_parts(mut parts: Vec<WebPart>, title_hint: &str) -> Result<BookParts> {
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut css = String::new();
    let mut rewrites: Vec<(String, String)> = Vec::new();
    let mut total_image_bytes = 0usize;
    let mut warnings = Warnings::default();
    // 読む所は上限より 1 つ多く読む。超えた分は落として知らせる。
    if parts.len() > MAX_ARCHIVE_PARTS {
        parts.truncate(MAX_ARCHIVE_PARTS);
        warnings.push(BookWarningKind::LimitReached(crate::Limit::Chapters), None);
    }
    for (index, part) in parts.iter().enumerate() {
        if part.content_type.starts_with("image/")
            && part.body.len() <= MAX_IMAGE_BYTES
            && images.len() < MAX_ARCHIVE_PARTS
            && total_image_bytes + part.body.len() <= MAX_TOTAL_IMAGE_BYTES
        {
            let name = stored_part_name(part.location.as_deref(), &part.content_type, index + 1);
            let name = if images.contains_key(&name) {
                format!("{}-{name}", index + 1)
            } else {
                name
            };
            total_image_bytes += part.body.len();
            if let Some(location) = &part.location {
                rewrites.push((location.clone(), name.clone()));
            }
            if let Some(id) = &part.content_id {
                rewrites.push((format!("cid:{id}"), name.clone()));
            }
            images.insert(name, part.body.clone());
        } else if part.content_type.starts_with("image/") {
            let limit = if part.body.len() > MAX_IMAGE_BYTES {
                crate::Limit::EntryBytes
            } else {
                crate::Limit::ImageBytes
            };
            warnings.push(
                BookWarningKind::LimitReached(limit),
                part.location.as_deref(),
            );
        } else if part.content_type == "text/css" && css.len() >= 16 * 1024 * 1024 {
            warnings.push(
                BookWarningKind::LimitReached(crate::Limit::CssBytes),
                part.location.as_deref(),
            );
        } else if part.content_type == "text/css" {
            css.push_str(&decode_charset(&part.body, part.charset.as_deref()));
            css.push('\n');
        }
    }
    // `rooted` は、本の中を指す `<base>` のある頁。保存した物の名前は、`<base>` を当てない形にする。
    let rewrite = |text: &str, rooted: bool| -> String {
        let mut out = text.to_string();
        for (from, to) in &rewrites {
            if out.contains(from.as_str()) {
                // 相対の `Content-Location` は字の途中にも当たるので、`/` を足さない。
                out = if rooted && from.contains(':') {
                    out.replace(from.as_str(), &format!("/{to}"))
                } else {
                    out.replace(from.as_str(), to)
                };
            }
        }
        out
    };
    css = rewrite(&css, false);
    let mut chapters: Vec<ChapterPart> = Vec::new();
    let mut title: Option<String> = None;
    for part in &parts {
        crate::cancel::check()?;
        if part.content_type != "text/html" && part.content_type != "application/xhtml+xml" {
            continue;
        }
        if chapters.len() >= MAX_CHAPTERS {
            warnings.push(
                BookWarningKind::LimitReached(crate::Limit::Chapters),
                part.location.as_deref(),
            );
            break;
        }
        let html = decode_charset(&part.body, part.charset.as_deref());
        let rooted = matches!(
            Base::of_document("index.html", &html),
            Some(Base::Inside(_))
        );
        let html = rewrite(&html, rooted);
        let parsed = parse_html_book(&html, title_hint)?;
        if title.is_none() {
            title = Some(parsed.title.clone());
        }
        if css.is_empty() && !parsed.css.is_empty() {
            css = parsed.css.clone();
        }
        for mut chapter in parsed.chapters {
            chapter.href = format!("page{}.html", chapters.len() + 1);
            chapter.spine_index = chapters.len();
            chapters.push(chapter);
        }
    }
    if chapters.is_empty() {
        return Err(Error::missing("html part"));
    }
    let title = title.unwrap_or_else(|| title_hint.to_string());
    let mut book = BookParts {
        warnings: warnings.0,
        title: title.clone(),
        chapters,
        images: crate::book::shared_images(images),
        css,
        metadata: Metadata {
            titles: vec![title],
            ..Metadata::default()
        },
        ..BookParts::default()
    };
    book.toc = heading_toc(&book.chapters, "page1.html");
    crate::html::warn_pictures_not_in_book(&mut book);
    Ok(book)
}

/// Open an MHTML web archive (`.mhtml`/`.mht`): MIME
/// multipart/related with HTML, image and CSS parts.
pub(crate) fn open_mhtml(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_mhtml_unguarded(path))
}

pub(crate) fn open_mhtml_unguarded(path: &Path) -> Result<BookParts> {
    mhtml_from_bytes(&read_archive_capped(path)?, path)
}

/// The book of an MHTML archive held in memory. `path` only names the book.
pub(crate) fn mhtml_from_bytes(bytes: &[u8], path: &Path) -> Result<BookParts> {
    let (headers, body_start) = parse_headers(bytes);
    let content_type = header_value(&headers, "content-type")
        .unwrap_or("")
        .to_ascii_lowercase();
    if !content_type.starts_with("multipart/") {
        // A bare HTML file renamed .mhtml still opens as HTML.
        let text = decode_text_bytes(bytes);
        if text.to_ascii_lowercase().contains("<html") {
            return parse_html_book(&text, &title_hint(path));
        }
        return Err(Error::unsupported("mhtml without multipart body"));
    }
    let boundary = header_param(
        header_value(&headers, "content-type").unwrap_or(""),
        "boundary",
    )
    .ok_or(Error::missing("multipart boundary"))?;
    let delimiter = format!("--{boundary}").into_bytes();
    let body = &bytes[body_start..];
    let mut parts: Vec<WebPart> = Vec::new();
    let mut total = 0usize;
    let mut pos = 0usize;
    while pos < body.len() && parts.len() <= MAX_ARCHIVE_PARTS {
        if crate::cancel::is_cancelled() {
            break;
        }
        let Some(rel) = find_subslice(&body[pos..], &delimiter) else {
            break;
        };
        let part_start = pos + rel + delimiter.len();
        // Closing delimiter `--boundary--`.
        if body[part_start..].starts_with(b"--") {
            break;
        }
        let part_start = skip_line_break(body, part_start);
        let next = find_subslice(&body[part_start..], &delimiter)
            .map(|rel| part_start + rel)
            .unwrap_or(body.len());
        let raw = trim_trailing_line_break(&body[part_start..next]);
        pos = next;
        let (part_headers, part_body_start) = parse_headers(raw);
        let part_type_full = header_value(&part_headers, "content-type")
            .unwrap_or("text/plain")
            .to_string();
        let part_type = part_type_full
            .split(';')
            .next()
            .unwrap_or("text/plain")
            .trim()
            .to_ascii_lowercase();
        let decoded = decode_transfer(
            &raw[part_body_start..],
            header_value(&part_headers, "content-transfer-encoding"),
        );
        total = total.saturating_add(decoded.len());
        if total > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(Error::limit_exceeded("archive total size"));
        }
        parts.push(WebPart {
            content_type: part_type,
            location: header_value(&part_headers, "content-location").map(|v| v.to_string()),
            content_id: header_value(&part_headers, "content-id")
                .map(|v| v.trim().trim_matches('<').trim_matches('>').to_string()),
            charset: header_param(&part_type_full, "charset"),
            body: decoded,
        });
    }
    if parts.is_empty() {
        return Err(Error::missing("multipart parts"));
    }
    book_from_web_parts(parts, &title_hint(path))
}

pub(crate) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub(crate) fn skip_line_break(bytes: &[u8], mut pos: usize) -> usize {
    if bytes[pos..].starts_with(b"\r\n") {
        pos += 2;
    } else if bytes.get(pos) == Some(&b'\n') {
        pos += 1;
    }
    pos
}

pub(crate) fn trim_trailing_line_break(bytes: &[u8]) -> &[u8] {
    if bytes.ends_with(b"\r\n") {
        &bytes[..bytes.len() - 2]
    } else if bytes.ends_with(b"\n") {
        &bytes[..bytes.len() - 1]
    } else {
        bytes
    }
}

pub(crate) fn decode_chunked(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel) = bytes[pos..].iter().position(|b| *b == b'\n') else {
            break;
        };
        let line = String::from_utf8_lossy(&bytes[pos..pos + rel]);
        let size =
            usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16).unwrap_or(0);
        pos += rel + 1;
        if size == 0 {
            break;
        }
        let end = (pos + size).min(bytes.len());
        out.extend_from_slice(&bytes[pos..end]);
        pos = skip_line_break(bytes, end);
        if out.len() > MAX_ARCHIVE_TOTAL_BYTES {
            break;
        }
    }
    out
}

pub(crate) fn gunzip_capped(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut decoder = crate::cancel::Stoppable(flate2::read::GzDecoder::new(bytes));
    let mut out = Vec::new();
    decoder
        .by_ref()
        .take((MAX_ARCHIVE_TOTAL_BYTES + 1) as u64)
        .read_to_end(&mut out)
        .ok()?;
    if out.len() > MAX_ARCHIVE_TOTAL_BYTES {
        return None;
    }
    Some(out)
}

/// Open a WARC web archive (`.warc`, optionally gzip-compressed
/// as `.warc.gz`): response/resource records carrying HTTP
/// responses become chapters and images. Nothing is fetched.
pub(crate) fn open_warc(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_warc_unguarded(path))
}

pub(crate) fn open_warc_unguarded(path: &Path) -> Result<BookParts> {
    warc_from_bytes(read_archive_capped(path)?, path)
}

/// The book of a WARC archive (plain or gzipped) held in memory. `path` only
/// names the book.
pub(crate) fn warc_from_bytes(raw: Vec<u8>, path: &Path) -> Result<BookParts> {
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        gunzip_capped(&raw).ok_or(Error::limit_exceeded("warc gzip size"))?
    } else {
        raw
    };
    let mut parts: Vec<WebPart> = Vec::new();
    let mut total = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() && parts.len() <= MAX_ARCHIVE_PARTS {
        if crate::cancel::is_cancelled() {
            break;
        }
        // Skip blank lines between records.
        while pos < bytes.len() && matches!(bytes[pos], b'\r' | b'\n') {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let (headers, body_start) = parse_headers(&bytes[pos..]);
        let Some(length) =
            header_value(&headers, "content-length").and_then(|v| v.trim().parse::<usize>().ok())
        else {
            break;
        };
        let payload_start = pos + body_start;
        let payload_end = (payload_start + length).min(bytes.len());
        let payload = &bytes[payload_start..payload_end];
        pos = payload_end;
        let record_type = header_value(&headers, "warc-type")
            .unwrap_or("")
            .to_ascii_lowercase();
        if record_type != "response" && record_type != "resource" {
            continue;
        }
        let target = header_value(&headers, "warc-target-uri").map(|v| v.to_string());
        let warc_type = header_value(&headers, "content-type")
            .unwrap_or("")
            .to_ascii_lowercase();
        let (http_type, charset, body) = if warc_type.starts_with("application/http") {
            let (http_headers, http_body_start) = parse_headers(payload);
            // First line is the status line, not a header; the
            // header parser keeps it only if it contains ':'.
            let mut body = payload[http_body_start..].to_vec();
            if header_value(&http_headers, "transfer-encoding")
                .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
            {
                body = decode_chunked(&body);
            }
            if header_value(&http_headers, "content-encoding")
                .is_some_and(|v| v.to_ascii_lowercase().contains("gzip"))
            {
                if let Some(decoded) = gunzip_capped(&body) {
                    body = decoded;
                }
            }
            let full = header_value(&http_headers, "content-type")
                .unwrap_or("text/html")
                .to_string();
            let kind = full
                .split(';')
                .next()
                .unwrap_or("text/html")
                .trim()
                .to_ascii_lowercase();
            (kind, header_param(&full, "charset"), body)
        } else {
            let kind = warc_type.split(';').next().unwrap_or("").trim().to_string();
            (kind, None, payload.to_vec())
        };
        total = total.saturating_add(body.len());
        if total > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(Error::limit_exceeded("archive total size"));
        }
        parts.push(WebPart {
            content_type: http_type,
            location: target,
            content_id: None,
            charset,
            body,
        });
    }
    if parts.is_empty() {
        return Err(Error::missing("warc records"));
    }
    book_from_web_parts(parts, &title_hint(path))
}
