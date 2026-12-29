//! 配色の設定（`LayoutSettings::color_scheme`）。`@media (prefers-color-scheme)` の評価に使う。

use crate::book::Inner;
use crate::book::{Book, ChapterPart};
use crate::display::{DisplayItem, Page};
use crate::{cache, ColorScheme, Engine, LayoutSettings};

const BOOK_CSS: &str = "body { background-color: #fff } p { color: #111111 } \
    @media (prefers-color-scheme: dark) { body { background-color: #000 } p { color: #eeeeee } } \
    @media (prefers-color-scheme: light) { p.l { color: #0000ff } }";

fn first_page(body: &str, settings: impl FnOnce(&mut LayoutSettings)) -> Page {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: BOOK_CSS.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let mut s = LayoutSettings {
        font_family: family,
        ..LayoutSettings::default()
    };
    settings(&mut s);
    let mut session = engine.session(book).unwrap();
    session.layout_chapter(0, &s).unwrap().pages.remove(0)
}

fn colors(page: &Page) -> Vec<[u8; 4]> {
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.color.to_array()),
            _ => None,
        })
        .collect()
}

fn background(page: &Page) -> Option<[u8; 4]> {
    page.background.map(|c| c.to_array())
}

#[test]
fn light_is_the_default_and_reads_the_light_rules() {
    let page = first_page("<p>あ</p><p class=\"l\">い</p>", |_| {});
    assert_eq!(colors(&page), [[17, 17, 17, 255], [0, 0, 255, 255]]);
    assert_eq!(background(&page), Some([255, 255, 255, 255]));
}

#[test]
fn dark_reads_the_dark_rules_of_the_book() {
    let page = first_page("<p>あ</p><p class=\"l\">い</p>", |s| {
        s.color_scheme = ColorScheme::Dark;
    });
    assert_eq!(colors(&page), [[238, 238, 238, 255]; 2]);
    assert_eq!(background(&page), Some([0, 0, 0, 255]));
}

#[test]
fn dark_reads_the_dark_rules_of_the_reader_sheet() {
    let page = first_page("<p>あ</p>", |s| {
        s.color_scheme = ColorScheme::Dark;
        s.user_css =
            Some("@media (prefers-color-scheme: dark) { p { color: #00ff00 !important } }".into());
    });
    assert_eq!(colors(&page), [[0, 255, 0, 255]]);
}

#[test]
fn the_colours_of_the_settings_win_over_the_dark_rules() {
    let page = first_page("<p>あ</p>", |s| {
        s.color_scheme = ColorScheme::Dark;
        s.text_color = Some(crate::Color::rgb(1, 2, 3));
        s.override_css_color = true;
        s.background_color = Some(crate::Color::rgb(4, 5, 6));
    });
    assert_eq!(colors(&page), [[1, 2, 3, 255]]);
    assert_eq!(background(&page), Some([4, 5, 6, 255]));
}

#[test]
fn the_cache_key_separates_the_schemes_and_keeps_the_key_of_light() {
    let light = LayoutSettings::default();
    let dark = LayoutSettings {
        color_scheme: ColorScheme::Dark,
        ..LayoutSettings::default()
    };
    assert_ne!(
        cache::settings_cache_key(&light),
        cache::settings_cache_key(&dark)
    );
}

#[test]
fn light_dark_takes_the_colour_of_the_scheme() {
    let body = "<p style=\"color: light-dark(#111111, #eeeeee)\">あ</p>\
        <p style=\"--c: light-dark(red, rgb(0, 0, 255)); color: var(--c)\">い</p>\
        <p style=\"color: #010203; color: light-dark(red)\">う</p>";
    let light = first_page(body, |_| {});
    assert_eq!(
        colors(&light),
        [[17, 17, 17, 255], [255, 0, 0, 255], [1, 2, 3, 255]]
    );
    let dark = first_page(body, |s| s.color_scheme = ColorScheme::Dark);
    assert_eq!(
        colors(&dark),
        [[238, 238, 238, 255], [0, 0, 255, 255], [1, 2, 3, 255]]
    );
}

/// `picture` の `source` で選んだ絵の幅（表示の単位）。
fn picture_width(sources: &str, scheme: ColorScheme) -> f32 {
    picture_width_in(
        &format!("<picture>{sources}<img src=\"a.png\" alt=\"\"/></picture>"),
        scheme,
    )
}

/// 本文の中の最初の絵の幅。
fn picture_width_in(body: &str, scheme: ColorScheme) -> f32 {
    let png = |side: u32| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(side, side)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    };
    let mut book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book();
    for (name, side) in [("a.png", 10), ("b.png", 20), ("c.png", 30)] {
        book.insert_image(name, png(side));
    }
    let engine = Engine::builder().system_fonts(false).build();
    let settings = LayoutSettings {
        color_scheme: scheme,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    let page = session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0);
    page.items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(image) => Some(image.rect.width),
            _ => None,
        })
        .expect("絵が置かれる")
}

#[test]
fn a_picture_source_with_media_is_chosen_by_the_scheme_and_the_page_size() {
    let dark = "<source srcset=\"b.png\" media=\"(prefers-color-scheme: dark)\"/>";
    assert_eq!(picture_width(dark, ColorScheme::Light), 10.0);
    assert_eq!(picture_width(dark, ColorScheme::Dark), 20.0);
    // 書いた順に、最初に当たる source を使う。
    let sized = "<source srcset=\"b.png\" media=\"(min-width: 10000px)\"/>\
        <source srcset=\"c.png\" media=\"(min-width: 100px)\"/>\
        <source srcset=\"b.png\"/>";
    assert_eq!(picture_width(sized, ColorScheme::Light), 30.0);
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn dark(s: &mut LayoutSettings) {
    s.color_scheme = ColorScheme::Dark;
}

#[test]
fn light_dark_is_read_wherever_a_colour_is_written() {
    for style in [
        "color: LIGHT-DARK(red, blue)",
        "color: light-dark(light-dark(red, lime), light-dark(lime, blue))",
        "color: light-dark( red , blue )",
        "--a: light-dark(red, blue); --b: var(--a); color: var(--b)",
    ] {
        let body = format!("<p style=\"{style}\">あ</p>");
        assert_eq!(colors(&first_page(&body, |_| {})), [RED], "{style}");
        assert_eq!(colors(&first_page(&body, dark)), [BLUE], "{style}");
    }
    // 親で決めたカスタムプロパティは、使う要素の側で選ぶ。
    let body = "<div style=\"--c: light-dark(red, blue)\">\
        <p style=\"color-scheme: dark; color: var(--c)\">あ</p></div>";
    assert_eq!(colors(&first_page(body, |_| {})), [BLUE]);
}

#[test]
fn light_dark_is_read_in_backgrounds_and_shorthands() {
    for style in [
        "background-color: light-dark(red, blue)",
        "background: none light-dark(red, blue)",
    ] {
        let page = first_page(&format!("<div style=\"{style}\"><p>あ</p></div>"), dark);
        assert!(
            page.items.iter().any(|item| matches!(
                item,
                DisplayItem::Rect(r) if r.color.to_array() == BLUE
            )),
            "{style}"
        );
    }
    let page = first_page(
        "<p style=\"border: 2px solid light-dark(red, blue)\">あ</p>",
        dark,
    );
    assert!(format!("{:?}", page.items).contains("r: 0, g: 0, b: 255"));
}

#[test]
fn quoted_text_and_the_reader_sheet_and_pseudo_elements() {
    let quoted =
        crate::css::resolve_light_dark("\"light-dark(a, b)\" light-dark(c, d)", ColorScheme::Dark);
    assert_eq!(quoted.as_deref(), Some("\"light-dark(a, b)\" d"));
    let page = first_page("<p>あ</p>", |s| {
        s.color_scheme = ColorScheme::Dark;
        s.user_css = Some("p::before { content: 'い'; color: light-dark(red, blue) }".into());
    });
    assert_eq!(colors(&page)[0], BLUE);
}

#[test]
fn the_color_scheme_of_the_book_chooses_the_side_of_light_dark() {
    let colour = "color: light-dark(red, blue)";
    for (scheme, under_light, under_dark) in [
        ("light", RED, RED),
        ("only light", RED, RED),
        ("dark", BLUE, BLUE),
        ("only dark", BLUE, BLUE),
        ("light dark", RED, BLUE),
        ("normal", RED, BLUE),
    ] {
        // 子へ継ぐ。
        let body =
            format!("<div style=\"color-scheme: {scheme}\"><p style=\"{colour}\">あ</p></div>");
        assert_eq!(
            colors(&first_page(&body, |_| {})),
            [under_light],
            "{scheme}"
        );
        assert_eq!(colors(&first_page(&body, dark)), [under_dark], "{scheme}");
    }
    // `prefers-color-scheme` は設定のまま。
    let body = "<p style=\"color-scheme: light\">あ</p>";
    assert_eq!(colors(&first_page(body, dark)), [[238, 238, 238, 255]]);
}

#[test]
fn the_scheme_of_the_document_is_always_that_of_the_settings() {
    // 紙の地はアプリが塗るので、`html` 要素と `meta` の `color-scheme` は `light-dark()` の側を変えない。
    let colour = "color: light-dark(red, blue)";
    for pinned in ["light", "dark", "only dark"] {
        for (head, root_style, css) in [
            (
                String::new(),
                "",
                format!(":root {{ color-scheme: {pinned} }}"),
            ),
            (
                String::new(),
                "",
                format!("html {{ color-scheme: {pinned} }}"),
            ),
            (String::new(), pinned, String::new()),
            (
                format!("<meta name=\"color-scheme\" content=\"{pinned}\"/>"),
                "",
                String::new(),
            ),
        ] {
            let style = if root_style.is_empty() {
                String::new()
            } else {
                format!(" style=\"color-scheme: {root_style}\"")
            };
            let xhtml = format!(
                "<html{style}><head>{head}</head><body><p style=\"{colour}\">あ</p></body></html>"
            );
            for (scheme, expected) in [(ColorScheme::Light, RED), (ColorScheme::Dark, BLUE)] {
                let book = Inner {
                    chapters: vec![ChapterPart {
                        href: "c.xhtml".into(),
                        xhtml: xhtml.clone().into(),
                        linear: true,
                        ..Default::default()
                    }],
                    css: css.clone(),
                    ..Default::default()
                }
                .into_test_book();
                let mut engine = Engine::builder().system_fonts(false).build();
                let family = engine
                    .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
                    .unwrap()
                    .families[0]
                    .clone();
                let settings = LayoutSettings {
                    font_family: family,
                    color_scheme: scheme,
                    ..LayoutSettings::default()
                };
                let mut session = engine.session(book).unwrap();
                let page = session
                    .layout_chapter(0, &settings)
                    .unwrap()
                    .pages
                    .remove(0);
                assert_eq!(colors(&page), [expected], "{xhtml} {css} {scheme:?}");
            }
        }
    }
}

#[test]
fn an_inner_normal_returns_to_the_settings() {
    let body = "<div style=\"color-scheme: dark\">\
        <p style=\"color-scheme: normal; color: light-dark(red, blue)\">あ</p></div>";
    assert_eq!(colors(&first_page(body, |_| {})), [RED]);
    assert_eq!(colors(&first_page(body, dark)), [BLUE]);
}

#[test]
fn light_dark_outside_a_colour_drops_the_declaration() {
    let size = |style: &str| {
        let page = first_page(&format!("<p style=\"{style}\">あ</p>"), dark);
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.font_size),
                _ => None,
            })
            .unwrap()
    };
    let written = size("font-size: 30px");
    for style in [
        "font-size: 30px; font-size: light-dark(10px, 40px)",
        "--s: light-dark(10px, 40px); font-size: 30px; font-size: var(--s)",
    ] {
        assert_eq!(size(style), written, "{style}");
    }
}

#[test]
fn a_source_of_an_unclosed_picture_does_not_reach_an_img_outside_it() {
    let body = "<div><picture><source srcset=\"b.png\"/></div><img src=\"a.png\" alt=\"\"/>";
    assert_eq!(picture_width_in(body, ColorScheme::Light), 10.0);
    let body = "<div><picture><source srcset=\"b.png\" media=\"screen\"/></div>\
        <img src=\"a.png\" alt=\"\"/>";
    assert_eq!(picture_width_in(body, ColorScheme::Light), 10.0);
}

#[test]
fn light_dark_takes_linear_time() {
    let resolve = |n: usize| {
        // 解ける入れ子の中に長い値を置く。上限を超える数の入れ子は、そのまま返す。
        let value = "light-dark(a,".repeat(64) + &"(x)".repeat(n) + &")".repeat(64);
        let too_many = "light-dark(".repeat(n);
        let started = crate::test_scaling::Stopwatch::start();
        std::hint::black_box(crate::css::resolve_light_dark(&value, ColorScheme::Dark));
        assert!(crate::css::resolve_light_dark(&too_many, ColorScheme::Dark).is_none());
        started.elapsed()
    };
    crate::test_scaling::assert_not_quadratic("light-dark の置き換え", 20_000, resolve);
}

#[test]
fn a_style_element_for_a_dark_screen_is_read_only_in_dark() {
    let html =
        "<html><head><style media=\"(prefers-color-scheme: dark)\">p { color: blue }</style>\
        </head><body><p style=\"color-scheme: dark\">あ</p></body></html>";
    let colour = |scheme| {
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
            .unwrap()
            .families[0]
            .clone();
        let settings = LayoutSettings {
            font_family: family,
            color_scheme: scheme,
            ..LayoutSettings::default()
        };
        let mut session = engine.session(Book::from_html(html, "t").unwrap()).unwrap();
        colors(&session.layout_chapter(0, &settings).unwrap().pages[0])
    };
    assert_ne!(colour(ColorScheme::Light), [BLUE]);
    assert_eq!(colour(ColorScheme::Dark), [BLUE]);
}

#[test]
fn the_image_list_takes_the_img_of_a_picture_with_media() {
    let mut book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: "<html><body><picture><source srcset=\"b.svg\" media=\"screen\"/>\
                <img src=\"a.svg\" alt=\"\"/></picture></body></html>"
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book();
    book.insert_image("a.svg", Vec::new());
    let images = crate::contents::book_images(&book).unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(
        images[0].source,
        crate::contents::ImageSource::Book("a.svg".into())
    );
}

#[test]
fn a_custom_property_from_a_style_attribute_is_read_without_a_sheet_that_names_it() {
    // 本のシートに配色の語が無くても、`style` 属性から継いだ値は解く。
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: "<html><body><div style=\"--c: light-dark(red, blue)\"><p>あ</p></div></body></html>"
                .to_string().into(),
            linear: true,
            ..Default::default()
        }],
        css: "p { color: var(--c) }".into(),
        ..Default::default()
    }.into_test_book();
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let settings = LayoutSettings {
        font_family: family,
        color_scheme: ColorScheme::Dark,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    assert_eq!(
        colors(&session.layout_chapter(0, &settings).unwrap().pages[0]),
        [BLUE]
    );
}
