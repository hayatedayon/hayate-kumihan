//! 章の違う 2 ページを合わせた固定レイアウトの見開きで、点や範囲がそれぞれのページの章で答える。
#![cfg(feature = "epub")]

use hayate_kumihan::{
    display::PageTurn, formats::Format, BookPosition, BookRange, ChapterRange, CharOffset, Color,
    DisplayItem, Engine, GlyphPlacement, Highlight, LayoutSettings, LinkTarget, OpenOptions, Page,
    Rect, TextRange, WritingMode,
};
use std::io::Write;

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
const PAGE_W: f32 = 800.0;
const PAGE_H: f32 = 1200.0;

fn book(vertical: bool, rtl: bool, bodies: [&str; 2]) -> Vec<u8> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let xhtml = |body: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title><meta name="viewport" content="width=800, height=1200"/><style>body{{writing-mode:{mode}}}</style></head><body>{body}</body></html>"#
        )
    };
    let (direction, first, second) = if rtl {
        ("rtl", "right", "left")
    } else {
        ("ltr", "left", "right")
    };
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>t</dc:title><dc:language>ja</dc:language><meta property="rendition:layout">pre-paginated</meta></metadata><manifest><item id="c0" href="c0.xhtml" media-type="application/xhtml+xml"/><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest><spine page-progression-direction="{direction}"><itemref idref="c0" properties="page-spread-{first}"/><itemref idref="c1" properties="page-spread-{second}"/></spine></package>"#
    );
    let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut buf = Vec::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
    for (name, data) in [
        ("META-INF/container.xml", container.to_string()),
        ("content.opf", opf),
        ("c0.xhtml", xhtml(bodies[0])),
        ("c1.xhtml", xhtml(bodies[1])),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    buf
}

fn spread(vertical: bool, rtl: bool) -> Page {
    spread_of(vertical, rtl, ["<p>あいう</p>", "<p>かきく</p>"])
}

fn spread_of(vertical: bool, rtl: bool, bodies: [&str; 2]) -> Page {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.writing_mode = Some(if vertical {
        WritingMode::Vertical
    } else {
        WritingMode::Horizontal
    });
    let bytes = book(vertical, rtl, bodies);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let spreads =
        hayate_kumihan::fixed_layout::fixed_layout_spreads(&book, 2.0 * PAGE_W, PAGE_H, false);
    assert_eq!(spreads.len(), 1, "{vertical} {rtl}");
    let mut session = engine.session(book).unwrap();
    session
        .fixed_layout_spread_page_typeset(&spreads[0], 2.0 * PAGE_W, PAGE_H, &settings)
        .unwrap()
        .page
}

fn glyph(page: &Page, c: char) -> &GlyphPlacement {
    page.items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) if g.source_char() == c => Some(g),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{c} is drawn"))
}

fn center(r: Rect) -> (f32, f32) {
    (r.x + r.width / 2.0, r.y + r.height / 2.0)
}

fn at(chapter: usize, offset: usize) -> BookPosition {
    BookPosition::new(chapter, CharOffset::new(offset))
}

fn chars(chapter: usize, from: usize, to: usize) -> ChapterRange {
    ChapterRange::new(
        chapter,
        TextRange::new(CharOffset::new(from), CharOffset::new(to)),
    )
}

/// 本文は段落 1 つなので、章の平文の 0 字目から。
const TEXT: [(usize, [char; 3]); 2] = [(0, ['あ', 'い', 'う']), (1, ['か', 'き', 'く'])];

/// （縦組みか, 右開きか）。縦組みの本は、いつも右開きで見開きにする。
const WAYS: [(bool, bool); 3] = [(true, true), (false, false), (false, true)];

#[test]
fn a_point_answers_in_the_chapter_of_its_page() {
    for (vertical, rtl) in WAYS {
        let page = spread(vertical, rtl);
        for (chapter, text) in TEXT {
            for (offset, c) in text.into_iter().enumerate() {
                let g = glyph(&page, c);
                assert_eq!(page.chapter_of(g), chapter);
                let (x, y) = center(g.cell());
                // 字の前半の点は、その字の前の位置。
                let (x, y) = if vertical {
                    (x, y - g.cell().height / 4.0)
                } else {
                    (x - g.cell().width / 4.0, y)
                };
                assert_eq!(
                    page.position_at_point(x, y),
                    Some(at(chapter, offset)),
                    "{c} {vertical} {rtl}"
                );
                assert_eq!(
                    page.char_at_point(x, y),
                    Some(chars(chapter, offset, offset + 1))
                );
                let line = page.line_of(at(chapter, offset)).expect("行");
                assert_eq!(line.range().chapter_index(), chapter);
                assert!(line.rect().contains(center(g.cell())));
                let caret = page.caret_rect(at(chapter, offset)).expect("キャレット");
                assert_eq!(
                    page.position_at_point(center(caret).0, center(caret).1),
                    Some(at(chapter, offset))
                );
            }
        }
    }
}

#[test]
fn a_range_covers_only_the_page_of_its_chapter() {
    for (vertical, rtl) in WAYS {
        let page = spread(vertical, rtl);
        for (chapter, text) in TEXT {
            let rects = page.rects_for_range(chars(chapter, 1, 2));
            assert_eq!(rects, [glyph(&page, text[1]).cell()], "{vertical} {rtl}");
        }
        let across = BookRange::new(at(0, 2), at(1, 1));
        let mut rects = page.rects_for_range(across);
        rects.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut expected = [glyph(&page, 'う').cell(), glyph(&page, 'か').cell()];
        expected.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(rects, expected, "{vertical} {rtl}");
        assert!(page.rects_for_range(chars(2, 0, 3)).is_empty());
        assert!(page.caret_rect(at(2, 0)).is_none());
    }
}

#[test]
fn a_highlight_goes_to_the_page_of_its_chapter() {
    let yellow = Color::rgb(255, 230, 0);
    for (vertical, rtl) in WAYS {
        for (chapter, text) in TEXT {
            let mut page = spread(vertical, rtl);
            page.apply_highlights(&[Highlight::new(chars(chapter, 0, 1), yellow)]);
            let added: Vec<Rect> = page
                .items()
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Rect(r) if r.color() == yellow => Some(r.rect()),
                    _ => None,
                })
                .collect();
            assert_eq!(added, [glyph(&page, text[0]).cell()], "{vertical} {rtl}");
        }
    }
}

#[test]
fn a_glyph_without_decoration_has_empty_effects_on_a_mixed_spread() {
    for (vertical, rtl) in WAYS {
        let page = spread(vertical, rtl);
        for (chapter, text) in TEXT {
            for c in text {
                let g = glyph(&page, c);
                assert!(g.effects().is_empty(), "{c} {vertical} {rtl}");
                assert_eq!(page.chapter_of(g), chapter);
            }
        }
    }
}

/// 左右のページの `alttext` の式は、同じ番号の字を持っていても、別の式として扱う。
#[test]
fn formulas_of_the_same_offsets_stay_on_their_own_pages() {
    let formula = r#"<p><math alttext="x+y"><mi>x</mi><mo>+</mo><mi>y</mi></math></p>"#;
    let yellow = Color::rgb(255, 230, 0);
    for (vertical, rtl) in WAYS {
        let mut page = spread_of(vertical, rtl, [formula, formula]);
        let parts: Vec<(usize, Rect, Rect)> = [0, 1]
            .into_iter()
            .map(|chapter| {
                let cells: Vec<Rect> = page
                    .items()
                    .iter()
                    .filter_map(|item| match item {
                        DisplayItem::Glyph(g) if page.chapter_of(g) == chapter => Some(g.cell()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(cells.len(), 3, "{vertical} {rtl}");
                let left = cells.iter().map(|r| r.x).fold(f32::MAX, f32::min);
                let top = cells.iter().map(|r| r.y).fold(f32::MAX, f32::min);
                let right = cells.iter().map(|r| r.right()).fold(f32::MIN, f32::max);
                let bottom = cells.iter().map(|r| r.bottom()).fold(f32::MIN, f32::max);
                let all = Rect::new(left, top, right - left, bottom - top);
                (chapter, all, cells[2])
            })
            .collect();
        for &(chapter, all, last) in &parts {
            let whole = chars(chapter, 0, 3);
            assert_eq!(page.rects_for_range(whole), [all], "{vertical} {rtl}");
            let (x, y) = center(last);
            assert_eq!(page.char_at_point(x, y), Some(whole), "{vertical} {rtl}");
            // 式の前半の点は式の前、後半の点は式の後ろ。反対側のページの式は数えない。
            let (mx, my) = center(all);
            let ends = if vertical {
                [(mx, all.y + 1.0), (mx, all.bottom() - 1.0)]
            } else {
                [(all.x + 1.0, my), (all.right() - 1.0, my)]
            };
            for ((px, py), offset) in ends.into_iter().zip([0, 3]) {
                assert_eq!(
                    page.position_at_point(px, py),
                    Some(at(chapter, offset)),
                    "{vertical} {rtl}"
                );
            }
            for offset in [0, 3] {
                let caret = page.caret_rect(at(chapter, offset)).expect("キャレット");
                let (cx, cy) = center(caret);
                assert!(
                    cx >= all.x - 2.0
                        && cx <= all.right() + 2.0
                        && cy >= all.y - 2.0
                        && cy <= all.bottom() + 2.0
                        && caret.width <= all.width * 2.0 + 2.0
                        && caret.height <= all.height * 2.0 + 2.0,
                    "{caret:?} {all:?} {vertical} {rtl}"
                );
            }
        }
        for &(chapter, ..) in &parts {
            page.apply_highlights(&[Highlight::new(chars(chapter, 0, 3), yellow)]);
        }
        let added: Vec<Rect> = page
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Rect(r) if r.color() == yellow => Some(r.rect()),
                _ => None,
            })
            .collect();
        assert_eq!(added.len(), 2, "{added:?} {vertical} {rtl}");
        for &(_, all, _) in &parts {
            assert!(added.contains(&all), "{added:?} {all:?} {vertical} {rtl}");
        }
    }
}

/// 回したページの見開きでも、範囲の矩形と点の答えは、それぞれのページの章のまま回る。
#[test]
fn a_turned_spread_answers_as_before_it_was_turned() {
    let mut page = spread(false, false);
    let ranges = |page: &Page| -> Vec<Vec<Rect>> {
        (0..2)
            .map(|chapter| {
                let at = |offset| BookPosition::new(chapter, CharOffset::new(offset));
                page.rects_for_range(BookRange::new(at(0), at(3)))
            })
            .collect()
    };
    let before = ranges(&page);
    assert!(before.iter().all(|rects| rects.len() == 1), "{before:?}");
    let height = page.height();
    page.turn_for_tests(PageTurn::Right).unwrap();
    let after = ranges(&page);
    for (chapter, (before, after)) in before.iter().zip(&after).enumerate() {
        let turned: Vec<Rect> = before
            .iter()
            .map(|r| Rect::new(height - r.y - r.height, r.x, r.height, r.width))
            .collect();
        assert_eq!(after, &turned, "章 {chapter}");
        let r = after[0];
        let at = page
            .position_at_point(r.x + r.width / 2.0, r.y + r.height / 6.0)
            .unwrap();
        assert_eq!(at.chapter_index, chapter, "章 {chapter}");
        // キャレットは、回した行を横切る線になって、その章の矩形の上に立つ。
        let caret = page
            .caret_rect(BookPosition::new(chapter, CharOffset::new(1)))
            .unwrap();
        assert!(
            caret.height == 0.0 && caret.width > 0.0,
            "章 {chapter} {caret:?}"
        );
        assert!(
            caret.y > r.y && caret.y < r.y + r.height && (caret.x - r.x).abs() < r.width,
            "章 {chapter} {caret:?} {r:?}"
        );
    }
}

#[test]
fn a_reading_gives_no_link_of_the_other_page() {
    // 2 ページの先頭の字は、章の中の位置が同じ。
    let page = spread_of(
        false,
        false,
        [
            r#"<p><a href="http://example.com/a">あ</a>い</p>"#,
            r#"<p><ruby>か<rt>き</rt></ruby><a href="http://example.com/b"><ruby>く<rt>け</rt></ruby></a></p>"#,
        ],
    );
    let link_on = |c| {
        let (x, y) = center(glyph(&page, c).cell());
        page.link_at_point(x, y).map(|link| match link.target() {
            LinkTarget::External { href } => href.as_str(),
            other => panic!("外への link: {other:?}"),
        })
    };
    assert_eq!(link_on('あ'), Some("http://example.com/a"));
    assert_eq!(link_on('き'), None);
    assert_eq!(link_on('け'), Some("http://example.com/b"));
}

#[test]
fn a_mixed_spread_tells_the_range_of_each_of_its_pages() {
    for (vertical, rtl) in WAYS {
        let page = spread(vertical, rtl);
        assert!(page.range().is_empty(), "{vertical} {rtl}");
        let mut ranges = page.ranges();
        ranges.sort_by_key(|r| r.chapter_index());
        assert_eq!(ranges, [chars(0, 0, 3), chars(1, 0, 3)], "{vertical} {rtl}");
        for (chapter, text) in TEXT {
            for c in text {
                assert_eq!(page.range_of(glyph(&page, c)), chars(chapter, 0, 3));
            }
        }
    }
}
