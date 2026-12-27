//! ページを丸ごと回す `Page::turn_for_tests`：戻すと元になり、当たりの判定と矩形が一緒に回る。

use hayate_kumihan::display::FlowDirection;
use hayate_kumihan::{
    Book, BookPosition, CharOffset, DisplayItem, Engine, GlyphOrientation, LayoutSettings, Page,
    PageFlow, PageTurn, Rect, TextRange,
};

fn page() -> Page {
    laid_out(
        "<html><head><style>\
         body { margin: 0 } \
         .box { background: linear-gradient(30deg, red, blue); border-radius: 12px 0 4px 2px; \
                box-shadow: 5px 3px 2px #222; clip-path: polygon(0 0, 100% 4px, 12px 100%); \
                border-left: 6px solid #0a0; padding: 4px; width: 200px } \
         .spin { transform: translate(7px, 3px) rotate(9deg) scale(0.9, 1.1); \
                 text-shadow: 3px 2px 1px red } \
         </style></head><body>\
         <p class=\"box\">The quick brown fox jumps over <a href=\"#a\">the lazy dog</a> twice.</p>\
         <p class=\"spin\"><ruby>漢字<rt>かんじ</rt></ruby>の本文、abc אבג def。</p>\
         </body></html>",
    )
}

/// 立てた和字だけの縦のページ。空行と、`transform` のある段落もある。
fn vertical_page() -> Page {
    laid_out(
        "<html><head><style>\
         html { writing-mode: vertical-rl } body { margin: 0 } \
         .box { background: linear-gradient(30deg, red, blue); border-radius: 12px 0 4px 2px; \
                box-shadow: 5px 3px 2px #222; padding: 4px } \
         .spin { transform: translate(7px, 3px) rotate(9deg) scale(0.9, 1.1); \
                 text-shadow: 3px 2px 1px red } \
         </style></head><body>\
         <p class=\"box\"><a href=\"#a\">漢字</a>の本文が続いて、行が折り返すまで書く。</p>\
         <p>一<br/><br/>二</p>\
         <p class=\"spin\"><ruby>漢字<rt>かんじ</rt></ruby>の本文。</p>\
         </body></html>",
    )
}

fn laid_out(html: &str) -> Page {
    let book = Book::from_html(html, "t").unwrap();
    let mut settings = LayoutSettings::default();
    settings.page_width = 320.0;
    settings.page_height = 240.0;
    settings.margin = Some(14.0);
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 数のわずかな違いを除いて、同じ文字列か。
fn assert_same(left: &str, right: &str) {
    let parts = |s: &str| {
        let mut out: Vec<(String, Option<f64>)> = Vec::new();
        let mut rest = s;
        while !rest.is_empty() {
            let at = rest
                .find(|c: char| c.is_ascii_digit() || c == '-')
                .unwrap_or(rest.len());
            let (text, tail) = rest.split_at(at);
            let end = tail
                .find(|c: char| !(c.is_ascii_digit() || "-.e".contains(c)))
                .unwrap_or(tail.len());
            let (number, tail) = tail.split_at(end);
            out.push((text.to_string(), number.parse().ok()));
            rest = tail;
        }
        out
    };
    let (a, b) = (parts(left), parts(right));
    assert_eq!(a.len(), b.len(), "{left}\n{right}");
    for (a, b) in a.iter().zip(&b) {
        assert_eq!(a.0, b.0, "{left}\n{right}");
        match (a.1, b.1) {
            (Some(x), Some(y)) => assert!((x - y).abs() < 1e-3, "{x} {y}\n{left}\n{right}"),
            (x, y) => assert_eq!(x, y),
        }
    }
}

fn turned(page: &Page, turns: &[PageTurn]) -> Page {
    let mut page = page.clone();
    for &turn in turns {
        page.turn_for_tests(turn).unwrap();
    }
    page
}

#[test]
fn turning_back_gives_the_same_page() {
    use PageTurn::{Left, Mirror, Right};
    let original = page();
    for turns in [
        &[Right, Left][..],
        &[Left, Right],
        &[Right, Left, Right, Left],
    ] {
        let back = turned(&original, turns);
        assert_same(&format!("{original:?}"), &format!("{back:?}"));
        assert_eq!(back.content_rect().width, original.content_rect().width);
        assert_eq!(back.flow(), PageFlow::HORIZONTAL);
    }
    let original = vertical_page();
    for turns in [
        &[Right, Left][..],
        &[Left, Right],
        &[Mirror, Mirror],
        &[Mirror, Right, Left, Mirror],
    ] {
        let back = turned(&original, turns);
        assert_same(&format!("{original:?}"), &format!("{back:?}"));
        assert_eq!(back.flow(), PageFlow::VERTICAL_RL);
        for (a, b) in original.lines().iter().zip(back.lines()) {
            assert_eq!(a.inline_direction(), b.inline_direction());
        }
    }
}

#[test]
fn rows_of_a_turned_vertical_page_say_which_way_they_run() {
    let original = vertical_page();
    for (turn, direction) in [
        (PageTurn::Right, FlowDirection::RightToLeft),
        (PageTurn::Left, FlowDirection::LeftToRight),
    ] {
        let page = turned(&original, &[turn]);
        assert_eq!(page.flow().inline(), direction, "{turn:?}");
        for line in page.lines() {
            assert_eq!(line.inline_direction(), direction, "{turn:?}");
        }
    }
}

#[test]
fn a_page_that_cannot_be_turned_is_left_alone() {
    let original = turned(&page(), &[PageTurn::Right]);
    let mut again = original.clone();
    assert!(again.turn_for_tests(PageTurn::Right).is_err());
    assert_eq!(format!("{original:?}"), format!("{again:?}"));
    let mut across = page();
    assert!(across.turn_for_tests(PageTurn::Mirror).is_err());
    let mut pictured = laid_out(
        "<html><body><p>あ<img src=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAAAAACMmsGiAAAAC0lEQVR4nGNgwAQAABQAAX3+Hu4AAAAASUVORK5CYII=\" \
         alt=\"\"/></p></body></html>",
    );
    assert!(pictured
        .items()
        .iter()
        .any(|i| matches!(i, DisplayItem::Image(_))));
    assert!(pictured.turn_for_tests(PageTurn::Right).is_err());
}

#[test]
fn turning_keeps_shared_decorations_shared() {
    let original = laid_out(
        "<html><head><style>p { text-shadow: 3px 2px 1px red }</style></head>\
         <body><p>Waving illusions</p></body></html>",
    );
    let distinct = |page: &Page| {
        let mut seen: Vec<*const _> = page
            .items()
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(std::ptr::from_ref(g.effects())),
                _ => None,
            })
            .collect();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    };
    let turned = turned(&original, &[PageTurn::Right]);
    assert_eq!(distinct(&turned), distinct(&original));
    assert_eq!(distinct(&turned), 1);
}

#[test]
fn a_turned_page_says_which_way_it_runs() {
    let original = page();
    let right = turned(&original, &[PageTurn::Right]);
    assert_eq!(right.flow(), PageFlow::VERTICAL_RL);
    assert_eq!(
        turned(&right, &[PageTurn::Mirror]).flow(),
        PageFlow::VERTICAL_LR
    );
    let left = turned(&original, &[PageTurn::Left]);
    assert_eq!(left.flow(), PageFlow::SIDEWAYS_LR);
    assert_eq!((left.width(), left.height()), (240.0, 320.0));
    for (page, orientation, direction) in [
        (
            &right,
            GlyphOrientation::TurnedRight,
            FlowDirection::TopToBottom,
        ),
        (
            &left,
            GlyphOrientation::TurnedLeft,
            FlowDirection::BottomToTop,
        ),
    ] {
        assert!(!page.lines().is_empty());
        for line in page.lines() {
            assert_eq!(line.inline_direction(), direction);
        }
        for item in page.items() {
            if let DisplayItem::Glyph(g) = item {
                assert_eq!(g.orientation(), orientation);
            }
        }
    }
    for flow in [
        PageFlow::HORIZONTAL,
        PageFlow::VERTICAL_RL,
        PageFlow::VERTICAL_LR,
        PageFlow::SIDEWAYS_LR,
    ] {
        assert_eq!(Page::new(10.0, 20.0).with_flow(flow).flow(), flow);
    }
}

/// 回す前の点が、回した後に来る所。
fn moved(turn: PageTurn, (x, y): (f32, f32), page: &Page) -> (f32, f32) {
    match turn {
        PageTurn::Right => (page.height() - y, x),
        PageTurn::Left => (y, page.width() - x),
        _ => (page.width() - x, y),
    }
}

fn moved_rect(turn: PageTurn, r: Rect, page: &Page) -> Rect {
    let a = moved(turn, (r.x, r.y), page);
    let b = moved(turn, (r.x + r.width, r.y + r.height), page);
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

fn assert_rect(a: Rect, b: Rect, what: &str) {
    for (x, y) in [
        (a.x, b.x),
        (a.y, b.y),
        (a.width, b.width),
        (a.height, b.height),
    ] {
        assert!((x - y).abs() < 2e-2, "{what}: {a:?} {b:?}");
    }
}

#[test]
fn pointing_selecting_and_painting_turn_with_the_page() {
    use PageTurn::{Left, Mirror, Right};
    for (original, turns) in [
        (page(), &[Right, Left][..]),
        (vertical_page(), &[Right, Left, Mirror]),
    ] {
        for &turn in turns {
            assert_turns_with_the_page(&original, turn);
        }
    }
}

fn assert_turns_with_the_page(original: &Page, turn: PageTurn) {
    let turned = turned(original, &[turn]);
    for (before, after) in original.items().iter().zip(turned.items()) {
        assert_rect(
            moved_rect(turn, before.paint_bounds(), original),
            after.paint_bounds(),
            "paint bounds",
        );
        let DisplayItem::Glyph(g) = before else {
            continue;
        };
        let cell = g.cell();
        // 幅の無い字の点は、隣の字の端の上になる。
        if cell.width == 0.0 {
            continue;
        }
        // 合字の部分の境（字のマスの 1/4 など）の上の点はどちらとも取れるので、少しずらす。
        for (fx, fy) in [(0.26, 0.3), (0.74, 0.3), (0.26, 0.7), (0.74, 0.7)] {
            let point = (cell.x + cell.width * fx, cell.y + cell.height * fy);
            let there = moved(turn, point, original);
            assert_eq!(
                original.position_at_point(point.0, point.1),
                turned.position_at_point(there.0, there.1),
                "{turn:?} {:?} {point:?}",
                g.source_char()
            );
            assert_eq!(
                original.char_at_point(point.0, point.1),
                turned.char_at_point(there.0, there.1),
                "{turn:?} {point:?}"
            );
        }
    }
    for offset in 0..=original.range().range().end().get() {
        let at = BookPosition::new(0, CharOffset::new(offset));
        let (a, b) = (original.caret_rect(at), turned.caret_rect(at));
        assert_eq!(a.is_some(), b.is_some(), "{offset}");
        if let (Some(a), Some(b)) = (a, b) {
            assert_rect(moved_rect(turn, a, original), b, "caret");
        }
    }
    for (start, end) in [(0, 200), (4, 30), (60, 70)] {
        let range = hayate_kumihan::ChapterRange::new(
            0,
            TextRange::new(CharOffset::new(start), CharOffset::new(end)),
        );
        let (a, b) = (
            original.rects_for_range(range),
            turned.rects_for_range(range),
        );
        assert_eq!(a.len(), b.len(), "{turn:?} {start}..{end}: {a:?} {b:?}");
        for (a, b) in a.into_iter().zip(b) {
            assert_rect(moved_rect(turn, a, original), b, "selection");
        }
    }
    for (a, b) in original.links().iter().zip(turned.links()) {
        assert_rect(moved_rect(turn, a.rect(), original), b.rect(), "link");
    }
}

/// 合字の中の境の表を持つ字体。"fi" は前進幅の 2/3 で、"ffi" は 3 つに分かれる。
const LIGATURES: &[u8] = include_bytes!("fonts/HayateTestLigatures.ttf");

fn ligature_page() -> Page {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(LIGATURES).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 320.0;
    settings.page_height = 240.0;
    settings.margin = Some(14.0);
    let book = Book::from_html(
        "<html><body><p>afia ffi \u{644}\u{64e}\u{627}</p></body></html>",
        "t",
    )
    .unwrap();
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0)
}

#[test]
fn the_letters_of_a_ligature_turn_with_the_page() {
    let original = ligature_page();
    let end = original.range().range().end().get();
    for turn in [PageTurn::Right, PageTurn::Left] {
        assert_turns_with_the_page(&original, turn);
        let turned = turned(&original, &[turn]);
        // 合字の中の 1 字ずつの矩形と、点が指す字も一緒に回る。
        for start in 0..end {
            let range = hayate_kumihan::ChapterRange::new(
                0,
                TextRange::new(CharOffset::new(start), CharOffset::new(start + 1)),
            );
            let (a, b) = (
                original.rects_for_range(range),
                turned.rects_for_range(range),
            );
            assert_eq!(a.len(), b.len(), "{turn:?} {start}: {a:?} {b:?}");
            for (a, b) in a.into_iter().zip(b) {
                assert_rect(moved_rect(turn, a, &original), b, "letter");
            }
        }
        let line = &original.lines()[0];
        for step in 0..400 {
            let point = (
                // 部分の境の上の点はどちらとも取れるので、半端な所を指す。
                line.rect().x + 0.137 + step as f32 * 0.5,
                line.rect().y + line.rect().height / 2.0,
            );
            let there = moved(turn, point, &original);
            assert_eq!(
                original.char_at_point(point.0, point.1),
                turned.char_at_point(there.0, there.1),
                "{turn:?} {point:?}"
            );
            assert_eq!(
                original.position_at_point(point.0, point.1),
                turned.position_at_point(there.0, there.1),
                "{turn:?} {point:?}"
            );
        }
    }
}

#[test]
fn a_blank_line_of_kept_newlines_turns_with_the_page() {
    let original = laid_out(
        "<html><head><style>body { margin: 0 } p { white-space: pre-wrap }</style></head>\
         <body><p>あい\n\nうえ</p></body></html>",
    );
    for turn in [PageTurn::Right, PageTurn::Left] {
        assert_turns_with_the_page(&original, turn);
        let turned = turned(&original, &[turn]);
        for (a, b) in original.lines().iter().zip(turned.lines()) {
            for offset in 0..=original.range().range().end().get() {
                let at = BookPosition::new(0, CharOffset::new(offset));
                let (from, to) = (original.caret_rect_on(a, at), turned.caret_rect_on(b, at));
                assert_eq!(from.is_some(), to.is_some(), "{offset}");
                if let (Some(from), Some(to)) = (from, to) {
                    assert_rect(moved_rect(turn, from, &original), to, "caret on a line");
                }
            }
        }
    }
}

/// 色の層を持つ字体。
const COLOR_LAYERS: &[u8] = include_bytes!("fonts/HayateTestColorLayers.ttf");

#[test]
fn the_painting_steps_of_a_glyph_turn_with_the_page() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(COLOR_LAYERS).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 320.0;
    settings.page_height = 240.0;
    let book = Book::from_html("<html><body><p>\u{1f600}\u{1f600}</p></body></html>", "t").unwrap();
    let original = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    for turn in [PageTurn::Right, PageTurn::Left] {
        let turned = turned(&original, &[turn]);
        let mut seen = 0;
        for (before, after) in original.items().iter().zip(turned.items()) {
            let (DisplayItem::Glyph(a), DisplayItem::Glyph(b)) = (before, after) else {
                continue;
            };
            let Some(paint) = engine.fonts().glyph_paint(a).unwrap() else {
                continue;
            };
            let (from, to) = (a.paint_transform(&paint).0, b.paint_transform(&paint).0);
            let apply = |m: [f32; 6], (x, y): (f32, f32)| {
                (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
            };
            for point in [(0.0, 0.0), (1.0, 0.0), (0.0, -1.0)] {
                let expected = moved(turn, apply(from, point), &original);
                let found = apply(to, point);
                assert!(
                    (expected.0 - found.0).abs() < 0.01 && (expected.1 - found.1).abs() < 0.01,
                    "{turn:?} {point:?}: {expected:?} {found:?}"
                );
            }
            seen += 1;
        }
        assert_eq!(seen, 2, "{turn:?}");
    }
}

/// `alttext` のある式。高い式は行を広げる。
fn formula_page() -> Page {
    let terms = "<mn>1</mn><mo>+</mo>".repeat(30);
    laid_out(&format!(
        "<html><head><style>body {{ margin: 0 }}</style></head><body>\
         <p>前<math alttext=\"x\"><msubsup><mi>x</mi><mn>1</mn><mn>2</mn></msubsup>\
         <mo>+</mo><mfrac><mn>3</mn><mn>4</mn></mfrac></math>後ろの本文。</p>\
         <p>長<math alttext=\"sum\">{terms}<mn>2</mn></math>い式。</p></body></html>"
    ))
}

#[test]
fn a_formula_with_its_alternative_text_turns_with_the_page() {
    let original = formula_page();
    let end = original.range().range().end().get();
    for turn in [PageTurn::Right, PageTurn::Left] {
        assert_turns_with_the_page(&original, turn);
        let turned = turned(&original, &[turn]);
        for start in 0..end {
            for last in [start + 1, end] {
                let range = hayate_kumihan::ChapterRange::new(
                    0,
                    TextRange::new(CharOffset::new(start), CharOffset::new(last)),
                );
                let (a, b) = (
                    original.rects_for_range(range),
                    turned.rects_for_range(range),
                );
                assert_eq!(a.len(), b.len(), "{turn:?} {start}..{last}: {a:?} {b:?}");
                for (a, b) in a.into_iter().zip(b) {
                    assert_rect(moved_rect(turn, a, &original), b, "selection");
                }
            }
        }
        for (a, b) in original.lines().iter().zip(turned.lines()) {
            for offset in 0..=end {
                let at = BookPosition::new(0, CharOffset::new(offset));
                let (from, to) = (original.caret_rect_on(a, at), turned.caret_rect_on(b, at));
                assert_eq!(from.is_some(), to.is_some(), "{turn:?} {offset}");
                if let (Some(from), Some(to)) = (from, to) {
                    assert_rect(moved_rect(turn, from, &original), to, "caret on a line");
                }
            }
        }
    }
}
