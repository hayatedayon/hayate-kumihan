//! ページの行と、行から引く口。

use hayate_kumihan::display::GlyphRole;
use hayate_kumihan::{
    Book, BookPosition, ChapterRange, CharOffset, DisplayItem, Engine, LayoutSettings, LineBox,
    Page, ScrollMode, WritingMode,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn lay(body: &str, mode: WritingMode) -> Vec<Page> {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 400.0;
    settings.page_height = 600.0;
    settings.margin = Some(40.0);
    settings.writing_mode = Some(mode);
    let book = Book::from_html(&format!("<html><body>{body}</body></html>"), "c").unwrap();
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

fn page(body: &str, mode: WritingMode) -> Page {
    lay(body, mode).swap_remove(0)
}

fn ranges(lines: &[LineBox]) -> Vec<(usize, usize)> {
    lines
        .iter()
        .map(|l| {
            let r = l.range().range();
            (r.start().get(), r.end().get())
        })
        .collect()
}

fn at(offset: usize) -> BookPosition {
    BookPosition::new(0, CharOffset::new(offset))
}

const LONG: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめも";

#[test]
fn the_lines_of_a_paragraph_meet_without_gaps() {
    let p = page(
        &format!("<p style=\"text-indent:0\">{LONG}</p>"),
        WritingMode::Horizontal,
    );
    let lines = p.lines();
    assert!(lines.len() >= 3, "{lines:?}");
    for pair in lines.windows(2) {
        let (a, b) = (pair[0].rect(), pair[1].rect());
        assert!((a.y + a.height - b.y).abs() < 0.01, "{a:?} {b:?}");
        assert!((a.x - b.x).abs() < 0.01 && (a.width - b.width).abs() < 0.01);
        assert!(!pair[0].ends_paragraph());
        assert_eq!(
            pair[0].range().range().end(),
            pair[1].range().range().start()
        );
    }
    assert!(lines.last().unwrap().ends_paragraph());
    assert_eq!(lines[0].writing_mode(), WritingMode::Horizontal);
    assert!((lines[0].rect().x - 40.0).abs() < 0.01);
    assert!((lines[0].rect().width - 320.0).abs() < 0.01);
}

#[test]
fn a_column_is_a_line_and_the_columns_run_from_the_right() {
    let p = page(&format!("<p>{LONG}</p>"), WritingMode::Vertical);
    let lines = p.lines();
    assert!(lines.len() >= 2, "{lines:?}");
    for pair in lines.windows(2) {
        let (a, b) = (pair[0].rect(), pair[1].rect());
        assert!((b.x + b.width - a.x).abs() < 0.01, "{a:?} {b:?}");
    }
    assert_eq!(lines[0].writing_mode(), WritingMode::Vertical);
    assert_eq!(lines[0].rect().height, 520.0);
}

#[test]
fn alignment_moves_the_text_and_not_the_box() {
    let boxes = |align: &str| {
        let p = page(
            &format!("<p style=\"text-align:{align};text-indent:0\">あい</p>"),
            WritingMode::Horizontal,
        );
        (p.lines()[0].rect(), p.lines()[0].text_rect())
    };
    let (start, start_text) = boxes("start");
    let (end, end_text) = boxes("end");
    let (center, center_text) = boxes("center");
    assert_eq!(start, end);
    assert_eq!(start, center);
    assert!(start_text.x < center_text.x && center_text.x < end_text.x);
}

#[test]
fn ruby_readings_are_not_in_the_range() {
    let p = page(
        "<p><ruby>漢字<rt>かんじ</rt></ruby>だ</p>",
        WritingMode::Horizontal,
    );
    assert_eq!(ranges(p.lines()), [(0, 3)]);
}

#[test]
fn a_forced_break_ends_a_paragraph() {
    let p = page("<p>あ<br/>い</p>", WritingMode::Horizontal);
    assert_eq!(p.lines().len(), 2);
    assert!(p.lines().iter().all(LineBox::ends_paragraph));
}

#[test]
fn an_empty_line_has_an_empty_range_inside_the_page() {
    let p = page("<p>あ<br/><br/>い</p>", WritingMode::Horizontal);
    let lines = p.lines();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[1].range().range().is_empty());
    assert_eq!(lines[1].text_rect().width, 0.0);
    let whole = p.range().range();
    assert!(lines
        .iter()
        .all(|l| l.range().range().start() >= whole.start()
            && l.range().range().end() <= whole.end()));
}

#[test]
fn every_table_cell_has_its_own_lines() {
    let p = page(
        "<table><tr><td>あ</td><td>い</td></tr><tr><td>う</td><td>え</td></tr></table>",
        WritingMode::Horizontal,
    );
    let mut got = ranges(p.lines());
    assert_eq!(got.len(), 4, "{got:?}");
    got.sort_unstable();
    assert!(got.windows(2).all(|w| w[0].1 <= w[1].0), "{got:?}");
}

#[test]
fn the_lines_of_a_moved_box_move_with_it() {
    let plain = page("<div><p>あい</p></div>", WritingMode::Horizontal);
    let moved = page(
        "<div style=\"position:relative;left:30px;top:20px\"><p>あい</p></div>",
        WritingMode::Horizontal,
    );
    let (a, b) = (plain.lines()[0].rect(), moved.lines()[0].rect());
    assert_eq!((b.x - a.x, b.y - a.y), (30.0, 20.0));
}

#[test]
fn translate_moves_the_lines() {
    let mut p = page("<p>あい</p>", WritingMode::Horizontal);
    let before = p.lines()[0].clone();
    p.translate(5.0, -3.0);
    let after = &p.lines()[0];
    assert_eq!(after.rect().x, before.rect().x + 5.0);
    assert_eq!(after.text_rect().y, before.text_rect().y - 3.0);
}

#[test]
fn the_caret_at_a_wrap_is_at_the_start_of_the_next_line() {
    let p = page(
        &format!("<p style=\"text-indent:0\">{LONG}</p>"),
        WritingMode::Horizontal,
    );
    let second = &p.lines()[1];
    let start = second.range().range().start().get();
    let caret = p.caret_rect(at(start)).unwrap();
    // 線は字の内側へわずかに寄せてある。
    assert!((caret.x - second.text_rect().x).abs() < 0.02);
    assert_eq!(
        (caret.y, caret.height),
        (second.rect().y, second.rect().height)
    );
    assert_eq!(caret.width, 0.0);
    assert_eq!(p.line_of(at(start)), Some(second));
}

#[test]
fn the_end_of_a_wrapped_line_can_be_asked_for_on_that_line() {
    let p = page(
        &format!("<p style=\"text-indent:0\">{LONG}</p>"),
        WritingMode::Horizontal,
    );
    let (first, second) = (&p.lines()[0], &p.lines()[1]);
    let end = first.range().range().end().get();
    let next = p.caret_rect(at(end)).unwrap();
    assert_eq!(next.y, second.rect().y);
    let here = p.caret_rect_on(first, at(end)).unwrap();
    assert_eq!(here.y, first.rect().y);
    assert!((here.x - (first.text_rect().x + first.text_rect().width)).abs() < 0.02);
    assert_eq!(p.caret_rect_on(first, at(1)), p.caret_rect(at(1)));
}

#[test]
fn a_vertical_caret_lies_across_the_column() {
    let p = page("<p>あいう</p>", WritingMode::Vertical);
    let column = &p.lines()[0];
    let caret = p.caret_rect(at(1)).unwrap();
    assert_eq!(caret.height, 0.0);
    assert_eq!(
        (caret.x, caret.width),
        (column.rect().x, column.rect().width)
    );
    // 最後の字の後ろは、最後の字の欄の下。
    let end = p.caret_rect(at(3)).unwrap();
    assert!(end.y > caret.y);
}

#[test]
fn inside_a_horizontal_in_vertical_group_the_caret_stays_at_its_start() {
    let p = page("<p>あ12い</p>", WritingMode::Vertical);
    assert_eq!(
        p.caret_rect(at(2)).unwrap().y,
        p.caret_rect(at(1)).unwrap().y
    );
}

#[test]
fn a_position_outside_the_page_has_no_line_and_no_caret() {
    let p = page("<p>あい</p>", WritingMode::Horizontal);
    assert_eq!(p.caret_rect(at(3)), None);
    assert_eq!(p.line_of(at(3)), None);
    let other = BookPosition::new(1, CharOffset::new(0));
    assert_eq!(p.caret_rect(other), None);
    assert_eq!(p.line_of(other), None);
}

#[test]
fn a_point_gives_the_line_holding_it_or_the_nearest_one() {
    let p = page("<p>あ</p><p>い</p>", WritingMode::Horizontal);
    let (first, second) = (&p.lines()[0], &p.lines()[1]);
    let inside = second.rect();
    assert_eq!(
        p.line_at_point(inside.x + 1.0, inside.y + 1.0),
        Some(second)
    );
    assert_eq!(p.line_at_point(0.0, 0.0), Some(first));
    assert_eq!(p.line_at_point(0.0, 10_000.0), Some(second));
}

/// 位置を点から引き、キャレットの矩形の中心から引き直すと、同じ位置になる。
#[test]
fn a_position_from_a_point_comes_back_from_the_caret() {
    let body = format!(
        "<p>{LONG} ab cd <ruby>漢<rt>かん</rt></ruby> <sup>12</sup> fin</p>\
         <p style=\"text-align:justify\">{LONG}</p>"
    );
    for mode in [WritingMode::Horizontal, WritingMode::Vertical] {
        for p in lay(&body, mode) {
            let cells: Vec<_> = p
                .items()
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Glyph(g) if g.role() == GlyphRole::Base => Some(g.cell()),
                    _ => None,
                })
                .collect();
            for cell in cells {
                for (fx, fy) in [(0.25, 0.25), (0.75, 0.75), (1.2, 0.5), (0.5, 1.2)] {
                    let (x, y) = (cell.x + cell.width * fx, cell.y + cell.height * fy);
                    let offset = p.position_at_point(x, y).unwrap().char_offset;
                    let caret = p.caret_rect(at(offset.get())).unwrap();
                    let again = p.position_at_point(
                        caret.x + caret.width / 2.0,
                        caret.y + caret.height / 2.0,
                    );
                    assert_eq!(
                        again.map(|a| a.char_offset),
                        Some(offset),
                        "{mode:?} {caret:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_page_made_by_hand_has_no_lines() {
    let p = Page::new(100.0, 100.0);
    assert!(p.lines().is_empty());
    assert_eq!(p.line_at_point(1.0, 1.0), None);
    assert_eq!(p.line_of(at(0)), None);
    assert_eq!(p.caret_rect(at(0)), None);
}

/// ページの本文の字形の欄を、本文の位置の順に。
fn cells_in_order(p: &Page) -> Vec<(usize, hayate_kumihan::Rect)> {
    let mut cells: Vec<_> = p
        .items()
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if g.role() == GlyphRole::Base => {
                Some((g.text_range().start().get(), g.cell()))
            }
            _ => None,
        })
        .collect();
    cells.sort_by_key(|c| c.0);
    cells
}

/// 右から左の字では、字の前は右側、後ろは左側。
#[test]
fn the_caret_stands_before_a_right_to_left_character_on_its_right() {
    let p = page(
        "<p style=\"text-indent:0\">ab \u{5d0}\u{5d1}\u{5d2}</p>",
        WritingMode::Horizontal,
    );
    let cells: Vec<_> = cells_in_order(&p).split_off(3);
    assert!(cells[0].1.x > cells[1].1.x, "{cells:?}");
    let x = |offset| p.caret_rect(at(offset)).unwrap().x;
    let right = |c: hayate_kumihan::Rect| c.x + c.width;
    assert!(
        (x(3) - right(cells[0].1)).abs() < 0.02,
        "{} {cells:?}",
        x(3)
    );
    assert!((x(4) - right(cells[1].1)).abs() < 0.02);
    assert!((x(6) - cells[2].1.x).abs() < 0.02);
    let first = cells[0].1;
    let y = first.y + first.height / 2.0;
    assert_eq!(
        p.position_at_point(first.x + first.width * 0.8, y),
        Some(at(3))
    );
    assert_eq!(
        p.position_at_point(first.x + first.width * 0.2, y),
        Some(at(4))
    );
}

/// 左から右の文の中の右から左の語も、語の中は右が前。
#[test]
fn the_direction_of_a_caret_follows_the_run() {
    let p = page(
        "<p style=\"text-indent:0\">ab \u{5d0}\u{5d1} \u{5d2}\u{5d3} 12</p>",
        WritingMode::Horizontal,
    );
    let cells = cells_in_order(&p);
    let cell = |offset| cells.iter().find(|c| c.0 == offset).unwrap().1;
    let x = |offset| p.caret_rect(at(offset)).unwrap().x;
    assert!((x(0) - cell(0).x).abs() < 0.02);
    for offset in [3, 4, 6, 7] {
        let c = cell(offset);
        assert!(
            (x(offset) - (c.x + c.width)).abs() < 0.02,
            "{offset} {cells:?}"
        );
    }
    // 2 つの右から左の語の間の空白も、右が前。
    let space = cell(5);
    assert!((x(5) - (space.x + space.width)).abs() < 0.02, "{cells:?}");
    // 数字は左から右。
    assert!((x(9) - cell(9).x).abs() < 0.02);
}

/// ページの最後の字の後ろは、どの行の範囲にも無いので、そこで終わる行になる。
#[test]
fn the_end_of_the_page_belongs_to_the_line_that_ends_there() {
    let p = page("<p>あい</p><p>うえ</p>", WritingMode::Horizontal);
    assert_eq!(p.line_of(at(4)), p.lines().last());
    assert!(p.caret_rect(at(4)).is_some());
    assert!(p.caret_rect(at(0)).is_some());
}

/// 箱の中の行も、本文の字を 1 度ずつ持つ。
fn assert_lines_cover(p: &Page, text: usize) {
    let mut got: Vec<_> = ranges(p.lines())
        .into_iter()
        .filter(|r| r.0 < r.1)
        .collect();
    got.sort_unstable();
    assert_eq!(got.first().map(|r| r.0), Some(0), "{got:?}");
    assert_eq!(got.last().map(|r| r.1), Some(text), "{got:?}");
    assert!(got.windows(2).all(|w| w[0].1 <= w[1].0), "{got:?}");
    for line in p.lines() {
        let (r, t) = (line.rect(), line.text_rect());
        assert!(
            t.x >= r.x - 0.01 && t.x + t.width <= r.x + r.width + 0.01,
            "{r:?} {t:?}"
        );
    }
}

#[test]
fn columns_floats_positioned_boxes_and_vertical_cells_have_lines() {
    for (body, mode, text) in [
        (
            "<div style=\"column-count:2\"><p>あい</p><p>うえ</p></div>",
            WritingMode::Horizontal,
            5,
        ),
        (
            "<div style=\"float:left;width:100px\">あい</div><p>うえ</p>",
            WritingMode::Horizontal,
            5,
        ),
        (
            "<p>あい</p><div style=\"position:absolute;left:10px;top:200px\">うえ</div>",
            WritingMode::Horizontal,
            5,
        ),
        (
            "<table><tr><td>あい</td><td>うえ</td></tr></table>",
            WritingMode::Vertical,
            5,
        ),
    ] {
        let p = page(body, mode);
        assert_lines_cover(&p, text);
    }
}

#[test]
fn a_footnote_has_lines() {
    let p = page(
        "<p>本<a epub:type=\"noteref\" href=\"#n\">注</a></p>\
         <aside epub:type=\"footnote\" id=\"n\"><p>脚注の文</p></aside>",
        WritingMode::Horizontal,
    );
    let drawn = p
        .items()
        .iter()
        .filter(|i| matches!(i, DisplayItem::Glyph(g) if g.role() == GlyphRole::Base))
        .count();
    let covered: usize = ranges(p.lines()).iter().map(|r| r.1 - r.0).sum();
    assert!(covered >= drawn, "{covered} {drawn}");
}

#[test]
fn the_lines_of_a_strip_follow_its_glyphs() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 400.0;
    settings.page_height = 120.0;
    let html = format!("<html><body><p>{LONG}</p><p>{LONG}</p></body></html>");
    for mode in [WritingMode::Horizontal, WritingMode::Vertical] {
        settings.writing_mode = Some(mode);
        for scroll in [ScrollMode::Flow, ScrollMode::Stacked] {
            let book = Book::from_html(&html, "c").unwrap();
            let p = engine
                .session(book)
                .unwrap()
                .layout_chapter_scroll(0, &settings, scroll)
                .unwrap()
                .page;
            assert!(p.lines().len() > 2);
            for item in p.items() {
                let DisplayItem::Glyph(g) = item else {
                    continue;
                };
                let c = g.cell();
                let (x, y) = (c.x + c.width / 2.0, c.y + c.height / 2.0);
                let line = p.line_at_point(x, y).unwrap();
                let range = line.range().range();
                assert!(
                    range.contains(g.text_range().start()),
                    "{mode:?} {scroll:?} {range:?} {g:?}"
                );
            }
        }
    }
}

#[test]
fn the_lines_of_a_page_without_a_book_belong_to_no_chapter() {
    let mut engine = Engine::builder().system_fonts(false).build();
    engine.load_user_font_file(FONT).unwrap();
    let p = engine
        .layout_html("<p>あい</p>", &LayoutSettings::default())
        .unwrap()
        .page;
    assert!(!p.lines().is_empty());
    assert!(p
        .lines()
        .iter()
        .all(|l| l.range().chapter_index() == ChapterRange::DETACHED));
}

#[test]
fn a_page_without_text_has_no_caret() {
    let p = page("<hr/>", WritingMode::Horizontal);
    assert_eq!(p.caret_rect(at(0)), None);
}

/// 変形した字のキャレットは、描いた所に立つ。
#[test]
fn a_caret_beside_a_transformed_character_stands_where_it_is_drawn() {
    let plain = page("<div><p>あい</p></div>", WritingMode::Horizontal);
    let moved = page(
        "<div style=\"transform:translate(30px, 0)\"><p>あい</p></div>",
        WritingMode::Horizontal,
    );
    let x = |p: &Page| p.caret_rect(at(1)).unwrap().x;
    assert!((x(&moved) - x(&plain) - 30.0).abs() < 0.05);
}

/// 項目の上限が 1 ページ目の途中でも、行は残り、残った字の範囲に収まる。
#[test]
fn a_page_cut_at_the_item_limit_keeps_the_lines_of_what_is_left() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .max_display_items(100)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    // 段落 1 つの字数の上限でなく、章の項目の上限で切れるように、短い段落を並べて 1 枚の帯にする。
    let body = "<p>あいうえお</p>".repeat(60);
    let book = Book::from_html(&format!("<html><body>{body}</body></html>"), "c").unwrap();
    let p = engine
        .session(book)
        .unwrap()
        .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
        .unwrap()
        .page;
    assert!(!p.lines().is_empty());
    assert!(p.items().len() + p.lines().len() <= 100);
    assert!(
        p.items().len() + p.lines().len() >= 90,
        "{} {}",
        p.items().len(),
        p.lines().len()
    );
    let end = p.range().range().end();
    assert!(p.lines().iter().all(|l| l.range().range().end() <= end));
    let last = p.lines().last().unwrap().range().range();
    assert_eq!(last.end(), end);
    assert!(!last.is_empty());
}

/// 字形の無い改行の位置でも、行はキャレットの立つ所の行。
#[test]
fn the_line_of_a_position_without_a_glyph_is_the_line_of_its_caret() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    // 改行も位置に数える本。位置 2 は 2 つ目の改行で、空行を作る。
    let book = Book::from_text("a\n\nb", "t").unwrap();
    let p = engine
        .session(book)
        .unwrap()
        .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
        .unwrap()
        .page;
    let caret = p.caret_rect(at(2)).unwrap();
    let line = p.line_of(at(2)).unwrap();
    assert_eq!(Some(line), p.lines().get(1));
    assert_eq!(caret.y, line.rect().y);
}

/// 右から左の字の向きは、高さがそろわなくても、同じ行の字と比べて決める。
#[test]
fn a_neighbour_of_another_size_counts_for_the_direction() {
    // 大きさで区切られた右から左の字は、本文の順に左から右へ描かれる。キャレットもそれに付く。
    let p = page(
        "<p style=\"text-indent:0;font-size:30px\">ab \u{5d0}<span style=\"font-size:10px\">\u{5d1}</span></p>",
        WritingMode::Horizontal,
    );
    let cells = cells_in_order(&p);
    let (big, small) = (cells[3].1, cells[4].1);
    assert!(
        big.x < small.x && big.height > small.height * 2.0,
        "{cells:?}"
    );
    for (offset, cell) in [(3, big), (4, small)] {
        let caret = p.caret_rect(at(offset)).unwrap();
        assert!((caret.x - cell.x).abs() < 0.02, "{offset} {caret:?}");
    }
}

/// 同じ高さにある別の箱の字は、向きを決めるときに比べない。
#[test]
fn a_character_of_another_box_does_not_turn_the_caret() {
    let p = page(
        "<div style=\"position:absolute;left:200px;top:0\">xy</div>\
         <p style=\"text-indent:0;margin:0\">-abc</p>",
        WritingMode::Horizontal,
    );
    let cells = cells_in_order(&p);
    let (other, dash) = (cells[1].1, cells[2].1);
    assert!(
        other.x > dash.x && (other.y - dash.y).abs() < 1.0,
        "{cells:?}"
    );
    let caret = p.caret_rect(at(cells[2].0)).unwrap();
    assert!((caret.x - dash.x).abs() < 0.02, "{caret:?} {cells:?}");
}

/// 点から引く位置とキャレットは、字の前後の側が同じになる。
#[test]
fn a_point_and_the_caret_agree_on_the_sides_of_a_character() {
    let page_direction = [
        (
            "<p style=\"text-indent:0\">ab \u{5d0}\u{5d1} \u{5d2}\u{5d3} 12, cd</p>",
            WritingMode::Horizontal,
        ),
        // ページと違う向きの箱。
        (
            "<div style=\"writing-mode:vertical-rl;height:200px\">あい、う</div>",
            WritingMode::Horizontal,
        ),
        (
            "<div style=\"writing-mode:horizontal-tb;width:200px\">あい、う</div>",
            WritingMode::Vertical,
        ),
    ];
    for (body, mode) in page_direction {
        let p = page(body, mode);
        let cells = cells_in_order(&p);
        for &(offset, c) in &cells {
            // キャレットは字の片側の辺にある。その辺の側の点は字の前を、反対の側の点は後ろを指す。
            let caret = p.caret_rect(at(offset)).unwrap();
            let toward = |from: f32, middle: f32| (middle - from).signum();
            let point = |share: f32| {
                if caret.width == 0.0 {
                    let middle = c.x + c.width / 2.0;
                    let x = middle + toward(caret.x, middle) * c.width * share;
                    p.position_at_point(x, c.y + c.height / 2.0)
                } else {
                    let middle = c.y + c.height / 2.0;
                    let y = middle + toward(caret.y, middle) * c.height * share;
                    p.position_at_point(c.x + c.width / 2.0, y)
                }
            };
            let what = format!("{body} {offset} {caret:?} {c:?}");
            assert_eq!(point(-0.25), Some(at(offset)), "{what}");
            assert_eq!(point(0.25), Some(at(offset + 1)), "{what}");
        }
    }
}

/// 上限が 1 でも、最初の項目は 1 つ残り、その行も付く。
#[test]
fn a_limit_of_one_item_keeps_the_first_one() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .max_display_items(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let book = Book::from_html("<html><body><p>あいう</p></body></html>", "c").unwrap();
    let p = engine
        .session(book)
        .unwrap()
        .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
        .unwrap()
        .page;
    assert_eq!((p.items().len(), p.lines().len()), (1, 1));
    assert_eq!(p.range().range().end(), p.lines()[0].range().range().end());
}

#[test]
fn a_raised_character_in_a_column_stays_in_its_line_and_carries_the_caret() {
    let p = page(
        "<p style=\"text-indent:0\">あ<sup>い</sup>う</p>",
        WritingMode::Vertical,
    );
    let plain = page(
        "<p style=\"text-indent:0\">あいう</p>",
        WritingMode::Vertical,
    );
    let line = &p.lines()[0];
    assert_eq!(p.lines().len(), 1);
    assert_eq!(line.rect().x, plain.lines()[0].rect().x);
    assert_eq!(line.rect().width, plain.lines()[0].rect().width);
    let raised = p
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) if g.source_char() == 'い' => Some(g.cell()),
            _ => None,
        })
        .unwrap();
    let text = line.text_rect();
    assert!(
        raised.x >= text.x - 0.01 && raised.x + raised.width <= text.x + text.width + 0.01,
        "{raised:?} {text:?}"
    );
    let caret = p.caret_rect(at(1)).unwrap();
    assert_eq!((caret.x, caret.width), (line.rect().x, line.rect().width));
    assert_eq!(caret.height, 0.0);
    assert!((caret.y - raised.y).abs() < 0.02, "{caret:?} {raised:?}");
}
