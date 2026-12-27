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
const ITALIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerifItalic.ttf"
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
    engine.load_user_font_file(ITALIC).unwrap();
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

/// 読みを置く側は、読みの指定で決まる。`ruby` に書いた指定は継承して同じになる。
#[test]
fn the_side_of_the_reading_comes_from_the_style_of_the_reading() {
    for vertical in [false, true] {
        // 読みが、親の字の下（縦組みは左）にあるか。
        let under = |css: &str| {
            let page = lay(css, BODY, vertical);
            let base = glyphs(&page)
                .find(|g| g.source_char() == '漢')
                .unwrap()
                .cell();
            let rt = reading(&page)[0].cell();
            if vertical {
                rt.x < base.x
            } else {
                rt.y > base.y
            }
        };
        assert!(!under(""), "{vertical}");
        for css in [
            "rt { ruby-position: under }",
            "ruby { ruby-position: under }",
            "rt { -webkit-ruby-position: after }",
            "ruby { -epub-ruby-position: under }",
        ] {
            assert!(under(css), "{css} {vertical}");
        }
        assert!(
            !under("ruby { ruby-position: under } rt { -webkit-ruby-position: before }"),
            "{vertical}"
        );
    }
}

/// 読みが全部 `display: none` なら、読みの無いルビと同じ置き方になる。
#[test]
fn hidden_readings_leave_no_room() {
    for vertical in [false, true] {
        let css = "ruby { text-emphasis: filled dot } rt { display: none }";
        let cells = |body: &str| -> Vec<(char, i32, i32)> {
            glyphs(&lay(css, body, vertical))
                .map(|g| (g.source_char(), g.cell().x as i32, g.cell().y as i32))
                .collect()
        };
        assert_eq!(
            cells(BODY),
            cells("<p>前<ruby>漢字</ruby>後</p>"),
            "{vertical}"
        );
    }
}

/// `ruby`・`rt` をブロックにする指定があっても、読みは読みのまま親の字に付く。
#[test]
fn block_display_on_ruby_keeps_the_reading_attached() {
    for vertical in [false, true] {
        for css in ["ruby { display: block }", "rt { display: block }"] {
            let text: String = reading(&lay(css, BODY, vertical))
                .iter()
                .map(|g| g.source_char())
                .collect();
            assert_eq!(text, "かんじ", "{css} {vertical}");
        }
    }
}

/// 読みだけに字体の指定があれば、親の字と同じ字でも、読みは指定の字体で組む。
#[test]
fn a_face_asked_for_the_reading_only_is_used_for_the_reading_only() {
    for vertical in [false, true] {
        // 斜体の字体は `x` だけを持つ。
        let body = "<p><ruby>x<rt>x</rt></ruby><ruby>x<rt class=\"i\">x</rt></ruby></p>";
        let page = lay("rt.i { font-style: italic }", body, vertical);
        let fonts: Vec<_> = glyphs(&page).map(|g| (g.role(), g.font())).collect();
        let of = |role| -> Vec<_> { fonts.iter().filter(|g| g.0 == role).map(|g| g.1).collect() };
        let (base, rt) = (of(GlyphRole::Base), of(GlyphRole::Annotation));
        assert_eq!(base[0], base[1], "{vertical}");
        assert_eq!(rt[0], base[0], "{vertical}");
        assert_ne!(rt[1], base[0], "{vertical}");
    }
}
