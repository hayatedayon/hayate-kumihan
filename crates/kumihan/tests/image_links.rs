//! リンクの中の画像に、画像を描く矩形の `LinkArea` ができること。
#![cfg(feature = "epub")]

mod common;

use common::scaling::{self, Stopwatch};
use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, notes::footnote_for_href, Engine, LayoutSettings, LayoutWarningKind, LinkArea,
    OpenOptions, Page, Rect,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
const TARGET: &str = "OEBPS/d.xhtml";

/// `p.png`（40x40）と、読めない `broken.png` を持つ本。
fn book(body: &str, vertical: bool) -> Vec<u8> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}} a{{color:#00c}}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    epub_bytes(
        "t",
        &[
            item("c", "c.xhtml", "application/xhtml+xml"),
            item("d", "d.xhtml", "application/xhtml+xml"),
            item("p", "p.png", "image/png"),
            item("b", "broken.png", "image/png"),
        ],
        &["c", "d"],
        &[
            ("c.xhtml", xhtml(&head, body).into_bytes()),
            (
                "d.xhtml",
                xhtml("", "<p id=\"n\">次の章の注</p>").into_bytes(),
            ),
            ("p.png", png_gray1(40, 40)),
            ("broken.png", b"not a png".to_vec()),
        ],
    )
}

fn lay(body: &str, vertical: bool) -> Vec<Page> {
    lay_with(body, vertical, 400.0, 600.0)
}

fn engine() -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.margin = Some(30.0);
    (engine, settings)
}

fn lay_with(body: &str, vertical: bool, width: f32, height: f32) -> Vec<Page> {
    let (engine, mut settings) = engine();
    settings.page_width = width;
    settings.page_height = height;
    let book = OpenOptions::default()
        .open_bytes(&book(body, vertical), Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let layout = session.layout(&settings).unwrap();
    // 読めない画像（broken.png）と本に無い画像（missing.png）を置いた本文だけ、知らせが付く。
    assert!(
        layout
            .warnings
            .iter()
            .all(|w| w.kind == LayoutWarningKind::ImageUnreadable
                && (w.message.contains("broken.png") || w.message.contains("missing.png"))),
        "{:?}",
        layout.warnings
    );
    layout.pages
}

fn same(a: Rect, b: Rect) -> bool {
    [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
        .iter()
        .all(|d| d.abs() < 0.01)
}

fn image_rects(pages: &[Page]) -> usize {
    pages.iter().map(|p| p.images().count()).sum()
}

/// どの画像にも、その矩形とぴったり同じ `LinkArea` があり、中心を押すと `d.xhtml` に行く。
fn assert_every_image_is_linked(label: &str, pages: &[Page], images: usize) {
    assert_eq!(image_rects(pages), images, "{label}: images");
    for page in pages {
        for image in page.images() {
            let r = image.rect();
            assert!(
                page.links()
                    .iter()
                    .any(|l| same(l.rect(), r) && l.target().href() == TARGET),
                "{label}: no link area {r:?}, got {:?}",
                page.links()
            );
            let hit = page.link_at_point(r.x + r.width / 2.0, r.y + r.height / 2.0);
            assert_eq!(
                hit.map(|l| l.target().href()),
                Some(TARGET),
                "{label}: at centre of {r:?}"
            );
        }
    }
}

const A: &str = "<a href=\"d.xhtml\">";
const IMG: &str = "<img src=\"p.png\"/>";
const SMALL: &str = "<img src=\"p.png\" style=\"width:1em\"/>";

/// （名前, 本文, 画像の数）
fn cases() -> Vec<(&'static str, String, usize)> {
    let case = |name, body: String, images| (name, body, images);
    vec![
        case("image only, inline", format!("<p>{A}{IMG}</a></p>"), 1),
        case("inline between text", format!("<p>あいう{A}{SMALL}</a>えお</p>"), 1),
        case("text then image", format!("<p>{A}あい{SMALL}</a></p>"), 1),
        case("image then text", format!("<p>{A}{SMALL}あい</a></p>"), 1),
        case("text image text", format!("<p>{A}あい{SMALL}うえ</a></p>"), 1),
        case("two images", format!("<p>{A}{SMALL}{SMALL}</a></p>"), 2),
        case("block image in a", format!("{A}{IMG}</a><p>あ</p>"), 1),
        case(
            "display:block",
            format!("<div>{A}<img src=\"p.png\" style=\"display:block\"/></a></div>"),
            1,
        ),
        case("figure in a", format!("{A}<figure>{IMG}</figure></a>"), 1),
        case("a in figure", format!("<figure>{A}{IMG}</a></figure>"), 1),
        case("div in a", format!("{A}<div><p>{IMG}</p></div></a>"), 1),
        case(
            "float",
            format!("<p>{A}<img src=\"p.png\" style=\"float:left\"/></a>あいうえお</p>"),
            1,
        ),
        // SVG を描かないビルドでは、章の中の `<svg>` は画像にならない。
        #[cfg(feature = "svg")]
        case(
            "inline svg",
            format!("<div>{A}<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"40\"><rect width=\"60\" height=\"40\"/></svg></a></div>"),
            1,
        ),
        case(
            "object-fit contain",
            format!("<div>{A}<img src=\"p.png\" style=\"width:100px;height:60px;object-fit:contain\"/></a></div>"),
            1,
        ),
        case(
            "wider than the page",
            format!("<div>{A}<img src=\"p.png\" style=\"width:2000px;height:50px\"/></a></div>"),
            1,
        ),
        case(
            "table cell",
            format!("<table><tr><td>あ</td><td>{A}{IMG}</a></td></tr></table>"),
            1,
        ),
        case(
            "columns",
            format!(
                "<div style=\"column-count:2\">{}</div>",
                format!("<p>あいうえお</p><p>{A}{SMALL}</a></p>").repeat(4)
            ),
            4,
        ),
        case(
            "flex item",
            format!("<div style=\"display:flex\"><div>{A}{IMG}</a></div><div>あ</div></div>"),
            1,
        ),
        case(
            "relative block",
            format!("<div style=\"display:flex\"><div style=\"position:relative;left:15px;top:9px\">{A}{IMG}</a></div></div>"),
            1,
        ),
        case(
            "object-fit cover",
            format!("<div>{A}<img src=\"p.png\" style=\"width:100px;height:60px;object-fit:cover\"/></a></div>"),
            1,
        ),
        case(
            "page margin",
            format!("<style>@page {{ margin: 40px 25px }}</style><p>あ{A}{SMALL}</a></p><div>{A}{IMG}</a></div>"),
            2,
        ),
        case(
            "tate-chu-yoko",
            format!("<p>あ<span style=\"text-combine-upright:all\">{A}{SMALL}</a></span>い</p>"),
            1,
        ),
    ]
}

#[test]
fn every_linked_image_has_a_link_area_over_the_drawn_rectangle() {
    for vertical in [false, true] {
        for (name, body, images) in cases() {
            let label = format!("{name} (vertical={vertical})");
            assert_every_image_is_linked(&label, &lay(&body, vertical), images);
        }
    }
}

#[test]
fn linked_images_on_later_pages_are_linked_on_their_page() {
    let body = format!("<p>あいうえお</p><div>{A}{IMG}</a></div>").repeat(30);
    for vertical in [false, true] {
        let pages = lay_with(&body, vertical, 200.0, 200.0);
        assert!(pages.len() > 3);
        assert_every_image_is_linked("pages", &pages, 30);
    }
}

#[test]
fn an_image_in_another_link_is_not_covered_by_the_link_around_it() {
    let body =
        format!("<p><a href=\"d.xhtml#n\">あ</a>{A}{SMALL}</a><a href=\"d.xhtml#n\">い</a></p>");
    for vertical in [false, true] {
        let pages = lay(&body, vertical);
        let image = pages[0].images().next().unwrap().rect();
        let hit = pages[0].link_at_point(image.x + image.width / 2.0, image.y + image.height / 2.0);
        assert_eq!(hit.map(|l| l.target().href()), Some(TARGET));
    }
}

#[test]
fn images_that_are_not_drawn_have_no_link_area() {
    for vertical in [false, true] {
        for body in [
            format!("<p>{A}<img src=\"p.png\" style=\"width:0;height:0\"/></a>あ</p>"),
            format!("<div>{A}<img src=\"p.png\" style=\"width:0;height:0\"/></a></div>"),
            format!("<div>{A}<img src=\"missing.png\"/></a></div>"),
            format!("<div>{A}<img src=\"broken.png\"/></a></div>"),
        ] {
            let pages = lay(&body, vertical);
            assert!(pages.iter().all(|p| p.links().is_empty()), "{body}");
        }
    }
}

#[test]
fn a_note_reference_image_leads_to_the_same_note_as_a_text_reference() {
    let body = format!(
        "<p><a epub:type=\"noteref\" href=\"d.xhtml#n\">1</a></p><p><a epub:type=\"noteref\" href=\"d.xhtml#n\">{SMALL}</a></p>"
    );
    for vertical in [false, true] {
        let pages = lay(&body, vertical);
        let links: Vec<&LinkArea> = pages.iter().flat_map(|p| p.links()).collect();
        assert_eq!(links.len(), 2, "{links:?}");
        assert_eq!(links[0].target(), links[1].target());
        let book = OpenOptions::default()
            .open_bytes(&book(&body, vertical), Format::Epub)
            .unwrap();
        for link in links {
            assert!(footnote_for_href(&book, link.target().href())
                .unwrap()
                .is_some());
        }
    }
}

#[test]
fn unlinked_images_have_no_link_area() {
    for vertical in [false, true] {
        let pages = lay(&format!("<p>あ{SMALL}</p><div>{IMG}</div>"), vertical);
        assert_eq!(image_rects(&pages), 2);
        assert!(pages.iter().all(|p| p.links().is_empty()));
    }
}

#[test]
fn many_linked_images_in_a_chapter_are_laid_out_in_linear_time() {
    let run = |n: usize| {
        let body = format!("<p>あ{A}{SMALL}</a></p>").repeat(n);
        let (engine, settings) = engine();
        let book = OpenOptions::default()
            .open_bytes(&book(&body, false), Format::Epub)
            .unwrap();
        let mut session = engine.session(book).unwrap();
        let start = Stopwatch::start();
        let layout = session.layout(&settings).unwrap();
        let elapsed = start.elapsed();
        assert!(layout.pages.iter().any(|p| !p.links().is_empty()));
        elapsed
    };
    scaling::assert_not_quadratic("リンクの中の画像の数", 500, run);
}

#[test]
fn a_transformed_image_is_linked_over_the_rectangle_around_its_transformed_corners() {
    let image = |transform: &str| {
        format!("<div>{A}<img src=\"p.png\" style=\"width:100px;height:40px;transform:{transform}\"/></a></div>")
    };
    // （変形, 幅の倍率, 高さの倍率, 中心の移動）
    for (transform, width, height, dx, dy) in [
        ("translate(20px, 10px)", 100.0, 40.0, 20.0, 10.0),
        ("scale(0.5, 2)", 50.0, 80.0, 0.0, 0.0),
        ("rotate(90deg)", 40.0, 100.0, 0.0, 0.0),
    ] {
        for vertical in [false, true] {
            let pages = lay(&image(transform), vertical);
            let drawn = pages[0].images().next().unwrap().rect();
            let want = Rect {
                x: drawn.x + drawn.width / 2.0 + dx - width / 2.0,
                y: drawn.y + drawn.height / 2.0 + dy - height / 2.0,
                width,
                height,
            };
            let links = pages[0].links();
            assert_eq!(links.len(), 1, "{transform}: {links:?}");
            assert!(
                same(links[0].rect(), want),
                "{transform} (vertical={vertical}): {:?}, not {want:?}",
                links[0].rect()
            );
        }
    }
}
