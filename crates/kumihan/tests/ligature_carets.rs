//! 合字の中のキャレット、点の下の字、範囲の矩形。
//!
//! 字体は `fonts/build_ligatures.py` の自前の矩形だけの字体。"fi" は前進幅 900 で境が 600、"ffi" は 1300 で
//! 400 と 800、lam-alef は 800 で左から 200。`Plain` は境の表が無いもの。
use hayate_kumihan::{
    Book, BookPosition, ChapterRange, CharOffset, Color, DisplayItem, Engine, GlyphPlacement,
    LayoutControl, LayoutSettings, Page, Rect, ScrollMode, TextRange, WritingMode,
};

const CARETS: &[u8] = include_bytes!("fonts/HayateTestLigatures.ttf");
const PLAIN: &[u8] = include_bytes!("fonts/HayateTestLigaturesPlain.ttf");
const VARIABLE: &[u8] = include_bytes!("fonts/HayateTestLigaturesVariable.ttf");
const DESCENDING: &[u8] = include_bytes!("fonts/HayateTestLigaturesDescending.ttf");
const MARK_FIRST: &[u8] = include_bytes!("fonts/HayateTestLigaturesMarkFirst.ttf");

fn setup(font: &[u8], vertical: bool) -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(font).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    if vertical {
        settings.writing_mode = Some(WritingMode::Vertical);
    }
    (engine, settings)
}

fn page(font: &[u8], html: &str, vertical: bool) -> Page {
    let (engine, settings) = setup(font, vertical);
    let book = Book::from_html(html, "t").unwrap();
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages.remove(0)
}

fn at(offset: usize) -> BookPosition {
    BookPosition::new(0, CharOffset::new(offset))
}

fn range(from: usize, to: usize) -> ChapterRange {
    ChapterRange::new(
        0,
        TextRange::new(CharOffset::new(from), CharOffset::new(to)),
    )
}

fn glyphs(page: &Page) -> Vec<&GlyphPlacement> {
    page.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .collect()
}

/// `chars` 字を持つ字形。
fn ligature(page: &Page, chars: usize) -> &GlyphPlacement {
    glyphs(page)
        .into_iter()
        .find(|g| g.text_range().end().get() - g.text_range().start().get() == chars)
        .unwrap_or_else(|| panic!("{chars} 字の字形が無い: {:?}", glyphs(page)))
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.1
}

/// 横組みの字のマスで、左から `share` の所の x。
fn across(glyph: &GlyphPlacement, share: f32) -> f32 {
    glyph.cell().x + glyph.cell().width * share
}

fn caret_x(page: &Page, offset: usize) -> f32 {
    page.caret_rect(at(offset)).unwrap().x
}

#[test]
fn a_caret_stands_between_the_letters_of_a_ligature() {
    for (font, share) in [(CARETS, 600.0 / 900.0), (PLAIN, 0.5)] {
        let page = page(font, "<p>fi</p>", false);
        let g = ligature(&page, 2);
        assert!(close(caret_x(&page, 0), across(g, 0.0)));
        assert!(close(caret_x(&page, 1), across(g, share)), "{share}");
        assert!(close(caret_x(&page, 2), across(g, 1.0)));
    }
}

/// 同じ語の 2 回目からの整形は章の覚えから答えるが、合字の分け方はどれにも付く。
#[test]
fn a_repeated_word_splits_every_ligature() {
    let page = page(CARETS, "<p>fi fi fi</p>", false);
    let all: Vec<_> = glyphs(&page)
        .into_iter()
        .filter(|g| g.text_range().end().get() - g.text_range().start().get() == 2)
        .collect();
    assert_eq!(all.len(), 3);
    for (i, g) in all.into_iter().enumerate() {
        assert!(
            close(caret_x(&page, i * 3 + 1), across(g, 600.0 / 900.0)),
            "{i}"
        );
    }
}

#[test]
fn three_letters_take_two_carets_of_the_font() {
    let page = page(CARETS, "<p>ffi</p>", false);
    let g = ligature(&page, 3);
    assert!(close(caret_x(&page, 1), across(g, 400.0 / 1300.0)));
    assert!(close(caret_x(&page, 2), across(g, 800.0 / 1300.0)));
}

#[test]
fn points_on_a_ligature_give_the_position_and_the_letter_under_them() {
    let page = page(CARETS, "<p>fi</p>", false);
    let g = ligature(&page, 2);
    let y = g.cell().y + g.cell().height / 2.0;
    // 部分の左半分は前の位置、右半分は後ろの位置。
    for (share, offset, letter) in [(0.1, 0, 0), (0.55, 1, 0), (0.7, 1, 1), (0.95, 2, 1)] {
        let x = across(g, share);
        assert_eq!(page.position_at_point(x, y), Some(at(offset)), "{share}");
        assert_eq!(
            page.char_at_point(x, y),
            Some(range(letter, letter + 1)),
            "{share}"
        );
    }
    for offset in 0..=2 {
        let caret = page.caret_rect(at(offset)).unwrap();
        assert_eq!(
            page.position_at_point(caret.x, caret.y + caret.height / 2.0),
            Some(at(offset))
        );
    }
}

#[test]
fn a_range_covers_only_the_parts_of_a_ligature_in_it() {
    let page = page(CARETS, "<p>afia</p>", false);
    let g = ligature(&page, 2);
    let rects = page.rects_for_range(range(2, 3));
    assert_eq!(rects.len(), 1);
    assert!(close(rects[0].x, across(g, 600.0 / 900.0)));
    assert!(close(rects[0].x + rects[0].width, across(g, 1.0)));
    // 隣の字と続く範囲は 1 つの矩形にまとまる。
    let rects = page.rects_for_range(range(0, 2));
    assert_eq!(rects.len(), 1);
    assert!(close(rects[0].x + rects[0].width, across(g, 600.0 / 900.0)));
    assert_eq!(page.rects_for_range(range(1, 3)).len(), 1);
}

/// 合字の後ろの部分だけの背景も、その合字の下に入る。
#[test]
fn a_highlight_of_one_part_goes_under_the_ligature() {
    let mut page = page(CARETS, "<p>aafi</p>", false);
    let rects = page.highlight_rects(range(3, 4), Color::rgb(255, 0, 0));
    assert_eq!(rects.len(), 1);
    let before = page.items().len();
    page.insert_behind_text(rects);
    assert_eq!(page.items().len(), before + 1);
    let rect = page
        .items()
        .iter()
        .position(|item| matches!(item, DisplayItem::Rect(_)))
        .unwrap();
    let Some(DisplayItem::Glyph(next)) = page.items().get(rect + 1) else {
        panic!("矩形の次が字でない");
    };
    assert_eq!(next.text_range().start().get(), 2);
}

/// 右から左の合字は、本文の前の字が右の部分。母音の印は数えない。
#[test]
fn a_right_to_left_ligature_is_split_from_the_right() {
    // lam, fatha, alef。部分は (lam fatha) と alef。
    for (font, share) in [(CARETS, 200.0 / 800.0), (PLAIN, 0.5)] {
        let page = page(font, "<p>\u{644}\u{64e}\u{627}</p>", false);
        let g = *glyphs(&page)
            .iter()
            .max_by(|a, b| a.cell().width.total_cmp(&b.cell().width))
            .unwrap();
        assert!(close(caret_x(&page, 0), across(g, 1.0)));
        assert!(close(caret_x(&page, 2), across(g, share)), "{share}");
        assert!(close(caret_x(&page, 3), across(g, 0.0)));
        let lam = page.rects_for_range(range(0, 2));
        assert!(
            close(lam[0].x, across(g, share)) && close(lam[0].x + lam[0].width, across(g, 1.0))
        );
        let alef = page.rects_for_range(range(2, 3));
        assert!(
            close(alef[0].x, across(g, 0.0)) && close(alef[0].x + alef[0].width, across(g, share))
        );
        let y = g.cell().y + g.cell().height / 2.0;
        assert_eq!(page.char_at_point(across(g, 0.05), y), Some(range(2, 3)));
        assert_eq!(page.char_at_point(across(g, 0.95), y), Some(range(0, 2)));
    }
}

/// 見えない字は前の部分に入る。
#[test]
fn an_invisible_character_does_not_make_a_part() {
    let page = page(CARETS, "<p>f\u{2060}i</p>", false);
    let g = ligature(&page, 3);
    assert!(close(caret_x(&page, 2), across(g, 600.0 / 900.0)));
    assert!(close(caret_x(&page, 3), across(g, 1.0)));
}

/// 字間の後ろの空きは、右端の部分に入る。
#[test]
fn letter_spacing_goes_to_the_part_on_the_right() {
    let spaced = page(
        CARETS,
        "<p style=\"letter-spacing: 10px\">\u{644}\u{627}</p>",
        false,
    );
    let g = ligature(&spaced, 2);
    let plain = page(CARETS, "<p>\u{644}\u{627}</p>", false);
    let drawn = ligature(&plain, 2).cell().width;
    assert!(g.cell().width > drawn + 5.0);
    assert!(close(
        caret_x(&spaced, 1),
        g.cell().x + drawn * 200.0 / 800.0
    ));
    assert!(close(caret_x(&spaced, 0), across(g, 1.0)));
}

#[test]
fn a_sideways_ligature_in_vertical_writing_is_split_downwards() {
    let page = page(CARETS, "<p>fi</p>", true);
    let g = ligature(&page, 2);
    let cell = g.cell();
    let split = cell.y + cell.height * 600.0 / 900.0;
    assert!(close(page.caret_rect(at(1)).unwrap().y, split));
    let x = cell.x + cell.width / 2.0;
    assert_eq!(page.position_at_point(x, split - 1.0), Some(at(1)));
    let second: Vec<Rect> = page.rects_for_range(range(1, 2));
    assert!(
        close(second[0].y, split) && close(second[0].y + second[0].height, cell.y + cell.height)
    );
}

#[test]
fn a_variable_font_moves_its_caret_with_the_weight() {
    for (weight, share) in [(400, 600.0 / 900.0), (900, 700.0 / 900.0)] {
        let html = format!("<p style=\"font-weight: {weight}\">fi</p>");
        let page = page(VARIABLE, &html, false);
        let g = ligature(&page, 2);
        assert!(close(caret_x(&page, 1), across(g, share)), "{weight}");
    }
}

/// つないだ 1 枚と、章の組版と 1 ページずつの組版で、同じ位置に立つ。
#[test]
fn joined_pages_and_chapter_pages_split_the_same_way() {
    let html = "<p>afi</p><p style=\"break-before: page\">fia</p>";
    let (engine, settings) = setup(CARETS, false);
    let book = Book::from_html(html, "t").unwrap();
    let mut session = engine.session(book).unwrap();
    for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
        let joined = session
            .layout_chapter_scroll(0, &settings, mode)
            .unwrap()
            .page;
        // 段落の境は 1 字に数える。
        for (chars, offset) in [(1, 2), (4, 5)] {
            let g = *glyphs(&joined)
                .iter()
                .find(|g| g.text_range().start().get() + 1 == offset)
                .unwrap_or_else(|| panic!("{chars}"));
            assert!(
                close(caret_x(&joined, offset), across(g, 600.0 / 900.0)),
                "{mode:?} {offset}"
            );
        }
    }
    let laid_out = session.layout_chapter(0, &settings).unwrap();
    let mut pages = session.chapter_pages(0, &settings).unwrap();
    for page in &laid_out.pages {
        let other = pages
            .next_page(&mut session, LayoutControl::new())
            .unwrap()
            .unwrap();
        for offset in 0..8 {
            assert_eq!(page.caret_rect(at(offset)), other.caret_rect(at(offset)));
        }
    }
}

/// 同じ字形にまとまる並びでも、分け方が違えば、それぞれの分け方を使う。
#[test]
fn the_same_ligature_of_different_letters_is_split_by_its_own_letters() {
    // lam に母音の印が付く並び（lam と印、alef）と、alef に付く並び（lam、alef と印）。
    const ON_LAM: &str = "\u{644}\u{64e}\u{627}";
    const ON_ALEF: &str = "\u{644}\u{627}\u{64e}";
    for (first, second) in [(ON_LAM, ON_ALEF), (ON_ALEF, ON_LAM)] {
        let page = page(CARETS, &format!("<p>{first} {second}</p>"), false);
        for (start, word) in [(0, first), (4, second)] {
            let cut = if word == ON_LAM { 2 } else { 1 };
            let (lam, alef) = (range(start, start + cut), range(start + cut, start + 3));
            let g = *glyphs(&page)
                .iter()
                .find(|g| {
                    g.cell().width > 0.0
                        && g.cell().height > 0.0
                        && (start..start + 3).contains(&g.text_range().start().get())
                })
                .unwrap();
            // 右から左なので、lam は右の部分で、境は左から 200/800。
            let split = across(g, 200.0 / 800.0);
            let context = format!("{word:?} at {start}");
            assert!(close(caret_x(&page, start), across(g, 1.0)), "{context}");
            assert!(close(caret_x(&page, start + cut), split), "{context}");
            // 前の語の後ろの位置は空白の手前なので、合字の端に立つのはページの終わりだけ。
            if start == 4 {
                assert!(close(caret_x(&page, 7), across(g, 0.0)), "{context}");
            }
            let y = g.cell().y + g.cell().height / 2.0;
            assert_eq!(
                page.char_at_point(across(g, 0.9), y),
                Some(lam),
                "{context}"
            );
            assert_eq!(
                page.char_at_point(across(g, 0.1), y),
                Some(alef),
                "{context}"
            );
            assert_eq!(
                page.position_at_point(split + 0.5, y),
                Some(at(start + cut)),
                "{context}"
            );
            let rects = page.rects_for_range(lam);
            assert!(close(rects[0].x, split), "{context}");
            let rects = page.rects_for_range(alef);
            assert!(close(rects[0].x + rects[0].width, split), "{context}");
        }
    }
}

/// 字体がキャレットを右から並べていても、左から順に使う。
#[test]
fn carets_listed_from_the_right_are_used_in_order() {
    let page = page(DESCENDING, "<p>ffi</p>", false);
    let g = ligature(&page, 3);
    assert!(close(caret_x(&page, 1), across(g, 400.0 / 1300.0)));
    assert!(close(caret_x(&page, 2), across(g, 800.0 / 1300.0)));
}

/// 記号の字形が合字の字形より先に来る字体でも、合字を字の間で分ける。
#[test]
fn a_ligature_after_its_mark_glyph_is_split() {
    let page = page(MARK_FIRST, "<p>afia</p>", false);
    let g = ligature(&page, 2);
    assert!(g.cell().width > 0.0, "{:?}", glyphs(&page));
    assert_eq!(glyphs(&page).len(), 4);
    assert!(close(caret_x(&page, 1), across(g, 0.0)));
    assert!(close(caret_x(&page, 2), across(g, 600.0 / 900.0)));
    assert!(close(caret_x(&page, 3), across(g, 1.0)));
    let y = g.cell().y + g.cell().height / 2.0;
    assert_eq!(page.char_at_point(across(g, 0.9), y), Some(range(2, 3)));
}

/// 縦中横の字は行の向きに並ばないので、同じ合字が立てて置かれていても分けない。
#[test]
fn a_tate_chu_yoko_ligature_is_not_split() {
    let page = page(
        CARETS,
        "<p><span style=\"text-orientation: upright\">\u{2014}\u{2014}</span>\
         <span style=\"text-combine-upright: all\">\u{2014}\u{2014}</span></p>",
        true,
    );
    let ligatures: Vec<&GlyphPlacement> = glyphs(&page)
        .into_iter()
        .filter(|g| g.text_range().end().get() - g.text_range().start().get() == 2)
        .collect();
    assert_eq!(ligatures.len(), 2, "{:?}", glyphs(&page));
    let upright = ligatures[0].cell();
    assert!(close(
        page.caret_rect(at(1)).unwrap().y,
        upright.y + upright.height / 2.0
    ));
    let combined = ligatures[1].cell();
    let rects = page.rects_for_range(range(3, 4));
    assert_eq!(rects, [combined]);
    let (x, y) = (combined.x + combined.width * 0.9, combined.y + 1.0);
    assert_eq!(page.char_at_point(x, y), Some(range(2, 4)));
}

/// 左から右の字でも、字間の後ろの空きは右端の部分に入る。
#[test]
fn letter_spacing_after_left_to_right_letters_goes_to_the_last_part() {
    let spaced = page(
        CARETS,
        "<p style=\"letter-spacing: 10px; font-feature-settings: 'liga'\">fi</p>",
        false,
    );
    let g = ligature(&spaced, 2);
    let plain = page(CARETS, "<p>fi</p>", false);
    let drawn = ligature(&plain, 2).cell().width;
    assert!(g.cell().width > drawn + 5.0);
    assert!(close(
        caret_x(&spaced, 1),
        g.cell().x + drawn * 600.0 / 900.0
    ));
    assert!(close(caret_x(&spaced, 2), across(g, 1.0)));
}
