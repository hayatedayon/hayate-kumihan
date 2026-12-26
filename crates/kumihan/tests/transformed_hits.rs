//! `transform` のある字と画像の、範囲の矩形と当たり判定が、描く所と同じであること。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    display::Transform, formats::Format, ChapterRange, CharOffset, Engine, LayoutSettings,
    OpenOptions, Page, Rect, TextRange,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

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
    settings.page_width = 400.0;
    settings.page_height = 600.0;
    settings.margin = Some(30.0);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

/// `rect` を左上を原点にする `transform` で描いた 4 隅を囲む矩形。
fn drawn(rect: Rect, transform: Option<Transform>) -> Rect {
    let m = transform.unwrap_or(Transform::identity());
    let points = [
        (0.0, 0.0),
        (rect.width, 0.0),
        (0.0, rect.height),
        (rect.width, rect.height),
    ]
    .map(|point| {
        let p = m.apply(point);
        (p.x, p.y)
    });
    let (x0, y0) = points
        .iter()
        .fold((f32::MAX, f32::MAX), |a, p| (a.0.min(p.0), a.1.min(p.1)));
    let (x1, y1) = points
        .iter()
        .fold((f32::MIN, f32::MIN), |a, p| (a.0.max(p.0), a.1.max(p.1)));
    Rect::new(rect.x + x0, rect.y + y0, x1 - x0, y1 - y0)
}

fn union(rects: &[Rect]) -> Rect {
    let x0 = rects.iter().map(|r| r.x).fold(f32::MAX, f32::min);
    let y0 = rects.iter().map(|r| r.y).fold(f32::MAX, f32::min);
    let x1 = rects.iter().map(|r| r.x + r.width).fold(f32::MIN, f32::max);
    let y1 = rects
        .iter()
        .map(|r| r.y + r.height)
        .fold(f32::MIN, f32::max);
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

fn near(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 0.05
        && (a.y - b.y).abs() < 0.05
        && (a.width - b.width).abs() < 0.05
        && (a.height - b.height).abs() < 0.05
}

#[test]
fn range_rectangles_are_around_the_drawn_characters() {
    let range = TextRange::new(CharOffset::new(0), CharOffset::new(5));
    for vertical in [false, true] {
        for transform in ["translate(40px,60px)", "rotate(30deg)", "scale(1.5)"] {
            let label = format!("{transform} vertical={vertical}");
            let pages = lay(
                &format!("<p style=\"transform:{transform}\">あいうえお</p>"),
                vertical,
            );
            let glyphs: Vec<Rect> = pages[0]
                .items()
                .iter()
                .filter_map(|item| match item {
                    hayate_kumihan::DisplayItem::Glyph(g) => {
                        Some(drawn(g.cell(), g.effects().transform))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(glyphs.len(), 5);
            let rects = pages[0]
                .rects_for_range(ChapterRange::new(pages[0].range().chapter_index(), range));
            assert!(
                near(union(&rects), union(&glyphs)),
                "{label}: {rects:?} {glyphs:?}"
            );
            for g in &glyphs {
                assert!(
                    rects.iter().any(|r| r.x <= g.x + 0.05
                        && r.y <= g.y + 0.05
                        && r.x + r.width >= g.x + g.width - 0.05
                        && r.y + r.height >= g.y + g.height - 0.05),
                    "{label}: {g:?} is not inside {rects:?}"
                );
            }
        }
    }
}

#[test]
fn a_transformed_image_is_hit_where_it_is_drawn() {
    for vertical in [false, true] {
        let pages = lay(
            "<p><img style=\"transform:translate(100px,100px)\" src=\"p.png\"/></p>",
            vertical,
        );
        let page = &pages[0];
        let image = page.images().next().unwrap();
        let at = drawn(image.rect(), image.effects().transform);
        assert!((at.x - image.rect().x - 100.0).abs() < 0.05, "{at:?}");
        let (inside, before) = ((at.x + 20.0, at.y + 20.0), image.rect());
        assert!(image.contains(inside.0, inside.1), "vertical={vertical}");
        assert!(page.image_at_point(inside.0, inside.1).is_some());
        assert!(
            !image.contains(before.x + 20.0, before.y + 20.0),
            "vertical={vertical}: the place it is not drawn at"
        );
        assert!(page
            .image_at_point(before.x + 20.0, before.y + 20.0)
            .is_none());
    }
}

/// 行の途中の字だけが動くときも、その字の描く所まで矩形に入る。
#[test]
fn range_rectangles_take_in_a_transformed_span_in_a_line() {
    let range = TextRange::new(CharOffset::new(0), CharOffset::new(5));
    for vertical in [false, true] {
        let pages = lay(
            "<p>あい<span style=\"transform:translate(10px,50px)\">う</span>えお</p>",
            vertical,
        );
        let glyphs: Vec<Rect> = pages[0]
            .items()
            .iter()
            .filter_map(|item| match item {
                hayate_kumihan::DisplayItem::Glyph(g) => {
                    Some(drawn(g.cell(), g.effects().transform))
                }
                _ => None,
            })
            .collect();
        let rects =
            pages[0].rects_for_range(ChapterRange::new(pages[0].range().chapter_index(), range));
        assert!(
            near(union(&rects), union(&glyphs)),
            "vertical={vertical}: {rects:?} {glyphs:?}"
        );
    }
}

/// 押した所の字の位置は、描いた所で引く。
#[test]
fn a_caret_is_found_where_the_character_is_drawn() {
    for vertical in [false, true] {
        for transform in ["translate(0,200px)", "rotate(180deg)"] {
            let pages = lay(
                &format!("<p style=\"transform:{transform}\">あいう</p><p>かきく</p>"),
                vertical,
            );
            let page = &pages[0];
            for item in page.items() {
                let hayate_kumihan::DisplayItem::Glyph(g) = item else {
                    continue;
                };
                if g.text_range().start().get() > 2 {
                    continue;
                }
                let m = g.effects().transform.unwrap();
                let cell = g.cell();
                // 字の流れる向きの、前の 1/4 と後ろの 1/4。
                for (part, after) in [(0.25, 0), (0.75, 1)] {
                    let (lx, ly) = if vertical {
                        (cell.width / 2.0, cell.height * part)
                    } else {
                        (cell.width * part, cell.height / 2.0)
                    };
                    let p = m.apply((lx, ly));
                    let got = page.position_at_point(cell.x + p.x, cell.y + p.y).unwrap();
                    assert_eq!(
                        got.char_offset.get(),
                        g.text_range().start().get() + after,
                        "{transform} vertical={vertical} {}",
                        g.source_char()
                    );
                }
            }
        }
    }
}

/// 変形した範囲の矩形は、箱の背景より手前で、字の後ろに入る。
#[test]
fn a_highlight_of_transformed_characters_goes_in_front_of_the_box() {
    for vertical in [false, true] {
        let pages = lay(
            "<div style=\"background:#eee;transform:translate(0,200px)\">あいう</div>",
            vertical,
        );
        let mut page = pages[0].clone();
        let rects = page.highlight_rects(
            ChapterRange::new(
                page.range().chapter_index(),
                TextRange::new(CharOffset::new(1), CharOffset::new(2)),
            ),
            hayate_kumihan::Color::rgb(255, 0, 0),
        );
        page.insert_behind_text(rects);
        let marker = page
            .items()
            .iter()
            .position(|i| {
                matches!(i, hayate_kumihan::DisplayItem::Rect(r)
                    if r.color() == hayate_kumihan::Color::rgb(255, 0, 0))
            })
            .unwrap();
        assert_eq!(marker, 2, "vertical={vertical}");
    }
}
