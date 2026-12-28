//! 位置指定のある祖先、箱の幅、入れ子の `transform` の確かめ。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    display::Transform, formats::Format, ChapterRange, CharOffset, DisplayItem, Engine,
    LayoutSettings, OpenOptions, Page, Rect, TextRange,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
const PAGE_W: f32 = 400.0;
const PAGE_H: f32 = 600.0;
const MARGIN: f32 = 30.0;

fn lay_with(head_css: &str, body: &str, vertical: bool) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}}{head_css}</style>");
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

fn lay(body: &str, vertical: bool) -> Vec<Page> {
    lay_with("", body, vertical)
}

/// 全ページの字と画像の (字, ページ, 欄)。画像の字は `#`。
fn placed(pages: &[Page]) -> Vec<(char, usize, Rect)> {
    pages
        .iter()
        .enumerate()
        .flat_map(|(n, p)| {
            p.items().iter().filter_map(move |item| match item {
                DisplayItem::Glyph(g) => Some((g.source_char(), n, g.cell())),
                DisplayItem::Image(i) => Some(('#', n, i.rect())),
                _ => None,
            })
        })
        .collect()
}

const AT: &str = "position:absolute;top:10px;left:10px";

/// 位置指定か `transform` のある祖先を持つ absolute は、流れに 1 回だけ置く。
/// absolute の箱はブロックになるので、流れに置いた形は `display: block` の静的な箱と同じ。
#[test]
fn an_absolute_box_inside_a_positioned_ancestor_stays_in_the_flow() {
    let ancestors = [
        "position:relative",
        "position:sticky",
        "transform:translate(0px,0px)",
    ];
    let shapes = [
        "<div style=\"{A}\"><p>あい</p><div style=\"{X}\">うえ</div></div><p>かき</p>",
        "<div style=\"{A}\"><img src=\"p.png\"/><div style=\"{X}\">うえ</div></div><p>かき</p>",
        "<div style=\"{A};height:300px\"><img style=\"{X}\" src=\"p.png\"/><img style=\"{X}\" src=\"p.png\"/></div><p>かき</p>",
        "<div style=\"{A}\"><p>あ<span style=\"position:static\"><img style=\"{X}\" src=\"p.png\"/></span></p></div><p>かき</p>",
    ];
    for vertical in [false, true] {
        for ancestor in ancestors {
            for shape in shapes {
                let body = shape.replace("{A}", ancestor);
                let got = placed(&lay(&body.replace("{X}", AT), vertical));
                let flow = placed(&lay(&body.replace("{X}", "display:block"), vertical));
                assert_eq!(got, flow, "{body} vertical={vertical}");
            }
        }
    }
}

/// `body` の位置指定は数えない。
#[test]
fn a_positioned_body_does_not_keep_absolute_boxes_in_the_flow() {
    let pages = lay_with(
        "body{position:relative}",
        "<div style=\"position:absolute;top:200px;left:10px\">うえ</div><p>かき</p>",
        false,
    );
    let at = placed(&pages);
    let y = |c| at.iter().find(|p| p.0 == c).unwrap().2.y;
    assert!(
        y('う') >= MARGIN + 190.0 && y('か') < MARGIN + 50.0,
        "{at:?}"
    );
}

/// 流れから外して置けない区間があれば、要素の全体を流れに置く。
#[test]
fn an_absolute_box_with_a_part_that_cannot_be_moved_stays_whole_in_the_flow() {
    let inside = [
        "<p>あ</p><table><tr><td>い</td></tr></table><p>う</p>",
        "<p>あ</p><div style=\"display:flex\"><div>い</div></div><p>う</p>",
        "<p>あ</p><div style=\"writing-mode:{W}\"><p>い</p></div><p>う</p>",
        "<p>あ</p><p style=\"break-before:page\">い</p><p>う</p>",
        "<table><tr><td>い</td></tr></table><p>あう</p>",
    ];
    for vertical in [false, true] {
        let other = if vertical {
            "horizontal-tb"
        } else {
            "vertical-rl"
        };
        for inside in inside {
            let inside = inside.replace("{W}", other);
            let got = placed(&lay(
                &format!("<div style=\"position:absolute;top:0;left:0\">{inside}</div><p>か</p>"),
                vertical,
            ));
            let flow = placed(&lay(&format!("<div>{inside}</div><p>か</p>"), vertical));
            assert_eq!(got, flow, "{inside} vertical={vertical}");
        }
    }
}

/// 幅の指定が無い箱は中身に縮む。
#[test]
fn an_absolute_box_shrinks_to_its_contents() {
    for vertical in [false, true] {
        let pages = lay(
            "<div style=\"position:absolute;top:0;right:0;background:#eee\">12</div>",
            vertical,
        );
        let glyphs = placed(&pages);
        let right = glyphs.iter().map(|g| g.2.x + g.2.width).fold(0.0, f32::max);
        assert!(
            PAGE_W - MARGIN - right < 15.0,
            "vertical={vertical}: {glyphs:?}"
        );
        let background = pages[0]
            .items()
            .iter()
            .find_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.rect()),
                _ => None,
            })
            .unwrap();
        assert!(
            background.width < 60.0 && background.height < 60.0,
            "{background:?}"
        );
    }
    // 下から置く縦組みの字は、下の端に寄る。
    let pages = lay(
        "<div style=\"position:absolute;bottom:0;left:0\">あい</div>",
        true,
    );
    let bottom = placed(&pages)
        .iter()
        .map(|g| g.2.y + g.2.height)
        .fold(0.0, f32::max);
    assert!(PAGE_H - MARGIN - bottom < 2.0, "{bottom}");
    // `left` と `right` の両方があれば、その間いっぱい。
    let pages = lay(
        "<div style=\"position:absolute;top:0;left:10px;right:10px;background:#eee\">12</div>",
        false,
    );
    let DisplayItem::Rect(r) = &pages[0].items()[0] else {
        panic!("no background");
    };
    assert!((r.rect().width - (PAGE_W - 2.0 * MARGIN - 20.0)).abs() < 0.5);
}

/// 項目の 4 隅が描かれる所。
fn corners(item: &DisplayItem) -> [(f32, f32); 4] {
    let r = item.bounds();
    let m = item.effects().transform.unwrap_or(Transform::identity());
    [
        (0.0, 0.0),
        (r.width, 0.0),
        (0.0, r.height),
        (r.width, r.height),
    ]
    .map(|(x, y)| {
        let p = m.apply((x, y));
        (r.x + p.x, r.y + p.y)
    })
}

fn around(points: impl Iterator<Item = (f32, f32)> + Clone) -> Rect {
    let x0 = points.clone().map(|p| p.0).fold(f32::MAX, f32::min);
    let y0 = points.clone().map(|p| p.1).fold(f32::MAX, f32::min);
    let x1 = points.clone().map(|p| p.0).fold(f32::MIN, f32::max);
    let y1 = points.map(|p| p.1).fold(f32::MIN, f32::max);
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

fn near(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 0.05
        && (a.y - b.y).abs() < 0.05
        && (a.width - b.width).abs() < 0.05
        && (a.height - b.height).abs() < 0.05
}

/// 外の箱の移動は、内側の `transform` を回さずに、描く物の全部を同じだけ動かす。
#[test]
fn an_outer_transform_moves_everything_drawn_by_an_inner_one() {
    let inner = "<a href=\"#x\"><u style=\"background:#ddd\">あい</u></a>";
    let shapes = [
        format!("<div style=\"{{O}}\"><span style=\"display:inline-block;transform:rotate(180deg)\">{inner}</span></div>"),
        format!("<div style=\"position:absolute;top:100px;left:60px;{{O}}\"><p style=\"transform:rotate(90deg);padding:1px;background:#eee\">{inner}</p><img src=\"p.png\"/></div>"),
        format!("<div style=\"position:absolute;top:100px;left:60px;{{O}}\"><p style=\"transform:translate(100px,0);padding:1px\">{inner}</p></div>"),
        format!("<div style=\"position:absolute;top:100px;left:60px;{{O}}\"><p>{inner}</p><img src=\"p.png\"/></div>"),
    ];
    for vertical in [false, true] {
        for shape in &shapes {
            let base = lay(&shape.replace("{O}", ""), vertical);
            let moved = lay(
                &shape.replace("{O}", "transform:translate(100px,0)"),
                vertical,
            );
            let label = format!("{shape} vertical={vertical}");
            let (base, moved) = (&base[0], &moved[0]);
            assert_eq!(base.items().len(), moved.items().len(), "{label}");
            for (a, b) in base.items().iter().zip(moved.items()) {
                for (a_at, b_at) in corners(a).into_iter().zip(corners(b)) {
                    assert!(
                        (a_at.0 + 100.0 - b_at.0).abs() < 0.05 && (a_at.1 - b_at.1).abs() < 0.05,
                        "{label}: {a_at:?} is drawn at {b_at:?}: {a:?}"
                    );
                }
            }
            let glyphs = moved
                .items()
                .iter()
                .filter(|i| matches!(i, DisplayItem::Glyph(_)))
                .flat_map(corners);
            let glyphs: Vec<_> = glyphs.collect();
            let drawn = around(glyphs.iter().copied());
            let range = TextRange::new(CharOffset::new(0), CharOffset::new(2));
            let selected =
                moved.rects_for_range(ChapterRange::new(moved.range().chapter_index(), range));
            let selected = around(
                selected
                    .iter()
                    .flat_map(|r| [(r.x, r.y), (r.x + r.width, r.y + r.height)]),
            );
            assert!(near(selected, drawn), "{label}: {selected:?} {drawn:?}");
            let link = moved.links()[0].rect();
            assert!(near(link, drawn), "{label}: {link:?} {drawn:?}");
        }
    }
}

/// 変形した箱の中のリンクの下線は、1 本にまとめる。
#[test]
fn a_link_underline_in_a_transformed_box_is_one_line() {
    for vertical in [false, true] {
        let pages = lay(
            "<p style=\"transform:rotate(10deg)\"><a href=\"#x\">あいうえお</a></p>",
            vertical,
        );
        let lines = pages[0]
            .items()
            .iter()
            .filter(|i| matches!(i, DisplayItem::Rect(_)))
            .count();
        assert_eq!(lines, 1, "vertical={vertical}");
    }
}

/// 箱の中でも、要素の余白と `::first-line` を見る。
#[test]
fn an_absolute_box_keeps_its_margin_and_first_line() {
    let at = "position:absolute;top:0;left:0";
    let plain = placed(&lay(&format!("<p style=\"{at};margin:0\">あ</p>"), false));
    let moved = placed(&lay(
        &format!("<p style=\"{at};margin:0;margin-left:20px;margin-top:30px\">あ</p>"),
        false,
    ));
    assert!(
        (moved[0].2.x - plain[0].2.x - 20.0).abs() < 0.05,
        "{moved:?}"
    );
    assert!(
        (moved[0].2.y - plain[0].2.y - 30.0).abs() < 0.05,
        "{moved:?}"
    );
    let pages = lay_with(
        "p::first-line{font-weight:bold}",
        &format!("<p style=\"{at}\">あ</p>"),
        false,
    );
    let DisplayItem::Glyph(g) = &pages[0].items()[0] else {
        panic!("no glyph");
    };
    assert_eq!(g.weight().0, 700);
}

/// 縦組みで、`top` と `bottom` で置く箱と、中の余白と背景のある箱。
#[test]
fn a_vertical_absolute_box_is_placed_from_the_top_or_bottom() {
    for (at, from_top) in [("top:40px;left:0", true), ("bottom:40px;left:0", false)] {
        let pages = lay(
            &format!("<div style=\"position:absolute;{at}\"><p style=\"padding:4px;background:#eee\">あい</p></div>"),
            true,
        );
        let background = pages[0]
            .items()
            .iter()
            .find_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.rect()),
                _ => None,
            })
            .unwrap();
        for (_, _, g) in placed(&pages) {
            assert!(
                g.x >= background.x - 0.05
                    && g.y >= background.y - 0.05
                    && g.x + g.width <= background.x + background.width + 0.05
                    && g.y + g.height <= background.y + background.height + 0.05,
                "{g:?} {background:?}"
            );
        }
        let gap = if from_top {
            background.y - MARGIN - 40.0
        } else {
            PAGE_H - MARGIN - 40.0 - background.y - background.height
        };
        assert!(gap.abs() < 0.05, "{at}: {background:?}");
    }
}

/// 段組の箱の `z-index` と `overflow` の切り抜きは、字に当たる。
#[test]
fn a_column_box_gives_its_stacking_and_clip_to_the_characters() {
    let body = format!(
        "<div style=\"column-count:2;position:relative;z-index:3;overflow:hidden\"><p>{}</p></div>",
        "あいうえおかきくけこ".repeat(4)
    );
    for vertical in [false, true] {
        let pages = lay(&body, vertical);
        let glyphs: Vec<_> = pages[0]
            .items()
            .iter()
            .filter(|i| matches!(i, DisplayItem::Glyph(_)))
            .collect();
        assert_eq!(glyphs.len(), 40);
        for g in glyphs {
            assert!(g.effects().clip.is_some(), "vertical={vertical}: {g:?}");
        }
    }
}
