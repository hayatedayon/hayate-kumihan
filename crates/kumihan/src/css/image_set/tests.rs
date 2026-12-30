use super::*;
use crate::css::{map_urls, StyleSheet};

#[test]
fn the_sharpest_candidate_up_to_twice_is_picked() {
    let picked = |value: &str| image_url(value);
    assert_eq!(
        picked("image-set(url(a.png) 1x, url(b.png) 2x)").as_deref(),
        Some("b.png")
    );
    // 2 倍を超える分は 2 倍と同じで、先の候補。文字列でも書ける。
    assert_eq!(
        picked("-webkit-image-set(\"a.png\" 2x, \"b.png\" 4x)").as_deref(),
        Some("a.png")
    );
    assert_eq!(
        picked("IMAGE-SET('a.png', 'b.png' 144dpi)").as_deref(),
        Some("b.png")
    );
    assert_eq!(
        picked("image-set('a.png' 1dppx, 'b.png' 76dpcm)").as_deref(),
        Some("b.png")
    );
    // 読めない種類と、描けない画像の候補は飛ばす。
    assert_eq!(
        picked("image-set('a.jxl' type('image/jxl') 2x, 'b.png' type('image/png'))").as_deref(),
        Some("b.png")
    );
    assert_eq!(
        picked("image-set(linear-gradient(red, blue) 2x, 'b,(.png' 1x)").as_deref(),
        Some("b,(.png")
    );
    assert_eq!(picked("image-set()"), None);
    assert_eq!(picked("image-set('a.png'"), None);
    assert_eq!(picked("my-image-set('a.png')"), None);
    // `url()` が先にあれば、今までどおりそれ。
    assert_eq!(
        picked("url(a.png), image-set('b.png' 2x)").as_deref(),
        Some("a.png")
    );
}

#[test]
fn strings_in_an_image_set_are_references() {
    let map = |css: &str| map_urls(css, true, |url| Some(format!("d/{url}"))).into_owned();
    assert_eq!(
        map(
            "p { a: image-set(\"a.png\" type(\"image/png\") 1x, url(b.png) 2x); content: \"c\" }"
        ),
        "p { a: image-set(\"d/a.png\" type(\"image/png\") 1x, url(\"d/b.png\") 2x); content: \"c\" }"
    );
    assert_eq!(
        map("p { a: -webkit-image-set('a.png' 1x) } q { b: f(\"x\") }"),
        "p { a: -webkit-image-set('d/a.png' 1x) } q { b: f(\"x\") }"
    );
}

#[test]
fn a_data_string_in_an_image_set_is_named_like_a_url() {
    let data = "data:image/png,0123456789012345678901234567890123456789";
    let css = StyleSheet::parse(&format!(
        "p {{ background-image: image-set(\"{data}\" 1x) }}"
    ));
    assert_eq!(css.data_urls.len(), 1);
    assert!(css.data_urls.values().all(|url| &**url == data));
}

#[test]
fn a_resolution_and_a_type_may_follow_the_image_without_a_space() {
    assert_eq!(
        image_url("image-set(url(a.png)1x, url(b.png)2x)").as_deref(),
        Some("b.png")
    );
    assert_eq!(
        image_url("image-set(\"a.png\"1x, \"b.png\"type(\"image/png\")2x)").as_deref(),
        Some("b.png")
    );
}

#[test]
fn a_misspelled_image_set_is_invalid_as_a_whole() {
    for options in [
        "'a.png' 0x, 'b.png' 1x",
        "'a.png' -1x",
        "'a.png' big",
        "'a.png', none",
        "'a.png', image-set('b.png')",
        "'a.png',",
        "",
    ] {
        let value = format!("image-set({options})");
        assert_eq!(image_url(&value), None, "{value}");
        assert!(has_invalid_image_set(&value), "{value}");
    }
    for value in [
        "image-set('a.png' 1x, 'b.png' calc(2x), linear-gradient(red, blue) 2x)",
        "\"image-set('a.png' 0x)\"",
        "url(a.png) image-set('b.png' 2x)",
        "image-set(src('a.png') 1x, 'b.png' 2x)",
        "image-set(-webkit-cross-fade(url(a.png), url(b.png), 50%) 1x, -moz-element(#e) 2x)",
        "image-set('a.png' min(1x, 2x), 'b.png' max(1x, 2x), 'c.png' clamp(1x, 2x, 3x))",
    ] {
        assert!(!has_invalid_image_set(value), "{value}");
    }
}

#[test]
fn candidates_after_the_thirty_second_are_not_read() {
    let mut options = "'a.png' 1x, ".repeat(32);
    options.push_str("'b.png' 2x");
    assert_eq!(
        image_url(&format!("image-set({options})")).as_deref(),
        Some("a.png")
    );
    let mut options = "'a.png' 1x, ".repeat(31);
    options.push_str("'b.png' 2x");
    assert_eq!(
        image_url(&format!("image-set({options})")).as_deref(),
        Some("b.png")
    );
}

/// CSS が下の階層にある本を開いて組み、描いた画像の元の幅（重なりを除く）と、勾配の有無を返す。
/// `images/a.png` は幅 8、`images/b.png` は幅 16。
#[cfg(feature = "epub")]
fn drawn(body: &str, css: &str) -> (Vec<u32>, bool) {
    use std::io::Write;

    let container = "<container><rootfiles><rootfile full-path=\"o/p.opf\" \
        media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let opf = "<package version=\"3.0\"><metadata/><manifest>\
        <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/>\
        <item id=\"s\" href=\"styles/s.css\" media-type=\"text/css\"/>\
        <item id=\"a\" href=\"images/a.png\" media-type=\"image/png\"/>\
        <item id=\"b\" href=\"images/b.png\" media-type=\"image/png\"/></manifest>\
        <spine><itemref idref=\"c\"/></spine></package>";
    let chapter = format!(
        "<html><head><link rel=\"stylesheet\" href=\"styles/s.css\"/></head>\
         <body>{body}</body></html>"
    );
    let png = |width| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, 8, image::Rgba([0, 0, 0, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    };
    let (narrow, wide) = (png(8), png(16));
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("META-INF/container.xml", container.as_bytes()),
        ("o/p.opf", opf.as_bytes()),
        ("o/c.xhtml", chapter.as_bytes()),
        ("o/styles/s.css", css.as_bytes()),
        ("o/images/a.png", &narrow),
        ("o/images/b.png", &wide),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let book = crate::open_bytes(&bytes, crate::formats::Format::Epub).unwrap();
    let layout = crate::Engine::new()
        .session(book)
        .unwrap()
        .layout_chapter(
            0,
            &crate::LayoutSettings {
                page_width: 600.0,
                page_height: 800.0,
                margin: Some(50.0),
                ..crate::LayoutSettings::default()
            },
        )
        .unwrap();
    let mut images = Vec::new();
    let mut gradient = false;
    for item in layout.pages.iter().flat_map(|page| page.items()) {
        // マスクの画像は項目の効果の中にあるので、書き出した字から画像の大きさを拾う。
        let written = format!("{item:?}");
        for width in [8, 16] {
            if written.contains(&format!("width: {width}, height: 8, .. }}")) {
                images.push(width);
            }
        }
        gradient |= written.contains("Gradient {");
    }
    images.sort_unstable();
    images.dedup();
    (images, gradient)
}

#[cfg(feature = "epub")]
#[test]
fn an_image_set_in_a_style_sheet_below_the_chapter_reaches_every_property() {
    let set = "image-set(\"../images/a.png\" 1x, \"../images/b.png\" 2x)";
    let box_ = "width: 120px; height: 60px";
    for (body, css) in [
        (
            "<div class=\"b\">背景</div>",
            format!(".b {{ {box_}; background-image: {set} }}"),
        ),
        (
            "<ul class=\"b\"><li>項目</li></ul>",
            format!(".b li {{ list-style-image: {set} }}"),
        ),
        (
            "<ul class=\"b\"><li>項目</li></ul>",
            format!(".b li {{ list-style: square {set} }}"),
        ),
        (
            "<div class=\"b\">線</div>",
            format!(".b {{ border: 8px solid; border-image: {set} 2 }}"),
        ),
        (
            "<div class=\"b\">覆い</div>",
            format!(".b {{ {box_}; background: red; mask-image: {set} }}"),
        ),
    ] {
        let (images, _) = drawn(body, &css);
        assert_eq!(images, [16], "{css}");
    }
}

#[cfg(feature = "epub")]
#[test]
fn a_gradient_in_an_image_set_is_not_drawn() {
    let body = "<div class=\"b\">背景</div>";
    let box_ = "width: 120px; height: 60px";
    let set = "image-set(linear-gradient(red, blue) 1x, url(../images/a.png) 2x)";
    for property in ["background-image", "background"] {
        let (images, gradient) = drawn(body, &format!(".b {{ {box_}; {property}: {set} }}"));
        assert_eq!(images, [8], "{property}");
        assert!(!gradient, "{property}");
    }
    // 一括指定で、層の頭でない所に書いても同じ。
    let (images, gradient) = drawn(
        body,
        &format!(".b {{ {box_}; background: no-repeat {set} }}"),
    );
    assert_eq!(images, [8]);
    assert!(!gradient);
    let (_, gradient) = drawn(
        body,
        &format!(".b {{ {box_}; background: {set}, linear-gradient(red, blue) }}"),
    );
    assert!(gradient, "別の層の勾配は描く");
}

#[cfg(feature = "epub")]
#[test]
fn a_misspelled_image_set_leaves_the_declaration_before_it() {
    let box_ = "width: 120px; height: 60px";
    let (images, _) = drawn(
        "<div class=\"b\">背景</div>",
        &format!(
            ".b {{ {box_}; background-image: url(../images/a.png); \
             background-image: image-set(\"../images/b.png\" 0x) }}"
        ),
    );
    assert_eq!(images, [8]);
}

#[test]
fn a_declaration_with_a_variable_is_left_for_where_it_is_applied() {
    for value in ["image-set(var(--a) 1x)", "image-set(VAR(--a) 1x)"] {
        let decls = crate::css::parse_decls(&format!("background-image: {value}"));
        assert_eq!(decls.len(), 1, "{value}");
    }
}
