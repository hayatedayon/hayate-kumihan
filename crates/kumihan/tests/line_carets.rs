//! 空行のキャレット、行の番号、重なる行の `line_at_point`。
use hayate_kumihan::{
    Book, BookPosition, CharOffset, Engine, LayoutSettings, Page, ScrollMode, WritingMode,
};

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");

fn page_of(book: Book, vertical: bool) -> Page {
    pages_of(book, vertical).remove(0)
}

fn pages_of(book: Book, vertical: bool) -> Vec<Page> {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(SERIF).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    if vertical {
        settings.writing_mode = Some(WritingMode::Vertical);
    }
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

fn at(offset: usize) -> BookPosition {
    BookPosition::new(0, CharOffset::new(offset))
}

/// 本文は「あい」、改行 3 つ、「うえ」。位置 3 と 4 は、空行を作る改行。
fn books() -> [Book; 2] {
    [
        Book::from_text("あい\n\n\nうえ", "t").unwrap(),
        Book::from_html("<p>あい<br/><br/><br/>うえ</p>", "t").unwrap(),
    ]
}

#[test]
fn a_caret_stands_on_each_blank_line() {
    for vertical in [false, true] {
        for book in books() {
            let page = page_of(book, vertical);
            let lines = page.lines();
            assert_eq!(lines.len(), 4);
            for (index, offset) in [(1, 3), (2, 4)] {
                let line = &lines[index];
                assert_eq!(line.range().range().start().get(), offset);
                assert!(line.range().range().is_empty());
                assert_eq!(page.line_of(at(offset)), Some(line));
                assert_eq!(page.line_index_of(at(offset)), Some(index));
                let caret = page.caret_rect(at(offset)).unwrap();
                assert_eq!(page.caret_rect_on(line, at(offset)), Some(caret));
                let rect = line.rect();
                if vertical {
                    assert_eq!((caret.x, caret.width), (rect.x, rect.width));
                    assert!(caret.height == 0.0 && (caret.y - rect.y).abs() < 0.1);
                } else {
                    assert_eq!((caret.y, caret.height), (rect.y, rect.height));
                    assert!(caret.width == 0.0 && (caret.x - rect.x).abs() < 0.1);
                }
                // 行の中のどこを指しても、その空行の位置。
                let (x, y) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
                assert_eq!(page.position_at_point((x, y)), Some(at(offset)));
            }
        }
    }
}

#[test]
fn an_empty_paragraph_is_a_blank_line_with_a_caret() {
    let book = Book::from_html("<p>あい</p><p><br/></p><p>うえ</p>", "t").unwrap();
    let page = page_of(book, false);
    let lines = page.lines();
    assert_eq!(lines.len(), 3);
    let offset = lines[1].range().range().start().get();
    assert_eq!(offset, 3);
    let caret = page.caret_rect(at(offset)).unwrap();
    assert_eq!(caret.y, lines[1].rect().y);
}

#[test]
fn line_index_of_is_the_place_of_line_of_in_lines() {
    let page = page_of(books()[0].clone(), false);
    for offset in 0..10 {
        let index = page.line_index_of(at(offset));
        assert_eq!(index.map(|i| &page.lines()[i]), page.line_of(at(offset)));
    }
    assert_eq!(
        page.line_index_of(BookPosition::new(1, CharOffset::new(0))),
        None
    );
}

/// 重なる 2 つの箱。上に描く箱（`z-index` の大きい方）の行が、後に置いた行より先に当たる。
#[test]
fn line_at_point_gives_the_line_drawn_on_top() {
    let book = Book::from_html(
        "<div style=\"position: relative; z-index: 2\">上の行</div>\
         <div style=\"position: relative; top: -1em; z-index: 1\">下の行</div>",
        "t",
    )
    .unwrap();
    let page = page_of(book, false);
    let lines = page.lines();
    assert_eq!(lines.len(), 2);
    let top = lines[0].rect();
    let under = lines[1].rect();
    let y = (top.y.max(under.y) + (top.y + top.height).min(under.y + under.height)) / 2.0;
    for rect in [top, under] {
        assert!(rect.y <= y && y < rect.y + rect.height, "重なる");
    }
    let hit = page.line_at_point((top.x + 1.0, y)).unwrap();
    assert_eq!(hit, &lines[0]);
    let position = page.position_at_point((top.x + 1.0, y)).unwrap();
    assert_eq!(page.line_of(position), Some(hit));
}

/// ページの範囲の外にある空行は、位置を持たない。範囲の端の位置のキャレットは、字の横に立つ。
#[test]
fn a_blank_line_outside_the_range_of_its_page_takes_no_position() {
    const BLANK: &str = "<br/><br/>";
    let cases = [
        (format!("<p>{BLANK}あい</p>"), 0),
        (format!("<p>あい{BLANK}<br/></p>"), 0),
        (format!("<p>{BLANK}あい{BLANK}<br/></p>"), 0),
        (
            format!("<p>か</p><p style=\"break-before: page\">{BLANK}あい{BLANK}<br/></p>"),
            1,
        ),
    ];
    for vertical in [false, true] {
        for (html, index) in &cases {
            let book = Book::from_html(html, "t").unwrap();
            let page = pages_of(book, vertical).remove(*index);
            let range = page.range().range();
            let (first, end) = (range.start().get(), range.end().get());
            let lines = page.lines();
            let text = lines
                .iter()
                .position(|l| !l.range().range().is_empty())
                .unwrap();
            let rect = lines[text].rect();
            let along = |caret: hayate_kumihan::Rect| {
                if vertical {
                    (caret.x, caret.width, caret.y)
                } else {
                    (caret.y, caret.height, caret.x)
                }
            };
            let across = if vertical {
                (rect.x, rect.width)
            } else {
                (rect.y, rect.height)
            };
            let glyphs = lines[text].text_rect();
            let head = if vertical { glyphs.y } else { glyphs.x };
            let context = format!("{html} vertical={vertical}");

            let caret = page.caret_rect(at(first)).unwrap();
            assert_eq!((along(caret).0, along(caret).1), across, "{context}");
            assert!((along(caret).2 - head).abs() < 1.0, "{context}");
            assert_eq!(page.line_index_of(at(first)), Some(text), "{context}");
            assert_eq!(page.line_of(at(first)), Some(&lines[text]), "{context}");
            assert_eq!(page.caret_rect_on(&lines[text], at(first)), Some(caret));

            let caret = page.caret_rect(at(end)).unwrap();
            assert_eq!((along(caret).0, along(caret).1), across, "{context}");
            assert!(along(caret).2 > head + 1.0, "{context}");
            assert_eq!(page.caret_rect_on(&lines[text], at(end)), Some(caret));

            // 範囲の外の空行を指しても、空行を作った改行の位置は返らない。
            for (n, line) in lines.iter().enumerate().filter(|(n, _)| *n != text) {
                let r = line.rect();
                let hit = page.position_at_point((r.x + r.width / 2.0, r.y + r.height / 2.0));
                assert!(
                    hit.is_none_or(|p| (first..=end).contains(&p.char_offset.get())),
                    "{context} 行 {n}"
                );
            }
        }
    }
}

/// つないだ 1 枚では、つなぎ目の空行も範囲の中にあるので、それぞれの位置にキャレットが立つ。
#[test]
fn a_blank_line_between_joined_pages_takes_a_caret() {
    let html = "<p>あい<br/><br/><br/></p><p style=\"break-before: page\"><br/><br/>うえ</p>";
    for vertical in [false, true] {
        for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
            let mut engine = Engine::builder().system_fonts(false).build();
            let font = engine.load_user_font_bytes(SERIF).unwrap();
            let mut settings = LayoutSettings::default();
            settings.font_family = font.families[0].clone();
            if vertical {
                settings.writing_mode = Some(WritingMode::Vertical);
            }
            let book = Book::from_html(html, "t").unwrap();
            let mut session = engine.session(book).unwrap();
            let page = session
                .layout_chapter_scroll(0, &settings, mode)
                .unwrap()
                .page;
            let context = format!("vertical={vertical} {mode:?}");
            let lines = page.lines();
            assert_eq!(lines.len(), 6, "{context}");
            let mut previous = 0;
            for (index, line) in lines.iter().enumerate().take(5).skip(1) {
                let range = line.range().range();
                let offset = range.start().get();
                assert!(
                    range.is_empty() && offset > previous,
                    "{context} {index} {offset}"
                );
                previous = offset;
                assert_eq!(page.line_index_of(at(offset)), Some(index), "{context}");
                let caret = page.caret_rect(at(offset)).unwrap();
                assert_eq!(page.caret_rect_on(line, at(offset)), Some(caret));
                let rect = line.rect();
                if vertical {
                    assert_eq!((caret.x, caret.width), (rect.x, rect.width), "{context}");
                } else {
                    assert_eq!((caret.y, caret.height), (rect.y, rect.height), "{context}");
                }
                let (x, y) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
                assert_eq!(
                    page.position_at_point((x, y)),
                    Some(at(offset)),
                    "{context}"
                );
            }
        }
    }
}

/// CSS だけが保つ改行は本文の字に数えないので、空行は次の字と同じ位置を持ち、行を渡すとその頭に立つ。
#[test]
fn a_blank_line_of_a_kept_newline_takes_a_caret_on_the_line() {
    for white_space in ["pre", "pre-wrap", "pre-line"] {
        // 後ろに字がある並びと、章の最後の並び。
        for (text, count) in [("あ\n\n\nい", 4), ("あ\n\n\n", 3)] {
            for vertical in [false, true] {
                let html = format!("<p style=\"white-space: {white_space}\">{text}</p>");
                let book = Book::from_html(&html, "t").unwrap();
                let page = page_of(book, vertical);
                let context = format!("{html:?} vertical={vertical}");
                let lines = page.lines();
                assert_eq!(lines.len(), count, "{context}");
                let next = at(1);
                let after = page.caret_rect(next).unwrap();
                let of_next = if count == 4 { 3 } else { 0 };
                assert_eq!(page.line_index_of(next), Some(of_next), "{context}");
                assert_eq!(page.caret_rect_on(&lines[of_next], next), Some(after));
                for line in &lines[1..3] {
                    assert_eq!(line.range().range().start().get(), 1, "{context}");
                    assert!(line.range().range().is_empty(), "{context}");
                    let rect = line.rect();
                    let caret = page.caret_rect_on(line, next).unwrap();
                    assert_ne!(caret, after, "{context}");
                    if vertical {
                        assert_eq!((caret.x, caret.width), (rect.x, rect.width), "{context}");
                    } else {
                        assert_eq!((caret.y, caret.height), (rect.y, rect.height), "{context}");
                    }
                    let (x, y) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
                    assert_eq!(page.position_at_point((x, y)), Some(next), "{context}");
                }
            }
        }
    }
}

/// `pre` の改行は本文の字に数えるので、続く空行はそれぞれの位置を持つ。
#[test]
fn consecutive_blank_lines_of_a_pre_take_their_own_positions() {
    for vertical in [false, true] {
        let book = Book::from_html("<pre>あ\n\n\nい</pre>", "t").unwrap();
        let page = page_of(book, vertical);
        let lines = page.lines();
        assert_eq!(lines.len(), 4, "vertical={vertical}");
        for (index, offset) in [(1, 2), (2, 3)] {
            let line = &lines[index];
            assert_eq!(line.range().range().start().get(), offset);
            assert!(line.range().range().is_empty());
            assert_eq!(page.line_index_of(at(offset)), Some(index));
            let caret = page.caret_rect(at(offset)).unwrap();
            assert_eq!(page.caret_rect_on(line, at(offset)), Some(caret));
            let rect = line.rect();
            let (x, y) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
            assert_eq!(page.position_at_point((x, y)), Some(at(offset)));
        }
    }
}
