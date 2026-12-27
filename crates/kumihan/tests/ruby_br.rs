//! 親文字の中の `br` が、その位置の改行になること。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    assist::ruby_readings, book::chapter_plain_text, display::GlyphRole, formats::Format,
    search::search_book, Book, DisplayItem, Engine, GlyphPlacement, LayoutSettings, OpenOptions,
    Page, SearchOptions,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn open(body: &str, vertical: bool) -> Book {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}} p{{text-indent:0}}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
    );
    OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap()
}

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
    let mut pages = engine
        .session(open(body, vertical))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages.remove(0)
}

fn glyphs(page: &Page) -> impl Iterator<Item = &GlyphPlacement> {
    page.items().iter().filter_map(|item| match item {
        DisplayItem::Glyph(glyph) => Some(glyph),
        _ => None,
    })
}

/// 字を置いた列か行の番号（書いた順）と、本文の位置。
fn lines(page: &Page, vertical: bool, role: GlyphRole) -> Vec<(String, Vec<usize>)> {
    let mut out: Vec<(i32, String, Vec<usize>)> = Vec::new();
    for g in glyphs(page).filter(|g| g.role() == role) {
        let cell = g.cell();
        let at = if vertical { cell.x } else { cell.y } as i32;
        match out.iter_mut().find(|line| line.0 == at) {
            Some(line) => {
                line.1.push(g.source_char());
                line.2.push(g.text_range().start().get());
            }
            None => out.push((
                at,
                g.source_char().to_string(),
                vec![g.text_range().start().get()],
            )),
        }
    }
    out.into_iter().map(|line| (line.1, line.2)).collect()
}

const BODY: &str = "<p>前<ruby>漢<br/>字<rt>かんじ</rt></ruby>後</p>";

#[test]
fn a_break_in_the_base_splits_the_line_and_the_reading() {
    for vertical in [false, true] {
        let page = lay(BODY, vertical);
        assert_eq!(
            lines(&page, vertical, GlyphRole::Base),
            [
                ("前漢".to_owned(), vec![0, 1]),
                ("字後".to_owned(), vec![3, 4])
            ],
            "{vertical}"
        );
        // 読みは、行をまたぐルビと同じく、親文字の数の比で分ける。
        let reading: Vec<String> = lines(&page, vertical, GlyphRole::Annotation)
            .into_iter()
            .map(|line| line.0)
            .collect();
        assert_eq!(reading, ["かん", "じ"], "{vertical}");
    }
}

#[test]
fn the_text_of_the_chapter_has_the_break_where_it_is_written() {
    let book = open(BODY, false);
    assert_eq!(chapter_plain_text(&book.chapters()[0]), "前漢\n字後");
    assert_eq!(
        chapter_plain_text(&open("<p>前<ruby>漢<br/>字</ruby>後</p>", false).chapters()[0]),
        "前漢\n字後"
    );
    // ソースの改行と字下げは、今までどおり消える。
    assert_eq!(
        chapter_plain_text(
            &open(
                "<p>前<ruby>\n  漢\n  <br/>\n  字\n  <rt>かんじ</rt></ruby>後</p>",
                false
            )
            .chapters()[0]
        ),
        "前漢\n字後"
    );

    let hits = search_book(&book, "字後", &SearchOptions::default()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].range.range().start().get(), 3);
    let readings = ruby_readings(&book, 0);
    assert_eq!(readings.len(), 1);
    assert_eq!(readings[0].reading, "かんじ");
    assert_eq!(readings[0].range.range().start().get(), 1);
    assert_eq!(readings[0].range.range().end().get(), 4);
}

#[test]
fn positions_around_the_break_go_to_cfi_and_back() {
    let book = open(BODY, false);
    for offset in 0..5 {
        let position =
            hayate_kumihan::BookPosition::new(0, hayate_kumihan::CharOffset::new(offset));
        let cfi = book.cfi_for_position(position).expect("cfi");
        assert_eq!(book.resolve_cfi(&cfi).unwrap(), position, "{offset} {cfi}");
    }
}

#[test]
fn breaks_at_the_edges_and_in_a_row_are_kept() {
    for (body, text) in [
        ("<p>前<ruby><br/>漢<rt>かん</rt></ruby>後</p>", "前\n漢後"),
        ("<p>前<ruby>漢<br/><rt>かん</rt></ruby>後</p>", "前漢\n後"),
        (
            "<p>前<ruby>漢<br/><br/>字<rt>かんじ</rt></ruby>後</p>",
            "前漢\n\n字後",
        ),
        ("<p>前<ruby><br/><rt>かん</rt></ruby>後</p>", "前\n後"),
    ] {
        assert_eq!(
            chapter_plain_text(&open(body, false).chapters()[0]),
            text,
            "{body}"
        );
        for vertical in [false, true] {
            let page = lay(body, vertical);
            let base: String = lines(&page, vertical, GlyphRole::Base)
                .into_iter()
                .map(|line| line.0)
                .collect();
            assert_eq!(base, text.replace('\n', ""), "{body} {vertical}");
        }
    }
}

/// 親の字が `br` だけでも読みは捨てず、空の親の字に付けて改行の前の行に置く。
#[test]
fn a_reading_over_nothing_but_a_break_is_kept() {
    for body in [
        "<p>前<ruby><br/><rt>かん</rt></ruby>後</p>",
        "<p>前<ruby><br/><br/><rt>かん</rt></ruby>後</p>",
    ] {
        for vertical in [false, true] {
            let page = lay(body, vertical);
            let reading: String = lines(&page, vertical, GlyphRole::Annotation)
                .into_iter()
                .map(|line| line.0)
                .collect();
            assert_eq!(reading, "かん", "{body} {vertical}");
        }
    }
}

/// `white-space: pre` でも、`br` は 1 回だけ行を改め、次の行の頭に改行の字形を残さない。
#[test]
fn a_break_in_preformatted_ruby_breaks_the_line_once() {
    let pre = "<p style=\"white-space:pre\">前<ruby>漢<br/>字<rt>かんじ</rt></ruby>後</p>";
    for vertical in [false, true] {
        let cells = |body| -> Vec<(char, i32, i32)> {
            glyphs(&lay(body, vertical))
                .filter(|g| g.role() == GlyphRole::Base)
                .map(|g| (g.source_char(), g.cell().x as i32, g.cell().y as i32))
                .collect()
        };
        assert_eq!(cells(pre), cells(BODY), "{vertical}");
    }
}

/// `display: none` の `br` は行を改めないが、本文の 1 字には数える。
#[test]
fn a_hidden_break_counts_a_character_without_breaking() {
    let body = "<p>前<ruby>漢<br style=\"display:none\"/>字<rt>かんじ</rt></ruby>後</p>";
    for vertical in [false, true] {
        assert_eq!(
            lines(&lay(body, vertical), vertical, GlyphRole::Base),
            [("前漢字後".to_owned(), vec![0, 1, 3, 4])],
            "{vertical}"
        );
    }
}

/// `br` のあるルビでも、読みの一覧の範囲の字は、親の字と同じ。
#[test]
fn the_range_of_a_reading_holds_its_base() {
    let book = open(BODY, false);
    let text: Vec<char> = chapter_plain_text(&book.chapters()[0]).chars().collect();
    let reading = &ruby_readings(&book, 0)[0];
    let range = reading.range.range();
    let held: String = text[range.start().get()..range.end().get()]
        .iter()
        .collect();
    assert_eq!(held, reading.base);
    assert_eq!(reading.base, "漢\n字");
}

/// 入れ子のルビ・熟語のルビ・読みの中の `br` と重なっても、本文の位置は CFI と行き帰りできる。
#[test]
fn positions_in_ruby_with_breaks_go_to_cfi_and_back() {
    for body in [
        "<p>前<ruby><ruby>漢<br/><rt>かん</rt></ruby><br/>字<rt>じ</rt></ruby>後</p>",
        "<p>前<ruby>漢<rt>かん</rt><br/>字<rt>じ</rt></ruby>後</p>",
        "<p>前<ruby>漢<br/>字<rt>かん<br/>じ</rt></ruby>後</p>",
    ] {
        let book = open(body, false);
        let length = chapter_plain_text(&book.chapters()[0]).chars().count();
        for offset in 0..length {
            let position =
                hayate_kumihan::BookPosition::new(0, hayate_kumihan::CharOffset::new(offset));
            let cfi = book.cfi_for_position(position).expect("cfi");
            assert_eq!(
                book.resolve_cfi(&cfi).unwrap(),
                position,
                "{body} {offset} {cfi}"
            );
        }
    }
}

/// 右から左の字の親文字でも、`br` の前の字は前の行に、後の字は後の行に残る。
#[test]
fn a_break_in_a_right_to_left_base_splits_by_character() {
    let page = lay(
        "<p dir=\"rtl\"><ruby>אב<br/>גד<rt>よみ</rt></ruby></p>",
        false,
    );
    let base = lines(&page, false, GlyphRole::Base);
    let chars: Vec<String> = base
        .iter()
        .map(|line| {
            let mut chars: Vec<char> = line.0.chars().collect();
            chars.sort_unstable();
            chars.into_iter().collect()
        })
        .collect();
    assert_eq!(chars, ["אב", "גד"], "{base:?}");
}

/// `display: none` の `br` の前後の空白は、本文の同じ書き方と同じにまとまる。
#[test]
fn a_hidden_break_in_the_base_leaves_the_spaces_as_in_body_text() {
    let placed = |body: &str| -> Vec<(char, f32)> {
        glyphs(&lay(body, false))
            .filter(|g| g.role() == GlyphRole::Base)
            .map(|g| (g.source_char(), g.cell().x))
            .collect()
    };
    for (open, br) in [
        ("p", " <br style=\"display:none\"/> "),
        ("p", "<br hidden=\"\"/>"),
    ] {
        for style in ["", " style=\"white-space:pre-wrap\""] {
            let body = format!("<{open}{style}>ab{br}cd</{open}>");
            let ruby = format!("<{open}{style}><ruby>ab{br}cd<rt>x</rt></ruby></{open}>");
            assert_eq!(placed(&ruby), placed(&body), "{ruby}");
        }
    }
}
