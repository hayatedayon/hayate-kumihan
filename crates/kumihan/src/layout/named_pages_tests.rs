//! 名前付きの `@page` と `:first`・`:left`・`:right`。

use crate::book::Inner;
use crate::book::{Book, ChapterPart, PageProgressionDirection};
use crate::display::{DisplayItem, Page, Rect};
use crate::{BookPosition, CharOffset, Engine, LayoutSettings, PageSide, ScrollMode, WritingMode};

/// 600×900 のページ、余白の指定なし（本に `@page` が無ければ 45）、字は 21px。
fn book_and_engine(css: &str, body: &str) -> (Book, Engine, LayoutSettings) {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("p {{ margin: 0; text-indent: 0 }} {css}"),
        ..Default::default()
    }
    .into_test_book();
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 900.0,
        font_family: family,
        ..LayoutSettings::default()
    };
    (book, engine, settings)
}

fn pages(book: Book, engine: &Engine, settings: &LayoutSettings) -> Vec<Page> {
    let mut session = engine.session(book).unwrap();
    session.layout_chapter(0, settings).unwrap().pages
}

fn laid(css: &str, body: &str, side: Option<PageSide>) -> Vec<Page> {
    let (book, engine, mut settings) = book_and_engine(css, body);
    settings.first_page_side = side;
    pages(book, &engine, &settings)
}

fn rects(pages: &[Page]) -> Vec<Rect> {
    pages.iter().map(Page::content_rect).collect()
}

fn range(page: &Page) -> (usize, usize) {
    (page.char_start.get(), page.char_end.get())
}

/// どの字も、そのページの本文の区画の中にある。
fn assert_inside(pages: &[Page]) {
    for (i, page) in pages.iter().enumerate() {
        let area = page.content_rect();
        for item in &page.items {
            if let DisplayItem::Glyph(g) = item {
                assert!(
                    g.x >= area.x - 0.5
                        && g.x <= area.x + area.width
                        && g.y >= area.y - 0.5
                        && g.y <= area.y + area.height,
                    "page {i}: {} {} {area:?}",
                    g.x,
                    g.y
                );
            }
        }
    }
}

const DEFAULT: Rect = Rect::new(45.0, 45.0, 510.0, 810.0);

#[test]
fn a_change_of_page_name_starts_a_page_with_the_margins_of_the_name() {
    let pages = laid(
        ".w { page: wide } @page wide { margin: 100px }",
        "<p>あ</p><div class=\"w\"><p>い</p><p>う</p></div><p>え</p>",
        None,
    );
    assert_eq!(
        pages.iter().map(range).collect::<Vec<_>>(),
        [(0, 1), (2, 5), (6, 7)]
    );
    assert_eq!(
        rects(&pages),
        [DEFAULT, Rect::new(100.0, 100.0, 400.0, 700.0), DEFAULT]
    );
    assert_inside(&pages);
}

#[test]
fn a_name_breaks_the_page_without_a_rule_and_is_case_sensitive() {
    let body = "<p>あ</p><p class=\"w\">い</p>";
    let pages = laid(".w { page: Wide } @page wide { margin: 100px }", body, None);
    assert_eq!(rects(&pages), [DEFAULT, DEFAULT]);
}

#[test]
fn the_first_block_names_the_first_page() {
    let pages = laid(
        ".w { page: wide } @page wide { margin: 100px }",
        "<p class=\"w\">あ</p>",
        None,
    );
    assert_eq!(rects(&pages), [Rect::new(100.0, 100.0, 400.0, 700.0)]);
}

#[test]
fn a_name_inside_a_table_a_float_or_a_flex_box_is_not_read() {
    for wrapper in [
        "float: left",
        "display: flex",
        "column-count: 2",
        "position: absolute",
    ] {
        let pages = laid(
            &format!(".box {{ {wrapper} }} .w {{ page: wide }}"),
            "<p>あ</p><div class=\"box\"><p class=\"w\">い</p></div><p>う</p>",
            None,
        );
        assert_eq!(pages.len(), 1, "{wrapper}");
    }
    let pages = laid(
        ".w { page: wide }",
        "<p>あ</p><table><tr><td><p class=\"w\">い</p></td></tr></table>",
        None,
    );
    assert_eq!(pages.len(), 1);
}

#[test]
fn the_more_specific_page_rule_wins_side_by_side() {
    let pages = laid(
        ".w { page: foo } @page foo:first { margin-top: 10px } \
         @page foo { margin-top: 20px; margin-left: 20px } \
         @page :first { margin-top: 30px; margin-bottom: 30px } @page { margin: 50px }",
        "<p class=\"w\">あ</p>",
        None,
    );
    assert_eq!(rects(&pages), [Rect::new(20.0, 10.0, 530.0, 860.0)]);
}

const MIRRORED: &str = "@page :first { margin-top: 100px } \
    @page :left { margin-left: 60px; margin-right: 30px } \
    @page :right { margin-left: 30px; margin-right: 60px }";

fn long_body() -> String {
    "<p>あいうえおかきくけこさしすせそたちつてと</p>".repeat(60)
}

#[test]
fn left_and_right_rules_apply_only_when_the_side_of_the_first_page_is_given() {
    let plain = laid(MIRRORED, &long_body(), None);
    assert!(plain.len() >= 3);
    assert_eq!(
        plain[0].content_rect(),
        Rect::new(45.0, 100.0, 510.0, 755.0)
    );
    assert_eq!(plain[1].content_rect(), DEFAULT);

    let right = laid(MIRRORED, &long_body(), Some(PageSide::Right));
    assert_eq!(
        right[0].content_rect(),
        Rect::new(30.0, 100.0, 510.0, 755.0)
    );
    assert_eq!(right[1].content_rect(), Rect::new(60.0, 45.0, 510.0, 810.0));
    assert_eq!(right[2].content_rect(), Rect::new(30.0, 45.0, 510.0, 810.0));
    assert_inside(&right);

    let left = laid(MIRRORED, &long_body(), Some(PageSide::Left));
    assert_eq!(left[0].content_rect().x, 60.0);
    assert_eq!(left[1].content_rect().x, 30.0);
    assert_inside(&left);
}

#[test]
fn a_wider_margin_of_one_page_keeps_the_line_length_and_stays_inside() {
    let pages = laid(
        "@page :first { margin-left: 150px; margin-right: 150px }",
        &long_body(),
        None,
    );
    assert_eq!(pages[0].content_rect(), DEFAULT);
    assert_inside(&pages);
}

#[test]
fn a_page_with_less_room_takes_fewer_lines() {
    let pages = laid("@page :first { margin-top: 250px }", &long_body(), None);
    let lines = |page: &Page| {
        let mut ys: Vec<i32> = page
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.y as i32),
                _ => None,
            })
            .collect();
        ys.sort_unstable();
        ys.dedup();
        ys.len()
    };
    assert!(lines(&pages[0]) < lines(&pages[1]));
    assert_inside(&pages);
}

#[test]
fn a_side_break_leaves_a_blank_page_that_no_position_points_to() {
    let css = ".r { break-before: right }";
    let body = "<p>あ</p><p class=\"r\">い</p>";
    assert_eq!(laid(css, body, None).len(), 2);
    assert_eq!(laid(css, body, Some(PageSide::Left)).len(), 2);

    let pages = laid(css, body, Some(PageSide::Right));
    assert_eq!(pages.len(), 3);
    assert!(pages[1].items.is_empty());
    assert!(!pages[1].has_text());
    assert_eq!(pages[1].char_start, pages[2].char_start);
    for offset in 0..=2 {
        let at = BookPosition::new(0, CharOffset::new(offset)).page_in(&pages);
        assert_ne!(at, Some(1), "{offset}");
    }
}

#[test]
fn a_side_break_at_the_end_of_a_chapter_adds_no_page() {
    let pages = laid(
        ".r { break-after: left }",
        "<p class=\"r\">あ</p>",
        Some(PageSide::Right),
    );
    assert_eq!(pages.len(), 1);
}

#[test]
fn recto_is_the_left_page_of_a_right_to_left_book() {
    let css = ".r { break-before: recto }";
    let body = "<p>あ</p><p class=\"r\">い</p>";
    let (mut book, engine, mut settings) = book_and_engine(css, body);
    book.page_progression = PageProgressionDirection::Rtl;
    settings.writing_mode = Some(WritingMode::Vertical);
    settings.first_page_side = Some(PageSide::Left);
    assert_eq!(pages(book, &engine, &settings).len(), 3);
}

#[test]
fn a_break_and_a_new_name_on_one_block_make_one_break() {
    let pages = laid(
        ".w { break-before: right; page: wide } @page wide { margin: 100px }",
        "<p>あ</p><p class=\"w\">い</p>",
        Some(PageSide::Right),
    );
    assert_eq!(pages.len(), 3);
    assert_eq!(
        pages[2].content_rect(),
        Rect::new(100.0, 100.0, 400.0, 700.0)
    );
}

#[test]
fn a_later_part_of_a_split_document_has_no_first_page() {
    let (mut book, engine, settings) =
        book_and_engine("@page :first { margin-top: 100px }", "<p>あ</p>");
    book.chapters[0].continued = true;
    assert_eq!(rects(&pages(book, &engine, &settings)), [DEFAULT]);
}

#[test]
fn vertical_pages_move_with_their_side_margins() {
    let (mut book, engine, mut settings) = book_and_engine(MIRRORED, &long_body().repeat(3));
    book.page_progression = PageProgressionDirection::Rtl;
    settings.writing_mode = Some(WritingMode::Vertical);
    settings.first_page_side = Some(PageSide::Left);
    let pages = pages(book, &engine, &settings);
    assert!(pages.len() >= 2);
    // 縦書きの左右は行を積む向きなので、ページの値のまま当たる。上は行に沿う向きで、行の長さを
    // 保つため、始まりは区間の位置より下げない。
    assert_eq!(pages[0].content_rect(), Rect::new(60.0, 45.0, 510.0, 810.0));
    assert_eq!(pages[1].content_rect(), Rect::new(30.0, 45.0, 510.0, 810.0));
    assert_inside(&pages);
}

#[test]
fn a_scrolled_chapter_reads_only_the_plain_page_rule() {
    let (book, engine, mut settings) = book_and_engine(
        ".w { page: wide } @page wide { margin: 100px } @page :first { margin: 100px }",
        "<p>あ</p><p class=\"w\">い</p>",
    );
    settings.first_page_side = Some(PageSide::Right);
    let mut session = engine.session(book).unwrap();
    for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
        let page = session
            .layout_chapter_scroll(0, &settings, mode)
            .unwrap()
            .page;
        assert_eq!(page.content_rect().x, 45.0, "{mode:?}");
        assert!(page.height < 900.0, "{mode:?}: {}", page.height);
    }
}

#[test]
fn a_scroll_and_a_fixed_layout_text_page_get_no_blank_page() {
    let css = ".r { break-before: right }";
    let body = "<p>あ</p><p class=\"r\">い</p>";
    let (book, engine, mut settings) = book_and_engine(css, body);
    let mut session = engine.session(book).unwrap();
    let height = |session: &mut crate::BookSession, settings: &LayoutSettings, mode| {
        session
            .layout_chapter_scroll(0, settings, mode)
            .unwrap()
            .page
            .height
    };
    for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
        let plain = height(&mut session, &settings, mode);
        settings.first_page_side = Some(PageSide::Right);
        assert_eq!(height(&mut session, &settings, mode), plain, "{mode:?}");
        settings.first_page_side = None;
    }

    // 固定レイアウトの字のページは 1 枚目だけを置くので、空きページができると本文が消える。
    let (mut book, engine, mut settings) = book_and_engine(css, "<p class=\"r\">あいうえお</p>");
    book.fixed_layout = true;
    book.fixed_layout_pages = vec![crate::book::FixedLayoutPage {
        spine_index: 0,
        chapter_index: Some(0),
        href: "c.xhtml".to_string(),
        idref: None,
        linear: true,
        reflowable: false,
        stretched: Default::default(),
        width: Some(600),
        height: Some(900),
        image: None,
        page_spread: None,
        text_map: None,
        has_more_than_image: false,
    }];
    settings.first_page_side = Some(PageSide::Left);
    let page = engine
        .session(book)
        .unwrap()
        .fixed_layout_single_page_typeset(0, 600.0, 900.0, &settings)
        .unwrap()
        .unwrap()
        .page;
    assert_eq!(glyph_count(&page), 5);
}

fn glyph_count(page: &Page) -> usize {
    page.items
        .iter()
        .filter(|item| matches!(item, DisplayItem::Glyph(_)))
        .count()
}

#[test]
fn a_box_that_spans_pages_fits_the_shortest_page_of_its_name() {
    let text = "あいうえおかきくけこさしすせそたちつてと".repeat(120);
    for container in [
        "column-count: 2",
        "display: grid; grid-template-columns: 1fr 1fr",
    ] {
        let css = format!(
            ".c {{ {container} }} @page :left {{ margin-top: 200px; margin-bottom: 200px }}"
        );
        let body = if container.starts_with("display") {
            let cells = "<div>あいうえおかきくけこ</div>".repeat(240);
            format!("<div class=\"c\">{cells}</div>")
        } else {
            format!("<div class=\"c\"><p>{text}</p></div>")
        };
        let pages = laid(&css, &body, Some(PageSide::Right));
        assert!(pages.len() >= 2, "{container}");
        assert_inside(&pages);
        assert_eq!(
            pages.iter().map(glyph_count).sum::<usize>(),
            2400,
            "{container}"
        );
    }
}

#[test]
fn the_line_fits_the_narrowest_of_the_left_and_right_pages() {
    let css = "@page :left { margin-left: 80px; margin-right: 40px } \
        @page :right { margin-left: 40px; margin-right: 80px }";
    let pages = laid(css, &long_body(), Some(PageSide::Right));
    assert_eq!(pages[0].content_rect(), Rect::new(40.0, 45.0, 480.0, 810.0));
    assert_eq!(pages[1].content_rect(), Rect::new(80.0, 45.0, 480.0, 810.0));
    assert_inside(&pages);
}

#[test]
fn a_box_at_the_bottom_stays_at_the_bottom_of_a_first_page_with_a_taller_top() {
    let css = "@page :first { margin-top: 200px } .b { position: absolute; bottom: 0 }";
    let pages = laid(css, "<p>あ</p><div class=\"b\"><p>い</p></div>", None);
    let area = pages[0].content_rect();
    let lowest = pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.y + g.cell_h),
            _ => None,
        })
        .fold(0.0f32, f32::max);
    let bottom = area.y + area.height;
    assert!(
        lowest <= bottom + 0.5 && lowest > bottom - 40.0,
        "{lowest} {area:?}"
    );
}

#[test]
fn a_blank_page_at_the_start_is_skipped_by_position_and_blank_pages_do_not_pile_up() {
    let pages = laid(
        ".r { break-before: left }",
        "<p class=\"r\">あ</p>",
        Some(PageSide::Right),
    );
    assert_eq!(pages.len(), 2);
    assert!(pages[0].items.is_empty());
    let at = BookPosition::new(0, CharOffset::new(0)).page_in(&pages);
    assert_eq!(at, Some(1));

    let body = "<p class=\"l\"></p><p class=\"r\"></p>".repeat(50) + "<p>あ</p>";
    let pages = laid(
        ".l { break-before: left } .r { break-before: right }",
        &body,
        Some(PageSide::Right),
    );
    assert!(pages.len() <= 3, "{}", pages.len());
    assert_eq!(glyph_count(pages.last().unwrap()), 1);
}

/// 100 行の表。1 行は 1 字の行。
fn long_table() -> String {
    format!("<table>{}</table>", "<tr><td>あ</td></tr>".repeat(100))
}

#[test]
fn a_table_that_goes_over_pages_fits_each_page() {
    let pages = laid(
        "@page :left { margin-bottom: 500px }",
        &long_table(),
        Some(PageSide::Right),
    );
    assert!(pages.len() > 2, "{}", pages.len());
    assert_ne!(rects(&pages)[0], rects(&pages)[1]);
    assert_inside(&pages);
}

#[test]
fn a_table_stops_at_the_page_and_item_limits() {
    let body = format!("{}<p>ん</p>", long_table());
    let lay = |builder: crate::EngineBuilder| {
        let (book, _, mut settings) = book_and_engine("", &body);
        let mut engine = builder.build();
        settings.font_family = engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
            .unwrap()
            .families[0]
            .clone();
        pages(book, &engine, &settings)
    };
    let full = lay(Engine::builder().system_fonts(false)).len();
    for builder in [
        Engine::builder().system_fonts(false).max_pages(2),
        Engine::builder().system_fonts(false).max_display_items(30),
    ] {
        let cut = lay(builder);
        assert!(cut.len() <= 2 && cut.len() < full, "{} {full}", cut.len());
        assert!(!cut
            .iter()
            .flat_map(|p| &p.items)
            .any(|i| matches!(i, DisplayItem::Glyph(g) if g.ch == 'ん')));
    }
}
