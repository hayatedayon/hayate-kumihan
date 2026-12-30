//! 長い属性の値を、普通の本に出る長さでは切らない。

use crate::book::{BookParts, ChapterPart};
use crate::{Engine, Item, LayoutSettings, LayoutWarningKind};

/// `tEXt` の区画で大きくした、1×1 の PNG。
fn large_png() -> Vec<u8> {
    png_with_text(20_000)
}

/// `tEXt` の区画に 2 バイトの組を `pairs` 個入れた、1×1 の PNG。
fn png_with_text(pairs: usize) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]);
    chunk(&mut out, b"tEXt", &[b'k', 0].repeat(pairs));
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut enc, &[0, 0]).unwrap();
    chunk(&mut out, b"IDAT", &enc.finish().unwrap());
    chunk(&mut out, b"IEND", &[]);
    out
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    data.chunks(3)
        .flat_map(|chunk| {
            let n =
                chunk.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - chunk.len()));
            (0..4).map(move |i| {
                if i <= chunk.len() {
                    TABLE[(n >> (18 - 6 * i) & 63) as usize] as char
                } else {
                    '='
                }
            })
        })
        .collect()
}

#[test]
fn a_long_data_picture_in_a_chapter_is_read_whole() {
    let png = large_png();
    let url = format!("data:image/png;base64,{}", base64(&png));
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body><p><img src=\"{url}\"/></p></body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let mut session = Engine::new().session(book).unwrap();
    let layout = session.layout(&LayoutSettings::default()).unwrap();
    assert!(!layout
        .warnings
        .iter()
        .any(|w| w.kind == LayoutWarningKind::ImageUnreadable));
    let name = crate::data_url::name_of(&url);
    assert_eq!(session.book().image(&name).as_deref(), Some(&png[..]));
}

/// 章の本文だけの本を組んで、絵の項目の数と、読めない物の知らせを返す。
fn pictures(body: &str) -> (usize, Vec<LayoutWarningKind>) {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let mut session = Engine::new().session(book).unwrap();
    let layout = session.layout(&LayoutSettings::default()).unwrap();
    let found = layout
        .pages
        .iter()
        .flat_map(|page| page.items())
        .filter(|item| matches!(item, Item::Image(_)))
        .count();
    let warnings = layout.warnings.iter().map(|w| w.kind).collect();
    (found, warnings)
}

#[test]
fn a_long_data_url_is_read_whole_where_a_picture_can_be_named() {
    let url = format!("data:image/png;base64,{}", base64(&large_png()));
    let cases = [
        (
            "style",
            format!("<div style=\"width:50px;height:50px;background-image:url({url})\">a</div>"),
        ),
        (
            "srcset of source",
            format!("<picture><source srcset=\"{url} 1x\"/><img src=\"no.png\"/></picture>"),
        ),
        (
            "srcset of img",
            format!("<img srcset=\"{url} 1x, {url} 2x\"/>"),
        ),
        #[cfg(feature = "svg")]
        (
            "svg image",
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"50\" height=\"50\">\
                 <image href=\"{url}\" width=\"50\" height=\"50\"/></svg>"
            ),
        ),
        ("image", format!("<image href=\"{url}\"/>")),
        ("src", format!("<img src=\"{url}\"/>")),
        ("data-src", format!("<img data-src=\"{url}\"/>")),
        ("xlink:href", format!("<image xlink:href=\"{url}\"/>")),
        ("poster", format!("<video poster=\"{url}\"></video>")),
        (
            "later candidate of srcset",
            format!("<img srcset=\"no.png 1x, {url} 2x\"/>"),
        ),
    ];
    for (what, body) in cases {
        let (found, warnings) = pictures(&body);
        assert!(found > 0, "{what}: no picture, {warnings:?}");
        assert!(warnings.is_empty(), "{what}: {warnings:?}");
    }
}

#[test]
fn a_picture_past_the_destination_limit_is_read_from_a_style() {
    // base64 で 4 MiB を超える絵。`style` に書いたままでは、上限で切れる。
    let png = png_with_text(2_000_000);
    let url = format!("data:image/png;base64,{}", base64(&png));
    assert!(url.len() > 4 * 1024 * 1024);
    let style = "width:50px;height:50px;background-image:url";
    for (what, body) in [
        ("quoted", format!("<div style=\"{style}('{url}')\">a</div>")),
        (
            "bare",
            format!("<div style=\"{style}({url});color:red\">a</div>"),
        ),
        (
            "with a base",
            format!("<base href=\"x/\"/><div style=\"{style}({url})\">a</div>"),
        ),
        ("root", format!("</body><body style=\"{style}({url})\">a")),
    ] {
        let (found, warnings) = pictures(&body);
        assert!(found > 0, "{what}: no picture, {warnings:?}");
        assert!(warnings.is_empty(), "{what}: {warnings:?}");
    }
}

/// [`read_len`] の、絵と媒体の行き先として読む形。
fn media_len(name: &str, head: &str, len: usize) -> usize {
    let value = format!("{head}{}", "a".repeat(len - head.len()));
    let tag = format!("p {name}=\"{value}\"");
    crate::html::media_attr(&tag, name).map_or(0, |v| v.len())
}

/// `name` の値を `len` バイトにしたときに、読んだ値の長さ。
fn read_len(name: &str, head: &str, len: usize) -> usize {
    let value = format!("{head}{}", "a".repeat(len - head.len()));
    let tag = format!("p {name}=\"{value}\"");
    crate::html::tag_attr(&tag, name).map_or(0, |v| v.len())
}

#[test]
fn only_a_destination_is_read_past_the_common_length() {
    // 切れる長さの前後。
    for name in ["class", "id", "title", "alt", "data-x", "aria-label"] {
        for head in ["x", "data:"] {
            assert_eq!(read_len(name, head, 8_192), 8_192, "{name} {head}");
            assert_eq!(read_len(name, head, 8_193), 8_192, "{name} {head}");
            assert_eq!(read_len(name, head, 100_000), 8_192, "{name} {head}");
        }
    }
    for name in ["src", "href", "xlink:href", "poster", "data-src", "srcset"] {
        // 絵と媒体でない行き先は、`data:` でも長くしない。
        for head in ["a", "data:"] {
            assert_eq!(read_len(name, head, 65_536), 65_536, "{name} {head}");
            assert_eq!(read_len(name, head, 200_000), 65_536, "{name} {head}");
        }
        assert_eq!(media_len(name, "data:", 200_000), 200_000, "{name}");
        assert_eq!(media_len(name, " DATA:", 200_000), 200_000, "{name}");
    }
    for name in ["src", "href", "xlink:href", "poster", "data-src"] {
        assert_eq!(media_len(name, "a", 65_537), 65_536, "{name}");
    }
    assert_eq!(media_len("srcset", "a.png 1x, data:", 200_000), 200_000);
    let longest = 96 * 1024 * 1024;
    assert_eq!(media_len("src", "data:", longest), longest);
    assert_eq!(media_len("src", "data:", longest + 1), longest);
}

#[test]
fn the_element_table_does_not_keep_a_long_value() {
    let long = format!("data:{}", "a".repeat(200_000));
    let xhtml = format!(
        "<html><body><p class=\"{long}\" id=\"{long}\" title=\"{long}\">a</p>\
         <a href=\"{long}\">b</a><video src=\"{long}\"></video></body></html>"
    );
    let relations = crate::css::SelectorRelations {
        next_siblings: true,
        has_tree: true,
        ..Default::default()
    };
    let (_, elems, _) =
        crate::html::parse_blocks_for_screen(&xhtml, "c.xhtml", relations, None, false);
    let mut longest = 0;
    for row in elems.rows_in_order() {
        let elem = elems.get(row);
        let own = [elem.class.as_deref(), elem.id.as_deref()];
        for value in own.into_iter().flatten() {
            longest = longest.max(value.len());
        }
        longest = longest.max(elem.href().map_or(0, str::len));
        for (_, value) in elem.attrs() {
            longest = longest.max(value.len());
        }
    }
    assert!((8_192..=65_536).contains(&longest), "{longest}");
}

#[test]
fn a_long_style_and_a_long_link_are_read_whole() {
    let style = format!("{}color: red", "x: 0; ".repeat(3_000));
    let link = format!("#{}", "a".repeat(30_000));
    let xhtml = format!("<html><body><a style=\"{style}\" href=\"{link}\">a</a></body></html>");
    let (_, elems, _) =
        crate::html::parse_blocks_for_screen(&xhtml, "c.xhtml", Default::default(), None, false);
    let a = elems
        .rows_in_order()
        .map(|row| elems.get(row))
        .find(|elem| elem.tag == "a")
        .unwrap();
    assert_eq!(a.style(), Some(&*style));
    assert_eq!(a.href(), Some(&*link));
}

#[test]
fn a_long_data_url_of_audio_and_video_is_read_whole() {
    let audio = format!("data:audio/mpeg;base64,{}", "A".repeat(200_000));
    let video = format!("data:video/mp4;base64,{}", "B".repeat(200_000));
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!(
                "<html><body><audio src=\"{audio}\"><p>a</p></audio>\
                 <video><source src=\"{video}\"/><p>v</p></video></body></html>"
            )
            .into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let tree = crate::assist::accessibility_tree(&book, 0).unwrap();
    let named: Vec<&str> = tree.nodes().filter_map(|n| n.media_source()).collect();
    assert_eq!(named, [audio.as_str(), video.as_str()]);
    let sources: Vec<&str> = tree
        .nodes()
        .flat_map(|n| n.media_sources())
        .map(|source| source.src())
        .collect();
    assert_eq!(sources, [video.as_str()]);
}

#[test]
fn a_data_picture_of_img_is_held_by_a_short_name() {
    let url = format!("data:image/png;base64,{}", base64(&large_png()));
    let xhtml = format!("<html><body><p><img src=\"{url}\"/></p></body></html>");
    let parsed = crate::html::parse_chapter(&xhtml, "c.xhtml");
    let src = parsed
        .blocks
        .iter()
        .flat_map(|block| &block.inlines)
        .find_map(|inline| match inline {
            crate::html::Inline::Image { src, .. } => Some(src.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(src, crate::data_url::name_of(&url));
    // 一覧から取り出す絵も、名前の指す中身。
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: xhtml.into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_book();
    let images = book.chapter_images().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(
        images[0].bytes(&book).unwrap().as_deref(),
        Some(&large_png()[..])
    );
}
