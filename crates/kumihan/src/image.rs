//! Image header probes: the media type of an image and its pixel size,
//! read from the first bytes without decoding the image. Every format
//! that holds images uses them, so they are always built.

use image::metadata::Orientation;

/// The media type of an image, from its name, or from its first bytes when
/// the name does not say.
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
    } else if root_is_svg(bytes)
        || String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).contains("<svg")
    {
        "image/svg+xml".to_string()
    } else {
        "application/octet-stream".to_string()
    }
}

/// XML の最初の要素が `svg`（接頭辞つきも）か。
pub(crate) fn root_is_svg(bytes: &[u8]) -> bool {
    root_tag(bytes).is_some_and(|tag| tag_name(tag).rsplit(|&b| b == b':').next() == Some(b"svg"))
}

/// XML の最初の要素の名前が、終わりまで `bytes` に入っているか。
#[cfg_attr(not(feature = "epub"), allow(dead_code))]
pub(crate) fn has_root_name(bytes: &[u8]) -> bool {
    root_tag(bytes).is_some_and(|tag| tag_name(tag).len() < tag.len())
}

fn tag_name(tag: &[u8]) -> &[u8] {
    tag.split(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
        .next()
        .unwrap_or_default()
}

/// XML の最初の要素の `<` より後ろ。宣言・処理命令・注釈・DOCTYPE は、どれだけ長くても
/// 飛ばす。手間は入力の長さに比例する。
fn root_tag(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    loop {
        rest = rest.trim_ascii_start();
        let skipped = if rest.starts_with(b"<?") {
            after(rest, b"?>")
        } else if rest.starts_with(b"<!--") {
            after(&rest[4..], b"-->")
        } else if rest.starts_with(b"<!") {
            after_declaration(&rest[2..])
        } else {
            break;
        };
        rest = skipped?;
    }
    rest.strip_prefix(b"<")
}

/// `end` の後ろ。
fn after<'a>(text: &'a [u8], end: &[u8]) -> Option<&'a [u8]> {
    let at = text.windows(end.len()).position(|window| window == end)?;
    Some(&text[at + end.len()..])
}

/// DOCTYPE の後ろ。内部サブセットの `>` と、引用符や注釈の中の字は終わりにしない。
fn after_declaration(mut rest: &[u8]) -> Option<&[u8]> {
    let mut depth = 0u32;
    loop {
        match *rest.first()? {
            quote @ (b'"' | b'\'') => rest = after(&rest[1..], &[quote])?,
            b'<' if rest.starts_with(b"<!--") => rest = after(&rest[4..], b"-->")?,
            b'<' if rest.starts_with(b"<?") => rest = after(&rest[2..], b"?>")?,
            byte => {
                rest = &rest[1..];
                match byte {
                    b'[' => depth = depth.saturating_add(1),
                    b']' => depth = depth.saturating_sub(1),
                    b'>' if depth == 0 => return Some(rest),
                    _ => {}
                }
            }
        }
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

/// 幅と高さが入れ替わる向きか。
pub(crate) fn swaps_axes(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

/// Pixel dimensions from an image header (PNG/JPEG/GIF/WebP/BMP), without
/// decoding the image, as the image shows: turned as its EXIF orientation says.
/// `None` when unrecognised or implausible.
pub(crate) fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = stored_dimensions(bytes)?;
    Some(if swaps_axes(crate::layout::exif_orientation(bytes)) {
        (height, width)
    } else {
        (width, height)
    })
}

/// ファイルに持っている向きのままの幅と高さ。
fn stored_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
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

#[cfg(test)]
mod tests {
    use super::root_is_svg;

    #[test]
    fn the_root_element_is_found_after_a_long_prolog() {
        let long = format!(
            "\u{feff}<?xml version='1.0'?><!--{}--><!DOCTYPE svg [<!ENTITY a \">]\"><!-- ] > -->]>\n<svg:svg/>",
            "x".repeat(4096)
        );
        assert!(root_is_svg(long.as_bytes()));
        assert!(root_is_svg(b"<svg>"));
        for other in [
            "<html><svg/></html>",
            "<!--<svg>",
            "<!DOCTYPE svg [",
            "svg",
            "<svgz>",
        ] {
            assert!(!root_is_svg(other.as_bytes()), "{other}");
        }
    }
}
