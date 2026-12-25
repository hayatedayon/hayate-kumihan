//! ページの上の点と本文の位置が、行き来できること。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::{GlyphRole, Transform},
    formats::Format,
    Book, BookPosition, BookRange, Chapter, ChapterRange, CharOffset, Color, DisplayItem, Engine,
    GlyphPlacement, LayoutSettings, OpenOptions, Page, TextRange,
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
    let head = format!(
        "<style>html{{writing-mode:{mode}}} em{{text-emphasis:filled dot;font-style:normal}}</style>"
    );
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
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

fn glyphs(page: &Page) -> impl Iterator<Item = &GlyphPlacement> {
    page.items().iter().filter_map(|item| match item {
        DisplayItem::Glyph(glyph) => Some(glyph),
        _ => None,
    })
}

fn center(g: &GlyphPlacement) -> (f32, f32) {
    let cell = g.cell();
    (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0)
}

const BODY: &str = "<p>本文の<ruby>漢字<rt>かんじ</rt></ruby>と<em>傍点</em>。</p>\
     <ul><li>項目</li></ul>";

#[test]
fn a_point_on_a_glyph_gives_its_character_and_the_caret_beside_it() {
    for vertical in [false, true] {
        let page = &lay(BODY, vertical)[0];
        let (mut base, mut annotations) = (0, 0);
        for g in glyphs(page) {
            let cell = g.cell();
            if cell.width <= 0.0 || cell.height <= 0.0 {
                continue;
            }
            let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
            let found = page.char_at_point(x, y);
            if g.role() == GlyphRole::Base {
                assert_eq!(
                    found,
                    Some(ChapterRange::new(0, g.text_range())),
                    "{} vertical={vertical}",
                    g.source_char()
                );
                let (qx, qy) = if vertical {
                    (x, cell.y + cell.height / 4.0)
                } else {
                    (cell.x + cell.width / 4.0, y)
                };
                assert_eq!(
                    page.position_at_point(qx, qy),
                    Some(BookPosition::new(0, g.text_range().start()))
                );
                base += 1;
            } else {
                // ルビの読み、傍点の印、箇条書きの印は本文の字ではない。
                assert_eq!(found, None, "{} vertical={vertical}", g.source_char());
                annotations += 1;
            }
        }
        assert!(base >= 10, "{base}");
        assert!(annotations >= 5, "{annotations}");
        // 余白には字が無い。挿入位置は、いちばん近い字から決まる。
        assert_eq!(page.char_at_point(1.0, 1.0), None);
        assert!(page.position_at_point(1.0, 1.0).is_some());
        assert_eq!(page.char_at_point(f32::NAN, f32::NAN), None);
    }
}

#[test]
fn a_range_of_another_chapter_covers_nothing_on_the_page() {
    let page = &lay(BODY, false)[0];
    let range = TextRange::new(CharOffset::new(0), CharOffset::new(2));
    let color = Color::rgb(255, 255, 0);
    assert!(!page.rects_for_range(ChapterRange::new(0, range)).is_empty());
    assert!(!page
        .highlight_rects(ChapterRange::new(0, range), color)
        .is_empty());
    assert!(page.rects_for_range(ChapterRange::new(1, range)).is_empty());
    assert!(page
        .highlight_rects(ChapterRange::new(1, range), color)
        .is_empty());
}

#[test]
fn a_ligature_covers_all_its_characters() {
    let page = &lay("<p>office affix fi fl</p>", false)[0];
    let mut ligatures = 0;
    for g in glyphs(page) {
        if g.text_range().len() < 2 {
            continue;
        }
        let cell = g.cell();
        for part in [0.1, 0.9] {
            assert_eq!(
                page.char_at_point(cell.x + cell.width * part, cell.y + cell.height / 2.0),
                Some(ChapterRange::new(0, g.text_range()))
            );
        }
        ligatures += 1;
    }
    assert!(ligatures > 0, "the test font makes no ligature");
}

#[test]
fn a_glyph_of_a_turned_box_is_found_where_it_is_drawn() {
    for turn in [90.0f32, 180.0, 30.0] {
        let page = &lay(
            &format!(
                "<div style=\"transform:rotate({turn}deg);width:200px;height:60px;margin:100px\">\
                 <p>回る箱の字</p></div>"
            ),
            false,
        )[0];
        let mut seen = 0;
        for g in glyphs(page) {
            let Some(Transform([a, b, c, d, e, f])) = g.effects().transform else {
                continue;
            };
            let cell = g.cell();
            // マスの中の点を、描かれる所へ移す。行列は字のマスの左上が原点。
            let (lx, ly) = (cell.width / 2.0, cell.height / 2.0);
            let (x, y) = (cell.x + a * lx + c * ly + e, cell.y + b * lx + d * ly + f);
            assert_eq!(
                page.char_at_point(x, y),
                Some(ChapterRange::new(0, g.text_range())),
                "{turn} {}",
                g.source_char()
            );
            seen += 1;
        }
        assert_eq!(seen, 5, "{turn}");
    }
}

#[test]
fn a_range_over_two_chapters_covers_each_page_and_gives_the_whole_text() {
    let mut first = Chapter::default();
    first.linear = true;
    first.xhtml = "<html><body><p>あいうえお</p></body></html>".to_string();
    let mut second = Chapter::default();
    second.linear = true;
    second.xhtml = "<html><body><p>かきくけこ</p></body></html>".to_string();
    let mut book = Book::default();
    book.chapters.push(first);
    book.chapters.push(second);
    let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
    let range = BookRange::new(at(0, 3), at(1, 2));
    assert_eq!(book.text_in(range), "えおかき");
    let engine = Engine::builder().system_fonts(false).build();
    let mut engine = engine;
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let chars = |page: &Page| {
        let rects = page.rects_for_range(range);
        glyphs(page)
            .filter(|g| {
                let (x, y) = center(g);
                rects
                    .iter()
                    .any(|r| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height)
            })
            .map(GlyphPlacement::source_char)
            .collect::<String>()
    };
    assert_eq!(pages.iter().map(chars).collect::<String>(), "えおかき");
}

#[test]
fn text_hidden_with_visibility_cannot_be_pointed_at() {
    for vertical in [false, true] {
        let page = &lay(
            "<p>見える<span style=\"visibility:hidden\">隠れた字</span>字</p>",
            vertical,
        )[0];
        let hidden = TextRange::new(CharOffset::new(3), CharOffset::new(7));
        let mut seen = 0;
        for g in glyphs(page).filter(|g| "隠れた".contains(g.source_char())) {
            let (x, y) = center(g);
            assert_eq!(page.char_at_point(x, y), None, "{}", g.source_char());
            let at = page.position_at_point(x, y).unwrap().char_offset;
            assert!(
                at.get() <= hidden.start().get() || at.get() >= hidden.end().get(),
                "{at:?}"
            );
            seen += 1;
        }
        assert_eq!(seen, 3, "the hidden glyphs keep their places");
        let range = ChapterRange::new(0, hidden);
        assert!(page.rects_for_range(range).is_empty());
        assert!(page
            .highlight_rects(range, Color::rgb(255, 255, 0))
            .is_empty());
    }
}

#[test]
fn text_that_is_only_transparent_can_still_be_pointed_at() {
    let page = &lay("<p><span style=\"opacity:0\">透明</span></p>", false)[0];
    for g in glyphs(page) {
        let (x, y) = center(g);
        assert_eq!(
            page.char_at_point(x, y),
            Some(ChapterRange::new(0, g.text_range()))
        );
    }
}

#[test]
fn the_two_point_lookups_choose_the_same_box_where_boxes_overlap() {
    let page = &lay(
        "<div style=\"position:relative\">\
         <p style=\"position:absolute;top:0;left:0\">下の字</p>\
         <p style=\"position:absolute;top:0;left:0\">上の字</p></div>",
        false,
    )[0];
    for g in glyphs(page) {
        let (x, y) = center(g);
        let found = page.char_at_point(x, y).unwrap();
        let at = page.position_at_point(x, y).unwrap();
        assert!(at >= found.start() && at <= found.end(), "{at:?} {found:?}");
    }
}
