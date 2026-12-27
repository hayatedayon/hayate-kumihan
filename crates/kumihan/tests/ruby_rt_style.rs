//! 読み（`rt`）とその中の要素の指定が、読みの字に効くこと。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::GlyphRole, formats::Format, Color, DisplayItem, Engine, GlyphPlacement,
    LayoutSettings, OpenOptions, Page,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn lay_scaled(css: &str, body: &str, vertical: bool, ruby_scale: f32) -> Page {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}} p{{text-indent:0}} {css}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
    );
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 500.0;
    settings.page_height = 500.0;
    settings.margin = Some(40.0);
    settings.ruby_scale = ruby_scale;
    let mut pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages.remove(0)
}

fn lay(css: &str, body: &str, vertical: bool) -> Page {
    lay_scaled(css, body, vertical, 0.5)
}

const BODY: &str = "<p>前<ruby>漢字<rt>かんじ</rt></ruby>後</p>";

fn glyphs(page: &Page) -> impl Iterator<Item = &GlyphPlacement> {
    page.items().iter().filter_map(|item| match item {
        DisplayItem::Glyph(glyph) => Some(glyph),
        _ => None,
    })
}

fn reading(page: &Page) -> Vec<&GlyphPlacement> {
    glyphs(page)
        .filter(|g| g.role() == GlyphRole::Annotation)
        .collect()
}

fn base(page: &Page) -> f32 {
    glyphs(page)
        .find(|g| g.source_char() == '漢')
        .unwrap()
        .font_size()
}

#[test]
fn the_size_of_the_reading_follows_rt_and_the_setting_of_the_reader() {
    for vertical in [false, true] {
        let plain = lay("", BODY, vertical);
        assert_eq!(reading(&plain)[0].font_size(), base(&plain) * 0.5);
        for (css, ratio) in [
            ("rt{font-size:1em}", 1.0),
            ("rt{font-size:60%}", 0.6),
            ("rt{font-size:50%}", 0.5),
        ] {
            let page = lay(css, BODY, vertical);
            let size = reading(&page)[0].font_size();
            assert!((size - base(&page) * ratio).abs() < 0.01, "{css}: {size}");
        }
        // 読み手の読みの大きさは、本の指定にも同じ比で掛かる。
        let page = lay_scaled("rt{font-size:60%}", BODY, vertical, 0.6);
        let size = reading(&page)[0].font_size();
        assert!((size - base(&page) * 0.72).abs() < 0.01, "{size}");
    }
}

#[test]
fn rt_and_the_elements_inside_it_give_their_look_to_the_reading() {
    let red = Color::from([255, 0, 0, 255]);
    for vertical in [false, true] {
        let page = lay("rt{color:#f00}", BODY, vertical);
        assert!(reading(&page).iter().all(|g| g.color() == red));
        assert!(glyphs(&page)
            .filter(|g| g.role() == GlyphRole::Base)
            .all(|g| g.color() != red));

        let page = lay(
            "",
            "<p><ruby>漢字<rt>か<span style=\"color:#f00;font-size:2em\">ん</span>じ</rt></ruby></p>",
            vertical,
        );
        let rt = reading(&page);
        assert_eq!(rt[1].color(), red);
        assert_ne!(rt[0].color(), red);
        assert_eq!(rt[1].font_size(), rt[0].font_size() * 2.0);

        for css in ["rt{display:none}", "rt span{display:none}"] {
            let body = "<p><ruby>漢字<rt><span>かんじ</span></rt></ruby></p>";
            let page = lay(css, body, vertical);
            assert!(reading(&page).is_empty(), "{css}");
            assert_eq!(glyphs(&page).count(), 2);
        }
        let page = lay("rt{visibility:hidden}", BODY, vertical);
        assert!(reading(&page).iter().all(|g| g.color().a == 0));
        let page = lay("rt{opacity:0.5}", BODY, vertical);
        assert!(reading(&page).iter().all(|g| g.color().a < 200));
        let page = lay("ruby{opacity:0.5}", BODY, vertical);
        assert!(reading(&page).iter().all(|g| g.color().a < 200));

        // 字間は読みの字の置き方を変える。
        let places = |page: &Page| -> Vec<_> {
            reading(page)
                .iter()
                .map(|g| (g.cell().x, g.cell().y))
                .collect()
        };
        assert_ne!(
            places(&lay("rt{letter-spacing:5px}", BODY, vertical)),
            places(&lay("", BODY, vertical)),
        );
    }
}
