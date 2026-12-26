//! 文字のリンクの `LinkArea` が、そのリンクの字を描く矩形と同じ所にできること。
#![cfg(feature = "epub")]

mod common;

use common::scaling::{self, Stopwatch};
use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, Book, ChapterRange, DisplayItem, Engine, GlyphPlacement, LayoutSettings,
    OpenOptions, Page, Rect,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

/// リンクの字。本文のほかの所には使わない。
const LINKED: [char; 3] = ['リ', 'ン', 'ク'];
const L: &str = "<a href=\"d.xhtml\">リンク</a>";

fn lay(body: &str, vertical: bool, width: f32, height: f32) -> Vec<Page> {
    let (engine, settings) = engine(width, height);
    let mut session = engine.session(open(body, vertical)).unwrap();
    session.layout(&settings).unwrap().pages
}

fn open(body: &str, vertical: bool) -> Book {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}} a{{color:#00c}}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[
            item("c", "c.xhtml", "application/xhtml+xml"),
            item("d", "d.xhtml", "application/xhtml+xml"),
            item("p", "p.png", "image/png"),
        ],
        &["c", "d"],
        &[
            ("c.xhtml", xhtml(&head, body).into_bytes()),
            ("d.xhtml", xhtml("", "<p>先</p>").into_bytes()),
            ("p.png", png_gray1(40, 40)),
        ],
    );
    OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap()
}

fn engine(width: f32, height: f32) -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = width;
    settings.page_height = height;
    settings.margin = Some(30.0);
    (engine, settings)
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

fn holds(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

fn same(a: Rect, b: Rect) -> bool {
    [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
        .iter()
        .all(|d| d.abs() < 0.5)
}

/// `transform` を掛けた字形の欄を囲む矩形（行列の原点は欄の左上）。
fn drawn(g: &GlyphPlacement) -> Rect {
    let cell = g.cell();
    let Some(m) = g.effects().transform else {
        return cell;
    };
    let corners = [
        m.apply((0.0, 0.0)),
        m.apply((cell.width, 0.0)),
        m.apply((0.0, cell.height)),
        m.apply((cell.width, cell.height)),
    ];
    let mut r: Option<Rect> = None;
    for hayate_kumihan::Point { x, y } in corners {
        let p = Rect {
            x: cell.x + x,
            y: cell.y + y,
            width: 0.0,
            height: 0.0,
        };
        r = Some(r.map_or(p, |r| union(r, p)));
    }
    r.unwrap_or(cell)
}

/// リンクの字の字形が `glyphs` 個あり、どれもリンクの矩形の中にあって、
/// どの矩形も中の字形の外接矩形と同じであること。食い違いを返す。
fn check(pages: &[Page], glyphs: usize) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut found = 0;
    for (number, page) in pages.iter().enumerate() {
        let linked: Vec<&GlyphPlacement> = page
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .filter(|g| LINKED.contains(&g.source_char()))
            .collect();
        found += linked.len();
        let mut covered: Vec<Option<Rect>> = vec![None; page.links().len()];
        for g in linked {
            let cell = g.cell();
            let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
            match page.links().iter().position(|l| holds(l.rect(), x, y)) {
                Some(i) => covered[i] = Some(covered[i].map_or(cell, |r| union(r, cell))),
                None => wrong.push(format!(
                    "page {number}: no link over {:?} at {cell:?}",
                    g.source_char()
                )),
            }
            assert!(
                page.rects_for_range(ChapterRange::new(
                    page.range().chapter_index(),
                    g.text_range()
                ))
                .iter()
                .any(|r| holds(*r, x, y)),
                "the range of a moved glyph finds it"
            );
        }
        for (link, cells) in page.links().iter().zip(covered) {
            match cells {
                Some(cells) if same(cells, link.rect()) => {}
                _ => wrong.push(format!(
                    "page {number}: link {:?} but glyphs {cells:?}",
                    link.rect()
                )),
            }
        }
    }
    if found != glyphs {
        wrong.push(format!("{found} linked glyphs, not {glyphs}"));
    }
    wrong
}

/// （名前, 本文, リンクの字形の数）
fn cases() -> Vec<(&'static str, String, usize)> {
    let case = |name, body: String| {
        let glyphs = body.matches(L).count() * 3;
        (name, body, glyphs)
    };
    let flex = |style: &str| {
        format!("<div style=\"display:flex\"><div style=\"{style}\"><p>{L}</p></div><div>あ</div></div>")
    };
    vec![
        case("plain", format!("<p>あ{L}い</p>")),
        case(
            "relative top left",
            format!("<p>あ</p><div style=\"position:relative;top:40px;left:50px\"><p>{L}</p></div>"),
        ),
        case(
            "relative bottom right",
            format!("<p style=\"margin:4em\">あ</p><div style=\"position:relative;bottom:40px;right:50px\"><p>{L}</p></div>"),
        ),
        case(
            "relative paragraph with a background",
            format!("<p style=\"position:relative;top:40px;left:50px;background:#eee\">あ{L}</p>"),
        ),
        case(
            "relative nested",
            format!("<div style=\"position:relative;left:30px\"><div style=\"position:relative;top:40px\"><p>{L}</p></div></div>"),
        ),
        case(
            "relative inline",
            format!("<p>あ<span style=\"position:relative;top:20px;left:20px\">{L}</span>い</p>"),
        ),
        case("flex item", flex("position:relative;top:40px;left:50px")),
        case("flex item sticky", flex("position:sticky;top:40px")),
        case("flex item bottom right", flex("position:relative;bottom:-40px;right:-50px")),
        case(
            "flex align end",
            format!("<div style=\"display:flex;align-items:flex-end;justify-content:center\"><div><p>{L}</p></div><div><p>あ</p><p>い</p><p>う</p></div></div>"),
        ),
        case(
            "grid item",
            format!("<div style=\"display:grid;grid-template-columns:1fr 1fr\"><div style=\"position:relative;top:40px\"><p>{L}</p></div><div>あ</div></div>"),
        ),
        case(
            "horizontal box",
            format!("<p>あ</p><div style=\"writing-mode:horizontal-tb;position:relative;top:40px;left:-20px\"><p>{L}</p></div>"),
        ),
        case(
            "vertical box",
            format!("<p>あ</p><div style=\"writing-mode:vertical-rl;position:relative;top:40px;left:20px\"><p>{L}</p></div>"),
        ),
        case(
            "table cell middle and bottom",
            format!("<table><tr><td style=\"vertical-align:middle\">{L}</td><td style=\"vertical-align:bottom\">{L}</td><td><p>あ</p><p>い</p><p>う</p></td></tr></table>"),
        ),
        case(
            "relative table",
            format!("<table style=\"position:relative;top:40px;left:30px\"><tr><td>{L}</td></tr></table>"),
        ),
        case(
            "relative around a table",
            format!("<div style=\"position:relative;top:40px;left:30px\"><table><tr><td>{L}</td></tr></table></div>"),
        ),
        case(
            "columns",
            format!("<div style=\"column-count:2\">{}</div>", format!("<p>あいうえお{L}</p>").repeat(6)),
        ),
        case(
            "relative columns",
            format!("<div style=\"column-count:2;position:relative;top:30px;left:20px\">{}</div>", format!("<p>あいうえお{L}</p>").repeat(6)),
        ),
        case(
            "float box",
            format!("<div style=\"float:left;width:6em\"><p>{L}</p></div><p>あいうえおかきくけこ</p>"),
        ),
        case(
            "relative float box",
            format!("<div style=\"float:left;width:6em;position:relative;top:30px\"><p>{L}</p></div><p>あいうえおかきくけこ</p>"),
        ),
        case(
            "relative block beside a float",
            format!("<div style=\"float:left;width:4em\"><p>あ</p></div><p style=\"position:relative;top:30px\">{L}</p>"),
        ),
        case(
            "absolute",
            format!("<div style=\"position:absolute;top:100px;left:60px\"><p>{L}</p></div><p>あ</p>"),
        ),
        case(
            "align and sub",
            format!("<p style=\"text-align:right\">{L}</p><p style=\"text-align:center\">{L}</p><p>あ<sub>{L}</sub><sup>{L}</sup></p>"),
        ),
    ]
}

#[test]
fn link_areas_are_where_the_linked_characters_are_drawn() {
    let mut wrong = Vec::new();
    for vertical in [false, true] {
        for (name, body, glyphs) in cases() {
            let found = check(&lay(&body, vertical, 400.0, 600.0), glyphs);
            if !found.is_empty() {
                wrong.push(format!("{name} (vertical={vertical}): {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn link_areas_follow_a_moved_block_onto_every_page() {
    let inner = format!("<p>あいうえおかきくけこ{L}</p>").repeat(30);
    let body = format!("<div style=\"position:relative;top:20px;left:25px\">{inner}</div>");
    for vertical in [false, true] {
        let pages = lay(&body, vertical, 240.0, 240.0);
        assert!(pages.len() > 2);
        assert_eq!(
            check(&pages, 90),
            Vec::<String>::new(),
            "vertical={vertical}"
        );
    }
}

/// 同じページの、動かしていないブロックのリンクは動かない。
#[test]
fn only_the_links_of_the_moved_block_move() {
    for vertical in [false, true] {
        let body = format!(
            "<p>{L}</p><div style=\"position:relative;top:25px;left:25px\"><p>{L}</p></div><p>{L}</p>"
        );
        assert_eq!(
            check(&lay(&body, vertical, 400.0, 600.0), 9),
            Vec::<String>::new(),
            "vertical={vertical}"
        );
    }
}

/// `transform` のある字のリンクの矩形は、変形した欄を囲む矩形になる。
#[test]
fn link_areas_of_transformed_characters_enclose_what_is_drawn() {
    for transform in ["translate(20px, 10px)", "scale(1.5, 2)", "rotate(30deg)"] {
        for body in [
            format!("<p style=\"transform:{transform}\">あ{L}い</p>"),
            format!("<div style=\"display:flex\"><div style=\"transform:{transform}\"><p>{L}</p></div></div>"),
            // 背景を後から字の後ろに敷く形（枠と、本文を回り込ませる箱）。
            format!("<div style=\"background:#eee;transform:{transform}\"><p>{L}</p><p>あ</p></div>"),
            format!("<div style=\"float:left;width:6em;background:#eee\"><p style=\"transform:{transform}\">{L}</p></div><p>あいうえお</p>"),
        ] {
            for vertical in [false, true] {
                let pages = lay(&body, vertical, 400.0, 600.0);
                let glyphs: Vec<&GlyphPlacement> = pages[0]
                    .items()
                    .iter()
                    .filter_map(|item| match item {
                        DisplayItem::Glyph(g) if LINKED.contains(&g.source_char()) => Some(g),
                        _ => None,
                    })
                    .collect();
                assert_eq!(glyphs.len(), 3, "{body}");
                let want = glyphs.iter().map(|g| drawn(g)).reduce(union).unwrap();
                let cells = glyphs.iter().map(|g| g.cell()).reduce(union).unwrap();
                assert!(!same(want, cells), "{body}: the transform moves nothing");
                let links = pages[0].links();
                assert_eq!(links.len(), 1, "{body}: {links:?}");
                assert!(
                    same(links[0].rect(), want),
                    "{body} (vertical={vertical}): {:?}, not {want:?}",
                    links[0].rect()
                );
            }
        }
    }
}

/// 重なった別のリンクの字は、矩形に入れない。
#[test]
fn a_link_area_does_not_take_in_the_characters_of_a_link_lying_on_it() {
    // 2 つ目のリンクは、置く位置を 1 つ目の上にずらし、描く位置だけを `transform` で離す。
    for (vertical, onto) in [(false, "top:-38px"), (true, "left:40px")] {
        let body = format!(
            "<p style=\"transform:translate(3px, 2px)\"><a href=\"d.xhtml\">ああああ</a></p>\
             <p style=\"position:relative;{onto};transform:translate(200px, 0)\">\
             <a href=\"d.xhtml#x\">い</a></p>"
        );
        let pages = lay(&body, vertical, 400.0, 600.0);
        let cells = |c: char| {
            pages[0]
                .items()
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) if g.source_char() == c => Some(drawn(g)),
                    _ => None,
                })
                .reduce(union)
                .unwrap()
        };
        let links: Vec<Rect> = pages[0].links().iter().map(|l| l.rect()).collect();
        assert_eq!(links.len(), 2, "{links:?}");
        assert!(same(links[0], cells('あ')), "{links:?} {:?}", cells('あ'));
        assert!(same(links[1], cells('い')), "{links:?} {:?}", cells('い'));
    }
}

#[test]
fn many_transformed_links_on_one_page_are_laid_out_in_linear_time() {
    let run = |n: usize| {
        let body = format!(
            "<div style=\"transform:translate(1px, 1px)\"><p>{}</p></div>",
            "<a href=\"d.xhtml\">あ</a>い".repeat(n)
        );
        let (engine, settings) = engine(16000.0, 16000.0);
        let mut session = engine.session(open(&body, false)).unwrap();
        let start = Stopwatch::start();
        let layout = session.layout(&settings).unwrap();
        let elapsed = start.elapsed();
        assert_eq!(layout.pages.len(), 2, "one page for each chapter");
        assert_eq!(layout.pages[0].links().len(), n);
        elapsed
    };
    scaling::assert_not_quadratic("変形した字のリンクの数", 4000, run);
}
