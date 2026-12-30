//! リンクの中の画像に、画像を描く矩形の `LinkArea` ができること。
#![cfg(feature = "epub")]

mod common;

use common::scaling::{self, Stopwatch};
use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, AnchorMatch, Engine, LayoutSettings, LayoutWarningKind, LinkArea, OpenOptions,
    Page, Rect,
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
                xhtml("", "<p id=\"n\">次の章の注</p><p id=\"m\">後</p>").into_bytes(),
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
            let hit = page.link_at_point((r.x + r.width / 2.0, r.y + r.height / 2.0));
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
        let hit =
            pages[0].link_at_point((image.x + image.width / 2.0, image.y + image.height / 2.0));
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
            assert!(book
                .footnote_for_href(link.target().href())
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

/// 本文の `<svg>` の中の `a` を置いた本文。
#[cfg(feature = "svg")]
fn inline_svg(size: &str, style: &str, inside: &str) -> String {
    format!(
        "<div><svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"0 0 {size}\" width=\"{}\" height=\"{}\" style=\"{style}\">{inside}</svg></div>",
        size.split(' ').next().unwrap(),
        size.split(' ').nth(1).unwrap(),
    )
}

/// 画像の矩形の中の割合（左・上・幅・高さ）の矩形。
#[cfg(feature = "svg")]
fn part(image: Rect, [x, y, w, h]: [f32; 4]) -> Rect {
    Rect {
        x: image.x + x * image.width,
        y: image.y + y * image.height,
        width: w * image.width,
        height: h * image.height,
    }
}

#[cfg(feature = "svg")]
const HOT: &str = "<rect width=\"200\" height=\"100\" fill=\"#eee\"/><a xlink:href=\"d.xhtml\"><rect x=\"60\" y=\"10\" width=\"40\" height=\"40\"/></a>";

#[cfg(feature = "svg")]
#[test]
fn a_link_in_an_inline_svg_is_an_area_over_the_drawn_shape() {
    for vertical in [false, true] {
        for (name, style, area) in [
            ("as written", "", [0.3, 0.1, 0.2, 0.4]),
            ("scaled", "width:100px;height:50px", [0.3, 0.1, 0.2, 0.4]),
            (
                "cropped",
                "width:100px;height:100px;object-fit:cover",
                [0.1, 0.1, 0.4, 0.4],
            ),
        ] {
            let pages = lay(&inline_svg("200 100", style, HOT), vertical);
            let image = pages[0].images().next().unwrap().rect();
            let links = pages[0].links();
            assert_eq!(links.len(), 1, "{name}: {links:?}");
            assert!(
                same(links[0].rect(), part(image, area)),
                "{name} (vertical={vertical}): {:?} in {image:?}",
                links[0].rect()
            );
            assert_eq!(links[0].target().href(), TARGET);
        }
    }
}

#[cfg(feature = "svg")]
#[test]
fn a_hidden_inline_svg_has_no_link_area() {
    for vertical in [false, true] {
        let body = inline_svg("200 100", "visibility:hidden", HOT);
        let pages = lay(&format!("<p>あ</p>{body}"), vertical);
        assert!(pages.iter().all(|p| p.links().is_empty()), "{vertical}");
    }
}

#[cfg(feature = "svg")]
#[test]
fn the_same_svg_twice_and_a_fragment_are_linked_each_time() {
    let one = inline_svg("200 100", "", &HOT.replace("d.xhtml", "d.xhtml#n"));
    let pages = lay(&format!("{one}{one}"), false);
    let links: Vec<&LinkArea> = pages.iter().flat_map(|p| p.links()).collect();
    assert_eq!(links.len(), 2, "{links:?}");
    for link in links {
        assert_eq!(link.target().href(), "OEBPS/d.xhtml#n");
    }
}

#[cfg(feature = "svg")]
#[test]
fn a_link_around_a_picture_inside_an_inline_svg_is_an_area() {
    let inside = "<a xlink:href=\"d.xhtml\"><image x=\"0\" y=\"0\" width=\"20\" height=\"40\" xlink:href=\"p.png\"/></a>";
    let pages = lay(&inline_svg("40 40", "", inside), false);
    let image = pages[0].images().next().unwrap().rect();
    let links = pages[0].links();
    assert_eq!(links.len(), 1, "{links:?}");
    assert!(links[0].rect().x >= image.x - 0.01 && links[0].rect().width > 0.0);
}

#[cfg(feature = "svg")]
#[test]
fn a_link_in_an_inline_svg_wins_over_the_link_around_the_svg() {
    let body = format!(
        "<a href=\"d.xhtml#n\">{}</a>",
        inline_svg("200 100", "", HOT)
    );
    let pages = lay(&body, false);
    let image = pages[0].images().next().unwrap().rect();
    let at = |x: f32, y: f32| {
        pages[0]
            .link_at_point((image.x + x * image.width, image.y + y * image.height))
            .map(|l| l.target().href())
    };
    assert_eq!(at(0.4, 0.3), Some(TARGET));
    assert_eq!(at(0.9, 0.9), Some("OEBPS/d.xhtml#n"));
}

#[cfg(feature = "svg")]
#[test]
fn text_in_a_link_of_an_inline_svg_is_an_area() {
    let text = "<text x=\"20\" y=\"60\" font-size=\"40\">ああ</text>";
    let linked = |inside: String| {
        let pages = lay(&inline_svg("200 100", "", &inside), false);
        let image = pages[0].images().next().unwrap().rect();
        let at = |x: f32, y: f32| {
            pages[0]
                .link_at_point((image.x + x * image.width, image.y + y * image.height))
                .map(|l| l.target().href().to_string())
        };
        (pages[0].links().len(), at(0.3, 0.45), at(0.9, 0.9))
    };
    let hit = (1, Some(TARGET.to_string()), None);
    assert_eq!(linked(format!("<a xlink:href=\"d.xhtml\">{text}</a>")), hit);
    let named = text.replace("<text ", "<text id=\"t\" ");
    assert_eq!(
        linked(format!("<a xlink:href=\"d.xhtml\">{named}</a>")),
        hit
    );
    assert_eq!(
        linked(
            "<text x=\"20\" y=\"60\" font-size=\"40\"><a xlink:href=\"d.xhtml\">ああ</a></text>"
                .into()
        ),
        hit
    );
}

/// 絵の中の点（割合）を押したときの行き先。
#[cfg(feature = "svg")]
fn at_part(page: &Page, image: Rect, x: f32, y: f32) -> Option<&str> {
    page.link_at_point((image.x + x * image.width, image.y + y * image.height))
        .map(|l| l.target().href())
}

/// 200x100 の絵の、1 行の `text`。字は 40 の全角で、左から 1 字が幅の 0.2 ずつ。
#[cfg(feature = "svg")]
fn one_line(inside: &str) -> String {
    format!("<text x=\"0\" y=\"60\" font-size=\"40\">{inside}</text>")
}

#[cfg(feature = "svg")]
const TWO: &str = "<a xlink:href=\"d.xhtml\">あ</a>い<a xlink:href=\"d.xhtml#n\">う</a>";

#[cfg(feature = "svg")]
const SECOND: &str = "OEBPS/d.xhtml#n";

#[cfg(feature = "svg")]
#[test]
fn two_links_in_one_text_are_areas_over_their_own_letters() {
    for (name, inside) in [
        ("plain", one_line(TWO)),
        (
            "tspan, reference and title",
            one_line("<a xlink:href=\"d.xhtml\"><title>説明</title><tspan>&#x3042;</tspan></a> <![CDATA[い]]><a xlink:href=\"d.xhtml#n\">う</a>"),
        ),
    ] {
        let pages = lay(&inline_svg("200 100", "", &inside), false);
        let image = pages[0].images().next().unwrap().rect();
        assert_eq!(pages[0].links().len(), 2, "{name}: {:?}", pages[0].links());
        let step = if name == "plain" { 0.0 } else { 0.05 };
        assert_eq!(at_part(&pages[0], image, 0.1, 0.45), Some(TARGET), "{name}");
        assert_eq!(at_part(&pages[0], image, 0.3, 0.45), None, "{name}");
        assert_eq!(at_part(&pages[0], image, 0.5 + step, 0.45), Some(SECOND), "{name}");
        assert_eq!(at_part(&pages[0], image, 0.8, 0.45), None, "{name}");
    }
}

#[cfg(feature = "svg")]
#[test]
fn a_link_over_two_lines_of_a_text_is_an_area_on_each_line() {
    let inside = "<text font-size=\"40\"><a xlink:href=\"d.xhtml\"><tspan x=\"0\" y=\"40\">ああ</tspan><tspan x=\"0\" y=\"90\">い</tspan></a><a xlink:href=\"d.xhtml#n\">う</a></text>";
    let pages = lay(&inline_svg("200 100", "", inside), false);
    let image = pages[0].images().next().unwrap().rect();
    assert_eq!(pages[0].links().len(), 3, "{:?}", pages[0].links());
    assert_eq!(at_part(&pages[0], image, 0.3, 0.25), Some(TARGET));
    assert_eq!(at_part(&pages[0], image, 0.1, 0.75), Some(TARGET));
    assert_eq!(at_part(&pages[0], image, 0.3, 0.75), Some(SECOND));
    assert_eq!(at_part(&pages[0], image, 0.5, 0.25), None);
}

/// `inside` を 1 行の `text` にした絵で、割合 `xs` の所の行き先と、矩形の数。
#[cfg(feature = "svg")]
fn hits<const N: usize>(inside: &str, xs: [f32; N]) -> (usize, [Option<String>; N]) {
    let pages = lay(&inline_svg("200 100", "", inside), false);
    let image = pages[0].images().next().unwrap().rect();
    let at = xs.map(|x| at_part(&pages[0], image, x, 0.45).map(String::from));
    (pages[0].links().len(), at)
}

#[cfg(feature = "svg")]
#[test]
fn a_single_link_in_a_text_covers_only_its_own_letters() {
    let inside = one_line("<a xlink:href=\"d.xhtml\">あ</a>いう");
    let target = Some(TARGET.to_string());
    assert_eq!(hits(&inside, [0.1, 0.3, 0.5]), (1, [target, None, None]));
}

#[cfg(feature = "svg")]
#[test]
fn the_only_link_with_letters_in_a_text_of_one_run_covers_it() {
    let inside = one_line("<a xlink:href=\"d.xhtml\">ああ</a><a xlink:href=\"d.xhtml#n\"> </a>");
    let target = Some(TARGET.to_string());
    assert_eq!(hits(&inside, [0.1, 0.3]), (1, [target.clone(), target]));
}

#[cfg(feature = "svg")]
#[test]
fn hidden_letters_and_nested_links_keep_the_letters_apart() {
    let target = Some(TARGET.to_string());
    let second = Some(SECOND.to_string());
    let hidden = one_line(
        "<a xlink:href=\"d.xhtml\">あ<tspan visibility=\"hidden\">い</tspan></a><a xlink:href=\"d.xhtml#n\">う</a>",
    );
    assert_eq!(
        hits(&hidden, [0.1, 0.3, 0.5]),
        (2, [target.clone(), None, second.clone()])
    );
    let nested = one_line("<a xlink:href=\"d.xhtml\">あ<a xlink:href=\"d.xhtml#n\">い</a>う</a>");
    assert_eq!(
        hits(&nested, [0.1, 0.3, 0.5]),
        (3, [target.clone(), second.clone(), target.clone()])
    );
    let combined =
        one_line("<a xlink:href=\"d.xhtml\">か&#x3099;</a><a xlink:href=\"d.xhtml#n\">う</a>");
    assert_eq!(hits(&combined, [0.1, 0.3]), (2, [target, second]));
}

#[cfg(feature = "svg")]
#[test]
fn letters_the_markup_does_not_show_are_not_split_between_links() {
    let tref = "<defs><text id=\"s\">あ</text></defs>".to_string()
        + &one_line("<a xlink:href=\"d.xhtml\"><tref xlink:href=\"#s\"/></a><a xlink:href=\"d.xhtml#n\">う</a>");
    let foreign = one_line(
        "<x:a xmlns:x=\"urn:x\">あ</x:a><a xlink:href=\"d.xhtml\">い</a><a xlink:href=\"d.xhtml#n\">う</a>",
    );
    for inside in [tref, foreign] {
        let pages = lay(&inline_svg("200 100", "", &inside), false);
        assert!(pages.iter().all(|p| p.links().is_empty()), "{inside}");
    }
}

#[cfg(feature = "svg")]
#[test]
fn every_link_of_a_picture_keeps_an_area_at_the_limit() {
    let lines: String = (0..300)
        .map(|i| format!("<tspan x=\"0\" y=\"{}\">あ</tspan>", 1.0 + 0.3 * i as f32))
        .collect();
    let inside = format!(
        "<text font-size=\"1\"><a xlink:href=\"d.xhtml\">{lines}</a><a xlink:href=\"d.xhtml#n\"><tspan x=\"100\" y=\"50\">う</tspan></a></text>"
    );
    let pages = lay(&inline_svg("200 100", "", &inside), false);
    let links = pages[0].links();
    let count = |href: &str| links.iter().filter(|l| l.target().href() == href).count();
    assert_eq!((count(TARGET), count(SECOND)), (255, 1));
}

#[cfg(feature = "svg")]
#[test]
fn a_copy_of_a_text_does_not_move_the_areas_of_its_links() {
    let text = "<text id=\"t\" x=\"0\" y=\"40\" font-size=\"40\"><a xlink:href=\"d.xhtml\">あ</a>い</text>";
    for inside in [
        format!("{text}<use xlink:href=\"#t\" y=\"50\"/>"),
        format!("<use xlink:href=\"#t\" y=\"50\"/>{text}"),
    ] {
        let pages = lay(&inline_svg("200 100", "", &inside), false);
        let image = pages[0].images().next().unwrap().rect();
        assert_eq!(
            pages[0].links().len(),
            1,
            "{inside}: {:?}",
            pages[0].links()
        );
        assert_eq!(
            at_part(&pages[0], image, 0.1, 0.3),
            Some(TARGET),
            "{inside}"
        );
    }
}

#[cfg(feature = "svg")]
#[test]
fn letters_in_right_to_left_order_are_not_split_between_links() {
    let inside = one_line("<a xlink:href=\"d.xhtml\">אב</a><a xlink:href=\"d.xhtml#n\">גד</a>");
    let pages = lay(&inline_svg("200 100", "", &inside), false);
    assert!(pages.iter().all(|p| p.links().is_empty()));
}

/// 本文の svg の字のリンクは、置き方を変えても同じ字の上にある。
#[cfg(feature = "svg")]
#[test]
fn links_on_letters_follow_the_picture_however_it_is_placed() {
    let two = one_line(TWO);
    let plain = inline_svg("200 100", "", &two);
    let checked = |label: &str, pages: &[Page], at: fn(f32, f32) -> (f32, f32)| {
        let (page, image) = pages
            .iter()
            .find_map(|p| Some((p, p.images().next()?.rect())))
            .unwrap_or_else(|| panic!("{label}: no picture"));
        assert_eq!(page.links().len(), 2, "{label}: {:?}", page.links());
        for (x, target) in [(0.1, TARGET), (0.5, SECOND)] {
            let (x, y) = at(x, 0.45);
            assert_eq!(at_part(page, image, x, y), Some(target), "{label} {x} {y}");
        }
    };
    let same_place = |x, y| (x, y);
    checked("as written", &lay(&plain, false), same_place);
    checked("vertical page", &lay(&plain, true), same_place);
    checked(
        "scaled",
        &lay(
            &inline_svg("200 100", "width:100px;height:50px", &two),
            false,
        ),
        same_place,
    );
    checked(
        "cropped",
        &lay(
            &inline_svg("200 100", "width:160px;height:100px;object-fit:cover", &two),
            false,
        ),
        |x, y| ((x - 0.1) / 0.8, y),
    );
    // 100x100 に切り抜くと、左の字は外に出て、右の字だけが残る。
    let cut = lay(
        &inline_svg("200 100", "width:100px;height:100px;object-fit:cover", &two),
        false,
    );
    let image = cut[0].images().next().unwrap().rect();
    assert_eq!(cut[0].links().len(), 1, "{:?}", cut[0].links());
    assert_eq!(at_part(&cut[0], image, 0.5, 0.45), Some(SECOND));
    let upright = "<text x=\"60\" y=\"0\" font-size=\"40\" writing-mode=\"tb\">".to_string()
        + TWO
        + "</text>";
    let pages = lay(&inline_svg("120 200", "", &upright), false);
    let image = pages[0].images().next().unwrap().rect();
    assert_eq!(pages[0].links().len(), 2, "{:?}", pages[0].links());
    assert_eq!(at_part(&pages[0], image, 0.5, 0.1), Some(TARGET));
    assert_eq!(at_part(&pages[0], image, 0.5, 0.3), None);
    assert_eq!(at_part(&pages[0], image, 0.5, 0.5), Some(SECOND));
    checked(
        "rotated",
        &lay(
            &inline_svg("200 100", "transform:rotate(180deg)", &two),
            false,
        ),
        |x, y| (1.0 - x, 1.0 - y),
    );
    checked(
        "columns",
        &lay(
            &format!("<div style=\"column-count:2\">{plain}</div>"),
            false,
        ),
        same_place,
    );
    checked(
        "a later page",
        &lay(&format!("{}{plain}", "<p>あ</p>".repeat(80)), false),
        same_place,
    );
    let inline = plain.replace("<div>", "<p>あ").replace("</div>", "い</p>");
    checked("in a line", &lay(&inline, false), same_place);
    checked(
        "a narrower page",
        &lay_with(&plain, false, 150.0, 300.0),
        same_place,
    );
}

/// 絵の中の黒い所を囲む矩形を、絵に対する割合（左・上・幅・高さ）にする。
#[cfg(feature = "svg")]
fn black_part(image: &hayate_kumihan::ImageHandle) -> [f32; 4] {
    let pixels = image.decode().unwrap();
    let (width, height) = (pixels.width(), pixels.height());
    let data = pixels.to_rgba();
    let mut bounds = [width, height, 0, 0];
    for y in 0..height {
        for x in 0..width {
            let at = ((y * width + x) * 4) as usize;
            let [r, g, b, a] = data[at..at + 4] else {
                unreachable!()
            };
            if r < 80 && g < 80 && b < 80 && a > 200 {
                let [x0, y0, x1, y1] = bounds;
                bounds = [x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)];
            }
        }
    }
    let [x0, y0, x1, y1] = bounds;
    assert!(x1 > x0 && y1 > y0, "nothing black is drawn");
    [
        x0 as f32 / width as f32,
        y0 as f32 / height as f32,
        (x1 - x0) as f32 / width as f32,
        (y1 - y0) as f32 / height as f32,
    ]
}

/// リンクの矩形が、描いた絵の黒い所に重なる。
#[cfg(feature = "svg")]
fn assert_link_over_black(label: &str, page: &Page) {
    let image = page.images().next().unwrap();
    let want = part(image.rect(), black_part(image.image()));
    let links = page.links();
    assert_eq!(links.len(), 1, "{label}: {links:?}");
    let got = links[0].rect();
    assert!(
        [
            got.x - want.x,
            got.y - want.y,
            got.width - want.width,
            got.height - want.height
        ]
        .iter()
        .all(|d| d.abs() < 1.5),
        "{label}: {got:?}, black at {want:?} of {:?}",
        image.rect()
    );
}

#[cfg(feature = "svg")]
#[test]
fn a_link_follows_the_picture_whatever_sizes_the_svg_writes() {
    for root in [
        "viewBox=\"0 0 100 50\" width=\"300\"",
        "viewBox=\"0 0 100 50\" height=\"150\"",
        "viewBox=\"0 0 100 50\" width=\"50%\"",
        "viewBox=\"0 0 100 50\" width=\"300\" height=\"300\" preserveAspectRatio=\"xMinYMin\"",
        "",
    ] {
        let body = format!(
            "<div><svg xmlns=\"http://www.w3.org/2000/svg\" {root}><rect width=\"100\" height=\"50\" fill=\"#eee\"/><a href=\"d.xhtml\"><rect x=\"20\" y=\"10\" width=\"20\" height=\"20\"/></a></svg></div>"
        );
        assert_link_over_black(root, &lay(&body, false)[0]);
    }
}

/// `svg` 要素の CSS の `transform` は、本文の箱の側で 1 度だけ当てる。絵の中身は縮まず、
/// リンクは変形した絵の黒い所に重なる。
#[cfg(feature = "svg")]
#[test]
fn a_transform_of_the_svg_element_is_applied_once() {
    for (label, style, head) in [
        ("style", "transform:scale(0.5)", ""),
        // 個別の性質は、本文の箱だけが読む。
        ("individual", "scale:0.5", ""),
        // 本文の箱が読まない書き方は、絵の中で 1 度だけ当たる。
        ("comment", "/* a */transform/* b */:scale(0.5)", ""),
        // CSS の指定は、同じ名前の属性に勝つ。
        ("attribute", "transform:scale(0.5)", ""),
        ("important", "transform:scale(0.5) !important", ""),
        (
            "style in the svg",
            "",
            "<style>svg{transform:scale(0.5)}</style>",
        ),
        (
            "both",
            "transform:scale(0.5)",
            "<style>svg{transform:scale(0.25)}</style>",
        ),
    ] {
        let attribute = match label {
            "attribute" => "transform=\"translate(30,0)\"",
            _ => "",
        };
        let body = format!(
            "<div><svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 50\" width=\"200\" height=\"100\" {attribute} style=\"{style}\">{head}<rect width=\"100\" height=\"50\" fill=\"#eee\"/><a href=\"d.xhtml\"><rect x=\"20\" y=\"10\" width=\"20\" height=\"20\"/></a></svg></div>"
        );
        let pages = lay(&body, false);
        let image = pages[0].images().next().unwrap();
        let black = black_part(image.image());
        // 本文の箱が掛けるときは、絵の中では縮まない。絵の中のスタイルシートだけが指定すると、
        // 箱は変形せず、絵の中で 1 度だけ縮む。
        let sheet_only = matches!(label, "style in the svg" | "comment");
        let inside = match sheet_only {
            true => [0.35, 0.35, 0.1, 0.2],
            false => [0.2, 0.2, 0.2, 0.4],
        };
        for (got, want) in black.iter().zip(inside) {
            assert!((got - want).abs() < 0.02, "{label}: {black:?}");
        }
        // 絵の中のスタイルシートの変形にはリンクは付いて行かず、読めない形は付けない。
        if sheet_only {
            continue;
        }
        let links = pages[0].links();
        assert_eq!(links.len(), 1, "{label}: {links:?}");
        // 箱の `transform` は、描く矩形の中央を基準に掛かる。
        let r = image.rect();
        let shown = Rect {
            x: r.x + r.width / 4.0,
            y: r.y + r.height / 4.0,
            width: r.width / 2.0,
            height: r.height / 2.0,
        };
        let want = part(shown, black);
        let got = links[0].rect();
        assert!(
            [
                got.x - want.x,
                got.y - want.y,
                got.width - want.width,
                got.height - want.height
            ]
            .iter()
            .all(|d| d.abs() < 1.5),
            "{label}: {got:?}, not {want:?} (drawn {r:?})"
        );
    }
}

/// 本文の `<svg>` の中の `#` つきのリンクは、章の中の `id` の位置に解ける。
#[cfg(feature = "svg")]
#[test]
fn a_fragment_link_in_an_inline_svg_leads_to_the_element() {
    let cases = [
        ("d.xhtml#m", 1, 6, AnchorMatch::Matched),
        ("c.xhtml#here", 0, 3, AnchorMatch::Matched),
        ("#here", 0, 3, AnchorMatch::Matched),
        ("d.xhtml#none", 1, 0, AnchorMatch::MissingId),
        ("#none", 0, 0, AnchorMatch::MissingId),
    ];
    for (href, chapter, offset, anchor) in cases {
        let svg = inline_svg("200 100", "", &HOT.replace("d.xhtml", href));
        let body = format!("<p>あい</p><p id=\"here\">う</p>{svg}");
        let (engine, settings) = engine();
        let book = OpenOptions::default()
            .open_bytes(&book(&body, false), Format::Epub)
            .unwrap();
        let mut session = engine.session(book).unwrap();
        let layout = session.layout(&settings).unwrap();
        let links: Vec<&LinkArea> = layout.pages.iter().flat_map(|p| p.links()).collect();
        assert_eq!(links.len(), 1, "{href}: {links:?}");
        let found = session
            .book()
            .link_position(links[0].target())
            .unwrap()
            .unwrap_or_else(|| panic!("{href}: {:?}", links[0].target()));
        assert_eq!(
            (
                found.position.chapter_index,
                found.position.char_offset.get(),
                found.anchor
            ),
            (chapter, offset, anchor),
            "{href}"
        );
    }
}
