//! 本を開かずに、文字列や HTML を 1 枚に組む口。

mod items;

use hayate_kumihan::display::LinkTarget;
use hayate_kumihan::{
    Book, BookPosition, CancelToken, ChapterRange, CharOffset, Engine, ErrorKind, LayoutControl,
    LayoutSettings, Page, PageLayout, Rect, ScrollMode, TextRange, WritingMode,
};
use items::{flat, Flat};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn engine_and_settings() -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 400.0;
    settings.page_height = 600.0;
    settings.margin = Some(0.0);
    (engine, settings)
}

/// (字, 欄) を置いた順に。
fn glyphs(page: &Page) -> Vec<(char, Rect)> {
    flat(page)
        .into_iter()
        .filter_map(|item| match item {
            Flat::Glyph(g) => Some((g.source_char(), g.cell())),
            _ => None,
        })
        .collect()
}

fn whole_text(book: &Book) -> String {
    let all = TextRange::new(CharOffset::new(0), CharOffset::new(usize::MAX));
    book.text_in(ChapterRange::new(0, all)).unwrap()
}

#[test]
fn the_text_of_a_book_from_text_is_the_text_with_newlines_normalized() {
    for (input, expected) in [
        ("あいう", "あいう"),
        ("a\nb", "a\nb"),
        ("a\r\nb\rc", "a\nb\nc"),
        ("a\n\nb\n\n\nc", "a\n\nb\n\n\nc"),
        ("\na\n", "\na\n"),
        (
            "  lead\n\u{3000}字下げ\nend  ",
            "  lead\n\u{3000}字下げ\nend  ",
        ),
        ("<b>&amp;</b>", "<b>&amp;</b>"),
        ("a\tb", "a\tb"),
        ("", ""),
        ("   ", "   "),
    ] {
        let book = Book::from_text(input, "t").unwrap();
        assert_eq!(whole_text(&book), expected, "{input:?}");
    }
}

#[test]
fn from_text_reads_no_markup_or_notation() {
    let (engine, settings) = engine_and_settings();
    let input = "<b>&</b>《ルビ》［＃改ページ］";
    let page = engine.layout_text(input, &settings).unwrap().page;
    let drawn: String = glyphs(&page).iter().map(|g| g.0).collect();
    assert_eq!(drawn, input);
}

#[test]
fn a_writing_mode_name_in_the_text_does_not_turn_the_book() {
    let book = Book::from_text("writing-mode: vertical-rl", "t").unwrap();
    assert_eq!(book.writing_mode(), WritingMode::Horizontal);
}

#[test]
fn the_title_hint_names_a_book_from_text() {
    let book = Book::from_text("本文", "題").unwrap();
    assert_eq!(book.title(), "題");
}

#[test]
fn an_empty_line_takes_the_height_of_a_line() {
    let (engine, settings) = engine_and_settings();
    let top_of_second = |text| {
        let page = engine.layout_text(text, &settings).unwrap().page;
        glyphs(&page)[1].1.y - glyphs(&page)[0].1.y
    };
    let one = top_of_second("あ\nい");
    assert!(one > 0.0);
    assert!((top_of_second("あ\n\nい") - 2.0 * one).abs() < 0.01);
}

#[test]
fn lines_of_a_text_are_not_indented() {
    let (engine, settings) = engine_and_settings();
    let page = engine.layout_text("あ\nい", &settings).unwrap().page;
    let g = glyphs(&page);
    assert_eq!(g[0].1.x, 0.0);
    assert_eq!(g[1].1.x, 0.0);
}

fn by_hand(engine: &Engine, book: Book, settings: &LayoutSettings) -> PageLayout {
    engine
        .session(book)
        .unwrap()
        .layout_chapter_scroll(0, settings, ScrollMode::Flow)
        .unwrap()
}

#[test]
fn layout_html_gives_the_items_of_the_scroll_layout() {
    let (engine, settings) = engine_and_settings();
    let html = "<h1>題</h1><p>本文の<ruby>字<rt>じ</rt></ruby>です。<a href=\"#x\">先</a></p><p id=\"x\">次</p>";
    let near = engine.layout_html(html, &settings).unwrap().page;
    let far = by_hand(&engine, Book::from_html(html, "").unwrap(), &settings).page;
    assert_eq!(glyphs(&near), glyphs(&far));
    assert_eq!(flat(&near).len(), flat(&far).len());
    assert_eq!((near.width(), near.height()), (far.width(), far.height()));
}

#[test]
fn a_page_without_a_book_belongs_to_no_chapter() {
    let (engine, settings) = engine_and_settings();
    let html = "<p><a href=\"#x\">先</a></p><p id=\"x\">次</p>";
    for page in [
        engine.layout_html(html, &settings).unwrap().page,
        engine.layout_text("先", &settings).unwrap().page,
        engine.layout_text("", &settings).unwrap().page,
    ] {
        assert_eq!(page.range().chapter_index(), ChapterRange::DETACHED);
        assert_eq!(page.range().start().chapter_index, ChapterRange::DETACHED);
        for link in page.links() {
            let LinkTarget::Internal { chapter_index, .. } = link.target() else {
                panic!("{:?}", link.target());
            };
            assert_eq!(*chapter_index, ChapterRange::DETACHED);
        }
    }
    let page = engine.layout_html(html, &settings).unwrap().page;
    assert_eq!(page.links().len(), 1);
}

#[test]
fn a_vertical_strip_starts_at_the_right_and_is_as_wide_as_its_columns() {
    let (engine, mut settings) = engine_and_settings();
    settings.writing_mode = Some(WritingMode::Vertical);
    let page = engine.layout_text("あい\nうえ", &settings).unwrap().page;
    let g = glyphs(&page);
    assert!(g[0].1.x > g[2].1.x, "{g:?}");
    assert!(page.width() < settings.page_width);
    assert_eq!(page.height(), settings.page_height);
}

#[test]
fn ink_bounds_surrounds_what_is_placed() {
    let (engine, settings) = engine_and_settings();
    let page = engine.layout_text("あいう\nえ", &settings).unwrap().page;
    let bounds = page.ink_bounds().unwrap();
    assert_eq!(bounds.x, 0.0);
    assert!(
        bounds.y >= 0.0 && bounds.y < settings.font_size,
        "{bounds:?}"
    );
    let g = glyphs(&page);
    let right = g.iter().map(|g| g.1.x + g.1.width).fold(0.0, f32::max);
    let bottom = g.iter().map(|g| g.1.y + g.1.height).fold(0.0, f32::max);
    assert_eq!(bounds.x + bounds.width, right);
    assert_eq!(bounds.y + bounds.height, bottom);
}

#[test]
fn a_page_with_nothing_on_it_has_no_ink_bounds() {
    let (engine, settings) = engine_and_settings();
    let page = engine.layout_text("", &settings).unwrap().page;
    assert!(flat(&page).is_empty());
    assert_eq!(page.ink_bounds(), None);
    assert_eq!(Page::new((10.0, 10.0)).ink_bounds(), None);
}

#[test]
fn ink_bounds_leaves_out_hidden_characters() {
    let (engine, settings) = engine_and_settings();
    let bounds = |html: &str| {
        let page = engine.layout_html(html, &settings).unwrap().page;
        page.ink_bounds()
    };
    let shown = bounds("<p>あい</p>").unwrap();
    let hidden = bounds("<p>あい<span style=\"visibility:hidden\">うえお</span></p>");
    assert_eq!(hidden, Some(shown));
    assert_eq!(bounds("<p style=\"visibility:hidden\">あい</p>"), None);
}

/// 上限（32 MiB）より 1 バイト大きい文字列。
fn too_long() -> String {
    "a".repeat(32 * 1024 * 1024 + 1)
}

#[test]
fn a_text_over_the_size_limit_of_a_file_is_refused() {
    let (engine, settings) = engine_and_settings();
    let input = too_long();
    for error in [
        Book::from_html(&input, "t").unwrap_err(),
        Book::from_text(&input, "t").unwrap_err(),
        engine.layout_html(&input, &settings).unwrap_err(),
        engine.layout_text(&input, &settings).unwrap_err(),
    ] {
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }
}

#[test]
fn a_layout_of_one_document_can_be_cancelled_and_reports_once() {
    let (engine, settings) = engine_and_settings();
    let token = CancelToken::new();
    token.cancel();
    for result in [
        engine.layout_html_with(
            "<p>a</p>",
            &settings,
            LayoutControl::new().cancel_token(&token),
        ),
        engine.layout_text_with("a", &settings, LayoutControl::new().cancel_token(&token)),
    ] {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
    }
    let mut reports = Vec::new();
    let control = LayoutControl::new().on_progress(|p| reports.push((p.done, p.total)));
    let page = engine
        .layout_text_with("あい", &settings, control)
        .unwrap()
        .page;
    assert_eq!(reports, [(1, 1)]);
    assert_eq!(page.range().chapter_index(), ChapterRange::DETACHED);
}

#[test]
fn a_position_on_a_page_without_a_book_says_so() {
    let (engine, settings) = engine_and_settings();
    let page = engine.layout_text("あ", &settings).unwrap().page;
    assert!(page.range().start().is_detached());
    assert!(!BookPosition::new(0, CharOffset::new(0)).is_detached());
}

fn drawn(page: &Page) -> String {
    glyphs(page).iter().map(|g| g.0).collect()
}

#[test]
fn characters_that_markup_cannot_hold_do_not_stop_the_layout() {
    let (engine, settings) = engine_and_settings();
    let input = "a\0b\u{c}c\u{1b}d\u{fffe}e\u{ffff}f";
    let book = Book::from_text(input, "t\0").unwrap();
    let text = whole_text(&book);
    let page = engine.layout_text(input, &settings).unwrap().page;
    for c in ['a', 'b', 'c', 'd', 'e', 'f'] {
        assert!(text.contains(c), "{text:?}");
        assert!(drawn(&page).contains(c), "{:?}", drawn(&page));
    }
}

#[test]
fn lines_of_markup_characters_stay_text() {
    let (engine, settings) = engine_and_settings();
    let page = engine.layout_text("<\n&\n>\n\"", &settings).unwrap().page;
    assert_eq!(drawn(&page), "<&>\"");
}

#[test]
fn right_to_left_text_is_drawn() {
    let (engine, settings) = engine_and_settings();
    let input = "\u{5d0}\u{5d1}\u{5d2}";
    assert_eq!(whole_text(&Book::from_text(input, "t").unwrap()), input);
    let page = engine.layout_text(input, &settings).unwrap().page;
    assert_eq!(glyphs(&page).len(), 3);
}

#[test]
fn a_very_long_line_is_broken_to_the_page_width() {
    let (engine, settings) = engine_and_settings();
    let page = engine
        .layout_text(&"あ".repeat(20_000), &settings)
        .unwrap()
        .page;
    assert_eq!(glyphs(&page).len(), 20_000);
    assert!(glyphs(&page)
        .iter()
        .all(|g| g.1.x + g.1.width <= settings.page_width + 0.01));
}

#[test]
fn an_empty_text_gives_a_page_of_the_size_in_the_settings() {
    let (engine, settings) = engine_and_settings();
    let page = engine.layout_text("", &settings).unwrap().page;
    assert_eq!(
        (page.width(), page.height()),
        (settings.page_width, settings.page_height)
    );
}

#[test]
fn layout_html_runs_no_script_and_reads_no_file() {
    let (engine, settings) = engine_and_settings();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("small-layout-reads-nothing");
    std::fs::create_dir_all(&dir).unwrap();
    let css = dir.join("s.css");
    std::fs::write(&css, "p { font-size: 99px }").unwrap();
    let image = dir.join("i.svg");
    std::fs::write(
        &image,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#,
    )
    .unwrap();
    let html = format!(
        r#"<link rel="stylesheet" href="{}"/><script>document.write("x")</script><p>あ</p><img src="{}"/>"#,
        css.display(),
        image.display()
    );
    let page = engine.layout_html(&html, &settings).unwrap().page;
    let plain = engine.layout_html("<p>あ</p>", &settings).unwrap().page;
    assert_eq!(drawn(&page), "あ");
    assert_eq!(glyphs(&page)[0].1, glyphs(&plain)[0].1);
    assert!(!flat(&page)
        .into_iter()
        .any(|item| matches!(item, Flat::Image(_))));
}
