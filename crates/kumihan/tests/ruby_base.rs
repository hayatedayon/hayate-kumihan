//! ルビの親文字の中の指定が、本文と同じに効くこと。

use hayate_kumihan::{
    Book, DisplayItem, Engine, GlyphPlacement, LayoutSettings, Page, WritingMode,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn lay(body: &str, vertical: bool) -> Page {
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
    settings.writing_mode = Some(if vertical {
        WritingMode::Vertical
    } else {
        WritingMode::Horizontal
    });
    let html =
        format!("<html><head><style>p{{text-indent:0}}</style></head><body>{body}</body></html>");
    let mut pages = engine
        .session(Book::from_html(&html, "c").unwrap())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages.remove(0)
}

fn glyphs(page: &Page) -> Vec<&GlyphPlacement> {
    page.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(glyph) => Some(glyph),
            _ => None,
        })
        .collect()
}

fn find(page: &Page, c: char) -> &GlyphPlacement {
    glyphs(page)
        .into_iter()
        .find(|g| g.source_char() == c)
        .unwrap_or_else(|| panic!("{c}"))
}

/// 字の欄の、行の進む向きの始まりと、行を重ねる向きの上の側（縦組みでは右の端）。
fn along_and_over(g: &GlyphPlacement, vertical: bool) -> (f32, f32) {
    let cell = g.cell();
    if vertical {
        (cell.y, -(cell.x + cell.width))
    } else {
        (cell.x, cell.y)
    }
}

/// 圏点の字。
fn marks(page: &Page) -> Vec<&GlyphPlacement> {
    glyphs(page)
        .into_iter()
        .filter(|g| matches!(g.source_char(), '•' | '﹅'))
        .collect()
}

#[test]
fn a_hidden_element_in_the_base_is_not_drawn() {
    for vertical in [false, true] {
        let page = lay(
            "<p>前<ruby>漢<span style=\"display:none\">隠<b>消</b></span>字<rt>かんじ</rt></ruby>後</p>",
            vertical,
        );
        let text: String = glyphs(&page).iter().map(|g| g.source_char()).collect();
        assert!(!text.contains(['隠', '消']), "{text} {vertical}");
        // 本文の位置は、隠した字も数えたまま。
        assert_eq!(
            find(&page, '字').text_range().start().get(),
            4,
            "{vertical}"
        );
    }
}

#[test]
fn vertical_align_in_the_base_moves_the_letters_and_the_reading_follows() {
    for vertical in [false, true] {
        let over = |body: &str, c: char| {
            let page = lay(body, vertical);
            along_and_over(find(&page, c), vertical).1
                - along_and_over(find(&page, '前'), vertical).1
        };
        // 親文字の中の要素は、本文の同じ指定と同じだけ上がる。
        let inside =
            "<p>前<ruby><span style=\"vertical-align:super\">漢</span><rt>かん</rt></ruby></p>";
        let body = "<p>前<span style=\"vertical-align:super\">漢</span></p>";
        assert_eq!(over(inside, '漢'), over(body, '漢'), "{vertical}");
        // ルビ全体を上げると、親文字と読みがそろって上がる。
        let plain = "<p>前<ruby>漢<rt>かん</rt></ruby></p>";
        let raised = "<p>前<ruby style=\"vertical-align:super\">漢<rt>かん</rt></ruby></p>";
        let gap = |body: &str| over(body, 'か') - over(body, '漢');
        assert!(over(raised, '漢') < over(plain, '漢'), "{vertical}");
        assert!(gap(raised) < 0.0 && gap(plain) < 0.0, "{vertical}");
    }
}

#[test]
fn emphasis_on_the_base_is_drawn_outside_the_reading() {
    for vertical in [false, true] {
        // 読みと同じ側の圏点は、読みの外に置く。
        let page = lay(
            "<p>前<ruby><span style=\"text-emphasis:filled dot\">漢字</span><rt>かんじ</rt></ruby>後</p>",
            vertical,
        );
        let marks_ = marks(&page);
        assert_eq!(marks_.len(), 2, "{vertical}");
        let reading = along_and_over(find(&page, 'か'), vertical).1;
        for mark in marks_ {
            let cell = mark.cell();
            let inner = if vertical {
                -cell.x
            } else {
                cell.y + cell.height
            };
            assert!(inner <= reading + 0.01, "{inner} {reading} {vertical}");
        }
        // `ruby` に付けた指定も同じ。
        let page = lay(
            "<p>前<ruby style=\"text-emphasis:filled dot\">漢字<rt>かんじ</rt></ruby>後</p>",
            vertical,
        );
        assert_eq!(marks(&page).len(), 2, "{vertical}");
    }
}

#[test]
fn punctuation_is_trimmed_across_elements_in_the_base() {
    for vertical in [false, true] {
        let places = |body: &str| -> Vec<(char, f32)> {
            glyphs(&lay(body, vertical))
                .iter()
                .map(|g| (g.source_char(), along_and_over(g, vertical).0))
                .collect()
        };
        let one = places("<p>前<ruby>」「<rt>かん</rt></ruby>後</p>");
        for split in [
            "<p>前<ruby>」<span>「</span><rt>かん</rt></ruby>後</p>",
            "<p>前<ruby><span>」</span>「<rt>かん</rt></ruby>後</p>",
            "<p>前<ruby><span>」</span><span>「</span><rt>かん</rt></ruby>後</p>",
        ] {
            assert_eq!(places(split), one, "{split} {vertical}");
        }
        // 余白のある要素の辺をまたぐ 2 字は、本文と同じく詰めない。
        let edged = places(
            "<p>前<ruby>」<span style=\"padding:0 2px\">「</span><rt>かん</rt></ruby>後</p>",
        );
        assert!(
            edged.last().unwrap().1 > one.last().unwrap().1,
            "{vertical}"
        );
    }
}

/// 行を重ねる向きの、字の欄の始まりと終わり（頭の側が小さい）。
fn across(g: &GlyphPlacement, vertical: bool) -> (f32, f32) {
    let cell = g.cell();
    let start = along_and_over(g, vertical).1;
    let size = if vertical { cell.width } else { cell.height };
    (start, start + size)
}

#[test]
fn the_first_line_keeps_room_for_a_raised_ruby() {
    for vertical in [false, true] {
        for ruby in [
            "<ruby style=\"vertical-align:super\">漢<rt>かん</rt></ruby>",
            "<ruby><span style=\"vertical-align:super\">漢</span><rt>かん</rt></ruby>",
            "<ruby style=\"text-emphasis:filled\">漢<rt>かん</rt></ruby>",
        ] {
            let page = lay(&format!("<p style=\"line-height:1\">{ruby}</p>"), vertical);
            let plain = lay("<p style=\"line-height:1\">一</p>", vertical);
            let head = across(find(&plain, '一'), vertical).0;
            for g in glyphs(&page) {
                assert!(across(g, vertical).0 >= head - 0.5, "{vertical} {ruby}");
            }
        }
    }
}

#[test]
fn a_mark_outside_a_reading_does_not_reach_the_line_before() {
    for vertical in [false, true] {
        let body = "<p style=\"line-height:1.2\">一一一<br/><ruby style=\"text-emphasis:filled\">漢<rt>かん</rt></ruby></p>";
        let page = lay(body, vertical);
        let before = across(find(&page, '一'), vertical).1;
        assert!(!marks(&page).is_empty());
        for mark in marks(&page) {
            assert!(across(mark, vertical).0 >= before - 0.5, "{vertical}");
        }
    }
}

#[test]
fn a_mark_on_a_plain_letter_does_not_reach_the_line_before() {
    for vertical in [false, true] {
        let body = "<p style=\"line-height:1.2\">一一一<br/><span style=\"text-emphasis:filled\">漢</span></p>";
        let page = lay(body, vertical);
        let before = across(find(&page, '一'), vertical).1;
        assert!(!marks(&page).is_empty());
        for mark in marks(&page) {
            assert!(across(mark, vertical).0 >= before - 0.5, "{vertical}");
        }
    }
}

#[test]
fn the_base_takes_the_shift_of_the_elements_around_the_ruby() {
    for vertical in [false, true] {
        let over = |body: &str, c: char| {
            let page = lay(body, vertical);
            along_and_over(find(&page, c), vertical).1
                - along_and_over(find(&page, '前'), vertical).1
        };
        for (ruby, plain) in [
            (
                "<sup><ruby>漢<rt>かん</rt></ruby></sup>",
                "<sup><span>漢</span></sup>",
            ),
            (
                "<span style=\"vertical-align:super\"><ruby><span style=\"vertical-align:super\">漢</span><rt>かん</rt></ruby></span>",
                "<span style=\"vertical-align:super\"><span style=\"vertical-align:super\">漢</span></span>",
            ),
        ] {
            let body = |inner: &str| format!("<p>前{inner}</p>");
            assert_eq!(over(&body(ruby), '漢'), over(&body(plain), '漢'), "{vertical} {ruby}");
            // 読みは親文字と一緒に動く。
            let flat = body("<ruby>漢<rt>かん</rt></ruby>");
            let gap = |b: &str| over(b, 'か') - over(b, '漢');
            assert!((gap(&body(ruby)) - gap(&flat)).abs() < 6.0, "{vertical} {ruby}");
        }
    }
}
