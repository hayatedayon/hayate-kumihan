//! `position: absolute` の箱が、流れから外れて置いた所にだけ描かれること。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, DisplayItem, Engine, LayoutSettings, OpenOptions, Page, Rect,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
const PAGE_W: f32 = 400.0;
const PAGE_H: f32 = 600.0;
const MARGIN: f32 = 30.0;
const AT: &str = "position:absolute;top:100px;left:60px";

fn lay(body: &str, vertical: bool) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[
            item("c", "c.xhtml", "application/xhtml+xml"),
            item("p", "p.png", "image/png"),
        ],
        &["c"],
        &[
            ("c.xhtml", xhtml(&head, body).into_bytes()),
            ("p.png", png_gray1(40, 40)),
        ],
    );
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = PAGE_W;
    settings.page_height = PAGE_H;
    settings.margin = Some(MARGIN);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

/// 全ページの字形を、(字, 欄) で、置いた順に返す。
fn glyphs(pages: &[Page]) -> Vec<(char, Rect)> {
    pages
        .iter()
        .flat_map(|p| p.items())
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some((g.source_char(), g.cell())),
            _ => None,
        })
        .collect()
}

fn cell(glyphs: &[(char, Rect)], c: char) -> Rect {
    let found: Vec<Rect> = glyphs.iter().filter(|g| g.0 == c).map(|g| g.1).collect();
    assert_eq!(found.len(), 1, "{c:?} is drawn once: {glyphs:?}");
    found[0]
}

/// （名前, 絶対位置の箱を含む本文, 箱の中の字）
fn boxes(at: &str) -> Vec<(&'static str, String, &'static str)> {
    vec![
        ("paragraph", format!("<p style=\"{at}\">あい</p>"), "あい"),
        (
            "two paragraphs",
            format!("<div style=\"{at}\"><p>あい</p><p>うえ</p></div>"),
            "あいうえ",
        ),
        (
            "background",
            format!("<div style=\"{at};background:#eee\"><p>あい</p><p>うえ</p></div>"),
            "あいうえ",
        ),
        (
            "box inside",
            format!("<div style=\"{at}\"><p style=\"background:#eee;padding:4px\">あい</p></div>"),
            "あい",
        ),
        (
            "nested absolute",
            format!("<div style=\"{at}\"><div style=\"position:absolute;top:5px\"><p>あい</p></div></div>"),
            "あい",
        ),
        (
            "list",
            format!("<ul style=\"{at}\"><li>あい</li><li>うえ</li></ul>"),
            "あいうえ",
        ),
    ]
}

#[test]
fn an_absolute_box_is_drawn_once_where_it_is_placed() {
    for vertical in [false, true] {
        let plain = glyphs(&lay("<p>かき</p>", vertical));
        for (name, body, chars) in boxes(AT) {
            let label = format!("{name} (vertical={vertical})");
            let pages = lay(&format!("{body}<p>かき</p>"), vertical);
            let drawn = glyphs(&pages);
            for c in chars.chars() {
                let r = cell(&drawn, c);
                assert!(
                    r.x >= MARGIN + 60.0 - 1.0 && r.y >= MARGIN + 100.0 - 1.0,
                    "{label}: {c:?} is inside the box: {r:?}"
                );
            }
            // 段落は重ならずに積む。
            for (i, a) in chars.chars().enumerate() {
                for b in chars.chars().skip(i + 1) {
                    let (a, b) = (cell(&drawn, a), cell(&drawn, b));
                    assert!(
                        a.x + a.width <= b.x + 0.5
                            || b.x + b.width <= a.x + 0.5
                            || a.y + a.height <= b.y + 0.5
                            || b.y + b.height <= a.y + 0.5,
                        "{label}: overlapping {a:?} {b:?}"
                    );
                }
            }
            // 後ろの流れは、箱が無いときと同じ所にある。
            for c in ['か', 'き'] {
                assert_eq!(cell(&drawn, c), cell(&plain, c), "{label}");
            }
            assert_eq!(pages.len(), 1, "{label}");
        }
    }
}

#[test]
fn an_image_in_an_absolute_box_is_placed_with_it() {
    for vertical in [false, true] {
        for body in [
            format!("<img style=\"{AT}\" src=\"p.png\"/>"),
            format!("<div style=\"{AT}\"><p>あい</p><img src=\"p.png\"/></div>"),
        ] {
            let pages = lay(&format!("{body}<p>かき</p>"), vertical);
            let images: Vec<Rect> = pages
                .iter()
                .flat_map(|p| p.images())
                .map(|i| i.rect())
                .collect();
            assert_eq!(images.len(), 1, "{body}");
            assert!(
                images[0].x >= MARGIN + 60.0 - 1.0 && images[0].y >= MARGIN + 100.0 - 1.0,
                "{body} (vertical={vertical}): {:?}",
                images[0]
            );
        }
    }
}

/// ページに収まらない箱は、字を失わないように流れの中に 1 回だけ置く。
#[test]
fn an_absolute_box_that_does_not_fit_the_page_stays_in_the_flow() {
    for vertical in [false, true] {
        let body = format!(
            "<div style=\"{AT}\">{}</div>",
            "<p>あいうえおかきくけこさしすせそたちつてと</p>".repeat(40)
        );
        let pages = lay(&body, vertical);
        assert!(pages.len() > 1);
        assert_eq!(glyphs(&pages).len(), 800, "vertical={vertical}");
        assert!(glyphs(&pages)
            .iter()
            .all(|g| g.1.x >= 0.0 && g.1.x < PAGE_W && g.1.y >= 0.0 && g.1.y < PAGE_H));
    }
}

/// 文字の位置は、箱を流れに置いたときと変わらない。
#[test]
fn an_absolute_box_keeps_the_text_positions() {
    for vertical in [false, true] {
        let with = lay(
            &format!("<div style=\"{AT}\"><p>あい</p></div><p>かき</p>"),
            vertical,
        );
        let without = lay("<div><p>あい</p></div><p>かき</p>", vertical);
        assert_eq!(with[0].range(), without[0].range(), "vertical={vertical}");
        let offsets = |pages: &[Page]| {
            let mut v: Vec<(char, usize)> = pages[0]
                .items()
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) => Some((g.source_char(), g.text_range().start().get())),
                    _ => None,
                })
                .collect();
            v.sort();
            v
        };
        assert_eq!(offsets(&with), offsets(&without), "vertical={vertical}");
    }
}

/// 画像だけの箱は画像の大きさに縮むので、`right` と `bottom` で端に寄る。
#[test]
fn an_absolute_image_is_placed_from_the_right_and_bottom() {
    let at = "position:absolute;right:0;bottom:0";
    for vertical in [false, true] {
        for body in [
            format!("<img style=\"{at}\" src=\"p.png\"/>"),
            format!("<div style=\"{at}\"><img src=\"p.png\"/></div>"),
        ] {
            let pages = lay(&format!("{body}<p>かき</p>"), vertical);
            let images: Vec<Rect> = pages
                .iter()
                .flat_map(|p| p.images())
                .map(|i| i.rect())
                .collect();
            assert_eq!(
                images,
                [Rect::new(
                    PAGE_W - MARGIN - 40.0,
                    PAGE_H - MARGIN - 40.0,
                    40.0,
                    40.0
                )],
                "{body} (vertical={vertical})"
            );
        }
    }
}

#[test]
fn a_linked_image_in_an_absolute_box_is_linked_where_it_is_drawn() {
    for vertical in [false, true] {
        let pages = lay(
            &format!(
                "<div style=\"{AT}\"><a href=\"#x\"><img src=\"p.png\"/></a></div><p>かき</p>"
            ),
            vertical,
        );
        let image = pages[0].images().next().unwrap().rect();
        assert_eq!(pages[0].images().count(), 1);
        assert_eq!(pages[0].links().len(), 1, "vertical={vertical}");
        assert_eq!(pages[0].links()[0].rect(), image, "vertical={vertical}");
    }
}
