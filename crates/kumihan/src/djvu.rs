//! DjVu reading via djvu-rs (MIT, pure Rust).
//!
//! Pages render to PNG fixed-layout page images and the text
//! layer (TXTz/TXTa), when present, becomes per-page chapter
//! text so search and read-aloud work. NAVM bookmarks become
//! the table of contents. Indirect DJVM documents (component
//! files beside the index) are assembled into a bundled
//! document in memory by `open_djvu`; component ids must be
//! plain file names in the index's own directory. The
//! bytes-only `parse_djvu_book` has no siblings to read and
//! stays bundled/single-page only.

use crate::epub::{Book, Error, Result};
#[cfg(feature = "djvu")]
use crate::epub::{
    Chapter, Cover, FixedLayoutImage, FixedLayoutPage, Metadata, PublicationRendition, Rendition,
    TocEntry,
};
#[cfg(feature = "djvu")]
use crate::formats::escape_html;
#[cfg(feature = "djvu")]
use std::collections::HashMap;
use std::path::Path;

const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(feature = "djvu")]
const MAX_PAGES: usize = 5_000;
#[cfg(feature = "djvu")]
const MAX_PAGE_SIDE: u32 = 8192;
#[cfg(feature = "djvu")]
const MAX_PAGE_PIXELS: u64 = 8192 * 8192;
#[cfg(feature = "djvu")]
const MAX_TOTAL_PIXELS: u64 = 1024 * 1024 * 1024;
#[cfg(feature = "djvu")]
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
#[cfg(feature = "djvu")]
const MAX_TOTAL_TEXT_CHARS: usize = 64 * 1024 * 1024;

pub fn open_djvu(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_djvu_unguarded(path))
}

fn open_djvu_unguarded(path: &Path) -> Result<Book> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(Error::LimitExceeded("djvu file size"));
    }
    let bytes = std::fs::read(path)?;
    let title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "DjVu".to_string());
    #[cfg(feature = "djvu")]
    if let Some(assembled) = assemble_indirect_djvm(path, &bytes) {
        return parse_djvu_book(&assembled?, &title);
    }
    parse_djvu_book(&bytes, &title)
}

#[cfg(not(feature = "djvu"))]
pub fn parse_djvu_book(_bytes: &[u8], _title_hint: &str) -> Result<Book> {
    crate::epub::guard(|| parse_djvu_book_unguarded(_bytes, _title_hint))
}

#[cfg(not(feature = "djvu"))]
fn parse_djvu_book_unguarded(_bytes: &[u8], _title_hint: &str) -> Result<Book> {
    Err(Error::Unsupported(
        "djvu support disabled (cargo feature djvu)",
    ))
}

#[cfg(feature = "djvu")]
pub fn parse_djvu_book(bytes: &[u8], title_hint: &str) -> Result<Book> {
    crate::epub::guard(|| parse_djvu_book_unguarded(bytes, title_hint))
}

#[cfg(feature = "djvu")]
fn parse_djvu_book_unguarded(bytes: &[u8], title_hint: &str) -> Result<Book> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::LimitExceeded("djvu file size"));
    }
    let limits = djvu_rs::ResourceLimits::default()
        .with_max_file_bytes(Some(MAX_FILE_BYTES))
        .with_max_pages(Some(MAX_PAGES as u64))
        .with_max_components(Some(100_000))
        .with_max_page_pixels(Some(MAX_PAGE_PIXELS))
        .with_max_total_pixels(Some(MAX_TOTAL_PIXELS))
        .with_max_decoded_bytes(Some(512 * 1024 * 1024))
        .with_max_render_pixels(Some(MAX_PAGE_PIXELS));
    let options = djvu_rs::ParseOptions::default().with_limits(Some(limits));
    let doc = djvu_rs::Document::from_bytes_with_options(bytes.to_vec(), &options)
        .map_err(|_| Error::Unsupported("djvu document"))?;
    let page_count = doc.page_count();
    if page_count == 0 {
        return Err(Error::Missing("djvu pages"));
    }
    if page_count > MAX_PAGES {
        return Err(Error::LimitExceeded("djvu page count"));
    }

    let title = if title_hint.trim().is_empty() {
        "DjVu".to_string()
    } else {
        title_hint.to_string()
    };
    let mut chapters = Vec::with_capacity(page_count);
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut fixed_pages = Vec::with_capacity(page_count);
    let mut total_image_bytes = 0usize;
    let mut total_text_chars = 0usize;

    for index in 0..page_count {
        let page = doc
            .page(index)
            .map_err(|_| Error::Unsupported("djvu page"))?;
        let width = page.display_width();
        let height = page.display_height();
        if width == 0 || height == 0 || width > MAX_PAGE_SIDE || height > MAX_PAGE_SIDE {
            return Err(Error::LimitExceeded("djvu page size"));
        }
        if (width as u64) * (height as u64) > MAX_PAGE_PIXELS {
            return Err(Error::LimitExceeded("djvu page pixels"));
        }
        let pixmap = page
            .render()
            .map_err(|_| Error::Unsupported("djvu page render"))?;
        if pixmap.width != width || pixmap.height != height {
            return Err(Error::Unsupported("djvu page render size"));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(Error::LimitExceeded("djvu page pixels"))?;
        if pixmap.data.len() < expected {
            return Err(Error::Unsupported("djvu page render data"));
        }
        let img = image::RgbaImage::from_raw(width, height, pixmap.data[..expected].to_vec())
            .ok_or(Error::Unsupported("djvu page render data"))?;
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|_| Error::Unsupported("djvu page png"))?;
        total_image_bytes = total_image_bytes.saturating_add(png.len());
        if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
            return Err(Error::LimitExceeded("total image bytes"));
        }
        let href = format!("images/page{:04}.png", index + 1);
        images.insert(href.clone(), png);
        fixed_pages.push(FixedLayoutPage {
            spine_index: index,
            chapter_index: Some(index),
            href: href.clone(),
            idref: None,
            linear: true,
            width: Some(width),
            height: Some(height),
            image: Some(FixedLayoutImage {
                href: href.clone(),
                media_type: "image/png".to_string(),
                width: Some(width),
                height: Some(height),
            }),
            page_spread: None,
        });

        let text = page.text().ok().flatten().unwrap_or_default();
        total_text_chars = total_text_chars.saturating_add(text.chars().count());
        if total_text_chars > MAX_TOTAL_TEXT_CHARS {
            return Err(Error::LimitExceeded("djvu text chars"));
        }
        let mut body = String::new();
        for para in text.split("\n\n") {
            let para = para.trim();
            if !para.is_empty() {
                body.push_str(&format!("<p>{}</p>", escape_html(para)));
            }
        }
        if body.is_empty() {
            body.push_str(&format!("<p><img src=\"{href}\" alt=\"\"/></p>"));
        }
        chapters.push(Chapter {
            href: format!("page{:04}.xhtml", index + 1),
            xhtml: format!(
                "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{} {}</title></head><body>{body}</body></html>",
                escape_html(&title),
                index + 1
            ),
            linear: true,
            spine_index: index,
            idref: None,
            semantic_types: Vec::new(),
        });
    }

    let mut toc = Vec::new();
    if let Ok(bookmarks) = doc.bookmarks() {
        fn walk(
            bookmarks: &[djvu_rs::Bookmark],
            level: usize,
            page_count: usize,
            toc: &mut Vec<TocEntry>,
        ) {
            for bookmark in bookmarks {
                if toc.len() >= 10_000 || level > 32 {
                    return;
                }
                // NAVM URLs are "#<1-based page>" for internal
                // targets; anything else is not a page jump.
                let page_index = bookmark
                    .url
                    .trim()
                    .strip_prefix('#')
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| n.checked_sub(1))
                    .filter(|n| *n < page_count);
                if let Some(page_index) = page_index {
                    if !bookmark.title.trim().is_empty() {
                        toc.push(TocEntry {
                            label: bookmark.title.trim().to_string(),
                            href: format!("page{:04}.xhtml", page_index + 1),
                            fragment: None,
                            level,
                            chapter_index: Some(page_index),
                            char_offset: Some(0),
                            epub_type: None,
                        });
                    }
                }
                walk(&bookmark.children, level + 1, page_count, toc);
            }
        }
        walk(&bookmarks, 0, page_count, &mut toc);
    }

    let cover = fixed_pages.first().and_then(|page| {
        page.image.as_ref().map(|image| Cover {
            href: image.href.clone(),
            media_type: image.media_type.clone(),
        })
    });
    Ok(Book {
        title: title.clone(),
        chapters,
        metadata: Metadata {
            titles: vec![title],
            ..Metadata::default()
        },
        images,
        cover,
        toc,
        fixed_layout: true,
        rendition: Rendition {
            layout: Some("pre-paginated".to_string()),
            spread: Some("auto".to_string()),
            ..Rendition::default()
        },
        fixed_layout_pages: fixed_pages,
        renditions: vec![PublicationRendition {
            index: 0,
            media_type: "image/vnd.djvu".to_string(),
            layout: Some("pre-paginated".to_string()),
            selected: true,
            ..PublicationRendition::default()
        }],
        ..Book::default()
    })
}

#[cfg(feature = "djvu")]
/// 索引と同じフォルダーの中の、ふつうのファイル名か。区切り（`/`・`\`）・`.`・`..`・NUL のほかに、
/// Windows でドライブ相対（`C:name`）や代替ストリーム（`name:stream`）になる `:` も断る。
fn is_plain_component_id(id: &str) -> bool {
    !(id.is_empty() || id.contains(['/', '\\', '\0', ':']) || id == ".." || id == ".")
}

/// Assemble an indirect DJVM document (index file plus one
/// file per component beside it) into bundled bytes in
/// memory. Component ids must be plain file names in the same
/// directory — path separators, `..` and absolute ids are
/// rejected, so an index cannot reach outside its folder.
/// Returns `None` when the input is not an indirect index.
#[cfg(feature = "djvu")]
fn assemble_indirect_djvm(path: &Path, bytes: &[u8]) -> Option<Result<Vec<u8>>> {
    const MAX_COMPONENTS: usize = 10_000;
    if bytes.len() < 16 || &bytes[0..4] != b"AT&T" || &bytes[4..8] != b"FORM" {
        return None;
    }
    if &bytes[12..16] != b"DJVM" {
        return None;
    }
    // Walk top-level chunks inside FORM:DJVM.
    let form_size = u32::from_be_bytes(bytes[8..12].try_into().ok()?) as usize;
    let form_end = (12 + form_size).min(bytes.len());
    let mut chunks: Vec<(&[u8], &[u8])> = Vec::new(); // (id, payload)
    let mut pos = 16usize;
    while pos + 8 <= form_end {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_be_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let start = pos + 8;
        let end = start.checked_add(size)?;
        if end > form_end {
            return Some(Err(Error::Unsupported("djvu chunk size")));
        }
        chunks.push((id, &bytes[start..end]));
        pos = end + (size % 2);
    }
    let dirm = chunks.iter().find(|(id, _)| *id == b"DIRM")?.1;
    if dirm.len() < 3 {
        return None;
    }
    let flags = dirm[0];
    if flags & 0x80 != 0 {
        return None; // bundled already
    }
    let version = flags & 0x7F;
    let nfiles = u16::from_be_bytes([dirm[1], dirm[2]]) as usize;
    if nfiles == 0 || nfiles > MAX_COMPONENTS {
        return Some(Err(Error::LimitExceeded("djvu component count")));
    }
    // BZZ tail: 3-byte sizes, flag bytes, NUL-terminated ids
    // (plus optional name/title strings).
    let tail =
        djvu_rs::bzz::bzz_decode(&dirm[3..]).map_err(|_| Error::Unsupported("djvu dirm directory"));
    let tail = match tail {
        Ok(tail) => tail,
        Err(e) => return Some(Err(e)),
    };
    if tail.len() < nfiles * 4 {
        return Some(Err(Error::Unsupported("djvu dirm directory")));
    }
    let mut ids: Vec<String> = Vec::with_capacity(nfiles);
    let mut component_flags: Vec<u8> = Vec::with_capacity(nfiles);
    let mut strings: Vec<Vec<String>> = Vec::with_capacity(nfiles);
    let mut at = nfiles * 3;
    for i in 0..nfiles {
        component_flags.push(tail[nfiles * 3 + i]);
    }
    at += nfiles;
    for flag in &component_flags {
        let mut fields = Vec::new();
        let field_count = 1 + usize::from(flag & 0x80 != 0) + usize::from(flag & 0x40 != 0);
        for _ in 0..field_count {
            let end = tail[at..].iter().position(|b| *b == 0)? + at;
            fields.push(String::from_utf8_lossy(&tail[at..end]).into_owned());
            at = end + 1;
        }
        ids.push(fields.first().cloned().unwrap_or_default());
        strings.push(fields);
    }
    // Read component files from the index's directory.
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut components: Vec<Vec<u8>> = Vec::with_capacity(nfiles);
    let mut total = bytes.len();
    for id in &ids {
        if !is_plain_component_id(id) {
            return Some(Err(Error::Unsupported("djvu component id")));
        }
        let component_path = dir.join(id);
        let meta = match std::fs::metadata(&component_path) {
            Ok(meta) => meta,
            Err(e) => return Some(Err(Error::from(e))),
        };
        total = total.saturating_add(meta.len() as usize);
        if meta.len() > MAX_FILE_BYTES || total as u64 > MAX_FILE_BYTES {
            return Some(Err(Error::LimitExceeded("djvu indirect total size")));
        }
        let data = match std::fs::read(&component_path) {
            Ok(data) => data,
            Err(e) => return Some(Err(Error::from(e))),
        };
        // Component files are AT&T + one FORM chunk.
        if data.len() < 16 || &data[0..4] != b"AT&T" || &data[4..8] != b"FORM" {
            return Some(Err(Error::Unsupported("djvu component file")));
        }
        let form_size = u32::from_be_bytes(data[8..12].try_into().unwrap()) as usize;
        let form_total = 8 + form_size;
        if 4 + form_total > data.len() {
            return Some(Err(Error::Unsupported("djvu component file")));
        }
        components.push(data[4..4 + form_total].to_vec());
    }
    // Other top-level chunks (NAVM etc.) ride along after DIRM.
    let mut extra = Vec::new();
    for (id, payload) in &chunks {
        if *id == b"DIRM" {
            continue;
        }
        extra.extend_from_slice(id);
        extra.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        extra.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            extra.push(0);
        }
    }
    // Build the bundled DIRM. Offsets depend on the encoded
    // DIRM length, which depends on the offsets only through
    // the (fixed-length) uncompressed tail, so iterate to a
    // fixed point.
    let mut offsets = vec![0u32; nfiles];
    let mut dirm_payload = Vec::new();
    for _ in 0..8 {
        let mut tail_plain = Vec::new();
        for component in &components {
            let size = (component.len() + 4) as u32; // incl. AT&T
            tail_plain.extend_from_slice(&size.to_be_bytes()[1..]);
        }
        tail_plain.extend_from_slice(&component_flags);
        for fields in &strings {
            for field in fields {
                tail_plain.extend_from_slice(field.as_bytes());
                tail_plain.push(0);
            }
        }
        let encoded_tail = djvu_rs::bzz_encode::bzz_encode(&tail_plain);
        dirm_payload = Vec::new();
        dirm_payload.push(0x80 | version);
        dirm_payload.extend_from_slice(&(nfiles as u16).to_be_bytes());
        for offset in &offsets {
            dirm_payload.extend_from_slice(&offset.to_be_bytes());
        }
        dirm_payload.extend_from_slice(&encoded_tail);
        // AT&T + FORM header + DJVM + DIRM chunk + extra.
        let mut at = 4 + 8 + 4 + 8 + dirm_payload.len() + (dirm_payload.len() % 2) + extra.len();
        let mut next_offsets = Vec::with_capacity(nfiles);
        for component in &components {
            next_offsets.push(at as u32);
            at += component.len() + (component.len() % 2);
        }
        if next_offsets == offsets {
            break;
        }
        offsets = next_offsets;
    }
    let mut body = Vec::new();
    body.extend_from_slice(b"DJVM");
    body.extend_from_slice(b"DIRM");
    body.extend_from_slice(&(dirm_payload.len() as u32).to_be_bytes());
    body.extend_from_slice(&dirm_payload);
    if dirm_payload.len() % 2 == 1 {
        body.push(0);
    }
    body.extend_from_slice(&extra);
    for component in &components {
        body.extend_from_slice(component);
        if component.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(b"AT&TFORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Some(Ok(out))
}

#[cfg(all(test, feature = "djvu"))]
mod tests {
    use super::*;

    #[test]
    fn indirect_djvm_opens_from_sibling_files() {
        // Self-generated pages, merged bundled, split indirect
        // by djvu-rs, then opened through the index path.
        let page = |shade: u8| {
            let data = [shade, shade, shade, 255].repeat(10 * 20);
            djvu_rs::djvu_encode::PageEncoder::from_pixmap(&djvu_rs::Pixmap {
                width: 10,
                height: 20,
                data,
            })
            .encode()
            .unwrap()
        };
        let bundled = djvu_rs::djvm::merge(&[&page(0), &page(255)]).unwrap();
        let indirect = djvu_rs::djvm::to_indirect(&bundled).unwrap();
        let dir = std::env::temp_dir().join(format!("hayate-djvm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in &indirect.components {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let index = dir.join("book.djvu");
        std::fs::write(&index, &indirect.index).unwrap();
        let book = open_djvu(&index).unwrap();
        assert_eq!(book.fixed_layout_pages.len(), 2);
        assert!(book.cover_bytes().is_some());
        // A missing sibling is an error, not a silent skip.
        let (name, _) = &indirect.components[0];
        std::fs::remove_file(dir.join(name)).unwrap();
        assert!(open_djvu(&index).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn component_ids_that_name_a_file_outside_the_folder_are_refused() {
        for id in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "a\0b",
            "C:name",
            "name:stream",
            ":",
        ] {
            assert!(!is_plain_component_id(id), "{id:?}");
        }
        for id in ["p0001.djvu", "page 1.djvu", "ページ.djvu"] {
            assert!(is_plain_component_id(id), "{id:?}");
        }
    }

    #[test]
    fn djvu_page_renders_fixed_layout() {
        // Self-generated single-page DjVu via djvu-rs encoder.
        let mut data = Vec::new();
        for y in 0..20u32 {
            for x in 0..10u32 {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                data.extend([v, v, v, 255]);
            }
        }
        let pixmap = djvu_rs::Pixmap {
            width: 10,
            height: 20,
            data,
        };
        let bytes = djvu_rs::djvu_encode::PageEncoder::from_pixmap(&pixmap)
            .encode()
            .unwrap();
        let book = parse_djvu_book(&bytes, "自前DjVu").unwrap();
        assert_eq!(book.title, "自前DjVu");
        assert!(book.fixed_layout);
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.fixed_layout_pages.len(), 1);
        assert_eq!(book.fixed_layout_pages[0].width, Some(10));
        assert_eq!(book.fixed_layout_pages[0].height, Some(20));
        assert!(book.cover_bytes().is_some());
        assert!(parse_djvu_book(b"not djvu", "x").is_err());
    }
}
